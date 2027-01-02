//! Governed activation of release additions on four real validators (roadmap N14).
//!
//! The baseline controls prove that neither an unapproved Parliament attempt nor a
//! candidate-testing policy alone can schedule or activate a runtime addition.
//!
//! A separate disposable network grants its original four validators one unanimous
//! candidate activation in signed genesis. Each node drafts and attests the exact
//! addition before activation at block start. The subsequent anonymous vote and its
//! independent replay exercise candidate testing only. Production remains unavailable.
//!
//! The [`operator`] trials use the production path of a later network on the Taira chain instead:
//! the operator of the signed genesis and all four validators activate the family together.

use std::{collections::BTreeMap, time::Duration};

use eyre::{Result, ensure, eyre};
use integration_tests::sandbox;
use iroha_data_model::governance::{
    anonymous_ballot::{
        RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
    },
    types::{GovernanceAttemptStatusV1, GovernanceStageV1, ParliamentBody},
};
use iroha_data_model::ivm_c10::{RegisterSmartContractCodeC10V1, RegisterTriggerC10V1};
use iroha_test_network::NetworkBuilder;
use iroha_torii_shared::parliament_api::ParliamentDecisionModeProjectionV1;

#[path = "support/governed_activation.rs"]
pub(crate) mod harness;

#[path = "support/anonymous_ballot_corridor.rs"]
mod anonymous_ballot;
#[path = "governed_activation/operator.rs"]
mod operator;
#[allow(dead_code, reason = "these trials move nothing over a bridge")]
mod sccp_trial;

/// Room after drafting for scheduling and relaying the four individual attestations.
const LEAD_BLOCKS: u64 = 24;

/// Four `NPoS` validators with the governed-activation genesis. `NPoS` gives the native cadence a
/// Parliament attempt needs; the configuration only bounds the local cost of proving and of the
/// handshake puzzle on a shared host, as the Parliament corridors do.
fn builder(label: &str) -> Result<NetworkBuilder> {
    harness::with_governed_activation_genesis(
        NetworkBuilder::new()
            .with_base_seed(label)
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
            }),
    )
}

