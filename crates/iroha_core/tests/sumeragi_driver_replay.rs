//! Replay native Sumeragi actions through the node kernel with production BLS keys and frames.
//! The timeout case also observes persistence, a refused directory sync, retry and restart.
//! The paid transaction case loses pending Core feedback and boots from durable data.

#[path = "sumeragi_driver_replay/apply.rs"]
mod apply;
#[cfg(feature = "iroha-core-tests")]
#[path = "sumeragi_driver_replay/joined.rs"]
mod joined;
#[cfg(feature = "iroha-core-tests")]
#[path = "sumeragi_driver_replay/store.rs"]
mod store;
#[path = "sumeragi_driver_replay/votes.rs"]
mod votes;

use std::{io, path::Path, sync::Arc};

use iroha_allocation::AllocationBudget;
use iroha_core::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    crypto::{BlsCrypto, KeyPairSigner},
    driver::{
        Completion, DriverConfig, Kernel, KernelStart, Op,
        ingress::{Ingress, IngressLimits},
        persist::{self, Write},
        serve,
        traits::RecordStore,
    },
    records::{Faults, FileRecordStore, FsStep},
};
use iroha_crypto::{Algorithm, KeyPair, bls_normal_pop_prove};
use iroha_sumeragi::{
    api::{Action, CommittedTip, Event, Init, LocalParams},
    crypto::{Signer, Verifier},
    message::{TimeoutVote, TrafficClass, WireMessage},
    safety::{RecordState, SafetyRecord},
    testing::TEST_EPOCH,
    types::{ChainParams, Committee, ConfigSlot, Hash32, HeightConfig, ValidatorIndex},
};
use parking_lot::Mutex;

const INSTANCE: Hash32 = Hash32([5; 32]);

#[derive(Default)]
struct FileAttempts {
    active: bool,
    staging: bool,
    refuse_sync: bool,
    steps: Vec<&'static str>,
}

#[derive(Default)]
struct FileHook(Mutex<FileAttempts>);

impl Faults for FileHook {
    fn before(&self, step: FsStep, _: &Path) -> io::Result<()> {
        let mut state = self.0.lock();
        if state.active {
            if step == FsStep::CreateTemp {
                state.staging = true;
            }
            if state.staging {
                let name = match step {
                    FsStep::CreateTemp => "create",
                    FsStep::WriteTemp => "head",
                    FsStep::WriteTempRest => "tail",
                    FsStep::SyncFile => "syncFile",
                    FsStep::Rename => "rename",
                    FsStep::SyncDir => "syncDir",
                    other => panic!("unexpected file stage {other:?}"),
                };
                state.steps.push(name);
                if step == FsStep::SyncDir {
                    state.staging = false;
                    if std::mem::take(&mut state.refuse_sync) {
                        return Err(io::Error::other("injected directory sync failure"));
                    }
                }
            }
        }
        Ok(())
    }
}

struct Validators {
    pairs: Vec<(KeyPair, Vec<u8>)>,
    committee: Committee,
    signers: Vec<Arc<KeyPairSigner>>,
    local: Arc<KeyPairSigner>,
}

impl Validators {
    fn height_config(&self) -> HeightConfig {
        HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: self.committee.clone(),
            params: ChainParams::default(),
        }
    }
    fn new(count: u8) -> Self {
        let pairs: Vec<_> = (1..=count)
            .map(|seed| {
                let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
                let pop = bls_normal_pop_prove(pair.private_key()).unwrap();
                (pair, pop)
            })
            .collect();
        let mut signers: Vec<_> = pairs
            .iter()
            .map(|(pair, _)| Arc::new(KeyPairSigner::new(pair).unwrap()))
            .collect();
        signers.sort_by(|a, b| a.public_key().cmp(b.public_key()));
        let committee =
            Committee::new(signers.iter().map(|s| s.public_key().clone()).collect()).unwrap();
        Self {
            pairs,
            committee,
            local: Arc::clone(&signers[0]),
            signers,
        }
    }

    fn signer(&self, index: ValidatorIndex) -> &Arc<KeyPairSigner> {
        &self.signers[usize::try_from(index).unwrap()]
    }

    fn crypto(&self) -> BlsCrypto {
        let crypto = BlsCrypto::new();
        crypto
            .admit_committee(
                self.pairs
                    .iter()
                    .map(|(pair, pop)| (pair.public_key(), pop.as_slice())),
            )
            .unwrap();
        crypto
    }
}

