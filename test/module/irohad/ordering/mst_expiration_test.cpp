/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <chrono>
#include <condition_variable>
#include <memory>
#include <mutex>
#include <vector>

#include <gmock/gmock.h>
#include <gtest/gtest.h>

#include "backend/protobuf/proto_proposal_factory.hpp"
#include "datetime/time.hpp"
#include "framework/test_logger.hpp"
#include "interfaces/iroha_internal/transaction_batch_impl.hpp"
#include "main/subscription.hpp"
#include "module/irohad/ametsuchi/ametsuchi_mocks.hpp"
#include "module/irohad/common/validators_config.hpp"
#include "module/irohad/ordering/mst_test_helpers.hpp"
#include "module/shared_model/interface_mocks.hpp"
#include "module/shared_model/validators/validators.hpp"
#include "ordering/impl/batches_cache.hpp"
#include "ordering/impl/on_demand_ordering_service_impl.hpp"

using ::testing::_;
using ::testing::NiceMock;
using ::testing::Return;

namespace {
  using BatchPtr =
      std::shared_ptr<shared_model::interface::TransactionBatch>;

  /// Creates a batch with a single transaction that has fewer signatures
  /// than its quorum, so it is kept in the MST cache.
  BatchPtr makeUnsignedBatch() {
    return makeTestBatch(txBuilder(1, iroha::time::now() - 60000, 2));
  }

  /// Adds one signature, still below quorum=2.
  BatchPtr signOnce(BatchPtr batch) {
    return addSignaturesFromKeyPairs(batch, 0, makeKey());
  }

  /// Subscribes to kOnMstExpiredBatches and collects expired batches.
  /// NOTE: this test binary links async_subscription, so dispatcher
  /// repeat tasks (including the BatchesCache expiration check that runs
  /// every 10 seconds) actually fire, unlike with sync_subscription.
  struct ExpiredBatchesCollector {
    struct State {
      std::mutex mutex;
      std::condition_variable received;
      size_t count = 0;
    };
    std::shared_ptr<State> state = std::make_shared<State>();
    std::shared_ptr<iroha::BaseSubscriber<
        bool,
        std::shared_ptr<shared_model::interface::TransactionBatch>>>
        subscriber;

    ExpiredBatchesCollector() {
      subscriber = iroha::SubscriberCreator<
          bool,
          std::shared_ptr<shared_model::interface::TransactionBatch>>::
          template create<iroha::EventTypes::kOnMstExpiredBatches>(
              iroha::SubscriptionEngineHandlers::kNotifications,
              [state = state](auto &, BatchPtr) {
                std::lock_guard lock(state->mutex);
                ++state->count;
                state->received.notify_one();
              });
    }

    void expectOne() {
      std::unique_lock lock(state->mutex);
      ASSERT_TRUE(state->received.wait_for(
          lock, std::chrono::seconds(25), [&] { return state->count != 0; }));
      EXPECT_EQ(state->count, 1u);
    }

    ~ExpiredBatchesCollector() {
      if (subscriber)
        subscriber->unsubscribe();
    }
  };

  /// Holds the global subscription alive for the test duration and
  /// disposes the async dispatcher (joining its worker threads) on
  /// destruction. Must be declared first so it is destroyed last.
  struct SubscriptionGuard {
    std::shared_ptr<iroha::Subscription> subscription =
        iroha::getSubscription();
    ~SubscriptionGuard() {
      subscription->dispose();
    }
  };
}  // namespace

/**
 * @given BatchesCache constructed with zero expiration range
 * @when an unsigned batch is inserted
 * @then it is expired on the next dispatcher tick and
 * kOnMstExpiredBatches is emitted
 */
TEST(MstExpirationTest, BatchesCacheHonorsCustomExpirationRange) {
  SubscriptionGuard guard;
  ExpiredBatchesCollector collector;

  auto cache = std::make_shared<iroha::ordering::BatchesCache>(
      std::chrono::minutes(0));
  cache->insert(signOnce(makeUnsignedBatch()));

  collector.expectOne();
}

/**
 * @given OnDemandOrderingServiceImpl constructed with zero
 * mst_expiration_time
 * @when an unsigned batch is submitted via onBatches
 * @then it reaches BatchesCache and is expired, proving the constructor
 * parameter is forwarded to the cache
 */
TEST(MstExpirationTest, OrderingServiceForwardsExpirationTime) {
  SubscriptionGuard guard;
  ExpiredBatchesCollector collector;

  auto tx_cache =
      std::make_unique<NiceMock<iroha::ametsuchi::MockTxPresenceCache>>();
  ON_CALL(
      *tx_cache,
      check(
          testing::Matcher<const shared_model::interface::TransactionBatch &>(
              _)))
      .WillByDefault(Return(
          std::vector<iroha::ametsuchi::TxCacheStatusType>{
              iroha::ametsuchi::tx_cache_status_responses::Missing()}));

  auto service = std::make_shared<
      iroha::ordering::OnDemandOrderingServiceImpl>(
      20,
      10,
      std::make_unique<
          shared_model::proto::ProtoProposalFactory<
              shared_model::validation::MockValidator<
                  shared_model::interface::Proposal>>>(
          iroha::test::kTestsValidatorsConfig),
      std::move(tx_cache),
      getTestLogger("MstExpirationTest"),
      5,
      std::chrono::minutes(0));

  service->onBatches({signOnce(makeUnsignedBatch())});

  collector.expectOne();
}

/**
 * @given OnDemandOrderingServiceImpl constructed with mst_enabled=false
 * @when an unsigned batch is submitted via onBatches
 * @then it is not collected in the MST cache and kOnMstExpiredBatches is
 * emitted immediately, without waiting for the expiration tick
 */
TEST(MstExpirationTest, OrderingServiceHonorsMstDisabled) {
  SubscriptionGuard guard;
  ExpiredBatchesCollector collector;

  auto tx_cache =
      std::make_unique<NiceMock<iroha::ametsuchi::MockTxPresenceCache>>();
  ON_CALL(
      *tx_cache,
      check(
          testing::Matcher<const shared_model::interface::TransactionBatch &>(
              _)))
      .WillByDefault(Return(
          std::vector<iroha::ametsuchi::TxCacheStatusType>{
              iroha::ametsuchi::tx_cache_status_responses::Missing()}));

  auto service = std::make_shared<
      iroha::ordering::OnDemandOrderingServiceImpl>(
      20,
      10,
      std::make_unique<
          shared_model::proto::ProtoProposalFactory<
              shared_model::validation::MockValidator<
                  shared_model::interface::Proposal>>>(
          iroha::test::kTestsValidatorsConfig),
      std::move(tx_cache),
      getTestLogger("MstExpirationTest"),
      5,
      std::chrono::minutes(24 * 60),
      false);

  service->onBatches({signOnce(makeUnsignedBatch())});

  collector.expectOne();
}
