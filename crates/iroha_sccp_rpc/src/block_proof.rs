//! Receipt and transaction proofs rebuilt from untrusted answers about one block.
//!
//! No provider serves these proofs, so the whole trie is rebuilt from its values
//! and must end at the root in the block's header. Only a 32-byte reference per
//! unrelated value is retained, and one value is held at a time.
//!
//! Three rules let a build finish in spite of unreliable endpoints:
//!
//! - One bulk request fills as many leaves as it can. What it leaves out,
//!   because an endpoint does not serve it, breaks off or refuses its size, is
//!   read value by value.
//! - A value that one endpoint lacks or serves malformed is asked of the next
//!   one. The finished leaves are kept.
//! - Receipts carry no hash of their own, so a wrong one shows only at the root.
//!   The build then starts over at the next endpoint, at most once per endpoint,
//!   without the bulk request, which could lead to the same answer again.

use std::{cell::RefCell, collections::BTreeMap, num::NonZeroU32, time::Instant};

use iroha_sccp::{
    ethereum_source::{
        EthereumMptRoleV1, EthereumNativeMptProofV1, MAX_MPT_NODE_BYTES, MAX_MPT_PROOF_BYTES,
        rlp_encode_u64, verify_mpt_inclusion_ref,
    },
    v1::hashes::keccak256,
};
use norito::json::Value;

use crate::{
    SourceSelection,
    evm::{EvmBlock, EvmClient, format_data, format_quantity},
    http::{
        JSON_RPC_UNSUPPORTED_CODES, JsonRpcCall, MAX_JSON_RPC_BATCH, RpcError, invalid_response,
    },
    limits::EVM_BLOCK_TRANSACTIONS,
    receipt_stream::{
        self, ReceiptPosition,
        leaf::{self, ReceiptLeaf, ReceiptValue},
    },
    receipt_trie::Trie,
};

/// Encoded logs of one unrelated receipt held in memory. Every receipt of a
/// transaction under the EIP-7825 gas cap fits (2^24 gas at 8 gas per log byte
/// is 2 MiB). Larger ones, which the chains accepted before that cap, are
/// hashed in a second read instead, so this bounds memory and not validity.
const RECEIPT_SPOOL_BYTES: usize = 4 * 1024 * 1024;
/// Largest signed transaction. EIP-7934 limits the RLP of a whole Ethereum
/// block to this size. On both chains calldata costs at least 4 gas per byte,
/// which keeps a transaction under the EIP-7825 gas cap below 4 MiB.
const RAW_TRANSACTION_BYTES: usize = 10 * 1024 * 1024;
/// Missing values from which a bulk request is worth trying, given that the
/// endpoint may refuse it.
const BULK_VALUES: usize = 8;

/// A trie under construction and the values it still lacks.
struct Build<'a> {
    block: &'a EvmBlock,
    target: u64,
    limit: usize,
    trie: Trie,
    missing: BTreeMap<&'a [u8; 32], u64>,
    /// Digest of the selected value, which the finished proof must open.
    selected: Option<[u8; 32]>,
}

impl<'a> Build<'a> {
    fn new(block: &'a EvmBlock, target: u64, limit: usize) -> Result<Self, RpcError> {
        let count = block.transactions.len();
        if usize::try_from(target).map_or(true, |target| target >= count) {
            return Err(RpcError::InvalidRequest(
                "the proof target is outside the selected block".into(),
            ));
        }
        if limit == 0 || limit > MAX_MPT_PROOF_BYTES {
            return Err(RpcError::InvalidRequest(
                "the proof byte limit is outside the native MPT bounds".into(),
            ));
        }
        if count > EVM_BLOCK_TRANSACTIONS {
            return Err(invalid_response(
                "the block lists more transactions than a block can hold",
            ));
        }
        let missing: BTreeMap<_, _> = block.transactions.iter().zip(0..).collect();
        if missing.len() != count {
            return Err(invalid_response("the block repeats a transaction hash"));
        }
        Ok(Self {
            block,
            target,
            limit,
            trie: Trie::new(count, target, limit)?,
            missing,
            selected: None,
        })
    }

