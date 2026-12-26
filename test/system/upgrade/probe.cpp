// SPDX-License-Identifier: Apache-2.0

#include <chrono>
#include <fstream>
#include <iostream>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include <google/protobuf/util/json_util.h>

#include "cryptography/ed25519_sha3_impl/internal/ed25519_impl.hpp"
#include "iroha-lib/model/Query.hpp"
#include "iroha-lib/model/Tx.hpp"
#include "iroha-lib/model/utils/Utils.h"
#include "loader.grpc.pb.h"
#include "yac.grpc.pb.h"

namespace {
  namespace wire = iroha::protocol;
  namespace loader = iroha::network::proto;
  namespace yac = iroha::consensus::yac::proto;
  using namespace std::chrono_literals;
  constexpr auto account = "admin@test";
  constexpr auto asset = "coin#test";

  void require(bool ok, const std::string &message) {
    if (!ok) {
      throw std::runtime_error(message);
    }
  }

  uint64_t now() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(
               std::chrono::system_clock::now().time_since_epoch())
        .count();
  }

  void check(const grpc::Status &s) {
    require(s.ok(), "RPC failed: " + s.error_message());
  }

  // Only the lagging daemon resolves the source peer names to these aliases.
  // Pin the first requested source as unavailable, irrespective of YAC voter
  // ordering; all successes must come from a different real daemon.
  struct Fault {
    std::mutex mutex;
    std::string failed;
  };

  // Forward real aggregated votes, not single votes to the absent leader.
  // A single signing peer cannot exercise fallback within the same outcome.
  class Certificates final : public yac::Yac::Service {
   public:
    grpc::Status SendState(grpc::ServerContext *,
                           const yac::State *votes,
                           google::protobuf::Empty *response) override {
      if (votes->votes_size() < 3) {
        return grpc::Status::OK;
      }
      grpc::ClientContext ctx;
      ctx.set_deadline(std::chrono::system_clock::now() + 2s);
      return joiner_->SendState(&ctx, *votes, response);
    }

   private:
    std::unique_ptr<yac::Yac::Stub> joiner_ = yac::Yac::NewStub(
        grpc::CreateChannel("real3:11004", grpc::InsecureChannelCredentials()));
  };

  class LoaderProxy final : public loader::Loader::Service {
   public:
    LoaderProxy(Fault &fault, std::string peer, int port)
        : fault_(fault),
          peer_(std::move(peer)),
          source_(loader::Loader::NewStub(
              grpc::CreateChannel(peer_ + ":" + std::to_string(port),
                                  grpc::InsecureChannelCredentials()))) {}

    grpc::Status retrieveBlocks(grpc::ServerContext *,
                                const loader::BlockRequest *request,
                                grpc::ServerWriter<wire::Block> *out) override {
      {
        std::lock_guard lock(fault_.mutex);
        if (fault_.failed.empty()) {
          fault_.failed = peer_;
        }
        if (fault_.failed == peer_) {
          std::cout << "REFUSE " << peer_ << " " << request->height()
                    << std::endl;
          return {grpc::StatusCode::UNAVAILABLE, "fixture: unavailable source"};
        }
      }
      grpc::ClientContext ctx;
      ctx.set_deadline(std::chrono::system_clock::now() + 60s);
      auto reader = source_->retrieveBlocks(&ctx, *request);
      wire::Block block;
      bool first = true;
      while (reader->Read(&block)) {
        if (!out->Write(block)) {
          ctx.TryCancel();
          break;
        }
        if (first) {
          std::cout << "SERVE " << peer_ << " "
                    << block.block_v1().payload().height() << std::endl;
          first = false;
        }
      }
      return reader->Finish();
    }

   private:
    Fault &fault_;
    std::string peer_;
    std::unique_ptr<loader::Loader::Stub> source_;
  };

  void proxy() {
    Fault fault;
    std::vector<std::unique_ptr<LoaderProxy>> services;
    std::vector<std::unique_ptr<grpc::Server>> servers;
    for (int i = 0; i < 3; ++i) {
      services.push_back(std::make_unique<LoaderProxy>(
          fault, "real" + std::to_string(i), 11001 + i));
      grpc::ServerBuilder builder;
      builder.AddListeningPort("0.0.0.0:" + std::to_string(11001 + i),
                               grpc::InsecureServerCredentials());
      builder.RegisterService(services.back().get());
      servers.push_back(builder.BuildAndStart());
      require(servers.back() != nullptr, "could not start loader proxy");
    }
    Certificates certs;
    grpc::ServerBuilder ingress;
    ingress.AddListeningPort("0.0.0.0:11004",
                             grpc::InsecureServerCredentials());
    ingress.RegisterService(&certs);
    auto ingress_server = ingress.BuildAndStart();
    require(ingress_server != nullptr, "could not start certificate forwarder");
    std::cout << "READY" << std::endl;
    servers.front()->Wait();
  }

  iroha::keypair_t readKey(const std::string &name) {
    std::string private_key;
    require(bool(std::ifstream(name + ".priv") >> private_key),
            "missing fixture key: " + name);
    return generateKeypairFromPrivateKey(private_key);
  }

  // Three distinct fixture validators vote in the *same next-height round*.
  // Equal empty hashes = nil agreement; mutually different proposals = no
  // remaining possible majority. No other daemons are voting in this case.
  void startupVotes(const std::string &mode) {
    require(mode == "nil" || mode == "reject", "invalid vote mode");
    yac::State state;
    for (int i = 0; i < 3; ++i) {
      auto key = readKey("node" + std::to_string(i));
      auto *vote = state.add_votes();
      auto *hash = vote->mutable_hash();
      hash->mutable_vote_round()->set_block_round(3);
      auto *hashes = hash->mutable_vote_hashes();
      if (mode == "reject") {
        auto proposal = iroha::sha3_256("proposal" + std::to_string(i));
        auto block = iroha::sha3_256("block" + std::to_string(i));
        hashes->set_proposal(proposal.to_hexstring());
        hashes->set_block(block.to_hexstring());
        hash->mutable_block_signature()->set_pubkey(key.pubkey.to_string());
        hash->mutable_block_signature()->set_signature(
            iroha::sign(block.to_string(), key.pubkey, key.privkey)
                .to_string());
      }
      vote->mutable_signature()->set_pubkey(key.pubkey.to_string());
      vote->mutable_signature()->set_signature(
          iroha::sign(iroha::sha3_256(hash->SerializeAsString()).to_string(),
                      key.pubkey,
                      key.privkey)
              .to_string());
    }
    auto stub = yac::Yac::NewStub(
        grpc::CreateChannel("real3:11004", grpc::InsecureChannelCredentials()));
    grpc::ClientContext ctx;
    ctx.set_deadline(std::chrono::system_clock::now() + 5s);
    google::protobuf::Empty reply;
    check(stub->SendState(&ctx, state, &reply));
  }

  wire::QueryResponse blockQuery(iroha_lib::GrpcClient &client,
                                 const iroha::keypair_t &key,
                                 uint64_t height) {
    wire::Query q;
    auto *meta = q.mutable_payload()->mutable_meta();
    meta->set_created_time(now());
    meta->set_query_counter(height);
    meta->set_creator_account_id(account);
    q.mutable_payload()->mutable_get_block()->set_height(height);
    auto *sig = q.mutable_signature();
    sig->set_public_key(key.pubkey.to_hexstring());
    sig->set_signature(
        iroha::sign(iroha::hash(q).to_string(), key.pubkey, key.privkey)
            .to_hexstring());
    wire::QueryResponse r;
    check(client.sendQuery(q, &r));
    return r;
  }

  void snapshot(iroha_lib::GrpcClient &client,
                const iroha::keypair_t &key,
                uint64_t height,
                const std::string &balance,
                const std::string &hash) {
    auto r = blockQuery(client, key, height);
    require(r.has_block_response(), r.ShortDebugString());
    const auto &block = r.block_response().block().block_v1();
    require(block.payload().height() == height, "wrong block height");
    auto next = blockQuery(client, key, height + 1);
    require(
        next.has_error_response() && next.error_response().error_code() == 3
            && next.error_response().message().find("greater than the ledger")
                != std::string::npos,
        "expected height overflow: " + next.ShortDebugString());

    auto q = iroha_lib::Query(key, now(), account)
                 .getAccountAssets(account)
                 .signAndAddSignature();
    wire::QueryResponse assets;
    check(client.sendQuery(q, &assets));
    auto &list = assets.account_assets_response().account_assets();
    require(list.size() == 1 && list[0].account_id() == account
                && list[0].asset_id() == asset && list[0].balance() == balance,
            assets.ShortDebugString());
    wire::ToriiResponse status;
    check(client.getTxStatus(
        hash, &status, std::chrono::system_clock::now() + 5s));
    require(status.tx_status() == wire::COMMITTED && status.tx_hash() == hash,
            status.ShortDebugString());
    std::cout << height << " " << iroha::hash(block).to_hexstring() << " "
              << balance << " COMMITTED " << hash << std::endl;
  }
}  // namespace

