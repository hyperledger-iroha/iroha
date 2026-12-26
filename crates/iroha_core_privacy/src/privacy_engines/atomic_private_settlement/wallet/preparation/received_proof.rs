//! Exercise both genuine APZ1 proofs on one pool. The process harness separately
//! checks certified execution, file publication and reservation recovery.

use super::*;
use crate::privacy_engines::{
    atomic_private_settlement::{
        test_fixtures::{
            aps_sidecar_material_fixture_v1, authorize_output_view_keys, authorize_payer_inputs,
            encryption_opening,
        },
        verify_atomic_private_settlement_v1,
    },
    ivm_private_note::ivm_private_hybrid_recipient_public_key_v1,
    proof_managed_accumulator::{
        ProofManagedFrontierPartsV1, append_proof_managed_commitments_v1,
        build_proof_managed_frontier_v1, private_settlement_funding_path_v1,
    },
};

#[test]
fn received_payment_proves_against_the_advanced_frontier_after_reopen() {
    let fixture = aps_sidecar_material_fixture_v1();
    let mut manifest = fixture.sidecar.manifest.clone();
    let network = manifest.network_id;
    let pool = manifest.legs[0].pool_id;
    let ns = PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id: pool,
            program_id: atomic_private_settlement_program_id_v1().unwrap(),
        }),
    );
    // The fixture supplies initial funding only. Neither its placeholder proof
    // nor any of its initial authentication paths enter the two proof attempts.
    // Reuse this exact fixture's policy, bundle and controller identities. A
    // second fixture could carry a different auditor encryption key.
    let mut original = fixture.plaintext.clone();
    let secrets = Zeroizing::new([[0x81; 32], [0x82; 32]]);
    let nullifiers = prepare_atomic_private_settlement_authorization_inputs_v1(
        &manifest.proof_intent(),
        0,
        &mut original.inputs,
        &secrets,
    )
    .unwrap();
    authorize_payer_inputs(&mut original, &nullifiers, &fixture.accounts.payer);
    let mut reserve = original.inputs[0].clone();
    reserve.rho[0] ^= 1;
    prepare_atomic_private_settlement_funding_note_v1(&mut reserve).unwrap();
    let mut origin = [original.inputs[0].commitment, reserve.commitment];
    let initial = AtomicPrivateSettlementAuthorizedWalletLegV1::new(
        original,
        plan_atomic_private_settlement_initial_inputs_v1(pool, origin, *secrets).unwrap(),
    );
    origin.sort_unstable();
    let mut frontier = build_proof_managed_frontier_v1(ns, &origin).unwrap();
    let prove = |manifest: &AtomicPrivateSettlementV1,
                 leg: AtomicPrivateSettlementAuthorizedWalletLegV1,
                 old: &ProofManagedFrontierPartsV1,
                 epoch: u64| {
        let bindings =
            inspect_atomic_private_settlement_authorized_leg_v1(&manifest.proof_intent(), 0, &leg)
                .unwrap();
        let mut plain = leg.plaintext;
        let mut statement = fixture.sidecar.payload.statement.clone();
        statement.bundle_id = manifest.bundle_id;
        statement.authority_context_height = manifest.authority_context_height;
        statement.anchor_root = old.root;
        statement.anchor_epoch = epoch;
        statement.nullifiers = bindings.nullifiers.to_vec();
        statement.audit_input_commitment = bindings.audit_input_commitment;
        statement.audit_plaintext_commitment = bindings.audit_plaintext_commitment;
        statement.encrypted_outputs = prepare_outputs_from_bound_context_v1(
            &mut rand::rngs::SysRng,
            &statement,
            &mut plain.outputs,
        )
        .unwrap();
        statement.output_commitments = plain.outputs.iter().map(|o| o.note.commitment).collect();
        let policy = &fixture.sidecar.policy;
        let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
            &Zeroizing::new(norito::encode_canonical(&plain).unwrap()),
            PrivateSettlementAuditAadV1 {
                bundle_id: statement.bundle_id,
                authority_context_height: statement.authority_context_height,
                plaintext_commitment: statement.audit_plaintext_commitment,
                ..fixture.sidecar.payload.audit_capsule.aad
            },
            policy,
            &mut rand::rngs::SysRng,
        )
        .unwrap();
        statement.audit_capsule_digest = capsule.digest().unwrap();
        let mut bundle = encode_atomic_private_settlement_wallet_bundle_v1(
            "received",
            manifest,
            &statement,
            &capsule,
            policy,
            &plain,
            &leg.inputs,
        )
        .unwrap();
        let prepared = consume_atomic_private_settlement_wallet_bundle_v1(
            &mut bundle,
            "received",
            manifest,
            &statement,
            &capsule,
            policy,
            *network.as_bytes(),
            manifest.authority_context_height,
        )
        .unwrap();
        assert!(bundle.iter().all(|byte| *byte == 0));
        verify_atomic_private_settlement_v1(
            manifest,
            &statement,
            *network.as_bytes(),
            manifest.authority_context_height,
            &prepared.proof,
        )
        .unwrap();
        // In this sequential fixture the execution head still equals the proof anchor.
        // Execution computes the successor after verification.
        let next = append_proof_managed_commitments_v1(
            ns,
            old.tree_size,
            old.leaf,
            &old.ommers,
            old.root,
            &statement.output_commitments,
        )
        .unwrap();
        (statement, next)
    };
    let (first, first_frontier) = prove(&manifest, initial, &frontier, 1);
    assert!(first.anchor_root == frontier.root);
    assert_eq!(first.anchor_epoch, 1);
    let mut received: Option<AtomicPrivateSettlementReceivedNoteV1> = None;
    for output in &first.encrypted_outputs {
        let path = private_settlement_funding_path_v1(
            ns,
            frontier.tree_size,
            frontier.leaf,
            &frontier.ommers,
            frontier.root,
            output.commitment,
        )
        .unwrap();
        if let Some(note) = received.as_mut() {
            note.update_prior_path(&path).unwrap();
        } else {
            let note = AtomicPrivateSettlementReceivedNoteV1::decrypt(
                network,
                pool,
                output,
                &[0xa1; 64],
                &[0x91; 32],
                &path,
            )
            .unwrap()
            .unwrap();
            let stored = note.encode_secret().unwrap();
            drop(note);
            received = Some(AtomicPrivateSettlementReceivedNoteV1::decode_secret(stored).unwrap());
        }
        frontier = append_proof_managed_commitments_v1(
            ns,
            frontier.tree_size,
            frontier.leaf,
            &frontier.ommers,
            frontier.root,
            &[output.commitment],
        )
        .unwrap();
    }
    assert!(frontier == first_frontier);
    let note = received.unwrap();
    note.verify_membership(network, pool, frontier.tree_size, frontier.root)
        .unwrap();
    assert!(note.commitment() == first.output_commitments[0]);
    let nullifier = note.nullifier();
    manifest.authority_context_height += 1;
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    let second = note
        .authorize::<AtomicPrivateSettlementPreparationErrorV1>(
            &manifest.proof_intent(),
            0,
            |inputs, nullifiers| {
                let mut plain = fixture.plaintext.clone();
                plain.bundle_id = manifest.bundle_id;
                plain.inputs = inputs;
                std::mem::swap(&mut plain.payer, &mut plain.recipient);
                plain.amount = plain.inputs[0].value - plain.sponsor_reimbursement_amount;
                plain.outputs[0].note.value = plain.amount;
                for (i, output) in plain.outputs.iter_mut().enumerate() {
                    let slot = u8::try_from(i).unwrap();
                    output.recipient_view_key =
                        ivm_private_hybrid_recipient_public_key_v1(&[0xc1 + slot; 64]).unwrap();
                    output.encryption_opening = encryption_opening(0x60 + slot);
                    output.note.spending_authority =
                        derive_note_authority_v1(&[0xd1 + slot; 32]).unwrap();
                    output.note.rho[0] ^= 1;
                    output.note.blinding[0] ^= 1;
                }
                let keys = &fixture.accounts;
                authorize_payer_inputs(&mut plain, &nullifiers, &keys.recipient);
                authorize_output_view_keys(
                    &mut plain,
                    [&keys.payer, &keys.recipient, &keys.sponsor],
                );
                Ok(plain)
            },
        )
        .unwrap();
    assert!(second.plaintext.inputs[0].commitment == first.output_commitments[0]);
    let (second, completed) = prove(&manifest, second, &frontier, 2);
    assert!(second.anchor_root == first_frontier.root);
    assert_eq!(second.anchor_epoch, 2);
    assert!(second.nullifiers[0] == nullifier);
    assert!(
        second
            .nullifiers
            .iter()
            .all(|n| !first.nullifiers.contains(n))
    );
    let mut leaves = origin.to_vec();
    for statement in [&first, &second] {
        leaves.extend(statement.encrypted_outputs.iter().map(|o| o.commitment));
    }
    assert_eq!(completed.tree_size, 8);
    assert!(completed == build_proof_managed_frontier_v1(ns, &leaves).unwrap());
}
