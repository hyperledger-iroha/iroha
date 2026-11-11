//! Managed generation, custody, lifecycle selection and resource regression tests.

use super::*;
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::Path,
};

#[path = "attachment_installed_tests.rs"]
mod attachment_installed;
#[path = "installed_tests.rs"]
mod installed;
#[path = "installed_renewal_tests.rs"]
mod installed_renewal;

#[test]
fn global_and_private_requests_select_only_their_original_scope_prerequisites() {
    use crate::localnet::LocalnetServiceProfile;
    let launcher = PathBuf::from("installed-kagami");
    let daemon = PathBuf::from("installed-iroha3d");
    let global = LocalnetRequest::new(launcher.clone(), daemon.clone());
    let private = LocalnetRequest::private_root(launcher.clone(), daemon.clone());
    assert_eq!(global.service_profile, LocalnetServiceProfile::Standard);
    assert_eq!(private.service_profile, LocalnetServiceProfile::Standard);
    assert_eq!(
        LocalnetServiceProfile::default(),
        LocalnetServiceProfile::Standard
    );
    for request in [&global, &private] {
        assert_eq!(request.name, "local");
        assert_eq!(request.launcher, launcher);
        assert_eq!(request.daemon, daemon);
        assert_eq!(request.startup_timeout, Duration::from_secs(30));
    }
}

// These lifecycle fixtures reuse only immutable public bytes from genuine executed genesis.
// They do not cache any runtime authority, current-state observation or finalized proof.
fn standard_fixture_genesis() -> &'static (Vec<u8>, String, String) {
    static GENESIS: std::sync::OnceLock<(Vec<u8>, String, String)> = std::sync::OnceLock::new();
    GENESIS.get_or_init(|| {
        let temporary = tempfile::tempdir().unwrap();
        let ports = LocalnetPorts::reserve().unwrap();
        let prepared = crate::localnet::prepare_localnet_at(
            "fixture-genesis",
            &temporary.path().join("generation"),
            &ports,
            crate::localnet::LocalnetServiceProfile::Standard,
            None,
        )
        .unwrap();
        assert!(prepared.stream_token_authorities().unwrap().is_none());
        let genesis = iroha_fs::read_private(
            prepared
                .context
                .client_config
                .parent()
                .unwrap()
                .join("genesis.signed.nrt"),
            iroha_genesis::SIGNED_GENESIS_MAX_BYTES_V1,
        )
        .unwrap();
        // Only the public signed block is retained; the private reader zeroizes its buffer.
        (
            genesis.to_vec(),
            prepared.context.network_id,
            prepared.context.account_id,
        )
    })
}

pub(super) fn fixture(
    root: &Path,
    name: &str,
) -> (ManagedStore, PrivateDirectory, PreparedLocalnet) {
    let store = ManagedStore::open(root).unwrap();
    let networks = PrivateDirectory::open(root.join("networks")).unwrap();
    let directory = networks.create_child(name).unwrap();
    let bundle = directory.create_child("generation").unwrap();
    let (genesis, network_id, account_id) = standard_fixture_genesis();
    bundle
        .write_atomic("genesis.signed.nrt", genesis, PublishMode::CreateNew)
        .unwrap();
    bundle
        .write_atomic("client.toml", b"private config", PublishMode::CreateNew)
        .unwrap();
    let mut peers = Vec::new();
    for index in 0..4 {
        let config_name = format!("peer{index}.toml");
        bundle
            .write_atomic(&config_name, b"private node", PublishMode::CreateNew)
            .unwrap();
        peers.push(ManagedPeer {
            config_path: bundle.path().join(config_name),
            torii_url: format!("http://127.0.0.1:{}/", 19080 + index),
            log_name: format!("peer{index}.log"),
        });
    }
    let prepared = PreparedLocalnet {
        service_profile: crate::localnet::LocalnetServiceProfile::Standard,
        context: ManagedContext {
            name: name.into(),
            chain_id: "local".into(),
            network_id: network_id.clone(),
            account_id: account_id.clone(),
            dataspace_id: 0,
            dataspace_alias: "universal".into(),
            torii_url: peers[0].torii_url.clone(),
            client_config: bundle.path().join("client.toml"),
        },
        peers,
    };
    let pin = store::pin_binary(&std::env::current_exe().unwrap()).unwrap();
    let retained = RetainedLocalnet {
        root_kind: RootKind::Global,
        prepared: prepared.clone(),
        launcher: pin.clone(),
        daemon: pin,
        startup_timeout_ms: 30000,
    };
    bundle
        .write_atomic(
            MANIFEST,
            &encode(&retained).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    (store, directory, prepared)
}

#[test]
fn names_cannot_escape_the_context_root() {
    let _resources = super::native_test_guard();
    for name in [
        "",
        ".",
        "..",
        "../other",
        "foo/bar",
        "foo\\bar",
        "/tmp",
        "-bad",
        "local net",
        "日本",
    ] {
        assert!(validate_name(name).is_err(), "{name:?}");
    }
    for name in ["local", "Acme_2", "private-test"] {
        validate_name(name).unwrap();
    }
    for length in [48, 49, 63] {
        validate_name(&"x".repeat(length)).unwrap();
    }
    assert!(validate_name(&"x".repeat(64)).is_err());
}

#[test]
fn full_length_dataspace_names_retain_distinct_native_directory_identity() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let store = ManagedStore::open(&temporary.path().join("managed")).unwrap();
    let networks = PrivateDirectory::open(store.root().join("networks")).unwrap();
    for length in [49, 63] {
        let prefix = "a".repeat(length - 1);
        let names = [format!("{prefix}b"), format!("{prefix}c")];
        assert_eq!(&names[0][..48], &names[1][..48]);
        for name in &names {
            iroha_wallet::namespace::resolve_private_owner_alias(name, "admin").unwrap();
            let network = networks.ensure_child(name).unwrap();
            network
                .write_atomic("identity", name.as_bytes(), PublishMode::CreateNew)
                .unwrap();
            let attachment = store
                .publish_attachment(name, &[("identity", name.as_bytes())])
                .unwrap();
            assert_eq!(attachment.path().file_name().unwrap(), name.as_str());
        }
        for name in &names {
            let reopened = store.directory(name).unwrap();
            assert_eq!(reopened.path().file_name().unwrap(), name.as_str());
            assert_eq!(
                reopened.read("identity", 64).unwrap().as_slice(),
                name.as_bytes()
            );
            let attachment = store
                .attachments_directory()
                .unwrap()
                .unwrap()
                .open_child(name)
                .unwrap();
            assert_eq!(
                attachment.read("identity", 64).unwrap().as_slice(),
                name.as_bytes()
            );
        }
    }
    let invalid = "a".repeat(64);
    assert!(iroha_wallet::namespace::resolve_private_owner_alias(&invalid, "admin").is_err());
    assert!(store.directory(&invalid).is_err());
    assert!(
        store
            .publish_attachment(&invalid, &[("identity", b"invalid")])
            .is_err()
    );
    assert!(!store.root().join("attachments").join(&invalid).exists());
}

