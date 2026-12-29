//! Synthetic validators and values. No key here belongs to a live network.

use iroha_crypto::KeyPair;
use iroha_data_model::{
    NetworkId, account::AccountId, sumeragi_finality::taira_history::TairaEncodingBoundaryV1,
};

use super::{
    lanes::{Lane, LaneEpoch, LanePoint, LaneState, Unexecuted},
    release::{Release, SourceRecord},
    replaced::Link,
    *,
};

const STATEMENT_DOMAIN: &[u8] = b"iroha:taira:monetary-migration:attest:v1\0";

fn keys() -> [KeyPair; 4] {
    std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal))
}

fn lane() -> Lane {
    let tip = LanePoint {
        height: 9,
        block: [31; 32],
        result: [32; 32],
    };
    Lane {
        lane: 5,
        dataspace: 105,
        incarnation: [33; 32],
        instance: [34; 32],
        committee: [35; 32],
        epoch: LaneEpoch {
            epoch: 0,
            context: [36; 32],
        },
        state: LaneState::Active,
        frames: 9,
        tip: tip.clone(),
        cursor: Some(tip),
        last_merge: 0,
        unexecuted: Unexecuted {
            count: 4,
            sha256: [37; 32],
        },
    }
}

pub(super) fn choices() -> Choices {
    let lanes = vec![lane()];
    Choices {
        source: SourceCut {
            network: TAIRA_NETWORK_ID_V1,
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: FOUNDATION_BLOCK,
            height: 6001,
            block: [1; 32],
            result: [2; 32],
            consensus: [3; 32],
            execution_world: [4; 32],
            post_state: [5; 32],
            snapshot_sha256: [6; 32],
            npos_sha256: [7; 32],
            history: [[8; 32], [9; 32], [10; 32], [11; 32]],
            committee: keys().map(|key| key.public_key().clone()),
        },
        chain: TAIRA_CHAIN_ID_V1.to_owned(),
        carried: CarriedState {
            source_snapshot: [6; 32],
            converted_state: [12; 32],
            published_source: [13; 32],
            monetary_rows: [14; 32],
            external_index: [8; 32],
            external_receipts: [9; 32],
            all_index: [10; 32],
            all_receipts: [11; 32],
            obligations: [15; 32],
        },
        runtime_certificate_sha256: [16; 32],
        release_sha256: [17; 32],
        dispositions_sha256: [18; 32],
        refused_triggers: SignedList {
            count: 2,
            sha256: [25; 32],
        },
        stopped_sponsorships: SignedList {
            count: 1,
            sha256: [26; 32],
        },
        lanes_sha256: sha(&lanes::encode(&lanes, 6001).unwrap()),
        lanes,
        reservations: ReservationTable {
            count: 87,
            sha256: [19; 32],
        },
        accepted_offline_remainders: vec![OfflineRemainder {
            scheme: [20; 32],
            asset: [21; 32],
            units: 100,
        }],
        transactions: [[22; 32], [23; 32]],
        evidence: [24; 32],
        replaces: [0; 32],
    }
}

/// A release of invented programs from an invented commit.
pub(super) fn release() -> Release {
    use iroha_data_model::runtime::definition::{DefinitionId, SelectionId};
    Release {
        network: TAIRA_NETWORK_ID_V1,
        validator: "synthetic".into(),
        image_size: 1,
        image_sha256: [1; 32],
        build_sha256: [2; 32],
        source: SourceRecord {
            record_sha256: [10; 32],
            commit: "1".repeat(40),
            tree: "2".repeat(40),
            signer: "A".repeat(40),
            features_sha256: [11; 32],
            seat_signer_sha256: [12; 32],
            cut_run_sha256: [13; 32],
            verify_history_sha256: [14; 32],
            cut_transactions_sha256: [15; 32],
        },
        review_sha256: [3; 32],
        runtime_release: [4; 32],
        selection: SelectionId([5; 32]),
        selection_sha256: [5; 32],
        published_sha256: [6; 32],
        controllers: DefinitionId([7; 32]),
        keyed_schema: [8; 32],
        stock_selected: false,
    }
}

/// The three files of one link of a chain of choices.
pub(super) struct Files {
    pub(super) signed: SignedChoices,
    pub(super) descriptor: Vec<u8>,
    pub(super) evidence: Vec<u8>,
}

impl Files {
    /// Choices for this release. `change` edits them before the four validators sign.
    pub(super) fn new(release: &Release, change: impl FnOnce(&mut Choices)) -> Self {
        let descriptor = encode(release).unwrap();
        let evidence = (release.evidence_head() + "synthetic\n").into_bytes();
        let mut choices = choices();
        choices.release_sha256 = sha(&descriptor);
        choices.evidence = sha(&evidence);
        change(&mut choices);
        let signatures = sign(&choices.signing_bytes().unwrap());
        Self {
            signed: SignedChoices::assemble(choices, signatures).unwrap(),
            descriptor,
            evidence,
        }
    }

    pub(super) fn programs(&self) -> Programs<'_> {
        Programs {
            descriptor: &self.descriptor,
            evidence: &self.evidence,
        }
    }

    pub(super) fn link(&self) -> Link {
        Link::open(&self.signed.to_bytes().unwrap(), self.programs()).unwrap()
    }
}

pub(super) fn sign(message: &[u8]) -> [Signature; 4] {
    keys()
        .each_ref()
        .map(|key| Signature::new(key.private_key(), message))
}

fn signed() -> SignedChoices {
    let choices = choices();
    let signatures = sign(&choices.signing_bytes().unwrap());
    SignedChoices::assemble(choices, signatures).unwrap()
}

