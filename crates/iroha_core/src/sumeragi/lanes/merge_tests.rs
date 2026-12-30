//! The lane merge end to end on a certified test chain: a genesis lane policy creates a fixed
//! lane, certified lane blocks land in the node's lane store, and the chain's blocks merge them.

use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    IntoKeyValue, Level, Registrable,
    account::{Account, AccountId},
    isi::{InstructionBox, Log},
    parameter::{Parameter, system::SumeragiParameters},
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneMember, SumeragiLaneRecord, SumeragiLaneRoute,
    },
    transaction::SignedTransaction,
};
use iroha_model_base::topology::DataSpaceId;
use iroha_sumeragi::{
    api::ExecOutcome,
    availability::{PayloadAuthoring, PayloadBytes},
    crypto::{Signer, form_qc},
    message::{BlockHeader, Vote, VoteKind},
    preimage::payload_hash,
    types::{SIGNATURE_LEN, Signature},
};

use super::*;
use crate::{
    state::World,
    sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner},
        driver::{
            SharedCrypto,
            traits::{BlockStore as _, Executor as _},
        },
        lanes::{
            executor::{LaneExecutor, LaneTransactions},
            global::{AppliedWatch, GlobalAnchors, StatelessChecks},
        },
        payload::{self, Assembly},
        test_chain::{CertifiedTestChain, TestChainConfig, fixture_validators},
    },
};

const LANE: LaneId = LaneId::new(2);
const GENESIS_MS: u64 = 10_000;

/// The lane stores, bound once the chain (and so its network id) exists.
#[derive(Default)]
struct Deferred(OnceLock<Arc<super::super::registry::LaneStores>>);

impl LaneBlockSource for Deferred {
    fn tip(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
    ) -> Result<Option<u64>, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
        self.0
            .get()
            .map_or(Ok(None), |stores| stores.tip(lane, incarnation))
    }
    fn block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    > {
        self.0
            .get()
            .map_or(Ok(None), |stores| stores.block(lane, incarnation, height))
    }
    fn proposal_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        request: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    > {
        self.0.get().map_or(Ok(None), |stores| {
            stores.proposal_block(lane, incarnation, height, request)
        })
    }
    fn execution_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        request: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    > {
        self.0.get().map_or(Ok(None), |stores| {
            stores.execution_block(lane, incarnation, height, request)
        })
    }
    fn execution_wait_for(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        timeout: Duration,
        request: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
        self.0.get().map_or(Ok(false), |stores| {
            stores.execution_wait_for(lane, incarnation, height, timeout, request)
        })
    }
    fn release_cancelled_proposal_reads(&self) {
        if let Some(stores) = self.0.get() {
            stores.release_cancelled_proposal_reads();
        }
    }
    fn wait_for(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        timeout: Duration,
    ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
        self.0.get().map_or(Ok(false), |stores| {
            stores.wait_for(lane, incarnation, height, timeout)
        })
    }
}

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

/// Transactions of this account route to the fixed lane.
fn lane_user() -> KeyPair {
    key(0x51)
}

/// Transactions of this account take the default route (lane 0).
fn other_user() -> KeyPair {
    key(0x52)
}

fn policy() -> SumeragiLanePolicy {
    SumeragiLanePolicy {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        anchor_freshness: 4,
        max_merge_blocks: 8,
        stall_window: 1_000,
        lane_params: SumeragiParameters::default(),
        fixed: vec![SumeragiFixedLane {
            lane: LANE,
            dataspace: DataSpaceId::new(0),
            committee: fixture_validators()
                .into_iter()
                .map(|(peer, pop)| SumeragiLaneMember { peer, pop })
                .collect(),
        }],
        routes: vec![SumeragiLaneRoute {
            lane: LANE,
            account: Some(AccountId::new(lane_user().public_key().clone()).to_string()),
            instruction: None,
        }],
        autoscale: None,
    }
}

pub(in crate::sumeragi) use paid_quantity_source::{assert_original_burn, paid_instruction};

/// Drive closure and successor certification with genuine paid global inputs.
pub(in crate::sumeragi) fn advance_retirement(chain: &mut CertifiedTestChain) {
    let work = paid_instruction(
        chain,
        &other_user(),
        Log::new(Level::INFO, "retirement progress".to_owned()).into(),
        GENESIS_MS + chain.height() - 1,
    );
    assert_eq!(chain.commit(vec![work]), [true]);
}

/// Two nodes apply the same signed lane input. The follower obtains the immutable
/// certified frame before replay and never submits the transaction.
pub(in crate::sumeragi) fn retirement_fixture() -> (
    CertifiedTestChain,
    CertifiedTestChain,
    Arc<super::super::registry::LaneStores>,
    KeyPair,
    SignedTransaction,
) {
    let mut key = None;
    let mut start = || {
        Fixture::start_with_policy_and_configure(policy(), |config| {
            let governor = config.genesis_key.clone();
            key = Some(governor.clone());
            paid_quantity_source::configure_paid_accounts(
                config,
                [lane_user(), other_user(), governor],
            );
            crate::runtime::activate_additions_for_testing(
                &config.world,
                crate::runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
            )
            .unwrap();
            crate::runtime::keyed_state::install_for_test(&mut config.world);
            config.world.account_permissions.insert(
                AccountId::new(config.genesis_key.public_key().clone()),
                BTreeSet::from([iroha_data_model::Permission::from(
                    iroha_executor_data_model::permission::parameter::CanSetParameters,
                )]),
            );
        })
    };
    let mut source = start();
    let mut recovery = start();
    advance_retirement(&mut source.chain);
    advance_retirement(&mut source.chain);
    recovery.chain.replay_from(&source.chain).unwrap();
    let transaction = paid_quantity_source::paid_log(
        &source,
        &lane_user(),
        "original before closure",
        GENESIS_MS + 2,
    );
    source.certify(1, 3, vec![transaction.clone()]);
    advance_retirement(&mut source.chain);
    paid_quantity_source::assert_paid_merge(&source.chain, &transaction);
    let instance = source.stores.instance(LANE, &source.record().incarnation);
    let name = super::super::store::frame_name(1);
    let relative = hex::encode(instance.0);
    let bytes = std::fs::read(source.stores.root().join(&relative).join(&name)).unwrap();
    let directory =
        iroha_fs::OwnerDirectory::open_or_create(recovery.stores.root().join(relative)).unwrap();
    directory
        .write_private_atomic(&name, &bytes, iroha_fs::PublishMode::CreateNew)
        .unwrap();
    recovery.chain.replay_from(&source.chain).unwrap();
    assert!(recovery.committed(&transaction));
    paid_quantity_source::assert_paid_merge(&recovery.chain, &transaction);
    drop(source.publication.take());
    (
        source.chain,
        recovery.chain,
        recovery.stores,
        key.unwrap(),
        transaction,
    )
}

struct NoTransactions;
impl LaneTransactions for NoTransactions {
    type Lease = ();

    fn candidates(
        &self,
        _: u64,
        _: usize,
        _: &BTreeSet<HashOf<TransactionEntrypoint>>,
        _: &iroha_allocation::AllocationBudget,
    ) -> Result<
        (Vec<TransactionEntrypoint>, Self::Lease),
        crate::sumeragi::lanes::executor::LaneSelectionError,
    > {
        Ok((Vec::new(), ()))
    }

    fn retain_prefix(&self, (): &mut Self::Lease, _: usize) {}
    fn lease_is_current(
        &self,
        (): &Self::Lease,
        _: &iroha_allocation::AllocationBudget,
    ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
        Ok(true)
    }
}

struct Fixture {
    // Join the original publication owner before releasing the certified chain.
    publication: OnceLock<(
        Arc<super::super::store::FileLaneBlockStore>,
        crate::sumeragi::test_chain::NativeLanePublication,
    )>,
    // The publication owners of the policy's other fixed lanes, joined with the first.
    other_publications: std::cell::RefCell<
        BTreeMap<
            LaneId,
            (
                Arc<super::super::store::FileLaneBlockStore>,
                crate::sumeragi::test_chain::NativeLanePublication,
            ),
        >,
    >,
    chain: CertifiedTestChain,
    keys: Vec<KeyPair>,
    stores: Arc<super::super::registry::LaneStores>,
    crypto: SharedCrypto,
}

