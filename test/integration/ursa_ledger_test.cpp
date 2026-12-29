/**
 * SPDX-License-Identifier: Apache-2.0
 */
#include "backend/protobuf/query_responses/proto_query_response.hpp"
#include "cryptography/ed25519_ursa_impl/crypto_provider.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "integration/acceptance/instantiate_test_suite.hpp"

namespace {
  using namespace common_constants;
  using iroha::StorageType;
  using shared_model::interface::types::PublicKeyHexStringView;

  class UrsaLedger : public AcceptanceFixture,
                     public ::testing::WithParamInterface<StorageType> {};
  INSTANTIATE_TEST_SUITE_P_DifferentStorageTypes(UrsaLedger);

  TEST_P(UrsaLedger, CommitAndQueryWithUrsaPeerAndAccountKeys) {
    const auto key =
        shared_model::crypto::CryptoProviderEd25519Ursa::generateKeypair();
    integration_framework::IntegrationTestFramework itf(1, GetParam());
    itf.setInitialState(key)
        .sendTxAwait(
            complete(
                baseTx(kAdminId).createAccount(
                    kUser, kDomain, PublicKeyHexStringView{key.publicKey()}),
                key),
            CHECK_TXS_QUANTITY(1))
        .sendQuery(complete(baseQry(kAdminId).getAccount(kUserId), key),
                   [&](const auto &response) {
                     const auto &r = response.getTransport();
                     ASSERT_TRUE(r.has_account_response()) << r.DebugString();
                     EXPECT_EQ(r.account_response().account().account_id(),
                               kUserId);
                   });
  }
}  // namespace
