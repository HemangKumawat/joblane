'use strict';
// Shared synthetic flow for the local regression and RRSI measurements. No network provider calls.
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const {chromium}=require('playwright');
const {pdf,lines}=require('../tests/synthetic-pdf.cjs');
const root=require('node:path').resolve(__dirname,'..');
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
async function flow(origin,{evidence=false,stateDir=process.env.JOBLANE_STATE_DIR}={}){
  const browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  try {
    const ctx=await browser.newContext({viewport:{width:1440,height:1100}}),page=await ctx.newPage();
    async function req(path,method='GET',data,expected=200){const r=await ctx.request.fetch(origin+path,{method,headers:{Origin:origin,'X-Joblane-Launch':token},...(data===undefined?{}:{data})});assert.equal(r.status(),expected,await r.text());return expected===200?r.json():null;}
    async function until(fn){for(let i=0;i<250;i++){const v=await fn();if(v)return v;await sleep(100);}throw Error('Local synthetic flow timed out');}
    const token=require('node:crypto').createHash('sha256').update(await fs.readFile(stateDir+'/launch-token')).digest('hex');
    await page.goto(origin+'/?token='+token);
    await page.goto(origin+'/applications');await page.locator('#workspace').waitFor({state:'visible'});
    assert.equal(await page.locator('#login').isVisible(),false);assert.equal(await page.locator('#logout').isVisible(),false);
    assert.equal((await req('/api/session')).local_mode,true);
    const hostile=await ctx.request.post(origin+'/api/jobs',{headers:{Origin:'https://hostile.invalid'},data:{scenario:'none'}});assert.equal(hostile.status(),403);
    const host=await ctx.request.get(origin+'/api/session',{headers:{Host:'hostile.invalid'}});assert.equal(host.status(),403);
    await page.locator('#application-cv').setInputFiles({name:'Synthetic_CV.pdf',mimeType:'application/pdf',buffer:pdf(lines)});
    await page.locator('.fixture-link[data-kind="greenhouse"]').click();
    for(const [key,value] of Object.entries({name:'Alex Example',email:'alex@example.invalid',phone:'+49 (0) 30 1234 5678',cover:'I used Python microscopy at Example Laboratory.',answers:'Only invented facts.',facts:'Python microscopy at Example Laboratory.'}))await page.locator('#application-'+key).fill(value);
    await page.locator('#synthetic-consent').check();
    const created=page.waitForResponse(r=>r.url()===origin+'/api/applications'&&r.request().method()==='POST');await page.locator('#check-cv').click();const response=await created;assert.equal(response.status(),200,await response.text());let app=await response.json();
    assert.equal(app.report.fields.email,'alex@example.invalid');await page.locator('#ats-report').waitFor({state:'visible'});
    if(evidence){await fs.mkdir(root+'/var/evidence',{recursive:true});await page.screenshot({path:root+'/var/evidence/card-6-local-ats.png',fullPage:true});}
    const ap='/api/applications/'+app.id;await req(ap+'/fill','POST',{});
    app=await until(async()=>{const a=await req(ap);if(a.status==='failed')throw Error(JSON.stringify(a));return a.status==='review'?a:false;});
    await req(ap+'/approve','POST',{hash:app.hash});await req(ap+'/send','POST',{hash:app.hash});
    await until(async()=>{const a=await req(ap);return a.status==='submitted'?a:false;});
    const job=await req('/api/jobs','POST',{scenario:'challenge'});
    let run=await until(async()=>{const j=await req('/api/jobs/'+job.id);return j.status==='paused'?j:false;});
    const ep='/api/jobs/'+run.id+'/pages/'+run.page;
    const reference=await ctx.newPage();await reference.setViewportSize({width:1000,height:700});await reference.goto(run.origin+'/fixture/challenge');await reference.locator('#name').fill('Alex Example');await reference.locator('#email').fill('alex@example.invalid');
    const point=await reference.locator('#human').evaluate(el=>{const r=el.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2};});await reference.close();
    const view=await req(ep+'/connect','POST',{});await req(ep+'/input','POST',{view:view.view,input:{kind:'click',...point}});
    await sleep(500);
    await req(ep+'/resume','POST',{view:view.view});await until(async()=>{const j=await req('/api/jobs/'+job.id);return j.status==='completed'?j:false;});
    let output='';page.on('websocket',ws=>{if(ws.url().endsWith('/terminal/ws'))ws.on('framereceived',frame=>{const b=Buffer.from(frame.payload);if(b[0]===48||b[0]===50)output+=b.subarray(1).toString();});});
    await page.goto(origin+'/workspace-terminal');await page.locator('#open-terminal').click();await until(()=>output.length>0);
    // Native PTY input/output through the authenticated same-origin WebSocket.
    await page.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').focus();
    await page.keyboard.type("printf 'LOCAL_%s_OK\\n' FLOW; printf persistent > saved-check.txt");await page.keyboard.press('Enter');await until(()=>output.includes('LOCAL_FLOW_OK'));
    if(evidence)await page.screenshot({path:root+'/var/evidence/card-6-local-terminal.png',fullPage:true});
    assert.equal((await req('/api/applications')).some(a=>a.id===app.id),true);
    return {application:app.id,job:job.id};
  } finally {await browser.close();}
}
module.exports={flow};
if(require.main===module)flow(process.argv[2],{evidence:process.argv.includes('--evidence')}).then(r=>console.log(JSON.stringify(r))).catch(e=>{console.error(e);process.exitCode=1;});
