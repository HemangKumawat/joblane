"""Frozen, invented CVs only. No runtime randomisation or downloaded documents."""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / 'tests/rrsi'


def shown(path):
    # Reports are committed: no checkout or home paths.
    path = Path(path)
    for base, label in ((ROOT, '.'), (Path.home(), '~')):
        if path.is_relative_to(base):
            return str(Path(label)/path.relative_to(base))
    return str(path)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def load():
    raw = (CORPUS / 'corpus.json').read_bytes()
    cases = json.loads(raw)
    assert len(cases) == 18 and len({c['id'] for c in cases}) == 18
    for case in cases:
        assert case['split'] in ('train', 'holdout')
        path = CORPUS / (case['id'] + '.pdf')
        assert digest(path.read_bytes()) == case['pdf_sha256'], 'Frozen PDF changed'
    return cases, digest(raw)


def text_accuracy(expected, actual):
    # Token edit accuracy preserves order and German characters (no accent folding).
    import unicodedata
    a = unicodedata.normalize('NFC', expected).split()
    b = unicodedata.normalize('NFC', actual).split()
    previous = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        row = [i]
        for j, y in enumerate(b, 1):
            row.append(min(row[-1] + 1, previous[j] + 1, previous[j-1] + (x != y)))
        previous = row
    return max(0, 1 - previous[-1] / max(len(a), len(b), 1))


def score(case, report):
    text = text_accuracy(case['text'], report.get('text', ''))
    expected = case['fields']
    fields = report.get('fields', {})
    field_score = sum(fields.get(k) == v for k, v in expected.items()) / len(expected)
    return {'text_accuracy': text, 'field_accuracy': field_score,
            'reward': .8 * text + .2 * field_score}
