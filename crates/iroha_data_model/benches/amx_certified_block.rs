//! AMX verification costs for a signed block with a four-validator committee.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use iroha_data_model::{
    block::decode_framed_signed_block,
    sumeragi_amx::{AmxCertifiedBlockV1, AmxForeignInstanceV1},
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
};
use iroha_sumeragi::message::BlockHeader;

fn certified_block(c: &mut Criterion) {
    let fixture = NativeFinalityFixture::new();
    let signed = decode_framed_signed_block(&fixture.latest().block_wire).unwrap();
    let proof = AmxCertifiedBlockV1::from_certificate(signed.commit_certificate().unwrap());
    let header: BlockHeader = norito::decode_canonical(&proof.consensus_header).unwrap();
    let tracker = AmxForeignInstanceV1::new(
        header.instance.0,
        fixture.verifier().initial_epoch().clone(),
        fixture.root_scope().into(),
    )
    .unwrap();
    let mut other = tracker.clone();
    other.instance[0] ^= 1;
    let mut group = c.benchmark_group("amx_certified_block");
    group.bench_function("verify", |b| {
        b.iter(|| black_box(&tracker).verify_block(black_box(&proof)).unwrap());
    });
    group.bench_function("reject_wrong_instance", |b| {
        b.iter(|| {
            black_box(&other)
                .verify_block(black_box(&proof))
                .unwrap_err()
        });
    });
    group.finish();
}

criterion_group!(benches, certified_block);
criterion_main!(benches);
