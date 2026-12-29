//! Reversed address generating polynomial for all 38 public projections.
//! Address digits use low-first widths 8,6,6. A zero bit at position j
//! contributes p[j] = t[group]^(2^local_bit), a one bit contributes 1.
//! A free bit summed with its Boolean weights contributes
//! d[j] = z[j] + (1-z[j]) p[j]. No challenge inverse is needed.
use super::*;

// Roots 0 and 1 use depth 1 and high indices 0 and 1. Each depth
// i=1..18 contributes the next two roots, with high indices 2 and 3.
// At that step the previous sum is extended by a fixed zero at i+1.
// The new roots fix i+1 to one. Both use the same lower-i product.
pub(super) fn address(b: &mut B, z: &[X; 20], alpha: &[X; 38], t: [X; 3]) -> X {
    let one = b.one_extension();
    let mut p = [one; 20];
    for (start, end, first) in [(0, 8, t[0]), (8, 14, t[1]), (14, 20, t[2])] {
        p[start] = first;
        for j in start + 1..end {
            p[j] = b.mul_extension(p[j - 1], p[j - 1]);
        }
    }
    let mut prefix = one;
    let mut acc = b.mul_add_extension(alpha[0], p[1], alpha[1]);
    for i in 1..=18 {
        let left = b.sub_extension(one, z[i - 1]);
        let d = b.mul_add_extension(left, p[i - 1], z[i - 1]);
        prefix = b.mul_extension(prefix, d);
        let new = b.mul_add_extension(alpha[2 * i], p[i], alpha[2 * i + 1]);
        if i == 1 {
            let both = b.mul_add_extension(acc, p[2], new);
            acc = b.mul_extension(prefix, both);
        } else {
            let old = b.mul_extension(acc, p[i + 1]);
            acc = b.mul_add_extension(prefix, new, old);
        }
    }
    acc
}

// Independent closed form. Bits i and i+1 are fixed by the two-bit
// bucket index and the suffix above them is all zeros.
pub(super) fn native(z: &[E; 20], alpha: &[E; 38], t: [E; 3]) -> E {
    let p: [E; 20] = std::array::from_fn(|j| {
        let (v, bit) = match j {
            0..8 => (t[0], j),
            8..14 => (t[1], j - 8),
            _ => (t[2], j - 14),
        };
        v.exp_u64(1u64 << bit)
    });
    let mut total = E::ZERO;
    for (j, &a) in alpha.iter().enumerate() {
        let i = (j / 2).max(1);
        let high = if j < 4 { j } else { 2 + j % 2 };
        let mut value = a;
        for k in 0..i {
            value *= z[k] + (E::ONE - z[k]) * p[k];
        }
        for (k, &x) in p[i..].iter().enumerate() {
            if (high >> k) & 1 == 0 {
                value *= x;
            }
        }
        total += value;
    }
    total
}

// The source indices are unchanged by padding the linked Receive.
// Sentinels equal SOURCE and carry no weight. Repeated labels at the
// last two source indices are real contributions, even inside guard pads.
const SOURCE: usize = 983_704;
const FIRST: usize = SOURCE - 2 * MASKS;
const _: () = assert!(D * R + W == MASKS && MASKS == 173);

fn bucket(a: usize) -> (usize, usize, usize) {
    let depth = (a.max(4).ilog2() - 1) as usize;
    let j = 2 * (depth - 1) + (a >> depth);
    (j, depth, a & ((1usize << depth) - 1))
}

pub(super) fn native_tail(
    r: &[E; R],
    beta: &[E; R],
    gamma: &[E; W],
    z: &[E; 20],
) -> Result<[E; 38]> {
    let omega = QuadraticExtension([F::ZERO, F::ONE]);
    let last: E = r.iter().copied().product();
    let mut out = [E::ZERO; 38];
    let map = point::source_map()?;
    ensure!(map.len() == 1 << 20);
    for (a, v) in map.into_iter().enumerate() {
        if !(FIRST..SOURCE).contains(&v) {
            continue;
        }
        let k = (v - FIRST) / 2;
        let value = if k < R * D {
            // The degree-eight term shares the linear mask in the first eight rounds.
            let exp = if k / D < 8 && k % D == D - 1 {
                1
            } else {
                k % D + 1
            };
            r[k / D].exp_u64(exp as u64) - beta[k / D]
        } else {
            last * gamma[k - R * D]
        };
        let (j, d, low) = bucket(a);
        let mut w = if (v - FIRST) % 2 == 0 {
            value
        } else {
            omega * value
        };
        for (i, &u) in z[..d].iter().enumerate() {
            w *= if low >> i & 1 == 0 { E::ONE - u } else { u };
        }
        out[j] += w;
    }
    Ok(out)
}