#[test]
fn retained_root_kind_is_mandatory_and_private_identity_cannot_replace_global() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, _) = fixture(&temporary.path().join("managed"), "local");
    let bytes = encode(&generation::read(&directory).unwrap()).unwrap();
    let mut value: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    value.as_object_mut().unwrap().remove("root_kind");
    assert!(decode::<RetainedLocalnet>(&norito::json::to_vec(&value).unwrap()).is_err());
    let spec = private_spec();
    let binary = std::env::current_exe().unwrap();
    let request = LocalnetRequest::private_root(binary.clone(), binary);
    let error = store.up_private_root(&request, &spec).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("different immutable root identity")
    );
    assert!(!directory.path().join(WORKER).exists());
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        bytes
    );
}

pub(super) fn private_spec() -> crate::sora_network::PrivateRootSpec {
    use iroha_data_model::sns::{DATASPACE_ALIAS_SUFFIX_ID, NameSelectorV1};
    let alias = "privateapp";
    let name_hash = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, alias)
        .unwrap()
        .name_hash();
    crate::sora_network::PrivateRootSpec {
        parent_network_id:
            "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
                .parse()
                .unwrap(),
        dataspace_id: iroha_model_base::topology::DataSpaceId::from_hash(&name_hash),
        dataspace_alias: alias.into(),
    }
}

#[test]
fn incomplete_managed_preparation_never_creates_a_replacement_generation() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let store = ManagedStore::open(&temporary.path().join("managed")).unwrap();
    let networks = PrivateDirectory::open(store.root().join("networks")).unwrap();
    let directory = networks.create_child("private").unwrap();
    let generation = directory.create_child("generation").unwrap();
    generation
        .write_atomic(
            "original-owner.key",
            b"retained owner custody",
            PublishMode::CreateNew,
        )
        .unwrap();
    let binary = std::env::current_exe().unwrap();
    let mut request = LocalnetRequest::private_root(binary.clone(), binary);
    request.name = "private".into();
    assert!(store.up_private_root(&request, &private_spec()).is_err());
    assert!(store.create_localnet(&request).is_err());
    assert_eq!(
        &*generation.read("original-owner.key", MAX_METADATA).unwrap(),
        b"retained owner custody"
    );
    assert!(
        !directory
            .path()
            .join(generation::DIRECTORY)
            .join(MANIFEST)
            .exists()
    );
    let generations = std::fs::read_dir(directory.path())
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_type().unwrap().is_dir())
        .count();
    assert_eq!(generations, 1);
}

#[test]
fn managed_private_preparation_retains_owner_scope_and_listener_token_after_spawn_failure() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("managed")).unwrap();
    let binary = std::env::current_exe().unwrap();
    let store = ManagedStore::open(directory.path()).unwrap();
    let mut request = LocalnetRequest::private_root(binary.clone(), binary);
    request.name = "private".into();
    request.startup_timeout = Duration::from_secs(120);
    let spec = private_spec();
    let error = store.up_private_root(&request, &spec).unwrap_err();
    // The test executable exits instead of adopting the worker's reserved listeners.
    let expected = format!(
        "listener handoff failed: owned child exited before listener adoption completed; startup cleanup is unconfirmed: {}",
        Error::Timeout(request.startup_timeout)
    );
    assert!(
        matches!(&error, Error::Invalid(message) if message == &expected),
        "expected owned worker exit during listener handoff after genuine preparation: {error}"
    );
    let prepared = store
        .prepared("private")
        .expect("genuine private preparation retained before spawn");
    assert_eq!(prepared.context.dataspace_id, spec.dataspace_id.as_u64());
    assert!(
        prepared
            .context
            .load_client_config()
            .unwrap()
            .api_token
            .is_some()
    );
    let original_config =
        iroha_fs::read_private(&prepared.context.client_config, MAX_METADATA).unwrap();
    assert!(
        store
            .up(&request)
            .unwrap_err()
            .to_string()
            .contains("different immutable root identity")
    );
    assert!(store.up_retained(&request, &prepared.context).is_err());
    assert_eq!(store.prepared("private").unwrap(), prepared);
    assert_eq!(
        &*iroha_fs::read_private(&prepared.context.client_config, MAX_METADATA).unwrap(),
        &*original_config
    );
    let mut foreign = spec;
    foreign.parent_network_id = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"different parent")),
    );
    assert!(
        store
            .up_private_root(&request, &foreign)
            .unwrap_err()
            .to_string()
            .contains("different immutable root identity")
    );
}

#[test]
fn port_reservations_are_live_and_disjoint() {
    let _resources = super::native_test_guard();
    let ports = LocalnetPorts::reserve().unwrap();
    assert_eq!(ports.reserved_count(), 8);
    let bases = [ports.base_api, ports.base_p2p];
    assert_ne!(
        ports.base_api, 8080,
        "fresh networks use an OS-assigned port"
    );
    assert_ne!(
        ports.base_p2p, 1337,
        "fresh networks use an OS-assigned port"
    );
    assert!((i32::from(bases[0]) - i32::from(bases[1])).abs() >= 4);
    let concurrent = LocalnetPorts::reserve().unwrap();
    for base in [concurrent.base_api, concurrent.base_p2p] {
        assert!(
            bases
                .iter()
                .all(|other| (i32::from(base) - i32::from(*other)).abs() >= 4)
        );
    }
    for base in bases {
        for offset in 0..4 {
            assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, base + offset)).is_err());
        }
    }
}

#[test]
fn retained_port_reservations_preserve_generated_endpoints_and_refuse_a_live_owner() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let original = LocalnetPorts::reserve().unwrap();
    let prepared = crate::localnet::prepare_localnet_at(
        "retained-listeners",
        &temporary.path().join("generation"),
        &original,
        crate::localnet::LocalnetServiceProfile::Standard,
        None,
    )
    .unwrap();
    let bases = (original.base_api, original.base_p2p);
    assert!(LocalnetPorts::reserve_prepared(&prepared).is_err());
    drop(original);
    let resumed = LocalnetPorts::reserve_prepared(&prepared).unwrap();
    assert_eq!((resumed.base_api, resumed.base_p2p), bases);
    assert_eq!(resumed.reserved_count(), 8);
    for address in listeners::expected_addresses(&prepared).unwrap() {
        assert!(TcpListener::bind(address).is_err());
    }
}

