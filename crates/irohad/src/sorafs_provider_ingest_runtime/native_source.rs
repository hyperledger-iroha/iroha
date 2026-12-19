//! Bounded assignment-authorized native source fallback; one verified chunk is buffered at a time.
use super::*;
use iroha_core::query::provider_ingest_source::{
    PublisherSourceBindingV1, authorize_provider_source_v1, authorize_provider_stream_v1,
    recovery_source_candidates_v1,
};
use iroha_crypto::Signature;
use iroha_data_model::sorafs::publication::SorafsAssignedSourceRequestV1;
use rand::{rand_core::TryRng as _, rngs::SysRng};
use reqwest::Url;
use sorafs_car::publisher::{
    PROVIDER_SOURCE_RESPONSE_MAX_BYTES_V1, ProviderSourceResponseV1, PublisherSourceHeaderV1,
};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct NativeAssignedSourceV1 {
    resolver: Arc<NativeResolverV1>,
    origins: BTreeMap<[u8; 32], Url>,
    ids: Vec<[u8; 32]>,
}
fn rejected() -> ProviderIngestSourceFetchErrorV1 {
    ProviderIngestSourceFetchErrorV1::Rejected
}
pub(super) fn now() -> std::result::Result<u64, ProviderIngestSourceFetchErrorV1> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| rejected())?
            .as_millis(),
    )
    .map_err(|_| rejected())
}
fn origin(text: &str) -> std::result::Result<Url, ProviderIngestSourceFetchErrorV1> {
    let url = Url::parse(text).map_err(|_| rejected())?;
    if text.len() > 2048
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.port() == Some(0)
        || !(url.scheme() == "https"
            || url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "::1")))
    {
        return Err(rejected());
    }
    Ok(url)
}
impl NativeAssignedSourceV1 {
    pub(super) fn new(resolver: Arc<NativeResolverV1>) -> Result<Self> {
        let mut origins = BTreeMap::new();
        for (provider, endpoint) in &resolver.config.native_source_origins {
            let mut id = [0; 32];
            hex::decode_to_slice(provider, &mut id)
                .map_err(|_| eyre::eyre!("native source provider id rejected"))?;
            if id == [0; 32] || id == *resolver.provider.as_bytes() || hex::encode(id) != *provider
            {
                bail!("native source provider id rejected");
            }
            origins.insert(
                id,
                origin(endpoint).map_err(|_| eyre::eyre!("native source origin rejected"))?,
            );
        }
        let ids = origins.keys().copied().collect();
        Ok(Self {
            resolver,
            origins,
            ids,
        })
    }
}
impl ProviderIngestAuthenticatedSourceRuntimeV1 for NativeAssignedSourceV1 {
    fn runtime_handle(&self) -> &str {
        &self.resolver.config.authenticated_source_fetch_handle
    }
    fn qualification(
        &self,
    ) -> std::result::Result<
        ProviderIngestRuntimeProviderQualificationV1,
        ProviderIngestSourceFetchErrorV1,
    > {
        Ok(configured_authenticated_source_qualification(
            &self.resolver.config,
        ))
    }
    fn source_provider_ids(&self) -> &[[u8; 32]] {
        &self.ids
    }
    fn check_readiness(&self) -> std::result::Result<(), ProviderIngestSourceFetchErrorV1> {
        Ok(())
    }
}
impl ProviderIngestAuthenticatedSourceFetchV1 for NativeAssignedSourceV1 {
    type Fetched = VerifiedProviderIngestPayloadV1;
    fn recovery_sources(
        &self,
        authorization: FinalizedProviderIngestAuthorizationV1,
    ) -> ProviderIngestFutureV1<'_, Vec<[u8; 32]>> {
        let resolver = Arc::clone(&self.resolver);
        let configured = self.ids.clone();
        Box::pin(async move {
            crate::panic_recovery::join_recoverable(
                crate::panic_recovery::spawn_blocking_recoverable(move || {
                    if authorization.provider_id() != *resolver.provider.as_bytes()
                        || authorization.musubi_context().is_some()
                    {
                        return Vec::new();
                    }
                    let (Ok(state), Ok(time)) = (resolver.state(), now()) else {
                        return Vec::new();
                    };
                    let binding = PublisherSourceBindingV1 {
                        provider_id: resolver.provider,
                        order_id: ReplicationOrderId::new(authorization.order_id()),
                        manifest_digest:
                            iroha_data_model::sorafs::pin_registry::ManifestDigest::new(
                                authorization.manifest_digest(),
                            ),
                        assignment_revision: 1,
                    };
                    let mut sources =
                        recovery_source_candidates_v1(&state.view(), &binding, time / 1000)
                            .unwrap_or_default();
                    // This only narrows the candidate list. Both endpoints still
                    // authorize every request against a fresh signed chain view.
                    sources.retain(|id| configured.binary_search(id).is_ok());
                    sources
                }),
            )
            .await
            .unwrap_or_default()
        })
    }
    fn fetch(
        &self,
        request: ProviderIngestSourceRequestV1,
    ) -> ProviderIngestFutureV1<
        '_,
        std::result::Result<Self::Fetched, ProviderIngestSourceFetchErrorV1>,
    > {
        let resolver = Arc::clone(&self.resolver);
        let origins = self.origins.clone();
        Box::pin(async move {
            // A timed-out async waiter cannot cancel queued blocking work.
            // Charge queue time to the same deadline as every request and read.
            let deadline = Instant::now()
                .checked_add(Duration::from_millis(
                    resolver.config.source_operation_timeout_ms,
                ))
                .ok_or_else(rejected)?;
            crate::panic_recovery::join_recoverable(
                crate::panic_recovery::spawn_blocking_recoverable(move || {
                    if Instant::now() >= deadline {
                        return Err(ProviderIngestSourceFetchErrorV1::Unavailable);
                    }
                    let authorization = request.authorization();
                    if authorization.provider_id() != *resolver.provider.as_bytes() {
                        return Err(rejected());
                    }
                    let state = resolver.state().map_err(|_| rejected())?;
                    let revision = {
                        let view = state.view();
                        let order = view
                            .world()
                            .replication_orders()
                            .get(&ReplicationOrderId::new(authorization.order_id()))
                            .ok_or_else(rejected)?;
                        order.assignment_revision
                    };
                    let floor = authorization.admission_finalized_cursor();
                    let wire = SorafsAssignedSourceRequestV1 {
                        target_provider: authorization.provider_id(),
                        source_provider: [0; 32],
                        order_id: authorization.order_id(),
                        assignment_revision: revision,
                        manifest_digest: authorization.manifest_digest(),
                        chunk_index: None,
                        floor_height: floor.height,
                        floor_block_hash: floor.block_hash,
                    };
                    let candidates = request
                        .sources_in_attempt_order()
                        .filter_map(|id| origins.get(id).map(|origin| (*id, origin.clone())))
                        .collect::<Vec<_>>();
                    let client = reqwest::blocking::Client::builder()
                        .no_proxy()
                        .no_gzip()
                        .no_brotli()
                        .no_deflate()
                        .no_zstd()
                        .redirect(reqwest::redirect::Policy::none())
                        .retry(reqwest::retry::never())
                        .connect_timeout(Duration::from_secs(5))
                        .build()
                        .map_err(|_| rejected())?;
                    let read_resolver = Arc::clone(&resolver);
                    let mut peers = SourcePeers {
                        candidates,
                        deadline,
                        fetch: move |origin: &Url,
                                     request: &SorafsAssignedSourceRequestV1,
                                     until: Instant| {
                            fetch_response(&resolver, &client, origin, request, until)
                        },
                    };
                    let (metadata_request, (header, manifest, plan)) =
                        peers.verified(wire, |response| {
                            let ProviderSourceResponseV1::Metadata(header) = response else {
                                return None;
                            };
                            let (manifest, plan) = header.verify().ok()?;
                            if manifest.digest().ok()?.as_bytes()
                                != &authorization.manifest_digest()
                                || manifest.root_cid != authorization.manifest_cid()
                                || manifest.content_length != authorization.content_length()
                                || manifest.chunk_digest_sha3_256
                                    != authorization.chunk_digest_sha3_256()
                                || manifest.por_root != authorization.por_root()
                                || format!(
                                    "{}.{}@{}",
                                    manifest.chunking.namespace,
                                    manifest.chunking.name,
                                    manifest.chunking.semver
                                ) != authorization.chunker_handle()
                                || plan.chunk_profile
                                    != sorafs_manifest::validate_registered_chunker_profile(
                                        &manifest.chunking,
                                    )
                                    .ok()?
                                    .profile
                            {
                                return None;
                            }
                            Some((header, manifest, plan))
                        })?;
                    // Storage additionally checks the complete CAR, payload, PoR and PDP before pinning.
                    let reader = AssignedChunkReaderV1::new(
                        peers,
                        metadata_request,
                        header,
                        move |metadata, contributors| {
                            let state = read_resolver.state().map_err(|_| rejected())?;
                            authorize_provider_stream_v1(
                                &state.view(),
                                &read_resolver.completion_signer,
                                metadata,
                                contributors,
                                now()? / 1000,
                            )
                            .map_err(authorization_error)
                        },
                    );
                    Ok(VerifiedProviderIngestPayloadV1::with_publication_check(
                        manifest,
                        plan,
                        reader,
                        |stream| stream.check(),
                    ))
                }),
            )
            .await
            .map_err(|_| ProviderIngestSourceFetchErrorV1::Unavailable)?
        })
    }
}

