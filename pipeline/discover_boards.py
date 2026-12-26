"""Self-service public ATS board slug/host discovery via Wayback Machine CDX and crt.sh.

Lets any user or AI build their own `local/boards.json` from public web archives and
certificate transparency logs — zero private or pre-scraped company databases required.
"""

from __future__ import annotations

import json
import re
import time
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

USER_AGENT = "joblane-open-pipeline/0.2 (+https://github.com/HemangKumawat/joblane)"

_NOISE_SUBDOMAINS = frozenset(
    {
        "www",
        "api",
        "app",
        "mail",
        "blog",
        "help",
        "docs",
        "status",
        "staging",
        "dev",
        "test",
        "demo",
        "sandbox",
        "support",
        "cdn",
        "static",
        "assets",
        "admin",
        "login",
        "auth",
    }
)

# Public ATS URL patterns for Wayback CDX discovery.
PLATFORM_SPECS: dict[str, dict[str, str]] = {
    "greenhouse": {
        "cdx_url": "boards.greenhouse.io/{prefix}*",
        "regex": r"boards\.greenhouse\.io/([a-z0-9][a-z0-9_-]{1,60})(?:/|$)",
        "kind": "slug",
    },
    "lever": {
        "cdx_url": "jobs.lever.co/{prefix}*",
        "regex": r"jobs\.lever\.co/([a-z0-9][a-z0-9_-]{1,60})(?:/|$)",
        "kind": "slug",
    },
    "ashby": {
        "cdx_url": "jobs.ashbyhq.com/{prefix}*",
        "regex": r"jobs\.ashbyhq\.com/([a-z0-9][a-z0-9_.-]{1,60})(?:/|$)",
        "kind": "slug",
    },
    "personio": {
        "cdx_url": "{prefix}*.jobs.personio.de/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60})\.jobs\.personio\.de",
        "kind": "slug",
    },
    "smartrecruiters": {
        "cdx_url": "jobs.smartrecruiters.com/{prefix}*",
        "regex": r"jobs\.smartrecruiters\.com/([A-Za-z0-9][A-Za-z0-9_-]{1,60})(?:/|$)",
        "kind": "slug",
    },
    "recruitee": {
        "cdx_url": "{prefix}*.recruitee.com/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60}\.recruitee\.com)",
        "kind": "host",
    },
    "teamtailor": {
        "cdx_url": "{prefix}*.teamtailor.com/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60}\.teamtailor\.com)",
        "kind": "host",
    },
    "breezy": {
        "cdx_url": "{prefix}*.breezy.hr/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60}\.breezy\.hr)",
        "kind": "host",
    },
    "bamboohr": {
        "cdx_url": "{prefix}*.bamboohr.com/careers*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60}\.bamboohr\.com)",
        "kind": "host",
    },
    "softgarden": {
        "cdx_url": "{prefix}*.softgarden.io/job/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60})\.softgarden\.io",
        "kind": "slug",
    },
    "onlyfy": {
        "cdx_url": "{prefix}*.onlyfy.jobs/job/*",
        "regex": r"https?://([a-z0-9][a-z0-9-]{1,60})\.onlyfy\.jobs",
        "kind": "slug",
    },
}


def _http_get_json(url: str, timeout: float = 20.0) -> Any:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8", errors="ignore"))


def parse_cdx_rows(platform: str, rows: list[list[str]]) -> list[str]:
    """Extract clean slugs or hosts from Wayback CDX JSON rows."""
    spec = PLATFORM_SPECS[platform]
    pat = re.compile(spec["regex"], re.IGNORECASE)
    found: set[str] = set()
    for row in rows[1:] if rows and rows[0] == ["original"] else rows:
        if not row:
            continue
        url = row[0] if isinstance(row, list) else str(row)
        m = pat.search(url)
        if not m:
            continue
        val = m.group(1).strip().lower() if platform != "smartrecruiters" else m.group(1).strip()
        head = val.split(".", 1)[0].lower()
        if head in _NOISE_SUBDOMAINS or head in {"embed", "oneclick-ui", "ni", "job", "jobs", "careers"}:
            continue
        found.add(val)
    return sorted(found)


def discover_platform_wayback(
    platform: str,
    prefixes: list[str],
    since: str = "20250601",
    limit_per_prefix: int = 1000,
    delay_s: float = 0.4,
) -> list[str]:
    """Discover public ATS boards for one platform via Wayback CDX."""
    if platform not in PLATFORM_SPECS:
        raise ValueError(f"Unsupported platform: {platform}")
    spec = PLATFORM_SPECS[platform]
    collected: set[str] = set()
    for idx, prefix in enumerate(prefixes):
        params = urllib.parse.urlencode(
            {
                "url": spec["cdx_url"].format(prefix=prefix),
                "output": "json",
                "fl": "original",
                "from": since,
                "collapse": "urlkey",
                "limit": str(limit_per_prefix),
                "filter": "statuscode:200",
            }
        )
        url = f"https://web.archive.org/cdx/search/cdx?{params}"
        try:
            rows = _http_get_json(url, timeout=25.0)
            if isinstance(rows, list):
                collected.update(parse_cdx_rows(platform, rows))
        except Exception:
            pass
        if delay_s > 0 and idx + 1 < len(prefixes):
            time.sleep(delay_s)
    return sorted(collected)


def discover_boards(
    platforms: list[str],
    prefixes: list[str],
    since: str = "20250601",
    limit_per_prefix: int = 1000,
    existing_path: Path | None = None,
) -> dict[str, Any]:
    """Discover boards across multiple ATS platforms and merge with any existing boards file."""
    merged: dict[str, Any] = {
        "feeds": {"arbeitnow": True, "bundesagentur": {"enabled": False, "queries": []}},
        "boards": {},
    }
    if existing_path and existing_path.is_file():
        try:
            loaded = json.loads(existing_path.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                merged.update(loaded)
        except ValueError:
            pass

    boards = dict(merged.get("boards") or {})
    for plat in platforms:
        if plat not in PLATFORM_SPECS:
            continue
        prev = set(boards.get(plat) or [])
        found = discover_platform_wayback(
            plat,
            prefixes=prefixes,
            since=since,
            limit_per_prefix=limit_per_prefix,
        )
        boards[plat] = sorted(prev | set(found))
    merged["boards"] = boards
    return merged
