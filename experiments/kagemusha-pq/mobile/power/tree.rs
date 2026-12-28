//! Fixed traversal of the three complete Poseidon2 trees. Witness
//! generation and affine reading use separate S-box callbacks. No
//! intermediate records leave memory.
use super::*;
use plonky2::gates::poseidon2::{
    Poseidon2Gate, Poseidon2Params,
    formal_export::{internal_mix_base, mds_light_base},
};
use std::sync::OnceLock;

pub(super) const PERMUTATIONS: u64 = 15 * SIZE as u64 - 3;
pub(super) const SBOXES: u64 = PERMUTATIONS * BOXES as u64;
pub(super) const TRACE_BYTES: u64 = BYTES + SBOXES * 4 * 8;
const _: () = assert!(TRACE_BYTES == 480_767_890_368);
pub(super) const CLASSES: [usize; 3] = [0, 5, 7];
const TAG: &[u8] = b"KP/POWER-TREE/1";
type State = [F; 12];
type Powers = [[F; 4]; BOXES];

fn params() -> &'static Poseidon2Params<F, 2> {
    static PARAMS: OnceLock<Poseidon2Params<F, 2>> = OnceLock::new();
    PARAMS.get_or_init(|| Poseidon2Gate::<F, 2>::new().params().clone())
}

/// The only state transitions between calls to the sink are affine.
pub(super) fn walk(mut s: State, mut sink: impl FnMut(usize, F) -> F) -> State {
    let p = params();
    let mut n = 0;
    mds_light_base(&mut s);
    for (part, rounds) in [&p.ext_init, &p.ext_term].into_iter().enumerate() {
        if part == 1 {
            for &c in &p.int_rc {
                s[0] = sink(n, s[0] + c);
                s = internal_mix_base(&s, &p.diag);
                n += 1;
            }
        }
        for round in rounds {
            for (x, &c) in s.iter_mut().zip(round) {
                *x = sink(n, *x + c);
                n += 1;
            }
            mds_light_base(&mut s);
        }
    }
    debug_assert_eq!(n, BOXES);
    s
}

#[inline(always)]
fn powers(x: F) -> [F; 4] {
    let u = x * x;
    let v = u * x;
    let w = u * u;
    [u, v, w, v * w]
}

struct Pass<'a> {
    projection: Option<&'a Projection>,
    read: Option<&'a Readout<'a>>,
    plan: Option<&'a matrix::Plan<'a>>,
    gram: usize,
    store: bool,
}
impl Pass<'_> {
    fn commit(&self) -> bool {
        self.projection.is_none() || self.read.is_some()
    }
}

/// Slots 0..117 are paired by parity. Pad the final five pairs with
/// zeros. A new tile always covers the same 16 consecutive addresses.
#[inline(always)]
fn accumulate(proj: &Projection, cells: &mut [Cell], i: usize, x: F, p: [F; 4]) {
    let [u, v, t] = proj.factors[i].apply(x, p);
    let row = &mut cells[(i / 2) >> proj.shift];
    row.u[i % 2] += u;
    row.v[i % 2] += v;
    row.t += t;
}

/// In the private reader every S-box output comes from the sealed
/// power column. In particular this function never raises x to a power.
fn read_page(s: State, p: &Powers, proj: &Projection, rows: &mut [Cell], base: usize) -> State {
    walk(s, |i, x| {
        accumulate(proj, rows, base + i, x, p[i]);
        p[i][3]
    })
}

fn write_page(s: State, p: &mut Powers) -> State {
    walk(s, |i, x| {
        p[i] = powers(x);
        p[i][3]
    })
}

fn serialize(p: &Powers, h: &mut Sha384) {
    let mut bytes = [0u8; BOXES * 32];
    for (b, x) in bytes
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(p.iter().flatten())
    {
        *b = x.to_canonical_u64().to_le_bytes();
    }
    h.update(bytes);
}

