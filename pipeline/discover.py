"""Multi-ATS public job harvester with canonical normalization and deterministic deduplication.

Queries keyless public ATS endpoints (Greenhouse, Lever, Ashby, Personio XML, SmartRecruiters,
Recruitee, Teamtailor RSS, Breezy, BambooHR, Softgarden, Onlyfy, Arbeitnow, and the German
Federal Employment Agency Jobsuche v6 API). Uses `httpx` when installed and falls back cleanly
to Python stdlib `urllib` + `ThreadPoolExecutor` so zero-install setups still work.
"""

from __future__ import annotations

import concurrent.futures
import datetime as dt
import html
import json
import re
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

USER_AGENT = "joblane-open-pipeline/0.2 (+https://github.com/HemangKumawat/joblane)"
_TAG_RE = re.compile(r"<[^>]+>")
_WS_RE = re.compile(r"\s+")
_NON_ALNUM_RE = re.compile(r"[^a-z0-9]+")

# Public client identifier documented by the German Federal Employment Agency Jobsuche API (not a secret).
_BA_API_URL = "https://rest.arbeitsagentur.de/jobboerse/jobsuche-service/pc/v6/jobs"
_BA_CLIENT_ID = "jobboerse-jobsuche"


def strip_html(raw: str | None) -> str:
    if not raw:
        return ""
    text = html.unescape(_TAG_RE.sub(" ", raw))
    return _WS_RE.sub(" ", text).strip()


def make_job_key(company: str, title: str, url: str) -> str:
    """Deterministic cross-board deduplication key matching Joblane's canonical format."""

    def slugify(value: str) -> str:
        folded = "".join(
            ch for ch in unicodedata.normalize("NFKD", value.replace("ß", "ss")) if not unicodedata.combining(ch)
        ).lower()
        return _NON_ALNUM_RE.sub("-", folded).strip("-")[:90]

    comp_part = slugify(company) or "unknown"
    title_part = slugify(title)
    if not title_part:
        digits = "".join(re.findall(r"\d+", url))[:24]
        title_part = digits or "role"
    path_tail = urllib.parse.urlsplit(url).path.rstrip("/").rsplit("/", 1)[-1]
    id_part = slugify(path_tail)[:32] if path_tail else ""
    return f"{comp_part}::{title_part}" + (f"::{id_part}" if id_part and id_part != title_part else "")


def canonical_url(url: str) -> str:
    parsed = urllib.parse.urlsplit(url.strip())
    return urllib.parse.urlunsplit((parsed.scheme, parsed.netloc.lower(), parsed.path.rstrip("/"), "", ""))


