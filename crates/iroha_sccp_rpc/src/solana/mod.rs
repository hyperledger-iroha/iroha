//! Solana access (`specs/sccp_solana.md` §5.6).
//!
//! - [`SolanaClient`]: the JSON-RPC calls that name accounts, transactions, blocks and nodes;
//! - [`repair`]: the UDP repair protocol of the validators. It serves the shreds of a block,
//!   which no RPC node does, and with them the finality certificates that blocks carry;
//! - [`SolanaBridgeObservation`]: the bridge account of a route;
//! - [`base58`]: the text form of Solana keys and hashes.
//!
//! Proof verification is not done here. The Solana light client in `iroha_sccp` checks every
//! byte that this module returns.

use std::net::SocketAddrV4;

use base64::Engine as _;
use norito::json::{Map, Value};

use crate::{
    HttpTransport, RpcError,
    http::{
        JsonRpcCall, MAX_JSON_RPC_BATCH, expect_object, invalid_response, optional, optional_array,
        required, required_array, required_str,
    },
};

pub mod base58;
mod bridge;
pub mod repair;

pub use bridge::SolanaBridgeObservation;
pub use repair::{RepairClient, RepairError, RepairPeer};

/// Most accounts of one `getMultipleAccounts` call.
const ACCOUNTS_PER_CALL: usize = 100;
/// Transactions of one `getSignaturesForAddress` page.
const SIGNATURES_PER_PAGE: usize = 1_000;
/// Newest version of transactions that [`SolanaTransaction`] can hold.
const NEWEST_VERSION: u64 = 1;
/// Version of transactions up to which a node shall answer. It refuses a whole transaction, and
/// even a block without its transactions, that has a later one.
const ANY_VERSION: u64 = 255;

/// How settled the state is that an RPC node reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commitment {
    /// Blocks that validators voted for.
    Confirmed,
    /// Finalized blocks.
    Finalized,
}

impl Commitment {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Finalized => "finalized",
        }
    }
}

/// A finalized transaction that names an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolanaSignature {
    /// Its first signature, in base58.
    pub signature: String,
    /// Slot of its block.
    pub slot: u64,
    /// Whether it failed.
    pub failed: bool,
}

/// An instruction with its accounts resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolanaInstruction {
    /// The program that ran it.
    pub program: [u8; 32],
    /// Its accounts.
    pub accounts: Vec<[u8; 32]>,
    /// Its data.
    pub data: Vec<u8>,
}

/// A finalized transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolanaTransaction {
    /// Slot of its block.
    pub slot: u64,
    /// Its instructions, then those that programs called, or `None` if its version is not known
    /// here.
    pub instructions: Option<Vec<SolanaInstruction>>,
}

/// An account, or the part of it that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolanaAccount {
    /// The program that owns it.
    pub owner: [u8; 32],
    /// Its data.
    pub data: Vec<u8>,
}

/// The Solana JSON-RPC client.
#[derive(Debug)]
pub struct SolanaClient {
    transport: HttpTransport,
}

