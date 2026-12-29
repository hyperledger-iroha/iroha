//! Field-native inner-product replay for one 20-variable multilinear claim.
//! This is a local arithmetic check. No commitment or opening is produced.
use zeroize::Zeroizing;

const P: u64 = 0xffff_ffff_0000_0001;
const I: u64 = 1 << 48;
const HALF: u64 = (P >> 1) + 1;
const BITS: usize = 20;
type E = [u64; 2];
const ONE: E = [1, 0];
const ZERO: E = [0, 0];
type Scratch = Zeroizing<Vec<u64>>;

fn add(a: u64, b: u64) -> u64 {
    let t = (a as u128) + (b as u128);
    (t - ((t >= P as u128) as u128) * (P as u128)) as u64
}
fn sub(a: u64, b: u64) -> u64 {
    let (d, carry) = a.overflowing_sub(b);
    d.wrapping_add(P * (carry as u64))
}
fn mul(a: u64, b: u64) -> u64 {
    (a as u128 * b as u128 % P as u128) as u64
}
fn prod([a, b]: E, [c, d]: E) -> E {
    [add(mul(a, c), mul(7, mul(b, d))), add(mul(a, d), mul(b, c))]
}
fn minus([a, b]: E, [c, d]: E) -> E {
    [sub(a, c), sub(b, d)]
}
fn chi(point: &[E]) -> Zeroizing<Vec<E>> {
    let mut w = Zeroizing::new(vec![ZERO; 1 << point.len()]);
    w[0] = ONE;
    for (j, &x) in point.iter().enumerate() {
        let n = 1 << j;
        for i in 0..n {
            let high = prod(w[i], x);
            w[n + i] = high;
            w[i] = minus(w[i], high);
        }
    }
    w
}

// In F[X]/Phi_(14K), set Y=-X^K and eta=Y+Y^2+Y^4.
// The image omega=I*(1+2*eta) squares to 7. All inputs to this
// embedding have degree below 2K, so the image has degree below 6K.
fn pack<const K: usize>(row: &[E]) -> Scratch {
    assert_eq!(row.len(), 2 * K);
    let mut a = Zeroizing::new(vec![0; 6 * K]);
    for (j, &[v, t]) in row.iter().enumerate() {
        let z = mul(I, t);
        let d = add(z, z);
        a[j] = add(a[j], add(v, z));
        a[j + K] = sub(a[j + K], d);
        a[j + 2 * K] = add(a[j + 2 * K], d);
        a[j + 4 * K] = add(a[j + 4 * K], d);
    }
    a
}

// Ordinary convolution and long division by
// X^(6K)-X^(5K)+X^(4K)-X^(3K)+X^(2K)-X^K+1.
fn multiply<const K: usize>(a: &[u64], b: &[u64]) -> Scratch {
    let n = 6 * K;
    assert_eq!((a.len(), b.len()), (n, n));
    let mut c = Zeroizing::new(vec![0; 2 * n - 1]);
    for (i, &x) in a.iter().enumerate() {
        for (z, &y) in c[i..i + n].iter_mut().zip(b) {
            *z = add(*z, mul(x, y));
        }
    }
    for j in (n..c.len()).rev() {
        let t = c[j];
        c[j] = 0;
        for back in 1..=6 {
            let k = j - back * K;
            c[k] = if back % 2 == 1 {
                add(c[k], t)
            } else {
                sub(c[k], t)
            };
        }
    }
    c.truncate(n);
    c
}

// Extract the coefficient of X^(2K-1) in the E-basis of dimension 3K.
// Terms reduced from degrees 3K through 4K-2 keep their residue modulo K
// and therefore cannot change this coefficient.
fn project<const K: usize>(c: &[u64]) -> E {
    assert_eq!(c.len(), 6 * K);
    let half = mul(c[4 * K - 1], HALF);
    [
        sub(add(add(c[2 * K - 1], c[5 * K - 1]), half), c[6 * K - 1]),
        sub(0, mul(I, half)),
    ]
}

fn contraction<const K: usize>(left: &[E], right: &mut [E]) -> E {
    right.reverse();
    let a = pack::<K>(left);
    let b = pack::<K>(right);
    project::<K>(&multiply::<K>(&a, &b))
}

