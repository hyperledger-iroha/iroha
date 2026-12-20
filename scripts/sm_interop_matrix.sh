#!/usr/bin/env bash
# Run the SM interop matrix with the repository Rust toolchain and configured CLIs.
#
# Usage:
#   scripts/sm_interop_matrix.sh [extra cargo args...]
#   IROHA_SM_CLI="openssl /opt/tongsuo/bin/openssl" scripts/sm_interop_matrix.sh
#
# If `IROHA_SM_CLI` is unset the harness will probe for `openssl` and `tongsuo`
# in PATH, skipping any tools that are unavailable.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
NORITO_SKIP_BINDINGS_SYNC=1 cargo test --locked -p iroha_crypto \
  --test iroha_crypto_group_01 --features sm sm_cli_matrix:: "$@"