impl Fixture {
    fn start() -> Self {
        Self::start_with_policy_and_configure(policy(), |_| {})
    }

    fn start_with_policy_and_configure(
        policy: SumeragiLanePolicy,
        configure: impl FnOnce(&mut TestChainConfig),
    ) -> Self {
        let mut world = World::default();
        for key in [lane_user(), other_user()] {
            let id = AccountId::new(key.public_key().clone());
            let (id, value) = Account::new(id.clone()).build(&id).into_key_value();
            world.accounts.insert(id, value);
        }
        let deferred = Arc::new(Deferred::default());
        let mut config = TestChainConfig::new(world, GENESIS_MS);
        config
            .genesis_parameters
            .push(Parameter::Custom(policy.into_custom_parameter()));
        config.lane_blocks = deferred.clone();
        configure(&mut config);
        let prepared = CertifiedTestChain::prepare(config).expect("original signed genesis");
        let keys = prepared.validator_keys.clone();
        let chain = CertifiedTestChain::from_prepared(prepared).expect("the chain starts");
        let bls = Arc::new(BlsCrypto::new());
        let crypto: SharedCrypto = bls.clone();
        let stores = Arc::new(super::super::registry::LaneStores::new(
            chain.kura().store_root().join("lanes"),
            chain.network_id(),
            chain.state().view().chain_id().to_string(),
            Arc::clone(&crypto),
            chain.state().ivm_execution_budget(),
            Arc::new(crate::sumeragi::test_chain::TestLaneStoreAuthorities::new(
                Arc::clone(chain.state()),
                bls,
            )),
        ));
        assert!(deferred.0.set(Arc::clone(&stores)).is_ok());
        Self {
            chain,
            keys,
            stores,
            crypto,
            publication: OnceLock::new(),
            other_publications: std::cell::RefCell::default(),
        }
    }

    fn record(&self) -> SumeragiLaneRecord {
        self.record_of(LANE)
    }

    /// The committed record of the fixed lane `lane`.
    fn record_of(&self, lane: LaneId) -> SumeragiLaneRecord {
        self.chain
            .state()
            .view()
            .world()
            .sumeragi_lanes()
            .lane(lane)
            .cloned()
            .expect("the fixed lane exists")
    }

    fn anchor(&self, height: u64) -> iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> {
        let view = self.chain.state().view();
        view.block_hashes()
            .iter()
            .nth(usize::try_from(height - 1).expect("small"))
            .copied()
            .expect("an applied anchor")
    }

    fn log(&self, key: &KeyPair, text: &str, created_ms: u64) -> SignedTransaction {
        self.chain.sign(
            key,
            [InstructionBox::from(Log::new(Level::INFO, text.to_owned()))],
            created_ms,
        )
    }

    /// Store a certified lane block at `height` carrying `transactions` anchored at `anchor`.
    fn certify(&self, height: u64, anchor: u64, transactions: Vec<SignedTransaction>) -> Hash32 {
        self.certify_entrypoints(
            height,
            anchor,
            transactions
                .into_iter()
                .map(TransactionEntrypoint::External)
                .collect(),
        )
    }

    /// Certify the complete original entrypoints through the same native lane owners.
    fn certify_entrypoints(
        &self,
        height: u64,
        anchor: u64,
        transactions: Vec<TransactionEntrypoint>,
    ) -> Hash32 {
        self.certify_entrypoints_on(LANE, height, anchor, transactions)
    }

    /// [`Self::certify_entrypoints`] on the fixed lane `lane`.
    fn certify_entrypoints_on(
        &self,
        lane: LaneId,
        height: u64,
        anchor: u64,
        transactions: Vec<TransactionEntrypoint>,
    ) -> Hash32 {
        let record = self.record_of(lane);
        let store = self
            .stores
            .store(lane, &record.incarnation)
            .expect("lane store");
        // One original joiner owns every height of each exact fixture store.
        // Binding again per append would attempt to revive an ended one-shot owner.
        let start = || {
            crate::sumeragi::test_chain::NativeLanePublication::start(
                store.clone(),
                &self.chain.state().ivm_execution_budget(),
            )
            .expect("original native lane publication owner")
        };
        let retained = if lane == LANE {
            let (original_store, _) = self.publication.get_or_init(|| (store.clone(), start()));
            Arc::clone(original_store)
        } else {
            let mut others = self.other_publications.borrow_mut();
            let (original_store, _) = others
                .entry(lane)
                .or_insert_with(|| (store.clone(), start()));
            Arc::clone(original_store)
        };
        assert!(
            Arc::ptr_eq(&retained, &store),
            "all fixture heights retain the exact original publication store"
        );
        let instance = self.stores.instance(lane, &record.incarnation);
        assert_eq!(
            height,
            store.height() + 1,
            "continue the original lane store"
        );
        let config = super::super::lane_height_config(&record).unwrap();
        let parent = store
            .entry(height - 1)
            .expect("read original committed predecessor")
            .map_or_else(
                || {
                    (
                        super::super::lane_genesis_hash(&self.chain.network_id(), &record),
                        super::super::lane_genesis_result(&record),
                    )
                },
                |entry| (entry.commit_qc.block_hash, entry.commit_qc.result),
            );
        let tip = self.chain.height();
        let anchors = Arc::new(GlobalAnchors::new(
            Arc::clone(self.chain.state()),
            Arc::new(AppliedWatch::new(tip, Some(self.anchor(tip)))),
        ));
        let mut executor = LaneExecutor::<_, _, NoTransactions>::begin_recover(
            (record.clone(), config.clone(), instance),
            (anchors, StatelessChecks::new(self.chain.network_id()), None),
            super::super::lane_genesis_hash(&self.chain.network_id(), &record),
            store.clone(),
            Arc::clone(&self.crypto),
            self.chain.state().ivm_execution_budget(),
            iroha_primitives::time::TimeSource::new_system(),
        )
        .complete()
        .unwrap_or_else(|(_, error)| panic!("original lane recovery: {error}"));
        let payload = LaneBatch {
            anchor_height: anchor,
            anchor_hash: self.anchor(anchor),
            transactions,
        }
        .to_payload();
        let header = BlockHeader {
            instance,
            epoch: config.epoch.id,
            height,
            origin_view: 0,
            parent_hash: parent.0,
            parent_result: parent.1,
            payload_hash: payload_hash(&*self.crypto, &payload),
            availability_digest: Hash32::ZERO,
            payload_len: u32::try_from(payload.len()).expect("small"),
            proposer: 0,
            skipped_leaders: Vec::new(),
            control_witness: iroha_sumeragi::types::ControlWitness::empty(),
        };
        let budget = self.chain.state().ivm_execution_budget();
        let mut original = iroha_allocation::ChargedBuffer::new(payload.len(), &budget).unwrap();
        original.append(&payload).unwrap();
        let payload = PayloadBytes::from_charged(original, &budget)
            .unwrap_or_else(|_| panic!("original fixture lane payload backing/control"));
        let signer = KeyPairSigner::new(&self.keys[0]).unwrap();
        let authored = PayloadAuthoring::new(header, payload)
            .complete(instance, &config, &budget, &*self.crypto, &signer)
            .unwrap_or_else(|(_, error)| {
                panic!("original lane author signatures/codeword: {error:?}")
            });
        drop(authored.codeword);
        let block = authored.body;
        let block_hash = block.hash(&*self.crypto);
        let outcome = executor.execute(&block, &block_hash, false);
        let Ok(Some(ExecOutcome::Valid { result, .. })) = outcome else {
            panic!("original lane execution must succeed: {outcome:?}");
        };
        let crypto = BlsCrypto::new();
        crypto
            .admit_committee(
                record
                    .committee
                    .iter()
                    .map(|member| (member.peer.public_key(), member.pop.as_slice())),
            )
            .unwrap();
        let votes = self
            .keys
            .iter()
            .take(3)
            .enumerate()
            .map(|(index, key)| {
                assert_eq!(key.public_key(), record.committee[index].peer.public_key());
                let mut vote = Vote {
                    kind: VoteKind::Commit,
                    instance,
                    epoch: block.header().epoch,
                    height,
                    view: block.header().origin_view,
                    block_hash,
                    result,
                    signer: u32::try_from(index).unwrap(),
                    sig: Signature([0; SIGNATURE_LEN]),
                };
                vote.sig = KeyPairSigner::new(key)
                    .unwrap()
                    .sign(&vote.preimage())
                    .unwrap();
                vote
            })
            .collect::<Vec<_>>();
        let qc = form_qc(&crypto, 4, &votes.iter().collect::<Vec<_>>()).unwrap();
        iroha_sumeragi::crypto::Verifier::new(
            &crypto,
            &instance,
            &config.epoch.id,
            &config.committee,
        )
        .verify_qc(&qc)
        .expect("original exact quorum signatures");
        assert_eq!(executor.prepare(&block, &qc).unwrap(), Some(result));
        store
            .append(&block, &qc)
            .expect("append original prepared lane block");
        executor.commit(&block, &qc).unwrap();
        block_hash
    }

