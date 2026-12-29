//! Join the shared policy settings into the configuration file of one stopped seat.
//!
//! The four seats must agree on every setting that enters the State root. `policy.toml` is
//! their one source: `[gov]`, `[nexus]` without `[nexus.storage]`, and `[oracle]` if it is set.
//! `seat-config` replaces exactly these tables of a seat's file by the text of `policy.toml` and
//! removes `genesis.file`, which this release refuses for the original network. Comments and
//! blank lines inside these tables, and between two of them that are neighbours, go with them.
//! The file is replaced by a rename in its own folder, so a reader sees the old file or the new
//! one. A second run changes nothing.
//!
//! This release writes account addresses in another form and refuses the old one. So the command
//! also gives every old address in the joined file its new text, from the table of the converter
//! ([`accounts`]), and removes the frame limits of the old Taira profile, with which this release
//! does not start. Every other byte stays. The report names each setting that changed. Before
//! anything is written, the finished file goes through the node's own parser and start checks,
//! and the folders for lane manifests that it names must be those that `policy-sections` made
//! ([`check`]).
//!
//! The old release needs the old file again if the cut is rolled back. So the caller names a
//! backup. The command makes it if it is not there, and nothing is replaced before the backup
//! holds the old file and is synced. The backup is a second copy of the keys in that file, so
//! every run that ends while a file is there says in its last line what it is. Only the run that
//! made the copy says that it must be removed: no other file is this command's to judge.
//!
//! One process handles one seat, so none holds the keys of two. No message repeats a setting.
//! Messages do name files.

use super::{
    policy_sections::{POLICIES, node_view, print_out, read_request, say, withhold_panic_message},
    seat::is_original,
    *,
};
use iroha_config_base::toml::MAX_TOML_SOURCE_BYTES;
use iroha_fs::AtomicWriteStep;
use sha2::{Digest as _, Sha256};
use std::{
    cell::Cell,
    fs::{self, File},
    ops::Range,
    path::PathBuf,
};

#[path = "seat_config_accounts.rs"]
pub(super) mod accounts;
#[path = "seat_config_check.rs"]
mod check;
#[cfg(test)]
#[path = "seat_config_template.rs"]
pub(super) mod template;

use accounts::Addresses;

/// The settings of the State root live in these tables, `nexus.storage` excepted.
const SHARED: [&str; 3] = ["gov", "nexus", "oracle"];

/// Fresh names to try for the temporary file.
const ATTEMPTS: u32 = 16;

/// How the names of the writer's temporary files begin.
const UNFINISHED: &str = ".iroha-fs-";

#[derive(Parser)]
#[command(
    name = "seat-config",
    about = "Put the shared policy tables and the new account addresses into the configuration file of one stopped original Taira seat, and check that this release starts with the result. Prints the names of the settings that change, but no value, and opens no key file."
)]
struct Request {
    /// The shared file: `[gov]`, `[nexus]` without `[nexus.storage]`, and `[oracle]` if set.
    #[arg(long)]
    policy: PathBuf,
    /// The copy of the seat's old file that a rollback needs. If nothing has this name, the
    /// command copies the file there, with its owner and mode, before it replaces it. An existing
    /// copy must hold the old file and be no link. Name the same one in every run for this seat,
    /// in a folder for the copies: not in a seat's folder, and not with the name `live.toml`.
    /// The copy holds the seat's keys: remove it after the cut is confirmed or a rollback is done.
    #[arg(long)]
    backup: PathBuf,
    /// The converter's table `addresses.tsv`, with the old and the new text of every account.
    /// Needed if the seat's file or the policy file has an address of the old release.
    #[arg(long, value_name = "TABLE")]
    addresses: Option<PathBuf>,
    /// What `policy-sections --addresses` printed for this seat's old file. The finished file
    /// must give the same digests, its folders for lane manifests included. Needed if the policy
    /// file names such a folder. The four seats read the same one, by its absolute path.
    #[arg(long, value_name = "OUTPUT")]
    sections: Option<PathBuf>,
    /// The seat's own configuration file. It is replaced.
    config: PathBuf,
}