fn facts() -> RunFacts {
    RunFacts {
        choices_sha256: signed().sha256(),
        first: RunBlock {
            height: 6002,
            block: [41; 32],
            result: [42; 32],
        },
        second: RunBlock {
            height: 6003,
            block: [43; 32],
            result: [44; 32],
        },
        target_snapshot: [45; 32],
        published_target: [46; 32],
        target_context: [49; 32],
    }
}

/// The four signatures of the unchanged choices must not cover the changed ones, and the
/// changed file must not open. The first half shows that the signature binds the value, also
/// where a rule would refuse the change anyway. A reader sees every such change in the text.
fn refused_after(change: fn(&mut Choices)) {
    let Envelope {
        mut choices,
        signatures,
    } = signed().envelope;
    let committee = choices.source.committee.clone();
    let before = choices.signing_bytes().unwrap();
    let text = choices.lines();
    approved_by(&committee, &before, &signatures).unwrap();
    change(&mut choices);
    assert_ne!(choices.lines(), text);
    let message = norito::encode_canonical_with_prefix(&choices, CHOICES_DOMAIN).unwrap();
    assert_ne!(message, before);
    assert!(approved_by(&committee, &message, &signatures).is_err());
    assert!(choices.verify(&signatures).is_err());
    let file = encode(&Envelope {
        choices,
        signatures,
    })
    .unwrap();
    assert!(SignedChoices::open(&file).is_err());
}

macro_rules! one_changed_value_is_refused {
    ($($name:ident: $change:expr;)+) => {$(
        #[test]
        fn $name() {
            refused_after($change);
        }
    )+};
}

one_changed_value_is_refused! {
    choices_bind_the_network: |c| c.source.network[0] ^= 1;
    choices_bind_the_foundation_height: |c| c.source.foundation_height += 1;
    choices_bind_the_foundation_block: |c| c.source.foundation_block[0] ^= 1;
    choices_bind_the_height_of_a: |c| c.source.height += 1;
    choices_bind_the_hash_of_a: |c| c.source.block[0] ^= 1;
    choices_bind_the_result_of_a: |c| c.source.result[0] ^= 1;
    choices_bind_the_consensus_hash_of_a: |c| c.source.consensus[0] ^= 1;
    choices_bind_the_world_root_of_a: |c| c.source.execution_world[0] ^= 1;
    choices_bind_the_state_root_of_a: |c| c.source.post_state[0] ^= 1;
    choices_bind_the_snapshot_of_the_cut: |c| c.source.snapshot_sha256[0] ^= 1;
    choices_bind_the_consensus_records: |c| c.source.npos_sha256[0] ^= 1;
    choices_bind_the_history: |c| c.source.history[3][0] ^= 1;
    choices_bind_the_external_index_of_the_history: |c| c.source.history[0][0] ^= 1;
    choices_bind_the_external_receipts_of_the_history: |c| c.source.history[1][0] ^= 1;
    choices_bind_the_complete_index_of_the_history: |c| c.source.history[2][0] ^= 1;
    choices_bind_the_committee: |c| c.source.committee.swap(0, 1);
    choices_bind_the_chain: |c| c.chain.push('x');
    choices_bind_the_source_snapshot: |c| c.carried.source_snapshot[0] ^= 1;
    choices_bind_the_converted_state: |c| c.carried.converted_state[0] ^= 1;
    choices_bind_the_published_source: |c| c.carried.published_source[0] ^= 1;
    choices_bind_the_monetary_rows: |c| c.carried.monetary_rows[0] ^= 1;
    choices_bind_the_external_index: |c| c.carried.external_index[0] ^= 1;
    choices_bind_the_external_receipts: |c| c.carried.external_receipts[0] ^= 1;
    choices_bind_the_complete_index: |c| c.carried.all_index[0] ^= 1;
    choices_bind_the_complete_receipts: |c| c.carried.all_receipts[0] ^= 1;
    choices_bind_the_obligations: |c| c.carried.obligations[0] ^= 1;
    choices_bind_operation_1: |c| c.runtime_certificate_sha256[0] ^= 1;
    choices_bind_the_release: |c| c.release_sha256[0] ^= 1;
    choices_bind_the_contract_table: |c| c.dispositions_sha256[0] ^= 1;
    choices_bind_the_number_of_refused_triggers: |c| c.refused_triggers.count += 1;
    choices_bind_the_refused_triggers: |c| c.refused_triggers.sha256[0] ^= 1;
    choices_bind_the_number_of_stopped_sponsorships: |c| c.stopped_sponsorships.count += 1;
    choices_bind_the_stopped_sponsorships: |c| c.stopped_sponsorships.sha256[0] ^= 1;
    choices_bind_the_lane_rows: |c| c.lanes[0].unexecuted.count += 1;
    choices_bind_the_lane_digest: |c| c.lanes_sha256[0] ^= 1;
    choices_bind_the_number_of_reservations: |c| c.reservations.count += 1;
    choices_bind_the_reservation_table: |c| c.reservations.sha256[0] ^= 1;
    choices_bind_the_offline_scheme: |c| c.accepted_offline_remainders[0].scheme[0] ^= 1;
    choices_bind_the_offline_asset: |c| c.accepted_offline_remainders[0].asset[0] ^= 1;
    choices_bind_the_offline_amount: |c| c.accepted_offline_remainders[0].units += 1;
    choices_bind_that_no_offline_money_is_open: |c| c.accepted_offline_remainders.clear();
    choices_bind_the_transaction_of_a_plus_1: |c| c.transactions[0][0] ^= 1;
    choices_bind_the_transaction_of_a_plus_2: |c| c.transactions[1][0] ^= 1;
    choices_bind_the_order_of_the_transactions: |c| c.transactions.swap(0, 1);
    choices_bind_the_evidence_about_the_tests: |c| c.evidence[0] ^= 1;
    choices_bind_the_choices_that_they_replace: |c| c.replaces[0] ^= 1;
}

