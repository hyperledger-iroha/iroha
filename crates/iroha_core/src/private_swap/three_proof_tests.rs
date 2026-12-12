//! A two-currency exchange using the real APX1 and APZ1 proof systems.
//!
//! The fixture signs both payments, encrypts and opens their local audit
//! capsules, verifies each committee's proof pair and applies both certificates
//! in memory. The DA and approval collection steps are outside this test.
use iroha_data_model::{
    asset::AssetDefinitionId,
    nexus::{
        PrivateSettlementAuditAadV1, PrivateSettlementPoolGovernanceLifecycleV1,
        PrivateSettlementPoolGovernanceV1, SwapSlotV1,
    },
};
use iroha_model_base::domain::DomainId;
use rand::{SeedableRng as _, rngs::StdRng};

use super::{
    Apx1SwapV1, EXPIRY_HEIGHT, PricedCoreFixtureV1, PricedEvidenceV1, PricedLegProofSystemV1,
    priced_fixture_with_market, shape_apx1_market_v1,
};
use crate::{
    privacy_engines::{
        atomic_private_settlement::{
            atomic_private_settlement_audit_input_commitment_v1,
            audit::{
                open_private_settlement_audit_capsule_v1,
                seal_private_settlement_audit_capsule_v1_with_rng,
            },
            plan_atomic_private_settlement_bootstrap_v1,
            prepare_priced_private_settlement_authorization_inputs_v1,
            prepare_priced_private_settlement_outputs_v1,
            prove_priced_private_settlement_intent_v1_with_rng,
            test_fixtures::{self as aps, ApsSidecarMaterialFixtureV1},
        },
        ivm_private_note::{
            PrivateNotePlaintextV1, derive_note_authority_v1, derive_note_commitment_v1,
            ivm_private_recipient_public_key_v1,
        },
    },
    private_swap::{
        committee::Apz1PricedLegProofSystemV1, planner::plan_private_swap_pool_registration_v1,
    },
};

fn genesis() -> [u8; 32] {
    aps::hash(1).into()
}

/// Fix the governed currency and audit policy of each side before deriving the order.
fn market() -> (PricedCoreFixtureV1, [ApsSidecarMaterialFixtureV1; 2]) {
    let mut fixture = priced_fixture_with_market(true, shape_apx1_market_v1);
    let legs = [0_u8, 1].map(|ordinal| {
        let index = usize::from(ordinal);
        let side = &mut fixture.market.sides[index];
        let mut leg = aps::aps_sidecar_material_fixture_with_threshold_and_ordinal_v1(1, ordinal);
        let text = &mut leg.plaintext;
        text.pool_id = side.pool_id;
        assert_eq!(text.route, side.route);
        if index == 1 {
            // The LP receives base and sends quote. The payer receives quote.
            std::mem::swap(&mut leg.accounts.payer, &mut leg.accounts.recipient);
            std::mem::swap(&mut text.payer, &mut text.recipient);
            text.asset_definition_id = AssetDefinitionId::derive_from_components(
                DomainId::try_new("bank-b", "regulated").unwrap(),
                "quote".parse().unwrap(),
            );
            text.asset_binding_salt = [0x4B; 32];
        }
        leg.pool_governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            text.route,
            text.pool_id,
            text.asset_definition_id.clone(),
            text.asset_binding_salt,
            &leg.sidecar.policy,
            PrivateSettlementPoolGovernanceLifecycleV1 {
                governance_revision: 1,
                activation_height: 5,
                retirement_height: Some(500),
            },
        )
        .unwrap();
        side.asset_binding_commitment = leg.pool_governance.body.asset_binding_commitment;
        side.audit_policy_digest = leg.sidecar.policy.policy_digest;
        text.policy_references = vec![leg.pool_governance.governance_digest];
        leg
    });
    let market = &mut fixture.market;
    market.config.base.asset_binding_commitment = market.sides[0].asset_binding_commitment;
    market.config.quote.asset_binding_commitment = market.sides[1].asset_binding_commitment;
    assert_ne!(
        legs[0].plaintext.asset_definition_id,
        legs[1].plaintext.asset_definition_id
    );
    (fixture, legs)
}

