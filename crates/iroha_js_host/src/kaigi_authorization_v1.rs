//! Native construction of the final context-bound Kaigi authorization proof.

use iroha_core_zk::kaigi_client_v1::{
    KaigiAuthorizationStateV1, KaigiClientErrorV1, kaigi_authorization_commitment_v1,
    kaigi_authorization_context_v1, prove_kaigi_authorization_artifacts_v1,
};
use iroha_crypto::Hash;
use iroha_data_model::kaigi::{KaigiId, KaigiRecord, scalar::KaigiAuthorizationScalarV1};
use iroha_model_base::domain::DomainId;
use iroha_model_base::name::Name;
use kaigi_zk::authorization_v1::{
    KaigiAuthorizationActionV1, KaigiAuthorizationContextV1, KaigiAuthorizationWitnessV1,
    compute_authorization_v1,
};
use napi::{
    Env,
    bindgen_prelude::{BigInt, Buffer, Uint8Array, Uint8ArraySlice},
};
use napi_derive::napi;
use std::str::FromStr as _;

use super::kaigi_proof_v1::{
    KaigiCodeV1, client_error, consume_blinding, invalid, invalid_argument,
};

/// Exact field outputs and canonical proof for one Kaigi authorization action.
#[napi(object)]
pub struct JsKaigiAuthorizationProofV1 {
    /// Canonical raw Pasta Fp commitment, without Iroha hash-marker mutation.
    pub commitment: Buffer,
    /// Canonical raw Pasta Fp action nullifier.
    pub nullifier: Buffer,
    /// Canonical raw Pasta Fp authorization binding the action and pre-state.
    pub authorization: Buffer,
    /// Exact pre-state digest for the instruction, derived per subject for membership.
    pub pre_roster_root: Buffer,
    /// Canonical Norito `OpenVerifyEnvelope` for the final V1 circuit.
    pub proof: Buffer,
}

/// Decode exact native identities and sequence values for the typed N-API context.
#[allow(clippy::too_many_arguments)] // Fixed context fields mirror the typed N-API boundary.
pub fn parse_context(
    network: &[u8],
    domain: &str,
    call_name: &str,
    host: &str,
    subject: &str,
    sequence: &BigInt,
    action: &str,
    pre_state: &[u8],
) -> napi::Result<KaigiAuthorizationContextV1, KaigiCodeV1> {
    let network = super::parse_transaction_network_id_bytes(network).map_err(invalid_argument)?;
    let domain_id = DomainId::parse_fully_qualified(domain).map_err(invalid)?;
    let name = Name::from_str(call_name).map_err(invalid)?;
    if domain_id.to_string() != domain || name.as_ref() != call_name {
        return Err(invalid(
            "callId must use canonical domain and call-name text",
        ));
    }
    if host.trim() != host || subject.trim() != subject {
        return Err(invalid(
            "account identities must not contain surrounding whitespace",
        ));
    }
    let _chain_guard =
        super::scoped_chain_discriminant_for_literal(host).map_err(invalid_argument)?;
    let host = super::parse_account_id(host, "Kaigi host").map_err(invalid_argument)?;
    let subject = super::parse_account_id(subject, "Kaigi subject").map_err(invalid_argument)?;
    let (negative, sequence, lossless) = sequence.get_u64();
    if negative || !lossless {
        return Err(invalid(
            "participationSequence must be an exact unsigned 64-bit bigint",
        ));
    }
    let state = match action {
        "join" if pre_state.is_empty() => KaigiAuthorizationStateV1::Join,
        "join" => return Err(invalid("join takes no roster root or live commitment")),
        "leave" => {
            let bytes = pre_state
                .try_into()
                .map_err(|_| invalid("activeCommitment must contain 32 bytes"))?;
            KaigiAuthorizationStateV1::Leave(
                KaigiAuthorizationScalarV1::from_le_bytes(bytes).ok_or_else(|| {
                    invalid("activeCommitment must contain canonical Pasta Fp bytes")
                })?,
            )
        }
        "hostCreate" | "hostEnd" => {
            let root = Hash::from_marked_bytes(
                pre_state
                    .try_into()
                    .map_err(|_| invalid("preRosterRoot must contain exactly 32 bytes"))?,
            )
            .ok_or_else(|| invalid("preRosterRoot must be a marked Iroha hash"))?;
            if action == "hostCreate" {
                if root != KaigiRecord::compute_roster_root(&[]) {
                    return Err(invalid("hostCreate requires the empty roster root"));
                }
                KaigiAuthorizationStateV1::HostCreate
            } else {
                KaigiAuthorizationStateV1::HostEnd(root)
            }
        }
        _ => return Err(invalid("unknown Kaigi authorization action")),
    };
    kaigi_authorization_context_v1(
        network,
        &KaigiId::new(domain_id, name),
        &host,
        &subject,
        sequence,
        state,
    )
    .map_err(client_error)
}

