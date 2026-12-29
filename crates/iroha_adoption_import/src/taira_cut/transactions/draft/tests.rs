//! The keys come from fixed seeds. The signed transactions stay in the memory of the test.
use std::num::{NonZeroU32, NonZeroU64};

use iroha_crypto::KeyPair;
use iroha_model_base::metadata::Metadata;

use super::*;
use crate::decode_retired_literal;

const COMMIT: &str = "1111111111111111111111111111111111111111";
const CREATED: u64 = 1_800_000_000_000;

fn keys(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn order() -> Order {
    Order {
        commit: COMMIT.to_owned(),
        key: keys(7).public_key().clone(),
        asset: "6TEAJqbb8oEPmLncoNiMRbLEK6tw".parse().unwrap(),
        most: "0.01".parse().unwrap(),
        hours: 24,
    }
}

fn draft() -> Draft {
    Draft::new(order(), CREATED).unwrap()
}

/// What OpenSSL does on the machine of the owner: sign exactly these 32 bytes.
fn sign(key: &KeyPair, message: &[u8]) -> Vec<u8> {
    Signature::new(key.private_key(), message)
        .payload()
        .to_vec()
}

fn read(payloads: &[Vec<u8>; 2], messages: &[Vec<u8>; 2]) -> Result<Draft, CutError> {
    Draft::read(
        payloads.each_ref().map(Vec::as_slice),
        messages.each_ref().map(Vec::as_slice),
        order().key,
    )
}

/// Until now only tests made a pair that the release accepts.
#[test]
fn the_signed_pair_passes_the_check_of_the_release() {
    let draft = draft();
    let messages = draft.messages();
    let signatures = messages.map(|message| sign(&keys(7), &message));
    let (wires, checked) = draft
        .clone()
        .join([&signatures[0], &signatures[1]])
        .unwrap();
    assert_eq!(check([&wires[0], &wires[1]], COMMIT).unwrap(), checked);
    let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, order().asset, order().most);
    for one in &checked {
        assert_eq!(one.authority, AccountId::new(order().key));
        assert_eq!(
            one.fees,
            FeePaymentIntent::authority(vec![limit.clone()], None)
        );
        assert_eq!(one.nonce, None);
        assert_eq!(
            (one.created_ms, one.expires_ms),
            (CREATED, CREATED + 86_400_000)
        );
    }
    // What the owner reads about the payer, the fee and the times is what the validators read.
    let owner = draft.lines().unwrap();
    for line in &checked[0].lines(Position::First)[3..] {
        assert!(owner.contains(line), "{line}");
    }
}

#[test]
fn the_owner_reads_every_value() {
    let draft = draft();
    let [first, second] = draft.messages().map(hex::encode);
    let network = hex::encode_upper(TAIRA_NETWORK_ID_V1);
    let lines = draft.lines().unwrap();
    let old = lines[2].strip_prefix("old address         ").unwrap();
    let key = order().key;
    let retired = decode_retired_literal(old, 369).unwrap();
    assert!(retired.ends_with(key.to_bytes().1));
    let text = lines.join("\n");
    for value in [
        format!("public key          {key}\n"),
        format!("release commit      {COMMIT}\n"),
        format!(
            "  account           {}\n",
            address(&AccountId::new(key.clone()))
        ),
        "  only instruction  log entry, level INFO\n".to_owned(),
        "  fees paid by      the same account\n".to_owned(),
        "  fee limit         Nexus at most 0.01 of 6TEAJqbb8oEPmLncoNiMRbLEK6tw\n".to_owned(),
        "  gas limit         none\n".to_owned(),
        "  nonce             none\n".to_owned(),
        "  created           2027-01-15 08:00:00 UTC (1800000000000 ms)\n".to_owned(),
        "  valid until       2027-01-16 08:00:00 UTC (1800086400000 ms)\n".to_owned(),
        "  metadata entries  0\n".to_owned(),
        "  attachments       none\n".to_owned(),
    ] {
        assert!(text.contains(&value), "{value}\n{text}");
    }
    assert_eq!(text.matches(&network).count(), 2, "{text}");
    for (block, message) in [("A+1", first), ("A+2", second)] {
        for value in [
            format!("Transaction for {block}\n"),
            format!("  text              \"taira-cut:v1 {block} {COMMIT}\"\n"),
            format!("  message to sign   {message}"),
        ] {
            assert_eq!(text.matches(&value).count(), 1, "{value}\n{text}");
        }
    }
}