#[test]
fn signed_choices_open_only_from_their_exact_file() {
    let signed = signed();
    let file = signed.to_bytes().unwrap();
    let opened = SignedChoices::open(&file).unwrap();
    assert_eq!(opened, signed);
    assert_eq!(opened.sha256(), sha(&file));
    assert_eq!(opened.choices(), &choices());
    for index in 0..4 {
        let mut signatures = signed.signatures().clone();
        signatures.swap(index, (index + 1) % 4);
        assert!(SignedChoices::assemble(choices(), signatures).is_err());
    }
    // A signature over the bare object belongs to no operation.
    let bare = sign(&encode(&choices()).unwrap());
    assert!(SignedChoices::assemble(choices(), bare).is_err());
    let message = choices().signing_bytes().unwrap();
    assert_eq!(Choices::from_signing_bytes(&message).unwrap(), choices());
    let mut other_domain = message.clone();
    other_domain[0] ^= 1;
    for bad in [
        &[][..],
        &file[..file.len() - 1],
        &[&file[..], &[0]].concat(),
        &message,
    ] {
        assert!(SignedChoices::open(bad).is_err());
    }
    for bad in [&other_domain[..], &message[1..], &file] {
        assert!(Choices::from_signing_bytes(bad).is_err());
    }
}

#[test]
fn choices_that_break_a_rule_cannot_even_be_signed() {
    let refused = |change: fn(&mut Choices), reason: &str| {
        let mut choices = choices();
        change(&mut choices);
        let error = choices.signing_bytes().unwrap_err();
        assert!(error.reason().contains(reason), "{error}");
    };
    // Operation 2 needs operation 1 and operation 3.
    refused(
        |c| c.runtime_certificate_sha256 = [0; 32],
        "operation 1 comes first",
    );
    refused(
        |c| c.dispositions_sha256 = [0; 32],
        "operation 3 comes first",
    );
    refused(|c| c.chain = "other".to_owned(), "another chain");
    refused(|c| c.source.network[0] ^= 1, "another network");
    refused(|c| c.source.height = FOUNDATION_HEIGHT, "another network");
    refused(
        |c| c.source.committee[1] = c.source.committee[0].clone(),
        "roster",
    );
    refused(|c| c.lanes.clear(), "not bound yet");
    refused(|c| c.lanes[0].frames = 8, "number of frames");
    refused(
        |c| c.lanes[0].unexecuted.count += 1,
        "differs from their rows",
    );
    refused(|c| c.carried.source_snapshot[0] ^= 1, "does not belong");
    refused(|c| c.carried.all_index[0] ^= 1, "does not belong");
    refused(
        |c| c.carried.converted_state = c.carried.source_snapshot,
        "does not belong",
    );
    refused(|c| c.carried.published_source = [0; 32], "incomplete");
    refused(|c| c.release_sha256 = [0; 32], "incomplete");
    refused(|c| c.reservations.sha256 = [0; 32], "incomplete");
    refused(|c| c.evidence = [0; 32], "incomplete");
    refused(|c| c.reservations.count = 0, "incomplete");
    refused(|c| c.transactions[1] = [0; 32], "two different");
    refused(|c| c.transactions[1] = c.transactions[0], "two different");
    refused(
        |c| c.accepted_offline_remainders[0].units = 0,
        "offline money",
    );
    refused(
        |c| {
            let row = c.accepted_offline_remainders[0];
            c.accepted_offline_remainders.push(row);
        },
        "offline money",
    );
    // A list is empty in both values or in none.
    let list = "does not fit its digest";
    refused(|c| c.refused_triggers.count = 0, list);
    refused(|c| c.stopped_sponsorships.count = 0, list);
    refused(|c| c.refused_triggers.sha256 = sha(&[]), list);
    refused(|c| c.stopped_sponsorships.sha256 = sha(&[]), list);
    let mut none = choices();
    none.refused_triggers = SignedList::default();
    none.stopped_sponsorships = SignedList::default();
    none.signing_bytes().unwrap();
}

/// Any account of the old network could register triggers and sponsor programs, so their number
/// must not change the length of what the validators sign.
#[test]
fn no_number_of_triggers_or_sponsor_rules_makes_the_choices_longer() {
    let with = |list: SignedList| {
        let mut choices = choices();
        choices.refused_triggers = list;
        choices.stopped_sponsorships = list;
        (choices.signing_bytes().unwrap(), choices.lines())
    };
    let (few, page) = with(SignedList::default());
    let (many, long) = with(SignedList {
        count: u32::MAX,
        sha256: [27; 32],
    });
    assert_eq!(few.len(), many.len());
    assert_ne!(few, many);
    assert_eq!(page.len(), long.len());
}

