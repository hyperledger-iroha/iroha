//! Hashing a commit message to G2 with caller-supplied field hints (`specs/sccp.md` §3.8, §5.6).
//!
//! Solana has no syscall that maps a field element to the curve, and a square root or an inverse
//! costs too much compute there. The caller supplies them and the program checks each with a few
//! multiplications. A wrong hint is refused and can never change the resulting point: every
//! checked relation has at most the two solutions `±y`, and `sgn0` selects one of them.

use crate::{
    constants::{
        B_OVER_ZA, CURVE_X, ISO_A, ISO_B, ISO_X_DEN, ISO_X_NUM, ISO_Y_DEN, ISO_Y_NUM,
        MINUS_B_OVER_A, PSI2_X, PSI_X, PSI_Y, SSWU_Z,
    },
    field::{Fp, Fp2},
    sys::{self, G2},
    Error,
};

/// Domain separation tag of the consensus signature suite.
pub const DST_SIG: &[u8; 43] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";
/// Bytes of the hints for one message, four field elements in the order of [`hash_to_g2`].
pub const HINT_LEN: usize = 384;

/// RFC 9380 `expand_message_xmd` to 256 bytes, then `hash_to_field` to two field elements.
#[inline(never)]
fn hash_to_field(message: &[u8; 32]) -> [Fp2; 2] {
    const TAG_LEN: [u8; 1] = [DST_SIG.len() as u8];
    let first = sys::sha256(&[&[0; 64], message, &[1, 0, 0], DST_SIG, &TAG_LEN]);
    let mut uniform = [0_u8; 256];
    let mut block = sys::sha256(&[&first, &[1], DST_SIG, &TAG_LEN]);
    uniform[..32].copy_from_slice(&block);
    for index in 1..8 {
        for (byte, mask) in block.iter_mut().zip(&first) {
            *byte ^= mask;
        }
        block = sys::sha256(&[&block, &[index as u8 + 1], DST_SIG, &TAG_LEN]);
        uniform[32 * index..32 * index + 32].copy_from_slice(&block);
    }
    let element = |index: usize| {
        let mut wide = [0_u8; 64];
        wide.copy_from_slice(&uniform[64 * index..64 * index + 64]);
        Fp::from_wide_be_bytes(&wide)
    };
    [
        Fp2 {
            c0: element(0),
            c1: element(1),
        },
        Fp2 {
            c0: element(2),
            c1: element(3),
        },
    ]
}

/// `g(x) = x³ + A'·x + B'` of the isogenous curve.
fn curve(x: Fp2) -> Fp2 {
    (x.square() + ISO_A) * x + ISO_B
}

/// Horner evaluation of a polynomial whose coefficients start at degree 0.
#[inline(never)]
fn evaluate(coefficients: &[Fp2], x: Fp2) -> Fp2 {
    let (highest, rest) = coefficients.split_last().expect("no table is empty");
    rest.iter()
        .rev()
        .fold(*highest, |value, coefficient| value * x + *coefficient)
}

fn hint(hints: &[u8; HINT_LEN], index: usize) -> Result<Fp2, Error> {
    let mut bytes = [0_u8; 96];
    bytes.copy_from_slice(&hints[96 * index..96 * index + 96]);
    Fp2::from_be_bytes(&bytes).ok_or(Error::BadHint)
}

fn point(x: Fp2, y: Fp2) -> G2 {
    let mut out = [0_u8; 192];
    out[..96].copy_from_slice(&x.to_be_bytes());
    out[96..].copy_from_slice(&y.to_be_bytes());
    out
}

fn coordinates(of: &G2) -> Result<(Fp2, Fp2), Error> {
    let (mut x, mut y) = ([0_u8; 96], [0_u8; 96]);
    x.copy_from_slice(&of[..96]);
    y.copy_from_slice(&of[96..]);
    // Only the point at infinity has a flag bit here, and no message is known to reach it.
    Fp2::from_be_bytes(&x)
        .zip(Fp2::from_be_bytes(&y))
        .ok_or(Error::BadHint)
}

/// The inverses of two field elements from the claimed inverse of their product.
#[inline(never)]
fn inverses(values: [Fp2; 2], product_inverse: Fp2) -> Result<[Fp2; 2], Error> {
    if values[0] * values[1] * product_inverse != Fp2::ONE {
        return Err(Error::BadHint);
    }
    Ok([product_inverse * values[1], product_inverse * values[0]])
}

