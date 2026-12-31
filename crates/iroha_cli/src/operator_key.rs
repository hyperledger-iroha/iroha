//! Secure runtime loading for explicitly selected CLI signing keys and other file-held secrets.
use eyre::{Result, WrapErr as _, bail, eyre};
use iroha_crypto::{ExposedPrivateKey, KeyPair, PrivateKey};
use std::path::Path;
use zeroize::Zeroizing;
const MAX_PRIVATE_KEY_FILE_BYTES: u64 = iroha_crypto::MAX_PRIVATE_KEY_FILE_BYTES as u64;

#[cfg(windows)]
mod windows;
/// Load one canonical operator private key from an owner-only runtime file.
///
/// The operator credential is intentionally unavailable through environment variables, client
/// TOML, or the account signer. On Unix the file is read by [`iroha_crypto::secret_file::read`],
/// the reader of every secret file a flag names: no `..` in the path and no link followed on the
/// way to the file (system-owned aliases such as `/var` on macOS excepted), every directory on
/// the path owned by root or the caller and writable by no other account (a root-owned sticky
/// directory such as `/tmp` excepted), and a singly linked regular file that the caller owns
/// with mode 0600 or 0400, which must not change during the bounded read. Windows uses the
/// shared retained private-file owner: local-disk ancestry, the original single-link file and
/// its protected current-user ACL remain admitted through the bounded read and canonical parse.
/// Neither implementation repairs input permissions.
pub fn load_operator_key_pair(path: &Path) -> Result<KeyPair> {
    load_private_key_file(path).wrap_err("invalid operator private-key file")
}

/// Load the dataspace owner from its explicit definition path, independently of the operator key.
pub fn load_owner_key_pair(path: &Path) -> Result<KeyPair> {
    let key = load_private_key_file(path).wrap_err("invalid dataspace owner private-key file")?;
    if key.public_key().algorithm() != iroha_crypto::Algorithm::Ed25519 {
        bail!("dataspace owner key must use Ed25519");
    }
    Ok(key)
}

/// Load the key that signs for an account from the file a signing-key flag names.
///
/// The file holds one canonical private key as text, optionally followed by one newline, and is
/// read under the custody rules of [`load_operator_key_pair`]. A secret named by a path never
/// appears in the argument vector, which every local account can read.
pub fn load_account_signing_key_pair(path: &Path) -> Result<KeyPair> {
    load_private_key_file(path).wrap_err("invalid account signing-key file")
}

/// Read a secret of exactly `N` bytes, written as hexadecimal text, from an owner-only file.
///
/// The file holds exactly `2 * N` hexadecimal digits of either case, optionally followed by one
/// newline: no prefix, no spaces and no other line ending. It is read under the custody rules of
/// [`load_operator_key_pair`]. The decoded bytes are wiped when the returned value is dropped.
pub fn load_hex_secret_file<const N: usize>(path: &Path) -> Result<Zeroizing<[u8; N]>> {
    load_private_file(path, parse_hex_secret::<N>)
}

/// Read secret UTF-8 text, such as a PKCS#8 PEM private key, from an owner-only file.
///
/// The file is read under the custody rules of [`load_operator_key_pair`]. The text is wiped when
/// the returned value is dropped.
pub fn load_secret_text_file(path: &Path) -> Result<Zeroizing<String>> {
    load_private_file(path, |bytes| {
        std::str::from_utf8(bytes)
            .map(|text| Zeroizing::new(text.to_owned()))
            .map_err(|_| eyre!("secret file must contain UTF-8 text"))
    })
}

fn load_private_key_file(path: &Path) -> Result<KeyPair> {
    load_private_file(path, parse_private_key)
}

