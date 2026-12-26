'use strict';
// Offline consumer checks: restore cleanup, terminal-worker replacement and browser-run pipe release.
// Invented data only. Each test removes its own temp folder and stops the processes it started.
const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {spawn, spawnSync} = require('node:child_process');

const binary = process.env.JOBLANE_BINARY || path.resolve(__dirname, '..', 'var/target/debug/joblane');
const browser = process.env.CHROMIUM_PATH
  || ['/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser'].find(file => fs.existsSync(file));
const finished = ['completed', 'cancelled', 'failed', 'interrupted', 'expired', 'submitted-unconfirmed'];
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

function workspace(t) {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'joblane-hardening-'));
  t.after(() => fs.rmSync(base, {recursive: true, force: true}));
  fs.mkdirSync(path.join(base, 'home'), {mode: 0o700});
  return {base, home: path.join(base, 'home'), state: path.join(base, 'state'), secrets: path.join(base, 'secrets')};
}
function environment(dirs, extra = {}) {
  return {PATH: process.env.PATH, HOME: dirs.home, LANG: 'C.UTF-8', TOKIO_WORKER_THREADS: '2', JOBLANE_MODE: 'local',
    JOBLANE_STATE_DIR: dirs.state, JOBLANE_SECRETS_DIR: dirs.secrets, ...extra};
}
// Same layout as src/vault.rs seal(): 12-byte nonce, AES-256-GCM ciphertext, 16-byte tag.
function seal(key, aad, plain) {
  const nonce = crypto.randomBytes(12), cipher = crypto.createCipheriv('aes-256-gcm', key, nonce);
  cipher.setAAD(Buffer.from(aad));
  const body = Buffer.concat([cipher.update(plain), cipher.final()]);
  return Buffer.concat([nonce, body, cipher.getAuthTag()]);
}
function keys(dirs) {
  fs.mkdirSync(path.join(dirs.secrets, 'accounts'), {recursive: true, mode: 0o700});
  const account = crypto.randomBytes(32), backup = crypto.randomBytes(32);
  fs.writeFileSync(path.join(dirs.secrets, 'accounts', 'local.key'), account, {mode: 0o600});
  fs.writeFileSync(path.join(dirs.secrets, 'backup.key'), backup, {mode: 0o600});
  return {account, backup};
}
function backupFile(dirs, key, run, workerFiles) {
  const record = Buffer.from(JSON.stringify({id: run, status: 'completed', scenario: 'none'}));
  const snapshot = {
    version: 1, created_at: Math.floor(Date.now() / 1000), accounts: [['local', '', 1]], applications: [], saved_jobs: [],
    runs: [[run, 'local', seal(key.account, `local:run:${run}`, record).toString('base64')]],
    files: {[run + '.png']: Buffer.from('invented confirmation bytes').toString('base64')},
    workers: {local: workerFiles},
  };
  const file = path.join(dirs.base, crypto.randomUUID() + '.enc');
  fs.writeFileSync(file, seal(key.backup, 'joblane-backup-v1', Buffer.from(JSON.stringify(snapshot))), {mode: 0o600});
  return file;
}
function restore(dirs, file) {
  const result = spawnSync(binary, ['--restore', file], {env: environment(dirs), encoding: 'utf8', timeout: 60000});
  assert.equal(result.error, undefined, String(result.error));
  return result;
}
async function serve(dirs, port, extra = {}) {
  const origin = 'http://127.0.0.1:' + port;
  const server = spawn(binary, [], {env: environment(dirs, {JOBLANE_BIND: '127.0.0.1', JOBLANE_PORT: String(port),
    JOBLANE_ORIGIN: origin, ...extra}), stdio: ['ignore', 'pipe', 'pipe']});
  let log = '';
  server.stdout.on('data', b => { log += b; });
  server.stderr.on('data', b => { log += b; });
  const stop = async () => {
    if (server.exitCode !== null || server.signalCode !== null) return;
    const exit = new Promise(resolve => server.once('exit', resolve));
    server.kill('SIGTERM');
    await exit;
  };
  try {
    let token;
    for (let n = 0; n < 200 && !token; n++) {
      if (server.exitCode !== null) throw Error('Startup exited:\n' + log);
      token = /\?token=([0-9a-f]{64})/.exec(log)?.[1];
      if (!token) await sleep(100);
    }
    if (!token) throw Error('Startup timed out:\n' + log);
    // The launch URL is printed just before the main listener binds: retry until it answers.
    let launch, lastError;
    for (let n = 0; n < 100 && !launch; n++) {
      try { launch = await fetch(origin + '/?token=' + token, {redirect: 'manual'}); }
      catch (error) { lastError = error; await sleep(100); }
    }
    if (!launch) throw Error('Listener never answered: ' + lastError + '\n' + log);
    assert.equal(launch.status, 303, log);
    const headers = {Cookie: launch.headers.get('set-cookie').split(';')[0], 'X-Joblane-Launch': token, Origin: origin,
      'Content-Type': 'application/json'};
    return {server, origin, headers, stop, log: () => log};
  } catch (error) {
    await stop();
    throw error;
  }
}
function processFields(pid) {
  try {
    const stat = fs.readFileSync(`/proc/${pid}/stat`, 'utf8');
    return stat.slice(stat.lastIndexOf(')') + 2).split(' ');
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ESRCH') return null;
    throw error;
  }
}
function localWorkers(parent) {
  return fs.readdirSync('/proc').filter(name => /^\d+$/.test(name)).filter(name => {
    const fields = processFields(name);
    if (!fields || Number(fields[1]) !== parent) return false;
    try { return fs.readFileSync(`/proc/${name}/cmdline`, 'utf8').split('\0').includes('--worker'); }
    catch (error) { if (error.code === 'ENOENT' || error.code === 'ESRCH') return false; throw error; }
  }).map(Number);
}

