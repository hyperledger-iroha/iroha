//! Finite global SNS lease publication at a caller-selected native certified cut.

use super::*;
use iroha_allocation::AllocationBudget;
use iroha_core::{state::StateReadOnly, sumeragi::certified_chain::CurrentCertifiedCut};
use iroha_data_model::{
    sns::{
        DATASPACE_ALIAS_SUFFIX_ID, NameSelectorV1,
        lease::{MAX_SNS_LEASE_PROOF_BYTES_V1, SnsLeaseProofRefV1},
    },
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_JOURNAL_BYTES, NativeFinalityLimits,
    },
};

const ROUTE: &str = "/v1/sns/dataspaces/{alias}/lease/{height}";

fn selectors(alias: &str, height: &str) -> Result<(NameSelectorV1, u64), Error> {
    let selector = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, alias)
        .map_err(|_| conversion_error("alias must be a canonical dataspace name".into()))?;
    if selector.label != alias || alias == "universal" || alias.contains('.') || alias.contains('/')
    {
        return Err(conversion_error(
            "alias must be a canonical private dataspace name".into(),
        ));
    }
    let number = height
        .parse::<u64>()
        .ok()
        .filter(|n| *n >= 2 && n.to_string() == height)
        .ok_or_else(|| {
            conversion_error("height must be a canonical non-genesis decimal u64".into())
        })?;
    Ok((selector, number))
}
fn global(world: &impl iroha_core::state::WorldReadOnly) -> Result<(), Error> {
    if iroha_core::sumeragi::lanes::routing::committed_root_scope(world)
        != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Err(Error::Query(
            iroha_data_model::ValidationFail::NotPermitted(
                "SNS lease projection requires an authenticated global root".into(),
            ),
        ));
    }
    Ok(())
}
fn unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "sns_lease_unavailable",
        message: "Current certified SNS lease is unavailable.".into(),
    }
}
fn capacity() -> Error {
    Error::Query(iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::CapacityLimit,
    ))
}

fn lease_source_limits(bytes: usize) -> NativeFinalityLimits {
    // The three canonical frames share one physical decode workspace. Five
    // eighths leave the default 384 MB grant with 76,891,136 bytes after its
    // capped 64 MiB journal: two maximum lease projections and request controls.
    // Smaller configured grants remain finite and can refuse the original read.
    let unit = bytes / 8;
    NativeFinalityLimits {
        block_bytes: unit.min(NATIVE_FINALITY_MAX_BLOCK_BYTES),
        journal_bytes: (unit * 2).min(NATIVE_FINALITY_MAX_JOURNAL_BYTES),
        block_count: 3,
        allocated_bytes: unit * 5,
    }
}

// The current execution tip authenticates the target and its parent without replaying
// every historical quorum. Tests retain exactly these two frames plus signed genesis.
fn current_lease_tip(
    view: &impl StateReadOnly,
    height: u64,
    limits: NativeFinalityLimits,
    budget: &AllocationBudget,
) -> Result<CurrentCertifiedCut, Error> {
    let source_bytes = limits
        .journal_bytes
        .checked_add(limits.allocated_bytes)
        .ok_or_else(capacity)?;
    let _source = budget
        .try_reserve_bytes(source_bytes)
        .map_err(|_| capacity())?;
    let decode_limits = limits.decode_limits().map_err(|_| capacity())?;
    // This short original root read retires completely before the body workspace.
    // An inherited logical owner still sees its unchanged JSON decoder charges.
    let root = norito::core::with_decode_limits_scope(decode_limits, || {
        iroha_core::sumeragi::lanes::routing::read_routing_root_scope(view.world())
    })
    .map_err(|error| {
        Error::from(crate::native_projection_response::NativeProjectionError::RootScope(error))
    })?;
    if root != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
        || height < 2
        || u64::try_from(view.height()).ok() != Some(height)
    {
        return Err(unavailable());
    }
    let frames = AllocationBudget::new(limits.journal_bytes);
    let graphs = AllocationBudget::new(limits.allocated_bytes);
    let source = iroha_core::sumeragi::certified_chain::CurrentCutSourceLimits::new(
        limits.block_bytes,
        limits.journal_bytes,
        limits.block_count,
    )
    .map_err(|_| capacity())?;
    iroha_core::sumeragi::certified_chain::read_current_certified_cut(
        view,
        height,
        iroha_data_model::block::consensus::SumeragiRootScope::Global,
        source,
        &frames,
        &graphs,
    )
    .map_err(|error| {
        Error::from(crate::native_projection_response::NativeProjectionError::History(error))
    })
}

