//! Final multiplier for two carried routing claims. Six digit widths are
//! 7, 7, 7, 8, 6, 6 in low-first order. No challenge is inverted.
//! The incoming values at offset 6 are accounted for in the initial claim.
use super::*;

const WIDTHS: [usize; 6] = [7, 7, 7, 8, 6, 6];

// After removing the common t[4] factor, entry k in the replaced
// region has exponent 255-k. The first segment shares its scalar η.
fn replacement(b: &mut B, public: &[Target], mix: &[X; 54], powers: &[X; 8]) -> X {
    assert!(public.len() < 192);
    let t = powers[0];
    let mut statement = b.one_extension();
    for &x in public {
        let y = b.convert_to_ext(x);
        statement = b.mul_add_extension(statement, t, y);
    }
    let mut low = b.mul_extension(mix[38], statement);
    let mut high = mix[39];
    for &x in &mix[40..52] {
        high = b.mul_add_extension(high, t, x);
    }
    // Position the first segment immediately before the coefficients
    // starting at index 192. Include the leading digit of that segment
    // in the shift to its final exponent at index 204.
    for (i, &x) in powers[..8].iter().enumerate() {
        if (204 - public.len()) >> i & 1 == 1 {
            low = b.mul_extension(low, x);
        }
    }
    let mut value = b.add_extension(low, high);
    for (i, &x) in powers[..8].iter().enumerate() {
        if (255usize - 204) >> i & 1 == 1 {
            value = b.mul_extension(value, x);
        }
    }
    value
}

pub(super) fn coefficient(
    b: &mut B,
    r: &[X; R],
    gamma: &[X; W],
    z: &[X; 20],
    incoming: &[[X; 7]; 2],
    public: &[Target],
    mix: &[X; 54],
    t: [X; 6],
) -> X {
    let one = b.one_extension();
    let mut powers = [[one; 8]; 6];
    let mut terms = [mix[52], mix[53]];
    for j in 0..6 {
        let mut prev = [incoming[0][j], incoming[1][j]];
        let mut u = t[j];
        for k in 0..WIDTHS[j] {
            if k > 0 {
                u = b.mul_extension(u, u);
                for v in &mut prev {
                    *v = b.mul_extension(*v, *v);
                }
            }
            powers[j][k] = u;
            for i in 0..2 {
                let factor = b.add_extension(prev[i], u);
                terms[i] = b.mul_extension(terms[i], factor);
            }
        }
    }
    let inherited = b.add_extension(terms[0], terms[1]);
    // Wire polynomial is 1 + Σ_{j<53} γ_j t0^(63-j).
    let mut rowwire = gamma[0];
    for &g in &gamma[1..] {
        rowwire = b.mul_add_extension(rowwire, t[0], g);
    }
    let shift = b.mul_extension(powers[0][3], powers[0][1]); // exponent 10
    rowwire = b.mul_extension(rowwire, shift);
    rowwire = b.mul_add_extension(rowwire, t[0], one); // exponent 11
    for (i, &x) in r.iter().enumerate() {
        let bit = 6 + i;
        let v = powers[bit / 7][bit % 7];
        let left = b.sub_extension(one, x);
        let factor = b.mul_add_extension(left, v, x);
        rowwire = b.mul_extension(rowwire, factor);
    }
    let alpha: &[X; 38] = mix[..38].try_into().expect("fixed bucket count");
    let original = address::address(b, z, alpha, [t[3], t[4], t[5]]);
    let window = replacement(b, public, mix, &powers[3]);
    // The whole window is in bucket 37. Address bits 9..=19 are
    // fixed high, bit 8 is zero, and only bits 0..7 vary. The original
    // bucket basis uses bits below depth 18.
    let mut prior = mix[37];
    for i in 0..8 {
        let left = b.sub_extension(one, z[i]);
        let factor = b.mul_add_extension(left, powers[3][i], z[i]);
        prior = b.mul_extension(prior, factor);
    }
    let low = b.sub_extension(one, z[8]);
    prior = b.mul_extension(prior, low);
    for &x in &z[9..18] {
        prior = b.mul_extension(prior, x);
    }
    let delta = b.sub_extension(window, prior);
    let routed = b.mul_add_extension(delta, t[4], original);
    b.mul_add_extension(rowwire, routed, inherited)
}

