find_program(DPKG dpkg)
if(DPKG STREQUAL "DPKG-NOTFOUND")
  message(WARNING "linux-deb can not be build without `dpkg`.")
else()

  # add deb to list of generators
  list(APPEND CPACK_GENERATOR DEB)

  # debian specific
  execute_process(
      COMMAND dpkg --print-architecture
      OUTPUT_VARIABLE arch_raw
  )

  remove_line_terminators(${arch_raw} arch)

  message(STATUS "[package-${arch}] linux-deb standalone will be packaged.")

  ## Feature variants get distinct package identities so their packages
  ## can coexist in one repository without overwriting each other:
  ## normal -> iroha, burrow -> iroha-burrow, ursa -> iroha-ursa.
  ## (Component suffixes are appended by CPack: iroha-burrow-irohad, ...)
  if(USE_BURROW)
    set(CPACK_DEBIAN_PACKAGE_NAME          iroha-burrow)
  elseif(USE_LIBURSA)
    set(CPACK_DEBIAN_PACKAGE_NAME          iroha-ursa)
  else()
    set(CPACK_DEBIAN_PACKAGE_NAME          iroha)
  endif()
  # Alternatives ship identical paths. Replace only the matching component,
  # including its original iroha-* identity, not a separately installed tool.
  set(other_variants iroha iroha-burrow iroha-ursa)
  list(REMOVE_ITEM other_variants "${CPACK_DEBIAN_PACKAGE_NAME}")
  foreach(component IN LISTS CPACK_COMPONENTS_ALL)
    set(alternatives "")
    foreach(variant IN LISTS other_variants)
      list(APPEND alternatives "${variant}-${component}")
    endforeach()
    string(JOIN ", " alternatives ${alternatives})
    string(TOUPPER "${component}" upper_component)
    set(CPACK_DEBIAN_${upper_component}_PACKAGE_CONFLICTS "${alternatives}")
    set(CPACK_DEBIAN_${upper_component}_PACKAGE_REPLACES "${alternatives}")
  endforeach()
  set(CPACK_DEBIAN_PACKAGE_ARCHITECTURE  ${arch})  # dpkg --print-architecture
  set(CPACK_DEBIAN_PACKAGE_SHLIBDEPS       ON)
  set(CPACK_DEBIAN_PACKAGE_GENERATE_SHLIBS ON)
  set(CPACK_DEBIAN_PACKAGE_GENERATE_SHLIBS_POLICY ON)
  set(CPACK_DEB_COMPONENT_INSTALL          ON)
  set(CPACK_PROJECT_CONFIG_FILE "${CMAKE_CURRENT_LIST_DIR}/generator-config.cmake")

endif()
