//! Exact public runtime facts accompanying a locally verified pricing projection.

use iroha_data_model::{
    account::AccountId,
    institutional_fee::{INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS, MAX_INSTITUTIONAL_FEE_ACCOUNTS},
    institutional_fee_projection::{
        InstitutionalProtocolStateV1, InstitutionalRuntimeSelectionCommitmentV1,
    },
    runtime::{
        definition::{DefinitionId, SelectionId},
        lifecycle::RootScopeV1,
    },
};
use norito::{
    Decode, Encode,
    derive::{JsonDeserialize, JsonSerialize},
};

/// Exact root and selected services at the same certified cut as the pricing policy.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    JsonDeserialize,
    JsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_torii_shared::institutional_projection::ValidationFeeVerifiedRuntimeV1"
)]
pub struct ValidationFeeVerifiedRuntimeV1 {
    /// Native root tag and content; Universal explicitly carries null content.
    pub root_scope: RootScopeV1,
    /// Exact immutable root selection, as lowercase hexadecimal JSON.
    pub selection_id: SelectionId,
    /// Exact immutable selected services profile.
    pub services_profile_id: DefinitionId,
}

/// Complete public institutional status; no omitted evidence or guessed defaults.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::institutional_projection::ValidationFeeVerifiedInstitutionalProtocolV1"
)]
pub enum ValidationFeeVerifiedInstitutionalProtocolV1 {
    /// Governed containment prevents new institutional admission under a known service.
    Inactive,
    /// Exact active protocol and native-ordered immutable account selector.
    Selected(ValidationFeeVerifiedInstitutionalSelectionV1),
}

/// Facts retained by the selected variant, independent of the pricing-policy identity.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    JsonDeserialize,
    JsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_torii_shared::institutional_projection::ValidationFeeVerifiedInstitutionalSelectionV1"
)]
pub struct ValidationFeeVerifiedInstitutionalSelectionV1 {
    /// Fixed immutable protocol declaration.
    pub protocol_definition_id: DefinitionId,
    /// Exact selected native implementation.
    pub implementation_definition_id: DefinitionId,
    /// Exact selected immutable parameter definition.
    pub selector_definition_id: DefinitionId,
    /// Independent complete selector hash, lowercase hexadecimal.
    pub selector_hash: String,
    /// Exact decimal maximum, currently 86400000 milliseconds.
    pub max_approval_window_ms: String,
    /// Canonical native account order, never display-sorted.
    pub institutional_multisig_accounts: Vec<AccountId>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct SelectedJson {
    kind: String,
    protocol_definition_id: DefinitionId,
    implementation_definition_id: DefinitionId,
    selector_definition_id: DefinitionId,
    selector_hash: String,
    max_approval_window_ms: String,
    institutional_multisig_accounts: Vec<AccountId>,
}

impl norito::json::FastJsonWrite for ValidationFeeVerifiedInstitutionalProtocolV1 {
    fn write_json_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        use norito::json::JsonSerialize as _;
        match self {
            Self::Inactive => {
                out.begin_container()?;
                out.push_str("{\"kind\":\"inactive\"}")?;
                out.end_container();
                Ok(())
            }
            Self::Selected(value) => SelectedJson {
                kind: "selected".into(),
                protocol_definition_id: value.protocol_definition_id,
                implementation_definition_id: value.implementation_definition_id,
                selector_definition_id: value.selector_definition_id,
                selector_hash: value.selector_hash.clone(),
                max_approval_window_ms: value.max_approval_window_ms.clone(),
                institutional_multisig_accounts: value.institutional_multisig_accounts.clone(),
            }
            .json_serialize_to(out),
        }
    }
    fn write_json(&self, out: &mut String) {
        use norito::json::JsonSerialize as _;
        match self {
            Self::Inactive => out.push_str("{\"kind\":\"inactive\"}"),
            Self::Selected(value) => SelectedJson {
                kind: "selected".into(),
                protocol_definition_id: value.protocol_definition_id,
                implementation_definition_id: value.implementation_definition_id,
                selector_definition_id: value.selector_definition_id,
                selector_hash: value.selector_hash.clone(),
                max_approval_window_ms: value.max_approval_window_ms.clone(),
                institutional_multisig_accounts: value.institutional_multisig_accounts.clone(),
            }
            .json_serialize(out),
        }
    }
}

