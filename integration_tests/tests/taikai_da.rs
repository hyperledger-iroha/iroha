//! Four peers commit an ordinary fee-bearing stream opening. Exercise live
//! custody and rejection paths without installing a privileged DA producer.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use blake3::hash as blake3_hash;
use eyre::{Result, WrapErr as _, eyre};
use integration_tests::sandbox::{SerializedNetwork, start_network_async_or_skip};
use iroha_config::parameters::actual::DaReplicationPolicy;
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair, PublicKey, SignatureOf};
use iroha_data_model::{
    Level,
    asset::AssetId,
    block::consensus::NexusFeeSettlementV1,
    da::{
        ingest::{
            DaIngestReceipt, DaIngestRequest, DaIngestRequestIntentV1, DaPinScopeAuthorizationV1,
            DaPinScopeProposalV1,
        },
        manifest::{ChunkRole, DaManifestV1},
        pin_intent::DaPinIntent,
        types::{
            BlobClass, BlobCodec, BlobDigest, Compression, DaRentPolicyV1, ErasureProfile,
            ExtraMetadata, GovernanceTag, MetadataEntry, MetadataVisibility, RetentionPolicy,
        },
    },
    isi::{Log, SetParameter},
    nexus::FeeDebitSource,
    parameter::Parameter,
    query::asset::prelude::FindAssetById,
    sorafs::pin_registry::StorageClass,
    taikai::{
        TaikaiAvailabilityClass, TaikaiRenditionRouteV1, TaikaiRoutingManifestV1,
        TaikaiSegmentEnvelopeV1, TaikaiSegmentSigningBodyV1, TaikaiSegmentSigningManifestV1,
        TaikaiSegmentWindow, TaikaiStreamBindingV1,
    },
    transaction::FeePaymentIntent,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_model_base::{metadata::Metadata, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer, read_on_dedicated_thread};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use iroha_torii_shared::da::upload::{
    DaUploadAction, DaUploadDescriptor, DaUploadPart, DaUploadProgress, DaUploadRequest,
};
use norito::json;
use reqwest::{Client, Response, StatusCode};
use sorafs_car::taikai_publication::prepare_publication;
use std::{
    borrow::Cow,
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const META_EVENT_ID: &str = "taikai.event_id";
const META_STREAM_ID: &str = "taikai.stream_id";
const META_RENDITION_ID: &str = "taikai.rendition_id";
const META_TRACK_KIND: &str = "taikai.track.kind";
const META_TRACK_CODEC: &str = "taikai.track.codec";
const META_TRACK_BITRATE: &str = "taikai.track.bitrate_kbps";
const META_TRACK_RESOLUTION: &str = "taikai.track.resolution";
const META_TRACK_AUDIO_LAYOUT: &str = "taikai.track.audio_layout";
const META_SEGMENT_SEQUENCE: &str = "taikai.segment.sequence";
const META_SEGMENT_START: &str = "taikai.segment.start_pts";
const META_SEGMENT_DURATION: &str = "taikai.segment.duration";
const META_WALLCLOCK_MS: &str = "taikai.wallclock_unix_ms";
const META_TAIKAI_INGEST_LATENCY_MS: &str = "taikai.instrumentation.ingest_latency_ms";
const META_TAIKAI_LIVE_EDGE_DRIFT_MS: &str = "taikai.instrumentation.live_edge_drift_ms";
const META_TAIKAI_INGEST_NODE_ID: &str = "taikai.instrumentation.ingest_node_id";
const META_SSM: &str = "taikai.ssm";
const META_STREAM_TRANSACTION: &str = "taikai.stream_transaction";
const TEST_RESOLUTION: &str = "1920x1080";
const TEST_PAYLOAD: &[u8] = b"taikai-da-segment-fixture";

fn receipt_operator() -> Result<KeyPair> {
    Ok(KeyPair::try_from_seed(
        b"Taikai test network receipt operator".to_vec(),
        Algorithm::Ed25519,
    )?)
}

fn streaming_network() -> Result<NetworkBuilder> {
    // The opening burns exactly one unit, independent of encoded size and gas.
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = BOB_ID.clone();
    fees.base_fee = Quantity::one();
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    // Torii's receipt signer is a distinct key from either consensus or HTTP auth.
    let operator = receipt_operator()?;
    let private_key =
        ExposedPrivateKey(operator.private_key().clone()).try_to_multihash_string()?;
    Ok(NetworkBuilder::new()
        .with_peers(4)
        .with_npos_consensus()
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()?,
        )))
        .with_config_layer(move |layer| {
            // Use the default peer-relative DA paths so each Torii owns its
            // own replay cursor and media store, even on a single host.
            layer
                .write(
                    ["torii", "receipt_public_key"],
                    operator.public_key().to_string(),
                )
                .write(["torii", "receipt_private_key"], private_key);
        }))
}

async fn open_stream(network: &Network) -> Result<(TaikaiStreamBindingV1, u64)> {
    network.ensure_blocks(1).await?;
    let client = network.client();
    let (hash, height) = read_on_dedicated_thread(move || {
        let mut metadata = Metadata::default();
        metadata.insert(META_EVENT_ID.parse()?, "demo-event");
        metadata.insert(META_STREAM_ID.parse()?, "demo-stream");
        metadata.insert("taikai.lane_id".parse()?, LaneId::SINGLE.as_u32());
        // The blocking account client quotes the fee, signs the returned intent and waits for Applied.
        let hash = client.submit_with_metadata(
            Log::new(Level::INFO, "Taikai stream opened".to_owned()),
            FeePaymentIntent::authority(Vec::new(), None),
            metadata,
        )?;
        let source = iroha_core::tx::external_entrypoint_hash_from_signed_hash(hash);
        let proof = client.client().get_explorer_transaction_proof(source)?;
        let output = proof
            .transaction
            .output
            .network()
            .ok_or_else(|| eyre!("stream opening has no network output"))?;
        assert!(output.result.0.is_ok());
        let receipt = output
            .result
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("stream opening omitted its Nexus receipt"))?;
        receipt
            .validate_for_network_input(&proof.transaction.entrypoint, proof.block_height)
            .map_err(|reason| eyre!("invalid opening fee receipt: {reason}"))?;
        assert_eq!(
            receipt.debit_source,
            FeeDebitSource::Account(ALICE_ID.clone())
        );
        assert_eq!(receipt.fee_amount, Quantity::one());
        assert_eq!(receipt.settlement, NexusFeeSettlementV1::Burn);
        Ok((hash, proof.block_height))
    })
    .await?;
    network.ensure_blocks(height).await?;
    Ok((TaikaiStreamBindingV1::new(hash), height))
}

#[derive(Debug, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct PublicationResult {
    status: String,
    duplicate: bool,
    receipt: Option<DaIngestReceipt>,
    pin_scope: Option<DaPinScopeProposalV1>,
}

async fn post_valid(peer: &NetworkPeer, request: &DaIngestRequest) -> Result<PublicationResult> {
    publication_result(post_da(peer, "/v1/da/ingest", json::to_vec(request)?).await?).await
}

async fn publication_result(response: Response) -> Result<PublicationResult> {
    let status = response.status();
    let bytes = response.bytes().await?;
    assert!(
        status.is_success(),
        "Taikai publication failed with {status}: {}",
        String::from_utf8_lossy(&bytes)
    );
    Ok(json::from_slice(&bytes)?)
}

async fn resume_published_upload(
    network: &Network,
    request: &DaIngestRequest,
    uncommitted: TaikaiStreamBindingV1,
) -> Result<PublicationResult> {
    let upload = DaUploadDescriptor {
        network_id: request.network_id,
        lane_id: request.lane_id,
        epoch: request.epoch,
        stream_transaction: DaUploadDescriptor::stream_for_request(request)
            .map_err(eyre::Report::msg)?,
        wire_bytes: request.payload.len() as u64,
        wire_hash: BlobDigest::from_hash(blake3_hash(&request.payload)),
    };
    let send = |upload, action| async move {
        post_da(
            &network.peers()[0],
            "/v1/da/ingest/parts",
            json::to_vec(&DaUploadRequest { upload, action })?,
        )
        .await
    };
    // A matching epoch cannot substitute for payment, even before any part lands.
    let other = DaUploadDescriptor {
        stream_transaction: Some(uncommitted.transaction_hash),
        ..upload
    };
    let refused = send(other, DaUploadAction::Begin).await?;
    assert_eq!(refused.status(), StatusCode::TOO_EARLY);
    assert!(
        refused
            .text()
            .await?
            .contains("stream transaction is not committed")
    );
    let part = DaUploadPart {
        index: 0,
        bytes_b64: STANDARD.encode(&request.payload),
    };
    for (action, expected) in [
        (DaUploadAction::Begin, 0),
        (DaUploadAction::Put(part), 1),
        (DaUploadAction::Begin, 1),
    ] {
        let response = send(upload, action).await?.error_for_status()?;
        let progress: DaUploadProgress = json::from_slice(&response.bytes().await?)?;
        assert_eq!(progress.next_part, expected);
    }
    let mut metadata = request.clone();
    metadata.payload.clear();
    let finish = DaUploadAction::Finish(Box::new(metadata));
    let refused = send(other, finish.clone()).await?;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(
        refused
            .text()
            .await?
            .contains("DA upload and signed stream differ")
    );
    publication_result(send(upload, finish).await?).await
}

