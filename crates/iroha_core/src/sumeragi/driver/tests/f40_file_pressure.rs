//! F40 across the native persistence boundary. Only the deterministic prefix loses rows.
//! The four threaded drivers start with the same keys, signed records, disjoint full stores
//! and byte quotas, exchange encoded frames, commit, reopen the stores and commit again.
//! The entry-limit test adds offline, DA-only occupancy. Those original signed payloads
//! were never proposed or prepared and do not stand for a simulated voting history.
//! The application, signatures and committed chain use the existing driver fixtures.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write as _},
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_sumeragi::{
    api::CustodyClass,
    availability::{AvailabilitySource, AvailableBody},
    crypto::Verifier,
    safety::{RecordState, SafetyRecord},
    sim::{World, crypto::SimSigner, driver::encode_tx, records::LogEntry as SimEntry},
    testing::{FakeCrypto, author_body},
    topology::Topology,
    types::{ConfigSlot, Hash32, PublicKey},
};
use parking_lot::Mutex;

use super::{
    super::{
        Driver, DriverConfig, DriverHandle, DriverStart, NodeGate, RunningDriver, SharedCrypto,
        assemble_init,
        custody::{
            BodyCapacity, BodyCustody, BodyLedger, MAX_STORED_BODIES, RESERVE_RECORDS, record_bound,
        },
        traits::{
            BlockStore, BodyStore, Clock, Frame, LogEntry, Net, NoObserver, PendingSend,
            RecordStore, SendOutcome,
        },
    },
    conformance::disjoint_prefix,
    fakes::{FakeBlocks, FakeExecutor},
};
use crate::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    body_read::{BodyReadError, BodyReadJob, BodyReadPoll, BodyReader},
    body_record::PreparedBodyWrite,
    records::{FileRecordStore, install},
};

const FRESH_SLOTS: usize = MAX_STORED_BODIES - RESERVE_RECORDS as usize;

/// Keep a fixed device quota only when the simulator specified one. Otherwise the
/// driver and file store share the production capacity. Observe releases separately from prune.
struct Files {
    store: FileBodyStore,
    quota: Option<u64>,
    released: Mutex<BTreeSet<Hash32>>,
}

impl BodyReader for Files {
    fn begin_read(
        &self,
        source: AvailabilitySource,
    ) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        self.store.begin_read(source)
    }
}

impl BodyStore for Files {
    fn custody(&self) -> io::Result<BodyCustody> {
        let custody = self.store.custody()?;
        let Some(quota) = self.quota else {
            return Ok(custody);
        };
        assert_eq!(custody.capacity.limit(), quota);
        Ok(BodyCustody {
            capacity: BodyCapacity::fixed(quota),
            stored: custody.stored,
        })
    }

    fn put(&self, hash: &Hash32, body: &AvailableBody) -> io::Result<()> {
        self.store.put(hash, body)
    }

    fn release(&self, height: u64, hashes: &[Hash32]) -> io::Result<()> {
        self.store.release(height, hashes)?;
        if height == 1 {
            self.released.lock().extend(hashes.iter().copied());
        }
        Ok(())
    }

    fn prune_through(&self, height: u64) -> io::Result<()> {
        self.store.prune_through(height)
    }

    fn retirement_authorized(&self, height: u64) -> bool {
        self.store.retirement_authorized(height)
    }
}

/// All four clocks advance together. Run the original 30 s pacemaker rotations faster
/// without changing any consensus deadline, injecting timeouts or delaying a peer.
struct Elapsed(Instant);
impl Clock for Elapsed {
    fn now(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis())
            .unwrap()
            .saturating_mul(8)
    }
}

type Routes = Arc<Mutex<BTreeMap<PublicKey, DriverHandle>>>;

#[derive(Clone)]
struct Link {
    from: PublicKey,
    routes: Routes,
}

struct Delivery(Link, PublicKey, Frame);

impl PendingSend for Delivery {
    fn retry(self: Box<Self>) -> SendOutcome {
        let peer = self.0.routes.lock().get(&self.1).cloned();
        if peer.is_some_and(|handle| handle.deliver(&self.0.from, &self.2.bytes)) {
            SendOutcome::Admitted
        } else {
            SendOutcome::Backpressured(self)
        }
    }
}

