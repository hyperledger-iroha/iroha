#!/usr/bin/env python3
"""Source contract for the isolated four-validator Parliament PR corridor."""

from __future__ import annotations

import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
RUNNER = ROOT / "ci/check_sora_parliament_lifecycle.sh"
WORKFLOW = ROOT / ".github/workflows/pr.yml"
MANIFEST = ROOT / "integration_tests/Cargo.toml"
CORRIDOR = ROOT / "integration_tests/tests/sora_parliament_lifecycle_smoke.rs"
NO_RESULT_PATHS = ROOT / "integration_tests/tests/sora_parliament_no_result_paths.rs"
FAILURE_PATHS = ROOT / "integration_tests/tests/sora_parliament_failure_paths.rs"
FUNDED = ROOT / "integration_tests/tests/sora_parliament_funded.rs"
ENACTMENT = ROOT / "integration_tests/tests/sora_parliament_enactment.rs"
REPLAY = ROOT / "integration_tests/tests/sora_parliament_replay.rs"
SUPPORT = ROOT / "integration_tests/tests/sora_parliament_lifecycle_support.rs"
NATIVE_FINALITY = ROOT / "integration_tests/tests/sora_parliament_finality.rs"
COMMITTEE_ROTATION = ROOT / "integration_tests/tests/sora_parliament_committee_rotation.rs"
USER_CONFIG = ROOT / "crates/iroha_config/src/parameters/user.rs"
ACTUAL_CONFIG = ROOT / "crates/iroha_config/src/parameters/actual.rs"
TEST_NETWORK = ROOT / "crates/iroha_test_network/src/lib.rs"
DAEMON = ROOT / "crates/irohad/src/main.rs"
BEACON = ROOT / "crates/iroha_core/src/beacon.rs"
BEACON_TEST_SIGNER = (
    ROOT / "crates/iroha_core/src/beacon/parliament_test_network_signer.rs"
)
BEACON_LIFECYCLE = ROOT / "crates/iroha_core/src/sumeragi/epoch_beacon/producer.rs"
BEACON_PRODUCER_TESTS = ROOT / "crates/iroha_core/src/sumeragi/epoch_beacon/producer/tests.rs"
ECONOMIC_READ_GUARDS = (
    "assert_eq!(head.network, network.network_id());",
    "assert_eq!(&head.account, transaction.authority());",
    "assert_eq!(receipt.operation, id);",
    "observer.get_economic_order(business)?",
    "assert!(order.status.is_none());",
    "observer.get_economic_petition(facility, business)?",
    "assert!(petition.docket.is_none());",
    "observer.get_economic_participation(facility)?",
    "assert_eq!(participation.refusal, Some(RefusalV1::Closed));",
    "observer.get_own_economic_participation(facility)?",
    "assert_eq!(own.account, head.account);",
    "assert!(own.assignment.is_none());",
    "assert_eq!(order.height, height);",
    "assert_eq!(petition.height, height);",
    "assert_eq!(participation.height, height);",
    "assert_eq!(own.height, height);",
)
MANDATORY_NPOS_TEST_NAME = (
    "four_validator_mandatory_npos_epoch_boundary_threshold_beacon_release_gate"
)
FAIL_CLOSED_NPOS_TEST_NAME = (
    "four_validator_mandatory_npos_beacon_fails_closed_below_threshold"
)
GOVERNANCE_ISOLATION_TEST_NAME = (
    "four_validator_pending_parliament_request_never_blocks_unrelated_work_or_restart"
)
NO_RESULT_TEST_NAME = (
    "four_validator_public_finding_no_result_retries_take_later_native_slots"
)
COMMITTEE_ROTATION_TEST_NAME = (
    "four_validator_certified_rotation_moves_mandatory_pulse_to_successor_session"
)
SORTITION_ONLY_CORRIDOR_TEST_NAMES = (
    MANDATORY_NPOS_TEST_NAME,
    FAIL_CLOSED_NPOS_TEST_NAME,
    GOVERNANCE_ISOLATION_TEST_NAME,
    NO_RESULT_TEST_NAME,
    "four_validator_hidden_capacity_retains_then_releases_citizenship_bond",
    COMMITTEE_ROTATION_TEST_NAME,
)
NO_RESULT_RESTART_CONTRACT_ABSENCE = '''assert_governed_contract_absent(
        &restart_peer.client(),
        contract_address,
        "public-finding restart effect isolation",
    )
    .await?;'''
EXACT_INACTIVE_CONTRACT_PROJECTION = '''if object.len() != 3
        || object.get("found").and_then(norito::json::Value::as_bool) != Some(false)
        || object
            .get("contract_address")
            .and_then(norito::json::Value::as_str)
            != Some(contract_address.as_ref())
        || object
            .get("dataspace")
            .and_then(norito::json::Value::as_str)
            != Some("universal")'''
EXACT_NON_BOUNDARY_PULSE_ABSENCE = '''assert_no_global_beacon_pulse_at(
        &client,
        pulse_height - 1,
        "an unrequested non-boundary height must not emit a global pulse",
        &network,
    )
    .await?;'''
EXACT_ABSENCE_CLASSIFICATION_MARKERS = (
    "fn assert_governed_contract_absent(",
    ".get_gov_contract_response(&contract_address)",
    '.wrap_err_with(|| format!("{label}: inactive governed-contract lookup failed"))?;',
    "response.status() != iroha::http::StatusCode::OK",
    "expected governed-contract HTTP 200",
    '''let projection: norito::json::Value = norito::json::from_slice(response.body())
        .wrap_err_with(|| format!("{label}: inactive governed-contract response is not JSON"))?;''',
    EXACT_INACTIVE_CONTRACT_PROJECTION,
    "expected the exact inactive governed-contract projection",
    "fn assert_asset_not_found(client: &Client, asset_id: &AssetId, label: &str)",
    "let query = FindAssetById::new(asset_id.clone());",
    "query.asset_id(),",
    '"{label}: bind the exact requested asset"',
    "move || Ok(client.query_single(query))",
    "match read_on_dedicated_thread({",
    "Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(",
    "FindError::Asset(missing),",
    ")))) if missing.as_ref() == asset_id => Ok(()),",
    "Ok(asset) => Err(eyre!(",
    "expected asset `{asset_id}` to be absent, but the query returned `{}`",
    "expected typed absence of exact asset `{asset_id}",
    "fn assert_no_global_beacon_pulse_at(client: &Client, height: u64, label: &str, network: &iroha_test_network::Network,)",
    "fn exact_block(client: &Client, height: u64, network: &iroha_test_network::Network,) -> Result<SignedBlock>",
    "NonZeroU64::new(height)",
    ".get_sumeragi_finality_proof(requested_height, root_scope)",
    "read finalized block for exact height {height}",
    "decode_framed_signed_block(&proof.block_wire)",
    "if block.header().height() != requested_height",
    "finality proof returned height",
    "if block.header() != proof.block_header",
    "finality proof header differs from its finalized block",
    """let (_, verified) = finality::certified_block(network, client, height)
        .await
        .wrap_err_with(|| format!("{label}: exact certified block is unavailable"))?;""",
    "if verified.commitment().beacon.is_some() {",
    EXACT_NON_BOUNDARY_PULSE_ABSENCE,
)
CAPACITY_DOMAIN_REGISTRATION = (
    ".with_genesis_instruction(Register::domain(Domain::new(citizenship_domain.clone())))"
)
CAPACITY_ASSET_REGISTRATION = (
    ".with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric("
)
CAPACITY_EXACT_ASSET = '''citizenship_asset_definition.clone(),
            "Citizenship Bond".to_owned(),
            AssetBalancePolicy::Global,
            None,'''
CAPACITY_ACCOUNT_REGISTRATION = (
    ".with_genesis_instruction(Register::account(Account::new(citizen.clone())))"
)
CAPACITY_BOND_MINT = ".with_genesis_instruction(Mint::asset_quantity("
CAPACITY_CITIZEN_REGISTRATION = ".with_genesis_instruction(RegisterCitizen {"
PARLIAMENT_FAILURE_PATH_MARKERS = {
    "four_validator_hidden_capacity_retains_then_releases_citizenship_bond": (
        'DomainId::try_new("parliament-bond", "universal")?',
        'AssetDefinitionId::derive_from_components(citizenship_domain.clone(), "xor".parse()?)',
        "&citizenship_domain,\n        &citizenship_asset_definition,",
        "prove the bonded citizen passes admission and fees",
        '"hidden-capacity citizen admission control",',
        "retryable hidden-capacity evidence must retain the bond",
        "cause.downcast_ref::<iroha::client::TransactionFinalityFailure>()",
        'failure.response().status.kind,\n                    "Rejected",',
        "failure.response().status.block_height,\n                    Some(control_height + 1),",
        "GovernanceAttemptStatusV1::Rejected",
        "assert_asset_not_found(",
        "genesis citizenship escrow custody",
        "pre-request capacity evidence must not consume or demand a beacon pulse",
        "assert_no_global_beacon_pulse_at(",
        "returned_bond.value(),\n        &Quantity::from(CAPACITY_BOND_AMOUNT)",
        "terminal rejection must release the exact citizenship collateral",
        "restored_bond.value(),\n        &Quantity::from(CAPACITY_BOND_AMOUNT)",
        "restart must retain the released owner balance",
    ),
}
PARLIAMENT_NETWORK_TEST_ATTRIBUTE = "#[test]"


def read_corridor_source() -> str:
    """Read the lifecycle target together with its source-budget support module."""

    return "\n".join(
        (
            CORRIDOR.read_text(encoding="utf-8"),
            NO_RESULT_PATHS.read_text(encoding="utf-8"),
            FAILURE_PATHS.read_text(encoding="utf-8"),
            ENACTMENT.read_text(encoding="utf-8"),
            REPLAY.read_text(encoding="utf-8"),
            FUNDED.read_text(encoding="utf-8"),
            SUPPORT.read_text(encoding="utf-8"),
            NATIVE_FINALITY.read_text(encoding="utf-8"),
            COMMITTEE_ROTATION.read_text(encoding="utf-8"),
        )
    )


