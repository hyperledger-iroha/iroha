//! Reduce the joint value and high-coefficient test to a single linear
//! functional of the three full, salted oracles. All messages stay local.
//! TODO: prove that functional against the roots in both parent verifiers.
//! The 64-byte sumcheck alone must never be accepted as an opening.
use super::*;

pub(super) const ROUNDS: usize = 2;
const GROUP_BITS: usize = 7;
const SAMPLES: usize = 28;
pub(super) const SENT: usize = 2 * ROUNDS;
pub(super) const COUNT: usize = GROUPS - OFFSETS[1];
const PROBES: usize = 1 << ROUNDS;
const COINS: usize = BITS + GROUP_BITS + 1;
const TAG: &[u8] = b"KP/PROJECTION-FOLD/1";
const _: () = assert!(COUNT == 72 && SENT * 16 == 64 && 1880 - SENT * 16 == 1816);

pub(super) type Trace = [[E; 4]; COUNT];

/// The last coordinate is a randomized evaluation of the high blocks.
/// Each other coordinate reads one low coefficient lane, even if its
/// column weight is zero. Lane zero is reserved for independent blinds.
pub(super) struct Claim<T> {
    pub degree: [T; BITS],
    pub axes: [T; ROUNDS],
    pub weights: [T; COUNT],
    pub value: T,
}

fn prepare<A: Arithmetic>(
    a: &mut A,
    roots: &[A::T; 12],
    q: &Obligation<A::T>,
) -> Result<[A::T; COINS]> {
    let tag = TAG
        .iter()
        .map(|&x| a.constant(F::from_canonical_u8(x)))
        .collect::<Vec<_>>();
    a.absorb(&tag);
    a.absorb(roots);
    a.absorb(&q.point);
    a.absorb(&[q.value]);
    let c = a.sample(COINS);
    let mut product = c[COINS - 1];
    let one = a.constant(F::ONE);
    for &r in &c[..COINS - 1] {
        let other = a.sub(one, r);
        let both = a.mul(r, other);
        product = a.mul(product, both);
    }
    a.inverse(product)?;
    c.try_into()
        .map_err(|_| anyhow::anyhow!("degree challenge length"))
}

fn weights<A: Arithmetic>(
    a: &mut A,
    q: &Obligation<A::T>,
    coins: &[A::T; COINS],
) -> Result<Vec<[A::T; COUNT]>> {
    let mut cols = vec![a.constant(F::ONE)];
    for &r in &q.point[BITS_ROW..] {
        for i in 0..cols.len() {
            let high = a.mul(cols[i], r);
            cols[i] = a.sub(cols[i], high);
            cols.push(high);
        }
    }
    let zero = a.constant(F::ZERO);
    let mut guard = vec![coins[COINS - 1]];
    for &r in &coins[BITS..BITS + GROUP_BITS] {
        for i in 0..guard.len() {
            let high = a.mul(guard[i], r);
            guard[i] = a.sub(guard[i], high);
            guard.push(high);
        }
    }
    // The two Boolean variables select one of the four projections.
    // Group indices remain a vector, so no group transcript is needed.
    let mut out = vec![[zero; COUNT]; PROBES];
    for g in 0..COUNT {
        let ids = lanes(g + OFFSETS[1]);
        for j in 0..3 {
            if let Lane::Value(i) = ids[j + 1] {
                out[j][g] = cols[i];
            }
        }
        out[3][g] = guard[g];
    }
    Ok(out)
}

fn fold<A: Arithmetic>(a: &mut A, rows: &mut Vec<[A::T; COUNT]>, r: A::T) {
    for i in 0..rows.len() / 2 {
        let left = rows[2 * i];
        let right = rows[2 * i + 1];
        rows[i] = std::array::from_fn(|j| {
            let d = a.sub(right[j], left[j]);
            a.mac(r, d, left[j])
        });
    }
    rows.truncate(rows.len() / 2);
}

/// Same transcript, power guards and terminal functional in native and
/// recursive arithmetic. No method for accepting a proof lives here.
pub(super) fn reduce<A: Arithmetic>(
    a: &mut A,
    roots: &[A::T; 12],
    q: &Obligation<A::T>,
    tape: &[A::T],
) -> Result<Claim<A::T>> {
    ensure!(tape.len() == SENT);
    let coins = prepare(a, roots, q)?;
    let mut w = weights(a, q, &coins)?;
    let mut value = q.value;
    let mut axes = [value; ROUNDS];
    for (r, &[c, d]) in axes.iter_mut().zip(tape.as_chunks::<2>().0) {
        a.absorb(&[c, d]);
        *r = a.sample(1)[0];
        let twice = a.add(c, c);
        let l = a.sub(value, twice);
        let l = a.sub(l, d);
        let inner = a.mac(*r, d, l);
        value = a.mac(*r, inner, c);
        fold(a, &mut w, *r);
    }
    Ok(Claim {
        degree: std::array::from_fn(|i| coins[i]),
        axes,
        weights: w[0],
        value,
    })
}

