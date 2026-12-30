//! Runtime and confidentiality regressions for atomic private settlement.

use super::*;

#[path = "tests/cleanup_envelope.rs"]
mod cleanup_envelope;

#[test]
fn proof_digest_helper_is_domain_and_length_separated() {
    let proof = b"atomic-private-settlement-proof";
    assert_eq!(
        private_settlement_proof_digest_v1(proof),
        private_settlement_proof_digest_v1(proof)
    );
    assert_ne!(private_settlement_proof_digest_v1(proof), Hash::new(proof));
    let mut suffixed = proof.to_vec();
    suffixed.push(0);
    assert_ne!(
        private_settlement_proof_digest_v1(proof),
        private_settlement_proof_digest_v1(&suffixed)
    );
}
use crate::privacy::{PrivacyEncryptionKeyV1, PrivacyRecipientIdV1};
use crate::{
    account::{MultisigMember, MultisigPolicy},
    block::BlockHeader,
};
use iroha_crypto::{Algorithm, HashOf, HybridKeyPair, KeyPair};
use iroha_model_base::domain::DomainId;

/// Whether both halves of a hybrid view key were wiped.
fn view_key_is_scrubbed(key: &PrivateSettlementRecipientViewKeyV1) -> bool {
    key.x25519 == [0; 32] && key.ml_kem_768.iter().all(|byte| *byte == 0)
}

/// A syntactically valid hybrid view key whose halves are filled with `fill`.
fn test_view_key(fill: u8) -> PrivateSettlementRecipientViewKeyV1 {
    PrivateSettlementRecipientViewKeyV1::new(
        [fill; 32],
        &[fill; PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1],
    )
}

#[test]
fn hybrid_view_keys_refuse_a_zero_half_and_redact_debug() {
    let mut key = test_view_key(7);
    assert!(!key.has_zero_half());
    assert_eq!(
        format!("{key:?}"),
        "PrivateSettlementRecipientViewKeyV1(<redacted>)"
    );
    let encoded = norito::encode_canonical(&key).expect("encode view key");
    assert_eq!(
        norito::decode_canonical::<PrivateSettlementRecipientViewKeyV1>(&encoded)
            .expect("decode view key"),
        key
    );
    key.ml_kem_768.fill(0);
    assert!(key.has_zero_half());
    let mut key = test_view_key(7);
    key.zeroize_for_confidential_discard();
    assert!(key.x25519 == [0; 32] && key.ml_kem_768.iter().all(|byte| *byte == 0));
}

#[test]
fn hybrid_view_keys_encode_raw_and_refuse_every_other_ml_kem_width() {
    let key = test_view_key(9);
    assert_eq!(
        PrivateSettlementRecipientViewKeyV1::new(
            [9; 32],
            &[9; PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1]
        ),
        key
    );
    assert_eq!(
        key.ml_kem_768(),
        [9; PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1]
    );
    // 32 + 1,184 key bytes and a few framing bytes, not two bytes per key byte.
    let encoded = norito::encode_canonical(&key)
        .expect("encode view key")
        .len();
    assert!((1_216..1_216 + 96).contains(&encoded), "{encoded} bytes");
    // The type that carries the key on the wire inherits its width rule.
    let recipient = KeyPair::from_seed(vec![0xB2; 32], Algorithm::Ed25519);
    let carrier = |recipient_view_key| PrivateSettlementAuditOutputV1 {
        role: PrivateSettlementAuditOutputRoleV1::SettlementRecipient,
        recipient_view_key,
        view_key_authorization: placeholder_view_key_authorization(&recipient),
        encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
            ephemeral_secret: [0xF1; 32],
            ml_kem_seed: [0xF1; 32],
        },
        note: active_opening(0xD2, 100),
    };
    let carried = |output: &PrivateSettlementAuditOutputV1| {
        let bytes = norito::encode_canonical(output).expect("encode carrier");
        let json = norito::json::to_json(output).expect("carrier json");
        (
            norito::decode_canonical::<PrivateSettlementAuditOutputV1>(&bytes).ok(),
            norito::json::from_json::<PrivateSettlementAuditOutputV1>(&json).ok(),
        )
    };
    let output = carrier(key.clone());
    assert_eq!(carried(&output), (Some(output.clone()), Some(output)));
    for width in [
        0,
        PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1 - 1,
        PRIVATE_SETTLEMENT_ML_KEM_768_PUBLIC_KEY_BYTES_V1 + 1,
    ] {
        let wrong = PrivateSettlementRecipientViewKeyV1 {
            x25519: [9; 32],
            ml_kem_768: vec![9; width],
        };
        assert_eq!(carried(&carrier(wrong.clone())), (None, None));
        let bytes = norito::encode_canonical(&wrong).expect("encode");
        assert!(norito::decode_canonical::<PrivateSettlementRecipientViewKeyV1>(&bytes).is_err());
        let json = norito::json::to_json(&wrong).expect("json");
        assert!(norito::json::from_json::<PrivateSettlementRecipientViewKeyV1>(&json).is_err());
    }
    let json = norito::json::to_json(&key).expect("json");
    assert_eq!(
        norito::json::from_json::<PrivateSettlementRecipientViewKeyV1>(&json).expect("from json"),
        key
    );
}

#[test]
fn settlement_ciphertexts_must_have_the_exact_hybrid_codec_shape() {
    let mut ciphertext = vec![1; PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1];
    ciphertext[..4].copy_from_slice(&PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1);
    let output = |ciphertext: Vec<u8>| PrivacyEncryptedOutputV1 {
        recipient: PrivacyRecipientIdV1::new([2; 32]),
        ephemeral_public_key: PrivacyEncryptionKeyV1::new([3; 32]),
        commitment: PrivacyCommitmentV1::new([4; 32]),
        ciphertext,
    };
    assert!(private_settlement_encrypted_output_has_codec_shape_v1(
        &output(ciphertext.clone())
    ));
    let mut ordinary = ciphertext.clone();
    ordinary[..4].copy_from_slice(b"IPNE");
    assert!(!private_settlement_encrypted_output_has_codec_shape_v1(
        &output(ordinary)
    ));
    let mut short = ciphertext.clone();
    short.pop();
    assert!(!private_settlement_encrypted_output_has_codec_shape_v1(
        &output(short)
    ));
    for range in [4..1_092, 1_092..1_116, 1_116..1_312] {
        let mut zeroed = ciphertext.clone();
        zeroed[range.clone()].fill(0);
        assert!(
            !private_settlement_encrypted_output_has_codec_shape_v1(&output(zeroed)),
            "zero part {range:?} accepted"
        );
    }
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([
        seed,
    ])))
}

fn hash(seed: u8) -> Hash {
    Hash::new([seed])
}

// Independent test projection for canonical encoding, carrier-count mutations and scrubbing.
fn reimbursement_terms_material(
    plaintext: &PrivateSettlementAuditPlaintextV1,
    success_fee_bearing_carriers: u8,
) -> PrivateSettlementReimbursementTermsMaterialV1 {
    PrivateSettlementReimbursementTermsMaterialV1 {
        network_id: plaintext.network_id,
        leg_ordinal: plaintext.leg_ordinal,
        route: plaintext.route,
        sponsor: plaintext.sponsor.clone(),
        asset_definition_id: plaintext.asset_definition_id.clone(),
        sponsor_reimbursement_amount: plaintext.sponsor_reimbursement_amount,
        fee_intent_digest: plaintext.fee_intent_digest,
        success_fee_bearing_carriers,
        settlement_expiry_height: plaintext.settlement_expiry_height,
        reimbursement_terms_salt: plaintext.reimbursement_terms_salt,
    }
}

fn legacy_signature_preimage<T: norito::NoritoSerialize>(domain: &[u8], body: &T) -> Vec<u8> {
    let body = norito::encode_canonical(body).expect("legacy canonical body encoding");
    let mut preimage = Vec::with_capacity(domain.len() + 8 + body.len());
    preimage.extend_from_slice(domain);
    preimage.extend_from_slice(
        &u64::try_from(body.len())
            .expect("fixture body length fits u64")
            .to_le_bytes(),
    );
    preimage.extend_from_slice(&body);
    preimage
}

#[test]
fn audit_payer_input_json_requires_explicit_dummy_domain() {
    let input = PrivateSettlementAuditPayerInputV1 {
        input_ordinal: 0,
        active: true,
        commitment: PrivacyCommitmentV1::new([1; 32]),
        nullifier: PrivacyNullifierV1::new([2; 32]),
        note_spending_authority: [3; 32],
        dummy_domain: None,
    };
    let value = norito::json::to_value(&input).expect("encode payer input JSON");
    assert_eq!(value.get("dummy_domain"), Some(&norito::json::Value::Null));
    let decoded = norito::json::from_value::<PrivateSettlementAuditPayerInputV1>(value.clone())
        .expect("explicit null dummy domain decodes");
    assert_eq!(decoded, input);

    let mut omitted = value;
    omitted
        .as_object_mut()
        .expect("payer input is a JSON object")
        .remove("dummy_domain");
    let error = norito::json::from_value::<PrivateSettlementAuditPayerInputV1>(omitted)
        .expect_err("omitted dummy domain must reject");
    assert!(error.to_string().contains("missing field `dummy_domain`"));
}

#[test]
fn audit_note_opening_json_requires_explicit_dummy_domain() {
    let opening = active_opening(4, 9);
    let value = norito::json::to_value(&opening).expect("encode audit note opening JSON");
    assert_eq!(value.get("dummy_domain"), Some(&norito::json::Value::Null));
    let decoded = norito::json::from_value::<PrivateSettlementAuditNoteOpeningV1>(value.clone())
        .expect("explicit null dummy domain decodes");
    assert_eq!(decoded, opening);

    let mut omitted = value;
    omitted
        .as_object_mut()
        .expect("audit note opening is a JSON object")
        .remove("dummy_domain");
    let error = norito::json::from_value::<PrivateSettlementAuditNoteOpeningV1>(omitted)
        .expect_err("omitted dummy domain must reject");
    assert!(error.to_string().contains("missing field `dummy_domain`"));
}

fn route(dataspace: u64) -> PrivateSettlementRouteV1 {
    PrivateSettlementRouteV1 {
        dataspace_id: DataSpaceId::new(dataspace),
        lane_id: LaneId::new(u32::try_from(dataspace).expect("fixture lane fits u32")),
        lane_incarnation: Hash::new(dataspace.to_le_bytes()),
    }
}

fn manifest(count: usize) -> AtomicPrivateSettlementV1 {
    let sponsor_key = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
    let mut manifest = AtomicPrivateSettlementV1 {
        version: AtomicPrivateSettlementV1::VERSION,
        network_id: network(1),
        bundle_id: hash(2),
        authority_context_height: 10,
        expiry_height: 100,
        sponsor: AccountId::new(sponsor_key.public_key().clone()),
        sponsor_policy: None,
        public_fee_intent: FeePaymentIntent::authority(Vec::new(), None),
        fee_intent_digest: hash(3),
        reimbursement_terms_commitment: hash(4),
        reimbursement_leg_ordinal: 0,
        legs: (0..count)
            .map(|index| {
                let ordinal = u8::try_from(index).expect("fixture ordinal fits u8");
                PrivateSettlementLegCommitmentV1 {
                    ordinal,
                    route: route(u64::try_from(index + 1).expect("fixture route fits u64")),
                    pool_id: PrivacyPoolIdV1::new([ordinal.saturating_add(1); 32]),
                    asset_binding_commitment: hash(ordinal.saturating_add(40)),
                    audit_policy_digest: hash(ordinal.saturating_add(70)),
                    payload_digest: hash(ordinal.saturating_add(90)),
                    availability_certificate_digest: hash(ordinal.saturating_add(100)),
                    delta_digest: hash(ordinal.saturating_add(110)),
                }
            })
            .collect(),
    };
    manifest.fee_intent_digest = manifest
        .computed_fee_intent_digest()
        .expect("fixture fee intent hashes");
    manifest.bundle_id = manifest
        .computed_bundle_id()
        .expect("fixture bundle hashes");
    manifest
}

fn measured_bytes32(label: &[u8], index: usize, slot: u8) -> [u8; 32] {
    let digest = Hash::new_from_chunks(&[
        b"private-settlement-wire-size-fixture-v1",
        label,
        &u64::try_from(index)
            .expect("fixture index fits u64")
            .to_le_bytes(),
        &[slot],
    ]);
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(digest.as_ref());
    bytes
}

fn measured_validator_material() -> (Vec<PeerId>, Vec<Vec<u8>>) {
    measured_validator_material_in(Algorithm::BlsNormal)
}

/// Four validators of one suite, with the roster proofs that suite carries.
fn measured_validator_material_in(algorithm: Algorithm) -> (Vec<PeerId>, Vec<Vec<u8>>) {
    measured_committee(algorithm, 0)
}

/// The `committee`-th distinct four-validator roster of one suite.
fn measured_committee(algorithm: Algorithm, committee: u8) -> (Vec<PeerId>, Vec<Vec<u8>>) {
    let keypairs = (0_u8..4)
        .map(|index| {
            let mut seed = vec![0xB0_u8.saturating_add(index); 32];
            if committee != 0 {
                seed[..2].copy_from_slice(&[0xC0, committee]);
            }
            KeyPair::from_seed(seed, algorithm)
        })
        .collect::<Vec<_>>();
    let validators = keypairs
        .iter()
        .map(|key| PeerId::from(key.public_key().clone()))
        .collect::<Vec<_>>();
    let validator_pops = keypairs
        .iter()
        .filter(|_| algorithm == Algorithm::BlsNormal)
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("fixture BLS proof of possession")
        })
        .collect::<Vec<_>>();
    (validators, validator_pops)
}

/// A placeholder quorum signature of the suite's exact width.
fn measured_quorum_signature(algorithm: Algorithm, fill: u8) -> PrivateSettlementQuorumSignatureV1 {
    if algorithm == Algorithm::BlsNormal {
        return PrivateSettlementQuorumSignatureV1::BlsNormal(
            [fill; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        );
    }
    PrivateSettlementQuorumSignatureV1::MlDsa65(PrivateSettlementMlDsa65QuorumV1 {
        signatures: core::array::from_fn(|_| {
            [fill; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1].into()
        }),
    })
}

fn measured_authority(
    route: PrivateSettlementRouteV1,
    validators: &[PeerId],
    validator_pops: &[Vec<u8>],
) -> PrivateSettlementCommitteeAuthorityV1 {
    let validators = validators.to_vec();
    PrivateSettlementCommitteeAuthorityV1 {
        route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: validator_pops.to_vec(),
    }
}

fn measured_delta(manifest: &AtomicPrivateSettlementV1, index: usize) -> PrivateSettlementDeltaV1 {
    let leg = &manifest.legs[index];
    let output_commitments = (0_u8..3)
        .map(|slot| PrivacyCommitmentV1::new(measured_bytes32(b"commitment", index, slot)))
        .collect::<Vec<_>>();
    let encrypted_outputs = output_commitments
        .iter()
        .copied()
        .enumerate()
        .map(|(slot, commitment)| {
            let slot = u8::try_from(slot).expect("fixture slot fits u8");
            let mut ciphertext =
                vec![slot.saturating_add(1); PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1];
            ciphertext[..4].copy_from_slice(&PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1);
            PrivacyEncryptedOutputV1 {
                recipient: PrivacyRecipientIdV1::new(measured_bytes32(b"recipient", index, slot)),
                ephemeral_public_key: PrivacyEncryptionKeyV1::new(measured_bytes32(
                    b"encryption-key",
                    index,
                    slot,
                )),
                commitment,
                ciphertext,
            }
        })
        .collect::<Vec<_>>();
    PrivateSettlementDeltaV1 {
        account_batch_digest: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        bundle_id: manifest.bundle_id,
        leg_ordinal: leg.ordinal,
        route: leg.route,
        pool_id: leg.pool_id,
        asset_binding_commitment: leg.asset_binding_commitment,
        anchor_root: PrivacyRootV1::new(measured_bytes32(b"anchor-root", index, 0)),
        anchor_epoch: 7,
        nullifiers: (0_u8..2)
            .map(|slot| PrivacyNullifierV1::new(measured_bytes32(b"nullifier", index, slot)))
            .collect(),
        output_commitments,
        encrypted_outputs,
        statement_digest: Hash::prehashed(measured_bytes32(b"statement", index, 0)),
        proof_digest: Hash::prehashed(measured_bytes32(b"proof", index, 0)),
        capsule_digest: Hash::prehashed(measured_bytes32(b"capsule", index, 0)),
        audit_policy_digest: leg.audit_policy_digest,
        audit_key_epoch: 3,
    }
}

pub fn measured_receipt(count: usize) -> PrivateSettlementReceiptV1 {
    measured_receipt_at(count, network(1), 10, 50)
}

pub(super) fn measured_receipt_at(
    count: usize,
    network_id: NetworkId,
    authority_context_height: u64,
    finalized_height: u64,
) -> PrivateSettlementReceiptV1 {
    measured_receipt_over(
        &[measured_validator_material()],
        count,
        network_id,
        authority_context_height,
        finalized_height,
    )
}

/// A receipt of `count` legs whose committees repeat `committees` in order. The catalog stores
/// each distinct roster once, so one shared roster is the smallest receipt and one roster per
/// leg the largest. Each leg is certified in its own committee's suite.
fn measured_receipt_over(
    committees: &[(Vec<PeerId>, Vec<Vec<u8>>)],
    count: usize,
    network_id: NetworkId,
    authority_context_height: u64,
    finalized_height: u64,
) -> PrivateSettlementReceiptV1 {
    let mut manifest = manifest(count);
    manifest.network_id = network_id;
    manifest.authority_context_height = authority_context_height;
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    let deltas = (0..count)
        .map(|index| measured_delta(&manifest, index))
        .collect::<Vec<_>>();
    for (leg, delta) in manifest.legs.iter_mut().zip(&deltas) {
        leg.delta_digest = delta.digest().expect("fixture delta hashes");
    }
    manifest.validate().expect("measured manifest validates");
    let manifest_digest = manifest.manifest_digest().expect("fixture manifest hashes");
    let authorities = manifest
        .legs
        .iter()
        .zip(committees.iter().cycle())
        .map(|(leg, (validators, validator_pops))| {
            measured_authority(leg.route, validators, validator_pops)
        })
        .collect::<Vec<_>>();
    let authority_catalog =
        PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, &authorities)
            .expect("fixture authority catalog compacts");
    let prepared_bundle_digest = hash(0xE1);
    let legs = deltas
        .into_iter()
        .zip(&authorities)
        .enumerate()
        .map(|(index, (delta, authority))| {
            let ordinal = u8::try_from(index).expect("fixture ordinal fits u8");
            let algorithm = authority.validators[0]
                .public_key()
                .try_algorithm()
                .expect("fixture key algorithm");
            let common = PrivateSettlementPhaseBodyV1 {
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                manifest_digest,
                leg_ordinal: ordinal,
                route: manifest.legs[index].route,
                delta_digest: delta.digest().expect("fixture delta hashes"),
                authority_digest: authority.digest().expect("fixture authority hashes"),
                prepared_bundle_digest: Hash::prehashed([0; Hash::LENGTH]),
                phase: PrivateSettlementPhaseV1::Prepare,
                authority_context_height: manifest.authority_context_height,
                expiry_height: manifest.expiry_height,
            };
            let prepare = PrivateSettlementPhaseCertificateV1 {
                body: common,
                authority_catalog_index: ordinal,
                signers_bitmap: 0b0111,
                quorum_signature: measured_quorum_signature(algorithm, 0xA1),
            };
            let mut commit_body = common;
            commit_body.phase = PrivateSettlementPhaseV1::Commit;
            commit_body.prepared_bundle_digest = prepared_bundle_digest;
            let commit = PrivateSettlementPhaseCertificateV1 {
                body: commit_body,
                authority_catalog_index: ordinal,
                signers_bitmap: 0b1011,
                quorum_signature: measured_quorum_signature(algorithm, 0xA2),
            };
            PrivateSettlementLegReceiptV1 {
                delta,
                prepare,
                commit,
            }
        })
        .collect();
    PrivateSettlementReceiptV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest,
        authority_catalog,
        legs,
        finalized_height,
    }
}

