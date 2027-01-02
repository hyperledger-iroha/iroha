//! The SIMD-0388 curve syscalls, little-endian and uncompressed.
//!
//! Addition checks that both inputs are on the curve but not that they are in the subgroup.
//! Decompression and the pairing check the subgroup as well.

/// `x ‖ y`, 48 little-endian bytes each.
pub type G1 = [u8; 96];
/// `x.c0 ‖ x.c1 ‖ y.c0 ‖ y.c1`, 48 little-endian bytes each.
pub type G2 = [u8; 192];

/// Coordinates are below `2^381`, so a flag bit in a top byte marks the identity.
pub fn g1_is_identity(p: &G1) -> bool {
    p[47] & 0xe0 != 0 || *p == [0; 96]
}

pub fn g2_is_identity(p: &G2) -> bool {
    p[95] & 0xe0 != 0 || p[47] & 0xe0 != 0 || *p == [0; 192]
}

#[cfg(target_os = "solana")]
mod imp {
    use super::{G1, G2};
    use solana_define_syscall::definitions as sys;

    const PAIRING_LE: u64 = 4;
    const G1_LE: u64 = 5;
    const G2_LE: u64 = 6;
    const G1_BE: u64 = 5 | 0x80;
    const G2_BE: u64 = 6 | 0x80;
    const ADD: u64 = 0;
    const SUB: u64 = 1;

    pub fn g1_add(a: &G1, b: &G1) -> Option<G1> {
        let mut out = [0u8; 96];
        // SAFETY: every pointer covers the fixed size that the syscall reads or writes.
        let code = unsafe {
            sys::sol_curve_group_op(G1_LE, ADD, a.as_ptr(), b.as_ptr(), out.as_mut_ptr())
        };
        (code == 0).then_some(out)
    }

    fn g2_op(op: u64, a: &G2, b: &G2) -> Option<G2> {
        let mut out = [0u8; 192];
        // SAFETY: as above.
        let code =
            unsafe { sys::sol_curve_group_op(G2_LE, op, a.as_ptr(), b.as_ptr(), out.as_mut_ptr()) };
        (code == 0).then_some(out)
    }

    pub fn g2_add(a: &G2, b: &G2) -> Option<G2> {
        g2_op(ADD, a, b)
    }

    pub fn g2_sub(a: &G2, b: &G2) -> Option<G2> {
        g2_op(SUB, a, b)
    }

    pub fn g1_decompress(bytes: &[u8; 48]) -> Option<G1> {
        let mut out = [0u8; 96];
        // SAFETY: as above.
        let code = unsafe { sys::sol_curve_decompress(G1_BE, bytes.as_ptr(), out.as_mut_ptr()) };
        if code != 0 {
            return None;
        }
        out[..48].reverse();
        out[48..].reverse();
        Some(out)
    }

    pub fn g2_decompress(bytes: &[u8; 96]) -> Option<G2> {
        let mut out = [0u8; 192];
        // SAFETY: as above.
        let code = unsafe { sys::sol_curve_decompress(G2_BE, bytes.as_ptr(), out.as_mut_ptr()) };
        if code != 0 {
            return None;
        }
        out[..96].reverse();
        out[96..].reverse();
        Some(out)
    }

    pub fn pairing_is_one(g1: &[G1], g2: &[G2]) -> bool {
        if g1.len() != g2.len() || g1.is_empty() {
            return false;
        }
        let mut out = [0u8; 576];
        // SAFETY: both slices hold `g1.len()` packed points and the output is one Gt element.
        let code = unsafe {
            sys::sol_curve_pairing_map(
                PAIRING_LE,
                g1.len() as u64,
                g1.as_ptr() as *const u8,
                g2.as_ptr() as *const u8,
                out.as_mut_ptr(),
            )
        };
        code == 0 && out[0] == 1 && out[1..].iter().all(|b| *b == 0)
    }
}

#[cfg(all(feature = "host", not(target_os = "solana")))]
mod imp {
    //! The same functions through the validator's own syscall crate.
    use super::{G1, G2};
    use agave_bls12_381::{self as b, Endianness, Version::V0};

    pub fn g1_add(x: &G1, y: &G1) -> Option<G1> {
        b::bls12_381_g1_addition(V0, &b::PodG1Point(*x), &b::PodG1Point(*y), Endianness::LE)
            .map(|p| p.0)
    }

    pub fn g2_add(x: &G2, y: &G2) -> Option<G2> {
        b::bls12_381_g2_addition(V0, &b::PodG2Point(*x), &b::PodG2Point(*y), Endianness::LE)
            .map(|p| p.0)
    }

    pub fn g2_sub(x: &G2, y: &G2) -> Option<G2> {
        b::bls12_381_g2_subtraction(V0, &b::PodG2Point(*x), &b::PodG2Point(*y), Endianness::LE)
            .map(|p| p.0)
    }

    pub fn g1_decompress(bytes: &[u8; 48]) -> Option<G1> {
        let mut out =
            b::bls12_381_g1_decompress(V0, &b::PodG1Compressed(*bytes), Endianness::BE)?.0;
        out[..48].reverse();
        out[48..].reverse();
        Some(out)
    }

    pub fn g2_decompress(bytes: &[u8; 96]) -> Option<G2> {
        let mut out =
            b::bls12_381_g2_decompress(V0, &b::PodG2Compressed(*bytes), Endianness::BE)?.0;
        out[..96].reverse();
        out[96..].reverse();
        Some(out)
    }

    pub fn pairing_is_one(g1: &[G1], g2: &[G2]) -> bool {
        if g1.is_empty() {
            return false;
        }
        let left: Vec<_> = g1.iter().map(|p| b::PodG1Point(*p)).collect();
        let right: Vec<_> = g2.iter().map(|p| b::PodG2Point(*p)).collect();
        b::bls12_381_pairing_map(V0, &left, &right, Endianness::LE)
            .is_some_and(|gt| gt.0[0] == 1 && gt.0[1..].iter().all(|b| *b == 0))
    }
}

#[cfg(all(not(feature = "host"), not(target_os = "solana")))]
mod imp {
    //! A host build without the `host` feature has no curve backend and refuses everything.
    use super::{G1, G2};

    pub fn g1_add(_: &G1, _: &G1) -> Option<G1> {
        None
    }
    pub fn g2_add(_: &G2, _: &G2) -> Option<G2> {
        None
    }
    pub fn g2_sub(_: &G2, _: &G2) -> Option<G2> {
        None
    }
    pub fn g1_decompress(_: &[u8; 48]) -> Option<G1> {
        None
    }
    pub fn g2_decompress(_: &[u8; 96]) -> Option<G2> {
        None
    }
    pub fn pairing_is_one(_: &[G1], _: &[G2]) -> bool {
        false
    }
}

pub use imp::{g1_add, g1_decompress, g2_add, g2_decompress, g2_sub, pairing_is_one};
