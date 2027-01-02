//! Native lane progress over disjoint real committees, including a stopped lane and restart.
//!
//! This fixture uses universal transaction gossip, the signed default paid fee policy, and
//! explicit original fee balances for both authorities. The SORA Nexus campaign separately
//! exercises restricted data spaces and monetary settlement.

use super::*;
use eyre::{WrapErr as _, ensure, eyre};
use iroha::data_model::{
    asset::{AssetBalancePolicy, AssetDefinition, AssetId},
    block::{ExternalExecutionContext, consensus::NexusFeeReceipt},
    domain::Domain,
    isi::{InstructionBox, Mint, register::RegisterCommitteePeerWithPop},
    prelude::{FindAssetById, FindAssetDefinitionById, Identifiable},
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier},
    transaction::{
        DEFAULT_TRANSACTION_TIME_TO_LIVE, FeePaymentIntent, SignedTransaction, TransactionBuilder,
        TransactionEntrypoint, TransactionPayload,
    },
};
use iroha_model_base::{domain::DomainId, peer::PeerId};
use iroha_primitives::{
    numeric::{NumericSpec, Quantity},
    unique_vec::UniqueVec,
};
use iroha_test_network::{
    CommitteeValidatorP2pBootstrap, unexecuted_genesis_factory_with_post_topology,
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use std::{collections::BTreeSet, num::NonZeroU64};

const LANES: [LaneId; 2] = [LaneId::new(2), LaneId::new(3)];
const MEMBERS: usize = 4;
const AUTHORITY_FEE_SEED: u32 = 1_000_000;
const DISJOINT_CADENCE: Duration = Duration::from_millis(333);
// Cover lane and Global agreement, including the stopped committee's Kura replay.
// Global rescue must remain unavailable throughout every signed carrier's lifetime.
const CARRIER_TTL: Duration = Duration::from_secs(15 * 60);

fn policy(entries: &[GenesisTopologyEntry]) -> SumeragiLanePolicy {
    assert_eq!(entries.len(), LANES.len() * MEMBERS);
    let mut policy = SumeragiLanePolicy::for_chain(
        SumeragiParameters::default(),
        iroha_sumeragi::availability::recommended_data_availability_layout(),
    );
    // Global rescue uses two anchor windows of committed time, independently
    // of the stall window. Only a lane merge can settle this test's live work.
    policy.anchor_freshness =
        u64::try_from(CARRIER_TTL.as_millis() / (2 * DISJOINT_CADENCE.as_millis()) + 1)
            .expect("bounded disjoint fixture window");
    policy.stall_window = 10_000;
    policy.fixed = entries
        .as_chunks::<MEMBERS>()
        .0
        .iter()
        .zip(LANES)
        .map(|(entries, lane)| {
            let mut committee = entries
                .iter()
                .map(|entry| SumeragiLaneMember {
                    peer: entry.peer.clone(),
                    pop: entry.pop_bytes().unwrap().expect("participant PoP"),
                })
                .collect::<Vec<_>>();
            committee.sort_by(|left, right| left.peer.cmp(&right.peer));
            SumeragiFixedLane {
                lane,
                dataspace: DataSpaceId::UNIVERSAL,
                committee,
            }
        })
        .collect();
    policy.routes = LANES
        .into_iter()
        .zip([&*ALICE_ID, &*BOB_ID])
        .map(|(lane, account)| SumeragiLaneRoute {
            lane,
            account: Some(account.canonical_i105().expect("canonical authority")),
            instruction: Some("Log".to_owned()),
        })
        .collect();
    policy.validate().expect("disjoint native lane policy");
    policy
}

fn disjoint_builder() -> Result<NetworkBuilder> {
    Ok(lane_network_builder()
        .with_block_cadence(DISJOINT_CADENCE)
        .with_committee_validator_p2p_bootstrap(CommitteeValidatorP2pBootstrap::new(
            LANES.len() * MEMBERS,
        )?)?
        .with_config_layer(|layer| {
            // Retain merge selection, stage timings and durable transitions across restarts.
            layer.write(
                ["logger", "filter"],
                "info,iroha_core::sumeragi::executor=debug,iroha_core::sumeragi::driver::exec=debug,iroha_core::sumeragi::driver::audit=debug",
            );
        })
        .with_genesis_block_and_committee_validator_entries(disjoint_genesis))
}

/// Custom genesis owns its resources: the builder does not add default fee balances here.
fn disjoint_genesis(
    global: UniqueVec<PeerId>,
    voters: Vec<GenesisTopologyEntry>,
    participants: Vec<GenesisTopologyEntry>,
) -> iroha_genesis::GenesisBlock {
    let fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    let staking = iroha_genesis::default_staking_policy(
        fees.fee_asset_id.clone(),
        fees.fee_sink_account_id.clone(),
        fees.fee_sink_account_id.clone(),
    );
    let mut funded = vec![
        SetParameter::new(Parameter::Custom(
            fees.clone()
                .into_custom_parameter()
                .expect("signed paid fee policy"),
        ))
        .into(),
        Register::domain(Domain::new(
            DomainId::try_new("universal", "universal").expect("fee asset domain"),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::new(
            fees.fee_asset_id.clone(),
            "XOR".to_owned(),
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    ];
    funded.extend([ALICE_ID.clone(), BOB_ID.clone()].map(|account| {
        Mint::asset_quantity(
            AUTHORITY_FEE_SEED,
            AssetId::new(fees.fee_asset_id.clone(), account),
        )
        .into()
    }));
    let mut lane_instructions = participants
        .iter()
        .map(|entry| {
            RegisterCommitteePeerWithPop::new(
                entry.peer.clone(),
                entry.pop_bytes().unwrap().expect("participant PoP"),
            )
            .into()
        })
        .collect::<Vec<InstructionBox>>();
    lane_instructions.push(
        SetParameter::new(Parameter::Custom(
            policy(&participants).into_custom_parameter(),
        ))
        .into(),
    );
    unexecuted_genesis_factory_with_post_topology(
        vec![funded],
        vec![lane_instructions],
        global,
        voters,
        staking,
    )
}

/// Check signer ownership on the original observed processes, including global lane observers.
fn ready_frontiers(
    network: &Network,
    peers: &[(&NetworkPeer, iroha::client::Client)],
    deadline: Instant,
) -> Result<[u64; 2]> {
    ensure!(!peers.is_empty(), "no peers selected for lane progress");
    let mut minimum = [u64::MAX; 2];
    let mut expected_records = [None, None];
    let observations = poll_lane_participants(peers, |(_, client)| {
        client.with_request_deadline(deadline).get_sumeragi_lanes()
    });
    for ((peer, _), statuses) in peers.iter().zip(observations) {
        let key = peer
            .bls_public_key()
            .ok_or_else(|| eyre!("missing BLS key"))?;
        let statuses = statuses.wrap_err_with(|| format!("reading lanes on {}", peer.id()))?;
        ensure!(statuses.len() == LANES.len(), "unexpected lane population");
        for (ordinal, lane) in LANES.into_iter().enumerate() {
            let status = statuses
                .iter()
                .find(|status| status.record.lane == lane)
                .ok_or_else(|| eyre!("missing lane {lane}"))?;
            let instance = status.instance.as_ref().ok_or_else(|| {
                eyre!(
                    "peer {} is not running lane {lane} active from global height {}",
                    peer.id(),
                    status.record.active_from
                )
            })?;
            ensure!(instance.halted.is_none(), "lane {lane} halted");
            let expected = network.committee_validators()
                [ordinal * MEMBERS..(ordinal + 1) * MEMBERS]
                .iter()
                .map(|member| PeerId::new(member.bls_public_key().unwrap().clone()))
                .collect::<BTreeSet<_>>();
            ensure!(
                status
                    .record
                    .committee
                    .iter()
                    .map(|member| member.peer.clone())
                    .collect::<BTreeSet<_>>()
                    == expected,
                "lane {lane} changed its pinned disjoint committee"
            );
            let is_member = expected.contains(&PeerId::new(key.clone()));
            ensure!(
                instance.signer.as_ref() == is_member.then_some(key),
                "wrong lane signer ownership"
            );
            ensure!(
                status.record.dataspace == DataSpaceId::UNIVERSAL
                    && status.record.closing.is_none(),
                "disjoint route changed scope or closed"
            );
            ensure!(
                *expected_records[ordinal].get_or_insert_with(|| status.record.clone())
                    == status.record,
                "peer {} disagrees on lane {lane} incarnation or certified frontier (height {})",
                peer.id(),
                status.record.merged.height
            );
            minimum[ordinal] = minimum[ordinal].min(status.record.merged.height);
        }
    }
    Ok(minimum)
}

fn wait_frontiers(network: &Network, at_least: [u64; 2]) -> Result<[u64; 2]> {
    wait_frontiers_with_stopped(network, at_least, &[])
}

/// Omit only the explicitly stopped seats, never a process that unexpectedly exited.
fn wait_frontiers_with_stopped(
    network: &Network,
    at_least: [u64; 2],
    stopped: &[NetworkPeer],
) -> Result<[u64; 2]> {
    let deadline = Instant::now() + network.sync_timeout();
    let peers: Vec<_> = network
        .all_peers()
        .filter(|peer| !stopped.iter().any(|stopped| stopped.id() == peer.id()))
        .map(|peer| (peer, peer.client().client().clone()))
        .collect();
    ensure!(!peers.is_empty(), "no peers selected for lane progress");
    poll_frontiers(
        at_least,
        deadline,
        |until| ready_frontiers(network, &peers, until),
        Instant::now,
        std::thread::sleep,
    )
}

/// Bound each concurrent sweep independently. A late reply cannot satisfy the
/// barrier, and an expired final request must not replace the last observation.
fn poll_frontiers(
    required: [u64; 2],
    deadline: Instant,
    mut probe: impl FnMut(Instant) -> Result<[u64; 2]>,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
) -> Result<[u64; 2]> {
    let mut last = None;
    let mut last_error = None;
    let mut start = now();
    while start < deadline {
        let until = deadline.min(start + Duration::from_secs(15));
        match probe(until) {
            Ok(frontiers) => {
                if now() < until && frontiers.iter().zip(required).all(|(&a, b)| a >= b) {
                    return Ok(frontiers);
                }
                last = Some(frontiers);
            }
            Err(error) => last_error = Some(error),
        }
        sleep(Duration::from_secs(1).min(deadline.saturating_duration_since(now())));
        start = now();
    }
    bail!(
        "disjoint lane progress failed: required {required:?}, last frontiers {last:?}, last error {last_error:?}"
    )
}

#[test]
fn frontier_sweeps_retry_with_fresh_deadlines_and_retain_progress() -> Result<()> {
    use std::cell::Cell;
    let start = Instant::now();
    let clock = Cell::new(start);
    let sleep = |delay| clock.set(clock.get() + delay);
    let mut deadlines = Vec::new();
    let reached = poll_frontiers(
        [1, 1],
        start + Duration::from_secs(30),
        |until| {
            deadlines.push(until);
            if deadlines.len() == 1 {
                clock.set(until);
                bail!("blocked peer");
            }
            Ok([1, 2])
        },
        || clock.get(),
        sleep,
    )?;
    assert_eq!(reached, [1, 2]);
    assert_eq!(
        deadlines,
        [
            start + Duration::from_secs(15),
            start + Duration::from_secs(30)
        ]
    );

    let deadline = clock.get() + Duration::from_secs(2);
    let mut calls = 0;
    let error = poll_frontiers(
        [1, 1],
        deadline,
        |until| {
            assert_eq!(until, deadline);
            calls += 1;
            if calls == 1 {
                return Ok([1, 0]);
            }
            bail!("peer still busy")
        },
        || clock.get(),
        sleep,
    )
    .unwrap_err()
    .to_string();
    assert_eq!(calls, 2);
    assert!(
        error.contains("[1, 0]") && error.contains("peer still busy"),
        "{error}"
    );
    let deadline = clock.get() + Duration::from_secs(1);
    assert!(
        poll_frontiers(
            [1, 1],
            deadline,
            |until| {
                clock.set(until);
                Ok([1, 1])
            },
            || clock.get(),
            sleep
        )
        .is_err()
    );
    Ok(())
}

fn lane_work_payload(
    network: iroha_data_model::NetworkId,
    authority: &iroha_data_model::AccountId,
    message: &str,
    ttl: Duration,
) -> Result<TransactionPayload> {
    let mut builder = TransactionBuilder::new(
        network,
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_ttl(ttl);
    Ok(builder
        .with_instructions([Log::new(Level::INFO, message.to_owned())])
        .into_payload()?)
}

fn submit_lane_work(network: &Network, ordinal: usize, message: &str) -> Result<SignedTransaction> {
    let (authority, key) = match ordinal {
        0 => (&*ALICE_ID, &*ALICE_KEYPAIR),
        1 => (&*BOB_ID, &*BOB_KEYPAIR),
        _ => bail!("unknown fixture lane"),
    };
    let client = running_peer(network)?.client_for(authority, key.private_key().clone());
    let payload = lane_work_payload(network.network_id(), authority, message, CARRIER_TTL)?;
    let quote = client
        .quote_fees(iroha::client::FeeQuoteRequest::AccountSignature { payload: &payload })?;
    let transaction = sign_quoted_lane_work(payload, quote.intent, key.private_key())?;
    // Enter through a global validator outside both lane committees. The production queue,
    // gossip, lane consensus and global merge must carry the original signed transaction.
    // Admission remains separate from finality so stopped-lane work can remain pending.
    ensure!(
        client.submit_transaction(&transaction)? == transaction.hash(),
        "admission acknowledged a different transaction"
    );
    eprintln!(
        "admitted lane {} transaction {} ({message}), created {} ms, lifetime {} ms",
        LANES[ordinal],
        transaction.hash(),
        transaction.creation_time().as_millis(),
        CARRIER_TTL.as_millis(),
    );
    Ok(transaction)
}

/// Sign only the original payload plus the quote's exact payer-preserving fee limits.
fn sign_quoted_lane_work(
    mut payload: TransactionPayload,
    quoted: FeePaymentIntent,
    key: &iroha_crypto::PrivateKey,
) -> Result<SignedTransaction> {
    ensure!(
        payload.fee_payment.has_same_payer_and_gas_bound(&quoted),
        "lane fee quote changed the selected payer or gas bound"
    );
    payload.fee_payment = quoted;
    Ok(TransactionBuilder::from_payload(payload)?.sign(key))
}

/// A larger frontier alone cannot establish that a particular paid transaction executed.
/// Require the same original transaction to be StateApplied at one height on every reader.
fn applied_on<'a>(
    peers: impl Iterator<Item = &'a NetworkPeer>,
    transaction: &SignedTransaction,
    timeout: Duration,
) -> Result<u64> {
    let mut height = None;
    let deadline = Instant::now() + timeout;
    for peer in peers {
        let outcome = peer
            .client()
            .wait_for_transaction_applied_local(
                transaction.hash(),
                iroha::client::TransactionWaitOptions {
                    timeout: deadline.saturating_duration_since(Instant::now()),
                    ..Default::default()
                },
            )
            .wrap_err_with(|| format!("waiting for {} on {}", transaction.hash(), peer.id()))?;
        let observed = outcome
            .block_height
            .ok_or_else(|| eyre!("missing applied height on {}", peer.id()))?;
        ensure!(
            observed > 0 && observed == *height.get_or_insert(observed),
            "peers disagree on application height for {}",
            transaction.hash()
        );
    }
    height.ok_or_else(|| eyre!("no peers checked for {}", transaction.hash()))
}

/// These two global buckets own the full minted supply. During a quiet cut, every global
/// validator must agree on both balances, with no residual credit to another account.
fn paid_balances(network: &Network) -> Result<[Quantity; 2]> {
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&network.genesis().0)?;
    let mut agreed = None;
    let deadline = Instant::now() + network.sync_timeout();
    for peer in network.validators() {
        let client = peer.client().with_request_deadline(deadline)?;
        let balance = |authority| -> Result<Quantity> {
            let id = AssetId::new(fees.fee_asset_id.clone(), authority);
            let asset = client
                .client()
                .query_single(FindAssetById::new(id.clone()))?;
            ensure!(
                asset.id() == &id,
                "fee query changed the authority or asset"
            );
            Ok(asset.value().clone())
        };
        let values = [balance(ALICE_ID.clone())?, balance(BOB_ID.clone())?];
        let definition = client
            .client()
            .query_single(FindAssetDefinitionById::new(fees.fee_asset_id.clone()))?;
        ensure!(
            definition.id() == &fees.fee_asset_id
                && definition.total_quantity() == &values[0].checked_add(&values[1])?
                && agreed.get_or_insert_with(|| values.clone()) == &values,
            "global validators disagree on fee balances or burned supply"
        );
    }
    agreed.ok_or_else(|| eyre!("no global validator observed fee settlement"))
}

/// Authenticate every merged fee output against fixture genesis, then reconcile its actual
/// burn (a signed quote is only a limit). No new carrier is submitted to obtain evidence.
fn verify_paid_work(
    network: &Network,
    baseline: &[Quantity; 2],
    expected: &[(&SignedTransaction, u64)],
) -> Result<Vec<NexusFeeReceipt>> {
    let genesis = network.genesis().0;
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&genesis)?;
    let validators = iroha_genesis::signed_genesis_validator_pops(&genesis)?
        .into_iter()
        .map(|(public_key, proof_of_possession)| FinalityValidator {
            public_key,
            proof_of_possession,
        })
        .collect();
    let mut verifier =
        SumeragiFinalityVerifier::new(&genesis, network.chain_id().as_ref(), validators)?;
    let client = network.validators()[0]
        .client()
        .with_request_deadline(Instant::now() + network.sync_timeout())?;
    let mut balances = baseline.clone();
    let mut receipts = Vec::new();
    let mut seen = BTreeSet::new();
    let tip = expected
        .iter()
        .map(|(_, height)| *height)
        .max()
        .ok_or_else(|| eyre!("no paid inputs"))?;
    for height in 1..=tip {
        let (_, authenticated) = client
            .client()
            .read_sumeragi_finality_proof_response(
                NonZeroU64::new(height).unwrap(),
                verifier.root_scope(),
            )?
            .verify_next(&mut verifier)?;
        let block = authenticated.block();
        for (index, input) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(signed) = input else {
                continue;
            };
            let Some((original, at)) = expected.iter().find(|(tx, _)| tx.hash() == signed.hash())
            else {
                continue;
            };
            ensure!(
                signed == *original && *at == height && seen.insert(signed.hash()),
                "paid input was substituted, moved or repeated"
            );
            authenticated.verify_global_scope(network.network_id(), network.chain_id().as_ref())?;
            let payer = [&*ALICE_ID, &*BOB_ID]
                .iter()
                .position(|id| *id == signed.authority())
                .ok_or_else(|| eyre!("unexpected fee payer"))?;
            let (_, output) = block
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("missing paid execution output"))?;
            let receipt = output
                .result
                .nexus_fee_receipt()
                .ok_or_else(|| eyre!("missing lane fee receipt"))?;
            receipt
                .validate_for_network_input(input, height)
                .map_err(|error| eyre!(error))?;
            let expected_route =
                ExternalExecutionContext::new(input.hash(), LANES[payer], DataSpaceId::UNIVERSAL);
            ensure!(
                output.result.0.is_ok()
                    && block
                        .execution_context()
                        .and_then(|context| context.external.get(index))
                        == Some(&expected_route)
                    && block.network_entrypoint_count() - index <= block.merged_entrypoint_count()
                    && block.lane_merge().is_some_and(|section| section
                        .merges
                        .iter()
                        .any(|range| range.lane == LANES[payer]))
                    && receipt.lane_id == LANES[payer]
                    && receipt.dataspace_id == DataSpaceId::UNIVERSAL
                    && receipt.fee_asset_id == fees.fee_asset_id
                    && !receipt.fee_amount.is_zero()
                    && receipt.schedule.instruction_count == 1
                    && receipt.schedule.base_fee == fees.base_fee
                    && receipt.schedule.per_byte_fee == fees.per_byte_fee
                    && receipt.schedule.per_instruction_fee == fees.per_instruction_fee
                    && receipt.schedule.per_gas_unit_fee == fees.per_gas_unit_fee,
                "paid work lost its merge, route or original fee policy"
            );
            balances[payer] = balances[payer].checked_sub(&receipt.fee_amount)?;
            receipts.push(receipt.clone());
        }
    }
    ensure!(
        seen.len() == expected.len() && paid_balances(network)? == balances,
        "certified lane burns do not reconcile with both original authority balances"
    );
    Ok(receipts)
}