/// Refuse an opening that differs from the commitment the call already stores.
fn require_stored_opening(
    context: &KaigiAuthorizationContextV1,
    witness: &KaigiAuthorizationWitnessV1,
    name: &'static str,
    stored: &[u8],
) -> napi::Result<(), KaigiCodeV1> {
    let opened = kaigi_authorization_commitment_v1(context, witness).map_err(client_error)?;
    if opened.as_bytes().as_slice() != stored {
        return Err(client_error(KaigiClientErrorV1::BlindingMismatch(name)));
    }
    Ok(())
}

fn produce(
    context: KaigiAuthorizationContextV1,
    witness: KaigiAuthorizationWitnessV1,
) -> napi::Result<JsKaigiAuthorizationProofV1, KaigiCodeV1> {
    let [_, _, authorization] = compute_authorization_v1(&context, &witness)
        .map_err(invalid)?
        .canonical_bytes();
    let artifacts =
        prove_kaigi_authorization_artifacts_v1(context, witness).map_err(client_error)?;
    Ok(JsKaigiAuthorizationProofV1 {
        commitment: artifacts.commitment.commitment.as_bytes().to_vec().into(),
        nullifier: artifacts.nullifier.digest.as_bytes().to_vec().into(),
        authorization: authorization.to_vec().into(),
        pre_roster_root: artifacts.roster_root.as_ref().to_vec().into(),
        proof: artifacts.proof.into(),
    })
}

/// Consume a nonzero full-field blinding and prove one complete Kaigi V1 action.
///
/// `pre_state` is empty for join, the stored `activeCommitment` for leave, and the root for a
/// host action. `host_commitment` is the commitment that the call stores for its host. Only
/// `hostEnd` takes it; every other action passes it empty. A leave or `hostEnd` whose blinding
/// does not open the stored commitment is refused before any proof work.
///
/// Accepted blinding buffers are cleared before context parsing, including on
/// failure. The native prover consumes the witness and releases its advice buffers.
#[napi(js_name = "buildKaigiAuthorizationProofV1")]
#[allow(clippy::too_many_arguments)] // Keep each final V1 field typed across N-API.
pub fn build_kaigi_authorization_proof_v1(
    env: Env,
    network_id: Uint8Array,
    domain_id: String,
    call_name: String,
    host_id: String,
    subject_id: String,
    participation_sequence: BigInt,
    action: String,
    pre_state: Uint8Array,
    host_commitment: Uint8Array,
    mut blinding: Uint8ArraySlice<'_>,
) -> napi::Result<JsKaigiAuthorizationProofV1, KaigiCodeV1> {
    // Public byte views may share JS backing storage with the consumed view.
    // Snapshot exact-size values without allocating from an untrusted length.
    let network: Result<[u8; 32], _> = network_id.as_ref().try_into();
    let state = snapshot(pre_state.as_ref());
    let host_commitment = snapshot(host_commitment.as_ref());
    let witness = consume_blinding(env, &mut blinding)?;
    let network = network.map_err(|_| invalid("networkId must contain exactly 32 bytes"))?;
    let state =
        state.ok_or_else(|| invalid("Kaigi pre-state must be empty or exactly 32 bytes"))?;
    let host_commitment = host_commitment
        .ok_or_else(|| invalid("hostCommitment must be empty or exactly 32 bytes"))?;
    if host_commitment.is_empty() == (action == "hostEnd") {
        return Err(invalid(
            "only hostEnd takes a hostCommitment, and it needs one",
        ));
    }
    let context = parse_context(
        &network,
        &domain_id,
        &call_name,
        &host_id,
        &subject_id,
        &participation_sequence,
        &action,
        &state,
    )?;
    match context.action {
        KaigiAuthorizationActionV1::Leave => {
            require_stored_opening(&context, &witness, "activeCommitment", &state)?;
        }
        KaigiAuthorizationActionV1::HostEnd => {
            require_stored_opening(&context, &witness, "hostCommitment", &host_commitment)?;
        }
        KaigiAuthorizationActionV1::HostCreate | KaigiAuthorizationActionV1::Join => {}
    }
    produce(context, witness)
}

