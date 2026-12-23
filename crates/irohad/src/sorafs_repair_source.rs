//! Production remote repair reader authenticated by current native leases and signed adverts.

use crate::SharedSoraFsProviderCache;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_config::parameters::actual::SorafsRepairSource;
use iroha_core::{query::repair_source::authorize_repair_source_v1, state::State};
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair, Signature};
use iroha_data_model::{account::AccountId, sorafs::repair_source::RepairSourceRequestV1};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use reqwest::Url;
use sorafs_manifest::EndpointKind;
use sorafs_node::{
    RepairChunkPayload, RepairOrchestrator, RepairOrchestratorError,
    native_repair_worker::NativeRepairExecutionContextV1,
    store::{ChunkFileRecord, StoredManifest},
};
use std::{
    collections::BTreeMap,
    io::Read as _,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Configured source service. Private credentials and endpoints are never formatted.
pub struct NativeRepairSourceV1 {
    state: Arc<State>,
    cache: SharedSoraFsProviderCache,
    authority: AccountId,
    key: KeyPair,
    origins: BTreeMap<[u8; 32], Url>,
    timeout: Duration,
}
impl std::fmt::Debug for NativeRepairSourceV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeRepairSourceV1 { private runtime }")
    }
}
fn rejected() -> RepairOrchestratorError {
    RepairOrchestratorError::other("authenticated repair source rejected")
}
fn unavailable() -> RepairOrchestratorError {
    RepairOrchestratorError::other("authenticated repair source unavailable")
}

fn repair_authority_failure(
    error: iroha_core::query::repair_source::RepairSourceAuthorizationErrorV1,
) -> RepairOrchestratorError {
    use iroha_core::query::repair_source::RepairSourceAuthorizationErrorV1;
    match error {
        RepairSourceAuthorizationErrorV1::Rejected => rejected(),
        RepairSourceAuthorizationErrorV1::Deferred => unavailable(),
    }
}

#[test]
fn repair_source_does_not_report_an_incomplete_admission_as_rejection() {
    use iroha_core::query::repair_source::RepairSourceAuthorizationErrorV1::{Deferred, Rejected};
    assert_eq!(
        repair_authority_failure(Deferred).to_string(),
        unavailable().to_string()
    );
    assert_eq!(
        repair_authority_failure(Rejected).to_string(),
        rejected().to_string()
    );
    assert_ne!(unavailable().to_string(), rejected().to_string());
}

fn now_ms() -> Result<u64, RepairOrchestratorError> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| rejected())?
            .as_millis(),
    )
    .map_err(|_| rejected())
}
fn origin(text: &str) -> Result<Url, RepairOrchestratorError> {
    let url = Url::parse(text).map_err(|_| rejected())?;
    let numeric_loopback = url
        .host_str()
        .and_then(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|address| address.is_loopback());
    if !(url.scheme() == "https" || url.scheme() == "http" && numeric_loopback)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.port() == Some(0)
        || text.len() > 2048
    {
        return Err(rejected());
    }
    Ok(url)
}

/// Ask the sources for one chunk, starting with the one at `first`, which last answered.
///
/// The time left is divided among the sources not asked yet, so one that accepts a request
/// and then stalls cannot keep the others from being asked. When no source answered, the ones
/// that ran out of their share are asked again with the time the others left unused. A source
/// that answers becomes the first one for the next chunk.
fn fetch_from_any<S, T>(
    sources: &[S],
    first: &mut usize,
    deadline: Instant,
    mut fetch: impl FnMut(&S, Instant) -> Result<T, RepairOrchestratorError>,
) -> Option<T> {
    let mut waiting: Vec<_> = (0..sources.len())
        .map(|asked| (*first + asked) % sources.len())
        .collect();
    while !waiting.is_empty() {
        let mut out_of_time = Vec::new();
        for (asked, index) in waiting.iter().copied().enumerate() {
            let now = Instant::now();
            let unasked = u32::try_from(waiting.len() - asked).ok()?;
            let share = deadline.checked_duration_since(now)? / unasked;
            if share.is_zero() {
                return None;
            }
            let until = now + share;
            if let Ok(value) = fetch(&sources[index], until) {
                *first = index;
                return Some(value);
            }
            if Instant::now() >= until {
                out_of_time.push(index);
            }
        }
        waiting = out_of_time;
    }
    None
}

