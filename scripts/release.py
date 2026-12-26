#!/usr/bin/env python3
"""Prepare release files locally. Never publish, push or trigger a workflow."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil

ROOT = Path(__file__).resolve().parents[1]
TARGETS = ('x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
           'aarch64-apple-darwin', 'x86_64-apple-darwin', 'x86_64-pc-windows-msvc')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', choices=TARGETS)
    parser.add_argument('--repository', required=True)
    parser.add_argument('--dry-run', action='store_true')
    args = parser.parse_args()
    assert re.fullmatch(r'[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', args.repository) and '..' not in args.repository, 'Expected owner/repository'
    if args.dry_run:
        import yaml  # Existing developer tool only; release packaging has no dependency.
        folder = ROOT/'.github/workflows'
        workflows = {path.name: yaml.safe_load(path.read_text())
                     for path in sorted(folder.iterdir()) if path.suffix in {'.yml', '.yaml'}}
        for name, workflow in workflows.items():
            assert workflow['permissions'] == {'contents': 'read'}, f'{name}: no publication permission'
            for job in workflow['jobs'].values():
                assert job.get('permissions', workflow['permissions']) == {'contents': 'read'}, f'{name}: read-only job permissions'
                for step in job.get('steps', []) + ([job] if 'uses' in job else []):
                    if 'uses' not in step:
                        continue
                    assert re.fullmatch(r'[\w-]+/[\w.-]+(?:/[\w./-]+)?@[0-9a-f]{40}', step['uses']), f'{name}: pin actions to commit SHAs'
                    # GitHub drops empty path segments, so actions/checkout//@SHA is still checkout.
                    if step['uses'].lower().split('@')[0].split('/')[:2] == ['actions', 'checkout']:
                        assert step.get('with', {}).get('persist-credentials') is False, f'{name}: checkout requires explicit persist-credentials: false'
        workflow = workflows['release.yml']
        matrix = workflow['jobs']['build']['strategy']['matrix']['include']
        assert {row['target'] for row in matrix} == set(TARGETS)
        assert all(row['runner'] and row['target'] for row in matrix)
        # PyYAML's YAML 1.1 loader parses the unquoted `on` key as True.
        assert workflow.get('on', workflow.get(True)) == {'workflow_dispatch': None}, 'Native builds only on manual dispatch'
        assert workflow['jobs']['build']['if'] == "github.event_name == 'workflow_dispatch'"
        checks = workflows['e2e.yml']
        assert checks.get('on', checks.get(True)) == {'push': None, 'pull_request': None}, 'Full checks on push and PR'
        assert checks['jobs']['dependency-review']['if'] == "github.event_name == 'pull_request'"
        for row in matrix:
            target = row['target']
            print('PLAN', row['runner'], 'cargo build --release --locked --manifest-path config/Cargo.toml --target', target)
        print('PASS release workflow dry run: all workflows SHA-pinned and read-only, checkout credentials disabled; five native target builds, checksum assets and installer repository substitution; no workflow run or push')
        return
    assert args.target, '--target required for packaging'
    suffix = '.exe' if 'windows' in args.target else ''
    source = ROOT/'var/target'/args.target/'release'/('joblane'+suffix)
    assert source.is_file(), f'Build {args.target} first'
    dest = ROOT/'var/release'
    dest.mkdir(parents=True, exist_ok=True)
    asset = dest/('joblane-'+args.target+suffix)
    shutil.copy2(source, asset)
    asset.with_name(asset.name+'.sha256').write_bytes((hashlib.sha256(asset.read_bytes()).hexdigest()+'  '+asset.name+'\n').encode())
    for name in ('install.sh', 'install.ps1'):
        (dest/name).write_bytes((ROOT/'scripts'/name).read_text().replace('__RELEASE_REPOSITORY__', args.repository).encode())
    for name in ('LICENSE', 'NOTICE'):
        shutil.copy2(ROOT/name, dest/name)
    shutil.copy2(ROOT/'docs/third-party.txt', dest/'third-party.txt')
    shutil.copytree(ROOT/'docs/licenses', dest/'licenses', dirs_exist_ok=True)
    print('Prepared', asset.name, 'and SHA-256; nothing published')


if __name__ == '__main__':
    main()
