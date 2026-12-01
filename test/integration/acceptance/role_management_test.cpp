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

class RoleManagementTest : public AcceptanceFixture,
                 public testing::WithParamInterface<iroha::StorageType> {
 public:
  auto makeUserWithPerms(const interface::RolePermissionSet &perms = {
                             interface::permissions::Role::kSetDetail}) {
    return AcceptanceFixture::makeUserWithPerms(perms);
  }

  // Role-management commands are issued by the admin account.
  auto appendRoleTx(const interface::types::AccountIdType &account_id,
                    const interface::types::RoleIdType &role_name) {
    return baseTx(kAdminId).appendRole(account_id, role_name);
  }

  auto detachRoleTx(const interface::types::AccountIdType &account_id,
                    const interface::types::RoleIdType &role_name) {
    return baseTx(kAdminId).detachRole(account_id, role_name);
  }

  auto createRoleTx(const interface::types::RoleIdType &role_name,
                    const interface::RolePermissionSet &perms) {
    return baseTx(kAdminId).createRole(role_name, perms);
  }
};

INSTANTIATE_TEST_SUITE_P_DifferentStorageTypes(RoleManagementTest);

/**
 * @given an admin and an existing role
 * @when AppendRole assigns the role to a user
 * @then the transaction is committed
 */
TEST_P(RoleManagementTest, AppendRoleCommits) {
  const auto kRole = "appended_role";
  const auto kPerms = interface::RolePermissionSet{
      interface::permissions::Role::kSetDetail};
  IntegrationTestFramework(1, GetParam())
      .setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock()
      .sendTxAwait(
          complete(createRoleTx(kRole, kPerms), kAdminKeypair),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); })
      .sendTxAwait(
          complete(appendRoleTx(kUserId, kRole), kAdminKeypair),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
}

/**
 * @given an admin, a role assigned to a user, and the role removed again
 * @when DetachRole removes the role from the user
 * @then the transaction is committed
 */
TEST_P(RoleManagementTest, DetachRoleCommits) {
  const auto kRole = "detached_role";
  const auto kPerms = interface::RolePermissionSet{
      interface::permissions::Role::kSetDetail};
  IntegrationTestFramework(1, GetParam())
      .setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock()
      .sendTxAwait(
          complete(createRoleTx(kRole, kPerms), kAdminKeypair),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); })
      .sendTxAwait(
          complete(appendRoleTx(kUserId, kRole), kAdminKeypair),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); })
      .sendTxAwait(
          complete(detachRoleTx(kUserId, kRole), kAdminKeypair),
          [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
}

/**
 * @given a regular user without role-management permissions
 * @when AppendRole is submitted by that user
 * @then the transaction fails stateful validation
 */
TEST_P(RoleManagementTest, AppendRoleWithoutPermissionRejected) {
  const auto kRole = "some_role";
  IntegrationTestFramework itf(1, GetParam());
  itf.setInitialState(kAdminKeypair)
      .sendTx(makeUserWithPerms())
      .skipProposal()
      .skipBlock();
  // user-signed tx (complete() uses kUserKeypair) targeting admin account
  auto invalid_tx = complete(baseTx(kUserId).appendRole(kAdminId, kRole));
  itf.sendTx(invalid_tx)
      .checkStatus(invalid_tx.hash(), CHECK_STATELESS_VALID)
      .checkStatus(invalid_tx.hash(), CHECK_ENOUGH_SIGNATURES)
      .checkStatus(invalid_tx.hash(), CHECK_STATEFUL_INVALID);
}
