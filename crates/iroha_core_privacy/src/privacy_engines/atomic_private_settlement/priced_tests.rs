//! Typed priced APZ1 binding, proof preflight and original authorization regressions.

use super::{
    relation::{
        LegIntentV1, compile_witness_v1, internal_statement_v1,
        validate_audit_plaintext_against_statement_v1, validate_public_binding_v1,
    },
    test_fixtures::{
        aps_sidecar_material_fixture_v1, authorize_output_view_keys, authorize_payer_inputs,
    },
    *,
};
use iroha_data_model::{
    nexus::{
        PricedSettlementIntentV1, PrivateSettlementAuditPlaintextV1,
        PrivateSettlementProofIntentV1, PrivateSettlementProofStatementV1, PrivateSwapTermV1,
        SwapBookRootV1, SwapConfigDigestV1, SwapDirectionV1, SwapOrderCommitmentV1, SwapPoolHeadV1,
        SwapPoolIdV1, account_bridge::PrivateSettlementFundingRootV1,
    },
    privacy::PrivacyRootV1,
};
use rand::SeedableRng as _;
use rand_chacha::ChaCha12Rng;

fn priced_intent(ordinary: PrivateSettlementProofIntentV1) -> PricedSettlementIntentV1 {
    let material = ordinary.material;
    PricedSettlementIntentV1::new(
        material.network_id,
        material.authority_context_height,
        material.expiry_height,
        material.sponsor().clone(),
        material.sponsor_policy().expect("bound sponsor").cloned(),
        ordinary.public_fee_intent,
        material.reimbursement_terms_commitment,
        material.reimbursement_leg_ordinal,
        material.legs.try_into().expect("two ordered legs"),
        PrivateSwapTermV1 {
            pool_id: SwapPoolIdV1::new([1; 32]),
            config_digest: SwapConfigDigestV1::new([2; 32]),
            direction: SwapDirectionV1::BaseIn,
            paying_ordinal: 0,
            delivering_ordinal: 1,
            order_cm: SwapOrderCommitmentV1::new([3; 32]),
            predecessor: SwapPoolHeadV1 {
                epoch: 4,
                active_rank: 32,
                root: SwapBookRootV1::new([5; 32]),
            },
        },
    )
    .expect("valid priced terms")
}

#[test]
fn priced_apz1_validates_the_order_network_lifetime_and_note_only_profile() {
    use AtomicPrivateSettlementProofErrorV1::Relation;
    use AtomicPrivateSettlementRelationErrorV1::{
        InvalidManifest, InvalidNetworkBinding, InvalidStatement, NotLive,
    };
    let fixture = aps_sidecar_material_fixture_v1();
    let ordinary = fixture.sidecar.manifest.proof_intent();
    let mut priced = priced_intent(ordinary.clone());
    let mut statement = fixture.sidecar.payload.statement;
    let genesis = *statement.network_id.as_genesis_hash().as_ref();
    let height = statement.authority_context_height;
    let verify = |intent: &PricedSettlementIntentV1,
                  statement: &PrivateSettlementProofStatementV1,
                  genesis,
                  height| {
        verify_priced_private_settlement_intent_v1(intent, statement, genesis, height, &[])
    };
    assert_eq!(
        verify(&priced, &statement, genesis, height),
        Err(Relation(InvalidStatement))
    );
    statement.bundle_id = priced.bundle_id.0;
    let bound = LegIntentV1::Priced(&priced);
    validate_public_binding_v1(bound, &statement, genesis, height).unwrap();
    assert_eq!(
        bound.proof_binding_digest().unwrap(),
        priced.proof_binding_digest().unwrap()
    );
    assert_ne!(
        internal_statement_v1(bound, &statement)
            .unwrap()
            .context
            .transaction_intent_digest,
        internal_statement_v1(&ordinary, &statement)
            .unwrap()
            .context
            .transaction_intent_digest
    );
    assert_eq!(
        verify(&priced, &statement, genesis, height),
        Err(AtomicPrivateSettlementProofErrorV1::InvalidProof)
    );
    assert_eq!(
        verify(&priced, &statement, [0; 32], height),
        Err(Relation(InvalidNetworkBinding))
    );
    for outside in [height - 1, statement.expiry_height + 1] {
        assert_eq!(
            verify(&priced, &statement, genesis, outside),
            Err(Relation(NotLive))
        );
    }

    let mut account = statement.clone();
    account.account_funding = Some(PrivateSettlementFundingRootV1 {
        batch_digest: iroha_crypto::Hash::new([0x41]),
        commitment: fixture.plaintext.inputs[0].commitment,
        retirement_nonce: [0x43; 32],
        root: PrivacyRootV1::new([0x44; 32]),
    });
    account.validate().expect("otherwise valid account funding");
    assert_eq!(
        verify(&priced, &account, genesis, height),
        Err(Relation(InvalidStatement))
    );
    priced.swap.order_cm = SwapOrderCommitmentV1::new([7; 32]);
    assert_eq!(
        verify(&priced, &statement, genesis, height),
        Err(Relation(InvalidManifest))
    );
    priced.bundle_id = priced.computed_bundle_id().unwrap();
    assert_eq!(
        verify(&priced, &statement, genesis, height),
        Err(Relation(InvalidStatement))
    );
}

