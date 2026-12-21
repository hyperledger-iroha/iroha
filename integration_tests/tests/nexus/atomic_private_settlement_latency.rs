//! Exploratory single-host measurements on fresh validator processes.
//! These tests do not produce registered release sessions. The common clock ends
//! after every peer supplies a matching receipt and signed finality evidence.
//! Wallet completion is also recorded separately from the all-peer observation.
//! Only the single-wallet two- and three-party cases use matched genesis.
//! Scale cases use paid CBDC registrations and separate private pools.

use super::*;
use iroha::data_model::isi::settlement::{AtomicSettlementMovement, AtomicSettlementMovements};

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
        "registration balance outside the batch's possible carrier charges: {before} to {after} for {bundles} wallets"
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

/// Selected blocks from one validator's already authenticated history. This
/// value lives only between receipt convergence and the end of one batch.
pub(super) struct BatchHistory<T> {
    peer: PeerId,
    pid: u32,
    blocks: std::collections::BTreeMap<u64, T>,
}

pub(super) fn take_batch_block<T>(
    slot: &mut Option<BatchHistory<T>>,
    peer: PeerId,
    pid: u32,
    heights: &BTreeSet<u64>,
    at: u64,
    load: impl FnOnce() -> Result<Vec<(u64, T)>>,
) -> Result<T> {
    ensure!(heights.contains(&at), "unrequested batch height");
    let history = match slot {
        Some(history) => history,
        None => {
            let mut blocks = std::collections::BTreeMap::new();
            for (height, block) in load()? {
                if heights.contains(&height) {
                    ensure!(
                        blocks.insert(height, block).is_none(),
                        "duplicate certified height"
                    );
                }
            }
            ensure!(
                blocks.len() == heights.len(),
                "incomplete certified batch history"
            );
            slot.insert(BatchHistory {
                peer: peer.clone(),
                pid,
                blocks,
            })
        }
    };
    ensure!(
        history.peer == peer && history.pid == pid,
        "batch finality process changed"
    );
    history
        .blocks
        .remove(&at)
        .ok_or_else(|| eyre!("batch height already consumed"))
}

