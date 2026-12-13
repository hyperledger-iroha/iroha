//! Real native QCs and controller/committee signatures over synthetic proof bytes/execution.
//! This fixture qualifies wallet custody and receipt binding, never STARK proving or World execution.

use super::*;
use iroha::client::Client;
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    self as native,
    test_fixtures::{
        ApsSettlementAccountsV1, ApsSidecarMaterialFixtureV1,
        aps_sidecar_material_fixture_with_accounts_v1, authorize_output_view_keys,
        authorize_payer_inputs,
    },
};
use iroha_core_privacy::privacy_engines::ivm_private_note::ivm_private_recipient_public_key_v1;
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    block::{
        BlockSignatures,
        builder::BlockBuilder,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    isi::private_settlement::{AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1},
    nexus::*,
    privacy::{PrivacyCommitmentV1, PrivacyPoolIdV1},
    query::CommittedTransaction,
    sumeragi_finality::{SumeragiFinalityProof, test_fixtures::NativeFinalityFixture},
    transaction::{TransactionBuilder, TransactionResult},
};
use std::{collections::BTreeMap, time::Duration};

pub struct Fixture {
    pub intent: PrivateSettlementProofIntentV1,
    pub terms: Vec<PrivateSettlementBusinessTerms>,
    pub openings: Vec<PrivateSettlementRestrictedOpening>,
    pub authorized: Vec<AtomicPrivateSettlementAuthorizedWalletLegV1>,
    pub prepared: PrivateSettlementRequest,
    pub receipt: VerifiedPrivateSettlementReceipt,
}

