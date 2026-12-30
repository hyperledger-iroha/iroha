//! A private copy of the original Taira network that ends at A, for the tests of the cut.
//!
//! Heights 1 to 3 are the public originals: F is 2 and A is 3. They pass the production opening
//! of the cut and the steps of the strict audit. No test has the keys of the real committee, so
//! blocks after A are signed by a fixture committee, and no State executed them. The module sits
//! below the native execution tip, because only that module can install a tip directly.
//!
//! A cut for the rehearsal differs in two things. The fixture committee also signed A again, so
//! that seats with its keys can start there. And its World can execute a block: it is the World
//! of an ordinary signed test genesis. Its tables say nothing about the real network.
//!
//! TODO: delete this file with the feature after the adoption.

use super::{taira_cut_refusal_tests::install_anchor, *};
use crate::{
    governance::manifest::LaneManifestRegistry,
    kura::{
        TairaArchiveV1, TairaCutPinsV1,
        taira_fixture::{ArchiveFixture, Startup, configured_kura, store_adopted_journal},
    },
    runtime,
    sumeragi::{
        certified_chain::taira_suffix_fixture::{SuffixAuthor, SuffixBlock},
        finality::pq::archive::PqArchivedDecisionV1,
        schedule::{ConsensusSchedule, RetainedConsensusSchedule, ScheduledSlot},
        startup::apply_genesis,
        test_chain::{CertifiedTestChain, PreparedTestChainConfig, TestChainConfig, fixture_keys},
    },
};
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    account::{Account, AccountId, address::ChainDiscriminantGuard},
    asset::{AssetBalancePolicy, AssetDefinition},
    block::{BlockPayload, CommitCertificate, SignedBlock, consensus::SumeragiRootScope},
    isi::Register,
    parameter::{
        Parameter, SumeragiParameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters},
    },
    sumeragi_finality::{
        SumeragiFinalityProof,
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::{TairaHistoryV1, TairaSourceAnchorV1},
    },
    sumeragi_lanes::SumeragiLaneState,
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_primitives::numeric::NumericSpec;
use iroha_sumeragi::message::Qc;
use std::num::{NonZeroU64, NonZeroUsize};

/// Fixture epoch length. Every cut fixture uses the same one: the test committee is registered
/// under the hash of A, which all of them share.
const LAST_HEIGHT: u64 = 1_000;

/// The staged proofs of 1 to A without a boundary file, as the run at the cut receives them.
pub(crate) struct StagedArchive {
    _home: tempfile::TempDir,
    pub(crate) root: PrivateDirectory,
    pub(crate) staged: PrivateDirectory,
    pub(crate) authority: PublicKey,
}

impl StagedArchive {
    pub(crate) fn new(archive: &ArchiveFixture) -> Self {
        let copy = Self::empty(archive.origin().authority().clone());
        for height in 1..=archive.anchor().height() {
            copy.staged
                .write_atomic(
                    &format!("{height}.norito"),
                    &norito::encode_canonical(archive.proof(height)).unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
        }
        copy
    }

    /// No proof files. Only tests of failures before the first read use this directly.
    pub(crate) fn empty(authority: PublicKey) -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path())
            .unwrap()
            .create_private_child("pq-finality")
            .unwrap();
        let staged = root.create_child("taira-history").unwrap();
        Self {
            _home: home,
            root,
            staged,
            authority,
        }
    }

    /// Open the archive through the production entry point of the cut.
    ///
    /// The budget holds exactly one staged proof, so each height must refund its charge.
    pub(crate) fn open(&self, pins: &TairaCutPinsV1) -> Result<TairaArchiveV1, String> {
        let budget = AllocationBudget::new(PqArchivedDecisionV1::MAX_NATIVE_BYTES);
        TairaArchiveV1::open_at_cut(
            TAIRA_CHAIN_ID_V1,
            &self.authority,
            pins,
            &self.root,
            &budget,
        )
    }
}

/// The exact pins of the public originals for F and A.
pub(crate) fn cut_pins(archive: &ArchiveFixture) -> TairaCutPinsV1 {
    let foundation = archive.checkpoint();
    let archived = archive.anchor();
    TairaCutPinsV1 {
        network: archived.network_id(),
        foundation_height: foundation.height,
        foundation_block: foundation.block_hash,
        last_archived: archived.height(),
        archived_block: archived.block_hash(),
        archived_result: archived.result(),
    }
}

