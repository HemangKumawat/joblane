"""Linux /proc sampling of only owned synthetic processes; stdlib, no resident service."""
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
import urllib.request
import http.cookiejar
from pathlib import Path

from corpus import ROOT, shown, digest


def stat(pid):
    try:
        fields = Path(f'/proc/{pid}/stat').read_text().rsplit(') ', 1)[1].split()
        return fields[19], int(fields[21]) * os.sysconf('SC_PAGE_SIZE'), fields[0]
    except (FileNotFoundError, ProcessLookupError):
        return None


class Sampler:
    def __init__(self, pid, state):
        self.owned = {pid: stat(pid)[0]}
        self.marker = f'JOBLANE_WORKER_DATA={state}/workers/local'.encode()
        self.stop = threading.Event()
        self.executables = set()
        self.previous = set()
        self.peak = 0
        self.error = None
        self.thread = threading.Thread(target=self.run)
        self.thread.start()

    def sample(self):
        # Discover detached descendants by their unique synthetic marker as well as the tree.
        for path in Path('/proc').iterdir():
            if not path.name.isdigit():
                continue
            try:
                if self.marker in (path / 'environ').read_bytes().split(b'\0'):
                    item = stat(int(path.name))
                    if item:
                        self.owned[int(path.name)] = item[0]
            except (PermissionError, FileNotFoundError, ProcessLookupError):
                continue
        todo = list(self.owned)
        seen = set()
        running = set()
        total = 0
        while todo:
            pid = todo.pop()
            if pid in seen:
                continue
            seen.add(pid)
            current = stat(pid)
            if not current or (pid in self.owned and self.owned[pid] != current[0]):
                continue
            self.owned[pid] = current[0]
            total += current[1]
            try:
                running.add(os.readlink(f'/proc/{pid}/exe'))
            except OSError:
                pass  # sandboxed Chromium children are not dumpable; their browser process is
            try:
                for task in Path(f'/proc/{pid}/task').iterdir():
                    todo.extend(int(p) for p in (task / 'children').read_text().split())
            except (FileNotFoundError, ProcessLookupError):
                pass
        # Count an executable only once it lived through two samples (~100 ms): a one-off cat or
        # mkdir caught by sampling luck would otherwise make install bytes differ between runs.
        self.executables |= running & self.previous
        self.previous = running
        self.peak = max(self.peak, total)
        return total

    def run(self):
        try:
            while not self.stop.wait(.1):
                self.sample()
        except Exception as error:
            self.error = str(error)

def trial(binary, index, logdir, source_root=ROOT):
    state = Path(tempfile.mkdtemp(prefix='joblane-rrsi-state-'))
    secrets = Path(tempfile.mkdtemp(prefix='joblane-rrsi-keys-'))
    port = 10320 + index * 2
    origin = f'http://127.0.0.1:{port}'
    try:
        urllib.request.urlopen(origin, timeout=.2)
    except OSError:
        pass
    else:
        raise RuntimeError('Measurement port already occupied')
    env = {**os.environ, 'JOBLANE_MODE': 'local', 'JOBLANE_BIND': '127.0.0.1',
           'JOBLANE_ORIGIN': origin, 'JOBLANE_ROOT': str(source_root), 'JOBLANE_PORT': str(port),
           'JOBLANE_STATE_DIR': str(state), 'JOBLANE_SECRETS_DIR': str(secrets),
           'JOBLANE_MOCK_AI': '1', 'TOKIO_WORKER_THREADS': '2'}
    sampler = None
    process = None
    try:
        with (logdir / f'flow-{index}.log').open('w') as log:
            start = time.monotonic()
            process = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
            # Poll the TCP connect at 0.2 ms so the resolution stays far below the startup time.
            while time.monotonic() - start < 60:
                if process.poll() is not None:
                    raise RuntimeError('Gateway exited; see flow log')
                try:
                    socket.create_connection(('127.0.0.1', port), timeout=.2).close()
                    token=digest((state/'launch-token').read_bytes())
                    opener=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
                    with opener.open(origin+'/?token='+token, timeout=.2) as response:
                        if response.status == 200:
                            break
                except OSError:
                    time.sleep(.0002)
            else:
                raise RuntimeError('Gateway did not start in time')
            cold_ms = (time.monotonic() - start) * 1000
            sampler = Sampler(process.pid, state)
            time.sleep(.3)
            idle = sampler.sample()
            subprocess.run([shutil.which('node'), str(ROOT/'scripts/local-flow.cjs'), origin],
                           env=env, stdout=log, stderr=log, check=True, timeout=180)
            peak = sampler.peak
            return {'cold_start_ms': cold_ms, 'idle_rss_bytes': idle, 'peak_rss_bytes': peak}, sampler.executables
    finally:
        if sampler:
            sampler.stop.set()
            sampler.thread.join()
        if process and process.poll() is None:
            process.send_signal(signal.SIGTERM)
            try:
                process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise RuntimeError('Gateway did not cleanly shut down')
        if sampler:
            live = [pid for pid, start in sampler.owned.items() if (current := stat(pid)) and current[0] == start and current[2] != 'Z']
            if live:
                raise RuntimeError(f'Owned processes still alive after shutdown: {live}')
        shutil.rmtree(state)
        shutil.rmtree(secrets)
        if sampler and sampler.error:
            raise RuntimeError(sampler.error)


BROWSERS = {'chrome', 'chromium', 'headless_shell', 'chrome-headless-shell'}


def footprint(binary, executables, source_root=ROOT):
    """Bytes the app needs: what its process tree actually ran, not a fixed dependency list."""
    binary = binary.resolve()
    ran = {Path(path).resolve() for path in executables if not path.endswith(' (deleted)')} - {binary}
    roots = [binary, source_root/'src', source_root/'scripts/run.sh', source_root/'scripts/joblane.sh']
    for path in sorted(ran):
        # A browser is its whole install directory (resources, locales, helpers), not one ELF.
        roots.append(path.parent if path.name in BROWSERS else path)
    for path in [binary, *sorted(ran)]:
        result = subprocess.run(['ldd', str(path)], text=True, capture_output=True)
        roots.extend(Path(word) for word in result.stdout.split() if word.startswith('/') and Path(word).is_file())
    seen = set()
    rows = []
    for root in roots:
        size = allocated = 0
        files = root.rglob('*') if root.is_dir() else [root]
        for path in files:
            if path.is_file():
                info = path.stat()
                key = info.st_dev, info.st_ino
                if key not in seen:
                    seen.add(key)
                    size += info.st_size
                    allocated += info.st_blocks * 512
        rows.append({'path': shown(root), 'bytes': size, 'allocated_bytes': allocated})
    browsers = sorted(shown(path) + ': ' + subprocess.run([str(path), '--version'], text=True, capture_output=True).stdout.strip()
                      for path in ran if path.name in BROWSERS)
    return {'bytes': sum(row['bytes'] for row in rows), 'allocated_bytes': sum(row['allocated_bytes'] for row in rows), 'components': rows,
            'app_owned_bytes': binary.stat().st_size,
            'user_browser_bytes': sum(row['bytes'] for row in rows if row['path'] in {shown(path.parent) for path in ran if path.name in BROWSERS}),
            'executables_run': sorted(shown(path) for path in ran), 'browsers': browsers,
            'definition': 'Logical installed bytes, unique inodes: release binary, runtime executables observed in every flow (browser counts as its install directory), their ldd libraries, src and launchers. app_owned_bytes is the installed single executable; user_browser_bytes is the separately installed browser directory. Build tools/caches, fonts and optional AI CLIs are excluded.'}
