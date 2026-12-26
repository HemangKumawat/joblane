"""Zero-leak privacy & secret scanner for open-source repos and public exports."""

from __future__ import annotations

import getpass
import ipaddress
import os
import re
import socket
from pathlib import Path

_SECRET_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("private_key", re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----")),
    ("token_prefix", re.compile(r"\b(?:gh[pousr]_|github_pat_|sk-proj-|sk-or-v1-|xox[baprs]-)[A-Za-z0-9_-]{20,}")),
    ("aws_key", re.compile(r"\bAKIA[A-Z0-9]{16}\b")),
    ("assigned_secret", re.compile(r"(?i)(?:api[_-]?key|access[_-]?token|password|secret)\s*[:=]\s*[\"'][A-Za-z0-9_+/=-]{32,}[\"']")),
    ("user_home_path", re.compile(r"(?i)(?<![\w/])/home/(?!test(?:/|\b)|user(?:/|\b)|example(?:/|\b)|runner(?:/|\b))[a-z0-9_.-]+")),
)

_SKIP_DIRS = frozenset({".git", ".gitnexus", "node_modules", "var", "target", "__pycache__", ".pytest_cache", ".venv", "venv"})


def scan_bytes(data: bytes, extra_forbidden: set[str] | None = None) -> list[str]:
    """Return list of privacy/secret findings for a raw blob."""
    text = data.decode("utf-8", errors="ignore")
    findings: list[str] = []

    for label, pat in _SECRET_PATTERNS:
        if pat.search(text):
            findings.append(label)

    # Local host/user discovery — never bake personal identifiers into source files.
    local_ids = {str(Path.home()), socket.gethostname()}
    user = getpass.getuser()
    if user not in {"runner", "root", "user", "test", "example"}:
        local_ids.add(user)
    if extra_forbidden:
        local_ids |= {x for x in extra_forbidden if x}
    for ident in local_ids:
        if ident and re.search(r"(?<![\w-])" + re.escape(ident) + r"(?![\w-])", text, re.I):
            findings.append("local_or_personal_identifier")
            break

    cgnat = ipaddress.ip_network("100.64.0.0/10")
    for ip_str in re.findall(r"\b100\.\d{1,3}\.\d{1,3}\.\d{1,3}\b", text):
        try:
            addr = ipaddress.ip_address(ip_str)
            if addr in cgnat and ip_str != "100.64.0.0":
                findings.append("private_cgnat_ip")
                break
        except ValueError:
            pass

    for host in re.findall(r"[\w.-]+\.ts\.net\b", text, re.I):
        if not host.lower().endswith(".tailnet-name.ts.net"):
            findings.append("private_tailscale_host")
            break

    return sorted(set(findings))


def scan_directory(root: Path, extra_forbidden: set[str] | None = None) -> list[str]:
    """Scan all non-ignored files under `root` (pruning ignored dirs); returns failure lines."""
    root = root.expanduser().resolve()
    failures: list[str] = []
    for dirpath, dirnames, filenames in os.walk(root):
        rel_dir = Path(dirpath).relative_to(root)
        # Prune skipped directories before descending so huge caches / node_modules / .git are never traversed.
        dirnames[:] = sorted(d for d in dirnames if d not in _SKIP_DIRS)
        if rel_dir.parts and rel_dir.parts[0] == "local":
            failures.append(f"{rel_dir}: personal local/ workspace must not be in a public export")
            dirnames[:] = []
            continue
        for fname in sorted(filenames):
            path = Path(dirpath) / fname
            rel = path.relative_to(root)
            if rel.name.startswith(".env") and rel.name != ".env.example":
                failures.append(f"{rel}: .env file must not be published")
                continue
            if path.is_symlink() or not path.is_file():
                continue
            for finding in scan_bytes(path.read_bytes(), extra_forbidden=extra_forbidden):
                failures.append(f"{rel}: {finding}")
    return failures
