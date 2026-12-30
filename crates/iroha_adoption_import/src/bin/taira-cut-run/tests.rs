//! What the run refuses, with synthetic keys, blocks and folders.
//!
//! No test votes or opens a State at A. Only the explicitly marked replays read the
//! original archive. `cut-run.md` describes the remaining checks for T1 through T8.

use super::{
    again::{Again, Final, bad_leftover, final_blocks},
    board::{Board, Phase, Report},
    check::{
        self, Tried, Tries, alive, also, differences, planned, ready, room, shared_proof, times,
        trials,
    },
    due::Due,
    engine::fill,
    finish::{
        CERTIFICATE, Commission, EVIDENCE, Facts, REQUEST, TARGET_CONTEXT, TARGET_SNAPSHOT,
        hand_over, pair_lines, refuse_existing, require_context, same_blocks, same_made,
        snapshot_signatures, wrong_signature,
    },
    fits::{self, RELEASE_LIMIT, Size, Target, only_before},
    limits::{Limits, RecordPlaces, bodies, context_limit, copy_limit, history, snapshot_folder},
    locked::{Bound, Locked, Made, bound_by, look},
    network::private_addresses,
    order,
    pair::Pair,
    records::{self, RecordsStep, decode, epoch_line},
    seat::Records,
    signed::{
        LIFETIME_LEFT_MS, Signed, archived_source, require_lifetime, same_source, source_snapshot,
    },
    source::{Places, Source, apart, node_directory},
    store_copy::{
        COPY_PREFIX, RESERVE, StoppedStore, blocks_after, copies, old_copies, require_lasting,
        require_space, size, volatile,
    },
    vote::{Engine, Round, Step},
    *,
};
use crate::migration::offline_money::fixture;
use iroha_adoption_import::taira_cut::{
    CHOICES_FILE, Choices, FACTS_FILE, RunBlock, RunFacts, SignedChoices, SourceCut,
    TRANSACTION_FILES, lanes,
    release::{Release, SourceRecord},
    replaced::EVIDENCE_FILE,
    transactions::{self, Checked, Position},
};
use iroha_config::parameters::{actual, defaults};
use iroha_core::{
    queue::Error as Refusal,
    snapshot::taira_candidate::TairaCandidateError,
    state::{
        AllocationBudget, taira_successor::cold::SnapshotNeeds,
        upgrade_checkpoint::UpgradeCheckpointV1,
    },
    sumeragi::{
        crypto::{BlsCrypto, core_key},
        records::{FileRecordStore, SafetyRecord, predecessor},
    },
};
use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature};
use iroha_data_model::{
    Level,
    account::AccountId,
    block::{BlockPayload, SignedBlock},
    isi::Log,
    runtime::definition::{DefinitionId, SelectionId},
    sumeragi_finality::{
        SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaEncodingBoundaryV1,
            migration::{
                FOUNDATION_BLOCK, FOUNDATION_HEIGHT, MigrationError, TairaMigrationEvidenceV1,
                TairaMigrationPlanV1,
            },
        },
    },
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder, TransactionEntrypoint},
};
use iroha_fs::PrivateDirectory;
use iroha_sumeragi::{
    message::{Qc, VoteKind},
    safety::{RecordedProposal, RecordedTimeout, RecordedVote},
    types::{
        AggregateSignature, Bitmap, EpochId, Hash32, SIGNATURE_LEN, Signature as CoreSignature,
    },
};
use std::{collections::BTreeMap, fs, num::NonZeroU64, path::PathBuf, time::Duration};
use tempfile::TempDir;

const COMMIT: &str = "1111111111111111111111111111111111111111";
const CREATED: u64 = 1_000;
const LIFE: u64 = 86_400_000;

/// An input of an ignored test, from the environment.
fn real(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn refusal<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(error) => error.to_string(),
    }
}

/// A private folder `name` in a new temporary folder.
fn private(home: &TempDir, name: &str) -> (PathBuf, PrivateDirectory) {
    let path = home.path().canonicalize().unwrap().join(name);
    let folder = PrivateDirectory::open_or_create(&path).unwrap();
    (path, folder)
}

// ---------------------------------------------------------------- signed choices and money

fn open_state() -> Vec<u8> {
    fixture::open_world().0.snapshot()
}

/// Hard requirement (a). Without the call of `check_signed` the first line succeeds.
#[test]
fn open_offline_money_needs_the_list_of_the_signed_choices() {
    let source = open_state();
    let empty = fixture::signed(&source, Vec::new());
    let reason = refusal(source_snapshot(source.clone(), &empty));
    assert!(reason.contains("offline_money_refused=1711"), "{reason}");

    let accepted = fixture::signed(&source, fixture::exact());
    let opened = source_snapshot(source.clone(), &accepted).unwrap();
    assert_eq!(opened.bytes(), source);

    let settled = fixture::settled_world().snapshot();
    let nothing_open = fixture::signed(&settled, Vec::new());
    source_snapshot(settled, &nothing_open).unwrap();
}

#[test]
fn the_signed_last_block_must_be_the_one_of_the_archive() {
    let signed = fixture::signed(&open_state(), fixture::exact());
    let signed = &signed.choices().source;
    same_source(signed, signed).unwrap();
    let changed = |change: fn(&mut SourceCut)| {
        let mut found = signed.clone();
        change(&mut found);
        refusal(same_source(signed, &found))
    };
    assert!(changed(|found| found.block[0] ^= 1).contains("the last old block differs"));
    assert!(changed(|found| found.result[0] ^= 1).contains("its result differs"));
    assert!(changed(|found| found.execution_world[0] ^= 1).contains("its World root differs"));
    assert!(changed(|found| found.committee.swap(0, 1)).contains("four validators"));
    assert!(changed(|found| found.foundation_height += 1).contains("foundation"));
}

/// The digest of the running program that [`complete_local`] names.
const PROGRAM: [u8; 32] = [13; 32];

/// A LOCAL that misses nothing, signed by [`validators`]. These four keys are invented: they are
/// no validators of any archive. `change` edits the choices before they are signed.
fn complete_local(home: &TempDir, name: &str, change: impl FnOnce(&mut Choices)) -> PathBuf {
    local_of(home, name, COMMIT, wires(), change)
}

/// [`complete_local`] for a release from `commit` and with these transactions.
fn local_of(
    home: &TempDir,
    name: &str,
    commit: &str,
    wires: [Vec<u8>; 2],
    change: impl FnOnce(&mut Choices),
) -> PathBuf {
    let snapshot = fixture::settled_world().snapshot();
    let release = Release {
        network: TAIRA_NETWORK_ID_V1,
        validator: "synthetic".to_owned(),
        image_size: 1,
        image_sha256: [1; 32],
        build_sha256: [2; 32],
        source: SourceRecord {
            record_sha256: [10; 32],
            commit: commit.to_owned(),
            tree: "2".repeat(40),
            signer: "A".repeat(40),
            features_sha256: [11; 32],
            seat_signer_sha256: [12; 32],
            cut_run_sha256: PROGRAM,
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
    };
    let evidence = release.evidence_head().into_bytes();
    let release = norito::encode_canonical(&release).unwrap();

    let mut choices = fixture::signed(&snapshot, Vec::new()).choices().clone();
    choices.release_sha256 = sha256(&release);
    choices.evidence = sha256(&evidence);
    choices.transactions = wires.each_ref().map(|wire| sha256(wire));
    change(&mut choices);
    choices.source.committee = validators().each_ref().map(|key| key.public_key().clone());
    choices.lanes_sha256 = sha256(&lanes::encode(&choices.lanes, choices.source.height).unwrap());
    let message = choices.signing_bytes().unwrap();
    let signatures = validators()
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &message));
    let signed = SignedChoices::assemble(choices, signatures).unwrap();

    let (path, folder) = private(home, name);
    let [first, second] = wires;
    for (name, bytes) in [
        (CHOICES_FILE, signed.to_bytes().unwrap()),
        ("release.norito", release),
        (EVIDENCE_FILE, evidence),
        (TRANSACTION_FILES[0], first),
        (TRANSACTION_FILES[1], second),
        ("source.snapshot", snapshot),
    ] {
        folder
            .write_atomic(name, &bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
    }
    path
}

/// LOCAL as every step opens it, but without an archive.
fn open_local(path: &Path) -> Result<Signed> {
    let local = PrivateDirectory::open(path)?;
    Signed::open_with(&local, PROGRAM, |signed| Ok(signed.clone()))
}

/// The first choices, with the two transactions of [`both`].
fn signed(home: &TempDir) -> Signed {
    open_local(&complete_local(home, "local", |_| {})).unwrap()
}

/// Choices that replace the ones of [`signed`] and name two new transactions. Returns these too.
fn replacing(home: &TempDir) -> (Signed, [SignedTransaction; 2]) {
    let first = complete_local(home, "first", |_| {});
    let digest = open_local(&first).unwrap().sha256();
    let corrected = "3".repeat(40);
    let new =
        [Position::First, Position::Second].map(|position| made_at(position, 2_000, &corrected));
    let wires = new.each_ref().map(|one| one.encode_wire_v1().unwrap());
    let second = local_of(home, "second", &corrected, wires, |choices| {
        choices.replaces = digest;
    });
    replace(&first, &second);
    (open_local(&second).unwrap(), new)
}

/// Four keys that [`validators`] does not hold.
fn others() -> [PublicKey; 4] {
    [21, 22, 23, 24].map(|seed| {
        KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
            .public_key()
            .clone()
    })
}

/// Four invented keys sign well-formed choices. `SignedChoices::open` accepts them, because it
/// takes the keys from the same file. Only the comparison with the archive refuses them.
///
/// The first call shows that nothing else in this LOCAL is refused. So without the comparison
/// in `Signed::open_with`, each refusal below becomes a success and the test fails.
#[test]
fn four_invented_keys_are_refused_because_the_archive_names_others() {
    let home = tempfile::tempdir().unwrap();
    let path = complete_local(&home, "local", |_| {});
    let local = PrivateDirectory::open(&path).unwrap();
    Signed::open_with(&local, PROGRAM, |signed| Ok(signed.clone())).unwrap();

    // The archive ends at the same block, but four others finalized it. Then only one of the
    // four is a validator: the own key of the seat, beside three invented ones.
    for own in [None, Some(0)] {
        let reason = refusal(Signed::open_with(&local, PROGRAM, |signed| {
            let mut found = signed.clone();
            found.committee = others();
            if let Some(own) = own {
                found.committee[own] = signed.committee[own].clone();
            }
            Ok(found)
        }));
        assert!(reason.contains("not the four validators"), "{reason}");
    }
}

/// Copy the three files of one LOCAL into the chain of another one, as the operator does before
/// the four sign new choices.
fn replace(old: &Path, new: &Path) {
    let choices = sha256(&fs::read(old.join(CHOICES_FILE)).unwrap());
    let link = PrivateDirectory::open(new)
        .unwrap()
        .ensure_child("replaced")
        .unwrap()
        .ensure_child(hex::encode(choices))
        .unwrap();
    for name in [CHOICES_FILE, "release.norito", EVIDENCE_FILE] {
        link.write_atomic(
            name,
            &fs::read(old.join(name)).unwrap(),
            iroha_fs::PublishMode::CreateNew,
        )
        .unwrap();
    }
}

/// Finding 28, sequences 2 and 3, and rulings 50 and 53. A corrected program has another commit,
/// and the transaction in a final A+1 names the earlier one. A new transaction for A+2 names the
/// new one. This LOCAL is complete only with the files of the first choices.
///
/// The first choices are never the present ones again, also if all their files lie in LOCAL.
#[test]
fn corrected_choices_need_the_files_of_the_replaced_ones() {
    let home = tempfile::tempdir().unwrap();
    let open = open_local;
    let first = complete_local(&home, "first", |_| {});
    let signed = open(&first).unwrap();
    assert!(signed.replaced().is_empty());
    assert_eq!(signed.allowed().present(), chosen());
    assert!(signed.allowed().earlier().is_empty());
    let digest = signed.sha256();

    let corrected = "3".repeat(40);
    let new = made_at(Position::Second, 2_000, &corrected);
    let wires = [wires()[0].clone(), new.encode_wire_v1().unwrap()];
    let second = local_of(&home, "second", &corrected, wires, |choices| {
        choices.replaces = digest;
    });
    let reason = refusal(open(&second));
    assert!(reason.contains("those files are missing"), "{reason}");
    replace(&first, &second);
    let signed = open(&second).unwrap();
    assert_eq!(signed.replaced(), [digest]);
    // Both go to the executor: the present transactions, and those of every earlier link.
    assert_eq!(signed.allowed().present(), signed.choices().transactions);
    assert_eq!(signed.allowed().earlier(), [chosen()]);
    // `check` and `vote` print these lines.
    let lines = signed.lines().join("\n");
    for part in [
        "Changed by these",
        "the source commit",
        "Replaces choices",
        "Only a block that three seats certified already carries it",
        &hex::encode(chosen()[1]),
        &hex::encode(digest),
        "Test evidence",
        &hex::encode(signed.choices().evidence),
    ] {
        assert!(lines.contains(part), "{part}: {lines}");
    }

    // The files of the first choices lie in LOCAL again, beside the proof that they were replaced.
    replace(&first, &first);
    let reason = refusal(open(&first));
    assert!(reason.contains("these choices were replaced"), "{reason}");
}

/// `Signed::open`, which all steps call, reads the folder ARCHIVE. A LOCAL that is accepted
/// above is refused with an archive that does not prove its last old block.
#[test]
fn signed_choices_need_the_archive_of_this_seat() {
    let home = tempfile::tempdir().unwrap();
    let path = complete_local(&home, "local", |_| {});
    let local = PrivateDirectory::open(&path).unwrap();
    let (archive, folder) = private(&home, "pq-finality");
    let reason = refusal(Signed::open(&local, &archive, PROGRAM));
    assert!(reason.contains("ARCHIVE is not complete"), "{reason}");
    folder.ensure_child("taira-history").unwrap();
    let reason = refusal(Signed::open(&local, &archive, PROGRAM));
    assert!(
        reason.contains("ARCHIVE is not usable at block 1"),
        "{reason}"
    );
}

/// The same refusal with the real walk. The choices name the true last block of the archive in
/// every value, and only the four keys are invented. It reads public blocks and no key.
#[test]
#[ignore = "needs TAIRA_REAL_ARCHIVE and TAIRA_REAL_HEIGHT"]
fn four_invented_keys_are_refused_by_the_real_archive() {
    let history = PathBuf::from(real("TAIRA_REAL_ARCHIVE"));
    let height: u64 = real("TAIRA_REAL_HEIGHT").parse().unwrap();
    let mut named = fixture::signed(&fixture::settled_world().snapshot(), Vec::new())
        .choices()
        .source
        .clone();
    named.height = height;
    let found = archived_source(&named, &history).unwrap();

    let home = tempfile::tempdir().unwrap();
    let path = complete_local(&home, "local", |choices| choices.source = found.clone());
    let local = PrivateDirectory::open(&path).unwrap();
    let reason = refusal(Signed::open_with(&local, PROGRAM, |signed| {
        archived_source(signed, &history)
    }));
    assert!(reason.contains("not the four validators"), "{reason}");
}

#[test]
fn another_old_snapshot_than_the_signed_one_is_refused() {
    let source = open_state();
    let signed = fixture::signed(&source, fixture::exact());
    let mut other = source;
    other.push(b' ');
    let reason = refusal(source_snapshot(other, &signed));
    assert!(reason.contains("source.snapshot differs"), "{reason}");
}

/// T4 as far as it needs no State: the refusal names the value and both digests.
#[test]
fn a_changed_value_is_named() {
    same_value("published_source", &[1; 32], &[1; 32], "").unwrap();
    let reason = refusal(same_value(
        "published_source",
        &[1; 32],
        &[2; 32],
        "Do this",
    ));
    for part in [
        "published_source",
        &"01".repeat(32),
        &"02".repeat(32),
        "Do this",
    ] {
        assert!(reason.contains(part), "{reason}");
    }
}

/// The consensus code does not compare the State with the choices. Only `Source::open` does,
/// and `check`, `vote` and `finish facts` have no other way to a State.
///
/// The signed State goes on to the next step, the settings, which are absent here. So without
/// the comparison the other State is refused for that reason too, and the test fails.
#[test]
fn another_state_than_the_signed_converted_one_is_never_opened() {
    let home = tempfile::tempdir().unwrap();
    let path = complete_local(&home, "local", |choices| {
        choices.carried.converted_state = sha256(b"the signed State");
    });
    let local = PrivateDirectory::open(&path).unwrap();
    let signed = Signed::open_with(&local, PROGRAM, |signed| Ok(signed.clone())).unwrap();
    let absent = path.join("absent");
    let absent = absent.to_str().unwrap();
    let places = Places::new([absent; 6]);
    let other = refusal(Source::open(&places, &signed, b"another State"));
    assert!(other.contains("converted_state differs"), "{other}");
    let next = refusal(Source::open(&places, &signed, b"the signed State"));
    assert!(!next.contains("converted_state"), "{next}");
}

// ---------------------------------------------------------------- transactions and blocks

fn transaction(position: Position) -> SignedTransaction {
    made_at(position, CREATED, COMMIT)
}

fn made_at(position: Position, created: u64, commit: &str) -> SignedTransaction {
    let key = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
    let mut builder = TransactionBuilder::new(
        network_id(TAIRA_NETWORK_ID_V1),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(created));
    builder.set_ttl(Duration::from_millis(LIFE));
    builder
        .with_instructions([Log::new(Level::INFO, transactions::text(position, commit))])
        .sign(key.private_key())
}