#[test]
fn batch_history_is_complete_bound_to_one_process_and_consumed_once() -> Result<()> {
    let peer = |seed| -> Result<_> {
        let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)?;
        Ok(PeerId::new(key.public_key().clone()))
    };
    let heights = BTreeSet::from([4, 6]);
    let mut slot = None;
    for invalid in [vec![(4, 40)], vec![(4, 40), (4, 41), (6, 60)]] {
        assert!(take_batch_block(&mut slot, peer(1)?, 31, &heights, 4, || Ok(invalid)).is_err());
        assert!(slot.is_none());
    }
    assert_eq!(
        take_batch_block(&mut slot, peer(1)?, 31, &heights, 4, || Ok(vec![
            (4, 40),
            (5, 50),
            (6, 60)
        ]))?,
        40
    );
    let no_reload = || panic!("reloaded a peer history");
    for (seed, pid, at) in [(1, 31, 4), (1, 31, 5), (2, 31, 6), (1, 32, 6)] {
        assert!(take_batch_block(&mut slot, peer(seed)?, pid, &heights, at, no_reload).is_err());
    }
    assert_eq!(
        take_batch_block(&mut slot, peer(1)?, 31, &heights, 6, no_reload)?,
        60
    );
    assert!(slot.unwrap().blocks.is_empty());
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
    // Do not start a wallet while other replicas are still applying funding.
    // This observes setup only. The timed call still obtains and authenticates
    // its own current context and is never retried.
    let ready = wait_for_converged_fault_state_snapshot(network, "latency-funded")?;
    ensure!(
        ready.validators.len() == shape.process_count()
            && ready.validators.iter().all(|peer| peer.height == height),
        "the funded ledger did not converge at the exact activation height"
    );
    // One common committed anchor after all disjoint funding transactions.
    let mut cases = Vec::new();
    let mut identities = std::collections::BTreeSet::new();
    // Use the existing validator order for ingress, independently of the
    // bundle or its signer. A single wallet still contacts the first peer.
    let mut endpoints = BTreeSet::new();
    for (index, (governed, data)) in inputs.into_iter().enumerate() {
        let peer = process_peer(network, index);
        ensure!(
            endpoints.insert(peer.torii_url()),
            "wallets share an endpoint"
        );
        let payer = peer.client();
        ensure!(
            payer.account_client().authority() == sponsor.account_client().authority(),
            "wallet ingress changed the fee sponsor"
        );
        validate_pool_activation_context(&governed, height, expiry)?;
        let manifest = proof_manifest(network.network_id(), height, expiry, &governed)?;
        ensure!(
            identities.insert(manifest.bundle_id),
            "repeated bundle identity"
        );
        let case = benchmark_one_call::Case::new(
            network,
            &payer,
            &governed,
            &data,
            &committees,
            &manifest,
        )?;
        cases.push((case, governed, payer));
    }
    let fees = sponsor_nexus_fee_balance(&sponsor)?;
    // Include dispatch and queueing. Each wallet owns its durable directory and
    // proving worker. The additional helpers and Rayon pool are process-wide.
    let started = Instant::now();
    let results = thread::scope(|scope| -> Result<Vec<_>> {
        let mut handles = Vec::new();
        let committees = &committees;
        for (case, legs, payer) in cases {
            handles.push(
                thread::Builder::new()
                    .stack_size(TEST_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        case.measure_member(network, &payer, &legs, committees, started)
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
    // Each validator authenticates one contiguous history from signed genesis.
    // The independent native proof, quorum, identity and signed transport checks
    // still run for every distinct finalization height on every process.
    let histories = (0..shape.process_count())
        .map(|_| std::sync::Mutex::new(None))
        .collect::<Vec<_>>();
    for &at in &heights {
        let (checked, _) = collect_signed_rs16_finality_using(
            network,
            runtime,
            at,
            FinalityObservationV1::LiveTransport(None),
            None,
            |index, peer, pid, client| {
                let mut history = histories[index]
                    .lock()
                    .map_err(|_| eyre!("batch history poisoned"))?;
                take_batch_block(&mut history, peer, pid, &heights, at, || {
                    Ok(authenticated_native_history(network, client)?
                        .into_iter()
                        .filter_map(|block| {
                            let height = block.committed().height();
                            heights.contains(&height).then_some((height, block))
                        })
                        .collect())
                })
            },
        )?;
        ensure!(checked.observations == u64::try_from(shape.process_count())?);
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

/// A different signed intent for the one-route control. The registered
/// economic vector is never rewritten or submitted as a fallback.
struct GlobalControl {
    sources: Vec<AssetId>,
    movements: AtomicSettlementMovements,
    digest: String,
}

impl GlobalControl {
    fn new(workload: &MatchedBenchmarkWorkloadV1) -> Result<Self> {
        workload.validate()?;
        ensure!(workload.payments.len() == 3);
        let sources = workload
            .payments
            .iter()
            .enumerate()
            .map(|(i, p)| AssetId::new(cbdc_asset_definition_id(i), p.source.account().clone()))
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        for movement in workload.movements()?.as_slice() {
            let ordinal = workload
                .payments
                .iter()
                .position(|p| p.source == movement.source)
                .ok_or_else(|| eyre!("unknown control source"))?;
            rows.push(AtomicSettlementMovement {
                source: sources[ordinal].clone(),
                recipient: movement.recipient.clone(),
                quantity: movement.quantity.clone(),
            });
        }
        rows.sort_by(|a, b| (&a.source, &a.recipient).cmp(&(&b.source, &b.recipient)));
        let movements = AtomicSettlementMovements::try_from(rows).map_err(|e| eyre!(e))?;
        let mut digest = Sha256::new();
        digest.update(b"iroha:aps-latency:single-route:v1\0");
        digest.update(norito::encode_canonical(&movements)?);
        Ok(Self {
            sources,
            movements,
            digest: hex::encode(digest.finalize()),
        })
    }

    fn fund(&self, mut commit: impl FnMut(InstructionBox) -> Result<()>) -> Result<()> {
        for source in &self.sources {
            let mut amount = Quantity::from(8_u64);
            for movement in self
                .movements
                .as_slice()
                .iter()
                .filter(|m| &m.source == source)
            {
                amount = amount.checked_add(&movement.quantity)?;
            }
            commit(payer_fee_transfer(source.account()))?;
            commit(Mint::asset_quantity(amount, source.clone()).into())?;
        }
        Ok(())
    }

    fn settlement(
        &self,
        network_id: iroha::data_model::NetworkId,
        expiry: u64,
    ) -> Result<SettleAtomic> {
        let id = iroha::data_model::isi::SettlementId::new(
            self.sources[0].account().clone(),
            format!("global_{}", self.digest).parse()?,
        );
        let settlement = SettleAtomic::new(
            network_id,
            id,
            self.movements.clone(),
            iroha_data_model::isi::AtomicSettlementEscrows::empty(),
            NonZeroU64::new(expiry).ok_or_else(|| eyre!("zero control expiry"))?,
            Metadata::default(),
        );
        settlement.validate().map_err(|e| eyre!(e))?;
        Ok(settlement)
    }
}

#[test]
fn single_route_control_separates_assets_and_preserves_owners_and_reimbursement() -> Result<()> {
    let workload = &matrix(3, 1)?[0];
    let control = GlobalControl::new(workload)?;
    assert_ne!(control.digest, workload.digest()?);
    assert_eq!(control.movements.as_slice().len(), 4);
    for row in workload.movements()?.as_slice() {
        let ordinal = workload
            .payments
            .iter()
            .position(|p| p.source == row.source)
            .unwrap();
        assert!(control.movements.as_slice().iter().any(|item| item.source
            == AssetId::new(
                cbdc_asset_definition_id(ordinal),
                row.source.account().clone()
            )
            && item.recipient == row.recipient
            && item.quantity == row.quantity));
    }
    let id =
        iroha::data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(hash(1)));
    let instruction = control.settlement(id, 42)?;
    assert_ne!(
        instruction.intent_hash()?,
        workload.settlement(id, 42)?.intent_hash()?
    );
    assert_eq!(transparent_control_permissions(&instruction)?.len(), 3);
    let mut setup = Vec::new();
    control.fund(|instruction| {
        setup.push(instruction);
        Ok(())
    })?;
    assert_eq!(setup.len(), 6);
    for (ordinal, source) in control.sources.iter().enumerate() {
        assert_eq!(setup[2 * ordinal], payer_fee_transfer(source.account()));
        let amount = workload.payments[ordinal].amount + 8 + if ordinal == 0 { 5 } else { 0 };
        let mint: InstructionBox = Mint::asset_quantity(amount, source.clone()).into();
        assert_eq!(setup[2 * ordinal + 1], mint);
    }
    assert!(control.settlement(id, 0).is_err());
    assert!(GlobalControl::new(&matrix(2, 1)?[0]).is_err());
    Ok(())
}

fn transparent(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
    workload: &MatchedBenchmarkWorkloadV1,
    activation: u64,
    global: Option<&GlobalControl>,
) -> Result<Duration> {
    let authority = network.client();
    let expiry = activation
        .checked_add(1000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let settlement = if let Some(control) = global {
        let intent = control.settlement(network.network_id(), expiry)?;
        grant_control_debits(network, workload, &intent, &control.sources)?;
        intent
    } else {
        let intent = workload.settlement(network.network_id(), expiry)?;
        grant_transparent_control_consents(network, workload, &intent)?;
        intent
    };
    wait_for_transparent_control_consents(network, &settlement)?;
    let initial = read_control_prestate(network, shape, &settlement.movements)?;
    let expected = control_balance_expectations(&settlement.movements, &initial)?;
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
        verify_signed_rs16_finality(network, runtime, carrier.height().get(), None)?.observations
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

enum Profile {
    Private,
    Transparent,
    SingleRoute,
}

fn run(participants: usize, bundles: usize, profile: Profile) -> Result<()> {
    let private = matches!(profile, Profile::Private);
    let workloads = matrix(participants, bundles)?;
    let basis = WorkloadBasis::select(&workloads, private)?;
    let global = matches!(profile, Profile::SingleRoute)
        .then(|| GlobalControl::new(&workloads[0]))
        .transpose()?;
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
        if let Some(control) = &global {
            control.fund(paid_setup(&network))?;
        } else if matches!(&basis, WorkloadBasis::Matched(_)) {
            matched_benchmark_workload::prepare_matched_assets(&network, &workloads)?;
        }
        let activation = require_genesis_private_note_profile(&network.client())?;
        if private {
            private_batch(&network, &runtime, shape, &workloads, &basis, activation)
        } else {
            Ok((
                Vec::new(),
                transparent(
                    &network,
                    &runtime,
                    shape,
                    &workloads[0],
                    activation,
                    global.as_ref(),
                )?,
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
    let (workload_basis, vectors, scale_cases) = match global {
        Some(control) => (
            "single_route_public_assets",
            Vec::new(),
            vec![control.digest],
        ),
        None => basis.report(),
    };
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
    ($name:ident, $n:literal, $count:literal, $profile:ident) => {
        #[test]
        #[ignore = "standalone measurement on fresh validators with real production proofs and receipts"]
        fn $name() -> Result<()> {
            run($n, $count, Profile::$profile)
        }
    };
}

trial!(transparent_three, 3, 1, Transparent);
trial!(private_two, 2, 1, Private);
trial!(private_three, 3, 1, Private);
trial!(private_four, 4, 1, Private);
trial!(private_eight, 8, 1, Private);
trial!(concurrent_two, 3, 2, Private);
trial!(concurrent_four, 3, 4, Private);
trial!(concurrent_eight, 3, 8, Private);
trial!(transparent_global_three, 3, 1, SingleRoute);
