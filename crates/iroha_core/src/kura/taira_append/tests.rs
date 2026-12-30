//! Steps 1, 1b and 2 on a stopped store. Heights 1 to 3 are the public originals of the network,
//! so A is 3. A fixture committee signs A+1 and A+2.

use super::*;
use crate::{
    kura::{
        BlockCount, COUNT_FILE_NAME, Config, DATA_FILE_NAME, FAIL_COMMIT_MARKER_DIR_SYNCS,
        HASHES_FILE_NAME, INDEX_FILE_NAME, LaneConfig,
        taira_fixture::{ArchiveFixture, store_adopted_journal},
    },
    state::NativeExecutionProjectionV1,
    sumeragi::{
        certified_chain::taira_suffix_fixture::{SuffixAuthor, SuffixBlock},
        test_chain::fixture_keys,
    },
};
use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBuffer};
use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::defaults::kura as defaults,
};
use iroha_data_model::{
    block::consensus::{ExecKv, ExecWitness, SumeragiRootScope},
    nexus::LaneCatalog,
    sumeragi_finality::{
        CertifiedResultV1, FinalityError, FinalityValidator, NativeLaneStateProof,
        SUMERAGI_LANE_STATE_WITNESS_KEY, SumeragiLaneStateCommitment,
    },
    sumeragi_lanes::{SumeragiLaneSample, SumeragiLaneState},
};
use iroha_fs::OwnerDirectory;
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};
use tempfile::TempDir;

const ARCHIVED: u64 = 3;
const MARKER_TEMP: &str = "blocks.count.norito.tmp";
const CONTEXTS: &str = "native-contexts";
const CONTEXT_BYTES: NonZeroUsize = defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES;

type Files = BTreeMap<String, Vec<u8>>;

fn proof(block: &SignedBlock) -> SumeragiFinalityProof {
    let result = CertifiedResultV1::decode(
        block.commit_certificate().unwrap().result_preimage(),
        SumeragiRootScope::Global.into(),
    )
    .unwrap();
    let committee = result
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|member| FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect();
    SumeragiFinalityProof {
        block_header: block.header(),
        block_wire: block.encode_wire().unwrap(),
        committee,
    }
}

fn private_child(home: &TempDir, name: &str) -> PrivateDirectory {
    OwnerDirectory::open(home.path())
        .unwrap()
        .create_private_child(name)
        .unwrap()
}

