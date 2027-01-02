//! Crash states of the body store and the record store together (`specs/sumeragi.md` §12.3 O2).
//!
//! The real stores run over real files. A journal takes the difference of the files at every
//! step of either store and models what the devices may keep of it at a power failure:
//!
//! - fsync(2) hands a file's contents or a directory's entries to its device. Before that a change
//!   may or may not reach the device;
//! - a barrier or a flush persists what was handed to its device before it ahead of every change
//!   made after it. Between two of them the device may keep any part of what it was handed;
//! - only a flush proves anything persisted.
//!
//! A step of the record store's directory is a flush and one of the body store's is an fsync(2),
//! as on Apple with `iroha_fs::defer_syncs`, the weakest platform. The test checks every such
//! state after every step, with both stores on one device and on two.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::MetadataExt as _,
};

use iroha_sumeragi::{
    api::Action,
    safety::{RecordState, RecordedVote, SafetyRecord},
    types::PublicKey,
};

use super::*;
use crate::sumeragi::{
    driver::{
        barrier::{Barrier, HeldLimits},
        persist::{Backoff, PersistQueue, Write, perform},
        traits::RecordStore as _,
    },
    records::FileRecordStore,
};

/// What a path under the test root names: a directory, or the file with this inode number.
type Name = Option<u64>;

/// The files under the test root: every name, and the contents of every named inode.
#[derive(Clone, Debug, Default)]
struct Tree {
    names: BTreeMap<PathBuf, Name>,
    contents: BTreeMap<u64, Vec<u8>>,
}

impl Tree {
    fn read(root: &Path) -> Self {
        let mut tree = Self::default();
        let mut directories = vec![root.to_path_buf()];
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(root).unwrap().to_path_buf();
                if path.is_dir() {
                    tree.names.insert(name, None);
                    directories.push(path);
                } else if path.file_name().is_some_and(|name| name != LOCK_NAME) {
                    let inode = fs::metadata(&path).unwrap().ino();
                    tree.names.insert(name, Some(inode));
                    tree.contents.insert(inode, fs::read(&path).unwrap());
                }
            }
        }
        tree
    }

    /// The contents of the file at `path`, if every directory on the way is there too. A name
    /// whose contents never reached the device reads as an empty file.
    fn file(&self, path: &Path) -> Option<&[u8]> {
        let reachable = path
            .ancestors()
            .skip(1)
            .take_while(|dir| !dir.as_os_str().is_empty())
            .all(|dir| self.names.get(dir) == Some(&None));
        let inode = self.names.get(path).copied().flatten()?;
        reachable.then(|| self.contents.get(&inode).map_or(&[][..], Vec::as_slice))
    }

    fn apply(&mut self, what: &What) {
        match what {
            What::Named(path, name) => self.names.insert(path.clone(), *name).map(drop),
            What::Removed(path) => self.names.remove(path).map(drop),
            What::Contents(inode, bytes) => self.contents.insert(*inode, bytes.clone()).map(drop),
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Store {
    Bodies,
    Records,
}

#[derive(Clone, Debug)]
enum What {
    Named(PathBuf, Name),
    Removed(PathBuf),
    Contents(u64, Vec<u8>),
}

impl What {
    /// Whether both change the same name or the same file.
    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Named(a, _) | Self::Removed(a), Self::Named(b, _) | Self::Removed(b)) => a == b,
            (Self::Contents(a, _), Self::Contents(b, _)) => a == b,
            _ => false,
        }
    }

    fn entry_of(&self, dir: &Path) -> bool {
        matches!(self, Self::Named(path, _) | Self::Removed(path) if path.parent() == Some(dir))
    }
}

/// One change, `after` this many barriers and flushes of its device.
#[derive(Clone, Debug)]
struct Change {
    device: usize,
    what: What,
    after: usize,
    /// How many barriers and flushes the device had seen when the change was handed to it.
    handed: Option<usize>,
}

/// What the devices hold: the changes in order, and per device the barriers and flushes so far
/// and how many of those a flush proved.
struct Disk {
    root: PathBuf,
    devices: usize,
    /// The proven state that `changes` start from.
    proven: Tree,
    seen: Tree,
    changes: Vec<Change>,
    points: [usize; 2],
    flushed: [usize; 2],
    /// The step announced last. It takes effect before the next one is announced.
    running: Option<(Store, FsStep, PathBuf)>,
}

