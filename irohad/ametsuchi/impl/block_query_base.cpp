/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/block_query_base.hpp"

#include "common/byteutils.hpp"
#include "common/cloneable.hpp"
#include "logger/logger.hpp"
#include "common/std_format.hpp"

namespace iroha::ametsuchi {

  BlockQueryBase::BlockQueryBase(BlockStorage &block_storage,
                                 logger::LoggerPtr log)
      : block_storage_(block_storage), log_(std::move(log)) {}

  boost::optional<std::unique_ptr<shared_model::interface::Block>>
  BlockQueryBase::fetchBlock(
      shared_model::interface::types::HeightType height) const {
    return block_storage_.fetch(height);
  }

  BlockQuery::BlockResult BlockQueryBase::getBlock(
      shared_model::interface::types::HeightType height) {
    auto block = fetchBlock(height);
    if (not block) {
      return expected::makeError(GetBlockError{
          GetBlockError::Code::kNoBlock,
          std::format("Failed to retrieve block with height {}", height)});
    }
    return std::move(*block);
  }

  shared_model::interface::types::HeightType
  BlockQueryBase::getTopBlockHeight() {
    return block_storage_.size();
  }

  void BlockQueryBase::reloadBlockstore() {
    block_storage_.reload();
  }

  std::optional<TxCacheStatusType> BlockQueryBase::checkTxPresence(
      const shared_model::crypto::Hash &hash) {
    int res = -1;
    if (auto status = getTxStatus(hash); !status)
      return std::nullopt;
    else
      res = *status;

    if (res > 0)
      return tx_cache_status_responses::Committed{hash};
    else if (res == 0)
      return tx_cache_status_responses::Rejected{hash};

    return tx_cache_status_responses::Missing{hash};
  }

}  // namespace iroha::ametsuchi
