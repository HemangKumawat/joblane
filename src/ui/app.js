'use strict';
const $ = id => document.getElementById(id);
let fixtureOrigin = '';
let selected = null, view = null, pageToken = null, current = null, busy = false;
let generation = 0, drawing = false, inputQueue = Promise.resolve(), runsKey = '', connecting = false;
function notice(message) { $('notice').textContent = message; $('notice').hidden = !message; }
async function api(url, method = 'GET', body) {
  const response = await fetch(url, { method, headers: body === undefined ? {} : { 'Content-Type':'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });
  if (!response.ok) {
    const error = await response.text();
    if (response.status === 401) {
      // Forget the signed-out account's run so the next sign-in starts clean.
      closeLocalView(); selected=pageToken=current=null; runsKey='';
      $('run-detail').hidden=true;$('empty').hidden=false;$('workspace').hidden=true;$('login').hidden=false;
      document.dispatchEvent(new Event('joblane-signout'));
    }
    throw new Error(error || 'Request failed.');
  }
  return response.status === 204 ? null : response.json();
}
function endpoint(action) { return `/api/jobs/${selected}/pages/${pageToken}/${action}`; }
function closeLocalView() { view=null;generation++;$('viewer').hidden=true;$('remote').getContext('2d').clearRect(0,0,1000,700); }
async function disconnect() {
  const url = selected && endpoint('disconnect'), old=view;
  closeLocalView();
  if(old) await api(url,'POST',{view:old});
}
async function choose(run) {
  if (run.id === selected) return;
  // Releasing the old lease is best-effort; switching runs must not depend on it.
  await disconnect().catch(() => {}); selected=run.id;pageToken=run.page;current=run;notice('');
  $('empty').hidden=true;$('run-detail').hidden=false;
  await refresh();
}
function render(run) {
  current=run; pageToken=run.page;
  $('status').textContent=run.status;$('reason').textContent=run.reason;$('origin').textContent=run.origin;
  $('cancel').hidden=!['paused','starting','running','review'].includes(run.status);
  $('connect').hidden=run.status!=='paused'||run.blocked||!!view;
  if(run.status!=='paused'||run.blocked)closeLocalView();
  $('receipt').hidden=run.status!=='completed';
  if(run.receipt) {
    const time=new Date(run.receipt.finished_at).toLocaleString('en-GB',{dateStyle:'medium',timeStyle:'short'});
    $('receipt-text').textContent=`Confirmed ${time}. ${run.receipt.solved_by_person?'Human check completed by you.':'No human check needed.'} One test submission.`;
  }
  $('screenshot').href=`/api/jobs/${run.id}/confirmation`;
  $('pack').href=`/api/jobs/${run.id}/pack`;
  $('native').href=`${run.origin}/fixture/${run.scenario}?run=${run.id}`;
}
async function refresh() {
  const runs=await api('/api/jobs');
  // Rebuild only on change, so a polling tick never swallows a click or drops keyboard focus.
  const key=selected+'|'+runs.map(r=>r.id+':'+r.status).join(',');
  if(key!==runsKey) { runsKey=key; $('runs').replaceChildren(...runs.map(run=>{
    const b=document.createElement('button');b.className='run-item'+(run.id===selected?' active':'');
    if(run.id===selected)b.setAttribute('aria-current','true');
    const strong=document.createElement('strong');strong.textContent=run.scenario.replaceAll('-',' ');
    const small=document.createElement('small');small.textContent=run.status;
    b.append(strong,small);b.onclick=()=>choose(run).catch(e=>notice(e.message));return b;
  })); }
  const run=runs.find(r=>r.id===selected);if(run)render(run);
}
async function connect() {
  if(connecting)return;
  connecting=true;$('connect').disabled=true;notice('');
  const job=selected, release=endpoint('disconnect');
  let info;
  try { info=await api(endpoint('connect'),'POST',{}); }
  finally { connecting=false;$('connect').disabled=false; }
  // The person switched runs while connecting: give the lease back instead of showing the wrong page.
  if(job!==selected){ api(release,'POST',{view:info.view}).catch(()=>{}); return; }
  view=info.view;const ownGeneration=++generation;
  $('viewer').hidden=false;$('connect').hidden=true;$('remote').focus();
  let seen=-1;
  async function poll() {
    if(!view||ownGeneration!==generation)return;
    try {
      const result=await api(endpoint('frame')+'?view='+encodeURIComponent(view));
      if(ownGeneration!==generation)return;
      if(result.frame&&seen!==result.seq&&!drawing) {
        seen=result.seq;drawing=true;const img=new Image();
        img.onload=()=>{if(ownGeneration===generation)$('remote').getContext('2d').drawImage(img,0,0,1000,700);drawing=false;};
        img.onerror=()=>{drawing=false;notice('Page image unavailable. Reconnect or open the native form.');};
        img.src='data:image/jpeg;base64,'+result.frame;
      }
      $('stream-status').textContent='Live · your page';
      setTimeout(poll,220);
    } catch(e) {
      // Resume closes the stream while the worker finishes. Its pending frame is expected to be rejected.
      if(ownGeneration===generation&&busy){setTimeout(poll,220);return;}
      if(ownGeneration===generation){closeLocalView();notice(e.message);await refresh();}
    }
  }
  poll();
}
function sendInput(input) {
  if(!view)return;
  const url=endpoint('input'), ownView=view;
  inputQueue=inputQueue.then(()=>api(url,'POST',{view:ownView,input})).catch(e=>notice(e.message));
}
function point(event) {
  const rect=$('remote').getBoundingClientRect();
  return {x:Math.min(999,Math.max(0,(event.clientX-rect.left)*1000/rect.width)),y:Math.min(699,Math.max(0,(event.clientY-rect.top)*700/rect.height))};
}
let lastTouch=0,touchStart=null;
$('remote').addEventListener('pointerdown',event=>{if(event.pointerType!=='touch')return;event.preventDefault();touchStart={x:event.clientX,y:event.clientY};$('remote').setPointerCapture(event.pointerId);});
$('remote').addEventListener('pointerup',event=>{if(event.pointerType!=='touch'||!touchStart)return;event.preventDefault();lastTouch=Date.now();const dx=event.clientX-touchStart.x,delta=touchStart.y-event.clientY;touchStart=null;if(Math.hypot(dx,delta)<=12)sendInput({kind:'click',...point(event)});else if(Math.abs(delta)>Math.abs(dx))sendInput({kind:'scroll',...point(event),deltaY:Math.max(-1200,Math.min(1200,delta*3))});});
$('remote').addEventListener('pointercancel',()=>{touchStart=null;});
$('remote-keyboard').onsubmit=event=>{event.preventDefault();sendInput({kind:'text',text:$('remote-text').value.slice(0,1000)});$('remote-text').value='';};
for(const button of document.querySelectorAll('[data-remote-key]'))button.onclick=()=>sendInput({kind:'key',key:button.dataset.remoteKey,shift:false});
$('remote').addEventListener('click',event=>{if(Date.now()-lastTouch<600)return;$('remote').focus();sendInput({kind:'click',...point(event)});});
$('remote').addEventListener('wheel',event=>{if(!view)return;event.preventDefault();sendInput({kind:'scroll',...point(event),deltaY:Math.max(-1200,Math.min(1200,event.deltaY))});},{passive:false});
$('remote').addEventListener('keydown',event=>{
  if(!view||event.metaKey)return;
  // AltGr (Ctrl+Alt on Windows) and macOS Option type characters such as @ on German layouts.
  const printable=event.key.length===1;
  if(event.ctrlKey&&!event.getModifierState('AltGraph'))return;
  if(event.altKey&&!printable)return;
  // Escape exits the streamed control so keyboard users can reach Resume/Cancel.
  if(event.key==='Escape'){event.preventDefault();$('resume').focus();return;}
  if(['Tab','Enter','Backspace','Delete','ArrowLeft','ArrowUp','ArrowRight','ArrowDown','Home','End',' '].includes(event.key)){
    event.preventDefault();sendInput({kind:'key',key:event.key,shift:event.shiftKey});
  }else if(event.key.length===1){event.preventDefault();sendInput({kind:'text',text:event.key});}
});
$('remote').addEventListener('paste',event=>{event.preventDefault();sendInput({kind:'text',text:event.clipboardData.getData('text').slice(0,1000)});});
$('remote').addEventListener('compositionend',event=>sendInput({kind:'text',text:event.data.slice(0,1000)}));
$('connect').onclick=()=>connect().catch(e=>notice(e.message));
$('disconnect').onclick=()=>disconnect().then(refresh).catch(e=>notice(e.message));
$('resume').onclick=async()=>{
  if(busy)return;busy=true;$('resume').disabled=true;notice('');
  try{await inputQueue;await api(endpoint('resume'),'POST',{view});closeLocalView();await refresh();}
  catch(e){notice(e.message);await refresh();}
  finally{busy=false;$('resume').disabled=false;}
};
$('cancel').onclick=async()=>{try{await api(`/api/jobs/${selected}/cancel`,'POST',{});closeLocalView();await refresh();}catch(e){notice(e.message);}};
$('start-form').onsubmit=async event=>{
  event.preventDefault();$('start').disabled=true;notice('');
  try{const run=await api('/api/jobs','POST',{scenario:$('scenario').value});await choose(run);}
  catch(e){notice(e.message);}finally{$('start').disabled=false;}
};
let localMode = false, phoneMode = false;
async function signedIn(session){localMode=!!session.local_mode;phoneMode=!!session.phone;
  $('password-form').hidden=localMode; $('revoke-sessions').hidden=localMode;
  if(localMode){$('identity').textContent='Local workspace';$('key-model').value='';$('key-model').placeholder='Your provider model ID';$('delete-application').textContent='Delete application';}
if(phoneMode){$('native').hidden=true;document.querySelector('.fallback p').textContent='Download the test pack here, or open the owned native form on your laptop.';}
fixtureOrigin=session.fixture_origin;$('login').hidden=true;$('workspace').hidden=false;$('logout').hidden=!!session.local_mode;$('identity').textContent=localMode?'Local workspace':session.user;await refresh();document.dispatchEvent(new Event('joblane-signin'));}
$('login-form').onsubmit=async event=>{event.preventDefault();try{const session=await api('/api/session','POST',{username:$('username').value,password:$('password').value});$('password').value='';notice('');await signedIn(session);}catch(e){notice(e.message);}};
$('logout').onclick=async()=>{try{await api('/api/session','DELETE');closeLocalView();location.reload();}catch(e){notice(e.message);}};
window.addEventListener('pagehide',()=>{if(view)fetch(endpoint('disconnect'),{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({view}),keepalive:true}).catch(()=>{});});
setInterval(()=>{if(!$('workspace').hidden)refresh().catch(e=>notice(e.message));},800);
api('/api/session').then(signedIn).catch(()=>{});
