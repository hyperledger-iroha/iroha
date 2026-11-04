// Synthetic native-boundary fixtures only: these objects grant no proof authority.
export function verifiedPageFromProjection(projection, changes = {}) {
  return {
    schema: "iroha.validation_fee.verified_policy_page.v2", version: 2,
    network_id: projection.network_id,
    trusted_checkpoint_height: String(projection.trusted_checkpoint_height),
    trusted_checkpoint_context_id: projection.trusted_checkpoint_context_id,
    evaluated_block_height: String(projection.evaluated_block_height),
    evaluated_timestamp_ms: "1793451600000",
    evaluated_context_id: projection.evaluated_context_id,
    evaluated_block_hash: projection.evaluated_block_hash,
    observed_ledger_tip_height: String(projection.observed_ledger_tip_height),
    more_available: projection.more_available,
    projection,
    ...changes,
  };
}

export function inactiveRuntime() {
  return {
    runtime: { root_scope: { kind: "Universal", content: null }, selection_id: "11".repeat(32), services_profile_id: "13".repeat(32) },
    institutional_protocol: { kind: "inactive" },
  };
}
