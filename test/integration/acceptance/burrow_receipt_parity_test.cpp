/**
 * SPDX-License-Identifier: Apache-2.0
 */

#include <array>
#include <boost/algorithm/string/case_conv.hpp>
#include <nlohmann/json.hpp>

#include "ametsuchi/mutable_storage.hpp"
#include "ametsuchi/storage.hpp"
#include "backend/protobuf/query_responses/proto_query_response.hpp"
#include "common/hexutils.hpp"
#include "common/std_format.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "framework/integration_framework/iroha_instance.hpp"
#include "framework/integration_framework/test_irohad.hpp"
#include "framework/result_gtest_checkers.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "module/shared_model/builders/protobuf/block.hpp"

namespace {
  using namespace common_constants;
  using namespace shared_model::interface::types;
  using integration_framework::IntegrationTestFramework;
  using shared_model::interface::permissions::Role;

  // solc 0.4.26 --optimize --bin
  // test/integration/acceptance/contracts/ReceiptProbe.sol
  const EvmCodeHexStringView kProbe{
      "608060405234801561001057600080fd5b5060af8061001f6000396000f30060806040"
      "52348015600f57600080fd5b50600136141560415760003560001a8060005360aa60bb"
      "60016000a26001810160005360bb60aa60016000a260016000f35b3660008037600080"
      "36600073a6abc17819738299b3b2c1ce46d55c74f04e290c5af4151560735760ff6000"
      "5360016000f35b3d6000803e600051805160208201f300a165627a7a7230582096b11c"
      "6692188aec73d9617f8b39b8b7774fd0fe834494acadc0bd67049dd9be0029"};

  struct Reader {
    std::string name;
    std::string domain;
    shared_model::interface::RolePermissionSet permissions;
    bool allowed;
  };

  class BurrowReceiptParity : public AcceptanceFixture {
   protected:
    void readReceipt(IntegrationTestFramework &itf,
                     const shared_model::proto::Transaction &tx,
                     iroha::protocol::EngineReceipt &receipt) {
      // Admin observes the outer transaction, not the inner native query.
      itf.sendQuery(
          complete(baseQry(kAdminId).getEngineReceipts(tx.hash().hex()),
                   kAdminKeypair),
          [&](const auto &response) {
            const auto &r = response.getTransport();
            ASSERT_TRUE(r.has_engine_receipts_response()) << r.DebugString();
            const auto &receipts =
                r.engine_receipts_response().engine_receipts();
            ASSERT_EQ(receipts.size(), 1);
            receipt = receipts.Get(0);
          });
    }
  };