/// The fixture policy names the `KiB4` class of the fixture capsule in
/// `unbound_leg_payload`.
pub(super) fn policy(dataspace: DataSpaceId) -> (PrivateSettlementAuditPolicyV1, Vec<KeyPair>) {
    policy_with_padding(dataspace, PrivateSettlementCapsulePaddingV1::KiB4)
}

/// The fixture policy of [`policy`], fixing `capsule_padding` instead.
fn policy_with_padding(
    dataspace: DataSpaceId,
    capsule_padding: PrivateSettlementCapsulePaddingV1,
) -> (PrivateSettlementAuditPolicyV1, Vec<KeyPair>) {
    let signing_keys = vec![
        KeyPair::from_seed(vec![0x61; 32], Algorithm::Ed25519),
        KeyPair::from_seed(vec![0x62; 32], Algorithm::Ed25519),
    ];
    let mut auditors = Vec::new();
    for (index, signing) in signing_keys.iter().enumerate() {
        let mut rng = iroha_crypto::rng_from_seed_slice(&[
            0xA0_u8.saturating_add(u8::try_from(index).expect("fixture index fits u8"))
        ]);
        let encryption = HybridKeyPair::generate(&mut rng).expect("hybrid fixture key");
        auditors.push(PrivateSettlementAuditorV1 {
            auditor_id: AccountId::new(signing.public_key().clone()),
            signing_key: signing.public_key().clone(),
            encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(encryption.public()),
        });
    }
    auditors.sort_by(|left, right| left.auditor_id.cmp(&right.auditor_id));
    let body = PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: dataspace,
        policy_id: hash(7),
        revision: 1,
        key_epoch: 1,
        activation_height: 5,
        retirement_height: Some(500),
        min_approvals: 1,
        capsule_padding,
        auditors,
    };
    (
        PrivateSettlementAuditPolicyV1::new(body).expect("fixture policy is valid"),
        signing_keys,
    )
}

fn pool_governance_fixture() -> (
    PrivateSettlementAuditPolicyV1,
    PrivateSettlementPoolGovernanceV1,
    AssetDefinitionId,
) {
    let (policy, _) = policy(DataSpaceId::new(1));
    let asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
        "cbdc".parse().expect("fixture asset name"),
    );
    let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        route(1),
        PrivacyPoolIdV1::new([0x91; 32]),
        asset_definition_id.clone(),
        [0xA1; 32],
        &policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: 1,
            activation_height: 10,
            retirement_height: Some(400),
        },
    )
    .expect("fixture pool governance is valid");
    (policy, governance, asset_definition_id)
}

fn active_opening(seed: u8, value: u128) -> PrivateSettlementAuditNoteOpeningV1 {
    PrivateSettlementAuditNoteOpeningV1 {
        active: true,
        commitment: PrivacyCommitmentV1::new([seed; 32]),
        value,
        spending_authority: [seed.wrapping_add(1); 32],
        rho: [seed.wrapping_add(2); 32],
        blinding: [seed.wrapping_add(3); 32],
        memo_digest: [seed.wrapping_add(4); 32],
        dummy_domain: None,
    }
}

fn dummy_opening(seed: u8) -> PrivateSettlementAuditNoteOpeningV1 {
    PrivateSettlementAuditNoteOpeningV1 {
        active: false,
        commitment: PrivacyCommitmentV1::new([seed; 32]),
        value: 0,
        spending_authority: [seed.wrapping_add(2); 32],
        rho: [seed.wrapping_add(3); 32],
        blinding: [seed.wrapping_add(4); 32],
        memo_digest: [seed.wrapping_add(5); 32],
        dummy_domain: Some(hash(seed.wrapping_add(1))),
    }
}

fn placeholder_view_key_authorization(
    signing: &KeyPair,
) -> PrivateSettlementAuditViewKeyAuthorizationV1 {
    let body = PrivateSettlementAuditViewKeyAuthorizationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        purpose: Hash::new(OUTPUT_VIEW_KEY_AUTHORIZATION_DOMAIN_V1),
        network_id: network(1),
        bundle_id: hash(1),
        leg_ordinal: 0,
        route: route(1),
        output_ordinal: 0,
        role: PrivateSettlementAuditOutputRoleV1::SettlementRecipient,
        authorized_account: AccountId::new(signing.public_key().clone()),
        recipient_view_key: test_view_key(1),
        output_active: true,
        note_spending_authority: [2; 32],
        expiry_height: 1,
    };
    PrivateSettlementAuditViewKeyAuthorizationV1::new(
        body.clone(),
        vec![PrivateSettlementAuditViewKeySignatureV1::new(
            signing.public_key().clone(),
            SignatureOf::try_new(signing.private_key(), &body)
                .expect("placeholder authorization signs"),
        )],
        None,
    )
}

fn placeholder_payer_authorization(
    signing: &KeyPair,
) -> PrivateSettlementAuditPayerAuthorizationV1 {
    let body = PrivateSettlementAuditPayerAuthorizationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        purpose: Hash::new(PAYER_INPUT_AUTHORIZATION_DOMAIN_V1),
        network_id: network(1),
        bundle_id: hash(1),
        leg_ordinal: 0,
        route: route(1),
        payer: AccountId::new(signing.public_key().clone()),
        expiry_height: 1,
        inputs: vec![
            PrivateSettlementAuditPayerInputV1 {
                input_ordinal: 0,
                active: true,
                commitment: PrivacyCommitmentV1::new([1; 32]),
                nullifier: PrivacyNullifierV1::new([2; 32]),
                note_spending_authority: [3; 32],
                dummy_domain: None,
            },
            PrivateSettlementAuditPayerInputV1 {
                input_ordinal: 1,
                active: false,
                commitment: PrivacyCommitmentV1::new([4; 32]),
                nullifier: PrivacyNullifierV1::new([5; 32]),
                note_spending_authority: [6; 32],
                dummy_domain: Some(hash(7)),
            },
        ],
    };
    PrivateSettlementAuditPayerAuthorizationV1::new(
        body.clone(),
        vec![PrivateSettlementAuditPayerSignatureV1::new(
            signing.public_key().clone(),
            SignatureOf::try_new(signing.private_key(), &body)
                .expect("placeholder payer authorization signs"),
        )],
        None,
    )
}

fn authorize_payer_inputs(
    plaintext: &mut PrivateSettlementAuditPlaintextV1,
    nullifiers: &[PrivacyNullifierV1],
    signer: &KeyPair,
) {
    let body = plaintext
        .payer_authorization_body(nullifiers)
        .expect("fixture payer authorization body");
    plaintext.payer_authorization = PrivateSettlementAuditPayerAuthorizationV1::new(
        body.clone(),
        vec![PrivateSettlementAuditPayerSignatureV1::new(
            signer.public_key().clone(),
            SignatureOf::try_new(signer.private_key(), &body)
                .expect("fixture payer authorization signs"),
        )],
        None,
    );
}

fn authorize_output_view_keys(
    plaintext: &mut PrivateSettlementAuditPlaintextV1,
    signers: [&KeyPair; PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1],
) {
    for (index, signer) in signers.into_iter().enumerate() {
        let body = plaintext
            .output_view_key_authorization_body(index)
            .expect("fixture authorization body");
        plaintext.outputs[index].view_key_authorization =
            PrivateSettlementAuditViewKeyAuthorizationV1::new(
                body.clone(),
                vec![PrivateSettlementAuditViewKeySignatureV1::new(
                    signer.public_key().clone(),
                    SignatureOf::try_new(signer.private_key(), &body)
                        .expect("fixture authorization signs"),
                )],
                None,
            );
    }
}

fn audit_plaintext_fixture() -> (AtomicPrivateSettlementV1, PrivateSettlementAuditPlaintextV1) {
    let mut manifest = manifest(2);
    let sponsor = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
    let payer = KeyPair::from_seed(vec![0xB1; 32], Algorithm::Ed25519);
    let recipient = KeyPair::from_seed(vec![0xB2; 32], Algorithm::Ed25519);
    let asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
        "cbdc".parse().expect("fixture asset name"),
    );
    let mut plaintext = PrivateSettlementAuditPlaintextV1 {
        account_batch: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: 0,
        route: manifest.legs[0].route,
        pool_id: manifest.legs[0].pool_id,
        payer: AccountId::new(payer.public_key().clone()),
        payer_authorization: placeholder_payer_authorization(&payer),
        recipient: AccountId::new(recipient.public_key().clone()),
        sponsor: manifest.sponsor.clone(),
        asset_definition_id,
        asset_binding_salt: [0xC1; 32],
        amount: 100,
        sponsor_reimbursement_amount: 20,
        fee_intent_digest: manifest.fee_intent_digest,
        settlement_expiry_height: manifest.expiry_height,
        reimbursement_terms_salt: [0xC4; 32],
        memo: b"invoice-2026-08".to_vec(),
        policy_references: {
            let mut references = vec![hash(0xC2), hash(0xC3)];
            references.sort_unstable();
            references
        },
        inputs: vec![active_opening(0xD0, 120), dummy_opening(0xD1)],
        outputs: vec![
            PrivateSettlementAuditOutputV1 {
                role: PrivateSettlementAuditOutputRoleV1::SettlementRecipient,
                recipient_view_key: test_view_key(0xE1),
                view_key_authorization: placeholder_view_key_authorization(&recipient),
                encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
                    ephemeral_secret: [0xF1; 32],
                    ml_kem_seed: [0xF1; 32],
                },
                note: active_opening(0xD2, 100),
            },
            PrivateSettlementAuditOutputV1 {
                role: PrivateSettlementAuditOutputRoleV1::PayerChange,
                recipient_view_key: test_view_key(0xE2),
                view_key_authorization: placeholder_view_key_authorization(&payer),
                encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
                    ephemeral_secret: [0xF2; 32],
                    ml_kem_seed: [0xF2; 32],
                },
                note: dummy_opening(0xD3),
            },
            PrivateSettlementAuditOutputV1 {
                role: PrivateSettlementAuditOutputRoleV1::SponsorReimbursement,
                recipient_view_key: test_view_key(0xE3),
                view_key_authorization: placeholder_view_key_authorization(&sponsor),
                encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
                    ephemeral_secret: [0xF3; 32],
                    ml_kem_seed: [0xF3; 32],
                },
                note: active_opening(0xD4, 20),
            },
        ],
    };
    manifest.legs[0].asset_binding_commitment = plaintext
        .asset_binding_commitment()
        .expect("fixture asset binding");
    manifest.reimbursement_terms_commitment = plaintext
        .reimbursement_terms_commitment()
        .expect("fixture reimbursement terms");
    manifest.bundle_id = manifest.computed_bundle_id().expect("fixture bundle id");
    plaintext.bundle_id = manifest.bundle_id;
    authorize_payer_inputs(
        &mut plaintext,
        &[
            PrivacyNullifierV1::new([0xA1; 32]),
            PrivacyNullifierV1::new([0xA2; 32]),
        ],
        &payer,
    );
    authorize_output_view_keys(&mut plaintext, [&recipient, &payer, &sponsor]);
    (manifest, plaintext)
}

/// A leg payload around `proof` whose statement, delta, capsule and availability
/// certificate are well-formed records that bind nothing of `manifest(2)`.
fn unbound_leg_payload(proof: Vec<u8>) -> PrivateSettlementLegPayloadV1 {
    let (statement, encrypted_outputs) = fixed_output_statement();
    let delta = PrivateSettlementDeltaV1 {
        account_batch_digest: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        bundle_id: statement.bundle_id,
        leg_ordinal: statement.leg_ordinal,
        route: statement.route,
        pool_id: statement.pool_id,
        asset_binding_commitment: statement.asset_binding_commitment,
        anchor_root: statement.anchor_root,
        anchor_epoch: statement.anchor_epoch,
        nullifiers: statement.nullifiers.clone(),
        output_commitments: statement.output_commitments.clone(),
        encrypted_outputs,
        statement_digest: statement.digest().expect("statement hashes"),
        proof_digest: private_settlement_proof_digest_v1(&proof),
        capsule_digest: statement.audit_capsule_digest,
        audit_policy_digest: statement.audit_policy_digest,
        audit_key_epoch: statement.audit_key_epoch,
    };
    let audit_capsule = PrivateSettlementAuditCapsuleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        aad: PrivateSettlementAuditAadV1 {
            network_id: statement.network_id,
            bundle_id: statement.bundle_id,
            leg_ordinal: statement.leg_ordinal,
            route: statement.route,
            authority_digest: hash(0xD1),
            authority_context_height: statement.authority_context_height,
            audit_policy_digest: statement.audit_policy_digest,
            audit_key_epoch: statement.audit_key_epoch,
            plaintext_commitment: statement.audit_plaintext_commitment,
        },
        padding: PrivateSettlementCapsulePaddingV1::KiB4,
        nonce: [0; PRIVATE_SETTLEMENT_XCHACHA_NONCE_BYTES_V1],
        ciphertext: Vec::new(),
        wrapped_deks: Vec::new(),
    };
    let availability = PrivateSettlementSidecarAvailabilityV1 {
        body: PrivateSettlementSidecarAvailabilityBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: statement.network_id,
            bundle_id: statement.bundle_id,
            leg_ordinal: statement.leg_ordinal,
            route: statement.route,
            authority_digest: hash(0xD1),
            authority_context_height: statement.authority_context_height,
            payload_digest: hash(0xD2),
            payload_bytes: 1,
            retention_until_height: statement.expiry_height,
        },
        signers_bitmap: 0b0111,
        quorum_signature: PrivateSettlementQuorumSignatureV1::BlsNormal(
            [1; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        ),
    };
    PrivateSettlementLegPayloadV1 {
        statement,
        proof,
        delta,
        audit_capsule,
        availability,
    }
}

/// A leg payload around `proof` whose statement names `policy` and whose
/// statement, proof bytes, delta, capsule AAD and availability authority agree
/// with one another, as an approval of this leg under `policy` requires.
fn approval_leg_payload(
    policy: &PrivateSettlementAuditPolicyV1,
    proof: Vec<u8>,
) -> PrivateSettlementLegPayloadV1 {
    approval_leg_payload_naming(policy.policy_digest, policy.body.key_epoch, proof)
}

/// As [`approval_leg_payload`], with the statement, delta and capsule AAD all
/// naming `audit_policy_digest` and `audit_key_epoch`.
fn approval_leg_payload_naming(
    audit_policy_digest: Hash,
    audit_key_epoch: u64,
    proof: Vec<u8>,
) -> PrivateSettlementLegPayloadV1 {
    let mut payload = unbound_leg_payload(proof);
    payload.statement.audit_policy_digest = audit_policy_digest;
    payload.statement.audit_key_epoch = audit_key_epoch;
    payload.audit_capsule.aad.audit_policy_digest = audit_policy_digest;
    payload.audit_capsule.aad.audit_key_epoch = audit_key_epoch;
    payload.statement.audit_capsule_digest =
        payload.audit_capsule.digest().expect("capsule digest");
    payload.delta.capsule_digest = payload.statement.audit_capsule_digest;
    payload.delta.audit_policy_digest = audit_policy_digest;
    payload.delta.audit_key_epoch = audit_key_epoch;
    payload.delta.statement_digest = payload.statement.digest().expect("statement digest");
    payload
        .delta
        .validate_against(&payload.statement)
        .expect("aligned delta binds the statement");
    payload
}

#[test]
fn leg_payload_proof_of_exactly_the_bound_passes_the_size_check_and_one_byte_more_is_refused() {
    let manifest = manifest(2);
    manifest.validate().expect("two legs are admitted");
    let (policy, _) = policy(manifest.legs[0].route.dataspace_id);
    policy.validate().expect("fixture policy is valid");

    // A proof of exactly the bound passes the size check. The fixture binds nothing of
    // the manifest, so validation goes on and refuses it for a binding, not for its size.
    let mut payload = unbound_leg_payload(vec![0x5A; PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1]);
    let at_bound = payload.validate_against(&manifest, &policy);
    assert!(
        at_bound.is_err() && at_bound != Err(PrivateSettlementValidationError::InvalidProofSize),
        "a proof of exactly the bound is not refused for its size: {at_bound:?}"
    );
    // One byte more is refused for its size, before anything else of the payload is read.
    payload.proof.push(0x5A);
    assert_eq!(
        payload.proof.len(),
        PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1 + 1
    );
    assert_eq!(
        payload.validate_against(&manifest, &policy),
        Err(PrivateSettlementValidationError::InvalidProofSize)
    );
    // An empty proof is refused by the same check.
    payload.proof.clear();
    assert_eq!(
        payload.validate_against(&manifest, &policy),
        Err(PrivateSettlementValidationError::InvalidProofSize)
    );
}

#[test]
fn manifest_enforces_two_through_255_canonical_legs() {
    assert_eq!(
        manifest(1).validate(),
        Err(PrivateSettlementValidationError::ParticipantCount { count: 1 })
    );
    manifest(2).validate().expect("two legs are admitted");
    manifest(255).validate().expect("255 legs are admitted");

    let mut reordered = manifest(3);
    reordered.legs.swap(0, 1);
    assert_eq!(
        reordered.validate(),
        Err(PrivateSettlementValidationError::NonCanonicalOrdinal {
            index: 0,
            actual: 1,
        })
    );

    let mut duplicate_dataspace = manifest(2);
    duplicate_dataspace.legs[1].route.dataspace_id = duplicate_dataspace.legs[0].route.dataspace_id;
    duplicate_dataspace.bundle_id = duplicate_dataspace
        .computed_bundle_id()
        .expect("fixture bundle hashes");
    assert_eq!(
        duplicate_dataspace.validate(),
        Err(PrivateSettlementValidationError::DuplicateDataspace)
    );
}

fn assert_audit_plaintext_redaction_and_roundtrip(plaintext: &PrivateSettlementAuditPlaintextV1) {
    assert_eq!(
        format!("{plaintext:?}"),
        "PrivateSettlementAuditPlaintextV1(<redacted>)"
    );
    assert_eq!(
        format!("{:?}", plaintext.outputs[0].view_key_authorization),
        "PrivateSettlementAuditViewKeyAuthorizationV1(<redacted>)"
    );
    assert_eq!(
        format!("{:?}", plaintext.payer_authorization),
        "PrivateSettlementAuditPayerAuthorizationV1(<redacted>)"
    );
    assert_eq!(
        format!("{:?}", plaintext.outputs[0].encryption_opening),
        "PrivateSettlementAuditEncryptionOpeningV1(<redacted>)"
    );
    let encoded = norito::encode_canonical(plaintext).expect("audit plaintext encodes");
    let decoded = norito::decode_canonical::<PrivateSettlementAuditPlaintextV1>(&encoded)
        .expect("audit plaintext decodes canonically");
    assert_eq!(decoded, *plaintext);
}

