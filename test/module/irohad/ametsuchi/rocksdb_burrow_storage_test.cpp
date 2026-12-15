/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <algorithm>
#include <cstddef>
#include <filesystem>
#include <iterator>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include <gmock/gmock-matchers.h>
#include <gtest/gtest.h>

#include "ametsuchi/impl/rocksdb_burrow_storage.hpp"
#include "ametsuchi/impl/rocksdb_common.hpp"
#include "common/files.hpp"
#include "common/result.hpp"
#include "framework/call_engine_tests_common.hpp"
#include "framework/result_gtest_checkers.hpp"

using namespace std::literals;
using namespace iroha::ametsuchi;
using namespace iroha::expected;

namespace fs = std::filesystem;

static const std::string kTxHash{"tx hash"};
static const shared_model::interface::types::CommandIndexType kCmdIdx{418};

class RocksdbBurrowStorageTest : public testing::Test {
 protected:
  void SetUp() override {
    db_name_ = (fs::temp_directory_path() / iroha::unique_path()).string();
    auto db_port = std::make_shared<RocksDBPort>();
    db_port->initialize(db_name_);
    tx_context_ = std::make_shared<RocksDBContext>(db_port);
    common_ = std::make_unique<RocksDbCommon>(tx_context_);
    storage_ = std::make_unique<RocksdbBurrowStorage>(*common_,
                                                    kTxHash,
                                                    kCmdIdx);
  }

  void TearDown() override {
    storage_.reset();
    common_.reset();
    tx_context_.reset();

    try {
      fs::remove_all(db_name_);
    } catch (std::exception const &e) {
      FAIL() << e.what();
    }
  }

  // Parses "log_idx#address#data" value written by storeLog.
  static LogData parseLogValue(std::string_view value) {
    auto first_sep = value.find('#');
    auto second_sep = value.find('#', first_sep + 1);
    EXPECT_NE(first_sep, std::string_view::npos);
    EXPECT_NE(second_sep, std::string_view::npos);
    return LogData{std::string{value.substr(first_sep + 1,
                                           second_sep - first_sep - 1)},
                   std::string{value.substr(second_sep + 1)},
                   {}};
  }

  std::vector<LogData> fetchLogs(uint64_t call_id) {
    // NOTE: collect raw values first — nested enumerate calls are not
    // reentrant on the same RocksDbCommon (shared key buffer).
    std::vector<std::pair<uint64_t, LogData>> logs;
    auto status = enumerateKeysAndValues(
        *common_,
        [&](auto const &key, auto const &value) {
          auto const value_sv = value.ToStringView();
          logs.emplace_back(
              std::stoull(std::string{value_sv.substr(0, value_sv.find('#'))}),
              parseLogValue(value_sv));
          return true;
        },
        RocksDBPort::ColumnFamilyType::kWsv,
        fmtstrings::kPathEngineLogs,
        call_id);
    EXPECT_TRUE(status.ok()) << "enumerate engine logs failed";

    std::vector<LogData> result;
    for (auto &[log_idx, log] : logs) {
      log.topics = fetchTopics(log_idx);
      result.emplace_back(std::move(log));
    }
    return result;
  }

  std::vector<std::string> fetchTopics(uint64_t log_idx) {
    std::vector<std::string> topics;
    auto status = enumerateKeysAndValues(
        *common_,
        [&](auto const &key, auto const &value) {
          topics.emplace_back(value.ToStringView());
          return true;
        },
        RocksDBPort::ColumnFamilyType::kWsv,
        fmtstrings::kPathEngineTopics,
        log_idx);
    EXPECT_TRUE(status.ok()) << "enumerate engine topics failed";
    return topics;
  }

  testing::Matcher<LogData const &> logIs(LogData const &log) {
    using namespace testing;
    return AllOf(Field(&LogData::address, log.address),
                 Field(&LogData::data, log.data),
                 Field(&LogData::topics,
                       UnorderedElementsAreArray(log.topics)));
  }

