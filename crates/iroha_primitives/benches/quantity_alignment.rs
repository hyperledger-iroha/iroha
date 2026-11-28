//! ISI mint, burn and transfer quantity relations at representative decimal scale gaps.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion};
use iroha_primitives::numeric::{Numeric, Quantity, QuantityAccumulator};

fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let mut group = criterion.benchmark_group("isi_quantity_alignment");
    let balance: Quantity = "340282366920938463463374607431768211457".parse().unwrap();
    for scale in [0, 1, 9, 19, 20, 28] {
        let amount = Quantity::from_canonical_numeric(Numeric::new(1, scale)).unwrap();
        let total = balance.checked_add(&amount).unwrap();
        let before = QuantityAccumulator::from_quantity(&balance);
        let after = QuantityAccumulator::from_quantity(&total);
        group.bench_function(BenchmarkId::new("transfer_balance_check", scale), |b| {
            b.iter(|| {
                black_box(&balance).checked_add_equals(black_box(&amount), black_box(&total))
            });
        });
        group.bench_function(BenchmarkId::new("accumulator_compare", scale), |b| {
            b.iter(|| black_box(&before).cmp_value(black_box(&after)));
        });
    }
    group.finish();
    criterion.final_summary();
}
