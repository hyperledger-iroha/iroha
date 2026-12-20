//! Eight concurrent two-leg swaps on one ledger. Each uses a separate book,
//! note pools, two real APZ1 payment proofs and one linked APX1 price proof.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

use super::{
    fixtures::{BATCH_SIZE, Case},
    *,
};
use iroha_data_model::nexus::PricedSettlementReceiptV1;

/// Join every worker even after a refusal. A partial batch has no success clock.
fn wave<J: Send, R: Send>(jobs: Vec<J>, work: impl Fn(J) -> Result<R> + Sync) -> Result<Vec<R>> {
    ensure!(jobs.len() == BATCH_SIZE, "incomplete DLMM batch");
    peer_observation::collect_finality_observations(jobs, TEST_STACK_BYTES, work)
        .into_iter()
        .enumerate()
        .map(|(index, result)| result.wrap_err_with(|| format!("DLMM exchange {index}")))
        .collect()
}

/// One transport batch, eight independently signed transactions. A partial
/// acknowledgement or an ambiguous response fails the run without resubmission.
/// Keep each state-resolved height and bind it to the later certified history.
pub(super) fn apply_wave(
    sponsor: &Client,
    observers: &[Client],
    instructions: impl Iterator<Item = InstructionBox>,
) -> Result<Vec<(SignedTransaction, u64)>> {
    use iroha::client::{PreparedTransactionPayload, TransactionWaitOptions};
    ensure!(observers.len() == BATCH_SIZE);
    let account = sponsor.account_client();
    let mut signed = Vec::with_capacity(BATCH_SIZE);
    for instruction in instructions {
        let draft = iroha::client::AccountTransactionDraft::new(
            [instruction],
            bounded_nexus_fee(),
            Metadata::default(),
        );
        signed.push(account.sign_transaction(account.prepare_transaction(draft)?)?);
    }
    ensure!(signed.len() == BATCH_SIZE);
    let payloads = signed
        .iter()
        .map(PreparedTransactionPayload::from_transaction)
        .collect::<Vec<_>>();
    let hashes = payloads
        .iter()
        .map(PreparedTransactionPayload::hash)
        .collect::<Vec<_>>();
    ensure!(hashes.iter().collect::<BTreeSet<_>>().len() == BATCH_SIZE);
    let admitted = sponsor.submit_prepared_transaction_payload_batch(&payloads)?;
    ensure!(
        admitted == hashes,
        "batch acknowledgement changed transaction identities"
    );
    wave(
        signed.into_iter().zip(observers).collect(),
        |(tx, client)| {
            let status = client.wait_for_transaction_applied_local(
                tx.hash(),
                TransactionWaitOptions {
                    timeout: FINALITY_TIMEOUT,
                    poll_interval: POLL_INTERVAL,
                },
            )?;
            let height = status
                .block_height
                .filter(|height| *height > 1)
                .ok_or_else(|| eyre!("missing Applied block height"))?;
            Ok((tx, height))
        },
    )
}

/// Fingerprint the actual proof wires, independently of the order identifiers.
/// The signed protocol still verifies each statement and its associated proof.
fn require_distinct_proofs(triples: impl Iterator<Item = [Hash; 3]>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for proof in triples.flatten() {
        ensure!(seen.insert(proof), "reused proof in DLMM batch");
    }
    ensure!(seen.len() == 3 * BATCH_SIZE, "incomplete proof set");
    Ok(())
}

struct Prepared {
    proofs: [Hash; 3],
    revisions: [Hash; 2],
    registration: RegisterPrivateSwapPoolV1,
    pool_tx: SignedTransaction,
    pool_height: u64,
    barrier: PricedPrepareBarrierV1,
    successor: SwapPoolHeadV1,
    dispatched: Duration,
    started: Duration,
    proved: Duration,
    approved: Duration,
    prepared: Duration,
}

