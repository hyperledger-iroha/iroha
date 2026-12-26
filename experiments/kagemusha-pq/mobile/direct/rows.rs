//! Source rows in increasing query order, then one row for every distinct
//! chunk index and the four authentication frontiers in commitment order.
//! Each leaf includes its own salt. Restore P_0 from D when possible,
//! then M(x) from T(x) at each source. Hash the complete leaves.

use super::paths::Paths;
use super::*;
use plonky2::{fri::oracle::SALT_SIZE, util::reverse_bits};
use std::collections::{BTreeMap, BTreeSet};

const SHIFT: usize = R.ilog2() as usize;
const CHUNK_DEPTH: usize = DEPTH - SHIFT;
const DEPTHS: [usize; 4] = [DEPTH, DEPTH, DEPTH, CHUNK_DEPTH];
const SOURCE_WIDTHS: [usize; 3] = [WIDTHS[0], WIDTHS[1], WIDTHS[2] + 2];
pub(super) const SOURCE_WORDS: usize = COLUMNS + 3 * SALT_SIZE;
pub(super) const CHUNK_WORDS: usize = 2 * (R - 1) + SALT_SIZE;

/// A zero first weight forces P_0 onto the wire. No explicit flag is sent.
pub(super) fn component_words(rho: &[E]) -> usize {
    CHUNK_WORDS + 2 * usize::from(rho.first() == Some(&E::ZERO))
}

/// Only a circuit witness needs the full rows and expanded sibling lists.
/// The native measurement retains only the leaf hashes during verification.
#[derive(Default)]
pub(super) struct Tree {
    hashes: BTreeMap<usize, Digest>,
    #[cfg(test)]
    pub words: BTreeMap<usize, Vec<F>>,
    #[cfg(test)]
    pub paths: Paths,
}

impl Tree {
    fn insert(&mut self, index: usize, row: &[F]) {
        self.hashes.insert(index, H::hash_leaf(row));
        #[cfg(test)]
        self.words.insert(index, row.to_vec());
    }
}

pub(super) fn draws(sponge: &mut Sponge, reveal: &[E]) -> Vec<usize> {
    for value in reveal {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(value));
    }
    sponge
        .get_n_challenges(QUERIES)
        .into_iter()
        .map(|x| (x.to_canonical_u64() as usize) & ((1 << DEPTH) - 1))
        .collect()
}

// Bit reversal puts queries sharing U = x^R / s^(R-1) next to each other.
fn chunk_indices(indices: &BTreeSet<usize>) -> impl Iterator<Item = usize> + '_ {
    let mut previous = None;
    indices
        .iter()
        .map(|&i| i >> SHIFT)
        .filter(move |&i| previous.replace(i) != Some(i))
}

pub(super) fn chunk_count(indices: &BTreeSet<usize>) -> usize {
    chunk_indices(indices).count()
}

fn validate_indices(indices: &BTreeSet<usize>) -> Result<()> {
    ensure!(
        indices.len() <= QUERIES && indices.last().is_some_and(|&i| i < 1 << DEPTH),
        "wrong source query set"
    );
    Ok(())
}

