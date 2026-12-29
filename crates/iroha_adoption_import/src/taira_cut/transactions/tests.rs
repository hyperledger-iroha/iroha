//! Synthetic transactions. The keys come from fixed seeds.
use std::{num::NonZeroU64, time::Duration};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::address::ChainDiscriminantGuard,
    block::{BlockExecutionContextBundle, BlockHeader, BlockPayload, SignedBlock},
    isi::InstructionBox,
    nexus::FeeSponsorProgramId,
    sumeragi_lanes::SumeragiLaneMergeSection,
    transaction::{
        IvmBytecode, SignedAttachmentsV1, SignedTransaction, TransactionBuilder,
        TransactionEntrypoint,
    },
};
use iroha_model_base::metadata::Metadata;

use super::{
    super::{
        AllowedTransactions, block_carries_one_of, carries_only,
        replaced::Earlier,
        tests::{Files, release},
    },
    *,
};

const COMMIT: &str = "1111111111111111111111111111111111111111";

fn network(bytes: [u8; 32]) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)))
}

fn key() -> KeyPair {
    KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519)
}

fn builder(network: NetworkId) -> TransactionBuilder {
    let mut builder = TransactionBuilder::new(
        network,
        AccountId::new(key().public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1_000));
    builder.set_ttl(Duration::from_millis(5_000));
    builder
}

fn sealed(builder: TransactionBuilder) -> Vec<u8> {
    builder.sign(key().private_key()).encode_wire_v1().unwrap()
}

/// One synthetic wire. The key comes from a fixed seed.
fn wire(network: NetworkId, instructions: Vec<InstructionBox>, life: Option<u64>) -> Vec<u8> {
    let mut builder = builder(network);
    if let Some(life) = life {
        builder.set_ttl(Duration::from_millis(life));
    }
    sealed(builder.with_instructions(instructions))
}

/// The admission reads this name and refuses the transaction above the height.
fn height_limit() -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert("expires_at_height".parse().unwrap(), 5_u64);
    metadata
}

fn log(text: &str) -> InstructionBox {
    Log::new(Level::INFO, text.to_owned()).into()
}

fn pair() -> [Vec<u8>; 2] {
    pair_of(COMMIT)
}

fn pair_of(commit: &str) -> [Vec<u8>; 2] {
    [Position::First, Position::Second].map(|position| {
        wire(
            network(TAIRA_NETWORK_ID_V1),
            vec![log(&text(position, commit))],
            Some(5_000),
        )
    })
}

/// Ruling 58. The request is refused below 8 hours, warns below 18, and is silent above.
#[test]
fn new_choices_need_a_pair_with_enough_life_left() {
    let hour = 60 * 60 * 1_000;
    let life = 72 * hour;
    let wires = [Position::First, Position::Second].map(|position| {
        wire(
            network(TAIRA_NETWORK_ID_V1),
            vec![log(&text(position, COMMIT))],
            Some(life),
        )
    });
    let mut pair = check([&wires[0], &wires[1]], COMMIT).unwrap();
    // The second one ends an hour before the first one, so its end counts.
    pair[1].expires_ms -= hour;
    let end = pair[1].expires_ms;
    let at = |left: u64| require_time_to_sign(&pair, end - left);
    assert_eq!(at(70 * hour), Ok(None));
    assert_eq!(at(18 * hour), Ok(None));
    let start = time(end - 6 * hour);
    for left in [18 * hour - 1, 8 * hour] {
        let warning = at(left).unwrap().unwrap();
        let words = "WARNING: less than 18 hours are left for both transactions: ";
        assert!(warning.starts_with(words), "{warning}");
        assert!(warning.contains(&start) && !warning.contains('\n'));
    }
    for left in [8 * hour - 1, 7 * hour, 0] {
        let said = at(left).unwrap_err();
        assert!(said.contains("for A+2") && said.contains(&start), "{said}");
    }
    assert!(require_time_to_sign(&pair, end + 1).is_err());
    assert!(require_time_to_sign(&pair, u64::MAX).is_err());
    let said = require_time_to_sign(&pair, 999).unwrap_err();
    assert!(said.contains("dated after the clock"), "{said}");
    // The page names the same moment and no clock.
    assert_eq!(
        deadline(&pair),
        format!(
            "The run refuses both transactions from {start} on, six hours before one of them ends."
        )
    );
    pair.swap(0, 1);
    assert!(deadline(&pair).contains(&start));
}

