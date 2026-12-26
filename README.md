# Joblane — Open-Source ATS Checker & AI-Adaptable Job Pipeline

Joblane is a **100% local, zero-personalization, MIT-licensed** toolkit for job applications that combines:

1. **Full Deterministic ATS X-Ray & Resume Auditor** (instant `<100 ms` Rust CLI `joblane check` + standalone Python CLI `python3 -m pipeline ats-check`) — checks what an ATS actually extracts from your PDF CV (layout columns, tables, scanned PDFs, umlauts/NFKD, contact fields, verified-facts A1 check, bilingual EN/DE keyword gaps, and language/work-permit wording).
2. **AI-Adaptable Multi-ATS Job Pipeline (`pipeline/`)** — zero-compile Python CLI that discovers live public ATS boards via Wayback CDX, harvests openings across **13 keyless public ATS APIs & feeds** (Greenhouse, Lever, Ashby, Personio XML, SmartRecruiters, Recruitee, Teamtailor RSS, Breezy, BambooHR, Softgarden, Onlyfy, Arbeitnow, Bundesagentur für Arbeit), verifies URL liveness, scores roles against your private config, renders ATS-safe single-column PDF CVs, runs an anti-hallucination Evidence QA gate, and tracks applications locally.
3. **Single-Binary Rust Local Web Workspace (`joblane`)** — optional local web UI with encrypted SQLite vault, recruiter-reply parser (EN/DE), 10-day follow-up & thank-you drafter, phone QR pairing over Tailscale, and a built-in terminal for Claude Code, Codex, or Gemini CLI.

Zero cloud CV uploads. Zero hardcoded candidate data. Zero LinkedIn auto-apply spam or CAPTCHA bypasses.

---

## Adapt to Yourself in 60 Seconds with Any AI

Clone this repo and paste the prompt below into **Claude Code, Gemini CLI, Codex, Cursor, Aider, Antigravity, or ChatGPT**:

> *"Read `AGENTS.md` and `docs/AI_ONBOARDING_PLAYBOOK.md` in this repo. Run `python3 -m pipeline init` to create my private gitignored `local/` workspace. Inspect my CV at `<path-to-my-cv.pdf>` with `python3 -m pipeline ats-check`, ask me only the missing intake questions, build my verified `local/facts.json` and `local/search.yaml` without inventing any skills or metrics, seed `local/boards.json` for my target market, and run the discovery + scoring + ATS check pipeline for me."*

Every AI harness automatically reads `AGENTS.md`, `CLAUDE.md`, or `GEMINI.md` and follows [docs/AI_ONBOARDING_PLAYBOOK.md](docs/AI_ONBOARDING_PLAYBOOK.md) + the starter prompts in [templates/prompts/](templates/prompts/). All personal files stay inside `local/` (ignored by `.gitignore`).

---

## Quick Start A — Zero-Compile Python Pipeline & Full ATS Checker

Requires Python 3.10+ (Poppler `pdftotext` or `pypdf` for PDF extraction; Chrome/Chromium or WeasyPrint for PDF CV rendering).