fn config(commitment: Commitment, more: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut map = Map::new();
    map.insert("commitment".to_owned(), Value::from(commitment.as_str()));
    for (key, value) in more {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

fn key_param(key: &[u8; 32]) -> Value {
    Value::from(base58::encode(key))
}

/// The 32-byte key or hash in `value`.
fn key(value: &Value, what: &str) -> Result<[u8; 32], RpcError> {
    value
        .as_str()
        .and_then(base58::decode_key)
        .ok_or_else(|| invalid_response(format!("{what} is not a base58 key")))
}

fn number(value: &Value, what: &str) -> Result<u64, RpcError> {
    value
        .as_u64()
        .ok_or_else(|| invalid_response(format!("{what} is not a number")))
}

fn keys(values: &[Value], what: &str) -> Result<Vec<[u8; 32]>, RpcError> {
    values.iter().map(|value| key(value, what)).collect()
}

impl SolanaClient {
    /// A client over `transport`.
    #[must_use]
    pub const fn new(transport: HttpTransport) -> Self {
        Self { transport }
    }

    /// The transport.
    #[must_use]
    pub const fn transport(&self) -> &HttpTransport {
        &self.transport
    }

    /// The newest slot at `commitment` and the cluster's genesis hash.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn head(&self, commitment: Commitment) -> Result<(u64, [u8; 32]), RpcError> {
        let calls = vec![
            JsonRpcCall::new("getSlot", vec![config(commitment, [])]),
            JsonRpcCall::new("getGenesisHash", Vec::new()),
        ];
        self.transport
            .json_rpc_batch_then(calls, None, |mut answers| {
                let genesis = answers.pop().transpose()?.unwrap_or(Value::Null);
                let slot = answers.pop().transpose()?.unwrap_or(Value::Null);
                Ok((number(&slot, "getSlot")?, key(&genesis, "getGenesisHash")?))
            })
    }

    /// The slots from `first` to `last` that hold a block, in order.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn blocks(
        &self,
        first: u64,
        last: u64,
        commitment: Commitment,
    ) -> Result<Vec<u64>, RpcError> {
        self.transport.json_rpc_then(
            "getBlocks",
            vec![
                Value::from(first),
                Value::from(last),
                config(commitment, []),
            ],
            |value| {
                let slots = value
                    .as_array()
                    .ok_or_else(|| invalid_response("getBlocks is not an array"))?
                    .iter()
                    .map(|slot| number(slot, "a slot"))
                    .collect::<Result<Vec<_>, _>>()?;
                let ordered = slots.windows(2).all(|pair| pair[0] < pair[1]);
                let inside = slots.iter().all(|slot| (first..=last).contains(slot));
                if ordered && inside {
                    Ok(slots)
                } else {
                    Err(invalid_response("getBlocks lists other slots"))
                }
            },
        )
    }

    /// The last blockhash before the finalized block of `slot`, or `None` if the node does not
    /// hold the block.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn previous_blockhash(&self, slot: u64) -> Result<Option<[u8; 32]>, RpcError> {
        self.transport.json_rpc_then(
            "getBlock",
            vec![
                Value::from(slot),
                config(
                    Commitment::Finalized,
                    [
                        ("transactionDetails", Value::from("none")),
                        ("rewards", Value::from(false)),
                        ("maxSupportedTransactionVersion", Value::from(ANY_VERSION)),
                    ],
                ),
            ],
            |value| {
                if value.is_null() {
                    return Ok(None);
                }
                let block = expect_object(&value, "getBlock")?;
                key(
                    required(block, "previousBlockhash", "getBlock")?,
                    "previousBlockhash",
                )
                .map(Some)
            },
        )
    }

    /// At most `limit` finalized transactions that name `account`, the newest first: those older
    /// than `before` and newer than `until`. A node that does not hold `before` answers none.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn signatures_page(
        &self,
        account: &[u8; 32],
        limit: usize,
        before: Option<&str>,
        until: Option<&str>,
    ) -> Result<Vec<SolanaSignature>, RpcError> {
        let limit = limit.min(SIGNATURES_PER_PAGE);
        let mut more = vec![(
            "limit",
            Value::from(u64::try_from(limit).unwrap_or(u64::MAX)),
        )];
        for (name, signature) in [("before", before), ("until", until)] {
            if let Some(signature) = signature {
                more.push((name, Value::from(signature)));
            }
        }
        self.transport.json_rpc_then(
            "getSignaturesForAddress",
            vec![key_param(account), config(Commitment::Finalized, more)],
            |value| decode_signatures(&value, limit),
        )
    }

    /// A finalized transaction, or `None` if the node does not hold it.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn transaction(&self, signature: &str) -> Result<Option<SolanaTransaction>, RpcError> {
        self.transport.json_rpc_then(
            "getTransaction",
            vec![
                Value::from(signature),
                config(
                    Commitment::Finalized,
                    [
                        ("encoding", Value::from("json")),
                        ("maxSupportedTransactionVersion", Value::from(ANY_VERSION)),
                    ],
                ),
            ],
            |value| {
                if value.is_null() {
                    Ok(None)
                } else {
                    decode_transaction(&value).map(Some)
                }
            },
        )
    }

    /// The finalized accounts at `addresses`, each cut to its first `length` bytes.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn accounts(
        &self,
        addresses: &[[u8; 32]],
        length: usize,
    ) -> Result<Vec<Option<SolanaAccount>>, RpcError> {
        let mut out = Vec::with_capacity(addresses.len());
        for batch in addresses.chunks(ACCOUNTS_PER_CALL * MAX_JSON_RPC_BATCH.min(4)) {
            let chunks: Vec<_> = batch.chunks(ACCOUNTS_PER_CALL).collect();
            let calls = chunks
                .iter()
                .map(|chunk| {
                    let mut slice = Map::new();
                    slice.insert("offset".to_owned(), Value::from(0_u64));
                    slice.insert(
                        "length".to_owned(),
                        Value::from(u64::try_from(length).unwrap_or(u64::MAX)),
                    );
                    JsonRpcCall::new(
                        "getMultipleAccounts",
                        vec![
                            Value::Array(chunk.iter().map(key_param).collect()),
                            config(
                                Commitment::Finalized,
                                [
                                    ("encoding", Value::from("base64")),
                                    ("dataSlice", Value::Object(slice)),
                                ],
                            ),
                        ],
                    )
                })
                .collect();
            out.extend(self.transport.json_rpc_batch_then(calls, None, |answers| {
                let mut accounts = Vec::with_capacity(batch.len());
                for (answer, chunk) in answers.into_iter().zip(&chunks) {
                    let page = decode_accounts(&answer?)?;
                    if page.len() != chunk.len() {
                        return Err(invalid_response("getMultipleAccounts skips accounts"));
                    }
                    accounts.extend(page);
                }
                Ok(accounts)
            })?);
        }
        Ok(out)
    }

    /// The finalized accounts of `program` that hold `length` bytes and start with `head`, with
    /// their addresses.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn program_accounts(
        &self,
        program: &[u8; 32],
        length: usize,
        head: &[u8],
    ) -> Result<Vec<([u8; 32], Vec<u8>)>, RpcError> {
        let filter = |name: &str, value: Value| {
            let mut filter = Map::new();
            filter.insert(name.to_owned(), value);
            Value::Object(filter)
        };
        let mut starts = Map::new();
        starts.insert("offset".to_owned(), Value::from(0_u64));
        starts.insert("bytes".to_owned(), Value::from(base58::encode(head)));
        let filters = vec![
            filter(
                "dataSize",
                Value::from(u64::try_from(length).unwrap_or(u64::MAX)),
            ),
            filter("memcmp", Value::Object(starts)),
        ];
        self.transport.json_rpc_then(
            "getProgramAccounts",
            vec![
                key_param(program),
                config(
                    Commitment::Finalized,
                    [
                        ("encoding", Value::from("base64")),
                        ("filters", Value::Array(filters)),
                    ],
                ),
            ],
            |value| decode_program_accounts(&value, program),
        )
    }

    /// The nodes that serve repairs over IPv4, with the shred version of each.
    ///
    /// # Errors
    /// Any transport or decoding failure.
    pub fn repair_peers(&self) -> Result<Vec<(RepairPeer, Option<u16>)>, RpcError> {
        self.transport
            .json_rpc_then("getClusterNodes", Vec::new(), |value| {
                let nodes = value
                    .as_array()
                    .ok_or_else(|| invalid_response("getClusterNodes is not an array"))?;
                let mut out = Vec::new();
                for node in nodes {
                    let node = expect_object(node, "a node")?;
                    let Some(address) = optional(node, "serveRepair")
                        .and_then(Value::as_str)
                        .and_then(|text| text.parse::<SocketAddrV4>().ok())
                    else {
                        continue;
                    };
                    let version = optional(node, "shredVersion")
                        .and_then(Value::as_u64)
                        .and_then(|version| u16::try_from(version).ok());
                    out.push((
                        RepairPeer {
                            address,
                            identity: key(required(node, "pubkey", "a node")?, "pubkey")?,
                        },
                        version,
                    ));
                }
                Ok(out)
            })
    }
}