#[test]
fn the_account_that_pays_is_the_sponsor_or_the_signer() {
    let [first, second] = pair();
    let [mut one, _] = check([&first, &second], COMMIT).unwrap();
    assert_eq!(one.payer(), &one.authority);
    let sponsor = KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519);
    let sponsor = AccountId::new(sponsor.public_key().clone());
    let program = FeeSponsorProgramId::new(sponsor.clone(), "retail".parse().unwrap());
    one.fees = FeePaymentIntent::sponsor(program, 1, Vec::new(), None);
    assert_eq!(one.payer(), &sponsor);
}

#[test]
fn two_log_entries_for_this_release_are_accepted_in_their_order_only() {
    let [first, second] = pair();
    let [one, two] = check([&first, &second], COMMIT).unwrap();
    assert_eq!(one.sha256, <[u8; 32]>::from(Sha256::digest(&first)));
    assert_eq!(two.sha256, <[u8; 32]>::from(Sha256::digest(&second)));
    assert_eq!((one.created_ms, one.expires_ms), (1_000, 6_000));
    assert!(check([&second, &first], COMMIT).is_err());
    assert!(check([&first, &first], COMMIT).is_err());
    assert!(check([&second, &second], COMMIT).is_err());
    assert!(check([&first, &second], &"2".repeat(40)).is_err());
}

/// The corrected release has another commit. New choices may name an old transaction again, here
/// the one for A+1, and then its text keeps the old commit.
#[test]
fn a_transaction_names_the_commit_of_the_choices_that_brought_it() {
    let sha = |wire: &[u8]| <[u8; 32]>::from(Sha256::digest(wire));
    let [old_first, old_second] = pair();
    let first = Files::new(&release(), |c| {
        c.transactions = [sha(&old_first), sha(&old_second)];
    });
    assert_eq!(release().source.commit, COMMIT);
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    let new = "3".repeat(40);
    let [new_first, new_second] = pair_of(&new);

    let checked = earlier.check_transactions([&old_first, &new_second], &new);
    let [kept, changed] = checked.unwrap();
    assert_eq!(kept.sha256, sha(&old_first));
    assert_eq!(changed.sha256, sha(&new_second));
    earlier
        .check_transactions([&new_first, &new_second], &new)
        .unwrap();
    earlier
        .check_transactions([&old_first, &old_second], &new)
        .unwrap();
    // Without the earlier choices nothing explains the old commit.
    let alone = Earlier::default();
    assert!(
        alone
            .check_transactions([&old_first, &new_second], &new)
            .is_err()
    );
    // A new transaction with the old commit, which no link of the chain chose.
    let mut other = builder(network(TAIRA_NETWORK_ID_V1));
    other.set_creation_time(Duration::from_millis(1_001));
    let other = sealed(other.with_instructions([log(&text(Position::First, COMMIT))]));
    for bad in [
        [&other, &new_second],
        // Each transaction belongs to its own block.
        [&old_second, &new_second],
        [&old_first, &old_first],
    ] {
        let bad = bad.map(Vec::as_slice);
        assert!(earlier.check_transactions(bad, &new).is_err());
    }
}

/// Six hours before the order, for both. A final block needs no lifetime any more.
#[test]
fn only_a_transaction_without_a_final_block_needs_six_hours() {
    let life = 4 * LIFETIME_LEFT_MS;
    let [mut first, second] = {
        let [first, second] = pair();
        check([&first, &second], COMMIT).unwrap()
    };
    let mut second = Checked {
        created_ms: 2_000,
        expires_ms: 2_000 + life,
        ..second
    };
    first.expires_ms = 1_000 + life;
    let last = first.expires_ms - LIFETIME_LEFT_MS;
    assert_eq!(LIFETIME_LEFT_MS, 21_600_000);

    let pair = [first.clone(), second.clone()];
    require_lifetime(&pair, None, 2_000).unwrap();
    require_lifetime(&pair, None, last).unwrap();
    let said = require_lifetime(&pair, None, last + 1).unwrap_err();
    assert!(
        said.contains("A+1 is valid for less than six hours"),
        "{said}"
    );
    let said = require_lifetime(&pair, None, 1_999).unwrap_err();
    assert!(said.contains("A+2 is dated after"), "{said}");
    assert!(require_lifetime(&pair, None, u64::MAX).is_err());

    // A+1 is final: its transaction may have ended, the other one may not.
    let end = pair[1].expires_ms;
    require_lifetime(&pair, Some(Position::First), last + 1).unwrap();
    let said = require_lifetime(&pair, Some(Position::First), end).unwrap_err();
    assert!(said.contains("A+2 is valid for less"), "{said}");
    second.expires_ms = end + life;
    let renewed = [first, second];
    require_lifetime(&renewed, Some(Position::First), end).unwrap();
    // Both are final.
    require_lifetime(&pair, Some(Position::Second), end + life).unwrap();
}

