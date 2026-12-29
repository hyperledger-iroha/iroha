#!/usr/bin/env bash
# Regenerate the two monitor screenshots using Python 3 and a built iroha_monitor.
# MONITOR_BIN overrides target/debug/iroha_monitor. Pass --help for all options.
set -euo pipefail
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
exec python3 "${script_dir}/run_iroha_monitor_demo.py" "$@"
