//! The archived checkpoint root over the public originals 1, 2, 3 and 31 of the network.
//!
//! These tests need no current block. Import and walks above the archive are tested in
//! `checkpoint::taira` over synthetic blocks, and in `iroha_core` over an adopted store.

use super::super::tests::proof;
use super::*;
use crate::sumeragi_finality::{
    PortablePrefixVerifierV1, SumeragiCommitCheckpointV1, SumeragiCommitVerifierV1,
    test_fixtures::NativeFinalityFixture,
};

const A: u64 = 3;

fn walked(to: u64) -> (TairaHistoryV1, TairaSourceAnchorV1) {
    let mut history = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    let mut anchor = None;
    for height in 2..=to {
        anchor = Some(history.advance_with_source_anchor(&proof(height)).unwrap());
    }
    (history, anchor.unwrap())
}

fn cut() -> TairaEncodingBoundaryV1 {
    let (_, anchor) = walked(A);
    TairaEncodingBoundaryV1 {
        network: anchor.network_id(),
        foundation_height: 2,
        foundation_block: proof(2).block_header.hash(),
        last_archived: A,
        archived_block: anchor.block_hash(),
        archived_result: anchor.result(),
        // A stand-in: no public original is a current block.
        current_block: proof(31).block_header.hash(),
        current_result: [4; 32],
    }
}

fn root() -> TairaCheckpointRootV1 {
    TairaCheckpointRootV1 {
        boundary: cut(),
        genesis: proof(1),
        archived: proof(A),
        opening: None,
    }
}

fn load_expecting(
    root: &TairaCheckpointRootV1,
    expected: &TairaEncodingBoundaryV1,
) -> Result<SumeragiFinalityVerifier, FinalityReadError> {
    let frame = norito::encode_canonical(root).unwrap();
    let decoded = TairaCheckpointRootV1::decode(&frame)?;
    assert_eq!(&decoded, root);
    decoded.into_verifier(expected, frame)
}

/// Load a root against its own boundary, so that only the other checks can refuse it.
fn load(root: &TairaCheckpointRootV1) -> Result<SumeragiFinalityVerifier, FinalityReadError> {
    load_expecting(root, &root.boundary)
}

#[test]
fn an_audited_archive_and_its_decoded_root_start_the_same_verifier_at_a() {
    let (_, anchor) = walked(A);
    assert_eq!(anchor.epoch_opening_height(), None);
    let started = anchor
        .start_current(&cut(), &proof(1), &proof(A), None)
        .unwrap();
    let loaded = load(&root()).unwrap();
    assert_eq!(
        started.taira_current_root().unwrap().frame(),
        loaded.taira_current_root().unwrap().frame()
    );
    for verifier in [started, loaded] {
        assert_eq!(verifier.oldest_authenticated_height(), Some(A));
        assert_eq!(verifier.authenticated_height(), Some(A));
        assert_eq!(verifier.chain_id(), pq::TAIRA_CHAIN_ID_V1);
        assert_eq!(verifier.genesis_committee, proof(1).committee);
        let decision = &verifier.decisions[&A];
        assert_eq!(decision.block_hash, anchor.block_hash());
        assert_eq!(decision.core_hash.0, anchor.core_hash());
        assert_eq!(decision.result.0, anchor.result());
        assert_eq!(decision.schedule, anchor.commitment().schedule);
        assert!(verifier.prior_selection.is_none());
        // A new walk of a pending payment starts here again, not at an unreadable block 1.
        let restarted = verifier.clone().into_start_verifier();
        assert_eq!(restarted.decisions, verifier.decisions);
        // The older restart has no readable proof here. It must refuse, not skip a check.
        let mut stranded = verifier.into_genesis_verifier();
        assert_eq!(stranded.authenticated_height(), None);
        for height in [1, 2, A] {
            assert!(stranded.verify(&proof(height)).is_err());
        }
    }
}

