//! Keep one key from signing in two runs.
//!
//! A seat that signs for one A+1 and then for another can help to make two final blocks at one
//! height. Its live safety record prevents that, but only the record that was really used, and
//! only in one process at a time. The consensus code opens whatever record it is given. So
//! `vote` takes two locks and writes a mark before it hands the key to the consensus code:
//!
//! - the locks are on the folder of the records and, for each key, in a register of this host.
//!   The launcher and the node take the first one too; `signing_records.rs` of the launcher has
//!   the rule for all programs;
//! - the mark names the signed choices, A, the records by identity, RUN, whether the seat saw
//!   the order, and how far the record had gone. It stands beside the records, in RUN and in
//!   the register. Every later start compares the live record with all three.
//!
//! The four validators can replace their choices for the same A, also after the order: a program
//! can have a fault, or a transaction can end. Such choices name the ones that they replace. They
//! may name new transactions whatever this seat has signed: its live record still keeps the key
//! from a second vote in one view, and a block that has a certificate is finished with the
//! transaction in it. The way goes forward only: replaced choices never start again. [`decide`]
//! has all rules, and `cut-run.md` has them as one table.
//!
//! What no program can prevent stands in `cut-run.md`: a copy of the complete seat on another
//! host that was made before the first `vote`, and a restored picture of the whole host.

use super::{Path, Result, digest};
use iroha_core::sumeragi::records::{fresh_store_id, predecessor::Held};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use std::{
    fmt::Write as _,
    fs::{File, TryLockError},
    path::PathBuf,
    time::{Duration, SystemTime},
};

/// The register of this host. It outlives a restart, and all seats of a host share it. A test
/// uses another folder.
pub(super) const REGISTER: &str = "/var/tmp/taira-cut-run";
const HEADER: &str = "taira-cut-mark-v1";
const LIMIT: usize = 8 * 1024;
/// The mark in RUN.
const IN_RUN: &str = "cut-run-mark";
/// The mark beside the records folder has the name of that folder and this end. It never lies in
/// that folder: the launcher refuses an entry there that it does not know.
const BESIDE: &str = ".taira-cut-run";
const PLACES: [&str; 3] = ["the records folder", "RUN", "the register of this host"];

/// Which folder holds the live records.
///
/// A copy or a restored backup has other numbers, whatever its content is. The device number is
/// left out, because it can change when the host starts again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    /// Inode number of the records folder.
    records: u64,
    /// Inode number of the folder of this chain in it.
    chain: u64,
    /// Birth time of the records folder in milliseconds, or 0 if the file system has none.
    born: u64,
}

/// What a `vote` leaves behind before its first signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    choices: [u8; 32],
    archived: u64,
    /// 1 to 4.
    seat: usize,
    records: Identity,
    /// Names one RUN. A copy of RUN has the same number and another path.
    id: u128,
    ordered: bool,
    /// How far the live record had gone when this mark was written.
    reached: Held,
    run: PathBuf,
}

impl Mark {
    fn text(&self) -> Result<String> {
        let mut text = format!(
            "{HEADER}\nchoices {}\narchived {}\nseat {}\nrecords {} {} {}\nid {:032x}\n\
             ordered {}\nreached {}",
            hex::encode(self.choices),
            self.archived,
            self.seat,
            self.records.records,
            self.records.chain,
            self.records.born,
            self.id,
            self.ordered,
            self.reached.height
        );
        for view in views(&self.reached) {
            // Writing to a string cannot fail.
            let _ = match view {
                None => write!(text, " -"),
                Some(view) => write!(text, " {view}"),
            };
        }
        let run = self
            .run
            .to_str()
            .filter(|run| !run.contains('\n'))
            .ok_or("the path of RUN must be plain text")?;
        let _ = writeln!(text, "\nrun {run}");
        Ok(text)
    }

    fn parse(text: &str) -> Result<Self> {
        Self::read(text)
            .filter(|mark| mark.text().is_ok_and(|again| again == text))
            .ok_or_else(|| "it has another form".into())
    }

    fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut field = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
        let choices = digest(field("choices")?).ok()?;
        let archived = field("archived")?.parse().ok()?;
        let seat = field("seat")?.parse().ok()?;
        let numbers: Vec<u64> = field("records")?
            .split(' ')
            .map(|number| number.parse().ok())
            .collect::<Option<_>>()?;
        let [records, chain, born] = numbers[..] else {
            return None;
        };
        let id = u128::from_str_radix(field("id")?, 16).ok()?;
        let ordered = field("ordered")?.parse().ok()?;
        let (height, views) = field("reached")?.split_once(' ')?;
        let views: Vec<Option<u64>> = views
            .split(' ')
            .map(|view| match view {
                "-" => Some(None),
                view => view.parse().ok().map(Some),
            })
            .collect::<Option<_>>()?;
        let [
            proposal,
            prepare,
            lock,
            timeout,
            timeout_prepare_qc,
            timeout_certificate,
            certificate_prepare_qc,
        ] = views[..]
        else {
            return None;
        };
        Some(Self {
            choices,
            archived,
            seat,
            records: Identity {
                records,
                chain,
                born,
            },
            id,
            ordered,
            reached: Held {
                height: height.parse().ok()?,
                proposal,
                prepare,
                lock,
                timeout,
                timeout_prepare_qc,
                timeout_certificate,
                certificate_prepare_qc,
            },
            run: PathBuf::from(field("run")?),
        })
    }
}

/// Every view of a record, in the order of the mark.
const fn views(held: &Held) -> [Option<u64>; 7] {
    [
        held.proposal,
        held.prepare,
        held.lock,
        held.timeout,
        held.timeout_prepare_qc,
        held.timeout_certificate,
        held.certificate_prepare_qc,
    ]
}

/// Whether `now` lacks a signature that `mark` knows.
///
/// These four views cover all that this key signs: proposals, Prepare, Commit (always for the
/// lock) and timeouts. Within one height none of them goes back. The certificate views can: a
/// rollback and a second hand-over at the same height drop them.
fn behind(now: &Held, mark: &Held) -> bool {
    let signed = |held: &Held| [held.proposal, held.prepare, held.lock, held.timeout];
    now.height < mark.height
        || now.height == mark.height
            && signed(now)
                .into_iter()
                .zip(signed(mark))
                .any(|(now, mark)| now < mark)
}

/// Whether the record shows more than timeouts at A+1. Then there is no way back.
fn voted(held: &Held, archived: u64) -> bool {
    held.height > archived && !(held.height == archived + 1 && held.only_timeouts())
}

/// Whether the record belongs to a node after the run. The run itself enters A+3 and signs only
/// timeouts there.
fn after_the_run(held: &Held, archived: u64) -> bool {
    held.height > archived + 3 || (held.height == archived + 3 && !held.only_timeouts())
}

/// How many of the two new blocks are final, as far as this seat knows. `made` of them were executed
/// again here. The record stands at the first height that is not final.
fn known_final(held: &Held, archived: u64, made: usize) -> usize {
    let passed = held.height.saturating_sub(archived + 1);
    usize::try_from(passed)
        .map_or(2, |passed| passed.min(2))
        .max(made)
}

/// What this start of `vote` is for.
#[derive(Clone, Copy)]
pub(super) struct Claim<'a> {
    pub(super) choices: [u8; 32],
    /// SHA-256 of every earlier link of the chain, from the first to the last.
    pub(super) replaced: &'a [[u8; 32]],
    pub(super) archived: u64,
    /// 1 to 4.
    pub(super) seat: usize,
    /// BOARD holds the order for these choices or for an earlier link.
    pub(super) ordered: bool,
    /// New blocks that are final here already and were executed again.
    pub(super) made: usize,
    /// What a start needs that is no plain restart after the order: RUN and BOARD on a real disk,
    /// and enough life for every transaction behind this number of final blocks.
    pub(super) ready: &'a dyn Fn(usize) -> Result<()>,
    pub(super) store: &'a Path,
    pub(super) run: &'a Path,
}

