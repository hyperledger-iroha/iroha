//! Take the four-validator scoped predecessor through the one authorized Parliament certificate.

use std::{
    fs::{self, File},
    io::{Read, Write},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_crypto::{ExposedPrivateKey, Hash};
use iroha_data_model::{
    governance::anonymous_ballot::{
        RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
        TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    },
    isi::{
        InstructionBox,
        governance::{CreateParliamentGovernanceAttemptV1, SubmitParliamentLifecycleTransitionV1},
        taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
    },
    runtime::{
        PARLIAMENT_ANONYMOUS_WIRE_IDS,
        definition::{RestrictionV1, RootSelectionV1},
        lifecycle::{ChangeSetStatusV1, ChangeSetV1, RuntimeNoticeV1},
        taira_read_scope::SCOPED_SUCCESSOR,
    },
};
use sha2::{Digest as _, Sha256};

use super::{Fixture, predecessor, verify_production_refusal};
use crate::{
    committee, iroha_program, json, output_with_timeout, pinned, printed, process_timeout,
    selection, signer, tip, unix_ms,
};

#[expect(
    dead_code,
    reason = "the campaign uses only the harness's runtime view, height, attestation, submission and activation helpers; its Parliament proposal, attempt and addition helpers serve tests/governed_activation.rs, which the governed_activation and core_api targets compile"
)]
#[path = "../../support/governed_activation.rs"]
pub(super) mod governed;

pub(super) const SPARTAN: &str = "iroha.kagemusha.spartan.v1";

pub(super) fn file_digest(path: &std::path::Path) -> Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buf = [0; 32 * 1024];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            return Ok(digest.finalize().into());
        }
        digest.update(&buf[..count]);
    }
}

