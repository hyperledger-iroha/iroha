//! Authenticated connection to the local exit backend.

#[cfg(unix)]
use std::{
    fs,
    os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _},
};
use std::{io, path::Path, time::SystemTime};

use iroha_data_model::soranet::vpn::{
    VPN_DEFAULT_TUNNEL_MTU_BYTES, VpnHelperTicketV1, derive_vpn_session_address_plan_v1,
};
use norito::codec::{Decode, Encode};
use thiserror::Error;
#[cfg(not(unix))]
use tokio::io::DuplexStream;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
#[cfg(unix)]
use tokio::net::UnixStream;
use zeroize::Zeroize as _;

use super::super::unix_time_ms;
use crate::config;

const BOOTSTRAP_MAGIC: &[u8; 8] = b"SVPNBE1\0";
const BOOTSTRAP_MAC_DOMAIN: &[u8] = b"soranet-vpn-backend-bootstrap-v1";
const STATUS_READY: u8 = 1;

/// Stream to the backend of one session.
#[cfg(unix)]
pub(super) type BackendStream = UnixStream;
/// The shared code needs a stream type on hosts where no backend can be authenticated.
#[cfg(not(unix))]
pub(super) type BackendStream = DuplexStream;

/// Failure to start a session at the backend.
#[derive(Debug, Error)]
pub(super) enum BackendError {
    #[error("the VPN backend connection failed: {0}")]
    Io(#[from] io::Error),
    #[error("the VPN backend refused the session: {0}")]
    Refused(String),
    #[error("the VPN backend endpoint is unusable: {0}")]
    Endpoint(#[from] config::ConfigError),
}

/// Session parameters. `sora-vpn-backend` defines the same layout, and the shared vector in
/// `fixtures/soranet_vpn/wire_v1.txt` pins both.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
struct Bootstrap {
    session_id_hex: String,
    server_tunnel_addresses: Vec<String>,
    client_ipv4_address: [u8; 4],
    client_ipv6_address: [u8; 16],
    session_routes: Vec<String>,
    mtu_bytes: u16,
}

#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
struct BootstrapEnvelope {
    bootstrap: Bootstrap,
    timestamp_ms: u64,
    nonce: [u8; 16],
    mac: [u8; 32],
}

fn bootstrap(ticket: &VpnHelperTicketV1) -> Bootstrap {
    let addresses = derive_vpn_session_address_plan_v1(ticket.session_id);
    Bootstrap {
        session_id_hex: hex::encode(ticket.session_id),
        server_tunnel_addresses: addresses.server_tunnel_addresses,
        client_ipv4_address: ticket.client_ipv4_address,
        client_ipv6_address: ticket.client_ipv6_address,
        session_routes: addresses.session_routes,
        mtu_bytes: VPN_DEFAULT_TUNNEL_MTU_BYTES,
    }
}

fn bootstrap_frame(
    bootstrap: Bootstrap,
    secret: &[u8; 32],
    timestamp_ms: u64,
    nonce: [u8; 16],
) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new_keyed(secret);
    hasher.update(BOOTSTRAP_MAC_DOMAIN);
    hasher.update(&bootstrap.encode());
    hasher.update(&timestamp_ms.to_be_bytes());
    hasher.update(&nonce);
    let mac = *hasher.finalize().as_bytes();
    hasher.zeroize();
    let payload = BootstrapEnvelope {
        bootstrap,
        timestamp_ms,
        nonce,
        mac,
    }
    .encode();
    let length = u16::try_from(payload.len()).expect("the bootstrap has a small fixed shape");
    [BOOTSTRAP_MAGIC, length.to_be_bytes().as_slice(), &payload].concat()
}

/// Ask the backend to start a session and wait until it is ready.
pub(super) async fn start_session<S: AsyncRead + AsyncWrite + Unpin>(
    backend: &mut S,
    ticket: &VpnHelperTicketV1,
    secret: &[u8; 32],
) -> Result<(), BackendError> {
    let now_ms = unix_time_ms(SystemTime::now());
    let frame = bootstrap_frame(bootstrap(ticket), secret, now_ms, rand::random());
    backend.write_all(&frame).await?;
    backend.flush().await?;

    let status = backend.read_u8().await?;
    let length = usize::from(backend.read_u16().await?);
    let mut message = vec![0_u8; length];
    backend.read_exact(&mut message).await?;
    if status == STATUS_READY {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&message);
    Err(BackendError::Refused(if message.is_empty() {
        "no reason given".to_owned()
    } else {
        message.escape_debug().take(512).collect()
    }))
}

/// Connect to the backend and authenticate its socket and process before any protocol byte.
#[cfg(unix)]
pub(super) async fn connect(path: &Path, uid: u32, gid: u32) -> io::Result<BackendStream> {
    let expected = inspect_socket(path, uid, gid)?;
    let backend = UnixStream::connect(path).await?;
    // File checks alone do not identify the process that accepted this connection.
    let peer = backend.peer_cred()?;
    if (peer.uid(), peer.gid()) != (uid, gid) {
        return Err(refused(format!(
            "VPN backend peer credentials {}/{} do not match the configured {uid}/{gid}",
            peer.uid(),
            peer.gid()
        )));
    }
    if inspect_socket(path, uid, gid)? != expected {
        return Err(refused(
            "the VPN backend socket was replaced while connecting".to_owned(),
        ));
    }
    Ok(backend)
}

/// No session is started without Unix peer credentials.
#[cfg(not(unix))]
pub(super) async fn connect(_path: &Path, _uid: u32, _gid: u32) -> io::Result<BackendStream> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "VPN backend authentication requires Unix socket peer credentials",
    ))
}