impl Disk {
    fn new(root: &Path, devices: usize) -> Self {
        let proven = Tree::read(root);
        Self {
            root: root.to_path_buf(),
            devices,
            seen: proven.clone(),
            proven,
            changes: Vec::new(),
            points: [0; 2],
            flushed: [0; 2],
            running: None,
        }
    }

    fn device(&self, store: Store) -> usize {
        usize::from(store == Store::Records && self.devices == 2)
    }

    /// Account for what happened since the last step, then for the effect of that step.
    fn settle(&mut self) {
        let now = Tree::read(&self.root);
        let device_of = |path: &Path| {
            self.device(if path.starts_with("records") {
                Store::Records
            } else {
                Store::Bodies
            })
        };
        let mut happened = Vec::new();
        for (path, name) in &now.names {
            if let Some(inode) = name
                && self.seen.contents.get(inode) != now.contents.get(inode)
            {
                let bytes = now.contents[inode].clone();
                happened.push((device_of(path), What::Contents(*inode, bytes)));
            }
            if self.seen.names.get(path) != Some(name) {
                happened.push((device_of(path), What::Named(path.clone(), *name)));
            }
        }
        for path in self.seen.names.keys() {
            if !now.names.contains_key(path) {
                happened.push((device_of(path), What::Removed(path.clone())));
            }
        }
        for (device, what) in happened {
            self.changes.push(Change {
                device,
                what,
                after: self.points[device],
                handed: None,
            });
        }
        self.seen = now;
        let Some((store, step, path)) = self.running.take() else {
            return;
        };
        let device = self.device(store);
        match step {
            FsStep::SyncFile => {
                let inode = self.seen.names.get(&path).copied().flatten();
                self.hand(
                    device,
                    |what| matches!(what, What::Contents(changed, _) if Some(*changed) == inode),
                );
                // Only a staged file ends with a barrier. A body found under its name does not.
                let published =
                    store == Store::Bodies && path.file_name().is_some_and(|name| name.len() == 64);
                self.points[device] += usize::from(!published);
            }
            FsStep::SyncDir => {
                self.hand(device, |what| what.entry_of(&path));
                if store == Store::Records {
                    self.points[device] += 1;
                    self.flushed[device] = self.points[device];
                }
            }
            FsStep::Fence => {
                for other in (0..self.devices).filter(|other| *other != device) {
                    self.points[other] += 1;
                    self.flushed[other] = self.points[other];
                }
            }
            _ => {}
        }
        self.prove();
    }

    fn hand(&mut self, device: usize, synced: impl Fn(&What) -> bool) {
        let point = self.points[device];
        for change in &mut self.changes {
            if change.device == device && change.handed.is_none() && synced(&change.what) {
                change.handed = Some(point);
            }
        }
    }

    /// Move the changes that a flush proved into `proven`, unless an earlier change of the same
    /// name or file is still open.
    fn prove(&mut self) {
        let mut open: Vec<Change> = Vec::new();
        for change in std::mem::take(&mut self.changes) {
            let proved = change
                .handed
                .is_some_and(|point| point < self.flushed[change.device]);
            if proved
                && !open
                    .iter()
                    .any(|earlier| earlier.what.overlaps(&change.what))
            {
                self.proven.apply(&change.what);
            } else {
                open.push(change);
            }
        }
        self.changes = open;
    }

    /// The files a crash leaves when it keeps the changes `kept` and everything they or a flush
    /// prove persisted, and nothing else.
    fn after_crash(&self, kept: &[usize]) -> Tree {
        let mut on_disk: Vec<bool> = self
            .changes
            .iter()
            .enumerate()
            .map(|(index, change)| {
                kept.contains(&index)
                    || change
                        .handed
                        .is_some_and(|point| point < self.flushed[change.device])
            })
            .collect();
        loop {
            // A kept change was made after some barriers of its device, so everything handed over
            // before those is persisted as well.
            let mut persisted = [None; 2];
            for (change, _) in self.changes.iter().zip(&on_disk).filter(|(_, kept)| **kept) {
                persisted[change.device] = persisted[change.device].max(Some(change.after));
            }
            let mut complete = true;
            for (change, kept) in self.changes.iter().zip(&mut on_disk) {
                if !*kept && change.handed.is_some() && change.handed < persisted[change.device] {
                    *kept = true;
                    complete = false;
                }
            }
            if complete {
                break;
            }
        }
        let mut files = self.proven.clone();
        for (change, _) in self.changes.iter().zip(on_disk).filter(|(_, kept)| *kept) {
            files.apply(&change.what);
        }
        files
    }
}

