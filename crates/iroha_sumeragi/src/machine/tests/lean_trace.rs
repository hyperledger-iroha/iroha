//! Differential replay of fixed-height restart and silent-leader executions by Lean.

use std::{cell::RefCell, collections::BTreeSet, fmt::Write as _, rc::Rc};

use super::{I, cluster::Cluster};
use crate::{
    api::{Action, Event},
    crypto::{Crypto, Verifier},
    machine::ExecState,
    message::{Qc, TimeoutCert, VoteKind, WireMessage},
    preimage,
    safety::SafetyRecord,
    testing::{FakeValidators, SignLog, TEST_EPOCH},
    types::PublicKey,
};

const HEIGHT: u64 = 1;
const DEADLINE: u64 = 60_000;

fn optional(view: Option<u64>) -> String {
    view.map_or_else(|| "-".into(), |v| v.to_string())
}

/// The real Core produces each signature. PersistSafety associates it with the covered
/// original preimage in this instant-durability fixture. All captured preimages are
/// compared with the complete signer log at the end, including the proxy's own shares.
struct Trace {
    rows: String,
    retained: BTreeSet<String>,
    originals: BTreeSet<(PublicKey, Vec<u8>)>,
    validators: FakeValidators,
    log: SignLog,
}

impl Trace {
    fn emit(&mut self, time: u64, row: String) {
        writeln!(self.rows, "{time} {row}").unwrap();
    }

    // PersistSafety repeats retained evidence whenever another record field changes.
    fn retained_evidence(&mut self, time: u64, row: String) {
        if self.retained.insert(row.clone()) {
            self.emit(time, row);
        }
    }

