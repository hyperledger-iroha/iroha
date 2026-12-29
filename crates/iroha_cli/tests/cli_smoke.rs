//! Smoke tests that exercise the compiled `iroha` binary directly.
//!
//! These tests provide basic coverage that the CLI binary starts up,
//! renders help text, and reports the current version string. They help
//! catch regression where the clap command tree fails to build or the
//! binary cannot launch in automated environments.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use blake3::hash;
use iroha::{
    account_address::{
        encode_account_id_to_canonical_hex, encode_account_id_to_i105_for_discriminant,
    },
    data_model::isi::{
        InstructionBox, TransferBox,
        repo::RepoInstructionBox,
        settlement::{SettlementAtomicity, SettlementInstructionBox},
    },
};
use iroha_crypto::{Algorithm, Hash as CryptoHash, KeyPair, Sm2PrivateKey};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    isi::oracle::AggregateOracleFeed,
    metadata::Metadata,
    oracle::FeedId,
    soranet::incentives::{RelayBondLedgerEntryV1, RelayEpochMetricsV1, RelayRewardInstructionV1},
};
use iroha_primitives::numeric::{Quantity, XorQuantity};
use norito::{
    decode_from_bytes,
    derive::NoritoSerialize,
    json,
    json::{Map, Value},
    to_bytes,
};
use sorafs_orchestrator::treasury::{LedgerTransferRecord, TransferKind};
fn cli_binary() -> &'static str {
    env!("CARGO_BIN_EXE_iroha")
}

const ALICE_PUBLIC_KEY: &str =
    "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03";
const ALICE_PRIVATE_KEY: &str =
    "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53";
const BOB_PUBLIC_KEY: &str =
    "ed012004FF5B81046DDCCF19E2E451C45DFB6F53759D4EB30FA2EFA807284D1CC33016";
static ALICE_ACCOUNT_LITERAL: LazyLock<String> =
    LazyLock::new(|| account_literal_from_public_key(ALICE_PUBLIC_KEY));
static BOB_ACCOUNT_LITERAL: LazyLock<String> =
    LazyLock::new(|| account_literal_from_public_key(BOB_PUBLIC_KEY));
const SAMPLE_BUDGET_APPROVAL_ID: &str =
    "4f1a7b86d6c16245d9b5c0e9bd4732a6d01356f3172bbfa5ef5d9cde8790f221";

fn xor_asset_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("sora", "universal").unwrap(),
        "xor".parse().unwrap(),
    )
}

fn xor_quantity_from_value(value: &Value) -> XorQuantity {
    let raw = value.as_str().expect("XOR quantity must be a JSON string");
    let quantity = raw.parse::<XorQuantity>().expect("canonical XOR quantity");
    assert_eq!(
        quantity.to_string(),
        raw,
        "XOR quantity must use its canonical exact decimal spelling"
    );
    quantity
}

fn assert_quantity_xor(amount: &Quantity, expected: &str) {
    let expected = expected
        .parse::<XorQuantity>()
        .expect("expected canonical XOR quantity")
        .into_quantity();
    assert_eq!(
        amount, &expected,
        "XOR quantity mismatch for amount {amount}"
    );
}

fn sample_reward_config_json() -> Value {
    let bond_asset_id = xor_asset_id().to_string();
    norito::json!({
        "policy": {
            "minimum_exit_bond": "1000",
            "bond_asset_id": bond_asset_id,
            "uptime_floor_per_mille": 900,
            "slash_penalty_basis_points": 250,
            "activation_grace_epochs": 0
        },
        "base_reward": "100",
        "uptime_weight_per_mille": 500,
        "bandwidth_weight_per_mille": 500,
        "compliance_penalty_basis_points": 0,
        "bandwidth_target_bytes": 1_000,
        "budget_approval_id": SAMPLE_BUDGET_APPROVAL_ID,
        "metrics_log_path": null
    })
}

fn fixture_key_pair_from_seed(seed: Vec<u8>) -> KeyPair {
    KeyPair::try_from_seed(seed, Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
}

fn fixture_key_pair(seed: u8) -> KeyPair {
    fixture_key_pair_from_seed(vec![seed; 32])
}

fn account_id(name: &str) -> AccountId {
    let digest = hash(name.as_bytes());
    let mut seed = digest.as_bytes().to_vec();
    seed.resize(32, 0);
    let key_pair = fixture_key_pair_from_seed(seed);
    AccountId::new(key_pair.public_key().clone())
}

fn account_literal_from_public_key(public_key: &str) -> String {
    let public_key = public_key.parse().expect("public key");
    AccountId::new(public_key).to_string()
}

fn alice_account_literal() -> &'static str {
    ALICE_ACCOUNT_LITERAL.as_str()
}

fn bob_account_literal() -> &'static str {
    BOB_ACCOUNT_LITERAL.as_str()
}

fn account_literal(account: &AccountId) -> String {
    account.to_string()
}

fn account_literal_for(name: &str) -> String {
    let account = account_id(name);
    account_literal(&account)
}

fn parse_account_literal(literal: &str) -> AccountId {
    AccountId::parse_encoded(literal)
        .expect("account literal should parse as encoded account id")
        .into_account_id()
}

fn account_id_for_domain(_label: &str, seed: u8) -> AccountId {
    let key_pair = fixture_key_pair(seed);
    AccountId::new(key_pair.public_key().clone())
}

fn account_i105(account: &AccountId) -> String {
    encode_account_id_to_i105_for_discriminant(account, 753).expect("i105 account literal")
}

fn address_audit_output(
    name: &str,
    contents: &str,
    text_output: bool,
    extra_args: &[&str],
) -> (torii_mock_support::TempDir, Output) {
    let temp_dir = torii_mock_support::TempDir::new(name).expect("temp dir");
    let input_path = temp_dir.path().join("addresses.txt");
    fs::write(&input_path, contents).expect("write addresses");
    let mut cmd = command();
    cmd.current_dir(workspace_root())
        .arg("--config")
        .arg("defaults/client.toml");
    if text_output {
        cmd.args(["--output-format", "text"]);
    }
    let output = cmd
        .args(["tools", "address", "audit", "--input"])
        .arg(&input_path)
        .args(["--network-prefix", "753"])
        .args(extra_args)
        .output()
        .expect("run address audit");
    (temp_dir, output)
}

fn address_convert_output(input: &str, workspace_defaults: bool, extra_args: &[&str]) -> Output {
    let mut cmd = command();
    if workspace_defaults {
        cmd.current_dir(workspace_root())
            .args(["--config", "defaults/client.toml"]);
    }
    cmd.args(["tools", "address", "convert", input])
        .args(extra_args)
        .output()
        .expect("run address convert")
}

#[test]
fn fixture_key_pair_uses_checked_seed_derivation() {
    assert_eq!(fixture_key_pair(0x11).algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("workspace root")
}

fn sample_metrics() -> RelayEpochMetricsV1 {
    RelayEpochMetricsV1 {
        relay_id: [0x11; 32],
        epoch: 7,
        uptime_seconds: 3_600,
        scheduled_uptime_seconds: 3_600,
        verified_bandwidth_bytes: 1_000,
        compliance: iroha_data_model::soranet::incentives::RelayComplianceStatusV1::Clean,
        reward_score: 0,
        confidence_floor_per_mille: 1_000,
        measurement_ids: Vec::new(),
        metadata: Metadata::default(),
    }
}

fn sample_bond_entry() -> RelayBondLedgerEntryV1 {
    RelayBondLedgerEntryV1 {
        relay_id: [0x11; 32],
        bonded_amount: Quantity::from(2_000_u32),
        bond_asset_id: xor_asset_id(),
        bonded_since_unix: 1,
        exit_capable: true,
    }
}

#[derive(Debug, NoritoSerialize)]
struct TestLedgerExport {
    version: u16,
    transfers: Vec<LedgerTransferRecord>,
}

fn encode_ledger_export(export: &TestLedgerExport) -> Vec<u8> {
    const SCHEMA_OFFSET: usize = 4 + 1 + 1;
    const SCHEMA_LEN: usize = 16;
    let mut bytes = to_bytes(export).expect("encode ledger export");
    let schema = norito::core::schema_hash_for_name("iroha::commands::sorafs::LedgerExportFile");
    bytes[SCHEMA_OFFSET..SCHEMA_OFFSET + SCHEMA_LEN].copy_from_slice(&schema);
    bytes
}

fn payout_transfer(
    instruction: &RelayRewardInstructionV1,
    treasury: &AccountId,
) -> LedgerTransferRecord {
    LedgerTransferRecord {
        relay_id: instruction.relay_id,
        epoch: instruction.epoch,
        kind: TransferKind::Payout,
        dispute_id: None,
        amount: instruction.payout_amount.clone(),
        source_asset: AssetId::new(instruction.payout_asset_id.clone(), treasury.clone()),
        destination: instruction.beneficiary.clone(),
    }
}

fn single_instruction(output: &Output) -> InstructionBox {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut instructions: Vec<InstructionBox> =
        norito::json::from_str(stdout.trim()).expect("instruction output JSON");
    assert_eq!(instructions.len(), 1, "expected a single instruction");
    instructions.pop().expect("single instruction")
}

fn assert_single_wire_id(value: &Value, expected: &str) {
    let instructions = value
        .get("tx_instructions")
        .and_then(Value::as_array)
        .expect("tx_instructions array");
    assert_eq!(instructions.len(), 1);
    assert_eq!(
        instructions[0].get("wire_id").and_then(Value::as_str),
        Some(expected)
    );
}

fn single_vote_entry(value: &Value) -> &Map {
    let instructions = value
        .get("tx_instructions")
        .and_then(Value::as_array)
        .expect("instructions array");
    assert_eq!(
        instructions.len(),
        1,
        "expected single instruction skeleton"
    );
    instructions[0]
        .as_object()
        .expect("instruction should be an object")
}

fn assert_vote_entry_identity(entry: &Map, owner: &str, direction: &str) {
    assert_eq!(entry.get("owner").and_then(Value::as_str), Some(owner));
    assert_eq!(
        entry.get("direction").and_then(Value::as_str),
        Some(direction)
    );
    assert!(
        entry.contains_key("payload_fingerprint_hex"),
        "payload fingerprint annotation missing"
    );
}

fn assert_vote_entry_payload(entry: &Map, wire_id: &str, fingerprint: &str) {
    assert_eq!(entry.get("wire_id").and_then(Value::as_str), Some(wire_id));
    assert_eq!(
        entry.get("payload_fingerprint_hex").and_then(Value::as_str),
        Some(fingerprint)
    );
}

fn repo_instruction(instruction: &InstructionBox) -> &RepoInstructionBox {
    instruction
        .as_any()
        .downcast_ref::<RepoInstructionBox>()
        .expect("repo instruction payload")
}

fn transfer_parts(instruction: &InstructionBox) -> (&AssetId, &Quantity, &AccountId) {
    let transfer_box = instruction
        .as_any()
        .downcast_ref::<TransferBox>()
        .expect("transfer instruction payload");
    match transfer_box {
        TransferBox::Asset(inner) => (&inner.source, &inner.object, &inner.destination),
        _ => panic!("expected asset transfer"),
    }
}

fn write_reward_config_file(dir: &torii_mock_support::TempDir) -> std::path::PathBuf {
    let config_path = dir.path().join("reward_config.json");
    let bytes = norito::json::to_vec(&sample_reward_config_json()).expect("encode config");
    fs::write(&config_path, bytes).expect("write config");
    config_path
}

fn init_incentives_service(dir: &torii_mock_support::TempDir) -> (PathBuf, AccountId) {
    let state_path = state_path(dir, "payout_state.json");
    let config_path = write_reward_config_file(dir);
    let treasury = account_id("treasury");
    let treasury_literal = account_literal(&treasury);
    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "init",
            "--state",
            state_path.to_str().expect("utf-8 state path"),
            "--config",
            config_path.to_str().expect("utf-8 config path"),
            "--treasury-account",
            treasury_literal.as_str(),
        ])
        .output()
        .expect("execute incentives service init");
    assert_command_success(&output, "incentives service init");
    (state_path, treasury)
}

fn reserve_quote_file(name: &str) -> (torii_mock_support::TempDir, PathBuf) {
    let temp_dir = torii_mock_support::TempDir::new(name).expect("temp dir");
    let quote_path = temp_dir.path().join("reserve_quote.json");
    let quote_status = command()
        .args([
            "app",
            "sorafs",
            "reserve",
            "quote",
            "--storage-class",
            "hot",
            "--tier",
            "tier-a",
            "--duration",
            "monthly",
            "--gib",
            "10",
            "--quote-out",
            quote_path.to_str().expect("utf8 path"),
        ])
        .status()
        .expect("execute sorafs reserve quote");
    assert!(quote_status.success(), "reserve quote command failed");
    (temp_dir, quote_path)
}

fn reconcile_incentives(state_path: &Path, ledger_export_path: &Path, pretty: bool) -> Output {
    let mut cmd = command();
    cmd.args([
        "app",
        "sorafs",
        "incentives",
        "service",
        "reconcile",
        "--state",
        state_path.to_str().expect("utf8 state path"),
        "--ledger-export",
        ledger_export_path
            .to_str()
            .expect("utf8 ledger export path"),
    ]);
    if pretty {
        cmd.arg("--pretty");
    }
    cmd.output().expect("execute incentives reconcile")
}

#[test]
fn incentives_init_fails_without_budget_id() {
    let temp_dir = torii_mock_support::TempDir::new("incentives_missing_budget").expect("temp dir");
    let mut config = sample_reward_config_json();
    if let Some(object) = config.as_object_mut() {
        object.insert("budget_approval_id".to_string(), Value::Null);
    }
    let config_path = temp_dir.path().join("reward_config_missing.json");
    let bytes = norito::json::to_vec(&config).expect("encode config");
    fs::write(&config_path, bytes).expect("write config");
    let state_path = state_path(&temp_dir, "payout_state.json");

    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "init",
            "--state",
            state_path.to_str().unwrap(),
            "--config",
            config_path.to_str().unwrap(),
            "--treasury-account",
            alice_account_literal(),
        ])
        .output()
        .expect("execute incentives service init");
    assert_command_failure(&output, "init without budget_approval_id");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("budget_approval_id"),
        "stderr should mention missing budget_approval_id, got: {stderr}"
    );
}

fn write_metrics_file(
    dir: &torii_mock_support::TempDir,
    metrics: &RelayEpochMetricsV1,
) -> std::path::PathBuf {
    let file_name = format!("metrics-epoch-{}.to", metrics.epoch);
    let path = dir.path().join(file_name);
    let bytes = to_bytes(metrics).expect("encode metrics");
    fs::write(&path, bytes).expect("write metrics");
    path
}

fn write_bond_file(
    dir: &torii_mock_support::TempDir,
    bond: &RelayBondLedgerEntryV1,
) -> std::path::PathBuf {
    let path = dir.path().join("bond.to");
    let bytes = to_bytes(bond).expect("encode bond");
    fs::write(&path, bytes).expect("write bond");
    path
}

fn write_metrics_snapshot(dir: &Path, metrics: &RelayEpochMetricsV1, suffix: &str) -> PathBuf {
    let relay_hex = hex::encode(metrics.relay_id);
    let file_name = format!("relay-{}-epoch-{}-{}.to", relay_hex, metrics.epoch, suffix);
    let path = dir.join(file_name);
    let bytes = to_bytes(metrics).expect("encode metrics snapshot");
    fs::write(&path, bytes).expect("write metrics snapshot");
    path
}

fn proposal_id_hex(contract_address: &str, code: &[u8; 32], abi: &[u8; 32]) -> String {
    use iroha_crypto::blake2::{Blake2b512, digest::Digest as _};

    let contract_address_len =
        u32::try_from(contract_address.len()).expect("contract address length fits into u32");
    let mut input = Vec::with_capacity(
        b"iroha:gov:proposal:v1|".len()
            + std::mem::size_of::<u32>()
            + contract_address.len()
            + code.len()
            + abi.len(),
    );
    input.extend_from_slice(b"iroha:gov:proposal:v1|");
    input.extend_from_slice(&contract_address_len.to_le_bytes());
    input.extend_from_slice(contract_address.as_bytes());
    input.extend_from_slice(code);
    input.extend_from_slice(abi);
    let digest = Blake2b512::digest(&input);
    hex::encode(&digest[..32])
}

fn write_daemon_config(
    dir: &torii_mock_support::TempDir,
    relay_hex: &str,
    beneficiary: &str,
    bond_path: &Path,
) -> PathBuf {
    let config_path = dir.path().join("daemon_config.json");
    let mut relay_entry = Map::new();
    relay_entry.insert("relay_id".to_string(), Value::String(relay_hex.to_string()));
    relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(beneficiary.to_string()),
    );
    relay_entry.insert(
        "bond_path".to_string(),
        Value::String(bond_path.to_string_lossy().into_owned()),
    );
    let mut root = Map::new();
    root.insert(
        "relays".to_string(),
        Value::Array(vec![Value::Object(relay_entry)]),
    );
    let config_json = Value::Object(root);
    let bytes = norito::json::to_vec(&config_json).expect("encode daemon config");
    fs::write(&config_path, bytes).expect("write daemon config");
    config_path
}