MANDATORY_NPOS_TEST = re.compile(
    rf"(?ms)^{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {MANDATORY_NPOS_TEST_NAME}\(\) -> Result<\(\)> \{{\n"
    r".*?^\}\n"
    rf"\nasync fn {MANDATORY_NPOS_TEST_NAME}_impl\(\)\s*"
    r"-> Result<\(\)>\s*\{\n.*?^\}\n"
    rf"(?=\n{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {FAIL_CLOSED_NPOS_TEST_NAME}\(\))"
)
FAIL_CLOSED_NPOS_TEST = re.compile(
    rf"(?ms)^{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {FAIL_CLOSED_NPOS_TEST_NAME}\(\) -> Result<\(\)> \{{\n"
    r".*?^\}\n"
    rf"\nasync fn {FAIL_CLOSED_NPOS_TEST_NAME}_impl\(\)\s*"
    r"-> Result<\(\)>\s*\{\n"
    r".*?^\}\n"
    rf"(?=\n{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {GOVERNANCE_ISOLATION_TEST_NAME}\(\))"
)
GOVERNANCE_ISOLATION_TEST = re.compile(
    rf"(?ms)^{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {GOVERNANCE_ISOLATION_TEST_NAME}\(\) -> Result<\(\)>\s*\{{\n"
    r".*?^\}\n"
    r"\n(?:// [^\n]*\n)*"
    rf"async fn {GOVERNANCE_ISOLATION_TEST_NAME}_impl\(\)\s*"
    r"-> Result<\(\)>\s*\{\n"
    r".*?^\}\n"
    rf"(?=\n{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {NO_RESULT_TEST_NAME}\(\))"
)
NO_RESULT_TEST = re.compile(
    rf"(?ms)^{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {NO_RESULT_TEST_NAME}\(\) -> Result<\(\)>\s*\{{\n"
    r".*?^\}\n"
    r"\n(?:// [^\n]*\n)*"
    rf"async fn {NO_RESULT_TEST_NAME}_impl\(\)\s*"
    r"-> Result<\(\)>\s*\{\n"
    r".*?^\}\n"
    r"(?=\n#\[test\]\nfn parliament_network_corridor_has_no_legacy_or_consensus_bypass_surface\(\))"
)
COMMITTEE_ROTATION_TEST = re.compile(
    rf"(?ms)^{re.escape(PARLIAMENT_NETWORK_TEST_ATTRIBUTE)}\n"
    rf"fn {COMMITTEE_ROTATION_TEST_NAME}\(\) -> Result<\(\)> \{{\n"
    r".*?^\}\n"
    rf"\nasync fn {COMMITTEE_ROTATION_TEST_NAME}_impl\(\)\s*"
    r"-> Result<\(\)>\s*\{\n"
    r".*?^\}\n"
)
COMMITTEE_ROTATION_CONSTANTS = (
    "const ROTATION_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 16;",
    "const ROTATION_TARGET_EPOCH: u64 = 2;",
)
# Core installs a successor beacon key only as the session of a certified committee-transition
# preparation. Each marker occurs exactly once in the corridor body, compared without
# formatting whitespace, so removing any one of them is detectable.
COMMITTEE_ROTATION_MARKERS = (
    # Four NPoS validators, the positive fault profile and one signed sixteen-block epoch.
    "let builder = with_signed_npos_epoch(\n        NetworkBuilder::new()",
    ".with_peers(VALIDATOR_COUNT)",
    ".with_npos_consensus()",
    ".with_parliament_beacon_signer_modes(POSITIVE_BEACON_SIGNER_MODES)",
    "}),\n        ROTATION_NPOS_EPOCH_LENGTH_BLOCKS,\n    );",
    "certified_npos_epoch_length(&network, &client).await?,\n"
    "        ROTATION_NPOS_EPOCH_LENGTH_BLOCKS,",
    # The genesis committee installs the bootstrap session, which signs the first pulse.
    "let incumbent_record = deterministic_parliament_beacon_key_record_v1(",
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        first_pulse_height,",
    "assert_eq!(first_pulse.session_id, incumbent_record.session.session_id);",
    # The selecting boundary's certified result freezes the attempt of the epoch after next.
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        selecting_boundary,",
    "finality::certified_block(&network, &client, selecting_boundary).await?;",
    ".and_then(|boundary| boundary.preparation.clone())",
    ".validate_against_preparing_authorization(&preparing_authorization)",
    "assert_eq!(preparation.target_epoch, ROTATION_TARGET_EPOCH);",
    "assert_eq!(preparation.authority_generation, 1);",
    "assert_eq!(frozen_transition.preparation, preparation);",
    # The successor transcript is the attempt's exact session over the ordered target roster.
    "session_id: preparation\n            .beacon_session_id()",
    "attempt_id: transition_id,",
    "authority_generation: preparation.authority_generation,",
    "roster_hash: global_threshold_beacon_roster_hash_v1(&target_roster),",
    "successor_dkg.start_height > preparation.selection_height",
    "successor_dkg.acceptances_end_height < preparation.first_height - 1",
    "deterministic_parliament_beacon_key_record_for_session_v1(\n        successor_dkg,\n"
    "        &ordered_validator_signing_keys(&network, &target_roster)?,",
    "assert_eq!(successor_record.session.adaptive_dkg.session, successor_dkg);",
    "successor_record.session.group_public_key, incumbent_record.session.group_public_key,",
    # The incumbent quorum certifies it as pending, replacing nothing yet.
    "authorizing_roster, incumbent_roster,",
    "lifecycle_certificate_replacing(",
    "Some(incumbent_record.session.session_id),\n                successor_record.session.session_id,",
    "certified.pending_beacon_session.as_ref(),\n        Some(&successor_record.session),",
    "horizon.active_session_id,\n            Some(incumbent_record.session.session_id),",
    # A target owner binds the credentials and every target seat proves its share custody.
    "ValidatorCommitteeOperationV1::PrepareCredentials(",
    "assert_eq!(credentialed.credentials, Some(credentials));",
    "for (index, seat) in target_roster.iter().enumerate() {",
    ".readiness_context(validator_index)",
    "TestNetworkParliamentBeaconPartialSignerV1::try_new(",
    "prove_global_threshold_beacon_seat_readiness_v1(\n            &seat_custody,\n"
    "            &successor_session,",
    "ValidatorCommitteeOperationV1::AdmitSeat(",
    "(0..u32::try_from(VALIDATOR_COUNT)?).collect::<Vec<_>>(),",
    "prepared_height < cutoff_pulse_height,",
    # The incumbent session signs the pulse that selects the activating boundary.
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        cutoff_pulse_height,",
    "assert_eq!(cutoff_pulse.session_id, incumbent_record.session.session_id);",
    "&cutoff_pulse,\n        &incumbent_session,",
    # The incumbent boundary certificate activates the prepared generation and session.
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        activating_boundary,",
    "assert_eq!(activated.decision, ValidatorEpochDecisionV1::Activate);",
    "assert_eq!(activated.authority_id, target_authority_id);",
    "assert_eq!(activated.transition_id, transition_id);",
    "activated.beacon,\n        BeaconEpochBindingV1::Installed(successor_binding)",
    "assert_eq!(boundary.next.committee, preparation.committee);",
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        rotated_height,",
    "horizon.active_session_id,\n            Some(successor_record.session.session_id),",
    "assert_eq!(context.authorization, activated);",
    "assert_eq!(terminal.outcome, Some(activated));",
    # The mandatory pulse keeps finalizing on the successor session after the rotation.
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        successor_pulse_height,",
    "successor_pulse.session_id,\n        successor_record.session.session_id",
    "&successor_pulse,\n        &successor_session,",
    "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
    "        retained_boundary + 1,",
    "assert_eq!(context.leader_seed, retained_seed);",
    "authorization.decision,\n            ValidatorEpochDecisionV1::RetainAndCancel",
    # The whole prefix authenticates against signed genesis.
    "finality::visit_certified_prefix(",
    "expected_pulses.get(&height).copied(),",
    "assert_eq!(committee, rotated_roster);",
    "assert_eq!(authorization.authority_generation, 1);",
)
COMMITTEE_ROTATION_COUNTS = (
    ("agreed_mandatory_pulse(", 3),
    ("verify_pulse_on_session(", 3),
    ("global_threshold_beacon_npos_successor_seed_v1(", 2),
    ("!status.is_halted()", 2),
)
COMMITTEE_ROTATION_HELPER_MARKERS = {
    "agreed_mandatory_pulse": (
        "await_every_validator(network, height, label).await?;",
        "pulses.push(pulse_at(&peer.client(), height, network).await?);",
        "pulses.windows(2).all(|pair| pair[0] == pair[1])",
        "|| pulse.round != 0",
    ),
    "verify_pulse_on_session": (
        "finality::certified_pulse_context(network, client, pulse.height, pulse).await?;",
        "verify_finalized_global_threshold_beacon_pulse_v1(",
    ),
    "target_owner_client": (
        "&owner.account_id(),",
        "owner.streaming_key_pair().private_key().clone(),",
    ),
    "validated_beacon_session": (
        "validate_global_threshold_beacon_session_v1(session, &binding, budget)",
    ),
}
# A sortition slot is the first consensus-native pulse height at or after the frozen delay
# and above every earlier generation slot. The wait for it is governance-local.
SORTITION_SLOT_HELPER_MARKERS = {
    "with_signed_npos_epoch": (
        "epoch_length_blocks: NonZeroU64::new(epoch_length_blocks)",
        "evidence_horizon_blocks: epoch_length_blocks * 2,",
        "slashing_delay_blocks: epoch_length_blocks,",
        "SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),",
        "SetParameter::new(Parameter::Custom(npos.into_custom_parameter(),))",
    ),
    "certified_npos_epoch_length": (
        "finality::certified_block(network, client, height).await?;",
        "let epoch_length_blocks = authorization.last_height / epochs;",
        "(height - 1) / epoch_length_blocks != authorization.epoch",
    ),
    "require_beacon_horizon": (
        "move || client.get_sumeragi_status()",
        "if let Some(horizon) = status.beacon_horizon {",
        "return Ok((status, horizon));",
        "if Instant::now() >= deadline {",
        "the validator never published its native beacon horizon",
    ),
    "observe_exact_height": (
        "if observed_height == expected_height {",
        "if observed_height > expected_height {",
        "if Instant::now() >= deadline {",
    ),
    "aligned_native_pulse_height": (
        ".checked_add(epoch_length_blocks - 1 - earliest % epoch_length_blocks)",
    ),
    "expected_sortition_slot": (
        "let epoch_length_blocks = certified_npos_epoch_length(network, client).await?;",
        "attempt.sortition_pulse_epoch_length_blocks() != epoch_length_blocks",
        ".checked_add(attempt.sortition_pulse_delay_blocks())",
        "Some(previous) => delayed.max(",
        "aligned_native_pulse_height(earliest, epoch_length_blocks)?;",
    ),
    "await_native_sortition_pulse": (
        "advance_to_height_with_carriers(network, client, slot, label).await?;",
        "pulses.push(pulse_at(&peer.client(), slot, network).await?);",
        "if !pulses.windows(2).all(|pair| pair[0] == pair[1]) {",
        "if pulse.height != slot || pulse.network_id != network.network_id() {",
    ),
    "cross_native_boundary_after_pulse": (
        "if boundary_height % epoch_length_blocks != 0 {",
        "advance_to_height_with_carriers(network, client, successor_height, label).await?;",
        "context.authorization.epoch != successor_epoch",
        "context.authorization.last_height != boundary_height + epoch_length_blocks",
        "!= global_threshold_beacon_npos_successor_seed_v1(pulse, boundary_height, successor_epoch,)",
    ),
}
RETIRED_SORTITION_SLOT_RULES = (
    "request_height + 4",
    ".checked_add(CAPACITY_SORTITION_DELAY_BLOCKS)",
    "the demanded sortition threshold-beacon effect",
    "network.ensure_blocks(sortition_pulse_height).await?;",
)
# The isolation corridor's decisive assertions, in source order. The first group is the one
# that fails on the retired behaviour: the chain stalled at `request_height + delay`.
GOVERNANCE_ISOLATION_MARKERS = (
    "enactment::builder_with_signer_modes(",
    "FAIL_CLOSED_BEACON_SIGNER_MODES,",
    "SumeragiNposParameters::default().epoch_length_blocks.get(),",
    "let (_, horizon) = require_beacon_horizon(",
    "horizon.active_session_id.is_none(),",
    "transition: ParliamentLifecycleTransitionV1::RegisterInitialSortition,",
    ".checked_add(pending.sortition_pulse_delay_blocks())",
    "let pending_slot = aligned_native_pulse_height(retired_slot, epoch_length_blocks)?;",
    "epoch_length_blocks - 1,",
    "isolation_tip < pending_slot - 1,",
    "BodyElectionAttemptStatusV1::AwaitingPulse",
    "election.attempt().request.pulse_height,",
    "assert!(election.pulse_id().is_none());",
    "retired_slot - 1,",
    "// BASELINE-FAILING ASSERTION:",
    "network.ensure_blocks(retired_slot).await?;",
    "a pending Parliament request must not stall the chain at its retired mid-epoch slot",
    "pending.sortition_pulse_delay_blocks() + ISOLATION_CARRIERS_PAST_RETIRED_SLOT - 1,",
    "let tip_hash = exact_block(&client, isolation_tip, &network).await?.hash();",
    "for height in request_height..=isolation_tip {",
    "a pending Parliament request must not create a global beacon pulse",
    "response.state_payload_hex, pending_payload,",
    "let (status, horizon) = require_beacon_horizon(",
    "a pending Parliament request must not fail-stop a validator",
    "assert_eq!(horizon.epoch_length_blocks, epoch_length_blocks);",
    "assert_ne!(horizon.next_required_pulse_height, Some(retired_slot));",
    "horizon.next_required_pulse_height,\n            Some(pending_slot),",
    "restart_peer.shutdown_if_started().await,",
    "restart_peer.start_checked(config_layers.iter(), None),",
    "restart_peer.once_block(isolation_tip),",
    "restarted_response.state_payload_hex, pending_payload,",
    "let final_tip = isolation_tip + ISOLATION_CARRIERS_AFTER_RESTART;",
    "restart_peer.once_block(final_tip)",
    "for height in isolation_tip..=final_tip {",
    "assert_eq!(response.state_payload_hex, pending_payload);",
)
GOVERNANCE_ISOLATION_CONSTANTS = (
    "const ISOLATION_CARRIERS_PAST_RETIRED_SLOT: u64 = 12;",
    "const ISOLATION_CARRIERS_AFTER_RESTART: u64 = 3;",
    "pub const CORRIDOR_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 128;",
)
# A pulse never creates a block (specs/sumeragi.md): real work carries the pre-boundary
# block, and its leader starts pulse production only after selecting it.
PULSE_PROGRESSION = '''advance_to_height_with_carriers(
        &network,
        &client,
        pulse_height,
        "mandatory pre-boundary pulse height",
    )
    .await?;'''
FAIL_CLOSED_PULSE_CARRIER = '''admit_parliament_height_carrier(
        &client,
        [Log::new(
            Level::INFO,
            "carry the below-threshold mandatory pulse".to_owned(),
        )],
    )
    .await?;'''
BOUNDARY_PROGRESSION = '''advance_to_height_with_carriers(
        &network,
        &client,
        boundary_height,
        "mandatory epoch boundary",
    )
    .await?;'''
SUCCESSOR_PROGRESSION = '''advance_to_height_with_carriers(
        &network,
        &client,
        boundary_height + 1,
        "first height of the successor epoch",
    )
    .await?;'''
SUCCESSOR_SEED_EQUALITY = (
    "assert_eq!(context.leader_seed, successor_seed);"
)
RETAINED_AUTHORITY_MARKERS = (
    "finality::visit_certified_prefix(\n"
    "        &network,\n"
    "        &client,\n"
    "        second_boundary_height + 1,\n"
    "        move |proof, verified| {",
    "original_authority = Some((\n"
    "                    context.authorization.authority_generation,\n"
    "                    context.authorization.authority_id,\n"
    "                ));",
    "assert_eq!(\n"
    "                (\n"
    "                    context.authorization.authority_generation,\n"
    "                    context.authorization.authority_id,\n"
    "                ),\n"
    "                original_authority.unwrap()\n"
    "            );",
    "assert_eq!(context.da_layout, recommended_data_availability_layout());",
    "assert_eq!(context.committee.len(), VALIDATOR_COUNT);",
    "assert_eq!(context.authorization.epoch, expected_epoch);",
    "assert_eq!(context.leader_seed, expected_seed);",
    "assert_eq!(context.authorization.last_height, expected_end);",
    "ValidatorEpochDecisionV1::RetainAndCancel",
    "ValidatorEpochDecisionV1::Retain",
    "assert_eq!(authorization.transition_id, [0; 32]);",
    "authorization.beacon,",
    "session_id: expected_session,",
    "transcript_hash: expected_transcript,",
    "assert_eq!(successor_pulse.session_id, beacon_record.session.session_id);",
    "assert_eq!(successor_pulse.session_id, pulse.session_id);",
)
NATIVE_FINALITY_MARKERS = (
    "letprovisioned=network.native_genesis_provisioning_bundle()?;",
    "letgenesis=iroha_genesis::validate_prepared_genesis_bundle("
    "&provisioned.signed_wire,&manifest,&provisioned.public_key,provisioned.block_hash,)?;",
    "ifiroha_data_model::NetworkId::from_genesis_hash(genesis.expected_hash())"
    "!=network.network_id()||genesis.consensus_metadata().sumeragi_context.da_layout"
    "!=recommended_data_availability_layout(){returnErr(eyre!("
    '"ParliamentsignedgenesisnetworkormandatoryRS16layoutdiffers"));}',
    "ifvalidators.len()!=VALIDATOR_COUNT{returnErr(eyre!("
    '"Parliamentrequiresexactlyfoursigned-genesisvalidators"));}',
    "letmutverifier=SumeragiFinalityVerifier::new("
    "genesis.block(),network.chain_id().as_ref(),validators)?;",
    "fornextin1..=height{",
    "letproof=client.get_sumeragi_finality_proof("
    "NonZeroU64::new(next).unwrap(),verifier.root_scope())?;",
    "letauthenticated=verifier.verify(&proof)?;",
    "ifproof.committee.len()!=VALIDATOR_COUNT||members!=expected_members{returnErr(eyre!("
    '"certifiedParliamentcommitteediffersfromtheindependentfour-validatorroster"));}',
    "ifnext>1{",
    "letqc:iroha_sumeragi::message::Qc=norito::decode_canonical(certificate.commit_qc())?;",
    "ifqc.signers.count_ones()!=3{returnErr(eyre!("
    '"Parliamentsuccessorrequiresexactlythreeequalvalidatorvotes"));}',
    "ifInstant::now()>=deadline{returnErr(eyre!("
    '"Parliamentcontiguousfinalityverificationexceededitsdeadline"));}',
    "visit(&proof,&authenticated)?;",
)
POSITIVE_BEACON_MODES = """constPOSITIVE_BEACON_SIGNER_MODES:[ParliamentBeaconSignerMode;VALIDATOR_COUNT]=[ParliamentBeaconSignerMode::Valid,ParliamentBeaconSignerMode::Valid,ParliamentBeaconSignerMode::Absent,ParliamentBeaconSignerMode::Invalid,];"""
FAIL_CLOSED_BEACON_MODES = """constFAIL_CLOSED_BEACON_SIGNER_MODES:[ParliamentBeaconSignerMode;VALIDATOR_COUNT]=[ParliamentBeaconSignerMode::Valid,ParliamentBeaconSignerMode::Absent,ParliamentBeaconSignerMode::Absent,ParliamentBeaconSignerMode::Invalid,];"""
FAIL_CLOSED_STATUS_REQUEST_BOUND = """letstatus_poll_request_timeout=status_poll_window.checked_div(requests_per_sweep).unwrap_or(Duration::ZERO).max(Duration::from_millis(1)).min(Duration::from_secs(5));"""
FAIL_CLOSED_ACTIVATION_DEADLINE = (
    "letactivation_deadline=Instant::now().checked_add(status_poll_window)"
)
FAIL_CLOSED_TIMEOUT = """letunexpected_pulse_height=tokio::time::timeout(FAIL_CLOSED_BEACON_OBSERVATION_WINDOW,network.peers()[0].once_block(pulse_height),).await;"""
FAIL_CLOSED_POST_OBSERVATION_DEADLINE = (
    "letpost_observation_deadline=Instant::now().checked_add(status_poll_window)"
)
SORANET_POW_CORRIDOR_MARKERS = (
    '.write(["network","soranet_handshake","pow","puzzle","memory_kib",],i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),)',
    '.write(["network","soranet_handshake","pow","puzzle","time_cost"],1_i64,)',
    '.write(["network","soranet_handshake","pow","puzzle","lanes"],1_i64,)',
)
SORANET_POW_REQUIRED_OVERRIDE = (
    '["network","soranet_handshake","pow","required"]'
)
PARLIAMENT_CRYPTO_WORKFLOW_MARKERS = (
    'workspaces: ". -> ${{ env.CARGO_TARGET_DIR }}"',
    "SORA_PARLIAMENT_CRYPTO_EVIDENCE_DIR: target/sora-parliament-crypto-evidence-",
    'readonly evidence_dir="$PWD/$SORA_PARLIAMENT_CRYPTO_EVIDENCE_DIR"',
    "pytest==9.0.3",
    "scripts/tests/check_sora_parliament_crypto_bench_test.py",
    "IROHA_PARLIAMENT_CRYPTO_ALLOCATION_EVIDENCE_V1",
    "cargo bench --locked -p iroha_crypto --bench parliament_crypto",
    "parliament_crypto_allocation_budgets.json",
    "--write-report",
    "--verify-report",
    "SHA256SUMS",
    "name: sora-parliament-crypto-${{ github.sha }}-${{ github.run_id }}-${{ github.run_attempt }}",
    "if-no-files-found: error",
    "retention-days: 90",
)