/// Read one owner-only file and hand its bytes to `parse`.
///
/// Every secret this module reads from a path passes through here, so all of them share one
/// custody rule: the one [`load_operator_key_pair`] documents. On Unix this module holds no
/// file-reading code of its own: [`iroha_crypto::secret_file::read`] admits the path, the
/// directories on it and the file, bounds the read and returns bytes that are wiped once `parse`
/// has returned. An inherited descriptor names no path, so [`load_operator_key_pair_fd`] keeps
/// its own checks.
fn load_private_file<T>(path: &Path, parse: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    // TODO: Windows still reads through this module's own `windows::load`, a second
    // implementation of the custody that `iroha_crypto::secret_file` applies there through
    // `iroha_fs::read_private`. Moving it needs a Windows build and run in which that reader
    // (1) admits the file again after the bytes are parsed, as `windows::load` does, and
    // (2) passes the controls of `windows::tests`, two of which drive the read-observation
    // hook that only `windows::load_observed` has. Then call `secret_file::read` on every
    // platform and delete the `windows` module.
    //
    // The Windows loader relies on this check; on Unix the shared reader refuses a relative
    // path as well.
    if !path.is_absolute() {
        bail!("private-key file path must be absolute");
    }
    #[cfg(unix)]
    {
        let bytes = iroha_crypto::secret_file::read(path)?;
        parse(&bytes)
    }
    #[cfg(windows)]
    {
        windows::load(path, parse)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, parse);
        bail!(
            "private-key loading is unavailable on this platform because secure O_NOFOLLOW file opens are unsupported"
        )
    }
}

