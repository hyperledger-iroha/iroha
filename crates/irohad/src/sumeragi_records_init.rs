//! Offline, one-shot initialization of imported consensus keys at authenticated genesis.
//!
//! The host retains its intent before invoking initialization. After an ambiguous child
//! outcome it uses the read-only check; incomplete custody never reasserts freshness.

use crate::{Config, GenesisBlock, authenticated_genesis::AuthenticatedGenesis};
use iroha_config::kura::InitMode;
use iroha_core::{
    kura::Kura,
    sumeragi::{
        crypto::{BlsCrypto, core_key},
        driver::traits::{LogEntry, RecordStore},
        records::{FileRecordStore, FreshKeyAssertion, install},
        startup::GENESIS_HEIGHT,
    },
};
use iroha_sumeragi::{
    safety::{RecordState, SafetyRecord},
    types::{EpochId, Hash32, PublicKey},
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use sha2::{Digest as _, Sha256};
use std::{fs, io, num::NonZeroUsize, path::Path};

/// Exact public completion evidence, shared by initialization and read-only reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct RecordInitializationV1 {
    /// Exact first-release receipt schema.
    pub(crate) schema: String,
    /// Configured chain identity authenticated by signed genesis.
    pub(crate) chain_id: String,
    /// Canonical signed-genesis hash.
    pub(crate) genesis_hash: String,
    /// Native global instance, as 32 bytes of lowercase hexadecimal.
    pub(crate) instance: String,
    /// Canonical configured BLS-normal public key.
    pub(crate) public_key: String,
    /// Absolute safety-record directory.
    pub(crate) records_dir: String,
    /// Absolute installation log, outside the records directory.
    pub(crate) installation_log: String,
    /// Current 128-bit store identity, as 32 lowercase hexadecimal digits.
    pub(crate) store_id: String,
    /// SHA-256 of the exact current native fresh safety-record bytes.
    pub(crate) record_sha256: String,
}

/// Whether the offline action may create the first record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Requires an explicit one-shot operator assertion.
    Initialize,
    /// Reads complete existing custody; never creates or repairs it.
    Check,
}

struct Binding {
    instance: Hash32,
    epoch: EpochId,
    key: PublicKey,
}

