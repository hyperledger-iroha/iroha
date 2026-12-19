//! Receiver resource qualification on eight serially acquired certified blocks on the declared Mac.

use super::*;
use iroha_core::sumeragi::certified_chain::CertifiedBlock;
use iroha_model_base::metadata::Metadata;
use rs16_last_row::{PHASE, Recovery};
use std::{collections::BTreeSet, process::Command};

#[path = "rs16_repair_resources.rs"]
mod resources;
use resources::{INTERVAL, Identity, RSS_LIMIT};

const BLOCKS: usize = 8;
const METADATA_BYTES: usize = 16 * 1024;
const LATENCY_LIMIT: Duration = Duration::from_secs(10);

/// Each signed transaction carries exactly this many printable, deterministic bytes.
fn metadata_value(height: u64) -> String {
    const PRINTABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut stream = blake3::Hasher::new();
    stream.update(b"RS16 receiver repair fixture metadata");
    stream.update(&height.to_le_bytes());
    let mut bytes = vec![0; METADATA_BYTES];
    stream.finalize_xof().fill(&mut bytes);
    bytes
        .into_iter()
        .map(|byte| char::from(PRINTABLE[usize::from(byte & 63)]))
        .collect()
}

fn current_host() -> Result<()> {
    let host = Command::new("/usr/sbin/sysctl")
        .args(["-n", "machdep.cpu.brand_string", "hw.memsize"])
        .output()?;
    ensure!(host.status.success(), "cannot identify the profile host");
    let host = std::str::from_utf8(&host.stdout)?;
    ensure!(
        host.lines().eq(["Apple M4 Max", "137438953472"]),
        "this workload requires Apple M4 Max with 128 GiB; observed {host:?}"
    );
    eprintln!(
        "RS16_REPAIR_HOST cpu=Apple_M4_Max ram_bytes=137438953472 interval_ms={} rss_limit_bytes={RSS_LIMIT} p95_limit_ms={}",
        INTERVAL.as_millis(),
        LATENCY_LIMIT.as_millis()
    );
    Ok(())
}

fn identities(network: &Network, rt: &Runtime, peers: &[&NetworkPeer]) -> Result<Vec<Identity>> {
    peers
        .iter()
        .map(|peer| {
            let (pid, run) = rs16_threshold_evidence::process_run(network, peer, rt)?;
            Ok(Identity {
                peer: peer.mnemonic().to_owned(),
                role: if network.validators().contains(peer) {
                    "validator"
                } else {
                    "observer"
                },
                pid,
                run,
            })
        })
        .collect()
}

fn measure<T>(
    phase: &str,
    network: &Network,
    rt: &Runtime,
    peers: &[&NetworkPeer],
    body: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let ids = identities(network, rt, peers)?;
    let value = resources::sample_during(phase, &ids, body)?;
    ensure!(
        identities(network, rt, peers)? == ids,
        "daemon identity changed during {phase}"
    );
    Ok(value)
}

struct Target {
    account: AccountId,
    block: CertifiedBlock,
    rows: rs16_row_source::Rows,
}

fn originals(network: &Network, warm: &CertifiedBlock) -> Result<Vec<Target>> {
    let mut targets: Vec<Target> = Vec::with_capacity(BLOCKS);
    for index in 0..BLOCKS {
        let height = 3 + u64::try_from(index)?;
        let mut metadata = Metadata::default();
        let value = metadata_value(height);
        let metadata_digest = blake3::hash(value.as_bytes());
        metadata.insert("rs16_repair_sample".parse()?, value.as_str());
        let (account, block) = rs16_last_row::certify_registration(network, height, metadata)?;
        let prev = targets.last().map_or(warm, |target| &target.block);
        let rows = rs16_row_source::Rows::from_certified(prev, &block)?;
        let recommended = iroha_sumeragi::availability::recommended_data_availability_layout();
        ensure!(
            rows.k == 4
                && rows.width == 6
                && rows.shape.payload_bytes() >= METADATA_BYTES
                && rows.shape == recommended.shape(u64::try_from(rows.shape.payload_bytes())?)?,
            "wrong signed geometry or payload length at {height}"
        );
        eprintln!(
            "RS16_REPAIR_ORIGINAL height={height} block={} metadata_bytes={METADATA_BYTES} metadata_blake3={metadata_digest} payload_bytes={} k={} width={} stripes={} terminal_row_bytes={}",
            block.committed().core_hash(),
            rows.shape.payload_bytes(),
            rows.k,
            rows.width,
            rows.stripes,
            rows.shape.terminal_row_bytes()
        );
        targets.push(Target {
            account,
            block,
            rows,
        });
    }
    Ok(targets)
}

