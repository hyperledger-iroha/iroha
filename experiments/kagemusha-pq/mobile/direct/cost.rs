//! Count a subset of one batched parent verification in the wallet builder.
//! This uses separate paths for each query. The evaluation points, openings
//! and PLONK transcript prefix are supplied targets. The count excludes the
//! batch arithmetic, links to those targets and the monetary relation.

#[test]
fn direct_recursion_gate_cost() {
    use super::{CORRECTION, DEPTH, K, N, QUERIES, R, WIDTHS};
    use crate::{
        B, F,
        suite::{H, config},
    };
    use plonky2::{
        field::types::Field, fri::oracle::SALT_SIZE, hash::merkle_proofs::MerkleProofTarget,
        iop::challenger::RecursiveChallenger, util::reducing::ReducingFactorTarget,
    };

    let mut builder = B::new(config());
    let correction = builder.add_virtual_extension_targets(CORRECTION);
    let disclosure = builder.add_virtual_extension_targets(K);
    let roots = builder.add_virtual_hashes(4);
    let mut challenger = RecursiveChallenger::<F, H, 2>::new(&mut builder);
    let start = builder.num_gates();

    // Observe calls buffer inputs. The next draw absorbs all buffered
    // blocks and already supplies the first block of challenge words.
    challenger.observe_extension_elements(&correction);
    challenger.observe_hash(&roots[3]);
    let rho = challenger.get_n_extension_challenges(&mut builder, R + 1);
    let weights = builder.num_gates() - start;
    assert_eq!(rho.len(), R + 1);
    assert_eq!(
        weights,
        3 * ((2 * CORRECTION + 4).div_ceil(8) + (2 * (R + 1)).div_ceil(8) - 1)
    );
    challenger.observe_extension_elements(&disclosure);
    let queries = challenger.get_n_challenges(&mut builder, QUERIES);
    let draws = builder.num_gates() - start - weights;
    assert_eq!(draws, 3 * ((2 * K).div_ceil(8) + QUERIES.div_ceil(8) - 1));

    // Count the same extension Horner gadget for both polynomials, at
    // independent supplied base points x and U respectively.
    let [h_rows, d_rows] = [&correction, &disclosure].map(|coefficients| {
        let before = builder.num_gates();
        for _ in 0..QUERIES {
            let point = builder.add_virtual_target();
            let x = builder.convert_to_ext(point);
            let value = ReducingFactorTarget::new(x).reduce(coefficients, &mut builder);
            let claimed = builder.add_virtual_extension_target();
            builder.connect_extension(value, claimed);
        }
        builder.num_gates() - before
    });
    assert_eq!(h_rows, QUERIES * CORRECTION.div_ceil(12));
    assert_eq!(d_rows, QUERIES * K.div_ceil(12));

    // A field equality alone permits a second 64-bit representation.
    // As in the authorization circuit, the high half can equal u32::MAX
    // only for a zero low half. Share the resulting bits across all paths.
    let before_indices = builder.num_gates();
    let indices: Vec<_> = queries
        .into_iter()
        .map(|word| {
            let bits = builder.split_le(word, 64);
            let low = builder.le_sum(bits[..32].iter());
            let high = builder.le_sum(bits[32..].iter());
            let max = builder.constant(F::from_canonical_u32(u32::MAX));
            let boundary = builder.is_equal(high, max);
            let zero = builder.zero();
            builder.conditional_assert_eq(boundary.target, low, zero);
            bits
        })
        .collect();
    let index_rows = builder.num_gates() - before_indices;
    assert!(index_rows >= QUERIES);

    // verify_merkle_proof hashes the complete salted leaf itself. Measure
    // one set of leaf hashes on a second builder to isolate that portion
    // without double-charging it. Include the restored first component.
    let widths = [
        WIDTHS[0] + SALT_SIZE,
        WIDTHS[1] + SALT_SIZE,
        WIDTHS[2] + 2 + SALT_SIZE,
        2 * R + SALT_SIZE,
    ];
    assert_eq!(widths, [57, 14, 22, 68]);
    let mut probe = B::new(config());
    let before_probe = probe.num_gates();
    for width in widths {
        let row = probe.add_virtual_targets(width);
        let _hash = probe.hash_leaf::<H>(row);
    }
    let leaves = QUERIES * (probe.num_gates() - before_probe);
    assert_eq!(
        leaves,
        QUERIES * 3 * widths.iter().map(|w| w.div_ceil(8)).sum::<usize>()
    );

    let before_paths = builder.num_gates();
    let shift = R.ilog2() as usize;
    let depths = [DEPTH, DEPTH, DEPTH, DEPTH - shift];
    assert_eq!(depths, [21, 21, 21, 16]);
    for bits in indices {
        for ((width, depth), &root) in widths.into_iter().zip(depths).zip(&roots) {
            let row = builder.add_virtual_targets(width);
            let path = MerkleProofTarget {
                siblings: builder.add_virtual_hashes(depth),
            };
            // The chunk index is the source index shifted right by log2 R.
            builder.verify_merkle_proof::<H>(row, &bits[DEPTH - depth..DEPTH], root, &path);
        }
    }
    let paths = builder.num_gates() - before_paths - leaves;
    assert_eq!(paths, 3 * QUERIES * depths.iter().sum::<usize>());
    let per_parent = builder.num_gates() - start;
    assert_eq!(
        per_parent,
        weights + draws + h_rows + d_rows + index_rows + leaves + paths
    );
    println!(
        "batched coefficients={K} correction={CORRECTION} positions={QUERIES} weight_rows={weights} draw_rows={draws} correction_horner_rows={h_rows} disclosure_horner_rows={d_rows} index_rows={index_rows} leaf_rows={leaves} path_rows={paths} one_parent={per_parent} both_parents={}",
        2 * per_parent
    );
    assert!(2 * per_parent > N);
}
