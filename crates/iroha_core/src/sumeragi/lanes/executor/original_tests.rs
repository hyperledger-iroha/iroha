//! A lane over a global chain whose earlier blocks are an archive in the original encoding.

use std::sync::atomic::{AtomicU64, Ordering};

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::{InstructionBox, Log},
    parameter::system::SumeragiParameters,
    sumeragi_lanes::{SumeragiLaneFrontier, SumeragiLaneMember},
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_model_base::{
    peer::PeerId,
    topology::{DataSpaceId, LaneId},
};

use super::{tests::Accept, *};
use crate::sumeragi::{
    body_read::{BodyReadError, BodyReadJob, BodyReadPoll, BodyReader},
    certified_chain::AdoptedTairaStore,
    crypto::BlsCrypto,
    driver::PublicationSession,
    lanes::{
        AdmissionError, LaneChainView, admit,
        global::{AppliedWatch, GlobalAnchors, matches_applied_anchor},
        lane_height_config,
        original::tests::{original_batch, result_of},
        store::original_tests::Lane,
    },
};
use iroha_allocation::{AllocationRefusal, ChargedBufferError};
use iroha_sumeragi::{availability::AvailabilitySource, message::ByteAdmissionError};

/// Last archived global height of these tests.
const A: u64 = 10;

fn global_hash(height: u64) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::prehashed([u8::try_from(height).unwrap(); 32]))
}

/// The applied global chain. As on a real seat, archived blocks have a hash but no time.
struct Archived {
    applied: AtomicU64,
}
impl AnchorView for Archived {
    fn applied_hash(&self, height: u64) -> Option<HashOf<BlockHeader>> {
        (height <= self.applied.load(Ordering::SeqCst)).then(|| global_hash(height))
    }
    fn first_anchor(&self) -> u64 {
        A + 1
    }
    fn creation_time_ms(&self, height: u64) -> Result<Option<u64>, Attempt<io::Error>> {
        if height <= A {
            return Err(io::Error::other("archived Taira block").into());
        }
        Ok((height <= self.applied.load(Ordering::SeqCst)).then_some(height * 1000))
    }
}
impl AnchorSource for Archived {
    fn admits_applied_anchor(
        &self,
        record: &SumeragiLaneRecord,
        height: u64,
        expected: HashOf<BlockHeader>,
    ) -> Result<Option<bool>, PublicationError> {
        Ok(self.applied_hash(height).map(|hash| {
            matches_applied_anchor(record, self.first_anchor(), height, hash, expected)
        }))
    }
    fn wait_for(&self, height: u64, _: Duration) -> bool {
        height <= self.applied.load(Ordering::SeqCst)
    }
    fn proposal_tip(
        &self,
        _: &SumeragiLaneRecord,
        _: u64,
    ) -> Result<Option<(u64, HashOf<BlockHeader>)>, PublicationError> {
        let height = self.applied.load(Ordering::SeqCst);
        Ok(Some((height, global_hash(height))))
    }
}

/// Transactions that are already queued when the lane starts. They send no arrival signal.
struct Waiting(Vec<SignedTransaction>);
impl LaneTransactions for Waiting {
    type Lease = ();
    fn candidates(
        &self,
        _: u64,
        _: usize,
        skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
        _: &AllocationBudget,
    ) -> Result<(Vec<TransactionEntrypoint>, ()), LaneSelectionError> {
        Ok((
            self.0
                .iter()
                .filter(|tx| !skip.contains(&tx.hash_as_entrypoint()))
                .cloned()
                .map(TransactionEntrypoint::External)
                .collect(),
            (),
        ))
    }
    fn retain_prefix(&self, (): &mut (), _: usize) {}
    fn lease_is_current(&self, (): &(), _: &AllocationBudget) -> Result<bool, PublicationError> {
        Ok(true)
    }
}

