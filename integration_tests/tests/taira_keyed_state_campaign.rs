//! Four-peer rehearsal of Taira's two certified keyed State steps.
//!
//! A network's identity is its genesis header hash, so a local network can never pass the release's
//! deployment check. This runs against a campaign daemon that differs from the release only in that
//! check (`specs/runtime/taira_keyed_state_v1.md`), named by `TEST_NETWORK_BIN_IROHAD`. Four peers
//! start at the baseline, take the real certified repair and the certified Time and Ironwood
//! activation, and stand where Taira stands. Then each keyed State step goes through the real
//! signing tool, the validators' own attestations and the block start at its effective height. A
//! stopped seat's store first rehearses both steps, and the certified steps must select what the
//! rehearsal selected. One peer sits out the cutover and catches up. The stopped store then holds a
//! keyed snapshot below its tip, which this release restores and replays, and which the release
//! that follows must restore too. No peer is configured differently from another.

#[path = "taira_time_ironwood_campaign.rs"]
mod time_ironwood;

use std::{
    collections::BTreeSet,
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::{
    binary_resolver::iroha_program,
    process::{output_with_timeout, process_timeout},
    sandbox,
};
use iroha::{
    blocking::Client,
    data_model::{account::Account, isi::Register, prelude::*},
};
use iroha_crypto::ExposedPrivateKey;
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetDefinition},
    isi::{InstructionBox, decode_instruction_from_pair},
    runtime::{
        definition::RootSelectionV1,
        keyed_state::profile_id,
        lifecycle::{ChangeSetStatusV1, ChangeSetV1, SelectionTransitionV1},
    },
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer};
use iroha_test_samples::ALICE_ID;
use norito::json::{self, Value};
use time_ironwood::{
    account, applied, apply_repair, asset_definition, committee, fee, pinned, printed, record,
    schedule_activation, selection_id, signer, tick, tip, unix_ms, upgrades, wait_until,
};

/// Current synthetic composition pinned by Core's keyed State activation tests.
const TIME_IRONWOOD_SELECTION: &str =
    "b343b344b90f6adf8b93146411a58c0abbd70deb26ec56064bc71be333126591";
/// Daemon of the release that follows this one, for the cross-version leg. Its `--check-replay`
/// must restore the keyed snapshot this network wrote and reproduce the block above it.
const SUCCESSOR_ENV: &str = "TAIRA_KEYED_STATE_CAMPAIGN_SUCCESSOR_IROHAD";
/// Execution pool every seat runs the cutover with: 2 GiB, raised from the 1 GiB default in the
/// restart that installs the release (`specs/runtime/taira_keyed_state_v1.md`).
const CUTOVER_POOL_BYTES: i64 = 2 * 1024 * 1024 * 1024;
/// Committed policy payloads this release must never write: the release that follows decodes
/// another layout for the first.
const UNWRITTEN_PARAMETERS: [&str; 2] = ["pipeline_validity_policy_v1", "zk_validity_policy_v1"];

