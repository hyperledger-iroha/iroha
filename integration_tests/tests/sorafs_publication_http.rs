//! Bounded canonical account transport and independent publication verification for real peers.

use eyre::{Result, WrapErr as _, ensure};
use futures_util::future::try_join_all;
use iroha::{
    blocking::Client,
    crypto::{KeyPair, Signature},
};
use iroha_data_model::{
    isi::sorafs::AssertSorafsPublicationV1,
    prelude::*,
    sorafs::{
        pin_registry::{ManifestDigest, ReplicationOrderStatus},
        publication::{
            PUBLICATION_PROOF_MAX_BYTES_V1, SorafsPublicationPreparationV1,
            SorafsPublicationProofRequestV1, SorafsPublicationProofV1,
            verify_sorafs_publication_v1,
        },
    },
    sumeragi_finality::{
        FinalityValidator, MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityCheckpoint,
        SumeragiFinalityProof, SumeragiFinalityVerifier,
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_test_network::Network;
use sorafs_car::{
    CarBuildPlan,
    publisher::{
        PublisherSourceChunkRequestV1, PublisherSourceHeaderV1, PublisherSourceRequestV1,
        PublisherSourceUploadV1,
    },
};
use sorafs_manifest::ManifestV1;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::{Instant, timeout_at};

static NONCE: AtomicU64 = AtomicU64::new(0);
pub const DEADLINE: Duration = Duration::from_secs(180);

pub fn http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()?)
}

pub async fn bytes(mut response: reqwest::Response, maximum: usize) -> Result<Vec<u8>> {
    ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= maximum as u64),
        "publication response length exceeds bound"
    );
    ensure!(
        response
            .headers()
            .get("Content-Encoding")
            .is_none_or(|encoding| encoding == "identity"),
        "unexpected content encoding"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= maximum.saturating_sub(bytes.len()),
            "publication response exceeds bound"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn post(
    http: &reqwest::Client,
    network: &NetworkId,
    base: &str,
    key: &KeyPair,
    path: &str,
    body: Vec<u8>,
) -> Result<reqwest::Response> {
    Ok(signed_post(
        http,
        network,
        base,
        key,
        path,
        body,
        ("application/x-norito", None),
    )?
    .send()
    .await?)
}

/// Send exact canonical Norito JSON with the compliance route's request-bound replay key.
pub async fn post_json(
    http: &reqwest::Client,
    network: &NetworkId,
    base: &str,
    key: &KeyPair,
    path: &str,
    body: Vec<u8>,
    idempotency_key: &str,
) -> Result<reqwest::Response> {
    Ok(signed_post(
        http,
        network,
        base,
        key,
        path,
        body,
        ("application/json", Some(idempotency_key)),
    )?
    .send()
    .await?)
}

// Both publication and compliance send the public key with its
// account commitment. The caller's exact bytes and query are signed once.
fn signed_post(
    http: &reqwest::Client,
    network: &NetworkId,
    base: &str,
    key: &KeyPair,
    path: &str,
    body: Vec<u8>,
    (content_type, idempotency_key): (&str, Option<&str>),
) -> Result<reqwest::RequestBuilder> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    };
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
    };
    let url = reqwest::Url::parse(base)?.join(path)?;
    let timestamp = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let nonce = format!(
        "publication-{timestamp}-{}",
        NONCE.fetch_add(1, Ordering::Relaxed)
    );
    let message = canonical_network_request_signature_message(
        network,
        &iroha::http::Method::POST,
        &url,
        &body,
        timestamp,
        &nonce,
    )?;
    let signature = Signature::try_new(key.private_key(), &message)?;
    let mut request = http
        .post(url)
        .header("Content-Type", content_type)
        .header("Accept-Encoding", "identity")
        .header(
            HEADER_ACCOUNT,
            canonical_request_account_header_value(&AccountId::new(key.public_key().clone()))?,
        )
        .header(
            HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(key.public_key())?,
        )
        .header(
            HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            HEADER_TIMESTAMP_MS,
            canonical_request_timestamp_header_value(timestamp)?,
        )
        .header(HEADER_NONCE, nonce)
        .body(body);
    if let Some(value) = idempotency_key {
        request = request.header("Idempotency-Key", value);
    }
    Ok(request)
}

