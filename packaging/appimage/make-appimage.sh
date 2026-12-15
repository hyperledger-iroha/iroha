#!/usr/bin/env bash
## Build an AppImage for a single Iroha binary.
##
## Usage: make-appimage.sh <path-to-binary> <binary-name> <output-file>
##   e.g. make-appimage.sh build/bin/irohad irohad dist/irohad-x86_64.AppImage
##
## Iroha binaries are linked almost statically (vcpkg static linkage):
## the only non-glibc shared deps are libstdc++ and libgcc_s, which are
## bundled into the AppDir so the AppImage runs on older distributions.
set -euo pipefail

readonly binary=$1 appname=$2 output=$3

appdir_root=$(mktemp -d)
readonly appdir_root
trap 'rm -rf -- "$appdir_root"' EXIT
readonly appdir=$appdir_root/$appname.AppDir
## repo root is two levels up from this script; do not use git here —
## inside CI containers the checkout may be owned by a different uid and
## 'git rev-parse' fails with "detected dubious ownership"
readonly repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)

mkdir -p "$appdir/bin" "$appdir/usr/lib" "$appdir/usr/share/applications"

cp "$binary" "$appdir/bin/$appname"
chmod 755 "$appdir/bin/$appname"

## Bundle C++ runtime libraries (resolve symlinks to real files)
for lib in libstdc++.so.6 libgcc_s.so.1; do
   src=$(ldconfig -p | awk -v lib="$lib" \
      '$1 == lib && $2 ~ /x86-64/ && !found64 {found64=$NF} \
       $1 == lib && !any {any=$NF} \
       END {print (found64 ? found64 : any)}')
   test -n "$src" || { echo "ERROR: $lib not found via ldconfig" >&2; exit 1; }
   cp -L "$src" "$appdir/usr/lib/$lib"
done

cat >"$appdir/AppRun" <<'EOF'
#!/bin/sh
HERE="${APPDIR:-$(dirname "$(readlink -f "$0")")}"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$HERE/bin/BINARY_NAME" "$@"
EOF
sed -i "s/BINARY_NAME/$appname/" "$appdir/AppRun"
chmod 755 "$appdir/AppRun"

cat >"$appdir/$appname.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$appname
Comment=Hyperledger Iroha 1 node
Exec=$appname
Icon=iroha
Categories=Finance;Office;
Terminal=true
EOF

cp "$repo_root/docs/image_assets/iroha_logo.png" "$appdir/iroha.png"

## appimagetool: allow override, otherwise download the pinned release.
## The continuous asset is a moving target, so a reviewed version is
## pinned and its sha256 verified before the binary is executed.
if test -z "${APPIMAGETOOL:-}" ;then
   readonly APPIMAGETOOL_VERSION=1.9.1
   readonly APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
   APPIMAGETOOL=$appdir_root/appimagetool
   curl -fL -o "$APPIMAGETOOL" \
      "https://github.com/AppImage/appimagetool/releases/download/${APPIMAGETOOL_VERSION}/appimagetool-x86_64.AppImage"
   echo "${APPIMAGETOOL_SHA256}  ${APPIMAGETOOL}" | sha256sum -c -
   chmod +x "$APPIMAGETOOL"
fi

## This ELF runtime is shipped inside the output, independently of appimagetool.
readonly runtime_version=20251108
readonly runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
readonly runtime_file=$appdir_root/runtime-x86_64
curl -fL -o "$runtime_file" \
   "https://github.com/AppImage/type2-runtime/releases/download/${runtime_version}/runtime-x86_64"
printf '%s  %s\n' "$runtime_sha256" "$runtime_file" | sha256sum -c -

mkdir -p "$(dirname "$output")"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" \
   --runtime-file "$runtime_file" "$appdir" "$output"

echo "Created $output"