```sh
git clone https://github.com/HemangKumawat/joblane.git
cd joblane
pip install -r pipeline/requirements.txt   # optional: stdlib fallbacks work out of the box

# 1. Create your private, gitignored local/ workspace from templates/
python3 -m pipeline init

# 2. Run a Full ATS X-Ray on any PDF CV (with optional JD + facts.json A1 audit)
python3 -m pipeline ats-check local/cvs/my-cv.pdf --jd local/drafts/role/jd.txt --facts local/facts.json

# 3. Discover public ATS company boards (Greenhouse, Lever, Ashby, Personio, SmartRecruiters, etc.)
python3 -m pipeline discover-boards --platforms greenhouse,lever,ashby,personio,smartrecruiters --prefixes a,b,c

# 4. Harvest live jobs, verify URL liveness, and rank against your local/search.yaml
python3 -m pipeline discover
python3 -m pipeline liveness
python3 -m pipeline score

# 5. Render an ATS-safe single-column PDF CV from verified facts + tailor.json
python3 -m pipeline render-cv --facts local/facts.json --tailor local/drafts/role/tailor.json --out local/drafts/role/cv.pdf

# 6. Run the deterministic anti-hallucination + ATS round-trip QA gate before you apply
python3 -m pipeline qa-check --facts local/facts.json --tailor local/drafts/role/tailor.json --pdf local/drafts/role/cv.pdf --cover local/drafts/role/cover.txt --jd local/drafts/role/jd.txt

# 7. Track applications locally, check 10-day follow-ups, and classify EN/DE recruiter replies
python3 -m pipeline track add --company "Example Corp" --role "Backend Engineer" --url "https://example.invalid/jobs/1" --stage applied
python3 -m pipeline track followups --days 10
python3 -m pipeline track classify-reply --file local/drafts/reply.txt
python3 -m pipeline track export --out local/shortlists/tracker.csv

# 8. Audit any fork before pushing publicly (zero secrets, personal paths, or local/ leaks)
python3 -m pipeline privacy-scan .
```

### Supported Public ATS & Board Sources (Keyless)

| Platform | Endpoint / Feed | Discovery |
|---|---|---|
| Greenhouse | `boards-api.greenhouse.io/v1/boards/{slug}/jobs` | Wayback CDX / manual slugs |
| Lever | `api.lever.co/v0/postings/{slug}?mode=json` | Wayback CDX / manual slugs |
| Ashby | `api.ashbyhq.com/posting-api/job-board/{slug}` | Wayback CDX / manual slugs |
| Personio | `{slug}.jobs.personio.de/xml` | Wayback CDX / manual slugs |
| SmartRecruiters | `api.smartrecruiters.com/v1/companies/{slug}/postings` | Wayback CDX / manual slugs |
| Recruitee | `{host}/api/offers/` | Wayback CDX / manual hosts |
| Teamtailor | `{host}/jobs.rss` | Wayback CDX / manual hosts |
| Breezy HR | `{host}/json` | Wayback CDX / manual hosts |
| BambooHR | `{host}/careers/list` | Wayback CDX / manual hosts |
| Softgarden & Onlyfy | `{slug}.softgarden.io` / `{slug}.onlyfy.jobs` | Wayback CDX / manual slugs |
| Arbeitnow | `arbeitnow.com/api/job-board-api` | Built-in EU/tech feed |
| Bundesagentur für Arbeit | `rest.arbeitsagentur.de/.../v6/jobs` | Built-in German public search |

---

## Quick Start B — Single-Binary Rust Workspace & `<100 ms` CLI ATS X-Ray

Joblane also ships as a self-contained local Rust application (`src/`, `config/Cargo.toml`) with zero Docker, Node, or hosted account required.

### Build from source (Linux / macOS / Windows)

```sh
cargo build --release --locked --manifest-path config/Cargo.toml
```

### Prebuilt Release Installers (when release artifacts are published)

Linux or macOS, in Terminal:

```sh
curl -fsSL https://github.com/HemangKumawat/joblane/releases/latest/download/install.sh | sh && "$HOME/.local/bin/joblane" start
```

Windows x86_64, in PowerShell:

```powershell
irm https://github.com/HemangKumawat/joblane/releases/latest/download/install.ps1 | iex; if ($?) { & "$env:LOCALAPPDATA/Programs/Joblane/joblane.exe" start }
```

### Instant Rust CLI ATS X-Ray (Zero Browser)

```sh
joblane check resume.pdf job-description.txt
```

See [MEMO.md](MEMO.md) and [eval/stranger_cases.md](eval/stranger_cases.md) for what Joblane checks and what it refuses to do.

Open the private launch link `joblane start` prints. Keep that link private: it opens your local workspace. Linux needs glibc 2.35 or later; Windows needs Windows 10 1809 or later. Use a current Chrome, Edge or Chromium browser. See [installation details](docs/local-development.txt) for supported CPUs and building from source.

---

## Your AI Account Inside the Workspace

