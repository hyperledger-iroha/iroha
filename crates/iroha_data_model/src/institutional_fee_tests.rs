//! Separate-protocol codec, exact-consent and window boundaries; no execution authority fixtures.
use super::*;
use crate::account::{MultisigMember, MultisigPolicy};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_model_base::{domain::DomainId, name::Name};
use std::str::FromStr;

fn single(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    )
}
fn institution(seed: u8) -> AccountId {
    let members = [single(seed), single(seed + 1)]
        .iter()
        .map(|a| {
            MultisigMember::new(a.controller().single_signatory().unwrap().clone(), 1).unwrap()
        })
        .collect();
    AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap())
}
fn selector() -> InstitutionalFeeWindowPolicyV1 {
    InstitutionalFeeWindowPolicyV1 {
        schema_version: 1,
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"network",
        ))),
        max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
        institutional_multisig_accounts: vec![institution(1)],
    }
}
fn terms(now: u64) -> InstitutionalFeeTermsV1 {
    let policy = selector();
    let payer = policy.institutional_multisig_accounts[0].clone();
    let asset = crate::asset::AssetDefinitionId::derive_from_components(
        DomainId::try_new("fees", "validation").unwrap(),
        Name::from_str("fee").unwrap(),
    );
    let source = AssetId::new(asset.clone(), payer.clone());
    let (start, end) = honiara_month_bounds(now).unwrap();
    InstitutionalFeeTermsV1 {
        schema_version: 1,
        network_id: policy.network_id,
        selector_definition_id: DefinitionId([1; 32]),
        selector_hash: policy.selector_hash().unwrap(),
        execution_expectation: ExpectationV1 {
            bindings: vec![],
            services_profile: DefinitionId([2; 32]),
            kernel: DefinitionId([3; 32]),
            commitment_profile: DefinitionId([4; 32]),
            definitions: vec![],
            exact_bindings: true,
        },
        account_id: payer,
        multisig_spec_hash: Hash::new(b"structural-spec-frame"),
        source_asset_id: source.clone(),
        destination_account_id: single(3),
        principal_minor_units: 100,
        fee_source_asset_id: source,
        fee_destination_asset_id: AssetId::new(asset, single(4)),
        pricing_policy_hash: Hash::new(b"price"),
        pricing_policy_revision: 1,
        billing_month_start_ms: start,
        fee_minor_units: 10,
        expires_at_ms: (now + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS).min(end),
    }
}
#[test]
fn selector_requires_exact_bounded_sorted_multisig_accounts() {
    let original = selector();
    original.validate().unwrap();
    for bad in [
        vec![],
        vec![single(8)],
        vec![institution(1), institution(1)],
        (1..=33).map(|n| institution(n * 2)).collect(),
    ] {
        let mut value = original.clone();
        value.institutional_multisig_accounts = bad;
        assert!(value.validate().is_err());
    }
    let mut value = original.clone();
    value.institutional_multisig_accounts = vec![institution(8), institution(10)];
    value.institutional_multisig_accounts.sort();
    value.validate().unwrap();
    value.institutional_multisig_accounts.reverse();
    assert!(value.validate().is_err());
    value = original.clone();
    value.max_approval_window_ms += 1;
    assert!(value.validate().is_err());
    value = original.clone();
    value.institutional_multisig_accounts = vec![institution(10)];
    assert_ne!(
        original.selector_hash().unwrap(),
        value.selector_hash().unwrap()
    );
}
#[test]
fn institutional_original_deadline_is_clipped_by_day_spec_and_month() {
    let now = 1_793_451_600_000u64 + 1000;
    let mut value = terms(now);
    value
        .validate_proposal_window(now, now + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
        .unwrap();
    value.expires_at_ms += 1;
    assert!(
        value
            .validate_proposal_window(now, now + 2 * INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
            .is_err()
    );
    value = terms(now);
    assert!(value.validate_proposal_window(now, now + 30_000).is_err());
    value.expires_at_ms = now + 30_000;
    value.validate_proposal_window(now, now + 30_000).unwrap();
    value.expires_at_ms = now;
    assert!(value.validate_proposal_window(now, now + 30_000).is_err());
    let (_, end) = honiara_month_bounds(now).unwrap();
    let value = terms(end - 1);
    assert_eq!(value.expires_at_ms, end);
    value
        .validate_proposal_window(end - 1, end + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
        .unwrap();
    assert!(
        value
            .validate_proposal_window(end, end + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
            .is_err()
    );
    assert!(
        value
            .validate_proposal_window(u64::MAX - 1, u64::MAX)
            .is_err()
    );
}
#[test]
fn institutional_terms_codec_requires_explicit_hash_and_exact_fields() {
    let value = terms(1_793_451_600_000 + 1000);
    let bytes = norito::encode_canonical(&value).unwrap();
    assert_eq!(
        norito::decode_canonical::<InstitutionalFeeTermsV1>(&bytes).unwrap(),
        value
    );
    let json = norito::json::to_json(&value).unwrap();
    assert_eq!(
        norito::json::from_str::<InstitutionalFeeTermsV1>(&json).unwrap(),
        value
    );
    let hash = hex::encode(value.selector_hash.as_ref());
    assert!(json.contains(&hash));
    assert!(
        norito::json::from_str::<InstitutionalFeeTermsV1>(
            &json.replace(&hash, &hash.to_uppercase())
        )
        .is_err()
    );
    assert!(
        norito::json::from_str::<InstitutionalFeeTermsV1>(
            &json.replace(&format!("\"selector_hash\":\"{hash}\","), "")
        )
        .is_err()
    );
    let mut changed = value.clone();
    changed.fee_minor_units += 1;
    assert_ne!(value.terms_hash().unwrap(), changed.terms_hash().unwrap());
    changed = value.clone();
    changed.expires_at_ms -= 1;
    assert_ne!(value.terms_hash().unwrap(), changed.terms_hash().unwrap());
}
#[test]
fn fixed_protocol_and_selector_are_distinct_native_definitions() {
    let policy = selector();
    let protocol = protocol_descriptor_v1().unwrap();
    let selector = selector_descriptor_v1(&policy).unwrap();
    assert_ne!(protocol.id().unwrap(), selector.id().unwrap());
    let mut changed = policy;
    changed.institutional_multisig_accounts = vec![institution(10)];
    assert_ne!(
        selector.id().unwrap(),
        selector_descriptor_v1(&changed).unwrap().id().unwrap()
    );
    assert_eq!(protocol, protocol_descriptor_v1().unwrap());
}

#[test]
fn institutional_hash_json_preserves_native_bytes_and_refuses_missing_marker() {
    // Exercise every final-byte value: an unmarked digest must never be silently
    // rewritten into the consent or receipt identity of a different literal.
    for final_byte in 0..=u8::MAX {
        let mut bytes = [0x35; Hash::LENGTH];
        bytes[Hash::LENGTH - 1] = final_byte;
        let wire = format!("\"{}\"", hex::encode(bytes));
        let decoded = hash_json::deserialize(&mut norito::json::Parser::new(&wire));
        let optional = hash_json::option::deserialize(&mut norito::json::Parser::new(&wire));
        if final_byte & 1 == 0 {
            assert!(decoded.is_err(), "unmarked final byte {final_byte:#04x}");
            assert!(
                optional.is_err(),
                "unmarked optional hash {final_byte:#04x}"
            );
        } else {
            assert_eq!(decoded.unwrap().as_ref(), &bytes);
            assert_eq!(optional.unwrap().unwrap().as_ref(), &bytes);
        }
    }
    assert_eq!(
        hash_json::option::deserialize(&mut norito::json::Parser::new("null")).unwrap(),
        None
    );
    let value = terms(1_793_451_601_000);
    let wire = norito::json::to_json(&value).unwrap();
    for hash in [
        value.selector_hash,
        value.multisig_spec_hash,
        value.pricing_policy_hash,
    ] {
        let mut unmarked: [u8; Hash::LENGTH] = *hash.as_ref();
        unmarked[Hash::LENGTH - 1] &= !1;
        let substituted = wire.replace(&hex::encode(hash.as_ref()), &hex::encode(unmarked));
        assert!(norito::json::from_str::<InstitutionalFeeTermsV1>(&substituted).is_err());
    }
}

#[test]
fn selector_frame_bound_covers_embedded_multisig_controllers() {
    let keys: Vec<_> = (1..=200u8)
        .map(|seed| {
            single(seed)
                .controller()
                .single_signatory()
                .unwrap()
                .clone()
        })
        .collect();
    let mut value = selector();
    value.institutional_multisig_accounts = (1..=32u16)
        .map(|threshold| {
            AccountId::new_multisig(
                MultisigPolicy::new(
                    threshold,
                    keys.iter()
                        .map(|key| MultisigMember::new(key.clone(), 1).unwrap())
                        .collect(),
                )
                .unwrap(),
            )
        })
        .collect();
    value.institutional_multisig_accounts.sort();
    assert_eq!(
        value.institutional_multisig_accounts.len(),
        MAX_INSTITUTIONAL_FEE_ACCOUNTS
    );
    assert!(
        norito::canonical_frame_len(&value).unwrap() > MAX_INSTITUTIONAL_FEE_SELECTOR_FRAME_BYTES
    );
    assert_eq!(
        value.validate(),
        Err("institutional selector exceeds its 64 KiB canonical frame bound")
    );
}

#[test]
fn institutional_execution_expectation_hash_binds_every_native_closure_field() {
    let original = terms(1_800_000_000_000).execution_expectation;
    let expected = institutional_execution_expectation_hash_v1(&original).unwrap();
    let frame = norito::encode_canonical(&original).unwrap();
    assert_eq!(
        expected,
        Hash::new_from_chunks(&[INSTITUTIONAL_EXECUTION_EXPECTATION_HASH_DOMAIN_V1, &frame])
    );
    assert_ne!(expected, Hash::new(&frame));
    for case in 0..6 {
        let mut changed = original.clone();
        match case {
            0 => changed.services_profile = DefinitionId([9; 32]),
            1 => changed.kernel = DefinitionId([9; 32]),
            2 => changed.commitment_profile = DefinitionId([9; 32]),
            3 => changed.definitions.push(DefinitionId([9; 32])),
            4 => changed.exact_bindings = false,
            _ => changed
                .bindings
                .push(crate::runtime::definition::BindingV1 {
                    wire_id: "iroha.institutional_fee.propose_payment.v1".into(),
                    interface: DefinitionId([10; 32]),
                    implementation: DefinitionId([11; 32]),
                }),
        }
        assert_ne!(
            expected,
            institutional_execution_expectation_hash_v1(&changed).unwrap()
        );
    }
}

#[test]
fn institutional_commitment_preimage_preserves_full_frame_domain_and_tuple() {
    let network = selector().network_id;
    let payer = institution(12);
    let nonce = [37; 32];
    let frame = institutional_proposal_id_preimage_frame_v1(&network, &payer, &nonce).unwrap();
    let original_frame = norito::encode_canonical(&(network, payer.clone(), nonce)).unwrap();
    assert_eq!(frame, original_frame);
    assert!(frame.len() <= MAX_INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAME_BYTES);
    assert_eq!(
        norito::decode_canonical::<(NetworkId, AccountId, [u8; 32])>(&frame).unwrap(),
        (network, payer.clone(), nonce)
    );
    let view = norito::core::from_bytes_view(&frame).unwrap();
    let id = institutional_proposal_id_v1(&network, &payer, &nonce).unwrap();
    assert_eq!(
        id,
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", &frame])
    );
    // Neither an unframed hash nor omission of the exact NUL-terminated domain is equivalent.
    assert_ne!(
        id,
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", view.as_bytes()])
    );
    assert_ne!(
        id,
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1", &frame])
    );
    assert_ne!(id, Hash::new(&frame));
    let other_network =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other network")));
    for changed in [
        institutional_proposal_id_preimage_frame_v1(&other_network, &payer, &nonce).unwrap(),
        institutional_proposal_id_preimage_frame_v1(&network, &institution(14), &nonce).unwrap(),
        institutional_proposal_id_preimage_frame_v1(&network, &payer, &[38; 32]).unwrap(),
    ] {
        assert_ne!(
            id,
            Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", &changed])
        );
    }
    let _ambient = norito::core::DecodeFlagsGuard::enter(0);
    assert_eq!(
        institutional_proposal_id_preimage_frame_v1(&network, &payer, &nonce).unwrap(),
        frame
    );
}

#[test]
fn institutional_commitment_preimage_refuses_oversized_account_without_changing_native_id() {
    let members = (0u16..256)
        .map(|seed| {
            let pair =
                KeyPair::try_from_seed(seed.to_le_bytes().repeat(16), Algorithm::Ed25519).unwrap();
            MultisigMember::new(pair.public_key().clone(), 1).unwrap()
        })
        .collect();
    let payer = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
    let network = selector().network_id;
    let nonce = [37; 32];
    let original = norito::encode_canonical(&(network, payer.clone(), nonce)).unwrap();
    assert!(original.len() > MAX_INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAME_BYTES);
    assert!(matches!(
        institutional_proposal_id_preimage_frame_v1(&network, &payer, &nonce),
        Err(norito::core::BoundedEncodeError::FrameTooLarge { encoded_bytes, max_bytes })
            if encoded_bytes == original.len() && max_bytes == MAX_INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAME_BYTES
    ));
    // The new transport limit does not alter the separately owned native occurrence protocol.
    assert_eq!(
        institutional_proposal_id_v1(&network, &payer, &nonce).unwrap(),
        Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", &original])
    );
}

#[test]
fn institutional_instruction_constructors_preserve_exact_native_binary_and_json() {
    use crate::isi::institutional_fee::{
        ApproveInstitutionalPaymentV1, CancelInstitutionalPaymentV1, ProposeInstitutionalPaymentV1,
    };
    let exact_terms = terms(1_793_451_601_000);
    let account_id = exact_terms.account_id.clone();
    let proposal_id = Hash::new(b"public structural occurrence");
    let terms_hash = exact_terms.terms_hash().unwrap();
    macro_rules! unchanged {
        ($ty:ty, $actual:expr, $original:expr) => {{
            let actual = $actual;
            let original = $original;
            assert_eq!(actual, original);
            let frame = norito::encode_canonical(&actual).unwrap();
            assert_eq!(frame, norito::encode_canonical(&original).unwrap());
            assert_eq!(norito::decode_canonical::<$ty>(&frame).unwrap(), actual);
            let text = norito::json::to_json(&actual).unwrap();
            assert_eq!(text, norito::json::to_json(&original).unwrap());
            assert_eq!(norito::json::from_str::<$ty>(&text).unwrap(), actual);
        }};
    }
    unchanged!(
        ProposeInstitutionalPaymentV1,
        ProposeInstitutionalPaymentV1::new([37; 32], exact_terms.clone()),
        ProposeInstitutionalPaymentV1 {
            proposal_nonce: [37; 32],
            terms: exact_terms
        }
    );
    unchanged!(
        ApproveInstitutionalPaymentV1,
        ApproveInstitutionalPaymentV1::new(account_id.clone(), proposal_id, terms_hash),
        ApproveInstitutionalPaymentV1 {
            account_id: account_id.clone(),
            proposal_id,
            terms_hash
        }
    );
    unchanged!(
        CancelInstitutionalPaymentV1,
        CancelInstitutionalPaymentV1::new(account_id.clone(), proposal_id, terms_hash),
        CancelInstitutionalPaymentV1 {
            account_id,
            proposal_id,
            terms_hash
        }
    );
}
