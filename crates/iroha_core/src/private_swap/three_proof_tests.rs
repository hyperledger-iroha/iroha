//! A two-currency exchange using the real APX1 and APZ1 proof systems.
//!
//! The fixture signs both payments and binds them to the swap. Each committee
//! stores its own payment and the shared swap before certifying availability.
//! Governed auditors open the capsules and sign the two final manifest legs.
use std::{fs, path::Path};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    asset::AssetDefinitionId,
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementAuditAadV1,
        PrivateSettlementAuditApprovalV1, PrivateSettlementAuditCapsuleV1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementPoolGovernanceLifecycleV1,
        PrivateSettlementPoolGovernanceV1, PrivateSettlementSidecarAvailabilityBodyV1, SwapSlotV1,
        priced_authority_catalog_from_leg_authorities_v1, private_settlement_proof_digest_v1,
        private_settlement_sidecar_material_bytes_len_v1,
        private_settlement_sidecar_material_digest_v1,
    },
};
use iroha_model_base::{domain::DomainId, peer::PeerId};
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
            test_fixtures::{self as aps, ApsAuditorCredentialV1, ApsSidecarMaterialFixtureV1},
        },
        ivm_private_note::{
            PrivateNotePlaintextV1, derive_note_authority_v1, derive_note_commitment_v1,
            ivm_private_hybrid_recipient_public_key_v1,
        },
    },
    private_settlement::{
        PrivateSettlementAuditorApprovalErrorV1 as AuditError,
        PrivateSettlementCommitteeErrorV1::Rejected, PrivateSettlementFileSidecarStoreV1,
        PrivateSettlementPhaseSignerV1, SoftwarePrivateSettlementAuditorCredentialsV1,
    },
    private_swap::{
        auditor::approve_priced_leg_v1,
        availability::{
            PricedAvailabilityBodyV1, PricedAvailabilityCertificateV1, PricedAvailabilityRequestV1,
            PricedAvailabilityShareV1,
        },
        committee::{Apz1PricedLegProofSystemV1, PricedPrepareRequestV1},
        planner::plan_private_swap_pool_registration_v1,
        transport::PricedPrepareV1,
    },
    state::{State, StateView},
};

fn genesis() -> [u8; 32] {
    aps::hash(1).into()
}

/// Kept on the auditor side until the two committees certify custody.
pub(crate) struct AuditLegV1 {
    pub(crate) capsule: PrivateSettlementAuditCapsuleV1,
    policy: PrivateSettlementAuditPolicyV1,
    credentials: ApsAuditorCredentialV1,
    amount: u128,
    retention_until_height: u64,
}

/// Keep the payment openings, encrypted capsules and ledger identical across
/// the relayer, committee and custody tests. Only the proof work differs.
#[derive(Clone, Copy)]
pub(crate) enum ExchangeProofsV1 {
    /// Both APZ1 proofs and the shared APX1 proof.
    All,
    /// A genuine APX1 wire and two statement-bound probe payments.
    SwapOnly,
    /// Probe payments and a bounded placeholder swap wire for storage tests.
    CustodyOnly,
}

/// Use only the second fixture auditor for the quote payment. Rebuild its
/// policy before governance, the capsule and both proofs bind that policy.
fn separate_quote_auditor() -> ApsSidecarMaterialFixtureV1 {
    let mut leg = aps::aps_sidecar_material_fixture_with_threshold_and_ordinal_v1(2, 1);
    let quote = leg.additional_auditors.pop().expect("second auditor");
    let mut body = leg.sidecar.policy.body.clone();
    body.auditors
        .retain(|entry| entry.auditor_id == quote.auditor);
    assert_eq!(body.auditors.len(), 1);
    body.min_approvals = 1;
    leg.sidecar.policy = PrivateSettlementAuditPolicyV1::new(body).expect("quote policy");
    leg.auditor = quote.auditor;
    leg.signing = quote.signing;
    leg.hybrid = quote.hybrid;
    leg
}

