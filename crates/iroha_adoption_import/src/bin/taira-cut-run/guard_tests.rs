//! Finding 1 of the review: one key must not sign for two A+1. Finding 28 and ruling 50: the four
//! can replace their choices, and only forward.
//!
//! No test makes a vote. What a live record holds is written down as numbers.

use super::super::vote::{Signer, enter};
use super::*;
use std::{cell::RefCell, fs};
use tempfile::TempDir;

const A: u64 = 22_600;
const CHOICES: [u8; 32] = [9; 32];
const KEY: &str = "5e1f";
const LIVE: &str = "live seat 1\n";
/// What a test types when no question may come.
const NOTHING: &str = "";
/// Every transaction lives long enough, and RUN is on a disk.
fn ready(_done: usize) -> Result<()> {
    Ok(())
}

/// A replacement as the operator types it.
fn digits(choices: [u8; 32]) -> String {
    hex::encode(choices) + "\n"
}

/// Nothing but a timeout at A+1. The launcher allows a rollback from it.
fn timeouts(view: u64) -> Held {
    Held {
        height: A + 1,
        proposal: None,
        prepare: None,
        lock: None,
        timeout: Some(view),
        timeout_prepare_qc: None,
        timeout_certificate: None,
        certificate_prepare_qc: None,
    }
}

trait At {
    fn at(self, height: u64) -> Self;
}

impl At for Held {
    /// The same record at another height.
    fn at(self, height: u64) -> Self {
        Self { height, ..self }
    }
}

fn prepared(height: u64, view: u64) -> Held {
    Held {
        height,
        prepare: Some(view),
        ..timeouts(view)
    }
}

fn refusal<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(error) => error.to_string(),
    }
}

/// One host with the records of one seat, its RUN and the register.
struct Host {
    _home: TempDir,
    root: PathBuf,
}

impl Host {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let host = Self { _home: home, root };
        host.seat("live");
        host.folder("run");
        host
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn folder(&self, name: &str) -> PathBuf {
        PrivateDirectory::open_or_create(self.path(name)).unwrap();
        self.path(name)
    }

    /// The records folder and the installation log of one seat, beside each other.
    fn seat(&self, name: &str) {
        let seat = self.folder(name);
        fs::create_dir_all(seat.join("records/chain")).unwrap();
        fs::write(seat.join("installation.log"), b"").unwrap();
    }

    fn locks(&self, seat: &str, key: &str) -> Result<Locks> {
        let seat = self.path(seat);
        Locks::take(
            &seat.join("records"),
            &seat.join("records/chain"),
            &seat.join("installation.log"),
            key,
            &self.path("register"),
        )
    }

    /// The files of the three marks, in the order of [`PLACES`].
    fn marks(&self) -> [PathBuf; 3] {
        [
            self.path("live/records.taira-cut-run"),
            self.path("run/cut-run-mark"),
            self.path("register/5e1f.mark"),
        ]
    }

    /// One start of `vote` with the live records.
    fn start(
        &self,
        run: &str,
        choices: [u8; 32],
        ordered: bool,
        held: Held,
        typed: &str,
    ) -> Result<Guard> {
        self.start_from("live", run, (choices, ordered), held, typed)
    }

    fn start_from(
        &self,
        seat: &str,
        run: &str,
        (choices, ordered): ([u8; 32], bool),
        held: Held,
        typed: &str,
    ) -> Result<Guard> {
        let (store, run) = (self.path("store"), self.path(run));
        let claim = Claim {
            choices,
            replaced: &[],
            archived: A,
            seat: 1,
            ordered,
            made: 0,
            ready: &ready,
            store: &store,
            run: &run,
        };
        Guard::open(self.locks(seat, KEY)?, &claim, held, |_| {
            Ok(typed.to_owned())
        })
    }

    /// One start with choices that replace others.
    fn replace(&self, new: &New<'_>, held: Held, typed: &str) -> Result<Guard> {
        let (store, run) = (self.path("store"), self.path("run"));
        let claim = Claim {
            choices: new.choices,
            replaced: new.replaced,
            archived: A,
            seat: 1,
            ordered: new.ordered,
            made: new.made,
            ready: new.ready,
            store: &store,
            run: &run,
        };
        Guard::open(self.locks("live", KEY)?, &claim, held, |_| {
            Ok(typed.to_owned())
        })
    }

    /// The host of a seat that saw the order and holds `held`.
    fn ordered(held: Held) -> Self {
        let host = Self::new();
        let mut guard = host
            .start("run", CHOICES, false, timeouts(3), LIVE)
            .unwrap();
        assert_eq!(guard.raise(held, true).unwrap(), None);
        host
    }
}