    fn committed(&self, tx: &SignedTransaction) -> bool {
        self.chain
            .state()
            .view()
            .has_entrypoint(tx.hash_as_entrypoint())
    }

    /// A merge-only proposal for the next height carrying `merges` with time floor `floor`.
    fn proposal(&self, merges: &[SumeragiLaneMerge], floor: u64) -> SignedBlock {
        let view = self.chain.state().view();
        let parent = view
            .latest_block()
            .expect("parent history read completes")
            .expect("parent");
        drop(view);
        payload::assemble_with_merges(
            self.chain.state(),
            Assembly {
                parent: &parent,
                view: 0,
                cadence: Duration::from_millis(1),
                proposed_time: std::time::Duration::ZERO,
            },
            &[],
            &MergeProposal {
                merges: merges.to_vec(),
                transactions: 0,
                time_floor_ms: floor,
            },
        )
        .expect("a merge-only proposal")
    }
}

/// Run a borrowed consumer over the original four-validator chain and certified
/// lane store. The producer below still executes, signs, prepares and publishes
/// every requested lane block through the actual native custody path.
pub fn with_original_lane_merge_fixture(
    test: impl FnOnce(
        &CertifiedTestChain,
        Arc<super::super::registry::LaneStores>,
        &dyn Fn(u64, u64, Vec<SignedTransaction>) -> Hash32,
        [SignedTransaction; 2],
    ) + Send
    + 'static,
) {
    crate::sumeragi::threads::sumeragi_thread_builder("sumeragi-original-lane-merge-test")
        .spawn(move || {
            let mut fixture = Fixture::start();
            let active_from = fixture.record().active_from;
            assert_eq!(
                active_from, 3,
                "the actual signed fixed-lane activation height"
            );
            while fixture.chain.height() < active_from {
                // The real chain helper inserts signed clock work, executes it and
                // commits its exact three-vote certificate; this creates no empty block.
                fixture.chain.commit(Vec::new());
            }
            assert_eq!(fixture.chain.height(), active_from);
            assert!(fixture.record().admits_anchor(fixture.chain.height()));
            let transactions = [
                fixture.log(
                    &lane_user(),
                    "first original lane input",
                    GENESIS_MS + 1_000,
                ),
                fixture.log(&lane_user(), "next original lane input", GENESIS_MS + 1_001),
            ];
            let certify =
                |height, anchor, transactions| fixture.certify(height, anchor, transactions);
            test(
                &fixture.chain,
                Arc::clone(&fixture.stores),
                &certify,
                transactions,
            );
        })
        .expect("spawn original lane fixture")
        .join()
        .expect("original lane fixture");
}

#[path = "merge_tests/parent_service_projection.rs"]
mod parent_service_projection;

#[path = "merge_tests/continuation_projection.rs"]
mod continuation_projection;

#[path = "merge_tests/paid_quantity_source.rs"]
mod paid_quantity_source;

#[path = "merge_tests/executed_wire_budget.rs"]
mod executed_wire_budget;

#[path = "merge_tests/global_work.rs"]
mod global_work;

#[path = "merge_tests/lane_sweep.rs"]
mod lane_sweep;

#[test]
fn proposal_releases_each_decoded_lane_batch_before_reading_the_next() {
    use crate::test_allocations::live_allocations_during;

    const MESSAGE_BYTES: usize = 256 * 1024;
    // Setup retires State generations charged to the same pool. Keep those
    // refunds out of both measurements, including the first commit.
    let _state_retirement = crossbeam_epoch::pin();
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let record = fixture.record();
    let budget = fixture.chain.state().ivm_execution_budget();
    let measure = |height, message: &str, created| {
        let tx = fixture.log(&lane_user(), message, created);
        let hash = fixture.certify(height, 3, vec![tx]);
        let tip = fixture
            .stores
            .block(LANE, &record.incarnation, height)
            .unwrap()
            .unwrap();
        let result = tip.result.0;
        drop(tip);
        let view = fixture.chain.state().view();
        let mut request = ProposalReadScope::new();
        request.admit(&budget).unwrap();
        let charged = budget.reserved_bytes();
        crate::unit_test_support::exercise_fixture_reclamation();
        let (proposal, work) = live_allocations_during(65_536, || {
            propose(&view, &*fixture.stores, 4, &mut request).unwrap()
        });
        assert!(!work.incomplete);
        assert_eq!(budget.reserved_bytes(), charged);
        assert_eq!(proposal.transactions, usize::try_from(height).unwrap());
        assert_eq!(proposal.time_floor_ms, created + 1);
        assert_eq!(
            proposal.merges,
            [SumeragiLaneMerge {
                lane: LANE,
                incarnation: record.incarnation,
                from: 1,
                to: height,
                tip_hash: hash.0,
                tip_result: result,
            }]
        );
        work
    };
    let one = measure(1, &"a".repeat(MESSAGE_BYTES), GENESIS_MS - 2);
    let two = measure(2, &"b".repeat(MESSAGE_BYTES), GENESIS_MS - 1);
    // The second full read adds at least its message to cumulative allocation.
    // Retaining the first decoded Log across it would also add a whole message to peak.
    assert!(two.cumulative_bytes >= one.cumulative_bytes + MESSAGE_BYTES);
    assert!(
        two.peak_live_bytes < one.peak_live_bytes + MESSAGE_BYTES / 2,
        "decoded lane batches overlapped: one {one:?}, two {two:?}"
    );
}

#[test]
fn native_lane_queue_splits_at_global_input_capacity_and_merges_both_frames() {
    use super::super::global::QueueLaneTransactions;
    use crate::queue::Queue;
    use iroha_primitives::time::TimeSource;

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let state = Arc::clone(fixture.chain.state());
    assert_eq!(block_capacity(&state.world_view()), 11);
    let (_, clock) = TimeSource::new_mock(Duration::from_millis(GENESIS_MS + 3_000));
    let queue = Arc::new(Queue::test(Default::default(), &clock));
    let lane = QueueLaneTransactions::new(
        &fixture.record(),
        Arc::clone(&queue),
        Arc::clone(&state),
        clock,
    );
    let budget = state.ivm_execution_budget();
    let expected: Vec<_> = (0..12)
        .map(|i| fixture.log(&lane_user(), &format!("lane input {i}"), GENESIS_MS - 1))
        .map(TransactionEntrypoint::External)
        .collect();
    for tx in &expected {
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(tx.clone()));
        queue.push_with_lane_with_state(accepted, &state).unwrap();
    }

    let (first, lease) = lane
        .candidates(4, usize::MAX, &BTreeSet::new(), &budget)
        .unwrap();
    assert_eq!(
        first.len(),
        11,
        "a fresh lane frame must fit one complete global block"
    );
    assert_eq!(first, expected[..11]);
    assert!(lane.lease_is_current(&lease, &budget).unwrap());
    fixture.certify_entrypoints(1, 3, first);
    let full = fixture.chain.commit_entrypoints(Vec::new());
    assert_eq!(full.block().merged_entrypoint_count(), 11);
    assert_eq!(fixture.record().merged.height, 1);
    drop(lease);

    let (last, lease) = lane
        .candidates(5, usize::MAX, &BTreeSet::new(), &budget)
        .unwrap();
    assert_eq!(last, expected[11..]);
    assert!(lane.lease_is_current(&lease, &budget).unwrap());
    fixture.certify_entrypoints(2, 4, last);
    let remainder = fixture.chain.commit_entrypoints(Vec::new());
    assert_eq!(remainder.block().merged_entrypoint_count(), 1);
    assert_eq!(fixture.record().merged.height, 2);
}

