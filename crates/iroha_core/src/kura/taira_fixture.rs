//! Adopted-store fixture for the certified-chain readers. Never in a release build.
//!
//! Heights 1 to 3 come from the authenticated operator archive outside the checkout.
//! F is 2 and A is 3. They pass the same steps as a strict
//! startup audit. The current blocks after A come from the caller. No test has the keys of the
//! real committee, so an author registers its own committee for its exact A+1. Without that
//! registration the audit refuses A+1.

use super::{
    taira_history::{AuditRecord, TairaArchiveV1},
    *,
};
use crate::{
    state::upgrade_checkpoint::UpgradeCheckpointV1,
    sumeragi::{
        certified_chain::original_taira_frame, finality::pq::archive::PqArchivedDecisionV1,
    },
};
use iroha_data_model::sumeragi_finality::{
    ScheduleOutcome, SumeragiFinalityProof,
    pq::TAIRA_CHAIN_ID_V1,
    taira_history::{TairaEncodingBoundaryV1, TairaOriginV1, TairaSourceAnchorV1},
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};

const FOUNDATION: u64 = 2;

/// Structurally valid pins for testing refusals before the first proof is opened.
#[cfg(test)]
pub(crate) fn synthetic_boundary() -> TairaEncodingBoundaryV1 {
    use iroha_data_model::sumeragi_finality::{
        pq::TAIRA_NETWORK_ID_V1,
        taira_history::migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
    };
    let block = |value| HashOf::from_untyped_unchecked(Hash::prehashed(value));
    TairaEncodingBoundaryV1 {
        network: NetworkId::from_genesis_hash(block(TAIRA_NETWORK_ID_V1)),
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: block(FOUNDATION_BLOCK),
        last_archived: FOUNDATION_HEIGHT + 1,
        archived_block: block([3; 32]),
        archived_result: [4; 32],
        current_block: block([5; 32]),
        current_result: [6; 32],
    }
}

/// The three public originals, staged as a commissioning export.
pub(crate) struct ArchiveFixture {
    _home: tempfile::TempDir,
    root: PrivateDirectory,
    // Only the local archive mutation tests need the staging handle after setup.
    #[cfg(test)]
    staged: PrivateDirectory,
    origin: TairaOriginV1,
    proofs: Vec<SumeragiFinalityProof>,
    anchor: TairaSourceAnchorV1,
}

impl ArchiveFixture {
    pub(crate) fn new() -> Self {
        Self::stage(None)
    }

    /// The archive whose last block A a test committee signed again as `last`.
    ///
    /// `before` is what A-1 would have certified. No real decision says it, so the readers of the
    /// cut must have it registered for the result of `last`.
    #[cfg(all(test, feature = "taira-cut"))]
    pub(crate) fn resigned(last: &SumeragiFinalityProof, before: ScheduleOutcome) -> Self {
        Self::stage(Some((last, before)))
    }

