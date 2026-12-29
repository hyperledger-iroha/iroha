//! Synchronization helpers for integration tests.
use eyre::{Result, WrapErr, bail};
use iroha::{blocking::Client, client::ClientBuilder};
use iroha_data_model::sumeragi::SumeragiStatus;
use iroha_test_network::{BlockHeight, Network};
use iroha_torii_shared::status::Status;
use std::{
    env,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;
// Integration submissions occasionally need more time to commit under DA-enabled consensus;
// give the network a bounded window before failing. Keep bounded to avoid long hangs when
// Torii is unreachable, but allow env overrides for slower hosts.
const STATUS_RETRY_DELAY: Duration = Duration::from_millis(100);
const STATUS_RETRY_DEFAULT: Duration = Duration::from_secs(120);

/// Read the block height of a complete, published snapshot generation.
///
/// This observes publication for restart tests. The restarting daemon verifies
/// the signed generation against its configured trust root.
///
/// # Errors
/// Returns an error for unreadable metadata, malformed pointers or invalid snapshot data.
pub fn published_snapshot_height(snapshot_dir: &Path) -> Result<Option<u64>> {
    let pointer = match std::fs::read_to_string(snapshot_dir.join("current")) {
        Ok(pointer) => pointer,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let generation = pointer.strip_suffix('\n').unwrap_or(&pointer);
    eyre::ensure!(
        generation.len() == 64
            && generation
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "snapshot current pointer is not a canonical generation digest"
    );
    let directory = snapshot_dir.join("generations").join(generation);
    for artifact in [
        "snapshot.data",
        "snapshot.sha256",
        "snapshot.sig",
        "snapshot.merkle.json",
    ] {
        if !directory.join(artifact).is_file() {
            return Ok(None);
        }
    }
    let bytes = std::fs::read(directory.join("snapshot.data"))?;
    let value: norito::json::Value = norito::json::from_slice(&bytes)?;
    let hashes = value
        .get("block_hashes")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre::eyre!("published snapshot omits block hashes"))?;
    Ok(Some(u64::try_from(hashes.len())?))
}

/// Construct and poll a large network fixture on a bounded caller stack.
///
/// Keep the single-thread scheduling of a default `#[tokio::test]`. Increasing
/// the Tokio worker stack would leave the caller constructing the future on
/// the smaller test harness stack.
///
/// # Errors
/// Returns thread or runtime setup errors and propagates the fixture result.
///
/// # Panics
/// Resumes a fixture panic on the test harness thread.
pub fn run_current_thread_network_test<F: Future<Output = Result<()>>>(
    scenario: impl FnOnce() -> F + Send + 'static,
) -> Result<()> {
    let caller = std::thread::current();
    std::thread::Builder::new()
        .name(caller.name().unwrap_or("network-test").to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(Box::pin(scenario()))
        })?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Run a synchronous fixture operation without inheriting a Tokio runtime.
///
/// Keep operation results nested so a test can distinguish an expected SDK
/// rejection from a worker failure, just as it does with a task join result.
///
/// # Errors
/// Returns a thread-spawn failure or a reported worker panic.
pub async fn run_on_dedicated_thread<T: Send + 'static>(
    operation: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    iroha_test_network::read_on_dedicated_thread(move || Ok(operation())).await
}

/// Check one complete observation of the peers a Sumeragi progress wait selected.
///
/// Failed queries remain pending; callers must keep querying the original peers so a
/// crashed process cannot disappear from the completion condition.
///
/// # Errors
/// Returns an error for an empty observation or any halted consensus instance.
pub fn sumeragi_statuses_reach_height(
    statuses: &[Result<SumeragiStatus>],
    height: u64,
) -> Result<bool> {
    if statuses.is_empty() {
        bail!("cannot establish Sumeragi progress without any peer observations");
    }
    let mut reached = true;
    for status in statuses {
        match status {
            Ok(status) => {
                if let Some(halted) = status.halted {
                    bail!("a peer halted: {halted:?}");
                }
                reached &= status.committed_height >= height;
            }
            Err(_) => reached = false,
        }
    }
    Ok(reached)
}