    /// The missing values in block order, the selected one first: if it does
    /// not fit the proof, nothing else needs to be read.
    fn pending(&self) -> Vec<(u64, &'a [u8; 32])> {
        let mut pending: Vec<_> = self.missing.iter().map(|(hash, at)| (*at, *hash)).collect();
        pending.sort_unstable_by_key(|(index, _)| (*index != self.target, *index));
        pending
    }

    fn selected_hash(&self) -> &'a [u8; 32] {
        &self.block.transactions[self.target as usize]
    }

    /// Room for the value of `hash`: the selected one has to fit one proof node.
    fn room(&self, hash: &[u8; 32], unrelated: usize) -> usize {
        if hash == self.selected_hash() {
            self.limit.min(MAX_MPT_NODE_BYTES)
        } else {
            unrelated
        }
    }

    fn insert(&mut self, hash: &[u8; 32], value: &[u8]) -> Result<(), RpcError> {
        // A value can arrive twice, from a bulk answer that broke off and from
        // the next endpoint. The first one stays.
        let Some(index) = self.missing.remove(hash) else {
            return Ok(());
        };
        if index == self.target {
            self.selected = Some(keccak256(&[value]));
        }
        self.trie.insert(index, value)
    }

    fn insert_hash(&mut self, hash: &[u8; 32], node: [u8; 32]) -> Result<(), RpcError> {
        let Some(index) = self.missing.remove(hash) else {
            return Ok(());
        };
        self.trie.insert_hash(index, node)
    }

    /// Check the rebuilt root and that the proof opens the selected value.
    fn finish(
        self,
        root: [u8; 32],
        role: EthereumMptRoleV1,
    ) -> Result<EthereumNativeMptProofV1, RpcError> {
        let (rebuilt, proof) = self.trie.finish()?;
        if rebuilt != root {
            return Err(RpcError::Inconsistent {
                detail: format!(
                    "the served values do not rebuild the {role:?} root of block {}",
                    self.block.header.number
                ),
            });
        }
        let opened = verify_mpt_inclusion_ref(root, &rlp_encode_u64(self.target), &proof, role)
            .map_err(|error| {
                invalid_response(format!("the proof is outside the native bounds: {error}"))
            })?;
        if Some(keccak256(&[opened])) != self.selected {
            return Err(invalid_response("the proof opens a different value"));
        }
        Ok(proof)
    }
}

/// Whether `position` is where `block` lists its transaction.
fn check_position(block: &EvmBlock, position: &ReceiptPosition) -> Result<(), RpcError> {
    let listed = usize::try_from(position.transaction_index)
        .ok()
        .and_then(|index| block.transactions.get(index));
    if listed != Some(&position.transaction_hash)
        || position.block_hash != block.header.hash
        || position.block_number != block.header.number
    {
        return Err(invalid_response(
            "a receipt differs from the selected block or its transaction order",
        ));
    }
    Ok(())
}

/// Proof of the receipt at `target` under the receipts root of `block`.
pub(crate) fn receipt(
    client: &EvmClient,
    block: &EvmBlock,
    target: u64,
    limit: usize,
) -> Result<EthereumNativeMptProofV1, RpcError> {
    let endpoints = client.transport().endpoints();
    let first = endpoints.selection();
    let mut passes = 0;
    // Each endpoint starts one pass that reads the values singly.
    let mut last = endpoints.selections();
    loop {
        let build = RefCell::new(Build::new(block, target, limit)?);
        read_receipt(client, &build, block.transactions[target as usize])?;
        if passes == 0 && build.borrow().missing.len() >= BULK_VALUES {
            read_block_receipts(client, &build)?;
            last += 1;
        }
        let pending = build.borrow().pending();
        for (_, hash) in pending {
            read_receipt(client, &build, *hash)?;
        }
        let root = block.header.receipts_root;
        match build.into_inner().finish(root, EthereumMptRoleV1::Receipt) {
            Err(RpcError::Inconsistent { .. }) if passes + 1 < last => {
                passes += 1;
                endpoints.select(first + passes);
            }
            result => return result,
        }
    }
}

