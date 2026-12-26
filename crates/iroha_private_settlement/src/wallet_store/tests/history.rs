//! Wallet replay from certified native cuts over synthetic transitions.

use super::super::test_fixture;
use super::*;
use iroha_data_model::{
    nexus::{
        PrivateSettlementBlsSignatureV1, PrivateSettlementMlDsa65SignatureV1,
        PrivateSettlementPoolStateV1, PrivateSettlementQuorumSignatureV1,
    },
    privacy::PrivacyRootV1,
};

/// Flip one bit of a quorum signature in whichever suite it is.
fn corrupt_quorum(signature: &mut PrivateSettlementQuorumSignatureV1) {
    match signature {
        PrivateSettlementQuorumSignatureV1::BlsNormal(signature) => {
            let mut bytes = signature.as_bytes().to_vec();
            bytes[0] ^= 1;
            *signature =
                PrivateSettlementBlsSignatureV1::try_from_slice(&bytes).expect("same width");
        }
        PrivateSettlementQuorumSignatureV1::MlDsa65(quorum) => {
            let mut bytes = quorum.signatures[0].as_bytes().to_vec();
            bytes[0] ^= 1;
            quorum.signatures[0] =
                PrivateSettlementMlDsa65SignatureV1::try_from_slice(&bytes).expect("same width");
        }
    }
}

const RECIPIENT: PrivateSettlementReceiveKey<'static> = PrivateSettlementReceiveKey {
    view: &[0xA1; 64],
    spending: &[0x91; 32],
};

// Reopen under the original key after every refusal. Check the actual file in addition
// to the cursor, so a rewrite that lost reservations or changed an opening cannot pass.
fn assert_unchanged(root: &tempfile::TempDir, active: &cut::CertifiedPool, original: &[u8]) {
    let wallet = open_wallet(root);
    let cut = active.verified();
    let cursor = wallet
        .pool_cursor(cut.network(), cut.key())
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.height, cursor.epoch, cursor.tree_size),
        (cut.height(), cut.pool().epoch, cut.pool().tree_size)
    );
    assert!(std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap() == original);
}