// Fold the sparse, sorted leaves one axis at a time. The anchor labels
// use ordinary low/high branches. A full pair (x,ωx) with aligned
// addresses is replaced by x(1-z_0+ωz_0), with a single shared factor.
pub(super) fn tail(
    b: &mut B,
    r: &[X; R],
    beta: &[X; R],
    gamma: &[X; W],
    z: &[X; 20],
) -> Result<[X; 38]> {
    let one = b.one_extension();
    let zero = b.zero_extension();
    let omega = b.constant_extension(QuadraticExtension([F::ZERO, F::ONE]));
    let om: [X; 18] = std::array::from_fn(|i| b.sub_extension(one, z[i]));
    let pair = b.mul_add_extension(omega, z[0], om[0]);
    let mut last = one;
    let mut weights = Vec::with_capacity(MASKS);
    for (i, (&x, &offset)) in r.iter().zip(beta).enumerate() {
        last = b.mul_extension(last, x);
        let mut power = one;
        for j in 0..D {
            if i < 8 && j == D - 1 {
                // Exactly the first mask coefficient of this same round.
                weights.push(weights[i * D]);
            } else {
                power = b.mul_extension(power, x);
                weights.push(b.sub_extension(power, offset));
            }
        }
    }
    weights.extend(gamma.iter().map(|&x| b.mul_extension(last, x)));
    ensure!(weights.len() == MASKS);
    let mut leaves: [Vec<(usize, usize)>; 38] = std::array::from_fn(|_| Vec::new());
    let map = point::source_map()?;
    ensure!(map.len() == 1 << 20);
    for (a, v) in map.into_iter().enumerate() {
        if (FIRST..SOURCE).contains(&v) {
            let (j, _, low) = bucket(a);
            leaves[j].push((low, v - FIRST));
        }
    }
    Ok(std::array::from_fn(|j| {
        let depth = (j / 2).max(1);
        let slots = &leaves[j];
        let mut cells = Vec::with_capacity(slots.len());
        let get = |b: &mut B, v: usize| {
            if v & 1 == 0 {
                weights[v / 2]
            } else {
                b.mul_extension(omega, weights[v / 2])
            }
        };
        let mut i = 0;
        while i < slots.len() {
            let (k, v) = slots[i];
            i += 1;
            let x = if k & 1 == 1 {
                let y = get(b, v);
                b.mul_extension(y, z[0])
            } else if i < slots.len() && slots[i].0 == k + 1 {
                let w = slots[i].1;
                i += 1;
                if v == w {
                    get(b, v)
                } else if v & 1 == 0 && w == v + 1 {
                    b.mul_extension(pair, weights[v / 2])
                } else {
                    let low = get(b, v);
                    let high = get(b, w);
                    let diff = b.sub_extension(high, low);
                    b.mul_add_extension(diff, z[0], low)
                }
            } else {
                let y = get(b, v);
                b.mul_extension(y, om[0])
            };
            cells.push((k >> 1, x));
        }
        for axis in 1..depth {
            let (mut src, mut dst) = (0, 0);
            while src < cells.len() {
                let (k, x) = cells[src];
                src += 1;
                let u = if k & 1 == 1 {
                    b.mul_extension(x, z[axis])
                } else if src < cells.len() && cells[src].0 == k + 1 {
                    let y = cells[src].1;
                    src += 1;
                    let d = b.sub_extension(y, x);
                    b.mul_add_extension(d, z[axis], x)
                } else {
                    b.mul_extension(x, om[axis])
                };
                cells[dst] = (k >> 1, u);
                dst += 1;
            }
            cells.truncate(dst);
        }
        match cells.as_slice() {
            [] => zero,
            [(0, x)] => *x,
            _ => unreachable!("bucket did not fold to one root"),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evaluate by enumerating every address. Precompute the direct
    // digit powers and low-bit weights separately from the factored code.
    #[test]
    fn reversed_8_6_6_all_bucket_directions() {
        let z: [E; 20] = std::array::from_fn(|j| {
            QuadraticExtension([
                F::from_canonical_usize(5 + j),
                F::from_canonical_usize(19 + 3 * j),
            ])
        });
        let t = [z[18], z[7], z[3]];
        let powers: [[E; 256]; 3] = t.map(|x| std::array::from_fn(|k| x.exp_u64(k as u64)));
        let mut want = [E::ZERO; 38];
        let mut low = vec![E::ONE];
        for i in 1..=18 {
            let half = low.len();
            low.resize(2 * half, E::ZERO);
            for k in 0..half {
                let upper = low[k] * z[i - 1];
                low[half + k] = upper;
                low[k] -= upper;
            }
            for h in (if i == 1 { 0 } else { 2 })..4 {
                let j = 2 * (i - 1) + h;
                for (k, &x) in low.iter().enumerate() {
                    let a = (h << i) + k;
                    want[j] += x
                        * powers[0][255 - (a & 255)]
                        * powers[1][63 - ((a >> 8) & 63)]
                        * powers[2][63 - (a >> 14)];
                }
            }
        }
        for j in 0..38 {
            let mut alpha = [E::ZERO; 38];
            alpha[j] = E::ONE;
            assert_eq!(native(&z, &alpha, t), want[j]);
        }
        let alpha = std::array::from_fn(|j| z[j % 20] + E::from_canonical_usize(j));
        let reference: E = want.into_iter().zip(alpha).map(|(x, a)| x * a).sum();
        assert_eq!(native(&z, &alpha, t), reference);
        // With zero challenges only the highest address survives.
        assert_eq!(
            native(&z, &alpha, [E::ZERO; 3]),
            alpha[37] * z[..18].iter().copied().product::<E>()
        );
    }

    #[test]
    fn paired_mask_rounds_end_at_eight() -> Result<()> {
        let r = std::array::from_fn(|i| E::from_canonical_usize(i + 3));
        let beta = [E::ONE; R];
        let gamma = [E::ZERO; W];
        let map = point::source_map()?;
        // The 120 mask pairs occupy contiguous addresses near the end
        // of bucket 37. Select the real limb of each final mask in turn.
        let mut positions = [None; R];
        for (a, &id) in map.iter().enumerate() {
            if (FIRST..FIRST + 2 * D * R).contains(&id) && (id - FIRST) % (2 * D) == 2 * (D - 1) {
                positions[(id - FIRST) / (2 * D)] = Some(a);
            }
        }
        // A single non-Boolean z evaluates all 15 rounds, including
        // the two rounds immediately adjacent to the mode change.
        let z = std::array::from_fn(|i| E::from_canonical_usize(i + 2));
        let mut expected = E::ZERO;
        let omega = QuadraticExtension([F::ZERO, F::ONE]);
        for i in 0..R {
            let last = positions[i].expect("mask pair in map");
            for j in 0..D {
                let addr = last - 2 * (D - 1 - j);
                assert_eq!(map[addr], FIRST + 2 * (D * i + j));
                assert_eq!(map[addr + 1], map[addr] + 1);
                assert_eq!(addr >> 18, 3);
                let d = match (i, j) {
                    (0..=7, 7) => r[i],
                    _ => r[i].exp_u64((j + 1) as u64),
                } - E::ONE;
                for (k, scale) in [(addr, E::ONE), (addr + 1, omega)] {
                    let w: E = z[..18]
                        .iter()
                        .enumerate()
                        .map(|(bit, &v)| if k >> bit & 1 == 0 { E::ONE - v } else { v })
                        .product();
                    expected += d * scale * w;
                }
            }
        }
        let mut want = [E::ZERO; 38];
        want[37] = expected;
        assert_eq!(native_tail(&r, &beta, &gamma, &z)?, want);
        Ok(())
    }
}
