//! Encrypted custody of synthetic settlements under genuine native finality.
use super::super::test_fixture::{self, Fixture};
use super::*;
use iroha_core_privacy::privacy_engines::ivm_private_note::ivm_private_hybrid_recipient_public_key_v1;
use iroha_data_model::{nexus::PrivateSettlementReceiptV1, privacy::PrivacyCommitmentV1};

const LABEL: &str = "private-wallet-pool-reuse";

fn receive(slot: usize) -> PrivateSettlementReceiveKey<'static> {
    const VIEWS: [[u8; 64]; 6] = [
        [0xa1; 64], [0xa2; 64], [0xa3; 64], [0xa4; 64], [0xa5; 64], [0xa6; 64],
    ];
    const SPEND: [[u8; 32]; 3] = [[0x91; 32], [0x92; 32], [0x93; 32]];
    PrivateSettlementReceiveKey {
        view: &VIEWS[slot],
        spending: &SPEND[slot % 3],
    }
}

fn leaves(
    funding: &[PrivacyCommitmentV1],
    receipts: &[PrivateSettlementReceiptV1],
) -> Vec<PrivacyCommitmentV1> {
    let mut leaves = funding.to_vec();
    for receipt in receipts {
        leaves.extend_from_slice(&receipt.legs[0].delta.output_commitments);
    }
    leaves
}

fn index(wallet: &FilePrivateSettlementWallet) -> Vec<u8> {
    std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap()
}

fn opening(fixture: &Fixture, ordinal: usize) -> PrivateSettlementRestrictedOpening {
    PrivateSettlementRestrictedOpening {
        governance: fixture.openings[ordinal].governance.clone(),
        policy: fixture.openings[ordinal].policy.clone(),
    }
}

#[test]
fn received_note_checks_public_class_before_signing_or_reserving() {
    use iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};

    let first = test_fixture::complete_for(LABEL);
    let funding = test_fixture::initial_commitments(&first.authorized[0]);
    let governance = &first.openings[0].governance;
    assert_eq!(first.openings[0].policy.body.capsule_padding, KiB16);
    let receipts = std::slice::from_ref(first.receipt.receipt());
    let pool = cut::pool(governance, &leaves(&funding, receipts), 2);
    let mut terms = first.terms[0].clone();
    std::mem::swap(&mut terms.payer, &mut terms.recipient);
    terms.amount -= terms.reimbursement;
    for class in [KiB64, KiB16] {
        let root = tempfile::tempdir().unwrap();
        let wallet = open_wallet(&root);
        let certified = cut::certify_with_padding(
            &mut test_fixture::genesis(LABEL),
            governance,
            pool.clone(),
            receipts,
            Some(class),
        );
        let head = certified.verified();
        let cursor = wallet
            .scan_pool(&head, &certified.block, &funding, receipts, &[receive(0)])
            .unwrap();
        assert_eq!(cursor.spendable, 1);
        let mut intent = first.intent.clone();
        intent.material.authority_context_height = head.height();
        intent.material.expiry_height = head.height() + 2;
        intent.bundle_id = intent.computed_bundle_id().unwrap();
        let before = index(&wallet);
        let mut called = false;
        let result = wallet.stage_received(
            &head,
            &certified.block,
            receipts[0].legs[0].delta.output_commitments[0],
            &intent,
            0,
            &terms,
            opening(&first, 0),
            |_, _| {
                called = true;
                Err(eyre::eyre!("controller declined"))
            },
        );
        assert!(matches!(result, Err(Error::Binding)));
        assert_eq!(called, class == KiB16);
        assert!(before == index(&wallet));
    }
}