fn aggregate(keys: &[KeyPair], bytes: &[u8]) -> Vec<u8> {
    let signatures = keys[..3]
        .iter()
        .map(|key| {
            Signature::try_new(key.private_key(), bytes)
                .unwrap()
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    iroha_crypto::bls_normal_aggregate_signatures(
        &signatures.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .unwrap()
}
fn phase(
    manifest: &AtomicPrivateSettlementV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    keys: &[KeyPair],
    ordinal: u8,
    kind: PrivateSettlementPhaseV1,
    prepared: Hash,
) -> PrivateSettlementPhaseCertificateV1 {
    let leg = &manifest.legs[usize::from(ordinal)];
    let body = PrivateSettlementPhaseBodyV1 {
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest.manifest_digest().unwrap(),
        leg_ordinal: ordinal,
        route: leg.route,
        delta_digest: leg.delta_digest,
        authority_digest: authority.digest().unwrap(),
        prepared_bundle_digest: prepared,
        phase: kind,
        authority_context_height: manifest.authority_context_height,
        expiry_height: manifest.expiry_height,
    };
    PrivateSettlementPhaseCertificateV1 {
        authority_catalog_index: ordinal,
        signers_bitmap: 0b0111,
        aggregate_signature: aggregate(keys, &body.signature_preimage().unwrap()),
        body,
    }
}

pub fn complete() -> Fixture {
    complete_for("private-wallet-all-leg-cleanup")
}

pub(super) fn genesis(label: &str) -> NativeFinalityFixture {
    // A chain label alone does not change signed genesis or its network identity.
    // Bind this fixture's distinct context into the actual signed genesis metadata.
    NativeFinalityFixture::start_with_genesis_extension(
        label,
        *Hash::new(label.as_bytes()).as_ref(),
        Vec::new(),
    )
}

pub(super) fn original_materials(
    network: iroha_data_model::NetworkId,
    height: u64,
    expiry: u64,
) -> (Vec<ApsSidecarMaterialFixtureV1>, AtomicPrivateSettlementV1) {
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            PrivateSettlementCapsulePaddingV1::KiB16,
        )
    };
    original_materials_with_accounts(network, height, expiry, [canonical(), canonical()])
}

/// The two original legs with leg `i` signed by `legs[i].0` under an audit policy revision
/// fixing the capsule class `legs[i].1`. That class need not fit the leg: each core fixture is
/// built, and seals its own sample capsule, under the largest class, which every leg fits, and
/// that policy is then replaced here by the leg's revision, with every binding of its digest.
/// With the canonical Ed25519 accounts and `KiB16` for both legs this is [`original_materials`].
pub(super) fn original_materials_with_accounts(
    network: iroha_data_model::NetworkId,
    height: u64,
    expiry: u64,
    legs: [(ApsSettlementAccountsV1, PrivateSettlementCapsulePaddingV1); 2],
) -> (Vec<ApsSidecarMaterialFixtureV1>, AtomicPrivateSettlementV1) {
    let classes = legs.each_ref().map(|(_, class)| *class);
    let mut originals = (0_u8..)
        .zip(legs)
        .map(|(ordinal, (accounts, _))| {
            aps_sidecar_material_fixture_with_accounts_v1(
                1,
                ordinal,
                accounts,
                PrivateSettlementCapsulePaddingV1::KiB256,
            )
        })
        .collect::<Vec<_>>();
    let mut manifest = originals[0].sidecar.manifest.clone();
    manifest.network_id = network;
    manifest.authority_context_height = height;
    manifest.expiry_height = expiry;
    manifest.reimbursement_leg_ordinal = 0;
    manifest.fee_intent_digest = manifest.computed_fee_intent_digest().unwrap();
    for (index, original) in (0_u8..).zip(originals.iter_mut()) {
        let position = usize::from(index);
        let mut policy = original.sidecar.policy.body.clone();
        policy.activation_height = 1;
        policy.capsule_padding = classes[position];
        original.sidecar.policy = PrivateSettlementAuditPolicyV1::new(policy).unwrap();
        let governance = &original.pool_governance.body;
        original.pool_governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            governance.route,
            PrivacyPoolIdV1::new([0x27 + index; 32]),
            governance.asset_definition_id.clone(),
            governance.asset_binding_salt,
            &original.sidecar.policy,
            PrivateSettlementPoolGovernanceLifecycleV1 {
                activation_height: 1,
                ..governance.lifecycle
            },
        )
        .unwrap();
        let plaintext = &mut original.plaintext;
        plaintext.network_id = manifest.network_id;
        plaintext.settlement_expiry_height = manifest.expiry_height;
        plaintext.fee_intent_digest = manifest.fee_intent_digest;
        plaintext.pool_id = original.pool_governance.body.pool_id;
        plaintext.policy_references = vec![original.pool_governance.governance_digest];
        // Every output has its own one-time view key across the whole bundle,
        // including the inactive cover output. Re-sign these exact keys below.
        for (slot, output) in (0_u8..).zip(plaintext.outputs.iter_mut()) {
            let view_secret = Zeroizing::new([0xA1 + (index * 3 + slot); 32]);
            output.recipient_view_key = ivm_private_recipient_public_key_v1(&view_secret).unwrap();
        }
        if index == 1 {
            plaintext.sponsor_reimbursement_amount = 0;
            plaintext.outputs[1].note.active = true;
            plaintext.outputs[1].note.value = 5;
            plaintext.outputs[1].note.dummy_domain = None;
            plaintext.outputs[2].note.active = false;
            plaintext.outputs[2].note.value = 0;
            plaintext.outputs[2].note.dummy_domain =
                Some(Hash::new(b"wallet fixture inactive sponsor"));
        }
        let mut leg = original.sidecar.manifest.legs[position];
        leg.pool_id = plaintext.pool_id;
        leg.asset_binding_commitment = plaintext.asset_binding_commitment().unwrap();
        leg.audit_policy_digest = original.sidecar.policy.policy_digest;
        manifest.legs[position] = leg;
    }
    manifest.reimbursement_terms_commitment = originals[0]
        .plaintext
        .reimbursement_terms_commitment()
        .unwrap();
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    (originals, manifest)
}

pub(super) fn authorize_original(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: u8,
    original: &mut ApsSidecarMaterialFixtureV1,
) -> AtomicPrivateSettlementAuthorizedWalletLegV1 {
    // The leg's own signers: the canonical seeds, under the algorithms the fixture chose.
    let ApsSettlementAccountsV1 {
        payer,
        recipient,
        sponsor,
    } = original.accounts.clone();
    let plaintext = &mut original.plaintext;
    plaintext.bundle_id = intent.bundle_id;
    let spending = Zeroizing::new([[0x81; 32], [0x82; 32]]);
    let nullifiers = native::prepare_atomic_private_settlement_authorization_inputs_v1(
        intent,
        ordinal,
        &mut plaintext.inputs,
        &spending,
    )
    .unwrap();
    authorize_payer_inputs(plaintext, &nullifiers, &payer);
    authorize_output_view_keys(plaintext, [&recipient, &payer, &sponsor]);
    for output in &mut plaintext.outputs {
        output.note.commitment = PrivacyCommitmentV1::new([0; 32]);
        output.note.memo_digest = [0; 32];
    }
    let commitments = core::array::from_fn(|slot| plaintext.inputs[slot].commitment);
    let inputs = native::plan_atomic_private_settlement_initial_inputs_v1(
        plaintext.pool_id,
        commitments,
        *spending,
    )
    .unwrap();
    AtomicPrivateSettlementAuthorizedWalletLegV1::new(plaintext.clone(), inputs)
}

