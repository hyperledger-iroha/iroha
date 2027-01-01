//! A private reader: the directory it follows, its entry guards and its reads.
//!
//! One owner-private directory keeps the accepted directory checkpoint and the guards.
//! Its lock admits one process, so that no second one picks guards of its own.
use super::{
    circuit::{ReadRoute, RelayTarget, fetch_private},
    *,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use rand::TryRng as _;
use sorafs_car::CarBuildPlan;
use std::{
    future::Future,
    io,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep, timeout_at},
};
use zeroize::Zeroizing;

const DIRECTORY: &str = "directory";
const GUARDS: &str = "guards.nrt";
const GUARD_KEY: &str = "guards.key";
/// Every hop of a private read runs a hybrid handshake.
const POLICY: AnonymityPolicy = AnonymityPolicy::StrictPq;
/// Time that a guard may stay silent before the next one is tried.
const GUARD_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// Pause before a failed dial is repeated.
const DIAL_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 1000 });

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(error)
}

fn unix_now() -> io::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(failed)?
        .as_secs())
}

/// What the dials for one object have shown.
#[derive(Default)]
struct Dials {
    /// A guard accepted or refused a connection. The object stays with it.
    answered: bool,
    /// Guard whose last [`GUARD_TIMEOUT`] passed without a connection.
    failed: Option<RelayId>,
}

/// Dial one guard until a connection exists or [`GUARD_TIMEOUT`] has passed.
///
/// Every dial is for the same circuit. Its tickets are sent only over a connection, so a
/// repeated dial needs no new ones.
async fn dial<F, U, S>(guard: RelayTarget, connect: &F, dials: &Mutex<Dials>) -> io::Result<S>
where
    F: Fn(RelayTarget) -> U + Sync,
    U: Future<Output = io::Result<S>> + Send,
    S: Send,
{
    let end = Instant::now() + GUARD_TIMEOUT;
    loop {
        let result = match timeout_at(end, connect(guard.clone())).await {
            Ok(result) => result,
            Err(elapsed) => Err(elapsed.into()),
        };
        // Any other error may come from the guard, which could use it to send the reader on.
        let silent = result.as_ref().is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::TimedOut
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NetworkUnreachable
            )
        });
        let last = Instant::now() + DIAL_PAUSE >= end;
        {
            let mut dials = dials.lock().unwrap_or_else(PoisonError::into_inner);
            dials.answered |= !silent;
            if result.is_err() && last {
                dials.failed = Some(guard.relay_id);
            }
        }
        if result.is_ok() || last {
            return result;
        }
        sleep(DIAL_PAUSE).await;
    }
}

/// Durable client state for private reads.
///
/// Its guards see the address of this client, so it keeps the same few of them for
/// [`GuardRetention`], across restarts and directory rotations. Everything here blocks
/// on storage and signature checks.
pub struct PrivateReader {
    root: PrivateDirectory,
    archive: DirectoryArchive,
    seen: Option<ArchiveVersion>,
    store: Option<DirectoryStore>,
    key: GuardCacheKey,
    guards: GuardSet,
    selector: GuardSelector,
    paths: CircuitManager,
}

impl PrivateReader {
    /// Open or enroll the state at `path` with the newest publication of `archive`.
    /// `guards` bounds the entry relays that ever see this client's address at one time.
    ///
    /// # Errors
    /// Refuses state that another process uses, damaged or unsafe state, and an archive
    /// without a valid publication.
    pub fn open(
        path: impl AsRef<Path>,
        archive: DirectoryArchive,
        guards: NonZeroUsize,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        let root = PrivateDirectory::open_or_create(path)?;
        let seen = archive.version().map_err(failed)?;
        // Holds the lock that also protects the guards.
        let store = archive
            .open_store(path.join(DIRECTORY), unix_now()? as i64)
            .map_err(failed)?;
        let (key, pinned) = open_guards(&root)?;
        Ok(Self {
            root,
            archive,
            seen,
            store: Some(store),
            key,
            guards: pinned,
            selector: GuardSelector::new(guards),
            paths: CircuitManager::new(CircuitManagerConfig::default()),
        })
    }

