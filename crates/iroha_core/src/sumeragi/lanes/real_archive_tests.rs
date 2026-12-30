//! The current lane stores over a private copy of one original Taira seat's lane frames.
//!
//! Tests using real archives are ignored and name their inputs through the environment. No network data is
//! part of this repository:
//! - `TAIRA_REAL_LANES`: one seat's `lanes` directory (one folder per lane instance),
//! - `TAIRA_REAL_STATE`: a directory with `world.sumeragi_lanes.json`, `world.parameters.json`,
//!   `state.network_id.json` and `state.chain_id.json` of the certified State at the cut,
//! - `TAIRA_REAL_CONTEXTS`: the seat's store root, which holds `native-contexts`. Only the test
//!   of retired lanes needs it.
//!
//! Opening a store takes its lock and may remove unfinished temporary files, so every test
//! works on its own copy and never opens the named directory.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_data_model::{
    parameter::{Parameter, system::SumeragiConsensusMode},
    sumeragi_lanes::SumeragiLaneState,
};
use iroha_fs::{OwnerDirectory, RetainedFile};
use iroha_sumeragi::message::BlockHeader;
use norito::core as ncore;

use super::{
    merge::LaneBlockSource as _,
    original::{LaneCutTip, OriginalBatch},
    registry::{LaneStoreAuthorities, LaneStoreAuthority, LaneStores},
    store::LaneFrameRead,
    *,
};
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    state::{State, World},
    sumeragi::{
        availability_schedule::AvailabilitySchedule,
        block_store::Staging,
        crypto::BlsCrypto,
        driver::{
            SharedCrypto,
            traits::{Executor as _, PublicationError},
        },
        durable_record_codec::{decode_header, field_range},
        executor::{ExecutorContext, StateExecutor},
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

const LANE_5: LaneId = LaneId::new(5);

fn input(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}"))
}

fn json(name: &str) -> norito::json::Value {
    let text = std::fs::read_to_string(input("TAIRA_REAL_STATE").join(name)).unwrap();
    norito::json::from_str(&text).unwrap()
}

fn member(value: &norito::json::Value, name: &str) -> norito::json::Value {
    value
        .as_object()
        .and_then(|object| object.get(name))
        .unwrap_or_else(|| panic!("the State extract has no `{name}`"))
        .clone()
}

/// The certified State's original lane component and policy, decoded by the current types.
struct Original {
    network: NetworkId,
    chain_id: String,
    lanes: SumeragiLaneState,
    policy: SumeragiLanePolicy,
}

impl Original {
    fn load() -> Self {
        let network: String = norito::json::from_value(json("state.network_id.json")).unwrap();
        let policy = member(
            &member(&member(&json("world.parameters.json"), "blocks"), "custom"),
            "sumeragi_lane_policy",
        );
        Self {
            network: network.parse().unwrap(),
            chain_id: norito::json::from_value(json("state.chain_id.json")).unwrap(),
            lanes: norito::json::from_value(member(&json("world.sumeragi_lanes.json"), "blocks"))
                .unwrap(),
            policy: norito::json::from_value(member(&policy, "payload")).unwrap(),
        }
    }

    fn record(&self, lane: LaneId) -> &SumeragiLaneRecord {
        self.lanes.lane(lane).expect("the State keeps this lane")
    }

    /// Stores over `root` whose authority is each lane record's own pinned committee.
    fn stores(&self, root: &Path, state: &State) -> LaneStores {
        let crypto = BlsCrypto::new();
        for record in &self.lanes.lanes {
            crypto
                .admit_committee(
                    record
                        .committee
                        .iter()
                        .map(|seat| (seat.peer.public_key(), seat.pop.as_slice())),
                )
                .expect("the original committee proves possession of its keys");
        }
        let crypto: SharedCrypto = Arc::new(crypto);
        let schedules = self
            .lanes
            .lanes
            .iter()
            .map(|record| {
                let instance = incarnation_instance(
                    &*crypto,
                    &self.network,
                    &self.chain_id,
                    record.lane,
                    &record.incarnation,
                );
                let config = lane_height_config(record).unwrap();
                let cut = LaneCutTip::from_frontier(&record.merged);
                (
                    (record.lane, record.incarnation),
                    Arc::new(Pinned {
                        instance,
                        config,
                        cut,
                    }),
                )
            })
            .collect();
        LaneStores::new(
            root.to_path_buf(),
            self.network,
            self.chain_id.clone(),
            crypto,
            state.ivm_execution_budget(),
            Arc::new(Authorities(schedules)),
        )
    }
}