/// A lane without blocks, and the cut tip that its schedule declares.
struct Empty(Option<LaneCutTip>);
impl BodyReader for Empty {
    fn begin_read(&self, _: AvailabilitySource) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        panic!("an empty lane has no body to recover");
    }
}
impl BlockStore for Empty {
    fn retired_publication(
        self: Arc<Self>,
    ) -> Option<Arc<dyn crate::sumeragi::driver::traits::RetiredPublication>> {
        None
    }
    fn committed_body(&self, _: u64) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        Ok(None)
    }
    fn height(&self) -> u64 {
        0
    }
    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.0
    }
    fn entry(
        &self,
        _: u64,
    ) -> Result<Option<iroha_sumeragi::message::SyncEntry>, Attempt<io::Error>> {
        Ok(None)
    }
    fn availability_source(
        &self,
        _: u64,
        _: Hash32,
    ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
        Ok(None)
    }
    fn append(&self, _: &AvailableBody, _: &Qc) -> Result<(), Attempt<io::Error>> {
        Ok(())
    }
}

/// The real lane store on a seat whose memory pool refuses each frame twice.
struct Crowded(Arc<dyn BlockStore>);
impl BodyReader for Crowded {
    fn begin_read(
        &self,
        source: AvailabilitySource,
    ) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        Ok(Box::new(CrowdedRead {
            read: self.0.begin_read(source)?,
            free: Some(0),
        }))
    }
}
impl BlockStore for Crowded {
    fn retired_publication(
        self: Arc<Self>,
    ) -> Option<Arc<dyn crate::sumeragi::driver::traits::RetiredPublication>> {
        None
    }
    fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        self.0.committed_body(height)
    }
    fn height(&self) -> u64 {
        self.0.height()
    }
    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.0.lane_cut_tip()
    }
    fn entry(
        &self,
        height: u64,
    ) -> Result<Option<iroha_sumeragi::message::SyncEntry>, Attempt<io::Error>> {
        self.0.entry(height)
    }
    fn availability_source(
        &self,
        height: u64,
        block_hash: Hash32,
    ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
        self.0.availability_source(height, block_hash)
    }
    fn append(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        self.0.append(body, qc)
    }
}

/// One frame read that waits for memory twice. At first nothing is free, so no byte is read.
/// Then only the raw frame fits: it is read whole, and its decoder waits in the middle of the
/// block. The third attempt finds the pool as it was.
struct CrowdedRead {
    read: Box<dyn BodyReadJob>,
    free: Option<usize>,
}
impl BodyReadJob for CrowdedRead {
    fn source(&self) -> &AvailabilitySource {
        self.read.source()
    }
    fn poll(&mut self, budget: &AllocationBudget) -> Result<BodyReadPoll, BodyReadError> {
        let Some(free) = self.free.take() else {
            return self.read.poll(budget);
        };
        let before = budget.reserved_bytes();
        let others = budget
            .try_reserve_bytes(budget.limit_bytes() - before - free)
            .unwrap();
        let progress = self.read.poll(budget);
        drop(others);
        assert_eq!(
            budget.reserved_bytes(),
            before + free,
            "a waiting read keeps exactly the raw frame that it has read"
        );
        if free == 0 {
            let Ok(BodyReadPoll::Pending(ByteAdmissionError::Buffer(
                ChargedBufferError::Admission(AllocationRefusal::Capacity {
                    requested_bytes, ..
                }),
            ))) = &progress
            else {
                panic!("a full pool has no room for a frame");
            };
            self.free = Some(*requested_bytes);
        }
        progress
    }
}

fn record() -> SumeragiLaneRecord {
    let committee = (1..=4)
        .map(|seed| {
            let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
            SumeragiLaneMember {
                peer: PeerId::new(pair.public_key().clone()),
                pop: iroha_crypto::bls_normal_pop_prove(pair.private_key()).unwrap(),
            }
        })
        .collect();
    SumeragiLaneRecord {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        lane: LaneId::new(5),
        dataspace: DataSpaceId::new(0),
        incarnation: [4; 32],
        params: SumeragiParameters::default(),
        committee,
        created_at: 1,
        active_from: 3,
        closing: None,
        anchor_freshness: 16,
        merged: SumeragiLaneFrontier::default(),
        merged_at: 3,
        rescued: 0,
    }
}