/// A request that a seat cannot read must be refused before anyone signs, with the lists that
/// made it too long. Only the owner's own list of offline money can do it here.
#[test]
fn choices_that_no_seat_could_read_are_refused_with_a_reason() {
    let with = |count: usize| {
        let mut choices = choices();
        choices.accepted_offline_remainders = (0..u64::try_from(count).unwrap())
            .map(|index| {
                let mut scheme = [1; 32];
                scheme[..8].copy_from_slice(&index.to_be_bytes());
                OfflineRemainder {
                    scheme,
                    asset: [21; 32],
                    units: 100,
                }
            })
            .collect();
        choices
    };
    let size = |count: usize| {
        let frame = norito::encode_canonical_with_prefix(&with(count), CHOICES_DOMAIN);
        frame.unwrap().len()
    };
    // Nearly as many rows as fit. Every row has the same length.
    let row = size(2_000) - size(1_999);
    let most = (MESSAGE_LIMIT - size(0)) / row;
    let large = with(most - 1_000);
    let message = large.signing_bytes().unwrap();
    assert!(message.len() > MESSAGE_LIMIT - (1 << 20));
    assert_eq!(Choices::from_signing_bytes(&message).unwrap(), large);

    let too_large = with(most + 1_000);
    too_large.check().unwrap();
    let error = too_large.signing_bytes().unwrap_err();
    for list in ["lanes", "offline money"] {
        assert!(error.reason().contains(list), "{error}");
    }
    let message = norito::encode_canonical_with_prefix(&too_large, CHOICES_DOMAIN).unwrap();
    assert!(Choices::from_signing_bytes(&message).is_err());

    // The file repeats the choices and adds the signatures. That always fits.
    let signed = signed();
    let added = signed.to_bytes().unwrap().len() - encode(signed.choices()).unwrap().len();
    assert!(added <= CHOICES_LIMIT - MESSAGE_LIMIT, "{added}");
}

/// Read a name back out of its text. That this works shows that no two names share a text.
fn name_of(text: &str) -> String {
    let mut parts = text.split('<');
    let mut name = parts.next().unwrap().to_owned();
    for part in parts {
        let (number, rest) = part.strip_prefix("U+").unwrap().split_once('>').unwrap();
        name.push(char::from_u32(u32::from_str_radix(number, 16).unwrap()).unwrap());
        name.push_str(rest);
    }
    name
}

#[test]
fn a_name_in_any_letters_gives_a_plain_text_of_its_own() {
    for (name, text) in [
        ("watch", "watch"),
        ("caf\u{e9}", "caf<U+00E9>"),
        // The same word for a reader, but another name for the ledger.
        ("cafe\u{301}", "cafe<U+0301>"),
        // The writing direction turns behind this sign.
        ("pay\u{202e}kcab", "pay<U+202E>kcab"),
        ("\u{7530}\u{ff71}", "<U+7530><U+FF71>"),
        ("\u{1f600}", "<U+1F600>"),
        // A Cyrillic letter that looks like the Latin one.
        ("\u{430}pi", "<U+0430>pi"),
        // A name that spells the number of a sign is not that sign.
        ("caf<U+00E9>", "caf<U+003C>U+00E9>"),
        // A name cannot add a value to its line, nor a line.
        ("x effect=none", "x<U+0020>effect=none"),
        ("x\n\u{1b}[2K", "x<U+000A><U+001B>[2K"),
        ("", ""),
    ] {
        assert_eq!(readable_name(name), text);
        assert_eq!(name_of(text), name);
    }
    // Two names that differ only in a sign that nobody sees.
    let hidden = ["pay", "pay\u{200b}", "pay\u{200c}", "\u{200b}pay"].map(readable_name);
    for (at, text) in hidden.iter().enumerate() {
        assert!(!hidden[at + 1..].contains(text), "{text}");
    }
    for sign in '\0'..='\u{ffff}' {
        let name = format!("a{sign}b");
        let text = readable_name(&name);
        assert!(text.bytes().all(|byte| byte.is_ascii_graphic()), "{text}");
        assert_eq!(name_of(&text), name);
        let text = readable_address(&name);
        assert!(
            text.chars().all(|sign| plain(sign) && sign != ' '),
            "{text}"
        );
        assert_eq!(name_of(&text), name);
    }
}

#[test]
fn an_address_keeps_its_japanese_letters_and_nothing_else() {
    let key = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let address = account.to_i105_for_discriminant(ADDRESS_PREFIX).unwrap();
    assert_eq!(readable_address(&address), address);
    let syllables: String = ('\u{ff66}'..='\u{ff9f}')
        .chain(['\u{30f0}', '\u{30f1}'])
        .collect();
    assert_eq!(readable_address(&syllables), syllables);
    assert_eq!(readable_address("\u{ff65}\u{30ef}"), "<U+FF65><U+30EF>");
    assert_eq!(readable_address("test\u{202e}<"), "test<U+202E><U+003C>");
}

/// The longest name of the old release has 255 bytes. Entry points have no limit of their own.
#[test]
fn a_name_of_any_length_fits_into_a_line_and_stays_different() {
    let accents = "\u{e9}".repeat(127);
    assert_eq!(readable_name(&accents), "<U+00E9>".repeat(127));
    let marks = "<".repeat(255);
    let mut other = "<".repeat(254);
    other.push('a');
    let [cut, other] = [marks, other].map(|name| readable_name(&name));
    // The part that is shown is the same. The digest of the whole name tells them apart.
    assert_ne!(cut, other);
    assert_eq!(cut.split("<cut:").next(), other.split("<cut:").next());
    let digest = hex::encode(sha("<".repeat(255).as_bytes()));
    assert!(cut.ends_with(&format!("<cut:sha256={digest}>")), "{cut}");
    let worst = "\u{ff71}".repeat(100_000);
    for shown in [readable_name(&worst), readable_address(&worst)] {
        assert!(shown.len() < 1_200, "{}", shown.len());
    }
}

