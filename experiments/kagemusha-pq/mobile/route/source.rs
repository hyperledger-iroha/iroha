//! The fixed-length SHA-384 outer source seal. Same input bytes as gap::source.
//! The eight limbs hold the public hiding commitment. Its private
//! input covers the table and the sender's secret pads and offsets.
use super::sha_gates::{LimbGate, SigmaGate};
use super::*;
use plonky2::iop::target::BoolTarget;

// SHA-384 initial state and SHA-512 round constants from FIPS 180-4.
const IV: [u64; 8] = [
    0xcbbb9d5dc1059ed8,
    0x629a292a367cd507,
    0x9159015a3070dd17,
    0x152fecd8f70e5939,
    0x67332667ffc00b31,
    0x8eb44a8768581511,
    0xdb0c2e0d64f98fa7,
    0x47b5481dbefa4fa4,
];
const ROUND: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];
const LABEL: &[u8; 7] = b"KP/RM/1";
const OFFSETS: [usize; 2] = [0, LimbGate::BITS];
const MASK: u64 = (1u64 << LimbGate::BITS) - 1;
const _: () = assert!(2 * LimbGate::BITS == 64);
#[derive(Clone, Copy)]
struct Word {
    bit: [Target; 64],
    limb: [Target; 2],
}
impl Word {
    fn fixed(b: &mut B, x: u64) -> Self {
        Self {
            bit: from_fn(|i| b.constant_bool((x >> i) & 1 == 1).target),
            limb: OFFSETS.map(|i| b.constant(F::from_canonical_u64((x >> i) & MASK))),
        }
    }
    fn message(b: &mut B, data: &[Target]) -> Self {
        // Bytes in network order with little-endian bits per byte.
        let bit = from_fn(|i| data[i ^ 56]);
        let limb = OFFSETS.map(|i| {
            b.le_sum(
                bit[i..i + LimbGate::BITS]
                    .iter()
                    .copied()
                    .map(BoolTarget::new_unsafe),
            )
        });
        Self { bit, limb }
    }
    fn shrink(&self, i: usize, r: usize, s: usize, k: usize, z: Target) -> [Target; 3] {
        [
            self.bit[(i + r) % 64],
            self.bit[(i + s) % 64],
            self.bit.get(i + k).copied().unwrap_or(z),
        ]
    }
}
// SHA-512 schedule in two 32-bit limbs. For A use
// E' + big_sigma0(A) + Maj(A,B,C) + !D + 1 (mod 2^64).
enum Mix {
    Expand(Word, Word),
    Choose(Word, Word, Word),
    Majority(Word, Word, Word),
    Feed,
}
impl Mix {
    fn partial(&self, b: &mut B, start: usize) -> Target {
        let zero = b.zero();
        let flags = match self {
            Self::Expand(..) => [false, false],
            Self::Choose(..) => [true, false],
            Self::Majority(..) => [false, true],
            Self::Feed => return zero,
        };
        let row = b.add_gate(SigmaGate, flags.map(F::from_bool).to_vec());
        for j in 0..8 {
            let i = start + j;
            let (p, q) = match *self {
                Self::Expand(x, y) => (x.shrink(i, 1, 8, 7, zero), y.shrink(i, 19, 61, 6, zero)),
                Self::Choose(x, y, z) => (
                    [14, 18, 41].map(|a| x.bit[(i + a) % 64]),
                    [x.bit[i], y.bit[i], z.bit[i]],
                ),
                Self::Majority(x, y, z) => (
                    [28, 34, 39].map(|a| x.bit[(i + a) % 64]),
                    [x.bit[i], y.bit[i], z.bit[i]],
                ),
                Self::Feed => unreachable!(),
            };
            for (k, x) in p.into_iter().chain(q).enumerate() {
                b.connect(x, Target::wire(row, 6 * j + k));
            }
        }
        Target::wire(row, 48)
    }
    fn sum(&self, b: &mut B, x: Word, y: Word, z: Word, k: u64) -> Word {
        let zero = b.zero();
        let minus = matches!(self, Self::Majority(..));
        let mut carry = b.constant_bool(minus).target;
        let mut out = Word {
            bit: [zero; 64],
            limb: [zero; 2],
        };
        for (j, offset) in OFFSETS.into_iter().enumerate() {
            let constant = if minus { MASK } else { (k >> offset) & MASK };
            let terms = from_fn::<_, 4, _>(|r| self.partial(b, offset + 8 * r));
            let row = b.add_gate(
                LimbGate,
                vec![F::from_canonical_u64(constant), F::from_bool(minus)],
            );
            for (i, t) in terms
                .into_iter()
                .chain([x.limb[j], y.limb[j], z.limb[j], carry])
                .enumerate()
            {
                b.connect(t, Target::wire(row, i));
            }
            for i in 0..LimbGate::BITS {
                out.bit[offset + i] = Target::wire(row, 8 + i);
            }
            out.limb[j] = Target::wire(row, LimbGate::WORD);
            // Propagate the whole three-bit carry to the high limb. Discard
            // only the final carry above bit 63, as required by SHA-384.
            carry = Target::wire(row, LimbGate::CARRY);
        }
        out
    }
}
fn compress(b: &mut B, state: [Word; 8], block: &[Target]) -> [Word; 8] {
    let zero = Word::fixed(b, 0);
    let mut w = [zero; 80];
    for (word, x) in w.iter_mut().zip(block.chunks_exact(64)) {
        *word = Word::message(b, x);
    }
    for i in 16..80 {
        w[i] = Mix::Expand(w[i - 15], w[i - 2]).sum(b, w[i - 16], w[i - 7], zero, 0);
    }
    let mut s = state;
    for i in 0..80 {
        let [a, x, c, d, e, f, g, h] = s;
        let ne = Mix::Choose(e, f, g).sum(b, h, d, w[i], ROUND[i]);
        let na = Mix::Majority(a, x, c).sum(b, ne, zero, d, 0);
        s = [na, a, x, c, ne, e, f, g];
    }
    from_fn(|i| Mix::Feed.sum(b, s[i], state[i], zero, 0))
}
pub(super) struct Source {
    pub(super) coins: [Target; 29],
    inner: [Target; 8],
    pub(super) pads: [Target; 8],
}
impl Source {
    pub(super) fn build(b: &mut B, active: BoolTarget, expected: [Target; 8]) -> Self {
        let start = b.num_gates();
        let inner = b.add_virtual_target_arr::<8>();
        let pads = b.add_virtual_target_arr::<8>();
        let coins = b.add_virtual_target_arr::<29>();
        let inactive = b.not(active);
        let zero = b.zero();
        let mut input = Vec::with_capacity(3072);
        let byte =
            |b: &mut B, x: u8| from_fn::<_, 8, _>(|i| b.constant_bool((x >> i) & 1 == 1).target);
        for &x in LABEL {
            input.extend(byte(b, x));
        }
        for t in inner.into_iter().chain(pads).chain(coins) {
            let off = b.mul(t, inactive.target);
            b.assert_zero(off);
        }
        for t in inner {
            input.extend(b.split_le(t, 48).into_iter().map(|v| v.target));
            input.extend([zero; 16]);
        }
        for t in pads.into_iter().chain(coins) {
            let bits = b.split_le(t, 64);
            // The high half 0xffffffff permits only zero in the low half in Goldilocks.
            let high = b.le_sum(bits[32..].iter());
            let low = b.le_sum(bits[..32].iter());
            let max = b.constant(F::from_canonical_u32(u32::MAX));
            let full = b.is_equal(high, max);
            let extra = b.mul(full.target, low);
            b.assert_zero(extra);
            input.extend(bits.into_iter().map(|v| v.target));
        }
        let len = (LABEL.len() + (16 + 29) * 8) * 8;
        assert_eq!(input.len(), len);
        input.extend(byte(b, 0x80));
        assert_eq!(input.len() + 128, 3072);
        for x in (len as u128).to_be_bytes() {
            input.extend(byte(b, x));
        }
        let mut state = IV.map(|v| Word::fixed(b, v));
        for block in input.chunks_exact(1024) {
            state = compress(b, state, block);
        }
        for (j, t) in expected.into_iter().enumerate() {
            // Six consecutive bytes per limb in little-endian order.
            let q = b.split_le(t, 48);
            for (i, bit) in q.into_iter().enumerate() {
                let k = 48 * j + i;
                let h = state[k / 64].bit[(k % 64) ^ 56];
                let enabled = b.mul(active.target, h);
                b.connect(enabled, bit.target);
            }
        }
        eprintln!(
            "source_seal gates={} blocks=3 bits=384 pads=8 coins=29",
            b.num_gates() - start
        );
        Self { inner, pads, coins }
    }
    pub(super) fn bind_context(&self, b: &mut B, active: BoolTarget, public: &[Target]) {
        assert_eq!(public.len(), P + 28);
        let mut fs = RcFs::new(b);
        for &x in gap::shift::DOMAIN {
            fs.observe_element(b.constant(F::from_canonical_u8(x)));
        }
        fs.observe_elements(public);
        fs.observe_elements(&self.inner);
        for &v in self.pads.iter().chain(&self.coins) {
            let x = fs.get_challenge(b);
            let value = b.mul(active.target, x);
            b.connect(value, v);
        }
    }
    pub(super) fn assign(
        &self,
        pw: &mut PartialWitness<F>,
        inner: &[F; 8],
        pads: &[F; 8],
        coins: &[F; 29],
    ) -> Result<()> {
        pw.set_target_arr(&self.inner, inner)?;
        pw.set_target_arr(&self.pads, pads)?;
        pw.set_target_arr(&self.coins, coins)?;
        Ok(())
    }
}