pub async fn handler(
    State(app): State<SharedAppState>,
    axum::extract::Path((alias, height)): axum::extract::Path<(String, String)>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
) -> Result<AxResponse, Error> {
    let (selector, height) = selectors(&alias, &height)?;
    let principal = validate_api_token(app.as_ref(), &headers)?.authenticated_principal();
    global(app.state.view().world())?;
    let format = match negotiate_heavy_query_response_format(&headers) {
        Ok(format) => format,
        Err(response) => return Ok(response),
    };
    let key = rate_limit_key(&headers, Some(remote.ip()), ROUTE, principal);
    rate_limit_requests_with_cost(&app, &key, FINALITY_HEAVY_QUERY_RATE_COST).await?;
    let admission = acquire_query_admission(app.as_ref(), true).await?;
    // Native history reads admit the complete original block bodies, including
    // maximum-size transactions, under the existing finality memory allowance.
    // In a busy pool they work with less, and the limits below follow that amount.
    let (mut memory, bytes) = crate::acquire_native_working_set(&app)
        .await
        .ok_or_else(capacity)?;
    let reduced_credit = bytes < app.finality_working_set_bytes;
    let budget = AllocationBudget::new(bytes);
    let maximum = app
        .torii_proxy_max_response_bytes
        .min(MAX_SNS_LEASE_PROOF_BYTES_V1);
    let state = app.state.clone();
    let owner_app = std::sync::Arc::clone(&app);
    let response =
        routing::run_admitted_blocking(admission, "SNS lease worker failed", move || {
            let limits = lease_source_limits(bytes);
            let view = state.view();
            let tip = current_lease_tip(&view, height, limits, &budget).map_err(|error| {
                if reduced_credit {
                    crate::native_projection_response::reduced_credit_refusal(error)
                } else {
                    error
                }
            })?;
            drop(view);
            let mut body = state
                .with_native_sns_lease_cut_v1(&tip, &selector, &budget, |world, record| {
                    crate::native_projection_response::encode(
                        &SnsLeaseProofRefV1::new(world, record),
                        format,
                        maximum,
                        &budget,
                    )
                    .map_err(|_| "SNS lease projection encoding refused".to_owned())
                })
                .map_err(|_| unavailable())?;
            // Only the read needed the complete working set, and the sealed cut retains no graph.
            // An unread response keeps the credit of its charged bytes and no more.
            let surplus = owner_app
                .query_fanout_inflight
                .surplus_permits(memory.num_permits(), budget.reserved_bytes());
            drop(memory.split(surplus));
            let memory = QueryFanoutMemoryReservation::new(memory);
            let unread = memory.unread();
            body.memory = Some(memory);
            let mut response = AxResponse::new(Body::from(Bytes::from_owner(body)));
            response.extensions_mut().insert(unread);
            response.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static(match format {
                    ResponseFormat::Norito => "application/x-norito",
                    ResponseFormat::Json => "application/json",
                }),
            );
            Ok(response)
        })
        .await?;
    proof_response_with_exact_egress(
        app.as_ref(),
        &headers,
        Some(remote.ip()),
        ROUTE,
        response,
        true,
    )
    .await
}

#[cfg(test)]
mod recent_tip_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_selectors_are_canonical_and_preserve_full_width_height() {
        assert_eq!(
            selectors("acme", &u64::MAX.to_string()).unwrap().1,
            u64::MAX
        );
        for alias in ["Acme", " acme", "acme ", "a/b", "a.b", "universal", ""] {
            assert!(selectors(alias, "2").is_err());
        }
        for height in ["0", "1", "02", "+2", " 2", "18446744073709551616"] {
            assert!(selectors("acme", height).is_err());
        }
    }
    #[test]
    fn lease_publication_refuses_private_or_unbound_roots() {
        let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
            iroha_core::state::World::new(),
            false,
        );
        global(app.state.view().world()).unwrap();
        let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
            iroha_core::state::World::new(),
            true,
        );
        assert!(global(app.state.view().world()).is_err());
        assert!(global(&iroha_core::state::World::new().view()).is_err());
    }
}
