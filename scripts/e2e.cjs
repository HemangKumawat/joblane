'use strict';
// Full owned-fixture verification. Starts/stops only the gateway PID it creates.
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const { spawn } = require('node:child_process');
const { chromium } = require('playwright');
const root = require('node:path').resolve(__dirname,'..');
const stateDir = root+'/var/e2e/'+require('node:crypto').randomUUID();
const port = Number(process.env.JOBLANE_E2E_PORT || 10110);
const origin = `http://127.0.0.1:${port}`;
const fixtureOrigin = `http://127.0.0.1:${port+1}`;
const sleep = ms => new Promise(resolve=>setTimeout(resolve,ms));
let server, browser, serverLog='', checks=0;
const ownedProcesses=new Map(), profiles=new Set();
async function captureTree(pid) {
  try {
    const stat=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' ');
    ownedProcesses.set(pid,stat[19]);
    const args=(await fs.readFile(`/proc/${pid}/cmdline`,'utf8')).split('\0');
    assert.ok(!args.includes('--no-sandbox'),'Chromium sandbox must stay enabled');
    assert.ok(!args.some(a=>a.startsWith('--remote-debugging-port')),'no network CDP endpoint');
    for(const arg of args)if(arg.startsWith('--user-data-dir=')&&arg.includes('joblane-profile-'))profiles.add(arg.slice(16));
    // Rust can spawn a worker from any runtime thread; the main thread's children alone miss it.
    const children=new Set();
    for(const tid of await fs.readdir(`/proc/${pid}/task`)) {
      try { for(const child of (await fs.readFile(`/proc/${pid}/task/${tid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean))children.add(Number(child)); }
      catch(e){if(e.code!=='ENOENT'&&e.code!=='ESRCH')throw e;}
    }
    for(const child of children)await captureTree(child);
  } catch(e) { if(e.code!=='ENOENT'&&e.code!=='ESRCH')throw e; }
}
async function allOwnedStopped() {
  for(const [pid,start] of ownedProcesses) {
    try { const fields=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' ');if(fields[19]===start&&fields[0]!=='Z')return false; }
    catch(e){if(e.code!=='ENOENT'&&e.code!=='ESRCH')throw e;}
  }
  return true;
}
function pass(message) { checks++;console.log('PASS '+message); }
// The profile this run's Chromium was launched with; earlier runs' profiles are already known.
async function freshProfile() {
  const known=new Set(profiles);await captureTree(server.pid);
  const fresh=[...profiles].filter(p=>!known.has(p));assert.equal(fresh.length,1,'one fresh profile per run');return fresh[0];
}
async function profileGone(profile,label) {
  await until(async()=>{try{await fs.access(profile);return false;}catch(e){if(e.code!=='ENOENT')throw e;return true;}},label+' profile removed');
}
const regionHash=(page,box)=>page.locator('#remote').evaluate((c,b)=>{const d=c.getContext('2d').getImageData(b.x,b.y,b.w,b.h).data;let h=0;for(let i=0;i<d.length;i++)h=(h*31+d[i])>>>0;return h;},box);
async function until(fn, label, timeout=15000) {
  const end=Date.now()+timeout;
  while(Date.now()<end){const value=await fn();if(value)return value;await sleep(100);}
  throw new Error('Timed out: '+label+'\n'+serverLog.slice(-3000));
}
async function start(ttl=3600) {
  // Refuse to attach to an unrelated existing process.
  try { await fetch(origin); throw new Error('E2E port already in use'); } catch(e) { if(e.message==='E2E port already in use')throw e; }
  serverLog='';
  server=spawn(root+'/var/target/debug/joblane',[],{cwd:root,env:{...process.env,...require('./test-accounts.cjs').environment(stateDir),JOBLANE_PORT:String(port),JOBLANE_SESSION_TTL:String(ttl),JOBLANE_STATE_DIR:stateDir},stdio:['ignore','pipe','pipe']});
  server.stdout.on('data',d=>serverLog+=d);server.stderr.on('data',d=>serverLog+=d);
  await until(async()=>{try{return (await fetch(origin)).ok;}catch{return false;}},'gateway startup');
  return JSON.parse(await fs.readFile(require('./test-accounts.cjs').environment(stateDir).JOBLANE_SECRETS_DIR+'/invites.txt','utf8'));
}
async function stop(signal='SIGINT') {
  if(!server||server.exitCode!==null)return;
  const done=new Promise(resolve=>server.once('exit',resolve));
  server.kill(signal);
  let timer;
  try { await Promise.race([done,new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error('Owned gateway did not stop')),15000);})]); }
  finally { clearTimeout(timer); }
}
async function request(ctx,url,method='GET',body,expected=200) {
  const response=await ctx.request.fetch(origin+url,{method,headers:{Origin:origin},...(body===undefined?{}:{data:body})});
  assert.equal(response.status(),expected,method+' '+url+' '+await response.text());
  return expected===200&&response.headers()['content-type']?.includes('application/json')?response.json():response;
}
async function run(ctx,scenario) {
  const job=await request(ctx,'/api/jobs','POST',{scenario});
  return until(async()=>{const s=await request(ctx,'/api/jobs/'+job.id);return s.status!=='starting'?s:false;},scenario+' ready');
}
const url = (job, action) => `/api/jobs/${job.id}/pages/${job.page}/${action}`;
async function control(ctx,job,action,body={},expected=200){return request(ctx,url(job,action),'POST',body,expected);}
async function clickRemote(page, point) {
  const box=await page.locator('#remote').boundingBox();
  await page.mouse.click(box.x+point.x*box.width/1000,box.y+point.y*box.height/700);
}
async function fixturePoint(reference,scenario,selector){
  await reference.goto(fixtureOrigin+'/fixture/'+scenario);
  await reference.locator('#name').fill('Alex Example');await reference.locator('#email').fill('alex@example.invalid');
  return reference.locator(selector).evaluate(el=>{const r=el.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2};});
}
async function main() {
  await fs.mkdir(root+'/var/evidence',{recursive:true});
  const access=await start();
  browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  const a=await browser.newContext({viewport:{width:1440,height:1200}}), b=await browser.newContext(), outsider=await browser.newContext();
  const page=await a.newPage();
  const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(origin);
  await page.locator('#username').fill('demo_a');await page.locator('#password').fill(access.demo_a);await page.locator('#login-form button').click();
  await page.locator('#workspace').waitFor({state:'visible'});
  await request(b,'/api/session','POST',{username:'demo_b',password:access.demo_b});
  await request(outsider,'/api/jobs','GET',undefined,401);
  await request(a,'/api/jobs','POST',{scenario:'https://example.com'},400);
  await request(a,'/api/jobs','POST',{scenario:'none',user:'demo_b'},422);
  const csrf=await a.request.post(origin+'/api/jobs',{headers:{Origin:'https://other.invalid'},data:{scenario:'none'}});assert.equal(csrf.status(),403);
  pass('local-only scenarios, session authentication, forged user fields and cross-origin mutations rejected');
  const referenceContext=await browser.newContext({viewport:{width:1000,height:700}});
  const reference=await referenceContext.newPage();
  const checkPoint=await fixturePoint(reference,'challenge','#human');
  const codePoint=await fixturePoint(reference,'email','#code');
  const verifyPoint=await reference.locator('#verify').evaluate(el=>{const r=el.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2};});
  const heading=await reference.locator('h1').evaluate(el=>{const r=el.getBoundingClientRect();return{x:Math.round(r.x),y:Math.round(r.y),w:Math.round(r.width),h:Math.round(r.height)};});
  const labels={challenge:'Human verification',recaptcha:'reCAPTCHA',hcaptcha:'hCaptcha',turnstile:'Cloudflare Turnstile','second-tab':'Human verification',email:'Email verification code'};
  let completedId;
  for(const scenario of ['challenge','recaptcha','hcaptcha','turnstile','second-tab','email']) {
    await page.locator('#scenario').selectOption(scenario);
    const created=page.waitForResponse(r=>r.url()===origin+'/api/jobs'&&r.request().method()==='POST');
    await page.locator('#start').click();const job=await (await created).json();
    const paused=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.status==='paused'?s:false;},scenario+' paused');
    assert.ok(paused.reason.startsWith(labels[scenario]),scenario+' detected as '+paused.reason);
    const profile=await freshProfile();
    await page.locator('#connect').waitFor({state:'visible'});await page.locator('#connect').click();
    await page.locator('#stream-status').getByText('Live · your page',{exact:true}).waitFor();
    await until(()=>page.locator('#remote').evaluate(c=>c.getContext('2d').getImageData(2,2,1,1).data[3]>0),'frame painted');
    await control(a,job,'resume',{view:'forged'},409);
    await request(b,'/api/jobs/'+job.id,'GET',undefined,404);
    await request(b,url(job,'frame')+'?view=forged','GET',undefined,404);
    await control(b,job,'input',{view:'forged',input:{kind:'click',x:1,y:1}},404);
    await request(b,'/api/jobs/'+job.id+'/pack','GET',undefined,404);
    await control(a,{...job,page:'forged-target'},'input',{view:'forged',input:{kind:'text',text:'no'}},404);
    await request(a,url({...job,page:'forged-target'},'frame')+'?view=forged','GET',undefined,404);
    // Resize only the app. The target viewport is fixed and input is mapped to it.
    await page.setViewportSize({width:1020,height:1100});
    if(scenario==='challenge') {
      // Watch the heading's own pixels: they move only if the remote page scrolled (a caret blink is elsewhere).
      const before=await regionHash(page,heading);
      await page.locator('#remote').hover();await page.mouse.wheel(0,300);
      await until(async()=>before!==await regionHash(page,heading),'remote scroll moves the heading');
      await page.mouse.wheel(0,-300);
      await until(async()=>before===await regionHash(page,heading),'remote scroll back restores the heading');
    }
    if(scenario==='email') {
      await clickRemote(page,codePoint);await page.keyboard.type('246810');
      await clickRemote(page,verifyPoint);
    } else if(scenario==='hcaptcha') {
      // The robot's last focused field is email. Tab reaches the checkbox.
      await page.locator('#remote').focus();await page.keyboard.press('Tab');
      await page.keyboard.press('Space');
    } else await clickRemote(page,checkPoint);
    await sleep(500);
    const stillPaused=await request(a,'/api/jobs/'+job.id);assert.equal(stillPaused.status,'paused');
    assert.equal(stillPaused.receipt,undefined,'must wait for explicit Resume');
    // With the check solved and a live lease open, a wrong lease from the right owner still cannot act.
    await control(a,job,'resume',{view:'forged'},409);
    await control(a,job,'input',{view:'forged',input:{kind:'click',x:1,y:1}},409);
    assert.equal((await request(a,'/api/jobs/'+job.id)).status,'paused');
    if(scenario==='second-tab') {
      assert.equal(stillPaused.second_page_open,true);
      // The second page is solid red; no streamed pixel anywhere may be that red.
      const red=await page.locator('#remote').evaluate(c=>{const d=c.getContext('2d').getImageData(0,0,c.width,c.height).data;let n=0;for(let i=0;i<d.length;i+=4)if(d[i]>240&&d[i+1]<30&&d[i+2]<30)n++;return n;});
      assert.equal(red,0,'second red page must never be streamed');
    }
    if(scenario==='challenge')await page.screenshot({path:root+'/var/evidence/app-paused.png',fullPage:true});
    const resumeResponse=page.waitForResponse(r=>r.url()===origin+url(job,'resume'));
    await page.locator('#resume').click();
    const res=await resumeResponse;assert.equal(res.status(),200,await res.text());
    const done=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.status==='completed'?s:false;},scenario+' complete');
    assert.equal(done.receipt.solved_by_person,true);assert.equal(done.receipt.submission_count,1);
    assert.equal(done.receipt.confirmation,'Application received');assert.equal(done.receipt.page,fixtureOrigin+'/submit');
    assert.ok(Date.parse(done.receipt.started_at)<=Date.parse(done.receipt.finished_at),'receipt times are ordered dates');
    completedId??=job.id;
    const screenshot=await request(a,'/api/jobs/'+job.id+'/confirmation');assert.equal(screenshot.headers()['content-type'],'image/png');
    await request(b,'/api/jobs/'+job.id+'/confirmation','GET',undefined,404);
    await control(a,job,'resume',{view:'old'},409).catch(e=>{throw e;});
    await page.locator('#receipt').waitFor({state:'visible'});await page.locator('#viewer').waitFor({state:'hidden'});
    await until(()=>page.locator('#notice').isHidden(),'successful Resume has no stale stream warning');
    if(scenario==='challenge')await page.screenshot({path:root+'/var/evidence/app-confirmed.png',fullPage:true});
    await profileGone(profile,scenario);
    await page.setViewportSize({width:1440,height:1200});
    pass(scenario+': live page input survives resize, explicit resume submits once, receipt + screenshot, foreign account/target denied');
  }
  // Official vendor test keys: the real cross-origin widget, clicked through the live view.
  for(const [scenario,vendorOrigin,selector,label] of [['vendor-recaptcha','https://www.google.com','.g-recaptcha','reCAPTCHA'],['vendor-hcaptcha','https://newassets.hcaptcha.com','.h-captcha','hCaptcha'],['vendor-turnstile','https://challenges.cloudflare.com','.cf-turnstile','Cloudflare Turnstile']]) {
    await reference.goto(fixtureOrigin+'/fixture/'+scenario);
    await reference.locator('#name').fill('Alex Example');await reference.locator('#email').fill('alex@example.invalid');
    const widget=await reference.locator(selector).evaluate(el=>{const r=el.getBoundingClientRect();return{x:Math.round(r.x),y:Math.round(r.y)};});
    await page.locator('#scenario').selectOption(scenario);
    const created=page.waitForResponse(r=>r.url()===origin+'/api/jobs'&&r.request().method()==='POST');
    await page.locator('#start').click();const job=await (await created).json();
    await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.status==='paused'?s:false;},scenario+' paused');
    const profile=await freshProfile();
    await page.locator('#connect').waitFor({state:'visible'});await page.locator('#connect').click();
    await page.locator('#stream-status').getByText('Live · your page',{exact:true}).waitFor();
    // (1) The robot page holds the vendor's own iframe, and its pixels reach the streamed canvas.
    const loaded=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.check_frames?.includes(vendorOrigin)?s:false;},scenario+' vendor iframe on the page',20000);
    assert.equal(loaded.check_cleared,false);assert.ok(!loaded.blocked);assert.ok(loaded.reason.startsWith(label),scenario+' detected as '+loaded.reason);
    const region=()=>page.locator('#remote').evaluate((c,w)=>{const d=c.getContext('2d').getImageData(w.x,w.y,300,64).data;const colors=new Set();let hash=0;
      for(let i=0;i<d.length;i+=4){colors.add(d[i]<<16|d[i+1]<<8|d[i+2]);hash=(hash*31+d[i]+d[i+1]*7+d[i+2]*13)>>>0;}return{colors:colors.size,hash};},widget);
    const before=await until(async()=>{const r=await region();return r.colors>40?r:false;},scenario+' widget pixels streamed',20000);
    // Resume before solving is refused: the cleared check is not vacuous.
    const early=page.waitForResponse(r=>r.url()===origin+url(job,'resume'));
    await page.locator('#resume').click();assert.equal((await early).status(),409);
    await until(async()=>!(await page.locator('#resume').isDisabled()),'resume re-enabled');
    if(scenario==='vendor-recaptcha')await page.screenshot({path:root+'/var/evidence/app-vendor-unsolved.png',fullPage:true});
    // (2) A click sent through the viewer reaches the cross-origin checkbox and the widget reports solved.
    await clickRemote(page,{x:widget.x+28,y:widget.y+36});
    const cleared=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.check_cleared?s:false;},scenario+' widget reports solved',20000);
    assert.equal(cleared.status,'paused');assert.match(cleared.reason,/Check cleared/);assert.equal(cleared.receipt,undefined,'must wait for explicit Resume');
    // The widget animates its tick; wait until the streamed pixels settle on the solved state.
    let last=null;
    await until(async()=>{const r=await region();const settled=last!==null&&r.hash===last&&r.hash!==before.hash;last=r.hash;if(!settled)await sleep(400);return settled;},scenario+' solved widget streamed');
    await page.screenshot({path:root+`/var/evidence/app-${scenario}.png`,fullPage:true});
    // (3) Resume submits the local form once, with the widget's token.
    const resumeResponse=page.waitForResponse(r=>r.url()===origin+url(job,'resume'));
    await page.locator('#resume').click();
    const res=await resumeResponse;assert.equal(res.status(),200,await res.text());
    const done=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.status==='completed'?s:false;},scenario+' complete');
    assert.equal(done.receipt.solved_by_person,true);assert.equal(done.receipt.submission_count,1);assert.equal(done.receipt.confirmation,'Application received');
    assert.equal((await request(a,'/api/jobs/'+job.id+'/confirmation')).headers()['content-type'],'image/png');
    await page.locator('#receipt').waitFor({state:'visible'});await page.locator('#viewer').waitFor({state:'hidden'});
    await profileGone(profile,scenario);
    pass(scenario+': real '+vendorOrigin+' iframe streamed, viewer click solved it, Resume submitted once with a receipt');
  }
  const none=await run(a,'none');
  const noCheck=await until(async()=>{const s=await request(a,'/api/jobs/'+none.id);return s.status==='completed'?s:false;},'no challenge completion');
  assert.equal(noCheck.receipt.solved_by_person,false);assert.ok(!noCheck.history.some(h=>h.status==='paused'));
  pass('no-challenge run completes without pausing or opening a viewer');
  const failure=await run(a,'failure'), failureProfile=await freshProfile(), lease=await control(a,failure,'connect');
  await control(a,failure,'input',{view:lease.view,input:{kind:'click',...checkPoint}});
  await control(a,failure,'resume',{view:lease.view},409);
  assert.equal((await request(a,'/api/jobs/'+failure.id)).status,'paused');
  await control(a,failure,'input',{view:lease.view,input:{kind:'click',x:-1,y:0}},409);
  await control(a,failure,'input',{view:lease.view,input:{kind:'cdp',method:'Target.getTargets'}},409);
  await control(a,failure,'disconnect',{view:lease.view});
  await request(a,url(failure,'frame')+'?view='+lease.view,'GET',undefined,409);
  const reconnect=await control(a,failure,'connect');
  assert.ok(reconnect.view!==lease.view);
  // An idle lease expires by itself: its frames are refused and a second disconnect is recorded.
  await sleep(4200);
  await request(a,url(failure,'frame')+'?view='+reconnect.view,'GET',undefined,409);
  const disconnected=await request(a,'/api/jobs/'+failure.id);assert.equal(disconnected.status,'paused');assert.match(disconnected.reason,/disconnected/);
  assert.ok(disconnected.history.filter(h=>/Viewer disconnected/.test(h.reason)).length>=2,'idle lease expiry recorded');
  const pack=await request(a,'/api/jobs/'+failure.id+'/pack');assert.match(await pack.text(),/SYNTHETIC TEST PACK/);
  await request(a,'/api/jobs/'+failure.id+'/cancel','POST',{});
  assert.equal((await request(a,'/api/jobs/'+failure.id)).status,'cancelled');
  await profileGone(failureProfile,'cancelled');
  pass('failed check, invalid input, disconnect, reconnect, lease expiry, manual pack and cancellation');
  for(const scenario of ['popup','redirect','websocket','websocket-frame','websocket-worker','history']) {
    const job=await run(a,scenario), profile=await freshProfile();
    const blocked=await until(async()=>{const s=await request(a,'/api/jobs/'+job.id);return s.blocked?s:false;},scenario+' blocked');
    assert.equal(blocked.status,'paused');await control(a,job,'connect',{},409);
    if(scenario.startsWith('websocket'))assert.equal(await(await fetch(fixtureOrigin+'/ws-handshakes')).text(),'0','no WebSocket handshake reaches the fixture');
    await request(a,'/api/jobs/'+job.id+'/cancel','POST',{});
    await profileGone(profile,scenario);
    pass('unexpected '+scenario+' pauses without exposing the extra destination');
  }
  assert.deepEqual(errors,[],'browser console errors');
  const interrupted=await run(a,'challenge');
  await captureTree(server.pid);
  await stop('SIGKILL');
  const expiredAccess=await start(2);
  const fresh=await browser.newContext();await request(fresh,'/api/session','POST',{username:'demo_a',password:expiredAccess.demo_a});
  const staleCookie=(await fresh.cookies()).find(c=>c.name==='joblane_session');
  const restored=await request(fresh,'/api/jobs/'+interrupted.id);assert.equal(restored.status,'interrupted');
  const kept=await request(fresh,'/api/jobs/'+completedId);assert.equal(kept.status,'completed');assert.equal(kept.receipt.solved_by_person,true);
  const png=await (await request(fresh,'/api/jobs/'+completedId+'/confirmation')).body();assert.equal(png.subarray(0,4).toString('hex'),'89504e47','stored confirmation is a PNG');
  await request(a,'/api/jobs','GET',undefined,401);
  await sleep(2300);
  await request(fresh,'/api/jobs/'+interrupted.id,'GET',undefined,401);
  await request(fresh,url(interrupted,'frame')+'?view=old','GET',undefined,401);
  await control(fresh,interrupted,'input',{view:'old',input:{kind:'text',text:'no'}},401);
  const stale=await fetch(origin+'/api/jobs',{headers:{Cookie:`joblane_session=${staleCookie.value}`}});assert.equal(stale.status,401,'server-side expiration');
  pass('gateway restart preserves receipts, marks unfinished runs interrupted, revokes old sessions; real expiry denies images and input');
  await stop();await until(allOwnedStopped,'owned worker/Chromium cleanup');
  assert.ok(profiles.size>=7,`each observed run uses a fresh profile: ${profiles.size} observed`);
  for(const profile of profiles)await assert.rejects(fs.access(profile),{code:'ENOENT'});
  pass('owned process trees have sandbox enabled and no CDP port; fresh profiles and workers removed after completion, cancellation and gateway crash');
  console.log(`Joblane E2E: ${checks} checks passed; synthetic fixtures only; Chromium sandbox ON.`);
  console.log('Screenshots: var/evidence/app-paused.png, var/evidence/app-confirmed.png');
}
main().catch(e=>{console.error(e);console.error(serverLog);process.exitCode=1;}).finally(async()=>{if(browser)await browser.close();await stop();await fs.rm(stateDir,{recursive:true,force:true});await require('./test-accounts.cjs').cleanup(stateDir);await fs.writeFile(root+'/var/evidence/browser-server.log',serverLog);});
