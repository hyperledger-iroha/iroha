//! Fresh native localnet inputs for the production-custody beacon contract.

use color_eyre::eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_core::sumeragi::startup::genesis_committee_peers;
use iroha_crypto::{ExposedPrivateKey, KeyPair, PublicKey};
use iroha_data_model::{
    NetworkId,
    account::{Account, AccountId},
    asset::AssetId,
    isi::{Grant, Mint, Register},
    parameter::{
        CustomParameter, GovernanceClockParametersV1,
        system::{Parameters, SumeragiNposParameters},
    },
    role::Role,
    sumeragi_lanes::{SumeragiLanePolicy, SumeragiLaneRoute},
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanDelegateAccountAliasResolution,
};
use iroha_fs::ProcessStdio as Stdio;
use iroha_genesis::{RawGenesisTransaction, validate_prepared_genesis_bundle};
use iroha_model_base::{peer::PeerId, topology::LaneId};
use iroha_test_network::{ResolvedCommand as Command, ResolvedProgram};
use norito::json;
use std::{
    fs,
    num::NonZeroU64,
    os::{
        fd::AsFd as _,
        unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    },
    path::{Path, PathBuf},
    str::FromStr as _,
};
use tokio::time::{Instant, timeout_at};

pub(super) struct Prepared {
    pub directory: PathBuf,
    pub genesis_directory: PathBuf,
    pub roster: Vec<PeerId>,
    pub network_id: NetworkId,
    pub genesis_public_key: PublicKey,
    pub routed_client: PathBuf,
}

// Derive only fixture-owned clients. Preserve the generator's network binding
// and keep the private key out of the TOML and all public deployment inputs.
fn fixture_client(directory: &Path, name: &str, key: &KeyPair) -> Result<PathBuf> {
    let private = directory
        .join("runtime")
        .join(format!("{name}.private_key"));
    let secret = zeroize::Zeroizing::new(format!(
        "{}\n",
        ExposedPrivateKey(key.private_key().clone())
    ));
    super::private_file(&private, secret.as_bytes())?;
    let client_path = directory.join(format!("{name}.toml"));
    let mut client: toml::Table = fs::read_to_string(directory.join("client.toml"))?.parse()?;
    if name == "deployment-owner" {
        let ttl = super::super::dataspace_deploy_cli::OWNER_TRANSACTION_TTL;
        let transaction = client
            .entry("transaction")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| eyre!("generated client transaction settings are not a table"))?;
        transaction.insert(
            "time_to_live_ms".into(),
            toml::Value::Integer(i64::try_from(ttl.as_millis())?),
        );
    }
    let account = client
        .get_mut("account")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| eyre!("generated client has no account"))?;
    account.remove("private_key");
    account.insert(
        "public_key".into(),
        toml::Value::String(key.public_key().to_string()),
    );
    account.insert(
        "private_key_file".into(),
        toml::Value::String(private.to_string_lossy().into_owned()),
    );
    super::private_file(&client_path, toml::to_string(&client)?.as_bytes())?;
    Ok(client_path)
}