impl Net for Link {
    fn send(&self, to: &PublicKey, frame: &Frame) -> SendOutcome {
        Box::new(Delivery(self.clone(), to.clone(), frame.clone())).retry()
    }
}

struct Peer {
    index: usize,
    root: tempfile::TempDir,
    quota: Option<u64>,
    occupancy: BTreeSet<Hash32>,
    key: PublicKey,
    blocks: Arc<FakeBlocks>,
    exec: FakeExecutor,
}

impl Peer {
    fn open(&self, instance: Hash32) -> (FileRecordStore, Files) {
        let path = self.root.path();
        let records = FileRecordStore::open(
            path.join("records"),
            path.join("keys").join("installation.log"),
        )
        .unwrap();
        let store = FileBodyStore::open(
            path,
            &instance,
            Arc::new(FakeCrypto::new()),
            self.quota
                .map_or_else(BodyLimits::default, |max_bytes| BodyLimits { max_bytes }),
            self.exec.budget.clone(),
        )
        .unwrap();
        (
            records,
            Files {
                store,
                quota: self.quota,
                released: Mutex::default(),
            },
        )
    }

    /// Materialize the simulator's durable device image, including the original key log
    /// and store id. No fresh-key assertion, fabricated safety record or new signature.
    fn seed(w: &World, index: usize, share: u64, original: &mut BTreeSet<Hash32>) -> Self {
        let inst = &w.instances[0];
        let machine = &w.machines[index];
        let replica = &w.replicas[index];
        assert_eq!(replica.machine, index);
        assert_eq!(replica.records.len(), 1);
        let (key, saved) = replica.records.first_key_value().unwrap();
        let record = &saved.record;
        assert!(record.prepare_signature.is_some() && record.lock.is_none());
        let first = record.first_prepare.as_ref().unwrap().0;
        let latest = record.prepare.unwrap();
        assert_ne!(first.block_hash, latest.block_hash);
        for vote in [first, latest] {
            assert!(replica.bodies.contains_key(&vote.block_hash));
        }
        let mut exec = FakeExecutor::new(inst.genesis_hash, inst.genesis_result, inst.config(1));
        exec.budget = replica.budget.clone();
        let peer = Self {
            index,
            root: tempfile::tempdir().unwrap(),
            quota: machine.profile.body_capacity,
            occupancy: BTreeSet::new(),
            key: key.clone(),
            blocks: Arc::new(FakeBlocks::default()),
            exec,
        };
        let (records, files) = peer.open(inst.id);
        for entry in &machine.keystore.log {
            let entry = match entry {
                SimEntry::Key { key, generated, id } => LogEntry::Key {
                    key: key.clone(),
                    generated: *generated,
                    store_id: *id,
                },
                SimEntry::Instance { instance, key, id } => LogEntry::Instance {
                    instance: *instance,
                    key: key.clone(),
                    store_id: *id,
                },
            };
            records.set_store_id(entry.store_id()).unwrap();
            records.append_log(&entry).unwrap();
        }
        assert_eq!(records.store_id().unwrap(), machine.store_id);
        for (hash, body) in &replica.bodies {
            assert!(original.insert(*hash));
            files.put(hash, body).unwrap();
        }
        if peer.quota.is_some() {
            assert_eq!(files.store.bytes().unwrap(), share);
        }
        records.write(&inst.id, key, &saved.bytes).unwrap();
        peer
    }