struct Journal {
    disk: Mutex<Option<Disk>>,
    root: PathBuf,
    /// The record store's step to refuse.
    refuse: Mutex<Option<FsStep>>,
    /// Checks every crash state after each step, once the stores are open.
    check: Box<dyn Fn(&Disk) + Send + Sync>,
}

struct Steps(Store, Arc<Journal>);

impl Faults for Steps {
    fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
        let Self(store, journal) = self;
        if let Some(disk) = &mut *journal.disk.lock() {
            disk.settle();
            (journal.check)(disk);
            let path = path.strip_prefix(&journal.root).unwrap().to_path_buf();
            disk.running = Some((*store, step, path));
        }
        if *store == Store::Records && *journal.refuse.lock() == Some(step) {
            if let Some(disk) = &mut *journal.disk.lock() {
                disk.running = None;
            }
            return Err(io::Error::other("step refused"));
        }
        Ok(())
    }
}

/// A key's record at `height` that reserves a Prepare for `body`.
fn record(instance: Hash32, height: u64, body: Hash32) -> Box<SafetyRecord> {
    let mut record = SafetyRecord::fresh(
        instance,
        iroha_sumeragi::testing::TEST_EPOCH.id,
        PublicKey::new(vec![7; 48]).unwrap(),
        height,
        None,
    );
    record.prepare = Some(RecordedVote {
        view: 0,
        block_hash: body,
        result: Hash32([9; 32]),
    });
    Box::new(record)
}

struct Node {
    /// Holds the node's files in `node` and those of its restarts beside them.
    root: TestRoot<'static>,
    restarts: Cell<usize>,
    instance: Hash32,
    budget: AllocationBudget,
    journal: Arc<Journal>,
    records: FileRecordStore,
    bodies: FileBodyStore,
}

impl Node {
    fn open(
        instance: Hash32,
        budget: &AllocationBudget,
        check: impl Fn(&Disk) + Send + Sync + 'static,
    ) -> Self {
        let root = test_root();
        // Both stores report the paths of the resolved directory.
        let files = root.path().canonicalize().unwrap().join("node");
        let journal = Arc::new(Journal {
            disk: Mutex::new(None),
            root: files.clone(),
            refuse: Mutex::new(None),
            check: Box::new(check),
        });
        let records = FileRecordStore::open_with_faults(
            files.join("records"),
            files.join("installation.log"),
            Arc::new(Steps(Store::Records, Arc::clone(&journal))),
        )
        .unwrap();
        let bodies = FileBodyStore::open_with_faults(
            &files,
            &instance,
            Arc::new(BlsCrypto::new()),
            BodyLimits::default(),
            budget.clone(),
            Arc::new(Steps(Store::Bodies, Arc::clone(&journal))),
        )
        .unwrap();
        Self {
            root,
            restarts: Cell::new(0),
            instance,
            budget: budget.clone(),
            journal,
            records,
            bodies,
        }
    }

    fn write(&self, write: Write) -> Result<(), Write> {
        perform(&self.records, &self.bodies, &BlsCrypto::new(), write)
    }

    /// Reopen both production stores over the files `after` a crash and return the record of
    /// `key` with the bodies the restart inventory holds.
    fn restart(&self, after: &Tree, key: &PublicKey) -> (RecordState, BTreeSet<(u64, Hash32)>) {
        self.restarts.set(self.restarts.get() + 1);
        let root = self
            .root
            .path()
            .join(format!("restart-{}", self.restarts.get()));
        fs::create_dir(&root).unwrap();
        for (name, kind) in &after.names {
            let path = root.join(name);
            if kind.is_none() {
                fs::create_dir_all(path).unwrap();
            } else if let Some(bytes) = after.file(name) {
                fs::write(path, bytes).unwrap();
            }
        }
        let records =
            FileRecordStore::open(root.join("records"), root.join("installation.log")).unwrap();
        let bodies = FileBodyStore::open(
            &root,
            &self.instance,
            Arc::new(BlsCrypto::new()),
            BodyLimits::default(),
            self.budget.clone(),
        )
        .unwrap();
        let stored = bodies.custody().unwrap().stored;
        (
            records.load(&self.instance, key).unwrap(),
            stored.into_iter().map(|(h, hash, _)| (h, hash)).collect(),
        )
    }
}

