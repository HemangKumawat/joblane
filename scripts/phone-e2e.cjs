'use strict';
// Invented data only. The browser trusts only this disposable certificate's public key;
// Node trusts its exact certificate. No global TLS bypass or OS trust-store changes.
const assert=require('node:assert/strict'),fs=require('node:fs/promises'),https=require('node:https'),http=require('node:http');
const {spawn,spawnSync,execFileSync}=require('node:child_process'),crypto=require('node:crypto');
const {chromium,devices}=require('playwright'),root=require('node:path').resolve(__dirname,'..');
const base=root+'/var/phone-e2e-'+crypto.randomUUID(),keys='/tmp/joblane-phone-keys-'+crypto.randomUUID();
const port=10410,phonePort=10412,origin='http://127.0.0.1:'+port,binary=process.env.JOBLANE_BINARY||root+'/var/target/debug/joblane';
let phoneOrigin='https://localhost:'+phonePort;
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
let server,browser,proxy,squatter,log='',cookie,ca,localToken;
const proofs=new Map();
async function until(fn,label='condition'){for(let i=0;i<200;i++){const value=await fn();if(value)return value;await sleep(100);}throw Error('Timed out: '+label+'\n'+log);}
async function start(extra={}){
  server=spawn(binary,[],{cwd:base,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_PORT:String(port),JOBLANE_BIND:'127.0.0.1',JOBLANE_ORIGIN:origin,JOBLANE_STATE_DIR:base+'/state',JOBLANE_SECRETS_DIR:keys,JOBLANE_PHONE_BIND:'127.0.0.1:'+phonePort,JOBLANE_PHONE_ORIGIN:phoneOrigin,JOBLANE_PHONE_TLS_CERT:base+'/test.crt',JOBLANE_PHONE_TLS_KEY:base+'/test.key',JOBLANE_MOCK_AI:'1',...extra},stdio:['ignore','pipe','pipe']});
  server.stdout.on('data',b=>log+=b);server.stderr.on('data',b=>log+=b);
  await until(async()=>{if(server.exitCode!==null)throw Error(log);try{return (await fetch(origin)).status===401;}catch{return false;}},'startup');
  const token=crypto.createHash('sha256').update(await fs.readFile(base+'/state/launch-token')).digest('hex');
  localToken=token;
  const response=await fetch(origin+'/?token='+token,{redirect:'manual'});assert.equal(response.status,303);cookie=response.headers.get('set-cookie').split(';')[0];return token;
}
async function stop(){if(!server||server.exitCode!==null)return;const stopped=new Promise(r=>server.once('exit',r));server.kill('SIGTERM');await stopped;}
async function local(path,method='GET',data,expected=200){
  const response=await fetch(origin+path,{method,headers:{Origin:origin,Cookie:cookie,'X-Joblane-Launch':localToken,'Content-Type':'application/json'},body:data===undefined?undefined:JSON.stringify(data)});
  assert.equal(response.status,expected,await response.text().then(t=>{response.bodyText=t;return t;}));
  return response.bodyText?JSON.parse(response.bodyText):null;
}
function remote(path,{method='GET',headers={},data,proof=true}={}){
  return new Promise((resolve,reject)=>{
    const request=https.request(phoneOrigin+path,{ca,servername:'localhost',lookup:(_,options,cb)=>cb(null,options.all?[{address:'127.0.0.1',family:4}]:'127.0.0.1',4),method,headers:{Origin:phoneOrigin,...(data===undefined?{}:{'Content-Type':'application/json'}),...(proof&&proofs.has(headers.Cookie)?{'X-Joblane-Phone-Proof':proofs.get(headers.Cookie)}:{}),...headers}},response=>{
      let text='';response.on('data',b=>text+=b);response.on('end',()=>{if(path==='/api/phone-pair'&&response.statusCode===200)proofs.set(response.headers['set-cookie'][0].split(';')[0],JSON.parse(text).proof);resolve({status:response.statusCode,headers:response.headers,text,json:()=>JSON.parse(text)});});
    });request.on('error',reject);request.end(data===undefined?undefined:JSON.stringify(data));
  });
}
async function off(){
  let fixed;
  for(const [path,options] of [['/',{}],['/pair',{}],['/pair.js',{}],['/missing?secret=synthetic-marker',{}],['/api/session',{headers:{Cookie:'__Host-joblane_phone=synthetic-marker'}}],['/api/phone-pair',{method:'POST',data:{token:'synthetic-marker'}}],['/api/jobs',{method:'OPTIONS',headers:{Host:'hostile.invalid',Origin:'https://hostile.invalid'}}]]){
    const response=await remote(path,options);
    assert.equal(response.status,503,'disabled phone access must keep serving a fixed page: '+path);
    assert.equal(response.headers['set-cookie'],undefined);
    assert.match(response.headers['content-security-policy'],/default-src 'none'/);
    assert.match(response.headers['content-type'],/^text\/html/);
    assert.doesNotMatch(response.text,/<script|synthetic-marker|joblane-phone|localStorage/i);
    assert.match(response.text,/Phone access is off/);
    fixed??=response.text;assert.equal(response.text,fixed,'disabled response must not expose request/route data');
  }
  const head=await remote('/',{method:'HEAD'});assert.equal(head.status,503);assert.equal(head.text,'');assert.equal(head.headers['set-cookie'],undefined);
  await new Promise((resolve,reject)=>{
    const probe=http.createServer();probe.once('error',e=>e.code==='EADDRINUSE'?resolve():reject(e));
    probe.listen(phonePort,'127.0.0.1',()=>probe.close(()=>reject(Error('disabled phone port was released'))));
  });
}
async function occupiedAtStartup(){
  for(const tls of [false,true]){
    squatter=http.createServer((req,res)=>res.end('synthetic squatter'));
    await new Promise(r=>squatter.listen(phonePort,'127.0.0.1',r));
    await start(tls?{}:{JOBLANE_PHONE_TLS_CERT:undefined,JOBLANE_PHONE_TLS_KEY:undefined});
    const request=()=>fetch(origin+'/api/phones/enable',{method:'POST',headers:{Origin:origin,Cookie:cookie,'X-Joblane-Launch':localToken}});
    const blocked=await request();assert.equal(blocked.status,409,'occupied phone port must disable the feature at startup');
    assert.match(await blocked.text(),/another program holds the phone port/i);
    assert.match(log,/another program holds the phone port/i,'startup must explain the port conflict');
    await new Promise(r=>squatter.close(r));squatter=null;
    assert.equal((await request()).status,409,'releasing a startup squatter must not allow a late bind');
    await stop();
  }
  console.log('PASS TLS and loopback startup phone-port squatting refuses enable with a clear error until restart');
}
async function code(){const result=await local('/api/phones/pair','POST',{});assert.ok(result.qr.startsWith('<svg'));assert.ok(result.expires*1000>Date.now());assert.ok(result.expires*1000<=Date.now()+120000);return result;}
async function phoneFlow(device,label,scenario){
  const ctx=await browser.newContext({...devices[device]}),page=await ctx.newPage(),errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  const pairing=await code();
  await page.goto(pairing.url);await page.waitForFunction(()=>location.hash==='');
  await page.locator('#phone-name').fill(label);await page.locator('#pair-form button').tap();
  await page.waitForURL(phoneOrigin+'/applications');await page.locator('#workspace').waitFor({state:'visible'});
  const cookies=await ctx.cookies(),session=cookies.find(c=>c.name==='__Host-joblane_phone');
  assert.ok(session?.secure&&session.httpOnly&&session.sameSite==='Strict');assert.ok(!cookies.some(c=>c.name==='joblane_local'));
  const credential=session.name+'='+session.value;
  assert.equal((await remote('/api/session',{headers:{Cookie:credential},proof:false})).status,401,'a phone cookie exposed on another HTTPS port cannot authorize private APIs');
  proofs.set(credential,await page.evaluate(()=>localStorage.getItem('joblane-phone')));
  assert.equal((await remote('/api/session',{headers:{Cookie:credential,'X-Joblane-Phone-Proof':'wrong'}})).status,401);
  assert.equal((await remote('/api/phone-pair',{method:'POST',data:{token:pairing.url.split('#')[1],name:'replay'}})).status,401);
  for(const [path,options] of [
    ['/api/phones',{}],['/api/lifecycle',{}],['/api/jobs',{headers:{Origin:'https://hostile.invalid'}}],
    ['/app.js',{headers:{Host:'hostile.invalid'}}],['/api/jobs',{headers:{'Sec-Fetch-Site':'cross-site','Sec-Fetch-Mode':'cors'}}]
  ])assert.equal((await remote(path,{...options,headers:{Cookie:credential,...options.headers}})).status,403,path);
  // The same pages, list and live human handoff are used on both viewports.
  await page.goto(phoneOrigin+'/');await page.locator('#scenario').selectOption(scenario);
  await page.locator('#start').tap();await until(async()=>await page.locator('#status').textContent()==='paused','paused');
  await page.locator('#connect').tap();await until(()=>page.locator('#remote').evaluate(c=>c.getContext('2d').getImageData(0,0,1,1).data[3]!==0),'live image');
  const reference=await browser.newContext({viewport:{width:1000,height:700}}),ref=await reference.newPage();
  await ref.goto('http://127.0.0.1:'+(port+1)+'/fixture/'+scenario);await ref.locator('#name').fill('Alex Example');await ref.locator('#email').fill('alex@example.invalid');
  async function tapRemote(selector){
    const point=await ref.locator(selector).evaluate(el=>{const r=el.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2};});
    assert.ok(point.y<700);await page.locator('#remote').scrollIntoViewIfNeeded();const rect=await page.locator('#remote').boundingBox();
    await page.touchscreen.tap(rect.x+point.x*rect.width/1000,rect.y+point.y*rect.height/700);await sleep(250);
  }
  if(scenario==='email'){
    await tapRemote('#code');await page.locator('#remote-text').tap();await page.locator('#remote-text').fill('246810');await page.locator('#remote-keyboard button').first().tap();await sleep(300);await tapRemote('#verify');
  }else await tapRemote('#human');
  await reference.close();await page.screenshot({path:root+'/var/evidence/card-9-'+label+'-handoff.png',fullPage:true});
  await page.locator('#resume').tap();await until(async()=>await page.locator('#status').textContent()==='completed','human resumed');
  await page.screenshot({path:root+'/var/evidence/card-9-'+label+'-confirmed.png',fullPage:true});
  let output='',socketClosed=false;
  page.on('websocket',ws=>{if(ws.url().endsWith('/terminal/ws')){ws.on('framereceived',f=>{const b=Buffer.from(f.payload);if([48,50].includes(b[0]))output+=b.subarray(1).toString();});ws.on('close',()=>socketClosed=true);}});
  await page.goto(phoneOrigin+'/workspace-terminal');await page.locator('#open-terminal').tap();await until(()=>output.length>0,'terminal connected');
  const frame=page.frameLocator('#terminal-frame');await frame.locator('#focus-keyboard').tap();
  // Phone keyboard input into the existing terminal page, then an explicit Send line tap.
  await frame.locator('#shell-text').tap();await frame.locator('#shell-text').fill("printf '%s_%s\\n' PHONE "+label.toUpperCase());await frame.getByRole('button',{name:'Send line',exact:true}).tap();
  await until(()=>output.includes('PHONE_'+label.toUpperCase()),'phone keyboard command').catch(async e=>{await page.screenshot({path:root+'/var/evidence/card-9-debug.png',fullPage:true});throw Error(e.message+' output='+JSON.stringify(output));});
  await page.screenshot({path:root+'/var/evidence/card-9-'+label+'-terminal.png',fullPage:true});
  assert.ok(await page.evaluate(()=>isSecureContext));
  await until(()=>page.evaluate(async()=>!!(await navigator.serviceWorker.getRegistration())),'service worker');
  assert.deepEqual(await page.evaluate(()=>caches.keys()),[]);
  // The browser's own manifest fetch (Chromium omits cookies unless crossorigin=use-credentials).
  const installable=await (await ctx.newCDPSession(page)).send('Page.getAppManifest');assert.ok(installable.data,'browser manifest fetch: '+JSON.stringify(installable.errors));
  const manifest=(await remote('/manifest.webmanifest',{headers:{Cookie:credential}})).json();assert.equal(manifest.display,'standalone');assert.ok(manifest.icons.length>=2);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true,'no sideways page overflow');
  const phones=await local('/api/phones'),id=phones.phones.find(p=>p.name===label).id;
  await local('/api/phones/'+id,'DELETE');await until(()=>socketClosed,'revoked live socket');
  for(const path of ['/','/app.js','/terminal/','/api/session','/sw.js'])assert.equal((await remote(path,{headers:{Cookie:credential}})).status,401,'revoked '+path);
  // An installed worker cannot serve a saved UI or data after revocation or offline.
  assert.equal(await page.evaluate(async()=> (await fetch('/api/jobs')).status),401);
  await ctx.setOffline(true);await assert.rejects(page.reload());await ctx.setOffline(false);
  assert.deepEqual(errors,[]);await ctx.close();
  console.log('PASS '+label+': paired HTTPS session, touch '+scenario+' handoff, phone keyboard → PTY, responsive UI/screenshots, PWA no cache, revoke closes live socket and blocks all routes');
}
async function main(){
  await fs.mkdir(base,{recursive:true});await fs.mkdir(root+'/var/evidence',{recursive:true});
  execFileSync('openssl',['req','-x509','-newkey','rsa:2048','-nodes','-days','1','-subj','/CN=localhost','-addext','subjectAltName=DNS:localhost,IP:127.0.0.1','-keyout',base+'/test.key','-out',base+'/test.crt'],{stdio:'ignore'});ca=await fs.readFile(base+'/test.crt');
  const pin=crypto.createHash('sha256').update(crypto.createPublicKey(ca).export({type:'spki',format:'der'})).digest('base64');
  if(process.env.JOBLANE_PHONE_SECURITY_ONLY!=='off')await occupiedAtStartup();
  if(process.env.JOBLANE_PHONE_SECURITY_ONLY==='squatter')return;
  const token=await start();assert.equal((await local('/api/phones')).enabled,false);await off();
  if(process.env.JOBLANE_PHONE_SECURITY_ONLY==='off')return;
  browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true,args:['--ignore-certificate-errors-spki-list='+pin]});
  const settings=await browser.newContext(),settingsPage=await settings.newPage();
  await settingsPage.goto(origin+'/?token='+token);await settingsPage.goto(origin+'/settings');
  await settingsPage.locator('#phone-enable').click();await until(async()=>(await local('/api/phones')).enabled,'laptop enables listener');
  await settingsPage.locator('#phone-pair').click();await settingsPage.locator('#pairing-qr').waitFor({state:'visible'});
  await settingsPage.screenshot({path:root+'/var/evidence/card-9-laptop-qr.png',fullPage:true});
  await settings.close();
  for(const path of ['/','/?token='+token,'/applications','/app.js','/app.css','/terminal/','/api/jobs','/manifest.webmanifest','/sw.js','/icon-192.png'])assert.equal((await remote(path)).status,401,path);
  const upgrade={Upgrade:'websocket',Connection:'Upgrade','Sec-WebSocket-Version':'13','Sec-WebSocket-Key':'dGhlIHNhbXBsZSBub25jZQ=='};
  assert.equal((await remote('/terminal/ws',{headers:upgrade})).status,401,'unpaired WebSocket upgrade');
  assert.equal((await remote('/api/session',{headers:{Cookie:cookie,'x-joblane-phone':'0'}})).status,401,'laptop cookie never accepted remotely');
  assert.equal((await fetch(origin+'/api/session',{headers:{'x-joblane-phone':'1'}})).status,401,'client cannot forge listener identity');
  // Replacing a QR invalidates the previous one; concurrent redemption yields one winner.
  const old=await code(),fresh=await code();assert.equal((await remote('/api/phone-pair',{method:'POST',data:{token:old.url.split('#')[1],name:'old'}})).status,401);
  const concurrent=await Promise.all([1,2].map(()=>remote('/api/phone-pair',{method:'POST',data:{token:fresh.url.split('#')[1],name:'persisted'}})));assert.deepEqual(concurrent.map(r=>r.status).sort(),[200,401]);
  const savedCookie=concurrent.find(r=>r.status===200).headers['set-cookie'][0].split(';')[0];
  assert.equal((await remote('/terminal/ws',{headers:{...upgrade,Cookie:savedCookie},proof:false})).status,401,'phone cookie without proof cannot open the shell');
  await stop();await start();await off();await local('/api/phones/enable','POST',{});
  assert.equal((await remote('/api/session',{headers:{Cookie:savedCookie}})).status,200,'pair once survives restart when laptop re-enables');
  console.log('PASS phone access off by default and after restart; no UI/static/API without pairing; laptop token isolated; QR replacement/concurrent single use; saved revocable session');
  await phoneFlow('iPhone 13','iphone','challenge');await phoneFlow('Pixel 7','pixel','email');
  const laptop=await browser.newContext(),page=await laptop.newPage();await page.goto(origin+'/?token='+token);await page.goto(origin+'/settings');await page.locator('#phone-status').waitFor({state:'visible'});
  await page.screenshot({path:root+'/var/evidence/card-9-paired-settings.png',fullPage:true});await laptop.close();
  await local('/api/phones/disable','POST',{});await off();
  await local('/api/phones/enable','POST',{});assert.equal((await remote('/api/session',{headers:{Cookie:savedCookie}})).status,401);assert.equal((await local('/api/session')).user,'local');
  for(let i=0;i<21;i++){const r=await remote('/api/phone-pair',{method:'POST',data:{token:'x'.repeat(72),name:'guess'}});if(i===20)assert.equal(r.status,429);}
  const owner=await code();assert.equal((await remote('/api/phone-pair',{method:'POST',data:{token:owner.url.split('#')[1],name:'owner'}})).status,200,'failed guesses cannot block a valid code');
  console.log('PASS turn off revokes saved phones, retains the reserved phone port with a fixed 503 page and leaves laptop working; pairing guesses rate-limited; no real sites/accounts/provider calls');
  // Wildcard/public binds, and plain HTTP anywhere but loopback, are refused before anything listens.
  for(const [bind,tls] of [['0.0.0.0:'+phonePort,true],['[::]:'+phonePort,true],['8.8.8.8:'+phonePort,true],['192.168.1.2:'+phonePort,false]]){
    const dir=crypto.randomUUID(),r=spawnSync(binary,[],{encoding:'utf8',timeout:60000,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_PORT:'10420',JOBLANE_BIND:'127.0.0.1',JOBLANE_ORIGIN:'http://127.0.0.1:10420',JOBLANE_STATE_DIR:base+'/'+dir,JOBLANE_SECRETS_DIR:keys+'/'+dir,JOBLANE_PHONE_BIND:bind,JOBLANE_PHONE_ORIGIN:'https://localhost:'+phonePort,...(tls?{JOBLANE_PHONE_TLS_CERT:base+'/test.crt',JOBLANE_PHONE_TLS_KEY:base+'/test.key'}:{})}});
    assert.notEqual(r.status,0,bind);assert.match(r.stderr,/private interface/,bind);
  }
  // Recommended route: tailscale serve terminates trusted HTTPS on the tailnet and forwards the
  // browser's Host to a loopback-only plain listener. This stand-in proxy does the same.
  await stop();const proxyPort=phonePort+2;
  proxy=https.createServer({cert:ca,key:await fs.readFile(base+'/test.key')},(req,res)=>{
    const upstream=http.request({host:'127.0.0.1',port:phonePort,method:req.method,path:req.url,headers:{...req.headers,'x-forwarded-proto':'https'}},r=>{res.writeHead(r.statusCode,r.headers);r.pipe(res);});
    upstream.on('error',()=>res.destroy());req.pipe(upstream);
  });
  await new Promise(r=>proxy.listen(proxyPort,'127.0.0.1',r));phoneOrigin='https://localhost:'+proxyPort;
  await start({JOBLANE_PHONE_ORIGIN:phoneOrigin+'/',JOBLANE_PHONE_TLS_CERT:undefined,JOBLANE_PHONE_TLS_KEY:undefined});await off();await local('/api/phones/enable','POST',{});
  assert.equal((await remote('/api/session')).status,401,'proxied unpaired');
  assert.equal((await fetch('http://127.0.0.1:'+phonePort+'/api/session')).status,403,'loopback without the proxied Host');
  const proxied=await code(),paired=await remote('/api/phone-pair',{method:'POST',data:{token:proxied.url.split('#')[1],name:'tailnet'}});assert.equal(paired.status,200);
  const tailnetCookie=paired.headers['set-cookie'][0].split(';')[0];assert.equal((await remote('/api/session',{headers:{Cookie:tailnetCookie}})).json().phone,true);
  await local('/api/phones/'+(await local('/api/phones')).phones.find(p=>p.name==='tailnet').id,'DELETE');
  assert.equal((await remote('/api/session',{headers:{Cookie:tailnetCookie}})).status,401,'proxied revoke');
  console.log('PASS tailscale-serve route: loopback-only listener behind a trusted HTTPS proxy is Host-bound, paired and revocable; wildcard/public binds and off-loopback plain HTTP refused');
}
main().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{squatter?.close();proxy?.close();await browser?.close();await stop();await fs.rm(base,{recursive:true,force:true});await fs.rm(keys,{recursive:true,force:true});});