/// Fix the governed currency, ordered validators and audit policy of each
/// side before deriving the order. Ordinary fixture keys remain untouched.
fn market(
    quote_keys: Option<&[KeyPair; 4]>,
) -> (PricedCoreFixtureV1, [ApsSidecarMaterialFixtureV1; 2]) {
    let mut fixture = priced_fixture_with_market(true, shape_apx1_market_v1);
    if let Some(keys) = quote_keys {
        let mut authority = fixture.authority(&fixture.market, 1);
        assert!(fixture.ledger.authorities.remove(&authority));
        authority.validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect();
        authority.validator_set_hash = HashOf::new(&authority.validators);
        authority.validator_pops = keys
            .iter()
            .map(|key| {
                iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("quote validator PoP")
            })
            .collect();
        assert!(fixture.ledger.authorities.insert(authority));
    }
    let legs = [0_u8, 1].map(|ordinal| {
        let index = usize::from(ordinal);
        let side = &mut fixture.market.sides[index];
        let mut leg = if index == 1 && quote_keys.is_some() {
            separate_quote_auditor()
        } else {
            aps::aps_sidecar_material_fixture_with_threshold_and_ordinal_v1(1, ordinal)
        };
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
    proofs: ExchangeProofsV1,
) -> (PrivateNotePlaintextV1, AuditLegV1) {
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
            ivm_private_hybrid_recipient_public_key_v1(&[seed + 11 + n; 64]).unwrap();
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
    statement.anchor_root = plan.anchor_root;
    statement.anchor_epoch = plan.anchor_epoch;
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
    assert!(
        opened.as_slice() == encoded.as_slice(),
        "audit plaintext roundtrip"
    );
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
    evidence.apz[index] = match proofs {
        ExchangeProofsV1::All => {
            let witness = plan.into_prover_witness(leg.plaintext).unwrap();
            prove_priced_private_settlement_intent_v1_with_rng(
                intent,
                statement,
                genesis(),
                20,
                &witness,
                &mut rng,
            )
            .expect("priced APZ1 proof")
        }
        ExchangeProofsV1::SwapOnly | ExchangeProofsV1::CustodyOnly => {
            super::probe_leg_proof_v1(statement, 0)
        }
    };
    let delta = &mut evidence.deltas[index];
    delta.anchor_root = statement.anchor_root;
    delta.anchor_epoch = statement.anchor_epoch;
    delta.nullifiers.clone_from(&statement.nullifiers);
    delta
        .output_commitments
        .clone_from(&statement.output_commitments);
    delta
        .encrypted_outputs
        .clone_from(&statement.encrypted_outputs);
    delta.capsule_digest = statement.audit_capsule_digest;
    let audit = AuditLegV1 {
        capsule,
        policy: leg.sidecar.policy,
        credentials: ApsAuditorCredentialV1 {
            auditor: leg.auditor,
            signing: leg.signing,
            hybrid: leg.hybrid,
        },
        amount,
        retention_until_height: statement
            .expiry_height
            .checked_add(fixture.limits.sidecar_retention_blocks)
            .unwrap(),
    };
    (payment, audit)
}

/// Construct a priced exchange with governed audit material for both legs.
pub(crate) fn exchange_with_proofs(
    proofs: ExchangeProofsV1,
) -> (PricedCoreFixtureV1, PricedEvidenceV1, [AuditLegV1; 2]) {
    exchange_for_committees(proofs, None)
}

fn exchange_for_committees(
    proofs: ExchangeProofsV1,
    quote_keys: Option<&[KeyPair; 4]>,
) -> (PricedCoreFixtureV1, PricedEvidenceV1, [AuditLegV1; 2]) {
    let (mut fixture, [base, quote]) = market(quote_keys);
    let mut swap = Apx1SwapV1::honest(&fixture.market, EXPIRY_HEIGHT);
    // Start with the intent and the full public terms. Replace each draft
    // transition with the plan over the two actual input commitments.
    let mut evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| Vec::new());
    fixture.ledger.notes = Default::default();
    fixture.ledger.swap_pools.clear();
    fixture.ledger.events.clear();
    let payments = || {
        let (paying, base_audit) = prove_leg(
            &mut fixture,
            &mut evidence,
            base,
            swap.witness.order.amount_in,
            proofs,
        );
        let (delivering, quote_audit) = prove_leg(
            &mut fixture,
            &mut evidence,
            quote,
            swap.witness.order.min_out,
            proofs,
        );
        swap.witness.paying = paying;
        swap.witness.delivering = delivering;
        [base_audit, quote_audit]
    };
    let audits = match proofs {
        ExchangeProofsV1::All => rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
            .install(payments),
        ExchangeProofsV1::SwapOnly | ExchangeProofsV1::CustodyOnly => payments(),
    };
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
    evidence.apx = match proofs {
        ExchangeProofsV1::All | ExchangeProofsV1::SwapOnly => {
            swap.prove(statement, &fixture.market.config)
        }
        ExchangeProofsV1::CustodyOnly => vec![0xA5; 4096],
    };
    evidence.rebind(&fixture);
    if !matches!(proofs, ExchangeProofsV1::All) {
        for (index, audit) in audits.iter().enumerate() {
            let (_, body) = fixture_upload(&evidence.request(index), audit);
            evidence.manifest.legs[index].payload_digest = body.local.payload_digest;
        }
    }
    (fixture, evidence, audits)
}

/// Exchange base and quote in the State relayer test using three genuine proofs.
pub(crate) fn proven_exchange(
    quote_keys: Option<&[KeyPair; 4]>,
) -> (PricedCoreFixtureV1, PricedEvidenceV1, [AuditLegV1; 2]) {
    let (fixture, evidence, audits) = exchange_for_committees(ExchangeProofsV1::All, quote_keys);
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
    (fixture, evidence, audits)
}

/// Build the same two-object commitment independently of the committee signer.
/// The real-proof roundtrip checks this construction against the signed body.
pub(crate) fn fixture_upload<'a>(
    request: &'a PricedPrepareRequestV1,
    audit: &'a AuditLegV1,
) -> (PricedAvailabilityRequestV1<'a>, PricedAvailabilityBodyV1) {
    let upload = PricedAvailabilityRequestV1 {
        intent: &request.manifest.intent,
        authorities: &request.authorities,
        shared: &request.shared,
        local: &request.local,
        capsule: &audit.capsule,
        policy: &audit.policy,
    };
    let local = upload.local;
    let statement = &local.statement;
    let payload_digest = private_settlement_sidecar_material_digest_v1(
        statement,
        &local.apz_proof,
        &local.delta,
        upload.capsule,
    )
    .unwrap();
    let payload_bytes = private_settlement_sidecar_material_bytes_len_v1(
        statement,
        &local.apz_proof,
        &local.delta,
        upload.capsule,
    )
    .unwrap();
    let body = PricedAvailabilityBodyV1 {
        local: PrivateSettlementSidecarAvailabilityBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: statement.network_id,
            bundle_id: statement.bundle_id,
            leg_ordinal: statement.leg_ordinal,
            route: statement.route,
            authority_digest: audit.capsule.aad.authority_digest,
            authority_context_height: statement.authority_context_height,
            payload_digest,
            payload_bytes: u32::try_from(payload_bytes).unwrap(),
            retention_until_height: audit.retention_until_height,
        },
        shared_evidence_digest: upload.shared.digest().unwrap(),
        shared_bytes: u32::try_from(norito::canonical_frame_len(upload.shared).unwrap()).unwrap(),
    };
    (upload, body)
}

