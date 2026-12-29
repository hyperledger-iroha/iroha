//! This seat's State at A, open for the execution of A+1.
//!
//! Every step before the append opens the same State in the same way: a private copy of the
//! seat's store, the converted State that the choices name, and the policy settings of the
//! seat. Those settings come from the reader that puts a public placeholder in the place of every
//! key. All other settings are the defaults of the release, and thus equal on all seats.

use super::{
    Path, Result, block_hash,
    limits::{self, RecordPlaces},
    network_id,
    pair::{Pair, made},
    proof, same_value, sha256,
    signed::Signed,
    store_copy::StoppedStore,
};
use crate::migration::node_settings;
use iroha_adoption_import::taira_cut::{RunBlock, SourceCut};
use iroha_config::{
    kura::{FsyncMode, InitMode},
    parameters::actual::Root,
};
use iroha_config_base::util::Bytes;
use iroha_core::{
    EventsSender,
    kura::{Kura, TairaArchiveV1, TairaCutPinsV1, taira_append::TairaArchiveInputs},
    runtime::lifecycle_activation::taira_migration,
    smartcontracts::isi::multisig::TairaReservationCommitment,
    state::{
        AllocationBudget, State,
        taira_successor::source::{self, SourceConfig, SourcePins},
        upgrade_checkpoint::UpgradeCheckpointV1,
    },
    sumeragi::{
        finality::build_proof,
        node::{PreparedTairaCut, TairaCutInputs, prepare_at_taira_cut},
    },
};
use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::{
    pq::TAIRA_CHAIN_ID_V1,
    taira_history::{TairaOriginV1, TairaSourceAnchorV1},
};
use iroha_fs::PrivateDirectory;
use std::{
    io::{ErrorKind, Write as _},
    path::PathBuf,
    sync::Arc,
};

/// Folder of the original proofs below ARCHIVE.
pub(super) const HISTORY: &str = "taira-history";
/// The chain discriminant of the original network, for account addresses.
const DISCRIMINANT: u16 = 369;
const EVENTS: usize = 1024;
/// What follows a refusal of A itself. No value of the choices and no file of a seat helps.
///
/// `vote` and `finish` open the State too, so the text also holds after the order.
const RETURN: &str = "This program signed nothing here. If `submit-first` was never given, no \
seat can go on from this last old block: return to the old release and freeze again. If the text \
names another allowed A, freeze after that block. If it names a trigger, its owner removes it \
first. If it names a lane, let every lane merge first, because no new block can merge what the old \
release left. If `submit-first` was given, never return to the old release: a new block can exist. \
Stop and ask";

/// The folders and files of one seat. Every path is local to that seat.
#[derive(Clone, Copy)]
pub(super) struct Places<'a> {
    pub(super) local: &'a Path,
    pub(super) archive: &'a Path,
    pub(super) store: &'a Path,
    pub(super) config: &'a Path,
    /// The folder in which the service starts this seat's node.
    pub(super) node: &'a Path,
    pub(super) run: &'a Path,
}

