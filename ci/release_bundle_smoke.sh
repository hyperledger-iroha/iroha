#!/usr/bin/env bash
# Smoke-test authenticated release bundles on a matching host with Python 3.11+ and zstd.
set -euo pipefail
ci_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 -I -B -S "$ci_dir/../scripts/run_isolated_release_tool.py" \
  --stdin smoke "$@" < "$ci_dir/release_bundle.py"