#[test]
fn deployment_client_keeps_the_generated_network_binding_and_separate_owner_file() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    fs::create_dir(root.join("runtime"))?;
    fs::write(
        root.join("client.toml"),
        "network_id_file = 'genesis.expected_hash'\n[account]\nprivate_key = 'unset'\n",
    )?;
    let owner = KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)?;
    let path = fixture_client(root, "deployment-owner", &owner)?;
    let client: toml::Table = fs::read_to_string(path)?.parse()?;
    assert_eq!(
        client["network_id_file"].as_str(),
        Some("genesis.expected_hash")
    );
    assert_eq!(
        client["transaction"]["time_to_live_ms"].as_integer(),
        Some(540_000)
    );
    let routed = fixture_client(root, "routed-client", &owner)?;
    let routed: toml::Table = fs::read_to_string(routed)?.parse()?;
    assert!(!routed.contains_key("transaction"));
    let account = client["account"].as_table().unwrap();
    assert!(!account.contains_key("private_key"));
    assert_eq!(
        account["public_key"].as_str().unwrap(),
        owner.public_key().to_string()
    );
    let secret = root.join("runtime/deployment-owner.private_key");
    assert_eq!(account["private_key_file"].as_str(), secret.to_str());
    assert_eq!(fs::metadata(secret)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

// Fund the routed signer and a separate data space owner at genesis. The
// catalog transaction must remain the only new work at the first pulse.
fn routed_account_and_snapshot_config(directory: &Path, manifest: &Path) -> Result<PathBuf> {
    let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    let source = RawGenesisTransaction::from_path(directory.join("genesis.json"))?;
    let public_key: PublicKey = fs::read_to_string(directory.join("genesis.public_key"))?
        .trim()
        .parse()?;
    let network: NetworkId = fs::read_to_string(directory.join("genesis.expected_hash"))?
        .trim()
        .parse()?;
    let signed = validate_prepared_genesis_bundle(
        &iroha_genesis::read_signed_genesis_bytes(&directory.join("genesis.signed.nrt"))?,
        &source,
        &public_key,
        network.into_genesis_hash(),
    )?;
    let fee_asset = iroha_genesis::signed_genesis_root_fee_policy(signed.block())?.fee_asset_id;
    let routed_key = KeyPair::try_random()?;
    let account = AccountId::new(routed_key.public_key().clone());
    let authority = account.to_i105_for_discriminant(369)?;
    let client_path = fixture_client(directory, "routed-client", &routed_key)?;
    // The deployment definition admits only an Ed25519 owner. Leave the native
    // writer and operator untouched and keep the routed signer independent.
    let owner_key = KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)?;
    let owner = AccountId::new(owner_key.public_key().clone());
    fixture_client(directory, "deployment-owner", &owner_key)?;
    for index in 0..4 {
        let path = directory.join(format!("peer{index}.toml"));
        let mut config: toml::Table = fs::read_to_string(&path)?.parse()?;
        let nexus = config
            .get_mut("nexus")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("missing Nexus fixture config"))?;
        ensure!(
            nexus.get("fees").is_none(),
            "generated peer cannot override the original signed monetary policy"
        );
        let rules = nexus
            .get_mut("routing_policy")
            .and_then(|v| v.get_mut("rules"))
            .and_then(toml::Value::as_array_mut)
            .ok_or_else(|| eyre!("missing native routing policy"))?;
        let matcher =
            toml::Table::from_iter([("account".into(), toml::Value::String(authority.clone()))]);
        rules.insert(
            0,
            toml::Value::Table(toml::Table::from_iter([
                (
                    "lane".into(),
                    toml::Value::Integer(i64::from(super::ROUTED_LANE)),
                ),
                (
                    "dataspace".into(),
                    toml::Value::String(super::ROUTED_SPACE.into()),
                ),
                ("matcher".into(), toml::Value::Table(matcher)),
            ])),
        );
        config.insert(
            "snapshot".into(),
            toml::Value::Table(toml::Table::from_iter([
                ("mode".into(), toml::Value::String("disabled".into())),
                (
                    "store_dir".into(),
                    toml::Value::String(
                        directory
                            .join(format!("state/peer{index}/snapshot"))
                            .to_string_lossy()
                            .into_owned(),
                    ),
                ),
                ("create_every_ms".into(), toml::Value::Integer(1_000)),
            ])),
        );
        let logger = config
            .entry("logger")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| eyre!("invalid fixture logger"))?;
        logger.insert("format".into(), toml::Value::String("json".into()));
        logger.insert("level".into(), toml::Value::String("INFO".into()));
        fs::write(path, toml::to_string(&config)?)?;
    }
    let writer = iroha::config::Config::load_file(directory.join("client.toml"))
        .map_err(|error| eyre!("native genesis writer config failed: {error:?}"))?
        .account;
    let delegation: iroha_data_model::permission::Permission = CanDelegateAccountAliasResolution {
        scope: AccountAliasPermissionScope::Dataspace(
            iroha_model_base::topology::DataSpaceId::new(56_005),
        ),
    }
    .into();
    // Resolve native resource paths at their original source before deriving
    // a separate manifest; preserve the localnet raw/signed/identity bundle.
    let raw = source
        .into_builder()
        .next_transaction()
        .append_instruction(Register::account(
            Account::new(owner.clone()).with_controller(Some(
                iroha_data_model::account::AccountController::single(
                    owner_key.public_key().clone(),
                ),
            )),
        ))
        .append_instruction(Grant::account_permission(
            iroha_executor_data_model::permission::parameter::CanSetParameters,
            owner.clone(),
        ))
        .append_instruction(Mint::asset_quantity(
            iroha_primitives::numeric::Quantity::from(100_u32),
            AssetId::new(fee_asset.clone(), owner),
        ))
        .append_instruction(Register::account(Account::new(account.clone())))
        .append_instruction(Mint::asset_quantity(
            iroha_primitives::numeric::Quantity::from(25_000_u32),
            AssetId::new(fee_asset, account),
        ))
        .append_instruction(Register::role(
            Role::new("runtime_catalog_resolution_delegate".parse()?, writer)
                .add_permission(delegation),
        ))
        .build_raw()?
        .with_consensus_meta()?;
    fs::write(manifest, json::to_vec(&raw)?)?;
    short_epoch_manifest(manifest, &authority)?;
    Ok(client_path)
}

