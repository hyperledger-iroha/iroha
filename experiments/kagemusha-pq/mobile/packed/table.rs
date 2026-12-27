//! One coefficient-interleaved Reed–Solomon commitment per PLONK phase.
//! One mask lane per private group plus two fully random groups.
use super::*;
use plonky2::field::types::Sample;
use plonky2::fri::striped::{coset_fft_in_leaf_order, coset_twiddles};
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};
use tree::{GROUP, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Value(usize),
    Mask(usize),
    Pad,
}

/// The shifted opening is group 30. Its two Z lanes share the local commitment.
/// Groups 40 and 41 contain only independent mask coefficients.
pub(super) fn lanes(group: usize) -> [Lane; 4] {
    use Lane::*;
    let payload = |i, end| if i < end { Value(i) } else { Pad };
    let triple = |mask, start, end| {
        [
            Mask(mask),
            payload(start, end),
            payload(start + 1, end),
            payload(start + 2, end),
        ]
    };
    match group {
        0..12 => std::array::from_fn(|j| payload(4 * group + j, 47)),
        12..30 => triple(group - 12, 47 + 3 * (group - 12), 100),
        30 => [Mask(18), Value(100), Value(101), Pad],
        31..34 => triple(group - 12, 102 + 3 * (group - 31), 110),
        34..40 => triple(group - 12, 110 + 3 * (group - 34), 126),
        40..42 => std::array::from_fn(|j| Mask(28 + 4 * (group - 40) + j)),
        _ => unreachable!(),
    }
}

pub(super) fn slot(lane: Lane, shifted: bool) -> Option<usize> {
    match (lane, shifted) {
        (Lane::Pad, _) => None,
        (Lane::Value(j), false) => Some(j),
        (Lane::Value(j @ (100 | 101)), true) => Some(j + 26),
        (Lane::Mask(j), false) => Some(128 + j),
        (Lane::Mask(18), true) => Some(164),
        _ => unreachable!(),
    }
}

pub(super) fn point(i: usize) -> F {
    F::coset_shift() * F::primitive_root_of_unity(BITS).exp_u64(reverse_bits(i, BITS) as u64)
}

fn rows(
    polys: &[Vec<F>],
    key: &Option<ChaCha20Rng>,
    first: usize,
    hashes: &mut [Digest],
    open: Option<usize>,
) -> Vec<F> {
    let size = hashes.len();
    assert!(matches!(size, GROUP | D) && first.is_multiple_of(size));
    let shift = point(first);
    let roots = coset_twiddles(size.ilog2() as usize, shift);
    let values: Vec<_> = polys
        .par_iter()
        .map(|p| {
            let mut data = if size == D {
                p.clone()
            } else {
                // Reduce mod X^GROUP - shift^GROUP before the small coset FFT.
                let ratio = shift.exp_u64(size as u64);
                let mut data = vec![F::ZERO; size];
                for (block, r) in p.chunks_exact(size).zip(ratio.powers()) {
                    for (v, &c) in data.iter_mut().zip(block) {
                        *v += c * r;
                    }
                }
                data
            };
            coset_fft_in_leaf_order(&mut data, &roots);
            data
        })
        .collect();
    let mut result = vec![];
    let fill = |j: usize, chunk: &mut [Digest], requested: &mut Vec<F>| {
        let mut rng = key.as_ref().map(|seed| {
            let mut rng = ChaCha20Rng::from_seed(seed.get_seed());
            rng.set_stream(((first + j) / GROUP) as u64);
            rng
        });
        let mut row = Vec::with_capacity(polys.len() + SALT);
        for (i, hash) in chunk.iter_mut().enumerate() {
            row.clear();
            row.extend(values.iter().map(|v| v[j + i]));
            if let Some(r) = &mut rng {
                for _ in 0..SALT {
                    row.push(F::sample(r));
                }
            }
            *hash = H::hash_leaf(&row);
            if open == Some(first + j + i) {
                requested.clone_from(&row);
            }
        }
    };
    if open.is_some() {
        assert_eq!(size, GROUP);
        fill(0, hashes, &mut result);
    } else {
        hashes
            .par_chunks_exact_mut(GROUP)
            .enumerate()
            .for_each(|(i, chunk)| fill(i * GROUP, chunk, &mut Vec::new()));
    }
    result
}

