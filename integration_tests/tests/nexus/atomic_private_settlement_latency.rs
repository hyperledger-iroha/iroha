//! Exploratory single-host measurements on fresh validator processes.
//! These tests do not produce registered release sessions. The common clock ends
//! after every peer supplies a matching receipt and signed finality evidence.
//! Wallet completion is also recorded separately from the all-peer observation.

use super::*;

const SEED: u64 = 0x4243_4b32_3601;

fn matrix(participants: usize, count: usize) -> Result<Vec<MatchedBenchmarkWorkloadV1>> {
    ensure!(matches!(participants, 2 | 3 | 4 | 8));
    ensure!(count == 1 || (participants == 3 && matches!(count, 2 | 4 | 8)));
    (0..count)
        .map(|i| MatchedBenchmarkWorkloadV1::new(participants, SEED, u64::try_from(i)?, false))
        .collect()
}

#[test]
fn matrix_is_bounded_and_distinguishes_every_payment() -> Result<()> {
    for participants in [2, 3, 4, 8] {
        let one = matrix(participants, 1)?;
        assert_eq!(one[0].payments.len(), participants);
        assert_eq!(one[0].digest()?, matrix(participants, 1)?[0].digest()?);
    }
    for count in [1, 2, 4, 8] {
        let jobs = matrix(3, count)?;
        let mut vectors = std::collections::BTreeSet::new();
        let mut assets = std::collections::BTreeSet::new();
        for job in jobs {
            assert!(vectors.insert(job.digest()?));
            for leg in job.payments {
                assert!(assets.insert(leg.source.definition().clone()));
            }
        }
        assert_eq!(assets.len(), 3 * count);
    }
    for (n, jobs) in [(1, 1), (3, 0), (3, 9), (8, 8)] {
        assert!(matrix(n, jobs).is_err());
    }
    Ok(())
}

// The shared payer has funded at least this registration. Other wallets may
// already have registered or finalized. Keep the single-wallet check exact.
// A later independent balance read must account for all 2 * bundles carriers.
fn check_registration_balance(before: &Quantity, after: &Quantity, bundles: usize) -> Result<()> {
    ensure!(matches!(bundles, 1 | 2 | 4 | 8));
    let max = u32::try_from(2 * bundles - 1)?;
    ensure!(
        (1..=max).any(|count| {
            ensure_exact_private_settlement_carrier_fees(before, after, count, "registration")
                .is_ok()
        }),
        "registration balance outside the batch's possible carrier charges"
    );
    Ok(())
}

#[test]
fn registration_balance_accepts_only_whole_fees_in_the_pending_window() -> Result<()> {
    let opening: Quantity = "1".parse()?;
    for (jobs, amount, valid) in [
        (1, "0.999", true),
        (1, "0.998", false),
        (2, "0.997", true),
        (2, "0.996", false),
        (4, "0.9945", false),
        (8, "0.985", true),
        (8, "1", false),
        (0, "0.999", false),
    ] {
        assert_eq!(
            check_registration_balance(&opening, &amount.parse()?, jobs).is_ok(),
            valid
        );
    }
    Ok(())
}