fn funded_priced_leg() -> (
    PrivateSettlementProofIntentV1,
    PricedSettlementIntentV1,
    PrivateSettlementProofStatementV1,
    AtomicPrivateSettlementProverWitnessV1,
) {
    let fixture = aps_sidecar_material_fixture_v1();
    let ordinary = fixture.sidecar.manifest.proof_intent();
    let priced = priced_intent(ordinary.clone());
    let mut statement = fixture.sidecar.payload.statement;
    let mut plaintext = fixture.plaintext;
    let secrets = [[0x81; 32], [0x82; 32]];
    let old = plaintext.inputs.clone();
    prepare_priced_private_settlement_authorization_inputs_v1(
        &priced,
        0,
        &mut plaintext.inputs,
        &secrets,
    )
    .unwrap();
    assert_eq!(old[0], plaintext.inputs[0]);
    assert_ne!(old[1].memo_digest, plaintext.inputs[1].memo_digest);

    // Fund the same 47 units with two real notes for the bootstrap tree.
    plaintext.inputs[0].value = 40;
    plaintext.inputs[1].value = 7;
    plaintext.inputs[1].active = true;
    plaintext.inputs[1].dummy_domain = None;
    plaintext.inputs[1].memo_digest = [0xC2; 32];
    statement.bundle_id = priced.bundle_id.0;
    plaintext.bundle_id = statement.bundle_id;
    statement.nullifiers = prepare_priced_private_settlement_authorization_inputs_v1(
        &priced,
        0,
        &mut plaintext.inputs,
        &secrets,
    )
    .unwrap()
    .to_vec();
    let keys = fixture.accounts;
    authorize_payer_inputs(&mut plaintext, &statement.nullifiers, &keys.payer);
    authorize_output_view_keys(
        &mut plaintext,
        [&keys.recipient, &keys.payer, &keys.sponsor],
    );
    statement.audit_plaintext_commitment = plaintext.commitment().unwrap();
    statement.audit_input_commitment =
        atomic_private_settlement_audit_input_commitment_v1(&plaintext.inputs).unwrap();
    statement.encrypted_outputs.clear();
    statement.output_commitments.clear();
    let mut rng = ChaCha12Rng::seed_from_u64(0x4150_5A31);
    statement.encrypted_outputs = prepare_priced_private_settlement_outputs_v1(
        &mut rng,
        &priced,
        &statement,
        &mut plaintext.outputs,
    )
    .unwrap();
    statement.output_commitments = plaintext
        .outputs
        .iter()
        .map(|output| output.note.commitment)
        .collect();
    assert_eq!(
        statement.audit_plaintext_commitment,
        plaintext.commitment().unwrap()
    );
    assert_eq!(
        plaintext.outputs[0].note.memo_digest,
        *statement.audit_plaintext_commitment.as_ref()
    );
    let plan = plan_atomic_private_settlement_bootstrap_v1(
        statement.pool_id,
        [
            plaintext.inputs[0].commitment,
            plaintext.inputs[1].commitment,
        ],
        statement.output_commitments.clone().try_into().unwrap(),
        secrets,
    )
    .unwrap();
    statement.old_root = plan.old_root;
    statement.new_root = plan.new_root;
    statement.old_epoch = plan.old_epoch;
    statement.new_epoch = plan.new_epoch;
    let witness = plan.into_prover_witness(plaintext).unwrap();
    (ordinary, priced, statement, witness)
}

#[test]
fn priced_apz1_preparation_rebinds_the_cover_and_compiles_a_funded_leg() {
    let (ordinary, priced, mut statement, witness) = funded_priced_leg();
    let mut rng = ChaCha12Rng::seed_from_u64(0x4150_5A31);
    compile_witness_v1(LegIntentV1::Priced(&priced), &statement, &witness).unwrap();
    let genesis = *statement.network_id.as_genesis_hash().as_ref();
    let height = statement.authority_context_height;
    statement.bundle_id = ordinary.bundle_id;
    assert_eq!(
        prove_priced_private_settlement_intent_v1(&priced, &statement, genesis, height, &witness),
        Err(AtomicPrivateSettlementProofErrorV1::Relation(
            AtomicPrivateSettlementRelationErrorV1::InvalidStatement
        )),
    );
    assert_eq!(
        prove_atomic_private_settlement_intent_v1_with_rng(
            &ordinary, &statement, genesis, height, &witness, &mut rng
        ),
        Err(AtomicPrivateSettlementProofErrorV1::Relation(
            AtomicPrivateSettlementRelationErrorV1::InvalidAuditMaterial
        )),
    );
}

