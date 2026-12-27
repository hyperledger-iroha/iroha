//! Private streaming verification over the complete three oracles. No
//! sibling hashes, selected rows or retained tree nodes are inputs.
//! TODO: supply a hiding proof of this terminal linear functional within
//! 1,816 bytes. The signed control still verifies all of its FRI proofs.
use super::*;
use plonky2::fri::striped::{coset_fft_in_leaf_order, coset_twiddles};

const DEPTH: usize = D.ilog2() as usize;
const SIZE: usize = 1 << BITS;
const BLOCKS: usize = SIZE / D;
const BYTES: u64 = SIZE as u64 * (fold::COUNT + 3 * SALT) as u64 * 8;
const _: () = assert!(D == 4 * N && DEPTH == 17 && BLOCKS == 64 && BYTES == 5_637_144_576);

/// The producer alone has the coefficients and leaf RNG. Blocks have
/// no codec and are dropped immediately after processing.
struct Block {
    columns: Vec<Vec<F>>,
    salts: Vec<[F; SALT]>,
}

impl Block {
    fn make(panel: &Panel, b: usize) -> Result<Self> {
        ensure!(b < BLOCKS);
        let roots = coset_twiddles(DEPTH, point(b * D));
        let columns = panel
            .polynomials
            .par_iter()
            .map(|p| {
                let mut v = p.clone();
                coset_fft_in_leaf_order(&mut v, &roots);
                v
            })
            .collect();
        Ok(Self {
            columns,
            salts: panel.block_salts(b)?,
        })
    }

    fn digest(&self, phase: usize) -> Result<Digest> {
        ensure!((1..=3).contains(&phase));
        let width = WIDTHS[phase];
        ensure!(self.columns.len() == width && self.salts.len() == D);
        ensure!(self.columns.iter().all(|v| v.len() == D));
        let mut leaves: Vec<_> = (0..D)
            .into_par_iter()
            .map(|i| {
                let mut row = [F::ZERO; WIDTHS[1] + SALT];
                for (x, col) in row.iter_mut().zip(&self.columns) {
                    *x = col[i];
                }
                row[width..width + SALT].copy_from_slice(&self.salts[i]);
                H::hash_leaf(&row[..width + SALT])
            })
            .collect();
        // Independently rebuild all levels. No Tree checkpoints are read.
        leaves.par_chunks_exact_mut(tree::GROUP).for_each(|part| {
            let hash = compress(part);
            part[0] = hash;
        });
        let mut top = leaves
            .as_chunks::<{ tree::GROUP }>()
            .0
            .iter()
            .map(|a| a[0])
            .collect::<Vec<_>>();
        Ok(compress(&mut top))
    }
}

fn compress(nodes: &mut [Digest]) -> Digest {
    let mut n = nodes.len();
    debug_assert!(n.is_power_of_two());
    while n > 1 {
        n /= 2;
        for j in 0..n {
            nodes[j] = H::two_to_one(nodes[2 * j], nodes[2 * j + 1]);
        }
    }
    nodes[0]
}

/// Product of low-bit-first equality factors with successive squares of p.
fn kernel(coords: &[E], mut p: F) -> E {
    let mut out = E::ONE;
    for &r in coords {
        out *= E::ONE + r * E::from(p - F::ONE);
        p *= p;
    }
    out
}

/// All four probes use the inverse transform of length 2^23. The degree
/// probe removes high address zero and includes all 63 remaining blocks.
/// For every aligned quartet u^4 is shared. u^D is common to the block.
fn dual(b: usize, rows: &[E], guard: &[E; BITS]) -> Result<Vec<[E; 4]>> {
    ensure!(b < BLOCKS && rows.len() == BITS_ROW);
    let mut u = point(b * D).inverse();
    let step = F::primitive_root_of_unity(DEPTH).inverse();
    let scale = E::from(F::from_canonical_usize(SIZE).inverse());
    let tail = scale
        * (kernel(&guard[DEPTH..], u.exp_power_of_2(DEPTH)) - kernel(&guard[DEPTH..], F::ZERO));
    let mut inverse = vec![F::ZERO; D];
    for j in 0..D {
        inverse[reverse_bits(j, DEPTH)] = u;
        u *= step;
    }
    let mut out = vec![[E::ZERO; 4]; D];
    out.par_chunks_exact_mut(4)
        .zip_eq(inverse.par_chunks_exact(4))
        .for_each(|(chunk, us)| {
            let p = us[0].exp_power_of_2(2);
            let basis = scale * kernel(rows, p);
            let high = tail * kernel(&guard[2..DEPTH], p);
            for (w, &u) in chunk.iter_mut().zip(us) {
                let first = basis * E::from(u);
                let second = first * E::from(u);
                *w = [
                    first,
                    second,
                    second * E::from(u),
                    high * kernel(&guard[..2], u),
                ];
            }
        });
    Ok(out)
}

