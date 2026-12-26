"""Exercise workflow policy through the release dry-run CLI on disposable copies."""
import copy
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import yaml

ROOT = Path(__file__).resolve().parents[1]


def main():
    with tempfile.TemporaryDirectory(prefix='joblane-workflows-') as temp:
        folder = Path(temp)
        (folder/'scripts').mkdir()
        shutil.copy2(ROOT/'scripts/release.py', folder/'scripts/release.py')
        shutil.copytree(ROOT/'.github/workflows', folder/'.github/workflows')
        path = folder/'.github/workflows/e2e.yml'
        original = yaml.safe_load(path.read_text())

        def check(label, expected=None):
            result = subprocess.run([sys.executable, str(folder/'scripts/release.py'), '--dry-run',
                                     '--repository', 'synthetic/joblane'], capture_output=True, text=True)
            output = result.stdout + result.stderr
            if expected:
                assert result.returncode != 0 and expected in output, output
                print(f'PASS release negative: {label} refused ({expected})')
            else:
                assert result.returncode == 0 and 'PASS release workflow dry run' in output, output
                print(f'PASS release consumer: {label}')

        check('all committed workflow definitions')
        sha = original['jobs']['check']['steps'][0]['uses'].split('@')[1]
        for label, mutate, expected in [
            ('unpinned e2e action', lambda job, step: step.update(uses='actions/checkout@v4'), 'pin actions to commit SHAs'),
            ('checkout without with', lambda job, step: step.pop('with'), 'explicit persist-credentials: false'),
            ('checkout without persist-credentials', lambda job, step: step.update({'with': {}}), 'explicit persist-credentials: false'),
            ('checkout retaining credentials', lambda job, step: step.update({'with': {'persist-credentials': True}}), 'explicit persist-credentials: false'),
            ('string false is not boolean false', lambda job, step: step.update({'with': {'persist-credentials': 'false'}}), 'explicit persist-credentials: false'),
            ('checkout spelled with case and an empty path segment', lambda job, step: (step.pop('with'), step.update(uses='Actions/Checkout//@'+sha)), 'explicit persist-credentials: false'),
            ('job-level write permission', lambda job, step: job.update(permissions={'contents': 'write'}), 'read-only job permissions'),
        ]:
            data = copy.deepcopy(original)
            job = data['jobs']['check']
            mutate(job, job['steps'][0])
            path.write_text(yaml.safe_dump(data, sort_keys=False))
            check(label, expected)
        path.write_text(yaml.safe_dump(original, sort_keys=False))
        check('YAML on key parsed as True')
        extra = folder/'.github/workflows/extra.yaml'
        extra.write_text('permissions: {contents: read}\njobs:\n  test:\n    steps:\n      - uses: actions/setup-node@v4\n')
        check('unpinned action in another .yaml workflow', 'pin actions to commit SHAs')
        extra.write_text('permissions: {contents: read}\njobs:\n  reuse:\n    uses: octo/repo/.github/workflows/x.yml@main\n')
        check('unpinned reusable workflow job', 'pin actions to commit SHAs')


if __name__ == '__main__':
    main()
