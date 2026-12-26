"""ATS-safe single-column CV HTML & PDF renderer from `facts.json` + `tailor.json`.

Uses static sans/serif font stacks (no multi-column tables, no icon fonts, no variable-font
Type 3 subset traps) and renders clean selectable-text PDFs via headless Chrome/Chromium or
WeasyPrint. Zero personal branding baked in — adapts to any candidate's `local/facts.json`.
"""

from __future__ import annotations

import html
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import Any

_BASE_CSS = """
@page {{ size: {page_size}; margin: 13.5mm 15.5mm; }}
* {{ box-sizing: border-box; }}
body {{
  font-family: 'Noto Sans', 'Liberation Sans', Arial, Helvetica, sans-serif;
  font-size: 9.5pt;
  line-height: 1.38;
  color: #16181d;
  font-variant-numeric: tabular-nums;
  margin: 0;
}}
a {{ color: inherit; text-decoration: none; }}
.masthead {{
  border-bottom: 1.25pt solid #16181d;
  padding-bottom: 6pt;
  margin-bottom: 8pt;
}}
h1 {{
  font-family: 'Noto Serif', 'Liberation Serif', Georgia, serif;
  font-size: 19.5pt;
  font-weight: 700;
  letter-spacing: -0.02em;
  line-height: 1.1;
  margin: 0 0 3pt 0;
}}
.contact {{
  display: flex;
  flex-wrap: wrap;
  gap: 0 12pt;
  font-size: 8.5pt;
  color: #374151;
  line-height: 1.4;
}}
.headline {{
  font-size: 9.5pt;
  font-weight: 700;
  color: #1d4ed8;
  margin: 4pt 0 0 0;
}}
h2 {{
  font-family: 'Noto Sans', 'Liberation Sans', Arial, Helvetica, sans-serif;
  font-size: 10pt;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.05em;
  color: #1d4ed8;
  border-bottom: 0.75pt solid #d1d5db;
  margin: 9.5pt 0 4.5pt 0;
  padding-bottom: 2pt;
  break-after: avoid;
  page-break-after: avoid;
}}
p {{ margin: 0 0 4pt 0; }}
.entry {{ margin: 0 0 8.5pt 0; break-inside: avoid; page-break-inside: avoid; }}
.entry-head {{ display: flex; justify-content: space-between; align-items: baseline; gap: 10pt; }}
.entry-title {{ font-weight: 700; font-size: 9.4pt; }}
.entry-meta {{ font-size: 8.5pt; color: #4b5563; white-space: nowrap; }}
.entry-org {{ font-size: 8.9pt; color: #374151; margin-bottom: 2pt; }}
ul {{ margin: 2pt 0 0 14pt; padding: 0; }}
li {{ margin: 0 0 2pt 0; }}
.skills-line {{ font-size: 9.1pt; line-height: 1.42; }}
"""


def _esc(value: Any) -> str:
    return html.escape(str(value or "").strip())


def _date_range(entry: dict[str, Any]) -> str:
    start = str(entry.get("start") or "").strip()
    end = str(entry.get("end") or "").strip()
    if start and end and start != end:
        return f"{start} - {end}"
    return start or end


def _ordered_entries(
    entries: list[dict[str, Any]],
    selected_ids: list[str] | None = None,
    order_ids: list[str] | None = None,
) -> list[dict[str, Any]]:
    by_id = {str(e.get("id", idx)): e for idx, e in enumerate(entries)}
    pool = entries
    if selected_ids is not None:
        pool = [by_id[eid] for eid in selected_ids if eid in by_id]
    if order_ids:
        seen: set[str] = set()
        reordered: list[dict[str, Any]] = []
        for eid in order_ids:
            if eid in by_id and by_id[eid] in pool and eid not in seen:
                reordered.append(by_id[eid])
                seen.add(eid)
        for item in pool:
            iid = str(item.get("id", ""))
            if iid not in seen:
                reordered.append(item)
        return reordered
    return pool