/// The last allocation in this expansion reads the single candidate's JSON array.
/// An unfunded read must not produce a successful expansion with that candidate missing.
#[test]
fn merge_metadata_depth_one_short_defers_then_includes_the_same_candidate() {
    use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
    use norito::core::{
        DecodeLimits, DecodeResourceError, with_decode_limits_measured, with_decode_limits_scope,
    };

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let key = lane_user();
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(GENESIS_MS - 7));
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "depth".parse().unwrap(),
        iroha_primitives::json::Json::from_str_norito("[1]").unwrap(),
    );
    let candidate = builder
        .with_instructions([Log::new(Level::INFO, "lane array".into())])
        .with_metadata(metadata)
        .sign(key.private_key());
    fixture.certify(1, 3, vec![candidate.clone()]);
    let proposal = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "global", GENESIS_MS - 1)],
    );
    let input = TransactionEntrypoint::External(candidate);
    let original = norito::codec::Encode::encode(&input);
    let state = fixture.chain.state();
    let attempt = || {
        expand(
            state,
            &proposal,
            &*fixture.stores,
            Duration::ZERO,
            &mut ProposalReadScope::new(),
        )
    };
    let budget = |bytes| DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX);
    let (funded, usage) = with_decode_limits_measured(budget(usize::MAX), attempt);
    let funded = funded.unwrap();
    assert_eq!(funded.entrypoints.as_slice(), std::slice::from_ref(&input));
    drop(funded);

    let exact = usage.total_allocated_bytes();
    let short = exact.checked_sub(1).expect("array allocation charged");
    match with_decode_limits_scope(budget(short), attempt) {
        Err(MergeError::RoutingDeferred(owner)) => {
            let refusal = owner.decode_refusal().expect("original array read");
            assert!(
                matches!(refusal.resource_error(),
                    DecodeResourceError::TotalAllocationExceeded { attempted, limit }
                        if usize::try_from(attempted) == Ok(exact) && usize::try_from(limit) == Ok(short)
                ),
                "{refusal:?}"
            );
        }
        Err(other) => panic!("unexpected merge error: {other:?}"),
        Ok(expansion) => panic!(
            "local refusal produced a completed merge of {} candidates",
            expansion.entrypoints.len()
        ),
    }
    let retry = with_decode_limits_scope(budget(exact), attempt).unwrap();
    assert_eq!(retry.entrypoints.len(), 1);
    assert_eq!(
        norito::codec::Encode::encode(&retry.entrypoints[0]),
        original
    );

    // The same bytes really do violate a protocol depth limit of one.
    let view = state.view();
    let mut admission = Admissibility::of(&view).unwrap();
    admission.limits.max_metadata_depth = std::num::NonZeroU16::new(1).unwrap();
    assert!(!admission.admits(&input, &proposal).unwrap());
}

#[test]
fn global_blocks_merge_fresh_lane_blocks_and_drop_what_they_must_not_execute() {
    let mut fixture = Fixture::start();
    let record = fixture.record();
    assert_eq!(
        record.created_at, 1,
        "genesis creates the policy's fixed lane"
    );
    assert_eq!(record.active_from, 3);
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.chain.height(), 3);

    // A valid lane block may carry a transaction routed elsewhere. A duplicate across
    // the global prefix and lane input is dropped during merge; within-lane duplicates
    // are rejected by actual lane admission before they can be certified.
    let routed = fixture.log(&lane_user(), "lane", GENESIS_MS - 10);
    let misrouted = fixture.log(&other_user(), "misrouted", GENESIS_MS - 9);
    let direct_duplicate = fixture.log(&lane_user(), "also in global prefix", GENESIS_MS - 11);
    let tip = fixture.certify(
        1,
        3,
        vec![routed.clone(), misrouted.clone(), direct_duplicate.clone()],
    );
    fixture.chain.commit(vec![direct_duplicate.clone()]);
    let merged = fixture.chain.committed(4);
    assert_eq!(merged.block().merged_entrypoint_count(), 1);
    assert_eq!(
        merged
            .block()
            .external_entrypoints_slice()
            .iter()
            .filter(|input| input.hash() == direct_duplicate.hash_as_entrypoint())
            .count(),
        1,
        "the same genuine lane input already in the global prefix executes exactly once"
    );
    for transaction in [&direct_duplicate, &routed] {
        let input_index = merged
            .block()
            .external_entrypoints_slice()
            .iter()
            .position(|input| input.hash() == transaction.hash_as_entrypoint())
            .expect("the original input is retained exactly once");
        let (_, output) = merged
            .block()
            .network_output_at(u32::try_from(input_index).unwrap())
            .expect("the original input owns a Network output");
        assert!(
            output.result.0.is_ok(),
            "the original input must execute successfully: {:?}",
            output.result
        );
    }
    let routed_hash = TransactionEntrypoint::External(routed.clone()).hash();
    let execution = merged
        .block()
        .execution_context()
        .expect("original executed context");
    let context = execution
        .external
        .iter()
        .find(|context| context.entrypoint_hash == routed_hash)
        .expect("the exact merged source has an execution context");
    assert_eq!(
        context,
        &ExternalExecutionContext::new(routed_hash, record.lane, record.dataspace)
    );
    assert_eq!(
        context.lane_id, LANE,
        "retired Nexus defaults cannot remap a merged lane to zero"
    );
    let plan = iroha_data_model::block::lane_admission::RoutingPlan::single(
        iroha_data_model::block::lane_admission::RoutingDecision::new(
            record.lane,
            record.dataspace,
        ),
    );
    assert_eq!(context.routing_plan_digest, plan.digest());
    assert_eq!(context.routing_plan_legs.len(), 1);
    assert_eq!(
        execution
            .external
            .iter()
            .filter(|row| row.entrypoint_hash == routed_hash)
            .count(),
        1
    );

    assert!(
        fixture.committed(&routed),
        "the routed transaction executes"
    );
    assert!(
        !fixture.committed(&misrouted),
        "a misrouted one has no effect"
    );
    let record = fixture.record();
    assert_eq!(record.merged.height, 1);
    assert_eq!(record.merged.block_hash, tip.0);
    assert_eq!(record.merged_at, 4);

    // Blocks without new lane blocks merge nothing.
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.record().merged.height, 1);

    // Lane block 2, anchored at 3, merged at 8 > 3 + A: stale, merged without effect.
    let late = fixture.log(&lane_user(), "late", GENESIS_MS - 8);
    fixture.certify(2, 3, vec![late.clone()]);
    fixture.chain.commit(Vec::new());
    assert_eq!(
        fixture.chain.committed(8).block().merged_entrypoint_count(),
        0
    );
    assert!(
        !fixture.committed(&late),
        "a stale block's transactions do not execute"
    );
    assert_eq!(
        fixture.record().merged.height,
        2,
        "the frontier moves past it"
    );
}

