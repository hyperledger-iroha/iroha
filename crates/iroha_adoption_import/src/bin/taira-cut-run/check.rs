//! `check`: prove that this seat equals the signed choices, and execute A+1 without a vote.
//!
//! It uses no key: the key in SEAT_CONFIG is replaced by a public placeholder. Its output is the
//! same on every honest seat and in every run, so the four operators compare it line by line.
//! That needs two inputs that the seats share. Honest seats can hold different valid proof files
//! of A, and A+1 names the certificate in it. So all four run this step with **the same** proof
//! file. They compare `proof_a` first. If it differs, a difference of `trial` says nothing about
//! the State. The other input is the planned time of the vote.
//!
//! The real A+1 is made hours after A, and work that falls due during the stop runs in it for the
//! first time. After A+1 there is no way back. So the trial runs for three times: the earliest
//! that the block rule allows, the planned one, and the last one before a transaction expires.
//! A+1 can get every time between them, so three of them are samples and no proof.
//!
//! The four seats start this step one after another: each writes its complete State as text once,
//! and needs memory for up to three such texts beside the State. Then each waits for Return. The
//! time that an execution takes counts only if the trials of all four run at the same moment,
//! because in `vote` they execute on one host at once.
//!
//! After the order the four can replace their choices, for example to repair this program. If
//! A+1 is final by then, there is nothing left to try: this step executes that block again and
//! requires the certified result and State. If this seat is locked on a block that is not final,
//! or voted for one, that block is executed too. `vote` does the same before it reads the key.

