//! Exercise the ordinary keyed-State adoption proposal on four disposable Rust validators.
//! Retain only public proposal, attempt, and certified block evidence. No change set is injected.
use eyre::{Result, WrapErr, ensure, eyre};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    governance::types::{GovernanceAttemptStatusV1, ParliamentBody},
    runtime::lifecycle::SelectionTransitionV1,
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier},
};
use iroha_test_network::{Network, NetworkBuilder};
use iroha_torii_shared::parliament_api::ParliamentDecisionModeProjectionV1;
use norito::json;
use std::{fs, num::NonZeroU64, path::Path, time::Duration};

#[path = "../tests/support/governed_activation.rs"]
pub mod harness;

const ADDITION: &str = "iroha.keyed-state.radix-blake3.v1";

fn retain_cuts(network: &Network, output: &Path, through: u64) -> Result<()> {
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
            &network.chain_id().to_string(),
            roster.clone(),
        )?);
    }
    let mut rows = Vec::new();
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
            }
            rows.push(norito::json!({"height":height,"seat":(seat as u64),
                "block":(hex::encode(cut.0.as_ref())), "result":(hex::encode(cut.1.as_bytes()))}));
        }
    }
    fs::write(output.join("certified-cuts.json"), json::to_json(&rows)?)?;
    Ok(())
}

fn exercise(network: &Network, output: &Path, evidence: &[u8]) -> Result<()> {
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
        let reason = format!("{refusal:?}");
        ensure!(
            reason.contains("is not recorded"),
            "seat {i} refused for another reason: {reason}"
        );
        fs::write(
            output.join(format!("attestation-refusal-seat-{i}.txt")),
            &reason,
        )?;
        refusals.push(reason);
    }
    let unavailable = harness::await_parliament_schedule(network, &attempt)
        .expect_err("ordinary baseline has no binding enactment");
    ensure!(
        unavailable
            .downcast_ref::<harness::ParliamentApprovalUnavailable>()
            .is_some_and(|u| u.attempt_id == attempt.attempt_id),
        "unrelated scheduling refusal {unavailable}"
    );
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
    retain_cuts(network, output, effective + 1)?;
    let receipt = norito::json!({"addition":ADDITION,"network":(network.network_id().to_string()),"seats":4u64,
        "founded_selection":(founded.selection_id_hex),"proposal":(attempt.proposed.proposal_id_hex()),
        "proposal_height":(attempt.proposed.height),"attempt":(hex::encode(attempt.attempt_id.as_bytes())),
        "effective_height":effective,"change_set":(hex::encode(attempt.proposed.drafted.id.0)),
        "support_refusals":refusals,"scheduled":false,"activated":false});
    fs::write(output.join("receipt.json"), json::to_json_pretty(&receipt)?)?;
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
    ensure!(args.next().is_none(), "unexpected arguments");
    let evidence = fs::read(qualification)?;
    ensure!(!evidence.is_empty(), "empty qualification artifact");
    let output = Path::new(&path);
    fs::create_dir(output).wrap_err("create a fresh evidence directory")?;
    fs::write(output.join("qualification.bin"), &evidence)?;
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_block_cadence(Duration::from_secs(1))
        .with_config_layer(|layer| {
            layer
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
    let (network, runtime) = harness::with_governed_activation_genesis(builder)?.build_blocking();
    let result = (|| {
        runtime.block_on(network.start_all())?;
        runtime.block_on(network.ensure_blocks(1))?;
        exercise(&network, output, &evidence)
    })();
    runtime.block_on(network.shutdown());
    result
}