// Callers reach this phase through several hundred KiB of their own frames on an ordinary 2 MiB
// thread. Copies of the archived decisions once stayed below the decode of block 1, which then
// needed 1.4 MiB by itself in an unoptimized build.
#[test]
fn both_ways_to_start_at_a_fit_a_bounded_stack() {
    let (_, anchor) = walked(A);
    let (boundary, genesis, archived) = (cut(), proof(1), proof(A));
    let root = root();
    let frame = norito::encode_canonical(&root).unwrap();
    let on_bounded_stack = |start: &(dyn Fn() -> SumeragiFinalityVerifier + Sync)| {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("bounded-checkpoint-root-stack".into())
                // Fix the budget even when RUST_MIN_STACK is set.
                .stack_size(5 * 256 * 1024)
                .spawn_scoped(scope, || start().authenticated_height())
                .expect("spawn with the bounded checkpoint root stack")
                .join()
                .expect("every carried proof is authenticated within the stack budget")
        })
    };
    let started = on_bounded_stack(&|| {
        anchor
            .start_current(&boundary, &genesis, &archived, None)
            .unwrap()
    });
    let loaded = on_bounded_stack(&|| {
        root.clone()
            .into_verifier(&boundary, frame.clone())
            .unwrap()
    });
    assert_eq!((started, loaded), (Some(A), Some(A)));
}

#[test]
fn a_started_verifier_never_reads_or_exports_an_archived_block() {
    let mut verifier = load(&root()).unwrap();
    for height in [1, 2, A, 31] {
        assert!(verifier.verify(&proof(height)).is_err());
        assert!(verifier.verify_retained_decision(&proof(height)).is_err());
        assert!(verifier.export_checkpoint(&proof(height)).is_err());
        assert!(super::super::advance(&mut verifier, &proof(height)).is_err());
        assert_eq!(verifier.authenticated_height(), Some(A));
    }
    assert!(verifier.signed_genesis().is_err());
    assert!(verifier.initial_chain_parameters().is_err());
}

#[test]
fn the_root_refuses_another_genesis_and_every_changed_archived_fact() {
    type Change = fn(&mut TairaCheckpointRootV1);
    load(&root()).unwrap();
    let changes: [(&str, Change); 14] = [
        ("another genesis block", |root| root.genesis = proof(2)),
        ("a changed genesis frame", |root| {
            *root.genesis.block_wire.last_mut().unwrap() ^= 1;
        }),
        ("a changed genesis committee", |root| {
            root.genesis.committee.pop();
        }),
        ("another archived block", |root| root.archived = proof(2)),
        ("a changed archived frame", |root| {
            *root.archived.block_wire.last_mut().unwrap() ^= 1;
        }),
        ("a changed archived committee", |root| {
            root.archived.committee.swap(0, 1);
        }),
        ("a changed archived result", |root| {
            root.boundary.archived_result[0] ^= 1;
        }),
        ("a changed archived hash", |root| {
            root.boundary.archived_block = proof(31).block_header.hash();
        }),
        ("a changed network", |root| {
            root.boundary.network = NetworkId::from_genesis_hash(proof(2).block_header.hash());
        }),
        ("a lower cut", |root| root.boundary.last_archived = 2),
        ("a higher cut", |root| root.boundary.last_archived = A + 1),
        ("no archive at all", |root| root.boundary.last_archived = 0),
        ("an empty foundation", |root| {
            root.boundary.foundation_height = 0;
        }),
        ("an opening block in the genesis epoch", |root| {
            root.opening = Some(proof(2));
        }),
    ];
    for (name, change) in changes {
        let mut changed = root();
        change(&mut changed);
        assert!(load(&changed).is_err(), "{name}");
        assert!(load_expecting(&changed, &cut()).is_err(), "{name}");
    }
    // Nothing in the root contradicts these four, so the root alone cannot refuse them. The
    // boundary that the caller expects does, and names the field.
    let only_the_caller_knows: [(&str, bool, Change); 4] = [
        ("foundation_height", false, |root| {
            root.boundary.foundation_height = 3;
        }),
        ("foundation_block", true, |root| {
            root.boundary.foundation_block = proof(1).block_header.hash();
        }),
        ("current_block", true, |root| {
            root.boundary.current_block = proof(1).block_header.hash();
        }),
        ("current_result", true, |root| {
            root.boundary.current_result[0] ^= 1;
        }),
    ];
    for (name, agrees_with_itself, change) in only_the_caller_knows {
        let mut changed = root();
        change(&mut changed);
        // Above the ratified height the foundation is a constant and refuses too. With A = 3 no
        // other foundation height is below A.
        assert_eq!(load(&changed).is_ok(), agrees_with_itself, "{name}");
        let error = load_expecting(&changed, &cut()).unwrap_err().to_string();
        assert!(error.ends_with(&format!("expects: {name}")), "{error}");
    }
    let frame = norito::encode_canonical(&root()).unwrap();
    for frame in [
        Vec::new(),
        frame[..frame.len() - 1].to_vec(),
        [frame.as_slice(), &[0]].concat(),
        proof(1).block_wire,
    ] {
        assert!(TairaCheckpointRootV1::decode(&frame).is_err());
    }
}

