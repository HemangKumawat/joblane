#!/usr/bin/env python3
"""Create a separate, single-commit source export. Never change the source git history."""
import argparse
import getpass
import html
import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
ROOT_FILES = {'.gitignore', '.gitleaksignore', 'AGENTS.md', 'CLAUDE.md', 'GEMINI.md', 'MEMO.md', 'README.md', 'CONTRIBUTING.md', 'SECURITY.md', 'LICENSE', 'NOTICE', 'package.json', 'package-lock.json'}
TREES = {'src', 'config', 'scripts', 'tests', 'pipeline', 'templates', 'eval', '.github'}
DOCS = {'local-development.txt', 'licensing.txt', 'third-party.txt', 'AI_ONBOARDING_PLAYBOOK.md'}
SKIP = {'.git', 'var', 'local', 'node_modules', '__pycache__', '.pytest_cache'}


def allowed(path):
    parts = path.parts
    if path.is_absolute() or not parts or any(part in SKIP or part == '..' for part in parts):
        return False
    return (len(parts) == 1 and parts[0] in ROOT_FILES
            or parts[0] in TREES
            or parts[0] == 'docs' and len(parts) > 1 and (parts[1] in DOCS or parts[1] == 'licenses'))


def package_issues(data):
    """Export test dependencies without executable package-manager hooks."""
    try:
        package = json.loads(data)
    except (ValueError, UnicodeDecodeError):
        return ['invalid package.json']
    if not isinstance(package, dict):
        return ['package.json must be an object']
    return [f'package.json forbids {key}' for key in ('scripts', 'trustedDependencies') if key in package]


def maintainer_url():
    """The compiled-in default from src/support.rs, so the app and README share one link."""
    source = (ROOT/'src/support.rs').read_text()
    match = re.search(r'^pub const DONATE_URL: &str = "([^"\\]*)";$', source, re.M)
    if not match:
        raise ValueError('src/support.rs must define pub const DONATE_URL: &str = "...";')
    return match.group(1)


def support_readme(text, value):
    if not value.strip():
        return text
    url = urlsplit(value)
    if (url.scheme != 'https' or not url.hostname or url.username or url.password
            or any(ord(c) < 32 or ord(c) == 127 for c in value)):
        raise ValueError('DONATE_URL must be an https URL without credentials')
    link = '<a href="'+html.escape(value, quote=True)+'" target="_blank" rel="noopener noreferrer">Support this project</a>'
    return text.replace('<!-- SUPPORT_LINK -->', link)


def issues(data):
    text = data.decode('utf-8', errors='ignore')
    # The published support link may legitimately name the maintainer's account.
    support = os.environ.get('DONATE_URL', maintainer_url()).strip()
    if support:
        text = text.replace(support, '').replace(html.escape(support, quote=True), '')
    reasons = []
    # Discover private machine/owner identifiers locally; never bake them into shipped code.
    private = {str(Path.home()), socket.gethostname()}
    owner = getpass.getuser()
    if owner not in {'runner', 'root', 'user', 'test'}:
        private.add(owner)
    if any(value and re.search(r'(?<![\w-])'+re.escape(value)+r'(?![\w-])', text, re.I) for value in private):
        reasons.append('local owner/home/hostname')
    patterns = [r'-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----',
                r'\b(?:gh[pousr]_|github_pat_|sk-proj-|sk-or-v1-)[A-Za-z0-9_-]{20,}',
                r'\bAKIA[A-Z0-9]{16}\b',
                r'(?i)(?:api[_-]?key|access[_-]?token|password)\s*[:=]\s*["\x27][A-Za-z0-9_+/=-]{32,}["\x27]',
                r'(?i)private[-]preview|job[-]ops|/tmp/claude-\d+',
                r'(?i)(?<![\w/])/home/(?!test(?:/|\b)|user(?:/|\b)|example(?:/|\b))[a-z0-9_.-]+']
    if any(re.search(pattern, text) for pattern in patterns):
        reasons.append('secret or internal-only content')
    for address in re.findall(r'\b100\.\d{1,3}\.\d{1,3}\.\d{1,3}\b', text):
        if ipaddress.ip_address(address) in ipaddress.ip_network('100.64.0.0/10') and address != '100.64.0.0':
            reasons.append('private network address')
    for host in re.findall(r'[\w.-]+\.ts\.net', text):
        if not host.endswith('.tailnet-name.ts.net'):
            reasons.append('private network hostname')
    return sorted(set(reasons))