#[test]
fn stale_skipped_duplicate_and_reordered_receipts_preserve_the_last_good_scan() {
    let label = "wallet-ordered-updates";
    let mut chain = test_fixture::genesis(label);
    let fixture = test_fixture::complete_at_three(label);
    let governance = &fixture.openings[0].governance;
    let mut leaves = test_fixture::initial_commitments(&fixture.authorized[0]).to_vec();
    let activated = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 1),
        &[],
    );
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let state = wallet.directory.path().join(STATE_NAME);
    let activation = activated.verified();
    for funding in [
        vec![],
        vec![leaves[1], leaves[0]],
        vec![leaves[0]; 2],
        vec![leaves[0]],
    ] {
        assert!(
            wallet
                .scan_pool(&activation, &activated.block, &funding, &[], &[])
                .is_err()
        );
        assert!(!state.exists());
    }
    // Matching heights alone do not bind the independently selected certified decision.
    let alternate = cut::certify(
        &mut test_fixture::genesis(label),
        governance,
        cut::pool(governance, &leaves[..1], 1),
        &[],
    );
    assert_eq!(alternate.block.height(), activation.height());
    assert_ne!(alternate.block.context_id(), activation.context_id());
    assert!(matches!(
        wallet.scan_pool(&activation, &alternate.block, &leaves, &[], &[]),
        Err(Error::IncompleteHistory)
    ));
    assert!(!state.exists());
    let cursor = wallet
        .scan_pool(&activation, &activated.block, &leaves, &[], &[])
        .unwrap();
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (2, 1, 2, 0)
    );
    let before = std::fs::read(&state).unwrap();
    let first = fixture.receipt.receipt();
    let first_only = std::slice::from_ref(first);
    leaves.extend_from_slice(&first.legs[0].delta.output_commitments);
    let received = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 2),
        first_only,
    );
    let second = cut::advance(first, 0, &received.proof.pool, None);
    assert_eq!(
        second.legs[0].delta.anchor_root,
        first.legs[0].delta.anchor_root
    );
    assert_eq!(
        second.legs[0].delta.anchor_epoch,
        first.legs[0].delta.anchor_epoch
    );
    leaves.extend_from_slice(&second.legs[0].delta.output_commitments);
    let frontier = cut::pool(governance, &leaves, 3);
    // Certify the same outputs on separate copies of this prefix. A future
    // epoch or a different root at the current epoch must not advance the file.
    let current = &received.proof.pool;
    for (epoch, root_hash) in [
        (frontier.epoch, current.root),
        (current.epoch, activation.pool().root),
    ] {
        let mut anchor = current.clone();
        anchor.epoch = epoch;
        anchor.root = root_hash;
        let spent = second.legs[0].delta.nullifiers[0];
        let updates = [first.clone(), cut::advance(first, 0, &anchor, Some(spent))];
        let fork = cut::certify(&mut chain.clone(), governance, frontier.clone(), &updates);
        let verified = fork.verified();
        verified.verify_receipt(&updates[1]).unwrap();
        assert!(matches!(
            wallet.scan_pool(&verified, &fork.block, &[], &updates, &[RECIPIENT]),
            Err(Error::IncompleteHistory)
        ));
        assert_unchanged(&root, &activated, &before);
    }
    let history = [first.clone(), second.clone()];
    let latest = cut::certify(&mut chain, governance, frontier, &history);
    let head = latest.verified();
    let mut forged = first.clone();
    corrupt_quorum(&mut forged.legs[1].commit.quorum_signature);
    forged.validate_shape().unwrap();
    for updates in [
        vec![],
        vec![first.clone()],
        vec![second.clone()],
        vec![first.clone(), first.clone()],
        vec![second.clone(), first.clone()],
        vec![forged, second.clone()],
    ] {
        assert!(matches!(
            wallet.scan_pool(&head, &latest.block, &[], &updates, &[RECIPIENT]),
            Err(Error::IncompleteHistory)
        ));
        assert_unchanged(&root, &activated, &before);
    }
    // A real certified cut below the independently selected tip has no freshness authority.
    assert!(matches!(
        wallet.scan_pool(
            &received.verified(),
            &latest.block,
            &[],
            first_only,
            &[RECIPIENT]
        ),
        Err(Error::IncompleteHistory)
    ));
    assert_unchanged(&root, &activated, &before);
    let cursor = wallet
        .scan_pool(&head, &latest.block, &[], &history, &[RECIPIENT])
        .unwrap();
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (4, 3, 8, 1)
    );
    let after = std::fs::read(&state).unwrap();
    // Even an internally consistent older proof and tip cannot roll back the local checkpoint.
    assert!(matches!(
        wallet.scan_pool(
            &received.verified(),
            &received.block,
            &[],
            first_only,
            &[RECIPIENT]
        ),
        Err(Error::IncompleteHistory)
    ));
    assert_unchanged(&root, &latest, &after);
}

#[test]
fn certified_frontier_must_match_every_reconstructed_field() {
    let label = "wallet-frontier-equality";
    let mut chain = test_fixture::genesis(label);
    let fixture = test_fixture::complete_at_three(label);
    let governance = &fixture.openings[0].governance;
    let mut leaves = test_fixture::initial_commitments(&fixture.authorized[0]).to_vec();
    let activated = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 1),
        &[],
    );
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    wallet
        .scan_pool(&activated.verified(), &activated.block, &leaves, &[], &[])
        .unwrap();
    let before = std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap();
    let first = fixture.receipt.receipt();
    let updates = std::slice::from_ref(first);
    leaves.extend_from_slice(&first.legs[0].delta.output_commitments);
    let expected = cut::pool(governance, &leaves, 2);
    let substitutions: [fn(&mut PrivateSettlementPoolStateV1); 6] = [
        |pool| pool.version += 1,
        |pool| pool.root = PrivacyRootV1::new([0x99; 32]),
        |pool| pool.epoch += 1,
        |pool| pool.tree_size += 1,
        |pool| pool.leaf.as_mut().unwrap()[0] ^= 1,
        |pool| pool.ommers[0][0] ^= 1,
    ];
    for substitute in substitutions {
        let mut wrong = expected.clone();
        substitute(&mut wrong);
        let signed = cut::certify(&mut chain, governance, wrong, updates);
        assert!(matches!(
            wallet.scan_pool(
                &signed.verified(),
                &signed.block,
                &[],
                updates,
                &[RECIPIENT]
            ),
            Err(Error::IncompleteHistory)
        ));
        assert_unchanged(&root, &activated, &before);
    }
    // Even a correct successor row is insufficient when the history row is missing.
    let missing = cut::certify(&mut chain, governance, expected, &[]);
    assert!(matches!(
        wallet.scan_pool(
            &missing.verified(),
            &missing.block,
            &[],
            updates,
            &[RECIPIENT]
        ),
        Err(Error::IncompleteHistory)
    ));
    assert_unchanged(&root, &activated, &before);
}