/// Copy an optional 32-byte value without allocating from an untrusted length.
fn snapshot(bytes: &[u8]) -> Option<Vec<u8>> {
    (bytes.is_empty() || bytes.len() == 32).then(|| bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kaigi_proof_v1::take_witness;
    use iroha_core_zk::{
        ZK_BACKEND_NATIVE_PIPA_R as VK_BACKEND, hash_vk, native_pipa_r::kaigi_verifying_key,
    };
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId, account::AccountId, proof::ProofBox, zk::OpenVerifyEnvelope,
    };
    use kaigi_zk::authorization_v1::{
        KAIGI_AUTHORIZATION_CIRCUIT_ID_V1, KAIGI_AUTHORIZATION_PUBLIC_INPUTS_SCHEMA_V1,
    };

    fn signer_key(seed: u8) -> iroha_crypto::PublicKey {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    }

    fn account(seed: u8) -> AccountId {
        AccountId::new(signer_key(seed))
    }

    fn fixture_context() -> KaigiAuthorizationContextV1 {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([3; 32])));
        let domain = DomainId::try_new("kaigi", "universal").unwrap();
        parse_context(
            network.as_bytes(),
            &domain.to_string(),
            "native-proof",
            &account(1).to_string(),
            &account(2).to_string(),
            &BigInt::from(1_u64),
            "join",
            &[],
        )
        .unwrap()
    }

    #[test]
    fn explicit_host_selects_context_and_rejects_a_subject_from_another_network() {
        use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
        let _outer = ChainDiscriminantGuard::enter(753);
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([3; 32])));
        let mut first = None;
        for prefix in [369, 42] {
            let host = account(1).to_i105_for_discriminant(prefix).unwrap();
            let subject = account(2).to_i105_for_discriminant(prefix).unwrap();
            let parse = |subject: &str| {
                parse_context(
                    network.as_bytes(),
                    "kaigi.universal",
                    "native-proof",
                    &host,
                    subject,
                    &BigInt::from(1_u64),
                    "join",
                    &[],
                )
            };
            let context = parse(&subject).unwrap();
            assert_eq!(chain_discriminant(), 753);
            if let Some(first) = first {
                assert_eq!(context, first);
            } else {
                first = Some(context);
            }
            assert!(parse(&account(2).to_i105_for_discriminant(753).unwrap()).is_err());
            assert_eq!(chain_discriminant(), 753);
        }
    }

    #[test]
    fn witness_consumption_clears_valid_invalid_and_wrong_length_buffers() {
        let mut valid = [0; 32];
        valid[0] = 1;
        let witness = take_witness(&mut valid).unwrap();
        assert_eq!(valid, [0; 32]);
        assert!(!format!("{witness:?}").contains("[1,"));
        for mut invalid in [vec![0; 32], vec![0xff; 32], vec![1; 31], vec![1; 33]] {
            assert!(take_witness(&mut invalid).is_err());
            assert!(invalid.iter().all(|&byte| byte == 0));
        }
    }

    #[test]
    fn a_wrong_opening_is_refused_with_the_shared_code_before_proving() {
        let context = fixture_context();
        let opened = |byte: u8| take_witness(&mut [byte; 32]).unwrap();
        let stored = kaigi_authorization_commitment_v1(&context, &opened(0x11)).unwrap();
        for name in ["activeCommitment", "hostCommitment"] {
            require_stored_opening(&context, &opened(0x11), name, stored.as_bytes()).unwrap();
            for (witness, stored) in [
                (opened(0x12), stored.as_bytes().as_slice()),
                (opened(0x11), &[0; 32][..]),
                (opened(0x11), &[][..]),
            ] {
                let refused = require_stored_opening(&context, &witness, name, stored).unwrap_err();
                assert_eq!(refused.status.as_ref(), "BLINDING_MISMATCH");
                assert!(refused.reason.contains(name));
            }
        }
    }

    #[test]
    fn an_optional_value_is_empty_or_32_bytes() {
        assert_eq!(snapshot(&[]), Some(Vec::new()));
        assert_eq!(snapshot(&[7; 32]), Some(vec![7; 32]));
        for length in [1, 31, 33, 4096] {
            assert_eq!(snapshot(&vec![7; length]), None);
        }
    }

    #[test]
    fn canonical_context_rejects_lossy_sequence_and_wrong_roles_and_binds_all_identities() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};

        let base = fixture_context();
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([3; 32])));
        let domain = DomainId::try_new("kaigi", "universal").unwrap().to_string();
        let host = account(1).to_string();
        let subject = account(2).to_string();
        let context = |sequence: BigInt, action: &str, subject: &str| {
            parse_context(
                network.as_bytes(),
                &domain,
                "native-proof",
                &host,
                subject,
                &sequence,
                action,
                if action == "join" { &[] } else { &[0x35; 32] },
            )
        };
        assert_eq!(
            context(BigInt::from(1_u64), "join", &subject).unwrap(),
            base
        );
        assert!(
            context(
                BigInt {
                    sign_bit: true,
                    words: vec![1]
                },
                "join",
                &subject
            )
            .is_err()
        );
        assert!(
            context(
                BigInt {
                    sign_bit: false,
                    words: vec![0, 1]
                },
                "join",
                &subject
            )
            .is_err()
        );
        assert!(context(BigInt::from(0_u64), "join", &subject).is_err());
        assert!(context(BigInt::from(1_u64), "hostEnd", &host).is_err());
        assert!(context(BigInt::from(1_u64), "join", &host).is_err());
        assert!(context(BigInt::from(0_u64), "hostCreate", &subject).is_err());
        assert!(context(BigInt::from(1_u64), "JOIN", &subject).is_err());
        let maximum = context(BigInt::from(u64::MAX), "leave", &subject).unwrap();
        assert_eq!(maximum.participation_sequence, u64::MAX);
        let other = context(BigInt::from(1_u64), "join", &account(4).to_string()).unwrap();
        assert_ne!(other.subject_id, base.subject_id);
        assert_ne!(other.pre_roster_root, base.pre_roster_root);
        assert_ne!(maximum.pre_roster_root, base.pre_roster_root);
        assert!(
            parse_context(
                network.as_bytes(),
                &domain,
                "native-proof",
                &host,
                &subject,
                &BigInt::from(1_u64),
                "join",
                &[0x35; 32]
            )
            .is_err()
        );
        assert!(
            parse_context(
                network.as_bytes(),
                &domain,
                "native-proof",
                &host,
                &subject,
                &BigInt::from(1_u64),
                "leave",
                &[]
            )
            .is_err()
        );
        let members: Vec<_> = (1..=24)
            .map(|seed| MultisigMember::new(signer_key(seed), 1).unwrap())
            .collect();
        let policy = MultisigPolicy::new(2, members).unwrap();
        let original = AccountId::new_multisig(policy.clone());
        let original_text = original.canonical_i105().unwrap();
        assert_eq!(AccountId::parse_encoded(&original_text).unwrap(), original);
        let original_context = context(BigInt::from(1_u64), "join", &original_text).unwrap();
        let mut changed_members = policy.members().to_vec();
        let last = changed_members.last_mut().unwrap();
        *last = MultisigMember::new(last.public_key().clone(), 2).unwrap();
        let changed = AccountId::new_multisig(MultisigPolicy::new(2, changed_members).unwrap());
        let changed_context = context(
            BigInt::from(1_u64),
            "join",
            &changed.canonical_i105().unwrap(),
        )
        .unwrap();
        assert_ne!(original_context.subject_id, changed_context.subject_id);
        assert!(
            parse_context(
                &[0; 32],
                &domain,
                "native-proof",
                &host,
                &subject,
                &BigInt::from(1_u64),
                "join",
                &[]
            )
            .is_err()
        );
        assert!(
            parse_context(
                network.as_bytes(),
                &domain,
                "native-proof",
                &host,
                &subject,
                &BigInt::from(1_u64),
                "join",
                &[0x35; 31]
            )
            .is_err()
        );
    }

    #[test]
    fn final_native_proof_verifies_and_rejects_mutated_context_owner_and_outputs() {
        let context = fixture_context();
        assert!(std::ptr::eq(
            kaigi_zk::native::NativeRelationV1::Authorization
                .prover()
                .unwrap(),
            kaigi_zk::native::NativeRelationV1::Authorization
                .prover()
                .unwrap()
        ));
        let mut secret = [0x11; 32];
        let artifacts = produce(context, take_witness(&mut secret).unwrap()).unwrap();
        let key = kaigi_verifying_key(kaigi_zk::native::NativeRelationV1::Authorization).unwrap();
        assert_eq!(secret, [0; 32]);
        for output in [
            &artifacts.commitment,
            &artifacts.nullifier,
            &artifacts.authorization,
        ] {
            assert!(
                iroha_data_model::kaigi::scalar::KaigiAuthorizationScalarV1::from_le_bytes(
                    output.as_ref().try_into().unwrap()
                )
                .is_some()
            );
        }
        assert_eq!(artifacts.pre_roster_root.as_ref(), context.pre_roster_root);
        let envelope: OpenVerifyEnvelope =
            norito::decode_canonical(artifacts.proof.as_ref()).unwrap();
        assert_eq!(envelope.circuit_id, KAIGI_AUTHORIZATION_CIRCUIT_ID_V1);
        assert_eq!(
            envelope.public_inputs,
            KAIGI_AUTHORIZATION_PUBLIC_INPUTS_SCHEMA_V1
        );
        assert_eq!(envelope.vk_hash, hash_vk(&key));
        assert!(envelope.aux.is_empty());
        let proof = ProofBox::new(VK_BACKEND.to_owned(), artifacts.proof.as_ref().to_vec());
        assert!(
            iroha_core_zk::verify_backend(VK_BACKEND, &proof, Some(&key))
                .expect("valid authorization proof verification completes")
        );
        for row in 0..kaigi_zk::authorization_v1::KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1 {
            let mut changed = envelope.clone();
            let mut inner: iroha_data_model::zk::NativePipaRProofV1 =
                norito::decode_canonical(&changed.proof_bytes).unwrap();
            assert_eq!(
                inner.public_inputs.len(),
                kaigi_zk::authorization_v1::KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1
            );
            let bytes = &mut inner.public_inputs[row];
            let zero = bytes.iter().all(|byte| *byte == 0);
            bytes.fill(0);
            if zero {
                bytes[0] = 1;
            }
            changed.proof_bytes = norito::encode_canonical(&inner).unwrap();
            let proof = ProofBox::new(
                VK_BACKEND.to_owned(),
                norito::encode_canonical(&changed).unwrap(),
            );
            assert!(
                !iroha_core_zk::verify_backend(VK_BACKEND, &proof, Some(&key))
                    .expect("mutated proof verification completes with a false verdict"),
                "modified row {row}"
            );
        }
    }
}
