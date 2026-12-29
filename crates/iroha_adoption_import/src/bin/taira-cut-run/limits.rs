//! The few settings of the seat that the steps need beside the State.
//!
//! They decide sizes and folders, and no value of the State. They are read as plain numbers and
//! texts from the file. The node's complete reader would make a signer from the key in it.

use super::{Path, Result, same_folder};
use iroha_config::parameters::{
    actual::{NodeRole, SnapshotResourcePolicy, Sumeragi},
    defaults,
};
use iroha_config_base::toml::TomlSource;
use iroha_crypto::PublicKey;
use std::{fs::Metadata, num::NonZeroUsize, path::PathBuf};

/// Memory in which a start builds the complete State, if the file does not name it.
const EXECUTION: NonZeroUsize = match NonZeroUsize::new(defaults::pipeline::IVM_EXECUTION_MAX_BYTES)
{
    Some(bytes) => bytes,
    None => NonZeroUsize::MIN,
};

/// Limits with which the node reads what `finish store` writes.
///
/// They come from the file. [`super::source::settings`] has only the defaults of the release for
/// them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// `kura.native_context_archive_max_bytes`
    pub(super) context: NonZeroUsize,
    /// `kura.transaction_history_bytes`
    pub(super) history: NonZeroUsize,
    /// `snapshot.merkle_chunk_size_bytes`
    pub(super) chunk: NonZeroUsize,
    /// `snapshot.max_payload_bytes`
    pub(super) payload: NonZeroUsize,
    /// `snapshot.max_read_buffer_bytes`
    pub(super) buffer: NonZeroUsize,
    /// `snapshot.resources`
    pub(super) resources: SnapshotResourcePolicy,
    /// `pipeline.ivm_execution_max_bytes`
    pub(super) execution: NonZeroUsize,
}

impl Limits {
    /// Read the limits. The file must name STORE and SNAPSHOT_STORE, so that a typing error
    /// cannot join the folders of two seats.
    pub(super) fn read(config: &Path, store: &Path, snapshots: &Path) -> Result<Self> {
        let source = open(config)?;
        require_folder(&source, config, "snapshot", (snapshots, "SNAPSHOT_STORE"))?;
        require_folder(&source, config, "kura", (store, "STORE"))?;
        Self::of(&source)
    }

    /// The same limits for a step without the argument SNAPSHOT_STORE.
    pub(super) fn of_seat(config: &Path, store: &Path) -> Result<Self> {
        let source = open(config)?;
        require_folder(&source, config, "kura", (store, "STORE"))?;
        Self::of(&source)
    }

    fn of(source: &TomlSource) -> Result<Self> {
        use defaults::snapshot as usual;
        let snapshot = |name, default| number(source, &["snapshot", name], default);
        let resource = |name, default| number(source, &["snapshot", "resources", name], default);
        Ok(Self {
            context: context_number(source)?,
            history: history_number(source)?,
            chunk: snapshot("merkle_chunk_size_bytes", usual::MERKLE_CHUNK_SIZE_BYTES)?,
            payload: snapshot("max_payload_bytes", usual::MAX_PAYLOAD_BYTES)?,
            buffer: snapshot("max_read_buffer_bytes", usual::MAX_READ_BUFFER_BYTES)?,
            resources: SnapshotResourcePolicy {
                max_decode_depth: resource("max_decode_depth", usual::MAX_DECODE_DEPTH)?,
                max_decode_items: resource("max_decode_items", usual::MAX_DECODE_ITEMS)?,
                max_string_bytes: resource("max_string_bytes", usual::MAX_STRING_BYTES)?,
                max_blob_bytes: resource("max_blob_bytes", usual::MAX_BLOB_BYTES)?,
                max_transient_bytes: resource("max_transient_bytes", usual::MAX_TRANSIENT_BYTES)?,
            },
            execution: number(source, &["pipeline", "ivm_execution_max_bytes"], EXECUTION)?,
        })
    }
}

/// The existing folder in which `finish store` writes the snapshot, as the file names it.
pub(super) fn snapshot_folder(config: &Path) -> Result<PathBuf> {
    let folder = named_folder(&open(config)?, config, "snapshot")?;
    if folder.is_dir() {
        return Ok(folder);
    }
    Err(format!(
        "snapshot.store_dir of SEAT_CONFIG is no existing folder: {}. `finish store` writes the \
         State after A+1 there",
        folder.display()
    )
    .into())
}