/// How the choices of a mark stand to the present ones.
enum Link {
    Same,
    /// The present choices replace them.
    Earlier,
    /// Another branch, a later link, or choices that nobody replaced.
    Other,
    /// They belong to another last old block.
    OtherCut,
}

impl Claim<'_> {
    fn link(&self, mark: &Mark) -> Link {
        if mark.archived != self.archived {
            return Link::OtherCut;
        }
        if mark.choices == self.choices {
            return Link::Same;
        }
        if self.replaced.contains(&mark.choices) {
            return Link::Earlier;
        }
        Link::Other
    }
}

/// What one place holds, or why it is not usable.
type Found = std::result::Result<Option<Mark>, String>;

/// The two locks of one `vote`. They end with the process, also when it is killed.
///
/// The lock on the records is always held. A register or a folder that cannot be used is kept as
/// its reason, because it stops a seat only before the order.
pub(super) struct Locks {
    records: PathBuf,
    identity: Identity,
    beside: std::result::Result<OwnerDirectory, String>,
    beside_name: String,
    register: std::result::Result<PrivateDirectory, String>,
    register_name: String,
    _records: File,
    _key: Option<File>,
}

impl Locks {
    /// Take both locks. Call this before the record is read.
    ///
    /// `chain` is the folder of this chain in `records`, `log` the installation log, and `key`
    /// the name of the key's record, which is a digest.
    pub(super) fn take(
        records: &Path,
        chain: &Path,
        log: &Path,
        key: &str,
        register: &Path,
    ) -> Result<Self> {
        let opened = |error: std::io::Error| format!("cannot open the signing records: {error}");
        let folder = records.canonicalize().map_err(opened)?;
        // The hand-over and the rollback expect both beside each other. A copy of only one of
        // them would mix two seats or two times.
        let parent = folder
            .parent()
            .ok_or("the signing records have no folder")?;
        if log.canonicalize().map_err(opened)?.parent() != Some(parent) {
            return Err(
                "SEAT_CONFIG names the signing records and their installation log in different \
                 folders. Both must be the live ones of this seat"
                    .into(),
            );
        }
        let held = lock(&folder)?;
        let identity = Identity {
            records: inode(&held.metadata().map_err(opened)?)?,
            chain: inode(&chain.symlink_metadata().map_err(opened)?)?,
            born: held
                .metadata()
                .and_then(|found| found.created())
                .ok()
                .and_then(|born| born.duration_since(SystemTime::UNIX_EPOCH).ok())
                .and_then(|born| u64::try_from(born.as_millis()).ok())
                .unwrap_or(0),
        };
        let beside_name = folder
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| format!("{name}{BESIDE}"))
            .ok_or("the name of the records folder must be plain text")?;
        let beside = OwnerDirectory::open(parent).map_err(|error| {
            format!("cannot use the folder of the signing records for the mark: {error}")
        });
        let host = PrivateDirectory::open_or_create(register)
            .map_err(|error| {
                format!(
                    "cannot use {} as the private register of this host: {error}. One account of \
                     the operating system runs all steps of this host",
                    register.display()
                )
            })
            .and_then(|register| {
                register
                    .open_lock(format!("{key}.lock"))
                    .map(|lock| (register, lock))
                    .map_err(|error| format!("cannot open a lock in the register: {error}"))
            });
        let (register, own) = match host {
            Err(reason) => (Err(reason), None),
            Ok((register, lock)) => match take(&lock) {
                Ok(true) => (Ok(register), Some(lock)),
                Ok(false) => {
                    return Err(
                        "another `vote` on this host uses the same key. Only one may run. \
                                Nothing was signed here"
                            .into(),
                    );
                }
                Err(error) => (Err(format!("cannot lock the register: {error}")), None),
            },
        };
        Ok(Self {
            records: folder,
            identity,
            beside,
            beside_name,
            register,
            register_name: format!("{key}.mark"),
            _records: held,
            _key: own,
        })
    }

    /// Read the three marks, in the order of [`PLACES`].
    fn marks(&self, run: &PrivateDirectory) -> [Found; 3] {
        let unusable = |error: std::io::Error| error.to_string();
        let read = [
            self.beside
                .as_ref()
                .map_err(String::clone)
                .and_then(|folder| {
                    folder
                        .read_private_optional(&self.beside_name, LIMIT)
                        .map_err(unusable)
                }),
            run.read_optional(IN_RUN, LIMIT).map_err(unusable),
            self.register
                .as_ref()
                .map_err(String::clone)
                .and_then(|folder| {
                    folder
                        .read_optional(&self.register_name, LIMIT)
                        .map_err(unusable)
                }),
        ];
        let mut places = PLACES.iter();
        read.map(|bytes| {
            let place = places.next().copied().unwrap_or_default();
            let mark = |bytes: &[u8]| {
                std::str::from_utf8(bytes)
                    .map_err(|error| error.to_string())
                    .and_then(|text| Mark::parse(text).map_err(|error| error.to_string()))
            };
            bytes
                .and_then(|bytes| bytes.map(|bytes| mark(bytes.as_slice())).transpose())
                .map_err(|error| {
                    format!(
                        "the mark of an earlier `vote` at {place} is not readable: {error}. Do \
                         not remove it. It says what this key may have signed"
                    )
                })
        })
    }
}