/// Choices that replace others.
#[derive(Clone, Copy)]
struct New<'a> {
    choices: [u8; 32],
    replaced: &'a [[u8; 32]],
    ordered: bool,
    made: usize,
    ready: &'a dyn Fn(usize) -> Result<()>,
}

impl<'a> New<'a> {
    fn after(replaced: &'a [[u8; 32]]) -> Self {
        Self {
            choices: [8; 32],
            replaced,
            ordered: false,
            made: 0,
            ready: &ready,
        }
    }
}

/// Two processes: with one records folder, and with the same key and a copy of the folder.
#[test]
fn one_key_and_one_records_folder_run_only_once() {
    let host = Host::new();
    host.seat("copy");
    let first = host.locks("live", KEY).unwrap();
    let reason = refusal(host.locks("live", "other"));
    assert!(
        reason.contains("uses the signing records of this seat"),
        "{reason}"
    );
    let reason = refusal(host.locks("copy", KEY));
    assert!(reason.contains("uses the same key"), "{reason}");
    // The other seats of this host have another folder and another key.
    let other = host.locks("copy", "other").unwrap();
    drop((first, other));
    host.locks("copy", KEY).unwrap();
}

#[test]
fn records_and_their_log_stay_together() {
    let host = Host::new();
    host.seat("copy");
    let reason = refusal(Locks::take(
        &host.path("live/records"),
        &host.path("live/records/chain"),
        &host.path("copy/installation.log"),
        KEY,
        &host.path("register"),
    ));
    assert!(reason.contains("in different folders"), "{reason}");
}

/// Nothing can sign before the operator has named the live seat and all marks are on disk.
#[test]
fn the_first_start_asks_and_leaves_three_marks() {
    let host = Host::new();
    for typed in [NOTHING, "\n", "yes\n", "live seat 2\n"] {
        let reason = refusal(host.start("run", CHOICES, false, timeouts(3), typed));
        assert!(reason.contains("Nothing was signed"), "{reason}");
        for mark in host.marks() {
            assert!(!mark.exists(), "{}", mark.display());
        }
    }

    let mut asked = String::new();
    let (store, run) = (host.path("store"), host.path("run"));
    let claim = Claim {
        choices: CHOICES,
        replaced: &[],
        archived: A,
        seat: 1,
        ordered: false,
        made: 0,
        ready: &ready,
        store: &store,
        run: &run,
    };
    let locks = host.locks("live", KEY).unwrap();
    let guard = Guard::open(locks, &claim, timeouts(3), |question| {
        question.clone_into(&mut asked);
        Ok(LIVE.to_owned())
    })
    .unwrap();
    for part in [&host.path("live/records"), &store] {
        assert!(asked.contains(part.to_str().unwrap()), "{asked}");
    }
    for mark in host.marks() {
        let found = Mark::parse(&fs::read_to_string(&mark).unwrap()).unwrap();
        assert_eq!(found, guard.mark);
        assert_eq!((found.reached, found.ordered), (timeouts(3), false));
    }
    drop(guard);
    // The next start of the same run asks nothing.
    host.start("run", CHOICES, false, timeouts(4), NOTHING)
        .unwrap();
}

/// A private copy of the complete seat folder, as an operator makes it for a rehearsal. The mark
/// beside the records comes along and names the inode of the live folder.
#[test]
fn a_copy_of_the_records_is_refused() {
    let host = Host::new();
    host.start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    host.seat("copy");
    host.folder("run-2");
    let from_copy =
        || refusal(host.start_from("copy", "run-2", (CHOICES, false), timeouts(3), LIVE));
    // The register alone finds it.
    let reason = from_copy();
    for part in [
        "the register of this host",
        "a copy, a backup or another folder",
    ] {
        assert!(reason.contains(part), "{reason}");
    }
    // On another host the register is empty. Then the copied mark finds it.
    let [beside, _, register] = host.marks();
    fs::remove_file(register).unwrap();
    fs::copy(beside, host.path("copy/records.taira-cut-run")).unwrap();
    let reason = from_copy();
    assert!(
        reason.contains("the mark at the records folder"),
        "{reason}"
    );
}

/// The same folder with older files in it, for example from a backup.
#[test]
fn restored_records_are_refused() {
    let host = Host::new();
    let mut guard = host
        .start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    guard.raise(prepared(A + 1, 5), true).unwrap();
    drop(guard);
    for older in [timeouts(5), prepared(A + 1, 4), prepared(A, 9)] {
        let reason = refusal(host.start("run", CHOICES, true, older, NOTHING));
        assert!(reason.contains("are older than the mark"), "{reason}");
    }
    for same_or_later in [prepared(A + 1, 5), prepared(A + 2, 0)] {
        host.start("run", CHOICES, true, same_or_later, NOTHING)
            .unwrap();
    }
}