async fn run(mut command: Command, evidence: &Path, deadline: Instant, stage: &str) -> Result<()> {
    ensure!(
        Instant::now() < deadline,
        "beacon fixture deadline before {stage}"
    );
    // Native configuration may contain keys. Retain child diagnostics only in
    // the fixture's owner-private external runtime, never in public test output.
    fs::create_dir(evidence)?;
    fs::set_permissions(evidence, fs::Permissions::from_mode(0o700))?;
    let log = |name| {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(evidence.join(name))
    };
    let stdout = log("stdout")?;
    let stderr = log("stderr")?;
    command
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout.try_clone()?))
        .stderr(Stdio::from(stderr.try_clone()?));
    let mut child = command.spawn_async()?;
    let status = timeout_at(deadline, child.wait()).await;
    stdout.sync_all()?;
    stderr.sync_all()?;
    let status = status.wrap_err_with(|| format!("beacon fixture deadline during {stage}"))??;
    ensure!(
        status.success(),
        "beacon fixture {stage} failed: {status}; private diagnostics: {}",
        evidence.display()
    );
    ensure!(
        Instant::now() < deadline,
        "beacon fixture deadline after {stage}"
    );
    Ok(())
}

/// Keep the independently signed fixture's block timing, payload retries and
/// due-work clock coherent with SCCP's minimum epoch. The generated source
/// network and committed drift bound are unchanged.
fn set_epoch_clock(parameters: &mut Parameters) -> Result<()> {
    let clock = &mut parameters.sumeragi;
    let cadence = NonZeroU64::new(super::epoch_retention::CADENCE_MS).expect("positive cadence");
    let minimum_lag = clock
        .max_clock_drift_ms()
        .checked_mul(2)
        .and_then(|drift| drift.checked_add(4 * cadence.get()))
        .and_then(NonZeroU64::new)
        .ok_or_else(|| eyre!("fixture clock policy overflow"))?;
    clock.block_cadence_ms = cadence;
    clock.payload_retry_interval_ms = clock.payload_retry_interval_ms.max(cadence);
    clock.due_work_max_lag_ms = clock.due_work_max_lag_ms.max(minimum_lag);
    clock.validate_clock_policy()?;

    // SCCP separately validates the shared governance carrier. Its default
    // lag covers the original localnet cadence but not the new signed one.
    let id = GovernanceClockParametersV1::parameter_id();
    let mut governance = parameters
        .custom
        .get(id)
        .map(GovernanceClockParametersV1::from_custom_parameter)
        .transpose()
        .map_err(|error| eyre!(error))?
        .unwrap_or_default();
    governance.due_work_max_lag_ms = governance.due_work_max_lag_ms.max(minimum_lag.get());
    governance
        .validate(clock.max_clock_drift_ms(), cadence.get())
        .map_err(|error| eyre!(error))?;
    parameters.custom.insert(CustomParameter::new(
        id.clone(),
        json::to_json(&governance)?.parse::<iroha_primitives::json::Json>()?,
    ));
    Ok(())
}

