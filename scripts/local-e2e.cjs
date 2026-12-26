'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs/promises'),{spawn}=require('node:child_process');
const root=require('node:path').resolve(__dirname,'..'),{flow}=require('./local-flow.cjs');
const {pdf,lines}=require('../tests/synthetic-pdf.cjs');
const state=root+'/var/local-e2e/'+require('node:crypto').randomUUID(),secrets='/tmp/joblane-local-'+require('node:crypto').randomUUID();
const port=10310,origin='http://127.0.0.1:'+port,multiState=state+'/multi-state',multiSecrets=secrets+'-multi';
let server,log='',freehireFixture,freehireUrl='',searchMode='result',searchHits=[],releaseSearch;
const searchData=require('../tests/fixtures/freehire-search.json');
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
async function start(extra={}){
  server=spawn(root+'/var/target/debug/joblane',[],{cwd:root,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_BIND:'127.0.0.1',JOBLANE_ORIGIN:origin,JOBLANE_PORT:String(port),JOBLANE_STATE_DIR:state,JOBLANE_SECRETS_DIR:secrets,JOBLANE_MOCK_AI:'1',JOBLANE_FREEHIRE_URL:freehireUrl,TOKIO_WORKER_THREADS:'2',...extra},stdio:['ignore','pipe','pipe']});
  server.stdout.on('data',b=>log+=b);server.stderr.on('data',b=>log+=b);
  for(let n=0;n<200;n++){if(server.exitCode!==null)throw Error(log);try{if([200,401].includes((await fetch(origin)).status))return;}catch{}await sleep(100);}throw Error('Startup timed out: '+log);
}
async function refused(extra){
  const p=spawn(root+'/var/target/debug/joblane',[],{env:{...process.env,JOBLANE_MODE:'local',JOBLANE_PORT:String(port),JOBLANE_ORIGIN:origin,JOBLANE_STATE_DIR:state,JOBLANE_SECRETS_DIR:secrets,...extra},stdio:['ignore','ignore','pipe']});
  let err='';p.stderr.on('data',b=>err+=b);assert.notEqual(await new Promise(r=>p.once('exit',r)),0);assert.match(err,/changing local\/multi mode/);
}
async function stop(){if(!server||server.exitCode!==null)return;const exit=new Promise(r=>server.once('exit',r));server.kill('SIGTERM');await exit;}
async function startSearchFixture(){
  freehireFixture=require('node:http').createServer((request,response)=>{
    searchHits.push({url:request.url,headers:request.headers,method:request.method});
    response.setHeader('Content-Type','application/json');
    if(searchMode==='503'){response.writeHead(503);response.end('{"error":"Synthetic unavailable"}');return;}
    if(searchMode==='redirect'&&!request.url.startsWith('/followed')){response.writeHead(302,{Location:'/followed'});response.end();return;}
    if(searchMode==='bad-json'){response.end('{"data":[');return;}
    if(searchMode==='bad-shape'){response.end('{"data":{},"meta":{}}');return;}
    if(searchMode==='oversized'){response.write(' '.repeat(2*1024*1024));response.end(' ');return;}
    const value=structuredClone(searchData);
    if(searchMode==='empty'){value.data=[];value.meta.total=0;}
    if(searchMode==='unsafe-url')value.data[0].url='javascript:alert(1)';
    if(searchMode==='literal'){value.data[0].title='<script>literal job title</script>';value.data[0].company='<b>Example Lab</b>';value.data[0].location='<img src=x onerror=alert(1)>';value.data[0].posted_at='2026-10-18T23:30:00Z';}
    if(searchMode==='saved'){value.data[0].description='€'.repeat(6000);value.data[0].url+='#application';value.data[0].posted_at='2000-01-01T00:00:00Z';value.data[0].location='Berlin\nRemote';value.data[0].company='Example Lab'+' Synthetic'.repeat(60);}
    if(searchMode==='large-valid')value.data[0].description='Synthetic description. '.repeat(10000);
    if(searchMode==='slow'){releaseSearch=()=>response.end(JSON.stringify(value));return;}
    response.end(JSON.stringify(value));
  });
  await new Promise((resolve,reject)=>{freehireFixture.once('error',reject);freehireFixture.listen(0,'127.0.0.1',resolve);});
  freehireUrl='http://127.0.0.1:'+freehireFixture.address().port+'/api/v1/agent/jobs/search';
}
async function discoveryChecks(cookie,token){
  const headers={Cookie:cookie,'X-Joblane-Launch':token,Origin:origin,'Content-Type':'application/json'};
  async function request(path,method='GET',data,expected=200){const r=await fetch(origin+path,{method,headers,...(data===undefined?{}:{body:JSON.stringify(data)})});assert.equal(r.status,expected,await r.clone().text());return r;}
  const endpoint='/api/discover/search?q=microscopy';
  assert.deepEqual(await(await request('/api/discover/settings')).json(),{enabled:false});
  const off=await(await request(endpoint,'GET',undefined,409)).text();assert.match(off,/Job search is off/);assert.equal(searchHits.length,0);
  console.log('PASS discovery consumer: toggle off; direct API → 409 "'+off+'"; fixture hits = 0');
  await request('/api/discover/settings','POST',{enabled:true,owner:'other'},422);assert.equal(searchHits.length,0);
  const browser=await require('playwright').chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  try{
    const page=await browser.newPage({viewport:{width:1100,height:900}}),errors=[];page.on('pageerror',e=>errors.push(e.message));
    await page.goto(origin+'/?token='+token);await page.goto(origin+'/find-jobs');
    await page.locator('#discover-status').filter({hasText:'Job search is off'}).waitFor();assert.equal(await page.locator('#discover-submit').isDisabled(),true);assert.equal(await page.locator('.intro').isVisible(),false);assert.equal(await page.locator('.layout').isVisible(),false);assert.equal(searchHits.length,0);
    await page.goto(origin+'/settings');const toggle=page.locator('#discovery-enabled');await toggle.waitFor({state:'visible'});assert.equal(await toggle.isChecked(),false);
    assert.match(await page.locator('#discovery-help').innerText(),/Your search words go to freehire.me \(third party, its terms apply\)/);
    await toggle.check();await page.locator('#discovery-setting-status').filter({hasText:'Job search is on.'}).waitFor();
    assert.deepEqual(await(await request('/api/discover/settings')).json(),{enabled:true});assert.equal(searchHits.length,0);
    for(const query of ['', 'x'.repeat(201), '%0Aword'])await request('/api/discover/search?q='+query,'GET',undefined,400);
    await request(endpoint+'&owner=other','GET',undefined,400);assert.equal(searchHits.length,0);
    await page.goto(origin+'/find-jobs');await page.locator('#discover-status').filter({hasText:'Enter words'}).waitFor();
    const storage=()=>page.evaluate(()=>({local:{...localStorage},session:{...sessionStorage}})),storedBefore=await storage();
    async function search(mode,message){
      searchMode=mode;const before=searchHits.length;
      await page.locator('#discover-words').fill('microscopy & optics');await page.locator('#discover-submit').click();
      await page.waitForFunction(expected=>document.getElementById('discover-status').textContent===expected,message);
      assert.equal(await page.locator('#discover-submit').isDisabled(),false);assert.equal(searchHits.length,before+1);
      console.log('PASS discovery browser: '+mode+' → "'+await page.locator('#discover-status').innerText()+'"; fixture hits = '+(searchHits.length-before));
    }
    await search('empty','No results for these words');assert.equal(await page.locator('#discover-results article').count(),0);
    const first=searchHits[0],url=new URL(first.url,freehireUrl);
    assert.equal(first.method,'GET');assert.equal(url.pathname,'/api/v1/agent/jobs/search');assert.equal(url.searchParams.get('q'),'microscopy & optics');assert.equal(url.searchParams.get('description_format'),'text');assert.equal(url.searchParams.get('limit'),'25');assert.equal(url.searchParams.get('offset'),'0');
    assert.equal(first.headers['user-agent'],'Joblane/'+require('../package.json').version+' (freehire search)');
    for(const name of ['cookie','authorization','x-joblane-launch','x-joblane-phone-proof'])assert.equal(first.headers[name],undefined);
    await search('503','freehire.me returned HTTP 503. Try again later.');assert.equal(await page.locator('#discover-results article').count(),0);
    for(const mode of ['bad-json','bad-shape','unsafe-url'])await search(mode,'Malformed reply from freehire.me. Try again later.');
    await search('redirect','freehire.me returned HTTP 302. Try again later.');
    await search('oversized','freehire.me reply is too large (limit 2 MiB). Narrow your search words.');
    for(const mode of ['result','large-valid'])await search(mode,'Showing 1 of 1 jobs.');
    const row=page.locator('#discover-results article');assert.match(await row.innerText(),/Synthetic microscopy role[\s\S]*Company: Example Lab[\s\S]*Location: Berlin[\s\S]*Posted: date not stated/);
    assert.equal(await row.getAttribute('data-job-key'),'example-lab_synthetic-microscopy-role');assert.equal(await row.locator('a').getAttribute('href'),searchData.data[0].url);assert.equal(await row.locator('a').getAttribute('rel'),'noopener noreferrer');
    console.log('PASS discovery result consumer: '+JSON.stringify(await row.innerText())+'; job_key='+await row.getAttribute('data-job-key'));
    await search('literal','Showing 1 of 1 jobs.');assert.match(await row.innerText(),/<script>literal job title<\/script>/);assert.match(await row.innerText(),/Company: <b>Example Lab<\/b>/);assert.match(await row.innerText(),/Posted: 19 Oct 2026/);assert.equal(await row.locator('script,img,b').count(),0);
    await page.setViewportSize({width:390,height:844});assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);await fs.mkdir(root+'/var/evidence',{recursive:true});await page.screenshot({path:root+'/var/evidence/card-23-discovery-mobile.png',fullPage:true});
    searchMode='slow';releaseSearch=undefined;const pending=request(endpoint);
    try{
      for(let n=0;n<300&&!releaseSearch;n++)await sleep(50);assert.ok(releaseSearch,'fixture receives first request');
      const before=searchHits.length;await request(endpoint,'GET',undefined,429);assert.equal(searchHits.length,before);
    }finally{releaseSearch?.();await pending;}
    assert.deepEqual(await storage(),storedBefore);assert.deepEqual(errors,[]);
    await savedJobChecks(page,request);assert.deepEqual(errors,[]);
    await page.goto(origin+'/settings');await page.locator('#discovery-enabled').waitFor();await page.locator('#discovery-enabled').uncheck();await page.locator('#discovery-setting-status').filter({hasText:'Job search is off'}).waitFor();
    const before=searchHits.length;await request(endpoint,'GET',undefined,409);assert.equal(searchHits.length,before);
    await page.locator('#discovery-enabled').check();await page.locator('#discovery-setting-status').filter({hasText:'Job search is on.'}).waitFor();
    await page.goto(origin+'/find-jobs');await page.locator('#discover-status').filter({hasText:'Enter words'}).waitFor();
    await new Promise(resolve=>freehireFixture.close(resolve));
    await page.locator('#discover-words').fill('microscopy');await page.locator('#discover-submit').click();await page.locator('#discover-status').filter({hasText:'Could not reach freehire.me.'}).waitFor();assert.equal(searchHits.length,before);
    assert.equal(await page.locator('#discover-results article').count(),0);assert.deepEqual(errors,[]);
    console.log('PASS discovery browser: closed port → "'+await page.locator('#discover-status').innerText()+'"; no retry, no stored search, literal markup, Berlin posted date, 390px fit; concurrent search → 429; disabling again → 409 with 0 new hits');
  }finally{await browser.close();}
}
async function savedJobChecks(page,request){
  searchMode='saved';await page.locator('#discover-words').fill('saved jobs');await page.locator('#discover-submit').click();
  await page.locator('#discover-status').filter({hasText:'Showing 1 of 1 jobs.'}).waitFor();
  const save=page.locator('#discover-results').getByRole('button',{name:'Save job',exact:true});
  for(let n=0;n<2;n++){const done=page.waitForResponse(r=>r.url()===origin+'/api/saved-jobs'&&r.request().method()==='POST');await save.click();assert.equal((await done).status(),200);await page.locator('#saved-jobs-status').filter({hasText:'Job saved.'}).waitFor();}
  const jobs=async()=>await(await request('/api/saved-jobs')).json();
  let all=await jobs();assert.equal(all.length,1);const first=all[0];
  assert.match(first.id,/^[a-f0-9-]{36}$/);assert.equal(first.url,searchData.data[0].url);assert.equal(Buffer.byteLength(first.description),15999);assert.equal(first.description,'€'.repeat(5333));assert.equal(first.location,'Berlin Remote');assert.equal(first.company.length,500);
  const race={...searchData.data[0],title:'Concurrent job',job_key:'example-lab_concurrent-job',url:'https://example.invalid/concurrent'};
  const concurrent=await Promise.all([request('/api/saved-jobs','POST',race),request('/api/saved-jobs','POST',race)]);
  assert.equal((await concurrent[0].json()).id,(await concurrent[1].json()).id);assert.equal((await jobs()).length,2);
  const fallback={title:'URL fallback',url:'HTTPS://EXAMPLE.INVALID:443/fallback#first'};
  const fallbackJob=await(await request('/api/saved-jobs','POST',fallback)).json();
  assert.equal((await(await request('/api/saved-jobs','POST',{...fallback,url:'https://example.invalid/fallback#second'})).json()).id,fallbackJob.id);
  for(const body of [{...race,owner:'other'},{...race,job_key:'../escape'}])await request('/api/saved-jobs','POST',body,body.owner?422:400);
  for(const url of ['javascript:alert(1)','https://user:pass@example.invalid/job','https://example.invalid/\njob','https://example.invalid/'+'é'.repeat(1000)])await request('/api/saved-jobs','POST',{title:'Unsafe',url},400);
  await request('/api/saved-jobs/'+first.id+'/status','POST',{status:'automatic'},422);
  await request('/api/saved-jobs/'+first.id+'/status','POST',{status:'new',owner:'other'},422);
  const row=()=>page.locator('#saved-jobs article[data-id="'+first.id+'"]');
  await page.reload();await row().waitFor();assert.match(await row().innerText(),/More than 30 days old/);assert.equal(await page.locator('#discover-results').innerText(),'');
  for(const status of ['expired','applied','new']){
    await row().locator('select').selectOption(status);const done=page.waitForResponse(r=>r.url().endsWith('/'+first.id+'/status'));
    await row().getByRole('button',{name:'Update status'}).click();assert.equal((await done).status(),200);await row().getByText('Status: '+status,{exact:true}).waitFor();
  }
  await row().getByRole('button',{name:'Start application'}).click();await page.waitForURL(origin+'/applications');
  await page.waitForFunction(expected=>document.getElementById('application-job').value===expected,first.url);
  assert.equal(await page.locator('#application-job-text').inputValue(),first.description);assert.equal(await page.evaluate(()=>sessionStorage.getItem('joblane-saved-job')),null);
  assert.equal((await(await request('/api/saved-jobs/'+first.id)).json()).status,'new');
  await page.locator('#new-application').click();assert.equal(await page.locator('#application-job').inputValue(),'');assert.equal(await page.locator('#application-job-text').inputValue(),'');
  await page.goto(origin+'/find-jobs');await row().waitFor();await page.setViewportSize({width:390,height:844});assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
  await page.screenshot({path:root+'/var/evidence/card-24-saved-jobs-mobile.png',fullPage:true});
  const deleted=page.waitForResponse(r=>r.url().endsWith('/'+first.id)&&r.request().method()==='DELETE');await row().getByRole('button',{name:'Delete saved job'}).click();assert.equal((await deleted).status(),204);await row().waitFor({state:'detached'});
  await request('/api/saved-jobs/'+first.id,'GET',undefined,404);
  all=await jobs();const exported=await(await request('/api/account/export')).json();assert.deepEqual(exported.saved_jobs,all.slice().reverse());
  const raw=await fs.readFile(state+'/joblane.sqlite');assert.ok(!raw.includes(Buffer.from('Concurrent job')));
  for(const job of all)await request('/api/saved-jobs/'+job.id,'DELETE',undefined,204);
  for(let n=0;n<200;n++)await request('/api/saved-jobs','POST',{title:'Capacity '+n,job_key:'capacity_job-'+n});
  await request('/api/saved-jobs','POST',{title:'Capacity overflow',job_key:'capacity_overflow'},429);assert.equal((await jobs()).length,200);
  await request('/api/saved-jobs','POST',{title:'Capacity 0',job_key:'capacity_job-0'});assert.equal((await jobs()).length,200);
  for(const job of await jobs())await request('/api/saved-jobs/'+job.id,'DELETE',undefined,204);
  console.log('PASS saved jobs consumer: sequential + concurrent saves leave one row per identity; canonical URL fallback dedupes; 18000-byte UTF-8 description → 15999 bytes; fragment stripped; manual new/applied/expired; Start application prefills URL + text and New clears them; export contains saved_jobs; delete → 404; encrypted storage; 200-job cap refuses 201 without eviction; 390px fit');
}
async function crossPort(token){
  let captured={},browser;
  const sibling=require('node:http').createServer((request,response)=>{if(request.url==='/')captured=request.headers;response.end('Synthetic sibling port');});
  await new Promise((resolve,reject)=>{sibling.once('error',reject);sibling.listen(port+2,'127.0.0.1',resolve);});
  try{
    browser=await require('playwright').chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
    const page=await browser.newPage();await page.goto(origin+'/?token='+token);
    const other='http://127.0.0.1:'+(port+2);
    await page.goto(other);
    await page.evaluate(()=>fetch('/favicon.ico')); // Subresource headers must not replace the navigation evidence.
    assert.match(captured.cookie,/joblane_local=/);assert.equal(captured['x-joblane-launch'],undefined,'proof never sent to another origin');
    assert.equal((await fetch(origin+'/api/session',{headers:{Cookie:captured.cookie,Origin:origin,'Sec-Fetch-Site':'same-origin'}})).status,401,'a sibling server cannot replay the stolen cookie');
    assert.equal(captured.referer,undefined);assert.equal(await page.evaluate(()=>sessionStorage.getItem('joblane-local')),null);
    console.log('PASS real sibling port receives the shared cookie, never its origin proof; replay with forged Origin/Fetch Metadata still denied');
  }finally{await browser?.close();await new Promise(resolve=>sibling.close(resolve));}
}
async function applications(cookie,token){
  const headers={Cookie:cookie,'X-Joblane-Launch':token,Origin:origin,'Content-Type':'application/json'};
  async function request(path,method='GET',data,expected=200){const r=await fetch(origin+path,{method,headers,...(data===undefined?{}:{body:JSON.stringify(data)})});assert.equal(r.status,expected,await r.clone().text());return r;}
  const input={filename:'Synthetic_CV.pdf',cv_base64:pdf(lines).toString('base64'),job_url:'https://example.invalid/job',fields:{name:'Alex Example',email:'alex@example.invalid',phone:''},synthetic_only:true};
  const session=await(await request('/api/session')).json();assert.equal(session.synthetic_only,false);
  const savedProfile={fields:input.fields,confirmed_facts:'Local typed spectroscopy fact.',languages:[{language:'English',level:'C2'}],work_permit:{country:'Exampleland',authorized_to_work:'unspecified',requires_sponsorship:'unspecified',eu_citizen:'unspecified'},synthetic_only:false};
  await request('/api/profile','PUT',savedProfile);assert.deepEqual(await(await request('/api/profile')).json(),savedProfile);
  console.log('PASS local profile PUT synthetic_only:false → 200; authenticated GET preserves typed facts and unconfirmed work-permit answers');
  const consent=await(await request('/api/applications','POST',{...input,synthetic_only:false},400)).text();assert.equal(consent,'Tick the consent box to continue.');
  const browser=await require('playwright').chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  try{
    const page=await browser.newPage();await page.goto(origin+'/?token='+token);await page.goto(origin+'/applications');await page.locator('#workspace').waitFor({state:'visible'});
    assert.equal(await page.locator('#application-cv').getAttribute('accept'),'.pdf');assert.equal(await page.locator('#delete-application').textContent(),'Delete application');
    await page.waitForFunction(()=>document.getElementById('profile-status').textContent==='Profile loaded.');await page.locator('#new-application').click();
    await page.waitForFunction(()=>document.getElementById('application-facts').value.includes('Local typed spectroscopy fact.'));
    assert.equal(await page.locator('#application-name').inputValue(),savedProfile.fields.name);assert.doesNotMatch(await page.locator('#application-facts').inputValue(),/Authorized to work:|Requires employer sponsorship:|EU citizen:/);
    await page.locator('#application-job').fill(input.job_url);await page.locator('#application-name').fill(input.fields.name);await page.locator('#application-email').fill(input.fields.email);await page.locator('#synthetic-consent').check();await page.locator('#check-cv').click();
    await page.locator('#notice').filter({hasText:'Choose a CV PDF first.'}).waitFor({state:'visible'});
  }finally{await browser.close();}
  console.log(`PASS local consumer: session synthetic_only=${session.synthetic_only}; POST without consent → 400 "${consent}"; accept=.pdf; real-mode form wording`);
  const manual=await(await request('/api/applications','POST',{...input,filename:'Quiet_70_CV.pdf',confirmed_facts:savedProfile.confirmed_facts})).json(),trackingPath='/api/applications/'+manual.id;
  const date=new Date(Date.now()-70*86400000).toISOString().slice(0,10);
  const applied=await(await request(trackingPath+'/applied','POST',{date,note:'Local manual application.'})).json();assert.equal(applied.permission.allowed,false);assert.equal(applied.tracking.stage,'applied');
  await request(trackingPath,'PUT',input,409);await request(trackingPath+'/fill','POST',{},409);
  const prepared=await(await request(trackingPath+'/terminal','POST',{})).json(),contextHome=state+'/workers/local/home';assert.equal(prepared.path,'joblane/applications/'+manual.id+'/');
  for(const name of ['AGENTS.md','CLAUDE.md','GEMINI.md'])assert.match(await fs.readFile(contextHome+'/'+name,'utf8'),/Never invent/);
  assert.equal(await fs.readFile(contextHome+'/'+prepared.path+'facts.txt','utf8'),manual.input.confirmed_facts);
  await fs.writeFile(contextHome+'/joblane/facts-to-confirm.md','A proposed local fact.\n');assert.deepEqual((await(await request('/api/terminal/facts')).json()).lines,['A proposed local fact.']);assert.deepEqual(await(await request('/api/profile')).json(),savedProfile);await fs.writeFile(contextHome+'/joblane/facts-to-confirm.md','');
  console.log('PASS local terminal context: three rules, Prepare path and facts file verified; inbox read leaves My profile unchanged; export starts successfully');
  const exported=await(await request('/api/account/export')).json();assert.deepEqual(exported.applications.find(value=>value.id===manual.id).tracking,applied.tracking);
  await dashboardChecks(request,token,applied,input);
  await replyChecks(request,token,input);
  const message=await(await request(trackingPath+'/draft','POST',{kind:'followup'})).json();
  assert.equal(message.tracking.drafts[0].language,'en');assert.ok(message.tracking.drafts[0].text.includes(savedProfile.confirmed_facts));
  const sentMessage=await(await request(trackingPath+'/tracking','POST',{followup_sent:true,draft_id:message.tracking.drafts[0].id})).json();assert.equal(sentMessage.tracking.followup_sent,1);
  const withDraft=await(await request('/api/account/export')).json();assert.deepEqual(withDraft.applications.find(value=>value.id===manual.id).tracking,sentMessage.tracking);
  console.log('PASS local draft consumer: no-provider follow-up uses exact saved facts, I sent this records once, private export includes draft text and sent count; employer automation stays off');
  await request(trackingPath,'DELETE',undefined,204);await assert.rejects(fs.access(contextHome+'/'+prepared.path));
  console.log('PASS local tracking: I applied myself accepts a 70-day-old date; revise/fill → 409; private account export retains the applied date and note; real-site automation remains off');
  const existing=await(await request('/api/applications')).json(),extras=[];
  try{
    for(let n=existing.length+1;n<=50;n++){
      const value=await(await request('/api/applications','POST',{...input,job_url:input.job_url+'/'+n})).json();extras.push(value.id);assert.equal(value.permission.allowed,false);
      if(n===21){const pack=await(await request('/api/applications/'+value.id+'/documents/pack')).json();assert.equal(pack.synthetic_only,false);console.log(`PASS local consumer: application 21 → 200; manual pack synthetic_only=${pack.synthetic_only}`);}
    }
    const limit=await(await request('/api/applications','POST',input,429)).text();assert.match(limit,/fifty/);console.log(`PASS local consumer: application 50 → 200; application 51 → 429 "${limit}"`);
  }finally{for(const id of extras)await request('/api/applications/'+id,'DELETE',undefined,204);}
  assert.equal((await(await request('/api/applications')).json()).length,existing.length);
}
async function replyChecks(request,token,input){
  const json=async(path,method='GET',data)=>(await request(path,method,data)).json();
  const values=[];
  const browser=await require('playwright').chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  try{
    for(const filename of ['Reply_CV.pdf','Other_reply_CV.pdf']){
      const value=await json('/api/applications','POST',{...input,filename});values.push(value);
      await json('/api/applications/'+value.id+'/applied','POST',{date:new Date().toISOString().slice(0,10)});
    }
    const path='/api/applications/'+values[0].id,before=await json(path);
    const page=await browser.newPage(),errors=[];page.on('pageerror',e=>errors.push(e.message));
    await page.context().grantPermissions(['clipboard-read','clipboard-write'],{origin});
    await page.goto(origin+'/?token='+token);await page.goto(origin+'/applications');
    const row=id=>page.locator('#applications-list .run-item[data-id="'+id+'"]');
    await row(values[0].id).click();await page.locator('#reply-form').waitFor({state:'visible'});
    const storage=()=>page.evaluate(()=>({local:{...localStorage},session:{...sessionStorage}}));
    const storedBefore=await storage(),posts=[];
    page.on('request',r=>{if(r.method()==='POST')posts.push({url:r.url(),body:r.postDataJSON()});});
    const text=page.locator('#reply-text'),stage=page.locator('#reply-stage'),apply=page.locator('#apply-reply'),suggestion=page.locator('#reply-suggestion');
    for(const [email,expected,reason] of [
      ['We are moving forward with other candidates.','rejected','Suggested stage'],
      ['Wir laden Sie zum Vorstellungsgespräch ein.','interview','Suggested stage'],
      ['Wir bieten Ihnen die Stelle an.','offer','Suggested stage'],
      ['Your offer letter. You were not selected.','','Decide yourself'],
      ['Thank you for your application.','','Decide yourself']
    ]){
      await text.fill(email);assert.equal(await stage.inputValue(),expected);assert.match(await suggestion.innerText(),new RegExp(reason));
      assert.equal(await apply.isDisabled(),!expected);
    }
    const email='Recruiter: Casey Example <casey@example.invalid>\nPrivate reply marker REPLY_ONLY_19. We would like to schedule a call.';
    await text.fill('');await page.evaluate(value=>navigator.clipboard.writeText(value),email);await text.focus();await page.keyboard.press('Control+V');
    assert.equal(await text.inputValue(),email);assert.equal(await stage.inputValue(),'interview');
    const note='I chose the offer stage after my own follow-up.';await page.locator('#reply-note').fill(note);await stage.selectOption('offer');
    // Let two real polling requests run; classification and note editing must remain read-only.
    for(let n=0;n<2;n++)await page.waitForResponse(r=>r.url()===origin+'/api/applications'&&r.request().method()==='GET');
    assert.deepEqual(posts,[]);assert.deepEqual(await json(path),before);assert.deepEqual(await storage(),storedBefore);
    assert.equal(await stage.inputValue(),'offer','polling preserves the person\'s explicit choice');
    console.log('PASS reply no-write consumer: real clipboard paste + typed note + manual stage choice; page.on(request) POSTs=[]; GET before/after deep-equal; localStorage/sessionStorage unchanged');
    const saved=page.waitForResponse(r=>r.url()===origin+path+'/tracking'&&r.request().method()==='POST');await apply.click();assert.equal((await saved).status(),200);
    await page.waitForFunction(()=>document.getElementById('reply-text').value===''&&!document.getElementById('reply-fields').disabled);
    const after=await json(path);assert.equal(after.tracking.stage,'offer');
    assert.equal(after.tracking.stages.length,before.tracking.stages.length+1);assert.deepEqual(after.tracking.stages.slice(0,-1),before.tracking.stages);assert.equal(after.tracking.stages.at(-1).stage,'offer');
    assert.equal(after.tracking.notes.length,before.tracking.notes.length+1);assert.deepEqual(after.tracking.notes.slice(0,-1),before.tracking.notes);assert.equal(after.tracking.notes.at(-1).text,note);
    assert.deepEqual({...after,tracking:before.tracking},before);assert.doesNotMatch(JSON.stringify(after),/REPLY_ONLY_19|casey@example/);
    assert.deepEqual(posts,[{url:origin+path+'/tracking',body:{stage:'offer',note}}]);assert.deepEqual(await storage(),storedBefore);
    assert.equal(await stage.inputValue(),'');assert.equal(await apply.isDisabled(),true);assert.equal(await page.locator('#reply-note').inputValue(),'');
    console.log('PASS reply Apply consumer: exactly one POST /tracking {stage:"offer",note:"I chose the offer stage after my own follow-up."}; one appended stage and typed note; pasted email absent; transient fields cleared');
    await text.fill('We are moving forward with other candidates.');assert.match(await suggestion.innerText(),/Decide yourself.*final outcome/);assert.equal(await stage.inputValue(),'');assert.equal(await apply.isDisabled(),true);
    await page.locator('#reply-note').fill('Unsaved transient note.');
    await fs.mkdir(root+'/var/evidence',{recursive:true});await page.locator('#reply-form').screenshot({path:root+'/var/evidence/card-19-reply.png'});
    await row(values[1].id).click();assert.equal(await text.inputValue(),'');assert.equal(await page.locator('#reply-note').inputValue(),'');
    await text.fill('Please schedule a call.');await page.reload();await row(values[1].id).click();assert.equal(await text.inputValue(),'');
    await text.fill('Please schedule a call.');await page.locator('#new-application').click();assert.equal(await text.inputValue(),'');
    assert.equal(posts.length,1);assert.deepEqual(await json(path),after);assert.deepEqual(errors,[]);
    console.log('PASS reply conflict consumer: mixed signals and a rejection against an existing offer show Decide yourself with no selection; switching application, reload and New clear the email; no extra POST or browser error');
  }finally{await browser.close();for(const value of values)await request('/api/applications/'+value.id,'DELETE',undefined,204);}
}
async function dashboardChecks(request,token,manual,input){
  const created=[],base=await(await request('/api/applications')).json();
  assert.ok(base.every(v=>v.tracking.stage==='applied'));
  const json=async(path,method='GET',data)=>(await request(path,method,data)).json();
  const path=id=>'/api/applications/'+id;
  async function seed(name,stages=[]){
    let value=await json('/api/applications','POST',{...input,filename:name+'_CV.pdf'});created.push(value.id);
    if(stages.length){
      value=await json(path(value.id)+'/applied','POST',{date:new Date(Date.now()-70*86400000).toISOString().slice(0,10)});
      for(const stage of stages)if(stage!=='applied')value=await json(path(value.id)+'/tracking','POST',{stage});
    }
    return value;
  }
  const browser=await require('playwright').chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  try{
    const page=await browser.newPage({timezoneId:'Europe/Berlin'}),errors=[];page.on('pageerror',e=>errors.push(e.message));
    const now=new Date();now.setUTCHours(23,30,0,0);await page.clock.setFixedTime(now);
    await page.goto(origin+'/?token='+token);await page.goto(origin+'/applications');await page.locator('#workspace').waitFor({state:'visible'});
    await page.waitForFunction(()=>document.getElementById('rejection-rate').textContent==='Rejection rate: — (no final outcomes)');
    const draft=await seed('Draft_deadline'),interview=await seed('Interview',['interview']),offer=await seed('Offer',['offer']),hired=await seed('Hired',['offer']);
    const rejected=await seed('Rejected_after_offer',['offer','rejected']),noResponse=await seed('No_response',['no_response']),withdrawn=await seed('Withdrawn',['withdrawn']),noted=await seed('Recent_note',['applied']);
    await json(path(noted.id)+'/tracking','POST',{note:'Recent contact keeps this application active.'});
    const row=id=>page.locator('#applications-list .run-item[data-id="'+id+'"]');
    const quiet=id=>page.locator('#quiet-applications .quiet-application[data-id="'+id+'"]');
    await row(hired.id).click();assert.equal(await page.locator('#application-hired').isVisible(),false);
    await page.locator('#tracking-stage').selectOption('hired');
    const hireSaved=page.waitForResponse(r=>r.url()===origin+path(hired.id)+'/tracking'&&r.request().method()==='POST');
    await page.locator('#save-tracking-stage').click();assert.equal((await hireSaved).status(),200);
    const congratulations=page.locator('#application-tracking #application-hired');await congratulations.waitFor({state:'visible'});
    assert.match(await congratulations.innerText(),/Congratulations/);
    const support=congratulations.getByRole('link',{name:'Support this project',exact:true});assert.equal(await support.count(),1);assert.equal(await support.getAttribute('href'),'https://example.org/support');assert.equal(await support.getAttribute('rel'),'noopener noreferrer');
    await row(offer.id).click();assert.equal(await congratulations.isVisible(),false);
    const counts=[base.length+7,4,3,1];
    await page.waitForFunction(expected=>['applied','interview','offer','hired'].every((s,i)=>Number(document.getElementById('funnel-'+s).textContent)===expected[i]),counts);
    assert.equal(await page.locator('#rejection-rate').innerText(),'Rejection rate: 50% (2 / 4 final outcomes)');
    console.log('PASS dashboard funnel: Applied → Interview → Offer → Hired = '+counts.join(' → ')+'; rejected-after-offer retains stages reached; drafted excluded; rejection rate 50% (2 / 4 final outcomes), with offers unresolved and withdrawals outside the numerator');
    console.log('PASS hired consumer: Save stage → hired; congratulations has its own scoped Support link; selecting an offer hides it');
    const today=await page.evaluate(()=>new Date().toLocaleDateString('sv-SE'));
    const date=offset=>new Date(Date.parse(today)+offset*86400000).toISOString().slice(0,10);
    await row(draft.id).click();await page.locator('#tracking-deadline').fill(today);
    const deadlineSaved=page.waitForResponse(r=>r.url()===origin+path(draft.id)+'/tracking'&&r.request().method()==='POST');
    await page.locator('#save-tracking-deadline').click();assert.equal((await deadlineSaved).status(),200);
    assert.equal((await json(path(draft.id))).tracking.deadline,today);
    for(const [deadline,label,urgency] of [[today,'Due today · '+today,'soon'],[date(-1),'Deadline passed · '+date(-1),'past'],[date(7),'Due in 7 days · '+date(7),'soon'],[date(8),'Deadline · '+date(8),'future']]){
      await json(path(draft.id)+'/tracking','POST',{deadline});
      const badge=row(draft.id).locator('.deadline-badge').filter({hasText:label});await badge.waitFor({state:'visible'});assert.equal(await badge.getAttribute('data-urgency'),urgency);
    }
    const sent=[[manual,date(-1)],[offer,date(3)]];
    for(const [value,deadline] of sent)await json(path(value.id)+'/tracking','POST',{deadline});
    for(const [value,deadline] of sent){
      const badge=row(value.id).locator('.deadline-badge').filter({hasText:'Deadline · '+deadline});await badge.waitFor({state:'visible'});assert.equal(await badge.getAttribute('data-urgency'),'future');
    }
    await page.locator('#tracking-deadline').fill('');await page.locator('#save-tracking-deadline').click();
    await row(draft.id).locator('.deadline-badge').waitFor({state:'detached'});assert.equal((await json(path(draft.id))).tracking.deadline,null);
    console.log('PASS deadline consumer: drafted application saves a local-calendar deadline; today, 7-day, 8-day and passed badges render; sent applications show the date without urgency; empty deadline clears persisted date and badge');
    await page.locator('#quiet-sweep summary').click();await quiet(manual.id).waitFor({state:'visible'});
    assert.equal(await quiet(noted.id).count(),0);assert.equal(await quiet(offer.id).count(),0);
    let dialog=page.waitForEvent('dialog'),click=quiet(manual.id).getByRole('button',{name:'Mark no response'}).click();
    let confirmation=await dialog;assert.match(confirmation.message(),/Quiet_70_CV.pdf/);await confirmation.dismiss();await click;
    assert.equal((await json(path(manual.id))).tracking.stage,'applied');assert.equal(await quiet(manual.id).count(),1);
    await page.clock.setFixedTime(new Date((manual.tracking.applied_at+60*86400)*1000-1000));
    await page.waitForFunction(id=>!document.querySelector('#quiet-applications [data-id="'+id+'"]'),manual.id);
    await page.clock.setFixedTime(new Date((manual.tracking.applied_at+60*86400)*1000));await quiet(manual.id).waitFor({state:'visible'});
    const marked=page.waitForResponse(r=>r.url()===origin+path(manual.id)+'/tracking'&&r.request().method()==='POST');
    dialog=page.waitForEvent('dialog');click=quiet(manual.id).getByRole('button',{name:'Mark no response'}).click();confirmation=await dialog;await confirmation.accept();await click;
    assert.equal((await marked).status(),200);assert.equal((await json(path(manual.id))).tracking.stage,'no_response');await quiet(manual.id).waitFor({state:'detached'});
    await page.waitForFunction(()=>document.getElementById('rejection-rate').textContent==='Rejection rate: 60% (3 / 5 final outcomes)');
    console.log('PASS quiet consumer: 70-day-old application offered; recent note excluded; cancel keeps applied; 59 days 23:59:59 excluded, exactly 60 days included; confirmed Mark writes no_response and removes candidate; rejection rate becomes 60% (3 / 5)');
    await page.clock.setFixedTime(new Date(Date.now()+61*86400000));await quiet(interview.id).waitFor({state:'visible'});await quiet(noted.id).waitFor({state:'visible'});
    for(const value of [draft,offer,hired,rejected,noResponse,withdrawn,manual])assert.equal(await quiet(value.id).count(),0);
    await row(hired.id).click();await congratulations.waitFor({state:'visible'});
    await fs.mkdir(root+'/var/evidence',{recursive:true});await page.locator('#application-tracking').screenshot({path:root+'/var/evidence/card-18-hired.png'});
    await page.setViewportSize({width:390,height:844});assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await page.locator('#application-overview').screenshot({path:root+'/var/evidence/card-18-dashboard-mobile.png'});assert.deepEqual(errors,[]);
    console.log('PASS quiet stage filter: after another 61 days, applied and interview are offered; old offer, hired, rejected, no_response, withdrawn and unsent draft stay excluded; mobile dashboard fits 390px; no browser errors');
  }finally{await browser.close();for(const id of created)await request(path(id),'DELETE',undefined,204);}
}
async function main(){
  try{await fetch(origin);throw Error('Test port busy');}catch(e){if(e.message==='Test port busy')throw e;}
  try{
    await startSearchFixture();
    await start({DONATE_URL:'https://example.org/support'});
    for(const path of ['/','/applications','/find-jobs','/api/discover/settings','/api/discover/search?q=microscopy','/api/saved-jobs','/api/saved-jobs/unknown','/api/session','/api/applications','/terminal/','/app.js','/reply.js','/discover.js'])assert.equal((await fetch(origin+path)).status,401);
    assert.equal((await fetch(origin+'/?token=wrong')).status,401);
    const wsStatus=await new Promise((resolve,reject)=>{const socket=require('node:net').connect(port,'127.0.0.1',()=>socket.write(`GET /terminal/ws HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: ${origin}\r\n\r\n`));socket.once('data',d=>{socket.destroy();resolve(Number(d.toString().split(' ')[1]));});socket.once('error',reject);});assert.equal(wsStatus,401);
    const tokenBytes=await fs.readFile(state+'/launch-token'),token=require('node:crypto').createHash('sha256').update(tokenBytes).digest('hex');assert.equal(tokenBytes.length,32);assert.equal((await fs.stat(state+'/launch-token')).mode&0o777,0o600);
    const launch=await fetch(origin+'/?token='+token,{redirect:'manual'});assert.equal(launch.status,303);const cookie=launch.headers.get('set-cookie');assert.match(cookie,/HttpOnly/);assert.match(cookie,/SameSite=Strict/);assert.equal(launch.headers.get('location'),'/#local='+token);
    assert.equal((await fetch(origin+'/api/session',{headers:{Cookie:cookie}})).status,401,'a cookie leaked to another loopback port cannot read private data');
    console.log('PASS launch token: missing/wrong token refuses UI/assets/API and WebSocket; cookie alone cannot access private data');
    await crossPort(token);
    await discoveryChecks(cookie,token);
    const result=await flow(origin,{evidence:true,stateDir:state});
    await applications(cookie,token);
    await assert.rejects(fs.access(secrets+'/invites.txt'));
    const commandLine=await fs.readFile('/proc/'+server.pid+'/net/tcp','utf8');assert.ok(commandLine.includes('0100007F:'+port.toString(16).toUpperCase()));
    console.log('PASS local mode: no login/invites; loopback, hostile Origin/Host rejection; CV upload, ATS report, approved mock apply, human robot-check handoff and real terminal');
    await stop();await start();assert.deepEqual(await fs.readFile(state+'/launch-token'),tokenBytes);assert.equal((await fetch(origin+'/api/session',{headers:{Cookie:cookie}})).status,401);const refreshed=await fetch(origin+'/?token='+token,{redirect:'manual'});const apps=await(await fetch(origin+'/api/applications',{headers:{Cookie:refreshed.headers.get('set-cookie'),'X-Joblane-Launch':token}})).json();assert.ok(apps.some(a=>a.id===result.application));assert.equal(await fs.readFile(state+'/workers/local/home/saved-check.txt','utf8'),'persistent');
    console.log('PASS restart preserves encrypted applications and terminal home');
    await stop();
    await refused({JOBLANE_MODE:'multi'});
    // The security direction: an account database (current or from before the mode row) never opens without sign-in.
    const multi={JOBLANE_STATE_DIR:multiState,JOBLANE_SECRETS_DIR:multiSecrets};
    await start({JOBLANE_MODE:'multi',JOBLANE_TEST_ACCOUNTS:'1',...multi});await stop();await refused(multi);
    const legacy=require('node:child_process').spawnSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);c.execute(\"DELETE FROM settings WHERE name='mode'\");c.commit()",multiState+'/joblane.sqlite']);assert.equal(legacy.status,0,String(legacy.stderr));
    await refused(multi);
    console.log('PASS mode changes refused both ways; current and legacy account databases never open as the no-login local workspace');
    // Old browser cookies must not regain shell access after a gateway restart.
    await start();
    const staleWs=await new Promise((resolve,reject)=>{const socket=require('node:net').connect(port,'127.0.0.1',()=>socket.write(`GET /terminal/ws HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: ${origin}\r\nCookie: ${cookie.split(';')[0]}\r\n\r\n`));socket.once('data',d=>{socket.destroy();resolve(Number(d.toString().split(' ')[1]));});socket.once('error',reject);});assert.equal(staleWs,401);
    console.log('PASS old-cookie PTY WebSocket upgrade refused after restart');
    const finalLaunch=await fetch(origin+'/?token='+token,{redirect:'manual'}),finalHeaders={Cookie:finalLaunch.headers.get('set-cookie'),'X-Joblane-Launch':token,Origin:origin,'Content-Type':'application/json'};
    assert.equal((await fetch(origin+'/api/saved-jobs',{method:'POST',headers:finalHeaders,body:JSON.stringify({title:'Privacy deletion',job_key:'privacy_deletion'})})).status,200);
    assert.equal((await fetch(origin+'/api/account',{method:'DELETE',headers:finalHeaders})).status,204);
    const purged=require('node:child_process').spawnSync('python3',['-c',"import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);assert c.execute('select count(*) from saved_jobs').fetchone()[0]==0",state+'/joblane.sqlite']);assert.equal(purged.status,0,String(purged.stderr));
    console.log('PASS saved jobs privacy consumer: save → 200; account DELETE → 204; saved_jobs rows = 0');

  }finally{releaseSearch?.();await stop();if(freehireFixture?.listening)await new Promise(resolve=>freehireFixture.close(resolve));for(const dir of [state,secrets,multiSecrets])await fs.rm(dir,{recursive:true,force:true});}
}
main().catch(e=>{console.error(e);process.exitCode=1;});
