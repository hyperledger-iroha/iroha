# CPack loads this after choosing a generator, including for mixed DEB/RPM builds.
if(CPACK_GENERATOR STREQUAL "DEB")
  string(REGEX REPLACE "[-._]rc\\.?([0-9]+)" "~rc\\1"
    CPACK_DEBIAN_PACKAGE_VERSION "${CPACK_PACKAGE_VERSION}")
  # CPack otherwise uses the common "iroha" prefix even for Burrow/Ursa,
  # so collecting release artifacts in one directory overwrites a variant.
  set(CPACK_PACKAGE_FILE_NAME
    "${CPACK_DEBIAN_PACKAGE_NAME}-${CPACK_DEBIAN_PACKAGE_VERSION}-${CPACK_SYSTEM_NAME}")
endif()