    fn stage(mut resigned: Option<(&SumeragiFinalityProof, ScheduleOutcome)>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path())
            .unwrap()
            .create_private_child("pq-finality")
            .unwrap();
        let staged = root.create_child("taira-history").unwrap();
        let mut proofs = Vec::new();
        for height in 1..=3 {
            let original = crate::archive_fixture::proof(height);
            let changed = resigned
                .as_ref()
                .filter(|(last, _)| last.height() == height)
                .map(|(last, _)| norito::encode_canonical(*last).unwrap());
            let bytes = changed.as_deref().unwrap_or(original);
            staged
                .write_atomic(&format!("{height}.norito"), bytes, PublishMode::CreateNew)
                .unwrap();
            proofs.push(PqArchivedDecisionV1::read_staged_taira(&staged, height).unwrap());
        }
        let origin = TairaOriginV1::authenticate(&proofs[0]).unwrap();
        let mut walk = origin.clone().into_history();
        let mut anchor = None;
        for proof in &proofs[1..] {
            if let Some((_, before)) = resigned.take_if(|(last, _)| last.height() == proof.height())
            {
                walk = walk.with_test_committee_for_tests(before);
            }
            anchor = Some(walk.advance_with_source_anchor(proof).unwrap());
        }
        Self {
            _home: home,
            root,
            #[cfg(test)]
            staged,
            origin,
            proofs,
            anchor: anchor.unwrap(),
        }
    }

    /// Verified decision at A.
    pub(crate) fn anchor(&self) -> &TairaSourceAnchorV1 {
        &self.anchor
    }

    /// Verified origin of the network.
    pub(crate) fn origin(&self) -> &TairaOriginV1 {
        &self.origin
    }

    /// Staged proof of an archived height.
    pub(crate) fn proof(&self, height: u64) -> &SumeragiFinalityProof {
        &self.proofs[usize::try_from(height).unwrap() - 1]
    }

    /// Private export directory. Negative tests damage files here.
    #[cfg(test)]
    pub(crate) fn staged(&self) -> &PrivateDirectory {
        &self.staged
    }

    /// Foundation checkpoint F.
    pub(crate) fn checkpoint(&self) -> UpgradeCheckpointV1 {
        UpgradeCheckpointV1 {
            height: FOUNDATION,
            block_hash: self.proof(FOUNDATION).block_header.hash(),
        }
    }

    /// Encoding pins that name the first current block of the caller.
    pub(crate) fn pins(
        &self,
        current_block: HashOf<BlockHeader>,
        current_result: [u8; 32],
    ) -> TairaEncodingBoundaryV1 {
        let checkpoint = self.checkpoint();
        TairaEncodingBoundaryV1 {
            network: self.anchor.network_id(),
            foundation_height: checkpoint.height,
            foundation_block: checkpoint.block_hash,
            last_archived: self.anchor.height(),
            archived_block: self.anchor.block_hash(),
            archived_result: self.anchor.result(),
            current_block,
            current_result,
        }
    }

    /// Open the export through the production entry point.
    pub(crate) fn open(&self, pins: &TairaEncodingBoundaryV1) -> Result<TairaArchiveV1, String> {
        self.root
            .write_atomic(
                "taira-encoding.norito",
                &norito::encode_canonical(pins).unwrap(),
                PublishMode::Replace,
            )
            .unwrap();
        TairaArchiveV1::open(
            pins.network,
            TAIRA_CHAIN_ID_V1,
            self.origin.authority(),
            self.checkpoint(),
            &self.root,
        )
    }

    /// Durable frames of 1 to A in the bytes that a predecessor node stored.
    pub(crate) fn frames(&self) -> Vec<Vec<u8>> {
        self.proofs.iter().map(original_taira_frame).collect()
    }
}

/// Run the strict audit's steps over 1 to A, then admit A.
fn audit(archive: &TairaArchiveV1, hashes: &[HashOf<BlockHeader>], frames: &[Vec<u8>]) {
    let mut walk = archive.start_walk(hashes).unwrap();
    let mut record = AuditRecord::default();
    for (index, wire) in frames.iter().enumerate() {
        let height = index as u64 + 1;
        let proof = archive.match_slot(height, hashes[index], wire).unwrap();
        if height == 1 {
            record.retain(&proof).unwrap();
        } else if height == archive.boundary.last_archived {
            let wires = [Hash::new(&frames[0]), Hash::new(wire)];
            let parent = archive.capture_parent(&mut walk, &proof, wires).unwrap();
            let parent = std::mem::take(&mut record).finish(parent, &proof).unwrap();
            assert!(archive.audited.set(parent).is_ok());
        } else {
            record.advance(&mut walk, &proof).unwrap();
        }
    }
}

/// How far a fixture Kura got through startup.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Startup {
    /// Audited, with the foundation checkpoint installed.
    Complete,
    /// The archive is configured but no audit admitted it.
    Unaudited,
    /// Audited, but the foundation checkpoint is not installed.
    Uninstalled,
}

/// An empty Kura that owns `archive`, before any State or block exists.
pub(crate) fn configured_kura(
    archive: TairaArchiveV1,
    hashes: &[HashOf<BlockHeader>],
    frames: &[Vec<u8>],
    startup: Startup,
) -> Arc<Kura> {
    if startup != Startup::Unaudited {
        audit(&archive, hashes, frames);
    }
    let checkpoint = archive.checkpoint;
    let mut kura = Kura::blank_kura_for_testing();
    Arc::get_mut(&mut kura).unwrap().taira_history = Some(Arc::new(archive));
    // Production startup gives the journal the same archive for every prefix re-audit.
    kura.block_store
        .lock()
        .taira_history
        .clone_from(&kura.taira_history);
    if startup != Startup::Uninstalled {
        kura.set_upgrade_checkpoint(&checkpoint).unwrap();
    }
    kura
}