/// Whether the mark in RUN shows that the order for the block after `archived` was given.
///
/// `check` asks this. It has no key, so it cannot find the other two marks.
pub(super) fn ordered_in(run: &PrivateDirectory, archived: u64) -> bool {
    run.read_optional(IN_RUN, LIMIT)
        .ok()
        .flatten()
        .and_then(|bytes| Mark::parse(std::str::from_utf8(&bytes).ok()?).ok())
        .is_some_and(|mark| {
            mark.archived == archived && (mark.ordered || voted(&mark.reached, archived))
        })
}

/// The locks and the marks of a running `vote`.
pub(super) struct Guard {
    locks: Locks,
    run: PrivateDirectory,
    mark: Mark,
    /// Places in the order of [`PLACES`] whose file is not readable. It stays as it is.
    broken: [bool; 3],
    /// The last writing left out a mark, so the next call tries again.
    incomplete: bool,
}

impl Guard {
    /// Compare the live record with every mark and write the marks of this start.
    ///
    /// **All three marks are on disk when this returns, and nothing was signed before.** After the
    /// order the one in RUN and one more are enough. If no mark names these choices, `ask` shows the
    /// operator a question and returns the typed line.
    pub(super) fn open(
        locks: Locks,
        claim: &Claim<'_>,
        reached: Held,
        ask: impl FnOnce(&str) -> Result<String>,
    ) -> Result<Self> {
        let run = PrivateDirectory::open(claim.run)
            .map_err(|error| format!("cannot open RUN: {error}"))?;
        let path = run.path().canonicalize()?;
        let found = locks.marks(&run);
        let start = decide(claim, &locks.identity, &path, &reached, &found)?;
        // After the order a restart goes on whatever the clock says. New choices are no restart.
        if !start.ordered || start.ask == Ask::Replaced {
            (claim.ready)(known_final(&reached, claim.archived, claim.made))?;
        }
        confirm(claim, &locks, &start, ask)?;
        for (found, place) in found.iter().zip(PLACES) {
            match found {
                Err(reason) => diagnostic!(
                    "WARNING: {reason}. The order was given, so this seat goes on with the other \
                     two marks and leaves this file as it is."
                ),
                Ok(None) if start.ask != Ask::LiveSeat => {
                    diagnostic!("There was no mark at {place}. It is written now.");
                }
                Ok(_) => {}
            }
        }
        let mut guard = Self {
            mark: Mark {
                choices: claim.choices,
                archived: claim.archived,
                seat: claim.seat,
                records: locks.identity,
                id: start.id.unwrap_or_else(fresh_store_id),
                ordered: start.ordered,
                reached,
                run: path,
            },
            broken: found.each_ref().map(std::result::Result::is_err),
            incomplete: false,
            locks,
            run,
        };
        let failed = guard.write()?;
        guard.incomplete = failed.iter().any(Option::is_some);
        let missing: Vec<bool> = (0..PLACES.len())
            .map(|place| guard.broken[place] || failed[place].is_some())
            .collect();
        // With one mark less the next start could not tell what this one signed.
        let enough = start.sure && !missing[1] && !(missing[0] && missing[2]);
        for reason in failed.into_iter().flatten() {
            if !enough {
                return Err(reason.into());
            }
            diagnostic!("WARNING: {reason}. The order was given, so this seat goes on.");
        }
        Ok(guard)
    }