fn sign_segment(
    request: &mut DaIngestRequest,
    stream: TaikaiStreamBindingV1,
) -> Result<TaikaiSegmentEnvelopeV1> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let (manifest, envelope) =
        prepare_publication(request, now / 1000, &DaRentPolicyV1::default())?;
    let body = TaikaiSegmentSigningBodyV1::new(
        BlobDigest::from_hash(blake3_hash(&norito::to_bytes(&envelope)?)),
        envelope.ingest.manifest_hash,
        envelope.ingest.car.car_digest,
        envelope.segment_sequence,
        request.owner.clone(),
        ALICE_KEYPAIR.public_key().clone(),
        now,
        stream,
    );
    let signature = SignatureOf::try_new(ALICE_KEYPAIR.private_key(), &body)?;
    let ssm = TaikaiSegmentSigningManifestV1::new(body, signature);
    request
        .metadata
        .items
        .push(metadata_bytes(META_SSM, norito::to_bytes(&ssm)?));
    request.norito_manifest = Some(norito::to_bytes(&manifest)?);
    request.signatures.clear();
    request.try_add_signature(&ALICE_KEYPAIR)?;
    Ok(envelope)
}

#[tokio::test]
async fn taikai_paid_stream_publication_is_authenticated_and_idempotent() -> Result<()> {
    let builder = streaming_network()?;
    // Keep the publication poll frame out of synchronous genesis validation.
    let Some(network) =
        Box::pin(start_network_async_or_skip(builder, "taikai_paid_stream")).await?
    else {
        return Ok(());
    };
    Box::pin(exercise_paid_stream(network)).await
}

async fn exercise_paid_stream(network: SerializedNetwork) -> Result<()> {
    let (stream, _) = open_stream(&network).await?;
    reject_invalid_metadata(&network, stream).await?;
    let request = build_taikai_request(&network, stream, 0, base_taikai_metadata(0));
    let mut missing = request.clone();
    missing
        .metadata
        .items
        .retain(|entry| entry.key != META_STREAM_TRANSACTION);
    missing.signatures.clear();
    missing.try_add_signature(&ALICE_KEYPAIR)?;
    let response = post_ingest(&network, &missing).await?;
    let status = response.status();
    let error = response.text().await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(error.contains(META_STREAM_TRANSACTION), "{error}");

    // The opening scopes the event. A valid HTTP and request signature
    // cannot reuse it on another stream, even from the same account.
    let mut wrong_scope = request.clone();
    wrong_scope
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == META_STREAM_ID)
        .expect("fixture stream")
        .value = b"other-stream".to_vec();
    wrong_scope.signatures.clear();
    wrong_scope.try_add_signature(&ALICE_KEYPAIR)?;
    assert_eq!(
        post_ingest(&network, &wrong_scope).await?.status(),
        StatusCode::FORBIDDEN
    );

    // The epoch is only a replay partition. A different full hash with
    // the same prefix must be refused before consuming DA sequence zero.
    let mut hash = *stream.transaction_hash.as_ref();
    hash[12] ^= 1;
    let different = TaikaiStreamBindingV1::new(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(hash),
    ));
    assert_eq!(different.epoch(), stream.epoch());
    let mut wrong_signing_reference = request.clone();
    sign_segment(&mut wrong_signing_reference, different)?;
    let rejected = post_ingest(&network, &wrong_signing_reference).await?;
    let status = rejected.status();
    let reason = rejected.text().await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "{reason}");
    assert!(
        reason.contains("SSM does not identify the paid stream"),
        "{reason}"
    );

    // Both fragments share the one paid opening. Replaying the first
    // after the second must return its original receipt.
    let (first, original) = publish_and_retry(&network, request, stream, different).await?;
    let next = build_taikai_request(&network, stream, 1, base_taikai_metadata(1));
    let (_, second) = publish_and_retry(&network, next, stream, different).await?;
    assert_ne!(original.manifest_hash, second.manifest_hash);
    let replay = post_valid(&network.peers()[0], &first).await?;
    assert_eq!(replay.status, "published");
    assert!(replay.duplicate);
    assert_eq!(replay.receipt, Some(original));
    network.shutdown_and_release().await;
    Ok(())
}

async fn publish_and_retry(
    network: &Network,
    mut request: DaIngestRequest,
    stream: TaikaiStreamBindingV1,
    different: TaikaiStreamBindingV1,
) -> Result<(DaIngestRequest, DaIngestReceipt)> {
    sign_segment(&mut request, stream)?;
    let (request, receipt, scope) = confirm_live_fragment(network, request).await?;
    let resumed = resume_published_upload(network, &request, different).await?;
    assert_eq!(resumed.status, "published");
    assert!(resumed.duplicate);
    assert_eq!(resumed.pin_scope, Some(scope));
    assert_eq!(resumed.receipt.as_ref(), Some(&receipt));
    Ok((request, receipt))
}

// One aligned fragment per rendition closes a real routing checkpoint. The
// DA nonce advances across both renditions while the media sequence is shared.
fn live_pair(
    network: &Network,
    stream: TaikaiStreamBindingV1,
    sequence: u64,
    configure: impl Fn(&mut DaIngestRequest),
) -> Result<[DaIngestRequest; 2]> {
    let fragment = |index: u64| -> Result<_> {
        let mut metadata = base_taikai_metadata(sequence);
        for item in &mut metadata {
            match item.key.as_str() {
                META_SEGMENT_SEQUENCE => item.value = sequence.to_string().into_bytes(),
                META_RENDITION_ID if index == 1 => item.value = b"720p".to_vec(),
                META_TRACK_RESOLUTION if index == 1 => item.value = b"1280x720".to_vec(),
                META_TRACK_BITRATE if index == 1 => item.value = b"2000".to_vec(),
                _ => {}
            }
        }
        let mut request = build_taikai_request(network, stream, sequence * 2 + index, metadata);
        configure(&mut request);
        let envelope = sign_segment(&mut request, stream)?;
        Ok((request, envelope))
    };
    let (first, main) = fragment(0)?;
    let (mut second, low) = fragment(1)?;
    let window = TaikaiSegmentWindow::new(sequence, sequence);
    let routing = TaikaiRoutingManifestV1 {
        version: TaikaiRoutingManifestV1::VERSION,
        event_id: main.event_id.clone(),
        stream_id: main.stream_id.clone(),
        segment_window: window,
        renditions: [main, low]
            .into_iter()
            .map(|envelope| TaikaiRenditionRouteV1 {
                rendition_id: envelope.rendition_id,
                latest_manifest_hash: envelope.ingest.manifest_hash,
                latest_car: envelope.ingest.car,
                availability_class: TaikaiAvailabilityClass::Hot,
                ssm_range: window,
            })
            .collect(),
        alias_binding: stream.alias_binding(),
    };
    routing.validate()?;
    second
        .metadata
        .items
        .push(metadata_bytes("taikai.trm", norito::to_bytes(&routing)?));
    second.signatures.clear();
    second.try_add_signature(&ALICE_KEYPAIR)?;
    Ok([first, second])
}

// A valid signature over just the closing rendition cannot discard the
// other rendition that was pinned first. The complete checkpoint must
// still be able to use the same DA sequence after this rejection.
async fn reject_incomplete_checkpoint(network: &Network, closing: &DaIngestRequest) -> Result<()> {
    let mut omitted = closing.clone();
    let entry = omitted
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == "taikai.trm")
        .expect("closing fixture carries its checkpoint");
    let mut routing: TaikaiRoutingManifestV1 = norito::decode_from_bytes(&entry.value)?;
    routing.renditions.remove(0);
    routing.validate()?;
    entry.value = norito::to_bytes(&routing)?;
    omitted.signatures.clear();
    omitted.try_add_signature(&ALICE_KEYPAIR)?;
    let rejected = post_ingest(network, &omitted).await?;
    let status = rejected.status();
    let reason = rejected.text().await?;
    assert_eq!(status, StatusCode::CONFLICT, "{reason}");
    assert!(reason.contains("omits an occupied rendition"), "{reason}");
    Ok(())
}