fn both() -> [SignedTransaction; 2] {
    [transaction(Position::First), transaction(Position::Second)]
}

fn wires() -> [Vec<u8>; 2] {
    both().map(|transaction| transaction.encode_wire_v1().unwrap())
}

fn checked() -> [Checked; 2] {
    let [first, second] = wires();
    transactions::check([&first, &second], COMMIT).unwrap()
}

fn chosen() -> [[u8; 32]; 2] {
    wires().map(|wire| sha256(&wire))
}

#[test]
fn a_transaction_must_stay_valid_for_six_hours() {
    let checked = checked();
    let last = CREATED + LIFE - LIFETIME_LEFT_MS;
    require_lifetime(&checked, 0, CREATED).unwrap();
    require_lifetime(&checked, 0, last).unwrap();
    let short = refusal(require_lifetime(&checked, 0, last + 1));
    for part in ["less than six hours", "`replaces`", "Never set the clock"] {
        assert!(short.contains(part), "{short}");
    }
    assert!(refusal(require_lifetime(&checked, 0, CREATED - 1)).contains("dated after"));
    assert!(require_lifetime(&checked, 0, u64::MAX).is_err());
}

/// Ruling 50. A seat that starts again after a final A+1 passes that block on. Then nothing is
/// asked of its transaction, whose lifetime was judged by the time of the block.
#[test]
fn no_lifetime_is_asked_of_a_transaction_whose_block_is_final() {
    let mut old = checked();
    let last = CREATED + LIFE - LIFETIME_LEFT_MS;
    old[0].expires_ms = CREATED + 1;
    assert!(refusal(require_lifetime(&old, 0, last)).contains("A+1"));
    require_lifetime(&old, 1, last).unwrap();
    assert!(refusal(require_lifetime(&old, 1, last + 1)).contains("A+2"));
    require_lifetime(&old, 2, last + 1).unwrap();
}

fn block(height: u64, parent: [u8; 32], carried: Vec<SignedTransaction>) -> SignedBlock {
    block_at(height, parent, 5_000, carried)
}

fn block_at(
    height: u64,
    parent: [u8; 32],
    time: u64,
    carried: Vec<SignedTransaction>,
) -> SignedBlock {
    SignedBlock::unsigned_with_payload(BlockPayload {
        header: BlockHeader::new(
            NonZeroU64::new(height).unwrap(),
            Some(block_hash(parent)),
            None,
            time,
            0,
        ),
        external_entrypoints: carried
            .into_iter()
            .map(TransactionEntrypoint::External)
            .collect(),
        da_commitments: None,
        da_proof_policies: None,
        da_pin_intents: None,
        npos_consensus_effects: None,
        global_beacon_pulse: None,
        execution_context: None,
    })
}

fn proof_of(block: &SignedBlock) -> SumeragiFinalityProof {
    SumeragiFinalityProof {
        block_header: block.header(),
        block_wire: block.encode_wire().unwrap(),
        committee: Vec::new(),
    }
}

/// Hard requirement (b). A valid certificate says nothing about the choice of the owner.
#[test]
fn a_block_carries_exactly_the_chosen_transaction() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let pair = Pair::open(private(&home, "pair").1, &signed);
    let height = signed.choices().source.height;
    let [first, second] = both();
    let [one, two] = chosen();
    let carries = |above: u64, carried: Vec<SignedTransaction>| {
        pair.carried(&block(height + above, [1; 32], carried))
    };
    for (above, transaction, digest) in [(1, &first, one), (2, &second, two)] {
        let found = carries(above, vec![transaction.clone()]).unwrap();
        assert_eq!((found.sha256, found.replaced), (digest, None));
    }
    for (above, other) in [(1, &second), (2, &first)] {
        let foreign = refusal(carries(above, vec![other.clone()]));
        assert!(foreign.contains("another transaction"), "{foreign}");
    }
    for above in [0, 3] {
        let outside = refusal(carries(above, vec![first.clone()]));
        assert!(outside.contains("no block at height"), "{outside}");
    }
    for carried in [
        Vec::new(),
        vec![first.clone(), second],
        vec![first.clone(), first],
    ] {
        let reason = refusal(carries(1, carried));
        assert!(
            reason.contains("exactly one signed transaction"),
            "{reason}"
        );
    }
}

/// Ruling 55. All four signed every link of the chain, so a certified block with a transaction of
/// an earlier link is finished: `vote` keeps it, a later start executes it again, and `finish`
/// takes it. The screen says whose transaction it is. The new choices name another transaction
/// for the next block.
#[test]
fn a_certified_block_with_a_replaced_transaction_is_finished() {
    let home = tempfile::tempdir().unwrap();
    let (signed, [new_one, new_two]) = replacing(&home);
    let [old_one, old_two] = both();
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let first = block(height + 1, parent, vec![old_one.clone()]);
    let second = block(height + 2, raw(first.hash()), vec![new_two]);

    let pair = Pair::open(private(&home, "pair").1, &signed);
    pair.keep(&proof_of(&first)).unwrap();
    pair.keep(&proof_of(&second)).unwrap();
    assert_eq!(
        final_blocks(&pair, BTreeMap::new()).unwrap(),
        [first.clone(), second.clone()]
    );
    let both = pair.both().unwrap();
    let old = pair.old_transaction(&both[0]).unwrap().join("\n");
    for part in ["A+1 carries", &hex::encode(chosen()[0]), "is finished"] {
        assert!(old.contains(part), "{part}: {old}");
    }
    assert!(pair.old_transaction(&both[1]).unwrap().is_empty());
    let lines = pair_lines(&pair, &both).unwrap().join("\n");
    assert!(lines.contains(&old), "{lines}");

    // Each block has exactly one transaction, and only one that was named for its own height.
    let unnamed = made_at(Position::First, 3_000, COMMIT);
    for (above, carried, wanted) in [
        (1, vec![old_two.clone()], "another transaction"),
        (1, vec![unnamed], "another transaction"),
        (
            1,
            vec![old_one.clone(), new_one],
            "exactly one signed transaction",
        ),
        (2, vec![old_one], "another transaction"),
    ] {
        let reason = refusal(pair.carried(&block(height + above, parent, carried)));
        assert!(reason.contains(wanted), "{reason}");
    }
    pair.carried(&block(height + 2, parent, vec![old_two]))
        .unwrap();
}

/// Write two blocks as an operator would find them, without any check of the program.
fn staged(home: &TempDir, name: &str, blocks: [&SignedBlock; 2]) -> PrivateDirectory {
    let (_, folder) = private(home, name);
    for block in blocks {
        folder
            .write_atomic(
                format!("{}.norito", block.header().height()),
                &norito::encode_canonical(&proof_of(block)).unwrap(),
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
    }
    folder
}

/// T8 without votes, and the refusal of `finish` on every seat.
#[test]
fn finish_refuses_every_other_pair_of_blocks() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let [one, two] = both();
    let first = block(height + 1, parent, vec![one.clone()]);
    let second = block(height + 2, raw(first.hash()), vec![two.clone()]);
    let open = |name: &str, blocks: [&SignedBlock; 2]| {
        Pair::open(staged(&home, name, blocks), &signed).both()
    };
    let pair = open("good", [&first, &second]).unwrap();
    assert_eq!(pair[0].block_header.hash(), first.hash());

    let of = |carried| block(height + 1, parent, carried);
    let not_one = "does not carry exactly one signed transaction";
    for (name, bad, wanted) in [
        (
            "foreign",
            of(vec![two.clone()]),
            "another transaction than the signed choices",
        ),
        ("none", of(Vec::new()), not_one),
        ("more", of(vec![one.clone(), two.clone()]), not_one),
    ] {
        let after = block(height + 2, raw(bad.hash()), vec![two.clone()]);
        let reason = refusal(open(name, [&bad, &after]));
        // The operator reads which file it is.
        for part in [wanted, &format!("{name}/{}.norito", height + 1)] {
            assert!(reason.contains(part), "{name}: {reason}");
        }
    }
    let wrong = block(height + 2, raw(first.hash()), vec![one.clone()]);
    assert!(refusal(open("wrong-second", [&first, &wrong])).contains("another transaction"));

    // The A+2 of another run is valid and follows another A+1.
    let mut other = first.header();
    other.creation_time_ms += 1;
    let other = block(height + 2, raw(other.hash()), vec![two]);
    assert!(refusal(open("other-run", [&first, &other])).contains("different runs"));

    let foreign_parent = block(height + 1, [77; 32], vec![one]);
    let after = block(height + 2, raw(foreign_parent.hash()), Vec::new());
    assert!(refusal(open("other-parent", [&foreign_parent, &after])).contains("last old block"));
}

/// A killed seat leaves a final block only in its store copy. Such a block is compared with the
/// signed choices before it is executed, and a gap ends the list.
#[test]
fn a_block_from_a_killed_program_must_be_the_chosen_one() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let pair = Pair::open(private(&home, "pair").1, &signed);
    let [one, two] = both();
    let first = block(height + 1, parent, vec![one]);
    let second = block(height + 2, raw(first.hash()), vec![two.clone()]);
    let foreign = block(height + 1, parent, vec![two]);
    let left = |blocks: &[&SignedBlock]| {
        blocks
            .iter()
            .map(|block| (block.header().height().get(), block.encode_wire().unwrap()))
            .collect()
    };
    assert!(final_blocks(&pair, left(&[])).unwrap().is_empty());
    assert!(final_blocks(&pair, left(&[&second])).unwrap().is_empty());
    let found = final_blocks(&pair, left(&[&first, &second])).unwrap();
    assert_eq!(found, [first.clone(), second.clone()]);
    assert!(refusal(final_blocks(&pair, left(&[&foreign]))).contains("another transaction"));
    // A block that this seat has already kept wins over the copy.
    pair.keep(&proof_of(&first)).unwrap();
    assert_eq!(final_blocks(&pair, left(&[&foreign])).unwrap(), [first]);
}

#[test]
fn a_kept_block_is_never_replaced() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let pair = Pair::open(private(&home, "pair").1, &signed);
    let first = block(height + 1, parent, vec![both()[0].clone()]);
    pair.keep(&proof_of(&first)).unwrap();
    pair.keep(&proof_of(&first)).unwrap();

    // The same transaction, another block. Two final blocks at one height are a disaster.
    let other = block_at(height + 1, parent, 6_000, vec![both()[0].clone()]);
    assert!(refusal(pair.keep(&proof_of(&other))).contains("already holds another block"));
    let mut misnamed = proof_of(&other);
    misnamed.block_header = first.header();
    assert!(refusal(pair.keep(&misnamed)).contains("names another block"));
    let third = block(height + 3, parent, vec![both()[0].clone()]);
    assert!(refusal(pair.keep(&proof_of(&third))).contains("no block at height"));
    let kept = pair.read(height + 1).unwrap().unwrap();
    assert_eq!(kept.block_header, first.header());
}

/// Finding 32. The disk of RUN can be lost with all four RUN on it. Each final block also lies
/// beside the signing records, and the next start finds it there.
#[test]
fn each_final_block_has_a_second_copy() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let (seat, folder) = private(&home, "seat");
    folder.ensure_child("records").unwrap();
    let records = seat.join("records");
    let open = |name: &str| {
        Pair::open(private(&home, name).1, &signed)
            .with_spare(&records)
            .unwrap()
    };
    let first = block(height + 1, parent, vec![both()[0].clone()]);
    let pair = open("pair");
    pair.keep(&proof_of(&first)).unwrap();
    pair.keep(&proof_of(&first)).unwrap();
    let spare = seat.join(format!("records.taira-cut-run.{}", height + 1));
    assert_eq!(
        fs::read(&spare).unwrap(),
        fs::read(home.path().join(format!("pair/{}.norito", height + 1))).unwrap()
    );
    // The launcher refuses an unknown entry in the records folder itself.
    assert_eq!(fs::read_dir(&records).unwrap().count(), 0);

    // Another RUN without any file.
    let lost = open("new");
    assert_eq!(
        final_blocks(&lost, BTreeMap::new()).unwrap(),
        [first.clone()]
    );
    let other = block_at(height + 1, parent, 6_000, vec![both()[0].clone()]);
    assert!(refusal(lost.keep(&proof_of(&other))).contains("already holds another block"));

    // A damaged second copy costs nothing: the block still goes into RUN.
    fs::write(&spare, b"damaged").unwrap();
    assert!(final_blocks(&lost, BTreeMap::new()).unwrap().is_empty());
    lost.keep(&proof_of(&first)).unwrap();
    assert_eq!(final_blocks(&lost, BTreeMap::new()).unwrap(), [first]);
}

/// Finding 48. A damaged file in RUN/pair stops a start, also if the second copy is good. The
/// refusal names the file and says what helps: move this one file out of RUN.
#[test]
fn a_damaged_file_in_run_is_named_and_the_second_copy_gives_the_block_back() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let (seat, folder) = private(&home, "seat");
    folder.ensure_child("records").unwrap();
    let (run, folder) = private(&home, "run");
    let pair = Pair::open(folder.ensure_child("pair").unwrap(), &signed)
        .with_spare(&seat.join("records"))
        .unwrap();
    let first = block(height + 1, parent, vec![both()[0].clone()]);
    pair.keep(&proof_of(&first)).unwrap();
    let file = run.join(format!("pair/{}.norito", height + 1));
    fs::write(&file, b"damaged").unwrap();
    let reason = refusal(Final::read(&run, &pair));
    for part in [
        file.to_str().unwrap(),
        "move this one file out of RUN",
        "never delete it",
    ] {
        assert!(reason.contains(part), "{part}: {reason}");
    }
    fs::rename(&file, home.path().join("moved")).unwrap();
    assert_eq!(Final::read(&run, &pair).unwrap().count(), 1);
}

/// The executor of blocks that are final already, as a script.
struct Replay {
    log: Vec<String>,
    /// Why a block is refused.
    wrong: Option<&'static str>,
}

impl Again for Replay {
    fn execute(&mut self, block: SignedBlock) -> Result<()> {
        self.log
            .push(format!("executed {}", block.header().height()));
        self.wrong.map_or(Ok(()), |reason| Err(reason.into()))
    }
    fn keep(&mut self, _pair: &Pair, height: u64) -> Result<()> {
        self.log.push(format!("kept {height}"));
        Ok(())
    }
}

/// Ruling 53, point 2, and findings 32 and 42. What is final is executed again in the order of the
/// heights. A program that gets another result is refused, and so is a block that nobody chose.
#[test]
fn final_blocks_are_executed_again_and_another_result_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let (run, folder) = private(&home, "run");
    fs::create_dir(run.join("store-old")).unwrap();
    let pair = Pair::open(folder.ensure_child("pair").unwrap(), &signed);
    let mut replay = Replay {
        log: Vec::new(),
        wrong: None,
    };
    let none = Final::read(&run, &pair).unwrap();
    assert_eq!(none.execute(&mut replay, &pair).unwrap(), 0);

    let [one, two] = both();
    let first = block(height + 1, parent, vec![one]);
    let second = block(height + 2, raw(first.hash()), vec![two.clone()]);
    pair.keep(&proof_of(&first)).unwrap();
    pair.keep(&proof_of(&second)).unwrap();
    let done = Final::read(&run, &pair).unwrap();
    assert_eq!(done.count(), 2);
    assert_eq!(done.execute(&mut replay, &pair).unwrap(), 2);
    let [low, high] = [height + 1, height + 2];
    assert_eq!(
        replay.log,
        [
            format!("executed {low}"),
            format!("kept {low}"),
            format!("executed {high}"),
            format!("kept {high}")
        ]
    );

    replay.log.clear();
    replay.wrong = Some("the State differs from the certified root");
    let done = Final::read(&run, &pair).unwrap();
    let reason = refusal(done.execute(&mut replay, &pair));
    for part in [
        "the State differs from the certified root",
        "this program must not vote",
        run.join("store-old").to_str().unwrap(),
    ] {
        assert!(reason.contains(part), "{reason}");
    }
    // Nothing after the first refusal runs.
    assert_eq!(replay.log, [format!("executed {low}")]);

    // An operator put a file with another transaction there.
    let foreign = block(height + 1, parent, vec![two]);
    let bytes = norito::encode_canonical(&proof_of(&foreign)).unwrap();
    pair.folder()
        .write_atomic(
            format!("{low}.norito"),
            &bytes,
            iroha_fs::PublishMode::Replace,
        )
        .unwrap();
    let reason = refusal(Final::read(&run, &pair));
    assert!(reason.contains(&format!("block {low}: ")), "{reason}");
    assert!(reason.contains("store-old"), "{reason}");
}

// ---------------------------------------------------------------- operation 4

/// The fields of the statement of operation 4 in their order. Only a walk through the real
/// archive can fill the type of the data model, so a test writes the same bytes with this one.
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

const STATEMENT_DOMAIN: &[u8] = b"iroha:taira:monetary-migration:attest:v1\0";

/// The keys of [`fixture::signed`].
fn validators() -> [KeyPair; 4] {
    [1, 2, 3, 4].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
}

/// Placeholders for the snapshot payload and the context record of A+1.
const PAYLOAD: &[u8] = b"synthetic snapshot at A+1";
const RECORD: &[u8] = b"synthetic record of A+1";

fn run_facts(signed: &SignedChoices) -> RunFacts {
    let height = signed.choices().source.height;
    let made = |step: u8| RunBlock {
        height: height + u64::from(step),
        block: raw(block_hash([40 + step; 32])),
        result: [50 + step; 32],
    };
    RunFacts {
        choices_sha256: signed.sha256(),
        first: made(1),
        second: made(2),
        target_snapshot: sha256(PAYLOAD),
        published_target: [62; 32],
        target_context: sha256(RECORD),
    }
}

