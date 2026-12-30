#!/usr/bin/env bash
# Install the repository's checksum-pinned x86-64 Linux Lean release in a GitHub job.
set -euo pipefail
version="$(sed -E 's/^leanprover\/lean4:v//' formal/lean/lean-toolchain)"
archive="lean-${version}-linux"
curl --retry 4 --retry-max-time 240 --connect-timeout 30 --fail --location --silent --show-error --output "$RUNNER_TEMP/${archive}.tar.zst" \
  "https://github.com/leanprover/lean4/releases/download/v${version}/${archive}.tar.zst"
echo "$(tr -d '\n' < formal/lean/lean-toolchain.sha256)  $RUNNER_TEMP/${archive}.tar.zst" | sha256sum --check -
mkdir -p "$RUNNER_TEMP/lean"
tar --zstd -xf "$RUNNER_TEMP/${archive}.tar.zst" -C "$RUNNER_TEMP/lean" --strip-components=1
echo "$RUNNER_TEMP/lean/bin" >> "$GITHUB_PATH"