/// Load an operator key from one inherited read-only descriptor without reopening a path.
///
/// The descriptor remains owned by the caller. The loader retains a private CLOEXEC duplicate,
/// uses only positional reads, and validates exact mode 0600, ownership, link count, length and
/// metadata stability before parsing the same canonical key format as the file loader. The
/// original descriptor is marked CLOEXEC so subsequent child processes cannot inherit the key.
pub fn load_operator_key_pair_fd(fd: u32) -> Result<KeyPair> {
    if !(3..=65535).contains(&fd) {
        bail!("operator private-key fd must be an inherited descriptor in 3..=65535");
    }
    #[cfg(unix)]
    {
        let file = duplicate_operator_key_descriptor(fd)?;
        let access = rustix::fs::fcntl_getfl(&file)
            .map_err(|_| eyre!("failed to inspect operator private-key fd access mode"))?;
        if access & rustix::fs::OFlags::ACCMODE != rustix::fs::OFlags::RDONLY {
            bail!("operator private-key fd must be read-only");
        }
        let bytes = read_operator_key_descriptor(&file)?;
        parse_private_key(&bytes)
    }
    #[cfg(not(unix))]
    {
        bail!("operator private-key fd loading requires Unix descriptors")
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(
    unsafe_code,
    reason = "fcntl atomically validates and duplicates an untrusted inherited integer descriptor before constructing an owned File"
)]
fn duplicate_operator_key_descriptor(fd: u32) -> Result<std::fs::File> {
    use std::os::fd::FromRawFd as _;
    #[cfg(target_os = "linux")]
    const DUPFD_CLOEXEC: std::ffi::c_int = 1030;
    #[cfg(target_os = "macos")]
    const DUPFD_CLOEXEC: std::ffi::c_int = 67;
    unsafe extern "C" {
        fn fcntl(fd: std::ffi::c_int, command: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    let original = i32::try_from(fd).map_err(|_| eyre!("invalid operator private-key fd"))?;
    // SAFETY: F_DUPFD_CLOEXEC accepts an untrusted integer and atomically validates it. No
    // Rust descriptor borrow or ownership is constructed until the kernel returns a new fd.
    let copied = unsafe { fcntl(original, DUPFD_CLOEXEC, 3 as std::ffi::c_int) };
    if copied < 0 {
        bail!("failed to retain inherited operator private-key fd");
    }
    // SAFETY: the successful duplication created a unique owned CLOEXEC descriptor.
    let retained = unsafe { std::fs::File::from_raw_fd(copied) };
    // SAFETY: F_GETFD=1, F_SETFD=2 and FD_CLOEXEC=1 are native Linux/Darwin constants.
    // These integer-only calls let the kernel reject concurrent closure without a Rust borrow.
    // They change no file-status flags, file bytes, or shared cursor.
    let protected = unsafe {
        let flags = fcntl(original, 1);
        flags >= 0 && fcntl(original, 2, flags | 1) == 0
    };
    if !protected {
        bail!("failed to protect inherited operator private-key fd lifetime");
    }
    Ok(retained)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn duplicate_operator_key_descriptor(_: u32) -> Result<std::fs::File> {
    bail!("operator private-key fd loading requires a supported atomic descriptor ABI")
}

#[cfg(unix)]
fn read_operator_key_descriptor(file: &std::fs::File) -> Result<Zeroizing<Vec<u8>>> {
    use std::os::unix::fs::FileExt as _;
    read_operator_key_descriptor_with(file, |bytes, offset| file.read_at(bytes, offset))
}

#[cfg(unix)]
fn read_operator_key_descriptor_with(
    file: &std::fs::File,
    mut read_at: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
) -> Result<Zeroizing<Vec<u8>>> {
    let before = file
        .metadata()
        .map_err(|_| eyre!("failed to inspect operator private-key fd"))?;
    validate_private_key_metadata(&before)?;
    let capacity = usize::try_from(before.len())
        .map_err(|_| eyre!("operator private-key fd length exceeds host width"))?;
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| eyre!("operator private-key fd allocation failed"))?;
    bytes.resize(capacity, 0);
    let mut offset = 0;
    while offset < capacity {
        match read_at(&mut bytes[offset..], offset as u64) {
            Ok(0) => bail!("operator private-key fd changed during bounded read"),
            Ok(count) if count <= capacity - offset => offset += count,
            Ok(_) => bail!("invalid operator private-key fd read length"),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => bail!("failed to read operator private-key fd"),
        }
    }
    // Probe the exact observed boundary before the final metadata snapshot. This catches growth
    // without truncating input, changing the shared cursor, or leaving a probe byte unzeroized.
    let mut boundary = Zeroizing::new([0_u8; 1]);
    loop {
        match read_at(&mut boundary[..], before.len()) {
            Ok(0) => break,
            Ok(_) => bail!("operator private-key fd changed during bounded read"),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => bail!("failed to verify operator private-key fd boundary"),
        }
    }
    let after = file
        .metadata()
        .map_err(|_| eyre!("failed to re-inspect operator private-key fd"))?;
    validate_private_key_metadata(&after)?;
    if !private_key_metadata_unchanged(&before, &after) {
        bail!("operator private-key fd changed during bounded read");
    }
    Ok(bytes)
}

#[cfg(unix)]
fn validate_private_key_metadata(metadata: &std::fs::Metadata) -> Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.nlink() != 1
        || metadata.len() == 0
        || metadata.len() > MAX_PRIVATE_KEY_FILE_BYTES
    {
        bail!("private-key file must be a non-empty, bounded, singly linked regular file");
    }
    if metadata.permissions().mode() & 0o7777 != 0o600 {
        bail!("private-key file must have exact mode 0600");
    }
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        bail!("private-key file must be owned by the current user");
    }
    Ok(())
}
#[cfg(unix)]
fn private_key_metadata_unchanged(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.uid() == after.uid()
        && before.mode() == after.mode()
        && before.nlink() == 1
        && after.nlink() == 1
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
}

/// Parse native-only held bytes with the same canonical checks as the file and FD loaders.
fn parse_private_key(bytes: &[u8]) -> Result<KeyPair> {
    let encoded = std::str::from_utf8(bytes)
        .map_err(|_| eyre!("private-key file must contain one canonical ASCII key"))?;
    let encoded = encoded.strip_suffix('\n').unwrap_or(encoded);
    if encoded.is_empty()
        || !encoded.is_ascii()
        || encoded.bytes().any(|byte| matches!(byte, b'\r' | b'\n'))
    {
        bail!("private-key file must contain one canonical ASCII key");
    }
    let private_key = encoded
        .parse::<PrivateKey>()
        .map_err(|_| eyre!("private-key file does not contain a canonical private key"))?;
    let canonical = Zeroizing::new(
        ExposedPrivateKey(private_key.clone())
            .try_to_multihash_string()
            .map_err(|_| eyre!("private-key canonical encoding failed"))?,
    );
    if canonical.as_str() != encoded {
        bail!("private-key file does not contain a canonical private key");
    }
    KeyPair::from_private_key(private_key)
        .map_err(|_| eyre!("private-key file contains an invalid signing key"))
}

/// Decode exactly `2 * N` hexadecimal digits, optionally followed by one newline.
///
/// The error names neither a digit nor its position, because both describe the secret.
fn parse_hex_secret<const N: usize>(bytes: &[u8]) -> Result<Zeroizing<[u8; N]>> {
    let digits = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let mut secret = Zeroizing::new([0_u8; N]);
    hex::decode_to_slice(digits, &mut secret[..]).map_err(|_| {
        eyre!(
            "secret file must contain exactly {} hexadecimal digits",
            N * 2
        )
    })?;
    Ok(secret)
}

/// A new temporary directory and its resolved path, which no link crosses: the Windows reader
/// refuses a file it reaches through a reparse point. On Unix only its owner can enter or write
/// the directory, whatever the process umask is: the reader refuses a file below a directory
/// that another account can write.
#[cfg(test)]
pub(crate) fn private_test_directory() -> (tempfile::TempDir, std::path::PathBuf) {
    let temporary = tempfile::tempdir().expect("private fixture directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(0o700))
            .expect("restrict private fixture directory");
    }
    let path = temporary
        .path()
        .canonicalize()
        .expect("resolved private fixture directory");
    (temporary, path)
}

/// Create `path` holding `bytes` with the custody the private-file readers admit.
#[cfg(test)]
pub(crate) fn write_private_test_file(path: &Path, bytes: &[u8]) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(path, bytes).expect("write private fixture");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("set owner-only fixture permissions");
    }
    #[cfg(windows)]
    {
        use std::io::Write as _;
        let mut writer =
            iroha_fs::RetainedFile::create_new_private(path).expect("create private fixture");
        writer
            .file_mut()
            .write_all(bytes)
            .expect("write private fixture");
        writer.file().sync_all().expect("sync private fixture");
        writer.revalidate().expect("private fixture custody");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
    #[cfg(unix)]
    use std::{fs, path::Path};
    #[cfg(unix)]
    fn write_private_key(path: &Path, contents: &[u8]) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::write(path, contents).expect("write operator key fixture");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("set exact operator key permissions");
    }
    #[cfg(unix)]
    #[test]
    fn loads_one_absolute_owner_only_operator_key() {
        let (_guard, directory) = private_test_directory();
        let path = directory.join("operator.key");
        let expected = KeyPair::try_from_seed(vec![0xA7; 32], Algorithm::Ed25519)
            .expect("checked operator key fixture");
        let encoded = ExposedPrivateKey(expected.private_key().clone()).to_string();
        write_private_key(&path, format!("{encoded}\n").as_bytes());
        let actual = load_operator_key_pair(&path).expect("load secure operator key");
        assert_eq!(actual.public_key(), expected.public_key());
    }
    #[cfg(unix)]
    #[test]
    fn loads_explicit_ed25519_owner_without_operator_fallback() {
        let (_guard, directory) = private_test_directory();
        let owner = directory.join("owner.key");
        let expected = KeyPair::try_from_seed(vec![0xB3; 32], Algorithm::Ed25519).unwrap();
        write_private_key(
            &owner,
            ExposedPrivateKey(expected.private_key().clone())
                .to_string()
                .as_bytes(),
        );
        assert_eq!(
            load_owner_key_pair(&owner).unwrap().public_key(),
            expected.public_key()
        );
        assert!(load_owner_key_pair(&directory.join("missing.key")).is_err());
        let other = KeyPair::try_from_seed(vec![0xB4; 32], Algorithm::Secp256k1).unwrap();
        write_private_key(
            &owner,
            ExposedPrivateKey(other.private_key().clone())
                .to_string()
                .as_bytes(),
        );
        assert!(
            load_owner_key_pair(&owner)
                .unwrap_err()
                .to_string()
                .contains("Ed25519")
        );
    }
    #[cfg(unix)]
    #[test]
    fn rejects_indirect_or_non_owner_only_operator_key_files() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let (_guard, directory) = private_test_directory();
        let source = directory.join("source.key");
        let link = directory.join("link.key");
        let hard_link = directory.join("hard-link.key");
        let key = KeyPair::try_from_seed(vec![0xB7; 32], Algorithm::Ed25519)
            .expect("checked operator key fixture");
        let encoded = ExposedPrivateKey(key.private_key().clone()).to_string();
        write_private_key(&source, encoded.as_bytes());
        load_operator_key_pair(&source).expect("the owner-only original loads");
        symlink(&source, &link).expect("create operator key symlink");
        assert!(load_operator_key_pair(&link).is_err());
        fs::hard_link(&source, &hard_link).expect("create operator key hard link");
        let error = load_operator_key_pair(&source).expect_err("a second link is refused");
        assert!(format!("{error:#}").contains("exactly one link"));
        fs::remove_file(&hard_link).expect("remove operator key hard link");
        load_operator_key_pair(&source).expect("the single link loads again");
        fs::set_permissions(&source, fs::Permissions::from_mode(0o640))
            .expect("loosen operator key permissions");
        assert!(load_operator_key_pair(&source).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_relative_oversized_and_secret_echoing_operator_key_inputs() {
        assert!(load_operator_key_pair(Path::new("operator.key")).is_err());
        let (_guard, directory) = private_test_directory();
        let oversized = directory.join("oversized.key");
        write_private_key(
            &oversized,
            &vec![b'A'; usize::try_from(MAX_PRIVATE_KEY_FILE_BYTES).unwrap() + 1],
        );
        assert!(load_operator_key_pair(&oversized).is_err());
        let invalid = directory.join("invalid.key");
        let sensitive = "SENSITIVE_OPERATOR_PRIVATE_KEY_MUST_NOT_APPEAR";
        write_private_key(&invalid, sensitive.as_bytes());
        let error = load_operator_key_pair(&invalid).expect_err("invalid operator key must fail");
        assert!(!format!("{error:#}").contains(sensitive));
    }

    #[cfg(unix)]
    #[test]
    fn unix_operator_file_requires_owner_only_mode_and_canonical_parser_policy() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_guard, directory) = private_test_directory();
        let path = directory.join("operator.key");
        let expected = KeyPair::try_from_seed(vec![0xE7; 32], Algorithm::Ed25519).unwrap();
        let encoded = ExposedPrivateKey(expected.private_key().clone()).to_string();
        write_private_key(&path, encoded.as_bytes());
        for mode in [0o640, 0o1600] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            let error = load_operator_key_pair(&path).expect_err("owner-only mode required");
            assert!(format!("{error:#}").contains("mode 0400 or 0600"));
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
                mode
            );
        }
        // A file that its owner can only read is owner-only custody as well. The loop ends on
        // 0600, the mode the rewrites below need.
        for mode in [0o400, 0o600] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                load_operator_key_pair(&path).unwrap().public_key(),
                expected.public_key()
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
                mode
            );
        }
        for body in [
            encoded.as_bytes().to_vec(),
            format!("{encoded}\n").into_bytes(),
        ] {
            write_private_key(&path, &body);
            assert_eq!(
                load_operator_key_pair(&path).unwrap().public_key(),
                expected.public_key()
            );
            assert!(
                fs::read(&path).unwrap() == body,
                "file bytes must remain unchanged"
            );
        }
        for body in [
            Vec::new(),
            vec![b'A'; usize::try_from(MAX_PRIVATE_KEY_FILE_BYTES).unwrap() + 1],
            vec![b'A'; usize::try_from(MAX_PRIVATE_KEY_FILE_BYTES).unwrap()],
            format!(" {encoded}").into_bytes(),
            format!("{encoded}\r\n").into_bytes(),
            format!("{encoded}\n\n").into_bytes(),
            vec![0xff],
        ] {
            write_private_key(&path, &body);
            let error = load_operator_key_pair(&path).expect_err("invalid file must refuse");
            assert!(!format!("{error:#}").contains(&encoded));
            assert!(
                fs::read(&path).unwrap() == body,
                "refusal must not alter bytes"
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
                0o600
            );
        }
    }

    #[test]
    fn hex_secret_parser_accepts_only_the_exact_digit_count() {
        let expected = [0xA5_u8, 0x5A, 0x00, 0xFF];
        for text in ["a55a00ff", "A55A00FF", "a55A00fF\n"] {
            let secret = parse_hex_secret::<4>(text.as_bytes()).expect("exact hex secret");
            assert_eq!(*secret, expected);
        }
        for text in [
            "",
            "\n",
            "a55a00",
            "a55a00ff00",
            "a55a00f",
            "a55a00fg",
            "0xa55a00",
            "0xa55a00ff",
            " a55a00ff",
            "a55a00ff ",
            "a55a00ff\r\n",
            "a55a00ff\n\n",
        ] {
            let error = parse_hex_secret::<4>(text.as_bytes()).expect_err("inexact hex secret");
            let report = format!("{error:#}");
            assert!(report.contains("exactly 8 hexadecimal digits"), "{report}");
            assert!(!report.contains("a55a"), "{report}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn account_signing_key_file_shares_the_operator_custody_rules() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let (_guard, directory) = private_test_directory();
        let path = directory.join("signer.key");
        let link = directory.join("signer-link.key");
        let expected = KeyPair::try_from_seed(vec![0xA9; 32], Algorithm::Ed25519)
            .expect("checked signing key fixture");
        let encoded = ExposedPrivateKey(expected.private_key().clone()).to_string();
        write_private_key(&path, format!("{encoded}\n").as_bytes());
        let actual = load_account_signing_key_pair(&path).expect("load owner-only signing key");
        assert_eq!(actual.private_key(), expected.private_key());
        symlink(&path, &link).expect("create signing key symlink");
        assert!(load_account_signing_key_pair(&link).is_err());
        assert!(load_account_signing_key_pair(Path::new("signer.key")).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))
            .expect("loosen signing key permissions");
        let error =
            load_account_signing_key_pair(&path).expect_err("a readable key file is refused");
        let report = format!("{error:#}");
        assert!(report.contains("mode 0400 or 0600"), "{report}");
        assert!(!report.contains(&encoded));
    }

    #[cfg(unix)]
    #[test]
    fn hex_secret_file_requires_owner_only_custody_and_exact_length() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let (_guard, directory) = private_test_directory();
        let path = directory.join("secret.hex");
        let link = directory.join("secret-link.hex");
        let digits = "00112233445566778899AABBCCDDEEFF";
        let expected: [u8; 16] = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
            0xEE, 0xFF,
        ];
        for body in [digits.to_owned(), format!("{}\n", digits.to_lowercase())] {
            write_private_key(&path, body.as_bytes());
            let secret = load_hex_secret_file::<16>(&path).expect("exact hex secret file");
            assert_eq!(*secret, expected);
        }
        assert!(
            load_hex_secret_file::<32>(&path).is_err(),
            "a 16-byte secret is not a 32-byte secret"
        );
        for body in [
            format!("{digits}00"),
            digits[2..].to_owned(),
            digits.replace('F', "G"),
            format!("0x{digits}"),
            format!("{digits}\r\n"),
        ] {
            write_private_key(&path, body.as_bytes());
            let error = load_hex_secret_file::<16>(&path).expect_err("inexact hex secret file");
            let report = format!("{error:#}");
            assert!(report.contains("exactly 32 hexadecimal digits"), "{report}");
            assert!(!report.contains("8899AABB"), "{report}");
        }
        write_private_key(&path, digits.as_bytes());
        symlink(&path, &link).expect("create hex secret symlink");
        assert!(load_hex_secret_file::<16>(&link).is_err());
        assert!(load_hex_secret_file::<16>(Path::new("secret.hex")).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))
            .expect("loosen hex secret permissions");
        let error =
            load_hex_secret_file::<16>(&path).expect_err("a readable secret file is refused");
        assert!(format!("{error:#}").contains("mode 0400 or 0600"));
    }

    #[cfg(unix)]
    #[test]
    fn secret_text_file_requires_owner_only_custody_and_utf8() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_guard, directory) = private_test_directory();
        let path = directory.join("secret.pem");
        let text = "-----BEGIN PRIVATE KEY-----\nfixture\n-----END PRIVATE KEY-----\n";
        write_private_key(&path, text.as_bytes());
        let loaded = load_secret_text_file(&path).expect("owner-only secret text");
        assert_eq!(loaded.as_str(), text);
        write_private_key(&path, &[0xff]);
        assert!(load_secret_text_file(&path).is_err());
        write_private_key(&path, text.as_bytes());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))
            .expect("loosen secret text permissions");
        let error = load_secret_text_file(&path).expect_err("a readable secret file is refused");
        assert!(format!("{error:#}").contains("mode 0400 or 0600"));
    }

    #[cfg(unix)]
    #[test]
    fn key_file_below_a_shared_directory_or_behind_parent_traversal_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_guard, directory) = private_test_directory();
        let path = directory.join("operator.key");
        let expected = KeyPair::try_from_seed(vec![0xF1; 32], Algorithm::Ed25519)
            .expect("checked operator key fixture");
        let encoded = ExposedPrivateKey(expected.private_key().clone()).to_string();
        write_private_key(&path, encoded.as_bytes());
        load_operator_key_pair(&path).expect("the key loads below an owner-only directory");
        for shared in [0o770, 0o707, 0o777] {
            fs::set_permissions(&directory, fs::Permissions::from_mode(shared))
                .expect("share the key directory");
            let error = load_operator_key_pair(&path)
                .expect_err("a directory that another account can write is refused");
            let report = format!("{error:#}");
            assert!(
                report.contains("writable by other users"),
                "directory mode {shared:o}: {report}"
            );
            assert!(!report.contains(&encoded));
        }
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("restrict the key directory");
        assert_eq!(
            load_operator_key_pair(&path)
                .expect("the key loads below the owner-only directory again")
                .public_key(),
            expected.public_key()
        );
        fs::create_dir(directory.join("nested")).expect("create a nested directory");
        let traversal = directory.join("nested").join("..").join("operator.key");
        let error = load_operator_key_pair(&traversal).expect_err("a path through `..` is refused");
        assert!(format!("{error:#}").contains("parent traversal"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn loads_borrowed_operator_fd_positionally_without_reopening_its_path() {
        use std::{io::Seek as _, os::fd::AsRawFd as _};
        let directory = tempfile::tempdir().expect("operator fd directory");
        let path = directory.path().join("operator.key");
        let moved = directory.path().join("retained.key");
        let expected = KeyPair::try_from_seed(vec![0xC7; 32], Algorithm::Ed25519)
            .expect("checked operator fd fixture");
        let encoded = format!("{}\n", ExposedPrivateKey(expected.private_key().clone()));
        write_private_key(&path, encoded.as_bytes());
        let mut file = fs::File::open(&path).expect("open inherited operator fd");
        file.seek(std::io::SeekFrom::Start(7))
            .expect("set caller cursor");
        fs::rename(&path, &moved).expect("rename the borrowed source");
        write_private_key(&path, b"replacement-must-not-be-opened");
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty())
            .expect("model explicitly inherited descriptor");
        let before = file.metadata().expect("original fd metadata");
        let flags = rustix::fs::fcntl_getfl(&file).expect("original access mode");
        let fd = u32::try_from(file.as_raw_fd()).expect("positive fixture fd");
        let actual = load_operator_key_pair_fd(fd).expect("load borrowed operator key");
        assert_eq!(actual.public_key(), expected.public_key());
        assert_eq!(file.stream_position().expect("caller fd still open"), 7);
        assert_eq!(rustix::fs::fcntl_getfl(&file).unwrap(), flags);
        assert!(private_key_metadata_unchanged(
            &before,
            &file.metadata().unwrap()
        ));
        assert_eq!(fs::read(&moved).unwrap(), encoded.as_bytes());
        assert_eq!(fs::read(&path).unwrap(), b"replacement-must-not-be-opened");
        assert!(
            rustix::io::fcntl_getfd(&file)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );
    }

    #[test]
    fn rejects_operator_fd_numbers_outside_the_inherited_range() {
        for fd in [0, 1, 2, 65536, u32::MAX] {
            let error = load_operator_key_pair_fd(fd).expect_err("invalid inherited fd");
            assert!(format!("{error:#}").contains("3..=65535"));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rejects_non_readonly_nonregular_linked_and_non_owner_only_operator_fds() {
        use std::os::{fd::AsRawFd as _, unix::fs::PermissionsExt as _};
        let directory = tempfile::tempdir().expect("operator fd custody directory");
        let path = directory.path().join("operator.key");
        let link = directory.path().join("linked.key");
        write_private_key(&path, b"secret-fixture-not-a-key");
        for readable in [false, true] {
            let file = fs::OpenOptions::new()
                .read(readable)
                .write(true)
                .open(&path)
                .unwrap();
            let error = load_operator_key_pair_fd(u32::try_from(file.as_raw_fd()).unwrap())
                .expect_err("writable fd must fail");
            assert!(format!("{error:#}").contains("read-only"));
        }
        let file = fs::File::open(&path).unwrap();
        let fd = u32::try_from(file.as_raw_fd()).unwrap();
        fs::hard_link(&path, &link).unwrap();
        assert!(load_operator_key_pair_fd(fd).is_err());
        fs::remove_file(&link).unwrap();
        for mode in [0o400, 0o640, 0o1600] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            let error = load_operator_key_pair_fd(fd).expect_err("exact mode 0600 required");
            assert!(format!("{error:#}").contains("exact mode 0600"));
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let directory_fd = fs::File::open(directory.path()).unwrap();
        assert!(
            load_operator_key_pair_fd(u32::try_from(directory_fd.as_raw_fd()).unwrap()).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"secret-fixture-not-a-key");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rejects_empty_oversized_and_noncanonical_operator_fds_without_secret_echo() {
        use std::os::fd::AsRawFd as _;
        let directory = tempfile::tempdir().expect("operator fd parsing directory");
        let path = directory.path().join("operator.key");
        let key = KeyPair::try_from_seed(vec![0xD7; 32], Algorithm::Ed25519).unwrap();
        let encoded = ExposedPrivateKey(key.private_key().clone()).to_string();
        let secret = "FD_PRIVATE_KEY_MUST_NOT_APPEAR_IN_ERROR";
        for body in [
            Vec::new(),
            vec![
                b'A';
                usize::try_from(MAX_PRIVATE_KEY_FILE_BYTES)
                    .expect("test private-key bound fits usize")
                    + 1
            ],
            secret.as_bytes().to_vec(),
            format!(" {encoded}").into_bytes(),
            format!("{encoded}\r\n").into_bytes(),
            format!("{encoded}\n\n").into_bytes(),
            vec![0xff],
        ] {
            write_private_key(&path, &body);
            let file = fs::File::open(&path).unwrap();
            let error = load_operator_key_pair_fd(u32::try_from(file.as_raw_fd()).unwrap())
                .expect_err("noncanonical operator fd must fail");
            let report = format!("{error:#}");
            assert!(!report.contains(secret));
            assert!(!report.contains(&encoded));
            assert_eq!(fs::read(&path).unwrap(), body);
        }
    }

    #[cfg(unix)]
    #[test]
    fn positional_operator_read_rejects_mutation_before_final_metadata_check() {
        use std::os::unix::fs::{FileExt as _, PermissionsExt as _};
        let directory = tempfile::tempdir().expect("operator fd mutation directory");
        let path = directory.path().join("operator.key");
        let hard_link = directory.path().join("operator-linked.key");
        for mutation in [
            "grow",
            "truncate",
            "permissions",
            "hard_link",
            "same_length_rewrite",
        ] {
            write_private_key(&path, b"original-private-bytes");
            let file = fs::File::open(&path).unwrap();
            let before = file.metadata().unwrap();
            let mut changed = false;
            let result = read_operator_key_descriptor_with(&file, |buffer, offset| {
                let count = file.read_at(buffer, offset)?;
                if !changed {
                    changed = true;
                    match mutation {
                        "grow" => fs::write(&path, b"original-private-bytes-plus")?,
                        "truncate" => fs::write(&path, b"short")?,
                        "permissions" => {
                            fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?
                        }
                        "hard_link" => fs::hard_link(&path, &hard_link)?,
                        "same_length_rewrite" => {
                            fs::write(&path, b"replaced-private-bytes")?;
                            // Set a distinct mtime rather than relying on filesystem clock resolution.
                            fs::OpenOptions::new().write(true).open(&path)?.set_times(
                                fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH),
                            )?;
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(count)
            });
            assert!(result.is_err(), "must reject {mutation}");
            assert!(!private_key_metadata_unchanged(
                &before,
                &file.metadata().unwrap()
            ));
            if hard_link.exists() {
                fs::remove_file(&hard_link).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn positional_operator_read_handles_short_reads_and_redacts_io_errors() {
        use std::os::unix::fs::FileExt as _;
        let directory = tempfile::tempdir().expect("operator fd read directory");
        let path = directory.path().join("operator.key");
        let original = b"synthetic-private-file-bytes";
        write_private_key(&path, original);
        let file = fs::File::open(&path).unwrap();
        let bytes = read_operator_key_descriptor_with(&file, |buffer, offset| {
            let length = buffer.len().min(2);
            file.read_at(&mut buffer[..length], offset)
        })
        .expect("complete bounded positional short reads");
        assert_eq!(&bytes[..], original);
        let secret = "READ_ERROR_PRIVATE_VALUE_MUST_BE_REDACTED";
        let error =
            read_operator_key_descriptor_with(&file, |_, _| Err(std::io::Error::other(secret)))
                .expect_err("read error must fail");
        assert!(!format!("{error:#}").contains(secret));
        let error = read_operator_key_descriptor_with(&file, |_, _| Ok(0))
            .expect_err("premature EOF must fail");
        assert!(format!("{error:#}").contains("changed during bounded read"));
    }
}
