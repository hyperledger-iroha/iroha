/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/storage_impl.hpp"

#include <gtest/gtest.h>
#include <soci/postgresql/soci-postgresql.h>
#include <soci/soci.h>
#include <filesystem>
#include <random>
#include <cstdio>
#include "ametsuchi/impl/in_memory_block_storage.hpp"
#include "ametsuchi/impl/in_memory_block_storage_factory.hpp"
#include "ametsuchi/impl/k_times_reconnection_strategy.hpp"
#include "backend/protobuf/proto_permission_to_string.hpp"
#include "backend/protobuf/proto_query_response_factory.hpp"
#include "common/result.hpp"
#include "framework/config_helper.hpp"
#include "framework/result_gtest_checkers.hpp"
#include "framework/test_logger.hpp"
#include "logger/logger_manager.hpp"
#include "main/impl/pg_connection_init.hpp"
#include "module/irohad/ametsuchi/truncate_postgres_wsv.hpp"
#include "module/irohad/pending_txs_storage/pending_txs_storage_mock.hpp"
#include "validators/field_validator.hpp"

namespace {
  std::string randomHexSuffix() {
    std::random_device rd;
    char buf[16];
    std::snprintf(buf, sizeof(buf), "%08x", rd());
    return buf;
  }
}  // namespace


using namespace iroha::ametsuchi;
using namespace iroha::expected;

class StorageInitTest : public ::testing::Test {
 public:
  StorageInitTest() {
    pg_opt_without_dbname_ = integration_framework::getPostgresCredsOrDefault();
    pgopt_ = pg_opt_without_dbname_ + " dbname=" + dbname_;
  }

 protected:
  // generate random valid dbname
  std::string dbname_ = "d"
      + randomHexSuffix();

  std::string pg_opt_without_dbname_;
  std::string pgopt_;

  std::shared_ptr<shared_model::interface::PermissionToString> perm_converter_ =
      std::make_shared<shared_model::proto::ProtoPermissionToString>();

  std::shared_ptr<iroha::MockPendingTransactionStorage> pending_txs_storage_ =
      std::make_shared<iroha::MockPendingTransactionStorage>();

  std::shared_ptr<shared_model::interface::QueryResponseFactory>
      query_response_factory_ =
          std::make_shared<shared_model::proto::ProtoQueryResponseFactory>();

  std::unique_ptr<BlockStorageFactory> block_storage_factory_ =
      std::make_unique<InMemoryBlockStorageFactory>();
  std::unique_ptr<BlockStorage> block_storage_ =
      std::make_unique<InMemoryBlockStorage>();

  std::unique_ptr<iroha::ametsuchi::ReconnectionStrategyFactory>
      reconnection_strategy_factory_;

  const int pool_size_ = 10;

  void SetUp() override {
    reconnection_strategy_factory_ =
        std::make_unique<iroha::ametsuchi::KTimesReconnectionStrategyFactory>(
            0);
  }

  void TearDown() override {
    soci::session sql(*soci::factory_postgresql(), pg_opt_without_dbname_);
    std::string query = "DROP DATABASE IF EXISTS " + dbname_;
    sql << query;
  }

  logger::LoggerManagerTreePtr storage_log_manager_{
      getTestLoggerManager()->getChild("Storage")};
};

/**
 * @given Postgres options string with dbname param
 * @when Create storage using that options string
 * @then Database is created
 */
TEST_F(StorageInitTest, CreateStorageWithDatabase) {
  auto options = std::make_unique<PostgresOptions>(
      pgopt_,
      integration_framework::kDefaultWorkingDatabaseName,
      storage_log_manager_->getLogger());

  PgConnectionInit::prepareWorkingDatabase(iroha::StartupWsvDataPolicy::kDrop,
                                           *options)
      .match([](auto &&val) {}, [&](auto &&error) { FAIL() << error.error; });
  auto pool = PgConnectionInit::prepareConnectionPool(
      *reconnection_strategy_factory_,
      *options,
      pool_size_,
      getTestLoggerManager()->getChild("Storage"));

  if (auto e = iroha::expected::get<iroha::expected::Error<std::string>>(&pool)) {
    FAIL() << e->error;
  }

  auto pool_wrapper = std::move(
      iroha::expected::get<iroha::expected::Value<std::shared_ptr<PoolWrapper>>>(pool)
          .value);

  std::shared_ptr<StorageImpl> storage;
  StorageImpl::create(*options,
                      std::move(pool_wrapper),
                      perm_converter_,
                      pending_txs_storage_,
                      query_response_factory_,
                      std::move(block_storage_factory_),
                      std::move(block_storage_),
                      std::nullopt,
                      [](auto) {},
                      storage_log_manager_)
      .match(
          [&storage](const auto &value) {
            storage = value.value;
            SUCCEED();
          },
          [](const auto &error) { FAIL() << error.error; });

  soci::session sql(*soci::factory_postgresql(), pg_opt_without_dbname_);
  int size;
  sql << "SELECT COUNT(datname) FROM pg_catalog.pg_database WHERE datname = "
         ":dbname",
      soci::into(size), soci::use(dbname_);
  ASSERT_EQ(size, 1);
  storage->dropBlockStorage();
  PgConnectionInit::dropWorkingDatabase(*options);
}