test('a failed restore leaves the destination fresh, so a retry succeeds',
  {skip: process.platform === 'win32' && 'POSIX key modes'}, t => {
    const dirs = workspace(t), key = keys(dirs), run = crypto.randomUUID();
    const png = path.join(dirs.state, run + '.png'), worker = path.join(dirs.state, 'workers', 'local');
    const bad = restore(dirs, backupFile(dirs, key, run, {'home/note.txt': '*** not base64 ***'}));
    assert.notEqual(bad.status, 0, bad.stdout + bad.stderr);
    assert.equal(fs.existsSync(png), false, 'failed restore left a confirmation file');
    assert.equal(fs.existsSync(worker), false, 'failed restore left a worker folder');
    const good = restore(dirs, backupFile(dirs, key, run, {'home/note.txt': Buffer.from('invented note').toString('base64')}));
    assert.equal(good.status, 0, good.stdout + good.stderr);
    assert.equal(fs.readFileSync(png, 'utf8'), 'invented confirmation bytes');
    assert.equal(fs.readFileSync(path.join(worker, 'home', 'note.txt'), 'utf8'), 'invented note');
  });

test('an exited terminal worker is replaced, not reused until restart',
  {skip: process.platform !== 'linux' && 'reads /proc'}, async t => {
    const dirs = workspace(t), app = await serve(dirs, 10700);
    try {
      const listKeys = () => fetch(app.origin + '/api/keys', {headers: app.headers});
      const first = await listKeys();
      assert.equal(first.status, 200, await first.text());
      const [old] = localWorkers(app.server.pid);
      assert.ok(old, 'local worker not found\n' + app.log());
      process.kill(old, 'SIGKILL');
      for (let n = 0; n < 50 && ![null, 'Z'].includes(processFields(old)?.[0] ?? null); n++) await sleep(100);
      const again = await listKeys();
      assert.equal(again.status, 200, await again.text());
      const [fresh] = localWorkers(app.server.pid);
      assert.ok(fresh && fresh !== old, 'no replacement worker\n' + app.log());
    } finally {
      await app.stop();
    }
  });

test('finished browser runs release their pipe descriptor',
  {skip: (process.platform !== 'linux' && 'reads /proc') || (!browser && 'no local browser; this offline test never downloads one')},
  async t => {
    const dirs = workspace(t), app = await serve(dirs, 10710, {CHROMIUM_PATH: browser});
    const fdDir = `/proc/${app.server.pid}/fd`;
    const pipes = () => fs.readdirSync(fdDir).filter(fd => {
      try { return fs.readlinkSync(path.join(fdDir, fd)).startsWith('pipe:'); }
      catch (error) { if (error.code === 'ENOENT') return false; throw error; }
    }).length;
    const runOnce = async () => {
      const created = await fetch(app.origin + '/api/jobs', {method: 'POST', headers: app.headers, body: JSON.stringify({scenario: 'none'})});
      const body = await created.text();
      assert.equal(created.status, 200, body);
      const {id} = JSON.parse(body);
      for (let n = 0; n < 300; n++) {
        const run = await (await fetch(app.origin + '/api/jobs/' + id, {headers: app.headers})).json();
        if (finished.includes(run.status)) return;
        await sleep(100);
      }
      throw Error('Run never finished\n' + app.log());
    };
    const steady = async () => {
      let last = pipes();
      for (let n = 0; n < 50; n++) { await sleep(200); const now = pipes(); if (now === last) return now; last = now; }
      return last;
    };
    try {
      await runOnce();
      const baseline = await steady(), runs = 5;
      for (let n = 0; n < runs; n++) await runOnce();
      let after = pipes();
      for (let n = 0; n < 50 && after > baseline; n++) { await sleep(100); after = pipes(); }
      assert.ok(after <= baseline + 1, `pipes grew from ${baseline} to ${after} over ${runs} finished runs`);
    } finally {
      await app.stop();
    }
  });