fn budget() -> AllocationBudget {
    AllocationBudget::new(64 * 1024 * 1024)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Facts of operation 4 for these two blocks. All other values are only examples.
pub(crate) fn evidence(facts: TairaCutFacts) -> TairaMigrationEvidenceV1 {
    TairaMigrationEvidenceV1 {
        source_snapshot: [1; 32],
        published_source: [2; 32],
        monetary_rows: [3; 32],
        external_index: [4; 32],
        external_receipts: [5; 32],
        all_index: [6; 32],
        all_receipts: [7; 32],
        obligations: [8; 32],
        authorization: [9; 32],
        release: [10; 32],
        target_snapshot: [11; 32],
        published_target: [12; 32],
        target_context: [27; 32],
        successor_block: facts.second,
        successor_result: facts.second_result,
        reservations_count: 87,
        reservations_sha256: [26; 32],
    }
}

/// What the fixture committee certifies for one block: no lane, and one write that says so.
fn projection(context: &CertifiedContext) -> NativeExecutionProjectionV1 {
    projection_of(context, SumeragiLaneState::default())
}

fn projection_of(
    context: &CertifiedContext,
    lanes: SumeragiLaneState,
) -> NativeExecutionProjectionV1 {
    let commitment =
        SumeragiLaneStateCommitment::from_state(context.network, context.height, &lanes).unwrap();
    NativeExecutionProjectionV1 {
        carrier_height: context.height,
        carrier_hash: context.block,
        lanes,
        ordinary_writes: vec![ExecKv {
            key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
            value: norito::encode_canonical(&commitment).unwrap(),
        }],
        casting_bindings: Vec::new(),
        sccp_delta: Vec::new(),
    }
}

fn encode(record: &NativeExecutionProjectionV1) -> Vec<u8> {
    norito::encode_canonical(record).unwrap()
}

/// The root that a block certifies for the ordinary writes of this record.
fn writes_root(record: &NativeExecutionProjectionV1) -> Hash {
    let witness = ExecWitness {
        writes: record.ordinary_writes.clone(),
        ..ExecWitness::default()
    };
    NativeLaneStateProof::from_witness(&witness, &budget())
        .unwrap()
        .computed_root()
        .unwrap()
}

/// The record of A+1 as the run hands it over.
pub(crate) fn first_record(cut: &VerifiedTairaCut) -> Vec<u8> {
    encode(&projection(&cut.first_context))
}

/// Put A+1's checked record into the store of an open fixture Kura.
pub(crate) fn store_first_record(kura: &Kura, cut: &VerifiedTairaCut) -> TairaCutStep {
    let root = OwnerDirectory::open(kura.store_root()).unwrap();
    if root
        .open_private_child_optional(CONTEXTS)
        .unwrap()
        .is_none()
    {
        root.create_private_child(CONTEXTS).unwrap();
    }
    cut.first_context
        .store(
            &kura.store_root(),
            &first_record(cut),
            kura.native_context_archive_max_bytes(),
            &budget(),
        )
        .unwrap()
}

/// The certified blocks of one run, and the private folder with the proofs of A+1 and A+2.
pub(crate) struct Run {
    blocks: Vec<SuffixBlock>,
    current: PrivateDirectory,
    _home: TempDir,
}

impl Run {
    fn new(seat: &Seat, last_height: u64) -> Self {
        seat.export.run(last_height)
    }

    pub(crate) fn of(blocks: Vec<SuffixBlock>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let current = private_child(&home, "current");
        for entry in &blocks[..2] {
            let proof = proof(&entry.block);
            current
                .write_atomic(
                    format!("{}.norito", proof.height()),
                    &norito::encode_canonical(&proof).unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
        }
        Self {
            blocks,
            current,
            _home: home,
        }
    }

    fn facts(&self) -> TairaCutFacts {
        TairaCutFacts {
            first: self.blocks[0].block.hash(),
            first_result: self.blocks[0].result.0,
            second: self.blocks[1].block.hash(),
            second_result: self.blocks[1].result.0,
        }
    }

    /// The evidence of operation 4 for this run. It names the record of its A+1.
    fn evidence(&self, network: NetworkId) -> TairaMigrationEvidenceV1 {
        let facts = self.facts();
        let first = CertifiedContext {
            network,
            height: ARCHIVED + 1,
            block: facts.first,
            // The record does not hold the root.
            writes: Hash::new([]),
        };
        TairaMigrationEvidenceV1 {
            target_context: sha256(&encode(&projection(&first))),
            ..evidence(facts)
        }
    }
}

/// A seat's `pq-finality` folder with the original proofs and without a boundary file.
pub(crate) struct Export {
    archive: ArchiveFixture,
    root: PrivateDirectory,
    staged: PrivateDirectory,
    _home: TempDir,
}

impl Export {
    pub(crate) fn new() -> Self {
        let archive = ArchiveFixture::new();
        let home = tempfile::tempdir().unwrap();
        let root = private_child(&home, "pq-finality");
        let staged = root.create_child(STAGED_HISTORY).unwrap();
        for height in 1..=ARCHIVED {
            staged
                .write_atomic(
                    format!("{height}.norito"),
                    &norito::encode_canonical(archive.proof(height)).unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
        }
        Self {
            archive,
            root,
            staged,
            _home: home,
        }
    }

    /// Each `last_height` ends another first epoch, so it gives other blocks.
    fn author(&self, last_height: u64) -> SuffixAuthor {
        SuffixAuthor::after(self.archive.anchor(), fixture_keys(), last_height)
    }

    /// Two certified blocks after A.
    pub(crate) fn run(&self, last_height: u64) -> Run {
        Run::of(self.author(last_height).extend(2))
    }

    fn archived(&self) -> TairaArchiveInputs<'_> {
        TairaArchiveInputs {
            network: self.archive.anchor().network_id(),
            chain: TAIRA_CHAIN_ID_V1,
            authority: self.archive.origin().authority(),
            checkpoint: self.archive.checkpoint(),
            last_archived: ARCHIVED,
            archive: &self.root,
        }
    }

    fn inputs<'a>(&'a self, run: &'a Run) -> TairaCutInputs<'a> {
        let archived = self.archived();
        TairaCutInputs {
            archived,
            current: &run.current,
            evidence: run.evidence(archived.network),
            certificate: &[],
        }
    }

    pub(crate) fn verify(&self, run: &Run) -> Result<VerifiedTairaCut> {
        VerifiedTairaCut::verify_with_facts_for_tests(&self.inputs(run), run.facts())
    }
}

/// One stopped seat: its own store, which ends at A, and its `pq-finality` folder.
struct Seat {
    export: Export,
    store: TempDir,
}

impl Seat {
    fn new() -> Self {
        let seat = Self {
            export: Export::new(),
            store: tempfile::tempdir().unwrap(),
        };
        let catalog = LaneCatalog::default();
        let lanes = LaneConfig::from_catalog(&catalog);
        let (stopped, _) =
            Kura::new_with_configured_lane_catalog(&seat.config(), &lanes, &catalog).unwrap();
        let archive = &seat.export.archive;
        let hashes = (1..=ARCHIVED)
            .map(|height| archive.proof(height).block_header.hash())
            .collect::<Vec<_>>();
        store_adopted_journal(&stopped, &hashes, &archive.frames(), &[]);
        drop(stopped);
        private_child(&seat.store, CONTEXTS);
        seat
    }

    fn config(&self) -> Config {
        Config {
            init_mode: InitMode::Strict,
            store_dir: WithOrigin::inline(self.store.path().into()),
            max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::FSYNC_INTERVAL,
            native_context_archive_max_bytes: CONTEXT_BYTES,
            history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
            membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
        }
    }

    fn cut(&self, run: &Run) -> VerifiedTairaCut {
        self.export.verify(run).unwrap()
    }

    fn append(&self, cut: &VerifiedTairaCut) -> Result<TairaCutStep> {
        append_cut_blocks(self.store.path(), cut)
    }

    fn write_context(&self, cut: &VerifiedTairaCut, record: &[u8]) -> Result<TairaCutStep> {
        write_cut_context(self.store.path(), cut, record, CONTEXT_BYTES, &budget())
    }

    /// Steps 1 and 1b.
    fn complete(&self, cut: &VerifiedTairaCut) {
        self.append(cut).unwrap();
        self.write_context(cut, &first_record(cut)).unwrap();
    }

    fn write_boundary(&self, cut: &VerifiedTairaCut) -> Result<TairaCutStep> {
        write_cut_boundary(self.store.path(), cut, CONTEXT_BYTES, &budget())
    }

    fn check_contexts(&self, inputs: &TairaArchiveInputs<'_>) -> Result<()> {
        check_archived_contexts(self.store.path(), inputs, CONTEXT_BYTES, &budget())
    }

    /// Every file of the folder with the native-context records.
    fn contexts(&self) -> Files {
        read_files(&self.store.path().join(CONTEXTS))
    }

    fn tail(&self, cut: &VerifiedTairaCut) -> Result<TairaStoreTail> {
        read_store_tail(self.store.path(), cut)
    }

    /// Open the commissioned archive exactly as a node does.
    fn commissioned(&self) -> Result<TairaArchiveV1, String> {
        let archive = &self.export.archive;
        TairaArchiveV1::open(
            archive.anchor().network_id(),
            TAIRA_CHAIN_ID_V1,
            archive.origin().authority(),
            archive.checkpoint(),
            &self.export.root,
        )
    }

    /// The strict start of a node, up to the store. It audits every height.
    fn start(&self) -> Result<(Arc<Kura>, BlockCount), String> {
        let catalog = LaneCatalog::default();
        let lanes = LaneConfig::from_catalog(&catalog);
        Kura::new_with_taira_history(&self.config(), &lanes, &catalog, self.commissioned()?)
            .map_err(|error| error.to_string())
    }

    fn refused_start(&self) -> String {
        self.start().err().expect("the start must be refused")
    }

    fn files(&self) -> Files {
        read_files(&Kura::canonical_storage_path(self.store.path()))
    }

    /// Put the block files into an exact state, as a crash left them.
    fn restore(&self, files: &Files) {
        let directory = Kura::canonical_storage_path(self.store.path());
        for name in self
            .files()
            .keys()
            .filter(|name| !files.contains_key(*name))
        {
            std::fs::remove_file(directory.join(name)).unwrap();
        }
        for (name, bytes) in files {
            std::fs::write(directory.join(name), bytes).unwrap();
        }
    }

    /// Add blocks with the plain block writer, which checks nothing.
    fn append_unchecked(&self, blocks: &[&SignedBlock]) {
        BlockStore::new(Kura::canonical_storage_path(self.store.path()))
            .append_block_batch_at(ARCHIVED, blocks, 0, None)
            .unwrap();
    }

    /// The append and the boundary are both refused for the same reason and change nothing.
    fn refused_unchanged(&self, cut: &VerifiedTairaCut) -> TairaAppendError {
        let before = self.files();
        let refusal = self.append(cut).unwrap_err();
        let boundary = self.write_boundary(cut).unwrap_err();
        assert!(
            !matches!(boundary, TairaAppendError::Context { .. }),
            "the blocks are the reason, not the record: {boundary}"
        );
        assert_eq!(self.files(), before, "a refused step changes no block file");
        assert!(self.commissioned().is_err(), "no boundary file was written");
        refusal
    }
}

fn read_files(directory: &Path) -> Files {
    std::fs::read_dir(directory)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

/// Every state that a crash of the append can leave, in the order of the writes: the block
/// data, the hashes, the index, the temporary marker, and the renamed marker. A longer file can
/// also hold zeros where its bytes did not arrive.
fn crash_states(before: &Files, after: &Files) -> Vec<(String, Files)> {
    let mut states = Vec::new();
    let mut disk = before.clone();
    for name in [DATA_FILE_NAME, HASHES_FILE_NAME, INDEX_FILE_NAME] {
        let whole = &after[name];
        let start = before[name].len();
        assert!(start < whole.len() && whole.starts_with(&before[name]));
        for written in [
            start,
            start + 1,
            usize::midpoint(start, whole.len()),
            whole.len() - 1,
            whole.len(),
        ] {
            let mut partial = whole[..written].to_vec();
            disk.insert(name.to_owned(), partial.clone());
            states.push((format!("{name} with {written} bytes"), disk.clone()));
            partial.resize(whole.len(), 0);
            disk.insert(name.to_owned(), partial);
            states.push((format!("{name} with zeros after {written}"), disk.clone()));
        }
        assert_eq!(&disk[name], whole);
    }
    // Without a power supply the files can reach the disk in another order.
    for missing in [DATA_FILE_NAME, HASHES_FILE_NAME, INDEX_FILE_NAME] {
        let mut late = disk.clone();
        late.insert(missing.to_owned(), before[missing].clone());
        states.push((format!("{missing} not written yet"), late));
    }
    let marker = &after[COUNT_FILE_NAME];
    for written in [0, 1, marker.len() - 1, marker.len()] {
        let mut temporary = disk.clone();
        temporary.insert(MARKER_TEMP.to_owned(), marker[..written].to_vec());
        states.push((format!("temporary marker with {written} bytes"), temporary));
    }
    states
}

/// The strict opening of the block store, which is the first part of a start. It succeeds only
/// after steps 1 and 2, and at each earlier point it is refused for the reason that the migration
/// notes list. No State is read here. `snapshot::taira_cut_write` has the test that restores one.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn kura_opens_a_completed_store_in_strict_mode_and_refuses_a_store_at_a() {
    let seat = Seat::new();
    let run = Run::new(&seat, 7_001);
    let cut = seat.cut(&run);
    assert_eq!(seat.tail(&cut).unwrap(), TairaStoreTail::Archived);
    // Row 1: there is no boundary file.
    assert!(seat.refused_start().contains("Taira encoding pins"));
    // Row 3: another seat has the boundary file too early. Its store still ends at A.
    let early = Seat::new();
    early
        .export
        .root
        .write_atomic(
            ENCODING_PINS,
            &norito::encode_canonical(cut.boundary()).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    assert!(early.refused_start().contains("Taira journal differs"));
    // Also row 3: A+1 alone is not enough.
    early.append_unchecked(&[&run.blocks[0].block]);
    assert!(early.refused_start().contains("certified successor"));

    assert_eq!(seat.append(&cut).unwrap(), TairaCutStep::Written);
    assert_eq!(seat.tail(&cut).unwrap(), TairaStoreTail::Complete);
    assert!(seat.refused_start().contains("Taira encoding pins"));
    seat.write_context(&cut, &first_record(&cut)).unwrap();
    assert_eq!(seat.write_boundary(&cut).unwrap(), TairaCutStep::Written);
    assert_eq!(
        TairaArchiveV1::read_boundary(&seat.export.root).unwrap(),
        *cut.boundary()
    );

    let (kura, count) = seat.start().unwrap();
    assert_eq!(count.0, 5);
    kura.set_upgrade_checkpoint(&seat.export.archive.checkpoint())
        .unwrap();
    assert_eq!(kura.taira_archived_parent().unwrap().height(), ARCHIVED);
    assert_eq!(kura.taira_encoding_boundary(), Some(cut.boundary()));
    assert_eq!(kura.exact_replay_boundary().unwrap().hashes, cut.hashes());
    for (height, hash) in [(4, cut.facts().first), (5, cut.facts().second)] {
        let height = NonZeroUsize::new(height).unwrap();
        assert_eq!(kura.get_durable_block_hash(height), Some(hash));
    }
    drop(kura);
    // A started node leaves the two blocks as they are, and the steps still recognize them.
    assert_eq!(seat.append(&cut).unwrap(), TairaCutStep::AlreadyPresent);
}

/// `iroha3d_taira --check-storage` and the first half of `--check-replay` open the store
/// read-only and audit a copy of it with the commissioned archive.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_completed_store_passes_the_audited_copy_of_the_storage_check() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_002));
    let catalog = LaneCatalog::default();
    let lanes = LaneConfig::from_catalog(&catalog);
    seat.complete(&cut);
    seat.write_boundary(&cut).unwrap();
    let before = seat.files();
    let mut config = seat.config();
    config.init_mode = InitMode::Fast;
    let (source, _) = Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog).unwrap();
    let copy = crate::sumeragi::node::replay_check::copy_store_with_history(
        &source,
        &config,
        &lanes,
        &catalog,
        Some(seat.commissioned().unwrap()),
        &mut |_| {},
    )
    .unwrap();
    assert!(copy.taira_origin().is_some());
    // The audit copy must retain the original configured binding, even without a State.
    copy.bind_lane_storage_network(seat.export.archive.anchor().network_id())
        .unwrap();
    copy.verify_configured_primary_geometry_reference(
        lanes.primary(),
        crate::state::derive_static_lane_incarnations(&catalog)[&lanes.primary().lane_id],
        iroha_data_model::nexus::LaneLifecycleParameterV1::catalog_hash(&catalog),
    )
    .unwrap();
    let tip = NonZeroUsize::new(5).unwrap();
    assert_eq!(copy.exact_durable_blocks_count().unwrap(), 5);
    assert_eq!(copy.get_durable_block_hash(tip), Some(cut.facts().second));
    drop((copy, source));
    assert_eq!(seat.files(), before, "the check changes no block file");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_repeated_append_completes_every_interrupted_one_with_the_same_bytes() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_003));
    let before = seat.files();
    assert_eq!(seat.append(&cut).unwrap(), TairaCutStep::Written);
    let after = seat.files();
    assert!(!after.contains_key(MARKER_TEMP));
    let states = crash_states(&before, &after);
    assert!(states.len() > 30);
    for (name, state) in states {
        seat.restore(&state);
        // Until the marker is renamed the store still ends at A for every reader.
        assert_eq!(seat.tail(&cut).unwrap(), TairaStoreTail::Archived, "{name}");
        assert_eq!(seat.files(), state, "{name}: reading changes nothing");
        assert!(
            matches!(
                seat.write_boundary(&cut),
                Err(TairaAppendError::Boundary(_))
            ),
            "{name}: the boundary file must wait"
        );
        assert_eq!(seat.append(&cut).unwrap(), TairaCutStep::Written, "{name}");
        assert_eq!(seat.files(), after, "{name}");
    }
    // The rename was the last write.
    assert_eq!(seat.append(&cut).unwrap(), TairaCutStep::AlreadyPresent);
    assert_eq!(seat.files(), after);
    seat.write_context(&cut, &first_record(&cut)).unwrap();
    assert_eq!(seat.write_boundary(&cut).unwrap(), TairaCutStep::Written);
    assert_eq!(seat.start().unwrap().1.0, 5);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_a_plus_1_or_a_plus_2_in_the_store_is_never_replaced() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_004), Run::new(&seat, 7_005));
    let cut = seat.cut(&ours);
    let at_a = seat.files();
    let [a1, a2, b1, b2] = [
        &ours.blocks[0].block,
        &ours.blocks[1].block,
        &other.blocks[0].block,
        &other.blocks[1].block,
    ];
    // Both blocks of another run, and then our A+1 with the A+2 of that run (T8).
    for (blocks, height) in [([b1, b2], 4), ([a1, b2], 5)] {
        seat.restore(&at_a);
        seat.append_unchecked(&blocks);
        assert!(matches!(
            seat.refused_unchanged(&cut),
            TairaAppendError::Block { height: found } if found == height
        ));
    }
    // Only A+1, and a third new block.
    let third = seat.export.author(7_004).extend(3).pop().unwrap().block;
    for (blocks, height) in [(vec![a1], 4), (vec![a1, a2, &third], 6)] {
        seat.restore(&at_a);
        seat.append_unchecked(&blocks);
        assert!(matches!(
            seat.refused_unchanged(&cut),
            TairaAppendError::Height { found, archived: ARCHIVED } if found == height
        ));
    }
    // The right hashes with one other byte in the frame of A+2.
    seat.restore(&at_a);
    seat.append(&cut).unwrap();
    let complete = seat.files();
    let mut changed = complete.clone();
    *changed.get_mut(DATA_FILE_NAME).unwrap().last_mut().unwrap() ^= 1;
    seat.restore(&changed);
    assert!(matches!(
        seat.refused_unchanged(&cut),
        TairaAppendError::Block { height: 5 }
    ));
    // Unknown bytes after the two blocks.
    let mut longer = complete;
    longer.get_mut(DATA_FILE_NAME).unwrap().push(0);
    seat.restore(&longer);
    assert!(matches!(
        seat.refused_unchanged(&cut),
        TairaAppendError::Store(_)
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn unpublished_bytes_of_another_block_after_a_are_refused() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_006), Run::new(&seat, 7_007));
    let cut = seat.cut(&ours);
    let at_a = seat.files();
    seat.append_unchecked(&[&other.blocks[0].block, &other.blocks[1].block]);
    let theirs = seat.files();
    for name in [DATA_FILE_NAME, HASHES_FILE_NAME] {
        let mut state = at_a.clone();
        state.insert(name.to_owned(), theirs[name].clone());
        seat.restore(&state);
        assert!(
            matches!(
                seat.refused_unchanged(&cut),
                TairaAppendError::Block { height: 4 }
            ),
            "{name}"
        );
    }
    // A journal that is shorter than the published blocks is not repaired either.
    let mut short = at_a.clone();
    short.get_mut(DATA_FILE_NAME).unwrap().pop();
    seat.restore(&short);
    assert!(matches!(
        seat.refused_unchanged(&cut),
        TairaAppendError::Store(_)
    ));
    // An unfinished rewrite belongs to the release that started it.
    let mut staged = at_a;
    let stage = BlockStore::new("").da_block_rewrite_stage_path();
    staged.insert(stage.to_str().unwrap().to_owned(), b"stage".to_vec());
    seat.restore(&staged);
    assert!(matches!(
        seat.refused_unchanged(&cut),
        TairaAppendError::Store(_)
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_store_with_a_changed_archived_frame_receives_no_block() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_008));
    let at_a = seat.files();
    let frames = seat.export.archive.frames();
    let mut end = 0;
    for (height, frame) in (1..).zip(&frames) {
        end += frame.len();
        let mut changed = at_a.clone();
        changed.get_mut(DATA_FILE_NAME).unwrap()[end - 1] ^= 1;
        seat.restore(&changed);
        let refusal = seat.refused_unchanged(&cut);
        assert!(
            matches!(refusal, TairaAppendError::Block { height: found } if found == height),
            "{height}: {refusal}"
        );
    }
    // Step 2 compares the archive again: a frame can be damaged after step 1.
    seat.restore(&at_a);
    seat.complete(&cut);
    let mut changed = seat.files();
    changed.get_mut(DATA_FILE_NAME).unwrap()[frames[0].len() + frames[1].len() - 1] ^= 1;
    seat.restore(&changed);
    assert!(matches!(
        seat.write_boundary(&cut),
        Err(TairaAppendError::Block { height: 2 })
    ));
    assert!(seat.commissioned().is_err(), "no boundary file was written");
    // A staged proof that changed after the verification is noticed as well.
    seat.restore(&at_a);
    let other = norito::encode_canonical(seat.export.archive.proof(3)).unwrap();
    seat.export
        .staged
        .write_atomic("2.norito", &other, PublishMode::Replace)
        .unwrap();
    assert!(matches!(
        seat.refused_unchanged(&cut),
        TairaAppendError::History { height: 2, .. }
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_the_two_signed_blocks_are_accepted() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_009), Run::new(&seat, 7_010));
    let inputs = seat.export.inputs(&ours);
    let refused = |signed| {
        let result = VerifiedTairaCut::verify_with_facts_for_tests(&inputs, signed);
        let TairaAppendError::Facts { height } = result.unwrap_err() else {
            panic!("the block is certified, only the signed facts differ");
        };
        height
    };
    let (own, foreign) = (ours.facts(), other.facts());
    // Another certified A+1, and the A+2 of another run (T8). Each value counts on its own.
    assert_eq!(refused(foreign), 4);
    let mut signed = own;
    signed.first = foreign.first;
    assert_eq!(refused(signed), 4);
    signed = own;
    signed.first_result[0] ^= 1;
    assert_eq!(refused(signed), 4);
    signed = own;
    signed.second = foreign.second;
    assert_eq!(refused(signed), 5);
    signed = own;
    signed.second_result[0] ^= 1;
    assert_eq!(refused(signed), 5);
}

