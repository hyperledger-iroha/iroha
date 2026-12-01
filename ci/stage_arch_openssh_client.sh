#!/usr/bin/env bash
# Stage only the client selected by the qualified image's frozen package database.
set -euo pipefail

root="$(mktemp -d "${RUNNER_TEMP:?}/iroha-openssh.XXXXXXXX")"
selection="$(docker run --rm --network none --user "$(id -u):$(id -g)" "$1" \
  pacman -Sddp --print-format '%f %h' openssh)"
if [[ ! "$selection" =~ ^(openssh-[A-Za-z0-9._+-]+-x86_64\.pkg\.tar\.zst)[[:blank:]]+([0-9a-f]{64})$ ]]; then
  echo "Expected one OpenSSH package and SHA-256 digest from the qualified CI image" >&2
  exit 1
fi
package="${BASH_REMATCH[1]}"
digest="${BASH_REMATCH[2]}"
curl --fail --location --silent --show-error --retry 3 --output "$root/package" \
  "https://archive.archlinux.org/packages/o/openssh/$package"
printf '%s  %s\n' "$digest" "$root/package" | sha256sum -c - >&2
tar --extract --file "$root/package" --to-stdout usr/bin/ssh > "$root/ssh"
chmod 0555 "$root/ssh"
printf '%s\n' "$root/ssh"