#[test]
fn publication_posts_bind_the_controller_and_exact_query_and_body() -> Result<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use iroha_crypto::{Hash, HashOf};
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
        HEADER_WITNESS, Method, canonical_network_request_signature_message,
        canonical_public_key_header_value,
    };

    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"sorafs-publication-transport",
    )));
    let http = http()?;
    let idempotency_key = "7a".repeat(32);
    let promote = format!(
        "/v1/sorafs/gateway/compliance/promote?expected_catalog_digest={}&expected_sequence=1",
        "35".repeat(32)
    );
    let json = ("application/json", Some(idempotency_key.as_str()));
    let mut nonces = std::collections::BTreeSet::new();
    for (key, id, path, body, headers) in [
        (
            &*ALICE_KEYPAIR,
            &*ALICE_ID,
            "/v1/sorafs/gateway/compliance/stage",
            norito::json::to_vec("catalog")?,
            json,
        ),
        (
            &*ALICE_KEYPAIR,
            &*ALICE_ID,
            promote.as_str(),
            Vec::new(),
            json,
        ),
        (
            &*BOB_KEYPAIR,
            &*BOB_ID,
            "/v1/sorafs/publish/prepare",
            norito::to_bytes(&[0x65_u8; 32])?,
            ("application/x-norito", None),
        ),
    ] {
        let request = signed_post(
            &http,
            &network,
            "http://127.0.0.1/",
            key,
            path,
            body.clone(),
            headers,
        )?
        .build()?;
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.url().as_str(), format!("http://127.0.0.1{path}"));
        assert_eq!(
            request.body().and_then(reqwest::Body::as_bytes),
            Some(body.as_slice())
        );
        let sent = request.headers();
        assert_eq!(sent["Content-Type"], headers.0);
        assert_eq!(sent["Accept-Encoding"], "identity");
        assert_eq!(
            sent.get("Idempotency-Key")
                .map(|h| h.to_str())
                .transpose()?,
            headers.1
        );
        for name in [
            HEADER_ACCOUNT,
            HEADER_PUBLIC_KEY,
            HEADER_SIGNATURE,
            HEADER_NONCE,
            HEADER_TIMESTAMP_MS,
        ] {
            assert_eq!(sent.get_all(name).iter().count(), 1, "{name}");
        }
        assert!(!sent.contains_key(HEADER_WITNESS));
        assert_eq!(sent[HEADER_ACCOUNT].to_str()?, id.to_canonical_hex()?);
        assert_eq!(
            sent[HEADER_PUBLIC_KEY].to_str()?,
            canonical_public_key_header_value(key.public_key())?
        );
        let nonce = sent[HEADER_NONCE].to_str()?;
        assert!(nonces.insert(nonce.to_owned()));
        let message = canonical_network_request_signature_message(
            &network,
            &Method::POST,
            &path.parse()?,
            &body,
            sent[HEADER_TIMESTAMP_MS].to_str()?.parse()?,
            nonce,
        )?;
        let signature = Signature::from_bytes(&STANDARD.decode(sent[HEADER_SIGNATURE].as_bytes())?);
        signature.verify(key.public_key(), &message)?;
    }
    Ok(())
}

pub fn decode<
    T: for<'de> norito::NoritoDeserialize<'de> + norito::NoritoSerialize + norito::NoritoSchema,
>(
    bytes: &[u8],
    maximum: usize,
) -> Result<T> {
    ensure!(bytes.len() <= maximum, "publication carrier exceeds limit");
    Ok(norito::decode_canonical_with_limits(
        bytes,
        norito::DecodeLimits::new(maximum, maximum, maximum, maximum * 4, 64),
    )?)
}