fn certify(
    case: Case,
    sponsor: &Client,
    committees: &[CommitteeEndpoints],
    start: Instant,
    slot: &Mutex<()>,
) -> Result<Prepared> {
    let dispatched = start.elapsed();
    let Case {
        legs,
        market,
        pool_tx,
        pool_height,
        terms,
        intent,
    } = case;
    let registration = market.registration.clone();
    let payments = market.payments.clone();
    let authority = [
        committees[0].authority.digest()?,
        committees[1].authority.digest()?,
    ];
    // The shared clock includes queueing. Release the proving slot before
    // any committee I/O so the next order can progress during certification.
    let (started, evidence, proved) = {
        let _permit = slot.lock().map_err(|_| eyre!("prover worker panicked"))?;
        let started = start.elapsed();
        let evidence = prove_exchange(&terms, &intent, &legs, authority, market)?;
        (started, evidence, start.elapsed())
    };
    ensure!(evidence.pending.root() == evidence.successor.root.into_bytes());
    let requests = prepare_requests(
        sponsor,
        committees,
        &legs,
        &payments,
        &intent,
        &registration.config,
        &evidence,
    )?;
    let approved = start.elapsed();
    let barrier = certify_requests(sponsor, committees, &requests, &evidence.local)?;
    Ok(Prepared {
        proofs: [
            Hash::new(&evidence.local[0].apz_proof),
            Hash::new(&evidence.local[1].apz_proof),
            Hash::new(&evidence.shared.apx_proof),
        ],
        revisions: [
            legs[0].governance.governance_digest,
            legs[1].governance.governance_digest,
        ],
        registration,
        pool_tx,
        pool_height,
        barrier,
        successor: evidence.successor,
        dispatched,
        started,
        proved,
        approved,
        prepared: start.elapsed(),
    })
}

fn stage(
    network: &Network,
    sponsor: &Client,
    before: &FaultStateObservationV1,
    swaps: &[Prepared],
    recorded: usize,
) -> Result<Vec<PricedBundleStateV1>> {
    ensure!(recorded <= 2);
    let completed = if recorded == 2 { BATCH_SIZE } else { 0 };
    let ledger = converged_ledger(network, sponsor, BATCH_SIZE - completed)?;
    check_note_transition(before, &ledger, u64::try_from(completed)?)?;
    wave(swaps.iter().collect(), |swap| {
        let head = if recorded == 2 {
            swap.successor
        } else {
            swap.registration.initial_head()
        };
        observe_book(
            network,
            sponsor,
            &swap.registration,
            head,
            Some((&swap.barrier, recorded)),
            ledger.height,
            false,
        )?
        .ok_or_else(|| eyre!("missing priced bundle"))
    })
}