#[test]
fn stopped_context_selection_retains_identity_and_never_exposes_keys() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, _, prepared) = fixture(&temporary.path().join("managed"), "local");
    let selected = store.select("local").unwrap();
    assert_eq!(selected, prepared.context);
    assert_eq!(store.prepared("local").unwrap(), prepared);
    assert_eq!(store.context(None).unwrap(), selected);
    assert_eq!(store.contexts().unwrap(), std::slice::from_ref(&selected));
    let status = store.status("local").unwrap();
    assert_eq!(status.phase, ManagedPhase::Stopped);
    assert_eq!(store.down("local").unwrap(), status);
    let receipt = String::from_utf8(encode(&status).unwrap()).unwrap();
    assert!(!receipt.contains("private config"));
    assert!(!receipt.contains("private_key"));
    assert!(!receipt.contains("token"));
    let restored = ManagedStore::open(store.root()).unwrap();
    assert_eq!(restored.context(None).unwrap(), selected);
}

// These selection-only controls supply a status DTO, not native readiness evidence. The
// deadline/identity observer itself is exercised by the dedicated startup-selection tests.
fn selection_ready(context: &ManagedContext) -> ManagedStatus {
    ManagedStatus {
        context: context.clone(),
        phase: ManagedPhase::Ready,
        running_peers: 4,
        failure: None,
        validators: Vec::new(),
    }
}

#[test]
fn explicit_deployment_startup_preserves_absent_and_existing_workspace_selection() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("managed");
    let (store, _, a) = fixture(&root, "a");
    let (_, _, b) = fixture(&root, "b");
    let private = PrivateDirectory::open(store.root()).unwrap();

    // Exercise the actual selection owner used after either startup Ready exit. These
    // retained contexts do not claim live validators or substitute a readiness proof.
    let target = store::StartupSelection::for_requested_context(Some("b"));
    target
        .apply(&store, &b.context, || Ok(selection_ready(&b.context)))
        .unwrap();
    assert!(matches!(store.context(None), Err(Error::NoSelection)));
    assert!(!store.root().join("active.json").exists());

    store.select("a").unwrap();
    let original = private.read("active.json", MAX_METADATA).unwrap();
    for _ in 0..2 {
        // A fresh deployment and exact-journal resume use the same explicit-target policy.
        target
            .apply(&store, &b.context, || Ok(selection_ready(&b.context)))
            .unwrap();
        assert_eq!(private.read("active.json", MAX_METADATA).unwrap(), original);
        assert_eq!(store.context(None).unwrap(), a.context);
    }
    assert_eq!(store.prepared("a").unwrap(), a);
    assert_eq!(store.prepared("b").unwrap(), b);
    assert_eq!(
        ManagedStore::open(&root).unwrap().context(None).unwrap(),
        a.context
    );

    // Selection can change after target resolution. Preserve never restores a stale value.
    let target = store::StartupSelection::for_requested_context(Some("a"));
    store.select("b").unwrap();
    let current = private.read("active.json", MAX_METADATA).unwrap();
    target
        .apply(&store, &a.context, || Ok(selection_ready(&a.context)))
        .unwrap();
    assert_eq!(private.read("active.json", MAX_METADATA).unwrap(), current);
    assert_eq!(store.context(None).unwrap(), b.context);
}

#[test]
fn ordinary_and_default_startup_still_select_the_ready_environment() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("managed");
    let (store, _, a) = fixture(&root, "a");
    let (_, _, b) = fixture(&root, "b");
    // Default auto-creation has no previous selection and must persist its ready context.
    store::StartupSelection::for_requested_context(None)
        .apply(&store, &a.context, || Ok(selection_ready(&a.context)))
        .unwrap();
    assert_eq!(store.context(None).unwrap(), a.context);
    // Ordinary local/private up and explicit up_retained use Select, independently of the
    // deployment override. These checks concern selection, not native startup qualification.
    store::StartupSelection::Select
        .apply(&store, &b.context, || Ok(selection_ready(&b.context)))
        .unwrap();
    assert_eq!(store.context(None).unwrap(), b.context);
    store::StartupSelection::for_requested_context(None)
        .apply(&store, &a.context, || Ok(selection_ready(&a.context)))
        .unwrap();
    assert_eq!(store.context(None).unwrap(), a.context);
}

#[test]
fn create_only_rejects_retained_global_and_private_names_under_the_operation_lock() {
    let _resources = super::native_test_guard();
    for private_root in [false, true] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("managed");
        let (store, _, selected) = fixture(&root, "selected");
        store.select("selected").unwrap();
        let owner = PrivateDirectory::open(store.root()).unwrap();
        let active = owner.read("active.json", MAX_METADATA).unwrap();
        // A frontend's snapshot predates a second frontend publishing the same requested name.
        assert_eq!(
            store.contexts().unwrap(),
            std::slice::from_ref(&selected.context)
        );
        let directory = if private_root {
            let networks = PrivateDirectory::open(root.join("networks")).unwrap();
            let directory = networks.create_child("concurrent").unwrap();
            let binary = std::env::current_exe().unwrap();
            let mut request = LocalnetRequest::private_root(binary.clone(), binary);
            request.name = "concurrent".into();
            let operation = store::acquire(&directory, "operation.lock", &request.name).unwrap();
            let ports = LocalnetPorts::reserve().unwrap();
            generation::prepare(
                &directory,
                &request,
                RootKind::Private {
                    spec: private_spec(),
                },
                store::pin_binary(&request.launcher).unwrap(),
                store::pin_binary(&request.daemon).unwrap(),
                &ports,
            )
            .unwrap();
            drop(operation);
            directory
        } else {
            fixture(&root, "concurrent").1
        };
        let retained = generation::read(&directory).unwrap();
        let original = encode(&retained).unwrap();
        let config =
            iroha_fs::read_private(&retained.prepared.context.client_config, MAX_METADATA).unwrap();
        let mut request =
            LocalnetRequest::new(retained.launcher.path.clone(), retained.daemon.path.clone());
        request.name = "concurrent".into();
        let operation = store::acquire(&directory, "operation.lock", &request.name).unwrap();
        assert!(
            matches!(store.create_localnet(&request), Err(Error::Busy(name)) if name == request.name)
        );
        drop(operation);
        assert!(matches!(
            store.create_localnet(&request),
            Err(Error::Invalid(message)) if message.contains("already exists")
        ));
        assert_eq!(
            encode(&generation::read(&directory).unwrap()).unwrap(),
            original
        );
        assert_eq!(store.prepared(&request.name).unwrap(), retained.prepared);
        assert_eq!(
            &*iroha_fs::read_private(&retained.prepared.context.client_config, MAX_METADATA)
                .unwrap(),
            &*config
        );
        assert_eq!(owner.read("active.json", MAX_METADATA).unwrap(), active);
        assert_eq!(store.context(None).unwrap(), selected.context);
        // No control record, status, log or worker was created by either refusal.
        for name in [WORKER, STATUS, "runtime.lock", "supervisor.log"] {
            assert!(!directory.path().join(name).exists(), "unexpected {name}");
        }
        assert!(!directory.path().join(".preparing").exists());
    }
}