#[test]
fn only_the_audited_decision_at_a_starts_the_current_format() {
    let (_, earlier) = walked(2);
    let (_, anchor) = walked(A);
    assert!(
        earlier
            .start_current(&cut(), &proof(1), &proof(A), None)
            .is_err()
    );
    for (genesis, archived, opening) in [
        (proof(2), proof(A), None),
        (proof(1), proof(2), None),
        (proof(1), proof(31), None),
        (proof(1), proof(A), Some(proof(2))),
    ] {
        assert!(
            anchor
                .start_current(&cut(), &genesis, &archived, opening.as_ref())
                .is_err()
        );
    }
    let mut foreign = cut();
    foreign.last_archived = 2;
    foreign.archived_block = earlier.block_hash();
    foreign.archived_result = earlier.result();
    assert!(
        anchor
            .start_current(&foreign, &proof(1), &proof(A), None)
            .is_err()
    );
}

#[test]
fn only_a_test_archive_names_its_own_foundation() {
    let real = (
        migration::FOUNDATION_HEIGHT,
        HashOf::from_untyped_unchecked(Hash::prehashed(migration::FOUNDATION_BLOCK)),
    );
    let mut boundary = cut();
    assert_eq!(foundation(&boundary), (2, proof(2).block_header.hash()));
    boundary.last_archived = migration::FOUNDATION_HEIGHT;
    assert_eq!(foundation(&boundary).0, 2);
    for last_archived in [migration::FOUNDATION_HEIGHT + 1, 22_508, u64::MAX] {
        boundary.last_archived = last_archived;
        assert_eq!(foundation(&boundary), real);
    }
    // Such a root is refused before its archived proof is read.
    let mut changed = root();
    changed.boundary.last_archived = 22_508;
    let error = load(&changed).unwrap_err().to_string();
    assert!(error.contains("foundation"), "{error}");
}

#[test]
fn an_archived_epoch_without_an_opening_block_is_the_one_that_block_1_signed() {
    type Change = fn(&mut ValidatorEpochContextV1);
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let genesis = origin.initial_epoch();
    let (_, anchor) = walked(A);
    let schedule = &anchor.commitment().schedule;
    check_opening(genesis, schedule, None).unwrap();

    let changes: [(&str, Change); 4] = [
        ("another committee", |epoch| epoch.committee.swap(0, 1)),
        ("a longer epoch", |epoch| {
            epoch.authorization.last_height += 1;
        }),
        ("another authority", |epoch| {
            epoch.authorization.authority_id[0] ^= 1;
        }),
        ("another leader seed", |epoch| epoch.leader_seed[0] ^= 1),
    ];
    for (name, change) in changes {
        let mut claimed = schedule.clone();
        change(&mut claimed.current);
        let error = check_opening(genesis, &claimed, None).unwrap_err();
        assert!(
            error.to_string().contains("claims to be the genesis epoch"),
            "{name}: {error}"
        );
    }

    // A later epoch needs exactly the block before it, and that block must have opened it.
    let mut later = schedule.clone();
    later.current.authorization.first_height = 3_601;
    for opening in [None, Some((3_600, schedule)), Some((3_599, schedule))] {
        let error = check_opening(genesis, &later, opening).unwrap_err();
        assert!(
            error.to_string().contains("omits or changes the block"),
            "{error}"
        );
    }
}

#[test]
fn the_archived_epoch_signs_every_current_block_up_to_its_end() {
    let verifier = load(&root()).unwrap();
    let root = verifier.taira_current_root().unwrap();
    let epoch = root.first_current_epoch();
    let last = epoch.authorization.last_height;
    let mut other = epoch.clone();
    other.committee.swap(0, 1);
    for height in [A + 1, last] {
        root.check_first_current_epoch(height, epoch).unwrap();
        assert!(root.check_first_current_epoch(height, &other).is_err());
    }
    // The root says nothing about the epochs after it. Archived heights are compared whole.
    for height in [A, last + 1] {
        root.check_first_current_epoch(height, &other).unwrap();
    }
}

