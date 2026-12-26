#!/usr/bin/env bash
set -euo pipefail
stage=$(cd "$(dirname "$0")/../.." && pwd)/.github/stage-tested-artifacts.sh
work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
cd "$work"
normal=iroha-deb-ubuntu-gcc14-rel
burrow=$normal-burrow
for group in "$normal" "$burrow"; do
  mkdir -p "in/$group"
  (cd "in/$group"; echo "$group" > "$group.deb"; sha256sum -- *.deb > SHA256SUMS
   printf 'sha=candidate\nresult=true\n' > test-receipt.txt)
done
bash "$stage" in good candidate "$normal" "$burrow"
cmp "in/$burrow/$burrow.deb" "good/$burrow.deb"
windows=iroha-windows-rel
mkdir "in/$windows"
(cd "in/$windows"; echo package > 'Windows SDK.zip'
 sha256sum --binary -- 'Windows SDK.zip' > SHA256SUMS
 printf 'sha=candidate\nresult=true\n' > test-receipt.txt)
bash "$stage" in binary-marker candidate "$windows"
cmp "in/$windows/Windows SDK.zip" 'binary-marker/Windows SDK.zip'
reject() {
  if bash "$stage" in "$1" candidate "$normal" "$burrow"; then
    echo "Expected rejection: $1" >&2
    exit 1
  fi
}
cd "in/$burrow"
echo tampered >> "$burrow.deb"
cd ../..
reject wrong-digest
(cd "in/$burrow"; sha256sum -- *.deb > SHA256SUMS; touch extra.deb)
reject unlisted
rm "in/$burrow/extra.deb"
printf 'sha=other\nresult=true\n' > "in/$burrow/test-receipt.txt"
reject wrong-commit
printf 'sha=candidate\nresult=false\n' > "in/$burrow/test-receipt.txt"
reject failed
rm "in/$burrow/test-receipt.txt"
reject missing