int main(int argc, char **argv) {
  try {
    if (argc == 2 && std::string(argv[1]) == "proxy") {
      proxy();
      return 0;
    }
    if (argc == 3 && std::string(argv[1]) == "startup") {
      startupVotes(argv[2]);
      return 0;
    }
    require(argc >= 4, "usage: upgrade_probe send|snapshot|receipt HOST PORT ...");
    auto key = readKey(account);
    iroha_lib::GrpcClient client(argv[2], std::stoul(argv[3]));
    if (argc == 5 && std::string(argv[1]) == "send") {
      auto count = std::stoul(argv[4]);
      auto time = now() - count;
      for (size_t i = 0; i < count; ++i) {
        auto tx = iroha_lib::Tx(account, key, time + i)
                      .addAssetQuantity(asset, "1.00")
                      .signAndAddSignature();
        check(client.send(tx));
        std::cout << getTransactionHash(tx) << "\n";
      }
    } else if (argc == 7 && std::string(argv[1]) == "snapshot") {
      snapshot(client, key, std::stoull(argv[4]), argv[5], argv[6]);
    } else if (argc == 5 && std::string(argv[1]) == "receipt") {
      auto q = iroha_lib::Query(key, now(), account)
                   .getEngineReceipts(argv[4])
                   .signAndAddSignature();
      wire::QueryResponse r;
      check(client.sendQuery(q, &r));
      require(r.has_engine_receipts_response(), r.ShortDebugString());
      std::string json;
      require(google::protobuf::util::MessageToJsonString(
                  r.engine_receipts_response(), &json).ok(),
              "could not encode receipt");
      std::cout << json << std::endl;
    } else {
      throw std::runtime_error("invalid upgrade probe arguments");
    }
  } catch (const std::exception &e) {
    std::cerr << e.what() << std::endl;
    return 1;
  }
}
