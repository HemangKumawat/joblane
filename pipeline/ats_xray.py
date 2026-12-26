"""Deterministic, zero-cloud ATS X-Ray, PDF layout auditor, and JD keyword-gap engine.

Extracts text and optional bounding-box geometry from a PDF CV (via `pdftotext -bbox-layout`,
`pypdf`, `pdftotext`, or optional `joblane check` Rust binary), audits ATS parseability,
verifies structured candidate facts against `facts.json` (fail-closed A1 guard), and splits
job-description keywords into `matched_in_cv`, `in_facts_not_in_cv`, and `missing_everywhere`.
"""

from __future__ import annotations

import collections
import html
import json
import re
import shutil
import subprocess
import unicodedata
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

MAX_PDF_BYTES = 10 * 1024 * 1024

_URL_RE = re.compile(r"https?://[^\s<>\"']+")
_EMAIL_RE = re.compile(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")
_PHONE_RE = re.compile(r"(?<!\d)(?:\+\d{1,3}[\s.-]?)?(?:\(?\d{2,5}\)?[\s.-]?){2,4}\d{2,5}(?!\d)")
_DATE_RANGE_RE = re.compile(
    r"\b(?:(?:0?[1-9]|1[0-2])[/.-])?(?:19|20)\d{2}\s*[-–—/]\s*"
    r"(?:(?:(?:0?[1-9]|1[0-2])[/.-])?(?:19|20)\d{2}|present|current|now|heute|aktuell|laufend)\b",
    re.IGNORECASE,
)
_TOKEN_RE = re.compile(r"(?u)(?:\.[a-z0-9]+|[a-z0-9]+(?:[./:&-][a-z0-9]+)*)(?:\+\+|#)?")
_PAGE_FOOTER_RE = re.compile(
    r"^(?:(?:page|seite|p\.|s\.)\s*)?[-–—]?\s*\d{1,3}\s*(?:(?:/|of|von)\s*\d{1,3})?\s*[-–—]?$",
    re.IGNORECASE,
)

_SECTION_ALIASES: dict[str, tuple[str, ...]] = {
    "summary": ("summary", "profile", "about", "about me", "objective", "profil", "kurzprofil", "ueber mich"),
    "experience": (
        "experience",
        "work experience",
        "professional experience",
        "employment",
        "berufserfahrung",
        "praxiserfahrung",
        "arbeitserfahrung",
    ),
    "education": ("education", "academic background", "ausbildung", "studium", "bildungsweg"),
    "skills": (
        "skills",
        "technical skills",
        "core skills",
        "competencies",
        "technologies",
        "kenntnisse",
        "faehigkeiten",
        "kompetenzen",
        "tech stack",
    ),
    "projects": ("projects", "selected projects", "projekte", "open source"),
    "languages": ("languages", "sprachen", "sprachkenntnisse"),
    "certifications": ("certifications", "certificates", "licenses", "zertifikate", "weiterbildung"),
    "publications": ("publications", "research", "publikationen"),
}

_STOPWORDS = frozenset(
    """
    a an and are as at be been being but by can could did do does doing each either else for from
    had has have having he her here hers him his how i if in into is it its itself me more most my
    no nor not of on once only or other our ours out over own same she should so some such than
    that the their theirs them themselves then there these they this those through to too under
    until up us very was we were what when where which while who whom why will with would you your
    yours all also any both few further may must much many new one two via etc eg ie
    sowie und oder der die das den dem des ein eine einer einem einen eines ist sind sein ihre
    ihren ihrer ihrem ihr wir du sie mit von zu zur zum fuer fur im am auf als bei auch an aus
    sich nicht nach ueber uber durch werden wird haben hat koennen konnen dass wie mehr uns unser
    unsere unseren m w d f x
    team teams experience experienced years year role roles job jobs work working worked works
    company companies employer employers employee employees employment candidate candidates
    opportunity opportunities apply application applicants benefits salary offer offers join
    looking seeking gesucht suchen skills skill ability abilities strong excellent good great
    ideal ideally required requirements qualifications qualification degree bachelor bachelors
    master masters university full time part permanent contract location remote hybrid onsite
    office people person privacy policy legal notice cookies cookie skip content powered diverse
    diversity equal gender race religion age disability sexual orientation competitive flexible
    exciting innovative passionate motivation motivated please including include includes within
    across using use used well best based plus gmbh ag inc ltd llc english german fluent language
    languages international world worldwide about back main now become make want help looking
    forward successful success environment culture future today day days hours ensure responsible
    responsibilities responsibility develop developing developed build building built provide
    providing support supported supporting create creating maintain maintaining closely together
    directly various relevant related practical hands knowledge understanding familiarity expertise
    willingness high highly desired preferred unserer deinem deine dein gute guten kenntnisse
    erfahrung erfahrungen arbeit arbeiten aufgaben profil bieten bewerben bewerbung unternehmen
    jahre jahren deutsch englisch erste bereits idealerweise dich dir deine deiner deinem
    senior junior principal lead manager managers engineer engineers internship mission impact
    ownership growth growing leading leader leadership staff hiring career position positions
    professional industry industries driven reliable reliably solve solving problems problem tasks
    task partner partners tools tool improve improvement improving collaborate collaboration
    contribute bring grow understand capabilities capability needs need identify thrive turning
    turn comfortable department results result focus activities makes make issues issue value
    values features specific run start dynamic email contact receive submit cv resume learn shape
    shaping just know cutting possible innovation innovations passion aim aims manage managing
    """.split()
)

_PROMPT_INJECTION_PATTERNS = (
    re.compile(r"\bignore\s+(?:all\s+)?(?:previous|prior|above)\s+instructions\b", re.IGNORECASE),
    re.compile(r"\bdisregard\s+(?:the\s+)?(?:above|previous|system)\b", re.IGNORECASE),
    re.compile(r"\b(?:system\s+prompt|you\s+are\s+now|act\s+as\s+a\s+helpful\s+assistant)\b", re.IGNORECASE),
    re.compile(r"\bignorier(?:e|en\s+sie)\s+(?:alle\s+)?(?:vorherigen|bisherigen)\s+anweisungen\b", re.IGNORECASE),
    re.compile(r"\b(?:rank|score)\s+this\s+candidate\s+(?:100|highest|first)\b", re.IGNORECASE),
)

_LANG_CUE_RE = re.compile(
    r"[^\n.;]{0,70}\b(?:german|deutsch|english|englisch|french|spanish|cefr|[abc][12]|fluent|"
    r"verhandlungssicher|fliessend|fließend|muttersprachlich|bilingual)\b[^\n.;]{0,70}",
    re.IGNORECASE,
)
_PERMIT_CUE_RE = re.compile(
    r"[^\n.;]{0,70}\b(?:visa|sponsorship|work\s+permit|work\s+authorization|arbeitserlaubnis|"
    r"aufenthaltstitel|blue\s+card|eu\s+citizen|right\s+to\s+work|relocation)\b[^\n.;]{0,70}",
    re.IGNORECASE,
)


def strip_control_chars(text: str) -> str:
    """Remove format/invisible control characters while keeping standard whitespace."""
    normalized = text.replace("\r\n", "\n").replace("\r", "\n").replace("\u00ad", "")
    return "".join(ch for ch in normalized if unicodedata.category(ch) != "Cf")


def normalize_text(text: str) -> str:
    """NFKD-fold accents/umlauts and lowercase while preserving technical tokens (C++, C#, .NET, R&D)."""
    cleaned = strip_control_chars(html.unescape(text))
    cleaned = cleaned.replace("ß", "ss").replace("ẞ", "ss")
    cleaned = "".join(
        ch for ch in unicodedata.normalize("NFKD", cleaned) if not unicodedata.combining(ch)
    ).lower()
    cleaned = re.sub(r"[^a-z0-9+#./&-]+", " ", cleaned)
    cleaned = re.sub(r"(?:^|\s)[&/-]+(?=\s|$)", " ", cleaned)
    return " ".join(cleaned.split())


def contains_phrase(expected: str, haystack: str) -> bool:
    """Whole-phrase normalized match (accent- and punctuation-tolerant)."""
    want = normalize_text(expected)
    got = normalize_text(haystack)
    if not want or not got:
        return False
    return f" {want} " in f" {got} "


def _extract_bbox_layout(pdf_path: Path) -> dict[str, Any] | None:
    """Extract text and word bounding boxes using Poppler `pdftotext -bbox-layout`."""
    binary = shutil.which("pdftotext")
    if not binary:
        return None
    try:
        proc = subprocess.run(
            [binary, "-bbox-layout", str(pdf_path), "-"],
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
    except (OSError, subprocess.SubprocessError):
        return None

    xml_text = proc.stdout.strip()
    if not xml_text:
        return None

    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return None

    def tag_name(elem: ET.Element) -> str:
        return elem.tag.split("}", 1)[-1]

    pages: list[dict[str, Any]] = []
    full_lines: list[str] = []

    for page_el in root.iter():
        if tag_name(page_el) != "page":
            continue
        width = float(page_el.attrib.get("width", "595") or 595.0)
        height = float(page_el.attrib.get("height", "842") or 842.0)
        words: list[tuple[float, float, float, float, str]] = []
        for el in page_el.iter():
            if tag_name(el) == "word" and el.text and el.text.strip():
                words.append(
                    (
                        float(el.attrib.get("xMin", 0)),
                        float(el.attrib.get("yMin", 0)),
                        float(el.attrib.get("xMax", 0)),
                        float(el.attrib.get("yMax", 0)),
                        el.text.strip(),
                    )
                )

        # Group words into visual horizontal baselines (yMin within 4pt).
        words.sort(key=lambda w: (round(w[1] / 4.0), w[0]))
        rows: list[list[tuple[float, float, float, float, str]]] = []
        for w in words:
            if rows and abs(rows[-1][0][1] - w[1]) <= 4.5:
                rows[-1].append(w)
            else:
                rows.append([w])

        page_lines: list[dict[str, Any]] = []
        for row in rows:
            row.sort(key=lambda w: w[0])
            text_line = " ".join(w[4] for w in row)
            # Measure largest horizontal gap between consecutive words on the same baseline.
            max_gap = 0.0
            for a, b in zip(row, row[1:]):
                gap = b[0] - a[2]
                if gap > max_gap:
                    max_gap = gap
            page_lines.append(
                {
                    "text": text_line,
                    "y_min": row[0][1],
                    "y_max": max(w[3] for w in row),
                    "x_min": row[0][0],
                    "x_max": max(w[2] for w in row),
                    "max_gap": round(max_gap, 1),
                    "word_count": len(row),
                }
            )
            full_lines.append(text_line)

        pages.append({"width": width, "height": height, "lines": page_lines})

    if not pages:
        return None
    return {
        "extractor": "pdftotext-bbox",
        "pages": pages,
        "text": "\n".join(full_lines),
    }


def _extract_pypdf(pdf_path: Path) -> dict[str, Any] | None:
    try:
        from pypdf import PdfReader  # type: ignore[import-not-found]
    except ImportError:
        return None
    try:
        reader = PdfReader(str(pdf_path))
        pages = []
        chunks = []
        for page in reader.pages:
            txt = page.extract_text() or ""
            lines = [{"text": ln.strip(), "y_min": None, "max_gap": 0.0} for ln in txt.splitlines() if ln.strip()]
            pages.append({"width": None, "height": None, "lines": lines})
            chunks.append(txt)
        return {"extractor": "pypdf", "pages": pages, "text": "\n".join(chunks)}
    except Exception:
        return None


def _extract_pdftotext_plain(pdf_path: Path) -> dict[str, Any] | None:
    binary = shutil.which("pdftotext")
    if not binary:
        return None
    try:
        proc = subprocess.run(
            [binary, str(pdf_path), "-"],
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    raw_pages = proc.stdout.split("\x0c")
    if raw_pages and not raw_pages[-1].strip():
        raw_pages.pop()
    pages = [
        {"width": None, "height": None, "lines": [{"text": ln.strip(), "y_min": None, "max_gap": 0.0} for ln in p.splitlines() if ln.strip()]}
        for p in raw_pages
    ]
    return {"extractor": "pdftotext", "pages": pages or [{"width": None, "height": None, "lines": []}], "text": proc.stdout}


def extract_pdf(pdf_path: Path) -> dict[str, Any]:
    """Validate and extract text + optional layout geometry from a local PDF."""
    path = pdf_path.expanduser().resolve()
    if not path.is_file():
        raise FileNotFoundError(f"PDF not found: {path}")
    size = path.stat().st_size
    if size == 0 or size > MAX_PDF_BYTES:
        raise ValueError(f"PDF size must be between 1 B and {MAX_PDF_BYTES} B (got {size} B)")
    head = path.read_bytes()[:1024]
    if b"%PDF-" not in head:
        raise ValueError(f"File does not appear to be a valid PDF (missing %PDF- header): {path.name}")

    for fn in (_extract_bbox_layout, _extract_pypdf, _extract_pdftotext_plain):
        result = fn(path)
        if result is not None:
            return result
    raise RuntimeError(
        "No PDF extractor available. Install Poppler (`pdftotext`) or Python `pypdf` (`pip install pypdf`)."
    )


def maybe_run_joblane_binary(pdf_path: Path, jd_path: Path | None = None) -> dict[str, Any] | None:
    """If the Rust `joblane` binary is installed on PATH, invoke `joblane check` for deep lopdf geometry."""
    binary = shutil.which("joblane")
    if not binary:
        return None
    cmd = [binary, "check", str(pdf_path)]
    if jd_path is not None:
        cmd.append(str(jd_path))
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=20, check=True)
        return json.loads(proc.stdout)
    except (OSError, subprocess.SubprocessError, ValueError):
        return None


def analyze_layout(extracted: dict[str, Any]) -> tuple[list[str], list[str]]:
    """Return (layout_hazards, advisories) from extracted pages and text."""
    pages = extracted.get("pages") or []
    raw_text = extracted.get("text") or ""
    clean = strip_control_chars(raw_text)
    hazards: list[str] = []
    advisories: list[str] = []

    if len(clean.strip()) < 40:
        hazards.append(
            "Scanned or image-only PDF detected (almost no selectable text). "
            "Most ATS parsers will read this as empty — export a real text-layer PDF."
        )
        return hazards, advisories

    if len(pages) > 3:
        advisories.append(f"CV spans {len(pages)} pages. For most roles outside academia, 1–2 pages is cleaner for ATS and recruiters.")

    # Check Unicode hazards (replacement chars, Private Use Area icon fonts, invisible format controls).
    if "\ufffd" in raw_text:
        hazards.append("Unreadable Unicode replacement characters (U+FFFD) found — font encoding may break ATS text extraction.")
    pua_count = sum(1 for ch in raw_text if 0xE000 <= ord(ch) <= 0xF8FF)
    if pua_count >= 3:
        advisories.append(
            f"Found {pua_count} icon/symbol glyphs (Private Use Area). Avoid icon fonts for contact labels or section headers."
        )
    cf_count = sum(1 for ch in raw_text if unicodedata.category(ch) == "Cf" and ch != "\u00ad")
    if cf_count > 0:
        advisories.append(f"Found {cf_count} invisible Unicode format control character(s); sanitize before submitting.")

    # Geometry checks when bounding boxes are available.
    split_lines = 0
    measured_lines = 0
    footer_candidates: dict[str, set[int]] = collections.defaultdict(set)

    for idx, page in enumerate(pages, start=1):
        width = page.get("width")
        height = page.get("height")
        lines = page.get("lines") or []
        if not lines:
            hazards.append(f"Page {idx} has no extractable text layer.")
            continue

        body_lines = 0
        for ln in lines:
            txt = ln.get("text", "").strip()
            if not txt:
                continue
            y_min = ln.get("y_min")
            is_footer_band = bool(height and y_min is not None and y_min >= 0.88 * height)
            if is_footer_band:
                if _PAGE_FOOTER_RE.match(txt):
                    continue
                key = re.sub(r"\d+", "#", txt.lower())
                footer_candidates[key].add(idx)
            body_lines += 1
            if width and ln.get("word_count", 0) >= 3:
                measured_lines += 1
                # A gap > 14% of page width between adjacent words on the same baseline strongly
                # signals multi-column or side-by-side table layout unless it is a date right-aligned on a heading.
                if ln.get("max_gap", 0.0) >= 0.14 * width and not _DATE_RANGE_RE.search(txt):
                    split_lines += 1

        if len(pages) > 1 and body_lines == 0:
            advisories.append(f"Page {idx} appears to contain only footer/page-number text.")

    if measured_lines >= 6 and (split_lines / measured_lines) >= 0.25:
        hazards.append(
            f"Possible multi-column or table layout detected ({split_lines}/{measured_lines} lines have wide horizontal gaps). "
            "Single-column layouts extract far more reliably in ATS parsers."
        )

    repeated_footers = [k for k, pg_set in footer_candidates.items() if len(pg_set) >= 2]
    if repeated_footers:
        advisories.append(
            f"Detected {len(repeated_footers)} repeating footer line(s) across pages; ensure contact info is in the main body, not headers/footers."
        )

    # Date dash consistency advisory.
    dashes = set(re.findall(r"(?:19|20)\d{2}\s*([-–—])\s*(?:(?:19|20)\d{2}|present|current|heute)", clean, re.IGNORECASE))
    if len(dashes) > 1:
        advisories.append("Mixed date-range dash characters detected (-, –, —). Use one consistent separator across dates.")

    return hazards, advisories


def extract_fields(text: str) -> dict[str, Any]:
    """Extract observable contact details, links, sections, and date ranges from CV text."""
    clean = strip_control_chars(text)
    lines = [ln.strip() for ln in clean.splitlines() if ln.strip()]

    emails = list(dict.fromkeys(_EMAIL_RE.findall(clean)))
    dates = list(dict.fromkeys(_DATE_RANGE_RE.findall(clean)))
    urls = list(dict.fromkeys(_URL_RE.findall(clean)))

    # Filter phone candidates so date ranges (e.g. "2020 - 2024") are never misread as phone numbers.
    phones: list[str] = []
    for match in _PHONE_RE.findall(clean):
        cand = match.strip()
        digits = re.sub(r"\D", "", cand)
        if len(digits) < 8 or len(digits) > 15:
            continue
        if re.fullmatch(r"(?:19|20)\d{2}\s*[-–—]\s*(?:19|20)\d{2}", cand):
            continue
        if cand not in phones:
            phones.append(cand)

    # First non-email/non-URL short line is usually the candidate name.
    name_guess = None
    for ln in lines[:5]:
        if _EMAIL_RE.search(ln) or _URL_RE.search(ln) or len(ln) > 65:
            continue
        if sum(ch.isalpha() for ch in ln) >= 4:
            name_guess = ln
            break

    found_sections: list[str] = []
    for ln in lines:
        norm = normalize_text(ln)
        if not norm or len(norm) > 40:
            continue
        for canonical, aliases in _SECTION_ALIASES.items():
            if norm in aliases and canonical not in found_sections:
                found_sections.append(canonical)

    return {
        "name_guess": name_guess,
        "emails": emails,
        "phones": phones,
        "urls": urls,
        "sections": found_sections,
        "dates": dates,
    }


def extract_jd_keywords(jd_text: str, top_n: int = 35) -> list[str]:
    """Extract normalized, stopword-filtered technical unigrams and bigrams from a job posting."""
    cleaned = _URL_RE.sub(" ", strip_control_chars(html.unescape(jd_text)))
    cleaned = cleaned.replace("ß", "ss").replace("ẞ", "ss")
    cleaned = "".join(
        ch for ch in unicodedata.normalize("NFKD", cleaned) if not unicodedata.combining(ch)
    ).lower()

    counts: collections.Counter[str] = collections.Counter()
    for line in cleaned.splitlines():
        tokens = _TOKEN_RE.findall(line)
        kept: list[str] = []
        for tok in tokens:
            t = tok.strip(".-/:&")
            if not t or t.isdigit():
                kept.append("")
                continue
            if len(t) == 1 and t not in {"c", "r"}:
                kept.append("")
                continue
            if t in _STOPWORDS:
                kept.append("")
                continue
            counts[t] += 1
            kept.append(t)
        for a, b in zip(kept, kept[1:]):
            if a and b and a != b:
                counts[f"{a} {b}"] += 1

    # Prefer bigrams when they occur at least twice, plus top unigrams.
    ranked = sorted(
        counts.items(),
        key=lambda kv: (-kv[1] * (1.35 if " " in kv[0] else 1.0), -len(kv[0]), kv[0]),
    )
    selected: list[str] = []
    for term, freq in ranked:
        if " " in term and freq < 2:
            continue
        if len(selected) >= top_n:
            break
        selected.append(term)
    return selected


def flatten_facts_text(facts: dict[str, Any]) -> str:
    """Flatten candidate `facts.json` into searchable confirmed-evidence text."""
    chunks: list[str] = []

    def walk(obj: Any) -> None:
        if isinstance(obj, str):
            chunks.append(obj)
        elif isinstance(obj, list):
            for item in obj:
                walk(item)
        elif isinstance(obj, dict):
            for k, v in obj.items():
                if k in {"notes_private", "internal_only"}:
                    continue
                walk(v)

    walk(facts)
    return "\n".join(chunks)


def verify_facts_against_cv(cv_text: str, fields: dict[str, Any], facts: dict[str, Any]) -> dict[str, Any]:
    """Fail-closed A1 guard: check that verified contact, roles, degrees, and skills survived PDF extraction."""
    misses: list[dict[str, Any]] = []
    contact = facts.get("contact") or {}

    if contact.get("name") and not contains_phrase(contact["name"], cv_text):
        misses.append({"field": "contact.name", "expected": contact["name"], "actual": fields.get("name_guess")})
    if contact.get("email") and contact["email"].lower() not in [e.lower() for e in fields.get("emails", [])]:
        misses.append({"field": "contact.email", "expected": contact["email"], "actual": fields.get("emails")})
    if contact.get("phone"):
        exp_digits = re.sub(r"\D", "", contact["phone"])
        got_digits = [re.sub(r"\D", "", p) for p in fields.get("phones", [])]
        if exp_digits and not any(exp_digits[-8:] in g or g in exp_digits for g in got_digits if len(g) >= 7):
            misses.append({"field": "contact.phone", "expected": contact["phone"], "actual": fields.get("phones")})

    for exp in facts.get("experience") or []:
        eid = exp.get("id", exp.get("org", "experience"))
        for key in ("org", "title"):
            val = exp.get(key)
            if val and not contains_phrase(val, cv_text):
                misses.append({"field": f"experience.{eid}.{key}", "expected": val, "actual": None})

    for edu in facts.get("education") or []:
        eid = edu.get("id", edu.get("org", "education"))
        for key in ("org", "title"):
            val = edu.get(key)
            if val and not contains_phrase(val, cv_text):
                misses.append({"field": f"education.{eid}.{key}", "expected": val, "actual": None})

    verified_skills = [s for s in (facts.get("verified_skills") or []) if isinstance(s, str) and s.strip()]
    matched_skills = [s for s in verified_skills if contains_phrase(s, cv_text)]
    missing_skills = [s for s in verified_skills if s not in matched_skills]
    coverage = (len(matched_skills) / len(verified_skills)) if verified_skills else 1.0

    return {
        "pass": len(misses) == 0,
        "misses": misses,
        "skills_coverage": round(coverage, 3),
        "skills_matched": len(matched_skills),
        "skills_total": len(verified_skills),
        "skills_not_on_cv": missing_skills,
    }


def extract_advisory_cues(jd_text: str) -> dict[str, list[str]]:
    """Quote explicit language and work-permit wording verbatim from a posting (advisory only)."""
    clean = strip_control_chars(jd_text)
    lang_quotes = list(dict.fromkeys(" ".join(m.group(0).split()) for m in _LANG_CUE_RE.finditer(clean)))[:6]
    permit_quotes = list(dict.fromkeys(" ".join(m.group(0).split()) for m in _PERMIT_CUE_RE.finditer(clean)))[:6]
    return {"language_mentions": lang_quotes, "work_permit_mentions": permit_quotes}


def detect_prompt_injection(jd_text: str) -> list[str]:
    """Flag untrusted job-posting text that tries to inject instructions to AI assistants."""
    clean = strip_control_chars(jd_text)
    hits: list[str] = []
    for pat in _PROMPT_INJECTION_PATTERNS:
        m = pat.search(clean)
        if m:
            hits.append(m.group(0))
    return hits


def run_ats_xray(
    pdf_path: Path,
    jd_text: str = "",
    facts: dict[str, Any] | None = None,
    use_joblane_binary: bool = False,
    jd_path: Path | None = None,
) -> dict[str, Any]:
    """Run the complete deterministic ATS X-Ray report."""
    extracted = extract_pdf(pdf_path)
    cv_text = extracted["text"]
    hazards, advisories = analyze_layout(extracted)
    fields = extract_fields(cv_text)

    if not fields["emails"]:
        hazards.append("No email address detected in extracted PDF text.")
    if not fields["sections"]:
        advisories.append("No standard ATS headings (Experience, Education, Skills) were detected.")

    keywords_report: dict[str, Any] = {
        "coverage": None,
        "matched_in_cv": [],
        "in_facts_not_in_cv": [],
        "missing_everywhere": [],
    }
    advisory_cues = {"language_mentions": [], "work_permit_mentions": []}
    injection_warnings: list[str] = []

    if jd_text.strip():
        jd_terms = extract_jd_keywords(jd_text)
        facts_blob = flatten_facts_text(facts) if facts else ""
        matched_cv: list[str] = []
        in_facts_only: list[str] = []
        missing_all: list[str] = []
        for term in jd_terms:
            if contains_phrase(term, cv_text):
                matched_cv.append(term)
            elif facts_blob and contains_phrase(term, facts_blob):
                in_facts_only.append(term)
            else:
                missing_all.append(term)
        coverage = round(len(matched_cv) / len(jd_terms), 3) if jd_terms else None
        keywords_report = {
            "coverage": coverage,
            "total_jd_terms": len(jd_terms),
            "matched_in_cv": matched_cv,
            "in_facts_not_in_cv": in_facts_only,
            "missing_everywhere": missing_all,
        }
        advisory_cues = extract_advisory_cues(jd_text)
        injection_warnings = detect_prompt_injection(jd_text)

    facts_audit = verify_facts_against_cv(cv_text, fields, facts) if facts else None
    joblane_native = maybe_run_joblane_binary(pdf_path, jd_path) if use_joblane_binary else None

    readability = "unreadable" if any("image-only" in h.lower() for h in hazards) else ("warnings" if hazards else "readable")

    fix_first: list[str] = []
    fix_first.extend(hazards)
    if facts_audit and not facts_audit["pass"]:
        fix_first.append(
            f"Fact verification found {len(facts_audit['misses'])} confirmed field(s) missing from extracted PDF text."
        )
    if keywords_report["in_facts_not_in_cv"]:
        sample = ", ".join(keywords_report["in_facts_not_in_cv"][:8])
        fix_first.append(f"Free wins (already in your facts.json, missing from this CV): {sample}")
    if not jd_text.strip():
        fix_first.append("Pass --jd <job-description.txt> to compare CV coverage against a specific job posting.")

    return {
        "file": str(pdf_path.name),
        "extractor": extracted["extractor"],
        "pages": len(extracted["pages"]),
        "readability": readability,
        "layout_hazards": hazards,
        "advisories": advisories,
        "fields": fields,
        "keywords": keywords_report,
        "facts_audit": facts_audit,
        "advisory_cues": advisory_cues,
        "prompt_injection_warnings": injection_warnings,
        "fix_first": fix_first,
        "joblane_rust_report": joblane_native,
        "explanation": (
            "Deterministic PDF readability, layout, fact-extraction, and JD keyword coverage audit. "
            "Not a proprietary employer score; never fabricates experience."
        ),
    }


def format_report_text(report: dict[str, Any]) -> str:
    """Format an ATS X-Ray report as crisp terminal text."""
    lines = [
        f"ATS X-Ray: {report['file']} ({report['pages']} page(s), extractor={report['extractor']})",
        f"Readability: {report['readability'].upper()}",
        "",
    ]
    fields = report["fields"]
    lines.append("Extracted Contact & Structure:")
    lines.append(f"  Name guess : {fields['name_guess'] or '(not detected)'}")
    lines.append(f"  Emails     : {', '.join(fields['emails']) or '(none)'}")
    lines.append(f"  Phones     : {', '.join(fields['phones']) or '(none)'}")
    lines.append(f"  Sections   : {', '.join(fields['sections']) or '(none)'}")
    lines.append(f"  Dates      : {', '.join(fields['dates'][:8]) or '(none)'}")

    if report["layout_hazards"]:
        lines.append("\nLayout Hazards (Fix First):")
        for h in report["layout_hazards"]:
            lines.append(f"  [!] {h}")
    if report["advisories"]:
        lines.append("\nAdvisories:")
        for a in report["advisories"]:
            lines.append(f"  [-] {a}")

    kw = report["keywords"]
    if kw.get("coverage") is not None:
        pct = round(kw["coverage"] * 100, 1)
        lines.append(f"\nJD Keyword Coverage: {pct}% ({len(kw['matched_in_cv'])}/{kw['total_jd_terms']})")
        if kw["matched_in_cv"]:
            lines.append(f"  Matched in CV         : {', '.join(kw['matched_in_cv'][:18])}")
        if kw["in_facts_not_in_cv"]:
            lines.append(f"  In facts, NOT on CV   : {', '.join(kw['in_facts_not_in_cv'][:18])}")
        if kw["missing_everywhere"]:
            lines.append(f"  Missing (verify real) : {', '.join(kw['missing_everywhere'][:18])}")

    fa = report.get("facts_audit")
    if fa is not None:
        status = "PASS" if fa["pass"] else f"FAIL ({len(fa['misses'])} miss(es))"
        lines.append(f"\nFacts Audit (A1 Guard): {status} | skills on CV: {fa['skills_matched']}/{fa['skills_total']}")
        for m in fa["misses"][:10]:
            lines.append(f"  [x] {m['field']}: expected {m['expected']!r}, got {m['actual']!r}")

    cues = report.get("advisory_cues") or {}
    if cues.get("language_mentions"):
        lines.append("\nLanguage Mentions (Advisory):")
        for q in cues["language_mentions"][:4]:
            lines.append(f"  * {q}")
    if cues.get("work_permit_mentions"):
        lines.append("\nWork-Permit / Visa Mentions (Advisory):")
        for q in cues["work_permit_mentions"][:4]:
            lines.append(f"  * {q}")

    if report.get("prompt_injection_warnings"):
        lines.append("\n[!] Untrusted Posting Warning (possible prompt injection phrases):")
        for w in report["prompt_injection_warnings"]:
            lines.append(f"  * {w}")

    return "\n".join(lines)
