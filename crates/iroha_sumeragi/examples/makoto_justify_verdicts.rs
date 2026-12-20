//! Rust's verdicts on the TimeoutCerts of the Makoto justification cases.
//!
//! The Makoto package `libraries/iroha_sumeragi/conformance/justify` builds BLS TimeoutCerts
//! signed with four fixture keys and judges each with `round_guard::verify_justify`, the
//! custody's check of the TC that justifies a proposal above view 0. After each such case line
//! (`case <name>: makoto accept|refuse, rust accept|refuse`, the second verdict being the rule
//! as read from this crate's source) it prints the inputs a Rust verifier needs:
//! `dump <instance> <roster epoch> <roster epoch context> <height> <view> <WireMessage::Tc>`.
//!
//! This example judges every dumped certificate as a stock core judges a proposal's
//! justification: `machine/proposal.rs` `check_justify` calls `Proposal::justify_defect(height,
//! |tc| tc.instance == self.instance && self.verify_tc_cached(tc))`, and `verify_tc_cached`
//! runs [`Verifier::verify_tc`] with the committee and epoch of the core's own configuration.
//! `justify_defect` is `pub(crate)`, so its four lines (message.rs: no TC at view 0, a TC above
//! it, of the proposal's height and of view `view - 1`) are restated in `judge` below; the
//! certificate check itself is the crate's own `Verifier::verify_tc` over production BLS
//! (`iroha_crypto`'s consensus suite, the calls of `iroha_core::sumeragi::crypto::BlsCrypto`,
//! as in `makoto_round_driver_traces`), with every key admitted by its proof of possession.
//!
//! Usage: `makoto_justify_verdicts <keys> <pops> <dump>`; `keys` is a big-endian u32 count and
//! per seat a big-endian u16 length 48 and the key, `pops` the 96-byte proofs in seat order.
//! Prints one line per case and exits 1 if a Rust verdict differs from Makoto's.

use std::{collections::BTreeMap, fs};

use iroha_crypto::{
    Algorithm, BlsNormalPopVerifiedKey, Hash, bls::consensus, bls::consensus::ConsensusDigest,
};
use iroha_sumeragi::{
    crypto::{AggregationError, Crypto, Verifier},
    message::{TimeoutCert, WireMessage},
    types::{AggregateSignature, Committee, EpochId, Hash32, PublicKey, Signature},
};

/// Production BLS verification over the admitted fixture keys (`BlsCrypto::new()`'s path).
struct Admitted {
    keys: BTreeMap<PublicKey, BlsNormalPopVerifiedKey>,
}

impl Crypto for Admitted {
    fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
        Hash32(Hash::new_from_chunks(chunks).into())
    }

    fn verify(&self, pk: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
        let (Some(entry), Some(digest)) = (self.keys.get(pk), ConsensusDigest::from_preimage(msg))
        else {
            return false;
        };
        consensus::verify(entry, &digest, &sig.0)
    }

    fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
        consensus::aggregate(sigs.iter().map(|sig| &sig.0))
            .map(AggregateSignature)
            .map_err(|_| AggregationError::Refused)
    }

    fn verify_aggregate(&self, pks: &[&PublicKey], msg: &[u8], agg: &AggregateSignature) -> bool {
        let Some(digest) = ConsensusDigest::from_preimage(msg) else {
            return false;
        };
        if pks.iter().any(|key| !self.keys.contains_key(*key)) {
            return false;
        }
        consensus::verify_fast_aggregate_iter(
            pks.iter().filter_map(|key| self.keys.get(*key)),
            &digest,
            &agg.0,
        )
    }

    fn verify_aggregate_multi(
        &self,
        groups: &[(Vec<&PublicKey>, Vec<u8>)],
        agg: &AggregateSignature,
    ) -> bool {
        if groups.iter().any(|(keys, message)| {
            ConsensusDigest::from_preimage(message).is_none()
                || keys.iter().any(|key| !self.keys.contains_key(*key))
        }) {
            return false;
        }
        consensus::verify_aggregate_multi_iter(
            groups.iter().filter_map(|(keys, message)| {
                ConsensusDigest::from_preimage(message)
                    .map(|digest| (keys.iter().filter_map(move |key| self.keys.get(*key)), digest))
            }),
            &agg.0,
        )
    }
}

fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len() % 2 == 0, "odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hash32(text: &str) -> Hash32 {
    Hash32(unhex(text).try_into().expect("32 bytes"))
}

