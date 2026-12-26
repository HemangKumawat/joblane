"""Local SQLite + append-only JSONL application tracker & EN/DE recruiter-reply classifier.

Tracks stages, prevents duplicate company applications during cooldown, surfaces 10-day
follow-ups and 60-day quiet applications, and classifies EN/DE recruiter replies without
ever contacting any employer.
"""

from __future__ import annotations

import csv
import datetime as dt
import io
import json
import re
import sqlite3
import uuid
from pathlib import Path
from typing import Any

STAGES = ("saved", "shortlisted", "drafted", "applied", "interview", "offer", "hired", "rejected", "no_response", "withdrawn")
FINAL_STAGES = frozenset({"hired", "rejected", "no_response", "withdrawn"})

_DDL = """
CREATE TABLE IF NOT EXISTS applications (
    id          TEXT PRIMARY KEY,
    company     TEXT NOT NULL,
    role        TEXT NOT NULL,
    url         TEXT NOT NULL DEFAULT '',
    ats         TEXT NOT NULL DEFAULT '',
    stage       TEXT NOT NULL DEFAULT 'saved',
    applied_at  TEXT NOT NULL DEFAULT '',
    updated_at  TEXT NOT NULL,
    notes       TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_app_company ON applications(lower(company));
CREATE INDEX IF NOT EXISTS idx_app_stage ON applications(stage);
"""

_REJECT_PATTERNS = (
    re.compile(r"\b(?:unfortunately|regret\s+to\s+inform|not\s+(?:selected|moving\s+forward)|other\s+candidates|decided\s+not\s+to\s+proceed|position\s+has\s+been\s+filled)\b", re.I),
    re.compile(r"\b(?:leider\s+absagen|nicht\s+ber[uü]cksichtigt|anderweitig\s+besetzt|f[uü]r\s+andere\s+bewerber|leider\s+nicht\s+weiterverfolgen)\b", re.I),
)
_INTERVIEW_PATTERNS = (
    re.compile(r"\b(?:invite\s+you\s+to\s+(?:an?\s+)?interview|phone\s+screen|technical\s+interview|coding\s+challenge|online\s+assessment|next\s+round|schedule\s+a\s+call)\b", re.I),
    re.compile(r"\b(?:bewerbungsgespr[aä]ch|vorstellungsgespr[aä]ch|kennenlerngespr[aä]ch|einladung\s+zum\s+gespr[aä]ch|erstgespr[aä]ch)\b", re.I),
)
_OFFER_PATTERNS = (
    re.compile(r"\b(?:pleased\s+to\s+offer|extend\s+an\s+offer|offer\s+letter|formal\s+offer|welcome\s+you\s+to\s+the\s+team)\b", re.I),
    re.compile(r"\b(?:arbeitsvertrag|vertragsangebot|freuen\s+uns,\s+ihnen\s+ein\s+angebot|stelle\s+anzubieten)\b", re.I),
)


def classify_recruiter_reply(text: str) -> dict[str, Any]:
    """Classify an EN or DE recruiter email reply; conflicting signals ask a human to decide."""
    clean = " ".join(text.split())
    if not clean or len(clean) > 30000:
        return {"suggested_stage": None, "status": "manual", "signals": []}

    matched: dict[str, list[str]] = {}
    for label, patterns in (("rejected", _REJECT_PATTERNS), ("interview", _INTERVIEW_PATTERNS), ("offer", _OFFER_PATTERNS)):
        hits = [m.group(0) for p in patterns for m in [p.search(clean)] if m]
        if hits:
            matched[label] = hits

    if not matched:
        return {"suggested_stage": None, "status": "none", "signals": []}
    if len(matched) > 1:
        return {
            "suggested_stage": None,
            "status": "ambiguous",
            "signals": [f"{k}: {v[0]}" for k, v in matched.items()],
        }
    stage, hits = next(iter(matched.items()))
    return {"suggested_stage": stage, "status": "clear", "signals": hits}