async fn prepare_live_fragment(
    network: &Network,
    request: DaIngestRequest,
) -> Result<(DaIngestRequest, DaIngestReceipt, DaPinScopeProposalV1)> {
    prepare_fragment_at(
        &network.peers()[0],
        receipt_operator()?.public_key(),
        request,
    )
    .await
}

async fn prepare_fragment_at(
    peer: &NetworkPeer,
    operator: &PublicKey,
    mut request: DaIngestRequest,
) -> Result<(DaIngestRequest, DaIngestReceipt, DaPinScopeProposalV1)> {
    let prepared = post_valid(peer, &request).await?;
    assert_eq!(prepared.status, "pending_pin_authorization");
    assert!(!prepared.duplicate);
    let scope = prepared.pin_scope.unwrap();
    let receipt = prepared.receipt.unwrap();
    assert!(receipt.matches_request_and_pin_scope(&request, &scope));
    assert_eq!(
        receipt.manifest_hash,
        BlobDigest::from_hash(blake3_hash(request.norito_manifest.as_deref().unwrap()))
    );
    receipt.verify_operator_signature(request.sequence, operator)?;
    assert_eq!(receipt.retention_policy, request.retention_policy);
    iroha::da::authorize_da_pin_receipt(
        &mut request,
        &scope,
        &receipt,
        operator,
        *peer.client().client().network_id(),
        &ALICE_ID,
        &ALICE_KEYPAIR,
    )?;
    iroha::da::verify_da_pin_receipt(&request, &scope, &receipt, operator)?;
    Ok((request, receipt, scope))
}

async fn assert_published_duplicate(
    peer: &NetworkPeer,
    request: &DaIngestRequest,
    receipt: &DaIngestReceipt,
    scope: &DaPinScopeProposalV1,
) -> Result<()> {
    let published = post_valid(peer, request).await?;
    assert_eq!(published.status, "published");
    assert!(published.duplicate);
    assert_eq!(published.pin_scope.as_ref(), Some(scope));
    assert_eq!(published.receipt.as_ref(), Some(receipt));
    Ok(())
}

async fn confirm_live_fragment(
    network: &Network,
    request: DaIngestRequest,
) -> Result<(DaIngestRequest, DaIngestReceipt, DaPinScopeProposalV1)> {
    let (request, receipt, scope) = prepare_live_fragment(network, request).await?;
    // A producer may crash after Torii publishes the fragment but before observing the reply.
    for _ in 0..2 {
        assert_published_duplicate(&network.peers()[0], &request, &receipt, &scope).await?;
    }
    Ok((request, receipt, scope))
}

async fn read_committed_manifest(peer: &NetworkPeer, receipt: &DaIngestReceipt) -> Result<Vec<u8>> {
    let ticket = hex::encode(receipt.storage_ticket.as_bytes());
    let url = peer
        .client()
        .client()
        .endpoint()
        .join(&format!("/v1/da/manifests/{ticket}"))?;
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?
        .error_for_status()?;
    let fetched: iroha_torii_shared::da::DaManifestResponse =
        json::from_slice(&response.bytes().await?)?;
    let bytes = STANDARD.decode(fetched.manifest_norito)?;
    assert_eq!(fetched.storage_ticket, ticket);
    assert_eq!(fetched.manifest_len, bytes.len() as u64);
    assert_eq!(
        BlobDigest::from_hash(blake3_hash(&bytes)),
        receipt.manifest_hash
    );
    Ok(bytes)
}

fn live_pin_paths(spool: &Path, scope: &DaPinScopeProposalV1) -> [PathBuf; 3] {
    // The storage ticket is the canonical replay fingerprint for this assignment.
    let ticket = hex::encode(scope.storage_ticket.as_bytes());
    let base = format!(
        "{:08x}-{:016x}-{:016x}-{ticket}-{ticket}",
        scope.lane_id.as_u32(),
        scope.epoch,
        scope.sequence,
    );
    [
        spool.join(format!("da-pin-intent-{base}.norito")),
        spool.join("taikai-published").join(ticket),
        spool.join("taikai").join(format!("taikai-ready-{base}.ok")),
    ]
}

// Manifest discovery uses the surviving Torii endpoint. The shard reader has
// access only to its peer-local inventory, never to the ingress store or CAR.
async fn recover_from_peer(
    peer: &NetworkPeer,
    request: &DaIngestRequest,
    receipt: &DaIngestReceipt,
    playback: Option<&PrivateDirectory>,
) -> Result<()> {
    let bytes = read_committed_manifest(peer, receipt).await?;
    assert_eq!(request.norito_manifest.as_deref(), Some(bytes.as_slice()));
    let manifest = DaManifestV1::decode_canonical(&bytes)?;
    assert_eq!(manifest.storage_ticket, receipt.storage_ticket);
    assert_eq!(manifest.chunk_root, receipt.chunk_root);
    assert_eq!(manifest.blob_hash, request.payload_hash);
    let ticket = hex::encode(receipt.storage_ticket.as_bytes());
    let source = PrivateDirectory::open(
        peer.kura_store_dir()
            .join("da_manifests/artifacts")
            .join(&ticket[..2])
            .join(&ticket)
            .join("source"),
    )?;
    assert_eq!(
        source.read("manifest.blake3", 32)?.as_slice(),
        receipt.manifest_hash.as_bytes()
    );
    // The viewer gets only the shards actually used by this recovery. Never
    // remove or rewrite a shard in the operator's retained source directory.
    let snapshot = playback.map(|dir| dir.create_child(&ticket)).transpose()?;
    if let Some(dir) = &snapshot {
        dir.write_atomic(
            "manifest.blake3",
            receipt.manifest_hash.as_bytes(),
            PublishMode::CreateNew,
        )?;
    }
    let missing = manifest
        .chunks
        .iter()
        .rfind(|chunk| chunk.role == ChunkRole::Data)
        .ok_or_else(|| eyre!("expected a data shard"))?
        .index;
    let mut withheld = false;
    let mut read_parity = false;
    let recovered = sorafs_car::da_recovery::recover_payload(&manifest, |chunk| {
        if chunk.index == missing {
            withheld = true;
            return Ok(None);
        }
        let name = format!("chunk_{:05}.bin", chunk.index);
        let bytes = source.read(&name, chunk.length as usize)?;
        if let Some(dir) = &snapshot {
            dir.write_atomic(&name, &bytes, PublishMode::CreateNew)?;
        }
        read_parity |= chunk.parity;
        Ok(Some(bytes.to_vec()))
    })?;
    assert!(withheld && read_parity, "expected a real parity repair");
    assert_eq!(recovered, request.payload);
    Ok(())
}

/// Start the second peer with its own receipt key on its existing storage.
async fn start_mirror(network: &Network, operator: &KeyPair) -> Result<()> {
    let mut torii = toml::Table::new();
    torii.insert(
        "receipt_public_key".into(),
        operator.public_key().to_string().into(),
    );
    torii.insert(
        "receipt_private_key".into(),
        ExposedPrivateKey(operator.private_key().clone())
            .try_to_multihash_string()?
            .into(),
    );
    let mut layer = toml::Table::new();
    layer.insert("torii".into(), torii.into());
    let mirror = &network.peers()[1];
    let layers = network
        .config_layers_for_peer(mirror)
        .chain([Cow::Owned(layer)]);
    tokio::time::timeout(
        network.peer_startup_timeout(),
        mirror.start_checked(layers, None),
    )
    .await?
}

