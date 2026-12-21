//! Eight concurrent two-leg swaps on one ledger. Each uses a separate book,
//! note pools, two real APZ1 payment proofs and one linked APX1 price proof.
//!
//! The staged tests move all eight swaps through each phase together and check
//! all twelve peers between phases. The direct tests give every swap its own
//! timeline: it registers as soon as its own certificates exist, takes a quorum
//! of each committee and records both Commit certificates together. Blocks of
//! other swaps then land during its committee phases, as they do under load.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

use super::{
    fixtures::{BATCH_SIZE, Case},
    *,
};
use iroha_data_model::nexus::{LedgerPositionV1, PricedSettlementReceiptV1};

/// Join every worker even after a refusal. A partial batch has no success clock.
fn wave<J: Send, R: Send>(jobs: Vec<J>, work: impl Fn(J) -> Result<R> + Sync) -> Result<Vec<R>> {
    ensure!(jobs.len() == BATCH_SIZE, "incomplete DLMM batch");
    peer_observation::collect_finality_observations(jobs, TEST_STACK_BYTES, work)
        .into_iter()
        .enumerate()
        .map(|(index, result)| result.wrap_err_with(|| format!("DLMM exchange {index}")))
        .collect()
}

/// Developer override for the status poll of the priced batch clocks.
const PRICED_POLL_ENV: &str = "BCK26_POLL_MS";

fn parse_poll_interval(value: Option<&str>) -> Result<Duration> {
    let Some(value) = value else {
        return Ok(POLL_INTERVAL);
    };
    let millis = value
        .parse::<u64>()
        .ok()
        .filter(|millis| (10..=1_000).contains(millis))
        .ok_or_else(|| eyre!("{PRICED_POLL_ENV} must be 10..=1000 milliseconds"))?;
    Ok(Duration::from_millis(millis))
}

/// How often a client asks its own peer whether a carrier has been applied.
fn poll_interval() -> Result<Duration> {
    parse_poll_interval(std::env::var(PRICED_POLL_ENV).ok().as_deref())
}

/// Developer override for where a sponsor offers its signed carriers.
const PRICED_OFFER_ENV: &str = "BCK26_OFFER";

/// The global validators that receive a carrier from its sponsor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Offer {
    /// One validator. The others learn the carrier by transaction gossip.
    One,
    /// Every validator at once, so the next proposer already holds the carrier.
    Every,
}

impl Offer {
    const fn label(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Every => "every",
        }
    }
}

fn parse_offer(value: Option<&str>) -> Result<Offer> {
    match value {
        None | Some("one") => Ok(Offer::One),
        Some("every") => Ok(Offer::Every),
        Some(other) => Err(eyre!(
            "{PRICED_OFFER_ENV} must be `one` or `every`, not {other:?}"
        )),
    }
}

/// The sponsor's client at each global validator that receives its carriers.
/// The first one signs. All of them act for the same account.
fn carrier_endpoints(network: &Network, offer: Offer) -> Result<Vec<Client>> {
    let validators = network.validators();
    let count = match offer {
        Offer::One => 1,
        Offer::Every => validators.len(),
    };
    let clients = validators
        .iter()
        .take(count)
        .map(iroha_test_network::NetworkPeer::client)
        .collect::<Vec<_>>();
    let sponsor = clients
        .first()
        .ok_or_else(|| eyre!("no global validator"))?;
    ensure!(
        clients
            .iter()
            .all(|client| client.account_client().authority()
                == sponsor.account_client().authority()),
        "carrier endpoints act for different accounts"
    );
    Ok(clients)
}

fn sign_carrier(sponsor: &Client, instruction: InstructionBox) -> Result<SignedTransaction> {
    let account = sponsor.account_client();
    let draft = iroha::client::AccountTransactionDraft::new(
        [instruction],
        bounded_nexus_fee(),
        Metadata::default(),
    );
    Ok(account.sign_transaction(account.prepare_transaction(draft)?)?)
}

