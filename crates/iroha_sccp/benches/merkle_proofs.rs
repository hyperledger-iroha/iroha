//! SCCP v1 block-root, single-history-proof and positional verification timings.

use std::{hint::black_box, time::Instant};

use iroha_sccp::v1::{
    history::{history_path, history_root},
    merkle::{MerkleError, block_root, merkle_root},
};

fn measure<T>(name: &str, iterations: u32, mut operation: impl FnMut() -> T) {
    black_box(operation());
    let mut samples = [0.0; 11];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(operation());
        }
        *sample = start.elapsed().as_secs_f64() * 1e9 / f64::from(iterations);
    }
    samples.sort_unstable_by(f64::total_cmp);
    println!("{name:<35} {:>12.1} ns/op", samples[samples.len() / 2]);
}

fn main() {
    let leaves: Vec<_> = (0..4097_u64)
        .map(|index| {
            let mut leaf = [0x5a; 32];
            leaf[..8].copy_from_slice(&index.to_be_bytes());
            leaf
        })
        .collect();
    measure("block root / 512", 64, || {
        block_root(black_box(&leaves[..512])).unwrap()
    });
    let index = 1963;
    let size = leaves.len() as u64;
    let path = history_path(&leaves, index).unwrap();
    let leaf = &leaves[usize::try_from(index).unwrap()];
    assert_eq!(
        merkle_root(leaf, index, size, &path).unwrap(),
        history_root(&leaves).unwrap()
    );
    measure("history path / 4097", 8, || {
        history_path(black_box(&leaves), black_box(index)).unwrap()
    });
    measure("verify / valid history path", 2048, || {
        merkle_root(
            black_box(leaf),
            black_box(index),
            black_box(size),
            black_box(&path),
        )
        .unwrap()
    });
    let short = &path[..path.len() - 1];
    assert_eq!(
        merkle_root(leaf, index, size, short),
        Err(MerkleError::PathTooShort)
    );
    measure("verify / short history path", 8192, || {
        merkle_root(
            black_box(leaf),
            black_box(index),
            black_box(size),
            black_box(short),
        )
    });
}
