//! Single-session, operator-local ingestion into the already locked Inrou store.
//! The worker owns neither a manager handle nor a consensus executor task.

use std::{
    fs, io,
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    thread,
    time::Duration,
};

use iroha_fs::PrivateDirectory;
use iroha_futures::supervisor::ShutdownSignal;
use parking_lot::Mutex;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};
use sorafs_manifest::operator_preseed::live::SOCKET_NAME;

use super::{SORACLOUD_OPERATOR_PRESEED_MAX_MANIFEST_SCAN_V1, SoracloudRuntimeManager};

/// Time before a failed listener is bound again.
const REBIND_DELAY: Duration = Duration::from_secs(30);

/// The backend retains its exclusive store lock across binding, every session
/// and cleanup. Never unlink another listener or a replacement at this name.
struct Endpoint {
    root: PrivateDirectory,
    path: PathBuf,
    identity: (u64, u64),
}

impl Endpoint {
    fn bind(root: &Path) -> io::Result<(Self, UnixListener)> {
        let root = PrivateDirectory::open(root)?;
        if fs::canonicalize(root.path())? != root.path() {
            return Err(io::Error::other("non-canonical live preseed store"));
        }
        let path = root.path().join(SOCKET_NAME);
        let address = SocketAddrUnix::new(path.as_path())?;
        match Self::socket_identity(&path) {
            Ok(identity) => {
                let probe = UnixStream::from(rustix::net::socket(
                    AddressFamily::UNIX,
                    SocketType::STREAM,
                    None,
                )?);
                probe.set_nonblocking(true)?;
                if rustix::net::connect(&probe, &address) != Err(rustix::io::Errno::CONNREFUSED) {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "existing live preseed socket is not provably stale",
                    ));
                }
                root.revalidate()?;
                if Self::socket_identity(&path)? != identity {
                    return Err(io::Error::other("stale live preseed socket changed"));
                }
                fs::remove_file(&path)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        root.revalidate()?;
        let listener = UnixListener::bind(&path)?;
        let bound = fs::symlink_metadata(&path)?;
        if !bound.file_type().is_socket() || bound.uid() != rustix::process::geteuid().as_raw() {
            return Err(io::Error::other("unexpected live preseed socket owner"));
        }
        let endpoint = Self {
            root,
            path,
            identity: (bound.dev(), bound.ino()),
        };
        fs::set_permissions(&endpoint.path, fs::Permissions::from_mode(0o600))?;
        endpoint.revalidate()?;
        listener.set_nonblocking(true)?;
        rustix::net::listen(&listener, 1)?;
        Ok((endpoint, listener))
    }

    fn socket_identity(path: &Path) -> io::Result<(u64, u64)> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_socket()
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.nlink() != 1
            || metadata.mode() & 0o7777 != 0o600
        {
            return Err(io::Error::other("invalid live preseed socket custody"));
        }
        Ok((metadata.dev(), metadata.ino()))
    }

    fn revalidate(&self) -> io::Result<()> {
        self.root.revalidate()?;
        if Self::socket_identity(&self.path)? != self.identity {
            return Err(io::Error::other("live preseed socket was replaced"));
        }
        Ok(())
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if self.revalidate().is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) struct Worker {
    stop: ShutdownSignal,
    active: Weak<Mutex<Option<UnixStream>>>,
    thread: Option<thread::JoinHandle<thread::Result<()>>>,
}

impl Worker {
    pub(super) fn start(
        manager: &SoracloudRuntimeManager,
        shutdown: ShutdownSignal,
    ) -> Option<Self> {
        if !manager.config.inrou.live_preseed
            || !manager.config.inrou.enabled
            || manager.inrou_startup_capability.is_none()
            || manager
                .sorafs_node
                .as_ref()
                .is_some_and(sorafs_node::NodeHandle::is_enabled)
            || shutdown.is_sent()
        {
            return None;
        }
        let view = Arc::clone(manager.operator_preseed_store.as_ref()?);
        let capacity = view.max_capacity_bytes?;
        let backend = Arc::clone(&view.snapshot().backend);
        let root = backend.root_dir().to_owned();
        let network = manager.state.network_id_ref().to_string();
        let validator = manager.config.local_validator_account_id.clone()?;
        let peer = manager.config.local_peer_id.clone()?;
        Self::spawn(
            shutdown,
            REBIND_DELAY,
            move || Endpoint::bind(&root),
            move |stream, endpoint, cancelled| {
                sorafs_node::operator_preseed::live::serve_session(
                    stream,
                    &backend,
                    &network,
                    &validator,
                    &peer,
                    capacity,
                    SORACLOUD_OPERATOR_PRESEED_MAX_MANIFEST_SCAN_V1,
                    |digests| {
                        endpoint.revalidate().map_err(|error| error.to_string())?;
                        if cancelled() {
                            return Err("live preseed stopping before publication".to_owned());
                        }
                        view.publish(digests)
                    },
                    cancelled,
                )
            },
        )
        .map_err(|error| {
            iroha_logger::warn!(?error, "Inrou live preseed worker unavailable");
        })
        .ok()
    }

