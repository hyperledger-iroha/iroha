//! Compile the two public projection weights directly from the frozen
//! copy classes. This file is used only by the paired sizing experiment.
//! Each occupied cell carries the sum of gamma[j] over all occurrences
//! of that source in the row. Fold the row bits with the gate challenges
//! and the low 19 address bits with the terminal point. Leave the high
//! bit free. The pad terms are a separate, row-independent contraction.
use super::*;
use std::collections::HashMap;
const J: usize = 19;
const COEFF: usize = 1 + 2 * W + 2 * MASKS;
const M: usize = 983704;

use super::stride::COPIES as TRIPLES;
fn bases(kinds: &[GateRef<F, 2>], rows: &[Row]) -> Result<[usize; 3]> {
    let mut out = [0; 3];
    for (phase, label) in ["First", "Middle", "Last"].into_iter().enumerate() {
        let name = format!("WalletPoseidon2Thirds53({label})");
        let k = kinds
            .iter()
            .position(|g| g.0.id() == name)
            .ok_or_else(|| anyhow::anyhow!("missing phase"))?;
        let base = rows
            .iter()
            .position(|r| r.k == k)
            .ok_or_else(|| anyhow::anyhow!("empty phase"))?;
        ensure!(
            rows.iter().filter(|r| r.k == k).count() == TRIPLES
                && rows[base..base + TRIPLES].iter().all(|r| r.k == k)
        );
        out[phase] = base;
    }
    Ok(out)
}
// Reorder only private copy classes. Reserve a per-permutation block for
// the repeated template. Any alias or fixed/public deviation is accounted
// for in the residual graph. Leave every original row in place.
pub(in super::super) fn align(
    kinds: &[GateRef<F, 2>],
    rows: &mut [Row],
    private: &mut [Target],
) -> Result<()> {
    let base = bases(kinds, rows)?;
    let layout = point::source_map()?;
    let mut dst = vec![usize::MAX; private.len()];
    let mut used = vec![false; private.len()];
    for (phase, start) in base.into_iter().enumerate() {
        for k in 0..TRIPLES {
            for (j, &id) in rows[start + k].src.iter().enumerate() {
                let Some(s) = stride::slot(phase, j, true) else {
                    continue;
                };
                let pos = layout[stride::address(k, s)];
                ensure!(pos < private.len(), "reserved address overlap");
                if id < PUB && dst[id as usize] == usize::MAX && !used[pos] {
                    dst[id as usize] = pos;
                    used[pos] = true;
                }
            }
        }
    }
    let mut free = (0..private.len()).filter(|&j| !used[j]);
    for a in &mut dst {
        if *a == usize::MAX {
            *a = free.next().ok_or_else(|| anyhow::anyhow!("missing slot"))?;
        }
    }
    ensure!(free.next().is_none());
    let original = private.to_vec();
    used.fill(false);
    for (i, &a) in dst.iter().enumerate() {
        ensure!(!used[a]);
        used[a] = true;
        private[a] = original[i];
    }
    for row in rows {
        for id in &mut row.src {
            if *id < PUB {
                let old = *id as usize;
                *id = dst[old] as u32;
                ensure!(
                    private[*id as usize] == original[old],
                    "copy-class permutation"
                );
            }
        }
    }
    Ok(())
}

