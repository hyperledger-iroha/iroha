//! Developer localnet generation tests.

use super::*;
use iroha_config::parameters::{
    actual::{self, NodeSecretFile},
    defaults::data_dir as layout,
};
use iroha_data_model::isi::staking::RegisterPublicLaneValidator;
use iroha_genesis::{RawGenesisTransaction, read_signed_genesis};
use std::{fs, str::FromStr as _};

pub(super) fn private_parent() -> (tempfile::TempDir, PathBuf) {
    let temporary = tempfile::tempdir().expect("create temporary directory");
    let private = iroha_fs::PrivateDirectory::open_or_create(temporary.path().join("private"))
        .expect("create private parent");
    let path = private.path().to_path_buf();
    (temporary, path)
}

pub(super) fn options(out_dir: PathBuf, consensus_mode: SumeragiConsensusMode) -> LocalnetOptions {
    LocalnetOptions {
        perf_profile: None,
        npos_epoch_blocks: None,
        peers: NonZeroU16::new(4).expect("non-zero peer count"),
        seed: Some("developer-localnet-tests".to_owned()),
        bind_host: "127.0.0.1".to_owned(),
        public_host: "127.0.0.1".to_owned(),
        base_api_port: 18_080,
        base_p2p_port: 18_337,
        out_dir,
        extra_accounts: 0,
        assets: Vec::new(),
        block_cadence_ms: None,
        consensus_mode,
    }
}

fn generate_into(opts: &LocalnetOptions) -> Vec<u8> {
    let mut writer = BufWriter::new(Vec::new());
    generate_localnet(opts, &mut writer).expect("generate developer localnet");
    writer.into_inner().expect("flush summary")
}

fn peer_table(out_dir: &Path, index: usize) -> toml::Table {
    fs::read_to_string(out_dir.join(format!("peer{index}.toml")))
        .expect("read generated peer config")
        .parse()
        .expect("parse generated peer config")
}

/// The key pair of one fixed secret file, after checking its record and native custody: one
/// canonical private multihash and a newline in an owner-only file of an owner-only directory.
fn node_key(out_dir: &Path, index: usize, file: NodeSecretFile) -> KeyPair {
    let data_dir = config::peer_data_dir(out_dir, index);
    let path = data_dir.secret(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode =
            |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o7777;
        assert_eq!(mode(&path), 0o600, "{} is owner-only", path.display());
        for directory in [data_dir.root().to_path_buf(), data_dir.secrets_dir()] {
            assert_eq!(
                mode(&directory),
                0o700,
                "{} is private",
                directory.display()
            );
        }
    }
    // The same private-file custody the node configuration parser and `iroha3d` apply.
    let bytes = iroha_fs::read_private(&path, iroha_crypto::MAX_PRIVATE_KEY_FILE_BYTES)
        .expect("private key file custody");
    let text = std::str::from_utf8(&bytes).expect("UTF-8 key record");
    let literal = text.strip_suffix('\n').expect("newline-terminated record");
    let exposed = ExposedPrivateKey::from_str(literal).expect("private key literal");
    assert_eq!(
        exposed
            .try_to_multihash_string()
            .expect("canonical literal"),
        literal,
        "{} holds one canonical private multihash",
        path.display()
    );
    KeyPair::from_private_key(exposed.0).expect("key pair")
}

/// A peer file names its node data directory and neither a private key nor a state path.
fn assert_data_dir_form(out_dir: &Path, render_root: &Path, index: usize) -> toml::Table {
    let rendered =
        fs::read_to_string(out_dir.join(format!("peer{index}.toml"))).expect("read peer config");
    let table: toml::Table = rendered.parse().expect("parse peer config");
    let data_dir = config::peer_data_dir(render_root, index);
    assert_eq!(table["data_dir"].as_str(), data_dir.root().to_str());
    for inline in [
        "private_key",
        "private_key_file",
        "soranet_transport_private_key",
        "soranet_transport_private_key_file",
        "soranet_transport_public_key",
    ] {
        assert!(
            !table.contains_key(inline),
            "peer{index}.toml sets {inline}"
        );
    }
    assert_eq!(
        table["streaming"]
            .as_table()
            .expect("streaming section")
            .keys()
            .collect::<Vec<_>>(),
        ["codec"],
        "the streaming identity and session store derive from data_dir"
    );
    // Every state path the layout derives, and the safety records beside the Kura store.
    for (key, _) in layout::STATE_PATHS
        .iter()
        .chain(layout::ENABLED_SERVICE_STATE_PATHS)
        .copied()
        .chain([
            (&["sumeragi", "records_dir"][..], ""),
            (&["sumeragi", "installation_log"][..], ""),
        ])
    {
        let root = toml::Value::Table(table.clone());
        let explicit = key
            .iter()
            .try_fold(&root, |value, segment| value.get(*segment))
            .is_some();
        assert!(!explicit, "peer{index}.toml sets {}", key.join("."));
    }
    let keys = [
        NodeSecretFile::Validator,
        NodeSecretFile::Transport,
        NodeSecretFile::Streaming,
    ]
    .map(|file| node_key(out_dir, index, file));
    assert_eq!(
        table["public_key"].as_str(),
        Some(keys[0].public_key().to_string().as_str()),
        "secrets/validator.key is the key of public_key"
    );
    for key in &keys {
        let literal = ExposedPrivateKey(key.private_key().clone())
            .try_to_multihash_string()
            .expect("canonical literal");
        assert!(
            !rendered.contains(&literal),
            "peer{index}.toml contains private key material"
        );
    }
    assert_eq!(
        keys[1].public_key().algorithm(),
        iroha_crypto::Algorithm::Ed25519
    );
    assert_eq!(
        keys[2].public_key().algorithm(),
        iroha_crypto::Algorithm::Ed25519
    );
    assert_ne!(keys[1].public_key(), keys[2].public_key());
    let mut entries = fs::read_dir(data_dir.secrets_dir())
        .expect("read secrets")
        .map(|entry| entry.expect("entry").file_name())
        .collect::<Vec<_>>();
    entries.sort();
    assert_eq!(
        entries,
        [
            layout::STREAMING_KEY,
            layout::TRANSPORT_KEY,
            layout::VALIDATOR_KEY
        ]
    );
    table
}