/// The program that signs sees only these 32 bytes. They are the hash that the release checks,
/// with nothing before them, under the published Ed25519.
#[test]
fn the_message_is_the_hash_of_the_payload_under_the_published_ed25519() {
    let draft = draft();
    for (builder, message) in draft.pair.iter().zip(draft.messages()) {
        let hash: [u8; 32] = *HashOf::new(builder.payload()).as_ref();
        assert_eq!(hash, message);
    }
    // RFC 8032, section 7.1, TEST 3. `openssl pkeyutl -verify -rawin` accepts it too.
    let key = hex::decode("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025");
    let signature = hex::decode(
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
         18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
    );
    let key = PublicKey::from_bytes(Algorithm::Ed25519, &key.unwrap()).unwrap();
    let signature = Signature::try_from_bytes(&signature.unwrap()).unwrap();
    signature.verify(&key, &[0xaf, 0x82]).unwrap();
    assert!(signature.verify(&key, &[0xaf, 0x83]).is_err());
}

#[test]
fn a_choice_that_cannot_work_is_refused() {
    let make = |change: fn(&mut Order)| {
        let mut order = order();
        change(&mut order);
        Draft::new(order, CREATED)
    };
    make(|order| order.hours = 1).unwrap();
    let cases: [(fn(&mut Order), &str); 8] = [
        (|order| order.hours = 0, "1 to 24 hours"),
        (|order| order.hours = 25, "1 to 24 hours"),
        (|order| order.commit = "1".repeat(39), "release commit"),
        (|order| order.commit = "A".repeat(40), "release commit"),
        (|order| order.commit = "0".repeat(40), "release commit"),
        (
            |order| order.commit = format!("{COMMIT} "),
            "release commit",
        ),
        (|order| order.most = "0".parse().unwrap(), "zero"),
        (
            |order| {
                order.key = KeyPair::from_seed(vec![7; 32], Algorithm::BlsNormal)
                    .public_key()
                    .clone();
            },
            "Ed25519",
        ),
    ];
    for (change, reason) in cases {
        let error = make(change).unwrap_err().to_string();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    let last = u64::MAX - 86_400_000;
    Draft::new(order(), last).unwrap();
    let error = Draft::new(order(), last + 1).unwrap_err().to_string();
    assert!(error.contains("creation time"), "{error}");
}

/// The first payload with one change, and the message that belongs to it.
fn changed(change: impl FnOnce(&mut TransactionPayload)) -> (Vec<u8>, Vec<u8>) {
    let mut payload = draft().pair[0].payload().clone();
    change(&mut payload);
    let builder = TransactionBuilder::from_payload(payload).unwrap();
    (
        builder.encode_payload(),
        builder.payload_hash_bytes().to_vec(),
    )
}

#[test]
fn only_the_pair_that_was_made_is_read_back() {
    let draft = draft();
    let payloads = draft.payloads();
    let messages = draft.messages().map(|message| message.to_vec());
    let [first, second] = &payloads;
    let [one, two] = &messages;
    let same = read(&payloads, &messages).unwrap();
    assert_eq!(same.order, order());
    assert_eq!(same.payloads(), payloads);

    let mut metadata = Metadata::default();
    metadata.insert("expires_at_height".parse().unwrap(), 5_u64);
    let foreign =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x25; 32])));
    let gas = FeeChargeLimit::new(FeeChargeKind::PipelineGas, order().asset, order().most);
    let cases = [
        changed(|payload| payload.domain = TransactionDomain::Network(foreign)),
        changed(|payload| payload.authority = AccountId::new(keys(8).public_key().clone())),
        changed(|payload| payload.creation_time_ms += 1),
        changed(|payload| payload.time_to_live_ms = NonZeroU64::new(86_400_001)),
        changed(|payload| payload.time_to_live_ms = NonZeroU64::new(90_000_000)),
        changed(|payload| payload.nonce = NonZeroU32::new(1)),
        changed(|payload| payload.metadata = metadata),
        changed(|payload| {
            payload.instructions = [Log::new(Level::WARN, text(Position::First, COMMIT))]
                .into_iter()
                .collect();
        }),
        changed(|payload| {
            payload.instructions = [Log::new(Level::INFO, text(Position::Second, COMMIT))]
                .into_iter()
                .collect();
        }),
        changed(|payload| {
            let log = Log::new(Level::INFO, text(Position::First, COMMIT));
            payload.instructions = [log.clone(), log].into_iter().collect();
        }),
        changed(|payload| {
            payload.fee_payment = FeePaymentIntent::authority(vec![gas], None);
        }),
        changed(|payload| payload.fee_payment = FeePaymentIntent::authority(Vec::new(), None)),
        changed(|payload| {
            let limits = payload.fee_payment.charge_limits().to_vec();
            payload.fee_payment = FeePaymentIntent::authority(limits, NonZeroU64::new(77));
        }),
        // Not one canonical payload, or the other one.
        (second.clone(), two.clone()),
        ([first.as_slice(), &[0]].concat(), one.clone()),
        (first[1..].to_vec(), one.clone()),
        (Vec::new(), one.clone()),
        (vec![1; WIRE_LIMIT + 1], one.clone()),
        // The payload is right, but not the message that OpenSSL would get.
        (first.clone(), two.clone()),
        (first.clone(), one[1..].to_vec()),
        (first.clone(), [one.as_slice(), &[0]].concat()),
    ];
    for (case, (payload, message)) in cases.into_iter().enumerate() {
        let payloads = [payload, second.clone()];
        let messages = [message, two.clone()];
        assert!(read(&payloads, &messages).is_err(), "case {case}");
    }
    // The second place is checked in the same way.
    assert!(read(&[first.clone(), first.clone()], &messages).is_err());
    assert!(read(&payloads, &[one.clone(), one.clone()]).is_err());
    let error = Draft::read([first, second], [one, two], keys(8).public_key().clone()).unwrap_err();
    assert_eq!(error.to_string(), OTHER_KEY);
}