async fn open_mirrored_stream(
    network: &Network,
) -> Result<(TaikaiStreamBindingV1, KeyPair, KeyPair)> {
    let (stream, height) = open_stream(network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let first = receipt_operator()?;
    let second = KeyPair::try_from_seed(
        b"Taikai second receipt operator".to_vec(),
        Algorithm::Ed25519,
    )?;
    assert_ne!(first.public_key(), second.public_key());
    // Keep the paid opening and peer-relative storage. Change only the
    // secondary's receipt key, before either peer has accepted media.
    tokio::time::timeout(network.peer_startup_timeout(), secondary.shutdown()).await?;
    start_mirror(network, &second).await?;
    network.ensure_blocks(height).await?;
    assert_ne!(
        primary.kura_store_dir().canonicalize()?,
        secondary.kura_store_dir().canonicalize()?
    );
    Ok((stream, first, second))
}

#[test]
fn taikai_two_operators_recover_from_surviving_custody_after_ingress_loss() -> Result<()> {
    iroha_test_network::run_on_network_test_stack(
        stringify!(taikai_two_operators_recover_from_surviving_custody_after_ingress_loss),
        &mut tokio::runtime::Builder::new_current_thread(),
        check_surviving_custody,
    )
}

async fn check_surviving_custody() -> Result<()> {
    let Some(network) =
        start_network_async_or_skip(streaming_network()?, "taikai_two_operators").await?
    else {
        return Ok(());
    };
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let mut published = Vec::new();
    for sequence in 0..3 {
        let pair = live_pair(&network, stream, sequence, |request| {
            // Expand the unique DA nonce into a full stripe and a short tail.
            let mut seed = blake3::Hasher::new();
            seed.update(&request.payload);
            request.payload.resize(12 * 1024 + 137, 0);
            seed.finalize_xof().fill(&mut request.payload);
            request.total_size = request.payload.len() as u64;
            request.payload_hash = BlobDigest::from_hash(blake3_hash(&request.payload));
            request.client_blob_id = request.payload_hash;
        })?;
        for request in pair {
            // A receipt signature is part of the pin commitment. Authorize
            // each operator separately from the same original signed request.
            let (a, receipt_a, scope_a) =
                prepare_fragment_at(primary, first.public_key(), request.clone()).await?;
            let (b, receipt_b, scope_b) =
                prepare_fragment_at(secondary, second.public_key(), request).await?;
            assert_eq!(receipt_a.manifest_hash, receipt_b.manifest_hash);
            assert_eq!(scope_a.scope(), scope_b.scope());
            assert_ne!(scope_a.commitment_digest, scope_b.commitment_digest);
            assert_ne!(a.pin_scope_signatures, b.pin_scope_signatures);
            assert!(
                iroha::da::verify_da_pin_receipt(&a, &scope_b, &receipt_b, second.public_key())
                    .is_err()
            );
            assert!(
                receipt_a
                    .verify_operator_signature(a.sequence, second.public_key())
                    .is_err()
            );
            assert!(
                receipt_b
                    .verify_operator_signature(b.sequence, first.public_key())
                    .is_err()
            );
            assert_published_duplicate(primary, &a, &receipt_a, &scope_a).await?;
            assert_published_duplicate(secondary, &b, &receipt_b, &scope_b).await?;
            published.push((b, receipt_b));
        }
    }
    tokio::time::timeout(network.peer_startup_timeout(), primary.shutdown()).await?;
    assert!(!primary.is_running() && primary.process_id().await.is_none());
    for (request, receipt) in &published {
        recover_from_peer(secondary, request, receipt, None).await?;
    }
    network.shutdown_and_release().await;
    Ok(())
}

/// The replication policy of the publisher sample with shorter lease windows, so that the
/// real finalized-time transitions fit a test run.
fn sample_policy(hot: u64, cold: u64) -> Result<toml::Value> {
    let settings: toml::Table =
        include_str!("../../sdk/examples/taikai_publisher/live_cache.toml").parse()?;
    let mut policy = settings["torii"]["da_ingest"]["replication_policy"].clone();
    for name in ["overrides", "taikai_availability"] {
        let retention = &mut policy[name][0]["retention"];
        assert_eq!(retention["hot_retention_secs"].as_integer(), Some(600));
        assert_eq!(retention["cold_retention_secs"].as_integer(), Some(600));
        retention["hot_retention_secs"] = i64::try_from(hot)?.into();
        retention["cold_retention_secs"] = i64::try_from(cold)?.into();
    }
    Ok(policy)
}

/// Client configuration of the account that paid for the stream.
fn write_client_config(
    work: &PrivateDirectory,
    network: &Network,
    operator: &NetworkPeer,
) -> Result<()> {
    let config = format!(
        "chain = {:?}\nnetwork_id = {:?}\ntorii_url = {:?}\ntorii_request_timeout_ms = 90000\n\
         [account]\nchain_discriminant = {}\npublic_key = {:?}\nprivate_key = {:?}\n",
        network.chain_id().to_string(),
        network.network_id().to_string(),
        operator.torii_url(),
        operator.client().client().account_chain_discriminant(),
        ALICE_KEYPAIR.public_key().to_string(),
        ExposedPrivateKey(ALICE_KEYPAIR.private_key().clone()).try_to_multihash_string()?
    );
    work.write_atomic("client.toml", config.as_bytes(), PublishMode::CreateNew)?;
    Ok(())
}

/// One phase of the media driver.
struct Rehearsal {
    process: tokio::process::Child,
    deadline: tokio::time::Instant,
}

impl Rehearsal {
    /// Wait for the end of the phase.
    async fn finish(&mut self) -> Result<()> {
        let status = tokio::time::timeout_at(self.deadline, self.process.wait())
            .await
            .wrap_err("the rehearsal takes too long")??;
        assert!(status.success(), "the rehearsal failed: {status}");
        Ok(())
    }

    /// Fail if the driver has ended or takes too long.
    fn require_running(&mut self, goal: &str) -> Result<()> {
        if let Some(status) = self.process.try_wait()? {
            return Err(eyre!("the rehearsal ended before {goal}: {status}"));
        }
        if tokio::time::Instant::now() >= self.deadline {
            return Err(eyre!("the rehearsal takes too long to reach {goal}"));
        }
        Ok(())
    }
}

impl Drop for Rehearsal {
    /// The driver stops its publisher and viewer on SIGTERM, but it cannot on SIGKILL.
    fn drop(&mut self) {
        let Some(process) = self.process.id() else {
            return;
        };
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &process.to_string()])
            .status();
        for _ in 0..450 {
            if !matches!(self.process.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Start one phase of the media driver with the keys and addresses of both operators.
fn start_rehearsal(
    phase: &str,
    work: &PrivateDirectory,
    stream: TaikaiStreamBindingV1,
    operators: [(&KeyPair, &NetworkPeer); 2],
) -> Result<Rehearsal> {
    let segments: u64 =
        std::env::var("IROHA_TAIKAI_LIVE_SEGMENTS").map_or(Ok(0), |segments| segments.parse())?;
    let driver = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pytests/scripts/taikai_live_rehearsal_test.py");
    let mut cmd = tokio::process::Command::new("python3");
    cmd.arg("-B")
        .arg(driver)
        .arg(phase)
        .arg(work.path())
        .arg(stream.transaction_hash.to_string())
        .arg(ALICE_KEYPAIR.public_key().to_string())
        .env_remove("PYTHONOPTIMIZE")
        .kill_on_drop(true);
    for (key, peer) in operators {
        cmd.arg(key.public_key().to_string()).arg(peer.torii_url());
    }
    for (_, peer) in operators {
        cmd.arg(peer.kura_store_dir().join("da_manifests"));
    }
    Ok(Rehearsal {
        process: cmd.spawn()?,
        // Only a stuck rehearsal needs this long, even on a busy computer.
        deadline: tokio::time::Instant::now() + Duration::from_secs(3_600 + 4 * segments),
    })
}

/// Wait until the viewer of a live rehearsal has shown this many slots.
async fn wait_for_slots(driver: &mut Rehearsal, work: &PrivateDirectory, slots: u64) -> Result<()> {
    let progress = work.path().join("progress");
    loop {
        driver.require_running(&format!("slot {slots}"))?;
        let shown = fs::read_to_string(&progress).unwrap_or_default();
        if shown.parse::<u64>().is_ok_and(|shown| shown >= slots) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Fee balance of the publisher as one operator reports it.
async fn publisher_balance(network: &Network, peer: &NetworkPeer) -> Result<Quantity> {
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&network.genesis().0)?;
    let asset = AssetId::new(fees.fee_asset_id, ALICE_ID.clone());
    let client = peer.client();
    read_on_dedicated_thread(move || {
        let found = client.client().query_single(FindAssetById::new(asset))?;
        Ok(found.value().clone())
    })
    .await
}

/// Publish from a real-time encoder and follow the stream without an interruption while the
/// first operator is stopped and started again. The driver also disturbs the other link.
#[tokio::test]
#[ignore = "requires iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_live_stream_survives_operator_loss() -> Result<()> {
    let network = start_network_async_or_skip(streaming_network()?, "taikai_live_stream")
        .await?
        .ok_or_else(|| eyre!("the live rehearsal requires a four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let paid = publisher_balance(&network, secondary).await?;
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("live"))?;
    write_client_config(&work, &network, primary)?;
    let operators = [(&first, primary), (&second, secondary)];
    let mut driver = start_rehearsal("live", &work, stream, operators)?;
    wait_for_slots(&mut driver, &work, 12).await?;
    let timeout = network.peer_startup_timeout();
    tokio::time::timeout(timeout, primary.shutdown()).await?;
    wait_for_slots(&mut driver, &work, 24).await?;
    let restarted = primary.start_checked(network.config_layers_for_peer(primary), None);
    tokio::time::timeout(timeout, restarted).await??;
    driver.finish().await?;
    work.remove_private("client.toml")?;
    // The opening paid for every fragment, rendition, operator and retry.
    assert_eq!(publisher_balance(&network, secondary).await?, paid);
    network.shutdown_and_release().await;
    Ok(())
}

/// Kill every watcher again and again at random moments. The journal must still publish each
/// fragment exactly once to both operators, without another fee.
#[tokio::test]
#[ignore = "requires iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_publisher_survives_repeated_kills() -> Result<()> {
    let network = start_network_async_or_skip(streaming_network()?, "taikai_publisher_kills")
        .await?
        .ok_or_else(|| eyre!("the crash rehearsal requires a four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let paid = publisher_balance(&network, secondary).await?;
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("crash"))?;
    write_client_config(&work, &network, primary)?;
    let operators = [(&first, primary), (&second, secondary)];
    start_rehearsal("crash", &work, stream, operators)?
        .finish()
        .await?;
    work.remove_private("client.toml")?;
    assert_eq!(publisher_balance(&network, secondary).await?, paid);
    network.shutdown_and_release().await;
    Ok(())
}

/// End the second operator with SIGKILL while it stores live media, again and again. Both
/// operators must end up with every fragment, stored once, without another fee.
#[tokio::test]
#[ignore = "requires iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_operator_survives_repeated_kills() -> Result<()> {
    const KILLS: u64 = 12;
    // The driver publishes 40 fragments of each of its three tracks.
    const FRAGMENTS: usize = 3 * 40;
    let network = start_network_async_or_skip(streaming_network()?, "taikai_operator_kills")
        .await?
        .ok_or_else(|| eyre!("the crash rehearsal requires a four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let paid = publisher_balance(&network, primary).await?;
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("operator"))?;
    write_client_config(&work, &network, primary)?;
    let operators = [(&first, primary), (&second, secondary)];
    let mut driver = start_rehearsal("operator", &work, stream, operators)?;
    let published = work.path().join("published");
    let seed = std::env::var("IROHA_TAIKAI_CRASH_SEED").unwrap_or_else(|_| "7".to_owned());
    let mut kills = 0;
    let mut stored = Vec::<usize>::new();
    // The driver requires kills at three different moments of the publication.
    while !published.try_exists()?
        && (kills < KILLS || stored.iter().collect::<BTreeSet<_>>().len() <= 3)
    {
        driver.require_running(&format!("kill {}", kills + 1))?;
        let random = blake3_hash(format!("{seed}/{kills}").as_bytes());
        let millis = 300 + 16 * u64::from(random.as_bytes()[0]);
        tokio::time::sleep(Duration::from_millis(millis)).await;
        // The publisher pauses between its attempts. Two of three kills wait for new media, so
        // that on a slow computer they do not all hit an operator that has nothing to do.
        let before = stored.last().copied().unwrap_or(0);
        while kills % 3 != 0 && stored_fragments(secondary)? <= before && !published.try_exists()? {
            driver.require_running("the second operator stores new media")?;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let process = secondary
            .process_id()
            .await
            .ok_or_else(|| eyre!("the second operator is not running"))?;
        let killed = tokio::process::Command::new("kill")
            .args(["-KILL", &process.to_string()])
            .status()
            .await?;
        assert!(killed.success(), "cannot kill process {process}");
        secondary.shutdown_if_started().await;
        stored.push(stored_fragments(secondary)?);
        start_mirror(&network, &second).await?;
        kills += 1;
    }
    assert!(kills >= 3, "publication ended after only {kills} kills");
    let stored: Vec<_> = stored.iter().map(ToString::to_string).collect();
    work.write_atomic("kills", stored.join(",").as_bytes(), PublishMode::CreateNew)?;
    driver.finish().await?;
    for peer in [primary, secondary] {
        assert_eq!(
            stored_fragments(peer)?,
            FRAGMENTS,
            "each fragment is stored once"
        );
    }
    work.remove_private("client.toml")?;
    assert_eq!(publisher_balance(&network, primary).await?, paid);
    network.shutdown_and_release().await;
    Ok(())
}

/// The number of fragments whose shards an operator holds.
fn stored_fragments(peer: &NetworkPeer) -> Result<usize> {
    let artifacts = peer.kura_store_dir().join("da_manifests/artifacts");
    if !artifacts.try_exists()? {
        return Ok(0);
    }
    let mut count = 0;
    for shelf in fs::read_dir(artifacts)? {
        for ticket in fs::read_dir(shelf?.path())? {
            count += usize::from(ticket?.path().join("source").try_exists()?);
        }
    }
    Ok(count)
}

/// Submit ordinary transactions until `done` returns. Only finalized blocks move the clock
/// of retained media, and an idle chain produces none.
async fn with_block_traffic<T>(
    network: &Network,
    done: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let traffic = async {
        for count in 0_u64.. {
            let client = network.client();
            read_on_dedicated_thread(move || {
                client.submit(
                    Log::new(Level::INFO, format!("block traffic {count}")),
                    FeePaymentIntent::authority(Vec::new(), None),
                )?;
                Ok(())
            })
            .await?;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok::<(), eyre::Report>(())
    };
    tokio::select! {
        result = done => result,
        stopped = traffic => {
            stopped?;
            Err(eyre!("block traffic ended"))
        }
    }
}

/// How to recognize the files of a stream in the spool of an operator that has no other media.
/// Some are named by the stream, others by a ticket or a digest.
fn stream_marks(stream: TaikaiStreamBindingV1) -> [String; 6] {
    let transaction: &[u8; 32] = stream.transaction_hash.as_ref();
    [
        hex::encode(transaction),
        format!("{:016x}", stream.epoch()),
        "artifacts/".to_owned(),
        "source-quota/live/".to_owned(),
        "taikai-published/".to_owned(),
        "window-slots/".to_owned(),
    ]
}

/// Files of an operator's spool that still belong to this stream. The operator may remove
/// files meanwhile.
fn stream_files(spool: &Path, stream: TaikaiStreamBindingV1) -> Result<Vec<PathBuf>> {
    let marks = stream_marks(stream);
    let mut found = Vec::new();
    let mut open = vec![spool.to_path_buf()];
    while let Some(directory) = open.pop() {
        let entries = match fs::read_dir(&directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                open.push(path);
                continue;
            }
            let name = path.strip_prefix(spool)?.to_string_lossy().into_owned();
            if marks.iter().any(|mark| name.contains(mark)) {
                found.push(path);
            }
        }
    }
    Ok(found)
}

/// Whether an operator still remembers the highest sequence of this stream. Both files hold
/// JSON, so a stream is in them as the decimal number of its epoch.
fn has_replay_record(directory: &Path, stream: TaikaiStreamBindingV1) -> Result<bool> {
    let epoch = stream.epoch().to_string();
    for name in ["replay_cursors.norito.json", "replay_cursors.journal"] {
        let records = match fs::read(directory.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            records => records?,
        };
        if records
            .windows(epoch.len())
            .any(|part| part == epoch.as_bytes())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Publish for many retention periods. The operators' storage must stop growing while the
/// viewer follows, and the finished stream must leave nothing behind, also after a restart.
#[tokio::test]
#[ignore = "requires iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_long_stream_keeps_storage_bounded_and_retires() -> Result<()> {
    const RETENTION: u64 = 20;
    // A busy computer may need long for one fragment, and the stream must not be idle then.
    const IDLE: i64 = 120;
    let policy = sample_policy(RETENTION, RETENTION)?;
    let builder = streaming_network()?.with_config_layer(move |layer| {
        layer
            .write(["torii", "da_ingest", "stream_idle_secs"], IDLE)
            .write(["torii", "da_ingest", "replication_policy"], policy);
    });
    let network = start_network_async_or_skip(builder, "taikai_bounded_storage")
        .await?
        .ok_or_else(|| eyre!("the storage rehearsal requires a four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("bounded"))?;
    write_client_config(&work, &network, primary)?;
    let operators = [(&first, primary), (&second, secondary)];
    let mut driver = start_rehearsal("bounded", &work, stream, operators)?;
    let spools = [primary, secondary].map(|peer| peer.kura_store_dir().join("da_manifests"));
    let replays = [primary, secondary].map(|peer| peer.kura_store_dir().join("da_replay"));
    // The search for leftovers below proves nothing if it cannot find the files of a running
    // stream.
    const REPLAY: &str = "replay record";
    let mut unseen = stream_marks(stream).to_vec();
    unseen.push(REPLAY.to_owned());
    let watched = async {
        while !unseen.is_empty() {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let files = stream_files(&spools[1], stream)?;
            let recorded = has_replay_record(&replays[1], stream)?;
            unseen.retain(|mark| {
                !(mark == REPLAY && recorded
                    || files
                        .iter()
                        .any(|file| file.to_string_lossy().contains(mark)))
            });
        }
        Ok::<(), eyre::Report>(())
    };
    let played = async {
        tokio::pin!(watched);
        tokio::select! {
            ended = driver.finish() => ended,
            result = &mut watched => {
                result?;
                driver.finish().await
            }
        }
    };
    with_block_traffic(&network, played).await?;
    work.remove_private("client.toml")?;
    assert_eq!(
        unseen,
        Vec::<String>::new(),
        "no such files were ever found"
    );
    let retired = async {
        loop {
            let mut left = Vec::new();
            for spool in &spools {
                left.extend(stream_files(spool, stream)?);
            }
            for replay in &replays {
                if has_replay_record(replay, stream)? {
                    left.push(replay.clone());
                }
            }
            if left.is_empty() {
                return Ok::<(), eyre::Report>(());
            }
            fs::write(work.path().join("left"), format!("{left:#?}"))?;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    let limit = Duration::from_secs(420);
    tokio::time::timeout(limit, with_block_traffic(&network, retired))
        .await
        .wrap_err_with(|| {
            let left = fs::read_to_string(work.path().join("left")).unwrap_or_default();
            format!("the finished stream still occupies {left}")
        })??;
    // The replay window is gone, so its sequences could be used again. The age of the
    // opening transaction refuses them, before and after a restart.
    let [again, _] = live_pair(&network, stream, 0, |request| {
        request.retention_policy.hot_retention_secs = RETENTION;
        request.retention_policy.cold_retention_secs = RETENTION;
    })?;
    for restart in [false, true] {
        if restart {
            tokio::time::timeout(network.peer_startup_timeout(), primary.shutdown()).await?;
            let layers = network.config_layers_for_peer(primary);
            tokio::time::timeout(
                network.peer_startup_timeout(),
                primary.start_checked(layers, None),
            )
            .await??;
        }
        let refused = post_ingest(&network, &again).await?;
        let status = refused.status();
        let reason = refused.text().await?;
        assert_eq!(status, StatusCode::GONE, "{reason}");
        assert!(reason.contains("open a new stream"), "{reason}");
        assert_eq!(stream_files(&spools[0], stream)?, Vec::<PathBuf>::new());
        assert!(!has_replay_record(&replays[0], stream)?);
    }
    network.shutdown_and_release().await;
    Ok(())
}

/// Fill the disk of the operators and then the disk of the publisher. The driver explains
/// which small file systems it needs and how to create them.
#[tokio::test]
#[ignore = "requires two small file systems, iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_stream_survives_full_disks() -> Result<()> {
    let network = start_network_async_or_skip(streaming_network()?, "taikai_full_disks")
        .await?
        .ok_or_else(|| eyre!("the disk rehearsal requires a four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let paid = publisher_balance(&network, secondary).await?;
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("disk"))?;
    write_client_config(&work, &network, primary)?;
    let operators = [(&first, primary), (&second, secondary)];
    start_rehearsal("disk", &work, stream, operators)?
        .finish()
        .await?;
    work.remove_private("client.toml")?;
    assert_eq!(publisher_balance(&network, secondary).await?, paid);
    network.shutdown_and_release().await;
    Ok(())
}

/// Exercise the actual CLI processes on a paid stream and give the player
/// only the authenticated sidecars and the surviving operator's shard subset.
#[tokio::test]
#[ignore = "requires iroha, taikai_viewer, Python with pytest and blake3, and FFmpeg with libx264"]
async fn taikai_mirrored_cmaf_playback_after_ingress_loss() -> Result<()> {
    let network = start_network_async_or_skip(streaming_network()?, "taikai_mirrored_cmaf")
        .await?
        .ok_or_else(|| eyre!("mirrored playback requires a live four-peer network"))?;
    let (stream, first, second) = open_mirrored_stream(&network).await?;
    let primary = &network.peers()[0];
    let secondary = &network.peers()[1];
    let temp = tempfile::tempdir()?;
    let work = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("playback"))?;
    let driver = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pytests/scripts/taikai_signed_playback_test.py");
    let run = |phase: &str| {
        let mut cmd = tokio::process::Command::new("python3");
        cmd.arg("-B")
            .arg(&driver)
            .arg(phase)
            .arg(work.path())
            .arg(stream.transaction_hash.to_string())
            .env_remove("PYTHONOPTIMIZE");
        cmd
    };
    write_client_config(&work, &network, primary)?;
    let published = run("publish")
        .arg(first.public_key().to_string())
        .arg(format!("{}={}", second.public_key(), secondary.torii_url()))
        .status()
        .await;
    work.remove_private("client.toml")?;
    assert!(published?.success(), "mirrored CLI publication failed");
    tokio::time::timeout(network.peer_startup_timeout(), primary.shutdown()).await?;
    assert!(!primary.is_running() && primary.process_id().await.is_none());
    // A viewer knows both operators and needs nothing else after the first is gone.
    let watched = run("remote")
        .arg(ALICE_KEYPAIR.public_key().to_string())
        .args([primary.torii_url(), secondary.torii_url()])
        .status()
        .await?;
    assert!(
        watched.success(),
        "playback from the remaining operator failed"
    );

    let inventory = work.create_child("inventory")?;
    for name in ["720p", "480p", "audio"] {
        let root = work.path().join(name);
        let receipts = root.join("da_receipts");
        let mut count = 0;
        for file in fs::read_dir(root.join("da_requests"))? {
            let path = file?.path();
            let Some(slug) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".request.norito"))
            else {
                continue;
            };
            let mut request: DaIngestRequest = norito::decode_canonical(&fs::read(&path)?)?;
            let read = |suffix: &str| fs::read(receipts.join(format!("{slug}.{suffix}.norito")));
            // The request is common to all operators. Each has its own receipt and witness.
            assert!(request.pin_scope_signatures.is_empty());
            let mut witnesses = Vec::new();
            for (operator, prefix) in [(&first, ""), (&second, "m1.")] {
                let receipt: DaIngestReceipt =
                    norito::decode_canonical(&read(&format!("{prefix}receipt"))?)?;
                let pin: DaPinScopeAuthorizationV1 =
                    norito::decode_canonical(&read(&format!("{prefix}pin"))?)?;
                assert_eq!(pin.signatures.len(), 1);
                let proposal = DaPinScopeProposalV1::new(
                    pin.scope.clone(),
                    receipt.pin_scope_commitment_digest(request.sequence),
                );
                request.pin_scope_signatures.clone_from(&pin.signatures);
                iroha::da::verify_da_pin_receipt(
                    &request,
                    &proposal,
                    &receipt,
                    operator.public_key(),
                )?;
                witnesses.push((receipt, pin.signatures));
            }
            assert_ne!(witnesses[0].1, witnesses[1].1);
            let mirrored = &witnesses[1].0;
            recover_from_peer(secondary, &request, mirrored, Some(&inventory)).await?;
            count += 1;
        }
        assert_eq!(count, 6);
    }
    tokio::time::timeout(network.peer_startup_timeout(), network.shutdown()).await?;
    for peer in network.peers() {
        assert!(!peer.is_running() && peer.process_id().await.is_none());
    }
    network.shutdown_and_release().await;
    let played = run("playback")
        .arg(ALICE_KEYPAIR.public_key().to_string())
        .status()
        .await?;
    assert!(
        played.success(),
        "playback from isolated mirror shards failed"
    );
    Ok(())
}

#[test]
fn taikai_restart_recovers_a_paid_pin_before_a_competing_checkpoint() -> Result<()> {
    iroha_test_network::run_on_network_test_stack(
        stringify!(taikai_restart_recovers_a_paid_pin_before_a_competing_checkpoint),
        &mut tokio::runtime::Builder::new_current_thread(),
        check_paid_pin_restart,
    )
}

async fn check_paid_pin_restart() -> Result<()> {
    let builder = streaming_network()?;
    let Some(network) =
        Box::pin(start_network_async_or_skip(builder, "taikai_pin_restart")).await?
    else {
        return Ok(());
    };
    let (stream, opening_height) = open_stream(&network).await?;
    let [first, closing] = live_pair(&network, stream, 0, |_| {})?;
    let (first, receipt, scope) = prepare_live_fragment(&network, first).await?;
    // network.client() connects to the first validator. Keep its original
    // storage, receipt signer, ports and committed stream opening on restart.
    let peer = &network.peers()[0];
    let spool = peer.kura_store_dir().join("da_manifests");
    let pending = spool
        .join("taikai/pending-pins")
        .join(stream.alias_binding().name);
    let [intent, published, ready] = live_pin_paths(&spool, &scope);
    assert!(!intent.try_exists()?);
    // Only final slot publication opens this directory. Obstruct it after
    // the proposal so the producer authorization becomes durable first.
    let blocker = spool.join("taikai/window-staging");
    drop(fs::File::create_new(&blocker)?);
    let interrupted = post_ingest(&network, &first).await?;
    let status = interrupted.status();
    let reason = interrupted.text().await?;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{reason}");
    let saved: DaPinIntent = norito::decode_from_bytes(&fs::read(&intent)?)?;
    assert_eq!(
        saved,
        DaPinIntent::new(
            first.authorization(),
            first.pin_scope_authorization(scope.scope())
        )
    );
    assert!(!published.try_exists()?);
    assert!(!ready.try_exists()?);
    assert!(pending.try_exists()?);

    peer.shutdown().await;
    fs::remove_file(&blocker)?;
    // Kura already contains the opening block. Its height alone cannot tell
    // us whether Torii has reopened the spool and finished startup recovery.
    tokio::time::timeout(
        network.peer_startup_timeout(),
        Box::pin(peer.start_checked(network.config_layers_for_peer(peer), None)),
    )
    .await??;
    network.ensure_blocks(opening_height).await?;
    // Recovery must finish before Torii accepts new work. No client retry
    // or checkpoint request may be necessary to install either marker.
    assert_eq!(fs::read(&published)?.len(), 32);
    assert_eq!(fs::read(&ready)?, b"fragment-v1\n");
    assert!(!pending.try_exists()?);
    reject_incomplete_checkpoint(&network, &closing).await?;
    assert_published_duplicate(peer, &first, &receipt, &scope).await?;

    // Reserve contiguous DA sequences 1 and 2 for the checkpoint and an
    // extra rendition. Only the checkpoint is confirmed before closure.
    let (closing, receipt, scope) = prepare_live_fragment(&network, closing).await?;
    let mut metadata = base_taikai_metadata(0);
    for entry in &mut metadata {
        match entry.key.as_str() {
            META_SEGMENT_SEQUENCE => entry.value = b"0".to_vec(),
            META_RENDITION_ID => entry.value = b"360p".to_vec(),
            META_TRACK_RESOLUTION => entry.value = b"640x360".to_vec(),
            META_TRACK_BITRATE => entry.value = b"800".to_vec(),
            _ => {}
        }
    }
    let mut late = build_taikai_request(&network, stream, 2, metadata);
    sign_segment(&mut late, stream)?;
    let (late, _, late_scope) = prepare_live_fragment(&network, late).await?;
    // Stop after committing the checkpoint but before delivery. The next
    // request must finish this checkpoint without rotating the stream twice.
    let [_, confirmation, ready] = live_pin_paths(&spool, &scope);
    fs::create_dir(&ready)?;
    let interrupted = post_ingest(&network, &closing).await?;
    let status = interrupted.status();
    let reason = interrupted.text().await?;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{reason}");
    assert_eq!(fs::read(&confirmation)?.len(), 32);
    assert!(pending.try_exists()?);
    fs::remove_dir(&ready)?;
    let rejected = post_ingest(&network, &late).await?;
    let status = rejected.status();
    let reason = rejected.text().await?;
    assert_eq!(status, StatusCode::CONFLICT, "{reason}");
    assert!(reason.contains("closed routing window"), "{reason}");
    assert_eq!(fs::read(&ready)?, b"window-v1\n");
    assert!(!pending.try_exists()?);
    assert_published_duplicate(peer, &closing, &receipt, &scope).await?;
    for path in live_pin_paths(&spool, &late_scope) {
        assert!(
            !path.try_exists()?,
            "unexpected late pin evidence at {}",
            path.display()
        );
    }
    network.shutdown_and_release().await;
    Ok(())
}

#[test]
fn taikai_full_spool_retries_the_same_fragment_after_finalized_expiry() -> Result<()> {
    iroha_test_network::run_on_network_test_stack(
        stringify!(taikai_full_spool_retries_the_same_fragment_after_finalized_expiry),
        &mut tokio::runtime::Builder::new_current_thread(),
        check_full_spool_retry,
    )
}

async fn check_full_spool_retry() -> Result<()> {
    // A fragment of one short data shard and two parity shards charges about 30 blocks, 20 of
    // them for its evidence. Paid streams get three quarters of the budget, which hold two
    // fragments but never a third.
    const BUDGET: i64 = 96 * 4096;
    const RETENTION: u64 = 3;
    let policy = sample_policy(1, RETENTION)?;
    let builder = streaming_network()?.with_config_layer(move |layer| {
        layer
            .write(
                ["torii", "da_ingest", "source_storage_budget_bytes"],
                BUDGET,
            )
            .write(["torii", "da_ingest", "replication_policy"], policy);
    });
    let Some(network) = start_network_async_or_skip(builder, "taikai_source_expiry").await? else {
        return Ok(());
    };
    let (stream, _) = open_stream(&network).await?;
    let spool = network
        .peers()
        .first()
        .unwrap()
        .kura_store_dir()
        .join("da_manifests");
    let paths = |receipt: &DaIngestReceipt| {
        let ticket = hex::encode(receipt.storage_ticket.as_bytes());
        [
            spool
                .join("artifacts")
                .join(&ticket[..2])
                .join(&ticket)
                .join("source"),
            spool.join("taikai-published").join(ticket),
        ]
    };
    let mut previous: Vec<(DaIngestRequest, DaIngestReceipt)> = Vec::new();
    for sequence in 0..3 {
        let [first, second] = live_pair(&network, stream, sequence, |request| {
            request.retention_policy.hot_retention_secs = 1;
            request.retention_policy.cold_retention_secs = RETENTION;
        })?;
        if !previous.is_empty() {
            // The same signed bytes must succeed when the clock advances. An idle
            // chain produces no blocks, so local time cannot release old sources.
            for attempt in 0..2 {
                if attempt == 1 {
                    tokio::time::sleep(Duration::from_secs(RETENTION + 1)).await;
                }
                let full = post_ingest(&network, &first).await?;
                let status = full.status();
                let reason = full.text().await?;
                assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{reason}");
                assert!(
                    reason.contains("retained source budget is full"),
                    "{reason}"
                );
                for path in previous.iter().flat_map(|(_, receipt)| paths(receipt)) {
                    assert!(
                        path.try_exists()?,
                        "lost before finality: {}",
                        path.display()
                    );
                }
            }
            let client = network.client();
            read_on_dedicated_thread(move || {
                client.submit(
                    Log::new(Level::INFO, format!("advance finalized time {sequence}")),
                    FeePaymentIntent::authority(Vec::new(), None),
                )?;
                Ok(())
            })
            .await?;
            // Nobody has to ask for it. Finalized time alone releases media and evidence.
            tokio::time::timeout(Duration::from_secs(60), async {
                for (_, receipt) in &previous {
                    while paths(receipt).iter().any(|path| path.exists())
                        || read_committed_manifest(&network.peers()[0], receipt)
                            .await
                            .is_ok()
                    {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            })
            .await
            .wrap_err("expired custody was not released")?;
        }
        let mut live = Vec::new();
        for fragment in [first, second] {
            if !live.is_empty() {
                reject_incomplete_checkpoint(&network, &fragment).await?;
            }
            let (signed, receipt, _) = confirm_live_fragment(&network, fragment).await?;
            for path in paths(&receipt) {
                assert!(
                    path.try_exists()?,
                    "missing live ticket: {}",
                    path.display()
                );
            }
            live.push((signed, receipt));
        }
        for (expired, receipt) in &previous {
            for path in paths(receipt) {
                assert!(
                    !path.try_exists()?,
                    "expired ticket remains: {}",
                    path.display()
                );
            }
            // The sequence stays used after its receipt is gone.
            let rejected = post_ingest(&network, expired).await?;
            assert_eq!(rejected.status(), StatusCode::CONFLICT);
            let reason = rejected.text().await?;
            assert!(reason.contains("has expired"), "{reason}");
            for path in paths(receipt) {
                assert!(
                    !path.try_exists()?,
                    "expired ticket returned: {}",
                    path.display()
                );
            }
        }
        previous = live;
    }
    network.shutdown_and_release().await;
    Ok(())
}

// Use the same payment and DA sequence for every rejection and the first
// valid publication. Any failed request that consumes the nonce breaks it.
async fn reject_invalid_metadata(network: &Network, stream: TaikaiStreamBindingV1) -> Result<()> {
    let mut no_resolution = base_taikai_metadata(0);
    no_resolution.retain(|item| item.key != META_TRACK_RESOLUTION);
    let mut no_audio_layout = base_audio_metadata();
    no_audio_layout.retain(|item| item.key != META_TRACK_AUDIO_LAYOUT);
    let with_extra = |entry| {
        let mut items = base_taikai_metadata(0);
        items.push(entry);
        items
    };
    for (field, metadata) in [
        (META_TRACK_RESOLUTION, no_resolution),
        (META_SSM, base_taikai_metadata(0)),
        (META_TRACK_AUDIO_LAYOUT, no_audio_layout),
        (
            META_TAIKAI_INGEST_LATENCY_MS,
            with_extra(metadata_utf8(META_TAIKAI_INGEST_LATENCY_MS, "not-a-number")),
        ),
        (
            META_TAIKAI_LIVE_EDGE_DRIFT_MS,
            with_extra(metadata_utf8(META_TAIKAI_LIVE_EDGE_DRIFT_MS, "invalid")),
        ),
        (
            META_TAIKAI_INGEST_NODE_ID,
            with_extra(metadata_bytes(META_TAIKAI_INGEST_NODE_ID, vec![0xFF])),
        ),
        (
            "norito_manifest",
            with_extra(metadata_bytes(META_SSM, vec![0xDE, 0xAD, 0xBE, 0xEF])),
        ),
    ] {
        let request = build_taikai_request(network, stream, 0, metadata);
        let response = post_ingest(network, &request).await?;
        let status = response.status();
        let body = response.text().await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {body}");
        assert!(
            body.contains(field),
            "expected an error for {field}, got {body}"
        );
    }
    Ok(())
}

#[test]
fn taikai_replication_policy_uses_availability_overrides() {
    struct Expectation {
        availability: TaikaiAvailabilityClass,
        hot_retention_secs: u64,
        cold_retention_secs: u64,
        replicas: u16,
        storage_class: StorageClass,
        governance_tag: &'static str,
    }
    let policy = DaReplicationPolicy::default();
    let caller_policy = RetentionPolicy {
        hot_retention_secs: 1,
        cold_retention_secs: 2,
        required_replicas: 1,
        storage_class: StorageClass::Cold,
        governance_tag: GovernanceTag::new("da.intent.test"),
    };
    let cases = [
        Expectation {
            availability: TaikaiAvailabilityClass::Hot,
            hot_retention_secs: 60 * 60,
            cold_retention_secs: 60 * 60,
            replicas: 5,
            storage_class: StorageClass::Hot,
            governance_tag: "da.taikai.live",
        },
        Expectation {
            availability: TaikaiAvailabilityClass::Warm,
            hot_retention_secs: 6 * 60 * 60,
            cold_retention_secs: 6 * 60 * 60,
            replicas: 4,
            storage_class: StorageClass::Warm,
            governance_tag: "da.taikai.warm",
        },
        Expectation {
            availability: TaikaiAvailabilityClass::Cold,
            hot_retention_secs: 60 * 60,
            cold_retention_secs: 24 * 60 * 60,
            replicas: 3,
            storage_class: StorageClass::Cold,
            governance_tag: "da.taikai.archive",
        },
    ];
    for expectation in cases {
        let (enforced, mismatch) = policy.enforce(
            BlobClass::TaikaiSegment,
            Some(expectation.availability),
            &caller_policy,
        );
        assert!(
            mismatch,
            "caller overrides must be replaced for {:?} availability",
            expectation.availability
        );
        assert_eq!(enforced.hot_retention_secs, expectation.hot_retention_secs);
        assert_eq!(
            enforced.cold_retention_secs,
            expectation.cold_retention_secs
        );
        assert_eq!(enforced.required_replicas, expectation.replicas);
        assert_eq!(enforced.storage_class, expectation.storage_class);
        assert_eq!(enforced.governance_tag.0, expectation.governance_tag);
    }
}

async fn post_ingest(network: &Network, request: &DaIngestRequest) -> Result<Response> {
    assert_eq!(&request.owner, &*ALICE_ID);
    post_da(&network.peers()[0], "/v1/da/ingest", json::to_vec(request)?).await
}

async fn post_da(peer: &NetworkPeer, path: &str, request_body: Vec<u8>) -> Result<Response> {
    static NONCE_COUNTER: AtomicU64 = AtomicU64::new(0);

    let http = Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let peer_client = peer.client();
    let url = peer_client
        .client()
        .endpoint()
        .join(path)
        .expect("compose DA ingest URL");
    let nonce = format!(
        "taikai-da-ingest-{}",
        NONCE_COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let response = crate::da::signed_ingest_post(
        &http,
        &url,
        peer_client.client().network_id(),
        &ALICE_ID,
        request_body,
        &nonce,
    )?
    .send()
    .await?;
    Ok(response)
}

fn build_taikai_request(
    network: &Network,
    stream: TaikaiStreamBindingV1,
    sequence: u64,
    mut metadata_entries: Vec<MetadataEntry>,
) -> DaIngestRequest {
    metadata_entries.push(metadata_utf8(
        META_STREAM_TRANSACTION,
        stream.transaction_hash.to_string(),
    ));
    let mut payload = TEST_PAYLOAD.to_vec();
    payload.extend_from_slice(&sequence.to_le_bytes());
    let digest = BlobDigest::from_hash(blake3_hash(&payload));
    DaIngestRequestIntentV1 {
        network_id: *network.client().client().network_id(),
        owner: network.client().client().account().clone(),
        client_blob_id: digest,
        lane_id: LaneId::SINGLE,
        epoch: stream.epoch(),
        sequence,
        blob_class: BlobClass::TaikaiSegment,
        codec: BlobCodec("video/cmaf".into()),
        erasure_profile: ErasureProfile {
            parity_shards: 2,
            ..ErasureProfile::default()
        },
        retention_policy: DaReplicationPolicy::default()
            .enforce(
                BlobClass::TaikaiSegment,
                Some(TaikaiAvailabilityClass::Hot),
                &RetentionPolicy::default(),
            )
            .0
            .clone(),
        chunk_size: 1_024,
        total_size: payload.len() as u64,
        payload_hash: BlobDigest::from_hash(blake3_hash(&payload)),
        compression: Compression::Identity,
        metadata: ExtraMetadata {
            items: metadata_entries,
        },
        norito_manifest: None,
        payload,
    }
    .try_sign(&ALICE_KEYPAIR)
    .expect("sign canonical Taikai DA request")
}

fn base_taikai_metadata(sequence: u64) -> Vec<MetadataEntry> {
    vec![
        metadata_utf8(META_EVENT_ID, "demo-event"),
        metadata_utf8(META_STREAM_ID, "demo-stream"),
        metadata_utf8(META_RENDITION_ID, "1080p-main"),
        metadata_utf8(META_TRACK_KIND, "video"),
        metadata_utf8(META_TRACK_CODEC, "avc-high"),
        metadata_utf8(META_TRACK_BITRATE, "4000"),
        metadata_utf8(META_TRACK_RESOLUTION, TEST_RESOLUTION),
        metadata_utf8(META_SEGMENT_SEQUENCE, (91 + sequence).to_string()),
        metadata_utf8(
            META_SEGMENT_START,
            (180_000_000 + sequence * 2_000_000).to_string(),
        ),
        metadata_utf8(META_SEGMENT_DURATION, "2000000"),
        metadata_utf8(
            META_WALLCLOCK_MS,
            (1_700_000_000_123 + sequence * 2000).to_string(),
        ),
    ]
}

fn base_audio_metadata() -> Vec<MetadataEntry> {
    let mut items = base_taikai_metadata(0);
    for entry in &mut items {
        if entry.key == META_TRACK_KIND {
            entry.value = b"audio".to_vec();
        } else if entry.key == META_TRACK_CODEC {
            entry.value = b"aac-lc".to_vec();
        }
    }
    items.retain(|entry| entry.key != META_TRACK_RESOLUTION);
    items.push(metadata_utf8(META_TRACK_AUDIO_LAYOUT, "stereo"));
    items
}

fn metadata_utf8(key: &str, value: impl Into<String>) -> MetadataEntry {
    MetadataEntry::new(key, value.into().into_bytes(), MetadataVisibility::Public)
}

fn metadata_bytes(key: &str, value: Vec<u8>) -> MetadataEntry {
    MetadataEntry::new(key, value, MetadataVisibility::Public)
}