/// The release path up to the certificate. The last refusal comes from the walk with the real
/// committee, which did not sign the fixture blocks, so this test never reads a signature. The
/// checks of the certificate bytes are tested in the data model. No test covers the success of
/// `VerifiedTairaCut::verify`, because no test has the keys of the real committee.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_release_path_needs_the_installed_facts_and_the_real_committee() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_019), Run::new(&seat, 7_020));
    let mut inputs = seat.export.inputs(&ours);
    inputs.certificate = b"unverified";
    // The A+2 of another run is named as such, before any file is read.
    let evidence = inputs.evidence;
    inputs.evidence.successor_block = other.facts().second;
    assert!(matches!(
        VerifiedTairaCut::verify(&inputs),
        Err(TairaAppendError::Facts { height: 5 })
    ));
    inputs.evidence = evidence;
    let refused = |name: &str| {
        let refusal = VerifiedTairaCut::verify(&inputs).unwrap_err();
        assert!(
            matches!(&refusal, TairaAppendError::Input(reason) if reason.starts_with(name)),
            "{name}: {refusal}"
        );
    };
    let install = |name: &str, bytes: &[u8]| {
        seat.export
            .root
            .write_atomic(name, bytes, PublishMode::Replace)
            .unwrap();
    };
    // Both files must be installed on this seat with the verified content.
    refused(EVIDENCE.0);
    install(EVIDENCE.0, b"other");
    refused(EVIDENCE.0);
    install(EVIDENCE.0, &norito::encode_canonical(&evidence).unwrap());
    refused(CERTIFICATE.0);
    install(CERTIFICATE.0, b"other");
    refused(CERTIFICATE.0);
    install(CERTIFICATE.0, inputs.certificate);
    let refusal = VerifiedTairaCut::verify(&inputs).unwrap_err();
    assert!(
        matches!(
            refusal,
            TairaAppendError::Certificate(MigrationError::Successor)
        ),
        "{refusal}"
    );
}