def git(directory, *args, **kwargs):
    return subprocess.run(['git', '-C', str(directory), *args], check=True, capture_output=True, **kwargs).stdout


def scan(directory, history=True):
    failures = []
    count = 0
    for path in sorted(directory.rglob('*')):
        rel = path.relative_to(directory)
        if rel.parts[0] == '.git':
            continue
        if any(part in SKIP for part in rel.parts):
            # A committed export is judged by its tree below; ignored local residue never publishes.
            if not history:
                failures.append(str(rel)+': outside release allowlist')
            continue
        if path.is_symlink():
            failures.append(str(rel)+': symlink')
        elif path.is_file():
            count += 1
            if not allowed(rel) or rel.name.startswith('.env'):
                failures.append(str(rel)+': outside release allowlist')
            data = path.read_bytes()
            failures += [str(rel)+': '+why for why in issues(data)]
            if rel.name == 'package.json':
                failures += [str(rel)+': '+why for why in package_issues(data)]
    objects = 0
    if history:
        commits = git(directory, 'rev-list', '--all').splitlines()
        if len(commits) != 1 or git(directory, 'remote').strip():
            failures.append('Export must have one commit and no remote')
        # The commit is what publishes, whatever the working tree holds now.
        for name in filter(None, git(directory, 'ls-tree', '-r', '-z', '--name-only', 'HEAD').decode().split('\0') if commits else []):
            if not allowed(Path(name)) or Path(name).name.startswith('.env'):
                failures.append('git '+name+': outside release allowlist')
            if Path(name).name == 'package.json':
                failures += ['git '+name+': '+why for why in package_issues(git(directory, 'cat-file', 'blob', 'HEAD:'+name))]
        if (directory/'.git/objects/info/alternates').exists():
            failures.append('Shared object history is forbidden')
        for line in git(directory, 'cat-file', '--batch-all-objects', '--batch-check=%(objectname) %(objecttype)').splitlines():
            oid, kind = line.decode().split()
            objects += 1
            failures += [f'git {kind} {oid[:12]}: '+why for why in issues(git(directory, 'cat-file', kind, oid))]
    if failures:
        raise ValueError('Export scan failed:\n'+'\n'.join(failures))
    print(f'PASS public export scan: {count} source files; {objects} git objects; no detected secrets, owner identifiers, private paths/network names or internal handoffs')


def copy_source(destination):
    if destination.exists():
        raise ValueError('Destination already exists; choose a fresh export folder')
    if destination == ROOT or destination.is_relative_to(ROOT):
        raise ValueError('Export must be outside the source checkout')
    # Read tracked and new, non-ignored files; never traverse local state/dependencies.
    names = git(ROOT, 'ls-files', '--cached', '--others', '--exclude-standard', '-z').decode().split('\0')
    destination.mkdir(mode=0o700, parents=True)
    for name in sorted(set(filter(None, names))):
        relative = Path(name)
        if not allowed(relative):
            continue
        source = ROOT/relative
        if source.is_symlink() or not source.is_file() or source.stat().st_size > 1_000_000:
            raise ValueError('Unsafe/missing/oversized release file: '+name)
        target = destination/relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
    readme = destination/'README.md'
    readme.write_text(support_readme(readme.read_text(), os.environ.get('DONATE_URL', maintainer_url())))
    scan(destination, history=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('destination', type=Path)
    parser.add_argument('--scan', action='store_true', help='Scan existing export files and every git object')
    args = parser.parse_args()
    destination = args.destination.expanduser().resolve()
    if not args.scan:
        copy_source(destination)
        # No personal template hooks; later hand commits use the neutral identity, not the global one.
        git(destination, 'init', '--template=', '--initial-branch=main')
        git(destination, 'config', 'user.name', 'Joblane contributors')
        git(destination, 'config', 'user.email', 'contributors@example.invalid')
        # This is the expressly requested export commit, never the private repository.
        paths = git(destination, 'ls-files', '--others', '--exclude-standard', '-z').decode().split('\0')
        for path in filter(None, paths):
            git(destination, 'add', '--', path)
        git(destination, '-c', 'user.name=Joblane contributors', '-c', 'user.email=contributors@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Prepare open-source release')
    scan(destination)


if __name__ == '__main__':
    main()
