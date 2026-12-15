/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <endpoint.grpc.pb.h>
#include <gtest/gtest.h>
#include <google/protobuf/empty.pb.h>
#include <grpcpp/grpcpp.h>

#include <boost/asio.hpp>

#include <chrono>
#include <string>
#include <thread>

#include "framework/common_constants.hpp"
#include "framework/crypto_literals.hpp"
#include "framework/integration_framework/integration_test_framework.hpp"
#include "framework/integration_framework/port_guard.hpp"
#include "main/startup_params.hpp"

using namespace common_constants;
using namespace integration_framework;
using namespace std::chrono_literals;

namespace {

/// Default healthcheck HTTP port (iroha::network::kHealthcheckDefaultPort).
constexpr uint16_t kHealthcheckHttpPort = 50508;

std::string httpHealthcheck(uint16_t port) {
  namespace asio = boost::asio;
  boost::system::error_code ec;
  asio::io_context io;
  asio::ip::tcp::socket sock(io);
  sock.connect({asio::ip::make_address("127.0.0.1"), port}, ec);
  if (ec) {
    return "connect error: " + ec.message();
  }

  asio::write(sock, asio::buffer("GET /healthcheck HTTP/1.0\r\n\r\n"), ec);
  if (ec) {
    return "write error: " + ec.message();
  }

  std::string response;
  char buf[4096];
  // read until the end of the JSON body (connection closes or we have it all)
  sock.non_blocking(false);
  while (response.size() < 65536) {
    const auto n = sock.read_some(asio::buffer(buf), ec);
    if (n > 0) {
      response.append(buf, n);
    }
    if (ec == asio::error::eof) {
      break;
    }
    if (ec) {
      return "read error: " + ec.message();
    }
    if (response.find("\"status\"") != std::string::npos
        && response.find("}") != std::string::npos) {
      break;
    }
  }
  return response;
}

}  // namespace

/**
 * @given a running Iroha instance
 * @when the gRPC Healthcheck RPC is invoked on the torii endpoint
 * @then it returns OK with populated status fields
 */
TEST(HealthcheckTest, GrpcHealthcheckResponds) {
  IntegrationTestFramework framework(1, iroha::StorageType::kRocksDb);
  framework.setInitialState(kAdminKeypair);

  // status fields are populated asynchronously - retry briefly
  std::string error;
  iroha::protocol::HealthcheckData response;
  for (int i = 0; i < 50; ++i) {
    auto channel = grpc::CreateChannel(
        "127.0.0.1:" + std::to_string(framework.toriiPort()),
        grpc::InsecureChannelCredentials());
    auto stub = iroha::protocol::QueryService_v1::NewStub(channel);
    grpc::ClientContext context;
    google::protobuf::Empty request;
    response.Clear();
    const auto status = stub->Healthcheck(&context, request, &response);
    if (status.ok() && response.has_is_healthy()) {
      error.clear();
      break;
    }
    error = status.ok() ? "status fields not populated yet"
                        : "grpc error: " + status.error_message();
    std::this_thread::sleep_for(100ms);
  }
  ASSERT_TRUE(error.empty()) << error;
  EXPECT_TRUE(response.is_healthy());
}

/**
 * @given a running Iroha instance
 * @when GET /healthcheck is requested on the healthcheck HTTP port
 * @then the server responds with a JSON status document
 */
TEST(HealthcheckTest, HttpHealthcheckResponds) {
  PortGuard other;
  const auto reserved = other.getPort(kHealthcheckHttpPort);
  other.unbind(reserved);
  IntegrationTestFramework framework(1, iroha::StorageType::kRocksDb);
  framework.setInitialState(kAdminKeypair);
  ASSERT_NE(framework.healthcheckPort(), reserved);

  std::string body;
  for (int i = 0; i < 50; ++i) {
    body = httpHealthcheck(framework.healthcheckPort());
    if (body.find("\"status\"") != std::string::npos
        && body.find("error") == std::string::npos) {
      break;
    }
    std::this_thread::sleep_for(100ms);
  }
  ASSERT_EQ(body.find("error"), std::string::npos) << body;
  EXPECT_NE(body.find("\"status\""), std::string::npos) << body;
  EXPECT_NE(body.find("\"is_syncing\""), std::string::npos) << body;
}
