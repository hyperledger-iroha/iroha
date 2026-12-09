//! Timeout-certificate verification cost of load attestation (`specs/sumeragi.md` §3.4, §15 Q9).
//!
//! A TC is verified as one multi-message aggregate: one hash-to-curve per distinct signed
//! message and `groups + 1` pairings. Before load attestation the messages were the distinct
//! `hq` values, so an adversary choosing the carried timeouts could reach `min(q, view + 2)`
//! groups; with load attestation every entry may sign a distinct `(hq, load)`, so the bound is
//! `q` at every view. This example measures exactly that difference on one binary: "before" is
//! a TC with `min(q, view + 2)` groups, "after" one with `q` groups of distinct loads, both over
//! the current preimage format (the former preimages were `5 … 132` bytes shorter, a
//! difference of one SHA-256 block per group at most).
//!
//! Usage: `timeout_certificate_verify_bench <n> <view> <samples>`; prints one line per sample,
//! alternating the two inputs, then the medians. CPU time is the process user + system time.
#![allow(unsafe_code)] // getrusage only

use std::time::Instant;

use iroha_crypto::{
    Algorithm, BlsNormalPopVerifiedKey, KeyPair, bls::consensus, bls_normal_pop_prove,
};

#[repr(C)]
#[derive(Default)]
struct Timeval {
    sec: i64,
    usec: i64,
}

#[repr(C)]
#[derive(Default)]
struct Rusage {
    user: Timeval,
    system: Timeval,
    rest: [i64; 14],
}

unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut Rusage) -> i32;
}

/// Process CPU time (user + system) in microseconds.
fn cpu_micros() -> i64 {
    let mut usage = Rusage::default();
    // SAFETY: `usage` is a valid, writable `struct rusage`-sized buffer; `RUSAGE_SELF` = 0.
    let status = unsafe { getrusage(0, &raw mut usage) };
    assert_eq!(status, 0, "getrusage");
    // `tv_usec` is 32 bits on macOS: read the low half (little-endian hosts only).
    let micros = |t: &Timeval| t.sec * 1_000_000 + (t.usec & 0xffff_ffff);
    micros(&usage.user) + micros(&usage.system)
}

/// `tmo_preimage(h = 7, view, hq, load)` with instance `0x11…`, epoch 2, context `0xe0…`.
fn preimage(view: u64, hq: Option<u64>, load: &[u8]) -> Vec<u8> {
    let mut out = b"sumeragi/sig".to_vec();
    out.push(0x04);
    out.extend_from_slice(&[0x11; 32]);
    out.extend_from_slice(&2_u64.to_be_bytes());
    out.extend_from_slice(&[0xe0; 32]);
    out.extend_from_slice(&7_u64.to_be_bytes());
    out.extend_from_slice(&view.to_be_bytes());
    match hq {
        None => out.push(0),
        Some(hq) => {
            out.push(1);
            out.extend_from_slice(&hq.to_be_bytes());
        }
    }
    out.extend_from_slice(&u32::try_from(load.len()).unwrap().to_be_bytes());
    out.extend_from_slice(load);
    out
}

/// A TC input: per-group signer indices and digests, and the aggregate signature.
struct Input {
    groups: Vec<(Vec<usize>, consensus::ConsensusDigest)>,
    aggregate: [u8; 96],
}

fn input(keys: &[KeyPair], n: usize, view: u64, groups: usize) -> Input {
    let q = keys.len();
    let bytes = n.div_ceil(8);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); groups];
    for signer in 0..q {
        members[signer % groups].push(signer);
    }
    let mut shares = Vec::with_capacity(q);
    let mut out = Vec::with_capacity(groups);
    for (group, signers) in members.into_iter().enumerate() {
        // Distinct messages: distinct `hq` below the view, then distinct loads.
        let hq = (group > 0).then(|| (group as u64 - 1).min(view));
        let mut load = vec![0_u8; bytes];
        if group as u64 > view + 1 {
            let bit = group % n;
            load[bit / 8] |= 1 << (bit % 8);
        }
        let pre = preimage(view, hq, &load);
        let digest = consensus::ConsensusDigest::from_preimage(&pre).expect("allowlisted");
        for &signer in &signers {
            shares.push(consensus::sign(keys[signer].private_key(), &digest).expect("sign"));
        }
        out.push((signers, digest));
    }
    Input {
        groups: out,
        aggregate: consensus::aggregate(shares).expect("aggregate"),
    }
}

fn median(values: &mut [i64]) -> i64 {
    values.sort_unstable();
    values[values.len() / 2]
}

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("number"))
        .collect();
    let (n, view, samples) = match args[..] {
        [n, view, samples] => (usize::try_from(n).unwrap(), view, samples),
        _ => panic!("usage: timeout_certificate_verify_bench <n> <view> <samples>"),
    };
    let f = (n - 1) / 3;
    let q = n - f;
    let keys: Vec<KeyPair> = (0..q)
        .map(|i| {
            let mut seed = vec![0x5a; 32];
            seed[..8].copy_from_slice(&(i as u64).to_be_bytes());
            KeyPair::from_seed(seed, Algorithm::BlsNormal)
        })
        .collect();
    let admitted: Vec<BlsNormalPopVerifiedKey> = keys
        .iter()
        .map(|k| {
            let pop = bls_normal_pop_prove(k.private_key()).expect("pop");
            BlsNormalPopVerifiedKey::new(k.public_key(), &pop).expect("pop verifies")
        })
        .collect();
    let before_groups = q.min(
        usize::try_from(view)
            .unwrap_or(usize::MAX)
            .saturating_add(2),
    );
    let inputs = [
        ("before", input(&keys, n, view, before_groups)),
        ("after", input(&keys, n, view, q)),
    ];
    let mut cpu = [Vec::new(), Vec::new()];
    let mut elapsed = [Vec::new(), Vec::new()];
    for sample in 0..samples {
        for (which, (label, tc)) in inputs.iter().enumerate() {
            let groups: Vec<(Vec<&BlsNormalPopVerifiedKey>, consensus::ConsensusDigest)> = tc
                .groups
                .iter()
                .map(|(signers, digest)| (signers.iter().map(|&s| &admitted[s]).collect(), *digest))
                .collect();
            let refs: Vec<(&[&BlsNormalPopVerifiedKey], consensus::ConsensusDigest)> = groups
                .iter()
                .map(|(keys, digest)| (keys.as_slice(), *digest))
                .collect();
            let (c0, t0) = (cpu_micros(), Instant::now());
            let ok = consensus::verify_aggregate_multi(&refs, &tc.aggregate);
            let (c1, t1) = (cpu_micros(), t0.elapsed());
            assert!(ok, "{label} verifies");
            let micros = i64::try_from(t1.as_micros()).unwrap();
            cpu[which].push(c1 - c0);
            elapsed[which].push(micros);
            println!(
                "sample {sample} {label} n={n} view={view} groups={} cpu_us={} elapsed_us={micros}",
                tc.groups.len(),
                c1 - c0
            );
        }
    }
    for (which, (label, tc)) in inputs.iter().enumerate() {
        println!(
            "median {label} n={n} q={q} view={view} groups={} samples={samples} cpu_us={} elapsed_us={}",
            tc.groups.len(),
            median(&mut cpu[which]),
            median(&mut elapsed[which])
        );
    }
}