fn applied_height(observer: &Client, tx: &SignedTransaction, poll: Duration) -> Result<u64> {
    let status = observer.wait_for_transaction_applied_local(
        tx.hash(),
        iroha::client::TransactionWaitOptions {
            timeout: FINALITY_TIMEOUT,
            poll_interval: poll,
        },
    )?;
    status
        .block_height
        .filter(|height| *height > 1)
        .ok_or_else(|| eyre!("missing Applied block height"))
}

/// One swap's carriers in one transport batch, each independently signed and
/// offered once to every endpoint. The swap waits at its own observer. Nothing
/// is resubmitted.
fn apply(
    endpoints: &[Client],
    observer: &Client,
    instructions: impl IntoIterator<Item = InstructionBox>,
    poll: Duration,
) -> Result<Vec<(SignedTransaction, u64)>> {
    use iroha::client::PreparedTransactionPayload;
    let sponsor = endpoints
        .first()
        .ok_or_else(|| eyre!("no carrier endpoint"))?;
    let signed = instructions
        .into_iter()
        .map(|instruction| sign_carrier(sponsor, instruction))
        .collect::<Result<Vec<_>>>()?;
    let payloads = signed
        .iter()
        .map(PreparedTransactionPayload::from_transaction)
        .collect::<Vec<_>>();
    let hashes = payloads
        .iter()
        .map(PreparedTransactionPayload::hash)
        .collect::<Vec<_>>();
    ensure!(
        !hashes.is_empty() && hashes.iter().collect::<BTreeSet<_>>().len() == hashes.len(),
        "empty or repeated carrier"
    );
    offer_to_each(endpoints, |endpoint| {
        ensure!(
            endpoint.submit_prepared_transaction_payload_batch(&payloads)? == hashes,
            "batch acknowledgement changed transaction identities"
        );
        Ok(())
    })?;
    signed
        .into_iter()
        .map(|tx| {
            let height = applied_height(observer, &tx, poll)?;
            Ok((tx, height))
        })
        .collect()
}

/// Run `offer` once at every endpoint, all at the same time, and require each
/// of them to accept. The first endpoint runs on the calling thread.
fn offer_to_each<E: Sync>(endpoints: &[E], offer: impl Fn(&E) -> Result<()> + Sync) -> Result<()> {
    let (first, others) = endpoints
        .split_first()
        .ok_or_else(|| eyre!("no carrier endpoint"))?;
    std::thread::scope(|scope| {
        let others = others
            .iter()
            .map(|endpoint| scope.spawn(|| offer(endpoint)))
            .collect::<Vec<_>>();
        let mut results = vec![offer(first)];
        results.extend(others.into_iter().map(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err(eyre!("carrier offer panicked")))
        }));
        results
            .into_iter()
            .enumerate()
            .try_for_each(|(index, result)| {
                result.wrap_err_with(|| format!("carrier endpoint {index}"))
            })
    })
}

/// One transport batch, eight independently signed transactions. A partial
/// acknowledgement or an ambiguous response fails the run without resubmission.
/// Keep each state-resolved height and bind it to the later certified history.
pub(super) fn apply_wave(
    sponsor: &Client,
    observers: &[Client],
    instructions: impl Iterator<Item = InstructionBox>,
) -> Result<Vec<(SignedTransaction, u64)>> {
    use iroha::client::PreparedTransactionPayload;
    ensure!(observers.len() == BATCH_SIZE);
    let poll = poll_interval()?;
    let signed = instructions
        .map(|instruction| sign_carrier(sponsor, instruction))
        .collect::<Result<Vec<_>>>()?;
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
            let height = applied_height(client, &tx, poll)?;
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
    collect: Collect<'_>,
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
        collect,
    )?;
    let approved = start.elapsed();
    let barrier = certify_requests(sponsor, committees, &requests, &evidence.local, collect)?;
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