    /// Construct the rest of this device image offline. Use a separate, disjoint range
    /// of origin views for authentic DA statements, with the actual leader of each view.
    /// Neither the original safety record nor the simulator's consensus votes change.
    fn fill_entries(&mut self, w: &World, original: &mut BTreeSet<Hash32>) {
        assert!(self.quota.is_none());
        let inst = &w.instances[0];
        let config = inst.config(1);
        let topology = Topology::compute(
            &w.hasher,
            &inst.id,
            &config.epoch,
            &config.committee,
            1,
            0,
            inst.window,
            &[],
        );
        let signer = SimSigner::new(self.key.clone(), Some(self.index), Arc::clone(&w.log));
        let replica = &w.replicas[self.index];
        let template = replica.bodies.values().next().unwrap().header();
        let (_, files) = self.open(inst.id);
        let existing = files.store.stored().unwrap().len();
        assert_eq!(existing, replica.bodies.len());
        let cycle = u64::try_from(config.committee.n()).unwrap();
        let first = (1_u64 << 32..)
            .take(config.committee.n())
            .find(|&view| config.committee.get(topology.leader(view)) == Some(&self.key))
            .expect("each height-one member leads once per cycle");
        for index in 0..FRESH_SLOTS - existing {
            let view = first + cycle * u64::try_from(index).unwrap();
            let payload = encode_tx((1 << 48) + view, false, 0);
            let mut header = template.clone();
            header.origin_view = view;
            header.proposer = topology.leader(view);
            header.skipped_leaders = topology.skipped_leader_keys(&config.committee, view);
            header.payload_hash = iroha_sumeragi::preimage::payload_hash(&w.hasher, &payload);
            header.payload_len = u32::try_from(payload.len()).unwrap();
            header.availability_digest = Hash32::ZERO;
            let body = author_body(
                header,
                &payload,
                &config,
                &replica.budget,
                &w.hasher,
                &signer,
            );
            let hash = body.hash(&w.hasher);
            assert!(original.insert(hash));
            assert!(self.occupancy.insert(hash));

            // No driver runs during image construction. Use the exact production
            // encoder without rescanning the whole directory after each extra file.
            let mut prepared = PreparedBodyWrite::new(body.clone());
            let bytes = prepared.prepare(&replica.budget).unwrap();
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(files.store.body_path(1, &hash)).unwrap();
            file.write_all(bytes).unwrap();
            file.sync_data().unwrap();
            drop(file);
            let mut read = files.begin_read(body.source().clone()).unwrap();
            let BodyReadPoll::Ready(job) = read.poll(&replica.budget).unwrap() else {
                panic!("DA occupancy missing from disk")
            };
            let restored = job
                .complete(&replica.budget, &w.hasher)
                .unwrap_or_else(|_| panic!("invalid DA occupancy at origin view {view}"));
            assert_eq!(restored, body);
        }
        let inventory = files.custody().unwrap();
        assert_eq!(inventory.capacity.limit(), BodyLimits::default().max_bytes);
        assert_eq!(inventory.stored.len(), FRESH_SLOTS);
        assert!(inventory.stored.iter().all(|(h, _, _)| *h == 1));
        let mut ledger = BodyLedger::new(inventory);
        let max = u64::from(config.params.max_block_bytes);
        ledger.size_for(max);
        assert!(ledger.total() + (RESERVE_RECORDS + 1) * record_bound(max) < ledger.cap());
        assert!(!ledger.admits(CustodyClass::Proposal, true, 1, 0));
        assert!(ledger.admits(CustodyClass::Certified, true, record_bound(max), 0));
    }