/// At every step of a run, whatever part of the unflushed I/O a crash keeps:
///
/// - the record is the latest acknowledged one or a later one, and whole;
/// - the body that the record names is stored with its exact bytes.
///
/// Each run is repeated with the first directory flush of every record refused. The files then
/// show a record that the device may not have, and the retry must leave it the acknowledged one.
#[test]
fn every_crash_state_keeps_the_acknowledged_record_and_the_body_it_names() {
    let budget = AllocationBudget::new(1 << 25);
    // Two bodies share a height, as after a view change.
    let blocks: Vec<_> = [(1025, 1), (900, 2), (1100, 2), (1025, 3)]
        .into_iter()
        .map(|(size, height)| fixture_in(size, height, &budget))
        .collect();
    let instance = blocks[0].1.instance();
    let named = |block: usize| (blocks[block].1.height(), blocks[block].1.block_hash());
    let store = |block: usize| Write::Body(Box::new(blocks[block].0.clone()));
    let vote = |block: usize| Write::Record(record(instance, named(block).0, named(block).1));
    let run = [
        store(0),
        vote(0),
        store(1),
        store(2),
        vote(1),
        vote(2),
        Write::Release {
            height: 2,
            hashes: vec![named(1).1],
        },
        Write::Prune(1),
        store(3),
        vote(3),
        Write::Prune(2),
        store(3),
        vote(3),
    ];
    let key = record(instance, 1, named(0).1).key;
    let crypto = BlsCrypto::new();
    // The bytes of every record in write order, with the body file each one names.
    let body_file = |(height, hash): (u64, Hash32)| {
        Path::new("bodies")
            .join(hex::encode(instance.0))
            .join(height_name(height))
            .join(hex::encode(hash.0))
    };
    let written: Vec<_> = run
        .iter()
        .filter_map(|write| match write {
            Write::Record(record) => Some((
                record.encode(&crypto).unwrap(),
                body_file((record.height, record.prepare.unwrap().block_hash)),
            )),
            _ => None,
        })
        .collect();
    let record_file = Path::new("records")
        .join(hex::encode(instance.0))
        .join(FileRecordStore::record_name(&key));

    for (devices, refused) in [(1, false), (2, false), (1, true), (2, true)] {
        // How many records the run acknowledged, and how many it started.
        let progress = Arc::new(Mutex::new((0_usize, 0_usize)));
        let states = Arc::new(AtomicU64::new(0));
        let complete: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>> = Arc::default();
        // The first rule that a crash state breaks. The driver turns a panic inside a write into
        // a refusal, so the check keeps the rule and the test reports it after the write.
        let broken: Arc<Mutex<Option<&'static str>>> = Arc::default();
        let report = || {
            let rule = *broken.lock();
            if let Some(rule) = rule {
                panic!("{rule}");
            }
        };
        let check = {
            let (progress, states) = (Arc::clone(&progress), Arc::clone(&states));
            let broken = Arc::clone(&broken);
            let (written, record_file) = (written.clone(), record_file.clone());
            let complete = Arc::clone(&complete);
            move |disk: &Disk| {
                let (acknowledged, started) = *progress.lock();
                let mut complete = complete.lock();
                for (_, body) in &written {
                    if let Some(bytes) = disk.seen.file(body) {
                        complete
                            .entry(body.clone())
                            .or_insert_with(|| bytes.to_vec());
                    }
                }
                // Any two changes with what they imply. A record without its body needs one: the
                // name of the record, or the removal of the body.
                let changes = disk.changes.len();
                let kept = (0..changes)
                    .flat_map(|a| (a..changes).map(move |b| vec![a, b]))
                    .chain([Vec::new()]);
                for kept in kept {
                    states.fetch_add(1, Ordering::Relaxed);
                    let files = disk.after_crash(&kept);
                    let latest = files.file(&record_file).map(|bytes| {
                        (acknowledged.saturating_sub(1)..started)
                            .rev()
                            .find(|index| written[*index].0 == bytes)
                    });
                    let rule = match latest {
                        None if acknowledged == 0 => continue,
                        None => "an acknowledged safety record must survive a crash",
                        Some(None) => "an acknowledged safety record must survive a crash whole",
                        Some(Some(latest)) => {
                            let body = &written[latest].1;
                            let whole = complete.get(body).map(Vec::as_slice);
                            if whole.is_some() && files.file(body) == whole {
                                continue;
                            }
                            "a safety record must never survive a crash without the body it names"
                        }
                    };
                    let mut broken = broken.lock();
                    if broken.is_none() {
                        *broken = Some(rule);
                        eprintln!("{latest:?}, {devices} device(s), {:?}", disk.running);
                    }
                    return;
                }
            }
        };
        let node = Node::open(instance, &budget, check);
        *node.journal.disk.lock() = Some(Disk::new(&node.journal.root, devices));
        for write in run.clone() {
            let recorded = matches!(write, Write::Record(_));
            progress.lock().1 += usize::from(recorded);
            if recorded && refused {
                *node.journal.refuse.lock() = Some(FsStep::SyncDir);
                let refusal = node.write(write.clone()).is_err();
                report();
                assert!(refusal);
                *node.journal.refuse.lock() = None;
            }
            let done = node.write(write).is_ok();
            report();
            assert!(done);
            let mut disk = node.journal.disk.lock();
            let disk = disk.as_mut().unwrap();
            disk.settle();
            if !recorded {
                (node.journal.check)(disk);
                report();
                continue;
            }
            let acknowledged = {
                let mut progress = progress.lock();
                progress.0 += 1;
                progress.0
            };
            (node.journal.check)(disk);
            report();
            // The least that a crash can leave now restarts with the record and its body.
            let (record, stored) = node.restart(&disk.after_crash(&[]), &key);
            let (bytes, body) = &written[acknowledged - 1];
            assert_eq!(record, RecordState::Present(bytes.clone()));
            assert!(stored.iter().any(|named| body_file(*named) == *body));
        }
        assert!(states.load(Ordering::Relaxed) > 1_000);
    }
}

