//! Stock Rust vectors for the Makoto Sumeragi view-change wire objects: timeout votes with an
//! optional PrepareQC, `form_tc` with `high_pqc`, `tc_digest`, `att_digest`, the proposal justify
//! rule, `Status` and the general `SafetyRecord` codec with `resume_view` and
//! `RestartPlan::classify`. Real BLS keys at n = 4, 7, 10 and 31.
//!
//! Usage: `makoto_pacemaker_wire <out-dir>`. Writes `<n>.roster`, `<n>.pops` and `vectors.txt`.
//! Each vector line is `op arg… = expected…`; byte arguments are hex and `-` is an absent value.
//! `--check-justify <roster> <pops> <dump>` compares an independent Makoto
//! justification run against the node's BLS verifier using those same roster files.
use iroha_core::sumeragi::crypto::{BlsCrypto, core_key};
use iroha_crypto::{Algorithm, KeyPair, bls::consensus, bls_normal_pop_prove};
use iroha_sumeragi::{
    crypto::{Crypto, Verifier, form_tc},
    message::{Echo, Qc, Status, TcEntry, TimeoutCert, TimeoutVote, VoteKind, WireMessage},
    preimage::{att_digest, echo_preimage, prop_preimage, tc_digest, vote_preimage},
    safety::{RecordedProposal, RecordedTimeout, RecordedVote, RestartPlan, SafetyRecord},
    types::{AggregateSignature, Bitmap, Committee, EpochId, Hash32, Signature},
};
use std::{env, fmt::Write as _, fs, path::Path};

const I: Hash32 = Hash32([1; 32]);
const H: u64 = 67;
const V: u64 = 9;

