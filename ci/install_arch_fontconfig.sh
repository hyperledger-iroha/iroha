#!/usr/bin/env bash
# Install the Mochi GUI's native font libraries without changing the builder image.
set -euo pipefail

root="$(mktemp -d "${RUNNER_TEMP:?}/mochi-fonts.XXXXXXXX")"
# Resolve only missing packages using the sync database baked into the qualified
# image. The archive retains the exact package versions after the mirrors roll.
pacman -Sp --needed --noconfirm --print-format '%n %f %h' fontconfig > "$root/packages"
while read -r name package digest; do
  curl --fail --location --silent --show-error --retry 3 \
    --output "$root/$package" "https://archive.archlinux.org/packages/${name:0:1}/$name/$package"
  printf '%s  %s\n' "$digest" "$root/$package" | sha256sum -c -
  tar --extract --file "$root/$package" --directory "$root"
done < "$root/packages"

# Keep the builder's existing system dependencies in /usr. Relocate the .pc
# files supplied by the extracted packages to their actual library and headers.
lib="$root/usr/lib"
mkdir -p "$lib/pkgconfig"
find "$lib/pkgconfig" -type f -name '*.pc' \
  -exec sed -i 's|^prefix=/usr$|prefix=${pcfiledir}/../..|' {} +
export PKG_CONFIG_PATH="$lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

# Compile and execute a native probe before letting Cargo consume the environment.
printf '#include <fontconfig/fontconfig.h>\nint main(void) { return FcGetVersion() != FC_VERSION; }\n' \
  > "$root/probe.c"
flags="$(pkg-config --cflags --libs fontconfig)"
read -r -a arguments <<< "$flags"
cc "$root/probe.c" "${arguments[@]}" -o "$root/probe"
"$root/probe"

printf 'PKG_CONFIG_PATH=%s\nLD_LIBRARY_PATH=%s\n' \
  "$PKG_CONFIG_PATH" "$LD_LIBRARY_PATH" >> "${GITHUB_ENV:?}"
if [[ -d "$root/etc/fonts" ]]; then
  printf 'FONTCONFIG_PATH=%s\n' "$root/etc/fonts" >> "$GITHUB_ENV"
fi