  void checkLogs(std::vector<LogData> const &expected) {
    common_->commit();
    std::vector<testing::Matcher<LogData const &>> matchers;
    std::transform(expected.begin(),
                   expected.end(),
                   std::back_inserter(matchers),
                   [this](auto const &log) { return logIs(log); });
    EXPECT_THAT(fetchLogs(callId()), UnorderedElementsAreArray(matchers));
  }

  uint64_t callId() const {
    auto call_id = storage_->getCallId();
    EXPECT_TRUE(call_id.has_value());
    return *call_id;
  }

  Result<void, std::string> storeLog(LogData const &log) {
    std::vector<std::string_view> topics_sv;
    std::transform(log.topics.begin(),
                   log.topics.end(),
                   std::back_inserter(topics_sv),
                   [](auto const &s) { return std::string_view{s}; });
    return storage_->storeLog(log.address, log.data, topics_sv);
  }

  std::string db_name_;
  std::shared_ptr<RocksDBContext> tx_context_;
  std::unique_ptr<RocksDbCommon> common_;
  std::unique_ptr<RocksdbBurrowStorage> storage_;
};

TEST_F(RocksdbBurrowStorageTest, AccountRoundTrip) {
  // given
  const std::string address{"0xabcdef"};
  const std::string account{"account data"};

  // when
  IROHA_ASSERT_RESULT_VALUE(storage_->updateAccount(address, account));

  // then
  auto fetched = storage_->getAccount(address);
  IROHA_ASSERT_RESULT_VALUE(fetched);
  auto const &opt_account = fetched.assumeValue();
  ASSERT_TRUE(opt_account.has_value());
  EXPECT_EQ(*opt_account, account);

  // when
  IROHA_ASSERT_RESULT_VALUE(storage_->removeAccount(address));

  // then
  fetched = storage_->getAccount(address);
  IROHA_ASSERT_RESULT_VALUE(fetched);
  EXPECT_FALSE(fetched.assumeValue().has_value());
}

TEST_F(RocksdbBurrowStorageTest, StorageRoundTrip) {
  // given
  const std::string address{"0xabcdef"};
  const std::string key{"MixedCaseKey"};
  const std::string value{"some value"};

  // when
  IROHA_ASSERT_RESULT_VALUE(
      storage_->setStorage(address, key, value));

  // then - keys are stored lowercased, lookup with different case works
  auto fetched = storage_->getStorage(address, "mixedcasekey");
  IROHA_ASSERT_RESULT_VALUE(fetched);
  auto const &opt_value = fetched.assumeValue();
  ASSERT_TRUE(opt_value.has_value());
  EXPECT_EQ(*opt_value, value);
}

TEST_F(RocksdbBurrowStorageTest, Store2LogsWithNoTopics) {
  // given
  const std::string addr{"mytischi"};
  const std::string data1{"achtung"};
  const std::string data2{"semki"};

  const LogData log1{addr, data1, {}};
  const LogData log2{addr, data2, {}};

  // when
  IROHA_ASSERT_RESULT_VALUE(storeLog(log1));
  IROHA_ASSERT_RESULT_VALUE(storeLog(log2));

  // then
  checkLogs({log1, log2});
  for (uint64_t id = 0; id < 2; ++id) {
    auto log = forCallEngineLogs(*common_, callId(), id);
    IROHA_ASSERT_RESULT_VALUE(log);
    ASSERT_TRUE(log.assumeValue());
    EXPECT_EQ(parseLogValue(*log.assumeValue()).data, id == 0 ? data1 : data2);
  }
}

TEST_F(RocksdbBurrowStorageTest, StoreLogWith3Topics) {
  // given
  const std::string addr{"mytischi"};
  const std::string data{"achtung"};
  const std::string topic1{"gop"};
  const std::string topic2{"stop"};
  const std::string topic3{"musorok"};

  const LogData log1{addr, data, {topic1, topic2, topic3}};

  // when
  IROHA_ASSERT_RESULT_VALUE(storeLog(log1));

  // then
  checkLogs({log1});
}