fn fetch_response(
    resolver: &NativeResolverV1,
    client: &reqwest::blocking::Client,
    endpoint: &Url,
    request: &SorafsAssignedSourceRequestV1,
    deadline: Instant,
) -> std::result::Result<ProviderSourceResponseV1, ProviderIngestSourceFetchErrorV1> {
    if Instant::now() >= deadline {
        return Err(rejected());
    }
    let state = resolver.state().map_err(|_| rejected())?;
    authorize_provider_source_v1(
        &state.view(),
        &resolver.completion_signer,
        request,
        now()? / 1000,
    )
    .map_err(authorization_error)?;
    if Instant::now() >= deadline {
        return Err(rejected());
    }
    let url = endpoint
        .join("v1/sorafs/provider/source")
        .map_err(|_| rejected())?;
    let bytes = norito::to_bytes(request).map_err(|_| rejected())?;
    let timestamp = now()?;
    let mut entropy = [0; 32];
    SysRng
        .try_fill_bytes(&mut entropy)
        .map_err(|_| rejected())?;
    let nonce = hex::encode(entropy);
    let message = iroha_torii::canonical_network_request_signature_message(
        state.network_id_ref(),
        &reqwest::Method::POST,
        &url.as_str().parse().map_err(|_| rejected())?,
        &bytes,
        timestamp,
        &nonce,
    )
    .map_err(|_| rejected())?;
    let signature =
        Signature::try_new(resolver.key.private_key(), &message).map_err(|_| rejected())?;
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(rejected)?;
    let headers = crate::sorafs_repair_source::canonical_node_request_headers(
        &resolver.completion_signer,
        &resolver.key,
        &signature,
        timestamp,
        nonce,
    )
    .ok_or_else(rejected)?;
    let mut http = client
        .post(url)
        .timeout(remaining)
        .header("Content-Type", "application/x-norito")
        .header("Accept-Encoding", "identity");
    for (name, value) in headers {
        http = http.header(name, value);
    }
    let mut response = http.body(bytes).send().map_err(|_| rejected())?;
    // A source whose signed-request replay window or query admission is full can serve the same
    // request shortly; report it as temporarily unavailable rather than as a rejection.
    if source_busy(response.status()) {
        return Err(ProviderIngestSourceFetchErrorV1::Unavailable);
    }
    if !response.status().is_success() {
        return Err(rejected());
    }
    if response.headers().get_all("Content-Type").iter().count() != 1
        || response
            .headers()
            .get("Content-Type")
            .is_none_or(|value| value != "application/x-norito")
        || response
            .headers()
            .get_all("Content-Encoding")
            .iter()
            .count()
            > 1
        || response
            .headers()
            .get("Content-Encoding")
            .is_some_and(|value| value != "identity")
        || response
            .content_length()
            .is_some_and(|length| length > PROVIDER_SOURCE_RESPONSE_MAX_BYTES_V1 as u64)
    {
        return Err(ProviderIngestSourceFetchErrorV1::ContentRejected);
    }
    let mut bytes = Vec::new();
    response
        .by_ref()
        .take(PROVIDER_SOURCE_RESPONSE_MAX_BYTES_V1 as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| rejected())?;
    if Instant::now() >= deadline {
        return Err(rejected());
    }
    let result = ProviderSourceResponseV1::decode(&bytes)
        .map_err(|_| ProviderIngestSourceFetchErrorV1::ContentRejected)?;
    authorize_provider_source_v1(
        &state.view(),
        &resolver.completion_signer,
        request,
        now()? / 1000,
    )
    .map_err(authorization_error)?;
    Ok(result)
}

