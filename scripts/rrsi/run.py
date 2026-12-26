#!/usr/bin/env python3
"""Measure incumbent/candidate; guarded offline selection. No model calls or automatic code edits."""
import argparse
import base64
import hashlib
import hmac
import json
import math
import os
import platform
import shutil
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

from corpus import CORPUS, ROOT, digest, load, score, shown
from measure import footprint, trial

UPSTREAM = {'repository': 'https://github.com/google-research/rrsi',
            'commit': 'be50316e1db05914068a973f322770ef08ed7ba1',
            'pin_sha256': 'cb08962f4de1418eb7f223eee9dbcba6b4cb5ea4a3ba2e3db547d15236198cee'}
POLICY = {'version': 3, 'k_min': 3, 'field_weight': .2, 'efficiency_weight': .05,
          'rule': 'Release builds only; all checks pass; no per-case ATS regression; no resource median above the incumbent max plus its own trial spread; strictly better utility on every holdout trial (k>=3), counting resource gains only beyond that spread. Missing trials score zero and block promotion.',
          'resource_keys': ['install_bytes', 'idle_rss_bytes', 'peak_rss_bytes', 'cold_start_ms', 'shipped_lines']}


def runtime_sources(root=ROOT):
    paths = [p for p in (root/'src').rglob('*') if p.is_file()]
    paths += [root/'scripts/run.sh', root/'scripts/joblane.sh']
    return sorted(p for p in paths if p.exists())


def identity(root=ROOT):
    files = runtime_sources(root) + [root/'config/Cargo.toml', root/'config/Cargo.lock', root/'package.json', root/'package-lock.json']
    return digest(b''.join(str(p.relative_to(root)).encode()+b'\0'+p.read_bytes() for p in files))


def scorer_identity():
    return digest((Path(__file__).read_bytes() + (Path(__file__).parent/'corpus.py').read_bytes()
                   + (Path(__file__).parent/'measure.py').read_bytes() + (ROOT/'scripts/local-flow.cjs').read_bytes()))


def extract(cases, command, k):
    rows = []
    for case in cases:
        for i in range(k):
            row = {'id': case['id'], 'split': case['split'], 'trial': i, 'reward': 0.0}
            try:
                result = subprocess.run(command, input=json.dumps({'cv_base64': base64.b64encode((CORPUS/(case['id']+'.pdf')).read_bytes()).decode(), 'job_text': 'Python microscopy'}),
                                        text=True, capture_output=True, timeout=25, check=True, cwd=ROOT)
                report = json.loads(result.stdout)['report']
                row['observed'] = {'text': report.get('text', ''), 'fields': report.get('fields', {})}
                row.update(score(case, row['observed']))
            except Exception as error:
                row['error'] = str(error)[:300]
                row['observed'] = {'text': '', 'fields': {}}
                row.update(score(case, row['observed']))
            rows.append(row)
    return rows


def check_identity(root=ROOT):
    files = [root/'scripts/check.sh', *sorted((root/'tests').rglob('*')), *sorted((root/'scripts').glob('*.cjs'))]
    return digest(b''.join(str(p.relative_to(root)).encode()+b'\0'+p.read_bytes() for p in files if p.is_file() and '__pycache__' not in p.parts))


def atomic_json(path, value):
    path = path.resolve()
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_suffix(path.suffix+'.tmp')
    encode = lambda item: json.dumps(item, ensure_ascii=False, allow_nan=False)
    rows = []
    for key, item in value.items():
        body = '[\n'+',\n'.join('    '+encode(v) for v in item)+'\n  ]' if isinstance(item, list) else encode(item)
        rows.append('  '+encode(key)+': '+body)
    temp.write_text('{\n'+',\n'.join(rows)+'\n}\n')
    temp.replace(path)


