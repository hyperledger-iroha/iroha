#!/usr/bin/env python3
"""Validate SoraFS moderation panel rollout evidence artifacts."""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from sorafs_checker_preflight import (  # noqa: E402
    emit_checker_error_block,
    emit_checker_error_lines,
    emit_checker_exception,
    emit_checker_notice,
    render_and_write_checker_summary,
    validate_checker_preflight,
)
from sorafs_evidence_paths import (  # noqa: E402
    discover_evidence_files,
    evidence_path_identities,
)
from sorafs_evidence_json import (  # noqa: E402
    load_evidence_json_with_sha256_or_record_error,
)
from sorafs_evidence_validation import (  # noqa: E402
    archive_artifact_path_label,
    forbidden_non_production_markers,
    build_evidence_artifact,
    count_evidence_artifacts,
    recognized_evidence_artifacts,
    count_evidence_files,
    deployment_context_summary,
    evidence_gate_status,
    evidence_artifact_is_valid,
    evidence_artifact_fingerprint,
    evidence_schema_by_kind,
    hashable_evidence_values,
    init_evidence_artifact_buckets,
    build_required_evidence_summary,
    record_explicit_evidence_validation_errors,
    record_evidence_artifact,
    record_evidence_validation_errors,
    record_consistent_evidence_value,
    record_observed_evidence_value,
    require_2xx_status,
    require_bool_true,
    require_count_equal,
    require_count_value_equal,
    require_false,
    require_hex,
    require_config_backed_governance_approval,
    validate_standard_evidence_payload,
    require_maximum_int,
    require_maximum_value,
    require_minimum_int,
    require_non_negative_int,
    require_object,
    require_object_array,
    required_evidence_kind_names,
    require_passed_status,
    require_policy_digest,
    require_positive_int,
    require_recent_timestamp,
    require_string,
    require_string_coverage,
    require_string_equal,
    require_string_inventory_count_match,
    require_zero_count,
    validate_bound_evidence_digest_references,
    validate_bound_evidence_tuple_references,
)
from sorafs_required_kinds import (  # noqa: E402
    parse_required_kinds as parse_required_evidence_kinds,
)
from sorafs_response_args import (  # noqa: E402
    EvidenceArgumentParser,
    expand_response_args,
    non_negative_int_arg,
    positive_int_arg,
)


from sorafs_topology_qualification import (  # noqa: E402
    add_topology_qualification_argument,
    bind_lane_summary_to_topology,
)

