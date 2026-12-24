//! SoraNet relay library shared by the daemon and supporting tooling.
#![allow(unexpected_cfgs)]
pub mod capability;
pub mod circuit;
pub mod compliance;
pub mod config;
pub mod congestion;
pub mod constant_rate;
pub mod directory;
pub mod dos;
pub mod error;
pub mod exit;
pub mod guard;
pub mod incentive_log;
pub mod incentives;
pub mod metrics;
pub mod popctl;
pub mod privacy;
#[cfg(feature = "runtime")]
pub mod private_read;
#[cfg(feature = "runtime")]
pub mod runtime;
mod store_clock;
pub mod token_tool;
#[cfg(feature = "runtime")]
mod udp_socket;
pub mod vpn;
pub mod vpn_adapter;
pub mod vpn_settlement;
/// The unit that every per-client limit counts: an IPv4 address or an IPv6 /64 network.
///
/// An IPv6 host usually controls a complete /64 network. A limit for each address would let one
/// host take the share of any number of clients.
pub(crate) fn client_network(peer: std::net::IpAddr) -> std::net::IpAddr {
    match peer.to_canonical() {
        std::net::IpAddr::V6(address) => {
            std::net::Ipv6Addr::from_bits(address.to_bits() & (u128::MAX << 64)).into()
        }
        address => address,
    }
}
pub(crate) fn checked_ed25519_verifying_key_from_bytes(
    public_key: &[u8; ed25519_dalek::PUBLIC_KEY_LENGTH],
) -> Result<ed25519_dalek::VerifyingKey, String> {
    if public_key.iter().all(|byte| *byte == 0) {
        return Err("public key material must not be all zero".to_string());
    }
    let parsed =
        iroha_crypto::ed25519_parse_public_key(public_key).map_err(|err| err.to_string())?;
    let verifying_key = ed25519_dalek::VerifyingKey::from_bytes(parsed.as_bytes())
        .map_err(|err| err.to_string())?;
    if verifying_key.is_weak() {
        return Err("public key is small-order (weak); rejected".to_string());
    }
    Ok(verifying_key)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_an_ipv4_address_or_an_ipv6_network() {
        let network = |peer: &str| client_network(peer.parse().expect("address")).to_string();
        assert_eq!(network("192.0.2.1"), "192.0.2.1");
        assert_eq!(network("::ffff:192.0.2.1"), "192.0.2.1");
        assert_eq!(network("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::");
        assert_eq!(network("2001:db8:1:2::"), "2001:db8:1:2::");
        assert_ne!(network("2001:db8:1:3::1"), network("2001:db8:1:2::1"));
    }

    #[cfg(not(windows))]
    pub(super) type PrivateTestDir = tempfile::TempDir;

    /// Create an owner-private directory for fixtures whose readers verify ancestor custody.
    #[cfg(not(windows))]
    pub(super) fn private_test_tempdir_in(base: std::path::PathBuf) -> PrivateTestDir {
        let mut builder = tempfile::Builder::new();
        builder.prefix("soranet-relay-test-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        builder
            .tempdir_in(base)
            .expect("create private test directory")
    }

    #[cfg(windows)]
    pub(super) struct PrivateTestDir {
        _root: tempfile::TempDir,
        path: std::path::PathBuf,
    }

    #[cfg(windows)]
    impl PrivateTestDir {
        pub(super) fn path(&self) -> &std::path::Path {
            &self.path
        }
    }

    #[cfg(windows)]
    pub(super) fn private_test_tempdir_in(base: std::path::PathBuf) -> PrivateTestDir {
        let root = tempfile::Builder::new()
            .prefix("soranet-relay-test-")
            .tempdir_in(base)
            .expect("create test directory");
        // The random parent owns cleanup. The fixture itself needs a protected DACL.
        let path = root.path().join("private");
        iroha_fs::PrivateDirectory::open_or_create(&path).expect("create private test directory");
        PrivateTestDir { _root: root, path }
    }

    #[cfg(windows)]
    pub(super) fn private_test_tempfile_in(base: &std::path::Path) -> tempfile::NamedTempFile {
        tempfile::Builder::new()
            .prefix("soranet-relay-test-")
            .make_in(base, |path| {
                // Secure readers refuse outstanding writers, including a writable NamedTempFile.
                drop(iroha_fs::RetainedFile::create_new_private(path)?);
                std::fs::File::open(path)
            })
            .expect("create private test file")
    }

    #[cfg(windows)]
    pub(super) fn private_test_tempfile() -> tempfile::NamedTempFile {
        private_test_tempfile_in(&std::env::temp_dir())
    }

    #[cfg(windows)]
    #[test]
    fn private_fixtures_reopen_with_protected_custody() {
        let directory = private_test_tempdir_in(std::env::temp_dir());
        let owner = iroha_fs::PrivateDirectory::open(directory.path()).expect("private directory");
        for file in [
            private_test_tempfile(),
            private_test_tempfile_in(directory.path()),
        ] {
            std::fs::write(file.path(), b"fixture").expect("write test file");
            iroha_fs::RetainedFile::open_private(file.path()).expect("private file");
        }
        owner.revalidate().expect("unchanged directory");
    }

    const SMALL_ORDER_ED25519_POINT: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_IDENTITY: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    const NONCANONICAL_NON_SMALL_ORDER_ED25519_POINT: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
        0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    #[test]
    fn checked_ed25519_verifying_key_rejects_inert_weak_or_noncanonical_material() {
        let all_zero = checked_ed25519_verifying_key_from_bytes(&[0; 32])
            .expect_err("all-zero Ed25519 key must be rejected");
        assert!(
            all_zero.contains("all zero"),
            "unexpected error: {all_zero}"
        );
        let weak = checked_ed25519_verifying_key_from_bytes(&SMALL_ORDER_ED25519_POINT)
            .expect_err("small-order Ed25519 key must be rejected");
        assert!(weak.contains("small-order"), "unexpected error: {weak}");
        let noncanonical = checked_ed25519_verifying_key_from_bytes(&NONCANONICAL_ED25519_IDENTITY)
            .expect_err("noncanonical Ed25519 key must be rejected");
        assert!(
            noncanonical.contains("non-canonical"),
            "unexpected error: {noncanonical}"
        );
        let noncanonical =
            checked_ed25519_verifying_key_from_bytes(&NONCANONICAL_NON_SMALL_ORDER_ED25519_POINT)
                .expect_err("noncanonical non-small-order Ed25519 key must be rejected");
        assert!(
            noncanonical.contains("non-canonical"),
            "unexpected error: {noncanonical}"
        );
    }
}