#[test]
fn governed_activation_reaches_parliament_and_schedules_nothing_without_it() -> Result<()> {
    let context = "governed_activation_prefix";
    let Some((network, runtime)) =
        sandbox::start_network_blocking_or_skip(builder(context)?, context)?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4, "four validators required");
    let client = network.client();

    // Every peer commits the founded baseline selection and records no change set.
    let founded = harness::runtime_view(&network.peers()[0])?;
    for peer in network.peers() {
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.selection_id_hex == founded.selection_id_hex
                && view.records.is_empty()
                && view.committee.len() == 4,
            "peers disagree on the founded selection"
        );
    }

    // Game partitions alone are refused: they extend the endorsed-proposal addition, which the
    // founded selection has not activated, so their successor names an unpublished definition.
    // Once that addition is active the drafter refuses them for the missing captured-transfer
    // service instead (unit test
    // `unfinished_game_export_is_not_drafted_or_signed_without_rewriting_frozen_consensus`).
    // Their capture service is what a root can draft.
    let effective_height = harness::tip(&client)? + LEAD_BLOCKS;
    let refusal = harness::draft_refusal(
        &network.peers()[0],
        harness::GAME_PARTITIONS,
        effective_height,
    )?;
    ensure!(
        refusal.contains(&format!(
            "addition {}: successor selection",
            harness::GAME_PARTITIONS
        )) && refusal.contains("is not published"),
        "game partitions were refused for another reason: {refusal}"
    );
    harness::draft_on_every_validator(
        &network,
        harness::NATIVE_GAME_CAPTURE,
        effective_height,
        [0x51; 32],
    )?;

    // Compare the actual draft from all validators with the interfaces of the founded selection.
    let c10 = harness::draft_on_every_validator(
        &network,
        "iroha.runtime.ivm_c10.v1",
        effective_height,
        [0xc1; 32],
    )?;
    let catalog = iroha_core::runtime::release_catalog()?;
    let published = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect::<BTreeMap<_, _>>();
    let successor = c10
        .change_set
        .apply(&catalog.baseline, &published)?
        .selection;
    ensure!(
        c10.change_set.successor != c10.change_set.predecessor,
        "C10 draft must produce a distinct successor"
    );
    let mut interfaces: BTreeMap<_, _> = successor
        .bindings
        .iter()
        .map(|binding| (binding.wire_id.as_str(), binding.interface))
        .collect();
    for original in &catalog.baseline.bindings {
        ensure!(
            interfaces.remove(original.wire_id.as_str()) == Some(original.interface),
            "C10 draft must preserve the interface for {}",
            original.wire_id
        );
    }
    ensure!(
        interfaces.len() == 2
            && [
                RegisterSmartContractCodeC10V1::WIRE_ID,
                RegisterTriggerC10V1::WIRE_ID
            ]
            .into_iter()
            .all(|wire| interfaces.contains_key(wire)),
        "C10 draft must add exactly its two registration interfaces"
    );

    // The anonymous ballot family: drafted identically, proposed, and given its attempt.
    let drafted = harness::draft_on_every_validator(
        &network,
        harness::PARLIAMENT_ANONYMOUS,
        effective_height,
        [0x52; 32],
    )?;
    // The agreed draft must provide the G3 service and all of its World tables. Neither
    // the proposal nor opening its baseline attempt gives the nodes this successor.
    let parliament = drafted
        .change_set
        .apply(&catalog.baseline, &published)?
        .selection;
    let closure = iroha_crypto::Hash::new(RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1).into();
    ensure!(
        founded.selection_id_hex == catalog.baseline_id.to_string()
            && !catalog.service_enabled(
                catalog.baseline.services_profile,
                RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
                closure,
            )?
            && catalog.service_enabled(
                parliament.services_profile,
                RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
                closure,
            )?,
        "only the drafted Parliament successor should select the G3 result service"
    );
    for member in [
        "world.parliament_anonymous_attempts",
        "world.parliament_anonymous_registrations",
        "world.parliament_anonymous_boards",
        "world.parliament_anonymous_due",
        "world.parliament_anonymous_runtime_enactments",
    ] {
        let table = catalog.world_storage[member];
        ensure!(
            !catalog.baseline.installed_storage.contains(&table)
                && parliament.installed_storage.contains(&table),
            "the Parliament draft must install {member} from the dormant baseline"
        );
    }
    let proposed = harness::propose(&network, &client, drafted)?;
    let attempt = harness::open_parliament_attempt(&network, &client, proposed)?;
    let read = client.client().get_parliament_attempt(attempt.attempt_id)?;
    ensure!(
        read.attempt.status == GovernanceAttemptStatusV1::Active
            && read.attempt.stage == GovernanceStageV1::Qualification,
        "the attempt did not open in qualification"
    );
    ensure!(
        read.required_bodies.iter().any(|required| {
            required.body == ParliamentBody::PolicyJury
                && matches!(
                    required.decision_mode,
                    ParliamentDecisionModeProjectionV1::HiddenBindingBallot
                )
        }),
        "a runtime-upgrade attempt must end in the Policy Jury's hidden ballot"
    );
    let blocked = harness::await_parliament_schedule(&network, &attempt)
        .err()
        .ok_or_else(|| eyre!("baseline attempt scheduled a change set without approval"))?;
    ensure!(
        blocked
            .downcast_ref::<harness::ParliamentApprovalUnavailable>()
            .is_some_and(|unavailable| unavailable.attempt_id == attempt.attempt_id),
        "approval failed for another reason: {blocked:?}"
    );

    // Without Parliament nothing schedules: every node refuses to attest, and the chain passes
    // the effective height with the founded selection.
    for id in [attempt.proposed.drafted.id, c10.id] {
        let id_hex = hex::encode(id.0);
        for peer in network.validators() {
            let refusal = peer
                .client()
                .client()
                .post_runtime_attest_upgrade_json(&id_hex)
                .err()
                .ok_or_else(|| eyre!("a node attested unscheduled change set {id_hex}"))?;
            ensure!(
                format!("{refusal:?}").contains("is not recorded"),
                "a node refused to attest {id_hex} for another reason: {refusal:?}"
            );
        }
    }
    harness::carry_to_height(
        &network,
        &client,
        effective_height + 1,
        "past the effective height",
    )?;
    for peer in network.peers() {
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.selection_id_hex == founded.selection_id_hex && view.records.is_empty(),
            "a selection moved without Parliament"
        );
    }
    eprintln!(
        "GOVERNED_ACTIVATION_PREFIX validators=4 drafted={} attempt={} scheduled=false selection={} c10_draft={}",
        harness::PARLIAMENT_ANONYMOUS,
        hex::encode(attempt.attempt_id.as_bytes()),
        founded.selection_id_hex,
        c10.id,
    );
    Ok(())
}

