//! One explicitly authorized offline safety-record initialization before persistent startup.

use super::*;

const INTENT_FILE: &str = "sumeragi-initialize.intent.json";
const COMPLETED_FILE: &str = "sumeragi-initialize.applied.json";
#[cfg(target_os = "linux")]
const RECEIPT_LIMIT: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct InitializationIntent {
    schema: String,
    inventory_sha256: String,
    authorization_sha256: String,
    authorization_nonce: String,
    host_slug: String,
    state_root: String,
    state_device: u64,
    state_inode: u64,
    chain_id: String,
    genesis_hash: String,
    public_key: String,
    daemon_path: String,
    daemon_sha256: String,
    config_path: String,
    config_sha256: String,
    genesis_path: String,
    genesis_sha256: String,
    records_dir: String,
    installation_log: String,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct InitializationReceipt {
    schema: String,
    chain_id: String,
    genesis_hash: String,
    instance: String,
    public_key: String,
    records_dir: String,
    installation_log: String,
    store_id: String,
    record_sha256: String,
}

#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct CompletedInitialization {
    schema: String,
    intent_sha256: String,
    report: InitializationReceipt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(target_os = "linux", test))]
enum InitializationAction {
    Initialize,
    CheckOnly,
}

#[cfg(any(target_os = "linux", test))]
fn initialization_action(intent_retained: bool) -> InitializationAction {
    if intent_retained {
        InitializationAction::CheckOnly
    } else {
        InitializationAction::Initialize
    }
}

#[cfg(any(target_os = "linux", test))]
fn initialization_arguments(
    intent: &InitializationIntent,
    action: InitializationAction,
) -> Vec<OsString> {
    let mut arguments = vec![
        "--config".into(),
        intent.config_path.clone().into(),
        "--sora".into(),
    ];
    match action {
        InitializationAction::Initialize => arguments.extend([
            "--initialize-sumeragi-records".into(),
            "--sumeragi-assert-fresh-key".into(),
        ]),
        InitializationAction::CheckOnly => {
            arguments.push("--check-sumeragi-records-initialization".into());
        }
    }
    arguments
}

fn validate_initialization_receipt(
    intent: &InitializationIntent,
    receipt: &InitializationReceipt,
) -> Result<()> {
    if receipt.schema != "iroha.sumeragi.record-initialization.v1"
        || receipt.chain_id != intent.chain_id
        || receipt.genesis_hash != intent.genesis_hash
        || receipt.public_key != intent.public_key
        || receipt.records_dir != intent.records_dir
        || receipt.installation_log != intent.installation_log
    {
        return Err(eyre!(
            "offline safety-record receipt differs from the signed fresh reset"
        ));
    }
    for (label, value, length) in [
        ("initialized instance", receipt.instance.as_str(), 64),
        ("initialized store id", receipt.store_id.as_str(), 32),
        (
            "initialized record digest",
            receipt.record_sha256.as_str(),
            64,
        ),
    ] {
        super::super::validate_lower_hex(label, value, length)?;
    }
    Ok(())
}

fn expected_intent(
    admitted: &HostAdmission,
    validator: &ValidatorV1,
) -> Result<InitializationIntent> {
    if !admitted
        .inventory
        .beacon_bootstrap
        .sumeragi_assert_fresh_key
    {
        return Err(eyre!(
            "offline initialization requires the signed fresh-key assertion"
        ));
    }
    let state = Path::new(&validator.state_root);
    require_root_no_symlink_ancestors(state, "fresh validator state")?;
    verify_populated_fresh_state_for_quarantine(state, admitted)?;
    let metadata = state.metadata()?;
    let role = admitted
        .inventory
        .validators
        .iter()
        .position(|value| value.slug == validator.slug)
        .ok_or_else(|| eyre!("unknown safety-record validator role"))?;
    let public_key = admitted.inventory.validator_clients[role]
        .peer_id
        .parse::<PeerId>()?
        .public_key()
        .to_string();
    let daemon = artifact(&validator.artifacts, "iroha3d")?;
    let config = artifact(&validator.artifacts, "config")?;
    let genesis = artifact(&validator.artifacts, "genesis")?;
    for file in [daemon, config, genesis] {
        verify_regular_hash(Path::new(&file.remote_path), &file.sha256)?;
    }
    let storage = state.join("storage");
    Ok(InitializationIntent {
        schema: "iroha.taira.public-reset.sumeragi-initialize-intent.v1".into(),
        inventory_sha256: admitted.inventory_sha256.clone(),
        authorization_sha256: admitted.authorization_sha256.clone(),
        authorization_nonce: admitted.inventory.authorization_nonce.clone(),
        host_slug: validator.slug.clone(),
        state_root: validator.state_root.clone(),
        state_device: metadata.dev(),
        state_inode: metadata.ino(),
        chain_id: admitted.inventory.chain_id.clone(),
        genesis_hash: admitted.inventory.next_genesis_hash.clone(),
        public_key,
        daemon_path: daemon.remote_path.clone(),
        daemon_sha256: daemon.sha256.clone(),
        config_path: config.remote_path.clone(),
        config_sha256: config.sha256.clone(),
        genesis_path: genesis.remote_path.clone(),
        genesis_sha256: genesis.sha256.clone(),
        records_dir: storage
            .join("sumeragi-records")
            .to_string_lossy()
            .into_owned(),
        installation_log: storage
            .join("sumeragi-installation.log")
            .to_string_lossy()
            .into_owned(),
    })
}

