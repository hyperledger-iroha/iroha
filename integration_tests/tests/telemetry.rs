//! Telemetry and metrics surface integration tests.
use eyre::ensure;
use iroha_data_model::{Level, isi::Log};
use iroha_model_base::peer::Peer;
use iroha_test_network::NetworkBuilder;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::{runtime::Runtime, time::Instant};
const GENESIS_ACCOUNT_KEYS: &[&str] = &[
    "accounts{domain=\"garden_of_live_flowers.universal\"}",
    "accounts{domain=\"genesis.universal\"}",
    "accounts{domain=\"wonderland.universal\"}",
];
const TELEMETRY_REQUIRED_KEYS: &[&str] = &[
    "block_height",
    "block_height_non_empty",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"+Inf\"}",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"100\"}",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"1500\"}",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"30000\"}",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"500\"}",
    "sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"5000\"}",
    "sumeragi_commit_latency_ms_count{lane=\"global\"}",
    "sumeragi_commit_latency_ms_sum{lane=\"global\"}",
    "sumeragi_commits_total{lane=\"global\"}",
    "sumeragi_committed_height{lane=\"global\"}",
    "sumeragi_applied_height{lane=\"global\"}",
    "connected_peers",
    "domains",
    "sumeragi_dropped_total{lane=\"global\",queue=\"ingress\"}",
    "sumeragi_dropped_total{lane=\"global\",queue=\"held\"}",
    "sumeragi_dropped_total{lane=\"global\",queue=\"serve\"}",
    "last_commit_time_ms",
    "queue_size",
    "tx_amount_bucket{le=\"+Inf\"}",
    "tx_amount_bucket{le=\"-10\"}",
    "tx_amount_bucket{le=\"-1000\"}",
    "tx_amount_bucket{le=\"-100000\"}",
    "tx_amount_bucket{le=\"-10000000\"}",
    "tx_amount_bucket{le=\"-1000000000\"}",
    "tx_amount_bucket{le=\"0\"}",
    "tx_amount_bucket{le=\"10\"}",
    "tx_amount_bucket{le=\"1000\"}",
    "tx_amount_bucket{le=\"100000\"}",
    "tx_amount_bucket{le=\"10000000\"}",
    "tx_amount_bucket{le=\"1000000000\"}",
    "tx_amount_count",
    "tx_amount_sum",
    "txs{type=\"accepted\"}",
    "txs{type=\"rejected\"}",
    "txs{type=\"total\"}",
    "uptime_since_genesis_ms",
    "view_changes",
];
fn builder_with_full_telemetry() -> NetworkBuilder {
    NetworkBuilder::new().with_config_layer(|layer| {
        layer.write("telemetry_profile", "full");
    })
}
struct MetricsReader {
    map: HashMap<String, f64>,
}
impl MetricsReader {
    fn new(raw: &str) -> Self {
        let map = raw
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                let mut iter = line.split(' ');
                let key = iter.next().expect("key").to_owned();
                let value = iter.next().expect("value").parse().unwrap();
                assert!(iter.next().is_none());
                (key, value)
            })
            .collect();
        Self { map }
    }
    fn get(&self, key: impl AsRef<str>) -> f64 {
        let Some(value) = self.map.get(key.as_ref()) else {
            panic!("key \"{}\" does not exist", key.as_ref());
        };
        *value
    }
}

async fn metrics_text(http: &reqwest::Client, url: &reqwest::Url) -> eyre::Result<String> {
    let response = http.get(url.clone()).send().await?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "GET {url} returned {}",
        response.status()
    );
    Ok(response.text().await?)
}

// The exporter schedules a lazy refresh. A status request does not initialize
// the gauges, and a gather can cross publication of the account labels.
// Only that initial absence is retryable. Never combine fields from two scrapes.
#[allow(clippy::float_cmp)]
fn genesis_ready(snapshot: &MetricsReader) -> eyre::Result<bool> {
    for &key in TELEMETRY_REQUIRED_KEYS {
        ensure!(snapshot.map.contains_key(key), "missing metric key {key}");
    }
    // Two sample mints, six sample SoraCloud balances, and eight fee and
    // eight SoraCloud balances from the permissioned network bootstrap.
    let count = snapshot.get("tx_amount_count");
    ensure!(
        matches!(count, 0.0 | 24.0),
        "unexpected genesis transaction count {count}"
    );
    assert_eq!(snapshot.get("tx_amount_bucket{le=\"0\"}"), 0.0);
    if count != 0.0 {
        assert_eq!(snapshot.get("tx_amount_sum"), 15_000_057.0);
        assert_eq!(snapshot.get("tx_amount_bucket{le=\"1000\"}"), 2.0);
    }
    let domains = snapshot.get("domains");
    ensure!(
        matches!(domains, 0.0 | 8.0),
        "unexpected genesis domain count {domains}"
    );
    let mut complete = domains != 0.0 && count != 0.0;
    for &key in GENESIS_ACCOUNT_KEYS {
        match snapshot.map.get(key) {
            Some(&value) => ensure!(value == 0.0, "unexpected genesis {key} value {value}"),
            None => complete = false,
        }
    }
    Ok(complete)
}

