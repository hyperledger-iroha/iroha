//! Secrets that a command-line flag names by file path.
//!
//! Every local account can read the argument vector of a running process, and a shell saves it
//! in its history. A binary therefore takes a signing key, a key seed or a token only as the
//! path of a file and reads that file through this module, so that all of them apply one rule.
//!
//! The path must be absolute. The file is read by [`iroha_fs::read_private`]: no link is
//! followed on the way to it (system-owned aliases such as `/var` on macOS excepted), no
//! directory on the path may be writable by another account (a root-owned sticky directory
//! such as `/tmp` excepted), and the file itself must be a
//! regular file with exactly one link that only its owner, the calling user, can access (Unix
//! mode 0600 or 0400; on Windows a protected current-user ACL). The read is bounded by
//! [`MAX_PRIVATE_KEY_FILE_BYTES`], the file must not change while it is read, and the bytes are
//! wiped when the returned value is dropped. Nothing here creates a file or repairs its
//! permissions, and no error text contains a byte of the file.

use std::{io, path::Path};

use zeroize::Zeroizing;

use crate::{ExposedPrivateKey, MAX_PRIVATE_KEY_FILE_BYTES, PrivateKey};

/// Read the bytes of the secret file at `path`.
///
/// # Errors
///
/// Refuses a relative path, an empty file and every file that the module-level custody rule
/// excludes, and returns the native error when the file cannot be read.
pub fn read(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "secret file path must be absolute",
        ));
    }
    let bytes = iroha_fs::read_private(path, MAX_PRIVATE_KEY_FILE_BYTES)?;
    if bytes.is_empty() {
        return Err(malformed("secret file must not be empty"));
    }
    Ok(bytes)
}

/// Read a secret file that holds one line of text, without its final newline.
///
/// # Errors
///
/// Fails as [`read`] does, and when the file is not one non-empty line of UTF-8 text followed
/// by at most one `\n`.
pub fn read_line(path: &Path) -> io::Result<Zeroizing<String>> {
    let bytes = read(path)?;
    line(&bytes).map(|text| Zeroizing::new(text.to_owned()))
}

/// Read the private key that the secret file at `path` holds.
///
/// The file holds the canonical text of one private key, the text [`ExposedPrivateKey`]
/// prints, followed by at most one `\n`.
///
/// # Errors
///
/// Fails as [`read`] does, and when the file is not the canonical text of one private key.
pub fn read_private_key(path: &Path) -> io::Result<PrivateKey> {
    let bytes = read(path)?;
    parse_private_key(&bytes)
}

/// Read a secret of exactly `N` bytes that the file at `path` holds as hexadecimal text.
///
/// The file holds exactly `2 * N` hexadecimal digits of either case followed by at most one
/// `\n`: no prefix, no spaces and no other line ending.
///
/// # Errors
///
/// Fails as [`read`] does, and when the file is not exactly `2 * N` hexadecimal digits.
pub fn read_hex<const N: usize>(path: &Path) -> io::Result<Zeroizing<[u8; N]>> {
    let bytes = read(path)?;
    parse_hex(&bytes)
}

fn malformed(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// The one line that `bytes` hold, without the final newline.
fn line(bytes: &[u8]) -> io::Result<&str> {
    const REFUSAL: &str = "secret file must hold one line of UTF-8 text";
    let text = std::str::from_utf8(bytes).map_err(|_| malformed(REFUSAL))?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() || text.contains(['\r', '\n']) {
        return Err(malformed(REFUSAL));
    }
    Ok(text)
}

/// Parse the canonical text of one private key. A second spelling of the same key is refused,
/// so that a key file has exactly one valid content.
fn parse_private_key(bytes: &[u8]) -> io::Result<PrivateKey> {
    const REFUSAL: &str = "secret file must hold one canonical private key";
    let encoded = line(bytes).map_err(|_| malformed(REFUSAL))?;
    let private_key = encoded
        .parse::<PrivateKey>()
        .map_err(|_| malformed(REFUSAL))?;
    let canonical = Zeroizing::new(
        ExposedPrivateKey(private_key.clone())
            .try_to_multihash_string()
            .map_err(|_| malformed(REFUSAL))?,
    );
    if canonical.as_str() != encoded {
        return Err(malformed(REFUSAL));
    }
    Ok(private_key)
}

/// Decode exactly `2 * N` hexadecimal digits, optionally followed by one newline.
///
/// The error names neither a digit nor its position, because both describe the secret.
fn parse_hex<const N: usize>(bytes: &[u8]) -> io::Result<Zeroizing<[u8; N]>> {
    let digits = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let mut secret = Zeroizing::new([0_u8; N]);
    hex::decode_to_slice(digits, &mut secret[..]).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("secret file must hold exactly {} hexadecimal digits", N * 2),
        )
    })?;
    Ok(secret)
}