fn decode_signatures(value: &Value, limit: usize) -> Result<Vec<SolanaSignature>, RpcError> {
    let what = "getSignaturesForAddress";
    let page = value
        .as_array()
        .ok_or_else(|| invalid_response(format!("{what} is not an array")))?;
    if page.len() > limit {
        return Err(invalid_response(format!("{what} exceeds its limit")));
    }
    page.iter()
        .map(|entry| {
            let entry = expect_object(entry, what)?;
            Ok(SolanaSignature {
                signature: required_str(entry, "signature", what)?.to_owned(),
                slot: number(required(entry, "slot", what)?, "slot")?,
                failed: optional(entry, "err").is_some(),
            })
        })
        .collect()
}

fn decode_transaction(value: &Value) -> Result<SolanaTransaction, RpcError> {
    let what = "getTransaction";
    let map = expect_object(value, what)?;
    let slot = number(required(map, "slot", what)?, "slot")?;
    // Older transactions say "legacy".
    if let Some(version) = optional(map, "version").and_then(Value::as_u64)
        && version > NEWEST_VERSION
    {
        return Ok(SolanaTransaction {
            slot,
            instructions: None,
        });
    }
    let transaction = expect_object(required(map, "transaction", what)?, "transaction")?;
    let message = expect_object(required(transaction, "message", what)?, "message")?;
    let meta = expect_object(required(map, "meta", what)?, "meta")?;
    let mut accounts = keys(
        required_array(message, "accountKeys", "message")?,
        "an account key",
    )?;
    if let Some(loaded) = optional(meta, "loadedAddresses") {
        let loaded = expect_object(loaded, "loadedAddresses")?;
        for list in ["writable", "readonly"] {
            accounts.extend(keys(
                optional_array(loaded, list, "loadedAddresses")?,
                "a loaded address",
            )?);
        }
    }
    let mut instructions = Vec::new();
    for instruction in required_array(message, "instructions", "message")? {
        instructions.push(decode_instruction(instruction, &accounts)?);
    }
    for inner in optional_array(meta, "innerInstructions", "meta")? {
        let inner = expect_object(inner, "innerInstructions")?;
        for instruction in required_array(inner, "instructions", "innerInstructions")? {
            instructions.push(decode_instruction(instruction, &accounts)?);
        }
    }
    Ok(SolanaTransaction {
        slot,
        instructions: Some(instructions),
    })
}