/// The loaded configuration takes its identities from `secrets/` and its state from `state/`.
fn assert_loads_from_data_dir(out_dir: &Path, index: usize, parsed: &actual::Root) {
    let data_dir = config::peer_data_dir(out_dir, index);
    assert_eq!(parsed.data_dir.as_ref(), Some(&data_dir));
    let key = |file| node_key(out_dir, index, file);
    assert_eq!(
        parsed.common.key_pair.public_key(),
        key(NodeSecretFile::Validator).public_key()
    );
    assert_eq!(
        parsed.common.soranet_transport_key_pair.public_key(),
        key(NodeSecretFile::Transport).public_key()
    );
    assert_eq!(
        parsed.streaming.key_material.identity().public_key(),
        key(NodeSecretFile::Streaming).public_key()
    );
    let state = data_dir.state_dir();
    assert_eq!(
        parsed.kura.store_dir.resolve_relative_path(),
        state.join("kura")
    );
    assert_eq!(
        parsed.snapshot.store_dir.resolve_relative_path(),
        state.join("snapshot")
    );
    assert_eq!(parsed.torii.data_dir, state.join("torii"));
    assert_eq!(
        parsed.torii.sorafs_storage.data_dir,
        config::sorafs_storage_dir(out_dir, index)
    );
    assert_eq!(parsed.streaming.session_store_dir, state.join("streaming"));
    assert_eq!(
        parsed.soracloud_runtime.state_dir,
        state.join("soracloud_runtime")
    );
    assert_eq!(
        parsed.sumeragi.records_dir,
        data_dir.root().join(config::records_dir_in_data_dir()),
        "start.sh checks exactly this directory before it consumes a first-boot token"
    );
    assert_eq!(
        parsed.sumeragi.installation_log,
        data_dir.root().join(config::installation_log_in_data_dir()),
        "start.sh checks exactly this log before it consumes a first-boot token"
    );
    assert!(
        parsed.sumeragi.installation_log.starts_with(&state),
        "the installation log stays in the node state directory"
    );
}

pub(super) fn assert_genesis_applies(out_dir: &Path) {
    let signed = read_signed_genesis(&out_dir.join("genesis.signed.nrt"))
        .expect("decode generated signed genesis");
    signed
        .validate_output_merkle_cache()
        .expect("signed genesis has authenticated execution outputs");
    for index in 0..signed.network_entrypoint_count() {
        let (_, output) = signed
            .network_output_at(u32::try_from(index).expect("genesis index fits u32"))
            .expect("every genesis input has its Network output");
        assert!(output.result.is_ok(), "genesis input {index} must apply");
    }
    let expected = fs::read_to_string(out_dir.join(GENESIS_EXPECTED_HASH_FILE))
        .expect("read genesis identity")
        .trim()
        .parse::<NetworkId>()
        .expect("parse genesis identity");
    assert_eq!(signed.hash(), expected.into_genesis_hash());
}

#[test]
fn localnet_refuses_public_chain_identities_before_creating_output() {
    let (_temporary, parent) = private_parent();
    for (index, chain) in [PUBLIC_TAIRA_CHAIN_ID, PUBLIC_NEXUS_CHAIN_ID]
        .into_iter()
        .enumerate()
    {
        let out_dir = parent.join(format!("public{index}"));
        let error = generate_localnet_with_chain(
            &options(out_dir.clone(), SumeragiConsensusMode::Npos),
            &mut BufWriter::new(Vec::new()),
            Some(chain),
            None,
        )
        .expect_err("a developer localnet cannot use a public chain identity");
        assert!(
            error.to_string().contains("kagami sora-network generate"),
            "the refusal names the Sora network command: {error}"
        );
        assert!(
            !out_dir.exists(),
            "a refused request must not create output"
        );
    }
}

#[test]
fn localnet_chain_resolution_keeps_generator_validation() {
    assert_eq!(
        resolve_localnet_chain_id(None).expect("default developer chain"),
        DEFAULT_CHAIN_ID
    );
    let custom = "6b6d7e8a-7e43-4b8e-9d1d-2d5c1e0f4a11";
    assert_eq!(
        resolve_localnet_chain_id(Some(custom)).expect("custom developer chain"),
        custom
    );
    for rejected in [
        "",
        "   ",
        " 6b6d7e8a-7e43-4b8e-9d1d-2d5c1e0f4a11",
        "iroha3-taira",
        "iroha3-nexus",
        "cbdc16",
    ] {
        assert!(
            resolve_localnet_chain_id(Some(rejected)).is_err(),
            "developer chain identity {rejected:?} must be rejected"
        );
    }
}

