//! Original encrypted record publication, crash reconciliation and conflicts.

use super::*;
use crate::sumeragi::pq_beacon::ceremony;
use iroha_data_model::sumeragi_finality::{
    pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};
use norito::core::DecodeAllocationUsage;

fn setup() -> (RoundV1, Vec<KeyPair>, tempfile::TempDir, PrivateDirectory) {
    let round = NativeFinalityFixture::start_pq_beacon("pq-beacon-storage").pq_beacon_round();
    let root = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(root.path().join("private")).unwrap();
    (round, fixture::validators(), root, dir)
}

#[test]
fn pq_beacon_storage_adds_late_seats_after_restart_without_replacing_early_deliveries() {
    let (round, validators, root, dir) = setup();
    let custody = ceremony::generate_keypair().unwrap();
    let keys = (0..4)
        .map(|_| ceremony::generate_keypair().unwrap())
        .collect::<Vec<_>>();
    let registrations = validators
        .iter()
        .zip(&keys)
        .map(|(signer, key)| ceremony::register(&round, signer, key).unwrap())
        .collect::<Vec<_>>();
    let dealer = &validators[0];

    // Seat 1 deliberately signs a copy of seat 2's public key before seat 2
    // reaches this dealer. It never returns a receipt or learns the secret.
    let copied = || {
        let public_key = registrations[2].public_key.clone();
        let message = round.recipient_message(1, &public_key).unwrap();
        RecipientV1 {
            seat: 1,
            public_key,
            signature: ceremony::sign(&round, &validators[1], 1, &message).unwrap(),
        }
    };
    let first = deal(&dir, &round, dealer, &custody, &[copied()]).unwrap();
    let leaf = format!("{}.norito", name(&round, 0, None));
    let sent_leaf = format!("{}.norito", sent_name(&round, 0, 1));
    let vault_bytes = dir.read(&leaf, MAX_VAULT_BYTES).unwrap();
    let vault = DealerVault::recover(&vault_bytes, &round, 0, &custody).unwrap();
    assert_eq!(vault.envelopes.len(), validators.len());
    assert_eq!(vault.commitment, first[0].commitment);
    let network = round
        .delivery_binding(&vault.commitment, 1, custody.public_key())
        .unwrap();
    assert!(transport::open(custody.secret_key(), &network, &vault.envelopes[1]).is_err());
    let snapshot = dir
        .open_retained_private(&sent_leaf)
        .unwrap()
        .snapshot()
        .unwrap();
    let original = dir.read(&sent_leaf, MAX_SENT_BYTES).unwrap();
    drop(dir);

    let dir = PrivateDirectory::open(root.path().join("private")).unwrap();
    let late = [
        registrations[2].clone(),
        registrations[0].clone(),
        registrations[3].clone(),
    ];
    let deliveries = deal(&dir, &round, dealer, &custody, &late).unwrap();
    assert_eq!(deliveries.len(), round.quorum());
    assert_eq!(
        first[0].recipient.public_key,
        deliveries[0].recipient.public_key
    );
    assert_ne!(first[0].envelope, deliveries[0].envelope);
    for (recipient, delivery) in late.iter().zip(&deliveries) {
        let seat = usize::from(recipient.seat);
        assert_eq!(delivery.recipient, *recipient);
        assert_eq!(delivery.commitment, first[0].commitment);
        assert_eq!(delivery.signature, first[0].signature);
        let (_, receipt) = receive(&dir, &round, &validators[seat], &keys[seat], delivery).unwrap();
        assert_eq!(receipt.seat, recipient.seat);
    }
    let reordered = [late[2].clone(), copied(), late[1].clone(), late[0].clone()];
    assert_eq!(
        deal(&dir, &round, dealer, &custody, &reordered).unwrap(),
        [
            deliveries[2].clone(),
            first[0].clone(),
            deliveries[1].clone(),
            deliveries[0].clone()
        ]
    );
    let replacement = ceremony::generate_keypair().unwrap();
    let changed = ceremony::register(&round, &validators[1], &replacement).unwrap();
    assert!(matches!(
        deal(&dir, &round, dealer, &custody, &[changed]),
        Err(StorageError::Conflict)
    ));
    assert!(matches!(
        deal(&dir, &round, dealer, &replacement, &late),
        Err(StorageError::Conflict)
    ));
    let mut forged = copied();
    forged.signature[0] ^= 1;
    assert!(deal(&dir, &round, dealer, &custody, &[forged]).is_err());
    assert_eq!(
        dir.read(&leaf, MAX_VAULT_BYTES).unwrap().as_slice(),
        vault_bytes.as_slice()
    );
    assert_eq!(
        dir.read(&sent_leaf, MAX_SENT_BYTES).unwrap().as_slice(),
        original.as_slice()
    );
    assert_eq!(
        dir.open_retained_private(&sent_leaf)
            .unwrap()
            .snapshot()
            .unwrap(),
        snapshot
    );
}