/// A step of the write of one of the two files. `Published` says that the file is in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Backup(AtomicWriteStep),
    Seat(AtomicWriteStep),
}

/// Why a run ended without success. The two cases leave different files behind.
#[derive(Debug)]
enum Stopped {
    /// This run left the seat's file alone.
    Refused(io::Error),
    /// The new text is in place, and nobody knows whether it survives a power cut.
    NotSynced(io::Error),
}

impl From<io::Error> for Stopped {
    fn from(reason: io::Error) -> Self {
        Self::Refused(reason)
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(
                text,
                "Seat configuration refused ({reason}). This command did not change the seat's file"
            ),
            Self::NotSynced(reason) => write!(
                text,
                "The seat's file holds the new text, but a later step failed \
                 ({reason}). A power cut could still bring the old file back. Run the same \
                 command again before any other step"
            ),
        }
    }
}

/// Whole lines of a file that hold one table header, or one setting with its value.
struct Statement {
    lines: Range<usize>,
    /// The table of the last header. Empty before the first one.
    table: Vec<String>,
    /// The name below that table. Empty for the header itself.
    setting: Vec<String>,
}

impl Statement {
    /// Whether these lines belong to a table that `policy.toml` replaces.
    fn is_shared(&self) -> bool {
        let mut names = self.table.iter().map(String::as_str);
        match (names.next(), names.next()) {
            (Some("nexus"), Some("storage")) | (None, _) => false,
            (Some(first), _) => SHARED.contains(&first),
        }
    }

    fn is_genesis_file(&self) -> bool {
        [self.table.as_slice(), self.setting.as_slice()].concat() == ["genesis", "file"]
    }
}

fn parse(text: &str) -> io::Result<toml::Table> {
    // The parser's own message would show the line.
    text.parse().map_err(|_| refused("the file is not TOML"))
}

/// The dotted name that a statement sets, read by the TOML parser from that statement alone.
fn name_of(statement: &str) -> io::Result<Vec<String>> {
    let parsed = parse(statement)?;
    let mut name = Vec::new();
    let mut table = Some(&parsed);
    while let Some((part, value)) = table
        .filter(|table| table.len() == 1)
        .and_then(|table| table.iter().next())
    {
        name.push(part.clone());
        table = value.as_table();
    }
    Ok(name)
}

/// Length of the string that starts here, quotes included.
fn string_length(text: &[u8]) -> Option<usize> {
    let quote = *text.first()?;
    let long = text.starts_with(&[quote; 3]);
    let mut at = if long { 3 } else { 1 };
    loop {
        let byte = *text.get(at)?;
        if byte == b'\\' && quote == b'"' {
            at += 2;
        } else if byte == quote && !long {
            return Some(at + 1);
        } else if byte == quote && text[at..].starts_with(&[quote; 3]) {
            // One or two quotes may stand directly before the closing three.
            let run = text[at..].iter().take(5).take_while(|next| **next == quote);
            return Some(at + run.count());
        } else {
            at += 1;
        }
    }
}

/// Length of the statement that starts here, up to and with its line break. Line breaks inside
/// a string, an array or an inline table do not end it.
fn statement_length(text: &[u8]) -> Option<usize> {
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(byte) = text.get(at) {
        match byte {
            b'\n' if depth == 0 => return Some(at + 1),
            b'"' | b'\'' => {
                at += string_length(&text[at..])?;
                continue;
            }
            b'#' => {
                let rest = &text[at..];
                at += rest
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .unwrap_or(rest.len());
                continue;
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        at += 1;
    }
    (depth == 0).then_some(at)
}

/// Split a file into its statements. Blank lines and comment lines belong to none.
fn statements(text: &str) -> io::Result<Vec<Statement>> {
    let mut found = Vec::new();
    let mut table = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let rest = &text[start..];
        let first = rest.trim_start_matches([' ', '\t']);
        if first.is_empty() || first.starts_with(['\n', '\r', '#']) {
            start += rest.find('\n').map_or(rest.len(), |end| end + 1);
            continue;
        }
        let length = statement_length(rest.as_bytes())
            .ok_or_else(|| refused("a line of the file cannot be read"))?;
        let mut setting = name_of(&rest[..length])?;
        if first.starts_with('[') {
            table = std::mem::take(&mut setting);
        }
        found.push(Statement {
            lines: start..start + length,
            table: table.clone(),
            setting,
        });
        start += length;
    }
    Ok(found)
}

/// The checked content of `policy.toml`.
struct Policy<'a> {
    /// From the first header to the last setting.
    text: &'a str,
    tables: toml::Table,
}

