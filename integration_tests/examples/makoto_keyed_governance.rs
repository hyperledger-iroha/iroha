//! Exercise both governed keyed-State change sets on four disposable Rust validators.
//! Retain public schedule, certified block and stopped replay evidence.
//!
//! By default the fixture proposes the kernel adoption to Parliament. Only a Parliament
//! schedule permits attestations and the next governed change set. With `signed-genesis` it
//! founds a new root whose own signed genesis scheduled both changes ([`founding`]).
use eyre::{Result, WrapErr, ensure, eyre};
use integration_tests::{process::output_with_timeout, sync::published_snapshot_height};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    governance::types::{GovernanceAttemptStatusV1, ParliamentBody},
    runtime::{
        keyed_state::{PROFILE_NAME as ADDITION, profile_id},
        lifecycle::SelectionTransitionV1,
    },
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier},
};
use iroha_test_network::{Network, NetworkBuilder, PeerLifecycleEvent, Program};
use iroha_torii_shared::parliament_api::ParliamentDecisionModeProjectionV1;
use norito::json;
use replay::CertifiedTip;
use std::{
    fs,
    num::NonZeroU64,
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

#[path = "makoto_keyed_governance/founding.rs"]
mod founding;
#[path = "../tests/support/governed_activation.rs"]
pub mod harness;
#[path = "makoto_keyed_governance/replay.rs"]
mod replay;

/// Certified blocks each stopped validator must reproduce above its keyed snapshot.
const SUCCESSORS: u64 = 3;

/// Who authorizes the two change sets of this run.
enum Authority {
    /// Parliament, on a baseline root. The attempt stays open without a binding ballot.
    Parliament,
    /// The founding key of a new root, in its original signed genesis.
    SignedGenesis(founding::Plan),
}

impl Authority {
    fn select(argument: Option<&std::ffi::OsStr>, evidence: &[u8]) -> Result<Self> {
        match argument.map(|value| value.to_str()) {
            None => Ok(Self::Parliament),
            Some(Some("signed-genesis")) => Ok(Self::SignedGenesis(founding::Plan::new(evidence)?)),
            Some(_) => Err(eyre!("the only other authority is signed-genesis")),
        }
    }
}

#[test]
fn only_the_named_founding_authority_replaces_parliament() {
    let select = |value: Option<&str>| Authority::select(value.map(AsRef::as_ref), b"evidence");
    assert!(matches!(select(None), Ok(Authority::Parliament)));
    assert!(matches!(
        select(Some("signed-genesis")),
        Ok(Authority::SignedGenesis(_))
    ));
    for refused in ["", "parliament", "Signed-Genesis", "signed-genesis "] {
        assert!(select(Some(refused)).is_err());
    }
}

fn retain_cuts(network: &Network, output: &Path, through: u64) -> Result<String> {
    let genesis = network.genesis().0;
    let roster = network
        .validators()
        .iter()
        .map(|p| {
            Ok(FinalityValidator {
                public_key: p
                    .bls_public_key()
                    .ok_or_else(|| eyre!("missing validator key"))?
                    .clone(),
                proof_of_possession: p
                    .bls_pop()
                    .ok_or_else(|| eyre!("missing validator possession"))?
                    .to_vec(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let by_key: std::collections::BTreeMap<_, _> = roster
        .into_iter()
        .map(|v| (v.public_key.clone(), v))
        .collect();
    let mut roster = Vec::new();
    let (epoch, scope) =
        iroha_data_model::sumeragi_finality::authenticated_genesis(&genesis)?.into_parts();
    ensure!(
        scope == SumeragiRootScope::Global,
        "expected Global fixture"
    );
    for member in &epoch.committee {
        let selected = by_key
            .get(member.validator.public_key())
            .ok_or_else(|| eyre!("genesis names another validator"))?;
        roster.push(selected.clone());
    }
    ensure!(roster.len() == 4, "unexpected genesis seats");
    fs::write(output.join("genesis.nrt"), genesis.encode_wire()?)?;
    let mut verifiers = Vec::with_capacity(4);
    for _ in 0..4 {
        verifiers.push(SumeragiFinalityVerifier::new(
            &genesis,
            network.chain_id().as_ref(),
            roster.clone(),
        )?);
    }
    let mut rows = Vec::new();
    let mut tip_hash = None;
    for height in 1..=through {
        let mut canonical = None;
        for (seat, peer) in network.validators().iter().enumerate() {
            let proof = peer.client().client().get_sumeragi_finality_proof(
                NonZeroU64::new(height).unwrap(),
                SumeragiRootScope::Global,
            )?;
            let tip = verifiers[seat].verify(&proof)?;
            ensure!(
                tip.height() == height,
                "seat {seat} returned a different height"
            );
            let cut = (tip.header().hash(), tip.result());
            if let Some(expected) = canonical {
                ensure!(cut == expected, "seat {seat} disagrees at height {height}");
            } else {
                canonical = Some(cut);
            }
            let path = output.join(format!("{height}.seat-{seat}.proof.nrt"));
            fs::write(path, norito::encode_canonical(&proof)?)?;
            if seat == 0 {
                fs::write(output.join(format!("{height}.wire")), &proof.block_wire)?;
                if height == through {
                    tip_hash = Some(hex::encode(cut.0.as_ref()));
                }
            }
            rows.push(norito::json!({"height":height,"seat":(seat as u64),
                "block":(hex::encode(cut.0.as_ref())), "result":(hex::encode(cut.1.as_bytes()))}));
        }
    }
    fs::write(output.join("certified-cuts.json"), json::to_json(&rows)?)?;
    tip_hash.ok_or_else(|| eyre!("no certified tip"))
}

/// Retain every validator's signed snapshot at the keyed `cutover`, then its certified
/// successors. The chain is idle at the cutover until each validator has published, so no
/// snapshot can already cover a successor. The stopped daemon authenticates these claims.
fn retain_keyed_history(network: &Network, output: &Path, cutover: u64) -> Result<CertifiedTip> {
    let deadline = Instant::now() + Duration::from_secs(180);
    for (seat, peer) in network.validators().iter().enumerate() {
        let snapshots = peer.kura_store_dir().join("snapshot");
        while published_snapshot_height(&snapshots)? != Some(cutover) {
            ensure!(
                Instant::now() < deadline,
                "seat {seat} published no snapshot at the keyed cut"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        replay::retain_generation(
            &snapshots,
            &output.join(format!("keyed-seat-{seat}")),
            cutover,
        )?;
    }
    let height = cutover + SUCCESSORS;
    harness::carry_to_height(
        network,
        &network.client(),
        height,
        "certified snapshot successor",
    )?;
    let hash = retain_cuts(network, output, height)?;
    Ok(CertifiedTip {
        height,
        hash,
        cutover: Some(cutover),
    })
}

/// Take both steps the signed genesis scheduled, then retain the keyed history.
fn found(network: &Network, output: &Path, plan: &founding::Plan) -> Result<CertifiedTip> {
    ensure!(
        network.validators().len() == 4,
        "four voting seats required"
    );
    let founded = plan.activate(network, output)?;
    let tip = retain_keyed_history(network, output, founded.cutover)?;
    let [kernel, keyed] = founded.change_sets;
    let receipt = norito::json!({"addition":ADDITION,"network":(network.network_id().to_string()),
        "seats":4u64,"authority":"signed-genesis","parliament_decision":false,
        "kernel_change_set":kernel,"keyed_change_set":keyed,"cutover":(founded.cutover),
        "selection":(founded.selection.to_string()),"schema":(founded.schema),
        "tip":(tip.height),"scheduled":true,"activated":true});
    fs::write(output.join("receipt.json"), json::to_json_pretty(&receipt)?)?;
    Ok(tip)
}

fn exercise(network: &Network, output: &Path, evidence: &[u8]) -> Result<CertifiedTip> {
    ensure!(
        network.validators().len() == 4,
        "four voting seats required"
    );
    let client = network.client();
    let founded = harness::runtime_view(&network.peers()[0])?;
    let height = harness::tip(&client)?;
    let effective = height + 8;
    let qualification = iroha_crypto::Hash::new(evidence);
    let drafted =
        harness::draft_on_every_validator(network, ADDITION, effective, qualification.into())?;
    ensure!(
        matches!(
            &drafted.change_set.transitions[..],
            [SelectionTransitionV1::SetKernel(_)]
        ),
        "a freshly founded baseline must draft the adoption kernel first"
    );
    fs::write(
        output.join("kernel-change-set.json"),
        json::to_json_pretty(&drafted.change_set)?,
    )?;
    let proposed = harness::propose(network, &client, drafted)?;
    let attempt = harness::open_parliament_attempt(network, &client, proposed)?;
    let unavailable = match harness::await_parliament_schedule(network, &attempt) {
        Ok(scheduled) => {
            harness::attest_on_every_validator(network, &client, &scheduled)?;
            let adopted = harness::await_activation(network, &client, scheduled)?;
            let keyed = harness::activate_addition(network, ADDITION, 8, qualification.into())?;
            ensure!(
                keyed.change_set.predecessor == adopted.change_set.successor
                    && keyed
                        .change_set
                        .transitions
                        .contains(&SelectionTransitionV1::SetCommitmentProfile(profile_id())),
                "the second approved change did not select keyed State after kernel adoption"
            );
            let cutover = keyed.change_set.effective_height;
            let tip = retain_keyed_history(network, output, cutover)?;
            let receipt = norito::json!({"addition":ADDITION,"network":(network.network_id().to_string()),
                "seats":4u64,"authority":"parliament","parliament_decision":true,
                "kernel_change_set":(hex::encode(adopted.id.0)),
                "keyed_change_set":(hex::encode(keyed.id.0)), "cutover":cutover,
                "scheduled":true,"activated":true});
            fs::write(output.join("receipt.json"), json::to_json_pretty(&receipt)?)?;
            return Ok(tip);
        }
        Err(error) => error,
    };
    ensure!(
        unavailable
            .downcast_ref::<harness::ParliamentApprovalUnavailable>()
            .is_some_and(|u| u.attempt_id == attempt.attempt_id),
        "unrelated scheduling refusal {unavailable}"
    );
    let mut refusals = Vec::new();
    for (i, peer) in network.validators().iter().enumerate() {
        let client = peer.client();
        let read = client.client().get_parliament_attempt(attempt.attempt_id)?;
        ensure!(
            read.attempt.status == GovernanceAttemptStatusV1::Active
                && read
                    .required_bodies
                    .iter()
                    .any(|b| b.body == ParliamentBody::PolicyJury
                        && matches!(
                            b.decision_mode,
                            ParliamentDecisionModeProjectionV1::HiddenBindingBallot
                        )),
            "missing binding Policy Jury"
        );
        fs::write(
            output.join(format!("attempt-seat-{i}.json")),
            json::to_json_pretty(&read)?,
        )?;
        let refusal = client
            .client()
            .post_runtime_attest_upgrade_json(&hex::encode(attempt.proposed.drafted.id.0))
            .err()
            .ok_or_else(|| eyre!("seat attested an unscheduled change"))?;
        let reason = format!("change set {} is not recorded", attempt.proposed.drafted.id);
        ensure!(
            format!("{refusal:?}").contains(&reason),
            "seat {i} refused for another reason"
        );
        fs::write(
            output.join(format!("attestation-refusal-seat-{i}.txt")),
            &reason,
        )?;
        refusals.push(reason);
    }
    harness::carry_to_height(
        network,
        &client,
        effective + 1,
        "keyed kernel governance qualification",
    )?;
    for (i, p) in network.validators().iter().enumerate() {
        let selection = p.client().client().get_runtime_upgrades_json()?;
        fs::write(
            output.join(format!("runtime-after-seat-{i}.json")),
            json::to_json_pretty(&selection)?,
        )?;
        let after = harness::RuntimeView::from_route(&selection)?;
        ensure!(
            after.selection_id_hex == founded.selection_id_hex && after.records.is_empty(),
            "selection moved unexpectedly"
        );
    }
    let hash = retain_cuts(network, output, effective + 1)?;
    let receipt = norito::json!({"addition":ADDITION,"network":(network.network_id().to_string()),"seats":4u64,
        "authority":"parliament","parliament_decision":false,
        "founded_selection":(founded.selection_id_hex),"proposal":(attempt.proposed.proposal_id_hex()),
        "proposal_height":(attempt.proposed.height),"attempt":(hex::encode(attempt.attempt_id.as_bytes())),
        "effective_height":effective,"change_set":(hex::encode(attempt.proposed.drafted.id.0)),
        "support_refusals":refusals,"scheduled":false,"activated":false});
    fs::write(output.join("receipt.json"), json::to_json_pretty(&receipt)?)?;
    Ok(CertifiedTip {
        height: effective + 1,
        hash,
        cutover: None,
    })
}

/// The receiver is attached to a running validator immediately before the network shuts down.
fn clean_exit(events: &mut broadcast::Receiver<PeerLifecycleEvent>) -> Result<()> {
    use PeerLifecycleEvent::{BlockApplied, Killed, ServerStarted, Spawned, Terminated};
    let mut exited = false;
    loop {
        match events.try_recv() {
            Ok(Terminated { status }) => {
                ensure!(
                    !exited && status.success(),
                    "unexpected validator exit {status}"
                );
                exited = true;
            }
            Ok(Killed | Spawned) => return Err(eyre!("forced exit or validator replacement")),
            Ok(BlockApplied { .. } | ServerStarted) => {}
            Err(broadcast::error::TryRecvError::Lagged(_)) => return Err(eyre!("lost exit event")),
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                ensure!(exited, "missing validator exit");
                return Ok(());
            }
        }
    }
}

#[test]
fn shutdown_requires_one_observed_clean_exit() {
    use PeerLifecycleEvent::{Killed, Spawned, Terminated};
    let exited = Terminated {
        status: std::process::ExitStatus::default(),
    };
    let check = |events: &[PeerLifecycleEvent]| {
        let (tx, mut rx) = broadcast::channel(4);
        for event in events {
            tx.send(*event).unwrap();
        }
        clean_exit(&mut rx)
    };
    assert!(check(&[exited]).is_ok());
    assert!(check(&[]).is_err());
    assert!(check(&[exited, exited]).is_err());
    assert!(check(&[Spawned, exited]).is_err());
    assert!(check(&[Killed, exited]).is_err());
}

fn check_stopped(
    network: &Network,
    output: &Path,
    tip: Option<&CertifiedTip>,
    exits: &mut [broadcast::Receiver<PeerLifecycleEvent>],
) -> Result<()> {
    let daemon = Program::Irohad.resolve()?;
    let mut failures = Vec::new();
    ensure!(
        exits.len() == network.validators().len(),
        "missing seat monitor"
    );
    for (seat, peer) in network.validators().iter().enumerate() {
        // Preserve each independent offline diagnostic even when shutdown itself failed.
        if let Err(error) = clean_exit(&mut exits[seat]) {
            failures.push(format!("seat {seat} shutdown: {error}"));
        }
        if peer.is_running() {
            failures.push(format!("seat {seat} still running"));
            continue;
        }
        let Some((config, sora)) = peer.latest_start_config() else {
            failures.push(format!("seat {seat} has no start config"));
            continue;
        };
        let Some(directory) = config.parent() else {
            failures.push(format!("seat {seat} has no working directory"));
            continue;
        };
        let check = |name: &str| -> Result<()> {
            // Pin the snapshot control to the retained cut. Only the path changes,
            // leaving this validator's verification key and resource limits intact.
            let replay_config;
            let path = if name != "storage" {
                replay_config = tempfile::NamedTempFile::new_in(directory)?;
                let base = toml::Value::String(config.display().to_string());
                let setting = if name == "cold" {
                    "mode = \"disabled\"".to_owned()
                } else {
                    let saved = output.join(format!("keyed-seat-{seat}")).canonicalize()?;
                    format!(
                        "store_dir = {}",
                        toml::Value::String(saved.display().to_string())
                    )
                };
                fs::write(
                    replay_config.path(),
                    format!("extends = [{base}]\n[snapshot]\n{setting}\n"),
                )?;
                replay_config.path()
            } else {
                config.as_path()
            };
            let mut command = daemon.command()?;
            command
                .env_clear()
                .current_dir(directory)
                .arg("--config")
                .arg(path)
                .env("IROHA_SKIP_BIND_CHECKS", "1");
            if sora {
                command.arg("--sora");
            }
            if name == "storage" {
                command.arg("--check-storage");
            } else {
                command.arg("--check-replay");
            }
            let run = output_with_timeout(command, Duration::from_secs(240))?;
            let report = replay::diagnostic_report(&run.stdout)
                .wrap_err_with(|| format!("diagnostic exited with {}", run.status))?;
            let prefix = if tip.is_some() { "" } else { "unverified-" };
            fs::write(
                output.join(format!("{prefix}{name}-seat-{seat}.json")),
                json::to_json_pretty(&report)?,
            )?;
            ensure!(
                run.status.success(),
                "diagnostic failed with {}",
                run.status
            );
            let Some(tip) = tip else {
                // A partial attempt has no agreed certified cut to compare against.
                // The original exercise failure still determines the result.
                return Ok(());
            };
            if name == "storage" {
                tip.verify_storage(&report)
            } else {
                tip.verify_replay(&report, name == "cold")
            }
        };
        for name in ["storage", "cold", "snapshot"] {
            if name == "snapshot" && tip.and_then(|cut| cut.cutover).is_none() {
                continue;
            }
            if let Err(error) = check(name) {
                failures.push(format!("seat {seat} {name}: {error}"));
            }
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join(", "));
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or_else(|| {
        eyre!("supply a fresh public evidence directory and a qualification artifact")
    })?;
    let qualification = args
        .next()
        .ok_or_else(|| eyre!("supply a qualification artifact"))?;
    let selected = args.next();
    ensure!(args.next().is_none(), "unexpected arguments");
    let evidence = fs::read(qualification)?;
    ensure!(!evidence.is_empty(), "empty qualification artifact");
    let authority = Authority::select(selected.as_deref(), &evidence)?;
    let output = Path::new(&path);
    fs::create_dir(output).wrap_err("create a fresh evidence directory")?;
    fs::write(output.join("qualification.bin"), &evidence)?;
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(1))
        .with_config_layer(|layer| {
            layer
                .write(["snapshot", "mode"], "read_write")
                .write(["snapshot", "create_every_ms"], 2_000_i64)
                .write(["concurrency", "rayon_global_threads"], 2_i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1_073_741_824_i64,
                )
                .write(
                    [
                        "network",
                        "soranet_handshake",
                        "pow",
                        "puzzle",
                        "memory_kib",
                    ],
                    i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "time_cost"],
                    1_i64,
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "lanes"],
                    1_i64,
                );
        });
    let builder = harness::with_governed_activation_genesis(builder)?;
    let builder = match &authority {
        Authority::Parliament => builder.with_npos_consensus(),
        Authority::SignedGenesis(plan) => plan.configure(builder)?,
    };
    let (network, runtime) = builder.build_blocking();
    let result = (|| {
        runtime.block_on(network.start_all())?;
        runtime.block_on(network.ensure_blocks(1))?;
        harness::await_height_on_every_peer(&network, 1)?;
        match &authority {
            Authority::Parliament => exercise(&network, output, &evidence),
            Authority::SignedGenesis(plan) => found(&network, output, plan),
        }
    })();
    let mut exits: Vec<_> = network
        .validators()
        .iter()
        .map(|peer| peer.events())
        .collect();
    runtime.block_on(network.shutdown());
    let diagnostics = check_stopped(&network, output, result.as_ref().ok(), &mut exits);
    if let (Err(exercise), Err(stopped)) = (&result, &diagnostics) {
        return Err(eyre!(
            "governed exercise failed ({exercise}). Stopped diagnostics failed ({stopped})"
        ));
    }
    result?;
    diagnostics
}