pub(super) fn initial_commitments(
    authorized: &AtomicPrivateSettlementAuthorizedWalletLegV1,
) -> [PrivacyCommitmentV1; 2] {
    let mut commitments =
        core::array::from_fn(|slot| authorized.plaintext().inputs[slot].commitment);
    commitments.sort_unstable();
    commitments
}

pub(super) fn complete_for(label: &str) -> Fixture {
    complete_on_chain(&mut genesis(label))
}

pub(super) fn complete_at_three(label: &str) -> Fixture {
    let mut chain = genesis(label);
    let block = chain.block_with_submitted_work(chain.next_header());
    chain.certify(block);
    complete_on_chain(&mut chain)
}

fn complete_on_chain(chain: &mut NativeFinalityFixture) -> Fixture {
    let height = chain.latest().height();
    let (originals, manifest) = original_materials(chain.network_id(), height, height + 2);
    complete_materials(chain, originals, manifest)
}

pub(super) fn complete_materials(
    chain: &mut NativeFinalityFixture,
    mut originals: Vec<ApsSidecarMaterialFixtureV1>,
    mut manifest: AtomicPrivateSettlementV1,
) -> Fixture {
    assert_eq!(manifest.authority_context_height, chain.latest().height());
    let mut independent = chain.verifier();
    let sponsor = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
    let intent = manifest.proof_intent();
    let mut terms = Vec::new();
    let mut openings = Vec::new();
    let mut authorized = Vec::new();
    let mut payloads = Vec::new();
    for (index, original) in originals.iter_mut().enumerate() {
        let ordinal = u8::try_from(index).unwrap();
        let owner = authorize_original(&intent, ordinal, original);
        let plaintext = &mut original.plaintext;
        let (_, inspected) =
            native::encode_atomic_private_settlement_reservation_v1(&intent, ordinal, &owner)
                .unwrap();
        terms.push(PrivateSettlementBusinessTerms {
            asset: plaintext.asset_definition_id.clone(),
            payer: plaintext.payer.clone(),
            recipient: plaintext.recipient.clone(),
            amount: plaintext.amount,
            reimbursement: plaintext.sponsor_reimbursement_amount,
            memo: plaintext.memo.clone(),
        });
        openings.push(PrivateSettlementRestrictedOpening {
            governance: original.pool_governance.clone(),
            policy: original.sidecar.policy.clone(),
        });
        authorized.push(owner);
        let mut payload = original.sidecar.payload.clone();
        let statement = &mut payload.statement;
        statement.network_id = manifest.network_id;
        statement.bundle_id = manifest.bundle_id;
        statement.authority_context_height = manifest.authority_context_height;
        statement.expiry_height = manifest.expiry_height;
        statement.pool_id = manifest.legs[index].pool_id;
        statement.asset_binding_commitment = manifest.legs[index].asset_binding_commitment;
        statement.audit_policy_digest = manifest.legs[index].audit_policy_digest;
        statement.fee_intent_digest = manifest.fee_intent_digest;
        statement.reimbursement_terms_commitment = manifest.reimbursement_terms_commitment;
        statement.reimbursement_leg_ordinal = manifest.reimbursement_leg_ordinal;
        statement.nullifiers = inspected.nullifiers.to_vec();
        statement.audit_plaintext_commitment = inspected.audit_plaintext_commitment;
        statement.audit_input_commitment = inspected.audit_input_commitment;
        let mut rng = iroha_crypto::rng_from_seed_slice(&[0x50 + ordinal; 32]);
        statement.encrypted_outputs = native::prepare_atomic_private_settlement_outputs_v1(
            &mut rng,
            &manifest,
            statement,
            &mut plaintext.outputs,
        )
        .unwrap();
        statement.output_commitments = plaintext
            .outputs
            .iter()
            .map(|output| output.note.commitment)
            .collect();
        let transition = native::plan_atomic_private_settlement_bootstrap_v1(
            statement.pool_id,
            core::array::from_fn(|slot| plaintext.inputs[slot].commitment),
            core::array::from_fn(|slot| statement.output_commitments[slot]),
            [[0x81; 32], [0x82; 32]],
        )
        .unwrap();
        statement.old_root = transition.old_root;
        statement.new_root = transition.new_root;
        payload.delta.old_root = transition.old_root;
        payload.delta.new_root = transition.new_root;
        assert_eq!(
            plaintext.commitment().unwrap(),
            inspected.audit_plaintext_commitment
        );
        let bytes = Zeroizing::new(norito::encode_canonical(plaintext).unwrap());
        payload.audit_capsule = native::audit::seal_private_settlement_audit_capsule_v1_with_rng(
            &bytes,
            PrivateSettlementAuditAadV1 {
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                leg_ordinal: ordinal,
                route: statement.route,
                authority_digest: original.sidecar.authority.digest().unwrap(),
                authority_context_height: manifest.authority_context_height,
                audit_policy_digest: statement.audit_policy_digest,
                audit_key_epoch: statement.audit_key_epoch,
                plaintext_commitment: statement.audit_plaintext_commitment,
            },
            &original.sidecar.policy,
            &mut rng,
        )
        .unwrap();
        statement.audit_capsule_digest = payload.audit_capsule.digest().unwrap();
        // Proof bytes and execution below are explicitly synthetic. Every cryptographic
        // ownership, encryption and finality check exercised by wallet cleanup remains real.
        payload.delta.bundle_id = manifest.bundle_id;
        payload.delta.pool_id = statement.pool_id;
        payload.delta.asset_binding_commitment = statement.asset_binding_commitment;
        payload.delta.statement_digest = statement.digest().unwrap();
        payload.delta.nullifiers = statement.nullifiers.clone();
        payload.delta.output_commitments = statement.output_commitments.clone();
        payload.delta.encrypted_outputs = statement.encrypted_outputs.clone();
        payload.delta.capsule_digest = statement.audit_capsule_digest;
        payload.delta.audit_policy_digest = statement.audit_policy_digest;
        payload.delta.audit_key_epoch = statement.audit_key_epoch;
        payload.delta.validate_against(statement).unwrap();
        payload.availability.body.network_id = manifest.network_id;
        payload.availability.body.bundle_id = manifest.bundle_id;
        payload.availability.body.authority_context_height = manifest.authority_context_height;
        payload.availability.body.payload_digest = payload.payload_digest().unwrap();
        payload.availability.body.payload_bytes = payload
            .sidecar_material_bytes_len()
            .unwrap()
            .try_into()
            .unwrap();
        payload.availability.aggregate_signature = aggregate(
            &original.validator_keys,
            &payload.availability.signature_preimage().unwrap(),
        );
        manifest.legs[index].delta_digest = payload.delta.digest().unwrap();
        manifest.legs[index].payload_digest = payload.payload_digest().unwrap();
        manifest.legs[index].availability_certificate_digest =
            payload.availability.digest().unwrap();
        payloads.push(payload);
    }
    assert_eq!(
        payloads
            .iter()
            .flat_map(|payload| payload
                .delta
                .encrypted_outputs
                .iter()
                .map(|output| output.recipient))
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        6,
        "every real leg and cover output requires a distinct one-time recipient"
    );
    manifest.validate().unwrap();
    let materials = originals
        .iter()
        .zip(&payloads)
        .map(|(original, payload)| {
            native::test_fixtures::aps_provisional_material_fixture_v1(
                &manifest,
                &original.sidecar.policy,
                &original.sidecar.authority,
                payload,
            )
        })
        .collect::<Vec<_>>();
    let endpoints = vec![
        (0..4)
            .map(|index| format!("http://wallet-fixture-{index}.invalid/")
                .parse()
                .unwrap())
            .collect();
        2
    ];
    let prepared = PrivateSettlementRequest::new(
        materials,
        endpoints,
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
    )
    .unwrap();
    let authorities = originals
        .iter()
        .map(|original| original.sidecar.authority.clone())
        .collect::<Vec<_>>();
    let prepare_certificates = (0_u8..)
        .zip(&originals)
        .map(|(index, original)| {
            phase(
                &manifest,
                &original.sidecar.authority,
                &original.validator_keys,
                index,
                PrivateSettlementPhaseV1::Prepare,
                Hash::prehashed([0; 32]),
            )
        })
        .collect::<Vec<_>>();
    let barrier = Client::build_private_settlement_prepare_barrier_v1(
        manifest.clone(),
        &authorities,
        payloads.iter().map(|p| p.delta.clone()).collect(),
        prepare_certificates.clone(),
    )
    .unwrap();
    let legs = (0_u8..)
        .zip(&originals)
        .map(|(index, original)| PrivateSettlementLegReceiptV1 {
            delta: payloads[usize::from(index)].delta.clone(),
            prepare: prepare_certificates[usize::from(index)].clone(),
            commit: phase(
                &manifest,
                &original.sidecar.authority,
                &original.validator_keys,
                index,
                PrivateSettlementPhaseV1::Commit,
                barrier.prepared_bundle_digest,
            ),
        })
        .collect();
    let bundle = PrivateSettlementCommitBundleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs,
    };
    let header = chain.next_header();
    let mut tx = TransactionBuilder::new(
        manifest.network_id,
        manifest.sponsor().clone(),
        manifest.public_fee_intent.clone(),
    )
    .with_instructions([FinalizeAtomicPrivateSettlementV1::new(bundle)]);
    tx.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(tx.sign(sponsor.private_key()));
    let mut block = builder.build(BlockSignatures::default());
    block
        .set_execution_outputs(
            vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: 0,
                result: TransactionResult::new(Ok(Vec::new())),
                completions: Vec::new(),
            })],
            0,
            BTreeMap::new(),
            Vec::new(),
            AxtPolicySnapshot::default(),
            BTreeSet::new(),
            &ExecutionOutputLimits {
                max_outputs: 16,
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 32 * 1024 * 1024,
                max_executed_wire_bytes: 32 * 1024 * 1024,
            },
        )
        .unwrap();
    let authenticated = independent.verify(&chain.certify(block)).unwrap();
    let block = authenticated.block();
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let (index, _) = block.network_output_at(0).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    let evidence = CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: iroha_crypto::HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    };
    let receipt =
        VerifiedPrivateSettlementReceipt::verify_recovered(&authenticated, &barrier, evidence)
            .unwrap();
    Fixture {
        intent,
        terms,
        openings,
        authorized,
        prepared,
        receipt,
    }
}