/// A program starts with the mark of another network in its account IDs.
#[test]
fn account_ids_have_the_mark_of_the_original_network() {
    let key = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let own = account.to_i105_for_discriminant(ADDRESS_PREFIX).unwrap();
    assert!(own.starts_with("test"), "{own}");
    let _other_network = ChainDiscriminantGuard::enter(753);
    assert!(account.to_string().starts_with("sora"));
    assert!(AccountId::parse_encoded(&own).is_err());
    {
        let _addresses = OriginalAddresses::enter();
        assert_eq!(account.to_string(), own);
        assert_eq!(AccountId::parse_encoded(&own).unwrap(), account);
    }
    assert!(account.to_string().starts_with("sora"));
}

#[test]
fn facts_belong_to_the_signed_choices_and_to_the_next_two_heights() {
    let signed = signed();
    let own = facts();
    let bytes = own.to_bytes().unwrap();
    assert_eq!(bytes, encode(&own).unwrap());
    assert_eq!(RunFacts::open(&bytes).unwrap(), own);
    let evidence = signed.evidence(&own).unwrap();
    assert_eq!(evidence.authorization, signed.sha256());
    assert_eq!(evidence.release, [17; 32]);
    assert_eq!(evidence.published_source, [13; 32]);
    assert_eq!(evidence.successor_block.as_ref(), &[43; 32]);
    assert_eq!(evidence.successor_result, [44; 32]);
    assert_eq!(evidence.reservations_count, 87);
    assert_eq!(evidence.reservations_sha256, [19; 32]);
    let refused = |change: fn(&mut RunFacts), reason: &str| {
        let mut facts = own;
        change(&mut facts);
        let error = signed.evidence(&facts).unwrap_err();
        assert!(error.reason().contains(reason), "{error}");
    };
    refused(|f| f.choices_sha256[0] ^= 1, "other choices");
    refused(
        |f| {
            f.first.height += 1;
            f.second.height += 1;
        },
        "other blocks",
    );
    refused(|f| f.second.height += 1, "incomplete");
    refused(|f| f.second.block = f.first.block, "incomplete");
    refused(|f| f.second.block = [0; 32], "incomplete");
    refused(|f| f.second.result = [0; 32], "incomplete");
    refused(|f| f.second.block = [44; 32], "invalid block hash");
    refused(|f| f.first.block = [1; 32], "other blocks");
    refused(|f| f.target_snapshot = [12; 32], "no new State");
    refused(|f| f.published_target = [13; 32], "no new State");
    refused(|f| f.target_context = [0; 32], "incomplete");
    let bytes = own.to_bytes().unwrap();
    for bad in [&[][..], &bytes[1..], &[&bytes[..], &[0]].concat()] {
        assert!(RunFacts::open(bad).is_err());
    }
}

/// Two seats whose runs ended with different valid blocks A+2 have the same A+1, the same
/// snapshot and the same roots. Their facts still differ, and so do their statements.
#[test]
fn facts_with_an_a_plus_2_of_another_run_give_another_statement() {
    let signed = signed();
    let own = facts();
    let mut other_block = own;
    other_block.second.block = [47; 32];
    let mut other_result = own;
    other_result.second.result = [48; 32];
    for other in [other_block, other_result] {
        assert_ne!(other.to_bytes().unwrap(), own.to_bytes().unwrap());
        let [ours, theirs] = [own, other].map(|facts| signed.evidence(&facts).unwrap());
        assert_ne!(ours, theirs);
        assert!(
            ours.check_successor(theirs.successor_block, theirs.successor_result)
                .is_err()
        );
    }
}

/// The record of A+1 can differ although every certified value is the same. Then the two blocks
/// of the runs are equal and each statement accepts the other's A+2. Only the digest of the
/// record in the facts and in the evidence tells the two apart.
#[test]
fn facts_with_another_record_of_a_plus_1_give_another_statement() {
    let signed = signed();
    let own = facts();
    let mut other = own;
    other.target_context = [50; 32];
    assert_ne!(other.to_bytes().unwrap(), own.to_bytes().unwrap());
    let [ours, theirs] = [own, other].map(|facts| signed.evidence(&facts).unwrap());
    ours.check_successor(theirs.successor_block, theirs.successor_result)
        .unwrap();
    assert_ne!(ours, theirs);
    let mut same = theirs;
    same.target_context = ours.target_context;
    assert_eq!(ours, same);
    // The four sign that digest: the message for the signer differs, and so do its lines.
    let of = |target_context| {
        let mut statement = statement();
        statement.evidence.target_context = target_context;
        plan(&statement)
    };
    let [ours, theirs] = [own, other].map(|facts| of(facts.target_context));
    assert_ne!(
        ours.signing_bytes().unwrap(),
        theirs.signing_bytes().unwrap()
    );
    assert_ne!(statement_lines(&ours), statement_lines(&theirs));
    assert_eq!(RunFacts::of(&theirs), other);
}

/// The fields of the statement of operation 4 in their order. The data model keeps them
/// private, and only its own walk through the archive can fill them. This copy lets a test
/// write the same bytes for a synthetic committee.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::TairaCutStatementV1")]
struct Statement {
    boundary: TairaEncodingBoundaryV1,
    source_consensus: [u8; 32],
    source_execution_world: [u8; 32],
    source_state: [u8; 32],
    committee: [PublicKey; 4],
    evidence: TairaMigrationEvidenceV1,
}

fn hash<T>(bytes: [u8; 32]) -> HashOf<T> {
    HashOf::from_untyped_unchecked(Hash::prehashed(bytes))
}

