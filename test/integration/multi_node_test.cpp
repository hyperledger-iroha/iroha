/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <gtest/gtest.h>

#include <chrono>
#include <memory>
#include <thread>
#include <vector>

#include "backend/protobuf/block.hpp"
#include "backend/protobuf/query_responses/proto_query_response.hpp"
#include "builders/protobuf/transaction.hpp"
#include "common/visitor.hpp"
#include "datetime/time.hpp"
#include "framework/common_constants.hpp"
#include "framework/crypto_literals.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "integration/acceptance/acceptance_fixture.hpp"
#include "interfaces/query_responses/account_response.hpp"
#include "module/shared_model/builders/protobuf/block.hpp"
#include "module/shared_model/cryptography/crypto_defaults.hpp"

using namespace common_constants;
using namespace integration_framework;
using namespace shared_model;
using namespace std::chrono_literals;

namespace {

/// Consensus participant: gRPC address plus the keypair the node uses
/// as its peer identity (passed to setInitialState).
struct PeerSpec {
  std::string address;
  const crypto::Keypair &keypair;
};

/**
 * Builds a genesis block shared by all nodes: admin account on node1's
 * keypair (kAdminKeypair) plus every peer in the peer list. With N peers
 * the BFT quorum is floor(2N/3)+1 votes, so the peer count directly
 * determines fault tolerance.
 */
shared_model::proto::Block makeGenesis(const std::vector<PeerSpec> &peers) {
  interface::RolePermissionSet all_perms{};
  for (size_t i = 0; i < all_perms.size(); ++i) {
    all_perms.set(static_cast<interface::permissions::Role>(i));
  }

  auto builder = proto::TransactionBuilder()
                     .creatorAccountId(kAdminId)
                     .createdTime(iroha::time::now())
                     .createRole(kAdminRole, all_perms)
                     .createRole(kDefaultRole, {})
                     .createDomain(kDomain, kDefaultRole)
                     .createAccount(
                         kAdminName,
                         kDomain,
                         interface::types::PublicKeyHexStringView{
                             kAdminKeypair.publicKey()})
                     .detachRole(kAdminId, kDefaultRole)
                     .appendRole(kAdminId, kAdminRole)
                     .createAsset(kAssetName, kDomain, 1)
                     .quorum(1);
  for (const auto &peer : peers) {
    builder = builder.addPeer(
        peer.address,
        interface::types::PublicKeyHexStringView{peer.keypair.publicKey()});
  }

  auto genesis_tx =
      builder.build().signAndAddSignature(kAdminKeypair).finish();

  return proto::BlockBuilder()
      .transactions(std::vector<proto::Transaction>{genesis_tx})
      .height(1)
      .prevHash(
          shared_model::crypto::DefaultHashProvider::makeHash(crypto::Blob("")))
      .createdTime(iroha::time::now())
      .build()
      .signAndAddSignature(kAdminKeypair)
      .finish();
}

/// Spin up `count` real nodes. Node 0 uses kAdminKeypair (also the admin
/// account key); the rest get fresh keypairs as peer identities.
std::vector<std::unique_ptr<IntegrationTestFramework>> makeNodes(
    size_t count, std::vector<crypto::Keypair> &extra_keys) {
  std::vector<std::unique_ptr<IntegrationTestFramework>> nodes;
  nodes.reserve(count);
  for (size_t i = 0; i < count; ++i) {
    nodes.push_back(std::make_unique<IntegrationTestFramework>(
        1, iroha::StorageType::kRocksDb));
  }
  extra_keys.reserve(count - 1);
  for (size_t i = 1; i < count; ++i) {
    extra_keys.push_back(
        crypto::DefaultCryptoAlgorithmType::generateKeypair());
  }
  return nodes;
}

std::vector<PeerSpec> peerSpecs(
    const std::vector<std::unique_ptr<IntegrationTestFramework>> &nodes,
    const std::vector<crypto::Keypair> &extra_keys) {
  std::vector<PeerSpec> specs;
  specs.push_back({nodes[0]->getAddress(), kAdminKeypair});
  for (size_t i = 1; i < nodes.size(); ++i) {
    specs.push_back({nodes[i]->getAddress(), extra_keys[i - 1]});
  }
  return specs;
}

void initNodes(
    std::vector<std::unique_ptr<IntegrationTestFramework>> &nodes,
    const std::vector<crypto::Keypair> &extra_keys,
    const shared_model::interface::Block &genesis) {
  nodes[0]->setInitialState(kAdminKeypair, genesis);
  for (size_t i = 1; i < nodes.size(); ++i) {
    nodes[i]->setInitialState(extra_keys[i - 1], genesis);
  }
}

/// Start a previously constructed (but not yet initialized) node —
/// used for late joiners that must sync blocks committed while they
/// were down. Equivalent to setInitialState, but callable on demand.
void startNode(std::unique_ptr<IntegrationTestFramework> &node,
               const crypto::Keypair &keypair,
               const shared_model::interface::Block &genesis) {
  node->initPipeline(keypair);
  node->setGenesisBlock(genesis);
  node->subscribeQueuesAndRun();
}

}  // namespace