/// Bind the four node drafts to one quiet, certified cut. A concurrent writer requires a new cut.
pub(super) fn draft(
    fixture: &Fixture,
    module: &str,
    height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1> {
    let network = &fixture.network;
    ensure!(
        network.peers().len() == 4 && network.validators().len() == 4,
        "four voting peers required"
    );
    let cut = tip(&network.peers()[0].client())?;
    governed::await_height_on_every_peer(network, cut)?;
    crate::same_certified_block(network, cut)?;
    let change =
        governed::draft_on_every_validator(network, module, height, qualification)?.change_set;
    for peer in network.peers() {
        ensure!(
            tip(&peer.client())? == cut,
            "tip changed while drafting {module}"
        );
        ensure!(
            selection(peer)?.id()? == change.predecessor,
            "draft selection differs"
        );
    }
    Ok(change)
}

fn signing(operation: &str, context: &[String], inputs: &[String]) -> Result<String> {
    let mut command = iroha_program()?.command()?;
    command
        .args(["taira", "parliament-bootstrap", operation])
        .args(context)
        .args(inputs);
    let output = output_with_timeout(command, process_timeout())?;
    ensure!(
        output.status.success(),
        "bootstrap {operation}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn family_selected(selected: &RootSelectionV1, height: u64) -> Result<()> {
    let catalog = iroha_core::runtime::release_catalog()?;
    for name in [
        "attempts",
        "registrations",
        "boards",
        "due",
        "runtime_enactments",
    ] {
        let field = format!("world.parliament_anonymous_{name}");
        let id = catalog
            .world_storage
            .get(field.as_str())
            .ok_or_else(|| eyre!("unknown table {field}"))?;
        ensure!(
            selected.installed_storage.contains(id),
            "missing table {field}"
        );
    }
    for wire in PARLIAMENT_ANONYMOUS_WIRE_IDS {
        ensure!(
            selected
                .bindings
                .iter()
                .any(|binding| binding.wire_id == wire
                    && catalog.native_module(&binding.implementation)
                        == Some(governed::PARLIAMENT_ANONYMOUS)),
            "missing Parliament handler {wire}"
        );
    }
    ensure!(
        catalog.service_enabled(
            selected.services_profile,
            RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
            Hash::new(RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1).into()
        )?,
        "G3 owner missing"
    );
    for wire in [
        CreateParliamentGovernanceAttemptV1::WIRE_ID,
        SubmitParliamentLifecycleTransitionV1::WIRE_ID,
    ] {
        let binding = selected
            .bindings
            .iter()
            .find(|b| b.wire_id == wire)
            .ok_or_else(|| eyre!("timed-OVN predecessor interface {wire} missing"))?;
        ensure!(
            selected
                .restrictions
                .iter()
                .any(|r| r.definition == binding.interface
                    && r.restriction == RestrictionV1::AdmissionClosed(height)),
            "timed-OVN admission still open for {wire}"
        );
    }
    ensure!(
        !selected
            .bindings
            .iter()
            .any(|b| catalog.native_module(&b.implementation) == Some(SPARTAN)),
        "bootstrap activated a Spartan handler"
    );
    Ok(())
}

/// Have each current seat sign a freshly drafted certificate for one specified notice and runway.
pub(super) fn prepare(
    fixture: &Fixture,
    notice: RuntimeNoticeV1,
    runway: u64,
) -> Result<(ChangeSetV1, InstructionBox)> {
    let network = &fixture.network;
    let peer = &network.peers()[0];
    let client = peer.client();
    let release = file_digest(&fixture.daemon)?;
    let closure = file_digest(&fixture.source_manifest)?;
    let height = tip(&client)?
        .checked_add(runway)
        .ok_or_else(|| eyre!("height overflow"))?;
    let change = draft(fixture, governed::PARLIAMENT_ANONYMOUS, height, closure)?;
    ensure!(
        change.predecessor == SCOPED_SUCCESSOR,
        "wrong scoped predecessor"
    );
    let roster = committee(network)?;
    ensure!(roster.len() == 4, "four scheduled keys required");
    for peer in network.peers() {
        let view = governed::runtime_view(peer)?;
        ensure!(
            view.committee
                .iter()
                .eq(roster.iter().map(|seat| seat.public_key())),
            "node roster differs from the independently selected ordered seats"
        );
    }
    let directory = peer
        .kura_store_dir()
        .parent()
        .ok_or_else(|| eyre!("missing seat directory"))?
        .join(format!("parliament-bootstrap-public-{}", change.id()?));
    fs::create_dir(&directory).wrap_err("fresh public signing directory")?;
    let (roster_file, roster_pin) = pinned(&directory, "roster.json", &json::to_vec(&roster)?)?;
    let (change_file, change_pin) = pinned(&directory, "change-set.json", &json::to_vec(&change)?)?;
    let plan = directory.join("unsigned.nrt");
    let id = change.id()?;
    // The offline signing tool accepts the Taira I105 rendering of the domainless account.
    let proposer = fixture
        .proposer
        .to_i105_for_discriminant(iroha_torii_shared::TAIRA_CHAIN_DISCRIMINANT)?;
    let mut context: Vec<String> = [
        ("--chain-id", network.chain_id().to_string()),
        ("--network-id", network.network_id().to_string()),
        ("--operation-id-hex", hex::encode(id.0)),
        ("--notice-blocks", notice.blocks.to_string()),
        ("--notice-ms", notice.ms.to_string()),
        (
            "--notice-approval-cushion-ms",
            notice.approval_cushion_ms.to_string(),
        ),
        ("--expires-at-unix-ms", (unix_ms()? + 3_600_000).to_string()),
        (
            "--authorization-digest-hex",
            hex::encode(TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1),
        ),
        ("--release-digest-hex", hex::encode(release)),
        ("--source-closure-digest-hex", hex::encode(closure)),
        ("--runtime-proposer", proposer),
        ("--change-set-json", change_file.display().to_string()),
        ("--change-set-blake3-hex", change_pin),
        ("--roster", roster_file.display().to_string()),
        ("--roster-blake3-hex", roster_pin),
    ]
    .into_iter()
    .flat_map(|(k, v)| [k.into(), v])
    .collect();
    let prepared = signing(
        "prepare",
        &context,
        &["--output".into(), plan.display().to_string()],
    )?;
    ensure!(
        printed(&prepared, "change_set_id")? == id.to_string(),
        "prepared another change"
    );
    context.extend([
        "--draft".into(),
        plan.display().to_string(),
        "--draft-blake3-hex".into(),
        printed(&prepared, "draft_blake3_hex")?,
    ]);
    let secret_dir = tempfile::tempdir()?;
    let mut shares = Vec::new();
    for (index, validator) in roster.iter().enumerate() {
        let path = secret_dir.path().join(index.to_string());
        let mut options = File::options();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let secret = ExposedPrivateKey(signer(network, validator)?.private_key().clone())
            .try_to_multihash_string()?;
        options.open(&path)?.write_all(secret.as_bytes())?;
        let share = directory
            .join(format!("seat-{index}.share"))
            .display()
            .to_string();
        signing(
            "sign",
            &context,
            &[
                "--signer-index".into(),
                index.to_string(),
                "--private-key-file".into(),
                path.display().to_string(),
                "--output".into(),
                share.clone(),
            ],
        )?;
        shares.extend(["--signature".into(), share]);
    }
    let assembled = directory.join("schedule.json");
    shares.extend(["--output".into(), assembled.display().to_string()]);
    signing("assemble", &context, &shares)?;
    let [instruction]: [InstructionBox; 1] =
        json::from_slice::<Vec<InstructionBox>>(&fs::read(assembled)?)?
            .try_into()
            .map_err(|_| eyre!("expected exactly one bootstrap instruction"))?;
    let certificate = &instruction
        .as_any()
        .downcast_ref::<ScheduleTairaParliamentBootstrapV1>()
        .ok_or_else(|| eyre!("unexpected schedule instruction"))?
        .certificate;
    certificate.verify()?;
    ensure!(
        certificate.plan.change_set == change
            && certificate.plan.runtime_proposer == fixture.proposer,
        "assembled certificate differs from draft"
    );
    Ok((change, instruction))
}

pub(super) fn schedule(
    fixture: &Fixture,
    change: &ChangeSetV1,
    instruction: InstructionBox,
) -> Result<governed::ScheduledChangeSet> {
    let network = &fixture.network;
    let client = network.client();
    let id = change.id()?;
    let submitted = governed::submit_applied(&client, instruction)?;
    governed::await_height_on_every_peer(network, submitted)?;
    for peer in network.peers() {
        let view = governed::runtime_view(peer)?;
        ensure!(
            view.selection_id_hex == change.predecessor.to_string()
                && view
                    .record(id)
                    .is_some_and(|r| r.status == ChangeSetStatusV1::Scheduled
                        && r.change_set == *change
                        && r.attestations.is_empty()),
            "peer did not schedule the exact, initially unattested change set"
        );
    }
    Ok(governed::ScheduledChangeSet {
        id,
        change_set: change.clone(),
    })
}

/// Sign, submit and attest the Parliament addition. The Spartan addition has a separate approval.
pub(super) fn activate(fixture: &Fixture) -> Result<ChangeSetV1> {
    let network = &fixture.network;
    let client = network.client();
    let (change, instruction) = prepare(
        fixture,
        RuntimeNoticeV1 {
            blocks: 4,
            ms: 0,
            approval_cushion_ms: 0,
        },
        20,
    )?;
    let height = change.effective_height;
    let certificate = &instruction
        .as_any()
        .downcast_ref::<ScheduleTairaParliamentBootstrapV1>()
        .ok_or_else(|| eyre!("unexpected instruction"))?
        .certificate;
    verify_production_refusal(fixture, certificate)?;
    let scheduled = schedule(fixture, &change, instruction)?;
    governed::attest_on_every_validator(network, &client, &scheduled)?;
    governed::await_activation(network, &client, scheduled)?;
    crate::same_certified_block(network, height)?;
    for peer in network.peers() {
        family_selected(&selection(peer)?, height)?;
    }
    Ok(change)
}

#[test]
#[ignore = "runs the real four-seat identity-pinned fixture and its separate production control"]
fn four_seats_certify_and_activate_parliament() -> Result<()> {
    let fixture = predecessor()?;
    activate(&fixture)?;
    Ok(())
}
