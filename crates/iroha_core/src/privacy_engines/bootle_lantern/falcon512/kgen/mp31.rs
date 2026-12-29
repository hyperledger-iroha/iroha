#![allow(non_snake_case)]
#![allow(non_upper_case_globals)]

// ========================================================================
// Low-level computations modulo a small prime.
// ========================================================================

// All mp_*() functions deal with integers modulo a prime p, such that
// 1.34*2^30 < p < 2^31.
//
// The "unsigned representation" of an integer x modulo p is the unique
// matching integer in the [0, p-1] range, with the u32 type.
//
// The "signed representation" of an integer x modulo p is the unique
// matching integer in the [-p/2, p/2] range, with the i32 type.
//
// "Montgomery representation" of x modulo p is the unsigned representation
// of x*2^32 mod p (hence in the [0, p-1] range, and using the u32 type).
//
// Unless otherwise specified:
//   - When a function uses an integer modulo p as operand, it expects it
//     to be provided in unsigned representation. Such operands MUST be in
//     the proper range; overflows are not checked but may lead to incorrect
//     results.
//   - When a function outputs an integer modulo p, it returns it in unsigned
//     representation (and, in particular, in the proper [0, p-1] range).
//
// Montgomery multiplication, given a and b in unsigned representation,
// computes and returns (a*b)/2^32 mod p in unsigned representation. The
// following properties hold:
//   - If a and b are really the Montgomery representations of x and y,
//     respectively, then the returned value is the Mongomery representation
//     of x*y mod p.
//   - If a is the Montgomery representation of x, then the returned value
//     is the unsigned representation of x*b mod p.
//   - If b is the Montgomery representation of b, then the returned value
//     is the unsigned representation of a*y mod p.
//
// For a given value with unsigned representation x, its Montgomery
// representation can be obtained with a Montgomery multiplication of
// x with R2 = 2^64 mod p. In the other direction, if x is the Montgomery
// reprensentation of y, then the unsigned representation of y can be
// obtained by computing the Montgomery multiplication of y with 1.

// Return 0xFFFFFFFF if the top bit of x is 1, 0x00000000 otherwise.
#[inline(always)]
pub(crate) const fn tbmask(x: u32) -> u32 {
    ((x as i32) >> 31) as u32
}

// Given v in the [-(p-1), +(p-1)] range (signed), return x = v mod p.
#[inline(always)]
pub(crate) fn mp_set(v: i32, p: u32) -> u32 {
    let w = v as u32;
    w.wrapping_add(p & tbmask(w))
}

// Given v in the [0, 2*p-1] range (unsigned), return x = v mod p.
#[inline(always)]
pub(crate) fn mp_set_u(v: u32, p: u32) -> u32 {
    let w = v.wrapping_sub(p);
    w.wrapping_add(p & tbmask(w))
}

// Given x (integer modulo p), return its signed normalized value
// (in [-p/2, +p/2]).
#[inline(always)]
pub(crate) fn mp_norm(x: u32, p: u32) -> i32 {
    let c = tbmask(x.wrapping_sub((p + 1) >> 1));
    x.wrapping_sub(p & !c) as i32
}

// Compute R = 2^32 mod p.
#[inline(always)]
pub(crate) fn mp_R(p: u32) -> u32 {
    // Since we assume that 1.34*2^30 < p < 2^31, we have:
    //    2*p < 2^32 < 3*p
    // Hence, 2^32 = 2*p + R with 0 <= R < p.
    // We compute and return R = 2^32 - 2*p
    p.wrapping_neg() << 1
}

// Compute hR = 2^31 mod p.
#[inline(always)]
pub(crate) fn mp_hR(p: u32) -> u32 {
    // Since we assume that 1.34*2^30 < p < 2^31, we have:
    //    p < 2^31 < 2*p
    // Hence, 2^31 = p + hR with 0 <= R < p.
    // We compute and return hR = 2^31 - p
    0x80000000 - p
}

// Compute a + b mod p.
// This function is compatible with Montgomery representation: if a and b
// are the Montgomery representations of x and y, respectively, then this
// returns the Montgomery representation of x + y mod p.
#[inline(always)]
pub(crate) fn mp_add(a: u32, b: u32, p: u32) -> u32 {
    let d = a.wrapping_add(b).wrapping_sub(p);
    d.wrapping_add(p & tbmask(d))
}

// Compute a - b mod p.
// This function is compatible with Montgomery representation: if a and b
// are the Montgomery representations of x and y, respectively, then this
// returns the Montgomery representation of x - y mod p.
#[inline(always)]
pub(crate) fn mp_sub(a: u32, b: u32, p: u32) -> u32 {
    let d = a.wrapping_sub(b);
    d.wrapping_add(p & tbmask(d))
}

