//! Verification cost of timeout certificates and timeout votes under three load-attestation
//! encodings (`specs/sumeragi.md` §2.1, §3.4, §15 Q9).
//!
//! A TC is verified as one multi-message aggregate: one hash-to-curve per distinct signed
//! message and `groups + 1` pairings. The worst case an adversary choosing the carried timeouts
//! (and signing its own `f`) can reach is:
//!
//! - `old`: no load attestation. The messages are the distinct `hq ≤ view` (or none):
//!   `min(q, view + 2)` groups.
//! - `bitmap`: the encoding of c97365cbab (every timeout signs `hq` and a load bitmap in one
//!   message), `q` groups at every view. Emulated by `q` distinct allowlisted messages: the
//!   former preimages were up to `132` bytes longer, which changes the SHA-256 of `m` (one
//!   or two blocks), not the hash to G2 of the 32-byte `m`.
//! - `run`: the attested run (this revision). The timeout message is unchanged and an
//!   attesting entry adds `load_preimage(h, view, since)` under the same key, aggregated into
//!   its signature: `min(q, view + 2)` groups by `hq` plus `min(q, view + 1)` by `since`. Worst
//!   case: every entry attests and both are maximal. This is the cost without the load window.
//! - `run_window`: `run` with the load window of this revision (`since ≥ view − 63`, checked
//!   before any pairing): `min(q, view + 2)` plus `min(q, view + 1, 64)` groups.
//! - `run_f`: the attested run after GST with `f` faulty entries: the `hq` as in `old`, and
//!   honest runs sharing one `since` while the `f` faulty entries attest `f` other values:
//!   `min(q, view + 2)` plus `min(f + 1, view + 1)` groups.
//! - `run_common`: the attested run after GST with honest signers: one `hq` and one `since`.
//!
//! Single votes on receipt: `vote` verifies one signature over one message (2 pairings);
//! `vote_run` the aggregate of a timeout and its attestation under one key (two messages, 3
//! pairings). Votes are verified once on receipt; the timeout pool has no batch verification
//! and so no fallback path.
//!
//! Usage: `timeout_certificate_verify_bench <n> <view> <samples>`. Every sample runs the eight
//! inputs in turn (alternating the implementations); prints one line per measurement, then the
//! medians. CPU time is the process user + system time.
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

/// `TAG_SIG ‖ kind ‖ I ‖ E ‖ be64(h = 7) ‖ be64(view)` with instance `0x11…`, epoch 2, context
/// `0xe0…`.
fn prefix(kind: u8, view: u64) -> Vec<u8> {
    let mut out = b"sumeragi/sig".to_vec();
    out.push(kind);
    out.extend_from_slice(&[0x11; 32]);
    out.extend_from_slice(&2_u64.to_be_bytes());
    out.extend_from_slice(&[0xe0; 32]);
    out.extend_from_slice(&7_u64.to_be_bytes());
    out.extend_from_slice(&view.to_be_bytes());
    out
}

/// `tmo_preimage(7, view, hq)`.
fn tmo(view: u64, hq: Option<u64>) -> consensus::ConsensusDigest {
    let mut out = prefix(0x04, view);
    match hq {
        None => out.push(0),
        Some(hq) => {
            out.push(1);
            out.extend_from_slice(&hq.to_be_bytes());
        }
    }
    consensus::ConsensusDigest::from_preimage(&out).expect("allowlisted")
}

/// `load_preimage(7, view, since)`.
fn load(view: u64, since: u64) -> consensus::ConsensusDigest {
    let mut out = prefix(0x07, view);
    out.extend_from_slice(&since.to_be_bytes());
    consensus::ConsensusDigest::from_preimage(&out).expect("allowlisted")
}

/// One verification input: per-group signer indices and digests, and the aggregate signature.
struct Input {
    label: &'static str,
    groups: Vec<(Vec<usize>, consensus::ConsensusDigest)>,
    aggregate: [u8; 96],
}