/// Where the live signing records of this seat lie, and for which key.
///
/// [`super::source::settings`] cannot tell it: that reader takes only the policies from the file,
/// and every other value there is a default of the release. A step reads this once, at its
/// beginning, and uses the one value everywhere.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RecordPlaces {
    /// `sumeragi.records_dir`
    pub(super) records: PathBuf,
    /// `sumeragi.installation_log`
    pub(super) log: PathBuf,
    /// `public_key`, the consensus key. The private key is not looked at.
    pub(super) key: PublicKey,
}

impl RecordPlaces {
    /// Find them as the node does. A named path counts from the folder of the file. Without a name
    /// they lie beside the block store and have its name.
    pub(super) fn read(config: &Path) -> Result<Self> {
        let source = open(config)?;
        let store = named_folder(&source, config, "kura")?;
        let place = |name: &str, default: fn(&Path) -> Option<PathBuf>| -> Result<PathBuf> {
            let named = source
                .table()
                .get("sumeragi")
                .and_then(|table| table.get(name));
            let Some(named) = named else {
                return default(&store).ok_or_else(|| {
                    format!("SEAT_CONFIG must name sumeragi.{name}: the store has no name").into()
                });
            };
            let named = named
                .as_str()
                .ok_or_else(|| format!("sumeragi.{name} in SEAT_CONFIG is not a text"))?;
            Ok(from_file(config, named))
        };
        Ok(Self {
            records: place("records_dir", Sumeragi::default_records_dir)?,
            log: place("installation_log", Sumeragi::default_installation_log)?,
            key: source
                .table()
                .get("public_key")
                .and_then(|key| key.as_str())
                .and_then(|key| key.parse().ok())
                .ok_or("SEAT_CONFIG names no usable public_key")?,
        })
    }

    /// Require a validator with the same records, log and key before taking the signing locks.
    ///
    /// `vote` begins with this value and reads the file again minutes later, with the key. The
    /// second copies of the final blocks and the look at the live record use the first reading.
    /// The signing uses the second one.
    pub(super) fn require_same(&self, sumeragi: &Sumeragi, key: &PublicKey) -> Result<()> {
        if sumeragi.role != NodeRole::Validator {
            return Err(
                "SEAT_CONFIG names an observer. Only a validator can vote. Nothing was signed"
                    .into(),
            );
        }
        let name = if !same_folder(&self.records, &sumeragi.records_dir) {
            "sumeragi.records_dir"
        } else if !same_folder(&self.log, &sumeragi.installation_log) {
            "sumeragi.installation_log"
        } else if self.key != *key {
            "public_key"
        } else {
            return Ok(());
        };
        Err(format!(
            "SEAT_CONFIG gives another {name} now than at the beginning of this step, or the \
             place is not there. Nothing was signed. Never start with empty or older records"
        )
        .into())
    }
}

/// A place of this program beside the folder of the signing records, with the name of that folder.
///
/// The launcher refuses an entry in the folder itself that it does not know.
pub(super) fn beside(records: &Path, end: &str) -> Result<PathBuf> {
    let records = records.canonicalize().map_err(|error| {
        format!(
            "cannot open the signing records {}: {error}",
            records.display()
        )
    })?;
    let name = records
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the name of the records folder must be plain text")?;
    Ok(records.with_file_name(format!("{name}.taira-cut-run.{end}")))
}

/// Where the driver keeps the bodies of blocks that are not final yet, beside the signing records.
///
/// A seat can be locked on a block that is not final yet, and then somebody must still have the
/// body of that block. So it lies beside the record with the lock: whoever loses the records is
/// out anyway, and the loss of RUN does not take the body. `engine.rs` gives this place to the
/// driver, and `locked.rs` looks for the bodies here.
pub(super) fn bodies(records: &Path) -> Result<PathBuf> {
    beside(records, "bodies")
}

/// The largest context record that this seat reads. The file must name STORE.
pub(super) fn context_limit(config: &Path, store: &Path) -> Result<NonZeroUsize> {
    context(&open(config)?, config, store)
}