fn page(
    pass: &Pass<'_>,
    part: &mut Partial,
    cells: &mut [Cell],
    j: usize,
    s: State,
    id: matrix::Index<'_>,
) -> State {
    let base = 2 * PAGE * j;
    if pass.commit() {
        let mut p = [[F::ZERO; 4]; BOXES];
        let result = write_page(s, &mut p);
        serialize(&p, &mut part.h);
        if let Some(plan) = pass.plan {
            plan.page(&mut part.acc, &id, &p);
        }
        if let Some(proj) = pass.projection {
            return read_page(s, &p, proj, cells, base);
        }
        result
    } else {
        let proj = pass.projection.expect("projection pass");
        walk(s, |i, x| {
            let p = powers(x);
            accumulate(proj, cells, base + i, x, p);
            p[3]
        })
    }
}

struct Partial {
    acc: matrix::Acc,
    gram: Gram,
    entries: Vec<(usize, Cell)>,
    h: Sha384,
    leaf: E,
    cell: Cell,
    count: u64,
}
impl Partial {
    fn new(n: usize) -> Self {
        Self {
            acc: matrix::Acc::ZERO,
            gram: Gram::new(n),
            entries: Vec::new(),
            h: Sha384::new(),
            leaf: E::ZERO,
            cell: Cell::ZERO,
            count: 0,
        }
    }

    fn tile(&mut self, pass: &Pass<'_>, class: usize, j: usize, rows: &mut [Cell]) {
        let index = (class * SIZE + j) / BATCH;
        debug_assert!(class < 15 && j < SIZE && j.is_multiple_of(BATCH));
        if let Some(proj) = pass.projection {
            let live = &mut rows[..TILE >> proj.shift];
            proj.weigh(live, index);
            if pass.gram != 0 {
                self.gram.add(live);
            } else if pass.store {
                self.entries.push((index, live[0]));
            } else {
                self.cell.add(live[0]);
            }
            live.fill(Cell::ZERO);
        }
        self.count += if class >= 12 && j == 0 { 15 } else { 16 };
    }
}

/// Hash chunks in deterministic address order. Bound the number of
/// temporary page digests and table writes even at the bottom layer.
struct Sweep<'a> {
    pass: Pass<'a>,
    table: Option<&'a mut [Cell]>,
    gram: Option<&'a mut Gram>,
    total: Partial,
}

