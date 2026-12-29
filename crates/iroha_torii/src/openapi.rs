//! Helpers for serving Torii's OpenAPI description.
//!
//! The versioned canonical OpenAPI declaration is checked in as a source input.
//! Torii parses it once, then projects the enabled route catalog and annotates
//! each retained operation with its tool effect. The top-level `torii.json`
//! remains a generated release mirror of that declaration.

use std::{collections::BTreeSet, sync::OnceLock};

use iroha_torii_shared::{
    route_catalog::{
        ApiSurface, CATALOGED_ROUTES, CatalogProjection, EnabledFeatures,
        HttpMethod as CatalogHttpMethod, RouteCatalog,
    },
    uri,
};
use norito::json::{Map, Value};

#[cfg(test)]
use iroha_torii_shared::{
    route_catalog::sorafs as sorafs_routes,
    sorafs_hedging_billing_api::{
        BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_HASH_HEX_V1,
        BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_NAME_V1,
    },
};
#[cfg(test)]
use sorafs_node::evidence_viewer::EVIDENCE_VIEWER_MAX_OPAQUE_TOKEN_BYTES_V1;

#[cfg(test)]
use crate::utils;

const CANONICAL_OPENAPI_DECLARATION_JSON: &str =
    include_str!("../../../artifacts/openapi/versions/current/torii.json");
static CANONICAL_OPENAPI: OnceLock<Value> = OnceLock::new();

pub(crate) const TOOL_EFFECT_EXTENSION: &str = "x-iroha-tool-effect";

fn canonical_openapi_document() -> &'static Value {
    CANONICAL_OPENAPI.get_or_init(|| {
        norito::json::from_str(CANONICAL_OPENAPI_DECLARATION_JSON)
            .expect("checked-in canonical Torii OpenAPI declaration must be valid Norito JSON")
    })
}

/// Returns the OpenAPI specification for the full Torii surface.
#[must_use]
pub fn generate_spec() -> Value {
    generate_spec_with_features(crate::router::builder::compiled_route_features())
}

/// Return the OpenAPI specification for one concrete Torii runtime.
#[must_use]
pub(crate) fn generate_spec_for_runtime(offline_enabled: bool) -> Value {
    generate_spec_with_features(crate::router::builder::runtime_route_features(
        offline_enabled,
    ))
}

fn generate_spec_with_features(enabled_features: EnabledFeatures<'_>) -> Value {
    let mut document = canonical_openapi_document().clone();
    let paths = document
        .get_mut("paths")
        .and_then(Value::as_object_mut)
        .expect(
            "checked-in canonical Torii OpenAPI declaration must contain an object paths section",
        );
    retain_catalog_openapi_operations(paths, enabled_features);
    annotate_tool_effects(paths);
    document
}

fn retain_catalog_openapi_operations(paths: &mut Map, enabled_features: EnabledFeatures<'_>) {
    const OPERATION_METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

    let enabled: BTreeSet<(String, &'static str)> = RouteCatalog::new(CATALOGED_ROUTES)
        .project(CatalogProjection::OpenApi, enabled_features)
        .into_iter()
        .filter_map(|route| {
            let method = match route.method() {
                CatalogHttpMethod::Get => "get",
                CatalogHttpMethod::Post => "post",
                CatalogHttpMethod::Put => "put",
                CatalogHttpMethod::Patch => "patch",
                CatalogHttpMethod::Delete => "delete",
                CatalogHttpMethod::Any => return None,
            };
            Some((route.path().replace("{*", "{"), method))
        })
        .collect();

    for (path, path_item) in paths.iter_mut() {
        let Some(methods) = path_item.as_object_mut() else {
            continue;
        };
        for method in OPERATION_METHODS {
            if !enabled.contains(&(path.clone(), method)) {
                methods.remove(method);
            }
        }
    }
    paths.retain(|_, path_item| {
        path_item.as_object().is_some_and(|methods| {
            OPERATION_METHODS
                .iter()
                .any(|method| methods.contains_key(*method))
        })
    });
}

fn annotate_tool_effects(paths: &mut Map) {
    for (path, path_item) in paths {
        let Some(path_map) = path_item.as_object_mut() else {
            continue;
        };
        for method in ["get", "post", "put", "patch", "delete", "head", "options"] {
            let Some(operation) = path_map.get_mut(method).and_then(Value::as_object_mut) else {
                continue;
            };
            operation.insert(
                TOOL_EFFECT_EXTENSION.into(),
                Value::String(operation_effect(method, path).to_owned()),
            );
        }
    }
}

fn operation_effect(method: &str, path: &str) -> &'static str {
    if is_operator_operation(method, path) {
        return "operator";
    }
    if is_build_instruction_operation(method, path) {
        return "build_instruction";
    }
    if is_read_operation(method, path) {
        return "read";
    }
    "write"
}