/// The change set binds the exact executable exercised by the disposable validators.
/// This digest has no role in the production ballot qualification record.
fn candidate_daemon_digest(mut source: impl std::io::Read) -> Result<[u8; 32]> {
    use sha2::{Digest as _, Sha256};

    let mut digest = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    let first = source.read(&mut buffer)?;
    ensure!(first > 0, "the candidate daemon is empty");
    digest.update(&buffer[..first]);
    loop {
        let bytes = source.read(&mut buffer)?;
        if bytes == 0 {
            return Ok(digest.finalize().into());
        }
        digest.update(&buffer[..bytes]);
    }
}

#[test]
fn candidate_digest_covers_the_whole_executable() -> Result<()> {
    use sha2::{Digest as _, Sha256};

    let bytes = vec![0x58; 256 * 1024 + 1];
    let expected: [u8; 32] = Sha256::digest(&bytes).into();
    assert_eq!(candidate_daemon_digest(bytes.as_slice())?, expected);
    assert!(candidate_daemon_digest(std::io::empty()).is_err());
    Ok(())
}

// Authenticate the explicit original inputs. A later World value cannot replace
// either genesis grant or supply a different activation notice.
fn check_candidate_genesis(
    network: &iroha_test_network::Network,
    expect_activation: bool,
) -> Result<iroha_data_model::parameter::CustomParameter> {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        governance::anonymous_ballot::{
            ParliamentCandidateTestingPolicyV1, authenticate_parliament_candidate_genesis_v1,
        },
        isi::SetParameter,
        parameter::Parameter,
        runtime::parliament_candidate_activation::parliament_candidate_activation_grant_v1,
        transaction::Executable,
    };

    let genesis = network.genesis().0;
    let (signed, policy) =
        authenticate_parliament_candidate_genesis_v1(&genesis, &network.network_id())?;
    let policy = policy.ok_or_else(|| eyre!("signed genesis omitted candidate testing"))?;
    ensure!(
        signed.metadata().sumeragi_context.root_scope == SumeragiRootScope::Global
            && policy.policy() == &ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
        "signed genesis selected another root or candidate policy"
    );
    let grant = parliament_candidate_activation_grant_v1();
    let notice = harness::notice_policy()
        .to_custom_parameter()
        .map_err(|error| eyre!("runtime upgrade notice policy: {error}"))?;
    let mut granted = false;
    let mut noticed = false;
    for transaction in genesis.external_transactions() {
        let Executable::Instructions(operations) = transaction.instructions() else {
            return Err(eyre!("unexpected non-instruction genesis"));
        };
        for instruction in operations.iter() {
            let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(value) = set.inner() else {
                continue;
            };
            if value.id() == grant.id() {
                ensure!(!granted && value == &grant, "duplicate or altered grant");
                granted = true;
            }
            if value.id() == notice.id() {
                ensure!(!noticed && value == &notice, "duplicate or altered notice");
                noticed = true;
            }
        }
    }
    ensure!(
        noticed && granted == expect_activation,
        "signed genesis differs from the required notice or activation grant"
    );
    eprintln!("BALLOT_STAGE stage=signed_genesis testing=true activation={granted}");
    Ok(policy.policy().to_custom_parameter()?)
}

