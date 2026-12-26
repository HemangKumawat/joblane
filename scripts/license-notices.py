#!/usr/bin/env python3
"""Inventory every locked crate and retain its packaged licenses. No network calls."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
# Explicit choices for expressions with mandatory additional terms.
CHOICES = {
    '(Apache-2.0 OR MIT) AND BSD-3-Clause': 'MIT AND BSD-3-Clause',
    '(MIT OR Apache-2.0) AND Unicode-3.0': 'MIT AND Unicode-3.0',
    'MIT AND BSD-3-Clause': 'MIT AND BSD-3-Clause',
    'Apache-2.0 AND ISC': 'Apache-2.0 AND ISC',
}

def outputs():
    result = subprocess.run(['cargo', 'metadata', '--offline', '--locked', '--format-version', '1',
                             '--manifest-path', str(ROOT/'config/Cargo.toml')], check=True, capture_output=True)
    packages = [p for p in json.loads(result.stdout)['packages'] if p['name'] != 'joblane']
    lock = tomllib.loads((ROOT/'config/Cargo.lock').read_text())['package']
    assert {(p['name'], p['version']) for p in packages} == {(p['name'], p['version']) for p in lock if 'source' in p}, 'Unreviewed lock entries'
    files = {}
    rows = ['THIRD-PARTY INVENTORY', 'Every Cargo.lock crate, including target-specific and build dependencies.',
            'MIT is selected where offered. Mandatory additional licenses remain applicable.',
            'License texts retain upstream notices. Paths below are relative to docs/.',
            'No dependency source or AI CLI is vendored. See licensing.txt for details.', '']
    mit = (ROOT/'LICENSE').read_text().split('Permission is hereby')[1]
    for p in sorted(packages, key=lambda p: (p['name'], p['version'])):
        expression = p['license']
        assert expression, p['name']+' has no license'
        selected = CHOICES.get(expression)
        if not selected:
            options = re.split(r'\s+OR\s+|\s*/\s*', expression)
            selected = 'MIT' if 'MIT' in options else 'Apache-2.0' if 'Apache-2.0' in options else expression
        assert selected in {'MIT', 'Apache-2.0', 'ISC', 'Zlib', 'BSD-3-Clause', 'Unicode-3.0',
                            'CDLA-Permissive-2.0', 'Apache-2.0 WITH LLVM-exception', *CHOICES.values()}, (p['name'], expression)
        directory = Path(p['manifest_path']).parent
        texts = []
        for f in sorted(directory.rglob('*')):
            if f.is_file() and f.suffix not in {'.a', '.lib', '.rs', '.c', '.h'} and (any(term in f.name.lower() for term in ('license', 'licence', 'copying', 'copyright', 'notice', 'authors'))
                                or any(part.upper() == 'LICENSES' for part in f.parts[len(directory.parts):])):
                texts.append((f.relative_to(directory).as_posix(), f.read_text()))
        # Repository symlinks can be packaged as one-line path stubs ("../LICENSE-MIT"), not notices.
        texts = [(name, text) for name, text in texts if not re.fullmatch(r'\.\./[\w./-]+\s*', text)]
        if not texts:
            if p['name'] == 'qrcodegen':
                texts = [('src/lib.rs header', (directory/'src/lib.rs').read_text().split('*/', 1)[0]+'*/\n')]
            elif p['name'] in {'adobe-cmap-parser', 'pdf-extract', 'type1-encoding-parser'}:
                # These MIT crates omit a LICENSE file from their published tarball.
                texts = [('MIT (manifest declaration; attribution from package authors)',
                          'Copyright (c) Jeff Muizelaar and contributors\n\nPermission is hereby'+mit)]
            elif p['name'].startswith('winapi-'):
                peer = next(q for q in packages if q['name'] == 'winapi')
                texts = [('upstream winapi-rs LICENSE-MIT', (Path(peer['manifest_path']).parent/'LICENSE-MIT').read_text())]
            elif p['name'].startswith('sqlx-'):
                peer = Path(next(q for q in packages if q['name'] == 'sqlx')['manifest_path']).parent
                texts = [('upstream sqlx '+name, (peer/name).read_text()) for name in ('LICENSE-APACHE', 'LICENSE-MIT')]
            else:
                raise ValueError('Missing license text: '+p['name'])
        refs = []
        for source, text in texts:
            # Split very long upstream notice bundles without altering any lines.
            lines = text.splitlines(keepends=True)
            for offset in range(0, len(lines), 440):
                chunk = ''.join(lines[offset:offset+440])
                name = 'licenses/'+hashlib.sha256(chunk.encode()).hexdigest()[:24]+'.txt'
                files['docs/'+name] = chunk
                refs.append(name)
        rows.append(f"{p['name']} {p['version']} | declared: {expression} | selected: {selected} | {p['repository'] or 'https://crates.io/crates/'+p['name']} | "+', '.join(dict.fromkeys(refs)))
    notice = 'MIT License\n\nCopyright (c) 2026 Mads Lorentzen\n\nPermission is hereby'+mit
    name = 'licenses/'+hashlib.sha256(notice.encode()).hexdigest()[:24]+'.txt'
    files['docs/'+name] = notice
    rows += ['', 'ai-job-search (MIT) Copyright (c) 2026 Mads Lorentzen, https://github.com/MadsLorentzen/ai-job-search @0f6480d, ATS host list, layout and date heuristics, advisory language and permit verdict tiers, per-question answer workflow, application tracking vocabulary, deadline urgency, quiet-application sweep, stage-reached funnel and rejection rate, English recruiter-reply signals and conflict rule, follow-up cadence, interview document-consistency and evidence-first terminal rules, job_key | '+name,
             'Embedded: @xterm/xterm 5.5.0 and @xterm/addon-fit 0.10.0: MIT; full notices in src/ui/xterm/LICENSE and LICENSE-fit. PINS.json identifies modifications.',
             'Patch: src/pdf_compat.rs adapts pdf-extract 0.12.1 (MIT); its notice above is retained.',
             'Development only: playwright 1.59.1 and playwright-core 1.59.1 (Apache-2.0), fsevents 2.3.2 (MIT). package-lock.json pins these; npm distributes their full notices. No npm code ships in the executable.',
             'External tools: user-installed Chromium/Chrome/Edge, Tailscale and AI CLIs are not bundled; their own terms apply.']
    files['docs/third-party.txt'] = '\n'.join(rows)+'\n'
    embedded = ['docs/third-party.txt', 'src/ui/native-licenses.txt', 'src/ui/xterm/LICENSE', 'src/ui/xterm/LICENSE-fit'] + sorted(files.keys() - {'docs/third-party.txt'})
    files['src/third_party.rs'] = '// Generated by scripts/license-notices.py. Full notices ship inside the binary.\n#[rustfmt::skip]\npub fn text() -> String {\n    [\n'+''.join(f'        include_str!("../{f}"),\n' for f in embedded)+'    ].join("\\n")\n}\n'
    return files, len(packages)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    files, count = outputs()
    for path in (ROOT/'docs/licenses').glob('*.txt'):
        relative = path.relative_to(ROOT).as_posix()
        if relative not in files:
            assert not args.check, 'Stale notice: '+relative
            assert path.stem == hashlib.sha256(path.read_bytes()).hexdigest()[:24], 'Unknown notice: '+relative
            path.unlink()
    for name, text in files.items():
        path = ROOT/name
        if args.check:
            assert path.is_file() and path.read_text() == text, 'Regenerate notices: '+name
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
    print(f'PASS licenses: {count} locked crates, ai-job-search, xterm and fit, compatibility patch, development-only npm dependencies; full notices retained')

if __name__ == '__main__':
    main()