fn validate_completed(directory: &Path, intent: &InitializationIntent) -> Result<()> {
    validate_completed_with_sync(directory, intent, sync_private_regular, sync_directory)
}

fn validate_completed_with_sync(
    directory: &Path,
    intent: &InitializationIntent,
    sync_file: impl Fn(&Path, &str) -> Result<()>,
    sync_parent: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let intent_path = directory.join(INTENT_FILE);
    let completed_path = directory.join(COMPLETED_FILE);
    let (retained, _) =
        read_private_json::<InitializationIntent>(&intent_path, "offline safety-record intent")?;
    if retained != *intent {
        return Err(eyre!(
            "offline safety-record intent differs from the current reset state identity"
        ));
    }
    let (completed, _) = read_private_json::<CompletedInitialization>(
        &completed_path,
        "offline safety-record completion",
    )?;
    if completed.schema != "iroha.taira.public-reset.sumeragi-initialize-applied.v1"
        || completed.intent_sha256 != sha256_hex(json::to_json(intent)?.as_bytes())
    {
        return Err(eyre!(
            "offline safety-record completion belongs to another initialization"
        ));
    }
    validate_initialization_receipt(intent, &completed.report)?;
    // A retained completion rename may be visible before its directory fsync.
    // Finish both verified file barriers and the namespace before allowing Start,
    // including when the live safety record has already progressed.
    sync_file(&intent_path, "offline safety-record intent")?;
    sync_file(&completed_path, "offline safety-record completion")?;
    sync_parent(directory)
}

/// Validate immutable initialization custody without replaying an assertion or inspecting a live record.
pub(super) fn verify_completed(admitted: &HostAdmission, validator: &ValidatorV1) -> Result<()> {
    let directory = ensure_host_receipt_dir(admitted)?;
    let expected = expected_intent(admitted, validator)?;
    validate_completed(&directory, &expected)
}