    /// Whether the order was given, as far as this seat ever saw it.
    pub(super) const fn ordered(&self) -> bool {
        self.mark.ordered
    }

    /// Let the marks follow the live record. They never go back.
    ///
    /// Returns which mark could not be written, if one could not. The next call tries again.
    ///
    /// # Errors
    /// A record that went back. Another process writes it, so this key must stop at once.
    pub(super) fn raise(&mut self, reached: Held, ordered: bool) -> Result<Option<String>> {
        if behind(&reached, &self.mark.reached) {
            return Err(
                "the signing records went back while this seat ran. Somebody replaced them. \
                 Never start `vote` with them again"
                    .into(),
            );
        }
        let ordered = ordered || self.mark.ordered;
        if reached == self.mark.reached && ordered == self.mark.ordered && !self.incomplete {
            return Ok(None);
        }
        // Also if a mark cannot be written: the next comparison needs the newest values.
        self.mark.reached = reached;
        self.mark.ordered = ordered;
        let failed: Vec<String> = self.write()?.into_iter().flatten().collect();
        self.incomplete = !failed.is_empty();
        Ok((!failed.is_empty()).then(|| failed.join("; ")))
    }

    /// Write every usable mark, also if one of them fails. Returns the failures by place.
    fn write(&self) -> Result<[Option<String>; 3]> {
        let text = self.mark.text()?;
        let bytes = text.as_bytes();
        let (locks, mode) = (&self.locks, PublishMode::Replace);
        let mut failed = [None, None, None];
        // The register is the one mark that no copy takes along, so it comes first.
        for place in [2, 0, 1] {
            if self.broken[place] {
                continue;
            }
            let written = match place {
                0 => locks
                    .beside
                    .as_ref()
                    .map_err(String::clone)
                    .and_then(|folder| {
                        folder
                            .write_private_atomic(&locks.beside_name, bytes, mode)
                            .map_err(|error| error.to_string())
                    }),
                1 => self
                    .run
                    .write_atomic(IN_RUN, bytes, mode)
                    .map_err(|error| error.to_string()),
                _ => locks
                    .register
                    .as_ref()
                    .map_err(String::clone)
                    .and_then(|folder| {
                        folder
                            .write_atomic(&locks.register_name, bytes, mode)
                            .map_err(|error| error.to_string())
                    }),
            };
            failed[place] = written.err().map(|error| {
                format!(
                    "cannot write the mark of this run at {}: {error}",
                    PLACES[place]
                )
            });
        }
        Ok(failed)
    }
}

/// What the operator must type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Nothing,
    /// The line `live seat N`: no mark knows the records of this seat.
    LiveSeat,
    /// SHA-256 of the choices that the present ones name as replaced.
    Replaced,
}

/// How a start goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Start {
    ask: Ask,
    ordered: bool,
    /// RUN's own mark, or the record together with it, shows that this seat is behind the order.
    sure: bool,
    /// The number of a RUN that goes on. `None` begins a new one.
    id: Option<u128>,
}

const OTHERS: &str = "If this is one seat, the other three validators are enough for both blocks. \
    This seat takes their PAIR and goes on with `finish`. Whether its key may ever sign again is \
    a decision of all four validators. If it is more than one seat, stop and change nothing: \
    going on is a decision of all four";

