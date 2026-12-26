'use strict';
// Runs a copied, standalone binary from an empty folder; all state is disposable.
const assert=require('node:assert/strict'),fs=require('node:fs/promises'),path=require('node:path'),os=require('node:os'),net=require('node:net'),crypto=require('node:crypto');
const {spawn,execFile,spawnSync}=require('node:child_process'),{promisify}=require('node:util');
const run=promisify(execFile),sleep=ms=>new Promise(r=>setTimeout(r,ms));
const root=path.resolve(__dirname,'..'),port=10440,origin=`http://127.0.0.1:${port}`;
let temporary,binary,server,env,log='',cookie,token,sockets=[];
async function until(fn,label){for(let i=0;i<150;i++){const result=await fn();if(result)return result;await sleep(100);}throw Error('Timed out: '+label+'\n'+log);}
async function req(route,method='GET',data){const r=await fetch(origin+route,{method,headers:{Cookie:cookie,'X-Joblane-Launch':token,Origin:origin,'Content-Type':'application/json'},...(data===undefined?{}:{body:JSON.stringify(data)})});assert.ok(r.ok,route+': '+r.status);return r.status===204?null:r.json();}
async function websocket(access=cookie,proof=token){
  const socket=net.connect(port,'127.0.0.1');sockets.push(socket);
  let data=Buffer.alloc(0),status,output='',closed=false;
  const write=text=>{const body=Buffer.from(text),mask=crypto.randomBytes(4),head=Buffer.alloc(body.length<126?6:8);head[0]=0x81;
    if(body.length<126){head[1]=0x80|body.length;mask.copy(head,2);}else{head[1]=0xfe;head.writeUInt16BE(body.length,2);mask.copy(head,4);}
    socket.write(Buffer.concat([head,Buffer.from(body.map((v,i)=>v^mask[i%4]))]));};
  socket.on('error',()=>{});socket.on('close',()=>closed=true);
  socket.on('connect',()=>socket.write(`GET /terminal/ws HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ${crypto.randomBytes(16).toString('base64')}\r\nSec-WebSocket-Protocol: tty, joblane.${proof}\r\nOrigin: ${origin}\r\nCookie: ${access}\r\n\r\n`));
  socket.on('data',chunk=>{
    data=Buffer.concat([data,chunk]);
    if(!status){const end=data.indexOf('\r\n\r\n');if(end<0)return;status=Number(data.toString().split(' ')[1]);data=data.subarray(end+4);}
    while(status===101&&data.length>=2){
      let size=data[1]&127,offset=2;if(size===126){if(data.length<4)return;size=data.readUInt16BE(2);offset=4;}if(size===127){if(data.length<10)return;size=Number(data.readBigUInt64BE(2));offset=10;}
      if(data.length<offset+size)return;const body=data.subarray(offset,offset+size),opcode=data[0]&15;
      if(opcode===8){socket.end();closed=true;}else if(opcode===2&&(body[0]===48||body[0]===50)){output+=body.subarray(1).toString();
        // Windows ConPTY asks for the cursor position and waits; xterm.js answers it in the real page.
        if(body[0]===48&&body.includes('\x1b[6n'))write('0\x1b[1;1R');}
      data=data.subarray(offset+size);
    }
  });
  await until(()=>status,'WebSocket handshake');
  return {status,get output(){return output;},get closed(){return closed;},close:()=>socket.destroy(),send:write};
}
async function launch(extra={}){
  server=spawn(binary,[],{cwd:path.dirname(binary),env:{...env,...extra},stdio:['ignore','pipe','pipe']});server.stdout.on('data',b=>log+=b);server.stderr.on('data',b=>log+=b);
  await until(async()=>{if(server.exitCode!==null)throw Error(log);try{return(await fetch(origin)).status===401;}catch{return false;}},'standalone startup');
  token=crypto.createHash('sha256').update(await fs.readFile(env.JOBLANE_STATE_DIR+'/launch-token')).digest('hex');
  const response=await fetch(origin+'/?token='+token,{redirect:'manual'});assert.equal(response.status,303);cookie=response.headers.get('set-cookie').split(';')[0];
}
async function stop(){if(server&&server.exitCode===null){await run(binary,['stop'],{env,timeout:15000});await until(()=>server.exitCode!==null,'owned shutdown');}}
async function main(){
  temporary=await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),'joblane-release-')));
  await fs.mkdir(path.join(temporary,'bin'));
  binary=path.join(temporary,'bin',process.platform==='win32'?'joblane.exe':'joblane');
  await fs.copyFile(path.resolve(process.env.JOBLANE_BINARY||root+'/var/target/debug/joblane'),binary);await fs.chmod(binary,0o755);
  env={...process.env,JOBLANE_MODE:'local',JOBLANE_BIND:'127.0.0.1',JOBLANE_ORIGIN:origin,JOBLANE_PORT:String(port),JOBLANE_STATE_DIR:path.join(temporary,'state'),JOBLANE_SECRETS_DIR:path.join(temporary,'keys'),TOKIO_WORKER_THREADS:'2'};delete env.JOBLANE_ROOT;
  await launch();
  assert.equal((await websocket('')).status,401);
  assert.equal((await websocket(cookie,'')).status,401,'a cookie stolen on a sibling port cannot open a terminal');
  assert.equal((await websocket(cookie,'0'.repeat(64))).status,401,'incorrect origin proof refused');
  for(const route of ['/','/terminal/','/terminal/xterm.js','/terminal/xterm.css','/terminal/addon-fit.js','/terminal/terminal.js','/terminal/licenses.txt'])assert.equal((await fetch(origin+route,{headers:{Cookie:cookie}})).status,200);
  console.log('PASS standalone binary serves embedded UI and pinned xterm without a checkout; unauthenticated upgrade refused');
  // The inspector sets its OS memory cap at entry (RLIMIT_DATA, macOS RLIMIT_AS, Windows Job Object); prove it starts natively.
  const inspected=spawnSync(binary,['--inspect-pdf'],{env,timeout:20000,input:JSON.stringify({cv_base64:(await fs.readFile(root+'/tests/rrsi/train-07-form.pdf')).toString('base64'),job_text:'Data Scientist'})});
  assert.equal(inspected.status,0,String(inspected.stderr));assert.ok(JSON.parse(inspected.stdout).report,'PDF report');
  console.log('PASS native PDF inspector applies its memory cap and reads a Form-based CV');
  const terminal=await websocket();assert.equal(terminal.status,101);
  terminal.send('1'+JSON.stringify({columns:93,rows:31}));
  const windows=process.platform==='win32';
  terminal.send('0'+(windows?"$env:MARKER='SAVED'; Write-Output ('NATIVE_'+'PTY_OK')":"export MARKER=SAVED; printf 'NATIVE_%s_OK\\n' PTY")+'\r');
  await until(()=>terminal.output.includes('NATIVE_PTY_OK'),'native PTY output');
  // Tokio retires idle blocking threads after 10 s; bubblewrap's --die-with-parent follows the spawning thread.
  if(process.env.JOBLANE_SANDBOX==='1'){await sleep(12000);terminal.send("0printf 'IDLE_%s\\n' OK\r");await until(()=>terminal.output.includes('IDLE_OK'),'sandboxed shell survives an idle spawner thread');}
  terminal.close();
  const reattached=await websocket();reattached.send('0'+(windows?"Write-Output ('STATE_'+$env:MARKER)":"printf 'STATE_%s\\n' \"$MARKER\"; stty size")+'\r');
  await until(()=>reattached.output.includes('STATE_SAVED'),'shell survives disconnect');
  if(!windows)await until(()=>reattached.output.includes('31 93'),'PTY resize');
  reattached.send('0'+(windows?"if (-not $env:JOBLANE_WORKER_TOKEN -and -not $env:JOBLANE_WORKER_KEY_FILE) { Write-Output ('CAPABILITY_'+'HIDDEN') }":"test -z \"$JOBLANE_WORKER_TOKEN$JOBLANE_WORKER_KEY_FILE\" && printf 'CAPABILITY_%s\\n' HIDDEN")+'\r');
  await until(()=>reattached.output.includes('CAPABILITY_HIDDEN'),'worker capability absent from shell environment');
  if(!windows){reattached.send("0case \"$NPM_CONFIG_PREFIX\" in \"$HOME/.npm\") printf 'NPM_%s\\n' SAVED;; esac\r");await until(()=>reattached.output.includes('NPM_SAVED'),'npm global installs go to the saved home');}
  reattached.send('0'+(windows?'Start-Sleep -Seconds 30':'sleep 30')+'\r');await sleep(200);reattached.send('0\x03');
  reattached.send('0'+(windows?"Write-Output ('INTERRUPT_'+'OK')":"printf 'INTERRUPT_%s\\n' OK")+'\r');
  await until(()=>reattached.output.includes('INTERRUPT_OK'),'Ctrl-C interrupts foreground job and keeps shell');
  reattached.send('0exit\r');await until(()=>reattached.closed,'exit closes shell');
  assert.equal((await req('/api/session')).local_mode,true);
  const fresh=await websocket();fresh.send('0'+(windows?"Write-Output ('NEW_'+'SHELL')":"printf 'NEW_%s\\n' SHELL")+'\r');await until(()=>fresh.output.includes('NEW_SHELL'),'fresh shell');
  // A burst larger than the replay/broadcast bounds must not disconnect the viewer.
  if(!windows){fresh.send("0head -c 30000000 /dev/zero | tr '\\0' x; printf 'FLOOD_%s\\n' DONE\r");await until(()=>fresh.output.includes('FLOOD_DONE')||fresh.closed,'output burst');assert.ok(!fresh.closed,'output burst closed the viewer');}
  // Malformed control data closes the viewer and leaves the app responsive.
  fresh.send('1'+JSON.stringify({columns:0,rows:9999}));await until(()=>fresh.closed,'invalid resize refused');await req('/api/session');
  console.log('PASS PTY input, resize, disconnect/reattach, saved npm prefix, shell-only exit, fresh shell, malformed-message refusal');
  if(process.env.JOBLANE_BROWSER_SMOKE==='1'){
    const job=await req('/api/jobs','POST',{scenario:'none'});
    await until(async()=>{const state=await req('/api/jobs/'+job.id);assert.notEqual(state.status,'failed',JSON.stringify(state));return state.status==='completed';},'native CDP browser flow');
    console.log('PASS native Chromium CDP pipes complete owned synthetic browser form');
  }
  // A missing instance record cannot allow deleting state locked by a live process.
  const record=env.JOBLANE_STATE_DIR+'/running.json';await fs.rename(record,record+'.parked');
  try { await assert.rejects(run(binary,['uninstall','--delete-data'],{env,timeout:10000}),e=>/State is still in use/.test(e.stderr)); }
  finally { await fs.rename(record+'.parked',record); }
  await fs.access(binary);await req('/api/session');
  console.log('PASS uninstall refuses a live state lock even with a missing instance record');
  if(!windows){
    const stalled=await websocket();
    stalled.send("0sleep 4242 & printf 'JOB_%s\\n' \"$!\"\r");
    const job=Number((await until(()=>/JOB_(\d+)/.exec(stalled.output),'background job'))[1]);if(process.env.JOBLANE_SANDBOX!=='1')process.kill(job,0);
    stalled.send("0printf 'BACKPRESSURE_%s\\n' READY; stty -echo -icanon; sleep 30\r");
    await until(()=>stalled.output.includes('BACKPRESSURE_READY'),'foreground reader pause');await sleep(200);
    for(let i=0;i<64;i++)stalled.send('0'+'x'.repeat(4096));
    await sleep(200);await req('/api/session');await stop();
    // Sandboxed shells live in their own PID namespace, which bubblewrap tears down as a whole.
    if(process.env.JOBLANE_SANDBOX!=='1')await until(()=>{try{process.kill(job,0);return false;}catch{return true;}},'shell jobs end with the app');
    console.log('PASS a full PTY input buffer cannot block authenticated shutdown; shell jobs end with the app');
  }
  const old=cookie;await stop();await launch();assert.equal((await websocket(old)).status,401);await stop();
  const started=await run(binary,['start'],{env,timeout:15000});assert.match(started.stdout,/[?]token=/);
  assert.match((await run(binary,['status'],{env,timeout:10000})).stdout,/running/);
  // This client owns only its child handle. The native command addresses the authenticated instance.
  await run(binary,['stop'],{env,timeout:15000});
  // Another local user may take the recorded port after stop: it must never receive the launch token.
  let squatted='';const squatter=net.createServer(s=>s.on('data',d=>{squatted+=d;s.end('HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx');}));
  await new Promise(r=>squatter.listen(port,'127.0.0.1',r));
  try{await assert.rejects(run(binary,['status'],{env,timeout:10000}),e=>/did not prove/.test(e.stderr));}finally{await new Promise(r=>squatter.close(r));}
  assert.ok(squatted.includes('/api/lifecycle/hello')&&!squatted.includes('token=')&&!squatted.toLowerCase().includes('x-joblane-launch'),squatted);
  await run(binary,['uninstall'],{env,timeout:10000});await until(()=>fs.access(binary).then(()=>false,()=>true),'binary removed');
  await fs.access(env.JOBLANE_STATE_DIR+'/joblane.sqlite');await fs.access(env.JOBLANE_SECRETS_DIR+'/accounts/local.key');
  console.log('PASS stale-cookie upgrade refused; native start/status/stop; a port squatter never receives the launch token; uninstall keeps saved data');
  await fs.copyFile(path.resolve(process.env.JOBLANE_BINARY||root+'/var/target/debug/joblane'),binary);await fs.chmod(binary,0o755);
  // A custom key folder that also holds someone else's file is never deleted wholesale.
  const foreign=env.JOBLANE_SECRETS_DIR+'/unrelated.txt';await fs.writeFile(foreign,'keep');
  await assert.rejects(run(binary,['uninstall','--delete-data'],{env,timeout:10000}),e=>/Joblane did not create/.test(e.stderr));
  await fs.access(foreign);await fs.access(env.JOBLANE_STATE_DIR+'/joblane.sqlite');await fs.rm(foreign);
  await run(binary,['uninstall','--delete-data'],{env,timeout:10000});
  await assert.rejects(fs.access(env.JOBLANE_STATE_DIR));await assert.rejects(fs.access(env.JOBLANE_SECRETS_DIR));
  console.log('PASS explicit uninstall --delete-data removes only this installation state and keys; refuses folders holding foreign files');
}
main().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  for(const socket of sockets)socket.destroy();
  if(binary){await stop();try{await run(binary,['stop'],{env,timeout:15000});}catch{ /* Already stopped or uninstalled. */ }}
  if(temporary)await fs.rm(temporary,{recursive:true,force:true});
});
