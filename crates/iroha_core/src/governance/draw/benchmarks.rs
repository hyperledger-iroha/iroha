//! Local wall-time benchmark for a full nine-body draw, including candidate hashing.

use std::{hint::black_box, time::Instant};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::block::BlockHeader;

use super::*;

/// Run with `cargo test -p iroha_core --profile local-release --lib benchmark_checked_nine_body_draw -- --ignored --nocapture`.
#[test]
#[ignore = "local performance measurement"]
fn benchmark_checked_nine_body_draw() {
    let sizing = Governance::default();
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::new(b"parliament-benchmark"),
    ));
    for count in [1_024_u64, 16_384] {
        let candidates: Vec<_> = (1..=count)
            .map(|i| {
                let pair = KeyPair::try_from_seed(i.to_le_bytes().repeat(4), Algorithm::Ed25519)
                    .expect("derive benchmark account");
                AccountId::new(pair.into_parts().0)
            })
            .collect();
        let draw = || {
            derive_bounded_body_plan_checked_v1(
                &sizing,
                &network,
                19,
                &[0x31; 32],
                black_box(&candidates),
                &PRIMARY_PARLIAMENT_BODIES_V1,
                9,
            )
            .expect("encode accounts")
            .expect("a cap of one invitation per body admits the draw")
        };
        let expected = draw();
        let mut samples = [std::time::Duration::ZERO; 5];
        for sample in &mut samples {
            let start = Instant::now();
            let plan = black_box(draw());
            *sample = start.elapsed();
            assert_eq!(plan, expected);
        }
        samples.sort_unstable();
        eprintln!(
            "{count} candidates, median nine-body draw: {:?}",
            samples[2]
        );
    }
}
