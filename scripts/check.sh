#!/usr/bin/env bash
set -euo pipefail
task_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
[[ "${1:-}" == "" || "${1:-}" == "--fast" ]] || { echo "Usage: check.sh [--fast]" >&2; exit 2; }
unset JOBLANE_ORIGIN DONATE_URL JOBLANE_RELEASE_REPO JOBLANE_UPDATE_URL
cargo fmt --manifest-path "$task_root/config/Cargo.toml" --check
cargo clippy --offline --locked --manifest-path "$task_root/config/Cargo.toml" --target-dir "$task_root/var/target" -j "${CARGO_BUILD_JOBS:-1}" -- -D warnings
cargo test --offline --locked --manifest-path "$task_root/config/Cargo.toml" --target-dir "$task_root/var/target" -j "${CARGO_BUILD_JOBS:-1}"
cargo build --offline --locked --manifest-path "$task_root/config/Cargo.toml" --target-dir "$task_root/var/target" -j "${CARGO_BUILD_JOBS:-1}"
for task_script in "$task_root"/scripts/*.cjs; do node --check "$task_script"; done
for task_script in "$task_root"/scripts/*.sh; do bash -n "$task_script"; done
PYTHONDONTWRITEBYTECODE=1 python3 "$task_root/scripts/license-notices.py" --check
PYTHONDONTWRITEBYTECODE=1 python3 "$task_root/tests/public_export_test.py"
if [[ -z "${CHROMIUM_PATH:-}" && -x /usr/bin/google-chrome ]]; then export CHROMIUM_PATH=/usr/bin/google-chrome; fi
PYTHONDONTWRITEBYTECODE=1 python3 "$task_root/tests/rrsi_test.py"
PYTHONDONTWRITEBYTECODE=1 python3 "$task_root/tests/install_test.py"
if command -v pwsh >/dev/null 2>&1; then JOBLANE_BINARY="$task_root/var/target/debug/joblane" pwsh -NoProfile -File "$task_root/tests/install_test.ps1"; fi
python3 "$task_root/scripts/release.py" --dry-run --repository synthetic/joblane
PYTHONDONTWRITEBYTECODE=1 python3 "$task_root/tests/release_test.py"
node --check "$task_root/src/ui/app.js"
node --check "$task_root/src/ui/session.js"
node --check "$task_root/src/browser_guard.js"
node --check "$task_root/src/ui/account.js"
node --check "$task_root/src/ui/connections.js"
node --check "$task_root/src/ui/discover.js"
node --check "$task_root/src/ui/applications.js"
node --check "$task_root/src/ui/reply.js"
node --check "$task_root/src/ui/terminal.js"
node --check "$task_root/src/ui/phones.js"
node --check "$task_root/src/ui/pair.js"
node --check "$task_root/src/ui/sw.js"
node --check "$task_root/src/fixtures/ats-form.js"
node --test "$task_root/tests/detect.test.cjs"
node --test "$task_root/tests/reply.test.cjs"
node --test "$task_root/tests/ats.test.mjs"
if [[ "${1:-}" == "--fast" ]]; then echo "PASS fast checks"; exit 0; fi
node --test "$task_root/tests/hardening.test.cjs"
node "$task_root/scripts/support-e2e.cjs"
node "$task_root/scripts/update-e2e.cjs"
node "$task_root/scripts/e2e.cjs"
node "$task_root/scripts/terminal-e2e.cjs"
node "$task_root/scripts/application-e2e.cjs"

node "$task_root/scripts/accounts-e2e.cjs"

node "$task_root/scripts/local-e2e.cjs"
JOBLANE_BROWSER_SMOKE=1 node "$task_root/scripts/release-e2e.cjs"
JOBLANE_SANDBOX=1 JOBLANE_BROWSER_SMOKE=0 node "$task_root/scripts/release-e2e.cjs"

node "$task_root/scripts/phone-e2e.cjs"