#[test]
fn the_first_current_block_must_be_the_expected_one() {
    let verifier = load(&root()).unwrap();
    let root = verifier.taira_current_root().unwrap();
    let cut = cut();
    root.check_first_current(A + 1, cut.current_block, cut.current_result)
        .unwrap();
    assert!(
        root.check_first_current(A + 1, cut.archived_block, cut.current_result)
            .is_err()
    );
    assert!(
        root.check_first_current(A + 1, cut.current_block, [5; 32])
            .is_err()
    );
    // The boundary says nothing about any other height.
    for height in [0, A, A + 2, u64::MAX] {
        root.check_first_current(height, cut.archived_block, [5; 32])
            .unwrap();
    }
}

#[test]
fn an_epoch_after_genesis_names_the_block_that_opened_it() {
    let (_, anchor) = walked(A);
    let mut schedule = anchor.commitment().schedule.clone();
    assert_eq!(opening_height(&schedule), None);
    schedule.current.authorization.first_height = 3601;
    assert_eq!(opening_height(&schedule), Some(3600));
}

#[test]
fn an_open_election_is_restored_with_every_new_walk() {
    // No public original freezes an election. Block 2 stands in for that archived boundary.
    let verifier = load(&root()).unwrap();
    let mut root = verifier.taira_current_root().unwrap().clone();
    root.selection = Some(ArchivedSlotV1::authenticate(&proof(2), verifier.instance()).unwrap());
    assert_eq!(
        root.archived_decision(2).unwrap().block_hash,
        proof(2).block_header.hash()
    );
    assert_eq!(
        root.archived_decision(A).unwrap().block_hash,
        proof(A).block_header.hash()
    );
    assert!(root.archived_decision(1).is_none());
    let mut verifier = verifier;
    verifier.genesis = GenesisOrigin::TairaCurrent(Arc::new(root));
    let restarted = verifier.into_start_verifier();
    assert_eq!(restarted.prior_selection.unwrap().schedule.height, 2);
    assert_eq!(restarted.decisions.len(), 1);
}

/// The compact reader now asks for the genesis hash and not for the signed body. For a decoded
/// genesis the answer must stay exactly the old one, and an archive walk must stay refused.
#[test]
fn the_genesis_hash_for_light_readers_changes_only_above_the_archive() {
    let fixture = NativeFinalityFixture::new();
    let ordinary = fixture.verifier();
    assert_eq!(
        ordinary.restart_genesis_hash().unwrap(),
        ordinary.signed_genesis().unwrap().hash()
    );
    assert_eq!(
        ordinary.restart_genesis_hash().unwrap(),
        fixture.genesis().hash()
    );
    SumeragiCommitVerifierV1::new(&ordinary).unwrap();

    let (history, _) = walked(A);
    assert_eq!(
        history.native.restart_genesis_hash().unwrap_err(),
        history.native.signed_genesis().unwrap_err()
    );
    assert!(SumeragiCommitVerifierV1::new(&history.native).is_err());
    assert!(SumeragiCommitCheckpointV1::from_authenticated_genesis(&history.native).is_err());
    assert!(PortablePrefixVerifierV1::above_taira_archive(&history.native).is_err());

    let started = load(&root()).unwrap();
    assert_eq!(
        started.restart_genesis_hash().unwrap(),
        proof(1).block_header.hash()
    );
    SumeragiCommitVerifierV1::new(&started).unwrap();
}

#[test]
fn a_compact_checkpoint_selects_no_epoch_below_the_archive_boundary() {
    let mut verifier = load(&root()).unwrap();
    let checkpoint = SumeragiCommitCheckpointV1::from_authenticated_genesis(&verifier).unwrap();
    // A = 3 lies in the genesis epoch, which also signs the first current block.
    assert_eq!(checkpoint.selected_epoch(), verifier.initial_epoch());
    let bytes = checkpoint.encode_canonical().unwrap();
    let checkpoint = SumeragiCommitCheckpointV1::decode_canonical(&bytes).unwrap();
    SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&checkpoint, &verifier).unwrap();

    let last = verifier.initial_epoch().authorization.last_height;
    let mut later = verifier.taira_current_root().unwrap().clone();
    later.boundary.last_archived = last - 1;
    verifier.genesis = GenesisOrigin::TairaCurrent(Arc::new(later.clone()));
    SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&checkpoint, &verifier).unwrap();
    later.boundary.last_archived = last;
    verifier.genesis = GenesisOrigin::TairaCurrent(Arc::new(later));
    let error = SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&checkpoint, &verifier)
        .unwrap_err();
    assert!(error.to_string().contains("below"), "{error}");
}

