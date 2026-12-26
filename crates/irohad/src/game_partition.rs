//! Native destination-side delivery for the bounded independent-root game prototype.
//!
//! Committed State is the only queue. Registered validator endpoints are untrusted
//! discovery transports; core verifies the original certified export before any signature.
//! There is no relay account, custody file or workflow journal. The current validator key
//! pays ordinary network fees from its pre-funded account; no exemption is introduced.
//!
//! Recoverable workers decode and validate fetched snapshots and proofs and submit imports.
//! A worker panic defers one poll. The supervisor retains committee checks and retry state.

use eyre::{Result, WrapErr as _, ensure};
use iroha_core::{
    executor::quote_nexus_fee_admission_draft,
    queue::Queue,
    smartcontracts::isi::game_partition::validate_game_partition_import,
    state::{State, StateReadOnly, StateView, WorldReadOnly},
    sumeragi::schedule,
};
use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::{
    account::AccountId,
    game_partition::{GamePartitionStateV1, GameUnitExportV1, GameUnitImportProofV1},
    isi::{InstructionBox, game_partition::ImportGameUnitV1},
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use mv::storage::StorageReadOnly as _;
use std::{sync::Arc, time::Duration};

use crate::panic_recovery::{join_recoverable, spawn_blocking_recoverable};

const POLL: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Checks of fetched data, held as plain functions so a test can panic inside them.
#[derive(Clone, Copy)]
struct FetchedChecks {
    snapshot: fn(&GamePartitionStateV1) -> Result<(), String>,
    import: fn(&StateView<'_>, &GameUnitImportProofV1) -> Result<bool, String>,
}

const NATIVE_CHECKS: FetchedChecks = FetchedChecks {
    snapshot: GamePartitionStateV1::validate,
    import: |view, proof| validate_game_partition_import(view, proof),
};

/// A worker over fetched data panicked. The panic hook already logged where.
#[derive(Debug, thiserror::Error)]
#[error("native game delivery worker panicked")]
struct WorkerPanicked;

/// Start a native, dormant-until-installed destination delivery task.
pub fn start(
    state: Arc<State>,
    queue: Arc<Queue>,
    key: KeyPair,
    shutdown: ShutdownSignal,
) -> Child {
    let task = tokio::spawn(run(state, queue, key, NATIVE_CHECKS, shutdown));
    Child::new(task, OnShutdown::Wait(Duration::from_secs(1)))
}

async fn run(
    state: Arc<State>,
    queue: Arc<Queue>,
    key: KeyPair,
    checks: FetchedChecks,
    shutdown: ShutdownSignal,
) {
    let http = match reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(http) => http,
        Err(error) => {
            iroha_logger::error!(%error, "native game delivery HTTP initialization failed");
            return;
        }
    };
    let mut interval = tokio::time::interval(POLL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cursor = 0_usize;
    let mut pending: Option<(Hash, Hash, std::time::Instant)> = None;
    loop {
        tokio::select! {
            () = shutdown.receive() => return,
            _ = interval.tick() => {},
        }
        // Never retain World locks over network IO. Rotation is a local fairness hint,
        // not delivery authority; restart reconstructs every candidate from State.
        let mut candidates = {
            let view = match state.try_view_once() {
                Ok(view) => view,
                Err(error) => {
                    iroha_logger::debug!(%error, "native game discovery snapshot deferred");
                    continue;
                }
            };
            let next = u64::try_from(view.height())
                .unwrap_or(u64::MAX)
                .saturating_add(1);
            let peer = PeerId::new(key.public_key().clone());
            let Ok(committee) = schedule::scheduled_committee(view.world(), next) else {
                continue;
            };
            if !committee.contains(&peer) {
                continue;
            }
            view.world()
                .game_partitions()
                .iter()
                .flat_map(|(_, world)| {
                    world.peers.iter().flat_map(move |peer| {
                        peer.endpoints.iter().map(move |endpoint| {
                            (world.clone(), peer.tracker.instance, endpoint.clone())
                        })
                    })
                })
                .collect::<Vec<_>>()
        };
        if candidates.is_empty() {
            continue;
        }
        let (local, remote_instance, endpoint) = candidates.swap_remove(cursor % candidates.len());
        let world_id = local.world_id;
        cursor = cursor.wrapping_add(1);
        if let Some((world_id, receipt, since)) = pending {
            let imported = {
                let view = match state.try_view_once() {
                    Ok(view) => view,
                    Err(error) => {
                        iroha_logger::debug!(%error, "native game pending snapshot deferred");
                        continue;
                    }
                };
                view.world()
                    .game_partitions()
                    .get(&world_id)
                    .is_some_and(|world| world.imported.contains(&receipt))
            };
            if imported || since.elapsed() >= RETRY_AFTER {
                pending = None;
            } else {
                continue;
            }
        }
        let result = async {
            let body = get_bounded(
                &http,
                &endpoint,
                &format!("v1/game-partitions/{world_id}/state"),
            )
            .await?;
            let Some(record) =
                on_recoverable_worker(move || next_export(checks, &body, &local, remote_instance))
                    .await?
            else {
                return Ok::<_, eyre::Report>(None);
            };
            let receipt = record.receipt_id();
            let body = get_bounded(
                &http,
                &endpoint,
                &format!("v1/game-partitions/{world_id}/exports/{receipt}/proof"),
            )
            .await?;
            // Proof checking and ordinary ingress can take CPU or admission locks.
            // Never run those paths on a Tokio reactor, and retain no StateView
            // while awaiting them or while entering the queue.
            let state = Arc::clone(&state);
            let queue = Arc::clone(&queue);
            let key = key.clone();
            let submitted = on_recoverable_worker(move || {
                import_fetched(&state, &queue, &key, checks, &body, &record)
            })
            .await?;
            // One proof fetch per poll, even if a concurrent validator
            // imported it after the discovery snapshot was sampled.
            Ok(submitted.then_some(receipt))
        };
        let result = tokio::select! {
            () = shutdown.receive() => return,
            result = result => result,
        };
        match result {
            Ok(Some(receipt)) => {
                pending = Some((world_id, receipt, std::time::Instant::now()));
                iroha_logger::info!(%receipt, "native game export import submitted");
            }
            Ok(None) => {}
            Err(error) if error.is::<WorkerPanicked>() => {
                iroha_logger::warn!(world = %world_id, %endpoint, "native game delivery worker panicked; retrying on a later poll");
            }
            Err(error) => {
                iroha_logger::debug!(error = %format_args!("{error:#}"), world = %world_id, %endpoint, "native game delivery deferred")
            }
        }
    }
}

/// Run work on fetched data so that a panic defers this poll instead of stopping the node.
///
/// Suppression is installed on the physical worker, so the process panic hook does not signal
/// shutdown. A raw join failure is outside that boundary and stays a daemon invariant panic.
async fn on_recoverable_worker<T, F>(work: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    join_recoverable(spawn_blocking_recoverable(work))
        .await
        .map_err(|_| WorkerPanicked)?
}

/// Decode one endpoint's snapshot and choose the first export still owed to this root.
fn next_export(
    checks: FetchedChecks,
    body: &[u8],
    local: &GamePartitionStateV1,
    remote_instance: [u8; 32],
) -> Result<Option<GameUnitExportV1>> {
    let remote: GamePartitionStateV1 =
        norito::json::from_slice(body).wrap_err("decode bounded game response")?;
    (checks.snapshot)(&remote).map_err(eyre::Report::msg)?;
    ensure!(
        remote.world_id == local.world_id
            && remote.kernel_hash == local.kernel_hash
            && remote.local_instance == remote_instance,
        "remote discovery world/kernel mismatch"
    );
    Ok(remote.exports.into_iter().find(|record| {
        record.destination == local.local_instance && !local.imported.contains(&record.receipt_id())
    }))
}

/// Decode a fetched proof, check it against committed State and submit its carrier.
///
/// `false` means this root already retains the exact receipt.
fn import_fetched(
    state: &State,
    queue: &Queue,
    key: &KeyPair,
    checks: FetchedChecks,
    body: &[u8],
    record: &GameUnitExportV1,
) -> Result<bool> {
    let proof: GameUnitImportProofV1 =
        norito::json::from_slice(body).wrap_err("decode bounded game response")?;
    ensure!(
        proof.record == *record,
        "receipt differs from discovery; retry a consistent view"
    );
    let valid = {
        let view = state
            .try_view_once()
            .map_err(|error| eyre::eyre!("game proof snapshot deferred: {error}"))?;
        (checks.import)(&view, &proof).map_err(eyre::Report::msg)?
    };
    if !valid {
        return Ok(false);
    }
    submit(state, queue, key, proof)?;
    Ok(true)
}

async fn get_bounded(http: &reqwest::Client, endpoint: &str, path: &str) -> Result<Vec<u8>> {
    let mut base = reqwest::Url::parse(endpoint)?;
    ensure!(
        matches!(base.scheme(), "http" | "https")
            && base.username().is_empty()
            && base.password().is_none(),
        "game peer endpoint must be an uncredentialed HTTP(S) validator URL"
    );
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    let url = base.join(path)?;
    let mut response = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= RESPONSE_BYTES as u64),
        "game response too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes
                .len()
                .checked_add(chunk.len())
                .is_some_and(|n| n <= RESPONSE_BYTES),
            "game response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn submit(state: &State, queue: &Queue, key: &KeyPair, proof: GameUnitImportProofV1) -> Result<()> {
    // This is ordinary ingress. It gets no SCCP local-keeper or pairing-budget bypass.
    let authority = AccountId::new(key.public_key().clone());
    let mut payload = TransactionBuilder::new(
        *state.network_id_ref(),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(ImportGameUnitV1 { proof })])
    .into_payload()?;
    payload.time_to_live_ms = std::num::NonZeroU64::new(RETRY_AFTER.as_millis().try_into()?);
    let route = queue.route_payload_plan_with_state(&payload, state)?;
    let iroha_core::queue::RoutingPlan::Single(route) = route else {
        eyre::bail!("game import requires one root");
    };
    let view = state
        .try_view_once()
        .map_err(|error| eyre::eyre!("game fee snapshot deferred: {error}"))?;
    let time = iroha_core::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
        .map_err(|e| eyre::eyre!("invalid committed fee time: {e:?}"))?;
    let next = u64::try_from(view.height())?
        .checked_add(1)
        .ok_or_else(|| eyre::eyre!("height overflow"))?;
    let witness = iroha_data_model::account::AuthorityWitness::try_from_key(key.public_key())
        .map_err(|e| eyre::eyre!("native game import key is malformed: {e:?}"))?;
    let quote = quote_nexus_fee_admission_draft(
        view.world(),
        view.nexus(),
        view.pipeline(),
        &view.zk().gas,
        &payload,
        &witness,
        time.unwrap_or(0),
        time,
        next,
        Some(route.route.dataspace_id),
    )
    .map_err(|e| eyre::eyre!("native game import fee quote failed: {e:?}"))?;
    drop(view);
    payload.fee_payment = quote.recommended_intent;
    let signed = TransactionBuilder::from_payload(payload)?
        .try_sign(key.private_key())
        .map_err(|e| eyre::eyre!("native game import signing failed: {e:?}"))?;
    let accepted = crate::accept_internal_transaction(
        signed,
        state.network_id_ref(),
        &state.transaction_admission_parameters(),
    )?;
    queue
        .push_with_lane_with_state(accepted, state)
        .map(|_| ())
        .map_err(|e| eyre::eyre!("native game import admission failed: {}", e.err))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use iroha_config::parameters::actual::Queue as QueueConfig;
    use iroha_core::{
        smartcontracts::isi::game_partition::{
            game_partition_export_proof, game_partition_snapshot, unit_step,
        },
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    };
    use iroha_crypto::Algorithm;
    use iroha_data_model::{
        account::Account,
        game_partition::{GameUnitV1, game_unit_id},
        isi::{
            Grant, Log, Register,
            game_partition::{
                ExportGameUnitV1, InstallGamePartitionV1, RegisterGamePartitionPeerV1,
                SeedGameUnitV1,
            },
        },
    };
    use iroha_logger::Level;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    fn world_id() -> Hash {
        Hash::new(b"native-game-delivery-recovery-test")
    }

    fn authority() -> KeyPair {
        KeyPair::from_seed(vec![0xCE; 32], Algorithm::Ed25519)
    }

    /// A member of every fixture root's committee, since only scheduled validators deliver.
    fn validator() -> KeyPair {
        fixture_keys().remove(0)
    }

    fn commit(chain: &mut CertifiedTestChain, instruction: impl Into<InstructionBox>) {
        let when = 2000 + chain.height() * 1000;
        let transaction = chain.sign(&authority(), vec![instruction.into()], when - 1);
        assert_eq!(chain.commit_at(when, vec![transaction]), vec![true]);
    }

    /// A signed root with the game world installed, one block past genesis so a peer can
    /// register it. The validator holds an account to pay for its import carriers.
    fn root(label: &str) -> CertifiedTestChain {
        let world = World::new();
        iroha_core::runtime::activate_additions_for_testing(&world, "iroha.game_partition.v1")
            .expect("activate game partitions before installing the world");
        let mut config = TestChainConfig::new(world, 1000);
        config.chain_id = label.parse().expect("canonical fixture chain label");
        config.clock_bootstrap_in_genesis = true;
        config.genesis_instructions = vec![
            Grant::account_permission(
                iroha_executor_data_model::permission::parameter::CanSetParameters,
                AccountId::new(config.genesis_key.public_key().clone()),
            )
            .into(),
            InstallGamePartitionV1 {
                world_id: world_id(),
                kernel_hash: unit_step::kernel_hash(),
            }
            .into(),
            Register::account(Account::new(AccountId::new(
                validator().public_key().clone(),
            )))
            .into(),
        ];
        let mut chain = CertifiedTestChain::start(config).expect("execute original signed genesis");
        commit(
            &mut chain,
            Log::new(Level::INFO, "authenticate original genesis".to_string()),
        );
        chain
    }

    fn registration(
        source: &CertifiedTestChain,
        label: &str,
        endpoint: String,
    ) -> RegisterGamePartitionPeerV1 {
        RegisterGamePartitionPeerV1 {
            world_id: world_id(),
            chain_id: label.parse().expect("canonical fixture chain label"),
            network_id: source.network_id(),
            genesis: source.committed(1).block().encode_wire().unwrap(),
            successor: source.committed(2).block().encode_wire().unwrap(),
            endpoints: vec![endpoint],
        }
    }

    /// Answer by exact path with a fixed body, as a peer's public read routes would.
    async fn serve(listener: tokio::net::TcpListener, routes: Vec<(String, Vec<u8>)>) {
        'connections: while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0_u8; 8192];
            let mut read = 0;
            // The request line and headers can span multiple TCP reads.
            while !request[..read].ends_with(b"\r\n\r\n") {
                match stream.read(&mut request[read..]).await {
                    Ok(0) | Err(_) => continue 'connections,
                    Ok(count) => read += count,
                }
            }
            let request = String::from_utf8_lossy(&request[..read]);
            let path = request.split_whitespace().nth(1).unwrap_or_default();
            let body = routes.iter().find(|(route, _)| route == path);
            let (status, body) = body.map_or(("404 Not Found", &[][..]), |(_, body)| {
                ("200 OK", body.as_slice())
            });
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(body).await;
        }
    }

    static SNAPSHOT_PANICS_LEFT: AtomicUsize = AtomicUsize::new(1);
    static IMPORT_PANICS_LEFT: AtomicUsize = AtomicUsize::new(1);
    static SUPPRESSED_PANICS: AtomicUsize = AtomicUsize::new(0);

    fn panic_if_any_left(left: &AtomicUsize, message: &str) {
        let panics = left.try_update(Ordering::AcqRel, Ordering::Acquire, |left| {
            left.checked_sub(1)
        });
        if panics.is_ok() {
            if iroha_panic_hook::is_suppressed() {
                SUPPRESSED_PANICS.fetch_add(1, Ordering::AcqRel);
            }
            panic!("{message}");
        }
    }

    /// The native checks, except that each panics the first time it runs.
    const PANICKING_CHECKS: FetchedChecks = FetchedChecks {
        snapshot: |remote| {
            panic_if_any_left(&SNAPSHOT_PANICS_LEFT, "injected game snapshot check panic");
            remote.validate()
        },
        import: |view, proof| {
            panic_if_any_left(&IMPORT_PANICS_LEFT, "injected game proof validation panic");
            validate_game_partition_import(view, proof)
        },
    };

    /// A panic while checking fetched data stays on a recoverable worker, so the process hook
    /// would not signal shutdown. The loop goes on, and a later poll validates the real proof
    /// and puts its carrier in the real queue.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_panicking_check_of_fetched_data_defers_the_poll_and_the_loop_goes_on() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind the peer's read routes");
        let endpoint = format!("http://{}", listener.local_addr().unwrap());

        let mut source = root("game-delivery-source");
        let mut destination = root("game-delivery-destination");
        // This test delivers one way, so nothing ever reads the source's registered endpoint.
        let unread = "http://127.0.0.1:9".to_string();
        commit(
            &mut source,
            registration(&destination, "game-delivery-destination", unread),
        );
        commit(
            &mut destination,
            registration(&source, "game-delivery-source", endpoint),
        );
        commit(
            &mut source,
            SeedGameUnitV1 {
                world_id: world_id(),
                nonce: 7,
                owner: AccountId::new(authority().public_key().clone()),
                hp: 21,
                x: -4,
                work_remaining: 9,
            },
        );
        let unit_id = game_unit_id(world_id(), source.instance().0, 7);
        commit(
            &mut source,
            ExportGameUnitV1 {
                world_id: world_id(),
                unit_id,
                destination: destination.instance().0,
            },
        );
        let snapshot = game_partition_snapshot(&source.state().view(), world_id())
            .unwrap()
            .unwrap();
        let record = snapshot.exports[0].clone();
        let receipt = record.receipt_id();
        let proof = game_partition_export_proof(&source.state().view(), world_id(), receipt)
            .unwrap()
            .unwrap();
        let proof_body = norito::json::to_vec(&proof).unwrap();
        let server = tokio::spawn(serve(
            listener,
            vec![
                (
                    format!("/v1/game-partitions/{}/state", world_id()),
                    norito::json::to_vec(&snapshot).unwrap(),
                ),
                (
                    format!("/v1/game-partitions/{}/exports/{receipt}/proof", world_id()),
                    proof_body.clone(),
                ),
            ],
        ));

        let (events, _) = tokio::sync::broadcast::channel(1);
        let queue = Arc::new(Queue::from_config(QueueConfig::default(), events));
        let state = Arc::clone(destination.state());
        let key = validator();
        let shutdown = ShutdownSignal::new();
        let task = tokio::spawn(run(
            Arc::clone(&state),
            Arc::clone(&queue),
            key.clone(),
            PANICKING_CHECKS,
            shutdown.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(120), async {
            while queue.queued_len() == 0 {
                assert!(!task.is_finished(), "the delivery loop stopped");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a later poll submits the real import");
        assert_eq!(
            SUPPRESSED_PANICS.load(Ordering::Acquire),
            2,
            "the snapshot worker and the proof worker"
        );
        assert_eq!(SNAPSHOT_PANICS_LEFT.load(Ordering::Acquire), 0);
        assert_eq!(IMPORT_PANICS_LEFT.load(Ordering::Acquire), 0);
        assert!(!iroha_panic_hook::is_suppressed());

        shutdown.send();
        task.await.expect("the delivery loop ends without a panic");
        server.abort();
        assert_eq!(queue.queued_len(), 1, "one carrier for one fetched proof");

        // A proof that differs from discovery is refused before any validation.
        let mut other = record;
        other.source_height += 1;
        let error = import_fetched(&state, &queue, &key, NATIVE_CHECKS, &proof_body, &other)
            .expect_err("the fetched proof is for another record");
        assert!(error.to_string().contains("receipt differs"), "{error:#}");
    }

    #[tokio::test]
    async fn a_worker_panic_is_told_apart_from_a_deferral() {
        let panicked = on_recoverable_worker(|| -> Result<()> {
            assert!(iroha_panic_hook::is_suppressed());
            panic!("injected recoverable worker panic");
        })
        .await
        .expect_err("the panic is recovered");
        assert!(panicked.is::<WorkerPanicked>());

        let deferred = on_recoverable_worker(|| -> Result<()> { eyre::bail!("deferred") })
            .await
            .expect_err("the worker's own error");
        assert!(!deferred.is::<WorkerPanicked>());

        assert_eq!(on_recoverable_worker(|| Ok(7)).await.unwrap(), 7);
    }

    fn export(destination: [u8; 32], nonce: u64) -> GameUnitExportV1 {
        GameUnitExportV1 {
            world_id: world_id(),
            source: [1; 32],
            destination,
            kernel_hash: [3; 32],
            unit: GameUnitV1 {
                unit_id: game_unit_id(world_id(), [1; 32], nonce),
                origin: [1; 32],
                owner: AccountId::new(authority().public_key().clone()),
                hp: 9,
                x: 0,
                sequence: 1,
                work_remaining: 1,
            },
            source_height: 3,
        }
    }

    fn partition(local_instance: [u8; 32]) -> GamePartitionStateV1 {
        GamePartitionStateV1 {
            world_id: world_id(),
            local_instance,
            kernel_hash: [3; 32],
            controller: AccountId::new(authority().public_key().clone()),
            peers: Vec::new(),
            units: Vec::new(),
            exports: Vec::new(),
            imported: Vec::new(),
            known_units: Vec::new(),
        }
    }

    #[test]
    fn next_export_takes_the_first_export_still_owed_to_this_root() {
        const UNCHECKED: FetchedChecks = FetchedChecks {
            snapshot: |_| Ok(()),
            ..NATIVE_CHECKS
        };
        let (source, here) = ([1; 32], [2; 32]);
        let mut remote = partition(source);
        remote.exports = vec![export([9; 32], 1), export(here, 2), export(here, 3)];
        let body = norito::json::to_vec(&remote).unwrap();
        let mut local = partition(here);

        let first = next_export(UNCHECKED, &body, &local, source).unwrap();
        assert_eq!(first.as_ref(), Some(&remote.exports[1]));

        local.imported.push(remote.exports[1].receipt_id());
        let second = next_export(UNCHECKED, &body, &local, source).unwrap();
        assert_eq!(second.as_ref(), Some(&remote.exports[2]));

        local.imported.push(remote.exports[2].receipt_id());
        assert_eq!(next_export(UNCHECKED, &body, &local, source).unwrap(), None);

        let wrong_root = next_export(UNCHECKED, &body, &local, [7; 32]).unwrap_err();
        assert!(
            wrong_root.to_string().contains("mismatch"),
            "{wrong_root:#}"
        );
        let undecodable = next_export(UNCHECKED, b"{", &local, source).unwrap_err();
        assert!(
            undecodable.to_string().contains("decode"),
            "{undecodable:#}"
        );
        let refused = next_export(NATIVE_CHECKS, &body, &local, source).unwrap_err();
        assert!(refused.to_string().contains("custody"), "{refused:#}");
    }
}