#[test]
fn a_local_shortage_is_not_reported_as_a_wrong_block() {
    let shortage = AllocationRefusal::ExceedsLimit {
        requested_bytes: 2,
        limit_bytes: 1,
    };
    assert!(matches!(
        finality(7)(FinalityReadError::ScratchLimit(shortage)),
        TairaAppendError::Local { height: 7, .. }
    ));
    assert!(matches!(
        finality(7)(FinalityReadError::Invalid(FinalityError("wrong".into()))),
        TairaAppendError::History { height: 7, .. }
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn blocks_that_the_walk_does_not_certify_are_refused() {
    let seat = Seat::new();
    let refused = |run: &Run| {
        let TairaAppendError::History { height, .. } = seat.export.verify(run).unwrap_err() else {
            panic!("the walk must refuse these blocks");
        };
        height
    };
    // Our A+1 followed by the A+2 of another run.
    let ours = seat.export.author(7_011).extend(2);
    let other = seat.export.author(7_012).extend(2);
    let mixed = vec![ours[0].clone(), other[1].clone()];
    assert_eq!(refused(&Run::of(mixed)), 5);
    // The same kind of blocks, but no test committee was selected for this A+1. Only the real
    // committee counts then, and it did not sign them.
    assert_eq!(
        refused(&Run::of(seat.export.author(7_013).extend_unauthorized(2))),
        4
    );
    // One signature of the quorum was not made by its member.
    let mut forged = seat.export.author(7_014);
    forged.forge_signature();
    assert_eq!(refused(&Run::of(forged.extend(2))), 4);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_incomplete_or_foreign_input_is_refused() {
    let seat = Seat::new();
    let run = Run::new(&seat, 7_015);
    let verify = |inputs: &TairaCutInputs<'_>| {
        VerifiedTairaCut::verify_with_facts_for_tests(inputs, run.facts()).unwrap_err()
    };
    let refused = |inputs: &TairaCutInputs<'_>, reason: &str| {
        let refusal = verify(inputs);
        assert!(
            matches!(&refusal, TairaAppendError::Input(found) if found.contains(reason)),
            "{reason}: {refusal}"
        );
    };
    let changes: [(fn(&mut TairaCutInputs<'_>), &str); 5] = [
        (
            |inputs| inputs.archived.chain = "another chain",
            "another network",
        ),
        (
            |inputs| {
                inputs.archived.network =
                    NetworkId::from_genesis_hash(inputs.evidence.successor_block);
            },
            "another network",
        ),
        (
            |inputs| inputs.archived.checkpoint.height = 1,
            "checkpoint is not below the cut",
        ),
        (
            |inputs| inputs.archived.checkpoint.height = inputs.archived.last_archived,
            "checkpoint is not below the cut",
        ),
        (
            |inputs| inputs.archived.last_archived = u64::MAX,
            "invalid last archived height",
        ),
    ];
    for (change, reason) in changes {
        let mut inputs = seat.export.inputs(&run);
        change(&mut inputs);
        refused(&inputs, reason);
    }
    // The folder of the old decisions, and a folder without A+1.
    let mut inputs = seat.export.inputs(&run);
    inputs.current = &seat.export.staged;
    refused(&inputs, "share one directory");
    inputs.current = &seat.export.root;
    assert!(matches!(
        verify(&inputs),
        TairaAppendError::History { height: 4, .. }
    ));
    let key = iroha_crypto::KeyPair::from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519);
    let mut inputs = seat.export.inputs(&run);
    inputs.archived.authority = key.public_key();
    refused(&inputs, "genesis differs");
    let mut inputs = seat.export.inputs(&run);
    inputs.archived.checkpoint.block_hash = run.facts().first;
    assert!(matches!(
        verify(&inputs),
        TairaAppendError::History { height: 2, .. }
    ));
    // The marker of an unfinished export, in either folder.
    for directory in [&seat.export.staged, &run.current] {
        directory
            .write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
            .unwrap();
        refused(&seat.export.inputs(&run), "is incomplete");
        assert!(directory.remove_private("INCOMPLETE").unwrap());
    }
    seat.export.verify(&run).unwrap();
    // A missing original proof.
    assert!(seat.export.staged.remove_private("2.norito").unwrap());
    assert!(matches!(
        verify(&seat.export.inputs(&run)),
        TairaAppendError::History { height: 2, .. }
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_boundary_file_waits_for_both_blocks_and_the_record_and_is_never_replaced() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_016), Run::new(&seat, 7_017));
    let cut = seat.cut(&ours);
    let write = || seat.write_boundary(&cut);
    let read = || seat.export.root.read_optional(ENCODING_PINS, 1024).unwrap();
    assert!(matches!(
        write().unwrap_err(),
        TairaAppendError::Boundary(_)
    ));
    assert!(read().is_none());
    seat.append(&cut).unwrap();
    // After this file the run cannot make the record again, so a caller cannot skip step 1b.
    let refusal = write().unwrap_err();
    assert!(
        matches!(&refusal, TairaAppendError::Context { height: 4, reason }
            if reason.contains("missing")),
        "{refusal}"
    );
    assert!(read().is_none());
    seat.write_context(&cut, &first_record(&cut)).unwrap();
    assert_eq!(write().unwrap(), TairaCutStep::Written);
    let written = read().unwrap();
    assert_eq!(write().unwrap(), TairaCutStep::AlreadyPresent);
    assert_eq!(read().unwrap().as_slice(), written.as_slice());
    // The boundary of another run, and a damaged file.
    let foreign = norito::encode_canonical(seat.cut(&other).boundary()).unwrap();
    for bytes in [foreign.as_slice(), &written[..written.len() - 1]] {
        seat.export
            .root
            .write_atomic(ENCODING_PINS, bytes, PublishMode::Replace)
            .unwrap();
        assert!(matches!(
            write().unwrap_err(),
            TairaAppendError::Boundary(_)
        ));
        assert_eq!(read().unwrap().as_slice(), bytes);
    }
}

/// The rename of the commit marker can be visible and not yet durable. A boundary file that
/// reaches the disk first would, after a power loss, belong to a store that ends at A.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn nothing_follows_the_blocks_before_their_commit_marker_is_durable() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_021));
    seat.append(&cut).unwrap();
    let fail_next_sync = || FAIL_COMMIT_MARKER_DIR_SYNCS.with(|remaining| remaining.set(1));
    fail_next_sync();
    let refusal = seat.write_boundary(&cut).unwrap_err();
    assert!(matches!(refusal, TairaAppendError::Kura(_)), "{refusal}");
    assert!(seat.commissioned().is_err(), "no boundary file was written");
    fail_next_sync();
    let refusal = seat.write_context(&cut, &first_record(&cut)).unwrap_err();
    assert!(matches!(refusal, TairaAppendError::Kura(_)), "{refusal}");
    assert!(seat.contexts().is_empty());
    // Both steps pass when the sync does.
    seat.write_context(&cut, &first_record(&cut)).unwrap();
    assert_eq!(seat.write_boundary(&cut).unwrap(), TairaCutStep::Written);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_record_of_a_plus_1_is_written_once_and_never_replaced() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_022));
    let record = first_record(&cut);
    let refused = |bytes: &[u8]| {
        let before = seat.contexts();
        let refusal = seat.write_context(&cut, bytes).unwrap_err();
        assert!(
            matches!(refusal, TairaAppendError::Context { height: 4, .. }),
            "{refusal}"
        );
        assert_eq!(seat.contexts(), before);
    };
    // It waits for step 1.
    refused(&record);
    seat.append(&cut).unwrap();
    let blocks = seat.files();
    assert_eq!(
        seat.write_context(&cut, &record).unwrap(),
        TairaCutStep::Written
    );
    let name = format!("{:020}-{}.nrt", 4, hex::encode(cut.facts().first.as_ref()));
    let expected = Files::from([(name.clone(), record.clone())]);
    assert_eq!(seat.contexts(), expected);
    // Also after a crash that followed the rename.
    assert_eq!(
        seat.write_context(&cut, &record).unwrap(),
        TairaCutStep::AlreadyPresent
    );
    assert_eq!(seat.contexts(), expected);
    assert_eq!(seat.files(), blocks, "the step changes no block file");
    // Another content under the same name, readable or not.
    let mut other = projection(&cut.first_context);
    other.ordinary_writes[0].value.push(0);
    let folder = seat.store.path().join(CONTEXTS);
    for bytes in [
        encode(&other),
        record[..record.len() - 1].to_vec(),
        Vec::new(),
    ] {
        std::fs::write(folder.join(&name), bytes).unwrap();
        refused(&record);
    }
    // A store without the folder is not a seat's store.
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(matches!(
        seat.write_context(&cut, &record),
        Err(TairaAppendError::Context { height: 4, .. })
    ));
    assert!(!folder.exists());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_record_that_a_plus_1_did_not_certify_is_refused_before_anything_is_written() {
    let seat = Seat::new();
    let (ours, other) = (Run::new(&seat, 7_023), Run::new(&seat, 7_024));
    let mut cut = seat.cut(&ours);
    seat.append(&cut).unwrap();
    let changes: [fn(&mut NativeExecutionProjectionV1); 6] = [
        |record| record.carrier_height = 5,
        |record| record.lanes.incarnations = 1,
        |record| record.sccp_delta.push(1),
        |record| record.ordinary_writes.clear(),
        |record| record.ordinary_writes[0].value[0] ^= 1,
        |record| {
            record.ordinary_writes.push(ExecKv {
                key: b"another write".to_vec(),
                value: Vec::new(),
            });
        },
    ];
    let mut wrong = changes
        .into_iter()
        .map(|change| {
            let mut record = projection(&cut.first_context);
            change(&mut record);
            encode(&record)
        })
        .collect::<Vec<_>>();
    let record = first_record(&cut);
    // The A+1 of another run, damaged bytes, and no bytes.
    wrong.push(first_record(&seat.cut(&other)));
    wrong.push([record.as_slice(), &[0]].concat());
    wrong.push(record[..record.len() - 1].to_vec());
    wrong.push(Vec::new());
    for (index, bytes) in wrong.iter().enumerate() {
        // Signed by mistake. The certified result alone must refuse it.
        cut.record_sha256 = sha256(bytes);
        let refusal = seat.write_context(&cut, bytes).unwrap_err();
        assert!(
            matches!(refusal, TairaAppendError::Context { height: 4, .. }),
            "{index}: {refusal}"
        );
    }
    cut.record_sha256 = sha256(&record);
    let write = |maximum, budget: &AllocationBudget| {
        write_cut_context(seat.store.path(), &cut, &record, maximum, budget)
    };
    let small = NonZeroUsize::new(record.len() - 1).unwrap();
    assert!(matches!(
        write(small, &budget()),
        Err(TairaAppendError::Context { height: 4, .. })
    ));
    // Occupied memory says nothing about the record.
    let occupied = AllocationBudget::new(4_096);
    let held = ChargedBuffer::<u8>::new(4_090, &occupied).unwrap();
    assert!(matches!(
        write(CONTEXT_BYTES, &occupied),
        Err(TairaAppendError::Local { height: 4, .. })
    ));
    drop(held);
    assert!(seat.contexts().is_empty(), "nothing was written");
    seat.write_context(&cut, &record).unwrap();
}

/// The certified result fixes the last write of every key, and nothing else about the writes. So
/// seats could install different records, if the four validators did not sign the SHA-256 of one.
/// The fixture block certified a single write. This test replaces its certified root.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_the_signed_one_of_several_fitting_records_is_installed() {
    let seat = Seat::new();
    let mut cut = seat.cut(&Run::new(&seat, 7_026));
    seat.append(&cut).unwrap();
    let write = |key: &[u8], value| ExecKv {
        key: key.to_vec(),
        value: vec![value],
    };
    let mut signed = projection(&cut.first_context);
    signed
        .ordinary_writes
        .extend([write(b"a", 1), write(b"b", 2)]);
    cut.first_context.writes = writes_root(&signed);
    let mut exchanged = signed.clone();
    exchanged.ordinary_writes.swap(1, 2);
    let mut repeated = signed.clone();
    repeated.ordinary_writes.insert(1, write(b"a", 9));
    let signed = encode(&signed);
    cut.record_sha256 = sha256(&signed);
    let not_signed = |result: Result<()>| {
        let refusal = result.unwrap_err();
        assert!(
            matches!(&refusal, TairaAppendError::Context { height: 4, reason }
                if reason.contains("operation 4")),
            "{refusal}"
        );
    };
    let path = seat.store.path().join(CONTEXTS).join(format!(
        "{:020}-{}.nrt",
        4,
        hex::encode(cut.facts().first.as_ref())
    ));
    for other in [encode(&exchanged), encode(&repeated)] {
        cut.first_context.check(&other, &budget()).unwrap();
        not_signed(seat.write_context(&cut, &other).map(drop));
        assert!(seat.contexts().is_empty(), "nothing was written");
        // A store that already holds it gets no boundary file.
        std::fs::write(&path, &other).unwrap();
        not_signed(seat.write_boundary(&cut).map(drop));
        assert!(seat.commissioned().is_err(), "no boundary file was written");
        std::fs::remove_file(&path).unwrap();
    }
    seat.write_context(&cut, &signed).unwrap();
    assert_eq!(seat.write_boundary(&cut).unwrap(), TairaCutStep::Written);
    // Step 3 asks once more, through the opened store.
    let (kura, _) = seat.start().unwrap();
    cut.check_context(&kura, &budget()).unwrap();
    cut.record_sha256 = sha256(&encode(&exchanged));
    not_signed(cut.check_context(&kura, &budget()));
}

