#!/bin/bash
# Run from anywhere: export-assistant.sh WORKSPACE NODE [NEW_FILE.mga]
# Reads one local Assistant. No server, import, installation or in-place upgrade.
set -euo pipefail
umask 077
if [[ $# -lt 2 || $# -gt 3 ]]; then
  echo "Usage: $0 WORKSPACE NODE [NEW_FILE.mga]" >&2
  exit 2
fi
root="$(cd "$(dirname "$0")/.." && pwd -P)"
home="${MARGATROID_HOME:-$HOME/.margatroid}"
if [[ $# == 3 ]]; then
  out="$3"
else
  mkdir -p "$root/target/agent-exports"
  out="$root/target/agent-exports/assistant-$(date +%Y%m%d-%H%M%S).mga"
fi
case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
case "$home" in /*) ;; *) home="$PWD/$home" ;; esac
cd "$root"
cargo run --quiet --release --locked -p dto_plugin --example export_assistant -- "$home" "$1" "$2" "$out"
