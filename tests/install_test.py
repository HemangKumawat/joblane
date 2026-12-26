"""Release installer tests, entirely offline; fake curl serves checksum-pinned fixtures."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def main():
    assets_dir = ROOT/'src/ui/xterm'
    pins = json.loads((assets_dir/'PINS.json').read_bytes())
    for name, checksum in pins['sha256'].items():
        assert hashlib.sha256((assets_dir/name).read_bytes()).hexdigest() == checksum, 'Vendored xterm pin changed'
    with tempfile.TemporaryDirectory(prefix='joblane-install-') as temporary:
        base = Path(temporary)
        tools, assets, dest = (base / name for name in ('tools', 'assets', 'bin with spaces'))
        for folder in (tools, assets, dest):
            folder.mkdir()
        (tools / 'uname').write_text('#!/bin/sh\nif [ "$1" = -s ]; then echo "$TEST_OS"; else echo "$TEST_ARCH"; fi\n')
        (tools / 'curl').write_text('''#!/usr/bin/env python3
import os,sys,pathlib,shutil
if os.environ.get('TEST_DOWNLOAD_FAILURE') == '1': sys.exit(22)
args=sys.argv[1:]; output=args[args.index('-o')+1]
url=next(arg for arg in args if arg.startswith('https://'))
assert url.startswith('https://github.com/synthetic/joblane/releases/latest/download/')
shutil.copyfile(pathlib.Path(os.environ['TEST_ASSETS'])/url.rsplit('/',1)[1],output)
''')
        for file in tools.iterdir():
            file.chmod(0o755)
        env = {**os.environ, 'PATH': str(tools)+os.pathsep+os.environ['PATH'],
               'TEST_ASSETS': str(assets), 'JOBLANE_INSTALL_DIR': str(dest),
               'JOBLANE_REPOSITORY': 'synthetic/joblane'}
        binary = b'#!/bin/sh\nexit 1\n'
        for system, cpu, target in [('Linux', 'x86_64', 'x86_64-unknown-linux-gnu'),
                                    ('Linux', 'aarch64', 'aarch64-unknown-linux-gnu'),
                                    ('Darwin', 'arm64', 'aarch64-apple-darwin'),
                                    ('Darwin', 'x86_64', 'x86_64-apple-darwin')]:
            asset = 'joblane-'+target
            (assets/asset).write_bytes(binary)
            (assets/(asset+'.sha256')).write_text(hashlib.sha256(binary).hexdigest()+'  '+asset+'\n')
            current = {**env, 'TEST_OS': system, 'TEST_ARCH': cpu}
            result = subprocess.run(['sh', str(ROOT/'scripts/install.sh')], env=current, capture_output=True, text=True)
            assert result.returncode == 0, result.stderr
            assert (dest/'joblane').read_bytes() == binary
            assert list(dest.iterdir()) == [dest/'joblane'], 'Exactly one installed file; no temporary assets'
        current = {**env, 'TEST_OS': 'Linux', 'TEST_ARCH': 'x86_64'}
        checksum = assets/'joblane-x86_64-unknown-linux-gnu.sha256'
        checksum.write_text('0'*64+'  joblane-x86_64-unknown-linux-gnu\n')
        for extra in ({}, {'TEST_DOWNLOAD_FAILURE': '1'}, {'TEST_ARCH': 'riscv64'}, {'JOBLANE_REPOSITORY': '../private'}, {'JOBLANE_REPOSITORY': 'a/b/c'}, {'JOBLANE_INSTALL_DIR': '../relative'}):
            result = subprocess.run(['sh', str(ROOT/'scripts/install.sh')], env={**current, **extra}, capture_output=True)
            assert result.returncode != 0
            assert (dest/'joblane').read_bytes() == binary, 'Failure preserves the installed binary'
            assert list(dest.iterdir()) == [dest/'joblane'], 'Failure cleans download staging'
        (dest/'joblane').unlink()
        (dest/'joblane').symlink_to(assets/'joblane-x86_64-unknown-linux-gnu')
        result = subprocess.run(['sh', str(ROOT/'scripts/install.sh')], env=current, capture_output=True)
        assert result.returncode != 0 and (dest/'joblane').is_symlink()
    print('PASS installer: four OS/CPU mappings, checksums, atomic one-file replacement, paths with spaces, failed downloads, bad hash/CPU/repository/path, symlink refusal and cleanup')


if __name__ == '__main__':
    main()