/// Each member stores one routed leg and the common swap in a private directory.
pub(crate) fn assert_custody_files(root: &Path, expected: &[&str]) {
    let directory = root.join("sidecar/.priced");
    let mut extensions = Vec::new();
    if directory.try_exists().unwrap() {
        for entry in fs::read_dir(directory).unwrap() {
            let file = entry.unwrap().path();
            extensions.push(file.extension().unwrap().to_str().unwrap().to_owned());
        }
    }
    extensions.sort();
    assert_eq!(extensions, expected);
}

/// Keep the index live while one of the records temporarily disappears.
pub(crate) fn with_missing_record(root: &Path, extension: &str, check: impl FnOnce()) {
    let file = fs::read_dir(root.join("sidecar/.priced"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == extension))
        .unwrap();
    let removed = root.join("missing");
    fs::rename(&file, &removed).unwrap();
    check();
    fs::rename(&removed, &file).unwrap();
}

fn check_upload_refusals(
    upload: PricedAvailabilityRequestV1<'_>,
    state: &State,
    store: &PrivateSettlementFileSidecarStoreV1,
    signer: &PrivateSettlementPhaseSignerV1,
    root: &Path,
    height: u64,
) {
    // Keep the original bundle ID and leg proofs fixed. Rebuild only the
    // material so each threshold has a correctly bound sponsor and policy.
    {
        use crate::state::private_swap_execution::PricedCommitteeViewV1;
        use iroha_data_model::{
            account::{AccountId, MultisigMember, MultisigPolicy},
            nexus::PrivateSettlementProofIntentV1,
            privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1,
        };
        let snapshot = state.view();
        let view = PricedCommitteeViewV1::read(&snapshot, height).unwrap();
        // Immutable hashes may survive verification. A live admission
        // decision must be made again, even with identical custody bytes.
        let checked = upload.checked_body(&view, signer.peer_id()).unwrap();
        assert_eq!(checked.recheck(&view), Ok(()));
        let mut expired = PricedCommitteeViewV1::read(&snapshot, height).unwrap();
        expired.context.position.height = upload.intent.material.expiry_height + 1;
        assert_eq!(checked.recheck(&expired), Err(Rejected));
        let mut intent = upload.intent.clone();
        let max = u16::try_from(PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1).unwrap();
        for (threshold, expected) in [(max, Ok(())), (max + 1, Err(Rejected))] {
            // Ed25519 rejects the all-zero seed. Keep max + 1 distinct members.
            let members = (1..=max + 1)
                .map(|i| {
                    let key = KeyPair::from_seed(i.to_le_bytes().repeat(16), Algorithm::Ed25519);
                    MultisigMember::new(key.public_key().clone(), 1).unwrap()
                })
                .collect();
            let policy = MultisigPolicy::new(threshold, members).unwrap();
            let material = &upload.intent.material;
            intent.material = PrivateSettlementProofIntentV1::new(
                material.network_id,
                material.authority_context_height,
                material.expiry_height,
                AccountId::new_multisig(policy.clone()),
                Some(policy.clone()),
                upload.intent.public_fee_intent.clone(),
                material.reimbursement_terms_commitment,
                material.reimbursement_leg_ordinal,
                material.legs.clone(),
            )
            .expect("both thresholds bind their sponsor")
            .material;
            assert_eq!(intent.material.sponsor_policy(), Ok(Some(&policy)));
            let changed = PricedAvailabilityRequestV1 {
                intent: &intent,
                ..upload
            };
            assert_eq!(changed.check_head(&view), expected);
        }
    }
    // Before certification there is no stale ticket to catch a flipped
    // proof. Give the signer the changed proof's actual content address.
    let mut changed = upload.shared.clone();
    let middle = changed.apx_proof.len() / 2;
    changed.apx_proof[middle] ^= 1;
    let mut local = upload.local.clone();
    let middle = local.apz_proof.len() / 2;
    local.apz_proof[middle] ^= 1;
    local.delta.proof_digest = private_settlement_proof_digest_v1(&local.apz_proof);
    for (bad, at) in [
        (upload, height + 1),
        (
            PricedAvailabilityRequestV1 {
                shared: &changed,
                ..upload
            },
            height,
        ),
        (
            PricedAvailabilityRequestV1 {
                local: &local,
                ..upload
            },
            height,
        ),
    ] {
        assert_eq!(
            signer.priced_availability_share(state, store, &bad, at),
            Err(Rejected)
        );
        assert_custody_files(root, &[]);
    }
}

fn block_header(height: u64) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        core::num::NonZeroU64::new(height).expect("fixture height"),
        None,
        None,
        0,
        0,
    )
}

