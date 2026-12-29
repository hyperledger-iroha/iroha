//! Opening an archive and a private copy at A: the exact pins, the exact end and nothing else.

use super::*;
use crate::{
    kura::{
        Error, TairaArchiveV1, TairaCutPinsV1,
        taira_fixture::{
            ArchiveFixture, damage_archived_frame, replace_archived_hash, store_adopted_journal,
        },
    },
    state::native_execution_tip::taira_cut_fixture::{
        StagedArchive, cut_pins, recertified, suffix,
    },
    sumeragi::{
        certified_chain::taira_suffix_fixture::SuffixAuthor,
        node::taira_cut_refusal_tests::strict_config,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_config::parameters::actual::LaneConfig;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    nexus::LaneCatalog,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaHistoryV1},
};
use iroha_fs::PublishMode;
use iroha_sumeragi::types::Bitmap;
use tempfile::TempDir;

fn another_block() -> HashOf<IrohaHeader> {
    HashOf::from_untyped_unchecked(Hash::new(b"another block"))
}

fn opening_refused(result: Result<TairaArchiveV1, String>, expected: &str) {
    match result {
        Ok(_) => panic!("the archive must not open: {expected}"),
        Err(reason) => assert!(reason.contains(expected), "{reason:?} names {expected:?}"),
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_archive_opens_only_with_the_exact_pins_for_f_and_a() {
    let archive = ArchiveFixture::new();
    let staged = StagedArchive::new(&archive);
    let pins = cut_pins(&archive);
    staged.open(&pins).map(drop).unwrap();
    let changes: [(&str, fn(&mut TairaCutPinsV1)); 10] = [
        ("requires the original network", |pins| {
            pins.network = NetworkId::from_genesis_hash(another_block());
        }),
        ("invalid Taira cut pins", |pins| pins.foundation_height = 1),
        ("invalid Taira cut pins", |pins| {
            pins.last_archived = pins.foundation_height;
        }),
        ("invalid Taira cut pins", |pins| {
            pins.last_archived = u64::MAX;
        }),
        ("invalid Taira cut pins", |pins| {
            pins.foundation_block = pins.archived_block;
        }),
        ("invalid Taira cut pins", |pins| {
            pins.archived_result = [0; 32];
        }),
        ("height 2: foundation block differs from its pin", |pins| {
            pins.foundation_block = another_block();
        }),
        (
            "height 3: last archived block differs from its pin",
            |pins| pins.archived_block = another_block(),
        ),
        (
            "height 3: last archived block differs from its pin",
            |pins| pins.archived_result[0] ^= 1,
        ),
        // The archive ends before the pinned A.
        ("Taira archive at height 4: ", |pins| {
            pins.last_archived = 4;
        }),
    ];
    for (expected, change) in changes {
        let mut changed = pins;
        change(&mut changed);
        opening_refused(staged.open(&changed), expected);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_archive_opens_only_for_the_original_chain_and_genesis_key() {
    let archive = ArchiveFixture::new();
    let staged = StagedArchive::new(&archive);
    let pins = cut_pins(&archive);
    let open = |chain: &str, authority: &IrohaPublicKey, bytes: usize| {
        let budget = AllocationBudget::new(bytes);
        TairaArchiveV1::open_at_cut(chain, authority, &pins, &staged.root, &budget)
    };
    let funded = 64 * 1024 * 1024;
    open(TAIRA_CHAIN_ID_V1, &staged.authority, funded)
        .map(drop)
        .unwrap();
    opening_refused(
        open("another chain", &staged.authority, funded),
        "requires the original network",
    );
    let stranger = crate::sumeragi::test_chain::fixture_keys()[0]
        .public_key()
        .clone();
    opening_refused(
        open(TAIRA_CHAIN_ID_V1, &stranger, funded),
        "Taira genesis differs from the configured trust anchor",
    );
    // A pool that cannot hold one staged proof opens nothing.
    opening_refused(
        open(TAIRA_CHAIN_ID_V1, &staged.authority, 1),
        "Taira archive at height 2: ",
    );
}

/// A file that names A+1 belongs to a finished cut, never to the run that makes A+1.
#[test]
fn a_boundary_file_or_an_unfinished_export_closes_the_source() {
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;

    let boundary = crate::kura::taira_fixture::synthetic_boundary();
    let pins = TairaCutPinsV1 {
        network: boundary.network,
        foundation_height: boundary.foundation_height,
        foundation_block: boundary.foundation_block,
        last_archived: boundary.last_archived,
        archived_block: boundary.archived_block,
        archived_result: boundary.archived_result,
    };
    let authority = TairaOriginV1::pinned_authority().unwrap();
    let staged = StagedArchive::empty(authority.clone());
    staged
        .root
        .write_atomic(
            "taira-encoding.norito",
            &norito::encode_canonical(&boundary).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    opening_refused(
        staged.open(&pins),
        "this archive already names a first current block",
    );
    let staged = StagedArchive::empty(authority);
    staged
        .staged
        .write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
        .unwrap();
    opening_refused(staged.open(&pins), "Taira history export is incomplete");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_changed_staged_proof_closes_the_source() {
    let archive = ArchiveFixture::new();
    let pins = cut_pins(&archive);
    for height in 1..=A {
        let name = format!("{height}.norito");
        let another = norito::encode_canonical(archive.proof(height % A + 1)).unwrap();
        for bytes in [b"invalid".as_slice(), &another] {
            let staged = StagedArchive::new(&archive);
            staged
                .staged
                .write_atomic(&name, bytes, PublishMode::Replace)
                .unwrap();
            assert!(staged.open(&pins).is_err(), "changed proof {height}");
        }
        let staged = StagedArchive::new(&archive);
        assert!(staged.staged.remove_private(&name).unwrap());
        assert!(staged.open(&pins).is_err(), "missing proof {height}");
    }
}

/// The public originals as a seat's block store of `archived` heights and `current` blocks.
struct Seat {
    archive: ArchiveFixture,
    staged: StagedArchive,
    pins: TairaCutPinsV1,
}

impl Seat {
    fn new() -> Self {
        let archive = ArchiveFixture::new();
        Self {
            staged: StagedArchive::new(&archive),
            pins: cut_pins(&archive),
            archive,
        }
    }

    fn store(&self, archived: usize, current: usize, damage: impl FnOnce(&Kura)) -> TempDir {
        let home = tempfile::tempdir().unwrap();
        let catalog = LaneCatalog::default();
        let lanes = LaneConfig::from_catalog(&catalog);
        let (stopped, _) =
            Kura::new_with_configured_lane_catalog(&strict_config(home.path()), &lanes, &catalog)
                .unwrap();
        let (_, blocks) = suffix(self.archive.anchor(), current);
        let blocks = blocks
            .into_iter()
            .map(|block| block.block)
            .collect::<Vec<SignedBlock>>();
        let hashes = (1..=archived as u64)
            .map(|height| self.archive.proof(height).block_header.hash())
            .chain(blocks.iter().map(SignedBlock::hash))
            .collect::<Vec<_>>();
        let frames = self.archive.frames();
        store_adopted_journal(&stopped, &hashes, &frames[..archived], &blocks);
        damage(&stopped);
        drop(stopped);
        home
    }

    fn adopt(&self, store: TempDir) -> Result<Arc<Kura>, Error> {
        adopt(store, self.staged.open(&self.pins).unwrap())
    }
}

fn adopt(store: TempDir, archive: TairaArchiveV1) -> Result<Arc<Kura>, Error> {
    let catalog = LaneCatalog::default();
    let lanes = LaneConfig::from_catalog(&catalog);
    Kura::adopt_temporary_at_cut(
        &strict_config(store.path()),
        &lanes,
        &catalog,
        store,
        archive,
    )
}

fn adoption_refused(result: Result<Arc<Kura>, Error>, expected: &str) {
    match result {
        Ok(_) => panic!("the store must not open: {expected}"),
        Err(error) => {
            let reason = format!("{error:?}");
            assert!(reason.contains(expected), "{reason} names {expected:?}");
        }
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_private_copy_that_ends_at_a_opens_from_disk() {
    let seat = Seat::new();
    let archived = seat.archive.anchor();
    let kura = seat.adopt(seat.store(3, 0, |_| {})).unwrap();
    assert_eq!(kura.blocks_count(), 3);
    let tip = kura.taira_cut_tip().unwrap();
    assert_eq!(tip.height(), A);
    assert_eq!(tip.block_hash(), archived.block_hash());
    assert_eq!(tip.core_hash(), archived.core_hash());
    assert_eq!(tip.result(), archived.result());
    let predecessor = kura.taira_cut_predecessor().unwrap();
    assert_eq!(predecessor.height(), A - 1);
    assert_eq!(
        predecessor.block_hash(),
        seat.archive.proof(A - 1).block_header.hash()
    );
    // The boundary of this copy is unfinished. Every reader that validates one refuses it.
    let foundation = seat.archive.checkpoint();
    let boundary = kura.taira_encoding_boundary().unwrap();
    assert_eq!(boundary.last_archived, A);
    assert!(
        boundary
            .validate(seat.pins.network, foundation.height, foundation.block_hash)
            .is_err()
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_store_that_does_not_end_exactly_at_a_is_refused() {
    let seat = Seat::new();
    adoption_refused(
        seat.adopt(seat.store(2, 0, |_| {})),
        "a store that ends exactly at height 3, but it ends at 2",
    );
    adoption_refused(
        seat.adopt(seat.store(3, 1, |_| {})),
        "a store that ends exactly at height 3, but it ends at 4",
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_changed_hash_or_frame_of_the_store_is_refused() {
    let seat = Seat::new();
    for height in 1..=A {
        let refused = seat.adopt(seat.store(3, 0, |kura| {
            replace_archived_hash(kura, height, another_block());
        }));
        if height < A {
            adoption_refused(refused, "the Taira store differs from the pins of the cut");
        } else {
            // The commit marker of the store names its last hash, so it refuses this one first.
            assert!(refused.is_err());
        }
        let frames = seat.archive.frames();
        let index = usize::try_from(height).unwrap();
        let mut wire = frames[index - 1].clone();
        *wire.last_mut().unwrap() ^= 1;
        let refused = seat.adopt(seat.store(3, 0, |kura| {
            damage_archived_frame(kura, &frames, index, &wire);
        }));
        assert!(
            matches!(
                refused,
                Err(Error::CanonicalBlockWireMismatch { height: refused }) if refused == height
            ),
            "changed frame {height}"
        );
    }
}

/// The proof file that all seats use for the trial. It gives the audited decision or nothing.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_proof_file_of_a_must_certify_the_audited_decision() {
    let store = CutStore::new();
    let kura = store.kura();
    let audited = Arc::clone(kura.taira_cut_decisions().unwrap()[1]);
    let genuine = store.archive.proof(A);
    // The walk before A stays where it is, so the same file is accepted every time.
    for _ in 0..2 {
        let served = kura.taira_cut_tip_from(genuine).unwrap();
        assert!(!Arc::ptr_eq(&served, &audited));
        assert_eq!(served.height(), A);
        assert_eq!(served.block_hash(), audited.block_hash());
        assert_eq!(served.core_hash(), audited.core_hash());
        assert_eq!(served.result(), audited.result());
        assert_eq!(
            served.archive_certificate().commit_qc(),
            audited.archive_certificate().commit_qc()
        );
    }
    let refused = |proof: &SumeragiFinalityProof| {
        let height = proof.height();
        assert!(
            matches!(
                kura.taira_cut_tip_from(proof),
                Err(Error::CanonicalBlockWireMismatch { height: refused }) if refused == height
            ),
            "a proof that is not a valid one of A"
        );
    };
    let changed = |change: fn(&mut Qc)| recertified(genuine, audited.archive_certificate(), change);
    let unchanged = changed(|_| {});
    assert!(unchanged == *genuine, "the frames are rebuilt exactly");
    // The signature, the view that it signs, its target and its signers are all bound.
    let changes: [fn(&mut Qc); 5] = [
        |qc| qc.agg_sig.0[95] ^= 1,
        |qc| qc.view += 1,
        |qc| qc.block_hash.0[0] ^= 1,
        |qc| qc.result.0[0] ^= 1,
        |qc| {
            let absent = (0..4).find(|seat| !qc.signers.ones().any(|signer| signer == *seat));
            let others = qc.signers.ones().skip(1).chain(absent).collect::<Vec<_>>();
            qc.signers = Bitmap::from_indices(4, others).unwrap();
        },
    ];
    for change in changes {
        refused(&changed(change));
    }
    for height in 1..A {
        refused(store.archive.proof(height));
    }
    let mut committee = genuine.clone();
    committee.committee.swap(0, 1);
    refused(&committee);
    // The store keeps the decision of its own archive.
    let [_, kept] = kura.taira_cut_decisions().unwrap();
    assert!(Arc::ptr_eq(kept, &audited));
    // An adopted store takes no proof this way.
    let adopted = AdoptedTairaStore::new(2, 1);
    assert!(adopted.kura().taira_cut_tip_from(genuine).is_err());
}

/// The seats of a rehearsal sign A again. The archive opens for them only after the test said
/// what A-1 certified, and only for exactly that A.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_archive_whose_a_test_seats_signed_opens_only_for_a_registered_result() {
    let original = ArchiveFixture::new();
    // Keys of this test alone, so no other test registers this A.
    let keys = (0x91..=0x94)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect();
    let (last, before) =
        SuffixAuthor::resign_archived(original.proof(A), original.anchor(), keys, 1_000);
    let archive = ArchiveFixture::resigned(&last, before.clone());
    let staged = StagedArchive::new(&archive);
    let pins = cut_pins(&archive);
    let genuine = cut_pins(&original);
    assert_eq!(pins.archived_block, genuine.archived_block);
    assert_ne!(pins.archived_result, genuine.archived_result);
    // The real A-1 certified another committee.
    opening_refused(staged.open(&pins), "Taira archive at height 3: ");
    TairaHistoryV1::use_test_committee_before_archived(pins.archived_result, before);
    staged.open(&pins).map(drop).unwrap();
    // The pins of the real A still refuse it, and the real archive opens as before.
    opening_refused(staged.open(&genuine), "Taira archive at height 3: ");
    StagedArchive::new(&original)
        .open(&genuine)
        .map(drop)
        .unwrap();
}

/// The two openings do not mix: a commissioned archive is no source at the cut, and an archive
/// of the cut gives a seat's own store no source.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_a_private_copy_with_the_pins_of_the_cut_is_a_source() {
    let seat = Seat::new();
    let (_, blocks) = suffix(seat.archive.anchor(), 1);
    let first = &blocks[0];
    let boundary = seat.archive.pins(first.block.hash(), first.result.0);
    let commissioned = seat.archive.open(&boundary).unwrap();
    adoption_refused(
        adopt(seat.store(3, 0, |_| {}), commissioned),
        "this Taira archive was not opened with the pins of the cut",
    );
    let own = seat.store(3, 0, |_| {});
    let catalog = LaneCatalog::default();
    let lanes = LaneConfig::from_catalog(&catalog);
    let (kura, _) = Kura::new_with_taira_history(
        &strict_config(own.path()),
        &lanes,
        &catalog,
        seat.staged.open(&seat.pins).unwrap(),
    )
    .unwrap();
    kura.set_upgrade_checkpoint(&seat.archive.checkpoint())
        .unwrap();
    assert!(kura.taira_archived_parent().is_some());
    assert!(kura.taira_cut_tip().is_none());
    assert!(kura.taira_cut_predecessor().is_none());
}