/// One lane record's own authority, with its State cursor as the lane cut tip.
struct Pinned {
    instance: Hash32,
    config: HeightConfig,
    cut: Option<LaneCutTip>,
}

impl AvailabilitySchedule for Pinned {
    fn instance(&self) -> Hash32 {
        self.instance
    }

    fn height_config(
        &self,
        _: u64,
    ) -> Result<Option<iroha_sumeragi::availability::SourceConfig>, Attempt<io::Error>> {
        Ok(Some(self.config.clone().into()))
    }

    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.cut
    }
}

struct Authorities(BTreeMap<(LaneId, [u8; 32]), Arc<Pinned>>);

impl LaneStoreAuthorities for Authorities {
    fn authority(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        _: Hash32,
    ) -> Result<Option<LaneStoreAuthority>, Attempt<io::Error>> {
        Ok(self
            .0
            .get(&(lane, *incarnation))
            .map(|schedule| LaneStoreAuthority {
                schedule: Arc::<Pinned>::clone(schedule),
            }))
    }
}

/// Create each lane folder and frame privately before copying any archive bytes.
fn copy_lanes(source: &Path) -> io::Result<tempfile::TempDir> {
    let source = OwnerDirectory::open(source)?;
    let copy = tempfile::tempdir()?;
    let root = OwnerDirectory::open(copy.path())?;
    source.visit_entries(|lane| {
        let original = source.open_child(lane)?;
        let target = root.create_private_child(lane)?;
        original.visit_entries(|name| {
            let mut frame = original
                .open_retained_regular_optional(name)?
                .ok_or(io::ErrorKind::NotFound)?;
            let mut output = RetainedFile::create_new_private(target.path().join(name))?;
            io::copy(frame.file_mut(), output.file_mut())?;
            frame.revalidate()?;
            output.seal()?;
            target.revalidate()
        })
    })?;
    Ok(copy)
}

#[test]
fn lane_copy_keeps_empty_lanes_and_private_independent_frames() -> io::Result<()> {
    let source = tempfile::tempdir()?;
    let lane = source.path().join("lane");
    std::fs::create_dir(&lane)?;
    std::fs::create_dir(source.path().join("empty"))?;
    let name = "00000000000000000001.frame";
    let bytes = b"original frame";
    std::fs::write(lane.join(name), bytes)?;

    let copy = copy_lanes(source.path())?;
    let root = OwnerDirectory::open(copy.path())?;
    assert!(root.open_private_child("empty")?.entries(1)?.is_empty());
    let copied = root.open_private_child("lane")?;
    assert_eq!(copied.read(name, bytes.len())?.as_slice(), bytes);
    assert_ne!(
        copied.open_retained_private(name)?.identity()?,
        RetainedFile::open_regular(lane.join(name))?.identity()?
    );
    Ok(())
}