fn is_build_instruction_operation(method: &str, path: &str) -> bool {
    method == "post"
        && matches!(
            path,
            "/v1/musubi/instructions/publish-release"
                | "/v1/musubi/instructions/yank-release"
                | "/v1/musubi/instructions/set-alias"
                | "/v1/musubi/instructions/assert-release-exists"
        )
}

fn is_operator_operation(method: &str, path: &str) -> bool {
    let catalog_method = match method {
        "get" => Some(CatalogHttpMethod::Get),
        "post" => Some(CatalogHttpMethod::Post),
        "put" => Some(CatalogHttpMethod::Put),
        "patch" => Some(CatalogHttpMethod::Patch),
        "delete" => Some(CatalogHttpMethod::Delete),
        _ => None,
    };
    if catalog_method.is_some_and(|method| {
        RouteCatalog::new(CATALOGED_ROUTES)
            .routes()
            .iter()
            .any(|route| {
                route.method() == method
                    && route.path() == path
                    && route.surface() == ApiSurface::Operator
            })
    }) {
        return true;
    }
    if method == "get" {
        return false;
    }
    path.starts_with("/v1/operator/")
        || matches!(
            path,
            uri::CONFIGURATION
                | "/v1/internal/torii/proxy"
                | "/v1/nexus/lifecycle"
                | "/v1/nexus/lane-lifecycle"
                | "/v1/sumeragi/evidence"
                | "/v1/sumeragi/vrf/commit"
                | "/v1/sumeragi/vrf/reveal"
                | "/v1/gov/protected-namespaces"
        )
}

fn is_read_operation(method: &str, path: &str) -> bool {
    matches!(method, "get" | "head" | "options")
        || (method == "post"
            && matches!(
                path,
                uri::QUERY
                    | "/v1/accounts/query"
                    | "/v1/aliases/by-account"
                    | "/v1/aliases/setup/plan"
                    | "/v1/aliases/lease/renew/plan"
                    | "/v1/aliases/auto-renew/plan"
                    | "/v1/aliases/resolve"
                    | "/v1/aliases/resolve-index"
                    | "/v1/retail/recipients/lookup"
                    | "/v1/retail/recipients/route"
                    | "/v1/fee-sponsor-programs/by-id"
                    | "/v1/fees/quote"
                    | "/v1/assets/aliases/resolve"
                    | "/v1/assets/definitions/query"
                    | "/v1/assets/holders/query"
                    | "/v1/assets/query"
                    | "/v1/contracts/aliases/resolve"
                    | "/v1/contracts/deployment-state"
                    | "/v1/contracts/view"
                    | "/v1/contracts/view/batch"
                    | "/v1/controls/asset-transfer/query"
                    | "/v1/da/commitments"
                    | "/v1/da/commitments/prove"
                    | "/v1/da/commitments/verify"
                    | "/v1/da/pin-intents"
                    | "/v1/da/pin-intents/prove"
                    | "/v1/da/pin-intents/verify"
                    | "/v1/domains/query"
                    | "/v1/multisig/proposals/query"
                    | "/v1/multisig/proposals/resolve"
                    | "/v1/multisig/spec"
                    | "/v1/nfts/query"
                    | "/v1/proofs/query"
                    | "/v1/rwas/query"
                    | "/v1/pipeline/transactions/status"
                    | "/v1/zk/merkle-path"
                    | "/v1/zk/roots"
                    | "/v1/zk/verify-batch"
                    | "/v1/zk/vote/tally"
            ))
}

#[cfg(test)]
fn openapi_schemas() -> Map {
    canonical_openapi_document()
        .get("components")
        .and_then(Value::as_object)
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("checked-in canonical Torii OpenAPI declaration must contain component schemas")
        .clone()
}

#[cfg(test)]
fn sccp_schemas() -> Map {
    openapi_schemas()
        .into_iter()
        .filter(|(name, _)| name.starts_with("Sccp"))
        .collect()
}