fn waiting() -> SignedTransaction {
    transaction("waiting")
}

fn transaction(message: &str) -> SignedTransaction {
    let pair = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    let mut builder = TransactionBuilder::new(
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"lane"))),
        AccountId::new(pair.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(Log::new(
        iroha_data_model::Level::INFO,
        message.into(),
    ))]);
    builder.set_creation_time(Duration::from_millis(1_000));
    builder.sign(pair.private_key())
}

/// Certify one original block over `message`; the chain facts that the lane has after it.
fn store_original(lane: &mut Lane, before: &ChainState, message: &str) -> ChainState {
    let (payload, hashes) = original_batch(&[transaction(message)]);
    let result = result_of(&lane.config, &payload, hashes.clone());
    lane.store_next(payload, result, LaneFrameFormat::Original);
    before.after(9, hashes)
}

/// Certify one current block over `message`; the chain facts that the lane has after it.
fn store_current(lane: &mut Lane, before: &ChainState, message: &str) -> ChainState {
    let current = transaction(message);
    let hashes = vec![current.hash_as_entrypoint()];
    let batch = LaneBatch {
        anchor_height: A + 1,
        anchor_hash: global_hash(A + 1),
        transactions: vec![TransactionEntrypoint::External(current)],
    };
    lane.store_next(
        batch.to_payload(),
        Hash32([9; 32]),
        LaneFrameFormat::Current,
    );
    before.after(A + 1, hashes)
}

fn recovery(global: &Arc<Archived>, store: Empty) -> LaneRecovery<Archived, Accept, Waiting> {
    recovery_over(
        global,
        (lane_height_config(&record()).unwrap(), Hash32([1; 32])),
        Arc::new(store),
        Arc::new(BlsCrypto::new()),
        AllocationBudget::new(1 << 22),
    )
}

fn recovery_over(
    global: &Arc<Archived>,
    (config, instance): (HeightConfig, Hash32),
    store: Arc<dyn BlockStore>,
    crypto: SharedCrypto,
    budget: AllocationBudget,
) -> LaneRecovery<Archived, Accept, Waiting> {
    LaneExecutor::begin_recover(
        (record(), config, instance),
        (
            Arc::clone(global),
            Accept,
            Some(Arc::new(Waiting(vec![waiting()]))),
        ),
        Hash32::ZERO,
        store,
        crypto,
        budget,
        iroha_primitives::time::TimeSource::new_system(),
    )
}

fn seat(global: &Arc<Archived>) -> LaneExecutor<Archived, Accept, Waiting> {
    recovery(global, Empty(None))
        .complete()
        .unwrap_or_else(|(_, error)| panic!("empty lane start: {error}"))
}

/// The caller of the recovery names no boundary: it is the one of the opened store.
#[test]
fn a_recovery_takes_its_cut_tip_from_the_store() {
    let global = Arc::new(Archived {
        applied: AtomicU64::new(A),
    });
    let cut = LaneCutTip {
        height: 7,
        block_hash: Hash32([7; 32]),
        result: Hash32([8; 32]),
    };
    for declared in [None, Some(cut)] {
        assert_eq!(recovery(&global, Empty(declared)).cut, declared);
    }
}

