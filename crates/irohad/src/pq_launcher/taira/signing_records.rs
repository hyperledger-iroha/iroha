//! Offline check and hand-over of a seat's signing records at the encoding cut.
//!
//! Consensus safety. The rules are those of `iroha_sumeragi::safety::predecessor`. This
//! module finds the records and the last block of each instance, and refuses a start of the
//! original network that would go around them. Nothing here prints a signature, a hash of a
//! block or a key.
//!
//! # One program at a time
//!
//! This is the one lock rule for the signing records of a seat, for all programs. Whoever writes
//! them holds an exclusive lock **on the records folder itself** and keeps it until it ends:
//!
//! - `taira-cut-run vote`, before it reads a record (`guard.rs` there);
//! - `take-over` and `give-back` here, before they read anything;
//! - the node of the original network, from [`admit_start`] until its process ends. No other
//!   network takes this lock, so [`FileRecordStore::open`] does not know it.
//!
//! There is no lock file: an entry that this module does not know would be refused in that
//! folder. The first two also hold `.kura.lock` in the store, which every node of both releases
//! locks. So no node can run meanwhile, not even one with other records. A lock that somebody
//! holds is refused at once; nothing waits. All locks end with their process, also after a kill.
//! A node with `--sumeragi-storage-restored` renames the locked folder and goes on in a new one
//! that nobody locked. That is not dangerous: no hand-over lies there, so the first two refuse it.

use super::{seat::is_original, *};
use clap::Subcommand;
use iroha_config::parameters::actual::Root as Config;
use iroha_core::sumeragi::{
    crypto::{BlsCrypto, core_key},
    records::{
        FileRecordStore, SafetyRecord,
        predecessor::{self, Held},
    },
};
use iroha_data_model::block::consensus::SumeragiRootScope;
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs::{self, File, TryLockError},
    path::PathBuf,
};

mod layout;

#[derive(Parser)]
#[command(
    name = "signing-records",
    about = "Check, hand over or convert the signing records of one stopped seat."
)]
struct Request {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Print the kind, height and view of everything each record holds. Given the store,
    /// also decide whether the cut may proceed. Writes nothing.
    Check {
        /// The seat's Kura store, for the last block of every lane.
        #[arg(long, requires = "last_block")]
        store: Option<PathBuf>,
        /// Last block of the global chain.
        #[arg(long, requires = "store")]
        last_block: Option<u64>,
        /// The seat's sumeragi-records directory.
        records: PathBuf,
    },
    /// Write a current record beside every record of the former release, or none at all.
    /// The former records stay as they are.
    TakeOver {
        /// The seat's Kura store, for the last block of every lane.
        #[arg(long)]
        store: PathBuf,
        /// Last block of the global chain, the last one in the former encoding.
        #[arg(long)]
        last_block: u64,
        /// The seat's sumeragi-records directory.
        records: PathBuf,
    },
    /// Decide whether the former release may run again on this seat. Every seat must allow
    /// it before `--replace` runs on any of them.
    GiveBack {
        /// Replace each record that this release used by one above every view it used, then
        /// let the former release sign again. A stopped call may be repeated.
        #[arg(long)]
        replace: bool,
        /// The seat's Kura store, for the last block of every lane.
        #[arg(long)]
        store: PathBuf,
        /// Last block of the global chain at the hand-over.
        #[arg(long)]
        last_block: u64,
        /// The seat's sumeragi-records directory.
        records: PathBuf,
    },
    /// Convert the records of a seat of any network between this release and the one before
    /// exclusion witnesses.
    Layout(layout::Request),
}

/// Where the last block of each instance is read.
struct Blocks<'a> {
    store: &'a Path,
    global: &'a str,
    last: u64,
}

impl Blocks<'_> {
    /// The last block of `instance`. The global store must end at the given block, so no
    /// later block of either release is overlooked. A lane's frames must run from 1 without
    /// a gap.
    fn last(&self, instance: &str) -> io::Result<u64> {
        if instance == self.global {
            // One block hash per block, in both releases.
            let hashes = self.store.join("blocks/canonical/blocks.hashes");
            let stored = fs::metadata(hashes)?.len();
            if self.last == 0 || self.last.checked_mul(Hash::LENGTH as u64) != Some(stored) {
                return Err(refused(
                    "the global store does not end at the given last block",
                ));
            }
            return Ok(self.last);
        }
        let mut heights = BTreeSet::new();
        for entry in fs::read_dir(self.store.join("lanes").join(instance))? {
            let name = entry?.file_name();
            let digits = name.to_str().and_then(|name| name.strip_suffix(".frame"));
            if let Some(digits) = digits.filter(|digits| digits.len() == 20) {
                let height = digits.parse::<u64>().map_err(io::Error::other)?;
                heights.insert(height);
            }
        }
        let count = u64::try_from(heights.len()).map_err(io::Error::other)?;
        if !heights.into_iter().eq(1..=count) {
            return Err(refused("a lane's block frames have a gap"));
        }
        Ok(count)
    }
}