fn statement() -> Statement {
    let source = choices().source;
    let facts = facts();
    Statement {
        boundary: TairaEncodingBoundaryV1 {
            network: NetworkId::from_genesis_hash(hash(source.network)),
            foundation_height: source.foundation_height,
            foundation_block: hash(source.foundation_block),
            last_archived: source.height,
            archived_block: hash(source.block),
            archived_result: source.result,
            current_block: hash(facts.first.block),
            current_result: facts.first.result,
        },
        source_consensus: source.consensus,
        source_execution_world: source.execution_world,
        source_state: source.post_state,
        committee: source.committee,
        evidence: signed().evidence(&facts).unwrap(),
    }
}

fn plan(statement: &Statement) -> TairaMigrationPlanV1 {
    let prefix = [STATEMENT_DOMAIN, TAIRA_CHAIN_ID_V1.as_bytes()].concat();
    let message = norito::encode_canonical_with_prefix(statement, &prefix).unwrap();
    TairaMigrationPlanV1::from_signing_bytes(&message).unwrap()
}

#[test]
fn a_statement_must_repeat_the_signed_choices_exactly() {
    let signed = signed();
    signed.check_statement(&plan(&statement())).unwrap();
    // The signer reads the same facts out of the statement that the run reported.
    assert_eq!(RunFacts::of(&plan(&statement())), facts());
    let refused = |change: fn(&mut Statement), reason: &str| {
        let mut statement = statement();
        change(&mut statement);
        let error = signed.check_statement(&plan(&statement)).unwrap_err();
        assert!(error.reason().contains(reason), "{error}");
    };
    let cut = "another last old block";
    refused(|s| s.boundary.last_archived += 1, cut);
    refused(|s| s.boundary.archived_block = hash([51; 32]), cut);
    refused(|s| s.boundary.archived_result[0] ^= 1, cut);
    refused(|s| s.source_consensus[0] ^= 1, cut);
    refused(|s| s.source_execution_world[0] ^= 1, cut);
    refused(|s| s.source_state[0] ^= 1, cut);
    refused(|s| s.committee.swap(0, 1), cut);
    let values = "other values";
    refused(|s| s.evidence.source_snapshot[0] ^= 1, values);
    refused(|s| s.evidence.published_source[0] ^= 1, values);
    refused(|s| s.evidence.monetary_rows[0] ^= 1, values);
    refused(|s| s.evidence.external_index[0] ^= 1, values);
    refused(|s| s.evidence.external_receipts[0] ^= 1, values);
    refused(|s| s.evidence.all_index[0] ^= 1, values);
    refused(|s| s.evidence.all_receipts[0] ^= 1, values);
    refused(|s| s.evidence.obligations[0] ^= 1, values);
    refused(|s| s.evidence.authorization[0] ^= 1, values);
    refused(|s| s.evidence.release[0] ^= 1, values);
    // The node reads the reserved multisig names only here. They can never differ from the
    // signed choices.
    refused(|s| s.evidence.reservations_count += 1, values);
    refused(|s| s.evidence.reservations_sha256[0] ^= 1, values);
    // A statement without a new State at A+1 is refused here too, not only by the importer.
    let state = "no new State";
    refused(|s| s.evidence.target_snapshot = [12; 32], state);
}

/// Choices in which no value occurs twice. They break some rules, but the text does not care.
fn distinct() -> Choices {
    let mut choices = choices();
    choices.source.foundation_height = 900_001;
    choices.source.height = 900_002;
    choices.reservations.count = 900_003;
    choices.refused_triggers.count = 900_013;
    choices.stopped_sponsorships.count = 900_014;
    choices.accepted_offline_remainders[0].units = 900_004;
    choices.carried.source_snapshot = [61; 32];
    choices.carried.external_index = [62; 32];
    choices.carried.external_receipts = [63; 32];
    choices.carried.all_index = [64; 32];
    choices.carried.all_receipts = [65; 32];
    choices.replaces = [68; 32];
    let lane = &mut choices.lanes[0];
    lane.lane = 900_005;
    lane.dataspace = 900_006;
    lane.epoch.epoch = 900_007;
    lane.frames = 900_008;
    lane.tip.height = 900_009;
    lane.last_merge = 900_010;
    lane.unexecuted.count = 900_011;
    lane.cursor = Some(LanePoint {
        height: 900_012,
        block: [66; 32],
        result: [67; 32],
    });
    choices
}

