//! Sustained ordinary asset transfers on four real validators with a positive fee per payment.

use std::{collections::HashMap, num::NonZeroU32, thread, time::Instant};

use eyre::WrapErr as _;
use iroha::client::PreparedTransactionPayload;
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountAdmissionPolicy,
    isi::{SetParameter, Transfer},
    parameter::{Parameter, system::BlockParameters},
    transaction::{SignedTransaction, TransactionBuilder, TransactionEntrypoint},
};
use iroha_test_network::NetworkPeer;
use iroha_version::codec::EncodeVersioned as _;

use super::*;

#[path = "transfer_throughput/accounting.rs"]
mod accounting;
#[path = "transfer_throughput/cadence.rs"]
mod cadence;
#[path = "transfer_throughput/connectivity.rs"]
mod connectivity;
#[path = "transfer_throughput/dispatch.rs"]
mod dispatch;
#[path = "transfer_throughput/ordered.rs"]
mod ordered;
#[path = "transfer_throughput/retries.rs"]
mod retries;
#[path = "transfer_throughput/sampling.rs"]
mod sampling;
use accounting::{Outcome, Schedule};

type TxHash = HashOf<SignedTransaction>;

const QUALIFICATION: Schedule = Schedule {
    offer_tps: 20_400,
    target_tps: 20_000,
    warmup_secs: 5,
    window_secs: 5,
    windows: 6,
    latency_limit: Duration::from_secs(1),
};

// Keep the same payer population, timing and offered-to-required ratio while
// reducing the load enough to isolate admission and shared-recipient contention.
const DIAGNOSTIC: Schedule = Schedule {
    offer_tps: QUALIFICATION.offer_tps / 100,
    target_tps: QUALIFICATION.target_tps / 100,
    ..QUALIFICATION
};

#[derive(Clone, Copy)]
struct TransferProfile {
    inputs: NonZeroU32,
    cadence_ms: u64,
}

const SHORT: TransferProfile = TransferProfile {
    inputs: BlockParameters::TRANSFER_BENCHMARK_INPUTS,
    cadence_ms: BlockParameters::THROUGHPUT_BENCHMARK_CADENCE_MS,
};
const ONE_SECOND: TransferProfile = TransferProfile {
    inputs: BlockParameters::TRANSFER_ONE_SECOND_INPUTS,
    cadence_ms: BlockParameters::TRANSFER_ONE_SECOND_CADENCE_MS,
};

// The one-second diagnostic has exactly 20,000 slots/s. Keep the same target,
// latency bound and measurement windows without scheduling a growing backlog.
const ONE_SECOND_LOAD: Schedule = Schedule {
    offer_tps: QUALIFICATION.target_tps,
    ..QUALIFICATION
};

/// The independent block test funds every slot, including warmup at full capacity.
/// Continue reporting fixed windows and p95 against the unchanged diagnostic thresholds.
const CONSECUTIVE_LOAD: Schedule = Schedule {
    warmup_secs: cadence::WARMUP,
    windows: cadence::HEIGHTS / ONE_SECOND_LOAD.window_secs,
    ..ONE_SECOND_LOAD
};

/// Mailbox refusals and data space drop metrics include `plane`. Exclude the debug
/// record per successfully gossiped transaction while retaining the driver audit.
const PHASE_FILTER: &str =
    "info,iroha_core::sumeragi::driver::audit=debug,iroha_core::gossiper[{plane}]=debug";

/// Existing window tests retain their exact verdict. Only the new tests select block cadence.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Measurement {
    /// Five-second completion windows and scheduled-to-authenticated p95.
    Windows,
    /// The same checks with detailed validator audit logging.
    Diagnostic,
    /// Fixed consecutive heights, with the window verdict reported independently.
    Consecutive,
}

#[derive(Debug, Clone, Copy)]
enum Recipients {
    DisjointPairs,
    Shared,
}

struct Pair {
    payer: AccountId,
    signer: KeyPair,
    payee: AccountId,
    recipient_key: KeyPair,
}

#[derive(Debug, PartialEq, Eq)]
struct Holdings {
    payer_principal: Quantity,
    payer_fee: Quantity,
    payee_principal: Quantity,
}

fn holdings(peer: &NetworkPeer, pair: &Pair) -> Result<Holdings> {
    let payer = peer.client_for(&pair.payer, pair.signer.private_key().clone());
    let recipient = peer.client_for(&pair.payee, pair.recipient_key.private_key().clone());
    let balances = account_snapshot(&payer, &pair.payer)?;
    let receipts = account_snapshot(&recipient, &pair.payee)?;
    Ok(Holdings {
        payer_principal: balances
            .get(&AssetId::of(principal(), pair.payer.clone()))
            .cloned()
            .unwrap_or_else(Quantity::zero),
        payer_fee: balances
            .get(&AssetId::of(fee_asset(), pair.payer.clone()))
            .cloned()
            .unwrap_or_else(Quantity::zero),
        payee_principal: receipts
            .get(&AssetId::of(principal(), pair.payee.clone()))
            .cloned()
            .unwrap_or_else(Quantity::zero),
    })
}

fn expected_holdings(
    initial: &Holdings,
    index: usize,
    pairs: usize,
    transfers: usize,
    recipients: Recipients,
) -> Result<Holdings> {
    let sent = transfers / pairs + usize::from(index < transfers % pairs);
    let received = match recipients {
        Recipients::DisjointPairs => sent,
        Recipients::Shared if index == 0 => transfers,
        Recipients::Shared => 0,
    };
    let sent = Quantity::from(u64::try_from(sent)?);
    let received = Quantity::from(u64::try_from(received)?);
    Ok(Holdings {
        payer_principal: initial.payer_principal.checked_sub(&sent)?,
        payer_fee: initial.payer_fee.checked_sub(&sent)?,
        payee_principal: initial.payee_principal.checked_add(&received)?,
    })
}

