//! Clean-client deployment uses the shipping CLI, three durable transactions and four peers.
//! Fixture-owned genesis/configuration establish trust before any proof response is read.
use super::production_beacon_bootstrap::epoch_retention::{CADENCE_MS, PULSE_PARENT};
use super::runtime_catalog_transition::real_custody::paid::{Deployment, Rent};
use super::*;
use iroha_config::base::read::ConfigReader;
use iroha_core::release_identity::BuildIdentity;
use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_data_model::{
    alias_setup::{AliasDataspaceBootstrapGrantV1, AliasPlanDispositionV1, AliasTransactionPlanV1},
    isi::{
        RegisterBox, SetParameter,
        staking::{ActivatePublicLaneValidator, RegisterPublicLaneValidator},
    },
    nexus::{
        LaneCatalog, LaneLifecycleParameterV1, LaneLifecycleStatusV1, NativeLaneManifestV1,
        NexusCatalogTransitionV1, RuntimeLaneManifestV1,
    },
    parameter::Parameter,
    transaction::{Executable, SignedTransaction},
};
use iroha_model_base::{peer::PeerId, topology::LaneId};
use iroha_test_network::ResolvedProgram;
use iroha_version::codec::DecodeVersioned as _;
use norito::{codec::Encode as _, json::JsonSerialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

const CHAIN: &str = "fc56984b-2be7-431d-840e-21514d1883f0";
// The generated Taira baseline already contains DPN. The paid deployment
// must create a new data space and extend the authenticated lane namespace.
pub(super) const DEPLOYMENT_ALIAS: &str = "testpay";
// Independently compute the single journal identity from canonical binary
// account and network identity, never the CLI's returned path.
pub(super) fn operation_id(network: iroha_data_model::NetworkId, owner: &AccountId) -> String {
    hex(&iroha_crypto::sha256(
        (
            "iroha:dataspace-operation:v1",
            network,
            owner.clone(),
            DEPLOYMENT_ALIAS.to_owned(),
        )
            .encode(),
    ))
}

#[test]
fn journal_identity_is_bound_to_both_owner_and_genesis() {
    use iroha_crypto::{Algorithm, KeyPair};
    let owner = |seed| {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    let network = |seed: u8| {
        iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([
            seed,
        ])))
    };
    let id = operation_id(network(1), &owner(2));
    assert_eq!(id.len(), 64);
    assert_eq!(unhex(&id).unwrap().len(), 32);
    assert_ne!(id, operation_id(network(1), &owner(3)));
    assert_ne!(id, operation_id(network(4), &owner(2)));
}

const CADENCE: Duration = Duration::from_millis(CADENCE_MS);
const PHASES: [&str; 3] = ["catalog", "bootstrap", "aliases"];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(value: &str) -> Result<Vec<u8>> {
    ensure!(
        value.len().is_multiple_of(2) && value.is_ascii(),
        "invalid wire hexadecimal"
    );
    let bytes = (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(hex(&bytes) == value, "noncanonical wire hexadecimal");
    Ok(bytes)
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    value
        .get(name)
        .ok_or_else(|| eyre!("native output omitted {name}"))
}

fn text_field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    field(value, name)?
        .as_str()
        .ok_or_else(|| eyre!("{name} is not text"))
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[derive(JsonSerialize)]
struct TrustPeer {
    torii_origin: String,
    peer_id: PeerId,
    node_fingerprint: Hash,
    build_fingerprint: Hash,
    config_fingerprint: Hash,
}

#[derive(JsonSerialize)]
struct ParentTls {
    origin: String,
    root_der_hex: String,
}

#[derive(JsonSerialize)]
struct Trust {
    parent_tls: ParentTls,
    chain: iroha_model_base::chain::ChainId,
    account_chain_discriminant: u16,
    genesis_public_key: PublicKey,
    genesis_signed_wire_hex: String,
    peers: Vec<TrustPeer>,
}

/// Exact fresh fixture inputs supplied after native beacon installation.
pub(super) struct PaidDeploymentFixture<'a> {
    pub binary: &'a ResolvedProgram,
    /// Exact immutable harness identity admitted before the shared custody ceremony.
    pub build_identity: BuildIdentity,
    pub config: &'a Path,
    pub owner_key: &'a Path,
    pub parent_origin: &'a str,
    pub parent_root_der: &'a [u8],
    pub operator: &'a Path,
    pub root: &'a Path,
    pub genesis_wire: &'a [u8],
    pub genesis_public_key: &'a PublicKey,
    pub peer_configs: &'a [PathBuf],
    pub clients: &'a [iroha::client::Client],
}

/// Trust comes from freshly generated native files, never HTTP discovery.
fn fixture_trust(
    fixture: &PaidDeploymentFixture<'_>,
    owner: &iroha::config::Config,
    build: BuildIdentity,
) -> Result<(Trust, LaneCatalog, BTreeMap<PeerId, AccountId>)> {
    let _ = iroha_core::release_identity::genesis_identity(
        fixture.genesis_wire,
        fixture.genesis_public_key,
    )?;
    let genesis = iroha_genesis::decode_signed_genesis(fixture.genesis_wire)?;
    ensure!(
        owner.chain.to_string() == CHAIN
            && owner.account_chain_discriminant == 369
            && owner.network_id == iroha_data_model::NetworkId::from_genesis_hash(genesis.hash()),
        "fixture owner must bind the exact Taira signed genesis"
    );
    let genesis_peers = iroha_genesis::signed_genesis_validator_pops(&genesis)?;
    ensure!(
        genesis_peers.len() == 4 && fixture.peer_configs.len() == 4 && fixture.clients.len() == 4,
        "fixture requires exactly four BLS validators"
    );
    let mut peers = Vec::new();
    let mut selected = std::collections::BTreeSet::new();
    let mut baseline = None;
    for (config_path, client) in fixture.peer_configs.iter().zip(fixture.clients) {
        let config = ConfigReader::new()
            .without_env()
            .read_toml_with_extends(config_path)
            .map_err(|error| eyre!("read native fixture configuration: {error:?}"))?
            .read_and_complete::<iroha_config::parameters::user::Root>()
            .map_err(|error| eyre!("decode native fixture configuration: {error:?}"))?
            .parse()
            .map_err(|error| eyre!("validate native fixture configuration: {error:?}"))?;
        if peers.is_empty() {
            let https = config
                .torii
                .transport
                .https
                .as_ref()
                .ok_or_else(|| eyre!("first validator omitted its parent HTTPS listener"))?;
            ensure!(
                fixture.parent_origin == format!("https://{}/", https.address.value())
                    && !fixture.parent_root_der.is_empty(),
                "explicit parent must match the native HTTPS listener"
            );
        }
        let catalog = config.nexus.configured_lane_catalog.clone();
        ensure!(
            catalog
                .lanes()
                .iter()
                .all(|lane| lane.alias != DEPLOYMENT_ALIAS)
                && config
                    .nexus
                    .configured_dataspace_catalog
                    .entries()
                    .iter()
                    .all(|space| space.alias != DEPLOYMENT_ALIAS),
            "fixture lane must be absent before deployment"
        );
        if let Some(expected) = &baseline {
            ensure!(
                &catalog == expected,
                "fixture validators disagree on the initial catalog"
            );
        } else {
            baseline = Some(catalog);
        }
        let id = config.common.peer.id.clone();
        let context = client.to_builder();
        ensure!(
            config.common.chain == owner.chain
                && context.chain == owner.chain
                && context.network_id == owner.network_id
                && context.torii_url.as_str()
                    == format!("http://{}/", config.torii.address.value())
                && genesis_peers.iter().any(|(key, _)| key == id.public_key())
                && selected.insert(id.clone()),
            "fixture must bind each distinct signed-genesis validator to its native endpoint"
        );
        peers.push(TrustPeer {
            torii_origin: context.torii_url.to_string(),
            node_fingerprint: Hash::new(id.encode()),
            peer_id: id,
            build_fingerprint: build.build_fingerprint(),
            config_fingerprint: iroha_core::sumeragi::node::configuration_fingerprint(
                genesis_peers.len(),
                &config.sumeragi.local,
                &iroha_core::sumeragi::driver::DriverConfig::default(),
                &config.sumeragi.retired_keys,
            ),
        });
    }
    let authorities = genesis_validator_authorities(
        genesis
            .external_transactions()
            .filter_map(|transaction| match transaction.instructions() {
                Executable::Instructions(instructions) => Some(instructions),
                _ => None,
            })
            .flat_map(|instructions| instructions.iter()),
        &selected,
    )?;
    Ok((
        Trust {
            parent_tls: ParentTls {
                origin: fixture.parent_origin.to_owned(),
                root_der_hex: hex(fixture.parent_root_der),
            },
            chain: owner.chain.clone(),
            account_chain_discriminant: owner.account_chain_discriminant,
            genesis_public_key: fixture.genesis_public_key.clone(),
            genesis_signed_wire_hex: hex(fixture.genesis_wire),
            peers,
        },
        baseline.ok_or_else(|| eyre!("fixture catalog is absent"))?,
        authorities,
    ))
}