/// Run one `iroha taira keyed-state` operation.
fn signing_tool(operation: &str, arguments: &[String]) -> Result<String> {
    let mut command = iroha_program()?.command()?;
    command
        .args(["taira", "keyed-state", operation])
        .args(arguments);
    let output = output_with_timeout(command, process_timeout())?;
    ensure!(
        output.status.success(),
        "{operation} failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn selection(peer: &NetworkPeer) -> Result<RootSelectionV1> {
    Ok(json::from_json(&json::to_json(
        &upgrades(peer)?["selection"],
    )?)?)
}

/// The identities of the custom parameters this chain has committed.
fn custom_parameters(client: &Client) -> Result<BTreeSet<String>> {
    Ok(client
        .client()
        .get_parameters()?
        .custom()
        .keys()
        .map(ToString::to_string)
        .collect())
}

struct Step {
    effective_height: u64,
    change_set: String,
    successor: String,
    /// The change set the tool drafted and the validators signed.
    drafted: ChangeSetV1,
    instruction: InstructionBox,
}

/// One drafted change set, as the tool wrote and described it.
struct Drafted {
    path: PathBuf,
    pin: String,
    step: String,
}

fn draft(
    network: &Network,
    directory: &Path,
    name: &str,
    selection: &RootSelectionV1,
    effective_height: u64,
    after_kernel_adoption: bool,
) -> Result<Drafted> {
    let (selection_path, selection_pin) = pinned(
        directory,
        &format!("{name}-selection.json"),
        &json::to_vec(selection)?,
    )?;
    let path = directory.join(format!("{name}-change-set.json"));
    let mut arguments = vec![
        "--network-id".to_owned(),
        network.network_id().to_string(),
        "--effective-height".into(),
        effective_height.to_string(),
        "--selection-json".into(),
        selection_path.display().to_string(),
        "--selection-blake3-hex".into(),
        selection_pin,
        "--qualification-hex".into(),
        hex::encode([0x62; 32]),
        "--output".into(),
        path.display().to_string(),
    ];
    if after_kernel_adoption {
        arguments.push("--after-kernel-adoption".into());
    }
    let printed_lines = signing_tool("draft-change-set", &arguments)?;
    Ok(Drafted {
        path,
        pin: printed(&printed_lines, "change_set_blake3_hex")?,
        step: printed(&printed_lines, "step")?,
    })
}

/// Draft, sign and assemble the next step through the tool real signing uses.
fn certify(network: &Network, client: &Client, name: &str, expected: &str) -> Result<Step> {
    let store = network.peers()[0].kura_store_dir();
    let directory = store
        .parent()
        .ok_or_else(|| eyre!("the first peer has no private test directory"))?
        .join(format!("keyed-state-{name}-signing-public"));
    fs::create_dir(&directory).wrap_err("create fresh public signing evidence directory")?;
    let directory = directory.as_path();
    eprintln!("campaign: public signing originals {}", directory.display());
    let private_keys = tempfile::tempdir()?;
    let roster = committee(network)?;
    let effective_height = tip(client)? + 12;
    let drafted = draft(
        network,
        directory,
        name,
        &selection(&network.peers()[0])?,
        effective_height,
        false,
    )?;
    ensure!(
        drafted.step == expected,
        "the tool drafted {}",
        drafted.step
    );
    let (roster_path, roster_pin) = pinned(directory, "roster.json", &json::to_vec(&roster)?)?;
    let context = vec![
        "--chain-id".to_owned(),
        network.chain_id().to_string(),
        "--network-id".into(),
        network.network_id().to_string(),
        "--operation-id-hex".into(),
        hex::encode([0x63; 32]),
        "--notice-blocks".into(),
        "1".into(),
        "--notice-ms".into(),
        "0".into(),
        "--notice-approval-cushion-ms".into(),
        "0".into(),
        "--expires-at-unix-ms".into(),
        (unix_ms()? + 3_600_000).to_string(),
        "--authorization-digest-hex".into(),
        hex::encode([0x66; 32]),
        "--release-digest-hex".into(),
        hex::encode([0x64; 32]),
        "--source-closure-digest-hex".into(),
        hex::encode([0x65; 32]),
        "--change-set-json".into(),
        drafted.path.display().to_string(),
        "--change-set-blake3-hex".into(),
        drafted.pin,
        "--roster".into(),
        roster_path.display().to_string(),
        "--roster-blake3-hex".into(),
        roster_pin,
    ];
    let draft_path = directory.join("draft.to");
    let prepared = signing_tool(
        "prepare",
        &[
            context.as_slice(),
            &["--output".into(), draft_path.display().to_string()],
        ]
        .concat(),
    )?;
    let reviewed = [
        context.as_slice(),
        &[
            "--draft".into(),
            draft_path.display().to_string(),
            "--draft-blake3-hex".into(),
            printed(&prepared, "draft_blake3_hex")?,
        ],
    ]
    .concat();
    let mut share_arguments = Vec::new();
    for (seat, peer) in roster.iter().enumerate() {
        let key_path = private_keys.path().join(format!("{seat}.key"));
        let secret = ExposedPrivateKey(signer(network, peer)?.private_key().clone())
            .try_to_multihash_string()?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        std::io::Write::write_all(&mut options.open(&key_path)?, secret.as_bytes())?;
        let share = directory.join(format!("{seat}.share"));
        signing_tool(
            "sign",
            &[
                reviewed.as_slice(),
                &[
                    "--signer-index".into(),
                    seat.to_string(),
                    "--private-key-file".into(),
                    key_path.display().to_string(),
                    "--output".into(),
                    share.display().to_string(),
                ],
            ]
            .concat(),
        )?;
        share_arguments.push("--signature".to_owned());
        share_arguments.push(share.display().to_string());
    }
    let instruction_path = directory.join("instruction.json");
    signing_tool(
        "assemble",
        &[
            reviewed.as_slice(),
            share_arguments.as_slice(),
            &["--output".into(), instruction_path.display().to_string()],
        ]
        .concat(),
    )?;
    let mut instructions: Vec<InstructionBox> =
        json::from_slice(&fs::read(&instruction_path)?).wrap_err("assembled instruction")?;
    ensure!(instructions.len() == 1, "exactly one instruction");
    let change_set = printed(&prepared, "change_set_id")?;
    let drafted: ChangeSetV1 = json::from_slice(&fs::read(&drafted.path)?)?;
    Ok(Step {
        effective_height,
        change_set,
        successor: drafted.successor.to_string(),
        drafted,
        instruction: instructions.remove(0),
    })
}

/// Submit the certified schedule and require that it selected nothing.
fn schedule(network: &Network, client: &Client, step: &Step, predecessor: &str) -> Result<()> {
    applied(client, step.instruction.clone()).wrap_err("the signed schedule")?;
    let scheduled = record(&network.peers()[0], &step.change_set)?
        .ok_or_else(|| eyre!("the schedule recorded nothing"))?;
    ensure!(
        scheduled.status == ChangeSetStatusV1::Scheduled,
        "scheduling selects nothing"
    );
    ensure!(
        selection_id(&network.peers()[0])? == predecessor,
        "scheduling selects nothing"
    );
    // The same certificate is the ordinary unbound envelope from now on.
    ensure!(
        client
            .submit(step.instruction.clone(), fee())
            .and_then(|hash| client.wait_for_transaction_applied(
                hash,
                iroha::client::TransactionWaitOptions::default()
            ))
            .is_err(),
        "a scheduled step cannot be scheduled again"
    );
    Ok(())
}

/// Each validator's own node decides support and signs; the operator only relays it. The record
/// lists all four once the first peer has applied the last relayed attestation.
fn attest_everywhere(network: &Network, change_set: &str) -> Result<()> {
    for peer in network.peers() {
        let client = peer.client();
        // The peer drafts only for a change set its own State has scheduled.
        wait_until(
            "the scheduled record on the attesting peer",
            Duration::from_secs(120),
            || Ok(record(peer, change_set).is_ok_and(|record| record.is_some())),
        )?;
        let draft = client
            .client()
            .post_runtime_attest_upgrade_json(change_set)
            .wrap_err("the node drafts its attestation")?;
        let [drafted] = draft["tx_instructions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        else {
            return Err(eyre!("the node did not draft exactly one instruction"));
        };
        let wire_id = drafted["wire_id"]
            .as_str()
            .ok_or_else(|| eyre!("the draft has no wire ID"))?;
        let payload = hex::decode(
            drafted["payload_hex"]
                .as_str()
                .ok_or_else(|| eyre!("the draft has no payload"))?,
        )?;
        applied(&client, decode_instruction_from_pair(wire_id, &payload)?)
            .wrap_err("the attestation")?;
    }
    wait_until(
        "all four attestations in the record",
        Duration::from_secs(120),
        || {
            Ok(record(&network.peers()[0], change_set)?
                .is_some_and(|record| record.attestations.len() == 4))
        },
    )
}

fn reach(client: &Client, height: u64) -> Result<()> {
    wait_until(
        "the effective height",
        Duration::from_secs(240),
        || -> Result<bool> {
            if tip(client)? >= height {
                return Ok(true);
            }
            tick(client)?;
            Ok(false)
        },
    )
}

fn activated_everywhere(peers: &[&NetworkPeer], step: &Step) -> Result<()> {
    for peer in peers {
        // A peer's selection changes when it has applied the block at the effective height.
        wait_until(
            "the effective height on every running peer",
            Duration::from_secs(120),
            || Ok(tip(&peer.client())? >= step.effective_height),
        )?;
        ensure!(
            selection_id(peer)? == step.successor,
            "every running peer selects the successor at the block start"
        );
        let activated =
            record(peer, &step.change_set)?.ok_or_else(|| eyre!("the record disappeared"))?;
        ensure!(
            activated.status == ChangeSetStatusV1::Activated(step.effective_height),
            "activation is recorded at its height, not {:?}",
            activated.status
        );
    }
    Ok(())
}

/// Every peer's certified block at `height`: the same header and the same certified execution,
/// State roots included. Peers may hold different valid certificates of that one block, so the
/// result-bearing frames are not compared byte for byte.
fn same_certified_block(network: &Network, height: u64) -> Result<()> {
    let genesis = network.genesis().0;
    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&genesis)?
        .sumeragi_context
        .root_scope;
    let mut seen = None;
    for peer in network.peers() {
        let proof = peer
            .client()
            .client()
            .get_sumeragi_finality_proof(NonZeroU64::new(height).unwrap(), root_scope)?;
        let decoded = proof.decode_checked(root_scope.into())?;
        let certified = (proof.block_header.hash(), *decoded.execution());
        if let Some(previous) = &seen {
            ensure!(
                previous == &certified,
                "peers certified different blocks at height {height}: {previous:?} and \
                 {certified:?}"
            );
        } else {
            seen = Some(certified);
        }
    }
    Ok(())
}

