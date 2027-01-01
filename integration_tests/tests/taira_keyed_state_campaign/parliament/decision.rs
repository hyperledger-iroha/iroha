//! Drive the production anonymous RuntimeUpgrade and authenticate its G3 decision on all four peers.

use super::{
    Fixture, bootstrap,
    policy::{self, CampaignPolicy},
};
use crate::{selection, tip};
use eyre::{Result, WrapErr, ensure, eyre};
use integration_tests::{binary_resolver::iroha_program, process::output_with_timeout};
use iroha_core::governance::parliament_anonymous::{
    AnonymousExecutionOutcomeV1, AnonymousParliamentAttemptStateV1 as Attempt,
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    governance::{
        anonymous_ballot::{
            AnonymousBodyResultV1, BallotOutcomeV1, ParliamentBallotPurposeV1,
            RuntimeEnactmentReceiptV1, digests::attempt_state_digest_v1,
        },
        types::{GovernanceAttemptId, GovernanceAttemptStatusV1, ParliamentBody, ProposalKind},
    },
    runtime::{
        lifecycle::{ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RuntimeUpgradeActionV1},
        taira_parliament_bootstrap::TairaParliamentBootstrapCertificateV1,
    },
    sumeragi_finality::{
        FinalityValidator, KeyedStateRowsV1, SumeragiFinalityVerifier, VerifiedSumeragiBlock,
        keyed_schema::SelectedStateSchemaV1, keyed_state::StateKeyV1,
    },
};
use iroha_model_base::state_path::StatePath;
use norito::json;
use sha2::{Digest as _, Sha256};
use std::{fs, num::NonZeroU64, path::Path, time::Duration};

/// Return only after the receipt, approved attempt and exact schedule agree at one certified cut.
pub(super) fn enact(fixture: &Fixture, parliament: &ChangeSetV1) -> Result<ChangeSetV1> {
    enact_with(fixture, parliament, |command, timeout, _| {
        Ok(output_with_timeout(command()?, timeout)?)
    })
}

/// Execute the same signed driver on fresh invocations when a campaign exercises recovery.
pub(super) fn enact_with(
    fixture: &Fixture,
    parliament: &ChangeSetV1,
    run: impl FnOnce(
        &dyn Fn() -> Result<iroha_test_network::ResolvedCommand>,
        Duration,
        GovernanceAttemptId,
    ) -> Result<std::process::Output>,
) -> Result<ChangeSetV1> {
    drive_and_check(
        fixture,
        parliament,
        9,
        run,
        |policy, change, id, finding, evidence| {
            verify_decision(
                fixture,
                policy,
                parliament,
                change,
                id,
                finding,
                evidence,
                (16, 9, 0),
            )
            .map(drop)
        },
    )
}

pub(super) fn drive_and_check(
    fixture: &Fixture,
    parliament: &ChangeSetV1,
    policy_seats: u16,
    run: impl FnOnce(
        &dyn Fn() -> Result<iroha_test_network::ResolvedCommand>,
        Duration,
        GovernanceAttemptId,
    ) -> Result<std::process::Output>,
    verdict: impl FnOnce(
        &CampaignPolicy,
        &ChangeSetV1,
        GovernanceAttemptId,
        [u8; 32],
        &Path,
    ) -> Result<()>,
) -> Result<ChangeSetV1> {
    let (policy, change) = policy::commit_and_draft_for(fixture, parliament, policy_seats)?;
    drive_prepared(
        fixture,
        &policy,
        change,
        "spartan",
        create_with_cli,
        run,
        verdict,
    )
}

