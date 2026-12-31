//! Addresses of the Solana program's accounts, which anyone can compute.

use curve25519_dalek::edwards::CompressedEdwardsY;
use iroha_sccp::v1::hashes::keccak256;
use sha2::{Digest as _, Sha256};

/// Bytes of a route's deployment parameters.
pub const ROUTE_PARAMS_LEN: usize = 132;
/// The system program (`11111111111111111111111111111111`).
pub const SYSTEM_PROGRAM: [u8; 32] = [0; 32];
/// The SPL Token program (`TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA`).
pub const TOKEN_PROGRAM: [u8; 32] = [
    0x06, 0xdd, 0xf6, 0xe1, 0xd7, 0x65, 0xa1, 0x93, 0xd9, 0xcb, 0xe1, 0x46, 0xce, 0xeb, 0x79, 0xac,
    0x1c, 0xb4, 0x85, 0xed, 0x5f, 0x5b, 0x37, 0x91, 0x3a, 0x8c, 0xf5, 0x85, 0x7e, 0xff, 0x00, 0xa9,
];
/// The program of ordinary token accounts (`ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`).
pub const ASSOCIATED_TOKEN_PROGRAM: [u8; 32] = [
    0x8c, 0x97, 0x25, 0x8f, 0x4e, 0x24, 0x89, 0xf1, 0xbb, 0x3d, 0x10, 0x29, 0x14, 0x8e, 0x0d, 0x83,
    0x0b, 0x5a, 0x13, 0x99, 0xda, 0xff, 0x10, 0x84, 0x04, 0x8e, 0x7b, 0xd8, 0xdb, 0xe9, 0xf8, 0x59,
];
/// The token metadata program (`metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s`).
pub const METADATA_PROGRAM: [u8; 32] = [
    0x0b, 0x70, 0x65, 0xb1, 0xe3, 0xd1, 0x7c, 0x45, 0x38, 0x9d, 0x52, 0x7f, 0x6b, 0x04, 0xc3, 0xcd,
    0x58, 0xb8, 0x6c, 0x73, 0x1a, 0xa0, 0xfd, 0xb5, 0x49, 0xb6, 0xd1, 0xbc, 0x03, 0xf8, 0x29, 0x46,
];
/// The loader of programs (`BPFLoaderUpgradeab1e11111111111111111111111`).
pub const UPGRADEABLE_LOADER: [u8; 32] = [
    0x02, 0xa8, 0xf6, 0x91, 0x4e, 0x88, 0xa1, 0xb0, 0xe2, 0x10, 0x15, 0x3e, 0xf7, 0x63, 0xae, 0x2b,
    0x00, 0xc2, 0xb9, 0x3d, 0x16, 0xc1, 0x24, 0xd2, 0xc0, 0x53, 0x7a, 0x10, 0x04, 0x80, 0x00, 0x00,
];

/// Domain of the hash that names a route by its parameters.
const ROUTE_TAG: &[u8] = b"SCCP/SOLANA/ROUTE/V1";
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

/// The route that `program` creates for these deployment parameters.
#[must_use]
pub fn route(program: &[u8; 32], params: &[u8; ROUTE_PARAMS_LEN]) -> Option<[u8; 32]> {
    find(program, &[b"route", &keccak256(&[ROUTE_TAG, params])])
}

/// The token mint of a route.
#[must_use]
pub fn mint(program: &[u8; 32], route: &[u8; 32]) -> Option<[u8; 32]> {
    find(program, &[b"mint", route])
}

/// The ordinary token account of a wallet for a mint.
#[must_use]
pub fn token_account(wallet: &[u8; 32], mint: &[u8; 32]) -> Option<[u8; 32]> {
    find(&ASSOCIATED_TOKEN_PROGRAM, &[wallet, &TOKEN_PROGRAM, mint])
}

/// The account with a mint's name and symbol.
#[must_use]
pub fn metadata(mint: &[u8; 32]) -> Option<[u8; 32]> {
    find(&METADATA_PROGRAM, &[b"metadata", &METADATA_PROGRAM, mint])
}

/// The account with a program's code and its upgrade authority.
#[must_use]
pub fn program_data(program: &[u8; 32]) -> Option<[u8; 32]> {
    find(&UPGRADEABLE_LOADER, &[program])
}

/// The buffer in which `authority` collects an instruction that does not fit one transaction.
#[must_use]
pub fn buffer(program: &[u8; 32], authority: &[u8; 32], number: u8) -> Option<[u8; 32]> {
    find(program, &[b"buffer", authority, &[number]])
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

    #[test]
    fn programs_have_their_published_addresses() {
        for (program, text) in [
            (SYSTEM_PROGRAM, "11111111111111111111111111111111"),
            (TOKEN_PROGRAM, "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"),
            (
                ASSOCIATED_TOKEN_PROGRAM,
                "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
            ),
            (
                METADATA_PROGRAM,
                "metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s",
            ),
            (
                UPGRADEABLE_LOADER,
                "BPFLoaderUpgradeab1e11111111111111111111111",
            ),
        ] {
            assert_eq!(address::encode(&program), text);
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
        let params = fixture["addresses"]["params"].as_str().expect("parameters");
        let params: [u8; ROUTE_PARAMS_LEN] = hex::decode(params.trim_start_matches("0x"))
            .expect("hex")
            .try_into()
            .expect("132 bytes");
        assert_eq!(super::route(&program, &params), Some(route));
        assert_eq!(mint(&program, &route), Some(known("mint")));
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