pub(super) fn open(
    trees: &[Batch; 3],
    chunks: &Batch,
    indices: &BTreeSet<usize>,
    rho: &[E],
    words: &mut Vec<F>,
) -> Result<()> {
    validate_indices(indices)?;
    ensure!(rho.len() == R + 1, "wrong projection weight count");
    let batches = trees.iter().chain([chunks]);
    let widths = SOURCE_WIDTHS.into_iter().chain([2 * R]);
    for ((batch, width), depth) in batches.zip(widths).zip(DEPTHS) {
        ensure!(
            batch.blinding
                && batch.polynomials.len() == width
                && batch.degree_log.checked_add(batch.rate_bits) == Some(depth)
                && batch.merkle_tree.cap.0.len() == 1,
            "invalid opening batch"
        );
    }

    let mut paths = [const { Paths::new() }; 4];
    for &i in indices {
        for (j, tree) in trees.iter().enumerate() {
            let (row, path) = tree.open_row(i);
            ensure!(
                row.len() == SOURCE_WIDTHS[j] + SALT_SIZE && path.siblings.len() == DEPTH,
                "wrong source opening shape"
            );
            // Skip M(x) in the third tree, retaining its original salt.
            words.extend_from_slice(&row[..WIDTHS[j]]);
            words.extend_from_slice(&row[SOURCE_WIDTHS[j]..]);
            paths[j].insert(i, path.siblings);
        }
    }
    for index in chunk_indices(indices) {
        let (row, path) = chunks.open_row(index);
        ensure!(
            row.len() == CHUNK_WORDS + 2 && path.siblings.len() == CHUNK_DEPTH,
            "wrong chunk opening shape"
        );
        words.extend_from_slice(&row[row.len() - component_words(rho)..]);
        paths[3].insert(index, path.siblings);
    }
    for (tree, depth) in paths.iter().zip(DEPTHS) {
        words.extend(paths::pack(tree, depth)?);
    }
    Ok(())
}

fn take<'a>(input: &mut &'a [F], n: usize) -> Result<&'a [F]> {
    let (part, rest) = input.split_at_checked(n).context("truncated opening row")?;
    *input = rest;
    Ok(part)
}