impl Sweep<'_> {
    fn group(&mut self, parts: Vec<Partial>) {
        for part in parts {
            if self.pass.commit() {
                self.total.h.update(part.h.finalize());
            }
            if let Some(g) = self.gram.as_mut() {
                g.join(part.gram);
            }
            if let Some(dst) = self.table.as_mut() {
                for (idx, row) in part.entries {
                    dst[idx] = row;
                }
            }
            if self.pass.plan.is_some() {
                self.total.acc.merge(part.acc);
            }
            self.total.leaf += part.leaf;
            self.total.cell.add(part.cell);
            self.total.count += part.count;
        }
    }

    fn leaves(&mut self, panel: &Panel, phase: usize) -> Result<Vec<Digest>> {
        let width = WIDTHS[phase];
        let len = width + SALT;
        let mut leaves = vec![Digest::ZERO; SIZE];
        for b in 0..BLOCKS {
            let block = Block::make(panel, b)?;
            ensure!(
                block.columns.len() == width
                    && block.salts.len() == D
                    && block.columns.iter().all(|c| c.len() == D)
            );
            let kernel = self.pass.read.map(|r| r.weights(b)).transpose()?;
            let pass = &self.pass;
            let parts = leaves[b * D..(b + 1) * D]
                .par_chunks_mut(256)
                .enumerate()
                .map(|(section, dest)| {
                    let mut part = Partial::new(pass.gram);
                    let mut cells = [Cell::ZERO; TILE];
                    for (batch, out) in dest.as_chunks_mut::<BATCH>().0.iter_mut().enumerate() {
                        let start = 256 * section + BATCH * batch;
                        let mut raw = [[F::ZERO; 40]; BATCH];
                        let mut state = [[F::ZERO; 12]; BATCH];
                        for (i, row) in raw.iter_mut().enumerate() {
                            let idx = start + i;
                            for (v, col) in row.iter_mut().zip(&block.columns) {
                                *v = col[idx];
                            }
                            row[width..len].copy_from_slice(&block.salts[idx]);
                            if pass.commit() {
                                for x in &row[..len] {
                                    part.h.update(x.to_canonical_u64().to_le_bytes());
                                }
                            }
                            if let (Some(r), Some(w)) = (pass.read, &kernel) {
                                part.leaf += r.eval(phase, b * D + idx, row, w[idx]);
                            }
                            state[i][8] = F::from_canonical_usize(len + 1);
                        }
                        for k in 0..len.div_ceil(8) {
                            let n = (len - 8 * k).min(8);
                            for i in 0..BATCH {
                                state[i][..n].copy_from_slice(&raw[i][8 * k..8 * k + n]);
                                let id = matrix::Index {
                                    class: CLASSES[phase - 1] + k,
                                    j: b * D + start + i,
                                    raw: &raw[i][8 * k..8 * k + n],
                                    kernel: kernel.as_ref().map_or(E::ZERO, |v| v[start + i]),
                                };
                                state[i] = page(pass, &mut part, &mut cells, i, state[i], id);
                            }
                            part.tile(pass, CLASSES[phase - 1] + k, b * D + start, &mut cells);
                        }
                        for (d, s) in out.iter_mut().zip(state) {
                            d.elements.copy_from_slice(&s[..4]);
                        }
                    }
                    part
                })
                .collect();
            self.group(parts);
        }
        Ok(leaves)
    }

    fn compress(&mut self, mut children: Vec<Digest>, class: usize) -> Digest {
        let mut cells = [Cell::ZERO; TILE];
        while children.len() > BATCH {
            let n = children.len() / 2;
            let mut parents = vec![Digest::ZERO; n];
            for (window, group) in parents.chunks_mut(256 * 256).enumerate() {
                let pass = &self.pass;
                let parts = group
                    .par_chunks_mut(256)
                    .enumerate()
                    .map(|(section, output)| {
                        let mut part = Partial::new(pass.gram);
                        let mut rows = [Cell::ZERO; TILE];
                        for (batch, dst) in output.as_chunks_mut::<BATCH>().0.iter_mut().enumerate()
                        {
                            let offset = 256 * (256 * window + section) + BATCH * batch;
                            for (i, d) in dst.iter_mut().enumerate() {
                                let j = 2 * (offset + i);
                                let s = join(children[j], children[j + 1]);
                                let z = page(
                                    pass,
                                    &mut part,
                                    &mut rows,
                                    i,
                                    s,
                                    matrix::Index::heap(class, n + offset + i),
                                );
                                d.elements.copy_from_slice(&z[..4]);
                            }
                            part.tile(pass, class, n + offset, &mut rows);
                        }
                        part
                    })
                    .collect();
                self.group(parts);
            }
            children = parents;
        }
        // Heap addresses 1..15 share the final tile. Zero is unused.
        let mut nodes = [Digest::ZERO; 2 * BATCH];
        nodes[BATCH..].copy_from_slice(&children);
        let mut part = Partial::new(self.pass.gram);
        for j in (1..BATCH).rev() {
            let s = join(nodes[2 * j], nodes[2 * j + 1]);
            let z = page(
                &self.pass,
                &mut part,
                &mut cells,
                j,
                s,
                matrix::Index::heap(class, j),
            );
            nodes[j].elements.copy_from_slice(&z[..4]);
        }
        part.tile(&self.pass, class, 0, &mut cells);
        self.group(vec![part]);
        nodes[1]
    }
}