#[test]
fn developer_bundle_is_minimal_and_loads_like_the_node() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("network");
    let summary = String::from_utf8(generate_into(&options(
        out_dir.clone(),
        SumeragiConsensusMode::Permissioned,
    )))
    .expect("UTF-8 summary");
    assert!(summary.contains("consensus_mode: permissioned"));
    assert!(summary.contains("validator_algorithm: bls_normal"));
    assert!(summary.contains("next_start: cd "));
    assert!(
        summary.contains(&format!(
            "node_data_dirs: {}\n",
            out_dir.join("nodes").display()
        )),
        "the summary names where validator keys and state live: {summary}"
    );
    for present in [
        ".gitignore",
        "README.md",
        "client.toml",
        "genesis.json",
        "genesis.signed.nrt",
        "nexus-amx-context.v1.bin",
        GENESIS_EXPECTED_HASH_FILE,
        GENESIS_PUBLIC_KEY_FILE,
        GENESIS_PRIVATE_KEY_FILE,
        "start.sh",
        "stop.sh",
        "runtime/operator-signer.key",
        config::RANS_TABLE_RELATIVE_PATH,
    ] {
        assert!(
            out_dir.join(present).is_file(),
            "{present} must be generated"
        );
    }
    for production_only in [
        "alias-setup.intent.json",
        "runtime/onboarding.token",
        "runtime/onboarding-signer.key",
        "runtime/ledger-signer.key",
    ] {
        assert!(
            !out_dir.join(production_only).exists(),
            "{production_only} belongs to Sora network bundles"
        );
    }
    for retired in ["state", "storage"] {
        assert!(
            !out_dir.join(retired).exists(),
            "validator state lives under nodes/peerN/state, not {retired}/"
        );
    }
    assert_genesis_applies(&out_dir);
    let signed_hash = read_signed_genesis(&out_dir.join("genesis.signed.nrt"))
        .expect("decode signed genesis")
        .hash();
    for index in 0..4 {
        let path = out_dir.join(format!("peer{index}.toml"));
        let rendered = fs::read_to_string(&path).expect("read peer config");
        let parsed = config::parse_peer_config(&rendered, &path).expect("node accepts peer config");
        assert_eq!(parsed.genesis.expected_hash, signed_hash);
        assert_loads_from_data_dir(&out_dir, index, &parsed);
        let table = assert_data_dir_form(&out_dir, &out_dir, index);
        // A standalone bundle without a performance profile leaves pool sizing to the node.
        assert!(!table.contains_key("concurrency"));
        assert!(!table.contains_key("pipeline"));
        let torii = table["torii"].as_table().expect("torii section");
        for absent in ["faucet", "account_onboarding", "peer_telemetry_urls", "mcp"] {
            assert!(
                !torii.contains_key(absent),
                "torii.{absent} is not generated"
            );
        }
        assert!(
            !table["network"]
                .as_table()
                .expect("network section")
                .contains_key("soranet_vpn")
        );
        assert!(!table.contains_key("confidential"));
        // A standalone bundle leaves sizing to the node. Only the managed local
        // committee is known to be sharing this generator's host.
        assert!(!table.contains_key("concurrency"));
        assert!(!table.contains_key("pipeline"));
        assert_eq!(
            torii["operator_signatures"]["enabled"].as_bool(),
            Some(true),
            "operator diagnostics stay available"
        );
    }
    let start = fs::read_to_string(out_dir.join("start.sh")).expect("read start.sh");
    assert!(
        !start.contains("python"),
        "the launcher needs only a POSIX shell"
    );
    assert!(start.contains(r#"NODE_DIR="$DIR/nodes/peer${i}""#));
    assert!(start.contains(&crate::first_boot::start_decision_function()));
    assert!(
        start.contains(
            r#"sumeragi_start_decision "peer$i" "$NODE_DIR/state" "$NODE_DIR/state/kura-sumeragi-records" "$NODE_DIR/state/kura-sumeragi-installation.log" || exit 1"#
        ),
        "a fresh key is asserted only by consuming the node's first-boot token: {start}"
    );
    assert!(
        !start.contains("if [ ! -d"),
        "missing history never asserts freshness: {start}"
    );
    for index in 0..4 {
        let token = config::peer_data_dir(&out_dir, index)
            .state_dir()
            .join(crate::first_boot::SUMERAGI_FIRST_BOOT_TOKEN);
        assert_eq!(
            fs::read(&token).expect("every validator is armed for its first boot"),
            b""
        );
    }
    assert!(
        start.contains(r#"(cd "$NODE_DIR" && exec nohup "$@""#),
        "each validator runs from its own data directory"
    );
    let guide = fs::read_to_string(out_dir.join("README.md")).expect("read guide");
    assert!(guide.contains("`nodes/peerN/secrets/`") && guide.contains("`nodes/peerN/state/`"));
    let client = fs::read_to_string(out_dir.join("client.toml"))
        .expect("read client config")
        .parse::<toml::Table>()
        .expect("parse client config");
    assert_eq!(
        client["http_transport_policy"].as_str(),
        Some(HttpTransportPolicy::Ordinary.as_str())
    );
}

#[test]
fn npos_localnet_registers_one_staked_validator_per_peer() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("npos");
    let mut opts = options(out_dir.clone(), SumeragiConsensusMode::Permissioned);
    opts.npos_epoch_blocks = std::num::NonZeroU64::new(8);
    assert!(generate_localnet(&opts, &mut BufWriter::new(Vec::new())).is_err());
    opts.consensus_mode = SumeragiConsensusMode::Npos;
    generate_into(&opts);
    assert_genesis_applies(&out_dir);
    let manifest = RawGenesisTransaction::from_path(out_dir.join("genesis.json"))
        .expect("parse generated genesis");
    assert_eq!(manifest.consensus_mode(), SumeragiConsensusMode::Npos);
    assert_eq!(
        manifest
            .effective_parameters()
            .unwrap()
            .sumeragi()
            .epoch_length_blocks
            .get(),
        8
    );
    let registrations = manifest
        .instructions()
        .filter(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
                .is_some()
        })
        .count();
    assert_eq!(registrations, 4);
}

#[test]
fn ml_dsa_bundle_authenticates_the_same_fixed_committee_on_every_node() {
    check_ml_dsa_bundle(SumeragiConsensusMode::Permissioned);
}

#[test]
fn ml_dsa_npos_bundle_registers_staked_native_validators() {
    check_ml_dsa_bundle(SumeragiConsensusMode::Npos);
}

