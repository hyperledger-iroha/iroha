# Copyright Soramitsu Co., Ltd. All Rights Reserved.
# SPDX-License-Identifier: Apache-2.0

file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/test_data/)
# Multiple COMMANDs in one execute_process form a concurrent pipeline, not
# a sequence: rm could delete files as tar was extracting the fixture.
file(REMOVE_RECURSE "${CMAKE_BINARY_DIR}/test_data/block_store")
execute_process(
  COMMAND "${CMAKE_COMMAND}" -E tar xf "${CMAKE_CURRENT_LIST_DIR}/block_store_4999.tgz"
  WORKING_DIRECTORY "${CMAKE_BINARY_DIR}/test_data"
  RESULT_VARIABLE block_store_extract_status
)
if(NOT block_store_extract_status EQUAL 0)
  message(FATAL_ERROR "Could not extract the block-store test fixture")
endif()

add_test(NAME tool_iroha_migrate_and_export
        COMMAND
          ${CMAKE_CURRENT_LIST_DIR}/test_tool_migration.sh
          -iroha_migrate ${CMAKE_BINARY_DIR}/bin/iroha_migrate
          -block_store_path ${CMAKE_BINARY_DIR}/test_data/block_store
          -rocksdb_path ${CMAKE_BINARY_DIR}/test_data/test.rocksdb
        WORKING_DIRECTORY
          ${CMAKE_SOURCE_DIR}
        )

add_test(NAME tool_iroha_migrate_wrong_args
        COMMAND
          ${CMAKE_BINARY_DIR}/bin/iroha_migrate
        WORKING_DIRECTORY
          ${CMAKE_SOURCE_DIR}
        )
set_tests_properties(tool_iroha_migrate_wrong_args PROPERTIES
                      WILL_FAIL true
                      FAIL_REGULAR_EXPRESSION "ERROR in")

## Must be run after tool_iroha_migrate_and_export
## Should never run in parallel
add_test(NAME tool_iroha_wsv_diff_wrong_args
        COMMAND
          ${CMAKE_BINARY_DIR}/bin/iroha_wsv_diff
        )
set_tests_properties(tool_iroha_wsv_diff_wrong_args PROPERTIES
                      WILL_FAIL true
                      FAIL_REGULAR_EXPRESSION "ERROR:")

## Several test cases for iroha_wsv_diff
add_executable(test_rocksdb_ldb rocksdb_ldb.cpp)
target_link_libraries(test_rocksdb_ldb PRIVATE RocksDB::rocksdb)
add_test(NAME tool_iroha_wsv_diff
        COMMAND
          ${CMAKE_CURRENT_LIST_DIR}/test_tool_iroha_wsv_diff.sh
          -block_store_path ${CMAKE_BINARY_DIR}/test_data/block_store
          -bin_dir ${CMAKE_BINARY_DIR}/bin
          -rocksdb_ldb $<TARGET_FILE:test_rocksdb_ldb>
        WORKING_DIRECTORY
          ${CMAKE_BINARY_DIR}
        )
