//! Per-event safety traces of stock `Core`s for the Makoto `round_core` reducer.
//!
//! Runs simulator scenarios with every honest replica of instance 0 behind a recording host
//! that wraps the unmodified fake driver. For every `Core::handle` (and every start and crash)
//! it writes one line: the event, the core's safety state before and after (height, view,
//! lock, highest TC), and the safety outputs in order (persisted records with the SHA-256 of
//! their exact file bytes, own votes, own timeouts, announced certificates).
//!
//! Line format (`|`-separated fields, space-separated tokens):
//! - `T <scenario> <seed> <n> <machine>`: a new trace.
//! - `S <now> | <restored record or -> | <state after> | <outputs> | <signatures>`: a (re)start.
//! - `X <now>`: a crash.
//! - `E <now> | <event> | <state before> | <state after> | <outputs> | <signatures>`.
//!
//! Signatures are logged by a wrapper around each configured signer, so own votes that are
//! pooled locally rather than sent are seen too: `prepare|commit <h> <view:block:result>`,
//! `timeout <h> <view> <hq or ->`, `proposal <h> <view> <block>`, `echo`.
//!
//! An event that carries certificates ends with `ok`, `bad` or `?`: whether they verify under
//! the committee of their height (`?`: that configuration is not known to this replica yet).
//! A state is `<height> <view> <lock> <tc> <stage> <abstaining> <awaiting>`; a value is
//! `<view>:<block hash>:<result>` and a TC `<view>/<value or ->`. Hashes are full hex.
//!
//! Run with `cargo run -p iroha_sumeragi --features sim --example makoto_round_core_traces -- <out-dir> [seeds] [first-seed]`.

use std::{cell::RefCell, collections::BTreeMap, fmt::Write as _, fs, path::PathBuf, sync::Arc};

use iroha_sumeragi::{
    Core,
    api::{Action, Event, ExecOutcome, Init},
    crypto::{Signer, SigningError, Verifier},
    message::{Qc, TimeoutCert, TrafficClass, VoteKind, WireMessage},
    preimage::{KIND_COMMIT, KIND_ECHO, KIND_PREPARE, KIND_PROPOSAL, KIND_TIMEOUT},
    safety::{RecordState, SafetyRecord, read_record},
    sim::{
        self, Scenario,
        crypto::{SimCrypto, parse_preimage},
        host::{Backlog, Done, Host, Op, Start, fake_host},
        scenarios,
    },
    types::{AppliedConfig, Hash32, HeightConfig, Millis, PublicKey, Signature},
};
use sha2::{Digest, Sha256};

/// Which replicas are recorded, the lines written so far and the signatures not yet listed.
#[derive(Default)]
struct Sink {
    traced: Vec<usize>,
    lines: Vec<Vec<String>>,
    signed: Vec<Vec<String>>,
}

thread_local! {
    static SINK: RefCell<Sink> = RefCell::new(Sink::default());
}

fn emit(machine: usize, line: String) {
    SINK.with(|sink| {
        let mut sink = sink.borrow_mut();
        if let Some(slot) = sink.traced.iter().position(|m| *m == machine) {
            sink.lines[slot].push(line);
        }
    });
}

fn signed(machine: usize, what: String) {
    SINK.with(|sink| {
        let mut sink = sink.borrow_mut();
        if let Some(slot) = sink.traced.iter().position(|m| *m == machine) {
            sink.signed[slot].push(what);
        }
    });
}

fn take_signed(machine: usize) -> String {
    SINK.with(|sink| {
        let mut sink = sink.borrow_mut();
        sink.traced
            .iter()
            .position(|m| *m == machine)
            .map(|slot| std::mem::take(&mut sink.signed[slot]).join(" ; "))
            .unwrap_or_default()
    })
}

