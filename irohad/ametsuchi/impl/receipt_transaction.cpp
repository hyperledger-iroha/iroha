/**
 * SPDX-License-Identifier: Apache-2.0
 */

#include <stdexcept>

#include "ametsuchi/block_storage.hpp"
#include "ametsuchi/specific_query_executor.hpp"
#include "interfaces/commands/call_engine.hpp"
#include "interfaces/commands/command.hpp"
#include "interfaces/transaction.hpp"

namespace iroha::ametsuchi {
  using namespace shared_model::interface;

  boost::optional<std::unique_ptr<Block>>
  SpecificQueryExecutor::fetchQueryBlock(const BlockStorage &store,
                                         types::HeightType height) const {
    return store.fetch(height);
  }

  std::unique_ptr<Transaction> SpecificQueryExecutor::receiptTransaction(
      const BlockStorage &persistent,
      types::HeightType height,
      const types::HashType &hash,
      std::optional<size_t> index) const {
    // A native call can read a preceding block in the same catch-up commit.
    const auto staging = receipt_staging_.lock();
    auto block = staging ? fetchQueryBlock(*staging, height) : boost::none;
    if (!block)
      block = fetchQueryBlock(persistent, height);
    if (block && *block) {
      const auto transactions = (*block)->transactions();
      if (index) {
        if (*index < transactions.size() && transactions[*index].hash() == hash)
          return clone(transactions[*index]);
      } else {
        for (const auto &tx : transactions)
          if (tx.hash() == hash)
            return clone(tx);
      }
    }
    throw std::runtime_error(
        std::format("Cannot resolve receipt transaction {} in block {}",
                    hash.hex(),
                    height));
  }

  const std::string &SpecificQueryExecutor::receiptCaller(
      const Transaction &tx, types::CommandIndexType index) {
    const auto commands = tx.commands();
    if (index >= 0 && static_cast<size_t>(index) < commands.size()) {
      if (auto call = std::get_if<std::reference_wrapper<const CallEngine>>(
              &commands[index].get()))
        return call->get().caller();
    }
    throw std::runtime_error(
        std::format("Receipt does not reference a CallEngine command: {} at {}",
                    tx.hash().hex(),
                    index));
  }
}  // namespace iroha::ametsuchi