/// A later second view is no weaker than the first: State that changed while
/// the proofs were being checked still refuses, and nothing is persisted.
fn check_later_view_is_rechecked(
    request: &PricedPrepareRequestV1,
    state: &State,
    store: &PrivateSettlementFileSidecarStoreV1,
    signer: &PrivateSettlementPhaseSignerV1,
    upload: &PricedAvailabilityRequestV1<'_>,
    root: &Path,
    height: u64,
) {
    let lane = request.manifest.legs[usize::from(request.leg_ordinal)]
        .route
        .lane_id;
    let close = |closing: Option<u64>| {
        let mut world = state.world.block();
        world
            .sumeragi_lanes
            .get_mut()
            .lane_mut(lane)
            .expect("the local route")
            .closing = closing;
        world.commit();
    };
    assert_eq!(
        signer.priced_availability_share_between(state, store, upload, height, || {
            close(Some(height));
        }),
        Err(Rejected)
    );
    assert_custody_files(root, &[]);
    close(None);
}

/// Keep the member that actually verified and signed availability alive through Prepare.
pub(crate) type IssuingMemberV1 = (
    PrivateSettlementFileSidecarStoreV1,
    PrivateSettlementPhaseSignerV1,
);

fn certify_leg(
    fixture: &PricedCoreFixtureV1,
    request: &PricedPrepareRequestV1,
    audit: &AuditLegV1,
    state: &State,
    members: &[IssuingMemberV1],
    height: u64,
    keys: [&[KeyPair]; 2],
) -> PricedAvailabilityCertificateV1 {
    let ordinal = request.leg_ordinal;
    let index = usize::from(ordinal);
    let authority = fixture.authority(&fixture.market, index);
    let other = fixture.authority(&fixture.market, 1 - index);
    let (upload, expected_body) = fixture_upload(request, audit);
    let shares = [0_usize, 1, 2].map(|member| {
        let (store, signer) = &members[index * 3 + member];
        let root = store.root().parent().unwrap();
        if index == 1 && member == 1 {
            check_later_view_is_rechecked(request, state, store, signer, &upload, root, height);
        }
        if index == 1 && member == 2 {
            // The last share spans a block: its proofs are checked on the view
            // at `height` and its promise is rechecked on the view after it.
            let share = signer
                .priced_availability_share_between(state, store, &upload, height, || {
                    state.append_committed_block_header_for_tests(block_header(height + 1));
                })
                .expect("a block during verification does not refuse a live request");
            assert_custody_files(root, &["apl1", "apw1"]);
            assert_eq!(
                signer.priced_availability_share(state, store, &upload, height),
                Err(Rejected),
                "the first view must be the authorized cut"
            );
            return share;
        }
        if member == 0 && authority.validator_set_hash != other.validator_set_hash {
            let outsider = PrivateSettlementPhaseSignerV1::new(keys[1 - index][0].clone()).unwrap();
            assert_eq!(
                outsider.priced_availability_share(state, store, &upload, height),
                Err(Rejected)
            );
            assert_custody_files(root, &[]);
        }
        if index == 0 && member == 0 {
            check_upload_refusals(upload, state, store, signer, root, height);
        }
        let share = signer
            .priced_availability_share(state, store, &upload, height)
            .expect("the member persists both verified objects before signing");
        assert_custody_files(root, &["apl1", "apw1"]);
        assert_eq!(
            store.staged_priced_prepare_v1(upload.intent.bundle_id.0, ordinal),
            Ok(None)
        );
        if index == 0 && member == 0 {
            for extension in ["apl1", "apw1"] {
                with_missing_record(root, extension, || {
                    assert_eq!(
                        signer.priced_availability_share(state, store, &upload, height),
                        Err(Rejected)
                    );
                });
            }
            assert_eq!(
                signer.priced_availability_share(state, store, &upload, height),
                Ok(share.clone())
            );
            assert_custody_files(root, &["apl1", "apw1"]);
        }
        share
    });
    // A collector counts a share only once it verifies at its own roster index against
    // the upload it asked about.
    let terms = upload.share_terms().expect("the sponsor's own terms");
    assert_eq!(terms.authority(), &authority);
    for share in &shares {
        let at = authority
            .validators
            .iter()
            .position(|validator| validator == &share.signer)
            .expect("roster member");
        share.verify_member(&terms, at).unwrap();
        assert_eq!(share.verify_member(&terms, (at + 1) % 4), Err(Rejected));
        let mut tampered = share.clone();
        crate::private_settlement::protocol::corrupt_member_signature_for_tests_v1(
            &mut tampered.signature,
            0,
        );
        assert_eq!(tampered.verify_member(&terms, at), Err(Rejected));
        let mut misbound = share.clone();
        misbound.body.shared_bytes -= 1;
        assert_eq!(misbound.verify_member(&terms, at), Err(Rejected));
    }
    let aggregate = |shares: &[PricedAvailabilityShareV1]| {
        PricedAvailabilityCertificateV1::aggregate(&authority, shares)
    };
    assert_eq!(aggregate(&shares[..2]), Err(Rejected));
    let mut duplicate = shares.clone();
    duplicate[1] = duplicate[0].clone();
    assert_eq!(aggregate(&duplicate), Err(Rejected));
    let mut bad = shares.clone();
    crate::private_settlement::protocol::corrupt_member_signature_for_tests_v1(
        &mut bad[1].signature,
        0,
    );
    assert_eq!(aggregate(&bad), Err(Rejected));
    let mut mixed = shares.clone();
    mixed[1].body.shared_bytes -= 1;
    assert_eq!(aggregate(&mixed), Err(Rejected));
    if authority.validator_set_hash != other.validator_set_hash {
        // Keep the exact body and three valid signatures, changing only membership.
        let mut foreign = shares.clone();
        foreign[1] = expected_body
            .sign_after_custody(&keys[1 - index][1])
            .unwrap();
        assert_eq!(aggregate(&foreign), Err(Rejected));
    }
    assert_eq!(
        PricedAvailabilityCertificateV1::aggregate(&other, &shares),
        Err(Rejected)
    );
    let certificate = aggregate(&shares).expect("three member signatures");
    assert_eq!(certificate.verify(&other), Err(Rejected));
    certificate.verify(&authority).unwrap();
    let body = certificate.body;
    assert_eq!(body, expected_body);
    assert_eq!(
        body.local.retention_until_height,
        EXPIRY_HEIGHT + fixture.limits.sidecar_retention_blocks
    );
    assert_eq!(
        body.shared_evidence_digest,
        request.manifest.shared_evidence_digest
    );
    assert_eq!(
        usize::try_from(body.shared_bytes).unwrap(),
        norito::canonical_frame_len(upload.shared).unwrap()
    );
    assert_eq!(
        usize::try_from(body.local.payload_bytes).unwrap(),
        private_settlement_sidecar_material_bytes_len_v1(
            &upload.local.statement,
            &upload.local.apz_proof,
            &upload.local.delta,
            upload.capsule
        )
        .unwrap()
    );
    certificate
}