/// Start trust from the independently constructed signed genesis and its registered roster.
/// The current genesis certificate has no QC; certified successors authenticate its result binding.
pub async fn genesis_checkpoint(
    http: &reqwest::Client,
    network: &Network,
) -> Result<SumeragiFinalityCheckpoint> {
    let provisioned = network.native_genesis_provisioning_bundle()?;
    let manifest: iroha_genesis::RawGenesisTransaction =
        norito::json::from_slice(&provisioned.manifest_json)?;
    let genesis = iroha_genesis::validate_prepared_genesis_bundle(
        &provisioned.signed_wire,
        &manifest,
        &provisioned.public_key,
        provisioned.block_hash,
    )?;
    let validators = genesis
        .validator_pops()
        .iter()
        .map(|(public_key, proof_of_possession)| FinalityValidator {
            public_key: public_key.clone(),
            proof_of_possession: proof_of_possession.clone(),
        })
        .collect::<Vec<_>>();
    ensure!(
        validators.len() == 4,
        "qualification requires exactly four independently registered validators"
    );
    let mut verifier =
        SumeragiFinalityVerifier::new(genesis.block(), network.chain_id().as_ref(), validators)?;
    ensure!(
        NetworkId::from_genesis_hash(genesis.expected_hash()) == network.network_id(),
        "independently constructed genesis differs from network identity"
    );
    let deadline = Instant::now() + DEADLINE;
    // A peer can commit genesis before its Torii listener binds. Establish each
    // endpoint with a read-only proof before the first signed mutation.
    let urls = network.torii_urls();
    let proofs = timeout_at(
        deadline,
        try_join_all(urls.iter().map(|url| finality_proof(http, url, 1))),
    )
    .await??;
    let (proof, witnesses) = proofs
        .split_first()
        .ok_or_else(|| eyre::eyre!("publication requires a genesis finality endpoint"))?;
    let authenticated = verifier.verify(proof)?;
    ensure!(
        authenticated.height() == 1 && authenticated.block().hash() == genesis.expected_hash(),
        "queried checkpoint changed independent signed-genesis identity"
    );
    for witness in witnesses {
        verifier.verify_same_decision(proof, witness)?;
    }
    let checkpoint = verifier.export_checkpoint(proof)?;
    ensure!(
        Instant::now() < deadline,
        "genesis checkpoint verification exceeded its deadline"
    );
    Ok(checkpoint)
}

/// Advance an independently trusted checkpoint to `height` through public full finality.
///
/// Every successor is authenticated from `from`; no response can select the trust root.
/// Compact publication evidence authenticates execution only, so callers that need a later
/// committed floor advance their own checkpoint this way.
pub async fn advance_checkpoint(
    http: &reqwest::Client,
    network: &Network,
    from: &SumeragiFinalityCheckpoint,
    height: u64,
) -> Result<SumeragiFinalityCheckpoint> {
    ensure!(height > from.height(), "a checkpoint only advances");
    let mut verifier = SumeragiFinalityVerifier::from_trusted_checkpoint(
        from,
        &network.network_id(),
        network.chain_id().as_ref(),
    )?;
    let deadline = Instant::now() + DEADLINE;
    let mut tip = None;
    for next in from.height() + 1..=height {
        let proof = timeout_at(
            deadline,
            finality_proof(http, &network.peers()[0].torii_url(), next),
        )
        .await??;
        ensure!(
            verifier.verify(&proof)?.height() == next,
            "finality walk substituted a height"
        );
        tip = Some(proof);
    }
    let tip = tip.ok_or_else(|| eyre::eyre!("checkpoint advance verified no successor"))?;
    Ok(verifier.export_checkpoint(&tip)?)
}

/// How long a readiness poll waits when Torii's rate limit refused it: the response's
/// `Retry-After` seconds, or one second. `None` for any other status.
fn rate_limited(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> Option<Duration> {
    (status == reqwest::StatusCode::TOO_MANY_REQUESTS).then(|| {
        headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .map_or(Duration::from_secs(1), Duration::from_secs)
    })
}

#[test]
fn readiness_rate_limit_honors_retry_after_only_on_429() {
    use reqwest::{
        StatusCode,
        header::{HeaderMap, HeaderValue, RETRY_AFTER},
    };

    let limited = StatusCode::TOO_MANY_REQUESTS;
    let mut headers = HeaderMap::new();
    assert_eq!(
        rate_limited(limited, &headers),
        Some(Duration::from_secs(1))
    );
    headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));
    assert_eq!(
        rate_limited(limited, &headers),
        Some(Duration::from_secs(7))
    );
    assert_eq!(rate_limited(StatusCode::FORBIDDEN, &headers), None);
    headers.insert(RETRY_AFTER, HeaderValue::from_static("invalid"));
    assert_eq!(
        rate_limited(limited, &headers),
        Some(Duration::from_secs(1))
    );
}

