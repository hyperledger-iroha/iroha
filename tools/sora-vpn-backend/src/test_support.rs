//! Shared fixtures for the unit tests.
use crate::wire::VpnBackendBootstrap;
use iroha_data_model::soranet::vpn_packet::VpnClientAddressesV1;
use std::net::{Ipv4Addr, Ipv6Addr};

/// Tests on the real host hold this. They use the same chains and the same client address, and a
/// command that one of them starts has a copy of every open descriptor until it runs.
#[cfg(target_os = "linux")]
pub(crate) static REAL_HOST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Bytes that the backend shares with the relay and the client.
pub(crate) fn wire(name: &str) -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/soranet_vpn/wire_v1.txt"
    );
    let vectors = std::fs::read_to_string(path).expect("wire vectors");
    let value = vectors
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = "))
        .unwrap_or_else(|| panic!("no wire vector {name}"));
    hex::decode(value).expect("hexadecimal wire vector")
}
pub(crate) fn client_addresses() -> VpnClientAddressesV1 {
    VpnClientAddressesV1 {
        ipv4: Ipv4Addr::new(10, 208, 0, 2),
        ipv6: "fd53:7261:6574::2".parse().expect("canonical client IPv6"),
    }
}
pub(crate) fn ipv4_packet(source: Ipv4Addr, destination: Ipv4Addr) -> Vec<u8> {
    let mut packet = vec![0u8; 24];
    packet[0] = 0x45;
    let packet_len = u16::try_from(packet.len()).expect("test IPv4 packet length");
    packet[2..4].copy_from_slice(&packet_len.to_be_bytes());
    packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
    packet[8] = 64;
    packet[9] = 17;
    packet[12..16].copy_from_slice(&source.octets());
    packet[16..20].copy_from_slice(&destination.octets());
    packet[20..].copy_from_slice(b"test");
    set_ipv4_checksum(&mut packet);
    packet
}
pub(crate) fn set_ipv4_checksum(packet: &mut [u8]) {
    packet[10..12].fill(0);
    let mut sum = 0u32;
    for word in packet[..20].as_chunks::<2>().0 {
        sum += u32::from(u16::from_be_bytes([word[0], word[1]]));
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    packet[10..12].copy_from_slice(&(!(sum as u16)).to_be_bytes());
}
pub(crate) fn ipv6_packet(source: Ipv6Addr, destination: Ipv6Addr) -> Vec<u8> {
    let mut packet = vec![0u8; 44];
    packet[0] = 0x60;
    packet[4..6].copy_from_slice(&4u16.to_be_bytes());
    packet[6] = 17;
    packet[7] = 64;
    packet[8..24].copy_from_slice(&source.octets());
    packet[24..40].copy_from_slice(&destination.octets());
    packet[40..].copy_from_slice(b"test");
    packet
}

/// Canonical bootstrap whose addresses match [`client_addresses`]'s families.
pub(crate) fn bootstrap() -> VpnBackendBootstrap {
    VpnBackendBootstrap {
        session_id_hex: "aabbccddaabbccddaabbccddaabbccdd".to_owned(),
        server_tunnel_addresses: vec![
            "10.10.0.1/30".to_owned(),
            "fd53:7261:6574::1/126".to_owned(),
        ],
        client_ipv4_address: [10, 10, 0, 2],
        client_ipv6_address: "fd53:7261:6574::2"
            .parse::<Ipv6Addr>()
            .expect("client IPv6")
            .octets(),
        session_routes: vec!["10.10.0.0/30".to_owned(), "fd53:7261:6574::/126".to_owned()],
        mtu_bytes: 1280,
    }
}

#[cfg(unix)]
pub(crate) use directory::{TestDirectory, write_secret};
#[cfg(unix)]
pub(crate) use relay::{authenticator, frame, sign};
/// The relay's side of the bootstrap.
#[cfg(unix)]
mod relay {
    use super::*;
    use crate::{
        admission::BootstrapAuthenticator,
        wire::{
            VPN_BACKEND_BOOTSTRAP_MAGIC, VpnBackendBootstrapEnvelope, vpn_backend_bootstrap_mac,
        },
    };
    use norito::codec::Encode as _;

    pub(crate) const SECRET_BYTE: u8 = 0xA5;

    pub(crate) fn authenticator() -> (TestDirectory, BootstrapAuthenticator) {
        let (directory, secret) = write_secret(SECRET_BYTE);
        let authenticator = BootstrapAuthenticator::open(&secret, &directory.path().join("replay"))
            .expect("open authenticator");
        (directory, authenticator)
    }
    pub(crate) fn sign(
        bootstrap: VpnBackendBootstrap,
        timestamp_ms: u64,
        nonce: [u8; 16],
    ) -> VpnBackendBootstrapEnvelope {
        let mac = vpn_backend_bootstrap_mac(&[SECRET_BYTE; 32], &bootstrap, timestamp_ms, &nonce);
        VpnBackendBootstrapEnvelope {
            bootstrap,
            timestamp_ms,
            nonce,
            mac,
        }
    }
    pub(crate) fn frame(envelope: &VpnBackendBootstrapEnvelope) -> Vec<u8> {
        let payload = envelope.encode();
        let length = u16::try_from(payload.len()).expect("frame length");
        [
            VPN_BACKEND_BOOTSTRAP_MAGIC.as_slice(),
            &length.to_be_bytes(),
            &payload,
        ]
        .concat()
    }
}
#[cfg(unix)]
mod directory {
    use std::{
        fs,
        os::unix::fs::PermissionsExt as _,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static TEST_DIRECTORY_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    pub(crate) struct TestDirectory(PathBuf);
    impl TestDirectory {
        pub(crate) fn new(label: &str) -> Self {
            Self::new_in(std::env::current_dir().expect("current directory"), label)
        }
        /// A directory for a Unix socket endpoint. A socket path must fit `sockaddr_un`
        /// (104 bytes on macOS), which a deep checkout's current directory can exceed, so
        /// the endpoint lives under the canonical system temporary directory instead.
        pub(crate) fn for_socket(label: &str) -> Self {
            Self::new_in(
                fs::canonicalize(std::env::temp_dir()).expect("canonical temporary directory"),
                label,
            )
        }
        fn new_in(base: PathBuf, label: &str) -> Self {
            let sequence = TEST_DIRECTORY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!(
                ".sora-vpn-backend-{label}-{}-{sequence}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("create test directory");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .expect("protect test directory");
            Self(path)
        }
        pub(crate) fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    pub(crate) fn write_secret(byte: u8) -> (TestDirectory, PathBuf) {
        let directory = TestDirectory::new("secret");
        let path = directory.path().join("bootstrap.hex");
        fs::write(&path, hex::encode([byte; 32])).expect("write test secret");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("protect test secret");
        (directory, path)
    }
}