/// What a consensus signing preimage signs.
fn signing(preimage: &[u8]) -> String {
    let Some(slot) = parse_preimage(preimage) else {
        return "other".to_owned();
    };
    // TAG_SIG, kind, instance, epoch (8 + 32), height, view.
    let tail = preimage
        .get(b"sumeragi/sig".len() + 1 + 32 + 40 + 16..)
        .unwrap_or(&[]);
    let hash = |range: std::ops::Range<usize>| {
        tail.get(range)
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .map_or_else(|| "?".to_owned(), |b| h(&Hash32(b)))
    };
    match slot.kind {
        KIND_PREPARE | KIND_COMMIT => format!(
            "{} {} {}:{}:{}",
            if slot.kind == KIND_PREPARE {
                "prepare"
            } else {
                "commit"
            },
            slot.height,
            slot.view,
            hash(0..32),
            hash(32..64),
        ),
        KIND_TIMEOUT => {
            let hq = match tail.split_first() {
                Some((1, rest)) => rest
                    .get(..8)
                    .and_then(|b| <[u8; 8]>::try_from(b).ok())
                    .map_or_else(|| "?".to_owned(), |b| u64::from_be_bytes(b).to_string()),
                _ => "-".to_owned(),
            };
            format!("timeout {} {} {hq}", slot.height, slot.view)
        }
        KIND_PROPOSAL => format!("proposal {} {} {}", slot.height, slot.view, hash(0..32)),
        KIND_ECHO => "echo".to_owned(),
        _ => "other".to_owned(),
    }
}

/// A configured signer whose every signature is logged for its machine.
struct RecordingSigner {
    inner: Arc<dyn Signer>,
    machine: usize,
}

impl Signer for RecordingSigner {
    fn public_key(&self) -> &PublicKey {
        self.inner.public_key()
    }
    fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
        let signature = self.inner.sign(preimage);
        if signature.is_ok() {
            signed(self.machine, signing(preimage));
        }
        signature
    }
}

fn traced(machine: usize) -> bool {
    SINK.with(|sink| sink.borrow().traced.contains(&machine))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn h(hash: &Hash32) -> String {
    hex(hash.as_bytes())
}

fn value(view: u64, block: &Hash32, result: &Hash32) -> String {
    format!("{view}:{}:{}", h(block), h(result))
}

fn qc_value(qc: Option<&Qc>) -> String {
    qc.map_or_else(
        || "-".to_owned(),
        |qc| value(qc.view, &qc.block_hash, &qc.result),
    )
}

fn kind(kind: VoteKind) -> &'static str {
    match kind {
        VoteKind::Prepare => "prepare",
        VoteKind::Commit => "commit",
    }
}

fn tc(tc: Option<&TimeoutCert>) -> String {
    tc.map_or_else(
        || "-".to_owned(),
        |tc| format!("{}/{}", tc.view, qc_value(tc.high_pqc.as_ref())),
    )
}

fn state(core: Option<&Core>) -> String {
    let Some(core) = core else {
        return "-".to_owned();
    };
    let status = core.status();
    format!(
        "{} {} {} {} {} {} {}",
        status.height,
        status.view,
        qc_value(core.lock()),
        tc(core.highest_tc()),
        status.stage,
        u8::from(status.abstaining),
        u8::from(status.awaiting),
    )
}

fn record(crypto: &SimCrypto, record: &SafetyRecord) -> String {
    let bytes = record.encode(crypto).unwrap_or_default();
    let prepare = record.prepare.as_ref().map_or_else(
        || "-".to_owned(),
        |vote| value(vote.view, &vote.block_hash, &vote.result),
    );
    let timeout = record.timeout.as_ref().map_or_else(
        || "-".to_owned(),
        |timeout| format!("{}/{}", timeout.view, qc_value(timeout.high_pqc.as_ref())),
    );
    let proposal = record.proposal.as_ref().map_or_else(
        || "-".to_owned(),
        |p| format!("{}:{}", p.view, h(&p.block_hash)),
    );
    format!(
        "{} {} {} {} {} {} {} {} {}",
        record.height,
        prepare,
        u8::from(record.prepare_signature.is_some()),
        timeout,
        qc_value(record.lock.as_ref()),
        tc(record.high_tc.as_ref()),
        proposal,
        record.parent_commit_qc.as_ref().map_or(0, |qc| qc.height),
        hex(&Sha256::digest(&bytes)),
    )
}

