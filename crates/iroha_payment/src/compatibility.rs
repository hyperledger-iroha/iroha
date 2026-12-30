//! Node capability checks shared by the Rust SDK and the mobile payment transport.

use eyre::{Result, WrapErr as _, eyre};
use http::Response;
use iroha_data_model::{DATA_MODEL_VERSION, transaction::SignedTransaction};
use norito::json::Value as JsonValue;
use thiserror::Error;

use crate::media::{APPLICATION_JSON, exact_single_response_header};

/// Maximum bytes retained for a capability probe.
pub const NODE_CAPABILITIES_RESPONSE_MAX_BYTES: usize = 256 * 1024;
/// Explicit UTF-8 representation accepted for the node capability document.
pub const APPLICATION_JSON_UTF8: &str = "application/json; charset=utf-8";

/// Decode the body after the transport validates the status, byte limit and alias policy.
///
/// # Errors
/// Rejects missing, ambiguous or foreign media and malformed JSON.
pub fn decode_capabilities_body(resp: &Response<Vec<u8>>) -> Result<JsonValue> {
    let content_type = exact_single_response_header(resp, "content-type")?;
    if !content_type.eq_ignore_ascii_case(APPLICATION_JSON)
        && !content_type.eq_ignore_ascii_case(APPLICATION_JSON_UTF8)
    {
        return Err(eyre!(
            "node capabilities response must contain canonical JSON; received `{content_type}`"
        ));
    }
    norito::json::from_slice(resp.body()).wrap_err("failed to decode node capabilities JSON")
}

/// Errors raised when the Torii node's data model version is incompatible.
#[derive(Debug, Error, Clone)]
pub enum DataModelCompatibilityError {
    /// Node capabilities did not include `data_model_version`.
    #[error("Torii node did not advertise data_model_version; expected {expected}")]
    Missing {
        /// The client data model version.
        expected: u32,
    },
    /// Node data model version does not match the client's.
    #[error("Torii node data_model_version {actual} does not match client version {expected}")]
    Mismatch {
        /// The client data model version.
        expected: u32,
        /// The node data model version.
        actual: u32,
    },
    /// Node data model version payload could not be parsed.
    #[error("Torii node data_model_version is invalid ({details}); expected {expected}")]
    Invalid {
        /// The client data model version.
        expected: u32,
        /// Details about the invalid payload.
        details: String,
    },
}

/// Errors raised when the Torii node's signed-transaction schema hash is incompatible.
#[derive(Debug, Error, Clone)]
pub enum TransactionSchemaCompatibilityError {
    /// Node capabilities did not include `signed_transaction_schema_hash_hex`.
    #[error("Torii node did not advertise signed_transaction_schema_hash_hex; expected {expected}")]
    Missing {
        /// The client `SignedTransaction` schema hash.
        expected: String,
    },
    /// Node signed transaction schema hash does not match the client's.
    #[error(
        "Torii node signed_transaction_schema_hash_hex {actual} does not match client schema {expected}"
    )]
    Mismatch {
        /// The client `SignedTransaction` schema hash.
        expected: String,
        /// The node `SignedTransaction` schema hash.
        actual: String,
    },
    /// Node signed transaction schema hash payload could not be parsed.
    #[error(
        "Torii node signed_transaction_schema_hash_hex is invalid ({details}); expected {expected}"
    )]
    Invalid {
        /// The client `SignedTransaction` schema hash.
        expected: String,
        /// The node-advertised value when present.
        actual: Option<String>,
        /// Details about the invalid payload.
        details: String,
    },
}

/// Cached compatibility state for the Torii node.
#[derive(Debug, Clone)]
pub enum DataModelCompatibility {
    /// Compatibility check has not been performed yet.
    Unchecked,
    /// Node data model version and signed transaction schema hash both match the client.
    SubmitCompatible,
    /// Node data model version is incompatible.
    Incompatible(DataModelCompatibilityError),
    /// Node signed transaction schema hash is incompatible for submissions.
    SchemaIncompatible(TransactionSchemaCompatibilityError),
}

