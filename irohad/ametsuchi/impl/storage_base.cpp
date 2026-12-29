/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/storage_base.hpp"

#include <algorithm>
#include <utility>
#include <vector>

#include "ametsuchi/impl/block_index_impl.hpp"
#include "ametsuchi/impl/peer_query_wsv.hpp"
#include "ametsuchi/impl/postgres_indexer.hpp"
#include "ametsuchi/impl/postgres_wsv_query.hpp"
#include "ametsuchi/impl/temporary_wsv_impl.hpp"
#include "ametsuchi/ledger_state.hpp"
#include "ametsuchi/tx_executor.hpp"
#include "common/result.hpp"
#include "common/result_try.hpp"
#include "logger/logger.hpp"
#include "logger/logger_manager.hpp"
#include "main/subscription.hpp"
#include "common/std_format.hpp"

namespace iroha::ametsuchi {

  boost::optional<std::shared_ptr<PeerQuery>> StorageBase::createPeerQuery()
      const {
    auto wsv = getWsvQuery();
    if (not wsv) {
      return boost::none;
    }
    return boost::make_optional<std::shared_ptr<PeerQuery>>(
        std::make_shared<PeerQueryWsv>(wsv));
  }

  expected::Result<void, std::string> StorageBase::dropBlockStorage() {
    log_->info("drop block storage");
    block_store_->clear();
    return iroha::expected::Value<void>{};
  }

  boost::optional<std::shared_ptr<const iroha::LedgerState>>
  StorageBase::getLedgerState() const {
    return ledger_state_;
  }

  StorageBase::StorageBase(
      boost::optional<std::shared_ptr<const iroha::LedgerState>> ledger_state,
      std::shared_ptr<BlockStorage> block_store,
      std::shared_ptr<shared_model::interface::PermissionToString>
          perm_converter,
      std::shared_ptr<PendingTransactionStorage> pending_txs_storage,
      std::shared_ptr<shared_model::interface::QueryResponseFactory>
          query_response_factory,
      std::unique_ptr<BlockStorageFactory> temporary_block_storage_factory,
      std::optional<std::reference_wrapper<const VmCaller>> vm_caller_ref,
      logger::LoggerManagerTreePtr log_manager,
      std::string const &prepared_block_name,
      std::function<void(std::shared_ptr<shared_model::interface::Block const>)>
          callback,
      bool prepared_blocks_enabled)
      : block_store_(std::move(block_store)),
        callback_(std::move(callback)),
        perm_converter_(std::move(perm_converter)),
        pending_txs_storage_(std::move(pending_txs_storage)),
        query_response_factory_(std::move(query_response_factory)),
        temporary_block_storage_factory_(
            std::move(temporary_block_storage_factory)),
        vm_caller_ref_(std::move(vm_caller_ref)),
        log_manager_(std::move(log_manager)),
        log_(log_manager_->getLogger()),
        ledger_state_(std::move(ledger_state)),
        prepared_blocks_enabled_(prepared_blocks_enabled),
        prepared_block_name_(prepared_block_name) {}

  StorageBase::StoreBlockResult StorageBase::storeBlock(
      std::shared_ptr<const shared_model::interface::Block> block) {
    if (blockStore()->insert(block)) {
      callback_(block);
      return {};
    }
    return expected::makeError("Block insertion to storage failed");
  }

  bool StorageBase::preparedCommitEnabled() const {
    return prepared_blocks_enabled_
        and prepared_state_ == PreparedState::kPrepared;
  }

  StorageBase::~StorageBase() {}

  expected::Result<void, std::string> StorageBase::insertBlock(
      std::shared_ptr<const shared_model::interface::Block> block) {
    log_->info("create mutable storage");
    IROHA_EXPECTED_TRY_GET_VALUE(command_executor, createCommandExecutor());
    IROHA_EXPECTED_TRY_GET_VALUE(
        mutable_storage, createMutableStorage(std::move(command_executor)));
    const bool is_inserted = mutable_storage->apply(block);
    if (!is_inserted)
      return "Stateful validation failed.";
    IROHA_EXPECTED_ERROR_CHECK(commit(std::move(mutable_storage)));
    return {};
  }

  CommitResult StorageBase::commit(
      std::unique_ptr<MutableStorage> mutable_storage) {
    auto idle = PreparedState::kNone;
    if (not prepared_state_.compare_exchange_strong(
            idle, PreparedState::kCommitting)) {
      return "Transaction unresolved. Recover the WSV before committing.";
    }
    const auto previous = ledgerState();
    auto outcome = std::move(*mutable_storage).commit(*blockStore());
    if (expected::hasError(outcome)) {
      auto error = std::move(outcome).assumeError();
      if (not error.outcome_unknown) {
        prepared_state_ = PreparedState::kNone;
      }
      return std::move(error.message);
    }
    auto result = std::move(outcome).assumeValue();
    ledgerState(result.ledger_state);
    prepared_state_ = PreparedState::kNone;
    // The restorer's no-op staging store reindexes existing blocks without
    // publishing them as new commits.
    if (result.block_storage->size() != 0) {
      IROHA_EXPECTED_ERROR_CHECK(notifyCommittedBlocks(
          *blockStore(), *result.block_storage,
          previous ? (*previous)->top_block_info.height : 0,
          result.ledger_state->top_block_info.height, callback_));
    }
    return expected::makeValue(std::move(result.ledger_state));
  }