class ContractError(AssertionError):
    """Raised when the source-only corridor contract is incomplete."""


def require(condition: bool, message: str) -> None:
    """Fail the source contract with one stable diagnostic."""

    if not condition:
        raise ContractError(message)


def validate_runner(source: str) -> None:
    """Validate the exact debug prebuild and no-skip execution corridor."""

    required = (
        "cargo build --locked",
        "--features test-network-parliament-signers",
        "TEST_NETWORK_BIN_IROHAD_PARLIAMENT_SIGNERS",
        "IROHA_TEST_SKIP_BUILD=1",
        "IROHA_TEST_REQUIRE_NETWORK=1",
        "IROHA_FAIL_ON_SANDBOX_SKIP=1",
        "cargo test --locked",
        "--features parliament-test-signers",
        "--test sora_parliament_lifecycle_smoke",
        "--test-threads=1",
    )
    for marker in required:
        require(marker in source, f"Parliament runner lost `{marker}`")
    require("--release" not in source, "test signer runner must remain debug-only")
    require(source.count("cargo build ") == 1, "runner needs one exact daemon prebuild")
    require(source.count("cargo test ") == 1, "runner needs one exact test invocation")
    require(
        source.index("cargo build ")
        < source.index("TEST_NETWORK_BIN_IROHAD_PARLIAMENT_SIGNERS")
        < source.index("cargo test "),
        "runner must prebuild, pin the exact daemon, then run the test",
    )


def validate_workflow(source: str) -> None:
    """Validate that PR CI schedules the isolated runner on four-peer capacity."""

    job = re.search(
        r"(?ms)^  sora_parliament_lifecycle:\n(?P<body>.*?)(?=^  [a-zA-Z0-9_-]+:\n|\Z)",
        source,
    )
    require(job is not None, "PR workflow does not schedule the Parliament corridor")
    body = job.group("body")
    for marker in (
        "runs-on: ubuntu-24.04",
        "CARGO_TARGET_DIR: target/sora-parliament-lifecycle",
        "python3 -I -S scripts/tests/sora_parliament_lifecycle_corridor_source_test.py",
        "bash ci/check_sora_parliament_lifecycle.sh",
        "bash ci/check_sora_parliament_economics.sh",
        *PARLIAMENT_CRYPTO_WORKFLOW_MARKERS,
    ):
        require(marker in body, f"Parliament PR job lost `{marker}`")
    require(
        body.count("cargo bench --locked -p iroha_crypto --bench parliament_crypto") == 2,
        "Parliament crypto evidence needs one allocation and one Criterion invocation",
    )
    for marker, count in (
        ("parliament_crypto_allocation_budgets.json", 3),
        ("SHA256SUMS", 3),
        ("if-no-files-found: error", 2),
    ):
        require(
            body.count(marker) == count,
            f"Parliament PR job needs exactly {count} `{marker}` occurrences",
        )
    require("--release" not in body, "Parliament PR job must not consume release binaries")


def mutate_parliament_workflow(source: str, marker: str) -> str:
    """Remove one marker only from the dedicated Parliament workflow job."""

    job = re.search(
        r"(?ms)^  sora_parliament_lifecycle:\n(?P<body>.*?)(?=^  [a-zA-Z0-9_-]+:\n|\Z)",
        source,
    )
    require(job is not None, "PR workflow does not schedule the Parliament corridor")
    body = job.group("body")
    require(marker in body, f"Parliament PR job does not contain `{marker}`")
    mutated = body.replace(marker, "", 1)
    return source[: job.start("body")] + mutated + source[job.end("body") :]


def corridor_helper(source: str, name: str) -> str:
    """Return one exact shared corridor helper by name."""

    found = list(
        re.finditer(
            rf"(?ms)^(?:pub(?:\((?:super|crate)\))? )?(?:async )?fn {re.escape(name)}\(.*?^\}}\n",
            source,
        )
    )
    require(len(found) == 1, f"corridor helper `{name}` is not one exact item")
    return found[0].group(0)


def validate_economic_corridors(source: str) -> None:
    """Both the funded rehearsal and the absence of authority must survive restart."""

    require('#[path = "sora_parliament_funded.rs"]\nmod funded;' in source, "missing funded module")
    for name, implementation in (
        ("four_validator_economic_release_requires_a_grant_after_restart", "economic_release_before_grant"),
        ("four_validator_i18_funded_samples_and_replayed_draw", "samples"),
    ):
        wrapper = corridor_helper(source, name)
        require(f"#[test]\n{wrapper}" in source, f"{name} must run as a test")
        for marker in (
            ".stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
            ".thread_stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
            f".block_on({implementation}())",
        ):
            require(marker in wrapper, f"{name} lost {marker}")
        body = corridor_helper(source, implementation)
        for marker in (
            "assert_eq!(network.peers().len(), 4)",
            "enactment::observe_economic_height(&network, 1).await?",
            "enactment::retain_economic_history(&network, "
            + ("successor, enactment::Sample::Funded" if implementation == "samples" else "tip, enactment::Sample::Admission") + ").await?",
        ):
            require(marker in body, f"{name} lost {marker}")
        restart = corridor_helper(source, "restart_sample") if implementation == "samples" else body
        network_arg = "network" if implementation == "samples" else "&network"
        for marker in (
            "for peer in network.peers() {",
            "peer.shutdown_if_started().await",
            "peer.start_checked(",
            "peer.once_block(tip)",
            "observe_exact_height(&peer.client(), tip,",
            f"exact_block(&peer.client(), tip, {network_arg}).await?.hash()",
        ):
            require(marker in restart, f"{name} lost restart guard {marker}")
    retained = corridor_helper(source, "retain_economic_history")
    for marker in (
        "validate_prepared_genesis_bundle(",
        "evidence::verify(",
        "network.peers().iter().enumerate()",
        "finality::visit_certified_prefix(",
        "norito::decode_canonical(&fs::read(saved)?)?",
        "replay.verify(&proof)?",
        "assert_eq!(restored.context_id(), certified.context_id())",
        "assert_eq!(restored.header().prev_block_hash(), previous)",
        "assert_eq!(fs::read_to_string(file)?, id)",
    ):
        require(marker in retained, f"missing persisted four-validator proof guard {marker}")
    for expression in (
        'compare(height,"executed",hex::encode(execution.world_state_root.0))?',
        'compare(height-1,"published",hex::encode(execution.parent_world_state_root.0))?',
    ):
        require(
            expression in compact(retained).replace(",)", ")"),
            "check execution and published World roots at their separate certified heights",
        )
    # A valid finality chain alone does not identify the business or the
    # beneficiaries. Require the same independent accounting in offline replay.
    for function, markers in (
        ("verify", (
            "for seat in 0..SEATS",
            "let cut = verifier.verify(&proof)?",
            "fee_batch(tx, network, fee, roles, &mut parties)?",
            "opening_mints(anchor.block(), &parties)?",
            "funded(cut.block(), network, step, &mut parties, cash)",
        )),
        ("funded", (
            "output.as_ref().err() == expected.as_ref()",
            "balances.transfer(source, pocket, &lock.amount)?",
            'balances.transfer("principal lock", "supplier", &draw.amount)?',
            'balances.transfer("protection lock", "underwriter", &release.expected_remaining_amount)?',
            "balances.transfer(source, to, &transfer.object)?",
            "balances.reconcile(step)",
        )),
        ("admission", (
            "tx.authority() == applicant",
            "submissions.insert(id)",
            "request.operation() == Ok(expected)",
        )),
    ):
        replay = compact(corridor_helper(source, function)).replace(",)", ")")
        for marker in markers:
            require(compact(marker) in replay, f"missing economic replay check {marker}")
    wait = compact(corridor_helper(source, "observe_economic_height"))
    require(
        compact('network.ensure_blocks(height).await?; for peer in network.peers() { '
                'observe_exact_height(&peer.client(), height, "economic State publication").await?;')
        in wait,
        "economic observation must wait for published State at each peer",
    )
    submit = compact(corridor_helper(source, "submit_sample"))
    require(
        compact("tip.checked_add(EXECUTION_CARRIER_BLOCKS)") in submit
        and compact("submit_parliament_instructions(signer, [instruction]).await?; "
                    "enactment::observe_economic_height(network, next).await?; *tip = next;")
        in submit,
        "sample submission lost exact carrier height or its publication barrier",
    )
    refusal = corridor_helper(source, "economic_release_before_grant")
    require(refusal.count("assert_economic_release_refused(") == 3, "lost duplicate or changed request")
    check = corridor_helper(source, "assert_economic_release_refused")
    require(
        compact("let height = prior.checked_add(EXECUTION_CARRIER_BLOCKS)") in compact(check)
        and compact('tick(&client, "economic refusal admission control").await?; '
                    'observe_economic_height(network, height).await?;')
        in compact(check),
        "economic refusal must use the control transaction's published height",
    )
    for marker in (
        "definition_inactive",
        "PRTRY:RUNTIME_REJECTED",
        "transaction.verify_signature()?",
        "finality::certified_block",
        "observer.get_economic_facility(",
        "assert_eq!(&head.account, peer_client.client().account());",
        "assert_eq!(head.claimable, 0);",
        "observer.get_economic_mandate(",
        "assert_eq!(origin.network, head.network);",
        "assert_eq!(origin.height, height);",
        "assert!(origin.summary.is_none());",
        "observer.get_economic_receipt(",
        "head.head.is_none() && receipt.receipt.is_none()",
        *ECONOMIC_READ_GUARDS,
    ):
        require(marker in check, f"missing economic refusal guard {marker}")
    body = corridor_helper(source, "samples")
    require(
        body.count("submit_sample(") == 8
        and body.count("reject_sample_draw(") == 3
        and body.count("restart_sample(&network, tip).await?") == 2
        and "enactment::observe_economic_height(&network, tip).await?" in body
        and "enactment::observe_economic_height(&network, successor).await?" in body,
        "funded sample must observe every signed effect at its expected height",
    )
    balances = corridor_helper(source, "balances")
    for marker in (
        "for peer in network.peers() {",
        "FindAssetDefinitionById::new(definition)",
        "assert_eq!(supply.total_quantity(), &Quantity::from(3600_u64))",
    ):
        require(marker in balances, f"missing sample supply check {marker}")
    reject = compact(corridor_helper(source, "reject_sample_draw"))
    for marker in (
        "let height = tip.checked_add(EXECUTION_CARRIER_BLOCKS)",
        "transaction.verify_signature()?",
        "assert_eq!(transaction.authority(), signer.client().account())",
        "failure.validate_for_hash(transaction.hash())?",
        'assert_eq!(failure.response().status.kind, "Rejected")',
        "assert_eq!(failure.response().status.block_height, Some(height))",
        "enactment::observe_economic_height(network, height).await?;",
        "for peer in network.peers() {",
        "finality::certified_block(network, &peer.client(), height).await?",
        "let [TransactionEntrypoint::External(input)] = block.external_entrypoints_slice()",
        "assert_eq!(input.encode_wire_v1()?, transaction.encode_wire_v1()?)",
        "network_output_at(0)",
        "InstructionExecutionError::InvariantViolation(message.to_owned().into())",
        "TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(reason))",
        "assert_eq!(output.result.as_ref().err(), Some(&expected))",
        "*tip = height;",
    ):
        require(compact(marker) in reject, f"missing certified draw refusal check {marker}")
    # Keep the same terms for the beneficiary and inspector, and distinguish
    # a stale balance on an open lock from a replay after terminal recovery.
    sample = compact(body).replace(",)", ")")
    offset = 0
    for marker in (
        "let reviewer = signer(inspector);",
        'reject_sample_draw(&network, &mut tip, &signer(supplier), draw(500, 800), '
        '"only release authority may draw down lock").await?;',
        "lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 800).await?;",
        "balances(&network, &asset, &[(supplier, 400)]).await?;",
        "submit_sample(&network, &mut tip, &reviewer, draw(500, 800)).await?;",
        "restart_sample(&network, tip).await?;",
        "lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 300).await?;",
        "balances(&network, &asset, &[(supplier, 900)]).await?;",
        'reject_sample_draw(&network, &mut tip, &reviewer, draw(100, 800), '
        '"asset lock remaining amount changed since the drawdown was prepared").await?;',
        "lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 300).await?;",
        "balances(&network, &asset, &[(supplier, 900)]).await?;",
        "submit_sample(&network, &mut tip, &reviewer, draw(300, 300)).await?;",
        "closing.iter().map(|(_, n)| *n).sum::<u64>(), 3600",
        "let verify_closed = async ||",
        "lock_balance(&network, lender, &principal, AssetEscrowStatus::DrawnDown, 0).await?;",
        "lock_balance(&network, underwriter, &protection, AssetEscrowStatus::Cancelled, 0).await?;",
        "balances(&network, &asset, &closing).await?;",
        "assert_asset_not_found(&peer.client(), &account(party),",
        "verify_closed().await?;",
        "restart_sample(&network, tip).await?;",
        "verify_closed().await?;",
        'reject_sample_draw(&network, &mut tip, &reviewer, draw(300, 300), '
        '"only locked asset locks can be drawn down").await?;',
        "verify_closed().await?;",
        'tick(&base, "funded sample publication witness").await?;',
    ):
        token = compact(marker)
        start = sample.find(token, offset)
        require(start >= 0, f"missing or out-of-order existing-money check {marker}")
        offset = start + len(token)


def validate_native_sortition_helpers(source: str) -> None:
    """Require the governance-local sortition wait on the consensus-native slot."""

    for name, markers in SORTITION_SLOT_HELPER_MARKERS.items():
        helper = compact(corridor_helper(source, name))
        for marker in markers:
            require(
                compact(marker) in helper,
                f"native sortition helper `{name}` lost `{marker}`",
            )
    for retired in RETIRED_SORTITION_SLOT_RULES:
        require(
            retired not in source,
            f"Parliament corridor regained the retired sortition rule `{retired}`",
        )
    require(
        'tick(&client, "finalize the demanded sortition pulse")' not in source,
        "demanded Parliament pulse regained a racing tick",
    )


