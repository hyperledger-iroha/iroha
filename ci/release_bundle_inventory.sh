#!/usr/bin/env bash
# Inventory release bundles with Python 3.11+ and zstd. Probe native targets only.
set -euo pipefail
ci_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 -I -B -S "$ci_dir/../scripts/run_isolated_release_tool.py" \
  --stdin inventory "$@" < "$ci_dir/release_bundle.py"