/// A block that has only a header.
pub(crate) fn header_only(header: &BlockHeader) -> SignedBlock {
    SignedBlock::unsigned_with_payload(BlockPayload {
        header: *header,
        external_entrypoints: Vec::new(),
        da_commitments: None,
        da_proof_policies: None,
        da_pin_intents: None,
        npos_consensus_effects: None,
        global_beacon_pulse: None,
        execution_context: None,
    })
}

/// `proof` with a changed quorum certificate, in frames with correct lengths and checksums.
///
/// `certificate` is the one that `proof` carries. No test can sign for the committee of A, so
/// the changed proof is never valid.
pub(crate) fn recertified(
    proof: &SumeragiFinalityProof,
    certificate: &CommitCertificate,
    change: impl FnOnce(&mut Qc),
) -> SumeragiFinalityProof {
    let original = certificate.commit_qc();
    let mut qc: Qc = norito::decode_canonical(original).unwrap();
    change(&mut qc);
    let changed = norito::encode_canonical(&qc).unwrap();
    assert_eq!(changed.len(), original.len());
    let mut proof = proof.clone();
    let wire = &mut proof.block_wire;
    let start = wire
        .windows(original.len())
        .position(|bytes| bytes == original)
        .unwrap();
    wire[start..start + original.len()].copy_from_slice(&changed);
    // A version byte, then one frame. The last nine header bytes are checksum and layout flags.
    let body = 1 + norito::core::Header::SIZE;
    let checksum = norito::core::hardware_crc64(&wire[body..]);
    wire[body - 9..body - 1].copy_from_slice(&checksum.to_le_bytes());
    proof
}

/// Deliberate deviations of one fixture from a State and a store that stand exactly at A.
#[derive(Clone, Copy)]
pub(crate) struct Cut {
    /// Current blocks after A that the State and the store hold.
    pub(crate) committed: usize,
    /// Further current blocks that only the store holds.
    pub(crate) ahead: usize,
    /// Change of the published tip.
    pub(crate) tip: fn(&mut NativeExecutionTipRecord),
    /// Change of the tip before it.
    pub(crate) undo: fn(&mut NativeExecutionTipRecord),
    /// Lanes that the State holds.
    pub(crate) lanes: fn() -> SumeragiLaneState,
    /// Change of the slots of A, A+1 and A+2 that the State holds.
    pub(crate) schedule: fn(&mut [ScheduledSlot]),
    /// Let seats with [`fixture_keys`] make the blocks after A: they signed A again, and the
    /// World can execute a transaction of [`rehearsal_signer`].
    pub(crate) rehearsal: bool,
}

impl Cut {
    /// State and store exactly at A, without lanes, in the long epoch that A certified.
    pub(crate) fn exact() -> Self {
        Self {
            committed: 0,
            ahead: 0,
            tip: |_| {},
            undo: |_| {},
            lanes: SumeragiLaneState::default,
            schedule: |_| {},
            rehearsal: false,
        }
    }

    /// State and store exactly at A, for seats that make the blocks after it.
    pub(crate) fn rehearsal() -> Self {
        Self {
            rehearsal: true,
            ..Self::exact()
        }
    }
}

/// One private copy at the cut and its State.
pub(crate) struct CutStore {
    pub(crate) archive: ArchiveFixture,
    pub(crate) blocks: Vec<SuffixBlock>,
    /// Author that continues after the last stored block.
    pub(crate) author: SuffixAuthor,
    _staged: StagedArchive,
    kura: Arc<Kura>,
    state: Arc<State>,
}

impl CutStore {
    /// State and store exactly at A.
    pub(crate) fn new() -> Self {
        Self::with(Cut::exact())
    }