/// The real records of heights 1 to 3 are not public. The accepted records of this test are
/// synthetic, so it replaces the certified roots of these heights with theirs. There is no A+1
/// and no signature in this test, because the check needs neither.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_archived_record_must_be_the_one_that_its_block_certified() {
    let seat = Seat::new();
    let inputs = seat.export.archived();
    let mut contexts = ArchivedHistory::walk(&inputs).unwrap().contexts;
    let check = |contexts: &[CertifiedContext]| {
        context::check_records(seat.store.path(), contexts, CONTEXT_BYTES, &budget())
    };
    let refused = |result: Result<()>, expected: u64| {
        let refusal = result.unwrap_err();
        assert!(
            matches!(refusal, TairaAppendError::Context { height, .. } if height == expected),
            "{expected}: {refusal}"
        );
    };
    refused(seat.check_contexts(&inputs), 1);
    assert!(seat.contexts().is_empty());
    let folder = seat.store.path().join(CONTEXTS);
    let mut paths = Vec::new();
    for context in &contexts {
        let name = format!(
            "{:020}-{}.nrt",
            context.height,
            hex::encode(context.block.as_ref())
        );
        paths.push(folder.join(name));
        std::fs::write(paths.last().unwrap(), encode(&projection(context))).unwrap();
    }
    assert_eq!(paths.len(), 3);
    // All three are there, but the real blocks certified other writes.
    let before = seat.contexts();
    refused(seat.check_contexts(&inputs), 1);
    assert_eq!(seat.contexts(), before);
    for context in &mut contexts {
        context.writes = writes_root(&projection(context));
    }
    check(&contexts).unwrap();
    // Every height counts.
    for (height, path) in (1..).zip(&paths) {
        let record = std::fs::read(path).unwrap();
        std::fs::write(path, &record[1..]).unwrap();
        refused(check(&contexts), height);
        std::fs::remove_file(path).unwrap();
        refused(check(&contexts), height);
        std::fs::write(path, record).unwrap();
    }
    check(&contexts).unwrap();
    // The history itself is verified first. There is no original proof of height 4.
    let mut longer = inputs;
    longer.last_archived = 4;
    assert!(matches!(
        seat.check_contexts(&longer),
        Err(TairaAppendError::History { height: 4, .. })
    ));
}