// Native Taira genesis binds runtime authority accounts to distinct BLS peers.
// The authenticated core-lane registration, not a key-derived account guess,
// selects the authority reused by the new restricted lane.
fn genesis_validator_authorities<'a>(
    instructions: impl Iterator<Item = &'a InstructionBox>,
    peers: &BTreeSet<PeerId>,
) -> Result<BTreeMap<PeerId, AccountId>> {
    let mut registered = BTreeSet::new();
    let mut activated = BTreeSet::new();
    let mut all_bindings = BTreeMap::new();
    let mut core_bindings = BTreeMap::new();
    for instruction in instructions {
        if let Some(RegisterBox::Account(account)) =
            instruction.as_any().downcast_ref::<RegisterBox>()
        {
            registered.insert(account.object.id.clone());
        }
        if let Some(activation) = instruction
            .as_any()
            .downcast_ref::<ActivatePublicLaneValidator>()
            && activation.lane_id == LaneId::SINGLE
        {
            ensure!(
                activated.insert(activation.validator.clone()),
                "duplicate signed core-lane activation"
            );
        }
        if let Some(binding) = instruction
            .as_any()
            .downcast_ref::<RegisterPublicLaneValidator>()
        {
            ensure!(
                peers.contains(&binding.peer_id),
                "signed validator binding names a peer outside the trusted roster"
            );
            if let Some(previous) =
                all_bindings.insert(binding.peer_id.clone(), binding.validator.clone())
            {
                ensure!(
                    previous == binding.validator,
                    "signed cross-lane validator authority conflicts"
                );
            }
            if binding.lane_id == LaneId::SINGLE {
                ensure!(
                    core_bindings
                        .insert(binding.peer_id.clone(), binding.validator.clone())
                        .is_none(),
                    "duplicate signed core-lane validator binding"
                );
            }
        }
    }
    let accounts = core_bindings.values().cloned().collect::<BTreeSet<_>>();
    ensure!(
        peers.len() == 4
            && core_bindings.keys().cloned().collect::<BTreeSet<_>>() == *peers
            && accounts.len() == peers.len(),
        "signed core-lane authorities must bind all four peers distinctly"
    );
    ensure!(
        accounts.iter().all(|account| registered.contains(account)) && activated == accounts,
        "signed core-lane authorities must be registered and activated accounts"
    );
    Ok(core_bindings)
}

// Independently compare native CLI output with the authenticated fixture inputs;
// this oracle never supplies a manifest to the deployment command.
fn assert_generated_lane_manifest(
    intent: &Value,
    trust: &Trust,
    authorities: &BTreeMap<PeerId, AccountId>,
    expected_lane: LaneId,
) -> Result<RuntimeLaneManifestV1> {
    let runtime: RuntimeLaneManifestV1 = json::from_value(field(intent, "lane_manifest")?.clone())?;
    runtime.validate_structure()?;
    let descriptor: NativeLaneManifestV1 = json::from_str(runtime.manifest.get())?;
    ensure!(
        runtime.lane_id == expected_lane
            && descriptor.lane.as_deref() == Some(DEPLOYMENT_ALIAS)
            && descriptor.version == Some(NativeLaneManifestV1::VERSION)
            && descriptor.quorum == Some(3)
            && descriptor.governance.is_none()
            && descriptor.protected_namespaces.is_none()
            && descriptor.hooks.is_none()
            && descriptor.privacy_commitments.is_none(),
        "native plan changed the requested lane manifest policy"
    );
    let bindings = descriptor
        .validators
        .ok_or_else(|| eyre!("native plan omitted validator bindings"))?;
    let expected = trust
        .peers
        .iter()
        .map(|peer| (&peer.peer_id, &peer.torii_origin))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        trust.peers.len() == 4
            && expected.len() == 4
            && authorities.len() == 4
            && bindings.len() == 4,
        "native plan must retain all four independently selected validator bindings"
    );
    let mut observed = BTreeSet::new();
    for binding in bindings {
        let literal = binding
            .peer_id
            .as_deref()
            .ok_or_else(|| eyre!("native validator binding omitted its peer identity"))?;
        let peer: PeerId = literal.parse()?;
        let authority = authorities
            .get(&peer)
            .ok_or_else(|| eyre!("native plan substituted a peer outside signed genesis"))?;
        let endpoint = expected
            .get(&peer)
            .ok_or_else(|| eyre!("native plan selected a peer outside its trust profile"))?;
        ensure!(
            peer.to_string() == literal
                && observed.insert(peer)
                && binding.validator.as_deref()
                    == Some(authority.to_i105_for_discriminant(369)?.as_str())
                && binding.torii_url.as_deref() == Some(endpoint.as_str()),
            "native plan changed or duplicated the signed authority/peer/endpoint binding"
        );
    }
    Ok(runtime)
}

// Only public status fields may enter failure diagnostics. Never include phase
// instructions, prepared wire, aliases, or authenticated committed payloads.
fn public_phase_summary(report: Option<&Value>) -> Vec<Value> {
    report
        .and_then(|report| report.get("verification"))
        .and_then(|verification| verification.get("transactions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|phase| {
            let status = |name| {
                let observation = phase.get(name);
                let details = observation.and_then(|value| value.get("status"));
                let kind = details
                    .and_then(|value| value.get("kind"))
                    .and_then(Value::as_str);
                let block_height = details
                    .and_then(|value| value.get("block_height"))
                    .and_then(Value::as_u64);
                let scope = observation
                    .and_then(|value| value.get("scope"))
                    .and_then(Value::as_str);
                let resolved_from = observation
                    .and_then(|value| value.get("resolved_from"))
                    .and_then(Value::as_str);
                norito::json!({
                    "kind": kind,
                    "block_height": block_height,
                    "scope": scope,
                    "resolved_from": resolved_from
                })
            };
            let phase_name = phase.get("phase").and_then(Value::as_str);
            let state = phase.get("state").and_then(Value::as_str);
            let transaction_hash = phase.get("transaction_hash").and_then(Value::as_str);
            let global_status = status("global_status");
            let peer_status = status("peer_status");
            norito::json!({
                "phase": phase_name,
                "state": state,
                "transaction_hash": transaction_hash,
                "global_status": global_status,
                "peer_status": peer_status
            })
        })
        .collect()
}