fn join(left: Digest, right: Digest) -> State {
    let mut s = [F::ZERO; 12];
    s[..4].copy_from_slice(&left.elements);
    s[4..8].copy_from_slice(&right.elements);
    s
}

pub(super) struct Report {
    pub(super) acc: matrix::Acc,
    pub(super) hash: [u8; FINGERPRINT],
    pub(super) cell: Cell,
    pub(super) roots: [Digest; 3],
    pub(super) leaf: E,
}

/// Seven passes in total. Each regenerates all three ordered roots and
/// rejects a mismatch. The commit and both read passes SHA-hash the
/// canonical base words. No hash path or subtree advice is taken as input.
pub(super) fn sweep(
    panels: [&Panel; 3],
    roots: [Digest; 3],
    projection: Option<&Projection>,
    gram: Option<&mut Gram>,
    table: Option<&mut [Cell]>,
    read: Option<&Readout<'_>>,
    plan: Option<&matrix::Plan<'_>>,
) -> Result<Report> {
    let side = gram.as_ref().map_or(0, |g| g.side);
    let pass = Pass {
        projection,
        read,
        plan,
        gram: side,
        store: table.is_some(),
    };
    ensure!(
        plan.is_some() == read.is_some()
            && match (projection, side, &table, read) {
                (None, 0, None, Some(_)) => true,
                (None, 0, None, None) => true,
                (Some(p), 0, Some(t), None) => p.shift == EARLY && t.len() == 1 << LATE,
                (Some(p), 0, None, Some(_)) => p.terminal.is_some(),
                (Some(p), n, None, None) => matches!((p.shift, n), (0, 4) | (2, 8) | (5, 32)),
                _ => false,
            },
        "trace pass"
    );
    let mut state = Sweep {
        pass,
        table,
        gram,
        total: Partial::new(0),
    };
    state.total.h.update(TAG);
    let mut computed = [Digest::ZERO; 3];
    for (i, panel) in panels.into_iter().enumerate() {
        let timer = Instant::now();
        let layer = state.leaves(panel, i + 1)?;
        let root = state.compress(layer, 12 + i);
        ensure!(root == roots[i], "power phase {}", i + 1);
        computed[i] = root;
        eprintln!(
            "trace_phase={} permutations={} elapsed_ms={}",
            i + 1,
            state.total.count,
            timer.elapsed().as_millis()
        );
    }
    ensure!(state.total.count == PERMUTATIONS);
    Ok(Report {
        acc: state.total.acc,
        hash: state.total.h.finalize().into(),
        cell: state.total.cell,
        roots: computed,
        leaf: state.total.leaf,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_read_and_replay_all_33_rounds() -> Result<()> {
        let mut rng = ChaCha20Rng::from_seed([12; 32]);
        let blind = Blind::fresh()?;
        let mut power = [[F::ZERO; 4]; BOXES];
        let state: State = std::array::from_fn(|_| F::sample(&mut rng));
        let original = state;
        let actual = write_page(state, &mut power);
        assert_eq!(
            actual,
            plonky2::hash::poseidon2::reference_permutation(original)
        );
        let mut ext = || E::sample(&mut rng);
        let coins = Coins {
            theta: ext(),
            address: std::array::from_fn(|_| ext()),
        };
        let dense = Projection::new(&coins, &[]);
        let mut values = [Cell::ZERO; TILE];
        assert_eq!(actual, read_page(original, &power, &dense, &mut values, 0));
        let mut bad = power;
        bad[BOXES - 1][3] += F::ONE;
        assert_ne!(
            actual,
            read_page(original, &bad, &dense, &mut [Cell::ZERO; TILE], 0)
        );
        let mut changed = power;
        changed[0][0] += F::ONE;
        let mut wrong = [Cell::ZERO; TILE];
        assert_eq!(actual, read_page(original, &changed, &dense, &mut wrong, 0));
        assert_ne!(wrong[0].value(), E::ZERO);

        let mut part = Partial::new(4);
        let pass = Pass {
            projection: Some(&dense),
            read: None,
            plan: None,
            gram: 4,
            store: false,
        };
        let mut state = actual;
        for j in 1..BATCH {
            state = page(
                &pass,
                &mut part,
                &mut values,
                j,
                state,
                matrix::Index::heap(13, j),
            );
        }
        let loc = 5 * SIZE / BATCH + 173;
        dense.weigh(&mut values, loc);
        assert!(values.iter().all(|v| v.value() == E::ZERO));

        // Check the whole masked transcript at the full dimension. All
        // nonzero rows come from the actual tile and the separate pads.
        let mut p = Prover::new(Fs::new(), &blind);
        let mut direct = values.to_vec();
        for side in [4, 8, 32] {
            let mut g = Gram::new(side);
            g.add(&direct);
            let first = p.point.len();
            g.run(&mut p)?;
            for &x in &p.point[first..] {
                direct = direct
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| pair[0].at(pair[1], x))
                    .collect();
            }
            let verify = Projection::new(&coins, &p.point);
            let mut check = [Cell::ZERO; TILE];
            let mut s = original;
            for j in 0..BATCH {
                write_page(s, &mut power);
                s = read_page(s, &power, &verify, &mut check, j * 2 * PAGE);
            }
            verify.weigh(&mut check[..direct.len()], loc);
            assert_eq!(&direct, &check[..direct.len()]);
        }
        assert_eq!(direct.len(), 1);
        let mut left = direct[0];
        let mut pad = Cell::ZERO;
        pad.u = blind
            .pad
            .map(|x| x * p.point.iter().copied().product::<E>());
        for bit in 0..LATE {
            let at = (loc >> bit) & 1;
            let (c, end) = if at == 0 {
                (left.value(), E::ZERO)
            } else {
                (E::ZERO, left.value())
            };
            let include = loc >> (bit + 1) == ((1usize << (LATE - bit - 1)) - 1);
            let mut d = left.product(left);
            if include {
                d -= pad.product(left);
            }
            let x = p.round(c, d, end)?;
            left = left.scaled(if at == 0 { E::ONE - x } else { x });
            pad = pad.scaled(x);
        }
        let point: [E; ROUNDS] = p.point.clone().try_into().unwrap();
        let proj = Projection::new(&coins, &point);
        let mut verifier = [Cell::ZERO; TILE];
        let mut s = original;
        for j in 0..BATCH {
            write_page(s, &mut power);
            s = read_page(s, &power, &proj, &mut verifier, j * 2 * PAGE);
        }
        proj.weigh(&mut verifier[..1], loc);
        assert_eq!(verifier[0], left);
        left.add(pad);
        assert_eq!(left.value() + blind.mask_at(&point), p.next);
        Ok(())
    }

    #[test]
    fn compression_levels_and_trace_serialization() -> Result<()> {
        let mut rng = ChaCha20Rng::from_seed([30; 32]);
        let leaves = (0..512)
            .map(|_| Digest {
                elements: std::array::from_fn(|_| F::sample(&mut rng)),
            })
            .collect::<Vec<_>>();
        let root = super::super::compress(&mut leaves.clone());
        let commit = |input: Vec<Digest>| {
            let pass = Pass {
                projection: None,
                read: None,
                plan: None,
                gram: 0,
                store: false,
            };
            let mut s = Sweep {
                pass,
                table: None,
                gram: None,
                total: Partial::new(0),
            };
            let r = s.compress(input, 12);
            (r, s.total.h.finalize(), s.total.count)
        };
        let a = commit(leaves.clone());
        assert_eq!(a.0, root);
        assert_eq!(a.2, 511);
        assert_eq!(a, commit(leaves.clone()));
        let mut other = leaves;
        other.swap(0, 511);
        let b = commit(other);
        assert_ne!(a.0, b.0);
        assert_ne!(a.1, b.1);
        Ok(())
    }
}