fn distinct_chunks<'a>(
    chunks: &[&'a ChunkFileRecord],
) -> Result<BTreeMap<[u8; 32], &'a ChunkFileRecord>, RepairOrchestratorError> {
    let mut unique: BTreeMap<[u8; 32], &'a ChunkFileRecord> = BTreeMap::new();
    for chunk in chunks {
        if unique
            .insert(chunk.digest, *chunk)
            .is_some_and(|previous| previous.length != chunk.length)
        {
            return Err(rejected());
        }
    }
    Ok(unique)
}
fn load_key(
    path: &std::path::Path,
    authority: &AccountId,
) -> Result<KeyPair, RepairOrchestratorError> {
    let bytes =
        crate::runtime_credential::load_bounded_runtime_credential_v1(path, 2, 16 * 1024 + 256)
            .map_err(|_| rejected())?;
    let text = std::str::from_utf8(bytes.strip_suffix(b"\n").ok_or_else(rejected)?)
        .map_err(|_| rejected())?;
    let private: ExposedPrivateKey = text.parse().map_err(|_| rejected())?;
    let canonical =
        zeroize::Zeroizing::new(private.try_to_multihash_string().map_err(|_| rejected())?);
    if canonical.as_str() != text {
        return Err(rejected());
    }
    let key = KeyPair::from_private_key(private.0).map_err(|_| rejected())?;
    if !matches!(
        key.public_key().algorithm(),
        Algorithm::Ed25519 | Algorithm::MlDsa
    ) || authority.bind_signer_key(key.public_key()).is_err()
    {
        return Err(rejected());
    }
    Ok(key)
}

