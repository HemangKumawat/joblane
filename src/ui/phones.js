'use strict';
const phonePanel=$('phone-access');
async function loadPhones() {
  if(location.pathname!=='/settings'||!localMode)return;
  phonePanel.hidden=false;
  if(phoneMode){$('phone-status').textContent='This phone is paired. Use laptop Settings to manage phones.';$('phone-controls').hidden=true;return;}
  const result=await api('/api/phones');
  $('phone-status').textContent=result.enabled?'Phone access is on. Paired phones can use your documents and shell.':'Phone access is off. Your laptop workspace stays available.';
  $('phone-enable').disabled=!result.configured||result.enabled;
  $('phone-disable').disabled=!result.enabled;$('phone-pair').disabled=!result.enabled;
  $('phone-setup').hidden=result.configured;
  const listKey=JSON.stringify(result.phones);
  if($('paired-phones').dataset.key===listKey)return;
  $('paired-phones').dataset.key=listKey;
  $('paired-phones').replaceChildren(...result.phones.map(phone=>{
    const row=document.createElement('div'),text=document.createElement('p'),button=document.createElement('button');
    text.textContent=phone.name+' · expires '+new Date(phone.expires*1000).toLocaleDateString('en-GB');
    button.textContent='Revoke '+phone.name;button.className='quiet';
    button.onclick=()=>api('/api/phones/'+phone.id,'DELETE').then(loadPhones).catch(e=>notice(e.message));
    row.append(text,button);return row;
  }));
}
let pairingTimer;
function clearPairing() { clearTimeout(pairingTimer);$('pairing-code').hidden=true;$('pairing-qr').removeAttribute('src');$('pairing-url').removeAttribute('href');$('pairing-url').textContent=''; }
for(const action of ['enable','disable'])$('phone-'+action).onclick=async()=>{
  try{clearPairing();await api('/api/phones/'+action,'POST',{});await loadPhones();}catch(e){notice(e.message);}
};
$('phone-pair').onclick=async()=>{
  try {
    const result=await api('/api/phones/pair','POST',{});
    $('pairing-qr').src='data:image/svg+xml;base64,'+btoa(result.qr);
    $('pairing-url').href=result.url;$('pairing-url').textContent='Open pairing on this device';
    $('pairing-code').hidden=false;
    $('pairing-expiry').textContent='Use once before '+new Date(result.expires*1000).toLocaleTimeString('en-GB')+'.';
    clearTimeout(pairingTimer);pairingTimer=setTimeout(clearPairing,Math.max(0,result.expires*1000-Date.now()));
  }catch(e){notice(e.message);}
};
document.addEventListener('joblane-signin',()=>{
  loadPhones().catch(e=>notice(e.message));
  if('serviceWorker' in navigator && isSecureContext)navigator.serviceWorker.register('/sw.js').catch(e=>notice('App installation unavailable: '+e.message));
});
document.addEventListener('joblane-signout',()=>{clearPairing();phonePanel.hidden=true;});
if(location.pathname==='/settings')setInterval(()=>{if(!$('workspace').hidden)loadPhones().catch(e=>notice(e.message));},5000);