/// The folder COMMISSION as `commission-facts` and `assemble` leave it.
fn commissioned(home: &TempDir, name: &str, signed: &SignedChoices, facts: &RunFacts) -> PathBuf {
    let source = &signed.choices().source;
    let evidence = signed.evidence(facts).unwrap();
    let statement = Statement {
        boundary: TairaEncodingBoundaryV1 {
            network: network_id(source.network),
            foundation_height: source.foundation_height,
            foundation_block: block_hash(source.foundation_block),
            last_archived: source.height,
            archived_block: block_hash(source.block),
            archived_result: source.result,
            current_block: block_hash(facts.first.block),
            current_result: facts.first.result,
        },
        source_consensus: source.consensus,
        source_execution_world: source.execution_world,
        source_state: source.post_state,
        committee: source.committee.clone(),
        evidence,
    };
    let prefix = [STATEMENT_DOMAIN, TAIRA_CHAIN_ID_V1.as_bytes()].concat();
    let request = norito::encode_canonical_with_prefix(&statement, &prefix).unwrap();
    let plan = TairaMigrationPlanV1::from_signing_bytes(&request).unwrap();
    let certificate = plan
        .assemble(
            validators()
                .each_ref()
                .map(|key| Signature::new(key.private_key(), &request)),
        )
        .unwrap()
        .to_bytes()
        .unwrap();
    let (path, folder) = private(home, name);
    for (file, bytes) in [
        (REQUEST.0, request),
        (EVIDENCE.0, norito::encode_canonical(&evidence).unwrap()),
        (CERTIFICATE.0, certificate),
    ] {
        folder
            .write_atomic(file, &bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
    }
    path
}

#[test]
fn operation_4_is_installed_once_and_only_for_this_run() {
    let home = tempfile::tempdir().unwrap();
    let signed = fixture::signed(&open_state(), fixture::exact());
    let facts = run_facts(&signed);
    let folder = commissioned(&home, "commission", &signed, &facts);
    let (_, archive) = private(&home, "pq-finality");

    // Another A+2 is what a seat holds that took part in another run.
    let mut other = facts;
    other.second.block = raw(block_hash([99; 32]));
    let reason = refusal(Commission::open(&folder, &signed, &other));
    assert!(reason.contains("Nothing was installed"), "{reason}");
    assert!(archive.entries(8).unwrap().is_empty());

    let commission = Commission::open(&folder, &signed, &facts).unwrap();
    commission.install(&archive).unwrap();
    commission.install(&archive).unwrap();
    let installed = archive.read(CERTIFICATE.0, CERTIFICATE.1).unwrap();
    assert_eq!(
        installed.as_slice(),
        fs::read(folder.join(CERTIFICATE.0)).unwrap()
    );
    assert_eq!(archive.entries(8).unwrap().len(), 2);

    let elsewhere = commissioned(&home, "elsewhere", &signed, &other);
    let second = Commission::open(&elsewhere, &signed, &other).unwrap();
    assert!(refusal(second.install(&archive)).contains("Nothing was replaced"));
    assert_eq!(
        archive.read(CERTIFICATE.0, CERTIFICATE.1).unwrap(),
        installed
    );
}

#[test]
fn a_certificate_over_another_statement_is_not_installed() {
    let home = tempfile::tempdir().unwrap();
    let signed = fixture::signed(&open_state(), fixture::exact());
    let facts = run_facts(&signed);
    let mut other = facts;
    other.second.result = [98; 32];
    let folder = commissioned(&home, "commission", &signed, &facts);
    let elsewhere = commissioned(&home, "elsewhere", &signed, &other);
    // Four valid signatures of the right validators, over the facts of another run.
    fs::write(
        folder.join(CERTIFICATE.0),
        fs::read(elsewhere.join(CERTIFICATE.0)).unwrap(),
    )
    .unwrap();
    let reason = refusal(Commission::open(&folder, &signed, &facts));
    let wanted = MigrationError::Evidence.to_string();
    assert!(reason.contains(&wanted), "{reason}");
}

/// The certified result of A+1 does not fix every byte of the record. The digest in the facts
/// does, and the four validators sign it.
#[test]
fn a_seat_with_another_record_or_snapshot_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let signed = fixture::signed(&open_state(), fixture::exact());
    let facts = run_facts(&signed);
    let folder = |name: &str, snapshot: &[u8], record: &[u8]| {
        let (path, folder) = private(&home, name);
        for (file, bytes) in [
            (FACTS_FILE, facts.to_bytes().unwrap().as_slice()),
            (TARGET_SNAPSHOT, snapshot),
            (TARGET_CONTEXT, record),
        ] {
            folder
                .write_atomic(file, bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
        }
        path
    };
    let good = folder("good", PAYLOAD, RECORD);
    Facts::open(&good, &signed.sha256()).unwrap();
    assert!(refusal(Facts::open(&good, &[7; 32])).contains("the choices that FACTS names"));
    let record = folder("record", PAYLOAD, b"other record");
    assert!(refusal(Facts::open(&record, &signed.sha256())).contains(TARGET_CONTEXT));
    let snapshot = folder("snapshot", b"other snapshot", RECORD);
    assert!(refusal(Facts::open(&snapshot, &signed.sha256())).contains(TARGET_SNAPSHOT));

    // A complete folder of another run is consistent in itself. Operation 4 refuses it.
    let mut other = facts;
    other.target_context = [97; 32];
    let commission = commissioned(&home, "commission", &signed, &facts);
    let reason = refusal(Commission::open(&commission, &signed, &other));
    assert!(reason.contains("Nothing was installed"), "{reason}");
}

/// The importer reads the results of the run in LOCAL. A repeated step finds its own files.
#[test]
fn the_files_of_the_run_go_into_local_and_replace_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (path, local) = private(&home, "local");
    let files: [(&str, &[u8]); 2] = [(TARGET_SNAPSHOT, PAYLOAD), (TARGET_CONTEXT, RECORD)];
    // An interrupted call wrote only the first file.
    hand_over(&local, &files[..1]).unwrap();
    hand_over(&local, &files).unwrap();
    hand_over(&local, &files).unwrap();
    assert_eq!(fs::read(path.join(TARGET_CONTEXT)).unwrap(), RECORD);

    let (path, local) = private(&home, "other");
    for other in [&b"x"[..], b"a file that is longer than the new one"] {
        local
            .write_atomic(TARGET_CONTEXT, other, iroha_fs::PublishMode::Replace)
            .unwrap();
        assert!(refusal(hand_over(&local, &files)).contains("LOCAL holds another target.context"));
        assert_eq!(fs::read(path.join(TARGET_CONTEXT)).unwrap(), other);
        assert!(!path.join(TARGET_SNAPSHOT).exists());
    }
}

#[test]
fn the_archive_must_be_the_one_that_a_node_reads() {
    let home = tempfile::tempdir().unwrap();
    let (node, folder) = private(&home, "node");
    folder.ensure_child("pq-finality").unwrap();
    let archive = node.join("pq-finality");
    node_directory(&node, &archive).unwrap();

    // The archive of another seat, a copy with another name, and a path that would count from
    // the folder of this program.
    let (other, folder) = private(&home, "other");
    folder.ensure_child("pq-finality").unwrap();
    folder.ensure_child("copy").unwrap();
    for wrong in [other.join("pq-finality"), other.join("copy")] {
        let reason = refusal(node_directory(&node, &wrong));
        assert!(reason.contains("not the folder `pq-finality`"), "{reason}");
    }
    for wrong in [Path::new("."), &home.path().join("absent")] {
        let reason = refusal(node_directory(wrong, &archive));
        assert!(reason.contains("absolute path"), "{reason}");
    }
}

#[test]
fn facts_and_pair_must_name_the_same_blocks() {
    let first = block(10, [1; 32], vec![both()[0].clone()]);
    let second = block(11, raw(first.hash()), vec![both()[1].clone()]);
    let signed = fixture::signed(&open_state(), fixture::exact());
    // These blocks have no certificate, so they have no certified result either.
    let reason = refusal(same_blocks(
        &[proof_of(&first), proof_of(&second)],
        &run_facts(&signed),
    ));
    assert!(reason.contains("no certified result"), "{reason}");

    // So the comparison itself is tested with the values that a proof with a certificate gives.
    let one = made(LAST + 1);
    same_made(&one, &one).unwrap();
    let changes: [fn(&mut RunBlock); 3] = [
        |other| other.height += 1,
        |other| other.block[0] ^= 1,
        |other| other.result[0] ^= 1,
    ];
    for change in changes {
        let mut other = one;
        change(&mut other);
        assert!(refusal(same_made(&one, &other)).contains("different blocks"));
    }
}

/// Finding 7. Two certificates of one block give the same facts. Only these lines differ.
#[test]
fn the_digests_of_the_two_files_of_pair_are_printed() {
    let home = tempfile::tempdir().unwrap();
    let signed = signed(&home);
    let (height, parent) = (
        signed.choices().source.height,
        signed.choices().source.block,
    );
    let first = block(height + 1, parent, vec![both()[0].clone()]);
    let second = block(height + 2, raw(first.hash()), vec![both()[1].clone()]);
    let folder = staged(&home, "pair", [&first, &second]);
    let path = folder.path().to_owned();
    let pair = Pair::open(folder, &signed);
    let both = pair.both().unwrap();
    let lines = pair_lines(&pair, &both).unwrap();
    assert_eq!(lines.len(), 2);
    for (line, height) in lines.iter().zip([height + 1, height + 2]) {
        // The operator can compare the line with `sha256sum`.
        let file = fs::read(path.join(format!("{height}.norito"))).unwrap();
        let wanted = format!("PAIR {height}.norito sha256={}", hex::encode(sha256(&file)));
        assert_eq!(*line, wanted);
    }
    // The same block in another proof, as with another certificate.
    let mut other = both.clone();
    other[0].block_header.creation_time_ms += 1;
    assert_ne!(pair_lines(&pair, &other).unwrap()[0], lines[0]);
}

/// Operation 4 accepts a larger record than a store takes. The four must not sign it.
#[test]
fn a_record_of_a_1_that_no_store_takes_is_refused_before_it_is_signed() {
    let limit = defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES;
    require_context(limit.get(), limit).unwrap();
    let reason = refusal(require_context(limit.get() + 1, limit));
    assert!(reason.contains(TARGET_CONTEXT), "{reason}");
    assert!(reason.contains("Sign nothing"), "{reason}");
}

#[test]
fn the_signatures_of_the_old_snapshot_are_four_files_of_96_bytes() {
    let home = tempfile::tempdir().unwrap();
    let (path, folder) = private(&home, "signatures");
    let write = |seat: usize, text: String| {
        folder
            .write_atomic(
                format!("{seat}.sig"),
                text.as_bytes(),
                iroha_fs::PublishMode::Replace,
            )
            .unwrap();
    };
    for seat in 1..=3 {
        write(seat, format!("0{seat}").repeat(96));
    }
    assert!(refusal(snapshot_signatures(&path)).contains("4.sig"));
    write(4, "04".repeat(96) + "\n");
    assert_eq!(
        snapshot_signatures(&path).unwrap(),
        [1, 2, 3, 4].map(|seat| [seat; 96])
    );
    write(2, "02".repeat(95));
    assert!(refusal(snapshot_signatures(&path)).contains("2.sig"));
}

/// Ruling 87, G2. `check` and `vote` print this before the order. After it nothing would help.
#[test]
fn a_wrong_old_signature_is_refused_by_the_name_of_its_file() {
    for seat in 1..=4 {
        let reason = wrong_signature(TairaCandidateError::SourceSignature { seat });
        assert!(
            reason.starts_with(&format!("{seat}.sig in SIGNATURES")),
            "{reason}"
        );
        assert!(reason.contains("do not give the order"), "{reason}");
        // After the order the same text must not stop a seat.
        assert!(only_before(false, Err(reason.clone().into())).is_err());
        only_before(true, Err(reason.into())).unwrap();
    }
    let reason = wrong_signature(TairaCandidateError::Source);
    assert!(reason.contains("cannot be compared"), "{reason}");
    assert!(!reason.contains(".sig in"), "{reason}");
}

// ---------------------------------------------------------------- the order of the steps

const LAST: u64 = 22_600;
const CHOICES: [u8; 32] = [9; 32];
/// 2026-12-28T06:30:00Z, the end of the transaction for A+2.
const END: u64 = 1_798_439_400_000;

/// The consensus of one seat as a script.
struct Script {
    height: u64,
    connected: usize,
    only_timeouts: bool,
    halted: Option<String>,
    /// Why the queue takes no transaction now.
    full: Option<&'static str>,
    /// Why no mark can be written now.
    no_mark: Option<&'static str>,
    /// Another process writes the records of this key.
    went_back: bool,
    /// BOARD, if the order comes while this seat looks at its records.
    late_order: Option<PathBuf>,
    handed_in: Vec<usize>,
    kept: Vec<u64>,
    /// The writing of the marks and the transactions, in their order.
    log: Vec<String>,
}

impl Script {
    fn at(height: u64) -> Self {
        Self {
            height,
            connected: 4,
            only_timeouts: true,
            halted: None,
            full: None,
            no_mark: None,
            went_back: false,
            late_order: None,
            handed_in: Vec::new(),
            kept: Vec::new(),
            log: Vec::new(),
        }
    }
}

fn made(height: u64) -> RunBlock {
    RunBlock {
        height,
        block: [u8::try_from(height - LAST).unwrap(); 32],
        result: [u8::try_from(height - LAST + 10).unwrap(); 32],
    }
}

impl Engine for Script {
    fn height(&self) -> Result<u64> {
        Ok(self.height)
    }
    fn connected(&self) -> usize {
        self.connected
    }
    fn only_timeouts(&self) -> Result<()> {
        if let Some(board) = &self.late_order {
            Board::at(board).order(&CHOICES).unwrap();
        }
        if self.only_timeouts {
            return Ok(());
        }
        Err("the records hold more than timeouts".into())
    }
    fn halted(&self) -> Option<String> {
        self.halted.clone()
    }
    fn remember(&mut self, ordered: bool) -> Result<Option<String>> {
        if self.went_back {
            return Err("the signing records went back".into());
        }
        if let Some(reason) = self.no_mark {
            return Ok(Some(reason.to_owned()));
        }
        self.log.push(format!("order known: {ordered}"));
        Ok(None)
    }
    fn status(&self) -> String {
        "a script".to_owned()
    }
    fn hand_in(&mut self, position: usize) -> Result<()> {
        if let Some(reason) = self.full {
            return Err(reason.into());
        }
        self.log.push(format!("handed in {position}"));
        self.handed_in.push(position);
        Ok(())
    }
    fn keep(&mut self, height: u64) -> Result<RunBlock> {
        self.kept.push(height);
        Ok(made(height))
    }
}

fn board(home: &TempDir) -> Board {
    let (path, _) = private(home, "board");
    Board::open(&path).unwrap()
}

fn report(seat: usize, phase: Phase, blocks: [Option<RunBlock>; 2]) -> Report {
    Report {
        seat,
        choices: CHOICES,
        beat: 1,
        phase,
        connected: 4,
        blocks,
    }
}

/// T6 up to the order. `give-back` allows a rollback by the same rule as `only_timeouts`.
#[test]
fn before_the_order_nothing_is_handed_in_and_a_vote_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST);
    engine.connected = 3;
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    assert_eq!(board.report(1).unwrap().unwrap().phase, Phase::Waiting);
    engine.connected = 4;
    // Expired transactions keep the seat from `idle`, and `submit-first` needs `idle`.
    round.step(&mut engine, &Err("expired".into())).unwrap();
    assert_eq!(board.report(1).unwrap().unwrap().phase, Phase::Waiting);
    round.step(&mut engine, &Ok(())).unwrap();
    let idle = board.report(1).unwrap().unwrap();
    assert_eq!((idle.phase, idle.beat), (Phase::Idle, 3));
    assert!(engine.handed_in.is_empty());

    engine.only_timeouts = false;
    assert!(refusal(round.step(&mut engine, &Ok(()))).contains("more than timeouts"));
}

#[test]
fn a_new_block_without_an_order_stops_the_seat() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST + 1);
    assert!(refusal(round.step(&mut engine, &Ok(()))).contains("never ran"));
    // The block is on disk before the refusal.
    assert_eq!(engine.kept, [LAST + 1]);
}

/// The second transaction waits for A+1. A block with both would be invalid on every seat.
#[test]
fn each_transaction_is_handed_in_once_and_in_its_order() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    board.order(&CHOICES).unwrap();
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST);
    // After the order the records hold votes, and the lifetime cannot stop the run.
    engine.only_timeouts = false;
    for _ in 0..3 {
        round.step(&mut engine, &Err("expired".into())).unwrap();
    }
    assert_eq!(engine.handed_in, [0]);
    assert_eq!(round.deadline(), None);
    engine.height = LAST + 1;
    round.step(&mut engine, &Ok(())).unwrap();
    round.step(&mut engine, &Ok(())).unwrap();
    assert_eq!(engine.handed_in, [0, 1]);
    // The operator must not wait now: only this one transaction can be in A+2.
    let deadline = round.deadline().unwrap();
    assert!(
        deadline.contains("before 2026-12-28T06:30:00Z"),
        "{deadline}"
    );
    engine.height = LAST + 2;
    round.step(&mut engine, &Ok(())).unwrap();
    assert_eq!(engine.handed_in, [0, 1]);
    assert_eq!(round.deadline(), None);
    assert_eq!(engine.kept, [LAST + 1, LAST + 2]);
    assert_eq!(
        *round.blocks(),
        [Some(made(LAST + 1)), Some(made(LAST + 2))]
    );
}

