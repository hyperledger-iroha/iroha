//! What people state about the tests of one release. Operation 1 binds the SHA-256 of this file,
//! and operation 2 binds the file of its own programs.
//!
//! No program can know that a test ran, or that a reviewer read something. So the file is not a
//! proof and must not look like one. The importer compares the release that it names, and prints
//! every line for the four validators, who judge it before they sign operation 1.
//!
//! ```text
//! taira-runtime-evidence:v1
//! commit COMMIT
//! image SHA256 of iroha3d_taira
//! record SHA256 of result.json, which names all other programs
//! definitions SHA256 of runtime-definitions.norito
//! rehearsal NAME HEIGHT SHA256 of the State that was converted passed log=SHA256
//! ran NAME passed=N failed=0 ignored=N log=SHA256
//! not-run NAME REASON
//! reviewed-by NAME SHA256 of the review
//! ```
//!
//! The first five lines stand once. The other kinds follow in this order, each sorted by its
//! name. [`NAMES`] lists every name. Each one stands in the file exactly once, in its own kind or
//! as `not-run`, so a group that somebody forgot cannot look like one that does not exist. A
//! group with ignored tests needs one more line, `not-run NAME:ignored REASON`. The runtime
//! selection is no line, because it contains the height A+1 and the tests ran before.
use super::{Path, Release, Result, read, release, sha};
use iroha_adoption_import::taira_cut::replaced::{EVIDENCE_FILE as FILE, EVIDENCE_LIMIT as LIMIT};
use std::{collections::BTreeMap, str};

const MOST_LINES: usize = 200;
const MOST_COLUMNS: usize = 200;
/// Ending of the name in the line that explains ignored tests of a group.
const IGNORED: &str = ":ignored";

/// The kinds of statements in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Rehearsal,
    Ran,
    NotRun,
    Reviewed,
}

/// Everything that the file must speak about.
///
/// A name of [`Kind::Ran`] is one table of the test runs: the parts of the first stage as
/// `lane_tests.py` names them, and those of the second stage as `stage2_tests.py` does. A new
/// part there needs a new name here.
const NAMES: [(Kind, &str); 27] = [
    // The conversion of a captured State, and four seats that vote under a test chain.
    (Kind::Rehearsal, "four-seat-votes"),
    (Kind::Rehearsal, "state-conversion"),
    (Kind::Ran, "chain"),
    (Kind::Ran, "commission"),
    (Kind::Ran, "lanes"),
    (Kind::Ran, "launcher"),
    (Kind::Ran, "limits"),
    (Kind::Ran, "migration"),
    (Kind::Ran, "race"),
    (Kind::Ran, "s2-append"),
    (Kind::Ran, "s2-commission"),
    (Kind::Ran, "s2-conversion-proof"),
    (Kind::Ran, "s2-cut-run"),
    (Kind::Ran, "s2-cut-source"),
    (Kind::Ran, "s2-history"),
    (Kind::Ran, "s2-money"),
    (Kind::Ran, "s2-multisig"),
    (Kind::Ran, "s2-neighbours"),
    (Kind::Ran, "s2-open-rows"),
    (Kind::Ran, "s2-settings"),
    (Kind::Ran, "s2-stakes"),
    (Kind::Ran, "s2-state"),
    (Kind::Ran, "s2-status"),
    (Kind::Ran, "s2-trust-root"),
    // The independent reviews: the votes of the run, the signatures, the converted State.
    (Kind::Reviewed, "consensus"),
    (Kind::Reviewed, "signing"),
    (Kind::Reviewed, "state"),
];

/// A file of the fixed form that names this release.
#[derive(Debug)]
pub(super) struct Evidence {
    sha256: [u8; 32],
    release: Vec<String>,
    not_run: Vec<String>,
    stated: Vec<String>,
}

/// One line after the first five.
struct Statement<'a> {
    kind: Kind,
    name: &'a str,
    ignored: u64,
}

