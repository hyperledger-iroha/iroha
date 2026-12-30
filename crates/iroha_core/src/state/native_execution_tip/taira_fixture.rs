//! State over an adopted Taira store, for reader tests. Never in a release build.
//!
//! The archive is real and verified. Blocks after it are signed by a fixture committee. No State
//! executed them, so this fixture installs the native tip and the adoption anchor directly. A
//! node installs both only by replaying certified history.

use super::*;
use crate::{
    kura::taira_fixture::{ArchiveFixture, Startup, configured_kura, store_adopted_journal},
    runtime,
    sumeragi::certified_chain::taira_suffix_fixture::{SuffixAuthor, SuffixBlock},
};
use iroha_data_model::{
    block::{SignedBlock, consensus::SumeragiRootScope},
    runtime::{
        checkpoint::{RuntimeAdoptionAnchorV1, RuntimeBoundaryV1},
        lifecycle::AdoptionRecordV1,
    },
    sumeragi_finality::{
        SumeragiFinalityProof, pq::TAIRA_CHAIN_ID_V1, taira_history::TairaEncodingBoundaryV1,
    },
};

/// Fixture epoch length. No epoch boundary falls inside a fixture.
const LAST_HEIGHT: u64 = 1_000;

/// The original Taira network after its cut: archived heights, then current blocks.
pub struct AdoptedTairaStore {
    pub(crate) archive: ArchiveFixture,
    pub(crate) pins: TairaEncodingBoundaryV1,
    pub(crate) frames: Vec<Vec<u8>>,
    pub(crate) blocks: Vec<SuffixBlock>,
    hashes: Vec<HashOf<BlockHeader>>,
    kura: Arc<Kura>,
    state: Arc<State>,
}

/// Deliberate deviations of one fixture from a complete adoption.
#[derive(Clone, Copy)]
pub(crate) struct Adoption {
    /// Current blocks in the journal.
    pub(crate) stored: usize,
    /// Current blocks that State committed.
    pub(crate) committed: usize,
    pub(crate) startup: Startup,
    /// Whether World holds the ratified adoption anchor at F.
    pub(crate) anchored: bool,
}

impl AdoptedTairaStore {
    /// A complete adoption with `stored` current blocks, of which State committed `committed`.
    ///
    /// # Panics
    /// `stored` is below 2, `committed` is not between 1 and `stored`, or the external
    /// proof archive named by `TAIRA_MIGRATION_INPUT_DIR` is missing or fails authentication.
    #[must_use]
    pub fn new(stored: usize, committed: usize) -> Self {
        Self::with(Adoption {
            stored,
            committed,
            startup: Startup::Complete,
            anchored: true,
        })
    }

    pub(crate) fn with(adoption: Adoption) -> Self {
        let archive = ArchiveFixture::new();
        let keys = crate::sumeragi::test_chain::fixture_keys();
        let blocks =
            SuffixAuthor::after(archive.anchor(), keys, LAST_HEIGHT).extend(adoption.stored);
        let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
        Self::assemble(archive, pins, blocks, adoption)
    }

    /// Assemble a store over exact pins. Negative tests change the pins or the blocks.
    pub(crate) fn assemble(
        archive: ArchiveFixture,
        pins: TairaEncodingBoundaryV1,
        blocks: Vec<SuffixBlock>,
        adoption: Adoption,
    ) -> Self {
        assert!(adoption.stored >= 2 && (1..=adoption.stored).contains(&adoption.committed));
        let frames = archive.frames();
        let hashes = (1..=pins.last_archived)
            .map(|height| archive.proof(height).block_header.hash())
            .chain(blocks.iter().map(|block| block.block.hash()))
            .collect::<Vec<_>>();
        let kura = configured_kura(
            archive.open(&pins).unwrap(),
            &hashes,
            &frames,
            adoption.startup,
        );
        let mut state = State::new_with_chain_and_network_id_for_testing(
            World::default(),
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
        let height = frames.len() + adoption.committed;
        for hash in &hashes[..height] {
            state.push_block_hash_for_testing(*hash);
        }
        let decision = |height: usize| {
            let (header, core_hash, result) = height.checked_sub(frames.len() + 1).map_or_else(
                || {
                    let anchor = archive.anchor();
                    (anchor.header(), anchor.core_hash(), anchor.result())
                },
                |index| {
                    let block = &blocks[index];
                    (block.block.header(), block.core_hash.0, block.result.0)
                },
            );
            NativeExecutionTipRecord {
                root_scope: SumeragiRootScope::Global,
                height: header.height().get(),
                creation_time_ms: u64::try_from(header.creation_time().as_millis()).unwrap(),
                iroha_hash: header.hash(),
                core_hash,
                result,
            }
        };
        state.native_execution_tip = initialize(
            &state.ivm_execution_budget(),
            Some(NativeExecutionTip(decision(height))),
            Some(Some(NativeExecutionTip(decision(height - 1)))),
        )
        .unwrap();
        if adoption.anchored {
            install_adoption_anchor(&state, &archive, pins.network);
        }
        Self {
            archive,
            pins,
            frames,
            blocks,
            hashes,
            kura,
            state: Arc::new(state),
        }
    }

    /// State whose native tip is the last committed current block.
    #[must_use]
    pub fn state(&self) -> &Arc<State> {
        &self.state
    }

    /// Journal of the adopted store.
    #[must_use]
    pub fn kura(&self) -> &Arc<Kura> {
        &self.kura
    }

    /// Last archived height, A.
    #[must_use]
    pub fn last_archived(&self) -> u64 {
        self.pins.last_archived
    }

    /// Ledger hash of a stored height.
    ///
    /// # Panics
    /// The journal does not hold `height`.
    #[must_use]
    pub fn hash(&self, height: u64) -> HashOf<BlockHeader> {
        self.hashes[usize::try_from(height).unwrap() - 1]
    }

    /// The finality proof that the predecessor release serves for an archived height.
    ///
    /// # Panics
    /// The height is after A.
    #[must_use]
    pub fn predecessor_proof(&self, height: u64) -> SumeragiFinalityProof {
        let staged = self.archive.proof(height);
        SumeragiFinalityProof {
            block_header: staged.block_header,
            block_wire: self.frames[usize::try_from(height).unwrap() - 1].clone(),
            committee: staged.committee.clone(),
        }
    }

    /// A current-format block after A.
    ///
    /// # Panics
    /// The journal does not hold `height` as a current block.
    #[must_use]
    pub fn block(&self, height: u64) -> &SignedBlock {
        &self.suffix(height).block
    }

    pub(crate) fn suffix(&self, height: u64) -> &SuffixBlock {
        &self.blocks[usize::try_from(height - self.last_archived()).unwrap() - 1]
    }
}

fn install_adoption_anchor(
    state: &State,
    archive: &ArchiveFixture,
    network: iroha_data_model::NetworkId,
) {
    runtime::activate_additions_for_testing(
        &state.world,
        runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
    )
    .unwrap();
    let checkpoint = archive.checkpoint();
    let mut world = state.world.block();
    world.runtime_boundaries.insert(
        checkpoint.height,
        RuntimeBoundaryV1::AdoptionAnchor(RuntimeAdoptionAnchorV1 {
            record: AdoptionRecordV1 {
                network,
                height: checkpoint.height,
                block_hash: *checkpoint.block_hash.as_ref(),
                predecessor_world_root: [0; 32],
                imported_state_root: [0; 32],
                committee: [0; 32],
                selection: runtime::release_catalog().unwrap().baseline_id,
                authorization: [0; 32],
            },
            attestations: Vec::new(),
        }),
    );
    world.commit();
}