/// Check all 32 exact signed carriers once on every independently authenticated
/// history, including the index of each phase when several share a block.
fn authenticate(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    swaps: &[Prepared],
    receipts: &[PricedSettlementReceiptV1],
    transactions: &[Vec<(SignedTransaction, u64)>],
    start: Instant,
) -> Result<BTreeMap<u64, (SignedRs16FinalityAnchorV1, Duration)>> {
    ensure!(transactions.len() == 3 && transactions.iter().all(|row| row.len() == BATCH_SIZE));
    ensure!(receipts.len() == BATCH_SIZE && swaps.len() == BATCH_SIZE);
    let mut expected = BTreeMap::new();
    let mut heights = BTreeSet::new();
    for (i, (swap, receipt)) in swaps.iter().zip(receipts).enumerate() {
        let positions = [
            receipt.registered_at,
            receipt.commits[0].recorded_at,
            receipt.commits[1].recorded_at,
        ];
        ensure!(
            positions[0].height > swap.pool_height
                && positions.windows(2).all(|p| p[0].height < p[1].height)
                && receipt.finalized_at == positions[2]
        );
        heights.insert(receipt.finalized_at.height);
        let tx = &swap.pool_tx;
        ensure!(
            expected
                .insert(tx.hash_as_entrypoint(), (tx, swap.pool_height, None))
                .is_none()
        );
        for (position, row) in positions.iter().zip(transactions) {
            let (tx, applied) = &row[i];
            ensure!(
                *applied == position.height,
                "local status differs from receipt"
            );
            ensure!(
                expected
                    .insert(
                        tx.hash_as_entrypoint(),
                        (tx, position.height, Some(position.transaction_index))
                    )
                    .is_none()
            );
        }
    }
    let histories = network
        .all_peers()
        .map(|_| std::sync::Mutex::new(None))
        .collect::<Vec<_>>();
    let mut checks = BTreeMap::new();
    for &at in &heights {
        let (checked, _) = collect_signed_rs16_finality_using(
            network,
            runtime,
            at,
            FinalityObservationV1::LiveTransport(None),
            None,
            |index, peer, pid, client| {
                let mut slot = histories[index]
                    .lock()
                    .map_err(|_| eyre!("history lock poisoned"))?;
                super::super::latency::take_batch_block(&mut slot, peer, pid, &heights, at, || {
                    let history = authenticated_native_history(network, client)?;
                    let mut seen = BTreeSet::new();
                    for certified in &history {
                        let block = certified.committed().block();
                        for (j, input) in block.network_entrypoints().enumerate() {
                            let hash = input.hash();
                            let Some(&(tx, height, ordinal)) = expected.get(&hash) else {
                                continue;
                            };
                            ensure!(
                                seen.insert(hash)
                                    && block.header().height().get() == height
                                    && ordinal.is_none_or(|n| usize::try_from(n) == Ok(j))
                                    && matches!(input, TransactionEntrypoint::External(signed) if signed == tx),
                                "duplicate, moved or substituted priced carrier"
                            );
                        }
                    }
                    ensure!(
                        seen.len() == expected.len(),
                        "incomplete signed carrier history"
                    );
                    Ok(history
                        .into_iter()
                        .filter_map(|block| {
                            let h = block.committed().height();
                            heights.contains(&h).then_some((h, block))
                        })
                        .collect())
                })
            },
        )?;
        ensure!(checked.observations == 12);
        checks.insert(at, (checked.anchor, start.elapsed()));
    }
    Ok(checks)
}

/// Half-open proving intervals must fit the assigned slots. The unconstrained
/// run also requires eight actual overlapping proof constructions.
fn check_schedule<const WIDTH: usize>(times: &[(Duration, Duration, Duration)]) -> Result<()> {
    ensure!(WIDTH > 0 && WIDTH <= BATCH_SIZE && times.len() == BATCH_SIZE);
    for (i, &(dispatch, begin, end)) in times.iter().enumerate() {
        ensure!(dispatch <= begin && begin < end, "invalid proof clock");
        for &(_, other_begin, other_end) in times.iter().skip(i + WIDTH).step_by(WIDTH) {
            ensure!(
                end <= other_begin || other_end <= begin,
                "concurrent work in one slot"
            );
        }
    }
    let first_end = times.iter().map(|t| t.2).min();
    ensure!(
        times.iter().map(|t| t.0).max() < first_end,
        "the eight requests did not overlap"
    );
    let peak = times
        .iter()
        .map(|&(_, instant, _)| {
            times
                .iter()
                .filter(|&&(_, begin, end)| begin <= instant && instant < end)
                .count()
        })
        .max();
    ensure!(
        peak == Some(WIDTH),
        "requested proof concurrency was not observed"
    );
    Ok(())
}

