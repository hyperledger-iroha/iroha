#!/usr/bin/env bash
# Supply the CLI's real /usr/bin/ssh -G probe inside the disposable node container.
# Use the qualified image's package database, without refreshing or upgrading it.
set -euo pipefail
if ! pacman -Q openssh >/dev/null 2>&1; then
  root="$(mktemp -d)"
  trap 'rm -rf -- "$root"' EXIT
  pacman -Sp --needed --noconfirm --print-format '%n %f %h' openssh > "$root/packages"
  packages=()
  while read -r name package digest; do
    curl --fail --location --silent --show-error --retry 3 \
      --output "$root/$package" "https://archive.archlinux.org/packages/${name:0:1}/$name/$package"
    printf '%s  %s\n' "$digest" "$root/$package" | sha256sum --check --strict -
    packages+=("$root/$package")
  done < "$root/packages"
  pacman -U --noconfirm --needed "${packages[@]}"
fi