fn read_policy(text: &str) -> io::Result<Policy<'_>> {
    let tables = parse(text).map_err(|_| refused("the policy file is not TOML"))?;
    let lines = statements(text)?;
    let is_table = |name: &str| tables.get(name).is_some_and(toml::Value::is_table);
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Err(refused("the policy file is empty"));
    };
    if !is_table("gov")
        || !is_table("nexus")
        || (tables.contains_key("oracle") && !is_table("oracle"))
        || !tables.keys().all(|name| SHARED.contains(&name.as_str()))
        || tables["nexus"].get("storage").is_some()
        || first.table.is_empty()
    {
        return Err(refused(
            "the policy file must hold exactly [gov], [nexus] without storage, and [oracle] if set",
        ));
    }
    Ok(Policy {
        text: &text[first.lines.start..last.lines.end],
        tables,
    })
}

/// Refuse a file whose other settings do not fit the encoding cut. They are not changed here,
/// because each of them needs a decision.
fn check_seat(seat: &toml::Table) -> io::Result<()> {
    let setting = |path: &[&str]| {
        let (first, rest) = path.split_first()?;
        rest.iter()
            .try_fold(seat.get(*first)?, |value, name| value.get(*name))
    };
    if setting(&["chain"]).and_then(toml::Value::as_str) != Some(TAIRA_CHAIN_ID_V1) {
        return Err(refused("chain is not that of the original Taira network"));
    }
    let network = setting(&["genesis", "expected_hash"])
        .and_then(toml::Value::as_str)
        .and_then(|literal| literal.parse::<NetworkId>().ok());
    if !network.is_some_and(is_original) {
        return Err(refused(
            "genesis.expected_hash is not that of the original Taira network",
        ));
    }
    if setting(&["genesis", "public_key"]).is_none() {
        return Err(refused("genesis.public_key is missing"));
    }
    if setting(&["snapshot", "upgrade_checkpoint"]).is_none() {
        return Err(refused("snapshot.upgrade_checkpoint is missing"));
    }
    let text = |path: &[&str], default: &'static str| {
        setting(path).map_or(Some(default), toml::Value::as_str)
    };
    if !matches!(
        text(&["snapshot", "mode"], "read_write"),
        Some("read_write" | "readonly")
    ) {
        return Err(refused("snapshot.mode does not allow a restore"));
    }
    if text(&["kura", "init_mode"], "strict") != Some("strict") {
        return Err(refused("kura.init_mode is not strict"));
    }
    let inrou = setting(&["soracloud_runtime", "inrou", "enabled"]);
    if inrou.and_then(toml::Value::as_bool) != Some(false) {
        return Err(refused("soracloud_runtime.inrou.enabled is not false"));
    }
    // The committed list holds this one algorithm, and the default of this release holds two.
    let algorithms = setting(&["sumeragi", "keys", "allowed_algorithms"])
        .and_then(toml::Value::as_array)
        .map(Vec::as_slice);
    if !matches!(algorithms, Some([name]) if name.as_str() == Some("bls_normal")) {
        return Err(refused(
            "sumeragi.keys.allowed_algorithms is not ['bls_normal']",
        ));
    }
    Ok(())
}

