#!/usr/bin/env bash
# Run the SM2 and SM3 interop matrix with the repository Rust toolchain and
# configured CLIs.
#
# Usage:
#   scripts/sm_interop_matrix.sh [extra cargo args...]
#   IROHA_SM_CLI="openssl /opt/tongsuo/bin/openssl" scripts/sm_interop_matrix.sh
#
# If `IROHA_SM_CLI` is unset the harness will probe for `openssl` and `tongsuo`
# in PATH, skipping any tools that are unavailable. The run fails unless at least
# one tool was compared for each algorithm; the last line names every comparison.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
log="$(mktemp "${TMPDIR:-/tmp}/sm-interop-matrix.XXXXXX")"
trap 'rm -f "$log"' EXIT
NORITO_SKIP_BINDINGS_SYNC=1 RUST_TEST_NOCAPTURE=1 cargo test --locked -p iroha_crypto \
  --test iroha_crypto_group_01 --features sm sm_cli_matrix:: "$@" | tee "$log"

# `sm_cli_matrix` prints one such record after each successful comparison.
compared="$(sed -n 's/.*sm-interop-compared: \(SM[23] .*\)$/\1/p' "$log" | sort -u)"
for algorithm in SM2 SM3; do
  if ! grep -q "^$algorithm " <<<"$compared"; then
    echo "ERROR: no tool was compared for $algorithm; this run is not interoperability evidence." >&2
    echo "Install OpenSSL or Tongsuo with SM2 and SM3 support, or name it in IROHA_SM_CLI." >&2
    exit 1
  fi
done
echo "SM interop compared: $(paste -sd ';' - <<<"$compared")"
