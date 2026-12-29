//! Public pins that an exit serves.
use iroha_fs::PrivateDirectory;
use sorafs_orchestrator::soranet::circuit::{AuthorizedRead, PublicReadSource, ReadRequest};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io,
    mem::take,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::SystemTime,
};
use tracing::warn;

const MANIFEST: &str = "manifest.norito";
const PAYLOAD: &str = "payload.bin";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;

type PinId = [u8; 32];

/// Verified public objects in memory. The operator authorizes one by placing
/// `<manifest digest>/manifest.norito` and `payload.bin` in the pin directory
/// and withdraws it by removing that directory.
pub(super) struct Pins {
    path: Option<PathBuf>,
    max_bytes: usize,
    loaded: RwLock<HashMap<PinId, Arc<PublicReadSource>>>,
    broken: Mutex<HashMap<PinId, Broken>>,
}

/// Why an entry was not loaded, with the size and time of its two files.
type Broken = (io::ErrorKind, [Option<(u64, SystemTime)>; 2]);

fn refused() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Pins {
    pub(super) fn new(path: Option<PathBuf>, max_bytes: usize) -> Self {
        Self {
            path,
            max_bytes,
            loaded: RwLock::default(),
            broken: Mutex::default(),
        }
    }

    /// Answer from memory only, so a request never causes file access.
    pub(super) fn read(&self, request: ReadRequest) -> io::Result<AuthorizedRead> {
        let (ReadRequest::Manifest(id) | ReadRequest::Range { manifest: id, .. }) = request;
        let pin = {
            let loaded = self.loaded.read().map_err(|_| refused())?;
            Arc::clone(loaded.get(&id).ok_or_else(refused)?)
        };
        pin.read(request)
    }

    /// Follow the pin directory. A name is a content digest, so a loaded pin
    /// never changes. An entry that does not verify is skipped and tried again.
    /// Blocks on file access.
    ///
    /// # Errors
    /// Refuses an unreadable or unsafe directory without changing what is served.
    pub(super) fn refresh(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let root = PrivateDirectory::open(path)?;
        let names: Vec<_> = root
            .entries(MAX_ENTRIES)?
            .into_iter()
            .filter_map(|name| Some((parse(name.to_str()?)?, name)))
            .collect();
        self.broken
            .lock()
            .map_err(|_| refused())?
            .retain(|id, _| names.iter().any(|(name, _)| name == id));
        // Withdraw first. This also makes room.
        let mut used = {
            let mut loaded = self.loaded.write().map_err(|_| refused())?;
            loaded.retain(|id, _| names.iter().any(|(name, _)| name == id));
            loaded
                .values()
                .map(|pin| pin.retained_bytes())
                .sum::<usize>()
        };
        for (id, name) in names {
            let known = self.loaded.read().map_err(|_| refused())?.contains_key(&id);
            if known {
                continue;
            }
            match load(&root, id, &name, self.max_bytes.saturating_sub(used)) {
                Ok(pin) => {
                    used += pin.retained_bytes();
                    self.loaded
                        .write()
                        .map_err(|_| refused())?
                        .insert(id, Arc::new(pin));
                    self.broken.lock().map_err(|_| refused())?.remove(&id);
                }
                Err(error) => {
                    let kind = error.kind();
                    if self.is_news(id, (kind, files(&root, &name)))? {
                        warn!(pin = ?name, ?kind, "public pin not loaded");
                    }
                }
            }
        }
        Ok(())
    }

    // An entry is tried again at every refresh, but reported once for each state.
    fn is_news(&self, id: PinId, state: Broken) -> io::Result<bool> {
        let mut broken = self.broken.lock().map_err(|_| refused())?;
        Ok(broken.insert(id, state) != Some(state))
    }
}

fn files(root: &PrivateDirectory, name: &OsStr) -> [Option<(u64, SystemTime)>; 2] {
    [MANIFEST, PAYLOAD].map(|file| {
        let file = root
            .open_child(name)
            .and_then(|entry| entry.open_read(file));
        let metadata = file.and_then(|file| file.metadata()).ok()?;
        Some((metadata.len(), metadata.modified().ok()?))
    })
}

