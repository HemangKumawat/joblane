#!/bin/sh
# Release packaging replaces the repository marker. No Rust, sudo or service needed.
set -eu
task_repo="${JOBLANE_REPOSITORY:-__RELEASE_REPOSITORY__}"
case "$task_repo" in *[!A-Za-z0-9_./-]*|*..*|__RELEASE_REPOSITORY__|/*|*/) echo 'Set JOBLANE_REPOSITORY to the published owner/repository.' >&2; exit 1;; esac
case "$task_repo" in */*/*) echo 'Expected owner/repository.' >&2; exit 1;; */*) ;; *) echo 'Expected owner/repository.' >&2; exit 1;; esac
case "$(uname -s)" in Linux) task_os=unknown-linux-gnu;; Darwin) task_os=apple-darwin;; *) echo 'Use install.ps1 on Windows.' >&2; exit 1;; esac
case "$(uname -m)" in x86_64|amd64) task_arch=x86_64;; aarch64|arm64) task_arch=aarch64;; *) echo 'Supported CPUs: x86_64 and arm64.' >&2; exit 1;; esac
task_asset="joblane-$task_arch-$task_os"
task_dir="${JOBLANE_INSTALL_DIR:-$HOME/.local/bin}"
case "$task_dir" in /*) ;; *) echo 'JOBLANE_INSTALL_DIR must be absolute.' >&2; exit 1;; esac
mkdir -p "$task_dir"
[ ! -L "$task_dir/joblane" ] || { echo 'Refusing to replace a symlink.' >&2; exit 1; }
if [ -x "$task_dir/joblane" ] && "$task_dir/joblane" status >/dev/null 2>&1; then
  echo 'Stop Joblane before updating it.' >&2; exit 1
fi
task_tmp="$(mktemp -d "$task_dir/.joblane-install.XXXXXXXX")"
trap 'rm -f "$task_tmp/binary" "$task_tmp/checksum"; rmdir "$task_tmp"' EXIT HUP INT TERM
task_base="https://github.com/$task_repo/releases/latest/download"
curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --connect-timeout 15 "$task_base/$task_asset" -o "$task_tmp/binary"
curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --connect-timeout 15 "$task_base/$task_asset.sha256" -o "$task_tmp/checksum"
read -r task_expected task_name task_extra < "$task_tmp/checksum"
case "$task_expected" in ''|*[!0-9a-fA-F]*) echo 'Invalid release checksum.' >&2; exit 1;; esac
[ "${#task_expected}" = 64 ] && [ "$task_name" = "$task_asset" ] && [ -z "$task_extra" ] || { echo 'Invalid checksum manifest.' >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then task_actual="$(sha256sum "$task_tmp/binary")"; else task_actual="$(shasum -a 256 "$task_tmp/binary")"; fi
task_actual="${task_actual%% *}"
[ "$task_actual" = "$task_expected" ] || { echo 'Release checksum mismatch; existing installation kept.' >&2; exit 1; }
chmod 755 "$task_tmp/binary"
mv -f "$task_tmp/binary" "$task_dir/joblane"
printf 'Installed one file. Start: "%s/joblane" start\nStop: "%s/joblane" stop\nUninstall (keeps data): "%s/joblane" uninstall\n' "$task_dir" "$task_dir" "$task_dir"