fn message(crypto: &SimCrypto, msg: &WireMessage) -> String {
    match msg {
        WireMessage::Proposal(p) => {
            let p = &p.proposal;
            format!(
                "prop {} {} {} {}",
                p.height,
                p.view,
                h(&p.block_hash(crypto)),
                tc(p.justify.as_ref()),
            )
        }
        WireMessage::Vote(v) => format!(
            "vote {} {} {} {} {}",
            kind(v.kind),
            v.height,
            value(v.view, &v.block_hash, &v.result),
            v.signer,
            hex(&v.sig.as_bytes()[..8]),
        ),
        WireMessage::Qc(q) => format!(
            "qc {} {} {}",
            kind(q.kind),
            q.height,
            value(q.view, &q.block_hash, &q.result)
        ),
        WireMessage::Timeout(t) => format!(
            "tmo {} {} {} {} {}",
            t.height,
            t.view,
            qc_value(t.high_pqc.as_ref()),
            t.signer,
            hex(&t.sig.as_bytes()[..8]),
        ),
        WireMessage::Tc(t) => format!("tc {} {}", t.height, tc(Some(t))),
        WireMessage::Status(s) => format!(
            "status {} {} {} {}",
            s.height,
            s.view,
            qc_value(s.high_pqc.as_ref()),
            tc(s.high_tc.as_ref()),
        ),
        WireMessage::SyncResponse(s) => format!("sync {}", s.blocks.len()),
        WireMessage::SyncRequest(_) => "syncreq".to_owned(),
        WireMessage::PayloadRequest(_) => "payloadreq".to_owned(),
        WireMessage::PayloadManifest(_) => "manifest".to_owned(),
        WireMessage::ApplicationControl(_) => "control".to_owned(),
        WireMessage::PayloadChunk(_) => "chunk".to_owned(),
    }
}

fn event(crypto: &SimCrypto, event: &Event) -> String {
    match event {
        Event::Tick => "tick".to_owned(),
        Event::Message { msg, .. } => message(crypto, msg),
        Event::Executed {
            block_hash,
            outcome,
            ..
        } => match outcome {
            ExecOutcome::Valid { result, .. } => format!("exec {} {}", h(block_hash), h(result)),
            ExecOutcome::Invalid => format!("exec {} invalid", h(block_hash)),
            ExecOutcome::Failed(_) => format!("exec {} failed", h(block_hash)),
            ExecOutcome::Cancelled => format!("exec {} cancelled", h(block_hash)),
        },
        Event::BlockApplied { height, .. } => format!("applied {height}"),
        Event::BodyAvailable { block } => format!("body {}", h(&block.hash(crypto))),
        Event::PayloadBuilt { .. } => "built".to_owned(),
        Event::PayloadAuthored { .. } => "authored".to_owned(),
        Event::ProposalAdmissionRecovered { .. } => "recovered".to_owned(),
        Event::SigningFailed { .. } => "signfailed".to_owned(),
        Event::ControlWitnessBuilt { .. } => "witness".to_owned(),
        Event::ApplicationControlBuilt { .. } => "appcontrol".to_owned(),
        Event::PayloadReady { .. } => "ready".to_owned(),
        Event::ManifestRejected { .. } => "rejected".to_owned(),
        Event::PublicationRecoveryRequired { .. } => "recovery".to_owned(),
        Event::ApplyDiverged { .. } => "diverged".to_owned(),
    }
}

fn outputs(crypto: &SimCrypto, actions: &[Action]) -> String {
    let mut out = Vec::new();
    for action in actions {
        let msg = match action {
            Action::PersistSafety(r) => {
                out.push(format!("persist {}", record(crypto, r)));
                continue;
            }
            Action::Send { msg, .. } | Action::Broadcast { msg, .. } => msg,
            Action::CommitBlock { block, commit_qc } => {
                out.push(format!(
                    "commit {} {}",
                    commit_qc.height,
                    h(&block.hash(crypto))
                ));
                continue;
            }
            Action::Execute { block, .. } => {
                out.push(format!("execute {}", h(&block.hash(crypto))));
                continue;
            }
            _ => continue,
        };
        match msg {
            WireMessage::Vote(_)
            | WireMessage::Timeout(_)
            | WireMessage::Qc(_)
            | WireMessage::Tc(_)
            | WireMessage::Proposal(_) => out.push(format!("o{}", message(crypto, msg))),
            _ => {}
        }
    }
    out.join(" ; ")
}

/// The record restored for the signing key at `Init`, if any.
fn restored(crypto: &SimCrypto, init: &Init, key: Option<&PublicKey>) -> String {
    let Some(key) = key else {
        return "-".to_owned();
    };
    init.records
        .iter()
        .find(|(k, _, retired)| k == key && !retired)
        .and_then(|(k, state, _)| match state {
            RecordState::Present(_) => read_record(crypto, &init.instance, k, state).ok().flatten(),
            RecordState::Absent => None,
        })
        .map_or_else(|| "-".to_owned(), |r| record(crypto, &r))
}

