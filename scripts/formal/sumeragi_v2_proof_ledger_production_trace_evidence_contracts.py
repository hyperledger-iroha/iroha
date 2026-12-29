# Executed lexically in check_sumeragi_v2_proof_ledger.py; do not import directly.

def _production_trace_ordered_token_sequence_error(
    source_tokens: Sequence[str], required_tokens: Sequence[str]
) -> str | None:
    """Return a fail-closed error unless each token sequence occurs once in order."""

    cursor = -1
    for required in required_tokens:
        needle = rust_code_tokens(required)
        positions = [
            index
            for index in range(len(source_tokens) - len(needle) + 1)
            if tuple(source_tokens[index : index + len(needle)]) == tuple(needle)
        ]
        if len(positions) != 1:
            return (
                f"ordered code token {required!r} must occur exactly once, "
                f"found {len(positions)}"
            )
        if positions[0] <= cursor:
            return f"ordered code token {required!r} moved before its predecessor"
        cursor = positions[0]
    return None


def _production_trace_extraction_action_partition_errors() -> list[str]:
    """Require concrete bindings plus explicit debt to cover the whole model."""

    required = PRODUCTION_TRACE_EXTRACTION_REQUIRED_MODEL_ACTIONS
    open_actions = PRODUCTION_TRACE_EXTRACTION_OPEN_MODEL_ACTIONS
    bound_actions = tuple(
        action
        for binding in PRODUCTION_TRACE_EXTRACTION_BINDINGS
        for action in binding["model_actions"]
    )
    required_set = set(required)
    open_set = set(open_actions)
    bound_set = set(bound_actions)
    errors: list[str] = []
    if len(required_set) != len(required):
        errors.append(
            "production trace-extraction required model-action inventory "
            "contains duplicates"
        )
    if len(open_set) != len(open_actions):
        errors.append(
            "production trace-extraction open model-action inventory contains "
            "duplicates"
        )
    overlap = [
        action
        for action in required
        if action in open_set and action in bound_set
    ]
    missing = [action for action in required if action not in open_set | bound_set]
    unexpected = sorted((open_set | bound_set) - required_set)
    if overlap or missing or unexpected:
        errors.append(
            "production trace-extraction bindings and explicit open actions do "
            "not partition the exact model-action inventory: "
            f"overlap={overlap!r}, missing={missing!r}, unexpected={unexpected!r}"
        )
    return errors


def _production_trace_extraction_ledger_dependency_snapshot(
    ledger: dict[str, Any],
) -> list[dict[str, str]]:
    """Return the exact proved/trusted ledger slice used by this theorem."""

    obligations = ledger.get("obligations")
    if not isinstance(obligations, list):
        raise ValueError(
            "production trace-extraction evidence requires a proof obligation array"
        )
    by_id: dict[str, dict[str, Any]] = {}
    for obligation in obligations:
        if not isinstance(obligation, dict):
            continue
        obligation_id = obligation.get("id")
        if not _nonempty_string(obligation_id):
            continue
        if obligation_id in by_id:
            raise ValueError(
                "production trace-extraction ledger dependency inventory contains "
                f"duplicate obligation {obligation_id}"
            )
        by_id[obligation_id] = obligation

    snapshot: list[dict[str, str]] = []
    for obligation_id, expected_status in (
        PRODUCTION_TRACE_EXTRACTION_LEDGER_DEPENDENCIES
    ):
        obligation = by_id.get(obligation_id)
        if obligation is None:
            raise ValueError(
                "production trace-extraction ledger dependency is missing: "
                f"{obligation_id}"
            )
        observed_status = obligation.get("status")
        if observed_status != expected_status:
            raise ValueError(
                "production trace-extraction ledger dependency status drifted: "
                f"{obligation_id} expected {expected_status}, found "
                f"{observed_status!r}"
            )
        snapshot.append({"id": obligation_id, "status": expected_status})
    return snapshot