impl norito::json::JsonDeserialize for ValidationFeeVerifiedInstitutionalProtocolV1 {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        use norito::json::{Error, Value};
        let value = Value::json_deserialize(parser)?;
        let Value::Object(fields) = &value else {
            return Err(Error::Message(
                "institutional_protocol must be an exact tagged object".into(),
            ));
        };
        match fields.get("kind").and_then(Value::as_str) {
            Some("inactive") if fields.len() == 1 => Ok(Self::Inactive),
            Some("selected") => {
                let selected: SelectedJson = norito::json::from_value(value)?;
                if selected.max_approval_window_ms
                    != INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS.to_string()
                    || selected.selector_hash.len() != 64
                    || !selected
                        .selector_hash
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    || !matches!(
                        selected.selector_hash.as_bytes().last(),
                        Some(b'1' | b'3' | b'5' | b'7' | b'9' | b'b' | b'd' | b'f')
                    )
                    || selected.institutional_multisig_accounts.is_empty()
                    || selected.institutional_multisig_accounts.len()
                        > MAX_INSTITUTIONAL_FEE_ACCOUNTS
                    || selected
                        .institutional_multisig_accounts
                        .windows(2)
                        .any(|pair| pair[0] >= pair[1])
                    || selected
                        .institutional_multisig_accounts
                        .iter()
                        .any(|account| account.multisig_policy().is_none())
                {
                    return Err(Error::Message(
                        "institutional protocol selector is malformed".into(),
                    ));
                }
                Ok(Self::Selected(
                    ValidationFeeVerifiedInstitutionalSelectionV1 {
                        protocol_definition_id: selected.protocol_definition_id,
                        implementation_definition_id: selected.implementation_definition_id,
                        selector_definition_id: selected.selector_definition_id,
                        selector_hash: selected.selector_hash,
                        max_approval_window_ms: selected.max_approval_window_ms,
                        institutional_multisig_accounts: selected.institutional_multisig_accounts,
                    },
                ))
            }
            _ => Err(Error::Message(
                "institutional_protocol has an unknown kind or extra inactive fields".into(),
            )),
        }
    }
}

/// Project facts only after the caller authenticates the original synthetic write.
/// # Errors
/// The commitment fails native portable validation. This function itself proves no finality.
pub fn project_institutional_runtime(
    commitment: &InstitutionalRuntimeSelectionCommitmentV1,
) -> Result<
    (
        ValidationFeeVerifiedRuntimeV1,
        ValidationFeeVerifiedInstitutionalProtocolV1,
    ),
    String,
> {
    commitment.validate()?;
    let runtime = ValidationFeeVerifiedRuntimeV1 {
        root_scope: commitment.root_scope,
        selection_id: commitment.selection_id,
        services_profile_id: commitment.services_profile_id,
    };
    let institutional = match &commitment.institutional_protocol {
        InstitutionalProtocolStateV1::Inactive => {
            ValidationFeeVerifiedInstitutionalProtocolV1::Inactive
        }
        InstitutionalProtocolStateV1::Selected(value) => {
            ValidationFeeVerifiedInstitutionalProtocolV1::Selected(
                ValidationFeeVerifiedInstitutionalSelectionV1 {
                    protocol_definition_id: value.protocol_definition_id,
                    implementation_definition_id: value.implementation_definition_id,
                    selector_definition_id: value.selector_definition_id,
                    selector_hash: hex::encode(value.selector_hash.as_ref()),
                    max_approval_window_ms: value.selector.max_approval_window_ms.to_string(),
                    institutional_multisig_accounts: value
                        .selector
                        .institutional_multisig_accounts
                        .clone(),
                },
            )
        }
    };
    Ok((runtime, institutional))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactive_projection_is_explicit_and_has_no_optional_payload() {
        let value = ValidationFeeVerifiedInstitutionalProtocolV1::Inactive;
        assert_eq!(
            norito::json::to_json(&value).unwrap(),
            r#"{"kind":"inactive"}"#
        );
        assert_eq!(
            value,
            norito::json::from_str(r#"{"kind":"inactive"}"#).unwrap()
        );
        for invalid in [
            "null",
            "{}",
            r#"{"kind":"inactive","content":null}"#,
            r#"{"kind":"Inactive"}"#,
            r#"{"kind":"selected"}"#,
        ] {
            assert!(
                norito::json::from_str::<ValidationFeeVerifiedInstitutionalProtocolV1>(invalid)
                    .is_err()
            );
        }
    }
}

#[cfg(test)]
mod captured_frame_identity_tests {
    #[test]
    fn observed_declared_identities() {
        macro_rules! check {
            ($ty:ident) => {
                crate::captured_identity_tests::assert_bidirectional::<super::$ty>(concat!(
                    "iroha_torii_shared::institutional_projection::",
                    stringify!($ty)
                ));
            };
        }
        check!(ValidationFeeVerifiedRuntimeV1);
        check!(ValidationFeeVerifiedInstitutionalProtocolV1);
        check!(ValidationFeeVerifiedInstitutionalSelectionV1);
    }
}