fn check_foreign_auditor_refusals(
    fixture: &PricedCoreFixtureV1,
    request: &PricedPrepareRequestV1,
    audit: &AuditLegV1,
    other: &AuditLegV1,
    height: u64,
) {
    let index = usize::from(request.leg_ordinal);
    let authority = fixture.authority(&fixture.market, index);
    let pool = fixture.market.sides[index].key();
    let governance = &fixture.ledger.notes.governance[&pool];
    let own = &audit.credentials;
    let foreign = &other.credentials;
    assert_ne!(own.auditor, foreign.auditor);
    assert_ne!(own.signing.public_key(), foreign.signing.public_key());
    assert_ne!(
        audit.policy.body.auditors[0].encryption_key,
        other.policy.body.auditors[0].encryption_key
    );
    // Vary just one credential at a time against a valid local payment.
    // The business evaluator must never receive a foreign auditor's view.
    for (id, signing, hybrid, expected) in [
        (
            &foreign.auditor,
            &own.signing,
            &own.hybrid,
            AuditError::UnauthorizedAuditor,
        ),
        (
            &own.auditor,
            &foreign.signing,
            &own.hybrid,
            AuditError::SigningKeyMismatch,
        ),
        (
            &own.auditor,
            &own.signing,
            &foreign.hybrid,
            AuditError::CapsuleAuthenticationFailed,
        ),
    ] {
        let provider = SoftwarePrivateSettlementAuditorCredentialsV1::new(hybrid.secret(), signing);
        assert_eq!(
            approve_priced_leg_v1(
                &request.manifest,
                &request.local,
                &audit.capsule,
                &audit.policy,
                governance,
                &authority,
                id,
                &provider,
                |_| panic!("unauthorized auditor reached policy evaluation"),
                height,
            ),
            Err(expected)
        );
    }
}

fn audit_leg(
    fixture: &PricedCoreFixtureV1,
    request: &PricedPrepareRequestV1,
    audit: &AuditLegV1,
    other: Option<&AuditLegV1>,
    height: u64,
) -> PrivateSettlementAuditApprovalV1 {
    let index = usize::from(request.leg_ordinal);
    let authority = fixture.authority(&fixture.market, index);
    let pool = fixture.market.sides[index].key();
    let governance = &fixture.ledger.notes.governance[&pool];
    if let Some(other) = other {
        check_foreign_auditor_refusals(fixture, request, audit, other, height);
    }
    let provider = SoftwarePrivateSettlementAuditorCredentialsV1::new(
        audit.credentials.hybrid.secret(),
        &audit.credentials.signing,
    );
    let approve = |request: &PricedPrepareRequestV1,
                   capsule: &PrivateSettlementAuditCapsuleV1,
                   accept: bool| {
        approve_priced_leg_v1(
            &request.manifest,
            &request.local,
            capsule,
            &audit.policy,
            governance,
            &authority,
            &audit.credentials.auditor,
            &provider,
            |plaintext| {
                accept
                    && plaintext.amount == audit.amount
                    && plaintext.leg_ordinal == request.leg_ordinal
            },
            height,
        )
    };
    assert_eq!(
        approve(request, &audit.capsule, false),
        Err(AuditError::PolicyRejected)
    );
    let mut capsule = audit.capsule.clone();
    capsule.ciphertext[0] ^= 1;
    assert_eq!(
        approve(request, &capsule, true),
        Err(AuditError::InvalidView)
    );

    // Rebind even the altered capsule's digest. Authenticated opening still
    // refuses it before the auditor can evaluate plaintext or sign.
    let mut changed = request.clone();
    let local = &mut changed.local;
    local.statement.audit_capsule_digest = capsule.digest().unwrap();
    local.delta.capsule_digest = local.statement.audit_capsule_digest;
    local.delta.statement_digest = local.statement.digest().unwrap();
    changed.shared.leg_statements[index] = local.statement.clone();
    changed.manifest.shared_evidence_digest = changed.shared.digest().unwrap();
    changed.manifest.leg_statement_digests[index] = local.delta.statement_digest;
    let leg = &mut changed.manifest.legs[index];
    leg.delta_digest = local.delta.digest().unwrap();
    leg.payload_digest = private_settlement_sidecar_material_digest_v1(
        &local.statement,
        &local.apz_proof,
        &local.delta,
        &capsule,
    )
    .unwrap();
    assert_eq!(
        approve(&changed, &capsule, true),
        Err(AuditError::CapsuleAuthenticationFailed)
    );
    let approval = approve(request, &audit.capsule, true).expect("governed approval");
    approval.verify(&audit.policy, height).unwrap();
    assert_eq!(approval.body.proof_digest, request.local.delta.proof_digest);
    approval
}

