//! Load-attestation vectors for the Makoto port (spec §2.1 load attestation, §3.3, §3.4).
//!
//! Every line is `<op> <args…> = <expected…>`; byte strings are lowercase hex and `-` is an
//! absent value. The Makoto checker replays the arguments and must print exactly the expected
//! text.
//!
//! - `tmo <h> <v> <hq|-> = <preimage>`: `preimage::tmo_preimage` with instance `[0x11; 32]`,
//!   epoch 7 and context `[0x22; 32]` (unchanged by load attestation).
//! - `load <h> <v> <since> = <preimage>`: `preimage::load_preimage` with the same instance and
//!   epoch: `TAG_SIG ‖ 0x07 ‖ I ‖ E ‖ be64(h) ‖ be64(v) ‖ be64(since)`, 109 bytes.
//! - `since_ok <view> <since|-> = <0|1>`: a timeout or TC entry of `view` may carry
//!   `loaded_since` (`-`: none, always well formed) only if `since ≤ view`.
//! - `covers <since> <view> <x> <a> = <0|1>`: `message::run_covers`, whether the run
//!   `[since, view]` contains a view `y ≡ x (mod a)` (`a = 0` covers nothing).
//! - `vote <view> <hq|-> <since|-> = <frame>`: the canonical Norito frame of a `TimeoutVote` at
//!   height 5 from signer 2 with instance and context zero, epoch 0, a zero signature, and,
//!   when `hq` is given, no carried `PrepareQC` frame (an encoding vector only: `hq` is read
//!   from `high_pqc`, so `vote` lines always carry `-`).
//! - `tc <view> <entries> = <frame>`: the canonical Norito frame of a `TimeoutCert` at height 5
//!   with instance and context zero, epoch 0, a zero aggregate signature and no `high_pqc`
//!   (an encoding vector only), whose comma-separated entries are `<signer>:<hq|->:<since|->`.
//! - `skipped <n> <height> <demoted> <origin_view> <sinces> = <named>`:
//!   `Topology::skipped_leaders` for the identity permutation of `0..n`, `D_h` = the
//!   comma-separated `demoted` list (`-`: empty), and a justifying TC of view
//!   `origin_view - 1` whose `q` entries (signers `0 … q-1`) carry the comma-separated
//!   `loaded_since` values (`-` per entry: none; `-` as a whole: no TC, view 0). `named` is
//!   the comma-separated list of named canonical indices (`-`: none).
//! - `demoted <n> <height> <window> <k> (<height>:<bitmap>:<length>)* = <D>`: the bitmap of
//!   `topology::demoted_set` over committed headers whose skipped lists name the bitmap's seats
//!   in `length` entries (repeats of the lowest seat pad a list longer than the bitmap; genesis
//!   height 1). Every named seat is a candidate however many one header names (the
//!   `makoto_pacemaker_demotion` format, without the former at-most-`f` evidence rule).
//!
//! Usage: `makoto_load_attestation_vectors [seed] [cases]`.

use std::fmt::Write as _;

use iroha_sumeragi::{
    message::{BlockHeader, TcEntry, TimeoutCert, TimeoutVote, WireMessage, run_covers},
    preimage::{load_preimage, tmo_preimage},
    topology::{Topology, demoted_set},
    types::{
        AggregateSignature, Committee, ControlWitness, EpochId, Hash32, PublicKey, Signature,
        ValidatorIndex,
    },
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").unwrap();
        out
    })
}

fn opt(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| v.to_string())
}

