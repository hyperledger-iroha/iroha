//! What a wallet needs from a Solana endpoint besides accounts: a recent blockhash, a trial run,
//! sending a transaction and what became of it.
//!
//! Sending twice is harmless. Each instruction of the program ends in a record at one address, so
//! the same burn, mint or void cannot happen again under another blockhash.

use iroha_sccp::solana::{address, route::SolanaRouteV1};
use norito::json::{Map, Value};

use super::{SolanaClient, base64_text};
use crate::http::{
    RpcError, expect_object, invalid_response, optional, required, required_array, required_str,
};

/// Bytes of an Ed25519 signature.
const SIGNATURE_LEN: usize = 64;

/// What a trial run of a transaction showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaTrialV1 {
    /// Compute units that it used.
    pub units: u64,
    /// The endpoint's description of the failure, if it failed.
    pub failure: Option<String>,
}

/// What became of a transaction that Solana executed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaOutcomeV1 {
    /// Whether the cluster finalized it. Until then it can still disappear.
    pub finalized: bool,
    /// Whether it succeeded.
    pub succeeded: bool,
}

/// A blockhash that a transaction can name, and how long it can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaBlockhashV1 {
    /// The blockhash.
    pub hash: [u8; 32],
    /// The last block height at which a transaction that names it can be included. Once a
    /// finalized block is higher, a transaction without an outcome never gets one.
    pub last_valid_height: u64,
}

/// The id of a signed transaction: its first signature.
#[must_use]
pub fn transaction_id(raw: &[u8]) -> Option<String> {
    let (count, rest) = raw.split_first()?;
    let signature: &[u8; SIGNATURE_LEN] = rest.first_chunk()?;
    (1..0x80)
        .contains(count)
        .then(|| address::encode(signature))
}

pub(super) fn object(fields: &[(&str, Value)]) -> Value {
    let fields = fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()));
    Value::Object(fields.collect::<Map>())
}

/// The `value` of an answer that names the slot it was read at.
fn contextual<'a>(answer: &'a Value, what: &str) -> Result<&'a Value, RpcError> {
    let answer = expect_object(answer, what)?;
    expect_object(required(answer, "context", what)?, what)?;
    required(answer, "value", what)
}

fn failure(map: &Map) -> Result<Option<String>, RpcError> {
    if !map.contains_key("err") {
        return Err(invalid_response("a transaction result lacks `err`"));
    }
    optional(map, "err")
        .map(|error| {
            norito::json::to_string(error)
                .map_err(|_| invalid_response("a transaction error is no JSON"))
        })
        .transpose()
}

fn blockhash_answer(answer: &Value) -> Result<SolanaBlockhashV1, RpcError> {
    const WHAT: &str = "getLatestBlockhash";
    let value = expect_object(contextual(answer, WHAT)?, WHAT)?;
    Ok(SolanaBlockhashV1 {
        hash: address::decode(required_str(value, "blockhash", WHAT)?)
            .ok_or_else(|| invalid_response("getLatestBlockhash.blockhash is no hash"))?,
        last_valid_height: required(value, "lastValidBlockHeight", WHAT)?
            .as_u64()
            .ok_or_else(|| {
                invalid_response("getLatestBlockhash.lastValidBlockHeight is no number")
            })?,
    })
}

fn trial_answer(answer: &Value) -> Result<SolanaTrialV1, RpcError> {
    const WHAT: &str = "simulateTransaction";
    let value = expect_object(contextual(answer, WHAT)?, WHAT)?;
    Ok(SolanaTrialV1 {
        units: required(value, "unitsConsumed", WHAT)?
            .as_u64()
            .ok_or_else(|| invalid_response("simulateTransaction.unitsConsumed is no number"))?,
        failure: failure(value)?,
    })
}

fn outcome_answer(answer: &Value) -> Result<Option<SolanaOutcomeV1>, RpcError> {
    const WHAT: &str = "getSignatureStatuses";
    let answer = expect_object(answer, WHAT)?;
    expect_object(required(answer, "context", WHAT)?, WHAT)?;
    let [status] = required_array(answer, "value", WHAT)? else {
        return Err(invalid_response(
            "getSignatureStatuses answered another list",
        ));
    };
    if status.is_null() {
        return Ok(None);
    }
    let status = expect_object(status, WHAT)?;
    Ok(Some(SolanaOutcomeV1 {
        finalized: match required_str(status, "confirmationStatus", WHAT)? {
            "finalized" => true,
            "confirmed" | "processed" => false,
            _ => return Err(invalid_response("getSignatureStatuses has another status")),
        },
        succeeded: failure(status)?.is_none(),
    }))
}

impl SolanaClient {
    /// The finalized state of a route, if `program` has a valid one at `address`.
    ///
    /// # Errors
    /// Any [`RpcError`], also when the account is no route of the program.
    pub fn route(
        &self,
        program: &[u8; 32],
        address: &[u8; 32],
    ) -> Result<Option<SolanaRouteV1>, RpcError> {
        self.account(address)?
            .map(|account| {
                (account.owner == *program)
                    .then(|| SolanaRouteV1::parse(address, &account.data))
                    .flatten()
                    .ok_or_else(|| invalid_response("the account is no SCCP route"))
            })
            .transpose()
    }

