#!/usr/bin/env bash
# Generate test-only component packages via the same install rules and DEB
# generator as the release. Never change a tag, the build cache or a .deb.
set -euo pipefail
[[ $# = 2 || $# = 3 ]] || { echo "usage: $0 BUILD_DIR NEW_OUTPUT_DIR [RC_BUILD_DIR]" >&2; exit 2; }
final_config=$(realpath "$1/CPackConfig.cmake")
rc_config=$(realpath "${3:-$1}/CPackConfig.cmake")
mkdir -- "$2"
out=$(realpath "$2")
# Model the indistinguishable pre-split control identities with the RC
# payload, no Conflicts/Replaces, and all three real component file lists.
legacy=(-D CPACK_DEBIAN_PACKAGE_NAME=iroha -D CPACK_PACKAGE_VERSION=1.6.0)
for component in IROHAD IROHA_SHEPHERD IROHA_LIB_SDK; do
  for field in CONFLICTS REPLACES; do
    legacy+=(-D "CPACK_DEBIAN_${component}_PACKAGE_${field}=")
  done
done
cpack -G DEB --config "$rc_config" -B "$out/legacy" \
  "${legacy[@]}" -D CPACK_DEBIAN_COMPRESSION_TYPE=zstd
rm -rf -- "$out/legacy/_CPack_Packages"
for version in 1.6.1.rc2 1.6.1; do
  config=$final_config
  [[ $version != 1.6.1.rc2 ]] || config=$rc_config
  cpack -G DEB --config "$config" -B "$out/$version" \
    -D "CPACK_PACKAGE_VERSION=$version" \
    -D CPACK_DEBIAN_COMPRESSION_TYPE=zstd
  rm -rf -- "$out/$version/_CPack_Packages"
done