/// Gather both availability quorums before presenting the final manifest to either auditor.
///
/// Every share starts on the committed view at `height`. The last one spans a
/// block, so `state` is at `height + 1` on return.
pub(crate) fn certify_payments(
    fixture: &PricedCoreFixtureV1,
    evidence: &mut PricedEvidenceV1,
    audits: &[AuditLegV1; 2],
    state: &State,
    members: &[IssuingMemberV1],
    height: u64,
    keys: [&[KeyPair]; 2],
) -> [PricedPrepareV1; 2] {
    let certificates = [0, 1].map(|i| {
        certify_leg(
            fixture,
            &evidence.request(i),
            &audits[i],
            state,
            members,
            height,
            keys,
        )
    });
    for (leg, certificate) in evidence.manifest.legs.iter_mut().zip(&certificates) {
        leg.payload_digest = certificate.body.local.payload_digest;
        leg.availability_certificate_digest = certificate.digest().unwrap();
    }
    evidence.manifest.validate().expect("final priced manifest");
    // The coordinator must independently reproduce the fixture's entire public manifest.
    let shared = evidence.shared();
    let assemble = |certificates| {
        super::super::coordinator::priced_manifest_v1(
            &evidence.manifest.intent,
            &fixture.market.config,
            &evidence.authorities,
            &shared,
            evidence
                .deltas
                .each_ref()
                .map(|delta| delta.digest().unwrap()),
            certificates,
        )
    };
    assert_eq!(assemble(&certificates).unwrap(), evidence.manifest);
    let mut substituted = certificates.clone();
    substituted.swap(0, 1);
    assert!(assemble(&substituted).is_err());
    let mut changed = certificates.clone();
    changed[0].body.shared_bytes -= 1;
    assert!(assemble(&changed).is_err());
    check_joint_custody_quota(evidence, audits, &certificates);
    [0, 1].map(|i| PricedPrepareV1 {
        manifest: evidence.manifest.clone(),
        authorities: evidence.authorities.clone(),
        leg_ordinal: u8::try_from(i).unwrap(),
        approvals: vec![audit_leg(
            fixture,
            &evidence.request(i),
            &audits[i],
            (evidence.authorities.rosters.len() == 2).then_some(&audits[1 - i]),
            height,
        )],
        availability: certificates[i].clone(),
    })
}

