INCLUDE(InstallRequiredSystemLibraries)

if(PACKAGE_TGZ)
  list(APPEND CPACK_GENERATOR TGZ)
endif()
if(PACKAGE_ZIP)
  list(APPEND CPACK_GENERATOR ZIP)
endif()

set(CPACK_PACKAGE_NAME                "iroha")
set(CPACK_PACKAGE_VENDOR              "Soramitsu LLC")
set(CPACK_PACKAGE_DESCRIPTION_SUMMARY "Iroha - simple decentralized blockchain")
SET(CPACK_PACKAGE_VENDOR              "Soramitsu LLC")
SET(CPACK_RESOURCE_FILE_LICENSE       "${CMAKE_SOURCE_DIR}/LICENSE")
SET(CPACK_PACKAGE_CONTACT             "Bogdan Vaneev <bogdan@soramitsu.co.jp>")
SET(CPACK_COMPONENTS_GROUPING         ONE_PER_GROUP)

if(NOT IROHA_VERSION)
  ## Derive the package version from a reachable Iroha 1 release tag:
  ##   on a tag        -> "1.6.0"        -> 1.6.0
  ##   N commits later -> "1.6.0-29-gabc" -> 1.6.0.29.gabc
  ## '-' is replaced by '.' because it is not allowed in the upstream
  ## part of Debian/RPM versions. A bare Git SHA is not a Debian version:
  ## it may start with a letter, or sort above a real release.
  find_package(Git QUIET)
  if(GIT_FOUND)
    execute_process(
      COMMAND ${GIT_EXECUTABLE} describe --tags --match "1.*" --match "v1.*" --dirty
      WORKING_DIRECTORY ${CMAKE_SOURCE_DIR}
      OUTPUT_VARIABLE GIT_DESCRIBE
      OUTPUT_STRIP_TRAILING_WHITESPACE
      ERROR_QUIET)
  endif()
  if(GIT_DESCRIBE)
    string(REGEX REPLACE "^v" "" IROHA_VERSION "${GIT_DESCRIBE}")
    string(REPLACE "-" "." IROHA_VERSION "${IROHA_VERSION}")
    message(STATUS "IROHA_VERSION derived from git describe: '${IROHA_VERSION}'")
  else()
    set(IROHA_VERSION "0.snapshot")
    if(GIT_FOUND)
      execute_process(COMMAND ${GIT_EXECUTABLE} rev-parse --short HEAD
        WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
        OUTPUT_VARIABLE revision OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
      if(revision MATCHES "^[0-9a-f]+$")
        set(IROHA_VERSION "0.git.${revision}")
      endif()
    endif()
    message(WARNING "No reachable Iroha 1 release tag; using ${IROHA_VERSION}. Set IROHA_VERSION explicitly for source releases.")
  endif()
endif()

SET(CPACK_PACKAGE_VERSION ${IROHA_VERSION})
message(STATUS "[IROHA_VERSION] '${IROHA_VERSION}'")

if (CMAKE_BUILD_TYPE MATCHES Release)
  SET(CPACK_STRIP_FILES TRUE)
else()
  SET(CPACK_STRIP_FILES FALSE)
endif()

set(CPACK_COMPONENTS_ALL irohad iroha_shepherd iroha_lib_sdk)

if (APPLE)
  # cmake is running on mac os
  message(WARNING "On OSX only TGZ/ZIP packaging is supported")
elseif(UNIX)
  # cmake is running on unix

  if(PACKAGE_DEB)
    include(cmake/release/linux/deb/iroha.cmake)
  endif()

  if(PACKAGE_RPM)
    include(cmake/release/linux/rpm/iroha.cmake)
  endif()

else()
  message(WARNING "Packaging is supported only for APPLE and UNIX operating systems.")
endif()

INCLUDE(CPack)
