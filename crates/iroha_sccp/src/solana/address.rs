//! Solana's addresses: their base58 text, and those that programs own.

use iroha_data_model::sccp::deployment::SccpCommitteePinV1;
use sha2::{Digest as _, Sha256};

use super::route::PARAMS_LEN;
use crate::v1::hashes::keccak256;

/// Domain of the hash that names a route by its parameters.
const ROUTE_TAG: &[u8] = b"SCCP/SOLANA/ROUTE/V1";
/// Suffix that separates program addresses from other hashes.
const MARKER: &[u8] = b"ProgramDerivedAddress";
/// Digits of Solana's base58, without `0`, `O`, `I` and `l`.
const DIGITS: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
/// Digits of the largest 32-byte value.
const MAX_DIGITS: usize = 44;

/// The base58 text of `value`. Every leading zero byte is one leading `1`.
#[must_use]
pub fn encode<const N: usize>(value: &[u8; N]) -> String {
    let zeros = value.iter().take_while(|byte| **byte == 0).count();
    // A digit holds more than 5.8 bits.
    let mut digits = Vec::with_capacity(N * 7 / 5);
    let mut rest = *value;
    while rest != [0; N] {
        let remainder = rest.iter_mut().fold(0_u32, |remainder, byte| {
            let current = (remainder << 8) | u32::from(*byte);
            *byte = u8::try_from(current / 58).expect("a remainder is below 58");
            current % 58
        });
        digits.push(DIGITS[remainder as usize]);
    }
    digits.extend(core::iter::repeat_n(DIGITS[0], zeros));
    digits.into_iter().rev().map(char::from).collect()
}

/// The 32 bytes that `text` names, or `None` unless `text` is what [`encode`] writes.
#[must_use]
pub fn decode(text: &str) -> Option<[u8; 32]> {
    if text.len() > MAX_DIGITS {
        return None;
    }
    let mut value = [0_u8; 32];
    for digit in text.bytes() {
        let digit = DIGITS.iter().position(|known| *known == digit)?;
        let carry = value
            .iter_mut()
            .rev()
            .fold(u32::try_from(digit).ok()?, |carry, byte| {
                let current = u32::from(*byte) * 58 + carry;
                *byte = current.to_le_bytes()[0];
                current >> 8
            });
        if carry != 0 {
            return None;
        }
    }
    (encode(&value) == text).then_some(value)
}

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
    (!iroha_crypto::is_ed25519_point(&address)).then_some(address)
}

/// `Pubkey::find_program_address`: the address with the highest bump seed that is no point of the
/// curve. `None` has a probability of about `2^-256`.
#[must_use]
pub fn program_address(program: &[u8; 32], seeds: &[&[u8]]) -> Option<[u8; 32]> {
    (0..=u8::MAX)
        .rev()
        .find_map(|bump| with_bump(program, seeds, bump))
}

/// Whether somebody can hold the private key of `address`. No program address has one, so the
/// token account of such a "wallet" would belong to nobody who could spend from it.
#[must_use]
pub fn can_sign(address: &[u8; 32]) -> bool {
    iroha_crypto::is_ed25519_point(address)
}

/// The deployment parameters of a route revision, as the program reads them.
#[must_use]
pub fn route_params(
    network_id: &[u8; 32],
    consensus_instance: &[u8; 32],
    revision: u32,
    supply_cap: u64,
    pin: &SccpCommitteePinV1,
) -> [u8; PARAMS_LEN] {
    let mut params = [0; PARAMS_LEN];
    params[..32].copy_from_slice(network_id);
    params[32..64].copy_from_slice(consensus_instance);
    params[64..68].copy_from_slice(&revision.to_be_bytes());
    params[68..76].copy_from_slice(&supply_cap.to_be_bytes());
    params[76..84].copy_from_slice(&pin.generation.to_be_bytes());
    params[84..116].copy_from_slice(&pin.committee_root);
    params[116..124].copy_from_slice(&pin.start_height.to_be_bytes());
    params[124..].copy_from_slice(&pin.until_ms.to_be_bytes());
    params
}

/// The route that `program` creates for these deployment parameters.
#[must_use]
pub fn route(program: &[u8; 32], params: &[u8; PARAMS_LEN]) -> Option<[u8; 32]> {
    program_address(program, &[b"route", &keccak256(&[ROUTE_TAG, params])])
}

