//! The key and the live signing records of one seat.
//!
//! SEAT_CONFIG holds the key. Every step that reads this file calls [`protect`] and
//! [`require_private`] first, because the text of the key is in memory then, also if the step
//! does not use it. Only `vote` calls [`Seat::load`] and uses the key. It takes the node's own
//! configuration reader, and the key stays in the memory of this process. No refusal repeats a
//! part of the file.

use super::{
    Path, Result,
    guard::{Locks, REGISTER},
    limits::RecordPlaces,
    locked::{Bound, bound_by},
    network_id, same_folder,
    vote::Signer,
};
use iroha_adoption_import::taira_cut::Choices;
use iroha_config::{
    node_config::{NodeConfigOptions, PROFILE_KEY, open_node_config_source},
    parameters::{actual::Root, user},
    sora_profile::SoraProfileSelection,
};
use iroha_config_base::toml::TomlSource;
use iroha_core::sumeragi::{
    crypto::{BlsCrypto, core_key},
    records::{
        FileRecordStore,
        predecessor::{Held, Refusal},
    },
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
};
use iroha_sumeragi::{
    safety::{RecordState, read_record},
    types::Hash32,
};
use std::{fs, io, io::ErrorKind};

const NO_CONFIG: &str = "the node's reader cannot open SEAT_CONFIG. Run the node's own \
    configuration check, which says why";
/// Settings with which a node can take its consensus key from another place than this file. All
/// are at the top of the file. A file for the transport key is not among them: that key signs no
/// consensus message.
const ELSEWHERE: [&str; 4] = ["private_key_file", "extends", PROFILE_KEY, "data_dir"];

/// One validator, with its key in memory.
pub(super) struct Seat {
    pub(super) config: Root,
    /// 0 to 3, the order of the validators in the signed choices.
    pub(super) position: usize,
}

impl Seat {
    /// Read SEAT_CONFIG completely, with the key.
    ///
    /// The key must be one of the four that the choices name, and the file must name STORE and
    /// existing signing records: those of `live`, with which this step began.
    pub(super) fn load(
        config: &Path,
        store: &Path,
        choices: &Choices,
        live: &RecordPlaces,
    ) -> Result<Self> {
        let config = read(config)?;
        let own = config.common.key_pair.public_key();
        let position = choices
            .source
            .committee
            .iter()
            .position(|member| member == own)
            .ok_or("SEAT_CONFIG belongs to no validator of the signed choices")?;
        if !same_folder(&config.kura.store_dir.resolve_relative_path(), store) {
            return Err("STORE is not the block store that SEAT_CONFIG names".into());
        }
        live.require_same(&config.sumeragi, own)?;
        let seat = Self { config, position };
        seat.records()?;
        Ok(seat)
    }

    fn records(&self) -> Result<Records> {
        let sumeragi = &self.config.sumeragi;
        Records::open(
            &sumeragi.records_dir,
            &sumeragi.installation_log,
            self.config.common.key_pair.public_key(),
        )
    }
}

impl Signer for Seat {
    fn number(&self) -> usize {
        self.position + 1
    }

    /// This is the rule with which the launcher allows a rollback. It changes nothing, and it
    /// also holds while the driver of this process writes the records.
    fn only_timeouts(&self, archived: u64) -> Result<()> {
        let records = self.records()?;
        records
            .store
            .give_back(&records.crypto, &records.instance, &records.key, archived)
            .map(drop)
            .map_err(|error| {
                format!(
                    "the signing records of this seat do not allow a rollback any more: {error}. \
                     They must hold a hand-over for the last old block {archived} and nothing \
                     but timeouts after it"
                )
                .into()
            })
    }

    /// After the order the record also holds votes. The rollback then refuses it, but it names
    /// what it found, and it does that only after it has compared A with the hand-over.
    fn held(&self, archived: u64) -> Result<Held> {
        self.records()?.held(archived)
    }

    fn locks(&self) -> Result<Locks> {
        let records = self.records()?;
        let name = FileRecordStore::record_name(&records.key);
        Locks::take(
            records.store.records_dir(),
            &records.store.instance_dir(&records.instance),
            records.store.log_path(),
            name.strip_suffix(".record").unwrap_or(&name),
            Path::new(REGISTER),
        )
    }
}

/// The live record of one key in one chain. This type holds no private key.
pub(super) struct Records {
    pub(super) store: FileRecordStore,
    pub(super) crypto: BlsCrypto,
    pub(super) instance: Hash32,
    pub(super) key: iroha_sumeragi::types::PublicKey,
}

impl Records {
    /// Open the records of `key` for the global chain of the network.
    ///
    /// Both places must exist. The record store makes missing folders, and an empty one would hide
    /// the lost records.
    pub(super) fn open(records: &Path, log: &Path, key: &PublicKey) -> Result<Self> {
        if !records.is_dir() || !log.is_file() {
            return Err(
                "the live signing records of this seat are not where SEAT_CONFIG names them. \
                 Never start with empty or older records"
                    .into(),
            );
        }
        let network = network_id(TAIRA_NETWORK_ID_V1);
        let crypto = BlsCrypto::new();
        let instance =
            SumeragiRootScope::Global.instance_id(&crypto, network, TAIRA_CHAIN_ID_V1)?;
        Ok(Self {
            store: FileRecordStore::open(records, log)?,
            crypto,
            instance,
            key: core_key(key)?,
        })
    }

