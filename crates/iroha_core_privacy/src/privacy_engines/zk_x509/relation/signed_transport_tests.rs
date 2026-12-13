//! Bind the structural maximum native credential to a signed direct transaction.
//! This exercises the engine offline. Consensus activation and release evidence
//! require the separate security, resource and network checks.

use std::{num::NonZeroU32, sync::LazyLock, time::Duration};

use iroha_data_model::{
    account::{MultisigMember, MultisigPolicy},
    isi::privacy::SubmitPrivacyZkX509CertificateV1,
    parameter::{Parameters, system::resource_coherence::maximal_action_transaction_bytes},
    privacy::{
        PrivacyActionRoleSampleV1, PrivacyRuntimeProtocolIdV1, privacy_action_role_samples_v1,
    },
    transaction::{
        Executable, FeePaymentIntent, SignedTransaction, TransactionBuilder,
        signed_attachments::{
            ActionAttachmentRefV1, ActionAuthorityBindingV1, ActionInvocationBindingV1,
            ActionOperationV1, ActionRoleV1, AttachmentKindV1, AttachmentRoleV1, PlannedActionV1,
            PlannedAttachmentV1, SignedAttachmentPlanV1,
        },
    },
};

use super::*;
use crate::privacy_engines::zk_x509::{
    engine::{
        ZkX509EngineErrorV1, prepare_zk_x509_prover_input_v1,
        prove_zk_x509_credential_proof_v1_with_rng, verify_zk_x509_credential_proof_v1,
    },
    profile::ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1,
    projection_air::{
        ZK_X509_PROJECTION_HASH_BUFFER_BYTES_V1, compile_zk_x509_projection_fixed_trace_v1,
    },
};

// Use the same structural profile for the prover context and the borrowed
// admission check. This does not activate a consensus verifier.
static X509_SAMPLE: LazyLock<PrivacyActionRoleSampleV1> = LazyLock::new(|| {
    privacy_action_role_samples_v1()
        .unwrap()
        .into_iter()
        .find(|sample| {
            sample.envelope.protocol_id == PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1
        })
        .expect("X.509 conformance profile")
});

fn materialize(tx: &SignedTransaction) -> (IrohaZkX509StarkP256StatementV1, &[u8], u32) {
    tx.verify_signature().unwrap();
    tx.validate_signed_attachments_v1().unwrap();
    let Executable::Instructions(instructions) = tx.instructions() else {
        panic!("expected a direct transaction")
    };
    let [instruction] = instructions.as_ref() else {
        panic!("expected one X.509 instruction")
    };
    let request = instruction
        .as_any()
        .downcast_ref::<SubmitPrivacyZkX509CertificateV1>()
        .unwrap();
    let attachments = tx.attachments().unwrap();
    let ([action], [proof]) = (attachments.actions(), attachments.occurrences()) else {
        panic!("expected exactly one action and one proof")
    };
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let statement = request
        .materialize_statement_v1(action, tx.ordered_intent_digest_v1().unwrap(), &limits)
        .unwrap();
    assert_eq!(&statement.wallet_account, tx.authority());
    let profile = &X509_SAMPLE.profile;
    let (_, charge) = request
        .validate_materialized_against_profile_v1(
            &statement,
            &proof.bytes,
            profile,
            &profile.protocol_limits,
            &limits,
        )
        .unwrap();
    assert_eq!(
        charge,
        (norito::canonical_frame_len(request).unwrap() + proof.bytes.len()) as u64
    );
    (statement, &proof.bytes, u32::try_from(charge).unwrap())
}

/// Fix every signed field before proving. Only the proof occurrence can change
/// between deriving the ordered intent and signing the completed transaction.
fn maximum_carrier(
    algorithm: Algorithm,
) -> (
    ZkX509ReleaseFixtureV1,
    impl Fn(Vec<u8>, NonZeroU32) -> SignedTransaction,
) {
    let mut fixture =
        build_zk_x509_release_fixture_v1(*X509_SAMPLE.envelope.statement.context(), true)
            .expect("maximum certificate chain, disclosures and signed CRL");
    let keys: Vec<_> = (1..=16_u8)
        .map(|i| KeyPair::from_seed(vec![i; 32], algorithm))
        .collect();
    let policy = MultisigPolicy::new(
        16,
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let mut inputs = fixture.statement.clone();
    inputs.wallet_account = AccountId::new_multisig(policy.clone());
    inputs.context.transaction_intent_digest = PrivacyTransactionIntentDigestV1::new([0; 32]);
    let request = SubmitPrivacyZkX509CertificateV1::new(
        inputs,
        ActionAttachmentRefV1 {
            action_index: 0,
            slot_index: 0,
        },
    );
    let sign = move |bytes, nonce| {
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(PlannedActionV1 {
            operation: ActionOperationV1::NativeInstruction(
                SubmitPrivacyZkX509CertificateV1::WIRE_ID.into(),
            ),
            role: ActionRoleV1::ProofEffect,
            authority: ActionAuthorityBindingV1::TransactionAuthority,
            invocation: ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            },
            public_inputs_digest: request.public_inputs_digest_v1().unwrap(),
            attachments: vec![PlannedAttachmentV1 {
                kind: AttachmentKindV1::Proof,
                role: AttachmentRoleV1::ActionProof,
                bytes,
            }],
        });
        let mut builder = TransactionBuilder::new(
            request.statement.context.network_id,
            request.statement.wallet_account.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([request.clone()]);
        builder.set_creation_time(Duration::from_secs(VALIDATION_TIME));
        builder.set_nonce(nonce);
        builder.set_ttl(Duration::from_secs(60));
        builder
            .with_attachment_plan(plan)
            .unwrap()
            .try_sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key))
            .unwrap()
    };
    // The deterministic fixture's leaf must attest to the actual wallet and
    // ordered intent. The fixed reference wallet's ownership signature is stale.
    fixture.statement = materialize(&sign(vec![1], NonZeroU32::MAX)).0;
    fixture.witness.wallet_ownership_signature_rs =
        ownership_signature_v1(&p256_key(2).unwrap(), &fixture.statement).unwrap();
    (fixture, sign)
}