#[test]
fn a_wrong_signature_is_refused() {
    let draft = draft();
    let messages = draft.messages();
    let [one, two] = messages.map(|message| sign(&keys(7), &message));
    let join = |first: &[u8], second: &[u8]| draft.clone().join([first, second]);
    join(&one, &two).unwrap();
    let foreign = sign(&keys(8), &messages[0]);
    // A tool that hashes first, or that signs the text of the message.
    let hashed = sign(&keys(7), &iroha_crypto::sha256(messages[0]));
    let as_text = sign(&keys(7), hex::encode(messages[0]).as_bytes());
    let mut changed = one.clone();
    changed[0] ^= 1;
    let cases: [(&[u8], &[u8], &str); 9] = [
        (&two, &one, "no valid signature"),
        (&one, &one, "no valid signature"),
        (&foreign, &two, "no valid signature"),
        (&hashed, &two, "no valid signature"),
        (&as_text, &two, "no valid signature"),
        (&changed, &two, "no valid signature"),
        (&one[..63], &two, "64 bytes"),
        (&one, &[], "64 bytes"),
        (&[0; 64], &two, "zeros"),
    ];
    for (first, second, reason) in cases {
        let error = join(first, second).unwrap_err().to_string();
        assert!(error.contains(reason), "{reason}: {error}");
    }
}