#[test]
fn full_word_carry_borrow_and_wrap() -> Result<()> {
    let mut b = route_builder();
    let zero = Word::fixed(&mut b, 0);
    let one = Word::fixed(&mut b, 1);
    let half = Word::fixed(&mut b, u64::from(u32::MAX));
    let full = Word::fixed(&mut b, u64::MAX);
    let top = Word::fixed(&mut b, 1u64 << 32);
    let before = b.num_gates();
    let cases = [
        (Mix::Feed.sum(&mut b, half, one, zero, 0), 1u64 << 32),
        (Mix::Feed.sum(&mut b, full, one, zero, 0), 0),
        (
            Mix::Majority(zero, zero, zero).sum(&mut b, top, zero, one, 0),
            u64::from(u32::MAX),
        ),
        (
            Mix::Majority(zero, zero, zero).sum(&mut b, zero, zero, one, 0),
            u64::MAX,
        ),
        // Both sigma outputs and all four addends are all ones. The
        // low-limb sum carries five across the 32-bit boundary.
        (
            Mix::Choose(full, full, full).sum(&mut b, full, full, full, u64::MAX),
            u64::MAX - 5,
        ),
    ];
    ensure!(b.num_gates() - before == 2 * 2 + 3 * (8 + 2));
    let data = b.build::<Config>();
    let w = generate_partial_witness::<F, Config, 2>(
        PartialWitness::new(),
        &data.prover_only,
        &data.common,
    )?;
    for (word, expected) in cases {
        for (i, bit) in word.bit.into_iter().enumerate() {
            ensure!(w.get_target(bit) == F::from_bool((expected >> i) & 1 != 0));
        }
        for (limb, offset) in word.limb.into_iter().zip([0, 32]) {
            ensure!(w.get_target(limb) == F::from_canonical_u32((expected >> offset) as u32));
        }
    }
    Ok(())
}