#[test]
fn disjoint_lane_committees_keep_progress_when_one_stops_and_all_restart() -> Result<()> {
    init_instruction_registry();
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(
        disjoint_builder()?,
        stringify!(disjoint_lane_committees_keep_progress_when_one_stops_and_all_restart),
    )?
    else {
        return Ok(());
    };
    let result = (|| -> Result<()> {
        ensure!(
            network.block_cadence() == DISJOINT_CADENCE,
            "signed global cadence differs from the disjoint rescue bound"
        );
        ensure!(
            network.validators().len() == MEMBERS
                && network.committee_validators().len() == 2 * MEMBERS,
            "global quorum must remain exactly four"
        );
        wait_for_applied(&network, 1, Instant::now() + network.sync_timeout())?;
        register_account_everywhere(&network)?;
        register_account_everywhere(&network)?;
        wait_frontiers(&network, [0, 0])?;
        let baseline = paid_balances(&network)?;
        let first = submit_lane_work(&network, 0, "first disjoint lane")?;
        let second = submit_lane_work(&network, 1, "second disjoint lane")?;
        // Start with exact local status on the ingress validator. Avoid repeated
        // full-committee snapshots while these paid inputs are still in flight.
        let applied_on_all =
            |tx: &SignedTransaction| applied_on(network.all_peers(), tx, network.sync_timeout());
        let first_height = applied_on_all(&first)?;
        let second_height = applied_on_all(&second)?;
        let before = wait_frontiers(&network, [1, 1])?;
        for peer in &network.committee_validators()[..MEMBERS] {
            rt.block_on(stop_lane_peer(peer))?;
        }
        let stalled = submit_lane_work(
            &network,
            0,
            "retained while its entire committee is stopped",
        )?;
        let independent = submit_lane_work(&network, 1, "continues with the other lane stopped")?;
        let independent_height = applied_on(
            network
                .validators()
                .iter()
                .chain(&network.committee_validators()[MEMBERS..]),
            &independent,
            network.sync_timeout(),
        )?;
        let after = wait_frontiers_with_stopped(
            &network,
            [before[0], before[1] + 1],
            &network.committee_validators()[..MEMBERS],
        )?;
        let mut settled = vec![
            (&first, first_height),
            (&second, second_height),
            (&independent, independent_height),
        ];
        verify_paid_work(&network, &baseline, &settled)?;
        // Already certified lane blocks may still merge after shutdown. The new carrier
        // submitted after every member stopped must remain pending while the other lane runs.
        ensure!(
            matches!(
                running_peer(&network)?
                    .client()
                    .client()
                    .get_transaction_status(stalled.hash())?,
                None | Some(
                    iroha::client::TxConfirmationStatus::Queued
                        | iroha::client::TxConfirmationStatus::Approved(_)
                )
            ),
            "fresh work finalized or failed while its entire lane committee was stopped"
        );
        // Rejoin this unavailable committee together. Serial readiness waits here
        // can consume the original carrier's TTL before quorum even starts.
        // Retain every startup result and keep the all-seat restart below serial.
        let stopped = &network.committee_validators()[..MEMBERS];
        for started in rt.block_on(futures_util::future::join_all(
            stopped.iter().map(|peer| restart_peer(&network, peer)),
        )) {
            started?;
        }
        // A restarted Torii listener can serve the pre-stop State while Kura
        // catches up. Require every returning seat to install the independent
        // payment before measuring progress on the original pending carrier.
        wait_for_applied(
            &network,
            independent_height,
            Instant::now() + network.sync_timeout(),
        )?;
        let stalled_height = applied_on_all(&stalled)?;
        let recovered = wait_frontiers(&network, [after[0] + 1, after[1]])?;
        // Finality is for the exact original pending carrier, with no replay submission.
        running_peer(&network)?
            .client()
            .client()
            .wait_for_transaction_applied(
                stalled.hash(),
                iroha::client::TransactionWaitOptions::default(),
            )?;
        settled.push((&stalled, stalled_height));
        let original_receipts = verify_paid_work(&network, &baseline, &settled)?;
        ensure!(
            stalled_height > independent_height,
            "stopped-lane work did not wait for recovery"
        );
        let height = committed_height(&network)?;
        for peer in network.all_peers() {
            rt.block_on(stop_lane_peer(peer))?;
        }
        for peer in network.all_peers() {
            rt.block_on(restart_peer(&network, peer))?;
        }
        wait_for_applied(&network, height, Instant::now() + network.sync_timeout())?;
        ensure!(
            wait_frontiers(&network, recovered)? == recovered,
            "restart changed a certified lane frontier"
        );
        for &(transaction, original_height) in &settled {
            ensure!(
                applied_on_all(transaction)? == original_height,
                "restart moved original paid application"
            );
        }
        ensure!(
            verify_paid_work(&network, &baseline, &settled)? == original_receipts,
            "restart changed the original certified fee receipts"
        );
        let new_first = submit_lane_work(&network, 0, "first lane after all-seat restart")?;
        let new_second = submit_lane_work(&network, 1, "second lane after all-seat restart")?;
        settled.push((&new_first, applied_on_all(&new_first)?));
        settled.push((&new_second, applied_on_all(&new_second)?));
        wait_frontiers(&network, [recovered[0] + 1, recovered[1] + 1])?;
        verify_paid_work(&network, &baseline, &settled)?;
        for stopped in rt.block_on(futures_util::future::join_all(
            network.all_peers().map(stop_lane_peer),
        )) {
            stopped?;
        }
        Ok(())
    })();
    rt.block_on(network.shutdown());
    result
}

