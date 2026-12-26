"""Unified CLI for the Joblane open-source, AI-adaptable job pipeline (`python3 -m pipeline`)."""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path
from typing import Any

from pipeline.ats_xray import format_report_text, run_ats_xray
from pipeline.discover import harvest_jobs
from pipeline.discover_boards import PLATFORM_SPECS, discover_boards
from pipeline.liveness import LivenessGate
from pipeline.privacy_scan import scan_directory
from pipeline.qa_gate import run_qa_gate
from pipeline.render_cv import render_cv_pdf
from pipeline.score import render_shortlist_markdown, score_shortlist
from pipeline.tracker import STAGES, ApplicationTracker, classify_recruiter_reply

REPO_ROOT = Path(__file__).resolve().parents[1]
TEMPLATES_DIR = REPO_ROOT / "templates"


def _load_yaml_or_json(path: Path) -> dict[str, Any]:
    raw = path.read_text(encoding="utf-8")
    if path.suffix.lower() == ".json":
        return json.loads(raw)
    try:
        import yaml  # type: ignore[import-not-found]

        data = yaml.safe_load(raw)
        return data if isinstance(data, dict) else {}
    except ImportError as exc:
        raise RuntimeError(f"PyYAML is required to read {path.name}: pip install PyYAML") from exc


def cmd_init(args: argparse.Namespace) -> int:
    target = Path(args.dir).expanduser().resolve()
    target.mkdir(parents=True, exist_ok=True)
    for sub in ("drafts", "shortlists", "cvs"):
        (target / sub).mkdir(exist_ok=True)
    copies = (
        ("facts.example.json", "facts.json"),
        ("search.example.yaml", "search.yaml"),
        ("boards.example.json", "boards.json"),
        ("tailor.example.json", "drafts/tailor.example.json"),
    )
    created: list[str] = []
    skipped: list[str] = []
    for src_name, dst_name in copies:
        src = TEMPLATES_DIR / src_name
        dst = target / dst_name
        if dst.exists() and not args.force:
            skipped.append(str(dst))
        elif src.is_file():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            created.append(str(dst))
    print(f"Workspace ready at {target}")
    if created:
        print("Created:")
        for c in created:
            print(f"  + {c}")
    if skipped:
        print("Kept existing (pass --force to overwrite):")
        for s in skipped:
            print(f"  = {s}")
    print("\nNext: ask your AI agent to read AGENTS.md and docs/AI_ONBOARDING_PLAYBOOK.md,")
    print("then populate local/facts.json and local/search.yaml from your real CV and goals.")
    return 0


def cmd_ats_check(args: argparse.Namespace) -> int:
    pdf_path = Path(args.pdf)
    jd_path = Path(args.jd) if args.jd else None
    jd_text = jd_path.read_text(encoding="utf-8") if jd_path else ""
    facts = json.loads(Path(args.facts).read_text(encoding="utf-8")) if args.facts else None
    report = run_ats_xray(
        pdf_path,
        jd_text=jd_text,
        facts=facts,
        use_joblane_binary=args.use_joblane,
        jd_path=jd_path,
    )
    if args.json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        print(format_report_text(report))
    return 0 if report["readability"] != "unreadable" else 1