/// Finding 3. The vote of a seat is needed also if its queue takes nothing. Another seat can
/// propose the block, and a late seat gets a block that is final already.
#[test]
fn after_the_order_a_refused_transaction_does_not_stop_the_seat() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    board.order(&CHOICES).unwrap();
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST);
    engine.full = Some("the queue is full");
    for _ in 0..2 {
        assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    }
    assert!(engine.handed_in.is_empty());
    assert_eq!(board.report(1).unwrap().unwrap().phase, Phase::Voting);
    // It tries again on the next turn.
    engine.full = None;
    round.step(&mut engine, &Ok(())).unwrap();
    assert_eq!(engine.handed_in, [0]);

    // The transactions have expired, and the other three hold both blocks.
    let mut late = Script::at(LAST);
    late.full = Some("expired");
    let mut round = Round::new(&board, 2, (CHOICES, &[]), LAST, true, END);
    round.step(&mut late, &Err("expired".into())).unwrap();
    late.height = LAST + 2;
    round.step(&mut late, &Err("expired".into())).unwrap();
    assert_eq!(board.report(2).unwrap().unwrap().phase, Phase::Done);
}

/// Finding 6. A seat that knows the order goes on without BOARD, and it writes the order down
/// before it hands in anything.
#[test]
fn a_seat_remembers_the_order_by_itself() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut engine = Script::at(LAST);
    engine.only_timeouts = false;
    // BOARD holds no order: it was lost, or the operator named another folder.
    Round::new(&board, 1, (CHOICES, &[]), LAST, true, END)
        .step(&mut engine, &Ok(()))
        .unwrap();
    assert_eq!(engine.log, ["order known: true", "handed in 0"]);
}

/// Before the order a seat without marks must not go on. After it its vote is needed more.
#[test]
fn a_mark_that_cannot_be_written_stops_a_seat_only_before_the_order() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST);
    engine.no_mark = Some("the disk is full");
    assert!(refusal(round.step(&mut engine, &Ok(()))).contains("the disk is full"));
    assert!(board.report(1).unwrap().is_none());
    board.order(&CHOICES).unwrap();
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    assert_eq!(engine.handed_in, [0]);
}

/// Finding 29. Records that went back mean a second writer. After the order this is no smaller
/// danger than before it, so the seat stops, and it hands in nothing.
#[test]
fn records_that_went_back_stop_a_seat_always() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut engine = Script::at(LAST);
    engine.went_back = true;
    for ordered in [false, true] {
        let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, ordered, END);
        let reason = refusal(round.step(&mut engine, &Ok(())));
        assert!(reason.contains("went back"), "{reason}");
    }
    assert!(engine.handed_in.is_empty());
}

/// Note 35. The order comes between two looks of this seat, and it has voted for the proposal of
/// another seat already. This is a right seat, so it goes on.
#[test]
fn an_order_that_comes_within_one_turn_does_not_stop_the_seat() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST);
    engine.only_timeouts = false;
    engine.late_order = Some(home.path().canonicalize().unwrap().join("board"));
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    assert!(engine.handed_in.is_empty());
    engine.late_order = None;
    round.step(&mut engine, &Ok(())).unwrap();
    assert_eq!(
        engine.log,
        ["order known: false", "order known: true", "handed in 0"]
    );
}

/// Ruling 50 and finding 33. The order counts for every later link. Seats that know it write it
/// into a new BOARD, and a seat without it learns it there.
#[test]
fn the_order_carries_over_to_new_choices_and_to_a_new_board() {
    let earlier = [[8; 32]];
    let home = tempfile::tempdir().unwrap();
    let old = board(&home);
    old.order(&[8; 32]).unwrap();
    // Without the chain it is the order of another run.
    let reason = refusal(old.ordered(&CHOICES));
    assert!(reason.contains("other signed choices"), "{reason}");
    assert!(old.ordered_for(&CHOICES, &earlier).unwrap());
    let mut engine = Script::at(LAST);
    Round::new(&old, 1, (CHOICES, &earlier), LAST, false, END)
        .step(&mut engine, &Ok(()))
        .unwrap();
    assert_eq!(engine.handed_in, [0]);

    let home = tempfile::tempdir().unwrap();
    let new = board(&home);
    let mut late = Round::new(&new, 2, (CHOICES, &earlier), LAST, false, END);
    let mut waiting = Script::at(LAST);
    late.step(&mut waiting, &Ok(())).unwrap();
    assert!(waiting.handed_in.is_empty());
    Round::new(&new, 1, (CHOICES, &earlier), LAST, true, END)
        .step(&mut Script::at(LAST), &Ok(()))
        .unwrap();
    assert!(new.ordered(&CHOICES).unwrap());
    late.step(&mut waiting, &Ok(())).unwrap();
    assert_eq!(waiting.handed_in, [0]);
}

/// Finding 33. After the order a lost BOARD and a foreign order on it stop nobody. Before it both
/// do.
#[test]
fn board_stops_nobody_after_the_order() {
    let home = tempfile::tempdir().unwrap();
    let foreign = board(&home);
    foreign.order(&[8; 32]).unwrap();
    let absent = Board::at(&home.path().join("absent"));
    for board in [&foreign, &absent] {
        let mut engine = Script::at(LAST);
        let mut before = Round::new(board, 1, (CHOICES, &[]), LAST, false, END);
        assert!(before.step(&mut engine, &Ok(())).is_err());
        let mut after = Round::new(board, 1, (CHOICES, &[]), LAST, true, END);
        assert_eq!(after.step(&mut engine, &Ok(())).unwrap(), Step::Go);
        assert_eq!(engine.handed_in, [0]);
    }
    assert!(Board::open(&home.path().join("absent")).is_err());
}

/// A report under replaced choices says nothing about the end of the run. Another block in it is
/// said as loudly as under the present ones.
#[test]
fn a_report_under_replaced_choices_is_compared_and_ends_nothing() {
    let earlier = [[8; 32]];
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let blocks = [Some(made(LAST + 1)), Some(made(LAST + 2))];
    let old = |blocks| Report {
        choices: [8; 32],
        ..report(3, Phase::Done, blocks)
    };
    for seat in 1..=2 {
        board.write(&report(seat, Phase::Done, blocks)).unwrap();
    }
    board.write(&old(blocks)).unwrap();
    let mut round = Round::new(&board, 4, (CHOICES, &earlier), LAST, true, END);
    let mut engine = Script::at(LAST + 2);
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    let mut other = made(LAST + 1);
    other.block = [200; 32];
    board.write(&old([Some(other), None])).unwrap();
    assert_eq!(round.disputes().count(), 0);
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    assert!(round.disputes().next().unwrap().contains("SEAT 3 REPORTS"));
}

/// Finding 55. A report is a text without proof. One dishonest seat, or a damaged file, must not
/// stop the three others between A+1 and A+2. The operators read it at every start and at every
/// end, and the seat never says that it is finished. Before the order the error stays, and
/// `finish` refuses the same difference between two files.
#[test]
fn another_block_in_a_report_stops_nobody_after_the_order() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let mut other = made(LAST + 1);
    other.block = [200; 32];
    board
        .write(&report(2, Phase::Voting, [Some(other), None]))
        .unwrap();
    let mut before = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let reason = refusal(before.step(&mut Script::at(LAST + 1), &Ok(())));
    assert!(reason.contains("Stop all four seats"), "{reason}");

    board.order(&CHOICES).unwrap();
    // Two starts: a restart begins with A+1, which is in RUN already.
    for _ in 0..2 {
        let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
        let mut engine = Script::at(LAST + 1);
        engine.only_timeouts = false;
        for _ in 0..2 {
            assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
        }
        // It goes on: the transaction of A+2 is in the queue, and A+2 is stored.
        assert_eq!(engine.handed_in, [1]);
        engine.height = LAST + 2;
        assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
        assert_eq!(engine.kept, [LAST + 1, LAST + 2]);
        let said: Vec<_> = round.disputes().collect();
        assert_eq!(said.len(), 1);
        for part in [
            "SEAT 2 REPORTS ANOTHER FINAL BLOCK",
            &hex::encode(made(LAST + 1).block),
            &hex::encode([200; 32]),
            "is no proof",
            "keep every file",
        ] {
            assert!(said[0].contains(part), "{part}: {}", said[0]);
        }
    }
    let reason = refusal(same_made(&made(LAST + 1), &other));
    assert!(reason.contains("different blocks"), "{reason}");
}

/// T5 without votes: the last seat may stop only when all four hold the same two blocks.
#[test]
fn a_seat_stops_only_when_all_four_hold_the_same_blocks() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    board.order(&CHOICES).unwrap();
    let blocks = [Some(made(LAST + 1)), Some(made(LAST + 2))];
    let mut round = Round::new(&board, 4, (CHOICES, &[]), LAST, false, END);
    let mut engine = Script::at(LAST + 2);
    for seat in 1..=2 {
        board.write(&report(seat, Phase::Done, blocks)).unwrap();
    }
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    board
        .write(&report(3, Phase::Voting, [blocks[0], None]))
        .unwrap();
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    board.write(&report(3, Phase::Done, blocks)).unwrap();
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Finished);

    let mut other = made(LAST + 2);
    other.result = [200; 32];
    board
        .write(&report(2, Phase::Done, [blocks[0], Some(other)]))
        .unwrap();
    // Every seat is done, and one of them names another block: this is no end.
    assert_eq!(round.step(&mut engine, &Ok(())).unwrap(), Step::Go);
    assert!(round.disputes().next().unwrap().contains("SEAT 2 REPORTS"));
}

/// The part of T3 that this program owns: a stopped instance loses no final block, and the
/// restarted seat hands in only what is still missing.
#[test]
fn a_stopped_seat_keeps_its_blocks_and_goes_on() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    board.order(&CHOICES).unwrap();
    let mut engine = Script::at(LAST + 1);
    engine.halted = Some("disk".to_owned());
    let mut round = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END);
    let reason = refusal(round.step(&mut engine, &Ok(())));
    assert!(reason.contains("start `vote` again"), "{reason}");
    // Finding 58. A seat with older choices stops at the same block again and again.
    assert!(reason.contains("compare the choices"), "{reason}");
    assert_eq!(engine.kept, [LAST + 1]);
    assert!(engine.handed_in.is_empty());

    let mut again = Script::at(LAST + 1);
    again.only_timeouts = false;
    Round::new(&board, 1, (CHOICES, &[]), LAST, false, END)
        .step(&mut again, &Ok(()))
        .unwrap();
    assert_eq!(again.handed_in, [1]);
}

#[test]
fn a_third_block_stops_the_seat() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    board.order(&CHOICES).unwrap();
    let mut engine = Script::at(LAST + 3);
    let step = Round::new(&board, 1, (CHOICES, &[]), LAST, false, END).step(&mut engine, &Ok(()));
    assert!(refusal(step).contains("third new block"));
}

// ---------------------------------------------------------------- the live records

/// The Prepare certificate of [`LOCK`], with an invented signature.
fn certificate(instance: Hash32, epoch: EpochId) -> Qc {
    Qc {
        kind: VoteKind::Prepare,
        instance,
        epoch,
        height: LOCK.height,
        view: LOCK.view,
        block_hash: Hash32(LOCK.block),
        result: Hash32(LOCK.result),
        signers: Bitmap::from_indices(4, [0, 1, 2]).unwrap(),
        agg_sig: AggregateSignature([8; SIGNATURE_LEN]),
    }
}

