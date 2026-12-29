/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/postgres_block_storage.hpp"

#include <soci/soci.h>

#include <array>
#include <chrono>
#include <future>

#include "ametsuchi/impl/in_memory_block_storage.hpp"
#include "ametsuchi/impl/k_times_reconnection_strategy.hpp"
#include "ametsuchi/impl/postgres_block_query.hpp"
#include "ametsuchi/impl/postgres_block_storage_factory.hpp"
#include "ametsuchi/impl/postgres_options.hpp"
#include "ametsuchi/impl/postgres_specific_query_executor.hpp"
#include "ametsuchi/impl/storage_base.hpp"
#include "backend/protobuf/proto_transport_factory.hpp"
#include "common/result.hpp"
#include "framework/config_helper.hpp"
#include "framework/result_gtest_checkers.hpp"
#include "framework/test_logger.hpp"
#include "generator/generator.hpp"
#include "logger/logger_manager.hpp"
#include "main/impl/pg_connection_init.hpp"
#include "module/shared_model/builders/protobuf/test_block_builder.hpp"
#include "module/shared_model/builders/protobuf/test_transaction_builder.hpp"
#include "module/shared_model/interface_mocks.hpp"
#include "module/shared_model/validators/validators.hpp"

using namespace iroha::ametsuchi;
using namespace shared_model::validation;

using ::testing::NiceMock;
using ::testing::Return;
using ::testing::ReturnRef;

using MockBlockIValidator = MockValidator<shared_model::interface::Block>;
using MockBlockPValidator = MockValidator<iroha::protocol::Block>;

class PostgresBlockStorageTest : public ::testing::Test {
 public:
  PostgresBlockStorageTest() {
    ON_CALL(*mock_block_, height()).WillByDefault(Return(height_));
    ON_CALL(*mock_block_, blob()).WillByDefault(ReturnRef(blob_));
    ON_CALL(*mock_other_block_, height()).WillByDefault(Return(height_ + 2));
    ON_CALL(*mock_other_block_, blob()).WillByDefault(ReturnRef(blob_));
  }

 protected:
  void SetUp() override {
    IROHA_ASSERT_RESULT_VALUE(PgConnectionInit::prepareWorkingDatabase(
        iroha::StartupWsvDataPolicy::kDrop, options_));

    auto reconnection_strategy_factory =
        std::make_unique<iroha::ametsuchi::KTimesReconnectionStrategyFactory>(
            0);

    auto pool = PgConnectionInit::prepareConnectionPool(
        *reconnection_strategy_factory,
        options_,
        pool_size_,
        getTestLoggerManager()->getChild("Storage"));

    if (auto e = iroha::expected::get<iroha::expected::Error<std::string>>(&pool)) {
      storage_logger_->error("Pool initialization error: {}", e->error);
      std::terminate();
    }

    pool_wrapper_ = std::move(
        iroha::expected::get<iroha::expected::Value<std::shared_ptr<PoolWrapper>>>(pool)
            .value);

    auto validator = std::make_unique<MockBlockIValidator>();
    auto proto_validator = std::make_unique<MockBlockPValidator>();

    block_factory_ = std::make_shared<shared_model::proto::ProtoBlockFactory>(
        std::move(validator), std::move(proto_validator));

    block_storage_ =
        PostgresBlockStorageFactory(pool_wrapper_,
                                    block_factory_,
                                    [&]() { return test_table_; },
                                    getTestLogger("PostgresBlockStorage"))
            .create()
            .assumeValue();
  }

  void TearDown() override {
    block_storage_ = nullptr;
    pool_wrapper_ = nullptr;
    IROHA_ASSERT_RESULT_VALUE(PgConnectionInit::dropWorkingDatabase(options_));
  }

  template <typename Read>
  void withoutSpareConnection(Read read) {
    std::vector<std::unique_ptr<soci::session>> other_queries;
    for (int i = 1; i < pool_size_; ++i)
      other_queries.emplace_back(
          std::make_unique<soci::session>(*pool_wrapper_->connection_pool_));
    auto result = std::async(std::launch::async, std::move(read));
    const auto status = result.wait_for(std::chrono::seconds(5));
    // Let a regressing reader finish instead of hanging the suite.
    other_queries.clear();
    EXPECT_EQ(status, std::future_status::ready);
    result.get();
  }

