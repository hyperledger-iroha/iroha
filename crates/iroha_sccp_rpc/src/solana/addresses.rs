//! Addresses of the Solana program's records, which anyone can compute.

use curve25519_dalek::edwards::CompressedEdwardsY;
use sha2::{Digest as _, Sha256};

/// Suffix that separates program addresses from other hashes.
const MARKER: &[u8] = b"ProgramDerivedAddress";

/// The address that `program` owns for `seeds` with this bump seed, or `None` when it is a point
/// of the curve and could have a private key.
fn with_bump(program: &[u8; 32], seeds: &[&[u8]], bump: u8) -> Option<[u8; 32]> {
    let mut hash = Sha256::new();
    for seed in seeds {
        hash.update(seed);
    }
    hash.update([bump]);
    hash.update(program);
    hash.update(MARKER);
    let address: [u8; 32] = hash.finalize().into();
    CompressedEdwardsY(address)
        .decompress()
        .is_none()
        .then_some(address)
}

/// `Pubkey::find_program_address`: the address with the highest bump seed that is no point of the
/// curve. `None` has a probability of about `2^-256`.
fn find(program: &[u8; 32], seeds: &[&[u8]]) -> Option<[u8; 32]> {
    (0..=u8::MAX)
        .rev()
        .find_map(|bump| with_bump(program, seeds, bump))
}

/// The record of `owner`'s burn with `nonce`.
#[must_use]
pub fn burn_record(
    program: &[u8; 32],
    route: &[u8; 32],
    owner: &[u8; 32],
    nonce: u64,
) -> Option<[u8; 32]> {
    find(program, &[b"burn", route, owner, &nonce.to_be_bytes()])
}

/// The record of the checkpoint at a Taira height.
#[must_use]
pub fn checkpoint_record(program: &[u8; 32], route: &[u8; 32], height: u64) -> Option<[u8; 32]> {
    find(program, &[b"checkpoint", route, &height.to_be_bytes()])
}

/// The record of how the transfer from Taira with `nonce` ended: its mint or its void. No account
/// there means that it is still open.
#[must_use]
pub fn inbound_record(program: &[u8; 32], route: &[u8; 32], nonce: u64) -> Option<[u8; 32]> {
    find(program, &[b"inbound", route, &nonce.to_be_bytes()])
}

#[cfg(test)]
mod tests {
    use iroha_sccp::solana::address;

    use super::*;

    const PROGRAM: [u8; 32] = [4; 32];
    const ROUTE: [u8; 32] = [5; 32];

    fn text(address: Option<[u8; 32]>) -> String {
        address::encode(&address.expect("an address"))
    }

    /// The vectors of the Solana SDK's own `create_program_address` test.
    #[test]
    fn addresses_match_the_solana_sdk() {
        let program = address::decode("BPFLoaderUpgradeab1e11111111111111111111111")
            .expect("the loader's address");
        for (seed, bump, expected) in [
            (
                "".as_bytes(),
                1,
                "BwqrghZA2htAcqq8dzP1WDAhTXYTYWj7CHxF5j7TDBAe",
            ),
            (
                "☉".as_bytes(),
                0,
                "13yWmRpaTR4r5nAktwLqMpRNr28tnVUZw26rTvPSSB19",
            ),
            // `["Talking", "Squirrels"]`: the last letter takes the place of the bump seed.
            (
                "TalkingSquirrel".as_bytes(),
                b's',
                "2fnQrngrQT4SeLcdToJAD96phoEjNL2man2kfRLCASVk",
            ),
        ] {
            assert_eq!(text(with_bump(&program, &[seed], bump)), expected);
        }
    }

    /// Computed independently in Python, with bump seeds 255, 254 and 253.
    #[test]
    fn records_have_known_addresses() {
        assert_eq!(
            text(burn_record(&PROGRAM, &ROUTE, &[7; 32], 9)),
            "8yvohheXZ5vo6TFZoWBwW4F9qPYBtShNyeFFb8hqRcN8"
        );
        assert_eq!(
            text(checkpoint_record(&PROGRAM, &ROUTE, 9)),
            "24oa7vrjSj4t6HEUFjcgLPLVFPr15grAHbPh6PoRqtxC"
        );
        assert_eq!(
            text(inbound_record(&PROGRAM, &ROUTE, 9)),
            "BgKG4pZRSQGCZ3f8k8QVubP7K5kPeptq11KNRShQZb1n"
        );
    }

    /// `fixtures/sccp/solana_v1.json`, which the program's reference model writes.
    #[test]
    fn the_shared_vectors_have_these_addresses() {
        let fixture: norito::json::Value =
            norito::json::from_str(include_str!("../../../../fixtures/sccp/solana_v1.json"))
                .expect("the shared fixture");
        let word = |value: &norito::json::Value| -> [u8; 32] {
            let text = value.as_str().expect("a hex string");
            hex::decode(text.trim_start_matches("0x"))
                .expect("hex")
                .try_into()
                .expect("32 bytes")
        };
        let known = |name: &str| word(&fixture["addresses"][name]);
        let (program, route) = (known("program"), known("route"));
        let owner = word(&fixture["burns"][0]["sender"]);
        assert_eq!(
            burn_record(&program, &route, &owner, 7),
            Some(known("burn_7"))
        );
        assert_eq!(
            checkpoint_record(&program, &route, 1_000),
            Some(known("checkpoint_1000"))
        );
        assert_eq!(
            inbound_record(&program, &route, 1),
            Some(known("inbound_1"))
        );
    }
}