fn state_path(dir: &torii_mock_support::TempDir, name: &str) -> std::path::PathBuf {
    dir.path().join(name)
}

fn read_state(path: &std::path::Path) -> Value {
    let bytes = fs::read(path).expect("read incentives state");
    norito::json::from_slice(&bytes).expect("decode incentives state")
}

fn settlement_instruction(instruction: &InstructionBox) -> &SettlementInstructionBox {
    instruction
        .as_any()
        .downcast_ref::<SettlementInstructionBox>()
        .expect("settlement instruction payload")
}

fn settlement_dvp_output(
    config_path: &Path,
    order: Option<&str>,
    delivery_instrument_id: Option<&str>,
    atomicity: &str,
    iso_xml_out: Option<&Path>,
) -> Output {
    let mut cmd = configured_command(config_path);
    cmd.arg("--output").args([
        "app",
        "settlement",
        "dvp",
        "--settlement-id",
        "trade_dvp",
        "--delivery-asset",
        "4fEiy2n5VMFVfi6BzDJge519zAzg",
        "--delivery-quantity",
        "10",
        "--delivery-from",
        alice_account_literal(),
        "--delivery-to",
        bob_account_literal(),
        "--payment-asset",
        "7EAD8EFYUx1aVKZPUU1fyKvr8dF1",
        "--payment-quantity",
        "1000",
        "--payment-from",
        bob_account_literal(),
        "--payment-to",
        alice_account_literal(),
    ]);
    if let Some(order) = order {
        cmd.args(["--order", order]);
    }
    if let Some(delivery_instrument_id) = delivery_instrument_id {
        cmd.args(["--delivery-instrument-id", delivery_instrument_id]);
    }
    cmd.args(["--atomicity", atomicity]);
    if let Some(path) = iso_xml_out {
        cmd.args(["--iso-xml-out", path.to_str().expect("utf8 path")]);
    }
    cmd.output().expect("execute iroha settlement dvp")
}

const CLI_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const CLI_COMMAND_POLL_INTERVAL: Duration = Duration::from_millis(10);

struct TestCommand {
    inner: Command,
    timeout: Duration,
}

impl TestCommand {
    fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            inner: Command::new(program),
            timeout: CLI_COMMAND_TIMEOUT,
        }
    }

    fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.inner.arg(arg);
        self
    }

    fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.inner.args(args);
        self
    }

    fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.inner.current_dir(dir);
        self
    }

    fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env(key, value);
        self
    }

    fn output(&mut self) -> io::Result<Output> {
        self.inner
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = self.inner.spawn()?;
        let stdout = child.stdout.take().map(read_pipe);
        let stderr = child.stderr.take().map(read_pipe);
        let Some(status) = wait_for_exit(&mut child, self.timeout)? else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = join_pipe(stdout);
            let _ = join_pipe(stderr);
            return Err(command_timeout_error(&self.inner, self.timeout));
        };

        Ok(Output {
            status,
            stdout: join_pipe(stdout),
            stderr: join_pipe(stderr),
        })
    }

    fn status(&mut self) -> io::Result<ExitStatus> {
        self.inner.stdin(Stdio::null());
        let mut child = self.inner.spawn()?;
        let Some(status) = wait_for_exit(&mut child, self.timeout)? else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(command_timeout_error(&self.inner, self.timeout));
        };
        Ok(status)
    }
}

fn read_pipe<R>(mut pipe: R) -> thread::JoinHandle<Vec<u8>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

fn join_pipe(handle: Option<thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

fn wait_for_exit(
    child: &mut std::process::Child,
    timeout: Duration,
) -> io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            return Ok(None);
        }
        thread::sleep(CLI_COMMAND_POLL_INTERVAL.min(timeout - elapsed));
    }
}

fn command_timeout_error(command: &Command, timeout: Duration) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("command {command:?} timed out after {timeout:?}"),
    )
}

fn command() -> TestCommand {
    let mut cmd = TestCommand::new(cli_binary());
    // Disable ANSI color codes so the assertions can match plain text.
    cmd.env("NO_COLOR", "1");
    cmd.env("CLICOLOR", "0");
    cmd
}

fn spawn_torii_mock(test_name: &str) -> Option<torii_mock_support::ToriiMockProcess> {
    use torii_mock_support::SpawnError;

    match torii_mock_support::ToriiMockProcess::spawn() {
        Ok(mock) => Some(mock),
        Err(SpawnError::PythonUnavailable | SpawnError::PermissionDenied) => {
            eprintln!("skipping {test_name}: mock server unavailable");
            None
        }
        Err(err) => panic!("failed to start Torii mock: {err}"),
    }
}

fn client_config(name: &str, torii_url: &str) -> (torii_mock_support::TempDir, PathBuf) {
    let temp_dir = torii_mock_support::TempDir::new(name).expect("temp dir");
    let config_path = temp_dir.path().join("client.toml");
    torii_mock_support::write_client_config(&config_path, torii_url).expect("write config");
    (temp_dir, config_path)
}

fn configured_command(config_path: &Path) -> TestCommand {
    let mut cmd = command();
    cmd.arg("--config").arg(config_path);
    cmd
}

#[track_caller]
fn assert_command_success(output: &Output, context: &str) {
    assert!(
        output.status.success(),
        "{context} failed with status {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[track_caller]
fn assert_command_failure(output: &Output, context: &str) {
    assert!(
        !output.status.success(),
        "{context} unexpectedly succeeded: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[track_caller]
fn assert_domain_suffix_rejected(output: &Output, context: &str, alternate_error: &str) {
    assert_command_failure(output, context);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("must not include '@domain'") || stderr.contains(alternate_error),
        "unexpected stderr: {stderr}"
    );
}

fn json_object_ids(output: &Output) -> Vec<String> {
    let value: Value = json::from_slice(&output.stdout).expect("list JSON");
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

fn successful_json(output: Output, context: &str) -> Value {
    assert_command_success(&output, context);
    json::from_slice(&output.stdout).unwrap_or_else(|err| panic!("parse {context} JSON: {err}"))
}

fn vote_command(config_path: &Path, output_format: Option<&str>) -> TestCommand {
    let mut cmd = configured_command(config_path);
    if let Some(output_format) = output_format {
        cmd.arg("--output-format").arg(output_format);
    }
    cmd
}

fn plain_vote_output(config_path: &Path, owner: &str, output_format: Option<&str>) -> Output {
    let mut cmd = vote_command(config_path, output_format);
    cmd.args([
        "app",
        "gov",
        "vote",
        "--referendum-id",
        "ref-plain",
        "--mode",
        "plain",
        "--owner",
        owner,
        "--amount",
        "500",
        "--duration-blocks",
        "128",
        "--direction",
        "Aye",
    ])
    .output()
    .expect("execute iroha app gov vote plain")
}

fn plain_vote_json(config_path: &Path, owner: &str) -> Value {
    let value = successful_json(
        plain_vote_output(config_path, owner, None),
        "gov vote plain",
    );
    assert_eq!(value.get("ok").and_then(Value::as_bool), Some(true));
    value
}

fn zk_vote_output(
    config_path: &Path,
    proof_b64: &str,
    owner: &str,
    amount: &str,
    duration_blocks: &str,
    direction: &str,
    nullifier: &str,
    output_format: Option<&str>,
) -> Output {
    let mut cmd = vote_command(config_path, output_format);
    cmd.args([
        "app",
        "gov",
        "vote",
        "--referendum-id",
        "ref-zk",
        "--mode",
        "zk",
        "--proof-b64",
        proof_b64,
        "--owner",
        owner,
        "--amount",
        amount,
        "--duration-blocks",
        duration_blocks,
        "--direction",
        direction,
        "--nullifier",
        nullifier,
    ])
    .output()
    .expect("execute iroha app gov vote zk")
}

fn configure_plain_vote(mock: &torii_mock_support::ToriiMockProcess, owner: &AccountId) -> Vec<u8> {
    use iroha::data_model::isi::governance::CastPlainBallot;

    let instruction = InstructionBox::from(CastPlainBallot {
        referendum_id: "ref-plain".to_owned(),
        owner: owner.clone(),
        amount: 500_u64.into(),
        duration_blocks: 128,
        direction: 0,
    });
    let payload_bytes = norito::to_bytes(&instruction).expect("encode ballot");
    let payload_hex = hex::encode(&payload_bytes);
    let config = norito::json!({
        "referenda": [{
            "id": "ref-plain",
            "referendum": {
                "id": "ref-plain",
                "mode": "Plain",
                "status": "Open"
            },
            "ballot_plain_response": {
                "ok": true,
                "accepted": true,
                "reason": "",
                "tx_instructions": [{
                    "wire_id": "CastPlainBallot",
                    "payload_hex": payload_hex,
                }]
            }
        }]
    });
    torii_mock_support::configure_governance(mock.base_url(), &config)
        .expect("configure governance responses in mock");
    payload_bytes
}

fn configure_zk_vote(
    mock: &torii_mock_support::ToriiMockProcess,
    owner: &str,
    amount: &str,
    duration_blocks: u64,
    direction: &str,
    nullifier: &str,
    proof_b64: &str,
    accepted: bool,
    reason: &str,
) -> Vec<u8> {
    use iroha::data_model::isi::governance::CastZkBallot;

    let hint_payload = norito::json!({
        "owner": owner,
        "amount": amount,
        "duration_blocks": duration_blocks,
        "direction": direction,
        "nullifier": nullifier,
    });
    let public_inputs_json =
        String::from_utf8(norito::json::to_vec(&hint_payload).expect("serialize hints to JSON"))
            .expect("hints JSON is utf8");
    let instruction = InstructionBox::from(CastZkBallot {
        election_id: "ref-zk".to_owned(),
        proof_b64: proof_b64.to_owned(),
        public_inputs_json,
    });
    let payload_bytes = norito::to_bytes(&instruction).expect("encode zk ballot");
    let payload_hex = hex::encode(&payload_bytes);
    let config = norito::json!({
        "referenda": [{
            "id": "ref-zk",
            "referendum": {
                "id": "ref-zk",
                "mode": "Zk",
                "status": "Open"
            },
            "ballot_zk_response": {
                "ok": true,
                "accepted": accepted,
                "reason": reason,
                "tx_instructions": [{
                    "wire_id": "CastZkBallot",
                    "payload_hex": payload_hex,
                }]
            }
        }]
    });
    torii_mock_support::configure_governance(mock.base_url(), &config)
        .expect("configure governance responses in mock");
    payload_bytes
}

#[test]
fn soracles_aggregate_output_emits_instruction_payload() {
    let (_temp_dir, config_path) = client_config("soracles_aggregate", "http://localhost");

    let request_hash = CryptoHash::new(b"soracles-cli-smoke-request");
    let evidence_hash = CryptoHash::new(b"soracles-cli-smoke-evidence");
    let output = configured_command(&config_path)
        .arg("--output")
        .args([
            "app",
            "soracles",
            "tx",
            "aggregate",
            "--feed-id",
            "cli_smoke_feed",
            "--slot",
            "42",
            "--request-hash",
            &request_hash.to_string(),
            "--evidence-hash",
            &evidence_hash.to_string(),
        ])
        .output()
        .expect("execute soracles aggregate output command");
    assert_command_success(&output, "soracles aggregate --output");

    let instruction = single_instruction(&output);
    let aggregate = instruction
        .as_any()
        .downcast_ref::<AggregateOracleFeed>()
        .expect("aggregate oracle instruction payload");
    let expected_feed: FeedId = "cli_smoke_feed".parse().expect("feed id");
    assert_eq!(aggregate.feed_id, expected_feed);
    assert_eq!(aggregate.slot, 42);
    assert_eq!(aggregate.request_hash, request_hash);
    assert_eq!(aggregate.evidence_hashes, vec![evidence_hash]);
}

#[test]
fn help_displays_top_level_usage() {
    let output = command()
        .arg("--help")
        .output()
        .expect("failed to execute iroha --help");

    assert_command_success(&output, "iroha --help");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("USAGE") || stdout.contains("Usage"),
        "help output did not contain a usage section: {stdout}"
    );
    assert!(
        stdout.contains("iroha [OPTIONS] <COMMAND>"),
        "unexpected help synopsis: {stdout}"
    );
}

#[test]
fn version_matches_package_metadata() {
    let output = command()
        .arg("--version")
        .output()
        .expect("failed to execute iroha --version");

    assert_command_success(&output, "iroha --version");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let expected_version = env!("CARGO_PKG_VERSION");
    assert!(
        stdout.contains(expected_version),
        "version output `{stdout}` did not contain crate version {expected_version}"
    );
}

#[test]
fn sorafs_reserve_quote_outputs_breakdown() {
    let output = command()
        .args([
            "app",
            "sorafs",
            "reserve",
            "quote",
            "--storage-class",
            "hot",
            "--tier",
            "tier-a",
            "--duration",
            "monthly",
            "--gib",
            "10",
            "--reserve-balance",
            "1.5",
        ])
        .output()
        .expect("failed to execute sorafs reserve quote");
    assert_command_success(&output, "reserve quote");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value =
        norito::json::from_str(stdout.trim()).expect("reserve quote should return JSON");
    let inputs = value
        .get("inputs")
        .and_then(Value::as_object)
        .expect("inputs object");
    assert_eq!(inputs.get("tier").and_then(Value::as_str), Some("tier-a"));
    let quote = value
        .get("quote")
        .and_then(Value::as_object)
        .expect("quote object");
    let rent_raw = quote.get("monthly_rent").expect("monthly_rent present");
    assert_eq!(
        xor_quantity_from_value(rent_raw),
        "120".parse::<XorQuantity>().expect("canonical quantity")
    );
}

#[test]
fn sorafs_reserve_ledger_emits_instructions() {
    let (_temp_dir, quote_path) = reserve_quote_file("sorafs_reserve_ledger");
    let quote_arg = quote_path.to_str().expect("utf8 path");

    let reserve_account = account_id("reserve-sorafs");
    let reserve_account_label = account_literal(&reserve_account);
    let asset_definition_arg = xor_asset_id().to_string();

    let provider_account = parse_account_literal(alice_account_literal());
    let treasury_account = parse_account_literal(bob_account_literal());

    let output = command()
        .args([
            "app",
            "sorafs",
            "reserve",
            "ledger",
            "--quote",
            quote_arg,
            "--provider-account",
            alice_account_literal(),
            "--treasury-account",
            bob_account_literal(),
            "--reserve-account",
            &reserve_account_label,
            "--asset-definition",
            &asset_definition_arg,
        ])
        .output()
        .expect("execute sorafs reserve ledger");
    assert_command_success(&output, "reserve ledger");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let plan: Value =
        norito::json::from_str(stdout.trim()).expect("reserve ledger output should be JSON");
    let rent_due = plan
        .get("rent_due")
        .map(xor_quantity_from_value)
        .expect("rent due present");
    assert_eq!(
        rent_due,
        "120".parse::<XorQuantity>().expect("canonical quantity")
    );
    let reserve_shortfall = plan
        .get("reserve_shortfall")
        .map(xor_quantity_from_value)
        .expect("reserve shortfall present");
    assert_eq!(
        reserve_shortfall,
        "240".parse::<XorQuantity>().expect("canonical quantity")
    );
    assert!(
        plan.get("rent_due_micro_xor").is_none()
            && plan.get("reserve_shortfall_micro_xor").is_none(),
        "retired implicit-unit aliases must not be emitted"
    );
    let instructions_value = plan
        .get("instructions")
        .and_then(Value::as_array)
        .expect("instructions array");
    assert_eq!(instructions_value.len(), 2, "two transfers expected");
    let instruction_bytes =
        norito::json::to_vec(instructions_value).expect("serialize instructions array");
    let instructions: Vec<InstructionBox> =
        norito::json::from_slice(&instruction_bytes).expect("decode instruction array");
    assert_eq!(instructions.len(), 2);
    let (rent_source, rent_amount_numeric, rent_destination) = transfer_parts(&instructions[0]);
    assert_eq!(
        rent_source,
        &AssetId::new(xor_asset_id(), provider_account.clone())
    );
    assert_eq!(rent_destination, &treasury_account);
    assert_quantity_xor(rent_amount_numeric, "120");

    let (reserve_source, reserve_amount_numeric, reserve_destination) =
        transfer_parts(&instructions[1]);
    assert_eq!(
        reserve_source,
        &AssetId::new(xor_asset_id(), provider_account.clone())
    );
    assert_eq!(reserve_destination, &reserve_account);
    assert_quantity_xor(reserve_amount_numeric, "240");
}

#[test]
fn sorafs_reserve_lifecycle_projects_credit_draw() {
    let (_temp_dir, quote_path) = reserve_quote_file("sorafs_reserve_lifecycle");
    let quote_arg = quote_path.to_str().expect("utf8 path");

    let output = command()
        .args([
            "app",
            "sorafs",
            "reserve",
            "lifecycle",
            "--quote",
            quote_arg,
            "--days-past-due",
            "3",
        ])
        .output()
        .expect("execute sorafs reserve lifecycle");
    assert_command_success(&output, "reserve lifecycle");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lifecycle: Value =
        norito::json::from_str(stdout.trim()).expect("reserve lifecycle output should be JSON");
    assert_eq!(
        lifecycle.get("stage").and_then(Value::as_str),
        Some("grace")
    );
    assert_eq!(
        lifecycle
            .get("credit_draw")
            .map(xor_quantity_from_value)
            .expect("credit draw present"),
        "120".parse::<XorQuantity>().expect("canonical quantity")
    );
    assert_eq!(
        lifecycle
            .get("credit_shortfall")
            .map(xor_quantity_from_value)
            .expect("credit shortfall present"),
        XorQuantity::zero()
    );
    assert!(
        lifecycle.get("credit_draw_micro_xor").is_none()
            && lifecycle.get("credit_shortfall_micro_xor").is_none(),
        "retired implicit-unit aliases must not be emitted"
    );
    assert_eq!(
        lifecycle.get("disable_adverts").and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn sorafs_reserve_help_lists_local_projection_commands() {
    let output = command()
        .args(["app", "sorafs", "reserve", "--help"])
        .output()
        .expect("execute sorafs reserve help");
    assert_command_success(&output, "reserve help");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in ["quote", "ledger", "lifecycle"] {
        assert!(
            stdout.contains(expected),
            "reserve help did not include `{expected}`:\n{stdout}"
        );
    }
}

#[test]
fn gov_protected_set_produces_instruction_skeleton() {
    let (_temp_dir, config_path) = client_config("gov_protected_set", "http://localhost");

    let output = configured_command(&config_path)
        .args(["app", "gov", "protected", "set", "--namespaces", "apps"])
        .output()
        .expect("failed to execute iroha app gov protected set");
    assert_command_success(&output, "protected set");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: norito::json::Value =
        norito::json::from_str(stdout.trim()).expect("parse protected set output");
    let instructions = value
        .get("tx_instructions")
        .and_then(|v| v.as_array())
        .expect("tx_instructions array");
    assert_eq!(
        instructions.len(),
        1,
        "expected single instruction skeleton"
    );
    let entry = &instructions[0];
    assert!(entry.get("wire_id").is_some(), "wire_id missing");
    assert!(entry.get("payload_hex").is_some(), "payload_hex missing");
}

#[test]
fn gov_deploy_meta_outputs_metadata_stub() {
    let (_temp_dir, config_path) = client_config("gov_deploy_meta", "http://localhost");

    let output = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "deploy",
            "meta",
            "--contract-address",
            "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7",
        ])
        .output()
        .expect("failed to execute iroha app gov deploy meta");
    assert_command_success(&output, "deploy meta");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: norito::json::Value =
        norito::json::from_str(stdout.trim()).expect("parse deploy meta output");
    assert_eq!(
        value.get("gov_contract_address").and_then(|v| v.as_str()),
        Some("tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7")
    );
    assert!(
        value.get("gov_manifest_approvers").is_none(),
        "unexpected manifest approvers: {value:?}"
    );
}

#[test]
fn gov_deploy_meta_accepts_manifest_approvers() {
    let (_temp_dir, config_path) = client_config("gov_deploy_meta_approvers", "http://localhost");
    let validator = account_literal_for("validator");
    let bob = account_literal_for("bob");

    let output = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "deploy",
            "meta",
            "--contract-address",
            "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7",
        ])
        .args(["--approver", validator.as_str(), "--approver", bob.as_str()])
        .output()
        .expect("failed to execute iroha app gov deploy meta");
    assert_command_success(&output, "deploy meta");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: norito::json::Value =
        norito::json::from_str(stdout.trim()).expect("parse deploy meta output");
    let approvers = value
        .get("gov_manifest_approvers")
        .and_then(|v| v.as_array())
        .expect("approvers array");
    let collected: Vec<_> = approvers
        .iter()
        .map(|entry| entry.as_str().unwrap_or(""))
        .collect();
    assert_eq!(collected, vec![validator.as_str(), bob.as_str()]);
}

#[test]
fn gov_propose_deploy_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_propose_deploy_against_mock") else {
        return;
    };

    let proposal_id =
        "feedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeed".to_string();
    let mut config_payload_map = json::Map::new();
    config_payload_map.insert("referenda".to_string(), json::Value::Array(Vec::new()));
    let mut response_map = json::Map::new();
    response_map.insert("ok".to_string(), json::Value::Bool(true));
    response_map.insert(
        "proposal_id".to_string(),
        json::Value::String(proposal_id.clone()),
    );
    config_payload_map.insert(
        "propose_deploy_response".to_string(),
        json::Value::Object(response_map),
    );
    let config_payload = json::Value::Object(config_payload_map);
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let (_temp_dir, config_path) = client_config("gov_propose_deploy", mock.base_url());

    let code_hash = "00".repeat(32);
    let abi_hash = "11".repeat(32);
    let contract_address = "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7";

    let summary = configured_command(&config_path)
        .arg("--output-format")
        .arg("text")
        .args([
            "app",
            "gov",
            "deploy",
            "propose",
            "--contract-address",
            contract_address,
            "--code-hash",
            code_hash.as_str(),
            "--abi-hash",
            abi_hash.as_str(),
        ])
        .output()
        .expect("invoke iroha app gov deploy propose --output-format text");
    assert_command_success(&summary, "deploy propose summary");
    let summary_out = String::from_utf8_lossy(&summary.stdout);
    assert_eq!(
        summary_out.trim_end(),
        format!("deploy propose: ok=true proposal_id={proposal_id}")
    );

    let json_output = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "deploy",
            "propose",
            "--contract-address",
            contract_address,
            "--code-hash",
            code_hash.as_str(),
            "--abi-hash",
            abi_hash.as_str(),
        ])
        .output()
        .expect("invoke iroha app gov deploy propose");
    assert_command_success(&json_output, "deploy propose JSON");
    let value: norito::json::Value =
        norito::json::from_slice(&json_output.stdout).expect("parse deploy propose JSON");
    assert_eq!(
        value.get("ok").and_then(norito::json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        value
            .get("proposal_id")
            .and_then(norito::json::Value::as_str),
        Some(proposal_id.as_str())
    );
}