SUMMARY_SCHEMA = "sorafs.moderation_panel.rollout_evidence_gate.v1"
MAX_EVIDENCE_BYTES = 2 * 1024 * 1024
DEFAULT_MAX_CANARY_AGE_SECS = 24 * 60 * 60
DEFAULT_MAX_EVENT_LAG_SECS = 15 * 60
DEFAULT_MAX_ROUTE_LATENCY_MS = 1_500
DEFAULT_MAX_VIEWER_URL_TTL_SECS = 5 * 60
DEFAULT_MIN_PANEL_SIZE = 7
DEFAULT_MIN_PEERS = 4
HEX64_LEN = 64
APPEAL_CASE_LABEL_PATTERN = re.compile(
    r"^moderation-appeal-case-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
APPEAL_CASE_LABEL_ERROR = (
    "cases[].name must match canonical lowercase `moderation-appeal-case-*`"
)
ROSTER_JUROR_LABEL_PATTERN = re.compile(
    r"^moderation-roster-juror-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
ROSTER_JUROR_LABEL_ERROR = (
    "jurors[].name must match canonical lowercase `moderation-roster-juror-*`"
)
VIEWER_SESSION_LABEL_PATTERN = re.compile(
    r"^moderation-viewer-session-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
VIEWER_SESSION_LABEL_ERROR = (
    "sessions[].name must match canonical lowercase `moderation-viewer-session-*`"
)
NOTIFICATION_LABEL_PATTERN = re.compile(
    r"^moderation-notification-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
NOTIFICATION_LABEL_ERROR = (
    "notifications[].name must match canonical lowercase `moderation-notification-*`"
)
JUROR_LABEL_PATTERN = re.compile(r"^moderation-juror-[a-z0-9]+(?:-[a-z0-9]+)*\Z")
JUROR_LABEL_ERROR = (
    "jurors[].name must match canonical lowercase `moderation-juror-*`"
)
COMMIT_LABEL_PATTERN = re.compile(r"^moderation-commit-[a-z0-9]+(?:-[a-z0-9]+)*\Z")
COMMIT_LABEL_ERROR = (
    "commits[].name must match canonical lowercase `moderation-commit-*`"
)
REVEAL_LABEL_PATTERN = re.compile(r"^moderation-reveal-[a-z0-9]+(?:-[a-z0-9]+)*\Z")
REVEAL_LABEL_ERROR = (
    "reveals[].name must match canonical lowercase `moderation-reveal-*`"
)
SETTLEMENT_LABEL_PATTERN = re.compile(
    r"^moderation-settlement-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
SETTLEMENT_LABEL_ERROR = (
    "settlements[].name must match canonical lowercase `moderation-settlement-*`"
)
E2E_PEER_LABEL_PATTERN = re.compile(
    r"^moderation-peer-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
E2E_PEER_LABEL_ERROR = (
    "peers[].name must match canonical lowercase `moderation-peer-*`"
)
E2E_VALIDATOR_LABEL_PATTERN = re.compile(
    r"^moderation-validator-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
E2E_VALIDATOR_LABEL_ERROR = (
    "validators[].name must match canonical lowercase `moderation-validator-*`"
)
E2E_CASE_LABEL_PATTERN = re.compile(
    r"^moderation-case-[a-z0-9]+(?:-[a-z0-9]+)*\Z"
)
E2E_CASE_LABEL_ERROR = (
    "cases[].name must match canonical lowercase `moderation-case-*`"
)
FORBIDDEN_INVENTORY_LABEL_MARKERS = frozenset(
    (
        "debug",
        "dev",
        "draft",
        "example",
        "fake",
        "latest",
        "local",
        "mock",
        "placeholder",
        "private",
        "sample",
        "sandbox",
        "secret",
        "test",
        "todo",
    )
)

REQUIRED_INTAKE_ROUTES = (
    "appeal_submit",
    "case_status",
    "deposit_quote",
    "deposit_confirm",
)
REQUIRED_OPERATOR_ROUTES = (
    "operator_panel",
    "bridge_plan",
    "juror_plan",
    "commit_reveal_status",
)
REQUIRED_BALLOT_ROUTES = (
    "ballot_announce",
    "ballot_commit",
    "ballot_reveal",
    "ballot_tally",
    "ballot_events",
)
REQUIRED_DECISION_ROUTES = (
    "decision_publish",
    "decision_status",
    "challenge_status",
)
REQUIRED_OUTCOMES = ("uphold", "overturn", "modify", "escalate")
REQUIRED_PUBLICATION_TARGETS = (
    "governance_dag",
    "transparency_ledger",
    "moderation_cache",
    "appeal_finance",
    "reputation",
)
REQUIRED_VIEWER_EVENT_KINDS = (
    "view",
    "seek",
    "pause",
    "screenshot_attempt",
    "download_attempt",
    "annotation",
)
REQUIRED_VIEWER_ROLES = ("juror", "auditor", "legal_reviewer")
REQUIRED_VIEWER_SECURITY_CONTROLS = (
    "strict_csp",
    "offline_mode_disabled",
    "short_lived_urls",
    "role_scoped_manifest",
    "watermark_overlay",
)
REQUIRED_VIEWER_EXPORT_TARGETS = (
    "governance_dag",
    "transparency_ledger",
)
GATEWAY_COMPLIANCE_DENIAL_CODE = "gateway_compliance_denied"
GATEWAY_COMPLIANCE_DENIAL_SOURCES = ("baseline", "legal_safety_hold")
GATEWAY_COMPLIANCE_DENIAL_FIELDS = frozenset(
    (
        "status_code",
        "code",
        "source",
        "catalog_digest_hex",
    )
)
REQUIRED_COMMIT_REVEAL_SCENARIOS = (
    "happy_path",
    "duplicate_commit",
    "mismatched_reveal",
    "late_commit",
    "late_reveal",
    "missed_quorum",
    "no_show_failover",
    "contested_challenge",
)
REQUIRED_METRICS = (
    "sorafs_moderation_panel_case_total",
    "sorafs_moderation_panel_commit_total",
    "sorafs_moderation_panel_reveal_total",
    "sorafs_moderation_panel_tally_total",
    "sorafs_moderation_panel_decision_lag_seconds",
    "sorafs_moderation_panel_no_show_total",
)
CASE_BOUND_KINDS = (
    "sortition_roster",
    "evidence_viewer",
    "operator_workflow",
    "juror_notifications",
    "commit_reveal",
    "decision_publication",
    "settlement_integration",
    "transparency_reputation",
    "e2e_panel",
    "metrics_alerts",
    "governance_approval",
)
ROSTER_BOUND_KINDS = (
    "evidence_viewer",
    "operator_workflow",
    "juror_notifications",
    "commit_reveal",
    "decision_publication",
    "settlement_integration",
    "transparency_reputation",
    "e2e_panel",
    "metrics_alerts",
    "governance_approval",
)
TALLY_BOUND_KINDS = (
    "decision_publication",
    "settlement_integration",
    "transparency_reputation",
    "e2e_panel",
    "metrics_alerts",
    "governance_approval",
)
POLICY_BOUND_KINDS = ("governance_approval",)

SENSITIVE_KEYS = {
    "account_private_key",
    "access_log_body",
    "access_log_entries",
    "audit_log_body",
    "audit_log_entries",
    "authorization",
    "bearer_token",
    "body",
    "commit_payload",
    "commit_payload_b64",
    "evidence_body",
    "evidence_payload",
    "message_body",
    "nonce",
    "payload",
    "payload_b64",
    "payload_body",
    "payload_bytes",
    "private_ballot",
    "private_key",
    "raw_commit",
    "raw_access_log",
    "raw_decision",
    "raw_evidence",
    "raw_legal_hold_receipt",
    "raw_reveal",
    "raw_transparency_report",
    "reveal_payload",
    "reveal_payload_b64",
    "response_body",
    "secret",
    "signature_key",
    "signed_url",
    "signed_urls",
    "signed_transaction",
    "session_token",
    "session_tokens",
    "token",
    "url_signature",
    "watermark_secret",
    "watermark_key",
    "webauthn_assertion",
}


def require_only_required_values(
    payload: dict[str, Any],
    array_field: str,
    field: str,
    required_values: tuple[str, ...],
    errors: list[str],
) -> None:
    """Reject reviewed inventory rows outside a required closed string set."""

    values = payload.get(array_field)
    if not isinstance(values, list):
        return
    allowed = frozenset(required_values)
    for item in values:
        if field:
            if not isinstance(item, dict):
                continue
            value = item.get(field)
        else:
            value = item
        if not isinstance(value, str) or value not in allowed:
            errors.append(f"{array_field} must not include unknown values")
            return


@dataclass(frozen=True)
class EvidenceKind:
    """One SFM-4b rollout evidence class."""

    name: str
    schema: str


EVIDENCE_KINDS: tuple[EvidenceKind, ...] = (
    EvidenceKind("appeal_intake", "sorafs.moderation_panel.appeal_intake_canary.v1"),
    EvidenceKind("sortition_roster", "sorafs.moderation_panel.sortition_roster_canary.v1"),
    EvidenceKind("evidence_viewer", "sorafs.moderation_panel.evidence_viewer_canary.v1"),
    EvidenceKind("operator_workflow", "sorafs.moderation_panel.operator_workflow_canary.v1"),
    EvidenceKind("juror_notifications", "sorafs.moderation_panel.juror_notifications_canary.v1"),
    EvidenceKind("commit_reveal", "sorafs.moderation_panel.commit_reveal_canary.v1"),
    EvidenceKind("decision_publication", "sorafs.moderation_panel.decision_publication_canary.v1"),
    EvidenceKind(
        "settlement_integration",
        "sorafs.moderation_panel.settlement_integration_canary.v1",
    ),
    EvidenceKind(
        "transparency_reputation",
        "sorafs.moderation_panel.transparency_reputation_canary.v1",
    ),
    EvidenceKind("e2e_panel", "sorafs.moderation_panel.e2e_panel_canary.v1"),
    EvidenceKind("metrics_alerts", "sorafs.moderation_panel.metrics_alert_canary.v1"),
    EvidenceKind("governance_approval", "sorafs.moderation_panel.governance_approval.v1"),
)

SCHEMA_TO_KIND = {kind.schema: kind for kind in EVIDENCE_KINDS}
KIND_BY_NAME = {kind.name: kind for kind in EVIDENCE_KINDS}
DEFAULT_REQUIRED_KINDS = tuple(kind.name for kind in EVIDENCE_KINDS)
COMMON_EVIDENCE_REQUIRED_FIELDS: tuple[str, ...] = (
    "schema",
    "status",
    "deployment_id",
    "environment",
    "deployment_context_reviewed",
)
FRESH_EVIDENCE_REQUIRED_FIELDS = COMMON_EVIDENCE_REQUIRED_FIELDS + (
    "generated_at_unix",
)
EVIDENCE_REQUIRED_FIELDS: dict[str, tuple[str, ...]] = {
    "appeal_intake": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "route_count",
        "passed_route_count",
        "routes",
        "case_count",
        "accepted_case_count",
        "cases",
        "appellant_auth_enforced",
        "proof_token_verified",
        "deposit_confirmation_bound",
        "policy_reference_bound",
        "duplicate_case_rejected",
        "invalid_payload_rejected",
        "payloads_included",
        "response_bodies_included",
    ),
    "sortition_roster": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "pop_snapshot_digest_hex",
        "roster_hash_hex",
        "sortition_seed_hex",
        "panel_size",
        "jurors",
        "quorum",
        "pop_snapshot_bound",
        "juror_eligibility_verified",
        "failover_plan_present",
        "roster_privacy_preserved",
        "juror_private_data_included",
    ),
    "evidence_viewer": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "session_count",
        "attested_session_count",
        "sessions",
        "attested_viewer_enabled",
        "role_scoped_manifest_verified",
        "short_lived_urls_verified",
        "session_key_workflow_verified",
        "strict_csp_enforced",
        "offline_mode_disabled",
        "per_session_access_logged",
        "append_only_log_verified",
        "audit_log_tamper_rejected",
        "anomaly_events_recorded",
        "watermark_overlay_rendered",
        "watermark_metadata_hashed",
        "watermark_metadata_mismatch_rejected",
        "audit_digest_exported",
        "transparency_report_exported",
        "daily_digest_published",
        "payload_redaction_verified",
        "gateway_compliance_denial_enforced",
        "unauthorized_access_rejected",
        "stale_url_rejected",
        "session_replay_rejected",
        "legal_hold_policy_bound",
        "max_url_ttl_secs",
        "logged_session_count",
        "role_count",
        "roles_tested",
        "security_control_count",
        "viewer_security_controls",
        "access_event_kind_count",
        "access_event_kinds",
        "export_target_count",
        "export_targets",
        "session_manifest_digest_hex",
        "watermark_metadata_digest_hex",
        "access_log_digest_hex",
        "legal_hold_receipt_digest_hex",
        "transparency_report_digest_hex",
        "audit_digest_hex",
        "raw_evidence_included",
        "session_tokens_included",
        "signed_urls_included",
        "watermark_secrets_included",
        "response_bodies_included",
    ),
    "operator_workflow": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "route_count",
        "passed_route_count",
        "routes",
        "operator_role_enforced",
        "bridge_plan_generated",
        "juror_plan_generated",
        "mutation_forwarding_signed",
        "payload_bytes_rejected",
        "response_bodies_included",
    ),
    "juror_notifications": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "notification_count",
        "delivered_notification_count",
        "notifications",
        "juror_count",
        "jurors",
        "dedup_keys_verified",
        "transport_canary_passed",
        "retry_policy_verified",
        "private_payloads_rejected",
        "message_bodies_included",
        "response_bodies_included",
    ),
    "commit_reveal": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "route_count",
        "passed_route_count",
        "routes",
        "panel_size",
        "commit_count",
        "commits",
        "reveal_count",
        "reveals",
        "commit_auth_bound_to_juror",
        "reveal_auth_bound_to_juror",
        "quorum_satisfied",
        "challenge_buffer_enforced",
        "contested_tie_detected",
        "commit_digest_recomputed",
        "duplicate_commit_rejected",
        "mismatched_reveal_rejected",
        "late_commit_rejected",
        "late_reveal_rejected",
        "missed_quorum_detected",
        "no_show_failover_exercised",
        "juror_penalty_plan_emitted",
        "tally_deterministic_replay_verified",
        "governance_event_digest_bound",
        "executor_canary_passed",
        "max_event_lag_seconds",
        "scenario_count",
        "scenarios_exercised",
        "tally_digest_hex",
        "commit_payloads_included",
        "reveal_payloads_included",
    ),
    "decision_publication": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "route_count",
        "passed_route_count",
        "routes",
        "outcome_count",
        "outcomes",
        "decision_signature_verified",
        "governance_dag_event_published",
        "public_decision_trail_published",
        "challenge_dag_bound",
        "raw_decision_included",
    ),
    "settlement_integration": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "settlement_count",
        "settlements",
        "appeal_finance_report_published",
        "settlement_receipt_published",
        "treasury_reconciliation_passed",
        "no_show_penalties_applied",
        "reputation_penalty_handoff_present",
        "signed_transaction_included",
        "raw_ledger_included",
    ),
    "transparency_reputation": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "publication_target_count",
        "publication_targets",
        "moderation_cache_updated",
        "transparency_source_entry_published",
        "privacy_aggregate_updated",
        "reputation_delta_applied",
        "gateway_compliance_cache_updated",
        "payloads_included",
    ),
    "e2e_panel": FRESH_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "policy_digest_hex",
        "peer_count",
        "peers",
        "validator_count",
        "validators",
        "case_count",
        "cases",
        "appeal_submission_verified",
        "juror_selection_verified",
        "evidence_access_verified",
        "commit_reveal_verified",
        "decision_publication_verified",
        "settlement_verified",
        "all_peers_reconciled",
        "unexpected_failure_count",
        "raw_evidence_included",
    ),
    "metrics_alerts": COMMON_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "metrics_scrape_success",
        "dashboard_provisioned",
        "alert_rules_installed",
        "critical_alerts_firing",
        "metrics",
        "metric_count",
        "response_bodies_included",
    ),
    "governance_approval": COMMON_EVIDENCE_REQUIRED_FIELDS
    + (
        "case_digest_hex",
        "roster_hash_hex",
        "tally_digest_hex",
        "approved",
        "governance_vote_recorded",
        "iroha_config_bound",
        "config_source",
        "appeal_intake_policy_present",
        "sortition_policy_present",
        "evidence_access_policy_present",
        "commit_reveal_policy_present",
        "settlement_policy_present",
        "public_decision_policy_present",
        "e2e_panel_evidence_accepted",
        "policy_digest_hex",
    ),
}