    fn spawn(
        shutdown: ShutdownSignal,
        rebind_delay: Duration,
        mut bind: impl FnMut() -> io::Result<(Endpoint, UnixListener)> + Send + 'static,
        mut serve: impl FnMut(&mut UnixStream, &Endpoint, &dyn Fn() -> bool) -> Result<(), String>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let stop = ShutdownSignal::new();
        // A failed worker must close the pending connection even if the
        // manager continues to own its shutdown handle.
        let worker_active = Arc::new(Mutex::new(None));
        let active = Arc::downgrade(&worker_active);
        let worker_stop = stop.clone();
        let mut run = move || -> io::Result<()> {
            let cancelled = || worker_stop.is_sent() || shutdown.is_sent();
            if cancelled() {
                return Ok(());
            }
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()?;
            let mut accept_sessions = || -> io::Result<()> {
                let (endpoint, listener) = bind()?;
                let listener = {
                    let _entered = runtime.enter();
                    tokio::net::UnixListener::from_std(listener)?
                };
                while !cancelled() {
                    let Some(connection) = runtime.block_on(async {
                        tokio::select! {
                            biased;
                            () = worker_stop.receive() => None,
                            () = shutdown.receive() => None,
                            accepted = listener.accept() => Some(accepted),
                        }
                    }) else {
                        break;
                    };
                    let (stream, _) = connection?;
                    endpoint.revalidate()?;
                    if !stream
                        .peer_cred()
                        .is_ok_and(|cred| cred.uid() == rustix::process::geteuid().as_raw())
                    {
                        continue;
                    }
                    let mut stream = stream.into_std()?;
                    stream.set_nonblocking(false)?;
                    *worker_active.lock() = Some(stream.try_clone()?);
                    if !cancelled()
                        && let Err(error) = serve(&mut stream, &endpoint, &cancelled)
                    {
                        iroha_logger::warn!(%error, "Inrou live preseed session refused");
                    }
                    worker_active.lock().take();
                }
                Ok(())
            };
            // Another listener, a replaced socket or exhausted descriptors can go away again.
            while let Err(error) = accept_sessions() {
                iroha_logger::warn!(
                    ?error,
                    retry_after_ms = rebind_delay.as_millis(),
                    "Inrou live preseed listener unavailable; binding it again"
                );
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        () = worker_stop.receive() => {}
                        () = shutdown.receive() => {}
                        () = tokio::time::sleep(rebind_delay) => {}
                    }
                });
                if cancelled() {
                    break;
                }
            }
            Ok(())
        };
        let thread = crate::panic_recovery::spawn_thread_recoverable(
            thread::Builder::new().name("inrou-live-preseed".into()),
            move || {
                if let Err(error) = run() {
                    iroha_logger::warn!(?error, "Inrou live preseed listener unavailable");
                }
            },
        )?;
        Ok(Self {
            stop,
            active,
            thread: Some(thread),
        })
    }

    fn stop(&self) {
        self.stop.send();
        if let Some(connection) = self.active.upgrade()
            && let Some(active) = connection.lock().take()
        {
            let _ = active.shutdown(Shutdown::Both);
        }
    }

    pub(super) async fn shutdown(mut self) {
        self.stop();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // A blocked filesystem operation cannot be cancelled. Retain custody
        // in that thread until it returns, without delaying validator shutdown.
        if tokio::time::timeout(Duration::from_millis(500), async {
            while !thread.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .is_err()
        {
            iroha_logger::warn!("Inrou live preseed worker still draining at shutdown");
        } else if crate::panic_recovery::join_thread_recoverable(thread).is_err() {
            iroha_logger::warn!("Inrou live preseed worker panicked");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Read, os::unix::fs::symlink};

    use super::*;

    fn private_root() -> io::Result<tempfile::TempDir> {
        // Stay below the platform's sockaddr_un limit, including on macOS.
        let root = tempfile::tempdir_in(fs::canonicalize("/tmp")?)?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        Ok(root)
    }

    #[test]
    fn live_preseed_socket_reclaims_only_stale_private_sockets() -> io::Result<()> {
        let root = private_root()?;
        let path = root.path().join(SOCKET_NAME);
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755))?;
        assert!(Endpoint::bind(root.path()).is_err());
        assert!(!path.exists());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        fs::write(&path, b"unrelated")?;
        assert!(Endpoint::bind(root.path()).is_err());
        assert_eq!(fs::read(&path)?, b"unrelated");
        fs::remove_file(&path)?;
        symlink(root.path().join("missing"), &path)?;
        assert!(Endpoint::bind(root.path()).is_err());
        assert!(path.is_symlink());
        fs::remove_file(&path)?;

        let old = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        assert!(Endpoint::bind(root.path()).is_err(), "active listener");
        drop(old);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
        assert!(Endpoint::bind(root.path()).is_err(), "unsafe stale socket");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let (endpoint, _listener) = Endpoint::bind(root.path())?;
        assert_eq!(fs::symlink_metadata(&path)?.mode() & 0o7777, 0o600);
        fs::remove_file(&path)?;
        let _replacement = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        assert!(endpoint.revalidate().is_err());
        drop(endpoint);
        assert!(path.exists(), "cleanup must leave the replacement alone");
        Ok(())
    }

    #[tokio::test]
    async fn live_preseed_refusal_preserves_listener_and_shutdown_interrupts_idle_peer()
    -> io::Result<()> {
        let root = private_root()?;
        let path = root.path().join(SOCKET_NAME);
        let store = root.path().to_owned();
        let shutdown = ShutdownSignal::new();
        let (ready, bound) = tokio::sync::oneshot::channel();
        let mut ready = Some(ready);
        let (began, mut sessions) = tokio::sync::mpsc::channel(2);
        let worker = Worker::spawn(
            shutdown.clone(),
            REBIND_DELAY,
            move || {
                let listener = Endpoint::bind(&store)?;
                if let Some(ready) = ready.take() {
                    let _ = ready.send(());
                }
                Ok(listener)
            },
            move |stream, _, cancelled| {
                began.try_send(()).unwrap();
                let mut byte = [0];
                match stream.read(&mut byte) {
                    Ok(0) | Err(_) if cancelled() => Ok(()),
                    Ok(1) => Err("deliberate session rejection".to_owned()),
                    other => panic!("unexpected live preseed read: {other:?}"),
                }
            },
        )?;
        bound.await.expect("bound local listener");
        let mut rejected = UnixStream::connect(&path)?;
        rejected.set_read_timeout(Some(Duration::from_secs(5)))?;
        std::io::Write::write_all(&mut rejected, b"x")?;
        // The accept queue deliberately holds only one pending connection.
        // Observe the first rejection before testing that the next one runs.
        assert_eq!(rejected.read(&mut [0])?, 0);
        let _idle = UnixStream::connect(&path)?;
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), sessions.recv())
                    .await
                    .unwrap(),
                Some(())
            );
        }
        worker.shutdown().await;
        assert!(
            !shutdown.is_sent(),
            "the listener cannot stop the validator"
        );
        assert!(!path.exists());
        Ok(())
    }

    #[tokio::test]
    async fn live_preseed_listener_returns_after_its_socket_was_replaced() -> io::Result<()> {
        let root = private_root()?;
        let path = root.path().join(SOCKET_NAME);
        let store = root.path().to_owned();
        let (bound, mut bindings) = tokio::sync::mpsc::channel(8);
        let (began, mut sessions) = tokio::sync::mpsc::channel(8);
        let worker = Worker::spawn(
            ShutdownSignal::new(),
            Duration::from_millis(20),
            move || {
                let listener = Endpoint::bind(&store);
                let _ = bound.try_send(listener.is_ok());
                listener
            },
            move |_, _, _| {
                let _ = began.try_send(());
                Ok(())
            },
        )?;
        let next = Duration::from_secs(10);
        assert_eq!(
            tokio::time::timeout(next, bindings.recv()).await.unwrap(),
            Some(true)
        );
        // The listener accepts this connection on a name that is no longer its own.
        let moved = root.path().join("moved");
        fs::rename(&path, &moved)?;
        fs::write(&path, b"foreign")?;
        let _refused = UnixStream::connect(&moved)?;
        assert_eq!(
            tokio::time::timeout(next, bindings.recv()).await.unwrap(),
            Some(false),
            "the listener must not replace a foreign file"
        );
        fs::remove_file(&path)?;
        while tokio::time::timeout(next, bindings.recv()).await.unwrap() != Some(true) {}
        assert!(sessions.try_recv().is_err());
        let _served = UnixStream::connect(&path)?;
        assert_eq!(
            tokio::time::timeout(next, sessions.recv()).await.unwrap(),
            Some(())
        );
        worker.shutdown().await;
        Ok(())
    }
}
