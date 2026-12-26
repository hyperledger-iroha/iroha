#!/usr/bin/env bash
# Build an offline registry bundle with this checkout's Python SDK sources.
# PYTHON selects a Python 3.11+ interpreter. Pass --force to replace an existing bundle.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PYTHON_BIN="${PYTHON:-python3}"

exec "${PYTHON_BIN}" "${SCRIPT_DIR}/nexus/lane_registry_bundle.py" "$@"