/// Recompute a dense evaluation using a different tensor split and a
/// cyclotomic product. Input coordinates are canonical Goldilocks words,
/// ordered low bit first. K is a packing choice for arithmetic only.
pub fn check<const K: usize>(
    mut table: impl ExactSizeIterator<Item = u64>,
    point: [E; BITS],
    expected: E,
) -> Result<(), &'static str> {
    if !K.is_power_of_two() || K > 128 || table.len() != 1 << BITS {
        return Err("ring geometry");
    }
    if point.iter().flatten().chain(&expected).any(|&x| x >= P) {
        return Err("noncanonical ring claim");
    }
    let split = 1 + K.trailing_zeros() as usize;
    let mut inner = chi(&point[..split]);
    let outer = chi(&point[split..]);
    let mut folded = Zeroizing::new(vec![ZERO; 2 * K]);
    for &[a, b] in outer.iter() {
        for x in folded.iter_mut() {
            let t = table.next().ok_or("short table")?;
            if t >= P {
                return Err("noncanonical table");
            }
            x[0] = add(x[0], mul(t, a));
            x[1] = add(x[1], mul(t, b));
        }
    }
    if table.next().is_some() {
        return Err("long table");
    }
    if contraction::<K>(&folded, &mut inner) != expected {
        return Err("cyclotomic dot product");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn power(mut x: u64, mut e: u64) -> u64 {
        let mut a = 1;
        while e != 0 {
            if e & 1 != 0 {
                a = mul(a, x);
            }
            x = mul(x, x);
            e >>= 1;
        }
        a
    }
    fn word(i: usize) -> u64 {
        let x = (i as u64).wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15);
        (x.rotate_left(17) ^ x.rotate_right(4)) % P
    }
    #[test]
    fn field_embedding() {
        assert_eq!(mul(I, I), P - 1);
        assert_eq!(power(7, (P - 1) / 2), P - 1);
        for (u, v) in [
            (ONE, [0, 1]),
            ([0, 1], [0, 1]),
            ([P - 1, P - 2], [P - 3, 1]),
            ([5, 2], [8, 17]),
        ] {
            let a = pack::<1>(&[u, ZERO]);
            let b = pack::<1>(&[v, ZERO]);
            let c = pack::<1>(&[prod(u, v), ZERO]);
            assert_eq!(multiply::<1>(&a, &b), c);
        }
        assert_eq!(add(P - 1, P - 1), P - 2);
        assert_eq!(sub(0, 1), P - 1);
    }
    #[test]
    fn duality_on_every_basis_coordinate() {
        for i in 0..16 {
            for j in 0..16 {
                for u in [ONE, [0, 1]] {
                    for v in [ONE, [0, 1]] {
                        let mut a = [ZERO; 16];
                        let mut b = [ZERO; 16];
                        a[i] = u;
                        b[j] = v;
                        assert_eq!(
                            contraction::<8>(&a, &mut b),
                            if i == j { prod(u, v) } else { ZERO }
                        );
                    }
                }
            }
        }
    }
    fn direct(mut data: Vec<E>, r: &[E]) -> E {
        let mut n = data.len();
        for &x in r {
            for j in 0..n / 2 {
                let a = data[2 * j];
                let b = data[2 * j + 1];
                let u = prod(minus(ONE, x), a);
                let v = prod(x, b);
                data[j] = [add(u[0], v[0]), add(u[1], v[1])];
            }
            n /= 2;
        }
        assert_eq!(n, 1);
        data[0]
    }
    #[test]
    fn million_entry_dense_and_boundary_cases() {
        let t = || (0..1 << BITS).map(word);
        let mut r: [E; BITS] = std::array::from_fn(|i| [word(i + 135), word(i + 999)]);
        let y = direct(t().map(|a| [a, 0]).collect(), &r);
        check::<1>(t(), r, y).unwrap();
        check::<4>(t(), r, y).unwrap();
        check::<16>(t(), r, y).unwrap();
        check::<128>(t(), r, y).unwrap();
        let mut wrong = y;
        wrong[1] = add(wrong[1], 1);
        assert!(check::<16>(t(), r, wrong).is_err());
        r[18][0] = add(r[18][0], 1);
        assert!(check::<16>(t(), r, y).is_err());
        for id in [0, 1, 15, 16, 17, 31, 32, (1 << BITS) - 1] {
            let r = std::array::from_fn(|j| [((id >> j) & 1) as u64, 0]);
            check::<16>(t(), r, [word(id), 0]).unwrap();
        }
    }
    #[test]
    fn strict_input() {
        let r = [ONE; BITS];
        let t = || (0..1 << BITS).map(word);
        assert_eq!(check::<3>(t(), r, ZERO), Err("ring geometry"));
        assert_eq!(
            check::<8>([0, 1, 2].into_iter(), r, ZERO),
            Err("ring geometry")
        );
        assert_eq!(check::<8>(t(), r, [P, 0]), Err("noncanonical ring claim"));
        assert_eq!(
            check::<8>((0..1 << BITS).map(|_| P), r, ZERO),
            Err("noncanonical table")
        );
    }
}