// First and longest wait before re-requesting a chunk from a source that answered busy.
const SOURCE_BUSY_RETRY_INITIAL_V1: Duration = Duration::from_millis(250);
const SOURCE_BUSY_RETRY_MAX_V1: Duration = Duration::from_secs(8);

fn source_busy(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE
    )
}

// Sleep `delay` and double it (capped) when the attempt deadline still allows a retry after it.
fn wait_for_busy_source(delay: &mut Duration, deadline: Instant) -> bool {
    let wait = *delay;
    if Instant::now()
        .checked_add(wait)
        .is_none_or(|resume| resume >= deadline)
    {
        return false;
    }
    std::thread::sleep(wait);
    *delay = next_busy_retry_delay(wait);
    true
}

fn next_busy_retry_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(SOURCE_BUSY_RETRY_MAX_V1)
}

fn response_matches_request(
    response: &ProviderSourceResponseV1,
    request: &SorafsAssignedSourceRequestV1,
) -> bool {
    match (response, request.chunk_index) {
        (ProviderSourceResponseV1::Metadata(header), None) => {
            let provider_matches = header.provider_id == request.target_provider;
            provider_matches
                && header.order_id == request.order_id
                && header.assignment_revision == request.assignment_revision
        }
        (ProviderSourceResponseV1::Chunk(upload), Some(index)) if upload.index == index => true,
        _ => false,
    }
}

