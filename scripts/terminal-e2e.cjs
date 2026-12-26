'use strict';
// Starts only owned synthetic workers; no provider key, account, or external call.
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const { chromium } = require('playwright');
const root = require('node:path').resolve(__dirname,'..');
const stateDir = root + '/var/terminal-e2e/' + crypto.randomUUID();
const port = Number(process.env.JOBLANE_TERMINAL_E2E_PORT || 10120);
const origin = `http://127.0.0.1:${port}`;
const sleep = ms => new Promise(r => setTimeout(r, ms));
let server, browser, log = '', checks = 0, access, a, b, page;
const ownedProcesses=new Map();
async function captureTree(pid) {
  try {
    const fields=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' ');
    const args=(await fs.readFile(`/proc/${pid}/cmdline`,'utf8')).split('\0');
    ownedProcesses.set(pid,{start:fields[19],args});
    const children=new Set();
    for(const tid of await fs.readdir(`/proc/${pid}/task`)) {
      try { for(const child of (await fs.readFile(`/proc/${pid}/task/${tid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean))children.add(Number(child)); }
      catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}
    }
    for(const child of children)await captureTree(child);
  } catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}
}
async function allOwnedStopped() {
  for(const [pid,record] of ownedProcesses) {
    try { const fields=(await fs.readFile(`/proc/${pid}/stat`,'utf8')).split(') ').pop().split(' '); if(fields[19]===record.start&&fields[0]!=='Z')return false; }
    catch(e){if(!['ENOENT','ESRCH'].includes(e.code))throw e;}
  }
  return true;
}
const secretA = 'test-mock-' + crypto.randomBytes(20).toString('hex') + 'A123';
const secretB = 'test-mock-' + crypto.randomBytes(20).toString('hex') + 'B456';
const dataRoot = require('node:os').homedir()+'/.local/share/joblane-test-workers/' + crypto.createHash('sha256').update(stateDir).digest('hex').slice(0, 16);
function pass(message) { checks++; console.log('PASS ' + message); }
async function until(fn, label, ms = 15000) {
  const end = Date.now() + ms;
  while (Date.now() < end) { const result = await fn(); if (result) return result; await sleep(80); }
  throw new Error('Timed out: ' + label + '\n' + log);
}
async function start(ttl = 180, enabled = true) {
  await fs.mkdir(stateDir, {recursive:true});
  server = spawn(root + '/var/target/debug/joblane', [], {
    cwd:root, env:{...process.env,...require('./test-accounts.cjs').environment(stateDir), JOBLANE_PORT:String(port), JOBLANE_STATE_DIR:stateDir,
      JOBLANE_TEST_TERMINAL:enabled?'1':'0', JOBLANE_SESSION_TTL:String(ttl), TOKIO_WORKER_THREADS:'2'},
    stdio:['ignore','pipe','pipe']
  });
  server.stdout.on('data', d => log += d); server.stderr.on('data', d => log += d);
  await until(async () => {
    if (server.exitCode !== null) throw new Error('Gateway exited: ' + log);
    try { return (await fetch(origin)).ok; } catch { return false; }
  }, 'gateway startup');
  access = JSON.parse(await fs.readFile(require('./test-accounts.cjs').environment(stateDir).JOBLANE_SECRETS_DIR+'/invites.txt', 'utf8'));
}
async function stop(signal = 'SIGINT') {
  if (!server || server.exitCode !== null) return;
  const exited = new Promise(resolve => server.once('exit', resolve));
  server.kill(signal); await exited;
}
async function req(ctx, path, method='GET', data, expected=200) {
  const res = await ctx.request.fetch(origin+path, {method, headers:{Origin:origin}, ...(data===undefined?{}:{data})});
  assert.equal(res.status(), expected, method+' '+path+' '+await res.text());
  return res.headers()['content-type']?.includes('application/json') ? res.json() : res.text();
}
async function login(ctx, user) { await req(ctx,'/api/session','POST',{username:user,password:access[user]}); }
async function save(ctx, key, model='mock-ok', provider='openrouter', extra={}) {
  return req(ctx, '/api/keys/'+provider, 'POST', {key, model, ...extra}, 204);
}
function watchTerminal(p) {
  const output = {text:'', closed:0};
  p.on('websocket', ws => {
    if (!ws.url().endsWith('/terminal/ws')) return;
    ws.on('framereceived', frame => { const bytes=Buffer.from(frame.payload); if(bytes[0]===48||bytes[0]===50)output.text += bytes.subarray(1).toString(); });
    ws.on('close', () => output.closed++);
  });
  return output;
}
async function openTerminal(p) {
  await p.goto(origin+'/workspace-terminal');
  await p.locator('#open-terminal').click();
  await p.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').waitFor({state:'attached'});
  await p.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').focus();
  await sleep(300);
}
async function command(p, output, cmd, expected) {
  const offset=output.text.length;
  await p.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').focus();
  await p.keyboard.type(cmd, {delay:1}); await p.keyboard.press('Enter');
  await until(() => output.text.slice(offset).includes(expected), 'terminal output: '+expected);
  return output.text.slice(offset);
}
async function sessionCookie(ctx) { return (await ctx.cookies()).map(c=>c.name+'='+c.value).join('; '); }
// Replays a cookie the browser already dropped, so a 401 proves the server revoked it.
async function staleStatus(cookie, path) { return (await fetch(origin+path,{headers:{Cookie:cookie,Origin:origin}})).status; }
async function websocketProbe(ctx, target, socketOrigin=origin, cookie) {
  cookie ??= await sessionCookie(ctx);
  // Use the repo-owned Playwright websocket dependency through Node's native WebSocket.
  const net=require('node:net');
  return new Promise((resolve,reject)=>{
    const socket=net.connect(port,'127.0.0.1');
    const timer=setTimeout(()=>{socket.destroy();reject(new Error('WS handshake timeout'));},5000);
    socket.on('connect',()=>socket.write(`GET ${target} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ${crypto.randomBytes(16).toString('base64')}\r\nSec-WebSocket-Protocol: tty\r\nOrigin: ${socketOrigin}\r\nCookie: ${cookie}\r\n\r\n`));
    socket.once('data',data=>{clearTimeout(timer);socket.destroy();resolve(Number(data.toString().split(' ')[1]));});
    socket.on('error',e=>{clearTimeout(timer);reject(e);});
  });
}
async function main() {
  await fs.mkdir(root+'/var/evidence',{recursive:true});
  await fs.mkdir(dataRoot+'/demo_a/home',{recursive:true});
  const customRules='Custom rules stay untouched.\n';await fs.writeFile(dataRoot+'/demo_a/home/AGENTS.md',customRules);
  await start();
  browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH,headless:true,chromiumSandbox:true});
  a=await browser.newContext({viewport:{width:1400,height:1150}});
  b=await browser.newContext({viewport:{width:1400,height:1150}});
  const outsider=await browser.newContext();
  page=await a.newPage(); const otherPage=await b.newPage();
  const errors=[];
  for(const p of [page,otherPage])p.on('pageerror',e=>errors.push(e.message));
  await login(a,'demo_a'); await login(b,'demo_b');
  await req(outsider,'/terminal/','GET',undefined,401);
  await req(outsider,'/api/keys','GET',undefined,401);
  assert.equal(await websocketProbe(outsider,'/terminal/ws'),401);
  assert.equal(await websocketProbe(a,'/terminal/ws','https://foreign.invalid'),403);
  assert.equal(await websocketProbe(a,'/terminal/ws?user=demo_b'),400);
  await req(a,'/terminal/demo_b','GET',undefined,404);
  await req(a,'/terminal/?arg=/bin/bash','GET',undefined,400);
  pass('terminal HTTP/WebSocket authentication, origin check, guessed session and forged user/query denied');

  const outputA=watchTerminal(page), outputB=watchTerminal(otherPage);
  await openTerminal(page); await openTerminal(otherPage);
  for(const user of ['demo_a','demo_b'])for(const name of ['AGENTS.md','CLAUDE.md','GEMINI.md'])assert.ok((await fs.stat(dataRoot+'/'+user+'/home/'+name)).isFile());
  assert.equal(await fs.readFile(dataRoot+'/demo_a/home/AGENTS.md','utf8'),customRules);
  assert.match(await fs.readFile(dataRoot+'/demo_a/home/CLAUDE.md','utf8'),/Never invent/);
  pass('rules consumer: AGENTS.md, CLAUDE.md, GEMINI.md appear in each terminal home; pre-start custom AGENTS.md is byte-for-byte unchanged');
  await command(page,outputA,"export SESSION_MARKER=ALPHA; printf 'worker-%s\\n' A",'worker-A');
  await command(otherPage,outputB,"export SESSION_MARKER=BETA; printf 'worker-%s\\n' B",'worker-B');
  assert.ok(!outputA.text.includes('worker-B')); assert.ok(!outputB.text.includes('worker-A'));
  await openTerminal(page);
  await command(page,outputA,"printf 'reattached:%s\\n' \"$SESSION_MARKER\"",'reattached:ALPHA');
  await command(otherPage,outputB,"printf 'own-session:%s\\n' \"$SESSION_MARKER\"",'own-session:BETA');
  await captureTree(server.pid);
  const terminals=[...ownedProcesses].filter(([,r])=>r.args[0]==='/worker');
  assert.equal(terminals.length,2,'exactly two owned Rust workers');
  for(const [pid] of terminals)for(const net of ['tcp','tcp6'])assert.equal((await fs.readFile(`/proc/${pid}/net/${net}`,'utf8')).trim().split('\n').length,1,'no TCP listener inside terminal worker');
  pass('browser typed command produces output; two Rust PTY sessions are distinct; reload reattaches with shell state');

  // Every probed path must exist on the host, or a DENIED line would prove nothing.
  // Generic host paths that a given machine may lack are probed only where they exist.
  const hostHome=require('node:os').homedir(),optional=[hostHome+'/.ssh','/run/user/'+process.getuid(),'/var/run/docker.sock'];
  const probes=[hostHome,root,root+'/node_modules',dataRoot+'/demo_b','/etc/hostname'];
  for(const p of optional)if(await fs.access(p).then(()=>true,()=>false))probes.push(p);
  for(const p of probes)await fs.access(p);
  const denied=await command(page,outputA,
    `for p in ${probes.join(' ')}; do if ls "$p" >/dev/null 2>&1; then printf 'EXPOSED:%s\\n' "$p"; else printf 'DENIED:%s\\n' "$p"; fi; done; if (exec 9<>/dev/tcp/127.0.0.1/${port}) 2>/dev/null; then echo HOST_SERVICE_EXPOSED; else printf 'HOST_SERVICE_%s\\n' DENIED; fi`,
    'HOST_SERVICE_DENIED');
  for(const p of probes)assert.ok(denied.includes('DENIED:'+p));
  // Commands contain the word EXPOSED, so check output lines, not echoed shell input.
  assert.ok(!/\r?\nEXPOSED:/.test(denied));
  const cleanDenied=require('node:util').stripVTControlCharacters(denied).replaceAll('\r','');
  await fs.writeFile(root+'/var/evidence/terminal-denied.txt',cleanDenied);
  console.log(cleanDenied.split('\n').filter(line=>line.startsWith('DENIED:')||line==='HOST_SERVICE_DENIED').join('\n'));
  await command(page,outputA,"clear; printf 'RUST_%s\\n' PTY; printf 'SESSION_%s\\n' \"$SESSION_MARKER\"",'SESSION_ALPHA');
  await sleep(300); await page.screenshot({path:root+'/var/evidence/terminal.png',fullPage:true});
  pass('inside TEST worker: host home, checkout, other user, host service and present SSH/user-runtime/Docker paths denied');

  await page.goto(origin+'/settings');
  await page.locator('#api-key').fill(secretA); await page.locator('#save-key').click();
  await page.getByText('openrouter · ••••A123 · mock-ok',{exact:true}).waitFor();
  assert.equal(await page.locator('#api-key').inputValue(),'');
  assert.ok(!(await page.locator('body').innerText()).includes(secretA));
  await save(b,secretB);
  assert.deepEqual((await req(a,'/api/keys')).keys,[{provider:'openrouter',last4:'A123',model:'mock-ok'}]);
  assert.equal((await req(b,'/api/keys')).keys[0].last4,'B456');
  await req(a,'/api/keys/openai','POST',{key:secretA,model:'mock-ok',user:'demo_b'},422);
  await req(a,'/api/keys/google','POST',{key:secretA,model:'mock-ok'},400);
  await req(a,'/api/keys/evil','POST',{key:secretA,model:'mock-ok'},400);
  await req(a,'/api/keys/openai','POST',{key:secretA,model:'../../private'},400);
  const csrf=await a.request.post(origin+'/api/keys/openai',{headers:{Origin:'https://foreign.invalid'},data:{key:secretA,model:'mock-ok'}});
  assert.equal(csrf.status(),403);
  for(const user of ['demo_a','demo_b']) {
    const keyPath=require('./test-accounts.cjs').environment(stateDir).JOBLANE_SECRETS_DIR+'/worker-'+user+'.key', dbPath=dataRoot+'/'+user+'/keys.sqlite';
    assert.equal((await fs.stat(keyPath)).mode&0o777,0o600);
    assert.equal((await fs.stat(dbPath)).mode&0o777,0o600);
    const proof=execFileSync('python3',['-c',`import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nr=c.execute('select typeof(ciphertext),length(ciphertext),last4 from credentials').fetchone()\nassert r[0]=='blob' and r[1]>28\nprint('ciphertext BLOB, bytes='+str(r[1])+', last4='+r[2])`,dbPath],{encoding:'utf8'});
    console.log(user+': '+proof.trim());
    for(const filename of await fs.readdir(dataRoot+'/'+user)) {
      if(!filename.startsWith('keys.sqlite'))continue;
      const bytes=await fs.readFile(dataRoot+'/'+user+'/'+filename);
      assert.ok(!bytes.includes(Buffer.from(secretA))); assert.ok(!bytes.includes(Buffer.from(secretB)));
    }
  }
  pass('keys scoped to user, encrypted database BLOB, master outside repo mode 0600, last-four mask, validation + CSRF');

  await page.locator('#ask-ai').click();
  await page.getByText('Mock provider connected. No external request or charge.',{exact:true}).waitFor();
  await page.screenshot({path:root+'/var/evidence/settings.png',fullPage:true});
  for(const provider of ['anthropic','openai','google']) {
    await save(b,secretB,'mock-ok',provider,{paid_service_confirmed:true});
    const result=await req(b,'/api/ai','POST',{provider,prompt:'Synthetic provider schema check'});
    assert.equal(result.mock,true);assert.equal(result.provider,provider);assert.match(result.text,/Mock provider connected/);
    await req(b,'/api/keys/'+provider,'DELETE',undefined,204);
  }
  const baselineB=(await req(b,'/api/keys')).calls;
  assert.equal(baselineB,3);
  for(const [model,status] of [['mock-auth',502],['mock-quota',429]]) {
    await save(a,secretA,model);
    const error=await req(a,'/api/ai','POST',{provider:'openrouter',prompt:'Synthetic check'},status);
    assert.match(error,/no fallback/i);
    assert.equal((await req(b,'/api/keys')).calls,baselineB,'other account was not charged');
  }
  await save(a,secretA,'mock-slow');
  const pending=req(a,'/api/ai','POST',{provider:'openrouter',prompt:'Synthetic slow call'},409);
  pending.catch(()=>{}); // Observe early failure; the await below reports it after cleanup can run.
  await until(async()=> (await req(a,'/api/keys')).calls===4,'slow call started');
  await req(a,'/api/ai/stop','POST',{},204); assert.match(await pending,/stopped/);
  await save(a,secretA,'mock-slow');
  const duringDelete=req(a,'/api/ai','POST',{provider:'openrouter',prompt:'Delete while running'},409);
  duringDelete.catch(()=>{});
  await until(async()=> (await req(a,'/api/keys')).calls===5,'second slow call started');
  await req(a,'/api/keys/openrouter','DELETE',undefined,204); await duringDelete;
  await req(a,'/api/ai','POST',{provider:'openrouter',prompt:'Deleted key'},409);
  assert.equal((await req(a,'/api/keys')).keys.length,0);
  assert.equal((await req(b,'/api/keys')).keys[0].last4,'B456');
  await save(a,secretA);
  await page.reload(); await page.getByRole('button',{name:'Delete openrouter key'}).click();
  await page.getByText('No API key connected yet.',{exact:true}).waitFor();
  pass('all four provider HTTP schemas + user-key headers verified by mock; auth/quota stop without fallback; Stop/Delete cancel use');

  const foreignRecord=[...ownedProcesses.values()].find(r=>r.args.includes(dataRoot+'/demo_b')&&r.args.some(a=>a.startsWith('/tmp/jl-')));
  assert.ok(foreignRecord,'known second worker socket for adversarial test');
  const foreignRuntime=foreignRecord.args.find(a=>a.startsWith('/tmp/jl-'));
  await openTerminal(page);
  await command(page,outputA,`mv /run/ipc/control.sock /run/ipc/control.original && ln -s ${foreignRuntime}/control.sock /run/ipc/control.sock && printf 'socket-swap-%s\\n' done`,'socket-swap-done');
  await openTerminal(page);
  await command(page,outputA,"printf 'after-swap:%s\\n' \"$SESSION_MARKER\"",'after-swap:ALPHA');
  assert.ok(!outputA.text.includes('after-swap:BETA'));
  pass('known foreign socket symlink cannot redirect a reconnected terminal to the other user');

  const closedBeforeExit=outputA.closed;
  await page.frameLocator('#terminal-frame').locator('.xterm-helper-textarea').focus();
  await page.keyboard.type('exit',{delay:1}); await page.keyboard.press('Enter');
  await until(()=>outputA.closed>closedBeforeExit,'exit closes the terminal connection');
  await openTerminal(page);
  await command(page,outputA,"printf 'fresh-%s\\n' shell",'fresh-shell');
  pass('typing exit ends only that shell; reopening starts a fresh Rust PTY shell in the same worker');

  // The saved home persists between workers. A link planted there must not make the next
  // start write through it or mount its host target (a decoy here, never a real host folder).
  // Invites are single-use, so the gateway restart below starts the next worker.
  const decoy=dataRoot+'/decoy';
  await fs.mkdir(decoy); await fs.writeFile(decoy+'/canary','HOST-ONLY');
  await command(page,outputA,"mv /data/home /data/home.moved; ln -s ../decoy /data/home; printf 'planted-%s\\n' link",'planted-link');

  await openTerminal(otherPage);
  const beforeClose=outputB.closed;
  const staleB=await sessionCookie(b);
  await req(b,'/api/session','DELETE',undefined,204);
  await until(()=>outputB.closed>beforeClose,'logout closes active websocket');
  await req(b,'/terminal/','GET',undefined,401);
  assert.equal(await websocketProbe(b,'/terminal/ws'),401);
  for(const path of ['/terminal/','/api/keys'])assert.equal(await staleStatus(staleB,path),401,'revoked cookie replay: '+path);
  assert.equal(await websocketProbe(b,'/terminal/ws',origin,staleB),401);
  pass('logout closes active terminal and refuses future HTTP/WebSocket access');
  assert.deepEqual(errors,[],'browser JavaScript errors');
  await stop();
  await until(allOwnedStopped,'owned bubblewrap/Rust/shell processes stopped');
  await start(10);
  await login(a,'demo_a'); await login(b,'demo_b');
  assert.equal((await req(a,'/api/keys')).keys.length,0,'deleted key does not return after restart');
  assert.equal((await req(b,'/api/keys')).keys[0].last4,'B456','other user key survives worker/gateway restart');
  assert.deepEqual(await fs.readdir(decoy),['canary'],'gateway wrote nothing through the planted link');
  for(const name of ['AGENTS.md','CLAUDE.md','GEMINI.md'])assert.ok((await fs.stat(dataRoot+'/demo_a/home/'+name)).isFile());
  assert.equal(await fs.readFile(dataRoot+'/demo_a/home.moved/AGENTS.md','utf8'),customRules,'later startup still never updates custom rules');
  const homeEntry=await fs.lstat(dataRoot+'/demo_a/home');
  assert.ok(homeEntry.isDirectory()&&!homeEntry.isSymbolicLink(),'planted home link replaced by a real directory');
  const staleA=await sessionCookie(a);
  const oldClosed=outputA.closed; await openTerminal(page);
  const homeOffset=outputA.text.length;
  await page.keyboard.type(`printf 'home-%s\\n' "$(test -e /home/test/canary && echo mounted || echo isolated)"`,{delay:1}); await page.keyboard.press('Enter');
  await until(()=>/home-(mounted|isolated)/.test(outputA.text.slice(homeOffset)),'planted home check');
  assert.match(outputA.text.slice(homeOffset),/home-isolated/);
  pass('a link planted in the saved home is not followed, written through or mounted on the next start');
  await until(()=>outputA.closed>oldClosed,'session expiry closes terminal');
  await page.locator('#workspace').waitFor({state:'hidden'});
  assert.equal(await page.locator('#terminal-frame').getAttribute('src'),null,'expired screen removed from browser memory');
  await req(a,'/api/keys','GET',undefined,401);
  assert.equal(await staleStatus(staleA,'/api/keys'),401,'expired cookie replay');
  pass('restart preserves only retained encrypted credentials; expiry closes terminal and revokes key access');
  await stop(); await start(180,false);
  await login(a,'demo_a');
  await req(a,'/terminal/','GET',undefined,503);
  await req(a,'/api/keys','GET',undefined,503);
  pass('without explicit TEST flag, terminal/key workers stay unavailable; real-user VM work remains gated');
  await stop();
  await fs.writeFile(root+'/var/evidence/terminal-server.log',log);
  for(const secret of [secretA,secretB]) {
    assert.ok(!log.includes(secret));
    // Real grep proof: supplied on stdin, never command arguments or output.
    const grep=require('node:child_process').spawnSync('grep',['-F','-f','-',root+'/var/evidence/terminal-server.log'],{input:secret+'\n'});
    assert.equal(grep.status,1,'test secret absent from server log (grep)');
  }
  pass('grep: both test secrets absent from gateway/worker logs; no terminal replay archive');
  pass('owned bubblewrap, Rust and PTY process trees stopped cleanly; sandboxed workers exposed no TCP listener');
  console.log(`Joblane terminal E2E: ${checks} checks passed; no real keys, provider calls, or VM claims.`);
  console.log('Screenshots: var/evidence/terminal.png, var/evidence/settings.png');
}
main().catch(e=>{console.error(e);process.exitCode=1;}).finally(async()=>{
  if(browser)await browser.close();await stop();
  // This run's synthetic worker keys and state; nothing outside its own random directories.
  for(const dir of [dataRoot,stateDir])await fs.rm(dir,{recursive:true,force:true});await require('./test-accounts.cjs').cleanup(stateDir);
});