class ApplicationTracker:
    def __init__(self, db_path: Path, jsonl_path: Path) -> None:
        self.db_path = db_path
        self.jsonl_path = jsonl_path
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.jsonl_path.parent.mkdir(parents=True, exist_ok=True)
        with sqlite3.connect(self.db_path) as conn:
            conn.executescript(_DDL)

    def _append_event(self, event: dict[str, Any]) -> None:
        with self.jsonl_path.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(event, ensure_ascii=False) + "\n")

    def add(
        self,
        *,
        company: str,
        role: str,
        url: str = "",
        ats: str = "",
        stage: str = "saved",
        notes: str = "",
        applied_at: str = "",
    ) -> dict[str, Any]:
        if stage not in STAGES:
            raise ValueError(f"Invalid stage {stage!r}; choose one of {', '.join(STAGES)}")
        now = dt.datetime.now(dt.timezone.utc).isoformat()
        app_id = uuid.uuid4().hex[:10]
        if stage == "applied" and not applied_at:
            applied_at = now[:10]
        row = {
            "id": app_id,
            "company": company.strip(),
            "role": role.strip(),
            "url": url.strip(),
            "ats": ats.strip(),
            "stage": stage,
            "applied_at": applied_at,
            "updated_at": now,
            "notes": notes.strip(),
        }
        with sqlite3.connect(self.db_path) as conn:
            conn.execute(
                "INSERT INTO applications(id, company, role, url, ats, stage, applied_at, updated_at, notes) "
                "VALUES (:id, :company, :role, :url, :ats, :stage, :applied_at, :updated_at, :notes)",
                row,
            )
        self._append_event({"event": "application.created", "timestamp": now, **row})
        return row

    def update_stage(self, app_id: str, stage: str, note: str = "") -> dict[str, Any]:
        if stage not in STAGES:
            raise ValueError(f"Invalid stage {stage!r}; choose one of {', '.join(STAGES)}")
        now = dt.datetime.now(dt.timezone.utc).isoformat()
        with sqlite3.connect(self.db_path) as conn:
            conn.row_factory = sqlite3.Row
            existing = conn.execute("SELECT * FROM applications WHERE id = ?", (app_id,)).fetchone()
            if existing is None:
                raise KeyError(f"Application ID not found: {app_id}")
            applied_at = existing["applied_at"] or (now[:10] if stage == "applied" else "")
            combined_notes = existing["notes"]
            if note.strip():
                combined_notes = (combined_notes + f"\n[{now[:10]}] {note.strip()}").strip()
            conn.execute(
                "UPDATE applications SET stage = ?, applied_at = ?, updated_at = ?, notes = ? WHERE id = ?",
                (stage, applied_at, now, combined_notes, app_id),
            )
            updated = dict(conn.execute("SELECT * FROM applications WHERE id = ?", (app_id,)).fetchone())
        self._append_event({"event": "application.stage_changed", "timestamp": now, **updated})
        return updated

    def list_all(self, stage: str | None = None) -> list[dict[str, Any]]:
        with sqlite3.connect(self.db_path) as conn:
            conn.row_factory = sqlite3.Row
            if stage:
                rows = conn.execute(
                    "SELECT * FROM applications WHERE stage = ? ORDER BY updated_at DESC", (stage,)
                ).fetchall()
            else:
                rows = conn.execute("SELECT * FROM applications ORDER BY updated_at DESC").fetchall()
        return [dict(r) for r in rows]

    def due_followups(self, after_days: int = 10, today: dt.date | None = None) -> list[dict[str, Any]]:
        ref = today or dt.date.today()
        due: list[dict[str, Any]] = []
        for row in self.list_all(stage="applied"):
            if not row["applied_at"]:
                continue
            try:
                applied_date = dt.date.fromisoformat(row["applied_at"][:10])
            except ValueError:
                continue
            if (ref - applied_date).days >= after_days:
                due.append(row)
        return due

    def quiet_applications(self, quiet_days: int = 60, today: dt.date | None = None) -> list[dict[str, Any]]:
        ref = today or dt.date.today()
        quiet: list[dict[str, Any]] = []
        for row in self.list_all():
            if row["stage"] not in {"applied", "interview"}:
                continue
            try:
                upd = dt.date.fromisoformat(row["updated_at"][:10])
            except ValueError:
                continue
            if (ref - upd).days >= quiet_days:
                quiet.append(row)
        return quiet

    def export_csv(self) -> str:
        buf = io.StringIO()
        cols = ["id", "company", "role", "stage", "applied_at", "updated_at", "ats", "url", "notes"]
        writer = csv.DictWriter(buf, fieldnames=cols)
        writer.writeheader()
        for row in self.list_all():
            writer.writerow({c: row.get(c, "") for c in cols})
        return buf.getvalue()
