use super::*;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode, Uri, header},
};
use iroha_data_model::oracle::kits;
use iroha_torii_shared::route_catalog::{
    EnabledFeatures, RouteCatalog, application_api::SORACLES_FEEDS_BY_FEED_ID_PENDING_GET as ROUTE,
};
use mv::storage::Storage;
use tower::ServiceExt as _;

use crate::{
    RouterBuilder, attach_matched_route_metadata, catalog_get, enforce_catalog_private_no_store,
    tests_runtime_handlers::{
        app_auth_test_guard, checked_torii_test_ed25519_keypair,
        mk_native_app_state_for_tests_with_world, signed_network_app_headers, world_with_account,
    },
};

fn window(feed: &FeedConfig, slot: u64, request: u8) -> (ObservationWindowKey, ObservationWindow) {
    let hash = Hash::prehashed([request; Hash::LENGTH]);
    let key = ObservationWindowKey::new(feed.feed_id.clone(), feed.feed_config_version, slot, hash);
    let mut pending = ObservationWindow::new(&key);
    let mut obs = kits::price_xor_usd().observations.remove(0);
    obs.body.feed_id = feed.feed_id.clone();
    obs.body.feed_config_version = feed.feed_config_version;
    obs.body.slot = slot;
    obs.body.request_hash = hash;
    pending
        .observations
        .insert(obs.body.provider_id.clone(), obs);
    (key, pending)
}

