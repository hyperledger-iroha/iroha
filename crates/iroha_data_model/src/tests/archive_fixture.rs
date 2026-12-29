//! Exact original finality proofs for offline archive tests only.
//! Supply these files outside the checkout via TAIRA_MIGRATION_INPUT_DIR.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use sha2::{Digest, Sha256};

const PINS: [(u64, usize, &str); 4] = [
    (
        1,
        116072,
        "b352b7478c8e120052c29d78802dd61ffbf557cece93ff4421cc05cd31a422a0",
    ),
    (
        2,
        16299,
        "151c11b54e6d26152891e0e468bfd4f61cadf05e5fe9a5b3bc9c01179b4b9058",
    ),
    (
        3,
        16603,
        "ee3fea48292f684ff7d7004355671f0e9e012799ef6abe9f24fd2788f65ec0b0",
    ),
    (
        31,
        15736,
        "064cfe51b25cf6ba65c9737ea894dd2bafba1a21c58355eb7909b36340e4b26c",
    ),
];

fn read(path: &Path, size: usize, digest: &str) -> Result<Vec<u8>, String> {
    let metadata = path.symlink_metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() != size as u64 {
        return Err("expected a regular file of the pinned length".into());
    }
    let mut bytes = Vec::with_capacity(size);
    fs::File::open(path)
        .and_then(|file| file.take(size as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() != size || hex::encode(Sha256::digest(&bytes)) != digest {
        return Err("archive proof differs from its pin".into());
    }
    Ok(bytes)
}

struct Archive {
    root: PathBuf,
    proofs: [Vec<u8>; 4],
}

fn archive() -> &'static Archive {
    static ARCHIVE: OnceLock<Archive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let root = PathBuf::from(
            std::env::var_os("TAIRA_MIGRATION_INPUT_DIR")
                .expect("supply the private proof archive for this test"),
        );
        assert!(
            root.is_absolute() && root.symlink_metadata().is_ok_and(|m| m.is_dir()),
            "supply an absolute path to the archive directory"
        );
        let proofs = PINS.map(|(height, size, digest)| {
            read(&root.join(format!("{height}.norito")), size, digest)
                .unwrap_or_else(|error| panic!("proof at height {height} refused: {error}"))
        });
        Archive { root, proofs }
    })
}

/// Authenticated proof directory for tests that exercise file-based tools.
///
/// # Panics
/// Panics if the external archive is absent or differs from its pins.
pub fn directory() -> &'static Path {
    &archive().root
}

/// Original bytes after the test archive has passed all four pins.
///
/// # Panics
/// Panics if the archive is absent, differs from its pins or has no proof at this height.
pub fn proof(height: u64) -> &'static [u8] {
    let index = PINS
        .iter()
        .position(|(h, _, _)| *h == height)
        .expect("expected one of the four archived heights");
    &archive().proofs[index]
}

#[test]
fn only_the_exact_archive_bytes_are_accepted() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let bytes = fs::read(&path).unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    assert_eq!(read(&path, bytes.len(), &digest).unwrap(), bytes);
    assert!(read(&path, bytes.len() + 1, &digest).is_err());
    assert!(read(&path, bytes.len(), &"00".repeat(32)).is_err());
    assert!(read(path.parent().unwrap(), bytes.len(), &digest).is_err());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn proof_bytes_match_the_source_directory() {
    for (height, size, digest) in PINS {
        assert_eq!(
            proof(height),
            read(&directory().join(format!("{height}.norito")), size, digest).unwrap()
        );
    }
}
