//! Test-only transformations of the immutable pre-C10 capture.
//!
//! The migration operates on known fixture locations. It is never used to load
//! an old artifact or account into a running node.
use norito::core::{Header, crc64_fallback};

#[path = "../../../../iroha_data_model/tests/fixtures/abi_v1_hash.rs"]
pub(crate) mod golden;

pub(crate) fn source(mut original: String) -> String {
    for row in include_str!("accounts.tsv").lines() {
        let (old, current) = row.split_once('\t').expect("account mapping");
        original = original.replace(old, current);
    }
    original
}

pub(crate) fn anchor_abi() -> &'static [u8] {
    &include_bytes!("../baseline_v1/artifacts/asm/arith_all.to.bin")[17..49]
}

/// Rebind only the 49-byte header and the identical ABI field in CNTR.
/// The embedded interface is a checksummed Norito frame. None of the
/// other sections move. Deliberately malformed assembler headers stay so.
pub(crate) fn rebind(mut artifact: Vec<u8>) -> Vec<u8> {
    let old = anchor_abi();
    if artifact.get(17..49) != Some(old) {
        return artifact;
    }
    let current = golden::abi_v1_hash();
    artifact[17..49].copy_from_slice(&current);
    if artifact.get(49..53) == Some(b"CNTR") {
        let len = u32::from_le_bytes(artifact[53..57].try_into().unwrap()) as usize;
        let (raw, payload) = artifact[57..57 + len].split_at_mut(Header::SIZE);
        let header = Header::read(&*raw).expect("anchor interface header");
        assert_eq!(header.checksum, crc64_fallback(payload));
        let positions: Vec<_> = payload
            .windows(old.len())
            .enumerate()
            .filter_map(|(index, bytes)| (bytes == old).then_some(index))
            .collect();
        let [index] = positions.as_slice() else {
            panic!("exactly one embedded ABI hash")
        };
        payload[*index..*index + old.len()].copy_from_slice(&current);
        // In this anchored header the final byte carries the layout flags.
        let checksum = Header::SIZE - 9..Header::SIZE - 1;
        raw[checksum].copy_from_slice(&crc64_fallback(payload).to_le_bytes());
    }
    artifact
}

/// The eight programs which embed account literals must be recompiled.
/// Their reviewed, complete artifact hashes are pinned separately.
pub(crate) fn literal_hash(path: &str) -> Option<&'static str> {
    include_str!("literal_artifacts.tsv")
        .lines()
        .find_map(|row| {
            let (name, digest) = row.split_once('\t').expect("artifact pin");
            (name == path).then_some(digest)
        })
}
