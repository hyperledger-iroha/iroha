# Copyright Soramitsu Co., Ltd. All Rights Reserved.
# SPDX-License-Identifier: Apache-2.0

add_subdirectory(acceptance)
add_subdirectory(consensus)
add_subdirectory(executor)
add_subdirectory(iroha_lib_examples)
add_subdirectory(iroha_cli)
add_subdirectory(iroha_lib_tls)
add_subdirectory(pipeline)
add_subdirectory(validation)

if (USE_BTF)
  add_subdirectory(binary)
endif()


addtest(grpc_retry_test grpc_retry_test.cpp)
target_link_libraries(grpc_retry_test
    endpoint
    grpc_channel_factory
    server_runner
    test_client_factory
    test_logger
    )

addtest(healthcheck_test healthcheck_test.cpp)
target_link_libraries(healthcheck_test
    endpoint
    integration_framework
    test_logger
    Boost::boost
    )

addtest(multi_node_test multi_node_test.cpp)
target_link_libraries(multi_node_test
    acceptance_fixture
    integration_framework
    )

addtest(restart_test restart_test.cpp)
target_link_libraries(restart_test
    acceptance_fixture
    integration_framework
    test_logger
    )