def governance_isolation_test(source: str) -> tuple[re.Match[str], str]:
    """Return the one exact executable governance-isolation test item."""

    matches = list(GOVERNANCE_ISOLATION_TEST.finditer(source))
    require(len(matches) == 1, "governance-isolation corridor is not one exact test item")
    match = matches[0]
    previous_item_end = source.rfind("\n}\n", 0, match.start())
    require(previous_item_end >= 0, "governance-isolation test has no preceding item boundary")
    leading = source[previous_item_end + len("\n}\n") : match.start()]
    require("#[" not in leading, "governance-isolation corridor gained an extra attribute")
    return match, match.group(0)


def mutate_governance_isolation_test(source: str, old: str, new: str = "") -> str:
    """Apply one exact mutation only inside the governance-isolation test item."""

    match, test = governance_isolation_test(source)
    require(old in test, f"governance-isolation mutation target is absent: `{old}`")
    mutated = test.replace(old, new, 1)
    return source[: match.start()] + mutated + source[match.end() :]


def validate_governance_isolation_corridor(source: str) -> None:
    """Pin the rule that a pending Parliament request never blocks unrelated work."""

    _, test = governance_isolation_test(source)
    positions = []
    for marker in GOVERNANCE_ISOLATION_MARKERS:
        require(marker in test, f"governance-isolation corridor lost `{marker}`")
        positions.append(test.index(marker))
    require(
        positions == sorted(positions),
        "governance-isolation corridor must request, commit unrelated work past the "
        "retired slot, observe every validator, restart one, then commit more work",
    )
    for constant in GOVERNANCE_ISOLATION_CONSTANTS:
        require(source.count(constant) == 1, f"corridor constant `{constant}` is not exact")
    for forbidden in (
        "with_signed_npos_epoch(",
        "POSITIVE_BEACON_SIGNER_MODES",
        "ConsumeSortitionPulseBatch",
        ".push(pulse_at(",
        "await_native_sortition_pulse(",
        "lifecycle_certificate(",
        "FinalizeGlobalBeaconKey",
        "enactment::builder(",
    ):
        require(
            forbidden not in test,
            f"governance-isolation corridor must stay on the default epoch without a pulse: `{forbidden}`",
        )
    # The horizon is required by `require_beacon_horizon`: a guard on its presence would
    # let the session precondition and the readiness assertions pass without running.
    for vacuous in ("if let Some(horizon)", ".beacon_horizon", ".is_none_or("):
        require(
            vacuous not in test,
            f"governance-isolation corridor must not guard its horizon assertions: `{vacuous}`",
        )
    compacted = compact(test)
    for marker in (
        "std::thread::Builder::new()",
        ".stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
        ".thread_stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
    ):
        require(
            compacted.count(marker) == 1,
            f"governance-isolation corridor lost stack marker `{marker}`",
        )
    require(
        compacted.count(f"{GOVERNANCE_ISOLATION_TEST_NAME}_impl()") == 2,
        "governance-isolation wrapper no longer invokes its exact async implementation",
    )


def validate_sortition_corridors_execute(source: str) -> None:
    """Require every Parliament corridor to be an executable test that is never ignored."""

    for name in SORTITION_ONLY_CORRIDOR_TEST_NAMES:
        pattern = re.compile(rf"(?m)^#\[test\]\nfn {re.escape(name)}\(\)")
        require(
            len(pattern.findall(source)) == 1,
            f"sortition-only corridor `{name}` must stay an executable test",
        )
    require(
        "#[ignore" not in source,
        "no Parliament corridor may be ignored",
    )


def validate_public_finding_no_result_retries_and_restore(source: str) -> None:
    """Require both public-finding NoResult classes, retries, and restore."""

    matches = list(NO_RESULT_TEST.finditer(source))
    require(len(matches) == 1, "public-finding NoResult corridor is not one exact test item")
    test = matches[0].group(0)
    for marker in (
        "exercise_public_finding_no_result_retries_and_restore(",
        "let builder = enactment::builder(",
        '.write(["snapshot", "mode"], "read_write")',
        "CORRIDOR_NPOS_EPOCH_LENGTH_BLOCKS,",
        "enactment::fund_citizen_fees(&network, &client, &citizens).await?;",
        "failure_paths::install_threshold_sessions(&network, &client).await?;",
    ):
        require(marker in test, f"public-finding NoResult corridor lost `{marker}`")
    helper = re.search(
        r"(?ms)^pub\(super\) async fn "
        r"exercise_public_finding_no_result_retries_and_restore\(.*?^\}\n",
        source,
    )
    require(helper is not None, "public-finding closure helper is absent")
    helper_source = helper.group(0)
    for marker in (
        "expected_sortition_slot(network, client, attempt_id, request_height, None).await?;",
        "expected_sortition_slot(network, client, retry_id, retry_request_height, None).await?;",
        "retry_pulse_height > sortition_pulse_height,",
        "assert_ne!(retry_pulse.pulse_id, pulse.pulse_id);",
        "ParliamentLifecycleTransitionV1::RecordAttemptAbsence(",
        "failed_height < public_finding_deadline",
        "BodyInstanceStatusV1::NoResult",
        "ParliamentNoResultKindV1::PublicFindingQuorumUnreachable",
        "public-finding quorum-unreachable effect isolation",
        "public-finding peer effect isolation",
        "attempt_sequence: 1",
        "GovernanceStageV1::Qualification",
        "iroha.integration.parliament.competing-public-finding.v1",
        "deadline retry has no nonmember permissionless relayer",
        "public-finding endorsement after the inclusive frozen deadline",
        "ParliamentLifecycleTransitionV1::FailPublicFindingNoResult(",
        "ParliamentNoResultKindV1::PublicFindingDeadlineExpired",
        "attempt_sequence: 2",
        "peer_rejected.state_payload_hex",
        "peer_retry.state_payload_hex",
        "peer_second_retry.state_payload_hex",
        "integration_tests::sync::published_snapshot_height(&snapshot_dir)?",
        ".is_some_and(|height| height >= second_retry_height)",
        "restart_peer.start_checked(config_layers.iter(), None)",
        "restored_retry.state_payload_hex",
        "restored_second_retry.state_payload_hex",
        NO_RESULT_RESTART_CONTRACT_ABSENCE,
    ):
        require(marker in helper_source, f"public-finding closure corridor lost `{marker}`")
    for marker, count in (
        ("await_native_sortition_pulse(", 2),
        ("cross_native_boundary_after_pulse(", 2),
        ("ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(", 2),
    ):
        require(
            helper_source.count(marker) == count,
            f"public-finding closure corridor needs {count} exact `{marker}` steps",
        )


def validate_exact_absence_classification(source: str) -> None:
    """Require exact positive and negative state projections, not transport success."""

    for marker in EXACT_ABSENCE_CLASSIFICATION_MARKERS:
        require(
            compact(marker) in compact(source),
            f"Parliament state coverage lost exact classifier `{marker}`",
        )
    require(
        source.count(".get_gov_contract_response(") == 1,
        "governed-contract reads must remain centralized in the exact projection helper",
    )
    asset_helper = corridor_helper(source, "assert_asset_not_found")
    require(
        asset_helper.count("let query = FindAssetById::new(asset_id.clone());") == 1
        and asset_helper.count("query.asset_id(),") == 1
        and asset_helper.count("move || Ok(client.query_single(query))") == 1
        and asset_helper.count("match read_on_dedicated_thread({") == 1
        and asset_helper.count(".await?") == 1
        and asset_helper.count("FindError::Asset(missing)") == 1
        and asset_helper.count("if missing.as_ref() == asset_id => Ok(())") == 1
        and asset_helper.count("Ok(())") == 1
        and "QueryExecutionFail::NotFound" not in asset_helper,
        "asset absence requires one bound singular query and typed absence of its exact asset ID",
    )
    require(
        source.count(
            ".get_sumeragi_finality_proof(requested_height, root_scope)\n"
            '                .map_err(|error| eyre!("read finalized block for exact height {height}: {error}"))'
        )
        == 1
        and source.count("decode_framed_signed_block(&proof.block_wire)") == 1
        and source.count("if block.header().height() != requested_height {") == 1
        and source.count("if block.header() != proof.block_header {") == 1
        and ".query(FindBlocks)" not in source,
        "exact finalized-block checks must read one finality proof and bind its exact height and header",
    )
    exact = re.search(r"(?ms)^pub async fn exact_block\(.*?^\}\n", source)
    require(exact is not None, "exact finalized-block lookup lost its invoked owner")
    require(
        "NonZeroU64::new(height)" in exact.group(0),
        "the exact finalized-block helper must reject a zero requested height",
    )

    broad_absence_patterns = {
        "governed-contract lookup": (
            r"\.get_gov_contract_json\((?:&)?contract_address\)\s*\.is_err\(\)"
        ),
        "citizenship asset lookup": (
            r"\.query_single\(FindAssetById::new\(citizen_asset_id\.clone\(\)\)\)"
            r"\s*\.is_err\(\)"
        ),
        "global beacon pulse lookup": (
            r"pulse_at\(\s*&client,\s*pulse_height\s*-\s*1\s*\)\s*\.is_err\(\)"
        ),
    }
    for label, pattern in broad_absence_patterns.items():
        require(
            re.search(pattern, source) is None,
            f"Parliament {label} regained a broad `is_err()` absence assertion",
        )


def parliament_failure_path_test(source: str, name: str) -> tuple[re.Match[str], str]:
    """Return one exact executable Parliament failure-path test and its async body."""

    pattern = re.compile(
        rf"(?ms)^#\[test\]\n"
        rf"fn {re.escape(name)}\(\) -> Result<\(\)> \{{\n"
        r".*?^\}\n"
        rf"\nasync fn {re.escape(name)}_impl\(\)\s*-> Result<\(\)>\s*\{{\n"
        r".*?^\}\n"
    )
    matches = list(pattern.finditer(source))
    require(len(matches) == 1, f"Parliament failure path `{name}` is not one exact test item")
    match = matches[0]
    return match, match.group(0)


def validate_parliament_failure_paths(source: str) -> None:
    """Pin capacity-abort and bond-release coverage."""

    for name, markers in PARLIAMENT_FAILURE_PATH_MARKERS.items():
        _, test = parliament_failure_path_test(source, name)
        for marker in markers:
            require(marker in test, f"Parliament failure path `{name}` lost `{marker}`")


def capacity_failure_builder(source: str) -> tuple[re.Match[str], str]:
    """Return the exact hidden-capacity network builder."""

    pattern = re.compile(
        r"(?ms)^fn capacity_failure_builder\(.*?^\}\n"
        r"(?=\n#\[test\]\nfn four_validator_hidden_capacity_retains_then_releases_citizenship_bond\()"
    )
    matches = list(pattern.finditer(source))
    require(len(matches) == 1, "hidden-capacity network builder is not one exact item")
    match = matches[0]
    return match, match.group(0)


def validate_capacity_failure_genesis(source: str) -> None:
    """Require the exact citizenship asset hierarchy before bond mint/custody."""

    _, builder = capacity_failure_builder(source)
    ordered = (
        CAPACITY_DOMAIN_REGISTRATION,
        CAPACITY_ASSET_REGISTRATION,
        CAPACITY_ACCOUNT_REGISTRATION,
        CAPACITY_BOND_MINT,
        CAPACITY_CITIZEN_REGISTRATION,
    )
    positions = []
    for marker in (*ordered, CAPACITY_EXACT_ASSET):
        require(marker in builder, f"hidden-capacity genesis lost `{marker}`")
        if marker in ordered:
            positions.append(builder.index(marker))
    require(
        positions == sorted(positions),
        "hidden-capacity genesis must register domain, asset, and account before mint/custody",
    )


def mutate_capacity_failure_builder(
    source: str, old: str, new: str = ""
) -> str:
    """Apply one exact mutation only inside the hidden-capacity builder."""

    match, builder = capacity_failure_builder(source)
    require(old in builder, f"hidden-capacity mutation target is absent: `{old}`")
    mutated = builder.replace(old, new, 1)
    return source[: match.start()] + mutated + source[match.end() :]


def mutate_parliament_failure_path_test(
    source: str, name: str, old: str, new: str = ""
) -> str:
    """Remove or replace one operation only inside its actual failure-path test."""

    match, test = parliament_failure_path_test(source, name)
    require(old in test, f"Parliament failure-path mutation target is absent: `{old}`")
    mutated = test.replace(old, new)
    return source[: match.start()] + mutated + source[match.end() :]


def mandatory_npos_test(source: str) -> tuple[re.Match[str], str]:
    """Return the one exact executable mandatory-NPoS test item."""

    matches = list(MANDATORY_NPOS_TEST.finditer(source))
    require(len(matches) == 1, "mandatory NPoS beacon corridor is not one exact test item")
    match = matches[0]
    previous_item_end = source.rfind("\n}\n", 0, match.start())
    require(previous_item_end >= 0, "mandatory NPoS test has no preceding item boundary")
    leading = source[previous_item_end + len("\n}\n") : match.start()]
    require(
        "#[" not in leading,
        "mandatory NPoS beacon corridor gained an extra attribute",
    )
    return match, match.group(0)


def mutate_mandatory_npos_test(source: str, old: str, new: str = "") -> str:
    """Apply one exact mutation only inside the mandatory-NPoS test item."""

    match, test = mandatory_npos_test(source)
    require(old in test, f"mandatory NPoS mutation target is absent: `{old}`")
    mutated = test.replace(old, new, 1)
    return source[: match.start()] + mutated + source[match.end() :]


def fail_closed_npos_test(source: str) -> tuple[re.Match[str], str]:
    """Return the one exact executable below-threshold NPoS test item."""

    matches = list(FAIL_CLOSED_NPOS_TEST.finditer(source))
    require(len(matches) == 1, "fail-closed NPoS beacon corridor is not one exact test item")
    match = matches[0]
    previous_item_end = source.rfind("\n}\n", 0, match.start())
    require(previous_item_end >= 0, "fail-closed NPoS test has no preceding item boundary")
    leading = source[previous_item_end + len("\n}\n") : match.start()]
    require(
        "#[" not in leading,
        "fail-closed NPoS beacon corridor gained an extra attribute",
    )
    return match, match.group(0)


def mutate_fail_closed_npos_test(source: str, old: str, new: str = "") -> str:
    """Apply one exact mutation only inside the fail-closed NPoS test item."""

    match, test = fail_closed_npos_test(source)
    require(old in test, f"fail-closed NPoS mutation target is absent: `{old}`")
    mutated = test.replace(old, new, 1)
    return source[: match.start()] + mutated + source[match.end() :]


def compact(source: str) -> str:
    """Remove formatting whitespace while retaining exact Rust tokens."""

    return re.sub(r"\s+", "", source)


def mutate_marker(
    source: str, marker: str, replacement: str = "", *, owner: str | None = None
) -> str:
    """Mutate an actual token span, including markers formatted across multiple lines."""

    offset = 0
    original = source
    if owner is not None:
        function = re.search(
            rf"(?ms)^(?:pub(?:\((?:super|crate)\))? )?(?:async )?fn {re.escape(owner)}\(.*?^\}}\n",
            source,
        )
        require(function is not None, f"mutation owner is absent: `{owner}`")
        offset = function.start()
        source = function.group(0)
    positions = [index for index, char in enumerate(source) if not char.isspace()]
    tokens = "".join(source[index] for index in positions)
    expected = compact(marker)
    require(bool(expected), "mutation marker cannot be empty")
    start = tokens.find(expected)
    require(start >= 0, f"mutation target is absent: `{marker}`")
    first = positions[start]
    end = positions[start + len(expected) - 1] + 1
    return original[:offset + first] + replacement + original[offset + end:]