#[cfg(test)]
mod tests {
    use super::{line, parse_hex, parse_private_key};
    use crate::{Algorithm, ExposedPrivateKey, KeyPair};

    fn key_text(seed: u8) -> (KeyPair, String) {
        let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("checked Ed25519 fixture seed");
        let text = ExposedPrivateKey(key_pair.private_key().clone()).to_string();
        (key_pair, text)
    }

    #[test]
    fn line_is_one_non_empty_text_line_with_at_most_one_final_newline() {
        assert_eq!(line(b"seed text").expect("bare line"), "seed text");
        assert_eq!(line(b"seed text\n").expect("terminated line"), "seed text");
        let refused: [&[u8]; 6] = [
            b"",
            b"\n",
            b"seed\n\n",
            b"seed\r\n",
            b"first\nsecond",
            &[0xFF, 0xFE],
        ];
        for body in refused {
            let error = line(body).expect_err("not one line of text");
            assert!(error.to_string().contains("one line of UTF-8 text"));
        }
    }

    #[test]
    fn hex_parser_accepts_only_the_exact_digit_count() {
        let expected = [0xA5_u8, 0x5A, 0x00, 0xFF];
        for text in ["a55a00ff", "A55A00FF", "a55A00fF\n"] {
            let secret = parse_hex::<4>(text.as_bytes()).expect("exact hex secret");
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
            let error = parse_hex::<4>(text.as_bytes()).expect_err("inexact hex secret");
            let report = error.to_string();
            assert!(report.contains("exactly 8 hexadecimal digits"), "{report}");
            assert!(!report.contains("a55a"), "{report}");
        }
    }

    #[test]
    fn private_key_parser_accepts_only_the_canonical_text() {
        let (expected, text) = key_text(0xA7);
        for body in [text.clone(), format!("{text}\n")] {
            let parsed = parse_private_key(body.as_bytes()).expect("canonical private key");
            assert_eq!(&parsed, expected.private_key());
        }
        for body in [
            String::new(),
            format!(" {text}"),
            format!("{text} "),
            format!("{text}\r\n"),
            format!("{text}\n\n"),
            format!("{text}\n{text}"),
            text[..text.len() - 2].to_owned(),
            "not a private key".to_owned(),
        ] {
            let error = parse_private_key(body.as_bytes()).expect_err("not one canonical key");
            let report = error.to_string();
            assert!(report.contains("one canonical private key"), "{report}");
            assert!(!report.contains(&text), "{report}");
        }
    }

