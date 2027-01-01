//! Cost of the signature checks behind source-chain proofs, over the synthetic chains of
//! `iroha_sccp::test_support`. `[queue.sccp_proofs]` and `[zk.sccp]` count work in these units.

use std::hint::black_box;

use criterion::Criterion;
use iroha_crypto::{
    Algorithm, KeyPair, Signature, ethereum_bls_pop_validate_public_keys,
    verify_ed25519_signatures_borrowed,
};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
};
use iroha_sccp::{
    light_client::{
        SccpLcAdvanceV1, apply_advance_with_profiles, bsc::BscLcAdvanceV1,
        ethereum::EthereumLcAdvanceV1, initialize_light_client_with_profiles,
        profile::SccpChainProfilesV1, state::SccpLcMemoryStateV1,
    },
    test_support::{bsc::SyntheticParliaChainV1, ethereum::SyntheticBeaconChainV1},
};

const PERIOD: u64 = 1_868;

/// A client installed from `bootstrap` at `now`, and what it takes to verify `advance` on it.
fn client(
    network: SccpNetworkV1,
    bootstrap: &iroha_data_model::sccp::light_client::SccpLcBootstrapV1,
    advance: &SccpLcAdvanceV1,
    now: u64,
) -> impl Fn() + use<> {
    let profiles = SccpChainProfilesV1::genesis();
    let mut memory = SccpLcMemoryStateV1::new();
    let initial = initialize_light_client_with_profiles(
        profiles,
        &memory,
        network,
        SccpLcInitExpectationV1::Absent,
        &SccpLightClientParamsV1::defaults_for(network).expect("external network"),
        bootstrap,
        now,
    )
    .expect("synthetic bootstrap");
    memory.install(network, &initial);
    let bytes = advance.to_bytes().expect("bounded advance");
    move || {
        let delta = apply_advance_with_profiles(profiles, &memory, network, black_box(&bytes), now)
            .expect("synthetic advance");
        assert!(black_box(delta).head.is_some());
    }
}

fn ethereum(c: &mut Criterion) {
    let clients = |updates: u64, next_committee: bool| -> Vec<_> {
        // More committees than are kept parsed, so that a full round never finds one.
        (1..=18)
            .map(|seed| {
                let chain = SyntheticBeaconChainV1::new([seed; 32]);
                let slot = (PERIOD + updates) * 8_192;
                let mut advance = EthereumLcAdvanceV1 {
                    updates: (PERIOD..PERIOD + updates)
                        .map(|period| chain.period_update(period))
                        .collect(),
                };
                if !next_committee {
                    for update in &mut advance.updates {
                        update.next_sync_committee = None;
                    }
                }
                client(
                    SccpNetworkV1::EthereumMainnet,
                    &chain.bootstrap_with_execution(
                        PERIOD * 8_192 + 64,
                        &chain.synthetic_execution(PERIOD * 8_192 + 64),
                    ),
                    &SccpLcAdvanceV1::Ethereum(advance),
                    chain.slot_unix_ms(slot),
                )
            })
            .collect()
    };
    let mut group = c.benchmark_group("ethereum");
    for (name, updates, next_committee) in [
        ("finality_update", 1, false),
        ("committee_update", 1, true),
        // A committee signs until 14 days after its period: no client can be further behind.
        ("catch_up_13", 13, true),
    ] {
        let clients = clients(updates, next_committee);
        group.bench_function(format!("{name}/known_committee"), |b| b.iter(&clients[0]));
        let mut turns = clients.iter().cycle();
        group.bench_function(format!("{name}/new_committee"), |b| {
            b.iter(|| turns.next().expect("endless")());
        });
    }
    group.finish();
}

fn bsc(c: &mut Criterion) {
    let mut group = c.benchmark_group("bsc");
    for validators in [21, 45, 64] {
        let chain = SyntheticParliaChainV1::new([7; 32], validators, 16);
        let advance = SccpLcAdvanceV1::Bsc(BscLcAdvanceV1 {
            steps: vec![chain.step(6_000, 6_003, 5_000, None)],
        });
        let verify = client(
            SccpNetworkV1::BscMainnet,
            &chain.bootstrap(5),
            &advance,
            SyntheticParliaChainV1::time_ms(6_010),
        );
        group.bench_function(format!("epoch_step/{validators}"), |b| b.iter(&verify));
    }
    group.finish();
}

fn primitives(c: &mut Criterion) {
    let mut group = c.benchmark_group("keys_and_signatures");
    let committee = SyntheticBeaconChainV1::mainnet().committee(PERIOD);
    let keys: Vec<[u8; 48]> = committee
        .public_keys
        .iter()
        .map(|key| key.as_slice().try_into().expect("48 bytes"))
        .collect();
    group.bench_function("bls_keys_512", |b| {
        b.iter(|| ethereum_bls_pop_validate_public_keys(black_box(&keys)).expect("valid keys"));
    });
    group.bench_function("bls_keys_512_one_by_one", |b| {
        b.iter(|| {
            for key in black_box(&keys).chunks(1) {
                ethereum_bls_pop_validate_public_keys(key).expect("valid key");
            }
        });
    });
    // Two thirds of 400 TON validators.
    let message = [0x42; 68];
    let signatures: Vec<([u8; 32], [u8; 64])> = (1..=267_u16)
        .map(|index| {
            let seed = index.to_be_bytes().repeat(16);
            let pair = KeyPair::from_seed(seed, Algorithm::Ed25519);
            let signature = Signature::new(pair.private_key(), &message);
            (
                pair.public_key().to_bytes().1.try_into().expect("32 bytes"),
                signature.payload().try_into().expect("64 bytes"),
            )
        })
        .collect();
    for (name, share) in [("ed25519_267", 267), ("ed25519_267_one_by_one", 1)] {
        group.bench_function(name, |b| {
            b.iter(|| {
                for signatures in black_box(&signatures).chunks(share) {
                    assert!(verify_ed25519_signatures_borrowed(
                        &message,
                        signatures.len(),
                        |index| signatures
                            .get(index)
                            .map(|(key, signature)| (key, signature)),
                    ));
                }
            });
        });
    }
    group.finish();
}

fn main() {
    let mut criterion = Criterion::default().sample_size(20).configure_from_args();
    primitives(&mut criterion);
    ethereum(&mut criterion);
    bsc(&mut criterion);
    criterion.final_summary();
}
