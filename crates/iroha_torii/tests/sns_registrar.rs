#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![cfg(feature = "app_api")]
//! Integration tests exercising the SNS registrar API surface.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt as _;
use iroha_core::{
    kiso::KisoHandle,
    kura::Kura,
    query::store::LiveQueryStore,
    sns::{self, SnsError, SnsNamespace},
    state::{State, StateTransaction, World},
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    account::{AccountAddress, AccountId},
    block::BlockHeader,
    metadata::Metadata,
    peer::PeerId,
    sns::{
        DOMAIN_NAME_SUFFIX_ID, FreezeNameRequestV1, GovernanceHookV1, NameControllerV1,
        NameRecordV1, NameSelectorV1, NameStatus, PaymentProofV1, RegisterNameRequestV1,
        RenewNameRequestV1, TransferNameRequestV1, UpdateControllersRequestV1, fixtures,
    },
};
use iroha_primitives::json::Json;
use iroha_torii::{Torii, test_utils};
use tokio::sync::broadcast;
use tower::util::ServiceExt as _;

#[path = "fixtures.rs"]
mod torii_fixtures;

#[cfg(feature = "telemetry")]
type TestMetrics = Arc<iroha_telemetry::metrics::Metrics>;
#[cfg(not(feature = "telemetry"))]
type TestMetrics = ();

fn test_router() -> (Router, Arc<State>) {
    #[cfg(feature = "telemetry")]
    let metrics = torii_fixtures::shared_metrics();
    #[cfg(not(feature = "telemetry"))]
    let metrics = ();

    test_router_with_metrics(metrics)
}

fn test_router_with_metrics(metrics: TestMetrics) -> (Router, Arc<State>) {
    #[cfg(not(feature = "telemetry"))]
    let _ = metrics;

    let cfg = test_utils::mk_minimal_root_cfg();
    let (kiso, _child) = KisoHandle::start(cfg.clone());
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let local_peer_id = PeerId::new(cfg.common.key_pair.public_key().clone());
    let mut world = World::default();
    torii_fixtures::seed_peer(&mut world, local_peer_id.clone());
    let state = Arc::new(State::new_for_testing(world, kura.clone(), query));
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let events_sender: iroha_core::EventsSender = broadcast::channel(1).0;
    let queue = Arc::new(iroha_core::queue::Queue::from_config(
        queue_cfg,
        events_sender,
    ));
    let (peers_tx, peers_rx) = tokio::sync::watch::channel(<_>::default());
    let _ = peers_tx;

    #[cfg(feature = "telemetry")]
    let telemetry = {
        use iroha_core::telemetry as core_telemetry;
        let (_mh, ts) =
            iroha_primitives::time::TimeSource::new_mock(core::time::Duration::default());
        core_telemetry::start(
            metrics,
            state.clone(),
            kura.clone(),
            queue.clone(),
            peers_rx.clone(),
            local_peer_id,
            ts,
            false,
        )
        .0
    };

    let da_receipt_signer = cfg.common.key_pair.clone();
    let torii = {
        #[cfg(feature = "telemetry")]
        {
            Torii::new(
                iroha_data_model::ChainId::from("test-chain"),
                kiso,
                cfg.torii.clone(),
                queue,
                broadcast::channel(1).0,
                LiveQueryStore::start_test(),
                kura,
                state.clone(),
                da_receipt_signer.clone(),
                iroha_torii::OnlinePeersProvider::new(peers_rx),
                telemetry,
                true,
            )
        }
        #[cfg(not(feature = "telemetry"))]
        {
            Torii::new(
                iroha_data_model::ChainId::from("test-chain"),
                kiso,
                cfg.torii.clone(),
                queue,
                broadcast::channel(1).0,
                LiveQueryStore::start_test(),
                kura,
                state.clone(),
                da_receipt_signer,
                iroha_torii::OnlinePeersProvider::new(peers_rx),
            )
        }
    };
    (torii.api_router_for_tests(), state)
}

fn sample_owner() -> AccountId {
    let public_key: PublicKey =
        "ed0120EDF6D7B52C7032D03AEC696F2068BD53101528F3C7B6081BFF05A1662D7FC245"
            .parse()
            .expect("key parses");
    AccountId::new(public_key)
}

fn secondary_owner() -> AccountId {
    let public_key: PublicKey =
        "ed0120C70416DC2D60D9AB2F0C6CED829837F1006DDED2DE794E9D5091A60663FA8C11"
            .parse()
            .expect("key parses");
    AccountId::new(public_key)
}