/// Every single value of the choices as the text must show it. No type is taken apart with
/// `..`, so a new field does not compile before this list names it.
fn expected(choices: &Choices) -> Vec<String> {
    let Choices {
        source:
            SourceCut {
                network,
                foundation_height,
                foundation_block,
                height,
                block,
                result,
                consensus,
                execution_world,
                post_state,
                snapshot_sha256,
                npos_sha256,
                history,
                committee,
            },
        chain,
        carried:
            CarriedState {
                source_snapshot,
                converted_state,
                published_source,
                monetary_rows,
                external_index,
                external_receipts,
                all_index,
                all_receipts,
                obligations,
            },
        runtime_certificate_sha256,
        release_sha256,
        dispositions_sha256,
        refused_triggers,
        stopped_sponsorships,
        lanes,
        lanes_sha256,
        reservations: ReservationTable { count, sha256 },
        accepted_offline_remainders,
        transactions,
        evidence,
        replaces,
    } = choices;
    let mut digests = vec![
        network,
        foundation_block,
        block,
        result,
        consensus,
        execution_world,
        post_state,
        snapshot_sha256,
        npos_sha256,
        source_snapshot,
        converted_state,
        published_source,
        monetary_rows,
        external_index,
        external_receipts,
        all_index,
        all_receipts,
        obligations,
        runtime_certificate_sha256,
        release_sha256,
        dispositions_sha256,
        lanes_sha256,
        sha256,
        evidence,
        replaces,
    ];
    digests.extend(history);
    digests.extend(transactions);
    let mut values = vec![
        foundation_height.to_string(),
        height.to_string(),
        count.to_string(),
        chain.clone(),
    ];
    for row in lanes {
        let Lane {
            lane,
            dataspace,
            incarnation,
            instance,
            committee,
            epoch: LaneEpoch { epoch, context },
            // The words for each state have their own test.
            state: _,
            frames,
            tip,
            cursor,
            last_merge,
            unexecuted: Unexecuted { count, sha256 },
        } = row;
        digests.extend([incarnation, instance, committee, context, sha256]);
        values.extend([lane.to_string(), dataspace.to_string()]);
        values.extend([epoch, frames, last_merge].map(ToString::to_string));
        values.push(count.to_string());
        for LanePoint {
            height,
            block,
            result,
        } in std::iter::once(tip).chain(cursor)
        {
            values.push(height.to_string());
            digests.extend([block, result]);
        }
    }
    for OfflineRemainder {
        scheme,
        asset,
        units,
    } in accepted_offline_remainders
    {
        digests.extend([scheme, asset]);
        values.push(units.to_string());
    }
    values.extend(digests.into_iter().map(hex::encode));
    values.extend(committee.iter().map(ToString::to_string));
    for SignedList { count, sha256 } in [refused_triggers, stopped_sponsorships] {
        values.push(count.to_string());
        values.push(hex::encode(sha256));
    }
    values
}

#[test]
fn an_operator_reads_every_bound_value() {
    // Each value stands in the text exactly once, so none can hide behind an equal one.
    let distinct = distinct();
    let text = distinct.lines().join("\n");
    let expected = expected(&distinct);
    for value in expected {
        assert_eq!(text.matches(&value).count(), 1, "{value}");
    }
    let choices = choices();
    let text = choices.lines().join("\n");
    for value in [
        choices.source.network,
        choices.source.result,
        choices.carried.source_snapshot,
        choices.carried.converted_state,
        choices.carried.published_source,
        choices.runtime_certificate_sha256,
        choices.release_sha256,
        choices.dispositions_sha256,
        choices.lanes_sha256,
        choices.reservations.sha256,
        choices.transactions[0],
        choices.transactions[1],
    ] {
        assert!(text.contains(&hex::encode(value)));
    }
    assert!(text.contains("reserved names    87"));
    // Each group says where its values come from, and no more than the importer checks.
    let hex = |value: [u8; 32]| hex::encode(value);
    let carried = &choices.carried;
    assert!(text.contains(&format!(
        "\nConverted State at A\n  SHA-256           {}\n  from snapshot     {}\n\
         Root of the converted State, as convert-state wrote it\n  its root          {}\n\
         Compared in the old and the converted State\n  money rows        {}\n  \
         obligations       {}\nTransaction history, from the archive\n  external index    {}\n",
        hex(carried.converted_state),
        hex(carried.source_snapshot),
        hex(carried.published_source),
        hex(carried.monetary_rows),
        hex(carried.obligations),
        hex(carried.external_index),
    )));
    let head = |choices: &Choices, replaced: &str| {
        let text = choices.lines().join("\n");
        let head = format!(
            "Last old block (A)  height 6001\n                    hash   {}\n\n\
             Replaces choices    {replaced}\n\nLanes that continue",
            hex::encode(choices.source.block)
        );
        assert!(text.starts_with(&head), "{text}");
    };
    head(&choices, "none, these are the first");
    let mut later = choices.clone();
    later.replaces = [68; 32];
    let told = "These take their place once four validators sign. A certified old block may still be finished.";
    head(
        &later,
        &format!("{}\n{:20}{told}", hex::encode([68; 32]), ""),
    );
    assert!(text.contains("OFFLINE MONEY GIVEN UP"));
    assert!(text.contains("units 100"));
    // These four lines stand between the contract table and the multisig table.
    assert!(text.contains(&format!(
        "\nContract table      {}\nRefused triggers    {}\n  their number      2\n\
         Sponsor rules ended {}\n  their number      1\nMultisig table      {}\n",
        hex(choices.dispositions_sha256),
        hex([25; 32]),
        hex([26; 32]),
        hex(choices.reservations.sha256),
    )));
    let mut none = choices;
    none.accepted_offline_remainders.clear();
    none.refused_triggers = SignedList::default();
    let text = none.lines().join("\n");
    assert!(text.contains("Offline money given up: none"));
    assert!(text.contains(&format!(
        "\nRefused triggers    {}\n  their number      0\n",
        hex(sha(&[]))
    )));
    let text = facts().lines().join("\n");
    for value in [41, 42, 43, 44, 45, 46, 49] {
        assert!(text.contains(&hex::encode([value; 32])));
    }
}