/// After the order RUN holds what this seat already made. Another one would hide it.
#[test]
fn after_the_order_only_the_own_run_goes_on() {
    let host = Host::new();
    let mut guard = host
        .start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    guard.raise(timeouts(3), true).unwrap();
    drop(guard);
    host.folder("run-2");
    let elsewhere = || refusal(host.start("run-2", CHOICES, true, timeouts(3), LIVE));
    let reason = elsewhere();
    let own = host.path("run");
    assert!(reason.contains(own.to_str().unwrap()), "{reason}");
    // A copy of RUN brings its mark along, but that names the first folder.
    let [_, in_run, _] = host.marks();
    fs::copy(in_run, host.path("run-2/cut-run-mark")).unwrap();
    assert!(elsewhere().contains("only with its own RUN"));

    // BOARD is lost or another one. The marks still know the order.
    let again = host
        .start("run", CHOICES, false, timeouts(3), NOTHING)
        .unwrap();
    assert!(again.ordered());
}

/// Other choices for the same A start only if they name the ones that this seat knows. Without
/// that name they are refused before the order and after it, whatever the operator types.
#[test]
fn other_choices_that_replace_nothing_are_refused() {
    let host = Host::new();
    host.start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    for typed in [NOTHING, LIVE, &digits(CHOICES)] {
        let reason = refusal(host.start("run", [8; 32], false, timeouts(3), typed));
        assert!(reason.contains("do not replace them"), "{reason}");
    }
    let host = Host::ordered(timeouts(3));
    for ordered in [false, true] {
        let reason = refusal(host.start("run", [8; 32], ordered, timeouts(3), LIVE));
        assert!(reason.contains("do not replace them"), "{reason}");
    }
}

/// Finding 28, sequence 1, and ruling 50. After the order all four records hold a proposal, and
/// the program had a fault. Before this rule every seat was refused for ever.
///
/// The operator types what is replaced. The live record still decides what the key may sign.
#[test]
fn choices_that_replace_the_known_ones_start_before_and_after_the_order() {
    let new = New::after(&[CHOICES]);
    let proposed = Held {
        proposal: Some(2),
        ..timeouts(3)
    };
    for (host, held, ordered) in [
        (Host::ordered(proposed), proposed, true),
        (Host::ordered(prepared(A + 1, 5)), prepared(A + 1, 5), true),
        (Host::ordered(timeouts(3)), timeouts(3), true),
        (
            {
                let host = Host::new();
                host.start("run", CHOICES, false, timeouts(3), LIVE)
                    .unwrap();
                host
            },
            timeouts(3),
            false,
        ),
    ] {
        for typed in [NOTHING, LIVE, "yes\n", &digits(new.choices)] {
            let reason = refusal(host.replace(&new, held, typed));
            assert!(reason.contains("Nothing was signed"), "{reason}");
        }
        let guard = host.replace(&new, held, &digits(CHOICES)).unwrap();
        assert_eq!(guard.ordered(), ordered);
        drop(guard);
        for mark in host.marks() {
            let found = Mark::parse(&fs::read_to_string(&mark).unwrap()).unwrap();
            assert_eq!(
                (found.choices, found.ordered, found.reached),
                (new.choices, ordered, held)
            );
        }
        // Now they are the choices of this seat, and a restart asks nothing.
        host.replace(&new, held, NOTHING).unwrap();
    }
}

/// What never becomes weaker: with a right chain and the right line, an older record, a copy of the
/// record, another RUN after the order and a run for another A are refused as before.
#[test]
fn a_replacement_does_not_help_a_wrong_record() {
    let new = New::after(&[CHOICES]);
    let typed = digits(CHOICES);
    let host = Host::ordered(prepared(A + 1, 5));
    let reason = refusal(host.replace(&new, prepared(A + 1, 4), &typed));
    assert!(reason.contains("older than the mark"), "{reason}");
    let reason = refusal(host.replace(&new, prepared(A + 4, 0), &typed));
    assert!(reason.contains("beyond the two new blocks"), "{reason}");
    // The records folder is another one with the same content.
    fs::rename(host.path("live"), host.path("old")).unwrap();
    host.seat("live");
    fs::copy(
        host.path("old/records.taira-cut-run"),
        host.path("live/records.taira-cut-run"),
    )
    .unwrap();
    let reason = refusal(host.replace(&new, prepared(A + 1, 5), &typed));
    assert!(reason.contains("a copy, a backup"), "{reason}");

    // RUN is another folder at the same place.
    let host = Host::ordered(prepared(A + 1, 5));
    fs::rename(host.path("run"), host.path("run-1")).unwrap();
    host.folder("run");
    let reason = refusal(host.replace(&new, prepared(A + 1, 5), &typed));
    assert!(reason.contains("only with its own RUN"), "{reason}");
}