/// The same limit for a private copy of the store.
///
/// The file names the store that this seat's node uses. The copy must be another folder, and
/// neither may lie in the other. If the named store does not exist here, nothing shows which
/// folder is the copy, so that is a refusal too.
pub(super) fn copy_limit(config: &Path, copy: &Path) -> Result<NonZeroUsize> {
    let source = open(config)?;
    let live = named_folder(&source, config, "kura")?
        .canonicalize()
        .map_err(|_| {
            "kura.store_dir of SEAT_CONFIG does not exist here, so nothing shows that STORE_COPY \
             is a copy. Run this step on the host of the seat"
        })?;
    let copy = copy
        .canonicalize()
        .map_err(|error| format!("cannot open STORE_COPY: {error}"))?;
    if copy.starts_with(&live)
        || live.starts_with(&copy)
        || same_entry(&copy.metadata()?, &live.metadata()?)
    {
        return Err(
            "STORE_COPY is the live store that SEAT_CONFIG names, or one of them lies in the \
             other. Make a private copy in another folder"
                .into(),
        );
    }
    context_number(&source)
}

/// The folder of the old SoraFS archive below the store, if the file names one itself.
pub(super) fn old_archive_name(config: &Path) -> Result<Option<String>> {
    let source = open(config)?;
    let mut value = source.table().get("sorafs");
    for name in [
        "storage",
        "provider_ingest_runtime",
        "finalized_archive",
        "relative_root",
    ] {
        value = value.and_then(|table| table.get(name));
    }
    Ok(value.and_then(|name| name.as_str()).map(str::to_owned))
}

/// A second mount of one folder has another path and the same identity.
#[cfg(unix)]
fn same_entry(one: &Metadata, other: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

// The seats run Linux. Other systems only build this program.
#[cfg(not(unix))]
fn same_entry(_one: &Metadata, _other: &Metadata) -> bool {
    false
}

fn context(source: &TomlSource, config: &Path, store: &Path) -> Result<NonZeroUsize> {
    require_folder(source, config, "kura", (store, "STORE"))?;
    context_number(source)
}

fn context_number(source: &TomlSource) -> Result<NonZeroUsize> {
    number(
        source,
        &["kura", "native_context_archive_max_bytes"],
        defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
    )
}

/// The memory in which a node keeps the index of all transactions.
fn history_number(source: &TomlSource) -> Result<NonZeroUsize> {
    let usual = usize::try_from(defaults::kura::TRANSACTION_HISTORY_BYTES.get())?;
    number(
        source,
        &["kura", "transaction_history_bytes"],
        NonZeroUsize::new(usual).unwrap_or(NonZeroUsize::MIN),
    )
}

/// The memory in which this program opens that index: `usual`, or more if the file allows more.
///
/// A smaller or unreadable value must not keep a seat from voting after the order. [`Limits`]
/// names it before the order.
pub(super) fn history(config: &Path, usual: u64) -> u64 {
    open(config)
        .and_then(|source| history_number(&source))
        .ok()
        .and_then(|own| u64::try_from(own.get()).ok())
        .map_or(usual, |own| own.max(usual))
}

fn open(config: &Path) -> Result<TomlSource> {
    TomlSource::from_file(config).map_err(|_| "SEAT_CONFIG is not a readable TOML file".into())
}

fn require_folder(
    source: &TomlSource,
    config: &Path,
    section: &str,
    (given, argument): (&Path, &str),
) -> Result<()> {
    if same_folder(&named_folder(source, config, section)?, given) {
        return Ok(());
    }
    Err(format!("{argument} is not the existing folder {section}.store_dir of SEAT_CONFIG").into())
}

/// The folder `store_dir` of a section.
fn named_folder(source: &TomlSource, config: &Path, section: &str) -> Result<PathBuf> {
    let named = source
        .table()
        .get(section)
        .and_then(|table| table.get("store_dir"))
        .and_then(|value| value.as_str())
        .ok_or_else(|| format!("SEAT_CONFIG names no {section}.store_dir"))?;
    Ok(from_file(config, named))
}

/// A relative path counts from the folder of the file, as in the node.
fn from_file(config: &Path, named: &str) -> PathBuf {
    config.parent().unwrap_or_else(|| Path::new("")).join(named)
}

/// A positive number of the file. `path` holds the names of the tables and then its own.
fn number(source: &TomlSource, path: &[&str], default: NonZeroUsize) -> Result<NonZeroUsize> {
    let mut table = Some(source.table());
    let mut value = None;
    for name in path {
        value = table.and_then(|table| table.get(*name));
        table = value.and_then(|value| value.as_table());
    }
    let Some(value) = value else {
        return Ok(default);
    };
    value
        .as_integer()
        .and_then(|number| usize::try_from(number).ok())
        .and_then(NonZeroUsize::new)
        .ok_or_else(|| {
            let name = path.join(".");
            format!("{name} in SEAT_CONFIG is not a plain positive number").into()
        })
}
