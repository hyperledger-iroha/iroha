//! Sampling and frequency arithmetic for the CPU partition experiment.
use super::super::{
    PolyVec, Q, T1_PACKED_BYTES, VerificationDot, verification_product, verification_t1,
};
use super::*;

/// Expand a strip of the shared equation for the fractional-work benchmark.
/// A short strip must absorb the entire public-key and message chain when
/// assigned to it. Odd row boundaries cannot borrow a neighboring column.
pub(in crate::mldsa) fn fractional_rows<const K: usize, const L: usize>(
    rho: &[u8; 32],
    rows: core::ops::Range<usize>,
    job: Option<(KeyHash<'_>, &[u8])>,
    mut pack: impl FnMut(usize, &[[i32; N]; L]),
) -> [u8; 64] {
    assert!(has_sha3());
    let prefix = matrix_prefix(rho);
    let mut scratch = [[0; N]; 9];
    if K == 8 && rows == (0..2) {
        // A two-row strip with ordinary triples only has one spare
        // pair. Use four pairs with a third lane for the 20 hash blocks.
        let (key, message) = job.expect("leading strip");
        let mu = short_mu_with_head_87(
            key,
            &[],
            message,
            rho,
            scratch.first_chunk_mut().expect("eight entries"),
        );
        pack(0, scratch.first_chunk().expect("first row"));
        // SAFETY: the entry check establishes SHA3 support.
        #[allow(unsafe_code)]
        unsafe {
            keccak_neon::triple::sample(
                &prefix,
                &[0x100, 0x101, 0x102, 0x103, 0x104, 0x105],
                &mut scratch[1..7],
            );
        }
        pack(1, scratch[1..].first_chunk().expect("second row"));
        return mu;
    }
    if rows.len() == 3 {
        if let Some((key, message)) = job {
            assert_eq!((K, L, rows.start), (6, 5, 0));
            // Six trailing entries carry all fifteen remaining blocks.
            let mut hash = key.state;
            let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
            let padding = padded_tail(tail);
            let mut head = [0; KEY_RATE];
            let mut last = [0; KEY_RATE];
            let mut mu = message_blocks(&[], message, &mut head, &mut last);
            mu.key = full;
            mu.key_last = Some(&padding);
            // SAFETY: the entry check covers all four sampling calls.
            #[allow(unsafe_code)]
            unsafe {
                keccak_neon::triple::sample_with_message(
                    &prefix,
                    &mut hash,
                    &mut mu,
                    &[[3, 4], [0x103, 0x104], [0x203, 0x204]],
                    &mut scratch[3..],
                );
                for i in rows {
                    let n = (i << 8) as u64;
                    keccak_neon::triple::sample(
                        &prefix,
                        &[n, n | 1, n | 2],
                        &mut scratch[2 * i..2 * i + 3],
                    );
                    pack(i, scratch[2 * i..].first_chunk().expect("complete row"));
                }
            }
            return digest(&hash);
        }
        for i in rows.clone() {
            pack(i, grouped_row::<L>(&prefix, rows.clone(), i, &mut scratch));
        }
        return [0; 64];
    }
    row_block::<K, L>(rho, rows, job, pack)
}

/// A whole column contains exactly the K/2 independent pairs needed
/// to carry all remaining public-key and short-message blocks.
#[inline]
fn column_with_message<const K: usize>(
    prefix: &State1600,
    first: usize,
    key: KeyHash<'_>,
    message: &[u8],
    out: &mut [[i32; N]; K],
) -> [u8; 64] {
    const { assert!(matches!(K, 4 | 6 | 8)) }
    assert!(has_sha3());
    let mut hash = key.state;
    let (full, tail) = key.rest.as_chunks::<KEY_RATE>();
    let padding = padded_tail(tail);
    let mut head = [0; KEY_RATE];
    let mut last = [0; KEY_RATE];
    let mut mu = message_blocks(&[], message, &mut head, &mut last);
    mu.key = full;
    mu.key_last = Some(&padding);
    let pairs: [[u64; 2]; 4] =
        core::array::from_fn(|pair| [0, 1].map(|lane| (((2 * pair + lane) << 8) | first) as u64));
    // SAFETY: the feature check covers the three-state sampler.
    #[allow(unsafe_code)]
    unsafe {
        keccak_neon::triple::sample_with_message(prefix, &mut hash, &mut mu, &pairs[..K / 2], out);
    }
    digest(&hash)
}

/// Process a column stripe in rectangular blocks of six matrix entries.
/// The optional first column was sampled alongside the message digest.
#[inline]
fn column_rows<const K: usize, const D: usize>(
    prefix: &State1600,
    first: usize,
    lead: Option<&[[i32; N]; K]>,
    mut consume: impl FnMut(usize, [&[i32; N]; D]),
) {
    const { assert!(matches!(K, 4 | 6 | 8) && D >= 1 && D <= 4) }
    assert!(has_sha3());
    let offset = usize::from(lead.is_some());
    let width = D - offset;
    let rows = match width {
        0 | 1 => K,
        3 => 2,
        _ => 3,
    };
    let mut scratch = [[0; N]; 12];
    for base in (0..K).step_by(rows) {
        let count = rows.min(K - base);
        let len = count * width;
        let nonce = |i: usize| {
            (((base + i / width.max(1)) << 8) | (first + offset + i % width.max(1))) as u64
        };
        let (groups, tail) = scratch[..len].as_chunks_mut::<6>();
        for (g, out) in groups.iter_mut().enumerate() {
            let nonces: [u64; 6] = core::array::from_fn(|i| nonce(6 * g + i));
            // SAFETY: the feature check covers the three-state sampler.
            #[allow(unsafe_code)]
            unsafe {
                keccak_neon::triple::sample(prefix, &nonces, out);
            }
        }
        debug_assert!(tail.len().is_multiple_of(2));
        for (p, out) in tail.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let states = [0, 1].map(|i| {
                let mut state = *prefix;
                state[4] |= nonce(6 * groups.len() + 2 * p + i);
                state
            });
            RowPair {
                states,
                coefficients: out.each_mut(),
            }
            .run();
        }
        for local in 0..count {
            let i = base + local;
            let row = core::array::from_fn(|j| {
                if j < offset {
                    &lead.expect("sampled first column")[i]
                } else {
                    &scratch[local * width + j - offset]
                }
            });
            consume(i, row);
        }
    }
}

