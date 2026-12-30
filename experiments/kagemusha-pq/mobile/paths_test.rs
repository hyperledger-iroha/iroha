//! Check the isolated path experiment against independent tree enumeration.

use std::collections::BTreeSet;

use plonky2::{
    field::{
        goldilocks_field::GoldilocksField as F,
        types::{Field, PrimeField64},
    },
    fri::{
        FriConfig, FriReductionStrategy,
        paths::{choose, search, sibling_count},
    },
    hash::poseidon2::Poseidon2Hash as H,
    iop::challenger::Challenger,
};

fn actual_paths(indices: [usize; 22]) -> Option<usize> {
    if indices.iter().any(|&x| x >= (1 << 21))
        || (0..8).any(|region| {
            !(1..=5).contains(&indices.iter().filter(|&&x| x >> 18 == region).count())
        })
        || indices
            .iter()
            .map(|x| x >> 12)
            .collect::<BTreeSet<_>>()
            .len()
            != 22
    {
        return None;
    }
    let mut total = 0;
    for start in [0, 0, 0, 4, 8] {
        let mut layer: BTreeSet<_> = indices.iter().map(|x| x >> start).collect();
        for _ in start..21 {
            total += layer.iter().filter(|&&x| !layer.contains(&(x ^ 1))).count();
            layer = layer.into_iter().map(|x| x >> 1).collect();
        }
    }
    Some(total)
}

#[test]
fn counts_paths_and_rejects_skew_and_collisions() {
    let mut indices = core::array::from_fn(|i| ((i % 8) << 18) + (i / 8 << 12) + i);
    let expected = actual_paths(indices).unwrap();
    assert_eq!(sibling_count(indices), Some(expected));
    indices.reverse();
    assert_eq!(sibling_count(indices), Some(expected));
    for invalid in [indices[0], indices[0] ^ 0xfff, 1 << 21, usize::MAX] {
        let mut changed = indices;
        changed[1] = invalid;
        assert_eq!(sibling_count(changed), None);
    }
    for n in [6, 7] {
        let skewed = core::array::from_fn(|i| {
            let region = if n == 6 {
                i.saturating_sub(5) % 8
            } else {
                i % 7
            };
            (region << 18) + (i << 12)
        });
        assert_eq!(sibling_count(skewed), None);
    }
}

#[test]
fn ordered_minimum_replays_the_exact_prover_transcript() {
    let config = FriConfig {
        num_query_rounds: 22,
        rate_bits: 6,
        cap_height: 0,
        proof_of_work_bits: 1,
        reduction_strategy: FriReductionStrategy::ConstantArityBits(4, 3),
    };
    let params = config.fri_params(15, true);
    let mut before = Challenger::<F, H>::new();
    before.observe_elements(&[F::TWO; 19]);
    let mut chosen = before.clone();
    let draw = |c: &mut Challenger<F, H>| {
        core::array::from_fn(|_| c.get_challenge().to_canonical_u64() as usize & ((1 << 21) - 1))
    };
    let expected = (0..512u32)
        .filter_map(|n| {
            let mut c = before.clone();
            c.observe_element(F::from_canonical_u32(n));
            if c.get_challenge().to_canonical_u64() >> 63 != 0 {
                return None;
            }
            Some((actual_paths(draw(&mut c))?, n))
        })
        .min()
        .unwrap();
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        assert_eq!(
            pool.install(|| search::<_, _, 2>(&before, &params, 512)),
            Some(expected)
        );
    }
    for bound in [0, 32769] {
        assert!(search::<_, _, 2>(&before, &params, bound).is_none());
    }
    for k in 0..7 {
        let mut p = params.clone();
        match k {
            0 => p.config.rate_bits -= 1,
            1 => p.config.cap_height += 1,
            2 => p.config.num_query_rounds -= 1,
            3 => p.degree_bits -= 1,
            4 => p.config.proof_of_work_bits = 0,
            5 => p.leaf_hiding = false,
            _ => p.reduction_arity_bits[1] -= 1,
        }
        assert!(choose::<_, _, 2>(&mut chosen, &p).is_none());
    }
    let nonce = choose::<_, _, 2>(&mut chosen, &params).unwrap();
    let selected = draw(&mut chosen);
    let score = actual_paths(selected).unwrap();
    let n = u32::try_from(nonce.to_canonical_u64()).unwrap();
    assert!((score, n) <= expected && n < 32768);
    assert_eq!(search::<_, _, 2>(&before, &params, 32768), Some((score, n)));
    before.observe_element(nonce);
    assert_eq!(before.get_challenge().to_canonical_u64() >> 63, 0);
    assert_eq!(selected, draw(&mut before));
    assert_eq!(before.get_challenge(), chosen.get_challenge());
}