pub(super) fn reopen_and_spend() {
    let first = test_fixture::complete_for(LABEL);
    let funding = test_fixture::initial_commitments(&first.authorized[0]);
    let governance = &first.openings[0].governance;
    let original = first.receipt.receipt();
    let pool = cut::pool(
        governance,
        &leaves(&funding, std::slice::from_ref(original)),
        2,
    );
    let mut chain = test_fixture::genesis(LABEL);
    let initial = cut::certify(
        &mut chain,
        governance,
        pool.clone(),
        std::slice::from_ref(original),
    );
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let initial_cut = initial.verified();
    let cursor = wallet
        .scan_pool(
            &initial_cut,
            &initial.block,
            &funding,
            std::slice::from_ref(original),
            &[receive(0)],
        )
        .unwrap();
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (2, 2, 5, 1)
    );
    assert!(!format!("{cursor:?}").contains("spendable"));
    let backup = index(&wallet);
    for secret in [&receive(0).view[..], &receive(0).spending[..]] {
        assert!(!backup.windows(secret.len()).any(|bytes| bytes == secret));
    }
    drop(wallet);
    let next = cut::advance(original, 0, &pool, None);
    let receipts = [original.clone(), next.clone()];
    let updated = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves(&funding, &receipts), 3),
        &receipts,
    );
    let head = updated.verified();
    let wallet = open_wallet(&root);
    assert_eq!(
        wallet.pool_cursor(head.network(), head.key()).unwrap(),
        Some(cursor)
    );
    let cursor = wallet
        .scan_pool(&head, &updated.block, &[], std::slice::from_ref(&next), &[])
        .unwrap();
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (3, 3, 8, 1)
    );
    drop(wallet);
    let reopened = open_wallet(&root);
    let mut terms = first.terms[0].clone();
    std::mem::swap(&mut terms.payer, &mut terms.recipient);
    terms.amount -= terms.reimbursement;
    let mut plaintext = first.authorized[0].plaintext().clone();
    plaintext.inputs.clear();
    plaintext.payer = terms.payer.clone();
    plaintext.recipient = terms.recipient.clone();
    plaintext.amount = terms.amount;
    plaintext.settlement_expiry_height = head.height() + 2;
    plaintext.outputs[0].note.value = terms.amount;
    for (slot, output) in (0_u8..).zip(&mut plaintext.outputs) {
        output.recipient_view_key =
            ivm_private_hybrid_recipient_public_key_v1(&[0xd0 + slot; 64]).unwrap();
        output.note.rho = [0x60 + slot; 32];
        output.note.blinding = [0x70 + slot; 32];
        output.encryption_opening.ephemeral_secret = [0x80 + slot; 32];
    }
    let reimbursement = plaintext.reimbursement_terms_commitment().unwrap();
    let make_intent = |height, expiry| {
        PrivateSettlementProofIntentV1::new(
            first.intent.network_id,
            height,
            expiry,
            first.intent.sponsor().clone(),
            first
                .intent
                .sponsor_policy()
                .expect("bound sponsor")
                .cloned(),
            first.intent.public_fee_intent.clone(),
            reimbursement,
            first.intent.reimbursement_leg_ordinal,
            first.intent.legs.clone(),
        )
        .unwrap()
    };
    let second = make_intent(head.height(), plaintext.settlement_expiry_height);
    assert_eq!(second.sponsor(), first.intent.sponsor());
    assert_eq!(
        second.sponsor_policy().unwrap(),
        first.intent.sponsor_policy().unwrap()
    );
    plaintext.bundle_id = second.bundle_id;
    let commitment = original.legs[0].delta.output_commitments[0];
    let before_signing = index(&reopened);
    for (amount, reimbursement, memo_len) in [
        (0, terms.reimbursement, 0),
        (terms.amount, 0, 0),
        (terms.amount + 1, terms.reimbursement, 0),
        (u128::MAX, terms.reimbursement, 0),
        (
            terms.amount,
            terms.reimbursement,
            PRIVATE_SETTLEMENT_MAX_AUDIT_MEMO_BYTES_V1 + 1,
        ),
    ] {
        let mut impossible = terms.clone();
        impossible.amount = amount;
        impossible.reimbursement = reimbursement;
        impossible.memo.resize(memo_len, 0);
        assert!(matches!(
            reopened.stage_received(
                &head,
                &updated.block,
                commitment,
                &second,
                0,
                &impossible,
                opening(&first, 0),
                |_, _| panic!("invalid or unaffordable terms reached the controller")
            ),
            Err(Error::Binding)
        ));
    }
    assert!(matches!(
        reopened.stage_received(
            &head,
            &updated.block,
            commitment,
            &second,
            0,
            &terms,
            opening(&first, 0),
            |_, _| Err(eyre::eyre!("controller declined"))
        ),
        Err(Error::Binding)
    ));
    assert!(index(&reopened) == before_signing);
    let stage = |wallet: &FilePrivateSettlementWallet| {
        wallet.stage_received(
            &head,
            &updated.block,
            commitment,
            &second,
            0,
            &terms,
            opening(&first, 0),
            |inputs, nullifiers| {
                let mut plaintext = plaintext.clone();
                plaintext.inputs = inputs;
                let payer = KeyPair::from_seed(vec![0x39; 32], Algorithm::Ed25519);
                let recipient = KeyPair::from_seed(vec![0x38; 32], Algorithm::Ed25519);
                let sponsor = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
                authorize_payer_inputs(&mut plaintext, &nullifiers, &payer);
                authorize_output_view_keys(&mut plaintext, [&recipient, &payer, &sponsor]);
                Ok(plaintext)
            },
        )
    };
    stage(&reopened).unwrap();
    let leg = reopened
        .reserve_or_reopen([84; 32], &second, 0, &terms)
        .expect("payment two needs the actual received input after restart");
    assert!(leg.plaintext().inputs[0].commitment == commitment);
    assert!(leg.plaintext().inputs[0].value == first.terms[0].amount);
    assert!(!leg.plaintext().inputs[1].active && leg.plaintext().inputs[1].value == 0);
    let spent = leg.plaintext().payer_authorization.body.inputs[0].nullifier;
    drop(leg);
    let reserved = index(&reopened);
    reopened
        .stage_received(
            &head,
            &updated.block,
            commitment,
            &second,
            0,
            &terms,
            opening(&first, 0),
            |_, _| panic!("a retry must reopen the original authorization"),
        )
        .unwrap();
    assert!(index(&reopened) == reserved);
    assert_eq!(
        reopened
            .pool_cursor(head.network(), head.key())
            .unwrap()
            .unwrap()
            .spendable,
        0
    );
    let later = make_intent(head.height(), second.expiry_height + 1);
    assert!(matches!(
        reopened.stage_received(
            &head,
            &updated.block,
            commitment,
            &later,
            0,
            &terms,
            opening(&first, 0),
            |_, _| panic!("reserved input signed twice")
        ),
        Err(Error::InputReserved)
    ));
    assert!(index(&reopened) == reserved);

    // The same authorization can be recovered from the pre-advance backup.
    // The only update material supplied on this branch is the public suffix.
    let recovered = tempfile::tempdir().unwrap();
    let restored = open_wallet(&recovered);
    restored
        .directory
        .write_atomic(STATE_NAME, &backup, PublishMode::CreateNew)
        .unwrap();
    assert!(matches!(stage(&restored), Err(Error::IncompleteHistory)));
    let caught_up = restored
        .scan_pool(&head, &updated.block, &[], &receipts[1..], &[])
        .unwrap();
    assert_eq!(caught_up, cursor);
    stage(&restored).unwrap();
    drop(restored);
    let resumed = open_wallet(&recovered)
        .reserve_or_reopen([84; 32], &second, 0, &terms)
        .unwrap();
    assert!(resumed.plaintext().inputs[0].commitment == commitment);
    assert!(resumed.plaintext().payer_authorization.body.inputs[0].nullifier == spent);
    drop(resumed);

    // A later authenticated receipt spends the restored note. The active wallet
    // still requires verified terminal cleanup for its outstanding reservation.
    let advanced = cut::advance(&next, 0, head.pool(), Some(spent));
    let receipts = [original.clone(), next, advanced];
    let final_pool = cut::pool(governance, &leaves(&funding, &receipts), 4);
    let latest = cut::certify(&mut chain, governance, final_pool.clone(), &receipts);
    let latest_cut = latest.verified();
    assert!(matches!(
        reopened.scan_pool(&head, &latest.block, &[], &[], &[]),
        Err(Error::IncompleteHistory)
    ));
    assert!(index(&reopened) == reserved);
    let restored = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&restored);
    wallet
        .directory
        .write_atomic(STATE_NAME, &backup, PublishMode::CreateNew)
        .unwrap();
    assert!(matches!(
        wallet.stage_received(
            &initial_cut,
            &latest.block,
            commitment,
            &second,
            0,
            &terms,
            opening(&first, 0),
            |_, _| panic!("stale backup signed")
        ),
        Err(Error::IncompleteHistory)
    ));
    assert!(matches!(
        wallet.scan_pool(&latest_cut, &latest.block, &[], &receipts[2..], &[]),
        Err(Error::IncompleteHistory)
    ));
    assert!(index(&wallet) == backup);
    let spent_cursor = wallet
        .scan_pool(&latest_cut, &latest.block, &[], &receipts[1..], &[])
        .unwrap();
    assert_eq!(
        (
            spent_cursor.height,
            spent_cursor.epoch,
            spent_cursor.tree_size
        ),
        (4, 4, 11)
    );
    assert_eq!(spent_cursor.spendable, 0);
    drop(wallet);
    let wallet = open_wallet(&restored);
    assert_eq!(
        wallet.pool_cursor(head.network(), head.key()).unwrap(),
        Some(spent_cursor)
    );
    let retry = make_intent(latest_cut.height(), latest_cut.height() + 2);
    assert!(matches!(
        wallet.stage_received(
            &latest_cut,
            &latest.block,
            commitment,
            &retry,
            0,
            &terms,
            opening(&first, 0),
            |_, _| panic!("restored spent input signed")
        ),
        Err(Error::Missing)
    ));
    for _ in 0..3 {
        let expired = cut::certify(&mut chain, governance, final_pool.clone(), &receipts);
        let cursor = reopened
            .pool_cursor(head.network(), head.key())
            .unwrap()
            .unwrap();
        reopened
            .scan_pool(
                &expired.verified(),
                &expired.block,
                &[],
                if cursor.epoch == 3 {
                    &receipts[2..]
                } else {
                    &[]
                },
                &[],
            )
            .unwrap();
    }
    drop(reopened);
    let reopened = open_wallet(&root);
    let expired_cursor = reopened
        .pool_cursor(head.network(), head.key())
        .unwrap()
        .unwrap();
    assert_eq!(expired_cursor.height, spent_cursor.height + 3);
    assert_eq!(expired_cursor.epoch, spent_cursor.epoch);
    assert_eq!(expired_cursor.tree_size, spent_cursor.tree_size);
    assert_eq!(expired_cursor.spendable, 0);
    let pending = reopened.load().unwrap().0;
    assert!(pending.inputs.reservations[0].pending.is_some());
    assert_eq!(pending.inputs.reservations[0].round, Some([84; 32]));
}