def _http_get(url: str, headers: dict[str, str] | None = None, timeout: float = 10.0) -> tuple[int, str]:
    req_headers = {"User-Agent": USER_AGENT, **(headers or {})}
    try:
        import httpx  # type: ignore[import-not-found]

        with httpx.Client(timeout=timeout, follow_redirects=True, headers=req_headers) as client:
            resp = client.get(url)
            return resp.status_code, resp.text
    except ImportError:
        pass
    except Exception:
        return 0, ""

    req = urllib.request.Request(url, headers=req_headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return int(resp.status), resp.read().decode("utf-8", errors="ignore")
    except urllib.error.HTTPError as err:
        return int(err.code), ""
    except Exception:
        return 0, ""


def _record(
    *,
    ats: str,
    company: str,
    title: str,
    location: str,
    url: str,
    description: str = "",
    remote: bool = False,
    posted_at: str = "",
    employment_type: str = "",
    department: str = "",
) -> dict[str, Any] | None:
    title = title.strip()
    url = url.strip()
    if not title or not url.startswith(("http://", "https://")):
        return None
    company = company.strip() or "Unknown"
    return {
        "job_key": make_job_key(company, title, url),
        "ats": ats,
        "company": company,
        "title": title,
        "location": location.strip(),
        "remote": bool(remote or "remote" in location.lower()),
        "url": url,
        "canonical_url": canonical_url(url),
        "posted_at": posted_at.strip(),
        "employment_type": employment_type.strip(),
        "department": department.strip(),
        "description": strip_html(description)[:2500],
    }


def parse_greenhouse_payload(slug: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    comp = slug.replace("-", " ").title()
    out: list[dict[str, Any]] = []
    for job in payload.get("jobs") or []:
        loc = (job.get("location") or {}).get("name") or "" if isinstance(job.get("location"), dict) else str(job.get("location") or "")
        depts = [d.get("name", "") for d in (job.get("departments") or []) if isinstance(d, dict)]
        rec = _record(
            ats="greenhouse",
            company=comp,
            title=job.get("title") or "",
            location=loc,
            url=job.get("absolute_url") or job.get("url") or "",
            description=job.get("content") or "",
            posted_at=str(job.get("updated_at") or job.get("first_published") or ""),
            department=", ".join(d for d in depts if d),
        )
        if rec:
            out.append(rec)
    return out


def parse_lever_payload(slug: str, payload: list[dict[str, Any]]) -> list[dict[str, Any]]:
    comp = slug.replace("-", " ").title()
    out: list[dict[str, Any]] = []
    for job in payload if isinstance(payload, list) else []:
        cats = job.get("categories") or {}
        loc = cats.get("location") or ""
        workplace = str(job.get("workplaceType") or "")
        created_ms = job.get("createdAt")
        posted = ""
        if isinstance(created_ms, (int, float)) and created_ms > 0:
            posted = dt.datetime.fromtimestamp(created_ms / 1000.0, tz=dt.timezone.utc).date().isoformat()
        rec = _record(
            ats="lever",
            company=comp,
            title=job.get("text") or "",
            location=loc,
            url=job.get("hostedUrl") or job.get("applyUrl") or "",
            description=job.get("descriptionPlain") or job.get("description") or "",
            remote="remote" in workplace.lower(),
            posted_at=posted,
            employment_type=cats.get("commitment") or "",
            department=cats.get("team") or cats.get("department") or "",
        )
        if rec:
            out.append(rec)
    return out


def parse_ashby_payload(slug: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    comp = slug.replace("-", " ").title()
    out: list[dict[str, Any]] = []
    for job in payload.get("jobs") or []:
        locs = [job.get("location") or ""] + [
            x.get("locationName") or "" for x in (job.get("secondaryLocations") or []) if isinstance(x, dict)
        ]
        rec = _record(
            ats="ashby",
            company=comp,
            title=job.get("title") or "",
            location=", ".join(x for x in locs if x),
            url=job.get("applyUrl") or job.get("jobUrl") or "",
            description=job.get("descriptionPlain") or job.get("descriptionHtml") or "",
            remote=bool(job.get("isRemote")),
            posted_at=str(job.get("publishedAt") or ""),
            employment_type=str(job.get("employmentType") or ""),
            department=str(job.get("department") or job.get("team") or ""),
        )
        if rec:
            out.append(rec)
    return out


def parse_personio_xml(slug: str, xml_text: str) -> list[dict[str, Any]]:
    comp = slug.replace("-", " ").title()
    out: list[dict[str, Any]] = []
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return []
    for pos in root.findall(".//position"):
        pid = (pos.findtext("id") or "").strip()
        title = (pos.findtext("name") or "").strip()
        office = (pos.findtext("office") or "").strip()
        schedule = (pos.findtext("schedule") or "").strip()
        emp = (pos.findtext("employmentType") or "").strip()
        dept = (pos.findtext("department") or "").strip()
        posted = (pos.findtext("createdAt") or "").strip()
        descs = [el.text or "" for el in pos.findall(".//jobDescription/value")]
        url = f"https://{slug}.jobs.personio.de/job/{pid}" if pid else f"https://{slug}.jobs.personio.de/"
        rec = _record(
            ats="personio",
            company=comp,
            title=title,
            location=office,
            url=url,
            description="\n".join(descs),
            posted_at=posted,
            employment_type=f"{emp} {schedule}".strip(),
            department=dept,
        )
        if rec:
            out.append(rec)
    return out


def parse_smartrecruiters_payload(company_slug: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for item in payload.get("content") or []:
        loc_obj = item.get("location") or {}
        loc = ", ".join(x for x in (loc_obj.get("city"), loc_obj.get("region"), loc_obj.get("country")) if x)
        comp = (item.get("company") or {}).get("name") or company_slug
        ref_id = item.get("id") or ""
        url = f"https://jobs.smartrecruiters.com/{company_slug}/{ref_id}" if ref_id else ""
        rec = _record(
            ats="smartrecruiters",
            company=comp,
            title=item.get("name") or "",
            location=loc,
            url=url,
            remote=bool(loc_obj.get("remote")),
            posted_at=str(item.get("releasedDate") or ""),
            employment_type=(item.get("typeOfEmployment") or {}).get("label") or "",
            department=(item.get("department") or {}).get("label") or "",
        )
        if rec:
            out.append(rec)
    return out


def parse_recruitee_payload(host: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for o in payload.get("offers") or []:
        loc = o.get("location") or ", ".join(x for x in (o.get("city"), o.get("country")) if x)
        comp = o.get("company_name") or host.split(".")[0].replace("-", " ").title()
        rec = _record(
            ats="recruitee",
            company=comp,
            title=o.get("title") or "",
            location=loc,
            url=o.get("careers_apply_url") or o.get("careers_url") or "",
            description=(o.get("description") or "") + " " + (o.get("requirements") or ""),
            remote=bool(o.get("remote")),
            posted_at=str(o.get("published_at") or o.get("created_at") or ""),
            employment_type=str(o.get("employment_type_code") or ""),
            department=str(o.get("department") or ""),
        )
        if rec:
            out.append(rec)
    return out


def parse_teamtailor_rss(host: str, xml_text: str) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return []
    comp = (root.findtext("./channel/title") or host.split(".")[0].replace("-", " ").title()).strip()
    for item in root.findall(".//item"):
        locs = [el.text.strip() for el in item.iter() if el.tag.lower().endswith(("city", "location")) and el.text]
        remote = any("remote" in (el.text or "").lower() for el in item.iter() if el.tag.lower().endswith("remotestatus"))
        rec = _record(
            ats="teamtailor",
            company=comp,
            title=item.findtext("title") or "",
            location=", ".join(dict.fromkeys(locs)),
            url=item.findtext("link") or "",
            description=item.findtext("description") or "",
            remote=remote,
            posted_at=item.findtext("pubDate") or "",
        )
        if rec:
            out.append(rec)
    return out


def parse_breezy_payload(host: str, payload: list[dict[str, Any]]) -> list[dict[str, Any]]:
    comp = host.split(".")[0].replace("-", " ").title()
    out: list[dict[str, Any]] = []
    for item in payload if isinstance(payload, list) else []:
        loc_obj = item.get("location") or {}
        loc = loc_obj.get("name") or ", ".join(x for x in (loc_obj.get("city"), loc_obj.get("country")) if x)
        rec = _record(
            ats="breezy",
            company=(item.get("company") or {}).get("name") or comp,
            title=item.get("name") or "",
            location=loc,
            url=item.get("url") or "",
            remote=bool(loc_obj.get("is_remote")),
            posted_at=str(item.get("published_date") or ""),
            employment_type=(item.get("type") or {}).get("name") or "",
            department=str(item.get("department") or ""),
        )
        if rec:
            out.append(rec)
    return out


def parse_bamboohr_payload(host: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    comp = host.split(".")[0].replace("-", " ").title()
    out: list[dict[str, Any]] = []
    for item in payload.get("result") or []:
        loc_obj = item.get("location") or {}
        loc = ", ".join(x for x in (loc_obj.get("city"), loc_obj.get("state"), loc_obj.get("country")) if x)
        jid = item.get("id") or ""
        url = f"https://{host}/careers/{jid}" if jid else f"https://{host}/careers"
        rec = _record(
            ats="bamboohr",
            company=comp,
            title=item.get("jobOpeningName") or "",
            location=loc,
            url=url,
            remote=bool(item.get("isRemote")),
            employment_type=str(item.get("employmentStatusLabel") or ""),
            department=str(item.get("departmentLabel") or ""),
        )
        if rec:
            out.append(rec)
    return out


def parse_arbeitnow_payload(payload: dict[str, Any]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for item in payload.get("data") or []:
        ts = item.get("created_at")
        posted = ""
        if isinstance(ts, (int, float)) and ts > 0:
            posted = dt.datetime.fromtimestamp(ts, tz=dt.timezone.utc).date().isoformat()
        rec = _record(
            ats="arbeitnow",
            company=item.get("company_name") or "",
            title=item.get("title") or "",
            location=item.get("location") or "",
            url=item.get("url") or "",
            description=item.get("description") or "",
            remote=bool(item.get("remote")),
            posted_at=posted,
            employment_type=", ".join(item.get("job_types") or []),
            department=", ".join(item.get("tags") or []),
        )
        if rec:
            out.append(rec)
    return out


def parse_bundesagentur_payload(payload: dict[str, Any]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for item in payload.get("stellenangebote") or []:
        ref = item.get("refnr") or ""
        loc_obj = item.get("arbeitsort") or {}
        loc = ", ".join(x for x in (loc_obj.get("ort"), loc_obj.get("region"), loc_obj.get("land")) if x)
        url = item.get("externeUrl") or (f"https://www.arbeitsagentur.de/jobsuche/jobdetail/{ref}" if ref else "")
        rec = _record(
            ats="bundesagentur",
            company=item.get("arbeitgeber") or "",
            title=item.get("titel") or item.get("beruf") or "",
            location=loc,
            url=url,
            posted_at=str(item.get("aktuelleVeroeffentlichungsdatum") or ""),
            employment_type=str(item.get("arbeitszeit") or ""),
        )
        if rec:
            out.append(rec)
    return out


def _fetch_one(task: tuple[str, str]) -> list[dict[str, Any]]:
    platform, target = task
    if platform == "greenhouse":
        code, body = _http_get(f"https://boards-api.greenhouse.io/v1/boards/{target}/jobs?content=true")
        return parse_greenhouse_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "lever":
        code, body = _http_get(f"https://api.lever.co/v0/postings/{target}?mode=json")
        return parse_lever_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "ashby":
        code, body = _http_get(f"https://api.ashbyhq.com/posting-api/job-board/{target}")
        return parse_ashby_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "personio":
        code, body = _http_get(f"https://{target}.jobs.personio.de/xml", timeout=12.0)
        return parse_personio_xml(target, body) if code == 200 and "<position>" in body else []
    if platform == "smartrecruiters":
        code, body = _http_get(f"https://api.smartrecruiters.com/v1/companies/{target}/postings?limit=100")
        return parse_smartrecruiters_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "recruitee":
        code, body = _http_get(f"https://{target}/api/offers/")
        return parse_recruitee_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "teamtailor":
        code, body = _http_get(f"https://{target}/jobs.rss")
        return parse_teamtailor_rss(target, body) if code == 200 and "<item>" in body else []
    if platform == "breezy":
        code, body = _http_get(f"https://{target}/json")
        return parse_breezy_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "bamboohr":
        code, body = _http_get(f"https://{target}/careers/list", headers={"Accept": "application/json"})
        return parse_bamboohr_payload(target, json.loads(body)) if code == 200 and body else []
    if platform == "arbeitnow":
        code, body = _http_get(f"https://www.arbeitnow.com/api/job-board-api?page={target}")
        return parse_arbeitnow_payload(json.loads(body)) if code == 200 and body else []
    if platform == "bundesagentur":
        params = urllib.parse.urlencode({"was": target, "size": "50", "page": "1"})
        code, body = _http_get(f"{_BA_API_URL}?{params}", headers={"X-API-Key": _BA_CLIENT_ID, "Accept": "application/json"})
        return parse_bundesagentur_payload(json.loads(body)) if code == 200 and body else []
    if platform in {"softgarden", "onlyfy"}:
        domain = f"{target}.softgarden.io" if platform == "softgarden" else f"{target}.onlyfy.jobs"
        code, body = _http_get(f"https://{domain}/")
        if code != 200 or not body:
            return []
        comp = target.replace("-", " ").title()
        out: list[dict[str, Any]] = []
        for href, label in re.findall(r'<a[^>]+href=["\']([^"\']+/job/[^"\']+)["\'][^>]*>(.*?)</a>', body, re.I | re.S):
            title = strip_html(label)
            if len(title) < 4:
                continue
            full_url = urllib.parse.urljoin(f"https://{domain}/", href)
            rec = _record(ats=platform, company=comp, title=title, location="", url=full_url)
            if rec:
                out.append(rec)
        return out
    return []


def harvest_jobs(
    boards_cfg: dict[str, Any],
    sources: set[str] | None = None,
    max_workers: int = 12,
) -> dict[str, Any]:
    """Harvest live jobs across all enabled boards & feeds with canonical deduplication."""
    t0 = time.time()
    tasks: list[tuple[str, str]] = []
    boards = boards_cfg.get("boards") or {}
    feeds = boards_cfg.get("feeds") or {}

    for plat, items in boards.items():
        if sources and plat not in sources:
            continue
        for item in items or []:
            if isinstance(item, str) and item.strip():
                tasks.append((plat, item.strip()))

    if (not sources or "arbeitnow" in sources) and feeds.get("arbeitnow"):
        pages = int(feeds.get("arbeitnow_pages", 3)) if isinstance(feeds.get("arbeitnow_pages", 3), int) else 3
        for page in range(1, max(1, min(pages, 10)) + 1):
            tasks.append(("arbeitnow", str(page)))

    ba_cfg = feeds.get("bundesagentur") or {}
    if (not sources or "bundesagentur" in sources) and isinstance(ba_cfg, dict) and ba_cfg.get("enabled"):
        for q in ba_cfg.get("queries") or []:
            if isinstance(q, str) and q.strip():
                tasks.append(("bundesagentur", q.strip()))

    seen: dict[str, dict[str, Any]] = {}
    counts_by_ats: dict[str, int] = {}

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(max_workers, 24))) as pool:
        for batch in pool.map(lambda t: _safe_fetch(t), tasks):
            for job in batch:
                key = job["canonical_url"]
                if key not in seen:
                    seen[key] = job
                    counts_by_ats[job["ats"]] = counts_by_ats.get(job["ats"], 0) + 1

    jobs = sorted(seen.values(), key=lambda j: (j["company"].lower(), j["title"].lower()))
    return {
        "harvested_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "elapsed_s": round(time.time() - t0, 2),
        "tasks_run": len(tasks),
        "total": len(jobs),
        "by_ats": counts_by_ats,
        "jobs": jobs,
    }


def _safe_fetch(task: tuple[str, str]) -> list[dict[str, Any]]:
    try:
        return _fetch_one(task)
    except Exception:
        return []