#[test]
fn unreadable_worker_with_held_lock_is_not_reported_stopped_or_reset() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, _) = fixture(&temporary.path().join("managed"), "local");
    let _owned = store::acquire(&directory, "runtime.lock", "local").unwrap();
    assert!(matches!(store.status("local"), Err(Error::Busy(_))));
    assert!(matches!(store.reset("local"), Err(Error::Busy(_))));
    assert!(
        directory
            .path()
            .join(generation::DIRECTORY)
            .join(MANIFEST)
            .exists()
    );
}

#[test]
fn live_worker_status_preserves_expired_observation_instead_of_ownership_conflict() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let _owned = store::acquire(&directory, "runtime.lock", "local").unwrap();
    let worker = encode(&WorkerRecord {
        token: "a".repeat(64),
    })
    .unwrap();
    directory
        .write_atomic(WORKER, &worker, PublishMode::CreateNew)
        .unwrap();
    let _listener = transport::Listener::bind(&directory).unwrap();

    let error = store
        .status_until("local", std::time::Instant::now())
        .unwrap_err();
    assert!(matches!(error, Error::Io(ref error) if error.kind() == std::io::ErrorKind::TimedOut));
    assert_eq!(
        directory.read(WORKER, MAX_METADATA).unwrap().as_slice(),
        worker
    );
    assert_eq!(store.prepared("local").unwrap(), prepared);
    assert!(matches!(store.reset("local"), Err(Error::Busy(_))));
}

#[test]
fn stopped_controller_cannot_leave_a_saved_ready_status() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    directory
        .write_atomic(
            STATUS,
            &encode(&ManagedStatus {
                context: prepared.context,
                phase: ManagedPhase::Ready,
                running_peers: 4,
                failure: None,
                validators: (0..4)
                    .map(|index| ManagedValidatorStatus {
                        index,
                        state: ManagedValidatorState::Running,
                    })
                    .collect(),
            })
            .unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    let status = store.status("local").unwrap();
    assert_eq!(status.phase, ManagedPhase::Failed);
    assert_eq!(status.running_peers, 0);
    // Without a live owner, saved process observations are not current.
    assert_eq!(status.validators, Vec::<ManagedValidatorStatus>::new());
    assert!(status.failure.unwrap().contains("unexpectedly"));
}

#[test]
fn retained_failure_keeps_the_exited_validator_that_caused_it() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let exited = ManagedValidatorStatus {
        index: 2,
        state: ManagedValidatorState::Exited {
            code: Some(101),
            signal: None,
        },
    };
    let failed = ManagedStatus {
        context: prepared.context,
        phase: ManagedPhase::Failed,
        running_peers: 0,
        failure: Some("a supervised validator exited; inspect its retained log peer2.log".into()),
        validators: vec![exited],
    };
    directory
        .write_atomic(STATUS, &encode(&failed).unwrap(), PublishMode::CreateNew)
        .unwrap();
    assert_eq!(store.status("local").unwrap(), failed);
}

#[test]
fn control_actions_and_validator_states_use_closed_tagged_json() {
    for (action, kind) in [
        (ControlAction::Status, "status"),
        (ControlAction::Down, "down"),
        (ControlAction::StartupExpired, "startup_expired"),
        (ControlAction::AttachmentStart, "attachment_start"),
        (ControlAction::AttachmentStatus, "attachment_status"),
    ] {
        let request = ControlRequest {
            token: "c".repeat(64),
            action,
        };
        let bytes = encode(&request).unwrap();
        let value: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(
            value
                .get("action")
                .and_then(|action| action.get("kind"))
                .and_then(norito::json::Value::as_str),
            Some(kind)
        );
        let decoded: ControlRequest = decode(&bytes).unwrap();
        assert_eq!(decoded.token, request.token);
        assert_eq!(decoded.action, action);
    }
    // Retired string actions, unknown kinds and smuggled fields never decode.
    for rejected in [
        r#"{"token":"t","action":"status"}"#,
        r#"{"token":"t","action":{"kind":"stop_validator"}}"#,
        r#"{"token":"t","action":{"kind":"status","value":1}}"#,
        r#"{"token":"t","action":{"kind":"status"},"extra":true}"#,
    ] {
        assert!(
            decode::<ControlRequest>(rejected.as_bytes()).is_err(),
            "{rejected}"
        );
    }
    for state in [
        ManagedValidatorState::Running,
        ManagedValidatorState::Exited {
            code: Some(101),
            signal: None,
        },
        ManagedValidatorState::Exited {
            code: None,
            signal: Some(9),
        },
    ] {
        let validator = ManagedValidatorStatus { index: 3, state };
        let decoded: ManagedValidatorStatus = decode(&encode(&validator).unwrap()).unwrap();
        assert_eq!(decoded, validator);
    }
    for rejected in [
        r#"{"index":0,"state":{"kind":"stopped"}}"#,
        r#"{"index":0,"state":{"kind":"running"},"pid":7}"#,
        r#"{"index":0,"state":{"kind":"exited","value":{"code":1,"signal":null,"log":"x"}}}"#,
    ] {
        assert!(
            decode::<ManagedValidatorStatus>(rejected.as_bytes()).is_err(),
            "{rejected}"
        );
    }
}

#[test]
fn live_foreground_start_is_distinguished_from_a_crashed_handoff() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    directory
        .write_atomic(
            STATUS,
            &encode(&ManagedStatus {
                context: prepared.context,
                phase: ManagedPhase::Starting,
                running_peers: 0,
                failure: None,
                validators: Vec::new(),
            })
            .unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    let operation = store::acquire(&directory, "operation.lock", "local").unwrap();
    assert_eq!(store.status("local").unwrap().phase, ManagedPhase::Starting);
    drop(operation);
    assert_eq!(store.status("local").unwrap().phase, ManagedPhase::Failed);
}