fn check_ml_dsa_bundle(mode: SumeragiConsensusMode) {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("network");
    let opts = options(out_dir.clone(), mode);
    let mut output = BufWriter::new(Vec::new());
    generate_localnet_with_validators(&opts, &mut output, None, None, Algorithm::MlDsa)
        .expect("generate an ML-DSA committee");
    let summary = String::from_utf8(output.into_inner().unwrap()).unwrap();
    assert!(
        summary
            .lines()
            .any(|line| line == "validator_algorithm: ml-dsa")
    );
    let guide = fs::read_to_string(out_dir.join("README.md")).unwrap();
    assert!(guide.contains("Sumeragi validator algorithm: `ml-dsa`"));
    assert!(!guide.contains("kagami docker"));
    assert_genesis_applies(&out_dir);
    let signed = read_signed_genesis(&out_dir.join("genesis.signed.nrt")).unwrap();
    let manifest = RawGenesisTransaction::from_path(out_dir.join("genesis.json")).unwrap();
    let policy = manifest.effective_parameters().unwrap().sumeragi;
    let validators = iroha_genesis::signed_genesis_validator_pops(&signed).unwrap();
    assert_eq!(validators.len(), 4);
    assert_eq!(manifest.consensus_mode(), mode);
    let npos = mode == SumeragiConsensusMode::Npos;
    assert_eq!(guide.contains("threshold BLS beacon"), npos);
    let registrations = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
        })
        .map(|registration| registration.peer_id.public_key().clone())
        .collect::<BTreeSet<_>>();
    if npos {
        assert_eq!(
            registrations,
            validators.keys().cloned().collect::<BTreeSet<_>>()
        );
    } else {
        assert!(registrations.is_empty());
    }
    let client = iroha::config::Config::load(iroha::config::LoadPath::Explicit(
        out_dir.join("client.toml"),
    ))
    .expect("load the funded ML-DSA signer");
    assert_eq!(
        client.key_pair.public_key().try_algorithm().unwrap(),
        Algorithm::MlDsa
    );
    assert!(!validators.contains_key(client.key_pair.public_key()));
    let expected = build_peers(
        Algorithm::MlDsa,
        4,
        opts.seed.as_deref().map(str::as_bytes),
        opts.base_api_port,
        opts.base_p2p_port,
    )
    .unwrap();
    for (index, peer) in expected.iter().enumerate() {
        let path = out_dir.join(format!("peer{index}.toml"));
        let config = config::parse_peer_config(&fs::read_to_string(&path).unwrap(), &path).unwrap();
        assert_loads_from_data_dir(&out_dir, index, &config);
        assert_data_dir_form(&out_dir, &out_dir, index);
        assert_eq!(config.genesis.expected_hash, signed.hash());
        assert_eq!(
            config.genesis.public_key.try_algorithm().unwrap(),
            Algorithm::MlDsa
        );
        assert_ne!(&config.genesis.public_key, client.key_pair.public_key());
        assert!(!validators.contains_key(&config.genesis.public_key));
        assert_eq!(
            config.sumeragi.keys.allowed_algorithms,
            policy
                .key_allowed_algorithms
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
        );
        assert_eq!(config.common.key_pair.public_key(), &peer.public_key);
        assert_eq!(peer.public_key.try_algorithm().unwrap(), Algorithm::MlDsa);
        assert_eq!(validators.get(&peer.public_key), Some(&peer.pop));
        assert_eq!(config.common.trusted_peers.value().pops, validators);
        // A local override is never a substitute for changing the committed key policy.
        let mut drifted = config.sumeragi;
        drifted
            .keys
            .allowed_algorithms
            .remove(&Algorithm::BlsNormal);
        assert!(crate::sora_network::ensure_generated_key_policy(&manifest, &drifted).is_err());
    }
}

#[test]
fn unsupported_signing_suites_fail_before_creating_a_developer_bundle() {
    let (_temporary, parent) = private_parent();
    for (mode, algorithm) in [
        (SumeragiConsensusMode::Npos, Algorithm::Ed25519),
        (SumeragiConsensusMode::Permissioned, Algorithm::Ed25519),
    ] {
        let opts = options(parent.join("invalid"), mode);
        let error = generate_localnet_with_validators(
            &opts,
            &mut BufWriter::new(Vec::new()),
            None,
            None,
            algorithm,
        )
        .unwrap_err();
        assert!(error.to_string().contains("validator keys must use"));
        assert!(!opts.out_dir.exists());
    }
}

#[test]
fn localnet_genesis_admits_ml_dsa_account_keys() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("ml-dsa");
    generate_into(&options(
        out_dir.clone(),
        SumeragiConsensusMode::Permissioned,
    ));
    let manifest = RawGenesisTransaction::from_path(out_dir.join("genesis.json"))
        .expect("parse generated genesis");
    assert!(
        manifest
            .crypto_admission_policy()
            .allows(iroha_crypto::Algorithm::MlDsa)
    );
}

#[test]
fn custom_chain_discriminant_renders_prefixed_account_literals() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("prefixed");
    generate_localnet_with_chain(
        &options(out_dir.clone(), SumeragiConsensusMode::Permissioned),
        &mut BufWriter::new(Vec::new()),
        None,
        Some(369),
    )
    .expect("generate localnet with a custom address prefix");
    assert_genesis_applies(&out_dir);
    let manifest = RawGenesisTransaction::from_path(out_dir.join("genesis.json"))
        .expect("parse generated genesis");
    assert_eq!(manifest.chain_discriminant(), 369);
    let client = fs::read_to_string(out_dir.join("client.toml"))
        .expect("read client config")
        .parse::<toml::Table>()
        .expect("parse client config");
    assert_eq!(
        client["account"]["chain_discriminant"].as_integer(),
        Some(369)
    );
    assert!(
        peer_table(&out_dir, 0)["network"]["soranet_vpn"]
            .get("operator_account_id")
            .is_some()
    );
}

#[test]
fn requested_assets_and_extra_accounts_belong_to_the_generated_client() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("assets");
    let mut opts = options(out_dir.clone(), SumeragiConsensusMode::Permissioned);
    opts.extra_accounts = 2;
    opts.assets = vec![
        AssetSpec {
            id: localnet_sample_asset_literal(),
            name: LOCALNET_SAMPLE_ASSET_NAME.to_owned(),
            alias: None,
            owned_by: localnet_client_account_id(),
            mint_to: localnet_client_account_id(),
            quantity: 100,
        },
        requested_localnet_asset_spec("61CtjvNd9T3THAR65GsMVHr82Bjc").expect("requested asset"),
    ];
    generate_into(&opts);
    assert_genesis_applies(&out_dir);
    let manifest = fs::read_to_string(out_dir.join("genesis.json")).expect("read genesis");
    assert!(manifest.contains(&localnet_sample_asset_literal()));
    assert!(manifest.contains("61CtjvNd9T3THAR65GsMVHr82Bjc"));
    assert!(
        !manifest.contains(PLACEHOLDER_CLIENT_PUBLIC_KEY),
        "the placeholder client is replaced by the generated client"
    );
}