struct Cli {
    binary: ResolvedProgram,
    definition: PathBuf,
    trust: PathBuf,
    state: PathBuf,
    operator: PathBuf,
    catalog_ttl_ms: u64,
}

// The clean CLI constructs its own client from the definition. It never
// reads the fixture's owner TOML. Forward its signed lifetime only on apply.
fn deployment_time_args(operation: &str, timeout_ms: u64, catalog_ttl_ms: u64) -> Vec<String> {
    let mut args = vec!["--timeout-ms".into(), timeout_ms.to_string()];
    if operation == "apply" {
        args.extend(["--catalog-ttl-ms".into(), catalog_ttl_ms.to_string()]);
    }
    args
}

#[test]
fn deployment_time_args_separate_signed_catalog_lifetime_and_observation_deadline() {
    for operation in ["plan", "status"] {
        assert_eq!(
            deployment_time_args(operation, 15_000, 540_000),
            ["--timeout-ms", "15000"]
        );
    }
    for timeout in [15_000, 142_931] {
        assert_eq!(
            deployment_time_args("apply", timeout, 540_000),
            [
                "--timeout-ms",
                &timeout.to_string(),
                "--catalog-ttl-ms",
                "540000"
            ]
        );
    }
}

impl Cli {
    fn command(
        &self,
        operation: &str,
        timeout_ms: u64,
    ) -> Result<iroha_test_network::ResolvedCommand> {
        let mut command = self.binary.command()?;
        command
            .env_clear()
            .args(["--machine", "--operator-private-key-file"])
            .arg(&self.operator)
            .args(["dataspace", operation])
            .arg(&self.definition)
            .arg("--trust")
            .arg(&self.trust)
            .arg("--state")
            .arg(&self.state)
            .args(deployment_time_args(
                operation,
                timeout_ms,
                self.catalog_ttl_ms,
            ))
            .stdout(iroha_fs::ProcessStdio::piped())
            .stderr(iroha_fs::ProcessStdio::inherit())
            .kill_on_drop(true);
        Ok(command)
    }

    async fn run(&self, operation: &str, deadline: Instant) -> Result<Value> {
        let started = Instant::now();
        eprintln!(
            "clean-client CLI {operation}: start, remaining {}ms",
            deadline.saturating_duration_since(started).as_millis()
        );
        let command = self.command(
            operation,
            remaining_cli_budget_ms(deadline, Instant::now())?,
        )?;
        let child = command
            .spawn_async()
            .wrap_err("failed to start native deployment CLI")?;
        let output = timeout_at(deadline, child.wait_with_output())
            .await
            .wrap_err("native dataspace deployment CLI exceeded its fixed deadline")??;
        eprintln!(
            "clean-client CLI {operation}: exited {} after {}ms, remaining {}ms",
            output.status,
            started.elapsed().as_millis(),
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
        );
        let report = json::from_slice::<Value>(&output.stdout)
            .wrap_err("native CLI did not return its typed JSON report");
        ensure!(
            output.status.success(),
            "native CLI {operation} failed: state={:?}, verification_error={:?}, phases={:?} (stderr is retained in the fixture log)",
            report.as_ref().ok().and_then(|value| value.get("state")),
            report
                .as_ref()
                .ok()
                .and_then(|value| value.get("verification_error")),
            public_phase_summary(report.as_ref().ok())
        );
        report
    }
}

fn remaining_cli_budget_ms(deadline: Instant, now: Instant) -> Result<u64> {
    let remaining_ms = u64::try_from(deadline.saturating_duration_since(now).as_millis())?;
    ensure!(
        remaining_ms > 0,
        "native deployment deadline exhausted before child dispatch"
    );
    Ok(remaining_ms)
}

#[test]
fn remaining_cli_budget_keeps_original_deadline_and_never_rounds_up() {
    let now = Instant::now();
    let deadline = now + Duration::from_millis(180_000);
    assert_eq!(remaining_cli_budget_ms(deadline, now).unwrap(), 180_000);
    assert_eq!(
        remaining_cli_budget_ms(deadline, now + Duration::from_micros(999)).unwrap(),
        179_999
    );
    assert!(remaining_cli_budget_ms(deadline, deadline - Duration::from_micros(999)).is_err());
    assert!(remaining_cli_budget_ms(deadline, deadline).is_err());
    assert!(remaining_cli_budget_ms(deadline, deadline + Duration::from_secs(1)).is_err());
}

// Two sequential cold starts protect the only live ingress. The CLI retains
// one active budget, including retries. The signed lifetime covers all three
// intervals and is fixed before obtaining a quote or signing the first bytes.
const PROVIDER_ACTIVATION: Duration = FUNCTIONAL_FINALITY_TIMEOUT.saturating_mul(2);
pub(super) const OWNER_TRANSACTION_TTL: Duration =
    PROVIDER_ACTIVATION.saturating_add(FUNCTIONAL_FINALITY_TIMEOUT);

fn resume_cli_deadline(deadline: Instant, paused: Instant, resumed: Instant) -> Result<Instant> {
    ensure!(
        resumed >= paused && resumed - paused < PROVIDER_ACTIVATION,
        "invalid provider activation interval"
    );
    let ms = remaining_cli_budget_ms(deadline, paused)?;
    Ok(resumed + Duration::from_millis(ms))
}

#[test]
fn activation_preserves_only_unused_cli_time_and_its_own_bound() -> Result<()> {
    let start = Instant::now();
    let deadline = start + FUNCTIONAL_FINALITY_TIMEOUT;
    let paused = start + Duration::from_micros(28_884_001);
    let resumed = paused + Duration::from_millis(205_378);
    let after = resume_cli_deadline(deadline, paused, resumed)?;
    assert_eq!(remaining_cli_budget_ms(after, resumed)?, 151_115);
    assert!(remaining_cli_budget_ms(after, resumed + Duration::from_millis(151_115)).is_err());
    assert!(resume_cli_deadline(deadline, deadline, deadline).is_err());
    assert!(resume_cli_deadline(deadline, paused, start).is_err());
    assert!(resume_cli_deadline(deadline, paused, paused + PROVIDER_ACTIVATION).is_err());
    Ok(())
}

// The three-cadence idle proof starts after every CLI operation. Give the
// final read only the unused budget, with scheduler delay charged against it.
fn idle_observation_window(deadline: Instant, start: Instant) -> Result<(Instant, Instant)> {
    ensure!(
        start < deadline,
        "deployment deadline expired before idle proof"
    );
    let idle = CADENCE * 3;
    Ok((start + idle, deadline + idle))
}

#[test]
fn idle_proof_preserves_only_the_remaining_observation_budget() -> Result<()> {
    let start = Instant::now();
    let remaining = CADENCE * 2 + CADENCE / 2;
    let deadline = start + remaining;
    let (read_at, read_by) = idle_observation_window(deadline, start)?;
    assert_eq!(read_at - start, CADENCE * 3);
    assert!(read_at > deadline);
    assert_eq!(read_by - read_at, remaining);
    assert!(idle_observation_window(deadline, deadline).is_err());
    assert!(idle_observation_window(deadline, read_at).is_err());
    Ok(())
}