  std::shared_ptr<shared_model::proto::ProtoBlockFactory> block_factory_;
  std::shared_ptr<MockBlock> mock_block_ =
      std::make_shared<NiceMock<MockBlock>>();
  std::shared_ptr<MockBlock> mock_other_block_ =
      std::make_shared<NiceMock<MockBlock>>();
  shared_model::interface::types::HeightType height_ = 6;
  shared_model::crypto::Blob blob_ = shared_model::crypto::Blob(
      shared_model::crypto::Blob::Bytes{0, 1, 5, 17, 66, 255});
  std::string creator_ = "user1@test";
  std::string test_table_ = "abc";
  int pool_size_ = 10;
  std::shared_ptr<iroha::ametsuchi::PoolWrapper> pool_wrapper_;
  std::unique_ptr<BlockStorage> block_storage_;
  logger::LoggerPtr storage_logger_ = getTestLogger("Storage");
  std::string dbname_ = integration_framework::getRandomDbName();
  std::string pgopt_ = "dbname=" + dbname_ + " "
      + integration_framework::getPostgresCredsOrDefault();
  PostgresOptions options_{pgopt_, dbname_, storage_logger_};
};

/**
 * @given initialized block storage, single block with height_ inserted
 * @when another block with height_ is inserted
 * @then second insertion fails
 */
TEST_F(PostgresBlockStorageTest, InsertTest) {
  ASSERT_TRUE(block_storage_->insert(mock_block_));
  ASSERT_FALSE(block_storage_->insert(mock_block_));
}

/**
 * @given initialized block storage, single block with height_ inserted
 * @when another block with height_+2 is inserted
 * @then second insertion fails
 */
TEST_F(PostgresBlockStorageTest, InsertNonSequentialTest) {
  ASSERT_TRUE(block_storage_->insert(mock_block_));
  ASSERT_FALSE(block_storage_->insert(mock_other_block_));
}

/**
 * @given initialized block storage, single block with height_ inserted
 * @when block with height_ is fetched
 * @then it is returned
 */
TEST_F(PostgresBlockStorageTest, FetchExisting) {
  auto tx = TestTransactionBuilder().creatorAccountId(creator_).build();
  std::vector<shared_model::proto::Transaction> txs;
  txs.push_back(std::move(tx));
  auto block = TestBlockBuilder().height(height_).transactions(txs).build();

  ASSERT_TRUE(block_storage_->insert(clone(block)));

  auto block_var = *(block_storage_->fetch(block.height()));
  ASSERT_EQ(block.blob(), block_var->blob());
}

TEST_F(PostgresBlockStorageTest, ReceiptReadsNeedNoSparePoolConnection) {
  class ReceiptReader : public PostgresSpecificQueryExecutor {
   public:
    using PostgresSpecificQueryExecutor::PostgresSpecificQueryExecutor;
    using SpecificQueryExecutor::receiptTransaction;
  };
  const auto tx = TestTransactionBuilder().creatorAccountId(creator_).build();
  const auto block =
      TestBlockBuilder().height(height_).transactions(std::array{tx}).build();
  ASSERT_TRUE(block_storage_->insert(clone(block)));
  auto staged =
      std::shared_ptr<BlockStorage>(PostgresBlockStorageFactory(
                                        pool_wrapper_,
                                        block_factory_,
                                        [] { return "receipt_stage"; },
                                        storage_logger_)
                                        .create()
                                        .assumeValue());
  ASSERT_TRUE(staged->insert(clone(TestBlockBuilder()
                                       .height(height_ + 1)
                                       .transactions(std::array{tx})
                                       .build())));

  soci::session sql(*pool_wrapper_->connection_pool_);
  ReceiptReader query(
      sql, *block_storage_, nullptr, nullptr, nullptr, storage_logger_);
  query.setReceiptStaging(staged);
  withoutSpareConnection([&] {
    for (auto height : {height_, height_ + 1}) {
      auto resolved =
          query.receiptTransaction(*block_storage_, height, tx.hash());
      EXPECT_EQ(resolved->hash(), tx.hash());
    }
  });
}

TEST_F(PostgresBlockStorageTest, BlockLoaderQueryNeedsNoSparePoolConnection) {
  auto block = TestBlockBuilder().height(height_).build();
  ASSERT_TRUE(block_storage_->insert(clone(block)));
  PostgresBlockQuery query(
      std::make_unique<soci::session>(*pool_wrapper_->connection_pool_),
      *block_storage_,
      storage_logger_);
  withoutSpareConnection([&] {
    auto found = query.getBlock(height_);
    IROHA_ASSERT_RESULT_VALUE(found);
    EXPECT_EQ(found.assumeValue()->blob(), block.blob());
    auto missing = query.getBlock(height_ + 1);
    IROHA_ASSERT_RESULT_ERROR(missing);
    EXPECT_EQ(missing.assumeError().code,
              BlockQuery::GetBlockError::Code::kNoBlock);
  });
}

/**
 * @given initialized block storage, blocks with height_ and height_+1 inserted
 * @when fetchBlocks is called with existing and nonexistent heights
 * @then only existing blocks are returned, keyed by their heights
 */