pub(super) struct Panel {
    pub(super) polynomials: Vec<Vec<F>>,
    key: Option<ChaCha20Rng>,
    tree: Tree,
}

impl Panel {
    pub(super) fn commit(phase: usize, raw: &[PolynomialCoeffs<F>]) -> Result<Self> {
        let start = OFFSETS[phase];
        let offset = [0, 47, 100, 110][phase];
        // Building the public fixed tree is deterministic and needs no entropy.
        let mut stream = (phase != 0)
            .then(|| ChaCha20Rng::try_from_rng(&mut SysRng))
            .transpose()
            .map_err(|_| anyhow::anyhow!("mask RNG unavailable"))?;
        ensure!(raw.len() == [47, 53, 10, 16][phase] && raw.iter().all(|p| p.len() == N));
        let mut polynomials = Vec::with_capacity(WIDTHS[phase]);
        for group in start..start + WIDTHS[phase] {
            let mut p = vec![F::ZERO; D];
            for (j, lane) in lanes(group).into_iter().enumerate() {
                let dest = p[j..].iter_mut().step_by(4);
                match lane {
                    Lane::Value(i) => {
                        for (x, &v) in dest.zip(&raw[i - offset].coeffs) {
                            *x = v;
                        }
                    }
                    Lane::Mask(_) => {
                        let rng = stream.as_mut().context("unexpected mask in public tree")?;
                        for x in dest {
                            *x = F::sample(rng);
                        }
                    }
                    Lane::Pad => (),
                }
            }
            polynomials.push(p);
        }
        let key = if phase == 0 {
            None
        } else {
            Some(
                ChaCha20Rng::try_from_rng(&mut SysRng)
                    .map_err(|_| anyhow::anyhow!("leaf RNG unavailable"))?,
            )
        };
        let tree = Tree::commit(BITS, |first, out| {
            rows(&polynomials, &key, first, out, None);
        })?;
        Ok(Self {
            polynomials,
            key,
            tree,
        })
    }

    pub(super) fn root(&self) -> Digest {
        self.tree.root()
    }

    pub(super) fn open(&self, i: usize) -> Result<Opening> {
        let mut row = vec![];
        let siblings = self.tree.open(i, |first, hashes| {
            row = rows(&self.polynomials, &self.key, first, hashes, Some(i));
        })?;
        Ok(Opening { row, siblings })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_lane_and_shift_is_present() {
        let indices: Vec<_> = (0..42).flat_map(lanes).collect();
        let mut actual: Vec<_> = indices
            .into_iter()
            .filter_map(|l| slot(l, false))
            .chain(lanes(30).into_iter().filter_map(|l| slot(l, true)))
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, (0..CLAIMS).collect::<Vec<_>>());
    }

    #[test]
    fn replay_matches_striped_and_direct_evaluation() {
        let poly: Vec<_> = (0..D).map(|i| F::from_canonical_usize(i * i + 1)).collect();
        let key = Some(ChaCha20Rng::from_seed([20; 32]));
        let mut hashes = vec![Digest::ZERO; D];
        let base = D * 23;
        rows(std::slice::from_ref(&poly), &key, base, &mut hashes, None);
        for offset in [0, 13 * GROUP, D - GROUP] {
            let mut sub = vec![Digest::ZERO; GROUP];
            let first = base + offset;
            let i = first + 201;
            let row = rows(std::slice::from_ref(&poly), &key, first, &mut sub, Some(i));
            assert_eq!(sub, hashes[offset..offset + GROUP]);
            assert_eq!(row.len(), 1 + SALT);
            assert_eq!(H::hash_leaf(&row), hashes[i - base]);
            assert_eq!(
                row[0],
                poly.iter().rev().fold(F::ZERO, |a, &c| a * point(i) + c)
            );
        }
    }
}