  expected::Result<void, std::string> notifyCommittedBlocks(
      const BlockStorage &persistent, const BlockStorage &staged,
      shared_model::interface::types::HeightType previous,
      shared_model::interface::types::HeightType top,
      const CommitCallback &notify) {
    using shared_model::interface::types::HeightType;
    while (previous < top) {
      const size_t count = std::min<HeightType>(top - previous, kBlockFetchBatchSize);
      std::vector<HeightType> batch;
      batch.reserve(count);
      for (size_t i = 0; i < count; ++i)
        batch.push_back(++previous);
      auto blocks = persistent.fetchBlocks(batch);
      for (auto height : batch) {
        auto it = blocks.find(height);
        if (it != blocks.end()) {
          notify(std::move(it->second));
        } else if (auto block = staged.fetch(height)) {
          notify(std::move(*block));
        } else {
          return std::format("Committed block {} unavailable in persistent and staged storage", height);
        }
      }
    }
    return {};
  }

  void StorageBase::prepareBlockImpl(
      std::unique_ptr<TemporaryWsv> wsv,
      const shared_model::interface::Block &block,
      WsvCommand &wsv_command,
      std::unique_ptr<Indexer> indexer) {
    if (not prepared_blocks_enabled_) {
      log()->warn("prepared blocks are not enabled");
      return;
    }
    auto idle = PreparedState::kNone;
    if (not prepared_state_.compare_exchange_strong(
            idle, PreparedState::kPreparing)) {
      log()->warn("Another transaction is already in progress");
    } else {
      bool prepare_attempted = false;
      try {
        // Restart uses this tip to decide which persistent blocks to replay.
        // Make it durable at exactly the same point as the balance changes.
        prepared_top_ = TopBlockInfo{block.height(), block.hash()};
        BlockIndexImpl block_index(
            std::move(indexer),
            logManager()->getChild("BlockIndex")->getLogger());
        if (not block_index.index(block)) {
          prepared_state_ = PreparedState::kNone;
          return;
        }
        if (auto e = expected::resultToOptionalError(
                wsv_command.setTopBlockInfo(prepared_top_))) {
          log()->warn("failed to prepare block tip: {}", e.value());
          prepared_state_ = PreparedState::kNone;
          return;
        }
        prepare_attempted = true;
        wsv->getDbTransaction().prepare(prepared_block_name_);
      } catch (const std::exception &e) {
        prepared_state_ = prepare_attempted ? PreparedState::kPrepareUncertain
                                            : PreparedState::kNone;
        log()->warn("failed to prepare state: {}", e.what());
        return;
      }
      prepared_state_ = PreparedState::kPrepared;
      log()->info("state prepared successfully");
    }
  }

  CommitResult StorageBase::commitPreparedImpl(
      std::shared_ptr<const shared_model::interface::Block> block,
      DatabaseTransaction &db_context,
      WsvQuery &wsv_query) {
    if (not prepared_blocks_enabled_) {
      return expected::makeError(
          std::string{"prepared blocks are not enabled"});
    }

    if (prepared_state_ != PreparedState::kPrepared) {
      return expected::makeError("there are no prepared blocks");
    }

    if (block->height() != prepared_top_.height
        or block->hash() != prepared_top_.top_hash) {
      return "Block does not match the prepared state.";
    }

    log()->info("applying prepared block");

    try {
      if (not blockStore()->insert(block)) {
        return std::format("Failed to insert block {}", *block);
      }

      // From here on a retry must never execute this block again against
      // the old ledger state, even if the database reply is lost.
      prepared_state_ = PreparedState::kCommitting;
      db_context.commitPrepared(prepared_block_name_);

      boost::optional<
          std::vector<std::shared_ptr<shared_model::interface::Peer>>>
          opt_ledger_peers[] = {wsv_query.getPeers(false),  // peers
                                wsv_query.getPeers(true)};  // syncing peers
      for (auto &peer_list : opt_ledger_peers)
        if (!peer_list)
          return expected::makeError(
              std::string{"Prepared block committed, but ledger peers are unavailable."});

      ledgerState(
          std::make_shared<const LedgerState>(std::move(*(opt_ledger_peers[0])),
                                              std::move(*(opt_ledger_peers[1])),
                                              block->height(),
                                              block->hash()));
      prepared_state_ = PreparedState::kNone;
      callback_(block);
      return expected::makeValue(ledgerState().value());
    } catch (const std::exception &e) {
      std::string msg(std::format("failed to apply prepared block {}: {}",
                                  block->hash().hex(),
                                  e.what()));
      return expected::makeError(msg);
    }
  }

}  // namespace iroha::ametsuchi