    #[cfg(unix)]
    mod custody {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt as _, symlink},
            path::Path,
        };

        use super::key_text;
        use crate::secret_file::{read, read_hex, read_line, read_private_key};

        /// A temporary directory that only its owner can enter or write, whatever the process
        /// umask is: a secret file is refused below a directory that another account can write.
        fn owner_only_tempdir() -> tempfile::TempDir {
            let directory = tempfile::tempdir().expect("secret directory");
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
                .expect("restrict secret directory");
            directory
        }

        fn write_with_mode(path: &Path, contents: &[u8], mode: u32) {
            fs::write(path, contents).expect("write secret fixture");
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
                .expect("set secret fixture permissions");
        }

        #[test]
        fn owner_only_file_loads_in_every_form() {
            let directory = owner_only_tempdir();
            let (expected, text) = key_text(0xB1);
            let key_path = directory.path().join("signer.key");
            write_with_mode(&key_path, format!("{text}\n").as_bytes(), 0o600);
            assert_eq!(
                &read_private_key(&key_path).expect("owner-only private key"),
                expected.private_key()
            );
            assert_eq!(
                read_line(&key_path).expect("owner-only line").as_str(),
                text
            );
            assert_eq!(
                read(&key_path).expect("owner-only bytes").as_slice(),
                format!("{text}\n").as_bytes()
            );
            let hex_path = directory.path().join("seed.hex");
            write_with_mode(&hex_path, b"00112233AABBCCDD", 0o600);
            assert_eq!(
                *read_hex::<8>(&hex_path).expect("owner-only hex secret"),
                [0x00, 0x11, 0x22, 0x33, 0xAA, 0xBB, 0xCC, 0xDD]
            );
            assert!(
                read_hex::<16>(&hex_path).is_err(),
                "an 8-byte secret is not a 16-byte secret"
            );
        }

        #[test]
        fn file_its_owner_can_only_read_loads_and_a_sticky_mode_does_not() {
            let directory = owner_only_tempdir();
            let (expected, text) = key_text(0xB3);
            let path = directory.path().join("signer.key");
            write_with_mode(&path, text.as_bytes(), 0o400);
            assert_eq!(
                &read_private_key(&path).expect("mode 0400 is owner-only custody"),
                expected.private_key()
            );
            fs::set_permissions(&path, fs::Permissions::from_mode(0o1600))
                .expect("set the sticky bit on the secret fixture");
            let error = read_private_key(&path).expect_err("only 0400 and 0600 are admitted");
            assert!(error.to_string().contains("mode 0400 or 0600"));
        }

        #[test]
        fn shared_linked_relative_and_empty_files_are_refused() {
            let directory = owner_only_tempdir();
            let (_expected, text) = key_text(0xB2);
            let path = directory.path().join("signer.key");
            write_with_mode(&path, text.as_bytes(), 0o600);
            read_private_key(&path).expect("the owner-only original loads");

            let relative = read_private_key(Path::new("signer.key"))
                .expect_err("a relative path is refused before any file is opened");
            assert!(relative.to_string().contains("absolute"));

            let link = directory.path().join("signer-link.key");
            symlink(&path, &link).expect("create secret symlink");
            assert!(read_private_key(&link).is_err(), "a symlink is refused");
            fs::remove_file(&link).expect("remove secret symlink");

            let hard_link = directory.path().join("signer-copy.key");
            fs::hard_link(&path, &hard_link).expect("create secret hard link");
            assert!(read_private_key(&path).is_err(), "a second link is refused");
            fs::remove_file(&hard_link).expect("remove secret hard link");
            read_private_key(&path).expect("the single link loads again");

            for mode in [0o644, 0o640, 0o604] {
                write_with_mode(&path, text.as_bytes(), mode);
                let error = read_private_key(&path).expect_err("a shared file is refused");
                assert!(!error.to_string().contains(&text));
            }

            let empty = directory.path().join("empty.key");
            write_with_mode(&empty, b"", 0o600);
            assert!(read(&empty).is_err(), "an empty secret file is refused");
        }

        #[test]
        fn file_below_a_directory_another_account_can_write_is_refused() {
            let directory = owner_only_tempdir();
            let path = directory.path().join("signer.key");
            write_with_mode(&path, b"fixture", 0o600);
            read(&path).expect("the file loads below an owner-only directory");
            for shared in [0o770, 0o707, 0o777] {
                fs::set_permissions(directory.path(), fs::Permissions::from_mode(shared))
                    .expect("share secret directory");
                assert!(read(&path).is_err(), "directory mode {shared:o}");
            }
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
                .expect("restrict secret directory");
            read(&path).expect("the file loads below the owner-only directory again");
        }

        #[test]
        fn oversized_file_is_refused() {
            let directory = owner_only_tempdir();
            let path = directory.path().join("oversized.key");
            write_with_mode(
                &path,
                &vec![b'A'; crate::MAX_PRIVATE_KEY_FILE_BYTES + 1],
                0o600,
            );
            assert!(read(&path).is_err());
            write_with_mode(&path, &vec![b'A'; crate::MAX_PRIVATE_KEY_FILE_BYTES], 0o600);
            assert_eq!(
                read(&path).expect("a file at the bound loads").len(),
                crate::MAX_PRIVATE_KEY_FILE_BYTES
            );
        }
    }
}
