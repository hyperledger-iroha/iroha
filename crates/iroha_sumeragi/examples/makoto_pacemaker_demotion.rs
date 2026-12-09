//! Demotion vectors for the Makoto port (`round_parent::remember` and `demotions`).
//!
//! Every line is `case <n> <height> <window> <k> (<height>:<bitmap>:<length>)* -> <D>`, where
//! `D` is the bitmap of `topology::demoted_set` over committed headers whose skipped lists
//! name the bitmap's seats in `length` entries (repeats of the lowest seat pad a list longer
//! than the bitmap; genesis height 1). Under load attestation (spec §2.1) a header names only
//! failed leaders whose load `f + 1` entries of its justifying TC attest, so every named seat
//! is a candidate however many one header names; the former at-most-`f` evidence test is gone.
//! The fixed cases port `det_l7b` and the idle n = 4 capture; the rest are drawn from a seeded
//! generator. `makoto_load_attestation_vectors` covers the header rule itself.
//!
//! Usage: `makoto_pacemaker_demotion [seed] [cases]`.

use iroha_sumeragi::{
    message::BlockHeader,
    topology::demoted_set,
    types::{Committee, ControlWitness, EpochId, Hash32, PublicKey},
};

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

fn case(n: u8, height: u64, window: u64, records: &[(u64, u32, u32)]) -> String {
    let c = committee(n);
    let headers: Vec<BlockHeader> = records
        .iter()
        .map(|(h, m, l)| header(*h, &keys(*m, *l)))
        .collect();
    let demoted = demoted_set(&c, height, 1, window, &headers);
    let d = demoted.iter().fold(0u32, |acc, i| acc | (1 << i));
    let mut line = format!("case {n} {height} {window} {}", records.len());
    for (h, m, l) in records {
        line.push_str(&format!(" {h}:{m}:{l}"));
    }
    line.push_str(&format!(" -> {d}"));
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seed = args.get(1).map_or(1, |s| s.parse().unwrap());
    let count = args.get(2).map_or(2000, |s| s.parse().unwrap());
    // det_l7b (topology.rs): n = 7, f = 2, height 15, window 128.
    let bit = |seats: &[u32]| {
        let mask = seats.iter().fold(0u32, |acc, s| acc | (1 << s));
        (mask, mask.count_ones())
    };
    let at = |h: u64, (mask, length): (u32, u32)| (h, mask, length);
    println!(
        "{}",
        case(7, 15, 128, &[at(10, bit(&[2])), at(11, bit(&[4, 5]))])
    );
    println!("{}", case(7, 15, 128, &[at(11, bit(&[0, 1, 4]))]));
    println!("{}", case(7, 15, 128, &[at(10, bit(&[2])), (12, 0x7f, 7)]));
    println!(
        "{}",
        case(7, 15, 128, &[at(10, bit(&[2])), at(12, bit(&[0, 1]))])
    );
    println!("{}", case(4, 15, 128, &[at(12, bit(&[1]))]));
    println!("{}", case(4, 15, 128, &[at(12, bit(&[1, 2]))]));
    // The n = 4 capture's header shapes: origin view 5 lists five skipped leaders (every seat,
    // one twice), now ranked like any other names (an idle run names nobody, so this header
    // occurs only under attested load); origin view 1 lists the view-0 leader alone, D = [it].
    println!("{}", case(4, 8, 128, &[(6, 0xf, 5)]));
    println!("{}", case(4, 8, 128, &[at(6, bit(&[1]))]));
    let mut rng = Rng(seed.max(1));
    let sizes = [4u8, 7, 10, 13, 31];
    for _ in 0..count {
        let n = sizes[usize::try_from(rng.below(5)).unwrap()];
        let f = (u64::from(n) - 1) / 3;
        let height = 4 + rng.below(60);
        let window = [1u64, 2, 3, 8, 128][usize::try_from(rng.below(5)).unwrap()];
        let k = rng.below(6);
        let mut records = Vec::new();
        let mut at = 2u64;
        for _ in 0..k {
            if at > height - 2 {
                break;
            }
            at += rng.below((height - 2 - at) / 2 + 1);
            // Mostly at or near f names, sometimes every seat.
            let named = (rng.below(f + 3)).min(u64::from(n));
            let mut mask = 0u32;
            while u64::from(mask.count_ones()) < named {
                mask |= 1 << rng.below(u64::from(n));
            }
            // A repeated name lengthens the list without naming another seat.
            let length = mask.count_ones() + u32::try_from(rng.below(4) / 3).unwrap();
            records.push((at, mask, if mask == 0 { 0 } else { length }));
            at += 1;
        }
        println!("{}", case(n, height, window, &records));
    }
}