/// Take the shared tables out. What stays belongs to the seat alone.
fn take_shared(seat: &mut toml::Table) -> toml::Table {
    let mut taken = toml::Table::new();
    for name in SHARED {
        if let Some(value) = seat.remove(name) {
            taken.insert(name.to_owned(), value);
        }
    }
    let storage = taken
        .get_mut("nexus")
        .and_then(toml::Value::as_table_mut)
        .and_then(|nexus| nexus.remove("storage"));
    if let Some(storage) = storage {
        let mut nexus = toml::Table::new();
        nexus.insert("storage".to_owned(), storage);
        seat.insert("nexus".to_owned(), toml::Value::Table(nexus));
    }
    taken
}

/// Require that `after` is `before` with the shared tables of the policy file and without
/// `genesis.file`, by comparing what the TOML parser reads from both.
fn check_joined(mut before: toml::Table, mut after: toml::Table, policy: &Policy<'_>) -> bool {
    take_shared(&mut before);
    if let Some(genesis) = before
        .get_mut("genesis")
        .and_then(toml::Value::as_table_mut)
    {
        genesis.remove("file");
    }
    take_shared(&mut after) == policy.tables && after == before
}

/// The new text of one seat's file, and whether `genesis.file` had to be removed.
fn join(seat: &str, policy: &Policy<'_>) -> io::Result<(Zeroizing<String>, bool)> {
    let before = parse(seat).map_err(|_| refused("the seat's file is not TOML"))?;
    check_seat(&before)?;
    let lines = statements(seat)?;
    let top_level = |line: &&Statement| line.table.is_empty();
    if lines.iter().filter(top_level).any(|line| {
        let name = line.setting.first().map(String::as_str);
        name.is_some_and(|name| SHARED.contains(&name))
    }) {
        return Err(refused(
            "a gov, nexus or oracle setting stands outside its table",
        ));
    }
    if lines.iter().any(|line| {
        line.table == ["nexus"] && line.setting.first().is_some_and(|name| name == "storage")
    }) {
        return Err(refused(
            "the storage settings stand inside [nexus]; they need their own table [nexus.storage]",
        ));
    }
    if before.contains_key("oracle") && !policy.tables.contains_key("oracle") {
        return Err(refused(
            "the seat's file has an [oracle] table and the policy file has none",
        ));
    }

    // Neighbouring shared tables go as one piece, with the comments between them.
    let mut pieces: Vec<(Range<usize>, bool)> = Vec::new();
    let mut inside = false;
    for line in &lines {
        let shared = line.is_shared();
        match pieces.last_mut() {
            Some((piece, true)) if shared && inside => piece.end = line.lines.end,
            _ if shared || line.is_genesis_file() => pieces.push((line.lines.clone(), shared)),
            _ => {}
        }
        inside = shared;
    }
    let removed = pieces.iter().any(|(_, shared)| !shared);
    if pieces.iter().all(|(_, shared)| !shared) {
        pieces.push((seat.len()..seat.len(), true));
    }

    let end_line = |text: &mut String| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    };
    // Sized up front, so that growing leaves no copy of this text behind. The tables that the
    // parser returns do hold the seat's key until the process ends.
    let mut joined = Zeroizing::new(String::with_capacity(seat.len() + policy.text.len() + 2));
    let mut copied = 0;
    let mut placed = false;
    for (piece, shared) in pieces {
        joined.push_str(&seat[copied..piece.start]);
        copied = piece.end;
        if shared && !placed {
            placed = true;
            end_line(&mut joined);
            joined.push_str(policy.text);
            end_line(&mut joined);
        }
    }
    joined.push_str(&seat[copied..]);
    if !check_joined(before, parse(&joined)?, policy) {
        return Err(refused(
            "the tables cannot be replaced without changing another setting",
        ));
    }
    Ok((joined, removed))
}

/// The finished text of one seat's file, and whether `genesis.file` had to be removed.
fn finish(
    seat: &str,
    policy: &Policy<'_>,
    addresses: Option<&Addresses>,
) -> io::Result<(Zeroizing<String>, bool)> {
    let (joined, removed) = join(seat, policy)?;
    Ok((accounts::renewed(&joined, addresses)?, removed))
}

fn utf8(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| refused("the file is not UTF-8"))
}

