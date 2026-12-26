'use strict';
// Test links and state only; no donation request or external site is opened.
const assert=require('node:assert/strict'),fs=require('node:fs/promises');
const path=require('node:path'),os=require('node:os');
const {spawn}=require('node:child_process');
const {chromium}=require('playwright');
const root=path.resolve(__dirname,'..'),binary=root+'/var/target/debug/joblane';
const port=10590,origin=`http://127.0.0.1:${port}`;
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms));
(async()=>{
  const base=await fs.mkdtemp(path.join(os.tmpdir(),'joblane-support-'));
  const evidence=process.env.JOBLANE_EVIDENCE_DIR||root+'/var/evidence';
  await fs.mkdir(evidence,{recursive:true});
  let server,browser,output='';
  async function stop(){if(server&&server.exitCode===null){const done=new Promise(resolve=>server.once('exit',resolve));server.kill('SIGINT');await done;}}
  try{
    browser=await chromium.launch({headless:true,chromiumSandbox:true,executablePath:process.env.CHROMIUM_PATH||'/usr/bin/google-chrome'});
    for(const [label,url] of [['hidden',''],['shown','https://example.org/support']]){
      output='';
      server=spawn(binary,[],{cwd:root,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_PORT:String(port),JOBLANE_STATE_DIR:base+'/state',JOBLANE_SECRETS_DIR:base+'/secrets',DONATE_URL:url},stdio:['ignore','pipe','pipe']});
      server.stdout.on('data',d=>output+=d);server.stderr.on('data',d=>output+=d);
      const deadline=Date.now()+15000;
      while(!output.includes(origin+'/?token=')){
        if(server.exitCode!==null||Date.now()>deadline)throw Error('Support fixture did not start');
        await delay(40);
      }
      const token=await fs.readFile(base+'/state/launch-token');
      // The native launch token is SHA-256 of the raw token file; reuse the printed URL privately.
      assert.ok(token.length>0);
      const launch=output.match(new RegExp(origin.replaceAll('.','\\.')+'/\\?token=[a-f0-9]+'))[0];
      const ctx=await browser.newContext(),page=await ctx.newPage();
      await page.route('https://example.org/**',route=>route.abort());
      await page.goto(launch);await page.waitForSelector('#workspace:not([hidden])');
      const link=page.getByRole('link',{name:'Support this project',exact:true});
      assert.equal(await link.count(),url?1:0);
      if(url){
        assert.equal(await link.getAttribute('href'),url);
        assert.equal(await link.getAttribute('target'),'_blank');
        assert.equal(await link.getAttribute('rel'),'noopener noreferrer');
        await page.setViewportSize({width:390,height:844});
        const box=await link.boundingBox();assert.ok(box.x>=0&&box.x+box.width<=390);
        await page.screenshot({path:evidence+'/card-11-donate-mobile.png'});
        await page.setViewportSize({width:1280,height:900});
      }
      // Capture only the header: no private launch link, token, state path or personal data.
      await page.locator('header').screenshot({path:evidence+'/card-11-donate-'+label+'.png'});
      await ctx.close();await stop();
      console.log('PASS support link '+label+'; screenshot card-11-donate-'+label+'.png');
    }
    output='';
    server=spawn(binary,[],{cwd:root,env:{...process.env,JOBLANE_MODE:'local',JOBLANE_PORT:String(port),JOBLANE_STATE_DIR:base+'/state',JOBLANE_SECRETS_DIR:base+'/secrets',DONATE_URL:'http://example.org/support'},stdio:['ignore','pipe','pipe']});
    server.stderr.on('data',d=>output+=d);
    const code=await new Promise(resolve=>server.once('exit',resolve));
    assert.notEqual(code,0);assert.match(output,/DONATE_URL must be an https URL/);
    console.log('PASS non-HTTPS support setting refuses startup; no external page was opened');
  }finally{
    if(browser)await browser.close();await stop();await fs.rm(base,{recursive:true,force:true});
    console.log('CLEANUP support fixture state, secrets, browser and owned server removed');
  }
})().catch(error=>{console.error(error.message);process.exitCode=1;});
