//! Measure account multisig signing and admission with varying signer counts and payload sizes.

use std::{hint::black_box, time::Duration};

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId,
    account::{AccountId, MultisigMember, MultisigPolicy},
    block::BlockHeader,
    isi::Log,
    transaction::{FeePaymentIntent, TransactionBuilder},
};

fn bench_multisig(c: &mut Criterion) {
    let mut group = c.benchmark_group("multisig_transaction");
    for (members, signers) in [(1_u8, 1_u8), (4, 4), (32, 4), (32, 32)] {
        let keys: Vec<_> = (1..=members)
            .map(|seed| KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap())
            .collect();
        let policy = MultisigPolicy::new(
            u16::from(signers),
            keys.iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
                .collect(),
        )
        .unwrap();
        let keys = &keys[..usize::from(signers)];
        for log_bytes in [64, 16_384] {
            let mut builder = TransactionBuilder::new(
                NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
                    Hash::new(b"multisig-transaction-benchmark"),
                )),
                AccountId::new_multisig(policy.clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "x".repeat(log_bytes))]);
            builder.set_creation_time(Duration::from_secs(1));
            let tx = builder
                .clone()
                .try_sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key))
                .unwrap();
            tx.verify_signature().unwrap();
            let case = format!("{signers}-of-{members}/{log_bytes}-byte-log");
            group.bench_function(BenchmarkId::new("sign", &case), |b| {
                b.iter_batched(
                    || builder.clone(),
                    |builder| {
                        builder
                            .try_sign_multisig_with_policy(
                                &policy,
                                black_box(keys).iter().map(KeyPair::private_key),
                            )
                            .unwrap()
                    },
                    BatchSize::SmallInput,
                )
            });
            group.bench_function(BenchmarkId::new("verify", &case), |b| {
                b.iter(|| black_box(&tx).verify_signature().unwrap())
            });
        }
    }
    group.finish();
}

criterion_group!(benches, bench_multisig);
criterion_main!(benches);