// Divide the remaining deadline among untried peers. Fast refusals leave
// unused time for the next peer and all subsequent chunks.
fn peer_deadline(now: Instant, deadline: Instant, remaining: usize) -> Option<Instant> {
    let share = deadline
        .checked_duration_since(now)?
        .checked_div(u32::try_from(remaining).ok()?)?;
    (!share.is_zero()).then(|| now + share)
}

type SourceResult<T> = std::result::Result<T, ProviderIngestSourceFetchErrorV1>;

struct SourcePeers<F> {
    candidates: Vec<([u8; 32], Url)>,
    deadline: Instant,
    fetch: F,
}

impl<F> SourcePeers<F>
where
    F: FnMut(
        &Url,
        &SorafsAssignedSourceRequestV1,
        Instant,
    ) -> SourceResult<ProviderSourceResponseV1>,
{
    fn verified<T>(
        &mut self,
        mut request: SorafsAssignedSourceRequestV1,
        accept: impl Fn(ProviderSourceResponseV1) -> Option<T>,
    ) -> SourceResult<(SorafsAssignedSourceRequestV1, T)> {
        let mut exhausted = ProviderIngestSourceFetchErrorV1::Unavailable;
        let mut delay = SOURCE_BUSY_RETRY_INITIAL_V1;
        loop {
            let mut busy = false;
            for index in 0..self.candidates.len() {
                let Some(until) =
                    peer_deadline(Instant::now(), self.deadline, self.candidates.len() - index)
                else {
                    break;
                };
                let (provider, origin) = &self.candidates[index];
                request.source_provider = *provider;
                match (self.fetch)(origin, &request, until) {
                    Ok(response) if Instant::now() < until => {
                        if response_matches_request(&response, &request)
                            && let Some(value) = accept(response)
                        {
                            if Instant::now() >= until {
                                continue;
                            }
                            // Try the last healthy source first for the next chunk.
                            self.candidates.swap(0, index);
                            return Ok((request, value));
                        }
                        exhausted = ProviderIngestSourceFetchErrorV1::ContentRejected;
                    }
                    Err(ProviderIngestSourceFetchErrorV1::ContentRejected) => {
                        exhausted = ProviderIngestSourceFetchErrorV1::ContentRejected;
                    }
                    Err(ProviderIngestSourceFetchErrorV1::Unavailable) => busy = true,
                    _ => {}
                }
            }
            // Preserve staged chunks on transient backpressure. A metadata
            // miss can be deferred without discarding a partial transfer.
            if !busy
                || request.chunk_index.is_none()
                || !wait_for_busy_source(&mut delay, self.deadline)
            {
                // A bad payload uses the bounded retry budget even if another
                // peer was busy. Only a clean absence can defer indefinitely.
                return Err(exhausted);
            }
        }
    }
}