#[test]
fn malformed_merges_are_invalid_and_missing_blocks_pending() {
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let created = GENESIS_MS - 10;
    let tx = fixture.log(&lane_user(), "lane", created);
    let tip = fixture.certify(1, 3, vec![tx]);
    let record = fixture.record();
    let merge = SumeragiLaneMerge {
        lane: LANE,
        incarnation: record.incarnation,
        from: 1,
        to: 1,
        tip_hash: tip.0,
        tip_result: fixture
            .stores
            .block(LANE, &record.incarnation, 1)
            .expect("original lane storage read")
            .expect("certified lane block is present")
            .result
            .0,
    };
    let expand_with = |merges: &[SumeragiLaneMerge], floor: u64| {
        expand(
            fixture.chain.state(),
            &fixture.proposal(merges, floor),
            &*fixture.stores,
            Duration::ZERO,
            &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        )
    };
    let expand_at = |merges: &[SumeragiLaneMerge]| expand_with(merges, created + 1);
    assert!(expand_at(&[merge]).is_ok());
    // The time floor must be exactly one millisecond after the latest merged transaction.
    assert!(matches!(
        expand_with(&[merge], created + 2),
        Err(MergeError::Invalid(_))
    ));
    // A tip that is not the lane's committed block, a gap, another incarnation, a lane that
    // does not exist: invalid.
    for bad in [
        SumeragiLaneMerge {
            tip_hash: [9; 32],
            ..merge
        },
        SumeragiLaneMerge {
            tip_result: [9; 32],
            ..merge
        },
        SumeragiLaneMerge { from: 2, ..merge },
        SumeragiLaneMerge {
            incarnation: [7; 32],
            ..merge
        },
        SumeragiLaneMerge {
            lane: LaneId::new(5),
            ..merge
        },
    ] {
        assert!(
            matches!(expand_at(&[bad]), Err(MergeError::Invalid(_))),
            "{bad:?} is invalid"
        );
    }
    // Heights the local store has not committed: pending, never a verdict.
    assert!(matches!(
        expand_at(&[SumeragiLaneMerge { to: 2, ..merge }]),
        Err(MergeError::Pending(_))
    ));
    // A leader's proposal merges what the store holds.
    let proposed = propose(
        &fixture.chain.state().view(),
        &*fixture.stores,
        fixture.chain.height() + 1,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .expect("fixture lane storage available");
    assert_eq!(
        proposed,
        MergeProposal {
            merges: vec![merge],
            transactions: 1,
            time_floor_ms: created + 1,
        }
    );
}

#[test]
fn expansion_consumes_only_the_exact_original_proposal() {
    let fixture = Fixture::start();
    let proposal = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "original proposal", GENESIS_MS - 1)],
    );
    let expansion = expand(
        fixture.chain.state(),
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    let mut foreign = proposal.clone();
    let mut context = foreign.execution_context().cloned().unwrap_or_default();
    context.version = context.version.wrapping_add(1);
    foreign.set_execution_context(Some(context));
    let foreign_hash = foreign.hash();
    let (returned, reason) = expansion
        .apply(
            foreign,
            fixture.chain.state(),
            fixture.chain.state().state_view_generation(),
        )
        .unwrap_err();
    assert_eq!(
        returned.hash(),
        foreign_hash,
        "refusal preserves the caller's original"
    );
    assert!(matches!(reason, MergeError::Invalid(_)));
    let expansion = expand(
        fixture.chain.state(),
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    let expected = proposal.canonical_proposal_wire_hash().unwrap();
    let (retained, input, held) = expansion
        .apply(
            proposal,
            fixture.chain.state(),
            fixture.chain.state().state_view_generation(),
        )
        .unwrap();
    assert_eq!(retained.canonical_proposal_wire_hash().unwrap(), expected);
    assert!(input.merges.is_empty());
    assert!(held.is_empty());
}

#[test]
fn expansion_refuses_equivalent_foreign_state_and_changed_publication() {
    let mut fixture = Fixture::start();
    let foreign = Fixture::start();
    let state = std::sync::Arc::clone(fixture.chain.state());
    let proposal = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "original proposal", GENESIS_MS - 1)],
    );
    let expected = proposal.canonical_proposal_wire_hash().unwrap();
    let expansion = expand(
        &state,
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    assert_eq!(
        state.state_view_generation(),
        foreign.chain.state().state_view_generation()
    );
    let (returned, reason) = expansion
        .apply(
            proposal,
            foreign.chain.state(),
            foreign.chain.state().state_view_generation(),
        )
        .unwrap_err();
    assert!(matches!(reason, MergeError::Pending(_)));
    assert_eq!(returned.canonical_proposal_wire_hash().unwrap(), expected);

    let expansion = expand(
        &state,
        &returned,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    let captured = state.state_view_generation();
    fixture.chain.commit(Vec::new());
    assert_ne!(state.state_view_generation(), captured);
    let (returned, reason) = expansion.apply(returned, &state, captured).unwrap_err();
    assert!(
        matches!(reason, MergeError::SourceChanged { authenticated_generation, observed_generation }
        if authenticated_generation == captured && observed_generation == state.state_view_generation())
    );
    assert_eq!(returned.canonical_proposal_wire_hash().unwrap(), expected);

    let expansion = expand(
        &state,
        &returned,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    let (returned, reason) = expansion.apply(returned, &state, captured).unwrap_err();
    assert!(
        matches!(reason, MergeError::SourceChanged { authenticated_generation, observed_generation }
        if authenticated_generation == state.state_view_generation() && observed_generation == captured)
    );
    assert_eq!(returned.canonical_proposal_wire_hash().unwrap(), expected);
}

/// A denied global input must not enter the merge duplicate index or the
/// complete Merkle derivation, even with a genuine nonempty lane suffix.
#[test]
fn merge_never_hashes_a_refused_global_input() {
    use iroha_data_model::transaction::signed::identity_probe::Watch;

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    fixture.certify(
        1,
        3,
        vec![fixture.log(&lane_user(), "lane work", GENESIS_MS - 7)],
    );
    let original = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "original", GENESIS_MS - 1)],
    );
    assert_eq!(original.lane_merge().unwrap().merges.len(), 1);
    let state = fixture.chain.state();
    for (algorithm, denied) in [(Algorithm::MlDsa, true), (Algorithm::Ed25519, false)] {
        let key = KeyPair::random_with_algorithm(algorithm);
        let input = fixture.log(&key, "global input", GENESIS_MS - 1);
        let authority = input.authority().clone();
        let mut proposal = original.clone();
        let mut context = proposal.execution_context().unwrap().clone();
        context.external[0].entrypoint_hash = input.hash_as_entrypoint();
        proposal.set_external_entrypoints(vec![TransactionEntrypoint::External(input)]);
        proposal.set_execution_context(Some(context));
        let original_header = proposal.header();
        let raw = Watch::new(&authority);
        let expansion = expand(
            state,
            &proposal,
            &*fixture.stores,
            Duration::ZERO,
            &mut ProposalReadScope::new(),
        )
        .unwrap();
        assert_eq!(raw.hashes() == 0, denied, "merge duplicate index");
        let block = expansion
            .apply(proposal, state, state.state_view_generation())
            .unwrap()
            .0;
        assert_eq!(raw.hashes() == 0, denied, "merge root materialization");
        if denied {
            assert_eq!(block.header(), original_header);
            assert_eq!(block.merged_entrypoint_count(), 0);
        } else {
            assert_eq!(block.merged_entrypoint_count(), 1);
        }
    }
}