/// Store the archived frames and then the current blocks, as an adopted journal holds them.
pub(crate) fn store_adopted_journal(
    kura: &Kura,
    hashes: &[HashOf<BlockHeader>],
    frames: &[Vec<u8>],
    current: &[SignedBlock],
) {
    assert_eq!(hashes.len(), frames.len() + current.len());
    // A stopped seat has no State to provision its configured primary. Bind the same
    // genesis and initial lane identity before making any canonical journal nonempty.
    // Fixtures that already installed State must agree with that durable binding.
    if let Some(&genesis) = hashes.first() {
        let catalog = LaneCatalog::default();
        let lanes = LaneConfig::from_catalog(&catalog);
        let incarnation = crate::state::derive_static_lane_incarnations(&catalog)[&LaneId::SINGLE];
        kura.bind_lane_storage_network(NetworkId::from_genesis_hash(genesis))
            .expect("bind the adopted journal to its archived genesis");
        kura.establish_or_verify_configured_primary_geometry_anchor(
            lanes.primary(),
            incarnation,
            LaneLifecycleParameterV1::catalog_hash(&catalog),
        )
        .expect("anchor the configured primary before populating the adopted journal");
    }
    {
        let mut store = kura.block_store.lock();
        let mut offset = 0;
        for (index, wire) in frames.iter().enumerate() {
            let length = wire.len() as u64;
            store.write_block_data(offset, wire).unwrap();
            store
                .write_block_index(index as u64, offset, length)
                .unwrap();
            store.write_block_hash(index as u64, hashes[index]).unwrap();
            offset += length;
        }
        store.publish_commit_marker(frames.len() as u64).unwrap();
        for block in current {
            store.append_block_to_chain(block).unwrap();
        }
        store.publish_commit_marker(hashes.len() as u64).unwrap();
    }
    *kura.block_data.lock() = hashes.iter().map(|hash| (*hash, None)).collect();
    for (index, hash) in hashes.iter().enumerate() {
        kura.set_block_height_index_entry(index + 1, *hash);
    }
}

/// Replace one durable archived frame in place. The replacement must have the same length.
#[cfg(test)]
pub(crate) fn damage_archived_frame(kura: &Kura, frames: &[Vec<u8>], height: usize, wire: &[u8]) {
    assert_eq!(wire.len(), frames[height - 1].len());
    let offset = frames[..height - 1].iter().map(Vec::len).sum::<usize>();
    kura.block_store
        .lock()
        .write_block_data(offset as u64, wire)
        .unwrap();
}

/// Replace the journal hash of one archived height. State keeps the original hash.
#[cfg(test)]
pub(crate) fn replace_archived_hash(kura: &Kura, height: u64, hash: HashOf<BlockHeader>) {
    let mut store = kura.block_store.lock();
    store.write_block_hash(height - 1, hash).unwrap();
}

#[cfg(test)]
mod tests {
    use super::{super::taira_history::proof_failure, *};
    use crate::sumeragi::certified_chain::taira_suffix_fixture::{SuffixAuthor, SuffixBlock};
    use iroha_allocation::AllocationBudget;
    use iroha_config::{base::WithOrigin, kura::FsyncMode, parameters::defaults::kura as defaults};

    struct Journal {
        archive: ArchiveFixture,
        pins: TairaEncodingBoundaryV1,
        kura: Arc<Kura>,
        hashes: Vec<HashOf<BlockHeader>>,
        frames: Vec<Vec<u8>>,
        current: Vec<SignedBlock>,
    }

    /// An author whose blocks no other test registers.
    fn author(archive: &ArchiveFixture, last_height: u64) -> SuffixAuthor {
        let keys = crate::sumeragi::test_chain::fixture_keys();
        SuffixAuthor::after(archive.anchor(), keys, last_height)
    }

    fn journal() -> Journal {
        let archive = ArchiveFixture::new();
        let blocks = author(&archive, 1_000).extend(2);
        journal_of(archive, &blocks, |_| {})
    }

    fn journal_of(
        archive: ArchiveFixture,
        blocks: &[SuffixBlock],
        change: impl FnOnce(&mut TairaEncodingBoundaryV1),
    ) -> Journal {
        let mut pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
        change(&mut pins);
        let frames = archive.frames();
        let hashes = (1..=pins.last_archived)
            .map(|height| archive.proof(height).block_header.hash())
            .chain(blocks.iter().map(|block| block.block.hash()))
            .collect::<Vec<_>>();
        let kura = configured_kura(
            archive.open(&pins).unwrap(),
            &hashes,
            &frames,
            Startup::Unaudited,
        );
        let current = blocks
            .iter()
            .map(|block| block.block.clone())
            .collect::<Vec<_>>();
        store_adopted_journal(&kura, &hashes, &frames, &current);
        Journal {
            archive,
            pins,
            kura,
            hashes,
            frames,
            current,
        }
    }

