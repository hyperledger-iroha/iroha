//! Certificates of a committee that votes with ML-DSA-65, read with the default memory limits.
//!
//! The keys, proofs of possession and votes of such a committee make a certificate many times
//! longer than one with BLS votes. At an epoch boundary it names a committee three times instead of
//! once. A test chain has exactly four seats, and with these votes it crosses no boundary. So the
//! tests serve an ordinary certificate, and once more with less memory: with the part of the
//! default limits that its length is of the longer one.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use axum::{Router, body::Body, http::Request};
use iroha_core::sumeragi::{
    finality::{outbound::test_support::certify, read_commit_certificate},
    test_chain::CertifiedTestChain,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::parameter::{
    Parameter,
    sccp_outbound_seats::{SccpOutboundSeatV1, custom_parameter},
};
use iroha_model_base::{chain::ChainId, peer::PeerId};
use iroha_sccp::{api::SccpCertificateV1, v1::finality::verify_certificate};
use tower::ServiceExt as _;

use super::*;
use crate::tests_runtime_handlers::{RuntimeApiRouterFixture, mk_app_state_for_tests};

const CHAIN: &str = "sccp-ml-dsa-certificates";
const TIP: u64 = 3;
/// The only committee size of a test chain.
const SEATS: u8 = 4;
/// Key and proof of possession of one seat.
const SEAT_BYTES: usize = 1_952 + 3_309;
/// More than the other fields of an epoch boundary take: its terms, the election policy and a
/// beacon pulse.
const BOUNDARY_FIELDS: usize = 4 * 1_024;

/// A chain of ML-DSA-65 validators whose blocks all have their outbound certificates.
// The genesis is built outside the async frame of a test.
#[inline(never)]
fn certified_chain() -> (Box<CertifiedTestChain>, tempfile::TempDir) {
    let keys = |first: u8, algorithm| {
        (first..first + SEATS)
            .map(|seed| KeyPair::try_from_seed(vec![seed; 32], algorithm).unwrap())
            .collect::<Vec<_>>()
    };
    let voters = keys(0xA1, Algorithm::MlDsa);
    let outbound = keys(0x41, Algorithm::BlsNormal);
    let peers = voters
        .iter()
        .map(|voter| PeerId::new(voter.public_key().clone()))
        .collect::<Vec<_>>();
    let rows = peers
        .iter()
        .zip(&outbound)
        .map(|(peer, key)| SccpOutboundSeatV1::new(peer.clone(), key).unwrap())
        .collect();
    let (mut config, _) = crate::sccp::tests::native_genesis(&peers);
    config.chain_id = ChainId::from(CHAIN);
    config.validator_keys = Some(voters.clone());
    config
        .genesis_parameters
        .push(Parameter::Custom(custom_parameter(rows).unwrap()));
    let mut chain =
        Box::new(CertifiedTestChain::start(config).expect("genesis of ML-DSA-65 validators"));
    for height in 2..=TIP {
        chain.commit_at(height * 1_000, Vec::new());
    }
    assert_eq!(chain.height(), TIP);
    let folder = tempfile::tempdir().unwrap();
    let seats = voters
        .iter()
        .map(|voter| voter.public_key().clone())
        .zip(outbound)
        .collect::<Vec<_>>();
    certify(&chain, &seats, folder.path()).expect("every block gets its certificate");
    (chain, folder)
}

/// Length of the certificate parts that the reader checks.
fn certificate_bytes(chain: &CertifiedTestChain) -> usize {
    let view = chain.state().view();
    let original = read_commit_certificate(
        &view,
        NonZeroU64::new(TIP).unwrap(),
        &iroha_allocation::AllocationBudget::new(1 << 30),
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let raw = original.certificate();
    raw.consensus_header.len() + raw.commit_qc.len() + raw.result_preimage.len()
}

/// The part of `bytes` that the ordinary certificate of `chain` may use if `bytes` have to hold
/// the one of an epoch boundary, which also names the next and the prepared committee.
///
/// What a reader needs has a fixed part and a part that grows with the length of the certificate.
/// So a reader that manages with this part manages with `bytes` at the boundary.
fn ordinary_part(chain: &CertifiedTestChain, bytes: usize) -> usize {
    let ordinary = certificate_bytes(chain);
    let boundary = ordinary + 2 * usize::from(SEATS) * SEAT_BYTES + BOUNDARY_FIELDS;
    bytes * ordinary / boundary
}

/// An app with the default limits that reads `chain`.
fn app_over(chain: &CertifiedTestChain) -> SharedAppState {
    let mut app = mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    app
}

/// The certificate in a successful answer, as a destination accepts it.
async fn accepted(chain: &CertifiedTestChain, response: Response) -> SccpCertificateV1 {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let certificate: SccpCertificateV1 = norito::decode_from_bytes(&bytes).unwrap();
    let verified = verify_certificate(
        &chain.instance().0,
        &certificate.qc,
        &certificate.header,
        &certificate.aggregate_signature,
        &certificate.committee,
    )
    .expect("a destination accepts the certificate");
    assert_eq!(
        verified.result,
        chain.committed(certificate.height).result().0
    );
    certificate
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_limits_serve_the_certificates_of_ml_dsa_committees() {
    use iroha_config::{base::util::Bytes, parameters::defaults::torii as defaults};

    let (chain, _folder) = certified_chain();
    let fixture = RuntimeApiRouterFixture::with_configured_runtime(
        CHAIN,
        Arc::clone(chain.kura()),
        Arc::clone(chain.state()),
        crate::ToriiRuntimeDeps::new(
            crate::build_identity_test_fixture::build_identity(),
            crate::routing::MaybeTelemetry::disabled(),
        ),
        |config| {
            let torii = &config.torii;
            assert_eq!(
                [
                    torii.query_fanout_max_working_set_bytes,
                    torii.query_fanout_max_retained_bytes,
                    torii.finality_max_working_set_bytes,
                ]
                .map(Bytes::get),
                [
                    defaults::QUERY_FANOUT_MAX_WORKING_SET_BYTES,
                    defaults::QUERY_FANOUT_MAX_RETAINED_BYTES,
                    defaults::FINALITY_MAX_WORKING_SET_BYTES,
                ]
                .map(Bytes::get)
            );
        },
    );
    for (selector, height) in [("2", 2), ("3", TIP), ("latest", TIP)] {
        let request = Request::builder()
            .uri(sccp::FINALITY.path().replace("{height}", selector))
            .header(header::ACCEPT, crate::utils::NORITO_MIME_TYPE)
            .body(Body::empty())
            .unwrap();
        let response = fixture.router.router().oneshot(request).await.unwrap();
        let certificate = accepted(&chain, response).await;
        assert_eq!(certificate.height, height, "{selector}");
        assert_eq!(certificate.committee.len(), usize::from(SEATS));
    }
    fixture.router.shutdown().await;
}

/// Answer `selection` behind the routed-read admission of `descriptor`.
async fn routed(
    app: &SharedAppState,
    descriptor: RouteDescriptor,
    uri: &str,
    selection: Selection,
) -> Response {
    let handler = {
        let app = app.clone();
        move |headers: HeaderMap| {
            let app = app.clone();
            async move {
                serve(
                    app,
                    selection,
                    Instant::now() + Duration::from_secs(30),
                    headers,
                    "127.0.0.1:1234".parse().unwrap(),
                )
                .await
                .unwrap_or_else(axum::response::IntoResponse::into_response)
            }
        }
    };
    Router::new()
        .route(descriptor.path(), axum::routing::get(handler))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            crate::enforce_app_routed_read_http_admission,
        ))
        .layer(axum::middleware::from_fn(
            move |mut request: Request<Body>, next: axum::middleware::Next| async move {
                request
                    .extensions_mut()
                    .insert(crate::MatchedRouteMetadata::from_descriptor(descriptor));
                next.run(request).await
            },
        ))
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(header::ACCEPT, crate::utils::NORITO_MIME_TYPE)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

/// Message and control proofs arrive with an owner of the routed-read admission, which the
/// native admission never replaces. One of these owners must hold the certificate.
async fn serve_routed_proofs(app: &SharedAppState, chain: &CertifiedTestChain) {
    for (descriptor, uri) in [
        (sccp::MESSAGE_PROOF, "/v1/sccp/messages/00/proof"),
        (
            sccp::CONTROL_PROOF,
            "/v1/sccp/controls/ton-testnet/1/1/proof",
        ),
    ] {
        let selection = Selection::Finality(NonZeroU64::new(TIP));
        let response = routed(app, descriptor, uri, selection).await;
        assert_eq!(accepted(chain, response).await.height, TIP);
        let pool = &app.query_fanout_inflight;
        assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routed_proofs_get_an_owner_that_holds_an_ml_dsa_certificate() {
    let (chain, _folder) = certified_chain();
    serve_routed_proofs(&app_over(&chain), &chain).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_limits_hold_the_certificate_of_an_epoch_boundary() {
    let (chain, _folder) = certified_chain();
    let mut app = app_over(&chain);

    // Finality and rotation answers reserve from the frame corridor of their own owner.
    let corridor = crate::QueryFanoutMemoryEnvelope::for_native_finality(
        app.finality_working_set_bytes,
        app.torii_proxy_max_response_bytes,
    )
    .unwrap()
    .route_body_bytes;
    let stop = AtomicBool::new(false);
    let certificate = read::finality(
        &chain.state().view(),
        NonZeroU64::new(TIP),
        &iroha_allocation::AllocationBudget::new(ordinary_part(&chain, corridor)),
        SccpNativeReadControl {
            deadline: Instant::now() + Duration::from_secs(30),
            stop: &stop,
        },
    )
    .unwrap();
    assert_eq!(certificate.data().height, TIP);

    // Every limit of a routed-read owner is a fixed share of what exceeds its overhead.
    let fixed = crate::query_fanout_fixed_overhead_bytes().unwrap();
    let part = fixed + ordinary_part(&chain, app.finality_working_set_bytes - fixed);
    assert!(
        part > app.query_fanout_working_set_bytes,
        "the ordinary working set must not take the place of this part"
    );
    Arc::get_mut(&mut app).unwrap().finality_working_set_bytes = part;
    serve_routed_proofs(&app, &chain).await;
}

#[test]
fn every_answer_with_a_certificate_asks_for_the_finality_working_set() {
    let height = NonZeroU64::new(2).unwrap();
    let at = SccpNativeProofAt::Latest;
    for (selection, reads) in [
        (Selection::Anchor(height), true),
        (Selection::Finality(None), true),
        (Selection::Finality(Some(height)), true),
        (Selection::Message { id: [1; 32], at }, true),
        (
            Selection::Control {
                network: SccpNetworkV1::TonTestnet,
                revision: 1,
                nonce: 1,
                at,
            },
            true,
        ),
        (Selection::Rotations { after: 1, limit: 1 }, true),
        (Selection::Capabilities, false),
        (Selection::FastPause, false),
        (Selection::Committee(None), false),
    ] {
        assert_eq!(selection.reads_certificates(), reads, "{selection:?}");
    }
}