def evaluate(args):
    cases, corpus_hash = load()
    assert args.k >= 3, 'k must be >=3'
    root = args.source_root.resolve() if args.source_root else ROOT
    if root != ROOT and args.role != 'incumbent':
        raise ValueError('--source-root is only for re-measuring an incumbent')
    before, scoring, check_definition = identity(root), scorer_identity(), check_identity(root)
    logs = ROOT/'var/rrsi'/datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%S%f')
    logs.mkdir(parents=True)
    check_log = logs/'check.log'
    print('Running full scripts/check.sh', flush=True)
    with check_log.open('w') as log:
        check = subprocess.run(['bash', str(root/'scripts/check.sh')], cwd=root, stdout=log, stderr=subprocess.STDOUT)
    check_evidence = {'command': 'bash scripts/check.sh', 'exit_code': check.returncode,
                      'pass': check.returncode == 0, 'log': shown(check_log),
                      'log_sha256': digest(check_log.read_bytes()),
                      'script_sha256': digest((root/'scripts/check.sh').read_bytes()),
                      'definition_sha256': check_definition, 'source_root': shown(root)}
    if check.returncode:
        raise RuntimeError(f'check.sh failed; see {check_log}')
    # Build the selected source tree, but always use this harness's corpus/scorer/flow driver.
    subprocess.run(['cargo', 'build', '--release', '--offline', '--locked', '--manifest-path', str(root/'config/Cargo.toml'),
                    '--target-dir', str(root/'var/target'), '-j', os.environ.get('CARGO_BUILD_JOBS', '1')], cwd=root, check=True)
    binary = root/'var/target/release/joblane'
    profile = subprocess.run([str(binary), '--build-profile'], text=True, capture_output=True, timeout=10).stdout.strip()
    if profile != 'release':
        raise RuntimeError(f'{binary} is a {profile or "unknown"} build; RRSI measures only the release profile')
    source = runtime_sources(root)
    lines = sum(len([line for line in p.read_text().splitlines() if line.strip()]) for p in source)
    command = [str(binary), '--inspect-pdf']
    rows = extract(cases, command, args.k)
    resources, executables = [], None
    for i in range(args.k):
        print(f'Synthetic resource trial {i+1}/{args.k}', flush=True)
        measured, seen = trial(binary, i, logs, root)
        resources.append(measured)
        # Only what every trial ran counts: a utility that outlived two samples once must not let
        # an unchanged candidate "win" install bytes against this report.
        executables = seen if executables is None else executables & seen
    install = footprint(binary, executables, root)
    for measured in resources:
        measured.update(install_bytes=install['bytes'], shipped_lines=lines)
    assert (identity(root), scorer_identity(), check_identity(root), load()[1]) == (before, scoring, check_definition, corpus_hash), 'Source/scorer/checks/corpus changed during evaluation; discard measurements'
    result = {'schema': 1, 'role': args.role, 'created_utc': datetime.now(timezone.utc).isoformat(),
              'upstream': UPSTREAM, 'policy': POLICY, 'corpus_sha256': corpus_hash,
              'scorer_sha256': scoring, 'source_sha256': before,
              'binary_sha256': digest(binary.read_bytes()), 'binary': shown(binary), 'build_profile': profile,
              'k': args.k, 'checks': check_evidence, 'extraction': rows,
              'accuracy': {split: {metric: statistics.mean(r.get(metric, 0) for r in rows if r['split'] == split)
                                  for metric in ('reward', 'text_accuracy', 'field_accuracy')}
                           for split in ('train', 'holdout')},
              'resources': resources, 'resource_medians': {key: statistics.median(r[key] for r in resources) for key in POLICY['resource_keys']},
              'install_footprint': install,
              'app_owned_installed_bytes': binary.stat().st_size,
              'shipped_code': {'nonblank_lines': lines, 'files': [str(p.relative_to(root)) for p in source]},
              'extractor_command': [shown(part) for part in command], 'environment': {
                  'system': platform.platform(), 'cpu_count': os.cpu_count(), 'load_average': os.getloadavg(),
                  # Keyed, as machine-id(5) asks: identifies the machine without exposing its ID.
                  'machine_sha256': hmac.new(b'joblane-rrsi', Path('/etc/machine-id').read_bytes(), hashlib.sha256).hexdigest(),
                  'node': subprocess.check_output([shutil.which('node'), '--version'], text=True).strip(),
                  'rustc': subprocess.check_output(['rustc', '--version'], text=True).strip(),
                  'git_commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=root, text=True, capture_output=True).stdout.strip(),
                  'git_dirty': bool(subprocess.run(['git', 'status', '--porcelain'], cwd=root, text=True, capture_output=True).stdout.strip())},
              'measurement_limits': 'Linux native release build, warm filesystem cache; cold means fresh process to first HTTP 200 (0.2 ms poll), includes account bootstrap. Install bytes count only executables the app tree ran in every trial, their libraries, src and launchers. RSS is summed process RSS (shared pages double count), sampled ~100ms for gateway descendants and uniquely marked detached workers. Test driver Chromium is excluded. Host is contended; compare on the same machine. Optional CLI downloads/logins untested. Holdout is operator-visible: repeated use can overfit; refresh it before a release claim.'}
    atomic_json(args.output, result)
    print(json.dumps({'output': str(args.output), 'accuracy': result['accuracy'], 'resources': result['resource_medians']}, indent=2))