fn execute<const WIDTH: usize>(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
) -> Result<()> {
    ensure!(network.all_peers().count() == 12 && shape.process_count() == 12);
    prepare_participant_assets(network, shape)?;
    let sponsor = network
        .validators()
        .first()
        .ok_or_else(|| eyre!("no global validator"))?
        .client();
    let routes = routes_from_network(network, shape)?;
    let committees = committees_from_network(network, shape, &routes)?;
    ensure!(committees.len() == 2);
    // Distribute local status observations over eight distinct peers.
    let mut endpoints = BTreeSet::new();
    let mut observers = Vec::with_capacity(BATCH_SIZE);
    for i in 0..BATCH_SIZE {
        let peer = process_peer(network, i);
        let client = peer.client();
        ensure!(
            endpoints.insert(peer.torii_url())
                && client.account_client().authority() == sponsor.account_client().authority()
        );
        observers.push(client);
    }
    let cases =
        fixtures::funded(network, &sponsor, &routes, &observers).wrap_err("fund eight swaps")?;
    let before = converged_ledger(network, &sponsor, 0)?;
    wave(cases.iter().collect(), |case| {
        ensure!(case.intent.material.authority_context_height == before.height);
        let pool = &case.market.registration;
        observe_book(
            network,
            &sponsor,
            pool,
            pool.initial_head(),
            None,
            before.height,
            true,
        )?;
        Ok(())
    })?;
    let opening = sponsor_nexus_fee_balance(&sponsor)?;
    // Keep sealed evidence on its own worker. All eight Prepare operations
    // use the same committed cut, before the first registration advances it.
    let slots = [const { Mutex::new(()) }; WIDTH];
    #[cfg(target_os = "macos")]
    let initial = component_process_usage_v1()?;
    let start = Instant::now();
    let swaps = wave(cases.into_iter().enumerate().collect(), |(index, case)| {
        certify(case, &sponsor, &committees, start, &slots[index % WIDTH])
    })
    .wrap_err("prove and prepare eight swaps")?;
    require_distinct_proofs(swaps.iter().map(|swap| swap.proofs))?;
    let prepared = start.elapsed();
    #[cfg(target_os = "macos")]
    let at_prepare = component_process_usage_v1()?;
    check_schedule::<WIDTH>(
        &swaps
            .iter()
            .map(|s| (s.dispatched, s.started, s.proved))
            .collect::<Vec<_>>(),
    )?;
    eprintln!("DLMM batch prepared in {prepared:?}");
    let registrations = apply_wave(
        &sponsor,
        &observers,
        swaps
            .iter()
            .map(|swap| RegisterPricedSettlementPrepareV1::new(swap.barrier.clone()).into()),
    )
    .wrap_err("register eight Prepare barriers")?;
    let registered_rows =
        stage(network, &sponsor, &before, &swaps, 0).wrap_err("check all registrations")?;
    let registered = start.elapsed();
    let votes = wave(swaps.iter().collect(), |swap| {
        commit_votes(&sponsor, &committees, &swap.barrier)
    })
    .wrap_err("collect eight pairs of Commit certificates")?;
    let voted = start.elapsed();
    let record = |leg: usize| {
        apply_wave(
            &sponsor,
            &observers,
            votes
                .iter()
                .map(|pair| RecordPricedSettlementCommitV1::new(pair[leg].clone()).into()),
        )
    };
    let first = record(0).wrap_err("record first Commit wave")?;
    let partial =
        stage(network, &sponsor, &before, &swaps, 1).wrap_err("check first Commit wave")?;
    let locked = start.elapsed();
    let last = record(1).wrap_err("record final Commit wave")?;
    let terminal =
        stage(network, &sponsor, &before, &swaps, 2).wrap_err("check final Commit wave")?;
    let mut receipts = Vec::with_capacity(BATCH_SIZE);
    let mut identities = BTreeSet::new();
    for (i, row) in terminal.into_iter().enumerate() {
        let (
            PricedBundleStateV1::Registered(initial),
            PricedBundleStateV1::Registered(held),
            PricedBundleStateV1::Completed(receipt),
        ) = (&registered_rows[i], &partial[i], row)
        else {
            return Err(eyre!("unexpected settlement lifecycle"));
        };
        ensure!(
            initial.registered_at == held.registered_at
                && held.registered_at == receipt.registered_at
                && held.recorded[0].as_ref() == Some(&receipt.commits[0])
                && initial.note_policy_revisions == swaps[i].revisions
                && initial.note_policy_revisions == held.note_policy_revisions
                && held.note_policy_revisions == receipt.note_policy_revisions
                && receipt
                    .commits
                    .iter()
                    .zip(&votes[i])
                    .all(|(v, c)| &v.certificate == c)
                && identities.insert(receipt.digest()?),
            "inconsistent receipt chain"
        );
        receipts.push(receipt);
    }
    ensure_exact_private_settlement_carrier_fees(
        &opening,
        &sponsor_nexus_fee_balance(&sponsor)?,
        u32::try_from(3 * BATCH_SIZE)?,
        "eight priced swaps",
    )?;
    let observed = start.elapsed();
    let checks = authenticate(
        network,
        runtime,
        &swaps,
        &receipts,
        &[registrations, first, last],
        start,
    )?;
    let verified = start.elapsed();
    #[cfg(target_os = "macos")]
    let finished = component_process_usage_v1()?;
    for (i, (swap, receipt)) in swaps.iter().zip(&receipts).enumerate() {
        let (anchor, checked) = checks
            .get(&receipt.finalized_at.height)
            .ok_or_else(|| eyre!("unchecked receipt"))?;
        let intent = &swap.barrier.manifest.intent;
        eprintln!(
            "BCK26_DLMM_MEMBER_V1 index={i} direction={:?} book={} bundle={} receipt={} pool_height={} registered_height={} first_height={} final_height={} block={} dispatched_us={} proved_us={} prepared_us={} verified_us={}",
            intent.swap.direction,
            hex::encode(intent.swap.pool_id.as_bytes()),
            intent.bundle_id.as_hash(),
            receipt.digest()?,
            swap.pool_height,
            receipt.registered_at.height,
            receipt.commits[0].recorded_at.height,
            receipt.finalized_at.height,
            anchor.block_hash,
            swap.dispatched.as_micros(),
            swap.proved.as_micros(),
            swap.prepared.as_micros(),
            checked.as_micros()
        );
    }
    for (i, swap) in swaps.iter().enumerate() {
        ensure!(swap.proved < swap.approved && swap.approved < swap.prepared);
        eprintln!(
            "BCK26_DLMM_WORK_V1 index={i} slots={WIDTH} entered_us={} approved_us={} apz0_hash={} apz1_hash={} apx_hash={}",
            swap.started.as_micros(),
            swap.approved.as_micros(),
            swap.proofs[0],
            swap.proofs[1],
            swap.proofs[2]
        );
    }
    // RUSAGE_SELF covers all driver threads, excluding validator processes.
    // The RSS high-water marks include setup, so report the initial reading.
    #[cfg(target_os = "macos")]
    eprintln!(
        "BCK26_DLMM_DRIVER_V1 cpu_start_ns={} cpu_prepared_ns={} cpu_end_ns={} rss_start_bytes={} rss_prepared_bytes={} rss_end_bytes={}",
        initial.cpu_ns()?,
        at_prepare.cpu_ns()?,
        finished.cpu_ns()?,
        initial.max_rss_bytes,
        at_prepare.max_rss_bytes,
        finished.max_rss_bytes
    );
    eprintln!(
        "BCK26_DLMM_BATCH_V1 swaps={BATCH_SIZE} peers=12 visits=4 apz=16 apx=8 carriers=32 fees=24 locks={} roots=16 nullifiers=32 outputs=48 prepared_us={} registered_us={} voted_us={} locked_us={} observed_us={} verified_us={}",
        BATCH_SIZE * PRICED_SETTLEMENT_RESOURCE_LOCKS_V1,
        prepared.as_micros(),
        registered.as_micros(),
        voted.as_micros(),
        locked.as_micros(),
        observed.as_micros(),
        verified.as_micros()
    );
    Ok(())
}