def validate_required_bounded_soranet_pow(source: str) -> None:
    """Require mandatory, supported-cost SoraNet admission in every corridor."""

    tests = (
        ("shared Parliament builder", corridor_helper(source, "builder_with_signer_modes")),
        ("mandatory NPoS", mandatory_npos_test(source)[1]),
        ("fail-closed NPoS", fail_closed_npos_test(source)[1]),
        ("committee rotation", committee_rotation_test(source)[1]),
    )
    compacted_source = compact(source)
    compacted_tests = "".join(compact(test) for _, test in tests)
    require(
        SORANET_POW_REQUIRED_OVERRIDE not in compacted_source,
        "corridor must not override the hard-required SoraNet PoW admission field",
    )
    actual_config = ACTUAL_CONFIG.read_text(encoding="utf-8")
    pow_shape = re.search(r"pub struct SoranetPow \{(?P<body>.*?)^\}", actual_config, re.M | re.S)
    require(pow_shape is not None, "actual SoraNet PoW configuration shape is missing")
    require(
        "required" not in pow_shape.group("body"),
        "SoraNet PoW regained a runtime required/optional toggle",
    )
    require(
        "actual::SoranetPow{difficulty,max_future_skew,min_ticket_ttl,ticket_ttl,"
        in compact(USER_CONFIG.read_text(encoding="utf-8")),
        "user configuration no longer constructs the mandatory SoraNet PoW policy",
    )
    for marker in SORANET_POW_CORRIDOR_MARKERS:
        require(
            compacted_tests.count(marker) == len(tests),
            f"SoraNet corridor marker is not present exactly once per builder: `{marker}`",
        )
    for label, test in tests:
        compacted_test = compact(test)
        for marker in SORANET_POW_CORRIDOR_MARKERS:
            require(
                compacted_test.count(marker) == 1,
                f"{label} corridor lost exact mandatory bounded SoraNet PoW marker `{marker}`",
            )


def validate_consensus_sized_test_stacks(source: str) -> None:
    """Require every four-validator corridor to run on the bounded large-stack harness."""

    require(
        source.count("const PARLIAMENT_NETWORK_STACK_BYTES: usize = 32 * 1024 * 1024;")
        == 1,
        "Parliament network stack size is not one exact 32 MiB constant",
    )
    tests = (
        (MANDATORY_NPOS_TEST_NAME, mandatory_npos_test(source)[1]),
        (FAIL_CLOSED_NPOS_TEST_NAME, fail_closed_npos_test(source)[1]),
        (COMMITTEE_ROTATION_TEST_NAME, committee_rotation_test(source)[1]),
    )
    for name, test in tests:
        compacted = compact(test)
        for marker in (
            "std::thread::Builder::new()",
            ".stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
            "tokio::runtime::Builder::new_multi_thread()",
            ".worker_threads(4)",
            ".thread_stack_size(PARLIAMENT_NETWORK_STACK_BYTES)",
        ):
            require(
                compacted.count(marker) == 1,
                f"{name} lost exact consensus-sized stack marker `{marker}`",
            )
        require(
            compacted.count(f"{name}_impl()") == 2,
            f"{name} wrapper no longer invokes its exact async implementation",
        )


def validate_mandatory_npos_boundary(source: str) -> None:
    """Require genuine pulses and genesis-bound authority across retained epochs."""

    _, test = mandatory_npos_test(source)
    require(
        source.count("const MANDATORY_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 8;") == 1,
        "mandatory NPoS epoch length is not one exact eight-block constant",
    )
    require(
        source.count("const VALIDATOR_COUNT: usize = 4;") == 1,
        "Parliament corridor validator count is not one exact four-peer constant",
    )
    required = (
        "SumeragiNposParameters::default()",
        ".with_peers(VALIDATOR_COUNT)",
        ".with_npos_consensus()",
        ".with_parliament_beacon_signer_modes(POSITIVE_BEACON_SIGNER_MODES)",
        "assert_eq!(network.peers().len(), VALIDATOR_COUNT);",
        "assert_eq!(beacon_record.session.committee_size, 4);",
        "assert_eq!(beacon_record.session.threshold, 2);",
        "let boundary_height = MANDATORY_NPOS_EPOCH_LENGTH_BLOCKS;",
        "pulse_height = boundary_height - 1",
        PULSE_PROGRESSION,
        "verify_finalized_global_threshold_beacon_pulse_v1(",
        "let successor_epoch = 1;",
        "global_threshold_beacon_npos_successor_seed_v1(",
        BOUNDARY_PROGRESSION,
        SUCCESSOR_PROGRESSION,
        "assert_eq!(context.authorization.epoch, successor_epoch);",
        SUCCESSOR_SEED_EQUALITY,
        "let successor_pulse_height = boundary_height",
        "&validated_beacon_session",
        "let second_successor_epoch = 2;",
        "assert_eq!(context.authorization.epoch, second_successor_epoch);",
        "assert_eq!(context.leader_seed, second_successor_seed);",
        "!status.is_halted()",
        *RETAINED_AUTHORITY_MARKERS,
    )
    for marker in required:
        require(marker in test, f"mandatory NPoS beacon test lost `{marker}`")
    validate_native_finality_prefix(source)
    require(
        test.count("verify_finalized_global_threshold_beacon_pulse_v1(") == 2,
        "mandatory NPoS beacon test must independently verify both retained-session pulses",
    )
    require(
        test.count("&validated_beacon_session,") == 2,
        "both mandatory pulses must use the independently validated retained session",
    )
    require(
        test.count("!status.is_halted()") == 2,
        "mandatory NPoS beacon test must prove both successor epochs remain live",
    )
    require(
        ".with_permissioned_consensus()" not in test,
        "mandatory NPoS beacon test selected permissioned consensus",
    )
    require(
        'tick(&client, "commit mandatory pre-boundary pulse")' not in test,
        "mandatory pre-boundary pulse must not race a user transaction",
    )


def validate_native_finality_prefix(source: str) -> None:
    """Follow the connected native prefix helper to signed genesis and exact quorum."""

    require(
        '#[path = "sora_parliament_finality.rs"]\npub mod finality;' in source,
        "Parliament corridor lost its native finality helper registration",
    )
    helpers = list(re.finditer(
        r"(?ms)^pub async fn visit_certified_prefix\(.*?^\}\n", source,
    ))
    require(len(helpers) == 1, "Parliament native prefix helper must have one owner")
    body = compact(re.sub(r"/\*.*?\*/|//[^\n]*", "", helpers[0].group(0), flags=re.S))
    for marker in NATIVE_FINALITY_MARKERS:
        require(marker in body, f"Parliament native finality lost `{marker}`")
    positions = [body.find(marker) for marker in NATIVE_FINALITY_MARKERS]
    require(positions == sorted(positions), "native prefix must authenticate before observation")


def validate_beacon_rotation_fixture(source: str) -> None:
    """Require signed all-edge DKG fixtures and committed-session share dispatch."""

    for marker in (
        # The harness runs the complete signed ceremony on the fixture dealer stream,
        # for the bootstrap session and for one exact certified successor session.
        "deterministic_parliament_beacon_key_record_v1",
        "bootstrap_session_v1(network_id, &roster)?,",
        "deterministic_parliament_beacon_key_record_for_session_v1",
        "signed_ceremony_v1(session, ordered_signing_keys, budget)",
        "fixtures::adaptive_beacon_fixture_with_rngs(",
        "Some(&mut dealer_rng),",
        # A daemon reads its seat from the committed session's signed recipient keys,
        # then derives only that seat's share against the committed transcript. It
        # never rebuilds or compares a transcript.
        "let dkg_session = record.adaptive_dkg.session;",
        "|| dkg_session.network_id != self.network_id",
        ".filter(|key| key.validator == self.local_peer)",
        "deterministic_dealers_v1(&dkg_session)",
        "session.transcript(),",
        "exact_seat_signer_supports_a_certified_successor_session",
        "the_seat_comes_from_the_committed_recipient_keys",
        "seat_signer_follows_the_committed_transcript_not_a_rebuilt_one",
        "seat_signer_refuses_a_fixture_identifier_with_foreign_dealers",
        "assert_ne!(initial.session.session_id, successor.session.session_id);",
        "verify_partial_signature(payload, &partial)",
    ):
        require(marker in source, f"rotatable beacon test fixture lost `{marker}`")
    for retired in (
        "deterministic_fixture_v1",
        ".session.record() != session.record()",
        # Core installs a successor only as the session of a certified committee
        # transition, so a fixed fixture successor identifier is uninstallable.
        "TEST_SUCCESSOR_SESSION_ID_DOMAIN_V1",
        "deterministic_parliament_beacon_successor_key_record_v1",
    ):
        require(
            retired not in source,
            f"beacon test fixture regained retired `{retired}`",
        )


def committee_rotation_test(source: str) -> tuple[re.Match[str], str]:
    """Return the one exact executable committee-rotation test item."""

    matches = list(COMMITTEE_ROTATION_TEST.finditer(source))
    require(len(matches) == 1, "committee-rotation corridor is not one exact test item")
    match = matches[0]
    previous_item_end = source.rfind("\n}\n", 0, match.start())
    require(previous_item_end >= 0, "committee-rotation test has no preceding item boundary")
    leading = source[previous_item_end + len("\n}\n") : match.start()]
    require(
        "#[" not in leading,
        "committee-rotation corridor gained an extra attribute",
    )
    return match, match.group(0)


def mutate_committee_rotation_test(source: str, old: str, new: str = "") -> str:
    """Apply one exact mutation only inside the committee-rotation test item."""

    match, test = committee_rotation_test(source)
    require(old in test, f"committee-rotation mutation target is absent: `{old}`")
    mutated = test.replace(old, new, 1)
    return source[: match.start()] + mutated + source[match.end() :]


def validate_committee_rotation_corridor(source: str) -> None:
    """Require a certified committee rotation that moves the mandatory pulse to its successor."""

    _, test = committee_rotation_test(source)
    for constant in COMMITTEE_ROTATION_CONSTANTS:
        require(
            source.count(constant) == 1,
            f"committee-rotation constant `{constant}` is not exact",
        )
    compacted = compact(test)
    for marker in COMMITTEE_ROTATION_MARKERS:
        require(
            compacted.count(compact(marker)) == 1,
            f"committee-rotation corridor lost exact `{marker}`",
        )
    for marker, count in COMMITTEE_ROTATION_COUNTS:
        require(
            compacted.count(compact(marker)) == count,
            f"committee-rotation corridor needs exactly {count} `{marker}`",
        )
    # Certificate, credentials and readiness precede the activating boundary, whose
    # activation precedes the successor-session pulse.
    ordered = (
        "lifecycle_certificate_replacing(",
        "ValidatorCommitteeOperationV1::PrepareCredentials(",
        "ValidatorCommitteeOperationV1::AdmitSeat(",
        "assert_eq!(activated.decision,ValidatorEpochDecisionV1::Activate);",
        "&successor_pulse,&successor_session,",
    )
    positions = [compacted.find(compact(marker)) for marker in ordered]
    require(
        all(position >= 0 for position in positions) and positions == sorted(positions),
        "committee rotation must certify, credential and ready the attempt before activation",
    )
    for name, markers in COMMITTEE_ROTATION_HELPER_MARKERS.items():
        helper = compact(corridor_helper(source, name))
        for marker in markers:
            require(
                compact(marker) in helper,
                f"committee-rotation helper `{name}` lost `{marker}`",
            )
    for retired in (
        ".with_permissioned_consensus()",
        "deterministic_parliament_beacon_successor_key_record_v1",
        "network.ensure_blocks(successor_pulse_height)",
    ):
        require(
            retired not in test,
            f"committee-rotation corridor regained `{retired}`",
        )


def validate_beacon_mode_profiles(source: str) -> None:
    """Freeze exact 4-seat/2-threshold positive and fail-closed mode profiles."""

    compacted = compact(source)
    require(
        compacted.count(POSITIVE_BEACON_MODES) == 1,
        "positive beacon mode profile is not exact valid/valid/absent/invalid",
    )
    require(
        compacted.count(FAIL_CLOSED_BEACON_MODES) == 1,
        "fail-closed beacon mode profile is not exact valid/absent/absent/invalid",
    )
    builder = corridor_helper(source, "builder")
    require(
        "builder_with_signer_modes(builder, POSITIVE_BEACON_SIGNER_MODES)," in builder
        and ".with_parliament_beacon_signer_modes(signer_modes)"
        in corridor_helper(source, "builder_with_signer_modes"),
        "shared Parliament corridors lost the positive fault profile",
    )


