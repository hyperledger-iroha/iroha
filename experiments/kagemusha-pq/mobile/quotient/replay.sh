#!/bin/bash
# Run against the exact public arithmetic selected by the caller's stage.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
source=${1:?pass a staged wallet directory}
work=$(mktemp -d "${TMPDIR:-/tmp}/quotient.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
cp "$here/replay.rs" "$work/replay.rs"
cp "$source/src/recursive/whole/gap/reader.rs" "$work/reader.rs"
cd "$work"
export TMPDIR="$PWD"
rustc --version
shasum -a 256 reader.rs replay.rs
rustfmt --check --edition 2024 --config skip_children=true replay.rs
clippy-driver --edition=2024 --test --emit=metadata -Dwarnings replay.rs -o replay.rmeta
rustc --edition 2024 --test -Dwarnings -C opt-level=3 -C overflow-checks=yes replay.rs -o arithmetic
./arithmetic --test-threads=1 --nocapture