@dataclass(frozen=True)
class ValidationOptions:
    """Thresholds for the SFM-4b moderation panel rollout gate."""

    now_unix: int
    max_canary_age_secs: int
    max_event_lag_secs: int
    max_route_latency_ms: int
    min_panel_size: int
    min_peers: int



FINGERPRINT_FIELDS: tuple[str, ...] = (
    "deployment_id",
    "environment",
    "deployment_context_reviewed",
    "case_digest_hex",
    "roster_hash_hex",
    "catalog_digest_hex",
    "tally_digest_hex",
    "policy_digest_hex",
    "session_manifest_digest_hex",
    "watermark_metadata_digest_hex",
    "access_log_digest_hex",
    "legal_hold_receipt_digest_hex",
    "transparency_report_digest_hex",
    "audit_digest_hex",
    "generated_at_unix",
    "peer_count",
    "validator_count",
    "case_count",
    "metric_count",
    "metrics",
)
E2E_RUN_DETAIL_FIELDS: tuple[str, ...] = (
    "deployment_id",
    "environment",
    "case_digest_hex",
    "roster_hash_hex",
    "tally_digest_hex",
    "generated_at_unix",
    "peer_count",
    "validator_count",
    "case_count",
)
EVIDENCE_VIEWER_DIGEST_SET_FIELDS: tuple[str, ...] = (
    "case_digest_hex",
    "roster_hash_hex",
    "catalog_digest_hex",
    "session_manifest_digest_hex",
    "watermark_metadata_digest_hex",
    "access_log_digest_hex",
    "legal_hold_receipt_digest_hex",
    "transparency_report_digest_hex",
    "audit_digest_hex",
)


def evidence_fingerprint_source(
    kind_name: str,
    payload: dict[str, Any],
) -> dict[str, Any]:
    """Flatten validated nested fields into a payload-free fingerprint source."""

    if kind_name != "evidence_viewer":
        return payload
    claim = payload.get("gateway_compliance_denial_enforced")
    if not isinstance(claim, dict):
        return payload
    catalog_digest = claim.get("catalog_digest_hex")
    if not isinstance(catalog_digest, str) or re.fullmatch(
        rf"[0-9a-f]{{{HEX64_LEN}}}",
        catalog_digest,
    ) is None:
        return payload
    return payload | {"catalog_digest_hex": catalog_digest}


def require_exact_fields(
    payload: dict[str, Any],
    expected: frozenset[str],
    errors: list[str],
    *,
    path: str,
) -> None:
    """Reject missing and unknown fields in a bounded canonical object."""

    actual = frozenset(payload)
    missing = sorted(expected - actual)
    unknown = sorted(actual - expected)
    if missing:
        errors.append(f"{path} is missing required fields: {', '.join(missing)}")
    if unknown:
        errors.append(f"{path} contains unknown fields: {', '.join(unknown)}")


def validate_gateway_compliance_denial_claim(
    payload: dict[str, Any],
    errors: list[str],
) -> None:
    """Require a payload-free observation of a validated Torii denial envelope.

    The observer retains code and maps details.reject_code to source and
    details.actual to catalog_digest_hex. This claim is not an HTTP body; raw
    bodies and human messages remain forbidden in rollout evidence.
    """

    path = "gateway_compliance_denial_enforced"
    claim = require_object(payload.get(path), path, errors)
    require_exact_fields(
        claim,
        GATEWAY_COMPLIANCE_DENIAL_FIELDS,
        errors,
        path=path,
    )
    if claim.get("status_code") != 451:
        errors.append(f"{path}.status_code must be exactly 451")
    if claim.get("code") != GATEWAY_COMPLIANCE_DENIAL_CODE:
        errors.append(
            f"{path}.code must be exactly {GATEWAY_COMPLIANCE_DENIAL_CODE}"
        )
    if claim.get("source") not in GATEWAY_COMPLIANCE_DENIAL_SOURCES:
        errors.append(f"{path}.source is not a recognized denying source")
    require_hex(
        claim,
        "catalog_digest_hex",
        HEX64_LEN,
        errors,
        path=f"{path}.catalog_digest_hex",
    )