/// Ruling 53, point 1. Replaced choices never come back, and two choices never replace the same
/// ones.
///
/// The first refusal is also the case that LOCAL cannot show: the first choices lie there again,
/// and the whole folder `LOCAL/replaced` was removed. Then a start names no earlier link, as in
/// `Host::start`. Only the marks know better.
#[test]
fn the_way_goes_forward_only() {
    let one = [CHOICES];
    let both = [CHOICES, [8; 32]];
    // Another file that also replaces the first choices, and the next link, which names both.
    let [fork, third] = [&one[..], &both[..]].map(|chain| New {
        choices: [7; 32],
        ..New::after(chain)
    });
    for ordered in [false, true] {
        let host = Host::new();
        let mut guard = host
            .start("run", CHOICES, false, timeouts(3), LIVE)
            .unwrap();
        guard.raise(timeouts(3), ordered).unwrap();
        drop(guard);
        host.replace(&New::after(&one), timeouts(3), &digits(CHOICES))
            .unwrap();
        for typed in [NOTHING, LIVE, &digits([8; 32]), &digits(CHOICES)] {
            let back = refusal(host.start("run", CHOICES, ordered, timeouts(3), typed));
            assert!(back.contains("never come back"), "{back}");
            assert!(back.contains("copy both from another seat"), "{back}");
        }
        let reason = refusal(host.replace(&fork, timeouts(3), &digits(CHOICES)));
        assert!(reason.contains("never replace the same ones"), "{reason}");
        host.replace(&third, timeouts(3), &digits([8; 32])).unwrap();
    }
    // A seat that missed the second link can go on with the third one.
    Host::ordered(timeouts(3))
        .replace(&third, timeouts(3), &digits([8; 32]))
        .unwrap();
}

/// Ruling 55 and finding 44. New choices start whatever the record holds: a proposal, a vote, a
/// lock, a certificate or a final block. This program looks at no transaction here. Which block a
/// seat helps is decided in the executor, with the certificate in its hand.
///
/// The number is what the lifetime is asked from: the first block that is not final on this seat.
#[test]
fn new_choices_start_whatever_the_record_holds() {
    let locked = |height| {
        Held {
            lock: Some(1),
            ..timeouts(3)
        }
        .at(height)
    };
    let certified = Held {
        timeout_prepare_qc: Some(1),
        ..timeouts(3)
    };
    let proposed = Held {
        proposal: Some(2),
        ..timeouts(3)
    };
    let asked = RefCell::new(Vec::new());
    let count = |done: usize| -> Result<()> {
        asked.borrow_mut().push(done);
        Ok(())
    };
    let tired = |_: usize| -> Result<()> { Err("expired".into()) };
    // Record, final blocks that were executed again, and how many are final.
    for (held, made, done) in [
        (timeouts(3), 0, 0),
        (proposed, 0, 0),
        (prepared(A + 1, 5), 0, 0),
        (locked(A + 1), 0, 0),
        (certified, 0, 0),
        // The record is ahead of RUN, or RUN is ahead of the record.
        (timeouts(3).at(A + 2), 0, 1),
        (timeouts(3), 1, 1),
        (prepared(A + 2, 0), 1, 1),
        (locked(A + 2), 1, 1),
        (timeouts(0).at(A + 3), 2, 2),
    ] {
        let host = Host::ordered(held);
        let new = New {
            made,
            ready: &count,
            ..New::after(&[CHOICES])
        };
        let ended = New {
            ready: &tired,
            ..new
        };
        // An ended transaction ends the start before the question.
        let before = host.marks().map(|mark| fs::read(mark).unwrap());
        assert_eq!(
            refusal(host.replace(&ended, held, &digits(CHOICES))),
            "expired"
        );
        assert_eq!(host.marks().map(|mark| fs::read(mark).unwrap()), before);
        host.replace(&new, held, &digits(CHOICES)).unwrap();
        assert_eq!(asked.borrow_mut().pop(), Some(done), "{held}");
        // The restart is a plain one. It goes on whatever the clock says.
        host.replace(&ended, held, NOTHING).unwrap();
        assert!(asked.borrow().is_empty());
    }

    // Before the order both are asked at every start, and the answer ends it before the question.
    let first = New {
        ready: &tired,
        ..New::after(&[])
    };
    let host = Host::new();
    assert_eq!(refusal(host.replace(&first, timeouts(3), LIVE)), "expired");
}