#[test]
fn source_bytes_match_native() -> Result<()> {
    let mut b = route_builder();
    let flag = b.add_virtual_bool_target_safe();
    let expected = b.add_virtual_target_arr();
    let source = Source::build(&mut b, flag, expected);
    let data = b.build::<Config>();
    let inner = from_fn(|i| F::from_canonical_u64(((1u64 << 48) - 1) >> (i * 4)));
    let pads = [
        F::NEG_ONE,
        F::ZERO,
        F::ONE,
        F::TWO,
        F::from_canonical_u64(1 << 47),
        F::from_canonical_u64(1 << 48),
        F::from_canonical_u64(1 << 63),
        F::from_canonical_u64(0x0102030405060708),
    ];
    let coins = from_fn(|i| F::NEG_ONE - F::from_canonical_usize(i));
    let want = gap::source(inner, &pads, &coins);
    let check = |active: bool, h: [F; 8], p: [F; 8], c: [F; 29], out: [F; 8]| -> Result<()> {
        let mut pw = PartialWitness::new();
        pw.set_bool_target(flag, active)?;
        pw.set_target_arr(&expected, &out)?;
        source.assign(&mut pw, &h, &p, &c)?;
        generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
        Ok(())
    };
    check(true, inner, pads, coins, want)?;
    let full = [F::from_canonical_u64((1 << 48) - 1); 8];
    let edges = [
        F::ZERO,
        F::ONE,
        F::from_canonical_u32(u32::MAX),
        F::from_canonical_u64(1 << 32),
        F::from_canonical_u64((1 << 32) + 1),
        F::from_canonical_u64(0xFFFF_FFFE_FFFF_FFFF),
        F::NEG_ONE,
        F::TWO,
    ];
    let offsets = from_fn(|i| edges[i % edges.len()]);
    check(
        true,
        full,
        edges,
        offsets,
        gap::source(full, &edges, &offsets),
    )?;
    for j in 0..29 {
        let mut changed = coins;
        changed[j] += F::ONE;
        ensure!(check(true, inner, pads, changed, want).is_err());
    }
    ensure!(check(false, [F::ZERO; 8], [F::ZERO; 8], coins, [F::ZERO; 8]).is_err());
    check(
        false,
        [F::ZERO; 8],
        [F::ZERO; 8],
        [F::ZERO; 29],
        [F::ZERO; 8],
    )?;
    for j in 0..8 {
        let mut h = inner;
        h[j] -= F::ONE;
        ensure!(check(true, h, pads, coins, want).is_err());
        let mut p = pads;
        p[j] += F::ONE;
        ensure!(check(true, inner, p, coins, want).is_err());
        let mut d = want;
        d[j] = F::from_canonical_u64(d[j].to_canonical_u64() ^ 1);
        ensure!(check(true, inner, pads, coins, d).is_err());
    }
    Ok(())
}