    fn start(
        &self,
        w: &World,
        clock: Arc<Elapsed>,
        routes: &Routes,
    ) -> (RunningDriver, Arc<Files>) {
        let inst = &w.instances[0];
        let (records, files) = self.open(inst.id);
        let tip = self.blocks.height();
        let crypto: SharedCrypto = Arc::new(FakeCrypto::new());
        let found = install(
            &records,
            &*crypto,
            &inst.id,
            inst.epoch(0).id,
            &[(self.key.clone(), false)],
            0,
            None,
        )
        .unwrap();
        assert_eq!(records.store_id().unwrap(), w.machines[self.index].store_id);
        let RecordState::Present(bytes) = &found[0].1 else {
            panic!("lost safety record")
        };
        let record = SafetyRecord::decode(&*crypto, bytes).unwrap();
        assert_eq!((&record.key, record.instance), (&self.key, inst.id));
        if tip == 0 {
            let saved = &w.replicas[self.index];
            assert_eq!(&saved.records[&self.key].bytes, bytes);
            if self.quota.is_none() {
                assert_eq!(files.custody().unwrap().stored.len(), FRESH_SLOTS);
            }
            for body in saved.bodies.values() {
                let mut read = files.begin_read(body.source().clone()).unwrap();
                let BodyReadPoll::Ready(job) = read.poll(&self.exec.budget).unwrap() else {
                    panic!("missing original signed body")
                };
                let restored = job
                    .complete(&self.exec.budget, &*crypto)
                    .unwrap_or_else(|_| panic!("invalid signed body on disk"));
                assert_eq!(&restored, body);
            }
        } else {
            // R3: an applied height need not include this key's vote. A replica
            // that followed a quorum may still have its earlier signing record.
            let signed = w
                .log
                .lock()
                .unwrap()
                .max_signed_height(&self.key, &inst.id)
                .expect("the original Prepare was signed");
            assert!(
                (signed..=tip + 1).contains(&record.height),
                "peer {}: record {}, highest signature {signed}, tip {tip}",
                self.index,
                record.height
            );
            assert!(files.store.stored().unwrap().is_empty());
        }
        let init = assemble_init(
            &*self.blocks,
            inst.id,
            0,
            (inst.genesis_hash, inst.genesis_result),
            inst.window,
            found,
            (tip.max(1)..=tip + 2)
                .map(|h| (h, ConfigSlot::Ready(inst.config(h))))
                .collect(),
            w.init_for(self.index).nonce,
        )
        .unwrap();
        let files = Arc::new(files);
        let running = Driver::new(
            Arc::new(Link {
                from: self.key.clone(),
                routes: Arc::clone(routes),
            }),
            Arc::new(records),
            Arc::clone(&files),
            Arc::clone(&self.blocks),
            clock,
            self.exec.clone(),
            Arc::new(NoObserver),
        )
        .spawn(
            DriverConfig::default(),
            DriverStart {
                node_gate: Arc::new(NodeGate::new()),
                allocation_budget: self.exec.budget.clone(),
                local: inst.local,
                init,
                signers: vec![Arc::new(SimSigner::new(
                    self.key.clone(),
                    Some(self.index),
                    Arc::clone(&w.log),
                ))],
                crypto,
            },
        )
        .unwrap();
        routes.lock().insert(self.key.clone(), running.handle());
        (running, files)
    }
}