#[test]
fn any_other_transaction_is_refused() {
    let [first, second] = pair();
    let taira = network(TAIRA_NETWORK_ID_V1);
    let good = log(&text(Position::First, COMMIT));
    let mut changed = first.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    for (bad, reason) in [
        (Vec::new(), "missing"),
        (vec![1; WIRE_LIMIT + 1], "too long"),
        (first[1..].to_vec(), "canonical wire"),
        ([first.as_slice(), &[0]].concat(), "canonical wire"),
        (
            wire(network([0x25; 32]), vec![good.clone()], Some(5_000)),
            "another network",
        ),
        (wire(taira, Vec::new(), Some(5_000)), "one log entry"),
        (
            wire(taira, vec![good.clone(), good.clone()], Some(5_000)),
            "one log entry",
        ),
        (
            wire(taira, vec![log("taira-cut:v1 A+1")], Some(5_000)),
            "another release",
        ),
        (
            wire(
                taira,
                vec![Log::new(Level::WARN, text(Position::First, COMMIT)).into()],
                Some(5_000),
            ),
            "another release",
        ),
        (
            sealed(
                builder(taira)
                    .with_instructions([good.clone()])
                    .with_metadata(height_limit()),
            ),
            "no metadata",
        ),
    ] {
        let error = check([&bad, &second], COMMIT).unwrap_err().to_string();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    // Whatever the last byte belongs to, a changed file is never accepted.
    assert!(check([&changed, &second], COMMIT).is_err());
}

/// The rest of the rules on the unsigned content. The ordinary builder refuses to sign some of
/// these, but a file can hold them.
#[test]
fn every_part_beside_the_log_entry_is_looked_at() {
    let wanted = text(Position::First, COMMIT);
    let good = builder(network(TAIRA_NETWORK_ID_V1))
        .with_instructions([log(&wanted)])
        .payload()
        .clone();
    assert_eq!(content(&good, &wanted).unwrap(), 6_000);
    let refused = |change: fn(&mut TransactionPayload), reason: &str| {
        let mut payload = good.clone();
        change(&mut payload);
        let error = content(&payload, &wanted).unwrap_err();
        assert!(error.reason().contains(reason), "{reason}: {error}");
    };
    refused(|p| p.domain = TransactionDomain::Genesis, "no network");
    refused(
        |p| p.domain = TransactionDomain::Network(network([0x25; 32])),
        "another network",
    );
    refused(
        |p| p.instructions = Executable::Ivm(IvmBytecode::from_compiled(vec![1])),
        "one log entry",
    );
    refused(|p| p.metadata = height_limit(), "no metadata");
    refused(
        |p| {
            let none = SignedAttachmentsV1::from_parts_unvalidated(Vec::new(), Vec::new());
            p.attachments = Some(none);
        },
        "no attachment",
    );
    refused(|p| p.time_to_live_ms = None, "no lifetime");
    refused(
        |p| p.time_to_live_ms = NonZeroU64::new(u64::MAX),
        "no lifetime",
    );
}

#[test]
fn a_foreign_signature_is_refused() {
    let [first, second] = pair();
    let taira = network(TAIRA_NETWORK_ID_V1);
    let good = log(&text(Position::First, COMMIT));
    // Sign the same log one millisecond later, then attach that signature to the original
    // payload. Re-encode the transaction so every wire field and checksum remains valid.
    let mut later = builder(taira);
    later.set_creation_time(Duration::from_millis(1_001));
    let later = later
        .with_instructions([good.clone()])
        .sign(key().private_key());
    later.verify_signature().unwrap();
    let swapped = builder(taira)
        .with_instructions([good])
        .try_build_with_signature(later.signature().payload().clone(), key().public_key())
        .unwrap();
    let original = DecodedVersionedSignedTransaction::decode_versioned(&first).unwrap();
    assert_eq!(swapped.payload(), original.signed().payload());
    let swapped = swapped.encode_wire_v1().unwrap();
    assert_ne!(swapped, first);
    check([&first, &second], COMMIT).unwrap();
    assert_eq!(
        check([&swapped, &second], COMMIT).unwrap_err().reason(),
        "a transaction of the cut has no valid signature"
    );
}

#[test]
fn a_reader_sees_who_signs_and_pays_and_until_when() {
    let [first, second] = pair();
    let [one, two] = check([&first, &second], COMMIT).unwrap();
    let account = AccountId::new(key().public_key().clone())
        .to_i105_for_discriminant(369)
        .unwrap();
    let text = one.lines(Position::First).join("\n");
    assert_eq!(
        text,
        format!(
            "Transaction in A+1\n  SHA-256           {}\n  signed by         {account}\n  \
             fees paid by      the same account\n  fee limit         none named\n  \
             gas limit         none\n  nonce             none\n  \
             created           1970-01-01 00:00:01 UTC (1000 ms)\n  \
             valid until       1970-01-01 00:00:06 UTC (6000 ms)",
            hex::encode(Sha256::digest(&first))
        )
    );
    assert!(two.lines(Position::Second)[0].ends_with("A+2"));
    // The address has the form of this network, whatever the program is set to.
    let other_network = ChainDiscriminantGuard::enter(753);
    assert_eq!(one.lines(Position::First).join("\n"), text);
    drop(other_network);
    // Every other value in its turn changes the text.
    let payer = AccountId::new(
        KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let program = FeeSponsorProgramId::new(payer.clone(), "synthetic".parse().unwrap());
    let changed = [
        Checked {
            sha256: [9; 32],
            ..one.clone()
        },
        Checked {
            authority: payer,
            ..one.clone()
        },
        Checked {
            fees: FeePaymentIntent::sponsor(program, 3, Vec::new(), None),
            ..one.clone()
        },
        Checked {
            fees: FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(77)),
            ..one.clone()
        },
        Checked {
            nonce: Some(5),
            ..one.clone()
        },
        Checked {
            created_ms: 2_000,
            ..one.clone()
        },
        Checked {
            expires_ms: 7_000,
            ..one.clone()
        },
    ];
    for other in changed {
        assert_ne!(other.lines(Position::First).join("\n"), text);
    }
    // Somebody else chose the name of the program.
    let hidden = FeeSponsorProgramId::new(one.authority.clone(), "caf\u{e9}".parse().unwrap());
    let hidden = Checked {
        fees: FeePaymentIntent::sponsor(hidden, 3, Vec::new(), None),
        ..one
    };
    let text = hidden.lines(Position::First).join("\n");
    assert!(text.contains(" program caf<U+00E9> revision 3"), "{text}");
}

/// The entries of this block are exactly the chosen ones. A merge whose transactions were all
/// left out adds none, so only the block itself shows it.
#[test]
fn a_new_block_must_not_merge_a_lane() {
    let [first, second] = pair();
    let [one, _] = check([&first, &second], COMMIT).unwrap();
    let signed = builder(network(TAIRA_NETWORK_ID_V1))
        .with_instructions([log(&text(Position::First, COMMIT))])
        .sign(key().private_key());
    let block = |lane_merge: Option<SumeragiLaneMergeSection>| {
        SignedBlock::unsigned_with_payload(BlockPayload {
            header: BlockHeader::new(NonZeroU64::new(9).unwrap(), None, None, 1_000, 0),
            external_entrypoints: vec![TransactionEntrypoint::from(signed.clone())],
            da_commitments: None,
            da_proof_policies: None,
            da_pin_intents: None,
            npos_consensus_effects: None,
            global_beacon_pulse: None,
            execution_context: Some(BlockExecutionContextBundle {
                version: 1,
                external: Vec::new(),
                lane_merge,
            }),
        })
    };
    let allowed = [one.sha256];
    let found = block_carries_one_of(&block(None), &allowed).unwrap();
    assert_eq!(found, one.sha256);
    let merged = block(Some(SumeragiLaneMergeSection::default()));
    carries_only(merged.external_entrypoints_slice(), &one.sha256).unwrap();
    let refused = block_carries_one_of(&merged, &allowed).unwrap_err();
    assert!(refused.reason().contains("merges a lane"), "{refused}");
    assert!(block_carries_one_of(&block(None), &[[1; 32]]).is_err());
    assert!(block_carries_one_of(&block(None), &[]).is_err());
}

/// Ruling 55: new choices may name new transactions at any time, and an old block that has a
/// certificate is finished. So the transaction of an earlier link is right in a final block.
#[test]
fn a_final_block_may_carry_the_transaction_of_an_earlier_link() {
    let sha = |signed: &SignedTransaction| -> [u8; 32] {
        Sha256::digest(signed.encode_wire_v1().unwrap()).into()
    };
    let signed = |position, created_ms| -> SignedTransaction {
        let mut builder = builder(network(TAIRA_NETWORK_ID_V1));
        builder.set_creation_time(Duration::from_millis(created_ms));
        builder
            .with_instructions([log(&text(position, COMMIT))])
            .sign(key().private_key())
    };
    let pair = |created_ms| {
        [Position::First, Position::Second].map(|position| signed(position, created_ms))
    };
    let (old, new, unknown) = (pair(1_000), pair(1_001), pair(1_002));
    let first = Files::new(&release(), |c| c.transactions = old.each_ref().map(sha));
    let second = Files::new(&release(), |c| {
        c.replaces = first.signed.sha256();
        c.transactions = new.each_ref().map(sha);
    });
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    let choices = second.signed.choices();
    let allowed = AllowedTransactions::of(choices, second.programs(), &earlier).unwrap();
    let carried = |height: u64, only: &SignedTransaction| {
        let block = SignedBlock::unsigned_with_payload(BlockPayload {
            header: BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, 1_000, 0),
            external_entrypoints: vec![TransactionEntrypoint::from(only.clone())],
            da_commitments: None,
            da_proof_policies: None,
            da_pin_intents: None,
            npos_consensus_effects: None,
            global_beacon_pulse: None,
            execution_context: None,
        });
        allowed.carried_by(&block)
    };
    for (place, height, block) in [(0, 6002, "A+1"), (1, 6003, "A+2")] {
        for (pair, replaced) in [(&new, None), (&old, Some(1))] {
            let named = carried(height, &pair[place]).unwrap();
            assert_eq!((named.block, named.replaced), (block, replaced));
            assert_eq!(named.sha256, sha(&pair[place]));
        }
        // The transactions of the other new block, and one that no link names.
        for wrong in [&new[1 - place], &old[1 - place], &unknown[place]] {
            let refused = carried(height, wrong).unwrap_err();
            let said = refused.reason();
            assert!(said.contains("another transaction"), "{said}");
        }
    }
    for height in [6001, 6004] {
        let refused = carried(height, &new[0]).unwrap_err();
        let said = refused.reason();
        assert!(said.contains("neither A+1 nor A+2"), "{said}");
    }
}