// Direct powers and explicit replaced-region summation, independent of
// the circuit's Horner shifts and of the factored subtraction above.
pub(super) fn native(
    r: &[E; R],
    gamma: &[E; W],
    z: &[E; 20],
    incoming: &[[E; 7]; 2],
    public: &[F],
    mix: &[E; 54],
    t: [E; 6],
) -> E {
    assert!(public.len() < 192);
    let mut rowwire = E::ONE;
    for (j, &g) in gamma.iter().enumerate() {
        rowwire += g * t[0].exp_u64((63 - j) as u64);
    }
    for (i, &x) in r.iter().enumerate() {
        let v = match i {
            0 => t[0].exp_u64(64),
            1..=7 => t[1].exp_u64(1u64 << (i - 1)),
            _ => t[2].exp_u64(1u64 << (i - 8)),
        };
        rowwire *= x + (E::ONE - x) * v;
    }
    let alpha: &[E; 38] = mix[..38].try_into().expect("fixed bucket count");
    let mut routed = address::native(z, alpha, [t[3], t[4], t[5]]);
    const BASE: usize = (1 << 20) - 512;
    for k in 0..256 {
        let new = if k == 0 {
            mix[38]
        } else if k <= public.len() {
            mix[38] * E::from(public[k - 1])
        } else if (192..205).contains(&k) {
            mix[39 + k - 192]
        } else {
            E::ZERO
        };
        let a = BASE + k;
        let mut old = mix[37];
        for (i, &x) in z[..18].iter().enumerate() {
            old *= if a >> i & 1 == 1 { x } else { E::ONE - x };
        }
        routed += (new - old)
            * t[3].exp_u64((255 - (a & 255)) as u64)
            * t[4].exp_u64((63 - ((a >> 8) & 63)) as u64)
            * t[5].exp_u64((63 - (a >> 14)) as u64);
    }
    let mut inherited = E::ZERO;
    for i in 0..2 {
        let mut term = mix[52 + i];
        for j in 0..6 {
            for k in 0..WIDTHS[j] {
                term *= incoming[i][j].exp_u64(1u64 << k) + t[j].exp_u64(1u64 << k);
            }
        }
        inherited += term;
    }
    rowwire * routed + inherited
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_window_and_inherited_endpoints() {
        let mut r = [E::ONE; R];
        let mut gamma = [E::ZERO; W];
        let mut z = [E::ONE; 20];
        z[8] = E::ZERO;
        let public: [F; 183] = std::array::from_fn(|i| F::from_canonical_usize(i + 2));
        let incoming = [[E::ONE; 7], [E::TWO; 7]];
        let t = [2, 3, 5, 7, 11, 13].map(E::from_canonical_usize);
        let mut a = [E::ZERO; 54];
        // A singleton basis at BASE+255 is entirely replaced.
        a[37] = E::ONE;
        assert_eq!(native(&r, &gamma, &z, &incoming, &public, &a, t), E::ZERO);
        a[38] = E::ONE;
        let expected = t[4]
            * (t[3].exp_u64(255)
                + public
                    .iter()
                    .enumerate()
                    .map(|(k, &v)| E::from(v) * t[3].exp_u64((254 - k) as u64))
                    .sum::<E>());
        assert_eq!(native(&r, &gamma, &z, &incoming, &public, &a, t), expected);
        a[38] = E::ZERO;
        for j in 39..52 {
            a[j] = E::ONE;
            assert_eq!(
                native(&r, &gamma, &z, &incoming, &public, &a, t),
                t[4] * t[3].exp_u64((63 - (j - 39)) as u64)
            );
            a[j] = E::ZERO;
        }
        // Explicit reversed monomial sums for each incoming evaluation.
        let mut sum = E::ZERO;
        for i in 0..2 {
            a[52 + i] = E::from_canonical_usize(i + 3);
            let value: E = (0..6)
                .map(|j| {
                    let n = 1usize << WIDTHS[j];
                    (0..n)
                        .map(|k| {
                            incoming[i][j].exp_u64(k as u64) * t[j].exp_u64((n - 1 - k) as u64)
                        })
                        .sum::<E>()
                })
                .product();
            sum += a[52 + i] * value;
            assert_eq!(native(&r, &gamma, &z, &incoming, &public, &a, t), sum);
        }
        // Exercise all three row/wire digits at both segment boundaries.
        a[38] = E::ONE;
        gamma[0] = E::ONE;
        gamma[52] = E::TWO;
        for bit in [0, 1, 7, 8, 14] {
            r[bit] = E::ZERO;
        }
        let left = (E::ONE + t[0].exp_u64(63) + E::TWO * t[0].exp_u64(11))
            * t[0].exp_u64(64)
            * t[1].exp_u64(65)
            * t[2].exp_u64(65);
        assert_eq!(
            native(&r, &gamma, &z, &incoming, &public, &a, t),
            sum + left * expected
        );
    }
}
