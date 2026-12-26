"""Offline regression for the release allowlist, redaction scanner and README link."""
import getpass
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('public_export', ROOT/'scripts/public-export.py')
export = importlib.util.module_from_spec(spec)
spec.loader.exec_module(export)


def assert_no_tracked_dependencies(folder):
    if not (folder/'.git').exists():
        print('SKIP tracked dependency check: no .git in source archive')
        return
    names = export.git(folder, 'ls-files', '-z').decode().split('\0')
    assert not any('node_modules' in Path(name).parts for name in names), 'Tracked node_modules is forbidden'


def expect_rejection(action, message):
    try:
        action()
    except (ValueError, AssertionError) as error:
        assert message in str(error), str(error)
    else:
        raise AssertionError('Unsafe export accepted: '+message)


def main():
    for path in ('AGENTS.md', 'CLAUDE.md', 'GEMINI.md', 'MEMO.md', 'src/main.rs', 'config/deny.toml',
                 '.github/workflows/e2e.yml', 'pipeline/cli.py', 'templates/facts.example.json',
                 'docs/AI_ONBOARDING_PLAYBOOK.md', 'eval/stranger_cases.md',
                 'tests/rrsi/train-01-single.pdf', 'docs/licenses/example.txt'):
        assert export.allowed(Path(path)), path
    for path in ('docs/card-11-completion.txt', 'docs/rrsi/log.md', 'docs/rrsi/result.json', 'docs/app-launch/PLAN.md',
                 'local/facts.json', 'local/search.yaml', 'var/key', '.env', '.private-tool/x',
                 'node_modules/example/index.js', 'src/node_modules/example/index.js',
                 'scripts/node_modules', 'src/nested/node_modules/example/package.json',
                 'docs/licenses/node_modules/example.txt', 'src/.git/config',
                 'src/__pycache__/example.pyc', 'src/../private.txt', '/src/main.rs', '.'):
        assert not export.allowed(Path(path)), path
    assert not export.package_issues((ROOT/'package.json').read_bytes())
    assert not export.package_issues(b'{"devDependencies":{"example":"1.0.0"}}')
    for key in ('scripts', 'trustedDependencies'):
        for value in ({}, {'preinstall': 'exit 1'}, ['example']):
            assert export.package_issues(json.dumps({key: value})), key
    for data in (b'[]', b'{', b'null', b'\xff'):
        assert export.package_issues(data), data
    assert_no_tracked_dependencies(ROOT)
    print('PASS export negatives: nested node_modules, unsafe paths, package scripts/trustedDependencies and invalid JSON refused; tracked dependencies absent')
    assert not export.issues(b'Synthetic: Alex Example, alex@example.invalid, localhost, /home/test')
    for private in (str(Path.home()), '.'.join(['100', '80', '1', '2']), '.'.join(['internal', 'tail-secret', 'ts', 'net']), '-----BEGIN '+'PRIVATE KEY-----', 'ghp_'+'A'*40):
        assert export.issues(private.encode()), 'Scanner missed synthetic prohibited content'
    text = '<!-- SUPPORT_LINK -->'
    assert export.support_readme(text, '') == text
    export.support_readme(text, export.maintainer_url())  # compiled-in default is valid
    owner_link = 'https://example.org/'+getpass.getuser()+'?a=1&b=2'
    os.environ['DONATE_URL'] = owner_link  # the maintainer's own link may name their account
    try:
        assert not export.issues(export.support_readme(text, owner_link).encode())
        assert export.issues(str(Path.home()).encode()), 'Only the link itself is exempt'
    finally:
        del os.environ['DONATE_URL']
    shown = export.support_readme(text, 'https://example.org/support?a=1&b=2')
    assert 'Support this project' in shown and '&amp;b=2' in shown and 'noopener noreferrer' in shown
    for invalid in ('http://example.org', 'javascript:alert(1)', 'https://u:p@example.org', 'https://example.org\n'):
        try:
            export.support_readme(text, invalid)
        except ValueError:
            pass
        else:
            raise AssertionError('Unsafe support link accepted')
    with tempfile.TemporaryDirectory(prefix='joblane-export-scan-') as temp:
        folder = Path(temp)
        (folder/'README.md').write_text('Generic public source')
        export.scan(folder, history=False)
        (folder/'README.md').write_text(str(Path.home())+'/private')
        try:
            export.scan(folder, history=False)
        except ValueError:
            pass
        else:
            raise AssertionError('Private path accepted')
    with tempfile.TemporaryDirectory(prefix='joblane-export-copy-') as temp:
        source, destination = Path(temp)/'source', Path(temp)/'export'
        source.mkdir()
        export.git(source, 'init', '--template=', '--initial-branch=main')
        files = {'README.md': 'Generic public source', 'package.json': '{}',
                 'src/support.rs': 'pub const DONATE_URL: &str = "";\n',
                 'node_modules/example/index.js': 'must not ship',
                 'src/node_modules/example/index.js': 'must not ship',
                 'scripts/nested/node_modules/example/index.js': 'must not ship'}
        for name, text in files.items():
            path = source/name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
            export.git(source, 'add', '--', name)
        expect_rejection(lambda: assert_no_tracked_dependencies(source), 'Tracked node_modules')
        original = export.ROOT
        try:
            export.ROOT = source
            export.copy_source(destination)
            assert (destination/'src/support.rs').is_file()
            assert not any('node_modules' in path.parts for path in destination.rglob('*'))
            injected = destination/'src/node_modules/example/index.js'
            injected.parent.mkdir(parents=True)
            expect_rejection(lambda: export.scan(destination, history=False), 'outside release allowlist')
            injected.write_text('must not ship')
            expect_rejection(lambda: export.scan(destination, history=False), 'outside release allowlist')
            injected.unlink()
            injected.parent.rmdir()
            injected.parent.parent.rmdir()
            for key in ('scripts', 'trustedDependencies'):
                (destination/'package.json').write_text(json.dumps({key: {}}))
                expect_rejection(lambda: export.scan(destination, history=False), f'package.json forbids {key}')
            (destination/'package.json').write_text('{}')
            # A workspace or file: dependency would run a nested package's hook on plain npm ci.
            nested = destination/'tests/w/package.json'
            nested.parent.mkdir(parents=True)
            nested.write_text(json.dumps({'scripts': {'postinstall': 'exit 1'}}))
            expect_rejection(lambda: export.scan(destination, history=False), 'tests/w/package.json: package.json forbids scripts')
            shutil.rmtree(destination/'tests')
        finally:
            export.ROOT = original
        assert_no_tracked_dependencies(destination)  # A source archive has no git metadata.
        commit = ('-c', 'user.name=Joblane contributors', '-c', 'user.email=contributors@example.invalid',
                  '-c', 'commit.gpgsign=false', 'commit', '-q', '-m', 'Synthetic export')
        (destination/'.gitignore').write_text('node_modules\n')
        export.git(destination, 'init', '--template=', '--initial-branch=main')
        residue = destination/'node_modules/example/index.js'
        residue.parent.mkdir(parents=True)
        residue.write_text('must not ship')
        (destination/'package.json').write_text(json.dumps({'scripts': {'postinstall': 'exit 1'}}))
        export.git(destination, 'add', '-f', '--', '.')
        export.git(destination, *commit)
        shutil.rmtree(destination/'node_modules')
        (destination/'package.json').write_text('{}')
        # A clean working tree must not hide what the single export commit publishes.
        for message in ('git node_modules/example/index.js: outside release allowlist', 'git package.json: package.json forbids scripts'):
            expect_rejection(lambda: export.scan(destination), message)
        export.git(destination, 'rm', '-r', '-q', '--cached', 'node_modules')
        export.git(destination, 'add', '--', 'package.json')
        export.git(destination, *commit, '--amend')
        residue.parent.mkdir(parents=True)
        residue.write_text('ignored local install')
        export.scan(destination)
    print('PASS export consumer: tracked nested dependencies omitted during copy; injected dependencies and package hooks fail the scan')
    print('PASS export history: committed node_modules and package hooks fail under a clean working tree; ignored local residue passes')
    print('PASS public export policy: internal files excluded; private path/network/secret detection; HTTPS-only optional README link')

if __name__ == '__main__':
    main()