#[test]
fn fixture_clock_keeps_drift_and_meets_cadence_and_retry_bounds() -> Result<()> {
    let mut parameters = Parameters::default();
    let drift = parameters.sumeragi.max_clock_drift_ms();
    set_epoch_clock(&mut parameters)?;
    let governance = GovernanceClockParametersV1::from_custom_parameter(
        parameters
            .custom
            .get(GovernanceClockParametersV1::parameter_id())
            .expect("signed governance clock"),
    )
    .map_err(|error| eyre!(error))?;
    let clock = &mut parameters.sumeragi;
    governance
        .validate(drift, clock.block_cadence_ms.get())
        .map_err(|error| eyre!(error))?;
    assert_eq!(governance.due_work_max_lag_ms, clock.due_work_max_lag_ms());
    assert_eq!(clock.max_clock_drift_ms(), drift);
    assert_eq!(
        clock.block_cadence_ms.get(),
        super::epoch_retention::CADENCE_MS
    );
    assert!(clock.payload_retry_interval_ms >= clock.block_cadence_ms);
    clock.validate_clock_policy()?;
    clock.due_work_max_lag_ms = NonZeroU64::new(clock.due_work_max_lag_ms() - 1).unwrap();
    assert!(clock.validate_clock_policy().is_err());
    Ok(())
}

// Peer routing rules select physical policy. The signed Sumeragi policy must
// independently place the same account on the public test lane for native ordering.
fn bind_routed_account(parameters: &mut Parameters, authority: &str) -> Result<()> {
    let mut policy = parameters
        .custom
        .get(&SumeragiLanePolicy::parameter_id())
        .and_then(SumeragiLanePolicy::from_custom_parameter)
        .transpose()
        .map_err(|error| eyre!(error))?
        .ok_or_else(|| eyre!("native localnet omitted signed lane policy"))?;
    policy.routes.insert(
        0,
        SumeragiLaneRoute {
            lane: LaneId::new(super::ROUTED_LANE),
            account: Some(authority.to_owned()),
            instruction: None,
        },
    );
    policy.validate().map_err(|error| eyre!(error))?;
    parameters.custom.insert(policy.into_custom_parameter());
    Ok(())
}

#[test]
fn signed_lane_policy_places_only_the_routed_account_on_the_public_test_lane() -> Result<()> {
    use iroha_data_model::{
        sns::{DATASPACE_ALIAS_SUFFIX_ID, NameSelectorV1},
        sumeragi_lanes::{SumeragiFixedLane, SumeragiLaneMember},
    };
    use iroha_model_base::topology::DataSpaceId;

    let mut parameters = Parameters::default();
    let authority = AccountId::new(KeyPair::try_random()?.public_key().clone())
        .to_i105_for_discriminant(369)?;
    let mut policy = SumeragiLanePolicy::for_chain(
        parameters.sumeragi.clone(),
        iroha_sumeragi::availability::recommended_data_availability_layout(),
    );
    parameters
        .custom
        .insert(policy.clone().into_custom_parameter());
    assert!(bind_routed_account(&mut parameters, &authority).is_err());
    let mut committee = Vec::new();
    for seed in 1_u8..=4 {
        let key = KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal);
        committee.push(SumeragiLaneMember {
            peer: PeerId::new(key.public_key().clone()),
            pop: iroha_crypto::bls_normal_pop_prove(key.private_key())?,
        });
    }
    committee.sort_by(|left, right| left.peer.cmp(&right.peer));
    let lane = LaneId::new(super::ROUTED_LANE);
    policy.fixed.push(SumeragiFixedLane {
        lane,
        dataspace: DataSpaceId::from_hash(
            &NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, super::ROUTED_SPACE)
                .expect("canonical public data space alias")
                .name_hash(),
        ),
        committee,
    });
    policy.routes.push(SumeragiLaneRoute {
        lane: LaneId::new(0),
        account: Some("*@universal".into()),
        instruction: None,
    });
    parameters
        .custom
        .insert(policy.clone().into_custom_parameter());
    bind_routed_account(&mut parameters, &authority)?;
    let mut signed = SumeragiLanePolicy::from_custom_parameter(
        parameters
            .custom
            .get(&SumeragiLanePolicy::parameter_id())
            .unwrap(),
    )
    .unwrap()
    .map_err(|error| eyre!(error))?;
    assert_eq!(
        signed.routes.remove(0),
        SumeragiLaneRoute {
            lane,
            account: Some(authority),
            instruction: None
        }
    );
    assert_eq!(signed, policy);
    Ok(())
}