/**
 * @given Bad Postgres options string with nonexisting user in it
 * @when Create storage using that options string
 * @then Database is not created and error case is executed
 */
TEST_F(StorageInitTest, CreateStorageWithInvalidPgOpt) {
  std::string pg_opt =
      "host=localhost port=5432 user=nonexistinguser password=wrong "
      "dbname=test";

  PostgresOptions options(pg_opt,
                          integration_framework::kDefaultWorkingDatabaseName,
                          storage_log_manager_->getLogger());

  auto pool = PgConnectionInit::prepareConnectionPool(
      *reconnection_strategy_factory_,
      options,
      pool_size_,
      getTestLoggerManager()->getChild("Storage"));

  pool.match([](const auto &) { FAIL() << "storage created, but should not"; },
             [](const auto &) { SUCCEED(); });
}

TEST_F(StorageInitTest, ReusePreservesSingleTopics) {
  const PostgresOptions options(pgopt_, dbname_, storage_log_manager_->getLogger());
  auto initialized = PgConnectionInit::init(
      iroha::StartupWsvDataPolicy::kDrop, options, storage_log_manager_);
  IROHA_ASSERT_RESULT_VALUE(initialized);
  auto &pool = *initialized.assumeValue();
  soci::session sql(*soci::factory_postgresql(), pgopt_);
  sql << "ALTER TABLE burrow_tx_logs_topics DROP COLUMN topic_index";
  sql << "INSERT INTO burrow_tx_logs(log_idx) VALUES (9), (10), (11)";
  sql << "INSERT INTO burrow_tx_logs_topics(log_idx, topic) "
         "VALUES (10,'aa'), (9,'ff')";
  IROHA_ASSERT_RESULT_VALUE(PgConnectionInit::ensureBurrowTopicOrder(pool));
  sql << "INSERT INTO burrow_tx_logs_topics(log_idx, topic_index, topic) "
         "VALUES (9,1,'ff')";
  IROHA_ASSERT_RESULT_VALUE(PgConnectionInit::ensureBurrowTopicOrder(pool));
  std::string topics;
  sql << "SELECT string_agg(concat_ws(':',log_idx,topic_index,topic), ',' "
         "ORDER BY log_idx, topic_index) FROM burrow_tx_logs_topics",
      soci::into(topics);
  EXPECT_EQ(topics, "9:0:ff,9:1:ff,10:0:aa");
}

TEST_F(StorageInitTest, ReuseRejectsUnpositionedMultiTopicLogWithoutMutation) {
  const PostgresOptions options(pgopt_, dbname_, storage_log_manager_->getLogger());
  auto initialized = PgConnectionInit::init(
      iroha::StartupWsvDataPolicy::kDrop, options, storage_log_manager_);
  IROHA_ASSERT_RESULT_VALUE(initialized);
  soci::session sql(*soci::factory_postgresql(), pgopt_);
  sql << "ALTER TABLE burrow_tx_logs_topics DROP COLUMN topic_index";
  sql << "INSERT INTO burrow_tx_logs(log_idx) VALUES (9), (10)";
  sql << "INSERT INTO burrow_tx_logs_topics(log_idx, topic) "
         "VALUES (9,'ff'), (10,'bb'), (9,'aa')";
  auto result = PgConnectionInit::ensureBurrowTopicOrder(*initialized.assumeValue());
  IROHA_ASSERT_RESULT_ERROR(result);
  EXPECT_NE(result.assumeError().find("Replay canonical blocks on a copy"),
            std::string::npos);
  int positions;
  sql << "SELECT count(*) FROM information_schema.columns "
         "WHERE table_schema=current_schema() AND table_name='burrow_tx_logs_topics' "
         "AND column_name='topic_index'", soci::into(positions);
  EXPECT_EQ(positions, 0);
  std::string topics;
  sql << "SELECT string_agg(concat_ws(':',log_idx,topic), ',' ORDER BY log_idx,topic) "
         "FROM burrow_tx_logs_topics", soci::into(topics);
  EXPECT_EQ(topics, "9:aa,9:ff,10:bb");
}