/// Initialize only at a newly published explicit intent; an ambiguous intent admits checks only.
#[cfg(target_os = "linux")]
pub(super) fn initialize_before_start(
    admitted: &HostAdmission,
    validator: &ValidatorV1,
) -> Result<()> {
    let directory = ensure_host_receipt_dir(admitted)?;
    let intent = expected_intent(admitted, validator)?;
    let path = directory.join(INTENT_FILE);
    let retained = path.try_exists()?
        || directory
            .join(format!(".{INTENT_FILE}.next"))
            .try_exists()?;
    if directory.join(COMPLETED_FILE).try_exists()? {
        return verify_completed(admitted, validator);
    }
    require_stopped_owner_absence(admitted)?;
    let bytes = json::to_json(&intent)?.into_bytes();
    publish_root_private_noreplace(&directory, INTENT_FILE, &bytes)?;
    let (observed, _) =
        read_private_json::<InitializationIntent>(&path, "offline safety-record intent")?;
    if observed != intent {
        return Err(eyre!(
            "offline safety-record intent differs from the current reset state identity"
        ));
    }
    let output = RealProcessRunner.run(&ProcessSpec {
        program: PathBuf::from(&intent.daemon_path),
        args: initialization_arguments(&intent, initialization_action(retained)),
        stdin_prefix: Vec::new(),
        stdin_file: None,
        stdin_files: Vec::new(),
        inherited_files: Vec::new(),
        deadline: admitted.action_deadline,
    }).map_err(|_| eyre!("offline safety-record initialization is ambiguous; only read-only reconciliation is permitted"))?;
    if !output.status.success() || output.stdout.is_empty() || output.stdout.len() > RECEIPT_LIMIT {
        return Err(eyre!(
            "offline safety-record initialization is incomplete; a retained intent permits checks only"
        ));
    }
    let receipt: InitializationReceipt = json::from_slice(&output.stdout)
        .map_err(|_| eyre!("offline safety-record initializer returned invalid public evidence"))?;
    validate_initialization_receipt(&intent, &receipt)?;
    if expected_intent(admitted, validator)? != intent {
        return Err(eyre!(
            "fresh initialization inputs changed before completion publication"
        ));
    }
    let completed = CompletedInitialization {
        schema: "iroha.taira.public-reset.sumeragi-initialize-applied.v1".into(),
        intent_sha256: sha256_hex(&bytes),
        report: receipt,
    };
    publish_root_private_noreplace(
        &directory,
        COMPLETED_FILE,
        json::to_json(&completed)?.as_bytes(),
    )?;
    validate_completed(&directory, &intent)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn initialize_before_start(_: &HostAdmission, _: &ValidatorV1) -> Result<()> {
    Err(eyre!("offline public-reset initialization requires Linux"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intent() -> InitializationIntent {
        InitializationIntent {
            schema: "iroha.taira.public-reset.sumeragi-initialize-intent.v1".into(),
            inventory_sha256: "a".repeat(64),
            authorization_sha256: "b".repeat(64),
            authorization_nonce: "c".repeat(32),
            host_slug: "taira-validator-1".into(),
            state_root: "/var/lib/taira/taira-validator-1".into(),
            state_device: 1,
            state_inode: 2,
            chain_id: "taira".into(),
            genesis_hash: "d".repeat(64),
            public_key: "selected key".into(),
            daemon_path: "/selected/bin/iroha3d_taira".into(),
            daemon_sha256: "e".repeat(64),
            config_path: "/selected/config/config.toml".into(),
            config_sha256: "f".repeat(64),
            genesis_path: "/selected/genesis.nrt".into(),
            genesis_sha256: "1".repeat(64),
            records_dir: "/state/storage/sumeragi-records".into(),
            installation_log: "/state/storage/sumeragi-installation.log".into(),
        }
    }

    #[test]
    fn ambiguous_initialization_never_reasserts_freshness() {
        let intent = intent();
        let first = initialization_arguments(&intent, initialization_action(false));
        assert!(
            first
                .iter()
                .any(|argument| argument == "--sumeragi-assert-fresh-key")
        );
        let recovered = initialization_arguments(&intent, initialization_action(true));
        assert!(
            recovered
                .iter()
                .any(|argument| argument == "--check-sumeragi-records-initialization")
        );
        assert!(
            !recovered
                .iter()
                .any(|argument| argument == "--sumeragi-assert-fresh-key")
        );
        assert!(
            !recovered
                .iter()
                .any(|argument| argument == "--initialize-sumeragi-records")
        );
    }

    #[test]
    fn initialization_receipt_rejects_foreign_identity_and_incomplete_evidence() {
        let intent = intent();
        let receipt = InitializationReceipt {
            schema: "iroha.sumeragi.record-initialization.v1".into(),
            chain_id: intent.chain_id.clone(),
            genesis_hash: intent.genesis_hash.clone(),
            instance: "2".repeat(64),
            public_key: intent.public_key.clone(),
            records_dir: intent.records_dir.clone(),
            installation_log: intent.installation_log.clone(),
            store_id: "3".repeat(32),
            record_sha256: "4".repeat(64),
        };
        validate_initialization_receipt(&intent, &receipt).unwrap();
        for case in 0..7 {
            let mut changed = receipt.clone();
            match case {
                0 => changed.genesis_hash.push('0'),
                1 => changed.public_key.push('0'),
                2 => changed.records_dir.push_str("/restored"),
                3 => changed.installation_log.push('0'),
                4 => changed.instance = "A".repeat(64),
                5 => changed.store_id.clear(),
                _ => changed.record_sha256.clear(),
            }
            assert!(
                validate_initialization_receipt(&intent, &changed).is_err(),
                "case {case}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn completed_initialization_is_bound_to_state_inode_and_original_authorization() {
        let parent = fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let directory = tempfile::Builder::new()
            .prefix("taira-record-initialization-")
            .tempdir_in(parent)
            .unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let intent = intent();
        let completed = CompletedInitialization {
            schema: "iroha.taira.public-reset.sumeragi-initialize-applied.v1".into(),
            intent_sha256: sha256_hex(json::to_json(&intent).unwrap().as_bytes()),
            report: InitializationReceipt {
                schema: "iroha.sumeragi.record-initialization.v1".into(),
                chain_id: intent.chain_id.clone(),
                genesis_hash: intent.genesis_hash.clone(),
                instance: "2".repeat(64),
                public_key: intent.public_key.clone(),
                records_dir: intent.records_dir.clone(),
                installation_log: intent.installation_log.clone(),
                store_id: "3".repeat(32),
                record_sha256: "4".repeat(64),
            },
        };
        super::super::super::inputs::write_new_private(
            &directory.path().join(INTENT_FILE),
            json::to_json(&intent).unwrap().as_bytes(),
        )
        .unwrap();
        super::super::super::inputs::write_new_private(
            &directory.path().join(COMPLETED_FILE),
            json::to_json(&completed).unwrap().as_bytes(),
        )
        .unwrap();
        validate_completed(directory.path(), &intent).unwrap();
        for case in 0..4 {
            let mut changed = intent.clone();
            match case {
                0 => changed.state_inode += 1,
                1 => changed.state_device += 1,
                2 => changed.authorization_sha256 = "f".repeat(64),
                _ => changed.daemon_sha256 = "0".repeat(64),
            }
            assert!(
                validate_completed(directory.path(), &changed).is_err(),
                "case {case}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn retained_initialization_completion_requires_file_and_namespace_durability() {
        use std::cell::RefCell;

        let parent = fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let directory = tempfile::Builder::new()
            .prefix("taira-record-initialization-replay-")
            .tempdir_in(parent)
            .unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let intent = intent();
        let completed = CompletedInitialization {
            schema: "iroha.taira.public-reset.sumeragi-initialize-applied.v1".into(),
            intent_sha256: sha256_hex(json::to_json(&intent).unwrap().as_bytes()),
            report: InitializationReceipt {
                schema: "iroha.sumeragi.record-initialization.v1".into(),
                chain_id: intent.chain_id.clone(),
                genesis_hash: intent.genesis_hash.clone(),
                instance: "2".repeat(64),
                public_key: intent.public_key.clone(),
                records_dir: intent.records_dir.clone(),
                installation_log: intent.installation_log.clone(),
                store_id: "3".repeat(32),
                record_sha256: "4".repeat(64),
            },
        };
        let intent_path = directory.path().join(INTENT_FILE);
        let completed_path = directory.path().join(COMPLETED_FILE);
        let staging_path = directory.path().join(format!(".{COMPLETED_FILE}.next"));
        super::super::super::inputs::write_new_private(
            &intent_path,
            json::to_json(&intent).unwrap().as_bytes(),
        )
        .unwrap();
        super::super::super::inputs::write_new_private(
            &staging_path,
            json::to_json(&completed).unwrap().as_bytes(),
        )
        .unwrap();
        fs::rename(&staging_path, &completed_path).unwrap();
        let progressed_record = directory.path().join("progressed.record");
        fs::write(&progressed_record, b"existing progressed safety record").unwrap();
        let retained: Vec<_> = [&intent_path, &completed_path, &progressed_record]
            .into_iter()
            .map(|path| {
                (
                    path,
                    fs::read(path).unwrap(),
                    path.metadata().unwrap().ino(),
                )
            })
            .collect();
        for failed_barrier in 0..3 {
            let observed = RefCell::new(Vec::new());
            let error = validate_completed_with_sync(
                directory.path(),
                &intent,
                |path, label| {
                    observed
                        .borrow_mut()
                        .push(path.file_name().unwrap().to_string_lossy().into_owned());
                    if observed.borrow().len() - 1 == failed_barrier {
                        return Err(eyre!("injected initialization durability failure"));
                    }
                    sync_private_regular(path, label)
                },
                |path| {
                    observed.borrow_mut().push("directory".into());
                    if failed_barrier == 2 {
                        Err(eyre!("injected initialization durability failure"))
                    } else {
                        sync_directory(path)
                    }
                },
            )
            .expect_err("every failed barrier must block completion admission before Start");
            assert!(error.to_string().contains("durability failure"));
            assert_eq!(
                *observed.borrow(),
                [INTENT_FILE, COMPLETED_FILE, "directory"][..=failed_barrier]
            );
            for (path, bytes, inode) in &retained {
                assert_eq!(&fs::read(path).unwrap(), bytes);
                assert_eq!(path.metadata().unwrap().ino(), *inode);
            }
        }
        let observed = RefCell::new(Vec::new());
        validate_completed_with_sync(
            directory.path(),
            &intent,
            |path, label| {
                observed
                    .borrow_mut()
                    .push(path.file_name().unwrap().to_string_lossy().into_owned());
                sync_private_regular(path, label)
            },
            |path| {
                observed.borrow_mut().push("directory".into());
                sync_directory(path)
            },
        )
        .unwrap();
        assert_eq!(
            *observed.borrow(),
            [INTENT_FILE, COMPLETED_FILE, "directory"]
        );
        validate_completed(directory.path(), &intent).unwrap();
        for (path, bytes, inode) in retained {
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert_eq!(path.metadata().unwrap().ino(), inode);
        }
    }
}