  TEST_F(BurrowReceiptParity, NativeReturnsIdenticalNulBearingAccountDetails) {
    using namespace std::string_literals;
    // jsonb orders shorter keys first; lexicographic order puts "alpha"
    // before "z" and the longer admin ID before the shorter user ID.
    const auto setup = complete(
        createUserWithPerms(
            kUser,
            PublicKeyHexStringView{kUserKeypair.publicKey()},
            kRole,
            {Role::kCallEngine, Role::kGetMyAccount, Role::kGetMyAccDetail})
            .setAccountDetail(kUserId, "z", R"(\u0041\/\"\\u0000)")
            .setAccountDetail(kUserId, "alpha", "N\0é\"\\u0000"s),
        kAdminKeypair);
    const auto deploy =
        complete(baseTx()
                     .setAccountDetail(kUserId, "own", "$iroha_nul_hex")
                     .callEngine(kUserId, std::nullopt, kProbe));
    const std::string expected_details =
        R"({"admin@domain":{"alpha":"N\u0000é\"\\u0000","z":"A/\"\\u0000"},)"
        R"("user@domain":{"own":"$iroha_nul_hex"}})";
    const auto get_account = std::format("4518f6b3{:064x}{:064x}{:0<64}",
                                         32,
                                         kUserId.size(),
                                         iroha::bytestringToHexstring(kUserId));
    const auto get_detail = "5bdb3a41"s;
    std::optional<std::string> reference_account;
    for (const auto backend :
         {iroha::StorageType::kPostgres, iroha::StorageType::kRocksDb}) {
      SCOPED_TRACE(backend == iroha::StorageType::kPostgres ? "PostgreSQL"
                                                            : "RocksDB");
      IntegrationTestFramework itf(1, backend);
      itf.setInitialState(kAdminKeypair)
          .sendTxAwait(setup, CHECK_TXS_QUANTITY(1))
          .sendTxAwait(deploy, CHECK_TXS_QUANTITY(1));
      iroha::protocol::EngineReceipt deployment;
      ASSERT_NO_FATAL_FAILURE(readReceipt(itf, deploy, deployment));
      ASSERT_FALSE(deployment.contract_address().empty());
      const EvmCalleeHexStringView callee{deployment.contract_address()};

      // ReceiptProbe returns the native string bytes, not a parsed JSON value.
      for (const auto &input : {get_detail, get_account}) {
        SCOPED_TRACE(input == get_account ? "getAccount" : "getAccountDetail");
        const auto tx = complete(
            baseTx().callEngine(kUserId, callee, EvmCodeHexStringView{input}));
        itf.sendTxAwait(tx, CHECK_TXS_QUANTITY(1));
        iroha::protocol::EngineReceipt receipt;
        ASSERT_NO_FATAL_FAILURE(readReceipt(itf, tx, receipt));
        ASSERT_TRUE(receipt.has_call_result());
        const auto bytes =
            iroha::hexstringToBytestring(receipt.call_result().result_data());
        ASSERT_TRUE(bytes);
        if (input == get_account) {
          EXPECT_EQ(nlohmann::json::parse(*bytes).at("json_data"),
                    expected_details);
          if (reference_account) {
            EXPECT_EQ(*bytes, *reference_account);
          } else {
            reference_account = *bytes;
          }
        } else {
          EXPECT_EQ(*bytes, expected_details);
        }
      }
    }
  }

  TEST_F(BurrowReceiptParity, NativeReadsPreviousBlockBeforeBatchCommit) {
    const auto deploy =
        complete(baseTx(kAdminId).callEngine(kAdminId, std::nullopt, kProbe),
                 kAdminKeypair);
    const auto logged_time = getUniqueTime();
    const auto read_time = getUniqueTime();
    std::optional<std::string> reference;
    for (const auto backend :
         {iroha::StorageType::kPostgres, iroha::StorageType::kRocksDb}) {
      SCOPED_TRACE(backend == iroha::StorageType::kPostgres ? "PostgreSQL"
                                                            : "RocksDB");
      IntegrationTestFramework itf(1, backend);
      itf.setInitialState(kAdminKeypair)
          .sendTxAwait(deploy, CHECK_TXS_QUANTITY(1));
      iroha::protocol::EngineReceipt deployment;
      ASSERT_NO_FATAL_FAILURE(readReceipt(itf, deploy, deployment));
      ASSERT_FALSE(deployment.contract_address().empty());
      const EvmCalleeHexStringView callee{deployment.contract_address()};
      const auto logged =
          complete(baseTx(kAdminId).createdTime(logged_time).callEngine(
                       kAdminId, callee, EvmCodeHexStringView{"20"}),
                   kAdminKeypair);
      const auto input =
          std::format("e46a016a{:064x}{:064x}{}",
                      32,
                      64,
                      iroha::bytestringToHexstring(logged.hash().hex()));
      const auto read =
          complete(baseTx(kAdminId).createdTime(read_time).callEngine(
                       kAdminId, callee, EvmCodeHexStringView{input}),
                   kAdminKeypair);

      auto storage = itf.getIrohaInstance().getTestIrohad()->getStorage();
      auto executor = storage->createCommandExecutor();
      IROHA_ASSERT_RESULT_VALUE(executor);
      auto batch =
          storage->createMutableStorage(std::move(executor).assumeValue());
      IROHA_ASSERT_RESULT_VALUE(batch);
      auto &staged = batch.assumeValue();
      for (const auto &tx : {logged, read}) {
        const auto tip = staged->getTopBlockInfo().value();
        const auto block = shared_model::proto::BlockBuilder()
                               .transactions(std::array{tx})
                               .prevHash(tip.top_hash)
                               .height(tip.height + 1)
                               .createdTime(getUniqueTime())
                               .build()
                               .signAndAddSignature(kAdminKeypair)
                               .finish();
        ASSERT_TRUE(staged->apply(clone(block)));
      }
      IROHA_ASSERT_RESULT_VALUE(storage->commit(std::move(staged)));

      iroha::protocol::EngineReceipt outer;
      ASSERT_NO_FATAL_FAILURE(readReceipt(itf, read, outer));
      const auto bytes =
          iroha::hexstringToBytestring(outer.call_result().result_data());
      ASSERT_TRUE(bytes);
      if (!reference) {
        const auto receipts = nlohmann::json::parse(*bytes);
        ASSERT_EQ(receipts.size(), 1);
        EXPECT_EQ(receipts.at(0).at("caller"), kAdminId);
        ASSERT_EQ(receipts.at(0).at("logs").size(), 2);
        reference = *bytes;
      } else {
        EXPECT_EQ(*bytes, *reference);
      }
    }
  }

  void checkOrderedReceipts(const std::string &bytes,
                            const std::string &callee) {
    const auto receipts = nlohmann::json::parse(bytes);
    ASSERT_TRUE(receipts.is_array());
    ASSERT_EQ(receipts.size(), 3);
    const auto address = boost::algorithm::to_lower_copy(callee);
    const auto a = std::format("{:064x}", 0xaa);
    const auto b = std::format("{:064x}", 0xbb);
    for (size_t i = 0; i < 2; ++i) {
      const auto &entry = receipts.at(i);
      EXPECT_EQ(entry.at("command_index"), i == 0 ? 2 : 10);
      EXPECT_EQ(entry.at("caller"), i == 0 ? kUserId : "other@" + kDomain);
      const auto &call = entry.at("ResultOrContractAddress").at("CallResult");
      EXPECT_EQ(call.at("callee"), callee);
      EXPECT_EQ(call.at("result_data"), i == 0 ? "21" : "11");
      const auto &logs = entry.at("logs");
      ASSERT_EQ(logs.size(), 2);
      EXPECT_EQ(logs[0].at("address"), address);
      EXPECT_EQ(logs[1].at("address"), address);
      EXPECT_EQ(logs[0].at("topics"), nlohmann::json::array({b, a}));
      EXPECT_EQ(logs[1].at("topics"), nlohmann::json::array({a, b}));
      EXPECT_EQ(logs[0].at("data"), i == 0 ? "20" : "10");
      EXPECT_EQ(logs[1].at("data"), i == 0 ? "21" : "11");
    }
    const auto &deployment = receipts.at(2);
    EXPECT_EQ(deployment.at("command_index"), 11);
    EXPECT_EQ(deployment.at("caller"), kUserId);
    const auto deployed = deployment.at("ResultOrContractAddress")
                              .at("ContractAddress")
                              .get<std::string>();
    EXPECT_EQ(deployed.size(), 40);
    EXPECT_NE(deployed, callee);
  }

  TEST_F(BurrowReceiptParity,
         NativeReturnsIdenticalOrderedBytesAndEnforcesScope) {
    const Reader readers[] = {
        {kUser,
         kDomain,
         {Role::kCallEngine,
          Role::kGetMyEngineReceipts,
          Role::kAddAssetQty,
          Role::kTransfer},
         true},
        {"other",
         kDomain,
         {Role::kCallEngine,
          Role::kGetMyEngineReceipts,
          Role::kReceive,
          Role::kGrantCallEngineOnMyBehalf},
         false},
        {"local",
         kDomain,
         {Role::kCallEngine, Role::kGetDomainEngineReceipts},
         true},
        {"remote",
         kSecondDomain,
         {Role::kCallEngine, Role::kGetDomainEngineReceipts},
         false},
        {"global",
         kSecondDomain,
         {Role::kCallEngine, Role::kGetAllEngineReceipts},
         true},
        {"root", kSecondDomain, {Role::kRoot}, true},
        {"norole", kDomain, {Role::kCallEngine}, false},
    };
    auto setup = baseTx(kAdminId).createDomain(kSecondDomain, kDefaultRole);
    for (const auto &r : readers) {
      setup =
          setup.createRole(r.name, r.permissions)
              .createAccount(r.name,
                             r.domain,
                             PublicKeyHexStringView{kUserKeypair.publicKey()})
              .appendRole(r.name + "@" + r.domain, r.name);
    }
    const auto users = complete(setup, kAdminKeypair);
    const auto grant =
        complete(baseTx("other@" + kDomain)
                     .grantPermission(kUserId,
                                      shared_model::interface::permissions::
                                          Grantable::kCallEngineOnMyBehalf));
    const auto deploy =
        complete(baseTx().callEngine(kUserId, std::nullopt, kProbe));
    const auto target_time = getUniqueTime();
    std::optional<std::string> reference_bytes;

    for (const auto storage :
         {iroha::StorageType::kPostgres, iroha::StorageType::kRocksDb}) {
      SCOPED_TRACE(storage == iroha::StorageType::kPostgres ? "PostgreSQL"
                                                            : "RocksDB");
      IntegrationTestFramework itf(1, storage);
      itf.setInitialState(kAdminKeypair)
          .sendTxAwait(users, CHECK_TXS_QUANTITY(1))
          .sendTxAwait(grant, CHECK_TXS_QUANTITY(1))
          .sendTxAwait(deploy, CHECK_TXS_QUANTITY(1));
      iroha::protocol::EngineReceipt deployment;
      ASSERT_NO_FATAL_FAILURE(readReceipt(itf, deploy, deployment));
      const auto &address = deployment.contract_address();
      ASSERT_FALSE(address.empty());
      const EvmCalleeHexStringView callee{address};

      // Indices 2 and 10 distinguish numeric ordering from storage key
      // ordering.
      // The recipient is also in the history index, but is not the creator
      // and must not see the receipts with only the "my receipts" permission.
      auto target = baseTx().createdTime(target_time)
                        .addAssetQuantity(kAssetId, "1")
                        .transferAsset(kUserId, "other@" + kDomain, kAssetId, "", "1");
      for (int i = 2; i <= 10; ++i) {
        target = (i == 2 || i == 10)
            ? target.callEngine(i == 2 ? kUserId : "other@" + kDomain,
                                callee,
                                EvmCodeHexStringView{i == 2 ? "20" : "10"})
            : target.setAccountDetail(kUserId, "marker", std::to_string(i));
      }
      const auto logged =
          complete(target.callEngine(kUserId, std::nullopt, kProbe));
      itf.sendTxAwait(logged, CHECK_TXS_QUANTITY(1));
      // ABI: getEngineReceipts(string), offset, length, 64 ASCII hash digits.
      const auto input =
          std::format("e46a016a{:064x}{:064x}{}",
                      32,
                      64,
                      iroha::bytestringToHexstring(logged.hash().hex()));

      for (const auto &r : readers) {
        const auto id = r.name + "@" + r.domain;
        SCOPED_TRACE(id);
        const auto read = complete(
            baseTx(id).callEngine(id, callee, EvmCodeHexStringView{input}));
        itf.sendTxAwait(read, CHECK_TXS_QUANTITY(1));
        iroha::protocol::EngineReceipt result;
        ASSERT_NO_FATAL_FAILURE(readReceipt(itf, read, result));
        ASSERT_TRUE(result.has_call_result());
        const auto &data = result.call_result().result_data();
        if (!r.allowed) {
          EXPECT_EQ(data, "ff");
          continue;
        }
        const auto bytes = iroha::hexstringToBytestring(data);
        ASSERT_TRUE(bytes);
        if (!reference_bytes) {
          ASSERT_NO_FATAL_FAILURE(checkOrderedReceipts(*bytes, address));
          reference_bytes = *bytes;
        } else {
          EXPECT_EQ(*bytes, *reference_bytes);
        }
      }
    }
  }
}  // namespace
