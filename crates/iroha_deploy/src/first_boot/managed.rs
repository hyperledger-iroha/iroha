//! Install the four records in the unpublished generation. A first process can be
//! interrupted anywhere, including before the daemon opens the signing store.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Result, ensure, eyre};
use iroha_config::parameters::actual::Root;
use iroha_core::sumeragi::{
    crypto::{BlsCrypto, core_key},
    driver::persist::install_records,
    records::{FileRecordStore, STORE_ID_FILE, fresh_store_id},
    startup::GENESIS_HEIGHT,
};
use iroha_data_model::sumeragi_finality::{authenticated_genesis, core_epoch};
use iroha_fs::PrivateDirectory;

use super::SUMERAGI_FIRST_BOOT_TOKEN;
use crate::custody;

/// Only the two fresh, unseeded managed generators call this function. The
/// installation belongs to the same private stage as the keys and signed genesis.
/// Any refusal abandons that stage. Never run this on a retained generation.
pub(crate) fn install_managed(
    root: &Path,
    configs: &[Root],
    paths: fn(&Path, usize) -> (PathBuf, PathBuf),
) -> Result<()> {
    let block = iroha_genesis::read_signed_genesis(&root.join("genesis.signed.nrt"))?;
    let (context, scope) = authenticated_genesis(&block)
        .map_err(|error| eyre!("cannot authenticate managed genesis: {error}"))?
        .into_parts();
    let roster = context
        .committee
        .iter()
        .map(|member| member.validator.public_key())
        .collect::<BTreeSet<_>>();
    ensure!(
        configs.len() == usize::from(crate::localnet::MANAGED_PEERS)
            && roster.len() == configs.len()
            && configs
                .iter()
                .map(|config| config.common.key_pair.public_key())
                .collect::<BTreeSet<_>>()
                == roster,
        "managed validator keys differ from signed genesis"
    );
    let crypto = BlsCrypto::new();
    let chain = &configs[0].common.chain;
    let instance = scope
        .instance_id(&crypto, context.network_id, &chain.to_string())
        .map_err(|error| eyre!("invalid managed root: {error}"))?;
    let epoch = core_epoch(&context)
        .map_err(|error| eyre!("invalid managed epoch: {error}"))?
        .id;
    for (index, config) in configs.iter().enumerate() {
        let (records, log) = paths(root, index);
        ensure!(
            config.genesis.expected_hash == block.hash()
                && &config.common.chain == chain
                && config.sumeragi.records_dir == records
                && config.sumeragi.installation_log == log,
            "managed signing store differs from its staged validator"
        );
        let key = core_key(config.common.key_pair.public_key())?;
        let state = PrivateDirectory::open(
            records
                .parent()
                .ok_or_else(|| eyre!("missing validator state"))?,
        )?;
        ensure!(
            state.read(SUMERAGI_FIRST_BOOT_TOKEN, 1)?.is_empty(),
            "invalid managed first-boot token"
        );
        // Both creates are exclusive. Neither existing nor lost history can
        // authorize installation. Spend the generator's token before any write
        // of the signing history. This off-node key remains marked as imported.
        custody::create_directory(&records)?;
        custody::write(&log, [])?;
        let consumed = state.remove_private(SUMERAGI_FIRST_BOOT_TOKEN)?;
        ensure!(consumed, "managed first-boot token disappeared");
        state.sync()?;
        let store = FileRecordStore::open(&records, &log)?;
        custody::create_directory(&store.instance_dir(&instance))?;
        install_records(
            &store,
            &crypto,
            &instance,
            epoch,
            &[(key.clone(), false)],
            GENESIS_HEIGHT,
            consumed,
            &mut fresh_store_id,
        )?;
        // Check the original private files before publication. Never copy or
        // restore a safety record, even within a single generation.
        for path in [
            records.join(STORE_ID_FILE),
            store.record_path(&instance, &key),
        ] {
            let directory = PrivateDirectory::open(
                path.parent()
                    .ok_or_else(|| eyre!("missing record parent"))?,
            )?;
            let name = path
                .file_name()
                .ok_or_else(|| eyre!("missing record name"))?;
            let file = directory.open_read(name)?;
            ensure!(file.metadata()?.len() > 0, "empty initial signing history");
        }
        require_managed_history(&records, &log)?;
        state.revalidate()?;
    }
    Ok(())
}