fn controller_for(owner: &AccountId) -> NameControllerV1 {
    let address = AccountAddress::from_account_id(owner).expect("address encode");
    NameControllerV1::account(&address)
}

const DEFAULT_SNS_LEASE_PAYMENT_AMOUNT: u64 = 500_000_000;

fn build_payment_with_amount(payer: AccountId, amount: u64) -> PaymentProofV1 {
    PaymentProofV1 {
        asset_id: "61CtjvNd9T3THAR65GsMVHr82Bjc".to_string(),
        gross_amount: amount,
        net_amount: amount,
        settlement_tx: Json::from("dummy-tx"),
        payer,
        signature: Json::from("dummy-signature"),
    }
}

fn build_payment_with(payer: AccountId) -> PaymentProofV1 {
    build_payment_with_amount(payer, DEFAULT_SNS_LEASE_PAYMENT_AMOUNT)
}

fn build_register_request_with(label: &str, owner: &AccountId) -> RegisterNameRequestV1 {
    let selector =
        NameSelectorV1::new(DOMAIN_NAME_SUFFIX_ID, domain_literal(label)).expect("selector");
    RegisterNameRequestV1 {
        selector,
        owner: owner.clone(),
        controllers: vec![controller_for(owner)],
        term_years: 1,
        pricing_class_hint: Some(0),
        payment: build_payment_with(owner.clone()),
        governance: None,
        metadata: Metadata::default(),
    }
}

fn build_register_request() -> RegisterNameRequestV1 {
    let owner = sample_owner();
    build_register_request_with("makoto", &owner)
}

// Only consensus transactions may write SNS state. Keep real ledger fixtures for
// reads and lifecycle checks, and exercise the HTTP write barrier independently.
fn apply(
    state: &State,
    mutation: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<NameRecordV1, SnsError>,
) -> Result<NameRecordV1, SnsError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap();
    let mut block = state.block(BlockHeader::new(
        1.try_into().unwrap(),
        None,
        None,
        None,
        now,
        0,
    ));
    let mut tx = block.transaction();
    let record = mutation(&mut tx)?;
    tx.apply();
    block.commit().expect("commit SNS test state");
    Ok(record)
}

async fn assert_consensus_required(
    app: &Router,
    method: &str,
    path: &str,
    op: &str,
    payload: &impl norito::json::JsonSerialize,
) {
    let body = norito::json::to_vec(payload).expect("serialize SNS request");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .method(method)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let message = std::str::from_utf8(&body).unwrap();
    assert_eq!(status, StatusCode::BAD_REQUEST, "{message}");
    assert_eq!(
        message,
        format!(
            "SNS {op} must be submitted as a consensus transaction; direct Torii WSV mutation is disabled"
        )
    );
}

fn register_name(state: &State, payload: RegisterNameRequestV1) -> NameRecordV1 {
    apply(state, |tx| sns::register_name(tx, payload)).expect("register SNS fixture")
}

fn domain_name_path(label: &str) -> String {
    format!("/v1/sns/names/domain/{}", domain_literal(label))
}

fn domain_literal(label: &str) -> String {
    format!("{label}.universal")
}