/// Initialize or reconcile the exact genesis record while exclusively owning real Kura.
///
/// The caller must first execute the signed genesis through the daemon's existing offline
/// validation boundary. No runtime signer, Pasta seed, beacon credential, socket, or driver
/// is opened here.
pub(crate) fn run(
    config: &Config,
    genesis: &GenesisBlock,
    authenticated: &AuthenticatedGenesis,
    mode: Mode,
) -> Result<RecordInitializationV1, String> {
    if config.kura.init_mode != InitMode::Strict || !config.sumeragi.retired_keys.is_empty() {
        return Err("record initialization requires Strict mode and no retired keys".into());
    }
    let epoch = iroha_data_model::sumeragi_finality::genesis_epoch(&genesis.0)?;
    if epoch.network_id != authenticated.network_id
        || epoch.authority != authenticated.kagemusha_mint_finality_authority
        || genesis.0.hash() != config.genesis.expected_hash
    {
        return Err("record initialization differs from authenticated genesis".into());
    }
    let key = core_key(config.common.key_pair.public_key()).map_err(|error| error.to_string())?;
    if !epoch
        .committee
        .iter()
        .any(|member| member.validator.public_key() == config.common.key_pair.public_key())
    {
        return Err("record initialization key is not a signed-genesis validator".into());
    }
    let binding = Binding {
        instance: iroha_core::sumeragi::node::global_instance(
            &genesis.0,
            &config.common.chain.to_string(),
        ),
        epoch: iroha_core::sumeragi::schedule::core_epoch(&epoch)
            .map_err(|error| error.to_string())?
            .id,
        key,
    };
    let records_dir = &config.sumeragi.records_dir;
    let log_path = &config.sumeragi.installation_log;
    require_absolute_direct(records_dir, true, mode == Mode::Initialize)?;
    require_absolute_direct(log_path, false, mode == Mode::Initialize)?;
    require_absolute_direct(
        records_dir
            .parent()
            .ok_or("records directory has no parent")?,
        true,
        false,
    )?;
    require_absolute_direct(
        log_path.parent().ok_or("installation log has no parent")?,
        true,
        false,
    )?;
    let store_root = config.kura.store_dir.resolve_relative_path();
    let kura = open_kura_for_initialization(config, &store_root, mode)?;
    let height = kura
        .exact_durable_blocks_count()
        .map_err(|error| error.to_string())?;
    validate_durable_height(height)?;
    if height == 1 {
        let height_one = NonZeroUsize::new(1).expect("height one is nonzero");
        let stored = kura
            .get_block(height_one)
            .ok_or("Kura genesis body is missing")?;
        if stored.hash() != genesis.0.hash()
            || kura.get_durable_block_hash(height_one) != Some(genesis.0.hash())
        {
            return Err("Kura contains another genesis".into());
        }
    }
    // Kura remains held until every record/log read or write and receipt construction ends.
    if mode == Mode::Initialize && !records_dir.exists() {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder
            .create(records_dir)
            .map_err(|error| error.to_string())?;
        fs::File::open(
            records_dir
                .parent()
                .ok_or("records directory has no parent")?,
        )
        .and_then(|parent| parent.sync_all())
        .map_err(|error| error.to_string())?;
    }
    let store = FileRecordStore::open(records_dir, log_path).map_err(|error| error.to_string())?;
    let (store_id, bytes) = initialize_or_check(&store, &binding, mode)?;
    let receipt = RecordInitializationV1 {
        schema: "iroha.sumeragi.record-initialization.v1".into(),
        chain_id: config.common.chain.to_string(),
        genesis_hash: genesis.0.hash().to_string(),
        instance: hex::encode(binding.instance.0),
        public_key: config.common.key_pair.public_key().to_string(),
        records_dir: records_dir
            .to_str()
            .ok_or("records path is not UTF-8")?
            .into(),
        installation_log: log_path.to_str().ok_or("log path is not UTF-8")?.into(),
        store_id: format!("{store_id:032x}"),
        record_sha256: hex::encode(Sha256::digest(&bytes)),
    };
    drop(kura);
    Ok(receipt)
}

fn validate_durable_height(height: usize) -> Result<(), String> {
    if height > GENESIS_HEIGHT as usize {
        return Err("fresh record initialization refuses certified history above genesis".into());
    }
    Ok(())
}

fn open_kura_for_initialization(
    config: &Config,
    root: &Path,
    mode: Mode,
) -> Result<std::sync::Arc<Kura>, String> {
    require_absolute_direct(root, true, mode == Mode::Initialize)?;
    let lock = root.join(".kura.lock");
    let existing = lock.try_exists().map_err(|error| error.to_string())?;
    if !existing {
        if mode == Mode::Check {
            return Err("read-only record check requires an existing Kura ownership lock".into());
        }
        if root.exists() {
            for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
                if entry.map_err(|error| error.to_string())?.file_name()
                    != ".public-reset-generated-v1.json"
                {
                    return Err(
                        "missing Kura lock beside existing storage; freshness refused".into(),
                    );
                }
            }
        }
    }
    let mut kura_config = config.kura.clone();
    // Existing storage is always opened read-only. Only a never-opened fresh namespace
    // may create canonical empty Kura journals and its ownership lock.
    kura_config.init_mode = if existing {
        InitMode::Fast
    } else {
        InitMode::Strict
    };
    Kura::new_with_configured_lane_catalog(
        &kura_config,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .map(|(kura, _)| kura)
    .map_err(|error| error.to_string())
}