fn decode_instruction(value: &Value, keys: &[[u8; 32]]) -> Result<SolanaInstruction, RpcError> {
    let what = "an instruction";
    let map = expect_object(value, what)?;
    let account = |index: &Value| {
        index
            .as_u64()
            .and_then(|index| keys.get(usize::try_from(index).ok()?).copied())
            .ok_or_else(|| invalid_response("an instruction names an unknown account"))
    };
    Ok(SolanaInstruction {
        program: account(required(map, "programIdIndex", what)?)?,
        accounts: required_array(map, "accounts", what)?
            .iter()
            .map(account)
            .collect::<Result<_, _>>()?,
        data: base58::decode(required_str(map, "data", what)?)
            .ok_or_else(|| invalid_response("instruction data is not base58"))?,
    })
}

fn decode_accounts(value: &Value) -> Result<Vec<Option<SolanaAccount>>, RpcError> {
    let what = "getMultipleAccounts";
    let entries = required_array(expect_object(value, what)?, "value", what)?;
    entries
        .iter()
        .map(|entry| {
            if entry.is_null() {
                return Ok(None);
            }
            decode_account(entry).map(Some)
        })
        .collect()
}

fn decode_account(value: &Value) -> Result<SolanaAccount, RpcError> {
    let entry = expect_object(value, "an account")?;
    let data = required_array(entry, "data", "an account")?
        .first()
        .and_then(Value::as_str)
        .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
        .ok_or_else(|| invalid_response("account data is not base64"))?;
    Ok(SolanaAccount {
        owner: key(required(entry, "owner", "an account")?, "owner")?,
        data,
    })
}

fn decode_program_accounts(
    value: &Value,
    program: &[u8; 32],
) -> Result<Vec<([u8; 32], Vec<u8>)>, RpcError> {
    let what = "getProgramAccounts";
    value
        .as_array()
        .ok_or_else(|| invalid_response(format!("{what} is not an array")))?
        .iter()
        .map(|entry| {
            let entry = expect_object(entry, what)?;
            let account = decode_account(required(entry, "account", what)?)?;
            if account.owner != *program {
                return Err(invalid_response(format!(
                    "{what} answers with an account of another program"
                )));
            }
            Ok((
                key(required(entry, "pubkey", what)?, "pubkey")?,
                account.data,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests;