#[test]
#[ignore = "requires four disposable validators, native DKG workers and the three ballot examples"]
fn four_validators_activate_the_anonymous_ballot_candidate_and_replay() -> Result<()> {
    use iroha_crypto::Signature;
    use iroha_data_model::{
        governance::anonymous_ballot::{
            ParliamentBallotPurposeV1, ParliamentCandidateTestingPolicyV1,
            parliament_ballot_qualified_v1,
        },
        isi::{
            SetParameter, parliament_candidate_activation::ScheduleParliamentCandidateActivationV1,
        },
        parameter::Parameter,
        runtime::{
            lifecycle::ChangeSetStatusV1,
            parliament_candidate_activation::{
                ParliamentCandidateActivationCertificateV1, ParliamentCandidateActivationPlanV1,
                parliament_candidate_activation_grant_v1,
            },
        },
    };

    ensure!(
        !parliament_ballot_qualified_v1(),
        "requires an unqualified candidate"
    );
    let context = "governed_activation_anonymous_candidate";
    let builder = builder(context)?.with_genesis_instruction(SetParameter::new(Parameter::Custom(
        parliament_candidate_activation_grant_v1(),
    )));
    // The network drops before its runtime and beacon owners on every error path.
    let provisioned = anonymous_ballot::start_provisioned(builder, context, true)?;
    let (network, runtime, _) = &provisioned;
    check_candidate_genesis(network, true)?;
    let daemon = std::env::var_os("TEST_NETWORK_BIN_IROHAD")
        .ok_or_else(|| eyre!("the matching daemon is required"))?;
    let digest = candidate_daemon_digest(std::fs::File::open(daemon)?)?;
    let client = network.client();
    let tip = harness::tip(&client)?;
    let effective_height = tip
        .checked_add(LEAD_BLOCKS)
        .ok_or_else(|| eyre!("height overflow"))?;
    let draft = harness::draft_on_every_validator(
        network,
        harness::PARLIAMENT_ANONYMOUS,
        effective_height,
        digest,
    )?;
    let founded = harness::runtime_view(&network.peers()[0])?;
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.records.is_empty()
                && view.selection_id_hex == founded.selection_id_hex
                && view.committee == founded.committee,
            "the four validators must agree on their fresh foundation and ordered committee"
        );
    }
    let plan = ParliamentCandidateActivationPlanV1 {
        chain_id: network.chain_id(),
        network_id: network.network_id(),
        change_set: draft.change_set.clone(),
        notice: harness::NOTICE,
        committee: founded
            .committee
            .try_into()
            .map_err(|_| eyre!("expected four validators"))?,
        expires_at_unix_ms: harness::block_time_ms(network, &client, tip)?
            .checked_add(300_000)
            .ok_or_else(|| eyre!("consent expiry overflow"))?,
    };
    let bytes = plan.signing_bytes()?;
    let signatures = plan
        .committee
        .iter()
        .map(|key| {
            let signer = network
                .peers()
                .iter()
                .filter_map(|peer| peer.bls_key_pair())
                .find(|pair| pair.public_key() == key)
                .ok_or_else(|| eyre!("committee member is not a disposable validator"))?;
            Ok(Signature::try_new(signer.private_key(), &bytes)?)
        })
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| eyre!("expected four signatures"))?;
    let certificate = ParliamentCandidateActivationCertificateV1 { plan, signatures };
    certificate.verify()?;
    eprintln!("BALLOT_STAGE stage=activation_consent signatures=4");
    let height = harness::submit_applied(
        &client,
        ScheduleParliamentCandidateActivationV1 { certificate }.into(),
    )?;
    harness::await_height_on_every_peer(network, height)?;
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.selection_id_hex == founded.selection_id_hex
                && view.records.len() == 1
                && view.record(draft.id).is_some_and(|record| {
                    record.status == ChangeSetStatusV1::Scheduled
                        && record.change_set == draft.change_set
                        && record.notice == harness::NOTICE
                        && record.approved_height == height
                        && record.attestations.is_empty()
                }),
            "a validator failed to schedule exactly the authorized un-attested candidate"
        );
    }
    eprintln!("BALLOT_STAGE stage=candidate_scheduled height={height}");
    let scheduled = harness::ScheduledChangeSet {
        id: draft.id,
        change_set: draft.change_set,
    };
    harness::attest_on_every_validator(network, &client, &scheduled)?;
    eprintln!("BALLOT_STAGE stage=candidate_attested validators=4");
    let activated = harness::await_activation(network, &client, scheduled)?;
    eprintln!("BALLOT_STAGE stage=candidate_activated height={effective_height}");
    anonymous_ballot::exercise(
        network,
        runtime,
        digest,
        ParliamentBallotPurposeV1::CandidateTesting(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
        ),
    )?;
    let (network, runtime, _beacon) = provisioned;
    runtime.block_on(network.shutdown_and_release());
    eprintln!(
        "GOVERNED_ACTIVATION_COMPLETE validators=4 addition={} change_set={} height={}",
        harness::PARLIAMENT_ANONYMOUS,
        hex::encode(activated.id.0),
        activated.change_set.effective_height,
    );
    Ok(())
}