fn list(items: &[u32]) -> String {
    if items.is_empty() {
        "-".to_owned()
    } else {
        items
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn key(byte: u8) -> PublicKey {
    PublicKey::new(vec![byte; 32]).unwrap()
}

fn committee(n: u8) -> Committee {
    Committee::new((1..=n).map(key).collect()).unwrap()
}

fn header(height: u64, skipped: &[PublicKey]) -> BlockHeader {
    BlockHeader {
        control_witness: ControlWitness::empty(),
        epoch: EpochId {
            epoch: 0,
            context: Hash32::ZERO,
        },
        instance: Hash32::ZERO,
        height,
        origin_view: u64::try_from(skipped.len()).unwrap(),
        parent_hash: Hash32::ZERO,
        parent_result: Hash32::ZERO,
        payload_hash: Hash32::ZERO,
        availability_digest: Hash32::ZERO,
        payload_len: 0,
        proposer: 0,
        skipped_leaders: skipped.to_vec(),
    }
}

/// Seat `i` of `committee(n)` is the key `[i + 1; 32]`; the list repeats its first key up to
/// `length` entries.
fn keys(mask: u32, length: u32) -> Vec<PublicKey> {
    let mut list: Vec<PublicKey> = (0..31u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| key(i + 1))
        .collect();
    while u32::try_from(list.len()).unwrap() < length {
        list.push(list[0].clone());
    }
    list
}

fn epoch7() -> EpochId {
    EpochId {
        epoch: 7,
        context: Hash32([0x22; 32]),
    }
}

fn tmo(h: u64, v: u64, hq: Option<u64>) -> String {
    let preimage = tmo_preimage(&Hash32([0x11; 32]), &epoch7(), h, v, hq);
    format!("tmo {h} {v} {} = {}", opt(hq), hex(&preimage))
}

fn load(h: u64, v: u64, since: u64) -> String {
    let preimage = load_preimage(&Hash32([0x11; 32]), &epoch7(), h, v, since);
    assert_eq!(preimage.len(), 109);
    format!("load {h} {v} {since} = {}", hex(&preimage))
}

fn since_ok(view: u64, since: Option<u64>) -> String {
    let ok = since.is_none_or(|since| since <= view);
    format!("since_ok {view} {} = {}", opt(since), u8::from(ok))
}

fn covers(since: u64, view: u64, x: u64, a: u64) -> String {
    format!(
        "covers {since} {view} {x} {a} = {}",
        u8::from(run_covers(since, view, x, a))
    )
}

fn zero_epoch() -> EpochId {
    EpochId {
        epoch: 0,
        context: Hash32::ZERO,
    }
}

fn vote(view: u64, since: Option<u64>) -> String {
    let timeout = TimeoutVote {
        instance: Hash32::ZERO,
        epoch: zero_epoch(),
        height: 5,
        view,
        high_pqc: None,
        signer: 2,
        sig: Signature([0; 96]),
        loaded_since: since,
    };
    let frame = WireMessage::Timeout(Box::new(timeout)).encode().unwrap();
    format!("vote {view} - {} = {}", opt(since), hex(&frame))
}

fn tc(view: u64, entries: &[(ValidatorIndex, Option<u64>, Option<u64>)]) -> String {
    let cert = TimeoutCert {
        instance: Hash32::ZERO,
        epoch: zero_epoch(),
        height: 5,
        view,
        entries: entries
            .iter()
            .map(|(signer, hq, since)| TcEntry {
                signer: *signer,
                hq: *hq,
                loaded_since: *since,
            })
            .collect(),
        agg_sig: AggregateSignature([0; 96]),
        high_pqc: None,
    };
    let listed = entries
        .iter()
        .map(|(signer, hq, since)| format!("{signer}:{}:{}", opt(*hq), opt(*since)))
        .collect::<Vec<_>>()
        .join(",");
    let frame = norito::encode_canonical(&cert).unwrap();
    format!("tc {view} {listed} = {}", hex(&frame))
}

fn skipped(
    n: usize,
    height: u64,
    demoted: &[u32],
    origin_view: u64,
    sinces: Option<&[Option<u64>]>,
) -> String {
    let f = (n - 1) / 3;
    let perm: Vec<ValidatorIndex> = (0..u32::try_from(n).unwrap()).collect();
    let topology = Topology::from_parts(perm, demoted, height).unwrap();
    let tc = sinces.map(|sinces| TimeoutCert {
        instance: Hash32::ZERO,
        epoch: zero_epoch(),
        height,
        view: origin_view.saturating_sub(1),
        entries: sinces
            .iter()
            .enumerate()
            .map(|(signer, since)| TcEntry {
                signer: u32::try_from(signer).unwrap(),
                hq: None,
                loaded_since: *since,
            })
            .collect(),
        agg_sig: AggregateSignature([0; 96]),
        high_pqc: None,
    });
    let named = topology.skipped_leaders(origin_view, tc.as_ref(), f);
    let sinces = sinces.map_or_else(
        || "-".to_owned(),
        |sinces| {
            sinces
                .iter()
                .map(|since| opt(*since))
                .collect::<Vec<_>>()
                .join(",")
        },
    );
    format!(
        "skipped {n} {height} {} {origin_view} {sinces} = {}",
        list(demoted),
        list(&named)
    )
}

fn demoted(n: u8, height: u64, window: u64, records: &[(u64, u32, u32)]) -> String {
    let c = committee(n);
    let headers: Vec<BlockHeader> = records
        .iter()
        .map(|(h, m, l)| header(*h, &keys(*m, *l)))
        .collect();
    let d = demoted_set(&c, height, 1, window, &headers)
        .iter()
        .fold(0u32, |acc, i| acc | (1 << i));
    let mut line = format!("demoted {n} {height} {window} {}", records.len());
    for (h, m, l) in records {
        line.push_str(&format!(" {h}:{m}:{l}"));
    }
    line.push_str(&format!(" = {d}"));
    line
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

#[allow(clippy::too_many_lines)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seed: u64 = args.get(1).map_or(1, |s| s.parse().unwrap());
    let count: u64 = args.get(2).map_or(2000, |s| s.parse().unwrap());
    // Preimages: the timeout preimage is unchanged; the load attestation is its own message.
    let mut out = vec![
        tmo(5, 3, None),
        tmo(5, 3, Some(1)),
        tmo(u64::MAX, u64::MAX, Some(u64::MAX - 1)),
        load(5, 3, 0),
        load(5, 3, 3),
        load(u64::MAX, u64::MAX, u64::MAX),
        load(9, 0, 0),
    ];
    // Well-formedness: a run may not start after its timeout's view.
    for (view, since) in [
        (0, None),
        (0, Some(0)),
        (0, Some(1)),
        (7, Some(7)),
        (7, Some(8)),
        (u64::MAX, Some(u64::MAX)),
        (u64::MAX - 1, Some(u64::MAX)),
    ] {
        out.push(since_ok(view, since));
    }
    // Coverage, including wrap-around (det skipped_leaders_list in topology.rs) and the
    // largest views.
    for (since, view, x, a) in [
        (0, 0, 0, 4),
        (0, 3, 3, 4),
        (1, 3, 0, 4),
        (4, 7, 0, 4),
        (6, 7, 5, 6),
        (7, 7, 0, 6),
        (6, 7, 1, 6),
        (2, 7, 1, 6),
        (5, 4, 4, 6),
        (0, 9, 3, 0),
        (u64::MAX - 1, u64::MAX, 0, 1024),
        (u64::MAX - 1, u64::MAX, u64::MAX % 1024, 1024),
        (u64::MAX - 1, u64::MAX, (u64::MAX - 2) % 1024, 1024),
        (0, u64::MAX, 1023, 1024),
    ] {
        out.push(covers(since, view, x, a));
    }
    out.push(vote(3, None));
    out.push(vote(3, Some(1)));
    out.push(vote(u64::MAX, Some(u64::MAX)));
    // TC entries.
    out.push(tc(
        3,
        &[(0, None, None), (1, Some(2), Some(1)), (3, None, Some(3))],
    ));
    out.push(tc(
        9,
        &(0..21)
            .map(|s| {
                (
                    s,
                    (s % 2 == 1).then_some(u64::from(s % 5)),
                    (s % 3 != 0).then_some(u64::from(s % 10)),
                )
            })
            .collect::<Vec<_>>(),
    ));
    // det_la_proposer_names_only_attested_leaders: n = 4, TC(0) with 0 … 3 entries attesting
    // the run [0, 0].
    for attesting in 0..=3u32 {
        let sinces: Vec<Option<u64>> = (0..3).map(|k| (k < attesting).then_some(0)).collect();
        out.push(skipped(4, 5, &[], 1, Some(&sinces)));
    }
    // View 0 (no TC) names nobody; an idle run of every view names nobody; a demoted member's
    // slot passes to its successor, whose failure is named under load; runs covering only part
    // of the failed views name only their leaders; wrap-around at `a`.
    out.push(skipped(4, 5, &[], 0, None));
    out.push(skipped(7, 9, &[], 5, Some(&[None; 5])));
    out.push(skipped(7, 9, &[3], 3, Some(&[Some(0); 5])));
    out.push(skipped(7, 9, &[], 5, Some(&[Some(2); 5])));
    out.push(skipped(
        7,
        9,
        &[],
        5,
        Some(&[Some(0), Some(3), Some(3), None, Some(4)]),
    ));
    out.push(skipped(4, 9, &[], 8, Some(&[Some(6), Some(7), Some(5)])));
    out.push(skipped(
        7,
        9,
        &[0],
        8,
        Some(&[Some(6), Some(6), Some(7), Some(7), Some(2)]),
    ));
    // det_l7b (topology.rs): n = 7, f = 2, height 15, window 128, now with every named seat a
    // candidate.
    let bit = |seats: &[u32]| {
        let mask = seats.iter().fold(0u32, |acc, s| acc | (1 << s));
        (mask, mask.count_ones())
    };
    let at = |h: u64, (mask, length): (u32, u32)| (h, mask, length);
    out.push(demoted(
        7,
        15,
        128,
        &[at(10, bit(&[2])), at(11, bit(&[4, 5]))],
    ));
    out.push(demoted(7, 15, 128, &[at(11, bit(&[0, 1, 4]))]));
    out.push(demoted(7, 15, 128, &[at(10, bit(&[2])), (12, 0x7f, 7)]));
    out.push(demoted(4, 8, 128, &[(6, 0xf, 5)]));
    out.push(demoted(4, 8, 128, &[at(6, bit(&[1]))]));
    let mut rng = Rng(seed.max(1));
    let sizes = [4usize, 7, 10, 13, 31];
    for _ in 0..count {
        let n = sizes[usize::try_from(rng.below(5)).unwrap()];
        let f = (n - 1) / 3;
        let q = n - f;
        match rng.below(5) {
            0 => {
                let height = rng.next();
                let view = rng.next();
                if rng.below(2) == 0 {
                    let hq = (rng.below(2) == 1).then(|| rng.below(view.saturating_add(1)));
                    out.push(tmo(height, view, hq));
                } else {
                    out.push(load(height, view, rng.below(view.saturating_add(1))));
                }
            }
            1 => {
                let a = rng.below(40);
                let view = if rng.below(4) == 0 {
                    u64::MAX - rng.below(100)
                } else {
                    rng.below(200)
                };
                let since = if rng.below(8) == 0 {
                    view.saturating_add(1 + rng.below(3))
                } else {
                    view - rng.below(view.min(120).saturating_add(1))
                };
                if rng.below(2) == 0 {
                    out.push(since_ok(view, Some(since)));
                } else {
                    out.push(covers(since, view, rng.below(a.max(1) + 2), a));
                }
            }
            2 => {
                let height = 2 + rng.below(1000);
                let mut demoted_list = Vec::new();
                for _ in 0..rng.below(u64::try_from(f).unwrap() + 1) {
                    let m = u32::try_from(rng.below(u64::try_from(n).unwrap())).unwrap();
                    if !demoted_list.contains(&m) {
                        demoted_list.push(m);
                    }
                }
                let origin_view = rng.below(2 * u64::try_from(n).unwrap() + 3);
                // Near the f + 1 bound: about half the entries attest, each from a random start
                // within the TC's view.
                let tc_view = origin_view.saturating_sub(1);
                let sinces: Vec<Option<u64>> = (0..q)
                    .map(|_| (rng.below(2) == 0).then(|| rng.below(tc_view + 1)))
                    .collect();
                let tc = (origin_view > 0).then_some(sinces.as_slice());
                out.push(skipped(n, height, &demoted_list, origin_view, tc));
            }
            3 => {
                let n8 = u8::try_from(n).unwrap();
                let height = 4 + rng.below(60);
                let window = [1u64, 2, 3, 8, 128][usize::try_from(rng.below(5)).unwrap()];
                let k = rng.below(6);
                let mut records = Vec::new();
                let mut at_height = 2u64;
                for _ in 0..k {
                    if at_height > height - 2 {
                        break;
                    }
                    at_height += rng.below((height - 2 - at_height) / 2 + 1);
                    let named = rng.below(u64::try_from(n).unwrap() + 1);
                    let mut mask = 0u32;
                    while u64::from(mask.count_ones()) < named {
                        mask |= 1 << rng.below(u64::try_from(n).unwrap());
                    }
                    let length = mask.count_ones() + u32::try_from(rng.below(4) / 3).unwrap();
                    records.push((at_height, mask, if mask == 0 { 0 } else { length }));
                    at_height += 1;
                }
                out.push(demoted(n8, height, window, &records));
            }
            _ => {
                let view = rng.next() >> rng.below(64);
                let since = (rng.below(3) > 0).then(|| view - rng.below(view.min(50) + 1));
                if rng.below(2) == 0 {
                    out.push(vote(view, since));
                } else {
                    let entries: Vec<_> = (0..u32::try_from(q).unwrap())
                        .map(|s| {
                            (
                                s,
                                (rng.below(2) == 0).then(|| rng.below(view.max(1))),
                                (rng.below(2) == 0).then(|| view - rng.below(view.min(9) + 1)),
                            )
                        })
                        .collect();
                    out.push(tc(view, &entries));
                }
            }
        }
    }
    for line in out {
        println!("{line}");
    }
}