/// The nearest-rank 95th percentile of exactly eight samples is the eighth order statistic.
fn p95(latencies: &[Duration]) -> Result<Duration> {
    ensure!(
        latencies.len() == BLOCKS,
        "must repair all {BLOCKS} original blocks"
    );
    let mut sorted = latencies.to_vec();
    sorted.sort_unstable();
    Ok(sorted[(95 * BLOCKS).div_ceil(100) - 1])
}

#[test]
#[ignore = "eight-block Apple M4 Max / 128 GiB repair resource profile"]
fn eight_paid_blocks_meet_observer_repair_limits() -> Result<()> {
    current_host()?;
    rs16_last_row::with_network(
        "eight_paid_blocks_meet_observer_repair_limits",
        4,
        |network, rt, runs| {
            let observer = &network.observers()[0];
            let signer = &network.validators()[0];
            let original = rs16_threshold_evidence::process_run(network, observer, rt)?;
            let all = network.all_peers().collect::<Vec<_>>();
            let warm = measure("warm", network, rt, &all, || {
                rs16_last_row::warm(network, rt)
            })?;
            rt.block_on(observer.shutdown());
            ensure!(!observer.is_running());
            let validators = network.validators().iter().collect::<Vec<_>>();
            let targets = measure("certify", network, rt, &validators, || {
                originals(network, &warm)
            })?;
            let run = rs16_last_row::restart_observer(network, rt, original, runs)?;
            let mut source = rt.block_on(rs16_row_source::Source::connect(
                network,
                signer,
                observer,
                Instant::now() + PHASE,
            ))?;
            let result = (|| -> Result<()> {
                let mut latencies = Vec::with_capacity(BLOCKS);
                let mut acquisitions = BTreeSet::new();
                for Target {
                    account,
                    block,
                    rows,
                } in &targets
                {
                    let height = block.committed().height();
                    let receiver = rs16_threshold_evidence::Receiver::new(
                        network,
                        observer,
                        run,
                        block,
                        rows,
                        &signer.id(),
                    )?;
                    let Recovery {
                        acquisition,
                        latency,
                    } = measure(
                        &format!("repair_h{height}"),
                        network,
                        rt,
                        &[observer],
                        || {
                            rs16_last_row::drive(
                                network,
                                rt,
                                &mut source,
                                rows,
                                &receiver,
                                block,
                                account,
                            )
                        },
                    )?;
                    ensure!(
                        acquisitions.insert(acquisition),
                        "reused acquisition ID {acquisition} on the same observer process"
                    );
                    eprintln!(
                        "RS16_REPAIR_APPLIED height={height} block={} observer_pid={} observer_run={} acquisition={acquisition} payload_bytes={} release_to_applied_us={}",
                        block.committed().core_hash(),
                        run.0,
                        run.1,
                        rows.shape.payload_bytes(),
                        latency.as_micros()
                    );
                    latencies.push(latency);
                }
                let p95 = p95(&latencies)?;
                eprintln!(
                    "RS16_REPAIR_RESULT repaired={} p95_us={} limit_us={}",
                    latencies.len(),
                    p95.as_micros(),
                    LATENCY_LIMIT.as_micros()
                );
                ensure!(
                    p95 <= LATENCY_LIMIT,
                    "observed release-to-applied p95 {p95:?} exceeds {LATENCY_LIMIT:?}"
                );
                Ok(())
            })();
            let stopped = rt.block_on(source.shutdown());
            result.and(stopped)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_requires_eight_latencies_and_includes_the_slowest() {
        let values = [2, 8, 4, 9, 1, 7, 6, 3].map(Duration::from_secs);
        assert_eq!(p95(&values).unwrap(), Duration::from_secs(9));
        assert!(p95(&values[..7]).is_err());
    }

    #[test]
    fn all_eight_metadata_values_are_distinct_printable_16_kib() {
        let values = (3..3 + BLOCKS as u64)
            .map(metadata_value)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            blake3::hash(metadata_value(3).as_bytes()).to_hex().as_str(),
            "3397f82d19103c563a88a2a2ed8a30c6925e39fbe667b6a54678de4d0c799a4a"
        );
        assert_eq!(values.len(), BLOCKS);
        for value in values {
            assert_eq!(value.len(), METADATA_BYTES);
            assert!(
                value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            );
        }
    }
}
