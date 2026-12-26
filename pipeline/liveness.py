"""Fail-safe URL liveness gate for job postings.

Distinguishes confirmed-dead postings (HTTP 404/410 or explicit EN/DE closed markers) from
transient/bot-protected responses (HTTP 403/429/5xx/timeouts). Unreachable URLs are KEPT
rather than silently discarded, and only expire after >=3 unreachable checks spanning >=7 days.
"""

from __future__ import annotations

import concurrent.futures
import datetime as dt
import re
import sqlite3
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

USER_AGENT = "joblane-open-pipeline/0.2 (+https://github.com/HemangKumawat/joblane)"

_CLOSED_PATTERNS = (
    re.compile(r"\b(?:this\s+)?(?:position|role|job)\s+(?:has\s+been\s+filled|is\s+no\s+longer\s+(?:open|available))\b", re.I),
    re.compile(r"\bno\s+longer\s+accepting\s+applications\b", re.I),
    re.compile(r"\bjob\s+not\s+found\b", re.I),
    re.compile(r"\b(?:stelle|stellenanzeige|position)\s+ist\s+(?:nicht\s+mehr\s+verf[uü]gbar|bereits\s+besetzt)\b", re.I),
    re.compile(r"\bbewerbungsfrist\s+ist\s+abgelaufen\b", re.I),
)

_DDL = """
CREATE TABLE IF NOT EXISTS liveness_failures (
    url             TEXT PRIMARY KEY,
    first_failed_at TEXT NOT NULL,
    last_failed_at  TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 1,
    reason          TEXT
);
"""


def classify_response(status_code: int, body_snippet: str = "") -> tuple[str, str]:
    """Classify an HTTP response into ('live' | 'dead' | 'unreachable', reason)."""
    if status_code in (404, 410):
        return "dead", f"http_{status_code}"
    if status_code in (0, 403, 429) or status_code >= 500:
        return "unreachable", f"http_{status_code}"
    if 200 <= status_code < 400:
        for pat in _CLOSED_PATTERNS:
            if pat.search(body_snippet[:15000]):
                return "dead", "closed_marker"
        return "live", f"http_{status_code}"
    return "unreachable", f"http_{status_code}"


def probe_url(url: str, timeout: float = 8.0) -> tuple[str, str]:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            snippet = resp.read(16384).decode("utf-8", errors="ignore")
            return classify_response(int(resp.status), snippet)
    except urllib.error.HTTPError as err:
        return classify_response(int(err.code), "")
    except Exception as exc:
        return "unreachable", type(exc).__name__


class LivenessGate:
    def __init__(self, db_path: Path, expiry_attempts: int = 3, expiry_days: int = 7) -> None:
        self.db_path = db_path
        self.expiry_attempts = expiry_attempts
        self.expiry_days = expiry_days
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        with sqlite3.connect(self.db_path) as conn:
            conn.executescript(_DDL)

    def _record_unreachable(self, url: str, reason: str, now: dt.datetime) -> bool:
        """Increment unreachable counter; return True only when expiry threshold is reached."""
        now_iso = now.isoformat()
        with sqlite3.connect(self.db_path) as conn:
            row = conn.execute(
                "SELECT first_failed_at, attempts FROM liveness_failures WHERE url = ?",
                (url,),
            ).fetchone()
            if row is None:
                conn.execute(
                    "INSERT INTO liveness_failures(url, first_failed_at, last_failed_at, attempts, reason) "
                    "VALUES (?, ?, ?, 1, ?)",
                    (url, now_iso, now_iso, reason),
                )
                return False
            first_dt = dt.datetime.fromisoformat(row[0])
            attempts = int(row[1]) + 1
            conn.execute(
                "UPDATE liveness_failures SET last_failed_at = ?, attempts = ?, reason = ? WHERE url = ?",
                (now_iso, attempts, reason, url),
            )
            return attempts >= self.expiry_attempts and (now - first_dt) >= dt.timedelta(days=self.expiry_days)

    def _clear_url(self, url: str) -> None:
        with sqlite3.connect(self.db_path) as conn:
            conn.execute("DELETE FROM liveness_failures WHERE url = ?", (url,))

    def filter_jobs(
        self,
        jobs: list[dict[str, Any]],
        max_workers: int = 12,
        probe_fn=probe_url,
        now: dt.datetime | None = None,
    ) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        """Return (kept_jobs, dead_jobs). Unreachable jobs stay kept until persistent expiry."""
        check_time = now or dt.datetime.now(dt.timezone.utc)
        kept: list[dict[str, Any]] = []
        dead: list[dict[str, Any]] = []

        def check_one(job: dict[str, Any]) -> tuple[dict[str, Any], str, str]:
            url = job.get("url") or ""
            status, reason = probe_fn(url)
            return job, status, reason

        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(max_workers, 20))) as pool:
            for job, status, reason in pool.map(check_one, jobs):
                item = dict(job)
                url = item.get("canonical_url") or item.get("url") or ""
                if status == "live":
                    self._clear_url(url)
                    item["liveness"] = {"status": "live", "reason": reason}
                    kept.append(item)
                elif status == "dead":
                    item["liveness"] = {"status": "dead", "reason": reason}
                    dead.append(item)
                else:
                    expired = self._record_unreachable(url, reason, check_time)
                    item["liveness"] = {"status": "expired" if expired else "unreachable", "reason": reason}
                    if expired:
                        dead.append(item)
                    else:
                        kept.append(item)
        return kept, dead