// Track the contributors to this stream. Failed requests and corrupt
// responses do not add a dependency on a peer.
struct AssignedChunkReaderV1<F, A> {
    peers: SourcePeers<F>,
    metadata_request: SorafsAssignedSourceRequestV1,
    header: PublisherSourceHeaderV1,
    contributors: Vec<[u8; 32]>,
    index: usize,
    chunk: io::Cursor<Vec<u8>>,
    authorize: A,
    failed: bool,
}

impl<F, A> AssignedChunkReaderV1<F, A>
where
    F: FnMut(
        &Url,
        &SorafsAssignedSourceRequestV1,
        Instant,
    ) -> SourceResult<ProviderSourceResponseV1>,
    A: FnMut(&SorafsAssignedSourceRequestV1, &[[u8; 32]]) -> SourceResult<()>,
{
    fn new(
        peers: SourcePeers<F>,
        metadata_request: SorafsAssignedSourceRequestV1,
        header: PublisherSourceHeaderV1,
        authorize: A,
    ) -> Self {
        Self {
            peers,
            metadata_request,
            header,
            contributors: vec![metadata_request.source_provider],
            index: 0,
            chunk: io::Cursor::new(Vec::new()),
            authorize,
            failed: false,
        }
    }

    fn check(&mut self) -> io::Result<()> {
        if self.failed
            || Instant::now() >= self.peers.deadline
            || (self.authorize)(&self.metadata_request, &self.contributors).is_err()
            || Instant::now() >= self.peers.deadline
        {
            self.failed = true;
            return Err(io::Error::other(
                "native assigned source authority unavailable",
            ));
        }
        Ok(())
    }

    fn read_current(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        if self.chunk.position() == self.chunk.get_ref().len() as u64
            && self.index < self.header.chunks.len()
        {
            self.chunk = io::Cursor::new(Vec::new());
            let mut request = self.metadata_request;
            request.chunk_index = Some(
                u32::try_from(self.index)
                    .map_err(|_| io::Error::other("native source index rejected"))?,
            );
            let (source, bytes) = self
                .peers
                .verified(request, |response| match response {
                    ProviderSourceResponseV1::Chunk(upload)
                        if verified_chunk(&self.header, self.index, &upload) =>
                    {
                        Some(upload.bytes)
                    }
                    _ => None,
                })
                .map_err(|_| io::Error::other("native assigned source unavailable"))?;
            if let Err(index) = self.contributors.binary_search(&source.source_provider) {
                self.contributors.insert(index, source.source_provider);
            }
            self.chunk = io::Cursor::new(bytes);
            self.index += 1;
        }
        let count = self.chunk.read(output)?;
        if let Err(error) = self.check() {
            output[..count].fill(0);
            return Err(error);
        }
        Ok(count)
    }
}