#[test]
fn auditor_plaintext_is_fixed_balanced_bound_and_redacted() {
    let (manifest, plaintext) = audit_plaintext_fixture();
    plaintext.validate().expect("valid fixed plaintext");
    plaintext
        .validate_against_manifest(&manifest)
        .expect("plaintext binds exact manifest leg");
    let commitment = plaintext.commitment().expect("plaintext commitment");
    let reimbursement = plaintext
        .reimbursement_terms_commitment()
        .expect("reimbursement terms commitment");
    let one_carrier_reimbursement = canonical_hash(
        REIMBURSEMENT_TERMS_COMMITMENT_DOMAIN_V1,
        &reimbursement_terms_material(&plaintext, 1),
    )
    .expect("one-carrier reimbursement terms commitment");
    assert_eq!(PRIVATE_SETTLEMENT_SUCCESS_FEE_BEARING_CARRIERS_V1, 2);
    assert_ne!(
        reimbursement, one_carrier_reimbursement,
        "reimbursement terms must bind both fee-bearing success carriers"
    );
    let mut changed = plaintext.clone();
    changed.memo.push(b'!');
    assert_ne!(
        commitment,
        changed.commitment().expect("changed plaintext commitment")
    );
    let mut changed_output_secret = plaintext.clone();
    changed_output_secret.outputs[0].note.blinding[0] ^= 1;
    assert_ne!(
        commitment,
        changed_output_secret
            .commitment()
            .expect("changed output opening commitment")
    );
    let mut changed_derived_output = plaintext.clone();
    changed_derived_output.outputs[0].note.memo_digest[0] ^= 1;
    changed_derived_output.outputs[0].note.commitment = PrivacyCommitmentV1::new([0xFA; 32]);
    assert_eq!(
        commitment,
        changed_derived_output
            .commitment()
            .expect("derived output fields are excluded from the projection")
    );
    let mut changed_authorization = plaintext.clone();
    changed_authorization.outputs[0]
        .view_key_authorization
        .body
        .expiry_height -= 1;
    assert_ne!(
        commitment,
        changed_authorization
            .commitment()
            .expect("changed authorization material commitment")
    );
    let mut changed_payer_authorization = plaintext.clone();
    changed_payer_authorization.payer_authorization.body.inputs[0].nullifier =
        PrivacyNullifierV1::new([0xFB; 32]);
    assert_ne!(
        commitment,
        changed_payer_authorization
            .commitment()
            .expect("changed payer authorization commitment")
    );
    let mut changed_encryption_opening = plaintext.clone();
    changed_encryption_opening.outputs[0]
        .encryption_opening
        .ephemeral_secret[0] ^= 1;
    assert_ne!(
        commitment,
        changed_encryption_opening
            .commitment()
            .expect("changed encryption opening commitment")
    );
    assert_audit_plaintext_redaction_and_roundtrip(&plaintext);

    let mut unbalanced = plaintext.clone();
    unbalanced.outputs[0].note.value += 1;
    assert_eq!(
        unbalanced.validate(),
        Err(PrivateSettlementValidationError::InvalidAuditPlaintext)
    );
    let mut literal_asset_substitution = plaintext;
    literal_asset_substitution.asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
        "other".parse().expect("fixture asset name"),
    );
    assert_eq!(
        literal_asset_substitution.validate_against_manifest(&manifest),
        Err(PrivateSettlementValidationError::AuditPlaintextBindingMismatch)
    );
}

#[test]
fn confidential_canonical_staging_preserves_audit_commitment_bytes() {
    let (_, plaintext) = audit_plaintext_fixture();
    let material = plaintext.commitment_material();
    let mut previous_encoding =
        norito::encode_canonical(&material).expect("legacy canonical encoding succeeds");
    let guarded_encoding =
        encode_confidential_canonical(&material).expect("guarded canonical encoding succeeds");

    assert_eq!(guarded_encoding.as_slice(), previous_encoding.as_slice());

    let encoded_len =
        u64::try_from(previous_encoding.len()).expect("fixture encoding length fits u64");
    let mut hasher = Sha256::new();
    hasher.update(AUDIT_PLAINTEXT_COMMITMENT_DOMAIN_V1);
    hasher.update(encoded_len.to_le_bytes());
    hasher.update(&previous_encoding);
    assert_eq!(
        plaintext.commitment().expect("guarded commitment succeeds"),
        Hash::prehashed(hasher.finalize().into())
    );

    zeroize_value_for_confidential_discard(&mut previous_encoding);
}

#[test]
fn audit_commitment_material_confidential_discard_scrubs_secret_projection() {
    fn account_is_scrubbed(account: &AccountId) -> bool {
        account.id_bytes().as_bytes().iter().all(|byte| *byte == 0)
    }

    let (_, plaintext) = audit_plaintext_fixture();
    let mut material = plaintext.commitment_material();
    let mut reimbursement = reimbursement_terms_material(
        &plaintext,
        PRIVATE_SETTLEMENT_SUCCESS_FEE_BEARING_CARRIERS_V1,
    );
    let mut asset_binding = PrivateSettlementAssetBindingMaterialV1 {
        route: plaintext.route,
        pool_id: plaintext.pool_id,
        asset_definition_id: plaintext.asset_definition_id.clone(),
        asset_binding_salt: plaintext.asset_binding_salt,
    };

    material.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(&material.payer));
    assert!(account_is_scrubbed(&material.recipient));
    assert!(account_is_scrubbed(&material.sponsor));
    assert!(account_is_scrubbed(
        &material.payer_authorization.body.payer
    ));
    assert_eq!(material.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(material.asset_binding_salt, [0; 32]);
    assert_eq!(material.amount, 0);
    assert_eq!(material.sponsor_reimbursement_amount, 0);
    assert_eq!(material.reimbursement_terms_salt, [0; 32]);
    assert!(material.memo.is_empty());
    assert!(material.policy_references.is_empty());
    assert!(material.inputs.iter().all(|opening| {
        !opening.active
            && opening.value == 0
            && opening.spending_authority == [0; 32]
            && opening.rho == [0; 32]
            && opening.blinding == [0; 32]
            && opening.memo_digest == [0; 32]
            && opening.dummy_domain.is_none()
    }));
    assert!(material.outputs.iter().all(|output| {
        view_key_is_scrubbed(&output.recipient_view_key)
            && view_key_is_scrubbed(&output.view_key_authorization.body.recipient_view_key)
            && output.view_key_authorization.body.note_spending_authority == [0; 32]
            && !output.view_key_authorization.body.output_active
            && account_is_scrubbed(&output.view_key_authorization.body.authorized_account)
            && output
                .view_key_authorization
                .signatures
                .iter()
                .all(|signature| signature.signature.payload().is_empty())
            && output.encryption_opening.ephemeral_secret == [0; 32]
            && !output.active
            && output.value == 0
            && output.spending_authority == [0; 32]
            && output.rho == [0; 32]
            && output.blinding == [0; 32]
            && output.dummy_domain.is_none()
    }));

    reimbursement.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(&reimbursement.sponsor));
    assert_eq!(reimbursement.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(reimbursement.sponsor_reimbursement_amount, 0);
    assert_eq!(reimbursement.reimbursement_terms_salt, [0; 32]);

    asset_binding.zeroize_for_confidential_discard();
    assert_eq!(asset_binding.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(asset_binding.asset_binding_salt, [0; 32]);
}

#[test]
fn confidential_canonical_error_path_scrubs_staged_bytes() {
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "test::iroha_data_model::FailAfterLengthPass")]
    struct FailAfterLengthPass {
        calls: std::cell::Cell<usize>,
    }

    impl norito::core::SerializePayload for FailAfterLengthPass {
        fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
            let call = self.calls.get();
            self.calls.set(call.saturating_add(1));
            encoder.write_all(&[0xA5; 32])?;
            if call == 2 {
                return Err(norito::Error::Message(
                    "intentional confidential encoding failure".into(),
                ));
            }
            Ok(())
        }
    }

    let material = FailAfterLengthPass {
        calls: std::cell::Cell::new(0),
    };
    let drops_before = CONFIDENTIAL_NONZERO_BUFFER_ZEROIZED_DROPS.with(std::cell::Cell::get);
    let error = match encode_confidential_canonical(&material) {
        Ok(_) => panic!("the output pass must fail after staging confidential bytes"),
        Err(error) => error,
    };
    assert!(matches!(error, norito::Error::Message(_)));
    assert_eq!(material.calls.get(), 3);
    let drops_after = CONFIDENTIAL_NONZERO_BUFFER_ZEROIZED_DROPS.with(std::cell::Cell::get);
    assert_eq!(drops_after, drops_before + 1);
}

/// Validators drop an encoder's cause, so a digest must not depend on a frame buffer that this
/// node may be unable to allocate.
#[test]
fn settlement_digests_stream_the_exact_frame_without_a_buffer() {
    use crate::amx_prepare_streaming_allocations::with_nth_exact_allocation_denial;

    let manifest = manifest(2);
    let frame = norito::encode_canonical(&manifest).unwrap();
    let expected = Hash::new_from_chunks(&[
        MANIFEST_DIGEST_DOMAIN_V1,
        &u64::try_from(frame.len()).unwrap().to_le_bytes(),
        &frame,
    ]);
    let layout = std::alloc::Layout::array::<u8>(frame.len()).unwrap();
    let (digest, denied) =
        with_nth_exact_allocation_denial(layout, 0, || manifest.manifest_digest());
    assert_eq!(digest.unwrap(), expected);
    assert!(!denied, "the digest requested a frame buffer");
}

#[test]
fn settlement_digests_refuse_a_frame_that_changes_after_its_length_is_committed() {
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "test::iroha_data_model::DriftingFrame")]
    struct DriftingFrame {
        calls: std::cell::Cell<usize>,
        measured: usize,
        written: usize,
    }

    impl norito::core::SerializePayload for DriftingFrame {
        fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
            let call = self.calls.replace(self.calls.get() + 1);
            let len = if call == 0 {
                self.measured
            } else {
                self.written
            };
            encoder.write_all(&[0xA5; 48][..len])?;
            Ok(())
        }
    }

    let digest = |measured, written| {
        canonical_hash(
            MANIFEST_DIGEST_DOMAIN_V1,
            &DriftingFrame {
                calls: std::cell::Cell::new(0),
                measured,
                written,
            },
        )
    };
    digest(32, 32).expect("a stable frame has a digest");
    digest(32, 31).expect_err("a shorter frame contradicts its length prefix");
    digest(32, 33).expect_err("a longer frame contradicts its length prefix");
}

fn public_key_is_scrubbed(key: &PublicKey) -> bool {
    key.try_to_bytes()
        .map_or(true, |(_, payload)| payload.iter().all(|byte| *byte == 0))
}

/// A discarded account is its 50 ID bytes, all zero.
fn account_is_scrubbed(account: &AccountId) -> bool {
    account.id_bytes().as_bytes().iter().all(|byte| *byte == 0)
}

fn note_opening_is_scrubbed(opening: &PrivateSettlementAuditNoteOpeningV1) -> bool {
    !opening.active
        && opening.value == 0
        && opening.spending_authority == [0; 32]
        && opening.rho == [0; 32]
        && opening.blinding == [0; 32]
        && opening.memo_digest == [0; 32]
        && opening.dummy_domain.is_none()
}

fn assert_secret_fields_are_scrubbed(plaintext: &PrivateSettlementAuditPlaintextV1) {
    assert!(account_is_scrubbed(&plaintext.payer));
    assert!(account_is_scrubbed(&plaintext.recipient));
    assert!(account_is_scrubbed(&plaintext.sponsor));
    assert_eq!(plaintext.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(plaintext.asset_binding_salt, [0; 32]);
    assert_eq!(plaintext.amount, 0);
    assert_eq!(plaintext.sponsor_reimbursement_amount, 0);
    assert_eq!(plaintext.reimbursement_terms_salt, [0; 32]);
    assert!(plaintext.memo.is_empty());
    assert!(plaintext.policy_references.is_empty());
    assert!(account_is_scrubbed(
        &plaintext.payer_authorization.body.payer
    ));
    assert!(
        plaintext
            .payer_authorization
            .body
            .inputs
            .iter()
            .all(|input| {
                !input.active
                    && input.note_spending_authority == [0; 32]
                    && input.dummy_domain.is_none()
            })
    );
    assert!(
        plaintext
            .payer_authorization
            .signatures
            .iter()
            .all(|entry| public_key_is_scrubbed(&entry.signer)
                && entry.signature.payload().is_empty())
    );
    assert!(plaintext.inputs.iter().all(note_opening_is_scrubbed));
    assert!(plaintext.outputs.iter().all(|output| {
        view_key_is_scrubbed(&output.recipient_view_key)
            && view_key_is_scrubbed(&output.view_key_authorization.body.recipient_view_key)
            && !output.view_key_authorization.body.output_active
            && output.view_key_authorization.body.note_spending_authority == [0; 32]
            && account_is_scrubbed(&output.view_key_authorization.body.authorized_account)
            && output
                .view_key_authorization
                .signatures
                .iter()
                .all(|entry| {
                    public_key_is_scrubbed(&entry.signer) && entry.signature.payload().is_empty()
                })
            && output.encryption_opening.ephemeral_secret == [0; 32]
            && note_opening_is_scrubbed(&output.note)
    }));
}

fn payer_input_is_scrubbed(input: &PrivateSettlementAuditPayerInputV1) -> bool {
    !input.active && input.note_spending_authority == [0; 32] && input.dummy_domain.is_none()
}

#[test]
fn auditor_plaintext_confidential_discard_scrubs_every_secret_field_idempotently() {
    let (_, mut plaintext) = audit_plaintext_fixture();
    let multisig_members = [0xB3, 0xB4]
        .map(|seed| {
            let keypair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            MultisigMember::new(keypair.public_key().clone(), 1).expect("multisig member")
        })
        .to_vec();
    plaintext.recipient = AccountId::new_multisig(
        MultisigPolicy::new(2, multisig_members).expect("multisig recipient"),
    );

    assert!(!plaintext.memo.is_empty());
    assert!(!plaintext.policy_references.is_empty());
    assert!(
        plaintext
            .payer_authorization
            .body
            .inputs
            .iter()
            .any(|input| input.active && input.dummy_domain.is_none())
    );
    assert!(
        plaintext
            .payer_authorization
            .body
            .inputs
            .iter()
            .any(|input| !input.active && input.dummy_domain.is_some())
    );
    assert!(
        plaintext
            .inputs
            .iter()
            .any(|input| input.active && input.dummy_domain.is_none())
    );
    assert!(
        plaintext
            .inputs
            .iter()
            .any(|input| !input.active && input.dummy_domain.is_some())
    );
    assert!(plaintext.outputs.iter().any(|output| {
        output.view_key_authorization.body.output_active
            && output.note.active
            && output.note.dummy_domain.is_none()
    }));
    assert!(plaintext.outputs.iter().any(|output| {
        !output.view_key_authorization.body.output_active
            && !output.note.active
            && output.note.dummy_domain.is_some()
    }));
    assert_eq!(
        plaintext.recipient.class(),
        crate::account::AccountClass::Multisig
    );

    plaintext.zeroize_for_confidential_discard();
    assert_secret_fields_are_scrubbed(&plaintext);

    plaintext.zeroize_for_confidential_discard();
    assert_secret_fields_are_scrubbed(&plaintext);
}

fn assert_confidential_child_drop_owners() {
    assert!(core::mem::needs_drop::<PrivateSettlementAuditPayerInputV1>());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditPayerAuthorizationBodyV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditPayerSignatureV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditPayerAuthorizationV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditViewKeyAuthorizationBodyV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditViewKeySignatureV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditViewKeyAuthorizationV1,
    >());
    assert!(core::mem::needs_drop::<
        PrivateSettlementAuditEncryptionOpeningV1,
    >());
    assert!(core::mem::needs_drop::<PrivateSettlementAuditNoteOpeningV1>());
    assert!(core::mem::needs_drop::<PrivateSettlementAuditOutputV1>());
}

#[test]
fn restricted_child_owners_scrub_standalone_copies_idempotently() {
    assert_confidential_child_drop_owners();

    let (_, plaintext) = audit_plaintext_fixture();

    let mut payer_input = plaintext.payer_authorization.body.inputs[0].clone();
    payer_input.zeroize_for_confidential_discard();
    payer_input.zeroize_for_confidential_discard();
    assert!(payer_input_is_scrubbed(&payer_input));

    let mut payer_body = plaintext.payer_authorization.body.clone();
    payer_body.zeroize_for_confidential_discard();
    payer_body.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(&payer_body.payer));
    assert!(payer_body.inputs.iter().all(payer_input_is_scrubbed));

    let mut payer_signature = plaintext.payer_authorization.signatures[0].clone();
    payer_signature.zeroize_for_confidential_discard();
    payer_signature.zeroize_for_confidential_discard();
    assert!(public_key_is_scrubbed(&payer_signature.signer));
    assert!(payer_signature.signature.payload().is_empty());

    let mut payer_authorization = plaintext.payer_authorization.clone();
    payer_authorization.zeroize_for_confidential_discard();
    payer_authorization.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(&payer_authorization.body.payer));
    assert!(
        payer_authorization
            .body
            .inputs
            .iter()
            .all(payer_input_is_scrubbed)
    );
    assert!(payer_authorization.signatures.iter().all(|entry| {
        public_key_is_scrubbed(&entry.signer) && entry.signature.payload().is_empty()
    }));

    let output = &plaintext.outputs[0];
    let mut view_body = output.view_key_authorization.body.clone();
    view_body.zeroize_for_confidential_discard();
    view_body.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(&view_body.authorized_account));
    assert!(view_key_is_scrubbed(&view_body.recipient_view_key));
    assert!(!view_body.output_active);
    assert_eq!(view_body.note_spending_authority, [0; 32]);

    let mut view_signature = output.view_key_authorization.signatures[0].clone();
    view_signature.zeroize_for_confidential_discard();
    view_signature.zeroize_for_confidential_discard();
    assert!(public_key_is_scrubbed(&view_signature.signer));
    assert!(view_signature.signature.payload().is_empty());

    let mut view_authorization = output.view_key_authorization.clone();
    view_authorization.zeroize_for_confidential_discard();
    view_authorization.zeroize_for_confidential_discard();
    assert!(account_is_scrubbed(
        &view_authorization.body.authorized_account
    ));
    assert!(view_key_is_scrubbed(
        &view_authorization.body.recipient_view_key
    ));
    assert_eq!(view_authorization.body.note_spending_authority, [0; 32]);
    assert!(view_authorization.signatures.iter().all(|entry| {
        public_key_is_scrubbed(&entry.signer) && entry.signature.payload().is_empty()
    }));

    let mut encryption_opening = output.encryption_opening.clone();
    encryption_opening.zeroize_for_confidential_discard();
    encryption_opening.zeroize_for_confidential_discard();
    assert_eq!(encryption_opening.ephemeral_secret, [0; 32]);
    assert_eq!(encryption_opening.ml_kem_seed, [0; 32]);

    let mut note_opening = output.note.clone();
    note_opening.zeroize_for_confidential_discard();
    note_opening.zeroize_for_confidential_discard();
    assert!(note_opening_is_scrubbed(&note_opening));

    let mut output = output.clone();
    output.zeroize_for_confidential_discard();
    output.zeroize_for_confidential_discard();
    assert!(view_key_is_scrubbed(&output.recipient_view_key));
    assert!(account_is_scrubbed(
        &output.view_key_authorization.body.authorized_account
    ));
    assert_eq!(output.encryption_opening.ephemeral_secret, [0; 32]);
    assert!(note_opening_is_scrubbed(&output.note));
}

#[test]
fn restricted_pool_governance_owner_scrubs_opening_idempotently() {
    assert!(core::mem::needs_drop::<PrivateSettlementPoolGovernanceBodyV1>());
    assert!(core::mem::needs_drop::<PrivateSettlementPoolGovernanceV1>());

    let (_, governance, _) = pool_governance_fixture();
    let mut body = governance.body.clone();
    body.zeroize_for_confidential_discard();
    body.zeroize_for_confidential_discard();
    assert_eq!(body.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(body.asset_binding_salt, [0; 32]);

    let mut record = governance.clone();
    record.zeroize_for_confidential_discard();
    record.zeroize_for_confidential_discard();
    assert_eq!(record.body.asset_definition_id.aid_bytes, [0; 16]);
    assert_eq!(record.body.asset_binding_salt, [0; 32]);
}

#[test]
fn proof_binding_excludes_post_proof_artifacts_but_manifest_digest_binds_them() {
    let original = manifest(2);
    let mut changed = original.clone();
    changed.legs[0].payload_digest = hash(250);
    changed.legs[0].availability_certificate_digest = hash(251);
    changed.legs[0].delta_digest = hash(252);
    changed
        .validate()
        .expect("post-proof manifest remains valid");
    assert_eq!(
        original.computed_bundle_id().expect("bundle hashes"),
        changed.computed_bundle_id().expect("bundle hashes")
    );
    assert_eq!(
        original
            .proof_binding_digest()
            .expect("proof binding hashes"),
        changed
            .proof_binding_digest()
            .expect("proof binding hashes")
    );
    assert_ne!(
        original.manifest_digest().expect("manifest hashes"),
        changed.manifest_digest().expect("manifest hashes")
    );
}

#[test]
fn proof_binding_commits_every_ordered_settlement_intent_field() {
    let original = manifest(2);
    let original_digest = original
        .proof_binding_digest()
        .expect("proof binding hashes");
    let assert_changed = |mut changed: AtomicPrivateSettlementV1| {
        changed.bundle_id = changed.computed_bundle_id().expect("bundle hashes");
        changed.validate().expect("changed manifest remains valid");
        assert_ne!(
            original_digest,
            changed
                .proof_binding_digest()
                .expect("proof binding hashes")
        );
    };

    let mut changed = original.clone();
    changed.network_id = network(2);
    assert_changed(changed);

    let mut changed = original.clone();
    changed.authority_context_height += 1;
    assert_changed(changed);

    let mut changed = original.clone();
    changed.expiry_height += 1;
    assert_changed(changed);

    let mut changed = original.clone();
    let sponsor_key = KeyPair::from_seed(vec![0x52; 32], Algorithm::Ed25519);
    changed.sponsor = AccountId::new(sponsor_key.public_key().clone());
    assert_changed(changed);

    let mut changed = original.clone();
    changed.public_fee_intent =
        FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(1));
    changed.fee_intent_digest = changed
        .computed_fee_intent_digest()
        .expect("fee intent hashes");
    assert_changed(changed);

    let mut changed = original.clone();
    changed.reimbursement_terms_commitment = hash(253);
    assert_changed(changed);

    let mut changed = original.clone();
    changed.reimbursement_leg_ordinal = 1;
    assert_changed(changed);

    let mut changed = original.clone();
    changed.legs[0].route.lane_id = LaneId::new(99);
    assert_changed(changed);

    let mut changed = original.clone();
    changed.legs[0].pool_id = PrivacyPoolIdV1::new([0xF1; 32]);
    assert_changed(changed);

    let mut changed = original.clone();
    changed.legs[0].asset_binding_commitment = hash(254);
    assert_changed(changed);

    let mut changed = original;
    changed.legs[0].audit_policy_digest = hash(255);
    assert_changed(changed);
}