/// Finding 1. The start compares what the live record holds, so it must read the record also
/// after the order, and only behind a hand-over for exactly A.
///
/// The records are real files with an invented instance. Nothing in them is signed: a timeout, a
/// proposal and a vote are written down before they are signed.
#[test]
fn the_live_record_is_read_only_behind_a_hand_over_for_exactly_a() {
    const TIP: u64 = 9;
    let home = tempfile::tempdir().unwrap();
    let (path, _) = private(&home, "peer");
    let records = Records {
        store: FileRecordStore::open(path.join("records"), path.join("installation.log")).unwrap(),
        crypto: BlsCrypto::new(),
        instance: Hash32([3; 32]),
        key: core_key(validators()[0].public_key()).unwrap(),
    };
    let record = |height, proposal: Option<RecordedProposal>| {
        let epoch = EpochId {
            epoch: 1,
            context: Hash32([4; 32]),
        };
        let key = records.key.clone();
        let mut record = SafetyRecord::fresh(records.instance, epoch, key, height, None);
        record.proposal = proposal;
        record.timeout = Some(RecordedTimeout {
            view: 4,
            high_pqc: None,
        });
        record.encode(&records.crypto).unwrap()
    };
    let (crypto, instance, key) = (&records.crypto, &records.instance, &records.key);
    // The rollback writes the form of the old release.
    let new = record(TIP + 1, None);
    let (_, old) = predecessor::give_back(crypto, instance, key, &new, TIP).unwrap();
    let folder = records.store.instance_dir(instance);
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join(FileRecordStore::record_name(key));
    fs::write(&file, old.unwrap()).unwrap();
    let reason = refusal(records.held(TIP));
    assert!(reason.contains("no completed hand-over"), "{reason}");

    records.store.take_over(crypto, instance, key, TIP).unwrap();
    let held = records.held(TIP).unwrap();
    // The rollback and the hand-over each add one view.
    assert_eq!((held.height, held.timeout), (TIP + 1, Some(6)));
    for other in [TIP - 1, TIP + 1] {
        let reason = refusal(records.held(other));
        assert!(reason.contains("no completed hand-over"), "{reason}");
    }

    // The run writes on in the record of the hand-over. The rollback refuses it from here on.
    let proposal = RecordedProposal {
        view: 0,
        block_hash: Hash32([5; 32]),
        exclusion: None,
        justify: None,
    };
    for (height, proposal) in [(TIP + 1, Some(proposal)), (TIP + 2, None)] {
        let view = proposal.as_ref().map(|proposal| proposal.view);
        fs::write(file.with_extension("successor"), record(height, proposal)).unwrap();
        assert!(records.store.give_back(crypto, instance, key, TIP).is_err());
        let held = records.held(TIP).unwrap();
        assert_eq!((held.height, held.proposal), (height, view));
    }

    // The blocks that can bind the seat come from the same file. Reading them leaves no sign that a
    // run has begun, and a folder without a hand-over has none.
    assert!(records.bound().unwrap().is_empty());
    let mut busy = SafetyRecord::decode(crypto, &record(TIP + 1, None)).unwrap();
    let live = file.with_extension("successor");
    // Finding 54: a vote and no lock.
    busy.prepare = Some(RecordedVote {
        view: 3,
        block_hash: Hash32([5; 32]),
        result: Hash32([6; 32]),
    });
    fs::write(&live, busy.encode(crypto).unwrap()).unwrap();
    let vote = Bound {
        height: TIP + 1,
        view: 3,
        block: [5; 32],
        result: [6; 32],
        certified: false,
    };
    assert_eq!(records.bound().unwrap(), [vote]);
    busy.lock = Some(Qc {
        height: TIP + 1,
        ..certificate(busy.instance, busy.epoch)
    });
    fs::write(&live, busy.encode(crypto).unwrap()).unwrap();
    let names = || {
        let names = fs::read_dir(&folder).unwrap();
        names
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = names();
    let lock = Bound {
        height: TIP + 1,
        ..LOCK
    };
    assert_eq!(records.bound().unwrap(), [lock, vote]);
    assert_eq!(names(), before);
    assert_eq!(records.held(TIP).unwrap().lock, Some(2));
    fs::write(&live, b"damaged").unwrap();
    assert!(refusal(records.bound()).contains("is refused"));

    // Finding 52. The system cannot read the file now. That is no missing hand-over, so the text
    // does not send this seat away for ever.
    fs::remove_file(&live).unwrap();
    fs::create_dir(&live).unwrap();
    let reason = refusal(records.held(TIP));
    for part in [
        "could not read",
        "start `vote` again once",
        "never start it again",
    ] {
        assert!(reason.contains(part), "{part}: {reason}");
    }
    assert!(!reason.contains("no completed hand-over"), "{reason}");
    fs::remove_dir(&live).unwrap();
    assert!(records.bound().unwrap().is_empty());
    let reason = refusal(records.held(TIP));
    assert!(reason.contains("no completed hand-over"), "{reason}");
}

// ---------------------------------------------------------------- blocks that bind this seat

/// A seat whose record names blocks, as a script. The answers come in the order of the blocks.
struct Stuck {
    bound: std::result::Result<Vec<Bound>, &'static str>,
    height: u64,
    made: Vec<std::result::Result<Made, &'static str>>,
    executed: Vec<Bound>,
}

impl Stuck {
    fn at_a(bound: Vec<Bound>, made: Vec<std::result::Result<Made, &'static str>>) -> Self {
        Self {
            bound: Ok(bound),
            height: LAST,
            made,
            executed: Vec::new(),
        }
    }
}

impl Locked for Stuck {
    fn bound(&self) -> Result<Vec<Bound>> {
        self.bound.clone().map_err(Into::into)
    }
    fn height(&self) -> Result<u64> {
        Ok(self.height)
    }
    fn execute(&mut self, block: &Bound) -> Result<Made> {
        let made = self.made[self.executed.len()].clone();
        self.executed.push(*block);
        made.map_err(Into::into)
    }
}

/// This program gets `result` for a block that the signed choices name.
fn gets(result: u8) -> Made {
    Made::Executed {
        result: Some([result; 32]),
        named: true,
    }
}

const LOCK: Bound = Bound {
    height: LAST + 1,
    view: 2,
    block: [6; 32],
    result: [7; 32],
    certified: true,
};

/// Review 3, point 5. A corrected program meets a block that three seats have certified and that
/// is not final yet. If it gets another result, the seat learns it before the key is read. That is
/// the only refusal: a missing body or a full memory says nothing about the program.
#[test]
fn a_program_with_another_result_for_the_locked_block_is_refused_before_the_key() {
    let seat = |made| Stuck::at_a(vec![LOCK], vec![made]);
    let said = |mut seat: Stuck| {
        let lines = look(&mut seat).unwrap();
        assert_eq!((lines.len(), seat.executed), (1, vec![LOCK]));
        lines[0].clone()
    };
    let good = said(seat(Ok(gets(7))));
    assert!(good.starts_with("Good: this seat is locked"), "{good}");
    assert!(good.contains(&hex::encode([6; 32])), "{good}");
    let invalid = Made::Executed {
        result: None,
        named: true,
    };
    for (made, found) in [
        (gets(8), hex::encode([8; 32])),
        (invalid, "invalid".to_owned()),
    ] {
        let reason = refusal(look(&mut seat(Ok(made))));
        for part in [
            "this program must not vote",
            "no mark was changed",
            // Finding 57. Another seat can say it in another line, or only as its own vote.
            "If no other seat names this block, as locked or as its own vote",
            &hex::encode([7; 32]),
            &found,
        ] {
            assert!(reason.contains(part), "{part}: {reason}");
        }
    }
    // Finding 66. The usual way comes first: a certificate has three votes, so mostly two more
    // seats name the block.
    let reason = refusal(look(&mut seat(Ok(gets(8)))));
    let usual = reason.find("Normally the four validators need a program that gives the certified");
    assert!(usual.unwrap() < reason.find("If no other seat").unwrap());

    let missing = said(seat(Ok(Made::NoBody)));
    assert!(missing.contains("gets it from another seat"), "{missing}");
    assert!(missing.contains("If no seat has it"), "{missing}");
    let later = said(seat(Ok(Made::NotNow("no memory".to_owned()))));
    for part in ["no memory", "Start this step again until"] {
        assert!(later.contains(part), "{part}: {later}");
    }

    // Cases in which nothing is executed: no lock, a final block, a gap, an unreadable record.
    for (found, height, wanted) in [
        (Ok(Vec::new()), LAST, None),
        (Ok(vec![LOCK]), LAST + 1, None),
        (Ok(vec![LOCK]), LAST + 2, None),
        (Ok(vec![LOCK]), LAST - 1, Some("is not in RUN")),
        (Err("damaged"), LAST, Some("damaged")),
    ] {
        let mut seat = Stuck {
            bound: found,
            height,
            ..Stuck::at_a(Vec::new(), Vec::new())
        };
        let lines = look(&mut seat).unwrap();
        assert_eq!(lines.len(), usize::from(wanted.is_some()), "{lines:?}");
        if let Some(wanted) = wanted {
            assert!(lines[0].contains(wanted), "{lines:?}");
        }
        assert!(seat.executed.is_empty());
    }
}

/// Finding 65. The executor of this process broke. Then it must not start either, also if this seat
/// only voted for the block. The operators compare the line, so it names the block.
#[test]
fn a_broken_executor_names_the_block_and_the_next_step() {
    let vote = Bound {
        certified: false,
        ..LOCK
    };
    for (block, verb) in [(LOCK, "is locked on"), (vote, "voted for")] {
        let mut seat = Stuck::at_a(vec![block], vec![Err("no more recovery")]);
        let reason = refusal(look(&mut seat));
        for part in [
            "no more recovery",
            &format!("this seat {verb} block {}", hex::encode([6; 32])),
            &format!("at height {}", LAST + 1),
            &hex::encode([7; 32]),
            "Start this step again",
            "compare this line on all four seats",
            "If no other seat names this block, as locked or as its own vote",
        ] {
            assert!(reason.contains(part), "{part}: {reason}");
        }
    }
}

/// Review 5, part 1, point 4. The transactions have ended, so the trials are refused and the four
/// sign new choices. For these they need the blocks that bind the seats, and only the look names
/// them.
#[test]
fn check_shows_locks_and_votes_also_after_refused_trials() {
    let ended = || {
        let late = CREATED + 2 * LIFE;
        trials(
            &mut Synthetic::new(None),
            &both(),
            &checked(),
            late,
            LIFETIME_LEFT_MS,
        )
    };
    let refused = refusal(ended());
    let mut shown = Vec::new();
    let mut seat = Stuck::at_a(vec![LOCK], vec![Ok(gets(7))]);
    let reason = refusal(also(ended(), || {
        shown = look(&mut seat)?;
        Ok(())
    }));
    assert_eq!(reason, refused);
    assert_eq!(shown.len(), 1);
    assert!(
        shown[0].starts_with("Good: this seat is locked"),
        "{shown:?}"
    );

    // Both refuse: the text has both. The look alone refuses too, and nothing else is lost.
    let other = || look(&mut Stuck::at_a(vec![LOCK], vec![Ok(gets(8))])).map(drop);
    let reason = refusal(also(ended(), other));
    assert!(reason.starts_with(&refused), "{reason}");
    assert!(reason.contains("this program must not vote"), "{reason}");
    let reason = refusal(also(Synthetic::new(None).run(), other));
    assert!(reason.contains("this program must not vote"), "{reason}");
    also(Synthetic::new(None).run(), || Ok(())).unwrap();
}

/// Ruling 88. A queue with room for one transaction of an account takes each of the two alone, but
/// not both.
///
/// The trials ask no queue, so they pass here, and without the question before the order this
/// refusal comes after it. The trials and the queue are synthetic, because no test of this program
/// has a State. The refusal has the type and the text of the real queue.
#[test]
fn both_transactions_must_fit_into_one_queue_before_the_order() {
    Synthetic::new(None).run().unwrap();

    let ask = |room: usize, done: usize| {
        let mut asked = Vec::new();
        let answer = fill(both(), done, |transaction| {
            asked.push(transaction);
            Ok((asked.len() > room).then_some(Refusal::MaximumTransactionsPerUser))
        });
        (answer, asked)
    };
    let (answer, asked) = ask(2, 0);
    answer.unwrap();
    // Both, in the order of their blocks, and into the same queue.
    assert_eq!(asked, both());

    let (answer, asked) = ask(1, 0);
    assert_eq!(asked.len(), 2);
    let reason = refusal(answer);
    for part in ["the transaction for A+2", "the queue refuses it"] {
        assert!(reason.contains(part), "{reason}");
    }
    let own = Refusal::MaximumTransactionsPerUser.to_string();
    assert!(reason.contains(&own), "{reason}");
    let (answer, asked) = ask(0, 0);
    assert_eq!(asked.len(), 1);
    assert!(refusal(answer).contains("the transaction for A+1"));
    // Before the order this ends the start, and after it the same text is a warning.
    assert!(only_before(false, ask(1, 0).0).is_err());
    only_before(true, ask(1, 0).0).unwrap();

    // Nobody asks about a transaction whose block is final.
    let (answer, asked) = ask(1, 1);
    answer.unwrap();
    assert_eq!(asked, both()[1..]);
    let (answer, asked) = ask(0, 2);
    answer.unwrap();
    assert!(asked.is_empty());

    // Two answers of the queue are right after the order, when a block came in between. Before it
    // they are refusals: no transaction of the pair can be there at A.
    for found in [Refusal::InBlockchain, Refusal::IsInQueue, Refusal::Expired] {
        let mut found = Some(found);
        let reason = refusal(fill(both(), 0, |_| Ok(found.take())));
        assert!(reason.contains("the transaction for A+1"), "{reason}");
    }
    let ended = refusal(fill(both(), 0, |_| Err("it is not valid any more".into())));
    assert!(ended.contains("it is not valid any more"), "{ended}");
}

/// Finding 54. Two honest seats voted for a block, and only a dishonest one holds the certificate.
/// No honest record has a lock then, so the look must take the votes too. One vote binds nobody,
/// so it is said and refuses nothing.
#[test]
fn an_own_vote_with_another_result_is_shown_and_refuses_nothing() {
    let signature = CoreSignature([8; SIGNATURE_LEN]);
    let vote = |view, block, result| RecordedVote {
        view,
        block_hash: Hash32([block; 32]),
        result: Hash32([result; 32]),
    };
    let epoch = EpochId {
        epoch: 1,
        context: Hash32([4; 32]),
    };
    let key = core_key(validators()[0].public_key()).unwrap();
    let mut record = SafetyRecord::fresh(Hash32([3; 32]), epoch, key, LAST + 1, None);
    assert!(bound_by(&record).is_empty());
    record.prepare = Some(vote(3, 6, 7));
    record.first_prepare = Some((vote(1, 5, 7), signature.clone()));
    let own = |view, block, result| Bound {
        height: LAST + 1,
        view,
        block: [block; 32],
        result: [result; 32],
        certified: false,
    };
    let bound = bound_by(&record);
    assert_eq!(bound, [own(3, 6, 7), own(1, 5, 7)]);

    let mut seat = Stuck::at_a(bound, vec![Ok(gets(8)), Ok(gets(7))]);
    let lines = look(&mut seat).unwrap();
    assert_eq!((lines.len(), seat.executed.len()), (2, 2));
    for part in [
        "NOTE: this seat voted for block",
        &hex::encode([6; 32]),
        &hex::encode([7; 32]),
        &hex::encode([8; 32]),
        &format!("at height {}", LAST + 1),
        "If a second seat names the same block and the same result",
    ] {
        assert!(lines[0].contains(part), "{part}: {}", lines[0]);
    }
    assert!(
        lines[1].starts_with("Good: this seat voted"),
        "{}",
        lines[1]
    );

    // The same block and result as the lock or as the last vote is executed once.
    record.first_prepare = Some((vote(1, 6, 7), signature));
    assert_eq!(bound_by(&record), [own(3, 6, 7)]);
    record.lock = Some(certificate(Hash32([3; 32]), epoch));
    assert_eq!(bound_by(&record), [LOCK]);
    // The lock comes first, and a vote from a view before it needs no decision.
    record.prepare = Some(vote(1, 9, 9));
    record.first_prepare = None;
    let bound = bound_by(&record);
    assert_eq!(bound, [LOCK, own(1, 9, 9)]);
    let lines = look(&mut Stuck::at_a(bound, vec![Ok(gets(7)), Ok(gets(8))])).unwrap();
    assert!(lines[1].contains("this vote is over"), "{}", lines[1]);
}

/// Finding 58. Three seats have newer choices and made a certificate for a block with their new
/// transaction. This seat gets the same result, but it stops at this block as long as its own
/// choices do not name the transaction. "Good" would send the operator into the same stop again.
#[test]
fn a_block_that_no_link_names_asks_for_the_newer_choices() {
    let foreign = Made::Executed {
        result: Some([7; 32]),
        named: false,
    };
    let lines = look(&mut Stuck::at_a(vec![LOCK], vec![Ok(foreign)])).unwrap();
    assert!(!lines[0].contains("Good"), "{}", lines[0]);
    assert!(lines[0].contains("newer choices"), "{}", lines[0]);
}

// ---------------------------------------------------------------- the order file

/// Four idle seats. The returned function lets the named seats report once more.
fn four_idle(board: &Board) {
    for seat in 1..=4 {
        board.write(&report(seat, Phase::Idle, [None; 2])).unwrap();
    }
}

fn beat(board: &Board, seats: &[usize]) {
    for seat in seats {
        let mut next = board.report(*seat).unwrap().unwrap();
        next.beat += 1;
        board.write(&next).unwrap();
    }
}

fn give(board: &Board, typed: &str, alive: &[usize]) -> Result<[u8; 32]> {
    order::give(board, &mut std::io::sink(), &mut typed.as_bytes(), || {
        beat(board, alive)
    })
}

#[test]
fn a_closed_prompt_neither_consumes_consent_nor_orders_the_cut() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    four_idle(&board);
    let digest = hex::encode(CHOICES);
    let mut reply = digest.as_bytes();
    let (reader, mut prompt) = std::io::pipe().unwrap();
    drop(reader);
    let result = order::give(&board, &mut prompt, &mut reply, || {
        beat(&board, &[1, 2, 3, 4])
    });
    assert!(result.is_err());
    assert_eq!(reply, digest.as_bytes());
    assert!(!board.ordered(&CHOICES).unwrap());
}

#[test]
fn the_order_needs_four_live_idle_seats_and_the_typed_digest() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    let typed = hex::encode(CHOICES) + "\n";
    let all = [1, 2, 3, 4];
    assert!(refusal(give(&board, &typed, &[])).contains("seat 1 has not reported"));
    four_idle(&board);
    assert!(refusal(give(&board, &typed, &[1, 2, 4])).contains("seat 3 has stopped"));
    assert!(refusal(give(&board, "\n", &all)).contains("typed digest"));
    assert!(refusal(give(&board, &hex::encode([8; 32]), &all)).contains("typed digest"));

    board.write(&report(2, Phase::Waiting, [None; 2])).unwrap();
    assert!(refusal(give(&board, &typed, &all)).contains("seat 2 is waiting"));
    let mut other = report(2, Phase::Idle, [None; 2]);
    other.choices = [8; 32];
    board.write(&other).unwrap();
    assert!(refusal(give(&board, &typed, &all)).contains("other signed choices"));
    assert!(!board.ordered(&CHOICES).unwrap());

    four_idle(&board);
    assert_eq!(give(&board, &typed, &all).unwrap(), CHOICES);
    assert!(board.ordered(&CHOICES).unwrap());
    assert!(refusal(give(&board, &typed, &all)).contains("given already"));
    assert!(refusal(board.order(&CHOICES)).contains("given already"));
    assert!(refusal(board.ordered(&[8; 32])).contains("other signed choices"));
}

/// A seat that leaves `idle` while the operator types is seen before the order.
#[test]
fn the_seats_are_checked_again_after_the_typing() {
    let home = tempfile::tempdir().unwrap();
    let board = board(&home);
    four_idle(&board);
    let mut reads = 0;
    let given = order::give(
        &board,
        &mut std::io::sink(),
        &mut hex::encode(CHOICES).as_bytes(),
        || {
            reads += 1;
            // The second wait comes after the typing. Seat 4 is dead by then.
            beat(
                &board,
                if reads == 1 {
                    &[1, 2, 3, 4]
                } else {
                    &[1, 2, 3]
                },
            );
        },
    );
    assert!(refusal(given).contains("seat 4 has stopped"));
    assert!(!board.ordered(&CHOICES).unwrap());
}

#[test]
fn a_report_reads_back_and_another_form_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let (path, folder) = private(&home, "board");
    let board = Board::open(&path).unwrap();
    let written = report(2, Phase::Voting, [Some(made(LAST + 1)), None]);
    board.write(&written).unwrap();
    assert_eq!(board.report(2).unwrap(), Some(written));
    assert_eq!(board.report(1).unwrap(), None);
    let text = fs::read_to_string(path.join("seat-2")).unwrap();
    for bad in [
        text.clone() + "more 1\n",
        text.replace("voting", "sleeping"),
        text.replace("seat 2", "seat 02"),
        text.replace("seat 2", "seat 3"),
    ] {
        folder
            .write_atomic("seat-2", bad.as_bytes(), iroha_fs::PublishMode::Replace)
            .unwrap();
        assert!(board.report(2).is_err(), "{bad}");
    }
}

// ---------------------------------------------------------------- addresses, stores, limits

#[test]
fn only_four_private_addresses_are_accepted() {
    let good = ["127.0.0.1:1", "10.0.0.2:2", "192.168.1.3:3", "[fd00::4]:4"];
    private_addresses(good).unwrap();
    for (bad, reason) in [
        ("8.8.8.8:4", "private address"),
        ("0.0.0.0:4", "private address"),
        ("127.0.0.1:0", "private address"),
        ("127.0.0.1:1", "used twice"),
        ("reset.example:4", "IP:PORT"),
    ] {
        let found = refusal(private_addresses([good[0], good[1], good[2], bad]));
        assert!(found.contains(reason), "{found}");
        // The operator's screen is shared. No refusal repeats an address.
        assert!(!found.contains(bad), "{found}");
    }
}

/// A stopped store of `blocks` blocks. Only the files that the lock and the copy read.
fn block_store(home: &TempDir, blocks: usize) -> PathBuf {
    let root = home.path().canonicalize().unwrap().join("storage");
    fs::create_dir_all(root.join("blocks/canonical")).unwrap();
    fs::create_dir_all(root.join("lanes/one")).unwrap();
    fs::write(
        root.join("blocks/canonical/blocks.hashes"),
        vec![1; 32 * blocks],
    )
    .unwrap();
    fs::write(root.join("lanes/one/1.frame"), b"frame").unwrap();
    root
}

#[test]
fn the_store_must_end_at_a_and_be_free() {
    let home = tempfile::tempdir().unwrap();
    let root = block_store(&home, 3);
    for other in [2, 4] {
        let reason = refusal(StoppedStore::open(&root, other));
        assert!(reason.contains("does not end at"), "{reason}");
    }
    let held = StoppedStore::open(&root, 3).unwrap();
    assert!(refusal(StoppedStore::open(&root, 3)).contains("still uses STORE"));
    drop(held);
    StoppedStore::open(&root, 3).unwrap();
}

