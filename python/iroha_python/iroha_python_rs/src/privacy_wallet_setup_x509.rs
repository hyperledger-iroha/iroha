//! Unsigned initial registrations for the three public X.509 governance records.
//! Authority, existing lineages, dependencies and block time are checked at execution.
use super::{INVALID, Result, nonzero_hex};
use iroha_data_model::{
    isi::{
        InstructionBox,
        privacy::{
            RegisterPrivacyZkX509CertificatePolicyV1, RegisterPrivacyZkX509CrlV1,
            RegisterPrivacyZkX509TrustAnchorV1,
        },
    },
    privacy::{
        PrivacyIssuerIdV1, PrivacyPolicyDigestV1, PrivacyPolicyIdV1, PrivacyRootV1,
        PrivacyX509CrlDerDigestV1, PrivacyX509CrlIssuerSpkiDigestV1,
        PrivacyX509ExtendedKeyUsageV1 as Usage, PrivacyX509KeyUsageRequirementV1,
        PrivacyX509KeyUsageV1, PrivacyX509TrustStoreDigestV1,
        PrivacyZkX509CertificatePolicyRecordV1, PrivacyZkX509CrlRecordV1,
        PrivacyZkX509PresentationBoundsV1, PrivacyZkX509RecordLifecycleV1::Active,
        PrivacyZkX509TrustAnchorRecordV1, ZK_X509_INITIAL_RECORD_EPOCH_V1 as ORIGIN,
        ZK_X509_MAX_DISCLOSED_ATTRIBUTES_V1, ZK_X509_MAX_EXTENDED_KEY_USAGES_V1,
    },
};
use norito::json::{Map, Value};

fn key_usage(params: &Map) -> Result<PrivacyX509KeyUsageV1> {
    let usage = params
        .get("required_key_usage")
        .and_then(Value::as_object)
        .filter(|fields| fields.len() == 4)
        .ok_or(INVALID)?;
    let bit = |name: &str| {
        usage
            .get(name)
            .and_then(Value::as_bool)
            .map(PrivacyX509KeyUsageRequirementV1::new)
            .ok_or(INVALID)
    };
    Ok(PrivacyX509KeyUsageV1 {
        digital_signature: bit("digital_signature")?,
        content_commitment: bit("content_commitment")?,
        key_encipherment: bit("key_encipherment")?,
        key_agreement: bit("key_agreement")?,
    })
}

fn policy(anchor: PrivacyIssuerIdV1, params: &Map) -> Result<InstructionBox> {
    let usages = params
        .get("required_extended_key_usages")
        .and_then(Value::as_array)
        .filter(|items| items.len() <= ZK_X509_MAX_EXTENDED_KEY_USAGES_V1)
        .ok_or(INVALID)?
        .iter()
        .map(|value| match value.as_str() {
            Some("client_authentication") => Ok(Usage::ClientAuthentication),
            Some("document_signing") => Ok(Usage::DocumentSigning),
            Some("wallet_identity") => Ok(Usage::WalletIdentity),
            _ => Err(INVALID),
        })
        .collect::<Result<_>>()?;
    let indices = params
        .get("required_disclosed_attribute_indices")
        .and_then(Value::as_array)
        .filter(|items| items.len() <= ZK_X509_MAX_DISCLOSED_ATTRIBUTES_V1)
        .ok_or(INVALID)?
        .iter()
        .map(|value| u8::try_from(value.as_u64().ok_or(INVALID)?).map_err(|_| INVALID))
        .collect::<Result<_>>()?;
    // Preserve caller order. The model rejects repeats and out-of-order predicates.
    let record = PrivacyZkX509CertificatePolicyRecordV1::new(
        anchor,
        PrivacyPolicyIdV1::new(nonzero_hex(params, "policy_id_hex")?),
        ORIGIN,
        PrivacyPolicyDigestV1::new(nonzero_hex(params, "policy_digest_hex")?),
        key_usage(params)?,
        usages,
        indices,
        None,
        Active,
    )
    .map_err(|_| INVALID)?;
    record.validate_initial().map_err(|_| INVALID)?;
    Ok(RegisterPrivacyZkX509CertificatePolicyV1::new(record).into())
}