#[test]
fn batch_joins_every_exchange_and_rejects_missing_or_failed_work() -> Result<()> {
    let jobs = || (0..BATCH_SIZE).collect::<Vec<_>>();
    use std::sync::atomic::{AtomicUsize, Ordering};
    let started = AtomicUsize::new(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    let result = wave(jobs(), |i| {
        started.fetch_add(1, Ordering::Relaxed);
        while started.load(Ordering::Relaxed) != BATCH_SIZE {
            ensure!(Instant::now() < deadline, "batch workers did not overlap");
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(i)
    })?;
    ensure!(result == jobs());
    ensure!(wave(vec![0], Ok).is_err());
    let done = AtomicUsize::new(0);
    let failed = wave(jobs(), |i| {
        done.fetch_add(1, Ordering::Relaxed);
        ensure!(i != 3);
        Ok(())
    });
    ensure!(failed.is_err() && done.into_inner() == BATCH_SIZE);
    Ok(())
}

#[test]
fn eight_swaps_require_distinct_payment_and_price_proofs() -> Result<()> {
    let mut wires = (0..BATCH_SIZE)
        .map(|i| [0, 1, 2].map(|leg| Hash::new((3 * i + leg).to_be_bytes())))
        .collect::<Vec<_>>();
    require_distinct_proofs(wires.iter().copied())?;
    ensure!(require_distinct_proofs(wires.iter().copied().skip(1)).is_err());
    let mut cross_role = wires.clone();
    cross_role[BATCH_SIZE - 1][2] = cross_role[0][0];
    ensure!(require_distinct_proofs(cross_role.into_iter()).is_err());
    wires[BATCH_SIZE - 1][2] = wires[0][2];
    ensure!(require_distinct_proofs(wires.into_iter()).is_err());
    Ok(())
}

#[test]
fn eight_swaps_require_the_whole_payment_transition() -> Result<()> {
    let before = fault_observation_fixture(0, 'a', 0);
    let mut after = fault_observation_fixture(0, 'b', 16);
    for (field, count) in [
        ("roots", 16),
        ("nullifiers", 32),
        ("commitments", 48),
        ("encrypted_outputs", 48),
        ("receipts", 0),
        ("replay_markers", 0),
    ] {
        set_smoke_registration_count(&mut after, field, count);
    }
    check_note_transition(&before, &after, 8)?;
    ensure!(check_note_transition(&before, &after, 7).is_err());
    set_smoke_registration_count(&mut after, "nullifiers", 31);
    ensure!(check_note_transition(&before, &after, 8).is_err());
    Ok(())
}

#[test]
#[ignore = "eight simultaneous swaps, 24 real STARKs and 12 validator processes"]
fn priced_dlmm_concurrent_eight() -> Result<()> {
    priced_batch::<BATCH_SIZE>()
}

#[test]
#[ignore = "eight dispatched swaps sharing two proving slots and twelve validators"]
fn priced_dlmm_pipelined_eight() -> Result<()> {
    priced_batch::<2>()
}

#[test]
fn proving_slots_require_actual_overlap_without_overbooking() -> Result<()> {
    let tick = Duration::from_micros;
    let mut intervals = (0..8)
        .map(|i| (tick(0), tick(i / 2), tick(i / 2 + 1)))
        .collect::<Vec<_>>();
    check_schedule::<2>(&intervals)?;
    ensure!(check_schedule::<8>(&intervals).is_err());
    ensure!(check_schedule::<2>(&intervals[..7]).is_err());
    intervals.swap(0, 6);
    check_schedule::<2>(&intervals)?;
    intervals[0].0 = tick(1);
    ensure!(check_schedule::<2>(&intervals).is_err());
    intervals.fill((tick(0), tick(1), tick(2)));
    ensure!(check_schedule::<2>(&intervals).is_err());
    check_schedule::<8>(&intervals)?;
    Ok(())
}

fn priced_batch<const WIDTH: usize>() -> Result<()> {
    const { assert!(WIDTH > 0 && WIDTH <= BATCH_SIZE) };
    std::thread::Builder::new()
        .name("priced-eight".into())
        .stack_size(TEST_STACK_BYTES)
        // Twelve local validators share the host with the client prover pool.
        // Budget one global Rayon worker per node without changing the policy,
        // proof profile, committee sizes, cadence or settlement limits.
        .spawn(|| priced_network("bck26-priced-eight".into(), 1, execute::<WIDTH>))?
        .join()
        .map_err(|_| eyre!("priced batch worker panicked"))?
}
