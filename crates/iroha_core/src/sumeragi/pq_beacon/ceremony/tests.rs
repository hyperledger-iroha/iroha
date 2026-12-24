//! Independent ML-DSA authorities, encrypted delivery and interrupted receipt custody.

use super::*;
use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
use norito::core::DecodeAllocationUsage;

/// Run one decode and return everything it charged. A frame refused for its length charges
/// nothing, because that refusal precedes the decoder. Malformed contents are found later.
pub(super) fn measured<T>(decode: impl FnOnce() -> T) -> (T, DecodeAllocationUsage) {
    const ALL: usize = usize::MAX;
    norito::core::with_decode_limits_measured(
        norito::DecodeLimits::new(ALL, ALL, ALL, ALL, ALL),
        decode,
    )
}

fn fixture() -> (RoundV1, Vec<KeyPair>) {
    let round = NativeFinalityFixture::start_pq_beacon("pq-beacon-row-custody").pq_beacon_round();
    let mut validators = (209u8..=212)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
        .collect::<Vec<_>>();
    validators.sort_by_key(|key| key.public_key().try_to_bytes().unwrap().1.to_vec());
    assert!(validators.iter().map(KeyPair::public_key).eq(round.keys()));
    (round, validators)
}

#[test]
fn pq_beacon_recipient_retains_original_delivery_before_signing_and_restores_on_retry() {
    let (round, validators) = fixture();
    let keys = generate_keypair().unwrap();
    let other = generate_keypair().unwrap();
    let validator = &validators[3];
    let registration = register(&round, validator, &keys).unwrap();
    let bytes = norito::encode_canonical(&registration).unwrap();
    let decoded = RecipientV1::decode(&bytes).unwrap();
    assert_eq!(registration, decoded);

    // Two recipients can proceed even when the other two have yet to register.
    let second = register(&round, &validators[1], &other).unwrap();
    let deliveries = deal(&round, &validators[0], &[decoded, second]).unwrap();
    assert_eq!(deliveries.len(), 2);
    let first = &deliveries[0];
    assert_eq!(first.recipient.seat, 3);
    assert_eq!(deliveries[1].recipient.seat, 1);
    assert_eq!(first.commitment, deliveries[1].commitment);
    assert_eq!(first.signature, deliveries[1].signature);
    assert_ne!(first.envelope, deliveries[1].envelope);
    round
        .verify_dealer(&first.commitment, &first.signature)
        .unwrap();

    let mut stored = None;
    let interrupted = receive(&round, validator, &keys, first, |source| {
        assert!(std::ptr::eq(source, first));
        assert_eq!(source.recipient.public_key.as_slice(), keys.public_key());
        stored = Some(norito::encode_canonical(source).unwrap());
        Err(io::ErrorKind::Interrupted.into())
    });
    assert!(
        matches!(interrupted, Err(CeremonyError::Retention(error)) if error.kind() == io::ErrorKind::Interrupted)
    );
    let stored = stored.unwrap();
    let original = DeliveryV1::decode(&stored).unwrap();
    assert_eq!(&original, first);
    let (custody, receipt) = receive(&round, validator, &keys, &original, |source| {
        assert_eq!(norito::encode_canonical(source).unwrap(), stored);
        Ok(())
    })
    .unwrap();
    assert_eq!(receipt.seat, 3);
    let message = round.receipt_message(&custody.table, &custody.row).unwrap();
    round
        .verify_signature(receipt.seat, &message, &receipt.signature)
        .unwrap();
    assert!(
        round
            .verify_signature(1, &message, &receipt.signature)
            .is_err()
    );
    drop(custody);

    let restored = restore(&round, validator, &keys, &original).unwrap();
    assert_eq!(
        round
            .receipt_message(&restored.table, &restored.row)
            .unwrap(),
        message
    );
    assert!(restore(&round, &validators[1], &other, &deliveries[1]).is_ok());
}

#[test]
fn pq_beacon_dealer_requires_distinct_registered_incumbents() {
    let (round, validators) = fixture();
    let keys = generate_keypair().unwrap();
    let foreign = KeyPair::from_seed(vec![133; 32], Algorithm::MlDsa);
    assert!(register(&round, &foreign, &keys).is_err());
    let dealer = &validators[0];
    let registration = register(&round, &validators[2], &keys).unwrap();
    assert!(deal(&round, &foreign, std::slice::from_ref(&registration)).is_err());
    assert!(deal(&round, dealer, &[]).is_err());
    let duplicate = [registration.clone(), registration.clone()];
    assert!(deal(&round, dealer, &duplicate).is_err());
    let mut changed = registration.clone();
    changed.signature[0] ^= 1;
    assert!(deal(&round, dealer, &[changed]).is_err());
    let mut changed = registration;
    changed.public_key = generate_keypair().unwrap().public_key;
    assert!(deal(&round, dealer, &[changed]).is_err());
    let mut wrong_pair = generate_keypair().unwrap();
    wrong_pair.public_key = keys.public_key;
    assert!(register(&round, dealer, &wrong_pair).is_err());
}

