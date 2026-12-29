//! `vote`: this seat's part in making A+1 and A+2.
//!
//! [`run`] does every check that needs no key first. [`enter`] executes what is final already and
//! the blocks that can still bind this seat. Then it takes the key, and `guard.rs` makes sure that
//! this key signs in no second run. [`Round`] is the order of the steps after that. Both are
//! separate from the consensus code so that tests can drive them. The consensus code itself is the
//! node's own, in `engine.rs`.
//!
//! Before the order the four seats start this step one after another, for the same reason as
//! `check`: memory. After it nothing here needs that much, and no seat waits for another one.

use super::{
    Path, Result,
    again::Final,
    board::{Board, Phase, Report},
    check,
    due::utc_text,
    engine::{self, Running},
    finish::{snapshot_signatures, verify_signatures},
    fits,
    guard::{Claim, Guard, Locks},
    limits::RecordPlaces,
    locked,
    network::private_addresses,
    seat::{self, Seat},
    signed::{self, Signed},
    source::{Places, Source, node_directory, pair_folder, run_folder},
    store_copy::require_lasting,
    watch,
};
use iroha_adoption_import::{OLD_SNAPSHOT_LIMIT, taira_cut::RunBlock};
use iroha_core::sumeragi::records::predecessor::Held;
use iroha_fs::PrivateDirectory;
use std::{
    collections::BTreeMap,
    io::{BufRead as _, Read as _, Write as _},
    time::Duration,
};

const CONVERTED: &str = "converted.snapshot";
/// Shorter than the time between the two reads of `submit-first`.
///
/// The driver signs while a turn waits here or for the disk. So the record of a seat can be ahead
/// of its marks for this time and the length of one turn. The next start then finds a record that
/// is newer than the marks, which is right.
const TICK: Duration = Duration::from_millis(500);
const TYPED_LIMIT: u64 = 200;

/// The signing side of this seat: its key and its live records. A test has no key.
pub(super) trait Signer {
    /// 1 to 4, the order of the validators in the signed choices.
    fn number(&self) -> usize;
    /// Take the locks that keep this key from signing in a second process.
    fn locks(&self) -> Result<Locks>;
    /// What the live record holds now, if a completed hand-over for exactly A stands behind it.
    fn held(&self, archived: u64) -> Result<Held>;
    /// Require a completed hand-over for exactly A and nothing but timeouts at A+1.
    fn only_timeouts(&self, archived: u64) -> Result<()>;
}

/// What [`Round`] needs from the running consensus instance.
pub(super) trait Engine {
    /// Height of the last block that is final, stored and executed here.
    fn height(&self) -> Result<u64>;
    /// Seats that are connected, with this one.
    fn connected(&self) -> usize;
    /// Refuse unless the live records still allow a rollback.
    fn only_timeouts(&self) -> Result<()>;
    /// Why the instance stopped, if it did.
    fn halted(&self) -> Option<String>;
    /// Let the marks of this seat follow its live records, and keep that the order was given.
    /// Returns which mark could not be written, if one could not.
    ///
    /// # Errors
    /// The records went back or lost their hand-over: another process writes them now.
    fn remember(&mut self, ordered: bool) -> Result<Option<String>>;
    /// Where the consensus stands, and the last fault, in one line.
    fn status(&self) -> String;
    /// Put the transaction of A+1 (0) or A+2 (1) into the queue of this seat. A transaction
    /// that is there already, or in the chain, is no error.
    fn hand_in(&mut self, position: usize) -> Result<()>;
    /// Check the final block at this height and write its proof into RUN.
    fn keep(&mut self, height: u64) -> Result<RunBlock>;
}

/// Whether the seat may stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Go,
    Finished,
}

/// What a printed line is about. Each kind is printed again only when its own text changes.
#[derive(Clone, Copy)]
enum Line {
    Phase,
    Consensus,
    Deadline,
    Marks,
    HandIn,
    Board,
    Order,
}

/// The order of the steps on one seat.
pub(super) struct Round<'a> {
    board: &'a Board,
    /// 1 to 4.
    seat: usize,
    choices: [u8; 32],
    /// Every earlier link of the chain. An order for one of them counts.
    replaced: &'a [[u8; 32]],
    archived: u64,
    ordered: bool,
    /// BOARD holds the order, as this seat has seen or written it.
    posted: bool,
    /// When the transaction of A+2 ends, in Unix milliseconds.
    expires: u64,
    beat: u64,
    handed_in: [bool; 2],
    kept: [Option<RunBlock>; 2],
    /// The first report in this run in which a seat named another block for a position, in plain
    /// words. One line for each seat and position: a dishonest seat could fill the screen.
    disputes: BTreeMap<(usize, usize), String>,
    said: [String; 7],
}