impl<F, A> Read for AssignedChunkReaderV1<F, A>
where
    F: FnMut(
        &Url,
        &SorafsAssignedSourceRequestV1,
        Instant,
    ) -> SourceResult<ProviderSourceResponseV1>,
    A: FnMut(&SorafsAssignedSourceRequestV1, &[[u8; 32]]) -> SourceResult<()>,
{
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.failed {
            return Err(io::Error::other("native assigned source already failed"));
        }
        let result = self.read_current(output);
        self.failed = result.is_err();
        result
    }
}

fn verified_chunk(
    header: &PublisherSourceHeaderV1,
    index: usize,
    upload: &sorafs_car::publisher::PublisherSourceUploadV1,
) -> bool {
    usize::try_from(upload.index).ok() == Some(index)
        && header.chunks.get(index).is_some_and(|chunk| {
            upload.bytes.len() == chunk.length as usize
                && blake3::hash(&upload.bytes).as_bytes() == &chunk.digest
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn configured_peer_is_not_recovery_evidence_before_state_binding() {
        use iroha_data_model::sorafs::pin_registry::ManifestRootCid;

        let mut config =
            crate::sorafs_provider_ingest_runtime::tests::native_attestation_test_config();
        config
            .native_source_origins
            .insert(hex::encode([3; 32]), "https://source.example".into());
        let expected_qualification = configured_authenticated_source_qualification(&config);
        let key = Arc::new(
            KeyPair::try_from_seed(vec![0x31; 32], iroha_crypto::Algorithm::Ed25519).unwrap(),
        );
        let resolver = Arc::new(NativeResolverV1 {
            config,
            provider: ProviderId::new([1; 32]),
            completion_signer: AccountId::new(key.public_key().clone()),
            key,
            state: Arc::new(OnceLock::new()),
        });
        let adapter = AuthenticatedSourceAdapterV1 {
            source: Arc::new(NativeAssignedSourceV1::new(resolver).unwrap()),
            expected_qualification,
        };
        let authorization = FinalizedProviderIngestAuthorizationV1::from_finalized_state(
            1,
            [2; 32],
            [1; 32],
            ReplicationOrderV1::recovery_id(&[4; 32], "REP-LOST-1"),
            [4; 32],
            ManifestRootCid::from_blake3_digest([5; 32])
                .unwrap()
                .as_bytes()
                .to_vec(),
            "sorafs.sf1@1.0.0".into(),
            [6; 32],
            [7; 32],
            1,
        )
        .unwrap();
        assert_eq!(adapter.source.source_provider_ids(), &[[3; 32]]);
        assert!(adapter.recovery_sources(authorization).await.is_empty());
    }
    #[test]
    fn source_chunk_matches_the_retained_ordinal_length_and_commitment() {
        use sorafs_car::publisher::{PublisherSourceChunkV1, PublisherSourceUploadV1};
        let bytes = b"one authenticated chunk".to_vec();
        let header = PublisherSourceHeaderV1 {
            version: 1,
            provider_id: [1; 32],
            order_id: [2; 32],
            assignment_revision: 1,
            manifest_bytes: Vec::new(),
            payload_digest: *blake3::hash(&bytes).as_bytes(),
            chunks: vec![PublisherSourceChunkV1 {
                offset: 0,
                length: u32::try_from(bytes.len()).expect("fixture chunk fits u32"),
                digest: *blake3::hash(&bytes).as_bytes(),
            }],
            files: Vec::new(),
        };
        let mut upload = PublisherSourceUploadV1 { index: 0, bytes };
        assert!(verified_chunk(&header, 0, &upload));
        assert!(!verified_chunk(&header, 1, &upload));
        upload.index = 1;
        assert!(!verified_chunk(&header, 0, &upload));
        upload.index = 0;
        upload.bytes[0] ^= 0x80;
        assert!(!verified_chunk(&header, 0, &upload));
        upload.bytes[0] ^= 0x80;
        upload.bytes.pop();
        assert!(!verified_chunk(&header, 0, &upload));

        let mut request = SorafsAssignedSourceRequestV1 {
            target_provider: header.provider_id,
            source_provider: [3; 32],
            order_id: header.order_id,
            assignment_revision: header.assignment_revision,
            manifest_digest: [4; 32],
            chunk_index: None,
            floor_height: 1,
            floor_block_hash: [5; 32],
        };
        let metadata = ProviderSourceResponseV1::Metadata(header);
        let chunk = ProviderSourceResponseV1::Chunk(upload);
        assert!(response_matches_request(&metadata, &request));
        assert!(!response_matches_request(&chunk, &request));
        request.chunk_index = Some(0);
        assert!(!response_matches_request(&metadata, &request));
        assert!(response_matches_request(&chunk, &request));
        request.chunk_index = Some(1);
        assert!(!response_matches_request(&chunk, &request));
        request.chunk_index = None;
        request.assignment_revision += 1;
        assert!(!response_matches_request(&metadata, &request));
    }
    #[test]
    fn busy_sources_are_retried_with_capped_backoff_inside_the_deadline() {
        assert!(source_busy(reqwest::StatusCode::TOO_MANY_REQUESTS));
        assert!(source_busy(reqwest::StatusCode::SERVICE_UNAVAILABLE));
        for status in [
            reqwest::StatusCode::OK,
            reqwest::StatusCode::FORBIDDEN,
            reqwest::StatusCode::NOT_FOUND,
            reqwest::StatusCode::PAYLOAD_TOO_LARGE,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        ] {
            assert!(
                !source_busy(status),
                "{status} is not a transient busy answer"
            );
        }
        // Each wait doubles the next one, up to the cap.
        let mut delay = Duration::from_millis(1);
        assert!(wait_for_busy_source(
            &mut delay,
            Instant::now() + Duration::from_secs(30)
        ));
        assert_eq!(delay, Duration::from_millis(2));
        assert_eq!(
            next_busy_retry_delay(
                SOURCE_BUSY_RETRY_MAX_V1
                    .checked_sub(Duration::from_millis(1))
                    .expect("the retry cap exceeds one millisecond")
            ),
            SOURCE_BUSY_RETRY_MAX_V1
        );
        assert_eq!(
            next_busy_retry_delay(SOURCE_BUSY_RETRY_MAX_V1),
            SOURCE_BUSY_RETRY_MAX_V1
        );
        // A wait that would reach the attempt deadline fails the read instead of sleeping.
        let mut long = SOURCE_BUSY_RETRY_MAX_V1;
        let started = Instant::now();
        assert!(!wait_for_busy_source(
            &mut long,
            Instant::now() + Duration::from_millis(5)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(long, SOURCE_BUSY_RETRY_MAX_V1);
    }
    #[test]
    fn native_source_origins_require_explicit_tls_or_local_loopback() {
        for source in [
            "https://provider.example/",
            "http://127.0.0.1:8080/",
            "http://[::1]:8080/",
        ] {
            assert!(origin(source).is_ok());
        }
        for source in [
            "http://localhost:8080/",
            "http://provider.example/",
            "https://user@provider.example/",
            "https://provider.example/path",
            "https://provider.example/?q=secret",
            "https://provider.example/#secret",
        ] {
            assert!(origin(source).is_err());
        }
    }
}

fn authorization_error(
    error: iroha_core::query::provider_ingest_source::ProviderSourceAuthorizationErrorV1,
) -> ProviderIngestSourceFetchErrorV1 {
    use iroha_core::query::provider_ingest_source::ProviderSourceAuthorizationErrorV1;
    match error {
        ProviderSourceAuthorizationErrorV1::Rejected => rejected(),
        ProviderSourceAuthorizationErrorV1::Deferred => {
            ProviderIngestSourceFetchErrorV1::Unavailable
        }
    }
}

#[test]
fn source_fetch_retains_a_local_authority_failure() {
    use iroha_core::query::provider_ingest_source::ProviderSourceAuthorizationErrorV1::{
        Deferred, Rejected,
    };
    assert!(matches!(
        authorization_error(Deferred),
        ProviderIngestSourceFetchErrorV1::Unavailable
    ));
    assert!(matches!(
        authorization_error(Rejected),
        ProviderIngestSourceFetchErrorV1::Rejected
    ));
}

#[cfg(test)]
#[path = "native_source/transfer_tests.rs"]
mod transfer_tests;