#[test]
fn one_canonical_slot_is_required() {
    assert_eq!(slot_query(Some("slot=0")).unwrap(), 0);
    assert_eq!(
        slot_query(Some("slot=18446744073709551615")).unwrap(),
        u64::MAX
    );
    assert!(slot_query(None).is_err());
    for invalid in [
        "",
        "slot=",
        "slot=010",
        "slot=+10",
        "slot=-1",
        "slot=%31%30",
        "limit=1",
        "slot=10&slot=10",
        "slot=10&limit=1",
        "slot=18446744073709551616",
    ] {
        assert!(slot_query(Some(invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn only_a_current_provider_on_the_selected_feed_can_read() {
    let mut feed = kits::price_xor_usd().feed_config;
    let member = feed.providers[0].clone();
    let requested = feed.feed_id.clone();
    let selected = |_: &FeedConfig| NonZeroU64::new(60_000);
    assert!(provider_feed(&requested, Some(&feed), &member, selected).is_ok());
    assert!(provider_feed(&requested, Some(&feed), &member, |_| None).is_err());
    assert!(provider_feed(&requested, None, &member, selected).is_err());
    let other = "price_dai_usd".parse().unwrap();
    assert!(provider_feed(&other, Some(&feed), &member, selected).is_err());
    feed.providers.retain(|who| who != &member);
    assert!(provider_feed(&requested, Some(&feed), &member, selected).is_err());
}

#[test]
fn response_is_exactly_the_open_current_slot_and_excludes_observation_values() {
    let feed = kits::price_xor_usd().feed_config;
    let mut other = feed.clone();
    other.feed_id = "price_dai_usd".parse().unwrap();
    let mut old = feed.clone();
    old.feed_config_version.0 -= 1;
    let store: Storage<_, _> = [
        window(&feed, 5, 3),
        window(&feed, 10, 0),
        window(&feed, 10, 255),
        window(&feed, 15, 3),
        window(&other, 10, 4),
        window(&old, 10, 5),
    ]
    .into_iter()
    .collect();
    let view = store.view();
    assert!(pending_windows(&view, &feed, 11, None).is_err());
    for latest in [10, 15, u64::MAX] {
        assert!(
            pending_windows(&view, &feed, 10, Some(latest))
                .unwrap()
                .is_empty()
        );
    }
    let rows = pending_windows(&view, &feed, 10, Some(5)).unwrap();
    assert_eq!(rows.len(), 2);
    for (row, hash) in rows.iter().zip([0, 255]) {
        assert_eq!(row.request_hash, Hash::prehashed([hash; Hash::LENGTH]));
        assert_eq!(row.providers, [feed.providers[0].clone()]);
        assert_eq!(row.feed_config_version, feed.feed_config_version);
        assert_eq!(row.slot, 10);
        let value = norito::json::to_value(row).unwrap();
        let fields = value.as_object().unwrap();
        assert_eq!(fields.len(), 4);
        for name in ["slot", "feed_config_version", "request_hash", "providers"] {
            assert!(fields.contains_key(name));
        }
    }
}

#[test]
fn never_return_a_partial_or_mislabelled_window() {
    let feed = kits::price_xor_usd().feed_config;
    let full: Storage<_, _> = (0..=MAX_WINDOWS)
        .map(|i| window(&feed, 10, u8::try_from(i).unwrap()))
        .collect();
    assert!(pending_windows(&full.view(), &feed, 10, None).is_err());
    let (key, valid) = window(&feed, 10, 0);
    let mut empty = valid.clone();
    empty.observations.clear();
    let mut stale = valid.clone();
    stale.feed_config_version.0 += 1;
    let mut wrong = valid.clone();
    wrong.observations.values_mut().next().unwrap().body.slot = 15;
    let mut switched = valid.clone();
    switched.request_hash = Hash::new(b"other request");
    for broken in [empty, stale, wrong, switched] {
        let store: Storage<_, _> = [(key.clone(), broken)].into_iter().collect();
        assert!(pending_windows(&store.view(), &feed, 10, None).is_err());
    }
    let store: Storage<_, _> = [(key, valid)].into_iter().collect();
    let mut changed = feed.clone();
    changed.providers.remove(0);
    assert!(pending_windows(&store.view(), &changed, 10, None).is_err());
}

#[test]
fn only_an_explicitly_selected_clock_extends_the_feed_json() {
    let feed = kits::price_xor_usd().feed_config;
    let legacy = norito::json::to_vec(std::slice::from_ref(&feed)).unwrap();
    let unselected = feed_row(&feed, None).unwrap();
    assert_eq!(
        norito::json::to_vec(std::slice::from_ref(&unselected)).unwrap(),
        legacy
    );
    let selected = feed_row(&feed, NonZeroU64::new(60_000)).unwrap();
    let mut value = norito::json::to_value(&selected).unwrap();
    let duration = value
        .as_object_mut()
        .unwrap()
        .remove("slot_duration_ms")
        .unwrap();
    assert_eq!(duration.as_u64(), Some(60_000));
    assert_eq!(value, norito::json::to_value(&feed).unwrap());
}

#[tokio::test]
async fn unsigned_misdirected_and_unentitled_requests_receive_no_pending_data() {
    let signer = checked_torii_test_ed25519_keypair(187, "pending read fixture");
    let caller = OracleId::new(signer.public_key().clone());
    // Listener access requires a root authenticated by genesis before checking providers.
    let app = mk_native_app_state_for_tests_with_world(world_with_account(&caller));
    let network = *app.state.network_id_ref();
    let mut builder = RouterBuilder::new(
        app.clone(),
        RouteCatalog::new(&[ROUTE]),
        EnabledFeatures::new(&["app_api"]),
    )
    .unwrap();
    builder.route(
        &ROUTE,
        catalog_get(handler).authenticated_canonical_account_body(app.clone(), 0),
    );
    let (router, manifest) = builder.finish().unwrap();
    let router = router
        .layer(axum::middleware::from_fn_with_state(
            manifest.route_index(),
            attach_matched_route_metadata,
        ))
        .layer(axum::middleware::from_fn(enforce_catalog_private_no_store))
        .with_state(app);
    let target: Uri = "/v1/soracles/feeds/price_xor_usd/pending?slot=10"
        .parse()
        .unwrap();
    let other: Uri = "/v1/soracles/feeds/price_xor_usd/pending?slot=15"
        .parse()
        .unwrap();
    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let sign =
        |uri: &Uri| signed_network_app_headers(&network, &caller, &signer, &Method::GET, uri, b"");
    for (headers, expected, code) in [
        (
            HeaderMap::new(),
            StatusCode::UNAUTHORIZED,
            "canonical_authentication_required",
        ),
        (
            sign(&other),
            StatusCode::FORBIDDEN,
            "query_validation_failed",
        ),
        (
            sign(&target),
            StatusCode::FORBIDDEN,
            "oracle_provider_required",
        ),
    ] {
        let mut request = Request::builder()
            .uri(target.clone())
            .body(Body::empty())
            .unwrap();
        request.headers_mut().extend(headers);
        request
            .extensions_mut()
            .insert(crate::loopback_connect_info());
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let error = norito::decode_from_bytes::<iroha_torii_shared::ErrorEnvelope>(&body)
            .expect("pending read refused with a typed error");
        assert_eq!(error.code(), code);
    }
}