/// A device that refuses the flush of an earlier body holds the record that names it: nothing
/// is written over the old record, nothing waiting for the new one is released, and the retry
/// writes it.
#[test]
fn a_refused_fence_holds_the_record_and_its_effects() {
    let budget = AllocationBudget::new(1 << 25);
    let (first, first_source) = fixture_in(1025, 1, &budget);
    let (second, second_source) = fixture_in(1025, 2, &budget);
    let instance = first_source.instance();
    let node = Node::open(instance, &budget, |_| {});
    let old = record(instance, 1, first_source.block_hash());
    let new = record(instance, 2, second_source.block_hash());
    let loaded = || node.records.load(&instance, &old.key).unwrap();
    let encoded =
        |record: &SafetyRecord| RecordState::Present(record.encode(&BlsCrypto::new()).unwrap());

    let mut queue = PersistQueue::new(Backoff::default());
    let mut barrier = Barrier::new(HeldLimits::default());
    let now = Cell::new(0);
    let step = |queue: &mut PersistQueue| {
        if queue.wakeup() != u64::MAX {
            now.set(queue.wakeup());
        }
        let (seq, write) = queue.next(now.get()).unwrap();
        match node.write(write) {
            Ok(()) => queue.done(seq),
            Err(write) => {
                assert_eq!(queue.failed(seq, write, now.get()), None);
                queue.durable()
            }
        }
    };
    queue.push(Write::Body(Box::new(first)));
    queue.push_record(old.clone());
    step(&mut queue);
    step(&mut queue);
    assert_eq!(loaded(), encoded(&old));

    let effect = Action::DisseminatePayload {
        peers: Vec::new(),
        body: second.clone(),
    };
    queue.push(Write::Body(Box::new(second)));
    let (seq, _) = queue.push_record(new.clone());
    barrier.persisting(seq);
    assert_eq!(barrier.admit(effect.clone()), None);
    let stored = step(&mut queue);
    assert!(
        barrier.release(stored).is_empty(),
        "a body releases nothing"
    );
    *node.journal.refuse.lock() = Some(FsStep::Fence);
    for _ in 0..3 {
        let durable = step(&mut queue);
        assert!(
            barrier.release(durable).is_empty(),
            "a record whose bodies are not durable must release nothing"
        );
        assert_eq!(loaded(), encoded(&old));
    }
    *node.journal.refuse.lock() = None;
    let durable = step(&mut queue);
    assert_eq!(barrier.release(durable), vec![effect]);
    assert_eq!(loaded(), encoded(&new));
    assert!(queue.is_empty());
}