// Four funding groups at 128 pairs fit beside the other inputs under the frozen
// 11-input bootstrap FASTPQ capacity.
const PAIRS_PER_FUNDING_INPUT: usize = 32;

fn transfer_storage_budget(offers: usize) -> Result<i64> {
    // A certified 2,048-transfer block added 3,580,402 retained Kura bytes.
    // The ordinary 35% Kura share of 16 KiB/input gives about 5,734 bytes/input,
    // leaving room above the measured 1,749 for smaller blocks and sidecars.
    let scheduled = i64::try_from(offers)?
        .checked_mul(16 * 1024)
        .ok_or_else(|| eyre!("scheduled transfer storage budget exceeds TOML integer range"))?;
    Ok(scheduled.max(NATIVE_PAYMENT_STORAGE_BYTES))
}

fn funding_admission(pairs: usize) -> AccountAdmissionPolicy {
    let default = AccountAdmissionPolicy::default();
    let new_accounts = u32::try_from(pairs.saturating_sub(1).min(PAIRS_PER_FUNDING_INPUT) * 2)
        .expect("the 32-pair group contains at most 64 accounts");
    if new_accounts > default.max_implicit_creations_per_tx() {
        AccountAdmissionPolicy {
            max_implicit_creations_per_tx: Some(new_accounts),
            ..default
        }
    } else {
        default
    }
}

fn committed_admission(
    client: &iroha::blocking::Client,
    profile: TransferProfile,
) -> Result<AccountAdmissionPolicy> {
    let parameters = client.client().get_parameters()?;
    ensure!(
        parameters.sumeragi().block_cadence_ms().get() == profile.cadence_ms
            && parameters.block()
                == BlockParameters::throughput_benchmark(profile.inputs)
                    .map_err(|err| eyre!(err))?,
        "committed block capacity or cadence differs from the selected transfer profile"
    );
    match parameters
        .custom()
        .get(&AccountAdmissionPolicy::parameter_id())
    {
        Some(custom) => AccountAdmissionPolicy::from_custom_parameter(custom)
            .ok_or_else(|| eyre!("invalid committed account admission policy")),
        None => Ok(AccountAdmissionPolicy::default()),
    }
}

/// Keep all signed inputs and the output threshold fixed before the clock starts. Funding enough
/// for every scheduled debit avoids measuring insufficient funds on the shared-recipient workload.
fn funded_network(
    pairs: usize,
    total: usize,
    profile: TransferProfile,
) -> Result<(NetworkBuilder, Vec<Pair>)> {
    ensure!(
        pairs > 0 && total >= pairs,
        "each benchmark payer must receive funds"
    );
    let mut accounts = Vec::with_capacity(pairs);
    for i in 0..pairs {
        let signer = KeyPair::try_from_seed(
            format!("transfer-benchmark/payer/{i}").into_bytes(),
            Algorithm::Ed25519,
        )?;
        let recipient = KeyPair::try_from_seed(
            format!("transfer-benchmark/payee/{i}").into_bytes(),
            Algorithm::Ed25519,
        )?;
        accounts.push(Pair {
            payer: AccountId::new(signer.public_key().clone()),
            signer,
            payee: AccountId::new(recipient.public_key().clone()),
            recipient_key: recipient,
        });
    }
    let TransferProfile { cadence_ms, inputs } = profile;
    let (gossip_period_ms, resend_ticks) =
        iroha_config::parameters::defaults::network::benchmark_paid_transfer_gossip(
            cadence_ms, inputs,
        );
    let gossip_period_ms = i64::try_from(gossip_period_ms)?;
    let reshuffle_ms = i64::try_from(
        iroha_config::parameters::defaults::network::LOCALNET_TRANSACTION_GOSSIP_HORIZON_MS,
    )?;
    let storage_budget = transfer_storage_budget(total)?;
    let per_user =
        i64::from(iroha_config::parameters::defaults::queue::TRANSFER_BENCHMARK_CAPACITY);
    let full_blocks = inputs == ONE_SECOND.inputs;
    let (queue_capacity, queue_bytes) = if full_blocks {
        (cadence::QUEUE_CAPACITY, cadence::QUEUE_BYTES)
    } else {
        (
            per_user,
            i64::from(iroha_config::parameters::defaults::queue::TRANSFER_BENCHMARK_RETAINED_BYTES),
        )
    };
    let mut network = builder(&accounts[0].payer, &accounts[0].payee)
        .with_block_cadence(Duration::from_millis(cadence_ms))
        .with_config_layer(|layer| {
            layer
                .write(["nexus", "storage", "local_budget_bytes"], storage_budget)
                .write(["queue", "capacity"], queue_capacity)
                .write(["queue", "capacity_per_user"], per_user)
                .write(["queue", "max_retained_bytes"], queue_bytes)
                .write(
                    ["kura", "transaction_history_bytes"],
                    i64::from(iroha_config::parameters::defaults::kura::TRANSFER_BENCHMARK_HISTORY_BYTES),
                )
                .write(
                    ["kura", "blocks_in_memory"],
                    i64::from(iroha_config::parameters::defaults::kura::TRANSFER_BENCHMARK_BLOCKS_IN_MEMORY),
                )
                .write(
                    ["network", "transaction_gossip_period_ms"],
                    gossip_period_ms,
                )
                .write(
                    ["network", "transaction_gossip_resend_ticks"],
                    i64::from(resend_ticks),
                )
                .write(
                    ["network", "transaction_gossip_public_target_reshuffle_ms"],
                    reshuffle_ms,
                )
                .write(
                    [
                        "network",
                        "transaction_gossip_restricted_target_reshuffle_ms",
                    ],
                    reshuffle_ms,
                );
        });
    if full_blocks {
        let response_limit = i64::try_from(cadence::RESPONSE_LIMIT)?;
        network = network.with_config_layer(|layer| {
            layer.write(["torii", "max_content_len"], response_limit);
        });
    }
    let block = BlockParameters::throughput_benchmark(inputs).map_err(|err| eyre!(err))?;
    for parameter in block.parameters() {
        network = network.with_genesis_instruction(SetParameter::new(Parameter::Block(parameter)));
    }
    // Bootstrap freezes its own gas ceiling before the benchmark parameters take effect.
    // Fund new accounts by receipt under a signed quota for this exact fixture. Both
    // accounts of the first pair were explicitly registered by the shared builder.
    let admission = funding_admission(pairs);
    let implicit_funding = admission != AccountAdmissionPolicy::default();
    if implicit_funding {
        network = network.with_genesis_instruction(SetParameter::new(Parameter::Custom(
            admission.into_custom_parameter(),
        )));
    }
    let balance = u32::try_from(total.div_ceil(pairs))?;
    for (index, pair) in accounts.iter().enumerate() {
        if index != 0 && index.is_multiple_of(PAIRS_PER_FUNDING_INPUT) {
            network = network.next_genesis_transaction();
        }
        let payer = &pair.payer;
        if !implicit_funding && index != 0 {
            network = network
                .with_genesis_instruction(Register::account(Account::new(payer.clone())))
                .with_genesis_instruction(Register::account(Account::new(pair.payee.clone())));
        }
        for definition in [fee_asset(), principal()] {
            network = network.with_genesis_instruction(Mint::asset_quantity(
                balance,
                AssetId::of(definition, payer.clone()),
            ));
        }
        if implicit_funding {
            network = network.with_genesis_instruction(Mint::asset_quantity(
                1_u32,
                AssetId::of(principal(), pair.payee.clone()),
            ));
        }
    }
    Ok((network, accounts))
}