#[cfg(any(unix, windows))]
#[test]
fn foreground_expiry_uses_failed_startup_action_and_rejects_late_ready_or_other_identity() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let token = "d".repeat(64);
    directory
        .write_atomic(
            WORKER,
            &encode(&WorkerRecord {
                token: token.clone(),
            })
            .unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    let listener = transport::Listener::bind(&directory).unwrap();
    let failed = ManagedStatus {
        context: prepared.context.clone(),
        phase: ManagedPhase::Failed,
        running_peers: 0,
        failure: Some("startup readiness deadline expired while confirming the complete four-validator peer mesh".into()),
        validators: Vec::new(),
    };
    let mut late = failed.clone();
    late.phase = ManagedPhase::Ready;
    late.running_peers = 4;
    late.failure = None;
    let mut foreign = failed.clone();
    foreign.context.network_id.push('x');
    let expected = failed.clone();
    let late_observation = late.clone();
    let server = std::thread::spawn(move || {
        for reply in [failed, late, foreign] {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(mut connection) = listener.accept().unwrap() {
                    let request = connection.receive().unwrap();
                    assert_eq!(request.token, token);
                    assert_eq!(request.action, ControlAction::StartupExpired);
                    connection.reply(&reply).unwrap();
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
    let timeout = Duration::from_secs(30);
    let expired_start = std::time::Instant::now()
        .checked_sub(Duration::from_secs(31))
        .unwrap();
    // This first call must perform no control exchange: a late idempotent observation
    // neither selects nor stops a network that was already ready when `up` began.
    assert!(matches!(
        store::observe_startup_status(
            &directory,
            &prepared.context,
            late_observation.clone(),
            expired_start,
            timeout,
            0,
            true,
        ),
        Err(Error::Timeout(value)) if value == timeout
    ));
    assert!(matches!(
        store::observe_startup_status(&directory, &prepared.context, late_observation.clone(),
            std::time::Instant::now(), timeout, 0, true),
        Err(Error::Timeout(value)) if value == timeout
    ));
    // The same late proof during this invocation's actual startup must cancel that
    // attempt, preserving its closed failure phase rather than returning late Ready.
    assert_eq!(
        store::observe_startup_status(
            &directory,
            &prepared.context,
            late_observation,
            std::time::Instant::now(),
            timeout,
            0,
            false,
        )
        .unwrap(),
        expected
    );
    assert!(matches!(
        store::expire_startup(&directory, &prepared.context, timeout),
        Err(Error::Timeout(value)) if value == timeout
    ));
    assert!(matches!(
        store::expire_startup(&directory, &prepared.context, timeout),
        Err(Error::Invalid(_))
    ));
    server.join().unwrap();
}

#[test]
fn reset_deletes_only_a_stopped_named_context_and_preserves_selection_failure() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("managed");
    let (store, directory, _) = fixture(&root, "local");
    let (_, other, _) = fixture(&root, "other");
    store.select("local").unwrap();
    store.reset("local").unwrap();
    assert!(
        !directory
            .path()
            .join(generation::DIRECTORY)
            .join(MANIFEST)
            .exists()
    );
    assert!(directory.path().join("operation.lock").exists());
    assert!(
        other
            .path()
            .join(generation::DIRECTORY)
            .join(MANIFEST)
            .exists()
    );
    assert!(
        matches!(store.context(None), Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
    assert_eq!(store.contexts().unwrap().len(), 1);
}

#[test]
fn missing_selection_is_distinct_from_a_lost_retained_generation() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let store = ManagedStore::open(&temporary.path().join("managed")).unwrap();
    assert!(matches!(store.context(None), Err(Error::NoSelection)));
    assert!(
        matches!(store.context(Some("unknown")), Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
}

#[test]
fn prepared_bundle_rejects_remote_endpoints_missing_peers_and_path_escape() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    store::validate_prepared("local", directory.path(), &prepared, &RootKind::Global).unwrap();
    let mut changed = prepared.clone();
    changed.peers.pop();
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    let mut changed = prepared.clone();
    changed.context.dataspace_id = 2;
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    changed.context.dataspace_id = 0;
    changed.context.dataspace_alias = "foreign".into();
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    let mut changed = prepared.clone();
    changed.peers[0].torii_url = "https://taira.sora.org/".into();
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    let mut changed = prepared.clone();
    changed.peers[0].config_path = temporary.path().join("foreign.toml");
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    let mut changed = prepared.clone();
    changed.peers[0].config_path = directory.path().join("generation/../generation/peer0.toml");
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
    let mut changed = prepared;
    changed.peers[0].log_name = "../outside.log".into();
    assert!(
        store::validate_prepared("local", directory.path(), &changed, &RootKind::Global).is_err()
    );
}

#[test]
fn lifecycle_phases_have_strict_stable_json_spelling() {
    let _resources = super::native_test_guard();
    for phase in [
        ManagedPhase::Stopped,
        ManagedPhase::Starting,
        ManagedPhase::Ready,
        ManagedPhase::Failed,
    ] {
        let bytes = encode(&phase).unwrap();
        assert_eq!(bytes, format!("\"{}\"", phase.as_str()).as_bytes());
        assert_eq!(decode::<ManagedPhase>(&bytes).unwrap(), phase);
    }
    assert!(decode::<ManagedPhase>(b"\"running\"").is_err());
}

#[test]
fn changed_binary_is_rejected_before_launch() {
    use std::io::Write as _;
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let binary = temporary.path().join("daemon");
    std::fs::copy(std::env::current_exe().unwrap(), &binary).unwrap();
    // Copies inherit a read-only driver mode; make only this fixture mutable before pinning.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut permissions = std::fs::metadata(&binary).unwrap().permissions();
        permissions.set_readonly(false);
        std::fs::set_permissions(&binary, permissions).unwrap();
    }
    let pin = store::pin_binary(&binary).unwrap();
    store::verify_binary(&pin).unwrap();

    std::fs::OpenOptions::new()
        .append(true)
        .open(binary)
        .unwrap()
        .write_all(b"changed native contents")
        .unwrap();
    assert!(store::verify_binary(&pin).is_err());
}

#[test]
fn logs_return_only_the_requested_bounded_tail() {
    use std::io::Write as _;
    let _resources = super::native_test_guard();

    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, _) = fixture(&temporary.path().join("managed"), "local");
    directory
        .open_append("peer0.log")
        .unwrap()
        .write_all(b"line-one\nline-two\n")
        .unwrap();
    assert_eq!(store.logs("local", Some(0), 9).unwrap(), "line-two\n");
    assert!(store.logs("local", Some(4), 10).is_err());
    assert!(store.logs("local", None, 1024 * 1024 + 1).is_err());
    assert!(store.logs("local", None, 100).is_err());
    assert!(!directory.path().join("supervisor.log").exists());
}

#[cfg(unix)]
#[test]
fn symlinked_generation_config_is_rejected() {
    use std::os::unix::fs::symlink;
    let _resources = super::native_test_guard();

    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let path = &prepared.peers[0].config_path;
    std::fs::remove_file(path).unwrap();
    symlink(&prepared.peers[1].config_path, path).unwrap();
    assert!(
        store::validate_prepared("local", directory.path(), &prepared, &RootKind::Global).is_err()
    );
}

#[test]
fn retained_service_profile_mismatch_and_private_selection_refuse_before_generation() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let manifest = directory
        .open_child("generation")
        .unwrap()
        .read(MANIFEST, MAX_METADATA)
        .unwrap();
    let binary = std::env::current_exe().unwrap();
    let mut request = LocalnetRequest::new(binary.clone(), binary);
    request.service_profile = crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities;
    assert!(
        matches!(store.up(&request), Err(Error::Invalid(message)) if message.contains("service profile"))
    );
    assert_eq!(store.prepared("local").unwrap(), prepared);
    assert_eq!(
        directory
            .open_child("generation")
            .unwrap()
            .read(MANIFEST, MAX_METADATA)
            .unwrap()
            .as_slice(),
        manifest.as_slice()
    );
    assert!(!directory.path().join(".preparing").exists());
    request.name = "private-service".into();
    assert!(
        matches!(store.up_private_root(&request, &private_spec()), Err(Error::Invalid(message)) if message.contains("global managed root"))
    );
    assert!(!store.root().join("networks/private-service").exists());
}

#[test]
fn retained_generation_refuses_other_binaries_and_says_how_to_recover() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, _directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    // A rebuilt installation: the same program with different contents.
    let rebuilt = temporary.path().join("rebuilt-program");
    std::fs::copy(std::env::current_exe().unwrap(), &rebuilt).unwrap();
    let mut appended = std::fs::OpenOptions::new()
        .append(true)
        .open(&rebuilt)
        .unwrap();
    std::io::Write::write_all(&mut appended, b"\0").unwrap();
    drop(appended);
    let request = LocalnetRequest::new(rebuilt.clone(), rebuilt);
    let message = match store.up(&request) {
        Err(Error::RuntimeMismatch(message)) => message,
        Err(other) => panic!("expected the installation refusal, got: {other}"),
        Ok(_) => panic!("another installation must not start the retained generation"),
    };
    assert!(
        message.contains("`local` was created by different kagami and iroha3d binaries"),
        "{message}"
    );
    assert!(message.contains("reset discards its ledger"), "{message}");
    assert_eq!(store.prepared("local").unwrap(), prepared);
}

#[test]
fn retained_standard_profile_requires_original_signed_genesis_and_identity() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let _parent_profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    assert!(prepared.stream_token_authorities().unwrap().is_none());
    for literal in [
        format!(" {}", prepared.context.account_id),
        format!("{} ", prepared.context.account_id),
    ] {
        let mut noncanonical = prepared.clone();
        noncanonical.context.account_id = literal;
        assert!(noncanonical.stream_token_authorities().is_err());
    }
    let mut substituted = prepared.clone();
    substituted.context.network_id.push('x');
    assert!(substituted.stream_token_authorities().is_err());
    substituted = prepared.clone();
    substituted.context.account_id = iroha_test_samples::BOB_ID.to_string();
    assert!(substituted.stream_token_authorities().is_err());
    let bundle = directory.open_child("generation").unwrap();
    let genesis = bundle
        .read(
            "genesis.signed.nrt",
            iroha_genesis::SIGNED_GENESIS_MAX_BYTES_V1,
        )
        .unwrap();
    std::fs::remove_file(bundle.path().join("genesis.signed.nrt")).unwrap();
    assert!(
        prepared.stream_token_authorities().is_err(),
        "no absent-genesis fallback"
    );
    bundle
        .write_atomic("genesis.signed.nrt", &genesis, PublishMode::CreateNew)
        .unwrap();
    assert!(prepared.stream_token_authorities().unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn optional_store_selection_refuses_lost_parent_and_restores_original_absence() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("managed");
    let store = ManagedStore::open(&path).unwrap();
    assert!(matches!(store.context(None), Err(Error::NoSelection)));
    let displaced = temporary.path().join("original-managed");
    std::fs::rename(&path, &displaced).unwrap();
    assert!(
        matches!(store.context(None), Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
    std::fs::rename(&displaced, &path).unwrap();
    assert!(matches!(store.context(None), Err(Error::NoSelection)));
    assert!(!path.join("active.json").exists());
}

#[test]
fn startup_status_exchange_keeps_original_clocks_and_never_cancels_retained_owner() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let original = encode(&generation::read(&directory).unwrap()).unwrap();
    let token = "d".repeat(64);
    directory
        .write_atomic(
            WORKER,
            &encode(&WorkerRecord {
                token: token.clone(),
            })
            .unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    let worker_image = directory.read(WORKER, MAX_METADATA).unwrap().to_vec();
    let listener = transport::Listener::bind(&directory).unwrap();
    let ready = ManagedStatus {
        context: prepared.context,
        phase: ManagedPhase::Ready,
        running_peers: 4,
        failure: None,
        validators: Vec::new(),
    };
    let server = std::thread::spawn(move || {
        let accepted_before = std::time::Instant::now() + Duration::from_secs(5);
        let mut connection = loop {
            if let Some(connection) = listener.accept().unwrap() {
                break connection;
            }
            assert!(std::time::Instant::now() < accepted_before);
            std::thread::sleep(Duration::from_millis(1));
        };
        let request = connection.receive().unwrap();
        assert_eq!(request.token, token);
        assert_eq!(request.action, ControlAction::Status);
        std::thread::sleep(Duration::from_millis(300));
        let _ = connection.reply(&ready);
    });
    let timeout = Duration::from_millis(120);
    assert!(
        matches!(store::startup_exchange(&directory, std::time::Instant::now(), timeout, 0), Err(Error::Timeout(value)) if value == timeout)
    );
    let started = std::time::Instant::now();
    let deadline = runtime::startup_deadline(started, timeout).unwrap();
    let result = store::startup_exchange(&directory, started, timeout, deadline);
    let elapsed = started.elapsed();
    server.join().unwrap();
    assert!(
        result.is_err(),
        "a delayed healthy-owner observation must not renew readiness"
    );
    assert!(elapsed < Duration::from_secs(1));
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        original
    );
    assert_eq!(
        directory.read(WORKER, MAX_METADATA).unwrap().as_slice(),
        worker_image
    );
}

fn rebuilt_pin(path: &Path) -> BinaryPin {
    BinaryPin {
        path: path.to_path_buf(),
        blake3: "rebuilt".into(),
    }
}

#[test]
fn only_a_global_generation_that_never_became_ready_can_be_replaced_after_a_rebuild() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, _) = fixture(&temporary.path().join("managed"), "local");
    let retained = generation::read(&directory).unwrap();
    let rebuilt = rebuilt_pin(&retained.daemon.path);
    let same = (&retained.launcher, &retained.daemon);
    let changed = (&retained.launcher, &rebuilt);
    let eligible = |programs, marked, phase, journaled| {
        store::never_became_ready(&retained, programs, marked, phase, journaled)
    };
    for phase in [
        None,
        Some(ManagedPhase::Failed),
        Some(ManagedPhase::Starting),
    ] {
        assert!(eligible(changed, false, phase, false));
    }
    // The same binaries may simply retry.
    assert!(!eligible(same, false, Some(ManagedPhase::Failed), false));
    // The same contents at a new path count as a change, since the old path is what would run.
    let moved = BinaryPin {
        path: temporary.path().join("moved"),
        blake3: retained.daemon.blake3.clone(),
    };
    assert!(eligible(
        (&retained.launcher, &moved),
        false,
        Some(ManagedPhase::Failed),
        false
    ));
    // Readiness, an older store that stopped cleanly and recorded work all keep the ledger.
    assert!(!eligible(changed, true, Some(ManagedPhase::Failed), false));
    assert!(!eligible(
        changed,
        false,
        Some(ManagedPhase::Stopped),
        false
    ));
    assert!(!eligible(changed, false, Some(ManagedPhase::Ready), false));
    assert!(!eligible(changed, false, Some(ManagedPhase::Failed), true));
    // A private root keeps its identity whatever happened to it.
    let mut private = retained.clone();
    private.root_kind = RootKind::Private {
        spec: private_spec(),
    };
    assert!(!store::never_became_ready(
        &private,
        changed,
        false,
        Some(ManagedPhase::Failed),
        false
    ));
}