    impl Journal {
        fn audit(&self) -> Result<()> {
            let mut store = self.kura.block_store.lock();
            store.taira_history.clone_from(&self.kura.taira_history);
            Kura::init_canonical_chain(&mut store, self.hashes.len()).map(drop)
        }

        fn admitted(&self) -> bool {
            let history = self.kura.taira_history.as_ref().unwrap();
            history.audited.get().is_some()
        }

        /// Height at which the production strict audit refuses this journal.
        fn refused_at(&self) -> u64 {
            let error = self.audit().unwrap_err();
            assert!(!self.admitted(), "a refused audit admits no archive");
            let Error::CanonicalBlockWireMismatch { height } = error else {
                panic!("unexpected audit refusal: {error:?}");
            };
            height
        }
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_strict_audit_admits_a_plus_1_only_for_a_committee_that_a_test_selected() {
        let selected = journal();
        selected.audit().unwrap();
        assert!(selected.admitted());
        // The same block shape signed by the same keys, with no selection: the audit then knows
        // only the real committee. Every archived height passes and A+1 does not.
        let archive = ArchiveFixture::new();
        let blocks = author(&archive, 1_001).extend_unauthorized(2);
        assert_eq!(journal_of(archive, &blocks, |_| {}).refused_at(), 4);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn a_selected_test_committee_relaxes_no_other_check_of_a_plus_1() {
        // The parent link names another result of A.
        let archive = ArchiveFixture::new();
        let mut forged = author(&archive, 1_002);
        forged.forge_parent_result();
        let blocks = forged.extend(2);
        assert_eq!(journal_of(archive, &blocks, |_| {}).refused_at(), 4);
        // The commissioned result of A+1 differs, and then the archived result of A.
        let changes: [(u64, fn(&mut TairaEncodingBoundaryV1)); 2] = [
            (4, |pins| pins.current_result[0] ^= 1),
            (3, |pins| pins.archived_result[0] ^= 1),
        ];
        for (height, change) in changes {
            let archive = ArchiveFixture::new();
            let blocks = author(&archive, 1_000).extend(2);
            assert_eq!(journal_of(archive, &blocks, change).refused_at(), height);
        }
        // The pins name another first current block, so the audit does not start.
        let archive = ArchiveFixture::new();
        let blocks = author(&archive, 1_000).extend(2);
        let other = journal_of(archive, &blocks, |pins| {
            pins.current_block = HashOf::from_untyped_unchecked(Hash::new(b"another block"));
        });
        assert!(matches!(other.audit(), Err(Error::IO(..))));
        assert!(!other.admitted());
        // The keys are the selected ones, but A+1 certifies an epoch that A did not schedule.
        let archive = ArchiveFixture::new();
        let blocks = author(&archive, 1_003).extend_unauthorized(2);
        author(&archive, 1_004).authorize(3, &blocks[0]);
        assert_eq!(journal_of(archive, &blocks, |_| {}).refused_at(), 4);
        // One signature of the quorum was not made by its member.
        let archive = ArchiveFixture::new();
        let mut forged = author(&archive, 1_005);
        forged.forge_signature();
        let blocks = forged.extend(2);
        assert_eq!(journal_of(archive, &blocks, |_| {}).refused_at(), 4);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn an_adopted_store_starts_from_disk_in_strict_mode() {
        let journal = journal();
        let home = tempfile::tempdir().unwrap();
        let config = Config {
            init_mode: InitMode::Strict,
            store_dir: WithOrigin::inline(home.path().into()),
            max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::FSYNC_INTERVAL,
            native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
            membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
        };
        let catalog = LaneCatalog::default();
        let lanes = LaneConfig::from_catalog(&catalog);
        let (stopped, _) =
            Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog).unwrap();
        store_adopted_journal(&stopped, &journal.hashes, &journal.frames, &journal.current);
        drop(stopped);
        // Without its archive the same store does not open.
        assert!(Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog).is_err());
        let start = |archive| Kura::new_with_taira_history(&config, &lanes, &catalog, archive);
        let (kura, count) = start(journal.archive.open(&journal.pins).unwrap()).unwrap();
        assert_eq!(count.0, journal.hashes.len());
        assert!(kura.taira_archived_parent().is_none());
        kura.set_upgrade_checkpoint(&journal.archive.checkpoint())
            .unwrap();
        assert_eq!(kura.taira_archived_parent().unwrap().height(), 3);
        let budget = AllocationBudget::new(64 * 1024 * 1024);
        for height in 1..=3 {
            let (frame, proof) = kura.taira_audited_slot(height, &budget).unwrap();
            let index = usize::try_from(height).unwrap() - 1;
            assert_eq!(frame.as_slice(), journal.frames[index]);
            assert_eq!(&proof, journal.archive.proof(height));
        }
        assert!(kura.taira_audited_slot(4, &budget).is_err());
        drop(kura);
        // The record of audited proofs is not kept across a restart: a proof changed while the
        // node was stopped is refused by the next audit.
        let archive = journal.archive.open(&journal.pins).unwrap();
        journal
            .archive
            .staged()
            .write_atomic("2.norito", b"invalid", PublishMode::Replace)
            .unwrap();
        assert!(matches!(
            start(archive),
            Err(Error::CanonicalBlockWireMismatch { height: 2 })
        ));
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_strict_audit_refuses_each_damaged_archived_height_where_it_occurs() {
        let replace = |journal: &Journal, height: u64, bytes: &[u8]| {
            journal
                .archive
                .staged()
                .write_atomic(&format!("{height}.norito"), bytes, PublishMode::Replace)
                .unwrap();
        };
        for height in 1..=3 {
            // Unreadable staged proof.
            let changed = journal();
            replace(&changed, height, b"invalid");
            assert_eq!(changed.refused_at(), height);
            // A valid proof of another height.
            let changed = journal();
            let other = norito::encode_canonical(changed.archive.proof(height % 3 + 1)).unwrap();
            replace(&changed, height, &other);
            assert_eq!(changed.refused_at(), height);
            // Missing staged proof.
            let changed = journal();
            let name = format!("{height}.norito");
            assert!(changed.archive.staged().remove_private(&name).unwrap());
            assert_eq!(changed.refused_at(), height);
            // Changed durable frame under an intact staged proof.
            let changed = journal();
            let index = usize::try_from(height).unwrap();
            let mut wire = changed.frames[index - 1].clone();
            *wire.last_mut().unwrap() ^= 1;
            damage_archived_frame(&changed.kura, &changed.frames, index, &wire);
            assert_eq!(changed.refused_at(), height);
        }
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_audit_record_refuses_what_the_history_walk_refuses_with_the_same_error() {
        let archive = ArchiveFixture::new();
        let walk = archive.origin().clone().into_history();
        // A gap, a repeated genesis and a changed proof.
        let mut changed = archive.proof(2).clone();
        changed.committee.swap(0, 1);
        for proof in [archive.proof(3), archive.proof(1), &changed] {
            let original = proof_failure(
                proof.height(),
                walk.clone().advance(proof).map(drop).unwrap_err(),
            );
            let mut record = AuditRecord::default();
            record.retain(archive.proof(1)).unwrap();
            let recorded = record.advance(&mut walk.clone(), proof).unwrap_err();
            assert_eq!(format!("{recorded:?}"), format!("{original:?}"));
        }
        // The record itself holds one digest per contiguous height.
        let mut record = AuditRecord::default();
        assert!(record.retain(archive.proof(2)).is_err());
        record.retain(archive.proof(1)).unwrap();
        assert!(record.retain(archive.proof(1)).is_err());
        assert!(record.retain(archive.proof(3)).is_err());
        record.advance(&mut walk.clone(), archive.proof(2)).unwrap();
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn an_archived_header_with_a_data_availability_commitment_ends_the_audit() {
        // No test can sign a changed archived header, so the walk would refuse it first. This
        // calls the step that every height passes after the walk has verified it.
        let archive = ArchiveFixture::new();
        let changes: [fn(&mut BlockHeader); 2] = [
            |header| {
                header.set_da_commitments_hash(Some(HashOf::from_untyped_unchecked(Hash::new(
                    b"commitments",
                ))));
            },
            |header| {
                header.set_da_pin_intents_hash(Some(HashOf::from_untyped_unchecked(Hash::new(
                    b"pins",
                ))));
            },
        ];
        for change in changes {
            let mut record = AuditRecord::default();
            let mut proof = archive.proof(1).clone();
            change(&mut proof.block_header);
            let error = record.retain(&proof).unwrap_err();
            assert!(
                matches!(&error, Error::IO(reason, _)
                    if reason.kind() == ErrorKind::Unsupported
                        && reason.to_string().contains("archived Taira height 1 commits to")),
                "unexpected audit refusal: {error:?}"
            );
            // The refused height is not recorded.
            record.retain(archive.proof(1)).unwrap();
        }
    }
}