fn private_batch(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
    workloads: &[MatchedBenchmarkWorkloadV1],
    activation: u64,
) -> Result<(Vec<f64>, Duration)> {
    let sponsor = network.client();
    let routes = routes_from_network(network, shape)?;
    let committees = committees_from_network(network, shape, &routes)?;
    let expiry = activation
        .checked_add(1000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let mut inputs = Vec::new();
    let mut height = activation;
    for workload in workloads {
        let governed = workload.governance(&routes, activation, expiry)?;
        let data = workload.private_data()?;
        height = activate_governed_private_pools(
            &sponsor,
            network.network_id(),
            &governed,
            &data,
            expiry,
        )?;
        inputs.push((governed, data));
    }
    // One common committed anchor after all disjoint funding transactions.
    let mut cases = Vec::new();
    let mut identities = std::collections::BTreeSet::new();
    for (governed, data) in inputs {
        let manifest = proof_manifest(network.network_id(), height, expiry, &governed)?;
        ensure!(
            identities.insert(manifest.bundle_id),
            "repeated bundle identity"
        );
        let case = benchmark_one_call::Case::new(
            network,
            &sponsor,
            &governed,
            &data,
            &committees,
            &manifest,
        )?;
        cases.push((case, governed));
    }
    let fees = sponsor_nexus_fee_balance(&sponsor)?;
    // Include dispatch and queueing. One process-wide prover allowance bounds all
    // simultaneous wallet calls, each of which owns its own durable directory.
    let started = Instant::now();
    let results = thread::scope(|scope| -> Result<Vec<_>> {
        let mut handles = Vec::new();
        let committees = &committees;
        let sponsor = &sponsor;
        for (case, legs) in cases {
            handles.push(
                thread::Builder::new()
                    .stack_size(TEST_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        case.measure_member(network, sponsor, &legs, committees, started)
                    })?,
            );
        }
        let joined = handles
            .into_iter()
            .map(|handle| handle.join())
            .collect::<Vec<_>>();
        joined
            .into_iter()
            .map(|entry| entry.map_err(|_| eyre!("wallet worker panicked"))?)
            .collect()
    })?;
    let mut elapsed = Vec::new();
    let mut heights = std::collections::BTreeSet::new();
    for result in &results {
        check_registration_balance(&fees, &result.fee_before_finalization, workloads.len())?;
        let receipt = &result.receipt;
        ensure!(
            identities.remove(&receipt.manifest.bundle_id),
            "unexpected terminal bundle"
        );
        ensure!(wait_for_identical_receipt(network, receipt.manifest.bundle_id)? == *receipt);
        heights.insert(receipt.finalized_height);
        elapsed.push(result.end_to_end);
    }
    ensure!(identities.is_empty());
    // A block may contain several finalizations. Authenticate each distinct block
    // on all original validators exactly once, after comparing each receipt.
    for at in heights {
        ensure!(
            verify_signed_rs16_finality(network, runtime, at)?.observations
                == u64::try_from(shape.process_count())?
        );
    }
    let all = started.elapsed();
    ensure_exact_private_settlement_carrier_fees(
        &fees,
        &sponsor_nexus_fee_balance(&sponsor)?,
        u32::try_from(workloads.len() * 2)?,
        "concurrent registration and finalization",
    )?;
    Ok((elapsed, all))
}

fn transparent(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
    workload: &MatchedBenchmarkWorkloadV1,
    activation: u64,
) -> Result<Duration> {
    let authority = network.client();
    let settlement = workload.settlement(
        network.network_id(),
        activation
            .checked_add(1000)
            .ok_or_else(|| eyre!("expiry overflow"))?,
    )?;
    grant_transparent_control_consents(network, workload, &settlement)?;
    wait_for_transparent_control_consents(network, &settlement)?;
    let initial = read_matched_control_prestate(network, shape, workload)?;
    let expected = transparent_control_balance_expectations(workload, &initial)?;
    let started = Instant::now();
    let transaction = build_transparent_control_carrier(&authority, &settlement)?;
    let entrypoint = transaction.hash_as_entrypoint();
    let mut source_id = [0_u8; Hash::LENGTH];
    source_id.copy_from_slice(transaction.hash().as_ref());
    authority.submit_transaction_and_wait(&transaction)?;
    let receipt = wait_for_identical_settlement_finality(network, source_id)?;
    validate_transparent_native_receipt(&receipt, &transaction, shape.participants)?;
    let carrier = wait_for_identical_canonical_carrier(network, entrypoint)?;
    let business = wait_for_matched_business_receipt(network, &settlement, &carrier, started)?;
    ensure!(receipt.block_header.height() == carrier.height());
    ensure!(
        verify_signed_rs16_finality(network, runtime, carrier.height().get())?.observations
            == u64::try_from(shape.process_count())?
    );
    let elapsed = started.elapsed();
    wait_for_transparent_control_balances(network, shape, &expected, "transparent balances")?;
    let replay = fresh_transparent_control_replay(&authority, &settlement, entrypoint)?;
    ensure!(
        authority.submit_transaction_and_wait(&replay).is_err(),
        "replay accepted"
    );
    wait_for_matched_replay_rejection(network, &replay, &settlement)?;
    wait_for_transparent_control_balances(network, shape, &expected, "replay changed balances")?;
    ensure!(
        wait_for_matched_business_receipt(network, &settlement, &carrier, Instant::now())?
            == business
    );
    Ok(elapsed)
}