/// A certified lane candidate that fails its own checks before identity (here A: the global
/// policy denies its algorithm, which the lane does not check) is dropped unhashed and
/// unrouted, although the lane policy routes its account to the lane it came from. The lane
/// account's candidate in the same lane block is the admitted control.
#[test]
fn merge_never_hashes_a_lane_candidate_before_its_own_checks() {
    use crate::sumeragi::lanes::routing::{RoutingSnapshot, route_probe};
    use iroha_data_model::transaction::signed::identity_probe::Watch;

    let denied_key = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let mut policy = policy();
    policy.routes.push(SumeragiLaneRoute {
        lane: LANE,
        account: Some(AccountId::new(denied_key.public_key().clone()).to_string()),
        instruction: None,
    });
    let mut fixture = Fixture::start_with_policy_and_configure(policy, |_| {});
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let denied = fixture.log(&denied_key, "denied candidate", GENESIS_MS - 7);
    let admitted = fixture.log(&lane_user(), "admitted candidate", GENESIS_MS - 6);
    fixture.certify(1, 3, vec![denied.clone(), admitted.clone()]);
    let proposal = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "global", GENESIS_MS - 1)],
    );
    assert_eq!(proposal.lane_merge().unwrap().merges.len(), 1);
    let state = fixture.chain.state();
    {
        // The denied candidate's own route is the lane it was certified in.
        let view = state.view();
        let candidate = TransactionEntrypoint::External(denied.clone());
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(&candidate));
        assert_eq!(
            RoutingSnapshot::of(&view)
                .unwrap()
                .inputs(view.world())
                .route(&accepted, proposal.header().height().get())
                .unwrap(),
            Some(LANE)
        );
    }
    let raw = Watch::new(denied.authority());
    let control = Watch::new(admitted.authority());
    let routes = route_probe::Watch::new(denied.authority());
    let control_routes = route_probe::Watch::new(admitted.authority());
    let expansion = expand(
        state,
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut ProposalReadScope::new(),
    )
    .unwrap();
    assert_eq!(raw.hashes(), 0, "merge candidate identity index");
    assert_eq!(routes.routes(), 0, "the denied candidate was routed");
    assert!(control.hashes() > 0, "the admitted candidate is identified");
    assert!(
        control_routes.routes() > 0,
        "the admitted candidate is routed"
    );
    let block = expansion
        .apply(proposal, state, state.state_view_generation())
        .unwrap()
        .0;
    assert_eq!(raw.hashes(), 0, "merge root materialization");
    let merged: Vec<_> = block
        .external_entrypoints_slice()
        .iter()
        .filter_map(|entrypoint| match entrypoint {
            TransactionEntrypoint::External(tx) => Some(tx.authority().clone()),
            _ => None,
        })
        .collect();
    assert_eq!(block.merged_entrypoint_count(), 1);
    assert!(merged.contains(admitted.authority()));
    assert!(!merged.contains(denied.authority()));
}

/// A proposal's own signed input that the block's gate refuses is never routed in the merge:
/// routing derives digests from an input's content. Under a decode budget that covers only
/// the committed routing snapshot, routing this input's custom instruction would defer. The
/// proposal has no merge section, and the gate's refusal is still the expansion's held
/// refusal, so the rescue counts and static validation see the same refusal.
#[test]
fn merge_never_routes_a_refused_own_input() {
    use crate::sumeragi::lanes::routing::RoutingSnapshot;
    use iroha_data_model::{isi::CustomInstruction, transaction::signed::identity_probe::Watch};
    use iroha_executor_data_model::isi::multisig::{
        MultisigInstructionBox, MultisigProposalNonce, MultisigPropose,
    };

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let original = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "original", GENESIS_MS - 1)],
    );
    assert!(original.lane_merge().is_none());
    let denied_key = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let denied = fixture.chain.sign(
        &denied_key,
        [InstructionBox::from(CustomInstruction::new(
            iroha_primitives::json::Json::new(MultisigInstructionBox::Propose(
                MultisigPropose::new(
                    AccountId::new(other_user().public_key().clone()),
                    MultisigProposalNonce::new([0x72; 32]).unwrap(),
                    vec![],
                    None,
                ),
            )),
        ))],
        GENESIS_MS - 1,
    );
    let mut proposal = original.clone();
    let mut context = proposal.execution_context().unwrap().clone();
    context.external[0].entrypoint_hash = denied.hash_as_entrypoint();
    proposal.set_external_entrypoints(vec![TransactionEntrypoint::External(denied.clone())]);
    proposal.set_execution_context(Some(context));
    let state = fixture.chain.state();
    let height = proposal.header().height().get();
    let budget = |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 64);
    let snapshot_bytes = {
        let view = state.view();
        let snapshot_bytes = norito::with_decode_limits_scope(budget(usize::MAX), || {
            RoutingSnapshot::of(&view).unwrap();
            usize::MAX
                - norito::core::active_decode_limits_remaining()
                    .unwrap()
                    .max_total_allocated_bytes()
        });
        // The control: under this budget the same route defers.
        norito::with_decode_limits_scope(budget(snapshot_bytes), || {
            let routing = RoutingSnapshot::of(&view).unwrap();
            let entry = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(
                &proposal.external_entrypoints_slice()[0],
            ));
            let reason = routing
                .inputs(view.world())
                .route(&entry, height)
                .unwrap_err();
            assert!(reason.decode_refusal().is_some());
        });
        snapshot_bytes
    };
    let raw = Watch::new(denied.authority());
    let expansion = norito::with_decode_limits_scope(budget(snapshot_bytes), || {
        expand(
            state,
            &proposal,
            &*fixture.stores,
            Duration::ZERO,
            &mut ProposalReadScope::new(),
        )
    });
    assert!(
        expansion.is_ok(),
        "the refused input was routed: {:?}",
        expansion.as_ref().err()
    );
    assert_eq!(raw.hashes(), 0);
    let expansion = expansion.unwrap();
    assert!(
        !expansion.held.is_empty() && expansion.held.fits(1),
        "the gate's refusal was dropped without a merge section"
    );
}

/// Above height two the parent-service preparation projects the proposal's header, which
/// rebuilds the Merkle root over the retained prefix when the merge section counts merged
/// entrypoints. A proposal as received never carries them, so the executor's preparation of
/// the original proposal refuses that shape before the projection, with the merge's own
/// reason: a refused input in the prefix is never hashed. The well-formed original passes the
/// same preparation.
#[test]
fn a_proposal_carrying_merged_entrypoints_is_refused_before_its_prefix_is_hashed() {
    use crate::sumeragi::certified_chain::{
        ParentServiceError, ParentServicePreparation, admit_parent_service_fixture,
    };
    use iroha_data_model::transaction::signed::identity_probe::Watch;

    let _epoch = crossbeam_epoch::pin();
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let routed = fixture.log(&lane_user(), "certified", GENESIS_MS - 10);
    fixture.certify(1, 3, vec![routed.clone()]);
    let mut proposal = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "original", GENESIS_MS - 9)],
    );
    let height = proposal.header().height().get();
    assert!(height > 2);
    let mut well_formed = proposal.clone();
    let denied_key = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let denied = fixture.log(&denied_key, "refused prefix", GENESIS_MS - 9);
    // The refused input, then one entrypoint the merge section counts as merged.
    let mut context = proposal.execution_context().unwrap().clone();
    context.external[0].entrypoint_hash = denied.hash_as_entrypoint();
    context.external.push(ExternalExecutionContext::new(
        routed.hash_as_entrypoint(),
        LANE,
        DataSpaceId::new(0),
    ));
    context.lane_merge.as_mut().unwrap().merged_count = 1;
    proposal.set_external_entrypoints(vec![
        TransactionEntrypoint::External(denied.clone()),
        TransactionEntrypoint::External(routed),
    ]);
    proposal.set_execution_context(Some(context));
    let state = Arc::clone(fixture.chain.state());
    admit_parent_service_fixture(&mut proposal, &state.ivm_execution_budget()).unwrap();
    admit_parent_service_fixture(&mut well_formed, &state.ivm_execution_budget()).unwrap();
    {
        let view = state.view();
        let mut control = ParentServicePreparation::default();
        control.prepare(&view, height - 1).unwrap();
        control
            .prepare_original_proposal_qc(
                &view,
                &well_formed,
                crate::block::ValidBlock::gate_inputs_before_validation(&well_formed, &view, None)
                    .as_ref(),
                None,
            )
            .unwrap();
        let mut prepared = ParentServicePreparation::default();
        prepared.prepare(&view, height - 1).unwrap();
        let inputs =
            crate::block::ValidBlock::gate_inputs_before_validation(&proposal, &view, None)
                .unwrap();
        assert!(!inputs.is_covered(0));
        let raw = Watch::new(denied.authority());
        let outcome = prepared.prepare_original_proposal_qc(&view, &proposal, Some(&inputs), None);
        assert_eq!(raw.hashes(), 0, "the projection hashed the refused prefix");
        let error = outcome
            .err()
            .expect("a proposal never carries merged entrypoints");
        assert!(
            matches!(&error, ParentServiceError::Invalid(reason)
                if reason == "a proposal carries merged entrypoints"),
            "{error:?}"
        );
    }
    let raw = Watch::new(denied.authority());
    let error = expand(
        &state,
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut ProposalReadScope::new(),
    )
    .err()
    .expect("the merge refuses the same shape");
    assert!(
        matches!(&error, MergeError::Invalid(reason)
            if reason == "a proposal carries merged entrypoints"),
        "{error:?}"
    );
    assert_eq!(raw.hashes(), 0);
}