/// The queue reports a stable code and deliberately omits the instruction detail.
/// Bind the wire to the single local instruction before submission and check both
/// the admission metadata and the canonical response, never diagnostic text.
fn require_inactive_creator(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
) -> Result<()> {
    const REJECTION: &str = "PRTRY:RUNTIME_REJECTED";
    ensure!(
        status == reqwest::StatusCode::BAD_REQUEST
            && headers
                .get_all("x-iroha-reject-code")
                .iter()
                .map(|v| v.as_bytes())
                .eq([REJECTION.as_bytes()]),
        "expected one runtime rejection at HTTP admission"
    );
    let refusal: iroha_torii_shared::ErrorEnvelope = norito::decode_canonical(body)?;
    ensure!(
        refusal.code() == "definition_inactive"
            && refusal
                .details
                .as_ref()
                .and_then(|d| d.reject_code.as_deref())
                == Some(REJECTION),
        "the selected runtime refused the creator for a different reason"
    );
    Ok(())
}

#[test]
fn an_inactive_creator_needs_the_exact_queue_verdict() -> Result<()> {
    use iroha_torii_shared::{ErrorDetails, ErrorEnvelope};
    use reqwest::{StatusCode, header::HeaderMap};
    let mut headers = HeaderMap::new();
    headers.insert("x-iroha-reject-code", "PRTRY:RUNTIME_REJECTED".parse()?);
    let envelope = |code: &str, reason: &str| {
        norito::encode_canonical(
            &ErrorEnvelope::new(code, "definition_inactive").with_details(ErrorDetails {
                reject_code: Some(reason.to_owned()),
                ..Default::default()
            }),
        )
    };
    let valid = envelope("definition_inactive", "PRTRY:RUNTIME_REJECTED")?;
    let status = StatusCode::BAD_REQUEST;
    require_inactive_creator(status, &headers, &valid)?;
    for bad in [
        envelope("definition_restricted", "PRTRY:RUNTIME_REJECTED")?,
        envelope("definition_inactive", "PRTRY:ADMISSION_DEFERRED")?,
        vec![],
    ] {
        assert!(require_inactive_creator(status, &headers, &bad).is_err());
    }
    assert!(require_inactive_creator(StatusCode::SERVICE_UNAVAILABLE, &headers, &valid).is_err());
    assert!(require_inactive_creator(status, &HeaderMap::new(), &valid).is_err());
    headers.append("x-iroha-reject-code", "PRTRY:RUNTIME_REJECTED".parse()?);
    assert!(require_inactive_creator(status, &headers, &valid).is_err());
    Ok(())
}