fn start(vals: &Validators, record: RecordState, now: u64, budget: AllocationBudget) -> Kernel {
    let config = vals.height_config();
    let start = KernelStart {
        body_custody: iroha_core::sumeragi::driver::custody::BodyCustody::unbounded(),
        allocation_budget: budget,
        local: LocalParams::default(),
        init: Init {
            instance: INSTANCE,
            records: vec![(vals.local.public_key().clone(), record, false)],
            genesis_height: 0,
            demotion_window: 128,
            nonce: 1,
            tip: CommittedTip {
                height: 0,
                block_hash: Hash32([0xa0; 32]),
                result: Hash32([0xa1; 32]),
                header: None,
                commit_qc: None,
            },
            configs: vec![
                (1, ConfigSlot::Ready(config.clone())),
                (2, ConfigSlot::Ready(config)),
            ],
            recent_headers: Vec::new(),
        },
        signers: vec![vals.local.clone()],
        crypto: Box::new(vals.crypto()),
        hasher: Box::new(BlsCrypto::new()),
        now,
        ingress: Arc::new(Mutex::new(Ingress::new(IngressLimits::default()))),
        config: DriverConfig::default(),
    };
    Kernel::start(start).unwrap().0
}

fn write_from(ops: Vec<Op>) -> (u64, Write) {
    let mut writes = ops.into_iter().filter_map(|op| match op {
        Op::Persist { seq, write } => Some((seq, write)),
        Op::Send {
            msg: WireMessage::Timeout(_),
            ..
        } => panic!("timeout escaped before durability"),
        _ => None,
    });
    let result = writes.next().expect("record write");
    assert!(writes.next().is_none());
    result
}

fn held_timeouts(kernel: &Kernel) -> Vec<TimeoutVote> {
    kernel
        .held()
        .into_iter()
        .filter_map(|action| match action {
            Action::Broadcast {
                msg: WireMessage::Timeout(vote),
                ..
            } => Some(*vote),
            _ => None,
        })
        .collect()
}

