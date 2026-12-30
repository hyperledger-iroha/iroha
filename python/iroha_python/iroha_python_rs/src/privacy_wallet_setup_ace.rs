//! Initial ZK-ACE policy registration from a complete public selection.
use super::{INVALID, Result};
use iroha_data_model::{
    isi::{InstructionBox, privacy::RegisterPrivacyZkAcePolicyV1},
    prelude::AssetDefinitionId,
    privacy::{
        PRIVACY_ZK_ACE_MAX_SOURCE_ACCOUNTS_V1, PRIVACY_ZK_ACE_POLICY_INITIAL_EPOCH_V1,
        PrivacyPolicyDigestV1, PrivacyPolicyIdV1, PrivacyZkAceIdentityCommitmentV1,
        PrivacyZkAcePolicyLifecycleV1, PrivacyZkAcePolicyRecordV1,
    },
};
use norito::json::{Map, Value};

fn fixed<const N: usize>(params: &Map, key: &str) -> Result<[u8; N]> {
    let text = params.get(key).and_then(Value::as_str).ok_or(INVALID)?;
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| INVALID)?;
    if hex::encode(bytes) != text {
        return Err(INVALID);
    }
    Ok(bytes)
}

/// Construct the active origin only. The caller selects the protocol and vault prefix.
pub(super) fn build(step: &str, params: &Map, prefix: u16) -> Result<InstructionBox> {
    if step != "register_policy" || params.len() != 5 {
        return Err(INVALID);
    }
    let asset = params.get("asset").and_then(Value::as_str).ok_or(INVALID)?;
    let definition = AssetDefinitionId::parse_address_literal(asset).map_err(|_| INVALID)?;
    if definition.to_string() != asset {
        return Err(INVALID);
    }
    let sources = params
        .get("source_allowlist")
        .and_then(Value::as_array)
        .filter(|items| (1..=PRIVACY_ZK_ACE_MAX_SOURCE_ACCOUNTS_V1).contains(&items.len()))
        .ok_or(INVALID)?;
    // Preserve the selected order. The record constructor requires strict
    // AccountId order, which need not be the lexicographic order of I105 text.
    let source_allowlist = sources
        .iter()
        .map(|item| {
            crate::parse_selected_account_id_native(
                item.as_str().ok_or(INVALID)?,
                "source_allowlist",
                prefix,
            )
            .map_err(|_| INVALID)
        })
        .collect::<Result<Vec<_>>>()?;
    let commitment =
        PrivacyZkAceIdentityCommitmentV1::from_le_bytes(fixed(params, "identity_commitment_hex")?)
            .ok_or(INVALID)?;
    let policy = PrivacyZkAcePolicyRecordV1::new(
        PrivacyPolicyIdV1::new(fixed(params, "policy_id_hex")?),
        commitment,
        PrivacyPolicyDigestV1::new(fixed(params, "policy_digest_hex")?),
        PRIVACY_ZK_ACE_POLICY_INITIAL_EPOCH_V1,
        definition,
        source_allowlist,
        PrivacyZkAcePolicyLifecycleV1::Active,
    )
    .map_err(|_| INVALID)?;
    policy.validate_initial().map_err(|_| INVALID)?;
    Ok(RegisterPrivacyZkAcePolicyV1::new(policy).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::prelude::AccountId;
    use iroha_model_base::{domain::DomainId, name::Name};

    const STEP: &str = "register_policy";
    const PREFIX: u16 = 369;

    fn asset() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("app", "universal").unwrap(),
            "test".parse::<Name>().unwrap(),
        )
    }

    fn sources() -> Vec<AccountId> {
        let mut accounts: Vec<_> = [1u8, 2]
            .into_iter()
            .map(|seed| {
                let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
                AccountId::new(key.public_key().clone())
            })
            .collect();
        accounts.sort();
        accounts
    }

    fn params() -> Map {
        let accounts = sources()
            .iter()
            .map(|id| Value::String(id.to_i105_for_discriminant(PREFIX).unwrap()))
            .collect();
        Map::from([
            ("asset".into(), Value::String(asset().to_string())),
            ("policy_id_hex".into(), Value::String("ab".repeat(32))),
            ("policy_digest_hex".into(), Value::String("cd".repeat(32))),
            (
                "identity_commitment_hex".into(),
                Value::String("12".repeat(48)),
            ),
            ("source_allowlist".into(), Value::Array(accounts)),
        ])
    }

    #[test]
    fn registers_the_selected_active_origin_with_its_canonical_digest() {
        let instruction = build(STEP, &params(), PREFIX).unwrap();
        let wire = norito::to_bytes(&instruction).unwrap();
        let decoded = norito::decode_from_bytes::<InstructionBox>(&wire).unwrap();
        assert_eq!(norito::to_bytes(&decoded).unwrap(), wire);
        let record = &decoded
            .as_any()
            .downcast_ref::<RegisterPrivacyZkAcePolicyV1>()
            .unwrap()
            .policy;
        record.validate_initial().unwrap();
        assert_eq!(record.policy_id, PrivacyPolicyIdV1::new([0xab; 32]));
        assert_eq!(record.identity_commitment.as_bytes(), &[0x12; 48]);
        assert_eq!(record.policy_digest, PrivacyPolicyDigestV1::new([0xcd; 32]));
        assert_eq!(record.source_allowlist, sources());
        assert_eq!(record.asset_definition_id, asset());
        assert_eq!(record.authorization_epoch, 1);
        assert_eq!(record.lifecycle, PrivacyZkAcePolicyLifecycleV1::Active);
    }

    #[test]
    fn rejects_foreign_noncanonical_and_reordered_sources() {
        let mut input = params();
        assert!(build(STEP, &input, 117).is_err());
        let first = input["source_allowlist"].as_array().unwrap()[0].clone();
        let mut reversed = input["source_allowlist"].as_array().unwrap().clone();
        reversed.reverse();
        for invalid in [
            Value::Array(vec![]),
            Value::Array(reversed),
            Value::Array(vec![first.clone(), first.clone()]),
            Value::Array(vec![
                first.clone();
                PRIVACY_ZK_ACE_MAX_SOURCE_ACCOUNTS_V1 + 1
            ]),
            Value::Array(vec![Value::String(format!(" {}", first.as_str().unwrap()))]),
            Value::Array(vec![Value::String("alias@app.universal".into())]),
            Value::Array(vec![Value::Null]),
            first,
        ] {
            input.insert("source_allowlist".into(), invalid);
            assert!(build(STEP, &input, PREFIX).is_err());
        }
    }

    #[test]
    fn rejects_overrides_zero_digests_and_noncanonical_goldilocks_lanes() {
        assert!(build("rotate_policy", &params(), PREFIX).is_err());
        for field in params().keys() {
            let mut missing = params();
            missing.remove(field);
            assert!(build(STEP, &missing, PREFIX).is_err());
        }
        for (field, text) in [
            ("authorization_epoch", "1".to_owned()),
            ("record_digest_hex", "ef".repeat(32)),
            ("asset", "asset#app.universal".to_owned()),
            ("policy_id_hex", "AB".repeat(32)),
            ("policy_id_hex", "00".repeat(32)),
            ("policy_digest_hex", "cd".repeat(31)),
            ("policy_digest_hex", "00".repeat(32)),
            ("identity_commitment_hex", "12".repeat(32)),
            ("identity_commitment_hex", "00".repeat(48)),
            ("identity_commitment_hex", "ff".repeat(8) + &"12".repeat(40)),
        ] {
            let mut input = params();
            input.insert(field.into(), Value::String(text));
            assert!(build(STEP, &input, PREFIX).is_err(), "{field}");
        }
    }
}