/// Submit `instruction` and require the verdict that the selected runtime has no such definition.
/// A diagnostic about funding, signing, notice or policy is another verdict.
async fn require_inactive(
    client: &iroha::blocking::Client,
    instruction: iroha_data_model::isi::InstructionBox,
) -> Result<()> {
    use iroha::client::{AccountTransactionDraft, FeeQuoteRequest};
    use iroha_data_model::transaction::FeePaymentIntent;
    let account = client.account_client();
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        [instruction],
        FeePaymentIntent::authority(Vec::new(), None),
        Default::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "fee quote changed the payer or gas bound"
    );
    payload.fee_payment = quote.intent;
    let signed = account.sign_transaction(payload)?;
    let endpoint = client
        .client()
        .endpoint()
        .join(iroha_torii_shared::route_catalog::pipeline::TRANSACTION.path())?;
    let mut response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .build()?
        .post(endpoint)
        .header("Content-Type", "application/x-norito")
        .header("Accept", "application/x-norito")
        .body(signed.encode_wire_v1()?)
        .send()
        .await?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len().saturating_add(chunk.len()) <= 64 * 1024,
            "oversized transaction response"
        );
        body.extend_from_slice(&chunk);
    }
    require_inactive_creator(response.status(), response.headers(), &body)
}

#[test]
#[ignore = "T4 requires four disposable validators and the signed candidate-only genesis"]
fn candidate_genesis_alone_cannot_admit_a_runtime_vote_or_schedule_an_addition() -> Result<()> {
    use iroha_data_model::{
        governance::anonymous_ballot::{
            AnonymousRuntimeUpgradeRequestV1, CreateAnonymousRuntimeUpgradeAttemptV1,
            ParliamentCandidateTestingPolicyV1,
        },
        isi::SetParameter,
        parameter::Parameter,
        runtime::lifecycle::RuntimeUpgradeActionV1,
    };

    let context = "parliament_candidate_only_t4";
    // Change just the candidate policy on the same baseline as the activation prefix.
    // The positive voting fixture also shortens the native epoch and needs a provisioned
    // beacon session before that boundary. Neither is part of this admission control.
    let policy = ParliamentCandidateTestingPolicyV1::CANDIDATE_V1.to_custom_parameter()?;
    let control =
        builder(context)?.with_genesis_instruction(SetParameter::new(Parameter::Custom(policy)));
    let (network, runtime) = sandbox::start_network_blocking_or_skip(control, context)?
        .ok_or_else(|| eyre!("candidate-only control requires real localhost sockets"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4, "four validators required");
    let parameter = check_candidate_genesis(&network, false)?;
    let before = harness::runtime_view(&network.peers()[0])?;
    let client = network.client();
    let height = harness::tip(&client)? + LEAD_BLOCKS;
    let draft = harness::draft_on_every_validator(
        &network,
        harness::PARLIAMENT_ANONYMOUS,
        height,
        [0x37; 32],
    )?;

    // Submit the genuine source-bound creator against the release's own draft. A diagnostic
    // about funding, signing, notice or proposal policy would prove nothing about installation.
    let instruction =
        iroha_data_model::isi::InstructionBox::from(CreateAnonymousRuntimeUpgradeAttemptV1 {
            request: AnonymousRuntimeUpgradeRequestV1::Initial {
                action: RuntimeUpgradeActionV1::Schedule(draft.change_set),
                provenance: Vec::new(),
            },
        });
    ensure!(
        iroha_data_model::isi::instruction_wire_id(&instruction)
            == Some(CreateAnonymousRuntimeUpgradeAttemptV1::WIRE_ID),
        "unexpected runtime creator wire"
    );
    runtime.block_on(require_inactive(&client, instruction))?;
    harness::carry_to_height(
        &network,
        &client,
        height + 1,
        "candidate-only negative control",
    )?;
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        let parameters = peer.client().client().get_parameters()?;
        ensure!(
            parameters.custom().get(parameter.id()) == Some(&parameter)
                && view.selection_id_hex == before.selection_id_hex
                && view.records.is_empty(),
            "candidate-only policy changed the founded selection or recorded a schedule"
        );
    }
    Ok(())
}