/// Each pass opens all eight file stores from scratch. A single identical queued transaction
/// drives one height. Wait for physical pruning before closing and reopening the four nodes.
fn commit(w: &World, peers: &[Peer], height: u64) -> Hash32 {
    let clock = Arc::new(Elapsed(Instant::now()));
    let routes = Routes::default();
    let drivers: Vec<_> = peers
        .iter()
        .map(|p| p.start(w, Arc::clone(&clock), &routes))
        .collect();
    for (peer, (driver, _)) in peers.iter().zip(&drivers) {
        peer.exec.add_tx((1 << 40) + height);
        driver.handle().transactions_available();
    }
    // The first entry-limited height unlinks 16,360 files, possibly in successive
    // waves as proposals reach more leaders. Allow for real disk service here only.
    // The driver clocks, capacity and all protocol deadlines stay unchanged.
    let watchdog = if height == 1 && peers.iter().any(|peer| !peer.occupancy.is_empty()) {
        Duration::from_secs(600)
    } else {
        Duration::from_secs(100)
    };
    let started = Instant::now();
    loop {
        let mut all = true;
        for (peer, (driver, files)) in peers.iter().zip(&drivers) {
            assert!(driver.handle().halted().is_none());
            all &=
                peer.exec.state.lock().applied.0 == height && files.retirement_authorized(height);
        }
        // Avoid repeatedly traversing an entire store while another peer is releasing.
        // The applied watermark alone does not establish physical retirement.
        if all
            && drivers
                .iter()
                .all(|(_, files)| files.store.bytes().unwrap() == 0)
        {
            break;
        }
        assert!(
            started.elapsed() < watchdog,
            "F40 stalled at {height}, driver status and released counts: {:?}",
            drivers
                .iter()
                .map(|(driver, files)| (driver.handle().status(), files.released.lock().len()))
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let inst = &w.instances[0];
    let config = inst.config(height);
    let verifier = Verifier::new(&w.hasher, &inst.id, &config.epoch.id, &config.committee);
    let mut agreed = None;
    let mut released = 0;
    for (peer, (driver, files)) in peers.iter().zip(drivers) {
        driver.shutdown();
        let hashes = files.released.lock();
        released += usize::from(!hashes.is_empty() && hashes.is_superset(&peer.occupancy));
        let limit = peer.quota.unwrap_or_else(|| {
            BodyLimits::default().max_bytes + record_bound(u64::from(config.params.max_block_bytes))
        });
        assert_eq!(files.custody().unwrap().capacity.limit(), limit);
        let (body, qc) = peer.blocks.committed_body(height).unwrap().unwrap();
        assert!(verifier.verify_commit_qc(&qc, Some(body.header())));
        let signed = qc.preimage();
        for key in config.committee.keys_of(&qc.signers).unwrap() {
            assert!(w.log.lock().unwrap().was_signed(key, &signed));
        }
        let value = qc.value();
        assert_eq!(*agreed.get_or_insert(value), value);
        assert_eq!(
            peer.exec.state.lock().applied,
            (height, qc.block_hash, qc.result)
        );
    }
    if height == 1 {
        assert!(
            released >= config.committee.q(),
            "must free disjoint stores before quorum"
        );
    }
    let violations = w.log.lock().unwrap().take_violations();
    assert!(violations.is_empty(), "{violations:?}");
    agreed.unwrap().0
}

#[test]
fn f40_file_stores_reopen_full_then_release_commit_and_restart() {
    const HEAL: u64 = 176_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let mut sc = scenario();
    let reserve = (RESERVE_RECORDS + 1) * record_bound(u64::from(sc.params.max_block_bytes));
    for (m, share) in shares.into_iter().enumerate() {
        let mut profile = sc.profile(m);
        profile.body_capacity = Some(reserve + share);
        sc.set_profile(m, profile);
    }
    let mut world = World::new(sc);
    world.run_until(HEAL - 6_001);
    world.run_until(HEAL - 1);
    assert!(world.failure.is_none(), "{:?}", world.failure);
    assert!(world.oracle.refs[0].is_empty());
    for m in 0..4 {
        world.crash(m);
    }
    let mut original = BTreeSet::new();
    let peers: Vec<_> = shares
        .into_iter()
        .enumerate()
        .map(|(m, share)| Peer::seed(&world, m, share, &mut original))
        .collect();
    let first = commit(&world, &peers, 1);
    assert!(!original.contains(&first));
    assert_ne!(first, commit(&world, &peers, 2));
}

/// The standard file store has abundant free bytes and exactly zero proposal slots.
/// The original records still name each peer's disjoint first and latest Prepare.
#[test]
fn f40_file_stores_reclaim_production_entry_limit_with_signed_da_occupancy() {
    const HEAL: u64 = 176_000;
    let (scenario, shares) = disjoint_prefix(HEAL);
    let mut world = World::new(scenario());
    world.run_until(HEAL - 6_001);
    world.run_until(HEAL - 1);
    assert!(world.failure.is_none(), "{:?}", world.failure);
    assert!(world.oracle.refs[0].is_empty());
    for m in 0..4 {
        world.crash(m);
    }
    let mut original = BTreeSet::new();
    let mut peers: Vec<_> = shares
        .into_iter()
        .enumerate()
        .map(|(m, share)| Peer::seed(&world, m, share, &mut original))
        .collect();
    for peer in &mut peers {
        peer.fill_entries(&world, &mut original);
    }
    assert_eq!(original.len(), FRESH_SLOTS * peers.len());
    let mut committed = BTreeSet::new();
    for height in 1..=3 {
        let hash = commit(&world, &peers, height);
        assert!(!original.contains(&hash));
        assert!(committed.insert(hash));
    }
}