fn run(participants: usize, bundles: usize, private: bool) -> Result<()> {
    ensure!(private || bundles == 1);
    let shape = TopologyShape::new(participants);
    shape.validate()?;
    let workloads = matrix(participants, bundles)?;
    let vectors = workloads
        .iter()
        .map(MatchedBenchmarkWorkloadV1::digest)
        .collect::<Result<Vec<_>>>()?;
    let builder = matched_benchmark_builder(
        shape,
        &workloads,
        &format!("aps-latency-{participants}-{bundles}-{SEED}"),
    )?;
    let context = "atomic_private_settlement_latency";
    let startup = Instant::now();
    let started = sandbox::start_network_blocking_or_skip(builder, context)?;
    let (network, runtime) = sandbox::enforce_network_start_requirement(started, context)?
        .ok_or_else(|| eyre!("network was skipped"))?;
    let outcome = (|| -> Result<_> {
        let deadline = startup
            .checked_add(network.peer_startup_timeout())
            .ok_or_else(|| eyre!("startup deadline overflow"))?;
        verify_controller_readiness(&network, &runtime, Some(deadline))?;
        ensure!(network.all_peers().count() == shape.process_count());
        prepare_participant_assets(&network, shape)?;
        let activation = require_genesis_private_note_profile(&network.client())?;
        if private {
            private_batch(&network, &runtime, shape, &workloads, activation)
        } else {
            Ok((
                Vec::new(),
                transparent(&network, &runtime, shape, &workloads[0], activation)?,
            ))
        }
    })();
    runtime.block_on(network.shutdown());
    for peer in network.all_peers() {
        ensure!(
            runtime.block_on(peer.process_id()).is_none(),
            "validator still running"
        );
    }
    let (wallet_ms, elapsed) = outcome?;
    let result = norito::json!({
        "participants": (u64::try_from(participants)?),
        "validators": (u64::try_from(shape.process_count())?),
        "private": (private),
        "bundles": (u64::try_from(bundles)?),
        "economic_vectors": (vectors),
        "cadence_ms": (u64::try_from(REAL_PROCESS_BENCHMARK_BLOCK_CADENCE.as_millis())?),
        "wallet_ms": (wallet_ms),
        "all_peer_ns": (u64::try_from(elapsed.as_nanos())?),
    });
    eprintln!(
        "APS_EXPLORATORY_LATENCY {}",
        norito::json::to_string(&result)?
    );
    Ok(())
}

macro_rules! trial {
    ($name:ident, $n:literal, $count:literal, $private:literal) => {
        #[test]
        #[ignore = "standalone measurement on fresh validators with real production proofs and receipts"]
        fn $name() -> Result<()> {
            run($n, $count, $private)
        }
    };
}

trial!(transparent_three, 3, 1, false);
trial!(private_two, 2, 1, true);
trial!(private_three, 3, 1, true);
trial!(private_four, 4, 1, true);
trial!(private_eight, 8, 1, true);
trial!(concurrent_two, 3, 2, true);
trial!(concurrent_four, 3, 4, true);
trial!(concurrent_eight, 3, 8, true);
