//! Keeps the served directory and pins equal to what is approved on disk.
use super::pins::Pins;
use iroha_data_model::NetworkId;
use sorafs_orchestrator::soranet::{
    ArchiveVersion, DirectoryArchive, DirectoryError, DirectoryStore,
    circuit::{ReadRelay, quic::ReadIdentity},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use tracing::{info, warn};

/// Pause before the same archive entry is read again. A publication may start
/// its validity shortly after it was approved.
const RETRY: Duration = Duration::from_secs(30);

/// Installs every newly archived publication into the relay. The archive writer
/// has verified finality. Each reading here repeats the World and head checks.
pub(super) struct Feed {
    archive: DirectoryArchive,
    state: PathBuf,
    store: Option<DirectoryStore>,
    seen: Option<ArchiveVersion>,
    failed: Option<(ArchiveVersion, Instant)>,
    identity: Arc<ReadIdentity>,
    relay: Arc<ReadRelay>,
    pins: Arc<Pins>,
}

fn unix_now() -> i64 {
    // A clock before 1970 makes every publication look unborn, which is refused.
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| time.as_secs().try_into().ok())
        .unwrap_or(0)
}

impl Feed {
    /// Follow the archive at `archive` with a durable checkpoint at `state`.
    pub(super) fn open(
        archive: &Path,
        (network, chain): (NetworkId, String),
        state: PathBuf,
        identity: Arc<ReadIdentity>,
        relay: Arc<ReadRelay>,
        pins: Arc<Pins>,
    ) -> Result<Self, DirectoryError> {
        Ok(Self {
            archive: DirectoryArchive::open(archive, network, chain)?,
            state,
            store: None,
            seen: None,
            failed: None,
            identity,
            relay,
            pins,
        })
    }

    /// Bring the relay up to date. Blocks on storage and signature checks.
    ///
    /// A publication that cannot be read or verified leaves the installed one in
    /// place until it expires, and is tried again after [`RETRY`].
    pub(super) fn refresh(&mut self) {
        if let Err(error) = self.pins.refresh() {
            warn!(kind = ?error.kind(), "pin directory not readable");
        }
        let version = match self.archive.version() {
            Ok(Some(version)) if self.seen != Some(version) => version,
            Ok(_) => return,
            Err(error) => {
                warn!(%error, "relay directory archive not readable");
                return;
            }
        };
        if self
            .failed
            .is_some_and(|(failed, at)| failed == version && at.elapsed() < RETRY)
        {
            return;
        }
        match self.follow() {
            Ok(()) => (self.seen, self.failed) = (Some(version), None),
            Err(error) => {
                self.failed = Some((version, Instant::now()));
                warn!(%error, "relay directory not updated");
            }
        }
    }

    fn follow(&mut self) -> Result<(), DirectoryError> {
        let now = unix_now();
        let store = match self.store.take() {
            Some(store) => self.archive.refresh_store(store, now)?,
            None => self.archive.open_store(&self.state, now)?,
        };
        let chain = Arc::clone(store.chain());
        self.store = Some(store);
        let epoch = chain.epoch();
        // Readers are pinned to the certified key. A relay whose listener has
        // another one must not keep an older directory alive.
        if !self.identity.is_certified_by(&chain, self.relay.id()) {
            self.relay.suspend();
            warn!(
                epoch,
                "directory does not certify this private-read listener"
            );
            return Ok(());
        }
        match self.relay.install(chain) {
            Ok(serving) => info!(epoch, serving, "relay directory installed"),
            // The relay serves nothing now. A later publication can repair it.
            Err(error) => warn!(epoch, %error, "relay directory not usable"),
        }
        Ok(())
    }

    /// Refresh until `stop` changes. Returns after the last refresh has released
    /// its files, so that a successor can open them.
    pub(super) async fn run(mut self, interval: Duration, mut stop: watch::Receiver<bool>) {
        loop {
            let refreshed = tokio::task::spawn_blocking(move || {
                self.refresh();
                self
            });
            self = match refreshed.await {
                Ok(feed) => feed,
                // The panic hook has printed the details. The caller ends the service.
                Err(_) => return,
            };
            tokio::select! {
                _ = stop.wait_for(|stopped| *stopped) => return,
                () = tokio::time::sleep(interval) => {}
            }
        }
    }
}
