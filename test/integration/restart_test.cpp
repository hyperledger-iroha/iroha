/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <gtest/gtest.h>

#include <filesystem>

#include "backend/protobuf/query_responses/proto_query_response.hpp"
#include "builders/protobuf/transaction.hpp"
#include "common/files.hpp"
#include "common/visitor.hpp"
#include "framework/common_constants.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "framework/test_logger.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "interfaces/query_responses/account_response.hpp"
#include "module/shared_model/cryptography/crypto_defaults.hpp"

using namespace common_constants;
using namespace integration_framework;
using namespace shared_model;
using namespace std::chrono_literals;

class NodeRestartTest : public AcceptanceFixture {};

/**
 * @given a node that committed blocks and was then shut down
 * @when a new instance starts on the same storage
 * @then it recovers its state and serves queries for committed data
 */
TEST_F(NodeRestartTest, RestartedNodeRecoversCommittedState) {
  const auto wsv_path =
      (std::filesystem::temp_directory_path() / iroha::unique_path())
          .string();
  const auto store_path =
      (std::filesystem::temp_directory_path() / iroha::unique_path())
          .string();

  {
    // first run: fresh storage, commit an account creation
    IntegrationTestFramework itf(
        1,
        iroha::StorageType::kRocksDb,
        boost::none,
        iroha::StartupWsvDataPolicy::kDrop,
        false,
        false,
        boost::none,
        20000ms,
        20000ms,
        10000ms,
        getDefaultItfLogManager(),
        wsv_path,
        store_path);
    itf.setInitialState(kAdminKeypair)
        .sendTxAwait(
            makeUserWithPerms(interface::RolePermissionSet{}),
            [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
  }

  // second run: same storage, recover instead of re-initializing
  IntegrationTestFramework itf(
      1,
      iroha::StorageType::kRocksDb,
      boost::none,
      iroha::StartupWsvDataPolicy::kReuse,
      false,
      false,
      boost::none,
      20000ms,
      20000ms,
      10000ms,
      getDefaultItfLogManager(),
      wsv_path,
      store_path);
  itf.recoverState(kAdminKeypair);

  // the account committed before the restart must be queryable
  const auto account_query =
      complete(baseQry(kAdminId).getAccount(kUserId), kAdminKeypair);
  bool found = false;
  itf.sendQuery(account_query, [&](const auto &general_response) {
    found = iroha::get_wrapped<interface::AccountResponse>(
                &general_response.get())
            != nullptr;
  });
  ASSERT_TRUE(found) << "restarted node did not recover account " << kUserId;

  std::filesystem::remove_all(wsv_path);
  std::filesystem::remove_all(store_path);
}