#[test]
fn times_are_written_in_utc() {
    for (ms, wanted) in [
        (0, "1970-01-01 00:00:00 UTC (0 ms)"),
        (951_782_400_000, "2000-02-29 00:00:00 UTC (951782400000 ms)"),
        (
            1_798_156_799_999,
            "2026-12-24 23:59:59 UTC (1798156799999 ms)",
        ),
        (
            4_107_542_400_000,
            "2100-03-01 00:00:00 UTC (4107542400000 ms)",
        ),
    ] {
        assert_eq!(time(ms), wanted);
    }
}

/// The four chose the exact bytes of two transactions. A block with another valid transaction
/// is an ordinary block for the votes, so this comparison is the only one that finds it.
#[test]
fn a_new_block_carries_the_chosen_transaction_and_nothing_else() {
    let signed = |position| -> SignedTransaction {
        builder(network(TAIRA_NETWORK_ID_V1))
            .with_instructions([log(&text(position, COMMIT))])
            .sign(key().private_key())
    };
    let [first, second] = [Position::First, Position::Second].map(signed);
    let [one, two] = [&first, &second].map(|signed| TransactionEntrypoint::from(signed.clone()));
    let chosen = check(
        [
            &first.encode_wire_v1().unwrap(),
            &second.encode_wire_v1().unwrap(),
        ],
        COMMIT,
    )
    .unwrap()
    .map(|checked| checked.sha256);
    carries_only(std::slice::from_ref(&one), &chosen[0]).unwrap();
    carries_only(std::slice::from_ref(&two), &chosen[1]).unwrap();
    for (carried, reason) in [
        (vec![two.clone()], "another transaction"),
        (Vec::new(), "exactly one"),
        (vec![one.clone(), two], "exactly one"),
        (vec![one.clone(), one], "exactly one"),
    ] {
        let refused = carries_only(&carried, &chosen[0]).unwrap_err();
        assert!(refused.reason().contains(reason), "{refused}");
    }
}