/// The simplified SWU map, whose first step is `t = Z·u²` and `d = t² + t`.
struct Swu {
    u: Fp2,
    t: Fp2,
    /// `d`, or one where it is zero.
    denominator: Fp2,
    exceptional: bool,
}

impl Swu {
    #[inline(never)]
    fn new(u: Fp2) -> Self {
        let t = SSWU_Z * u.square();
        let sum = t.square() + t;
        let exceptional = sum.is_zero();
        Self {
            u,
            t,
            denominator: if exceptional { Fp2::ONE } else { sum },
            exceptional,
        }
    }

    /// The mapped point on the isogenous curve, given `1/d` and a claimed square root.
    #[inline(never)]
    fn point(&self, inverse: Fp2, root: Fp2) -> Result<(Fp2, Fp2), Error> {
        let mut x = if self.exceptional {
            B_OVER_ZA
        } else {
            MINUS_B_OVER_A * (Fp2::ONE + inverse)
        };
        let square = root.square();
        if square != curve(x) {
            // Exactly one of g(x1) and g(x2) is a square unless both are zero: no choice is left.
            x = self.t * x;
            if square != curve(x) {
                return Err(Error::BadHint);
            }
        }
        Ok((
            x,
            if self.u.sgn0() == root.sgn0() {
                root
            } else {
                -root
            },
        ))
    }
}

/// The denominators `(x_den, y_den)` of the 3-isogeny.
fn isogeny_denominators(x: Fp2) -> (Fp2, Fp2) {
    (evaluate(&ISO_X_DEN, x), evaluate(&ISO_Y_DEN, x))
}

/// The 3-isogeny, given `1/(x_den·y_den)`.
#[inline(never)]
fn isogeny((x, y): (Fp2, Fp2), (x_den, y_den): (Fp2, Fp2), inverse: Fp2) -> G2 {
    point(
        evaluate(&ISO_X_NUM, x) * y_den * inverse,
        y * evaluate(&ISO_Y_NUM, x) * x_den * inverse,
    )
}

fn add(lhs: &G2, rhs: &G2) -> Result<G2, Error> {
    sys::g2_add(lhs, rhs).ok_or(Error::BadHint)
}

fn sub(lhs: &G2, rhs: &G2) -> Result<G2, Error> {
    sys::g2_sub(lhs, rhs).ok_or(Error::BadHint)
}

/// `[|x|]P` for the curve parameter `x`, by 63 doublings and 5 additions.
///
/// The scalar multiplication syscall refuses points outside the subgroup, so it cannot be used.
#[inline(never)]
fn times_curve_x(of: &G2) -> Result<G2, Error> {
    let mut acc = *of;
    for bit in (0..63).rev() {
        acc = add(&acc, &acc)?;
        if CURVE_X >> bit & 1 == 1 {
            acc = add(&acc, of)?;
        }
    }
    Ok(acc)
}

/// RFC 9380 Appendix G.3 `clear_cofactor`. `CURVE_X` is negative, so each `[x]` flips a sign.
#[inline(never)]
fn clear_cofactor(of: &G2) -> Result<G2, Error> {
    let minus_t1 = times_curve_x(of)?;
    let (x, y) = coordinates(of)?;
    let psi = point(x.conjugate() * PSI_X, y.conjugate() * PSI_Y);
    let (x, y) = coordinates(&add(of, of)?)?;
    let doubled = point(
        Fp2 {
            c0: x.c0 * PSI2_X,
            c1: x.c1 * PSI2_X,
        },
        -y,
    );
    let t3 = sub(&doubled, &psi)?;
    let minus_t2 = times_curve_x(&sub(&psi, &minus_t1)?)?;
    sub(&add(&sub(&t3, &minus_t2)?, &minus_t1)?, of)
}

/// Both field elements of a message as points of the twist.
#[inline(never)]
fn map(message: &[u8; 32], hints: &[u8; HINT_LEN]) -> Result<[G2; 2], Error> {
    let maps = hash_to_field(message).map(Swu::new);
    let inverse = inverses([maps[0].denominator, maps[1].denominator], hint(hints, 0)?)?;
    let first = maps[0].point(inverse[0], hint(hints, 1)?)?;
    let second = maps[1].point(inverse[1], hint(hints, 2)?)?;
    let below = [
        isogeny_denominators(first.0),
        isogeny_denominators(second.0),
    ];
    let inverse = inverses(below.map(|(x_den, y_den)| x_den * y_den), hint(hints, 3)?)?;
    Ok([
        isogeny(first, below[0], inverse[0]),
        isogeny(second, below[1], inverse[1]),
    ])
}

