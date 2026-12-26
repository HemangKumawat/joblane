"""Config-driven candidate fit scorer (zero hardcoded personal criteria).

Reads `local/search.yaml` + `local/facts.json` (+ optional `local/applications.jsonl` for
company cooldown) and produces a transparent, reproducible ranked shortlist.
"""

from __future__ import annotations

import datetime as dt
import json
from pathlib import Path
from typing import Any

from pipeline.ats_xray import contains_phrase, normalize_text


def _load_recent_companies(applications_jsonl: Path | None, cooldown_days: int) -> set[str]:
    if not applications_jsonl or not applications_jsonl.is_file() or cooldown_days <= 0:
        return set()
    cutoff = dt.datetime.now(dt.timezone.utc) - dt.timedelta(days=cooldown_days)
    blocked: set[str] = set()
    for line in applications_jsonl.read_text(encoding="utf-8", errors="ignore").splitlines():
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        comp = normalize_text(str(row.get("company") or ""))
        ts_raw = str(row.get("applied_at") or row.get("timestamp") or "")
        if not comp:
            continue
        if ts_raw:
            try:
                ts = dt.datetime.fromisoformat(ts_raw.replace("Z", "+00:00"))
                if ts.tzinfo is None:
                    ts = ts.replace(tzinfo=dt.timezone.utc)
                if ts >= cutoff:
                    blocked.add(comp)
                continue
            except ValueError:
                pass
        if row.get("stage") in {"applied", "interview", "offer", "hired"}:
            blocked.add(comp)
    return blocked


def score_job(
    job: dict[str, Any],
    search_cfg: dict[str, Any],
    facts: dict[str, Any] | None = None,
    cooldown_companies: set[str] | None = None,
) -> dict[str, Any] | None:
    """Return scored job dict with transparent breakdown, or None if vetoed by user rules."""
    title = str(job.get("title") or "")
    location = str(job.get("location") or "")
    desc = str(job.get("description") or "")
    company = str(job.get("company") or "")
    emp = str(job.get("employment_type") or "")
    haystack = f"{title}\n{location}\n{emp}\n{desc}"

    comp_norm = normalize_text(company)
    blocklist = {normalize_text(c) for c in (search_cfg.get("exclude_companies") or []) if c}
    if comp_norm in blocklist or (cooldown_companies and comp_norm in cooldown_companies):
        return None

    for neg in search_cfg.get("exclude_title_keywords") or []:
        if neg and contains_phrase(neg, title):
            return None

    # Optional strict employment-type filter (e.g., require "werkstudent" / "working student" or "intern").
    req_emp = [x for x in (search_cfg.get("require_any_title_keywords") or []) if x]
    if req_emp and not any(contains_phrase(kw, f"{title} {emp}") for kw in req_emp):
        return None

    points = 0.0
    reasons: list[str] = []

    # 1. Target role title matches (up to 40 pts).
    role_hits = [kw for kw in (search_cfg.get("target_roles") or []) if kw and contains_phrase(kw, title)]
    if role_hits:
        pts = min(40.0, 20.0 + 10.0 * (len(role_hits) - 1))
        points += pts
        reasons.append(f"role:{','.join(role_hits[:3])}(+{pts:.0f})")

    # 2. Location / remote preference (up to 25 pts).
    loc_cfg = search_cfg.get("locations") or {}
    preferred_locs = [x for x in (loc_cfg.get("preferred") or []) if x]
    allowed_countries = [x for x in (loc_cfg.get("countries") or []) if x]
    allow_remote = bool(loc_cfg.get("remote_ok", True))
    is_remote = bool(job.get("remote")) or contains_phrase("remote", f"{title} {location}")

    loc_matched = False
    if any(contains_phrase(city, f"{location} {title}") for city in preferred_locs):
        points += 25.0
        reasons.append("location:preferred(+25)")
        loc_matched = True
    elif is_remote and allow_remote:
        points += 18.0
        reasons.append("location:remote(+18)")
        loc_matched = True
    elif any(contains_phrase(ctry, location) for ctry in allowed_countries):
        points += 12.0
        reasons.append("location:country(+12)")
        loc_matched = True

    if loc_cfg.get("strict_location") and not loc_matched:
        return None

    # 3. Skill overlap against verified_skills in facts.json + search bonus keywords (up to 30 pts).
    candidate_skills = list(dict.fromkeys((facts or {}).get("verified_skills") or []))
    bonus_keywords = list(dict.fromkeys(search_cfg.get("bonus_keywords") or []))
    skill_hits = [s for s in candidate_skills if s and contains_phrase(s, haystack)]
    bonus_hits = [b for b in bonus_keywords if b and contains_phrase(b, haystack)]
    if skill_hits:
        pts = min(22.0, len(skill_hits) * 4.5)
        points += pts
        reasons.append(f"skills:{','.join(skill_hits[:4])}(+{pts:.0f})")
    if bonus_hits:
        pts = min(8.0, len(bonus_hits) * 3.0)
        points += pts
        reasons.append(f"bonus:{','.join(bonus_hits[:3])}(+{pts:.0f})")

    # 4. Soft domain/penalty keywords (never hard-vetoes unless in exclude_title_keywords).
    for pen in search_cfg.get("penalty_keywords") or []:
        if pen and contains_phrase(pen, haystack):
            points -= 10.0
            reasons.append(f"penalty:{pen}(-10)")

    # 5. Freshness bonus if posted within 14 days (up to 5 pts).
    posted = str(job.get("posted_at") or "")
    if posted:
        try:
            pdate = dt.datetime.fromisoformat(posted[:10]).date()
            age = (dt.date.today() - pdate).days
            if 0 <= age <= 14:
                points += 5.0
                reasons.append("fresh<=14d(+5)")
        except ValueError:
            pass

    min_score = float(search_cfg.get("min_score", 15.0))
    if points < min_score:
        return None

    enriched = dict(job)
    enriched["fit_score"] = round(points, 1)
    enriched["matched_skills"] = skill_hits[:12]
    enriched["score_reasons"] = reasons
    return enriched


def score_shortlist(
    jobs: list[dict[str, Any]],
    search_cfg: dict[str, Any],
    facts: dict[str, Any] | None = None,
    applications_jsonl: Path | None = None,
) -> list[dict[str, Any]]:
    cooldown_days = int(search_cfg.get("company_cooldown_days", 30))
    cooldown = _load_recent_companies(applications_jsonl, cooldown_days)
    ranked: list[dict[str, Any]] = []
    for job in jobs:
        scored = score_job(job, search_cfg, facts=facts, cooldown_companies=cooldown)
        if scored is not None:
            ranked.append(scored)
    ranked.sort(key=lambda j: (-j["fit_score"], j["company"].lower(), j["title"].lower()))
    return ranked


def render_shortlist_markdown(jobs: list[dict[str, Any]], top_n: int = 50) -> str:
    lines = [
        f"# Ranked Job Shortlist ({len(jobs)} matches)",
        "",
        "| Score | Company | Role | Location | ATS | Signals | Link |",
        "|---:|---|---|---|---|---|---|",
    ]
    for job in jobs[:top_n]:
        sig = "; ".join(job.get("score_reasons") or [])
        loc = job.get("location") or ("Remote" if job.get("remote") else "-")
        lines.append(
            f"| {job['fit_score']:.0f} | {job['company']} | {job['title']} | {loc} | {job['ats']} | {sig} | [Open]({job['url']}) |"
        )
    return "\n".join(lines) + "\n"