#[test]
fn perf_profile_requires_its_consensus_mode_before_creating_output() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("perf");
    for (profile, mode, wrong_mode, inputs, cadence_ms) in [
        (
            LocalnetPerfProfile::Transfer20k,
            SumeragiConsensusMode::Permissioned,
            SumeragiConsensusMode::Npos,
            2_048,
            100,
        ),
        (
            LocalnetPerfProfile::Transfer20kOneSecond,
            SumeragiConsensusMode::Permissioned,
            SumeragiConsensusMode::Npos,
            20_000,
            1_000,
        ),
        (
            LocalnetPerfProfile::Throughput10kPermissioned,
            SumeragiConsensusMode::Permissioned,
            SumeragiConsensusMode::Npos,
            1_024,
            100,
        ),
        (
            LocalnetPerfProfile::Throughput10kNpos,
            SumeragiConsensusMode::Npos,
            SumeragiConsensusMode::Permissioned,
            1_024,
            100,
        ),
    ] {
        let mut opts = options(out_dir.clone(), mode);
        assert_eq!(
            Request::new(&opts, None, None, Mode::Bundle)
                .unwrap()
                .block_cadence_ms,
            DEFAULT_BLOCK_CADENCE_MS
        );
        opts.perf_profile = Some(profile);
        assert_eq!(profile.inputs().get(), inputs);
        assert_eq!(
            Request::new(&opts, None, None, Mode::Bundle)
                .unwrap()
                .block_cadence_ms,
            cadence_ms
        );
        opts.block_cadence_ms = Some(250);
        assert_eq!(
            Request::new(&opts, None, None, Mode::Bundle)
                .unwrap()
                .block_cadence_ms,
            250
        );
        opts.consensus_mode = wrong_mode;
        assert!(generate_localnet(&opts, &mut BufWriter::new(Vec::new())).is_err());
        assert!(!out_dir.exists());
    }
}

#[test]
fn transfer_benchmark_applies_its_capacity_in_signed_genesis() {
    check_transfer_capacity(LocalnetPerfProfile::Transfer20k, 10, 10);
    check_transfer_capacity(LocalnetPerfProfile::Transfer20kOneSecond, 12, 9);
}

fn check_transfer_capacity(profile: LocalnetPerfProfile, poll_ms: u64, resend_ticks: u32) {
    use crate::genesis::staging::{
        configured_initial_genesis_state, staged_genesis_chain_discriminant,
    };
    use iroha_core::{
        state::WorldReadOnly as _,
        sumeragi::{schedule::genesis_validators, startup::apply_genesis},
    };
    use iroha_data_model::parameter::system::BlockParameters;
    use iroha_genesis::GenesisBlock;

    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("transfer");
    let mut opts = options(out_dir.clone(), SumeragiConsensusMode::Permissioned);
    opts.perf_profile = Some(profile);
    let inputs = profile.inputs();
    let cadence_ms = profile.cadence_ms();
    generate_into(&opts);
    assert_genesis_applies(&out_dir);
    let manifest = RawGenesisTransaction::from_path(out_dir.join("genesis.json")).unwrap();
    let parameters = manifest.effective_parameters().unwrap();
    assert_eq!(
        parameters.block,
        BlockParameters::throughput_benchmark(inputs).unwrap()
    );
    assert_eq!(parameters.sumeragi.block_cadence_ms.get(), cadence_ms);
    for index in 0..opts.peers.get() {
        let peer = out_dir.join(format!("peer{index}.toml"));
        let parsed = config::parse_peer_config(&fs::read_to_string(&peer).unwrap(), &peer).unwrap();
        assert_eq!(parsed.queue.capacity.get(), 32_768);
        assert_eq!(parsed.queue.capacity_per_user.get(), 32_768);
        assert_eq!(parsed.queue.max_retained_bytes.get(), 256 * 1024 * 1024);
        let gossip = parsed.transaction_gossiper;
        assert_eq!(
            gossip.gossip_period,
            std::time::Duration::from_millis(poll_ms)
        );
        assert_eq!(gossip.gossip_resend_ticks.get(), resend_ticks);
        assert_eq!(
            gossip.dataspace.public_target_reshuffle,
            std::time::Duration::from_millis(100),
        );
        assert_eq!(
            gossip.dataspace.restricted_target_reshuffle,
            gossip.dataspace.public_target_reshuffle
        );
    }
    let peer = out_dir.join("peer0.toml");
    let config = config::parse_peer_config(&fs::read_to_string(&peer).unwrap(), &peer).unwrap();
    let signed = fs::read(out_dir.join("genesis.signed.nrt")).unwrap();
    // Use the production startup path to publish genesis, then ask its successor
    // for the frozen policy actually used by output admission at height two.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let _discriminant = staged_genesis_chain_discriminant(&manifest);
            let validated = iroha_genesis::validate_prepared_genesis_bundle(
                &signed,
                &manifest,
                &config.genesis.public_key,
                config.genesis.expected_hash,
            )
            .unwrap();
            let genesis = GenesisBlock(validated.block().clone());
            assert_eq!(genesis_validators(&genesis).unwrap().len(), 4);
            let (state, _storage, authority) =
                configured_initial_genesis_state(&manifest, Some(&config), &genesis).unwrap();
            let bootstrap = state.view().world().parameters().block();
            assert_eq!(
                bootstrap
                    .fastpq_source()
                    .maximum_network_inputs(bootstrap.execution_output())
                    .unwrap(),
                11
            );
            let next_header = BlockHeader::new(
                std::num::NonZeroU64::new(2).unwrap(),
                Some(genesis.0.hash()),
                None,
                u64::try_from(genesis.0.header().creation_time().as_millis()).unwrap() + cadence_ms,
                0,
            );
            apply_genesis(
                &state,
                genesis.0,
                &authority,
                iroha_data_model::parameter::system::ConsensusMode::Permissioned,
                None,
            )
            .unwrap();
            let successor = state.try_block(next_header).unwrap();
            assert_eq!(successor.world().parameters().block(), parameters.block);
            assert_eq!(
                successor
                    .world()
                    .consensus_schedule()
                    .ready(2)
                    .unwrap()
                    .params
                    .block_time_ms,
                cadence_ms
            );
            let (source, output) = successor.fastpq_source_policy_at_block_start();
            assert_eq!(source.maximum_network_inputs(output).unwrap(), inputs.get());
        })
        .unwrap()
        .join()
        .unwrap();
}

/// All managed peers share the same sizing decision made at generation time.
/// Check the published settings as well as the pools the node actually loads.
fn assert_managed_worker_pools(
    table: &toml::Table,
    parsed: &actual::Root,
    first_worker_count: &mut Option<usize>,
) {
    let workers = parsed.pipeline.workers;
    assert!((1..=8).contains(&workers));
    assert_eq!(*first_worker_count.get_or_insert(workers), workers);
    let published = Some(i64::try_from(workers).unwrap());
    let pipeline = table["pipeline"].as_table().expect("managed pipeline");
    assert_eq!(pipeline.len(), 1);
    assert_eq!(pipeline["workers"].as_integer(), published);
    let concurrency = table["concurrency"]
        .as_table()
        .expect("managed concurrency");
    assert_eq!(concurrency.len(), 3);
    for (key, loaded) in [
        (
            "scheduler_min_threads",
            parsed.concurrency.scheduler_min_threads,
        ),
        (
            "scheduler_max_threads",
            parsed.concurrency.scheduler_max_threads,
        ),
        (
            "rayon_global_threads",
            parsed.concurrency.rayon_global_threads,
        ),
    ] {
        assert_eq!(concurrency[key].as_integer(), published, "{key}");
        assert_eq!(loaded, workers, "{key}");
    }
}