def cmd_discover_boards(args: argparse.Namespace) -> int:
    platforms = (
        sorted(PLATFORM_SPECS.keys())
        if args.platforms == "all"
        else [p.strip().lower() for p in args.platforms.split(",") if p.strip()]
    )
    prefixes = [p.strip() for p in args.prefixes.split(",") if p.strip()]
    out = Path(args.out).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    merged = discover_boards(
        platforms=platforms,
        prefixes=prefixes,
        since=args.since,
        limit_per_prefix=args.limit,
        existing_path=out if out.is_file() else None,
    )
    out.write_text(json.dumps(merged, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    counts = {k: len(v) for k, v in (merged.get("boards") or {}).items()}
    print(f"Saved board directory to {out}: {counts}")
    return 0


def cmd_discover(args: argparse.Namespace) -> int:
    boards_cfg = json.loads(Path(args.boards).read_text(encoding="utf-8"))
    sources = None if args.sources == "all" else {s.strip().lower() for s in args.sources.split(",") if s.strip()}
    result = harvest_jobs(boards_cfg, sources=sources, max_workers=args.workers)
    out = Path(args.out).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Harvested {result['total']} unique jobs in {result['elapsed_s']}s ({result['by_ats']}) -> {out}")
    return 0


def cmd_liveness(args: argparse.Namespace) -> int:
    data = json.loads(Path(args.input).read_text(encoding="utf-8"))
    jobs = data.get("jobs", data) if isinstance(data, dict) else data
    gate = LivenessGate(Path(args.db))
    kept, dead = gate.filter_jobs(jobs, max_workers=args.workers)
    out = Path(args.out).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(
        json.dumps({"total": len(kept), "dead_count": len(dead), "jobs": kept, "dead": dead}, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    print(f"Liveness complete: {len(kept)} kept (live + transient unreachable), {len(dead)} confirmed dead -> {out}")
    return 0


def cmd_score(args: argparse.Namespace) -> int:
    raw = json.loads(Path(args.input).read_text(encoding="utf-8"))
    jobs = raw.get("jobs", raw) if isinstance(raw, dict) else raw
    search_cfg = _load_yaml_or_json(Path(args.search))
    facts = json.loads(Path(args.facts).read_text(encoding="utf-8")) if args.facts and Path(args.facts).is_file() else None
    apps = Path(args.applications) if args.applications else None
    ranked = score_shortlist(jobs, search_cfg, facts=facts, applications_jsonl=apps)
    out = Path(args.out).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"total": len(ranked), "jobs": ranked}, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.md:
        md_path = Path(args.md).expanduser().resolve()
        md_path.write_text(render_shortlist_markdown(ranked), encoding="utf-8")
    print(f"Shortlisted {len(ranked)} matching jobs -> {out}")
    return 0


def cmd_render_cv(args: argparse.Namespace) -> int:
    facts = json.loads(Path(args.facts).read_text(encoding="utf-8"))
    tailor = json.loads(Path(args.tailor).read_text(encoding="utf-8"))
    result = render_cv_pdf(facts, tailor, Path(args.out))
    print(json.dumps(result, indent=2))
    return 0


def cmd_qa_check(args: argparse.Namespace) -> int:
    facts = json.loads(Path(args.facts).read_text(encoding="utf-8"))
    tailor = json.loads(Path(args.tailor).read_text(encoding="utf-8"))
    cover = Path(args.cover).read_text(encoding="utf-8") if args.cover else ""
    jd = Path(args.jd).read_text(encoding="utf-8") if args.jd else ""
    pdf = Path(args.pdf) if args.pdf else None
    result = run_qa_gate(facts, tailor, pdf_path=pdf, cover_text=cover, jd_text=jd)
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0 if result["pass"] else 1


def cmd_track(args: argparse.Namespace) -> int:
    tracker = ApplicationTracker(Path(args.db), Path(args.jsonl))
    if args.track_cmd == "add":
        row = tracker.add(company=args.company, role=args.role, url=args.url, ats=args.ats, stage=args.stage, notes=args.notes)
        print(json.dumps(row, indent=2))
    elif args.track_cmd == "update":
        row = tracker.update_stage(args.id, args.stage, note=args.note)
        print(json.dumps(row, indent=2))
    elif args.track_cmd == "list":
        print(json.dumps(tracker.list_all(stage=args.stage), indent=2))
    elif args.track_cmd == "followups":
        print(json.dumps(tracker.due_followups(after_days=args.days), indent=2))
    elif args.track_cmd == "quiet":
        print(json.dumps(tracker.quiet_applications(quiet_days=args.days), indent=2))
    elif args.track_cmd == "classify-reply":
        text = Path(args.file).read_text(encoding="utf-8") if args.file else sys.stdin.read()
        print(json.dumps(classify_recruiter_reply(text), indent=2))
    elif args.track_cmd == "export":
        csv_text = tracker.export_csv()
        if args.out:
            Path(args.out).write_text(csv_text, encoding="utf-8")
            print(f"Exported CSV to {args.out}")
        else:
            print(csv_text, end="")
    return 0


def cmd_privacy_scan(args: argparse.Namespace) -> int:
    root = Path(args.path)
    extra = {x.strip() for x in (args.forbid or "").split(",") if x.strip()}
    failures = scan_directory(root, extra_forbidden=extra)
    if failures:
        print("FAIL privacy scan:", file=sys.stderr)
        for line in failures:
            print(f"  - {line}", file=sys.stderr)
        return 1
    print(f"PASS privacy scan: {root.resolve()} has no detected secrets, personal paths, private hosts, or local/ files")
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="python3 -m pipeline", description="Joblane AI-adaptable open job pipeline & ATS X-Ray")
    sub = p.add_subparsers(dest="command", required=True)

    p_init = sub.add_parser("init", help="Scaffold a private, gitignored local/ workspace from templates/")
    p_init.add_argument("--dir", default="local")
    p_init.add_argument("--force", action="store_true")
    p_init.set_defaults(func=cmd_init)

    p_ats = sub.add_parser("ats-check", help="Run deterministic PDF ATS X-Ray, layout audit, fact check & JD keyword gap")
    p_ats.add_argument("pdf", help="Path to PDF CV")
    p_ats.add_argument("--jd", help="Optional path to job description text file")
    p_ats.add_argument("--facts", help="Optional path to local/facts.json for A1 verification & free-win keywords")
    p_ats.add_argument("--use-joblane", action="store_true", help="Also run native Rust `joblane check` if installed on PATH")
    p_ats.add_argument("--json", action="store_true", help="Emit structured JSON output")
    p_ats.set_defaults(func=cmd_ats_check)

    p_db = sub.add_parser("discover-boards", help="Discover public ATS company boards via Wayback CDX")
    p_db.add_argument("--platforms", default="greenhouse,lever,ashby,personio,smartrecruiters,recruitee,teamtailor")
    p_db.add_argument("--prefixes", default="a,b,c")
    p_db.add_argument("--since", default="20250601")
    p_db.add_argument("--limit", type=int, default=500)
    p_db.add_argument("--out", default="local/boards.json")
    p_db.set_defaults(func=cmd_discover_boards)

    p_disc = sub.add_parser("discover", help="Harvest live jobs across configured public ATS boards and feeds")
    p_disc.add_argument("--boards", default="local/boards.json")
    p_disc.add_argument("--sources", default="all")
    p_disc.add_argument("--workers", type=int, default=12)
    p_disc.add_argument("--out", default="local/shortlists/harvested.json")
    p_disc.set_defaults(func=cmd_discover)

    p_live = sub.add_parser("liveness", help="Verify job URLs are still open without dropping transient 403/429s")
    p_live.add_argument("--input", default="local/shortlists/harvested.json")
    p_live.add_argument("--db", default="local/liveness.db")
    p_live.add_argument("--workers", type=int, default=12)
    p_live.add_argument("--out", default="local/shortlists/live.json")
    p_live.set_defaults(func=cmd_liveness)

    p_sc = sub.add_parser("score", help="Score harvested jobs against local/search.yaml and local/facts.json")
    p_sc.add_argument("--input", default="local/shortlists/live.json")
    p_sc.add_argument("--search", default="local/search.yaml")
    p_sc.add_argument("--facts", default="local/facts.json")
    p_sc.add_argument("--applications", default="local/applications.jsonl")
    p_sc.add_argument("--out", default="local/shortlists/shortlist.json")
    p_sc.add_argument("--md", default="local/shortlists/shortlist.md")
    p_sc.set_defaults(func=cmd_score)

    p_cv = sub.add_parser("render-cv", help="Render an ATS-safe single-column PDF CV from facts.json + tailor.json")
    p_cv.add_argument("--facts", default="local/facts.json")
    p_cv.add_argument("--tailor", required=True)
    p_cv.add_argument("--out", required=True)
    p_cv.set_defaults(func=cmd_render_cv)

    p_qa = sub.add_parser("qa-check", help="Run anti-hallucination, placeholder, slop, and ATS round-trip QA gate")
    p_qa.add_argument("--facts", default="local/facts.json")
    p_qa.add_argument("--tailor", required=True)
    p_qa.add_argument("--pdf")
    p_qa.add_argument("--cover")
    p_qa.add_argument("--jd")
    p_qa.set_defaults(func=cmd_qa_check)

    p_tr = sub.add_parser("track", help="Track applications locally, check follow-ups, or classify recruiter replies")
    p_tr.add_argument("--db", default="local/tracker.db")
    p_tr.add_argument("--jsonl", default="local/applications.jsonl")
    tr_sub = p_tr.add_subparsers(dest="track_cmd", required=True)

    t_add = tr_sub.add_parser("add")
    t_add.add_argument("--company", required=True)
    t_add.add_argument("--role", required=True)
    t_add.add_argument("--url", default="")
    t_add.add_argument("--ats", default="")
    t_add.add_argument("--stage", default="saved", choices=STAGES)
    t_add.add_argument("--notes", default="")

    t_upd = tr_sub.add_parser("update")
    t_upd.add_argument("--id", required=True)
    t_upd.add_argument("--stage", required=True, choices=STAGES)
    t_upd.add_argument("--note", default="")

    t_ls = tr_sub.add_parser("list")
    t_ls.add_argument("--stage", choices=STAGES)

    t_fu = tr_sub.add_parser("followups")
    t_fu.add_argument("--days", type=int, default=10)

    t_q = tr_sub.add_parser("quiet")
    t_q.add_argument("--days", type=int, default=60)

    t_cr = tr_sub.add_parser("classify-reply")
    t_cr.add_argument("--file", help="Path to email text (reads stdin if omitted)")

    t_ex = tr_sub.add_parser("export")
    t_ex.add_argument("--out")
    p_tr.set_defaults(func=cmd_track)

    p_ps = sub.add_parser("privacy-scan", help="Scan a directory for secrets, personal identifiers, or local/ files")
    p_ps.add_argument("path", nargs="?", default=".")
    p_ps.add_argument("--forbid", default="", help="Comma-separated extra terms to reject")
    p_ps.set_defaults(func=cmd_privacy_scan)

    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.func(args))
