//! Shared native and symbolic replay for a private reduction. This is
//! deliberately not a proof decoder or verifier.
use super::*;

const MIX: usize = 15; // u0, u1, 12 root words, final query.
pub(super) const ADDRESS: usize = ROUNDS + 1;
const TAG: &[u8] = b"KP/POWER-TRACE/1";
pub(super) const FIELDS: usize = 2 * ROUNDS + 2;

#[derive(Clone)]
pub(super) struct Coins<T> {
    pub(super) theta: T,
    pub(super) address: [T; ADDRESS],
}

pub(super) struct Query<T> {
    pub(super) coins: Coins<T>,
    pub(super) point: [T; ROUNDS],
    pub(super) u: [T; 2],
    pub(super) mix: [T; MIX],
    pub(super) answer: T,
}

fn nonzero<A: Arithmetic>(a: &mut A, xs: &[A::T]) -> Result<()> {
    let one = a.constant(F::ONE);
    let mut product = one;
    for &x in xs {
        let y = a.sub(one, x);
        let t = a.mul(x, y);
        product = a.mul(product, t);
    }
    a.inverse(product)?;
    Ok(())
}

/// The preceding transcript has already absorbed both projection pairs.
/// Rebind the complete statement, not just the previous folded scalar.
pub(super) fn start<A: Arithmetic>(
    a: &mut A,
    roots: &[A::T; 12],
    row: &[A::T],
    q: &fold::Claim<A::T>,
    digest: &[A::T; 8],
) -> Result<Coins<A::T>> {
    ensure!(row.len() == BITS_ROW);
    let tag = TAG
        .iter()
        .map(|&x| a.constant(F::from_canonical_u8(x)))
        .collect::<Vec<_>>();
    a.absorb(&tag);
    a.absorb(roots);
    a.absorb(row);
    a.absorb(&q.degree);
    a.absorb(&q.axes);
    a.absorb(&q.weights);
    a.absorb(&[q.value]);
    a.absorb(digest);
    let c = a.sample(1 + ADDRESS);
    ensure!(c.len() == 1 + ADDRESS);
    nonzero(a, &c)?;
    Ok(Coins {
        theta: c[0],
        address: std::array::from_fn(|i| c[i + 1]),
    })
}

pub(super) fn challenge<A: Arithmetic>(a: &mut A, pair: [A::T; 2]) -> A::T {
    a.absorb(&pair);
    a.sample(1)[0]
}

/// Returns a pending linear equation on the very same precommitted trace.
/// The answer includes the public right sides of the root and leaf tests.
pub(super) fn read<A: Arithmetic>(
    a: &mut A,
    roots: &[A::T; 12],
    row: &[A::T],
    q: &fold::Claim<A::T>,
    digest: &[A::T; 8],
    tape: &[A::T],
) -> Result<Query<A::T>> {
    ensure!(tape.len() == FIELDS);
    let coins = start(a, roots, row, q, digest)?;
    let mut v = a.constant(F::ZERO);
    let mut point = [v; ROUNDS];
    for (x, &[c, d]) in point.iter_mut().zip(tape.as_chunks::<2>().0) {
        *x = challenge(a, [c, d]);
        let twice = a.add(c, c);
        let l = a.sub(v, twice);
        let l = a.sub(l, d);
        let inner = a.mac(*x, d, l);
        v = a.mac(*x, inner, c);
    }
    nonzero(a, &point)?;
    let u = [tape[FIELDS - 2], tape[FIELDS - 1]];
    a.absorb(&u);
    let mix: [A::T; MIX] = a
        .sample(MIX)
        .try_into()
        .map_err(|_| anyhow::anyhow!("mix width"))?;
    nonzero(a, &mix)?;
    for (x, &r) in u
        .into_iter()
        .chain(roots.iter().copied())
        .chain([q.value])
        .zip(&mix)
    {
        v = a.mac(r, x, v);
    }
    Ok(Query {
        coins,
        point,
        u,
        mix,
        answer: v,
    })
}