/// Fill what one `eth_getBlockReceipts` answer per endpoint can. Only a spent
/// poll budget fails the build here.
fn read_block_receipts(client: &EvmClient, build: &RefCell<Build<'_>>) -> Result<(), RpcError> {
    let block = build.borrow().block;
    let answer = client.transport().stream(
        "eth_getBlockReceipts",
        vec![Value::from(format_quantity(block.header.number))],
        Some(NonZeroU32::MIN),
        |input, id, endpoint| {
            receipt_stream::visit_block_receipts(
                input,
                id,
                endpoint,
                RECEIPT_SPOOL_BYTES,
                |ReceiptLeaf { position, value }| {
                    check_position(block, &position)?;
                    match value {
                        ReceiptValue::Bytes(bytes) => build
                            .borrow_mut()
                            .insert(&position.transaction_hash, &bytes),
                        // Hashing it takes a second read of this receipt only.
                        ReceiptValue::Outline(_) => Ok(()),
                    }
                },
            )
        },
    );
    match answer {
        Err(error @ RpcError::BudgetExhausted { .. }) => Err(error),
        Ok(_) | Err(_) => Ok(()),
    }
}

/// Read one receipt into its leaf, asking each endpoint until one has it.
fn read_receipt(
    client: &EvmClient,
    build: &RefCell<Build<'_>>,
    hash: [u8; 32],
) -> Result<(), RpcError> {
    enum Read {
        Value(Vec<u8>),
        Node([u8; 32]),
    }
    let (block, selected, room) = {
        let build = build.borrow();
        (
            build.block,
            *build.selected_hash() == hash,
            build.room(&hash, RECEIPT_SPOOL_BYTES),
        )
    };
    let transport = client.transport();
    let request = || vec![Value::from(format_data(&hash))];
    let read = transport.ask_each(|| {
        let first = transport.stream(
            "eth_getTransactionReceipt",
            request(),
            None,
            |input, id, endpoint| {
                let leaf = leaf::decode(input, id, endpoint, room)?;
                if let Some(ReceiptLeaf { position, value }) = &leaf {
                    check_position(block, position)?;
                    if position.transaction_hash != hash {
                        return Err(invalid_response(
                            "a receipt answers for another transaction",
                        ));
                    }
                    if let ReceiptValue::Outline(outline) = value
                        && selected
                    {
                        return Err(invalid_response(format!(
                            "the selected receipt has {} bytes, more than the {room} its proof \
                             may carry",
                            outline.len()
                        )));
                    }
                }
                Ok(leaf)
            },
        )?;
        let Some(ReceiptLeaf { position, value }) = first else {
            return Ok(None);
        };
        let outline = match value {
            ReceiptValue::Bytes(bytes) => return Ok(Some(Read::Value(bytes))),
            ReceiptValue::Outline(outline) => outline,
        };
        let prefix = build
            .borrow()
            .trie
            .leaf_prefix(position.transaction_index, outline.len())?;
        let node = transport.stream(
            "eth_getTransactionReceipt",
            request(),
            None,
            |input, id, endpoint| leaf::hash(input, id, endpoint, room, &prefix, &outline),
        )?;
        Ok(node.map(Read::Node))
    })?;
    let mut build = build.borrow_mut();
    match read {
        Some(Read::Value(value)) => build.insert(&hash, &value),
        Some(Read::Node(node)) => build.insert_hash(&hash, node),
        None => Err(invalid_response(format!(
            "no endpoint has the receipt of transaction {} in block {}",
            format_data(&hash),
            block.header.number
        ))),
    }
}