/// Finding 45. One mark can be read, but not written any more: its folder is full or read-only.
/// It then names the earlier choices for ever. The seat starts with the new ones, votes, and
/// starts again. Before this rule the second start was refused, because the old mark still named
/// another transaction.
#[cfg(unix)]
#[test]
fn a_mark_that_cannot_follow_never_stops_the_next_start() {
    use std::os::unix::fs::PermissionsExt as _;

    let host = Host::ordered(timeouts(3));
    let folder = host.path("live");
    let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    if fs::write(folder.join("probe"), b"").is_ok() {
        // The superuser writes everywhere, so this case cannot be made.
        mode(0o700);
        return;
    }
    let [beside, in_run, register] = host.marks();
    let old = fs::read(&beside).unwrap();
    let new = New::after(&[CHOICES]);
    let mut guard = host.replace(&new, timeouts(3), &digits(CHOICES)).unwrap();
    let voted = prepared(A + 1, 5);
    let failed = guard.raise(voted, true).unwrap().unwrap();
    assert!(failed.contains("cannot write the mark"), "{failed}");
    drop(guard);
    assert_eq!(fs::read(&beside).unwrap(), old);
    for mark in [&in_run, &register] {
        let found = Mark::parse(&fs::read_to_string(mark).unwrap()).unwrap();
        assert_eq!((found.choices, found.reached), (new.choices, voted));
    }
    for _ in 0..2 {
        assert!(host.replace(&new, voted, NOTHING).unwrap().ordered());
    }
    // The older record that the old mark still allows is refused by the other two.
    let reason = refusal(host.replace(&new, timeouts(3), NOTHING));
    assert!(reason.contains("older than the mark"), "{reason}");
    // The earlier choices stay out, although one mark still names them.
    let back = refusal(host.start("run", CHOICES, true, voted, NOTHING));
    assert!(back.contains("never come back"), "{back}");
    mode(0o700);
    host.replace(&new, voted, NOTHING).unwrap();
    let found = Mark::parse(&fs::read_to_string(&beside).unwrap()).unwrap();
    assert_eq!((found.choices, found.reached), (new.choices, voted));
}

/// Finding 49. The marks of a run after another last old block. Before its order they are no
/// knowledge about this one, so the operator types the line of a first start. After it, or after a
/// vote, this key never signs for another block.
#[test]
fn a_mark_of_another_last_old_block_counts_after_its_order() {
    let elsewhere = |host: &Host, archived: u64, held: Held, typed: &str| {
        let (store, run) = (host.path("store"), host.path("run"));
        let claim = Claim {
            choices: [8; 32],
            // Not even choices that name them as replaced.
            replaced: &[CHOICES],
            archived,
            seat: 1,
            ordered: false,
            made: 0,
            ready: &ready,
            store: &store,
            run: &run,
        };
        Guard::open(host.locks("live", KEY).unwrap(), &claim, held, |_| {
            Ok(typed.to_owned())
        })
    };
    // The old release went on for ten blocks after the first try.
    let later = A + 10;
    let now = timeouts(0).at(later + 1);
    let host = Host::new();
    host.start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    for typed in [NOTHING, &digits(CHOICES)] {
        let reason = refusal(elsewhere(&host, later, now, typed));
        assert!(reason.contains("the typed line is another one"), "{reason}");
    }
    let guard = elsewhere(&host, later, now, LIVE).unwrap();
    assert!(!guard.ordered());
    drop(guard);
    for mark in host.marks() {
        let found = Mark::parse(&fs::read_to_string(mark).unwrap()).unwrap();
        assert_eq!((found.archived, found.reached), (later, now));
    }

    let host = Host::ordered(timeouts(3));
    let before = host.marks().map(|mark| fs::read(mark).unwrap());
    for typed in [NOTHING, LIVE, &digits(CHOICES)] {
        let reason = refusal(elsewhere(&host, later, now, typed));
        assert!(reason.contains("another last old block"), "{reason}");
    }
    assert_eq!(host.marks().map(|mark| fs::read(mark).unwrap()), before);
    // No order is in the marks, but the record shows a vote for a new block.
    let host = Host::new();
    host.start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    let reason = refusal(elsewhere(&host, later, prepared(later + 1, 0), LIVE));
    assert!(reason.contains("another last old block"), "{reason}");
}