/// A restore applies the lane rules of this release to the records of the old one. A record can
/// be certified and still break one of them, so the check names it before the cut.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_certified_lane_state_must_also_pass_the_rules_of_this_release() {
    let seat = Seat::new();
    let contexts = ArchivedHistory::walk(&seat.export.archived())
        .unwrap()
        .contexts;
    let check = |lanes| {
        let state = SumeragiLaneState {
            samples: vec![SumeragiLaneSample {
                height: 1,
                time_ms: 0,
                transactions: 0,
                lanes,
            }]
            .try_into()
            .unwrap(),
            ..SumeragiLaneState::default()
        };
        let record = projection_of(&contexts[1], state);
        let mut context = contexts[1];
        context.writes = writes_root(&record);
        context.check(&encode(&record), &budget())
    };
    check(1).unwrap();
    let refusal = check(0).unwrap_err();
    assert!(
        matches!(&refusal, TairaAppendError::Context { height: 2, reason }
            if reason.contains("lane state")),
        "{refusal}"
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_running_node_keeps_its_store() {
    let seat = Seat::new();
    let cut = seat.cut(&Run::new(&seat, 7_018));
    let before = seat.files();
    let running = Kura::acquire_store_root_lock(seat.store.path(), true).unwrap();
    for refusal in [
        seat.append(&cut).unwrap_err(),
        seat.write_context(&cut, &first_record(&cut)).unwrap_err(),
        seat.write_boundary(&cut).unwrap_err(),
        seat.tail(&cut).unwrap_err(),
        seat.check_contexts(&seat.export.archived()).unwrap_err(),
    ] {
        assert!(
            matches!(&refusal, TairaAppendError::Kura(original)
                if matches!(**original, crate::kura::Error::Locked(_))),
            "{refusal}"
        );
    }
    assert_eq!(seat.files(), before);
    drop(running);
    seat.append(&cut).unwrap();
}