def validate_routes(payload: dict[str, Any], errors: list[str], options: ValidationOptions) -> None:
    for index, record in require_object_array(payload, "routes", errors):
        require_bool_true(record, "passed", errors, path=f"routes[{index}].passed")
        require_2xx_status(
            record,
            "status_code",
            errors,
            path=f"routes[{index}].status_code",
        )
        require_hex(
            record,
            "body_blake3_hex",
            HEX64_LEN,
            errors,
            path=f"routes[{index}].body_blake3_hex",
        )
        require_bool_true(
            record,
            "authz_enforced",
            errors,
            path=f"routes[{index}].authz_enforced",
        )
        require_bool_true(
            record,
            "signature_verified",
            errors,
            path=f"routes[{index}].signature_verified",
        )
        require_maximum_int(
            record,
            "latency_ms",
            options.max_route_latency_ms,
            errors,
            path=f"routes[{index}].latency_ms",
        )


def validate_route_inventory(
    payload: dict[str, Any],
    required_routes: tuple[str, ...],
    errors: list[str],
) -> None:
    require_count_equal(payload, "route_count", "passed_route_count", errors)
    require_string_coverage(payload, "routes", "name", required_routes, errors)
    require_string_inventory_count_match(
        payload,
        "routes",
        "route_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    require_only_required_values(payload, "routes", "name", required_routes, errors)


def validate_fresh(payload: dict[str, Any], errors: list[str], options: ValidationOptions) -> None:
    require_recent_timestamp(
        payload,
        "generated_at_unix",
        errors,
        now_unix=options.now_unix,
        max_age_secs=options.max_canary_age_secs,
    )


def require_inventory_label(
    value: Any,
    *,
    path: str,
    pattern: re.Pattern[str],
    label_error: str,
    errors: list[str],
) -> str:
    """Require a reviewed production inventory label with the expected family."""

    if not isinstance(value, str):
        return ""
    if pattern.fullmatch(value) is None:
        errors.append(label_error)
        return value
    forbidden = forbidden_non_production_markers(value, FORBIDDEN_INVENTORY_LABEL_MARKERS)
    if forbidden:
        errors.append(f"{path} must not contain non-production markers {forbidden}")
    return value


def validate_appeal_intake(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    validate_route_inventory(payload, REQUIRED_INTAKE_ROUTES, errors)
    case_count = require_count_equal(payload, "case_count", "accepted_case_count", errors)
    require_string_inventory_count_match(
        payload,
        "cases",
        "case_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    accepted_case_count = 0
    for index, record in require_object_array(payload, "cases", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"cases[{index}].name",
            pattern=APPEAL_CASE_LABEL_PATTERN,
            label_error=APPEAL_CASE_LABEL_ERROR,
            errors=errors,
        )
        accepted = record.get("accepted")
        if not isinstance(accepted, bool):
            errors.append(f"cases[{index}].accepted must be a boolean")
        elif accepted:
            accepted_case_count += 1
    if isinstance(case_count, int) and case_count != accepted_case_count:
        errors.append("accepted_case_count must match accepted cases count")
    require_bool_true(payload, "appellant_auth_enforced", errors)
    require_bool_true(payload, "proof_token_verified", errors)
    require_bool_true(payload, "deposit_confirmation_bound", errors)
    require_bool_true(payload, "policy_reference_bound", errors)
    require_bool_true(payload, "duplicate_case_rejected", errors)
    require_bool_true(payload, "invalid_payload_rejected", errors)
    require_false(payload, "payloads_included", errors)
    require_false(payload, "response_bodies_included", errors)
    validate_routes(payload, errors, options)


def validate_sortition_roster(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "pop_snapshot_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "sortition_seed_hex", HEX64_LEN, errors)
    panel_size = require_minimum_int(
        payload,
        "panel_size",
        options.min_panel_size,
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "jurors",
        "panel_size",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    eligible_juror_count = 0
    for index, record in require_object_array(payload, "jurors", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"jurors[{index}].name",
            pattern=ROSTER_JUROR_LABEL_PATTERN,
            label_error=ROSTER_JUROR_LABEL_ERROR,
            errors=errors,
        )
        eligible = record.get("eligible")
        if not isinstance(eligible, bool):
            errors.append(f"jurors[{index}].eligible must be a boolean")
        elif eligible:
            eligible_juror_count += 1
    if panel_size and panel_size != eligible_juror_count:
        errors.append("panel_size must match eligible jurors count")
    quorum = require_positive_int(payload, "quorum", errors)
    if panel_size:
        require_maximum_value(
            quorum,
            "quorum",
            panel_size,
            errors,
            message="quorum must be <= panel_size",
        )
    require_bool_true(payload, "pop_snapshot_bound", errors)
    require_bool_true(payload, "juror_eligibility_verified", errors)
    require_bool_true(payload, "failover_plan_present", errors)
    require_bool_true(payload, "roster_privacy_preserved", errors)
    require_false(payload, "juror_private_data_included", errors)


def validate_evidence_viewer(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    require_exact_fields(
        payload,
        frozenset(EVIDENCE_REQUIRED_FIELDS["evidence_viewer"]),
        errors,
        path="evidence_viewer",
    )
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    session_count = require_count_equal(payload, "session_count", "attested_session_count", errors)
    require_string_inventory_count_match(
        payload,
        "sessions",
        "session_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    attested_session_count = 0
    logged_session_count = 0
    for index, record in require_object_array(payload, "sessions", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"sessions[{index}].name",
            pattern=VIEWER_SESSION_LABEL_PATTERN,
            label_error=VIEWER_SESSION_LABEL_ERROR,
            errors=errors,
        )
        attested = record.get("attested")
        if not isinstance(attested, bool):
            errors.append(f"sessions[{index}].attested must be a boolean")
        elif attested:
            attested_session_count += 1
        logged = record.get("logged")
        if not isinstance(logged, bool):
            errors.append(f"sessions[{index}].logged must be a boolean")
        elif logged:
            logged_session_count += 1
    require_bool_true(payload, "attested_viewer_enabled", errors)
    require_bool_true(payload, "role_scoped_manifest_verified", errors)
    require_bool_true(payload, "short_lived_urls_verified", errors)
    require_bool_true(payload, "session_key_workflow_verified", errors)
    require_bool_true(payload, "strict_csp_enforced", errors)
    require_bool_true(payload, "offline_mode_disabled", errors)
    require_bool_true(payload, "per_session_access_logged", errors)
    require_bool_true(payload, "append_only_log_verified", errors)
    require_bool_true(payload, "audit_log_tamper_rejected", errors)
    require_bool_true(payload, "anomaly_events_recorded", errors)
    require_bool_true(payload, "watermark_overlay_rendered", errors)
    require_bool_true(payload, "watermark_metadata_hashed", errors)
    require_bool_true(payload, "watermark_metadata_mismatch_rejected", errors)
    require_bool_true(payload, "audit_digest_exported", errors)
    require_bool_true(payload, "transparency_report_exported", errors)
    require_bool_true(payload, "daily_digest_published", errors)
    require_bool_true(payload, "payload_redaction_verified", errors)
    validate_gateway_compliance_denial_claim(payload, errors)
    require_bool_true(payload, "unauthorized_access_rejected", errors)
    require_bool_true(payload, "stale_url_rejected", errors)
    require_bool_true(payload, "session_replay_rejected", errors)
    require_bool_true(payload, "legal_hold_policy_bound", errors)
    require_maximum_int(
        payload,
        "max_url_ttl_secs",
        DEFAULT_MAX_VIEWER_URL_TTL_SECS,
        errors,
        minimum=1,
    )
    require_count_value_equal(
        payload,
        "logged_session_count",
        session_count,
        "session_count",
        errors,
    )
    if (
        isinstance(session_count, int)
        and session_count != attested_session_count
    ):
        errors.append("attested_session_count must match attested sessions count")
    if (
        isinstance(session_count, int)
        and session_count != logged_session_count
    ):
        errors.append("logged_session_count must match logged sessions count")
    require_string_coverage(payload, "roles_tested", "", REQUIRED_VIEWER_ROLES, errors)
    require_minimum_int(payload, "role_count", len(REQUIRED_VIEWER_ROLES), errors)
    require_string_inventory_count_match(
        payload,
        "roles_tested",
        "role_count",
        errors,
    )
    require_only_required_values(payload, "roles_tested", "", REQUIRED_VIEWER_ROLES, errors)
    require_string_coverage(
        payload,
        "viewer_security_controls",
        "",
        REQUIRED_VIEWER_SECURITY_CONTROLS,
        errors,
    )
    require_minimum_int(
        payload,
        "security_control_count",
        len(REQUIRED_VIEWER_SECURITY_CONTROLS),
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "viewer_security_controls",
        "security_control_count",
        errors,
    )
    require_only_required_values(
        payload,
        "viewer_security_controls",
        "",
        REQUIRED_VIEWER_SECURITY_CONTROLS,
        errors,
    )
    require_string_coverage(
        payload,
        "access_event_kinds",
        "",
        REQUIRED_VIEWER_EVENT_KINDS,
        errors,
    )
    require_minimum_int(
        payload,
        "access_event_kind_count",
        len(REQUIRED_VIEWER_EVENT_KINDS),
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "access_event_kinds",
        "access_event_kind_count",
        errors,
    )
    require_only_required_values(
        payload,
        "access_event_kinds",
        "",
        REQUIRED_VIEWER_EVENT_KINDS,
        errors,
    )
    require_string_coverage(
        payload,
        "export_targets",
        "",
        REQUIRED_VIEWER_EXPORT_TARGETS,
        errors,
    )
    require_minimum_int(
        payload,
        "export_target_count",
        len(REQUIRED_VIEWER_EXPORT_TARGETS),
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "export_targets",
        "export_target_count",
        errors,
    )
    require_only_required_values(
        payload,
        "export_targets",
        "",
        REQUIRED_VIEWER_EXPORT_TARGETS,
        errors,
    )
    require_hex(payload, "session_manifest_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "watermark_metadata_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "access_log_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "legal_hold_receipt_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "transparency_report_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "audit_digest_hex", HEX64_LEN, errors)
    require_false(payload, "raw_evidence_included", errors)
    require_false(payload, "session_tokens_included", errors)
    require_false(payload, "signed_urls_included", errors)
    require_false(payload, "watermark_secrets_included", errors)
    require_false(payload, "response_bodies_included", errors)


def validate_operator_workflow(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    validate_route_inventory(payload, REQUIRED_OPERATOR_ROUTES, errors)
    require_bool_true(payload, "operator_role_enforced", errors)
    require_bool_true(payload, "bridge_plan_generated", errors)
    require_bool_true(payload, "juror_plan_generated", errors)
    require_bool_true(payload, "mutation_forwarding_signed", errors)
    require_bool_true(payload, "payload_bytes_rejected", errors)
    require_false(payload, "response_bodies_included", errors)
    validate_routes(payload, errors, options)


def validate_juror_notifications(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    notification_count = require_count_equal(
        payload,
        "notification_count",
        "delivered_notification_count",
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "notifications",
        "notification_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    delivered_notification_count = 0
    for index, record in require_object_array(payload, "notifications", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"notifications[{index}].name",
            pattern=NOTIFICATION_LABEL_PATTERN,
            label_error=NOTIFICATION_LABEL_ERROR,
            errors=errors,
        )
        delivered = record.get("delivered")
        if not isinstance(delivered, bool):
            errors.append(f"notifications[{index}].delivered must be a boolean")
        elif delivered:
            delivered_notification_count += 1
    juror_count = require_positive_int(payload, "juror_count", errors)
    require_string_inventory_count_match(
        payload,
        "jurors",
        "juror_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "jurors", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"jurors[{index}].name",
            pattern=JUROR_LABEL_PATTERN,
            label_error=JUROR_LABEL_ERROR,
            errors=errors,
        )
    if (
        isinstance(notification_count, int)
        and notification_count != delivered_notification_count
    ):
        errors.append(
            "delivered_notification_count must match delivered notifications count"
        )
    if (
        isinstance(juror_count, int)
        and isinstance(notification_count, int)
        and juror_count > notification_count
    ):
        errors.append("juror_count must be <= notification_count")
    require_bool_true(payload, "dedup_keys_verified", errors)
    require_bool_true(payload, "transport_canary_passed", errors)
    require_bool_true(payload, "retry_policy_verified", errors)
    require_bool_true(payload, "private_payloads_rejected", errors)
    require_false(payload, "message_bodies_included", errors)
    require_false(payload, "response_bodies_included", errors)


def validate_commit_reveal(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    validate_route_inventory(payload, REQUIRED_BALLOT_ROUTES, errors)
    panel_size = require_minimum_int(
        payload,
        "panel_size",
        options.min_panel_size,
        errors,
    )
    commit_count = require_positive_int(payload, "commit_count", errors)
    reveal_count = require_positive_int(payload, "reveal_count", errors)
    require_string_inventory_count_match(
        payload,
        "commits",
        "commit_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "commits", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"commits[{index}].name",
            pattern=COMMIT_LABEL_PATTERN,
            label_error=COMMIT_LABEL_ERROR,
            errors=errors,
        )
    require_string_inventory_count_match(
        payload,
        "reveals",
        "reveal_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "reveals", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"reveals[{index}].name",
            pattern=REVEAL_LABEL_PATTERN,
            label_error=REVEAL_LABEL_ERROR,
            errors=errors,
        )
    if commit_count > 0 and reveal_count > 0 and reveal_count > commit_count:
        errors.append("reveal_count must be <= commit_count")
    require_bool_true(payload, "commit_auth_bound_to_juror", errors)
    require_bool_true(payload, "reveal_auth_bound_to_juror", errors)
    require_bool_true(payload, "quorum_satisfied", errors)
    require_bool_true(payload, "challenge_buffer_enforced", errors)
    require_bool_true(payload, "contested_tie_detected", errors)
    require_bool_true(payload, "commit_digest_recomputed", errors)
    require_bool_true(payload, "duplicate_commit_rejected", errors)
    require_bool_true(payload, "mismatched_reveal_rejected", errors)
    require_bool_true(payload, "late_commit_rejected", errors)
    require_bool_true(payload, "late_reveal_rejected", errors)
    require_bool_true(payload, "missed_quorum_detected", errors)
    require_bool_true(payload, "no_show_failover_exercised", errors)
    require_bool_true(payload, "juror_penalty_plan_emitted", errors)
    require_bool_true(payload, "tally_deterministic_replay_verified", errors)
    require_bool_true(payload, "governance_event_digest_bound", errors)
    require_bool_true(payload, "executor_canary_passed", errors)
    require_maximum_int(
        payload,
        "max_event_lag_seconds",
        options.max_event_lag_secs,
        errors,
    )
    require_string_coverage(
        payload,
        "scenarios_exercised",
        "",
        REQUIRED_COMMIT_REVEAL_SCENARIOS,
        errors,
    )
    require_minimum_int(
        payload,
        "scenario_count",
        len(REQUIRED_COMMIT_REVEAL_SCENARIOS),
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "scenarios_exercised",
        "scenario_count",
        errors,
    )
    require_only_required_values(
        payload,
        "scenarios_exercised",
        "",
        REQUIRED_COMMIT_REVEAL_SCENARIOS,
        errors,
    )
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_false(payload, "commit_payloads_included", errors)
    require_false(payload, "reveal_payloads_included", errors)
    validate_routes(payload, errors, options)


def validate_decision_publication(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    validate_route_inventory(payload, REQUIRED_DECISION_ROUTES, errors)
    require_string_coverage(payload, "outcomes", "", REQUIRED_OUTCOMES, errors)
    require_minimum_int(payload, "outcome_count", len(REQUIRED_OUTCOMES), errors)
    require_string_inventory_count_match(payload, "outcomes", "outcome_count", errors)
    require_only_required_values(payload, "outcomes", "", REQUIRED_OUTCOMES, errors)
    require_bool_true(payload, "decision_signature_verified", errors)
    require_bool_true(payload, "governance_dag_event_published", errors)
    require_bool_true(payload, "public_decision_trail_published", errors)
    require_bool_true(payload, "challenge_dag_bound", errors)
    require_false(payload, "raw_decision_included", errors)
    validate_routes(payload, errors, options)


def validate_settlement_integration(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_positive_int(payload, "settlement_count", errors)
    require_string_inventory_count_match(
        payload,
        "settlements",
        "settlement_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "settlements", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"settlements[{index}].name",
            pattern=SETTLEMENT_LABEL_PATTERN,
            label_error=SETTLEMENT_LABEL_ERROR,
            errors=errors,
        )
    require_bool_true(payload, "appeal_finance_report_published", errors)
    require_bool_true(payload, "settlement_receipt_published", errors)
    require_bool_true(payload, "treasury_reconciliation_passed", errors)
    require_bool_true(payload, "no_show_penalties_applied", errors)
    require_bool_true(payload, "reputation_penalty_handoff_present", errors)
    require_false(payload, "signed_transaction_included", errors)
    require_false(payload, "raw_ledger_included", errors)


def validate_transparency_reputation(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_string_coverage(
        payload,
        "publication_targets",
        "",
        REQUIRED_PUBLICATION_TARGETS,
        errors,
    )
    require_minimum_int(
        payload,
        "publication_target_count",
        len(REQUIRED_PUBLICATION_TARGETS),
        errors,
    )
    require_string_inventory_count_match(
        payload,
        "publication_targets",
        "publication_target_count",
        errors,
    )
    require_only_required_values(
        payload,
        "publication_targets",
        "",
        REQUIRED_PUBLICATION_TARGETS,
        errors,
    )
    require_bool_true(payload, "moderation_cache_updated", errors)
    require_bool_true(payload, "transparency_source_entry_published", errors)
    require_bool_true(payload, "privacy_aggregate_updated", errors)
    require_bool_true(payload, "reputation_delta_applied", errors)
    require_bool_true(payload, "gateway_compliance_cache_updated", errors)
    require_false(payload, "payloads_included", errors)


def validate_e2e_panel(
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    validate_fresh(payload, errors, options)
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_policy_digest(payload, errors)
    require_minimum_int(payload, "peer_count", options.min_peers, errors)
    require_string_inventory_count_match(
        payload,
        "peers",
        "peer_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "peers", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"peers[{index}].name",
            pattern=E2E_PEER_LABEL_PATTERN,
            label_error=E2E_PEER_LABEL_ERROR,
            errors=errors,
        )
    require_minimum_int(payload, "validator_count", options.min_peers, errors)
    require_string_inventory_count_match(
        payload,
        "validators",
        "validator_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    for index, record in require_object_array(payload, "validators", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"validators[{index}].name",
            pattern=E2E_VALIDATOR_LABEL_PATTERN,
            label_error=E2E_VALIDATOR_LABEL_ERROR,
            errors=errors,
        )
    case_count = require_positive_int(payload, "case_count", errors)
    require_string_inventory_count_match(
        payload,
        "cases",
        "case_count",
        errors,
        field="name",
        allow_scalar_items=False,
    )
    passed_case_count = 0
    for index, record in require_object_array(payload, "cases", errors):
        name = require_string(record, "name", errors)
        require_inventory_label(
            name,
            path=f"cases[{index}].name",
            pattern=E2E_CASE_LABEL_PATTERN,
            label_error=E2E_CASE_LABEL_ERROR,
            errors=errors,
        )
        passed = record.get("passed")
        if not isinstance(passed, bool):
            errors.append(f"cases[{index}].passed must be a boolean")
        elif passed:
            passed_case_count += 1
    if case_count > 0 and case_count != passed_case_count:
        errors.append("case_count must match passed cases count")
    require_bool_true(payload, "appeal_submission_verified", errors)
    require_bool_true(payload, "juror_selection_verified", errors)
    require_bool_true(payload, "evidence_access_verified", errors)
    require_bool_true(payload, "commit_reveal_verified", errors)
    require_bool_true(payload, "decision_publication_verified", errors)
    require_bool_true(payload, "settlement_verified", errors)
    require_bool_true(payload, "all_peers_reconciled", errors)
    require_zero_count(payload, "unexpected_failure_count", errors)
    require_false(payload, "raw_evidence_included", errors)


def validate_metrics_alerts(payload: dict[str, Any], errors: list[str]) -> None:
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_bool_true(payload, "metrics_scrape_success", errors)
    require_bool_true(payload, "dashboard_provisioned", errors)
    require_bool_true(payload, "alert_rules_installed", errors)
    require_false(payload, "critical_alerts_firing", errors)
    require_string_coverage(payload, "metrics", "", REQUIRED_METRICS, errors)
    require_positive_int(payload, "metric_count", errors)
    require_string_inventory_count_match(payload, "metrics", "metric_count", errors)
    require_only_required_values(payload, "metrics", "", REQUIRED_METRICS, errors)
    require_false(payload, "response_bodies_included", errors)


def validate_governance_approval(payload: dict[str, Any], errors: list[str]) -> None:
    require_hex(payload, "case_digest_hex", HEX64_LEN, errors)
    require_hex(payload, "roster_hash_hex", HEX64_LEN, errors)
    require_hex(payload, "tally_digest_hex", HEX64_LEN, errors)
    require_config_backed_governance_approval(payload, errors)
    require_bool_true(payload, "appeal_intake_policy_present", errors)
    require_bool_true(payload, "sortition_policy_present", errors)
    require_bool_true(payload, "evidence_access_policy_present", errors)
    require_bool_true(payload, "commit_reveal_policy_present", errors)
    require_bool_true(payload, "settlement_policy_present", errors)
    require_bool_true(payload, "public_decision_policy_present", errors)
    require_bool_true(payload, "e2e_panel_evidence_accepted", errors)
    require_policy_digest(payload, errors)


def validate_kind_specific(
    kind: EvidenceKind,
    payload: dict[str, Any],
    errors: list[str],
    options: ValidationOptions,
) -> None:
    require_passed_status(payload, errors)

    if kind.name == "appeal_intake":
        validate_appeal_intake(payload, errors, options)
    elif kind.name == "sortition_roster":
        validate_sortition_roster(payload, errors, options)
    elif kind.name == "evidence_viewer":
        validate_evidence_viewer(payload, errors, options)
    elif kind.name == "operator_workflow":
        validate_operator_workflow(payload, errors, options)
    elif kind.name == "juror_notifications":
        validate_juror_notifications(payload, errors, options)
    elif kind.name == "commit_reveal":
        validate_commit_reveal(payload, errors, options)
    elif kind.name == "decision_publication":
        validate_decision_publication(payload, errors, options)
    elif kind.name == "settlement_integration":
        validate_settlement_integration(payload, errors, options)
    elif kind.name == "transparency_reputation":
        validate_transparency_reputation(payload, errors, options)
    elif kind.name == "e2e_panel":
        validate_e2e_panel(payload, errors, options)
    elif kind.name == "metrics_alerts":
        validate_metrics_alerts(payload, errors)
    elif kind.name == "governance_approval":
        validate_governance_approval(payload, errors)


def validate_evidence_payload(
    payload: dict[str, Any],
    options: ValidationOptions,
) -> tuple[str | None, list[str]]:
    return validate_standard_evidence_payload(
        payload,
        SCHEMA_TO_KIND,
        "SoraFS SFM-4b rollout artifact",
        SENSITIVE_KEYS,
        "rollout evidence",
        lambda kind, checked_payload, errors: validate_kind_specific(
            kind, checked_payload, errors, options
        ),
        require_reviewed_deployment_context=True,
    )


def require_single_active_digest(
    digests: set[str],
    errors: list[str],
    *,
    label: str,
) -> set[str]:
    """Return one active rollout digest or fail closed on mixed anchors."""

    if len(digests) <= 1:
        return digests
    errors.append(f"{label} must contain exactly one active digest")
    return set()


def require_single_active_binding(
    bindings: set[Any],
    errors: list[str],
    *,
    label: str,
) -> set[Any]:
    """Return one active rollout binding or fail closed on mixed anchors."""

    if len(bindings) <= 1:
        return bindings
    errors.append(f"{label} must contain exactly one active binding")
    return set()


def build_summary(
    evidence_dirs: list[Path],
    evidence_files: list[Path],
    required_kinds: tuple[str, ...],
    options: ValidationOptions,
    summary_out: Path | None,
) -> tuple[dict[str, Any], list[str]]:
    errors: list[str] = []
    artifacts_by_kind = init_evidence_artifact_buckets(DEFAULT_REQUIRED_KINDS)
    valid_case_digests: set[str] = set()
    case_bound_artifacts: list[tuple[str, dict[str, Any]]] = []
    valid_roster_bindings: set[tuple[str, str]] = set()
    roster_candidate_artifacts: list[dict[str, Any]] = []
    roster_bound_artifacts: list[tuple[str, dict[str, Any]]] = []
    valid_tally_bindings: set[tuple[str, str, str]] = set()
    tally_candidate_artifacts: list[dict[str, Any]] = []
    tally_bound_artifacts: list[tuple[str, dict[str, Any]]] = []
    valid_policy_digests: set[str] = set()
    policy_bound_artifacts: list[tuple[str, dict[str, Any]]] = []
    e2e_candidate_artifacts: list[dict[str, Any]] = []
    evidence_viewer_candidate_artifacts: list[dict[str, Any]] = []
    deployment_context: dict[str, str] = {}
    metric_counts: set[int] = set()
    metric_names: set[str] = set()
    files = discover_evidence_files(
        evidence_dirs,
        evidence_files,
        errors,
        reserved_output_paths=() if summary_out is None else (summary_out,),
    )
    explicit = evidence_path_identities(evidence_files, errors)

    for path in files:
        loaded = load_evidence_json_with_sha256_or_record_error(
            path, MAX_EVIDENCE_BYTES, errors
        )
        if loaded is None:
            continue
        payload, digest = loaded
        kind_name, validation_errors = validate_evidence_payload(payload, options)
        if kind_name is None:
            record_explicit_evidence_validation_errors(
                path, explicit, validation_errors, errors
            )
            continue
        artifact = build_evidence_artifact(
            archive_artifact_path_label(path, evidence_dirs),
            digest,
            evidence_fingerprint_source(kind_name, payload),
            validation_errors,
            FINGERPRINT_FIELDS,
        )
        if evidence_artifact_is_valid(artifact):
            fingerprint = evidence_artifact_fingerprint(artifact)
            record_consistent_evidence_value(
                deployment_context,
                "deployment_id",
                fingerprint.get("deployment_id"),
                kind_name,
                errors,
            )
            record_consistent_evidence_value(
                deployment_context,
                "environment",
                fingerprint.get("environment"),
                kind_name,
                errors,
            )
            case_digest = fingerprint.get("case_digest_hex")
            roster_hash = fingerprint.get("roster_hash_hex")
            tally_digest = fingerprint.get("tally_digest_hex")
            if kind_name == "appeal_intake" and isinstance(case_digest, str):
                valid_case_digests.add(case_digest)
            elif kind_name in CASE_BOUND_KINDS:
                case_bound_artifacts.append((kind_name, artifact))
            if kind_name == "metrics_alerts":
                record_observed_evidence_value(metric_counts, payload.get("metric_count"))
                metric_names.update(hashable_evidence_values(payload.get("metrics")))
            if (
                kind_name == "sortition_roster"
                and isinstance(case_digest, str)
                and isinstance(roster_hash, str)
            ):
                roster_candidate_artifacts.append(artifact)
            elif kind_name in ROSTER_BOUND_KINDS:
                roster_bound_artifacts.append((kind_name, artifact))
            if (
                kind_name == "commit_reveal"
                and isinstance(case_digest, str)
                and isinstance(roster_hash, str)
                and isinstance(tally_digest, str)
            ):
                tally_candidate_artifacts.append(artifact)
            elif kind_name in TALLY_BOUND_KINDS:
                tally_bound_artifacts.append((kind_name, artifact))
            if kind_name == "e2e_panel":
                e2e_candidate_artifacts.append(artifact)
            elif kind_name == "evidence_viewer":
                evidence_viewer_candidate_artifacts.append(artifact)
            elif kind_name in POLICY_BOUND_KINDS:
                policy_bound_artifacts.append((kind_name, artifact))
        record_evidence_artifact(artifacts_by_kind, kind_name, artifact, errors)
        record_evidence_validation_errors(path, validation_errors, errors)

    valid_case_digests = require_single_active_digest(
        valid_case_digests,
        errors,
        label="valid_case_digests",
    )
    validate_bound_evidence_digest_references(
        required_kinds=required_kinds,
        missing_anchor_required_kinds=tuple(KIND_BY_NAME),
        bound_artifacts=case_bound_artifacts,
        valid_anchor_digests=valid_case_digests,
        digest_field="case_digest_hex",
        errors=errors,
        binding_error_template=(
            "{kind_name} case_digest_hex must match a valid "
            "appeal_intake case_digest_hex"
        ),
        missing_anchor_error_template=(
            "{kind_name} case_digest_hex must match a valid "
            "appeal_intake case_digest_hex"
        ),
    )

    for artifact in roster_candidate_artifacts:
        if evidence_artifact_is_valid(artifact):
            fingerprint = evidence_artifact_fingerprint(artifact)
            case_digest = fingerprint.get("case_digest_hex")
            roster_hash = fingerprint.get("roster_hash_hex")
            if isinstance(case_digest, str) and isinstance(roster_hash, str):
                valid_roster_bindings.add((case_digest, roster_hash))

    valid_roster_bindings = require_single_active_binding(
        valid_roster_bindings,
        errors,
        label="valid_roster_bindings",
    )
    validate_bound_evidence_tuple_references(
        required_kinds=required_kinds,
        missing_anchor_required_kinds=tuple(KIND_BY_NAME),
        bound_artifacts=roster_bound_artifacts,
        valid_anchor_bindings=valid_roster_bindings,
        binding_fields=("case_digest_hex", "roster_hash_hex"),
        errors=errors,
        binding_error_template=(
            "{kind_name} case_digest_hex and roster_hash_hex "
            "must match a valid case-bound sortition_roster artifact"
        ),
        missing_anchor_error_template=(
            "{kind_name} case_digest_hex and roster_hash_hex "
            "must match a valid case-bound sortition_roster artifact"
        ),
    )

    for artifact in tally_candidate_artifacts:
        if evidence_artifact_is_valid(artifact):
            fingerprint = evidence_artifact_fingerprint(artifact)
            case_digest = fingerprint.get("case_digest_hex")
            roster_hash = fingerprint.get("roster_hash_hex")
            tally_digest = fingerprint.get("tally_digest_hex")
            if (
                isinstance(case_digest, str)
                and isinstance(roster_hash, str)
                and isinstance(tally_digest, str)
            ):
                valid_tally_bindings.add(
                    (case_digest, roster_hash, tally_digest)
                )

    valid_tally_bindings = require_single_active_binding(
        valid_tally_bindings,
        errors,
        label="valid_tally_bindings",
    )
    validate_bound_evidence_tuple_references(
        required_kinds=required_kinds,
        missing_anchor_required_kinds=tuple(KIND_BY_NAME),
        bound_artifacts=tally_bound_artifacts,
        valid_anchor_bindings=valid_tally_bindings,
        binding_fields=("case_digest_hex", "roster_hash_hex", "tally_digest_hex"),
        errors=errors,
        binding_error_template=(
            "{kind_name} case_digest_hex, roster_hash_hex, and "
            "tally_digest_hex must match a valid roster-bound commit_reveal artifact"
        ),
        missing_anchor_error_template=(
            "{kind_name} case_digest_hex, roster_hash_hex, and "
            "tally_digest_hex must match a valid roster-bound commit_reveal artifact"
        ),
    )

    for artifact in e2e_candidate_artifacts:
        if evidence_artifact_is_valid(artifact):
            policy_digest = evidence_artifact_fingerprint(artifact).get(
                "policy_digest_hex"
            )
            if isinstance(policy_digest, str):
                valid_policy_digests.add(policy_digest)

    valid_policy_digests = require_single_active_digest(
        valid_policy_digests,
        errors,
        label="valid_policy_digests",
    )
    validate_bound_evidence_digest_references(
        required_kinds=required_kinds,
        missing_anchor_required_kinds=("e2e_panel",) + POLICY_BOUND_KINDS,
        bound_artifacts=policy_bound_artifacts,
        valid_anchor_digests=valid_policy_digests,
        digest_field="policy_digest_hex",
        errors=errors,
        binding_error_template=(
            "{kind_name} policy_digest_hex must match a valid "
            "e2e_panel policy_digest_hex"
        ),
        missing_anchor_error_template=(
            "{kind_name} policy_digest_hex must match a valid "
            "e2e_panel policy_digest_hex"
        ),
    )

    valid_e2e_runs = [
        {
            field: fingerprint[field]
            for field in E2E_RUN_DETAIL_FIELDS
            if field in fingerprint
        }
        for artifact in e2e_candidate_artifacts
        for fingerprint in [evidence_artifact_fingerprint(artifact)]
        if evidence_artifact_is_valid(artifact)
    ]
    valid_evidence_viewer_digest_sets = [
        {
            field: fingerprint[field]
            for field in EVIDENCE_VIEWER_DIGEST_SET_FIELDS
            if field in fingerprint
        }
        for artifact in evidence_viewer_candidate_artifacts
        for fingerprint in [evidence_artifact_fingerprint(artifact)]
        if evidence_artifact_is_valid(artifact)
    ]

    required = build_required_evidence_summary(
        required_kinds,
        artifacts_by_kind,
        evidence_schema_by_kind(KIND_BY_NAME),
        errors,
        evidence_label="rollout",
    )

    summary = {
        "schema": SUMMARY_SCHEMA,
        "status": evidence_gate_status(errors),
        "required_kinds": required_evidence_kind_names(required_kinds),
        "thresholds": {
            "max_canary_age_secs": options.max_canary_age_secs,
            "max_event_lag_secs": options.max_event_lag_secs,
            "max_route_latency_ms": options.max_route_latency_ms,
            "min_panel_size": options.min_panel_size,
            "min_peers": options.min_peers,
        },
        "evidence_file_count": count_evidence_files(files),
        "recognized_artifact_count": count_evidence_artifacts(artifacts_by_kind),
        "recognized_artifacts": recognized_evidence_artifacts(artifacts_by_kind),
        "deployment_context": deployment_context_summary(deployment_context),
        "valid_case_digests": sorted(valid_case_digests),
        "valid_roster_bindings": [
            {
                "case_digest_hex": case_digest,
                "roster_hash_hex": roster_hash,
            }
            for case_digest, roster_hash in sorted(valid_roster_bindings)
        ],
        "valid_tally_bindings": [
            {
                "case_digest_hex": case_digest,
                "roster_hash_hex": roster_hash,
                "tally_digest_hex": tally_digest,
            }
            for case_digest, roster_hash, tally_digest in sorted(valid_tally_bindings)
        ],
        "valid_policy_digests": sorted(valid_policy_digests),
        "valid_e2e_runs": valid_e2e_runs,
        "valid_evidence_viewer_digest_sets": valid_evidence_viewer_digest_sets,
        "metrics": sorted(metric_names),
        "metric_count_values": sorted(metric_counts),
        "required": required,
        "errors": errors,
    }
    return summary, errors


def main(argv: list[str] | None = None) -> int:
    parser = EvidenceArgumentParser(
        description="Validate SoraFS SFM-4b moderation panel rollout evidence artifacts."
    )
    add_topology_qualification_argument(parser)
    parser.add_argument(
        "--evidence-dir",
        action="append",
        type=Path,
        default=[],
        help="Directory containing rollout evidence JSON artifacts.",
    )
    parser.add_argument(
        "--evidence",
        action="append",
        type=Path,
        default=[],
        help="Explicit rollout evidence JSON artifact.",
    )
    parser.add_argument(
        "--require-kind",
        action="append",
        default=[],
        help="Required evidence kind, or comma-separated kinds. Defaults to all SFM-4b kinds.",
    )
    parser.add_argument("--summary-out", type=Path, help="Optional summary JSON output path.")
    parser.add_argument(
        "--now-unix",
        type=positive_int_arg,
        required=True,
        help="Required reviewed validator clock used for age checks.",
    )
    parser.add_argument(
        "--max-canary-age-secs",
        type=non_negative_int_arg,
        default=DEFAULT_MAX_CANARY_AGE_SECS,
    )
    parser.add_argument(
        "--max-event-lag-secs",
        type=non_negative_int_arg,
        default=DEFAULT_MAX_EVENT_LAG_SECS,
    )
    parser.add_argument(
        "--max-route-latency-ms",
        type=positive_int_arg,
        default=DEFAULT_MAX_ROUTE_LATENCY_MS,
    )
    parser.add_argument("--min-panel-size", type=positive_int_arg, default=DEFAULT_MIN_PANEL_SIZE)
    parser.add_argument("--min-peers", type=positive_int_arg, default=DEFAULT_MIN_PEERS)
    raw_args = sys.argv[1:] if argv is None else argv
    try:
        expanded_args = expand_response_args(raw_args, parser)
    except ValueError as error:
        emit_checker_exception(error)
        return 2
    try:
        args = parser.parse_args(expanded_args)
    except SystemExit as error:
        return error.code if isinstance(error.code, int) else 1

    try:
        required_kinds = parse_required_evidence_kinds(
            args.require_kind,
            allowed_kinds=KIND_BY_NAME,
            default_required=DEFAULT_REQUIRED_KINDS,
        )
    except ValueError as error:
        emit_checker_exception(error)
        return 2

    options = ValidationOptions(
        now_unix=args.now_unix,
        max_canary_age_secs=args.max_canary_age_secs,
        max_event_lag_secs=args.max_event_lag_secs,
        max_route_latency_ms=args.max_route_latency_ms,
        min_panel_size=args.min_panel_size,
        min_peers=args.min_peers,
    )
    preflight_errors = validate_checker_preflight(args)
    if preflight_errors:
        emit_checker_error_lines(preflight_errors)
        return 2

    summary, errors = build_summary(
        args.evidence_dir, args.evidence, required_kinds, options, args.summary_out
    )
    errors.extend(
        bind_lane_summary_to_topology(
            summary, args.topology_qualification_summary
        )
    )
    summary["status"] = evidence_gate_status(errors)
    rendered_summary, summary_errors = render_and_write_checker_summary(
        args.summary_out, summary
    )
    if summary_errors:
        emit_checker_error_lines(summary_errors)
        return 2

    if errors:
        emit_checker_error_block(
            "ERROR: SoraFS moderation panel rollout evidence is incomplete:",
            errors,
        )
        return 1

    emit_checker_notice(
        "SoraFS moderation panel rollout evidence is ready: "
        f"{summary['recognized_artifact_count']} recognized artifact(s) cover "
        f"{len(required_kinds)} required kind(s), including "
        f"{len(summary['valid_e2e_runs'])} end-to-end panel run(s).",
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