/// The intent fixes the order before the memo, the notes, or any proof exists.
fn prove_leg(
    fixture: &mut PricedCoreFixtureV1,
    evidence: &mut PricedEvidenceV1,
    mut leg: ApsSidecarMaterialFixtureV1,
    amount: u128,
) -> PrivateNotePlaintextV1 {
    let text = &mut leg.plaintext;
    let ordinal = text.leg_ordinal;
    let index = usize::from(ordinal);
    let intent = &evidence.manifest.intent;
    let statement = &mut evidence.statements[index];
    let seed = 0x20 + 0x20 * ordinal;
    let mut rng = StdRng::seed_from_u64(0x4150_5a31 + u64::from(ordinal));
    text.bundle_id = intent.bundle_id.0;
    text.amount = amount;
    if ordinal != intent.material.reimbursement_leg_ordinal {
        text.sponsor_reimbursement_amount = 0;
        text.outputs[2].note = aps::dummy_opening(seed + 5);
    }
    text.inputs = vec![
        aps::active_opening(seed, amount),
        aps::active_opening(seed + 1, 1 + text.sponsor_reimbursement_amount),
    ];
    let secrets = [[seed + 2; 32], [seed + 3; 32]];
    for (note, secret) in text.inputs.iter_mut().zip(secrets) {
        note.spending_authority = derive_note_authority_v1(&secret).unwrap();
    }
    statement.nullifiers = prepare_priced_private_settlement_authorization_inputs_v1(
        intent,
        ordinal,
        &mut text.inputs,
        &secrets,
    )
    .unwrap()
    .to_vec();
    text.outputs[0].note = aps::active_opening(seed + 6, amount);
    text.outputs[1].note = aps::active_opening(seed + 7, 1);
    for (output, n) in text.outputs.iter_mut().zip(0_u8..3) {
        let key = if ordinal == 1 && n == 0 {
            6
        } else {
            seed + 8 + n
        };
        output.note.spending_authority = derive_note_authority_v1(&[key; 32]).unwrap();
        output.recipient_view_key =
            ivm_private_recipient_public_key_v1(&[seed + 11 + n; 32]).unwrap();
        output.encryption_opening = aps::encryption_opening(seed + 14 + n);
    }
    let accounts = &leg.accounts;
    aps::authorize_output_view_keys(
        text,
        [&accounts.recipient, &accounts.payer, &accounts.sponsor],
    );
    aps::authorize_payer_inputs(text, &statement.nullifiers, &accounts.payer);
    statement.audit_plaintext_commitment = text.commitment().unwrap();
    statement.audit_input_commitment =
        atomic_private_settlement_audit_input_commitment_v1(&text.inputs).unwrap();
    statement.encrypted_outputs = prepare_priced_private_settlement_outputs_v1(
        &mut rng,
        intent,
        statement,
        &mut text.outputs,
    )
    .unwrap();
    statement.output_commitments = text.outputs.iter().map(|o| o.note.commitment).collect();
    let plan = plan_atomic_private_settlement_bootstrap_v1(
        statement.pool_id,
        [text.inputs[0].commitment, text.inputs[1].commitment],
        statement.output_commitments.clone().try_into().unwrap(),
        secrets,
    )
    .unwrap();
    statement.old_root = plan.old_root;
    statement.new_root = plan.new_root;
    statement.old_epoch = plan.old_epoch;
    statement.new_epoch = plan.new_epoch;
    fixture
        .ledger
        .notes
        .bootstrap_pool(&leg.pool_governance, &plan.initial_commitments, 5)
        .unwrap();

    let aad = PrivateSettlementAuditAadV1 {
        network_id: text.network_id,
        bundle_id: text.bundle_id,
        leg_ordinal: ordinal,
        route: text.route,
        authority_digest: fixture.authority(&fixture.market, index).digest().unwrap(),
        authority_context_height: statement.authority_context_height,
        audit_policy_digest: statement.audit_policy_digest,
        audit_key_epoch: statement.audit_key_epoch,
        plaintext_commitment: statement.audit_plaintext_commitment,
    };
    let encoded = norito::encode_canonical(text).unwrap();
    let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
        &encoded,
        aad,
        &leg.sidecar.policy,
        &mut rng,
    )
    .unwrap();
    let opened = open_private_settlement_audit_capsule_v1(
        &capsule,
        &leg.sidecar.policy,
        &leg.auditor,
        leg.hybrid.secret(),
    )
    .unwrap();
    assert_eq!(opened.as_slice(), encoded.as_slice());
    statement.audit_capsule_digest = capsule.digest().unwrap();
    let note = &text.outputs[0].note;
    let payment = PrivateNotePlaintextV1::new(
        note.value,
        note.spending_authority,
        note.rho,
        note.blinding,
        note.memo_digest,
    )
    .unwrap();
    assert_eq!(
        derive_note_commitment_v1(&payment).unwrap(),
        note.commitment
    );
    assert_eq!(
        note.memo_digest,
        <[u8; 32]>::from(statement.audit_plaintext_commitment)
    );
    let witness = plan.into_prover_witness(leg.plaintext).unwrap();
    evidence.apz[index] = prove_priced_private_settlement_intent_v1_with_rng(
        intent,
        statement,
        genesis(),
        20,
        &witness,
        &mut rng,
    )
    .expect("priced APZ1 proof");
    let delta = &mut evidence.deltas[index];
    delta.old_root = statement.old_root;
    delta.new_root = statement.new_root;
    delta.old_epoch = statement.old_epoch;
    delta.new_epoch = statement.new_epoch;
    delta.nullifiers.clone_from(&statement.nullifiers);
    delta
        .output_commitments
        .clone_from(&statement.output_commitments);
    delta
        .encrypted_outputs
        .clone_from(&statement.encrypted_outputs);
    delta.capsule_digest = statement.audit_capsule_digest;
    payment
}