/// Bind the routed signer, NPoS epoch and clock before computing the signed metadata.
fn short_epoch_manifest(path: &Path, authority: &str) -> Result<()> {
    let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    let raw = RawGenesisTransaction::from_path(path)?;
    raw.effective_parameters()?;
    let mut value = json::value::to_value(&raw)?;
    let transactions = value
        .get_mut("transactions")
        .and_then(json::Value::as_array_mut)
        .ok_or_else(|| eyre!("native manifest has no transactions"))?;
    let mut count = 0;
    for transaction in transactions {
        let Some(parameters_value) = transaction.get_mut("parameters") else {
            continue;
        };
        if parameters_value.is_null() {
            continue;
        }
        count += 1;
        let mut parameters: Parameters = json::value::from_value(parameters_value.clone())?;
        let id = SumeragiNposParameters::parameter_id();
        let mut npos = parameters
            .custom
            .get(&id)
            .map(SumeragiNposParameters::from_custom_parameter)
            .transpose()?
            .flatten()
            .ok_or_else(|| eyre!("native localnet omitted valid signed NPoS parameters"))?;
        ensure!(
            npos.max_validators == 4,
            "native fixture roster ceiling is not four"
        );
        set_epoch_clock(&mut parameters)?;
        bind_routed_account(&mut parameters, authority)?;
        npos.epoch_length_blocks =
            NonZeroU64::new(super::epoch_retention::EPOCH_LENGTH).expect("positive fixture epoch");
        // Retain evidence within the signed three-epoch window, rather than
        // truncating only the epoch while leaving incompatible production bounds.
        parameters.sumeragi.epoch_length_blocks = npos.epoch_length_blocks;
        npos.evidence_horizon_blocks = super::epoch_retention::EPOCH_LENGTH;
        npos.slashing_delay_blocks = super::epoch_retention::EPOCH_LENGTH;
        npos.validate().map_err(|error| eyre!(error))?;
        parameters.custom.insert(npos.into_custom_parameter());
        *parameters_value = json::value::to_value(&parameters)?;
    }
    ensure!(
        count == 1,
        "native fixture must have one structured parameter block"
    );
    let raw = RawGenesisTransaction::from_json_slice_at_path(&json::to_vec(&value)?, path)?
        .with_consensus_meta()?;
    fs::write(path, json::to_vec(&raw)?)?;
    Ok(())
}

