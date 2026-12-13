//! Exploratory single-host measurements on fresh validator processes.
//! These tests do not produce registered release sessions. The common clock ends
//! after every peer supplies a matching receipt and signed finality evidence.
//! Wallet completion is also recorded separately from the all-peer observation.
//! Only the single-wallet two- and three-party cases use matched genesis.
//! Scale cases use paid CBDC registrations and separate private pools.

use super::*;

const SEED: u64 = 0x4243_4b32_3601;

fn matrix(participants: usize, count: usize) -> Result<Vec<MatchedBenchmarkWorkloadV1>> {
    ensure!(matches!(participants, 2 | 3 | 4 | 8));
    ensure!(count == 1 || (participants == 3 && matches!(count, 2 | 4 | 8)));
    (0..count)
        .map(|i| MatchedBenchmarkWorkloadV1::new(participants, SEED, u64::try_from(i)?, false))
        .collect()
}

/// The labels and digests must describe the same asset definitions the wallet uses.
enum WorkloadBasis {
    Matched(Vec<String>),
    RegisteredCbdc(Vec<[u8; 32]>),
}

impl WorkloadBasis {
    fn select(workloads: &[MatchedBenchmarkWorkloadV1], private: bool) -> Result<Self> {
        let count = workloads.len();
        let participants = workloads
            .first()
            .ok_or_else(|| eyre!("empty batch"))?
            .payments
            .len();
        ensure!(workloads.iter().all(|w| w.payments.len() == participants));
        ensure!(
            private || (participants == 3 && count == 1),
            "transparent control needs the matched three-party case"
        );
        if count == 1 && matches!(participants, 2 | 3) {
            return Ok(Self::Matched(vec![workloads[0].digest()?]));
        }
        let cases = workloads
            .iter()
            .enumerate()
            .map(|(index, work)| registered_case_digest(work, count, index))
            .collect::<Result<_>>()?;
        Ok(Self::RegisteredCbdc(cases))
    }

    fn report(&self) -> (&'static str, Vec<String>, Vec<String>) {
        match self {
            Self::Matched(vectors) => ("matched_economic_vector", vectors.clone(), Vec::new()),
            Self::RegisteredCbdc(ids) => (
                "registered_cbdc_private_pools",
                Vec::new(),
                ids.iter().map(hex::encode).collect(),
            ),
        }
    }
}

/// Hash the ordered business terms and case coordinates. The native pool
/// mapping uses the paid CBDC on each route.
/// Random auditor encryption keys, salts and network identities stay outside
/// this deterministic workload identifier.
fn registered_case_digest(
    work: &MatchedBenchmarkWorkloadV1,
    count: usize,
    index: usize,
) -> Result<[u8; 32]> {
    work.validate()?;
    ensure!(index < count);
    let mut digest = Sha256::new();
    digest.update(b"iroha:aps-latency:registered-cbdc:v1\0");
    digest.update(SEED.to_le_bytes());
    for value in [work.payments.len(), count, index] {
        digest.update(u64::try_from(value)?.to_le_bytes());
    }
    digest.update(norito::encode_canonical(&ALICE_ID.clone())?);
    for (ordinal, payment) in work.payments.iter().enumerate() {
        let asset = cbdc_asset_definition_id(ordinal);
        let reimbursement = if ordinal == 0 { 5_u64 } else { 0 };
        digest.update(norito::encode_canonical(&asset)?);
        digest.update(norito::encode_canonical(payment.source.account())?);
        digest.update(norito::encode_canonical(&payment.recipient)?);
        digest.update(payment.amount.to_le_bytes());
        digest.update(reimbursement.to_le_bytes());
    }
    Ok(digest.finalize().into())
}

fn registered_inputs(
    workload: &MatchedBenchmarkWorkloadV1,
    case: &[u8; 32],
    routes: &[PrivateSettlementRouteV1],
    activation: u64,
    expiry: u64,
) -> Result<(Vec<GovernedLeg>, Vec<PrivateSettlementLegPrivateData>)> {
    let mut data = workload.private_data()?;
    ensure!(
        routes.len() == data.len(),
        "incomplete scale workload routes"
    );
    let mut pools = Vec::with_capacity(data.len());
    for (ordinal, route) in routes.iter().enumerate() {
        let lane = u32::try_from(ordinal + 1)?;
        ensure!(
            route.lane_id == LaneId::new(lane)
                && route.dataspace_id == DataSpaceId::new(u64::from(lane)),
            "scale workload route differs"
        );
        let mut digest = Sha256::new();
        digest.update(b"iroha:aps-latency:pool:v1\0");
        digest.update(case);
        digest.update(lane.to_le_bytes());
        pools.push(PrivacyPoolIdV1::new(digest.finalize().into()));
    }
    let mut governed = governed_legs_for_pools(routes, activation, expiry, None, Some(&pools))?;
    for (ordinal, leg) in governed.iter_mut().enumerate() {
        // Bind a separate revision-one policy to each funded pool before
        // deriving any input commitment or capsule.
        let mut policy = leg.policy.body.clone();
        policy.policy_id = Hash::new(&norito::encode_canonical(&pools[ordinal])?);
        leg.policy = PrivateSettlementAuditPolicyV1::new(policy)?;
        leg.governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            leg.route,
            pools[ordinal],
            cbdc_asset_definition_id(ordinal),
            leg.governance.body.asset_binding_salt,
            &leg.policy,
            leg.governance.body.lifecycle,
        )?;
        data[ordinal].memo = format!("scale:{}:{ordinal}", hex::encode(case)).into_bytes();
    }
    Ok((governed, data))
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