struct Stream {
    blocks: [[Digest; BLOCKS]; 3],
    next: usize,
    trace: fold::Trace,
    pads: [E; fold::SENT],
}

impl Stream {
    fn new() -> Self {
        Self {
            blocks: [[Digest::ZERO; BLOCKS]; 3],
            next: 0,
            trace: [[E::ZERO; 4]; fold::COUNT],
            pads: [E::ZERO; fold::SENT],
        }
    }

    /// The clock fixes both the phase and the offset. Every value read
    /// in the linear functional is part of the same block that is hashed.
    fn absorb(&mut self, b: usize, phase: usize, block: &Block, w: &[[E; 4]]) -> Result<()> {
        ensure!(b < BLOCKS && (1..=3).contains(&phase) && w.len() == D);
        ensure!(self.next == 3 * b + phase - 1, "out of order oracle block");
        let digest = block.digest(phase)?;
        if b == 0 && phase == 3 {
            let v = block.columns.last().context("missing blind group")?;
            let inv = F::from_canonical_u8(4).inverse();
            self.pads = fold::pack(std::array::from_fn(|j| {
                v[4 * j..4 * j + 4].iter().copied().sum::<F>() * inv
            }));
        }
        let base = OFFSETS[phase] - OFFSETS[1];
        let dst = &mut self.trace[base..base + WIDTHS[phase]];
        dst.par_iter_mut()
            .zip_eq(&block.columns)
            .for_each(|(sum, ys)| {
                let mut t = [E::ZERO; 4];
                for (&y, row) in ys.iter().zip(w) {
                    for k in 0..4 {
                        t[k].0[0] += row[k].0[0] * y;
                        t[k].0[1] += row[k].0[1] * y;
                    }
                }
                for k in 0..4 {
                    sum[k] += t[k];
                }
            });
        self.blocks[phase - 1][b] = digest;
        self.next += 1;
        Ok(())
    }

    fn finish(mut self, roots: [Digest; 3], claim: &fold::Claim<E>) -> Result<fold::Trace> {
        ensure!(self.next == 3 * BLOCKS, "incomplete oracle stream");
        for (blocks, root) in self.blocks.iter_mut().zip(roots) {
            ensure!(compress(blocks) == root, "full oracle root mismatch");
        }
        fold::finish(claim, &self.trace, &self.pads)?;
        // Keep every per-column guard in the private audit in addition
        // to the mixed degree condition in the sumcheck.
        ensure!(
            self.trace.iter().all(|r| r[3] == E::ZERO),
            "high coefficient guard"
        );
        Ok(self.trace)
    }
}

pub(super) fn check(
    c: &Fs,
    private: [&Panel; 3],
    roots: [Digest; 3],
    q: &Obligation<E>,
    polys: &[&[F]],
    expected: [E; 3],
) -> Result<()> {
    let bound = std::array::from_fn(|i| E::from(roots[i / 4].elements[i % 4]));
    let cols = equality(&q.point[BITS_ROW..]);
    let (trace, pads) = fold::witness(polys, q)?;
    let tape = fold::prover(c, &bound, q, &trace, &pads)?;
    let claim = fold::reduce(&mut c.clone(), &bound, q, &tape)?;
    let mut stream = Stream::new();
    for b in 0..BLOCKS {
        let w = dual(b, &q.point[..BITS_ROW], &claim.degree)?;
        for (i, panel) in private.iter().enumerate() {
            let block = Block::make(panel, b)?;
            stream.absorb(b, i + 1, &block, &w)?;
        }
    }
    ensure!(stream.pads == pads, "quartet mask differs");
    let actual = stream.finish(roots, &claim)?;
    ensure!(actual == trace, "full interpolation differs");
    for phase in 1..=3 {
        let mut answer = E::ZERO;
        for group in OFFSETS[phase]..OFFSETS[phase] + WIDTHS[phase] {
            for (slot, &v) in lanes(group)[1..].iter().zip(&actual[group - OFFSETS[1]]) {
                if let Lane::Value(i) = *slot {
                    answer += cols[i] * v;
                }
            }
        }
        ensure!(answer == expected[phase - 1], "phase evaluation differs");
    }
    eprintln!(
        "full_domain=ok roots=3 blocks={} leaf_rows={} guards={} private_bytes={} paths=0 rounds={} raw_bytes={} public_authentication_pending=true",
        3 * BLOCKS,
        3 * SIZE,
        fold::COUNT,
        BYTES,
        fold::ROUNDS,
        fold::SENT * 16
    );
    Ok(())
}

#[cfg(test)]
mod tests;