#[tokio::test]
async fn sns_register_and_fetch_round_trip() {
    let (app, state) = test_router();
    let payload = build_register_request();
    assert_consensus_required(&app, "POST", "/v1/sns/names", "register_name", &payload).await;
    let register_response = register_name(&state, payload);
    assert_eq!(
        register_response.selector.normalized_label(),
        domain_literal("makoto")
    );
    assert!(matches!(register_response.status, NameStatus::Active));

    let record_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(domain_name_path("makoto"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::OK);

    let policy_resp = app
        .oneshot(
            Request::builder()
                .uri(format!("/v1/sns/policies/{DOMAIN_NAME_SUFFIX_ID}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(policy_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn sns_registration_canonicalizes_noncanonical_domain_payload() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let payload = RegisterNameRequestV1 {
        selector: NameSelectorV1 {
            version: NameSelectorV1::VERSION,
            suffix_id: DOMAIN_NAME_SUFFIX_ID,
            label: "MiXeD.Universal".to_owned(),
        },
        owner: owner.clone(),
        controllers: vec![controller_for(&owner)],
        term_years: 1,
        pricing_class_hint: Some(0),
        payment: build_payment_with(owner),
        governance: None,
        metadata: Metadata::default(),
    };

    let register_response = register_name(&state, payload);
    assert_eq!(
        register_response.selector.normalized_label(),
        "mixed.universal"
    );
}

#[tokio::test]
async fn sns_registration_rejects_bare_domain_literal() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let payload = RegisterNameRequestV1 {
        selector: NameSelectorV1::new(DOMAIN_NAME_SUFFIX_ID, "bare-domain").expect("selector"),
        owner: owner.clone(),
        controllers: vec![controller_for(&owner)],
        term_years: 1,
        pricing_class_hint: Some(0),
        payment: build_payment_with(owner),
        governance: None,
        metadata: Metadata::default(),
    };
    let result = apply(&state, |tx| sns::register_name(tx, payload));
    assert!(matches!(result, Err(SnsError::BadRequest(_))), "{result:?}");
}

#[tokio::test]
async fn sns_registration_rejects_unknown_suffix_id() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let payload = RegisterNameRequestV1 {
        selector: NameSelectorV1 {
            version: NameSelectorV1::VERSION,
            suffix_id: 0xFFFF,
            label: "unknown".to_owned(),
        },
        owner: owner.clone(),
        controllers: vec![controller_for(&owner)],
        term_years: 1,
        pricing_class_hint: Some(0),
        payment: build_payment_with(owner),
        governance: None,
        metadata: Metadata::default(),
    };
    let result = apply(&state, |tx| sns::register_name(tx, payload));
    assert!(matches!(result, Err(SnsError::BadRequest(_))), "{result:?}");
}

#[tokio::test]
async fn sns_duplicate_registration_returns_conflict() {
    let (_, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("duplicate", &owner));

    let payload = build_register_request_with("duplicate", &owner);
    let result = apply(&state, |tx| sns::register_name(tx, payload));
    assert!(matches!(result, Err(SnsError::Conflict(_))), "{result:?}");
}

#[tokio::test]
async fn sns_fetch_rejects_bare_domain_literal() {
    let (app, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("lookupcanon", &owner));

    let record_resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/sns/names/domain/lookupcanon")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sns_fetch_missing_name_returns_not_found() {
    let (app, _) = test_router();
    let record_resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/sns/names/domain/missing.universal")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sns_fetch_accepts_noncanonical_domain_path_literal() {
    let (app, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("casepath", &owner));

    let record_resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/sns/names/domain/CASEPATH.UNIVERSAL")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::OK);
    let record: NameRecordV1 =
        norito::json::from_slice(&record_resp.into_body().collect().await.unwrap().to_bytes())
            .expect("decode record");
    assert_eq!(record.selector.normalized_label(), "casepath.universal");
}

#[tokio::test]
async fn sns_fetch_rejects_unknown_namespace() {
    let (app, _) = test_router();
    let record_resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/sns/names/not-a-namespace/casepath.universal")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sns_missing_policy_returns_not_found() {
    let (app, _) = test_router();
    let policy_resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/sns/policies/65535")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(policy_resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sns_update_controllers_rejects_empty_list() {
    let (_, state) = test_router();
    let owner = sample_owner();
    register_name(
        &state,
        build_register_request_with("emptycontrollers", &owner),
    );

    let payload = UpdateControllersRequestV1 {
        controllers: Vec::new(),
    };
    let result = apply(&state, |tx| {
        sns::update_name_controllers(
            tx,
            SnsNamespace::Domain,
            "emptycontrollers.universal",
            payload,
        )
    });
    assert!(matches!(result, Err(SnsError::BadRequest(_))), "{result:?}");
}

#[tokio::test]
async fn sns_update_controllers_missing_name_returns_not_found() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let payload = UpdateControllersRequestV1 {
        controllers: vec![controller_for(&owner)],
    };
    let result = apply(&state, |tx| {
        sns::update_name_controllers(tx, SnsNamespace::Domain, "missing.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::NotFound(_))), "{result:?}");
}

#[tokio::test]
async fn sns_renew_missing_name_returns_not_found() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let payload = RenewNameRequestV1 {
        term_years: 1,
        payment: build_payment_with(owner),
    };
    let result = apply(&state, |tx| {
        sns::renew_name(tx, SnsNamespace::Domain, "missing.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::NotFound(_))), "{result:?}");
}

#[tokio::test]
async fn sns_transfer_missing_name_returns_not_found() {
    let (_, state) = test_router();
    let payload = TransferNameRequestV1 {
        new_owner: secondary_owner(),
        governance: GovernanceHookV1 {
            proposal_id: "proposal-missing-transfer".into(),
            council_vote_hash: Json::from("council-hash"),
            dao_vote_hash: Json::from("dao-hash"),
            steward_ack: Json::from("steward-ack"),
            guardian_clearance: None,
        },
    };
    let result = apply(&state, |tx| {
        sns::transfer_name(tx, SnsNamespace::Domain, "missing.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::NotFound(_))), "{result:?}");
}

#[tokio::test]
async fn sns_freeze_missing_name_returns_not_found() {
    let (_, state) = test_router();
    let payload = FreezeNameRequestV1 {
        reason: "missing-name".into(),
        until_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .saturating_add(60_000)
            .try_into()
            .unwrap_or(u64::MAX),
        guardian_ticket: Json::from("ticket"),
    };
    let result = apply(&state, |tx| {
        sns::freeze_name(tx, SnsNamespace::Domain, "missing.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::NotFound(_))), "{result:?}");
}

#[tokio::test]
async fn sns_unfreeze_active_name_returns_conflict() {
    let (_, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("alreadyactive", &owner));

    let payload = GovernanceHookV1 {
        proposal_id: "proposal-active-unfreeze".into(),
        council_vote_hash: Json::from("council-hash"),
        dao_vote_hash: Json::from("dao-hash"),
        steward_ack: Json::from("steward-ack"),
        guardian_clearance: Some(Json::from("guardian")),
    };
    let result = apply(&state, |tx| {
        sns::unfreeze_name(tx, SnsNamespace::Domain, "alreadyactive.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::Conflict(_))), "{result:?}");
}

#[tokio::test]
async fn sns_unfreeze_missing_name_returns_not_found() {
    let (_, state) = test_router();
    let payload = GovernanceHookV1 {
        proposal_id: "proposal-missing-unfreeze".into(),
        council_vote_hash: Json::from("council-hash"),
        dao_vote_hash: Json::from("dao-hash"),
        steward_ack: Json::from("steward-ack"),
        guardian_clearance: Some(Json::from("guardian")),
    };
    let result = apply(&state, |tx| {
        sns::unfreeze_name(tx, SnsNamespace::Domain, "missing.universal", payload)
    });
    assert!(matches!(result, Err(SnsError::NotFound(_))), "{result:?}");
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sns_register_emits_status_metric() {
    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let (app, _) = test_router_with_metrics(Arc::clone(&metrics));
    let counter = metrics
        .sns_registrar_status_total
        .with_label_values(&["error", "domain"]);
    let before = counter.get();

    assert_consensus_required(
        &app,
        "POST",
        "/v1/sns/names",
        "register_name",
        &build_register_request(),
    )
    .await;
    let after = counter.get();
    assert_eq!(
        after,
        before + 1,
        "rejected registration should increment sns_registrar_status_total{{result=\"error\",suffix=\"domain\"}}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sns_renew_transfer_and_freeze_flow() {
    let (app, state) = test_router();
    let owner = sample_owner();
    let register_response = register_name(&state, build_register_request_with("flow", &owner));
    let initial_expiry = register_response.expires_at_ms;

    let renew = RenewNameRequestV1 {
        term_years: 1,
        payment: build_payment_with(owner.clone()),
    };
    assert_consensus_required(
        &app,
        "POST",
        &format!("{}/renew", domain_name_path("flow")),
        "renew_name",
        &renew,
    )
    .await;
    let renewed = apply(&state, |tx| {
        sns::renew_name(tx, SnsNamespace::Domain, "flow.universal", renew)
    })
    .expect("renew_name");
    assert!(
        renewed.expires_at_ms > initial_expiry,
        "renewal must extend expiry"
    );

    let new_owner = secondary_owner();
    let transfer = TransferNameRequestV1 {
        new_owner: new_owner.clone(),
        governance: GovernanceHookV1 {
            proposal_id: "proposal-1".into(),
            council_vote_hash: Json::from("council-hash"),
            dao_vote_hash: Json::from("dao-hash"),
            steward_ack: Json::from("steward-ack"),
            guardian_clearance: None,
        },
    };
    assert_consensus_required(
        &app,
        "POST",
        &format!("{}/transfer", domain_name_path("flow")),
        "transfer_name",
        &transfer,
    )
    .await;
    let transferred = apply(&state, |tx| {
        sns::transfer_name(tx, SnsNamespace::Domain, "flow.universal", transfer)
    })
    .expect("transfer_name");
    assert_eq!(transferred.owner, new_owner);

    let freeze_req = FreezeNameRequestV1 {
        reason: "court-order".into(),
        until_ms: transferred.expires_at_ms + 1_000,
        guardian_ticket: Json::from("ticket"),
    };
    assert_consensus_required(
        &app,
        "POST",
        &format!("{}/freeze", domain_name_path("flow")),
        "freeze_name",
        &freeze_req,
    )
    .await;
    let frozen = apply(&state, |tx| {
        sns::freeze_name(tx, SnsNamespace::Domain, "flow.universal", freeze_req)
    })
    .expect("freeze_name");
    assert!(matches!(frozen.status, NameStatus::Frozen(_)));

    let unfreeze = GovernanceHookV1 {
        proposal_id: "proposal-1".into(),
        council_vote_hash: Json::from("council-hash"),
        dao_vote_hash: Json::from("dao-hash"),
        steward_ack: Json::from("steward-ack"),
        guardian_clearance: Some(Json::from("guardian")),
    };
    assert_consensus_required(
        &app,
        "DELETE",
        &format!("{}/freeze", domain_name_path("flow")),
        "unfreeze_name",
        &unfreeze,
    )
    .await;
    let unfrozen = apply(&state, |tx| {
        sns::unfreeze_name(tx, SnsNamespace::Domain, "flow.universal", unfreeze)
    })
    .expect("unfreeze_name");
    assert!(matches!(unfrozen.status, NameStatus::Active));
    assert_eq!(unfrozen.owner, new_owner);
}

#[tokio::test]
async fn sns_transfer_rejected_while_frozen() {
    let (app, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("frozenxfer", &owner));

    let freeze_req = FreezeNameRequestV1 {
        reason: "audit".into(),
        until_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .saturating_add(60_000)
            .try_into()
            .unwrap_or(u64::MAX),
        guardian_ticket: Json::from("ticket"),
    };
    let _frozen = apply(&state, |tx| {
        sns::freeze_name(tx, SnsNamespace::Domain, "frozenxfer.universal", freeze_req)
    })
    .expect("freeze_name");
    let transfer = TransferNameRequestV1 {
        new_owner: secondary_owner(),
        governance: GovernanceHookV1 {
            proposal_id: "proposal-2".into(),
            council_vote_hash: Json::from("council-hash"),
            dao_vote_hash: Json::from("dao-hash"),
            steward_ack: Json::from("steward-ack"),
            guardian_clearance: None,
        },
    };
    let result = apply(&state, |tx| {
        sns::transfer_name(tx, SnsNamespace::Domain, "frozenxfer.universal", transfer)
    });
    assert!(matches!(result, Err(SnsError::Conflict(_))), "{result:?}");
    let record_resp = app
        .oneshot(
            Request::builder()
                .uri(domain_name_path("frozenxfer"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(record_resp.status(), StatusCode::OK);
    let record: NameRecordV1 =
        norito::json::from_slice(&record_resp.into_body().collect().await.unwrap().to_bytes())
            .expect("decode record");
    assert!(
        matches!(record.status, NameStatus::Frozen(_)),
        "record should stay frozen after transfer attempt"
    );
}

#[tokio::test]
async fn sns_reserved_label_requires_steward() {
    let (_, state) = test_router();
    let reserved_owner = sample_owner();
    let reserved_attempt = build_register_request_with("treasury", &reserved_owner);
    let result = apply(&state, |tx| sns::register_name(tx, reserved_attempt));
    assert!(matches!(result, Err(SnsError::Conflict(_))), "{result:?}");
    let steward = fixtures::steward_account();
    let success = register_name(&state, build_register_request_with("treasury", &steward));
    assert_eq!(success.owner, steward);
}

#[tokio::test]
async fn sns_update_controllers_round_trip() {
    let (app, state) = test_router();
    let owner = sample_owner();
    register_name(&state, build_register_request_with("controllers", &owner));
    let secondary = secondary_owner();
    let payload = UpdateControllersRequestV1 {
        controllers: vec![controller_for(&owner), controller_for(&secondary)],
    };
    assert_consensus_required(
        &app,
        "POST",
        &format!("{}/controllers", domain_name_path("controllers")),
        "update_name_controllers",
        &payload,
    )
    .await;
    let updated = apply(&state, |tx| {
        sns::update_name_controllers(
            tx,
            SnsNamespace::Domain,
            "controllers.universal",
            payload.clone(),
        )
    })
    .expect("update_name_controllers");
    assert_eq!(updated.controllers, payload.controllers);
}

#[tokio::test]
async fn sns_registration_rejects_insufficient_payment() {
    let (_, state) = test_router();
    let owner = sample_owner();
    let mut payload = build_register_request_with("underpay", &owner);
    payload.payment = build_payment_with_amount(owner.clone(), 1);
    let result = apply(&state, |tx| sns::register_name(tx, payload));
    assert!(matches!(result, Err(SnsError::BadRequest(_))), "{result:?}");
}