#[test]
fn only_matched_controls_report_economic_vectors() -> Result<()> {
    for (n, private) in [(2, true), (3, true), (3, false)] {
        let work = matrix(n, 1)?;
        let (basis, vectors, cases) = WorkloadBasis::select(&work, private)?.report();
        assert_eq!(basis, "matched_economic_vector");
        assert_eq!(vectors, [work[0].digest()?]);
        assert!(cases.is_empty());
    }
    let mut unique = BTreeSet::new();
    for (n, count) in [(4, 1), (8, 1), (3, 2), (3, 4), (3, 8)] {
        let work = matrix(n, count)?;
        assert!(WorkloadBasis::select(&work, false).is_err());
        let (basis, vectors, cases) = WorkloadBasis::select(&work, true)?.report();
        assert_eq!(basis, "registered_cbdc_private_pools");
        assert!(vectors.is_empty());
        assert_eq!(cases.len(), count);
        for (index, case) in cases.iter().enumerate() {
            assert_eq!(
                case,
                &hex::encode(registered_case_digest(&work[index], count, index)?)
            );
            assert_ne!(case, &work[index].digest()?);
            assert!(unique.insert(case.clone()));
        }
    }
    assert!(WorkloadBasis::select(&matrix(2, 1)?, false).is_err());
    Ok(())
}

#[test]
fn eight_party_scale_genesis_fits_the_signed_bootstrap_budget() -> Result<()> {
    let shape = TopologyShape::new(8);
    let mut entries = Vec::new();
    for index in 0..shape.process_count() {
        let key = KeyPair::try_from_seed(vec![u8::try_from(index + 1)?; 32], Algorithm::BlsNormal)?;
        let pop = iroha_crypto::bls_normal_pop_prove(key.private_key())?;
        entries.push(GenesisTopologyEntry::new(
            PeerId::new(key.public_key().clone()),
            pop,
        ));
    }
    let peers = entries.iter().map(|e| e.peer.clone()).collect::<Vec<_>>();
    let batches = genesis_post_topology(
        shape,
        &peers,
        &entries[shape.global_validator_count()..],
        REAL_PROCESS_BENCHMARK_BLOCK_CADENCE,
    );
    // The five mandatory network entries precede the custom topology suffix.
    assert!(5 + batches.len() <= FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS as usize);
    let intrinsic = FastpqSourcePolicyV1::bootstrap().intrinsic;
    let capacity = usize::try_from(intrinsic.max_transcripts.min(intrinsic.max_deltas))?;
    let mut total = 0;
    for batch in batches {
        let monetary = batch
            .iter()
            .filter(|i| {
                i.as_any().is::<RegisterPublicLaneValidator>()
                    || i.as_any().is::<iroha::data_model::isi::MintBox>()
            })
            .count();
        assert!((1..=capacity).contains(&monetary));
        total += monetary;
    }
    assert_eq!(
        total, 73,
        "one sponsor mint and funding and stake for all 36 validators"
    );
    Ok(())
}