fn parse(name: &str) -> Option<PinId> {
    let mut id = [0; 32];
    hex::decode_to_slice(name, &mut id).ok()?;
    (hex::encode(id) == name).then_some(id)
}

fn load(
    root: &PrivateDirectory,
    id: PinId,
    name: &OsStr,
    room: usize,
) -> io::Result<PublicReadSource> {
    let entry = root.open_child(name)?;
    let mut manifest = entry.read(MANIFEST, MAX_MANIFEST_BYTES.min(room))?;
    let mut payload = entry.read(PAYLOAD, room - manifest.len())?;
    PublicReadSource::single_file(id, take(&mut *manifest), take(&mut *payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorafs_orchestrator::soranet::circuit::pinned::PinnedObject;

    #[test]
    fn pins_follow_their_directory_and_verify_before_serving() {
        let root = crate::tests::private_test_tempdir_in(std::env::temp_dir());
        let path = root.path().canonicalize().unwrap().join("pins");
        let directory = PrivateDirectory::open_or_create(&path).unwrap();
        let [first, second] = [1, 2].map(|byte| PinnedObject::new(&vec![byte; 400_000]));
        let pins = Pins::new(Some(path.clone()), 1_000_000);
        pins.refresh().unwrap();
        assert!(pins.read(ReadRequest::Manifest(first.id)).is_err());

        first.store(&path);
        // Staging names, foreign content and incomplete entries are not served.
        directory.create_child("staging").unwrap();
        directory.create_child(hex::encode([7; 32])).unwrap();
        let foreign = directory.create_child(hex::encode([8; 32])).unwrap();
        for (name, bytes) in [(MANIFEST, &first.manifest), (PAYLOAD, &first.payload)] {
            foreign
                .write_atomic(name, bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
        }
        pins.refresh().unwrap();
        pins.read(ReadRequest::Manifest(first.id)).unwrap();
        for id in [[7; 32], [8; 32], second.id] {
            assert!(pins.read(ReadRequest::Manifest(id)).is_err());
        }

        // A broken entry is news again only after it has changed.
        let reported = || pins.broken.lock().unwrap().clone();
        let before = reported();
        assert_eq!(before.len(), 2);
        assert!(!pins.is_news([8; 32], before[&[8; 32]]).unwrap());
        pins.refresh().unwrap();
        assert_eq!(reported(), before);
        foreign
            .write_atomic(PAYLOAD, b"other", iroha_fs::PublishMode::Replace)
            .unwrap();
        std::fs::remove_dir(path.join(hex::encode([7; 32]))).unwrap();
        pins.refresh().unwrap();
        let after = reported();
        assert_eq!(after.len(), 1);
        assert!(pins.is_news([8; 32], before[&[8; 32]]).unwrap());
        // Release the fixture's native directory handles before removing or moving the entries.
        drop(foreign);
        std::fs::remove_dir_all(path.join(hex::encode([8; 32]))).unwrap();

        // Two payloads fit, a third does not until one is withdrawn.
        second.store(&path);
        let third = PinnedObject::new(&vec![3; 400_000]);
        third.store(&path);
        pins.refresh().unwrap();
        let served = |id| pins.read(ReadRequest::Manifest(id)).is_ok();
        assert!(served(first.id));
        assert_eq!(
            [second.id, third.id]
                .into_iter()
                .filter(|id| served(*id))
                .count(),
            1
        );
        std::fs::remove_dir_all(path.join(hex::encode(first.id))).unwrap();
        pins.refresh().unwrap();
        assert!(!served(first.id));
        assert!(served(second.id) && served(third.id));

        // An unreadable directory keeps the last verified set.
        drop(directory);
        std::fs::rename(&path, path.with_extension("moved")).unwrap();
        assert!(pins.refresh().is_err());
        assert!(served(second.id));
        assert!(Pins::new(None, 0).refresh().is_ok());
    }
}