#[test]
fn discarding_an_unready_generation_keeps_one_that_became_ready() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let rebuilt = temporary.path().join("rebuilt");
    std::fs::copy(std::env::current_exe().unwrap(), &rebuilt).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&rebuilt, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut appended = std::fs::OpenOptions::new()
        .append(true)
        .open(&rebuilt)
        .unwrap();
    std::io::Write::write_all(&mut appended, b"\0").unwrap();
    drop(appended);
    let request = LocalnetRequest::new(rebuilt.clone(), rebuilt);

    // An unknown name has nothing to discard.
    let mut unknown = LocalnetRequest::new(request.launcher.clone(), request.daemon.clone());
    unknown.name = "other".into();
    assert!(!store.discard_unready_generation(&unknown).unwrap());

    directory
        .write_atomic(BECAME_READY, b"1", PublishMode::Replace)
        .unwrap();
    assert!(!store.discard_unready_generation(&request).unwrap());
    assert_eq!(store.prepared("local").unwrap(), prepared);

    directory.remove_private(BECAME_READY).unwrap();
    assert!(store.discard_unready_generation(&request).unwrap());
    assert!(matches!(
        store.prepared("local"),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
    ));
}

#[cfg(unix)]
fn scripted_daemon(directory: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = directory.join("iroha3d");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn rebuilt_binaries_adopt_a_stopped_localnet_only_when_the_daemon_accepts_it() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let retained = generation::read(&directory).unwrap();
    let deadline = || std::time::Instant::now() + Duration::from_secs(30);
    let budget = Duration::from_secs(30);

    // A refusal names the cause and the reset, and leaves the generation as it was.
    let refusing = scripted_daemon(
        temporary.path(),
        "echo 'Signed genesis policy mismatch: execution a != b' >&2; exit 1",
    );
    let error = store::adopt_rebuilt_programs(
        &directory,
        "local",
        retained.clone(),
        retained.launcher.clone(),
        rebuilt_pin(&refusing),
        deadline(),
        budget,
        || panic!("a global localnet has no parent attachment"),
    )
    .err()
    .unwrap();
    let message = match error {
        Error::RuntimeMismatch(message) => message,
        other => panic!("expected the mismatch refusal, got: {other}"),
    };
    assert!(
        message.contains("Signed genesis policy mismatch"),
        "{message}"
    );
    assert!(message.contains("kagami localnet reset local"), "{message}");
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        encode(&retained).unwrap()
    );

    // Acceptance records the new binaries and nothing else.
    let accepting = scripted_daemon(temporary.path(), r#"echo '{"status":"ready"}'"#);
    let adopted = store::adopt_rebuilt_programs(
        &directory,
        "local",
        retained.clone(),
        retained.launcher.clone(),
        rebuilt_pin(&accepting),
        deadline(),
        budget,
        || panic!("a global localnet has no parent attachment"),
    )
    .unwrap();
    assert_eq!(adopted.daemon.path, accepting);
    assert_eq!(adopted.daemon.blake3, "rebuilt");
    let reread = generation::read(&directory).unwrap();
    assert_eq!(reread.daemon.path, accepting);
    assert_eq!(reread.daemon.blake3, "rebuilt");
    assert_eq!(reread.prepared, prepared);
    assert_eq!(reread.root_kind, retained.root_kind);

    // A network still running on the old binaries must be stopped first.
    let runtime = store::acquire(&directory, "runtime.lock", "local").unwrap();
    let running = store::adopt_rebuilt_programs(
        &directory,
        "local",
        retained.clone(),
        retained.launcher.clone(),
        rebuilt_pin(&accepting),
        deadline(),
        budget,
        || panic!("a global localnet has no parent attachment"),
    )
    .err()
    .unwrap();
    assert!(running.to_string().contains("kagami localnet down local"));
    drop(runtime);

    // Service-authority networks stay bound to the binaries that provisioned them.
    let mut storage = retained.clone();
    storage.prepared.service_profile =
        crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities;
    let bound = store::adopt_rebuilt_programs(
        &directory,
        "local",
        storage,
        retained.launcher.clone(),
        rebuilt_pin(&accepting),
        deadline(),
        budget,
        || panic!("a global localnet has no parent attachment"),
    )
    .err()
    .unwrap();
    assert!(bound.to_string().contains("reset discards its ledger"));
}

