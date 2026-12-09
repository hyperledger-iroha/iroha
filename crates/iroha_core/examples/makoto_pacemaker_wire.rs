//! Stock Rust vectors for the Makoto Sumeragi view-change wire objects: timeout votes with an
//! optional PrepareQC and an optional load attestation (`loaded_since`, whose signature is
//! aggregated into the timeout's), `form_tc` with `high_pqc`, `tc_digest`, `att_digest`, the
//! proposal justify rule, `Status` and the general `SafetyRecord` codec with `resume_view` and
//! `RestartPlan::classify`. Real BLS keys at n = 4, 7, 10 and 31.
//!
//! Usage: `makoto_pacemaker_wire <out-dir>`. Writes `<n>.roster`, `<n>.pops` and `vectors.txt`.
//! Each vector line is `op arg… = expected…`; byte arguments are hex and `-` is an absent value.
use iroha_core::sumeragi::crypto::{BlsCrypto, core_key};
use iroha_crypto::{Algorithm, KeyPair, bls::consensus, bls_normal_pop_prove};
use iroha_sumeragi::{
    crypto::{Crypto, Verifier, form_tc},
    message::{Echo, Qc, Status, TcEntry, TimeoutCert, TimeoutVote, VoteKind, WireMessage},
    preimage::{
        att_digest, echo_preimage, load_preimage, prop_preimage, tc_digest, tmo_preimage,
        vote_preimage,
    },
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

    /// The load attestation a seat signs for a timeout of `view` (§2.1): seats ≡ 0 (mod 3)
    /// attest a run from view 0, seats ≡ 1 a run of `view` alone, seats ≡ 2 none, so a TC of
    /// three or more seats carries distinct `loaded_since` under one `hq`.
    fn since(seat: u32, view: u64) -> Option<u64> {
        match seat % 3 {
            0 => Some(0),
            1 => Some(view),
            _ => None,
        }
    }

    /// The signature of `vote`: its timeout preimage, aggregated with its load preimage when it
    /// carries `loaded_since`.
    fn timeout_sig(&self, seat: usize, vote: &TimeoutVote) -> Signature {
        let mut shares = vec![self.sign(seat, &vote.preimage())];
        if let Some(load) = vote.load_preimage() {
            shares.push(self.sign(seat, &load));
        }
        Signature(consensus::aggregate(shares).unwrap())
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
            loaded_since: Self::since(seat, view),
        };
        vote.sig = self.timeout_sig(seat as usize % self.n, &vote);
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
    bad.sig = net.timeout_sig(1, &bad);
    votes.push(bad);
    // Load attestations (§2.1): a run starting after the view (signed), an attestation
    // stripped from its aggregate, a rewritten run start, an attestation added without its
    // signature, and the timeout signature presented alone with the attestation.
    let mut bad = net.timeout(1, V, None);
    bad.loaded_since = Some(V + 1);
    bad.sig = net.timeout_sig(1, &bad);
    votes.push(bad);
    let mut bad = net.timeout(0, V, None);
    bad.loaded_since = None;
    votes.push(bad);
    let mut bad = net.timeout(0, V, None);
    bad.loaded_since = Some(1);
    votes.push(bad);
    let mut bad = net.timeout(2 % n as u32, V, None);
    assert!(bad.loaded_since.is_none() || n < 3);
    bad.loaded_since = Some(0);
    votes.push(bad);
    let mut bad = net.timeout(0, V, None);
    bad.sig = Signature(net.sign(0, &bad.preimage()));
    votes.push(bad);
    let mut wide = net.timeout(0, u64::MAX, None);
    wide.loaded_since = Some(u64::MAX);
    wide.sig = net.timeout_sig(0, &wide);
    votes.push(wide);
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
            loaded_since: Net::since(extra, V),
        });
        tc.entries.sort_by_key(|e| e.signer);
        let sigs = tc
            .entries
            .iter()
            .flat_map(|e| {
                let key = net.keys[e.signer as usize].private_key();
                let load = e
                    .loaded_since
                    .map(|since| load_preimage(&I, &epoch(), H, V, since));
                std::iter::once(tmo_preimage(&I, &epoch(), H, V, e.hq))
                    .chain(load)
                    .map(|preimage| consensus::sign_preimage(key, &preimage).unwrap())
                    .collect::<Vec<_>>()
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
    // Load attestations (§2.1): a rewritten run start, a run starting after the view, and an
    // attestation stripped from an entry (the aggregate still holds its signature).
    if let Some(at) = with_high
        .entries
        .iter()
        .position(|e| e.loaded_since.is_some())
    {
        let mut rewritten = with_high.clone();
        let since = rewritten.entries[at].loaded_since.unwrap();
        rewritten.entries[at].loaded_since = Some(if since == 0 { V } else { 0 });
        cases.push(rewritten);
        let mut late = with_high.clone();
        late.entries[at].loaded_since = Some(V + 1);
        cases.push(late);
        let mut stripped = with_high.clone();
        stripped.entries[at].loaded_since = None;
        cases.push(stripped);
    }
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
            let digest = att_digest(&net.crypto, justify, parent);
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
        let defect = match (view, justify) {
            (0, None) => "None",
            (0, Some(_)) => "UnexpectedJustify",
            (_, None) => "MissingJustify",
            (view, Some(tc)) => {
                if tc.height != H
                    || Some(tc.view) != view.checked_sub(1)
                    || verifier.verify_tc(tc).is_err()
                {
                    "InvalidJustify"
                } else {
                    "None"
                }
            }
        };
        lines.push(format!(
            "justify {n} {view} {} = {defect}",
            justify.map_or_else(|| "-".to_owned(), |tc| hex(&enc(tc)))
        ));
    }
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
        let ad = att_digest(crypto, p.justify.as_ref(), r.parent_commit_qc.as_ref());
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
    x.prepare_signature = full.prepare_signature;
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
    x.proposal_signature = x.prepare_signature;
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

fn main() {
    let destination = env::args().nth(1).expect("output directory");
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
}