class MultiNodeTest : public AcceptanceFixture {
 public:
  /// Poll `node` until the account query returns AccountResponse.
  bool waitForAccount(IntegrationTestFramework &node,
                      const std::string &account_id = kUserId,
                      uint64_t timeout_ms = 20000) {
    const auto deadline = std::chrono::steady_clock::now()
                          + std::chrono::milliseconds(timeout_ms);
    while (std::chrono::steady_clock::now() < deadline) {
      // rebuild the query each poll so its hash differs and it does not
      // hit the torii query cache
      const auto account_query = complete(
          baseQry(kAdminId).getAccount(account_id), kAdminKeypair);
      try {
        bool found = false;
        node.sendQuery(account_query, [&](const auto &general_response) {
          found = iroha::get_wrapped<interface::AccountResponse>(
                      &general_response.get())
                  != nullptr;
        });
        if (found) {
          return true;
        }
      } catch (...) {
        // node may not be ready yet - keep polling
      }
      std::this_thread::sleep_for(50ms);
    }
    return false;
  }
};

/**
 * @given two real Iroha instances peered via a shared genesis block
 * @when a transaction is committed on node1
 * @then node2 replicates the state and serves queries for it
 */
TEST_F(MultiNodeTest, StateReplicationBetweenRealNodes) {
  // RocksDb only: each node is fully self-contained; running multiple
  // Postgres-backed instances would need multiple databases.
  std::vector<crypto::Keypair> extra_keys;
  auto nodes = makeNodes(2, extra_keys);
  const auto genesis = makeGenesis(peerSpecs(nodes, extra_keys));
  initNodes(nodes, extra_keys, genesis);

  // user creation tx committed through 2-node consensus on node1
  nodes[0]->sendTxAwait(makeUserWithPerms({}),
                        [](auto &block) {
                          ASSERT_EQ(block->transactions().size(), 1);
                        });

  ASSERT_TRUE(waitForAccount(*nodes[1]))
      << "node2 did not replicate account " << kUserId << " in time";
}

/**
 * @given three real Iroha instances in one cluster
 * @when a transaction is committed on node1
 * @then both other nodes replicate the state
 */
TEST_F(MultiNodeTest, ThreeNodeClusterReplicatesToAllNodes) {
  std::vector<crypto::Keypair> extra_keys;
  auto nodes = makeNodes(3, extra_keys);
  const auto genesis = makeGenesis(peerSpecs(nodes, extra_keys));
  initNodes(nodes, extra_keys, genesis);

  nodes[0]->sendTxAwait(makeUserWithPerms({}),
                        [](auto &block) {
                          ASSERT_EQ(block->transactions().size(), 1);
                        });

  ASSERT_TRUE(waitForAccount(*nodes[1]))
      << "node2 did not replicate account " << kUserId << " in time";
  ASSERT_TRUE(waitForAccount(*nodes[2]))
      << "node3 did not replicate account " << kUserId << " in time";
}

/**
 * @given a 4-peer cluster where one peer is offline (listed in genesis
 *       but never started)
 * @when a transaction is submitted to a live node
 * @then it still commits, because 3 of 4 votes meet the BFT quorum
 */