/// A retained launch requires the history that generation installed. The node
/// alone validates the record contents and handles record loss under §7.4 R2.
pub(crate) fn require_managed_history(records: &Path, log: &Path) -> std::io::Result<()> {
    use std::io::Error;
    let parent = records
        .parent()
        .ok_or_else(|| Error::other("missing signing store parent"))?;
    let state = PrivateDirectory::open(parent)?;
    if log.parent() != Some(parent) || state.read_optional(SUMERAGI_FIRST_BOOT_TOKEN, 1)?.is_some()
    {
        return Err(Error::other(
            "managed validator has inconsistent first-boot state",
        ));
    }
    let installation = state.open_read(
        log.file_name()
            .ok_or_else(|| Error::other("missing installation log name"))?,
    )?;
    if installation.metadata()?.len() == 0 {
        return Err(Error::other(
            "managed validator has no installation history",
        ));
    }
    state.open_child(
        records
            .file_name()
            .ok_or_else(|| Error::other("missing record directory name"))?,
    )?;
    state.revalidate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::sumeragi::{driver::traits::RecordStore as _, records::install};
    use iroha_sumeragi::safety::{RecordState, SafetyRecord};

    #[test]
    fn all_four_keys_survive_interrupted_dispatch_and_never_reseed_lost_records() {
        let _resources = crate::managed::native_test_guard();
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("generation");
        let ports = crate::managed::LocalnetPorts::reserve().unwrap();
        let prepared = crate::localnet::prepare_localnet_at(
            "local",
            &root,
            &ports,
            crate::localnet::LocalnetServiceProfile::Standard,
            None,
        )
        .unwrap();
        let configs = prepared
            .peers
            .iter()
            .map(|peer| {
                let raw = iroha_fs::read_private(&peer.config_path, 1024 * 1024).unwrap();
                crate::sora_network::parse_localnet_peer_config(
                    std::str::from_utf8(&raw).unwrap(),
                    Some(&peer.config_path),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let paths = crate::localnet::managed_record_paths;
        let block = iroha_genesis::read_signed_genesis(&root.join("genesis.signed.nrt")).unwrap();
        let (context, _) = authenticated_genesis(&block).unwrap().into_parts();
        let crypto = BlsCrypto::new();
        let instance =
            iroha_core::sumeragi::node::root_instance(&block, &prepared.context.chain_id).unwrap();
        let epoch = core_epoch(&context).unwrap().id;
        assert_eq!(configs.len(), 4);
        for (index, config) in configs.iter().enumerate() {
            let (records, log) = paths(&root, index);
            require_managed_history(&records, &log).unwrap();
            let key = core_key(config.common.key_pair.public_key()).unwrap();
            let initial = SafetyRecord::fresh(instance, epoch, key.clone(), GENESIS_HEIGHT, None)
                .encode(&crypto)
                .unwrap();
            let original_log = std::fs::read(&log).unwrap();
            let store_id = std::fs::read(records.join(STORE_ID_FILE)).unwrap();
            let keys = [(key.clone(), false)];
            // A child exits immediately after successful exec, before opening
            // its store. The next ordinary boot needs no first-boot assertion.
            let store = FileRecordStore::open(&records, &log).unwrap();
            assert_eq!(
                store.load(&instance, &key).unwrap(),
                RecordState::Present(initial.clone())
            );
            let found = install(
                &store,
                &crypto,
                &instance,
                epoch,
                &keys,
                GENESIS_HEIGHT,
                None,
            )
            .unwrap();
            assert_eq!(
                found,
                vec![(key.clone(), RecordState::Present(initial), false)]
            );
            if index == 0 {
                let record = store.record_path(&instance, &key);
                std::fs::remove_file(&record).unwrap();
                assert!(install_managed(&root, &configs, paths).is_err());
                let found = install(
                    &store,
                    &crypto,
                    &instance,
                    epoch,
                    &keys,
                    GENESIS_HEIGHT,
                    None,
                )
                .unwrap();
                assert_eq!(found, vec![(key, RecordState::Absent, false)]);
                assert!(!record.exists());
                super::super::arm(log.parent().unwrap()).unwrap();
                assert!(require_managed_history(&records, &log).is_err());
                assert!(install_managed(&root, &configs, paths).is_err());
                assert!(!record.exists());
            }
            assert_eq!(std::fs::read(log).unwrap(), original_log);
            assert_eq!(
                std::fs::read(records.join(STORE_ID_FILE)).unwrap(),
                store_id
            );
        }
    }

    #[test]
    fn missing_history_and_unspent_tokens_never_authorize_dispatch() {
        let temporary = tempfile::tempdir().unwrap();
        let state = PrivateDirectory::open_or_create(temporary.path().join("state")).unwrap();
        let records = state.path().join("records");
        let log = state.path().join("installation");
        assert!(require_managed_history(&records, &log).is_err());
        state.create_child("records").unwrap();
        assert!(require_managed_history(&records, &log).is_err());
        custody::write(&log, []).unwrap();
        assert!(require_managed_history(&records, &log).is_err());
        custody::replace(&log, [1]).unwrap();
        require_managed_history(&records, &log).unwrap();
        super::super::arm(state.path()).unwrap();
        assert!(require_managed_history(&records, &log).is_err());
        assert!(state.read(SUMERAGI_FIRST_BOOT_TOKEN, 1).unwrap().is_empty());
    }
}