    pub(crate) fn with(cut: Cut) -> Self {
        let archive = if cut.rehearsal {
            resigned_archive()
        } else {
            ArchiveFixture::new()
        };
        let staged = StagedArchive::new(&archive);
        let pins = cut_pins(&archive);
        let (author, blocks) = if cut.rehearsal {
            assert_eq!(cut.committed + cut.ahead, 0, "only seats extend this cut");
            let author = SuffixAuthor::after(archive.anchor(), fixture_keys(), LAST_HEIGHT);
            (author, Vec::new())
        } else {
            suffix(archive.anchor(), cut.committed + cut.ahead)
        };
        let frames = archive.frames();
        let mut hashes = (1..=pins.last_archived)
            .map(|height| archive.proof(height).block_header.hash())
            .collect::<Vec<_>>();
        // The audit of the cut accepts exactly the hashes of 1 to A.
        let kura = configured_kura(
            staged.open(&pins).unwrap(),
            &hashes,
            &frames,
            Startup::Complete,
        );
        hashes.extend(blocks.iter().map(|block| block.block.hash()));
        let (world, genesis_membership) = if cut.rehearsal {
            rehearsal_world()
        } else {
            (World::default(), Vec::new())
        };
        let mut state = State::new_with_chain_and_network_id_for_testing(
            world,
            Arc::clone(&kura),
            crate::query::store::LiveQueryStore::start_test(),
            TAIRA_CHAIN_ID_V1.into(),
            pins.network,
        );
        let current = blocks
            .iter()
            .map(|block| block.block.clone())
            .collect::<Vec<SignedBlock>>();
        store_adopted_journal(&kura, &hashes, &frames, &current);
        let height = frames.len() + cut.committed;
        for hash in &hashes[..height] {
            state.push_block_hash_for_testing(*hash);
        }
        let record = |height: usize| match height.checked_sub(frames.len()) {
            None => archived_record(kura.taira_cut_predecessor().unwrap()),
            Some(0) => archived_record(kura.taira_cut_tip().unwrap()),
            Some(index) => {
                let block = &blocks[index - 1];
                tip_record(&block.block.header(), block.core_hash.0, block.result.0)
            }
        };
        let (mut tip, mut undo) = (record(height), record(height - 1));
        (cut.tip)(&mut tip);
        (cut.undo)(&mut undo);
        state.native_execution_tip = initialize(
            &state.ivm_execution_budget(),
            Some(NativeExecutionTip(tip)),
            Some(Some(NativeExecutionTip(undo))),
        )
        .unwrap();
        install_world(&state, &archive, &kura, &cut);
        if cut.rehearsal {
            // Only the signed test genesis ran against this World. The remaining
            // archived heights supply hashes but no further synthetic transactions.
            // Restore the membership tip at A before publishing the keyed image.
            state
                .transactions
                .record_committed_entrypoint_membership_for_tests(
                    genesis_membership,
                    NonZeroUsize::MIN,
                );
            state
                .transactions
                .record_committed_entrypoint_membership_for_tests(
                    [],
                    NonZeroUsize::new(height).unwrap(),
                );
            assert_eq!(state.transactions_latest_height_for_testing(), height);
            assert_eq!(u64::try_from(height).unwrap(), archive.anchor().height());
            allow_execution(&state, archive.anchor().header());
        }
        Self {
            archive,
            blocks,
            author,
            _staged: staged,
            kura,
            state: Arc::new(state),
        }
    }

    pub(crate) fn state(&self) -> &Arc<State> {
        &self.state
    }

    pub(crate) fn kura(&self) -> &Arc<Kura> {
        &self.kura
    }
}

/// `count` signed blocks after A, and the author that continues them.
///
/// It registers the fixture committee as the electorate of A+1 under the hash of A itself,
/// because no A+1 is known when an archive opens at the cut.
pub(crate) fn suffix(
    archived: &TairaSourceAnchorV1,
    count: usize,
) -> (SuffixAuthor, Vec<SuffixBlock>) {
    let mut author = SuffixAuthor::after(archived, fixture_keys(), LAST_HEIGHT);
    author.authorize(
        archived.height(),
        &SuffixBlock {
            block: header_only(&archived.header()),
            core_hash: Hash32(archived.core_hash()),
            result: Hash32(archived.result()),
        },
    );
    let blocks = author.extend_unauthorized(count);
    (author, blocks)
}

/// The archive whose A the fixture committee signed again.
///
/// Everything else in it is the public original. A-1 did not certify this committee, so that one
/// statement is registered for exactly this A before anything opens the archive.
fn resigned_archive() -> ArchiveFixture {
    let original = ArchiveFixture::new();
    let anchor = original.anchor();
    let (last, before) = SuffixAuthor::resign_archived(
        original.proof(anchor.height()),
        anchor,
        fixture_keys(),
        LAST_HEIGHT,
    );
    let archive = ArchiveFixture::resigned(&last, before.clone());
    TairaHistoryV1::use_test_committee_before_archived(archive.anchor().result(), before);
    archive
}