#[test]
fn managed_localnet_prepares_a_standard_generation_the_engine_accepts() {
    let (_temporary, parent) = private_parent();
    let directory = parent.join("generation");
    let ports = crate::managed::LocalnetPorts::reserve().expect("reserve loopback ports");
    let prepared = prepare_localnet_at(
        "local",
        &directory,
        &ports,
        LocalnetServiceProfile::Standard,
        None,
    )
    .expect("prepare managed developer network");
    assert_eq!(
        prepared.service_profile,
        crate::localnet::LocalnetServiceProfile::Standard
    );
    assert_eq!(prepared.peers.len(), 4);
    assert_eq!(prepared.context.dataspace_alias, "universal");
    assert!(
        crate::localnet::service_authorities::validate_retained(&prepared)
            .expect("the managed engine accepts the generation")
            .is_none()
    );
    prepared
        .load_operator_key_pair()
        .expect("Mochi's operator signer binds every validator");
    assert_genesis_applies(&directory);
    assert_eq!(
        prepared.context.client_config,
        directory.join("client.toml")
    );
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = config::managed_workers_per_peer(cpus);
    for index in 0..4 {
        let table = assert_data_dir_form(&directory, &directory, index);
        assert_eq!(table["torii"]["mcp"]["enabled"].as_bool(), Some(true));
        let path = &prepared.peers[index].config_path;
        let rendered = fs::read_to_string(path).expect("read managed peer config");
        let parsed = config::parse_peer_config(&rendered, path).expect("node accepts peer config");
        assert_loads_from_data_dir(&directory, index, &parsed);
        let concurrency = table["concurrency"].as_table().unwrap();
        assert_eq!(concurrency.len(), 3);
        for key in [
            "scheduler_min_threads",
            "scheduler_max_threads",
            "rayon_global_threads",
        ] {
            assert_eq!(concurrency[key].as_integer(), Some(workers));
        }
        let pipeline = table["pipeline"].as_table().unwrap();
        assert_eq!(pipeline.len(), 1);
        assert_eq!(pipeline["workers"].as_integer(), Some(workers));
    }
    assert!(!directory.join("start.sh").exists());
    let client = fs::read_to_string(directory.join("client.toml"))
        .expect("read client config")
        .parse::<toml::Table>()
        .expect("parse client config");
    assert_eq!(
        client["http_transport_policy"].as_str(),
        Some(HttpTransportPolicy::DirectLoopback.as_str())
    );
}

#[test]
fn managed_workers_share_host_capacity_across_the_local_committee() {
    for (cpus, expected) in [
        (0, 1),
        (1, 1),
        (3, 1),
        (7, 1),
        (8, 2),
        (16, 4),
        (32, 8),
        (64, 8),
        (usize::MAX, 8),
    ] {
        assert_eq!(config::managed_workers_per_peer(cpus), expected);
    }
}

#[test]
fn managed_generation_keeps_genesis_after_node_inputs() {
    let _resources = crate::managed::native_test_guard();
    let (_temporary, parent) = private_parent();
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let mut phases = Vec::new();
    let prepared = prepare_localnet_with_timing(
        "local",
        &parent.join("bundle"),
        &ports,
        LocalnetServiceProfile::Standard,
        None,
        &mut |phase| phases.push(phase),
    )
    .unwrap();
    assert_eq!(
        phases,
        [
            "node_inputs",
            "genesis_built",
            "genesis_reloaded",
            "genesis_executed_and_signed",
            "genesis_published",
            "safety_records_installed",
        ]
    );
    assert_eq!(prepared.peers.len(), 4);
    let mut first_worker_count = None;
    for peer in &prepared.peers {
        let bytes = iroha_fs::read_private(&peer.config_path, 1024 * 1024).unwrap();
        let rendered = std::str::from_utf8(&bytes).unwrap();
        let table = rendered.parse().expect("managed peer TOML");
        let config = config::parse_peer_config(rendered, &peer.config_path).unwrap();
        assert_managed_worker_pools(&table, &config, &mut first_worker_count);
    }
    prepared.context.load_client_config().unwrap();
}