def validate_fail_closed_npos_boundary(source: str) -> None:
    """Require four live validators to stall exactly below a mandatory pulse."""

    _, test = fail_closed_npos_test(source)
    required = (
        "SumeragiNposParameters::default()",
        ".with_peers(VALIDATOR_COUNT)",
        ".with_npos_consensus()",
        ".with_parliament_beacon_signer_modes(FAIL_CLOSED_BEACON_SIGNER_MODES)",
        "assert_eq!(network.peers().len(), VALIDATOR_COUNT);",
        "assert_eq!(beacon_record.session.committee_size, 4);",
        "assert_eq!(beacon_record.session.threshold, 2);",
        "filter(|mode| **mode == ParliamentBeaconSignerMode::Valid)",
        "let pulse_height = MANDATORY_NPOS_EPOCH_LENGTH_BLOCKS - 1;",
        "let predecessor_height = pulse_height - 1;",
        "let pulse_status_is_active = |status: &SumeragiStatus| -> bool {",
        "assert!(status.applied_height <= status.committed_height);",
        "if status.height == predecessor_height {",
        "assert!(status.awaiting);",
        "!status.awaiting && status.applied_height == predecessor_height",
        "let status_poll_window = network.sync_timeout();",
        "status_poll_window.is_zero()",
        "let requests_per_sweep = u32::try_from(network.peers().len())",
        ".and_then(|peers| peers.checked_mul(2))",
        "integration_tests::sync::rebind_blocking_client(&peer.client(), |builder| {",
        "builder.torii_request_timeout = status_poll_request_timeout;",
        "let activation_deadline = Instant::now()",
        "let mut last_activation_status_error = None;",
        "for (peer_index, peer_client) in status_poll_clients.iter().enumerate() {",
        "let observed_height = match current_height(peer_client).await {",
        'Some(format!("peer {peer_index} height: {error}"));',
        "let status = match read_on_dedicated_thread({",
        "move || client.get_sumeragi_status()",
        "last_activation_status_error =",
        'Some(format!("peer {peer_index} sumeragi status: {error}"));',
        "all_pulse_heights_active = false;",
        "activation_deadline.saturating_duration_since(Instant::now())",
        "in-flight request bound; last status fetch error: {}",
        "last status fetch error: {}",
        "all_pulse_heights_active &= pulse_status_is_active(&status);",
        "unexpected_pulse_height.is_err()",
        "let post_observation_deadline = Instant::now()",
        "let mut last_post_observation_status_error = None;",
        "let mut all_post_observation_statuses_verified = true;",
        "last_post_observation_status_error =",
        "all_post_observation_statuses_verified = false;",
        "if all_post_observation_statuses_verified {",
        "post_observation_deadline.saturating_duration_since(Instant::now())",
        "after the below-threshold observation; last status fetch error: {}",
        "without leaving detached blocking",
        "peer.is_running()",
        "!status.is_halted()",
        "assert_eq!(status.committed_height, predecessor_height);",
        "assert_eq!(status.height, pulse_height);",
    )
    for marker in required:
        require(marker in test, f"fail-closed NPoS beacon test lost `{marker}`")
    compacted = compact(test)
    predecessor_handoff = compacted.index("ifstatus.height==predecessor_height{")
    active_pulse = compacted.index("assert_eq!(status.height,pulse_height);", predecessor_handoff)
    require(
        "assert!(status.awaiting);returnfalse;" in compacted[predecessor_handoff:active_pulse],
        "the committed predecessor without a successor configuration must remain a retry",
    )
    require(
        FAIL_CLOSED_STATUS_REQUEST_BOUND in compacted,
        "fail-closed NPoS beacon test lost its short non-zero per-request bound",
    )
    require(
        FAIL_CLOSED_TIMEOUT in compacted,
        "fail-closed NPoS beacon test lost its bounded no-block observation",
    )
    require(
        FAIL_CLOSED_ACTIVATION_DEADLINE in compacted,
        "fail-closed NPoS beacon test lost its monotonic pulse-context activation deadline",
    )
    require(
        FAIL_CLOSED_POST_OBSERVATION_DEADLINE in compacted,
        "fail-closed NPoS beacon test lost its fresh monotonic post-observation deadline",
    )
    require(
        compacted.index(FAIL_CLOSED_ACTIVATION_DEADLINE)
        < compacted.index(FAIL_CLOSED_TIMEOUT)
        < compacted.index(FAIL_CLOSED_POST_OBSERVATION_DEADLINE),
        "fail-closed NPoS beacon gates must order activation, observation, then post-observation verification",
    )
    # Without real work at the pulse height no pulse production starts, so the stall
    # would prove only an idle chain, not the below-threshold beacon.
    require(
        test.count(FAIL_CLOSED_PULSE_CARRIER) == 1
        and compact(FAIL_CLOSED_PULSE_CARRIER) in compacted
        and compacted.index(compact(FAIL_CLOSED_PULSE_CARRIER))
        < compacted.index(FAIL_CLOSED_ACTIVATION_DEADLINE),
        "fail-closed NPoS beacon test must carry real work at the pulse height before its activation gate",
    )
    require(
        test.count("let observed_height = match current_height(peer_client).await {") == 2
        and test.count('Some(format!("peer {peer_index} height: {error}"));') == 2,
        "both fail-closed NPoS status gates must retry transient authoritative-height failures",
    )
    require(
        test.count(
            'Some(format!("peer {peer_index} sumeragi status: {error}"));'
        )
        == 2,
        "both fail-closed NPoS status gates must retry transient Sumeragi-status failures",
    )
    require(
        test.count("Instant::now() >= activation_deadline") == 3
        and test.count("Instant::now() >= post_observation_deadline") == 3,
        "both fail-closed NPoS status gates must check their deadline around every synchronous request",
    )
    require(
        test.count(".saturating_duration_since(Instant::now())") == 2,
        "both fail-closed NPoS status gates must bound their retry sleep by the remaining deadline",
    )
    require(
        test.count("pulse_status_is_active(&status)") == 2,
        "fail-closed NPoS beacon test must validate the pulse context before and after observation",
    )
    require(
        ".with_permissioned_consensus()" not in test,
        "fail-closed beacon test selected permissioned consensus",
    )
    require(
        ".with_parliament_test_signers()" not in test,
        "fail-closed beacon test replaced the exact per-peer fault profile",
    )
    require(
        "spawn_blocking" not in test,
        "fail-closed beacon status polls must not leave detached blocking requests",
    )
    require(
        "network.shutdown().await;" in test,
        "fail-closed beacon test must shut down all still-live validators",
    )


def validate_native_beacon_admission_and_fixture_isolation(
    test_network: str,
    daemon: str,
    beacon: str,
    lifecycle: str,
    producer_tests: str,
) -> None:
    """Pin test-provider isolation and genuine native signed-share admission."""

    for marker in (
        "pub enum ParliamentBeaconSignerMode",
        "with_parliament_beacon_signer_modes",
        '"--test-network-parliament-beacon-signer-mode"',
        "append_parliament_beacon_signer_mode_arg",
    ):
        require(marker in test_network, f"test-network signer wiring lost `{marker}`")
    for marker in (
        '#[cfg(feature = "test-network-parliament-signers")]\n#[derive(',
        "enum TestNetworkParliamentBeaconSignerMode",
        'long = "test-network-parliament-beacon-signer-mode"',
        "hide = true",
        "TestNetworkParliamentBeaconSignerMode::Absent => None",
        "with_deliberately_invalid_outbound()",
    ):
        require(marker in daemon, f"feature-only daemon signer wiring lost `{marker}`")
    require(
        '#[cfg(feature = "test-network-parliament-signers")]\n#[doc(hidden)]\npub mod parliament_test_network_signer;' in beacon,
        "test beacon providers must remain outside the shipping feature graph",
    )
    admission = compact(lifecycle)
    ordered = (
        ".attest_partial_signing_capability(active.aggregator.session(),index)",
        ".sign_partial(active.aggregator.session(),active.aggregator.payload())",
        "letencoded=control::encode_partial(&partial)?;",
        ".accept_partial(partial)",
        "active.own=Some(encoded);",
    )
    for marker in ordered:
        require(marker in admission, f"native beacon custody lost `{marker}`")
    positions = [admission.index(marker) for marker in ordered]
    require(positions == sorted(positions), "native own-share custody must precede retention")
    require(
        "fnseat_matches(seat:&ValidatorCommitteeMemberV1,key:&PublicKey)->bool{"
        "seat.validator.public_key().borrowed_parts().is_ok_and(|(algorithm,bytes)|{"
        "algorithm==crate::sumeragi::crypto::validator_algorithm(key)&&bytes==key.as_bytes()})}"
        in admission,
        "native peer-share admission must compare the full sender key",
    )
    require(admission.count("pub(crate)fnaccept(") == 1, "native peer-share admission is not unique")
    peer = admission.split("pub(crate)fnaccept(", 1)[1].split("pub(crate)fn", 1)[0]
    ordered = (
        "self.ensure_source(state,&message.context,applied)?;",
        ".and_then(|index|current.committee.get(index)).ok_or(NativeBeaconError::Sender)?;",
        'if!seat_matches(seat,sender)&&!cfg!(all(test,sumeragi_core_mutation="HC932"))'
        "{returnErr(NativeBeaconError::Sender);}",
        "letinserted=active.aggregator.accept_partial(partial)?;",
    )
    for marker in ordered:
        require(marker in peer, f"native peer-share admission lost `{marker}`")
    positions = [peer.index(marker) for marker in ordered]
    require(
        positions == sorted(positions) and peer.count(".accept_partial(") == 1,
        "the source and sender checks must precede the only peer-share admission",
    )
    require(
        "test_network_emit_invalid_outbound_partial_v1" not in lifecycle
        and "signature_share[0] ^= 1" not in lifecycle,
        "protocol code must not inject test faults",
    )
    for marker in (
        "fn wrong_source_sender_and_proof_never_change_the_owned_round()",
        "fn native_invalid_local_share_is_never_retained_or_counted()",
        "partial.signature_share[0] ^= 1;",
        ".accept(&source, applied, &fixture.keys[1], &bad)",
    ):
        require(marker in producer_tests, f"native invalid-share unit coverage lost `{marker}`")


