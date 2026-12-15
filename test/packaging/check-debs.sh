#!/usr/bin/env bash
# Installs packages: run only in a fresh disposable job container, as root.
set -euo pipefail
die() { echo "$*" >&2; exit 1; }
[[ $# = 4 ]] || die "usage: $0 DEB_DIR UPGRADE_DIR VCPKG_TRIPLET_PREFIX normal|burrow|ursa"
[[ $EUID = 0 && ( -e /.dockerenv || -e /run/.containerenv ) ]] ||
  die 'use a disposable root container; refusing to install on the host'
dir=$(realpath "$1")
upgrade=$(realpath "$2")
deps=$(realpath "$3")
case "$4" in
  normal) prefix=iroha ;;
  burrow|ursa) prefix=iroha-$4 ;;
  *) die "unknown variant: $4" ;;
esac
consumer=$(dirname "$(realpath "$0")")/sdk-consumer
work=$PWD/.deb-qualification-$$
mkdir -m 700 -- "$work"
trap 'rm -rf -- "$work"' EXIT

# Fail on missing, stale or mixed build artifacts. Filenames as well as
# control identities must remain distinct when collecting feature variants.
shopt -s nullglob
debs=("$dir"/*.deb)
[[ ${#debs[@]} = 3 ]] || die "expected three component packages in $dir"
build_version=
components=(irohad iroha_shepherd iroha_lib_sdk)
prefixes=(iroha iroha-burrow iroha-ursa)
for component in "${components[@]}"; do
  files=("$dir"/*-"$component".deb)
  [[ ${#files[@]} = 1 ]] || die "expected one $component package"
  file=${files[0]}
  [[ $(dpkg-deb -f "$file" Package) = "$prefix-$component" ]] ||
    die "wrong package identity: $file"
  others=()
  for variant in "${prefixes[@]}"; do
    [[ $prefix = "$variant" ]] || others+=("$variant-$component")
  done
  for field in Conflicts Replaces; do
    [[ $(dpkg-deb -f "$file" "$field") = "${others[0]}, ${others[1]}" ]] ||
      die "wrong $field for $prefix-$component"
  done
  version=$(dpkg-deb -f "$file" Version)
  [[ ${file##*/} = "$prefix-$version-Linux-$component.deb" ]] ||
    die "wrong variant or version in filename: $file"
  [[ -z $build_version || $version = "$build_version" ]] || die "mixed package versions"
  build_version=$version
done
echo "Qualified DEB identities: $prefix ({irohad,iroha_shepherd,iroha_lib_sdk}) $build_version"

# Only the package supplies Iroha headers, generated schema and archive.
# The separate CMake project uses the matching third-party ABI from vcpkg.
dpkg-deb -x "$dir/$prefix-$build_version-Linux-iroha_lib_sdk.deb" "$work/sdk"
cmake -S "$consumer" -B "$work/build" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_PREFIX_PATH="$deps" -DSDK_PREFIX="$work/sdk/usr" -DSDK_VARIANT="$4"
cmake --build "$work/build"
"$work/build/consumer"

installed() {
  dpkg-query -W -f='${db:Status-Status}' "$1" 2>/dev/null | grep -qx installed
}
for variant in "${prefixes[@]}"; do
  for component in "${components[@]}"; do
    if installed "$variant-$component"; then
      die "$variant-$component is already installed; start a fresh container"
    fi
  done
done
mkdir -- "$work/sources.list.d"
touch "$work/sources.list"
install_set() {
  local dir=$1 variant=$2 version=$3 component file
  shift 3
  local files=()
  for component in "${components[@]}"; do
    file="$dir/$variant-$version-Linux-$component.deb"
    [[ $(dpkg-deb -f "$file" Package) = "$variant-$component" ]] || die "wrong identity: $file"
    if [[ $dir = "$upgrade/legacy" ]]; then
      [[ -z $(dpkg-deb -f "$file" Conflicts) && -z $(dpkg-deb -f "$file" Replaces) ]] ||
        die "legacy fixture unexpectedly declares alternatives"
    fi
    files+=("$file")
  done
  apt-get -y --no-install-recommends -o "Dir::Etc::sourcelist=$work/sources.list" \
    -o "Dir::Etc::sourceparts=$work/sources.list.d" "$@" install "${files[@]}"
  for component in "${components[@]}"; do
    [[ $(dpkg-query -W -f='${db:Status-Status} ${Version}' "$variant-$component") = "installed $version" ]] ||
      die "installation did not yield $variant-$component $version"
  done
  [[ $(dpkg-query -S /usr/bin/irohad) = "$variant-irohad: /usr/bin/irohad" ]]
  [[ $(dpkg-query -S /usr/bin/shepherd) = "$variant-iroha_shepherd: /usr/bin/shepherd" ]]
  [[ $(dpkg-query -S /usr/lib/libiroha_all.a) = "$variant-iroha_lib_sdk: /usr/lib/libiroha_all.a" ]]
  /usr/bin/irohad --version
}
install_set "$upgrade/legacy" iroha 1.6.0 --no-remove
install_set "$upgrade/1.6.1.rc2" "$prefix" '1.6.1~rc2'
if [[ $prefix != iroha ]]; then
  for component in "${components[@]}"; do
    if installed "iroha-$component"; then die "old identity remains: iroha-$component"; fi
  done
fi
# With -y and --no-remove, apt rejects a downgrade or removing the RC.
install_set "$upgrade/1.6.1" "$prefix" 1.6.1 --no-remove
echo "APT component upgrade: legacy iroha -> $prefix 1.6.1~rc2 -> 1.6.1"
