//! One local validator's transparent control cut for the matched settlement benchmark.
//! A digest of known, low-entropy balances is sensitive even without the underlying rows.
//! Only the instrumented daemon mounts this operator-authenticated diagnostic.

use super::{
    PrivateSettlementPrincipalV1, PrivateSettlementToriiRuntimeV1, error_response,
    private_settlement_admission_open_at_view_v1, private_settlement_test_network_peer_is_local_v1,
};
use crate::{
    JsonBody, SharedAppState,
    operator_signatures::AuthenticatedOperatorPublicKey,
    router::builder::{RouterBuilder, catalog_post},
};
use axum::{
    Extension,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use iroha_core::state::{
    StateView, StorageReadOnly as _, WorldReadOnly as _, WorldStateSnapshotError,
};
use iroha_crypto::Hash;
use iroha_data_model::asset::{AssetBalanceScope, AssetId, definition::AssetConfidentialPolicy};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::numeric::Quantity;
use iroha_torii_shared::route_catalog::private_settlement::TEST_NETWORK_TRANSPARENT_BALANCE_COMMITMENT as ROUTE;

const MAX_BUCKETS: usize = 2 * 16 + 1;
const MAX_BYTES: usize = 8192;
const DOMAIN: &[u8] = b"iroha:test-network:private-settlement:transparent-balance-commitment:v1\0";

/// Install this diagnostic with the same signed, body-bound local identity as the APS evidence read.
pub(crate) fn mount(builder: &mut RouterBuilder, runtime: PrivateSettlementToriiRuntimeV1) {
    let app = builder.state().clone();
    builder.route(
        &ROUTE,
        catalog_post(handler)
            .layer(DefaultBodyLimit::max(MAX_BYTES))
            .layer(Extension(runtime))
            .authenticated_identity_bound(app, MAX_BYTES),
    );
}

#[derive(crate::json_macros::JsonSerialize)]
struct Observation {
    format_version: u8,
    height: u64,
    commitment: Hash,
}

// Bound the sequence before allocating any owned selectors. Equality to the Norito writer
// also excludes alternate spellings that would name the same bucket with different signed bytes.
fn selector(body: &[u8]) -> Option<Vec<AssetId>> {
    let limits = norito::DecodeLimits::new(MAX_BUCKETS, MAX_BYTES, MAX_BUCKETS, 256 * 1024, 4);
    norito::json::preflight_slice(
        body,
        norito::json::JsonPreflightLimits::from_decode_limits(MAX_BYTES, limits),
    )
    .ok()?;
    let ids: Vec<AssetId> =
        norito::core::with_decode_limits_scope(limits, || norito::json::from_slice(body)).ok()?;
    if !(1..=MAX_BUCKETS).contains(&ids.len())
        || !ids.is_sorted_by(|a, b| a < b)
        || !ids.iter().all(|id| {
            matches!(
                *id.scope(), AssetBalanceScope::Dataspace(space) if space != DataSpaceId::UNIVERSAL
            )
        })
        || norito::json::to_json_bounded_boxed(&ids, MAX_BYTES)
            .ok()?
            .as_ref()
            != body
    {
        return None;
    }
    Some(ids)
}

fn observe(view: &StateView<'_>, ids: Vec<AssetId>) -> Option<Observation> {
    let height = u64::try_from(view.height())
        .ok()
        .filter(|height| *height > 0)?;
    private_settlement_admission_open_at_view_v1(height, view).ok()?;
    let world = view.world();
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let AssetBalanceScope::Dataspace(space) = *id.scope() else {
            return None;
        };
        world.accounts().get(id.account())?;
        world.dataspace_catalog().by_id(space)?;
        let definition = world.asset_definitions().get(id.definition())?;
        if definition.confidential_policy() != &AssetConfidentialPolicy::default()
            || iroha_core::read_scope::confined_home(world, definition).ok()? != Some(space)
        {
            return None;
        }
        // Only absence in the exact, unfiltered World table for this validated
        // account, transparent definition and confined home denotes zero.
        let amount = world
            .assets()
            .get(&id)
            .map_or_else(Quantity::zero, |value| value.as_ref().clone());
        definition.spec().check(amount.as_numeric()).ok()?;
        rows.push((id, amount));
    }
    let encoded = norito::encode_canonical(&rows).ok()?;
    let commitment = Hash::new_from_chunks(&[DOMAIN, &height.to_le_bytes(), &encoded]);
    Some(Observation {
        format_version: 1,
        height,
        commitment,
    })
}

