//! One hermetic native fetch. The fixture peer accepts only the signed metadata request
//! and its one exact chunk on loopback. No production server or external endpoint is used.

use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::{Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use iroha_core::query::provider_ingest_source::authorize_provider_source_v1;
use iroha_crypto::Signature;
use iroha_data_model::sorafs::publication::SorafsAssignedSourceRequestV1;
use sorafs_car::{
    CarBuildPlan, CarWriter, compute_chunk_plan_digest_sha3, compute_por_root,
    publisher::{ProviderSourceResponseV1, PublisherSourceHeaderV1, PublisherSourceUploadV1},
};
use sorafs_manifest::{BLAKE3_256_MULTIHASH_CODE, DagCodecId, ManifestBuilder, ManifestV1};
use sorafs_node::{
    FinalizedProviderIngestAuthorizationV1, NodeHandle, ProviderIngestAuthenticatedSourceFetchV1,
    ProviderIngestLocalStorageV1, ProviderIngestSourceRequestV1, config::StorageConfig,
};
use std::convert::Infallible;
use tokio::net::TcpListener;

use crate::sorafs_provider_ingest_runtime::native_software::native_ingest_for_testing;

const PAYLOAD: &[u8] = b"One intact SoraFS replica restores another provider's lost copy.";

pub(super) fn material(epoch: u64) -> (ManifestV1, CarBuildPlan) {
    let plan = CarBuildPlan::single_file(PAYLOAD).unwrap();
    let car = CarWriter::new(&plan, PAYLOAD)
        .unwrap()
        .write_to(std::io::sink())
        .unwrap();
    let manifest = ManifestBuilder::new()
        .root_cid(car.root_cids[0].clone())
        .dag_codec(DagCodecId(car.dag_codec))
        .chunking_from_profile(plan.chunk_profile, BLAKE3_256_MULTIHASH_CODE)
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(compute_por_root(PAYLOAD, &plan).unwrap())
        .content_length(plan.content_length)
        .car_digest(*car.car_archive_digest.as_bytes())
        .car_size(car.car_size)
        .pin_policy(sorafs_manifest::PinPolicy {
            min_replicas: 2,
            retention_epoch: epoch + 95_000,
            ..Default::default()
        })
        .build()
        .unwrap();
    (manifest, plan)
}

async fn respond(
    request: Request<Incoming>,
    state: &State,
    expected: SorafsAssignedSourceRequestV1,
    frame: &ProviderSourceResponseV1,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    assert_eq!(parts.method, hyper::Method::POST);
    assert_eq!(parts.uri.path(), "/v1/sorafs/provider/source");
    assert_eq!(parts.headers["content-type"], "application/x-norito");
    let body = Limited::new(body, 4096).collect().await.unwrap().to_bytes();
    let wire: SorafsAssignedSourceRequestV1 = norito::decode_canonical(&body).unwrap();
    assert_eq!(wire, expected);
    let timestamp = parts.headers["x-iroha-timestamp-ms"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let nonce = parts.headers["x-iroha-nonce"].to_str().unwrap();
    let message = iroha_torii::canonical_network_request_signature_message(
        state.network_id_ref(),
        &parts.method,
        &parts.uri,
        &body,
        timestamp,
        nonce,
    )
    .unwrap();
    let sig = STANDARD
        .decode(parts.headers["x-iroha-signature"].as_bytes())
        .unwrap();
    let signer = key(4);
    assert_eq!(
        parts.headers["x-iroha-account"],
        account(4).to_canonical_hex().unwrap()
    );
    assert_eq!(
        parts.headers["x-iroha-public-key"],
        iroha::client::canonical_request_public_key_header_value(signer.public_key()).unwrap()
    );
    Signature::from_bytes(&sig)
        .verify(signer.public_key(), &message)
        .unwrap();
    authorize_provider_source_v1(
        &state.view(),
        &account(4),
        &wire,
        wall_ms().unwrap() / 1_000,
    )
    .unwrap();
    Ok(Response::builder()
        .header("content-type", "application/x-norito")
        .body(Full::new(Bytes::from(
            norito::encode_canonical(frame).unwrap(),
        )))
        .unwrap())
}

async fn serve(
    listener: TcpListener,
    state: Arc<State>,
    mut expected: SorafsAssignedSourceRequestV1,
    header: PublisherSourceHeaderV1,
) {
    for frame in [
        ProviderSourceResponseV1::Metadata(header),
        ProviderSourceResponseV1::Chunks(vec![PublisherSourceUploadV1 {
            index: 0,
            bytes: PAYLOAD.to_vec(),
        }]),
    ] {
        let (socket, _) = listener.accept().await.unwrap();
        let service = service_fn(|request| respond(request, &state, expected, &frame));
        http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(socket), service)
            .await
            .unwrap();
        expected.chunk_index = Some(0);
    }
}

/// Reopen the spare without a source and hold its storage through certified completion.
pub(super) fn pull(
    chain: &CertifiedTestChain,
    expected: SorafsAssignedSourceRequestV1,
    epoch: u64,
) -> (NodeHandle, tempfile::TempDir) {
    let (manifest, plan) = material(epoch);
    assert_eq!(
        *manifest.digest().unwrap().as_bytes(),
        expected.manifest_digest
    );
    let header = PublisherSourceHeaderV1::new(
        expected.target_provider,
        expected.order_id,
        expected.assignment_revision,
        &manifest,
        &plan,
    )
    .unwrap();
    let authorization = {
        let view = chain.state().view();
        let pin = view
            .world()
            .pin_manifests()
            .get(&ManifestDigest::new(expected.manifest_digest))
            .unwrap();
        FinalizedProviderIngestAuthorizationV1::from_finalized_state(
            expected.floor_height,
            expected.floor_block_hash,
            expected.target_provider,
            expected.order_id,
            expected.manifest_digest,
            pin.root_cid.as_bytes().to_vec(),
            pin.chunker.to_handle(),
            pin.chunk_digest_sha3_256,
            pin.por_root,
            pin.content_length,
        )
        .unwrap()
    };
    let spare = ProviderId::new(expected.target_provider);
    let state = Arc::clone(chain.state());
    let dir = tempfile::tempdir().unwrap();
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(spare))
        .data_dir(dir.path().canonicalize().unwrap().join("spare"))
        .build();
    let node = NodeHandle::try_new(config.clone()).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}/", listener.local_addr().unwrap());
            let task = tokio::spawn(serve(listener, Arc::clone(&state), expected, header));
            let (source, storage) = native_ingest_for_testing(
                Arc::clone(&state),
                node,
                spare,
                key(4),
                [(hex::encode(expected.source_provider), origin)].into(),
            );
            assert!(
                storage
                    .verify_existing(authorization.clone(), None)
                    .await
                    .unwrap()
                    .is_none()
            );
            let peers = source.recovery_sources(authorization.clone()).await;
            assert_eq!(peers, [expected.source_provider]);
            let request =
                ProviderIngestSourceRequestV1::new(authorization.clone(), peers, None).unwrap();
            let fetched = source.fetch(request).await.unwrap();
            let stored = storage
                .store(authorization.clone(), None, fetched)
                .await
                .unwrap();
            assert_eq!(stored.manifest_id(), hex::encode(expected.manifest_digest));
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
            drop(source);
            drop(storage);

            // Lose the live writer and all peer connections before signing. A fresh
            // adapter with no configured origins must recover the same local receipt.
            let node = NodeHandle::try_new(config).unwrap();
            let (_, storage) =
                native_ingest_for_testing(state, node.clone(), spare, key(4), Default::default());
            assert_eq!(
                storage
                    .verify_existing(authorization, None)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(&stored)
            );
            assert_eq!(
                node.storage()
                    .unwrap()
                    .read_chunk_run(stored.manifest_id(), 0, 1, usize::MAX)
                    .unwrap()
                    .unwrap()
                    .concat(),
                PAYLOAD
            );
            (node, dir)
        })
}