/// Exchange base and quote in the State relayer test using three genuine proofs.
pub(crate) fn proven_exchange() -> (PricedCoreFixtureV1, PricedEvidenceV1) {
    let (mut fixture, [base, quote]) = market();
    let mut swap = Apx1SwapV1::honest(&fixture.market, EXPIRY_HEIGHT);
    // Start with the intent and the full public terms. Replace each draft
    // transition with the plan over the two actual input commitments.
    let mut evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| Vec::new());
    fixture.ledger.notes = Default::default();
    fixture.ledger.swap_pools.clear();
    fixture.ledger.events.clear();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    pool.install(|| {
        swap.witness.paying = prove_leg(
            &mut fixture,
            &mut evidence,
            base,
            swap.witness.order.amount_in,
        );
        swap.witness.delivering = prove_leg(
            &mut fixture,
            &mut evidence,
            quote,
            swap.witness.order.min_out,
        );
    });
    let registration = plan_private_swap_pool_registration_v1(
        &fixture.ledger,
        &fixture.context((6, 0)),
        &fixture.market.owner,
        &fixture.market.registration(),
    )
    .unwrap();
    fixture.ledger.apply_pool_registration(registration);
    let payment = |index: usize| SwapSlotV1 {
        commitment: evidence.statements[index].output_commitments[0],
        memo: evidence.statements[index].audit_plaintext_commitment.into(),
    };
    let statement = &mut evidence.manifest.swap_statement;
    statement.paying = payment(0);
    statement.delivering = payment(1);
    evidence.apx = swap.prove(statement, &fixture.market.config);
    evidence.rebind(&fixture);
    let proofs = Apz1PricedLegProofSystemV1 {
        canonical_genesis_hash: genesis(),
    };
    for i in 0..2 {
        // Even the other valid APZ1 wire for this order cannot pay this leg.
        assert!(
            proofs
                .verify_leg(
                    &evidence.manifest,
                    &evidence.statements[i],
                    &evidence.apz[1 - i],
                    20
                )
                .is_err()
        );
    }
    (fixture, evidence)
}