/// A complete retry must compare the original proposal before installing new
/// execution roots. A genuine merge cannot repair a foreign global Merkle root.
#[test]
fn merge_cannot_replace_a_foreign_original_root() {
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    fixture.certify(
        1,
        3,
        vec![fixture.log(&lane_user(), "certified", GENESIS_MS - 3)],
    );
    let original = fixture.chain.proposal(
        None,
        vec![fixture.log(&other_user(), "global", GENESIS_MS - 1)],
    );
    let mut payload = original.payload().clone();
    payload.header.merkle_root = Some(HashOf::from_untyped_unchecked(Hash::new(b"foreign root")));
    let proposal = SignedBlock::unsigned_with_payload(payload);
    let state = fixture.chain.state();
    let expansion = expand(
        state,
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut ProposalReadScope::new(),
    )
    .unwrap();
    let (returned, error) = expansion
        .apply(proposal.clone(), state, state.state_view_generation())
        .unwrap_err();
    assert!(
        matches!(error, MergeError::Invalid(reason) if reason.contains("proposal header commitments"))
    );
    assert_eq!(returned.header(), proposal.header());
    assert_eq!(returned.merged_entrypoint_count(), 0);
}

/// A caller's transient gate refusal survives the handoff into an actual lane merge.
/// On retry the original alignment fault rejects, with the same successor custody.
#[test]
fn merge_retries_the_original_alignment_fault_after_a_local_refusal() {
    use crate::{
        block::{BlockValidationError, ValidBlock},
        sumeragi::{certified_chain::SuccessorContextPreparation, network_topology::Topology},
    };
    use iroha_data_model::{
        parameter::system::ConsensusMode, transaction::signed::identity_probe::Watch,
    };

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    fixture.certify(
        1,
        3,
        vec![fixture.log(&lane_user(), "certified", GENESIS_MS - 5)],
    );
    let key = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let input = fixture.log(&key, "global", GENESIS_MS - 1);
    let authority = input.authority().clone();
    let mut proposal = fixture.chain.proposal(None, vec![input]);
    let mut context = proposal.execution_context().unwrap().clone();
    context.external[0].entrypoint_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"another input"));
    proposal.set_execution_context(Some(context));
    let available = fixture.chain.author_proposal(
        proposal.clone(),
        iroha_sumeragi::types::ControlWitness::empty(),
    );
    let state = fixture.chain.state();
    let pool = state.ivm_execution_budget();
    let height = proposal.header().height().get();
    let cadence = Duration::from_millis(
        state
            .view()
            .world()
            .consensus_schedule()
            .ready(height)
            .unwrap()
            .params
            .block_time_ms,
    );
    let topology = Topology::new(
        fixture
            .chain
            .validators()
            .iter()
            .map(|(peer, _)| peer.clone()),
    );
    let bindings =
        crate::state::asset_uid::binding_custody::retry::BindingPreparations::try_new(&pool)
            .unwrap();
    let controls = crate::execution_attempt::PolicyDecodeControls::try_new(&pool).unwrap();
    let mut successor = SuccessorContextPreparation::default();
    let mut validate = |held| {
        let expansion = expand_for_validation(
            state,
            &proposal,
            &*fixture.stores,
            Duration::ZERO,
            &mut ProposalReadScope::new(),
            held,
        )
        .unwrap();
        ValidBlock::validate_sumeragi_block(
            proposal.clone(),
            &topology,
            fixture.chain.genesis_account(),
            cadence,
            ConsensusMode::Permissioned,
            fixture.chain.root_scope(),
            expansion,
            available.header(),
            available.payload().as_slice(),
            state,
            None,
            &bindings,
            None,
            &mut successor,
            &controls,
        )
        .unpack(|_| {})
        .err()
        .expect("the original fault prevents acceptance")
    };
    let raw = Watch::new(&authority);
    let held = {
        let view = state.view();
        let limits = norito::core::EncodeWorkLimits {
            max_frame_bytes: 1 << 20,
            max_byte_visits: 64,
            max_operations: 1 << 20,
            max_depth: 64,
        };
        let mut checked = None;
        let _ = norito::core::with_bounded_encode_work(limits, || {
            checked = ValidBlock::gate_inputs_before_validation(&proposal, &view, None);
            Ok(())
        });
        checked.unwrap().into_refusals()
    };
    assert!(!held.is_empty());
    let (returned, error) = validate(held);
    assert!(
        matches!(*error, BlockValidationError::ExecutionDeferred(_)),
        "{error:?}"
    );
    assert_eq!(raw.hashes(), 0);
    assert_eq!(returned.header(), proposal.header());
    assert_eq!(returned.merged_entrypoint_count(), 0);
    let (returned, error) = validate(HeldBlockInputs::default());
    assert!(
        matches!(&*error, BlockValidationError::ExecutionContextInvalid(reason)
        if reason.contains("execution context entrypoint hash mismatch at index 0")),
        "{error:?}"
    );
    assert!(raw.hashes() > 0);
    assert_eq!(returned.merged_entrypoint_count(), 1);
    assert_eq!(state.view().height(), 3);
}

