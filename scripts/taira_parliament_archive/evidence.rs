//! Verify the authenticated cut at each exact height. The signed execution
//! root is distinct from the post-publication parent of the next block.
use iroha_data_model::sumeragi_finality::{KeyedStateRowsV1, MAX_STATE_ROWS_FRAME_BYTES_V1};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn read_file(path: &Path, limit: usize) -> Vec<u8> {
    let meta = path.symlink_metadata().expect("missing archive record");
    assert!(meta.is_file() && meta.len() > 0 && meta.len() <= limit as u64);
    let mut bytes = Vec::new();
    File::open(path)
        .unwrap()
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes.len() as u64, meta.len());
    bytes
}

pub fn replies(cuts: &crate::finality::Cuts, dir: &Path, name: &str, n: usize) -> KeyedStateRowsV1 {
    let (height, block, root) = if name == "destination" {
        (
            22412,
            "0bfd73c1fd2d38dcbd289a2bb52bca0df8d57b7ce5daf8939d538cfe21e06e15",
            "3bbf4e83b95c8bb151e6aa015082132d8a78a1e31f5f56f12ac26f237a5235b9",
        )
    } else {
        (
            22411,
            "f8368f116da0a56f404a7252cd5590a3d43383c3d864c7c7fc2001cbaacf0dc7",
            "8ea77deb805d876cfbf4e1e5f4bfdded53b3056d1526274f88d96a159b99f401",
        )
    };
    let pin = match name {
        "rows" => "6e85553d96be09e874f2bbd9ab7a00d6cb39e14092143d7a9f2613936140bc07",
        "sccp" => "9cba69b03a9f7e0f362ec9dcf8fe839048ac42196ca193061da1d8dc07b97620",
        "destination" => "c06be2d641d1438d84f63a80f0d7773f180c11904b5c1600a75818c461080bda",
        _ => unreachable!(),
    };
    let raw = read_file(
        &dir.join(format!("{name}.norito")),
        MAX_STATE_ROWS_FRAME_BYTES_V1,
    );
    assert_eq!(hash(&raw), pin);
    let proof: KeyedStateRowsV1 =
        norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
            .unwrap();
    assert!(norito::encode_canonical(&proof).unwrap() == raw);
    assert!(
        proof.height == height
            && proof.rows.len() == n
            && hex::encode(proof.block_hash.as_ref()) == block
    );
    assert_eq!(
        hex::encode(proof.schema_hash),
        "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092"
    );
    assert!(proof.rows.windows(2).all(|p| p[0].position < p[1].position));
    assert_eq!(hex::encode(cuts.root(height)), root);
    let root = *cuts.root(height);
    for row in &proof.rows {
        let check = |value: Option<&[u8]>| {
            row.witness
                .verify(&proof.schema_hash, &root, &row.position, value)
        };
        assert!(check(row.value.as_deref()));
        assert!(!check(if row.value.is_some() {
            None
        } else {
            Some(&[0])
        }));
    }
    proof
}

pub fn install(dir: &Path, files: &[(&str, &[u8])]) {
    // Check every prior file before creating any missing file. Never overwrite
    // a differing destination, a symlink, or even an identical original.
    let mut missing = Vec::new();
    for &(name, bytes) in files {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => assert!(meta.is_file() && read_file(&path, bytes.len()) == bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push((path, bytes)),
            Err(_) => panic!("unreadable prior output"),
        }
    }
    for (path, bytes) in missing {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::panic::catch_unwind;

    #[test]
    fn all_prior_outputs_must_match_before_any_are_installed() {
        let d = Path::new("conflict");
        fs::create_dir(d).unwrap();
        fs::write(d.join("plan.bin"), b"different").unwrap();
        assert!(
            catch_unwind(|| install(d, &[("proposal.bin", b"proposal"), ("plan.bin", b"plan")]))
                .is_err()
        );
        assert_eq!(fs::read(d.join("plan.bin")).unwrap(), b"different");
        assert!(!d.join("proposal.bin").exists());
    }

    #[test]
    fn emission_is_owner_only_and_idempotent() {
        let d = Path::new("retained");
        fs::create_dir(d).unwrap();
        for _ in 0..2 {
            install(d, &[("plan.bin", b"original")]);
        }
        let path = d.join("plan.bin");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn reject_links_and_oversized_inputs() {
        let d = Path::new("input");
        fs::create_dir(d).unwrap();
        fs::write(d.join("file"), b"original").unwrap();
        symlink("file", d.join("redirect")).unwrap();
        assert!(catch_unwind(|| install(d, &[("redirect", b"original")])).is_err());
        assert!(catch_unwind(|| read_file(&d.join("redirect"), 8)).is_err());
        assert!(catch_unwind(|| read_file(&d.join("file"), 7)).is_err());
    }
}