#[test]
fn scale_wallets_share_registered_assets_but_never_pools_or_inputs() -> Result<()> {
    let network_id = iroha::data_model::NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)),
    );
    let mut pools = BTreeSet::new();
    let mut policies = BTreeSet::new();
    let mut commitments = BTreeSet::new();
    let mut bundles = BTreeSet::new();
    for (n, count) in [(4, 1), (8, 1), (3, 8)] {
        let routes = measurement_routes_v1(n)?;
        let mut wallets = BTreeSet::new();
        let work = matrix(n, count)?;
        for (index, workload) in work.iter().enumerate() {
            let id = registered_case_digest(workload, count, index)?;
            let (legs, data) = registered_inputs(workload, &id, &routes, 9, 1009)?;
            assert_eq!(
                governed_pool_activation_instructions(network_id, &legs, &data)?.len(),
                n
            );
            let anchor = 9 + u64::try_from(count * n)?;
            validate_pool_activation_context(&legs, anchor, 1009)?;
            let manifest = proof_manifest(network_id, anchor, 1009, &legs)?;
            assert!(bundles.insert(manifest.bundle_id));
            for (ordinal, (leg, payment)) in legs.iter().zip(&data).enumerate() {
                let body = &leg.governance.body;
                assert_eq!(body.asset_definition_id, cbdc_asset_definition_id(ordinal));
                assert_ne!(
                    &body.asset_definition_id,
                    workload.payments[ordinal].source.definition()
                );
                assert_eq!(body.audit_policy_digest, leg.policy.policy_digest);
                assert!(pools.insert(body.pool_id));
                assert!(policies.insert(leg.policy.body.policy_id));
                assert!(wallets.insert(payment.payer.public_key().clone()));
                assert!(wallets.insert(payment.recipient.public_key().clone()));
                let funding =
                    private_settlement_funding(network_id, &leg.governance, ordinal, payment)?;
                for input in funding.input_commitments {
                    assert!(commitments.insert(input));
                }
            }
            if index == 0 {
                let (again, _) = registered_inputs(workload, &id, &routes, 9, 1009)?;
                for (leg, repeated) in legs.iter().zip(&again) {
                    assert_eq!(
                        leg.governance.body.pool_id,
                        repeated.governance.body.pool_id
                    );
                    assert_eq!(leg.policy.body.policy_id, repeated.policy.body.policy_id);
                }
                let mut swapped = routes.clone();
                swapped.swap(0, 1);
                assert!(registered_inputs(workload, &id, &swapped, 9, 1009).is_err());
            }
        }
    }
    assert_eq!(commitments.len(), 2 * pools.len());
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
    basis: &WorkloadBasis,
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
    let mut pools = BTreeSet::new();
    let mut policies = BTreeSet::new();
    for (index, workload) in workloads.iter().enumerate() {
        let (governed, data) = match basis {
            WorkloadBasis::Matched(_) => (
                workload.governance(&routes, activation, expiry)?,
                workload.private_data()?,
            ),
            WorkloadBasis::RegisteredCbdc(ids) => {
                registered_inputs(workload, &ids[index], &routes, activation, expiry)?
            }
        };
        for leg in &governed {
            ensure!(pools.insert(leg.governance.body.pool_id), "duplicate pool");
            ensure!(
                policies.insert(leg.policy.body.policy_id),
                "duplicate audit policy"
            );
        }
        inputs.push((governed, data));
    }
    for (governed, data) in &inputs {
        height = activate_governed_private_pools(
            &sponsor,
            network.network_id(),
            governed,
            data,
            expiry,
        )?;
    }
    // One common committed anchor after all disjoint funding transactions.
    let mut cases = Vec::new();
    let mut identities = std::collections::BTreeSet::new();
    for (governed, data) in inputs {
        validate_pool_activation_context(&governed, height, expiry)?;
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

// Direct registration of the matched assets requires a public home data space.
// Use the same visibility for both controls. Keep the mixed profile for scaling.
fn topology(participants: usize, basis: &WorkloadBasis) -> TopologyShape {
    TopologyShape {
        public_only: matches!(basis, WorkloadBasis::Matched(_)),
        ..TopologyShape::new(participants)
    }
}

#[test]
fn matched_visibility_differs_from_mixed_scale_topology() -> Result<()> {
    for private in [false, true] {
        let work = matrix(3, 1)?;
        let basis = WorkloadBasis::select(&work, private)?;
        assert_eq!(
            topology(3, &basis).p2p_process_counts_by_visibility(),
            (16, 0)
        );
    }
    let work = matrix(3, 2)?;
    let basis = WorkloadBasis::select(&work, true)?;
    assert_eq!(topology(3, &basis), TopologyShape::new(3));
    Ok(())
}

fn run(participants: usize, bundles: usize, private: bool) -> Result<()> {
    let workloads = matrix(participants, bundles)?;
    let basis = WorkloadBasis::select(&workloads, private)?;
    let shape = topology(participants, &basis);
    shape.validate()?;
    let seed = format!("aps-latency-{participants}-{bundles}-{SEED}");
    let builder = match &basis {
        WorkloadBasis::Matched(_) => matched_benchmark_builder(shape, &workloads, &seed)?,
        WorkloadBasis::RegisteredCbdc(_) => {
            localnet_builder_with_cadence(shape, REAL_PROCESS_BENCHMARK_BLOCK_CADENCE)
                .with_base_seed(seed)
                .with_private_settlement_route_control()
        }
    };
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
        if matches!(&basis, WorkloadBasis::Matched(_)) {
            matched_benchmark_workload::prepare_matched_assets(&network, &workloads)?;
        }
        let activation = require_genesis_private_note_profile(&network.client())?;
        if private {
            private_batch(&network, &runtime, shape, &workloads, &basis, activation)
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
    let (workload_basis, vectors, scale_cases) = basis.report();
    let result = norito::json!({
        "participants": (u64::try_from(participants)?),
        "validators": (u64::try_from(shape.process_count())?),
        "private": (private),
        "bundles": (u64::try_from(bundles)?),
        "workload_basis": (workload_basis),
        "public_only": (shape.public_only),
        "economic_vectors": (vectors),
        "scale_case_sha256": (scale_cases),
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