#[test]
fn gov_finalize_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_finalize_against_mock") else {
        return;
    };

    let finalize_response = norito::json!({
        "ok": true,
        "tx_instructions": [{
            "wire_id": "FinalizeReferendum",
            "payload_hex": "aa"
        }]
    });
    let config_payload = norito::json!({
        "referenda": [],
        "finalize_response": finalize_response,
    });
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let (_temp_dir, config_path) = client_config("gov_finalize", mock.base_url());

    let referendum_id = "ref-plain";
    let proposal_id =
        "feedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeed".to_string();

    let summary = configured_command(&config_path)
        .arg("--output-format")
        .arg("text")
        .args([
            "app",
            "gov",
            "finalize",
            "--referendum-id",
            referendum_id,
            "--proposal-id",
            proposal_id.as_str(),
        ])
        .output()
        .expect("invoke iroha app gov finalize --output-format text");
    assert_command_success(&summary, "finalize summary");
    let summary_out = String::from_utf8_lossy(&summary.stdout);
    assert_eq!(
        summary_out.trim_end(),
        format!("finalize: referendum_id={referendum_id} ok=true tx_instrs=1")
    );

    let json_output = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "finalize",
            "--referendum-id",
            referendum_id,
            "--proposal-id",
            proposal_id.as_str(),
        ])
        .output()
        .expect("invoke iroha app gov finalize");
    assert_command_success(&json_output, "finalize JSON");
    let value: norito::json::Value =
        norito::json::from_slice(&json_output.stdout).expect("parse finalize JSON");
    assert_single_wire_id(&value, "FinalizeReferendum");
}

#[test]
fn gov_enact_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_enact_against_mock") else {
        return;
    };

    let enact_response = norito::json!({
        "ok": true,
        "tx_instructions": [{
            "wire_id": "EnactProposal",
            "payload_hex": "bb"
        }]
    });
    let config_payload = norito::json!({
        "referenda": [],
        "enact_response": enact_response,
    });
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let (_temp_dir, config_path) = client_config("gov_enact", mock.base_url());

    let proposal_id =
        "feedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeed".to_string();

    let summary = configured_command(&config_path)
        .arg("--output-format")
        .arg("text")
        .args(["app", "gov", "enact", "--proposal-id", proposal_id.as_str()])
        .output()
        .expect("invoke iroha app gov enact --output-format text");
    assert_command_success(&summary, "enact summary");
    let summary_out = String::from_utf8_lossy(&summary.stdout);
    assert_eq!(
        summary_out.trim_end(),
        format!("enact: proposal_id={proposal_id} ok=true tx_instrs=1")
    );

    let json_output = configured_command(&config_path)
        .args(["app", "gov", "enact", "--proposal-id", proposal_id.as_str()])
        .output()
        .expect("invoke iroha app gov enact");
    assert_command_success(&json_output, "enact JSON");
    let value: norito::json::Value =
        norito::json::from_slice(&json_output.stdout).expect("parse enact JSON");
    assert_single_wire_id(&value, "EnactProposal");
}

#[test]
fn gov_protected_namespaces_flow_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_protected_namespaces_flow_against_mock") else {
        return;
    };

    let config_payload = norito::json!({
        "protected_namespaces": {
            "found": true,
            "namespaces": ["apps"]
        }
    });
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let (_temp_dir, config_path) = client_config("gov_protected_flow", mock.base_url());

    let initial = configured_command(&config_path)
        .args(["app", "gov", "protected", "get"])
        .output()
        .expect("invoke iroha app gov protected get");
    assert_command_success(&initial, "protected get");
    let initial_value: norito::json::Value =
        norito::json::from_slice(&initial.stdout).expect("parse protected get");
    assert_eq!(
        initial_value
            .get("namespaces")
            .and_then(norito::json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    let apply = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "protected",
            "apply",
            "--namespaces",
            "apps,system",
        ])
        .output()
        .expect("invoke iroha app gov protected apply");
    assert_command_success(&apply, "protected apply");
    let apply_value: norito::json::Value =
        norito::json::from_slice(&apply.stdout).expect("parse protected apply JSON");
    assert_eq!(
        apply_value
            .get("applied")
            .and_then(norito::json::Value::as_u64),
        Some(2)
    );

    let after = configured_command(&config_path)
        .args(["app", "gov", "protected", "get"])
        .output()
        .expect("invoke iroha app gov protected get after apply");
    assert_command_success(&after, "protected get after apply");
    let after_value: norito::json::Value =
        norito::json::from_slice(&after.stdout).expect("parse protected get JSON");
    let namespaces = after_value
        .get("namespaces")
        .and_then(norito::json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let collected: Vec<_> = namespaces
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert_eq!(collected, vec!["apps", "system"]);
}

#[test]
fn retired_server_contract_deployment_commands_are_absent() {
    for args in [
        vec!["contract", "deploy"],
        vec!["contract", "app", "plan"],
        vec!["contract", "app", "deploy"],
        vec!["contract", "app", "resume"],
        vec!["contract", "dev", "deploy"],
        vec!["contract", "dev", "resume"],
    ] {
        let output = command()
            .args(&args)
            .output()
            .expect("invoke retired contract deployment command");
        assert_command_failure(&output, &format!("retired contract deployment {args:?}"));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"),
            "retired command failed for an unexpected reason: {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_governance_queries_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_governance_queries_against_mock") else {
        return;
    };

    let proposal_id =
        "feedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeedfeed".to_string();
    let proposal_key = proposal_id.to_lowercase();
    let mut proposal_payload = json::Map::new();
    proposal_payload.insert("found".to_string(), json::Value::Bool(true));
    let mut proposal_status = json::Map::new();
    proposal_status.insert(
        "status".to_string(),
        json::Value::String("Approved".to_string()),
    );
    proposal_payload.insert("proposal".to_string(), json::Value::Object(proposal_status));
    let mut proposals_map = json::Map::new();
    proposals_map.insert(proposal_key.clone(), json::Value::Object(proposal_payload));

    let referenda = json::Value::Array(vec![norito::json!({
        "id": "ref-plain",
        "referendum": {
            "id": "ref-plain",
            "mode": "Plain",
            "status": "Open"
        }
    })]);
    let mut lock_accounts = json::Map::new();
    lock_accounts.insert(
        alice_account_literal().to_string(),
        norito::json!({
            "amount": "500",
            "expiry_height": 10,
            "direction": 0
        }),
    );
    let locks = norito::json!({
        "ref-plain": {
            "found": true,
            "referendum_id": "ref-plain",
            "locks": {
                "locks": lock_accounts
            }
        }
    });
    let tallies = norito::json!({
        "ref-plain": {
            "referendum_id": "ref-plain",
            "approve": 5,
            "reject": 2,
            "abstain": 1
        }
    });
    let unlock_stats = norito::json!({
        "height_current": 100,
        "expired_locks_now": 3,
        "referenda_with_expired": 2,
        "last_sweep_height": 90
    });

    let mut config_payload_map = json::Map::new();
    config_payload_map.insert("referenda".to_string(), referenda);
    config_payload_map.insert("proposals".to_string(), json::Value::Object(proposals_map));
    config_payload_map.insert("locks".to_string(), locks);
    config_payload_map.insert("tallies".to_string(), tallies);
    config_payload_map.insert("unlock_stats".to_string(), unlock_stats);
    let config_payload = json::Value::Object(config_payload_map);
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let (_temp_dir, config_path) = client_config("gov_queries", mock.base_url());

    let proposal = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "proposal",
            "get",
            "--id",
            proposal_id.as_str(),
        ])
        .output()
        .expect("invoke iroha app gov proposal get");
    assert_command_success(&proposal, "proposal get");
    let proposal_value: norito::json::Value =
        norito::json::from_slice(&proposal.stdout).expect("parse proposal get JSON");
    assert_eq!(
        proposal_value
            .get("found")
            .and_then(norito::json::Value::as_bool),
        Some(true)
    );

    let locks = configured_command(&config_path)
        .args(["app", "gov", "locks", "get", "--referendum-id", "ref-plain"])
        .output()
        .expect("invoke iroha app gov locks get");
    assert_command_success(&locks, "locks get");
    let locks_value: norito::json::Value =
        norito::json::from_slice(&locks.stdout).expect("parse locks get JSON");
    assert_eq!(
        locks_value
            .get("referendum_id")
            .and_then(norito::json::Value::as_str),
        Some("ref-plain")
    );

    let referendum = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "referendum",
            "get",
            "--referendum-id",
            "ref-plain",
        ])
        .output()
        .expect("invoke iroha app gov referendum get");
    assert_command_success(&referendum, "referendum get");

    let tally = configured_command(&config_path)
        .args(["app", "gov", "tally", "get", "--referendum-id", "ref-plain"])
        .output()
        .expect("invoke iroha app gov tally get");
    assert_command_success(&tally, "tally get");
    let tally_value: norito::json::Value =
        norito::json::from_slice(&tally.stdout).expect("parse tally get JSON");
    assert_eq!(
        tally_value
            .get("approve")
            .and_then(norito::json::Value::as_u64),
        Some(5)
    );

    let unlocks = configured_command(&config_path)
        .args(["app", "gov", "unlock", "stats"])
        .output()
        .expect("invoke iroha app gov unlock stats");
    assert_command_success(&unlocks, "unlock stats");
    let unlock_value: norito::json::Value =
        norito::json::from_slice(&unlocks.stdout).expect("parse unlock stats JSON");
    assert_eq!(
        unlock_value
            .get("height_current")
            .and_then(norito::json::Value::as_u64),
        Some(100)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_vote_plain_against_mock() {
    let Some(mock) = spawn_torii_mock("gov_vote_plain_against_mock") else {
        return;
    };

    let owner = parse_account_literal(alice_account_literal());
    let owner_str = owner.to_string();

    drop(configure_plain_vote(&mock, &owner));

    let (_temp_dir, config_path) = client_config("gov_vote_plain", mock.base_url());

    let value = plain_vote_json(&config_path, &owner_str);

    let entry = single_vote_entry(&value);
    assert_vote_entry_identity(entry, &owner_str, "Aye");
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_vote_plain_emits_summary_and_json() {
    let Some(mock) = spawn_torii_mock("gov_vote_plain_emits_summary_and_json") else {
        return;
    };

    let owner = parse_account_literal(alice_account_literal());
    let owner_str = owner.to_string();

    let payload_bytes = configure_plain_vote(&mock, &owner);
    let fingerprint = CryptoHash::new(&payload_bytes).to_string();

    let (_temp_dir, config_path) = client_config("gov_vote_plain_summary", mock.base_url());

    let summary = plain_vote_output(&config_path, &owner_str, Some("text"));
    assert_command_success(&summary, "gov vote plain summary");
    let summary_text = String::from_utf8_lossy(&summary.stdout);
    let expected_summary = format!(
        "vote plain: referendum_id=ref-plain ok=true accepted=true instrs=1 fingerprint={fingerprint} owner={owner_str} amount=500 duration_blocks=128 direction=Aye"
    );
    assert_eq!(summary_text.trim_end(), expected_summary);

    let value = plain_vote_json(&config_path, &owner_str);
    let entry = single_vote_entry(&value);
    assert_vote_entry_payload(entry, "CastPlainBallot", &fingerprint);
    assert_vote_entry_identity(entry, &owner_str, "Aye");
}

#[test]
#[allow(clippy::too_many_lines)]
fn sorafs_incentives_service_cli_roundtrip() {
    use torii_mock_support::TempDir;

    let temp_dir = TempDir::new("incentives_service_cli_roundtrip").expect("temp dir");
    let (state_path, treasury) = init_incentives_service(&temp_dir);
    let state_str = state_path.to_str().expect("utf-8 state path");
    assert!(state_path.exists(), "state file not created");

    let state_json = read_state(&state_path);
    assert_eq!(state_json["version"].as_u64(), Some(1));
    let treasury_json_literal = treasury.canonical_i105().expect("treasury i105");
    assert_eq!(
        state_json["treasury_account"].as_str(),
        Some(treasury_json_literal.as_str())
    );

    let metrics = sample_metrics();
    let metrics_path = write_metrics_file(&temp_dir, &metrics);
    let bond = sample_bond_entry();
    let bond_path = write_bond_file(&temp_dir, &bond);
    let instruction_out = temp_dir.path().join("instruction.to");
    let beneficiary_literal = account_literal_for("beneficiary");

    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "process",
            "--state",
            state_str,
            "--metrics",
            metrics_path.to_str().unwrap(),
            "--bond",
            bond_path.to_str().unwrap(),
            "--beneficiary",
            beneficiary_literal.as_str(),
            "--instruction-out",
            instruction_out.to_str().unwrap(),
            "--pretty",
        ])
        .output()
        .expect("execute incentives service process");
    assert_command_success(&output, "incentives service process");

    let summary: Value = norito::json::from_slice(&output.stdout).expect("parse process summary");
    assert_eq!(summary["epoch"].as_u64(), Some(u64::from(metrics.epoch)));

    let instruction_bytes = fs::read(&instruction_out).expect("read instruction");
    let instruction: RelayRewardInstructionV1 =
        decode_from_bytes(&instruction_bytes).expect("decode instruction");
    assert_eq!(instruction.epoch, metrics.epoch);

    let state_json = read_state(&state_path);
    let payouts = state_json["payouts"].as_array().expect("payouts array");
    assert_eq!(payouts.len(), 1);

    let relay_hex = hex::encode(metrics.relay_id);
    let operator_literal = account_literal_for("operator");
    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "dispute",
            "file",
            "--state",
            state_str,
            "--relay-id",
            &relay_hex,
            "--epoch",
            &metrics.epoch.to_string(),
            "--submitted-by",
            operator_literal.as_str(),
            "--requested-amount",
            "120",
            "--reason",
            "missing bandwidth",
            "--filed-at",
            "9999",
            "--adjust-credit",
            "25",
            "--pretty",
        ])
        .output()
        .expect("execute dispute file");
    assert_command_success(&output, "incentives dispute file");
    let dispute_json: Value = norito::json::from_slice(&output.stdout).expect("parse file output");
    let dispute_id = dispute_json["id"].as_u64().expect("dispute id");

    let state_json = read_state(&state_path);
    assert_eq!(state_json["disputes"].as_array().unwrap().len(), 1);

    let transfer_path = temp_dir.path().join("credit_transfer.to");
    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "dispute",
            "resolve",
            "--state",
            state_str,
            "--dispute-id",
            &dispute_id.to_string(),
            "--resolution",
            "credit",
            "--amount",
            "25",
            "--notes",
            "approved",
            "--resolved-at",
            "10500",
            "--transfer-out",
            transfer_path.to_str().unwrap(),
            "--pretty",
        ])
        .output()
        .expect("execute dispute resolve");
    assert_command_success(&output, "incentives dispute resolve");

    let transfer_bytes = fs::read(&transfer_path).expect("read transfer");
    let transfer_instr: InstructionBox =
        decode_from_bytes(&transfer_bytes).expect("decode transfer");
    let transfer_box = transfer_instr
        .as_any()
        .downcast_ref::<TransferBox>()
        .expect("transfer payload");
    let TransferBox::Asset(transfer) = transfer_box else {
        panic!("expected asset transfer, got {transfer_box:?}");
    };
    assert_eq!(transfer.object, Quantity::from(25_u32));
    assert_eq!(transfer.destination, account_id("beneficiary"));
    assert_eq!(transfer.source.account, treasury);

    let state_json = read_state(&state_path);
    let disputes = state_json["disputes"].as_array().unwrap();
    let status = disputes[0]
        .get("status")
        .and_then(|s| s.get("details"))
        .expect("status details");
    let resolution_kind = status
        .get("kind")
        .and_then(|k| k.get("kind"))
        .and_then(Value::as_str)
        .expect("resolution kind");
    assert_eq!(resolution_kind, "Credit");

    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "dashboard",
            "--state",
            state_str,
        ])
        .output()
        .expect("execute dashboard");
    assert_command_success(&output, "incentives dashboard");
    let dashboard: Value = norito::json::from_slice(&output.stdout).expect("parse dashboard");
    assert_eq!(dashboard["total_relays"].as_u64(), Some(1));
    assert_eq!(dashboard["total_open_disputes"].as_u64(), Some(0));
}