/// Which operations a probe must authorize.
#[derive(Clone, Copy)]
pub enum CompatibilityRequirement {
    /// Query the matching data model.
    DataModel,
    /// Submit a signed transaction using the matching model and exact schema.
    Submission,
}

/// A completed probe established a mismatch. Transport failures are kept separate.
#[derive(Debug, Error)]
pub enum Incompatible {
    /// The advertised model cannot serve this client.
    #[error(transparent)]
    DataModel(#[from] DataModelCompatibilityError),
    /// The advertised transaction schema cannot accept this client's submissions.
    #[error(transparent)]
    TransactionSchema(#[from] TransactionSchemaCompatibilityError),
}

impl Incompatible {
    /// Preserve the original typed error for callers that distinguish these two cases.
    #[must_use]
    pub fn into_report(self) -> eyre::Report {
        match self {
            Self::DataModel(error) => error.into(),
            Self::TransactionSchema(error) => error.into(),
        }
    }
}

impl DataModelCompatibility {
    /// Return the outcome for this operation, or `None` until a probe completes.
    #[must_use]
    pub fn check(&self, requirement: CompatibilityRequirement) -> Option<Result<(), Incompatible>> {
        match (self, requirement) {
            (Self::Unchecked, _) => None,
            (Self::SubmitCompatible, _)
            | (Self::SchemaIncompatible(_), CompatibilityRequirement::DataModel) => Some(Ok(())),
            (Self::Incompatible(error), _) => Some(Err(error.clone().into())),
            (Self::SchemaIncompatible(error), CompatibilityRequirement::Submission) => {
                Some(Err(error.clone().into()))
            }
        }
    }
}

fn parse_optional_string(value: Option<&JsonValue>, context: &str) -> Result<Option<String>> {
    match value {
        Some(JsonValue::String(text)) => Ok(Some(text.to_owned())),
        Some(JsonValue::Null) | None => Ok(None),
        Some(other) => Err(eyre!(
            "{context} must be a string when present (got {other:?})"
        )),
    }
}

/// Return the exact lowercase hash of the signed transaction frame accepted for submission.
#[must_use]
pub fn signed_transaction_schema_hash_hex() -> String {
    hex::encode(norito::schema::identity::frame_hash::<SignedTransaction>())
}

fn parse_signed_transaction_schema_hash_hex(
    capabilities: &JsonValue,
) -> core::result::Result<String, TransactionSchemaCompatibilityError> {
    let expected = signed_transaction_schema_hash_hex();
    let field = "node capabilities signed_transaction_schema_hash_hex";
    let advertised = match parse_optional_string(
        capabilities.get("signed_transaction_schema_hash_hex"),
        field,
    ) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return Err(TransactionSchemaCompatibilityError::Missing { expected });
        }
        Err(err) => {
            return Err(TransactionSchemaCompatibilityError::Invalid {
                expected,
                actual: None,
                details: err.to_string(),
            });
        }
    };
    if advertised.len() != 32 {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must be 32 lowercase hex chars"
                .to_string(),
        });
    }
    if !advertised.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must contain only hex digits".to_string(),
        });
    }
    if advertised.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must be lowercase hex".to_string(),
        });
    }
    if advertised == expected {
        Ok(advertised)
    } else {
        Err(TransactionSchemaCompatibilityError::Mismatch {
            expected,
            actual: advertised,
        })
    }
}

fn parse_optional_u64(value: Option<&JsonValue>, context: &str) -> Result<Option<u64>> {
    match value {
        Some(JsonValue::Null) | None => Ok(None),
        Some(other) => parse_u64(other, context).map(Some),
    }
}

fn parse_u64(value: &JsonValue, context: &str) -> Result<u64> {
    match value {
        JsonValue::Number(number) => number
            .as_u64()
            .ok_or_else(|| eyre!("{context} must be a non-negative integer")),
        JsonValue::String(text) => text
            .parse::<u64>()
            .wrap_err_with(|| format!("{context} must be a non-negative integer string")),
        other => Err(eyre!(
            "{context} must be a non-negative integer (got {other:?})"
        )),
    }
}

