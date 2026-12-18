//! Compressed quartet openings in ascending order of distinct query index.
//! The prover expands each challenged position once. Every row includes
//! the LDE value of every private column. The mask has its own salt stream.

use super::*;
use crate::multiproof::leaf;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const ROW_WORDS: usize = 4 * (COLUMNS + 4) + 6;
type Paths = BTreeMap<usize, Vec<Digest>>;
type Leaves = BTreeMap<usize, Digest>;

pub(super) fn positions(sponge: &mut Sponge, response: &[E]) -> BTreeSet<usize> {
    for c in response {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(c));
    }
    sponge
        .get_n_challenges(QUERIES)
        .into_iter()
        .map(|x| (x.to_canonical_u64() as usize) & ((1 << DEPTH) - 1))
        .collect()
}

pub(super) fn open(
    trees: &[Batch; 3],
    pad: &Batch,
    indices: &BTreeSet<usize>,
    words: &mut Vec<F>,
) -> Result<()> {
    let mut paths = [const { Paths::new() }; 4];
    for &i in indices {
        for r in 0..4 {
            let pos = 4 * i + r;
            for (j, tree) in trees.iter().enumerate() {
                let (row, path) = tree.open_row(pos);
                ensure!(row.len() == WIDTHS[j] + 4 && path.siblings.len() == DEPTH + 2);
                if r == 0 {
                    paths[j].insert(i, path.siblings[2..].to_vec());
                }
                if j == 0 {
                    words.extend(row);
                } else {
                    // Both salts are regenerated from the wire salt by the
                    // reader. Reconstructing the four roots checks them.
                    words.extend_from_slice(&row[..WIDTHS[j]]);
                }
            }
        }
        let (row, path) = pad.open_row(i);
        ensure!(row.len() == 6);
        words.extend(row);
        paths[3].insert(i, path.siblings);
    }
    for tree in &paths {
        words.extend(paths::pack(tree, DEPTH)?);
    }
    Ok(())
}

fn take<'a>(input: &mut &'a [F], n: usize) -> Result<&'a [F]> {
    let (part, rest) = input.split_at_checked(n).context("truncated opening row")?;
    *input = rest;
    Ok(part)
}

fn quartet([a, b, c, d]: [Digest; 4]) -> Digest {
    H::two_to_one(H::two_to_one(a, b), H::two_to_one(c, d))
}

pub(super) fn check(
    mut input: &[F],
    roots: &[Digest; 4],
    indices: &BTreeSet<usize>,
    response: &[E],
    weights: &projection::Weights,
) -> Result<()> {
    let mut trees = [const { Leaves::new() }; 4];
    for &i in indices {
        let mut values = [[F::ZERO; 4]; COLUMNS];
        let mut hashes = [[Digest::ZERO; 4]; 3];
        for r in 0..4 {
            let mut offset = 0;
            let mut seed = [F::ZERO; 4];
            for (j, width) in WIDTHS.into_iter().enumerate() {
                let row = take(&mut input, width)?;
                for (v, &c) in values[offset..offset + width].iter_mut().zip(row) {
                    v[r] = c;
                }
                offset += width;
                let salt = if j == 0 {
                    seed = take(&mut input, 4)?.try_into()?;
                    seed
                } else {
                    leaf::derive(seed, 4 * i + r, (j + 1) as u8).context("invalid quartet salt")?
                };
                hashes[j][r] = H::hash_leaf(&[row, &salt].concat());
            }
        }
        for (tree, hash) in trees.iter_mut().zip(hashes) {
            tree.insert(i, quartet(hash));
        }
        let pad = take(&mut input, 6)?;
        trees[3].insert(i, H::hash_leaf(pad));
        weights.check(
            response,
            i,
            &values,
            E::from_basefield_array([pad[0], pad[1]]),
        )?;
    }
    for (tree, &root) in trees.into_iter().zip(roots) {
        paths::verify(tree, DEPTH, root, &mut input)?;
    }
    ensure!(input.is_empty(), "trailing opening data");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_absorbs_the_entire_response_and_sets_are_bounded() {
        let mut q = vec![E::ZERO; K];
        let initial = positions(&mut Sponge::new(), &q);
        assert!(initial.len() <= QUERIES && !initial.is_empty());
        assert!(initial.iter().all(|&i| i < 1 << DEPTH));
        for i in [0, K / 2, K - 1] {
            q[i] = E::ONE;
            assert_ne!(initial, positions(&mut Sponge::new(), &q));
            q[i] = E::ZERO;
        }
    }

    #[test]
    fn quartet_is_ordered_and_partial_rows_fail_closed() {
        let nodes = std::array::from_fn(|i| H::hash_leaf(&[F::from_canonical_usize(i)]));
        let [a, b, c, d] = nodes;
        assert_ne!(quartet(nodes), quartet([a, c, b, d]));
        let mut input: &[F] = &[F::ONE; 4];
        assert!(take(&mut input, 5).is_err());
        assert_eq!(take(&mut input, 4).unwrap(), &[F::ONE; 4]);
        assert!(input.is_empty());
    }
}