#[test]
fn wrong_receive_keys_and_interrupted_publication_cannot_advance_the_cursor() {
    let label = "wallet-interrupted-scan";
    let mut chain = test_fixture::genesis(label);
    let fixture = test_fixture::complete_at_three(label);
    let governance = &fixture.openings[0].governance;
    let mut leaves = test_fixture::initial_commitments(&fixture.authorized[0]).to_vec();
    let activated = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 1),
        &[],
    );
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    wallet
        .scan_pool(&activated.verified(), &activated.block, &leaves, &[], &[])
        .unwrap();
    let before = std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap();
    let first = fixture.receipt.receipt();
    let updates = std::slice::from_ref(first);
    leaves.extend_from_slice(&first.legs[0].delta.output_commitments);
    let received = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 2),
        updates,
    );
    let cut = received.verified();
    assert!(matches!(
        wallet.scan_pool(&cut, &received.block, &[], updates, &[RECIPIENT, RECIPIENT]),
        Err(Error::Binding)
    ));
    assert_unchanged(&root, &activated, &before);
    for wrong in [
        PrivateSettlementReceiveKey {
            view: &[0xB1; 64],
            ..RECIPIENT
        },
        PrivateSettlementReceiveKey {
            spending: &[0xB1; 32],
            ..RECIPIENT
        },
    ] {
        assert!(
            wallet
                .scan_pool(&cut, &received.block, &[], updates, &[wrong])
                .is_err()
        );
        assert_unchanged(&root, &activated, &before);
    }
    let limited = FilePrivateSettlementWallet::open(
        wallet.directory.path(),
        &[61; 32],
        before.len() - AEAD_OVERHEAD,
    )
    .unwrap();
    assert!(matches!(
        limited.scan_pool(&cut, &received.block, &[], updates, &[RECIPIENT]),
        Err(Error::Capacity)
    ));
    assert_unchanged(&root, &activated, &before);
    // Simulate a crash after writing a complete new ciphertext, before its atomic rename.
    let other = tempfile::tempdir().unwrap();
    let copy = open_wallet(&other);
    copy.directory
        .write_atomic(STATE_NAME, &before, PublishMode::CreateNew)
        .unwrap();
    copy.scan_pool(&cut, &received.block, &[], updates, &[RECIPIENT])
        .unwrap();
    let candidate = std::fs::read(copy.directory.path().join(STATE_NAME)).unwrap();
    let staging = ".iroha-fs-713-0.tmp";
    wallet
        .directory
        .write_atomic(staging, &candidate, PublishMode::CreateNew)
        .unwrap();
    drop(wallet);
    assert_unchanged(&root, &activated, &before);
    let reopened = open_wallet(&root);
    let cursor = reopened
        .scan_pool(&cut, &received.block, &[], updates, &[RECIPIENT])
        .unwrap();
    assert!(!reopened.directory.path().join(staging).exists());
    assert_eq!(
        (
            cursor.height,
            cursor.epoch,
            cursor.tree_size,
            cursor.spendable
        ),
        (3, 2, 5, 1)
    );
}