type Correction<'a> = (&'a [[u8; T1_PACKED_BYTES]], &'a Poly, KeyHash<'a>, &'a [u8]);

/// Compute one stripe of [Â | −t̂₁] · [ẑ | ĉ], scaled by R⁻¹.
/// The stripe owning the correction absorbs tr and μ while sampling
/// its first column. Every other stripe returns a zero digest.
/// Inputs use the usual FIPS-order vec_ntt and verification_challenge.
#[inline]
pub(in crate::mldsa) fn column_product<const K: usize, const D: usize>(
    rho: &[u8; 32],
    first: usize,
    z: &PolyVec<D>,
    correction: Option<Correction<'_>>,
    out: &mut [[i32; N]; K],
) -> [u8; 64] {
    let prefix = matrix_prefix(rho);
    let mut row = core::mem::ManuallyDrop::new(Poly::default());
    if let Some((t1, challenge, key, message)) = correction {
        let mut lead = [[0; N]; K];
        let mu = column_with_message(&prefix, first, key, message, &mut lead);
        column_rows::<K, D>(&prefix, first, Some(&lead), |i, entries| {
            verification_t1(&t1[i], &mut row);
            verification_product(
                &mut row,
                VerificationDot::Resident(entries, z),
                challenge,
                None,
            );
            out[i] = row.coeffs;
        });
        mu
    } else {
        static ZERO: Poly = Poly { coeffs: [0; N] };
        column_rows::<K, D>(&prefix, first, None, |i, entries| {
            verification_product(&mut row, VerificationDot::Resident(entries, z), &ZERO, None);
            out[i] = row.coeffs;
        });
        [0; 64]
    }
}

/// Montgomery reduction is additive modulo q. Each partial has magnitude
/// at most 7,374,362 by the full-dot bound, so the sum fits i32 and
/// |k| ≤ 4. Since 2²³ − q = 8191 the result is at most 2²² + 4·8191
/// in magnitude, strictly within the original inverse-transform bound.
#[inline]
pub(in crate::mldsa) fn merge<const K: usize>(out: &mut Poly, parts: &[[[i32; N]; K]], r: usize) {
    for (i, coeff) in out.coeffs.iter_mut().enumerate() {
        let x = parts.iter().map(|p| p[r][i]).sum::<i32>();
        let k = (x + (1 << 22)) >> 23;
        *coeff = x - k * Q;
    }
}

#[test]
fn centered_sums_match_modular_addition() {
    let mut out = Poly::default();
    const B: i32 = 7_374_362;
    let cases = [-B, -Q / 2, -(1 << 22), -1, 0, 1, Q / 2, 1 << 22, B];
    let parts: [[[i32; N]; 1]; 4] = core::array::from_fn(|a| {
        [core::array::from_fn(|i| {
            cases[if i < cases.len() {
                i
            } else {
                (i * (a + 1)) % cases.len()
            }]
        })]
    });
    for n in 2..=4 {
        merge(&mut out, &parts[..n], 0);
        for (i, &v) in out.coeffs.iter().enumerate() {
            let x = parts[..n].iter().map(|p| p[0][i]).sum::<i32>();
            assert!((x - v) % Q == 0 && v.abs() <= (1 << 22) + 4 * 8191);
        }
    }
}