fn offers(
    network: &Network,
    accounts: &[Pair],
    recipients: Recipients,
    total: usize,
) -> Result<Vec<PreparedTransactionPayload>> {
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );
    let principal = principal();
    let network_id = network.network_id();
    let workers = thread::available_parallelism()?.get().min(total);
    thread::scope(|scope| {
        let mut workers_running = Vec::new();
        for first in (0..total).step_by(total.div_ceil(workers)) {
            let end = total.min(first + total.div_ceil(workers));
            let fee = &fee;
            let principal = &principal;
            workers_running.push(scope.spawn(move || -> Result<Vec<_>> {
                (first..end)
                    .map(|index| {
                        let pair = &accounts[index % accounts.len()];
                        let payee = match recipients {
                            Recipients::DisjointPairs => &pair.payee,
                            Recipients::Shared => &accounts[0].payee,
                        };
                        let mut tx =
                            TransactionBuilder::new(network_id, pair.payer.clone(), fee.clone())
                                .with_instructions([Transfer::asset_quantity(
                                    AssetId::of(principal.clone(), pair.payer.clone()),
                                    1_u32,
                                    payee.clone(),
                                )]);
                        tx.set_nonce(NonZeroU32::new(u32::try_from(index + 1)?).unwrap());
                        tx.set_ttl(Duration::from_secs(3600));
                        Ok(PreparedTransactionPayload::from_transaction(
                            &tx.try_sign(pair.signer.private_key())?,
                        ))
                    })
                    .collect()
            }));
        }
        let mut payments = Vec::with_capacity(total);
        for handle in workers_running {
            payments.extend(
                handle
                    .join()
                    .map_err(|_| eyre!("transfer signer panicked"))??,
            );
        }
        Ok(payments)
    })
}

enum CandidateRead {
    Retry(String, retries::Failure),
    Ready {
        candidate: Box<iroha::client::PreparedFinalityResponse>,
        fetch: Duration,
        preparation: Duration,
        ready: Instant,
    },
}

fn prepare_height(
    client: &iroha::blocking::Client,
    height: u64,
    scope: iroha_data_model::block::consensus::SumeragiRootScope,
    deadline: Instant,
) -> Result<CandidateRead> {
    let reader = client.with_request_deadline(deadline)?;
    let fetch_start = Instant::now();
    let response = match reader.client().read_sumeragi_finality_proof_response(
        NonZeroU64::new(height).ok_or_else(|| eyre!("zero proof height"))?,
        scope,
    ) {
        Ok(response) => response,
        Err(error) => {
            let failure =
                retries::Failure::new(retries::Stage::Fetch, &error, fetch_start, deadline);
            return Ok(CandidateRead::Retry(error.to_string(), failure));
        }
    };
    let prepare_start = Instant::now();
    let candidate = match response.prepare_next() {
        Ok(candidate) => candidate,
        // A peer may still be publishing this height. Preserve transport retries and fail
        // on invalid canonical proofs even when another worker already prepared a successor.
        Err(error)
            if matches!(
                error.downcast_ref::<iroha::Error>(),
                Some(iroha::Error::Decode { .. })
            ) || retries::activation_expired(&error, deadline) =>
        {
            let failure =
                retries::Failure::new(retries::Stage::Prepare, &error, fetch_start, deadline);
            return Ok(CandidateRead::Retry(error.to_string(), failure));
        }
        Err(error) => return Err(error).wrap_err("invalid certified transfer block"),
    };
    let ready = Instant::now();
    Ok(CandidateRead::Ready {
        candidate: Box::new(candidate),
        fetch: prepare_start - fetch_start,
        preparation: ready - prepare_start,
        ready,
    })
}