/// The key of the only account that the transactions of a rehearsal use. An invented test key.
pub(crate) fn rehearsal_signer() -> KeyPair {
    KeyPair::from_seed(vec![0x7E; 32], Algorithm::Ed25519)
}

/// The World and committed transaction membership of an ordinary signed test genesis
/// with keyed State, the lifecycle addition, `NPoS` and the account of [`rehearsal_signer`].
///
/// The genesis belongs to the default test chain, never to the chain of the archive. Every call
/// gives the same World.
fn rehearsal_world() -> (World, Vec<HashOf<TransactionEntrypoint>>) {
    let mut world = World::new();
    runtime::activate_additions_for_testing(
        &world,
        runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
    )
    .unwrap();
    runtime::keyed_state::install_for_test(&mut world);
    let signer = AccountId::new(rehearsal_signer().public_key().clone());
    let (id, account) = Account::new(signer.clone()).build(&signer).into_key_value();
    world.accounts.insert(id, account);

    let mut config = TestChainConfig::new(world, 1_000);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    // The parameters that the schedule of the fixture committee names too.
    config.genesis_block_cadence_ms = NonZeroU64::new(1_000).unwrap();
    let policy = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(LAST_HEIGHT).unwrap(),
        epoch_seed: [0x61; 32],
        evidence_horizon_blocks: 1,
        slashing_delay_blocks: 1,
        ..SumeragiNposParameters::default()
    };
    config.genesis_instructions.push(
        Register::asset_definition(AssetDefinition::new(
            policy.xor_asset_definition_id.clone(),
            "Network XOR",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    );
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
    ]);
    let PreparedTestChainConfig {
        genesis,
        manifest,
        state,
        ..
    } = CertifiedTestChain::prepare(config).unwrap();
    let _addresses = ChainDiscriminantGuard::enter(manifest.chain_discriminant());
    apply_genesis(
        &state,
        genesis.block().clone(),
        &AccountId::new(genesis.public_key().clone()),
        SumeragiConsensusMode::Npos.into(),
        None,
    )
    .unwrap();
    let state = Arc::into_inner(state).expect("nothing else holds the State of the genesis");
    assert_eq!(state.transactions_latest_height_for_testing(), 1);
    let mut membership = Vec::new();
    state
        .transactions
        .block()
        .visit_committed_membership(|key, height| {
            assert_eq!(height, NonZeroUsize::MIN);
            membership.push(*key);
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
    (state.world, membership)
}

/// What the opening of a converted State does after its tables are complete: the lane manifests,
/// the header of A, and the keyed version at A whose root A+1 names as its parent.
fn allow_execution(state: &State, header: BlockHeader) {
    let nexus = state.nexus_snapshot();
    let manifests = LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance);
    state.install_lane_manifests_for_testing(&Arc::new(manifests));
    state.update_latest_block_header_cache(header);
    state.publish_taira_source(header).unwrap();
}

fn archived_record(decision: &TairaSourceAnchorV1) -> NativeExecutionTipRecord {
    tip_record(&decision.header(), decision.core_hash(), decision.result())
}

fn tip_record(
    header: &BlockHeader,
    core_hash: [u8; 32],
    result: [u8; 32],
) -> NativeExecutionTipRecord {
    NativeExecutionTipRecord {
        root_scope: SumeragiRootScope::Global,
        height: header.height().get(),
        creation_time_ms: u64::try_from(header.creation_time().as_millis()).unwrap(),
        iroha_hash: header.hash(),
        core_hash,
        result,
    }
}

/// The adoption anchor at F, the schedule that the network certified around A, and the lanes.
fn install_world(state: &State, archive: &ArchiveFixture, kura: &Kura, cut: &Cut) {
    install_anchor(state, archive);
    let successor = &archive.anchor().commitment().schedule;
    let mut slots = [
        // A-1 certified the slot of A, and A the slots of A+1 and A+2.
        kura.taira_cut_predecessor()
            .unwrap()
            .commitment()
            .schedule
            .next
            .clone(),
        successor.next.clone(),
        successor.after_next.clone(),
    ];
    (cut.schedule)(&mut slots);
    let window = ConsensusSchedule::from_owned_entries(slots.into()).unwrap();
    let mut world = state.world.block();
    *world.consensus_schedule.get_mut() =
        RetainedConsensusSchedule::admit(&window, &state.ivm_execution_budget()).unwrap();
    *world.sumeragi_lanes.get_mut() = (cut.lanes)();
    world.commit();
}