/// Finding 33. After the order one lost place does not stop a seat, also when it starts again.
/// Before the order, and with two lost places, it does.
#[test]
fn one_unusable_mark_stops_a_start_only_before_the_order() {
    for (held, ordered) in [(timeouts(3), true), (prepared(A + 1, 5), false)] {
        let host = Host::new();
        let mut guard = host
            .start("run", CHOICES, false, timeouts(3), LIVE)
            .unwrap();
        guard.raise(held, ordered).unwrap();
        drop(guard);
        let [beside, in_run, register] = host.marks();
        for bad in [&beside, &register] {
            fs::write(bad, b"damaged").unwrap();
            let mut guard = host.start("run", CHOICES, true, held, NOTHING).unwrap();
            assert!(guard.ordered());
            // The damaged file stays as it is, and the others follow the record.
            assert_eq!(guard.raise(prepared(A + 1, 6), true).unwrap(), None);
            drop(guard);
            assert_eq!(fs::read(bad).unwrap(), b"damaged");
            let run = Mark::parse(&fs::read_to_string(&in_run).unwrap()).unwrap();
            assert_eq!(run.reached, prepared(A + 1, 6));
            // The next case begins anew.
            for mark in host.marks() {
                fs::remove_file(mark).unwrap();
            }
            let mut guard = host
                .start("run", CHOICES, false, timeouts(3), LIVE)
                .unwrap();
            guard.raise(held, ordered).unwrap();
        }
        // The mark in RUN is the one that cannot be missed.
        let good = fs::read(&in_run).unwrap();
        fs::write(&in_run, b"damaged").unwrap();
        let reason = refusal(host.start("run", CHOICES, true, held, NOTHING));
        assert!(reason.contains("only with its own RUN"), "{reason}");
        fs::write(&in_run, good).unwrap();
        for bad in [&beside, &register] {
            fs::write(bad, b"damaged").unwrap();
        }
        let reason = refusal(host.start("run", CHOICES, true, held, NOTHING));
        assert!(reason.contains("Do not remove it"), "{reason}");
    }

    // BOARD alone knows the order. Then all three marks must be good.
    let host = Host::new();
    host.start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    let [beside, _, _] = host.marks();
    fs::write(&beside, b"damaged").unwrap();
    for ordered in [false, true] {
        let reason = refusal(host.start("run", CHOICES, ordered, timeouts(3), LIVE));
        assert!(reason.contains("Do not remove it"), "{reason}");
    }
}

/// The register of this host cannot be used: another account made it. This stops a seat only
/// before the order. A lock that somebody holds stops it always.
#[test]
fn a_register_that_is_not_usable_stops_a_seat_only_before_the_order() {
    let host = Host::ordered(prepared(A + 1, 5));
    let [_, _, register] = host.marks();
    fs::remove_dir_all(host.path("register")).unwrap();
    fs::write(host.path("register"), b"no folder").unwrap();
    host.start("run", CHOICES, false, prepared(A + 1, 5), NOTHING)
        .unwrap();
    assert!(!register.exists());

    let new = Host::new();
    fs::write(new.path("register"), b"no folder").unwrap();
    let reason = refusal(new.start("run", CHOICES, false, timeouts(3), LIVE));
    assert!(reason.contains("private register of this host"), "{reason}");
}

/// Finding 32. All four RUN are lost, for example with a disk. Each seat still has the block and a
/// mark beside its records. The four decide to go on, and one copy of that mark into a new RUN at
/// the same place is enough.
#[test]
fn a_lost_run_comes_back_with_the_mark_beside_the_records() {
    let held = prepared(A + 1, 5);
    let host = Host::ordered(held);
    let [beside, in_run, _] = host.marks();
    fs::remove_dir_all(host.path("run")).unwrap();
    host.folder("run");
    let reason = refusal(host.start("run", CHOICES, true, held, NOTHING));
    assert!(reason.contains("only with its own RUN"), "{reason}");
    fs::copy(beside, in_run).unwrap();
    assert!(
        host.start("run", CHOICES, true, held, NOTHING)
            .unwrap()
            .ordered()
    );
}

/// `check` has no key. It sees the order only in RUN.
#[test]
fn the_mark_in_run_tells_check_about_the_order() {
    for (held, ordered, wanted) in [
        (timeouts(3), false, false),
        (timeouts(3), true, true),
        (prepared(A + 1, 5), false, true),
    ] {
        let host = Host::new();
        let run = PrivateDirectory::open(host.path("run")).unwrap();
        assert!(!ordered_in(&run, A));
        let mut guard = host
            .start("run", CHOICES, false, timeouts(3), LIVE)
            .unwrap();
        guard.raise(held, ordered).unwrap();
        assert_eq!(ordered_in(&run, A), wanted);
        assert!(!ordered_in(&run, A + 1));
        fs::write(host.path("run/cut-run-mark"), b"damaged").unwrap();
        assert!(!ordered_in(&run, A));
    }
}

/// Without any mark, votes in the record and an order on BOARD come from somewhere else.
#[test]
fn an_order_or_a_vote_without_a_mark_is_refused() {
    let host = Host::new();
    for (ordered, held) in [(true, timeouts(3)), (false, prepared(A + 1, 0))] {
        let reason = refusal(host.start("run", CHOICES, ordered, held, LIVE));
        assert!(reason.contains("there is no mark"), "{reason}");
    }
    for mark in host.marks() {
        assert!(!mark.exists(), "{}", mark.display());
    }
}