    /// A finalized blockhash, which a transaction must name. It stays valid for about a minute.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn latest_blockhash(&self) -> Result<SolanaBlockhashV1, RpcError> {
        let config = object(&[("commitment", Value::from("finalized"))]);
        self.transport
            .json_rpc_then("getLatestBlockhash", vec![config], |answer| {
                blockhash_answer(&answer)
            })
    }

    /// The height of the newest finalized block.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn finalized_height(&self) -> Result<u64, RpcError> {
        let config = object(&[("commitment", Value::from("finalized"))]);
        self.transport
            .json_rpc_then("getBlockHeight", vec![config], |answer| {
                answer
                    .as_u64()
                    .ok_or_else(|| invalid_response("getBlockHeight is no number"))
            })
    }

    /// Runs a transaction without sending it. Give it one without signatures: an endpoint can
    /// broadcast whatever it is shown.
    ///
    /// # Errors
    /// Any [`RpcError`]. A transaction that fails is a [`SolanaTrialV1::failure`].
    pub fn simulate_transaction(&self, raw: &[u8]) -> Result<SolanaTrialV1, RpcError> {
        let config = object(&[
            ("encoding", Value::from("base64")),
            ("commitment", Value::from("confirmed")),
            ("sigVerify", Value::from(false)),
        ]);
        let params = vec![Value::from(base64_text(raw)), config];
        self.transport
            .json_rpc_then("simulateTransaction", params, |answer| {
                trial_answer(&answer)
            })
    }

    /// Sends a signed transaction and returns its id.
    ///
    /// # Errors
    /// [`RpcError::InvalidRequest`] for bytes without a signature, any other [`RpcError`], also
    /// when the endpoint names another transaction.
    pub fn send_transaction(&self, raw: &[u8]) -> Result<String, RpcError> {
        let id = transaction_id(raw).ok_or_else(|| {
            RpcError::InvalidRequest("a Solana transaction must be signed".to_owned())
        })?;
        let config = object(&[
            ("encoding", Value::from("base64")),
            ("preflightCommitment", Value::from("confirmed")),
        ]);
        let params = vec![Value::from(base64_text(raw)), config];
        self.transport
            .json_rpc_then("sendTransaction", params, |answer| {
                if answer.as_str() == Some(&id) {
                    Ok(())
                } else {
                    Err(invalid_response(
                        "sendTransaction names another transaction",
                    ))
                }
            })?;
        Ok(id)
    }

    /// What became of the transaction `id`, or `None` while the endpoint does not know it.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn transaction_outcome(&self, id: &str) -> Result<Option<SolanaOutcomeV1>, RpcError> {
        let params = vec![
            Value::Array(vec![Value::from(id)]),
            object(&[("searchTransactionHistory", Value::from(true))]),
        ];
        self.transport
            .json_rpc_then("getSignatureStatuses", params, |answer| {
                outcome_answer(&answer)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Value {
        norito::json::parse_value(text).expect("JSON")
    }

    fn in_context(value: &str) -> Value {
        json(&format!(r#"{{"context":{{"slot":1}},"value":{value}}}"#))
    }

    #[test]
    fn a_transaction_is_named_by_its_first_signature() {
        let mut raw = vec![2];
        raw.extend([0; 63]);
        raw.push(1);
        raw.extend([7; 64]);
        assert_eq!(transaction_id(&raw), Some(format!("{}2", "1".repeat(63))));
        raw[0] = 0;
        assert_eq!(transaction_id(&raw), None);
        assert_eq!(transaction_id(&[1; 64]), None);
    }

    #[test]
    fn a_blockhash_is_read_with_its_context() {
        let hash = address::encode(&[9; 32]);
        let value = format!(r#"{{"blockhash":"{hash}","lastValidBlockHeight":3}}"#);
        assert_eq!(
            blockhash_answer(&in_context(&value)).expect("a hash"),
            SolanaBlockhashV1 {
                hash: [9; 32],
                last_valid_height: 3,
            }
        );
        for answer in [
            json(&format!(r#"{{"value":{value}}}"#)),
            in_context("null"),
            in_context(r#"{"blockhash":"1"}"#),
            in_context(&format!(r#"{{"blockhash":"{hash}"}}"#)),
        ] {
            assert!(blockhash_answer(&answer).is_err());
        }
    }

    #[test]
    fn a_trial_shows_its_units_and_failure() {
        let trial = |text: &str| trial_answer(&in_context(text));
        assert_eq!(
            trial(r#"{"err":null,"logs":[],"unitsConsumed":688450}"#).expect("a trial"),
            SolanaTrialV1 {
                units: 688_450,
                failure: None,
            }
        );
        let failed = trial(r#"{"err":{"InstructionError":[1,{"Custom":16}]},"unitsConsumed":9}"#);
        assert_eq!(
            failed.expect("a trial").failure.as_deref(),
            Some(r#"{"InstructionError":[1,{"Custom":16}]}"#)
        );
        assert!(trial(r#"{"unitsConsumed":9}"#).is_err());
        assert!(trial(r#"{"err":null,"unitsConsumed":null}"#).is_err());
    }

    #[test]
    fn an_outcome_is_final_only_when_finalized() {
        let outcome = |text: &str| outcome_answer(&in_context(text));
        assert_eq!(outcome("[null]").expect("an answer"), None);
        for (status, error, finalized, succeeded) in [
            ("processed", "null", false, true),
            ("confirmed", "null", false, true),
            ("finalized", "null", true, true),
            ("finalized", r#"{"InstructionError":[0,"X"]}"#, true, false),
        ] {
            let text = format!(r#"[{{"confirmationStatus":"{status}","err":{error}}}]"#);
            assert_eq!(
                outcome(&text).expect("an answer"),
                Some(SolanaOutcomeV1 {
                    finalized,
                    succeeded,
                })
            );
        }
        for text in [
            "[]",
            "[null,null]",
            r#"[{"confirmationStatus":"rooted","err":null}]"#,
            r#"[{"confirmationStatus":"finalized"}]"#,
        ] {
            assert!(outcome(text).is_err(), "{text}");
        }
    }
}
