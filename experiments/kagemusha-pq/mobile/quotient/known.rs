//! Evaluate the known terms of the fixed routing map in each parent.
//! No claimed column values are allocated. Every nonconstant leaf comes
//! from a public input of the same parent whose transcript supplies r.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Node {
    x: X,
    mask: u32,
}

// Write u_i = r_i/(1-r_i), v_i = 1/(1-r_i). After removing the common
// product of (1-r_i), a line is a + u_i b. When a=b, 1+u_i=v_i.
// Store products of u and v in disjoint halves of a bitset. A child cannot
// already contain a factor for the current axis. All denominators are
// constrained by inverse_extension and the transcript's nonzero guard.
struct Columns {
    zero: Node,
    scale: X,
    direct: [X; 2 * R],
    reciprocal: [X; 2 * R],
    cache: HashMap<(u32, u32), X>,
}

impl Columns {
    fn new(b: &mut B, r: &[X; R]) -> Self {
        let unit = b.one_extension();
        let mut scale = unit;
        let mut direct = [unit; 2 * R];
        let mut reciprocal = [unit; 2 * R];
        for (i, &x) in r.iter().enumerate() {
            let y = b.sub_extension(unit, x);
            let inv = b.inverse_extension(y);
            scale = b.mul_extension(scale, y);
            direct[i] = b.mul_extension(x, inv);
            direct[i + R] = inv;
            reciprocal[i] = b.inverse_extension(direct[i]);
            reciprocal[i + R] = y;
        }
        Self {
            zero: Node {
                x: b.zero_extension(),
                mask: 0,
            },
            scale,
            direct,
            reciprocal,
            cache: HashMap::new(),
        }
    }

    fn product(&mut self, b: &mut B, pos: u32, neg: u32) -> X {
        let bits = pos | neg;
        if bits == 0 {
            return b.one_extension();
        }
        if bits.is_power_of_two() {
            let j = bits.trailing_zeros() as usize;
            return if neg == 0 {
                self.direct[j]
            } else {
                self.reciprocal[j]
            };
        }
        if let Some(&t) = self.cache.get(&(pos, neg)) {
            return t;
        }
        let mid = (bits.trailing_zeros() + 32 - bits.leading_zeros()) / 2;
        let lo = (1u32 << mid) - 1;
        let left = self.product(b, pos & lo, neg & lo);
        let right = self.product(b, pos & !lo, neg & !lo);
        let t = b.mul_extension(left, right);
        self.cache.insert((pos, neg), t);
        t
    }

    fn merge(&mut self, b: &mut B, a: Node, high: Node, i: usize) -> Node {
        if high == self.zero {
            return a;
        }
        if a == high {
            return Node {
                x: a.x,
                mask: a.mask | (1 << (i + R)),
            };
        }
        let mask = high.mask | (1 << i);
        if a == self.zero {
            return Node { x: high.x, mask };
        }
        // (a.x a.mask + high.x mask)/a.mask. Cancel the shared
        // factors as labels only. No public input or challenge is read.
        let ratio = self.product(b, mask & !a.mask, a.mask & !mask);
        Node {
            x: b.mul_add_extension(ratio, high.x, a.x),
            mask: a.mask,
        }
    }

    fn column(
        &mut self,
        b: &mut B,
        rows: &[Row],
        mut leaf: impl FnMut(&mut B, &Row) -> Target,
    ) -> X {
        assert!(rows.len() <= N);
        let mut work = vec![self.zero; N];
        for (dest, row) in work.iter_mut().zip(rows) {
            let word = leaf(b, row);
            dest.x = b.convert_to_ext(word);
        }
        for i in 0..R {
            for j in 0..N >> (i + 1) {
                work[j] = self.merge(b, work[2 * j], work[2 * j + 1], i);
            }
        }
        let root = work[0];
        let ratio = self.product(b, root.mask, 0);
        let scale = b.mul_extension(self.scale, ratio);
        b.mul_extension(scale, root.x)
    }
}

