/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/rocksdb_indexer.hpp"


#include "ametsuchi/impl/rocksdb_common.hpp"
#include "common/to_lower.hpp"
#include "cryptography/hash.hpp"
#include "common/std_format.hpp"

using namespace iroha::ametsuchi;
using namespace shared_model::interface::types;

RocksDBIndexer::RocksDBIndexer(std::shared_ptr<RocksDBContext> db_context)
    : db_context_(std::move(db_context)) {}

void RocksDBIndexer::txHashStatus(const TxPosition &position,
                                  TimestampType const ts,
                                  const HashType &tx_hash,
                                  std::optional<std::string_view> creator) {
  RocksDbCommon common(db_context_);
  common.valueBuffer() = std::format(
      "{}#{}#{}#{}", creator ? "T" : "", position.height, position.index, ts);
  if (creator) {
    common.valueBuffer() += '#';
    common.valueBuffer() += *creator;
  }

  forTransactionStatus<kDbOperation::kPut>(common, tx_hash);

  if (creator) {
    uint64_t txs_count = 0ull;
    if (auto result =
            forTxsTotalCount<kDbOperation::kGet, kDbEntry::kCanExist>(common);
        expected::hasValue(result) && result.assumeValue())
      txs_count = *result.assumeValue();

    common.encode(txs_count + 1ull);
    forTxsTotalCount<kDbOperation::kPut>(common);
  }
}

void RocksDBIndexer::committedTxHash(
    const TxPosition &position,
    shared_model::interface::types::TimestampType const ts,
    const HashType &committed_tx_hash,
    const AccountIdType &creator) {
  txHashStatus(position, ts, committed_tx_hash, creator);
}

void RocksDBIndexer::rejectedTxHash(
    const TxPosition &position,
    shared_model::interface::types::TimestampType const ts,
    const HashType &rejected_tx_hash) {
  txHashStatus(position, ts, rejected_tx_hash, std::nullopt);
}

void RocksDBIndexer::txPositions(
    shared_model::interface::types::AccountIdType const &account,
    HashType const &hash,
    boost::optional<AssetIdType> &&asset_id,
    TimestampType const ts,
    TxPosition const &position) {
  RocksDbCommon common(db_context_);

  if (auto res = forTransactionByPosition<kDbOperation::kCheck,
                                          kDbEntry::kMustNotExist>(
          common, account, ts, position.height, position.index);
      expected::hasError(res))
    return;

  std::string h_hex;
  common.valueBuffer().assign(std::format(
      "{}%{}", asset_id ? *asset_id : "", toLowerAppend(hash.hex(), h_hex)));

  forTransactionByPosition<kDbOperation::kPut>(
      common, account, ts, position.height, position.index);
  forTransactionByTimestamp<kDbOperation::kPut>(
      common, account, ts, position.height, position.index);

  uint64_t txs_count = 0ull;
  if (auto result = forTxsTotalCount<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, account);
      expected::hasValue(result) && result.assumeValue())
    txs_count = *result.assumeValue();

  common.encode(txs_count + 1ull);
  forTxsTotalCount<kDbOperation::kPut>(common, account);
}

iroha::expected::Result<void, std::string> RocksDBIndexer::flush() {
  return {};
}