/// The unmodified fake driver with a recorder around `Core::handle`.
struct TraceHost {
    inner: Box<dyn Host>,
    machine: usize,
    crypto: SimCrypto,
    instance: Hash32,
    configs: BTreeMap<u64, HeightConfig>,
}

impl TraceHost {
    /// Whether the certificates an event carries verify under their height's committee.
    fn verdict(&self, event: &Event) -> &'static str {
        let Event::Message { msg, .. } = event else {
            return "";
        };
        let check = |height: u64, ok: &dyn Fn(&Verifier<'_>) -> bool| {
            self.configs.get(&height).map_or("?", |config| {
                let verifier = Verifier::new(
                    &self.crypto,
                    &self.instance,
                    &config.epoch.id,
                    &config.committee,
                );
                if ok(&verifier) { "ok" } else { "bad" }
            })
        };
        match msg {
            WireMessage::Qc(qc) => check(qc.height, &|v| v.verify_qc(qc).is_ok()),
            WireMessage::Tc(tc) => check(tc.height, &|v| v.verify_tc(tc).is_ok()),
            WireMessage::Timeout(t) => check(t.height, &|v| v.verify_timeout(t).is_ok()),
            WireMessage::Proposal(p) => match &p.proposal.justify {
                Some(tc) => check(tc.height, &|v| v.verify_tc(tc).is_ok()),
                None => "",
            },
            WireMessage::Status(s) => check(s.height, &|v| {
                s.high_pqc.as_ref().is_none_or(|qc| v.verify_qc(qc).is_ok())
                    && s.high_tc.as_ref().is_none_or(|tc| v.verify_tc(tc).is_ok())
            }),
            _ => "",
        }
    }

    fn learn(&mut self, height: u64, config: &AppliedConfig) {
        match config {
            AppliedConfig::Continuation { after_next } => {
                if let Some(c) = after_next.ready() {
                    self.configs.insert(height + 2, c.clone());
                }
            }
            AppliedConfig::Boundary { next, after_next } => {
                self.configs.insert(height + 1, next.clone());
                self.configs.insert(height + 2, after_next.clone());
            }
        }
    }
}

fn trace_host(machine: usize, instance: usize) -> Box<dyn Host> {
    let inner = fake_host(machine, instance);
    if instance != 0 || !traced(machine) {
        return inner;
    }
    Box::new(TraceHost {
        inner,
        machine,
        crypto: SimCrypto::new(),
        instance: Hash32::ZERO,
        configs: BTreeMap::new(),
    })
}

impl Host for TraceHost {
    fn start(&mut self, mut start: Start) -> Result<Vec<Action>, Box<dyn std::error::Error>> {
        let now = start.now;
        start.signers = std::mem::take(&mut start.signers)
            .into_iter()
            .map(|inner| {
                let signer: Arc<dyn Signer> = Arc::new(RecordingSigner {
                    inner,
                    machine: self.machine,
                });
                signer
            })
            .collect();
        let key = start.signers.first().map(|s| s.public_key().clone());
        let restored = restored(&self.crypto, &start.init, key.as_ref());
        self.instance = start.init.instance;
        for (height, slot) in &start.init.configs {
            if let Some(config) = slot.ready() {
                self.configs.insert(*height, config.clone());
            }
        }
        let actions = self.inner.start(start)?;
        emit(
            self.machine,
            format!(
                "S {now} | {restored} | {} | {} | {}",
                state(self.inner.core()),
                outputs(&self.crypto, &actions),
                take_signed(self.machine),
            ),
        );
        Ok(actions)
    }
    fn crash(&mut self) {
        emit(self.machine, "X".to_owned());
        self.inner.crash();
    }
    fn running(&self) -> bool {
        self.inner.running()
    }
    fn receive(&mut self, from: PublicKey, msg: WireMessage, class: TrafficClass) {
        self.inner.receive(from, msg, class);
    }
    fn deliver(&mut self, event: Event) {
        self.inner.deliver(event);
    }
    fn has_input(&self) -> bool {
        self.inner.has_input()
    }
    fn next_input(&mut self, now: Millis) -> Option<Event> {
        self.inner.next_input(now)
    }
    fn handle(&mut self, now: Millis, event: Event) -> Vec<Action> {
        if let Event::BlockApplied { height, config, .. } = &event {
            self.learn(*height, config);
        }
        let what = format!(
            "{} {}",
            self::event(&self.crypto, &event),
            self.verdict(&event)
        );
        let what = what.trim_end();
        let before = state(self.inner.core());
        let actions = self.inner.handle(now, event);
        let after = state(self.inner.core());
        emit(
            self.machine,
            format!(
                "E {now} | {what} | {before} | {after} | {} | {}",
                outputs(&self.crypto, &actions),
                take_signed(self.machine),
            ),
        );
        actions
    }
    fn next_wakeup(&self) -> Millis {
        self.inner.next_wakeup()
    }
    fn persisting(&mut self, write: u64) {
        self.inner.persisting(write);
    }
    fn gate(&mut self, effect: Action) -> Option<Action> {
        self.inner.gate(effect)
    }
    fn durable(&mut self, write: u64) -> Vec<Action> {
        self.inner.durable(write)
    }
    fn core(&self) -> Option<&Core> {
        self.inner.core()
    }
    fn held(&self) -> Vec<Action> {
        self.inner.held()
    }
    fn ingress_drops(&self) -> u64 {
        self.inner.ingress_drops()
    }
    fn owns_io(&self) -> bool {
        self.inner.owns_io()
    }
    fn poll(&mut self, now: Millis) -> Vec<Op> {
        self.inner.poll(now)
    }
    fn complete(&mut self, now: Millis, done: Done) {
        self.inner.complete(now, done);
    }
    fn backlog(&self) -> Option<Backlog> {
        self.inner.backlog()
    }
}