#[test]
fn storage_preparation_binds_four_native_configs_and_a_private_client() {
    let _resources = crate::managed::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap().join("bundle");
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let prepared = prepare_localnet("local", &root, &ports).unwrap();
    assert_eq!(prepared.peers.len(), 4);
    assert_eq!(prepared.context.name, "local");
    assert_eq!(
        prepared.build_cache_root(),
        root.join("runtime/build-cache")
    );
    assert!(!prepared.build_cache_root().exists());
    let mut another_generation = prepared.clone();
    another_generation.context.client_config = root.join("next/client.toml");
    assert_ne!(
        prepared.build_cache_root(),
        another_generation.build_cache_root()
    );
    assert!(!another_generation.build_cache_root().exists());
    assert!(
        !root.join("next").exists(),
        "path intent must not create a generation"
    );
    assert_eq!(prepared.context.dataspace_alias, "universal");
    assert_eq!(prepared.context.dataspace_id, 0);
    let config = prepared.context.load_client_config().unwrap();
    assert_eq!(
        prepared.service_profile,
        LocalnetServiceProfile::StreamTokenAuthorities
    );
    let authorities = prepared.stream_token_authorities().unwrap().unwrap();
    assert_eq!(authorities.network.authorities.len(), 3);
    assert_eq!(authorities.providers.len(), 3);
    for provider in &authorities.providers {
        assert_eq!(
            provider.authorities.len(),
            10,
            "every original provider holds its ten fixed service roles"
        );
    }
    assert_eq!(authorities.network_id, config.network_id);
    assert_eq!(authorities.manager, config.account);
    let operator = prepared.load_operator_key_pair().unwrap();
    assert_ne!(operator.public_key(), config.key_pair.public_key());
    let mut first_worker_count = None;
    for (index, peer) in prepared.peers.iter().enumerate() {
        let bytes = iroha_fs::read_private(&peer.config_path, 1024 * 1024).unwrap();
        let rendered = std::str::from_utf8(&bytes).unwrap();
        let table: toml::Table = rendered.parse().expect("managed peer TOML");
        let config = config::parse_peer_config(rendered, &peer.config_path).unwrap();
        assert_managed_worker_pools(&table, &config, &mut first_worker_count);
        // Proof validity is committed chain policy; generated node settings must
        // neither select a backend nor preserve a retired compatibility setting.
        let local_zk = table.get("zk").and_then(toml::Value::as_table);
        assert!(local_zk.is_none_or(|zk| !zk.contains_key("pipa_r")));
        assert!(local_zk.is_none_or(|zk| !zk.contains_key("halo2")));
        assert!(config.zk.pipa_r.enabled);
        for enabled in [true, false] {
            let node_validity = Zeroizing::new(format!(
                "{}\n[zk.pipa_r]\nenabled = {enabled}\n",
                std::str::from_utf8(&bytes).unwrap(),
            ));
            assert!(config::parse_peer_config(&node_validity, &peer.config_path).is_err());
        }
        let retired = Zeroizing::new(format!(
            "{}\n[zk.halo2]\nenabled = true\n",
            std::str::from_utf8(&bytes).unwrap()
        ));
        assert!(config::parse_peer_config(&retired, &peer.config_path).is_err());
        assert_eq!(
            config::parse_peer_config(std::str::from_utf8(&bytes).unwrap(), &peer.config_path)
                .map(|retry| retry.genesis.expected_hash)
                .unwrap(),
            config.genesis.expected_hash,
            "the same original generated config remains admissible after retired-field refusal"
        );
        assert!(!config.torii.sorafs_storage.stream_tokens.enabled);
        assert!(config.torii.sorafs_storage.stream_tokens.signer.is_none());
        assert!(
            config
                .torii
                .sorafs_storage
                .stream_tokens
                .admission_native
                .is_none()
        );
        assert_eq!(
            config.network.connect_startup_delay,
            std::time::Duration::ZERO
        );
        assert_eq!(
            (config.network.dial_timeout, config.network.preauth_timeout),
            (
                iroha_config::parameters::defaults::network::DIAL_TIMEOUT,
                iroha_config::parameters::defaults::network::PREAUTH_TIMEOUT,
            )
        );
        // All-loopback validators use the cheap admission puzzle.
        let pow = &config.network.soranet_handshake.pow;
        assert_eq!(pow.difficulty, 6);
        assert_eq!(
            (
                pow.puzzle.memory_kib.get(),
                pow.puzzle.time_cost.get(),
                pow.puzzle.lanes.get()
            ),
            (4_096, 1, 1)
        );
        let node = root.join("nodes").join(format!("peer{index}"));
        assert_eq!(table["data_dir"].as_str(), node.to_str());
        assert_data_dir_form(&root, &root, index);
        assert_loads_from_data_dir(&root, index, &config);
        assert!(table["sumeragi"].get("mint_finality_seed_fd").is_none());
        assert_eq!(
            table["nexus"]["storage"]["local_budget_bytes"].as_integer(),
            Some(config::NEXUS_STORAGE_BUDGET_BYTES),
            "every managed validator needs its finite developer storage cap"
        );
        let node = iroha_fs::PrivateDirectory::open(node).unwrap();
        assert!(!node.path().join("secrets/mint_finality.seed").exists());
    }
    assert!(!root.join("start.sh").exists());
    assert!(!root.join("stop.sh").exists());
    assert!(prepare_localnet("local", &root, &ports).is_err());
    assert_eq!(ports.reserved_count(), 8);
    let runtime = iroha_fs::PrivateDirectory::open(root.join(RUNTIME_DIRECTORY)).unwrap();
    runtime
        .write_atomic(
            OPERATOR_SIGNER_KEY_FILE,
            b"malformed-secret\n",
            iroha_fs::PublishMode::Replace,
        )
        .unwrap();
    let error = prepared.load_operator_key_pair().unwrap_err().to_string();
    assert!(!error.contains("malformed-secret"));
}

#[test]
fn custom_chain_prefix_configs_leave_default_governance_accounts_implicit() {
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("custom-prefix");
    let opts = options(out_dir.clone(), SumeragiConsensusMode::Permissioned);
    generate_localnet_with_chain(&opts, &mut BufWriter::new(Vec::new()), None, Some(777))
        .expect("generate a localnet with a custom account prefix");
    let path = out_dir.join("peer0.toml");
    let source = fs::read_to_string(&path).expect("read generated peer config");
    assert!(
        source.starts_with(config::PEER_CONFIG_HEADER),
        "operator-visible configs explain which values a node needs"
    );
    let table: toml::Table = toml::from_str(&source).expect("parse generated peer config");
    assert_eq!(table["chain_discriminant"].as_integer(), Some(777));
    assert!(
        !table.contains_key("gov"),
        "default governance accounts stay valid for every chain prefix"
    );
    let _chain_discriminant =
        iroha_data_model::account::address::ChainDiscriminantGuard::enter(777);
    let parsed = config::parse_peer_config(&source, &path).expect("generated config");
    let defaults = iroha_config::parameters::defaults::governance::bond_escrow_account_id();
    assert_eq!(parsed.gov.bond_escrow_account, defaults);
    assert_eq!(parsed.gov.citizenship_escrow_account, defaults);
    assert_eq!(
        parsed.gov.sorafs_pin_fee_treasury_account,
        iroha_config::parameters::defaults::governance::sorafs_pin_fee::treasury_account_id()
    );
}