#[test]
fn carrier_and_receipt_wire_sizes_fit_protocol_limit_through_255_legs() {
    let mut previous_receipt_bytes = 0;
    for count in [2, 3, 4, 8, 16, 17, 255] {
        let receipt = measured_receipt(count);
        receipt
            .validate_shape()
            .expect("measured receipt validates");
        let receipt_bytes = norito::encode_canonical(&receipt)
            .expect("measured receipt encodes")
            .len();
        let carrier = PrivateSettlementCommitBundleV1 {
            version: receipt.version,
            manifest: receipt.manifest.clone(),
            authority_catalog: receipt.authority_catalog.clone(),
            legs: receipt.legs.clone(),
        };
        let carrier_bytes = carrier
            .canonical_carrier_bytes_len()
            .expect("measured carrier encodes");
        assert_eq!(
            receipt
                .canonical_carrier_bytes_len()
                .expect("receipt projects the measured carrier"),
            carrier_bytes
        );
        let instruction =
            crate::isi::private_settlement::FinalizeAtomicPrivateSettlementV1::new(carrier.clone());
        let boxed = crate::isi::InstructionBox::from(instruction);
        assert_eq!(
            norito::encode_canonical(&boxed)
                .expect("boxed carrier instruction encodes")
                .len(),
            carrier_bytes
        );
        eprintln!(
            "atomic-private-settlement wire size: legs={count} receipt_bytes={receipt_bytes} carrier_bytes={carrier_bytes}"
        );
        assert!(
            receipt_bytes <= PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1,
            "{count}-leg receipt is {receipt_bytes} bytes"
        );
        assert!(
            carrier_bytes <= PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1,
            "{count}-leg carrier is {carrier_bytes} bytes"
        );
        assert!(receipt_bytes > previous_receipt_bytes);
        previous_receipt_bytes = receipt_bytes;
    }
}

/// Every BLS receipt fits the receipt ceiling. An ML-DSA-65 receipt does not beyond 101 legs
/// when each data space has its own committee, or 163 when all of them share one; at 255 legs
/// with distinct committees it exceeds even the default transaction limit.
#[test]
fn ml_dsa_receipts_reach_the_receipt_ceiling_before_255_legs() {
    const DEFAULT_MAX_TRANSACTION_BYTES: usize = 10 * 1024 * 1024;
    for (algorithm, rosters, largest, bytes_at_255) in [
        (Algorithm::BlsNormal, 1_usize, 255_usize, 1_495_027_usize),
        (Algorithm::BlsNormal, 255, 255, 1_725_407),
        (Algorithm::MlDsa, 1, 163, 6_539_722),
        (Algorithm::MlDsa, 255, 101, 10_534_130),
    ] {
        let committees = (0..u8::try_from(rosters).expect("at most 255 rosters"))
            .map(|committee| measured_committee(algorithm, committee))
            .collect::<Vec<_>>();
        let bytes = |count| {
            norito::encode_canonical(&measured_receipt_over(
                &committees,
                count,
                network(1),
                10,
                50,
            ))
            .expect("measured receipt encodes")
            .len()
        };
        assert!(bytes(largest) <= PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1);
        if largest < 255 {
            assert!(bytes(largest + 1) > PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1);
        }
        assert_eq!(
            bytes(255),
            bytes_at_255,
            "{algorithm:?} over {rosters} rosters"
        );
        assert_eq!(
            bytes_at_255 > DEFAULT_MAX_TRANSACTION_BYTES,
            algorithm == Algorithm::MlDsa && rosters == 255
        );
    }
}

/// Complete receipt and carrier sizes around every leg count that a limit turns on.
///
/// The proposed 64-leg cap is not a protocol limit: this test only shows that every committee
/// layout leaves more than a third of the receipt ceiling free there, that validation refuses
/// a receipt exactly when it exceeds the ceiling, and prints the sizes.
#[test]
fn receipt_sizes_at_the_leg_boundaries() {
    const PROPOSED_LEG_CAP: usize = 64;
    let bls = |committee| measured_committee(Algorithm::BlsNormal, committee);
    let ml_dsa = |committee| measured_committee(Algorithm::MlDsa, committee);
    let layouts = [
        ("bls-shared", vec![bls(0)]),
        ("bls-distinct", (0..=254).map(bls).collect::<Vec<_>>()),
        (
            "alternating-distinct",
            (0..=254)
                .map(|index| {
                    if index % 2 == 0 {
                        bls(index)
                    } else {
                        ml_dsa(index)
                    }
                })
                .collect(),
        ),
        ("ml-dsa-shared", vec![ml_dsa(0)]),
        ("ml-dsa-distinct", (0..=254).map(ml_dsa).collect()),
    ];
    for (layout, committees) in &layouts {
        let mut previous = 0;
        for count in [
            2, 3, 32, 63, 64, 65, 96, 101, 102, 128, 163, 164, 191, 192, 254, 255,
        ] {
            let receipt = measured_receipt_over(committees, count, network(1), 10, 50);
            let bytes = norito::encode_canonical(&receipt)
                .expect("measured receipt encodes")
                .len();
            let carrier = receipt
                .canonical_carrier_bytes_len()
                .expect("receipt projects the measured carrier");
            let fits = bytes <= PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1;
            assert_eq!(
                receipt.validate_shape(),
                if fits {
                    Ok(())
                } else {
                    Err(PrivateSettlementValidationError::ReceiptTooLarge { bytes })
                },
                "{layout}: {count} legs"
            );
            eprintln!(
                "receipt-size layout={layout} legs={count} receipt_bytes={bytes} carrier_bytes={carrier} fits_4mib={fits}"
            );
            assert!(bytes > previous, "{layout}: {count} legs");
            previous = bytes;
            if count <= PROPOSED_LEG_CAP {
                assert!(
                    3 * bytes < 2 * PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1,
                    "{layout}: {count} legs take {bytes} bytes"
                );
            }
        }
    }
}

#[test]
fn audit_policy_requires_canonical_distinct_purpose_keys() {
    let (policy, _) = policy(DataSpaceId::new(1));
    policy.validate().expect("fixture policy is valid");

    let mut duplicate = policy.clone();
    duplicate.body.auditors[1].signing_key = duplicate.body.auditors[0].signing_key.clone();
    duplicate.policy_digest =
        canonical_hash(AUDIT_POLICY_DIGEST_DOMAIN_V1, &duplicate.body).expect("policy hashes");
    assert_eq!(
        duplicate.validate(),
        Err(PrivateSettlementValidationError::DuplicateAuditorKey)
    );
}

const ALL_CAPSULE_PADDINGS: [PrivateSettlementCapsulePaddingV1; 4] = [
    PrivateSettlementCapsulePaddingV1::KiB4,
    PrivateSettlementCapsulePaddingV1::KiB16,
    PrivateSettlementCapsulePaddingV1::KiB64,
    PrivateSettlementCapsulePaddingV1::KiB256,
];

/// A capsule of class `padding` that passes every check of
/// `PrivateSettlementAuditCapsuleV1::validate_against(policy)` other than the
/// class check: its AAD names `policy`, its nonce and ciphertext are nonzero,
/// its ciphertext is sized for `padding`, and it wraps for the whole roster.
fn well_formed_capsule(
    policy: &PrivateSettlementAuditPolicyV1,
    padding: PrivateSettlementCapsulePaddingV1,
) -> PrivateSettlementAuditCapsuleV1 {
    PrivateSettlementAuditCapsuleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        aad: PrivateSettlementAuditAadV1 {
            network_id: network(1),
            bundle_id: hash(0xB1),
            leg_ordinal: 0,
            route: route(policy.body.dataspace_id.as_u64()),
            authority_digest: hash(0xD1),
            authority_context_height: 10,
            audit_policy_digest: policy.policy_digest,
            audit_key_epoch: policy.body.key_epoch,
            plaintext_commitment: hash(0xC1),
        },
        padding,
        nonce: [0x5C; PRIVATE_SETTLEMENT_XCHACHA_NONCE_BYTES_V1],
        ciphertext: vec![0xA5; padding.ciphertext_bytes()],
        wrapped_deks: policy
            .body
            .auditors
            .iter()
            .map(|auditor| PrivateSettlementWrappedDekV1 {
                auditor_id: auditor.auditor_id.clone(),
                ephemeral_x25519: [0x11; 32],
                ml_kem_ciphertext: vec![0x22; PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1],
                nonce: [0x33; PRIVATE_SETTLEMENT_XCHACHA_NONCE_BYTES_V1],
                wrapped_dek: vec![0x44; PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1],
            })
            .collect(),
    }
}

#[test]
fn audit_policy_class_is_a_mandatory_field_of_the_digested_body() {
    use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16};

    let (kib16, _) = policy_with_padding(DataSpaceId::new(1), KiB16);
    assert_eq!(kib16.body.capsule_padding, KiB16);

    // Two revisions equal in every field but the class have different digests,
    // each recomputed from its own body. The fixture's auditor encryption keys
    // are freshly generated, so the second revision is derived from the first.
    let mut only_class_differs = kib16.body.clone();
    only_class_differs.capsule_padding = KiB4;
    let kib4 = PrivateSettlementAuditPolicyV1::new(only_class_differs)
        .expect("a revision differing only in its class is valid");
    assert_eq!(kib4.body.capsule_padding, KiB4);
    assert_ne!(kib4.policy_digest, kib16.policy_digest);
    assert_eq!(
        kib4.policy_digest,
        kib4.body
            .computed_policy_digest()
            .expect("policy digest recomputes")
    );
    assert_eq!(
        kib16.policy_digest,
        kib16
            .body
            .computed_policy_digest()
            .expect("policy digest recomputes")
    );

    // Changing the class without re-deriving the digest is refused.
    let mut relabelled = kib4.clone();
    relabelled.body.capsule_padding = KiB16;
    assert_eq!(
        relabelled.validate(),
        Err(PrivateSettlementValidationError::AuditPolicyDigestMismatch)
    );

    // Every class round-trips through canonical Norito and JSON.
    for padding in ALL_CAPSULE_PADDINGS {
        let (policy, _) = policy_with_padding(DataSpaceId::new(1), padding);
        policy.validate().expect("policy of every class is valid");
        let encoded = norito::encode_canonical(&policy).expect("policy encodes");
        let decoded = norito::decode_canonical::<PrivateSettlementAuditPolicyV1>(&encoded)
            .expect("policy decodes canonically");
        assert_eq!(decoded, policy);
        assert_eq!(decoded.body.capsule_padding, padding);
        let json = norito::json::to_json(&policy).expect("policy JSON encodes");
        let decoded_json: PrivateSettlementAuditPolicyV1 =
            norito::json::from_json(&json).expect("policy JSON decodes");
        assert_eq!(decoded_json, policy);
    }

    // There is no default class: a body without one does not decode.
    let value = norito::json::to_value(&kib16.body).expect("policy body JSON value");
    let mut omitted = value.clone();
    assert!(
        omitted
            .as_object_mut()
            .expect("policy body is a JSON object")
            .remove("capsule_padding")
            .is_some()
    );
    assert!(norito::json::from_value::<PrivateSettlementAuditPolicyBodyV1>(omitted).is_err());
    assert_eq!(
        norito::json::from_value::<PrivateSettlementAuditPolicyBodyV1>(value)
            .expect("complete policy body decodes"),
        kib16.body
    );
}

#[test]
fn audit_capsule_class_must_equal_the_class_of_its_policy_revision() {
    use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16};

    let class_mismatch = Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch);
    for policy_class in ALL_CAPSULE_PADDINGS {
        let (policy, _) = policy_with_padding(DataSpaceId::new(1), policy_class);
        // Accepted edge: the policy's class, sized for it.
        well_formed_capsule(&policy, policy_class)
            .validate_against(&policy)
            .expect("a capsule of the policy's class is accepted");
        for other in ALL_CAPSULE_PADDINGS
            .into_iter()
            .filter(|class| *class != policy_class)
        {
            // Correctly sized for another class.
            assert_eq!(
                well_formed_capsule(&policy, other).validate_against(&policy),
                class_mismatch
            );
            // Sized for the policy's class, but labelled with another.
            let mut relabelled = well_formed_capsule(&policy, policy_class);
            relabelled.padding = other;
            assert_eq!(relabelled.validate_against(&policy), class_mismatch);
            // Labelled with the policy's class, but sized for another: the
            // ciphertext-length refusal, not the class refusal.
            let mut missized = well_formed_capsule(&policy, policy_class);
            missized.ciphertext = vec![0xA5; other.ciphertext_bytes()];
            assert_eq!(
                missized.validate_against(&policy),
                Err(PrivateSettlementValidationError::InvalidAuditCapsuleCiphertext)
            );
        }
    }

    // A capsule naming another revision's digest is a binding refusal even
    // when its class is the one the validating policy fixes.
    let (kib4, _) = policy_with_padding(DataSpaceId::new(1), KiB4);
    let (kib16, _) = policy_with_padding(DataSpaceId::new(1), KiB16);
    assert_eq!(
        well_formed_capsule(&kib4, KiB16).validate_against(&kib16),
        Err(PrivateSettlementValidationError::AuditCapsuleBindingMismatch)
    );
    // The recipient-roster check still applies to a capsule of the right class.
    let mut missing_recipient = well_formed_capsule(&kib16, KiB16);
    missing_recipient.wrapped_deks.pop();
    assert_eq!(
        missing_recipient.validate_against(&kib16),
        Err(PrivateSettlementValidationError::AuditCapsuleRecipientMismatch)
    );
}

#[test]
fn pool_governance_roundtrips_and_opens_exact_restricted_mapping() {
    let (policy, governance, asset_definition_id) = pool_governance_fixture();
    governance.validate().expect("governance validates");
    governance
        .validate_against_policy_at(&policy, 10)
        .expect("policy is exact and active");
    assert!(governance.is_active_at(10));
    assert!(!governance.is_active_at(400));
    governance
        .validate_asset_opening(
            route(1),
            PrivacyPoolIdV1::new([0x91; 32]),
            &asset_definition_id,
            [0xA1; 32],
        )
        .expect("restricted opening matches");
    assert_eq!(
        governance.body.audit_policy_digest,
        policy
            .computed_policy_digest()
            .expect("policy digest recomputes")
    );
    assert_eq!(
        governance.body.asset_binding_commitment,
        governance
            .body
            .computed_asset_binding_commitment()
            .expect("asset binding recomputes")
    );
    assert_eq!(
        governance.governance_digest,
        governance
            .computed_governance_digest()
            .expect("governance digest recomputes")
    );

    let encoded = norito::encode_canonical(&governance).expect("governance encodes");
    let decoded = norito::decode_canonical::<PrivateSettlementPoolGovernanceV1>(&encoded)
        .expect("governance decodes canonically");
    assert_eq!(decoded, governance);

    {
        let json = norito::json::to_json(&governance).expect("governance JSON encodes");
        let decoded_json: PrivateSettlementPoolGovernanceV1 =
            norito::json::from_json(&json).expect("governance JSON decodes");
        assert_eq!(decoded_json, governance);
    }
    assert_eq!(
        format!("{governance:?}"),
        "PrivateSettlementPoolGovernanceV1(<restricted>)"
    );
    assert_eq!(
        format!("{:?}", governance.body),
        "PrivateSettlementPoolGovernanceBodyV1(<restricted>)"
    );
}

#[test]
fn pool_governance_rejects_asset_salt_route_and_pool_substitution() {
    let (_, governance, asset_definition_id) = pool_governance_fixture();
    let expected_error = Err(PrivateSettlementValidationError::PoolGovernanceAssetBindingMismatch);

    let wrong_asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
        "other".parse().expect("fixture asset name"),
    );
    assert_eq!(
        governance.validate_asset_opening(
            route(1),
            governance.body.pool_id,
            &wrong_asset,
            governance.body.asset_binding_salt,
        ),
        expected_error
    );

    let mut wrong_salt = governance.body.asset_binding_salt;
    wrong_salt[0] ^= 1;
    assert_eq!(
        governance.validate_asset_opening(
            route(1),
            governance.body.pool_id,
            &asset_definition_id,
            wrong_salt,
        ),
        expected_error
    );

    let mut wrong_route = route(1);
    wrong_route.lane_incarnation = hash(0xE1);
    assert_eq!(
        governance.validate_asset_opening(
            wrong_route,
            governance.body.pool_id,
            &asset_definition_id,
            governance.body.asset_binding_salt,
        ),
        expected_error
    );
    assert_ne!(
        governance.body.asset_binding_commitment,
        private_settlement_asset_binding_commitment_v1(
            wrong_route,
            governance.body.pool_id,
            &asset_definition_id,
            governance.body.asset_binding_salt,
        )
        .expect("substituted route hashes")
    );

    assert_eq!(
        governance.validate_asset_opening(
            route(1),
            PrivacyPoolIdV1::new([0x92; 32]),
            &asset_definition_id,
            governance.body.asset_binding_salt,
        ),
        expected_error
    );
}