use super::{
    Path, Result,
    again::Final,
    digest,
    due::{self, Due},
    engine,
    finish::{snapshot_signatures, verify_signatures},
    fits, guard, leftovers,
    limits::{RecordPlaces, context_limit, old_archive_name},
    locked,
    pair::{Pair, made},
    proof, proof_file, raw, sha256,
    signed::{self, Signed},
    source::{
        HISTORY, Places, Source, archived_inputs, node_directory, pair_folder, run_folder, settings,
    },
    store_copy::{old_copies, require_lasting},
    vote,
};
use crate::migration::convert;
use iroha_adoption_import::taira_cut::{SourceCut, transactions::Checked};
use iroha_core::{kura::taira_append::check_archived_contexts, state::AllocationBudget};
use iroha_data_model::{
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
    transaction::SignedTransaction,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{
    fmt::Write as _,
    io::Write as _,
    time::{Duration, Instant},
};

/// What a finished `check` leaves in RUN. `vote` reads it before the order.
const PLAN: &str = "cut-run-check";
const PLAN_HEADER: &str = "taira-cut-check-v1";
const PLAN_LIMIT: usize = 1024;
/// What helps if a transaction has ended.
const LIVING: &str = "If a transaction has ended, the four validators sign new choices. They need a \
    living transaction for every new block that is not final on all four seats, also if this seat \
    has voted for a block with the old one already";
/// How far `vote` may start from VOTE_TIME without a warning.
const NEAR_MS: u64 = 60 * 60 * 1000;

pub(super) fn run(
    places: &Places<'_>,
    snapshot: &Path,
    signatures: &Path,
    proof_of_a: &Path,
    planned: &str,
) -> Result<()> {
    let planned = due::utc(planned)
        .ok_or("VOTE_TIME must be a time in UTC of the form 2026-12-28T06:30:00Z")?;
    node_directory(places.node, places.archive)?;
    leftovers::refuse_old_archive(
        places.store,
        old_archive_name(places.config)?.as_deref(),
        "Move the folder out of STORE and keep it, then start `check` again. If the seats return \
         to the old release, put it back first",
    )?;
    let local = PrivateDirectory::open(places.local)
        .map_err(|error| format!("cannot open LOCAL as a private folder: {error}"))?;
    let signed = Signed::open(&local, places.archive, signed::own_program()?)?;
    for line in signed.lines() {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    let cut = &signed.choices().source;
    let live = RecordPlaces::read(places.config)?;
    let run = run_folder(
        places,
        &live,
        &[("SNAPSHOT_DIR", snapshot), ("SIGNATURES", signatures)],
    )?;
    require_lasting("RUN", places.run)?;
    let pair = pair_folder(&live, &run, &signed)?;
    let done = Final::read(places.run, &pair)?;
    // Listed before this step makes its own copy.
    let old = done.copies().to_vec();
    let ordered = done.count() > 0 || guard::ordered_in(&run, cut.height);
    if let Some(warning) = alive(signed.checked(), done.count(), ordered, signed::now_ms()?)? {
        diagnostic!("{warning}");
    }
    let proof_of_a = shared_proof(proof_of_a, cut.height)?;
    old_records(places, cut)?;
    writeln!(
        std::io::stdout().lock(),
        "The old records of this seat are complete up to the last old block."
    )?;
    let history = places.archive.join(HISTORY);
    // The walk through the archive, the conversion and the comparison of A and value 2.
    let converted = convert::reproduce(
        &convert::Seat {
            archive: &history,
            height: cut.height,
            block: cut.block,
            result: cut.result,
            snapshot,
            local: places.local,
            release: &places.local.join("release.norito"),
        },
        signed.signed_choices(),
    )?;
    let mut source = Source::open(places, &signed, converted.bytes())?;
    writeln!(
        std::io::stdout().lock(),
        "State, settings and lanes of this seat equal the signed choices."
    )?;
    // STORE is locked here, so none of them belongs to a program that still runs. The names differ
    // between the seats.
    for line in old_copies(old, cut.height, |height| {
        pair.read(height).is_ok_and(|proof| proof.is_some())
    }) {
        diagnostic!("{line}.");
    }
    let takes = fits::ask(places, &live.records, &source.store, |seat| {
        fits::size(&source, converted.bytes(), ordered, seat)
    });
    drop(converted);
    let takes = also(takes, || {
        verify_signatures(
            &snapshot_signatures(signatures)?,
            &signed,
            &source.archived()?,
        )
    });
    fits::only_before(ordered, takes)?;
    if done.count() > 0 {
        done.execute(&mut source, &pair)?;
        locked::look_here(&mut source, &live, signed.allowed())?;
        for line in final_lines(&pair, signed.sha256())? {
            writeln!(std::io::stdout().lock(), "{line}")?;
        }
        return Ok(());
    }
    let last = source.archived()?;
    let archived = u64::try_from(last.header().creation_time().as_millis())?;
    let next = last.height().checked_add(1).ok_or("no block follows A")?;
    let transactions = signed.transactions()?;
    let admitted = engine::admit(&source, transactions.clone(), 0);
    let mut state = AtA {
        source: &mut source,
        proof_of_a: &proof_of_a,
        archived,
        next,
    };
    // A refusal of the queue is one of these trials: the look at the locks follows it too.
    let tried = fits::only_before(ordered, admitted).and_then(|()| {
        // Without a terminal nobody can answer, and the trials begin at once.
        vote::typed(&format!("\n{}.\n", due::TOGETHER))?;
        trials(
            &mut state,
            &transactions,
            signed.checked(),
            planned,
            room(ordered),
        )
    });
    // The trials come first: the executor may still hold such a block for a moment.
    let (proof_a, lines) = also(tried, || {
        locked::look_here(&mut source, &live, signed.allowed())
    })?;
    writeln!(std::io::stdout().lock(), "proof_a={}", hex::encode(proof_a))?;
    for line in lines.lines() {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    let trial = sha256(lines.as_bytes());
    run.write_atomic(
        PLAN,
        plan(signed.sha256(), planned, trial).as_bytes(),
        PublishMode::Replace,
    )
    .map_err(|error| format!("cannot write {PLAN} in RUN: {error}"))?;
    writeln!(
        std::io::stdout().lock(),
        "{}",
        ready(signed.sha256(), proof_a, &lines)
    )?;
    Ok(())
}

/// Ask the second question whatever the first one gave.
///
/// The look at the locks and votes of this seat also follows refused trials, for example with an
/// ended transaction: the four need its lines before they sign new choices. And an operator who
/// must cure two things reads both at once.
///
/// # Errors
/// The first refusal, the second one, or both in one text.
pub(super) fn also<T>(first: Result<T>, second: impl FnOnce() -> Result<()>) -> Result<T> {
    match (first, second()) {
        (Ok(first), Ok(())) => Ok(first),
        (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
        (Err(first), Err(second)) => Err(format!("{first}. Also: {second}").into()),
    }
}

/// Whether the transactions still live long enough. `done` new blocks are final here.
///
/// Before the order `vote` asks this of every start. After it, `vote` asks it only of new choices,
/// and this step cannot tell whether these are new for the seat. So it only warns then.
pub(super) fn alive(
    checked: &[Checked; 2],
    done: usize,
    ordered: bool,
    now_ms: u64,
) -> Result<Option<String>> {
    match signed::require_lifetime(checked, done, now_ms) {
        Ok(()) => Ok(None),
        Err(error) if ordered => Ok(Some(format!(
            "WARNING: {error}. The order was given, so `check` goes on. `vote` starts all the same \
             if this seat already took part under exactly these choices. For new ones it refuses"
        ))),
        Err(error) => Err(error),
    }
}

/// What must be left between VOTE_TIME and the end of a transaction. After the order there is no
/// better time to wait for.
pub(super) const fn room(ordered: bool) -> u64 {
    if ordered { 1 } else { signed::LIFETIME_LEFT_MS }
}

/// What the four operators compare if new blocks are final already.
fn final_lines(pair: &Pair, choices: [u8; 32]) -> Result<Vec<String>> {
    let mut lines = vec![
        "New blocks are final. This program executed them again and got their certified results \
         and States:"
            .to_owned(),
    ];
    let mut count = 0;
    for height in pair.heights() {
        let Some(proof) = pair.read(height)? else {
            break;
        };
        count += 1;
        let made = made(&proof)?;
        lines.push(format!(
            "A+{count} height={} block={} result={}",
            made.height,
            hex::encode(made.block),
            hex::encode(made.result)
        ));
        lines.extend(pair.old_transaction(&proof)?);
    }
    if count == 1 {
        lines.push(
            "A+2 is NOT tried here: no execution above A is possible without a vote.".to_owned(),
        );
    }
    lines.push(format!(
        "ready choices={} final={count}",
        hex::encode(choices)
    ));
    Ok(lines)
}

fn plan(choices: [u8; 32], planned: u64, trial: [u8; 32]) -> String {
    format!(
        "{PLAN_HEADER}\nchoices {}\nvote-time {}\ntrial {}\n",
        hex::encode(choices),
        due::utc_text(planned),
        hex::encode(trial)
    )
}

/// What `vote` shows before the order about the last `check` with the same RUN.
///
/// It only warns. `vote` does not need the trial, and the file proves nothing about it.
pub(super) fn planned(run: &PrivateDirectory, choices: [u8; 32], now: u64) -> Vec<String> {
    let advice = "Work that falls due at another time can change the State after A+1 or the time \
                  that it takes. Run `check` on all four seats with the time at which `vote` starts";
    let found = run
        .read_optional(PLAN, PLAN_LIMIT)
        .ok()
        .flatten()
        .and_then(|bytes| {
            let text = std::str::from_utf8(&bytes).ok()?;
            let mut lines = text.lines().skip(2);
            let time = due::utc(lines.next()?.strip_prefix("vote-time ")?)?;
            let trial = digest(lines.next()?.strip_prefix("trial ")?).ok()?;
            (plan(choices, time, trial) == text).then_some((time, trial))
        });
    let Some((time, trial)) = found else {
        return vec![format!(
            "WARNING: RUN holds no result of `check` for these signed choices. {advice}"
        )];
    };
    let mut lines = vec![format!(
        "`check` ended well with this RUN for VOTE_TIME {}, trial={}",
        due::utc_text(time),
        hex::encode(trial)
    )];
    if now.abs_diff(time) > NEAR_MS {
        lines.push(format!(
            "WARNING: it is {} now, more than one hour from VOTE_TIME. {advice}",
            due::utc_text(now)
        ));
    }
    lines
}

/// The proof file of A that all four seats use. The trial verifies its certificate.
pub(super) fn shared_proof(path: &Path, height: u64) -> Result<SumeragiFinalityProof> {
    proof_file(path, height).map_err(|error| {
        format!(
            "PROOF_OF_A is not a proof file of the last old block {height}: {error}. All four \
             seats need the same file"
        )
        .into()
    })
}

/// The last line. `proof_a` stands before `trial`, because it must be equal first. It is not
/// part of the digest `trial`.
pub(super) fn ready(choices: [u8; 32], proof_a: [u8; 32], lines: &str) -> String {
    format!(
        "ready choices={} proof_a={} trial={}",
        hex::encode(choices),
        hex::encode(proof_a),
        hex::encode(sha256(lines.as_bytes()))
    )
}

/// Require the context record of every old block in the seat's own store.
///
/// A restore after the cut reads them all. A missing one would show only after the last
/// signature, when there is no way back.
fn old_records(places: &Places<'_>, cut: &SourceCut) -> Result<()> {
    let maximum = context_limit(places.config, places.store)?;
    let settings = settings(places.config, places.node)?;
    let budget = AllocationBudget::new(settings.pipeline.ivm_execution_max_bytes);
    let archive = PrivateDirectory::open(places.archive)
        .map_err(|error| format!("cannot open ARCHIVE: {error}"))?;
    let origin = TairaOriginV1::authenticate(&proof(&places.archive.join(HISTORY), 1)?)?;
    let inputs = archived_inputs(cut, origin.authority(), &archive);
    check_archived_contexts(places.store, &inputs, maximum, &budget).map_err(|error| {
        format!(
            "the old records of this seat are not usable: {error}. No vote was cast. This seat \
             could not start after the cut, so do not go on. Compare the folder \
             `native-contexts` in STORE with the other seats"
        )
        .into()
    })
}

/// One execution at A+1 without a vote.
#[derive(Clone)]
pub(super) struct Tried {
    /// SHA-256 of the proof file of A.
    pub(super) proof: [u8; 32],
    pub(super) block: [u8; 32],
    pub(super) result: [u8; 32],
    /// Root of the State at A.
    pub(super) before: [u8; 32],
    pub(super) after: [u8; 32],
    /// Index and reason of every transaction that the block would reject.
    pub(super) rejected: Vec<(usize, String)>,
    /// How long this seat executed the block.
    pub(super) execution: Duration,
    /// How long it then made the context record and the FASTPQ source.
    pub(super) recording: Duration,
}

impl Tried {
    /// A seat needs both before it can vote.
    pub(super) const fn took(&self) -> Duration {
        self.execution.saturating_add(self.recording)
    }
}

/// The State at A as the trials use it. A test has none.
pub(super) trait Tries {
    /// Time of A and the shortest time to the next block, both in milliseconds.
    fn clock(&self) -> (u64, u64);
    /// What A+1 does if it has this time.
    fn due(&self, time: u64) -> Result<Due>;
    /// Execute A+1 with these transactions and this time. Nothing stays of it.
    fn execute(&mut self, transactions: Vec<SignedTransaction>, time: u64) -> Result<Tried>;
}

/// The real one.
struct AtA<'a> {
    source: &'a mut Source,
    proof_of_a: &'a SumeragiFinalityProof,
    archived: u64,
    /// Height of A+1.
    next: u64,
}

impl Tries for AtA<'_> {
    fn clock(&self) -> (u64, u64) {
        let parameters = self.source.state.transaction_admission_parameters();
        let cadence = parameters.sumeragi().block_cadence_ms.get();
        (self.archived, cadence)
    }

    fn due(&self, time: u64) -> Result<Due> {
        Due::read(
            self.source.state.view().world(),
            self.archived,
            self.next,
            time,
        )
    }

    fn execute(&mut self, transactions: Vec<SignedTransaction>, time: u64) -> Result<Tried> {
        let start = Instant::now();
        let made = self
            .source
            .prepared
            .trial(self.proof_of_a, transactions, time)?;
        // The trial makes the records too.
        let both = start.elapsed();
        let recording = self.source.prepared.recording_time();
        Ok(Tried {
            execution: both.saturating_sub(recording),
            recording,
            proof: made.proof_sha256,
            block: raw(made.block),
            result: made.result,
            before: made.parent_world_state_root.0,
            after: made.world_state_root.0,
            rejected: made.rejected,
        })
    }
}

/// Two executions at A+1 for each time: with the first transaction, and with both.
///
/// The second shows that the transaction for A+2 executes. It is **not** A+2: no State after
/// A+1 exists without votes. Working choice, owner question 30.
///
/// Returns the SHA-256 of the proof file that all of them used, apart from the lines.
///
/// `room` is the time that must be left after VOTE_TIME, as in [`times`].
pub(super) fn trials(
    state: &mut impl Tries,
    [first, second]: &[SignedTransaction; 2],
    checked: &[Checked; 2],
    planned: u64,
    room: u64,
) -> Result<([u8; 32], String)> {
    let mut text = String::new();
    let mut proof_a = [0; 32];
    let mut roots = Vec::new();
    for (name, time) in times(state.clock(), checked, planned, room)? {
        let due = state.due(time)?;
        let _ = writeln!(
            text,
            "Trial of A+1 at the {name} time, {}",
            due::utc_text(time)
        );
        for line in due.lines() {
            let _ = writeln!(text, "{line}");
        }
        let one = trial(state, vec![first.clone()], time)
            .map_err(|error| format!("at the {name} time of A+1: {error}"))?;
        let both = trial(state, vec![first.clone(), second.clone()], time)
            .map_err(|error| format!("with both transactions, at the {name} time: {error}"))?;
        // Two seats never need the same time, so it is not part of the compared lines.
        let slowest = if one.took() > both.took() {
            &one
        } else {
            &both
        };
        diagnostic!(
            "Before a vote at the {name} time this seat needs {} ms for the execution and {} ms \
             for the context record and the FASTPQ source, together {} ms.",
            slowest.execution.as_millis(),
            slowest.recording.as_millis(),
            slowest.took().as_millis()
        );
        let close = due
            .fast_enough(slowest.took())
            .map_err(|error| format!("at the {name} time: {error}"))?;
        if let Some(warning) = close {
            diagnostic!("{warning}");
        }
        describe(&mut text, "with the first transaction", &one);
        describe(&mut text, "with both transactions, NOT A+2", &both);
        proof_a = one.proof;
        roots.push((name, one.after));
    }
    let _ = writeln!(text, "{}", differences(&roots));
    Ok((proof_a, text))
}

/// Which later times lead to another State than the earliest one.
///
/// A difference is no fault: a block can store its own time. The lines above it say what is due.
pub(super) fn differences(roots: &[(&str, [u8; 32])]) -> String {
    let others: Vec<&str> = roots
        .iter()
        .skip(1)
        .filter(|(_, root)| Some(root) != roots.first().map(|(_, first)| first))
        .map(|(name, _)| *name)
        .collect();
    if others.is_empty() {
        "The time of A+1 changes nothing in the State after it.".to_owned()
    } else {
        format!(
            "The State after A+1 depends on its time. It differs from the earliest one at: {}.",
            others.join(", ")
        )
    }
}

/// The three block times of the trial. They come from A, the signed transactions and VOTE_TIME
/// only, so they are the same on every seat.
///
/// `room` is what must be left between VOTE_TIME and the end of the first transaction that ends,
/// from [`room`]. New choices after the order pass here in every case in which `vote` takes them:
/// both transactions must live, because no new block is final on this seat.
pub(super) fn times(
    (archived, cadence): (u64, u64),
    checked: &[Checked; 2],
    planned: u64,
    room: u64,
) -> Result<[(&'static str, u64); 3]> {
    let [first, second] = checked;
    let earliest = archived
        .checked_add(cadence)
        .ok_or("the time of the last old block is not usable")?
        .max(first.created_ms.saturating_add(1))
        .max(second.created_ms.saturating_add(1));
    let last = first.expires_ms.min(second.expires_ms).saturating_sub(1);
    if earliest > last {
        return Err(format!(
            "a transaction expires before the first possible block time. {LIVING}"
        )
        .into());
    }
    let start = last.saturating_sub(room - 1);
    if !(earliest..=start).contains(&planned) {
        return Err(format!(
            "VOTE_TIME is {}, but `vote` can only start from {} to {}: after the last old block \
             and both transactions, and early enough before one of them expires (six hours \
             before the order). {LIVING}",
            due::utc_text(planned),
            due::utc_text(earliest),
            due::utc_text(start)
        )
        .into());
    }
    Ok([
        ("earliest", earliest),
        ("planned", planned),
        ("last possible", last),
    ])
}

/// One execution whose block the owner and operation 4 can use.
fn trial(state: &mut impl Tries, transactions: Vec<SignedTransaction>, time: u64) -> Result<Tried> {
    let made = state.execute(transactions, time)?;
    if let Some((index, reason)) = made.rejected.first() {
        // The causes can name an account and its balance. The class is enough to act on.
        let class = reason.split(':').next().unwrap_or_default();
        return Err(format!(
            "transaction {} would be rejected in the block: {class}. No vote was cast. The \
             owner checks that the signing account exists and can pay the fee",
            index + 1
        )
        .into());
    }
    if made.after == made.before {
        return Err(format!(
            "the block changes nothing in the State: the root before it is {}, and the root after \
             it is {}. Operation 4 refuses such a State at A+1, and by then there is no way back. \
             No vote was cast. The fee alone must change two balances, so something is wrong",
            hex::encode(made.before),
            hex::encode(made.after)
        )
        .into());
    }
    Ok(made)
}

fn describe(text: &mut String, name: &str, made: &Tried) {
    let _ = writeln!(text, "  {name}");
    for (label, value) in [
        ("    block", made.block),
        ("    result", made.result),
        ("    root before", made.before),
        ("    root after", made.after),
    ] {
        // Writing to a string cannot fail.
        let _ = writeln!(text, "{label:<20}{}", hex::encode(value));
    }
}