#[test]
fn verified_consumption_preserves_change_keys_until_certified_replay() {
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let mut first = test_fixture::complete_at_three(LABEL);
    let governance = &first.openings[1].governance;
    let funding = test_fixture::initial_commitments(&first.authorized[1]);
    let mut chain = test_fixture::genesis(LABEL);
    let initial = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &funding, 1),
        &[],
    );
    let cut = initial.verified();
    let start = wallet
        .scan_pool(&cut, &initial.block, &funding, &[], &[])
        .unwrap();
    assert_eq!((start.tree_size, start.spendable), (2, 0));
    let branch_opening = opening(&first, 1);
    stage_complete(&wallet, &mut first);
    let conflicting_request = |store: &FilePrivateSettlementWallet| {
        store.stage_received(
            &cut,
            &initial.block,
            first.receipt.receipt().legs[1].delta.output_commitments[1],
            &first.intent,
            1,
            &first.terms[1],
            PrivateSettlementRestrictedOpening {
                governance: branch_opening.governance.clone(),
                policy: branch_opening.policy.clone(),
            },
            |_, _| panic!("an already staged or closed original reached the controller"),
        )
    };
    assert!(matches!(conflicting_request(&wallet), Err(Error::Binding)));
    assert!(
        wallet
            .watch_outputs(&first.intent, 1, &[receive(0)])
            .is_err()
    );
    let watch = [receive(4), receive(5)];
    wallet.watch_outputs(&first.intent, 1, &watch).unwrap();
    let bytes = index(&wallet);
    wallet.watch_outputs(&first.intent, 1, &watch).unwrap();
    assert!(index(&wallet) == bytes);
    claim_complete(&wallet, &first, [83; 32]);
    let pending = index(&wallet);
    let rejected = tempfile::tempdir().unwrap();
    let alternative = open_wallet(&rejected);
    alternative
        .directory
        .write_atomic(STATE_NAME, &pending, PublishMode::CreateNew)
        .unwrap();
    let abort = test_fixture::abort_at(
        &first,
        LABEL,
        3,
        iroha_data_model::nexus::PrivateSettlementAbortReasonV1::ParticipantRejected,
    )
    .unwrap();
    alternative
        .release_verified_abort([83; 32], &first.prepared, &abort)
        .unwrap();
    drop(alternative);
    let released = open_wallet(&rejected);
    assert!(matches!(
        conflicting_request(&released),
        Err(Error::Aborted)
    ));
    let state = released.load().unwrap().0;
    assert!(state.watches.is_empty());
    assert!(
        state
            .inputs
            .reservations
            .iter()
            .all(|r| r.pending.is_none() && r.input_ids.is_empty())
    );
    assert_eq!(
        released.pool_cursor(cut.network(), cut.key()).unwrap(),
        Some(start)
    );
    let lock = wallet.writer().unwrap();
    assert!(matches!(
        wallet.reconcile_verified([83; 32], &first.prepared, &first.receipt),
        Err(Error::Busy)
    ));
    drop(lock);
    assert!(index(&wallet) == pending);
    drop(wallet);
    let wallet = open_wallet(&root);
    wallet
        .reconcile_verified([83; 32], &first.prepared, &first.receipt)
        .unwrap();
    let after = index(&wallet);
    drop(wallet);
    let wallet = open_wallet(&root);
    wallet
        .reconcile_verified([83; 32], &first.prepared, &first.receipt)
        .unwrap();
    assert!(index(&wallet) == after);
    assert_eq!(
        wallet.pool_cursor(cut.network(), cut.key()).unwrap(),
        Some(start)
    );
    assert_eq!(wallet.load().unwrap().0.watches.len(), 1);
    let receipt = first.receipt.receipt();
    let mut leaves = funding.to_vec();
    leaves.extend_from_slice(&receipt.legs[1].delta.output_commitments);
    let updates = std::slice::from_ref(receipt);
    let head = cut::certify(
        &mut chain,
        &branch_opening.governance,
        cut::pool(&branch_opening.governance, &leaves, 2),
        updates,
    );
    let cursor = wallet
        .scan_pool(&head.verified(), &head.block, &[], updates, &[])
        .unwrap();
    assert!(wallet.load().unwrap().0.watches.is_empty());
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (3, 2, 5, 1)
    );
    let state = wallet.load().unwrap().0;
    assert!(
        state
            .inputs
            .reservations
            .iter()
            .all(|row| matches!(row.completion, Some(Completion::Consumed(_))))
    );
}