fn on_sumeragi_thread(test: impl FnOnce() + Send + 'static) {
    crate::sumeragi::threads::sumeragi_thread_builder("taira-lanes-test")
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

/// Ask the actual global executor for the next payload over `lanes` and the copied stores.
///
/// The global chain is a signed fixture; its lane component and policy are the original ones.
/// Local refusals are retried as the driver does, and the final answer is returned twice to
/// show whether it sticks.
fn propose_over(
    original: &Original,
    lanes: SumeragiLaneState,
) -> [Result<Option<usize>, PublicationError>; 2] {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    // The original records become active after global height 3.
    while chain.height() < 4 {
        chain.commit(Vec::new());
    }
    let state = Arc::clone(chain.state());
    {
        let mut parameters =
            crate::state::parameter_cell_block_for_testing(&state.world).expect("funded cell");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(original.policy.clone().into_custom_parameter()),
            &state.ivm_execution_budget(),
        )
        .expect("install the original lane policy in the funded fixture");
        parameters.commit();
        let mut cell = state.world.sumeragi_lanes.block();
        *cell.get_mut() = lanes;
        cell.commit();
    }
    let copy = copy_lanes(&input("TAIRA_REAL_LANES")).unwrap();
    let mut executor = StateExecutor::spawn(ExecutorContext {
        time_source: chain.execution_time_source(),
        state: Arc::clone(&state),
        native_context_archive: Arc::new(
            crate::query::native_context_archive::NativeContextArchive::open(
                state.kura(),
                state.ivm_execution_budget(),
                state.kura().native_context_archive_max_bytes(),
            )
            .unwrap(),
        ),
        queue: None,
        staging: Staging::new(),
        events: tokio::sync::broadcast::channel(16).0,
        genesis_account: chain.genesis_account().clone(),
        consensus_mode: SumeragiConsensusMode::Permissioned.into(),
        root_scope: chain.root_scope(),
        applied: (chain.height(), chain.committed(chain.height()).core_hash()),
        crypto: Some(Arc::new(BlsCrypto::new())),
        applied_watch: Arc::new(global::AppliedWatch::new(
            chain.height(),
            Some(chain.committed(chain.height()).block_hash()),
        )),
        lane_blocks: Arc::new(original.stores(copy.path(), &state)),
    })
    .unwrap();
    let height = chain.height() + 1;
    let until = Instant::now() + Duration::from_secs(300);
    let mut build = || loop {
        match executor.build(height, 0, 1 << 20, 100) {
            Err(PublicationError::Retryable(_) | PublicationError::Deferred(_))
                if Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            answer => break answer.map(|built| built.map(|built| built.payload.as_slice().len())),
        }
    };
    [build(), build()]
}

/// The first current-format global height needs a proposal, whatever the lane stores hold.
#[test]
#[ignore = "needs TAIRA_REAL_LANES and TAIRA_REAL_STATE"]
fn original_lane_frames_do_not_stop_global_proposals() {
    on_sumeragi_thread(|| {
        let original = Original::load();
        assert_eq!(original.record(LANE_5).closing, None);
        let answers = propose_over(&original, original.lanes.clone());
        eprintln!(
            "first answer: {:?}\nsecond answer: {:?}",
            answers[0], answers[1]
        );
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    });
}

/// Control: the same State and folders without lane 5's record. The five lanes that never had
/// a block and the retired lane 6, whose frames are still on disk, let the proposal through.
#[test]
#[ignore = "needs TAIRA_REAL_LANES and TAIRA_REAL_STATE"]
fn empty_and_retired_original_lanes_do_not_stop_global_proposals() {
    on_sumeragi_thread(|| {
        let original = Original::load();
        let mut lanes = original.lanes.clone();
        lanes.lanes.retain(|record| record.lane != LANE_5);
        let listed = lanes
            .lanes
            .iter()
            .map(|record| (record.lane.as_u32(), record.merged.height))
            .collect::<Vec<_>>();
        assert_eq!(listed, [(1, 0), (2, 0), (3, 0), (4, 0), (7, 0)]);
        let answers = propose_over(&original, lanes);
        eprintln!(
            "first answer: {:?}\nsecond answer: {:?}",
            answers[0], answers[1]
        );
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    });
}

/// Opening each active lane's store: lane 5 reports its State cursor, the others are empty.
#[test]
#[ignore = "needs TAIRA_REAL_LANES and TAIRA_REAL_STATE"]
fn original_lane_stores_open_at_their_state_cursor() {
    on_sumeragi_thread(|| {
        let original = Original::load();
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let copy = copy_lanes(&input("TAIRA_REAL_LANES")).unwrap();
        let stores = original.stores(copy.path(), chain.state());
        let answers = original
            .lanes
            .lanes
            .iter()
            .map(|record| {
                let until = Instant::now() + Duration::from_secs(300);
                let tip = loop {
                    match stores.tip(record.lane, &record.incarnation) {
                        Err(error)
                            if error.io_kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < until =>
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        answer => break answer.map_err(|error| error.to_string()),
                    }
                };
                eprintln!("lane {}: {tip:?}", record.lane.as_u32());
                (record, tip)
            })
            .collect::<Vec<_>>();
        for (record, tip) in answers {
            assert_eq!(tip, Ok(Some(record.merged.height)), "lane {}", record.lane);
        }
    });
}