/// Admit proofs in order, time exact paid matches and retain only their decision summaries.
fn observe(
    clients: &[iroha::blocking::Client],
    verifier: &mut SumeragiFinalityVerifier,
    expected: &HashMap<TxHash, usize>,
    payments: &[PreparedTransactionPayload],
    start: Instant,
    deadline: Instant,
    decisions: &mut Vec<cadence::Decision>,
) -> Result<Vec<Outcome>> {
    let charged_asset = fee_asset();
    let mut completions = vec![Outcome::Missing; expected.len()];
    let mut remaining = expected.len();
    let mut known_height = verifier
        .authenticated_height()
        .ok_or_else(|| eyre!("missing authenticated starting height"))?;
    let mut height = known_height
        .checked_add(1)
        .ok_or_else(|| eyre!("starting height overflow"))?;
    let mut source = 0;
    let mut last_error = None;
    let mut diagnostics = retries::Observer::default();
    while remaining > 0 && Instant::now() < deadline {
        // A status height is only a hint for polling. Only verified consecutive proofs advance
        // the cursor or admit an outcome, even when switching to a different validator.
        let peer = source % clients.len();
        source += 1;
        let read_deadline = deadline.min(Instant::now() + Duration::from_secs(5));
        if known_height < height {
            let reader = clients[peer].with_request_deadline(read_deadline)?;
            let poll = Instant::now();
            let status = reader.client().get_sumeragi_status();
            diagnostics.status(
                poll.elapsed(),
                status.as_ref().err(),
                status.as_ref().is_ok_and(|s| s.applied_height < height),
            );
            match status {
                Ok(status) => known_height = known_height.max(status.applied_height),
                Err(error) => last_error = Some(error.to_string()),
            }
            if known_height < height {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        }
        let first = height;
        let scope = verifier.root_scope();
        let mut batch = retries::Batch::default();
        let mut expired_admission = None;
        let mut consumed = 0;
        ordered::visit(
            first,
            known_height,
            |requested| {
                let offset = usize::try_from(requested - first)?;
                let index = (peer + offset) % clients.len();
                let read = prepare_height(&clients[index], requested, scope, read_deadline);
                batch.record(offset, requested, index, &read);
                read
            },
            |read| {
                consumed += 1;
                let (candidate, fetch, preparation, ready) = match read {
                    CandidateRead::Retry(error, _) => {
                        last_error = Some(error);
                        thread::sleep(Duration::from_millis(10));
                        return Ok(false);
                    }
                    CandidateRead::Ready {
                        candidate,
                        fetch,
                        preparation,
                        ready,
                    } => (candidate, fetch, preparation, ready),
                };
                let admit_start = Instant::now();
                let (proof, verified) = match candidate.verify_next(verifier) {
                    Ok(pair) => pair,
                    // Both SDK deadline checks precede publication of the
                    // verifier prefix. Drop this candidate and its suffix.
                    // Only the outer loop can fetch the same height again,
                    // within the original observation limit.
                    Err(error) if retries::activation_expired(&error, read_deadline) => {
                        expired_admission = Some(retries::Failure::new(
                            retries::Stage::Admit,
                            &error,
                            admit_start,
                            read_deadline,
                        ));
                        last_error = Some(error.to_string());
                        return Ok(false);
                    }
                    Err(error) => {
                        return Err(error).wrap_err("invalid certified transfer successor");
                    }
                };
                let match_start = Instant::now();
                let before = remaining;
                let block = verified.block();
                let mut paid = 0;
                let mut scan_complete = true;
                for (input_index, entry) in block.network_entrypoints().enumerate() {
                    let TransactionEntrypoint::External(signed) = entry else {
                        continue;
                    };
                    let hash = signed.hash();
                    let Some(&offer) = expected.get(&hash) else {
                        continue;
                    };
                    // Iroha's canonical transaction hash excludes the authorization proof. Authenticate
                    // the independently signed offer as well as the certified input/result position.
                    ensure!(
                        signed.encode_versioned().as_slice() == payments[offer].as_bytes(),
                        "substituted signed transfer {hash}"
                    );
                    let (_, output) = block
                        .network_execution_output_at(u32::try_from(input_index)?)
                        .ok_or_else(|| eyre!("missing certified result for {hash}"))?;
                    ensure!(
                        completions[offer] == Outcome::Missing,
                        "duplicate certified transfer {hash}"
                    );
                    if output.result().is_err() {
                        remaining -= 1;
                        completions[offer] = Outcome::Rejected;
                        continue;
                    }
                    let fee = output
                        .result()
                        .nexus_fee_receipt()
                        .ok_or_else(|| eyre!("missing fee for paid transfer {hash}"))?;
                    ensure!(
                        fee.source_id == *hash.as_ref()
                            && fee.block_height == height
                            && fee.fee_asset_id == charged_asset
                            && fee.fee_amount == Quantity::one()
                            && fee.debit_source
                                == FeeDebitSource::Account(signed.authority().clone())
                            && fee.settlement == NexusFeeSettlementV1::Burn,
                        "unexpected certified fee outcome for {hash}"
                    );
                    // Matching a large authenticated block can itself cross the drain deadline.
                    let matched = Instant::now();
                    if matched >= deadline {
                        scan_complete = false;
                        break;
                    }
                    completions[offer] = Outcome::Applied(matched.duration_since(start));
                    remaining -= 1;
                    paid += 1;
                }
                let matching = match_start.elapsed();
                let count_start = Instant::now();
                let decision = cadence::Decision::capture(&proof, &verified, paid, scan_complete)?;
                let response_bytes = decision.response_bytes;
                decisions.push(decision);
                eprintln!(
                    "authenticated_height={height} observed_applied_height={known_height} signed_creation_ms={} observed_since_start_us={} block_inputs={} offered_matches={} successful_paid={paid} scan_complete={scan_complete} executed_wire_bytes={} proof_response_bytes={response_bytes} proof_fetch_us={} proof_verify_us={} match_signed_outcomes_us={} proof_prepare_us={} proof_wait_us={} proof_admit_us={} core_hash={} proof_accounting_us={}",
                    block.header().creation_time().as_millis(),
                    count_start.duration_since(start).as_micros(),
                    block.network_entrypoint_count(),
                    before - remaining,
                    proof.block_wire.len(),
                    fetch.as_micros(),
                    (preparation + (match_start - admit_start)).as_micros(),
                    matching.as_micros(),
                    preparation.as_micros(),
                    (admit_start - ready).as_micros(),
                    (match_start - admit_start).as_micros(),
                    verified.core_hash(),
                    count_start.elapsed().as_micros(),
                );
                height = height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("proof height overflow"))?;
                Ok(remaining > 0 && Instant::now() < deadline)
            },
        )?;
        if let Some(failure) = expired_admission {
            let offset = consumed - 1;
            batch.expired_admission(offset, height, (peer + offset) % clients.len(), failure);
        }
        diagnostics.complete(batch, consumed, known_height);
    }
    let _ = diagnostics.write_to(&mut std::io::stderr().lock(), start, height, remaining);
    if remaining > 0 {
        eprintln!(
            "unreconciled={remaining} next_height={height} last_transport_error={last_error:?}"
        );
    }
    Ok(completions)
}