/// Say which file an error is about. Its content is never part of a message.
// Names and paths are escaped on purpose, so that none can add a line.
#[allow(clippy::unnecessary_debug_formatting)]
pub(super) fn about(what: &'static str, path: &Path) -> impl Fn(io::Error) -> io::Error {
    let name = path.file_name().unwrap_or_default().to_owned();
    move |error| io::Error::new(error.kind(), format!("{what} {name:?}: {error}"))
}

/// The folder and the name of a file, with the folder's custody checked and held.
pub(super) fn locate(path: &Path) -> io::Result<(OwnerDirectory, &std::ffi::OsStr)> {
    let name = path
        .file_name()
        .ok_or_else(|| refused("a file must be named"))?;
    let folder = path.parent().filter(|folder| *folder != Path::new(""));
    let folder = OwnerDirectory::open(folder.unwrap_or_else(|| Path::new(".")))?;
    Ok((folder, name))
}

/// Refuse while the unfinished file of a run lies beside the seat's file or the backup. An error
/// removes that file, a kill or a power cut does not. It is not removed here, because it could
/// belong to a run that is still at work, also for another seat that keeps its backup in the same
/// folder. Other names in the folder do not matter.
// Names and paths are escaped on purpose, so that none can add a line.
#[allow(clippy::unnecessary_debug_formatting)]
fn check_unfinished(folder: &OwnerDirectory) -> io::Result<()> {
    for entry in fs::read_dir(folder.path())? {
        let name = entry?.file_name();
        if name.to_string_lossy().starts_with(UNFINISHED) {
            return Err(io::Error::other(format!(
                "the unfinished file {name:?} lies beside the seat's file or the backup and can hold a seat's keys; this run did not make it: another run is at work, or one was killed; run one seat after the other, and see the run sheet"
            )));
        }
    }
    Ok(())
}

/// Refuse a backup in a seat's folder or with the name of a seat's file. The copies are removed
/// one day, and nobody who does that may find a file there that a seat needs. A folder counts as
/// a seat's if it, or one above it, has a file named `live.toml` or like this seat's file. The
/// refusal names the path that caused it.
// Names and paths are escaped on purpose, so that none can add a line.
#[allow(clippy::unnecessary_debug_formatting)]
fn check_place(
    request: &Request,
    folder: &OwnerDirectory,
    name: &std::ffi::OsStr,
) -> io::Result<()> {
    let seat = fs::canonicalize(&request.config)?;
    if fs::canonicalize(&request.backup).is_ok_and(|backup| backup == seat) {
        return Err(refused("the backup is the seat's file itself"));
    }
    let names = [
        std::ffi::OsStr::new("live.toml"),
        seat.file_name().unwrap_or_default(),
    ];
    let folder = fs::canonicalize(folder.path())?;
    let found = if names.iter().any(|seat| name.eq_ignore_ascii_case(seat)) {
        Some(folder.join(name))
    } else {
        folder
            .ancestors()
            .flat_map(|folder| names.map(|name| folder.join(name)))
            .find(|path| fs::symlink_metadata(path).is_ok())
    };
    if let Some(found) = found {
        return Err(io::Error::other(format!(
            "the path of --backup has the name of a seat's file or lies in a seat's folder, because of {found:?}; name a file in a folder that is only for the copies"
        )));
    }
    Ok(())
}

/// Require a separate copy of the file that is replaced now, or that an earlier run replaced.
/// Returns whether the copy has `genesis.file`. Without it nobody can tell the old file from one
/// that an earlier run has changed.
fn check_backup(
    backup: &[u8],
    seat: &[u8],
    (joined, removed): (&[u8], bool),
    policy: &Policy<'_>,
    addresses: Option<&Addresses>,
) -> io::Result<bool> {
    if backup == seat {
        return Ok(removed);
    }
    if seat == joined
        && let Ok((text, removed)) = utf8(backup).and_then(|old| finish(old, policy, addresses))
        && text.as_bytes() == seat
    {
        return Ok(removed);
    }
    Err(refused(
        "the backup does not hold the seat's file as it was before this command",
    ))
}

