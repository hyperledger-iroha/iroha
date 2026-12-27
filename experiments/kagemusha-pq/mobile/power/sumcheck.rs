//! First ten rounds by blocks of two, three and five variables.
//! A small Gram matrix per block suffices before its challenges are known.
use super::*;
use transcript::{FIELDS, challenge};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Cell {
    pub(super) u: [E; 2],
    pub(super) v: [E; 2],
    pub(super) t: E,
}
impl Cell {
    pub(super) const ZERO: Self = Self {
        u: [E::ZERO; 2],
        v: [E::ZERO; 2],
        t: E::ZERO,
    };

    #[inline(always)]
    pub(super) fn product(self, b: Self) -> E {
        self.u[0] * b.v[0] + self.u[1] * b.v[1]
    }

    pub(super) fn value(self) -> E {
        self.product(self) - self.t
    }

    #[inline(always)]
    pub(super) fn add(&mut self, b: Self) {
        for i in 0..2 {
            self.u[i] += b.u[i];
            self.v[i] += b.v[i];
        }
        self.t += b.t;
    }
    #[inline(always)]
    pub(super) fn scaled(self, s: E) -> Self {
        Self {
            u: self.u.map(|x| s * x),
            v: self.v.map(|x| s * x),
            t: s * self.t,
        }
    }

    #[inline(always)]
    pub(super) fn at(self, b: Self, x: E) -> Self {
        let mut z = self.scaled(E::ONE - x);
        z.add(b.scaled(x));
        z
    }
}

/// For a chosen prefix of axes, sum U_i·V_j over the remaining suffix.
/// Subtract T only once, on the left. All products of the equality
/// weights sum to one, so the subtraction stays linear after interpolation.
pub(super) struct Gram {
    pub(super) side: usize,
    pub(super) products: Vec<E>,
}
impl Gram {
    pub(super) fn new(n: usize) -> Self {
        Self {
            side: n,
            products: vec![E::ZERO; n * n],
        }
    }
    pub(super) fn add(&mut self, xs: &[Cell]) {
        let n = self.side;
        debug_assert!(n.is_power_of_two() && xs.len().is_multiple_of(n));
        for x in xs.chunks_exact(n) {
            for (&a, row) in x.iter().zip(self.products.chunks_exact_mut(n)) {
                for (z, &b) in row.iter_mut().zip(x) {
                    *z += a.product(b) - a.t;
                }
            }
        }
    }
    pub(super) fn join(&mut self, b: Self) {
        assert_eq!(self.side, b.side);
        for (a, x) in self.products.iter_mut().zip(b.products) {
            *a += x;
        }
    }
    pub(super) fn run(&mut self, p: &mut Prover) -> Result<()> {
        while self.side > 1 {
            let n = self.side;
            let access = |i, j| self.products[i * n + j];
            let mut c = E::ZERO;
            let mut end = E::ZERO;
            let mut d = E::ZERO;
            for i in (0..n).step_by(2) {
                c += access(i, i);
                end += access(i + 1, i + 1);
                d += access(i, i) + access(i + 1, i + 1) - access(i + 1, i) - access(i, i + 1);
            }
            let r = p.round(c, d, end)?;
            let at = |a: E, b: E| a + r * (b - a);
            self.products = (0..n * n / 4)
                .map(|k| {
                    let i = 2 * (k / (n / 2));
                    let j = 2 * (k % (n / 2));
                    at(
                        at(access(i, j), access(i, j + 1)),
                        at(access(i + 1, j), access(i + 1, j + 1)),
                    )
                })
                .collect();
            self.side /= 2;
        }
        Ok(())
    }
}

pub(super) struct Prover<'a> {
    fs: Fs,
    blind: &'a Blind,
    pub(super) point: Vec<E>,
    carry: E,
    pub(super) next: E,
    tape: [E; FIELDS],
}
impl<'a> Prover<'a> {
    pub(super) fn new(fs: Fs, blind: &'a Blind) -> Self {
        Self {
            fs,
            blind,
            point: vec![],
            carry: E::ZERO,
            next: E::ZERO,
            tape: [E::ZERO; FIELDS],
        }
    }
    pub(super) fn round(&mut self, c: E, d: E, end: E) -> Result<E> {
        let i = self.point.len();
        ensure!(i < ROUNDS);
        let [a, b] = self.blind.mask[i];
        let n = E::from_canonical_u64(1u64 << (ROUNDS - i - 1));
        let off = (a + b) * E::TWO.inverse();
        let c = c + n * (self.carry - off);
        let d = d + n * b;
        let end = end + n * (self.carry + off);
        ensure!(self.next == c + end, "trace sum at round {i}");
        self.tape[2 * i..2 * i + 2].copy_from_slice(&[c, d]);
        let x = challenge(&mut self.fs, [c, d]);
        ensure!(x != E::ZERO && x != E::ONE);
        self.next = c + x * (end - c) + x * (x - E::ONE) * d;
        self.carry += x * (a + x * b) - off;
        self.point.push(x);
        Ok(x)
    }

    /// After ten variables the virtual rows fit in 640 MiB.
    pub(super) fn finish(mut self, mut table: Vec<Cell>) -> Result<[E; FIELDS]> {
        ensure!(table.len() == 1usize << (ROUNDS - self.point.len()));
        // One dedicated unconstrained address, with V = T = 0.
        // All its contributions to the early partial sums are zero.
        let head = self.point.iter().copied().product::<E>();
        let last = table.last_mut().context("empty table")?;
        ensure!(*last == Cell::ZERO);
        last.u = self.blind.pad.map(|p| p * head);
        while table.len() > 1 {
            let [c, d, end] = table
                .par_chunks_exact(2)
                .map(|x| {
                    let a = x[0];
                    let b = x[1];
                    [
                        a.value(),
                        a.product(a) + b.product(b) - a.product(b) - b.product(a),
                        b.value(),
                    ]
                })
                .reduce(|| [E::ZERO; 3], |a, b| std::array::from_fn(|i| a[i] + b[i]));
            let x = self.round(c, d, end)?;
            for i in 0..table.len() / 2 {
                table[i] = table[2 * i].at(table[2 * i + 1], x);
            }
            table.truncate(table.len() / 2);
        }
        ensure!(self.point.len() == ROUNDS && self.next == table[0].value() + self.carry);
        self.tape[2 * ROUNDS..].copy_from_slice(&table[0].u);
        Ok(self.tape)
    }
}