#[test]
fn pool_governance_rejects_wrong_policy_epoch_and_stale_lifecycle() {
    let (policy, governance, _) = pool_governance_fixture();

    let mut wrong_policy_body = policy.body.clone();
    wrong_policy_body.policy_id = hash(0xE2);
    let wrong_policy = PrivateSettlementAuditPolicyV1::new(wrong_policy_body)
        .expect("substituted policy remains structural");
    assert_eq!(
        governance.validate_against_policy_at(&wrong_policy, 10),
        Err(PrivateSettlementValidationError::PoolGovernancePolicyMismatch)
    );

    let mut wrong_epoch_body = governance.body.clone();
    wrong_epoch_body.audit_key_epoch += 1;
    let wrong_epoch = PrivateSettlementPoolGovernanceV1::new(wrong_epoch_body)
        .expect("substituted epoch remains structural");
    assert_eq!(
        wrong_epoch.validate_against_policy_at(&policy, 10),
        Err(PrivateSettlementValidationError::PoolGovernancePolicyMismatch)
    );

    let mut wrong_digest_body = governance.body.clone();
    wrong_digest_body.audit_policy_digest = hash(0xE3);
    let wrong_digest = PrivateSettlementPoolGovernanceV1::new(wrong_digest_body)
        .expect("substituted policy digest remains structural");
    assert_eq!(
        wrong_digest.validate_against_policy_at(&policy, 10),
        Err(PrivateSettlementValidationError::PoolGovernancePolicyMismatch)
    );

    assert_eq!(
        governance.validate_against_policy_at(&policy, 9),
        Err(PrivateSettlementValidationError::StalePoolGovernance)
    );
    assert_eq!(
        governance.validate_against_policy_at(&policy, 400),
        Err(PrivateSettlementValidationError::StalePoolGovernance)
    );

    let mut outlives_policy_body = governance.body.clone();
    outlives_policy_body.lifecycle.retirement_height = None;
    let outlives_policy = PrivateSettlementPoolGovernanceV1::new(outlives_policy_body)
        .expect("open-ended mapping remains structural");
    assert_eq!(
        outlives_policy.validate_against_policy_at(&policy, 10),
        Err(PrivateSettlementValidationError::InvalidPoolGovernanceLifecycle)
    );

    let mut invalid_lifecycle = governance.body.clone();
    invalid_lifecycle.lifecycle.activation_height = 0;
    assert_eq!(
        PrivateSettlementPoolGovernanceV1::new(invalid_lifecycle),
        Err(PrivateSettlementValidationError::InvalidPoolGovernanceLifecycle)
    );

    let mut invalid_revision = governance.body.clone();
    invalid_revision.lifecycle.governance_revision = 0;
    assert_eq!(
        PrivateSettlementPoolGovernanceV1::new(invalid_revision),
        Err(PrivateSettlementValidationError::InvalidPoolGovernanceLifecycle)
    );

    let mut invalid_interval = governance.body.clone();
    invalid_interval.lifecycle.retirement_height =
        Some(invalid_interval.lifecycle.activation_height);
    assert_eq!(
        PrivateSettlementPoolGovernanceV1::new(invalid_interval),
        Err(PrivateSettlementValidationError::InvalidPoolGovernanceLifecycle)
    );
}

/// Approval body bound to every immutable field of `payload`.
fn approval_body_for_payload(
    payload: &PrivateSettlementLegPayloadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    auditor_id: &AccountId,
) -> PrivateSettlementAuditApprovalBodyV1 {
    PrivateSettlementAuditApprovalBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: payload.statement.network_id,
        bundle_id: payload.statement.bundle_id,
        leg_ordinal: payload.statement.leg_ordinal,
        route: payload.statement.route,
        auditor_id: auditor_id.clone(),
        audit_policy_digest: policy.policy_digest,
        audit_key_epoch: policy.body.key_epoch,
        statement_digest: payload.statement.digest().expect("statement digest"),
        proof_digest: payload.delta.proof_digest,
        capsule_digest: payload.delta.capsule_digest,
        delta_digest: payload.delta.digest().expect("delta digest"),
        anchor_root: payload.delta.anchor_root,
        authority_digest: payload.audit_capsule.aad.authority_digest,
        authority_context_height: payload.statement.authority_context_height,
        expiry_height: payload.statement.expiry_height,
    }
}

fn governed_auditor_signing_key<'a>(
    policy: &PrivateSettlementAuditPolicyV1,
    signing_keys: &'a [KeyPair],
) -> &'a KeyPair {
    signing_keys
        .iter()
        .find(|key| key.public_key() == &policy.body.auditors[0].signing_key)
        .expect("matching signing key")
}

#[test]
fn auditor_approval_is_purpose_bound_and_signature_checked() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let auditor = &policy.body.auditors[0];
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let body = approval_body_for_payload(&payload, &policy, &auditor.auditor_id);

    // The signed message is the approval-signature domain, the u64-LE length
    // of the canonical body, and that body: the shared settlement convention.
    let preimage = body.signature_preimage().expect("approval preimage");
    assert_eq!(
        PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1,
        b"iroha:nexus:private-settlement:audit-approval-signature:v1\0"
    );
    assert_eq!(
        preimage,
        legacy_signature_preimage(PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1, &body)
    );
    assert!(preimage.starts_with(PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1));
    assert_ne!(
        PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1,
        AUDIT_APPROVAL_DIGEST_DOMAIN_V1
    );

    let approval =
        PrivateSettlementAuditApprovalV1::sign(body, signing.private_key()).expect("signs");
    approval
        .signature
        .verify(signing.public_key(), &preimage)
        .expect("signature covers the framed preimage");
    approval.verify(&policy, 20).expect("approval verifies");
    validate_private_settlement_audit_approval_v1(&approval, &policy, &payload, 20)
        .expect("approval binds the exact payload");
    let encoded = norito::encode_canonical(&approval).expect("approval encodes");
    let decoded: PrivateSettlementAuditApprovalV1 =
        norito::decode_canonical(&encoded).expect("approval decodes");
    assert_eq!(decoded, approval);
    let json = norito::json::to_json(&approval).expect("approval JSON");
    let from_json: PrivateSettlementAuditApprovalV1 =
        norito::json::from_str(&json).expect("approval JSON decodes");
    assert_eq!(from_json, approval);
    assert_eq!(
        format!("{policy:?}"),
        "PrivateSettlementAuditPolicyV1(<restricted>)"
    );
    assert_eq!(
        format!("{:?}", policy.body),
        "PrivateSettlementAuditPolicyBodyV1(<restricted>)"
    );
    assert_eq!(
        format!("{auditor:?}"),
        "PrivateSettlementAuditorV1(<restricted>)"
    );
    assert_eq!(
        format!("{:?}", approval.body),
        "PrivateSettlementAuditApprovalBodyV1(<restricted>)"
    );
    assert_eq!(
        format!("{approval:?}"),
        "PrivateSettlementAuditApprovalV1(<restricted>)"
    );

    // Altering any signed field without re-signing invalidates the signature.
    let mut cases = Vec::new();
    let mutations: [fn(&mut PrivateSettlementAuditApprovalBodyV1); 7] = [
        |body| body.proof_digest = hash(99),
        |body| body.statement_digest = hash(98),
        |body| body.authority_digest = hash(97),
        |body| body.authority_context_height += 1,
        |body| body.expiry_height += 1,
        |body| body.route.lane_incarnation = hash(0xB1),
        |body| body.route.lane_id = LaneId::new(77),
    ];
    for mutate in mutations {
        let mut body = approval.body.clone();
        mutate(&mut body);
        cases.push(body);
    }
    for body in cases {
        let substituted = PrivateSettlementAuditApprovalV1 {
            body,
            signature: approval.signature.clone(),
        };
        assert_eq!(
            substituted.verify(&policy, 20),
            Err(PrivateSettlementValidationError::InvalidAuditSignature)
        );
    }
}

#[test]
fn auditor_approval_rejects_signatures_over_any_other_message() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let body = approval_body_for_payload(&payload, &policy, &policy.body.auditors[0].auditor_id);
    let body_bytes = norito::encode_canonical(&body).expect("body encodes");
    let reject = |signature: Signature| {
        assert_eq!(
            PrivateSettlementAuditApprovalV1 {
                body: body.clone(),
                signature,
            }
            .verify(&policy, 20),
            Err(PrivateSettlementValidationError::InvalidAuditSignature)
        );
    };
    // Retired first-draft preimage: the bare typed-body hash with no domain.
    reject(
        Signature::try_new(signing.private_key(), HashOf::new(&body).as_ref())
            .expect("bare-hash signature"),
    );
    // Bare canonical body bytes with no domain or length frame.
    reject(Signature::try_new(signing.private_key(), &body_bytes).expect("bare body signature"));
    // The same frame under the complete-approval digest domain.
    reject(
        Signature::try_new(
            signing.private_key(),
            &legacy_signature_preimage(AUDIT_APPROVAL_DIGEST_DOMAIN_V1, &body),
        )
        .expect("digest-domain signature"),
    );
}

#[test]
fn auditor_approval_and_other_settlement_signatures_are_not_interchangeable() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let approval = PrivateSettlementAuditApprovalV1::sign(
        approval_body_for_payload(&payload, &policy, &policy.body.auditors[0].auditor_id),
        signing.private_key(),
    )
    .expect("approval signs");
    let approval_preimage = approval
        .body
        .signature_preimage()
        .expect("approval preimage");

    // Domain-framed settlement bodies signed by the same key.
    let receipt = measured_receipt(2);
    let phase_preimage = receipt.legs[0]
        .prepare
        .body
        .signature_preimage()
        .expect("phase preimage");
    let availability_preimage = payload
        .availability
        .signature_preimage()
        .expect("availability preimage");
    let view_attestation_preimage = PrivateSettlementAuditorViewAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: network(1),
        payload_digest: hash(0xE1),
        view_digest: hash(0xE2),
        authority_digest: hash(0xE3),
        lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1,
        authoritative_height: 20,
        responder: receipt
            .authority_catalog
            .authority_for_leg(&receipt.manifest, 0)
            .expect("fixture authority")
            .validators[0]
            .clone(),
    }
    .signature_preimage()
    .expect("view attestation preimage");
    for other in [
        &phase_preimage,
        &availability_preimage,
        &view_attestation_preimage,
    ] {
        assert_ne!(
            &approval_preimage[..PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.len()],
            &other[..PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.len()]
        );
        let foreign = Signature::try_new(signing.private_key(), other).expect("foreign signs");
        assert_eq!(
            PrivateSettlementAuditApprovalV1 {
                body: approval.body.clone(),
                signature: foreign,
            }
            .verify(&policy, 20),
            Err(PrivateSettlementValidationError::InvalidAuditSignature)
        );
        assert!(
            approval
                .signature
                .verify(signing.public_key(), other)
                .is_err()
        );
    }

    // A payer-authorization signature by the same key is a typed-hash
    // signature over a 32-byte message; it is never an approval signature.
    let payer = placeholder_payer_authorization(signing);
    let payer_signature = payer.signatures[0].signature.clone();
    assert!(
        payer_signature
            .verify(signing.public_key(), &payer.body)
            .is_ok(),
        "fixture payer signature is valid in its own protocol"
    );
    assert_eq!(
        PrivateSettlementAuditApprovalV1 {
            body: approval.body.clone(),
            signature: Signature::from(payer_signature),
        }
        .verify(&policy, 20),
        Err(PrivateSettlementValidationError::InvalidAuditSignature)
    );
    assert!(
        SignatureOf::<PrivateSettlementAuditPayerAuthorizationBodyV1>::from_signature(
            approval.signature.clone()
        )
        .verify(signing.public_key(), &payer.body)
        .is_err()
    );
}

#[test]
fn auditor_approval_binds_route_statement_authority_and_expiry_of_the_leg() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let auditor_id = policy.body.auditors[0].auditor_id.clone();
    let exact = approval_body_for_payload(&payload, &policy, &auditor_id);
    validate_private_settlement_audit_approval_v1(
        &PrivateSettlementAuditApprovalV1::sign(exact.clone(), signing.private_key())
            .expect("signs"),
        &policy,
        &payload,
        20,
    )
    .expect("exact approval binds");
    let mutations: [fn(&mut PrivateSettlementAuditApprovalBodyV1); 13] = [
        |body| body.route.lane_incarnation = hash(0xB1),
        |body| body.route.lane_id = LaneId::new(77),
        |body| body.statement_digest = hash(0xB2),
        |body| body.authority_digest = hash(0xB3),
        |body| body.authority_context_height += 1,
        |body| body.expiry_height += 1,
        |body| body.anchor_root = PrivacyRootV1::new([0xB4; 32]),
        |body| body.capsule_digest = hash(0xB5),
        |body| body.network_id = network(0xB6),
        |body| body.bundle_id = hash(0xB7),
        |body| body.leg_ordinal += 1,
        |body| body.proof_digest = hash(0xB8),
        |body| body.delta_digest = hash(0xB9),
    ];
    for mutate in mutations {
        let mut body = exact.clone();
        mutate(&mut body);
        // Validly re-signed by the governed key, but for a different leg context.
        let approval =
            PrivateSettlementAuditApprovalV1::sign(body, signing.private_key()).expect("signs");
        approval
            .verify(&policy, 20)
            .expect("signature itself is valid");
        assert_eq!(
            validate_private_settlement_audit_approval_v1(&approval, &policy, &payload, 20),
            Err(PrivateSettlementValidationError::AuditApprovalBindingMismatch)
        );
    }
}

#[test]
fn auditor_approval_must_name_the_policy_and_key_epoch_of_the_statement() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let auditor_id = policy.body.auditors[0].auditor_id.clone();
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    assert_eq!(payload.statement.audit_policy_digest, policy.policy_digest);
    assert_eq!(payload.statement.audit_key_epoch, policy.body.key_epoch);

    // Another governed policy for the same data space and the same auditor
    // keys: a revision with another policy identifier, and one with another
    // key epoch. Each approval is genuine for its own policy.
    let mut other_id = policy.body.clone();
    other_id.policy_id = hash(0xC1);
    let mut other_epoch = policy.body.clone();
    other_epoch.key_epoch += 1;
    for other_body in [other_id, other_epoch] {
        let other = PrivateSettlementAuditPolicyV1::new(other_body).expect("other policy");
        assert_ne!(other.policy_digest, payload.statement.audit_policy_digest);
        let approval = PrivateSettlementAuditApprovalV1::sign(
            approval_body_for_payload(&payload, &other, &auditor_id),
            signing.private_key(),
        )
        .expect("signs");
        approval
            .verify(&other, 20)
            .expect("approval is genuine under the other policy");
        assert_eq!(
            validate_private_settlement_audit_approval_v1(&approval, &other, &payload, 20),
            Err(PrivateSettlementValidationError::AuditApprovalBindingMismatch),
            "a statement demanding one policy is never approved under another"
        );
    }

    // Only the key epoch differs. The other-epoch policy above also has
    // another digest, so the digest comparison refuses it first. Here two legs
    // are built the same way and differ in one input: the key epoch that the
    // statement, delta and capsule AAD name. Both name this policy's digest,
    // and each approval is genuine under this policy for its own leg.
    let approve = |epoch: u64| {
        let leg = approval_leg_payload_naming(policy.policy_digest, epoch, vec![0xA5; 64]);
        PrivateSettlementApprovalLegBindingsV1::from_payload(&leg)
            .expect("the leg's own objects agree with one another");
        let approval = PrivateSettlementAuditApprovalV1::sign(
            approval_body_for_payload(&leg, &policy, &auditor_id),
            signing.private_key(),
        )
        .expect("signs");
        approval
            .verify(&policy, 20)
            .expect("approval is genuine under the policy");
        assert_eq!(
            approval.body.audit_policy_digest,
            leg.statement.audit_policy_digest
        );
        (
            approval.body.audit_key_epoch == leg.statement.audit_key_epoch,
            validate_private_settlement_audit_approval_v1(&approval, &policy, &leg, 20),
        )
    };
    assert_eq!(approve(policy.body.key_epoch), (true, Ok(())));
    assert_eq!(
        approve(policy.body.key_epoch + 1),
        (
            false,
            Err(PrivateSettlementValidationError::AuditApprovalBindingMismatch)
        ),
        "a statement demanding another key epoch is never approved under this one"
    );
}

#[test]
fn auditor_approval_rejects_a_payload_whose_objects_disagree() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let auditor_id = policy.body.auditors[0].auditor_id.clone();
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let approval = PrivateSettlementAuditApprovalV1::sign(
        approval_body_for_payload(&payload, &policy, &auditor_id),
        signing.private_key(),
    )
    .expect("signs");
    validate_private_settlement_audit_approval_v1(&approval, &policy, &payload, 20)
        .expect("aligned payload binds");

    // Proof bytes that are not the ones the delta and the approval name.
    let mut other_proof = payload.clone();
    other_proof.proof[0] ^= 1;
    assert_eq!(
        validate_private_settlement_audit_approval_v1(&approval, &policy, &other_proof, 20),
        Err(PrivateSettlementValidationError::ProofDigestMismatch)
    );
    // A capsule whose digest is not the one the statement and the approval name.
    let mut other_capsule = payload.clone();
    other_capsule.audit_capsule.nonce[0] ^= 1;
    assert_eq!(
        validate_private_settlement_audit_approval_v1(&approval, &policy, &other_capsule, 20),
        Err(PrivateSettlementValidationError::AuditCapsuleDigestMismatch)
    );
    // An availability certificate for another committee authority than the AAD.
    let mut other_authority = payload.clone();
    other_authority.availability.body.authority_digest = hash(0xC2);
    assert_eq!(
        validate_private_settlement_audit_approval_v1(&approval, &policy, &other_authority, 20),
        Err(PrivateSettlementValidationError::AuditCapsuleBindingMismatch)
    );
}

#[test]
fn auditor_approval_is_valid_only_from_its_authority_context_through_expiry() {
    let (policy, signing_keys) = policy(DataSpaceId::new(1));
    let signing = governed_auditor_signing_key(&policy, &signing_keys);
    let auditor_id = policy.body.auditors[0].auditor_id.clone();
    let payload = approval_leg_payload(&policy, vec![0xA5; 64]);
    let body = approval_body_for_payload(&payload, &policy, &auditor_id);
    let context = body.authority_context_height;
    let expiry = body.expiry_height;
    assert!(policy.is_active_at(context - 1) && policy.is_active_at(expiry + 1));
    let approval =
        PrivateSettlementAuditApprovalV1::sign(body.clone(), signing.private_key()).expect("signs");
    for height in [context, expiry] {
        approval.verify(&policy, height).expect("inside the window");
        validate_private_settlement_audit_approval_v1(&approval, &policy, &payload, height)
            .expect("inside the window");
    }
    for height in [context - 1, expiry + 1] {
        assert_eq!(
            approval.verify(&policy, height),
            Err(PrivateSettlementValidationError::StaleAuditApproval),
            "height {height} is outside [{context}, {expiry}]"
        );
    }
    let mut zero_context = body;
    zero_context.authority_context_height = 0;
    assert_eq!(
        PrivateSettlementAuditApprovalV1::sign(zero_context, signing.private_key())
            .expect("signs")
            .verify(&policy, context),
        Err(PrivateSettlementValidationError::StaleAuditApproval)
    );
}

#[test]
fn phase_certificate_requires_three_of_four_signers() {
    let certificate = PrivateSettlementPhaseCertificateV1 {
        body: PrivateSettlementPhaseBodyV1 {
            network_id: network(1),
            bundle_id: hash(2),
            manifest_digest: hash(3),
            leg_ordinal: 0,
            route: route(1),
            delta_digest: hash(4),
            authority_digest: hash(5),
            prepared_bundle_digest: Hash::prehashed([0; Hash::LENGTH]),
            phase: PrivateSettlementPhaseV1::Prepare,
            authority_context_height: 10,
            expiry_height: 100,
        },
        authority_catalog_index: 0,
        signers_bitmap: 0b0111,
        quorum_signature: PrivateSettlementQuorumSignatureV1::BlsNormal(
            [1; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        ),
    };
    certificate.validate_shape().expect("three signers qualify");
    let mut prepare_with_bundle_digest = certificate.clone();
    prepare_with_bundle_digest.body.prepared_bundle_digest = hash(6);
    assert_eq!(
        prepare_with_bundle_digest.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPhaseCertificate)
    );
    let mut commit_without_bundle_digest = certificate.clone();
    commit_without_bundle_digest.body.phase = PrivateSettlementPhaseV1::Commit;
    assert_eq!(
        commit_without_bundle_digest.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPhaseCertificate)
    );
    commit_without_bundle_digest.body.prepared_bundle_digest = hash(6);
    commit_without_bundle_digest
        .validate_shape()
        .expect("Commit requires the non-zero complete Prepare-barrier digest");

    let mut two = certificate;
    two.signers_bitmap = 0b0011;
    assert_eq!(
        two.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPhaseCertificate)
    );
    let mut four = two;
    four.signers_bitmap = 0b1111;
    assert_eq!(
        four.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPhaseCertificate)
    );
}

#[test]
fn authority_catalog_deduplicates_rosters_and_reconstructs_route_bound_authorities() {
    let manifest = manifest(3);
    let (validators, validator_pops) = measured_validator_material();
    let authorities = manifest
        .legs
        .iter()
        .map(|leg| measured_authority(leg.route, &validators, &validator_pops))
        .collect::<Vec<_>>();
    let catalog =
        PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, &authorities)
            .expect("shared roster compacts");

    assert_eq!(catalog.rosters.len(), 1);
    assert_eq!(catalog.leg_roster_indices, vec![0, 0, 0]);
    catalog
        .validate_for_manifest(&manifest)
        .expect("canonical catalog validates");
    for (index, expected) in authorities.iter().enumerate() {
        assert_eq!(
            catalog
                .authority_for_leg(&manifest, index)
                .expect("leg authority resolves"),
            *expected
        );
    }

    let encoded = norito::encode_canonical(&catalog).expect("catalog encodes");
    let decoded = norito::decode_canonical::<PrivateSettlementAuthorityCatalogV1>(&encoded)
        .expect("catalog decodes");
    assert_eq!(decoded, catalog);
}