/// Two legs can share one APX object at a member. Restart must preserve
/// both the independent sponsor charges and the single physical copy.
fn check_joint_custody_quota(
    evidence: &PricedEvidenceV1,
    audits: &[AuditLegV1; 2],
    certificates: &[PricedAvailabilityCertificateV1; 2],
) {
    use crate::private_settlement::sidecar_store::{
        PrivateSettlementSidecarStoreConfigV1 as Config,
        PrivateSettlementSidecarStoreErrorV1 as Error,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let requests = [evidence.request(0), evidence.request(1)];
    let uploads = [0_usize, 1].map(|i| {
        let request = &requests[i];
        PricedAvailabilityRequestV1 {
            intent: &request.manifest.intent,
            authorities: &request.authorities,
            shared: &request.shared,
            local: &request.local,
            capsule: &audits[i].capsule,
            policy: &audits[i].policy,
        }
    });
    let open = |total, max_records, max_bytes| {
        let config = Config::new(total, 32 << 20)
            .unwrap()
            .with_sponsor_quota(max_records, max_bytes)
            .unwrap();
        PrivateSettlementFileSidecarStoreV1::open(root.join("sidecar"), config).unwrap()
    };
    let retain = |i: usize, max_records, max_bytes| {
        open(5, max_records, max_bytes).retain_priced_material_v1(&uploads[i], certificates[i].body)
    };
    // The first pair needs a third slot for its later Prepare record.
    assert_eq!(
        open(2, 1, 32 << 20).retain_priced_material_v1(&uploads[0], certificates[0].body),
        Err(Error::CapacityExceeded)
    );
    {
        let store = open(5, 1, 32 << 20);
        let admit = |i: usize| store.admit_priced_material_v1(&uploads[i], certificates[i].body);
        let pending = admit(0).unwrap();
        assert!(matches!(admit(0), Err(Error::AdmissionPending)));
        assert!(matches!(admit(1), Err(Error::SponsorQuotaExceeded)));
        drop(pending);
        drop(admit(1).unwrap());
    }
    assert_eq!(retain(0, 1, 1), Err(Error::SponsorQuotaExceeded));
    assert_custody_files(root, &[]);
    assert_eq!(retain(0, 1, 32 << 20), Ok(()));
    assert_eq!(retain(0, 1, 1), Ok(()), "a retry has no new charge");
    assert_eq!(retain(1, 1, 32 << 20), Err(Error::SponsorQuotaExceeded));
    assert_custody_files(root, &["apl1", "apw1"]);
    assert_eq!(retain(1, 2, 32 << 20), Ok(()));
    assert_custody_files(root, &["apl1", "apl1", "apw1"]);
    let store = open(5, 2, 32 << 20);
    for (i, cert) in certificates.iter().enumerate() {
        let (held, _) = store
            .priced_material_v1(cert.body.local.bundle_id, u8::try_from(i).unwrap())
            .unwrap();
        assert_eq!(held, cert.body);
    }
    let deadline = certificates[0].body.local.retention_until_height;
    assert_eq!(store.prune(deadline), Ok(0));
    assert_custody_files(root, &["apl1", "apl1", "apw1"]);
    assert_eq!(store.prune(deadline + 1), Ok(2));
    assert_eq!(store.prune(deadline + 1), Ok(0));
    assert_custody_files(root, &[]);
    // Exercise quota reuse on the same store before its next recovery.
    store
        .retain_priced_material_v1(&uploads[0], certificates[0].body)
        .unwrap();
    drop(store);
    assert_eq!(retain(0, 1, 1), Ok(()));
}

/// Exercise the Prepare gate on one member before its first successful vote.
pub(crate) fn check_prepare_refusals(
    fixture: &PricedCoreFixtureV1,
    evidence: &PricedEvidenceV1,
    audit: &AuditLegV1,
    proof: &PricedPrepareV1,
    view: &StateView<'_>,
    member: &IssuingMemberV1,
    height: u64,
) {
    let (store, signer) = member;
    let root = store.root().parent().unwrap();
    let refuse = |request: PricedPrepareV1, at| {
        assert_eq!(
            signer.priced_prepare_vote(view, store, request, at),
            Err(Rejected)
        );
        assert_eq!(
            store.staged_priced_prepare_v1(proof.manifest.intent.bundle_id.0, 0),
            Ok(None)
        );
        assert_custody_files(root, &["apl1", "apw1"]);
    };
    refuse(proof.clone(), height + 1);
    for ordinal in [1, u8::MAX] {
        let mut wrong_leg = proof.clone();
        wrong_leg.leg_ordinal = ordinal;
        refuse(wrong_leg, height);
    }
    // After availability, rebinding the shared wire still leaves the signed
    // certificate tied to the original evidence address.
    let mut flipped = evidence.clone();
    let middle = flipped.apx.len() / 2;
    flipped.apx[middle] ^= 1;
    flipped.rebind(fixture);
    let mut rebound = proof.clone();
    rebound.manifest = flipped.manifest;
    refuse(rebound, height);

    let mut missing = proof.clone();
    missing.approvals.clear();
    refuse(missing, height);
    let mut duplicate = proof.clone();
    duplicate.approvals.push(proof.approvals[0].clone());
    refuse(duplicate, height);
    // The capsule can only come from custody. Corrupt its stored ciphertext
    // while the positive proof verdict and the original inventory are live.
    let file = fs::read_dir(root.join("sidecar/.priced"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "apl1"))
        .unwrap();
    let mut bytes = fs::read(&file).unwrap();
    let offset = bytes
        .windows(64)
        .position(|chunk| chunk == &audit.capsule.ciphertext[..64])
        .unwrap();
    bytes[offset] ^= 1;
    fs::write(&file, &bytes).unwrap();
    refuse(proof.clone(), height);
    bytes[offset] ^= 1;
    fs::write(&file, &bytes).unwrap();
    let mut bad_signature = proof.clone();
    let foreign = KeyPair::from_seed(vec![0xF2; 32], Algorithm::Ed25519);
    bad_signature.approvals[0] = PrivateSettlementAuditApprovalV1::sign(
        proof.approvals[0].body.clone(),
        foreign.private_key(),
    )
    .unwrap();
    refuse(bad_signature, height);
    let mut unbound = proof.clone();
    let mut body = proof.approvals[0].body.clone();
    body.proof_digest = Hash::new(b"another payment proof");
    unbound.approvals[0] =
        PrivateSettlementAuditApprovalV1::sign(body, audit.credentials.signing.private_key())
            .unwrap();
    unbound.approvals[0]
        .verify(&audit.policy, height)
        .expect("valid signature for another proof");
    refuse(unbound, height);

    let authority = fixture.authority(&fixture.market, 0);
    let refuse_certificate = |certificate: PricedAvailabilityCertificateV1| {
        let mut changed = proof.clone();
        changed.manifest.legs[0].availability_certificate_digest = certificate.digest().unwrap();
        changed.availability = certificate;
        refuse(changed, height);
    };
    let mut forged = proof.availability.clone();
    crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
        &mut forged.quorum_signature,
        0,
    );
    refuse_certificate(forged);
    // The altered sizes or deadline have authentic test signatures and the
    // right manifest digest. The member must rebuild the body from custody.
    let mut short_retention = proof.availability.body;
    short_retention.local.retention_until_height -= 1;
    let mut long_retention = proof.availability.body;
    long_retention.local.retention_until_height += 1;
    let mut expiry_only = proof.availability.body;
    expiry_only.local.retention_until_height = EXPIRY_HEIGHT;
    let mut short_local = proof.availability.body;
    short_local.local.payload_bytes -= 1;
    let mut short_shared = proof.availability.body;
    short_shared.shared_bytes -= 1;
    for changed in [
        short_retention,
        long_retention,
        expiry_only,
        short_local,
        short_shared,
    ] {
        let shares = [0_usize, 1, 2]
            .map(|member| changed.sign_after_custody(&fixture.keys[member]).unwrap());
        refuse_certificate(
            PricedAvailabilityCertificateV1::aggregate(&authority, &shares).unwrap(),
        );
    }
}