impl<'a> Round<'a> {
    /// `ordered` says whether this seat knows from an earlier start that the order was given.
    pub(super) fn new(
        board: &'a Board,
        seat: usize,
        (choices, replaced): ([u8; 32], &'a [[u8; 32]]),
        archived: u64,
        ordered: bool,
        expires: u64,
    ) -> Self {
        Self {
            board,
            seat,
            choices,
            replaced,
            archived,
            ordered,
            posted: false,
            expires,
            beat: 0,
            handed_in: [false; 2],
            kept: [None; 2],
            disputes: BTreeMap::new(),
            said: Default::default(),
        }
    }

    /// One turn. `lifetime` says whether both transactions are still valid for long enough.
    pub(super) fn step(&mut self, engine: &mut impl Engine, lifetime: &Result<()>) -> Result<Step> {
        // A final block goes to disk before anything else can stop this program.
        self.collect(engine)?;
        if let Some(reason) = engine.halted() {
            return Err(format!(
                "the consensus instance of this seat stopped: {reason}. Keep RUN and the signing \
                 records as they are, and start `vote` again. If this comes back, compare the \
                 choices of this seat with those of the other seats: they can have newer ones"
            )
            .into());
        }
        self.print(Line::Consensus, engine.status());
        // Once seen, the order holds even if BOARD disappears.
        self.ordered = self.ordered || self.on_board()?;
        // The order goes to disk before this seat hands in anything. An error here means that
        // somebody else writes the records of this key, so it stops the seat at any time. Only a
        // mark that cannot be written is less important than a vote after the order.
        if let Some(reason) = engine.remember(self.ordered)? {
            if !self.ordered {
                return Err(reason.into());
            }
            self.print(Line::Marks, format!("this seat goes on, but {reason}"));
        }
        let connected = engine.connected();
        let phase = if self.ordered {
            self.post();
            self.hand_in(engine);
            if self.kept.iter().all(Option::is_some) {
                Phase::Done
            } else {
                Phase::Voting
            }
        } else {
            let allowed = if self.kept.iter().any(Option::is_some) {
                Err(
                    "a new block is final although `submit-first` never ran. Stop all four \
                     seats and keep every file"
                        .into(),
                )
            } else {
                engine.only_timeouts()
            };
            if let Err(refused) = allowed {
                // The order can be younger than the look at BOARD above. Another seat has seen it
                // first then, and this one has voted. The next turn begins with the order.
                return if self.on_board()? {
                    Ok(Step::Go)
                } else {
                    Err(refused)
                };
            }
            if connected == 4 && lifetime.is_ok() {
                Phase::Idle
            } else {
                Phase::Waiting
            }
        };
        if let Some(line) = self.deadline() {
            self.print(Line::Deadline, line);
        }
        self.say(phase, connected, lifetime);
        self.report(phase, connected)?;
        if self.ordered && self.others_agree() && phase == Phase::Done {
            return Ok(Step::Finished);
        }
        Ok(Step::Go)
    }

    fn on_board(&self) -> Result<bool> {
        self.board.ordered_for(&self.choices, self.replaced)
    }

    /// Let BOARD hold the order that this seat knows from its own marks.
    ///
    /// The four can take a new BOARD after a loss or for new choices. A seat that never saw the
    /// order must learn it there: it signs in any case, and without the order it would stop.
    fn post(&mut self) {
        if self.posted {
            return;
        }
        let posted = self.on_board().and_then(|known| {
            if known {
                return Ok(());
            }
            // Another seat can write it in the same moment.
            self.board
                .order(&self.choices)
                .or_else(|error| self.on_board()?.then_some(()).ok_or(error))
        });
        match posted {
            Ok(()) => self.posted = true,
            Err(error) => self.print(
                Line::Order,
                format!("this seat goes on, but BOARD does not hold the order: {error}"),
            ),
        }
    }

    /// Write every new final block to disk, in the order of the heights.
    fn collect(&mut self, engine: &mut impl Engine) -> Result<()> {
        let height = engine.height()?;
        if height > self.archived + 2 {
            return Err(
                "a third new block is final. Stop all four seats and keep every file".into(),
            );
        }
        for (kept, at) in self.kept.iter_mut().zip(self.archived + 1..) {
            if kept.is_none() && at <= height {
                *kept = Some(engine.keep(at)?);
            }
        }
        Ok(())
    }

    /// What the operator must know between the two blocks. The signed choices name one transaction
    /// for A+2, so after its end nobody can make this block.
    pub(super) fn deadline(&self) -> Option<String> {
        matches!(self.kept, [Some(_), None]).then(|| {
            format!(
                "A+1 is final. A+2 must be final before {}, when its transaction ends. Do not \
                 stop a seat and do not wait. After that time these choices give no A+2. Then the \
                 four validators sign new ones with a living transaction for A+2, which replace \
                 these",
                utc_text(self.expires)
            )
        })
    }

    /// Hand in the transaction of the next block, once, and never before its parent is final.
    ///
    /// This is after the order, so a refusal does not stop the seat. Its vote is still needed,
    /// and one seat that hands in the transaction is enough. The next turn tries again.
    fn hand_in(&mut self, engine: &mut impl Engine) {
        let Some(next) = self.kept.iter().position(Option::is_none) else {
            return;
        };
        if self.handed_in[next] {
            return;
        }
        match engine.hand_in(next) {
            Ok(()) => self.handed_in[next] = true,
            Err(error) => self.print(
                Line::HandIn,
                format!(
                    "this seat cannot hand in the transaction for A+{}: {error}. It goes on: \
                     another seat can propose the block, or the block is final already and comes \
                     from the other seats. Only if no seat gets this block and all four print \
                     this line, the network stands still. Then the four validators sign new \
                     choices with a living transaction for this block, which replace these",
                    next + 1
                ),
            ),
        }
    }

    /// Compare the final blocks of the other seats with the own ones.
    ///
    /// Returns whether all three others hold both blocks under these choices. An unreadable report
    /// counts as none: BOARD must not stop a seat after the order. A report under replaced choices
    /// says nothing about the end, but its blocks are compared.
    ///
    /// Another block in a report ends nobody either. A report is a text without proof, and one
    /// dishonest seat could stop the other three with it. This seat verified the certificates of
    /// its own blocks. A real second block shows in `finish`, which compares the files.
    fn others_agree(&mut self) -> bool {
        let mut all = true;
        for seat in (1..=4).filter(|seat| *seat != self.seat) {
            let report = self.board.report(seat).ok().flatten().filter(|report| {
                report.choices == self.choices || self.replaced.contains(&report.choices)
            });
            let Some(report) = report else {
                all = false;
                continue;
            };
            for (position, (own, other)) in self.kept.iter().zip(&report.blocks).enumerate() {
                if let (Some(own), Some(other)) = (own, other)
                    && own != other
                {
                    self.disputes.entry((seat, position)).or_insert_with(|| {
                        let line = dispute(seat, own, other);
                        diagnostic!("\n{line}\n");
                        line
                    });
                }
            }
            all &= report.choices == self.choices
                && report.phase == Phase::Done
                && report.blocks == self.kept;
        }
        all
    }

    /// What reports said about other final blocks in this run. The seat repeats it at its end.
    pub(super) fn disputes(&self) -> impl Iterator<Item = &String> {
        self.disputes.values()
    }

    fn report(&mut self, phase: Phase, connected: usize) -> Result<()> {
        self.beat += 1;
        let written = self.board.write(&Report {
            seat: self.seat,
            choices: self.choices,
            beat: self.beat,
            phase,
            connected,
            blocks: self.kept,
        });
        match written {
            Err(error) if self.ordered => {
                self.print(Line::Board, format!("this seat goes on, but {error}"));
                Ok(())
            }
            written => written,
        }
    }

    fn say(&mut self, phase: Phase, connected: usize, lifetime: &Result<()>) {
        let parent = self.archived;
        let mut line = match phase {
            Phase::Waiting => format!("waiting: {connected} of 4 connected, parent {parent}"),
            Phase::Idle => format!(
                "idle: 4 of 4 connected, parent {parent}, only timeouts signed. Rollback is \
                 still possible"
            ),
            Phase::Voting => format!("voting: {connected} of 4 connected"),
            Phase::Done => "done here: A+1 and A+2 are final and stored. Leave this program \
                running until it ends by itself, because the other seats may still need the \
                blocks from it. If one seat never comes back, wait until the other two also say \
                `done here`, then stop this program with Ctrl-C. Three votes were enough. Both \
                blocks are in RUN/pair, and `finish facts` works with them"
                .to_owned(),
        };
        if phase == Phase::Waiting
            && let Err(reason) = lifetime
        {
            line = format!("{line}. {reason}");
        }
        // The operator can stop the program here, and then nothing is printed any more.
        if phase == Phase::Done {
            for dispute in self.disputes.values() {
                line = format!("{line}\n{dispute}");
            }
        }
        self.print(Line::Phase, line);
    }

    /// Print a line only when it changes.
    fn print(&mut self, kind: Line, line: String) {
        let said = &mut self.said[kind as usize];
        if *said != line {
            // The vote and the engine's shutdown must survive a closed progress pipe.
            let _ = writeln!(std::io::stdout().lock(), "{line}");
            *said = line;
        }
    }

    pub(super) const fn blocks(&self) -> &[Option<RunBlock>; 2] {
        &self.kept
    }
}

/// The loud line about a report with another final block. Both blocks stand in it, so the
/// operators can compare them on the screen.
fn dispute(seat: usize, own: &RunBlock, other: &RunBlock) -> String {
    let height = own.height;
    let text = |made: &RunBlock| {
        format!(
            "height {} block {} result {}",
            made.height,
            hex::encode(made.block),
            hex::encode(made.result)
        )
    };
    format!(
        "WARNING: SEAT {seat} REPORTS ANOTHER FINAL BLOCK AT HEIGHT {height}.\n  \
         This seat holds {}, with a certificate that it verified.\n  \
         Seat {seat} reports {}.\n  \
         A report on BOARD is no proof, so this seat goes on. It does not end by itself while \
         seat {seat} reports this. Compare RUN/pair/{height}.norito of both seats: `finish facts` \
         does it on each seat with the one PAIR folder, and refuses a real difference. Then stop \
         everything and keep every file",
        text(own),
        text(other)
    )
}

/// Everything between the last check without a key and the first signature, in its order.
///
/// 1. What is final already is executed again (`again`), and then every block that can still bind
///    this seat. A program that gets another result for a certified one ends here, before the key
///    is read.
/// 2. The key is read (`load`), and both locks are taken.
/// 3. The live record is read behind the locks. The guard compares it with the marks, asks the
///    operator (`ask`) and writes the marks.
/// 4. Before the order the record must also allow a rollback, the steps after the order must take
///    the State of this seat and the four old signatures, and its queue both transactions
///    (`takes`). Then the log is opened (`log`).
///
/// `claim` misses two values that only this function finds: the seat and the number of blocks.
pub(super) fn enter<S: Signer>(
    claim: &Claim<'_>,
    again: impl FnOnce() -> Result<usize>,
    load: impl FnOnce() -> Result<S>,
    ask: impl FnOnce(&str) -> Result<String>,
    takes: impl FnOnce() -> Result<()>,
    log: impl FnOnce() -> Result<()>,
) -> Result<(S, Guard)> {
    let made = again()?;
    let seat = load()?;
    let locks = seat.locks()?;
    let held = seat.held(claim.archived)?;
    let claim = Claim {
        seat: seat.number(),
        made,
        ..*claim
    };
    let guard = Guard::open(locks, &claim, held, ask)?;
    if !guard.ordered() {
        seat.only_timeouts(claim.archived)?;
    }
    fits::only_before(guard.ordered(), takes())?;
    if let Err(error) = log() {
        if !guard.ordered() {
            return Err(error);
        }
        diagnostic!("WARNING: {error}. The order was given, so this seat goes on.");
    }
    Ok((seat, guard))
}

/// Open everything, take part until all four seats hold the same A+1 and A+2, and stop.
pub(super) fn run(
    places: &Places<'_>,
    signatures: &Path,
    board_folder: &Path,
    addresses: [&str; 4],
) -> Result<()> {
    seat::require_protected_system()?;
    let addresses = private_addresses(addresses)?;
    node_directory(places.node, places.archive)?;
    let board = Board::at(board_folder);
    let local = PrivateDirectory::open(places.local)
        .map_err(|error| format!("cannot open LOCAL as a private folder: {error}"))?;
    let signed = Signed::open(&local, places.archive, signed::own_program()?)?;
    for line in signed.lines() {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    let [first, second] = signed.checked().each_ref().map(|one| one.expires_ms);
    writeln!(
        std::io::stdout().lock(),
        "The transaction for A+1 ends at {}, the one for A+2 at {}. After `submit-first` go on \
         without a pause until both blocks are final.",
        utc_text(first),
        utc_text(second)
    )?;
    let choices = signed.sha256();
    let archived = signed.choices().source.height;
    let live = RecordPlaces::read(places.config)?;
    // `check` compares RUN with SIGNATURES. After the order a lost SIGNATURES must stop nobody.
    let run = run_folder(places, &live, &[("BOARD", board_folder)])?;
    // The order on BOARD. The marks of this seat, which come later, can know it too. Then a BOARD
    // that is not usable stops nobody.
    let on_board = board
        .ordered_for(&choices, signed.replaced())
        .map_err(|error| error.to_string());
    let known = on_board == Ok(true);
    // What a start needs that is no plain restart after the order.
    let ready = |done: usize| -> Result<()> {
        on_board.clone()?;
        require_lasting("RUN", places.run)?;
        require_lasting("BOARD", board_folder)?;
        signed::require_lifetime(signed.checked(), done, signed::now_ms()?)
    };
    let pair = pair_folder(&live, &run, &signed)?;
    let done = Final::read(places.run, &pair)?;
    if !known {
        // No lifetime is asked of a transaction whose block is final.
        if let Err(error) = ready(done.count()) {
            diagnostic!("{error}. This start ends, unless this seat already knows the order.");
        }
        for line in check::planned(&run, choices, signed::now_ms()?) {
            diagnostic!("{line}");
        }
    }
    let converted = local
        .read(CONVERTED, OLD_SNAPSHOT_LIMIT)
        .map_err(|error| format!("cannot read {CONVERTED} in LOCAL: {error}"))?;
    let mut source = Source::open(places, &signed, &converted)?;
    let takes = fits::ask(places, &live.records, &source.store, |seat| {
        fits::size(&source, &converted, known, seat)
    });
    // This process lives long, and four of them share the host.
    drop(converted);
    let takes = check::also(takes, || {
        verify_signatures(
            &snapshot_signatures(signatures)?,
            &signed,
            &source.archived()?,
        )
    });
    // What `hand_in` asks after the order. Until then the instance has an empty queue.
    let takes = check::also(takes, || {
        engine::admit(&source, signed.transactions()?, done.count())
    });
    // Only the marks beside the records can tell for sure that the order was not given.
    if let (false, Err(error)) = (known, &takes) {
        diagnostic!("{error}. This start ends, unless this seat already knows the order.");
    }
    let claim = Claim {
        choices,
        replaced: signed.replaced(),
        archived,
        seat: 0,
        ordered: known,
        made: 0,
        ready: &ready,
        store: places.store,
        run: places.run,
    };
    // The second function is the first place that takes the key of the seat.
    let (seat, guard) = enter(
        &claim,
        || {
            let made = done.execute(&mut source, &pair)?;
            locked::look_here(&mut source, &live, signed.allowed())?;
            Ok(made)
        },
        || Seat::load(places.config, places.store, signed.choices(), &live),
        typed,
        || takes,
        || watch::log_into(&run),
    )?;
    let ordered = guard.ordered();
    if ordered && !known {
        let reason = on_board.as_ref().err();
        diagnostic!(
            "This seat knows that the order was given, but BOARD does not hold it{}. This seat \
             goes on and writes the order there. All four seats must name the same BOARD: without \
             it they cannot see each other's result",
            reason
                .map(|error| format!(" ({error})"))
                .unwrap_or_default()
        );
    }
    let mut round = Round::new(
        &board,
        seat.number(),
        (choices, signed.replaced()),
        archived,
        ordered,
        second,
    );
    let lifetime =
        || signed::now_ms().and_then(|now| signed::require_lifetime(signed.checked(), 0, now));
    let mut engine = Running::start(source, seat, guard, &signed, &addresses, &run, pair)?;
    let ended = loop {
        match round.step(&mut engine, &lifetime()) {
            Ok(Step::Go) => std::thread::sleep(TICK),
            Ok(Step::Finished) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    for line in round.disputes() {
        diagnostic!("\nDuring this run: {line}");
    }
    if let Err(error) = ended {
        engine.abandon();
        return Err(error);
    }
    let carried = engine.old_transactions();
    engine.stop();
    for (name, made) in ["A+1", "A+2"].iter().zip(round.blocks()) {
        if let Some(made) = made {
            writeln!(
                std::io::stdout().lock(),
                "{name} height={} block={} result={}",
                made.height,
                hex::encode(made.block),
                hex::encode(made.result)
            )?;
        }
    }
    for line in carried {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    writeln!(
        std::io::stdout().lock(),
        "done: all four seats hold the same A+1 and A+2. This seat has stopped."
    )?;
    Ok(())
}

/// Show a question on the screen and read one line. It is empty if nobody can answer.
pub(super) fn typed(question: &str) -> Result<String> {
    writeln!(std::io::stderr().lock(), "{question}")?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .take(TYPED_LIMIT)
        .read_line(&mut line)?;
    Ok(line)
}