/// Read one statement.
fn statement(line: &str) -> std::result::Result<Statement<'_>, &'static str> {
    const FORM: &str = "is not one of the known statements";
    let digest = |text: &str| {
        text.len() == 64
            && text
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    };
    let logged = |text: &str| text.strip_prefix("log=").is_some_and(digest);
    let number = |text: &str| {
        let number: u64 = text.parse().map_err(|_| FORM)?;
        if number.to_string() == text {
            Ok(number)
        } else {
            Err(FORM)
        }
    };
    let count = |text: &str, name: &str| number(text.strip_prefix(name).ok_or(FORM)?);
    let words: Vec<&str> = line.split(' ').collect();
    if words.iter().any(|word| word.is_empty()) {
        return Err(FORM);
    }
    let mut ignored_tests = 0;
    let (kind, name) = match words.as_slice() {
        ["rehearsal", name, height, state, end, log] if digest(state) && logged(log) => {
            number(height)?;
            match *end {
                "passed" => (Kind::Rehearsal, *name),
                "failed" => return Err("is a failed rehearsal"),
                _ => return Err(FORM),
            }
        }
        ["ran", name, passed, failed, ignored, log] if logged(log) => {
            ignored_tests = count(ignored, "ignored=")?;
            if count(failed, "failed=")? != 0 {
                return Err("has a failed test");
            }
            // A filter that matches nothing also ends without a failure.
            if count(passed, "passed=")? == 0 {
                return Err("ran no test");
            }
            (Kind::Ran, *name)
        }
        ["not-run", name, _, ..] => (Kind::NotRun, *name),
        ["reviewed-by", name, review] if digest(review) => (Kind::Reviewed, *name),
        _ => return Err(FORM),
    };
    let wanted = NAMES.iter().find(|(_, known)| *known == name);
    let known = match (kind, wanted) {
        // The line about ignored tests of a group that has tests.
        (Kind::NotRun, None) => name
            .strip_suffix(IGNORED)
            .is_some_and(|group| NAMES.contains(&(Kind::Ran, group))),
        (Kind::NotRun, Some(_)) => true,
        (kind, Some((own, _))) => kind == *own,
        (_, None) => false,
    };
    if !known {
        return Err("has a name that is not in the fixed list");
    }
    Ok(Statement {
        kind,
        name,
        ignored: ignored_tests,
    })
}

/// Every name once, and one more line for each group with ignored tests.
fn complete(given: &BTreeMap<&str, Statement<'_>>) -> Result<()> {
    for (kind, name) in [
        (Kind::Rehearsal, "rehearsal"),
        (Kind::Ran, "ran"),
        (Kind::Reviewed, "reviewed-by"),
    ] {
        if !given.values().any(|statement| statement.kind == kind) {
            return Err(format!("{FILE} has no line `{name}`").into());
        }
    }
    let missing: Vec<&str> = NAMES
        .iter()
        .map(|(_, name)| *name)
        .filter(|name| !given.contains_key(name))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{FILE} says nothing about: {}. What did not run needs a line `not-run NAME REASON`",
            missing.join(", ")
        )
        .into());
    }
    for (_, name) in NAMES {
        let explained = given.contains_key(format!("{name}{IGNORED}").as_str());
        let ignored = given.get(name).map_or(0, |statement| statement.ignored);
        if ignored > 0 && !explained {
            return Err(format!(
                "{FILE}: {name} has {ignored} ignored tests and no line `not-run {name}{IGNORED} \
                 REASON`"
            )
            .into());
        }
        if ignored == 0 && explained {
            return Err(format!(
                "{FILE}: the line `not-run {name}{IGNORED}` explains no ignored test"
            )
            .into());
        }
    }
    Ok(())
}

impl Evidence {
    /// The exact file of this seat.
    pub(super) fn file(local: &Path) -> Result<Vec<u8>> {
        read(&local.join(FILE), LIMIT).map_err(|error| format!("{FILE}: {error}").into())
    }

    /// Compare the complete file with the reviewed release that it must name.
    pub(super) fn open(bytes: &[u8], release: &[u8]) -> Result<Self> {
        Self::check(bytes, &release::decode(release)?)
    }