/// A recovery reads original payloads up to the cut tip of its store and current ones after it.
/// The same files refuse when the boundary is lost, one block too low or one block too high.
#[test]
fn a_recovery_reads_original_payloads_exactly_up_to_the_cut_tip() {
    let global = Arc::new(Archived {
        applied: AtomicU64::new(A),
    });
    let mut lane = Lane::new(0);
    let mut expected = ChainState::default();
    for message in ["first", "second"] {
        expected = store_original(&mut lane, &expected, message);
    }
    expected = store_current(&mut lane, &expected, "current");
    let store = Arc::new(
        lane.begin(Some(lane.cut(2)))
            .unwrap()
            .complete()
            .unwrap_or_else(|(_, error)| panic!("lane with an archive: {error}")),
    );
    let _publication = PublicationSession::start(store.clone(), &lane.budget);
    let begin = || {
        recovery_over(
            &global,
            (lane.config.clone(), lane.instance),
            store.clone(),
            lane.crypto.clone(),
            lane.budget.clone(),
        )
    };

    let seat = begin()
        .complete()
        .unwrap_or_else(|(_, error)| panic!("recovery across the cut tip: {error}"));
    let tip = lane.cut(3);
    assert_eq!(seat.applied.height, 3);
    assert_eq!(seat.applied.block_hash, tip.block_hash);
    assert_eq!(seat.applied.result, tip.result);
    assert_eq!(seat.applied.state, expected);

    for (boundary, refused) in [(None, 1), (Some(lane.cut(1)), 2), (Some(tip), 3)] {
        let mut recovery = begin();
        recovery.cut = boundary;
        let (recovery, error) = recovery.complete().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert_eq!(recovery.next, refused, "{error}");
    }
}

/// The recovery of a lane that is longer than its window reads the last 64 blocks alone. It
/// waits for memory twice in each of them, original or current, and continues the same read.
#[test]
fn a_recovery_of_a_long_lane_waits_inside_its_original_blocks() {
    let global = Arc::new(Archived {
        applied: AtomicU64::new(A),
    });
    let window = LANE_DEDUP_WINDOW as u64;
    let mut lane = Lane::new(0);
    let mut expected = ChainState::default();
    for height in 1..=window {
        expected = store_original(&mut lane, &expected, &format!("block {height}"));
    }
    for height in window + 1..=window + 2 {
        expected = store_current(&mut lane, &expected, &format!("block {height}"));
    }
    let store = Arc::new(
        lane.begin(Some(lane.cut(window)))
            .unwrap()
            .complete()
            .unwrap_or_else(|(_, error)| panic!("lane with a long archive: {error}")),
    );
    let _publication = PublicationSession::start(store.clone(), &lane.budget);
    let mut recovery = recovery_over(
        &global,
        (lane.config.clone(), lane.instance),
        Arc::new(Crowded(store)),
        lane.crypto.clone(),
        lane.budget.clone(),
    );
    let mut waits = Vec::new();
    let seat = loop {
        match recovery.complete() {
            Ok(seat) => break seat,
            Err((waiting, error)) => {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
                let Some(RecoveryRead::Acquiring(_, read)) = &waiting.pending else {
                    panic!("block {} lost its read", waiting.next);
                };
                assert_eq!(read.source().height(), waiting.next);
                waits.push(waiting.next);
                assert!(waits.len() <= 2 * LANE_DEDUP_WINDOW, "a wait starts over");
                recovery = waiting;
            }
        }
    };
    // Blocks 1 and 2 are older than the window: nobody asks for them.
    assert_eq!(
        waits,
        (3..=window + 2)
            .flat_map(|height| [height; 2])
            .collect::<Vec<_>>()
    );
    let tip = lane.cut(window + 2);
    assert_eq!(seat.applied.height, tip.height);
    assert_eq!(seat.applied.block_hash, tip.block_hash);
    assert_eq!(seat.applied.result, tip.result);
    assert_eq!(seat.applied.state.window.len(), LANE_DEDUP_WINDOW);
    assert_eq!(seat.applied.state, expected);
}

