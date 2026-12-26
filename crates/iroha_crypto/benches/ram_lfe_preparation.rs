//! Owner-side normalization, nonlinear compiler preparation, and F257 scalar slot masks.
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use iroha_crypto::{
    HiddenRamFheInstruction as Op, HiddenRamFheProgram, RamLfeBgvNonlinearCompilerV1,
    RamLfeClassV1, ram_lfe_reference_normalize_v1,
};
use iroha_fhe::bgv::{BgvParameters, BgvProfile, SlotEncoding};

fn normalization(c: &mut Criterion) {
    for (class, self_selects, branch_selects) in [
        (RamLfeClassV1::Bounded, 0, 7),
        (RamLfeClassV1::Refresh, 65, 6),
    ] {
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        for (count, op) in [
            (self_selects, Op::SelectEqZero(0, 0, 0, 0)),
            (branch_selects, Op::SelectEqZero(0, 1, 0, 0)),
            (
                255 - self_selects - branch_selects,
                Op::SelectEqZero(2, 3, 3, 3),
            ),
        ] {
            for _ in 0..count {
                builder.push(op).unwrap();
            }
        }
        builder.push(Op::Output(0)).unwrap();
        let tape = builder.finish().unwrap();
        c.bench_function(&format!("ram_lfe/normalize_and_clear/{class}"), |b| {
            b.iter(|| black_box(ram_lfe_reference_normalize_v1(class, black_box(&tape)).unwrap()));
        });
        let normal = ram_lfe_reference_normalize_v1(class, &tape).unwrap();
        c.bench_function(&format!("ram_lfe/compile_and_clear/{class}"), |b| {
            b.iter(|| {
                black_box(
                    RamLfeBgvNonlinearCompilerV1::from_normal_form(black_box(&normal), usize::MAX)
                        .unwrap(),
                )
            });
        });
    }
}

fn slot_masks(c: &mut Criterion) {
    let profile =
        BgvProfile::new(BgvParameters::derive(8, 257, 1, (40, 4), (41, 2), 2).unwrap()).unwrap();
    let precision = profile.master_plaintext();
    c.bench_function("ram_lfe/f257/slot_encoding_setup", |b| {
        b.iter(|| black_box(SlotEncoding::new(black_box(&profile), precision).unwrap()));
    });
    let encoding = SlotEncoding::new(&profile, precision).unwrap();
    let mut slot = 0;
    c.bench_function("ram_lfe/f257/slot_mask", |b| {
        b.iter(|| {
            let mask = encoding.slot_mask(&profile, black_box(slot)).unwrap();
            slot = (slot + 1) % encoding.slots();
            black_box(mask)
        });
    });
}

criterion_group!(benches, normalization, slot_masks);
criterion_main!(benches);