/// Run one fixed schedule and evaluate its declared gate after authenticating the workload.
fn run(
    schedule: Schedule,
    pairs: usize,
    recipients: Recipients,
    profile: TransferProfile,
    measurement: Measurement,
) -> Result<()> {
    let (mut network_builder, accounts) = funded_network(pairs, schedule.offers(), profile)?;
    let phase_audit = measurement != Measurement::Windows;
    if phase_audit {
        network_builder = network_builder.with_config_layer(|layer| {
            layer
                .write(["logger", "format"], "json")
                .write(["logger", "filter"], PHASE_FILTER);
        });
    }
    let (network, runtime) = sandbox::start_network_blocking_or_skip(
        network_builder,
        "authenticated_paid_transfer_throughput",
    )?
    .ok_or_else(|| eyre!("four-validator transfer throughput benchmark could not start"))?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut decisions = Vec::new();
    let measured = (|| -> Result<()> {
        runtime.block_on(wait_for_applied_height(&network, 1))?;
        runtime.block_on(connectivity::wait(&network, &http))?;
        let (wire, signed_pins) = pins(&network)?;
        let mut verifier = verifier(&wire, &signed_pins)?;
        let clients: Vec<_> = network
            .validators()
            .iter()
            .map(|peer| peer.client())
            .collect();
        ensure!(clients.len() == 4);
        let genesis = clients[0]
            .client()
            .get_sumeragi_finality_proof(NonZeroU64::MIN, verifier.root_scope())?;
        verifier.verify(&genesis)?;
        let expected_admission = funding_admission(pairs);
        let default_admission = AccountAdmissionPolicy::default();
        ensure!(
            committed_admission(&clients[0], profile)? == expected_admission,
            "genesis did not install the expected account admission policy"
        );
        if expected_admission != default_admission {
            // Alice holds CanSetParameters and her fee balance was funded at genesis.
            // Close setup in its own certified block before sampling either the supply or the clock.
            let restore = TransactionBuilder::new(
                network.network_id(),
                ALICE_ID.clone(),
                FeePaymentIntent::authority(
                    vec![FeeChargeLimit::new(
                        FeeChargeKind::Nexus,
                        fee_asset(),
                        Quantity::one(),
                    )],
                    None,
                ),
            )
            .with_instructions([SetParameter::new(Parameter::Custom(
                default_admission.clone().into_custom_parameter(),
            ))])
            .try_sign(iroha_test_samples::ALICE_KEYPAIR.private_key())?;
            clients[0].submit_transaction_and_wait(&restore)?;
            runtime.block_on(wait_for_applied_height(&network, 2))?;
            let proof = clients[0]
                .client()
                .get_sumeragi_finality_proof(NonZeroU64::new(2).unwrap(), verifier.root_scope())?;
            let verified = verifier.verify(&proof)?;
            let block = verified.block();
            ensure!(
                matches!(block.network_entrypoint_at(0), Some(TransactionEntrypoint::External(actual)) if actual.encode_versioned() == restore.encode_versioned())
                    && block.network_entrypoint_count() == 1
                    && block
                        .network_execution_output_at(0)
                        .is_some_and(|(_, output)| {
                            let result = output.result();
                            result.is_ok()
                                && result.nexus_fee_receipt().is_some_and(|fee| {
                                    fee.source_id == *restore.hash().as_ref()
                                        && fee.fee_asset_id == fee_asset()
                                        && fee.fee_amount == Quantity::one()
                                        && fee.settlement == NexusFeeSettlementV1::Burn
                                })
                        }),
                "the closing setup block must contain the applied signed admission-policy restoration"
            );
            decisions.push(cadence::Decision::capture(&proof, &verified, 0, true)?);
        }
        for client in &clients {
            ensure!(
                committed_admission(client, profile)? == default_admission,
                "the measured workload requires ordinary account admission on every validator"
            );
        }
        let reader = &network.validators()[0];
        let initial = accounts
            .iter()
            .map(|pair| holdings(reader, pair))
            .collect::<Result<Vec<_>>>()?;
        let initial_fee_supply = clients[0]
            .client()
            .query_single(FindAssetDefinitionById::new(fee_asset()))?
            .total_quantity()
            .clone();
        let payments = offers(&network, &accounts, recipients, schedule.offers())?;
        let mut expected = HashMap::with_capacity(payments.len());
        let mut manifest = Sha256::new();
        for (index, payment) in payments.iter().enumerate() {
            let hash = payment.hash();
            ensure!(
                expected.insert(hash, index).is_none(),
                "duplicate scheduled transfer"
            );
            manifest.update(hash.as_ref());
            manifest.update(Sha256::digest(payment.as_bytes()));
        }
        eprintln!(
            "network={} workload={recipients:?} pairs={pairs} offer_tps={} warmup_s={} steady_windows={}x{}s unique_offers={} ordered_offer_sha256={} max_inputs={} cadence_ms={}",
            network.network_id(),
            schedule.offer_tps,
            schedule.warmup_secs,
            schedule.windows,
            schedule.window_secs,
            expected.len(),
            hex::encode(manifest.finalize()),
            profile.inputs,
            profile.cadence_ms
        );
        runtime.block_on(connectivity::wait(&network, &http))?;
        let start = Instant::now() + Duration::from_millis(200);
        let deadline = start + schedule.observation_limit();
        let senders = clients
            .iter()
            .map(|client| client.with_request_deadline(deadline))
            .collect::<Result<Vec<_>>>()?;
        let mut workload = || {
            thread::scope(|scope| -> Result<_> {
                let sender = scope.spawn(|| {
                    dispatch::Dispatch {
                        schedule,
                        peers: senders.len(),
                        payments: payments.len(),
                        start,
                        deadline,
                    }
                    .run(&runtime, |peer, range| {
                        senders[peer]
                            .account_client()
                            .submit_prepared_transaction_payload_batch(&payments[range])
                    })
                });
                let completions = observe(
                    &clients,
                    &mut verifier,
                    &expected,
                    &payments,
                    start,
                    deadline,
                    &mut decisions,
                );
                let acknowledged = sender
                    .join()
                    .map_err(|_| eyre!("submit workers panicked"))?;
                Ok((completions?, acknowledged))
            })
        };
        let (outcome, clock_steady) = if phase_audit {
            sampling::during(&network, &runtime, &clients, start, workload)
        } else {
            (workload(), true)
        };
        let (completions, (dispatched, acknowledged, partial_acks)) = outcome?;
        let report = schedule.report(&completions).map_err(|e| eyre!(e))?;
        // The schedules here count well under u32::MAX, so both conversions to f64 are exact;
        // a larger count is an error, not a rounded rate.
        let steady_applied = u32::try_from(report.buckets.iter().sum::<usize>())?;
        let steady_secs = u32::try_from(schedule.window_secs * schedule.windows)?;
        let steady_tps = f64::from(steady_applied) / f64::from(steady_secs);
        eprintln!(
            "warmup_arrivals_committed_per_window={:?} steady_arrivals_committed_per_window={:?} steady_arrivals_committed_in_drain={}",
            report.warmup_arrivals_per_window,
            report.steady_arrivals_per_window,
            report.steady_arrivals_in_drain
        );
        eprintln!(
            "partial_batch_ingress_acknowledged={} partial_batch_acknowledged_per_window={:?}",
            partial_acks.total, partial_acks.per_window
        );
        eprintln!(
            "scheduled_to_authenticated_p50={:?} scheduled_to_authenticated_p90={:?} scheduled_to_authenticated_p99={:?} scheduled_to_authenticated_max={:?} missing_latency=infinite window_and_latency_gate_passed={}",
            report.p50,
            report.p90,
            report.p99,
            report.maximum,
            dispatched.total == expected.len() && report.passes(schedule)
        );
        eprintln!(
            "dispatched={} full_batch_ingress_acknowledged={} dispatched_per_window={:?} full_batch_acknowledged_per_window={:?} authenticated_success={} authenticated_rejected={} missing={} steady_committed_tps={steady_tps:.2} committed_per_window={:?} scheduled_to_authenticated_p95={:?} steady_arrivals_applied={} missing_per_arrival_window={:?}",
            dispatched.total,
            acknowledged.total,
            dispatched.per_window,
            acknowledged.per_window,
            expected.len() - report.missing - report.rejected,
            report.rejected,
            report.missing,
            report.buckets,
            report.p95,
            report.steady_arrivals_applied,
            report.missing_per_arrival_window
        );
        if report.missing == 0 && report.rejected == 0 {
            // Wait for the final verified height on every peer before comparing State.
            // These queries run after the last measured timestamp.
            runtime.block_on(wait_for_applied_height(
                &network,
                verifier
                    .authenticated_height()
                    .ok_or_else(|| eyre!("missing verified tip"))?,
            ))?;
            for (index, pair) in accounts.iter().enumerate() {
                let expected =
                    expected_holdings(&initial[index], index, pairs, payments.len(), recipients)?;
                for (peer_index, peer) in network.validators().iter().enumerate() {
                    ensure!(
                        holdings(peer, pair)? == expected,
                        "unexpected final balances for pair {index} on validator {peer_index}"
                    );
                }
            }
            let expected_supply =
                initial_fee_supply.checked_sub(&Quantity::from(u64::try_from(payments.len())?))?;
            for client in &clients {
                ensure!(
                    client
                        .client()
                        .query_single(FindAssetDefinitionById::new(fee_asset()))?
                        .total_quantity()
                        == &expected_supply,
                    "unexpected fee supply after authenticated payments"
                );
            }
        }
        if measurement == Measurement::Consecutive {
            ensure!(
                clock_steady,
                "the host's wall clock was set back during the run, so its lags prove nothing"
            );
            ensure!(
                dispatched.total == expected.len() && report.missing == 0 && report.rejected == 0,
                "incomplete paid workload: dispatched={} expected={} missing={} rejected={}",
                dispatched.total,
                expected.len(),
                report.missing,
                report.rejected
            );
        } else {
            ensure!(
                dispatched.total == expected.len() && report.passes(schedule),
                "paid transfer throughput gate failed: target={} TPS in each {}s window and p95 <= {:?}",
                schedule.target_tps,
                schedule.window_secs,
                schedule.latency_limit
            );
        }
        Ok(())
    })();
    // Run even on a throughput or reconciliation failure, before the test network removes logs.
    let measured = if phase_audit {
        let qualify = measurement == Measurement::Consecutive;
        let audit = cadence::report(
            &network,
            &decisions,
            profile.inputs == ONE_SECOND.inputs,
            qualify,
        );
        if qualify {
            eprintln!(
                "consecutive_paid_height_gate_passed={} warmup_heights={} required_heights={} paid_per_height={}",
                measured.is_ok() && audit.is_ok(),
                cadence::WARMUP,
                cadence::HEIGHTS,
                ONE_SECOND.inputs
            );
        }
        measured.and(audit)
    } else {
        measured
    };
    eprintln!(
        "terminal_validator_transport={:?}",
        runtime.block_on(connectivity::snapshot(&network, &http))
    );
    if measured.is_err() {
        // Preserve the original gate result. Collect the peers' own round, lock,
        // signer and halt observations before their temporary processes disappear.
        for peer in network.validators() {
            let queue = sampling::queue(&peer.client(), Instant::now() + Duration::from_secs(2));
            match queue {
                Ok(q) => eprintln!(
                    "validator={} terminal_queue_depth={} capacity={} retained_bytes={} max_retained_bytes={} saturated_by_count={} saturated_by_bytes={} saturated_by_age={}",
                    peer.mnemonic(),
                    q.tx_queue_depth,
                    q.tx_queue_capacity,
                    q.tx_queue_retained_bytes,
                    q.tx_queue_max_retained_bytes,
                    q.tx_queue_saturated_by_count,
                    q.tx_queue_saturated_by_bytes,
                    q.tx_queue_saturated_by_age,
                ),
                Err(error) => {
                    eprintln!("validator={} terminal_queue_error={error}", peer.mnemonic())
                }
            }
            let read = peer
                .client()
                .with_request_deadline(Instant::now() + Duration::from_secs(2))
                .and_then(|client| client.client().get_sumeragi_status());
            match read {
                Ok(status) => eprintln!(
                    "validator={} terminal_sumeragi_status={status:?}",
                    peer.mnemonic()
                ),
                Err(error) => eprintln!(
                    "validator={} terminal_status_error={error}",
                    peer.mnemonic()
                ),
            }
        }
    }
    runtime.block_on(network.shutdown_and_release());
    measured
}