impl<'a> Places<'a> {
    pub(super) fn new([local, archive, store, config, node, run]: [&'a str; 6]) -> Self {
        Self {
            local: Path::new(local),
            archive: Path::new(archive),
            store: Path::new(store),
            config: Path::new(config),
            node: Path::new(node),
            run: Path::new(run),
        }
    }
}

/// The executor at A over a private copy of this seat's store.
pub(super) struct Source {
    pub(super) prepared: PreparedTairaCut,
    pub(super) state: Arc<State>,
    pub(super) events: EventsSender,
    pub(super) settings: Root,
    pub(super) budget: AllocationBudget,
    /// The seat's own store stays locked while the copy is in use.
    pub(super) store: StoppedStore,
}

impl Source {
    /// Copy the store and open `converted` as the State at A.
    ///
    /// The store must end exactly at A, `converted` must be value 2, its root with the settings
    /// of this seat must be value 3, and every lane store must end at its merge cursor. Nothing
    /// signs here.
    ///
    /// **This is the only way to a [`PreparedTairaCut`] in this program.** The preparation in
    /// the consensus code compares heights, blocks and the network, but not the content of the
    /// State. So only this function ties the State to the choices.
    pub(super) fn open(places: &Places<'_>, signed: &Signed, converted: &[u8]) -> Result<Self> {
        let choices = signed.choices();
        same_value(
            "converted_state",
            &choices.carried.converted_state,
            &sha256(converted),
            "Convert the State at A again on this seat",
        )?;
        let settings = settings(places.config, places.node)?;
        let budget = AllocationBudget::new(settings.pipeline.ivm_execution_max_bytes);
        let store = StoppedStore::open(places.store, choices.source.height)?;
        let archive = PrivateDirectory::open(places.archive)
            .map_err(|error| format!("cannot open ARCHIVE: {error}"))?;
        let origin = TairaOriginV1::authenticate(&proof(&places.archive.join(HISTORY), 1)?)?;
        let audited = TairaArchiveV1::open_at_cut(
            TAIRA_CHAIN_ID_V1,
            origin.authority(),
            &pins(&choices.source),
            &archive,
            &budget,
        )
        .map_err(|reason| format!("ARCHIVE is refused: {reason}"))?;
        let mut kura = settings.kura.clone();
        kura.init_mode = InitMode::Strict;
        kura.fsync_mode = FsyncMode::Always;
        kura.max_disk_usage_bytes = Bytes(0);
        kura.debug_output_new_blocks = false;
        // `settings` has the default of the release here. A longer index would not open in it, and
        // raising the value in SEAT_CONFIG would not help.
        kura.transaction_history_bytes = Bytes(limits::history(
            places.config,
            kura.transaction_history_bytes.get(),
        ));
        let kura = Kura::adopt_temporary_at_cut(
            &kura,
            &settings.nexus.lane_config,
            &settings.nexus.configured_lane_catalog,
            store.copy(places.run)?,
            audited,
        )
        .map_err(|error| format!("the copy of STORE is refused: {error}"))?;
        let state = source::open(
            converted,
            &SourcePins {
                cut: taira_migration::SourceCut {
                    height: choices.source.height,
                    block: choices.source.block,
                    snapshot_sha256: choices.carried.source_snapshot,
                },
                converted_sha256: choices.carried.converted_state,
                reservations: TairaReservationCommitment {
                    count: choices.reservations.count,
                    sha256: choices.reservations.sha256,
                },
                published_source: Some(choices.carried.published_source),
            },
            &SourceConfig::from_node(&settings),
            Arc::clone(&kura),
            &budget,
        )
        .map_err(|error| {
            format!(
                "{error}. To find a policy setting that differs, run `iroha3d_taira \
                 policy-sections --node-directory NODE_DIRECTORY SEAT_CONFIG` for each seat, with \
                 the two values of that seat, and then `iroha3d_taira policy-sections --compare` \
                 with the four outputs"
            )
        })?;
        let state: Arc<State> = state.into();
        let events = tokio::sync::broadcast::channel(EVENTS).0;
        let prepared = prepare_at_taira_cut(TairaCutInputs {
            state: Arc::clone(&state),
            events: events.clone(),
            lanes: kura.store_root().join("lanes"),
        })
        .map_err(|error| format!("{error}. {RETURN}"))?;
        Ok(Self {
            prepared,
            state,
            events,
            settings,
            budget,
            store,
        })
    }

    /// The audited decision of A.
    pub(super) fn archived(&self) -> Result<TairaSourceAnchorV1> {
        self.state
            .kura()
            .taira_cut_tip()
            .cloned()
            .ok_or_else(|| "the copy of STORE has no audited last block".into())
    }

    /// [`keep`] for a block that was executed again.
    pub(super) fn keep(&self, pair: &Pair, height: u64) -> Result<RunBlock> {
        keep(&self.state, pair, height)
    }
}

/// Check the final block at the tip of `state` and write its proof.
///
/// The proof comes from the certified chain of this State, which verifies the certificate.
pub(super) fn keep(state: &State, pair: &Pair, height: u64) -> Result<RunBlock> {
    let proof = build_proof(&state.view(), height)?;
    pair.keep(&proof)?;
    made(&proof)
}

/// F and A of the signed choices, for the audit of the archive.
fn pins(cut: &SourceCut) -> TairaCutPinsV1 {
    TairaCutPinsV1 {
        network: network_id(cut.network),
        foundation_height: cut.foundation_height,
        foundation_block: block_hash(cut.foundation_block),
        last_archived: cut.height,
        archived_block: block_hash(cut.block),
        archived_result: cut.result,
    }
}

/// The history of this seat up to A, for the functions of the append.
pub(super) fn archived_inputs<'a>(
    cut: &SourceCut,
    authority: &'a PublicKey,
    archive: &'a PrivateDirectory,
) -> TairaArchiveInputs<'a> {
    TairaArchiveInputs {
        network: network_id(cut.network),
        chain: TAIRA_CHAIN_ID_V1,
        authority,
        checkpoint: UpgradeCheckpointV1 {
            height: cut.foundation_height,
            block_hash: block_hash(cut.foundation_block),
        },
        last_archived: cut.height,
        archive,
    }
}

