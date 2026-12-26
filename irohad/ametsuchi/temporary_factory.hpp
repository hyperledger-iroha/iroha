/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#ifndef IROHA_TEMPORARY_FACTORY_HPP
#define IROHA_TEMPORARY_FACTORY_HPP

#include <memory>
#include "common/result.hpp"

namespace shared_model::interface {
  class Block;
}

namespace iroha {
  namespace ametsuchi {

    class CommandExecutor;
    class TemporaryWsv;

    class TemporaryFactory {
     public:
      /**
       * Creates a temporary world state view from the current state.
       * Temporary state will be not committed and will be erased on destructor
       * call.
       * Temporary state might be used for transaction validation.
       * @return A temporary WSV, or nullptr if the current state is unresolved
       * and cannot safely be used for validation.
       */
      virtual std::unique_ptr<TemporaryWsv> createTemporaryWsv(
          std::shared_ptr<CommandExecutor> command_executor) = 0;

      /**
       * Prepare state which was accumulated in temporary WSV.
       * Prepare the block index and tip in the same transaction as the
       * executed commands. None of these changes are visible until commit.
       */
      virtual void prepareBlock(
          std::unique_ptr<TemporaryWsv> wsv,
          const shared_model::interface::Block &block) = 0;

      virtual ~TemporaryFactory() = default;
    };

  }  // namespace ametsuchi
}  // namespace iroha
#endif  // IROHA_TEMPORARY_FACTORY_HPP