fn global_instance() -> io::Result<String> {
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::prehashed(TAIRA_NETWORK_ID_V1),
    ));
    SumeragiRootScope::Global
        .instance_id(&BlsCrypto::new(), network, TAIRA_CHAIN_ID_V1)
        .map(|instance| hex::encode(instance.0))
        .map_err(io::Error::other)
}

fn is_digest(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn names(directory: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let name = entry?.file_name().into_string();
        names.push(name.map_err(|_| refused("an unknown entry among the signing records"))?);
    }
    names.sort();
    Ok(names)
}

/// Whether a finished or stopped rollback leaves a file with this extension.
fn of_rollback(extension: &str) -> bool {
    matches!(extension, "raised" | "raised.tmp")
        || extension.split_once('.').is_some_and(|(digest, kind)| {
            is_digest(digest) && matches!(kind, "successor" | "takeover")
        })
}

/// Every record of the former release as `(instance, file)`. Any entry that is not part
/// of the known layout is refused.
fn records_in(records: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for instance in names(records)? {
        if instance == "store_id" {
            continue;
        }
        let directory = records.join(&instance);
        if !is_digest(&instance) {
            return Err(refused("an unknown entry among the signing records"));
        }
        for name in names(&directory)? {
            let path = directory.join(&name);
            match name.split_once('.') {
                Some((key, "record")) if is_digest(key) => found.push((instance.clone(), path)),
                Some((key, "successor" | "takeover")) if is_digest(key) => {}
                Some((key, "record.tmp")) if is_digest(key) && path.is_dir() => {}
                Some((key, rest)) if is_digest(key) && of_rollback(rest) => {}
                _ => return Err(refused("an unknown entry among the signing records")),
            }
        }
    }
    if found.is_empty() {
        return Err(refused("this directory holds no signing record"));
    }
    Ok(found)
}

/// Read one record whose content names exactly this file.
fn read(instance: &str, path: &Path) -> io::Result<(SafetyRecord, Vec<u8>)> {
    let bytes = fs::read(path)?;
    let record = predecessor::decode(&BlsCrypto::new(), &bytes).map_err(io::Error::other)?;
    if hex::encode(record.instance.0) != instance
        || path.file_name() != Some(FileRecordStore::record_name(&record.key).as_ref())
    {
        return Err(refused("the record belongs to another key or instance"));
    }
    Ok((record, bytes))
}

/// The entries of one record for the machine-readable last line.
fn rows(instance: &str, held: &Held) -> Vec<String> {
    let certificate = held.timeout_prepare_qc.max(held.certificate_prepare_qc);
    let mut rows: Vec<_> = [
        ("proposal", held.proposal),
        ("prepare", held.prepare),
        ("lock", held.lock),
        ("prepare-certificate", certificate),
        ("timeout", held.timeout),
    ]
    .into_iter()
    .filter_map(|(kind, view)| Some((kind, view?.to_string())))
    .collect();
    if rows.is_empty() {
        rows.push(("nothing", "null".to_owned()));
    }
    rows.into_iter()
        .map(|(kind, view)| {
            format!(
                r#"{{"instance":"{instance}","kind":"{kind}","height":{},"view":{view}}}"#,
                held.height
            )
        })
        .collect()
}