type Id = u32;
#[derive(Clone, Copy)]
enum Op {
    Sum(Id, Id),
    Line(Id, Id, u8),
}
pub(super) struct Program {
    base: [usize; 3],
    code: Vec<Op>,
    roots: [[Id; 2]; 2],
}
impl Program {
    fn push(&mut self, op: Op) -> Id {
        let k = Id::try_from(COEFF + self.code.len()).expect("program bound");
        self.code.push(op);
        k
    }
    // Canonicalize repeated subtrees. IDs and emitted node order are
    // determined solely by sorted keys, independent of hash iteration.
    fn fold(&mut self, mut cells: Vec<(u64, Id)>, axes: &[usize]) -> [Id; 2] {
        cells.sort_unstable();
        let mut memo = HashMap::new();
        let mut n = 0;
        for i in 0..cells.len() {
            let (k, v) = cells[i];
            if n > 0 && cells[n - 1].0 == k {
                let old = cells[n - 1].1;
                cells[n - 1].1 = *memo
                    .entry((old, v))
                    .or_insert_with(|| self.push(Op::Sum(old, v)));
            } else {
                cells[n] = (k, v);
                n += 1;
            }
        }
        cells.truncate(n);
        for &axis in axes {
            memo.clear();
            let (mut i, mut n) = (0, 0);
            while i < cells.len() {
                let (k, v) = cells[i];
                i += 1;
                let (a, b) = if k & 1 == 1 {
                    (0, v)
                } else if i < cells.len() && cells[i].0 == k + 1 {
                    i += 1;
                    (v, cells[i - 1].1)
                } else {
                    (v, 0)
                };
                let id = if b == 0 {
                    a
                } else {
                    *memo
                        .entry((a, b))
                        .or_insert_with(|| self.push(Op::Line(a, b, axis as u8)))
                };
                cells[n] = (k >> 1, id);
                n += 1;
            }
            cells.truncate(n);
        }
        let mut out = [0; 2];
        for (k, id) in cells {
            assert_eq!(out[k as usize], 0);
            out[k as usize] = id;
        }
        out
    }
    fn compile(g: &Plan, lead: usize) -> Result<Self> {
        ensure!(g.private.len() + 2 * MASKS == M);
        let base = bases(&g.kinds, &g.rows)?;
        let mut p = Self {
            base,
            code: Vec::new(),
            roots: [[0; 2]; 2],
        };
        let mut axes = Vec::new();
        // Start with low address bits, then interleave row and address coordinates.
        let mut used = 0;
        for j in 0..J {
            axes.push(j);
            if j >= lead && used < R {
                axes.push(J + used);
                used += 1;
            }
        }
        axes.extend((J + used)..J + R);
        ensure!(axes.len() == R + J);
        let mut addr = vec![0; M];
        let mut tail = Vec::new();
        for (k, v) in point::source_map()?.into_iter().enumerate() {
            if v < M - 2 * MASKS {
                addr[v] = k;
            } else if v < M {
                tail.push((k as u64, (1 + W + v - (M - 2 * MASKS)) as Id));
            }
        }
        let pack = |a: usize| -> u64 {
            axes.iter()
                .enumerate()
                .map(|(i, &j)| (((a >> j) & 1) as u64) << i)
                .sum()
        };
        let pack_addr = |k: usize| pack(k & ((1 << J) - 1)) | (((k >> J) as u64) << (J + R));
        let code: Vec<_> = addr.into_iter().map(pack_addr).collect();
        let mut cells = Vec::with_capacity(200_000);
        let (mut matches, mut corrections) = (0, 0);
        for (i, row) in g.rows.iter().enumerate() {
            let high = pack(i << J);
            let block = base.iter().position(|&a| (a..a + TRIPLES).contains(&i));
            for (j, &id) in row.src.iter().enumerate() {
                if let Some(phase) = block
                    && let Some(s) = stride::slot(phase, j, true)
                {
                    let proposed = pack_addr(stride::address(i - base[phase], s));
                    if id < PUB && code[id as usize] == proposed {
                        matches += 1;
                        continue;
                    }
                    cells.push((proposed | high, (COEFF - W + j) as Id));
                    corrections += 1;
                }
                if id < PUB {
                    cells.push((code[id as usize] | high, (j + 1) as Id));
                }
            }
        }
        let leaves = cells.len();
        eprintln!("stride_matches={matches} corrections={corrections} residual={leaves}");
        let left = p.fold(cells, &axes);
        let right = p.fold(tail, &(0..J).collect::<Vec<_>>());
        p.roots = [left, right];
        let adds = p.code.iter().filter(|v| matches!(v, Op::Sum(..))).count();
        eprintln!(
            "projection_cells={leaves} order={lead} shared_lines={} shared_adds={adds} emitted={}",
            p.code.len() - adds,
            p.code.len()
        );
        Ok(p)
    }
    fn evaluate(&self, c: &Capture, v: &point::Claim) -> Result<()> {
        let (mut fs, _, beta) = start(&c.public, &c.tape.digest)?;
        let mut r = [E::ZERO; R];
        for (a, m) in r.iter_mut().zip(&c.tape.rounds) {
            *a = challenge(&mut fs, m)?;
        }
        fs.observe_extension_elements::<2>(&c.tape.wires);
        let gamma: [E; W] = super::super::draw(&mut fs)?;
        let mut values = Vec::with_capacity(COEFF + self.code.len());
        values.push(E::ZERO);
        values.extend(gamma);
        let omega = QuadraticExtension([F::ZERO, F::ONE]);
        let w = r.iter().copied().product::<E>();
        let mut tail = Vec::new();
        for i in 0..R {
            tail.extend(basis(r[i], beta[i]));
        }
        tail.extend(gamma.map(|x| w * x));
        for x in tail {
            values.extend([x, omega * x]);
        }
        values.extend(gamma.map(|x| -x));
        ensure!(values.len() == COEFF);
        let mut scale = [E::ONE; 2];
        let axis: [E; R + J] = from_fn(|i| {
            let x = if i < J { v.point[i] } else { r[i - J] };
            let d = E::ONE - x;
            scale[usize::from(i >= J)] *= d;
            x * d.inverse()
        });
        for &op in &self.code {
            let get = |id: Id| values[id as usize];
            let x = match op {
                Op::Sum(a, b) => get(a) + get(b),
                Op::Line(a, b, k) => get(a) + axis[k as usize] * get(b),
            };
            values.push(x);
        }
        let common = stride::native(self.base, &r, &v.point, &gamma, true);
        ensure!(
            from_fn::<_, 2, _>(|j| scale[0]
                * (scale[1] * values[self.roots[0][j] as usize]
                    + values[self.roots[1][j] as usize])
                + common[j])
                == v.weights,
            "compiled projections"
        );
        Ok(())
    }
    // Normalize each non-Boolean coordinate by 1-x. A sparse line is now
    // a + (x/(1-x))*b. A missing high branch is free. Restore both products
    // outside the graph. The tail is independent of the row variables.
    pub(super) fn render(
        &self,
        b: &mut B,
        r: &[X; R],
        beta: &[X; R],
        gamma: &[X; W],
        z: &[X; 20],
    ) -> [X; 2] {
        let start = b.num_gates();
        let common = stride::circuit(b, self.base, r, z, gamma, true);
        let stride = b.num_gates() - start;
        let one = b.one_extension();
        let zero = b.zero_extension();
        let mut scale = [one; 2];
        let axes: [X; R + J] = from_fn(|i| {
            let x = if i < J { z[i] } else { r[i - J] };
            let d = b.sub_extension(one, x);
            let group = usize::from(i >= J);
            scale[group] = b.mul_extension(scale[group], d);
            let inv = b.inverse_extension(d);
            let check = b.mul_extension(d, inv);
            b.connect_extension(check, one);
            b.mul_extension(x, inv)
        });
        let mut values = Vec::with_capacity(COEFF + self.code.len());
        values.push(zero);
        values.extend(*gamma);
        let mut tail = Vec::with_capacity(MASKS);
        let mut last = one;
        for i in 0..R {
            last = b.mul_extension(last, r[i]);
            let mut power = one;
            for _ in 0..D {
                power = b.mul_extension(power, r[i]);
                tail.push(b.sub_extension(power, beta[i]));
            }
        }
        tail.extend(gamma.map(|g| b.mul_extension(last, g)));
        let omega = b.constant_extension(QuadraticExtension([F::ZERO, F::ONE]));
        for x in tail {
            values.extend([x, b.mul_extension(x, omega)]);
        }
        values.extend(gamma.map(|g| b.sub_extension(zero, g)));
        assert_eq!(values.len(), COEFF);
        for &op in &self.code {
            let get = |id: Id| values[id as usize];
            let x = match op {
                Op::Sum(a, d) => b.add_extension(get(a), get(d)),
                Op::Line(a, d, j) => b.mul_add_extension(axes[j as usize], get(d), get(a)),
            };
            values.push(x);
        }
        let roots = from_fn(|j| {
            let body = values[self.roots[0][j] as usize];
            let tail = values[self.roots[1][j] as usize];
            let v = b.mul_add_extension(scale[1], body, tail);
            b.mul_add_extension(scale[0], v, common[j])
        });
        eprintln!(
            "projection_single_slot positions={} gates={} stride_gates={stride} complete=true projection_inputs_charged=true",
            self.code.len(),
            b.num_gates() - start
        );
        roots
    }
}
pub(super) fn check(g: &Plan, captures: [&Capture; 2]) -> Result<Program> {
    // These are public circuit indices. No witness, challenge or digest
    // influences the choice of the elimination order.
    let mut best = None;
    for lead in [0, 3, 4, 5, 6, 7, 8, 10, 13, 19] {
        let p = Program::compile(g, lead)?;
        if best
            .as_ref()
            .is_none_or(|old: &Program| old.code.len() > p.code.len())
        {
            best = Some(p);
        }
    }
    let program = best.expect("nonempty order list");
    for c in captures {
        let q = g.query(&c.public, &c.tape)?;
        let v = point::reduce(&c.public, &c.tape, &q, &c.messages)?;
        program.evaluate(c, &v)?;
    }
    eprintln!("projection_checked=2 full_public_evaluations=true");
    Ok(program)
}