/// A scripted daemon for both preflights. Every invocation is logged with its temporary
/// directory; `--check-replay` leaves a file there and reports the outcome named in `outcome`.
#[cfg(unix)]
fn scripted_preflight_daemon(directory: &Path, log: &Path, outcome: &Path) -> PathBuf {
    scripted_daemon(
        directory,
        &format!(
            r#"echo "$* tmp=$TMPDIR" >> '{log}'
case " $* " in
  *" --check-replay "*)
    touch "$TMPDIR/store-copy"
    outcome=$(cat '{outcome}')
    if [ "$outcome" = slow ]; then exec sleep 30; fi
    echo 'check-replay: copying the store' >&2
    echo "{{\"outcome\":\"$outcome\"}}"
    if [ "$outcome" = matched ]; then exit 0; fi
    echo 'Error: block 7 does not reproduce its certified result: world_state_root is a with this build, the certificate commits to b' >&2
    exit 1 ;;
  *) echo '{{"status":"ready"}}' ;;
esac"#,
            log = log.display(),
            outcome = outcome.display(),
        ),
    )
}

#[cfg(unix)]
#[test]
fn rebuilt_binaries_adopt_a_stopped_private_root_only_when_idle_and_its_ledgers_replay() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (_, directory, prepared) = fixture(&temporary.path().join("managed"), "local");
    let mut retained = generation::read(&directory).unwrap();
    retained.root_kind = RootKind::Private {
        spec: private_spec(),
    };
    let original = encode(&generation::read(&directory).unwrap()).unwrap();
    let deadline = || std::time::Instant::now() + Duration::from_secs(30);
    let budget = Duration::from_secs(30);
    let log = temporary.path().join("invocations");
    let outcome = temporary.path().join("outcome");
    let daemon = scripted_preflight_daemon(temporary.path(), &log, &outcome);
    let invocations = || {
        std::fs::read_to_string(&log)
            .map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let assert_scratch_removed = |calls: &[String]| {
        for call in calls.iter().filter(|call| call.contains("--check-replay")) {
            let (_, scratch) = call.rsplit_once(" tmp=").unwrap();
            assert!(!scratch.is_empty(), "{call}");
            assert!(!Path::new(scratch).exists(), "scratch {scratch} remains");
        }
    };
    let adopt = |deadline: std::time::Instant, parent_work: Option<&'static str>| {
        store::adopt_rebuilt_programs(
            &directory,
            "local",
            retained.clone(),
            retained.launcher.clone(),
            rebuilt_pin(&daemon),
            deadline,
            budget,
            move || Ok(parent_work),
        )
    };

    // Unfinished parent work refuses before any daemon runs, and never suggests a reset.
    std::fs::write(&outcome, "matched").unwrap();
    let message = adopt(
        deadline(),
        Some("the parent has not yet confirmed the registration"),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(message.contains("unfinished parent work"), "{message}");
    assert!(message.contains("not yet confirmed"), "{message}");
    assert!(message.contains("kagami localnet down local"), "{message}");
    assert!(!message.contains("localnet reset"), "{message}");
    assert!(invocations().is_empty());
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        original
    );

    // A ledger the new daemon does not reproduce keeps the original binaries.
    std::fs::write(&outcome, "diverged").unwrap();
    let message = adopt(deadline(), None).err().unwrap().to_string();
    assert!(
        message.contains("do not reproduce validator 0's ledger"),
        "{message}"
    );
    assert!(message.contains("block 7 does not reproduce"), "{message}");
    assert!(message.contains("original installation"), "{message}");
    assert!(!message.contains("localnet reset"), "{message}");
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        original
    );
    let calls = invocations();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].contains("--check-config"), "{calls:?}");
    assert!(calls[1].contains("--check-replay"), "{calls:?}");

    // A replay that outlives the budget changes nothing, names the larger-budget path and
    // removes the daemon's scratch copy.
    std::fs::remove_file(&log).unwrap();
    std::fs::write(&outcome, "slow").unwrap();
    let message = adopt(std::time::Instant::now() + Duration::from_secs(2), None)
        .err()
        .unwrap()
        .to_string();
    assert!(
        message.contains("kagami localnet up local --timeout"),
        "{message}"
    );
    assert_eq!(
        encode(&generation::read(&directory).unwrap()).unwrap(),
        original
    );
    assert_scratch_removed(&invocations());

    // Every validator's ledger replays: only the recorded binaries change.
    std::fs::remove_file(&log).unwrap();
    std::fs::write(&outcome, "matched").unwrap();
    let adopted = adopt(deadline(), None).unwrap();
    assert_eq!(adopted.daemon.path, daemon);
    assert_eq!(adopted.daemon.blake3, "rebuilt");
    let reread = generation::read(&directory).unwrap();
    assert_eq!(reread.daemon.path, daemon);
    assert_eq!(reread.root_kind, retained.root_kind);
    assert_eq!(reread.prepared, prepared);
    let calls = invocations();
    assert_eq!(calls.len(), 1 + prepared.peers.len(), "{calls:?}");
    assert!(calls[0].contains("--check-config"), "{calls:?}");
    for (call, peer) in calls[1..].iter().zip(&prepared.peers) {
        assert!(call.contains("--sora"), "{call}");
        assert!(call.contains("--check-replay"), "{call}");
        assert!(
            call.contains(&peer.config_path.display().to_string()),
            "{call}"
        );
    }
    assert_scratch_removed(&calls);

    // A validator that has not committed any block yet has nothing to reproduce.
    std::fs::write(&outcome, "empty").unwrap();
    assert!(adopt(deadline(), None).is_ok());

    // A private root still running on its original binaries must be stopped first.
    let runtime = store::acquire(&directory, "runtime.lock", "local").unwrap();
    let running = store::adopt_rebuilt_programs(
        &directory,
        "local",
        retained.clone(),
        retained.launcher.clone(),
        rebuilt_pin(&daemon),
        deadline(),
        budget,
        || panic!("parent work is never read while the root runs"),
    )
    .err()
    .unwrap();
    assert!(running.to_string().contains("kagami localnet down local"));
    drop(runtime);
}

