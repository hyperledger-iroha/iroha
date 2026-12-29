//! Whether the steps after the order take the State of this seat.
//!
//! The State grows with the network, and anybody can make it larger for fees. `finish` and the
//! first start of the new node have limits for it. A refusal there comes after A+1 and A+2 are
//! final, when nobody can go back to the old release. So `check` and `vote` ask for each of these
//! limits before the order, with room for what A+1 adds. After the order the same text is only a
//! warning: a vote of this seat is needed then, whatever comes later.
//!
//! Before the order the State is also written as text once, as `finish facts` writes it. That needs
//! memory for up to three such texts beside the State, on a host with four seats. So nobody does
//! it after the order, when a program that is killed for want of memory can be one of the votes.

use super::{
    Path, Result,
    limits::{self, Limits},
    source::{Places, Source},
    store_copy::{RESERVE, StoppedStore},
};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_config::parameters::{
    actual::SnapshotResourcePolicy,
    defaults::{kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES, pipeline::IVM_EXECUTION_MAX_BYTES},
};
use iroha_core::{
    snapshot::taira_candidate::{TairaCandidateError, rehearse},
    state::{
        State,
        taira_successor::cold::{self, SnapshotNeeds},
    },
};
use norito::json::{self, MapVisitor, Parser};
use std::num::NonZeroUsize;

/// The longest text of a State that `capture` takes, whatever the seat allows.
pub(super) const RELEASE_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
/// The least room for what A+1 adds; see [`Size::after`].
const LEAST_ROOM: usize = 128 << 20;
/// The most memory that a node needs for one transaction in its index of all transactions.
/// Calculated from the source, not measured.
const ROW: usize = 85;
/// All four seats are on one host and write their files at about the same time. No seat knows
/// the folders of the others, so each one counts the files of all four on its own disks.
const SEATS: u64 = 4;

/// What a State needs from the node that reads it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Size {
    pub(super) snapshot: SnapshotNeeds,
    /// The most that the memory budget held while the complete State was opened.
    pub(super) memory: usize,
    /// The transactions in its index. See [`transactions`].
    pub(super) transactions: usize,
}

impl Size {
    /// The State after A+1, as far as anybody can say it before the order: with room.
    ///
    /// No such State exists yet, so nobody can measure it. A snapshot holds the new values and
    /// also the ones that the last block replaced. The record of A+1 lists what the block writes,
    /// and it has at most 16 MiB. A byte needs at most four characters in the text. So new and
    /// replaced values of that size need 128 MiB. A block can also replace a table that grows
    /// with the State, so one eighth of the State counts if that is more. Items, memory and
    /// transactions grow in the same proportion as the text. This is a choice with much room and no proof.
    pub(super) fn after(self) -> Self {
        let bytes = self.snapshot.payload_bytes;
        let room = LEAST_ROOM.max(bytes / 8);
        let grown = |value: usize| {
            let more = (value as u128 * room as u128) / bytes.max(1) as u128;
            usize::try_from(more).map_or(usize::MAX, |more| value.saturating_add(more))
        };
        Self {
            snapshot: SnapshotNeeds {
                payload_bytes: bytes.saturating_add(room),
                decode_items: grown(self.snapshot.decode_items),
                transient_bytes: grown(self.snapshot.transient_bytes),
            },
            memory: grown(self.memory),
            transactions: grown(self.transactions),
        }
    }
}

/// Count what the State at A needs from a node.
///
/// Before the order the counts come from the text that this program writes of the State. After it
/// they come from the converted text, which needs no memory.
pub(super) fn size(
    source: &Source,
    converted: &[u8],
    ordered: bool,
    seat: &Limits,
) -> Result<Size> {
    // Read before anything else takes from the budget.
    let memory = source.budget.peak_reserved_bytes();
    Ok(Size {
        snapshot: if ordered {
            scan(converted, seat)?
        } else {
            written(&source.state, converted, seat)?
        },
        memory,
        transactions: transactions(converted)?,
    })
}