// Exercise the real generator-to-reset contract before fixture overlays change the source.
// These outputs remain unused private evidence; the four running peers keep the local layout.
async fn materialize_generated_validator_configs(
    root: &Path,
    directory: &Path,
    cli: &ResolvedProgram,
    api_base: u16,
    deadline: Instant,
) -> Result<()> {
    let network: NetworkId = fs::read_to_string(directory.join("genesis.expected_hash"))?
        .trim()
        .parse()?;
    let deployment = KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)?;
    let output_dir = root.join("materialized-validator-configs");
    fs::create_dir(&output_dir)?;
    fs::set_permissions(&output_dir, fs::Permissions::from_mode(0o700))?;
    for peer in 0..4 {
        let role = format!("taira-validator-{}", peer + 1);
        let source = fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(directory.join(format!("peer{peer}.toml")))?;
        let output = output_dir.join(format!("{role}.toml"));
        let mut command = cli.command()?;
        command
            .args([
                "taira",
                "public-reset",
                "materialize-validator-config",
                "--config-fd",
                "198",
            ])
            .arg("--localnet-dir")
            .arg(directory)
            .arg("--validator")
            .arg(&role)
            .arg("--network-id")
            .arg(network.to_string())
            .arg("--genesis-file")
            .arg(format!("/srv/taira/{role}/genesis.json"))
            .arg("--operator-public-key")
            .arg(deployment.public_key().to_string())
            .arg("--torii-bind-address")
            .arg(format!("127.0.0.1:{}", api_base + peer))
            .arg("--output")
            .arg(&output);
        super::inherit(&mut command, &[(source.as_fd(), 198)])?;
        run(
            command,
            &root.join(format!("prepare-materialize-{role}")),
            deadline,
            "generated validator reset materialization",
        )
        .await?;
        let metadata = fs::symlink_metadata(&output)?;
        ensure!(
            metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.permissions().mode() & 0o7777 == 0o600,
            "materialized validator must remain a direct private file"
        );
        // Native test code alone reads the fixture-owned private output. Never emit its body.
        let projected: toml::Table = toml::from_str(&fs::read_to_string(&output)?)
            .map_err(|_| eyre!("materialized validator is not TOML"))?;
        ensure!(
            projected["torii"]["address"].as_str()
                == Some(
                    iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], api_base + peer))
                        .to_literal()
                        .as_str()
                ),
            "materialized validator omitted the explicit loopback Torii listener"
        );
        ensure!(
            projected["torii"]["operator_signatures"]["allowed_public_keys"]
                == toml::Value::Array(vec![deployment.public_key().to_string().into()]),
            "materialized validator omitted the explicit deployment key"
        );
    }
    Ok(())
}

