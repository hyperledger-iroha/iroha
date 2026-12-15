/**
 * SPDX-License-Identifier: Apache-2.0
 */

#include <nlohmann/json.hpp>

#include "backend/protobuf/query_responses/proto_query_response.hpp"
#include "common/hexutils.hpp"
#include "common/std_format.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "integration/acceptance/instantiate_test_suite.hpp"

namespace {
  using namespace common_constants;
  using namespace shared_model::interface::types;
  using namespace std::string_literals;
  using integration_framework::IntegrationTestFramework;

  // solc 0.4.26 --optimize --bin
  // test/integration/acceptance/contracts/NativeCommands.sol
  const EvmCodeHexStringView kForwarder{
      "6080604052348015600f57600080fd5b50606a8061001e6000396000f3006080604052"
      "348015600f57600080fd5b50366000803760008036600073a6abc17819738299b3b2c1"
      "ce46d55c74f04e290c5af41515603c57600080fd5b0000a165627a7a723058202051"
      "b3f74ec021180778a780318b621b04819861c2c3f324872e45ff924c0dbb0029"};

  std::string stringCall(std::string selector,
                         std::initializer_list<std::string_view> args) {
    std::string tail;
    for (auto arg : args) {
      selector += std::format("{:064x}", 32 * args.size() + tail.size() / 2);
      tail += std::format("{:064x}", arg.size());
      tail += iroha::bytestringToHexstring(arg);
      tail.append(2 * ((32 - arg.size() % 32) % 32), '0');
    }
    return selector + tail;
  }

  class BurrowAccountDetail
      : public AcceptanceFixture,
        public ::testing::WithParamInterface<iroha::StorageType> {};

  INSTANTIATE_TEST_SUITE_P_DifferentStorageTypes(BurrowAccountDetail);

  TEST_P(BurrowAccountDetail, DeclaredLengthControlsSetAndCompareAndSet) {
    IntegrationTestFramework itf(1, GetParam());
    itf.setInitialState(kAdminKeypair);
    auto callEngine = [&](std::optional<EvmCalleeHexStringView> callee,
                          EvmCodeHexStringView input) {
      return complete(baseTx(kAdminId).callEngine(kAdminId, callee, input),
                      kAdminKeypair);
    };
    const auto deploy = callEngine(std::nullopt, kForwarder);
    itf.sendTxAwait(deploy, CHECK_TXS_QUANTITY(1));
    std::string address;
    itf.sendQuery(
        complete(baseQry(kAdminId).getEngineReceipts(deploy.hash().hex()),
                 kAdminKeypair),
        [&](const auto &response) {
          const auto &receipts = response.getTransport()
                                     .engine_receipts_response()
                                     .engine_receipts();
          ASSERT_EQ(receipts.size(), 1);
          address = receipts.Get(0).contract_address();
        });
    ASSERT_FALSE(address.empty());

    auto call = [&](const std::string &data, size_t expected_txs) {
      itf.sendTxAwait(callEngine(EvmCalleeHexStringView{address},
                                 EvmCodeHexStringView{data}),
                      [&](const auto &b) {
                        ASSERT_EQ(b->transactions().size(), expected_txs);
                      });
    };
    auto set = [&](std::string_view account, std::string_view value) {
      return stringCall("b7d66df7", {account, "key", value});
    };
    auto cas = [&](std::string_view old, std::string_view value) {
      return stringCall("da98f546", {kAdminId, "key", value, old, "true"});
    };
    auto checkValue = [&](const std::string &value) {
      auto checkJson = [&](const std::string &data) {
        EXPECT_EQ(nlohmann::json::parse(data).at(kAdminId).at("key"), value);
      };
      itf.sendQuery(
          complete(baseQry(kAdminId).getAccountDetail(1, kAdminId, "key"),
                   kAdminKeypair),
          [&](const auto &response) {
            const auto &r = response.getTransport();
            ASSERT_TRUE(r.has_account_detail_response()) << r.DebugString();
            checkJson(r.account_detail_response().detail());
          });
      itf.sendQuery(
          complete(baseQry(kAdminId).getAccount(kAdminId), kAdminKeypair),
          [&](const auto &response) {
            const auto &r = response.getTransport();
            ASSERT_TRUE(r.has_account_response()) << r.DebugString();
            checkJson(r.account_response().account().json_data());
          });
    };

    // Both strings occupy the same two ABI words with identical payload and
    // padding bytes. Only their length words distinguish them.
    const auto prefix = std::string(35, 'x');
    const auto with_nul = prefix + '\0';
    const auto replacement = "\0é\"\\u0000\0\0"s;
    ASSERT_NO_FATAL_FAILURE(call(set(kAdminId, prefix), 1));
    // A real NUL in an identifier is invalid, not padding to trim.
    ASSERT_NO_FATAL_FAILURE(call(set(kAdminId + '\0', "wrong"), 0));
    ASSERT_NO_FATAL_FAILURE(call(cas(with_nul, "wrong"), 0));
    ASSERT_NO_FATAL_FAILURE(checkValue(prefix));
    ASSERT_NO_FATAL_FAILURE(call(set(kAdminId, with_nul), 1));
    ASSERT_NO_FATAL_FAILURE(checkValue(with_nul));
    ASSERT_NO_FATAL_FAILURE(call(cas(prefix, "wrong"), 0));
    ASSERT_NO_FATAL_FAILURE(checkValue(with_nul));
    ASSERT_NO_FATAL_FAILURE(call(cas(with_nul, replacement), 1));
    ASSERT_NO_FATAL_FAILURE(checkValue(replacement));
    ASSERT_NO_FATAL_FAILURE(call(cas(replacement, ""), 1));
    ASSERT_NO_FATAL_FAILURE(checkValue(""));
  }
}  // namespace