/// The generated `start.sh` asserts a fresh key exactly once, by consuming the first-boot token,
/// and a start that finds neither history nor a token refuses with both choices.
#[cfg(unix)]
#[test]
fn start_script_asserts_a_fresh_key_only_by_consuming_the_first_boot_token() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("network");
    generate_into(&options(
        out_dir.clone(),
        SumeragiConsensusMode::Permissioned,
    ));
    // A daemon that records its arguments and exits before it writes any history.
    let daemon = parent.join("fake-iroha3d");
    let argv = parent.join("argv");
    fs::write(
        &daemon,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\n",
            crate::shell::quote_path(&argv).expect("quote argv path")
        ),
    )
    .expect("write fake daemon");
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o700)).expect("daemon mode");
    let start = |index: &str| {
        let output = std::process::Command::new("bash")
            .arg(out_dir.join("start.sh"))
            .args(["--peer-index", index])
            .env("IROHAD_BIN", &daemon)
            .output()
            .expect("run start.sh");
        // The background daemon appends its line; wait for it.
        for _ in 0..200 {
            if !output.status.success()
                || fs::read_to_string(&argv).is_ok_and(|argv| argv.lines().count() > 0)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        output
    };
    let state = config::peer_data_dir(&out_dir, 0).state_dir();
    let token = state.join(crate::first_boot::SUMERAGI_FIRST_BOOT_TOKEN);
    assert!(token.is_file(), "generation arms the first boot");
    let first = start("0");
    assert!(first.status.success(), "{first:?}");
    let launched = fs::read_to_string(&argv).expect("daemon arguments");
    assert_eq!(launched.lines().count(), 1, "{launched}");
    assert!(
        launched.ends_with("--sumeragi-assert-fresh-key\n"),
        "the first boot asserts freshness: {launched}"
    );
    assert!(!token.exists(), "the token is consumed");
    fs::remove_file(&argv).expect("reset argv");
    // Model a stopped peer explicitly. Without ps or with a zombie waiting
    // for PID 1, start.sh conservatively treats the fake daemon PID as live.
    // This test needs the next start to reach the history and token check.
    fs::remove_file(out_dir.join("peer0.pid")).expect("clear the fake daemon PID");
    // The daemon wrote no history: the next start must not assert freshness again.
    let second = start("0");
    assert!(!second.status.success(), "{second:?}");
    let diagnostic = String::from_utf8_lossy(&second.stderr);
    for expected in [
        "missing history never asserts freshness",
        "quarantine",
        "rotate",
    ] {
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
    assert!(!argv.exists(), "no daemon was started");
    // With history the validator restarts without the assertion.
    fs::write(state.join("kura-sumeragi-installation.log"), b"log").expect("history");
    assert!(start("0").status.success());
    let launched = fs::read_to_string(&argv).expect("daemon arguments");
    assert!(
        !launched.contains("--sumeragi-assert-fresh-key"),
        "{launched}"
    );
    // Another validator's token is untouched by peer0's starts.
    assert!(
        config::peer_data_dir(&out_dir, 1)
            .state_dir()
            .join(crate::first_boot::SUMERAGI_FIRST_BOOT_TOKEN)
            .is_file()
    );
}

#[test]
fn node_layout_paths_follow_the_data_dir_layout() {
    let root = Path::new("/bundle");
    let data_dir = config::peer_data_dir(root, 2);
    assert_eq!(data_dir.root(), Path::new("/bundle/nodes/peer2"));
    assert_eq!(
        config::sorafs_storage_dir(root, 2),
        Path::new("/bundle/nodes/peer2/state/sorafs")
    );
    assert_eq!(
        config::records_dir_in_data_dir(),
        Path::new("state/kura-sumeragi-records"),
        "a sibling of the derived Kura store, outside it"
    );
    assert_eq!(
        config::installation_log_in_data_dir(),
        Path::new("state/kura-sumeragi-installation.log"),
        "a sibling of the derived Kura store, outside it"
    );
}

#[test]
fn seeded_generations_reproduce_every_node_key_and_fresh_ones_do_not() {
    let (_temporary, parent) = private_parent();
    let keys = |out_dir: &Path| {
        [
            NodeSecretFile::Validator,
            NodeSecretFile::Transport,
            NodeSecretFile::Streaming,
        ]
        .map(|file| fs::read(config::peer_data_dir(out_dir, 3).secret(file)).expect("node key"))
    };
    let generated = ["first", "second", "fresh"].map(|name| {
        let out_dir = parent.join(name);
        let mut opts = options(out_dir.clone(), SumeragiConsensusMode::Permissioned);
        if name == "fresh" {
            opts.seed = None;
        }
        generate_into(&opts);
        keys(&out_dir)
    });
    assert_eq!(generated[0], generated[1], "a seed fixes every node key");
    for (seeded, fresh) in generated[0].iter().zip(&generated[2]) {
        assert_ne!(seeded, fresh, "an unseeded generation draws fresh keys");
    }
}

/// The generated layout fails closed exactly like a hand-written `data_dir` node: the parser
/// reads the validator key only as an owner-only file and never falls back to another source.
#[cfg(unix)]
#[test]
fn generated_peer_config_refuses_unsafe_or_missing_node_keys() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_temporary, parent) = private_parent();
    let out_dir = parent.join("custody");
    generate_into(&options(
        out_dir.clone(),
        SumeragiConsensusMode::Permissioned,
    ));
    let path = out_dir.join("peer1.toml");
    let rendered = fs::read_to_string(&path).expect("read peer config");
    let load = || config::parse_peer_config(&rendered, &path);
    load().expect("the generated layout loads");
    let validator = config::peer_data_dir(&out_dir, 1).secret(NodeSecretFile::Validator);
    fs::set_permissions(&validator, fs::Permissions::from_mode(0o640)).expect("group-readable");
    assert!(load().is_err(), "a group-readable validator key is refused");
    fs::set_permissions(&validator, fs::Permissions::from_mode(0o600)).expect("owner-only");
    load().expect("restored custody loads again");
    let aside = validator.with_file_name("validator.key.aside");
    fs::rename(&validator, &aside).expect("move the key aside");
    assert!(load().is_err(), "a missing validator key is refused");
    // Another validator's key cannot stand in: the peer file pins its public key.
    fs::copy(
        config::peer_data_dir(&out_dir, 2).secret(NodeSecretFile::Validator),
        &validator,
    )
    .expect("substitute a foreign key");
    assert!(load().is_err(), "a foreign validator key is refused");
    fs::remove_file(&validator).expect("remove the substitute");
    fs::rename(&aside, &validator).expect("restore the key");
    load().expect("the original key loads again");
    let without_data_dir = rendered
        .lines()
        .filter(|line| !line.starts_with("data_dir = "))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        config::parse_peer_config(&without_data_dir, &path).is_err(),
        "a peer file without data_dir names no keys"
    );
}
