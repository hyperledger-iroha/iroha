//! Load-attestation vectors for the Makoto port (spec §2.1 load attestation, §3.3, §3.4).
//!
//! Every line is `<op> <args…> = <expected…>`; byte strings are lowercase hex and `-` is an
//! absent value. The Makoto checker replays the arguments and must print exactly the expected
//! text.
//!
//! - `tmo <h> <v> <hq|-> <load> = <preimage>`: `preimage::tmo_preimage` with instance
//!   `[0x11; 32]`, epoch 7 and context `[0x22; 32]`.
//! - `load_ok <n> <load> = <0|1>`: `Bitmap::is_well_formed(n)` (exact length `ceil(n/8)`, no bit
//!   `≥ n`).
//! - `tc <view> <entries> = <frame>`: the canonical Norito frame of a `TimeoutCert` at height 5
//!   with instance and context zero, epoch 0, a zero aggregate signature and no `high_pqc`
//!   (an encoding vector only), whose comma-separated entries are `<signer>:<hq|->:<load>`.
//! - `skipped <n> <height> <demoted> <origin_view> <loads> = <named>`: `Topology::skipped_leaders`
//!   for the identity permutation of `0..n`, `D_h` = the comma-separated `demoted` list (`-`:
//!   empty), and a justifying TC whose `q` entries carry the comma-separated `loads` (`-`: no
//!   TC, view 0). `named` is the comma-separated list of named canonical indices (`-`: none).
//! - `demoted <n> <height> <window> <k> (<height>:<bitmap>:<length>)* = <D>`: the bitmap of
//!   `topology::demoted_set` over committed headers whose skipped lists name the bitmap's seats
//!   in `length` entries (repeats of the lowest seat pad a list longer than the bitmap; genesis
//!   height 1). Every named seat is a candidate however many one header names (the
//!   `makoto_pacemaker_demotion` format, without the former at-most-`f` evidence rule).
//!
//! Usage: `makoto_load_attestation_vectors [seed] [cases]`.

use std::fmt::Write as _;