#[test]
fn a_copy_changes_nothing_in_the_store_and_follows_no_link() {
    let home = tempfile::tempdir().unwrap();
    let root = block_store(&home, 3);
    let (run, _) = private(&home, "run");
    let store = StoppedStore::open(&root, 3).unwrap();
    let copy = store.copy(&run).unwrap();
    let name = copy.path().file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with(COPY_PREFIX));
    assert!(!copy.path().join(".kura.lock").exists());
    for file in ["blocks/canonical/blocks.hashes", "lanes/one/1.frame"] {
        assert_eq!(
            fs::read(copy.path().join(file)).unwrap(),
            fs::read(root.join(file)).unwrap()
        );
    }
    fs::write(copy.path().join("lanes/one/1.frame"), b"other").unwrap();
    assert_eq!(fs::read(root.join("lanes/one/1.frame")).unwrap(), b"frame");
    // A copy without readable blocks has nothing to give back.
    assert!(blocks_after(&run, 3).unwrap().is_empty());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(home.path(), root.join("lanes/link")).unwrap();
        assert!(refusal(store.copy(&run)).contains("neither a file nor a folder"));
    }
}

/// Finding 5. RUN gets copies of the store, so it lies in none of the other folders.
#[test]
fn run_is_no_part_of_another_folder() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let store = block_store(&home, 3);
    fs::create_dir(root.join("run")).unwrap();
    let others = [("STORE", store.as_path())];
    // RUN may be new, but the folder above it must exist.
    for good in ["run", "new", "storage-2"] {
        apart(&root.join(good), &others).unwrap();
    }
    assert!(refusal(apart(&root.join("a/b"), &others)).contains("above RUN"));
    let mut wrong = vec![store.clone(), store.join("run"), root.clone()];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&store, root.join("link")).unwrap();
        wrong.extend([root.join("link"), root.join("link/run")]);
    }
    for run in wrong {
        let reason = refusal(apart(&run, &others));
        assert!(reason.contains("RUN and STORE are one folder"), "{reason}");
    }
}

#[test]
fn a_copy_that_would_fill_the_disk_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let store = block_store(&home, 3);
    // Three hashes, and the five bytes of the lane frame.
    assert_eq!(size(&store).unwrap(), 3 * 32 + 5);
    let reserve = 2 << 30;
    require_space(reserve + 100, 100).unwrap();
    let reason = refusal(require_space(reserve + 99, 100));
    assert!(reason.contains("Nothing was copied"), "{reason}");
    assert!(require_space(u64::MAX, u64::MAX).is_err());

    // The copy itself asks, and the refusal names what can make room.
    let (run, _) = private(&home, "run");
    let stopped = StoppedStore::open(&store, 3).unwrap();
    let size = size(&store).unwrap();
    drop(stopped.copy_if(&run, |_| Ok(reserve + size)).unwrap());
    assert!(copies(&run).unwrap().is_empty());
    let full = || refusal(stopped.copy_if(&run, |_| Ok(reserve + size - 1)));
    assert!(!full().contains("Old copies"), "{}", full());
    // Its blocks are not readable, so nobody can say that it holds none.
    fs::create_dir(run.join("store-old")).unwrap();
    let reason = full();
    for part in ["Nothing was copied", "store-old", "Delete none"] {
        assert!(reason.contains(part), "{reason}");
    }
    assert_eq!(copies(&run).unwrap(), [run.join("store-old")]);
}

/// Ruling 88. `check` names the copies of killed programs. One of them can be the only place on
/// this seat of a final block, so not every copy may be deleted.
#[test]
fn an_old_copy_may_go_only_if_no_new_block_is_lost_with_it() {
    let home = tempfile::tempdir().unwrap();
    let (run, _) = private(&home, "run");
    // Three old blocks, whose bodies nobody reads here. The fourth is A+1.
    let first = block(4, [3; 32], vec![both()[0].clone()]);
    let frame = first.encode_wire().unwrap();
    let length = u64::try_from(frame.len()).unwrap();
    let copy = |name: &str, slots: &[(u64, u64)]| {
        let path = run.join(name);
        let folder = path.join("blocks/canonical");
        fs::create_dir_all(&folder).unwrap();
        let index: Vec<u8> = slots
            .iter()
            .flat_map(|(start, length)| [start.to_le_bytes(), length.to_le_bytes()].concat())
            .collect();
        fs::write(folder.join("blocks.index"), index).unwrap();
        fs::write(folder.join("blocks.data"), &frame).unwrap();
        fs::write(folder.join("blocks.hashes"), vec![1; 32 * slots.len()]).unwrap();
        path
    };
    let old = [(0, 0); 3];
    let empty = copy("store-a", &old);
    let with_first = copy("store-b", &[(0, 0), (0, 0), (0, 0), (0, length)]);
    assert_eq!(blocks_after(&run, 3).unwrap()[&4], frame);
    let broken = run.join("store-c");
    fs::create_dir(&broken).unwrap();

    let ask = |held: bool| old_copies(copies(&run).unwrap(), 3, |height| held && height == 4);
    let named = |line: &str| {
        [&empty, &with_first, &broken].map(|path| line.contains(path.to_str().unwrap()))
    };
    // RUN/pair does not hold A+1 yet.
    let lines = ask(false);
    let [free, kept] = &lines[..] else {
        panic!("two kinds of copies")
    };
    assert_eq!(named(free), [true, false, false], "{free}");
    assert_eq!(named(kept), [false, true, true], "{kept}");
    // The program itself deletes nothing.
    assert_eq!(copies(&run).unwrap().len(), 3);
    for part in ["You may delete", "no `vote` of this", "deletes nothing"] {
        assert!(free.contains(part), "{free}");
    }
    assert!(!kept.contains("You may delete"), "{kept}");
    assert!(kept.contains("Delete none"), "{kept}");
    // Now it does.
    let lines = ask(true);
    let [free, kept] = &lines[..] else {
        panic!("two kinds of copies")
    };
    assert_eq!(named(free), [true, true, false], "{free}");
    assert_eq!(named(kept), [false, false, true], "{kept}");
    assert!(old_copies(Vec::new(), 3, |_| true).is_empty());
}

/// Finding 32. RUN and BOARD must outlive a restart of the host.
#[test]
fn a_volatile_file_system_is_refused() {
    for (kind, name) in [
        (0x0102_1994, "tmpfs"),
        (0x8584_58f6, "ramfs"),
        (0x794c_7630, "overlay"),
    ] {
        assert_eq!(volatile(kind), Some(name));
    }
    // ext4, xfs and btrfs.
    for lasting in [0xef53, 0x5846_5342, 0x9123_683e] {
        assert_eq!(volatile(lasting), None);
    }
    #[cfg(target_os = "linux")]
    if Path::new("/dev/shm").is_dir() {
        let reason = refusal(require_lasting("RUN", Path::new("/dev/shm")));
        assert!(reason.contains("RUN is on a file system"), "{reason}");
    }
    // Other systems only build this program.
    #[cfg(not(target_os = "linux"))]
    require_lasting("RUN", Path::new("/")).unwrap();
}

/// A block of a killed program is refused at every start until its copy is moved away.
#[test]
fn a_refused_block_of_an_old_copy_names_its_folder() {
    let home = tempfile::tempdir().unwrap();
    let (run, _) = private(&home, "run");
    for name in ["store-b", "store-a", "pair"] {
        fs::create_dir(run.join(name)).unwrap();
    }
    let found = copies(&run).unwrap();
    assert_eq!(found, [run.join("store-a"), run.join("store-b")]);
    let text = bad_leftover(&std::fmt::Error, &found);
    for folder in &found {
        assert!(text.contains(folder.to_str().unwrap()), "{text}");
    }
    assert!(!bad_leftover(&std::fmt::Error, &[]).contains("old copy"));
}

#[test]
fn the_limits_come_from_the_file_of_the_same_seat() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let (store, snapshots) = (root.join("storage"), root.join("snapshots"));
    fs::create_dir(&store).unwrap();
    fs::create_dir(&snapshots).unwrap();
    let file = root.join("seat.toml");
    let read = |more: &str| {
        fs::write(
            &file,
            format!(
                "private_key = \"no key\"\n[snapshot]\nstore_dir = \"./snapshots\"\n{more}\n\
                 [kura]\nstore_dir = {:?}\n",
                store.to_str().unwrap()
            ),
        )
        .unwrap();
        Limits::read(&file, &store, &snapshots)
    };
    let default = read("").unwrap();
    let small = read("merkle_chunk_size_bytes = 4096").unwrap();
    assert_eq!(small.chunk.get(), 4096);
    assert_eq!(
        (small.context, small.payload),
        (default.context, default.payload)
    );
    for bad in ["0", "-1", "\"4096\""] {
        let reason = refusal(read(&format!("merkle_chunk_size_bytes = {bad}")));
        assert!(
            reason.contains("snapshot.merkle_chunk_size_bytes"),
            "{reason}"
        );
    }
    read("").unwrap();
    assert_eq!(context_limit(&file, &store).unwrap(), default.context);
    assert!(refusal(context_limit(&file, &snapshots)).contains("STORE is not"));
    let swapped = refusal(Limits::read(&file, &snapshots, &store));
    assert!(swapped.contains("SNAPSHOT_STORE is not"), "{swapped}");
}

const GIB: usize = 1 << 30;
const MIB: usize = 1 << 20;

/// The settings of a seat whose file has these lines in `[snapshot]` and at its end, in `[kura]`.
fn seat_limits(snapshot: &str, end: &str) -> Limits {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    fs::create_dir(root.join("storage")).unwrap();
    let file = root.join("seat.toml");
    fs::write(
        &file,
        format!(
            "[snapshot]\nstore_dir = \"snapshots\"\n{snapshot}\n[kura]\nstore_dir = \"storage\"\n\
             {end}\n"
        ),
    )
    .unwrap();
    assert!(refusal(snapshot_folder(&file)).contains("snapshot.store_dir"));
    fs::create_dir(root.join("snapshots")).unwrap();
    assert_eq!(snapshot_folder(&file).unwrap(), root.join("snapshots"));
    let limits = Limits::of_seat(&file, &root.join("storage")).unwrap();
    assert!(refusal(Limits::of_seat(&file, root)).contains("STORE is not"));
    limits
}

/// A State with a text of this length. The other values are far below their limits.
fn state_of(payload_bytes: usize) -> Size {
    Size {
        snapshot: SnapshotNeeds {
            payload_bytes,
            decode_items: 1000,
            transient_bytes: payload_bytes,
        },
        memory: 0,
        transactions: 0,
    }
}

/// Ruling 75, point 3. `finish facts` gives `capture` the same limits of the seat. This refusal
/// comes from `check` and `vote`, before the order.
#[test]
fn a_state_of_one_gib_and_one_byte_is_refused_before_the_order() {
    let seat = seat_limits("", "");
    let ask = |converted| fits::state(&state_of(converted).after(), &seat);
    let largest = GIB - 128 * MIB;
    ask(largest).unwrap();
    for converted in [largest + 1, GIB + 1] {
        let reason = refusal(ask(converted));
        let needed = converted + 128 * MIB;
        for name in ["max_payload_bytes", "max_read_buffer_bytes"] {
            let text = format!("snapshot.{name} is {GIB} and must be at least {needed}");
            assert!(reason.contains(&text), "{reason}");
        }
        assert_eq!(reason.matches("must be at least").count(), 2, "{reason}");
        // After the order the same finding stops nobody.
        assert!(only_before(false, Err(reason.clone().into())).is_err());
        only_before(true, Err(reason.into())).unwrap();
    }
}

#[test]
fn the_room_for_a_1_grows_with_the_state() {
    // About what the State at 22,508 has. The text grows by 64 parts of 100, and so does the rest.
    let now = Size {
        snapshot: SnapshotNeeds {
            payload_bytes: 200 * MIB,
            decode_items: 2_000_000,
            transient_bytes: 1000 * MIB,
        },
        memory: 100,
        transactions: 25_000,
    };
    let after = now.after();
    assert_eq!(after.snapshot.payload_bytes, 328 * MIB);
    assert_eq!(after.snapshot.decode_items, 3_280_000);
    assert_eq!(after.snapshot.transient_bytes, 1640 * MIB);
    assert_eq!(after.memory, 164);
    assert_eq!(after.transactions, 41_000);
    fits::state(&after, &seat_limits("", "")).unwrap();
    // One eighth from 1 GiB on. No value wraps around.
    let bytes = |now| state_of(now).after().snapshot.payload_bytes;
    assert_eq!(bytes(GIB), GIB + 128 * MIB);
    assert_eq!(bytes(2 * GIB), 2 * GIB + 256 * MIB);
    assert_eq!(bytes(usize::MAX), usize::MAX);
    assert_eq!(bytes(0), 128 * MIB);
}

/// Ruling 75, point 1. Every text names the setting, its value and the needed value.
#[test]
fn each_setting_that_is_too_small_for_the_state_is_named() {
    let raised = |payload, buffer, transient| {
        seat_limits(
            &format!("max_payload_bytes = {payload}\nmax_read_buffer_bytes = {buffer}"),
            &format!("[snapshot.resources]\nmax_transient_bytes = {transient}"),
        )
    };
    let only = |found: Result<()>, text: &str| {
        let reason = refusal(found);
        assert!(reason.contains(text), "{reason}");
        assert_eq!(reason.matches("must be at least").count(), 1, "{reason}");
    };
    // A seat can go up to the limit of the release, and nobody can go above it.
    let largest = raised(RELEASE_LIMIT, RELEASE_LIMIT, RELEASE_LIMIT);
    fits::state(&state_of(RELEASE_LIMIT), &largest).unwrap();
    let reason = refusal(fits::state(&state_of(RELEASE_LIMIT + 1), &largest));
    assert!(reason.contains("No setting raises"), "{reason}");
    // The node refuses a file in which one of the three is smaller than the one before it.
    let state = state_of(GIB + 1);
    fits::state(&state, &raised(GIB + 1, GIB + 1, 2 * GIB)).unwrap();
    only(
        fits::state(&state, &raised(3 * GIB, 2 * GIB, 3 * GIB)),
        &format!(
            "snapshot.max_read_buffer_bytes is {} and must be at least {}",
            2 * GIB,
            3 * GIB
        ),
    );
    only(
        fits::state(&state, &raised(3 * GIB, 3 * GIB, 2 * GIB)),
        &format!(
            "snapshot.resources.max_transient_bytes is {} and must be at least {}",
            2 * GIB,
            3 * GIB
        ),
    );

    // Three values that the conversion counted, with the defaults of today.
    let seat = seat_limits("", "");
    let small = state_of(200 * MIB);
    let with = |change: fn(&mut Size)| {
        let mut size = small;
        change(&mut size);
        fits::state(&size, &seat)
    };
    with(|size| {
        size.snapshot.transient_bytes = 2 * GIB;
        size.snapshot.decode_items = 10_000_000;
        size.memory = 2 * GIB;
    })
    .unwrap();
    only(
        with(|size| size.snapshot.transient_bytes = 2 * GIB + 1),
        "snapshot.resources.max_transient_bytes is 2147483648 and must be at least 2147483649",
    );
    only(
        with(|size| size.snapshot.decode_items = 10_000_001),
        "snapshot.resources.max_decode_items is 10000000 and must be at least 10000001",
    );
    only(
        with(|size| size.memory = 2 * GIB + 1),
        "pipeline.ivm_execution_max_bytes is 2147483648 and must be at least 2147483649",
    );

    // Nothing before the order tried a smaller value than the default of the release.
    for (name, usual) in [
        ("pipeline.ivm_execution_max_bytes", 2 * GIB),
        ("kura.native_context_archive_max_bytes", 16 * MIB),
    ] {
        let (table, key) = name.rsplit_once('.').unwrap();
        let seat = |value| {
            let line = format!("{key} = {value}");
            // `[kura]` is open already.
            let head = if table == "kura" {
                String::new()
            } else {
                format!("[{table}]\n")
            };
            seat_limits("", &(head + &line))
        };
        fits::state(&small, &seat(usual)).unwrap();
        only(
            fits::state(&small, &seat(usual - 1)),
            &format!("{name} is {} and must be at least {usual}", usual - 1),
        );
    }
}