/// The identity that the current line computes for an original lane is the one its original
/// blocks and State carry: folder name, genesis hash, genesis result and epoch ID.
#[test]
#[ignore = "needs TAIRA_REAL_LANES and TAIRA_REAL_STATE"]
fn original_lane_identity_is_unchanged() {
    let original = Original::load();
    let crypto = BlsCrypto::new();
    let mut differing = Vec::new();
    for record in &original.lanes.lanes {
        let lane = record.lane.as_u32();
        let instance = incarnation_instance(
            &crypto,
            &original.network,
            &original.chain_id,
            record.lane,
            &record.incarnation,
        );
        let genesis = (
            lane_genesis_hash(&original.network, record).0,
            lane_genesis_result(record).0,
        );
        let folder = input("TAIRA_REAL_LANES").join(hex::encode(instance.0));
        eprintln!(
            "lane {lane}: instance {} folder {} epoch {}",
            hex::encode(instance.0),
            folder.is_dir(),
            hex::encode(genesis.1),
        );
        if !folder.is_dir() {
            differing.push(format!("lane {lane}: no folder of the computed instance"));
        }
        // A lane without blocks keeps its genesis in the State cursor.
        if record.merged.height == 0 && genesis != (record.merged.block_hash, record.merged.result)
        {
            differing.push(format!(
                "lane {lane}: genesis differs from the State cursor"
            ));
        }
        let config = lane_height_config(record).unwrap();
        for height in 1..=record.merged.height {
            let raw = std::fs::read(folder.join(store::frame_name(height))).unwrap();
            let header = original_header(&raw);
            assert_eq!((header.height, header.instance), (height, instance));
            let expected_parent = (height == 1).then_some(genesis);
            if header.epoch != config.epoch.id {
                differing.push(format!(
                    "lane {lane} height {height}: header epoch {:?}, computed {:?}",
                    header.epoch, config.epoch.id
                ));
            }
            if expected_parent.is_some_and(|(hash, result)| {
                (header.parent_hash.0, header.parent_result.0) != (hash, result)
            }) {
                differing.push(format!("lane {lane}: block 1 does not extend the genesis"));
            }
        }
        eprintln!("lane {lane}: {} headers compared", record.merged.height);
    }
    assert!(
        differing.is_empty(),
        "{} differences, first: {:?}",
        differing.len(),
        differing.first()
    );
}

/// The header of an original frame. Its encoding is the same in both releases.
fn original_header(raw: &[u8]) -> BlockHeader {
    let view = ncore::from_bytes_view(raw).unwrap();
    let body = view.as_bytes();
    ncore::with_payload_ctx_schema_and_flags(body, view.schema(), view.flags(), || {
        let header = field_range(body, &mut 0)?;
        decode_header(&body[header])
    })
    .unwrap()
}

/// Every original frame of `record`, authenticated one by one like any historical frame: header,
/// content, result and the whole committee certificate. Block 1 extends the lane genesis, each
/// block its predecessor, and the last one is the State's own cursor.
fn authenticate_all(original: &Original, record: &SumeragiLaneRecord) -> usize {
    let bls = BlsCrypto::new();
    bls.admit_committee(
        record
            .committee
            .iter()
            .map(|seat| (seat.peer.public_key(), seat.pop.as_slice())),
    )
    .expect("the original committee proves possession of its keys");
    let crypto: SharedCrypto = Arc::new(bls);
    let schedule: Arc<dyn AvailabilitySchedule> = Arc::new(Pinned {
        instance: incarnation_instance(
            &*crypto,
            &original.network,
            &original.chain_id,
            record.lane,
            &record.incarnation,
        ),
        config: lane_height_config(record).unwrap(),
        cut: LaneCutTip::from_frontier(&record.merged),
    });
    let config = lane_height_config(record).unwrap();
    let budget = iroha_allocation::AllocationBudget::new(1 << 28);
    let mut parent = (
        lane_genesis_hash(&original.network, record),
        lane_genesis_result(record),
    );
    let mut transactions = 0;
    for height in 1..=record.merged.height {
        let path = LaneFrameRead::path(&input("TAIRA_REAL_LANES"), schedule.instance(), height);
        let mut read = LaneFrameRead::open(
            &path,
            height,
            Arc::clone(&crypto),
            budget.clone(),
            Arc::clone(&schedule),
        )
        .unwrap_or_else(|error| panic!("lane {} block {height}: {error}", record.lane));
        let (body, qc) = loop {
            match read.poll() {
                Err(error) if error.io_kind() == io::ErrorKind::WouldBlock => {}
                answer => {
                    break answer.unwrap_or_else(|error| {
                        panic!("lane {} block {height}: {error}", record.lane)
                    });
                }
            }
        };
        let header = body.header();
        assert_eq!((header.parent_hash, header.parent_result), parent);
        assert_eq!(header.epoch, config.epoch.id);
        transactions += OriginalBatch::read(body.payload().as_slice(), &config, qc.result)
            .unwrap_or_else(|error| panic!("lane {} block {height}: {error}", record.lane))
            .tx_hashes
            .len();
        parent = (qc.block_hash, qc.result);
    }
    assert_eq!(
        (parent.0.0, parent.1.0),
        (record.merged.block_hash, record.merged.result),
        "the last frame is not the State cursor of lane {}",
        record.lane
    );
    transactions
}

