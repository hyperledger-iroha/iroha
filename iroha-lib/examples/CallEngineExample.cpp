/// @file CallEngineExample.cpp
/// @brief End-to-end Burrow (EVM) example: grants the user account the
/// can_call_engine role permission, deploys a minimal Solidity contract
/// through a CallEngine command, calls its setter and getter, and reads
/// the getter result back via the GetEngineReceipts query.
///
/// Requires an Iroha node built with Burrow support (USE_BURROW=ON).
/// Connection settings come from environment variables (see common.hpp):
/// IROHA_HOST_ADDR, IROHA_PORT, ADMIN_ACCOUNT_ID, ADMIN_PRIVATE_KEY.

#include <iostream>

#include "call_engine_contract.h"
#include "scenario.hpp"


namespace {

// Creation bytecode of contracts/CallEngineDemo.sol, compiled at build
// time by solc when available (see examples/CMakeLists.txt) or taken
// from the checked-in contracts/CallEngineDemo.hex fallback otherwise.
const std::string& contractCode()
{
    static const std::string code = kCallEngineContractCode;
    return code;
}

// setA(uint256) selector 0xee919d50 + arg 42, getA() selector 0xd46300fd
const std::string kSetA42 =
    "ee919d50"
    "000000000000000000000000000000000000000000000000000000000000002a";
const std::string kGetA = "d46300fd";

constexpr uint64_t kExpectedValue = 42;

std::string engineReceiptsSummary(const QueryResponse& response)
{
    if (response.has_error_response()) {
        return "error: " + response.error_response().message();
    }
    if (!response.has_engine_receipts_response()) {
        return "unexpected response type";
    }
    std::string out;
    for (const auto& receipt :
         response.engine_receipts_response().engine_receipts()) {
        if (receipt.has_contract_address()) {
            out += "deploy -> contract_address=" + receipt.contract_address();
        } else if (receipt.has_call_result()) {
            out += "call -> callee=" + receipt.call_result().callee()
                + ", result_data=" + receipt.call_result().result_data();
        }
    }
    return out;
}

}  // namespace


int main()
{
    try {
        iroha_example::Scenario scenario;
        scenario.init();

        const auto user_id = scenario.userAccountId();
        const auto admin_id = scenario.config.admin_account_id;

        // Domain + user account + role granting engine permissions.
        auto setup_tx = iroha_example::makeTx(admin_id, scenario.admin_keypair)
                .createDomain(scenario.user_domain, "user")
                .createAccount(scenario.user_account_name,
                               scenario.user_domain,
                               scenario.user_keypair.pubkey.to_hexstring())
                .createRole("engine_user",
                            {RolePermission::can_call_engine,
                             RolePermission::can_get_my_engine_receipts})
                .appendRole(user_id, "engine_user")
                .signAndAddSignature();
        iroha_example::sendTransactionAndPrintStatus(*scenario.client, setup_tx);

        // 1. Deploy the contract (no callee => creation).
        auto deploy_tx = iroha_example::makeTx(user_id, scenario.user_keypair)
                .callEngine(user_id, std::nullopt, contractCode())
                .signAndAddSignature();
        const auto deploy_hash = getTransactionHash(deploy_tx);
        iroha_example::sendTransactionAndPrintStatus(*scenario.client, deploy_tx);

        // 2. Read the deployed contract address from the deploy receipt.
        auto deploy_receipts_query =
                iroha_lib::Query(scenario.user_keypair,
                                 iroha_example::nextQueryCounter(),
                                 user_id)
                .getEngineReceipts(deploy_hash)
                .signAndAddSignature();
        auto deploy_response = scenario.client->send(deploy_receipts_query);
        iroha_example::printErrorIfAny(deploy_response, "GetEngineReceipts(deploy)");
        std::cout << "Deploy receipts: "
                  << engineReceiptsSummary(deploy_response) << std::endl;

        std::string contract_address;
        for (const auto& receipt :
             deploy_response.engine_receipts_response().engine_receipts()) {
            if (receipt.has_contract_address()) {
                contract_address = receipt.contract_address();
            }
        }
        if (contract_address.empty()) {
            throw std::runtime_error("deploy receipt has no contract address");
        }
        std::cout << "Deployed contract at " << contract_address << std::endl;

        // 3. Call setA(42).
        auto set_tx = iroha_example::makeTx(user_id, scenario.user_keypair)
                .callEngine(user_id, contract_address, kSetA42)
                .signAndAddSignature();
        const auto set_hash = getTransactionHash(set_tx);
        iroha_example::sendTransactionAndPrintStatus(*scenario.client, set_tx);

        // 4. Call getA() and verify the stored value via receipts.
        auto get_tx = iroha_example::makeTx(user_id, scenario.user_keypair)
                .callEngine(user_id, contract_address, kGetA)
                .signAndAddSignature();
        const auto get_hash = getTransactionHash(get_tx);
        iroha_example::sendTransactionAndPrintStatus(*scenario.client, get_tx);

        auto get_receipts_query =
                iroha_lib::Query(scenario.user_keypair,
                                 iroha_example::nextQueryCounter(),
                                 user_id)
                .getEngineReceipts(get_hash)
                .signAndAddSignature();
        auto get_response = scenario.client->send(get_receipts_query);
        iroha_example::printErrorIfAny(get_response, "GetEngineReceipts(getA)");
        std::cout << "getA receipts: "
                  << engineReceiptsSummary(get_response) << std::endl;

        bool verified = false;
        for (const auto& receipt :
             get_response.engine_receipts_response().engine_receipts()) {
            if (!receipt.has_call_result()) {
                continue;
            }
            const auto& data = receipt.call_result().result_data();
            // result_data is ABI-encoded uint256: last byte holds the value.
            if (data.size() >= 2
                    && std::stoull(data.substr(data.size() - 2), nullptr, 16)
                            == kExpectedValue) {
                verified = true;
            }
        }
        if (!verified) {
            throw std::runtime_error(
                    "getA() did not return the expected value 42");
        }
        std::cout << "Contract state verified: getA() == 42" << std::endl;
    } catch (const std::exception& e) {
        std::cerr << "Example failed: " << e.what() << std::endl;
        return 1;
    }
    return 0;
}