/// `check_justify` of a core of `instance`, at `height`, with `verifier`'s configuration, for a
/// proposal of `view` carrying `tc` (always `Some` here): accept iff no defect.
fn judge(verifier: &Verifier<'_>, instance: &Hash32, height: u64, view: u64, tc: &TimeoutCert) -> (bool, String) {
    // Proposal::justify_defect (message.rs): (0, Some(_)) => UnexpectedJustify; (view, Some(tc))
    // => InvalidJustify unless tc.height == height, tc.view == view - 1 and verify(tc).
    if view == 0 {
        return (false, "UnexpectedJustify".into());
    }
    if tc.height != height || Some(tc.view) != view.checked_sub(1) {
        return (false, "InvalidJustify (height or view)".into());
    }
    // check_justify's closure: tc.instance == self.instance && self.verify_tc_cached(tc).
    if &tc.instance != instance {
        return (false, "InvalidJustify (instance)".into());
    }
    match verifier.verify_tc(tc) {
        Ok(()) => (true, "Ok".into()),
        Err(error) => (false, format!("InvalidJustify ({error:?})")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(args.len(), 4, "usage: makoto_justify_verdicts <keys> <pops> <dump>");
    let key_file = fs::read(&args[1]).expect("keys");
    let pops = fs::read(&args[2]).expect("pops");
    let n = u32::from_be_bytes(key_file[..4].try_into().unwrap()) as usize;
    let mut keys = Vec::new();
    let mut admitted = BTreeMap::new();
    for seat in 0..n {
        let at = 4 + seat * 50;
        assert_eq!(&key_file[at..at + 2], &[0, 48], "a 48-byte key");
        let raw = &key_file[at + 2..at + 50];
        let public = iroha_crypto::PublicKey::from_bytes(Algorithm::BlsNormal, raw).expect("BLS key");
        let pop = &pops[seat * 96..seat * 96 + 96];
        let credential = BlsNormalPopVerifiedKey::from_owned_uncached(public, pop)
            .unwrap_or_else(|_| panic!("seat {seat}: the proof of possession admits its key"));
        let key = PublicKey::new(raw.to_vec()).expect("a 48-byte consensus key");
        admitted.insert(key.clone(), credential);
        keys.push(key);
    }
    let committee = Committee::new(keys).expect("committee");
    let crypto = Admitted { keys: admitted };
    let dump = fs::read_to_string(&args[3]).expect("dump");
    let mut case: Option<(String, bool)> = None;
    let (mut total, mut differ) = (0, 0);
    for line in dump.lines() {
        if let Some(rest) = line.strip_prefix("case ") {
            let (name, verdicts) = rest.split_once(": ").expect("case line");
            case = Some((name.to_string(), verdicts.starts_with("makoto accept")));
            continue;
        }
        let Some(rest) = line.strip_prefix("dump ") else {
            continue;
        };
        let (name, makoto) = case.take().expect("a dump follows its case line");
        let fields: Vec<&str> = rest.split(' ').collect();
        assert_eq!(fields.len(), 6, "dump line of {name}");
        let instance = hash32(fields[0]);
        let epoch = EpochId {
            epoch: fields[1].parse().expect("epoch"),
            context: hash32(fields[2]),
        };
        let height: u64 = fields[3].parse().expect("height");
        let view: u64 = fields[4].parse().expect("view");
        let verifier = Verifier::new(&crypto, &instance, &epoch, &committee);
        let (rust, why) = if fields[5] == "-" {
            (false, "not encoded".to_string())
        } else {
            match WireMessage::decode(&unhex(fields[5]), 1 << 20) {
                Ok(WireMessage::Tc(tc)) => judge(&verifier, &instance, height, view, &tc),
                Ok(other) => (false, format!("decoded as another message: {other:?}")),
                Err(error) => (false, format!("undecodable: {error:?}")),
            }
        };
        total += 1;
        let mark = if rust == makoto { "" } else { "  DIFFERS" };
        differ += usize::from(rust != makoto);
        println!(
            "case {name}: makoto {}, rust run {} ({why}){mark}",
            if makoto { "accept" } else { "refuse" },
            if rust { "accept" } else { "refuse" },
        );
    }
    println!("{differ} of {total} certificates differ between Makoto and the Rust run");
    std::process::exit(i32::from(differ != 0));
}
