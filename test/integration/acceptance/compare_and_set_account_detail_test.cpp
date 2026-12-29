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

using shared_model::interface::types::PublicKeyHexStringView;
using iroha::StorageType;

class CompareAndSetAccountDetailTest
    : public AcceptanceFixture,
      public testing::WithParamInterface<iroha::StorageType> {
 public:
  // Both executors require a detail-read permission plus write
  // permission (kSetDetail role / kSetMyAccountDetail grantable /
  // self-target) — grant both to keep the test storage-agnostic.
  auto makeUserWithPerms(const interface::RolePermissionSet &perms = {
                             interface::permissions::Role::kSetDetail,
                             interface::permissions::Role::kGetMyAccDetail}) {
    return AcceptanceFixture::makeUserWithPerms(perms);
  }

  auto casTx(const interface::types::AccountIdType &account_id,
             const interface::types::AccountDetailKeyType &key,
             const interface::types::AccountDetailValueType &value,
             const std::optional<interface::types::AccountDetailValueType>
                 &old_value,
             bool check_empty) {
    return baseTx().compareAndSetAccountDetail(
        account_id, key, value, old_value, check_empty);
  }

  auto setDetailTx(const interface::types::AccountIdType &account_id,
                   const interface::types::AccountDetailKeyType &key,
                   const interface::types::AccountDetailValueType &value) {
    return baseTx().setAccountDetail(account_id, key, value);
  }
};

INSTANTIATE_TEST_SUITE_P_DifferentStorageTypes(CompareAndSetAccountDetailTest);

/**
 * @given a user with detail permissions and an account detail already set
 * @when a CompareAndSetAccountDetail command arrives with the matching
 *       old value
 * @then the transaction is committed
 */
TEST_P(CompareAndSetAccountDetailTest, MatchingOldValueCommits) {
  const auto kKey = "cas_key";
  const auto kOldValue = "old";
  const auto kNewValue = "new";
  IntegrationTestFramework(1, GetParam())
      .setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock()
      .sendTxAwait(
          complete(setDetailTx(kUserId, kKey, kOldValue)),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); })
      .sendTxAwait(
          complete(casTx(kUserId, kKey, kNewValue, kOldValue, false)),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
}

/**
 * @given a user with detail permissions and an account detail already set
 * @when a CompareAndSetAccountDetail command arrives with a wrong old value
 * @then the transaction fails stateful validation
 */
TEST_P(CompareAndSetAccountDetailTest, WrongOldValueRejected) {
  const auto kKey = "cas_key";
  const auto kOldValue = "old";
  const auto kWrongValue = "wrong";
  const auto kNewValue = "new";
  IntegrationTestFramework itf(1, GetParam());
  itf.setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock()
      .sendTxAwait(
          complete(setDetailTx(kUserId, kKey, kOldValue)),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
  auto invalid_tx =
      complete(casTx(kUserId, kKey, kNewValue, kWrongValue, false));
  itf.sendTx(invalid_tx)
      .checkStatus(invalid_tx.hash(), CHECK_STATELESS_VALID)
      .checkStatus(invalid_tx.hash(), CHECK_ENOUGH_SIGNATURES)
      .checkStatus(invalid_tx.hash(), CHECK_STATEFUL_INVALID);
}

/**
 * @given a user with detail permissions
 * @when a CompareAndSetAccountDetail command targets a non-existent key
 *       with check_empty and no expected old value
 * @then the transaction is committed
 */
TEST_P(CompareAndSetAccountDetailTest, EmptyKeyWithCheckEmptyCommits) {
  const auto kKey = "cas_empty_key";
  const auto kNewValue = "new";
  IntegrationTestFramework(1, GetParam())
      .setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock()
      .sendTxAwait(
          complete(casTx(kUserId, kKey, kNewValue, std::nullopt, true)),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
}

/**
 * @given a user without detail permissions
 * @when a CompareAndSetAccountDetail command is submitted
 * @then the transaction fails stateful validation
 */
TEST_P(CompareAndSetAccountDetailTest, NoPermissionRejected) {
  const auto kKey = "cas_key";
  const auto kNewValue = "new";
  IntegrationTestFramework itf(1, GetParam());
  itf.setInitialState(kAdminKeypair)
      // user with only account-query permission
      .sendTx(makeUserWithPerms({interface::permissions::Role::kGetMyAccount}))
      .skipProposal()
      .skipBlock();
  auto invalid_tx =
      complete(casTx(kUserId, kKey, kNewValue, std::nullopt, true));
  itf.sendTx(invalid_tx)
      .checkStatus(invalid_tx.hash(), CHECK_STATELESS_VALID)
      .checkStatus(invalid_tx.hash(), CHECK_ENOUGH_SIGNATURES)
      .checkStatus(invalid_tx.hash(), CHECK_STATEFUL_INVALID);
}