#[test]
fn maximum_carrier_ownership_binds_the_signed_intent() {
    let (fixture, sign) = maximum_carrier(Algorithm::MlDsa87);
    let witness = zeroize::Zeroizing::new(fixture.witness.encode_v1().unwrap());
    let tx = sign(vec![2; 32], NonZeroU32::MAX);
    let (statement, _, _) = materialize(&tx);
    assert_eq!(statement, fixture.statement);
    let prepare = |input: &IrohaZkX509StarkP256StatementV1| {
        prepare_zk_x509_prover_input_v1(
            input,
            &fixture.authoritative_state,
            VALIDATION_TIME * 1_000,
            &PrivacyConsensusLimitsV1::taira_default(),
            &witness,
        )
    };
    prepare(&statement).expect("the certificate holder authorized this multisig wallet and intent");

    // The same sixteen signers can authorize another transaction, but cannot
    // reuse the holder's authorization for a different ordered intent.
    let changed = sign(vec![2; 32], NonZeroU32::MIN);
    let (changed_statement, _, _) = materialize(&changed);
    assert_ne!(
        changed_statement.context.transaction_intent_digest,
        statement.context.transaction_intent_digest
    );
    assert!(matches!(
        prepare(&changed_statement),
        Err(ZkX509EngineErrorV1::ReferenceRelation(
            ZkX509RelationErrorV1::InvalidWalletOwnership
        ))
    ));
}

#[test]
fn maximum_carrier_ownership_uses_fixed_width_wallet_commitments() {
    // The witness carries the keys. Only the wallet commitment enters the
    // ownership message, even for the largest supported signer encoding.
    let [ml_dsa, ed25519] = [Algorithm::MlDsa87, Algorithm::Ed25519].map(|algorithm| {
        let (fixture, _) = maximum_carrier(algorithm);
        let statement = &fixture.statement;
        let message = derive_ownership_signing_message_v1(statement).unwrap();
        eprintln!(
            "X509_OWNERSHIP algorithm={algorithm} message={} capacity={ZK_X509_PROJECTION_HASH_BUFFER_BYTES_V1}",
            message.len()
        );
        assert!(message.len() <= ZK_X509_PROJECTION_HASH_BUFFER_BYTES_V1);
        compile_zk_x509_projection_fixed_trace_v1(statement)
            .expect("the signed wallet commitment fits the fixed ownership projection");
        message
    });
    assert_eq!(ml_dsa.len(), ed25519.len());
    assert_ne!(ml_dsa, ed25519);
}

#[test]
#[ignore = "optimized native maximum X.509 proof and independent signed transport verification"]
fn native_maximum_proof_roundtrips_with_sixteen_mldsa87_signers() {
    crate::test_support::require_no_debug_assertions("run with --release");
    let (fixture, sign) = maximum_carrier(Algorithm::MlDsa87);
    let genesis = *fixture.statement.context.network_id.as_bytes();
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let proof = {
        let witness = zeroize::Zeroizing::new(fixture.witness.encode_v1().unwrap());
        prove_zk_x509_credential_proof_v1_with_rng(
            &fixture.statement,
            &fixture.authoritative_state,
            VALIDATION_TIME * 1_000,
            &limits,
            genesis,
            &witness,
            &mut rand::rngs::SysRng,
        )
        .expect("complete native maximum proof")
    };
    assert!(proof.len() <= ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1 as usize);
    let signed = sign(proof, NonZeroU32::MAX);
    let frame = norito::encode_canonical(&signed).unwrap();
    let decoded: SignedTransaction = norito::decode_canonical(&frame).unwrap();
    assert_eq!(
        decoded.encode_wire_v1().unwrap(),
        signed.encode_wire_v1().unwrap()
    );
    let (statement, proof, charged) = materialize(&decoded);
    assert_eq!(statement, fixture.statement);
    assert_eq!(decoded.canonical_frame_len().unwrap(), frame.len());
    let defaults = Parameters::default();
    let caps = defaults.transaction();
    assert_eq!(
        decoded.signature_count() as u64,
        caps.max_signatures().get()
    );
    let bound = maximal_action_transaction_bytes(charged, caps.max_signatures()).unwrap();
    assert!(charged <= limits.max_action_bytes);
    assert!(frame.len() as u64 <= bound && bound <= caps.max_tx_bytes().get());
    verify_zk_x509_credential_proof_v1(&statement, &fixture.authoritative_state, genesis, proof)
        .expect("the exact decoded attachment verifies against its signed intent");
    eprintln!(
        "X509_NATIVE_TRANSPORT proof={} action={charged} frame={} bound={bound}",
        proof.len(),
        frame.len()
    );
}