#[test]
fn logs_name_a_missing_log_and_following_returns_only_new_text() {
    let _resources = super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, _) = fixture(&temporary.path().join("managed"), "local");
    let missing = store.logs("local", Some(1), 64).unwrap_err().to_string();
    assert!(
        missing.contains("validator 1 has not written a log yet"),
        "{missing}"
    );
    assert!(
        store
            .logs("local", None, 64)
            .unwrap_err()
            .to_string()
            .contains("supervisor has not written a log yet")
    );

    let mut log = directory.open_append("peer0.log").unwrap();
    std::io::Write::write_all(&mut log, b"first\n").unwrap();
    assert_eq!(store.log_len("local", Some(0)).unwrap(), 6);
    let (text, offset) = store.logs_since("local", Some(0), 0).unwrap();
    assert_eq!((text.as_str(), offset), ("first\n", 6));
    let (text, offset) = store.logs_since("local", Some(0), offset).unwrap();
    assert_eq!((text.as_str(), offset), ("", 6));
    std::io::Write::write_all(&mut log, b"second\n").unwrap();
    let (text, offset) = store.logs_since("local", Some(0), offset).unwrap();
    assert_eq!((text.as_str(), offset), ("second\n", 13));
    // A log that shrank, as after a reset, is read again from its start.
    let (text, offset) = store.logs_since("local", Some(0), 1000).unwrap();
    assert_eq!((text.as_str(), offset), ("first\nsecond\n", 13));
}