def build_production_trace_extraction_evidence(
    ledger: dict[str, Any],
    *,
    tlaps_evidence: dict[str, Any],
    verus_evidence: dict[str, Any],
    cross_tool_evidence: dict[str, Any] | None,
    artifacts: ProductionTraceExtractionArtifactPaths,
    root_dir: Path = ROOT_DIR,
    formal_dir: Path = FORMAL_DIR,
) -> dict[str, Any]:
    """Build the exact source- and backend-bound production theorem certificate."""

    ledger_dependencies = _production_trace_extraction_ledger_dependency_snapshot(
        ledger
    )
    partition_errors = _production_trace_extraction_action_partition_errors()
    if partition_errors:
        raise ValueError("\n".join(partition_errors))
    if PRODUCTION_TRACE_EXTRACTION_OPEN_MODEL_ACTIONS:
        raise ValueError(
            "production trace-extraction evidence cannot be certified while "
            "model actions remain unextracted: "
            + ", ".join(PRODUCTION_TRACE_EXTRACTION_OPEN_MODEL_ACTIONS)
        )
    if not all(
        isinstance(value, dict) for value in (tlaps_evidence, verus_evidence)
    ):
        raise ValueError(
            "production trace-extraction evidence requires TLAPS and Verus "
            "evidence objects"
        )
    formal_manifest = tlaps_evidence.get("source_manifest")
    if not isinstance(formal_manifest, dict) or not _nonempty_string(
        formal_manifest.get("sha256")
    ):
        raise ValueError("TLAPS evidence lacks its formal source manifest")
    workspace_manifest = verus_evidence.get("source_manifest_sha256")
    if not _nonempty_string(workspace_manifest):
        raise ValueError("Verus evidence lacks its workspace source manifest")
    tlaps_ledger_sha256 = tlaps_evidence.get("ledger_sha256")
    if not _nonempty_string(tlaps_ledger_sha256):
        raise ValueError("TLAPS evidence lacks its exact proof-ledger digest")
    component_evidence = {
        "tlaps_sha256": _canonical_json_sha256(tlaps_evidence),
        "verus_sha256": _canonical_json_sha256(verus_evidence),
    }
    if cross_tool_evidence is not None:
        if not isinstance(cross_tool_evidence, dict):
            raise ValueError("cross-tool evidence must be an object when supplied")
        source_manifests = cross_tool_evidence.get("source_manifests")
        if source_manifests != {
            "formal_sha256": formal_manifest["sha256"],
            "workspace_sha256": workspace_manifest,
        }:
            raise ValueError(
                "cross-tool evidence does not link the exact formal and workspace "
                "manifests"
            )
        if cross_tool_evidence.get("ledger_sha256") != tlaps_ledger_sha256:
            raise ValueError(
                "cross-tool evidence does not link the exact proof ledger"
            )
        if cross_tool_evidence.get("component_evidence") != component_evidence:
            raise ValueError(
                "cross-tool evidence does not link the exact backend evidence"
            )

    source_snapshot = _production_trace_extraction_source_snapshot(
        root_dir=root_dir, formal_dir=formal_dir
    )
    artifact_entries = [
        _production_trace_artifact_entry("proof_ledger", artifacts.ledger),
        _production_trace_artifact_entry("tlaps_evidence", artifacts.evidence),
        _production_trace_artifact_entry("verus_evidence", artifacts.verus_evidence),
        _production_trace_artifact_entry("verus_log", artifacts.verus_log),
    ]
    if artifacts.cross_tool_evidence is not None:
        artifact_entries.append(
            _production_trace_artifact_entry(
                "cross_tool_evidence", artifacts.cross_tool_evidence
            )
        )
    return {
        "schema_version": PRODUCTION_TRACE_EXTRACTION_EVIDENCE_SCHEMA_VERSION,
        "certificate_type": "production_trace_extraction_theorem",
        "theorem": PRODUCTION_TRACE_EXTRACTION_THEOREM,
        "canonical_encoding": PRODUCTION_TRACE_EXTRACTION_CANONICAL_ENCODING,
        "backend_verification": True,
        "workspace_source_manifest_sha256": workspace_manifest,
        "formal_source_manifest_sha256": formal_manifest["sha256"],
        "multilane_source_manifest_sha256": source_snapshot[
            "multilane_source_manifest_sha256"
        ],
        "artifacts": artifact_entries,
        "model_sources": source_snapshot["model_sources"],
        "model_symbols": source_snapshot["model_symbols"],
        "refinement_symbols": source_snapshot["refinement_symbols"],
        "production_symbols": source_snapshot["production_symbols"],
        "verus_theorems": source_snapshot["verus_theorems"],
        "operational_correspondence": source_snapshot[
            "operational_correspondence"
        ],
        "source_bindings": source_snapshot["source_bindings"],
        "proof_linkage": {
            "ledger_document_sha256": _canonical_json_sha256(ledger),
            "tlaps_document_sha256": _canonical_json_sha256(tlaps_evidence),
            "verus_document_sha256": _canonical_json_sha256(verus_evidence),
            "cross_tool_document_sha256": (
                None
                if cross_tool_evidence is None
                else _canonical_json_sha256(cross_tool_evidence)
            ),
            "cross_tool_ledger_sha256": (
                None
                if cross_tool_evidence is None
                else cross_tool_evidence["ledger_sha256"]
            ),
            "component_evidence": component_evidence,
            "verus_log_sha256": verus_evidence.get("log_sha256"),
            "multilane_dependency_completion": True,
            "multilane_ledger_dependencies": ledger_dependencies,
            "global_machine_checked_completion": ledger.get(
                "machine_checked_completion"
            ),
        },
    }


def _production_trace_extraction_evidence_errors(
    ledger: dict[str, Any],
    observed: dict[str, Any] | None,
    *,
    tlaps_evidence: dict[str, Any] | None,
    verus_evidence: dict[str, Any] | None,
    cross_tool_evidence: dict[str, Any] | None,
    artifacts: ProductionTraceExtractionArtifactPaths | None,
    root_dir: Path = ROOT_DIR,
    formal_dir: Path = FORMAL_DIR,
) -> list[str]:
    if observed is None:
        return []
    if not isinstance(observed, dict):
        return ["production trace-extraction evidence must be a JSON object"]
    if artifacts is None:
        return ["production trace-extraction evidence lacks exact artifact paths"]
    if not all(
        isinstance(value, dict) for value in (tlaps_evidence, verus_evidence)
    ):
        return [
            "production trace-extraction evidence requires linked TLAPS and "
            "Verus evidence"
        ]
    try:
        expected = build_production_trace_extraction_evidence(
            ledger,
            tlaps_evidence=tlaps_evidence,
            verus_evidence=verus_evidence,
            cross_tool_evidence=cross_tool_evidence,
            artifacts=artifacts,
            root_dir=root_dir,
            formal_dir=formal_dir,
        )
    except (OSError, UnicodeDecodeError, ValueError) as error:
        return [f"production trace-extraction theorem cannot be authenticated: {error}"]
    mismatch = _first_json_mismatch(expected, observed)
    if mismatch is not None:
        return [
            "production trace-extraction evidence does not match the canonical "
            f"current theorem certificate at {mismatch}"
        ]
    return []
