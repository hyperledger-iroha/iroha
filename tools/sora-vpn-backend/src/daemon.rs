//! The daemon: command line, relay socket, sessions and shutdown.
use crate::{
    address::{IpFamily, normalize_mtu, validate_linux_interface_name},
    admission::BootstrapAuthenticator,
    command::{HostCommands, SystemCommands},
    custody::validate_trusted_directory_chain,
    error::BackendError,
    host::{ExitInterfaces, HostNetwork, resolve_egress_interface},
    session::SessionServer,
};
use clap::{ArgAction, Parser};
use std::{
    fs, io,
    os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{UnixListener, UnixStream},
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
    task::JoinSet,
    time::timeout,
};

const DEFAULT_BACKEND_ENDPOINT: &str = "unix:/run/sora-vpn-backend.sock";
const DEFAULT_REPLAY_DIRECTORY: &str = "/run/sora-vpn-backend-replay";
const DEFAULT_INTERFACE_PREFIX: &str = "svpn";
pub(crate) const MAX_CONCURRENT_SESSIONS_V1: usize = 128;
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(250);
/// Time between two checks that no other program has changed the host.
const HOST_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// Longest wait for the owner of an existing socket to answer at startup.
const SOCKET_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Privileged relay-side exit for paid VPN sessions.
#[derive(Debug, Parser)]
#[command(name = "sora-vpn-backend")]
pub struct Cli {
    /// Unix socket for the relay, as `unix:/absolute/path`.
    #[arg(long, env = "SORANET_VPN_BACKEND_ENDPOINT", default_value = DEFAULT_BACKEND_ENDPOINT)]
    endpoint: String,
    /// Private file with the secret shared with the relay.
    #[arg(long, env = "SORANET_VPN_BACKEND_BOOTSTRAP_SECRET_PATH")]
    bootstrap_secret_path: Option<PathBuf>,
    /// Private directory for used nonces and the original forwarding settings.
    #[arg(
        long,
        env = "SORANET_VPN_BACKEND_REPLAY_DIRECTORY",
        default_value = DEFAULT_REPLAY_DIRECTORY
    )]
    replay_directory: PathBuf,
    /// Relay user id; defaults to this process's user on Linux.
    #[arg(long, env = "SORANET_VPN_BACKEND_ALLOWED_UID")]
    allowed_uid: Option<u32>,
    /// Relay group id; defaults to this process's group on Linux.
    #[arg(long, env = "SORANET_VPN_BACKEND_ALLOWED_GID")]
    allowed_gid: Option<u32>,
    /// Name prefix reserved for this daemon's interfaces and firewall chains.
    #[arg(long, env = "SORANET_VPN_BACKEND_INTERFACE", default_value = DEFAULT_INTERFACE_PREFIX)]
    interface_prefix: String,
    /// Tunnel MTU when the relay sends none.
    #[arg(long, env = "SORANET_VPN_BACKEND_MTU", default_value_t = 1280)]
    mtu: u64,
    /// Public interface; defaults to the one with the host's default route.
    #[arg(long, env = "SORANET_VPN_BACKEND_EGRESS_INTERFACE")]
    egress_interface: Option<String>,
    /// Forward client IPv4 traffic, translated to this host's address.
    #[arg(long, env = "SORANET_VPN_BACKEND_IPV4_FORWARD", default_value_t = true, action = ArgAction::Set)]
    ipv4_forward: bool,
    /// Forward client IPv6 traffic, translated to this host's address.
    #[arg(long, env = "SORANET_VPN_BACKEND_IPV6_FORWARD", default_value_t = true, action = ArgAction::Set)]
    ipv6_forward: bool,
}
impl Cli {
    fn exit_interfaces(
        &self,
        commands: &impl HostCommands,
    ) -> Result<ExitInterfaces, BackendError> {
        let resolve = |served: bool, family| {
            served
                .then(|| {
                    resolve_egress_interface(commands, self.egress_interface.as_deref(), family)
                })
                .transpose()
        };
        Ok(ExitInterfaces {
            ipv4: resolve(self.ipv4_forward, IpFamily::V4)?,
            ipv6: resolve(self.ipv6_forward, IpFamily::V6)?,
        })
    }
}
fn parse_backend_endpoint(endpoint: &str) -> Result<PathBuf, BackendError> {
    match endpoint.strip_prefix("unix:") {
        Some(path) if path.starts_with('/') => Ok(PathBuf::from(path)),
        Some(_) => Err(BackendError::InvalidConfig(
            "backend endpoint unix form must be unix:/absolute/path".to_owned(),
        )),
        None => Err(BackendError::InvalidConfig(
            "backend endpoint must use unix:/absolute/path; TCP is not an authenticated local peer boundary"
                .to_owned(),
        )),
    }
}
/// Identifies the running kernel, whose restart also resets host network state.
fn boot_id() -> Result<String, BackendError> {
    if cfg!(target_os = "linux") {
        Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .to_owned())
    } else {
        Ok(String::new())
    }
}

