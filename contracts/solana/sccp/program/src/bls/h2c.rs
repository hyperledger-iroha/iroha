//! `hash_to_curve` of RFC 9380 for `BLS12381G2_XMD:SHA-256_SSWU_RO_` under `DST_SIG`.
//!
//! No syscall maps to the curve. The program runs the map itself and takes the two square roots
//! and one inverse from the relayer, because checking them costs a few multiplications while
//! computing them would not fit in a transaction. The map has one correct result, so a hint can
//! make verification fail but cannot select another point:
//!
//! * `y'^2 = g(x)` has a solution for exactly one of the two SSWU candidates, because
//!   `g(x2) = (Z u^2)^3 g(x1)` and `Z` is not a square. The exceptional inputs where that
//!   argument fails (`tv1 = 0` or `g(x1) = 0`, probability about `2^-760`) are refused.
//! * the sign of `y'` is taken from `sgn0(u)` and not from the hint.
//! * the inverse is checked by one multiplication.
use super::{
    constants::*,
    curve::{G2, g2_add, g2_sub},
    fp::{Fp, Fp2},
};
use solana_sha256_hasher::hashv;

/// `DST_SIG ‖ I2OSP(len(DST_SIG), 1)`.
pub const DST_PRIME: &[u8; 44] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_\x2b";
/// `y'_0 ‖ y'_1 ‖ inverse`, each an `Fp2` of 96 little-endian bytes.
pub const HINT_LEN: usize = 288;

/// `expand_message_xmd(msg, DST_SIG, 256)`.
pub fn expand_message(message: &[u8; 32]) -> [u8; 256] {
    let b0 = hashv(&[&[0u8; 64], message, &[1, 0, 0], DST_PRIME]).to_bytes();
    let mut out = [0u8; 256];
    let mut previous = [0u8; 32];
    for (i, block) in out.chunks_exact_mut(32).enumerate() {
        for (p, b) in previous.iter_mut().zip(b0) {
            *p ^= b;
        }
        previous = hashv(&[&previous, &[i as u8 + 1], DST_PRIME]).to_bytes();
        block.copy_from_slice(&previous);
    }
    out
}

