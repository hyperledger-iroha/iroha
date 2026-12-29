/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#ifndef IROHA_AMETSUCHI_SPECIFIC_QUERY_EXECUTOR_HPP
#define IROHA_AMETSUCHI_SPECIFIC_QUERY_EXECUTOR_HPP

#include <boost/optional/optional_fwd.hpp>
#include <memory>
#include <optional>
#include <utility>

#include "interfaces/common_objects/types.hpp"
#include "interfaces/permissions.hpp"

namespace shared_model {
  namespace interface {
    class Block;
    class Transaction;
    class Query;
    class QueryResponse;
  }  // namespace interface
}  // namespace shared_model

namespace iroha {
  namespace ametsuchi {
    class BlockStorage;

    using QueryExecutorResult =
        std::unique_ptr<shared_model::interface::QueryResponse>;

    /**
     * Executes query variant types
     */
    class SpecificQueryExecutor {
     public:
      virtual ~SpecificQueryExecutor() = default;

      void setReceiptStaging(std::weak_ptr<const BlockStorage> staging) {
        receipt_staging_ = std::move(staging);
      }

      virtual QueryExecutorResult execute(
          const shared_model::interface::Query &qry) = 0;

      virtual bool hasAccountRolePermission(
          shared_model::interface::permissions::Role permission,
          const std::string &account_id) const = 0;

     protected:
      virtual boost::optional<std::unique_ptr<shared_model::interface::Block>>
      fetchQueryBlock(const BlockStorage &store,
                      shared_model::interface::types::HeightType height) const;

      std::unique_ptr<shared_model::interface::Transaction> receiptTransaction(
          const BlockStorage &persistent,
          shared_model::interface::types::HeightType height,
          const shared_model::interface::types::HashType &hash,
          std::optional<size_t> index = std::nullopt) const;

      static const std::string &receiptCaller(
          const shared_model::interface::Transaction &tx,
          shared_model::interface::types::CommandIndexType index);

     private:
      std::weak_ptr<const BlockStorage> receipt_staging_;
    };
  }  // namespace ametsuchi
}  // namespace iroha

#endif  // IROHA_AMETSUCHI_SPECIFIC_QUERY_EXECUTOR_HPP