/// The daemon renders parsed directives and parses the resulting filter again.
#[test]
fn phase_filter_survives_logger_configuration() {
    use iroha_config::logger::Directives;

    let filter = PHASE_FILTER.parse::<Directives>().unwrap();
    assert_eq!(filter.to_string().parse::<Directives>().unwrap(), filter);
}

#[test]
fn transfer_storage_budget_covers_the_schedule_and_retains_the_smoke_floor() -> Result<()> {
    assert_eq!(transfer_storage_budget(52)?, NATIVE_PAYMENT_STORAGE_BYTES);
    assert_eq!(transfer_storage_budget(714_000)?, 11_698_176_000);
    assert_eq!(CONSECUTIVE_LOAD.offers(), 2_640_000);
    assert_eq!(
        transfer_storage_budget(CONSECUTIVE_LOAD.offers())?,
        43_253_760_000
    );
    if let Ok(too_many) = usize::try_from(i64::MAX) {
        assert!(transfer_storage_budget(too_many).is_err());
    }
    Ok(())
}

#[test]
fn qualified_funding_genesis_applies_every_payer_and_payee_mint() -> Result<()> {
    check_funding_genesis(SHORT, QUALIFICATION, 10, 10)?;
    check_funding_genesis(ONE_SECOND, ONE_SECOND_LOAD, 12, 9)?;
    check_funding_genesis(ONE_SECOND, CONSECUTIVE_LOAD, 12, 9)
}