async fn handler(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(authenticated): Extension<AuthenticatedOperatorPublicKey>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !private_settlement_test_network_peer_is_local_v1(&app, &authenticated) {
        return error_response(
            StatusCode::FORBIDDEN,
            "private_settlement_local_validator_required",
        );
    }
    // Preserve Strict runtime availability without reading the independent sidecar store.
    if let Err(response) = runtime.store() {
        return response;
    }
    let invalid = || {
        error_response(
            StatusCode::BAD_REQUEST,
            "private_settlement_invalid_request",
        )
    };
    if uri.query().is_some() || crate::utils::canonical_json_request_content_type(&headers).is_err()
    {
        return invalid();
    }
    let unavailable = || {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "private_settlement_state_evidence_unavailable",
        )
    };
    let Some(deadline) =
        std::time::Instant::now().checked_add(crate::query_admission_remaining(&app))
    else {
        return unavailable();
    };
    let result = runtime
        .run_blocking(PrivateSettlementPrincipalV1::Operator, move || {
            let ids = selector(&body).ok_or_else(invalid)?;
            // Wait only on the actual publication that prevented acquisition. Never
            // retry an acquired cut, discard a mixed observation or reopen a view.
            let view = crate::resource_names_state::snapshot_after_busy(
                &app.auth_publication_waiters,
                deadline,
                || {
                    app.state
                        .try_view_once()
                        .map_err(WorldStateSnapshotError::View)
                },
            )
            .map_err(|_| unavailable())?;
            observe(&view, ids).ok_or_else(unavailable)
        })
        .await;
    let observation = match result {
        Ok(observation) => observation,
        Err(response) => return response,
    };
    let mut response = JsonBody(observation).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_signatures::signed_request_headers;
    use axum::{
        body::Body,
        http::{Method, Request},
    };
    use iroha_config::parameters::actual::Nexus;
    use iroha_core::{
        private_settlement::{
            PrivateSettlementAvailabilitySignerV1, PrivateSettlementPhaseSignerV1,
        },
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Registrable,
        account::{Account, AccountId},
        asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
        domain::Domain,
        nexus::{DataSpaceCatalog, DataSpaceMetadata},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_torii_shared::route_catalog::{EnabledFeatures, RouteCatalog};
    use std::sync::Arc;
    use tower::ServiceExt as _;

    fn account(index: u8) -> AccountId {
        let mut seed = vec![0x54; 32];
        seed[0] = index;
        let pair = KeyPair::try_from_seed(seed, Algorithm::Ed25519).unwrap();
        AccountId::new(pair.public_key().clone())
    }

    fn definition(space: u64) -> (DomainId, AssetDefinitionId) {
        let domain = DomainId::try_new(format!("matched{space}"), format!("bank{space}")).unwrap();
        let id = AssetDefinitionId::derive_from_components(domain.clone(), "cbdc".parse().unwrap());
        (domain, id)
    }

    #[test]
    fn selector_fits_sixteen_payments_and_reimbursement_and_rejects_noncanonical_sets() {
        for max_space in [16, u64::MAX] {
            let mut ids = Vec::new();
            for index in 0..16_u8 {
                let space = max_space - u64::from(index);
                let (_, id) = definition(space);
                let scope = AssetBalanceScope::Dataspace(DataSpaceId::new(space));
                ids.push(AssetId::with_scope(id.clone(), account(2 * index), scope));
                ids.push(AssetId::with_scope(
                    id.clone(),
                    account(2 * index + 1),
                    scope,
                ));
                if index == 0 {
                    ids.push(AssetId::with_scope(
                        id,
                        iroha_test_samples::ALICE_ID.clone(),
                        scope,
                    ));
                }
            }
            ids.sort();
            assert_eq!(ids.len(), MAX_BUCKETS);
            let mut body = norito::json::to_json_bounded_boxed(&ids, MAX_BYTES)
                .unwrap()
                .into_vec();
            assert!(body.len() <= MAX_BYTES);
            assert_eq!(selector(&body).as_ref(), Some(&ids));
            body.push(b' ');
            assert!(selector(&body).is_none());

            ids.push(AssetId::with_scope(
                ids[0].definition().clone(),
                account(33),
                *ids[0].scope(),
            ));
            ids.sort();
            assert!(selector(&norito::json::to_vec(&ids).unwrap()).is_none());
            ids.truncate(2);
            ids.reverse();
            assert!(selector(&norito::json::to_vec(&ids).unwrap()).is_none());
            ids[0] = ids[1].clone();
            assert!(selector(&norito::json::to_vec(&ids).unwrap()).is_none());
        }
        assert!(selector(b"[]").is_none());
        assert!(selector(b"[").is_none());
        assert!(selector(&vec![b' '; MAX_BYTES + 1]).is_none());
        for scope in [
            AssetBalanceScope::Global,
            AssetBalanceScope::Dataspace(DataSpaceId::UNIVERSAL),
        ] {
            let ids = vec![AssetId::with_scope(definition(1).1, account(0), scope)];
            assert!(selector(&norito::json::to_vec(&ids).unwrap()).is_none());
        }
    }

    fn fixture() -> (World, Nexus, Vec<(AssetId, Quantity)>) {
        let payer = account(0);
        let recipient = account(1);
        let (domain, definition) = definition(1);
        let scope = AssetBalanceScope::Dataspace(DataSpaceId::new(1));
        let funded = AssetId::with_scope(definition.clone(), payer.clone(), scope);
        let empty = AssetId::with_scope(definition.clone(), recipient.clone(), scope);
        let world = World::with_assets(
            [Domain::new(domain.clone()).build(&payer)],
            [
                Account::new(payer.clone()).build(&payer),
                Account::new(recipient).build(&payer),
            ],
            [AssetDefinition::numeric(
                definition,
                "Transparent control",
                AssetBalancePolicy::DataspaceRestricted,
                Some(domain),
            )
            .build(&payer)],
            [Asset::new(funded.clone(), 55_u32)],
            [],
        );
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: DataSpaceId::new(1),
                alias: "bank1".into(),
                ..DataSpaceMetadata::default()
            },
            DataSpaceMetadata {
                id: DataSpaceId::new(2),
                alias: "bank2".into(),
                ..DataSpaceMetadata::default()
            },
        ])
        .unwrap();
        let nexus = Nexus {
            configured_dataspace_catalog: catalog.clone(),
            dataspace_catalog: catalog,
            ..Nexus::default()
        };
        let mut rows = vec![(funded, Quantity::from(55_u32)), (empty, Quantity::zero())];
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        (world, nexus, rows)
    }

    fn expected(height: u64, rows: &[(AssetId, Quantity)]) -> Hash {
        Hash::new_from_chunks(&[
            b"iroha:test-network:private-settlement:transparent-balance-commitment:v1\0",
            &height.to_le_bytes(),
            &norito::encode_canonical(&rows.to_vec()).unwrap(),
        ])
    }

    #[test]
    fn one_publication_binds_height_exact_ids_and_amounts_and_only_real_absence_is_zero() {
        let (world, nexus, rows) = fixture();
        let mut config = TestChainConfig::new(world, 1);
        config.nexus = Some(nexus);
        let mut chain = CertifiedTestChain::start(config).unwrap();
        chain.commit_at(2, Vec::new());
        let state = Arc::clone(chain.state());
        let captured = state.view();
        let ids = || rows.iter().map(|row| row.0.clone()).collect();
        let initial = observe(&captured, ids()).expect("complete H2");
        assert_eq!(initial.height, 2);
        assert_eq!(initial.commitment, expected(2, &rows));
        chain.commit_at(3, Vec::new());
        assert_eq!(
            observe(&captured, ids()).unwrap().commitment,
            initial.commitment
        );
        let current = observe(&state.view(), ids()).expect("complete H3");
        assert_eq!(current.height, 3);
        assert_eq!(current.commitment, expected(3, &rows));
        assert_ne!(current.commitment, initial.commitment);
        let mut mixed = rows.clone();
        mixed[0].1 = 42_u32.into();
        assert_ne!(initial.commitment, expected(2, &mixed));
        let (_, id) = definition(1);
        let bank = |n| AssetBalanceScope::Dataspace(DataSpaceId::new(n));
        for invalid in [
            AssetId::with_scope(id.clone(), account(77), bank(1)),
            AssetId::with_scope(definition(2).1, account(0), bank(2)),
            AssetId::with_scope(id.clone(), account(0), bank(2)),
            AssetId::with_scope(id, account(0), bank(99)),
        ] {
            assert!(observe(&captured, vec![invalid]).is_none());
        }
    }

    #[tokio::test]
    async fn mounted_post_checks_signed_local_identity_body_limit_and_redacts_success() {
        let (world, nexus, rows) = fixture();
        let app = crate::tests_runtime_handlers::mk_native_app_state_for_tests_with_world_and_nexus(
            world, nexus,
        );
        let keys = fixture_keys();
        let local = &keys[0];
        let directory = tempfile::tempdir().unwrap();
        let runtime = PrivateSettlementToriiRuntimeV1::open(
            &app.state,
            directory.path(),
            false,
            Some(Arc::new(
                PrivateSettlementAvailabilitySignerV1::new(local.clone()).unwrap(),
            )),
            Some(Arc::new(
                PrivateSettlementPhaseSignerV1::new(local.clone()).unwrap(),
            )),
        )
        .unwrap();
        let mut builder = RouterBuilder::new(
            app.clone(),
            RouteCatalog::new(&[ROUTE]),
            EnabledFeatures::new(&["app_api", "test-network-private-settlement-route-control"]),
        )
        .unwrap();
        mount(&mut builder, runtime);
        let router = builder.finish().unwrap().0.with_state(app.clone());
        let request = |signer: Option<&KeyPair>, body: Vec<u8>| {
            let mut request = Request::post(ROUTE.path())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .unwrap();
            if let Some(key) = signer {
                let headers = signed_request_headers(
                    key,
                    app.state.network_id_ref(),
                    &Method::POST,
                    request.uri(),
                    &body,
                )
                .unwrap();
                request.headers_mut().extend(headers);
            }
            request
        };
        let ids = rows.iter().map(|row| row.0.clone()).collect::<Vec<_>>();
        let body = norito::json::to_vec(&ids).unwrap();
        for (req, status) in [
            (request(None, body.clone()), StatusCode::UNAUTHORIZED),
            (request(Some(&keys[1]), body.clone()), StatusCode::FORBIDDEN),
            (
                request(Some(local), b"[]".to_vec()),
                StatusCode::BAD_REQUEST,
            ),
            (
                request(None, vec![0; MAX_BYTES + 1]),
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ] {
            assert_eq!(router.clone().oneshot(req).await.unwrap().status(), status);
        }
        let response = router.oneshot(request(Some(local), body)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let value: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 3);
        assert_eq!(value["format_version"].as_u64(), Some(1));
        assert_eq!(value["height"].as_u64(), Some(1));
        assert_eq!(
            value["commitment"],
            norito::json::to_value(&expected(1, &rows)).unwrap()
        );
    }
}