/// Refuse a RUN that lies in another folder of the run, or around one.
///
/// RUN gets a complete copy of STORE. Below STORE this copy would copy itself until the disk is
/// full. The old release also reads STORE, ARCHIVE and the records again if the seats return.
pub(super) fn apart(run: &Path, others: &[(&str, &Path)]) -> Result<()> {
    let run = place(run).map_err(|error| format!("cannot find the folder above RUN: {error}"))?;
    for (name, other) in others {
        let other = place(other).map_err(|error| format!("cannot find {name}: {error}"))?;
        if run.starts_with(&other) || other.starts_with(&run) {
            return Err(format!(
                "RUN and {name} are one folder, or one of them lies in the other. Give RUN its \
                 own folder"
            )
            .into());
        }
    }
    Ok(())
}

/// The real path of a folder. The folder itself may not exist yet, the one above it must.
fn place(path: &Path) -> std::io::Result<PathBuf> {
    match path.canonicalize() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let (Some(name), Some(parent)) = (path.file_name(), path.parent()) else {
                return Err(error);
            };
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            Ok(parent.canonicalize()?.join(name))
        }
        found => found,
    }
}

/// What a node sets once in its process before it reads a State or a transaction.
///
/// The discriminant is set for all threads, because the executor has its own.
pub(super) fn prepare_process() {
    iroha_data_model::isi::set_instruction_registry(
        iroha_data_model::instruction_registry::default(),
    );
    iroha_data_model::account::address::set_chain_discriminant(DISCRIMINANT);
}

/// The settings of this seat with a placeholder for its key.
///
/// The key is in the file itself, so its text passes through the memory of this process. Every
/// step that calls this has closed the process first; see `cutrun::run`.
///
/// The node reads a relative folder of its settings from the folder in which it is started. So
/// it counts from NODE_DIRECTORY here, never from the folder in which this program runs.
pub(super) fn settings(config: &Path, node: &Path) -> Result<Root> {
    node_settings::read(config, Some(node))
}

/// Require that ARCHIVE is the `pq-finality` that a node reads when it starts in `node`.
///
/// No setting names that folder, so the operator compares the printed one with the service. It
/// differs between the seats and goes to standard error, apart from the lines that all four
/// seats compare.
pub(super) fn node_directory(node: &Path, archive: &Path) -> Result<()> {
    if !node.is_absolute() || !node.is_dir() {
        return Err("NODE_DIRECTORY must be the absolute path of an existing folder".into());
    }
    if archive.canonicalize()? != node.canonicalize()?.join("pq-finality") {
        return Err(
            "ARCHIVE is not the folder `pq-finality` in NODE_DIRECTORY. This seat's node would \
             not read it"
                .into(),
        );
    }
    writeln!(
        std::io::stderr().lock(),
        "\nNODE_DIRECTORY {}\n\
         COMPARE: this must be the WorkingDirectory of this seat's service. The program cannot \
         check it. With the folder of another seat every step passes, and this seat does not \
         start.\n",
        node.display()
    )?;
    Ok(())
}

/// Open the place of the two final blocks: `pair` in RUN, and a second copy beside the signing
/// records of this seat.
pub(super) fn pair_folder(
    live: &RecordPlaces,
    run: &PrivateDirectory,
    signed: &Signed,
) -> Result<Pair> {
    Pair::open(run.ensure_child("pair")?, signed).with_spare(&live.records)
}

/// Open or make the private folder RUN of this seat. `others` are the folders that only this
/// step names.
pub(super) fn run_folder(
    places: &Places<'_>,
    live: &RecordPlaces,
    others: &[(&str, &Path)],
) -> Result<PrivateDirectory> {
    apart(
        places.run,
        &[
            ("LOCAL", places.local),
            ("ARCHIVE", places.archive),
            ("STORE", places.store),
            ("the signing records", &live.records),
        ],
    )?;
    apart(places.run, others)?;
    PrivateDirectory::open_or_create(places.run)
        .map_err(|error| format!("cannot use RUN as a private folder: {error}").into())
}
