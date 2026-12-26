#!/usr/bin/env bash
set -euo pipefail

show_help() {
  cat <<'USAGE'
Usage: generate-keys.sh <account-name>

Generate a disposable Ed25519 key pair in a fresh OUTPUT_DIR/<account-name>
directory. The name labels the directory only. It must start with a letter
or digit and may also contain dots, underscores and hyphens.

OUTPUT_DIR defaults to ~/Library/Application Support/NoritoDemoXcode/Keys.
Choose a private directory outside the repository. See README.md for the
Connect approval input format.
USAGE
}

if [[ $# -ne 1 ]]; then
  show_help >&2
  exit 1
fi

case "$1" in
  -h|--help)
    show_help
    exit 0
    ;;
esac

unset CDPATH
export LC_ALL=C
if [[ ! "$1" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]]; then
  show_help >&2
  exit 1
fi

repo_root="$(cd -P -- "$(dirname "$0")/../../../.." && pwd -P)"
output_dir="${OUTPUT_DIR:-$HOME/Library/Application Support/NoritoDemoXcode/Keys}"
umask 077
mkdir -p -- "$output_dir"
output_dir="$(cd -P -- "$output_dir" && pwd -P)"
case "$output_dir/" in
  "$repo_root/"*) echo "Choose an OUTPUT_DIR outside the repository." >&2; exit 1 ;;
esac
destination="$output_dir/$1"
if [[ -e "$destination" || -L "$destination" ]]; then
  echo "Refusing an existing key destination: $destination" >&2
  exit 1
fi

# Kagami publishes both files together and refuses a competing creation even
# after our preflight check. Its stdout is a path summary, never a key record.
cd -- "$repo_root"
cargo run --locked -p iroha_kagami --bin kagami -- keys --algorithm ed25519 \
  --out-dir "$destination" >/dev/null

# Each record contains the multicodec and length, 32 bytes in hex and a newline.
# Never read the private key into a shell variable, argument or diagnostic.
check_record() {
  [[ -f "$1" && ! -L "$1" && "$(wc -c < "$1")" -eq 71 ]] &&
    grep -Eq "^$2[0-9A-F]{64}$" "$1"
}
if [[ -L "$destination" ]] || ! check_record "$destination/public.key" ed0120 ||
  ! check_record "$destination/private.key" 802620; then
  echo "Unexpected Kagami output. Inspect the destination before retrying." >&2
  exit 1
fi
printf 'Generated Ed25519 demo keys in %s\n' "$destination"