    fn verifier(&self) -> Verifier<'_> {
        Verifier::new(
            &self.validators.crypto,
            &I,
            &TEST_EPOCH.id,
            &self.validators.committee,
        )
    }

    fn certificate(&mut self, time: u64, peer: usize, qc: &Qc) {
        self.verifier().verify_qc(qc).unwrap();
        assert!(self.log.qc_provenance_ok(&self.validators.committee, qc));
        let name = match qc.kind {
            VoteKind::Prepare => "learn",
            VoteKind::Commit => "install",
        };
        let row = format!(
            "{name} {peer} {} {} {} {} {}",
            qc.height,
            qc.view,
            qc.block_hash,
            qc.result,
            qc.signers.as_bytes()[0]
        );
        match qc.kind {
            VoteKind::Prepare => self.retained_evidence(time, row),
            VoteKind::Commit => self.emit(time, row),
        }
    }

    fn tc(&mut self, time: u64, peer: usize, tc: &TimeoutCert) {
        self.verifier().verify_tc(tc).unwrap();
        assert!(self.log.tc_provenance_ok(&self.validators.committee, tc));
        assert!(
            tc.high_pqc.is_none(),
            "scenario expects a fresh proposal after view zero"
        );
        let entries = tc
            .entries
            .iter()
            .map(|e| format!("{}:{}", e.signer, optional(e.hq)))
            .collect::<Vec<_>>()
            .join(" ");
        self.retained_evidence(
            time,
            format!(
                "tc {peer} {} {} {} {entries}",
                tc.height,
                tc.view,
                optional(tc.max_hq())
            ),
        );
    }

    fn signed(&mut self, key: &PublicKey, preimage: Vec<u8>) -> bool {
        self.log.was_signed(key, &preimage) && self.originals.insert((key.clone(), preimage))
    }

    fn record(&mut self, time: u64, peer: usize, r: &SafetyRecord) {
        assert_eq!(r.instance, I);
        assert_eq!(r.epoch, TEST_EPOCH.id);
        assert_eq!(
            self.validators.committee.index_of(&r.key),
            Some(peer.try_into().unwrap())
        );
        if let Some(tc) = &r.high_tc {
            self.tc(time, peer, tc);
        }
        if let (Some(v), Some(sig)) = (r.prepare, r.prepare_signature) {
            let msg = preimage::vote_preimage(
                VoteKind::Prepare,
                &I,
                &r.epoch,
                r.height,
                v.view,
                &v.block_hash,
                &v.result,
            );
            assert!(self.validators.crypto.verify(&r.key, &msg, &sig));
            if self.signed(&r.key, msg) {
                self.emit(
                    time,
                    format!(
                        "prepare {peer} {} {} {} {}",
                        r.height, v.view, v.block_hash, v.result
                    ),
                );
            }
        }
        if let Some(qc) = &r.lock {
            assert_eq!(qc.kind, VoteKind::Prepare);
            self.certificate(time, peer, qc);
            let msg = preimage::vote_preimage(
                VoteKind::Commit,
                &I,
                &r.epoch,
                r.height,
                qc.view,
                &qc.block_hash,
                &qc.result,
            );
            if self.signed(&r.key, msg) {
                self.emit(
                    time,
                    format!(
                        "commit {peer} {} {} {} {}",
                        r.height, qc.view, qc.block_hash, qc.result
                    ),
                );
            }
        }
        if let Some(t) = &r.timeout {
            let msg = preimage::tmo_preimage(&I, &r.epoch, r.height, t.view, t.hq(), &t.load);
            if self.signed(&r.key, msg) {
                self.emit(
                    time,
                    format!(
                        "timeout {peer} {} {} {}",
                        r.height,
                        t.view,
                        optional(t.hq())
                    ),
                );
            }
        }
    }

    fn observe(&mut self, time: u64, peer: usize, action: &Action) {
        match action {
            Action::PersistSafety(r) if r.height == HEIGHT => self.record(time, peer, r),
            Action::CommitBlock { block, commit_qc } if block.header().height == HEIGHT => {
                assert!(
                    self.verifier()
                        .verify_commit_qc(commit_qc, Some(block.header()))
                );
                assert_eq!(block.hash(&self.validators.crypto), commit_qc.block_hash);
                assert_eq!(super::result_of(block), commit_qc.result);
                self.certificate(time, peer, commit_qc);
            }
            _ => {}
        }
    }

    /// Audit completeness independently of the exporter. The signing log includes
    /// original signatures and exact retries, also for votes pooled locally.
    fn check_signatures(&self) {
        let mut found = BTreeSet::new();
        for kind in [
            preimage::KIND_PREPARE,
            preimage::KIND_COMMIT,
            preimage::KIND_TIMEOUT,
        ] {
            let mut scope = preimage::TAG_SIG.to_vec();
            scope.push(kind);
            scope.extend_from_slice(I.as_bytes());
            scope.extend_from_slice(&TEST_EPOCH.id.epoch.to_be_bytes());
            scope.extend_from_slice(TEST_EPOCH.id.context.as_bytes());
            scope.extend_from_slice(&HEIGHT.to_be_bytes());
            for entry in self
                .log
                .signatures()
                .into_iter()
                .filter(|s| s.preimage.starts_with(&scope))
            {
                assert!(
                    self.validators
                        .crypto
                        .verify(&entry.key, &entry.preimage, &entry.sig)
                );
                found.insert((entry.key, entry.preimage));
            }
        }
        assert_eq!(
            self.originals, found,
            "every original signature must reach the trace"
        );
    }
}

fn traced_cluster() -> (Cluster, Rc<RefCell<Trace>>) {
    let log = SignLog::new();
    let validators = FakeValidators::new(4, 7, Some(log.clone()));
    let mut cluster = Cluster::with_validators(
        validators.clone(),
        Default::default(),
        Default::default(),
        false,
    );
    let trace = Rc::new(RefCell::new(Trace {
        rows: format!("committee {} {HEIGHT}\n", validators.committee.n()),
        retained: BTreeSet::new(),
        originals: BTreeSet::new(),
        validators,
        log,
    }));
    let sink = Rc::clone(&trace);
    cluster.observe = Some(Box::new(move |t, p, a| sink.borrow_mut().observe(t, p, a)));
    (cluster, trace)
}