impl Input {
    /// `messages` of the `q` signers, spread over the groups round-robin (`signer % len`); every
    /// signer signs one message of each list.
    fn new(
        label: &'static str,
        keys: &[KeyPair],
        signers: usize,
        lists: &[Vec<consensus::ConsensusDigest>],
    ) -> Self {
        let mut groups = Vec::new();
        let mut shares = Vec::new();
        for messages in lists {
            let mut members: Vec<Vec<usize>> = vec![Vec::new(); messages.len()];
            for signer in 0..signers {
                members[signer % messages.len()].push(signer);
            }
            for (who, digest) in members.into_iter().zip(messages) {
                for &signer in &who {
                    shares.push(consensus::sign(keys[signer].private_key(), digest).expect("sign"));
                }
                if !who.is_empty() {
                    groups.push((who, *digest));
                }
            }
        }
        Self {
            label,
            groups,
            aggregate: consensus::aggregate(shares).expect("aggregate"),
        }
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
    let capped = |bound: u64| q.min(usize::try_from(bound).unwrap_or(usize::MAX));
    // Distinct `hq`: none, then `0, 1, …` up to the view.
    let hqs: Vec<_> = (0..capped(view.saturating_add(2)))
        .map(|g| tmo(view, (g > 0).then(|| g as u64 - 1)))
        .collect();
    // Distinct `since ≤ view`.
    let sinces: Vec<_> = (0..capped(view.saturating_add(1)))
        .map(|s| load(view, view - s as u64))
        .collect();
    // The load window: at most 64 distinct starts.
    let sinces_window: Vec<_> = sinces.iter().copied().take(64).collect();
    // One honest `since` and `f` faulty ones.
    let sinces_f: Vec<_> = sinces.iter().copied().take(f + 1).collect();
    // `q` distinct messages for the bitmap encoding: the distinct `hq`, then distinct loads.
    let distinct: Vec<_> = hqs
        .iter()
        .copied()
        .chain((0..q as u64).map(|s| load(view, s)))
        .take(q)
        .collect();
    let inputs = [
        Input::new("old", &keys, q, std::slice::from_ref(&hqs)),
        Input::new("bitmap", &keys, q, &[distinct]),
        Input::new("run", &keys, q, &[hqs.clone(), sinces]),
        Input::new("run_window", &keys, q, &[hqs.clone(), sinces_window]),
        Input::new("run_f", &keys, q, &[hqs, sinces_f]),
        Input::new(
            "run_common",
            &keys,
            q,
            &[vec![tmo(view, None)], vec![load(view, 0)]],
        ),
        Input::new("vote", &keys, 1, &[vec![tmo(view, None)]]),
        Input::new(
            "vote_run",
            &keys,
            1,
            &[vec![tmo(view, None)], vec![load(view, 0)]],
        ),
    ];
    let mut cpu = vec![Vec::new(); inputs.len()];
    let mut elapsed = vec![Vec::new(); inputs.len()];
    for sample in 0..samples {
        for (which, input) in inputs.iter().enumerate() {
            let groups: Vec<(Vec<&BlsNormalPopVerifiedKey>, consensus::ConsensusDigest)> = input
                .groups
                .iter()
                .map(|(signers, digest)| (signers.iter().map(|&s| &admitted[s]).collect(), *digest))
                .collect();
            let refs: Vec<(&[&BlsNormalPopVerifiedKey], consensus::ConsensusDigest)> = groups
                .iter()
                .map(|(keys, digest)| (keys.as_slice(), *digest))
                .collect();
            let (c0, t0) = (cpu_micros(), Instant::now());
            let ok = if input.label == "vote" {
                consensus::verify(refs[0].0[0], &refs[0].1, &input.aggregate)
            } else {
                consensus::verify_aggregate_multi(&refs, &input.aggregate)
            };
            let (c1, t1) = (cpu_micros(), t0.elapsed());
            assert!(ok, "{} verifies", input.label);
            let micros = i64::try_from(t1.as_micros()).unwrap();
            cpu[which].push(c1 - c0);
            elapsed[which].push(micros);
            println!(
                "sample {sample} {} n={n} view={view} groups={} cpu_us={} elapsed_us={micros}",
                input.label,
                input.groups.len(),
                c1 - c0
            );
        }
    }
    for (which, input) in inputs.iter().enumerate() {
        println!(
            "median {} n={n} q={q} view={view} groups={} samples={samples} cpu_us={} elapsed_us={}",
            input.label,
            input.groups.len(),
            median(&mut cpu[which]),
            median(&mut elapsed[which])
        );
    }
}