/// The bytes that the base58 `text` names, or `None` for other text and more than `limit` bytes.
#[must_use]
pub fn decode_bytes(text: &str, limit: usize) -> Option<Vec<u8>> {
    let zeros = text.bytes().take_while(|digit| *digit == DIGITS[0]).count();
    if zeros > limit {
        return None;
    }
    // The value, its lowest byte first.
    let mut value = Vec::new();
    for digit in text.bytes().skip(zeros) {
        let digit = DIGITS.iter().position(|known| *known == digit)?;
        let mut carry = u32::try_from(digit).ok()?;
        for byte in &mut value {
            carry += u32::from(*byte) * 58;
            [*byte, ..] = carry.to_le_bytes();
            carry >>= 8;
        }
        if carry != 0 {
            value.push(u8::try_from(carry).ok()?);
        }
        if zeros + value.len() > limit {
            return None;
        }
    }
    value.resize(value.len() + zeros, 0);
    value.reverse();
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_accounts_have_their_published_text() {
        assert_eq!(encode(&[0; 32]), "1".repeat(32));
        // The token program, as its published source declares it.
        let token = [
            6, 221, 246, 225, 215, 101, 161, 147, 217, 203, 225, 70, 206, 235, 121, 172, 28, 180,
            133, 237, 95, 91, 55, 145, 58, 140, 245, 133, 126, 255, 0, 169,
        ];
        let text = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        assert_eq!(encode(&token), text);
        assert_eq!(decode(text), Some(token));
    }

    /// The vectors of the Solana SDK's own `create_program_address` test.
    #[test]
    fn program_addresses_match_the_solana_sdk() {
        let program = decode("BPFLoaderUpgradeab1e11111111111111111111111").expect("the loader");
        for (seed, bump, expected) in [
            ("", 1, "BwqrghZA2htAcqq8dzP1WDAhTXYTYWj7CHxF5j7TDBAe"),
            ("☉", 0, "13yWmRpaTR4r5nAktwLqMpRNr28tnVUZw26rTvPSSB19"),
            // `["Talking", "Squirrels"]`: the last letter takes the place of the bump seed.
            (
                "TalkingSquirrel",
                b's',
                "2fnQrngrQT4SeLcdToJAD96phoEjNL2man2kfRLCASVk",
            ),
        ] {
            let address = with_bump(&program, &[seed.as_bytes()], bump).expect("an address");
            assert_eq!(encode(&address), expected);
        }
    }

    #[test]
    fn only_a_point_of_the_curve_can_sign() {
        // The Ed25519 base point, and an address that a program owns.
        let mut wallet = [0x66; 32];
        wallet[0] = 0x58;
        assert!(can_sign(&wallet));
        let owned = program_address(&wallet, &[b"route"]).expect("an address");
        assert!(!can_sign(&owned));
    }

    /// `fixtures/sccp/solana_v1.json`, which the program's reference model writes.
    #[test]
    fn the_shared_deployment_has_these_parameters_and_this_route() {
        let fixture: norito::json::Value =
            norito::json::from_str(include_str!("../../../../fixtures/sccp/solana_v1.json"))
                .expect("the shared fixture");
        let known = |name: &str| {
            let text = fixture["addresses"][name].as_str().expect("a hex string");
            crate::decode_hex_bytes(text).expect("hex")
        };
        let params: [u8; PARAMS_LEN] = known("params").try_into().expect("132 bytes");
        let word = |at: usize| -> [u8; 32] { core::array::from_fn(|index| params[at + index]) };
        let number =
            |at: usize| u64::from_be_bytes(core::array::from_fn(|index| params[at + index]));
        let pin = SccpCommitteePinV1 {
            generation: number(76),
            committee_root: word(84),
            start_height: number(116),
            until_ms: number(124),
        };
        assert_eq!(pin.generation, 5);
        assert_eq!(
            route_params(&word(0), &word(32), 1, 10_000_000_000, &pin),
            params
        );
        let program = known("program").try_into().expect("32 bytes");
        assert_eq!(
            route(&program, &params).map(Vec::from),
            Some(known("route"))
        );
    }

    #[test]
    fn every_value_round_trips() {
        for (first, fill) in [(0, 0), (0, 1), (0, 255), (1, 0), (57, 58), (255, 255)] {
            for zeros in [0, 1, 31, 32] {
                let mut value = [fill; 32];
                value[0] = first;
                value[..zeros].fill(0);
                assert_eq!(decode(&encode(&value)), Some(value));
            }
        }
    }

    #[test]
    fn bytes_of_any_length_decode() {
        for (first, fill) in [(0, 0), (0, 1), (1, 0), (57, 58), (255, 255)] {
            let mut value = [fill; 64];
            value[0] = first;
            assert_eq!(decode_bytes(&encode(&value), 64), Some(value.to_vec()));
            assert_eq!(decode_bytes(&encode(&value), 63), None);
        }
        assert_eq!(decode_bytes("", 0), Some(Vec::new()));
        assert_eq!(decode_bytes("1112", 4), Some(vec![0, 0, 0, 1]));
        for text in ["0", "l", " 2", "2é"] {
            assert_eq!(decode_bytes(text, 64), None, "{text}");
        }
    }

    #[test]
    fn other_text_is_refused() {
        let largest = encode(&[255; 32]);
        assert_eq!(largest.len(), MAX_DIGITS);
        let above = format!("{}{}", &largest[..43], "z");
        let ones = "1".repeat(32);
        for text in [
            "",
            "1",
            &ones[1..],
            &format!("{ones}1"),
            &format!("{}0", &ones[1..]),
            &format!("{}l", &ones[1..]),
            &format!(" {ones}"),
            &format!("1{largest}"),
            &above,
            &"z".repeat(44),
        ] {
            assert_eq!(decode(text), None, "{text}");
        }
    }
}