/// `hash_to_G2(message)` under [`DST_SIG`].
///
/// With `d_i` the denominator of the simplified SWU map for field element `i` (one where it is
/// zero) and `e_i` the product of the two isogeny denominators, the hints are `1/(d_0·d_1)`, the
/// square root for each field element, and `1/(e_0·e_1)`.
///
/// # Errors
///
/// [`Error::BadHint`] if any hint is not the value the map needs.
#[inline(never)]
pub fn hash_to_g2(message: &[u8; 32], hints: &[u8; HINT_LEN]) -> Result<G2, Error> {
    let [first, second] = map(message, hints)?;
    clear_cofactor(&add(&first, &second)?)
}

/// The hints of [`hash_to_g2`], as a wallet or relayer computes them.
#[cfg(not(target_os = "solana"))]
pub mod hints {
    use super::{curve, hash_to_field, isogeny_denominators, Swu, B_OVER_ZA, HINT_LEN};
    use crate::{
        constants::{MINUS_B_OVER_A, P},
        field::{Fp, Fp2},
    };

    fn power(base: Fp, exponent: [u64; 6]) -> Fp {
        let mut out = Fp::ONE;
        for word in exponent.iter().rev() {
            for bit in (0..64).rev() {
                out = out * out;
                if word >> bit & 1 == 1 {
                    out = out * base;
                }
            }
        }
        out
    }

    fn inverse(value: Fp) -> Fp {
        let mut exponent = P;
        exponent[0] -= 2;
        power(value, exponent)
    }

    /// A square root in the base field, whose modulus is 3 modulo 4.
    fn root(value: Fp) -> Option<Fp> {
        let mut exponent = P;
        exponent[0] += 1;
        let exponent = std::array::from_fn(|index| {
            exponent[index] >> 2 | exponent.get(index + 1).map_or(0, |next| next << 62)
        });
        let root = power(value, exponent);
        (root * root == value).then_some(root)
    }

    fn inverse2(value: Fp2) -> Fp2 {
        let norm = inverse(value.c0 * value.c0 + value.c1 * value.c1);
        Fp2 {
            c0: value.c0 * norm,
            c1: -(value.c1 * norm),
        }
    }

    fn root2(value: Fp2) -> Option<Fp2> {
        if value.c1.is_zero() {
            return root(value.c0)
                .map(|c0| Fp2 { c0, c1: Fp::ZERO })
                .or_else(|| root(-value.c0).map(|c1| Fp2 { c0: Fp::ZERO, c1 }));
        }
        let norm = root(value.c0 * value.c0 + value.c1 * value.c1)?;
        let half = inverse(Fp::ONE + Fp::ONE);
        let c0 = [norm, -norm]
            .into_iter()
            .find_map(|norm| root((value.c0 + norm) * half))?;
        Some(Fp2 {
            c0,
            c1: value.c1 * half * inverse(c0),
        })
    }

    /// The mapped `x` on the isogenous curve and a square root of its curve equation.
    fn solve(map: &Swu) -> Option<(Fp2, Fp2)> {
        let x = if map.exceptional {
            B_OVER_ZA
        } else {
            MINUS_B_OVER_A * (Fp2::ONE + inverse2(map.denominator))
        };
        [x, map.t * x]
            .into_iter()
            .find_map(|x| Some((x, root2(curve(x))?)))
    }

    /// The hints for one commit message. `None` only for a message that has no usable hints, which
    /// happens with a probability near `2^-380`.
    #[must_use]
    pub fn for_message(message: &[u8; 32]) -> Option<[u8; HINT_LEN]> {
        let maps = hash_to_field(message).map(Swu::new);
        let (first, second) = (solve(&maps[0])?, solve(&maps[1])?);
        let below = [first.0, second.0].map(|x| {
            let (x_den, y_den) = isogeny_denominators(x);
            x_den * y_den
        });
        let product = below[0] * below[1];
        if product.is_zero() {
            return None;
        }
        let values = [
            inverse2(maps[0].denominator * maps[1].denominator),
            first.1,
            second.1,
            inverse2(product),
        ];
        let mut out = [0_u8; HINT_LEN];
        for (bytes, value) in out.as_chunks_mut::<96>().0.iter_mut().zip(values) {
            bytes.copy_from_slice(&value.to_be_bytes());
        }
        Some(out)
    }
}