/// Materialize fresh fixture keys only through Kagami, then sign and independently
/// validate the exact short-epoch genesis before constructing its public request.
pub(super) async fn prepare(
    root: &Path,
    kagami: &ResolvedProgram,
    cli: &ResolvedProgram,
    api_base: u16,
    p2p_base: u16,
    deadline: Instant,
) -> Result<Prepared> {
    ensure!(api_base > 0 && p2p_base > 0, "zero fixture port");
    let api_end = api_base
        .checked_add(3)
        .ok_or_else(|| eyre!("API port range overflow"))?;
    let p2p_end = p2p_base
        .checked_add(3)
        .ok_or_else(|| eyre!("P2P port range overflow"))?;
    ensure!(
        api_end < p2p_base || p2p_end < api_base,
        "fixture port ranges overlap"
    );
    let directory = root.join("localnet");
    ensure!(
        !directory.try_exists()?,
        "native localnet output already exists"
    );
    let mut generate = kagami.command()?;
    generate
        .args([
            "sora-network",
            "generate",
            "--peers",
            "4",
            "--chain-id",
            "fc56984b-2be7-431d-840e-21514d1883f0",
            "--profile",
            "nexus",
            "--block-cadence-ms",
            "2000",
            "--bind-host",
            "127.0.0.1",
            "--public-host",
            "127.0.0.1",
            "--base-api-port",
            &api_base.to_string(),
            "--base-p2p-port",
            &p2p_base.to_string(),
            "--out-dir",
        ])
        .arg(&directory);
    run(
        generate,
        &root.join("prepare-localnet"),
        deadline,
        "fresh native localnet",
    )
    .await?;
    materialize_generated_validator_configs(root, &directory, cli, api_base, deadline).await?;
    iroha_genesis::init_instruction_registry();
    // A changed manifest defines a different network. Kagami correctly refuses
    // to replace a published identity, so all final outputs have fresh paths.
    let genesis_directory = directory.join("final-genesis");
    fs::create_dir(&genesis_directory)?;
    let manifest_path = genesis_directory.join("genesis.json");
    let routed_client = routed_account_and_snapshot_config(&directory, &manifest_path)?;
    let genesis_public_key =
        PublicKey::from_str(fs::read_to_string(directory.join("genesis.public_key"))?.trim())?;
    fs::copy(
        directory.join("genesis.public_key"),
        genesis_directory.join("genesis.public_key"),
    )?;
    let mut sign = kagami.command()?;
    sign.args(["genesis", "sign"])
        .arg(&manifest_path)
        .arg("--out-file")
        .arg(genesis_directory.join("genesis.signed.nrt"))
        .arg("--bound-manifest-out")
        .arg(&manifest_path)
        .arg("--expected-hash-out")
        .arg(genesis_directory.join("genesis.expected_hash"))
        .arg("--private-key-file")
        .arg(directory.join("genesis.private_key"))
        .arg("--expected-public-key")
        .arg(genesis_public_key.to_string())
        .arg("--config")
        .arg(directory.join("peer0.toml"));
    run(
        sign,
        &root.join("prepare-genesis-sign"),
        deadline,
        "short-epoch genesis signing",
    )
    .await?;
    let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    let network_id = NetworkId::from_str(
        fs::read_to_string(genesis_directory.join("genesis.expected_hash"))?.trim(),
    )?;
    let manifest = RawGenesisTransaction::from_path(&manifest_path)?;
    let bundle = validate_prepared_genesis_bundle(
        &fs::read(genesis_directory.join("genesis.signed.nrt"))?,
        &manifest,
        &genesis_public_key,
        network_id.into_genesis_hash(),
    )?;
    let roster = genesis_committee_peers(bundle.block())?;
    ensure!(
        roster.len() == 4,
        "native genesis did not authenticate four voters"
    );
    // FD198 config parsing cannot resolve a relative identity-file path. Bind
    // the verified public identity inline while preserving all other config data.
    for index in 0..4 {
        let path = directory.join(format!("peer{index}.toml"));
        let mut config: toml::Table = fs::read_to_string(&path)?.parse()?;
        let genesis = config
            .get_mut("genesis")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("native peer config omitted genesis"))?;
        ensure!(
            genesis.remove("expected_hash_file").is_some(),
            "native peer omitted identity file binding"
        );
        ensure!(
            genesis
                .insert(
                    "expected_hash".into(),
                    toml::Value::String(network_id.to_string())
                )
                .is_none(),
            "native peer has conflicting identity bindings"
        );
        ensure!(
            genesis
                .get("file")
                .and_then(toml::Value::as_str)
                .map(Path::new)
                == Some(directory.join("genesis.signed.nrt").as_path()),
            "native peer omitted original signed genesis binding"
        );
        genesis.insert(
            "file".into(),
            toml::Value::String(
                genesis_directory
                    .join("genesis.signed.nrt")
                    .to_string_lossy()
                    .into_owned(),
            ),
        );
        fs::write(path, toml::to_string(&config)?)?;
    }
    // All three native clients must select the same authenticated
    // final identity as every validator; the original identity stays untouched.
    for path in [
        directory.join("client.toml"),
        routed_client.clone(),
        directory.join("deployment-owner.toml"),
    ] {
        let mut client: toml::Table = fs::read_to_string(&path)?.parse()?;
        ensure!(
            client
                .remove("network_id_file")
                .as_ref()
                .and_then(toml::Value::as_str)
                == Some("genesis.expected_hash"),
            "native client omitted original network identity binding"
        );
        ensure!(
            client
                .insert(
                    "network_id".into(),
                    toml::Value::String(network_id.to_string())
                )
                .is_none(),
            "native client has conflicting network identity bindings"
        );
        fs::write(path, toml::to_string(&client)?)?;
    }
    ensure!(
        Instant::now() < deadline,
        "beacon fixture deadline after genesis preparation"
    );
    Ok(Prepared {
        directory,
        genesis_directory,
        roster,
        network_id,
        genesis_public_key,
        routed_client,
    })
}