/// The registration and the two Commit records of one receipt, in leg order.
/// Staged phases occupy increasing heights. Otherwise the two records may
/// share a block in either order, strictly after the registration, and the
/// later one finalizes.
fn carrier_order_is_valid(
    pool_height: u64,
    positions: [LedgerPositionV1; 3],
    finalized_at: LedgerPositionV1,
    staged: bool,
) -> bool {
    let later = positions[1].max(positions[2]);
    positions[0].height > pool_height
        && positions[0] < positions[1].min(positions[2])
        && positions[1] != positions[2]
        && finalized_at == later
        && (!staged
            || (positions.windows(2).all(|p| p[0].height < p[1].height) && later == positions[2]))
}

#[test]
fn carrier_order_admits_one_block_for_both_records_only_outside_staged_runs() {
    let at = |height, transaction_index| LedgerPositionV1 {
        height,
        transaction_index,
    };
    let staged = [at(8, 0), at(9, 3), at(10, 1)];
    assert!(carrier_order_is_valid(7, staged, at(10, 1), true));
    assert!(carrier_order_is_valid(7, staged, at(10, 1), false));
    assert!(!carrier_order_is_valid(8, staged, at(10, 1), false));
    assert!(!carrier_order_is_valid(7, staged, at(9, 3), false));
    // Both records in block 9, the second leg first.
    let joint = [at(8, 0), at(9, 5), at(9, 4)];
    assert!(carrier_order_is_valid(7, joint, at(9, 5), false));
    assert!(!carrier_order_is_valid(7, joint, at(9, 5), true));
    assert!(!carrier_order_is_valid(7, joint, at(9, 4), false));
    assert!(!carrier_order_is_valid(
        7,
        [at(8, 0), at(9, 5), at(9, 5)],
        at(9, 5),
        false
    ));
    // A record never precedes or shares the registration's position.
    assert!(!carrier_order_is_valid(
        7,
        [at(9, 4), at(9, 4), at(9, 5)],
        at(9, 5),
        false
    ));
    assert!(carrier_order_is_valid(
        7,
        [at(9, 3), at(9, 4), at(9, 5)],
        at(9, 5),
        false
    ));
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
    staged: bool,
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
            carrier_order_is_valid(swap.pool_height, positions, receipt.finalized_at, staged),
            "invalid carrier order"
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
        certify(
            case,
            &sponsor,
            &committees,
            start,
            &slots[index % WIDTH],
            Collect::All,
        )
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
    let register_applied = start.elapsed();
    let registered_rows =
        stage(network, &sponsor, &before, &swaps, 0).wrap_err("check all registrations")?;
    let registered = start.elapsed();
    let votes = wave(swaps.iter().collect(), |swap| {
        commit_votes(&sponsor, &committees, &swap.barrier, Collect::All)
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
    let first_applied = start.elapsed();
    let partial =
        stage(network, &sponsor, &before, &swaps, 1).wrap_err("check first Commit wave")?;
    let locked = start.elapsed();
    let last = record(1).wrap_err("record final Commit wave")?;
    let final_applied = start.elapsed();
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
        true,
    )?;
    let verified = start.elapsed();
    #[cfg(target_os = "macos")]
    let finished = component_process_usage_v1()?;
    // The applied clocks stop when every swap's own peer reports the carrier.
    // The staged clocks that follow them add the twelve-peer checks.
    eprintln!(
        "BCK26_XDS_WAVE_V1 mode=staged collect=all swaps={BATCH_SIZE} width={WIDTH} cadence_ms={} gossip_ms={} poll_ms={} prepared_us={} register_applied_us={} registered_us={} voted_us={} first_applied_us={} locked_us={} final_applied_us={} observed_us={} verified_us={}",
        priced_block_cadence()?.as_millis(),
        priced_tx_gossip_ms()?,
        poll_interval()?.as_millis(),
        prepared.as_micros(),
        register_applied.as_micros(),
        registered.as_micros(),
        voted.as_micros(),
        first_applied.as_micros(),
        locked.as_micros(),
        final_applied.as_micros(),
        observed.as_micros(),
        verified.as_micros()
    );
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

/// One swap that ran to its own terminal receipt.
struct Settled {
    swap: Prepared,
    /// The registration and the Commit record of each leg, with applied heights.
    carriers: [(SignedTransaction, u64); 3],
    votes: [PricedPhaseCertificateV1; 2],
    /// Requests repeated to a member that was overloaded or, for Commit, had
    /// not yet committed the registration.
    asked_again: u32,
    registered: Duration,
    voted: Duration,
    settled: Duration,
}

/// Run one swap without waiting for any other: prove, take a quorum of each
/// committee for custody and Prepare, register while asking both committees
/// for Commit, and record the two certificates together. Each clock is the
/// sponsor's own observation at the swap's peer, so the Commit quorum can
/// precede the sponsor's sight of its registration.
fn settle(
    case: Case,
    endpoints: &[Client],
    observer: &Client,
    committees: &[CommitteeEndpoints],
    start: Instant,
    slot: &Mutex<()>,
    poll: Duration,
) -> Result<Settled> {
    let sponsor = endpoints
        .first()
        .ok_or_else(|| eyre!("no carrier endpoint"))?;
    let asked_again = std::sync::atomic::AtomicU32::new(0);
    let collect = Collect::Quorum(&asked_again);
    let swap = certify(case, sponsor, committees, start, slot, collect)?;
    // A member signs Commit on its own committed view of the registration.
    // The sponsor therefore asks at once, without first observing the
    // registration at its own peer. Members answer when their view has it.
    let (registration, votes) = std::thread::scope(|scope| {
        let votes = scope.spawn(|| {
            let votes = commit_votes(sponsor, committees, &swap.barrier, collect);
            (votes, start.elapsed())
        });
        let registration = apply(
            endpoints,
            observer,
            [RegisterPricedSettlementPrepareV1::new(swap.barrier.clone()).into()],
            poll,
        )
        .map(|rows| (rows, start.elapsed()));
        (registration, votes.join())
    });
    let (registration, registered) = registration.wrap_err("register the Prepare barrier")?;
    let (votes, voted) = votes.map_err(|_| eyre!("Commit collection panicked"))?;
    let votes = votes.wrap_err("collect both Commit certificates")?;
    let records = apply(
        endpoints,
        observer,
        votes
            .iter()
            .map(|certificate| RecordPricedSettlementCommitV1::new(certificate.clone()).into()),
        poll,
    )
    .wrap_err("record both Commit certificates")?;
    let settled = start.elapsed();
    let mut carriers = registration.into_iter().chain(records);
    let mut next = || carriers.next().ok_or_else(|| eyre!("missing carrier"));
    Ok(Settled {
        carriers: [next()?, next()?, next()?],
        swap,
        votes,
        asked_again: asked_again.into_inner(),
        registered,
        voted,
        settled,
    })
}

/// Eight swaps on independent timelines. The network, funding, proofs, limits
/// and final checks are those of the staged run. The intermediate twelve-peer
/// checks are absent: other swaps are in other phases at any instant.
#[allow(clippy::too_many_lines)]
fn execute_direct<const WIDTH: usize>(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
) -> Result<()> {
    ensure!(network.all_peers().count() == 12 && shape.process_count() == 12);
    prepare_participant_assets(network, shape)?;
    let offer = parse_offer(std::env::var(PRICED_OFFER_ENV).ok().as_deref())?;
    let carrier_endpoints = carrier_endpoints(network, offer)?;
    let sponsor = carrier_endpoints
        .first()
        .ok_or_else(|| eyre!("no global validator"))?
        .clone();
    let routes = routes_from_network(network, shape)?;
    let committees = committees_from_network(network, shape, &routes)?;
    ensure!(committees.len() == 2);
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
    let poll = poll_interval()?;
    let slots = [const { Mutex::new(()) }; WIDTH];
    #[cfg(target_os = "macos")]
    let initial = component_process_usage_v1()?;
    let start = Instant::now();
    let rows = wave(
        cases.into_iter().zip(&observers).enumerate().collect(),
        |(index, (case, observer))| {
            settle(
                case,
                &carrier_endpoints,
                observer,
                &committees,
                start,
                &slots[index % WIDTH],
                poll,
            )
        },
    )
    .wrap_err("settle eight swaps")?;
    let settled = start.elapsed();
    #[cfg(target_os = "macos")]
    let at_settled = component_process_usage_v1()?;
    let mut swaps = Vec::with_capacity(BATCH_SIZE);
    let mut carriers = [const { Vec::new() }; 3];
    let mut votes = Vec::with_capacity(BATCH_SIZE);
    let mut clocks = Vec::with_capacity(BATCH_SIZE);
    for row in rows {
        for (phase, carrier) in carriers.iter_mut().zip(row.carriers) {
            phase.push(carrier);
        }
        clocks.push((row.registered, row.voted, row.settled, row.asked_again));
        votes.push(row.votes);
        swaps.push(row.swap);
    }
    require_distinct_proofs(swaps.iter().map(|swap| swap.proofs))?;
    check_schedule::<WIDTH>(
        &swaps
            .iter()
            .map(|s| (s.dispatched, s.started, s.proved))
            .collect::<Vec<_>>(),
    )?;
    // Every peer must now hold all eight receipts, no lock and the new books.
    let terminal =
        stage(network, &sponsor, &before, &swaps, 2).wrap_err("check eight settlements")?;
    let mut receipts = Vec::with_capacity(BATCH_SIZE);
    let mut identities = BTreeSet::new();
    for (i, row) in terminal.into_iter().enumerate() {
        let PricedBundleStateV1::Completed(receipt) = row else {
            return Err(eyre!("unexpected settlement lifecycle"));
        };
        ensure!(
            receipt.note_policy_revisions == swaps[i].revisions
                && receipt
                    .commits
                    .iter()
                    .zip(&votes[i])
                    .all(|(v, c)| &v.certificate == c)
                && identities.insert(receipt.digest()?),
            "inconsistent receipt"
        );
        receipts.push(receipt);
    }
    ensure_exact_private_settlement_carrier_fees(
        &opening,
        &sponsor_nexus_fee_balance(&sponsor)?,
        u32::try_from(3 * BATCH_SIZE)?,
        "eight priced swaps",
    )?;
    let converged = start.elapsed();
    let checks = authenticate(network, runtime, &swaps, &receipts, &carriers, start, false)?;
    let verified = start.elapsed();
    let cadence = priced_block_cadence()?.as_millis();
    let gossip = priced_tx_gossip_ms()?;
    for (i, ((swap, receipt), (registered, voted, done, asked_again))) in
        swaps.iter().zip(&receipts).zip(&clocks).enumerate()
    {
        // Commit is asked while the registration is in flight, so either
        // clock can come first. Both follow Prepare and precede the records.
        ensure!(
            swap.proved < swap.approved
                && swap.approved < swap.prepared
                && swap.prepared < *registered
                && swap.prepared < *voted
                && registered < done
                && voted < done
                && checks.contains_key(&receipt.finalized_at.height)
        );
        eprintln!(
            "BCK26_XDS_SWAP_V1 index={i} direction={:?} bundle={} receipt={} registered_height={} first_height={} second_height={} asked_again={asked_again} dispatched_us={} entered_us={} proved_us={} approved_us={} prepared_us={} registered_us={} voted_us={} settled_us={}",
            swap.barrier.manifest.intent.swap.direction,
            swap.barrier.manifest.intent.bundle_id.as_hash(),
            receipt.digest()?,
            receipt.registered_at.height,
            receipt.commits[0].recorded_at.height,
            receipt.commits[1].recorded_at.height,
            swap.dispatched.as_micros(),
            swap.started.as_micros(),
            swap.proved.as_micros(),
            swap.approved.as_micros(),
            swap.prepared.as_micros(),
            registered.as_micros(),
            voted.as_micros(),
            done.as_micros()
        );
    }
    #[cfg(target_os = "macos")]
    eprintln!(
        "BCK26_DLMM_DRIVER_V1 cpu_start_ns={} cpu_prepared_ns={} cpu_end_ns={} rss_start_bytes={} rss_prepared_bytes={} rss_end_bytes={}",
        initial.cpu_ns()?,
        at_settled.cpu_ns()?,
        component_process_usage_v1()?.cpu_ns()?,
        initial.max_rss_bytes,
        at_settled.max_rss_bytes,
        component_process_usage_v1()?.max_rss_bytes
    );
    let joint = receipts
        .iter()
        .filter(|r| r.commits[0].recorded_at.height == r.commits[1].recorded_at.height)
        .count();
    eprintln!(
        "BCK26_XDS_BATCH_V1 mode=direct collect=quorum offer={} swaps={BATCH_SIZE} width={WIDTH} cadence_ms={cadence} gossip_ms={gossip} poll_ms={} final_heights={} joint_records={joint} settled_us={} converged_us={} verified_us={}",
        offer.label(),
        poll.as_millis(),
        checks.len(),
        settled.as_micros(),
        converged.as_micros(),
        verified.as_micros()
    );
    Ok(())
}

#[test]
fn poll_interval_defaults_to_the_shared_clock_and_bounds_the_override() -> Result<()> {
    ensure!(parse_poll_interval(None)? == POLL_INTERVAL);
    ensure!(parse_poll_interval(Some("50"))? == Duration::from_millis(50));
    for refused in ["", "0", "9", "1001", "fast"] {
        ensure!(parse_poll_interval(Some(refused)).is_err());
    }
    Ok(())
}

#[test]
fn carriers_go_to_one_validator_unless_every_validator_is_selected() -> Result<()> {
    ensure!(parse_offer(None)? == Offer::One && parse_offer(Some("one"))? == Offer::One);
    ensure!(parse_offer(Some("every"))? == Offer::Every);
    ensure!([Offer::One.label(), Offer::Every.label()] == ["one", "every"]);
    for refused in ["", "all", "Every", "4"] {
        ensure!(parse_offer(Some(refused)).is_err());
    }
    Ok(())
}

#[test]
fn each_endpoint_is_offered_once_and_any_refusal_fails_the_offer() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let counts = [const { AtomicUsize::new(0) }; 4];
    let accept = |index: &usize| {
        counts[*index].fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    offer_to_each(&[0, 1, 2, 3], accept)?;
    ensure!(
        counts
            .iter()
            .all(|count| count.load(Ordering::Relaxed) == 1)
    );
    offer_to_each(&[2], accept)?;
    ensure!(counts[2].load(Ordering::Relaxed) == 2);
    let nobody: &[usize] = &[];
    ensure!(offer_to_each(nobody, accept).is_err());
    for refusing in 0..4 {
        let refusal = offer_to_each(&[0, 1, 2, 3], |index: &usize| {
            ensure!(*index != refusing, "refused");
            Ok(())
        })
        .expect_err("a refusing endpoint fails the offer");
        ensure!(
            format!("{refusal:#}").contains(&format!("carrier endpoint {refusing}")),
            "{refusal:#}"
        );
    }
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
#[ignore = "eight simultaneous swaps on independent timelines and twelve validators"]
fn priced_dlmm_direct_eight() -> Result<()> {
    priced_direct::<BATCH_SIZE>()
}

#[test]
#[ignore = "eight independent swaps sharing two proving slots and twelve validators"]
fn priced_dlmm_direct_pipelined() -> Result<()> {
    priced_direct::<2>()
}

#[test]
#[ignore = "eight independent swaps proved one after another on twelve validators"]
fn priced_dlmm_direct_stream() -> Result<()> {
    priced_direct::<1>()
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

fn priced_direct<const WIDTH: usize>() -> Result<()> {
    const { assert!(WIDTH > 0 && WIDTH <= BATCH_SIZE) };
    std::thread::Builder::new()
        .name("priced-direct".into())
        .stack_size(TEST_STACK_BYTES)
        // The same validator budget as the staged batch.
        .spawn(|| priced_network("bck26-priced-direct".into(), 1, execute_direct::<WIDTH>))?
        .join()
        .map_err(|_| eyre!("priced direct worker panicked"))?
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