#[test]
fn source_shift_context_matches_enabled_and_disabled_slots() -> Result<()> {
    let mut b = route_builder();
    let flag = b.add_virtual_bool_target_safe();
    let p = b.add_virtual_target_arr::<{ P + 28 }>();
    let h = b.add_virtual_target_arr();
    let source = Source::build(&mut b, flag, h);
    source.bind_context(&mut b, flag, &p);
    let data = b.build::<Config>();
    let public = from_fn::<_, { P + 28 }, _>(|i| F::from_canonical_usize(i + 7));
    let expected = gap::shift::Public::derive(&public, [F::TWO; 8]);
    let run = |active: bool, context: &[F; P + 28]| -> Result<()> {
        let mut pw = PartialWitness::new();
        pw.set_bool_target(flag, active)?;
        pw.set_target_arr(&p, context)?;
        if active {
            pw.set_target_arr(&h, &expected.digest())?;
            source.assign(&mut pw, &expected.inner, &expected.pads, &expected.coins)?;
        } else {
            pw.set_target_arr(&h, &[F::ZERO; 8])?;
            source.assign(&mut pw, &[F::ZERO; 8], &[F::ZERO; 8], &[F::ZERO; 29])?;
        }
        generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
        Ok(())
    };
    run(true, &public)?;
    run(false, &public)?;
    for i in [0, P - 1, P, P + 13, P + 27] {
        let mut changed = public;
        changed[i] += F::ONE;
        ensure!(run(true, &changed).is_err());
    }
    Ok(())
}