/// One member of the committee answers first with its genuine share for another upload, or
/// with a retention height of its own. The other three shares still form the certificate.
fn a_share_for_another_upload_does_not_block(suite: Algorithm) {
    use crate::private_swap::tests::{collect_replies, in_roster_order, ml_dsa_committee};

    let (fixture, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let requests = [0, 1].map(|leg| evidence.request(leg));
    let uploads = [0, 1].map(|leg| fixture_upload(&requests[leg], &audits[leg]));
    let routes = requests[0].manifest.routes();
    let bls = [0, 1].map(|leg| fixture.authority(&fixture.market, leg));
    let (ml_dsa_keys, _) = ml_dsa_committee(routes[0]);
    let ml_dsa = routes.map(|route| ml_dsa_committee(route).1);
    let (authorities, keys) = match suite {
        Algorithm::MlDsa => (&ml_dsa, &ml_dsa_keys[..]),
        _ => (&bls, &fixture.keys[..]),
    };
    let catalog = priced_authority_catalog_from_leg_authorities_v1(&routes, authorities).unwrap();
    let authority = &authorities[0];
    let keys = in_roster_order(authority, keys);
    let terms = uploads.each_ref().map(|(upload, _)| {
        PricedAvailabilityRequestV1 {
            authorities: &catalog,
            ..*upload
        }
        .share_terms()
        .unwrap()
    });
    assert_eq!(terms[0].authority(), authority);
    let mut body = uploads[0].1;
    body.local.authority_digest = authority.digest().unwrap();
    // The same committee's genuine share for another bundle.
    let mut foreign = body;
    foreign.local.bundle_id = Hash::new(b"another bundle");
    foreign.local.payload_digest = Hash::new(b"another payment");
    foreign.shared_evidence_digest = Hash::new(b"another price");
    // A genuine share for this upload with a retention height of the member's own.
    let mut longer = body;
    longer.local.retention_until_height += 1;
    let sign =
        |body: PricedAvailabilityBodyV1| keys.map(|key| body.sign_after_custody(key).unwrap());
    let (shares, longer) = (sign(body), sign(longer));
    for (elsewhere, verifies) in [(&sign(foreign), false), (&longer, true)] {
        for faulty in 0..4 {
            let first = &elsewhere[faulty];
            let arrivals = std::iter::once((faulty, first.clone())).chain(
                (0..4)
                    .filter(|member| *member != faulty)
                    .map(|member| (member, shares[member].clone())),
            );
            let quorum = collect_replies(arrivals, |member, share| {
                share
                    .verify_member(&terms[0], member)
                    .is_ok()
                    .then_some(share.body)
            })
            .expect("three members certify one body of this upload");
            let (members, chosen): (Vec<_>, Vec<_>) = quorum.into_iter().unzip();
            assert!(!members.contains(&faulty));
            let certificate = PricedAvailabilityCertificateV1::aggregate(authority, &chosen)
                .expect("the collected quorum forms a certificate");
            assert_eq!(certificate.body, body);
            assert_eq!(certificate.signers_bitmap, 0b1111 ^ (1 << faulty));
            assert_eq!(first.verify_member(&terms[0], faulty).is_ok(), verifies);
        }
    }
    // Two members against two on the one open field certify nothing.
    let split = (0..4).map(|member| {
        let side = if member < 2 { &shares } else { &longer };
        (member, side[member].clone())
    });
    assert!(collect_replies(split, |_, share| Some(share.body)).is_none());

    // Every other field is fixed by the upload, and retention must outlast the expiry.
    assert!(shares[0].verify_member(&terms[1], 0).is_err());
    let stray = Hash::new(b"another field");
    let changes: [fn(&mut PricedAvailabilityBodyV1, Hash); 8] = [
        |body, stray| body.local.bundle_id = stray,
        |body, _| body.local.leg_ordinal = 1,
        |body, stray| body.local.payload_digest = stray,
        |body, _| body.local.payload_bytes += 1,
        |body, _| body.local.authority_context_height += 1,
        |body, stray| body.shared_evidence_digest = stray,
        |body, _| body.shared_bytes += 1,
        |body, _| body.local.retention_until_height = EXPIRY_HEIGHT,
    ];
    for change in changes {
        let mut changed = body;
        change(&mut changed, stray);
        assert_eq!(
            changed
                .sign_after_custody(keys[0])
                .unwrap()
                .verify_member(&terms[0], 0),
            Err(Rejected)
        );
    }
}

#[test]
fn a_bls_share_for_another_upload_does_not_block() {
    a_share_for_another_upload_does_not_block(Algorithm::BlsNormal);
}

#[test]
fn an_ml_dsa_share_for_another_upload_does_not_block() {
    a_share_for_another_upload_does_not_block(Algorithm::MlDsa);
}