pub(super) fn build(step: &str, params: &Map) -> Result<InstructionBox> {
    let anchor = PrivacyIssuerIdV1::new(nonzero_hex(params, "trust_anchor_id_hex")?);
    match (step, params.len()) {
        ("register_trust_anchor", 3) => {
            let record = PrivacyZkX509TrustAnchorRecordV1::new(
                anchor,
                ORIGIN,
                PrivacyX509TrustStoreDigestV1::new(nonzero_hex(params, "trust_store_digest_hex")?),
                PrivacyRootV1::new(nonzero_hex(params, "ca_membership_root_hex")?),
                ORIGIN,
                None,
                Active,
            )
            .map_err(|_| INVALID)?;
            record.validate_initial().map_err(|_| INVALID)?;
            Ok(RegisterPrivacyZkX509TrustAnchorV1::new(record).into())
        }
        ("register_policy", 6) => policy(anchor, params),
        ("register_crl", 7) => {
            let integer = |name: &str| params.get(name).and_then(Value::as_u64).ok_or(INVALID);
            let record = PrivacyZkX509CrlRecordV1::new(
                anchor,
                PrivacyPolicyIdV1::new(nonzero_hex(params, "certificate_policy_id_hex")?),
                ORIGIN,
                integer("crl_number")?,
                PrivacyX509CrlDerDigestV1::new(nonzero_hex(params, "crl_der_digest_hex")?),
                PrivacyX509CrlIssuerSpkiDigestV1::new(nonzero_hex(
                    params,
                    "issuer_spki_digest_hex",
                )?),
                integer("this_update_unix_seconds")?,
                integer("next_update_unix_seconds")?,
                None,
                Active,
            )
            .map_err(|_| INVALID)?;
            record.validate_initial().map_err(|_| INVALID)?;
            // Reject an impossible inclusion interval without guessing the executing block's time.
            PrivacyZkX509PresentationBoundsV1::from_crl(record.update_interval())
                .map_err(|_| INVALID)?;
            Ok(RegisterPrivacyZkX509CrlV1::new(record).into())
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_wallet_worker::public_setup_from_json;
    use iroha_data_model::privacy::ZK_X509_MAX_UNIX_SECONDS_V1;
    use norito::json::{Number, to_json};

    const PROTOCOL: &str = "iroha-zk-x509-stark-p256-v1";
    const ANCHOR: &str = "register_trust_anchor";
    const POLICY: &str = "register_policy";
    const CRL: &str = "register_crl";

    fn selections(step: &str) -> Map {
        let value = match step {
            ANCHOR => norito::json!({
                "trust_anchor_id_hex": ("ab".repeat(32)),
                "trust_store_digest_hex": ("cd".repeat(32)),
                "ca_membership_root_hex": ("ef".repeat(32))
            }),
            POLICY => norito::json!({
                "trust_anchor_id_hex": ("ab".repeat(32)),
                "policy_id_hex": ("1a".repeat(32)),
                "policy_digest_hex": ("2b".repeat(32)),
                "required_key_usage": {
                    "digital_signature": true, "content_commitment": false,
                    "key_encipherment": false, "key_agreement": true
                },
                "required_extended_key_usages": ["client_authentication", "document_signing", "wallet_identity"],
                "required_disclosed_attribute_indices": [0, 2, 3]
            }),
            CRL => norito::json!({
                "trust_anchor_id_hex": ("ab".repeat(32)),
                "certificate_policy_id_hex": ("1a".repeat(32)),
                "crl_number": (u64::MAX),
                "crl_der_digest_hex": ("3c".repeat(32)),
                "issuer_spki_digest_hex": ("4d".repeat(32)),
                "this_update_unix_seconds": 1700000000,
                "next_update_unix_seconds": 1700000600
            }),
            _ => unreachable!(),
        };
        value.as_object().unwrap().clone()
    }

    fn round_trip(step: &str) -> InstructionBox {
        let params = selections(step);
        let json = to_json(&Value::Object(params.clone())).unwrap();
        let selected = public_setup_from_json(PROTOCOL, step, &json, 369).unwrap();
        let wire = norito::to_bytes(&selected).unwrap();
        let decoded = norito::decode_from_bytes::<InstructionBox>(&wire).unwrap();
        assert_eq!(norito::to_bytes(&decoded).unwrap(), wire);
        let direct = build(step, &params).unwrap();
        assert_eq!(norito::to_bytes(&direct).unwrap(), wire);
        decoded
    }

    #[test]
    fn trust_anchor_starts_an_active_root_at_epoch_one() {
        let instruction = round_trip(ANCHOR);
        let record = instruction
            .as_any()
            .downcast_ref::<RegisterPrivacyZkX509TrustAnchorV1>()
            .unwrap()
            .record;
        record.validate_initial().unwrap();
        assert_eq!(
            record.record_digest,
            record.compute_record_digest().unwrap()
        );
        assert_eq!(record.trust_anchor_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(
            record.trust_store_digest,
            PrivacyX509TrustStoreDigestV1::new([0xcd; 32])
        );
        assert_eq!(record.ca_membership_root, PrivacyRootV1::new([0xef; 32]));
        assert_eq!(
            (record.record_epoch, record.ca_membership_root_epoch),
            (1, 1)
        );
        assert_eq!(record.lifecycle, Active);
        assert!(record.previous_record_digest.is_none());
    }

    #[test]
    fn certificate_policy_uses_every_selected_predicate() {
        let instruction = round_trip(POLICY);
        let record = &instruction
            .as_any()
            .downcast_ref::<RegisterPrivacyZkX509CertificatePolicyV1>()
            .unwrap()
            .record;
        record.validate_initial().unwrap();
        assert_eq!(
            record.record_digest,
            record.compute_record_digest().unwrap()
        );
        assert_eq!(record.trust_anchor_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(record.policy_id, PrivacyPolicyIdV1::new([0x1a; 32]));
        assert_eq!(record.policy_digest, PrivacyPolicyDigestV1::new([0x2b; 32]));
        let usage = record.required_key_usage;
        assert!(usage.digital_signature.is_required() && usage.key_agreement.is_required());
        assert!(!usage.content_commitment.is_required() && !usage.key_encipherment.is_required());
        assert_eq!(
            record.required_extended_key_usages,
            [
                Usage::ClientAuthentication,
                Usage::DocumentSigning,
                Usage::WalletIdentity
            ]
        );
        assert_eq!(record.required_disclosed_attribute_indices, [0, 2, 3]);

        let mut params = selections(POLICY);
        params.insert(
            "required_disclosed_attribute_indices".into(),
            norito::json!([]),
        );
        params.insert(
            "required_extended_key_usages".into(),
            norito::json!(["wallet_identity"]),
        );
        let other = build(POLICY, &params).unwrap();
        let other = &other
            .as_any()
            .downcast_ref::<RegisterPrivacyZkX509CertificatePolicyV1>()
            .unwrap()
            .record;
        assert!(other.required_disclosed_attribute_indices.is_empty());
        assert_eq!(other.required_extended_key_usages, [Usage::WalletIdentity]);
        assert_ne!(other.record_digest, record.record_digest);
    }

    #[test]
    fn crl_keeps_unsigned_number_and_signed_window_separate_from_inclusion_freshness() {
        let instruction = round_trip(CRL);
        let record = instruction
            .as_any()
            .downcast_ref::<RegisterPrivacyZkX509CrlV1>()
            .unwrap()
            .record;
        record.validate_initial().unwrap();
        assert_eq!(
            record.record_digest,
            record.compute_record_digest().unwrap()
        );
        assert_eq!(record.trust_anchor_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(
            record.certificate_policy_id,
            PrivacyPolicyIdV1::new([0x1a; 32])
        );
        assert_eq!(
            record.crl_der_digest,
            PrivacyX509CrlDerDigestV1::new([0x3c; 32])
        );
        assert_eq!(
            record.issuer_spki_digest,
            PrivacyX509CrlIssuerSpkiDigestV1::new([0x4d; 32])
        );
        assert_eq!(record.crl_number, u64::MAX);
        assert_eq!(record.this_update_unix_seconds, 1_700_000_000);
        assert_eq!(record.next_update_unix_seconds, 1_700_000_600);
        let bounds = PrivacyZkX509PresentationBoundsV1::from_crl(record.update_interval()).unwrap();
        assert!(bounds.contains_unix_seconds(1_700_000_300));
        assert!(!bounds.contains_unix_seconds(1_700_000_301));
        let mut params = selections(CRL);
        params.insert("crl_number".into(), norito::json!(0));
        assert!(build(CRL, &params).is_ok());
    }

    #[test]
    fn only_exact_initial_registration_selectors_and_fields_are_accepted() {
        for step in [ANCHOR, POLICY, CRL] {
            let params = selections(step);
            let json = to_json(&Value::Object(params.clone())).unwrap();
            for wrong in [
                ANCHOR,
                POLICY,
                CRL,
                "register_certificate_policy",
                "revoke_crl",
                "rotate_policy",
            ] {
                if wrong != step {
                    assert!(public_setup_from_json(PROTOCOL, wrong, &json, 369).is_err());
                }
            }
            for wrong in ["iroha-zk-ams-v1", "vega-existing-credential-zk-v1", "x509"] {
                assert!(public_setup_from_json(wrong, step, &json, 369).is_err());
            }
            for name in [
                "record_epoch",
                "previous_record_digest_hex",
                "record_digest_hex",
                "lifecycle",
                "ca_membership_root_epoch",
            ] {
                let mut bad = params.clone();
                bad.insert(name.into(), norito::json!("revoked"));
                assert!(matches!(build(step, &bad), Err(INVALID)));
            }
            for name in params.keys() {
                let mut bad = params.clone();
                let value = bad.remove(name).unwrap();
                assert!(build(step, &bad).is_err());
                bad.insert("unexpected".into(), value);
                assert!(build(step, &bad).is_err());
                if name.ends_with("_hex") {
                    for text in ["00".repeat(32), "AB".repeat(32), "ab".repeat(31)] {
                        let mut bad = params.clone();
                        bad.insert(name.clone(), Value::String(text));
                        assert!(build(step, &bad).is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn rejects_partial_or_coerced_usage_and_noncanonical_policy_lists() {
        for (name, value) in [
            ("digital_signature", Value::Bool(false)),
            ("content_commitment", norito::json!(1)),
            ("key_encipherment", norito::json!("false")),
            ("key_agreement", Value::Null),
            ("unexpected", Value::Bool(true)),
        ] {
            let mut bad = selections(POLICY);
            let usage = bad
                .get_mut("required_key_usage")
                .unwrap()
                .as_object_mut()
                .unwrap();
            usage.insert(name.into(), value);
            assert!(build(POLICY, &bad).is_err());
        }
        for (name, value) in [
            (
                "required_key_usage",
                norito::json!({"digital_signature": true}),
            ),
            ("required_extended_key_usages", norito::json!([])),
            (
                "required_extended_key_usages",
                norito::json!(["ClientAuthentication"]),
            ),
            (
                "required_extended_key_usages",
                norito::json!(["wallet_identity", "wallet_identity"]),
            ),
            (
                "required_extended_key_usages",
                norito::json!(["wallet_identity", "document_signing"]),
            ),
            (
                "required_disclosed_attribute_indices",
                norito::json!([0, 0]),
            ),
            (
                "required_disclosed_attribute_indices",
                norito::json!([2, 1]),
            ),
            ("required_disclosed_attribute_indices", norito::json!([4])),
            ("required_disclosed_attribute_indices", norito::json!([256])),
            (
                "required_disclosed_attribute_indices",
                norito::json!([false]),
            ),
        ] {
            let mut bad = selections(POLICY);
            bad.insert(name.into(), value);
            assert!(build(POLICY, &bad).is_err());
        }
    }

    #[test]
    fn rejects_coerced_crl_fields_and_impossible_inclusion_windows() {
        for name in [
            "crl_number",
            "this_update_unix_seconds",
            "next_update_unix_seconds",
        ] {
            for value in [
                Value::Bool(true),
                norito::json!("1"),
                Value::Number(Number::I64(-1)),
                Value::Number(Number::F64(1.0)),
                Value::Number(Number::U128(u128::from(u64::MAX) + 1)),
            ] {
                let mut bad = selections(CRL);
                bad.insert(name.into(), value);
                assert!(build(CRL, &bad).is_err());
            }
        }
        for (start, end) in [
            (17, 16),
            (17, 17),
            (ZK_X509_MAX_UNIX_SECONDS_V1 + 1, u64::MAX),
        ] {
            let mut bad = selections(CRL);
            bad.insert("this_update_unix_seconds".into(), norito::json!(start));
            bad.insert("next_update_unix_seconds".into(), norito::json!(end));
            assert!(build(CRL, &bad).is_err());
        }
    }
}