    /// Fetch one object over the private path as [`fetch_private`] does, picking up a
    /// newer publication at the next circuit.
    ///
    /// The object uses one path, and the next object another one. A failed dial is
    /// repeated for 10 seconds. If the first guard was silent all this time, the read
    /// starts again at the next one. After a connection or a refusal no failure moves the
    /// object to another guard, and none ever leads to a direct request.
    ///
    /// `connect` reports silence as `TimedOut`, `HostUnreachable` or `NetworkUnreachable`.
    /// Every other error counts as an answer of the guard.
    ///
    /// # Errors
    /// Fails if no guard can be reached and for every [`fetch_private`] reason.
    pub async fn read<F, U, S>(
        &mut self,
        config: &crate::OrchestratorConfig,
        plan: &CarBuildPlan,
        manifest_id: [u8; 32],
        connect: F,
    ) -> io::Result<Vec<u8>>
    where
        F: Fn(RelayTarget) -> U + Send + Sync,
        U: Future<Output = io::Result<S>> + Send,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        self.paths.teardown_all(unix_now()?);
        let mut unreachable = HashSet::new();
        let dials = Mutex::new(Dials::default());
        let (connect, dials) = (&connect, &dials);
        loop {
            let result = fetch_private(
                || self.route(&unreachable),
                config,
                plan,
                manifest_id,
                |guard| dial(guard, connect, dials),
            )
            .await;
            let silent = {
                let mut dials = dials.lock().unwrap_or_else(PoisonError::into_inner);
                dials.failed.take().filter(|_| !dials.answered)
            };
            match (result, silent) {
                (Err(_), Some(guard))
                    if unreachable.insert(guard) && self.guard(&unreachable).is_some() => {}
                (result, _) => return result,
            }
        }
    }

    fn guard(&self, unreachable: &HashSet<RelayId>) -> Option<&GuardRecord> {
        self.guards
            .iter()
            .find(|guard| !unreachable.contains(&guard.relay_id))
    }

    /// Current path of this read through its first usable guard.
    pub(super) fn route(&mut self, unreachable: &HashSet<RelayId>) -> io::Result<ReadRoute> {
        let now = unix_now()?;
        let ended = || io::Error::other("the relay directory could not be followed");
        let version = self.archive.version().map_err(failed)?;
        if version != self.seen {
            // A refused publication ends this reader. It must not go on with an older one.
            let store = self.store.take().ok_or_else(ended)?;
            let store = self.archive.refresh_store(store, now as i64);
            self.store = Some(store.map_err(failed)?);
            self.seen = version;
        }
        let chain = Arc::clone(self.store.as_ref().ok_or_else(ended)?.chain());
        let directory = chain.directory();
        let guards = self
            .selector
            .select(directory, Some(&self.guards), now, POLICY)
            .map_err(failed)?;
        // A guard is on disk before it learns this client's address.
        if guards != self.guards {
            let bytes = guards.encode_authenticated(&self.key).map_err(failed)?;
            self.root
                .write_atomic(GUARDS, &bytes, PublishMode::Replace)?;
            self.guards = guards;
        }
        let guard = self
            .guard(unreachable)
            .cloned()
            .ok_or_else(|| io::Error::other("no usable entry relay in the directory"))?;
        self.paths
            .refresh(directory, &GuardSet::new(vec![guard]), now, POLICY)
            .map_err(failed)?;
        let path = self
            .paths
            .planned_routes()
            .first()
            .map(|path| path.id)
            .ok_or_else(ended)?;
        ReadRoute::new(&chain, &self.paths, path)
    }
}

// The key lies beside the guards. It detects damage, not another writer: the custody of
// the directory protects both.
fn open_guards(root: &PrivateDirectory) -> io::Result<(GuardCacheKey, GuardSet)> {
    let key = root.read_optional(GUARD_KEY, GuardCacheKey::LENGTH)?;
    let guards = root.read_optional(GUARDS, GUARD_CACHE_MAX_BYTES_V1)?;
    let Some(key) = key else {
        // New guards would show this client's address to more relays without need.
        if guards.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "guards.key is missing beside guards.nrt",
            ));
        }
        let mut key = Zeroizing::new([0; GuardCacheKey::LENGTH]);
        SysRng.try_fill_bytes(&mut *key).map_err(failed)?;
        root.write_atomic(GUARD_KEY, &*key, PublishMode::CreateNew)?;
        let key = GuardCacheKey::from_bytes(*key).map_err(failed)?;
        return Ok((key, GuardSet::new(Vec::new())));
    };
    let key = <[u8; GuardCacheKey::LENGTH]>::try_from(&key[..])
        .map_err(failed)
        .and_then(|key| GuardCacheKey::from_bytes(key).map_err(failed))?;
    let guards = match guards {
        Some(bytes) => GuardSet::decode_authenticated(&bytes, &key).map_err(failed)?,
        None => GuardSet::new(Vec::new()),
    };
    Ok((key, guards))
}