#[test]
#[allow(clippy::too_many_lines)]
fn sorafs_incentives_service_cli_process_batch_and_reconcile() {
    use torii_mock_support::TempDir;

    let temp_dir = TempDir::new("incentives_service_cli_process_batch").expect("temp dir");
    let (state_path, treasury) = init_incentives_service(&temp_dir);
    let state_str = state_path.to_str().expect("utf-8 state path");

    let metrics_a = sample_metrics();
    let mut metrics_b = metrics_a.clone();
    metrics_b.epoch += 1;
    metrics_b.verified_bandwidth_bytes += 500;

    let metrics_a_path = write_metrics_file(&temp_dir, &metrics_a);
    let metrics_b_path = write_metrics_file(&temp_dir, &metrics_b);
    let bond_path = write_bond_file(&temp_dir, &sample_bond_entry());
    let beneficiary_a_literal = account_literal_for("beneficiary-a");
    let beneficiary_b_literal = account_literal_for("beneficiary-b");

    let output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "process",
            "--state",
            state_str,
            "--metrics",
            metrics_a_path.to_str().unwrap(),
            "--metrics",
            metrics_b_path.to_str().unwrap(),
            "--bond",
            bond_path.to_str().unwrap(),
            "--beneficiary",
            beneficiary_a_literal.as_str(),
            "--beneficiary",
            beneficiary_b_literal.as_str(),
            "--pretty",
        ])
        .output()
        .expect("execute incentives service process batch");
    assert_command_success(&output, "incentives batch process");

    let summary: Value = norito::json::from_slice(&output.stdout).expect("parse batch summary");
    let payouts = summary.as_array().expect("batch summary must be an array");
    assert_eq!(payouts.len(), 2);

    let state_json = read_state(&state_path);
    assert_eq!(
        state_json["payouts"]
            .as_array()
            .expect("payouts array")
            .len(),
        2
    );

    let treasury_account = treasury.clone();
    let treasury_json_literal = treasury.canonical_i105().expect("treasury i105");
    assert_eq!(
        state_json["treasury_account"]
            .as_str()
            .expect("treasury account string"),
        treasury_json_literal.as_str()
    );
    let payout_values = state_json["payouts"].as_array().expect("payouts array");
    let mut expected_transfers = Vec::new();
    for payout in payout_values {
        let bytes = norito::json::to_vec(payout).expect("encode payout json");
        let instruction: RelayRewardInstructionV1 =
            norito::json::from_slice(&bytes).expect("decode instruction json");
        if instruction.is_zero_amount() {
            continue;
        }
        expected_transfers.push(payout_transfer(&instruction, &treasury_account));
    }

    let export_file = temp_dir.path().join("ledger_export.to");
    let export_bytes = encode_ledger_export(&TestLedgerExport {
        version: 1,
        transfers: expected_transfers.clone(),
    });
    fs::write(&export_file, export_bytes).expect("write export");

    let output = reconcile_incentives(&state_path, &export_file, false);
    assert_command_success(&output, "incentives reconcile");

    let reconcile_summary: Value =
        norito::json::from_slice(&output.stdout).expect("parse reconcile summary");
    assert_eq!(reconcile_summary["clean"].as_bool(), Some(true));
    assert_eq!(
        reconcile_summary["matched_transfers"].as_u64(),
        Some(expected_transfers.len() as u64)
    );
    assert_eq!(
        reconcile_summary["total_expected_transfers"].as_u64(),
        Some(expected_transfers.len() as u64)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_vote_zk_against_mock() {
    let Some(mock) = spawn_torii_mock("gov_vote_zk_against_mock") else {
        return;
    };

    let owner_str = parse_account_literal(alice_account_literal()).to_string();
    let nullifier = "11".repeat(32);
    drop(configure_zk_vote(
        &mock, &owner_str, "700", 256, "Nay", &nullifier, "AAA=", false, "staged",
    ));

    let (_temp_dir, config_path) = client_config("gov_vote_zk", mock.base_url());

    let value = successful_json(
        zk_vote_output(
            &config_path,
            "AAA=",
            &owner_str,
            "700",
            "256",
            "Nay",
            &nullifier,
            None,
        ),
        "gov vote zk",
    );
    let entry = single_vote_entry(&value);
    assert_eq!(
        entry
            .get("duration_blocks")
            .and_then(norito::json::Value::as_str),
        Some("256")
    );
    assert_eq!(
        entry.get("nullifier").and_then(norito::json::Value::as_str),
        Some(nullifier.as_str())
    );
    assert_vote_entry_identity(entry, &owner_str, "Nay");
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_vote_zk_emits_summary_and_json() {
    let Some(mock) = spawn_torii_mock("gov_vote_zk_emits_summary_and_json") else {
        return;
    };

    let owner_str = parse_account_literal(alice_account_literal()).to_string();
    let amount = "900";
    let duration_blocks = 512u64;
    let duration_blocks_str = duration_blocks.to_string();
    let direction = "Nay";
    let nullifier = "22".repeat(32);
    let payload_bytes = configure_zk_vote(
        &mock,
        &owner_str,
        amount,
        duration_blocks,
        direction,
        &nullifier,
        "BBB=",
        true,
        "",
    );
    let fingerprint = CryptoHash::new(&payload_bytes).to_string();

    let (_temp_dir, config_path) = client_config("gov_vote_zk_summary", mock.base_url());

    let summary = zk_vote_output(
        &config_path,
        "BBB=",
        &owner_str,
        amount,
        &duration_blocks_str,
        direction,
        &nullifier,
        Some("text"),
    );
    assert_command_success(&summary, "gov vote zk summary");
    let summary_text = String::from_utf8_lossy(&summary.stdout);
    let expected_summary = format!(
        "vote zk: election_id=ref-zk ok=true accepted=true instrs=1 fingerprint={fingerprint} owner={owner_str} amount={amount} duration_blocks={duration_blocks} direction={direction} nullifier={nullifier}"
    );
    assert_eq!(summary_text.trim_end(), expected_summary);

    let value = successful_json(
        zk_vote_output(
            &config_path,
            "BBB=",
            &owner_str,
            amount,
            &duration_blocks_str,
            direction,
            &nullifier,
            None,
        ),
        "gov vote zk",
    );
    assert_eq!(
        value.get("ok").and_then(norito::json::Value::as_bool),
        Some(true)
    );
    let entry = single_vote_entry(&value);
    assert_vote_entry_payload(entry, "CastZkBallot", &fingerprint);
    assert_eq!(
        entry
            .get("duration_blocks")
            .and_then(norito::json::Value::as_str),
        Some(duration_blocks_str.as_str())
    );
    assert_eq!(
        entry.get("nullifier").and_then(norito::json::Value::as_str),
        Some(nullifier.as_str())
    );
    assert_vote_entry_identity(entry, &owner_str, direction);
}

#[test]
fn gov_council_summary_against_mock() {
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_council_summary_against_mock") else {
        return;
    };
    let (_temp_dir, config_path) = client_config("gov_council_summary", mock.base_url());
    let guardian_0 = account_literal_for("guardian-0");
    let guardian_1 = account_literal_for("guardian-1");

    let council_members = Value::Array(vec![
        Value::Object({
            let mut map = Map::new();
            map.insert("account_id".to_string(), Value::String(guardian_0.clone()));
            map
        }),
        Value::Object({
            let mut map = Map::new();
            map.insert("account_id".to_string(), Value::String(guardian_1.clone()));
            map
        }),
    ]);
    let config_payload = Value::Object({
        let mut map = Map::new();
        map.insert("referenda".to_string(), Value::Array(Vec::new()));
        map.insert(
            "council_current".to_string(),
            Value::Object({
                let mut current = Map::new();
                current.insert("epoch".to_string(), Value::from(64_u64));
                current.insert("members".to_string(), council_members);
                current.insert("alternates".to_string(), Value::Array(Vec::new()));
                current.insert("candidate_count".to_string(), Value::from(2_u64));
                current.insert(
                    "derived_by".to_string(),
                    Value::String("Manual".to_string()),
                );
                current
            }),
        );
        map
    });
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let summary = configured_command(&config_path)
        .arg("--output-format")
        .arg("text")
        .args(["app", "gov", "council"])
        .output()
        .expect("invoke iroha app gov council --output-format text");
    assert_command_success(&summary, "gov council summary");
    let summary_line = String::from_utf8(summary.stdout).expect("summary output utf8");
    let expected_summary = format!(
        "council: epoch=64 members_count=2 alternates_count=0 candidate_count=2 derived_by=Manual members=[{}, {}] alternates=[]",
        guardian_0, guardian_1
    );
    assert_eq!(summary_line.trim(), expected_summary);

    let json_output = configured_command(&config_path)
        .args(["app", "gov", "council"])
        .output()
        .expect("invoke iroha app gov council");
    assert_command_success(&json_output, "gov council JSON");
    let value: norito::json::Value =
        norito::json::from_slice(&json_output.stdout).expect("parse council JSON");
    assert_eq!(
        value.get("epoch").and_then(norito::json::Value::as_u64),
        Some(64)
    );
    let members = value
        .get("members")
        .and_then(norito::json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let member_ids: Vec<&str> = members
        .iter()
        .filter_map(|entry| {
            entry
                .get("account_id")
                .and_then(norito::json::Value::as_str)
        })
        .collect();
    assert_eq!(member_ids, vec![guardian_0.as_str(), guardian_1.as_str()]);
}

#[test]
#[allow(clippy::too_many_lines)]
fn gov_audit_deploy_reports_results_against_mock() {
    use iroha_crypto::Hash as CryptoHash;
    use torii_mock_support::configure_governance;

    let Some(mock) = spawn_torii_mock("gov_audit_deploy_reports_results_against_mock") else {
        return;
    };

    let contract_address = "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7";
    let code_bytes = b"mock-contract-code";
    let abi_bytes = b"mock-contract-abi";
    let code_hash = CryptoHash::new(code_bytes);
    let abi_hash = CryptoHash::new(abi_bytes);
    let code_hash_hex = hex::encode(code_hash.as_ref());
    let abi_hash_hex = hex::encode(abi_hash.as_ref());

    let mut code_arr = [0u8; 32];
    code_arr.copy_from_slice(code_hash.as_ref());
    let mut abi_arr = [0u8; 32];
    abi_arr.copy_from_slice(abi_hash.as_ref());
    let proposal_hex = proposal_id_hex(contract_address, &code_arr, &abi_arr);

    let manifest_body = {
        let mut manifest = json::Map::new();
        manifest.insert(
            "code_hash".to_string(),
            json::Value::String(format!("0x{code_hash_hex}")),
        );
        manifest.insert(
            "abi_hash".to_string(),
            json::Value::String(format!("0x{abi_hash_hex}")),
        );
        let mut root = json::Map::new();
        root.insert("manifest".to_string(), json::Value::Object(manifest));
        json::Value::Object(root)
    };
    let code_bytes_body = {
        let mut root = json::Map::new();
        root.insert(
            "code_b64".to_string(),
            json::Value::String(BASE64.encode(code_bytes)),
        );
        json::Value::Object(root)
    };
    let proposal_body = {
        let mut deploy = json::Map::new();
        deploy.insert(
            "contract_address".to_string(),
            json::Value::String(contract_address.to_string()),
        );
        deploy.insert(
            "code_hash_hex".to_string(),
            json::Value::String(format!("0x{code_hash_hex}")),
        );
        deploy.insert(
            "abi_hash_hex".to_string(),
            json::Value::String(format!("0x{abi_hash_hex}")),
        );

        let mut kind = json::Map::new();
        kind.insert("DeployContract".to_string(), json::Value::Object(deploy));

        let mut proposal = json::Map::new();
        proposal.insert("status".to_string(), json::Value::String("Enacted".into()));
        proposal.insert("kind".to_string(), json::Value::Object(kind));

        let mut root = json::Map::new();
        root.insert("found".to_string(), json::Value::Bool(true));
        root.insert("proposal".to_string(), json::Value::Object(proposal));
        json::Value::Object(root)
    };

    let mut gov_contracts = json::Map::new();
    gov_contracts.insert(
        contract_address.to_string(),
        norito::json!({
            "found": true,
            "contract_address": contract_address,
            "dataspace": "universal",
            "code_hash_hex": code_hash_hex
        }),
    );
    let mut manifests = json::Map::new();
    manifests.insert(code_hash_hex.clone(), manifest_body);
    let mut code_bytes_map = json::Map::new();
    code_bytes_map.insert(code_hash_hex.clone(), code_bytes_body);
    let mut proposals = json::Map::new();
    proposals.insert(proposal_hex.clone(), proposal_body);

    let mut root = json::Map::new();
    root.insert("referenda".to_string(), norito::json!([]));
    root.insert(
        "gov_contracts".to_string(),
        json::Value::Object(gov_contracts),
    );
    root.insert("manifests".to_string(), json::Value::Object(manifests));
    root.insert(
        "code_bytes".to_string(),
        json::Value::Object(code_bytes_map),
    );
    root.insert("proposals".to_string(), json::Value::Object(proposals));
    let config_payload = json::Value::Object(root);
    let (_temp_dir, config_path) = client_config("gov_audit_deploy", mock.base_url());
    configure_governance(mock.base_url(), &config_payload).expect("configure governance");

    let output = configured_command(&config_path)
        .args([
            "app",
            "gov",
            "deploy",
            "audit",
            "--contract-address",
            contract_address,
        ])
        .output()
        .expect("invoke iroha app gov deploy audit");
    assert_command_success(&output, "deploy audit");
    let value: norito::json::Value =
        norito::json::from_slice(&output.stdout).expect("parse deploy audit JSON");
    assert_eq!(
        value
            .get("contract_address")
            .and_then(norito::json::Value::as_str),
        Some(contract_address)
    );
    assert_eq!(
        value.get("found").and_then(norito::json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        value
            .get("issue_count")
            .and_then(norito::json::Value::as_u64),
        Some(0)
    );
    assert_eq!(
        value
            .get("has_issues")
            .and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let issues = value
        .get("issues")
        .and_then(norito::json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(issues.is_empty(), "expected no issues, found: {issues:?}");
    let manifest = value
        .get("manifest")
        .and_then(norito::json::Value::as_object)
        .expect("manifest section");
    assert_eq!(
        manifest
            .get("code_hash_matches")
            .and_then(norito::json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        manifest
            .get("abi_hash")
            .and_then(norito::json::Value::as_str),
        Some(abi_hash_hex.as_str())
    );
    let proposal = value
        .get("proposal")
        .and_then(norito::json::Value::as_object)
        .expect("proposal section");
    assert_eq!(
        proposal.get("status").and_then(norito::json::Value::as_str),
        Some("Enacted")
    );
    assert_eq!(
        proposal
            .get("code_hash_matches")
            .and_then(norito::json::Value::as_bool),
        Some(true)
    );
}

#[test]
fn repo_initiate_emits_instruction_payload() {
    let (_temp_dir, config_path) = client_config("repo_initiate", "http://localhost");

    let output = configured_command(&config_path)
        .arg("--output")
        .args([
            "app",
            "repo",
            "initiate",
            "--agreement-id",
            "daily_repo",
            "--initiator",
            alice_account_literal(),
            "--counterparty",
            bob_account_literal(),
            "--cash-asset",
            "7EAD8EFYUx1aVKZPUU1fyKvr8dF1",
            "--cash-quantity",
            "1000",
            "--collateral-asset",
            "4fEiy2n5VMFVfi6BzDJge519zAzg",
            "--collateral-quantity",
            "1050",
            "--rate-bps",
            "250",
            "--maturity-timestamp-ms",
            "1704000000000",
            "--haircut-bps",
            "1500",
            "--margin-frequency-secs",
            "86400",
        ])
        .output()
        .expect("failed to execute iroha repo initiate");

    assert_command_success(&output, "repo initiate");

    let stdout = String::from_utf8_lossy(&output.stdout);
    println!("repo initiate stdout: {stdout}");
    let instruction = single_instruction(&output);
    let repo = repo_instruction(&instruction);
    match repo {
        RepoInstructionBox::Initiate(isi) => {
            let expected_initiator = parse_account_literal(alice_account_literal());
            let expected_counterparty = parse_account_literal(bob_account_literal());
            assert_eq!(isi.agreement_id().to_string(), "daily_repo");
            assert_eq!(isi.initiator(), &expected_initiator);
            assert_eq!(isi.counterparty(), &expected_counterparty);
        }
        other => panic!("unexpected instruction variant: {other:?}"),
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn da_submit_no_submit_emits_request_artifacts() {
    let (temp_dir, config_path) = client_config("da_submit_artifacts", "http://localhost");

    let payload_bytes = b"demo-da-payload";
    let payload_path = temp_dir.path().join("payload.bin");
    fs::write(&payload_path, payload_bytes).expect("write payload");

    let metadata_path = temp_dir.path().join("metadata.json");
    fs::write(
        &metadata_path,
        br#"{ "purpose": "test", "owner": "alice" }"#,
    )
    .expect("write metadata");

    let artifact_dir = temp_dir.path().join("da_artifacts");
    let blob_override = "ab".repeat(32);

    let mut cmd = command();
    cmd.arg("--config")
        .arg(&config_path)
        .arg("app")
        .arg("da")
        .arg("submit")
        .arg("--payload")
        .arg(&payload_path)
        .arg("--lane-id")
        .arg("42")
        .arg("--epoch")
        .arg("7")
        .arg("--sequence")
        .arg("17")
        .arg("--blob-class")
        .arg("governance")
        .arg("--blob-codec")
        .arg("text/plain")
        .arg("--chunk-size")
        .arg("1024")
        .arg("--data-shards")
        .arg("8")
        .arg("--parity-shards")
        .arg("4")
        .arg("--chunk-alignment")
        .arg("8")
        .arg("--fec-scheme")
        .arg("rs12_10")
        .arg("--hot-retention-secs")
        .arg("3600")
        .arg("--cold-retention-secs")
        .arg("7200")
        .arg("--required-replicas")
        .arg("1")
        .arg("--storage-class")
        .arg("hot")
        .arg("--governance-tag")
        .arg("da.test")
        .arg("--metadata-json")
        .arg(&metadata_path)
        .arg("--client-blob-id")
        .arg(&blob_override)
        .arg("--artifact-dir")
        .arg(&artifact_dir)
        .arg("--no-submit");

    let output = cmd.output().expect("failed to execute iroha app da submit");
    assert_command_success(&output, "iroha app da submit");

    let request_path = artifact_dir.join("da_request.norito");
    assert!(request_path.exists(), "expected {request_path:?} to exist");
    let request_json_path = artifact_dir.join("da_request.json");
    let request_json =
        fs::read_to_string(&request_json_path).expect("read da_request.json contents");
    let request_value: Value =
        norito::json::from_str(&request_json).expect("parse da_request.json");

    assert_eq!(
        request_value.get("lane_id").and_then(Value::as_u64),
        Some(42)
    );
    assert_eq!(request_value.get("epoch").and_then(Value::as_u64), Some(7));
    assert_eq!(
        request_value.get("sequence").and_then(Value::as_u64),
        Some(17)
    );

    let blob_class = request_value
        .get("blob_class")
        .and_then(Value::as_object)
        .expect("blob_class object");
    assert_eq!(
        blob_class.get("class").and_then(Value::as_str),
        Some("GovernanceArtifact")
    );

    let payload_base64 = request_value
        .get("payload")
        .and_then(Value::as_str)
        .expect("payload base64");
    assert_eq!(payload_base64, BASE64.encode(payload_bytes));

    let client_blob_id_outer = request_value
        .get("client_blob_id")
        .and_then(Value::as_array)
        .expect("client_blob_id tuple");
    assert_eq!(client_blob_id_outer.len(), 1);
    let client_blob_id = client_blob_id_outer[0]
        .as_array()
        .expect("client_blob_id bytes");
    assert_eq!(client_blob_id.len(), 32);
    assert_eq!(client_blob_id[0].as_u64(), Some(0xab));
    assert_eq!(client_blob_id[31].as_u64(), Some(0xab));

    let retention = request_value
        .get("retention_policy")
        .and_then(Value::as_object)
        .expect("retention policy");
    assert_eq!(
        retention.get("required_replicas").and_then(Value::as_u64),
        Some(1)
    );
    let storage_class = retention
        .get("storage_class")
        .and_then(Value::as_object)
        .expect("storage class");
    assert_eq!(
        storage_class.get("type").and_then(Value::as_str),
        Some("Hot")
    );
    let governance_tag = retention
        .get("governance_tag")
        .and_then(Value::as_array)
        .expect("governance tag tuple");
    assert_eq!(
        governance_tag.first().and_then(Value::as_str),
        Some("da.test")
    );
    assert_eq!(
        retention.get("hot_retention_secs").and_then(Value::as_u64),
        Some(3_600)
    );

    let metadata_items = request_value
        .get("metadata")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("items"))
        .and_then(Value::as_array)
        .expect("metadata items");
    assert_eq!(metadata_items.len(), 2);

    let expected_purpose = BASE64.encode(b"test");
    let expected_owner = BASE64.encode(b"alice");

    let purpose_entry = metadata_items
        .iter()
        .find(|entry| entry.get("key").and_then(Value::as_str) == Some("purpose"))
        .expect("purpose metadata entry");
    assert_eq!(
        purpose_entry.get("value").and_then(Value::as_str),
        Some(expected_purpose.as_str())
    );

    let owner_entry = metadata_items
        .iter()
        .find(|entry| entry.get("key").and_then(Value::as_str) == Some("owner"))
        .expect("owner metadata entry");
    assert_eq!(
        owner_entry.get("value").and_then(Value::as_str),
        Some(expected_owner.as_str())
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn iroha_da_submit_records_pdp_commitment_receipt() {
    use core::convert::TryFrom;

    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    use iroha_crypto::Signature;
    use iroha_data_model::{
        da::prelude::{BlobDigest, DaIngestReceipt, DaRentQuote, DaStripeLayout, StorageTicketId},
        nexus::LaneId,
    };
    use norito::{
        core::NoritoDeserialize,
        json::{Map as JsonMap, Value},
    };
    use sorafs_manifest::{
        BLAKE3_256_MULTIHASH_CODE, ChunkingProfileV1, ProfileId,
        pdp::{PdpCommitmentV1, PdpMerkleTreeV1},
    };

    fn fixed_digest(seed: u8) -> BlobDigest {
        let mut bytes = [0u8; 32];
        for (idx, byte) in bytes.iter_mut().enumerate() {
            let offset = u8::try_from(idx).expect("digest length fits in u8");
            *byte = seed.wrapping_add(offset);
        }
        BlobDigest::new(bytes)
    }

    let chunk_profile = ChunkingProfileV1 {
        profile_id: ProfileId(0),
        namespace: "inline".to_string(),
        name: "inline".to_string(),
        semver: "0.0.0".to_string(),
        min_size: 64 * 1024,
        target_size: 64 * 1024,
        max_size: 64 * 1024,
        break_mask: 1,
        multihash_code: BLAKE3_256_MULTIHASH_CODE,
        aliases: vec!["inline.inline@0.0.0".to_string()],
    };
    let pdp_tree = PdpMerkleTreeV1::from_bytes(b"cli pdp commitment fixture")
        .expect("build canonical PDP fixture tree");
    let pdp_commitment = PdpCommitmentV1::from_tree(
        &pdp_tree,
        *fixed_digest(0x90).as_bytes(),
        chunk_profile,
        24,
        1_701_800_000,
    )
    .expect("build canonical PDP commitment fixture");
    let mut receipt = DaIngestReceipt {
        client_blob_id: fixed_digest(0xA0),
        lane_id: LaneId::new(42),
        epoch: 7,
        blob_hash: fixed_digest(0xA1),
        chunk_root: fixed_digest(0xA2),
        manifest_hash: fixed_digest(0xA3),
        storage_ticket: StorageTicketId::new(*fixed_digest(0xA4).as_bytes()),
        pdp_commitment: None,
        stripe_layout: DaStripeLayout {
            total_stripes: 1,
            shards_per_stripe: 1,
            row_parity_stripes: 0,
        },
        queued_at_unix: 1_701_800_123,
        rent_quote: DaRentQuote::default(),
        operator_signature: Signature::try_from_bytes(&[0x11; 64])
            .expect("checked CLI DA receipt operator signature fixture"),
    };
    let pdp_bytes = norito::to_bytes(&pdp_commitment).expect("encode commitment");
    let pdp_header = BASE64.encode(&pdp_bytes);
    receipt.pdp_commitment = Some(pdp_bytes.clone());
    let receipt_body = norito::to_bytes(&receipt).expect("encode receipt");

    let (temp_dir, config_path) = client_config("cli_da_submit_pdp", "http://localhost");
    let metadata_path = temp_dir.path().join("metadata.json");
    let metadata_contents = norito::json!({
        "purpose": "test",
        "owner": "alice"
    });
    let metadata_json = norito::json::to_string(&metadata_contents).expect("serialize metadata");
    fs::write(&metadata_path, metadata_json).expect("write metadata");
    let payload_path = temp_dir.path().join("payload.bin");
    fs::write(&payload_path, b"payload-bytes").expect("write payload");
    let artifact_dir = temp_dir.path().join("artifacts");
    let blob_override = "ab".repeat(32);
    let fixture_path = temp_dir.path().join("receipt_fixture.json");
    let mut fixture_headers = JsonMap::new();
    fixture_headers.insert(
        "sora-pdp-commitment".to_string(),
        Value::from(pdp_header.clone()),
    );
    let mut fixture_map = JsonMap::new();
    fixture_map.insert(
        "receipt_base64".to_string(),
        Value::from(BASE64.encode(&receipt_body)),
    );
    fixture_map.insert("headers".to_string(), Value::Object(fixture_headers));
    let fixture = Value::Object(fixture_map);
    let fixture_json = norito::json::to_string(&fixture).expect("serialize receipt fixture");
    fs::write(&fixture_path, fixture_json).expect("write fixture");

    let output = configured_command(&config_path)
        .args([
            "app",
            "da",
            "submit",
            "--payload",
            payload_path.to_str().expect("payload path"),
            "--artifact-dir",
            artifact_dir.to_str().expect("artifact dir"),
            "--lane-id",
            "42",
            "--epoch",
            "7",
            "--sequence",
            "17",
            "--client-blob-id",
            &blob_override,
            "--metadata-json",
            metadata_path.to_str().expect("metadata path"),
        ])
        .arg("--receipt-fixture")
        .arg(fixture_path.to_str().expect("fixture path"))
        .output()
        .expect("invoke iroha da submit");
    assert_command_success(&output, "da submit");

    let receipt_json_path = artifact_dir.join("da_receipt.json");
    let receipt_json =
        fs::read_to_string(&receipt_json_path).expect("read da_receipt.json contents");
    let value: Value = norito::json::from_str(&receipt_json).expect("parse receipt JSON");
    let pdp_json = value
        .get("pdp_commitment")
        .and_then(Value::as_str)
        .expect("pdp_commitment field");
    assert_eq!(pdp_json, BASE64.encode(&pdp_bytes));

    let receipt_norito_path = artifact_dir.join("da_receipt.norito");
    let receipt_bytes = fs::read(&receipt_norito_path).expect("read da_receipt.norito contents");
    let archived = norito::from_bytes::<DaIngestReceipt>(&receipt_bytes).expect("decode receipt");
    let decoded = DaIngestReceipt::deserialize(archived);
    assert_eq!(
        decoded.pdp_commitment.as_deref(),
        Some(pdp_bytes.as_slice())
    );
    let headers_path = artifact_dir.join("da_response_headers.json");
    let headers_json = fs::read_to_string(&headers_path).expect("read header json");
    let headers_value: Value = norito::json::from_str(&headers_json).expect("parse header json");
    let stored_header = headers_value
        .get("sora-pdp-commitment")
        .and_then(Value::as_str)
        .expect("sora-pdp-commitment header");
    assert_eq!(stored_header, pdp_header);
}

#[test]
fn da_rent_quote_outputs_summary_and_json() {
    const GIB: u64 = 12;
    const MONTHS: u32 = 3;
    const BASE: &str = "9";
    const RESERVE: &str = "1.8";
    const PROVIDER: &str = "7.2";
    const PDP: &str = "0.45";
    const POTR: &str = "0.225";
    const EGRESS_CREDIT: &str = "0.0015";

    let summary_output = command()
        .args([
            "--output-format",
            "text",
            "app",
            "da",
            "rent-quote",
            "--gib",
            &GIB.to_string(),
            "--months",
            &MONTHS.to_string(),
        ])
        .output()
        .expect("failed to execute iroha da rent-quote --output-format text");
    assert_command_success(&summary_output, "rent-quote summary");

    let stdout = String::from_utf8_lossy(&summary_output.stdout);
    let mut lines = stdout.lines();
    let summary_line = lines.next().expect("rent-quote should emit a summary line");
    assert!(
        summary_line.contains("rent_quote base=9 XOR"),
        "unexpected summary line: {summary_line}"
    );
    assert!(
        summary_line.contains("reserve=1.8 XOR"),
        "unexpected summary line: {summary_line}"
    );
    assert!(
        summary_line.contains("egress_credit_per_gib=0.0015 XOR/GiB"),
        "unexpected summary line: {summary_line}"
    );
    assert!(
        lines.any(|line| line.starts_with("policy_source: ")),
        "rent-quote summary should include policy source: {stdout}"
    );

    let json_output = command()
        .args([
            "app",
            "da",
            "rent-quote",
            "--gib",
            &GIB.to_string(),
            "--months",
            &MONTHS.to_string(),
        ])
        .output()
        .expect("failed to execute iroha da rent-quote");
    assert_command_success(&json_output, "rent-quote JSON");
    let value: Value =
        norito::json::from_slice(&json_output.stdout).expect("rent-quote JSON output");
    assert_eq!(
        value.get("policy_source").and_then(Value::as_str),
        Some("embedded default policy")
    );
    assert_eq!(value.get("gib").and_then(Value::as_u64), Some(GIB));
    assert_eq!(
        value.get("months").and_then(Value::as_u64),
        Some(u64::from(MONTHS))
    );

    let quote = value
        .get("quote")
        .and_then(Value::as_object)
        .expect("quote object");
    let read_quantity = |map: &Map, key: &str| -> XorQuantity {
        let entry = map
            .get(key)
            .unwrap_or_else(|| panic!("missing `{key}` field"));
        xor_quantity_from_value(entry)
    };
    let expected = |raw: &str| raw.parse::<XorQuantity>().expect("canonical quantity");
    assert_eq!(read_quantity(quote, "base_rent"), expected(BASE));
    assert_eq!(read_quantity(quote, "protocol_reserve"), expected(RESERVE));
    assert_eq!(read_quantity(quote, "provider_reward"), expected(PROVIDER));
    assert_eq!(read_quantity(quote, "pdp_bonus"), expected(PDP));
    assert_eq!(read_quantity(quote, "potr_bonus"), expected(POTR));
    assert_eq!(
        read_quantity(quote, "egress_credit_per_gib"),
        expected(EGRESS_CREDIT)
    );

    let projection = value
        .get("ledger_projection")
        .and_then(Value::as_object)
        .expect("ledger projection object");
    assert_eq!(read_quantity(projection, "rent_due"), expected(BASE));
    assert_eq!(
        read_quantity(projection, "protocol_reserve_due"),
        expected(RESERVE)
    );
    assert_eq!(
        read_quantity(projection, "provider_reward_due"),
        expected(PROVIDER)
    );
    assert_eq!(read_quantity(projection, "pdp_bonus_pool"), expected(PDP));
    assert_eq!(read_quantity(projection, "potr_bonus_pool"), expected(POTR));
    assert_eq!(
        read_quantity(projection, "egress_credit_per_gib"),
        expected(EGRESS_CREDIT)
    );
}

#[test]
fn da_rent_ledger_emits_transfer_plan() {
    use torii_mock_support::TempDir;

    const GIB: u64 = 12;
    const MONTHS: u32 = 3;
    const BASE: &str = "9";
    const RESERVE: &str = "1.8";
    const PROVIDER: &str = "7.2";
    const PDP: &str = "0.45";
    const POTR: &str = "0.225";

    let temp_dir = TempDir::new("da_rent_ledger_plan").expect("temp dir");
    let quote_path = temp_dir.path().join("rent_quote.json");
    let quote_path_str = quote_path
        .to_str()
        .expect("quote path must be valid UTF-8")
        .to_string();

    let quote_output = command()
        .args([
            "app",
            "da",
            "rent-quote",
            "--gib",
            &GIB.to_string(),
            "--months",
            &MONTHS.to_string(),
            "--quote-out",
            &quote_path_str,
        ])
        .output()
        .expect("failed to execute iroha da rent-quote --quote-out");
    assert_command_success(&quote_output, "rent-quote output");

    let payer_account = parse_account_literal(alice_account_literal());
    let treasury_account = parse_account_literal(bob_account_literal());
    let protocol_account = account_id("protocol-da-ledger");
    let provider_account = account_id("provider-da-ledger");
    let pdp_account = account_id("pdp-da-ledger");
    let potr_account = account_id("potr-da-ledger");

    let payer_arg = account_literal(&payer_account);
    let treasury_arg = account_literal(&treasury_account);
    let protocol_arg = account_literal(&protocol_account);
    let provider_arg = account_literal(&provider_account);
    let pdp_arg = account_literal(&pdp_account);
    let potr_arg = account_literal(&potr_account);
    let asset_definition_arg = xor_asset_id().to_string();

    let ledger_output = command()
        .args([
            "app",
            "da",
            "rent-ledger",
            "--quote",
            &quote_path_str,
            "--payer-account",
            &payer_arg,
            "--treasury-account",
            &treasury_arg,
            "--protocol-reserve-account",
            &protocol_arg,
            "--provider-account",
            &provider_arg,
            "--pdp-bonus-account",
            &pdp_arg,
            "--potr-bonus-account",
            &potr_arg,
            "--asset-definition",
            &asset_definition_arg,
        ])
        .output()
        .expect("failed to execute iroha da rent-ledger");
    assert_command_success(&ledger_output, "rent-ledger");

    let stdout = String::from_utf8_lossy(&ledger_output.stdout);
    let value: Value = norito::json::from_str(stdout.trim()).expect("rent-ledger output JSON");
    assert_eq!(
        value.get("quote_path").and_then(Value::as_str),
        Some(quote_path_str.as_str())
    );
    assert_eq!(
        value
            .get("rent_due")
            .map(xor_quantity_from_value)
            .expect("rent_due field"),
        BASE.parse::<XorQuantity>().expect("canonical quantity")
    );
    assert_eq!(
        value
            .get("protocol_reserve_due")
            .map(xor_quantity_from_value)
            .expect("protocol_reserve_due field"),
        RESERVE.parse::<XorQuantity>().expect("canonical quantity")
    );
    assert_eq!(
        value
            .get("provider_reward_due")
            .map(xor_quantity_from_value)
            .expect("provider_reward_due field"),
        PROVIDER.parse::<XorQuantity>().expect("canonical quantity")
    );
    assert_eq!(
        value
            .get("pdp_bonus_pool")
            .map(xor_quantity_from_value)
            .expect("pdp_bonus_pool field"),
        PDP.parse::<XorQuantity>().expect("canonical quantity")
    );
    assert_eq!(
        value
            .get("potr_bonus_pool")
            .map(xor_quantity_from_value)
            .expect("potr_bonus_pool field"),
        POTR.parse::<XorQuantity>().expect("canonical quantity")
    );
    for retired in [
        "rent_due_micro_xor",
        "protocol_reserve_due_micro_xor",
        "provider_reward_due_micro_xor",
        "pdp_bonus_pool_micro_xor",
        "potr_bonus_pool_micro_xor",
    ] {
        assert!(
            value.get(retired).is_none(),
            "retired implicit-unit alias `{retired}` must not be emitted"
        );
    }

    let instructions_value = value
        .get("instructions")
        .and_then(Value::as_array)
        .expect("instructions array");
    let instruction_bytes =
        norito::json::to_vec(instructions_value).expect("serialize instructions array");
    let instructions: Vec<InstructionBox> =
        norito::json::from_slice(&instruction_bytes).expect("decode rent ledger instructions");
    assert_eq!(
        instructions.len(),
        5,
        "expected rent ledger to emit five transfer instructions"
    );

    let payer_asset = AssetId::new(xor_asset_id(), payer_account.clone());
    let treasury_asset = AssetId::new(xor_asset_id(), treasury_account.clone());

    let (rent_source, rent_amount, rent_destination) = transfer_parts(&instructions[0]);
    assert_eq!(rent_source, &payer_asset);
    assert_eq!(rent_destination, &treasury_account);
    assert_quantity_xor(rent_amount, BASE);

    let (reserve_source, reserve_amount, reserve_destination) = transfer_parts(&instructions[1]);
    assert_eq!(reserve_source, &treasury_asset);
    assert_eq!(reserve_destination, &protocol_account);
    assert_quantity_xor(reserve_amount, RESERVE);

    let (provider_source, provider_amount, provider_destination) = transfer_parts(&instructions[2]);
    assert_eq!(provider_source, &treasury_asset);
    assert_eq!(provider_destination, &provider_account);
    assert_quantity_xor(provider_amount, PROVIDER);

    let (pdp_source, pdp_amount, pdp_destination) = transfer_parts(&instructions[3]);
    assert_eq!(pdp_source, &treasury_asset);
    assert_eq!(pdp_destination, &pdp_account);
    assert_quantity_xor(pdp_amount, PDP);

    let (potr_source, potr_amount, potr_destination) = transfer_parts(&instructions[4]);
    assert_eq!(potr_source, &treasury_asset);
    assert_eq!(potr_destination, &potr_account);
    assert_quantity_xor(potr_amount, POTR);
}

#[test]
fn repo_unwind_emits_instruction_payload() {
    let (_temp_dir, config_path) = client_config("repo_unwind", "http://localhost");

    let output = configured_command(&config_path)
        .arg("--output")
        .args(["app", "repo", "unwind", "--agreement-id", "daily_repo"])
        .output()
        .expect("failed to execute iroha repo unwind");

    assert_command_success(&output, "repo unwind");
    let instruction = single_instruction(&output);
    let repo = repo_instruction(&instruction);
    match repo {
        RepoInstructionBox::Reverse(isi) => {
            assert_eq!(isi.agreement_id().to_string(), "daily_repo");
        }
        other => panic!("unexpected instruction variant: {other:?}"),
    }
}

#[test]
fn settlement_dvp_emits_instruction_payload() {
    let (_temp_dir, config_path) = client_config("settlement_dvp", "http://localhost");

    let output = settlement_dvp_output(
        &config_path,
        Some("payment-then-delivery"),
        None,
        "all-or-nothing",
        None,
    );

    assert_command_success(&output, "settlement dvp");

    let instruction = single_instruction(&output);
    let settlement = settlement_instruction(&instruction);
    match settlement {
        SettlementInstructionBox::Dvp(isi) => {
            let expected_delivery_from = parse_account_literal(alice_account_literal());
            let expected_payment_from = parse_account_literal(bob_account_literal());
            assert_eq!(isi.settlement_id().to_string(), "trade_dvp");
            assert_eq!(isi.delivery_leg().from(), &expected_delivery_from);
            assert_eq!(isi.payment_leg().from(), &expected_payment_from);
        }
        other => panic!("unexpected instruction variant: {other:?}"),
    }
}

#[test]
fn settlement_pvp_emits_instruction_payload() {
    let (_temp_dir, config_path) = client_config("settlement_pvp", "http://localhost");

    let output = configured_command(&config_path)
        .arg("--output")
        .args([
            "app",
            "settlement",
            "pvp",
            "--settlement-id",
            "trade_pvp",
            "--primary-asset",
            "7EAD8EFYUx1aVKZPUU1fyKvr8dF1",
            "--primary-quantity",
            "500",
            "--primary-from",
            alice_account_literal(),
            "--primary-to",
            bob_account_literal(),
            "--counter-asset",
            "5tPkFK6s2zUcd1qUHyTmY7fDVa2n",
            "--counter-quantity",
            "460",
            "--counter-from",
            bob_account_literal(),
            "--counter-to",
            alice_account_literal(),
        ])
        .output()
        .expect("failed to execute iroha settlement pvp");

    assert_command_success(&output, "settlement pvp");

    let instruction = single_instruction(&output);
    let settlement = settlement_instruction(&instruction);
    match settlement {
        SettlementInstructionBox::Pvp(isi) => {
            let expected_primary_from = parse_account_literal(alice_account_literal());
            let expected_counter_from = parse_account_literal(bob_account_literal());
            assert_eq!(isi.settlement_id().to_string(), "trade_pvp");
            assert_eq!(isi.primary_leg().from(), &expected_primary_from);
            assert_eq!(isi.counter_leg().from(), &expected_counter_from);
        }
        other => panic!("unexpected instruction variant: {other:?}"),
    }
}

#[test]
fn settlement_accepts_commit_atomicity() {
    let (temp_dir, config_path) = client_config("settlement_atomicity", "http://localhost");
    let iso_path = temp_dir.path().join("dvp_preview.xml");

    let output = settlement_dvp_output(
        &config_path,
        None,
        Some("US0378331005"),
        "commit-first-leg",
        Some(&iso_path),
    );

    assert_command_success(&output, "commit-first-leg atomicity");
    let instruction = single_instruction(&output);
    let settlement = settlement_instruction(&instruction);
    let plan = match settlement {
        SettlementInstructionBox::Dvp(isi) => *isi.plan(),
        other => panic!("unexpected instruction variant: {other:?}"),
    };
    assert_eq!(
        plan.atomicity(),
        SettlementAtomicity::CommitFirstLeg,
        "unexpected atomicity payload: {:?}",
        plan.atomicity()
    );

    let iso_xml = fs::read_to_string(&iso_path).expect("read iso preview");
    assert!(
        iso_xml.contains("COMMIT_FIRST_LEG"),
        "ISO preview should reflect atomicity"
    );
}

#[test]
fn crypto_sm2_import_accepts_pem_files() {
    use torii_mock_support::{TempDir, write_client_config};

    let key =
        Sm2PrivateKey::new("pem-distid", [0x11; 32]).expect("deterministic SM2 key generation");
    let private_pem = key.to_pkcs8_pem().expect("encode SM2 private key");
    let public_pem = key
        .public_key()
        .to_public_key_pem()
        .expect("encode SM2 public key");

    let temp_dir = TempDir::new("crypto_sm2_import_pem").expect("create temp dir");
    let priv_path = temp_dir.path().join("private.pem");
    let pub_path = temp_dir.path().join("public.pem");
    fs::write(&priv_path, private_pem.as_bytes()).expect("write private PEM");
    fs::write(&pub_path, public_pem.as_bytes()).expect("write public PEM");

    let config_path = temp_dir.path().join("client.toml");
    write_client_config(&config_path, "http://localhost").expect("write config");

    let output = configured_command(&config_path)
        .args([
            "tools",
            "crypto",
            "sm2",
            "import",
            "--distid",
            "pem-distid",
            "--private-key-pem-file",
            priv_path.to_str().expect("utf-8 path"),
            "--public-key-pem-file",
            pub_path.to_str().expect("utf-8 path"),
        ])
        .output()
        .expect("invoke iroha crypto sm2 import --private-key-pem-file");

    assert_command_success(&output, "crypto sm2 import");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: json::Value = json::from_str(stdout.trim()).expect("parse SM2 import JSON output");
    assert_eq!(
        value.get("distid").and_then(|v| v.as_str()),
        Some("pem-distid")
    );

    let output_public_pem = value
        .get("public_key_pem")
        .and_then(|v| v.as_str())
        .expect("public_key_pem field");
    assert_eq!(output_public_pem.trim_end(), public_pem.trim_end());

    let output_private_pem = value
        .get("private_key_pem")
        .and_then(|v| v.as_str())
        .expect("private_key_pem field");
    assert_eq!(output_private_pem.trim_end(), private_pem.trim_end());
}

#[test]
#[allow(clippy::too_many_lines)]
fn incentives_daemon_processes_metrics_spool() {
    let temp_dir = torii_mock_support::TempDir::new("incentives_daemon")
        .expect("temp dir for incentives daemon");
    let reward_config_path = write_reward_config_file(&temp_dir);
    let state_path = state_path(&temp_dir, "daemon_state.json");

    let metrics_dir = temp_dir.path().join("metrics");
    fs::create_dir_all(&metrics_dir).expect("create metrics dir");
    let instruction_dir = temp_dir.path().join("instructions");
    fs::create_dir_all(&instruction_dir).expect("create instruction dir");
    let transfer_dir = temp_dir.path().join("transfers");
    fs::create_dir_all(&transfer_dir).expect("create transfer dir");
    let archive_dir = temp_dir.path().join("archive");
    fs::create_dir_all(&archive_dir).expect("create archive dir");
    let bonds_dir = temp_dir.path().join("bonds");
    fs::create_dir_all(&bonds_dir).expect("create bonds dir");

    let bond_entry = sample_bond_entry();
    let bond_path = bonds_dir.join("relay-bond.to");
    let bond_bytes = to_bytes(&bond_entry).expect("encode bond entry");
    fs::write(&bond_path, bond_bytes).expect("write bond entry");
    let relay_hex = hex::encode(bond_entry.relay_id);
    let beneficiary_account = account_literal_for("relay1");
    let config_path = write_daemon_config(&temp_dir, &relay_hex, &beneficiary_account, &bond_path);

    let init_output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "init",
            "--state",
            state_path.to_str().unwrap(),
            "--config",
            reward_config_path.to_str().unwrap(),
            "--treasury-account",
            alice_account_literal(),
        ])
        .output()
        .expect("run incentives init");
    assert_command_success(&init_output, "incentives init");

    let mut metrics_a = sample_metrics();
    metrics_a.epoch = 42;
    metrics_a.verified_bandwidth_bytes = 5_000;
    write_metrics_snapshot(&metrics_dir, &metrics_a, "a");

    let mut metrics_b = metrics_a.clone();
    metrics_b.epoch = 43;
    metrics_b.verified_bandwidth_bytes = 7_500;
    write_metrics_snapshot(&metrics_dir, &metrics_b, "b");

    let daemon_output = command()
        .args([
            "app",
            "sorafs",
            "incentives",
            "service",
            "daemon",
            "--state",
            state_path.to_str().unwrap(),
            "--config",
            config_path.to_str().unwrap(),
            "--metrics-dir",
            metrics_dir.to_str().unwrap(),
            "--instruction-out-dir",
            instruction_dir.to_str().unwrap(),
            "--transfer-out-dir",
            transfer_dir.to_str().unwrap(),
            "--archive-dir",
            archive_dir.to_str().unwrap(),
            "--once",
            "--pretty",
        ])
        .output()
        .expect("run incentives daemon");
    assert_command_success(&daemon_output, "incentives daemon");

    let summary: Value =
        norito::json::from_slice(&daemon_output.stdout).expect("daemon summary json");
    assert_eq!(
        summary["processed"]
            .as_array()
            .expect("processed array")
            .len(),
        2,
        "expected two processed payouts"
    );
    for entry in summary["processed"].as_array().expect("processed array") {
        assert_eq!(
            entry
                .get("budget_approval_id")
                .and_then(|value| value.as_str()),
            Some(SAMPLE_BUDGET_APPROVAL_ID),
            "budget approval id should be present on each processed payout"
        );
    }
    assert!(
        summary["errors"]
            .as_array()
            .expect("errors array")
            .is_empty(),
        "daemon reported errors: {summary:?}"
    );

    let state_json = read_state(&state_path);
    assert_eq!(
        state_json["payouts"]
            .as_array()
            .expect("payouts array")
            .len(),
        2,
        "state should record two payouts"
    );

    let mut instruction_files: Vec<PathBuf> = fs::read_dir(&instruction_dir)
        .expect("read instruction dir")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    instruction_files.sort();
    assert_eq!(instruction_files.len(), 2, "expected two instruction files");

    let transfer_files: Vec<_> = fs::read_dir(&transfer_dir)
        .expect("read transfer dir")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect transfer dir");
    assert_eq!(transfer_files.len(), 2, "expected two transfer files");

    let archived_files: Vec<_> = fs::read_dir(&archive_dir)
        .expect("read archive dir")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect archive dir");
    assert_eq!(archived_files.len(), 2, "expected archived metrics files");

    let instructions = instruction_files
        .iter()
        .map(|path| {
            let bytes = fs::read(path).expect("read instruction file");
            norito::decode_from_bytes::<RelayRewardInstructionV1>(&bytes)
                .expect("decode reward instruction")
        })
        .collect::<Vec<_>>();

    let treasury_account = parse_account_literal(alice_account_literal());
    let transfers = instructions
        .iter()
        .map(|instruction| payout_transfer(instruction, &treasury_account))
        .collect();
    let export = TestLedgerExport {
        version: 1,
        transfers,
    };
    let export_bytes = encode_ledger_export(&export);
    let ledger_export_path = temp_dir.path().join("ledger_export.to");
    fs::write(&ledger_export_path, export_bytes).expect("write ledger export");

    let reconcile_output = reconcile_incentives(&state_path, &ledger_export_path, true);
    assert_command_success(&reconcile_output, "incentives reconcile");

    let reconcile_summary: Value =
        norito::json::from_slice(&reconcile_output.stdout).expect("reconcile summary json");
    assert!(
        reconcile_summary["clean"].as_bool().unwrap_or(false),
        "expected clean reconciliation, summary: {reconcile_summary:?}"
    );
    assert_eq!(
        reconcile_summary["total_expected_transfers"]
            .as_u64()
            .unwrap_or_default(),
        2
    );
    assert!(
        reconcile_summary["missing_transfers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sumeragi_summary_commands_against_torii_mock() {
    use torii_mock_support::configure_sumeragi;

    let Some(mock) = spawn_torii_mock("sumeragi_summary_commands_against_torii_mock") else {
        return;
    };
    let (_temp_dir, config_path) = client_config("sumeragi_summary", mock.base_url());
    // The shared mock's default also covers the wider Python SDK fixture shape.
    // This command consumes Torii's exact, fail-closed authoritative V2 schema.
    configure_sumeragi(
        mock.base_url(),
        &norito::json!({
            "status": {
                "protocol_version": 4,
                "node_fingerprint": "hash:1111111111111111111111111111111111111111111111111111111111111111#4667",
                "build_fingerprint": "hash:1212121212121212121212121212121212121212121212121212121212121213#E183",
                "config_fingerprint": "hash:1313131313131313131313131313131313131313131313131313131313131313#9CE1",
                "restart_required": false,
                "height_context_id": [
                    "hash:1414141414141414141414141414141414141414141414141414141414141415#9E28"
                ],
                "height": 10,
                "view": 2,
                "phase": {"phase": "prepare", "details": null},
                "leader": 1,
                "locked_prepare_qc": null,
                "highest_prepare_qc": null,
                "last_timeout_certificate": null,
                "body_state": {"state": "validated", "details": null},
                "pending_persistence_id": null,
                "last_committed_height": 9,
                "last_committed_subject": null,
                "height_context": {
                    "epoch": 1,
                    "epoch_end_height": 20,
                    "mode": {"mode": "permissioned", "details": null},
                    "epoch_seed": "000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F",
                    "validator_count": 4,
                    "quorum": {"min_signers": 3, "total_power": 4}
                },
                "last_commit_qc": null,
                "liveness": {
                    "generation": 2,
                    "prepare_quorums": [],
                    "commit_quorums": [],
                    "timeout_quorums": [],
                    "outbound_intents": [],
                    "work": {
                        "candidate": {"stage": "idle", "details": null},
                        "body_recovery": {"stage": "idle", "details": null},
                        "body_store": {"stage": "idle", "details": null},
                        "validation": {"stage": "complete", "details": null},
                        "application": {"stage": "idle", "details": null},
                        "successor_height": {"stage": "idle", "details": null}
                    },
                    "queues": [],
                    "last_progress": null,
                    "no_progress_age_ms": 0,
                    "blocker": null,
                    "ignore_counts": []
                }
            }
        }),
    )
    .expect("configure canonical Sumeragi status");

    let assert_summary = |args: &[&str], expected: &str| {
        let output = configured_command(&config_path)
            .arg("--output-format")
            .arg("text")
            .args(args)
            .output()
            .unwrap_or_else(|err| panic!("failed to execute iroha {args:?}: {err}"));
        assert_command_success(&output, &format!("iroha {args:?}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.trim_end(),
            expected,
            "unexpected summary for {args:?}, stdout: {stdout}"
        );
    };

    assert_summary(
        &["ops", "sumeragi", "status"],
        "protocol=3 height=10 view=2 phase=prepare leader=1 body=validated pending_persistence=- last_committed=9 restart_required=false",
    );
    assert_summary(
        &["ops", "sumeragi", "leader"],
        "leader=3 prf_h=20 prf_v=2 seed=feedface",
    );
    assert_summary(
        &["ops", "sumeragi", "telemetry"],
        "availability_votes=123 collectors=3 rbc_pending_sessions=4 vrf_epoch=5 vrf_finalized=true reveals=6 late_reveals=7 committed_no_reveal=8 no_participation=9",
    );
}

#[test]
fn tx_status_command_against_torii_mock() {
    use torii_mock_support::configure_pipeline;

    let Some(mock) = spawn_torii_mock("tx_status_command_against_torii_mock") else {
        return;
    };
    let (_temp_dir, config_path) = client_config("tx_status", mock.base_url());

    let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    configure_pipeline(
        mock.base_url(),
        &norito::json!({
            "hash": hash,
            "repeat_last": true,
            "statuses": [
                {
                    "kind": "Committed",
                    "block_height": 42,
                    "scope": "local",
                    "resolved_from": "state"
                }
            ]
        }),
    )
    .expect("configure pipeline");

    let output = configured_command(&config_path)
        .args(["tx", "status", "--hash", hash, "--scope", "local"])
        .output()
        .expect("failed to run iroha tx status");
    assert_command_success(&output, "tx status");
    let payload: json::Value = json::from_slice(&output.stdout).expect("tx status JSON");
    assert_eq!(payload["hash"].as_str(), Some(hash));
    assert_eq!(payload["status"]["kind"].as_str(), Some("Committed"));
    assert_eq!(payload["status"]["block_height"].as_u64(), Some(42));
    assert_eq!(payload["scope"].as_str(), Some("local"));
    assert_eq!(payload["resolved_from"].as_str(), Some("state"));

    let missing_hash = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    let missing = configured_command(&config_path)
        .args(["tx", "status", "--hash", missing_hash])
        .output()
        .expect("failed to run iroha tx status for missing hash");
    assert_command_failure(&missing, "missing tx status");
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("Transaction status not found"),
        "missing tx status stderr mismatch: {}",
        String::from_utf8_lossy(&missing.stderr)
    );
}

#[test]
fn account_get_command_against_torii_mock() {
    use torii_mock_support::configure_accounts;

    let Some(mock) = spawn_torii_mock("account_get_command_against_torii_mock") else {
        return;
    };
    let (_temp_dir, config_path) = client_config("account_get", mock.base_url());
    let account_id = alice_account_literal();

    configure_accounts(
        mock.base_url(),
        &norito::json!({
            "accounts": [
                {
                    "account_id": account_id,
                    "label": null,
                    "uaid": null,
                    "opaque_ids": []
                }
            ]
        }),
    )
    .expect("configure accounts");

    let output = configured_command(&config_path)
        .args(["account", "get", "--id", account_id])
        .output()
        .expect("failed to run iroha account get");
    assert_command_success(&output, "account get");
    let payload: json::Value = json::from_slice(&output.stdout).expect("account get JSON");
    assert_eq!(
        payload["account_id"].as_str(),
        Some(account_id),
        "canonical account id mismatch"
    );
    assert!(
        payload.get("linked_domains").is_none(),
        "account get should not expose linked_domains"
    );

    let missing = configured_command(&config_path)
        .args(["account", "get", "--id", bob_account_literal()])
        .output()
        .expect("failed to run iroha account get for missing account");
    assert_command_failure(&missing, "missing account get");
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("Failed to get account"),
        "missing account stderr mismatch: {}",
        String::from_utf8_lossy(&missing.stderr)
    );
}

// Coverage: The `zk_attachments_flow_against_torii_mock` test below exercises the
// upload/list/get/delete CLI paths against the lightweight Torii mock.

#[test]
#[allow(clippy::too_many_lines)]
fn zk_attachments_flow_against_torii_mock() {
    let Some(mock) = spawn_torii_mock("zk_attachments_flow_against_torii_mock") else {
        return;
    };
    let (temp_dir, config_path) = client_config("zk_attachment_flow", mock.base_url());

    let payload_path = temp_dir.path().join("payload.json");
    fs::write(&payload_path, b"{\"hello\":\"world\"}").expect("write payload");

    let upload = configured_command(&config_path)
        .args(["app", "zk", "attachments", "upload", "--file"])
        .arg(&payload_path)
        .args(["--content-type", "application/json"])
        .output()
        .expect("failed to run iroha zk attachments upload");
    assert_command_success(&upload, "zk attachment upload");

    let upload_meta: json::Value =
        json::from_slice(&upload.stdout).expect("upload returned JSON metadata");
    let attachment_id = upload_meta
        .get("id")
        .and_then(json::Value::as_str)
        .map(str::to_owned)
        .expect("attachment id present");
    assert_eq!(
        upload_meta
            .get("content_type")
            .and_then(json::Value::as_str),
        Some("application/json")
    );

    let list = configured_command(&config_path)
        .args(["app", "zk", "attachments", "list"])
        .output()
        .expect("failed to run iroha zk attachments list");
    assert_command_success(&list, "zk attachment list");
    let listed_ids = json_object_ids(&list);
    assert!(
        listed_ids.contains(&attachment_id),
        "attachment id not found in list"
    );

    let download_path = temp_dir.path().join("download.bin");
    let get = configured_command(&config_path)
        .args([
            "app",
            "zk",
            "attachments",
            "get",
            "--id",
            attachment_id.as_str(),
            "--out",
        ])
        .arg(&download_path)
        .output()
        .expect("failed to run iroha zk attachments get");
    assert_command_success(&get, "zk attachment get");
    let downloaded = fs::read(&download_path).expect("downloaded file readable");
    assert_eq!(downloaded, b"{\"hello\":\"world\"}");

    let delete = configured_command(&config_path)
        .args([
            "app",
            "zk",
            "attachments",
            "delete",
            "--id",
            attachment_id.as_str(),
        ])
        .output()
        .expect("failed to run iroha zk attachments delete");
    assert_command_success(&delete, "zk attachment delete");

    let list_after = configured_command(&config_path)
        .args(["app", "zk", "attachments", "list"])
        .output()
        .expect("failed to run iroha zk attachments list after delete");
    assert_command_success(&list_after, "zk attachment list after delete");
    let listed_ids = json_object_ids(&list_after);
    assert!(
        !listed_ids.contains(&attachment_id),
        "attachment id still present after deletion"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn zk_prover_reports_flow_against_torii_mock() {
    let Some(mock) = spawn_torii_mock("zk_prover_reports_flow_against_torii_mock") else {
        return;
    };
    let (_temp_dir, config_path) = client_config("zk_prover_flow", mock.base_url());

    let list = configured_command(&config_path)
        .args(["app", "zk", "prover", "reports", "list"])
        .output()
        .expect("failed to run iroha zk prover reports list");
    assert_command_success(&list, "zk prover report list");
    let list_json: json::Value = json::from_slice(&list.stdout).expect("list JSON");
    let reports = list_json.as_array().cloned().unwrap_or_default();
    assert!(
        !reports.is_empty(),
        "expected seeded prover reports from mock server"
    );
    let first_id = reports[0]
        .get("id")
        .and_then(json::Value::as_str)
        .map(str::to_owned)
        .expect("report id present");

    let count_before = configured_command(&config_path)
        .args(["app", "zk", "prover", "reports", "count"])
        .output()
        .expect("failed to run iroha zk prover reports count");
    assert_command_success(&count_before, "zk prover report count before delete");
    let count_before_value: u64 = String::from_utf8(count_before.stdout)
        .expect("count utf8")
        .trim()
        .parse()
        .expect("numeric count");

    let get = configured_command(&config_path)
        .args([
            "app",
            "zk",
            "prover",
            "reports",
            "get",
            "--id",
            first_id.as_str(),
        ])
        .output()
        .expect("failed to run iroha zk prover reports get");
    assert_command_success(&get, "zk prover report get");
    let report_json: json::Value = json::from_slice(&get.stdout).expect("report JSON");
    assert_eq!(
        report_json.get("id").and_then(json::Value::as_str),
        Some(first_id.as_str())
    );

    let delete = configured_command(&config_path)
        .args([
            "app",
            "zk",
            "prover",
            "reports",
            "delete",
            "--id",
            first_id.as_str(),
        ])
        .output()
        .expect("failed to run iroha zk prover reports delete");
    assert_command_success(&delete, "zk prover report delete");

    let count_after = configured_command(&config_path)
        .args(["app", "zk", "prover", "reports", "count"])
        .output()
        .expect("failed to run iroha zk prover reports count after delete");
    assert_command_success(&count_after, "zk prover report count after delete");
    let count_after_value: u64 = String::from_utf8(count_after.stdout)
        .expect("count utf8")
        .trim()
        .parse()
        .expect("numeric count");
    assert!(
        count_before_value > count_after_value,
        "deletion should reduce report count"
    );
}

#[test]
fn address_convert_outputs_i105_by_default() {
    let key_pair = fixture_key_pair(0xA1);
    let account = AccountId::new(key_pair.public_key().clone());

    let expected_i105 = account_i105(&account);

    let output = address_convert_output(&expected_i105, false, &[]);
    assert_command_success(&output, "address convert");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let rendered = if stdout.trim().is_empty() {
        stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        stdout.trim().to_owned()
    };
    assert_eq!(rendered, expected_i105);
}

#[test]
fn address_convert_json_summary_contains_i105_and_canonical_hex() {
    let key_pair = fixture_key_pair(0xB2);
    let account = AccountId::new(key_pair.public_key().clone());

    let i105 = account_i105(&account);
    let canonical = encode_account_id_to_canonical_hex(&account).expect("canonical");

    let output = address_convert_output(
        &i105,
        false,
        &["--expect-prefix", "753", "--format", "json"],
    );
    assert_command_success(&output, "address convert JSON");

    let summary: Value = norito::json::from_slice(&output.stdout).expect("parse summary");
    assert_eq!(
        summary
            .get("detected_format")
            .and_then(|value| value.get("kind"))
            .and_then(Value::as_str),
        Some("i105")
    );
    assert_eq!(
        summary
            .get("detected_format")
            .and_then(|value| value.get("network_prefix"))
            .and_then(Value::as_u64),
        None
    );
    assert_eq!(
        summary
            .get("i105")
            .and_then(|value| value.get("value"))
            .and_then(Value::as_str),
        Some(i105.as_str())
    );
    assert_eq!(
        summary
            .get("i105")
            .and_then(|value| value.get("network_prefix"))
            .and_then(Value::as_u64),
        Some(753)
    );
    assert_eq!(
        summary.get("canonical_hex").and_then(Value::as_str),
        Some(canonical.as_str())
    );
    assert!(
        summary.get("input_domain").is_none_or(Value::is_null),
        "input_domain should be null when no domain literal was provided"
    );
}

#[test]
fn address_convert_rejects_domain_suffix() {
    let domain: iroha::data_model::domain::DomainId =
        iroha_data_model::domain::DomainId::try_new("sora", "universal").expect("domain");
    let key_pair = fixture_key_pair(0xAB);
    let account = AccountId::new(key_pair.public_key().clone());
    let i105 = account_i105(&account);
    let literal = format!("{i105}@{domain}");

    let output = address_convert_output(&literal, true, &["--format", "i105"]);
    assert_domain_suffix_rejected(&output, "address convert with domain suffix", "parse error");
}

#[test]
fn address_convert_json_rejects_domain_suffix() {
    let key_pair = fixture_key_pair(0xC4);
    let account = AccountId::new(key_pair.public_key().clone());
    let i105 = account_i105(&account);
    let literal = format!("{i105}@universal");

    let output = address_convert_output(
        &literal,
        true,
        &["--network-prefix", "753", "--format", "json"],
    );
    assert_domain_suffix_rejected(
        &output,
        "address convert JSON with domain suffix",
        "address audit encountered 1 parse error(s)",
    );
}

#[test]
fn address_convert_json_summary_is_domainless() {
    let key_pair = fixture_key_pair(0xC4);
    let account = AccountId::new(key_pair.public_key().clone());
    let i105 = account_i105(&account);

    let output = address_convert_output(
        &i105,
        true,
        &["--network-prefix", "753", "--format", "json"],
    );
    assert_command_success(&output, "address convert JSON");
    assert_eq!(
        norito::json::from_slice::<Value>(&output.stdout)
            .expect("summary json")
            .get("input_domain"),
        None
    );
}

#[test]
fn address_audit_reports_parsed_and_errors() {
    let local_account = account_id_for_domain("sora", 0xC3);
    let default_account = account_id_for_domain("default", 0x44);

    let local_i105 = account_i105(&local_account);
    let default_i105 = account_i105(&default_account);

    let contents = format!("# sample addresses\n{local_i105}\n{default_i105}\ninvalid-address\n");
    let (_temp_dir, output) =
        address_audit_output("address_audit_report", &contents, true, &["--allow-errors"]);
    assert_command_success(&output, "address audit");

    let report: Value = norito::json::from_slice(&output.stdout).expect("report json");
    let stats = report.get("stats").expect("stats field");
    assert_address_audit_stats(stats);

    let entries = report
        .get("entries")
        .and_then(Value::as_array)
        .expect("entries");
    assert_eq!(entries.len(), 3);

    assert_parsed_entry_kind(entries, &local_i105, "default");
    assert_parsed_entry_kind(entries, &default_i105, "default");
    assert_error_entry(entries);
}

#[test]
fn address_audit_rejects_domain_suffix() {
    let account = account_id_for_domain("wonderland", 0xE5);
    let i105 = account_i105(&account);
    let literal = format!("{i105}@banka");
    let (_temp_dir, output) =
        address_audit_output("address_audit_domain", &format!("{literal}\n"), false, &[]);
    assert_domain_suffix_rejected(&output, "address audit with domain suffix", "parse error");
}

#[test]
fn address_audit_supports_csv_output() {
    let account = account_id_for_domain("atlas", 0xF7);
    let i105 = account_i105(&account);
    let (_temp_dir, output) = address_audit_output(
        "address_audit_csv",
        &format!("{i105}\ninvalid-address\n"),
        false,
        &["--allow-errors", "--format", "csv"],
    );
    assert_command_success(&output, "address audit CSV");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let csv_stream = if stdout.contains("input,status,format,domain_kind,i105,canonical_hex") {
        stdout.as_ref()
    } else {
        stderr.as_ref()
    };
    let mut lines = csv_stream.lines().filter(|line| {
        !line.is_empty() && !line.starts_with("CLI started") && !line.starts_with("Build line:")
    });
    assert_eq!(
        lines.next(),
        Some("input,status,format,domain_kind,i105,canonical_hex,error_code,error_message")
    );
    let rows: Vec<&str> = lines.collect();
    assert_eq!(rows.len(), 2, "expected two CSV rows");
    assert!(
        rows[0].starts_with(&i105),
        "parsed row should contain i105 literal: {}",
        rows[0]
    );
    assert!(
        rows[1].contains(",error,"),
        "error row should include status=error: {}",
        rows[1]
    );
}

fn assert_address_audit_stats(stats_value: &Value) {
    let stats = stats_value
        .as_object()
        .expect("stats should be a JSON object");
    assert_eq!(
        stats
            .get("total")
            .and_then(Value::as_u64)
            .expect("total count"),
        3
    );
    assert_eq!(
        stats
            .get("parsed")
            .and_then(Value::as_u64)
            .expect("parsed count"),
        2
    );
    assert_eq!(
        stats
            .get("errors")
            .and_then(Value::as_u64)
            .expect("error count"),
        1
    );
}

fn assert_parsed_entry_kind(entries: &[Value], expected_input: &str, expected_kind: &str) {
    let parsed_entry = entry_by_input(entries, expected_input);
    assert_eq!(
        parsed_entry
            .get("status")
            .and_then(Value::as_str)
            .expect("status"),
        "parsed"
    );
    assert_eq!(
        parsed_entry
            .get("summary")
            .and_then(|summary| summary.get("domain"))
            .and_then(|domain| domain.get("kind"))
            .and_then(Value::as_str)
            .expect("domain kind"),
        expected_kind
    );
}

fn assert_error_entry(entries: &[Value]) {
    let entry = entry_by_status(entries, "error");
    assert_eq!(
        entry
            .get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_str)
            .expect("error code"),
        "ERR_UNSUPPORTED_ADDRESS_FORMAT"
    );
}

fn entry_by_input<'a>(entries: &'a [Value], expected_input: &str) -> &'a Value {
    entries
        .iter()
        .find(|entry| {
            entry
                .get("input")
                .and_then(Value::as_str)
                .is_some_and(|value| value == expected_input)
        })
        .unwrap_or_else(|| panic!("missing entry for {expected_input}"))
}

fn entry_by_status<'a>(entries: &'a [Value], status: &str) -> &'a Value {
    entries
        .iter()
        .find(|entry| entry.get("status").and_then(Value::as_str) == Some(status))
        .unwrap_or_else(|| panic!("missing entry with status {status}"))
}

#[test]
fn space_directory_manifest_audit_bundle_cli() {
    use torii_mock_support::TempDir;

    let workspace = workspace_root();
    let manifest_fixture = workspace
        .join("fixtures")
        .join("space_directory")
        .join("capability")
        .join("cbdc_wholesale.manifest.json");
    let profile_fixture = workspace
        .join("fixtures")
        .join("space_directory")
        .join("profile")
        .join("cbdc_lane_profile.json");
    let manifest_fixture_str = manifest_fixture
        .to_str()
        .expect("manifest path utf-8")
        .to_owned();
    let profile_fixture_str = profile_fixture
        .to_str()
        .expect("profile path utf-8")
        .to_owned();

    let manifest_json: Value =
        json::from_slice(&fs::read(&manifest_fixture).expect("read manifest fixture"))
            .expect("parse manifest fixture");
    let expected_uaid = manifest_json
        .get("uaid")
        .and_then(Value::as_str)
        .expect("fixture uaid")
        .to_owned();
    let expected_dataspace = manifest_json
        .get("dataspace")
        .and_then(Value::as_u64)
        .expect("fixture dataspace");

    let temp_dir = TempDir::new("space_directory_audit_bundle").expect("temp dir");
    let bundle_dir = temp_dir.path().join("bundle");
    let bundle_dir_str = bundle_dir.to_str().expect("bundle path utf-8").to_owned();

    let status = command()
        .args([
            "app",
            "space-directory",
            "manifest",
            "audit-bundle",
            "--manifest-json",
            &manifest_fixture_str,
            "--profile",
            &profile_fixture_str,
            "--out-dir",
            &bundle_dir_str,
            "--notes",
            "cli-smoke",
        ])
        .status()
        .expect("run audit bundle CLI");
    assert!(status.success(), "audit bundle command failed");

    let bundle_path = bundle_dir.join("audit_bundle.json");
    assert!(bundle_path.exists(), "missing audit bundle output");

    let manifest_to_path = bundle_dir.join("manifest.to");
    let manifest_to_bytes = fs::read(&manifest_to_path).expect("read manifest Norito payload");
    let expected_hash = iroha_crypto::Hash::new(&manifest_to_bytes);
    let expected_hash_hex = hex::encode(expected_hash.as_ref());

    let bundle_json: Value =
        json::from_slice(&fs::read(&bundle_path).expect("read bundle")).expect("parse bundle json");
    assert_eq!(
        bundle_json.get("uaid").and_then(Value::as_str),
        Some(expected_uaid.as_str()),
        "bundle UAID mismatch"
    );
    assert_eq!(
        bundle_json.get("dataspace_id").and_then(Value::as_u64),
        Some(expected_dataspace),
        "bundle dataspace mismatch"
    );
    assert_eq!(
        bundle_json.get("manifest_hash").and_then(Value::as_str),
        Some(expected_hash_hex.as_str()),
        "bundle hash mismatch"
    );
    assert_eq!(
        bundle_json.get("notes").and_then(Value::as_str),
        Some("cli-smoke"),
        "notes field missing"
    );
    assert_eq!(
        bundle_json
            .get("artifacts")
            .and_then(|value| value.get("manifest_json"))
            .and_then(Value::as_str),
        Some("manifest.json"),
        "artifact manifest reference mismatch"
    );
}

mod torii_mock_support {
    use std::{
        env, fmt, fs,
        io::{self, BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use norito::json;
    use url::Url;

    const MOCK_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

    #[derive(Debug)]
    pub enum SpawnError {
        PythonUnavailable,
        PermissionDenied,
        Io(io::Error),
        Setup(String),
    }

    impl fmt::Display for SpawnError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                SpawnError::PythonUnavailable => write!(f, "python interpreter not found"),
                SpawnError::PermissionDenied => {
                    write!(
                        f,
                        "mock server cannot bind to localhost in this environment"
                    )
                }
                SpawnError::Io(err) => write!(f, "{err}"),
                SpawnError::Setup(msg) => write!(f, "{msg}"),
            }
        }
    }

    impl From<io::Error> for SpawnError {
        fn from(err: io::Error) -> Self {
            SpawnError::Io(err)
        }
    }

    pub struct ToriiMockProcess {
        child: std::process::Child,
        base_url: String,
        stdout_thread: Option<std::thread::JoinHandle<()>>,
    }

    impl ToriiMockProcess {
        pub fn spawn() -> Result<Self, SpawnError> {
            match TcpListener::bind(("127.0.0.1", 0)) {
                Ok(listener) => drop(listener),
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    return Err(SpawnError::PermissionDenied);
                }
                Err(_) => {}
            }
            let workspace_dir = super::workspace_root();
            let script_path = workspace_dir.join("python/iroha_torii_client/mock.py");
            let module = "iroha_torii_client.mock";
            let mut last_error: Option<io::Error> = None;
            for candidate in ["python3", "python"] {
                let mut cmd = Command::new(candidate);
                if script_path.is_file() {
                    cmd.arg(&script_path);
                } else {
                    cmd.arg("-m").arg(module);
                }
                cmd.arg("--stdio")
                    .env("PYTHONUNBUFFERED", "1")
                    .env("PYTHONPATH", python_path_env(&workspace_dir))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit());
                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(err) => return Err(SpawnError::Io(err)),
                };
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| SpawnError::Setup("missing stdout pipe".into()))?;
                let (line_tx, line_rx) = mpsc::channel();
                let startup_thread = thread::spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let result = reader.read_line(&mut line).map(|read| (read, line, reader));
                    let _ = line_tx.send(result);
                });
                match line_rx.recv_timeout(MOCK_STARTUP_TIMEOUT) {
                    Ok(Ok((0, _, _))) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = startup_thread.join();
                        last_error = Some(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "torii mock exited early",
                        ));
                    }
                    Ok(Ok((_, line, reader))) => {
                        let _ = startup_thread.join();
                        let base_url = match parse_base_url(line.trim()) {
                            Ok(base_url) => base_url,
                            Err(err) => {
                                let _ = child.kill();
                                let _ = child.wait();
                                return Err(err);
                            }
                        };
                        let stdout_thread = thread::spawn(move || {
                            let mut reader = reader;
                            let mut sink = io::sink();
                            let _ = io::copy(&mut reader, &mut sink);
                        });
                        return Ok(Self {
                            child,
                            base_url,
                            stdout_thread: Some(stdout_thread),
                        });
                    }
                    Ok(Err(err)) => {
                        let _ = startup_thread.join();
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(SpawnError::Io(err));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = startup_thread.join();
                        return Err(SpawnError::Setup(format!(
                            "torii mock did not announce base_url within {MOCK_STARTUP_TIMEOUT:?}"
                        )));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = startup_thread.join();
                        return Err(SpawnError::Setup(
                            "torii mock startup reader stopped before base_url".into(),
                        ));
                    }
                }
            }
            if let Some(err) = last_error {
                return Err(SpawnError::Io(err));
            }
            Err(SpawnError::PythonUnavailable)
        }

        pub fn base_url(&self) -> &str {
            &self.base_url
        }
    }

    impl Drop for ToriiMockProcess {
        fn drop(&mut self) {
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
            if let Some(handle) = self.stdout_thread.take() {
                let _ = handle.join();
            }
        }
    }

    pub struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub fn new(prefix: &str) -> io::Result<Self> {
            let mut path = std::env::temp_dir();
            let unique = format!(
                "{prefix}_{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            );
            path.push(unique);
            fs::create_dir(&path)?;
            Ok(Self { path })
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    pub fn write_client_config(path: &Path, base_url: &str) -> io::Result<()> {
        let torii_url = format!("{}/", base_url.trim_end_matches('/'));
        let contents = format!(
            "chain = \"00000000-0000-0000-0000-000000000000\"\n\
torii_url = \"{torii_url}\"\n\
\n\
[basic_auth]\n\
web_login = \"mad_hatter\"\n\
password = \"ilovetea\"\n\
\n\
[account]\n\
domain = \"wonderland.universal\"\n\
public_key = \"ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03\"\n\
private_key = \"{private_key}\"\n",
            private_key = super::ALICE_PRIVATE_KEY,
        );
        fs::write(path, contents)
    }

    fn post_mock_config(base_url: &str, endpoint: &str, config: &json::Value) -> io::Result<()> {
        let base =
            Url::parse(base_url).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        let target = base
            .join(endpoint)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        let host = target
            .host_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing host"))?;
        let port = target.port_or_known_default().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing port for mock server")
        })?;
        let path = target.path().to_string();
        let body =
            json::to_vec(config).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;

        let mut stream = TcpStream::connect((host, port))?;
        stream.set_read_timeout(Some(MOCK_STARTUP_TIMEOUT))?;
        stream.set_write_timeout(Some(MOCK_STARTUP_TIMEOUT))?;
        write!(
            stream,
            "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            path,
            host,
            port,
            body.len()
        )?;
        stream.write_all(&body)?;
        stream.flush()?;

        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        if !(response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200")) {
            return Err(io::Error::other(format!("mock config failed: {response}")));
        }
        Ok(())
    }

    pub fn configure_governance(base_url: &str, config: &json::Value) -> io::Result<()> {
        post_mock_config(base_url, "__mock__/gov/config", config)
    }

    pub fn configure_pipeline(base_url: &str, config: &json::Value) -> io::Result<()> {
        post_mock_config(base_url, "__mock__/pipeline/config", config)
    }

    pub fn configure_accounts(base_url: &str, config: &json::Value) -> io::Result<()> {
        post_mock_config(base_url, "__mock__/accounts/config", config)
    }

    pub fn configure_sumeragi(base_url: &str, config: &json::Value) -> io::Result<()> {
        post_mock_config(base_url, "__mock__/sumeragi/config", config)
    }

    fn python_path_env(root: &Path) -> String {
        let dir_str = root.join("python").to_string_lossy().into_owned();
        match env::var("PYTHONPATH") {
            Ok(existing) if !existing.is_empty() => format!("{dir_str}:{existing}"),
            _ => dir_str,
        }
    }

    fn parse_base_url(line: &str) -> Result<String, SpawnError> {
        let value: json::Value = json::from_str(line).map_err(|err| {
            SpawnError::Setup(format!("mock server announced invalid JSON: {err}"))
        })?;
        value
            .get("base_url")
            .and_then(json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SpawnError::Setup("mock server did not report base_url".into()))
    }
}
