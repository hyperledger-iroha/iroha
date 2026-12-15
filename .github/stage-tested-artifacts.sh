#!/usr/bin/env bash
# Stage only files covered by the passing receipt from their own build leg.
set -euo pipefail
shopt -s nullglob
incoming=$1
out=$2
sha=$3
shift 3
mkdir "$out"
for group in "$@"; do
  dir="$incoming/$group"
  case "$group" in
    iroha-deb-*) files=("$dir"/*.deb) ;;
    iroha-appimage) files=("$dir"/*.AppImage) ;;
    iroha-windows-rel) files=("$dir"/*.zip) ;;
    *) echo "Unexpected release group: $group" >&2; exit 1 ;;
  esac
  (( ${#files[@]} )) || { echo "No release assets in $dir" >&2; exit 1; }
  grep -Fxq "sha=$sha" "$dir/test-receipt.txt"
  grep -Fxq 'result=true' "$dir/test-receipt.txt"
  (cd "$dir" && sha256sum --strict -c SHA256SUMS)
  for file in "${files[@]}"; do
    name=${file##*/}
    expected=$(cd "$dir" && sha256sum -- "$name")
    # GNU SHA256SUMS uses either a space (text) or '*' (binary) after the digest.
    grep -Fxq -e "$expected" -e "${expected/  / *}" -- "$dir/SHA256SUMS" ||
      { echo "Untested asset: $file" >&2; exit 1; }
    test ! -e "$out/$name" || { echo "Duplicate release asset: $name" >&2; exit 1; }
    cp -- "$file" "$out/$name"
  done
done