/// The rules of a start. `found` has the order of [`PLACES`]. The complete table stands in
/// `cut-run.md`.
fn decide(
    claim: &Claim<'_>,
    records: &Identity,
    run: &Path,
    reached: &Held,
    found: &[Found; 3],
) -> Result<Start> {
    let archived = claim.archived;
    if after_the_run(reached, archived) {
        return Err(format!(
            "the signing records of this seat are already beyond the two new blocks ({reached}). \
             The new node signed with them. Never start `vote` again"
        )
        .into());
    }
    let voted = voted(reached, archived);
    let marks = || {
        found
            .iter()
            .zip(PLACES)
            .filter_map(|(found, place)| Some((found.as_ref().ok()?.as_ref()?, place)))
    };
    let (mut same, mut replaces) = (false, false);
    for (mark, place) in marks() {
        if mark.records != *records {
            return Err(format!(
                "the mark at {place} was written with other signing records than the ones that \
                 SEAT_CONFIG names now. These are a copy, a backup or another folder. Never \
                 sign with them. Use the live records of this seat. If they are lost: {OTHERS}"
            )
            .into());
        }
        if behind(reached, &mark.reached) {
            return Err(format!(
                "the signing records of this seat are older than the mark at {place}: they hold \
                 {reached}, the mark holds {}. Never sign with them. {OTHERS}",
                mark.reached
            )
            .into());
        }
        match claim.link(mark) {
            Link::Same => same = true,
            Link::Earlier => replaces = true,
            Link::Other => {
                return Err(format!(
                    "this seat already took part under other signed choices for the same last old \
                     block ({}), and the present ones do not replace them. The way goes forward \
                     only: replaced choices never come back, and two choices never replace the \
                     same ones. LOCAL must hold the last choices of the four validators and, in \
                     its folder `replaced`, every earlier link. If that folder was removed, or \
                     older files were put back, copy both from another seat and start again. \
                     Never remove a mark",
                    hex::encode(mark.choices)
                )
                .into());
            }
            Link::OtherCut if mark.ordered || voted => {
                return Err(format!(
                    "this key already took part in a run after block {}, and its order was \
                     given. It never signs for another last old block. {OTHERS}",
                    mark.archived
                )
                .into());
            }
            Link::OtherCut => {}
        }
    }
    let known = marks().find(|(mark, _)| mark.ordered).map(|(mark, _)| mark);
    let ordered = claim.ordered || voted || known.is_some();
    let own = found[1]
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .filter(|mark| mark.archived == archived && mark.run == run)
        .filter(|own| marks().all(|(other, _)| other.id == own.id));
    let sure = own.is_some_and(|own| own.ordered || voted);
    let unusable = || found.iter().filter_map(|found| found.as_ref().err());
    if !ordered {
        if let Some(reason) = unusable().next() {
            return Err(reason.clone().into());
        }
        if claim.made > 0 {
            return Err(
                "RUN holds new blocks, but neither BOARD nor the marks of this seat hold the \
                 order. Stop all four seats and keep every file"
                    .into(),
            );
        }
    } else if own.is_none() {
        if let Err(reason) = &found[1] {
            return Err(format!(
                "{reason}. After the order this seat goes on only with its own RUN and the mark \
                 in it. {OTHERS}"
            )
            .into());
        }
        let Some(mark) = known.or_else(|| marks().next().map(|(mark, _)| mark)) else {
            return Err(format!(
                "the order was given or this seat has already voted ({reached}), but there is \
                 no mark of an earlier `vote` of this seat. Either BOARD is the one of another \
                 run, or the marks were removed. Do not sign. {OTHERS}"
            )
            .into());
        };
        return Err(format!(
            "after the order this seat goes on only with its own RUN, which is {}. If that \
             folder is lost, do not start `vote` again. {OTHERS}",
            mark.run.display()
        )
        .into());
    } else if let Some(reason) = unusable().next()
        && (!sure || unusable().count() > 1)
    {
        return Err(reason.clone().into());
    }
    Ok(Start {
        ask: match (same, replaces) {
            (true, _) => Ask::Nothing,
            (false, true) => Ask::Replaced,
            // Marks of an abandoned run at an earlier block are no knowledge about this one.
            (false, false) => Ask::LiveSeat,
        },
        ordered,
        sure,
        id: own.map(|mark| mark.id),
    })
}