/// Write the State at A as `capture` writes the one after A+1, and count what its reader needs.
///
/// The conversion made its text without this encoder. A State that the encoder cannot write shows
/// only here. The counts have no limit, so that [`state`] can name every small setting at once.
fn written(state: &State, converted: &[u8], seat: &Limits) -> Result<SnapshotNeeds> {
    let policy = SnapshotResourcePolicy {
        max_decode_items: NonZeroUsize::MAX,
        max_transient_bytes: NonZeroUsize::MAX,
        ..one_level_less(seat)
    };
    rehearse(state, NonZeroUsize::MAX, policy)
        .or_else(|error| unwritten(error, scan(converted, seat)))
}

/// `rehearse` gives no reason. The scan of the converted text finds the ones that a setting causes.
pub(super) fn unwritten(
    error: TairaCandidateError,
    scanned: Result<SnapshotNeeds>,
) -> Result<SnapshotNeeds> {
    scanned?;
    Err(format!(
        "this program cannot write the State at A as `finish facts` writes the one after A+1 \
         ({error}). No setting of a seat helps, so this A cannot be used with this release. \
         Compare this text with the other seats. As long as the order was not given, return to \
         the old release"
    )
    .into())
}

/// The transactions in the index of a State: those of its last block, and all earlier ones.
///
/// The index keeps the hash of every transaction as long as the network exists, so anybody can make
/// it longer for fees. A node holds it in memory with a limit of its own.
pub(super) fn transactions(state: &[u8]) -> Result<usize> {
    let text = std::str::from_utf8(state)?;
    let index = member(text, "transactions")?;
    let last: Vec<String> =
        json::from_str(member(member(index, "latest_block")?, "transactions")?)?;
    let mut earlier = 0_usize;
    members(member(index, "blocks")?, |_, _| earlier += 1)?;
    Ok(earlier.saturating_add(last.len()))
}

fn member<'a>(object: &'a str, wanted: &str) -> Result<&'a str> {
    let mut found = None;
    members(object, |name, value| {
        if name == wanted {
            found = Some(value);
        }
    })?;
    found.ok_or_else(|| format!("the State has no {wanted}").into())
}

/// Give every member of a JSON object to `each`, with its unchanged text. Nothing is copied.
fn members<'a>(object: &'a str, mut each: impl FnMut(&str, &'a str)) -> Result<()> {
    let mut parser = Parser::new(object);
    let mut map = MapVisitor::new(&mut parser)?;
    while let Some(name) = map.next_key()? {
        let value = map.parse_value_with_parser(|parser| {
            parser.skip_ws();
            let start = parser.position();
            parser.skip_value_lexical()?;
            Ok(&object[start..parser.position()])
        })?;
        each(name.as_str(), value);
    }
    map.finish()?;
    Ok(())
}

/// The limits of the seat for a text, with one level less. See [`scan`].
fn one_level_less(seat: &Limits) -> SnapshotResourcePolicy {
    let own = seat.resources;
    SnapshotResourcePolicy {
        max_decode_depth: NonZeroUsize::new(own.max_decode_depth.get() - 1)
            .unwrap_or(NonZeroUsize::MIN),
        ..own
    }
}