#[test]
fn disjoint_original_genesis_funds_both_authorities_under_exact_paid_policy() {
    use iroha_data_model::{
        Identifiable,
        isi::{MintBox, RegisterBox},
    };
    init_instruction_registry();
    let entries = (0..(MEMBERS * 3))
        .map(|index| {
            let key = iroha_crypto::KeyPair::try_from_seed(
                vec![u8::try_from(index + 1).unwrap(); 32],
                iroha_crypto::Algorithm::BlsNormal,
            )
            .expect("deterministic disjoint fixture key");
            GenesisTopologyEntry::new(
                PeerId::new(key.public_key().clone()),
                iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("genuine fixture PoP"),
            )
        })
        .collect::<Vec<_>>();
    let global = entries[..MEMBERS].to_vec();
    let participants = entries[MEMBERS..].to_vec();
    let expected_lanes = policy(&participants);
    let genesis = disjoint_genesis(
        global.iter().map(|entry| entry.peer.clone()).collect(),
        global,
        participants,
    );
    iroha_data_model::sumeragi_finality::authenticated_genesis(&genesis.0)
        .expect("the original signed topology, policy and fee resources authenticate");
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&genesis.0).unwrap();
    assert_eq!(
        fees,
        iroha_config::parameters::defaults::nexus::fees::genesis_policy()
    );
    // The signed default charges storage and gas. Native instruction work
    // is already included in gas and must not be charged a second time.
    assert!(fees.base_fee.is_zero());
    assert!(!fees.per_byte_fee.is_zero());
    assert!(fees.per_instruction_fee.is_zero());
    assert!(!fees.per_gas_unit_fee.is_zero());
    let mut definitions = Vec::new();
    let mut balances = Vec::new();
    let mut lanes = Vec::new();
    let mut committee_registrations = Vec::new();
    for transaction in genesis.0.external_transactions() {
        for instruction in transaction.instructions().explicit_instructions() {
            if let Some(RegisterBox::AssetDefinition(register)) =
                instruction.as_any().downcast_ref::<RegisterBox>()
            {
                if register.object().id() == &fees.fee_asset_id {
                    definitions.push(register.object().clone());
                }
            }
            if let Some(MintBox::Asset(mint)) = instruction.as_any().downcast_ref::<MintBox>() {
                if mint.destination.definition() == &fees.fee_asset_id {
                    balances.push((mint.destination.clone(), mint.object.clone()));
                }
            }
            if let Some(parameter) = instruction.as_any().downcast_ref::<SetParameter>() {
                if let Parameter::Custom(custom) = parameter.inner() {
                    if custom.id() == &SumeragiLanePolicy::parameter_id() {
                        lanes.push(
                            SumeragiLanePolicy::from_custom_parameter(custom)
                                .unwrap()
                                .unwrap(),
                        );
                    }
                }
            }
            if let Some(register) = instruction
                .as_any()
                .downcast_ref::<RegisterCommitteePeerWithPop>()
            {
                committee_registrations.push(register.peer.clone());
            }
        }
    }
    assert_eq!(definitions.len(), 1, "one original fee definition");
    let mut expected = [ALICE_ID.clone(), BOB_ID.clone()]
        .map(|account| {
            (
                AssetId::new(fees.fee_asset_id.clone(), account),
                AUTHORITY_FEE_SEED.into(),
            )
        })
        .to_vec();
    balances.sort();
    expected.sort();
    assert_eq!(
        balances, expected,
        "both original fee balances are explicitly funded"
    );
    assert_eq!(lanes, vec![expected_lanes.clone()]);
    let rescue_ms = 2 * u128::from(lanes[0].anchor_freshness) * DISJOINT_CADENCE.as_millis();
    assert!(
        rescue_ms
            > CARRIER_TTL
                .max(DEFAULT_TRANSACTION_TIME_TO_LIVE)
                .as_millis()
    );
    assert_eq!(
        disjoint_builder().unwrap().configured_block_cadence(),
        Some(DISJOINT_CADENCE)
    );
    let actual: BTreeSet<_> = committee_registrations.iter().cloned().collect();
    let expected: BTreeSet<_> = expected_lanes
        .fixed
        .iter()
        .flat_map(|lane| lane.committee.iter().map(|member| member.peer.clone()))
        .collect();
    assert_eq!(committee_registrations.len(), 2 * MEMBERS);
    assert_eq!(
        actual, expected,
        "funding leaves all eight lane participants intact"
    );
}