/// Proof of the signed transaction at `target` under the transactions root of
/// `block`. Every value is checked against its hash as it arrives, so a root
/// that does not match means the block itself was misreported.
pub(crate) fn transaction(
    client: &EvmClient,
    block: &EvmBlock,
    target: u64,
    limit: usize,
) -> Result<EthereumNativeMptProofV1, RpcError> {
    let deadline = client.transport().budget().deadline().ok_or_else(|| {
        RpcError::InvalidRequest("transaction proof requires an active poll deadline".into())
    })?;
    let build = Build::new(block, target, limit)?;
    crate::builders::ethereum::checked_header_rlp(block)
        .map_err(|_| invalid_response("transaction block header does not match its hash"))?;
    if Instant::now() >= deadline {
        return Err(RpcError::BudgetExhausted {
            failures: Vec::new(),
        });
    }
    let build = RefCell::new(build);
    read_transaction(client, &build, &block.transactions[target as usize])?;
    // Endpoints cap batches by calls, size or cost and report that in many
    // ways. A batch that yields nothing is halved until single calls remain.
    let pending = build.borrow().pending();
    let mut rest = &pending[..];
    let mut size = MAX_JSON_RPC_BATCH;
    while !rest.is_empty() {
        if rest.len() < BULK_VALUES {
            size = 1;
        }
        let (batch, after) = rest.split_at(size.min(rest.len()));
        if size > 1 && !read_transactions(client, &build, batch)? {
            size /= 2;
            continue;
        }
        for (_, hash) in batch {
            if build.borrow().missing.contains_key(hash) {
                read_transaction(client, &build, hash)?;
            }
        }
        rest = after;
    }
    build.into_inner().finish(
        block.header.transactions_root,
        EthereumMptRoleV1::Transaction,
    )
}

/// Read one batch and report whether it yielded anything. Only a spent poll
/// budget fails the build here.
fn read_transactions(
    client: &EvmClient,
    build: &RefCell<Build<'_>>,
    pending: &[(u64, &[u8; 32])],
) -> Result<bool, RpcError> {
    let before = build.borrow().missing.len();
    let calls = pending
        .iter()
        .map(|(_, hash)| {
            JsonRpcCall::new(
                "eth_getRawTransactionByHash",
                vec![Value::from(format_data(*hash))],
            )
        })
        .collect();
    let answer = client.transport().stream_batch(calls, |input, endpoint| {
        receipt_stream::visit_raw_transactions(input, endpoint, RAW_TRANSACTION_BYTES, |raw| {
            build.borrow_mut().insert(&keccak256(&[&raw]), &raw)
        })
    });
    match answer {
        Err(error @ RpcError::BudgetExhausted { .. }) => Err(error),
        Ok(()) | Err(_) => Ok(build.borrow().missing.len() < before),
    }
}

/// Read one signed transaction into its leaf, asking each endpoint until one
/// has it.
fn read_transaction(
    client: &EvmClient,
    build: &RefCell<Build<'_>>,
    hash: &[u8; 32],
) -> Result<(), RpcError> {
    let room = build.borrow().room(hash, RAW_TRANSACTION_BYTES);
    let raw = client
        .transport()
        .ask_each(|| client.raw_transaction_bounded(hash, room))
        .map_err(raw_method_error)?
        .ok_or_else(|| {
            invalid_response(format!(
                "no endpoint has the signed transaction {}",
                format_data(hash)
            ))
        })?;
    build.borrow_mut().insert(hash, &raw)
}

fn raw_method_error(error: RpcError) -> RpcError {
    let unsupported = |error: &RpcError| matches!(error, RpcError::JsonRpc { code, .. } if JSON_RPC_UNSUPPORTED_CODES.contains(code));
    if unsupported(&error)
        || matches!(&error, RpcError::Exhausted { failures }
            if !failures.is_empty() && failures.iter().all(|failure| unsupported(&failure.error)))
    {
        return invalid_response(
            "eth_getRawTransactionByHash is required for an authenticated transaction proof; \
             the configured endpoints do not support this method",
        );
    }
    error
}
