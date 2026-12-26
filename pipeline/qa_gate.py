"""Deterministic Evidence & Anti-Hallucination QA Gate (zero network, zero send paths).

Hard-checks tailored CV specs (`tailor.json`), optional cover letters, application answers,
and rendered PDFs against the candidate's verified `facts.json` before any human submits.
"""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

from pipeline.ats_xray import contains_phrase, flatten_facts_text, run_ats_xray

_PLACEHOLDER_PATTERNS = (
    re.compile(r"\[(?:company|role|position|name|date|hiring\s+manager|insert[^\]]*|your[^\]]*)\]", re.I),
    re.compile(r"\{\{[^}]+\}\}"),
    re.compile(r"\b(?:TODO|TBD|FIXME|INSERT_[A-Z0-9_]+|PLACEHOLDER)\b"),
)

_SLOP_PHRASES = (
    "i am writing to express my keen interest",
    "passionate self-starter",
    "esteemed organization",
    "delve into",
    "rich tapestry",
    "synergistic",
    "hit the ground running",
    "dynamic fast-paced environment",
    "think outside the box",
    "results-driven professional",
)


def _find_placeholders(text: str) -> list[str]:
    found: list[str] = []
    for pat in _PLACEHOLDER_PATTERNS:
        for m in pat.finditer(text):
            tok = m.group(0)
            if tok not in found:
                found.append(tok)
    return found


def _find_slop(text: str) -> list[str]:
    low = text.lower()
    return [phrase for phrase in _SLOP_PHRASES if phrase in low]


def run_qa_gate(
    facts: dict[str, Any],
    tailor: dict[str, Any],
    pdf_path: Path | None = None,
    cover_text: str = "",
    jd_text: str = "",
) -> dict[str, Any]:
    """Run all deterministic pre-submission gates. Fails closed on unverified claims or placeholders."""
    hard_failures: list[dict[str, str]] = []
    warnings: list[dict[str, str]] = []

    facts_blob = flatten_facts_text(facts)
    verified_skills = [str(s) for s in (facts.get("verified_skills") or []) if str(s).strip()]

    # Gate 1: Every tailored skill must trace back to facts.json (verified_skills or confirmed evidence).
    tailored_skills = tailor.get("skills") or []
    unverified_skills = [
        s for s in tailored_skills
        if isinstance(s, str)
        and s.strip()
        and not any(contains_phrase(s, v) or contains_phrase(v, s) for v in verified_skills)
        and not contains_phrase(s, facts_blob)
    ]
    if unverified_skills:
        hard_failures.append(
            {
                "gate": "E1_verified_skills",
                "reason": f"Unverified skill(s) not grounded in facts.json: {', '.join(unverified_skills)}",
            }
        )

    # Gate 2: Every referenced experience / education / project ID must exist in facts.json.
    for section_key, id_list_key, override_key in (
        ("experience", "experience_ids", "experience"),
        ("education", "education_ids", "education"),
        ("projects", "project_ids", None),
    ):
        known_ids = {str(item.get("id")) for item in (facts.get(section_key) or []) if item.get("id")}
        referenced = set(tailor.get(id_list_key) or [])
        if override_key and isinstance(tailor.get(override_key), dict):
            referenced |= set(tailor[override_key].keys())
        unknown = sorted(referenced - known_ids)
        if unknown:
            hard_failures.append(
                {
                    "gate": f"E2_known_{section_key}_ids",
                    "reason": f"Unknown {section_key} ID(s) not in facts.json: {', '.join(unknown)}",
                }
            )

    # Gate 3: Placeholders in tailor fields or cover letter.
    combined_parts = [
        str(tailor.get("company") or ""),
        str(tailor.get("role") or ""),
        str(tailor.get("headline") or ""),
        str(tailor.get("summary") or ""),
        cover_text,
    ]
    for section_map in (tailor.get("experience") or {}, tailor.get("education") or {}):
        if isinstance(section_map, dict):
            for bullets in section_map.values():
                if isinstance(bullets, list):
                    combined_parts.extend(str(b) for b in bullets)
    for ans in tailor.get("answers") or []:
        if isinstance(ans, dict):
            text = str(ans.get("answer") or "")
            combined_parts.append(text)
            max_chars = ans.get("max_chars")
            if isinstance(max_chars, int) and max_chars > 0 and len(text) > max_chars:
                hard_failures.append(
                    {
                        "gate": "F1_answer_length",
                        "reason": f"Answer for {ans.get('question', 'question')!r} is {len(text)} chars (limit {max_chars}).",
                    }
                )

    combined = "\n".join(combined_parts)
    placeholders = _find_placeholders(combined)
    if placeholders:
        hard_failures.append(
            {
                "gate": "F2_no_placeholders",
                "reason": f"Unresolved placeholder token(s): {', '.join(placeholders)}",
            }
        )

    # Gate 4: AI-slop cliché advisory (warns at 1+, fails at 3+).
    slop = _find_slop(combined)
    if len(slop) >= 3:
        hard_failures.append(
            {
                "gate": "Q1_slop_guard",
                "reason": f"Excessive generic AI clichés ({len(slop)}): {', '.join(slop)}",
            }
        )
    elif slop:
        warnings.append(
            {
                "gate": "Q1_slop_guard",
                "reason": f"Consider rewriting generic phrase(s) in plain concrete language: {', '.join(slop)}",
            }
        )

    # Gate 5: Optional ATS PDF round-trip audit (A1 parse + readability + >=80% tailored skill coverage).
    ats_report = None
    if pdf_path is not None:
        ats_report = run_ats_xray(pdf_path, jd_text=jd_text, facts=facts)
        if ats_report["readability"] == "unreadable":
            hard_failures.append({"gate": "A1_pdf_readable", "reason": "Rendered PDF has no selectable text layer."})
        if ats_report["layout_hazards"]:
            hard_failures.append(
                {"gate": "A2_pdf_layout", "reason": "; ".join(ats_report["layout_hazards"])}
            )
        fa = ats_report.get("facts_audit") or {}
        if fa and not fa.get("pass"):
            missing_fields = ", ".join(m["field"] for m in fa.get("misses", [])[:6])
            hard_failures.append(
                {"gate": "A3_facts_roundtrip", "reason": f"Confirmed facts missing from PDF text: {missing_fields}"}
            )
        if tailored_skills:
            # Verify >=80% of the skills selected in tailor.json actually appear in extracted PDF text.
            from pipeline.ats_xray import extract_pdf

            pdf_text = extract_pdf(pdf_path)["text"]
            found = sum(1 for s in tailored_skills if contains_phrase(str(s), pdf_text))
            ratio = found / len(tailored_skills)
            if ratio < 0.8:
                hard_failures.append(
                    {
                        "gate": "A4_tailor_skills_in_pdf",
                        "reason": f"Only {found}/{len(tailored_skills)} ({ratio*100:.0f}%) tailored skills survived PDF extraction (minimum 80%).",
                    }
                )

    verdict = "APPLY-READY" if not hard_failures else "NEEDS-EDIT"
    return {
        "verdict": verdict,
        "pass": len(hard_failures) == 0,
        "hard_failures": hard_failures,
        "warnings": warnings,
        "ats_report": ats_report,
    }