fn require_absolute_direct(
    path: &Path,
    directory: bool,
    allow_missing: bool,
) -> Result<(), String> {
    use std::path::Component;
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err("record initialization paths must be bounded absolute normal paths".into());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink()
                    || ancestor != path && !metadata.is_dir()
                    || ancestor == path
                        && if directory {
                            !metadata.is_dir()
                        } else {
                            !metadata.is_file()
                        }
                {
                    return Err("record initialization path has substituted file custody".into());
                }
                #[cfg(unix)]
                if metadata.is_file() {
                    use std::os::unix::fs::MetadataExt as _;
                    if metadata.nlink() != 1 {
                        return Err("record initialization file has multiple links".into());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn initialize_or_check(
    store: &FileRecordStore,
    binding: &Binding,
    mode: Mode,
) -> Result<(u128, Vec<u8>), String> {
    let crypto = BlsCrypto::new();
    let expected = SafetyRecord::fresh(
        binding.instance,
        binding.epoch,
        binding.key.clone(),
        GENESIS_HEIGHT,
        None,
    )
    .encode(&crypto)
    .map_err(|error| error.to_string())?;
    require_absolute_direct(store.log_path(), false, mode == Mode::Initialize)?;
    require_absolute_direct(
        &store.records_dir().join("store_id"),
        false,
        mode == Mode::Initialize,
    )?;
    require_absolute_direct(
        &store.record_path(&binding.instance, &binding.key),
        false,
        mode == Mode::Initialize,
    )?;
    if mode == Mode::Initialize {
        require_absolute_direct(&store.records_dir().join("store_id.tmp"), false, true)?;
        require_absolute_direct(
            &store
                .record_path(&binding.instance, &binding.key)
                .with_extension("record.tmp"),
            false,
            true,
        )?;
    }
    let log = store.log().map_err(|error| error.to_string())?;
    let loaded = store
        .load(&binding.instance, &binding.key)
        .map_err(|error| error.to_string())?;
    if let RecordState::Present(bytes) = &loaded {
        if bytes != &expected {
            return Err("existing record is corrupt, progressed, or bound to another genesis/key".into());
        }
    } else if mode == Mode::Check || log.iter().any(|entry| matches!(entry,
        LogEntry::Instance { instance, key, .. } if *instance == binding.instance && key == &binding.key))
    {
        return Err("missing safety record cannot be reinitialized after installation".into());
    }
    if mode == Mode::Initialize {
        if store
            .log_path()
            .try_exists()
            .map_err(|error| error.to_string())?
            && !store
                .installation_log_is_complete()
                .map_err(|error| error.to_string())?
        {
            return Err("incomplete installation log cannot reassert freshness".into());
        }
        if log.iter().any(|entry| match entry {
            LogEntry::Key { key, .. } => key != &binding.key,
            LogEntry::Instance { instance, key, .. } => {
                *instance != binding.instance || key != &binding.key
            }
        }) || log
            .last()
            .is_some_and(|entry| store.store_id().ok().flatten() != Some(entry.store_id()))
        {
            return Err(
                "installation log or store identity belongs to another custody history".into(),
            );
        }
        let assertion =
            FreshKeyAssertion::from_operator_flag(true).expect("explicit initialization assertion");
        install(
            store,
            &crypto,
            &binding.instance,
            binding.epoch,
            &[(binding.key.clone(), false)],
            GENESIS_HEIGHT,
            Some(&assertion),
        )
        .map_err(|error| error.to_string())?;
    }
    if !store
        .installation_log_is_complete()
        .map_err(|error| error.to_string())?
    {
        return Err("record initialization has no complete canonical installation log".into());
    }
    let log = store.log().map_err(|error| error.to_string())?;
    let store_id = store
        .store_id()
        .map_err(|error| error.to_string())?
        .ok_or("record store identity is missing")?;
    if !matches!(log.as_slice(), [LogEntry::Key { key: first, generated: false, .. }, LogEntry::Instance { instance, key, store_id: last }]
        if first == &binding.key && key == &binding.key && *instance == binding.instance && *last == store_id)
    {
        return Err(
            "record initialization log does not match its exact imported key and instance".into(),
        );
    }
    match store
        .load(&binding.instance, &binding.key)
        .map_err(|error| error.to_string())?
    {
        RecordState::Present(bytes) if bytes == expected => Ok((store_id, bytes)),
        _ => Err("record initialization did not retain the exact fresh native record".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, FileRecordStore, Binding) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store =
            FileRecordStore::open(root.join("records"), root.join("keys/install.log")).unwrap();
        let key = iroha_crypto::KeyPair::from_seed(
            b"record-initialization".to_vec(),
            iroha_crypto::Algorithm::BlsNormal,
        );
        (
            dir,
            store,
            Binding {
                instance: Hash32([0x31; 32]),
                epoch: EpochId {
                    epoch: 0,
                    context: Hash32([0x32; 32]),
                },
                key: core_key(key.public_key()).unwrap(),
            },
        )
    }

    #[test]
    fn record_initialization_requires_complete_native_custody_and_checks_without_mutation() {
        let (_dir, store, binding) = fixture();
        assert!(initialize_or_check(&store, &binding, Mode::Check).is_err());
        assert!(!store.log_path().exists());
        let result = initialize_or_check(&store, &binding, Mode::Initialize).unwrap();
        let log_before = fs::read(store.log_path()).unwrap();
        let id_before = fs::read(store.records_dir().join("store_id")).unwrap();
        assert_eq!(
            initialize_or_check(&store, &binding, Mode::Check).unwrap(),
            result
        );
        assert_eq!(fs::read(store.log_path()).unwrap(), log_before);
        assert_eq!(
            fs::read(store.records_dir().join("store_id")).unwrap(),
            id_before
        );
        assert_eq!(
            initialize_or_check(&store, &binding, Mode::Initialize).unwrap(),
            result
        );
    }

    #[test]
    fn record_initialization_refuses_record_loss_corruption_progress_and_partial_log() {
        for kind in 0..6 {
            let (_dir, store, binding) = fixture();
            initialize_or_check(&store, &binding, Mode::Initialize).unwrap();
            let path = store.record_path(&binding.instance, &binding.key);
            match kind {
                0 => fs::remove_file(&path).unwrap(),
                1 => fs::write(&path, b"corrupt").unwrap(),
                2 => {
                    let record = SafetyRecord::fresh(
                        binding.instance,
                        binding.epoch,
                        binding.key.clone(),
                        2,
                        None,
                    );
                    store
                        .write(
                            &binding.instance,
                            &binding.key,
                            &record.encode(&BlsCrypto::new()).unwrap(),
                        )
                        .unwrap();
                }
                3 => {
                    use std::io::Write as _;
                    fs::OpenOptions::new()
                        .append(true)
                        .open(store.log_path())
                        .unwrap()
                        .write_all(&[1])
                        .unwrap();
                }
                4 => fs::remove_file(store.records_dir().join("store_id")).unwrap(),
                _ => fs::write(store.records_dir().join("store_id"), b"corrupt identity").unwrap(),
            }
            let retained = fs::read(store.log_path()).unwrap();
            assert!(
                initialize_or_check(&store, &binding, Mode::Check).is_err(),
                "case {kind}"
            );
            assert!(
                initialize_or_check(&store, &binding, Mode::Initialize).is_err(),
                "case {kind}"
            );
            assert_eq!(fs::read(store.log_path()).unwrap(), retained, "case {kind}");
        }
    }

    #[test]
    fn record_initialization_read_only_recovery_never_completes_partial_first_boot() {
        for record_written in [false, true] {
            let (_dir, store, binding) = fixture();
            store.set_store_id(1).unwrap();
            store
                .append_log(&LogEntry::Key {
                    key: binding.key.clone(),
                    generated: false,
                    store_id: 1,
                })
                .unwrap();
            if record_written {
                let bytes = SafetyRecord::fresh(
                    binding.instance,
                    binding.epoch,
                    binding.key.clone(),
                    GENESIS_HEIGHT,
                    None,
                )
                .encode(&BlsCrypto::new())
                .unwrap();
                store
                    .write(&binding.instance, &binding.key, &bytes)
                    .unwrap();
            }
            let log = fs::read(store.log_path()).unwrap();
            let id = fs::read(store.records_dir().join("store_id")).unwrap();
            assert!(initialize_or_check(&store, &binding, Mode::Check).is_err());
            assert_eq!(fs::read(store.log_path()).unwrap(), log);
            assert_eq!(fs::read(store.records_dir().join("store_id")).unwrap(), id);
            assert_eq!(
                store.record_path(&binding.instance, &binding.key).exists(),
                record_written
            );
        }
    }

    #[test]
    fn record_initialization_rejects_foreign_binding_and_history_above_genesis() {
        let (_dir, store, mut binding) = fixture();
        initialize_or_check(&store, &binding, Mode::Initialize).unwrap();
        binding.instance = Hash32([0x41; 32]);
        assert!(initialize_or_check(&store, &binding, Mode::Check).is_err());
        assert!(initialize_or_check(&store, &binding, Mode::Initialize).is_err());
        assert!(validate_durable_height(0).is_ok());
        assert!(validate_durable_height(1).is_ok());
        assert!(validate_durable_height(2).is_err());
    }

    #[test]
    fn record_initialization_path_checks_refuse_relative_parent_symlink_and_missing_checks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(require_absolute_direct(Path::new("relative"), true, true).is_err());
        assert!(require_absolute_direct(&root.join("../escape"), true, true).is_err());
        assert!(require_absolute_direct(&root.join("missing"), true, false).is_err());
        assert!(require_absolute_direct(&root.join("missing"), true, true).is_ok());
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            assert!(require_absolute_direct(&link, true, false).is_err());
            let file = root.join("file");
            fs::write(&file, b"public fixture").unwrap();
            let alias = root.join("alias");
            fs::hard_link(&file, &alias).unwrap();
            assert!(require_absolute_direct(&file, false, false).is_err());
            let fifo = root.join("fifo");
            #[cfg(target_vendor = "apple")]
            #[allow(unsafe_code)]
            // rustix does not expose mkfifoat on Apple; this test owns the path.
            {
                use std::os::unix::ffi::OsStrExt as _;
                unsafe extern "C" {
                    // Apple's SDK declares mode_t as __darwin_mode_t (u16).
                    fn mkfifo(path: *const std::ffi::c_char, mode: u16) -> std::ffi::c_int;
                }
                let fifo = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
                // SAFETY: the NUL-terminated path lives through the call; the exact
                // Apple POSIX signature creates only this task-owned test FIFO.
                assert_eq!(unsafe { mkfifo(fifo.as_ptr(), 0o600) }, 0);
            }
            #[cfg(not(target_vendor = "apple"))]
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                &fifo,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )
            .unwrap();
            assert!(require_absolute_direct(&fifo, false, false).is_err());
            let socket = root.join("socket");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            assert!(require_absolute_direct(&socket, false, false).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn record_initialization_refuses_substituted_atomic_write_staging_files() {
        let (_dir, store, binding) = fixture();
        let outside = store.log_path().parent().unwrap().join("outside");
        fs::write(&outside, b"must remain untouched").unwrap();
        let temporary = store.records_dir().join("store_id.tmp");
        std::os::unix::fs::symlink(&outside, &temporary).unwrap();
        assert!(initialize_or_check(&store, &binding, Mode::Initialize).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"must remain untouched");
        assert!(!store.log_path().exists());
    }
}