#[test]
fn authority_catalog_rejects_conflicts_and_noncanonical_references() {
    let manifest = manifest(2);
    let (validators, validator_pops) = measured_validator_material();
    let authorities = manifest
        .legs
        .iter()
        .map(|leg| measured_authority(leg.route, &validators, &validator_pops))
        .collect::<Vec<_>>();
    let catalog =
        PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, &authorities)
            .expect("shared roster compacts");

    let mut conflicting = authorities.clone();
    conflicting[1].validator_pops[0][0] ^= 1;
    assert_eq!(
        PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, &conflicting),
        Err(PrivateSettlementValidationError::InvalidAuthorityCatalog)
    );

    let mut duplicate_roster = catalog.clone();
    duplicate_roster.rosters.push(catalog.rosters[0].clone());
    duplicate_roster.leg_roster_indices = vec![0, 1];
    assert_eq!(
        duplicate_roster.validate_for_manifest(&manifest),
        Err(PrivateSettlementValidationError::InvalidAuthorityCatalog)
    );

    let mut noncanonical = catalog.clone();
    noncanonical
        .rosters
        .push(PrivateSettlementCommitteeRosterV1 {
            validator_set_hash: HashOf::new(&vec![
                PeerId::from(
                    KeyPair::from_seed(vec![0xC1; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC2; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC3; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC4; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
            ]),
            validators: vec![
                PeerId::from(
                    KeyPair::from_seed(vec![0xC1; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC2; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC3; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
                PeerId::from(
                    KeyPair::from_seed(vec![0xC4; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                ),
            ],
            validator_pops: vec![vec![0xC1; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        });
    noncanonical.leg_roster_indices = vec![1, 0];
    assert_eq!(
        noncanonical.validate_for_manifest(&manifest),
        Err(PrivateSettlementValidationError::InvalidAuthorityCatalog)
    );

    let mut out_of_range = catalog;
    out_of_range.leg_roster_indices[1] = 1;
    assert_eq!(
        out_of_range.validate_for_manifest(&manifest),
        Err(PrivateSettlementValidationError::InvalidAuthorityCatalog)
    );
}

#[test]
fn phase_vote_and_prepare_barrier_roundtrip_with_closed_shape() {
    let receipt = measured_receipt(2);
    let body = receipt.legs[0].prepare.body;
    assert_eq!(
        body.signature_preimage().expect("phase preimage encodes"),
        legacy_signature_preimage(PHASE_SIGNATURE_DOMAIN_V1, &body),
    );
    let authority = receipt
        .authority_catalog
        .authority_for_leg(&receipt.manifest, 0)
        .expect("fixture authority resolves");
    let vote = PrivateSettlementPhaseVoteV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        body,
        signer: authority.validators[0].clone(),
        signature: PrivateSettlementMemberSignatureV1::BlsNormal(
            [0xA5; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        ),
    };
    vote.validate_shape().expect("phase vote shape");
    let vote_bytes = norito::encode_canonical(&vote).expect("vote encodes");
    let decoded_vote: PrivateSettlementPhaseVoteV1 =
        norito::decode_canonical(&vote_bytes).expect("vote decodes");
    assert_eq!(decoded_vote, vote);

    let barrier = PrivateSettlementPrepareBarrierV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: receipt.manifest,
        authority_catalog: receipt.authority_catalog,
        deltas: receipt.legs.iter().map(|leg| leg.delta.clone()).collect(),
        prepare_certificates: receipt.legs.iter().map(|leg| leg.prepare.clone()).collect(),
        prepared_bundle_digest: hash(0xE5),
    };
    barrier.validate_shape().expect("barrier shape");
    let digest = barrier
        .computed_prepared_bundle_digest()
        .expect("barrier digest");
    let mut quorum_equivalent_encoding = barrier.clone();
    quorum_equivalent_encoding.prepare_certificates[0].signers_bitmap = 0b1011;
    quorum_equivalent_encoding.prepare_certificates[0].quorum_signature =
        PrivateSettlementQuorumSignatureV1::BlsNormal(
            [0x5A; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        );
    assert_eq!(
        quorum_equivalent_encoding
            .computed_prepared_bundle_digest()
            .expect("normalized barrier digest"),
        digest,
        "the digest binds the certified body, not its quorum encoding"
    );
    assert!(barrier.quorum_equivalent_to(&quorum_equivalent_encoding));
    let mut substituted_statement = quorum_equivalent_encoding.clone();
    substituted_statement.prepare_certificates[0]
        .body
        .delta_digest = hash(0x44);
    assert!(!barrier.quorum_equivalent_to(&substituted_statement));
    let json = norito::json::to_json(&barrier).expect("barrier JSON encodes");
    let decoded: PrivateSettlementPrepareBarrierV1 =
        norito::json::from_json(&json).expect("barrier JSON decodes");
    assert_eq!(decoded, barrier);

    let mut incomplete = barrier;
    incomplete.prepare_certificates.pop();
    assert_eq!(
        incomplete.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPrepareBarrier)
    );
}

#[test]
fn prepare_and_receipt_shapes_reject_cross_leg_recipient_reuse() {
    let mut receipt = measured_receipt(2);
    let reused = receipt.legs[0].delta.encrypted_outputs[0].recipient;
    receipt.legs[1].delta.encrypted_outputs[0].recipient = reused;
    assert_eq!(
        receipt.validate_shape(),
        Err(PrivateSettlementValidationError::DuplicateStateItem)
    );

    let barrier = PrivateSettlementPrepareBarrierV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: receipt.manifest,
        authority_catalog: receipt.authority_catalog,
        deltas: receipt.legs.iter().map(|leg| leg.delta.clone()).collect(),
        prepare_certificates: receipt.legs.iter().map(|leg| leg.prepare.clone()).collect(),
        prepared_bundle_digest: hash(0xE5),
    };
    assert_eq!(
        barrier.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidPrepareBarrier)
    );
}

#[test]
fn sidecar_availability_signature_is_purpose_and_bundle_bound() {
    let manifest = manifest(2);
    let body = PrivateSettlementSidecarAvailabilityBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: 0,
        route: manifest.legs[0].route,
        authority_digest: hash(0xD1),
        authority_context_height: manifest.authority_context_height,
        payload_digest: manifest.legs[0].payload_digest,
        payload_bytes: 1,
        retention_until_height: manifest.expiry_height,
    };
    let certificate = PrivateSettlementSidecarAvailabilityV1 {
        body,
        signers_bitmap: 0b0111,
        quorum_signature: PrivateSettlementQuorumSignatureV1::BlsNormal(
            [1; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        ),
    };
    certificate
        .validate_shape()
        .expect("availability certificate shape");
    let preimage = certificate
        .signature_preimage()
        .expect("availability preimage encodes");
    assert!(preimage.starts_with(SIDECAR_AVAILABILITY_SIGNATURE_DOMAIN_V1));
    let body_bytes = norito::encode_canonical(&certificate.body).expect("body encodes");
    let length_offset = SIDECAR_AVAILABILITY_SIGNATURE_DOMAIN_V1.len();
    assert_eq!(
        &preimage[length_offset..length_offset + std::mem::size_of::<u64>()],
        &u64::try_from(body_bytes.len())
            .expect("fixture body length fits u64")
            .to_le_bytes()
    );
    assert_eq!(
        &preimage[length_offset + std::mem::size_of::<u64>()..],
        body_bytes.as_slice()
    );

    let mut substituted = certificate.clone();
    substituted.body.bundle_id = hash(0xD2);
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("substituted body encodes")
    );
    let mut missing = certificate;
    missing.body.bundle_id = Hash::prehashed([0; Hash::LENGTH]);
    assert_eq!(
        missing.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidAvailabilityCertificate)
    );
}

#[test]
fn ml_dsa_members_sign_every_real_committee_preimage_and_nothing_else() {
    use iroha_crypto::mldsa_settlement::{PURPOSES, is_settlement_preimage};

    // The crypto purpose list is exactly the data model's committee-signed domains.
    assert_eq!(
        PURPOSES[..4],
        [
            SIDECAR_AVAILABILITY_SIGNATURE_DOMAIN_V1,
            PHASE_SIGNATURE_DOMAIN_V1,
            AUDITOR_VIEW_ATTESTATION_SIGNATURE_DOMAIN_V1,
            AUDIT_APPROVAL_ACKNOWLEDGEMENT_ATTESTATION_SIGNATURE_DOMAIN_V1,
        ]
    );
    assert!(!PURPOSES.contains(&PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1));
    let receipt = measured_receipt(2);
    let manifest = &receipt.manifest;
    let (validators, validator_pops) = measured_validator_material();
    let authority = measured_authority(route(1), &validators, &validator_pops);
    let availability = PrivateSettlementSidecarAvailabilityBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: 0,
        route: manifest.legs[0].route,
        authority_digest: hash(0xD1),
        authority_context_height: manifest.authority_context_height,
        payload_digest: manifest.legs[0].payload_digest,
        payload_bytes: 1,
        retention_until_height: manifest.expiry_height,
    };
    let view = PrivateSettlementAuditorViewAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: network(1),
        payload_digest: hash(0xD3),
        view_digest: hash(0xD4),
        authority_digest: authority.digest().expect("authority digest"),
        lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1,
        authoritative_height: 19,
        responder: validators[0].clone(),
    };
    let acknowledgement = PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: network(1),
        payload_digest: hash(0xE3),
        approval_digest: hash(0xE4),
        acknowledgement_digest: hash(0xE5),
        authority_digest: authority.digest().expect("authority digest"),
        lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_AUDITED_V1,
        authoritative_height: 23,
        responder: validators[0].clone(),
    };
    let key = KeyPair::from_seed(vec![0x61; 32], Algorithm::MlDsa);
    for preimage in [
        availability
            .signature_preimage()
            .expect("availability preimage"),
        receipt.legs[0]
            .prepare
            .body
            .signature_preimage()
            .expect("Prepare preimage"),
        receipt.legs[1]
            .commit
            .body
            .signature_preimage()
            .expect("Commit preimage"),
        view.signature_preimage()
            .expect("view attestation preimage"),
        acknowledgement
            .signature_preimage()
            .expect("acknowledgement attestation preimage"),
    ] {
        assert!(is_settlement_preimage(&preimage));
        let signature = PrivateSettlementMemberSignatureV1::sign(&key, &preimage).expect("sign");
        signature
            .verify(key.public_key(), &preimage)
            .expect("verifies");
        let mut longer = preimage.clone();
        longer.push(0);
        let mut shorter = preimage;
        shorter.pop();
        for malformed in [longer, shorter] {
            assert!(PrivateSettlementMemberSignatureV1::sign(&key, &malformed).is_err());
            assert!(signature.verify(key.public_key(), &malformed).is_err());
        }
    }
}

#[test]
fn auditor_view_attestation_is_purpose_height_lifecycle_and_responder_bound() {
    let (validators, validator_pops) = measured_validator_material();
    let authority = measured_authority(route(1), &validators, &validator_pops);
    let body = PrivateSettlementAuditorViewAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: network(1),
        payload_digest: hash(0xD3),
        view_digest: hash(0xD4),
        authority_digest: authority.digest().expect("authority digest"),
        lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1,
        authoritative_height: 19,
        responder: validators[0].clone(),
    };
    body.validate_shape().expect("attestation body shape");
    let preimage = body.signature_preimage().expect("attestation preimage");
    assert!(preimage.starts_with(AUDITOR_VIEW_ATTESTATION_SIGNATURE_DOMAIN_V1));
    assert_eq!(
        preimage,
        legacy_signature_preimage(AUDITOR_VIEW_ATTESTATION_SIGNATURE_DOMAIN_V1, &body),
    );

    let mut substituted = body.clone();
    substituted.authoritative_height += 1;
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("height-substituted preimage")
    );
    substituted = body.clone();
    substituted.lifecycle_code = PRIVATE_SETTLEMENT_LIFECYCLE_AUDITED_V1;
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("lifecycle-substituted preimage")
    );
    substituted = body.clone();
    substituted.responder = validators[1].clone();
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("responder-substituted preimage")
    );

    let mut invalid = body;
    invalid.lifecycle_code = PRIVATE_SETTLEMENT_LIFECYCLE_EXPIRED_V1.saturating_add(1);
    assert_eq!(
        invalid.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidAuditorViewAttestation)
    );
}

#[test]
fn audit_approval_acknowledgement_attestation_binds_request_view_and_responder() {
    let (validators, validator_pops) = measured_validator_material();
    let authority = measured_authority(route(1), &validators, &validator_pops);
    let body = PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: network(1),
        payload_digest: hash(0xE3),
        approval_digest: hash(0xE4),
        acknowledgement_digest: hash(0xE5),
        authority_digest: authority.digest().expect("authority digest"),
        lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_AUDITED_V1,
        authoritative_height: 23,
        responder: validators[0].clone(),
    };
    body.validate_shape().expect("acknowledgement body shape");
    let preimage = body
        .signature_preimage()
        .expect("acknowledgement attestation preimage");
    assert!(preimage.starts_with(AUDIT_APPROVAL_ACKNOWLEDGEMENT_ATTESTATION_SIGNATURE_DOMAIN_V1));
    assert_eq!(
        preimage,
        legacy_signature_preimage(
            AUDIT_APPROVAL_ACKNOWLEDGEMENT_ATTESTATION_SIGNATURE_DOMAIN_V1,
            &body,
        ),
    );

    let mut substituted = body.clone();
    substituted.approval_digest = hash(0xE6);
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("approval-substituted preimage")
    );
    substituted = body.clone();
    substituted.acknowledgement_digest = hash(0xE7);
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("acknowledgement-substituted preimage")
    );
    substituted = body.clone();
    substituted.responder = validators[1].clone();
    assert_ne!(
        preimage,
        substituted
            .signature_preimage()
            .expect("responder-substituted preimage")
    );

    let mut invalid = body;
    invalid.lifecycle_code = PRIVATE_SETTLEMENT_LIFECYCLE_PREPARED_V1;
    assert_eq!(
        invalid.validate_shape(),
        Err(PrivateSettlementValidationError::InvalidAuditApprovalAcknowledgementAttestation)
    );
}

fn fixed_output_statement() -> (
    PrivateSettlementProofStatementV1,
    Vec<PrivacyEncryptedOutputV1>,
) {
    let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
    let output_commitments = vec![
        PrivacyCommitmentV1::new([9; 32]),
        PrivacyCommitmentV1::new([10; 32]),
        PrivacyCommitmentV1::new([11; 32]),
    ];
    let mut ciphertext = vec![1; PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1];
    ciphertext[..4].copy_from_slice(&PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1);
    let encrypted_outputs = (0..PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1)
        .map(|index| PrivacyEncryptedOutputV1 {
            recipient: PrivacyRecipientIdV1::new([20 + u8::try_from(index).unwrap(); 32]),
            ephemeral_public_key: PrivacyEncryptionKeyV1::new(
                [30 + u8::try_from(index).unwrap(); 32],
            ),
            commitment: output_commitments[index],
            ciphertext: ciphertext.clone(),
        })
        .collect::<Vec<_>>();
    let statement = PrivateSettlementProofStatementV1 {
        account_funding: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        profile,
        proof_profile_digest: profile.digest(),
        network_id: network(1),
        bundle_id: hash(2),
        leg_ordinal: 0,
        route: route(1),
        authority_context_height: 10,
        pool_id: PrivacyPoolIdV1::new([3; 32]),
        asset_binding_commitment: hash(4),
        anchor_root: PrivacyRootV1::new([5; 32]),
        anchor_epoch: 1,
        nullifiers: vec![
            PrivacyNullifierV1::new([7; 32]),
            PrivacyNullifierV1::new([8; 32]),
        ],
        output_commitments,
        encrypted_outputs: encrypted_outputs.clone(),
        audit_plaintext_commitment: hash(16),
        audit_input_commitment: [17; 32],
        audit_capsule_digest: hash(12),
        audit_policy_digest: hash(13),
        audit_key_epoch: 1,
        fee_intent_digest: hash(14),
        reimbursement_terms_commitment: hash(15),
        reimbursement_leg_ordinal: 0,
        expiry_height: 100,
    };
    (statement, encrypted_outputs)
}

fn assert_fixed_output_commitment(
    statement: &PrivateSettlementProofStatementV1,
) -> PrivateSettlementProofStatementV1 {
    statement.validate().expect("statement shape is valid");
    let statement_bytes = norito::encode_canonical(statement).expect("statement encodes");
    let decoded_statement =
        norito::decode_canonical::<PrivateSettlementProofStatementV1>(&statement_bytes)
            .expect("statement decodes");
    assert_eq!(decoded_statement, *statement);
    assert_eq!(decoded_statement.anchor_root, PrivacyRootV1::new([5; 32]));
    assert_eq!(decoded_statement.anchor_epoch, 1);
    assert_eq!(decoded_statement.audit_input_commitment, [17; 32]);
    let json_statement = norito::json::to_value(statement).expect("statement JSON encodes");
    assert_eq!(
        norito::json::from_value::<PrivateSettlementProofStatementV1>(json_statement.clone())
            .expect("statement JSON decodes"),
        *statement
    );
    for digest in [[0x22; 32], [0x23; 32]] {
        let mut raw_digest_statement = statement.clone();
        raw_digest_statement.audit_input_commitment = digest;
        raw_digest_statement
            .validate()
            .expect("either SHA-256 low-bit parity is canonical");
        let bytes =
            norito::encode_canonical(&raw_digest_statement).expect("raw digest statement encodes");
        let decoded = norito::decode_canonical::<PrivateSettlementProofStatementV1>(&bytes)
            .expect("raw digest statement decodes");
        assert_eq!(decoded.audit_input_commitment, digest);
        assert_eq!(decoded, raw_digest_statement);
        let json = norito::json::to_value(&raw_digest_statement)
            .expect("raw digest statement JSON encodes");
        let decoded = norito::json::from_value::<PrivateSettlementProofStatementV1>(json)
            .expect("raw digest statement JSON decodes");
        assert_eq!(decoded.audit_input_commitment, digest);
        assert_eq!(decoded, raw_digest_statement);
    }
    let mut omitted_input_commitment = json_statement;
    omitted_input_commitment
        .as_object_mut()
        .expect("statement JSON is an object")
        .remove("audit_input_commitment");
    assert!(
        norito::json::from_value::<PrivateSettlementProofStatementV1>(omitted_input_commitment)
            .is_err(),
        "the first-release statement cannot omit its AIR input-opening binding"
    );
    let mut zero_input_commitment = statement.clone();
    zero_input_commitment.audit_input_commitment = [0; 32];
    assert_eq!(
        zero_input_commitment.validate(),
        Err(PrivateSettlementValidationError::ZeroCommitment)
    );
    let mut substituted_input_commitment = statement.clone();
    substituted_input_commitment.audit_input_commitment = [18; 32];
    assert_ne!(
        statement.digest().expect("statement digest"),
        substituted_input_commitment
            .digest()
            .expect("substituted statement digest"),
        "the statement digest binds the exact input-opening commitment"
    );
    substituted_input_commitment
}