#[test]
fn positive_sponsor_reimbursement_survives_reopen_and_zero_change_stays_unspendable() {
    let label = "wallet-reimbursement";
    let fixture = test_fixture::complete_for(label);
    let governance = &fixture.openings[0].governance;
    let funding = test_fixture::initial_commitments(&fixture.authorized[0]);
    let mut leaves = funding.to_vec();
    let receipt = fixture.receipt.receipt();
    leaves.extend_from_slice(&receipt.legs[0].delta.output_commitments);
    let history = std::slice::from_ref(receipt);
    let signed = cut::certify(
        &mut test_fixture::genesis(label),
        governance,
        cut::pool(governance, &leaves, 2),
        history,
    );
    let cut = signed.verified();
    let cover = PrivateSettlementReceiveKey {
        view: &[0xA2; 64],
        spending: &[0x92; 32],
    };
    let sponsor = PrivateSettlementReceiveKey {
        view: &[0xA3; 64],
        spending: &[0x93; 32],
    };
    let keys = [cover, sponsor];
    for (selected, spendable) in [(&keys[..1], 0), (&keys[1..], 1), (&keys[..], 1)] {
        let root = tempfile::tempdir().unwrap();
        let cursor = open_wallet(&root)
            .scan_pool(&cut, &signed.block, &funding, history, selected)
            .unwrap();
        assert_eq!(cursor.spendable, spendable);
        let saved = open_wallet(&root)
            .pool_cursor(cut.network(), cut.key())
            .unwrap()
            .unwrap();
        assert_eq!(saved.spendable, spendable);
        assert_eq!(saved.tree_size, 5);
    }
}

#[test]
fn watched_outputs_require_their_original_reconciliation_before_later_scans() {
    let mut chain = test_fixture::genesis("wallet-watched-receipt");
    let (mut originals, manifest) = test_fixture::original_materials(chain.network_id(), 2, 4);
    let owner = test_fixture::authorize_original(&manifest.proof_intent(), 0, &mut originals[0]);
    let governance = &originals[0].pool_governance.clone();
    let mut leaves = test_fixture::initial_commitments(&owner).to_vec();
    let activation = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 1),
        &[],
    );
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    wallet
        .scan_pool(&activation.verified(), &activation.block, &leaves, &[], &[])
        .unwrap();
    // The inactive input commitment binds the exact bundle. Recreating the
    // audit policy here could change the funding tree under the receipt.
    let mut fixture = test_fixture::complete_materials(&mut chain, originals, manifest);
    assert!(fixture.receipt.receipt().legs[0].delta.anchor_root == activation.proof.pool.root);
    stage_complete(&wallet, &mut fixture);
    wallet
        .watch_outputs(&fixture.intent, 0, &[RECIPIENT])
        .unwrap();
    let round = [83; 32];
    claim_complete(&wallet, &fixture, round);
    let pending = std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap();
    drop(wallet);

    // The scan has every canonical row at H4, including the successful H3 receipt,
    // but only original settlement cleanup owns the encrypted receive credential.
    let receipt = fixture.receipt.receipt();
    leaves.extend_from_slice(&receipt.legs[0].delta.output_commitments);
    let updates = std::slice::from_ref(receipt);
    let head = cut::certify(
        &mut chain,
        governance,
        cut::pool(governance, &leaves, 2),
        updates,
    );
    let cut = head.verified();
    assert_eq!(cut.height(), 4);
    cut.verify_receipt(receipt).unwrap();
    let wallet = open_wallet(&root);
    assert!(matches!(
        wallet.scan_pool(&cut, &head.block, &[], updates, &[]),
        Err(Error::IncompleteHistory)
    ));
    assert_unchanged(&root, &activation, &pending);
    wallet
        .reconcile_verified(round, &fixture.prepared, &fixture.receipt)
        .unwrap();
    drop(wallet);
    let wallet = open_wallet(&root);
    let cursor = wallet
        .pool_cursor(cut.network(), cut.key())
        .unwrap()
        .unwrap();
    assert_eq!((cursor.height, cursor.spendable), (2, 0));
    // A different receipt for the same intent must not consume a watched key.
    let mut substituted = receipt.clone();
    corrupt_quorum(&mut substituted.legs[1].commit.quorum_signature);
    let changed = cut::certify(
        &mut chain,
        governance,
        head.proof.pool.clone(),
        std::slice::from_ref(&substituted),
    );
    changed.verified().verify_receipt(&substituted).unwrap();
    let before = std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap();
    assert!(matches!(
        wallet.scan_pool(
            &changed.verified(),
            &changed.block,
            &[],
            &[substituted],
            &[]
        ),
        Err(Error::IncompleteHistory)
    ));
    assert_unchanged(&root, &activation, &before);
    let cursor = wallet
        .scan_pool(&cut, &head.block, &[], updates, &[])
        .unwrap();
    assert_eq!((cursor.height, cursor.spendable), (4, 1));
}