#[test]
fn priced_auditor_checks_the_order_and_every_encrypted_output_before_approval() {
    use AtomicPrivateSettlementRelationErrorV1::{InvalidAuditMaterial, InvalidStatement};

    let (_, mut priced, statement, witness) = funded_priced_leg();
    let plaintext = witness.audit_plaintext();
    validate_priced_audit_openings_v1(&priced, &statement, plaintext)
        .expect("the auditor opens the same funded leg as the prover");
    for slot in 0..statement.encrypted_outputs.len() {
        let mut changed = statement.clone();
        let bytes = &mut changed.encrypted_outputs[slot].ciphertext;
        *bytes.last_mut().expect("ciphertext authentication tag") ^= 1;
        changed.validate().expect("well-shaped ciphertext");
        assert_eq!(
            validate_priced_audit_openings_v1(&priced, &changed, plaintext),
            Err(InvalidAuditMaterial)
        );
    }
    let mut short = statement.clone();
    short.encrypted_outputs.pop();
    assert_eq!(
        validate_priced_audit_openings_v1(&priced, &short, plaintext),
        Err(InvalidStatement)
    );
    priced.swap.order_cm = SwapOrderCommitmentV1::new([0x5B; 32]);
    priced.bundle_id = priced.computed_bundle_id().unwrap();
    assert_eq!(
        validate_priced_audit_openings_v1(&priced, &statement, plaintext),
        Err(InvalidStatement)
    );
}

#[test]
fn priced_audit_plaintext_matches_the_sponsor_fees_order_and_original_authorizations() {
    use AtomicPrivateSettlementRelationErrorV1::InvalidAuditMaterial;

    let fixture = aps_sidecar_material_fixture_v1();
    let priced = priced_intent(fixture.sidecar.manifest.proof_intent());
    let statement = fixture.sidecar.payload.statement;
    let mut text = fixture.plaintext;
    let keys = fixture.accounts;
    let sign = |text: &mut PrivateSettlementAuditPlaintextV1| {
        authorize_payer_inputs(text, &statement.nullifiers, &keys.payer);
        authorize_output_view_keys(text, [&keys.recipient, &keys.payer, &keys.sponsor]);
        text.validate()
            .expect("valid original authorization bodies");
    };
    // Bind each mutated plaintext's actual commitment to isolate the term checks.
    let check = |intent: &PricedSettlementIntentV1, text: &PrivateSettlementAuditPlaintextV1| {
        let mut leg = statement.clone();
        leg.bundle_id = intent.bundle_id.0;
        leg.audit_plaintext_commitment = text.commitment().unwrap();
        let bound = LegIntentV1::Priced(intent);
        validate_public_binding_v1(
            bound,
            &leg,
            *leg.network_id.as_genesis_hash().as_ref(),
            leg.authority_context_height,
        )
        .unwrap();
        validate_audit_plaintext_against_statement_v1(bound, &leg, text)
    };
    text.bundle_id = priced.bundle_id.0;
    assert_eq!(check(&priced, &text), Err(InvalidAuditMaterial));
    sign(&mut text);
    check(&priced, &text).unwrap();

    let mut repriced = priced.clone();
    repriced.swap.predecessor.epoch += 1;
    repriced.bundle_id = repriced.computed_bundle_id().unwrap();
    assert_eq!(check(&repriced, &text), Err(InvalidAuditMaterial));

    let mut other = text.clone();
    other.fee_intent_digest = iroha_crypto::Hash::new(b"other fee");
    assert_eq!(check(&priced, &other), Err(InvalidAuditMaterial));
    other = text.clone();
    other.reimbursement_terms_salt[0] ^= 1;
    assert_eq!(check(&priced, &other), Err(InvalidAuditMaterial));
    other = text.clone();
    other.account_batch = Some(
        iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1 {
            network_id: text.network_id,
            debits: Vec::new(),
            credits: Vec::new(),
        },
    );
    assert_eq!(check(&priced, &other), Err(InvalidAuditMaterial));

    // Resign for the new identifier, keeping the original sponsor and its
    // exact reimbursement opening in the capsule. Only the sponsor differs.
    let material = priced.material;
    let foreign = PricedSettlementIntentV1::new(
        material.network_id,
        material.authority_context_height,
        material.expiry_height,
        text.payer.clone(),
        None,
        priced.public_fee_intent,
        material.reimbursement_terms_commitment,
        material.reimbursement_leg_ordinal,
        material.legs.try_into().expect("two ordered legs"),
        priced.swap,
    )
    .expect("valid terms with a different single-key sponsor");
    text.bundle_id = foreign.bundle_id.0;
    sign(&mut text);
    assert_eq!(check(&foreign, &text), Err(InvalidAuditMaterial));
}