impl NativeRepairSourceV1 {
    /// Load one configured software reader after native State and the live discovery cache exist.
    ///
    /// # Errors
    /// Rejects invalid origins, malformed provider identities and unsafe or mismatched credentials.
    pub fn new(
        config: &SorafsRepairSource,
        state: Arc<State>,
        cache: SharedSoraFsProviderCache,
    ) -> Result<Self, RepairOrchestratorError> {
        if !(100..=120_000).contains(&config.timeout_ms)
            || config.origins.is_empty()
            || config.origins.len() > 16
        {
            return Err(rejected());
        }
        let mut origins = BTreeMap::new();
        for (provider, endpoint) in &config.origins {
            let mut id = [0; 32];
            hex::decode_to_slice(provider, &mut id).map_err(|_| rejected())?;
            if id == [0; 32]
                || hex::encode(id) != *provider
                || origins.insert(id, origin(endpoint)?).is_some()
            {
                return Err(rejected());
            }
        }
        let key = load_key(&config.credential, &config.authority)?;
        Ok(Self {
            state,
            cache,
            authority: config.authority.clone(),
            key,
            origins,
            timeout: Duration::from_millis(config.timeout_ms),
        })
    }
    fn authorize(
        &self,
        request: &RepairSourceRequestV1,
        endpoint: &Url,
        deadline: Instant,
    ) -> Result<(), RepairOrchestratorError> {
        if Instant::now() >= deadline {
            return Err(rejected());
        }
        let now = now_ms()?;
        authorize_repair_source_v1(&self.state.view(), &self.authority, request, now)
            .map_err(repair_authority_failure)?;
        // A reader holds this lock only briefly; that is no reason to skip a source.
        let mut cache = loop {
            if let Ok(cache) = self.cache.try_write() {
                break cache;
            }
            if Instant::now() >= deadline {
                return Err(unavailable());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        cache.prune_stale(now / 1000).map_err(|_| unavailable())?;
        let record = cache
            .record_by_provider(&request.source_provider)
            .ok_or_else(rejected)?;
        let advert = record.advert();
        if !advert.body.endpoints.iter().any(|advert| {
            advert.kind == EndpointKind::Torii
                && endpoint.host_str() == Some(advert.host_pattern.as_str())
        }) {
            return Err(rejected());
        }
        Ok(())
    }

    fn fetch(
        &self,
        client: &reqwest::blocking::Client,
        request: &RepairSourceRequestV1,
        base: &Url,
        deadline: Instant,
    ) -> Result<RepairChunkPayload, RepairOrchestratorError> {
        self.authorize(request, base, deadline)?;
        let url = base
            .join("/v1/sorafs/repair/source")
            .map_err(|_| rejected())?;
        let body = norito::encode_canonical(request).map_err(|_| rejected())?;
        let timestamp = now_ms()?;
        let mut entropy = [0; 32];
        SysRng
            .try_fill_bytes(&mut entropy)
            .map_err(|_| rejected())?;
        let nonce = hex::encode(entropy);
        let uri = url.path().parse().map_err(|_| rejected())?;
        let message = iroha_torii::canonical_network_request_signature_message(
            self.state.network_id_ref(),
            &iroha_torii::Method::POST,
            &uri,
            &body,
            timestamp,
            &nonce,
        )
        .map_err(|_| rejected())?;
        let signature =
            Signature::try_new(self.key.private_key(), &message).map_err(|_| rejected())?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(rejected)?;
        let headers = canonical_node_request_headers(
            &self.authority,
            &self.key,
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
        let mut response = http.body(body).send().map_err(|_| rejected())?;
        if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            return Err(unavailable());
        }
        if !response.status().is_success()
            || response
                .headers()
                .get("Content-Encoding")
                .is_some_and(|value| value != "identity")
            || response
                .content_length()
                .is_some_and(|length| length != u64::from(request.chunk_length))
        {
            return Err(rejected());
        }
        let mut bytes = Vec::with_capacity(request.chunk_length as usize);
        (&mut response)
            .take(u64::from(request.chunk_length) + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| rejected())?;
        if bytes.len() != request.chunk_length as usize
            || blake3::hash(&bytes).as_bytes() != &request.chunk_digest
        {
            return Err(rejected());
        }
        self.authorize(request, base, deadline)?;
        Ok(RepairChunkPayload {
            digest: request.chunk_digest,
            bytes,
            source: None,
        })
    }
}
impl RepairOrchestrator for NativeRepairSourceV1 {
    fn rehydrate_missing_chunks(
        &self,
        context: &NativeRepairExecutionContextV1,
        _manifest: &StoredManifest,
        chunks: &[&ChunkFileRecord],
        sink: &mut dyn FnMut(RepairChunkPayload) -> Result<(), RepairOrchestratorError>,
    ) -> Result<(), RepairOrchestratorError> {
        if context.network_id != *self.state.network_id_ref()
            || context.lease_owner_account != self.authority.to_string()
        {
            return Err(rejected());
        }
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(rejected)?;
        // This trait is called by the blocking native worker; no async runtime is constructed or blocked.
        let client = reqwest::blocking::Client::builder()
            // `origin` permits plaintext only for explicitly configured numeric loopback IPs.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(self.timeout)
            .build()
            .map_err(|_| rejected())?;
        // A manifest may repeat the same content at multiple offsets. The worker's sink
        // repairs every occurrence together and requires exactly one response per digest.
        // Restored chunks stay restored, so a pass that runs out of time continues in the next.
        let sources: Vec<_> = self
            .origins
            .iter()
            .filter(|(source, _)| **source != context.provider_id)
            .collect();
        let mut first = 0;
        for chunk in distinct_chunks(chunks)?.into_values() {
            let fetched = fetch_from_any(&sources, &mut first, deadline, |source, until| {
                let (source, endpoint) = *source;
                let request = RepairSourceRequestV1 {
                    floor: context.finalized_cursor,
                    task_id: context.task_id,
                    ticket_id: context.ticket_id.clone(),
                    task_revision: context.task_revision,
                    lease_generation: context.lease_generation,
                    target_provider: context.provider_id,
                    source_provider: *source,
                    manifest_digest: context.manifest_digest,
                    chunk_digest: chunk.digest,
                    chunk_length: chunk.length,
                };
                self.fetch(&client, &request, endpoint, until)
            });
            // Exhaustion of the available sources cannot establish revocation.
            sink(fetched.ok_or_else(unavailable)?)?;
        }
        Ok(())
    }
}

/// The canonical V1 account headers of a SoraFS node request that `key` signed for the
/// single-key `authority` it binds, including the signing key itself
/// (`specs/account_id_commitment.md` section 6.3). `None` when `key` does not bind `authority`
/// or a value cannot be encoded.
pub(crate) fn canonical_node_request_headers(
    authority: &AccountId,
    key: &KeyPair,
    signature: &Signature,
    timestamp_ms: u64,
    nonce: String,
) -> Option<[(&'static str, String); 5]> {
    authority.bind_signer_key(key.public_key()).ok()?;
    Some([
        ("X-Iroha-Account", authority.to_canonical_hex().ok()?),
        ("X-Iroha-Signature", STANDARD.encode(signature.payload())),
        ("X-Iroha-Timestamp-Ms", timestamp_ms.to_string()),
        ("X-Iroha-Nonce", nonce),
        (
            "X-Iroha-Public-Key",
            iroha::client::canonical_request_public_key_header_value(key.public_key()).ok()?,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stalled_source_leaves_time_for_the_others_and_loses_its_place() {
        let sources = ["stalled", "missing", "healthy"];
        let started = Instant::now();
        let deadline = started + Duration::from_millis(4_500);
        let mut first = 0;
        let mut asked = Vec::new();
        for _ in 0..2 {
            let answer = fetch_from_any(&sources, &mut first, deadline, |source, until| {
                asked.push(*source);
                assert!(until <= deadline);
                match *source {
                    // It accepts the request and never answers.
                    "stalled" => {
                        std::thread::sleep(until.saturating_duration_since(Instant::now()));
                        Err(unavailable())
                    }
                    "missing" => Err(rejected()),
                    _ => Ok(*source),
                }
            });
            assert_eq!(answer, Some("healthy"));
        }
        assert_eq!(asked, ["stalled", "missing", "healthy", "healthy"]);
        assert_eq!(first, 2);

        // Every source is asked once, and an elapsed deadline asks none.
        let mut asked = 0;
        let mut refuse = |_: &&str, _: Instant| {
            asked += 1;
            Err::<(), _>(rejected())
        };
        let soon = Instant::now() + Duration::from_secs(30);
        assert!(fetch_from_any(&sources, &mut first, soon, &mut refuse).is_none());
        assert!(fetch_from_any(&sources, &mut first, started, &mut refuse).is_none());
        assert!(fetch_from_any(&[], &mut first, soon, &mut refuse).is_none());
        assert_eq!(asked, 3);
    }
    #[test]
    fn a_slow_healthy_source_gets_the_time_that_the_others_left() {
        let sources = ["slow", "missing", "refusing"];
        let mut first = 0;
        let mut asked = Vec::new();
        // The slow source needs 2 s, and its first share is 1.5 s.
        let deadline = Instant::now() + Duration::from_millis(4_500);
        let answer = fetch_from_any(&sources, &mut first, deadline, |source, until| {
            asked.push(*source);
            if *source != "slow" {
                return Err(rejected());
            }
            let share = until.saturating_duration_since(Instant::now());
            let needed = Duration::from_secs(2);
            std::thread::sleep(share.min(needed));
            if share < needed {
                Err(unavailable())
            } else {
                Ok(*source)
            }
        });
        assert_eq!(answer, Some("slow"));
        assert_eq!(asked, ["slow", "missing", "refusing", "slow"]);

        // Sources that never answer end at the deadline.
        let deadline = Instant::now() + Duration::from_millis(60);
        let answer = fetch_from_any(&sources, &mut first, deadline, |_, until| {
            assert!(until <= deadline);
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
            Err::<(), _>(unavailable())
        });
        assert_eq!(answer, None);
    }
    #[test]
    fn node_request_headers_name_the_bound_signing_key() {
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let key = KeyPair::try_from_seed(vec![0x63; 32], algorithm).unwrap();
            let authority = AccountId::new(key.public_key().clone());
            let signature = Signature::try_new(key.private_key(), b"canonical message").unwrap();
            let headers =
                canonical_node_request_headers(&authority, &key, &signature, 7, "nonce".into())
                    .expect("bound single-key headers");
            let header = |name: &str| {
                let values: Vec<_> = headers.iter().filter(|(n, _)| *n == name).collect();
                assert_eq!(values.len(), 1, "{name} appears once");
                values[0].1.clone()
            };
            assert_eq!(
                header("X-Iroha-Account"),
                authority.to_canonical_hex().unwrap()
            );
            assert_eq!(header("X-Iroha-Timestamp-Ms"), "7");
            assert_eq!(header("X-Iroha-Nonce"), "nonce");
            Signature::from_bytes(&STANDARD.decode(header("X-Iroha-Signature")).unwrap())
                .verify(key.public_key(), b"canonical message")
                .expect("the signature header verifies under the signing key");
            let presented = STANDARD.decode(header("X-Iroha-Public-Key")).unwrap();
            assert_eq!(
                iroha_crypto::PublicKey::from_bytes(algorithm, &presented).unwrap(),
                *key.public_key()
            );
            let other = KeyPair::try_from_seed(vec![0x64; 32], algorithm).unwrap();
            assert!(
                canonical_node_request_headers(
                    &AccountId::new(other.public_key().clone()),
                    &key,
                    &signature,
                    7,
                    "nonce".into()
                )
                .is_none(),
                "a key that does not bind the authority sends no headers"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn software_repair_credentials_match_the_exact_http_authority() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let directory = tempfile::Builder::new()
            .prefix(".sorafs-repair-credential-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("credential");
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let key = KeyPair::try_from_seed(vec![0x61; 32], algorithm).unwrap();
            let authority = AccountId::new(key.public_key().clone());
            let encoded = zeroize::Zeroizing::new(format!(
                "{}\n",
                ExposedPrivateKey(key.private_key().clone())
                    .try_to_multihash_string()
                    .unwrap()
            ));
            fs::write(&path, encoded.as_bytes()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                load_key(&path, &authority).unwrap().public_key(),
                key.public_key()
            );
            let other = KeyPair::try_from_seed(vec![0x62; 32], algorithm).unwrap();
            assert!(load_key(&path, &AccountId::new(other.public_key().clone())).is_err());
            let multisig = AccountId::new_multisig(
                iroha_data_model::account::MultisigPolicy::new(
                    1,
                    vec![
                        iroha_data_model::account::MultisigMember::new(key.public_key().clone(), 1)
                            .unwrap(),
                    ],
                )
                .unwrap(),
            );
            assert!(load_key(&path, &multisig).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_key(&path, &authority).is_err());
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_repair_source_initializes_with_both_supported_private_keys() {
        use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
        use iroha_torii::sorafs::{AdmissionRegistry, ProviderAdvertCache};

        let temporary = tempfile::tempdir().expect("native repair source fixture");
        let private = iroha_fs::PrivateDirectory::open_or_create(temporary.path().join("private"))
            .expect("private native credential directory");
        let state = Arc::new(State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        let cache = Arc::new(tokio::sync::RwLock::new(ProviderAdvertCache::new(
            [],
            Arc::new(AdmissionRegistry::from_state(Arc::clone(&state))),
        )));
        for (index, algorithm) in [Algorithm::Ed25519, Algorithm::MlDsa]
            .into_iter()
            .enumerate()
        {
            let key = KeyPair::try_from_seed(vec![0x61; 32], algorithm).unwrap();
            let authority = AccountId::new(key.public_key().clone());
            let encoded = zeroize::Zeroizing::new(format!(
                "{}\n",
                ExposedPrivateKey(key.private_key().clone())
                    .try_to_multihash_string()
                    .unwrap()
            ));
            let leaf = format!("credential-{index}");
            private
                .write_atomic(&leaf, encoded.as_bytes(), iroha_fs::PublishMode::CreateNew)
                .expect("publish native credential");
            let config = SorafsRepairSource {
                origins: BTreeMap::from([(hex::encode([1; 32]), "https://repair.example/".into())]),
                authority: authority.clone(),
                credential: private.path().join(&leaf),
                timeout_ms: 100,
            };
            let reader = NativeRepairSourceV1::new(&config, Arc::clone(&state), Arc::clone(&cache))
                .expect("native authenticated repair reader");
            assert_eq!(reader.authority, authority);
            assert_eq!(reader.key.public_key(), key.public_key());
            assert_eq!(reader.timeout, Duration::from_millis(100));
            assert_eq!(reader.origins[&[1; 32]].as_str(), "https://repair.example/");
            assert!(Arc::ptr_eq(&reader.state, &state));
            assert!(Arc::ptr_eq(&reader.cache, &cache));

            let mut invalid = config.clone();
            invalid.authority = AccountId::new(
                KeyPair::try_from_seed(vec![0x62; 32], algorithm)
                    .unwrap()
                    .public_key()
                    .clone(),
            );
            assert!(
                NativeRepairSourceV1::new(&invalid, Arc::clone(&state), Arc::clone(&cache))
                    .is_err()
            );
            for timeout_ms in [99, 120_001] {
                let mut invalid = config.clone();
                invalid.timeout_ms = timeout_ms;
                assert!(
                    NativeRepairSourceV1::new(&invalid, Arc::clone(&state), Arc::clone(&cache))
                        .is_err()
                );
            }
            for origins in [
                BTreeMap::new(),
                BTreeMap::from([(hex::encode([0; 32]), "https://repair.example/".into())]),
                BTreeMap::from([(hex::encode([1; 32]), "http://repair.example/".into())]),
                BTreeMap::from([(hex::encode([1; 32]), "https://repair.example/path".into())]),
            ] {
                let mut invalid = config.clone();
                invalid.origins = origins;
                assert!(
                    NativeRepairSourceV1::new(&invalid, Arc::clone(&state), Arc::clone(&cache))
                        .is_err()
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_repair_credentials_reject_unsafe_originals_and_noncanonical_bytes() {
        let temporary = tempfile::tempdir().expect("native repair credential fixture");
        let private = iroha_fs::PrivateDirectory::open_or_create(temporary.path().join("private"))
            .expect("private native credential directory");
        let key = KeyPair::try_from_seed(vec![0x63; 32], Algorithm::Ed25519).unwrap();
        let authority = AccountId::new(key.public_key().clone());
        let encoded = zeroize::Zeroizing::new(format!(
            "{}\n",
            ExposedPrivateKey(key.private_key().clone())
                .try_to_multihash_string()
                .unwrap()
        ));
        private
            .write_atomic(
                "credential",
                encoded.as_bytes(),
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
        let path = private.path().join("credential");
        assert_eq!(
            load_key(&path, &authority).unwrap().public_key(),
            key.public_key()
        );

        let writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        assert!(load_key(&path, &authority).is_err());
        drop(writer);
        assert!(load_key(&path, &authority).is_ok());
        let linked = private.path().join("linked");
        std::fs::hard_link(&path, &linked).unwrap();
        assert!(load_key(&path, &authority).is_err());
        assert!(load_key(&linked, &authority).is_err());
        std::fs::remove_file(&linked).unwrap();
        assert!(load_key(&path, &authority).is_ok());
        assert_eq!(std::fs::read(&path).unwrap(), encoded.as_bytes());

        let mut missing_newline = encoded.as_bytes().to_vec();
        missing_newline.pop();
        for (index, bytes) in [
            missing_newline,
            format!("{}\n", encoded.as_str()).into_bytes(),
            vec![b'x'; 16 * 1024 + 257],
            vec![],
            vec![0xff, b'\n'],
        ]
        .into_iter()
        .enumerate()
        {
            let leaf = format!("invalid-{index}");
            private
                .write_atomic(&leaf, &bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            assert!(load_key(&private.path().join(leaf), &authority).is_err());
        }
        let changed = std::process::Command::new("icacls.exe")
            .arg(&path)
            .args(["/grant", "*S-1-1-0:(R)"])
            .output()
            .expect("grant unsafe fixture read access");
        assert!(
            changed.status.success(),
            "{}",
            String::from_utf8_lossy(&changed.stderr)
        );
        assert!(load_key(&path, &authority).is_err());
    }

    #[test]
    fn repeated_content_is_requested_once_and_conflicting_lengths_are_rejected() {
        let first = ChunkFileRecord {
            path: "first.chunk".into(),
            offset: 0,
            length: 1024,
            digest: [1; 32],
            role: None,
            group_id: None,
        };
        let mut repeated = first.clone();
        repeated.path = "second.chunk".into();
        repeated.offset = 1024;
        assert_eq!(distinct_chunks(&[&first, &repeated]).unwrap().len(), 1);
        repeated.length += 1;
        assert!(distinct_chunks(&[&first, &repeated]).is_err());
    }
    #[test]
    fn source_origins_require_tls_or_numeric_loopback_without_credentials_or_path() {
        assert!(origin("https://provider.example").is_ok());
        assert!(origin("http://127.0.0.1:8080").is_ok());
        assert!(origin("http://[::1]:8080").is_ok());
        for invalid in [
            "http://provider.example",
            "http://localhost:8080",
            "http://127.0.0.1.provider.example",
            "http://192.168.1.1",
            "https://user@provider.example",
            "https://provider.example/data",
            "https://provider.example/?token=secret",
            "https://provider.example/#fragment",
        ] {
            assert!(origin(invalid).is_err());
        }
    }
}
