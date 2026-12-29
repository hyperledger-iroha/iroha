#!/usr/bin/env bash
# Compile the signed transfer tests against the same Rust dependency set
# as the retained arm64 selector. Run this script from the checkout root.
set -euo pipefail
deps="${FASTPQ_DISPATCH_PROVIDER_DEPS:?set the pinned dependency directory}"
(cd "$deps" && shasum -a 256 -c - <<'HASHES'
f78531a27e45d2f7fd81b119e00fd0ddcf89597d0ceddd913b1a9c28e1cb9b38  libiroha_version-99482d01e03494f3.rlib
c0f0679a76867bcc80555353bb13fffbeb4366691bc53c52e9ccd5771c4e8162  libiroha_data_model-969841f2343406f5.rlib
796cda1357550706d26e883a25b606211cb002ea2448d27fac73d91cf8c0b281  libiroha_crypto-c4580dee9dcdc103.rlib
918b49c004a2d3970ee769ec685a3590a253f9c0784cc878144e4fe6a10a8d50  libbase64-6a2bec7de445abc4.rlib
534e99722349bd4419a8d45af6389f46aefef13012d77de5d75c7373d797e5a3  libnorito-0d38917896b237ca.rlib
HASHES
)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rustc +1.99.1 --version
rustc +1.99.1 --edition=2024 --test -Dwarnings -L "dependency=$deps" \
 --extern "iroha_version=$deps/libiroha_version-99482d01e03494f3.rlib" \
 --extern "iroha_data_model=$deps/libiroha_data_model-969841f2343406f5.rlib" \
 --extern "iroha_crypto=$deps/libiroha_crypto-c4580dee9dcdc103.rlib" \
 --extern "base64=$deps/libbase64-6a2bec7de445abc4.rlib" \
 --extern "norito=$deps/libnorito-0d38917896b237ca.rlib" \
 formal/lean/tools/FastpqDispatchIdentityTests.rs -o "$tmp/identity-tests"
"$tmp/identity-tests" --test-threads=1