/// The new node signs with the same records after the cut.
#[test]
fn records_of_the_new_node_are_refused() {
    let host = Host::new();
    let mut guard = host
        .start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    // The run itself ends with timeouts at A+3.
    let last = Held {
        height: A + 3,
        ..timeouts(0)
    };
    guard.raise(last, true).unwrap();
    drop(guard);
    host.start("run", CHOICES, true, last, NOTHING).unwrap();
    for later in [prepared(A + 3, 0), prepared(A + 4, 0)] {
        let reason = refusal(host.start("run", CHOICES, true, later, NOTHING));
        assert!(reason.contains("beyond the two new blocks"), "{reason}");
    }
}

#[test]
fn the_marks_follow_the_record_and_never_go_back() {
    let host = Host::new();
    let mut guard = host
        .start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    guard.raise(prepared(A + 1, 7), true).unwrap();
    // A later call without the order does not forget it.
    guard.raise(prepared(A + 1, 8), false).unwrap();
    for mark in host.marks() {
        let found = Mark::parse(&fs::read_to_string(&mark).unwrap()).unwrap();
        assert_eq!((found.reached, found.ordered), (prepared(A + 1, 8), true));
    }
    let reason = refusal(guard.raise(prepared(A + 1, 6), true));
    assert!(reason.contains("went back"), "{reason}");
    assert_eq!(guard.mark.reached, prepared(A + 1, 8));
}

/// Each mark alone is enough, and a lost one comes back.
#[test]
fn a_lost_mark_is_written_again_and_a_damaged_one_is_refused() {
    let host = Host::new();
    let mut guard = host
        .start("run", CHOICES, false, timeouts(3), LIVE)
        .unwrap();
    guard.raise(timeouts(4), false).unwrap();
    drop(guard);
    let [beside, _, register] = host.marks();
    for lost in [&beside, &register] {
        fs::remove_file(lost).unwrap();
        let reason = refusal(host.start("run", CHOICES, false, timeouts(3), LIVE));
        assert!(reason.contains("older than the mark"), "{reason}");
        host.start("run", CHOICES, false, timeouts(4), NOTHING)
            .unwrap();
        assert!(lost.exists());
    }
    fs::write(&register, b"taira-cut-mark-v1\n").unwrap();
    let reason = refusal(host.start("run", CHOICES, false, timeouts(4), LIVE));
    assert!(reason.contains("Do not remove it"), "{reason}");
}

#[test]
fn a_mark_reads_back_and_another_form_is_refused() {
    let mark = Mark {
        choices: CHOICES,
        archived: A,
        seat: 4,
        records: Identity {
            records: 11,
            chain: 12,
            born: 13,
        },
        id: 14,
        ordered: true,
        reached: Held {
            proposal: Some(0),
            timeout_certificate: Some(2),
            ..prepared(A + 1, 3)
        },
        run: PathBuf::from("/a folder/run"),
    };
    let text = mark.text().unwrap();
    assert_eq!(Mark::parse(&text).unwrap(), mark);
    for (from, to) in [
        ("v1", "v2"),
        ("seat 4", "seat 04"),
        ("seat 4", "seat  4"),
        ("ordered true", "ordered yes"),
        ("records 11 12 13", "records 11 12"),
        (" - ", " "),
    ] {
        assert!(text.contains(from), "{from}");
        assert!(Mark::parse(&text.replacen(from, to, 1)).is_err(), "{to}");
    }
    assert!(Mark::parse(&(text + "more\n")).is_err());
}

#[test]
fn a_fresh_copy_shows_its_age() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(3 * 86_400 + 2 * 3_600 + 60);
    assert_eq!(age(1, now), "3 days, 2 hours and 0 minutes ago");
    assert!(age(0, now).contains("does not tell"));
    assert!(age(u64::from(u32::MAX), now).contains("in the future"));
}

/// What one start through [`enter`] meets.
#[derive(Clone, Copy)]
struct Steps {
    /// How many final blocks were executed again, or why one was refused.
    blocks: std::result::Result<usize, &'static str>,
    held: Held,
    /// Whether the record allows a rollback.
    rollback: bool,
    ordered: bool,
    /// Whether the steps after the order take the State of this seat.
    takes: std::result::Result<(), &'static str>,
    log: std::result::Result<(), &'static str>,
}

/// A seat that writes down what is asked of it.
struct Desk<'a> {
    host: &'a Host,
    steps: Steps,
    said: &'a RefCell<Vec<&'static str>>,
}