fn assert_fixed_output_delta(
    statement: &PrivateSettlementProofStatementV1,
    encrypted_outputs: &[PrivacyEncryptedOutputV1],
    substituted_input_commitment: &PrivateSettlementProofStatementV1,
) {
    let mut delta = PrivateSettlementDeltaV1 {
        account_batch_digest: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        bundle_id: statement.bundle_id,
        leg_ordinal: statement.leg_ordinal,
        route: statement.route,
        pool_id: statement.pool_id,
        asset_binding_commitment: statement.asset_binding_commitment,
        anchor_root: statement.anchor_root,
        anchor_epoch: statement.anchor_epoch,
        nullifiers: statement.nullifiers.clone(),
        output_commitments: statement.output_commitments.clone(),
        encrypted_outputs: encrypted_outputs.to_vec(),
        statement_digest: statement.digest().expect("statement hashes"),
        proof_digest: hash(16),
        capsule_digest: statement.audit_capsule_digest,
        audit_policy_digest: statement.audit_policy_digest,
        audit_key_epoch: statement.audit_key_epoch,
    };
    delta.validate_against(statement).expect("delta aligns");
    assert_eq!(
        delta.validate_against(substituted_input_commitment),
        Err(PrivateSettlementValidationError::DeltaStatementMismatch)
    );
    let mut reused_statement_recipient = statement.clone();
    reused_statement_recipient.encrypted_outputs[1].recipient =
        reused_statement_recipient.encrypted_outputs[0].recipient;
    assert_eq!(
        reused_statement_recipient.validate(),
        Err(PrivateSettlementValidationError::DuplicateStateItem)
    );
    let mut reused_delta_recipient = delta.clone();
    reused_delta_recipient.encrypted_outputs[1].recipient =
        reused_delta_recipient.encrypted_outputs[0].recipient;
    assert_eq!(
        reused_delta_recipient.validate_public_shape(),
        Err(PrivateSettlementValidationError::DuplicateStateItem)
    );
    let mut substituted_anchor = delta.clone();
    substituted_anchor.anchor_root = PrivacyRootV1::new([17; 32]);
    assert_eq!(
        substituted_anchor.validate_against(statement),
        Err(PrivateSettlementValidationError::DeltaStatementMismatch)
    );
    let mut substituted_epoch = delta.clone();
    substituted_epoch.anchor_epoch = 2;
    assert_eq!(
        substituted_epoch.validate_against(statement),
        Err(PrivateSettlementValidationError::DeltaStatementMismatch)
    );
    let mut zero_anchor_epoch = delta.clone();
    zero_anchor_epoch.anchor_epoch = 0;
    assert_eq!(
        zero_anchor_epoch.validate_public_shape(),
        Err(PrivateSettlementValidationError::InvalidEpoch)
    );
    let mut zero_anchor = delta.clone();
    zero_anchor.anchor_root = PrivacyRootV1::new([0; 32]);
    assert_eq!(
        zero_anchor.validate_public_shape(),
        Err(PrivateSettlementValidationError::ZeroCommitment)
    );
    delta.encrypted_outputs[2].ciphertext.pop();
    assert_eq!(
        delta.validate_against(statement),
        Err(PrivateSettlementValidationError::InvalidEncryptedOutput { index: 2 })
    );
}

#[test]
fn fixed_output_codec_rejects_variable_or_unbound_ciphertext() {
    let (statement, encrypted_outputs) = fixed_output_statement();
    let substituted_input_commitment = assert_fixed_output_commitment(&statement);
    let mut zero_anchor = statement.clone();
    zero_anchor.anchor_root = PrivacyRootV1::new([0; 32]);
    assert_eq!(
        zero_anchor.validate(),
        Err(PrivateSettlementValidationError::ZeroCommitment)
    );
    let mut zero_anchor_epoch = statement.clone();
    zero_anchor_epoch.anchor_epoch = 0;
    assert_eq!(
        zero_anchor_epoch.validate(),
        Err(PrivateSettlementValidationError::InvalidEpoch)
    );
    assert_fixed_output_delta(
        &statement,
        &encrypted_outputs,
        &substituted_input_commitment,
    );
    let mut malformed_statement = statement;
    malformed_statement.encrypted_outputs[2].ciphertext.pop();
    assert_eq!(
        malformed_statement.validate(),
        Err(PrivateSettlementValidationError::InvalidEncryptedOutput { index: 2 })
    );
}

#[test]
fn receipt_rejects_each_independent_delta_manifest_mismatch() {
    let baseline = measured_receipt(2);
    baseline.validate_shape().expect("valid receipt fixture");
    for coordinate in 0..7 {
        let mut changed = baseline.clone();
        let delta = &mut changed.legs[0].delta;
        match coordinate {
            0 => delta.bundle_id = hash(0xA9),
            1 => delta.leg_ordinal = 1,
            2 => delta.route = route(9),
            3 => delta.pool_id = PrivacyPoolIdV1::new([0xA9; 32]),
            4 => delta.asset_binding_commitment = hash(0xA9),
            5 => delta.audit_policy_digest = hash(0xA9),
            6 => delta.proof_digest = hash(0xA9),
            _ => unreachable!(),
        }
        delta
            .validate_public_shape()
            .expect("delta remains independently well formed");
        if coordinate < 6 {
            // Keep every repeated digest internally coherent so each coordinate
            // mismatch is detected independently of the delta-digest comparison.
            // This is a shape-only fixture; these are not authenticated signatures.
            changed.manifest.legs[0].delta_digest = delta.digest().unwrap();
            let manifest_digest = changed.manifest.manifest_digest().unwrap();
            for leg in &mut changed.legs {
                let delta_digest = leg.delta.digest().unwrap();
                for body in [&mut leg.prepare.body, &mut leg.commit.body] {
                    body.manifest_digest = manifest_digest;
                    body.delta_digest = delta_digest;
                }
            }
            changed
                .manifest
                .validate()
                .expect("manifest remains independently canonical");
        }
        assert_eq!(
            changed.validate_shape(),
            Err(PrivateSettlementValidationError::ReceiptBindingMismatch),
            "coordinate {coordinate}"
        );
    }
}

#[test]
fn audit_plaintext_requires_the_first_active_input_for_all_slot_combinations() {
    let (_, baseline) = audit_plaintext_fixture();
    baseline.validate().expect("valid one-active-input fixture");
    let nullifiers = baseline
        .payer_authorization
        .body
        .inputs
        .iter()
        .map(|input| input.nullifier)
        .collect::<Vec<_>>();
    let signer = KeyPair::from_seed(vec![0xB1; 32], Algorithm::Ed25519);
    for first_active in [false, true] {
        for second_active in [false, true] {
            let mut changed = baseline.clone();
            changed.inputs[0] = if first_active {
                active_opening(0xD0, if second_active { 60 } else { 120 })
            } else {
                dummy_opening(0xD0)
            };
            changed.inputs[1] = if second_active {
                active_opening(0xD1, if first_active { 60 } else { 120 })
            } else {
                dummy_opening(0xD1)
            };
            for input in &changed.inputs {
                input
                    .validate()
                    .expect("each opening has valid active/dummy shape");
            }
            if first_active {
                authorize_payer_inputs(&mut changed, &nullifiers, &signer);
                assert_eq!(changed.validate(), Ok(()), "second active: {second_active}");
            } else {
                assert_eq!(
                    changed.validate(),
                    Err(PrivateSettlementValidationError::InvalidAuditPlaintext),
                    "first inactive must fail before authorization or balance; second active: {second_active}"
                );
            }
        }
    }
}

#[test]
fn audit_plaintext_checks_fixed_slot_lengths_before_indexing() {
    let (_, baseline) = audit_plaintext_fixture();
    for input_count in [0, 1] {
        let mut changed = baseline.clone();
        changed.inputs.truncate(input_count);
        assert_eq!(
            changed.validate(),
            Err(PrivateSettlementValidationError::InvalidAuditPlaintext)
        );
    }
    for output_count in [0, 1, 2] {
        let mut changed = baseline.clone();
        changed.outputs.truncate(output_count);
        assert_eq!(
            changed.validate(),
            Err(PrivateSettlementValidationError::InvalidAuditPlaintext)
        );
    }
}

#[test]
fn audit_output_authorizations_bind_every_role_and_nonzero_recipient_key() {
    let (_, baseline) = audit_plaintext_fixture();
    baseline
        .validate_output_authorizations(AuditOutputStage::Prepared)
        .unwrap();
    for index in 0..PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 {
        for invalid_key in [false, true] {
            let mut changed = baseline.clone();
            if invalid_key {
                changed.outputs[index].recipient_view_key.x25519 = [0; 32];
            } else {
                changed.outputs[index].role = baseline.outputs[(index + 1) % 3].role;
            }
            assert_eq!(
                changed.validate_output_authorizations(AuditOutputStage::Prepared),
                Err(PrivateSettlementValidationError::InvalidAuditPlaintext),
                "output {index}, invalid key: {invalid_key}"
            );
        }
    }
}

#[test]
fn proof_intent_roundtrip_has_only_existing_terms_and_keeps_exact_commitment_projection() {
    let complete = manifest(2);
    let intent = complete.proof_intent();
    intent.validate().expect("valid exact intent");
    assert_eq!(
        intent.computed_bundle_id().unwrap(),
        complete.computed_bundle_id().unwrap()
    );
    assert_eq!(
        intent.proof_binding_digest().unwrap(),
        complete.proof_binding_digest().unwrap()
    );
    let bytes = norito::encode_canonical(&intent).unwrap();
    assert_eq!(
        norito::decode_canonical::<PrivateSettlementProofIntentV1>(&bytes).unwrap(),
        intent
    );
    let json = norito::json::to_json(&intent).unwrap();
    assert!(
        !json.contains("payload_digest")
            && !json.contains("availability_certificate_digest")
            && !json.contains("delta_digest"),
        "pre-proof intent cannot encode artifact placeholders"
    );
    assert_eq!(
        norito::json::from_json::<PrivateSettlementProofIntentV1>(&json).unwrap(),
        intent
    );
}

#[test]
fn proof_intent_requires_actual_artifacts_before_provisional_or_final_publication() {
    let complete = manifest(2);
    let intent = complete.proof_intent();
    let mut actual = complete.legs.clone();
    for leg in &mut actual {
        leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
    }
    let provisional = intent
        .clone()
        .bind_provisional_artifacts(actual.clone())
        .unwrap();
    provisional.validate_provisional().unwrap();
    assert!(
        provisional.validate().is_err(),
        "proof completion is not availability certification"
    );
    assert!(intent.clone().bind_provisional_artifacts(vec![]).is_err());
    for field in 0..2 {
        let mut missing = actual.clone();
        if field == 0 {
            missing[0].payload_digest = Hash::prehashed([0; Hash::LENGTH]);
        } else {
            missing[0].delta_digest = Hash::prehashed([0; Hash::LENGTH]);
        }
        assert!(
            intent.clone().bind_provisional_artifacts(missing).is_err(),
            "missing real artifact cannot produce a provisional manifest"
        );
    }
    let mut foreign = actual.clone();
    foreign[0].asset_binding_commitment = hash(231);
    assert!(
        intent.clone().bind_provisional_artifacts(foreign).is_err(),
        "cross-intent artifacts rejected"
    );
    assert!(
        intent.bind_provisional_artifacts(complete.legs).is_err(),
        "new preparation cannot import unverified final availability"
    );
}

#[test]
fn proof_intent_constructor_derives_commitments_without_a_complete_manifest() {
    let original = manifest(2).proof_intent();
    let constructed = PrivateSettlementProofIntentV1::new(
        original.network_id,
        original.authority_context_height,
        original.expiry_height,
        original.sponsor.clone(),
        None,
        original.public_fee_intent.clone(),
        original.reimbursement_terms_commitment,
        original.reimbursement_leg_ordinal,
        original.legs.clone(),
    )
    .unwrap();
    assert_eq!(constructed, original);
    assert!(
        PrivateSettlementProofIntentV1::new(
            original.network_id,
            original.expiry_height,
            original.expiry_height,
            original.sponsor.clone(),
            None,
            original.public_fee_intent.clone(),
            original.reimbursement_terms_commitment,
            original.reimbursement_leg_ordinal,
            original.legs.clone()
        )
        .is_err()
    );

    // The producer binds the carried policy to the sponsor (`specs/account_id_commitment.md`
    // section 5.1): a single-key sponsor with a policy, a multisig sponsor without its policy
    // and a multisig sponsor with another policy are refused before any bundle ID is derived.
    let members: Vec<_> = (0xB1..=0xB2_u8)
        .map(|seed| {
            let keypair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            MultisigMember::new(keypair.public_key().clone(), 1).expect("sponsor member")
        })
        .collect();
    let policy = MultisigPolicy::new(2, members.clone()).expect("sponsor policy");
    let forged = MultisigPolicy::new(1, members[..1].to_vec()).expect("forged policy");
    let multisig = AccountId::new_multisig(policy.clone());
    let construct = |sponsor: &AccountId, sponsor_policy: Option<&MultisigPolicy>| {
        PrivateSettlementProofIntentV1::new(
            original.network_id,
            original.authority_context_height,
            original.expiry_height,
            sponsor.clone(),
            sponsor_policy.cloned(),
            original.public_fee_intent.clone(),
            original.reimbursement_terms_commitment,
            original.reimbursement_leg_ordinal,
            original.legs.clone(),
        )
    };
    for (sponsor, sponsor_policy) in [
        (original.sponsor(), Some(&policy)),
        (&multisig, None),
        (&multisig, Some(&forged)),
    ] {
        assert_eq!(
            construct(sponsor, sponsor_policy),
            Err(PrivateSettlementValidationError::SponsorWitness)
        );
    }
    let bound = construct(&multisig, Some(&policy)).expect("bound multisig sponsor");
    assert_eq!(bound.sponsor(), &multisig);
    assert_eq!(bound.sponsor_policy(), Ok(Some(&policy)));
}

#[test]
fn preproof_reimbursement_projection_matches_exact_existing_plaintext_commitment() {
    let (_, plaintext) = audit_plaintext_fixture();
    let direct = |amount, salt| {
        private_settlement_reimbursement_terms_commitment_v1(
            plaintext.network_id,
            plaintext.leg_ordinal,
            plaintext.route,
            &plaintext.sponsor,
            &plaintext.asset_definition_id,
            amount,
            plaintext.fee_intent_digest,
            plaintext.settlement_expiry_height,
            salt,
        )
        .unwrap()
    };
    let expected = plaintext.reimbursement_terms_commitment().unwrap();
    // The retained canonical projection remains the independent byte/layout oracle.
    assert_eq!(
        expected,
        canonical_hash(
            REIMBURSEMENT_TERMS_COMMITMENT_DOMAIN_V1,
            &reimbursement_terms_material(
                &plaintext,
                PRIVATE_SETTLEMENT_SUCCESS_FEE_BEARING_CARRIERS_V1,
            )
        )
        .unwrap()
    );
    assert_eq!(
        direct(
            plaintext.sponsor_reimbursement_amount,
            plaintext.reimbursement_terms_salt
        ),
        expected
    );
    assert_ne!(
        direct(
            plaintext.sponsor_reimbursement_amount + 1,
            plaintext.reimbursement_terms_salt
        ),
        expected
    );
    let mut salt = plaintext.reimbursement_terms_salt;
    salt[0] ^= 1;
    assert_ne!(
        direct(plaintext.sponsor_reimbursement_amount, salt),
        expected
    );
}

#[test]
fn preproof_authorization_constructors_match_the_complete_plaintext_projection() {
    let (_, plaintext) = audit_plaintext_fixture();
    let nullifiers = plaintext
        .payer_authorization
        .body
        .inputs
        .iter()
        .map(|input| input.nullifier)
        .collect::<Vec<_>>();
    let payer = PrivateSettlementAuditPayerAuthorizationBodyV1::from_openings(
        plaintext.network_id,
        plaintext.bundle_id,
        plaintext.leg_ordinal,
        plaintext.route,
        &plaintext.payer,
        plaintext.settlement_expiry_height,
        &plaintext.inputs,
        &nullifiers,
    )
    .unwrap();
    assert_eq!(
        payer,
        plaintext.payer_authorization_body(&nullifiers).unwrap()
    );
    assert_eq!(payer, plaintext.payer_authorization.body);
    assert!(
        PrivateSettlementAuditPayerAuthorizationBodyV1::from_openings(
            plaintext.network_id,
            plaintext.bundle_id,
            plaintext.leg_ordinal,
            plaintext.route,
            &plaintext.payer,
            plaintext.settlement_expiry_height,
            &plaintext.inputs,
            &nullifiers[..1]
        )
        .is_err()
    );
    for (index, output) in plaintext.outputs.iter().enumerate() {
        let body = PrivateSettlementAuditViewKeyAuthorizationBodyV1::from_output(
            plaintext.network_id,
            plaintext.bundle_id,
            plaintext.leg_ordinal,
            plaintext.route,
            plaintext.settlement_expiry_height,
            &plaintext.recipient,
            &plaintext.payer,
            &plaintext.sponsor,
            index,
            output.recipient_view_key.clone(),
            &output.note,
        )
        .unwrap();
        assert_eq!(
            body,
            plaintext.output_view_key_authorization_body(index).unwrap()
        );
        assert_eq!(body, output.view_key_authorization.body);
    }
    let output = &plaintext.outputs[0];
    assert!(
        PrivateSettlementAuditViewKeyAuthorizationBodyV1::from_output(
            plaintext.network_id,
            plaintext.bundle_id,
            plaintext.leg_ordinal,
            plaintext.route,
            plaintext.settlement_expiry_height,
            &plaintext.recipient,
            &plaintext.payer,
            &plaintext.sponsor,
            3,
            output.recipient_view_key.clone(),
            &output.note
        )
        .is_err()
    );
}

#[test]
fn preproof_fee_projection_uses_the_original_canonical_commitment() {
    let manifest = manifest(3);
    let expected =
        canonical_hash(FEE_INTENT_DIGEST_DOMAIN_V1, &manifest.public_fee_intent).unwrap();
    assert_eq!(
        PrivateSettlementProofIntentV1::fee_intent_digest(&manifest.public_fee_intent).unwrap(),
        expected
    );
    assert_eq!(
        manifest
            .proof_intent()
            .computed_fee_intent_digest()
            .unwrap(),
        expected
    );
}

#[test]
fn original_preparation_outputs_defer_only_native_derived_fields() {
    let (manifest, mut plaintext) = audit_plaintext_fixture();
    let intent = manifest.proof_intent();
    let original_commitment = plaintext.commitment().unwrap();
    plaintext.validate_against_proof_intent(&intent).unwrap();
    for output in &mut plaintext.outputs {
        output.note.commitment = PrivacyCommitmentV1::new([0; 32]);
        output.note.memo_digest = [0; 32];
    }
    plaintext
        .validate_preparation_against_proof_intent(&intent)
        .unwrap();
    assert_eq!(
        plaintext.commitment().unwrap(),
        original_commitment,
        "original private terms must not depend on fields native preparation will derive"
    );
    assert!(plaintext.validate_against_proof_intent(&intent).is_err());
    assert!(
        plaintext.validate().is_err(),
        "final plaintext still requires actual derived outputs"
    );
    let frame = norito::encode_canonical(&plaintext).unwrap();
    let reopened: PrivateSettlementAuditPlaintextV1 = norito::decode_canonical(&frame).unwrap();
    assert_eq!(reopened, plaintext);
    reopened
        .validate_preparation_against_proof_intent(&intent)
        .unwrap();
}

#[test]
fn original_preparation_rejects_changed_authorized_fields_and_malformed_openings() {
    let (manifest, mut plaintext) = audit_plaintext_fixture();
    let intent = manifest.proof_intent();
    for output in &mut plaintext.outputs {
        output.note.commitment = PrivacyCommitmentV1::new([0; 32]);
        output.note.memo_digest = [0; 32];
    }
    for mutation in 0..9 {
        let mut changed = plaintext.clone();
        match mutation {
            0 => changed.outputs[0].recipient_view_key.ml_kem_768[0] ^= 1,
            1 => changed.outputs[0].note.spending_authority[0] ^= 1,
            2 => changed.outputs[0].note.active = false,
            3 => changed.outputs[0].note.rho = [0; 32],
            4 => changed.outputs[0].note.blinding = [0; 32],
            5 => changed.outputs[0].note.value += 1,
            6 => changed.inputs[0].commitment = PrivacyCommitmentV1::new([0; 32]),
            7 => changed.outputs.pop().map(|_| ()).unwrap(),
            8 => changed.network_id = network(91),
            _ => unreachable!(),
        }
        assert!(
            changed
                .validate_preparation_against_proof_intent(&intent)
                .is_err(),
            "mutation {mutation}"
        );
    }
}