    /// The blocks that can still bind this key, if a run of this release left a record.
    ///
    /// This reads the record that the run writes on after the hand-over, and nothing else. The
    /// store's own `load` would leave the sign that a run has begun, and only `vote` may do that.
    pub(super) fn bound(&self) -> Result<Vec<Bound>> {
        let file = self
            .store
            .record_path(&self.instance, &self.key)
            .with_extension("successor");
        let bytes = match fs::read(&file) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            found => found?,
        };
        let state = RecordState::Present(bytes);
        let record = read_record(&self.crypto, &self.instance, &self.key, &state)
            .map_err(|error| format!("the signing record of this seat is refused: {error}"))?;
        Ok(record.as_ref().map(bound_by).unwrap_or_default())
    }

    /// What [`Signer::held`] gives for a [`Seat`].
    pub(super) fn held(&self, archived: u64) -> Result<Held> {
        let refused = |reason: &io::Error| {
            // The system refused to read a file that is there, for example with too many open
            // files. That says nothing about the records.
            if reason.raw_os_error().is_some() && reason.kind() != ErrorKind::NotFound {
                return format!(
                    "the system could not read the signing records of this seat: {reason}. Change \
                     nothing in them and start `vote` again once. If it then says that they went \
                     back or are older than a mark, never start it again"
                );
            }
            format!(
                "the signing records of this seat hold no completed hand-over from the old \
                 release for the last old block {archived}: {reason}"
            )
        };
        // A hand-over that was rolled back again still answers the second question.
        self.store
            .handed_over(&self.crypto, &self.instance, &self.key)
            .map_err(|error| refused(&error))?
            .ok_or_else(|| refused(&io::Error::other("it is not there")))?;
        match self
            .store
            .give_back(&self.crypto, &self.instance, &self.key, archived)
        {
            Ok((held, _)) => Ok(held),
            Err(error) => match error.get_ref().and_then(|error| error.downcast_ref()) {
                Some(Refusal::BlockInProgress(held) | Refusal::AboveNextHeight(held)) => Ok(*held),
                _ => Err(refused(&error).into()),
            },
        }
    }
}

/// Require a regular file of this account that nobody else can read.
///
/// On a system without these rights it only requires a regular file.
pub(super) fn require_private(path: &Path) -> Result<()> {
    let file = path
        .symlink_metadata()
        .map_err(|error| format!("cannot open SEAT_CONFIG: {error}"))?;
    if !file.is_file() {
        return Err("SEAT_CONFIG must be a regular file, not a link".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if file.mode() & 0o077 != 0 || file.uid() != rustix::process::geteuid().as_raw() {
            return Err(
                "SEAT_CONFIG holds the key of the seat. It must belong to the account that runs \
                 this step, and nobody else may read it (mode 0600)"
                    .into(),
            );
        }
    }
    Ok(())
}

/// Open the file once and read it with the node's own reader.
fn read(path: &Path) -> Result<Root> {
    require_private(path)?;
    let source = TomlSource::from_file(path).map_err(|_| NO_CONFIG)?;
    for name in ELSEWHERE {
        if source.table().contains_key(name) {
            return Err(format!("SEAT_CONFIG uses `{name}`, which can name another key").into());
        }
    }
    let (reader, _) = open_node_config_source(source, NodeConfigOptions { sora: true })
        .map_err(|_| NO_CONFIG)?
        .into_parts();
    let profile = SoraProfileSelection::from_reader(&reader);
    let mut config = reader
        .read_and_complete::<user::Root>()
        .map_err(|_| NO_CONFIG)?
        .parse()
        .map_err(|_| NO_CONFIG)?;
    profile.apply(&mut config);
    if config.common.chain.as_str() != TAIRA_CHAIN_ID_V1 {
        return Err("SEAT_CONFIG is for another chain".into());
    }
    Ok(config)
}

/// The keys of the other three seats, with their positions.
pub(super) fn others(
    committee: &[PublicKey; 4],
    own: usize,
) -> impl Iterator<Item = (usize, &PublicKey)> {
    committee
        .iter()
        .enumerate()
        .filter(move |(position, _)| *position != own)
}

/// Keep the memory of this process out of core files and debuggers, before SEAT_CONFIG is read.
///
/// The text of the file is not overwritten when it is dropped. That needs the TOML reader itself.
///
/// Unlike the seat signer this does not lock the memory: the complete State is in it, as in a
/// node, and a limit on locked memory would stop the run in the middle.
#[cfg(target_os = "linux")]
pub(super) fn protect() -> Result<()> {
    use rustix::process::{
        DumpableBehavior, Resource, Rlimit, dumpable_behavior, getrlimit, set_dumpable_behavior,
        setrlimit,
    };
    let one = Rlimit {
        current: Some(1),
        maximum: Some(1),
    };
    setrlimit(Resource::Core, one)
        .and_then(|()| set_dumpable_behavior(DumpableBehavior::NotDumpable))
        .map_err(|_| "cannot turn off core files")?;
    if getrlimit(Resource::Core) != one || dumpable_behavior() != Ok(DumpableBehavior::NotDumpable)
    {
        return Err("cannot turn off core files".into());
    }
    Ok(())
}

/// Other systems run the steps that use no key. `vote` refuses to start there, see
/// [`require_protected_system`].
#[cfg(not(target_os = "linux"))]
#[allow(clippy::unnecessary_wraps)]
pub(super) const fn protect() -> Result<()> {
    Ok(())
}

/// Refuse to use a key where [`protect`] protects nothing.
///
/// The choices name the four real validators, so every key that `vote` accepts is a real one.
pub(super) fn require_protected_system() -> Result<()> {
    if cfg!(target_os = "linux") {
        return Ok(());
    }
    Err(
        "`vote` uses the key of a validator and runs on Linux only. This system would write the \
         key into a core file"
            .into(),
    )
}
