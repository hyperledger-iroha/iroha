//! Guards, rotation and failure of a durable private reader.
use super::*;
use crate::soranet::PrivateReader;
use std::{
    io::ErrorKind::{
        ConnectionRefused, HostUnreachable, NetworkUnreachable, PermissionDenied, TimedOut,
    },
    sync::Mutex,
};

/// Two entry relays that also serve as each other's middle, and one exit.
struct Fixture {
    native: NativeFinalityFixture,
    head: DirectoryHead,
    bytes: Vec<u8>,
    chain: Arc<DirectoryChain>,
    keys: Vec<RelayKeys>,
    root: std::path::PathBuf,
    _dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut native = native();
        let (mut head, bytes, keys) = publication_with_endpoints(now() - 120, |i, cert| {
            cert.roles = RelayRolesV2 {
                entry: i < 3,
                middle: i < 3,
                exit: i == 3,
            };
        });
        let approved = Approved::certify(&mut native, &mut head);
        let chain =
            DirectoryChain::from_finalized(approved.proof(&native), head.clone(), &bytes, now())
                .unwrap();
        let fixture = Self {
            native,
            head,
            bytes,
            chain: Arc::new(chain),
            keys,
            root,
            _dir: dir,
        };
        fixture.record(&approved, &fixture.head, &fixture.bytes);
        fixture
    }
    fn archive(&self) -> DirectoryArchive {
        DirectoryArchive::open(
            self.root.join("archive"),
            self.native.network_id(),
            self.native.chain_id(),
        )
        .unwrap()
    }
    fn record(&self, approved: &Approved, head: &DirectoryHead, bytes: &[u8]) {
        self.archive()
            .record(
                &self.native.checkpoint(),
                approved.evidence(head, bytes),
                now(),
            )
            .unwrap();
    }
    fn open(&self) -> io::Result<PrivateReader> {
        PrivateReader::open(
            self.root.join("reader"),
            self.archive(),
            NonZeroUsize::new(2).unwrap(),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_keeps_its_guards_and_leaves_only_an_unreachable_one() {
    let fixture = Fixture::new();
    let payload = vec![0x3c; 200_000];
    let (car, id, source) = object(&payload);
    let swarm = Swarm::new(&fixture.keys, &fixture.chain, source);
    let dialed = Mutex::new(Vec::new());
    let down = Mutex::new(HashSet::new());
    let connect = |target: RelayTarget| {
        dialed.lock().unwrap().push(target.relay_id);
        let reachable = !down.lock().unwrap().contains(&target.relay_id);
        let stream = reachable.then(|| swarm.dial(&target.relay_id));
        async move {
            match stream {
                Some(stream) => Ok(stream),
                // A guard that is down does not answer at all.
                None => std::future::pending().await,
            }
        }
    };
    let taken = || std::mem::take(&mut *dialed.lock().unwrap());

    let mut reader = fixture.open().unwrap();
    assert!(fixture.open().is_err(), "a second process on one state");
    let read = reader.read(&strict(), &car, id, connect).await.unwrap();
    assert_eq!(read, payload);
    let first = taken();
    let guard = first[0];
    assert_eq!(first, [guard; 2], "one guard for the whole object");

    // A restart and later reads keep the guard.
    for _ in 0..3 {
        drop(reader);
        reader = fixture.open().unwrap();
        reader.read(&strict(), &car, id, connect).await.unwrap();
        assert_eq!(taken(), [guard; 2]);
    }

    down.lock().unwrap().insert(guard);
    let read = reader.read(&strict(), &car, id, connect).await.unwrap();
    assert_eq!(read, payload);
    let second = taken();
    let other = second[1];
    assert_ne!(other, guard);
    assert_eq!(second, [guard, other, other]);

    // Without any guard the read fails. There is no other way to the content.
    down.lock().unwrap().insert(other);
    assert!(reader.read(&strict(), &car, id, connect).await.is_err());
    assert_eq!(taken(), [guard, other]);

    // Another failure stays with the first guard and is not repeated.
    down.lock().unwrap().clear();
    for node in &swarm.nodes {
        node.suspend();
    }
    assert!(reader.read(&strict(), &car, id, connect).await.is_err());
    assert_eq!(taken(), [guard]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_silent_guard_is_left_for_another_one() {
    let fixture = Fixture::new();
    let payload = vec![0x71; 200_000];
    let (car, id, source) = object(&payload);
    let swarm = Swarm::new(&fixture.keys, &fixture.chain, source);
    let mut reader = fixture.open().unwrap();
    // Each case says how a dial fails, by its number and whether it is for the first guard.
    let mut read = async |failure: fn(usize, bool) -> Option<io::ErrorKind>| {
        let dialed = Mutex::new(Vec::<[u8; 32]>::new());
        let connect = |target: RelayTarget| {
            let mut dialed = dialed.lock().unwrap();
            dialed.push(target.relay_id);
            let error = failure(dialed.len(), target.relay_id == dialed[0]);
            std::future::ready(match error {
                Some(kind) => Err(io::Error::from(kind)),
                None => Ok(swarm.dial(&target.relay_id)),
            })
        };
        let result = reader.read(&strict(), &car, id, connect).await;
        (result, dialed.into_inner().unwrap())
    };
    let same = |dialed: &[[u8; 32]]| dialed.iter().all(|guard| *guard == dialed[0]);

    // A short outage is waited for at the same guard.
    let (result, dialed) = read(|count, _| (count < 3).then_some(HostUnreachable)).await;
    assert_eq!(result.unwrap(), payload);
    assert_eq!(dialed.len(), 4, "two failures and two circuits");
    assert!(same(&dialed));

    // The next guard is used only after a whole window without a sign of the first.
    let (result, dialed) = read(|_, first| first.then_some(NetworkUnreachable)).await;
    assert_eq!(result.unwrap(), payload);
    let (failed, used) = dialed.split_at(dialed.len() - 2);
    assert!(failed.len() > 2 && same(failed), "{}", failed.len());
    assert!(same(used) && used[0] != failed[0]);

    // A guard that refuses keeps the object, even if it falls silent afterwards.
    let refusals: [fn(usize, bool) -> Option<io::ErrorKind>; 2] = [
        |_, _| Some(PermissionDenied),
        |count, _| {
            Some(if count == 1 {
                ConnectionRefused
            } else {
                TimedOut
            })
        },
    ];
    for failure in refusals {
        let (result, dialed) = read(failure).await;
        assert!(result.is_err());
        assert!(dialed.len() > 2 && same(&dialed));
    }

    // So does a guard that has served a circuit of this object.
    let (result, dialed) = read(|count, _| (count > 1).then_some(TimedOut)).await;
    assert!(result.is_err());
    assert!(dialed.len() > 2 && same(&dialed));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_follows_a_publication_recorded_during_a_read() {
    let mut fixture = Fixture::new();
    let payload = vec![0x5a; 200_000];
    let (car, id, source) = object(&payload);
    let swarm = Swarm::new(&fixture.keys, &fixture.chain, source);
    let mut reader = fixture.open().unwrap();
    let (second, head, bytes) = admission::advance_directory(
        &fixture.chain,
        &mut fixture.native,
        fixture.head.clone(),
        &fixture.bytes,
        |_, _| {},
    );
    // The same head again at a later block, now with its evidence.
    let mut head = head;
    let approved = Approved::certify(&mut fixture.native, &mut head);

    let dials = Mutex::new(Vec::new());
    let read = reader
        .read(&strict(), &car, id, |target| {
            let mut dials = dials.lock().unwrap();
            dials.push(target.relay_id);
            if dials.len() == 1 {
                // Only the newer directory is accepted from here on.
                for node in &swarm.nodes {
                    node.suspend();
                }
                swarm.install(&second);
                fixture.record(&approved, &head, &bytes);
            }
            std::future::ready(Ok(swarm.dial(&target.relay_id)))
        })
        .await
        .unwrap();
    assert_eq!(read, payload);
    let dials = dials.into_inner().unwrap();
    assert_eq!(dials.len(), 3, "one circuit was repeated");
    assert!(dials.iter().all(|guard| *guard == dials[0]));
}

#[test]
fn a_reader_never_replaces_damaged_guards() {
    let fixture = Fixture::new();
    let state = fixture.root.join("reader");
    let mut reader = fixture.open().unwrap();
    let guards = || std::fs::read(state.join("guards.nrt")).unwrap();
    // Guards are durable before the first dial.
    reader.route(&HashSet::new()).unwrap();
    let pinned = guards();
    drop(reader);

    let key = std::fs::read(state.join("guards.key")).unwrap();
    std::fs::remove_file(state.join("guards.key")).unwrap();
    assert!(fixture.open().is_err(), "guards without their key");
    assert_eq!(guards(), pinned);
    let root = iroha_fs::PrivateDirectory::open(&state).unwrap();
    let mode = iroha_fs::PublishMode::Replace;
    let mut other = key.clone();
    other[0] ^= 1;
    root.write_atomic("guards.key", &other, mode).unwrap();
    assert!(fixture.open().is_err(), "guards under another key");
    root.write_atomic("guards.key", &key, mode).unwrap();
    let mut reader = fixture.open().unwrap();
    reader.route(&HashSet::new()).unwrap();
    assert_eq!(guards(), pinned);

    // Nothing is enrolled from an archive without a publication.
    let empty = fixture.root.join("no archive");
    let archive = DirectoryArchive::open(
        empty,
        fixture.native.network_id(),
        fixture.native.chain_id(),
    )
    .unwrap();
    let one = NonZeroUsize::MIN;
    assert!(PrivateReader::open(fixture.root.join("fresh"), archive, one).is_err());
}