/// Ask the operator if the marks do not answer the question.
fn confirm(
    claim: &Claim<'_>,
    locks: &Locks,
    start: &Start,
    ask: impl FnOnce(&str) -> Result<String>,
) -> Result<()> {
    let folders = format!(
        "STORE            {}\n\
         signing records  {}\n\
         made             {}\n",
        claim.store.display(),
        locks.records.display(),
        age(locks.identity.born, SystemTime::now())
    );
    match start.ask {
        Ask::Nothing => {}
        Ask::LiveSeat => {
            let wanted = format!("live seat {}", claim.seat);
            let typed = ask(&format!(
                "This is the first `vote` of seat {} for these signed choices on this host.\n\
                 From here this seat signs.\n\
                 {folders}\
                 These must be the live records of this seat, not a copy and not a backup, and \
                 no other copy of them may ever sign.\n\
                 Type `{wanted}` and press Enter to go on:",
                claim.seat
            ))?;
            if typed.trim() != wanted {
                return Err("the typed line is another one. Nothing was signed".into());
            }
        }
        Ask::Replaced => {
            let wanted = claim.replaced.last().copied();
            let order = if start.ordered {
                "The order was given before. This seat goes on at once when you press Enter."
            } else {
                "The order was not given yet, as far as this seat knows."
            };
            let typed = ask(&format!(
                "Seat {} already took part in this run under earlier signed choices. The present \
                 choices replace them.\n\
                 {folders}\
                 {order}\n\
                 A block of the earlier choices is finished only if three seats have certified it \
                 already. Every other block carries a transaction of the present choices.\n\
                 All four validators must have confirmed the new choices to each other. After this \
                 step the earlier choices never start again on this seat.\n\
                 Type the SHA-256 of the replaced choices from your own record, then press Enter:",
                claim.seat
            ))?;
            if wanted.is_none() || digest(typed.trim()).ok() != wanted {
                return Err(
                    "the typed SHA-256 is not the one that the present choices replace. Nothing \
                     was signed"
                        .into(),
                );
            }
        }
    }
    Ok(())
}

/// How long ago the folder was made. A copy for a test shows a short time.
fn age(born: u64, now: SystemTime) -> String {
    if born == 0 {
        return "at a time that this file system does not tell".to_owned();
    }
    now.duration_since(SystemTime::UNIX_EPOCH + Duration::from_millis(born))
        .map_or_else(
            |_| "in the future, by the clock of this host".to_owned(),
            |age| {
                let minutes = age.as_secs() / 60;
                format!(
                    "{} days, {} hours and {} minutes ago",
                    minutes / (24 * 60),
                    minutes / 60 % 24,
                    minutes % 60
                )
            },
        )
}

/// Lock the folder itself. A lock file in it would be an entry that the launcher refuses.
fn lock(folder: &Path) -> Result<File> {
    let held = File::open(folder)
        .map_err(|error| format!("cannot open the folder of the signing records: {error}"))?;
    if !held.metadata()?.is_dir() {
        return Err("the signing records are not in a folder".into());
    }
    match take(&held) {
        Ok(true) => Ok(held),
        Ok(false) => Err(
            "another program uses the signing records of this seat: a `vote`, the node, \
             `take-over` or `give-back`. Only one may run. Nothing was signed here"
                .into(),
        ),
        Err(error) => {
            Err(format!("cannot lock the signing records: {error}. Nothing was signed").into())
        }
    }
}

/// Take a lock without waiting. Returns `false` if somebody else holds it.
fn take(file: &File) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
fn inode(found: &std::fs::Metadata) -> Result<u64> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(found.ino())
}

// The seats run Linux. Other systems only build this program.
#[cfg(not(unix))]
fn inode(_found: &std::fs::Metadata) -> Result<u64> {
    Err("this system has no identity for a folder".into())
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