pub fn verified_abort(fixture: &Fixture, label: &str) -> VerifiedPrivateSettlementAbort {
    abort_at(
        fixture,
        label,
        2,
        PrivateSettlementAbortReasonV1::ParticipantRejected,
    )
    .unwrap()
}

pub(crate) fn abort_at(
    fixture: &Fixture,
    label: &str,
    height: u64,
    reason: PrivateSettlementAbortReasonV1,
) -> Result<VerifiedPrivateSettlementAbort, iroha::client::PrivateSettlementReceiptError> {
    verify_abort_history(
        fixture,
        label,
        &abort_history(fixture, label, height, reason),
    )
}

pub(super) fn abort_history(
    fixture: &Fixture,
    label: &str,
    height: u64,
    reason: PrivateSettlementAbortReasonV1,
) -> Vec<SumeragiFinalityProof> {
    // Alternative fixture branch at the same independently pinned genesis, not an Abort
    // after a successful settlement. The synthetic outputs do not claim World execution.
    let mut chain = genesis(label);
    let mut history = Vec::new();
    assert!(height >= 2);
    while chain.latest().height() + 1 < height {
        let block = chain.block_with_submitted_work(chain.next_header());
        history.push(chain.certify(block));
    }
    let manifest = &fixture.receipt.receipt().manifest;
    assert_eq!(chain.network_id(), manifest.network_id);
    let sponsor = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
    let header = chain.next_header();
    let mut transaction = TransactionBuilder::new(
        manifest.network_id,
        manifest.sponsor().clone(),
        manifest.public_fee_intent.clone(),
    )
    .with_instructions([AbortAtomicPrivateSettlementV1::new(
        manifest.clone(),
        reason,
    )]);
    transaction.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction.sign(sponsor.private_key()));
    let mut block = builder.build(BlockSignatures::default());
    block
        .set_execution_outputs(
            vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: 0,
                result: TransactionResult::new(Ok(Vec::new())),
                completions: Vec::new(),
            })],
            0,
            BTreeMap::new(),
            Vec::new(),
            AxtPolicySnapshot::default(),
            BTreeSet::new(),
            &ExecutionOutputLimits {
                max_outputs: 16,
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 32 * 1024 * 1024,
                max_executed_wire_bytes: 32 * 1024 * 1024,
            },
        )
        .unwrap();
    history.push(chain.certify(block));
    history
}

pub(super) fn verify_abort_history(
    fixture: &Fixture,
    label: &str,
    history: &[SumeragiFinalityProof],
) -> Result<VerifiedPrivateSettlementAbort, iroha::client::PrivateSettlementReceiptError> {
    let mut independent = genesis(label).verifier();
    let (terminal, prefix) = history.split_last().expect("original Abort proof");
    for proof in prefix {
        independent.verify(proof).unwrap();
    }
    let authenticated = independent.verify(terminal).unwrap();
    let manifest = &fixture.receipt.receipt().manifest;
    let block = authenticated.block();
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let (index, _) = block.network_output_at(0).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    let evidence = CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: iroha_crypto::HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    };
    VerifiedPrivateSettlementAbort::verify_recovered(&authenticated, manifest, evidence)
}