    fn check(bytes: &[u8], release: &Release) -> Result<Self> {
        let text = str::from_utf8(bytes)?
            .strip_suffix('\n')
            .ok_or_else(|| format!("{FILE} does not end with a line break"))?;
        let lines: Vec<&str> = text.split('\n').collect();
        if lines.len() > MOST_LINES
            || lines.iter().any(|line| {
                line.len() > MOST_COLUMNS || !line.bytes().all(|c| matches!(c, b' '..=b'~'))
            })
        {
            return Err(format!("{FILE} is not a short text of printable characters").into());
        }
        let head = release.evidence_head();
        let expected: Vec<&str> = head.lines().collect();
        let (own, statements) = lines
            .split_at_checked(expected.len())
            .ok_or_else(|| format!("{FILE} is incomplete"))?;
        for (found, expected) in own.iter().zip(&expected) {
            if found != expected {
                return Err(format!(
                    "{FILE} describes another release: found `{found}`, expected `{expected}`"
                )
                .into());
            }
        }
        let mut before = None;
        let mut given = BTreeMap::new();
        let (mut not_run, mut stated) = (Vec::new(), Vec::new());
        for line in statements {
            let refused = |reason: &str| format!("{FILE}: the line `{line}` {reason}");
            let statement = statement(line).map_err(refused)?;
            let key = Some((statement.kind, statement.name));
            if statement.kind == Kind::NotRun {
                not_run.push((*line).to_owned());
            } else {
                stated.push((*line).to_owned());
            }
            // One group of tests cannot be in both lists.
            if given.insert(statement.name, statement).is_some() {
                return Err(refused("repeats a name").into());
            }
            if before >= key {
                return Err(refused("is not in the fixed order").into());
            }
            before = key;
        }
        complete(&given)?;
        Ok(Self {
            sha256: sha(bytes),
            release: expected[1..]
                .iter()
                .map(|line| (*line).to_owned())
                .collect(),
            not_run,
            stated,
        })
    }

    /// The value that operation 1 binds as "Test evidence", and operation 2 for its programs.
    pub(super) const fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// What did not run, for the page of operation 2.
    pub(super) fn not_run(&self) -> Vec<String> {
        if self.not_run.is_empty() {
            return vec!["  They name no test that was not run.".to_owned()];
        }
        indented(&self.not_run)
    }

    /// Every line of the file for the page of operation 1. What was not run comes first.
    pub(super) fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            "Stated by the people who tested this release, not checked by this program".to_owned(),
        ];
        lines.extend(self.not_run());
        lines.extend(indented(&self.stated));
        lines.push("Compared with the release by this program".to_owned());
        lines.extend(indented(&self.release));
        lines
    }
}

fn indented(lines: &[String]) -> Vec<String> {
    lines.iter().map(|line| format!("  {line}")).collect()
}

/// A complete file for the release of [`release::example`], for the tests of the pages. Only one
/// group ran, and the reasons are invented.
#[cfg(test)]
pub(super) fn example(release: &[u8]) -> Vec<u8> {
    use std::fmt::Write as _;

    let release: Release = release::decode(release).unwrap();
    let mut text = release.evidence_head();
    let digest = "a1".repeat(32);
    let mut not_run = String::new();
    for (kind, name) in NAMES {
        if kind == Kind::Ran && name != "chain" {
            writeln!(not_run, "not-run {name} no machine").unwrap();
        }
    }
    text.push_str(&format!(
        "rehearsal four-seat-votes 22508 {digest} passed log={digest}\n\
         rehearsal state-conversion 22508 {digest} passed log={digest}\n\
         ran chain passed=7 failed=0 ignored=0 log={digest}\n\
         {not_run}\
         reviewed-by consensus {digest}\n\
         reviewed-by signing {digest}\n\
         reviewed-by state {digest}\n"
    ));
    text.into_bytes()
}

#[cfg(test)]
#[path = "evidence/tests.rs"]
mod tests;
