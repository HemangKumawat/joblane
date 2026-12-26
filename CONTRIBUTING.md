# Contributing to Joblane

Start with a small issue describing what you want to change. Keep changes focused and use invented people, CVs and job forms in tests. Never include real CVs, account files, launch links, keys or application history in an issue or pull request.

For development, install Rust 1.99 or later, Node 22 or later, Python 3.11 or later with PyYAML, and a current Chrome/Chromium. The complete test suite runs on Linux only and also uses bubblewrap and OpenSSL; set `CHROMIUM_PATH` if Chrome is not at `/usr/bin/google-chrome`. No administrator access is needed by Joblane itself.

```sh
cargo fetch --locked --manifest-path config/Cargo.toml
npm ci --ignore-scripts
bash scripts/check.sh --fast
bash scripts/check.sh
```

The first command fetches the locked Rust dependencies; Cargo steps then run offline, while the complete check also loads the official CAPTCHA test widgets from the internet. Keep `--ignore-scripts`: the lock includes an optional install hook. Do not add `scripts` or `trustedDependencies` to package.json or track node_modules at any depth; the export-policy tests enforce these restrictions. `--fast` runs format/lint/unit, installer, license, workflow-policy and export-policy checks without browser end-to-end tests. The complete check also exercises disposable local browser, terminal, application, account and phone flows. Its test processes bind loopback only and remove their temporary state. Native macOS and Windows behavior also needs the manual release workflow; do not describe a cross-compile as a runtime test.

The push/PR workflow runs the full check on Ubuntu 22.04 with bubblewrap and `CHROMIUM_PATH=/usr/bin/google-chrome`. Dependency review runs only on PRs. A separate network job uses cargo-deny 0.20.2 for advisories, bans and sources; repeat it outside check.sh with:

```sh
cargo install cargo-deny --version 0.20.2 --locked
cargo deny --locked --manifest-path config/Cargo.toml --config config/deny.toml check advisories bans sources
```

Install cargo-deny in the default user Cargo directory or another location outside this checkout. Pin every workflow action to a full commit SHA and set `persist-credentials: false` explicitly on every checkout. `python3 scripts/release.py --dry-run --repository synthetic/joblane` validates all workflow files without running GitHub; it does not prove hosted-runner behavior.

Use the existing modules and keep new code small. Preserve input validation, accessibility, explicit errors and the review/approve/Send boundary. Keep LinkedIn and unapproved destinations manual. Do not add CAPTCHA services, stealth browsing, bundled credentials, shared subscriptions or paid fallback.

The **Support this project** link comes from `pub const DONATE_URL` in `src/support.rs` (empty hides it; only `https://` links without credentials are accepted, and `cargo test` fails on an invalid one). Release builds compile it in, and `scripts/public-export.py` uses it for the README link. For forks and tests, the `DONATE_URL` environment variable overrides it at startup and during export; set it to an empty value to hide the button.

When updating dependencies, regenerate notices with `python3 scripts/license-notices.py`, review every new license, and run the checks. Keep upstream copyright and license notices. Contributions are provided under this project's MIT license. Use [private security reporting](SECURITY.md) for vulnerabilities.

## Preserve the shipped boundaries

Read the [threat model](SECURITY.md) before changing authentication, encryption, browser automation, terminal access or outbound requests. Real employer-site filling remains off. Tracking, reply-stage updates, message drafts and saved-job handoff must not send employer messages. Keep Find jobs off by default and local-only; multi-account mode must remain an invented-data preview without external provider calls. A passing check.sh does not clear the known open dependency advisories listed in SECURITY.md; the separate cargo-deny job remains red pending those dependency changes.

AI coding agents should follow the repository-root [AGENTS.md](AGENTS.md). That file governs work on this source code. It is separate from the application's terminal-home `AGENTS.md`, `CLAUDE.md` and `GEMINI.md`, which are written only when absent for the user's job-application assistant.

Use the pull request template to explain the observed problem, the resulting behavior and the verification command with its actual output. Exercise changed behavior through its consumer and leave a regression check for non-trivial logic. New owner data must round-trip through private export and backup/restore, disappear on deletion, and remain inaccessible to other or anonymous accounts. Keep the README and privacy notices accurate when shipped behavior changes. Never describe an unrun check or local workflow dry run as successful hosted CI.

## Make a fresh source export

Run the full check before exporting. Choose a new destination outside the checkout; leave existing exports intact:

```sh
python3 scripts/public-export.py ../joblane-public-new
python3 scripts/public-export.py ../joblane-public-new --scan
```

The first command creates the folder with allowlisted sources and one neutral-identity commit, then scans it. `--scan` only checks an existing export, including every Git object; it does not create the folder. The export has no remote and is not published by either command. The scanner must print `PASS public export scan`. Never weaken the scanner to admit private material or overwrite an existing export.

Do not ship private personal or machine identifiers, private paths or network addresses, credentials, CVs, histories, internal handoffs, dependency folders or build artifacts. Do retain the public upstream attribution: https://github.com/MadsLorentzen/ai-job-search @0f6480d (MIT, Copyright (c) 2026 Mads Lorentzen). The attribution row in `scripts/license-notices.py`, full generated MIT notice, NOTICE and `docs/licensing.txt` must stay consistent. Do not hand-edit `docs/third-party.txt`, `src/third_party.rs` or `docs/licenses/`; regenerate them with the notice script and verify with `--check`.