/// Runs the daemon until it receives SIGTERM or SIGINT.
///
/// # Errors
///
/// Returns an error for an invalid configuration, when another program has changed
/// the network setup, or when host network state could not be restored.
pub async fn run(cli: Cli) -> Result<(), BackendError> {
    let cli = Arc::new(cli);
    let socket_path = parse_backend_endpoint(&cli.endpoint)?;
    let secret_path = cli.bootstrap_secret_path.as_deref().ok_or_else(|| {
        BackendError::InvalidConfig(
            "bootstrap_secret_path is required for every backend endpoint".to_owned(),
        )
    })?;
    let interface_prefix =
        validate_linux_interface_name(&cli.interface_prefix, "interface_prefix")?;
    let default_mtu = normalize_mtu(cli.mtu)?;
    let peer = RelayIdentity {
        uid: cli.allowed_uid.or_else(default_allowed_uid),
        gid: cli.allowed_gid.or_else(default_allowed_gid),
    };
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;
    // Opening the replay directory takes the lock that makes this process the
    // only owner of a leftover socket and of the firewall chains below.
    let authenticator = BootstrapAuthenticator::open(secret_path, &cli.replay_directory)?;
    free_unix_socket_path(&socket_path).await?;
    let host = HostNetwork::install(
        SystemCommands,
        &interface_prefix,
        cli.exit_interfaces(&SystemCommands)?,
        &cli.replay_directory,
        &boot_id()?,
    )?;
    let server = Arc::new(SessionServer::new(
        host,
        authenticator,
        interface_prefix,
        default_mtu,
    ));
    let mut sessions = JoinSet::new();
    let served = async {
        let listener = UnixListener::bind(&socket_path)?;
        let mut socket_guard = UnixSocketGuard::capture(&socket_path)?;
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o660))?;
        eprintln!(
            "sora-vpn-backend listening on unix:{}",
            socket_path.display()
        );
        let ended = tokio::select! {
            _ = sigterm.recv() => Ok(()),
            _ = sigint.recv() => Ok(()),
            () = accept_sessions(&listener, peer, &server, &mut sessions) => Ok(()),
            change = host_change(&server, &cli) => Err(change),
        };
        drop(listener);
        socket_guard.cleanup()?;
        ended
    }
    .await;
    server.stop();
    while let Some(result) = sessions.join_next().await {
        report_session_task_result(result);
    }
    let removed = tokio::task::spawn_blocking(move || server.host().remove())
        .await
        .unwrap_or_else(|error| {
            Err(BackendError::State(format!(
                "host network removal failed: {error}"
            )))
        });
    match (served, removed) {
        (served, Ok(())) => served,
        (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(removal_error)) => {
            Err(BackendError::State(format!("{error}; {removal_error}")))
        }
    }
}
/// Returns when another program has changed the host. Only a new start sets it up again.
async fn host_change(
    server: &Arc<SessionServer<HostNetwork<SystemCommands>>>,
    cli: &Arc<Cli>,
) -> BackendError {
    loop {
        tokio::time::sleep(HOST_CHECK_INTERVAL).await;
        let (server, cli) = (Arc::clone(server), Arc::clone(cli));
        let check = tokio::task::spawn_blocking(move || {
            let exits = cli.exit_interfaces(&SystemCommands).ok();
            server.host().change(exits.as_ref())
        });
        let failure = match check.await {
            Ok(Ok(None)) => continue,
            Ok(Ok(Some(change))) => {
                return BackendError::State(format!(
                    "another program has changed this host: {change}"
                ));
            }
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        eprintln!("vpn backend could not check the host: {failure}");
    }
}
async fn accept_sessions(
    listener: &UnixListener,
    peer: RelayIdentity,
    server: &Arc<SessionServer<HostNetwork<SystemCommands>>>,
    sessions: &mut JoinSet<()>,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SESSIONS_V1));
    loop {
        let stream = tokio::select! {
            Some(result) = sessions.join_next(), if !sessions.is_empty() => {
                report_session_task_result(result);
                continue;
            }
            stream = accept_with_retry(async || Ok(listener.accept().await?.0)) => stream,
        };
        if let Err(error) = peer.verify(&stream) {
            eprintln!("vpn backend rejected unix peer: {error}");
            continue;
        }
        let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
            eprintln!("vpn backend rejected unix peer: session capacity reached");
            continue;
        };
        let server = Arc::clone(server);
        sessions.spawn(async move {
            let _permit = permit;
            if let Err(error) = server.serve(stream).await {
                eprintln!("vpn backend session failed: {error}");
            }
        });
    }
}
/// Waits for a connection. A failed accept, for example without a free
/// descriptor, must not end the sessions that already run.
async fn accept_with_retry<T>(mut accept: impl AsyncFnMut() -> io::Result<T>) -> T {
    loop {
        match accept().await {
            Ok(accepted) => return accepted,
            Err(error) => {
                eprintln!("vpn backend could not accept a connection: {error}");
                tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
            }
        }
    }
}
fn report_session_task_result(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        eprintln!("vpn backend session task failed: {error}");
    }
}