/// Check every peer's local bounds and the signed funding for the complete offer schedule.
fn check_funding_genesis(
    profile: TransferProfile,
    schedule: Schedule,
    poll_ms: i64,
    resend_ticks: i64,
) -> Result<()> {
    use std::collections::BTreeSet;

    use iroha_data_model::{isi::InstructionBox, transaction::Executable};

    assert_eq!(funding_admission(4), AccountAdmissionPolicy::default());
    let pairs = 128;
    let offers = schedule.offers();
    let (network, accounts) = funded_network(pairs, offers, profile)?;
    let network = network.build();
    assert_eq!(
        network.block_cadence(),
        Duration::from_millis(profile.cadence_ms)
    );
    for peer in network.validators() {
        let configured = network
            .config_layers_for_peer(peer)
            .filter_map(|layer| {
                layer
                    .get("nexus")?
                    .get("storage")?
                    .get("local_budget_bytes")?
                    .as_integer()
            })
            .last();
        assert_eq!(configured, Some(transfer_storage_budget(offers)?));
        for (key, expected) in [
            ("transaction_gossip_period_ms", poll_ms),
            ("transaction_gossip_resend_ticks", resend_ticks),
            ("transaction_gossip_public_target_reshuffle_ms", 100),
            ("transaction_gossip_restricted_target_reshuffle_ms", 100),
        ] {
            let configured = network
                .config_layers_for_peer(peer)
                .filter_map(|layer| layer.get("network")?.get(key)?.as_integer())
                .last();
            assert_eq!(configured, Some(expected), "network.{key}");
        }
        let (capacity, bytes, torii): (i64, i64, Option<i64>) =
            if profile.inputs == ONE_SECOND.inputs {
                (493_000, 4_038_656_000, Some(43_253_760))
            } else {
                (32_768, 256 * 1024 * 1024, None)
            };
        let limit = network
            .config_layers_for_peer(peer)
            .filter_map(|layer| layer.get("torii")?.get("max_content_len")?.as_integer())
            .last();
        assert_eq!(limit, torii, "Torii override only for full-size proofs");
        for (key, expected) in [
            ("capacity", capacity),
            ("capacity_per_user", 32_768),
            ("max_retained_bytes", bytes),
        ] {
            let configured = network
                .config_layers_for_peer(peer)
                .filter_map(|layer| layer.get("queue")?.get(key)?.as_integer())
                .last();
            assert_eq!(configured, Some(expected), "queue.{key}");
        }
        for (key, expected) in [
            ("transaction_history_bytes", 2 * 1024 * 1024 * 1024),
            ("blocks_in_memory", 64),
        ] {
            let configured = network
                .config_layers_for_peer(peer)
                .filter_map(|layer| layer.get("kura")?.get(key)?.as_integer())
                .last();
            assert_eq!(configured, Some(expected), "kura.{key}");
        }
    }
    let genesis = network.genesis().0;
    let (wire, selected) = pins(&network)?;
    let authenticated = authenticate_signed_genesis_v1(&wire, &selected)?;
    ensure!(authenticated.block().hash() == genesis.hash());
    ensure!(genesis.has_results() && genesis.output_results().all(|row| row.is_ok()));
    let balance = u32::try_from(offers.div_ceil(pairs))?;
    let mut required: BTreeSet<InstructionBox> = BTreeSet::new();
    for pair in accounts {
        for definition in [fee_asset(), principal()] {
            required.insert(
                Mint::asset_quantity(balance, AssetId::of(definition, pair.payer.clone())).into(),
            );
        }
        required.insert(Mint::asset_quantity(1_u32, AssetId::of(principal(), pair.payee)).into());
    }
    ensure!(required.len() == 3 * pairs);
    for (index, entry) in genesis.network_entrypoints().enumerate() {
        ensure!(
            genesis
                .network_execution_output_at(u32::try_from(index)?)
                .is_some()
        );
        let TransactionEntrypoint::External(transaction) = entry else {
            return Err(eyre!("funding requires signed genesis inputs"));
        };
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions.iter() {
            required.remove(instruction);
        }
    }
    ensure!(required.is_empty(), "missing signed benchmark funding mint");
    Ok(())
}

