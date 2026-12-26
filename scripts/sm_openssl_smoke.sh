#!/usr/bin/env bash
# Compare the OpenSSL SM3, SM4-GCM and SM4-CCM backends with the Rust ones, and
# verify the fixed SM2 vectors while the OpenSSL backend is enabled. SM2 always
# uses the Rust relation: `scripts/sm_interop_matrix.sh` compares it with OpenSSL.
#
# Usage: scripts/sm_openssl_smoke.sh [extra cargo args...]
#
# Exit codes:
#   0  every comparison ran and matched
#   2  a comparison was skipped: pkg-config or OpenSSL >= 3.0.0 is missing, or
#      the provider lacks SM4-GCM, SM4-CCM or the runtime symbols
#   any other  a missing toolchain, a build failure or a failed comparison
#
# The Rust tests themselves pass after a skip, so developers without such a
# provider can run them. This script does not accept that as evidence.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.." >/dev/null 2>&1

if ! command -v cargo >/dev/null 2>&1; then
  echo "ERROR: cargo not found in PATH; install Rust toolchain before running the SM OpenSSL smoke check." >&2
  exit 1
fi

if ! command -v pkg-config >/dev/null 2>&1; then
  echo "SKIP: pkg-config not found; install pkg-config and OpenSSL >= 3.0.0 development headers to run the SM OpenSSL smoke check." >&2
  exit 2
fi

if ! pkg-config --exists 'openssl >= 3.0.0'; then
  echo "SKIP: OpenSSL >= 3.0.0 development files not detected via pkg-config; skipping SM OpenSSL smoke check." >&2
  exit 2
fi

CRATE_MANIFEST="crates/iroha_crypto/Cargo.toml"
log="$(mktemp "${TMPDIR:-/tmp}/sm-openssl-smoke.XXXXXX")"
trap 'rm -f "$log"' EXIT

echo "+ cargo check --locked --manifest-path ${CRATE_MANIFEST} --features \"sm sm-ffi-openssl\" $*"
cargo check --locked --manifest-path "${CRATE_MANIFEST}" --features "sm sm-ffi-openssl" "$@"

echo "+ cargo test --locked --manifest-path ${CRATE_MANIFEST} --features \"sm sm-ffi-openssl\" --test iroha_crypto_group_01 sm_openssl_smoke:: $* -- --nocapture"
cargo test --locked --manifest-path "${CRATE_MANIFEST}" --features "sm sm-ffi-openssl" \
  --test iroha_crypto_group_01 "$@" sm_openssl_smoke:: -- --nocapture 2>&1 | tee "$log"

for case in \
  openssl_sm3_digest_matches_pure_rust \
  canonical_sm2_verifies_with_openssl_preview_enabled \
  openssl_sm4_gcm_roundtrip \
  openssl_sm4_ccm_roundtrip; do
  if ! grep -Fq "sm_openssl_smoke::${case} " "$log"; then
    echo "ERROR: the test run did not include ${case}; this run is not evidence." >&2
    exit 1
  fi
done
# `sm_openssl_smoke.rs` prints one such line before each early return.
if grep -Fq "skipping OpenSSL " "$log"; then
  echo "SKIP: at least one comparison above was skipped; use an OpenSSL provider with SM3, SM4-GCM and SM4-CCM." >&2
  exit 2
fi
echo "SM OpenSSL smoke compared: SM3, SM4-GCM, SM4-CCM"