async fn drained(
    clients: &[iroha::client::Client],
    deadline: Instant,
) -> Result<Vec<(u64, u64, u64)>> {
    timeout_at(deadline, async {
        loop {
            let statuses = try_join_all(
                clients
                    .iter()
                    .map(|client| async move { validator_status_until(client, deadline).await }),
            )
            .await?;
            if statuses.iter().all(|status| status.queue_size == 0)
                && statuses
                    .iter()
                    .all(|status| status.blocks == statuses[0].blocks)
            {
                return Ok(statuses
                    .iter()
                    .map(|status| (status.blocks, status.txs_approved, status.txs_rejected))
                    .collect());
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .wrap_err("four peers did not converge with empty queues")?
}

fn retained_transactions(
    operation: &Path,
    owner: &iroha::config::Config,
    plan: &Value,
) -> Result<BTreeMap<String, Vec<u8>>> {
    use iroha_data_model::{
        asset::AssetDefinitionId,
        transaction::{FeePaymentIntent, signed::FeeChargeKind},
    };
    use iroha_primitives::numeric::Quantity;

    let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    let id = operation_id(owner.network_id, &owner.account);
    let saved = fs::read(operation.join("plan.json"))?;
    let definition_bytes = fs::read(operation.join("definition.json"))?;
    let definition: Value = json::from_slice(&definition_bytes)?;
    let manifest = field(plan, "manifest")?;
    let spending = field(manifest, "spending")?;
    let intent = text_field(plan, "intent_sha256")?;
    ensure!(
        operation.file_name() == Some(std::ffi::OsStr::new(&id))
            && text_field(plan, "operation_id")? == id
            && text_field(manifest, "operation_id")? == id
            && text_field(&definition, "name")? == DEPLOYMENT_ALIAS
            && field(&definition, "owner")? == field(manifest, "owner")?
            && field(&definition, "network_id")? == field(manifest, "network_id")?
            && field(&definition, "max_fee")? == field(spending, "max_fee")?
            && &json::from_slice::<Value>(&saved)? == plan,
        "retained definition and plan must match the original operation"
    );
    let max_fee: Quantity = json::from_value(field(spending, "max_fee")?.clone())?;
    let asset: AssetDefinitionId =
        json::from_value(field(spending, "asset_definition_id")?.clone())?;
    // The one-year fixture acquires two names. Reserve rent once across all phases.
    let price: Quantity = "0.5".parse()?;
    let rent = price.checked_add(&price)?;
    let mut liability = rent.clone();
    let transition: NexusCatalogTransitionV1 =
        json::from_value(field(plan, "catalog_transition")?.clone())?;
    let grant: AliasDataspaceBootstrapGrantV1 =
        json::from_value(field(plan, "bootstrap_grant")?.clone())?;
    let mut retained = BTreeMap::new();
    for phase in PHASES {
        let name = format!("{phase}.prepared.json");
        let bytes = fs::read(operation.join(&name))?;
        let prepared: Value = json::from_slice(&bytes)?;
        ensure!(
            text_field(&prepared, "phase")? == phase
                && text_field(&prepared, "operation_id")? == id
                && text_field(&prepared, "intent_sha256")? == intent,
            "retained phase identity differs"
        );
        let wire = unhex(text_field(&prepared, "signed_transaction_wire_hex")?)?;
        let tx = SignedTransaction::decode_all_versioned(&wire)?;
        tx.verify_signature()?;
        ensure!(
            tx.encode_wire_v1()? == wire
                && tx.authority() == &owner.account
                && tx.network_id() == Some(&owner.network_id)
                && hex(tx.hash().as_ref()) == text_field(&prepared, "transaction_hash")?,
            "retained transaction differs from the exact configured owner/network/wire"
        );
        let quote: iroha_torii_shared::FeeQuoteResponse =
            json::from_value(field(&prepared, "fee_quote")?.clone())?;
        quote
            .validate_for_signed_payload(tx.payload())
            .map_err(|error| eyre!(error))?;
        ensure!(
            matches!(&quote.intent, FeePaymentIntent::Authority(payer) if payer.gas_limit.is_none())
                && !quote.components.is_empty(),
            "deployment requires a signed authority fee quote for every phase"
        );
        for component in &quote.components {
            ensure!(
                component.kind == FeeChargeKind::Nexus && component.asset_definition_id == asset,
                "deployment fee changed charge kind or asset"
            );
            liability = liability.checked_add(&component.max_amount)?;
        }
        ensure!(
            liability <= max_fee,
            "rent and signed fee limits exceed the operation cap"
        );
        let expected: Vec<InstructionBox> = match phase {
            "catalog" => vec![
                SetParameter::new(Parameter::Custom(
                    transition.clone().into_custom_parameter()?,
                ))
                .into(),
            ],
            "bootstrap" => vec![
                SetParameter::new(Parameter::Custom(grant.clone().into_custom_parameter()?)).into(),
            ],
            "aliases" => {
                let aliases: AliasTransactionPlanV1 =
                    json::from_value(field(&prepared, "alias_plan")?.clone())?;
                ensure!(
                    aliases.verify_hash()
                        && aliases.body.resources.len() == 2
                        && aliases.body.instructions.len() == 2
                        && aliases.body.blockers.is_empty(),
                    "aliases must retain the exact two-resource native paid plan"
                );
                ensure!(
                    aliases.body.authority == owner.account
                        && aliases.body.network_id == owner.network_id
                        && matches!(aliases.body.totals_by_asset.as_slice(), [total]
                            if total.payment_asset == asset && total.amount == rent),
                    "paid alias plan changed its authority, network or total"
                );
                ensure!(
                    aliases
                        .body
                        .resources
                        .iter()
                        .all(
                            |resource| resource.disposition == AliasPlanDispositionV1::Create
                                && resource
                                    .quote
                                    .as_ref()
                                    .is_some_and(|quote| quote.exact_amount == price
                                        && quote.guard.max_amount == price
                                        && quote.guard.expected_payment_asset == asset)
                        ),
                    "both aliases must be paid creates at the selected native price"
                );
                aliases
                    .body
                    .instructions
                    .iter()
                    .map(|frame| {
                        iroha_data_model::isi::decode_instruction_from_pair(
                            &frame.wire_id,
                            &frame.framed_payload,
                        )
                        .map_err(Into::into)
                    })
                    .collect::<Result<Vec<_>>>()?
            }
            _ => unreachable!("closed three-phase set"),
        };
        ensure!(
            tx.instructions() == &Executable::from(expected),
            "unexpected phase instructions"
        );
        let prepared_digest = hex(&iroha_crypto::sha256(&bytes));
        retained.insert(name, bytes);
        for suffix in ["submitted.json", "submission-result.json"] {
            let name = format!("{phase}.{suffix}");
            let bytes = fs::read(operation.join(&name))?;
            let value: Value = json::from_slice(&bytes)?;
            if suffix == "submitted.json" {
                let claim = value
                    .as_str()
                    .ok_or_else(|| eyre!("dispatch claim is not text"))?;
                ensure!(
                    claim == prepared_digest,
                    "dispatch claim must bind the exact native canonical prepared JSON"
                );
            } else {
                ensure!(
                    text_field(&value, "transaction_hash")? == hex(tx.hash().as_ref())
                        && field(&value, "accepted")?.as_bool() == Some(true)
                        && field(&value, "error")?.is_null(),
                    "phase {phase} submission was not accepted exactly"
                );
            }
            retained.insert(name, bytes);
        }
    }
    let names = fs::read_dir(operation)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    for suffix in [
        ".prepared.json",
        ".submitted.json",
        ".submission-result.json",
    ] {
        ensure!(
            names
                .iter()
                .filter(|name| name.to_string_lossy().ends_with(suffix))
                .count()
                == 3,
            "each of the three phases must have exactly one prepared/claimed/submission record"
        );
    }
    // Fresh per-invocation finality receipts can differ. These inputs cannot.
    retained.insert("definition.json".into(), definition_bytes);
    retained.insert("plan.json".into(), saved);
    Ok(retained)
}

fn assert_completed(report: &Value, operation: &Path, trust: &Trust) -> Result<()> {
    ensure!(
        text_field(report, "state")? == "completed"
            && field(report, "deployment_complete")?.as_bool() == Some(true)
            && field(report, "verification_error")?.is_null(),
        "native deployment did not complete: state={:?}, deployment_complete={:?}, verification_error={:?}, phases={:?}",
        report.get("state"),
        report.get("deployment_complete"),
        report.get("verification_error"),
        public_phase_summary(Some(report))
    );
    let receipt = text_field(report, "completion_receipt")?;
    ensure!(
        !receipt.contains('/') && receipt.starts_with("completion-") && receipt.ends_with(".json"),
        "invalid completion receipt path"
    );
    let completion: Value = json::from_slice(&fs::read(operation.join(receipt))?)?;
    let verification = field(report, "verification")?;
    let plan: Value = json::from_slice(&fs::read(operation.join("plan.json"))?)?;
    let operation_id = text_field(&plan, "operation_id")?;
    let intent = text_field(&plan, "intent_sha256")?;
    let challenge: [u8; 32] = json::from_value(field(&completion, "challenge")?.clone())?;
    ensure!(
        receipt == format!("completion-{}.json", hex(&challenge))
            && text_field(report, "operation_id")? == operation_id
            && text_field(verification, "operation_id")? == operation_id
            && text_field(&completion, "operation_id")? == operation_id
            && text_field(verification, "intent_sha256")? == intent
            && text_field(&completion, "intent_sha256")? == intent
            && field(&completion, "network_id")? == field(verification, "network_id")?
            && field(verification, "network_id")?
                == field(field(&plan, "manifest")?, "network_id")?,
        "completion was issued for a different operation or challenge"
    );
    let primary = field(verification, "transactions")?
        .as_array()
        .ok_or_else(|| eyre!("report transactions missing"))?;
    ensure!(primary.len() == PHASES.len(), "incomplete phase report");
    for (transaction, phase) in primary.iter().zip(PHASES) {
        let prepared: Value =
            json::from_slice(&fs::read(operation.join(format!("{phase}.prepared.json")))?)?;
        let wire = unhex(text_field(&prepared, "signed_transaction_wire_hex")?)?;
        ensure!(
            text_field(transaction, "phase")? == phase
                && text_field(transaction, "state")? == "applied_verification_pending"
                && text_field(transaction, "transaction_hash")?
                    == text_field(&prepared, "transaction_hash")?
                && text_field(transaction, "signed_transaction_wire_sha256")?
                    == hex(&iroha_crypto::sha256(&wire)),
            "report differs from retained {phase} transaction"
        );
    }
    let peers = field(&completion, "peers")?
        .as_array()
        .ok_or_else(|| eyre!("completion peers missing"))?;
    ensure!(
        peers.len() == 4 && trust.peers.len() == 4,
        "native completion must verify all four validators"
    );
    for (observed, expected) in peers.iter().zip(&trust.peers) {
        let id: PeerId = json::from_value(field(observed, "peer_id")?.clone())?;
        ensure!(
            id == expected.peer_id,
            "completion changed ordered peer identity"
        );
        let transactions = field(observed, "transactions")?
            .as_array()
            .ok_or_else(|| eyre!("completion transactions missing"))?;
        ensure!(
            transactions.len() == 3,
            "every peer must authenticate all three phases"
        );
        for (transaction, expected) in transactions.iter().zip(primary) {
            ensure!(
                text_field(transaction, "phase")? == text_field(expected, "phase")?
                    && text_field(transaction, "state")? == "applied_verification_pending"
                    && text_field(transaction, "transaction_hash")?
                        == text_field(expected, "transaction_hash")?
                    && text_field(transaction, "signed_transaction_wire_sha256")?
                        == text_field(expected, "signed_transaction_wire_sha256")?,
                "one peer lacks an exact applied phase"
            );
        }
    }
    Ok(())
}

pub(super) async fn run_paid_deployment<F>(
    fixture: PaidDeploymentFixture<'_>,
    activate_providers: F,
) -> Result<Deployment>
where
    F: AsyncFnOnce(HashOf<SignedTransaction>, Instant) -> Result<()>,
{
    use std::os::unix::fs::PermissionsExt as _;
    init_instruction_registry();
    ensure!(
        fixture.binary.diagnostic_path()?.is_file(),
        "exact prebuilt native CLI is absent"
    );
    let owner = iroha::config::Config::load_file(fixture.config)
        .map_err(|error| eyre!("fresh owner configuration is invalid: {error:?}"))?;
    let (trust, expected_catalog, authorities) =
        fixture_trust(&fixture, &owner, fixture.build_identity)?;
    // Extend the authenticated exclusive lane bound instead of filling a sparse
    // hole in the canonical Taira catalog, whose existing lanes end at lane 7.
    let expected_lane = LaneId::new(expected_catalog.lane_count().get());
    let id = operation_id(owner.network_id, &owner.account);
    let root = fixture.root;
    fs::create_dir(root)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    let journal = root.join("journal");
    fs::create_dir(&journal)?;
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o700))?;
    let operation = journal.join(&id);
    ensure!(
        owner.transaction_ttl == OWNER_TRANSACTION_TTL,
        "deployment owner must cover the CLI budget and both provider starts"
    );
    let cli = Cli {
        catalog_ttl_ms: u64::try_from(owner.transaction_ttl.as_millis())?,
        binary: fixture.binary.clone(),
        definition: root.join("definition.toml"),
        trust: root.join("trust.json"),
        state: journal,
        operator: fixture.operator.to_owned(),
    };
    let startup = Instant::now() + Duration::from_secs(180);
    write_private(&cli.trust, &json::to_vec(&trust)?)?;
    let section = toml::Table::from_iter([
        ("name".into(), toml::Value::String(DEPLOYMENT_ALIAS.into())),
        (
            "network".into(),
            toml::Value::String(fixture.parent_origin.into()),
        ),
        (
            "network_id".into(),
            toml::Value::String(owner.network_id.to_string()),
        ),
        (
            "owner_key".into(),
            toml::Value::String(
                fixture
                    .owner_key
                    .to_str()
                    .ok_or_else(|| eyre!("owner key path is not UTF-8"))?
                    .into(),
            ),
        ),
        ("account_alias".into(), toml::Value::String("admin".into())),
        ("lease_years".into(), toml::Value::Integer(1)),
        ("max_fee".into(), toml::Value::String("100".into())),
    ]);
    let definition = toml::Table::from_iter([("dataspace".into(), toml::Value::Table(section))]);
    write_private(&cli.definition, toml::to_string(&definition)?.as_bytes())?;
    let idle_before = drained(fixture.clients, startup).await?;
    let rent = Rent::before(&fixture.clients[0], DEPLOYMENT_ALIAS, owner.account.clone()).await?;
    let deadline = Instant::now() + FUNCTIONAL_FINALITY_TIMEOUT;
    let summary = cli.run("plan", deadline).await?;
    use iroha_primitives::numeric::Quantity;
    let genesis = iroha_genesis::decode_signed_genesis(fixture.genesis_wire)?;
    let payment = iroha_genesis::signed_genesis_root_fee_policy(&genesis)?.fee_asset_id;
    ensure!(
        text_field(&summary, "schema")? == "iroha.dataspace.plan.v1"
            && text_field(&summary, "operation_id")? == id
            && Path::new(text_field(&summary, "state_path")?) == operation
            && json::from_value::<iroha_data_model::NetworkId>(
                field(&summary, "network_id")?.clone()
            )? == owner.network_id
            && json::from_value::<AccountId>(field(&summary, "owner")?.clone())? == owner.account
            && text_field(&summary, "dataspace")? == DEPLOYMENT_ALIAS
            && text_field(&summary, "account_alias")? == format!("admin@{DEPLOYMENT_ALIAS}")
            && text_field(&summary, "visibility")? == "restricted"
            && field(&summary, "lane_id")?.as_u64() == Some(u64::from(expected_lane.as_u32()))
            && json::from_value::<iroha_data_model::asset::AssetDefinitionId>(
                field(&summary, "fee_asset")?.clone()
            )? == payment
            && json::from_value::<Quantity>(field(&summary, "exact_alias_rent")?.clone())?
                == Quantity::one()
            && json::from_value::<Quantity>(field(&summary, "max_fee")?.clone())?
                == Quantity::from(100_u32)
            && field(&summary, "deployment_complete")?.as_bool() == Some(false),
        "native plan changed the selected deployment, owner, network, lane, journal or costs"
    );
    let plan: Value = json::from_slice(&fs::read(operation.join("plan.json"))?)?;
    let manifest = field(&plan, "manifest")?;
    ensure!(
        text_field(&plan, "operation_id")? == id
            && field(manifest, "owner")? == field(&summary, "owner")?
            && field(manifest, "network_id")? == field(&summary, "network_id")?
            && field(field(manifest, "spending")?, "asset_definition_id")?
                == field(&summary, "fee_asset")?
            && field(field(manifest, "spending")?, "max_fee")? == field(&summary, "max_fee")?
            && field(manifest, "finality")? == &json::from_slice::<Value>(&json::to_vec(&trust)?)?,
        "retained deployment changed the selected trust, owner, network or budget"
    );
    let generated_manifest =
        assert_generated_lane_manifest(manifest, &trust, &authorities, expected_lane)?;
    let baseline: LaneLifecycleStatusV1 = json::from_value(field(&plan, "baseline")?.clone())?;
    ensure!(
        baseline.validate()? == expected_catalog
            && baseline.catalog_hash == LaneLifecycleParameterV1::catalog_hash(&expected_catalog),
        "native plan baseline differs from the independently generated four-peer catalog"
    );
    let transition: NexusCatalogTransitionV1 =
        json::from_value(field(&plan, "catalog_transition")?.clone())?;
    ensure!(
        transition.manifest_additions.as_slice() == std::slice::from_ref(&generated_manifest),
        "native plan changed the independently checked generated lane manifest"
    );
    ensure!(
        drained(fixture.clients, deadline).await? == idle_before,
        "planning submitted a transaction"
    );
    // A real catalog operation reaches the first mandatory pulse while the installed
    // session has no local provider. Only this deliberate observation deadline is resumed;
    // malformed proof, rejection, or any other native error remains a test failure.
    ensure!(
        idle_before
            .iter()
            .all(|(height, _, _)| *height == PULSE_PARENT),
        "missing-provider test must start at the certified parent of the first pulse"
    );
    let mut pending = cli.command("apply", 15_000)?;
    pending.stderr(iroha_fs::ProcessStdio::piped());
    let output = timeout_at(
        (Instant::now() + Duration::from_secs(30)).min(deadline),
        pending.output_async(),
    )
    .await??;
    write_private(&root.join("provider-unavailable.stdout"), &output.stdout)?;
    write_private(&root.join("provider-unavailable.stderr"), &output.stderr)?;
    ensure!(
        !output.status.success()
            && String::from_utf8_lossy(&output.stderr)
                .contains("dataspace deployment deadline elapsed during phase catalog observation"),
        "provider-unavailable catalog must fail only its bounded pending observation; see retained native stderr"
    );
    let before_recovery = cli.run("status", deadline).await?;
    ensure!(
        text_field(&before_recovery, "state")? == "pending",
        "missing provider cannot complete or reject useful catalog work"
    );
    let transactions = field(field(&before_recovery, "verification")?, "transactions")?
        .as_array()
        .ok_or_else(|| eyre!("pending catalog observation missing"))?;
    ensure!(
        transactions.len() == 1
            && text_field(&transactions[0], "phase")? == "catalog"
            && text_field(&transactions[0], "state")? == "pending",
        "exact catalog transaction must remain pending"
    );
    let statuses = try_join_all(
        fixture
            .clients
            .iter()
            .map(|client| validator_status_until(client, deadline)),
    )
    .await?;
    ensure!(
        statuses
            .iter()
            .zip(&idle_before)
            .all(
                |(status, (height, approved, rejected))| status.blocks == *height
                    && status.txs_approved == *approved
                    && status.txs_rejected == *rejected
            ),
        "missing threshold providers advanced the chain, emitted an empty block, or rejected valid work"
    );
    let retained_catalog = fs::read(operation.join("catalog.prepared.json"))?;
    let retained_dispatch = fs::read(operation.join("catalog.submitted.json"))?;
    let prepared: Value = json::from_slice(&retained_catalog)?;
    ensure!(
        field(&transactions[0], "transaction_hash")? == field(&prepared, "transaction_hash")?,
        "pending observation changed retained catalog identity"
    );
    let submitted: Value =
        json::from_slice(&fs::read(operation.join("catalog.submission-result.json"))?)?;
    ensure!(
        field(&submitted, "accepted")?.as_bool() == Some(true)
            && field(&submitted, "transaction_hash")? == field(&prepared, "transaction_hash")?,
        "missing-provider assertion requires successful native admission of this exact catalog transaction"
    );
    let peer_status = field(&transactions[0], "peer_status")?;
    ensure!(
        field(peer_status, "hash")? == field(&prepared, "transaction_hash")?
            && text_field(peer_status, "scope")? == "local"
            && matches!(
                text_field(field(peer_status, "status")?, "kind")?,
                "Queued" | "Approved"
            ),
        "missing-provider assertion requires the exact admitted transaction to remain locally pending"
    );
    // The authenticated HTTPS origin is the first validator's second listener.
    // Check the original signed hash again over its independently bound HTTP
    // route. A cached Queued status requires present local queue membership.
    let signed = SignedTransaction::decode_all_versioned(&unhex(text_field(
        &prepared,
        "signed_transaction_wire_hex",
    )?)?)?;
    ensure!(
        signed.time_to_live() == Some(OWNER_TRANSACTION_TTL),
        "original signed catalog lifetime {:?} differs from the configured {:?}",
        signed.time_to_live(),
        OWNER_TRANSACTION_TTL
    );
    let hash = signed.hash();
    let expected = hex(hash.as_ref());
    ensure!(
        text_field(&prepared, "transaction_hash")? == expected,
        "retained catalog changed the original transaction hash"
    );
    let ingress = fixture.clients[0].with_request_deadline(deadline.into_std());
    let local = ingress
        .fetch_transaction_status_response_local(hash)
        .await?
        .ok_or_else(|| eyre!("ingress lost the admitted catalog before activation"))?;
    ensure!(
        local.hash == expected
            && local.scope == "local"
            && (local.status.kind == "Queued"
                || (local.status.kind == "Approved" && statuses[0].queue_size == 1)),
        "missing exact pending catalog on the validator retained through activation"
    );
    let expiry = signed
        .creation_time()
        .checked_add(
            signed
                .time_to_live()
                .ok_or_else(|| eyre!("catalog has no finite lifetime"))?,
        )
        .ok_or_else(|| eyre!("catalog lifetime overflow"))?;
    let remaining =
        expiry.saturating_sub(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?);
    ensure!(
        !remaining.is_zero(),
        "catalog expired before provider activation"
    );
    eprintln!(
        "beacon activation: peer 0 retains exact pending catalog, signed lifetime remaining={}ms",
        remaining.as_millis()
    );
    // The separately bounded provider restart contains no CLI deployment
    // operation. Carry forward only the unused deployment budget, including
    // all repeats. The original signed transaction continues to age.
    let paused = Instant::now();
    let recovery = paused + PROVIDER_ACTIVATION;
    timeout_at(recovery, activate_providers(hash, recovery))
        .await
        .wrap_err("stock provider activation exceeded its fixed deadline")??;
    let deadline = resume_cli_deadline(deadline, paused, Instant::now())?;
    let report = cli
        .run("apply", deadline)
        .await
        .wrap_err("single bounded native apply failed")?;
    assert_completed(&report, &operation, &trust)?;
    ensure!(
        fs::read(operation.join("catalog.prepared.json"))? == retained_catalog
            && fs::read(operation.join("catalog.submitted.json"))? == retained_dispatch,
        "provider recovery replaced the exact signed catalog transaction or its durable dispatch claim"
    );
    let retained = retained_transactions(&operation, &owner, &plan)?;
    let idle_after = drained(fixture.clients, deadline).await?;
    for command in ["apply", "status", "apply", "status"] {
        let report = cli.run(command, deadline).await?;
        assert_completed(&report, &operation, &trust)?;
        ensure!(
            retained_transactions(&operation, &owner, &plan)? == retained,
            "repetition replaced or added a retained transaction/dispatch claim"
        );
        ensure!(
            drained(fixture.clients, deadline).await? == idle_after,
            "repetition changed committed or rejected transaction counters"
        );
    }
    let (read_at, read_by) = idle_observation_window(deadline, Instant::now())?;
    tokio::time::sleep_until(read_at).await;
    ensure!(
        drained(fixture.clients, read_by).await? == idle_after,
        "drained idle chain produced work without a transaction"
    );
    eprintln!(
        "clean client completed three paid deployment phases on all four peers; repeats and idle remained unchanged"
    );
    // Keep the original signed phases for comparison against each peer's
    // independently verified Kura prefix after both restarts.
    let phase = |name: &str| -> Result<SignedTransaction> {
        let prepared: Value = json::from_slice(&retained[&format!("{name}.prepared.json")])?;
        let wire = unhex(text_field(&prepared, "signed_transaction_wire_hex")?)?;
        Ok(SignedTransaction::decode_all_versioned(&wire)?)
    };
    let [catalog, bootstrap, aliases] = PHASES.map(phase);
    rent.completed(fixture.clients, [catalog?, bootstrap?, aliases?])
        .await
}

#[test]
fn signed_genesis_validator_mapping_preserves_runtime_accounts() {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        account::Account,
        asset::{AssetDefinitionId, AssetId},
        isi::Register,
        nexus::PublicLaneMonetaryPlanV1,
    };
    // This fixture tests instruction-to-authority projection without executing genesis.
    // Its transfer endpoints are authored independently of validator and peer identities.
    let definition = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("mapping", "universal").unwrap(),
        "stake".parse().unwrap(),
    );
    let custody = AccountId::new(
        KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    );
    let mut instructions = Vec::<InstructionBox>::new();
    let mut peers = BTreeSet::new();
    let mut expected = BTreeMap::new();
    for marker in 1_u8..=4 {
        let peer = PeerId::new(
            KeyPair::from_seed(vec![marker; 32], Algorithm::BlsNormal)
                .public_key()
                .clone(),
        );
        let account = AccountId::new(
            KeyPair::from_seed(vec![marker + 10; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_ne!(account, AccountId::new(peer.public_key().clone()));
        instructions.push(Register::account(Account::new(account.clone())).into());
        for lane in [LaneId::SINGLE, LaneId::new(3)] {
            instructions.push(
                RegisterPublicLaneValidator::new(
                    lane,
                    account.clone(),
                    peer.clone(),
                    account.clone(),
                    100_u32.into(),
                    Metadata::default(),
                    PublicLaneMonetaryPlanV1::genesis_registration(
                        AssetId::new(definition.clone(), account.clone()),
                        AssetId::new(definition.clone(), custody.clone()),
                        100_u32.into(),
                    ),
                )
                .into(),
            );
        }
        instructions.push(
            ActivatePublicLaneValidator {
                lane_id: LaneId::SINGLE,
                validator: account.clone(),
            }
            .into(),
        );
        peers.insert(peer.clone());
        expected.insert(peer, account);
    }
    assert_eq!(
        genesis_validator_authorities(instructions.iter(), &peers).unwrap(),
        expected
    );
    assert_generated_binding_controls(&expected);
    let registrations = instructions
        .iter()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
        })
        .collect::<Vec<_>>();
    assert_eq!(registrations.len(), 8);
    for registration in registrations {
        assert_ne!(registration.stake_account, custody);
        assert_eq!(
            registration.monetary_plan,
            PublicLaneMonetaryPlanV1::genesis_registration(
                AssetId::new(definition.clone(), registration.stake_account.clone()),
                AssetId::new(definition.clone(), custody.clone()),
                registration.initial_stake.clone(),
            )
        );
        assert!(registration.monetary_plan.has_canonical_shape());
    }
    // Consistent bindings on another public lane are valid; every failure below
    // changes one prerequisite while keeping the remaining native bindings.
    for omitted in [0, 1, 3] {
        let mut missing = instructions.clone();
        missing.remove(omitted);
        assert!(genesis_validator_authorities(missing.iter(), &peers).is_err());
    }
    let mut duplicate = instructions.clone();
    duplicate.push(instructions[1].clone());
    assert!(genesis_validator_authorities(duplicate.iter(), &peers).is_err());
    let mut conflict = instructions.clone();
    let binding = instructions[2]
        .as_any()
        .downcast_ref::<RegisterPublicLaneValidator>()
        .unwrap();
    let mut changed = binding.clone();
    changed.validator = AccountId::new(changed.peer_id.public_key().clone());
    conflict[2] = changed.into();
    assert!(genesis_validator_authorities(conflict.iter(), &peers).is_err());
}

fn assert_generated_binding_controls(authorities: &BTreeMap<PeerId, AccountId>) {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::nexus::NativeLaneValidatorBindingV1;
    let trust = Trust {
        parent_tls: ParentTls {
            origin: "https://127.0.0.1:8443/".into(),
            root_der_hex: String::new(),
        },
        chain: CHAIN.parse().unwrap(),
        account_chain_discriminant: 369,
        genesis_public_key: KeyPair::from_seed(vec![50; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
        genesis_signed_wire_hex: String::new(),
        peers: authorities
            .keys()
            .enumerate()
            .map(|(index, peer)| TrustPeer {
                torii_origin: format!("http://127.0.0.1:{}/", 8080 + index),
                peer_id: peer.clone(),
                node_fingerprint: Hash::new(peer.encode()),
                build_fingerprint: Hash::new(b"fixture build"),
                config_fingerprint: Hash::new(b"fixture config"),
            })
            .collect(),
    };
    assert_receipt_controls(&trust).unwrap();
    let descriptor = NativeLaneManifestV1 {
        lane: Some(DEPLOYMENT_ALIAS.into()),
        version: Some(NativeLaneManifestV1::VERSION),
        quorum: Some(3),
        validators: Some(
            trust
                .peers
                .iter()
                .map(|peer| NativeLaneValidatorBindingV1 {
                    validator: Some(
                        authorities[&peer.peer_id]
                            .to_i105_for_discriminant(369)
                            .unwrap(),
                    ),
                    peer_id: Some(peer.peer_id.to_string()),
                    torii_url: Some(peer.torii_origin.clone()),
                })
                .collect(),
        ),
        ..NativeLaneManifestV1::default()
    };
    let expected_lane = LaneId::new(8);
    let intent = |descriptor: &NativeLaneManifestV1, lane_id: LaneId| {
        let manifest = RuntimeLaneManifestV1 {
            lane_id,
            manifest: iroha_primitives::json::Json::try_new(descriptor).unwrap(),
        };
        let value = json::to_value(&manifest).unwrap();
        norito::json!({"lane_manifest": value})
    };
    assert_generated_lane_manifest(
        &intent(&descriptor, expected_lane),
        &trust,
        authorities,
        expected_lane,
    )
    .unwrap();
    assert!(
        assert_generated_lane_manifest(
            &intent(&descriptor, LaneId::new(6)),
            &trust,
            authorities,
            expected_lane,
        )
        .is_err()
    );
    for mutation in 0..6 {
        let mut changed = descriptor.clone();
        let bindings = changed.validators.as_mut().unwrap();
        match mutation {
            0 => bindings[0].validator = bindings[1].validator.clone(),
            1 => bindings[0].peer_id = bindings[1].peer_id.clone(),
            2 => bindings[0].torii_url = bindings[1].torii_url.clone(),
            3 => {
                bindings.pop();
            }
            4 => changed.quorum = Some(2),
            5 => changed.lane = Some("dpn".into()),
            _ => unreachable!(),
        }
        assert!(
            assert_generated_lane_manifest(
                &intent(&changed, expected_lane),
                &trust,
                authorities,
                expected_lane,
            )
            .is_err()
        );
    }
}

/// Check correlation only. The process test verifies the actual certified transactions.
fn assert_receipt_controls(trust: &Trust) -> Result<()> {
    let root = tempfile::tempdir()?;
    let operation = root.path();
    let plan = norito::json!({
        "operation_id": "example", "intent_sha256": "intent",
        "manifest": {"network_id": "network"}
    });
    fs::write(operation.join("plan.json"), json::to_vec(&plan)?)?;
    let mut transactions = Vec::new();
    for (index, phase) in PHASES.into_iter().enumerate() {
        let wire = phase.as_bytes();
        let hash = index.to_string();
        let prepared = norito::json!({
            "transaction_hash": hash, "signed_transaction_wire_hex": (hex(wire))
        });
        fs::write(
            operation.join(format!("{phase}.prepared.json")),
            json::to_vec(&prepared)?,
        )?;
        transactions.push(norito::json!({
            "phase": phase, "state": "applied_verification_pending", "transaction_hash": hash,
            "signed_transaction_wire_sha256": (hex(&iroha_crypto::sha256(wire)))
        }));
    }
    let peers = trust
        .peers
        .iter()
        .map(|peer| {
            norito::json!({
                "peer_id": (peer.peer_id), "transactions": transactions
            })
        })
        .collect::<Vec<_>>();
    for challenge in [[1_u8; 32], [2_u8; 32]] {
        let file = format!("completion-{}.json", hex(&challenge));
        let path = operation.join(&file);
        let completion = norito::json!({
            "operation_id": "example", "intent_sha256": "intent", "network_id": "network",
            "challenge": challenge, "peers": peers
        });
        let report = norito::json!({
            "state": "completed", "deployment_complete": true, "verification_error": null,
            "operation_id": "example", "completion_receipt": file,
            "verification": {
                "operation_id": "example", "intent_sha256": "intent", "network_id": "network",
                "transactions": transactions
            }
        });
        fs::write(&path, json::to_vec(&completion)?)?;
        assert_completed(&report, operation, trust)?;
        let mut changed = report.clone();
        *changed
            .pointer_mut("/verification/transactions/1/transaction_hash")
            .unwrap() = norito::json!("other");
        assert!(assert_completed(&changed, operation, trust).is_err());
        let mut changed = completion.clone();
        *changed.get_mut("challenge").unwrap() = norito::json!(([3_u8; 32]));
        fs::write(&path, json::to_vec(&changed)?)?;
        assert!(assert_completed(&report, operation, trust).is_err());
        for pointer in [
            "/network_id",
            "/operation_id",
            "/intent_sha256",
            "/peers/0/transactions/0/transaction_hash",
            "/peers/3/transactions/2/signed_transaction_wire_sha256",
        ] {
            let mut wrong = completion.clone();
            *wrong.pointer_mut(pointer).unwrap() = norito::json!("other");
            fs::write(&path, json::to_vec(&wrong)?)?;
            assert!(assert_completed(&report, operation, trust).is_err());
        }
    }
    Ok(())
}

#[test]
fn phase_failure_summary_excludes_signed_payloads() {
    let report = norito::json!({"verification": {"transactions": [{
        "phase": "catalog", "state": "failed", "transaction_hash": "public-hash",
        "instructions": ["do-not-log-instructions"], "signed_transaction_wire_hex": "do-not-log-wire",
        "committed": {"transaction": "do-not-log-committed"},
        "alias_plan": "do-not-log-aliases",
        "global_status": {"scope": "global", "resolved_from": "state", "status": {"kind": "Rejected", "block_height": 10, "extra": "do-not-log-extra"}},
        "peer_status": {"scope": "local", "resolved_from": "state", "status": {"kind": "Rejected", "block_height": 10}}
    }]}});
    let summary = public_phase_summary(Some(&report));
    assert_eq!(summary.len(), 1);
    assert_eq!(
        summary[0].get("phase").and_then(Value::as_str),
        Some("catalog")
    );
    assert_eq!(
        summary[0]
            .get("global_status")
            .and_then(|v| v.get("kind"))
            .and_then(Value::as_str),
        Some("Rejected")
    );
    assert_eq!(
        summary[0]
            .get("peer_status")
            .and_then(|v| v.get("block_height"))
            .and_then(Value::as_u64),
        Some(10)
    );
    assert!(
        !String::from_utf8(json::to_vec(&summary).unwrap())
            .unwrap()
            .contains("do-not-log")
    );
    assert!(public_phase_summary(None).is_empty());
}