Open **Terminal** in the web workspace and follow the official installation and sign-in instructions for [Claude Code](https://code.claude.com/docs/en/quickstart), [Codex](https://developers.openai.com/codex/cli), or [Gemini CLI](https://geminicli.com/docs/get-started/). Sign in with your own eligible subscription or account. These tools are installed separately; Joblane does not supply accounts, keys or credits.

Alternatively, put your own provider API key into **AI settings**. API use may have separate charges from your subscription. Joblane does not switch to another paid provider when your access runs out. The terminal runs with your computer user's permissions, so run only commands you trust.

## Use Your Phone (Private Tailscale HTTPS)

1. Install Tailscale on your computer and phone and sign in to your own private network.
2. On the computer, run `tailscale serve --bg 10443`. Follow its HTTPS setup instructions and keep the private HTTPS address it prints. On Linux, if it says access is denied, run `sudo tailscale set --operator=$USER` once and try again.
3. Restart Joblane with that address. On Linux or macOS (replace the example address with yours):

   ```sh
   joblane stop
   JOBLANE_PHONE_ORIGIN=https://laptop-name.tailnet-name.ts.net JOBLANE_PHONE_BIND=127.0.0.1:10443 joblane start
   ```

   On Windows, in PowerShell:

   ```powershell
   $joblane = "$env:LOCALAPPDATA/Programs/Joblane/joblane.exe"; & $joblane stop
   $env:JOBLANE_PHONE_ORIGIN = 'https://laptop-name.tailnet-name.ts.net'; $env:JOBLANE_PHONE_BIND = '127.0.0.1:10443'; & $joblane start
   ```
4. On the computer, open **Settings → Turn on phone access → Pair a phone**. Scan the QR with your phone and confirm. The QR works once and expires in two minutes.

Phone access starts off every time. Never enable Tailscale Funnel or forward a router port.

## What the Workspace Does & Does Not Do

- **Checks your CV, facts and answers:** Shows extracted text, contact details, sections, dates and job words. Flags multi-column/table layouts, unreadable characters, scanned image-only PDFs, spacing and date dashes. Distinguishes words found in the CV from confirmed facts — a missing word is a reason to check real evidence, never to invent experience.
- **Tracks applications & deadlines:** Records stages (`applied`, `interview`, `offer`, `hired`, `rejected`, `no response`, `withdrawn`), 10-day follow-up drafts (EN/DE), 60-day quiet-application review, and recruiter-reply classification.
- **Human-in-the-loop by design:** Real employer sites and **LinkedIn are always manual**. Robot filling works only on included invented demonstration forms. No CAPTCHA solvers, no stealth tricks, no silent employer sends.
- **Optional Find jobs (off by default):** Enabling job search in workspace Settings talks to `freehire.me` under its own terms; `pipeline/` queries public ATS boards directly from your machine.

## Privacy

Your CVs, `local/` configs, application history, saved documents and terminal login files stay on your own device. Joblane has no hosted workspace or telemetry. If you choose an AI provider, text you send goes to that provider under its terms; AI is not offline. State and encryption keys are stored in private per-user folders; keep backups and `local/` private. See [data locations and backup details](docs/local-development.txt) and [SECURITY.md](SECURITY.md).

## Stop or Remove

Run `joblane stop`, then `joblane uninstall` (add `--delete-data` to remove marked workspace state and keys).

## Support This Project

Joblane is free and MIT-licensed. Once a maintainer configures a support link, a **Support this project** button appears automatically.

<!-- SUPPORT_LINK -->

## Contribute & License

[AI Onboarding Playbook](docs/AI_ONBOARDING_PLAYBOOK.md) · [Contribution guide](CONTRIBUTING.md) · [Report a security issue privately](SECURITY.md) · [MIT license](LICENSE) · [Third-party notices](NOTICE)

Selected workspace features are adapted from [ai-job-search](https://github.com/MadsLorentzen/ai-job-search) @0f6480d (MIT, Copyright (c) 2026 Mads Lorentzen). See [NOTICE](NOTICE) for full adaptations and retained license texts.