/// Make the names in a folder survive a power cut.
fn sync(folder: &OwnerDirectory, sync_file: impl Fn(&File) -> io::Result<()>) -> io::Result<()> {
    folder.revalidate()?;
    sync_file(&File::open(folder.path())?)
}

/// Copy the seat's file to a name that is free. The copy has mode 0600 from its first byte, and
/// 0400 at the end if the original is read-only. These are the two modes that the original can
/// have, and nothing that happens to the original during the run can give the copy another one.
/// The owner is the same too: the reader of the original refuses a file that is not this user's.
fn make_backup(
    folder: &OwnerDirectory,
    name: &std::ffi::OsStr,
    seat: &[u8],
    original: &fs::Permissions,
    mut before: impl FnMut(AtomicWriteStep) -> io::Result<()>,
) -> io::Result<()> {
    folder.write_atomic_observed(name, seat, PublishMode::CreateNew, ATTEMPTS, |step, _| {
        before(step)
    })?;
    if original.readonly() {
        let copy = open(folder, name)?;
        let mut mode = copy.metadata()?.permissions();
        mode.set_readonly(true);
        copy.set_permissions(mode)?;
    }
    Ok(())
}

fn open(folder: &OwnerDirectory, name: &std::ffi::OsStr) -> io::Result<File> {
    folder
        .open_regular_optional(name)?
        .ok_or_else(|| refused("the file is missing"))
}

/// What a run knows about the file at the path of the backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backup {
    /// The run has not looked at it.
    NotChecked,
    /// The run made it.
    Made,
    /// It was there, and it is the old file.
    Found,
    /// It was there and has the right content, but no `genesis.file`.
    Doubtful,
    /// It was there, and the run did not accept it. It can be the true old file all the same: that
    /// one does not match any more after a change of the policy file or of the seat's file.
    Refused,
}

/// The last line of a run while a file is at the path of the backup. Its first word is for
/// scripts. Only the first text speaks of removing a file, because only that one is of this run.
// Names and paths are escaped on purpose, so that none can add a line.
#[allow(clippy::unnecessary_debug_formatting)]
fn last_line(path: &Path, backup: Backup) -> Option<String> {
    let known = matches!(backup, Backup::Made | Backup::Found | Backup::Doubtful);
    if !known && fs::symlink_metadata(path).is_err() {
        return None;
    }
    let place = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Some(match backup {
        Backup::Made => format!(
            "BACKUP-MADE: A copy of the seat's key-bearing file now exists at {place:?}. It must be removed after the cut is confirmed or a rollback is done"
        ),
        Backup::Found => format!(
            "BACKUP-FOUND: The file at {place:?} was there before this run. It is a copy of this seat's old file and holds its keys"
        ),
        Backup::Doubtful => format!(
            "BACKUP-DOUBTFUL: The file at {place:?} was there before this run and holds this seat's keys. It has no genesis.file, so it may not be the old file that a rollback needs"
        ),
        Backup::Refused => format!(
            "BACKUP-REFUSED: The file at {place:?} was not accepted as this seat's backup; the line before says why. It must be KEPT: it can be the only true old file, and it can hold a seat's keys. This run cannot tell, because it refuses the true old file too once policy.toml or the seat's file has changed. This run did not change it"
        ),
        Backup::NotChecked => {
            format!("BACKUP-NOT-CHECKED: This run ended before it looked at the file at {place:?}")
        }
    })
}

/// Says the [`last_line`] when it is dropped: on every return, and also when the program unwinds
/// after a panic of the node's parser. After a kill or a power cut nobody says it.
struct LastLine<'a> {
    path: &'a Path,
    backup: Cell<Backup>,
    say: &'a dyn Fn(&str),
}

impl<'a> LastLine<'a> {
    fn new(request: &'a Request, say: &'a dyn Fn(&str)) -> Self {
        Self {
            path: &request.backup,
            backup: Cell::new(Backup::NotChecked),
            say,
        }
    }
}