// Kura can have the block before the driver acknowledges BlockApplied.
fn global_applied(snapshot: &MetricsReader) -> eyre::Result<bool> {
    let height = snapshot.get("sumeragi_applied_height{lane=\"global\"}");
    ensure!(
        height.is_finite() && height >= 1.0 && height.fract() == 0.0,
        "invalid global applied height {height}"
    );
    Ok(height >= 2.0)
}

// Bound each HTTP read by the shared deadline and return one complete scrape.
async fn wait_for_metrics<F, Fut>(
    deadline: Instant,
    ready: fn(&MetricsReader) -> eyre::Result<bool>,
    mut read: F,
) -> eyre::Result<MetricsReader>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = eyre::Result<String>>,
{
    loop {
        ensure!(Instant::now() < deadline, "metrics deadline elapsed");
        let text = tokio::time::timeout_at(deadline, read()).await??;
        let snapshot = MetricsReader::new(&text);
        let complete = ready(&snapshot)?;
        ensure!(Instant::now() < deadline, "metrics deadline elapsed");
        if complete {
            return Ok(snapshot);
        }
        tokio::time::sleep_until(deadline.min(Instant::now() + Duration::from_millis(100))).await;
    }
}

fn genesis_scrape(domains: u64, accounts: &[&str]) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for &key in TELEMETRY_REQUIRED_KEYS.iter().chain(accounts) {
        let value = match key {
            "domains" => domains,
            "tx_amount_sum" => 15_000_057,
            "tx_amount_count" => 24,
            "tx_amount_bucket{le=\"1000\"}" => 2,
            _ => 0,
        };
        writeln!(text, "{key} {value}").unwrap();
    }
    text
}

