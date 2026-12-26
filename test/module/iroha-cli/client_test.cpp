#include "client.hpp"

#include <grpcpp/server_builder.h>
#include <gtest/gtest.h>

#include <atomic>
#include <chrono>

#include "model/converters/pb_common.hpp"

namespace {
  class PollService final : public iroha::protocol::CommandService_v1::Service {
   public:
    std::atomic<bool> return_pending_once{false};

    grpc::Status Torii(grpc::ServerContext *,
                       const iroha::protocol::Transaction *,
                       google::protobuf::Empty *) override {
      return grpc::Status::OK;
    }

    grpc::Status Status(grpc::ServerContext *ctx,
                        const iroha::protocol::TxStatusRequest *req,
                        iroha::protocol::ToriiResponse *res) override {
      EXPECT_LE(ctx->deadline(),
                std::chrono::system_clock::now() + std::chrono::seconds(6));
      if (return_pending_once.exchange(false)) {
        res->set_tx_hash(req->tx_hash());
        res->set_tx_status(iroha::protocol::MST_PENDING);
        return grpc::Status::OK;
      }
      return grpc::Status(grpc::StatusCode::UNAVAILABLE, "status unavailable");
    }
  };

  TEST(CliClient, FailedPollsNeverReportARejection) {
    PollService service;
    grpc::ServerBuilder builder;
    int port = 0;
    builder.AddListeningPort(
        "127.0.0.1:0", grpc::InsecureServerCredentials(), &port);
    builder.RegisterService(&service);
    auto server = builder.BuildAndStart();
    ASSERT_TRUE(server);
    iroha_cli::CliClient client("127.0.0.1", port);
    iroha::protocol::Transaction tx;
    tx.mutable_payload()->mutable_reduced_payload()->set_creator_account_id(
        "user@test");
    const auto hash = iroha::hash(tx).to_hexstring();
    for (bool pending : {false, true}) {
      service.return_pending_once = pending;
      const auto response = client.sendTx(tx);
      ASSERT_TRUE(response.status.ok());
      EXPECT_EQ(response.tx_hash, hash);
      ASSERT_EQ(response.last_status.has_value(), pending);
      if (pending) {
        EXPECT_EQ(response.last_status->tx_status(), iroha::protocol::MST_PENDING);
        EXPECT_EQ(response.last_status->tx_hash(), hash);
      }
    }
    server->Shutdown();
  }
}  // namespace