/// Read one untrusted public full finality proof, waiting until the height is served.
async fn finality_proof(
    http: &reqwest::Client,
    base: &str,
    height: u64,
) -> Result<SumeragiFinalityProof> {
    let url = format!(
        "{}{}",
        base.trim_end_matches('/'),
        iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY
            .path()
            .replace("{height}", &height.to_string())
    );
    loop {
        let response = match http
            .get(&url)
            .header("Accept", "application/x-norito")
            .send()
            .await
        {
            Ok(response) => response,
            // Startup may observe committed Kura state before Torii binds.
            // Callers bound these readiness retries with their own deadline.
            Err(error) if error.is_connect() => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if response.status() == reqwest::StatusCode::NOT_FOUND
            || response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        if let Some(wait) = rate_limited(response.status(), response.headers()) {
            tokio::time::sleep(wait).await;
            continue;
        }
        ensure!(
            response.status().is_success(),
            "finality endpoint rejected height {height}: {}",
            response.status()
        );
        let maximum = MAX_FINALITY_BLOCK_BYTES + 4 * 1024 * 1024;
        let proof: SumeragiFinalityProof = decode(&bytes(response, maximum).await?, maximum)?;
        ensure!(
            proof.height() == height,
            "finality endpoint substituted height {height}"
        );
        return Ok(proof);
    }
}

fn preparation_ready(status: &ReplicationOrderStatus, require_completion: bool) -> Result<bool> {
    match status {
        ReplicationOrderStatus::Pending => Ok(!require_completion),
        ReplicationOrderStatus::Completed(_) => Ok(true),
        ReplicationOrderStatus::Expired(_) | ReplicationOrderStatus::Cancelled(_) => {
            eyre::bail!("publication order reached terminal status {status:?}")
        }
    }
}

#[test]
fn preparation_distinguishes_assignment_from_completion_and_terminal_refusal() {
    use ReplicationOrderStatus::{Cancelled, Completed, Expired, Pending};
    for require_completion in [false, true] {
        assert_eq!(
            preparation_ready(&Pending, require_completion).unwrap(),
            !require_completion
        );
        assert!(preparation_ready(&Completed(2), require_completion).unwrap());
        for terminal in [Expired(2), Cancelled(2)] {
            assert!(preparation_ready(&terminal, require_completion).is_err());
        }
    }
}

pub async fn preparation(
    http: &reqwest::Client,
    network: &NetworkId,
    base: &str,
    publisher: &KeyPair,
    digest: ManifestDigest,
    complete: bool,
) -> Result<SorafsPublicationPreparationV1> {
    // Completion includes three native provider acknowledgements and has the same 600-second
    // bound as CLI publication. Looking up the initial assignment retains its shorter deadline.
    let budget = if complete {
        Duration::from_secs(600)
    } else {
        DEADLINE
    };
    let stage = if complete { "completion" } else { "assignment" };
    let mut last_http = None;
    let mut last_completions = None;
    timeout_at(Instant::now() + budget, async {
        loop {
            let response = post(
                http,
                network,
                base,
                publisher,
                "v1/sorafs/publish/prepare",
                norito::to_bytes(&digest)?,
            )
            .await?;
            last_http = Some(response.status());
            if response.status() == reqwest::StatusCode::NOT_FOUND
                || response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
                || response.status() == reqwest::StatusCode::ACCEPTED
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            if let Some(wait) = rate_limited(response.status(), response.headers()) {
                tokio::time::sleep(wait).await;
                continue;
            }
            ensure!(
                response.status().is_success(),
                "preparation rejected: {}",
                response.status()
            );
            let row: SorafsPublicationPreparationV1 =
                decode(&bytes(response, 2 * 1024 * 1024).await?, 2 * 1024 * 1024)?;
            ensure!(
                row.pin.digest == digest
                    && row.pin.submitted_by == AccountId::new(publisher.public_key().clone()),
                "preparation identity substituted"
            );
            let acknowledgements = row.order.provider_completions.len();
            if last_completions != Some(acknowledgements) {
                eprintln!("publication {stage}: order {:?}, {acknowledgements} provider completions", row.order.status);
                last_completions = Some(acknowledgements);
            }
            if !preparation_ready(&row.order.status, complete)? {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            return Ok(row);
        }
    })
    .await
    .wrap_err_with(|| format!(
        "publication {stage} exceeded {budget:?}; last HTTP {last_http:?}, provider completions {last_completions:?}"
    ))?
}

pub async fn prove(
    http: &reqwest::Client,
    client: &Client,
    base: &str,
    publisher: &KeyPair,
    row: &SorafsPublicationPreparationV1,
    floor: &SumeragiFinalityCheckpoint,
    completed: bool,
) -> Result<u64> {
    let deadline = Instant::now() + DEADLINE;
    let network = *client.account_client().network_id();
    let challenge = *blake3::hash(&norito::to_bytes(&(
        row.pin.digest,
        completed,
        NONCE.fetch_add(1, Ordering::Relaxed),
    ))?)
    .as_bytes();
    let signed = super::sorafs_network::prepare_transaction(
        client,
        [AssertSorafsPublicationV1 {
            manifest_digest: row.pin.digest,
            order_id: row.order.order_id,
            assignment_revision: row.order.assignment_revision,
            canonical_order_digest: *blake3::hash(&row.order.canonical_order).as_bytes(),
            require_complete: completed,
            challenge,
            minimum_height: floor.height(),
            minimum_block_hash: *floor.block_hash().as_ref(),
        }],
        Metadata::default(),
    )
    .await?;
    client
        .account_client()
        .submit_transaction_and_wait(&signed)
        .await?;
    let selector = SorafsPublicationProofRequestV1 {
        entry_hash: *signed.hash_as_entrypoint().as_ref(),
        floor_height: floor.height(),
        floor_block_hash: *floor.block_hash().as_ref(),
    };
    timeout_at(deadline, async {
        loop {
            let response = post(
                http,
                &network,
                base,
                publisher,
                "v1/sorafs/publish/proof",
                norito::to_bytes(&selector)?,
            )
            .await?;
            if matches!(
                response.status(),
                reqwest::StatusCode::ACCEPTED | reqwest::StatusCode::SERVICE_UNAVAILABLE
            ) {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            if let Some(wait) = rate_limited(response.status(), response.headers()) {
                tokio::time::sleep(wait).await;
                continue;
            }
            ensure!(
                response.status().is_success(),
                "publication proof rejected: {}",
                response.status()
            );
            let proof: SorafsPublicationProofV1 = decode(
                &bytes(response, PUBLICATION_PROOF_MAX_BYTES_V1).await?,
                PUBLICATION_PROOF_MAX_BYTES_V1,
            )?;
            let authenticated = verify_sorafs_publication_v1(&network, floor, &signed, &proof)?;
            ensure!(
                authenticated.completed() == completed,
                "publication phase substituted"
            );
            ensure!(
                authenticated.height() > floor.height(),
                "publication executed at or below its own floor"
            );
            let mut malformed = proof.clone();
            let byte = malformed
                .certificate
                .commit_qc
                .last_mut()
                .ok_or_else(|| eyre::eyre!("publication certificate missing"))?;
            *byte ^= 1;
            ensure!(
                verify_sorafs_publication_v1(&network, floor, &signed, &malformed).is_err(),
                "forged commit certificate accepted"
            );
            ensure!(
                Instant::now() < deadline,
                "publication verification exceeded its deadline"
            );
            return Ok(authenticated.height());
        }
    })
    .await?
}

pub async fn stage(
    http: &reqwest::Client,
    network: &NetworkId,
    base: &str,
    publisher: &KeyPair,
    provider: [u8; 32],
    row: &SorafsPublicationPreparationV1,
    (manifest, plan, payload): (&ManifestV1, &CarBuildPlan, &[u8]),
) -> Result<()> {
    let header = PublisherSourceHeaderV1::new(
        provider,
        *row.order.order_id.as_bytes(),
        row.order.assignment_revision,
        manifest,
        plan,
    )?;
    let header_digest = header.canonical_digest()?;
    let manifest_digest = *manifest.digest()?.as_bytes();
    let requests = std::iter::once(PublisherSourceRequestV1::Metadata(header)).chain(
        plan.chunks.iter().enumerate().map(|(index, chunk)| {
            PublisherSourceRequestV1::Chunk(PublisherSourceChunkRequestV1 {
                provider_id: provider,
                order_id: *row.order.order_id.as_bytes(),
                assignment_revision: row.order.assignment_revision,
                manifest_digest,
                header_digest,
                upload: PublisherSourceUploadV1 {
                    index: u32::try_from(index).expect("fixture chunk index fits u32"),
                    bytes: payload[usize::try_from(chunk.offset)
                        .expect("fixture chunk offset fits usize")
                        ..usize::try_from(chunk.offset).expect("fixture chunk offset fits usize")
                            + usize::try_from(chunk.length)
                                .expect("fixture chunk length fits usize")]
                        .to_vec(),
                },
            })
        }),
    );
    for request in requests {
        let response = post(
            http,
            network,
            base,
            publisher,
            "v1/sorafs/publish/source",
            norito::encode_canonical(&request)?,
        )
        .await?;
        ensure!(
            response.status() == reqwest::StatusCode::NO_CONTENT,
            "staging rejected: {}",
            response.status()
        );
    }
    Ok(())
}