#[test]
fn pq_beacon_storage_refuses_equivocation_before_publishing_another_seat() {
    let (round, validators, _root, dir) = setup();
    let custody = ceremony::generate_keypair().unwrap();
    let a = ceremony::generate_keypair().unwrap();
    let b = ceremony::generate_keypair().unwrap();
    let dealer = &validators[1];
    let original = ceremony::register(&round, &validators[0], &a).unwrap();
    let late = ceremony::register(&round, &validators[2], &b).unwrap();
    let mut forged = original.clone();
    forged.signature[0] ^= 1;
    assert!(deal(&dir, &round, dealer, &custody, &[forged]).is_err());
    let vault_leaf = format!("{}.norito", name(&round, 1, None));
    assert!(
        dir.read_optional(&vault_leaf, MAX_VAULT_BYTES)
            .unwrap()
            .is_none()
    );
    let vault_as_recipient = ceremony::register(&round, &validators[1], &custody).unwrap();
    assert!(deal(&dir, &round, dealer, &custody, &[vault_as_recipient]).is_err());
    let first = deal(
        &dir,
        &round,
        dealer,
        &custody,
        std::slice::from_ref(&original),
    )
    .unwrap();
    let replacement = ceremony::generate_keypair().unwrap();
    let changed = ceremony::register(&round, &validators[0], &replacement).unwrap();
    for conflicting in [
        vec![late.clone(), changed],
        vec![late.clone(), late.clone()],
    ] {
        assert!(deal(&dir, &round, dealer, &custody, &conflicting).is_err());
    }
    let unsent = format!("{}.norito", sent_name(&round, 1, 2));
    assert!(
        dir.read_optional(&unsent, MAX_SENT_BYTES)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        deal(&dir, &round, dealer, &custody, &[original]).unwrap(),
        first
    );

    // A surviving seat publication prevents a fresh draw even if both vault files vanish.
    assert!(dir.remove_private(&vault_leaf).unwrap());
    assert!(
        dir.remove_private(format!("{}.sha384", name(&round, 1, None)))
            .unwrap()
    );
    assert!(deal(&dir, &round, dealer, &custody, &[late]).is_err());
    assert!(
        dir.read_optional(&vault_leaf, MAX_VAULT_BYTES)
            .unwrap()
            .is_none()
    );
}