impl Drop for LastLine<'_> {
    fn drop(&mut self) {
        if let Some(line) = last_line(self.path, self.backup.get()) {
            (self.say)(&line);
        }
    }
}

/// Join the two files and replace the seat's file, after its backup is safe. `backup` tells what
/// is known about that file, at any time. `before` is called before each step of the two writes,
/// and right after each file is in place. `sync_file` makes the backup, its folder and the folder
/// of an unchanged seat's file survive a power cut. `check` looks at the finished file before
/// anything is written. Returns the report.
fn edit_with(
    request: &Request,
    backup: &Cell<Backup>,
    mut before: impl FnMut(Step) -> io::Result<()>,
    sync_file: impl Fn(&File) -> io::Result<()>,
    check: impl Fn(&toml::Table) -> io::Result<()>,
) -> Result<String, Stopped> {
    let limit = usize::try_from(MAX_TOML_SOURCE_BYTES).map_err(io::Error::other)?;

    let of_policy = about("the policy file", &request.policy);
    let (folder, name) = locate(&request.policy).map_err(&of_policy)?;
    let shared = folder
        .read_regular_optional(name, limit)
        .map_err(&of_policy)?
        .ok_or_else(|| refused("the policy file is missing"))?;
    let policy = read_policy(utf8(&shared)?)?;
    let addresses = request.addresses.as_deref().map(Addresses::read);
    let addresses = addresses.transpose()?;

    let of_seat = about("the seat's file", &request.config);
    let (folder, name) = locate(&request.config).map_err(&of_seat)?;
    check_unfinished(&folder)?;
    let read = || folder.read_private_optional(name, limit).map_err(&of_seat);
    let seat = read()?.ok_or_else(|| refused("the seat's file is missing"))?;
    // Read once. The file is not asked again when the copy is made.
    let mode = open(&folder, name)
        .and_then(|file| file.metadata())
        .map_err(&of_seat)?
        .permissions();
    let (joined, removed) = finish(utf8(&seat)?, &policy, addresses.as_ref())?;
    if joined.len() > limit {
        return Err(refused("the new file would be too large").into());
    }
    let changed = joined.as_bytes() != seat.as_slice();

    let of_backup = about("the backup", &request.backup);
    let (backups, backup_name) = locate(&request.backup).map_err(&of_backup)?;
    check_unfinished(&backups)?;
    // A file that is there is not accepted before all checks have passed.
    backup.set(Backup::Refused);
    check_place(request, &backups, backup_name)?;
    let found = backups
        .read_private_optional(backup_name, limit)
        .map_err(&of_backup)?;
    match &found {
        Some(found) => {
            let joined = (joined.as_bytes(), removed);
            backup.set(
                if check_backup(found, &seat, joined, &policy, addresses.as_ref())? {
                    Backup::Found
                } else {
                    Backup::Doubtful
                },
            );
        }
        // The old files have this setting, and the first run removes it.
        None if removed => {}
        None => {
            return Err(refused(
                "there is no file at the path of --backup, and the seat's file has no genesis.file; an earlier run seems to have changed it, so a copy made now would not be the old file; name the copy of that run, and if the policy file has changed since, put that copy back first; if the old file never had genesis.file, make the copy by hand",
            )
            .into());
        }
    }
    // Stop here, with nothing written, rather than at the next command.
    let finished = parse(&joined)?;
    node_view(&request.config, &finished, &POLICIES)?;
    check(&finished)?;
    let changes = accounts::changes(&parse(utf8(&seat)?)?, &finished);

    // The rename below may survive a power cut only if the backup does too.
    if found.is_some() {
        // It is in place already.
        before(Step::Backup(AtomicWriteStep::Published))?;
        before(Step::Backup(AtomicWriteStep::SyncDirectory))?;
    } else {
        make_backup(&backups, backup_name, &seat, &mode, |step| {
            if step == AtomicWriteStep::Published {
                backup.set(Backup::Made);
            }
            before(Step::Backup(step))
        })
        .map_err(&of_backup)?;
    }
    open(&backups, backup_name)
        .and_then(|file| sync_file(&file))
        .and_then(|()| sync(&backups, &sync_file))
        .map_err(&of_backup)?;

    if changed {
        let mut published = false;
        let written = folder.write_atomic_observed(
            name,
            joined.as_bytes(),
            PublishMode::Replace,
            ATTEMPTS,
            |step, _| {
                published |= step == AtomicWriteStep::Published;
                before(Step::Seat(step))?;
                // The last look before the rename. An edit saved since the first one stays.
                if step == AtomicWriteStep::Publish
                    && read()?.is_none_or(|now| now.as_slice() != seat.as_slice())
                {
                    return Err(refused("the seat's file changed while this command ran"));
                }
                Ok(())
            },
        );
        written.map_err(|reason| {
            if published {
                Stopped::NotSynced(reason)
            } else {
                Stopped::Refused(reason)
            }
        })?;
    } else {
        // An earlier run may have ended between its rename and this step.
        before(Step::Seat(AtomicWriteStep::SyncDirectory))
            .and_then(|()| sync(&folder, &sync_file))
            .map_err(Stopped::NotSynced)?;
    }
    let tables = SHARED.map(|name| {
        let joined = policy.tables.contains_key(name);
        if joined {
            format!(" {name}")
        } else {
            String::new()
        }
    });
    let mut report = format!(
        "seat-config v1\npolicy-sha256 {}\ntables{}\ngenesis.file {}\nfile {}\nbackup {}\n",
        hex::encode(Sha256::digest(&*shared)),
        tables.concat(),
        if removed { "removed" } else { "absent" },
        if changed { "replaced" } else { "unchanged" },
        match backup.get() {
            Backup::Made => "made",
            Backup::Doubtful =>
                "found, but it has no genesis.file, so it may not be the old file that a rollback needs",
            Backup::Found | Backup::NotChecked | Backup::Refused => "found",
        },
    );
    if let Some(addresses) = &addresses {
        let digest = hex::encode(addresses.digest());
        report.push_str(&format!("addresses-sha256 {digest}\n"));
    }
    for change in changes {
        report.push_str(&change);
        report.push('\n');
    }
    // What nobody refuses, and a person must look at.
    let strangers = addresses
        .iter()
        .flat_map(|table| table.strangers(&finished));
    for name in strangers {
        report.push_str(&format!("not-in-table {name}\n"));
    }
    for name in accounts::unconverted(&finished) {
        report.push_str(&format!("not-converted {name}\n"));
    }
    Ok(report)
}