#[test]
fn timed_out_vote_waits_for_directory_sync_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let hook = Arc::new(FileHook::default());
    let records = FileRecordStore::open_with_faults(
        dir.path().join("records"),
        dir.path().join("log"),
        hook.clone(),
    )
    .unwrap();
    let vals = Validators::new(4);
    let key = vals.local.public_key().clone();
    let crypto = vals.crypto();
    let budget = AllocationBudget::new(1 << 28);
    let bodies = FileBodyStore::open(
        &dir.path().join("bodies"),
        &INSTANCE,
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
    )
    .unwrap();
    let initial = SafetyRecord::fresh(INSTANCE, TEST_EPOCH.id, key.clone(), 0, None);
    records
        .write(&INSTANCE, &key, &initial.encode(&crypto).unwrap())
        .unwrap();
    let mut kernel = start(
        &vals,
        records.load(&INSTANCE, &key).unwrap(),
        0,
        budget.clone(),
    );
    // Finish any startup record before the observation begins.
    let mut prior_durable = 0;
    loop {
        let ops = kernel.poll(0);
        if ops.is_empty() {
            break;
        }
        for op in ops {
            if let Op::Persist { seq, write } = op {
                let result = persist::perform(&records, &bodies, &crypto, write);
                assert!(result.is_ok());
                kernel.complete(0, Completion::Persisted { seq, result });
                prior_durable = seq;
            }
        }
    }
    assert_eq!(kernel.backlog().writes, 0);
    assert!(kernel.held().is_empty());
    let now = 60_000;
    let tick = kernel.next_input(now).expect("due input");
    assert_eq!(tick, Event::Tick);
    let actions = kernel.handle_observed(now, tick);
    let mut trace = vec![format!("start {prior_durable} {now}")];
    let mut reservation = None;
    let mut votes = Vec::new();
    for action in actions {
        match action {
            Action::PersistSafety(record) if record.timeout.is_some() => {
                assert!(reservation.is_none());
                trace.push(format!(
                    "reserve {} {}",
                    record.height,
                    record.timeout_view().unwrap()
                ));
                reservation = Some(record);
            }
            Action::Broadcast { to, msg } => {
                let WireMessage::Timeout(vote) = &msg else {
                    continue;
                };
                assert!(reservation.is_some());
                assert_eq!(to.as_slice(), &vals.committee.members()[1..]);
                let packet = hex::encode(msg.encode().unwrap());
                trace.push(format!("broadcast {} {} {packet}", vote.height, vote.view));
                votes.push((**vote).clone());
            }
            _ => {}
        }
    }
    let record = reservation.expect("Core reservation");
    let first = votes.first().expect("Core timeout broadcast").clone();
    assert_eq!(
        (record.instance, record.epoch, &record.key),
        (INSTANCE, TEST_EPOCH.id, &key)
    );
    assert_eq!(record.height, first.height);
    let reserved = record.timeout.as_ref().unwrap();
    assert_eq!(
        (reserved.view, &reserved.high_pqc),
        (first.view, &first.high_pqc)
    );
    let verifier = Verifier::new(&crypto, &INSTANCE, &TEST_EPOCH.id, &vals.committee);
    for vote in &votes {
        assert_eq!(vote, &first);
        assert_eq!(vote.signer, 0);
        verifier.verify_timeout_signature(vote).unwrap();
    }
    let held = held_timeouts(&kernel);
    assert_eq!(held, votes);
    trace.push(format!("hold {}", held.len()));
    let bytes = record.encode(&crypto).unwrap();
    trace.push(format!("bytes {}", hex::encode(&bytes)));
    let (seq, write) = write_from(kernel.poll(now));
    assert_eq!(write, Write::Record(record.clone()));
    trace.push(format!("begin {seq} {now}"));
    *hook.0.lock() = FileAttempts {
        active: true,
        refuse_sync: true,
        ..FileAttempts::default()
    };
    let result = persist::perform(&records, &bodies, &crypto, write);
    assert_eq!(result, Err(Write::Record(record.clone())));
    trace.extend(hook.0.lock().steps.drain(..).map(String::from));
    kernel.complete(now, Completion::Persisted { seq, result });
    assert_eq!(held_timeouts(&kernel), votes);
    trace.push(format!("failed {seq}"));
    // Rename succeeded before the failing sync; read visibility alone cannot release a vote.
    let load = || match records.load(&INSTANCE, &key).unwrap() {
        RecordState::Present(bytes) => bytes,
        other => panic!("missing record after rename: {other:?}"),
    };
    let visible = load();
    assert_eq!(visible, bytes);
    trace.push(format!("visible {}", hex::encode(visible)));
    let retry = now + DriverConfig::default().backoff.delay(1);
    let early = kernel.poll(retry - 1);
    assert!(early.iter().all(|op| !matches!(
        op,
        Op::Persist { .. }
            | Op::Send {
                msg: WireMessage::Timeout(_),
                ..
            }
    )));
    trace.push(format!("waiting {}", retry - 1));
    assert_eq!(held_timeouts(&kernel), votes);
    let (retry_seq, write) = write_from(kernel.poll(retry));
    assert_eq!((retry_seq, &write), (seq, &Write::Record(record.clone())));
    trace.push(format!("retry {retry_seq} {retry}"));
    let result = persist::perform(&records, &bodies, &crypto, write);
    assert!(result.is_ok());
    trace.extend(hook.0.lock().steps.drain(..).map(String::from));
    kernel.complete(
        retry,
        Completion::Persisted {
            seq: retry_seq,
            result,
        },
    );
    trace.push(format!("durable {retry_seq}"));
    assert!(held_timeouts(&kernel).is_empty());
    let mut sent = Vec::new();
    for op in kernel.poll(retry) {
        if let Op::Send { to, msg } = op {
            let WireMessage::Timeout(vote) = &msg else {
                continue;
            };
            assert_eq!(to.as_slice(), &vals.committee.members()[1..]);
            let peers = to
                .iter()
                .map(|key| vals.committee.index_of(key).unwrap().to_string())
                .collect::<Vec<_>>()
                .join(" ");
            let frame = serve::frame(&msg).expect("timeout transport frame");
            assert_eq!(frame.instance, INSTANCE);
            assert_eq!(frame.class, TrafficClass::Control);
            assert_eq!(
                WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap(),
                msg
            );
            let packet = hex::encode(&frame.bytes[..]);
            trace.push(format!(
                "sent {} {} {packet} {peers}",
                vote.height, vote.view
            ));
            sent.push((**vote).clone());
        }
    }
    assert_eq!(sent, votes);
    let loaded = load();
    let decoded = SafetyRecord::decode(&crypto, &loaded).unwrap();
    assert_eq!(decoded, *record);
    trace.push(format!("loaded {}", hex::encode(&loaded)));
    let views = [
        decoded.proposal.as_ref().map(|p| p.view),
        decoded.prepare.map(|p| p.view),
        decoded.timeout_view(),
        decoded.lock.as_ref().map(|q| q.view),
        decoded.high_tc.as_ref().map(|tc| tc.view),
    ]
    .map(|view| view.map_or_else(|| "-".to_owned(), |v| v.to_string()));
    trace.push(format!("views {}", views.join(" ")));
    drop(kernel);
    let fresh = start(&vals, RecordState::Present(loaded), retry, budget);
    let status = fresh.core().status();
    assert!(!status.abstaining && !status.unanchored && status.halted.is_none());
    assert_eq!(
        (status.height, status.view),
        (record.height, record.resume_view())
    );
    trace.push(format!("restored {} {}", status.height, status.view));
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_DRIVER_TRACE") {
        std::fs::write(path, trace.join("\n") + "\n").unwrap();
    }
}