/// Scan the converted text of the State at A as `finish store` and a start scan the one after A+1:
/// with the same code and the settings of this seat.
///
/// Depth, strings and blobs are refused here. [`state`] compares the counted values, with room.
///
/// **A+1 can go one level deeper than the State before it.** A value that it replaces moves from
/// `{"blocks":{key:value}}` to `{"revert":{key:{"value":value}}}`, and a table with a single value
/// does the same. So the State at A must leave one level free. After the order nothing would cure
/// this: no setting allows more levels than the default.
pub(super) fn scan(converted: &[u8], seat: &Limits) -> Result<SnapshotNeeds> {
    let own = seat.resources;
    let depth = own.max_decode_depth.get();
    cold::needs(converted, one_level_less(seat)).map_err(|error| {
        let reason = if cold::needs(converted, own).is_ok() {
            format!(
                "a value in the State at A lies {depth} levels deep, and this seat takes no more. \
                 If A+1 replaces this value, it lies one level deeper"
            )
        } else {
            format!(
                "the State at A is damaged, or it has more than {depth} levels, a longer text \
                 than snapshot.resources.max_string_bytes = {} or a longer list than \
                 snapshot.resources.max_blob_bytes = {}",
                own.max_string_bytes, own.max_blob_bytes
            )
        };
        format!(
            "{reason} ({error}). The node of this seat would refuse the State after A+1. Compare \
             snapshot.resources in SEAT_CONFIG with the defaults of the release. \
             max_decode_depth can be at most {}: if that is not enough, this A cannot be used",
            SnapshotResourcePolicy::default().max_decode_depth
        )
        .into()
    })
}

/// Refuse a State that `finish facts`, `finish store` or a start of the new node would refuse
/// with the settings of this seat. The text names every small setting at once.
pub(super) fn state(size: &Size, seat: &Limits) -> Result<()> {
    let needs = &size.snapshot;
    let bytes = needs.payload_bytes;
    if bytes > RELEASE_LIMIT {
        return Err(format!(
            "the State after A+1 can need {bytes} bytes, and this release takes at most \
             {RELEASE_LIMIT}. No setting raises this limit. As long as the order was not given, \
             return to the old release"
        )
        .into());
    }
    let own = &seat.resources;
    // The node requires that payload, read buffer and transient bytes never become smaller in
    // this order.
    let buffer = bytes.max(seat.payload.get());
    let transient = needs.transient_bytes.max(buffer).max(seat.buffer.get());
    let small: Vec<String> = [
        ("snapshot.max_payload_bytes", seat.payload, bytes),
        ("snapshot.max_read_buffer_bytes", seat.buffer, buffer),
        (
            "snapshot.resources.max_transient_bytes",
            own.max_transient_bytes,
            transient,
        ),
        (
            "snapshot.resources.max_decode_items",
            own.max_decode_items,
            needs.decode_items,
        ),
        (
            "kura.transaction_history_bytes",
            seat.history,
            size.transactions.saturating_mul(ROW),
        ),
        // The trial used the defaults of the next two. Nothing has tried a smaller value.
        (
            "kura.native_context_archive_max_bytes",
            seat.context,
            NATIVE_CONTEXT_ARCHIVE_MAX_BYTES.get(),
        ),
        (
            "pipeline.ivm_execution_max_bytes",
            seat.execution,
            IVM_EXECUTION_MAX_BYTES.max(size.memory),
        ),
    ]
    .into_iter()
    .filter(|(_, value, needed)| value.get() < *needed)
    .map(|(name, value, needed)| format!("{name} is {value} and must be at least {needed}"))
    .collect();
    if small.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the node of this seat would not take a State of {bytes} bytes: {}. Change SEAT_CONFIG of \
         this seat, and run this step again",
        small.join("; ")
    )
    .into())
}

/// One folder to which the run writes after the order, and its disk.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) name: &'static str,
    /// The number of the disk. Two folders with one number share the free bytes.
    pub(super) disk: u64,
    pub(super) free: u64,
    /// What is written there.
    pub(super) bytes: u64,
}