fn epoch() -> EpochId {
    EpochId {
        epoch: 5,
        context: Hash32([2; 32]),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn enc<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::encode_canonical(value).unwrap()
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::SafetyRecordEnvelope")]
struct Envelope {
    signature_suite: Hash32,
    certified_result_contract: Hash32,
    record: SafetyRecord,
}

struct Net {
    n: usize,
    keys: Vec<KeyPair>,
    crypto: BlsCrypto,
    committee: Committee,
    epoch: EpochId,
}

impl Net {
    fn new(n: usize, out: &Path) -> Self {
        let mut keys = (0..n)
            .map(|i| {
                let key = KeyPair::from_seed(vec![0x70, n as u8, i as u8], Algorithm::BlsNormal);
                let pop = bls_normal_pop_prove(key.private_key()).unwrap();
                (key, pop)
            })
            .collect::<Vec<_>>();
        keys.sort_by_key(|(key, _)| core_key(key.public_key()).unwrap());
        let crypto = BlsCrypto::new();
        let committee = Committee::new(
            crypto
                .admit_committee(keys.iter().map(|(k, p)| (k.public_key(), p.as_slice())))
                .unwrap(),
        )
        .unwrap();
        let mut roster = (n as u32).to_be_bytes().to_vec();
        let mut pops = Vec::new();
        for (key, pop) in &keys {
            roster.extend_from_slice(&48u16.to_be_bytes());
            roster.extend_from_slice(key.public_key().to_bytes().1);
            pops.extend_from_slice(pop);
        }
        fs::write(out.join(format!("{n}.roster")), roster).unwrap();
        fs::write(out.join(format!("{n}.pops")), pops).unwrap();
        Self {
            n,
            keys: keys.into_iter().map(|(k, _)| k).collect(),
            crypto,
            committee,
            epoch: epoch(),
        }
    }

    fn q(&self) -> usize {
        self.committee.q()
    }

    fn verifier(&self) -> Verifier<'_> {
        Verifier::new(&self.crypto, &I, &self.epoch, &self.committee)
    }

    fn sign(&self, seat: usize, preimage: &[u8]) -> [u8; 96] {
        consensus::sign_preimage(self.keys[seat].private_key(), preimage).unwrap()
    }

    fn qc(&self, kind: VoteKind, height: u64, view: u64, first: usize, block: u8) -> Qc {
        let seats = (0..self.q())
            .map(|i| (first + i) % self.n)
            .collect::<Vec<_>>();
        let mut qc = Qc {
            kind,
            instance: I,
            epoch: epoch(),
            height,
            view,
            block_hash: Hash32([block; 32]),
            result: Hash32([block ^ 0x40; 32]),
            signers: Bitmap::from_indices(self.n, seats.iter().map(|&s| s as u32)).unwrap(),
            agg_sig: AggregateSignature([0; 96]),
        };
        let message = qc.preimage();
        qc.agg_sig = AggregateSignature(
            consensus::aggregate(seats.iter().map(|&s| self.sign(s, &message))).unwrap(),
        );
        qc
    }

    /// A PrepareQC for `view` signed by the q seats starting at `first` (cyclically).
    fn prepare_qc(&self, view: u64, first: usize, block: u8) -> Qc {
        self.qc(VoteKind::Prepare, H, view, first, block)
    }

    fn timeout(&self, seat: u32, view: u64, high: Option<Qc>) -> TimeoutVote {
        let mut vote = TimeoutVote {
            instance: I,
            epoch: epoch(),
            height: H,
            view,
            high_pqc: high,
            signer: seat,
            sig: Signature([0; 96]),
        };
        vote.sig = Signature(self.sign(seat as usize % self.n, &vote.preimage()));
        vote
    }

    /// The carried QC of a seat in a mix: none, or one of two distinct QCs for each view.
    fn carried(&self, mode: usize, seat: usize) -> Option<Qc> {
        let view = match (mode, seat % 4) {
            (0, _) | (2, 0) => return None,
            (1, _) => 4,
            (_, 1) => 2,
            _ => 6,
        };
        Some(self.prepare_qc(view, seat % 2, 0x30 + view as u8))
    }
}

fn verdict<E: std::fmt::Debug>(result: Result<(), E>) -> String {
    match result {
        Ok(()) => "Valid".to_owned(),
        Err(e) => format!("{e:?}"),
    }
}

fn vote_lines(net: &Net, lines: &mut Vec<String>) {
    let n = net.n;
    let verifier = net.verifier();
    let mut cases: Vec<(Vec<u8>, Option<TimeoutVote>)> = Vec::new();
    let mut votes = Vec::new();
    for seat in [0, 1, n - 1] {
        votes.push(net.timeout(seat as u32, V, None));
        votes.push(net.timeout(seat as u32, V, Some(net.prepare_qc(3, seat, 0x21))));
        votes.push(net.timeout(seat as u32, V, Some(net.prepare_qc(V, 0, 0x22))));
    }
    let base = net.timeout(1, V, Some(net.prepare_qc(3, 1, 0x21)));
    let mut bad = base.clone();
    bad.sig = net.timeout(1, V + 1, base.high_pqc.clone()).sig;
    votes.push(bad);
    let mut bad = net.timeout(1, V, None);
    bad.epoch.epoch = 6;
    bad.sig = Signature(net.sign(1, &bad.preimage()));
    votes.push(bad);
    let mut bad = net.timeout(1, V, None);
    bad.instance = Hash32([9; 32]);
    votes.push(bad);
    votes.push(net.timeout(n as u32, V, None));
    let mut qc = net.prepare_qc(3, 0, 0x21);
    qc.kind = VoteKind::Commit;
    votes.push(net.timeout(1, V, Some(qc)));
    let mut qc = net.prepare_qc(3, 0, 0x21);
    qc.height = H - 1;
    votes.push(net.timeout(1, V, Some(qc)));
    let mut qc = net.prepare_qc(3, 0, 0x21);
    qc.epoch.epoch = 6;
    votes.push(net.timeout(1, V, Some(qc)));
    votes.push(net.timeout(1, V, Some(net.prepare_qc(V + 1, 0, 0x21))));
    let mut qc = net.prepare_qc(3, 0, 0x21);
    qc.agg_sig = net.prepare_qc(3, 1, 0x21).agg_sig;
    votes.push(net.timeout(1, V, Some(qc)));
    for vote in votes {
        cases.push((enc(&vote), Some(vote)));
    }
    let boxed = net.timeout(2 % n as u32, V, Some(net.prepare_qc(5, 2, 0x25)));
    cases.push((
        enc(&WireMessage::Timeout(Box::new(boxed.clone()))),
        Some(boxed),
    ));
    let boxed = net.timeout(0, V, None);
    cases.push((
        enc(&WireMessage::Timeout(Box::new(boxed.clone()))),
        Some(boxed),
    ));
    let full = enc(&base);
    cases.push((full[..full.len() - 1].to_vec(), None));
    let mut trailing = full.clone();
    trailing.push(0);
    cases.push((trailing, None));
    for (bytes, vote) in cases {
        let expected = match vote {
            Some(vote) => format!(
                "{} {}",
                verdict(verifier.verify_timeout(&vote)),
                hex(&enc(&vote))
            ),
            None => {
                assert!(norito::decode_canonical::<TimeoutVote>(&bytes).is_err());
                "Decode -".to_owned()
            }
        };
        lines.push(format!("vote {n} {} = {expected}", hex(&bytes)));
    }
}

fn form_lines(net: &Net, lines: &mut Vec<String>) -> Vec<TimeoutCert> {
    let (n, q) = (net.n, net.q());
    let verifier = net.verifier();
    let mut formed = Vec::new();
    let mut sets: Vec<Vec<TimeoutVote>> = Vec::new();
    for mode in 0..3 {
        // Exactly q seats, every seat, and q + 1 seats; inputs in descending seat order.
        for take in [q, n, (q + 1).min(n)] {
            let mut votes = (0..take)
                .map(|i| {
                    let seat = (i * 3 + mode) % n;
                    net.timeout(seat as u32, V, net.carried(mode, seat))
                })
                .collect::<Vec<_>>();
            votes.sort_by_key(|v| v.signer);
            votes.dedup_by_key(|v| v.signer);
            votes.reverse();
            sets.push(votes);
        }
    }
    let rejected = sets.len();
    let mut few = sets[0].clone();
    few.pop();
    sets.push(few);
    let mut repeat = sets[0].clone();
    let copy = repeat[0].clone();
    repeat.push(copy);
    sets.push(repeat);
    let mut mismatch = sets[0].clone();
    let last = mismatch.len() - 1;
    mismatch[last] = net.timeout(mismatch[last].signer, V + 1, None);
    sets.push(mismatch);
    for (index, votes) in sets.iter().enumerate() {
        let refs = votes.iter().collect::<Vec<_>>();
        let args = votes
            .iter()
            .map(|v| hex(&enc(v)))
            .collect::<Vec<_>>()
            .join(" ");
        let expected = match form_tc(&net.crypto, n, &refs) {
            Ok(tc) => {
                assert!(index < rejected && verifier.verify_tc(&tc).is_ok());
                let line = format!(
                    "{} {}",
                    hex(&enc(&tc)),
                    hex(tc_digest(&net.crypto, &tc).as_bytes())
                );
                formed.push(tc);
                line
            }
            Err(e) => {
                assert!(index >= rejected);
                format!("{e:?} -")
            }
        };
        lines.push(format!("form {n} {} {args} = {expected}", votes.len()));
    }
    formed
}

fn tc_lines(net: &Net, formed: &[TimeoutCert], lines: &mut Vec<String>) {
    let n = net.n;
    let verifier = net.verifier();
    let with_high = formed
        .iter()
        .find(|tc| tc.high_pqc.is_some())
        .unwrap()
        .clone();
    let mut cases = formed.to_vec();
    // A signer superset: one more correctly signed entry than q.
    if let Some(extra) = (0..n as u32).find(|s| with_high.entries.iter().all(|e| e.signer != *s)) {
        let mut tc = with_high.clone();
        tc.entries.push(TcEntry {
            signer: extra,
            hq: None,
        });
        tc.entries.sort_by_key(|e| e.signer);
        let sigs = tc
            .entries
            .iter()
            .map(|e| {
                consensus::sign_preimage(
                    net.keys[e.signer as usize].private_key(),
                    &iroha_sumeragi::preimage::tmo_preimage(&I, &epoch(), H, V, e.hq),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        tc.agg_sig = AggregateSignature(consensus::aggregate(sigs).unwrap());
        cases.push(tc);
    }
    // A lowered high_pqc: a valid PrepareQC of a lower view than the maximal signed hq.
    let mut lowered = with_high.clone();
    lowered.high_pqc = Some(net.prepare_qc(lowered.max_hq().unwrap() - 1, 0, 0x11));
    cases.push(lowered);
    let mut above = with_high.clone();
    above.entries[0].hq = Some(V + 1);
    cases.push(above);
    let mut wrong = with_high.clone();
    wrong.epoch.epoch = 6;
    cases.push(wrong);
    let mut dropped = with_high.clone();
    dropped.high_pqc = None;
    cases.push(dropped);
    for tc in cases {
        let expected = match verifier.verify_tc(&tc) {
            Ok(()) => format!("Valid {}", hex(tc_digest(&net.crypto, &tc).as_bytes())),
            Err(_) => "Invalid -".to_owned(),
        };
        lines.push(format!("tc {n} {V} {} = {expected}", hex(&enc(&tc))));
    }
    // att_digest over every combination of an optional justify and an optional parent CommitQC.
    let parent = net.qc(VoteKind::Commit, H - 1, 0, 0, 0x16);
    for justify in [None, Some(&formed[0]), Some(&with_high)] {
        for parent in [None, Some(&parent)] {
            let digest = att_digest(&net.crypto, justify, parent, None);
            lines.push(format!(
                "att {n} {} {} = {}",
                justify.map_or_else(|| "-".to_owned(), |tc| hex(&enc(tc))),
                parent.map_or_else(|| "-".to_owned(), |qc| hex(&enc(qc))),
                hex(digest.as_bytes())
            ));
        }
    }
    // Proposal::justify_defect (message.rs:139) with the verifier as its check.
    let mut stale = with_high.clone();
    stale.height = H + 1;
    let mut forged = with_high.clone();
    forged.agg_sig.0[7] ^= 1;
    let cases: [(u64, Option<&TimeoutCert>); 7] = [
        (0, None),
        (0, Some(&with_high)),
        (5, None),
        (V + 1, Some(&with_high)),
        (V + 2, Some(&with_high)),
        (V + 1, Some(&stale)),
        (V + 1, Some(&forged)),
    ];
    for (view, justify) in cases {
        let defect = justify_defect(&verifier, H, view, justify);
        lines.push(format!(
            "justify {n} {view} {} = {defect}",
            justify.map_or_else(|| "-".to_owned(), |tc| hex(&enc(tc)))
        ));
    }
}

/// Mirror `Proposal::justify_defect` for the vector writer and dump reader.
/// The verifier binds the certificate to the instance, epoch and exact quorum.
fn justify_defect(
    verifier: &Verifier<'_>,
    height: u64,
    view: u64,
    justify: Option<&TimeoutCert>,
) -> &'static str {
    match (view, justify) {
        (0, None) => "None",
        (0, Some(_)) => "UnexpectedJustify",
        (_, None) => "MissingJustify",
        (view, Some(tc))
            if tc.height == height
                && Some(tc.view) == view.checked_sub(1)
                && verifier.verify_tc(tc).is_ok() =>
        {
            "None"
        }
        _ => "InvalidJustify",
    }
}

/// Read `Net::new`'s two public files. Admit each key with exactly its own proof,
/// then require the canonical seat order used by the dumped certificates.
fn read_roster(
    roster: &[u8],
    pops: &[u8],
) -> Result<(BlsCrypto, Committee), Box<dyn std::error::Error>> {
    let (count, entries) = roster
        .split_first_chunk::<4>()
        .ok_or("missing roster count")?;
    let n = u32::from_be_bytes(*count) as usize;
    if !(4..=31).contains(&n) || n % 3 != 1 || entries.len() != 50 * n || pops.len() != 96 * n {
        return Err("expected a complete 3f + 1 BLS roster and proof list".into());
    }
    let crypto = BlsCrypto::new();
    let mut keys = Vec::with_capacity(n);
    for (row, pop) in entries.chunks_exact(50).zip(pops.chunks_exact(96)) {
        let bytes = row.strip_prefix(&[0, 48]).ok_or("invalid BLS key width")?;
        let pk = iroha_crypto::PublicKey::from_bytes(Algorithm::BlsNormal, bytes)?;
        let key = crypto.admit(&pk, pop)?;
        if keys.last().is_some_and(|last| last >= &key) {
            return Err("roster keys must be unique and in canonical order".into());
        }
        keys.push(key);
    }
    Ok((crypto, Committee::new(keys)?))
}

/// Compare each Makoto case with the immediately following timeout certificate.
/// An incomplete or empty dump cannot serve as a successful comparison.
fn check_justify(
    roster: &[u8],
    pops: &[u8],
    dump: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let (crypto, committee) = read_roster(roster, pops)?;
    let mut pending = None;
    let mut total = 0usize;
    for line in dump.lines() {
        if let Some(case) = line.strip_prefix("case ") {
            let (name, text) = case.split_once(": ").ok_or("missing case verdict")?;
            let expected = match text.split(',').next() {
                Some("makoto accept") => true,
                Some("makoto refuse") => false,
                _ => return Err(format!("invalid Makoto verdict for {name}").into()),
            };
            if pending.replace((name, expected)).is_some() {
                return Err("missing certificate before next case".into());
            }
            continue;
        }
        let Some(row) = line.strip_prefix("dump ") else {
            continue;
        };
        let (name, expected) = pending.take().ok_or("certificate without a case")?;
        let mut fields = row.split_whitespace();
        let mut next = || fields.next().ok_or("incomplete certificate context");
        let mut instance = Hash32::ZERO;
        hex::decode_to_slice(next()?, &mut instance.0)?;
        let mut epoch = EpochId {
            epoch: next()?.parse()?,
            context: Hash32::ZERO,
        };
        hex::decode_to_slice(next()?, &mut epoch.context.0)?;
        let height = next()?.parse()?;
        let view = next()?.parse()?;
        let wire = next()?;
        if fields.next().is_some() {
            return Err("trailing certificate fields".into());
        }
        let verifier = Verifier::new(&crypto, &instance, &epoch, &committee);
        let defect = if wire == "-" {
            "NotEncoded"
        } else {
            match WireMessage::decode(&hex::decode(wire)?, 1 << 20) {
                Ok(WireMessage::Tc(tc)) => justify_defect(&verifier, height, view, Some(&tc)),
                Ok(_) => "UnexpectedMessage",
                Err(_) => "Undecodable",
            }
        };
        if (defect == "None") != expected {
            return Err(format!("case {name} disagrees with Rust ({defect})").into());
        }
        total += 1;
    }
    if pending.is_some() || total == 0 {
        return Err("missing certificate dump".into());
    }
    Ok(total)
}

fn record_lines(net: &Net, formed: &[TimeoutCert], lines: &mut Vec<String>) {
    let n = net.n;
    let crypto = &net.crypto;
    let key = core_key(net.keys[1].public_key()).unwrap();
    let with_high = formed
        .iter()
        .find(|tc| tc.high_pqc.is_some())
        .unwrap()
        .clone();
    let high = with_high.high_pqc.clone().unwrap();
    let block = high.block_hash;
    let parent = net.qc(VoteKind::Commit, H - 1, 0, 0, 0x16);
    let fresh = SafetyRecord::fresh(I, epoch(), key.clone(), H, Some(parent.clone()));
    let sign_proposal = |r: &mut SafetyRecord| {
        let p = r.proposal.as_ref().unwrap();
        let ad = att_digest(
            crypto,
            p.justify.as_ref(),
            r.parent_commit_qc.as_ref(),
            p.exclusion.as_deref(),
        );
        let pre = prop_preimage(&I, &epoch(), H, p.view, &p.block_hash, &ad);
        r.proposal_signature = Some(Signature(net.sign(1, &pre)));
    };
    let sign_prepare = |r: &mut SafetyRecord| {
        let v = r.prepare.unwrap();
        let pre = vote_preimage(
            VoteKind::Prepare,
            &I,
            &epoch(),
            H,
            v.view,
            &v.block_hash,
            &v.result,
        );
        r.prepare_signature = Some(Signature(net.sign(1, &pre)));
    };
    let mut good = vec![fresh.clone()];
    let mut r = fresh.clone();
    r.proposal = Some(RecordedProposal {
        view: 0,
        block_hash: Hash32([0x51; 32]),
        exclusion: None,
        justify: None,
    });
    sign_proposal(&mut r);
    r.prepare = Some(RecordedVote {
        view: 0,
        block_hash: Hash32([0x51; 32]),
        result: Hash32([0x52; 32]),
    });
    sign_prepare(&mut r);
    good.push(r.clone());
    r.timeout = Some(RecordedTimeout {
        view: 0,
        high_pqc: None,
    });
    good.push(r);
    let mut r = fresh.clone();
    r.proposal = Some(RecordedProposal {
        view: V + 1,
        block_hash: block,
        exclusion: None,
        justify: Some(with_high.clone()),
    });
    sign_proposal(&mut r);
    r.prepare = Some(RecordedVote {
        view: V + 1,
        block_hash: block,
        result: Hash32([0x53; 32]),
    });
    sign_prepare(&mut r);
    r.lock = Some(high.clone());
    r.high_tc = Some(with_high.clone());
    r.timeout = Some(RecordedTimeout {
        view: V + 1,
        high_pqc: Some(high.clone()),
    });
    good.push(r.clone());
    good.push(SafetyRecord::fresh(I, epoch(), key.clone(), H, None));
    let mut only_tc = fresh.clone();
    only_tc.high_tc = Some(formed[0].clone());
    good.push(only_tc);
    let full = r;
    let mut bad: Vec<SafetyRecord> = Vec::new();
    let mut x = fresh.clone();
    x.prepare_signature.clone_from(&full.prepare_signature);
    bad.push(x);
    let mut x = full.clone();
    x.lock.as_mut().unwrap().kind = VoteKind::Commit;
    bad.push(x);
    let mut x = full.clone();
    x.lock.as_mut().unwrap().height = H + 1;
    bad.push(x);
    let mut x = full.clone();
    x.timeout = Some(RecordedTimeout {
        view: 1,
        high_pqc: Some(high.clone()),
    });
    bad.push(x);
    let mut x = full.clone();
    x.proposal.as_mut().unwrap().view = V + 2;
    bad.push(x);
    let mut x = full.clone();
    x.proposal.as_mut().unwrap().block_hash = Hash32([0x5f; 32]);
    bad.push(x);
    let mut x = fresh.clone();
    x.proposal = Some(RecordedProposal {
        view: 0,
        block_hash: block,
        exclusion: None,
        justify: Some(with_high.clone()),
    });
    bad.push(x);
    let mut x = fresh.clone();
    x.parent_commit_qc.as_mut().unwrap().height = H;
    bad.push(x);
    let mut x = full.clone();
    x.high_tc.as_mut().unwrap().epoch.epoch = 6;
    bad.push(x);
    let mut x = full.clone();
    x.prepare.as_mut().unwrap().result = Hash32([0x54; 32]);
    bad.push(x);
    let mut x = full.clone();
    x.proposal_signature.clone_from(&x.prepare_signature);
    bad.push(x);
    let mut inputs: Vec<Vec<u8>> = good
        .iter()
        .chain(bad.iter())
        .map(|r| r.encode(crypto).unwrap())
        .collect();
    let base = good[3].encode(crypto).unwrap();
    let mut x = base.clone();
    let last = x.len() - 1;
    x[last] ^= 1;
    inputs.push(x);
    // A well-formed envelope under another signature suite (safety.rs RecordEnvelope layout).
    let mut x = enc(&Envelope {
        signature_suite: crypto.hash(b"sumeragi/safety/signature-suite/v0"),
        certified_result_contract: Hash32(base[76..108].try_into().unwrap()),
        record: good[3].clone(),
    });
    let sum = crypto.hash(&x);
    x.extend_from_slice(sum.as_bytes());
    inputs.push(x);
    let mut x = base[..base.len() - 33].to_vec();
    let sum = crypto.hash(&x);
    x.extend_from_slice(sum.as_bytes());
    inputs.push(x);
    inputs.push(base[..20].to_vec());
    for bytes in inputs {
        for tip in [H - 1, H, H - 3] {
            let expected = match SafetyRecord::decode(crypto, &bytes) {
                Ok(record) => {
                    let resume = record.resume_view();
                    let same = record.encode(crypto).unwrap() == bytes;
                    let plan = RestartPlan::classify(Some(record), tip);
                    let name = match &plan {
                        RestartPlan::Unanchored => "Unanchored",
                        RestartPlan::Past => "Past",
                        RestartPlan::Resume(_) => "Resume",
                        RestartPlan::Ahead(_) => "Ahead",
                    };
                    let same = if same { "same" } else { "differs" };
                    format!("ok {resume} {name} {} {same}", plan.abstain_below())
                }
                Err(e) => format!("{e:?}"),
            };
            lines.push(format!("record {n} {tip} {} = {expected}", hex(&bytes)));
        }
    }
    assert!(RestartPlan::classify(None, H).unanchored());
    lines.push(format!("record {n} {H} - = Unanchored"));
    // Status: the default, two full statuses and a truncated one.
    let mut status = Status {
        instance: I,
        height: H,
        view: V + 1,
        committed_qc: Some(parent.clone()),
        high_pqc: Some(high.clone()),
        high_tc: Some(with_high.clone()),
        proposal_hash: Some(Hash32([0x61; 32])),
        want_proposal: true,
        probe: Some(77),
        echo: None,
    };
    let mut statuses = vec![enc(&Status::default()), enc(&status)];
    status.echo = Some(Echo {
        epoch: epoch(),
        nonce: 77,
        key: key.clone(),
        sig: Signature(net.sign(1, &echo_preimage(&I, &epoch(), 77, H))),
    });
    status.high_tc = Some(formed[0].clone());
    status.committed_qc = None;
    let full = enc(&status);
    statuses.push(full.clone());
    statuses.push(full[..full.len() - 3].to_vec());
    for bytes in statuses {
        let expected = match norito::decode_canonical::<Status>(&bytes) {
            Ok(decoded) => {
                assert_eq!(enc(&decoded), bytes);
                "same"
            }
            Err(_) => "Decode",
        };
        lines.push(format!("status {n} {} = {expected}", hex(&bytes)));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let destination = args
        .next()
        .ok_or("expected an output directory or --check-justify")?;
    if destination == "--check-justify" {
        let roster = fs::read(args.next().ok_or("expected roster file")?)?;
        let pops = fs::read(args.next().ok_or("expected proof file")?)?;
        let dump = fs::read_to_string(args.next().ok_or("expected Makoto dump")?)?;
        let total = check_justify(&roster, &pops, &dump)?;
        println!("{total} certificates agree");
        return Ok(());
    }
    let out = Path::new(&destination);
    fs::create_dir_all(out).unwrap();
    let mut lines = Vec::new();
    for n in [4usize, 7, 10, 31] {
        let net = Net::new(n, out);
        vote_lines(&net, &mut lines);
        let formed = form_lines(&net, &mut lines);
        tc_lines(&net, &formed, &mut lines);
        record_lines(&net, &formed, &mut lines);
    }
    fs::write(out.join("vectors.txt"), lines.join("\n") + "\n").unwrap();
    eprintln!("{} vectors", lines.len());
    Ok(())
}

#[test]
fn makoto_dump_uses_the_certificates_original_context() {
    let out = tempfile::tempdir().unwrap();
    let net = Net::new(4, out.path());
    let roster = fs::read(out.path().join("4.roster")).unwrap();
    let mut pops = fs::read(out.path().join("4.pops")).unwrap();
    let tc = form_lines(&net, &mut Vec::new()).pop().unwrap();
    let wire = hex(&WireMessage::Tc(Box::new(tc)).encode().unwrap());
    let context = hex(epoch().context.as_bytes());
    let case = |view, expect| {
        format!(
            "case view-{view}: makoto {expect}, rust accept\ndump {I} 5 {context} {H} {view} {wire}\n"
        )
    };
    let good = case(V + 1, "accept");
    let dump = good + &case(V + 2, "refuse");
    assert_eq!(check_justify(&roster, &pops, &dump).unwrap(), 2);
    assert!(check_justify(&roster, &pops, &case(0, "accept")).is_err());
    assert!(check_justify(&roster, &pops, "").is_err());
    assert!(check_justify(&roster, &pops, "case incomplete: makoto refuse").is_err());
    assert!(read_roster(&roster[1..], &pops).is_err());
    pops[0] ^= 1;
    assert!(read_roster(&roster, &pops).is_err());
}

#[test]
fn tc_vectors_encode_optional_certificates() {
    let out = tempfile::tempdir().unwrap();
    let net = Net::new(4, out.path());
    let formed = form_lines(&net, &mut Vec::new());
    let mut lines = Vec::new();
    tc_lines(&net, &formed, &mut lines);

    let tc = formed.iter().find(|tc| tc.high_pqc.is_some()).unwrap();
    let parent = net.qc(VoteKind::Commit, H - 1, 0, 0, 0x16);
    let justify = hex(&enc(tc));
    let commit = hex(&enc(&parent));
    for justification in ["-", justify.as_str()] {
        for parent in ["-", commit.as_str()] {
            let prefix = format!("att 4 {justification} {parent} = ");
            assert!(lines.iter().any(|line| line.starts_with(&prefix)));
        }
    }
    assert!(lines.contains(&"justify 4 0 - = None".to_owned()));
    assert!(lines.contains(&format!("justify 4 {} {justify} = None", V + 1)));
}

#[test]
fn record_vectors_reject_orphaned_and_substituted_signatures_at_each_tip() {
    let out = tempfile::tempdir().unwrap();
    let net = Net::new(4, out.path());
    let formed = form_lines(&net, &mut Vec::new());
    let mut lines = Vec::new();
    record_lines(&net, &formed, &mut lines);

    for tip in [H - 1, H, H - 3] {
        let prefix = format!("record 4 {tip} ");
        let mut orphaned = 0;
        let mut substituted = 0;
        for encoded in lines
            .iter()
            .filter_map(|line| line.strip_prefix(&prefix)?.strip_suffix(" = Inconsistent"))
        {
            let bytes = hex::decode(encoded).unwrap();
            let (frame, _) = bytes.split_last_chunk::<32>().unwrap();
            let Envelope { record, .. } = norito::decode_canonical(frame).unwrap();
            if let Some(signature) = record.prepare_signature {
                if record.prepare.is_none() {
                    assert!(record.proposal_signature.is_none());
                    orphaned += 1;
                } else if record.proposal_signature == Some(signature) {
                    assert!(record.proposal.is_some());
                    substituted += 1;
                }
            }
        }
        assert_eq!((orphaned, substituted), (1, 1), "tip {tip}");
    }
}