TEST_F(PostgresBlockStorageTest, FetchBlocks) {
  auto tx = TestTransactionBuilder().creatorAccountId(creator_).build();
  std::vector<shared_model::proto::Transaction> txs;
  txs.push_back(std::move(tx));
  auto block = TestBlockBuilder().height(height_).transactions(txs).build();
  auto another_block =
      TestBlockBuilder().height(height_ + 1).transactions(txs).build();
  auto third_block =
      TestBlockBuilder().height(height_ + 2).transactions(txs).build();

  ASSERT_TRUE(block_storage_->insert(clone(block)));
  ASSERT_TRUE(block_storage_->insert(clone(another_block)));
  ASSERT_TRUE(block_storage_->insert(clone(third_block)));

  auto fetched = block_storage_->fetchBlocks(
      {height_, height_ + 2, height_ + 100});

  ASSERT_EQ(2, fetched.size());
  ASSERT_TRUE(fetched.count(height_));
  ASSERT_TRUE(fetched.count(height_ + 2));
  ASSERT_EQ(block.blob(), fetched.at(height_)->blob());
  ASSERT_EQ(third_block.blob(), fetched.at(height_ + 2)->blob());
}

/**
 * @given initialized block storage whose backing table was dropped
 * @when fetchBlocks is called
 * @then an empty map is returned and no exception escapes - the failure
 * happens while SOCI builds the rowset, i.e. before row iteration
 */
TEST_F(PostgresBlockStorageTest, FetchBlocksDbError) {
  {
    soci::session sql(*pool_wrapper_->connection_pool_);
    soci::statement st = (sql.prepare << "DROP TABLE " << test_table_);
    st.execute(true);
  }

  std::map<shared_model::interface::types::HeightType,
           std::unique_ptr<shared_model::interface::Block>>
      fetched;
  ASSERT_NO_THROW(fetched = block_storage_->fetchBlocks({height_}));
  ASSERT_TRUE(fetched.empty());

  InMemoryBlockStorage staged;
  for (auto h : {height_, height_ + 1}) {
    ASSERT_TRUE(staged.insert(clone(TestBlockBuilder().height(h).build())));
  }
  std::vector<decltype(height_)> delivered;
  IROHA_ASSERT_RESULT_VALUE(notifyCommittedBlocks(
      *block_storage_, staged, height_ - 1, height_ + 1,
      [&](auto block) { delivered.emplace_back(block->height()); }));
  EXPECT_THAT(delivered, testing::ElementsAre(height_, height_ + 1));
}

/**
 * @given initialized block storage without blocks
 * @when fetchBlocks is called
 * @then an empty map is returned
 */
TEST_F(PostgresBlockStorageTest, FetchBlocksEmpty) {
  ASSERT_TRUE(block_storage_->fetchBlocks({height_, height_ + 1}).empty());
}

/**
 * @given initialized block storage without blocks
 * @when block with height_ is fetched
 * @then nothing is returned
 */
TEST_F(PostgresBlockStorageTest, FetchNonexistent) {
  ASSERT_FALSE(block_storage_->fetch(height_));
}

/**
 * @given initialized block storage, single block with height_ inserted
 * @when size is fetched
 * @then 1 is returned
 */
TEST_F(PostgresBlockStorageTest, Size) {
  ASSERT_TRUE(block_storage_->insert(mock_block_));
  ASSERT_EQ(1, block_storage_->size());
}

/**
 * @given initialized block storage, single block with height_ inserted
 * @when storage is cleared with clear
 * @then no blocks are left in storage
 */
TEST_F(PostgresBlockStorageTest, Clear) {
  ASSERT_TRUE(block_storage_->insert(mock_block_));
  block_storage_->clear();
  ASSERT_FALSE(block_storage_->fetch(height_));
  ASSERT_EQ(0, block_storage_->size());
}

/**
 * @given initialized block storage, two blocks with height_ and height_+1 are
 * inserted
 * @when forEach is called
 * @then both blocks are visited, lambda is invoked twice
 */
TEST_F(PostgresBlockStorageTest, ForEach) {
  auto tx = TestTransactionBuilder().creatorAccountId(creator_).build();
  std::vector<shared_model::proto::Transaction> txs;
  txs.push_back(std::move(tx));
  auto block = TestBlockBuilder().height(height_).transactions(txs).build();
  auto another_block =
      TestBlockBuilder().height(height_ + 1).transactions(txs).build();

  ASSERT_TRUE(block_storage_->insert(clone(block)));
  ASSERT_TRUE(block_storage_->insert(clone(another_block)));

  size_t count = 0;

  block_storage_->forEach([&count, &block, &another_block](const auto &b)
                              -> iroha::expected::Result<void, std::string> {
    [&] {
      ++count;
      if (b->height() == block.height()) {
        ASSERT_EQ(b->blob(), block.blob());
      } else if (b->height() == another_block.height()) {
        ASSERT_EQ(b->blob(), another_block.blob());
      } else {
        FAIL() << "Unexpected block height returned: " << b->height();
      }
    }();
    return {};
  });

  ASSERT_EQ(2, count);
}