#[test]
fn merged_rejection_event_retains_the_original_native_proposal_header() {
    use crate::{
        block::{BlockValidationError, ValidBlock},
        sumeragi::{network_topology::Topology, schedule},
    };
    use iroha_data_model::{
        block::error::BlockRejectionReason,
        events::pipeline::{BlockStatus, PipelineEventBox},
        parameter::system::ConsensusMode,
    };

    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let transaction = fixture.log(&lane_user(), "original merged source", GENESIS_MS - 1);
    fixture.certify(1, 3, vec![transaction]);
    let state = fixture.chain.state();
    let view = state.view();
    let height = fixture.chain.height() + 1;
    let scheduled = view.world().consensus_schedule().ready(height).unwrap();
    let cadence = Duration::from_millis(scheduled.params.block_time_ms);
    let parent = fixture.chain.committed(height - 1);
    let merges = propose(
        &view,
        &*fixture.stores,
        height,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .expect("fixture lane storage available");
    assert_eq!(merges.transactions, 1);
    // The source and certified lane are genuine. Only the proposed global cadence is
    // invalid, so validation must emit a deterministic rejection after expansion.
    let proposal = payload::assemble_with_merges(
        state,
        Assembly {
            parent: parent.block(),
            view: 0,
            cadence: cadence.checked_sub(Duration::from_millis(1)).unwrap(),
            proposed_time: std::time::Duration::ZERO,
        },
        &[],
        &merges,
    )
    .unwrap();
    let original_header = proposal.header();
    let bytes = proposal.encode_wire().unwrap();
    let header = BlockHeader {
        instance: fixture.chain.instance(),
        epoch: schedule::core_epoch(&scheduled.epoch).unwrap().id,
        height,
        origin_view: original_header.view_change_index(),
        parent_hash: parent.core_hash(),
        parent_result: parent.result(),
        payload_hash: payload_hash(&*fixture.crypto, &bytes),
        availability_digest: Hash32::ZERO,
        payload_len: u32::try_from(bytes.len()).unwrap(),
        proposer: 0,
        skipped_leaders: Vec::new(),
        control_witness: iroha_sumeragi::types::ControlWitness::default(),
    };
    // The negative changes only the global cadence; availability uses the original
    // chain's authenticated schedule, proposer custody and State allocation pool.
    let header = fixture
        .chain
        .author_payload(header, bytes.clone())
        .header()
        .clone();
    let topology = Topology::new(
        fixture
            .chain
            .validators()
            .iter()
            .map(|(peer, _)| peer.clone()),
    );
    drop(view);
    let expansion = expand(
        state,
        &proposal,
        &*fixture.stores,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    let generation = state.state_view_generation();
    let mut events = Vec::new();
    let (rejected, error) = ValidBlock::validate_sumeragi_block(
        proposal,
        &topology,
        fixture.chain.genesis_account(),
        cadence,
        ConsensusMode::Permissioned,
        fixture.chain.root_scope(),
        expansion,
        &header,
        &bytes,
        state,
        None,
        &crate::state::asset_uid::binding_custody::retry::BindingPreparations::try_new(
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap(),
        None,
        &mut crate::sumeragi::certified_chain::SuccessorContextPreparation::default(),
        &crate::execution_attempt::PolicyDecodeControls::try_new(&state.ivm_execution_budget())
            .unwrap(),
    )
    .unpack(|event| events.push(event))
    .err()
    .expect("wrong original cadence must reject");
    assert!(matches!(
        *error,
        BlockValidationError::BlockTimeBeforeRequiredFloor { .. }
    ));
    assert_eq!(rejected.merged_entrypoint_count(), 1);
    assert_ne!(
        rejected.header(),
        original_header,
        "expanded roots are a different header"
    );
    let [PipelineEventBox::Block(event)] = events.as_slice() else {
        panic!("exactly one authenticated rejection: {events:?}");
    };
    assert_eq!(event.header, original_header);
    assert_eq!(
        event.status,
        BlockStatus::Rejected(BlockRejectionReason::BlockInThePast)
    );
    assert_eq!(state.state_view_generation(), generation);
    assert_eq!(state.view().height(), 3);
}

#[test]
fn leader_proposal_preserves_local_storage_error_instead_of_omitting_lane_work() {
    struct FailedStore;
    impl LaneBlockSource for FailedStore {
        fn tip(
            &self,
            _: LaneId,
            _: &[u8; 32],
        ) -> Result<Option<u64>, crate::execution_attempt::ExecutionAttemptError<std::io::Error>>
        {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "exact fixture custody failure",
            )
            .into())
        }
        fn block(
            &self,
            _: LaneId,
            _: &[u8; 32],
            _: u64,
        ) -> Result<
            Option<CommittedLaneBlock>,
            crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
        > {
            panic!("tip failure must stop proposal before reading a block")
        }
        fn proposal_block(
            &self,
            lane: LaneId,
            incarnation: &[u8; 32],
            height: u64,
            _: &crate::sumeragi::lanes::ProposalReadScope,
        ) -> Result<
            Option<CommittedLaneBlock>,
            crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
        > {
            self.block(lane, incarnation, height)
        }
        fn execution_block(
            &self,
            lane: LaneId,
            incarnation: &[u8; 32],
            height: u64,
            _request: &crate::sumeragi::lanes::ProposalReadScope,
        ) -> Result<
            Option<CommittedLaneBlock>,
            crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
        > {
            self.block(lane, incarnation, height)
        }
        fn execution_wait_for(
            &self,
            lane: LaneId,
            incarnation: &[u8; 32],
            height: u64,
            timeout: Duration,
            _request: &crate::sumeragi::lanes::ProposalReadScope,
        ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
            self.wait_for(lane, incarnation, height, timeout)
        }
        fn release_cancelled_proposal_reads(&self) {}
        fn wait_for(
            &self,
            _: LaneId,
            _: &[u8; 32],
            _: u64,
            _: Duration,
        ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
            panic!("proposal does not wait through a storage error")
        }
    }
    let mut fixture = Fixture::start();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let error = propose(
        &fixture.chain.state().view(),
        &FailedStore,
        fixture.chain.height() + 1,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .expect_err("a leader must not silently omit lane work after a storage failure");
    assert_eq!(error.io_kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), "exact fixture custody failure");
}

#[path = "merge_tests/sealed_entrypoints.rs"]
mod sealed_entrypoints;

#[path = "merge_tests/opening_retirement.rs"]
mod opening_retirement;

#[test]
fn admissibility_retains_original_committed_policy_and_limits_across_publication() {
    use iroha_data_model::{
        crypto_admission_policy::CryptoAdmissionPolicyV1, parameter::system::TransactionParameter,
    };
    use std::num::NonZeroU64;

    let state = State::new_for_testing(
        World::new(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let publish = |algorithm, max_bytes| {
        let mut block = state.world.block();
        block
            .set_parameter_for_testing(
                CryptoAdmissionPolicyV1::new(vec![algorithm])
                    .unwrap()
                    .into_parameter()
                    .unwrap(),
            )
            .unwrap();
        block
            .set_parameter_for_testing(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(max_bytes).unwrap(),
            )))
            .unwrap();
        block.commit();
    };
    publish(Algorithm::Ed25519, 131_072);
    let original_view = state.view();
    let original_parameters = original_view.world().transaction_admission_parameters();
    publish(Algorithm::Secp256k1, 262_144);
    let current_view = state.view();
    let current_parameters = current_view.world().transaction_admission_parameters();
    assert!(!std::ptr::eq(original_parameters, current_parameters));

    norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 128), || {
        let original = Admissibility::of(&original_view).expect("retained original policy");
        let current = Admissibility::of(&current_view).expect("new committed policy");
        assert!(std::ptr::eq(
            original.policy,
            original_parameters.require_crypto_policy().unwrap()
        ));
        assert!(std::ptr::eq(
            current.policy,
            current_parameters.require_crypto_policy().unwrap()
        ));
        assert_eq!(original.policy.allowed_algorithms(), &[Algorithm::Ed25519]);
        assert_eq!(current.policy.allowed_algorithms(), &[Algorithm::Secp256k1]);
        assert_eq!(original.limits.max_tx_bytes.get(), 131_072);
        assert_eq!(current.limits.max_tx_bytes.get(), 262_144);
        assert_eq!(
            original.max_clock_drift,
            original_parameters.sumeragi().max_clock_drift()
        );
        assert_eq!(
            current.max_clock_drift,
            current_parameters.sumeragi().max_clock_drift()
        );
        assert_eq!(original.network, *original_view.network_id());
        assert_eq!(current.network, *current_view.network_id());
    });
}

#[test]
fn admissibility_defers_missing_original_policy_after_later_policy_publication() {
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;

    let state = State::new_for_testing(
        World::new(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let original_view = state.view();
    let mut block = state.world.block();
    block
        .set_parameter_for_testing(
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])
                .unwrap()
                .into_parameter()
                .unwrap(),
        )
        .unwrap();
    block.commit();
    let current_view = state.view();
    assert!(Admissibility::of(&current_view).is_ok());
    norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 128), || {
        let Err(MergeError::RoutingDeferred(original)) = Admissibility::of(&original_view) else {
            panic!(
                "missing original policy must defer instead of accepting or rejecting a transaction"
            );
        };
        assert_eq!(
            original.reason(),
            ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable
        );
        assert!(original.decode_refusal().is_none());
        assert!(original.allocation_refusal().is_none());
    });
    assert!(
        original_view
            .world()
            .transaction_admission_parameters()
            .crypto_policy()
            .is_none()
    );
}