#[test]
fn lane_quote_signing_preserves_payload_and_rejects_payer_or_gas_changes() -> Result<()> {
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        nexus::FeeSponsorProgramId,
        transaction::{FeeChargeKind, FeeChargeLimit},
    };
    let network = iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::new(b"pure disjoint quote binding"),
    ));
    let fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    for (authority, key) in [(&*ALICE_ID, &*ALICE_KEYPAIR), (&*BOB_ID, &*BOB_KEYPAIR)] {
        let ttl = if authority == &*ALICE_ID {
            CARRIER_TTL
        } else {
            DEFAULT_TRANSACTION_TIME_TO_LIVE
        };
        let payload = lane_work_payload(network, authority, "exact lane carrier", ttl)?;
        let quoted = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fees.fee_asset_id.clone(),
                "0.001".parse()?,
            )],
            None,
        );
        let signed = sign_quoted_lane_work(payload.clone(), quoted.clone(), key.private_key())?;
        let mut expected = payload.clone();
        expected.fee_payment = quoted.clone();
        assert_eq!(signed.payload(), &expected);
        assert_eq!(signed.time_to_live(), Some(ttl));
        signed.verify_signature()?;
        assert!(
            sign_quoted_lane_work(
                payload.clone(),
                FeePaymentIntent::authority(
                    quoted.charge_limits().to_vec(),
                    std::num::NonZeroU64::new(1)
                ),
                key.private_key()
            )
            .is_err()
        );
        assert!(
            sign_quoted_lane_work(
                payload,
                FeePaymentIntent::sponsor(
                    FeeSponsorProgramId::new(BOB_ID.clone(), "unexpected".parse()?),
                    1,
                    quoted.charge_limits().to_vec(),
                    None
                ),
                key.private_key()
            )
            .is_err()
        );
    }
    Ok(())
}