#[test]
fn pq_beacon_storage_authenticates_vault_and_publication_before_reconciling_pins() {
    let (round, validators, root, dir) = setup();
    let custody = ceremony::generate_keypair().unwrap();
    let keys = ceremony::generate_keypair().unwrap();
    let recipients = [ceremony::register(&round, &validators[2], &keys).unwrap()];
    let signer = &validators[1];
    let original = deal(&dir, &round, signer, &custody, &recipients).unwrap();
    let stem = name(&round, 1, None);
    let leaf = format!("{stem}.norito");
    let pin = format!("{stem}.sha384");
    let sent_stem = sent_name(&round, 1, 2);
    let sent_leaf = format!("{sent_stem}.norito");
    let sent_pin = format!("{sent_stem}.sha384");
    let vault = dir.read(&leaf, MAX_VAULT_BYTES).unwrap();
    let sent = dir.read(&sent_leaf, MAX_SENT_BYTES).unwrap();

    let interrupted = PrivateDirectory::open_or_create(root.path().join("interrupted")).unwrap();
    interrupted
        .write_atomic(&leaf, &vault, PublishMode::CreateNew)
        .unwrap();
    interrupted
        .write_atomic(&sent_leaf, &sent, PublishMode::CreateNew)
        .unwrap();
    assert_eq!(
        deal(&interrupted, &round, signer, &custody, &recipients).unwrap(),
        original
    );
    assert_eq!(
        interrupted.read(&pin, PIN_BYTES).unwrap().as_slice(),
        pin_digest(&vault).as_slice()
    );
    assert_eq!(
        interrupted.read(&sent_pin, PIN_BYTES).unwrap().as_slice(),
        pin_digest(&sent).as_slice()
    );

    // A damaged unserved row also invalidates the dealer's original local signature.
    let corrupt = PrivateDirectory::open_or_create(root.path().join("corrupt")).unwrap();
    let mut altered: DealerVault = norito::decode_canonical(&vault).unwrap();
    altered.envelopes[3][0] ^= 1;
    let changed = norito::encode_canonical(&altered).unwrap();
    corrupt
        .write_atomic(&leaf, &changed, PublishMode::CreateNew)
        .unwrap();
    assert!(deal(&corrupt, &round, signer, &custody, &recipients).is_err());
    assert_eq!(
        corrupt.read(&leaf, MAX_VAULT_BYTES).unwrap().as_slice(),
        changed.as_slice()
    );
    assert!(corrupt.read_optional(&pin, PIN_BYTES).unwrap().is_none());

    let bad_seat = PrivateDirectory::open_or_create(root.path().join("bad-seat")).unwrap();
    bad_seat
        .write_atomic(&leaf, &vault, PublishMode::CreateNew)
        .unwrap();
    let mut altered: StoredDelivery = norito::decode_canonical(&sent).unwrap();
    altered.delivery.envelope[0] ^= 1;
    let changed = norito::encode_canonical(&altered).unwrap();
    bad_seat
        .write_atomic(&sent_leaf, &changed, PublishMode::CreateNew)
        .unwrap();
    assert!(deal(&bad_seat, &round, signer, &custody, &recipients).is_err());
    assert!(
        bad_seat
            .read_optional(&sent_pin, PIN_BYTES)
            .unwrap()
            .is_none()
    );

    // A canonical vault that is too long is refused by the read bound. The decoder repeats
    // the bound on its own input and refuses before it charges any element.
    let oversized = PrivateDirectory::open_or_create(root.path().join("oversized")).unwrap();
    let mut altered: DealerVault = norito::decode_canonical(&vault).unwrap();
    while norito::canonical_frame_len(&altered).unwrap() <= MAX_VAULT_BYTES {
        let envelope = altered.envelopes[0].clone();
        altered.envelopes.push(envelope);
    }
    let changed = norito::encode_canonical(&altered).unwrap();
    assert!(norito::decode_canonical::<DealerVault>(&changed).is_ok());
    oversized
        .write_atomic(&leaf, &changed, PublishMode::CreateNew)
        .unwrap();
    assert!(matches!(
        deal(&oversized, &round, signer, &custody, &recipients),
        Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::InvalidInput
            && error.to_string() == "file exceeds the read bound"
    ));
    assert!(oversized.read_optional(&pin, PIN_BYTES).unwrap().is_none());
    let recover = |bytes: &[u8]| {
        ceremony::tests::measured(|| DealerVault::recover(bytes, &round, 1, &custody))
    };
    let (refused, charged) = recover(&changed);
    assert!(matches!(refused, Err(StorageError::Invalid)));
    assert_eq!(charged, DecodeAllocationUsage::default());
    let (accepted, charged) = recover(&vault);
    assert!(accepted.is_ok());
    assert_ne!(charged, DecodeAllocationUsage::default());

    // Losing an already pinned seat cannot authorize another encapsulation.
    assert!(dir.remove_private(&sent_leaf).unwrap());
    assert!(deal(&dir, &round, signer, &custody, &recipients).is_err());
    assert!(
        dir.read_optional(&sent_leaf, MAX_SENT_BYTES)
            .unwrap()
            .is_none()
    );
    assert!(interrupted.remove_private(&leaf).unwrap());
    assert!(deal(&interrupted, &round, signer, &custody, &recipients).is_err());
    assert!(
        interrupted
            .read_optional(&leaf, MAX_VAULT_BYTES)
            .unwrap()
            .is_none()
    );
}