#[test]
fn a_portable_prefix_starts_at_the_archive_only_on_the_original_network() {
    let verifier = load(&root()).unwrap();
    let prefix = PortablePrefixVerifierV1::above_taira_archive(&verifier).unwrap();
    assert_eq!(prefix.height(), A);
    let ordinary = NativeFinalityFixture::new().verifier();
    assert!(PortablePrefixVerifierV1::above_taira_archive(&ordinary).is_err());
}

/// One original from the archive that `TAIRA_REAL_ARCHIVE` names.
fn archived_original(height: u64) -> SumeragiFinalityProof {
    let archive = std::env::var_os("TAIRA_REAL_ARCHIVE").expect("TAIRA_REAL_ARCHIVE is not set");
    let path = std::path::Path::new(&archive).join(format!("{height}.norito"));
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

/// The root over the real last archived block and the real block that opened its epoch.
///
/// Read-only inputs, never written:
/// - `TAIRA_REAL_ARCHIVE`: original finality proofs, one `<height>.norito` for each height;
/// - `TAIRA_REAL_HEIGHT`: the last archived height A, in an epoch after the genesis epoch.
///
/// A must be 22,508 or another height after the genesis epoch that is no epoch boundary itself.
/// The test needs the proofs of heights 1, A - 1, A, and of the opening block and its two
/// neighbours. The foundation is the ratified constant.
///
/// It does not cover the first current block. No original A+1 in the current format exists, so
/// its two values are stand-ins, nothing is verified above A, and no checkpoint is exported.
#[test]
#[ignore = "needs TAIRA_REAL_ARCHIVE and TAIRA_REAL_HEIGHT"]
fn the_real_opening_block_and_no_neighbour_opens_the_epoch_of_a() {
    let last_archived = std::env::var("TAIRA_REAL_HEIGHT")
        .expect("TAIRA_REAL_HEIGHT is not set")
        .parse::<u64>()
        .unwrap();
    let genesis = archived_original(1);
    let archived = archived_original(last_archived);
    let instance = TairaOriginV1::authenticate(&genesis).unwrap().instance();
    let decision = ArchivedSlotV1::authenticate(&archived, instance)
        .unwrap()
        .decision;
    let current = &decision.schedule.current;
    let opened = opening_height(&decision.schedule).expect("an epoch after the genesis epoch");
    println!(
        "A {last_archived}, epoch {} from {} to {}, opened by block {opened}",
        current.authorization.epoch,
        current.authorization.first_height,
        current.authorization.last_height
    );
    let opening = archived_original(opened);
    let elected = ArchivedSlotV1::authenticate(&opening, instance)
        .unwrap()
        .decision
        .schedule
        .boundary
        .expect("the opening block is an epoch boundary");
    assert_eq!(&elected.next, current);
    let real = TairaCheckpointRootV1 {
        boundary: TairaEncodingBoundaryV1 {
            network: NetworkId::from_genesis_hash(genesis.block_header.hash()),
            foundation_height: migration::FOUNDATION_HEIGHT,
            foundation_block: HashOf::from_untyped_unchecked(Hash::prehashed(
                migration::FOUNDATION_BLOCK,
            )),
            last_archived,
            archived_block: decision.block_hash,
            archived_result: decision.result.0,
            // Stand-ins. They only have to differ from the archived values.
            current_block: opening.block_header.hash(),
            current_result: [4; 32],
        },
        genesis,
        archived,
        opening: Some(opening),
    };
    let verifier = load(&real).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(last_archived));
    let root = verifier.taira_current_root().unwrap();
    assert_eq!(root.first_current_epoch(), current);
    assert_eq!(
        root.selection().map(ArchivedSlotV1::height),
        elected.preparation.as_ref().map(|_| opened)
    );

    for (name, opening) in [
        ("the block before the opening block", Some(opened - 1)),
        ("the first block of the epoch", Some(opened + 1)),
        ("the archived block itself", Some(last_archived)),
        ("no opening block", None),
    ] {
        let mut changed = real.clone();
        changed.opening = opening.map(archived_original);
        let error = load(&changed).unwrap_err().to_string();
        assert!(
            error.contains("omits or changes the block that opened the archived epoch"),
            "{name}: {error}"
        );
    }
    let mut changed = real;
    changed.archived = archived_original(last_archived - 1);
    let error = load(&changed).unwrap_err().to_string();
    assert!(
        error.contains("differs from the expected encoding boundary"),
        "{error}"
    );
}