fn dot<const N: usize>(x: [E; N], y: [E; N]) -> E {
    x.into_iter().zip(y).map(|(a, b)| a * b).sum()
}

fn mask([a, b]: [E; 2], r: E) -> E {
    a * r + b * r * r - (a + b) * E::TWO.inverse()
}

/// The constant and quadratic are masked independently by an invertible
/// triangular map. The Boolean sum of the additive mask is zero.
pub(super) fn prover(
    c: &Fs,
    roots: &[E; 12],
    q: &Obligation<E>,
    trace: &Trace,
    pads: &[E; SENT],
) -> Result<[E; SENT]> {
    let mut a = c.clone();
    let coins = prepare(&mut a, roots, q)?;
    let mut w = weights(&mut a, q, &coins)?;
    let mut v: Vec<[E; COUNT]> = (0..PROBES)
        .map(|j| std::array::from_fn(|g| trace[g][j]))
        .collect();
    let mut acc = E::ZERO;
    let mut tape = [E::ZERO; SENT];
    let mut claim = q.value;
    for (round, &pad) in pads.as_chunks::<2>().0.iter().enumerate() {
        let n = E::from_canonical_usize(w.len() / 2);
        let mut c = n * (acc - (pad[0] + pad[1]) * E::TWO.inverse());
        let mut d = n * pad[1];
        let mut end = n * (acc + mask(pad, E::ONE));
        for (&[u, z], &[s, t]) in w.as_chunks::<2>().0.iter().zip(v.as_chunks::<2>().0) {
            c += dot(u, s);
            end += dot(z, t);
            d += dot::<COUNT>(
                std::array::from_fn(|i| z[i] - u[i]),
                std::array::from_fn(|i| t[i] - s[i]),
            );
        }
        ensure!(c + end == claim, "inconsistent masked product sum");
        tape[2 * round..2 * round + 2].copy_from_slice(&[c, d]);
        a.absorb(&[c, d]);
        let r = a.sample(1)[0];
        claim = c + (end - c) * r + d * r * (r - E::ONE);
        acc += mask(pad, r);
        fold(&mut a, &mut w, r);
        fold(&mut a, &mut v, r);
    }
    ensure!(claim == dot(w[0], v[0]) + acc);
    Ok(tape)
}

/// Apply the terminal functional by a direct sum in global group order.
/// The authenticated-oracle side never sees the coefficient-side trace.
pub(super) fn finish(claim: &Claim<E>, trace: &Trace, pads: &[E; SENT]) -> Result<()> {
    let chi: [E; PROBES] = equality(&claim.axes)
        .try_into()
        .map_err(|_| anyhow::anyhow!("projection count"))?;
    let y: E = trace
        .iter()
        .zip(claim.weights)
        .map(|(&row, x)| x * dot(row, chi))
        .sum();
    let m: E = pads
        .as_chunks::<2>()
        .0
        .iter()
        .zip(claim.axes)
        .map(|(&p, r)| mask(p, r))
        .sum();
    ensure!(claim.value == y + m, "joint full-domain claim differs");
    Ok(())
}

/// The first 28 distinct fourth powers sample the random lane-zero
/// polynomial in the last blind group. A quartet mean recovers each
/// sample on the oracle side without opening a separate point.
/// Accumulate all 28 words into eight coordinates. For every fixed
/// tail the map on the first eight words is a translation.
pub(super) fn pack(samples: [F; SAMPLES]) -> [E; SENT] {
    let mut pads = [F::ZERO; 2 * SENT];
    for (i, x) in samples.into_iter().enumerate() {
        pads[i % (2 * SENT)] += x;
    }
    std::array::from_fn(|i| QuadraticExtension([pads[2 * i], pads[2 * i + 1]]))
}

pub(super) fn witness(polys: &[&[F]], q: &Obligation<E>) -> Result<(Trace, [E; SENT])> {
    ensure!(polys.len() == GROUPS && polys[OFFSETS[1]..].iter().all(|p| p.len() == D));
    let rows = equality(&q.point[..BITS_ROW]);
    let mut trace = [[E::ZERO; 4]; COUNT];
    trace
        .par_iter_mut()
        .zip_eq(&polys[OFFSETS[1]..])
        .for_each(|(t, p)| {
            for (a, &w) in p.as_chunks::<4>().0.iter().zip(&rows) {
                for j in 0..3 {
                    t[j].0[0] += a[j + 1] * w.0[0];
                    t[j].0[1] += a[j + 1] * w.0[1];
                }
            }
        });
    let last = polys[GROUPS - 1].as_chunks::<4>().0;
    let pads = std::array::from_fn(|i| {
        let x = point(4 * i).exp_power_of_2(2);
        last.iter().rev().fold(F::ZERO, |v, a| v * x + a[0])
    });
    Ok((trace, pack(pads)))
}