#[cfg(unix)]
fn refused(reason: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

/// Check the socket's path, owner and mode, and return its device and inode.
#[cfg(unix)]
fn inspect_socket(path: &Path, uid: u32, gid: u32) -> io::Result<(u64, u64)> {
    let canonical = config::trusted_vpn_backend_socket_path(path, uid)?;
    if canonical != path {
        return Err(refused(format!(
            "the VPN backend socket path {} is not canonical",
            path.display()
        )));
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() || metadata.nlink() != 1 {
        return Err(refused(format!(
            "the VPN backend endpoint {} must be a direct Unix socket with one link",
            path.display()
        )));
    }
    if (metadata.uid(), metadata.gid()) != (uid, gid) {
        return Err(refused(format!(
            "the VPN backend socket owner {}/{} does not match the configured {uid}/{gid}",
            metadata.uid(),
            metadata.gid()
        )));
    }
    if metadata.permissions().mode() & 0o007 != 0 {
        return Err(refused(
            "the VPN backend socket must have no permissions for other users".to_owned(),
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{key, ticket, wire};
    use super::*;

    const SECRET: [u8; 32] = [0x42; 32];

    #[tokio::test]
    async fn a_session_starts_only_after_the_ready_status() {
        let ticket = ticket(1_000);
        let (mut relay, mut backend) = tokio::io::duplex(4_096);
        let serve = async {
            let mut magic = [0_u8; 8];
            backend.read_exact(&mut magic).await.expect("magic");
            assert_eq!(&magic, BOOTSTRAP_MAGIC);
            let length = usize::from(backend.read_u16().await.expect("length"));
            let mut payload = vec![0_u8; length];
            backend.read_exact(&mut payload).await.expect("payload");
            let envelope =
                BootstrapEnvelope::decode(&mut payload.as_slice()).expect("bootstrap envelope");
            assert_eq!(envelope.bootstrap, bootstrap(&ticket));
            assert_eq!(envelope.bootstrap.mtu_bytes, 1_280);
            backend.write_all(&[1, 0, 0]).await.expect("ready");
        };
        let (started, ()) = tokio::join!(start_session(&mut relay, &ticket, &SECRET), serve);
        started.expect("session starts");
    }

    #[tokio::test]
    async fn backend_messages_match_the_wire_vectors() {
        let ticket = VpnHelperTicketV1::parse_at_any_time(&wire("ticket"), key(9).public_key())
            .expect("ticket");
        let frame = bootstrap_frame(bootstrap(&ticket), &SECRET, 2_000, [6; 16]);
        assert_eq!(
            frame,
            wire("backend_bootstrap_frame"),
            "{}",
            hex::encode(&frame)
        );
        for (status, refusal) in [
            ("backend_status_ready", None),
            ("backend_status_refused", Some("busy")),
        ] {
            let (mut relay, mut backend) = tokio::io::duplex(4_096);
            backend.write_all(&wire(status)).await.expect("status");
            match (start_session(&mut relay, &ticket, &SECRET).await, refusal) {
                (Ok(()), None) => {}
                (Err(BackendError::Refused(reason)), Some(expected)) => {
                    assert_eq!(reason, expected);
                }
                (other, _) => panic!("{status}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_refusal_keeps_its_reason_and_cannot_forge_log_lines() {
        let (mut relay, mut backend) = tokio::io::duplex(4_096);
        backend
            .write_all(b"\x00\x00\x09busy\nWARN")
            .await
            .expect("refusal");
        let error = start_session(&mut relay, &ticket(1_000), &SECRET)
            .await
            .expect_err("refused");
        assert_eq!(
            error.to_string(),
            "the VPN backend refused the session: busy\\nWARN"
        );
    }

    #[test]
    fn the_bootstrap_mac_covers_every_field() {
        let frame = |ticket: &VpnHelperTicketV1, secret: [u8; 32], time, nonce| {
            let frame = bootstrap_frame(bootstrap(ticket), &secret, time, nonce);
            BootstrapEnvelope::decode(&mut &frame[10..])
                .expect("envelope")
                .mac
        };
        let base = ticket(1_000);
        let mut other_session = base.clone();
        other_session.session_id[0] ^= 1;
        let reference = frame(&base, SECRET, 5, [6; 16]);
        assert_eq!(reference, frame(&base, SECRET, 5, [6; 16]));
        for changed in [
            frame(&other_session, SECRET, 5, [6; 16]),
            frame(&base, [0x43; 32], 5, [6; 16]),
            frame(&base, SECRET, 6, [6; 16]),
            frame(&base, SECRET, 5, [7; 16]),
        ] {
            assert_ne!(changed, reference);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn only_the_configured_backend_process_and_socket_are_accepted() {
        use std::os::unix::fs::symlink;

        use tokio::net::UnixListener;

        let directory = super::super::test_support::socket_directory();
        let path = directory.path().join("backend.sock");
        let listener = UnixListener::bind(&path).expect("bind");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).expect("mode");
        let owner = fs::metadata(&path).expect("socket metadata");
        let (uid, gid) = (owner.uid(), owner.gid());
        let accepted = async { listener.accept().await.expect("accept") };
        let (connected, _peer) = tokio::join!(connect(&path, uid, gid), accepted);
        connected.expect("configured backend");

        assert!(connect(&path, uid + 1, gid).await.is_err());
        assert!(connect(&path, uid, gid + 1).await.is_err());
        let link = directory.path().join("link.sock");
        symlink(&path, &link).expect("symlink");
        assert!(connect(&link, uid, gid).await.is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).expect("mode");
        assert!(connect(&path, uid, gid).await.is_err());
        let file = directory.path().join("file");
        fs::write(&file, b"").expect("regular file");
        assert!(connect(&file, uid, gid).await.is_err());
    }
}