/// Run the offline `seat-config` command.
pub(super) fn command() -> ExitCode {
    let request: Request = match read_request("seat-config") {
        Ok(request) => request,
        Err(code) => return code,
    };
    let stopped = "Seat configuration refused (the program stopped, most likely because the node refuses a policy setting; its --check-config says which). This command did not change the seat's file";
    withhold_panic_message(stopped);
    // Dropped after everything else is said.
    let last_line = LastLine::new(&request, &say);
    let before = |step: Step| -> io::Result<()> {
        if step == Step::Seat(AtomicWriteStep::CreateTemp) {
            withhold_panic_message(
                "The program stopped while it replaced the seat's file, which holds the old or the new text now. Run the same command again before any other step",
            );
        }
        Ok(())
    };
    let check = |finished: &toml::Table| -> io::Result<()> {
        check::name_panics(finished);
        for line in check::check(&request, finished)? {
            say(&line);
        }
        withhold_panic_message(stopped);
        Ok(())
    };
    let result = edit_with(
        &request,
        &last_line.backup,
        before,
        iroha_fs::sync_file,
        check,
    );
    match result {
        Ok(report) => match print_out(&report) {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => {
                say(&format!(
                    "The seat's file is complete and in place. Only the report could not be written ({reason}). Run the same command again to see it"
                ));
                ExitCode::FAILURE
            }
        },
        Err(stopped) => {
            say(&stopped.to_string());
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "seat_config_tests.rs"]
mod tests;