#[tokio::test(start_paused = true)]
async fn genesis_requires_all_domain_gauges_in_one_scrape() -> eyre::Result<()> {
    let start = Instant::now();
    let mut samples = [
        genesis_scrape(0, &[]),
        genesis_scrape(0, GENESIS_ACCOUNT_KEYS),
        genesis_scrape(8, GENESIS_ACCOUNT_KEYS).replace("tx_amount_count 24", "tx_amount_count 0"),
        genesis_scrape(8, &GENESIS_ACCOUNT_KEYS[..2]),
        genesis_scrape(8, &GENESIS_ACCOUNT_KEYS[2..]),
        format!("{}marker 6\n", genesis_scrape(8, GENESIS_ACCOUNT_KEYS)),
    ]
    .into_iter();
    let snapshot = wait_for_metrics(start + Duration::from_secs(1), genesis_ready, || {
        std::future::ready(Ok(samples.next().expect("unexpected extra read")))
    })
    .await?;
    assert_eq!(samples.len(), 0);
    assert_eq!(Instant::now() - start, Duration::from_millis(500));
    assert!(snapshot.get("marker") >= 6.0);
    assert!(genesis_ready(&snapshot)?);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cold_genesis_never_masks_invalid_metrics_or_extends_the_deadline() {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(50);
    for invalid in [
        genesis_scrape(7, &[]),
        genesis_scrape(0, &[]).replace("domains 0", "domains NaN"),
        genesis_scrape(0, &[]).replace("tx_amount_count", "other_count"),
        genesis_scrape(0, &[]).replace("tx_amount_count 24", "tx_amount_count NaN"),
        format!("{}{} 1\n", genesis_scrape(0, &[]), GENESIS_ACCOUNT_KEYS[0]),
    ] {
        let mut body = Some(invalid);
        let result = wait_for_metrics(deadline, genesis_ready, || {
            std::future::ready(Ok(body.take().expect("invalid metrics cannot retry")))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(Instant::now(), start);
    }
    let mut reads = 0;
    let result = wait_for_metrics(deadline, genesis_ready, || {
        reads += 1;
        std::future::ready(Ok(genesis_scrape(8, &GENESIS_ACCOUNT_KEYS[..2])))
    })
    .await;
    assert!(result.is_err());
    assert_eq!(reads, 1);
    assert_eq!(Instant::now(), deadline);
}

#[tokio::test(start_paused = true)]
async fn global_apply_waits_for_acknowledgement_and_keeps_the_same_scrape() -> eyre::Result<()> {
    let start = Instant::now();
    let mut observations = [1, 2].into_iter();
    let snapshot = wait_for_metrics(start + Duration::from_secs(1), global_applied, || {
        let applied = observations.next().expect("unexpected metrics read");
        std::future::ready(Ok(format!(
            "sumeragi_committed_height{{lane=\"global\"}} 2\nsumeragi_applied_height{{lane=\"global\"}} {applied}\nmarker {applied}"
        )))
    }).await?;
    assert_eq!(observations.len(), 0);
    assert_eq!(Instant::now() - start, Duration::from_millis(100));
    assert!(snapshot.get("marker") >= 2.0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn global_apply_rejects_invalid_reads_and_stops_at_the_shared_deadline() {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(50);
    for failure in [
        Err(eyre::eyre!("metrics refused")),
        Ok("sumeragi_applied_height{lane=\"global\"} NaN".to_owned()),
    ] {
        let mut failure = Some(failure);
        let result = wait_for_metrics(deadline, global_applied, || {
            std::future::ready(failure.take().expect("terminal error cannot retry"))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(Instant::now(), start);
    }
    let mut reads = 0;
    let result = wait_for_metrics(deadline, global_applied, || {
        reads += 1;
        std::future::ready(Ok("sumeragi_applied_height{lane=\"global\"} 1".to_owned()))
    })
    .await;
    assert!(result.is_err());
    assert_eq!(reads, 1);
    assert_eq!(Instant::now(), deadline);
    let expired = wait_for_metrics(deadline, global_applied, || {
        reads += 1;
        std::future::ready(Ok("sumeragi_applied_height{lane=\"global\"} 2".to_owned()))
    })
    .await;
    assert!(expired.is_err());
    assert_eq!(reads, 1);
}

use integration_tests::sandbox;
fn start_network(
    builder: NetworkBuilder,
    context: &'static str,
) -> eyre::Result<Option<(sandbox::SerializedNetwork, Runtime)>> {
    sandbox::start_network_blocking_or_skip(builder, context)
}
#[tokio::test]
async fn telemetry_permissioned_smoke() -> eyre::Result<()> {
    let builder = builder_with_full_telemetry()
        .with_peers(4)
        .with_block_cadence(std::time::Duration::from_secs(2));
    let Some(network) =
        sandbox::start_network_async_or_skip(builder, stringify!(telemetry_permissioned_smoke))
            .await?
    else {
        return Ok(());
    };
    // Check the signed genesis allocations before submitting any transactions.
    let http_client = reqwest::Client::builder()
        .timeout(integration_tests::http::request_timeout())
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let peer_deadline = Instant::now() + network.sync_timeout();
    let genesis_url = network.client().client().endpoint().join("/metrics")?;
    wait_for_metrics(peer_deadline, genesis_ready, || {
        metrics_text(&http_client, &genesis_url)
    })
    .await?;
    // Genesis readiness does not imply that every P2P handshake has completed.
    // Share the genesis deadline across all four signed observations.
    for peer in network.peers() {
        let others: HashSet<_> = network
            .peers()
            .iter()
            .filter(|x| x.id() != peer.id())
            .map(|x| Peer::new(x.p2p_address(), x.id()))
            .collect();
        let peer_client = peer.client();
        let operator_key_pair = peer_client
            .client()
            .operator_key_pair()
            .expect("test-network clients carry the peer operator key");
        let peers_uri: iroha_torii::Uri = "/v1/peers".parse().expect("static peers URI");
        loop {
            ensure!(
                tokio::time::Instant::now() < peer_deadline,
                "peer discovery deadline elapsed"
            );
            // Every observation has a fresh signed nonce; do not replay auth headers.
            let operator_headers = iroha_torii::operator_signed_request_headers(
                operator_key_pair,
                peer_client.client().network_id(),
                &iroha_torii::Method::GET,
                &peers_uri,
                &[],
            )?;
            let response = tokio::time::timeout_at(peer_deadline, async {
                let response = http_client
                    .get(peer_client.client().endpoint().join("/v1/peers")?)
                    .headers(operator_headers)
                    .header("Accept", "application/json")
                    .send()
                    .await?;
                ensure!(
                    response.status().is_success(),
                    "signed /v1/peers returned {}",
                    response.status()
                );
                let response_body = response.text().await?;
                norito::json::from_str::<Vec<Peer>>(&response_body)
                    .map_err(|err| eyre::eyre!("decode peers response: {err}"))
            })
            .await??;
            ensure!(
                tokio::time::Instant::now() < peer_deadline,
                "peer discovery deadline elapsed"
            );
            if online_peer_set_is_complete(&response, &others)? {
                break;
            }
            tokio::time::sleep_until(
                peer_deadline
                    .min(tokio::time::Instant::now() + std::time::Duration::from_millis(100)),
            )
            .await;
        }
    }
    // Submit outside the Tokio runtime, retaining the SDK's fee quote and finality checks.
    let client = network.client();
    integration_tests::sync::run_on_dedicated_thread(move || {
        client.submit(
            Log::new(Level::INFO, "mewo".to_owned()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
    })
    .await??;
    network.ensure_blocks_with(|x| x.non_empty >= 2).await?;
    let apply_deadline = Instant::now() + network.sync_timeout();
    for peer in network.peers() {
        let url = peer.client().client().endpoint().join("/metrics")?;
        let snapshot = wait_for_metrics(apply_deadline, global_applied, || {
            metrics_text(&http_client, &url)
        })
        .await?;
        let status = crate::status_poll::read_until(apply_deadline, || peer.status()).await?;
        assert!(
            status.commit_time_ms > 0,
            "No peer can commit block immediately, even the leader one"
        );
        assert!(snapshot.get("sumeragi_commits_total{lane=\"global\"}") >= 1.0);
        assert!(snapshot.get("sumeragi_committed_height{lane=\"global\"}") >= 2.0);
        assert!(snapshot.get("sumeragi_applied_height{lane=\"global\"}") >= 2.0);
        assert_eq!(
            snapshot.get("sumeragi_commit_latency_ms_count{lane=\"global\"}"),
            snapshot.get("sumeragi_commit_latency_ms_bucket{lane=\"global\",le=\"+Inf\"}")
        );
    }
    Ok(())
}
#[test]
fn status_reports_npos_mode_tag_on_start() -> eyre::Result<()> {
    let builder = builder_with_full_telemetry()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus();
    let Some((network, rt)) =
        start_network(builder, stringify!(status_reports_npos_mode_tag_on_start))?
    else {
        return Ok(());
    };
    let status = crate::status_poll::read_client(&rt, &network.client())?;
    let sumeragi = status
        .sumeragi
        .expect("sumeragi status must be present when telemetry is enabled");
    ensure!(
        // /status projects the authenticated schedule's mode, not the P2P handshake tag.
        sumeragi.mode_tag == "npos",
        "expected /status mode_tag to be npos, got {}",
        sumeragi.mode_tag
    );
    Ok(())
}

/// A partial known set may still be handshaking; duplicates and foreign endpoints
/// are protocol failures, not reasons to retry until the timeout.
fn online_peer_set_is_complete(observed: &[Peer], expected: &HashSet<Peer>) -> eyre::Result<bool> {
    let mut identities = HashSet::new();
    for peer in observed {
        ensure!(
            identities.insert(peer.id()),
            "duplicate online peer {}",
            peer.id()
        );
        let registered = expected
            .get(peer)
            .ok_or_else(|| eyre::eyre!("unexpected online peer {}", peer.id()))?;
        ensure!(
            peer.address() == registered.address(),
            "online peer endpoint changed for {}",
            peer.id()
        );
    }
    Ok(identities.len() == expected.len())
}

#[test]
fn online_peer_readiness_requires_all_unique_expected_identities_and_endpoints() -> eyre::Result<()>
{
    let peer = |seed: u8| {
        let key =
            iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519);
        Peer::new("127.0.0.1:1337".parse().unwrap(), key.public_key().clone())
    };
    let a = peer(1);
    let b = peer(2);
    let foreign = peer(3);
    let expected = HashSet::from([a.clone(), b.clone()]);
    assert!(!online_peer_set_is_complete(&[], &expected)?);
    assert!(!online_peer_set_is_complete(&[a.clone()], &expected)?);
    assert!(online_peer_set_is_complete(
        &[b.clone(), a.clone()],
        &expected
    )?);
    assert!(online_peer_set_is_complete(&[a.clone(), a.clone()], &expected).is_err());
    assert!(online_peer_set_is_complete(&[a.clone(), foreign], &expected).is_err());
    let moved = Peer::new("127.0.0.1:1338".parse()?, b.id().clone());
    assert!(online_peer_set_is_complete(&[a, moved], &expected).is_err());
    Ok(())
}