#[test]
#[ignore = "four real validator processes; end-to-end diagnostics"]
fn four_validator_transfer_throughput_smoke() -> Result<()> {
    run(
        Schedule {
            offer_tps: 4,
            target_tps: 1,
            warmup_secs: 3,
            window_secs: 5,
            windows: 2,
            latency_limit: Duration::from_secs(8),
        },
        4,
        Recipients::DisjointPairs,
        SHORT,
        Measurement::Windows,
    )
}

#[test]
#[ignore = "four validators at one percent of qualification load"]
fn disjoint_pairs_diagnostic() -> Result<()> {
    run(
        DIAGNOSTIC,
        128,
        Recipients::DisjointPairs,
        SHORT,
        Measurement::Diagnostic,
    )
}

#[test]
#[ignore = "four validators at one percent of qualification load with a shared recipient"]
fn shared_recipient_diagnostic() -> Result<()> {
    run(
        DIAGNOSTIC,
        128,
        Recipients::Shared,
        SHORT,
        Measurement::Diagnostic,
    )
}

#[test]
#[ignore = "sustained release qualification: 20,000 independently signed paid transfers per second"]
fn disjoint_pairs_20000_committed_tps() -> Result<()> {
    run(
        QUALIFICATION,
        128,
        Recipients::DisjointPairs,
        SHORT,
        Measurement::Windows,
    )
}

#[test]
#[ignore = "sustained release qualification with a shared destination balance"]
fn shared_recipient_20000_committed_tps() -> Result<()> {
    run(
        QUALIFICATION,
        128,
        Recipients::Shared,
        SHORT,
        Measurement::Windows,
    )
}

#[test]
#[ignore = "full-load shared-recipient phase diagnostic on four release validators"]
fn shared_recipient_full_load_phase_diagnostic() -> Result<()> {
    run(
        QUALIFICATION,
        128,
        Recipients::Shared,
        SHORT,
        Measurement::Diagnostic,
    )
}

#[test]
#[ignore = "four-validator diagnostic at 20,000 paid transfers/s with one-second blocks"]
fn disjoint_pairs_one_second_full_load_diagnostic() -> Result<()> {
    run(
        ONE_SECOND_LOAD,
        128,
        Recipients::DisjointPairs,
        ONE_SECOND,
        Measurement::Diagnostic,
    )
}

#[test]
#[ignore = "four-validator shared-recipient diagnostic at 20,000 transfers/s with one-second blocks"]
fn shared_recipient_one_second_full_load_diagnostic() -> Result<()> {
    run(
        ONE_SECOND_LOAD,
        128,
        Recipients::Shared,
        ONE_SECOND,
        Measurement::Diagnostic,
    )
}

/// Independent height gate with 128 separately funded payer/recipient pairs.
#[test]
#[ignore = "four release validators, 100 consecutive full paid blocks"]
fn disjoint_pairs_one_second_consecutive_heights() -> Result<()> {
    run(
        CONSECUTIVE_LOAD,
        128,
        Recipients::DisjointPairs,
        ONE_SECOND,
        Measurement::Consecutive,
    )
}

/// Repeat the identical gate with all credits touching one recipient.
#[test]
#[ignore = "four release validators, 100 consecutive full paid blocks to a shared recipient"]
fn shared_recipient_one_second_consecutive_heights() -> Result<()> {
    run(
        CONSECUTIVE_LOAD,
        128,
        Recipients::Shared,
        ONE_SECOND,
        Measurement::Consecutive,
    )
}

#[test]
fn balances_follow_round_robin_debits_and_actual_recipient_shape() -> Result<()> {
    let start = Holdings {
        payer_principal: 5u32.into(),
        payer_fee: 3u32.into(),
        payee_principal: 1u32.into(),
    };
    for (index, principal_left, fees_left, disjoint_credit, shared_credit) in [
        (0, 2u32, 0u32, 4u32, 9u32),
        (1, 2, 0, 4, 1),
        (2, 3, 1, 3, 1),
    ] {
        for (shape, payee_total) in [
            (Recipients::DisjointPairs, disjoint_credit),
            (Recipients::Shared, shared_credit),
        ] {
            let expected = Holdings {
                payer_principal: Quantity::from(principal_left),
                payer_fee: Quantity::from(fees_left),
                payee_principal: Quantity::from(payee_total),
            };
            assert_eq!(expected_holdings(&start, index, 3, 8, shape)?, expected);
        }
    }
    Ok(())
}