/// Refuse a disk that cannot hold what is written to it. Folders on one disk are added up.
pub(super) fn disks(targets: &[Target]) -> Result<()> {
    for (index, first) in targets.iter().enumerate() {
        if targets[..index].iter().any(|one| one.disk == first.disk) {
            continue;
        }
        let disk = first.disk;
        let here = || targets.iter().filter(move |one| one.disk == disk);
        let needed = here().fold(RESERVE, |sum, one| sum.saturating_add(one.bytes));
        if needed > first.free {
            let names: Vec<&str> = here().map(|one| one.name).collect();
            return Err(format!(
                "the disk of {} has {} MiB free, and the run can need {} MiB there: for all four \
                 seats the State after A+1 in NEW_DIR, LOCAL and snapshot.store_dir and a copy of \
                 STORE in RUN, and {} MiB that must stay free. Make room on this disk",
                names.join(", "),
                first.free >> 20,
                (needed >> 20).saturating_add(1),
                RESERVE >> 20
            )
            .into());
        }
    }
    Ok(())
}

/// Ask everything before the order that this seat can know about the steps after it.
///
/// `records` is the folder of the live signing records. `size` counts the State at A, see [`size`].
/// Call it while the private copy of STORE lies in RUN: that copy is then no longer among the free
/// bytes.
pub(super) fn ask(
    places: &Places<'_>,
    records: &Path,
    store: &StoppedStore,
    size: impl FnOnce(&Limits) -> Result<Size>,
) -> Result<()> {
    let seat = Limits::of_seat(places.config, places.store)?;
    let snapshots = limits::snapshot_folder(places.config)?;
    store.require_complete()?;
    let after = size(&seat)?.after();
    state(&after, &seat)?;
    let bytes = u64::try_from(after.snapshot.payload_bytes)?.saturating_mul(SEATS);
    let copies = store.bytes()?.saturating_mul(SEATS - 1);
    disks(&targets(places, records, &snapshots, bytes, copies)?)
}

/// Every folder to which the run writes after the order, with its disk. `states` are the bytes of
/// the State files in one folder, and `copies` those of the copies of STORE in RUN.
pub(super) fn targets(
    places: &Places<'_>,
    records: &Path,
    snapshots: &Path,
    states: u64,
    copies: u64,
) -> Result<[Target; 6]> {
    let target = |name, folder: &Path, bytes| -> Result<Target> {
        let (disk, free) = disk(folder)
            .map_err(|error| format!("cannot look at the free space of {name}: {error}"))?;
        Ok(Target {
            name,
            disk,
            free,
            bytes,
        })
    };
    // The marks, the bodies and the second copies of the blocks lie beside the real folder.
    let records = records
        .canonicalize()
        .map_err(|error| format!("cannot open the signing records: {error}"))?;
    let beside = records
        .parent()
        .ok_or("no folder lies above the folder of the signing records")?;
    Ok([
        // No step before the order knows NEW_DIR. It belongs on the disk of RUN.
        target("RUN and NEW_DIR", places.run, states.saturating_add(copies))?,
        target("LOCAL", places.local, states)?,
        target("snapshot.store_dir", snapshots, states)?,
        // Each of these gets less than the reserve: both blocks and the record of A+1, the signing
        // record, and the files beside it. A seat that cannot write its record does not sign.
        target("STORE", places.store, 0)?,
        target("sumeragi.records_dir", &records, 0)?,
        target("the folder above sumeragi.records_dir", beside, 0)?,
    ])
}

/// A refusal stops this seat only before the order. After it the text is a warning.
pub(super) fn only_before(ordered: bool, found: Result<()>) -> Result<()> {
    match found {
        Err(error) if ordered => {
            diagnostic!(
                "WARNING: {error}. The order was given, so this seat goes on. Cure this before \
                 `finish`, or earlier if a block does not come."
            );
            Ok(())
        }
        found => found,
    }
}

/// The number of the disk of a folder, and its free bytes for this account.
#[cfg(unix)]
fn disk(folder: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let found = rustix::fs::statvfs(folder)?;
    let free = found.f_bavail.saturating_mul(found.f_frsize);
    Ok((folder.metadata()?.dev(), free))
}

// The seats run Linux. Other systems only build this program.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
const fn disk(_folder: &Path) -> std::io::Result<(u64, u64)> {
    Ok((0, u64::MAX))
}
