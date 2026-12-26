#!/usr/bin/env bash
set -euo pipefail
task_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
export JOBLANE_ROOT="$task_root"
export JOBLANE_STATE_DIR="${JOBLANE_STATE_DIR:-$task_root/var/local}"
cargo build --release --locked --manifest-path "$task_root/config/Cargo.toml" --target-dir "$task_root/var/target" -j "${CARGO_BUILD_JOBS:-1}"
exec "$task_root/var/target/release/joblane" "${@:-start}"