/// Heights of the snapshots this peer's current run reported writing.
fn snapshot_heights(peer: &NetworkPeer) -> Result<Vec<u64>> {
    let path = peer
        .latest_stdout_log_path()
        .ok_or_else(|| eyre!("the peer has no stdout log"))?;
    let log = fs::read_to_string(&path)?;
    Ok(log
        .lines()
        .filter(|line| line.contains("Successfully created a snapshot of state"))
        .filter_map(|line| {
            // The terminal log colors its fields: drop each escape sequence before the digits.
            let mut plain = String::new();
            let mut escaped = false;
            for character in line.chars() {
                match character {
                    '\u{1b}' => escaped = true,
                    'm' if escaped => escaped = false,
                    _ if !escaped => plain.push(character),
                    _ => {}
                }
            }
            let digits: String = plain
                .split("at_height")
                .nth(1)?
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .collect())
}

/// Run `--check-replay` of `daemon`, with `continuation`, on a stopped peer's store and return
/// the report it printed.
fn check_replay(daemon: &Path, peer: &NetworkPeer, continuation: &[&str]) -> Result<Value> {
    let store = peer.kura_store_dir();
    let directory = store
        .parent()
        .ok_or_else(|| eyre!("the peer has no directory"))?;
    let config = (1..=16)
        .rev()
        .map(|run| directory.join(format!("run-{run}-config.toml")))
        .find(|path| path.is_file())
        .ok_or_else(|| eyre!("the peer wrote no configuration"))?;
    let mut command = Command::new(daemon);
    command
        .arg("--config")
        .arg(&config)
        .arg("--check-replay")
        .args(continuation)
        .env("KURA_STORE_DIR", &store)
        .env("IROHA_SKIP_BIND_CHECKS", "1")
        .current_dir(directory);
    let output = command.output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let report = text
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .ok_or_else(|| {
            eyre!(
                "{} printed no report (status {}): {}",
                daemon.display(),
                output.status,
                String::from_utf8_lossy(&output.stderr),
            )
        })?;
    let report: Value = json::from_json(report)?;
    ensure!(
        output.status.success(),
        "{} did not reproduce the store: {report:?}",
        daemon.display(),
    );
    Ok(report)
}

#[test]
#[ignore = "needs the campaign daemon named by TEST_NETWORK_BIN_IROHAD; see specs/runtime/taira_keyed_state_v1.md"]
#[allow(clippy::too_many_lines)]
fn four_peers_take_both_keyed_state_steps_and_keep_a_restorable_keyed_snapshot() -> Result<()> {
    iroha_test_network::init_instruction_registry();
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = ALICE_ID.clone();
    fees.base_fee = "0".parse()?;
    fees.per_byte_fee = "0".parse()?;
    fees.per_instruction_fee = "0".parse()?;
    fees.per_gas_unit_fee = "0".parse()?;
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(1))
        // Seats write periodic snapshots; a keyed one below the tip is what a later release
        // restores. Every seat takes the cutover with the execution pool the transition
        // prescribes: the cutover block holds two complete images of State in it.
        .with_config_layer(|layer| {
            layer
                .write(["snapshot", "mode"], "read_write")
                .write(["snapshot", "create_every_ms"], 2_000_i64)
                .write(["pipeline", "ivm_execution_max_bytes"], CUTOVER_POOL_BYTES);
        })
        .with_genesis_instruction(SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom(fees.into_custom_parameter()?),
        ));
    for seed in 1..=5 {
        builder = builder.with_genesis_instruction(Register::account(Account::new(account(seed))));
    }
    let (network, rt) = sandbox::start_network_blocking_or_skip(builder, "taira_keyed_state")?
        .ok_or_else(|| eyre!("the campaign requires real localhost sockets"))?;
    rt.block_on(network.ensure_blocks(1))?;
    let client = network.peers()[0].client();
    let all: Vec<&NetworkPeer> = network.peers().iter().collect();

    // Stand where Taira stands: the real repair, then the certified Time and Ironwood activation.
    applied(
        &client,
        Register::asset_definition(AssetDefinition::numeric(
            asset_definition()?,
            "Ironwood campaign".to_owned(),
            AssetBalancePolicy::Global,
            Some(DomainId::try_new("wonderland", "universal")?),
        ))
        .into(),
    )
    .wrap_err("the campaign asset")?;
    apply_repair(&network, &client)?;
    let activation = schedule_activation(&network, &client)?;
    attest_everywhere(&network, &activation.change_set)?;
    reach(&client, activation.effective_height)?;
    ensure!(
        activation.successor == TIME_IRONWOOD_SELECTION,
        "the activation selected {}",
        activation.successor
    );
    wait_until(
        "Taira's selection on every peer",
        Duration::from_secs(120),
        || {
            for peer in network.peers() {
                if selection_id(peer)? != TIME_IRONWOOD_SELECTION {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    )?;
    let daemon = PathBuf::from(
        std::env::var_os("TEST_NETWORK_BIN_IROHAD")
            .ok_or_else(|| eyre!("TEST_NETWORK_BIN_IROHAD names the campaign daemon"))?,
    );

    // Before anything is scheduled, a stopped seat's store rehearses both steps in a discarded
    // overlay. The certified steps below must select what the rehearsal selected.
    let rehearsed = &network.peers()[3];
    rt.block_on(rehearsed.shutdown());
    let rehearsal = check_replay(&daemon, rehearsed, &["--rehearse-taira-keyed-state"])
        .wrap_err("the copied-State rehearsal")?;
    let layers: Vec<_> = network.config_layers_for_peer(rehearsed).collect();
    rt.block_on(rehearsed.start_checked(layers.iter(), None))?;
    wait_until(
        "the rehearsed peer to serve Taira's selection again",
        Duration::from_secs(300),
        || Ok(selection_id(rehearsed).is_ok_and(|id| id == TIME_IRONWOOD_SELECTION)),
    )?;
    let rehearsal = &rehearsal["rehearsal"];
    let rehearsed_steps = rehearsal["steps"]
        .as_array()
        .ok_or_else(|| eyre!("the rehearsal reported no steps: {rehearsal:?}"))?;
    ensure!(
        rehearsed_steps
            .iter()
            .map(|step| (step["step"].as_str(), step["activated"].as_bool()))
            .eq([
                (Some("kernel_adoption"), Some(true)),
                (Some("profile_cutover"), Some(true)),
            ]),
        "the rehearsal did not take both steps: {rehearsed_steps:?}"
    );
    ensure!(
        rehearsal["keyed_selected"].as_bool() == Some(true)
            && rehearsal["capture"]["second_capture_matches"].as_bool() == Some(true)
            && rehearsal["state_published"].as_bool() == Some(false),
        "the rehearsal did not capture the keyed State twice: {rehearsal:?}"
    );
    eprintln!(
        "campaign: rehearsal root {} over {} rows, captures {} ms and {} ms, pool {:?}",
        rehearsal["capture"]["keyed_state_root"]
            .as_str()
            .unwrap_or("?"),
        rehearsal["capture"]["rows"].as_u64().unwrap_or(0),
        rehearsal["capture"]["first_capture_ms"]
            .as_u64()
            .unwrap_or(0),
        rehearsal["capture"]["second_capture_ms"]
            .as_u64()
            .unwrap_or(0),
        rehearsal["capture"]["execution_pool"],
    );
    let rehearsed_successor = |index: usize| {
        rehearsed_steps[index]["successor"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| eyre!("the rehearsal named no successor"))
    };
    let synchronized = |what: &str| {
        wait_until(what, Duration::from_secs(180), || {
            let height = tip(&client)?;
            for peer in network.peers() {
                if tip(&peer.client())? < height {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    };
    synchronized("every peer at the tip before the adoption")?;

    let committed_before = custom_parameters(&client)?;
    eprintln!("campaign: custom parameters {committed_before:?}");
    for name in UNWRITTEN_PARAMETERS {
        ensure!(
            !committed_before.contains(name),
            "the network starts with {name}, which Taira does not carry"
        );
    }
    eprintln!(
        "campaign: Time and Ironwood selected at height {}",
        activation.effective_height
    );

    // Both plans can be drafted before the adoption activates.
    let taira = selection(&network.peers()[0])?;
    let ahead_directory = tempfile::tempdir()?;
    let ahead = draft(
        &network,
        ahead_directory.path(),
        "ahead",
        &taira,
        tip(&client)? + 40,
        true,
    )?;
    ensure!(
        ahead.step == "profile_cutover",
        "drafted {} ahead",
        ahead.step
    );

    // Step one: the kernel adoption. The World commitment, services and storage stay.
    let adoption = certify(&network, &client, "kernel-adoption", "kernel_adoption")?;
    schedule(&network, &client, &adoption, TIME_IRONWOOD_SELECTION)?;
    attest_everywhere(&network, &adoption.change_set)?;
    reach(&client, adoption.effective_height)?;
    activated_everywhere(&all, &adoption)?;
    same_certified_block(&network, adoption.effective_height)?;
    let adopted = selection(&network.peers()[0])?;
    let [SelectionTransitionV1::SetKernel(kernel)] = adoption.drafted.transitions.as_slice() else {
        return Err(eyre!("the adoption is one kernel change"));
    };
    let mut expected = taira.clone();
    expected.kernel = *kernel;
    ensure!(
        adopted == expected && adopted.kernel != taira.kernel,
        "the adoption changes the kernel alone"
    );
    ensure!(
        adoption.successor == rehearsed_successor(0)?,
        "the certified adoption selected what the rehearsal selected"
    );
    eprintln!(
        "campaign: kernel adoption {} activated at height {}",
        adoption.change_set, adoption.effective_height
    );

    // A direct grant of the name the cutover activates would make the cutover lapse. The rehearsal
    // activated the cutover on a seat's complete State, so no account holds one: it reports such a
    // grant as the cutover's lapse reason.
    synchronized("every peer at the tip before the cutover")?;

    // Step two: the profile cutover. One peer sits it out; three carry the chain to the height.
    let cutover = certify(&network, &client, "profile-cutover", "profile_cutover")?;
    schedule(&network, &client, &cutover, &adoption.successor)?;
    attest_everywhere(&network, &cutover.change_set)?;
    let restarted = &network.peers()[3];
    rt.block_on(restarted.shutdown());
    let started = std::time::Instant::now();
    reach(&client, cutover.effective_height)?;
    eprintln!(
        "campaign: three peers passed the cutover height after {:?}",
        started.elapsed()
    );
    let running: Vec<&NetworkPeer> = network.peers().iter().take(3).collect();
    activated_everywhere(&running, &cutover)?;
    let keyed = selection(&network.peers()[0])?;
    ensure!(
        keyed.commitment_profile == profile_id(),
        "the keyed profile is selected"
    );
    ensure!(
        keyed.kernel == adopted.kernel,
        "the cutover keeps the kernel"
    );
    ensure!(
        cutover.successor == rehearsed_successor(1)?,
        "the certified cutover selected what the rehearsal selected"
    );
    let mut installed = cutover
        .drafted
        .transitions
        .iter()
        .filter_map(|transition| match transition {
            SelectionTransitionV1::InstallStorage(id) => Some(id),
            _ => None,
        })
        .peekable();
    ensure!(
        installed.peek().is_some()
            && installed.all(|id| keyed.installed_storage.binary_search(id).is_ok()),
        "every State-level owner the cutover installs is installed"
    );

    // The chain does not stall on keyed State: later blocks keep committing.
    let after_cutover = cutover.effective_height + 3;
    reach(&client, after_cutover)?;

    // The peer that sat out loads the old store, executes the cutover block itself and agrees.
    let layers: Vec<_> = network.config_layers_for_peer(restarted).collect();
    rt.block_on(restarted.start_checked(layers.iter(), None))?;
    wait_until(
        "the restarted peer to select the keyed successor",
        Duration::from_secs(300),
        || Ok(selection_id(restarted).is_ok_and(|id| id == cutover.successor)),
    )?;
    same_certified_block(&network, cutover.effective_height)?;
    same_certified_block(&network, after_cutover)?;
    eprintln!(
        "campaign: profile cutover {} activated at height {}",
        cutover.change_set, cutover.effective_height
    );

    // Nothing wrote a policy payload the release that follows cannot decode, and the committed
    // parameter set is the one the chain started with.
    let committed_after = custom_parameters(&client)?;
    for name in UNWRITTEN_PARAMETERS {
        ensure!(
            !committed_after.contains(name),
            "{name} was written by the transition"
        );
    }
    ensure!(
        committed_after == committed_before,
        "the two steps changed the committed parameters: {committed_before:?} became \
         {committed_after:?}"
    );

    // A periodic keyed snapshot at or above the cutover, then one more certified block.
    let keeper = &network.peers()[0];
    let mut snapshot_height = 0;
    wait_until("a keyed snapshot", Duration::from_secs(180), || {
        tick(&client)?;
        snapshot_height = snapshot_heights(keeper)?
            .into_iter()
            .filter(|height| *height >= cutover.effective_height)
            .max()
            .unwrap_or(0);
        Ok(snapshot_height != 0)
    })?;
    reach(&client, snapshot_height + 2)?;
    let final_height = tip(&client)?;
    wait_until(
        "the last block on every peer",
        Duration::from_secs(180),
        || {
            for peer in network.peers() {
                if tip(&peer.client())? < final_height {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    )?;
    same_certified_block(&network, final_height)?;

    // The stopped store restores a keyed snapshot and reproduces the certified blocks above it:
    // with this release, and with the release that follows when it is named.
    rt.block_on(keeper.shutdown());
    let mut daemons = vec![("this release", daemon)];
    if let Some(successor) = std::env::var_os(SUCCESSOR_ENV) {
        daemons.push(("the successor release", PathBuf::from(successor)));
    }
    for (name, daemon) in &daemons {
        let report =
            check_replay(daemon, keeper, &[]).wrap_err_with(|| format!("{name} replay"))?;
        let start = report["start"]["height"].as_u64().unwrap_or(0);
        let replayed_to = report["replayed_to"].as_u64().unwrap_or(0);
        let durable = report["tip_height"].as_u64().unwrap_or(0);
        eprintln!(
            "campaign: {name} restored at {start} ({}) and replayed to {replayed_to} of {durable}",
            report["start"]["source"].as_str().unwrap_or("?"),
        );
        ensure!(
            report["outcome"].as_str() == Some("matched"),
            "{name}: {report:?}"
        );
        ensure!(
            start >= cutover.effective_height,
            "{name} did not restore a keyed snapshot: it started at {start}"
        );
        ensure!(
            replayed_to == durable && durable > start,
            "{name} reproduced no certified block above the snapshot"
        );
    }
    eprintln!(
        "campaign: passed, tip {final_height}, keyed successor {}, store {}",
        cutover.successor,
        keeper.kura_store_dir().display(),
    );
    Ok(())
}

#[cfg(unix)]
#[path = "taira_keyed_state_campaign/parliament.rs"]
mod parliament;