#[test]
fn pq_beacon_storage_restores_only_the_original_encrypted_row_for_the_exact_slot_and_seats() {
    let (round, validators, root, dir) = setup();
    let signer = &validators[2];
    let keys = ceremony::generate_keypair().unwrap();
    let recipients = [ceremony::register(&round, signer, &keys).unwrap()];
    let original = ceremony::deal(&round, &validators[0], &recipients).unwrap();
    let delivery = &original[0];
    assert!(restore(&dir, &round, signer, &keys, 0).is_err());
    let (_, receipt) = receive(&dir, &round, signer, &keys, delivery).unwrap();
    assert_eq!(receipt.seat, 2);
    let stem = name(&round, 0, Some(2));
    let leaf = format!("{stem}.norito");
    let bytes = dir.read(&leaf, MAX_DELIVERY_BYTES).unwrap();
    assert_eq!(
        bytes.as_slice(),
        norito::encode_canonical(delivery).unwrap().as_slice()
    );
    drop(dir);

    let dir = PrivateDirectory::open(root.path().join("private")).unwrap();
    assert!(restore(&dir, &round, signer, &keys, 0).is_ok());
    assert!(receive(&dir, &round, signer, &keys, delivery).is_ok());
    let wrong = ceremony::generate_keypair().unwrap();
    assert!(restore(&dir, &round, signer, &wrong, 0).is_err());
    assert!(restore(&dir, &round, &validators[1], &keys, 0).is_err());
    let different = ceremony::deal(&round, &validators[0], &recipients).unwrap();
    assert!(matches!(
        receive(&dir, &round, signer, &keys, &different[0]),
        Err(StorageError::Conflict)
    ));
    assert_eq!(
        dir.read(&leaf, MAX_DELIVERY_BYTES).unwrap().as_slice(),
        bytes.as_slice()
    );

    // A record copied to another dealer path still has a valid signature and
    // ciphertext, but cannot restore that other dealer's custody.
    let foreign =
        Record::acquire(&dir, &name(&round, 1, Some(2)), MAX_DELIVERY_BYTES, false).unwrap();
    foreign.commit(&bytes).unwrap();
    drop(foreign);
    assert!(matches!(
        restore(&dir, &round, signer, &keys, 1),
        Err(StorageError::Invalid)
    ));
    assert!(dir.remove_private(&leaf).unwrap());
    assert!(restore(&dir, &round, signer, &keys, 0).is_err());
    assert!(receive(&dir, &round, signer, &keys, &different[0]).is_err());
    assert!(
        dir.read_optional(&leaf, MAX_DELIVERY_BYTES)
            .unwrap()
            .is_none()
    );
}

#[test]
fn pq_beacon_storage_blocks_competing_publication_before_return_or_receipt() {
    let (round, validators, _root, dir) = setup();
    let custody = ceremony::generate_keypair().unwrap();
    let keys = ceremony::generate_keypair().unwrap();
    let recipients = [ceremony::register(&round, &validators[2], &keys).unwrap()];
    let dealer = &validators[1];
    let stem = name(&round, 1, None);
    let writer = Record::acquire(&dir, &stem, MAX_VAULT_BYTES, false).unwrap();
    assert!(matches!(
        deal(&dir, &round, dealer, &custody, &recipients),
        Err(StorageError::Io(_))
    ));
    assert!(writer.read(false).unwrap().is_none());
    drop(writer);
    let original = deal(&dir, &round, dealer, &custody, &recipients).unwrap();
    let stem = name(&round, 1, Some(2));
    let writer = Record::acquire(&dir, &stem, MAX_DELIVERY_BYTES, false).unwrap();
    assert!(matches!(
        receive(&dir, &round, &validators[2], &keys, &original[0]),
        Err(StorageError::Io(_))
    ));
    assert!(writer.read(false).unwrap().is_none());
    drop(writer);
    assert!(receive(&dir, &round, &validators[2], &keys, &original[0]).is_ok());
}