fn restart_trace() {
    let (mut cluster, trace) = traced_cluster();
    // Hold the first proposal and prevent TC formation until every node has a
    // durable timeout. The restored set-A voter then receives the genuine old proposal.
    cluster.hook = Box::new(|_, _, event| {
        matches!(event, Event::Message { msg, .. } if
        matches!(msg, WireMessage::Timeout(_) | WireMessage::Tc(_) | WireMessage::Status(_))
        || matches!(msg, WireMessage::Proposal(p) if p.proposal.view == 0))
    });
    let restarted =
        usize::try_from(cluster.nodes[0].core.as_ref().unwrap().rnd.proxy_tail()).unwrap();
    for t in (0..20_000).step_by(25) {
        cluster.run_until(t);
        if cluster
            .nodes
            .iter()
            .all(|n| n.core.as_ref().unwrap().timeout_view == Some(0))
        {
            break;
        }
    }
    assert!(
        cluster
            .nodes
            .iter()
            .all(|n| n.core.as_ref().unwrap().timeout_view == Some(0))
    );
    let record = SafetyRecord::decode(
        &cluster.v.crypto,
        cluster.nodes[restarted].record.as_ref().unwrap(),
    )
    .unwrap();
    let timeout = record.timeout.as_ref().unwrap();
    assert_eq!(
        (record.height, timeout.view, timeout.hq()),
        (HEIGHT, 0, None)
    );
    cluster.crash(restarted);
    cluster.start(restarted);
    let core = cluster.nodes[restarted].core.as_ref().unwrap();
    assert_eq!(
        (core.height, core.view, core.timeout_view),
        (record.height, 0, Some(timeout.view))
    );
    trace.borrow_mut().emit(
        cluster.now,
        format!(
            "restart {restarted} {} {} {}",
            record.height,
            timeout.view,
            optional(timeout.hq())
        ),
    );

    let (index, old_hash) = cluster
        .held
        .iter()
        .enumerate()
        .find_map(|(index, (peer, event))| {
            if *peer == restarted
                && let Event::Message {
                    msg: WireMessage::Proposal(p),
                    ..
                } = event
            {
                Some((index, p.proposal.block_hash(&cluster.v.crypto)))
            } else {
                None
            }
        })
        .expect("first-view signed proposal held for the restored voter");
    let (_, delayed) = cluster.held.remove(index);
    cluster.inject(cluster.now, restarted, delayed);
    cluster.run_until(cluster.now + 2_000);
    let core = cluster.nodes[restarted].core.as_ref().unwrap();
    assert_eq!(core.view, 0);
    assert!(core.rnd.in_set_a(core.my_index().unwrap()));
    assert!(
        matches!(core.exec.get(&old_hash), Some(ExecState::Valid { .. })),
        "restored voter executed the delayed proposal"
    );
    assert!(
        core.mine.prepare.is_none(),
        "restored timeout fence forbids its Prepare"
    );

    cluster.hook = Box::new(|_, _, _| false);
    for (peer, event) in std::mem::take(&mut cluster.held) {
        cluster.inject(cluster.now, peer, event);
    }
    finish(
        &mut cluster,
        &trace,
        &[0, 1, 2, 3],
        "SUMERAGI_LEAN_TRACE_OUT",
    );
}

fn silent_leader_trace() {
    let (mut cluster, trace) = traced_cluster();
    let silent = usize::try_from(cluster.nodes[0].core.as_ref().unwrap().rnd.leader()).unwrap();
    let silent_key = cluster.nodes[silent].key.clone();
    let live: Vec<_> = (0..4).filter(|&p| p != silent).collect();
    writeln!(trace.borrow_mut().rows, "silent {silent}").unwrap();
    cluster.crash(silent);
    // Suppress even startup packets already in transit when the leader stopped.
    let key = silent_key.clone();
    cluster.hook =
        Box::new(move |_, _, event| matches!(event, Event::Message {from, ..} if *from == key));
    finish(&mut cluster, &trace, &live, "SUMERAGI_LEAN_SILENT_OUT");
    assert!(cluster.nodes[silent].core.is_none() && cluster.nodes[silent].store.is_empty());
    assert!(trace.borrow().log.signatures_by(&silent_key).is_empty());
}

fn finish(cluster: &mut Cluster, trace: &RefCell<Trace>, live: &[usize], destination: &str) {
    while cluster.now < DEADLINE && cluster.min_height(live) == 0 {
        cluster.run_until((cluster.now + 25).min(DEADLINE));
    }
    assert_eq!(cluster.commit_views.get(&HEIGHT), Some(&1));
    assert!(live.iter().all(|&p| {
        let node = &cluster.nodes[p];
        node.halted.is_none()
            && node
                .store
                .first()
                .is_some_and(|(_, qc)| qc.height == HEIGHT && qc.view == 1)
    }));
    let mut trace = trace.borrow_mut();
    trace.check_signatures();
    writeln!(trace.rows, "deadline {DEADLINE}").unwrap();
    if let Some(path) = std::env::var_os(destination) {
        std::fs::write(path, trace.rows.as_bytes()).expect("write Lean conformance input");
    }
}

#[test]
fn core_trace_conforms_to_sumeragi_model() {
    restart_trace();
    silent_leader_trace();
}