/// Describe every record. `Some(false)` means that at least one refuses the cut, `None`
/// that no store was given to decide with.
fn check(records: &Path, blocks: Option<&Blocks<'_>>) -> io::Result<(String, Option<bool>)> {
    let mut report = String::new();
    let mut entries = Vec::new();
    let mut allowed = blocks.map(|_| true);
    for (instance, path) in records_in(records)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = format!("{instance} {}", &name[..8]);
        let line = match read(&instance, &path) {
            Err(error) => {
                allowed = Some(false);
                format!("REFUSED: {error}")
            }
            Ok((record, bytes)) => {
                let held = Held::of(&record);
                entries.extend(rows(&instance, &held));
                match blocks.map(|blocks| blocks.last(&instance)).transpose() {
                    Ok(None) => held.to_string(),
                    Ok(Some(last)) => {
                        let outcome = predecessor::take_over(
                            &BlsCrypto::new(),
                            &record.instance,
                            &record.key,
                            &bytes,
                            last,
                        );
                        match outcome {
                            Ok(_) => format!("ready: last-block={last} {held}"),
                            Err(refusal) => {
                                allowed = Some(false);
                                format!("REFUSED: last-block={last} {refusal}")
                            }
                        }
                    }
                    Err(error) => {
                        allowed = Some(false);
                        format!("REFUSED: {held}, but its last block is unknown: {error}")
                    }
                }
            }
        };
        let _ = writeln!(report, "{label} {line}");
    }
    let decision = match allowed {
        None => "not-decided",
        Some(true) => "allowed",
        Some(false) => "refused",
    };
    let _ = write!(
        report,
        r#"{{"records":[{}],"decision":"{decision}"}}"#,
        entries.join(",")
    );
    Ok((report, allowed))
}