/// The scenarios: happy paths and seeded schedules at n = 4/7/10/31, an idle chain, and the
/// fault scenarios that reach the reducer's refusal paths.
fn runs(seed: u64) -> Vec<Scenario> {
    let mut out = Vec::new();
    for n in [4, 7, 10, 31] {
        let mut sc = scenarios::smoke(seed, n);
        sc.name = format!("smoke{n}");
        sc.duration = if n >= 20 { 8_000 } else { 20_000 };
        out.push(sc);
        let mut sc = Scenario::base(&format!("lossy{n}"), seed, n);
        sc.net.loss_ppm = 100_000;
        sc.net.dup_ppm = 50_000;
        sc.net.reorder_ppm = 200_000;
        sc.net.reorder_extra = 200;
        sc.heal_at = 10_000;
        sc.duration = if n >= 20 { 12_000 } else { 25_000 };
        sc.checks.perf = sim::scenario::Perf::None;
        sc.checks.progress = 0;
        out.push(sc);
    }
    out.push(scenarios::f22_intervals(seed, 20));
    for build in [
        scenarios::f05,
        scenarios::f07,
        scenarios::f13,
        scenarios::f18,
        scenarios::f32,
        scenarios::f33,
    ] {
        let mut sc = build(seed);
        // Shorter runs, but never shorter than the post-heal window the progress check needs.
        sc.duration = sc.duration.min(sc.heal_at.max(10_000) + 20_000);
        out.push(sc);
    }
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("output directory"));
    let seeds: u64 = args.next().map_or(1, |s| s.parse().expect("seed count"));
    let first: u64 = args.next().map_or(1, |s| s.parse().expect("first seed"));
    fs::create_dir_all(&dir).expect("create output directory");
    for seed in first..first + seeds {
        for mut sc in runs(seed) {
            let honest: Vec<usize> = (0..sc.n).filter(|m| !sc.is_byz(*m)).collect();
            SINK.with(|sink| {
                let mut sink = sink.borrow_mut();
                sink.lines = vec![Vec::new(); honest.len()];
                sink.signed = vec![Vec::new(); honest.len()];
                sink.traced.clone_from(&honest);
            });
            sc.host = trace_host;
            let (name, n) = (sc.name.clone(), sc.n);
            let verdict = match sim::run(sc) {
                Ok(_) => "ok".to_owned(),
                Err(report) => {
                    eprintln!("{report}");
                    format!("violation {}", report.lines().next().unwrap_or(""))
                }
            };
            let lines = SINK.with(|sink| std::mem::take(&mut sink.borrow_mut().lines));
            let mut events = 0;
            for (machine, lines) in honest.iter().zip(lines) {
                events += lines.len();
                let mut text = format!("T {name} {seed} {n} {machine}\n");
                for line in lines {
                    text.push_str(&line);
                    text.push('\n');
                }
                let path = dir.join(format!("{name}-{seed}-{machine}.trace"));
                fs::write(path, text).expect("write trace");
            }
            println!("{name} seed {seed} n {n}: {events} events, {verdict}");
        }
    }
}