impl Signer for Desk<'_> {
    fn number(&self) -> usize {
        1
    }
    fn locks(&self) -> Result<Locks> {
        self.said.borrow_mut().push("locks");
        self.host.locks("live", KEY)
    }
    fn held(&self, archived: u64) -> Result<Held> {
        assert_eq!(archived, A);
        self.said.borrow_mut().push("record");
        Ok(self.steps.held)
    }
    fn only_timeouts(&self, archived: u64) -> Result<()> {
        assert_eq!(archived, A);
        self.said.borrow_mut().push("rollback");
        if self.steps.rollback {
            Ok(())
        } else {
            Err("no rollback".into())
        }
    }
}

impl Host {
    /// One start with everything around the guard. Returns the steps in their order too.
    fn enter(&self, steps: Steps) -> (Result<Guard>, Vec<&'static str>) {
        let said = RefCell::new(Vec::new());
        let say = |step| said.borrow_mut().push(step);
        let (store, run) = (self.path("store"), self.path("run"));
        let claim = Claim {
            choices: CHOICES,
            replaced: &[],
            archived: A,
            seat: 0,
            ordered: steps.ordered,
            made: 0,
            ready: &ready,
            store: &store,
            run: &run,
        };
        let entered = enter(
            &claim,
            || {
                say("blocks");
                steps.blocks.map_err(Into::into)
            },
            || {
                say("key");
                Ok(Desk {
                    host: self,
                    steps,
                    said: &said,
                })
            },
            |_| {
                say("question");
                Ok(LIVE.to_owned())
            },
            || {
                say("size");
                steps.takes.map_err(Into::into)
            },
            || {
                say("log");
                steps.log.map_err(Into::into)
            },
        )
        .map(|(_, guard)| guard);
        (entered, said.into_inner())
    }
}

/// Ruling 53, point 2, and finding 42. A corrected program executes the certified A+1 again. If it
/// gets another result, nobody reads the key, and no mark says that this seat took part.
#[test]
fn a_refused_final_block_ends_the_start_before_the_key() {
    for host in [Host::new(), Host::ordered(prepared(A + 2, 5))] {
        let before = host.marks().map(|mark| fs::read(mark).ok());
        let (entered, said) = host.enter(Steps {
            blocks: Err("another result"),
            held: prepared(A + 2, 5),
            rollback: true,
            ordered: true,
            takes: Ok(()),
            log: Ok(()),
        });
        assert!(refusal(entered).contains("another result"));
        assert_eq!(said, ["blocks"]);
        assert_eq!(host.marks().map(|mark| fs::read(mark).ok()), before);
    }
}

/// Finding 42. The steps before the first signature, in their order. The question names seat 1,
/// so the number of the seat reaches the guard.
#[test]
fn a_start_goes_through_every_step_in_its_order() {
    let first = Steps {
        blocks: Ok(0),
        held: timeouts(3),
        rollback: true,
        ordered: false,
        takes: Ok(()),
        log: Ok(()),
    };
    let host = Host::new();
    let (entered, said) = host.enter(first);
    assert!(!entered.unwrap().ordered());
    let all = [
        "blocks", "key", "locks", "record", "question", "rollback", "size", "log",
    ];
    assert_eq!(said, all);
    for mark in host.marks() {
        assert!(mark.exists(), "{}", mark.display());
    }

    // Before the order each of them can refuse.
    let no_rollback = Steps {
        rollback: false,
        ..first
    };
    let (entered, said) = Host::new().enter(no_rollback);
    assert!(refusal(entered).contains("no rollback"));
    assert_eq!(said, all[..6]);
    // Ruling 75. The seat has signed nothing, and the old release can still go on.
    let too_large = Steps {
        takes: Err("too large"),
        ..first
    };
    let (entered, said) = Host::new().enter(too_large);
    assert!(refusal(entered).contains("too large"));
    assert_eq!(said, all[..7]);
    let no_log = Steps {
        log: Err("no log"),
        ..first
    };
    assert!(refusal(Host::new().enter(no_log).0).contains("no log"));
    // The number of final blocks reaches the guard.
    let block = Steps {
        blocks: Ok(1),
        ..first
    };
    let reason = refusal(Host::new().enter(block).0);
    assert!(reason.contains("RUN holds new blocks"), "{reason}");

    // After the order a vote is right, whatever `finish` takes, and nobody waits for a log.
    let later = Steps {
        blocks: Ok(1),
        held: prepared(A + 1, 5),
        rollback: false,
        ordered: true,
        takes: Err("too large"),
        log: Err("no log"),
    };
    let (entered, said) = Host::ordered(prepared(A + 1, 5)).enter(later);
    assert!(entered.unwrap().ordered());
    assert_eq!(said, ["blocks", "key", "locks", "record", "size", "log"]);
}