#[test]
fn every_value_of_a_lane_changes_the_text() {
    let text = lanes::lines(&[lane()]);
    let changes: [fn(&mut Lane); 20] = [
        |row| row.lane += 1,
        |row| row.dataspace += 1,
        |row| row.incarnation[0] ^= 1,
        |row| row.instance[0] ^= 1,
        |row| row.committee[0] ^= 1,
        |row| row.epoch.epoch += 1,
        |row| row.epoch.context[0] ^= 1,
        |row| row.state = LaneState::Retired(5900),
        |row| row.frames += 1,
        |row| row.tip.height += 1,
        |row| row.tip.block[0] ^= 1,
        |row| row.tip.result[0] ^= 1,
        |row| row.cursor = None,
        |row| row.cursor.as_mut().unwrap().height += 1,
        |row| row.cursor.as_mut().unwrap().block[0] ^= 1,
        |row| row.cursor.as_mut().unwrap().result[0] ^= 1,
        |row| row.last_merge += 1,
        |row| row.unexecuted.count += 1,
        |row| row.unexecuted.count = 0,
        |row| row.unexecuted.sha256[0] ^= 1,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut row = lane();
        change(&mut row);
        assert_ne!(lanes::lines(&[row]), text, "{index}");
    }
    // The same where a lane has no block and no list of transactions, and where the block of
    // the retirement is another one.
    let mut empty = lane();
    empty.tip.height = 0;
    empty.unexecuted.count = 0;
    empty.state = LaneState::Retired(5900);
    let text = lanes::lines(std::slice::from_ref(&empty));
    let changes: [fn(&mut Lane); 4] = [
        |row| row.tip.block[0] ^= 1,
        |row| row.tip.result[0] ^= 1,
        |row| row.unexecuted.sha256[0] ^= 1,
        |row| row.state = LaneState::Retired(5901),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut row = empty.clone();
        change(&mut row);
        assert_ne!(lanes::lines(&[row]), text, "{index}");
    }
}

/// The seat signer prints these lines for operation 4.
#[test]
fn an_operator_reads_every_value_of_the_statement() {
    let text = statement_lines(&plan(&statement()));
    let joined = text.join("\n");
    let Statement {
        boundary:
            TairaEncodingBoundaryV1 {
                network,
                foundation_height,
                foundation_block,
                last_archived,
                archived_block,
                archived_result,
                current_block,
                current_result,
            },
        source_consensus,
        source_execution_world,
        source_state,
        committee,
        evidence:
            TairaMigrationEvidenceV1 {
                source_snapshot,
                published_source,
                monetary_rows,
                external_index,
                external_receipts,
                all_index,
                all_receipts,
                obligations,
                authorization,
                release,
                target_snapshot,
                published_target,
                target_context,
                successor_block,
                successor_result,
                reservations_count,
                reservations_sha256,
            },
    } = statement();
    for value in [
        network.as_bytes(),
        foundation_block.as_ref(),
        archived_block.as_ref(),
        &archived_result,
        current_block.as_ref(),
        &current_result,
        &source_consensus,
        &source_execution_world,
        &source_state,
        &source_snapshot,
        &published_source,
        &monetary_rows,
        &external_index,
        &external_receipts,
        &all_index,
        &all_receipts,
        &obligations,
        &authorization,
        &release,
        &target_snapshot,
        &published_target,
        &target_context,
        successor_block.as_ref(),
        &successor_result,
        &reservations_sha256,
    ] {
        let value = hex::encode(value);
        assert_eq!(joined.matches(&value).count(), 1, "{value}");
    }
    for key in &committee {
        assert_eq!(joined.matches(&key.to_string()).count(), 1);
    }
    for line in [
        format!("Last old block (A)  height {last_archived}"),
        format!("Foundation height   {foundation_height}"),
        // Signed in front of the statement, and the same for every statement.
        format!("Chain               {TAIRA_CHAIN_ID_V1}"),
        format!("  reserved names    {reservations_count}"),
        format!("First new block     {}", last_archived + 1),
        format!("Second new block    {}", last_archived + 2),
    ] {
        assert!(text.contains(&line), "{line}");
    }
    // Each group says where its values come from, and no more than the importer checks.
    let hex = |value: [u8; 32]| hex::encode(value);
    assert!(joined.contains(&format!(
        "\nRoot of the converted State, as convert-state wrote it\n  its root          {}\n\
         Compared in the old and the converted State\n  money rows        {}\n  \
         obligations       {}\nTransaction history, from the archive\n  external index    {}\n",
        hex(published_source),
        hex(monetary_rows),
        hex(obligations),
        hex(external_index),
    )));
    // The committee is an ordered list.
    let mut swapped = statement();
    swapped.committee.swap(0, 1);
    assert_ne!(statement_lines(&plan(&swapped)), text);
}

#[test]
fn a_release_without_one_of_its_programs_is_refused() {
    assert_eq!(
        Release::open(&encode(&release()).unwrap()).unwrap(),
        release()
    );
    let changes: [fn(&mut Release); 10] = [
        |r| r.network[0] ^= 1,
        |r| r.image_sha256 = [0; 32],
        |r| r.source.record_sha256 = [0; 32],
        |r| r.source.seat_signer_sha256 = [0; 32],
        |r| r.source.cut_run_sha256 = [0; 32],
        |r| r.source.verify_history_sha256 = [0; 32],
        |r| r.source.cut_transactions_sha256 = [0; 32],
        |r| r.source.commit = "0".repeat(40),
        |r| r.source.tree.clear(),
        |r| r.source.signer = "a".repeat(40),
    ];
    for change in changes {
        let mut release = release();
        change(&mut release);
        assert!(Release::open(&encode(&release).unwrap()).is_err());
    }
}

#[test]
fn a_program_names_its_own_digest() {
    use sha2::{Digest as _, Sha256};
    let file = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let digest: [u8; 32] = Sha256::digest(file).into();
    assert_eq!(release::own_program().unwrap(), digest);
}