// P_i(x) is the total mass of the low i row bits below x mod 2^i.
// When x_i=1, all low-half rows lie below x. Otherwise none of the
// high-half rows do. Adjacent selector intervals share their endpoints.
fn prefix(b: &mut B, r: &[X; R], end: usize) -> X {
    assert!(end <= N);
    let one = b.one_extension();
    if end == N {
        return one;
    }
    let mut x = b.zero_extension();
    for (i, &t) in r.iter().enumerate() {
        let left = b.sub_extension(one, t);
        x = if end >> i & 1 == 0 {
            b.mul_extension(left, x)
        } else {
            b.mul_add_extension(t, x, left)
        };
    }
    x
}

pub(super) fn fixed(b: &mut B, g: &Plan, vars: &Input, r: &[X; R]) -> ([X; K], [X; 2], [X; W]) {
    let first = b.num_gates();
    let mut offset = 0;
    let mut last = b.zero_extension();
    let selectors = from_fn(|k| {
        let begin = offset;
        while offset < g.rows.len() && g.rows[offset].k == k {
            offset += 1;
        }
        assert!(offset > begin, "missing or unsorted selector");
        let end = prefix(b, r, offset);
        let value = b.sub_extension(end, last);
        last = end;
        value
    });
    assert_eq!(offset, g.rows.len());
    let mut columns = Columns::new(b, r);
    let constants = from_fn(|k| columns.column(b, &g.rows, |b, a| b.constant(a.c[k])));
    let after_fixed = b.num_gates();
    let zero = b.zero();
    let known = from_fn(|j| {
        columns.column(b, &g.rows, |b, a| {
            let id = a.src[j];
            if id < PUB || id == FIX {
                zero
            } else {
                vars.fixed(b, g, id)
            }
        })
    });
    eprintln!(
        "compiled_columns selectors_and_fixed={} known={} products={} constant_count={}",
        after_fixed - first,
        b.num_gates() - after_fixed,
        columns.cache.len(),
        b.formal_export_view().constant_targets.len()
    );
    (selectors, constants, known)
}

#[test]
fn dense_and_sparse_columns_match_native_weighted_rows() -> Result<()> {
    let mut b = crate::recursive::builder(2);
    let mut pw = PartialWitness::new();
    let r = from_fn(|_| b.add_virtual_extension_target());
    let mut p = [E::ZERO; R];
    for (i, &x) in r.iter().enumerate() {
        p[i] = QuadraticExtension([F::from_canonical_usize(137 + i), F::ONE]);
        pw.set_extension_target(x, p[i])?;
    }
    let expected = chi(&p);
    let mut targets = Vec::new();
    for n in [0, 1, 2, 3, 75, 7471, 25053, N - 1, N] {
        let t = prefix(&mut b, &r, n);
        targets.push((t, expected[..n].iter().copied().sum::<E>()));
    }
    let mut columns = Columns::new(&mut b, &r);
    let scalar = b.add_virtual_target();
    let value = F::from_canonical_usize(117);
    pw.set_target(scalar, value)?;
    let rows = (0..25053)
        .map(|i| Row {
            k: i,
            src: [FIX; W],
            c: [F::ZERO; 2],
        })
        .collect::<Vec<_>>();
    for modulus in [1, 2, 37, 128, 777, 40001] {
        let map = |i: usize| (i / 4 + i / 513 + 3) % modulus;
        let t = columns.column(&mut b, &rows, |b, row| match map(row.k) {
            0 => scalar,
            1 => b.one(),
            _ => b.zero(),
        });
        let want = (0..rows.len())
            .map(|i| {
                expected[i]
                    * match map(i) {
                        0 => E::from(value),
                        1 => E::ONE,
                        _ => E::ZERO,
                    }
            })
            .sum::<E>();
        targets.push((t, want));
    }
    let data = b.build::<Config>();
    let witness = generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
    for (t, value) in targets {
        ensure!(witness.get_extension_target(t) == value);
    }
    Ok(())
}