use iroha_sumeragi::{
    message::{BlockHeader, TcEntry, TimeoutCert},
    preimage::tmo_preimage,
    topology::{Topology, demoted_set},
    types::{
        AggregateSignature, Bitmap, Committee, ControlWitness, EpochId, Hash32, PublicKey,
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

fn bits(n: usize, members: &[u32]) -> Bitmap {
    Bitmap::from_indices(n, members.iter().copied()).unwrap()
}

fn mask_members(n: usize, mask: u32) -> Vec<u32> {
    (0..u32::try_from(n).unwrap())
        .filter(|i| mask & (1 << i) != 0)
        .collect()
}

fn tmo(h: u64, v: u64, hq: Option<u64>, load: &Bitmap) -> String {
    let epoch = EpochId {
        epoch: 7,
        context: Hash32([0x22; 32]),
    };
    let preimage = tmo_preimage(&Hash32([0x11; 32]), &epoch, h, v, hq, load);
    format!(
        "tmo {h} {v} {} {} = {}",
        opt(hq),
        hex(load.as_bytes()),
        hex(&preimage)
    )
}

fn load_ok(n: usize, load: &[u8]) -> String {
    let ok = Bitmap::from_bytes(load.to_vec()).is_well_formed(n);
    format!("load_ok {n} {} = {}", hex(load), u8::from(ok))
}

fn tc(view: u64, entries: &[(ValidatorIndex, Option<u64>, Bitmap)]) -> String {
    let cert = TimeoutCert {
        instance: Hash32::ZERO,
        epoch: EpochId {
            epoch: 0,
            context: Hash32::ZERO,
        },
        height: 5,
        view,
        entries: entries
            .iter()
            .map(|(signer, hq, load)| TcEntry {
                signer: *signer,
                hq: *hq,
                load: load.clone(),
            })
            .collect(),
        agg_sig: AggregateSignature([0; 96]),
        high_pqc: None,
    };
    let listed = entries
        .iter()
        .map(|(signer, hq, load)| format!("{signer}:{}:{}", opt(*hq), hex(load.as_bytes())))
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
    loads: Option<&[u32]>,
) -> String {
    let f = (n - 1) / 3;
    let perm: Vec<ValidatorIndex> = (0..u32::try_from(n).unwrap()).collect();
    let topology = Topology::from_parts(perm, demoted, height).unwrap();
    let tc = loads.map(|masks| TimeoutCert {
        instance: Hash32::ZERO,
        epoch: EpochId {
            epoch: 0,
            context: Hash32::ZERO,
        },
        height,
        view: origin_view.saturating_sub(1),
        entries: masks
            .iter()
            .enumerate()
            .map(|(signer, mask)| TcEntry {
                signer: u32::try_from(signer).unwrap(),
                hq: None,
                load: bits(n, &mask_members(n, *mask)),
            })
            .collect(),
        agg_sig: AggregateSignature([0; 96]),
        high_pqc: None,
    });
    let named = topology.skipped_leaders(origin_view, tc.as_ref(), f);
    let loads = loads.map_or_else(
        || "-".to_owned(),
        |masks| {
            masks
                .iter()
                .map(|m| hex(bits(n, &mask_members(n, *m)).as_bytes()))
                .collect::<Vec<_>>()
                .join(",")
        },
    );
    format!(
        "skipped {n} {height} {} {origin_view} {loads} = {}",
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

    fn mask(&mut self, n: usize) -> u32 {
        let full = if n >= 32 { u32::MAX } else { (1u32 << n) - 1 };
        u32::try_from(self.next() & u64::from(full)).unwrap()
    }
}

#[allow(clippy::too_many_lines)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seed: u64 = args.get(1).map_or(1, |s| s.parse().unwrap());
    let count: u64 = args.get(2).map_or(2000, |s| s.parse().unwrap());
    // Preimages: the load follows enc(hq) as be32(len) ‖ bytes.
    let mut out = vec![
        tmo(5, 3, None, &Bitmap::new(4)),
        tmo(5, 3, Some(1), &bits(4, &[0, 2])),
        tmo(u64::MAX, u64::MAX, Some(u64::MAX - 1), &bits(31, &[0, 30])),
        tmo(9, 0, None, &bits(10, &[9])),
    ];
    // Well-formedness: spare bits, short, long and empty loads.
    for (n, load) in [
        (4usize, vec![0x0f]),
        (4, vec![0x10]),
        (4, vec![0x80]),
        (4, vec![]),
        (4, vec![0, 0]),
        (8, vec![0xff]),
        (9, vec![0xff, 0x01]),
        (9, vec![0xff, 0x02]),
        (31, vec![0xff, 0xff, 0xff, 0x7f]),
        (31, vec![0xff, 0xff, 0xff, 0xff]),
        (1024, vec![0xff; 128]),
        (1024, vec![0xff; 129]),
    ] {
        out.push(load_ok(n, &load));
    }
    // TC entries.
    out.push(tc(
        3,
        &[
            (0, None, Bitmap::new(4)),
            (1, Some(2), bits(4, &[1, 3])),
            (3, None, bits(4, &[0])),
        ],
    ));
    out.push(tc(
        9,
        &(0..21)
            .map(|s| {
                (
                    s,
                    (s % 2 == 1).then_some(u64::from(s % 5)),
                    bits(31, &[s, 30]),
                )
            })
            .collect::<Vec<_>>(),
    ));
    // det_la_proposer_names_only_attested_leaders: n = 4, TC(0) with 0 … 3 entries attesting
    // L(h, 0) = member h mod 4 for the identity permutation.
    for attesting in 0..=3u32 {
        let masks: Vec<u32> = (0..3)
            .map(|k| if k < attesting { 1 << 1 } else { 0 })
            .collect();
        out.push(skipped(4, 5, &[], 1, Some(&masks)));
    }
    // View 0 (no TC) names nobody; an idle run of every view names nobody; a demoted member's
    // slot passes to its successor, whose failure is named under load.
    out.push(skipped(4, 5, &[], 0, None));
    out.push(skipped(7, 9, &[], 5, Some(&[0; 5])));
    out.push(skipped(7, 9, &[3], 3, Some(&[0x7f; 5])));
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
        match rng.below(4) {
            0 => {
                let height = rng.next();
                let view = rng.next();
                let hq = (rng.below(2) == 1).then(|| rng.below(view.saturating_add(1)));
                out.push(tmo(
                    height,
                    view,
                    hq,
                    &bits(n, &mask_members(n, rng.mask(n))),
                ));
            }
            1 => {
                let mut load = bits(n, &mask_members(n, rng.mask(n))).as_bytes().to_vec();
                match rng.below(4) {
                    0 => load.push(0),
                    1 => {
                        load.pop();
                    }
                    2 => {
                        if n % 8 != 0 {
                            let spare = n % 8
                                + usize::try_from(rng.below(u64::try_from(8 - n % 8).unwrap()))
                                    .unwrap();
                            *load.last_mut().unwrap() |= 1 << spare;
                        }
                    }
                    _ => {}
                }
                out.push(load_ok(n, &load));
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
                let origin_view = rng.below(u64::try_from(n).unwrap() + 3);
                // Mostly near the f + 1 bound: each entry attests each member with probability
                // about one half.
                let masks: Vec<u32> = (0..q).map(|_| rng.mask(n)).collect();
                let tc = (origin_view > 0).then_some(masks.as_slice());
                out.push(skipped(n, height, &demoted_list, origin_view, tc));
            }
            _ => {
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
        }
    }
    for line in out {
        println!("{line}");
    }
}