// Compute a / 2 mod p.
// This function is compatible with Montgomery representation: if a is the
// Montgomery representation of x, then this returns the Montgomery
// representation of x/2 mod p.
#[inline(always)]
pub(crate) fn mp_half(a: u32, p: u32) -> u32 {
    a.wrapping_add(p & (a & 1).wrapping_neg()) >> 1
}

// Compute a*b/2^32 mod p; parameter p0i is equal to -1/p mod 2^32.
// This is the "Montgomery multiplication".
#[inline(always)]
pub(crate) fn mp_mmul(a: u32, b: u32, p: u32, p0i: u32) -> u32 {
    let z = (a as u64) * (b as u64);
    let w = (z as u32).wrapping_mul(p0i);
    let d = (((z + (w as u64) * (p as u64)) >> 32) as u32).wrapping_sub(p);
    d.wrapping_add(p & tbmask(d))
}

// Compute 2^(31*e) mod p.
// Exponent e is considered non-secret.
#[inline(always)]
pub(crate) fn mp_Rx31(e: u32, p: u32, p0i: u32, R2: u32) -> u32 {
    // Set x <- 2^63 mod p
    let mut x = mp_half(R2, p);
    let mut d = 1;
    let mut e = e;
    loop {
        if (e & 1) != 0 {
            d = mp_mmul(d, x, p, p0i);
        }
        e >>= 1;
        if e == 0 {
            return d;
        }
        x = mp_mmul(x, x, p, p0i);
    }
}

// Compute x/y mod p. If y is not invertible modulo p, then 0 is returned
// (regardless of the value of x).
#[allow(dead_code)]
pub(crate) fn mp_div(x: u32, y: u32, p: u32) -> u32 {
    // We use an extended binary GCD:
    //    Initial state:
    //        a = y    u = x
    //        b = p    v = 0
    //    Invariants:
    //        a*x = u*y mod p
    //        b*x = v*y mod p
    //        b is odd
    //        0 <= u < p
    //        0 <= v < p
    //        0 <= a < p
    //        1 <= b <= p
    //    Each iteration does the following:
    //        if a is odd:
    //            if a < b:
    //                (a, u, b, v) <- (b, v, a, u)
    //            a <- a - b
    //            u <- u - v mod p
    //        a <- a/2
    //        u <- u/2 mod p
    //    We denote len(z) the length (in bits) of the non-negative
    //    integer z. The following properties hold:
    //      - If a != 0 at the start of an iteration, then len(a)+len(b)
    //        is reduced by at least 1 by the iteration.
    //      - If an iteration sets a to 0, then, upon exit of that
    //        iteration, b contains GCD(y, p).
    //      - If a = 0 at the start of an iteration, then a, b, u and v
    //        are unchanged by that iteration (and all subsequent iterations).
    //      - b is always odd, and therefore never equal to zero.
    //    Values x, y and p fit on 31 bits, hence len(a)+len(b) <= 62
    //    initially. Therefore:
    //      - If y is invertible modulo p, then after 60 iterations,
    //        b contains 1, at which point x = v*y mod p; value v is
    //        then the result value.
    //      - If y is not invertible modulo p, then after 60 iterations,
    //        a contains 0 and b contains a value strictly greater than 1.
    let mut a = y;
    let mut b = p;
    let mut u = x;
    let mut v = 0;
    for _ in 0..60 {
        let a_odd = (a & 1).wrapping_neg();
        let swap = tbmask(a.wrapping_sub(b)) & a_odd;
        let t1 = swap & (a ^ b);
        a ^= t1;
        b ^= t1;
        let t2 = swap & (u ^ v);
        u ^= t2;
        v ^= t2;
        a -= a_odd & b;
        u = mp_sub(u, a_odd & v, p);
        a >>= 1;
        u = mp_half(u, p);
    }
    // If b > 1, we want to clear the result. If p is prime, then this
    // can happen only if y = 0, in which case a was 0 all along, and v
    // already contains 0. However, we'd prefer to also support the case
    // of a non-prime modulus, for which we could have a non-zero v at
    // this point.
    v & tbmask(b.wrapping_sub(2))
}

// ========================================================================
// Pre-computed moduli and NTT.
// ========================================================================

// Each modulus is p < 2^31 such that p = 1 mod 2048. The moduli are in
// decreasing order.
//
// Since p = 1 mod 2048, there are 1024 primitive 2048-th roots of 1 modulo
// p, i.e. integers g such that g^1024 = -1 mod p. Value g is one of them,
// and ig is its inverse modulo p. It does not really matter which precise
// root is used here (this does not impact the value of the generated keys);
// in the PRIMES table, value g is obtained by taking x^((p-1)/2048) for the
// smallest x (as an integer in [0, p-1]) which is not a square modulo p.
// Values g and ig are in Montgomery representation.
//
// For each prime p_j = PRIMES[j].p, value s = PRIMES[j].s is the inverse
// of \prod_{i<j} p_i mod p. Value s is used to convert big integers from
// RNS representation to normal representation. s is in Montgomery
// representation.
//
// (The PRIMES table is later on in this file.)
#[derive(Copy, Clone, Debug)]
pub(crate) struct SmallPrime {
    pub(crate) p: u32,   // modulus
    pub(crate) p0i: u32, // -1/p mod 2^32
    pub(crate) R2: u32,  // 2^64 mod p
    pub(crate) g: u32,   // g^1024 = -1 mod p (Mont.)
    pub(crate) ig: u32,  // 1/g mod p (Mont.)
    pub(crate) s: u32,   // inverse mod p of the product of previous primes (Mont.)
}

