#pragma once

#include "transaction.pb.h"
#include <endpoint.pb.h>
#include <stdexcept>
#include <vector>
#include "cryptography/ed25519_sha3_impl/internal/sha3_hash.hpp"


namespace iroha_lib {

using namespace iroha::protocol;
using iroha::protocol::Transaction_Payload_BatchMeta_BatchType;

class TxBatch {

public:
    Transaction_Payload_BatchMeta_BatchType getBatchType(bool atomic) const
    {
        return atomic ? Transaction_Payload_BatchMeta_BatchType_ATOMIC
                      : Transaction_Payload_BatchMeta_BatchType_ORDERED;
    }

    // Existing callers may ignore the return value and sign the input vector.
    TxList batch(std::vector<Transaction>& transactions, bool atomic = true)
    {
        auto list = batchCopy(transactions, atomic);
        for (int i = 0; i < list.transactions_size(); ++i) {
            transactions[i].mutable_payload()->mutable_batch()->CopyFrom(
                        list.transactions(i).payload().batch());
        }
        return list;
    }

    // Copies unsigned transactions; sign the returned list, not the originals.
    [[nodiscard]] TxList batchCopy(const std::vector<Transaction>& transactions,
                                   bool atomic = true) const
    {
        TxList tx_list;

        Transaction::Payload::BatchMeta meta;
        meta.set_type(getBatchType(atomic));
        for (const auto& tx : transactions) {
            if (tx.signatures_size() > 0) {
                throw std::invalid_argument(
                        "Transactions must be batched before signing: "
                        "batch meta is part of the signed payload");
            }
            *meta.add_reduced_hashes() = iroha::sha3_256(
                        tx.payload().reduced_payload().SerializeAsString())
                    .to_hexstring();
        }

        for (const auto& tx : transactions) {
            auto* batched_tx = tx_list.add_transactions();
            batched_tx->CopyFrom(tx);
            batched_tx->mutable_payload()->mutable_batch()->CopyFrom(meta);
        }
        return tx_list;
    }
};

}

