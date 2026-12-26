'use strict';
// Synthetic GitHub replies and a paired phone on the loopback proxy listener only.
const assert=require('node:assert/strict'),fs=require('node:fs/promises'),http=require('node:http');
const path=require('node:path'),os=require('node:os'),crypto=require('node:crypto'),{spawn}=require('node:child_process');
const {chromium}=require('playwright'),root=path.resolve(__dirname,'..'),current=require('../package.json').version;
const port=10630,origin='http://127.0.0.1:'+port,phonePort=10632,phoneOrigin='https://phone.example.invalid';
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
let server,browser,mock,base,log='',mode='newer',hits=[],release;
async function stop(){if(server&&server.exitCode===null){const done=new Promise(resolve=>server.once('exit',resolve));server.kill('SIGTERM');await done;}}
async function start(extra={}){
  log='';server=spawn(root+'/var/target/debug/joblane',[],{cwd:root,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_BIND:'127.0.0.1',JOBLANE_PORT:String(port),JOBLANE_ORIGIN:origin,JOBLANE_STATE_DIR:base+'/state',JOBLANE_SECRETS_DIR:base+'/secrets',JOBLANE_MOCK_AI:'1',JOBLANE_UPDATE_URL:mockUrl(),JOBLANE_PHONE_ORIGIN:phoneOrigin,JOBLANE_PHONE_BIND:'127.0.0.1:'+phonePort,TOKIO_WORKER_THREADS:'2',...extra},stdio:['ignore','pipe','pipe']});
  server.stdout.on('data',b=>log+=b);server.stderr.on('data',b=>log+=b);
  for(let i=0;i<200;i++){
    if(server.exitCode!==null)throw Error('Update fixture failed: '+log.replace(/token=[a-f0-9]+/g,'token=[redacted]'));
    try{if([200,401].includes((await fetch(origin)).status))return;}catch{}
    await pause(100);
  }
  throw Error('Update fixture startup timed out');
}
const mockUrl=()=>`http://127.0.0.1:${mock.address().port}/repos/synthetic/joblane/releases/latest`;
async function main(){
  base=await fs.mkdtemp(path.join(os.tmpdir(),'joblane-update-'));
  try{
    mock=http.createServer((req,res)=>{
      hits.push({url:req.url,headers:req.headers,method:req.method});res.setHeader('Content-Type','application/json');
      if(mode==='404'){res.writeHead(404);res.end('{}');return;}
      if(mode==='301'){res.writeHead(301,{Location:'/followed'});res.end();return;}
      if(mode==='503'){res.writeHead(503);res.end('private upstream detail');return;}
      if(mode==='oversized'){res.end(' '.repeat(256*1024+1));return;}
      if(mode==='chunked'){res.write(' '.repeat(256*1024));res.end(' ');return;}
      if(mode==='malformed'){res.end('{');return;}
      const value={tag_name:mode==='same'?'v'+current:mode==='older'?'v0.0.0':mode==='invalid'?'v1.0.0; echo unsafe':'v1.10.0',html_url:'https://untrusted.invalid/release',assets:[{browser_download_url:'https://untrusted.invalid/install.sh'}]};
      if(mode==='slow'){release=()=>res.end(JSON.stringify(value));return;}
      res.end(JSON.stringify(value));
    });
    await new Promise((resolve,reject)=>{mock.once('error',reject);mock.listen(0,'127.0.0.1',resolve);});
    browser=await chromium.launch({headless:true,chromiumSandbox:true,executablePath:process.env.CHROMIUM_PATH||'/usr/bin/google-chrome'});
    await start();
    const token=crypto.createHash('sha256').update(await fs.readFile(base+'/state/launch-token')).digest('hex');
    const launch=await fetch(origin+'/?token='+token,{redirect:'manual'}),cookie=launch.headers.get('set-cookie').split(';')[0];
    const headers={Origin:origin,Cookie:cookie,'X-Joblane-Launch':token,'Content-Type':'application/json'};
    const request=(url,body={})=>fetch(origin+url,{method:'POST',headers,body:JSON.stringify(body)});
    const page=await browser.newPage({viewport:{width:1100,height:900}}),errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    await page.goto(origin+'/?token='+token);await page.goto(origin+'/settings');
    const button=page.getByRole('button',{name:'Check for updates',exact:true}),status=page.locator('#update-status'),command=page.locator('#update-command');
    await button.waitFor({state:'visible'});assert.equal(hits.length,0,'opening Settings must not contact GitHub');
    assert.match(await page.locator('#update-help').innerText(),/GitHub receives your IP and app version when you click Check for updates/);
    async function check(value,expected,showCommand=false){
      mode=value;const before=hits.length;await button.click();
      await page.waitForFunction(text=>document.getElementById('update-status').textContent===text,expected);
      assert.equal(await button.isDisabled(),false);assert.equal(hits.length,before+1);
      assert.equal(await command.isVisible(),showCommand);
      if(!showCommand)assert.equal(await command.textContent(),'');
      console.log('PASS update browser: '+value+' → "'+await status.innerText()+'"; fixture requests = 1');
    }
    await check('newer',`Joblane 1.10.0 is available (installed: ${current}). Stop Joblane first, then run this install command${process.platform==='win32'?' in PowerShell':''} and start Joblane again.`,true);
    // The command targets the running copy's folder, so a JOBLANE_INSTALL_DIR install updates in place.
    const dir=await fs.realpath(root+'/var/target/debug');
    const installer=process.platform==='win32'?`$env:JOBLANE_INSTALL_DIR='${dir.replace(/'/g,"''")}'; irm https://github.com/synthetic/joblane/releases/latest/download/install.ps1 | iex`:`curl -fsSL https://github.com/synthetic/joblane/releases/latest/download/install.sh | JOBLANE_INSTALL_DIR='${dir.replace(/'/g,"'\\''")}' sh`;
    assert.equal(await command.textContent(),installer);console.log('PASS update install-command consumer: '+installer);
    await page.setViewportSize({width:390,height:844});assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await fs.mkdir(root+'/var/evidence',{recursive:true});await page.locator('#update-settings').screenshot({path:root+'/var/evidence/card-25-updates.png'});
    await check('same',`Joblane ${current} is up to date (latest release: ${current}).`);
    await check('older',`Joblane ${current} is up to date (latest release: 0.0.0).`);
    await check('404','No release yet on GitHub.');
    for(const value of ['oversized','chunked'])await check(value,'GitHub reply is too large (limit 256 KiB). Try again later.');
    await check('301','GitHub returned HTTP 301; redirects are refused.');
    for(const value of ['malformed','invalid'])await check(value,'GitHub did not return a valid stable release version. Try again later.');
    await check('503','GitHub returned HTTP 503. Try again later.');
    for(const hit of hits){
      assert.equal(hit.url,'/repos/synthetic/joblane/releases/latest');assert.equal(hit.method,'GET');
      assert.equal(hit.headers['user-agent'],'Joblane/'+current+' (update check)');assert.equal(hit.headers.accept,'application/vnd.github+json');
      for(const name of ['cookie','authorization','x-joblane-launch','x-joblane-phone-proof'])assert.equal(hit.headers[name],undefined);
    }
    let before=hits.length;
    assert.equal((await request('/api/update-check',{url:'https://untrusted.invalid'})).status,422);
    assert.equal((await fetch(origin+'/api/update-check',{method:'POST',headers:{Origin:origin,'Content-Type':'application/json'},body:'{}'})).status,401);
    assert.equal((await fetch(origin+'/api/update-check',{method:'POST',headers:{...headers,Origin:'https://untrusted.invalid'},body:'{}'})).status,403);
    assert.equal(hits.length,before);
    mode='slow';await button.click();for(let i=0;i<100&&!release;i++)await pause(20);assert.ok(release);assert.equal(await button.isDisabled(),true);
    const busy=await request('/api/update-check');assert.equal(busy.status,429);assert.match(await busy.text(),/already running/);release();release=null;
    await page.waitForFunction(()=>!document.getElementById('check-updates').disabled);
    mode='slow';await button.click();for(let i=0;i<100&&!release;i++)await pause(20);assert.ok(release);
    await status.filter({hasText:'Could not reach GitHub. Check your connection and try again.'}).waitFor({timeout:15000});
    assert.equal(await button.isDisabled(),false);release();release=null;
    assert.equal(hits.length,before+2);
    console.log('PASS update boundary: unknown fields → 422; anonymous → 401; hostile Origin → 403; concurrent check → 429; slow response times out; no credentials, redirects, retries or installer requests');
    // Exercise a genuine paired session on the trusted loopback HTTPS-proxy transport.
    assert.equal((await request('/api/phones/enable')).status,200,'local enable');
    const pairing=await(await request('/api/phones/pair')).json();
    const phone=(url,data,credentials={})=>new Promise((resolve,reject)=>{
      const req=http.request({host:'127.0.0.1',port:phonePort,path:url,method:data===undefined?'GET':'POST',headers:{Host:'phone.example.invalid',Origin:phoneOrigin,'Content-Type':'application/json',...credentials}},res=>{
        let text='';res.on('data',b=>text+=b);res.on('end',()=>resolve({status:res.statusCode,headers:res.headers,text:async()=>text,json:async()=>JSON.parse(text)}));
      });req.on('error',reject);req.end(data===undefined?undefined:JSON.stringify(data));
    });
    const paired=await phone('/api/phone-pair',{token:pairing.url.split('#')[1],name:'Synthetic update test'});assert.equal(paired.status,200,'phone pair');
    const phoneHeaders={Cookie:paired.headers['set-cookie'][0].split(';')[0],'X-Joblane-Phone-Proof':(await paired.json()).proof};
    assert.equal((await phone('/api/session',undefined,phoneHeaders)).status,200,'paired session');before=hits.length;
    assert.equal((await phone('/api/update-check',{},phoneHeaders)).status,403);
    assert.match(await(await phone('/settings',undefined,phoneHeaders)).text(),/id="update-settings" hidden/);
    assert.equal(hits.length,before);console.log('PASS update phone consumer: paired /api/session → 200; update check → 403; button hidden; fixture requests = 0');
    assert.deepEqual(errors,[]);await page.close();await stop();
    await start({JOBLANE_UPDATE_URL:''});
    const hiddenPage=await browser.newPage();await hiddenPage.goto(origin+'/?token='+token);await hiddenPage.goto(origin+'/settings');
    await hiddenPage.locator('#workspace').waitFor({state:'visible'});assert.equal(await hiddenPage.locator('#update-settings').isVisible(),false);
    await hiddenPage.close();await stop();console.log('PASS update unconfigured build: Check for updates hidden; no automatic requests');
    await start({JOBLANE_MODE:'multi',JOBLANE_TEST_ACCOUNTS:'1',JOBLANE_STATE_DIR:base+'/multi-state',JOBLANE_SECRETS_DIR:base+'/multi-secrets'});
    const invited=JSON.parse(await fs.readFile(base+'/multi-secrets/invites.txt','utf8'));before=hits.length;
    const login=await fetch(origin+'/api/session',{method:'POST',headers:{Origin:origin,'Content-Type':'application/json'},body:JSON.stringify({username:'demo_a',password:invited.demo_a})});assert.equal(login.status,200);
    const multiHeaders={Origin:origin,Cookie:login.headers.get('set-cookie').split(';')[0],'Content-Type':'application/json'};
    const refused=await fetch(origin+'/api/update-check',{method:'POST',headers:multiHeaders,body:'{}'});assert.equal(refused.status,404);assert.equal(await refused.text(),'Not found.');
    assert.match(await(await fetch(origin+'/settings',{headers:multiHeaders})).text(),/id="update-settings" hidden/);
    assert.equal(hits.length,before);console.log('PASS update multi consumer: authenticated check → 404 "Not found."; button hidden; fixture requests = 0');
  }finally{
    release?.();if(browser)await browser.close();await stop();
    if(mock?.listening)await new Promise(resolve=>mock.close(resolve));
    if(base)await fs.rm(base,{recursive:true,force:true});
    console.log('CLEANUP update mock, browser and owned application state removed');
  }
}
main().catch(error=>{console.error(error.message);process.exitCode=1;});
