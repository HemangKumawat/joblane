'use strict';
// Synthetic identities only. Disposable loopback TLS; no public site/application/AI call.
const assert=require('node:assert/strict'),fs=require('node:fs/promises');
const {spawn,execFileSync}=require('node:child_process');
const {randomUUID,createHash,createDecipheriv,createCipheriv,randomBytes}=require('node:crypto');
const {chromium}=require('playwright');
const {pdf,lines}=require('../tests/synthetic-pdf.cjs');
const root=require('node:path').resolve(__dirname,'..'),base='/tmp/joblane-accounts-'+randomUUID();
const state=base+'/state',secrets=base+'/secrets',backups=base+'/backups';
const port=10260,origin=`https://localhost:${port}`,fixture=`http://127.0.0.1:${port+1}`;
const workerRoot=s=>require('node:os').homedir()+'/.local/share/joblane-test-workers/'+createHash('sha256').update(s).digest('hex').slice(0,16);
const binary=root+'/var/target/debug/joblane';
const env={...process.env,JOBLANE_MODE:'multi',JOBLANE_PORT:String(port),JOBLANE_STATE_DIR:state,JOBLANE_SECRETS_DIR:secrets,JOBLANE_BACKUP_DIR:backups,JOBLANE_TEST_ACCOUNTS:'1',JOBLANE_TEST_TERMINAL:'1',TOKIO_WORKER_THREADS:'4',JOBLANE_BIND:'127.0.0.1',JOBLANE_ORIGIN:origin,JOBLANE_TLS_CERT:base+'/test.crt',JOBLANE_TLS_KEY:base+'/test.key'};
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
// Synthetic credential inputs, named so the repo's pre-commit secret scan stays meaningful.
const WRONG='wrong',UNUSED='synthetic-unused-'+randomUUID();
let server,browser,log='',checks=0,peakKB=0,sampling,stoppedPdf,prepareRequest,restored=base+'/restored';
const owned=new Map(),profiles=new Set();
function pass(s){checks++;console.log('PASS '+s);}
async function until(fn,label,ms=15000){const end=Date.now()+ms;while(Date.now()<end){const v=await fn();if(v)return v;await sleep(60);}throw Error('Timed out: '+label+'\n'+log.slice(-2000));}
async function tree(pid){
  let result=[];
  try {
    const stat=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' '),args=(await fs.readFile(`/proc/${pid}/cmdline`,'utf8')).split('\0');
    owned.set(pid,stat[19]);assert.ok(!args.includes('--no-sandbox'));
    for(const arg of args)if(arg.startsWith('--user-data-dir=')&&arg.includes('joblane-profile-'))profiles.add(arg.slice(16));
    const status=await fs.readFile(`/proc/${pid}/status`,'utf8');
    result.push({pid,args,start:stat[19],status:stat[0],rss:Number(status.match(/^VmRSS:\s+(\d+)/m)?.[1]||0)});
    const children=new Set();
    for(const tid of await fs.readdir(`/proc/${pid}/task`)) {
      try{for(const id of (await fs.readFile(`/proc/${pid}/task/${tid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean))children.add(Number(id));}catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}
    }
    for(const child of children)result.push(...await tree(child));
  }catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}
  return result;
}
async function start(directory=state,keydir=secrets){
  server=spawn(binary,[],{cwd:root,env:{...env,JOBLANE_STATE_DIR:directory,JOBLANE_SECRETS_DIR:keydir},stdio:['ignore','pipe','pipe']});
  server.stdout.on('data',d=>log+=d);server.stderr.on('data',d=>log+=d);
  await until(async()=>{if(server.exitCode!==null)throw Error(log);try{return await new Promise(resolve=>{require('node:https').get(origin,{ca:require('node:fs').readFileSync(base+'/test.crt')},r=>{r.resume();resolve(r.statusCode===200);}).on('error',()=>resolve(false));});}catch{return false;}},'loopback HTTPS gateway');
  return JSON.parse(await fs.readFile(keydir+'/invites.txt','utf8'));
}
async function stop(){if(!server||server.exitCode!==null)return;await tree(server.pid);const done=new Promise(r=>server.once('exit',r));server.kill('SIGINT');await done;}
async function req(ctx,path,method='GET',data,expected=200,headers={}){
  let response;
  try{response=await ctx.request.fetch(origin+path,{method,headers:{Origin:origin,...headers},...(data===undefined?{}:{data})});}
  catch(e){throw Error(method+' '+path+': '+e.message.split('\n')[0]);} // Exclude Playwright's cookie-bearing call log.
  assert.ok(Array.isArray(expected)?expected.includes(response.status()):response.status()===expected,method+' '+path+' unexpected HTTP '+response.status()+' (expected '+expected+')');
  return response.headers()['content-type']?.includes('application/json')&&expected===200?response.json():response;
}
async function login(ctx,username,password){return req(ctx,'/api/session','POST',{username,password});}
const input=who=>({filename:who+'_synthetic_CV.pdf',cv_base64:pdf(lines.map(s=>s.replaceAll('Alex Example',who+' Synthetic').replaceAll('alex@example.invalid',who.toLowerCase()+'@example.invalid'))).toString('base64'),job_url:fixture+'/posting/greenhouse',job_text:'',fields:{name:who+' Synthetic',email:who.toLowerCase()+'@example.invalid',phone:'+49 30 1234567'},cover:who+' synthetic letter.',answers:who+' synthetic answer.',confirmed_facts:'Python microscopy.',synthetic_only:true});
const profile=who=>({fields:input(who).fields,confirmed_facts:who+' profile-only synthetic spectroscopy fact.',languages:[{language:'English',level:who==='Alpha'?'C2':'B2'}],work_permit:{country:'Exampleland',authorized_to_work:'yes',requires_sponsorship:'no',eu_citizen:who==='Alpha'?'yes':'no'},synthetic_only:true});
const application=id=>'/api/applications/'+id;
async function seedSavedJob(owner,title){
  // Multi mode exposes no save endpoint. Seed authenticated ciphertext to exercise migration/restore.
  const id=randomUUID(),value={id,title,company:'Example Lab',location:'Berlin',public_slug:'',posted_at:null,url:'https://example.invalid/'+owner,description:title+' private synthetic description',job_key:owner+'_saved',status:'new',saved_at:Math.floor(Date.now()/1000)};
  // Keep the nonce used for the envelope next to this fixture's authenticated ciphertext.
  const nonce=randomBytes(12),enc=createCipheriv('aes-256-gcm',await fs.readFile(secrets+'/accounts/'+owner+'.key'),nonce);enc.setAAD(Buffer.from(owner+':saved_job:'+id));
  const raw=Buffer.concat([nonce,enc.update(JSON.stringify(value)),enc.final(),enc.getAuthTag()]).toString('base64');
  execFileSync('python3',['-c',"import sqlite3,sys,json;c=sqlite3.connect(sys.argv[1]);c.execute('INSERT INTO saved_jobs VALUES(?,?,?)',json.loads(sys.argv[2]));c.commit()",state+'/joblane.sqlite',JSON.stringify([id,owner,raw])]);
  return value;
}
async function wsProbe(ctx,target='/terminal/ws',socketOrigin=origin){
  const cookie=(await ctx.cookies()).map(c=>c.name+'='+c.value).join('; ');
  return new Promise((resolve,reject)=>{
    const socket=require('node:tls').connect({host:'127.0.0.1',servername:'localhost',ca:require('node:fs').readFileSync(base+'/test.crt'),port},()=>socket.write(`GET ${target} HTTP/1.1\r\nHost: localhost:${port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ${Buffer.from(randomUUID()).subarray(0,16).toString('base64')}\r\nSec-WebSocket-Protocol: tty\r\nOrigin: ${socketOrigin}\r\nCookie: ${cookie}\r\n\r\n`));
    const timer=setTimeout(()=>{socket.destroy();reject(Error('TLS WS timeout'));},5000);
    socket.once('data',data=>{clearTimeout(timer);socket.destroy();resolve(Number(data.toString().split(' ')[1]));});socket.once('error',e=>{clearTimeout(timer);reject(e);});
  });
}
async function terminal(ctx,marker){
  const page=await ctx.newPage(),output={text:'',closed:0,sockets:0,types:[],errors:[]};
  page.on('pageerror',e=>output.errors.push(e.message.split('\n')[0]));
  page.on('websocket',ws=>{if(ws.url().endsWith('/terminal/ws')){output.sockets++;ws.on('framereceived',frame=>{const b=Buffer.from(frame.payload);if(output.types.length<10)output.types.push(b[0]);if(b[0]===48||b[0]===50)output.text+=b.subarray(1).toString();});ws.on('close',()=>output.closed++);}});
  const start=Date.now();await page.goto(origin+'/workspace-terminal');await page.locator('#open-terminal').click();
  await page.bringToFront();
  await page.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').focus();
  try{await until(()=>output.text.includes('$'),'terminal shell prompt '+marker);}
  catch(e){console.error('Synthetic terminal diagnostic '+marker+': '+JSON.stringify({bytes:output.text.length,closed:output.closed,sockets:output.sockets,types:output.types,errors:output.errors}));await page.screenshot({path:root+'/var/evidence/card-5-terminal-diagnostic.png'});throw e;}
  await page.keyboard.type(`printf '${marker}\\n'`,{delay:1});await page.keyboard.press('Enter');
  await until(()=>output.text.includes(marker),'terminal '+marker);
  return {page,output,ms:Date.now()-start};
}
async function cli(args,directory=state,ok=true){
  return new Promise((resolve,reject)=>{const p=spawn(binary,args,{cwd:root,env:{...env,JOBLANE_STATE_DIR:directory},stdio:['ignore','pipe','pipe']});let out='';p.stdout.on('data',d=>out+=d);p.stderr.on('data',d=>out+=d);p.on('exit',code=>{if(ok&&code!==0)reject(Error(out));else resolve({code,out});});});
}
async function main(){
  await fs.mkdir(base,{mode:0o700});
  execFileSync('openssl',['req','-x509','-newkey','rsa:2048','-nodes','-days','1','-subj','/CN=localhost','-addext','subjectAltName=DNS:localhost,IP:127.0.0.1','-keyout',base+'/test.key','-out',base+'/test.crt'],{stdio:'ignore'});await fs.mkdir(root+'/var/evidence',{recursive:true});
  const credentials=await start();
  browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  const a=await browser.newContext({ignoreHTTPSErrors:true}),b=await browser.newContext({ignoreHTTPSErrors:true}),anonymous=await browser.newContext({ignoreHTTPSErrors:true});
  sampling=setInterval(()=>{if(server?.exitCode===null)tree(server.pid).then(t=>{peakKB=Math.max(peakKB,t.reduce((n,p)=>n+p.rss,0));}).catch(e=>{log+='Resource sample failed: '+e.message;});},100);
  for(const endpoint of ['/api/session','/api/applications','/api/profile','/api/terminal/facts','/api/jobs','/api/keys','/api/account/export','/terminal/','/api/discover/settings','/api/discover/search?q=microscopy','/api/saved-jobs','/api/saved-jobs/unknown'])await req(anonymous,endpoint,'GET',undefined,401);
  await req(anonymous,'/api/discover/settings','POST',{enabled:true},401);
  await req(anonymous,'/api/update-check','POST',{},401);
  await req(anonymous,'/api/profile','PUT',profile('Alpha'),401);
  for(const [suffix,data] of [['/applied',{date:'2026-01-01'}],['/tracking',{note:'anonymous'}],['/draft',{kind:'followup'}],['/terminal',{}]])await req(anonymous,'/api/applications/unknown'+suffix,'POST',data,401);
  await req(anonymous,'/api/saved-jobs','POST',{title:'Anonymous',job_key:'anonymous_job'},401);
  await req(anonymous,'/api/saved-jobs/unknown/status','POST',{status:'new'},401);await req(anonymous,'/api/saved-jobs/unknown','DELETE',undefined,401);
  pass('profile anonymous GET → 401; anonymous PUT → 401');
  assert.equal(await wsProbe(anonymous),401);
  await req(anonymous,'/api/signup','POST',{},404);
  await req(anonymous,'/api/session','POST',{username:'demo_a',password:credentials.demo_a},403,{Origin:'https://foreign.invalid'});
  for(let i=0;i<5;i++)await req(anonymous,'/api/session','POST',{username:'unknown',password:WRONG},401,{'X-Forwarded-For':`192.0.2.${i}`});
  await req(anonymous,'/api/session','POST',{username:'unknown',password:WRONG},429,{'X-Forwarded-For':'203.0.113.99'});
  await login(a,'demo_a',credentials.demo_a);await login(b,'demo_b',credentials.demo_b);
  for(const context of [a,b]){
    for(const endpoint of ['/find-jobs','/api/discover/settings','/api/discover/search?q=microscopy','/api/saved-jobs','/api/saved-jobs/unknown'])await req(context,endpoint,'GET',undefined,404);
    await req(context,'/api/discover/settings','POST',{enabled:true},404);
    await req(context,'/api/update-check','POST',{},404);
    await req(context,'/api/saved-jobs','POST',{title:'Multi',job_key:'multi_job'},404);await req(context,'/api/saved-jobs/unknown/status','POST',{status:'new'},404);await req(context,'/api/saved-jobs/unknown','DELETE',undefined,404);
  }
  const discoveryPage=await a.newPage();await discoveryPage.goto(origin+'/settings');await discoveryPage.locator('#workspace').waitFor({state:'visible'});assert.equal(await discoveryPage.locator('#discover-nav').isVisible(),false);assert.equal(await discoveryPage.locator('#discovery-settings').isVisible(),false);await discoveryPage.close();
  pass('discovery multi consumer: both accounts get 404 for /find-jobs, settings GET/POST and search GET; anonymous APIs → 401; Find jobs nav and toggle hidden');
  await req(a,'/api/profile','PUT',profile('Alpha'));await req(b,'/api/profile','PUT',profile('Beta'));
  assert.deepEqual(await req(a,'/api/profile'),profile('Alpha'));assert.deepEqual(await req(b,'/api/profile'),profile('Beta'));
  const cookie=(await a.cookies()).find(c=>c.name==='joblane_session');assert.ok(cookie.secure&&cookie.httpOnly&&cookie.sameSite==='Strict');
  const headers=(await req(anonymous,'/api/privacy')).mode;assert.match(headers,/Synthetic/);
  const rejected=await a.request.post(origin+'/api/jobs',{data:{scenario:'none'}});assert.equal(rejected.status(),403,'missing origin refused');assert.equal(rejected.headers()['x-content-type-options'],'nosniff');
  const foreignHost=await a.request.get(origin+'/api/jobs',{headers:{Host:'foreign.invalid'}});assert.equal(foreignHost.status(),403);
  const fetchMeta=(path,site,mode,dest)=>a.request.get(origin+path,{headers:{'Sec-Fetch-Site':site,'Sec-Fetch-Mode':mode,'Sec-Fetch-Dest':dest}}).then(r=>r.status());
  assert.equal(await fetchMeta('/applications','cross-site','navigate','document'),200,'a link clicked on another site opens the UI');
  assert.equal(await fetchMeta('/api/account/export','same-site','navigate','document'),403,'sibling-port navigation to an API is refused');
  assert.equal(await fetchMeta('/api/applications','same-site','cors','empty'),403,'sibling-port subrequest is refused');
  assert.equal(await fetchMeta('/api/applications','same-origin','cors','empty'),200);
  pass('invite-only passwords, HTTPS Secure/HttpOnly/SameSite cookies, anonymous HTTP/WS refusal, origin/host/CSRF and Fetch Metadata checks (other sites and sibling ports may only open UI pages by top-level link) and peer-based rate limit (forged forwarding headers do not bypass it)');
  assert.equal((await fs.stat(secrets+'/invites.txt')).mode&0o777,0o600);
  assert.ok(!Object.values(credentials).some(p=>log.includes(p)),'invite password leaked into gateway output');
  execFileSync('python3',['-c',"import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); rows=c.execute('select password from accounts').fetchall(); assert len(rows)==2; assert all(r[0].startswith('pbkdf2-sha256$600000$') for r in rows)",state+'/joblane.sqlite']);
  pass('first-login passwords exist only in an outside-repo 0600 file; database holds independently salted PBKDF2-HMAC-SHA256/600000 hashes');

  // Keep both sessions live; initialize their focused UI in sequence in this one automation browser.
  const term=[await terminal(a,'ALPHA-OWNER'),await terminal(b,'BETA-OWNER')];
  assert.ok(!term[0].output.text.includes('BETA-OWNER')&&!term[1].output.text.includes('ALPHA-OWNER'));
  await req(a,'/api/keys/openai','POST',{key:'test-mock-synthetic-alpha-A123',model:'mock-ok'},204);
  await req(b,'/api/keys/openai','POST',{key:'test-mock-synthetic-beta-B456',model:'mock-ok'},204);
  assert.equal((await req(a,'/api/keys')).keys[0].last4,'A123');assert.equal((await req(b,'/api/keys')).keys[0].last4,'B456');
  await req(a,'/api/keys/openai','POST',{key:'test-mock-forged-B456',model:'mock-ok',owner:'demo_b'},422);
  await req(a,'/api/keys?user=demo_b','GET',undefined,400);
  await req(a,'/terminal/?user=demo_b','GET',undefined,400);assert.equal(await wsProbe(a,'/terminal/ws?user=demo_b'),400);assert.equal(await wsProbe(a,'/terminal/ws','https://foreign.invalid'),403);
  const forged=await req(a,'/api/keys','GET',undefined,200,{'X-User':'demo_b','X-Account-Id':'demo_b','X-Forwarded-User':'demo_b'});assert.equal(forged.keys[0].last4,'A123');
  pass(`two simultaneous TLS terminals keep output and keys separate; forged identity/query/socket headers refused; terminal startup A=${term[0].ms} ms B=${term[1].ms} ms`);

  const jobB=await req(b,'/api/jobs','POST',{scenario:'challenge'});
  await until(async()=>(await req(b,'/api/jobs/'+jobB.id)).status==='paused','B paused run');
  let settled=false;
  const prepareA=req(a,'/api/applications','POST',input('Alpha')).finally(()=>{settled=true;});
  prepareRequest=prepareA;prepareA.catch(()=>{}); // Awaited below, including on cleanup after failure.
  const parser=await until(async()=>(await tree(server.pid)).find(p=>(p.args.includes('--inspect-pdf')||p.args.includes(root+'/src/ats/inspect.mjs'))),'owned PDF child');
  stoppedPdf=parser;process.kill(parser.pid,'SIGSTOP');
  await until(async()=>(await tree(server.pid)).some(p=>p.pid===parser.pid&&p.status==='T'),'A genuinely mid-prepare');
  const navStart=Date.now();await term[1].page.goto(origin+'/applications');const navigation=Date.now()-navStart;
  const begin=Date.now();const appB=await req(b,'/api/applications','POST',{...input('Beta'),job_url:'https://example.invalid/beta-manual',job_text:'Python microscopy'});const uploadMs=Date.now()-begin;assert.equal(appB.report.readability,'readable');
  const cancelStart=Date.now();await req(b,'/api/jobs/'+jobB.id+'/cancel','POST',{});const cancelMs=Date.now()-cancelStart;
  assert.equal((await req(b,'/api/jobs/'+jobB.id)).status,'cancelled');assert.ok(!settled,'A is still mid-prepare after B finishes upload/check/cancel');
  assert.ok(uploadMs<10000&&cancelMs<3000,`B upload ${uploadMs} cancel ${cancelMs} ms`);
  await req(a,'/api/applications','POST',input('Alpha'),429);
  process.kill(parser.pid,'SIGCONT');stoppedPdf=null;const appA=await prepareA;
  pass(`REGRESSION c4af87b: with A's real PDF process stopped mid-prepare, B navigates (${navigation} ms), uploads/checks (${uploadMs} ms) and cancels (${cancelMs} ms); A remains pending. A's second PDF gets a clear 429.`);
  for(const [ctx,foreign] of [[a,appB],[b,appA]]){
    for(const suffix of ['','/documents/cv','/documents/cover','/documents/pack','/documents/receipt','/preview'])await req(ctx,application(foreign.id)+suffix,'GET',undefined,404);
    for(const suffix of ['/fill','/approve','/send','/applied','/tracking','/draft'])await req(ctx,application(foreign.id)+suffix,'POST',suffix==='/draft'?{kind:'followup'}:suffix==='/applied'?{date:'2026-01-01'}:suffix==='/tracking'?{note:'foreign'}:{hash:foreign.hash},404);
    await req(ctx,application(foreign.id),'DELETE',undefined,404);await req(ctx,application(foreign.id),'PUT',input('Forged'),404);
  }
  await req(a,'/api/jobs/'+jobB.id,'GET',undefined,404);await req(a,'/api/jobs/'+jobB.id+'/cancel','POST',{},404);
  for(const action of ['connect','input','resume','disconnect'])await req(a,`/api/jobs/${jobB.id}/pages/${jobB.page}/${action}`,'POST',{},404);
  await req(a,`/api/jobs/${jobB.id}/pages/${jobB.page}/frame?view=guessed`,'GET',undefined,404);
  for(const path of [`/api/applications/%2e%2e%2f${appB.id}/documents/cv`,`/api/jobs/%2e%2e%2f${jobB.id}/confirmation`])await req(a,path,'GET',undefined,404);
  await req(a,'/api/applications','POST',{...input('Alpha'),filename:'../../Beta.pdf'},400);
  const trackedA=await req(a,application(appA.id)+'/tracking','POST',{note:'Alpha tracking note.',deadline:'2030-06-15'});
  await req(b,application(appB.id)+'/applied','POST',{date:'2026-01-01'});
  await req(b,application(appB.id)+'/draft','POST',{kind:'followup'});
  const trackedB=await req(b,application(appB.id)+'/tracking','POST',{note:'Beta tracking note.',deadline:'2030-07-20',followup_sent:true});
  const savedA=await seedSavedJob('demo_a','Alpha saved job'),savedB=await seedSavedJob('demo_b','Beta saved job');
  for(const [ctx,foreign] of [[a,savedB],[b,savedA]]){await req(ctx,'/api/saved-jobs/'+foreign.id,'GET',undefined,404);await req(ctx,'/api/saved-jobs/'+foreign.id+'/status','POST',{status:'expired'},404);await req(ctx,'/api/saved-jobs/'+foreign.id,'DELETE',undefined,404);}
  const exportB=await req(b,'/api/account/export');assert.deepEqual(exportB.saved_jobs,[savedB]);assert.deepEqual(exportB.applications[0].tracking,trackedB.tracking);assert.equal(trackedB.tracking.followup_sent,1);
  await req(a,application(appA.id)+'/terminal','POST',{});await req(b,application(appB.id)+'/terminal','POST',{});
  const exportA=await req(a,'/api/account/export');assert.equal(exportA.account,'demo_a');assert.deepEqual(exportA.saved_jobs,[savedA]);assert.ok(!JSON.stringify(exportA).includes('Beta saved job'));assert.ok(!JSON.stringify(exportA).includes('beta@example.invalid'));assert.equal(exportA.keys[0].last4,'A123');assert.ok(!JSON.stringify(exportA).includes('test-mock-synthetic-alpha-A123'));assert.deepEqual(exportA.applications[0].tracking,trackedA.tracking);assert.ok(!JSON.stringify(exportA).includes('Beta tracking note.'));
  assert.ok(Object.keys(exportA.worker_home_files).includes('joblane/applications/'+appA.id+'/sent-cover.txt'));
  assert.deepEqual(exportA.profile,profile('Alpha'));assert.ok(!JSON.stringify(exportA).includes(profile('Beta').confirmed_facts));
  const raw=await fs.readFile(state+'/joblane.sqlite');assert.ok(!raw.includes(Buffer.from('alpha@example.invalid'))&&!raw.includes(Buffer.from('beta@example.invalid')));
  for(const text of ['Alpha tracking note.','Beta tracking note.',trackedB.tracking.drafts[0].text.split('\n')[0]])assert.ok(!raw.includes(Buffer.from(text)),'tracking note/draft plaintext in sqlite');
  for(const who of ['Alpha','Beta'])assert.ok(!raw.includes(Buffer.from(profile(who).confirmed_facts)),'profile plaintext in sqlite');
  assert.ok(!raw.includes(Buffer.from('Alpha saved job'))&&!raw.includes(Buffer.from('Beta saved job')));
  pass('saved jobs consumer: anonymous GET/POST/status/DELETE → 401; both multi accounts GET/POST/status/DELETE → 404 including foreign IDs; owner exports keep only their authenticated saved job; sqlite contains no job plaintext');
  pass('A and B profiles saved before backup; export contains A profile only; raw sqlite contains neither profile plaintext');
  pass('known foreign IDs, direct files/receipts/pack, browser page/view/input, cancel, forged identity and traversal denied; export contains only its owner; saved CV/facts/receipts are authenticated ciphertext');

  const a2=await browser.newContext({ignoreHTTPSErrors:true});await login(a2,'demo_a',credentials.demo_a);const oldCookie=(await a2.cookies()).map(c=>c.name+'='+c.value).join('; ');
  await req(a,'/api/account/revoke','POST',{},204);await req(a2,'/api/jobs','GET',undefined,401);assert.equal(await wsProbe(a2),401);
  await login(a,'demo_a',credentials.demo_a);
  const nextSecret='synthetic-new-password-'+randomUUID();await req(a,'/api/account/password','POST',{current:credentials.demo_a,password:nextSecret},204);
  await req(a,'/api/jobs','GET',undefined,401);await req(anonymous,'/api/session','POST',{username:'demo_a',password:credentials.demo_a},401);await login(a,'demo_a',nextSecret);
  const stale=await a.request.get(origin+'/api/jobs',{headers:{Cookie:oldCookie}});assert.equal(stale.status(),401);
  pass('all-session revocation and password change reject captured old cookies, terminal upgrades and the previous password');

  const failures=Promise.all(Array.from({length:5},()=>req(b,'/api/account/password','POST',{current:WRONG,password:UNUSED},[401,429])));
  failures.catch(()=>{});
  await login(a2,'demo_a',nextSecret);await failures;
  await req(b,'/api/account/password','POST',{current:WRONG,password:UNUSED},429);
  pass('concurrent bad password changes are bounded/rate-limited per account; the other account signs in successfully during the attempts');

  await fs.writeFile(workerRoot(state)+'/demo_b/home/restore-sentinel.txt','synthetic B only');
  await stop();const saved=await cli(['--backup']);const backupPath=saved.out.match(/Encrypted backup: (.+)/)[1].trim();
  const encrypted=await fs.readFile(backupPath);assert.ok(!encrypted.includes(Buffer.from('alpha@example.invalid'))&&!encrypted.includes(Buffer.from('test-mock')));assert.equal((await fs.stat(backupPath)).mode&0o777,0o600);
  await start();await login(a,'demo_a',nextSecret);await login(b,'demo_b',credentials.demo_b);
  await req(a,'/api/account','DELETE',undefined,204);await req(a,'/api/jobs','GET',undefined,401);
  execFileSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);assert c.execute(\"select count(*) from profiles where owner='demo_a'\").fetchone()[0]==0;assert c.execute(\"select count(*) from profiles where owner='demo_b'\").fetchone()[0]==1",state+'/joblane.sqlite']);
  await assert.rejects(fs.access(workerRoot(state)+'/demo_a/home/joblane/applications/'+appA.id));
  execFileSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);assert c.execute(\"select count(*) from saved_jobs where owner='demo_a'\").fetchone()[0]==0;assert c.execute(\"select count(*) from saved_jobs where owner='demo_b'\").fetchone()[0]==1",state+'/joblane.sqlite']);
  pass('delete A → demo_a has 0 profile rows and no prepared terminal folder; B still has 1');
  await assert.rejects(fs.access(secrets+'/accounts/demo_a.key'));await assert.rejects(fs.access(secrets+'/worker-demo_a.key'));await assert.rejects(fs.access(workerRoot(state)+'/demo_a'));
  await stop();
  await fs.mkdir(base+'/operator-sentinel');await fs.writeFile(base+'/operator-sentinel/keep','synthetic operator only');
  await fs.mkdir(workerRoot(restored)+'/demo_b',{recursive:true});await fs.symlink(base+'/operator-sentinel',workerRoot(restored)+'/demo_b/home');
  const retained=await cli(['--restore',backupPath],restored,false);assert.notEqual(retained.code,0);assert.match(retained.out,/fresh worker directories/);
  await assert.rejects(fs.access(base+'/operator-sentinel/restore-sentinel.txt'));assert.equal(await fs.readFile(base+'/operator-sentinel/keep','utf8'),'synthetic operator only');
  await fs.rm(workerRoot(restored),{recursive:true,force:true});
  pass('restore rejects an empty-database destination with retained worker-home symlinks before any restored file can escape to the operator sentinel');
  await cli(['--restore',backupPath],restored);await start(restored);
  await req(anonymous,'/api/session','POST',{username:'demo_a',password:nextSecret},401);await login(b,'demo_b',credentials.demo_b);
  const restoredApps=await req(b,'/api/applications');assert.equal(restoredApps.length,1);assert.equal(restoredApps[0].id,appB.id);assert.equal((await req(b,'/api/keys')).keys[0].last4,'B456');
  assert.deepEqual(restoredApps[0].tracking,trackedB.tracking);assert.ok((await fs.stat(workerRoot(restored)+'/demo_b/home/joblane/applications/'+appB.id+'/sent-cover.txt')).isFile());
  pass('tracking/draft privacy: anonymous POST → 401 and foreign POST → 404; owner export includes its drafts and sent count; notes/drafts encrypted in sqlite; backup restores B tracking and drafts exactly and deletion keeps A tracking absent');
  assert.deepEqual(await req(b,'/api/profile'),profile('Beta'));await req(b,'/api/profile/demo_a','GET',undefined,404);
  await req(b,application(appA.id),'GET',undefined,404);await assert.rejects(fs.access(workerRoot(restored)+'/demo_a'));
  execFileSync('python3',['-c',"import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); assert c.execute(\"select count(*) from accounts where name='demo_a'\").fetchone()[0]==0; assert c.execute(\"select count(*) from applications where owner='demo_a'\").fetchone()[0]==0; assert c.execute(\"select count(*) from runs where owner='demo_a'\").fetchone()[0]==0; assert c.execute(\"select count(*) from profiles where owner='demo_a'\").fetchone()[0]==0; assert c.execute(\"select count(*) from profiles where owner='demo_b'\").fetchone()[0]==1",restored+'/joblane.sqlite']);
  assert.deepEqual((await req(b,'/api/account/export')).saved_jobs,[savedB]);
  execFileSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);assert c.execute(\"select count(*) from saved_jobs where owner='demo_a'\").fetchone()[0]==0;assert c.execute(\"select count(*) from saved_jobs where owner='demo_b'\").fetchone()[0]==1",restored+'/joblane.sqlite']);
  pass('saved jobs backup/restore consumer: B export restores its saved job exactly; deleted A has 0 saved jobs; multi routes stay 404');
  pass('restore brings back B profile exactly; deleted A has 0 profile rows and foreign GET → 404');
  pass('encrypted control/worker backup restores the surviving account and key; separate deletion journal and destroyed account/worker keys prevent deleted account, CV, files and tokens from returning');
  await stop();
  const profileOnly=base+'/profile-only-target';await fs.mkdir(profileOnly);
  execFileSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);c.execute('create table profiles(owner text primary key,state text not null)');c.execute(\"insert into profiles values('demo_b','synthetic occupied state')\");c.commit()",profileOnly+'/joblane.sqlite']);
  const occupied=await cli(['--restore',backupPath],profileOnly,false);assert.notEqual(occupied.code,0);assert.match(occupied.out,/fresh empty state/);
  pass('restore refuses a destination containing only a profile row; existing profile data is never overwritten');
  const savedOnly=base+'/saved-only-target';await fs.mkdir(savedOnly);execFileSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);c.execute('create table saved_jobs(id text primary key,owner text not null,state text not null)');c.execute(\"insert into saved_jobs values('occupied','demo_b','synthetic occupied state')\");c.commit()",savedOnly+'/joblane.sqlite']);
  const savedOccupied=await cli(['--restore',backupPath],savedOnly,false);assert.notEqual(savedOccupied.code,0);assert.match(savedOccupied.out,/fresh empty state/);pass('restore refuses a destination containing only a saved job');
  const key=await fs.readFile(secrets+'/backup.key'),nonce=encrypted.subarray(0,12),dec=createDecipheriv('aes-256-gcm',key,nonce);dec.setAAD(Buffer.from('joblane-backup-v1'));dec.setAuthTag(encrypted.subarray(-16));const snapshot=JSON.parse(Buffer.concat([dec.update(encrypted.subarray(12,-16)),dec.final()]));
  assert.equal(snapshot.profiles.length,2,'backup includes both encrypted owner profiles');
  assert.equal(snapshot.saved_jobs.length,2);delete snapshot.saved_jobs;
  delete snapshot.profiles;
  const legacyCipher=createCipheriv('aes-256-gcm',key,nonce);legacyCipher.setAAD(Buffer.from('joblane-backup-v1'));
  const legacyPath=backups+'/legacy.enc';await fs.writeFile(legacyPath,Buffer.concat([nonce,legacyCipher.update(JSON.stringify(snapshot)),legacyCipher.final(),legacyCipher.getAuthTag()]),{mode:0o600});
  await cli(['--restore',legacyPath],base+'/legacy-target');await start(base+'/legacy-target');await login(b,'demo_b',credentials.demo_b);
  assert.equal((await req(b,'/api/profile')).confirmed_facts,'');assert.equal((await req(b,'/api/profile')).fields.name,'');assert.equal((await req(b,'/api/applications')).length,1);assert.deepEqual((await req(b,'/api/account/export')).saved_jobs,[]);await stop();
  pass('older backup without profiles/saved_jobs keys restores surviving applications with an empty profile and saved jobs list');
  snapshot.created_at=Math.floor(Date.now()/1000)-31*86400;
  const enc=createCipheriv('aes-256-gcm',key,nonce);enc.setAAD(Buffer.from('joblane-backup-v1'));const expired=Buffer.concat([nonce,enc.update(JSON.stringify(snapshot)),enc.final(),enc.getAuthTag()]);
  const expiredPath=backups+'/joblane-'+snapshot.created_at+'.enc';await fs.writeFile(expiredPath,expired,{mode:0o600});await fs.writeFile(backups+'/unrelated.txt','keep');
  const reject=await cli(['--restore',expiredPath],base+'/expired-target',false);assert.notEqual(reject.code,0);assert.match(reject.out,/expired/);await cli(['--prune-backups'],restored);await assert.rejects(fs.access(expiredPath));await fs.access(backupPath);await fs.access(backups+'/unrelated.txt');
  pass('30-day backup expiry is enforced during restore and explicit pruning; current backup and unrelated files survive');
  const deletionState=base+'/delete-race',deletionSecrets=base+'/delete-secrets';
  const deletionCredentials=await start(deletionState,deletionSecrets);
  // A sandboxed user owns its home and can make folders read-only; deletion must still finish.
  const lockedHome=workerRoot(deletionState)+'/demo_a/home/locked';await fs.mkdir(lockedHome+'/inner',{recursive:true});await fs.writeFile(lockedHome+'/inner/f','synthetic');await fs.chmod(lockedHome+'/inner',0o555);await fs.chmod(lockedHome,0o500);
  await login(a,'demo_a',deletionCredentials.demo_a);await login(b,'demo_b',deletionCredentials.demo_b);
  await Promise.all([req(a,'/api/account','DELETE',undefined,204),req(b,'/api/account','DELETE',undefined,204)]);
  const journal=(await fs.readFile(deletionSecrets+'/deletions.jsonl','utf8')).trim().split('\n').map(line=>JSON.parse(line).owner).sort();
  assert.deepEqual(journal,['demo_a','demo_b']);assert.deepEqual(JSON.parse(await fs.readFile(deletionSecrets+'/invites.txt','utf8')),{});
  await stop();await start(deletionState,deletionSecrets);
  await req(a,'/api/session','POST',{username:'demo_a',password:deletionCredentials.demo_a},401);await req(b,'/api/session','POST',{username:'demo_b',password:deletionCredentials.demo_b},401);await stop();
  await assert.rejects(fs.access(workerRoot(deletionState)+'/demo_a'),{code:'ENOENT'});
  pass('simultaneous account deletions preserve both journal entries, remove both delivered credentials, finish through a read-only worker folder and remain deleted after restart');
  console.log(`Joblane accounts/security E2E: ${checks} checks passed. Peak sampled owned-process RSS: ${(peakKB/1024).toFixed(1)} MiB (100 ms samples, RSS sum includes shared pages).`);
}
main().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  clearInterval(sampling);if(stoppedPdf){try{process.kill(stoppedPdf.pid,'SIGCONT');}catch(e){if(e.code!=='ESRCH')throw e;}}
  if(prepareRequest)await prepareRequest.catch(e=>console.error('A PDF cleanup: '+e.message.split('\n')[0]));
  if(browser)await browser.close();await stop();
  await until(async()=>{for(const [pid,start] of owned){try{const f=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' ');if(f[19]===start&&f[0]!=='Z')return false;}catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}}return true;},'owned workers stopped');
  for(const profile of profiles)await assert.rejects(fs.access(profile),{code:'ENOENT'});
  for(const s of [state,restored,base+'/legacy-target',base+'/expired-target',base+'/delete-race'])await fs.rm(workerRoot(s),{recursive:true,force:true});
  await fs.rm(base,{recursive:true,force:true});await fs.writeFile(root+'/var/evidence/accounts-server.log',log);
  console.log('CLEANUP own temporary state, secrets, backup/restore directories, worker homes and browser profiles removed.');
});