TEST_F(MultiNodeTest, FourNodeClusterToleratesOneDownNode) {
  std::vector<crypto::Keypair> extra_keys;
  auto nodes = makeNodes(3, extra_keys);

  // phantom fourth peer: in genesis, but nothing ever listens there
  auto specs = peerSpecs(nodes, extra_keys);
  const auto phantom_keypair =
      crypto::DefaultCryptoAlgorithmType::generateKeypair();
  specs.push_back({"127.0.0.1:1", phantom_keypair});
  const auto genesis = makeGenesis(specs);
  initNodes(nodes, extra_keys, genesis);

  nodes[0]->sendTxAwait(makeUserWithPerms({}),
                        [](auto &block) {
                          ASSERT_EQ(block->transactions().size(), 1);
                        });

  ASSERT_TRUE(waitForAccount(*nodes[1]))
      << "node2 did not replicate account " << kUserId << " in time";
  ASSERT_TRUE(waitForAccount(*nodes[2]))
      << "node3 did not replicate account " << kUserId << " in time";
}

/**
 * @given a 7-peer cluster where two peers are offline (listed in genesis
 *       but never started)
 * @when a transaction is submitted to a live node
 * @then it still commits, because the 5 live votes exactly meet the
 *       BFT quorum floor(2*7/3)+1 = 5 — the maximum fault tolerance
 *       a 7-peer BFT network supports
 */
TEST_F(MultiNodeTest, SevenNodeClusterToleratesTwoDownNodes) {
  std::vector<crypto::Keypair> extra_keys;
  auto nodes = makeNodes(5, extra_keys);

  // two phantom peers: in genesis, but nothing ever listens there
  std::vector<crypto::Keypair> phantom_keys;
  phantom_keys.reserve(2);
  for (int i = 0; i < 2; ++i) {
    phantom_keys.push_back(
        crypto::DefaultCryptoAlgorithmType::generateKeypair());
  }
  auto specs = peerSpecs(nodes, extra_keys);
  for (size_t i = 0; i < phantom_keys.size(); ++i) {
    specs.push_back(
        {"127.0.0.1:" + std::to_string(i + 1), phantom_keys[i]});
  }
  const auto genesis = makeGenesis(specs);
  initNodes(nodes, extra_keys, genesis);

  nodes[0]->sendTxAwait(makeUserWithPerms({}),
                        [](auto &block) {
                          ASSERT_EQ(block->transactions().size(), 1);
                        });

  for (size_t i = 1; i < nodes.size(); ++i) {
    ASSERT_TRUE(waitForAccount(*nodes[i], kUserId, 30000))
        << "node" << (i + 1) << " did not replicate account " << kUserId
        << " in time";
  }
}

/**
 * @given a 5-peer cluster where only 4 peers are up initially (exactly
 *       the BFT quorum floor(2*5/3)+1 = 4)
 * @when blocks are committed and then a fifth peer joins, starting
 *       from genesis only
 * @then the late joiner syncs the missed blocks and converges to the
 *       same state as the peers that were online all along
 *
 * Note: with 5 peers at most one node can be absent while the rest
 * commit (3 < quorum 4), so a two-joiner variant is only possible with
 * 7+ peers — too heavy for a Debug CI runner.
 */
TEST_F(MultiNodeTest, LateJoinerSyncsMissedBlocks) {
  std::vector<crypto::Keypair> extra_keys;
  auto nodes = makeNodes(5, extra_keys);
  const auto genesis = makeGenesis(peerSpecs(nodes, extra_keys));

  auto keyFor = [&](size_t i) -> const crypto::Keypair & {
    return i == 0 ? kAdminKeypair : extra_keys[i - 1];
  };
  auto start = [&](size_t i) { startNode(nodes[i], keyFor(i), genesis); };
  auto commitUser = [&](const std::string &name) {
    nodes[0]->sendTxAwait(
        complete(createUser(name,
                            interface::types::PublicKeyHexStringView{
                                kUserKeypair.publicKey()}),
                 kAdminKeypair),
        [](auto &block) { ASSERT_EQ(block->transactions().size(), 1); });
  };

  // phase 1: 4 live peers = quorum; commit two blocks the joiner will miss
  for (size_t i = 0; i < 4; ++i) {
    start(i);
  }
  commitUser("usera");
  commitUser("userb");

  // phase 2: the late joiner syncs the backlog; fresh commits keep
  // triggering its synchronization while it catches up
  start(4);
  commitUser("userc");
  commitUser("userd");

  // the joiner must converge to the full state
  for (const char *name : {"usera", "userb", "userc", "userd"}) {
    const auto account_id = std::string(name) + "@" + kDomain;
    ASSERT_TRUE(waitForAccount(*nodes[4], account_id, 90000))
        << "late joiner did not sync account " << account_id;
  }
}