/// The only local process that may open sessions.
#[derive(Debug, Clone, Copy)]
struct RelayIdentity {
    uid: Option<u32>,
    gid: Option<u32>,
}
impl RelayIdentity {
    #[cfg(target_os = "linux")]
    fn verify(self, stream: &UnixStream) -> Result<(), BackendError> {
        let credentials = stream.peer_cred()?;
        for (kind, allowed, actual) in [
            ("uid", self.uid, credentials.uid()),
            ("gid", self.gid, credentials.gid()),
        ] {
            if allowed.is_some_and(|allowed| allowed != actual) {
                return Err(BackendError::InvalidConfig(format!(
                    "unix backend peer {kind} {actual} is not allowed"
                )));
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    fn verify(self, _stream: &UnixStream) -> Result<(), BackendError> {
        if self.uid.is_some() || self.gid.is_some() {
            return Err(BackendError::InvalidConfig(
                "unix peer credential checks are not supported on this platform".to_owned(),
            ));
        }
        Ok(())
    }
}
#[cfg(target_os = "linux")]
fn default_allowed_uid() -> Option<u32> {
    // SAFETY: geteuid has no preconditions and does not dereference pointers.
    Some(unsafe { nix::libc::geteuid() })
}
#[cfg(all(unix, not(target_os = "linux")))]
fn default_allowed_uid() -> Option<u32> {
    None
}
#[cfg(target_os = "linux")]
fn default_allowed_gid() -> Option<u32> {
    // SAFETY: getegid has no preconditions and does not dereference pointers.
    Some(unsafe { nix::libc::getegid() })
}
#[cfg(all(unix, not(target_os = "linux")))]
fn default_allowed_gid() -> Option<u32> {
    None
}
/// Removes the socket of a backend that crashed. Anything else at this path is an error.
///
/// The caller holds the replay directory, so no other backend with this state is running. One
/// with another state would answer the connection that is attempted here.
async fn free_unix_socket_path(path: &Path) -> Result<(), BackendError> {
    validate_unix_socket_path(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let refuse = |reason: &str| {
        BackendError::InvalidConfig(format!(
            "refusing to unlink the existing backend endpoint {}: {reason}",
            path.display()
        ))
    };
    if !metadata.file_type().is_socket() {
        return Err(refuse("it is not a socket"));
    }
    // SAFETY: geteuid has no preconditions and does not dereference pointers.
    if metadata.uid() != unsafe { nix::libc::geteuid() } {
        return Err(refuse("it belongs to another user"));
    }
    match timeout(SOCKET_PROBE_TIMEOUT, UnixStream::connect(path)).await {
        Ok(Err(error)) if error.kind() == io::ErrorKind::ConnectionRefused => {}
        Ok(Ok(_)) => return Err(refuse("another process is listening on it")),
        Ok(Err(error)) => return Err(refuse(&format!("its owner is unknown: {error}"))),
        Err(_) => return Err(refuse("it does not answer")),
    }
    eprintln!(
        "vpn backend removes the socket {} of a crashed run",
        path.display()
    );
    let mut leftover = UnixSocketGuard {
        path: path.to_path_buf(),
        device: metadata.dev(),
        inode: metadata.ino(),
        armed: true,
    };
    Ok(leftover.cleanup()?)
}
#[derive(Debug)]
struct UnixSocketGuard {
    path: PathBuf,
    device: u64,
    inode: u64,
    armed: bool,
}
impl UnixSocketGuard {
    fn capture(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "created backend endpoint is not a Unix socket",
            ));
        }
        Ok(Self {
            path: path.to_path_buf(),
            device: metadata.dev(),
            inode: metadata.ino(),
            armed: true,
        })
    }
    fn cleanup(&mut self) -> io::Result<()> {
        if !self.armed {
            return Ok(());
        }
        self.armed = false;
        match fs::symlink_metadata(&self.path) {
            Ok(metadata)
                if metadata.file_type().is_socket()
                    && metadata.dev() == self.device
                    && metadata.ino() == self.inode =>
            {
                fs::remove_file(&self.path)
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}
impl Drop for UnixSocketGuard {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!(
                "failed to remove owned Unix backend endpoint {}: {error}",
                self.path.display()
            );
        }
    }
}
fn validate_unix_socket_path(path: &Path) -> Result<(), BackendError> {
    if !path.is_absolute() {
        return Err(BackendError::InvalidConfig(
            "backend Unix socket path must be absolute".to_owned(),
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        BackendError::InvalidConfig("backend Unix socket path must have a parent".to_owned())
    })?;
    let canonical_parent = fs::canonicalize(parent)?;
    if canonical_parent != parent {
        return Err(BackendError::InvalidConfig(format!(
            "backend Unix socket parent {} must not contain symlinks or traversal",
            parent.display()
        )));
    }
    validate_trusted_directory_chain(&canonical_parent, "backend Unix socket")
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDirectory;

    fn cli(arguments: &[&str]) -> Cli {
        Cli::try_parse_from([&["sora-vpn-backend"], arguments].concat()).expect("command line")
    }
    /// Reports one default route per family, on different interfaces.
    struct Routes;
    impl HostCommands for Routes {
        fn run(&self, _program: &str, arguments: &[String]) -> Result<String, BackendError> {
            Ok(match arguments[0].as_str() {
                "-4" => "default via 192.0.2.1 dev wan0 proto dhcp metric 100\n".to_owned(),
                _ => "default via fe80::1 dev wan6 proto static\n".to_owned(),
            })
        }
    }
    #[test]
    fn default_command_line_serves_both_families_through_their_default_routes() {
        let exits = cli(&[]).exit_interfaces(&Routes).expect("default routes");
        assert_eq!(exits.ipv4.as_deref(), Some("wan0"));
        assert_eq!(exits.ipv6.as_deref(), Some("wan6"));
    }
    #[test]
    fn a_family_can_be_disabled_on_the_command_line() {
        let exits = cli(&["--ipv6-forward=false"])
            .exit_interfaces(&Routes)
            .expect("IPv4 only");
        assert_eq!(exits.ipv4.as_deref(), Some("wan0"));
        assert_eq!(exits.ipv6, None);
    }
    #[tokio::test]
    async fn startup_requires_a_bootstrap_secret() {
        let error = run(cli(&[])).await.expect_err("missing secret");
        assert!(error.to_string().contains("every backend endpoint"));
    }
    #[tokio::test(start_paused = true)]
    async fn a_failed_accept_is_retried() {
        let mut attempts = 0;
        let accepted = accept_with_retry(async || {
            attempts += 1;
            if attempts < 3 {
                Err(io::Error::from_raw_os_error(nix::libc::EMFILE))
            } else {
                Ok("connection")
            }
        })
        .await;
        assert_eq!(accepted, "connection");
    }
    #[test]
    fn backend_endpoint_is_unix_only() {
        assert_eq!(
            parse_backend_endpoint(DEFAULT_BACKEND_ENDPOINT).expect("absolute Unix endpoint"),
            PathBuf::from("/run/sora-vpn-backend.sock")
        );
        assert!(parse_backend_endpoint("unix:relative.sock").is_err());
        assert!(parse_backend_endpoint("tcp://127.0.0.1:19090").is_err());
    }
    #[tokio::test]
    async fn unix_peer_credentials_reject_unauthorized_peer() {
        let (stream, _peer) = UnixStream::pair().expect("unix stream pair");
        let identity = RelayIdentity {
            uid: Some(u32::MAX),
            gid: None,
        };
        let error = identity
            .verify(&stream)
            .expect_err("unexpected uid must fail");
        assert!(
            error.to_string().contains("not allowed")
                || error.to_string().contains("not supported")
        );
    }
    #[tokio::test]
    async fn unix_socket_startup_refuses_existing_regular_files() {
        let directory = TestDirectory::new("regular-socket");
        let path = directory.path().join("backend.sock");
        fs::write(&path, b"operator data").expect("write regular-file fixture");
        let error = free_unix_socket_path(&path)
            .await
            .expect_err("backend startup must not delete a non-socket path");
        assert!(error.to_string().contains("refusing to unlink"));
        assert_eq!(fs::read(&path).expect("fixture remains"), b"operator data");
    }
    #[tokio::test]
    async fn unix_socket_startup_removes_the_socket_of_a_crashed_run() {
        let directory = TestDirectory::for_socket("stale-socket");
        let path = directory.path().join("s");
        // A listener that is closed without unlinking its path is what `kill -9` leaves behind.
        drop(std::os::unix::net::UnixListener::bind(&path).expect("bind socket"));
        assert!(fs::symlink_metadata(&path).is_ok(), "the path remains");
        free_unix_socket_path(&path).await.expect("stale socket");
        UnixListener::bind(&path).expect("the endpoint can be bound again");
    }
    #[tokio::test]
    async fn unix_socket_startup_preserves_existing_live_socket() {
        let directory = TestDirectory::for_socket("live-socket");
        let path = directory.path().join("s");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind live socket");
        let error = free_unix_socket_path(&path)
            .await
            .expect_err("a second backend must not unlink a live listener");
        assert!(error.to_string().contains("refusing to unlink"));
        assert!(
            fs::symlink_metadata(&path)
                .expect("live socket remains")
                .file_type()
                .is_socket()
        );
        drop(listener);
    }
    #[test]
    fn unix_socket_guard_removes_only_the_endpoint_it_captured() {
        let directory = TestDirectory::for_socket("socket-guard");
        let path = directory.path().join("g");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind owned socket");
        let mut guard = UnixSocketGuard::capture(&path).expect("capture owned socket identity");
        drop(listener);
        guard.cleanup().expect("remove exact owned socket");
        assert!(!path.exists());

        let old_listener = std::os::unix::net::UnixListener::bind(&path).expect("bind old socket");
        let mut guard = UnixSocketGuard::capture(&path).expect("capture old socket identity");
        fs::remove_file(&path).expect("unlink old socket pathname");
        let replacement = std::os::unix::net::UnixListener::bind(&path)
            .expect("bind replacement socket at same path");
        let replacement_metadata = fs::symlink_metadata(&path).expect("replacement metadata");
        guard.cleanup().expect("replacement must be preserved");
        let after = fs::symlink_metadata(&path).expect("replacement remains");
        assert_eq!(after.dev(), replacement_metadata.dev());
        assert_eq!(after.ino(), replacement_metadata.ino());
        drop(replacement);
        drop(old_listener);
        fs::remove_file(&path).expect("remove replacement fixture");
    }
    #[test]
    fn unix_socket_path_rejects_attacker_writable_parent() {
        let directory = TestDirectory::new("writable-socket-parent");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o777))
            .expect("make socket parent writable");
        let path = directory.path().join("sora-vpn-backend.sock");
        let error = validate_unix_socket_path(&path)
            .expect_err("world-writable socket parent must fail closed");
        assert!(error.to_string().contains("writable"));
    }
}
