//! The four field elements that the Solana program checks instead of computing (`specs/sccp.md`
//! §5.6, "Certificate check").
//!
//! The program hashes a commit message to G2 itself and has no cheap inversion or square root, so
//! the sender supplies them. A wrong hint is refused on Solana and costs only the fee.

use halo2curves::{
    bls12381::{Fq, Fq2},
    ff::{Field as _, FromUniformBytes as _},
};
use iroha_sccp::v1::finality::DST_SIG;
use sha2::{Digest as _, Sha256};

/// Bytes of the hints for one message.
pub const HINT_LEN: usize = 384;

fn element(c0: u64, c1: u64) -> Fq2 {
    Fq2::new(Fq::from(c0), Fq::from(c1))
}

fn invert(value: Fq2) -> Option<Fq2> {
    value.invert().into()
}

/// RFC 9380 `hash_to_field` for G2 with `expand_message_xmd` over SHA-256.
fn hash_to_field(message: &[u8; 32]) -> [Fq2; 2] {
    let hash = |parts: &[&[u8]]| -> [u8; 32] {
        let mut hash = Sha256::new();
        for part in parts {
            hash.update(part);
        }
        hash.update(DST_SIG);
        hash.update([DST_SIG.len().to_le_bytes()[0]]);
        hash.finalize().into()
    };
    let first = hash(&[&[0; 64], message, &[1, 0, 0]]);
    let mut uniform = [0_u8; 256];
    // The block before the first one counts as zeros, so the first block hashes `first` itself.
    let mut block = [0_u8; 32];
    for (index, out) in (1_u8..).zip(uniform.chunks_exact_mut(32)) {
        for (byte, mask) in block.iter_mut().zip(first) {
            *byte ^= mask;
        }
        block = hash(&[&block, &[index]]);
        out.copy_from_slice(&block);
    }
    let (halves, _) = uniform.as_chunks::<128>();
    core::array::from_fn(|index| {
        // The library reads little-endian numbers and the second coordinate first.
        let mut wide = halves[index];
        wide.reverse();
        Fq2::from_uniform_bytes(&wide)
    })
}

/// One field element under the simplified SWU map.
struct Mapped {
    /// `s² + s` for `s = Z·u²` and the mapped element `u`, or one where that is zero.
    denominator: Fq2,
    /// `x` on the isogenous curve.
    x: Fq2,
    /// A square root of that curve's equation at `x`.
    root: Fq2,
}

fn map(element_of_message: Fq2) -> Option<Mapped> {
    let (a, b) = (element(0, 240), element(1_012, 1_012));
    let z = -element(2, 1);
    let scaled = z * element_of_message.square();
    let sum = scaled.square() + scaled;
    let (denominator, x) = match invert(sum) {
        Some(inverse) => (sum, -b * invert(a)? * (Fq2::ONE + inverse)),
        None => (Fq2::ONE, b * invert(z * a)?),
    };
    [x, scaled * x].into_iter().find_map(|x| {
        let root: Option<Fq2> = ((x.square() + a) * x + b).sqrt().into();
        Some(Mapped {
            denominator,
            x,
            root: root?,
        })
    })
}

/// The hints for the commit message `m` (§3.8). `None` only for a message that has no usable
/// hints, which happens with a probability near `2^-380`.
#[must_use]
pub fn for_message(message: &[u8; 32]) -> Option<[u8; HINT_LEN]> {
    let [first, second] = hash_to_field(message).map(map);
    let (first, second) = (first?, second?);
    // The isogeny's denominators are the square and the cube of `x + 6 − 6i`, so their product
    // is its fifth power.
    let shift = Fq2::new(Fq::from(6), -Fq::from(6));
    let below = invert((first.x + shift) * (second.x + shift))?;
    let values = [
        invert(first.denominator * second.denominator)?,
        first.root,
        second.root,
        below.square().square() * below,
    ];
    let mut out = [0; HINT_LEN];
    for (bytes, value) in out.chunks_exact_mut(96).zip(values) {
        bytes[..48].copy_from_slice(&value.c1().to_bytes());
        bytes[48..].copy_from_slice(&value.c0().to_bytes());
    }
    Some(out)
}

/// Whether two hints are the same up to the signs of the roots, which are free because the program
/// selects them from the message.
#[cfg(test)]
pub(super) fn agree(left: &[u8], right: &[u8]) -> bool {
    let read = |bytes: &[u8]| {
        let half = |at: usize| {
            let half: &[u8; 48] = bytes[at..at + 48].try_into().expect("half an element");
            Option::<Fq>::from(Fq::from_bytes(half)).expect("a canonical element")
        };
        Fq2::new(half(48), half(0))
    };
    left.len() == HINT_LEN
        && right.len() == HINT_LEN
        && left
            .chunks(96)
            .zip(right.chunks(96))
            .enumerate()
            .all(|(index, (left, right))| {
                let (left, right) = (read(left), read(right));
                left == right || matches!(index, 1 | 2) && left == -right
            })
}

#[cfg(test)]
mod tests {
    use norito::json::Value;

    use super::*;

    fn bytes<const N: usize>(value: &Value) -> [u8; N] {
        let text = value.as_str().expect("a hex string");
        hex::decode(text.trim_start_matches("0x"))
            .expect("hex")
            .try_into()
            .expect("the field's length")
    }

    /// `fixtures/sccp/solana_v1.json` holds hints of the program's Python reference.
    #[test]
    fn hints_match_the_shared_vectors() {
        let fixture: Value =
            norito::json::from_str(include_str!("../../../../../fixtures/sccp/solana_v1.json"))
                .expect("the shared fixture");
        let rows = fixture["hash_to_g2"].as_array().expect("rows");
        assert_eq!(rows.len(), 8);
        for row in rows {
            let known: [u8; HINT_LEN] = bytes(&row["hints"]);
            let found = for_message(&bytes(&row["message"])).expect("hints");
            assert!(agree(&known, &found));
            let mut wrong = found;
            wrong[HINT_LEN - 1] ^= 1;
            assert!(!agree(&known, &wrong));
        }
    }
}