/// Take a lock without waiting.
fn exclusive(file: File, busy: &'static str) -> io::Result<File> {
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(refused(busy)),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Lock the records folder. The rule for all programs stands at the head of this module.
fn lock_records(records: &Path) -> io::Result<File> {
    if !records.is_dir() {
        return Err(refused("no signing records directory"));
    }
    exclusive(
        File::open(records)?,
        "another program uses the signing records of this seat: `taira-cut-run vote`, the node, \
         `take-over` or `give-back`. Stop it on this seat first. Nothing was changed",
    )
}

/// Lock the store as a node does.
fn lock_store(store: &Path) -> io::Result<File> {
    let path = store.join(".kura.lock");
    if path.symlink_metadata().is_ok_and(|found| !found.is_file()) {
        return Err(refused("the lock file of the store is no regular file"));
    }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    exclusive(
        options.open(path)?,
        "a node or `taira-cut-run` still uses the store of this seat. Stop it first. Nothing was \
         changed",
    )
}

/// Take both locks of a command that writes, the records first.
fn hold(records: &Path, store: &Path) -> io::Result<[File; 2]> {
    Ok([lock_records(records)?, lock_store(store)?])
}

/// Open the store of an existing records directory. The hand-over never uses the log.
fn open(records: &Path) -> io::Result<FileRecordStore> {
    if !records.is_dir() {
        return Err(refused("no signing records directory"));
    }
    FileRecordStore::open(records, records.with_file_name("sumeragi-installation.log"))
}

/// Hand over every record of the seat, the global chain's and each lane's, or none of them.
fn take_over(records: &Path, blocks: &Blocks<'_>) -> io::Result<usize> {
    let store = open(records)?;
    let (report, allowed) = check(records, Some(blocks))?;
    println!("{report}");
    if allowed != Some(true) {
        return Err(refused("no record was handed over"));
    }
    let found = records_in(records)?;
    for (instance, path) in &found {
        let (record, _) = read(instance, path)?;
        store.take_over(
            &BlsCrypto::new(),
            &record.instance,
            &record.key,
            blocks.last(instance)?,
        )?;
    }
    Ok(found.len())
}

/// Decide whether every record allows the former release to run again, and if `replace`,
/// return all of them to it.
fn give_back(records: &Path, blocks: &Blocks<'_>, replace: bool) -> io::Result<String> {
    let store = open(records)?;
    let mut report = String::new();
    let mut seat = Vec::new();
    for (instance, path) in records_in(records)? {
        let named = |error: io::Error| io::Error::other(format!("{instance}: {error}"));
        let (record, _) = read(&instance, &path).map_err(named)?;
        let last = blocks.last(&instance).map_err(named)?;
        let (held, raised) = store
            .give_back(&BlsCrypto::new(), &record.instance, &record.key, last)
            .map_err(named)?;
        let outcome = if raised.is_some() {
            "raise above"
        } else {
            "keep, unused"
        };
        let _ = writeln!(report, "{instance} {outcome}: last-block={last} {held}");
        seat.push((record.instance, record.key, last));
    }
    if replace {
        store.roll_back(&BlsCrypto::new(), &seat)?;
    }
    Ok(report)
}

fn run(request: Request) -> io::Result<()> {
    let global = global_instance()?;
    match request.action {
        Action::Check {
            store,
            last_block,
            records,
        } => {
            let blocks = store
                .as_deref()
                .zip(last_block)
                .map(|(store, last)| Blocks {
                    store,
                    global: &global,
                    last,
                });
            let (report, allowed) = check(&records, blocks.as_ref())?;
            println!("{report}");
            if allowed == Some(false) {
                return Err(refused("keep all four seats on the former release"));
            }
        }
        Action::TakeOver {
            store,
            last_block,
            records,
        } => {
            let blocks = Blocks {
                store: &store,
                global: &global,
                last: last_block,
            };
            let _held = hold(&records, &store)?;
            println!("Handed over {} records", take_over(&records, &blocks)?);
        }
        Action::GiveBack {
            replace,
            store,
            last_block,
            records,
        } => {
            let blocks = Blocks {
                store: &store,
                global: &global,
                last: last_block,
            };
            let _held = hold(&records, &store)?;
            print!("{}", give_back(&records, &blocks, replace)?);
            println!("{}", if replace { "returned" } else { "allowed" });
        }
        Action::Layout(request) => layout::run(request)?,
    }
    Ok(())
}

/// Run the offline `signing-records` command.
pub(super) fn command() -> ExitCode {
    let request = match Request::try_parse_from(std::env::args_os().skip(1)) {
        Ok(request) => request,
        Err(message) => {
            let _ = message.print();
            return if message.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    match run(request) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Signing records refused ({error})");
            ExitCode::FAILURE
        }
    }
}

/// Refuse a start of the original network that would go around its signing records. Every
/// other network returns before any file access.
///
/// It also locks the records until this process ends. Without that lock, `taira-cut-run vote`
/// with a copy of the store could write its older memory over the votes of this node.
///
/// # Errors
/// Another program that uses the records, the fresh-key assertion, a record of the former
/// release without a hand-over, and a declared restoration before the first block after the
/// hand-over.
pub(crate) fn admit_start(config: &Config, assert_fresh: bool, restored: bool) -> io::Result<()> {
    if !is_original(NetworkId::from_genesis_hash(config.genesis.expected_hash)) {
        return Ok(());
    }
    let held = admit(
        &config.sumeragi.records_dir,
        config.common.key_pair.public_key(),
        &global_instance()?,
        assert_fresh,
        restored,
    )?;
    // The system releases the lock when the process ends. A restoration that follows renames the
    // folder, and the lock stays with the renamed one.
    std::mem::forget(held);
    Ok(())
}

/// Lock the records, then decide. A seat without a records folder has nothing to lock.
fn admit(
    records: &Path,
    key: &PublicKey,
    global: &str,
    assert_fresh: bool,
    restored: bool,
) -> io::Result<Option<File>> {
    let held = if records.is_dir() {
        Some(lock_records(records)?)
    } else {
        None
    };
    guard(records, key, global, assert_fresh, restored)?;
    Ok(held)
}

fn guard(
    records: &Path,
    key: &PublicKey,
    global: &str,
    assert_fresh: bool,
    restored: bool,
) -> io::Result<()> {
    if assert_fresh {
        return Err(refused(
            "--sumeragi-assert-fresh-key is forbidden here: this network's keys have signed",
        ));
    }
    if !records.is_dir() {
        return Ok(());
    }
    let key = core_key(key).map_err(|_| refused("unsupported validator key"))?;
    let store = open(records)?;
    for instance in names(records)?.into_iter().filter(|name| is_digest(name)) {
        let path = records
            .join(&instance)
            .join(FileRecordStore::record_name(&key));
        let bytes = match fs::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            bytes => bytes?,
        };
        // Only a record of the former release needs a hand-over.
        let Ok(record) = predecessor::decode(&BlsCrypto::new(), &bytes) else {
            continue;
        };
        match store.handed_over(&BlsCrypto::new(), &record.instance, &key)? {
            None => {
                return Err(refused(
                    "a signing record of the former release was not handed over; \
                     run signing-records take-over on the stopped seat",
                ));
            }
            Some(false) if restored && instance == global => {
                return Err(refused(
                    "--sumeragi-storage-restored is forbidden until a block follows the hand-over",
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "signing_records_tests.rs"]
mod tests;
