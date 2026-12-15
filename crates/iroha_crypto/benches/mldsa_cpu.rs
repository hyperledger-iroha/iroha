//! Matched elapsed-time trials for small batches of distinct, encoded keys.
//! All methods run in the same warmed pool. CSV times sum two mirrored calls.
use std::{
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

use iroha_crypto::MlDsaSuite;
use soranet_pq::{
    generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic, verify_mldsa,
    verify_mldsa_batch_split,
};

const SUITES: [MlDsaSuite; 3] = [
    MlDsaSuite::MlDsa44,
    MlDsaSuite::MlDsa65,
    MlDsaSuite::MlDsa87,
];
const CORPUS: usize = 67;
const METHODS: usize = 6;

struct Case {
    key: Vec<u8>,
    message: Vec<u8>,
    signature: Vec<u8>,
}

fn corpus(suite: MlDsaSuite, run: usize, mixed: bool) -> [Case; CORPUS] {
    let cases: [_; CORPUS] = std::array::from_fn(|i| {
        let mut seed = [0x6b; 32];
        seed[..8].copy_from_slice(&(i as u64).to_le_bytes());
        seed[8..16].copy_from_slice(&(run as u64).to_le_bytes());
        seed[16] = suite.suite_id();
        seed[17] = u8::from(mixed);
        let len = if mixed {
            [0, 1, 31, 32, 48, 64, 69][i % 7]
        } else {
            32
        };
        let pair = generate_mldsa_keypair_from_fips_seed(suite, &seed).unwrap();
        let message: Vec<_> = seed.into_iter().cycle().take(len).collect();
        let signature = sign_mldsa_deterministic(suite, pair.secret_key(), &[], &message).unwrap();
        Case {
            key: pair.public_key().to_vec(),
            message,
            signature: signature.as_bytes().to_vec(),
        }
    });
    for (i, input) in cases.iter().enumerate() {
        assert!(cases[..i].iter().all(|x| x.key[..32] != input.key[..32]));
    }
    cases
}

// These controls use either a binary tree of joins or a dynamic queue
// with tickets covering one or two complete individual verifications.
fn tree(start: usize, end: usize, check: &(impl Fn(usize) + Sync)) {
    if end - start == 1 {
        check(start);
        return;
    }
    let mid = start + (end - start) / 2;
    rayon::join(|| tree(start, mid, check), || tree(mid, end, check));
}

fn tickets(n: usize, step: usize, check: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let drain = || loop {
        let index = next.fetch_add(step, Relaxed);
        if index >= n {
            break;
        }
        for i in index..n.min(index + step) {
            check(i);
        }
    };
    rayon::in_place_scope(|scope| {
        for _ in 1..rayon::current_num_threads() {
            scope.spawn(|_| drain());
        }
        drain();
    });
}

fn trial(
    suite: MlDsaSuite,
    cases: &[Case; CORPUS],
    start: usize,
    n: usize,
    first: usize,
) -> [u64; METHODS] {
    let rows: [_; 8] = std::array::from_fn(|i| &cases[(start + i) % CORPUS]);
    let keys = rows.map(|x| x.key.as_slice());
    let messages = rows.map(|x| x.message.as_slice());
    let signatures = rows.map(|x| x.signature.as_slice());
    let inputs = (&keys[..n], &messages[..n], &signatures[..n]);
    let mut times = [0; METHODS];
    // Rotate a Williams design and its reverse. Each method occupies
    // each position equally and has each other method as a neighbor.
    let order = [0, 1, 5, 2, 4, 3]
        .into_iter()
        .map(|i| (first + i) % METHODS);
    for task in order.clone().chain(order.rev()) {
        let clock = Instant::now();
        let (k, m, s) = black_box(inputs);
        let individual = |i: usize| verify_mldsa(suite, k[i], &[], m[i], s[i]).unwrap();
        match task {
            0 => tree(0, n, &individual),
            1 | 2 => tickets(n, task, individual),
            3 => tree(0, n, &|i| {
                verify_mldsa_batch_split(suite, &k[i..=i], &m[i..=i], &s[i..=i]).unwrap()
            }),
            4 => iroha_crypto::pqc_verify_batch_deterministic(suite, m, s, k).unwrap(),
            _ => verify_mldsa_batch_split(suite, k, m, s).unwrap(),
        }
        times[task] += u64::try_from(clock.elapsed().as_nanos()).unwrap();
    }
    times
}

fn main() {
    let smoke = std::env::args().any(|s| s == "--test");
    let pools = [2, 3, 4, 6, 8].map(|width| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(width)
            .build()
            .unwrap()
    });
    println!(
        "run,suite,bytes,workers,keys,index,tree_ns,one_ns,two_ns,split_ns,default_ns,batch_ns"
    );
    for run in 0..if smoke { 1 } else { 5 } {
        for si in 0..3 {
            let suite = SUITES[(run + si) % 3];
            for shape in 0..2 {
                let mixed = (shape + run + si) % 2 == 1;
                let label = if mixed { "mixed" } else { "32" };
                let cases = corpus(suite, run, mixed);
                for pi in 0..pools.len() {
                    let pool = &pools[(pi + run + si + shape) % pools.len()];
                    let width = pool.current_num_threads();
                    // Include both spare workers and more inputs than workers.
                    for ci in 0..4 {
                        let count = [2, 3, 4, 8][(ci + run + si + pi) % 4];
                        let mut samples = vec![[0; METHODS]; if smoke { 1 } else { 42 }];
                        pool.install(|| {
                            for i in 0..samples.len() + METHODS {
                                let start = (i * 17 + run * 7 + ci) % CORPUS;
                                let times =
                                    trial(suite, &cases, start, count, i + run + si + pi + ci);
                                if i >= METHODS {
                                    samples[i - METHODS] = times;
                                }
                            }
                        });
                        for (i, [tree, one, two, split, default, batch]) in
                            samples.into_iter().enumerate()
                        {
                            println!(
                                "{run},{suite:?},{label},{width},{count},{i},{tree},{one},{two},{split},{default},{batch}"
                            );
                        }
                    }
                }
            }
        }
    }
}