/// The bootstrap remains the original authority across selections. Each
/// subsequent proposal requires a fresh signed creator and a separate vote.
pub(super) fn enact_upgrade(
    fixture: &Fixture,
    policy: &CampaignPolicy,
    parliament: &ChangeSetV1,
    change: ChangeSetV1,
) -> Result<ChangeSetV1> {
    let label = change.id()?.to_string();
    drive_prepared(
        fixture,
        policy,
        change.clone(),
        &label,
        |config, _, evidence| create_certified(fixture, policy, &change, config, evidence),
        |command, timeout, _| Ok(output_with_timeout(command()?, timeout)?),
        |policy, change, id, finding, evidence| {
            verify_decision(
                fixture,
                policy,
                parliament,
                change,
                id,
                finding,
                evidence,
                (super::CITIZENS, 3, 0),
            )
            .map(drop)
        },
    )
}

fn create_with_cli(
    config: &Path,
    change_path: &Path,
    evidence: &Path,
) -> Result<GovernanceAttemptId> {
    let cli = iroha_program()?;
    let mut create = cli.command()?;
    create
        .arg("--config")
        .arg(config)
        .args([
            "--output-format",
            "json",
            "--fee-payer",
            "authority",
            "app",
            "gov",
            "anonymous-parliament",
            "runtime-upgrade",
            "create",
            "--change-set",
        ])
        .arg(change_path);
    let output = output_with_timeout(create, Duration::from_secs(180))?;
    ensure!(
        output.status.success(),
        "runtime-upgrade create: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: json::Value = json::from_slice(&output.stdout)?;
    let id = GovernanceAttemptId::from_hex_str(
        result["governance_attempt_id"]
            .as_str()
            .ok_or_else(|| eyre!("no committed attempt ID"))?,
    )?;
    ensure!(
        result["entrypoint_hash"].as_str().is_some(),
        "creator returned no committed entrypoint"
    );
    fs::write(evidence.join("creator.json"), output.stdout)?;
    Ok(id)
}

/// The certificate designates the signer. The original ledger reader checks
/// the signed input and its explicit output in the genesis-verified block.
/// Derive the ID from committed time without ever resubmitting a creator.
fn create_certified(
    f: &Fixture,
    policy: &CampaignPolicy,
    change: &ChangeSetV1,
    config: &Path,
    evidence: &Path,
) -> Result<GovernanceAttemptId> {
    use iroha_data_model::{
        governance::{
            anonymous_ballot::{
                AnonymousRuntimeUpgradeRequestV1, CreateAnonymousRuntimeUpgradeAttemptV1,
                checked_anonymous_governance_attempt_id_v1,
            },
            types::ProposalContentId,
        },
        isi::InstructionBox,
        transaction::{Executable, TransactionEntrypoint},
    };

    let proposer = iroha::blocking::Client::new(
        iroha::config::Config::load_file(config)
            .map_err(|_| eyre!("invalid proposer configuration"))?,
    )?;
    ensure!(
        proposer.client().account() == &f.proposer
            && proposer.client().network_id() == &f.network.network_id(),
        "wrong bootstrap proposer or network"
    );
    let creator: InstructionBox = CreateAnonymousRuntimeUpgradeAttemptV1 {
        request: AnonymousRuntimeUpgradeRequestV1::Initial {
            action: RuntimeUpgradeActionV1::Schedule(change.clone()),
            provenance: Vec::new(),
        },
    }
    .into();
    let hash = proposer.submit(creator.clone(), crate::fee())?;
    let height = proposer
        .wait_for_transaction_applied(hash, iroha::client::TransactionWaitOptions::default())?
        .block_height
        .ok_or_else(|| eyre!("no certified creator height"))?;
    bootstrap::governed::await_height_on_every_peer(&f.network, height)?;
    let cut = certified_cut(f, height)?;
    let block = cut.block();
    let (index, tx) = block
        .external_entrypoints_cloned()
        .enumerate()
        .find_map(|(index, entry)| match entry {
            TransactionEntrypoint::External(tx) if tx.hash() == hash => Some((index, tx)),
            _ => None,
        })
        .ok_or_else(|| eyre!("missing direct signed creator"))?;
    ensure!(
        tx.authority() == &f.proposer
            && matches!(tx.instructions(), Executable::Instructions(items) if items.as_ref() == std::slice::from_ref(&creator))
            && block
                .network_execution_output_at(u32::try_from(index)?)
                .is_some_and(|(_, output)| output.result().is_ok()),
        "creator or certified outcome differs"
    );
    let proposal = bootstrap::governed::runtime_upgrade_proposal(
        &f.proposer,
        change,
        policy.notice,
        u64::try_from(cut.header().creation_time().as_millis())?,
    );
    let id = checked_anonymous_governance_attempt_id_v1(
        ProposalContentId::derive_checked_v1(&proposal)?,
        0,
    )?;
    eprintln!("N14_CREATOR certified_height={height}");
    let bytes = f
        .network
        .client()
        .client()
        .anonymous_parliament_attempt(&id)?;
    let state: Attempt = norito::decode_canonical(&bytes)?;
    ensure!(
        state.proposal() == &proposal,
        "admitted proposal differs from the signed input"
    );
    fs::write(
        evidence.join("creator.json"),
        json::to_vec(&norito::json!({
            "governance_attempt_id": (id.to_hex()), "entrypoint_hash": (tx.hash_as_entrypoint().to_string()),
            "height": height, "block": (cut.header().hash().to_string())
        }))?,
    )?;
    Ok(id)
}

fn drive_prepared(
    fixture: &Fixture,
    policy: &CampaignPolicy,
    change: ChangeSetV1,
    label: &str,
    create: impl FnOnce(&Path, &Path, &Path) -> Result<GovernanceAttemptId>,
    run: impl FnOnce(
        &dyn Fn() -> Result<iroha_test_network::ResolvedCommand>,
        Duration,
        GovernanceAttemptId,
    ) -> Result<std::process::Output>,
    verdict: impl FnOnce(
        &CampaignPolicy,
        &ChangeSetV1,
        GovernanceAttemptId,
        [u8; 32],
        &Path,
    ) -> Result<()>,
) -> Result<ChangeSetV1> {
    let cli = iroha_program()?;
    let config = fixture.citizens.join("citizen-01.client.toml");
    let evidence = fixture
        .citizens
        .parent()
        .ok_or_else(|| eyre!("missing campaign directory"))?
        .join(format!("{label}-parliament-decision"));
    fs::create_dir(&evidence)?;
    let change_path = evidence.join(format!("{label}-change.json"));
    fs::write(&change_path, json::to_vec(&change)?)?;
    let id = create(&config, &change_path, &evidence)?;
    eprintln!("N14_ATTEMPT created=true");
    let client = fixture.network.client();
    let admitted: Attempt =
        norito::decode_from_bytes(&client.client().anonymous_parliament_attempt(&id)?)?;
    admitted.validate(&fixture.network.network_id())?;
    policy.check_frozen(&admitted)?;
    verify_proposal(fixture, policy, &change, id, &admitted)?;

    // All six public bodies endorse the SHA-256 of the same published change-set document.
    let finding: [u8; 32] = Sha256::digest(fs::read(&change_path)?).into();
    let cli_path = cli.diagnostic_path()?;
    let examples = cli_path
        .parent()
        .ok_or_else(|| eyre!("CLI path has no build directory"))?
        .join("examples");
    let credential = examples.join("parliament_credential_draft");
    let wallet = examples.join("parliament_ballot_wallet");
    ensure!(
        credential.is_file() && wallet.is_file(),
        "build both same-release Parliament wallet examples beside {}",
        cli_path.display()
    );
    let drive_command = || -> Result<_> {
        let mut drive = cli.command()?;
        drive
            .arg("--config")
            .arg(&config)
            .args([
                "--fee-payer",
                "authority",
                "app",
                "gov",
                "anonymous-parliament",
                "drive",
                "--attempt",
            ])
            .arg(id.to_hex())
            .arg("--citizens")
            .arg(&fixture.citizens)
            .arg("--finding-root")
            .arg(hex::encode(finding))
            .args(["--vote", "aye", "--credential-draft-bin"])
            .arg(&credential)
            .arg("--ballot-wallet-bin")
            .arg(&wallet);
        Ok(drive)
    };
    eprintln!("N14_DRIVE verified_creator=true");
    let output = run(&drive_command, policy.driver_timeout(), id)?;
    fs::write(evidence.join("driver.txt"), &output.stdout)?;
    ensure!(
        output.status.success(),
        "Parliament drive: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    verdict(policy, &change, id, finding, &evidence)?;
    Ok(change)
}

fn verify_proposal(
    fixture: &Fixture,
    policy: &CampaignPolicy,
    exact: &ChangeSetV1,
    id: GovernanceAttemptId,
    state: &Attempt,
) -> Result<()> {
    ensure!(
        state.attempt().id == id
            && matches!(
                state.purpose(),
                ParliamentBallotPurposeV1::NetworkBootstrap(_)
            ),
        "wrong attempt or ballot purpose"
    );
    let ProposalKind::RuntimeUpgrade(proposal) = state.proposal() else {
        return Err(eyre!("expected RuntimeUpgrade"));
    };
    ensure!(
        proposal.proposal_operator == fixture.proposer
            && proposal.action == RuntimeUpgradeActionV1::Schedule(exact.clone())
            && proposal.notice == policy.notice,
        "the admitted operator, action, exact change or notice differs"
    );
    Ok(())
}

/// Anchor one contiguous verification to the fixture's own signed genesis and proof-of-possession roster.
fn verifier_from_genesis(fixture: &Fixture) -> Result<SumeragiFinalityVerifier> {
    let network = &fixture.network;
    let provisioned = network.native_genesis_provisioning_bundle()?;
    let manifest = json::from_slice(&provisioned.manifest_json)?;
    let genesis = iroha_genesis::validate_prepared_genesis_bundle(
        &provisioned.signed_wire,
        &manifest,
        &provisioned.public_key,
        provisioned.block_hash,
    )?;
    ensure!(
        iroha_data_model::NetworkId::from_genesis_hash(genesis.expected_hash())
            == network.network_id()
            && genesis.validator_pops().len() == 4,
        "foreign genesis or unexpected committee"
    );
    let validators = genesis
        .validator_pops()
        .iter()
        .map(|(key, pop)| FinalityValidator {
            public_key: key.clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    Ok(SumeragiFinalityVerifier::new(
        genesis.block(),
        network.chain_id().as_ref(),
        validators,
    )?)
}

/// Walk each additional certified block once; retain only the checkpoint and its two parents.
pub(super) fn certified_cut(fixture: &Fixture, height: u64) -> Result<VerifiedSumeragiBlock> {
    let height = NonZeroU64::new(height).ok_or_else(|| eyre!("empty certified prefix"))?;
    let mut guard = fixture.finality.borrow_mut();
    if guard.is_none() {
        *guard = Some(verifier_from_genesis(fixture)?);
    }
    let previous = guard.as_mut().expect("initialized genesis verifier");
    let mut fresh;
    let verifier = if previous
        .oldest_authenticated_height()
        .is_none_or(|from| from < height.get() || from == 1)
    {
        previous
    } else {
        // A historical cut can precede our retained parents. Replay it without replacing the
        // longer verified cursor that subsequent campaign steps will use.
        fresh = verifier_from_genesis(fixture)?;
        &mut fresh
    };
    let client = fixture.network.peers()[0].client();
    let proof = |h| {
        client
            .client()
            .get_sumeragi_finality_proof(h, SumeragiRootScope::Global)
    };
    let prior = verifier.authenticated_height().unwrap_or(0);
    if prior >= height.get() {
        return Ok(verifier.verify_retained_decision(&proof(height)?)?);
    }
    for h in prior + 1..height.get() {
        verifier.verify(&proof(NonZeroU64::new(h).unwrap())?)?;
        verifier.retain_recent_decisions(3);
    }
    let cut = verifier.verify(&proof(height)?)?;
    verifier.retain_recent_decisions(3);
    Ok(cut)
}

/// Torii can refuse proof capacity or be unable to serve the current cut.
/// Reissue only the signed read, with a fresh nonce, within the capture attempt budget.
fn row_read_backoff(error: &iroha::Error, round: u32) -> Option<Duration> {
    let iroha::Error::Http {
        operation: "ledger.state_rows.read",
        status: 429 | 503,
        retry_after,
        ..
    } = error
    else {
        return None;
    };
    let delay = Duration::from_millis(250 << round.min(4)).max(retry_after.unwrap_or_default());
    (delay <= Duration::from_secs(10)).then_some(delay)
}

/// Torii proves rows only at its present execution tip and a few heights before it. Acquire all
/// four original batches before walking the signed history; a height that a validator no longer
/// serves gets a fresh cut.
pub(super) fn current_rows(
    fixture: &Fixture,
    selectors: &[StateKeyV1],
) -> Result<(u64, Vec<KeyedStateRowsV1>)> {
    capture_rows(
        fixture.network.peers(),
        || {
            let height = tip(&fixture.network.client())?;
            bootstrap::governed::await_height_on_every_peer(&fixture.network, height)?;
            Ok(height)
        },
        |peer, height| {
            fixture
                .runtime
                .block_on(peer.client().account_client().state_rows(height, selectors))
        },
        std::thread::sleep,
    )
}

/// A new capture always starts at the first peer. A tip change cannot turn an
/// authorization, signing, decoding or proof binding error into a retry.
fn capture_rows<P, T>(
    peers: &[P],
    mut applied_tip: impl FnMut() -> Result<u64>,
    mut read: impl FnMut(&P, u64) -> Result<T, iroha::Error>,
    mut pause: impl FnMut(Duration),
) -> Result<(u64, Vec<T>)> {
    ensure!(
        peers.len() == 4,
        "expected four independently served batches"
    );
    const ROUNDS: u32 = 8;
    for round in 0..ROUNDS {
        let height = applied_tip()?;
        let batches = peers
            .iter()
            .map(|peer| read(peer, height))
            .collect::<Result<Vec<_>, _>>();
        match batches {
            Ok(rows) => return Ok((height, rows)),
            Err(error) => {
                if round + 1 < ROUNDS
                    && let Some(delay) = row_read_backoff(&error, round)
                {
                    pause(delay);
                    continue;
                }
                return Err(error)
                    .wrap_err_with(|| format!("cannot serve certified rows at height {height}"));
            }
        }
    }
    Err(eyre!(
        "failed to capture four original keyed batches at one current tip"
    ))
}

#[test]
fn row_backoff_respects_proof_capacity_and_never_retries_an_authority_error() {
    let error = |operation, status, retry_after| iroha::Error::Http {
        operation,
        status,
        retry_after,
        body: vec![],
    };
    let op = "ledger.state_rows.read";
    let busy = error(op, 429, None);
    assert_eq!(row_read_backoff(&busy, 0), Some(Duration::from_millis(250)));
    assert_eq!(row_read_backoff(&busy, 6), Some(Duration::from_secs(4)));
    let hint = Some(Duration::from_secs(6));
    assert_eq!(row_read_backoff(&error(op, 429, hint), 1), hint);
    for err in [
        error(op, 429, Some(Duration::from_secs(11))),
        error(op, 503, Some(Duration::from_secs(11))),
        error(op, 401, None),
        error(op, 403, None),
        error("different.operation", 503, None),
        error(op, 500, None),
        error("different.operation", 429, None),
    ] {
        assert_eq!(row_read_backoff(&err, 0), None);
    }
}

#[test]
fn unavailable_row_discards_the_partial_cut_and_bounds_all_retries() -> Result<()> {
    let unavailable = |status| iroha::Error::Http {
        operation: "ledger.state_rows.read",
        status,
        retry_after: None,
        body: vec![],
    };
    let mut heights = [192, 192, 193].into_iter();
    let mut reads = Vec::new();
    let mut delays = Vec::new();
    let peers = [0, 1, 2, 3];
    let (height, rows) = capture_rows(
        &peers,
        || Ok(heights.next().unwrap()),
        |&peer, height| {
            reads.push(peer);
            match reads.len() {
                3 => Err(unavailable(503)),
                5 => Err(unavailable(429)),
                _ => Ok((peer, height)),
            }
        },
        |delay| delays.push(delay.as_millis()),
    )?;
    assert_eq!(height, 193);
    assert_eq!(rows, peers.map(|peer| (peer, 193)));
    assert_eq!(reads, [0, 1, 2, 0, 1, 0, 1, 2, 3]);
    assert_eq!(delays, [250, 500]);

    for (status, expected) in [(503, 8), (403, 1)] {
        let mut calls = 0;
        delays.clear();
        let error = capture_rows(
            &peers,
            || Ok(192),
            |_, _| {
                calls += 1;
                Err::<(), _>(unavailable(status))
            },
            |delay| delays.push(delay.as_millis()),
        )
        .unwrap_err();
        assert_eq!(calls, expected);
        assert_eq!(delays.len(), expected - 1);
        assert_eq!(
            error.downcast_ref::<iroha::Error>().unwrap().http_status(),
            Some(status)
        );
    }
    Ok(())
}

/// Cross-check the witness schema built from public descriptors against Core's selected storage owners.
pub(super) fn witness_schema(
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<SelectedStateSchemaV1> {
    let schema = SelectedStateSchemaV1::from_selection(
        selection,
        &iroha_core::runtime::release_catalog()?.definitions,
    )?;
    ensure!(
        schema.digest()
            == iroha_core::runtime::keyed_state::schema_digest(selection)
                .map_err(|reason| eyre!(reason))?,
        "incomplete or mismatched keyed State schema"
    );
    Ok(schema)
}

pub(super) fn verify_decision(
    fixture: &Fixture,
    policy: &CampaignPolicy,
    parliament: &ChangeSetV1,
    exact: &ChangeSetV1,
    id: GovernanceAttemptId,
    finding: [u8; 32],
    directory: &Path,
    expected: (usize, u32, u32),
) -> Result<Attempt> {
    let network = &fixture.network;
    let selected = selection(&network.peers()[0])?;
    ensure!(
        selected.id()? == exact.predecessor,
        "G3 cut differs from the proposed predecessor"
    );
    let schema = witness_schema(&selected)?;
    let selectors = [
        StateKeyV1 {
            table: "world.parliament_anonymous_attempts".into(),
            key: norito::codec::encode_adaptive(&id),
        },
        StateKeyV1 {
            table: "world.parliament_anonymous_runtime_enactments".into(),
            key: norito::codec::encode_adaptive(&id),
        },
        StateKeyV1 {
            table: "world.runtime_change_sets".into(),
            key: norito::codec::encode_adaptive(&exact.id()?),
        },
        StateKeyV1 {
            table: "world.smart_contract_state".into(),
            key: norito::codec::encode_adaptive(
                &"runtime/taira_parliament_bootstrap/certificate".parse::<StatePath>()?,
            ),
        },
    ];
    let (height, batches) = current_rows(fixture, &selectors)?;
    ensure!(
        height < exact.effective_height,
        "change already due before all four support attestations"
    );
    let finality = certified_cut(fixture, height)?;
    let mut certified = None;
    for (seat, rows) in batches.into_iter().enumerate() {
        rows.verify(&finality, &schema, &selectors)?;
        let originals = rows
            .rows
            .iter()
            .map(|row| {
                row.value
                    .as_deref()
                    .ok_or_else(|| eyre!("missing G3 row {}", row.position.table))
            })
            .collect::<Result<Vec<_>>>()?;
        let state: Attempt = norito::codec::decode_adaptive(originals[0])?;
        let receipt: RuntimeEnactmentReceiptV1 = norito::codec::decode_adaptive(originals[1])?;
        let record: ChangeSetRecordV1 = norito::codec::decode_adaptive(originals[2])?;
        let cert =
            TairaParliamentBootstrapCertificateV1::from_bytes(&norito::codec::decode_adaptive::<
                Vec<u8>,
            >(originals[3])?)?;
        ensure!(
            cert.plan.change_set == *parliament
                && cert.plan.runtime_proposer == fixture.proposer
                && matches!(state.purpose(), ParliamentBallotPurposeV1::NetworkBootstrap(authority) if authority.plan == cert.plan.id()? && authority.authorization_digest == cert.plan.authorization_digest),
            "attempt is not bound to this activated certificate"
        );
        state.validate(&network.network_id())?;
        verify_proposal(fixture, policy, exact, id, &state)?;
        policy.check_frozen(&state)?;
        let execution = state
            .execution()
            .ok_or_else(|| eyre!("missing G3 execution"))?;
        ensure!(
            state.is_terminal()
                && state.attempt().status == GovernanceAttemptStatusV1::Enacted
                && matches!(execution.outcome, AnonymousExecutionOutcomeV1::Enacted)
                && receipt.governance_attempt_id == id
                && receipt.status == state.attempt().status
                && receipt.stage == state.attempt().stage
                && receipt.anchor == execution.at
                && receipt.attempt_state_digest == attempt_state_digest_v1(&state)?,
            "terminal state and G3 receipt disagree"
        );
        let ProposalKind::RuntimeUpgrade(proposal) = state.proposal() else {
            return Err(eyre!("missing certified proposal"));
        };
        ensure!(
            record.change_set == *exact
                && record.status == ChangeSetStatusV1::Scheduled
                && record.notice == proposal.notice
                && record.proposed_ms == proposal.proposed_ms
                && record.approved_height == receipt.anchor.height
                && record.approved_ms == receipt.anchor.timestamp_ms
                && record.attestations.is_empty(),
            "G3 did not schedule the exact un-attested change at its approval anchor"
        );
        let generation = state
            .generations()
            .first()
            .ok_or_else(|| eyre!("missing initial sortition"))?;
        ensure!(
            generation.candidates().len() == expected.0
                && generation.slot() == policy.slot(generation.request_height())?,
            "sortition roster or native slot differs"
        );
        let certificate = state
            .certificate()
            .ok_or_else(|| eyre!("missing anonymous governance certificate"))?;
        certificate.require_production()?;
        certificate.validate()?;
        let policy_jury = certificate
            .body(ParliamentBody::PolicyJury)
            .and_then(|b| b.ballot())
            .ok_or_else(|| eyre!("missing Policy ballot"))?;
        let closure = &policy_jury.closure;
        ensure!(
            closure.outcome == BallotOutcomeV1::Approved
                && u32::from(closure.seats) == expected.1 + expected.2
                && closure.aye == expected.1
                && closure.nay == expected.2
                && closure.accepted_ballots == expected.1 + expected.2,
            "Policy tally differs from the planned votes: {:?}",
            closure.outcome
        );
        let mut endorsed = 0;
        for body in &certificate.body_bindings {
            if let AnonymousBodyResultV1::PublicFinding(result) = &body.result {
                ensure!(
                    result.result_root == finding,
                    "public body endorsed a different change-set document"
                );
                endorsed += 1;
            }
        }
        ensure!(
            endorsed == 6,
            "expected six quorum-endorsed public findings, got {endorsed}"
        );
        let wire = norito::encode_canonical(&rows)?;
        let attempt_bytes = originals[0].len();
        let batch_bytes = wire.len();
        fs::write(directory.join(format!("seat-{seat}-g3-rows.nrt")), wire)?;
        eprintln!(
            "seat {seat}: certified G3 height {}, approval {:?}, change {:?} Scheduled; attempt bytes {attempt_bytes}, complete four-row batch bytes {batch_bytes}",
            receipt.anchor.height,
            id,
            exact.id()?
        );
        certified = Some(state);
    }
    certified.ok_or_else(|| eyre!("missing certified Parliament decision"))
}