def admit(inc, cand):
    reasons = []
    cases, corpus_hash = load()
    if cand.get('policy') != POLICY or cand.get('corpus_sha256') != corpus_hash or cand.get('scorer_sha256') != scorer_identity():
        reasons.append('not current frozen policy/corpus/scorer')
    for key in ('corpus_sha256', 'scorer_sha256', 'policy'):
        if inc.get(key) != cand.get(key):
            reasons.append('changed '+key)
    if inc.get('checks', {}).get('definition_sha256') != cand.get('checks', {}).get('definition_sha256') or cand.get('checks', {}).get('definition_sha256') != check_identity():
        reasons.append('changed check.sh/test definition')
    if inc.get('environment', {}).get('machine_sha256') != cand.get('environment', {}).get('machine_sha256'):
        reasons.append('different measurement machine')
    if inc.get('environment', {}).get('cpu_count') != cand.get('environment', {}).get('cpu_count'):
        reasons.append('different measurement machine')
    if inc.get('build_profile') != 'release' or cand.get('build_profile') != 'release':
        reasons.append('requires release-profile measurements')
    k = cand.get('k', 0)
    if type(k) is not int or k < 3 or inc.get('k') != k:
        reasons.append('requires matching k>=3')
        return reasons
    for label, result in [('incumbent', inc), ('candidate', cand)]:
        checks = result.get('checks', {})
        if checks.get('pass') is not True or checks.get('exit_code') != 0:
            reasons.append(label+' check.sh not 100% pass')
        rows = result.get('extraction', [])
        expected = {(c['id'], i) for c in cases for i in range(k)}
        if len(rows) != len(expected) or {(r.get('id'), r.get('trial')) for r in rows} != expected:
            reasons.append(label+' missing/duplicate trials')
        if any(('error' in r and (label != 'incumbent' or r.get('observed') != {'text': '', 'fields': {}} or r.get('reward') != 0)) or not math.isfinite(r.get('reward', float('nan'))) or not 0 <= r['reward'] <= 1 for r in rows):
            reasons.append(label+' failed/invalid extraction')
        by_id = {c['id']: c for c in cases}
        for row in rows:
            case = by_id.get(row.get('id'))
            if case and (row.get('split') != case['split'] or 'observed' not in row or score(case, row['observed'])['reward'] != row.get('reward')):
                reasons.append(label+' altered score/split')
        if len(result.get('resources', [])) != k:
            reasons.append(label+' missing resource trials')
        elif any(not isinstance(r.get(key), (int, float)) or not math.isfinite(r[key]) or r[key] <= 0 for r in result['resources'] for key in POLICY['resource_keys']):
            reasons.append(label+' invalid resource measurement')
    # Keep this rejection, while still exposing resource/quality results for a directed test change.
    if any(reason != 'changed check.sh/test definition' for reason in reasons):
        return reasons
    a = {(r['id'], r['trial']): r for r in inc['extraction']}
    for row in cand['extraction']:
        if row['reward'] < a[row['id'], row['trial']]['reward']:
            reasons.append('ATS regression '+row['id'])
    # Noise band = the incumbent's own spread over its k trials (zero for byte sizes and lines).
    # Only candidate medians beyond it count, as regression or as gain.
    gains = []
    for key in POLICY['resource_keys']:
        old = [r[key] for r in inc['resources']]
        low, high = min(old), max(old)
        new = statistics.median(r[key] for r in cand['resources'])
        if new > high + (high - low):
            reasons.append('resource regression '+key)
        gains.append(max(0.0, (low - (high - low) - new) / statistics.median(old)))
    efficiency = statistics.mean(gains)
    for i in range(k):
        before = statistics.mean(r['reward'] for r in inc['extraction'] if r['split'] == 'holdout' and r['trial'] == i)
        after = statistics.mean(r['reward'] for r in cand['extraction'] if r['split'] == 'holdout' and r['trial'] == i)
        if after-before + POLICY['efficiency_weight']*efficiency <= 1e-9:
            reasons.append(f'no strict holdout win trial {i}')
    return sorted(set(reasons))