#[cfg(test)]
const OFFLINE_COMMAND_COMMON_BAD_REQUEST_REJECT_CODES: &[&str] = &[
    "idempotency_key_invalid",
    "idempotency_key_missing",
    "operation_id_invalid",
    "offline_amount_exceeds_limit",
    "offline_asset_not_found",
    "offline_asset_scale_invalid",
    "offline_asset_scale_mismatch",
    "offline_authorization_invalid",
    "offline_wrong_chain",
];
#[cfg(test)]
const OFFLINE_TOP_UP_BAD_REQUEST_REJECT_CODES: &[&str] = &[
    "offline_top_up_invalid",
    "offline_confidential_state_unavailable",
    "offline_topup_shield_verifier_unavailable",
    "offline_topup_shield_verifier_mismatch",
    "offline_confidential_state_invalid",
    "offline_topup_tree_full",
    "offline_topup_state_conflict",
    "offline_topup_snapshot_stale",
];
#[cfg(test)]
const OFFLINE_REDEEM_BAD_REQUEST_REJECT_CODES: &[&str] = &["offline_redeem_invalid"];
#[cfg(test)]
const TRANSACTION_ACCEPTANCE_BAD_REQUEST_REJECT_CODES: &[&str] = &[
    "transaction_rejected",
    "PRTRY:NTS_UNHEALTHY",
    "PRTRY:TX_UNSUPPORTED_AUTHORITY",
    "PRTRY:TX_SIGNATURE_ALGO_DENIED",
    "PRTRY:TX_SIGNATURE_INVALID",
    "PRTRY:TX_SIGNATURE_MALFORMED",
    "PRTRY:TX_SIGNATURE_MISSING",
    "PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER",
    "PRTRY:TX_SIGNATURE_INSUFFICIENT",
    "ED07",
    "PRTRY:ROUTE_UNRESOLVED",
];
#[cfg(test)]
const TRANSACTION_SUBMISSION_FORBIDDEN_REJECT_CODES: &[&str] = &[
    "PRTRY:QUEUE_GOVERNANCE_REJECTED",
    "PRTRY:QUEUE_LANE_COMPLIANCE_DENIED",
    "PRTRY:QUEUE_LANE_PRIVACY_PROOF_REJECTED",
    "PRTRY:NEXUS_FEE_ADMISSION_REJECTED",
    "PRTRY:CONFIDENTIAL_POLICY_REJECTED",
];
#[cfg(test)]
const TRANSACTION_SUBMISSION_CONFLICT_REJECT_CODES: &[&str] =
    &["PRTRY:ALREADY_COMMITTED", "PRTRY:ALREADY_ENQUEUED"];
#[cfg(test)]
const TRANSACTION_SUBMISSION_RATE_LIMIT_REJECT_CODES: &[&str] = &[
    "PRTRY:QUEUE_FULL",
    "PRTRY:QUEUE_LATENCY",
    "PRTRY:QUEUE_RATE",
];
#[cfg(test)]
const TRANSACTION_SUBMISSION_UNAVAILABLE_REJECT_CODES: &[&str] =
    &["transaction_admission_worker_failed", "route_unavailable"];
#[cfg(test)]
const OFFLINE_COMMAND_FORBIDDEN_REJECT_CODES: &[&str] = &[
    "offline_auth_header_unsupported",
    "PRTRY:QUEUE_GOVERNANCE_REJECTED",
    "PRTRY:QUEUE_LANE_COMPLIANCE_DENIED",
    "PRTRY:QUEUE_LANE_PRIVACY_PROOF_REJECTED",
    "PRTRY:NEXUS_FEE_ADMISSION_REJECTED",
    "PRTRY:CONFIDENTIAL_POLICY_REJECTED",
];
#[cfg(test)]
const OFFLINE_COMMAND_CONFLICT_REJECT_CODES: &[&str] = &[
    "idempotency_key_conflict",
    "operation_id_conflict",
    "PRTRY:ALREADY_COMMITTED",
    "PRTRY:ALREADY_ENQUEUED",
];
#[cfg(test)]
const OFFLINE_COMMAND_RATE_LIMIT_REJECT_CODES: &[&str] = &[
    "PRTRY:QUEUE_FULL",
    "PRTRY:QUEUE_LATENCY",
    "PRTRY:QUEUE_RATE",
];
#[cfg(test)]
const OFFLINE_COMMAND_UNAVAILABLE_REJECT_CODES: &[&str] = &[
    "offline_service_unavailable",
    "offline_not_ready",
    "offline_operation_capacity_exhausted",
    "offline_operation_admission_inconsistent",
    "offline_operation_index_unavailable",
    "offline_operation_history_unavailable",
    "offline_operation_index_inconsistent",
];
#[cfg(test)]
const OFFLINE_OPERATION_STATUS_UNAVAILABLE_REJECT_CODES: &[&str] = &[
    "offline_service_unavailable",
    "offline_operation_index_unavailable",
    "offline_operation_history_unavailable",
    "offline_operation_index_inconsistent",
    "offline_topup_finality_proof_unavailable",
];

#[cfg(test)]
fn offline_command_bad_request_reject_codes(operation_id: &str) -> Vec<&'static str> {
    let mut codes = OFFLINE_COMMAND_COMMON_BAD_REQUEST_REJECT_CODES.to_vec();
    match operation_id {
        "offlineTopUp" => codes.extend_from_slice(OFFLINE_TOP_UP_BAD_REQUEST_REJECT_CODES),
        "offlineRedeem" => codes.extend_from_slice(OFFLINE_REDEEM_BAD_REQUEST_REJECT_CODES),
        _ => debug_assert!(false, "unexpected offline command operation id"),
    }
    codes.extend_from_slice(TRANSACTION_ACCEPTANCE_BAD_REQUEST_REJECT_CODES);
    codes
}

#[cfg(test)]
fn transaction_submission_bad_request_reject_codes() -> Vec<&'static str> {
    let mut codes = vec!["invalid_transaction_payload"];
    codes.extend_from_slice(TRANSACTION_ACCEPTANCE_BAD_REQUEST_REJECT_CODES);
    codes
}

#[cfg(test)]
mod tests;