/// A lane transaction is already waiting when four seats start with A as their newest global
/// block. None of them may need a restart, and each proposes it once A+1 is applied.
#[test]
fn four_seats_with_waiting_work_come_through_the_first_current_global_block() {
    let global = Arc::new(Archived {
        applied: AtomicU64::new(A),
    });
    let mut seats = [(); 4].map(|()| seat(&global));
    for seat in &mut seats {
        for view in 0..3 {
            let answer = seat.build(1, view, 1 << 20, 100);
            assert!(
                matches!(&answer, Err(PublicationError::Retryable(reason)) if reason.contains("first global block")),
                "a seat at the last archived block must wait for its first anchor\n{:?}",
                answer.map(|payload| payload.is_some())
            );
        }
    }
    global.applied.store(A + 1, Ordering::SeqCst);
    for seat in &mut seats {
        let built = seat
            .build(1, 3, 1 << 20, 100)
            .unwrap()
            .expect("waiting work");
        let batch = LaneBatch::from_payload(built.payload.as_slice()).unwrap();
        assert_eq!(batch.anchor_height, A + 1);
        assert_eq!(batch.transactions.len(), 1);
    }
}

/// A validator refuses a lane block anchored in the archive as invalid, a completed verdict
/// that every seat reaches. It never asks for the time of an archived block.
#[test]
fn a_validator_refuses_a_lane_block_anchored_at_the_last_archived_block() {
    let global = Archived {
        applied: AtomicU64::new(A + 1),
    };
    let record = record();
    let config = lane_height_config(&record).unwrap();
    let admit_at = |anchor: u64| {
        let batch = LaneBatch {
            anchor_height: anchor,
            anchor_hash: global_hash(anchor),
            transactions: vec![TransactionEntrypoint::External(waiting())],
        };
        admit(
            &record,
            &global,
            &LaneChainView::default(),
            &Accept,
            &config,
            &batch.to_payload(),
        )
    };
    for anchor in [A, A - 1, 3] {
        assert!(
            matches!(
                admit_at(anchor),
                Err(AdmissionAttemptError::Rejected(AdmissionError::AnchorArchived { height, first }))
                    if height == anchor && first == A + 1
            ),
            "a lane block anchored in the archive must be refused as archived\nanchor {anchor}"
        );
    }
    assert!(matches!(
        admit_at(A + 1),
        Ok(super::super::Admission::Valid(_))
    ));
}

/// Exercise the live eligibility rule even when the signed archive is unavailable.
#[test]
fn a_running_seat_takes_no_archived_global_block_as_a_lane_anchor() {
    let anchors = Archived {
        applied: AtomicU64::new(A + 1),
    };
    let record = SumeragiLaneRecord {
        active_from: 1,
        ..record()
    };
    assert_anchor_boundary(&anchors, &record, A + 1, global_hash);
}

/// Repeat the same checks against the actual committed State and audited archive.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_running_seat_uses_the_audited_archive_boundary_for_lane_anchors() {
    let chain = AdoptedTairaStore::new(2, 1);
    let first = chain.last_archived() + 1;
    let record = SumeragiLaneRecord {
        active_from: 1,
        ..record()
    };
    let mut lanes = chain.state().world.sumeragi_lanes.block();
    lanes.get_mut().upsert(record.clone());
    lanes.commit();
    let anchors = GlobalAnchors::new(
        Arc::clone(chain.state()),
        Arc::new(AppliedWatch::new(first, Some(chain.hash(first)))),
    );
    assert_anchor_boundary(&anchors, &record, first, |height| chain.hash(height));
}

fn assert_anchor_boundary(
    anchors: &impl AnchorSource,
    record: &SumeragiLaneRecord,
    first: u64,
    hash: impl Fn(u64) -> HashOf<BlockHeader>,
) {
    assert_eq!(anchors.first_anchor(), first);
    let admits = |height: u64, named: u64| {
        anchors
            .admits_applied_anchor(record, height, hash(named))
            .unwrap()
    };
    for height in 1..first {
        assert_eq!(anchors.applied_hash(height), Some(hash(height)));
        assert!(record.admits_anchor(height));
        assert_eq!(
            admits(height, height),
            Some(false),
            "an applied archived block must not be a lane anchor"
        );
    }
    assert_eq!(admits(first, first), Some(true));
    assert_eq!(admits(first, first - 1), Some(false));
    // The next hash is known, but State has not applied its block.
    assert_eq!(admits(first + 1, first + 1), None);
}