/// Replace a manifest's sponsor and carried policy together, as a decoded manifest may carry any
/// pair. Only this module can: elsewhere the pair is set by [`AtomicPrivateSettlementV1::new`],
/// and no public setter replaces it (`specs/account_id_commitment.md` section 6.2).
fn replace_sponsor(
    manifest: &mut AtomicPrivateSettlementV1,
    sponsor: AccountId,
    sponsor_policy: Option<MultisigPolicy>,
) {
    manifest.sponsor = sponsor;
    manifest.sponsor_policy = sponsor_policy;
}

#[test]
fn sponsor_policy_and_validate_sponsor_follow_the_sponsor_controller() {
    let mut settlement = manifest(2);
    assert_eq!(settlement.sponsor_policy(), Ok(None));
    assert_eq!(settlement.validate_sponsor(), Ok(()));
    let material = settlement.bundle_id_material();
    assert_eq!(material.sponsor_policy(), Ok(None));
    assert_eq!(material.validate_sponsor(), Ok(()));

    let members: Vec<_> =
        (1..=u8::try_from(crate::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1 + 1).unwrap())
            .map(|seed| {
                let keypair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
                MultisigMember::new(keypair.public_key().clone(), 1).expect("sponsor member")
            })
            .collect();
    let within = MultisigPolicy::new(2, members.clone()).expect("sponsor policy");
    let single = settlement.sponsor.clone();

    let protocol = AccountId::protocol(
        crate::account::protocol_domains::test_only::PROTOCOL_ACCOUNT,
        &[b"sponsor"],
    );
    replace_sponsor(&mut settlement, protocol, None);
    assert_eq!(
        settlement.sponsor_policy(),
        Err(SignerPolicyError::ProtocolAccount)
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );

    // A single-key sponsor carrying a policy is refused before its geometry is read.
    replace_sponsor(&mut settlement, single.clone(), Some(within.clone()));
    assert_eq!(
        settlement.sponsor_policy(),
        Err(SignerPolicyError::PolicyPresence(single.class()))
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );

    // A multisig sponsor without its policy, or with another policy.
    let multisig = AccountId::new_multisig(within.clone());
    replace_sponsor(&mut settlement, multisig.clone(), None);
    assert_eq!(
        settlement.sponsor_policy(),
        Err(SignerPolicyError::PolicyPresence(multisig.class()))
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );
    let forged = MultisigPolicy::new(1, members[..1].to_vec()).expect("forged policy");
    replace_sponsor(&mut settlement, multisig.clone(), Some(forged));
    assert_eq!(
        settlement.sponsor_policy(),
        Err(SignerPolicyError::PolicyMismatch)
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );
    // `new` is the only public way to set the sponsor, and it sets the policy with it: a
    // manifest rebuilt for the multisig sponsor with the single-key sponsor's (absent) policy is
    // refused like a decoded one.
    let stale = AtomicPrivateSettlementV1::new(
        settlement.version,
        settlement.network_id,
        settlement.bundle_id,
        settlement.authority_context_height,
        settlement.expiry_height,
        multisig.clone(),
        None,
        settlement.public_fee_intent.clone(),
        settlement.fee_intent_digest,
        settlement.reimbursement_terms_commitment,
        settlement.reimbursement_leg_ordinal,
        settlement.legs.clone(),
    );
    assert_eq!(stale.sponsor(), &multisig);
    assert_eq!(
        stale.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );

    replace_sponsor(&mut settlement, multisig.clone(), Some(within.clone()));
    assert_eq!(settlement.sponsor(), &multisig);
    assert_eq!(settlement.sponsor_policy(), Ok(Some(&within)));
    assert_eq!(settlement.validate_sponsor(), Ok(()));
    let material = settlement.bundle_id_material();
    assert_eq!(material.sponsor_policy(), Ok(Some(&within)));
    assert_eq!(material.validate_sponsor(), Ok(()));

    let beyond = MultisigPolicy::new(
        u16::try_from(crate::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1 + 1).unwrap(),
        members,
    )
    .expect("sponsor policy");
    replace_sponsor(
        &mut settlement,
        AccountId::new_multisig(beyond.clone()),
        Some(beyond.clone()),
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorQuorum)
    );
    assert_eq!(
        settlement.bundle_id_material().validate_sponsor(),
        validate_private_settlement_sponsor_v1(&settlement.sponsor, Some(&beyond))
    );
    // The same over-quorum policy, carried for another sponsor, is refused by its
    // binding and never reaches the quorum check.
    replace_sponsor(
        &mut settlement,
        AccountId::new_multisig(within),
        Some(beyond),
    );
    assert_eq!(
        settlement.validate_sponsor(),
        Err(PrivateSettlementValidityErrorV1::SponsorWitness)
    );
}

#[test]
fn sponsor_policy_follows_the_sponsor_in_codec_json_and_bundle_id() {
    #[derive(Encode)]
    struct ExpectedManifestLayout {
        version: u8,
        network_id: NetworkId,
        bundle_id: Hash,
        authority_context_height: u64,
        expiry_height: u64,
        sponsor: AccountId,
        sponsor_policy: Option<MultisigPolicy>,
        public_fee_intent: FeePaymentIntent,
        fee_intent_digest: Hash,
        reimbursement_terms_commitment: Hash,
        reimbursement_leg_ordinal: u8,
        legs: Vec<PrivateSettlementLegCommitmentV1>,
    }
    #[derive(Encode)]
    struct ExpectedMaterialLayout {
        network_id: NetworkId,
        authority_context_height: u64,
        expiry_height: u64,
        sponsor: AccountId,
        sponsor_policy: Option<MultisigPolicy>,
        fee_intent_digest: Hash,
        reimbursement_terms_commitment: Hash,
        reimbursement_leg_ordinal: u8,
        legs: Vec<PrivateSettlementBundleLegMaterialV1>,
    }

    let mut settlement = manifest(2);
    let single_bundle_id = settlement.bundle_id;
    let signers: Vec<_> = (0xA1..=0xA2_u8)
        .map(|seed| {
            let keypair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            MultisigMember::new(keypair.public_key().clone(), 1).expect("sponsor member")
        })
        .collect();
    let policy = MultisigPolicy::new(2, signers).expect("sponsor policy");
    for sponsor_policy in [None, Some(policy.clone())] {
        if let Some(policy) = &sponsor_policy {
            replace_sponsor(
                &mut settlement,
                AccountId::new_multisig(policy.clone()),
                Some(policy.clone()),
            );
        }
        settlement.bundle_id = settlement.computed_bundle_id().expect("bundle id");
        let expected = ExpectedManifestLayout {
            version: settlement.version,
            network_id: settlement.network_id,
            bundle_id: settlement.bundle_id,
            authority_context_height: settlement.authority_context_height,
            expiry_height: settlement.expiry_height,
            sponsor: settlement.sponsor.clone(),
            sponsor_policy: sponsor_policy.clone(),
            public_fee_intent: settlement.public_fee_intent.clone(),
            fee_intent_digest: settlement.fee_intent_digest,
            reimbursement_terms_commitment: settlement.reimbursement_terms_commitment,
            reimbursement_leg_ordinal: settlement.reimbursement_leg_ordinal,
            legs: settlement.legs.clone(),
        };
        // Field position: the bare payload equals the expected field sequence.
        assert_eq!(
            norito::codec::Encode::encode(&settlement),
            norito::codec::Encode::encode(&expected)
        );
        let encoded = norito::encode_canonical(&settlement).expect("manifest encodes");
        let decoded = norito::decode_canonical::<AtomicPrivateSettlementV1>(&encoded)
            .expect("manifest decodes");
        assert_eq!(decoded, settlement);
        assert_eq!(decoded.sponsor_policy(), Ok(sponsor_policy.as_ref()));

        let material = settlement.bundle_id_material();
        let expected_material = ExpectedMaterialLayout {
            network_id: material.network_id,
            authority_context_height: material.authority_context_height,
            expiry_height: material.expiry_height,
            sponsor: material.sponsor.clone(),
            sponsor_policy: sponsor_policy.clone(),
            fee_intent_digest: material.fee_intent_digest,
            reimbursement_terms_commitment: material.reimbursement_terms_commitment,
            reimbursement_leg_ordinal: material.reimbursement_leg_ordinal,
            legs: material.legs.clone(),
        };
        assert_eq!(
            norito::codec::Encode::encode(&material),
            norito::codec::Encode::encode(&expected_material)
        );

        // JSON always names the field (null for a single-key sponsor) and refuses
        // its omission.
        let value = norito::json::to_value(&settlement).expect("manifest JSON encodes");
        assert!(value.get("sponsor_policy").is_some());
        assert_eq!(
            value.get("sponsor_policy") == Some(&norito::json::Value::Null),
            sponsor_policy.is_none()
        );
        let decoded = norito::json::from_value::<AtomicPrivateSettlementV1>(value.clone())
            .expect("manifest JSON decodes");
        assert_eq!(decoded, settlement);
        let mut omitted = value;
        omitted
            .as_object_mut()
            .expect("manifest is a JSON object")
            .remove("sponsor_policy");
        let error = norito::json::from_value::<AtomicPrivateSettlementV1>(omitted)
            .expect_err("omitted sponsor policy must reject");
        assert!(error.to_string().contains("missing field `sponsor_policy`"));
    }
    // The bundle ID covers the carried policy.
    assert_ne!(settlement.bundle_id, single_bundle_id);
    let mut unbound = settlement.clone();
    let sponsor = unbound.sponsor.clone();
    replace_sponsor(&mut unbound, sponsor, None);
    assert_ne!(
        unbound.computed_bundle_id().expect("bundle id"),
        settlement.bundle_id
    );
}

#[test]
fn audit_authorizations_name_the_policy_of_their_account() {
    let signing = KeyPair::from_seed(vec![0xC1; 32], Algorithm::Ed25519);
    let mut payer = placeholder_payer_authorization(&signing);
    let mut view_key = placeholder_view_key_authorization(&signing);
    assert_eq!(payer.account_policy(), Ok(None));
    assert_eq!(view_key.account_policy(), Ok(None));
    assert_eq!(
        payer
            .body
            .payer
            .bind_signer_key(&payer.signatures[0].signer),
        Ok(signing.public_key())
    );

    let second = KeyPair::from_seed(vec![0xC2; 32], Algorithm::Ed25519);
    let policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(signing.public_key().clone(), 1).expect("member"),
            MultisigMember::new(second.public_key().clone(), 1).expect("member"),
        ],
    )
    .expect("policy");
    // A single-key account carrying a policy.
    let single = payer.body.payer.clone();
    let carrying = PrivateSettlementAuditPayerAuthorizationV1::new(
        payer.body.clone(),
        payer.signatures.clone(),
        Some(policy.clone()),
    );
    assert_eq!(
        carrying.account_policy(),
        Err(SignerPolicyError::PolicyPresence(single.class()))
    );
    let carrying = PrivateSettlementAuditViewKeyAuthorizationV1::new(
        view_key.body.clone(),
        view_key.signatures.clone(),
        Some(policy.clone()),
    );
    assert_eq!(
        carrying.account_policy(),
        Err(SignerPolicyError::PolicyPresence(single.class()))
    );

    let protocol = AccountId::protocol(
        crate::account::protocol_domains::test_only::PROTOCOL_ACCOUNT,
        &[b"audit"],
    );
    payer.body.payer = protocol.clone();
    view_key.body.authorized_account = protocol;
    assert_eq!(
        payer.account_policy(),
        Err(SignerPolicyError::ProtocolAccount)
    );
    assert_eq!(
        view_key.account_policy(),
        Err(SignerPolicyError::ProtocolAccount)
    );

    // Multisig accounts: no policy, another policy, then their own.
    let multisig = AccountId::new_multisig(policy.clone());
    let forged = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(second.public_key().clone(), 1).expect("member")],
    )
    .expect("forged policy");
    payer.body.payer = multisig.clone();
    view_key.body.authorized_account = multisig.clone();
    for (carried, expected) in [
        (
            None,
            Err(SignerPolicyError::PolicyPresence(multisig.class())),
        ),
        (Some(forged), Err(SignerPolicyError::PolicyMismatch)),
        (Some(policy.clone()), Ok(Some(&policy))),
    ] {
        let payer = PrivateSettlementAuditPayerAuthorizationV1::new(
            payer.body.clone(),
            payer.signatures.clone(),
            carried.clone(),
        );
        let view_key = PrivateSettlementAuditViewKeyAuthorizationV1::new(
            view_key.body.clone(),
            view_key.signatures.clone(),
            carried,
        );
        assert_eq!(payer.account_policy(), expected);
        assert_eq!(view_key.account_policy(), expected);
    }
}

#[test]
fn audit_authorizations_carry_the_policy_after_their_signatures() {
    #[derive(Encode)]
    struct ExpectedPayerLayout {
        body: PrivateSettlementAuditPayerAuthorizationBodyV1,
        signatures: Vec<PrivateSettlementAuditPayerSignatureV1>,
        account_policy: Option<MultisigPolicy>,
    }
    #[derive(Encode)]
    struct ExpectedViewKeyLayout {
        body: PrivateSettlementAuditViewKeyAuthorizationBodyV1,
        signatures: Vec<PrivateSettlementAuditViewKeySignatureV1>,
        account_policy: Option<MultisigPolicy>,
    }

    let signing = KeyPair::from_seed(vec![0xC3; 32], Algorithm::Ed25519);
    let second = KeyPair::from_seed(vec![0xC4; 32], Algorithm::Ed25519);
    let policy = MultisigPolicy::new(
        1,
        vec![
            MultisigMember::new(signing.public_key().clone(), 1).expect("member"),
            MultisigMember::new(second.public_key().clone(), 1).expect("member"),
        ],
    )
    .expect("policy");
    let payer = placeholder_payer_authorization(&signing);
    let view_key = placeholder_view_key_authorization(&signing);
    for account_policy in [None, Some(policy)] {
        let payer = PrivateSettlementAuditPayerAuthorizationV1::new(
            payer.body.clone(),
            payer.signatures.clone(),
            account_policy.clone(),
        );
        assert_eq!(
            norito::codec::Encode::encode(&payer),
            norito::codec::Encode::encode(&ExpectedPayerLayout {
                body: payer.body.clone(),
                signatures: payer.signatures.clone(),
                account_policy: account_policy.clone(),
            })
        );
        let encoded = norito::encode_canonical(&payer).expect("payer authorization encodes");
        assert_eq!(
            norito::decode_canonical::<PrivateSettlementAuditPayerAuthorizationV1>(&encoded)
                .expect("payer authorization decodes"),
            payer
        );
        let value = norito::json::to_value(&payer).expect("payer authorization JSON");
        assert_eq!(
            norito::json::from_value::<PrivateSettlementAuditPayerAuthorizationV1>(value.clone())
                .expect("payer authorization JSON decodes"),
            payer
        );
        let mut omitted = value;
        omitted
            .as_object_mut()
            .expect("payer authorization is a JSON object")
            .remove("account_policy");
        let error = norito::json::from_value::<PrivateSettlementAuditPayerAuthorizationV1>(omitted)
            .expect_err("omitted account policy must reject");
        assert!(error.to_string().contains("missing field `account_policy`"));

        let view_key = PrivateSettlementAuditViewKeyAuthorizationV1::new(
            view_key.body.clone(),
            view_key.signatures.clone(),
            account_policy.clone(),
        );
        assert_eq!(
            norito::codec::Encode::encode(&view_key),
            norito::codec::Encode::encode(&ExpectedViewKeyLayout {
                body: view_key.body.clone(),
                signatures: view_key.signatures.clone(),
                account_policy,
            })
        );
        let encoded = norito::encode_canonical(&view_key).expect("view-key authorization encodes");
        assert_eq!(
            norito::decode_canonical::<PrivateSettlementAuditViewKeyAuthorizationV1>(&encoded)
                .expect("view-key authorization decodes"),
            view_key
        );
        let value = norito::json::to_value(&view_key).expect("view-key authorization JSON");
        let mut omitted = value;
        omitted
            .as_object_mut()
            .expect("view-key authorization is a JSON object")
            .remove("account_policy");
        let error =
            norito::json::from_value::<PrivateSettlementAuditViewKeyAuthorizationV1>(omitted)
                .expect_err("omitted account policy must reject");
        assert!(error.to_string().contains("missing field `account_policy`"));
    }
}

#[test]
fn anchor_window_admits_retained_epochs_up_to_the_bound_behind_the_head() {
    use super::{
        PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 as W,
        private_settlement_anchor_in_window_v1 as in_window,
    };
    assert!(in_window(1, 1), "the head itself anchors");
    assert!(
        in_window(W + 1, 1),
        "an anchor exactly W epochs behind is admitted"
    );
    assert!(
        !in_window(W + 2, 1),
        "an anchor W + 1 epochs behind is stale"
    );
    assert!(
        !in_window(5, 6),
        "an anchor ahead of the head does not exist yet"
    );
    assert!(!in_window(5, 0), "epoch zero is never a pool root");
    assert!(in_window(u64::MAX, u64::MAX - W));
    assert!(!in_window(u64::MAX, u64::MAX - W - 1));
}

#[path = "tests/account_ticket.rs"]
mod account_ticket;

#[test]
fn public_padding_records_require_the_original_restricted_opening_and_distinct_wires() {
    use crate::isi::{
        InstructionBox,
        private_settlement::{
            ActivatePaddedPrivateSettlementPoolV1 as Activate,
            RotatePaddedPrivateSettlementPoolPolicyV1 as Rotate,
        },
    };
    let (policy, mapping, _) = pool_governance_fixture();
    let mut record = PrivateSettlementPaddedPoolGovernanceV1::new(mapping, &policy).unwrap();
    assert_eq!(
        format!("{record:?}"),
        "PrivateSettlementPaddedPoolGovernanceV1(<restricted>)"
    );
    let bytes = norito::encode_canonical(&record).unwrap();
    assert_eq!(
        norito::decode_canonical::<PrivateSettlementPaddedPoolGovernanceV1>(&bytes).unwrap(),
        record
    );
    let commitments = vec![PrivacyCommitmentV1::new([41; 32])];
    let activation = Activate::from_restricted(&record, &policy, commitments.clone()).unwrap();
    assert_eq!(activation.capsule_padding, policy.body.capsule_padding);
    let registry = crate::isi::registry::default();
    assert!(registry.is_tolerant(Activate::WIRE_ID));
    assert!(registry.is_tolerant(Rotate::WIRE_ID));
    let boxed = InstructionBox::from(activation.clone());
    let wire = norito::encode_canonical(&boxed).unwrap();
    let restored = norito::decode_canonical::<InstructionBox>(&wire).unwrap();
    assert_eq!(
        restored.as_any().downcast_ref::<Activate>(),
        Some(&activation)
    );

    let mut body = policy.body.clone();
    body.revision += 1;
    body.key_epoch += 1;
    body.capsule_padding = if record.capsule_padding == PrivateSettlementCapsulePaddingV1::KiB256 {
        PrivateSettlementCapsulePaddingV1::KiB4
    } else {
        PrivateSettlementCapsulePaddingV1::KiB256
    };
    let replacement = PrivateSettlementAuditPolicyV1::new(body).unwrap();
    let original = &record.governance.body;
    let next = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        original.route,
        original.pool_id,
        original.asset_definition_id.clone(),
        original.asset_binding_salt,
        &replacement,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: 2,
            activation_height: 20,
            retirement_height: Some(400),
        },
    )
    .unwrap();
    let next = PrivateSettlementPaddedPoolGovernanceV1::new(next, &replacement).unwrap();
    let previous = record.governance.governance_digest;
    let rotation = Rotate::from_restricted(previous, &next, &replacement).unwrap();
    assert_eq!(rotation.capsule_padding, replacement.body.capsule_padding);
    let wire = norito::encode_canonical(&InstructionBox::from(rotation.clone())).unwrap();
    let restored = norito::decode_canonical::<InstructionBox>(&wire).unwrap();
    assert_eq!(restored.as_any().downcast_ref::<Rotate>(), Some(&rotation));

    record.capsule_padding = next.capsule_padding;
    assert_eq!(
        record.validate(&policy),
        Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
    );
    assert!(Activate::from_restricted(&record, &policy, commitments).is_err());
    assert!(Rotate::from_restricted(previous, &next, &policy).is_err());
}