// The first prime in PRIMES[] has a dedicated name because it is
// used directly in some functions.
pub(crate) const P0: SmallPrime = PRIMES[0];

// REV10 contains the bit-reversal permutation over 10 bits. Generate it at
// compile time so the compiler does not need to parse 1,024 integer literals.
const REV10_LEN: usize = 1024;

const fn reverse_10_bits(mut value: u16) -> u16 {
    let mut reversed = 0;
    let mut bit = 0;
    while bit < 10 {
        reversed = (reversed << 1) | (value & 1);
        value >>= 1;
        bit += 1;
    }
    reversed
}

const fn build_rev10() -> [u16; REV10_LEN] {
    let mut table = [0; REV10_LEN];
    let mut index = 0;
    while index < REV10_LEN {
        table[index] = reverse_10_bits(index as u16);
        index += 1;
    }
    table
}

pub(crate) const REV10: [u16; REV10_LEN] = build_rev10();

const PRIMES_LEN: usize = 308;
const PRIME_FIELD_BYTES: usize = core::mem::size_of::<u32>();
const PRIME_ENTRY_BYTES: usize = 6 * PRIME_FIELD_BYTES;
// Little-endian field values for the pinned Falcon key-generation moduli.
// SHA-256: 0495c14fbcb9413972747b68b677e4cccfcbd4b6224fa3f9f8b155bed4047b6e.
const PRIMES_BYTES: &[u8; PRIMES_LEN * PRIME_ENTRY_BYTES] = include_bytes!("primes_le.bin");

const fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

const fn decode_primes() -> [SmallPrime; PRIMES_LEN] {
    let mut table = [SmallPrime {
        p: 0,
        p0i: 0,
        R2: 0,
        g: 0,
        ig: 0,
        s: 0,
    }; PRIMES_LEN];
    let mut index = 0;
    while index < PRIMES_LEN {
        let offset = index * PRIME_ENTRY_BYTES;
        table[index] = SmallPrime {
            p: read_u32_le(PRIMES_BYTES, offset),
            p0i: read_u32_le(PRIMES_BYTES, offset + PRIME_FIELD_BYTES),
            R2: read_u32_le(PRIMES_BYTES, offset + 2 * PRIME_FIELD_BYTES),
            g: read_u32_le(PRIMES_BYTES, offset + 3 * PRIME_FIELD_BYTES),
            ig: read_u32_le(PRIMES_BYTES, offset + 4 * PRIME_FIELD_BYTES),
            s: read_u32_le(PRIMES_BYTES, offset + 5 * PRIME_FIELD_BYTES),
        };
        index += 1;
    }
    table
}

pub(crate) const PRIMES: [SmallPrime; PRIMES_LEN] = decode_primes();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_rev10_matches_the_bit_reversal_definition() {
        for (index, value) in REV10.iter().enumerate() {
            assert_eq!(*value, reverse_10_bits(index as u16));
        }
        assert_eq!(
            (REV10[0], REV10[1], REV10[2], REV10[1023]),
            (0, 512, 256, 1023)
        );
    }

    #[test]
    fn embedded_primes_preserve_pinned_field_values() {
        for (index, prime) in PRIMES.iter().enumerate() {
            let offset = index * PRIME_ENTRY_BYTES;
            for (field_index, field) in [prime.p, prime.p0i, prime.R2, prime.g, prime.ig, prime.s]
                .into_iter()
                .enumerate()
            {
                let field_offset = offset + field_index * PRIME_FIELD_BYTES;
                assert_eq!(
                    field.to_le_bytes(),
                    PRIMES_BYTES[field_offset..field_offset + PRIME_FIELD_BYTES]
                );
            }
        }
        let first = PRIMES[0];
        assert_eq!(
            (first.p, first.p0i, first.R2, first.g, first.ig, first.s),
            (
                2_147_473_409,
                2_042_615_807,
                419_348_484,
                1_790_111_537,
                786_166_065,
                20_478
            )
        );
        let last = PRIMES[PRIMES_LEN - 1];
        assert_eq!(
            (last.p, last.p0i, last.R2, last.g, last.ig, last.s),
            (
                2_140_653_569,
                4_082_616_319,
                1_285_628_803,
                80_889_460,
                220_865_202,
                1_452_802_925
            )
        );
    }
}