/// Evaluate the model first. A missing or malformed transaction hash rules out submissions
/// while leaving reads available when the model matches.
#[must_use]
pub fn evaluate_node_compatibility(capabilities: &norito::json::Value) -> DataModelCompatibility {
    let version = match parse_optional_u64(
        capabilities.get("data_model_version"),
        "node capabilities data_model_version",
    ) {
        Ok(None) => {
            return DataModelCompatibility::Incompatible(DataModelCompatibilityError::Missing {
                expected: DATA_MODEL_VERSION,
            });
        }
        Ok(Some(raw)) => match u32::try_from(raw) {
            Ok(value) if value > 0 => value,
            Ok(_) => {
                return DataModelCompatibility::Incompatible(
                    DataModelCompatibilityError::Invalid {
                        expected: DATA_MODEL_VERSION,
                        details: "data_model_version must be >= 1".to_owned(),
                    },
                );
            }
            Err(_) => {
                return DataModelCompatibility::Incompatible(
                    DataModelCompatibilityError::Invalid {
                        expected: DATA_MODEL_VERSION,
                        details: format!("data_model_version {raw} is out of range"),
                    },
                );
            }
        },
        Err(error) => {
            return DataModelCompatibility::Incompatible(DataModelCompatibilityError::Invalid {
                expected: DATA_MODEL_VERSION,
                details: error.to_string(),
            });
        }
    };
    if version != DATA_MODEL_VERSION {
        return DataModelCompatibility::Incompatible(DataModelCompatibilityError::Mismatch {
            expected: DATA_MODEL_VERSION,
            actual: version,
        });
    }
    match parse_signed_transaction_schema_hash_hex(capabilities) {
        Ok(_) => DataModelCompatibility::SubmitCompatible,
        Err(error) => DataModelCompatibility::SchemaIncompatible(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(version: &str, hash: &str) -> JsonValue {
        let body = format!(
            r#"{{"data_model_version":{version},"signed_transaction_schema_hash_hex":{hash}}}"#
        );
        let response = Response::builder()
            .header("content-type", APPLICATION_JSON_UTF8)
            .body(body.into_bytes())
            .unwrap();
        decode_capabilities_body(&response).unwrap()
    }

    #[test]
    fn unprobed_and_compatible_decisions_are_distinct_for_both_operations() {
        let schema = format!(r#""{}""#, signed_transaction_schema_hash_hex());
        for requirement in [
            CompatibilityRequirement::DataModel,
            CompatibilityRequirement::Submission,
        ] {
            assert!(
                DataModelCompatibility::Unchecked
                    .check(requirement)
                    .is_none()
            );
            for version in [
                DATA_MODEL_VERSION.to_string(),
                format!(r#""{DATA_MODEL_VERSION}""#),
            ] {
                let outcome = evaluate_node_compatibility(&document(&version, &schema));
                outcome.check(requirement).unwrap().unwrap();
            }
        }
    }

    #[test]
    fn model_errors_take_precedence_and_keep_their_original_type() {
        for invalid_version in ["0", "-1", "4294967296", "false", r#""bad""#] {
            let outcome = evaluate_node_compatibility(&document(invalid_version, "null"));
            let error = outcome
                .check(CompatibilityRequirement::DataModel)
                .unwrap()
                .unwrap_err()
                .into_report();
            assert!(matches!(
                error.downcast_ref::<DataModelCompatibilityError>(),
                Some(DataModelCompatibilityError::Invalid { .. })
            ));
        }
    }

    #[test]
    fn invalid_or_foreign_schema_allows_queries_and_rejects_submission() {
        for hash in [
            "null",
            "123",
            r#""AA""#,
            r#""ABCDEFABCDEFABCDEFABCDEFABCDEFAB""#,
            r#""00000000000000000000000000000000""#,
        ] {
            let outcome =
                evaluate_node_compatibility(&document(&DATA_MODEL_VERSION.to_string(), hash));
            outcome
                .check(CompatibilityRequirement::DataModel)
                .unwrap()
                .unwrap();
            let error = outcome
                .check(CompatibilityRequirement::Submission)
                .unwrap()
                .unwrap_err()
                .into_report();
            assert!(
                error
                    .downcast_ref::<TransactionSchemaCompatibilityError>()
                    .is_some()
            );
        }
    }
}