/// `hash_to_field` for two `Fp2` elements.
pub fn hash_to_field(message: &[u8; 32]) -> [Fp2; 2] {
    let uniform = expand_message(message);
    let element = |i: usize| {
        let mut wide = [0u8; 64];
        wide.copy_from_slice(&uniform[64 * i..64 * (i + 1)]);
        Fp::from_be_wide(&wide)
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

/// The two SSWU candidates for one field element, as fractions over a common denominator.
pub struct Candidates {
    /// `x1 = n1 / d` and `x2 = n2 / d`.
    pub n1: Fp2,
    pub n2: Fp2,
    pub d: Fp2,
    pub d2: Fp2,
    pub d3: Fp2,
    /// `g(x1) = g1 / d^3` and `g(x2) = g2 / d^3`.
    pub g1: Fp2,
    pub g2: Fp2,
}

#[inline(never)]
pub fn candidates(u: &Fp2) -> Option<Candidates> {
    // Z = -(2 + I).
    let u2 = u.sqr();
    let z_u2 = Fp2 {
        c0: u2.c1.sub(&u2.c0.add(&u2.c0)),
        c1: u2.c0.add(&u2.c1.add(&u2.c1)).neg(),
    };
    let z2_u4 = z_u2.sqr();
    let tv1 = z2_u4.add(&z_u2);
    if tv1.is_zero() {
        return None;
    }
    // x1 = -B (tv1 + 1) / (A tv1)
    let n1 = SSWU_B.mul(&tv1.add(&Fp2::ONE)).neg();
    let d = SSWU_A.mul(&tv1);
    let d2 = d.sqr();
    let d3 = d2.mul(&d);
    let g1 = Fp2::sum_of_products(&[(&n1.sqr().add(&SSWU_A.mul(&d2)), &n1), (&SSWU_B, &d3)]);
    if g1.is_zero() {
        return None;
    }
    let n2 = z_u2.mul(&n1);
    let g2 = z2_u4.mul(&z_u2).mul(&g1);
    Some(Candidates {
        n1,
        n2,
        d,
        d2,
        d3,
        g1,
        g2,
    })
}

/// A point of `E2` before the division: `x = xn / xd`, `y = yn / yd`.
pub struct Mapped {
    pub xn: Fp2,
    pub xd: Fp2,
    pub yn: Fp2,
    pub yd: Fp2,
}

/// SSWU with a hinted root, then the 3-isogeny over homogeneous coordinates.
#[inline(never)]
pub fn map(u: &Fp2, root: &Fp2) -> Option<Box<Mapped>> {
    let c = candidates(u)?;
    let square = root.sqr().mul(&c.d3);
    let n = if square == c.g1 {
        c.n1
    } else if square == c.g2 {
        c.n2
    } else {
        return None;
    };
    let y = if u.sgn0() == root.sgn0() {
        *root
    } else {
        root.neg()
    };
    Some(isogeny(&n, &c, &y))
}

#[inline(never)]
fn isogeny(n: &Fp2, c: &Candidates, y: &Fp2) -> Box<Mapped> {
    let n2 = n.sqr();
    // Monomials of degree three, from n^0 up.
    let m = [c.d3, n.mul(&c.d2), n2.mul(&c.d), n2.mul(n)];
    let cubic = |k: &[Fp2; 4]| {
        Fp2::sum_of_products(&[
            (&k[0], &m[0]),
            (&k[1], &m[1]),
            (&k[2], &m[2]),
            (&k[3], &m[3]),
        ])
    };
    // The denominators are monic. The quadratic one is multiplied by d to reach degree three.
    let xd = Fp2::sum_of_products(&[(&ISO_X_DEN[0], &m[0]), (&ISO_X_DEN[1], &m[1])]).add(&m[2]);
    let yd = Fp2::sum_of_products(&[
        (&ISO_Y_DEN[0], &m[0]),
        (&ISO_Y_DEN[1], &m[1]),
        (&ISO_Y_DEN[2], &m[2]),
    ])
    .add(&m[3]);
    // A stack frame has 4 KiB, so the two mapped points live on the heap.
    Box::new(Mapped {
        xn: cubic(&ISO_X_NUM),
        xd,
        yn: cubic(&ISO_Y_NUM).mul(y),
        yd,
    })
}

/// The product whose inverse is the last hint element.
pub fn denominator(a: &Mapped, b: &Mapped) -> Fp2 {
    a.xd.mul(&a.yd).mul(&b.xd.mul(&b.yd))
}

/// Divide both points with one checked inverse.
#[inline(never)]
fn to_affine(a: &Mapped, b: &Mapped, inverse: &Fp2) -> Option<(G2, G2)> {
    let a_den = a.xd.mul(&a.yd);
    let b_den = b.xd.mul(&b.yd);
    if a_den.mul(&b_den).mul(inverse) != Fp2::ONE {
        return None;
    }
    let a_inv = inverse.mul(&b_den);
    let b_inv = inverse.mul(&a_den);
    let point = |m: &Mapped, inv: &Fp2| {
        let mut out = [0u8; 192];
        m.xn.mul(&m.yd).mul(inv).write_le(&mut out[..96]);
        m.yn.mul(&m.xd).mul(inv).write_le(&mut out[96..]);
        out
    };
    Some((point(a, &a_inv), point(b, &b_inv)))
}

/// The untwist-Frobenius-twist endomorphism.
#[inline(never)]
fn psi(p: &G2) -> Option<G2> {
    let mut out = [0u8; 192];
    Fp2::from_le(&p[..96])?
        .conj()
        .mul(&PSI_X)
        .write_le(&mut out[..96]);
    Fp2::from_le(&p[96..])?
        .conj()
        .mul(&PSI_Y)
        .write_le(&mut out[96..]);
    Some(out)
}

/// `psi(psi(p))`.
#[inline(never)]
fn psi2(p: &G2) -> Option<G2> {
    let mut out = [0u8; 192];
    Fp2::from_le(&p[..96])?
        .mul_fp(&PSI2_X)
        .write_le(&mut out[..96]);
    Fp2::from_le(&p[96..])?.neg().write_le(&mut out[96..]);
    Some(out)
}

/// `[|x|]p` for the curve parameter `x = -0xd201000000010000`.
///
/// The multiplication syscall refuses points outside the subgroup, so this uses additions.
#[inline(never)]
fn mul_by_abs_x(p: &G2) -> Option<G2> {
    let mut acc = *p;
    for bit in (0..63).rev() {
        acc = g2_add(&acc, &acc)?;
        if (0xd201_0000_0001_0000u64 >> bit) & 1 == 1 {
            acc = g2_add(&acc, p)?;
        }
    }
    Some(acc)
}

/// `clear_cofactor` of RFC 9380 appendix G.3: `[h_eff]p` through the endomorphism.
#[inline(never)]
pub fn clear_cofactor(p: &G2) -> Option<G2> {
    // With x negative, t1 = x p = -a and x (t1 + psi p) = -|x| (psi p - a).
    let a = mul_by_abs_x(p)?;
    let psi_p = psi(p)?;
    let t3 = g2_sub(&psi2(&g2_add(p, p)?)?, &psi_p)?;
    let t2 = mul_by_abs_x(&g2_sub(&psi_p, &a)?)?;
    g2_sub(&g2_add(&g2_sub(&t3, &t2)?, &a)?, p)
}

/// The sum of the two mapped points, before the cofactor is cleared.
#[inline(never)]
fn mapped_sum(message: &[u8; 32], hint: &[u8; HINT_LEN]) -> Option<G2> {
    let [u0, u1] = hash_to_field(message);
    let a = map(&u0, &Fp2::from_le(&hint[..96])?)?;
    let b = map(&u1, &Fp2::from_le(&hint[96..192])?)?;
    let (q0, q1) = to_affine(&a, &b, &Fp2::from_le(&hint[192..])?)?;
    g2_add(&q0, &q1)
}

/// `hash_to_G2(message, DST_SIG)`, or `None` for a wrong hint.
#[inline(never)]
pub fn hash_to_g2(message: &[u8; 32], hint: &[u8; HINT_LEN]) -> Option<G2> {
    clear_cofactor(&mapped_sum(message, hint)?)
}
