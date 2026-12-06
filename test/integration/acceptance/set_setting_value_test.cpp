/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <gtest/gtest.h>

#include "builders/protobuf/transaction.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "integration/acceptance/instantiate_test_suite.hpp"
#include "module/shared_model/cryptography/crypto_defaults.hpp"

using namespace integration_framework;
using namespace shared_model;
using namespace common_constants;

/**
 * SetSettingValue is only allowed inside the genesis block — the
 * Postgres executor rejects it for regular transactions and the
 * RocksDB executor must behave the same way.
 */
class SetSettingValueTest : public AcceptanceFixture,
                            public testing::WithParamInterface<
                                iroha::StorageType> {};

INSTANTIATE_TEST_SUITE_P_DifferentStorageTypes(SetSettingValueTest);

/**
 * @given an initialized node
 * @when a regular transaction tries to set a setting value
 * @then the transaction is rejected as stateful invalid
 */
TEST_P(SetSettingValueTest, SetSettingValueOutsideGenesisIsRejected) {
  const auto tx = complete(
      baseTx(kAdminId).setSettingValue("test_setting", "test_value"),
      kAdminKeypair);
  IntegrationTestFramework(1, GetParam())
      .setInitialState(kAdminKeypair)
      .sendTx(tx)
      .checkStatus(tx.hash(), CHECK_STATELESS_VALID)
      .checkStatus(tx.hash(), CHECK_ENOUGH_SIGNATURES)
      .checkStatus(tx.hash(), CHECK_STATEFUL_INVALID);
}