def select(args):
    if args.promote and args.promote.exists():
        # After a promotion, the promoted report is the only valid incumbent.
        pointer = json.loads(args.promote.read_bytes())
        args.incumbent = args.incumbent or ROOT/Path(pointer['report']).expanduser()
        if digest(args.incumbent.read_bytes()) != pointer['sha256']:
            raise SystemExit(f'{args.incumbent} is not the promoted incumbent recorded in {args.promote}')
    args.incumbent = args.incumbent or ROOT/'docs/rrsi/baseline.json'
    inc_raw, cand_raw = args.incumbent.read_bytes(), args.candidate.read_bytes()
    inc, cand = json.loads(inc_raw), json.loads(cand_raw)
    reasons = admit(inc, cand)
    decision = {'promoted': not reasons, 'reasons': reasons, 'incumbent_sha256': digest(inc_raw),
                'candidate_sha256': digest(cand_raw), 'policy': POLICY}
    if inc.get('corpus_sha256') == cand.get('corpus_sha256') == load()[1] and inc.get('scorer_sha256') == cand.get('scorer_sha256') == scorer_identity():
        decision['holdout_trials'] = [
            {'trial': i, 'incumbent': statistics.mean(a), 'candidate': statistics.mean(b),
             'gain': statistics.mean(b)-statistics.mean(a)}
            for i in range(cand['k'])
            if len(a := [r['reward'] for r in inc['extraction'] if r['split'] == 'holdout' and r['trial'] == i]) == 9
            and len(b := [r['reward'] for r in cand['extraction'] if r['split'] == 'holdout' and r['trial'] == i]) == 9]
    if args.promote and not reasons:
        # Admission updates only an evidence pointer. It never deploys or rewrites source.
        atomic_json(args.promote, {'report': shown(args.candidate.resolve()), 'sha256': digest(cand_raw), 'decision': decision})
    print(json.dumps(decision, indent=2))
    return 1 if reasons else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='action', required=True)
    train = sub.add_parser('train', help='Inspect training cases only; never admissible for promotion')
    train.add_argument('--output', type=Path, required=True)
    ev = sub.add_parser('evaluate')
    ev.add_argument('--role', choices=['incumbent', 'candidate'], required=True)
    ev.add_argument('--k', type=int, default=3)
    ev.add_argument('--output', type=Path, required=True)
    ev.add_argument('--source-root', type=Path, help='Build/check an incumbent worktree; score with the current corpus and harness')
    sel = sub.add_parser('select')
    sel.add_argument('--incumbent', type=Path, help='Default: the report named by --promote, else docs/rrsi/baseline.json')
    sel.add_argument('--candidate', type=Path, required=True)
    sel.add_argument('--promote', type=Path, help='Write incumbent pointer only on admission')
    args = parser.parse_args()
    if not os.environ.get('CHROMIUM_PATH') and Path('/usr/bin/google-chrome').exists():
        os.environ['CHROMIUM_PATH'] = '/usr/bin/google-chrome'
    if args.action == 'train':
        binary = ROOT/'var/target/release/joblane'
        command = [str(binary), '--inspect-pdf']
        cases, fingerprint = load()
        rows = extract([c for c in cases if c['split'] == 'train'], command, 1)
        atomic_json(args.output, {'role': 'train-only', 'corpus_sha256': fingerprint, 'extraction': rows})
        return 0
    return evaluate(args) if args.action == 'evaluate' else select(args)


if __name__ == '__main__':
    sys.exit(main())