/// The complete check of the preflight at the cut, and what it costs.
#[test]
#[ignore = "needs TAIRA_REAL_LANES and TAIRA_REAL_STATE"]
fn every_original_frame_of_an_active_lane_is_certified_by_its_committee() {
    on_sumeragi_thread(|| {
        let original = Original::load();
        for record in &original.lanes.lanes {
            let started = Instant::now();
            let transactions = authenticate_all(&original, record);
            eprintln!(
                "lane {}: {} frames, {transactions} transactions, {:?}",
                record.lane,
                record.merged.height,
                started.elapsed()
            );
        }
        assert!(original.record(LANE_5).merged.height > 0);
    });
}

/// A retired lane's committee is no longer in the State. The State's custody row still names
/// the last block; its chain of headers names the epoch, and the epoch is the hash of the lane
/// record with its committee. So a record from an untrusted copy is either the original or
/// refused here.
#[test]
#[ignore = "needs TAIRA_REAL_LANES, TAIRA_REAL_STATE and TAIRA_REAL_CONTEXTS"]
fn retired_original_lanes_prove_their_committee_from_the_state() {
    on_sumeragi_thread(|| {
        let original = Original::load();
        let root = input("TAIRA_REAL_CONTEXTS");
        let mut retired = 0;
        for row in &original.lanes.custody {
            let Some(height) = row.retired_at else {
                continue;
            };
            let record = record_before(&root, height, &row.incarnation);
            assert_eq!((record.lane, record.merged), (row.lane, row.merged));
            let transactions = authenticate_all(&original, &record);
            eprintln!(
                "lane {} retired at {height}: {} frames, {transactions} transactions",
                row.lane, row.merged.height
            );
            retired += 1;
        }
        assert!(retired > 0, "this State keeps no retired lane");
    });
}

/// One incarnation's record in the native context just below global `height`.
fn record_before(root: &Path, height: u64, incarnation: &[u8; 32]) -> SumeragiLaneRecord {
    let prefix = format!("{:020}-", height - 1);
    let name = std::fs::read_dir(root.join("native-contexts"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|name| name.starts_with(&prefix))
        .expect("the native context of this height");
    let digest = name[prefix.len()..].trim_end_matches(".nrt");
    let carrier = iroha_crypto::HashOf::from_untyped_unchecked(
        digest.parse::<iroha_crypto::Hash>().expect("carrier hash"),
    );
    let archive = crate::query::native_context_archive::NativeContextArchive::open_read_only(
        root,
        iroha_allocation::AllocationBudget::new(1 << 28),
        std::num::NonZeroUsize::new(64 << 20).unwrap(),
    )
    .unwrap();
    let bytes = archive.read_exact(height - 1, carrier).unwrap();
    let (at, _, lanes) =
        crate::query::native_receipts::lane_payload::lane_context_fields(bytes.as_slice()).unwrap();
    assert_eq!(at, height - 1);
    let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
    let (lanes, used) = ncore::decode_field_canonical::<SumeragiLaneState>(lanes).unwrap();
    assert!(used > 0);
    lanes
        .lanes
        .into_iter()
        .find(|record| &record.incarnation == incarnation)
        .expect("the lane was active just before it retired")
}