def render_cv_html(facts: dict[str, Any], tailor: dict[str, Any]) -> str:
    """Build deterministic single-column ATS-safe HTML from `facts.json` + `tailor.json`."""
    contact = facts.get("contact") or {}
    name = _esc(contact.get("name") or "Candidate Name")
    page_size = "Letter" if str(tailor.get("page_size", "A4")).lower() == "letter" else "A4"

    contact_parts: list[str] = []
    for key in ("location", "email", "phone"):
        if contact.get(key):
            contact_parts.append(f"<span>{_esc(contact[key])}</span>")
    for link_key in ("linkedin", "github", "website", "orcid"):
        val = contact.get(link_key)
        if val:
            label = str(val).replace("https://", "").replace("http://", "").rstrip("/")
            contact_parts.append(f'<a href="{_esc(val)}">{_esc(label)}</a>')

    headline = _esc(tailor.get("headline") or facts.get("headline") or "")
    summary = _esc(tailor.get("summary") or facts.get("summary") or "")

    exp_overrides = tailor.get("experience") or {}
    edu_overrides = tailor.get("education") or {}

    def render_entries_section(heading: str, rows: list[dict[str, Any]], overrides: dict[str, list[str]]) -> str:
        if not rows:
            return ""
        blocks = [f"<section><h2>{_esc(heading)}</h2>"]
        for row in rows:
            rid = str(row.get("id") or "")
            title = _esc(row.get("title") or "")
            org = _esc(row.get("org") or "")
            loc = _esc(row.get("location") or "")
            dates = _esc(_date_range(row))
            bullets = overrides.get(rid) if isinstance(overrides.get(rid), list) else (row.get("bullets") or [])
            org_line = f"{org} — {loc}" if org and loc else (org or loc)
            blocks.append('<div class="entry">')
            blocks.append(
                f'<div class="entry-head"><span class="entry-title">{title}</span>'
                f'<span class="entry-meta">{dates}</span></div>'
            )
            if org_line:
                blocks.append(f'<div class="entry-org">{org_line}</div>')
            if bullets:
                blocks.append("<ul>" + "".join(f"<li>{_esc(b)}</li>" for b in bullets if str(b).strip()) + "</ul>")
            blocks.append("</div>")
        blocks.append("</section>")
        return "\n".join(blocks)

    exp_rows = _ordered_entries(
        facts.get("experience") or [],
        selected_ids=tailor.get("experience_ids"),
        order_ids=tailor.get("experience_order"),
    )
    edu_rows = _ordered_entries(
        facts.get("education") or [],
        selected_ids=tailor.get("education_ids"),
        order_ids=tailor.get("education_order"),
    )
    proj_rows = _ordered_entries(
        facts.get("projects") or [],
        selected_ids=tailor.get("project_ids"),
    )

    skills = tailor.get("skills") or facts.get("verified_skills") or []
    skills_html = (
        f'<section><h2>Skills</h2><p class="skills-line">{_esc(" · ".join(str(s) for s in skills if str(s).strip()))}</p></section>'
        if skills
        else ""
    )

    languages = facts.get("languages") or []
    lang_items = [
        f"{ln.get('name', '')} ({ln.get('level', '')})".strip() if isinstance(ln, dict) else str(ln)
        for ln in languages
    ]
    lang_html = (
        f'<section><h2>Languages</h2><p class="skills-line">{_esc(" · ".join(x for x in lang_items if x))}</p></section>'
        if lang_items and tailor.get("include_languages", True)
        else ""
    )

    exp_html = render_entries_section("Experience", exp_rows, exp_overrides)
    edu_html = render_entries_section("Education", edu_rows, edu_overrides)
    proj_html = render_entries_section(str(tailor.get("projects_heading") or "Projects"), proj_rows, {})

    summary_html = f"<section><h2>Summary</h2><p>{summary}</p></section>" if summary else ""

    ordered_sections = [summary_html]
    if tailor.get("projects_first"):
        ordered_sections.append(proj_html)
    if tailor.get("education_first"):
        ordered_sections.extend([edu_html, exp_html])
    else:
        ordered_sections.extend([exp_html, edu_html])
    if not tailor.get("projects_first"):
        ordered_sections.append(proj_html)
    ordered_sections.extend([skills_html, lang_html])

    doc_title = _esc(f"{contact.get('name', 'CV')} — {tailor.get('company', '')} {tailor.get('role', '')}".strip(" —"))
    css = _BASE_CSS.format(page_size=page_size)
    return (
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n"
        f"<title>{doc_title}</title>\n<style>{css}</style>\n</head>\n<body>\n"
        f'<header class="masthead"><h1>{name}</h1>'
        f'<div class="contact">{"".join(contact_parts)}</div>'
        + (f'<p class="headline">{headline}</p>' if headline else "")
        + "</header>\n"
        + "\n".join(s for s in ordered_sections if s)
        + "\n</body>\n</html>\n"
    )


def _find_chrome() -> str | None:
    for cand in ("google-chrome", "chromium", "chromium-browser", "/usr/bin/google-chrome", "/usr/bin/chromium"):
        found = shutil.which(cand)
        if found:
            return found
        if Path(cand).is_file():
            return cand
    return None


def render_cv_pdf(
    facts: dict[str, Any],
    tailor: dict[str, Any],
    out_pdf: Path,
    out_html: Path | None = None,
) -> dict[str, Any]:
    """Write ATS-safe HTML and render a selectable-text PDF via headless Chrome or WeasyPrint."""
    html_str = render_cv_html(facts, tailor)
    out_pdf = out_pdf.expanduser().resolve()
    out_pdf.parent.mkdir(parents=True, exist_ok=True)

    html_target = out_html.expanduser().resolve() if out_html else out_pdf.with_suffix(".html")
    html_target.write_text(html_str, encoding="utf-8")

    chrome = _find_chrome()
    if chrome:
        with tempfile.TemporaryDirectory(prefix="joblane-chrome-") as prof:
            cmd = [
                chrome,
                "--headless",
                "--disable-gpu",
                "--no-sandbox",
                "--no-pdf-header-footer",
                f"--user-data-dir={prof}",
                f"--print-to-pdf={out_pdf}",
                html_target.as_uri(),
            ]
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
            if proc.returncode == 0 and out_pdf.is_file() and out_pdf.stat().st_size > 500:
                return {"renderer": "chrome", "html": str(html_target), "pdf": str(out_pdf), "bytes": out_pdf.stat().st_size}

    try:
        import weasyprint  # type: ignore[import-not-found]

        weasyprint.HTML(string=html_str).write_pdf(str(out_pdf))
        return {"renderer": "weasyprint", "html": str(html_target), "pdf": str(out_pdf), "bytes": out_pdf.stat().st_size}
    except ImportError:
        pass

    raise RuntimeError(
        f"Wrote ATS-safe HTML to {html_target}, but neither Chrome/Chromium nor WeasyPrint was found to render PDF. "
        "Open the HTML in a browser and Print -> Save as PDF, or install Chromium / weasyprint."
    )