#[test]
fn pq_beacon_copying_a_public_registration_cannot_reserve_the_owners_seat() {
    let (round, validators) = fixture();
    let owner = generate_keypair().unwrap();
    let recipient = register(&round, &validators[2], &owner).unwrap();
    // Seat 3 knows only seat 2's public registration. Its ML-DSA signature
    // authorizes its own seat, and gives it no access to seat 2's secret.
    let challenge = round.recipient_message(3, &recipient.public_key).unwrap();
    let copied = RecipientV1 {
        seat: 3,
        public_key: recipient.public_key.clone(),
        signature: sign(&round, &validators[3], 3, &challenge).unwrap(),
    };
    let deliveries = deal(&round, &validators[0], &[copied, recipient]).unwrap();
    assert_ne!(deliveries[0].envelope, deliveries[1].envelope);
    let (_, receipt) = receive(&round, &validators[2], &owner, &deliveries[1], |_| Ok(())).unwrap();
    assert_eq!(receipt.seat, 2);
    let mut swapped = deliveries[1].clone();
    swapped.envelope.clone_from(&deliveries[0].envelope);
    assert!(matches!(
        receive(&round, &validators[2], &owner, &swapped, |_| panic!(
            "foreign envelope reached custody"
        )),
        Err(CeremonyError::Transport(_))
    ));
}

#[test]
fn pq_beacon_recipient_checks_membership_signatures_and_every_row_before_retention() {
    let (round, validators) = fixture();
    let keys = generate_keypair().unwrap();
    let other = generate_keypair().unwrap();
    let recipient = &validators[2];
    let registration = register(&round, recipient, &keys).unwrap();
    let deliveries = deal(&round, &validators[1], &[registration]).unwrap();
    let original = &deliveries[0];
    let reject = |signer: &KeyPair, pair: &MlKemKeyPair, delivery: &DeliveryV1| {
        assert!(
            receive(&round, signer, pair, delivery, |_| panic!(
                "invalid row reached retention"
            ))
            .is_err()
        );
        assert!(restore(&round, signer, pair, delivery).is_err());
    };
    reject(&validators[3], &keys, original);
    reject(recipient, &other, original);
    let mut wrong = original.clone();
    wrong.slot[0] ^= 1;
    reject(recipient, &keys, &wrong);
    let mut wrong = original.clone();
    wrong.commitment.tags[0][0] ^= 1;
    reject(recipient, &keys, &wrong);
    let mut wrong = original.clone();
    wrong.signature[0] ^= 1;
    reject(recipient, &keys, &wrong);
    let mut wrong = original.clone();
    wrong.recipient.signature[0] ^= 1;
    reject(recipient, &keys, &wrong);
    let mut wrong = original.clone();
    wrong.envelope[0] ^= 1;
    reject(recipient, &keys, &wrong);
    wrong.envelope.pop();
    reject(recipient, &keys, &wrong);

    // Even a correctly encrypted payload for this binding can contain a
    // different seat or an invalid row from the authenticated dealer.
    let binding = round
        .delivery_binding(&original.commitment, 2, keys.public_key())
        .unwrap();
    let mut row = transport::open(keys.secret_key(), &binding, &original.envelope).unwrap();
    let mut wrong = original.clone();
    row.seat = 0;
    wrong.envelope = transport::seal(keys.public_key(), &binding, &row).unwrap();
    reject(recipient, &keys, &wrong);
    row.seat = 2;
    row.coefficients[1][47] ^= 1;
    wrong.envelope = transport::seal(keys.public_key(), &binding, &row).unwrap();
    reject(recipient, &keys, &wrong);
    assert!(matches!(
        restore(&round, recipient, &keys, &wrong),
        Err(CeremonyError::Beacon(BeaconError::Commitment))
    ));
}

#[test]
fn pq_beacon_row_frames_require_canonical_bounded_encodings() {
    assert!(RecipientV1::decode(&[]).is_err());
    assert!(DeliveryV1::decode(&[]).is_err());
    let nothing = DecodeAllocationUsage::default();
    let (round, validators) = fixture();
    let keys = generate_keypair().unwrap();
    let registered = register(&round, &validators[1], &keys).unwrap();
    let mut registration = norito::encode_canonical(&registered).unwrap();
    let (decoded, charged) = measured(|| RecipientV1::decode(&registration));
    assert_eq!(decoded.as_ref(), Ok(&registered));
    assert_ne!(charged, nothing);
    registration.push(0);
    assert!(RecipientV1::decode(&registration).is_err());

    // Both oversized frames are canonical encodings with nothing wrong except their length.
    let mut oversized = registered.clone();
    oversized.signature.resize(MAX_RECIPIENT_BYTES, 0);
    let frame = norito::encode_canonical(&oversized).unwrap();
    assert!(frame.len() > MAX_RECIPIENT_BYTES);
    assert_eq!(
        norito::decode_canonical::<RecipientV1>(&frame).unwrap(),
        oversized
    );
    assert_eq!(
        measured(|| RecipientV1::decode(&frame)),
        (Err(BeaconError::Frame), nothing)
    );

    let original = deal(&round, &validators[0], &[registered]).unwrap();
    let mut delivery = norito::encode_canonical(&original[0]).unwrap();
    let (decoded, charged) = measured(|| DeliveryV1::decode(&delivery));
    assert_eq!(decoded.as_ref(), Ok(&original[0]));
    assert_ne!(charged, nothing);
    delivery.push(0);
    assert!(DeliveryV1::decode(&delivery).is_err());

    // This table stays under the element limit, so only the frame size excludes it.
    let mut oversized = original[0].clone();
    oversized
        .commitment
        .tags
        .resize(MAX_DELIVERY_BYTES / 48, [0; 48]);
    assert!(oversized.commitment.tags.len() < ML_DSA_65_SIGNATURE_BYTES);
    let frame = norito::encode_canonical(&oversized).unwrap();
    assert!(frame.len() > MAX_DELIVERY_BYTES);
    assert_eq!(
        norito::decode_canonical::<DeliveryV1>(&frame).unwrap(),
        oversized
    );
    assert_eq!(
        measured(|| DeliveryV1::decode(&frame)),
        (Err(BeaconError::Frame), nothing)
    );
}