/// Ruling 89. A node holds the hash of every transaction in memory, 85 bytes for each at most.
#[test]
fn the_index_of_all_transactions_must_fit_into_the_memory_of_the_seat() {
    let hash = |byte: &str| byte.repeat(32);
    let state = |blocks: &str| {
        format!(
            r#"{{"world":{{"transactions":{{"blocks":{{"x":1}}}}}},"transactions":{{"latest_block":{{"transactions":["{}","{}"],"height":4}},{blocks}}}}}"#,
            hash("01"),
            hash("03")
        )
    };
    let earlier = format!(
        r#""blocks":{{"{}":1,"{}":2,"{}":2}}"#,
        hash("05"),
        hash("07"),
        hash("09")
    );
    let count = |text: &str| fits::transactions(text.as_bytes());
    assert_eq!(count(&state(&earlier)).unwrap(), 5);
    assert_eq!(count(&state(r#""blocks":{}"#)).unwrap(), 2);
    assert!(refusal(count(&state(r#""other":{}"#))).contains("no blocks"));
    assert!(refusal(count(r#"{"world":{}}"#)).contains("no transactions"));

    let of = |transactions| Size {
        transactions,
        ..state_of(200 * MIB)
    };
    let usual = 256 * MIB;
    let own = seat_limits("", "transaction_history_bytes = 850");
    for (seat, value, most) in [(seat_limits("", ""), usual, usual / 85), (own, 850, 10)] {
        fits::state(&of(most), &seat).unwrap();
        let reason = refusal(fits::state(&of(most + 1), &seat));
        let text = format!(
            "kura.transaction_history_bytes is {value} and must be at least {}",
            (most + 1) * 85
        );
        assert!(reason.contains(&text), "{reason}");
        assert_eq!(reason.matches("must be at least").count(), 1, "{reason}");
    }
}

/// This program opens the State in the memory that SEAT_CONFIG allows, and never in less than a
/// release allows: a smaller value must not keep a seat from its vote after the order.
#[test]
fn a_raised_limit_for_the_index_counts_in_this_program_too() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("seat.toml");
    let usual = defaults::kura::TRANSACTION_HISTORY_BYTES.get();
    let more = usual + 1;
    for (value, expected) in [
        (more.to_string(), more),
        ("17".to_owned(), usual),
        ("0".to_owned(), usual),
        ("\"much\"".to_owned(), usual),
    ] {
        let text = format!("[kura]\ntransaction_history_bytes = {value}\n");
        fs::write(&file, text).unwrap();
        assert_eq!(history(&file, usual), expected, "{value}");
    }
    fs::write(&file, "[kura]\n").unwrap();
    assert_eq!(history(&file, usual), usual);
    assert_eq!(history(&home.path().join("nothing"), usual), usual);
}

/// Ruling 87, G7. The writer of the State gives no reason, so the scan names what a setting causes.
#[test]
fn a_state_that_cannot_be_written_is_refused_with_the_reason_of_the_scan() {
    let ask = |scanned| fits::unwritten(TairaCandidateError::Capture, scanned);
    assert_eq!(refusal(ask(Err("too deep".into()))), "too deep");
    let reason = refusal(ask(Ok(state_of(1).snapshot)));
    assert!(reason.contains("cannot write the State at A"), "{reason}");
    assert!(reason.contains("return to the old release"), "{reason}");
}

/// Ruling 81. The scan is the one of `capture`, and A+1 can add one level.
#[test]
fn a_state_that_a_1_could_nest_too_deep_is_refused_before_the_order() {
    let text = |value: &str| {
        format!(r#"{{"space_directory_manifests":{{}},"block_hashes":[],"x":{value}}}"#)
    };
    let nested = |levels: usize| text(&format!("{}{}", "[".repeat(levels), "]".repeat(levels)));
    let scan = |text: &str, seat: &Limits| fits::scan(text.as_bytes(), seat);
    let limit = |name: &str, value: usize| {
        seat_limits("", &format!("[snapshot.resources]\n{name} = {value}"))
    };
    // The object around `x` is the first level.
    let usual = defaults::snapshot::MAX_DECODE_DEPTH.get();
    for (seat, most) in [
        (seat_limits("", ""), usual),
        (limit("max_decode_depth", 10), 10),
    ] {
        let found = scan(&nested(most - 2), &seat).unwrap();
        assert_eq!(found.payload_bytes, nested(most - 2).len());
        // This one can be read. After A+1 it might not be.
        let reason = refusal(scan(&nested(most - 1), &seat));
        let deep = format!("lies {most} levels deep");
        assert!(reason.contains(&deep), "{reason}");
        assert!(reason.contains("one level deeper"), "{reason}");
        let reason = refusal(scan(&nested(most), &seat));
        assert!(
            reason.contains(&format!("more than {most} levels")),
            "{reason}"
        );
        assert!(reason.contains(&format!("at most {usual}")), "{reason}");
    }
    let long = text(&format!("\"{}\"", "a".repeat(40)));
    scan(&long, &limit("max_string_bytes", 40)).unwrap();
    let reason = refusal(scan(&long, &limit("max_string_bytes", 39)));
    assert!(reason.contains("max_string_bytes = 39"), "{reason}");
    let list = text("[1,2,3]");
    scan(&list, &limit("max_blob_bytes", 3)).unwrap();
    let reason = refusal(scan(&list, &limit("max_blob_bytes", 2)));
    assert!(reason.contains("max_blob_bytes = 2"), "{reason}");
}

/// `finish` writes the State three times. Two folders on one disk share its free bytes.
#[test]
fn folders_on_one_disk_share_the_free_space() {
    let state: u64 = 300 << 20;
    let target = |name, disk, free| Target {
        name,
        disk,
        free,
        bytes: state,
    };
    let apart = |free| {
        [
            target("RUN", 1, free),
            target("LOCAL", 2, free),
            target("snapshot.store_dir", 3, free),
        ]
    };
    let together = |free| apart(free).map(|one| Target { disk: 1, ..one });
    fits::disks(&apart(RESERVE + state)).unwrap();
    let reason = refusal(fits::disks(&apart(RESERVE + state - 1)));
    assert!(reason.contains("the disk of RUN has"), "{reason}");
    fits::disks(&together(RESERVE + 3 * state)).unwrap();
    let reason = refusal(fits::disks(&together(RESERVE + 3 * state - 1)));
    assert!(
        reason.contains("RUN, LOCAL, snapshot.store_dir"),
        "{reason}"
    );
    // Only the full disk is named.
    let mut one = apart(RESERVE + state);
    one[1].free = 0;
    let reason = refusal(fits::disks(&one));
    assert!(reason.contains("the disk of LOCAL has 0 MiB"), "{reason}");
}

/// The private copy repairs an unfinished write by itself, and `finish store` refuses it.
#[test]
fn a_store_in_the_middle_of_a_write_is_refused_before_the_order() {
    let home = tempfile::tempdir().unwrap();
    let root = block_store(&home, 3);
    let folder = root.join("blocks/canonical");
    let index = |slots: [(u64, u64); 3]| {
        let bytes: Vec<u8> = slots
            .into_iter()
            .flat_map(|(start, length)| [start.to_le_bytes(), length.to_le_bytes()].concat())
            .collect();
        fs::write(folder.join("blocks.index"), bytes).unwrap();
    };
    let whole = [(0, 4), (4, 6), (10, 5)];
    index(whole);
    let data = folder.join("blocks.data");
    fs::write(&data, [7_u8; 15]).unwrap();
    let store = StoppedStore::open(&root, 3).unwrap();
    let reason = refusal(store.require_complete());
    assert!(reason.contains("has no blocks.count.norito"), "{reason}");
    fs::write(folder.join("blocks.count.norito"), b"count").unwrap();
    store.require_complete().unwrap();

    for name in [
        "da_block_rewrite_stage.norito",
        "eviction_compaction_stage.norito",
    ] {
        let stage = folder.join(name);
        fs::write(&stage, b"").unwrap();
        let reason = refusal(store.require_complete());
        assert!(reason.contains(name), "{reason}");
        fs::remove_file(stage).unwrap();
    }
    let refused = || {
        let reason = refusal(store.require_complete());
        assert!(reason.contains("does not end with"), "{reason}");
    };
    // Bytes after the last block, a missing end, and a last block that is not in the file.
    for length in [16, 14] {
        fs::write(&data, vec![7_u8; length]).unwrap();
        refused();
    }
    fs::write(&data, [7_u8; 15]).unwrap();
    index([whole[0], whole[1], (u64::MAX, 5)]);
    refused();
    fs::write(folder.join("blocks.index"), [0_u8; 16 * 4]).unwrap();
    refused();
    index(whole);
    store.require_complete().unwrap();
}

/// `check` and `vote` ask through this one function. Its last question looks at the disk of the
/// machine, so this test stops before it.
#[test]
fn a_seat_asks_about_its_file_the_store_and_the_state() {
    let home = tempfile::tempdir().unwrap();
    let root = block_store(&home, 1);
    let base = root.parent().unwrap();
    let (run, _) = private(&home, "run");
    let file = base.join("seat.toml");
    let text = "[kura]\nstore_dir = \"storage\"\n[snapshot]\nstore_dir = \"snapshots\"\n";
    fs::write(&file, text).unwrap();
    let store = StoppedStore::open(&root, 1).unwrap();
    let places = Places {
        local: &run,
        archive: &run,
        store: &root,
        config: &file,
        node: base,
        run: &run,
    };
    let records = base.join("records");
    fs::create_dir(&records).unwrap();
    let ask = || {
        refusal(fits::ask(&places, &records, &store, |seat| {
            fits::scan(b"no State", seat).map(|snapshot| Size {
                snapshot,
                ..state_of(0)
            })
        }))
    };
    assert!(ask().contains("snapshot.store_dir"));
    fs::create_dir(base.join("snapshots")).unwrap();
    let folder = root.join("blocks/canonical");
    assert!(ask().contains("has no blocks.count.norito"));
    fs::write(folder.join("blocks.count.norito"), b"count").unwrap();
    assert!(ask().contains("cannot read the index of STORE"));
    let index = [0_u64.to_le_bytes(), 4_u64.to_le_bytes()].concat();
    fs::write(folder.join("blocks.index"), index).unwrap();
    fs::write(folder.join("blocks.data"), b"data").unwrap();
    assert!(ask().contains("cold inspection"), "{}", ask());

    // Ruling 88. The disk of the signing records counts too, and that of the files beside them.
    let snapshots = base.join("snapshots");
    let found = fits::targets(&places, &records, &snapshots, 10, 5).unwrap();
    assert_eq!(
        found.each_ref().map(|one| (one.name, one.bytes)),
        [
            ("RUN and NEW_DIR", 15),
            ("LOCAL", 10),
            ("snapshot.store_dir", 10),
            ("STORE", 0),
            ("sumeragi.records_dir", 0),
            ("the folder above sumeragi.records_dir", 0),
        ]
    );
    for full in [4, 5] {
        let mut one = found.clone().map(|one| Target {
            free: u64::MAX,
            disk: 1,
            ..one
        });
        one[full].disk = 2;
        one[full].free = RESERVE;
        fits::disks(&one).unwrap();
        one[full].free = RESERVE - 1;
        let reason = refusal(fits::disks(&one));
        let start = format!("the disk of {} has", one[full].name);
        assert!(reason.starts_with(&start), "{reason}");
    }
    fs::remove_dir(&records).unwrap();
    let reason = refusal(fits::targets(&places, &records, &snapshots, 10, 5));
    assert!(
        reason.contains("cannot open the signing records"),
        "{reason}"
    );
}

/// The policies of the seat come from a reader that replaces every other value of the file with a
/// default of the release. So the folder of the signing records is read here, as the node reads
/// it. The second copies of the final blocks and the bodies lie beside it.
#[test]
fn the_signing_records_lie_where_the_seat_file_says() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let file = root.join("seat.toml");
    let key = validators()[2].public_key().clone();
    let read = |more: &str| {
        fs::write(
            &file,
            format!(
                "private_key = \"no key\"\npublic_key = \"{key}\"\n[kura]\nstore_dir = \"./storage\"\n{more}"
            ),
        )
        .unwrap();
        RecordPlaces::read(&file)
    };
    let default = read("").unwrap();
    for (found, is_default) in [
        (
            &default.records,
            actual::Sumeragi::default_records_dir(&root.join("./storage")),
        ),
        (
            &default.log,
            actual::Sumeragi::default_installation_log(&root.join("./storage")),
        ),
    ] {
        assert_eq!(Some(found), is_default.as_ref());
        assert!(found.starts_with(&root), "{}", found.display());
    }
    assert_eq!(default.key, key);

    let named =
        "[sumeragi]\nrecords_dir = \"live/records\"\ninstallation_log = \"/x/installation.log\"\n";
    let found = read(named).unwrap();
    assert_eq!(found.records, root.join("live/records"));
    assert_eq!(found.log, Path::new("/x/installation.log"));
    let reason = refusal(read("[sumeragi]\nrecords_dir = 4\n"));
    assert!(reason.contains("sumeragi.records_dir"), "{reason}");

    // Finding 47. The bodies survive the loss of RUN, and no folder is made by asking.
    assert!(refusal(bodies(&found.records)).contains("cannot open the signing records"));
    fs::create_dir_all(&found.records).unwrap();
    assert_eq!(
        bodies(&found.records).unwrap(),
        root.join("live/records.taira-cut-run.bodies")
    );
    assert_eq!(fs::read_dir(root.join("live")).unwrap().count(), 1);
}

/// Finding 56. `vote` reads SEAT_CONFIG at its beginning without the key, and minutes later again
/// with it. The first reading decides where the second copies lie and which record is looked at.
/// The second one decides where the seat signs.
#[test]
fn a_seat_file_that_names_other_records_meanwhile_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    for folder in ["live", "other"] {
        fs::create_dir(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("installation.log"), folder).unwrap();
    }
    let [key, other_key] = [0, 1].map(|seat| validators()[seat].public_key().clone());
    let began = RecordPlaces {
        records: root.join("live"),
        log: root.join("live/installation.log"),
        key: key.clone(),
    };
    let settings = |records: &str, log: &str| actual::Sumeragi {
        records_dir: root.join(records),
        installation_log: root.join(log).join("installation.log"),
        ..actual::Sumeragi::default()
    };
    // Another name of the same places is no difference.
    began
        .require_same(&settings("./live", "other/../live"), &key)
        .unwrap();
    // Even a matching committee key and live record do not make an observer a voter.
    let mut observer = settings("live", "live");
    observer.role = actual::NodeRole::Observer;
    let reason = refusal(began.require_same(&observer, &key));
    assert!(reason.contains("observer"), "{reason}");
    assert!(reason.contains("Nothing was signed"), "{reason}");
    for (now, key, name) in [
        (settings("other", "live"), &key, "sumeragi.records_dir"),
        (settings("absent", "live"), &key, "sumeragi.records_dir"),
        (settings("live", "other"), &key, "sumeragi.installation_log"),
        (settings("live", "live"), &other_key, "public_key"),
    ] {
        let reason = refusal(began.require_same(&now, key));
        assert!(reason.contains(&format!("another {name} now")), "{reason}");
        assert!(reason.contains("Nothing was signed"), "{reason}");
    }
}

// ---------------------------------------------------------------- old records before the freeze

/// A private copy of the first three archived proofs and their block hashes.
fn original_archive(home: &TempDir) -> (PathBuf, Vec<HashOf<BlockHeader>>) {
    let (path, folder) = private(home, "pq-finality");
    let history = folder.ensure_child("taira-history").unwrap();
    let mut hashes = Vec::new();
    for height in 1..=3 {
        let bytes = crate::archive_fixture::proof(height);
        history
            .write_atomic(
                format!("{height}.norito"),
                bytes,
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
        let block = proof(&path.join("taira-history"), height).unwrap();
        hashes.push(block.block_header.hash());
    }
    (path, hashes)
}

/// Ruling 25. The shared file can have any name, but it must be the proof of the last old block.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_shared_proof_must_be_the_proof_of_the_last_old_block() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("shared-proof-of-a");
    fs::write(&file, crate::archive_fixture::proof(3)).unwrap();
    shared_proof(&file, 3).unwrap();
    for (path, height) in [(&file, 2), (&home.path().join("absent"), 3)] {
        let reason = refusal(shared_proof(path, height));
        assert!(reason.contains("PROOF_OF_A is not a proof"), "{reason}");
    }
}

/// The last line of `check` names the proof before the trial, and the trial does not depend on it.
#[test]
fn check_names_the_shared_proof_of_a_apart_from_the_trial() {
    let one = ready([1; 32], [2; 32], "lines");
    let other = ready([1; 32], [3; 32], "lines");
    let [choices, proof_a] = [[1; 32], [2; 32]].map(hex::encode);
    let start = format!("ready choices={choices} proof_a={proof_a} trial=");
    assert!(one.starts_with(&start), "{one}");
    assert_eq!(one.split(" trial=").nth(1), other.split(" trial=").nth(1));
    assert_ne!(one, other);
    assert_ne!(one, ready([1; 32], [2; 32], "other lines"));
}

/// Note 40. `vote` shows before the order for which time `check` ran, and for which choices.
#[test]
fn vote_warns_about_another_time_than_the_one_of_check() {
    let home = tempfile::tempdir().unwrap();
    let (_, run) = private(&home, "run");
    let time = due::utc("2026-12-28T06:30:00Z").unwrap();
    let hour = 3_600_000;
    let missing = planned(&run, CHOICES, time);
    assert!(missing[0].contains("RUN holds no result of `check`"));

    let left = |more: &str| {
        let text = format!(
            "taira-cut-check-v1\nchoices {}\nvote-time 2026-12-28T06:30:00Z\ntrial {}\n{more}",
            hex::encode(CHOICES),
            hex::encode([4; 32])
        );
        run.write_atomic(
            "cut-run-check",
            text.as_bytes(),
            iroha_fs::PublishMode::Replace,
        )
        .unwrap();
    };
    left("");
    for now in [time - hour, time, time + hour] {
        let lines = planned(&run, CHOICES, now);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("2026-12-28T06:30:00Z"), "{lines:?}");
    }
    for now in [time - hour - 1, time + hour + 1] {
        assert!(planned(&run, CHOICES, now)[1].contains("more than one hour"));
    }
    // Another run, and a file of another form.
    assert_eq!(planned(&run, [8; 32], time), missing);
    left("more\n");
    assert_eq!(planned(&run, CHOICES, time), missing);
}

/// The folder is refused before `check` reads the choices, so this needs no State.
#[test]
fn check_refuses_the_old_sorafs_folder_and_a_time_in_another_form() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let (archive, folder) = private(&home, "pq-finality");
    drop(folder);
    let store = block_store(&home, 3);
    let file = root.join("seat.toml");
    fs::write(&file, "[kura]\nstore_dir = \"./storage\"\n").unwrap();
    let places = Places {
        local: &root.join("local"),
        archive: &archive,
        store: &store,
        config: &file,
        node: &root,
        run: &root.join("run"),
    };
    let old = "provider-ingest-finalized-archive-v1";
    // These refusals must precede opening the shared proof.
    let proof = root.join("shared-proof-of-a");
    let check = |time: &str| refusal(check::run(&places, &root, &root, &proof, time));
    let time = "2026-12-28T06:30:00Z";
    assert!(check("2026-12-28 06:30").contains("VOTE_TIME must be"));
    let reason = check(time);
    assert!(reason.contains("LOCAL"), "{reason}");
    fs::create_dir_all(store.join(old).join("checkpoints")).unwrap();
    assert!(!check(time).contains(old));
    fs::write(store.join(old).join("checkpoints/22500.to"), b"checkpoint").unwrap();
    let reason = check(time);
    assert!(
        reason.contains(old) && reason.contains("Move the folder out of STORE"),
        "{reason}"
    );
}

/// Finding 2. Work that falls due during the stop runs first in the real A+1. So the trial also
/// takes the planned time and the last possible one.
#[test]
fn the_trial_runs_at_the_planned_and_at_the_last_time_too() {
    let checked = checked();
    let end = CREATED + LIFE;
    let start = end - LIFETIME_LEFT_MS;
    let at = |archived, planned| times((archived, 500), &checked, planned, LIFETIME_LEFT_MS);
    // Both transactions were made after A.
    let [earliest, planned, last] = at(100, 5_000_000).unwrap().map(|(_, time)| time);
    assert_eq!((earliest, planned, last), (CREATED + 1, 5_000_000, end - 1));
    // Without them the block rule decides.
    assert_eq!(at(9_000, 5_000_000).unwrap()[0].1, 9_500);
    at(100, start).unwrap();
    for wrong in [CREATED, start + 1, u64::MAX] {
        let reason = refusal(at(100, wrong));
        assert!(reason.contains("VOTE_TIME is"), "{reason}");
    }
    assert!(refusal(at(end, 5_000_000)).contains("expires before the first"));
    // After the order the four go on until the last moment.
    let late = times((100, 500), &checked, end - 1, 1).unwrap();
    assert_eq!(late[1].1, end - 1);
    assert!(times((100, 500), &checked, end, 1).is_err());

    let roots = [
        ("earliest", [1; 32]),
        ("planned", [1; 32]),
        ("last", [2; 32]),
    ];
    assert!(differences(&roots[..2]).contains("changes nothing"));
    let text = differences(&roots);
    assert!(
        text.contains("depends on its time") && text.ends_with("at: last."),
        "{text}"
    );
}

/// Finding 46. After the order the four sign new choices, and `check` must pass for them in every
/// case in which `vote` takes them. The transactions of the replaced choices have ended.
///
/// First and second case: no new block is final here. It makes no difference whether this seat is
/// locked on a block at A+1, because the record is not asked. The old transaction for A+1 is no
/// choice any more, and the sentence says so. `vote` would ask the same and refuse too.
///
/// Third case: A+1 is final here. Then no trial runs, and only A+2 needs a living transaction.
#[test]
fn check_takes_the_new_choices_after_the_order_that_vote_takes() {
    let ended = CREATED + LIFE + 60_000;
    let living = {
        let wires = [Position::First, Position::Second]
            .map(|position| made_at(position, ended, COMMIT).encode_wire_v1().unwrap());
        transactions::check([&wires[0], &wires[1]], COMMIT).unwrap()
    };
    let old = checked();
    let [now, planned] = [ended + 1_000, ended + 60_000];
    let trial = |checked: &[Checked; 2]| {
        alive(checked, 0, true, now)
            .and_then(|warning| Ok((warning, times((100, 500), checked, planned, room(true))?)))
    };

    // Nothing is final. Both blocks need a living transaction.
    let (warning, at) = trial(&living).unwrap();
    assert_eq!(warning, None);
    assert_eq!(at[1].1, planned);
    let kept = [old[0].clone(), living[1].clone()];
    let reason = refusal(trial(&kept));
    for part in [
        "sign new choices",
        "for every new block that is not final on all four seats",
        "also if this seat has voted",
    ] {
        assert!(reason.contains(part), "{part}: {reason}");
    }
    assert!(refusal(require_lifetime(&kept, 0, now)).contains("A+1"));

    // A+1 is final here, with the transaction that has ended.
    assert_eq!(alive(&kept, 1, true, now).unwrap(), None);
    let late = [living[0].clone(), old[1].clone()];
    let warning = alive(&late, 1, true, now).unwrap().unwrap();
    for part in [
        "A+2",
        "For new ones it refuses",
        "also if only a program was corrected",
    ] {
        assert!(warning.contains(part), "{part}: {warning}");
    }
    // Before the order an ended transaction stops `check`, as it stops `vote`.
    assert!(alive(&late, 1, false, now).is_err());
    assert_eq!(room(false), LIFETIME_LEFT_MS);
}

/// Changes one execution of [`Synthetic`].
type Change = fn(&mut Tried);

/// The State at A as a script. Every execution gives the same values.
struct Synthetic {
    /// Number of transactions and time of each execution.
    calls: Vec<(usize, u64)>,
    /// The time from which on something is changed, and what.
    changed: Option<(u64, Change)>,
}

impl Synthetic {
    fn new(changed: Option<(u64, Change)>) -> Self {
        Self {
            calls: Vec::new(),
            changed,
        }
    }

    fn run(&mut self) -> Result<([u8; 32], String)> {
        trials(self, &both(), &checked(), 5_000_000, LIFETIME_LEFT_MS)
    }
}

impl Tries for Synthetic {
    fn clock(&self) -> (u64, u64) {
        (100, 500)
    }
    fn due(&self, _time: u64) -> Result<Due> {
        Ok(Due::nothing())
    }
    fn execute(&mut self, transactions: Vec<SignedTransaction>, time: u64) -> Result<Tried> {
        self.calls.push((transactions.len(), time));
        let mut tried = Tried {
            proof: [1; 32],
            block: [2; 32],
            result: [3; 32],
            before: [4; 32],
            after: [5; 32],
            rejected: Vec::new(),
            execution: Duration::from_millis(5),
            recording: Duration::from_millis(1),
        };
        if let Some((from, change)) = self.changed
            && time >= from
        {
            change(&mut tried);
        }
        Ok(tried)
    }
}

/// Finding 42. The trial really runs for all three times, with one transaction and with both. A
/// fault that shows only at the last time ends `check` too.
///
/// The last case is note 29 of the review of `cut-source`: operation 4 refuses a State at A+1 with
/// the root of A, and then there is no way back.
#[test]
fn six_executions_run_and_each_of_them_can_refuse() {
    let last = CREATED + LIFE - 1;
    let mut good = Synthetic::new(None);
    let (proof, text) = good.run().unwrap();
    assert_eq!(proof, [1; 32]);
    for name in ["earliest", "planned", "last possible"] {
        assert!(text.contains(&format!("at the {name} time")), "{text}");
    }
    let wanted: Vec<_> = [CREATED + 1, 5_000_000, last]
        .iter()
        .flat_map(|at| [(1, *at), (2, *at)])
        .collect();
    assert_eq!(good.calls, wanted);

    let root = hex::encode([4; 32]);
    let rejected: Change = |tried| tried.rejected = vec![(0, "NotPermitted: account".to_owned())];
    let slow: Change = |tried| tried.execution = Duration::from_secs(6);
    let unchanged: Change = |tried| tried.after = tried.before;
    for (change, parts) in [
        (rejected, ["would be rejected", "NotPermitted"]),
        (slow, ["took 6001 ms", "A+1 is never made"]),
        (unchanged, ["changes nothing in the State", root.as_str()]),
    ] {
        let reason = refusal(Synthetic::new(Some((last, change))).run());
        assert!(reason.contains("last possible time"), "{reason}");
        for part in parts {
            assert!(reason.contains(part), "{reason}");
        }
    }
}

/// A seat makes the context record and the FASTPQ source before its vote too. So the limit gets
/// the sum. Here the execution alone passes, and the sum does not.
#[test]
fn the_time_for_the_records_counts_before_a_vote() {
    let alone: Change = |tried| tried.execution = Duration::from_millis(5_998);
    Synthetic::new(Some((0, alone))).run().unwrap();
    let together: Change = |tried| {
        tried.execution = Duration::from_millis(5_998);
        tried.recording = Duration::from_millis(2);
    };
    let reason = refusal(Synthetic::new(Some((0, together))).run());
    for part in ["took 6000 ms", "context record", "FASTPQ source together"] {
        assert!(reason.contains(part), "{reason}");
    }
}

/// Ruling 30. `check` refuses the last heights of an epoch only after the freeze, so `records`
/// names the end of the epoch before it.
#[test]
fn the_records_step_names_the_end_of_the_epoch() {
    let line = epoch_line(21_601, 25_200);
    for part in [
        "Blocks 21601 to 25200 are one epoch",
        "close to block 25200",
        "`check` refuses such a stop",
    ] {
        assert!(line.contains(part), "{line}");
    }
}

/// A copy of a stopped store without records. The step opens the journals and reads no block.
fn copied_store(home: &TempDir) -> PathBuf {
    let root = block_store(home, 3);
    for journal in ["blocks.data", "blocks.index"] {
        fs::write(root.join("blocks/canonical").join(journal), b"").unwrap();
    }
    fs::create_dir(root.join("native-contexts")).unwrap();
    root
}

fn record_file(store: &Path, height: u64, block: HashOf<BlockHeader>) -> PathBuf {
    store
        .join("native-contexts")
        .join(format!("{height:020}-{}.nrt", hex::encode(raw(block))))
}

/// The proofs are genuine, but the records of these blocks are not public. So this test sees
/// only block 1 refused. A test of `append` covers every height, and the ignored test below
/// covers a middle height of a real store.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_missing_or_damaged_old_record_is_refused_with_its_height() {
    let home = tempfile::tempdir().unwrap();
    let (archive, hashes) = original_archive(&home);
    let copy = copied_store(&home);
    let foundation = UpgradeCheckpointV1 {
        height: 2,
        block_hash: hashes[1],
    };
    let budget = AllocationBudget::new(1 << 30);
    let refused = |height| {
        let maximum = defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES;
        refusal(decode(
            &archive,
            &copy,
            height,
            foundation,
            (maximum, &budget),
        ))
    };
    let missing = refused(3);
    assert!(
        missing.contains("record at height 1: the record is missing"),
        "{missing}"
    );
    fs::write(record_file(&copy, 1, hashes[0]), b"damaged").unwrap();
    let damaged = refused(3);
    assert!(damaged.contains("record at height 1: "), "{damaged}");
    assert!(!damaged.contains("missing"), "{damaged}");
    // The history is verified first, and there is no original proof of block 4.
    let short = refused(4);
    assert!(short.contains("history at height 4"), "{short}");
    // Nothing was written into the copy, not even a lock file.
    assert!(!copy.join(".kura.lock").exists());

    // SEAT_CONFIG names no store of another seat. While its node runs, the lock refuses it.
    let _node = StoppedStore::open(&copy, 3).unwrap();
    let locked = refused(3);
    assert!(!locked.contains("height 1"), "{locked}");
    assert!(locked.contains(".kura.lock"), "{locked}");
}

#[test]
fn the_records_step_never_takes_the_live_store_for_its_copy() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    // These path and height checks run before any historical proof is read.
    let (archive, _) = private(&home, "pq-finality");
    let copy = copied_store(&home);
    let live = root.join("live");
    fs::create_dir_all(live.join("inside")).unwrap();
    let file = root.join("seat.toml");
    let run = |copy: &Path, height: &str| {
        refusal(records::run(&RecordsStep {
            archive: &archive,
            copy,
            config: &file,
            node: &root,
            height,
        }))
    };
    fs::write(&file, "[kura]\nstore_dir = \"./live\"\n").unwrap();
    assert_eq!(
        copy_limit(&file, &copy).unwrap(),
        defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES
    );
    let mut wrong = vec![live.clone(), live.join("inside"), root.clone()];
    #[cfg(unix)]
    {
        let link = root.join("link");
        std::os::unix::fs::symlink(&live, &link).unwrap();
        wrong.push(link);
    }
    for folder in wrong {
        let reason = run(&folder, "5528");
        assert!(reason.contains("is the live store"), "{reason}");
    }
    for height in ["", "0", "5527", "+5528", "05528", "last"] {
        let reason = run(&copy, height);
        assert!(reason.contains("HEIGHT must be"), "{reason}");
    }
    // Blocker 12a. The next refusal without the folder comes from this short SEAT_CONFIG.
    let old = "provider-ingest-finalized-archive-v1";
    assert!(!run(&copy, "5528").contains(old));
    fs::create_dir_all(copy.join(old).join("records")).unwrap();
    assert!(!run(&copy, "5528").contains(old));
    fs::write(copy.join(old).join("records/1.to"), b"record").unwrap();
    let reason = run(&copy, "5528");
    assert!(
        reason.contains(old) && reason.contains("Leave this folder out"),
        "{reason}"
    );
    // Without the live store on this host nothing shows which folder is the copy.
    fs::write(&file, "[kura]\nstore_dir = \"./absent\"\n").unwrap();
    let reason = run(&copy, "5528");
    assert!(reason.contains("does not exist here"), "{reason}");
}

/// The complete step on a real capture, and one damaged record in the middle of it.
///
/// - `TAIRA_REAL_ARCHIVE`: original proofs, one `<height>.norito` for each height;
/// - `TAIRA_REAL_CONTEXTS`: the seat's store root, which holds `native-contexts`;
/// - `TAIRA_REAL_HEIGHT`: the last height of both.
///
/// It works on private copies and changes neither folder.
#[test]
#[ignore = "needs TAIRA_REAL_ARCHIVE, TAIRA_REAL_CONTEXTS and TAIRA_REAL_HEIGHT"]
fn the_old_records_of_a_real_store_decode_and_a_damaged_one_is_named() {
    let last: u64 = real("TAIRA_REAL_HEIGHT").parse().unwrap();
    let home = tempfile::tempdir().unwrap();
    let (archive, folder) = private(&home, "pq-finality");
    folder.ensure_child("taira-history").unwrap();
    let history = archive.join("taira-history");
    let originals = PathBuf::from(real("TAIRA_REAL_ARCHIVE"));
    for height in 1..=last {
        let name = format!("{height}.norito");
        let target = history.join(&name);
        fs::write(&target, fs::read(originals.join(&name)).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    let copy = copied_store(&home);
    let records = PathBuf::from(real("TAIRA_REAL_CONTEXTS")).join("native-contexts");
    for entry in fs::read_dir(records).unwrap() {
        let entry = entry.unwrap();
        let target = copy.join("native-contexts").join(entry.file_name());
        fs::copy(entry.path(), target).unwrap();
    }

    let foundation = UpgradeCheckpointV1 {
        height: FOUNDATION_HEIGHT,
        block_hash: block_hash(FOUNDATION_BLOCK),
    };
    let budget = AllocationBudget::new(defaults::pipeline::IVM_EXECUTION_MAX_BYTES);
    let check = || {
        let maximum = defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES;
        decode(&archive, &copy, last, foundation, (maximum, &budget))
    };
    let middle = last / 2;
    let block = proof(&history, middle).unwrap().block_header.hash();
    let path = record_file(&copy, middle, block);
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, &original[1..]).unwrap();
    let reason = refusal(check());
    assert!(
        reason.contains(&format!("record at height {middle}: ")),
        "{reason}"
    );
    fs::write(&path, original).unwrap();
    assert_eq!(
        check().unwrap()[3],
        format!("records: all {last} records of heights 1 to {last} decode")
    );
}

/// Finding 8. The key is in SEAT_CONFIG, so its file is checked before any step reads it.
#[cfg(unix)]
#[test]
fn every_step_refuses_a_seat_file_that_others_can_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let file = home.path().canonicalize().unwrap().join("seat.toml");
    fs::write(&file, "private_key = \"no key\"\n").unwrap();
    let config = file.to_str().unwrap();
    let steps: [&[&str]; 5] = [
        &["records", "-", "-", config, "-", "5528"],
        &["check", "-", "-", "-", config, "-", "-", "-", "-", "-", "-"],
        &[
            "vote", "-", "-", "-", config, "-", "-", "-", "-", "-", "-", "-", "-",
        ],
        &[
            "finish", "facts", "-", "-", "-", config, "-", "-", "-", "-", "-",
        ],
        &[
            "finish", "store", "-", "-", "-", config, "-", "-", "-", "-", "-",
        ],
    ];
    let mode = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    for step in steps {
        let step: Vec<String> = step.iter().map(|part| (*part).to_owned()).collect();
        mode(0o640);
        let reason = refusal(run(&step));
        assert!(reason.contains("nobody else may read it"), "{reason}");
        // The next refusal is about another argument.
        mode(0o600);
        let reason = refusal(run(&step));
        assert!(!reason.contains("nobody else may read it"), "{reason}");
    }
    let link = home.path().join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(refusal(seat::require_private(&link)).contains("not a link"));
}

/// Refusal 7. An earlier output is never replaced, whatever it is.
#[test]
fn an_existing_output_folder_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let (path, _) = private(&home, "facts");
    refuse_existing(&path.with_file_name("new")).unwrap();
    assert!(refusal(refuse_existing(&path)).contains("NEW_DIR exists already"));
    let file = path.join("run-facts.norito");
    fs::write(&file, b"earlier").unwrap();
    assert!(refuse_existing(&file).is_err());
}
