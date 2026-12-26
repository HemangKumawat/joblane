"""Regression checks for fail-closed promotion, frozen corpus and token reading order."""
import copy
import importlib.util
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT/'scripts/rrsi'))
from corpus import text_accuracy

spec = importlib.util.spec_from_file_location('joblane_rrsi', ROOT/'scripts/rrsi/run.py')
rrsi = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rrsi)


def main():
    cases, fingerprint = rrsi.load()
    assert sum(c['split'] == 'holdout' for c in cases) == 9
    assert all(any(c['split'] == split and c['layout'] == layout for c in cases)
               for split in ('train', 'holdout') for layout in ('single', 'columns', 'table', 'form', 'quotes', 'inherited'))
    assert all(any(c['split'] == split and c['german'] for c in cases) for split in ('train', 'holdout'))
    assert rrsi.score(cases[0], {'text': cases[0]['text'], 'fields': cases[0]['fields']})['reward'] == 1
    assert rrsi.score(cases[0], {'text': 'wrong', 'fields': {}})['reward'] < .1
    rows = []
    for case in cases:
        for i in range(3):
            observed = {'text': case['text'], 'fields': case['fields']}
            rows.append({'id': case['id'], 'split': case['split'], 'trial': i,
                         'observed': observed, **rrsi.score(case, observed)})
    inc = {'k': 3, 'build_profile': 'release', 'policy': rrsi.POLICY, 'corpus_sha256': fingerprint,
           'scorer_sha256': rrsi.scorer_identity(), 'checks': {'pass': True, 'exit_code': 0, 'definition_sha256': rrsi.check_identity()},
           'extraction': rows, 'resources': [{key: 100 for key in rrsi.POLICY['resource_keys']} for _ in range(3)]}
    cand = copy.deepcopy(inc)
    for resource in cand['resources']:
        resource['install_bytes'] = 50
    assert rrsi.admit(inc, cand) == [], 'Smaller, equally accurate candidate should win'
    assert rrsi.admit(inc, inc), 'No strict improvement cannot promote'
    # A measured crash is a zero-quality incumbent observation, not a missing trial.
    crashed = copy.deepcopy(inc)
    for row in crashed['extraction']:
        row.update(error='extractor exited 134', observed={'text': '', 'fields': {}})
        row.update(rrsi.score(next(c for c in cases if c['id'] == row['id']), row['observed']))
    assert rrsi.admit(crashed, cand) == [], 'A fixed extractor must beat observed incumbent crashes'
    assert rrsi.admit(inc, crashed), 'Candidate crashes still block promotion'
    crashed['extraction'].pop()
    assert 'incumbent missing/duplicate trials' in rrsi.admit(crashed, cand)
    with patch.object(rrsi.subprocess, 'run', side_effect=RuntimeError('synthetic crash')):
        failed = rrsi.extract(cases[:1], ['synthetic'], 1)[0]
    assert failed['observed'] == {'text': '', 'fields': {}} and failed['reward'] == 0 and failed['error']
    mutations = [lambda c: c.update(k=2), lambda c: c.update(build_profile='debug'), lambda c: c.pop('build_profile'), lambda c: c['checks'].update(pass_=False, exit_code=1),
                 lambda c: c['checks'].update(definition_sha256='weakened'),
                 lambda c: c['extraction'].pop(), lambda c: c.update(corpus_sha256='changed'),
                 lambda c: c['extraction'][0].update(error='missing'),
                 lambda c: c['extraction'][0].update(reward=.9),
                 lambda c: c['extraction'][-1].update(split='train'),
                 lambda c: [r.update(peak_rss_bytes=101) for r in c['resources']],
                 lambda c: c['resources'][2].update(cold_start_ms=float('nan')),
                 lambda c: c['resources'].pop()]
    for mutate in mutations:
        bad = copy.deepcopy(cand)
        mutate(bad)
        assert rrsi.admit(inc, bad), 'Invalid candidate promoted'
    # Noisy runtime metrics: the incumbent's own trial spread is the noise band.
    noisy = copy.deepcopy(inc)
    for resource, peak in zip(noisy['resources'], (100, 104, 98)):
        resource['peak_rss_bytes'] = peak
    wrong = next(c for c in cases if c['split'] == 'holdout')
    for row in noisy['extraction']:
        if row['id'] == wrong['id']:
            row['observed'] = {'text': wrong['text'], 'fields': {**wrong['fields'], 'phone': 'missing'}}
            row.update(rrsi.score(wrong, row['observed']))
    better = copy.deepcopy(inc)
    for resource, peak in zip(better['resources'], (103, 99, 101)):
        resource['peak_rss_bytes'] = peak
    assert rrsi.admit(noisy, better) == [], 'Accuracy gain within resource noise should win'
    for resource, peak in zip(better['resources'], (111, 112, 113)):
        resource['peak_rss_bytes'] = peak
    assert 'resource regression peak_rss_bytes' in rrsi.admit(noisy, better), 'Regression beyond the noise band must lose'
    historical = copy.deepcopy(noisy)
    historical['checks']['definition_sha256'] = 'historical check suite'
    reasons = rrsi.admit(historical, better)
    assert 'changed check.sh/test definition' in reasons and 'resource regression peak_rss_bytes' in reasons, 'A directed check change must not hide resource regressions'
    same = copy.deepcopy(noisy)
    for resource, peak in zip(same['resources'], (101, 99, 103)):
        resource['peak_rss_bytes'] = peak
    assert rrsi.admit(noisy, same), 'Noise alone cannot promote'
    assert text_accuracy('Müller Grüße', 'Muller Grusse') < 1
    assert text_accuracy('one two three', 'three two one') < 1
    with tempfile.TemporaryDirectory(prefix='rrsi-footprint-', dir=ROOT/'var') as directory:
        folder = Path(directory)
        binary = folder/'joblane'
        binary.write_bytes(b'app')
        browser = folder/'browser'/'chrome'
        browser.parent.mkdir()
        browser.write_bytes(b'browser')
        (browser.parent/'resources').write_bytes(b'assets')
        with patch('measure.subprocess.run', return_value=SimpleNamespace(stdout='')):
            measured = rrsi.footprint(binary, {str(browser)})
        assert measured['app_owned_bytes'] == 3
        assert measured['user_browser_bytes'] == 13
        assert measured['bytes'] > 16, 'combined footprint retains the existing source/library accounting'
    print('PASS RRSI: 18 pinned CVs, train/holdout coverage; release profile, k>=3, full checks, complete trials, score/split identity, quality guard, noise-banded resource guard and strict wins')


if __name__ == '__main__':
    main()