pub(super) fn check(
    input: &[F],
    roots: &[Digest; 4],
    indices: &BTreeSet<usize>,
    reveal: &[E],
    correction: &[E],
    weights: &projection::Weights,
    rho: &[E],
) -> Result<[Tree; 4]> {
    validate_indices(indices)?;
    ensure!(reveal.len() == K, "wrong chunk disclosure length");
    ensure!(rho.len() == R + 1, "wrong projection weight count");
    let inverse = (rho[0] != E::ZERO).then(|| rho[0].inverse());
    let (mut source, mut input) = input
        .split_at_checked(SOURCE_WORDS * indices.len())
        .context("truncated source rows")?;
    let mut trees: [Tree; 4] = Default::default();
    let omega = F::primitive_root_of_unity(DEPTH);
    let mut previous = None;
    let mut points = [E::ZERO; R];
    for &i in indices {
        let x = F::coset_shift() * omega.exp_u64(reverse_bits(i, DEPTH) as u64);
        // Adjacent positions sharing U use one authenticated component row.
        let index = i >> SHIFT;
        if previous.replace(index) != Some(index) {
            let row = take(&mut input, component_words(rho))?;
            let sent = &row[..row.len() - SALT_SIZE];
            points = chunks::recover(x, &extension(sent)?, rho, reveal, inverse)?;
            let mut full = [F::ZERO; 2 * R + SALT_SIZE];
            full[..2].copy_from_slice(&FieldExtension::<2>::to_basefield_array(&points[0]));
            full[2..].copy_from_slice(&row[row.len() - CHUNK_WORDS..]);
            trees[3].insert(index, &full);
        }
        let mut values = [F::ZERO; COLUMNS];
        let mut offset = 0;
        for (j, width) in WIDTHS.into_iter().enumerate() {
            let row = take(&mut source, width + SALT_SIZE)?;
            values[offset..offset + width].copy_from_slice(&row[..width]);
            offset += width;
            if j == 2 {
                // The source equation has unit coefficient on M(x).
                let t = chunks::evaluate(&points, x);
                let mask = t - weights.target(x, &values, E::ZERO, correction)?;
                let mut full = [F::ZERO; SOURCE_WIDTHS[2] + SALT_SIZE];
                full[..width].copy_from_slice(&row[..width]);
                full[width..width + 2]
                    .copy_from_slice(&FieldExtension::<2>::to_basefield_array(&mask));
                full[width + 2..].copy_from_slice(&row[width..]);
                trees[j].insert(i, &full);
            } else {
                trees[j].insert(i, row);
            }
        }
    }
    ensure!(source.is_empty(), "trailing source data");
    for ((tree, &root), depth) in trees.iter_mut().zip(roots).zip(DEPTHS) {
        let hashes = std::mem::take(&mut tree.hashes);
        let _paths = paths::verify(hashes, depth, root, &mut input)?;
        #[cfg(test)]
        {
            tree.paths = _paths;
        }
    }
    ensure!(input.is_empty(), "trailing opening data");
    Ok(trees)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_absorbs_the_entire_disclosure_and_sets_are_bounded() {
        let mut q = vec![E::ZERO; K];
        let initial = draws(&mut Sponge::new(), &q);
        assert!(initial.len() <= QUERIES && !initial.is_empty());
        assert!(initial.iter().all(|&i| i < 1 << DEPTH));
        for i in [0, K / 2, K - 1] {
            q[i] = E::from_basefield_array([F::ONE, F::TWO]);
            assert_ne!(initial, draws(&mut Sponge::new(), &q));
            q[i] = E::ZERO;
        }
    }

    #[test]
    fn shifted_indices_are_unique_sorted_and_bounded() {
        let indices = BTreeSet::from([32, 3, 0, 31, 32, 33, (1 << DEPTH) - 1]);
        assert_eq!(chunk_count(&indices), 3);
        assert_eq!(chunk_indices(&indices).collect::<Vec<_>>(), [0, 1, 65535]);
        let trees = std::array::from_fn(|_| Batch::default());
        let chunks = Batch::default();
        let rho = [E::ONE; R + 1];
        for bad in [
            BTreeSet::new(),
            BTreeSet::from([1 << DEPTH]),
            (0..=QUERIES).collect(),
        ] {
            assert!(validate_indices(&bad).is_err());
            assert!(open(&trees, &chunks, &bad, &rho, &mut Vec::new()).is_err());
        }
        assert!(open(&trees, &chunks, &indices, &rho, &mut Vec::new()).is_err());
        assert!(open(&trees, &chunks, &indices, &rho[1..], &mut Vec::new()).is_err());
    }

    #[test]
    fn adjacent_source_leaves_share_one_chunk_and_authenticate_all_salts() -> Result<()> {
        // P_0 and P_1 are constant, with all the other columns zero.
        // At indices 0 and 1, x = ±s, so the restored masks must differ.
        let indices = BTreeSet::from([0, 1]);
        let p0 = E::from_basefield_array([F::ONE, F::TWO]);
        let p1 = E::from_basefield_array([F::TWO, F::ONE]);
        let mut sponge = Sponge::new();
        let weights = projection::Weights::draw(
            &mut sponge,
            E::from_basefield_array([F::ONE, F::ONE]),
            &[E::ZERO; COLUMNS + NEXT],
        )?;
        let mut rho = chunks::draw(&mut sponge);
        for first in [p1, E::ZERO] {
            rho[0] = first;
            let mut reveal = vec![E::ZERO; K];
            reveal[0] = first * p0 + rho[1] * p1;
            let mut input = Vec::new();
            let mut roots = [Digest::ZERO; 4];
            let mut salts = Vec::new();
            // Build both source paths and the shared component independently.
            for (i, x) in [F::coset_shift(), -F::coset_shift()]
                .into_iter()
                .enumerate()
            {
                let mask = p0 + E::from(x) * p1;
                for (j, width) in SOURCE_WIDTHS.into_iter().enumerate() {
                    let mut row = vec![F::ZERO; width + SALT_SIZE];
                    if j == 2 {
                        row[width - 2..width]
                            .copy_from_slice(&FieldExtension::<2>::to_basefield_array(&mask));
                    }
                    row[width] = F::from_canonical_usize(3 * i + j + 1);
                    let hash = H::hash_leaf(&row);
                    roots[j] = if i == 0 {
                        hash
                    } else {
                        H::two_to_one(roots[j], hash)
                    };
                    input.extend_from_slice(&row[..WIDTHS[j]]);
                    salts.push(input.len());
                    input.extend_from_slice(&row[width..]);
                }
            }
            assert_eq!(input.len(), 2 * SOURCE_WORDS);
            let mut chunk = [F::ZERO; 2 * R + SALT_SIZE];
            chunk[..2].copy_from_slice(&FieldExtension::<2>::to_basefield_array(&p0));
            chunk[2..4].copy_from_slice(&FieldExtension::<2>::to_basefield_array(&p1));
            chunk[2 * R] = F::from_canonical_usize(7);
            roots[3] = H::hash_leaf(&chunk);
            let skip = if first == E::ZERO { 0 } else { 2 };
            input.extend_from_slice(&chunk[skip..]);
            salts.push(input.len() - SALT_SIZE);
            let end = 2 * SOURCE_WORDS + component_words(&rho);
            assert_eq!(input.len(), end);
            for (tree, root) in roots.iter_mut().enumerate() {
                for level in usize::from(tree < 3)..DEPTHS[tree] {
                    let sibling = H::hash_leaf(&[F::from_canonical_usize(32 * tree + level)]);
                    input.extend(sibling.elements);
                    *root = H::two_to_one(*root, sibling);
                }
            }
            let verify = |data: &[F], disclosure: &[E], weights_rho: &[E]| {
                check(
                    data,
                    &roots,
                    &indices,
                    disclosure,
                    &[E::ZERO; CORRECTION],
                    &weights,
                    weights_rho,
                )
            };
            let recovered = verify(&input, &reveal, &rho)?;
            assert_eq!(recovered[3].words.len(), 1);
            assert_eq!(recovered[3].words[&0], chunk);
            for (i, x) in [F::coset_shift(), -F::coset_shift()]
                .into_iter()
                .enumerate()
            {
                let mask = p0 + E::from(x) * p1;
                assert_eq!(
                    recovered[2].words[&i][WIDTHS[2]..WIDTHS[2] + 2],
                    FieldExtension::<2>::to_basefield_array(&mask)
                );
            }
            for (j, tree) in recovered.iter().enumerate() {
                for (&i, row) in &tree.words {
                    let mut digest = H::hash_leaf(row);
                    assert_eq!(tree.paths[&i].len(), DEPTHS[j]);
                    for (level, &sibling) in tree.paths[&i].iter().enumerate() {
                        digest = if i >> level & 1 == 0 {
                            H::two_to_one(digest, sibling)
                        } else {
                            H::two_to_one(sibling, digest)
                        };
                    }
                    assert_eq!(digest, roots[j]);
                }
            }
            assert!(verify(&input, &reveal, &rho[1..]).is_err());
            reveal[0] += E::ONE;
            assert!(verify(&input, &reveal, &rho).is_err());
            reveal[0] -= E::ONE;
            for offset in salts.into_iter().chain([0, SOURCE_WORDS, 2 * SOURCE_WORDS]) {
                input[offset] += F::ONE;
                assert!(verify(&input, &reveal, &rho).is_err());
                input[offset] -= F::ONE;
            }
            for len in [SOURCE_WORDS - 1, end - 1, input.len() - 1] {
                assert!(verify(&input[..len], &reveal, &rho).is_err());
            }
            let mut wrong_shape = input.clone();
            let start = 2 * SOURCE_WORDS;
            if first == E::ZERO {
                wrong_shape.drain(start..start + 2);
            } else {
                wrong_shape.splice(start..start, chunk[..2].iter().copied());
            }
            assert!(verify(&wrong_shape, &reveal, &rho).is_err());
            input.push(F::ZERO);
            assert!(verify(&input, &reveal, &rho).is_err());
        }
        Ok(())
    }
}