/// Check that each peer applied its committed tip at or above the target height.
///
/// A validator can report a commit before local application finishes. Keep the full
/// observation pending in that interval, even when the submitting peer has applied it.
///
/// # Errors
/// Returns an error for an empty observation, a halted peer or application past commit.
pub fn sumeragi_statuses_applied_through_commit(
    statuses: &[Result<SumeragiStatus>],
    height: u64,
) -> Result<bool> {
    let mut ready = sumeragi_statuses_reach_height(statuses, height)?;
    // Failed queries already make the complete observation pending above.
    for status in statuses.iter().flatten() {
        eyre::ensure!(
            status.applied_height <= status.committed_height,
            "Sumeragi applied past the committed tip: {status:?}"
        );
        ready &= status.applied_height == status.committed_height;
    }
    Ok(ready)
}

/// Create a fresh blocking context from an explicitly configured client builder.
///
/// This keeps integration-test configuration changes from mutating or escaping
/// through the blocking facade while preserving its account-binding validation.
#[must_use]
pub fn rebind_blocking_client(
    client: &Client,
    configure: impl FnOnce(&mut ClientBuilder),
) -> Client {
    try_rebind_blocking_client(client, configure)
        .expect("reconfigured integration-test client must remain valid")
}
fn try_rebind_blocking_client(
    client: &Client,
    configure: impl FnOnce(&mut ClientBuilder),
) -> Result<Client> {
    let mut inner = client.client().to_builder();
    configure(&mut inner);
    Client::from_client(inner.build()?)
}
/// Poll `/status` with a bounded retry budget to tolerate startup jitter.
///
/// # Errors
///
/// Returns the final status error when retries are exhausted or a sandbox denial is detected.
pub fn get_status_with_retry(client: &Client) -> Result<Status> {
    get_status_with_retry_at_least(client, 0)
}
/// Poll `/status` until the authoritative applied height reaches `minimum_blocks`.
///
/// # Errors
///
/// Returns the final status error, a below-height exhaustion error, or a sandbox denial.
pub fn get_status_with_retry_at_least(client: &Client, minimum_blocks: u64) -> Result<Status> {
    enum LastObservation {
        BelowHeight(u64),
        Error(eyre::Report),
    }
    let retry_budget = status_retry_budget_env();
    let deadline = Instant::now() + retry_budget;
    let mut last_observation = None;
    while Instant::now() < deadline {
        match client.status().get().map_err(eyre::Report::from) {
            Ok(status) => {
                if status_reaches_height(&status, minimum_blocks) {
                    return Ok(status);
                }
                last_observation = Some(LastObservation::BelowHeight(status.blocks));
            }
            Err(err) => {
                if let Some(reason) = crate::sandbox::sandbox_reason(&err) {
                    return Err(eyre::eyre!(
                        "sandboxed network restriction detected while polling /status: {reason}"
                    ));
                }
                last_observation = Some(LastObservation::Error(err));
            }
        }
        sleep(STATUS_RETRY_DELAY);
    }
    let terminal = match last_observation {
        Some(LastObservation::BelowHeight(height)) => eyre::eyre!(
            "authoritative status remained at block height {height}, below required height {minimum_blocks}"
        ),
        Some(LastObservation::Error(err)) => err,
        None => eyre::eyre!("status retry budget exhausted"),
    };
    Err(terminal).wrap_err_with(|| {
        format!(
            "status retry budget exhausted after {:?} hitting {}",
            retry_budget,
            client.client().endpoint()
        )
    })
}
fn status_reaches_height(status: &Status, minimum_blocks: u64) -> bool {
    status.blocks >= minimum_blocks
}
/// Poll `/status` with a bounded retry budget, falling back to storage-derived
/// heights when Torii stalls.
///
/// # Errors
///
/// Returns the final status error when retries are exhausted and no storage snapshot is available.
pub fn get_status_with_retry_or_storage(
    network: &Network,
    client: &Client,
    context: &str,
) -> Result<Status> {
    let fallback = best_effort_status_from_network(network);
    apply_storage_fallback(get_status_with_retry(client), fallback, client, context)
}
fn apply_storage_fallback(
    status_result: Result<Status>,
    fallback: Option<Status>,
    client: &Client,
    context: &str,
) -> Result<Status> {
    match status_result {
        Ok(status) => Ok(status),
        Err(err) => {
            if let Some(status) = fallback {
                eprintln!("warning: {context} status poll failed; using storage snapshot: {err}");
                Ok(status)
            } else {
                Err(err).wrap_err_with(|| {
                    format!(
                        "status retry failed and no storage snapshot available ({context}); torii={}",
                        client.client().endpoint()
                    )
                })
            }
        }
    }
}
/// Poll the status endpoint asynchronously with the same bounded retry policy
/// as the synchronous status helper.
///
/// # Errors
///
/// Returns the final status error when retries are exhausted or a sandbox denial is detected.
pub async fn get_status_with_retry_async(client: &Client) -> Result<Status> {
    get_status_with_retry_at_least_async(client.client().endpoint().as_str(), 0, || async {
        client
            .client()
            .status()
            .get()
            .await
            .map_err(eyre::Report::from)
    })
    .await
}
/// Poll asynchronously until the authoritative applied height reaches the target.
/// Keep the source bound to one endpoint for the entire wait. A peer's
/// storage snapshot does not establish that its HTTP service is ready.
///
/// # Errors
/// Returns the final request error, below-height exhaustion, or sandbox denial.
pub async fn get_status_with_retry_at_least_async<F, Fut>(
    endpoint: &str,
    minimum_blocks: u64,
    mut read_status: F,
) -> Result<Status>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Status>>,
{
    enum LastObservation {
        BelowHeight(u64),
        Error(eyre::Report),
    }
    let retry_budget = status_retry_budget_env();
    let deadline = Instant::now() + retry_budget;
    let mut last_observation = None;
    while Instant::now() < deadline {
        match read_status().await {
            Ok(status) => {
                if status_reaches_height(&status, minimum_blocks) {
                    return Ok(status);
                }
                last_observation = Some(LastObservation::BelowHeight(status.blocks));
            }
            Err(err) => {
                if let Some(reason) = crate::sandbox::sandbox_reason(&err) {
                    return Err(eyre::eyre!(
                        "sandboxed network restriction detected while polling /status: {reason}"
                    ));
                }
                last_observation = Some(LastObservation::Error(err));
            }
        }
        tokio::time::sleep(STATUS_RETRY_DELAY).await;
    }
    let terminal = match last_observation {
        Some(LastObservation::BelowHeight(height)) => eyre::eyre!(
            "authoritative status remained at block height {height}, below required height {minimum_blocks}"
        ),
        Some(LastObservation::Error(err)) => err,
        None => eyre::eyre!("status retry budget exhausted"),
    };
    Err(terminal).wrap_err_with(|| {
        format!("status retry budget exhausted after {retry_budget:?} hitting {endpoint}")
    })
}
/// Wait for the next non-empty block and return the refreshed status, tolerating timeouts.
///
/// # Errors
///
/// Propagates status fetch failures or timeouts while waiting for the target height.
pub fn sync_after_submission(
    network: &Network,
    rt: &Runtime,
    client: &Client,
    previous_non_empty_height: u64,
    context: &str,
) -> Result<Status> {
    let target_height = previous_non_empty_height.saturating_add(1);
    if let Err(err) = rt.block_on(async {
        tokio::time::timeout(
            status_retry_budget_env(),
            network.ensure_blocks_with(|h| h.non_empty >= target_height),
        )
        .await
    }) {
        eprintln!(
            "warning: ensure_blocks_with timed out after {context}; continuing with status poll: {err}"
        );
    }
    get_status_with_retry_or_storage(network, client, context).wrap_err_with(|| {
        format!(
            "failed to refresh status after submission ({context}); target height={}, torii={}",
            target_height,
            client.client().endpoint()
        )
    })
}
fn best_effort_status_from_network(network: &Network) -> Option<Status> {
    let peers = network
        .peers()
        .iter()
        .find_map(iroha_test_network::NetworkPeer::last_known_peers)
        .unwrap_or_else(|| network.peers().len().saturating_sub(1) as u64);
    status_from_storage_snapshot(best_effort_block_height(network), peers)
}
fn best_effort_block_height(network: &Network) -> Option<BlockHeight> {
    let mut best: Option<BlockHeight> = None;
    for peer in network.peers() {
        if let Some(height) = peer.best_effort_block_height() {
            best = Some(best.map_or(height, |current| BlockHeight {
                total: current.total.max(height.total),
                non_empty: current.non_empty.max(height.non_empty),
            }));
        }
    }
    best
}
fn status_from_storage_snapshot(height: Option<BlockHeight>, peers: u64) -> Option<Status> {
    let height = height?;
    Some(Status {
        blocks: height.total,
        blocks_non_empty: height.non_empty,
        peers,
        ..Status::default()
    })
}
fn status_retry_budget_env() -> Duration {
    read_env_duration("IROHA_TEST_STATUS_RETRY_BUDGET_MS", STATUS_RETRY_DEFAULT)
}
fn read_env_duration(var: &str, default: Duration) -> Duration {
    if let Ok(raw) = env::var(var) {
        let trimmed = raw.trim();
        if let Some(ms) = trimmed.strip_suffix("ms")
            && let Ok(value) = ms.parse::<u64>()
        {
            return Duration::from_millis(value);
        }
        if let Ok(value) = trimmed.parse::<u64>() {
            return Duration::from_secs(value);
        }
    }
    default
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha::crypto::{Hash, HashOf};
    use iroha::data_model::NetworkId;
    use iroha::{client::Client as AsyncClient, config::Config};
    use iroha_model_base::chain::ChainId;
    use iroha_service_model::soranet::AnonymityPolicy;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
    use sorafs_manifest::alias_cache::AliasCachePolicy;
    use std::{
        collections::HashMap,
        sync::{Mutex, MutexGuard, OnceLock},
    };

    #[test]
    fn network_fixture_is_constructed_and_polled_on_one_dedicated_thread() -> Result<()> {
        let harness = std::thread::current().id();
        run_current_thread_network_test(move || {
            let caller = std::thread::current().id();
            assert_ne!(caller, harness);
            async move {
                assert_eq!(
                    tokio::runtime::Handle::current().runtime_flavor(),
                    tokio::runtime::RuntimeFlavor::CurrentThread
                );
                tokio::task::yield_now().await;
                assert_eq!(std::thread::current().id(), caller);
                Ok(())
            }
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dedicated_operation_preserves_rejection_and_worker_failure() -> Result<()> {
        assert_eq!(
            run_on_dedicated_thread(|| {
                assert!(tokio::runtime::Handle::try_current().is_err());
                7u8
            })
            .await?,
            7
        );
        let rejected = run_on_dedicated_thread(|| Err::<(), _>(eyre::eyre!("expected rejection")))
            .await?
            .expect_err("operation rejection must remain the inner result");
        assert_eq!(rejected.to_string(), "expected rejection");
        let worker = run_on_dedicated_thread(|| -> Result<()> { panic!("worker failed") })
            .await
            .expect_err("worker panic must remain an outer failure");
        assert!(worker.to_string().contains("worker failed"));
        Ok(())
    }

    fn native_status(height: u64) -> SumeragiStatus {
        SumeragiStatus {
            protocol_version: iroha_data_model::sumeragi::PROTOCOL_VERSION,
            config_fingerprint: Hash::new(b"progress-test"),
            beacon_horizon: None,
            instance: [1; 32],
            height: height + 1,
            view: 0,
            stage: 0,
            leader: None,
            proxy_tail: None,
            high_qc_view: None,
            level: 0,
            start_level: 0,
            t_retx_ms: 100,
            committed_height: height,
            applied_height: height,
            awaiting: false,
            signer: None,
            unanchored: false,
            abstaining: false,
            halted: None,
            footprint: iroha_data_model::sumeragi::SumeragiFootprint::default(),
        }
    }

    #[test]
    fn native_progress_rejects_empty_or_halted_observations() {
        assert!(sumeragi_statuses_reach_height(&[], 1).is_err());
        let mut halted = native_status(4);
        halted.halted = Some(iroha_data_model::sumeragi::SumeragiHaltReason::ApplyDiverged(4));
        // A prior failed query must not conceal a later fatal consensus observation.
        assert!(
            sumeragi_statuses_reach_height(&[Err(eyre::eyre!("peer stopped")), Ok(halted)], 4,)
                .is_err()
        );
    }

    #[test]
    fn native_progress_requires_every_selected_peer_to_reach_the_height() {
        assert!(
            !sumeragi_statuses_reach_height(
                &[Ok(native_status(4)), Err(eyre::eyre!("peer stopped"))],
                4,
            )
            .unwrap()
        );
        assert!(
            !sumeragi_statuses_reach_height(&[Ok(native_status(4)), Ok(native_status(3))], 4,)
                .unwrap()
        );
        assert!(
            sumeragi_statuses_reach_height(&[Ok(native_status(4)), Ok(native_status(5))], 4,)
                .unwrap()
        );
    }

    #[test]
    fn native_application_waits_for_every_committed_validator() -> Result<()> {
        let mut lagging = native_status(2);
        lagging.applied_height = 1;
        let mut peers = [
            Ok(native_status(2)),
            Ok(native_status(2)),
            Ok(native_status(2)),
            Ok(lagging),
        ];
        assert!(sumeragi_statuses_reach_height(&peers, 2)?);
        assert!(!sumeragi_statuses_applied_through_commit(&peers, 2)?);
        peers[3] = Ok(native_status(2));
        assert!(sumeragi_statuses_applied_through_commit(&peers, 2)?);
        assert!(!sumeragi_statuses_applied_through_commit(&peers, 3)?);
        peers[3] = Err(eyre::eyre!("missing validator"));
        assert!(!sumeragi_statuses_applied_through_commit(&peers, 2)?);
        let mut invalid = native_status(2);
        invalid.applied_height = 3;
        peers[3] = Ok(invalid);
        assert!(sumeragi_statuses_applied_through_commit(&peers, 2).is_err());
        Ok(())
    }

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    #[allow(unsafe_code)]
    fn remove_env_var(key: &str) {
        // Safety: tests serialize env mutation with ENV_LOCK.
        unsafe {
            std::env::remove_var(key);
        }
    }
    #[allow(unsafe_code)]
    fn set_env_var(key: &str, value: &str) {
        // Safety: tests serialize env mutation with ENV_LOCK.
        unsafe {
            std::env::set_var(key, value);
        }
    }
    struct EnvRestore {
        key: &'static str,
        value: Option<String>,
    }
    impl EnvRestore {
        fn remove(key: &'static str) -> Self {
            let value = std::env::var(key).ok();
            remove_env_var(key);
            Self { key, value }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            if let Some(value) = &self.value {
                set_env_var(self.key, value);
            } else {
                remove_env_var(self.key);
            }
        }
    }
    fn lock_env_guard() -> MutexGuard<'static, ()> {
        ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("env lock")
    }
    fn dummy_client() -> Client {
        let ttl = Duration::from_secs(1);
        let config = Config {
            chain: ChainId::from("test"),
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"integration_tests::sync::dummy_client",
            ))),
            key_pair: ALICE_KEYPAIR.clone(),
            account: ALICE_ID.clone(),
            account_chain_discriminant:
                iroha_config::parameters::defaults::common::chain_discriminant(),
            http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
            torii_api_url: "http://127.0.0.1:1".parse().expect("valid url"),
            torii_request_timeout: Duration::from_millis(50),
            basic_auth: None,
            api_token: None,
            transaction_add_nonce: false,
            transaction_ttl: ttl,
            transaction_status_timeout: ttl,
            sorafs_alias_cache: AliasCachePolicy::new(ttl, ttl, ttl, ttl, ttl, ttl, ttl, ttl),
            sorafs_anonymity_policy: AnonymityPolicy::default(),
            sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
        };
        let mut builder = AsyncClient::builder(config);
        builder.headers = HashMap::new();
        Client::from_client(builder.build().expect("valid status fixture"))
            .expect("blocking status fixture client")
    }
    mod async_status_runtime {
        use super::*;
        use iroha::http::{HttpTransport, Method, Response, TransportFuture, TransportRequest};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Debug, Default)]
        struct StatusSequenceTransport {
            requests: AtomicUsize,
            completed: AtomicUsize,
            first_release: tokio::sync::Notify,
        }

        impl HttpTransport for StatusSequenceTransport {
            fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
                panic!("async status polling must never dispatch synchronously")
            }

            fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
                Box::pin(async move {
                    assert_eq!(request.method, Method::GET);
                    assert_eq!(
                        request.url.path(),
                        iroha_torii_shared::route_catalog::diagnostic::STATUS.path()
                    );
                    let call = self.requests.fetch_add(1, Ordering::SeqCst);
                    if call == 0 {
                        self.first_release.notified().await;
                    } else {
                        tokio::task::yield_now().await;
                    }
                    self.completed.fetch_add(1, Ordering::SeqCst);
                    let blocks = match call {
                        0 | 1 => 0,
                        2 => 1,
                        _ => {
                            return Err(iroha::Error::ResponseTooLarge {
                                maximum: 7,
                                actual: Some(8),
                            }
                            .into());
                        }
                    };
                    Ok(Response::builder()
                        .status(200)
                        .header("Content-Type", "application/json")
                        .body(norito::json::to_vec(&Status {
                            blocks,
                            ..Status::default()
                        })?)?)
                })
            }
        }

        fn assert_async_status_runtime(mut builder: tokio::runtime::Builder) {
            // Drop the runtime and restore the environment before releasing the lock.
            let _env_guard = lock_env_guard();
            let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
            set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "2");
            let runtime = builder.enable_all().build().expect("status test runtime");
            let transport = Arc::new(StatusSequenceTransport::default());
            let source = dummy_client();
            let mut client_builder = source
                .client()
                .to_builder()
                .http_transport(transport.clone());
            client_builder.torii_request_timeout = Duration::from_secs(1);
            let client = Client::from_client(client_builder.build().expect("async status context"))
                .expect("status facade fixture");
            drop(source);
            runtime.block_on(async {
                let (initial, executor_progressed) =
                    tokio::join!(get_status_with_retry_async(&client), async {
                        let pending = transport.completed.load(Ordering::SeqCst) == 0;
                        transport.first_release.notify_one();
                        pending
                    });
                assert!(
                    executor_progressed,
                    "the status read must yield to the executor"
                );
                assert_eq!(initial.expect("ordinary status read").blocks, 0);
                let start = Instant::now();
                let applied = get_status_with_retry_at_least_async(
                    client.client().endpoint().as_str(),
                    1,
                    || async {
                        client
                            .client()
                            .status()
                            .get()
                            .await
                            .map_err(eyre::Report::from)
                    },
                )
                .await
                .expect("async SDK status must reach the applied genesis height");
                assert_eq!(applied.blocks, 1);
                assert_eq!(transport.requests.load(Ordering::SeqCst), 3);
                assert!(start.elapsed() >= STATUS_RETRY_DELAY);

                set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "100ms");
                let error = get_status_with_retry_async(&client)
                    .await
                    .expect_err("the final SDK error must remain typed");
                assert!(matches!(
                    error.downcast_ref::<iroha::Error>(),
                    Some(iroha::Error::ResponseTooLarge {
                        maximum: 7,
                        actual: Some(8),
                    })
                ));
                assert_eq!(transport.requests.load(Ordering::SeqCst), 4);
                // This drops the facade's owned runtime from inside the caller runtime.
                drop(client);
            });
            drop(runtime);
            assert_eq!(Arc::strong_count(&transport), 1);
            assert_eq!(transport.completed.load(Ordering::SeqCst), 4);
        }

        #[test]
        fn async_status_height_barrier_and_drop_on_current_thread_runtime() {
            assert_async_status_runtime(tokio::runtime::Builder::new_current_thread());
        }

        #[test]
        fn async_status_height_barrier_and_drop_on_multi_thread_runtime() {
            let mut builder = tokio::runtime::Builder::new_multi_thread();
            builder.worker_threads(2);
            assert_async_status_runtime(builder);
        }
    }

    #[test]
    fn rebind_blocking_client_isolates_configuration_and_rebinds_account() {
        let original = dummy_client();
        let original_timeout = original.client().torii_request_timeout();
        let updated_timeout = original_timeout + Duration::from_millis(1);
        let rebound = rebind_blocking_client(&original, |client| {
            client.torii_request_timeout = updated_timeout;
            client.account = BOB_ID.clone();
            client.key_pair = BOB_KEYPAIR.clone();
        });
        assert_eq!(original.client().torii_request_timeout(), original_timeout);
        assert_eq!(original.client().account(), &*ALICE_ID);
        assert_eq!(
            original.client().key_pair().public_key(),
            ALICE_KEYPAIR.public_key()
        );
        assert_eq!(rebound.client().torii_request_timeout(), updated_timeout);
        assert_eq!(rebound.account_client().authority(), &*BOB_ID);
        assert_eq!(
            rebound.client().key_pair().public_key(),
            BOB_KEYPAIR.public_key()
        );

        let error = try_rebind_blocking_client(&original, |client| {
            client.account = BOB_ID.clone();
        })
        .expect_err("mismatched account and signing key must be rejected");
        assert!(
            error
                .to_string()
                .contains("account authority does not match the configured signing key"),
            "unexpected mismatched-key error: {error:#}"
        );
        assert_eq!(original.client().account(), &*ALICE_ID);
    }
    #[test]
    fn status_retry_budget_env_parses_ms_suffix() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "250ms");
        assert_eq!(status_retry_budget_env(), Duration::from_millis(250));
    }
    #[test]
    fn status_retry_budget_env_parses_seconds() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "2");
        assert_eq!(status_retry_budget_env(), Duration::from_secs(2));
    }
    #[test]
    fn status_retry_budget_env_uses_default_when_unset() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        assert_eq!(status_retry_budget_env(), STATUS_RETRY_DEFAULT);
    }
    #[test]
    fn startup_status_predicate_rejects_height_zero_and_accepts_target_height() {
        let height_zero = Status::default();
        assert!(!status_reaches_height(&height_zero, 1));
        let height_one = Status {
            blocks: 1,
            blocks_non_empty: 1,
            ..Status::default()
        };
        assert!(status_reaches_height(&height_one, 1));
        assert!(!status_reaches_height(&height_one, 2));
    }
    #[test]
    fn status_retry_async_returns_error_for_unreachable_host() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "5ms");
        let client = dummy_client();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("unreachable status test runtime");
        let result = runtime.block_on(get_status_with_retry_async(&client));
        assert!(result.is_err());
        let error = result.expect_err("unreachable status endpoint must fail");
        assert!(
            matches!(
                error.downcast_ref::<iroha::Error>(),
                Some(iroha::Error::Transport { .. } | iroha::Error::Timeout { .. })
            ),
            "async polling must retain the network error rather than enter the blocking facade: {error:#}"
        );
    }
    #[test]
    fn status_retry_source_preserves_height_barrier_and_sandbox_rejection() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "2");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("status source test runtime");
        let mut attempts = 0;
        let status = runtime
            .block_on(get_status_with_retry_at_least_async(
                "http://status-source.invalid/",
                1,
                || {
                    attempts += 1;
                    if attempts == 1 {
                        return std::future::ready(Err(eyre::Report::from(std::io::Error::from(
                            std::io::ErrorKind::ConnectionRefused,
                        ))));
                    }
                    std::future::ready(Ok(Status {
                        blocks: attempts - 2,
                        ..Status::default()
                    }))
                },
            ))
            .expect("source must reach the applied-height barrier");
        assert_eq!(status.blocks, 1);
        assert_eq!(
            attempts, 3,
            "a refused connection and height zero must both precede applied genesis"
        );
        let mut denied_attempts = 0;
        let error = runtime
            .block_on(get_status_with_retry_at_least_async(
                "http://status-source.invalid/",
                1,
                || {
                    denied_attempts += 1;
                    std::future::ready(Err(eyre::Report::from(iroha::Error::Transport {
                        operation: "diagnostic.status",
                        kind: iroha::TransportErrorKind::Io(std::io::ErrorKind::PermissionDenied),
                        details: "opaque transport failure".to_owned(),
                    })))
                },
            ))
            .expect_err("sandbox denials must terminate the source retry loop");
        assert_eq!(denied_attempts, 1);
        assert!(
            error
                .to_string()
                .contains("sandboxed network restriction detected")
        );
    }
    #[test]
    fn best_effort_status_is_none_without_storage_heights() {
        assert!(status_from_storage_snapshot(None, 0).is_none());
    }
    #[test]
    fn status_retry_or_storage_errors_without_snapshot() {
        let _env_guard = lock_env_guard();
        let _restore = EnvRestore::remove("IROHA_TEST_STATUS_RETRY_BUDGET_MS");
        set_env_var("IROHA_TEST_STATUS_RETRY_BUDGET_MS", "5ms");
        let client = dummy_client();
        let err = apply_storage_fallback(
            Err(eyre::eyre!("status retry budget exhausted")),
            None,
            &client,
            "status test",
        )
        .expect_err("should fail without storage snapshot");
        let msg = err.to_string();
        assert!(
            msg.contains("status retry failed"),
            "expected status retry failure, got: {msg}"
        );
    }
}
