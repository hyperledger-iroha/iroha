#!/usr/bin/env bash
# Check shielded commitment, tree and proof bytes against fixed vectors.
# Requires the repository Rust toolchain. Accepts extra cargo test options.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
NORITO_SKIP_BINDINGS_SYNC=1 cargo test --locked -p iroha_crypto \
  --test iroha_crypto_group_01 merkle_shielded_ "$@"