class SoraParliamentLifecycleCorridorSourceTests(unittest.TestCase):
    """Mutation-resistant source checks for the dedicated network corridor."""

    def test_semantic_mutations_require_and_isolate_the_actual_owner(self) -> None:
        source = "fn other() {\n    check(value);\n}\nfn actual() {\n    check(\n        value\n    );\n}\n"
        mutated = mutate_marker(source, "check(value);", owner="actual")
        self.assertIn("fn other() {\n    check(value);\n}", mutated)
        self.assertNotIn("check", mutated.split("fn actual()", 1)[1])
        for marker, owner in (("absent(value);", "actual"), ("check(value);", "missing")):
            with self.subTest(marker=marker, owner=owner), self.assertRaises(ContractError):
                mutate_marker(source, marker, owner=owner)

    def test_native_share_admission_rejects_removed_custody_and_fault_controls(self) -> None:
        sources = (
            TEST_NETWORK.read_text(encoding="utf-8"),
            DAEMON.read_text(encoding="utf-8"),
            BEACON.read_text(encoding="utf-8"),
            BEACON_LIFECYCLE.read_text(encoding="utf-8"),
            BEACON_PRODUCER_TESTS.read_text(encoding="utf-8"),
        )
        validate_native_beacon_admission_and_fixture_isolation(*sources)
        for marker in (
            ".attest_partial_signing_capability(active.aggregator.session(), index)",
            ".sign_partial(active.aggregator.session(), active.aggregator.payload())",
            "let encoded = control::encode_partial(&partial)?;",
            "active.own = Some(encoded);",
            ".and_then(|index| current.committee.get(index))",
            'if !seat_matches(seat, sender) && !cfg!(all(test, sumeragi_core_mutation = "HC932")) {',
            "algorithm == crate::sumeragi::crypto::validator_algorithm(key)",
            "&& bytes == key.as_bytes()",
            "let inserted = active.aggregator.accept_partial(partial)?;",
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_native_beacon_admission_and_fixture_isolation(
                    *sources[:3], mutate_marker(sources[3], marker), sources[4]
                )
        refusal = (
            'if !seat_matches(seat, sender) && !cfg!(all(test, sumeragi_core_mutation = "HC932")) {'
            " return Err(NativeBeaconError::Sender); }"
        )
        accepted = "let inserted = active.aggregator.accept_partial(partial)?;"
        late = mutate_marker(mutate_marker(sources[3], refusal), accepted, accepted + "\n" + refusal)
        with self.assertRaisesRegex(ContractError, "must precede the only peer-share admission"):
            validate_native_beacon_admission_and_fixture_isolation(*sources[:3], late, sources[4])
        with self.assertRaises(ContractError):
            validate_native_beacon_admission_and_fixture_isolation(
                *sources[:3], sources[3] + "\npartial.signature_share[0] ^= 1;\n", sources[4]
            )
        for marker in (
            "fn wrong_source_sender_and_proof_never_change_the_owned_round()",
            "fn native_invalid_local_share_is_never_retained_or_counted()",
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_native_beacon_admission_and_fixture_isolation(
                    *sources[:4], sources[4].replace(marker, "", 1)
                )

    def test_runner_and_workflow_are_exact_and_no_skip(self) -> None:
        validate_runner(RUNNER.read_text(encoding="utf-8"))
        validate_workflow(WORKFLOW.read_text(encoding="utf-8"))

    def test_runner_contract_rejects_each_removed_security_marker(self) -> None:
        source = RUNNER.read_text(encoding="utf-8")
        for marker in (
            "cargo build --locked",
            "--features test-network-parliament-signers",
            "TEST_NETWORK_BIN_IROHAD_PARLIAMENT_SIGNERS",
            "IROHA_TEST_SKIP_BUILD=1",
            "IROHA_TEST_REQUIRE_NETWORK=1",
            "IROHA_FAIL_ON_SANDBOX_SKIP=1",
            "cargo test --locked",
            "--features parliament-test-signers",
            "--test sora_parliament_lifecycle_smoke",
            "--test-threads=1",
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_runner(source.replace(marker, "", 1))

    def test_workflow_contract_rejects_each_removed_crypto_evidence_marker(self) -> None:
        source = WORKFLOW.read_text(encoding="utf-8")
        for marker in PARLIAMENT_CRYPTO_WORKFLOW_MARKERS:
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_workflow(mutate_parliament_workflow(source, marker))

    def test_target_and_boundary_guards_remain_feature_isolated(self) -> None:
        manifest = MANIFEST.read_text(encoding="utf-8")
        target = re.search(
            r'(?ms)^\[\[test\]\]\nname = "sora_parliament_lifecycle_smoke"\n'
            r'path = "tests/sora_parliament_lifecycle_smoke.rs"\n'
            r'required-features = \["parliament-test-signers"\]$',
            manifest,
        )
        require(target is not None, "Parliament test target lost its opt-in feature")

        corridor = read_corridor_source()
        require(
            '#[path = "sora_parliament_no_result_paths.rs"]\nmod no_result_paths;'
            in corridor,
            "Parliament lifecycle target lost its NoResult support module",
        )
        require(
            '#[path = "sora_parliament_failure_paths.rs"]\nmod failure_paths;'
            in corridor,
            "Parliament lifecycle target lost its failure-path module",
        )
        require(
            '#[path = "sora_parliament_committee_rotation.rs"]\nmod committee_rotation;'
            in corridor,
            "Parliament lifecycle target lost its committee-rotation module",
        )
        helper_calls = corridor.count("assert_transition_rejected_without_state_change(")
        require(
            helper_calls == 3,
            "corridor must retain the helper plus two boundary/replay checks",
        )
        for retired in (
            "CastPlainBallot",
            "FinalizeReferendum",
            "EnactReferendum",
            "ConstructCertificate",
            "MarkEnacted",
        ):
            require(retired not in corridor, f"corridor regained retired `{retired}`")
        validate_required_bounded_soranet_pow(corridor)
        validate_consensus_sized_test_stacks(corridor)
        validate_native_sortition_helpers(corridor)
        validate_public_finding_no_result_retries_and_restore(corridor)
        validate_exact_absence_classification(corridor)
        validate_parliament_failure_paths(corridor)
        validate_capacity_failure_genesis(corridor)
        validate_beacon_mode_profiles(corridor)
        validate_mandatory_npos_boundary(corridor)
        validate_beacon_rotation_fixture(
            BEACON_TEST_SIGNER.read_text(encoding="utf-8")
        )
        validate_committee_rotation_corridor(corridor)
        validate_fail_closed_npos_boundary(corridor)
        validate_native_beacon_admission_and_fixture_isolation(
            TEST_NETWORK.read_text(encoding="utf-8"),
            DAEMON.read_text(encoding="utf-8"),
            BEACON.read_text(encoding="utf-8"),
            BEACON_LIFECYCLE.read_text(encoding="utf-8"),
            BEACON_PRODUCER_TESTS.read_text(encoding="utf-8"),
        )

    def test_economic_corridors_require_funded_replay_and_absent_authority(self) -> None:
        corridor = read_corridor_source()
        validate_economic_corridors(corridor)
        for marker in (
            "mod funded;",
            "definition_inactive",
            "failure.validate_for_hash(transaction.hash())?",
            ".block_on(economic_release_before_grant())",
            "head.head.is_none() && receipt.receipt.is_none()",
            *ECONOMIC_READ_GUARDS,
            "assert_eq!(&head.account, peer_client.client().account());",
            "assert_eq!(head.claimable, 0);",
            "draw(100, 800)",
            "draw(300, 300)",
            "replay.verify(&proof)?",
            "opening_mints(anchor.block(), &parties)?",
            "fee_batch(tx, network, fee, roles, &mut parties)?",
            "balances.reconcile(step)",
            "&release.expected_remaining_amount",
            "tx.authority() == applicant",
            "submissions.insert(id)",
            "assert_eq!(restored.header().prev_block_hash(), previous)",
            "hex::encode(execution.parent_world_state_root.0)",
            "hex::encode(execution.world_state_root.0)",
            "assert_eq!(fs::read_to_string(file)?, id)",
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_economic_corridors(corridor.replace(marker, ""))

    def test_economic_corridors_wait_for_published_state_on_all_peers(self) -> None:
        corridor = read_corridor_source()
        validate_economic_corridors(corridor)
        for owner, marker in (
            ("observe_economic_height", "observe_exact_height(&peer.client(), height,"),
            ("assert_economic_release_refused", "observe_economic_height(network, height).await?;"),
            ("economic_release_before_grant", "observe_exact_height(&peer.client(), tip,"),
            ("submit_sample", "enactment::observe_economic_height(network, next).await?;"),
            ("samples", "enactment::observe_economic_height(&network, tip).await?;"),
            ("samples", "enactment::observe_economic_height(&network, successor).await?;"),
            ("reject_sample_draw", "enactment::observe_economic_height(network, height).await?;"),
            ("restart_sample", "observe_exact_height(&peer.client(), tip,"),
        ):
            changed = mutate_marker(corridor, marker, owner=owner)
            with self.subTest(owner=owner, marker=marker), self.assertRaises(ContractError):
                validate_economic_corridors(changed)

    def test_funded_corridor_requires_actual_supply_and_distinct_draw_refusals(self) -> None:
        corridor = read_corridor_source()
        validate_economic_corridors(corridor)
        for owner, marker in (
            ("balances", "FindAssetDefinitionById::new(definition)"),
            ("balances", "supply.total_quantity()"),
            ("reject_sample_draw", "transaction.verify_signature()?"),
            ("reject_sample_draw", "transaction.encode_wire_v1()?"),
            ("reject_sample_draw", "assert_eq!(output.result.as_ref().err(), Some(&expected))"),
            ("samples", "&signer(supplier), draw(500, 800)"),
            ("samples", "only release authority may draw down lock"),
            ("samples", "asset lock remaining amount changed since the drawdown was prepared"),
            ("samples", "verify_closed().await?; restart_sample(&network, tip).await?;"),
            ("samples", "AssetEscrowStatus::Cancelled"),
            ("samples", "only locked asset locks can be drawn down"),
        ):
            changed = mutate_marker(corridor, marker, owner=owner)
            with self.subTest(owner=owner, marker=marker), self.assertRaises(ContractError):
                validate_economic_corridors(changed)

    def test_required_bounded_soranet_pow_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        mutations = {
            "shared builder PoW override introduced": mutate_marker(
                corridor,
                ".with_config_layer(|layer| {",
                '''.with_config_layer(|layer| {
            layer.write(
                ["network", "soranet_handshake", "pow", "required"],
                false,
            );''',
                owner="builder_with_signer_modes",
            ),
            "shared builder memory cost raised": mutate_marker(
                corridor,
                "i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB)",
                "64_i64 * 1024",
                owner="builder_with_signer_modes",
            ),
            "mandatory NPoS time cost raised": mutate_mandatory_npos_test(
                corridor, '"time_cost"', '"time_cost_mutated"'
            ),
            "fail-closed NPoS lanes raised": mutate_fail_closed_npos_test(
                corridor, '"lanes"', '"lanes_mutated"'
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_required_bounded_soranet_pow(mutated)

    def test_consensus_sized_test_stacks_reject_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        mutations = {
            "mandatory caller stack removed": mutate_mandatory_npos_test(
                corridor, ".stack_size(PARLIAMENT_NETWORK_STACK_BYTES)"
            ),
            "mandatory worker stack removed": mutate_mandatory_npos_test(
                corridor, ".thread_stack_size(PARLIAMENT_NETWORK_STACK_BYTES)"
            ),
            "fail-closed wrapper disconnected": mutate_fail_closed_npos_test(
                corridor,
                f"{FAIL_CLOSED_NPOS_TEST_NAME}_impl()",
                f"{FAIL_CLOSED_NPOS_TEST_NAME}_disabled()",
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_consensus_sized_test_stacks(mutated)

    def test_native_sortition_helpers_reject_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        validate_native_sortition_helpers(corridor)
        mutations = {
            "retired mid-epoch slot": corridor + "\n    let slot = request_height + 4;\n",
            "sortition pulse transaction race": corridor
            + '\n    tick(&client, "finalize the demanded sortition pulse")?;\n',
            "restored Parliament-demanded pulse wait": corridor.replace(
                "advance_to_height_with_carriers(network, client, slot, label).await?;",
                "advance_to_height_with_carriers(network, client, slot, label).await?;\n"
                "    network.ensure_blocks(sortition_pulse_height).await?;",
                1,
            ),
        }
        for name, markers in SORTITION_SLOT_HELPER_MARKERS.items():
            for marker in markers:
                mutations[f"{name} lost {marker}"] = mutate_marker(
                    corridor, marker, "", owner=name
                )
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_native_sortition_helpers(mutated)

    def test_governance_isolation_corridor_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        validate_governance_isolation_corridor(corridor)
        mutations = {
            "ignored test": mutate_governance_isolation_test(
                corridor,
                PARLIAMENT_NETWORK_TEST_ATTRIBUTE,
                f"#[ignore]\n{PARLIAMENT_NETWORK_TEST_ATTRIBUTE}",
            ),
            "wrapper disconnected": mutate_governance_isolation_test(
                corridor,
                f"{GOVERNANCE_ISOLATION_TEST_NAME}_impl(),",
                "std::future::ready(Ok(())),",
            ),
            "short epoch": mutate_governance_isolation_test(
                corridor,
                "let builder = enactment::builder_with_signer_modes(",
                "let builder = with_signed_npos_epoch(other(",
            ),
            "positive custody": mutate_governance_isolation_test(
                corridor,
                "FAIL_CLOSED_BEACON_SIGNER_MODES,\n    )",
                "POSITIVE_BEACON_SIGNER_MODES,\n    )",
            ),
            "guarded horizon": mutate_governance_isolation_test(
                corridor,
                "assert_ne!(horizon.next_required_pulse_height, Some(retired_slot));",
                "if let Some(horizon) = status.beacon_horizon {\n"
                "    assert_ne!(horizon.next_required_pulse_height, Some(retired_slot));\n"
                "}",
            ),
            "fewer carriers": corridor.replace(
                "ISOLATION_CARRIERS_PAST_RETIRED_SLOT: u64 = 12;",
                "ISOLATION_CARRIERS_PAST_RETIRED_SLOT: u64 = 1;",
                1,
            ),
        }
        for marker in GOVERNANCE_ISOLATION_MARKERS:
            mutations[f"lost {marker}"] = mutate_governance_isolation_test(corridor, marker)
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_governance_isolation_corridor(mutated)

    def test_sortition_corridors_are_executable_and_never_ignored(self) -> None:
        corridor = read_corridor_source()
        validate_sortition_corridors_execute(corridor)
        runner = RUNNER.read_text(encoding="utf-8")
        self.assertNotIn("--ignored", runner)
        self.assertNotIn("--include-ignored", runner)
        mutations = {}
        for name in SORTITION_ONLY_CORRIDOR_TEST_NAMES:
            mutations[f"{name} bare ignore"] = corridor.replace(
                f"#[test]\nfn {name}()", f"#[test]\n#[ignore]\nfn {name}()", 1
            )
            mutations[f"{name} renamed"] = corridor.replace(
                f"#[test]\nfn {name}()", f"#[test]\nfn {name}_disabled()", 1
            )
        for label, mutated in mutations.items():
            self.assertNotEqual(mutated, corridor, f"{label}: mutation did not change the source")
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_sortition_corridors_execute(mutated)

    def test_public_finding_no_result_retries_and_restore_reject_mutations(self) -> None:
        corridor = read_corridor_source()
        validate_public_finding_no_result_retries_and_restore(corridor)
        with self.assertRaises(ContractError):
            validate_public_finding_no_result_retries_and_restore(
                corridor.replace(
                    f"#[test]\nfn {NO_RESULT_TEST_NAME}()",
                    f"#[test]\n#[ignore]\nfn {NO_RESULT_TEST_NAME}()",
                    1,
                )
            )
        for marker in (
            "expected_sortition_slot(network, client, retry_id, retry_request_height, None).await?;",
            "retry_pulse_height > sortition_pulse_height,",
            "failed_height < public_finding_deadline",
            "ParliamentNoResultKindV1::PublicFindingQuorumUnreachable",
            "public-finding quorum-unreachable effect isolation",
            "public-finding peer effect isolation",
            "attempt_sequence: 1",
            "iroha.integration.parliament.competing-public-finding.v1",
            "ParliamentNoResultKindV1::PublicFindingDeadlineExpired",
            "attempt_sequence: 2",
            "peer_retry.state_payload_hex",
            '.write(["snapshot", "mode"], "read_write")',
            "integration_tests::sync::published_snapshot_height(&snapshot_dir)?",
            ".is_some_and(|height| height >= second_retry_height)",
            "restored_second_retry.state_payload_hex",
            NO_RESULT_RESTART_CONTRACT_ABSENCE,
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_public_finding_no_result_retries_and_restore(
                    corridor.replace(marker, "", 1)
                )

    def test_exact_absence_classification_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        validate_exact_absence_classification(corridor)
        for marker in EXACT_ABSENCE_CLASSIFICATION_MARKERS:
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                owner = {
                    "match read_on_dedicated_thread({": "assert_asset_not_found",
                    "NonZeroU64::new(height)": "exact_block",
                }.get(marker)
                validate_exact_absence_classification(
                    mutate_marker(corridor, marker, owner=owner)
                )

        broad_mutations = {
            "governed-contract lookup": corridor
            + "\nclient.get_gov_contract_json(contract_address).is_err();\n",
            "citizenship asset lookup": corridor
            + "\nclient.query_single(FindAssetById::new("
            "citizen_asset_id.clone())).is_err();\n",
            "global beacon pulse lookup": corridor
            + "\npulse_at(&client, pulse_height - 1).is_err();\n",
            "asset absence accepts a present exact match": corridor.replace(
                "Ok(asset) => Err(eyre!(",
                "Ok(asset) => Ok(eyre!(",
                1,
            ),
            "asset absence drops exact request binding": corridor.replace(
                "let query = FindAssetById::new(asset_id.clone());",
                "let query = FindAssetById::new(other_asset_id.clone());",
                1,
            ),
            "asset absence bypasses bound query": corridor.replace(
                "move || Ok(client.query_single(query))",
                "move || Ok(client.query_single(other_query))",
                1,
            ),
            "asset absence accepts status-only not-found": corridor.replace(
                "QueryExecutionFail::Find(\n            FindError::Asset(missing),\n        )",
                "QueryExecutionFail::NotFound",
                1,
            ),
            "asset absence swallows a failed query": corridor.replace(
                'Err(error) => Err(eyre!(\n            "{label}: expected typed absence',
                'Err(error) => Ok(()),\n            "{label}: expected typed absence',
                1,
            ),
            "asset absence accepts a wrong identifier": corridor.replace(
                "if missing.as_ref() == asset_id => Ok(())",
                "if missing.as_ref() != asset_id => Ok(())",
                1,
            ),
            "block lookup drops exact height check": corridor.replace(
                "if block.header().height() != requested_height {",
                "if false {",
                1,
            ),
            "block lookup drops proof header binding": corridor.replace(
                "if block.header() != proof.block_header {",
                "if false {",
                1,
            ),
            "unbounded block inventory query": corridor.replace(
                ".get_sumeragi_finality_proof(requested_height, root_scope)",
                ".query(FindBlocks)\n        .execute_all()",
                1,
            ),
            "inactive route still expects HTTP 404": corridor.replace(
                "response.status() != iroha::http::StatusCode::OK",
                "response.status() != iroha::http::StatusCode::NOT_FOUND",
                1,
            ),
            "inactive found=true projection": corridor.replace(
                "Some(false)", "Some(true)", 1
            ),
            "inactive response permits extra fields": corridor.replace(
                "object.len() != 3", "object.len() < 3", 1
            ),
        }
        for label, mutated in broad_mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_exact_absence_classification(mutated)

    def test_parliament_failure_paths_reject_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        for name, markers in PARLIAMENT_FAILURE_PATH_MARKERS.items():
            with self.subTest(name=name, marker="test name"), self.assertRaises(
                ContractError
            ):
                validate_parliament_failure_paths(
                    corridor.replace(f"fn {name}()", f"fn {name}_disabled()", 1)
                )
            for marker in markers:
                with self.subTest(name=name, marker=marker), self.assertRaises(
                    ContractError
                ):
                    validate_parliament_failure_paths(
                        mutate_parliament_failure_path_test(corridor, name, marker)
                    )

    def test_capacity_failure_genesis_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        for marker in (
            CAPACITY_DOMAIN_REGISTRATION,
            CAPACITY_ASSET_REGISTRATION,
            CAPACITY_EXACT_ASSET,
            CAPACITY_ACCOUNT_REGISTRATION,
            CAPACITY_BOND_MINT,
            CAPACITY_CITIZEN_REGISTRATION,
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_capacity_failure_genesis(
                    mutate_capacity_failure_builder(corridor, marker)
                )

        reordered = mutate_capacity_failure_builder(
            corridor, CAPACITY_DOMAIN_REGISTRATION, "__CAPACITY_DOMAIN_REGISTRATION__"
        )
        reordered = mutate_capacity_failure_builder(
            reordered, CAPACITY_ASSET_REGISTRATION, CAPACITY_DOMAIN_REGISTRATION
        )
        reordered = mutate_capacity_failure_builder(
            reordered, "__CAPACITY_DOMAIN_REGISTRATION__", CAPACITY_ASSET_REGISTRATION
        )
        with self.subTest(marker="domain/asset order"), self.assertRaises(ContractError):
            validate_capacity_failure_genesis(reordered)

    def test_beacon_rotation_fixture_rejects_adversarial_mutations(self) -> None:
        source = BEACON_TEST_SIGNER.read_text(encoding="utf-8")
        for marker in (
            "bootstrap_session_v1(network_id, &roster)?,",
            "signed_ceremony_v1(session, ordered_signing_keys, budget)",
            "Some(&mut dealer_rng),",
            "let dkg_session = record.adaptive_dkg.session;",
            "|| dkg_session.network_id != self.network_id",
            ".filter(|key| key.validator == self.local_peer)",
            "exact_seat_signer_supports_a_certified_successor_session",
            "seat_signer_follows_the_committed_transcript_not_a_rebuilt_one",
        ):
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_beacon_rotation_fixture(source.replace(marker, "", 1))
        for retired in (
            "fn deterministic_fixture_v1() {}",
            "const TEST_SUCCESSOR_SESSION_ID_DOMAIN_V1: &[u8] = b\"x\";",
        ):
            with self.subTest(retired=retired), self.assertRaises(ContractError):
                validate_beacon_rotation_fixture(f"{source}\n{retired}\n")

    def test_committee_rotation_corridor_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        validate_committee_rotation_corridor(corridor)
        owner = f"{COMMITTEE_ROTATION_TEST_NAME}_impl"
        mutations = {
            "renamed test": mutate_committee_rotation_test(
                corridor,
                f"fn {COMMITTEE_ROTATION_TEST_NAME}()",
                f"fn {COMMITTEE_ROTATION_TEST_NAME}_disabled()",
            ),
            "ignored test": mutate_committee_rotation_test(
                corridor,
                PARLIAMENT_NETWORK_TEST_ATTRIBUTE,
                f"#[ignore]\n{PARLIAMENT_NETWORK_TEST_ATTRIBUTE}",
            ),
            "permissioned consensus": mutate_committee_rotation_test(
                corridor, ".with_npos_consensus()", ".with_permissioned_consensus()"
            ),
            "shorter epoch": corridor.replace(
                "const ROTATION_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 16;",
                "const ROTATION_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 8;",
                1,
            ),
            "fixed successor attempt": mutate_marker(
                corridor, "attempt_id: transition_id,", "attempt_id: [0xA8; 32],", owner=owner
            ),
            "successor installed without the incumbent predecessor": mutate_marker(
                corridor,
                "Some(incumbent_record.session.session_id),\n"
                "                successor_record.session.session_id,",
                "None, successor_record.session.session_id,",
                owner=owner,
            ),
            "credentials omitted": mutate_marker(
                corridor, "ValidatorCommitteeOperationV1::PrepareCredentials(", owner=owner
            ),
            "readiness omitted": mutate_marker(
                corridor, "ValidatorCommitteeOperationV1::AdmitSeat(", owner=owner
            ),
            "activation not asserted": mutate_marker(
                corridor,
                "assert_eq!(activated.decision, ValidatorEpochDecisionV1::Activate);",
                "let _ = activated.decision;",
                owner=owner,
            ),
            "successor pulse verified on the incumbent session": mutate_marker(
                corridor,
                "&successor_pulse,\n        &successor_session,",
                "&successor_pulse,\n        &incumbent_session,",
                owner=owner,
            ),
            "successor pulse awaited without real work": mutate_marker(
                corridor,
                "advance_to_height_with_carriers(\n        &network,\n        &client,\n"
                "        successor_pulse_height,",
                "network.ensure_blocks(successor_pulse_height).await?; drop((&network, &client,",
                owner=owner,
            ),
            "prefix authentication omitted": mutate_marker(
                corridor, "finality::visit_certified_prefix(", owner=owner
            ),
            "fail-stop status omitted": mutate_marker(
                corridor, "!status.is_halted()", "true", owner=owner
            ),
            "pulse read from an uncertified source": mutate_marker(
                corridor,
                "pulses.push(pulse_at(&peer.client(), height, network).await?);",
                "pulses.push(payload_pulse(&peer.client(), height).await?);",
                owner="agreed_mandatory_pulse",
            ),
            "per-validator reads race the commit": mutate_marker(
                corridor,
                "await_every_validator(network, height, label).await?;",
                owner="agreed_mandatory_pulse",
            ),
            "successor transcript built on another roster": mutate_marker(
                corridor,
                "&ordered_validator_signing_keys(&network, &target_roster)?,",
                "&ordered_validator_signing_keys(&network, &incumbent_roster)?,",
                owner=owner,
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label):
                self.assertNotEqual(mutated, corridor, f"{label}: mutation did not apply")
                with self.assertRaises(ContractError):
                    validate_committee_rotation_corridor(mutated)
        for marker in COMMITTEE_ROTATION_MARKERS:
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_committee_rotation_corridor(
                    mutate_marker(corridor, marker, owner=owner)
                )
        with self.assertRaises(ContractError):
            validate_sortition_corridors_execute(
                corridor.replace(
                    f"#[test]\nfn {COMMITTEE_ROTATION_TEST_NAME}()",
                    f"#[test]\n#[ignore]\nfn {COMMITTEE_ROTATION_TEST_NAME}()",
                    1,
                )
            )

    def test_mandatory_npos_boundary_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        mutations = {
            "renamed test": mutate_mandatory_npos_test(
                corridor, MANDATORY_NPOS_TEST_NAME, f"{MANDATORY_NPOS_TEST_NAME}_disabled"
            ),
            "ignored test": mutate_mandatory_npos_test(
                corridor,
                PARLIAMENT_NETWORK_TEST_ATTRIBUTE,
                f"#[ignore]\n{PARLIAMENT_NETWORK_TEST_ATTRIBUTE}",
            ),
            "permissioned consensus": mutate_mandatory_npos_test(
                corridor, ".with_npos_consensus()", ".with_permissioned_consensus()"
            ),
            "one peer": mutate_mandatory_npos_test(
                corridor, ".with_peers(VALIDATOR_COUNT)", ".with_peers(1)"
            ),
            "one-peer validator constant": corridor.replace(
                "const VALIDATOR_COUNT: usize = 4;",
                "const VALIDATOR_COUNT: usize = 1;",
                1,
            ),
            "missing epoch constant": corridor.replace(
                "const MANDATORY_NPOS_EPOCH_LENGTH_BLOCKS: u64 = 8;", "", 1
            ),
            "pulse awaited without real work": mutate_mandatory_npos_test(
                corridor,
                PULSE_PROGRESSION,
                "network.ensure_blocks(pulse_height).await?;",
            ),
            "missing pulse-height progression": mutate_mandatory_npos_test(
                corridor, PULSE_PROGRESSION
            ),
            "missing boundary progression": mutate_mandatory_npos_test(
                corridor, BOUNDARY_PROGRESSION
            ),
            "missing successor progression": mutate_mandatory_npos_test(
                corridor, SUCCESSOR_PROGRESSION
            ),
            "seed read without equality": mutate_mandatory_npos_test(
                corridor,
                SUCCESSOR_SEED_EQUALITY,
                "let _ = (context.leader_seed, successor_seed);",
            ),
            "missing pulse verifier": mutate_mandatory_npos_test(
                corridor, "verify_finalized_global_threshold_beacon_pulse_v1("
            ),
            "missing committee assertion": mutate_mandatory_npos_test(
                corridor, "assert_eq!(beacon_record.session.committee_size, 4);"
            ),
            "missing threshold assertion": mutate_mandatory_npos_test(
                corridor, "assert_eq!(beacon_record.session.threshold, 2);"
            ),
            "retained transcript binding omitted": mutate_mandatory_npos_test(
                corridor, "transcript_hash: expected_transcript,"
            ),
            "genesis identity check omitted": mutate_mandatory_npos_test(
                corridor, "finality::visit_certified_prefix("
            ),
            "successor pulse not bound to retained session": mutate_mandatory_npos_test(
                corridor,
                "assert_eq!(successor_pulse.session_id, beacon_record.session.session_id);",
                "assert_ne!(successor_pulse.session_id, beacon_record.session.session_id);",
            ),
            "retained pulse not independently verified": mutate_mandatory_npos_test(
                corridor, "&validated_beacon_session,"
            ),
            "second epoch seed equality omitted": mutate_mandatory_npos_test(
                corridor,
                "assert_eq!(context.leader_seed, second_successor_seed);",
                "let _ = (context.leader_seed, second_successor_seed);",
            ),
            "successor fail-stop status omitted": mutate_mandatory_npos_test(
                corridor, "!status.is_halted()", "true"
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_mandatory_npos_boundary(mutated)

    def test_retained_authority_rejects_each_missing_authenticated_marker(self) -> None:
        corridor = read_corridor_source()
        validate_mandatory_npos_boundary(corridor)
        for marker in RETAINED_AUTHORITY_MARKERS:
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                validate_mandatory_npos_boundary(
                    mutate_mandatory_npos_test(corridor, marker)
                )

    def test_native_finality_rejects_missing_or_disconnected_authentication(self) -> None:
        """Genesis, source, committee, votes and deadline checks must precede the callback."""
        corridor = read_corridor_source()
        validate_mandatory_npos_boundary(corridor)
        for marker in NATIVE_FINALITY_MARKERS:
            with self.subTest(marker=marker), self.assertRaises(ContractError):
                changed = mutate_marker(corridor, marker, owner="visit_certified_prefix")
                validate_mandatory_npos_boundary(changed + "\n/* " + marker + " */\n")
        with self.subTest(marker="disconnected module"), self.assertRaises(ContractError):
            validate_mandatory_npos_boundary(corridor.replace(
                '#[path = "sora_parliament_finality.rs"]\npub mod finality;', "", 1,
            ))

    def test_native_finality_rejects_genesis_only_prefix_and_missing_rejections(self) -> None:
        """A present predicate without its refusal cannot establish authentication."""
        corridor = read_corridor_source()
        validate_mandatory_npos_boundary(corridor)
        for argument in ("&network", "&client", "second_boundary_height + 1"):
            marker = RETAINED_AUTHORITY_MARKERS[0]
            replacement = marker.replace(argument, "1" if argument.endswith(" + 1") else "&other")
            with self.subTest(argument=argument), self.assertRaises(ContractError):
                validate_mandatory_npos_boundary(
                    mutate_mandatory_npos_test(corridor, marker, replacement)
                )
        for marker in NATIVE_FINALITY_MARKERS:
            if "{returnErr(" not in marker:
                continue
            condition, rejection = marker.split("{", 1)
            for replacement in (condition + "{}", condition + "{let_=" + rejection[6:]):
                with self.subTest(marker=marker, replacement=replacement), self.assertRaises(ContractError):
                    validate_mandatory_npos_boundary(
                        mutate_marker(corridor, marker, replacement, owner="visit_certified_prefix")
                    )

    def test_beacon_mode_profiles_reject_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        mutations = {
            "positive invalid becomes valid": corridor.replace(
                "const POSITIVE_BEACON_SIGNER_MODES",
                "const MUTATED_POSITIVE_BEACON_SIGNER_MODES",
                1,
            ),
            "fail-closed second absent becomes valid": corridor.replace(
                "const FAIL_CLOSED_BEACON_SIGNER_MODES",
                "const MUTATED_FAIL_CLOSED_BEACON_SIGNER_MODES",
                1,
            ),
            "shared builder returns to all-valid shorthand": mutate_marker(
                corridor,
                ".with_parliament_beacon_signer_modes(signer_modes)",
                ".with_parliament_test_signers()",
                owner="builder_with_signer_modes",
            ),
            "shared builder loses the positive profile": mutate_marker(
                corridor,
                "builder_with_signer_modes(builder, POSITIVE_BEACON_SIGNER_MODES),",
                "builder_with_signer_modes(builder, FAIL_CLOSED_BEACON_SIGNER_MODES),",
                owner="builder",
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_beacon_mode_profiles(mutated)

    def test_fail_closed_npos_boundary_rejects_adversarial_mutations(self) -> None:
        corridor = read_corridor_source()
        mutations = {
            "renamed test": mutate_fail_closed_npos_test(
                corridor,
                FAIL_CLOSED_NPOS_TEST_NAME,
                f"{FAIL_CLOSED_NPOS_TEST_NAME}_disabled",
            ),
            "ignored test": mutate_fail_closed_npos_test(
                corridor,
                PARLIAMENT_NETWORK_TEST_ATTRIBUTE,
                f"#[ignore]\n{PARLIAMENT_NETWORK_TEST_ATTRIBUTE}",
            ),
            "permissioned consensus": mutate_fail_closed_npos_test(
                corridor,
                ".with_npos_consensus()",
                ".with_permissioned_consensus()",
            ),
            "one peer": mutate_fail_closed_npos_test(
                corridor,
                ".with_peers(VALIDATOR_COUNT)",
                ".with_peers(1)",
            ),
            "all-valid shorthand": mutate_fail_closed_npos_test(
                corridor,
                ".with_parliament_beacon_signer_modes(FAIL_CLOSED_BEACON_SIGNER_MODES)",
                ".with_parliament_test_signers()",
            ),
            "threshold weakened": mutate_fail_closed_npos_test(
                corridor,
                "assert_eq!(beacon_record.session.threshold, 2);",
                "assert_eq!(beacon_record.session.threshold, 1);",
            ),
            "idle pulse height": mutate_fail_closed_npos_test(
                corridor, FAIL_CLOSED_PULSE_CARRIER
            ),
            "unbounded block wait": mutate_fail_closed_npos_test(
                corridor,
                "let unexpected_pulse_height = tokio::time::timeout(",
                "let unexpected_pulse_height = passthrough(",
            ),
            "per-request context rebuild disconnected": mutate_fail_closed_npos_test(
                corridor,
                "integration_tests::sync::rebind_blocking_client(&peer.client(), |builder| {",
                "disconnected_context(&peer.client(), |builder| {",
            ),
            "per-request timeout disabled": mutate_fail_closed_npos_test(
                corridor,
                "builder.torii_request_timeout = status_poll_request_timeout;",
                "builder.torii_request_timeout = Duration::ZERO;",
            ),
            "pulse activation deadline omitted": mutate_fail_closed_npos_test(
                corridor,
                "if Instant::now() >= activation_deadline {",
                "if false {",
            ),
            "post-observation deadline omitted": mutate_fail_closed_npos_test(
                corridor,
                "if Instant::now() >= post_observation_deadline {",
                "if false {",
            ),
            "applied predecessor handoff weakened": mutate_fail_closed_npos_test(
                corridor,
                "assert!(status.awaiting);",
                "assert!(!status.awaiting);",
            ),
            "pre-application predecessor accepted as active": mutate_fail_closed_npos_test(
                corridor,
                "return false;",
                "return true;",
            ),
            "activation height-fetch retry omitted": mutate_fail_closed_npos_test(
                corridor,
                '''Err(error) => {
                    last_activation_status_error =
                        Some(format!("peer {peer_index} height: {error}"));
                    all_pulse_heights_active = false;
                    continue;
                }''',
                "Err(error) => return Err(error.into()),",
            ),
            "activation Sumeragi-status retry omitted": mutate_fail_closed_npos_test(
                corridor,
                '''Err(error) => {
                    last_activation_status_error =
                        Some(format!("peer {peer_index} sumeragi status: {error}"));
                    all_pulse_heights_active = false;
                    continue;
                }''',
                "Err(error) => return Err(error.into()),",
            ),
            "post-observation height-fetch retry omitted": mutate_fail_closed_npos_test(
                corridor,
                '''Err(error) => {
                    last_post_observation_status_error =
                        Some(format!("peer {peer_index} height: {error}"));
                    all_post_observation_statuses_verified = false;
                    continue;
                }''',
                "Err(error) => return Err(error.into()),",
            ),
            "post-observation Sumeragi-status retry omitted": mutate_fail_closed_npos_test(
                corridor,
                '''Err(error) => {
                    last_post_observation_status_error =
                        Some(format!("peer {peer_index} sumeragi status: {error}"));
                    all_post_observation_statuses_verified = false;
                    continue;
                }''',
                "Err(error) => return Err(error.into()),",
            ),
            "validator liveness omitted": mutate_fail_closed_npos_test(
                corridor,
                "peer.is_running()",
                "true",
            ),
            "validator fail-stop status omitted": mutate_fail_closed_npos_test(
                corridor,
                "!status.is_halted()",
                "true",
            ),
            "stalled height omitted": mutate_fail_closed_npos_test(
                corridor,
                "assert_eq!(status.committed_height, predecessor_height);",
            ),
        }
        for label, mutated in mutations.items():
            with self.subTest(label=label), self.assertRaises(ContractError):
                validate_fail_closed_npos_boundary(mutated)


if __name__ == "__main__":
    unittest.main()
