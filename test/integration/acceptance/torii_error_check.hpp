/**
 * SPDX-License-Identifier: Apache-2.0
 */
#pragma once

#include <grpcpp/create_channel.h>
#include <grpcpp/security/credentials.h>
#include <gtest/gtest.h>

#include <chrono>

#include "backend/protobuf/transaction.hpp"
#include "endpoint.grpc.pb.h"

// Inspect the stateful failure on the wire, before the final REJECTED
// notification (which may come from a block containing only the tx hash).
inline void expectToriiCommandError(unsigned port,
                                    const shared_model::proto::Transaction &tx,
                                    const std::string &name,
                                    uint32_t code) {
  auto stub = iroha::protocol::CommandService_v1::NewStub(grpc::CreateChannel(
      "127.0.0.1:" + std::to_string(port), grpc::InsecureChannelCredentials()));
  const auto deadline =
      std::chrono::system_clock::now() + std::chrono::seconds(30);
  grpc::ClientContext stream_context;
  stream_context.set_deadline(deadline);
  iroha::protocol::TxStatusRequest request;
  request.set_tx_hash(tx.hash().hex());
  auto stream = stub->StatusStream(&stream_context, request);
  iroha::protocol::ToriiResponse status;
  ASSERT_TRUE(stream->Read(&status));
  ASSERT_EQ(status.tx_status(), iroha::protocol::NOT_RECEIVED);

  grpc::ClientContext submit_context;
  submit_context.set_deadline(deadline);
  google::protobuf::Empty ack;
  const auto submitted = stub->Torii(&submit_context, tx.getTransport(), &ack);
  ASSERT_TRUE(submitted.ok()) << submitted.error_message();
  bool saw_error = false;
  while (stream->Read(&status)) {
    if (status.tx_status() == iroha::protocol::STATEFUL_VALIDATION_FAILED) {
      saw_error = true;
      EXPECT_EQ(status.tx_hash(), request.tx_hash());
      EXPECT_EQ(status.err_or_cmd_name(), name);
      EXPECT_EQ(status.error_code(), code);
    }
  }
  const auto finished = stream->Finish();
  EXPECT_TRUE(finished.ok()) << finished.error_message();
  EXPECT_TRUE(saw_error) << status.DebugString();
}
