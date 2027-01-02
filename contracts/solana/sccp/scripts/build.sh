#!/usr/bin/env bash
# Build the program reproducibly from Cargo.lock into out/sccp_solana.so, and compare it with program.sha256.
# After a change of the program, write the new hash there: bridges pin the hash of what was reviewed.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
python3 "$here/scripts/generate_constants.py" --check
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
cd "$here/program"
# Without the lock file, cargo quietly takes the newest dependencies, and another program comes out.
[ -f Cargo.lock ] || { echo "program/Cargo.lock is missing" >&2; exit 1; }
status=0
cargo build-sbf --offline --skip-tools-install --arch v3 --sbf-out-dir "$here/out" -- --locked \
  >"$log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
  cat "$log" >&2
  exit "$status"
fi
# The toolchain prints a stack overflow as an error and still exits with 0. The program would then
# compute wrong results, so it is an error here.
if grep -n 'overflows the maximum allowed frame space\|Exceeding the maximum stack offset' "$log" >&2; then
  exit 1
fi
rm -f "$here/out/sccp_solana-keypair.json"
wc -c "$here/out/sccp_solana.so"
python3 - "$here/out/sccp_solana.so" <<'EOF'
import hashlib, sys
code = open(sys.argv[1], "rb").read()
print(hashlib.sha256(code).hexdigest(), "file")
print(hashlib.sha256(code.rstrip(b"\0")).hexdigest(), "program_hash")
EOF
(cd "$here/out" && shasum -a 256 -c "$here/program.sha256")
