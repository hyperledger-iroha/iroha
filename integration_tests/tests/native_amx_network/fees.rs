//! Reconcile every paid carrier with authenticated fee-account balances and burned supply.

use super::*;
use iroha::query::QueryError;
use iroha_data_model::{
    asset::AssetValue,
    block::consensus::NexusFeeSettlementV1,
    isi::sumeragi_amx::PrepareAmxV1,
    nexus::FeeDebitSource,
    query::{asset::FindAssetDefinitionById, error::QueryExecutionFail},
    sumeragi_amx::AmxRecordV1,
    transaction::Executable,
};
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

// Progress is returned only after the newer cut and every carrier through it have
// been independently authenticated. It is never inferred from a transport error.
#[derive(Debug, PartialEq, Eq)]
pub enum FeeCut {
    Exact,
    Advanced { observed: u64 },
}

// A concurrent finality read can reserve the entire fanout pool. Other
// query_capacity_exceeded responses include permanent size refusals.
const FANOUT_BUSY: &str = "cross-dataspace query fanout memory capacity is exhausted";

/// Retry only the two temporary admission refusals. Singular queries retain
/// the validated envelope but no headers. Re-sign each read after one second
/// without renewing the caller's deadline or reacquiring its certified cut.
pub(crate) async fn read_definition_until<T, F, Fut>(
    deadline: tokio::time::Instant,
    mut read: F,
) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = iroha::client::QueryResult<T>>,
{
    use tokio::time::Instant;
    let mut last = None;
    while Instant::now() < deadline {
        match tokio::time::timeout_at(deadline, read()).await {
            Ok(Ok(value)) if Instant::now() < deadline => return Ok(value),
            Ok(Err(error))
                if matches!(&error,
                    QueryError::Http { status, code, message }
                        if *status == reqwest::StatusCode::TOO_MANY_REQUESTS
                            && ((code == "query_validation_failed"
                                && message == &QueryExecutionFail::CapacityLimit.to_string())
                                || (code == "query_capacity_exceeded" && message == FANOUT_BUSY))
                ) =>
            {
                let wake = Instant::now() + Duration::from_secs(1);
                // A request cannot begin at the deadline. Preserve the actual
                // refusal immediately if another full interval will not fit.
                if wake >= deadline {
                    return Err(error.into());
                }
                last = Some(error);
                tokio::time::sleep_until(wake).await;
            }
            Ok(Err(error)) => return Err(error.into()),
            Ok(Ok(_)) | Err(_) => break,
        }
    }
    const EXHAUSTED: &str = "fee definition read deadline elapsed";
    Err(match last {
        Some(error) => eyre::Report::from(error).wrap_err(EXHAUSTED),
        None => eyre!(EXHAUSTED),
    })
}

// ExactPrepare has no top-ups. Each signer must still have its entire H1
// balance at its only debit. The signed schedule charges one base unit, one
// for the single instruction, one per gas unit and nothing per byte.
fn check_exact_bank_charge(
    before: &Quantity,
    funded: u32,
    successful: bool,
    gas: u64,
    charged: &Quantity,
) -> Result<()> {
    ensure!(
        successful,
        "rejected carrier charged an exact-funded bank signer"
    );
    ensure!(
        before == &Quantity::from(funded),
        "duplicate bank signer charge"
    );
    let expected = Quantity::from(gas).checked_add(&Quantity::from(2_u32))?;
    ensure!(
        charged == &expected,
        "bank charge differs from the signed schedule"
    );
    Ok(())
}

pub async fn audit(root: &Root, height: u64, deadline: tokio::time::Instant) -> Result<FeeCut> {
    ensure!(
        (2..=128).contains(&height),
        "fee audit exceeded the fixture's finite history bound"
    );
    Box::pin(tokio::time::timeout_at(deadline, async {
        let cut = world_cut(root, height).await?;
        let observed = cut.attestation.body.finality_proof.block_header.height().get();
        ensure!(
            observed >= height && observed <= 128,
            "fee audit root {} requires the exact quiescent certified tip: expected {height}, observed {observed}",
            root.index
        );
        // Acquire the preimage next to its cut, after waiting for applied State
        // and before the potentially long finality walk. Only an exact match
        // against the independently authenticated World is evidence.
        let reader = root
            .client(&genesis_key(root.index))
            .with_request_deadline(deadline.into_std())?;
        let definition = read_definition_until(deadline, || {
            reader.account_client().query_single(FindAssetDefinitionById::new(fee_asset()))
        }).await?;
        let mut verifier = root.verifier()?;
        let mut balances = BTreeMap::from([
            (
                account(&genesis_key(root.index)),
                Quantity::from(1_000_000_u32),
            ),
            (account(&relay(root.index)), Quantity::from(root.fees.primary_funding())),
        ]);
        let initial_supply = if root.index == 0 {
            // The one real H2 bootstrap transfer establishes the successor needed
            // by bank genesis. It conserves supply and precedes every AMX carrier.
            balances.insert(account(&genesis_key(0)), Quantity::from(999_999_u32));
            balances.insert(account(&relay(0)), Quantity::from(1_000_001_u32));
            2_000_000_u32
        } else {
            balances.insert(account(&recovery(root.index)), Quantity::from(root.fees.recovery_funding()));
            for bank in 0..2 {
                balances.insert(account(&payer(bank)), Quantity::from(1_000_000_u32));
            }
            3_000_000_u32 + root.fees.primary_funding() + root.fees.recovery_funding()
        };
        let mut burned = Quantity::zero();
        let mut tip = None;
        let mut prepared = None;
        let mut settled = None;
        for next in verifier.authenticated_height().unwrap_or(0) + 1..=observed {
            let proof = if next == observed {
                cut.attestation.body.finality_proof.clone()
            } else {
                finality_proof(root.client(&genesis_key(root.index)).client(), next, root.scope)
                    .await?
            };
            let block = verifier.verify(&proof)?;
            if next > 1 {
                ensure!(block.block().network_entrypoints().next().is_some(),
                    "unexpected empty block in the paid exchange");
                for (index, input) in block.block().network_entrypoints().enumerate() {
                    let TransactionEntrypoint::External(signed) = input else {
                        return Err(eyre!(
                            "fixture fee audit encountered an unexpected network input"
                        ));
                    };
                    ensure!(
                        signed.fee_payment_intent() == &fee_intent(),
                        "every fixture carrier must authorize exactly the Nexus-only fee profile"
                    );
                    let original = proofs::evidence(block.block(), index.try_into()?)?;
                    block.verify_transaction_execution(&root.network.network_id(), &original)?;
                    // A late carrier may arrive between the first observed settlement
                    // and this final cut. Count only executed phases, but charge every
                    // carrier's fee below, including any rejected retry.
                    if root.index != 0 && original.output.result().is_ok()
                        && let Executable::Instructions(instructions) = signed.instructions()
                    {
                        for instruction in instructions {
                            if let Some(prepare) = instruction.as_any().downcast_ref::<PrepareAmxV1>() {
                                ensure!(signed.authority() == &account(&relay(root.index)));
                                ensure!(prepared.is_none(), "duplicate successful bank Prepare");
                                prepared = Some(prepare.transaction.id()?);
                            } else if let Some(settle) = instruction.as_any().downcast_ref::<SettleAmxV1>() {
                                ensure!(signed.authority() == &account(&recovery(root.index)));
                                ensure!(settled.is_none(), "duplicate successful bank Settle");
                                let AmxRecordV1::Decision(decision) = &settle.decision.record else {
                                    return Err(eyre!("bank settlement has no Decision"));
                                };
                                settled = Some((decision.tx, decision.outcome));
                            }
                        }
                    }
                    let fee = original
                        .output
                        .result()
                        .nexus_fee_receipt()
                        .ok_or_else(|| {
                            eyre!("finalized fixture carrier lacks its typed fee receipt at {next}")
                        })?;
                    fee.validate_for_network_input(&original.entrypoint, next)
                        .map_err(|error| eyre!(error))?;
                    ensure!(
                        fee.fee_asset_id == fee_asset()
                            && fee.dataspace_id == root.scope.dataspace_id()
                            && fee.settlement == NexusFeeSettlementV1::Burn
                            && !fee.fee_amount.is_zero()
                            && fee.debit_source == FeeDebitSource::Account(signed.authority().clone())
                    );
                    let FeeDebitSource::Account(owner) = &fee.debit_source else {
                        return Err(eyre!("fixture unexpectedly charged a sponsor vault"));
                    };
                    if root.index != 0 && owner == &account(&recovery(root.index)) {
                        ensure!(matches!(signed.instructions(), Executable::Instructions(isi)
                            if isi.len() == 1 && isi[0].as_any().is::<SettleAmxV1>()),
                            "the private recovery balance must pay only for settlement in this campaign");
                    }
                    let balance = balances
                        .get_mut(owner)
                        .ok_or_else(|| eyre!("fee receipt debits an unseeded fixture account"))?;
                    if matches!(root.fees, BankFeeProfile::ExactPrepare) {
                        let primary = owner == &account(&relay(root.index));
                        if primary || owner == &account(&recovery(root.index)) {
                            let Executable::Instructions(isi) = signed.instructions() else {
                                return Err(eyre!("bank signer must pay for one AMX instruction"));
                            };
                            ensure!(isi.len() == 1);
                            let funded = if primary {
                                ensure!(isi[0].as_any().is::<PrepareAmxV1>());
                                root.fees.primary_funding()
                            } else {
                                // The recovery account check above already requires Settle.
                                root.fees.recovery_funding()
                            };
                            let gas = iroha_core::gas::meter_instructions(
                                isi.as_ref(),
                                &iroha_core::gas::DEFAULT_ZK_GAS,
                            ).map_err(|e| eyre!("bank carrier metering failed: {e:?}"))?;
                            check_exact_bank_charge(
                                balance, funded, original.output.result().is_ok(), gas, &fee.fee_amount,
                            )?;
                        }
                    }
                    *balance = balance.checked_sub(&fee.fee_amount)?;
                    burned = burned.checked_add(&fee.fee_amount)?;
                }
            }
            tip = Some(block);
        }
        ensure!(
            !burned.is_zero(),
            "actual service acceptance must pay positive fees"
        );
        let tip = tip.ok_or_else(|| eyre!("missing final authenticated fee cut"))?;
        let world = cut.world_snapshot.authenticate(&tip)?;
        ensure!(
            world.schema_hash()
                == iroha_core::state::State::native_world_schema_hash_v1().map_err(|e| eyre!(e))?
        );
        if observed > height {
            // This verified successor may have consumed an already-authorized relay
            // carrier after status polling selected the prior cut.
            // A later exact audit rechecks the entire history, supply and balances.
            return Ok(FeeCut::Advanced { observed });
        }
        world.verify_table_value("world.asset_definitions", &fee_asset(), &definition)?;
        ensure!(
            definition.total_quantity() == &Quantity::from(initial_supply).checked_sub(&burned)?,
            "authenticated fee supply must equal genesis supply minus every typed Nexus burn"
        );
        let scope = if root.index == 0 {
            AssetBalanceScope::Global
        } else {
            AssetBalanceScope::Dataspace(DATASPACES[root.index - 1])
        };
        let mut accounts = Vec::new();
        if matches!(root.fees, BankFeeProfile::ExactPrepare) {
            let remaining = &balances[&account(&recovery(root.index))];
            ensure!(
                prepared.is_some() && settled.is_some()
                    && balances[&account(&relay(root.index))].is_zero()
                    && !remaining.is_zero()
                    && remaining < &Quantity::from(root.fees.recovery_funding()),
                "settlement must spend the independent recovery balance after Prepare exhausts its own"
            );
        }
        for (owner, amount) in balances {
            let asset = AssetId::with_scope(fee_asset(), owner, scope);
            if amount.is_zero() {
                world.verify_asset_absent(&asset)?;
            } else {
                world.verify_table_value("world.assets", &asset, &AssetValue::new(amount))?;
            }
            accounts.push(asset);
        }
        if let Some(bank) = root.index.checked_sub(1) {
            let principal = read_definition_until(deadline, || {
                reader.account_client().query_single(FindAssetDefinitionById::new(currency(bank)))
            }).await?;
            world.verify_table_value("world.asset_definitions", &currency(bank), &principal)?;
            ensure!(principal.total_quantity() == &Quantity::from(PRINCIPAL),
                "bank principal supply changed during settlement");
            // A silent participant can hold Abort before Prepare. The read-role
            // fixture has neither phase. Commit always needs its exact Prepare.
            let moved = match (prepared, settled) {
                (None, None) => 0,
                (p, Some((tx, AmxOutcomeV1::Abort))) if p.is_none_or(|id| id == tx) => 0,
                (Some(id), Some((tx, AmxOutcomeV1::Commit))) if id == tx => LEG_AMOUNTS[bank],
                _ => return Err(eyre!("bank phases do not close the same obligation")),
            };
            for (owner, units) in [(payer(bank), PRINCIPAL - moved), (payer(1 - bank), moved)] {
                let asset = AssetId::with_scope(currency(bank), account(&owner), scope);
                if units == 0 {
                    world.verify_asset_absent(&asset)?;
                } else {
                    world.verify_table_value("world.assets", &asset, &AssetValue::new(Quantity::from(units)))?;
                }
                accounts.push(asset);
            }
        }
        // No residual custody or extra holder may accompany the authenticated balances.
        world.verify_table_keys_within("world.assets", &accounts)?;
        Ok(FeeCut::Exact)
    }))
    .await
    .map_err(|_| eyre!("fee audit deadline exceeded for root {} at expected height {height}", root.index))?
}

/// Bound on waiting out a node's transient complete-World refusals for one read.
const WORLD_CUT_READ_BOUND: Duration = Duration::from_secs(60);

// Reuse the existing signed full-ledger read owner. Only its complete World hash
// preimages are needed; neither the HTTP publisher nor its reported tip grants
// finality authority. The fixture deliberately grants this read capability in genesis.
//
// Only an active committee member signs a cut: a peer that a rotation left
// outside the committee, or that abstains, answers 503 (`not_active`). After a
// 4→7→4 rotation the signing committee can consist of the supplementary
// committee validators alone. A node also answers 429 while its bounded
// complete-World capacity is in use, and 503 while it cannot capture one
// consistent cut in time. Attempts therefore ask every original and
// supplementary validator of the root in turn and wait only after every one
// refused, inside one finite bound. Every attempt is a fresh signed request
// with its own nonce and challenge, and every cut is verified independently of
// the peer that served it.
/// Read a challenged World cut at or beyond the requested height.
/// Callers independently authenticate the selected cut against signed genesis.
pub async fn world_cut(root: &Root, minimum_height: u64) -> Result<NativeResourceNamesStateV1> {
    let validators = root
        .network
        .validators()
        .iter()
        .chain(root.network.committee_validators())
        .collect::<Vec<_>>();
    let cut = read_world_cut(validators.len(), minimum_height, |index| {
        world_cut_once(root, validators[index])
    })
    .await?;
    Ok(*cut)
}

// Committed block status can lead applied State publication on any peer. A
// lower attested height only schedules a fresh read. Callers must independently
// verify the selected cut and decide whether a newer height is admissible.
async fn read_world_cut<T, F, Fut>(validators: usize, minimum_height: u64, mut read: F) -> Result<T>
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = Result<WorldCutReadV1<T>>>,
{
    use tokio::time::{Instant, timeout_at};
    ensure!(validators != 0, "fee World cut needs a validator");
    let deadline = Instant::now() + WORLD_CUT_READ_BOUND;
    let unavailable = |reason: &str| {
        eyre!(
            "fee World cut unavailable at or above height {minimum_height} within {WORLD_CUT_READ_BOUND:?}: {reason}"
        )
    };
    let mut next = 0_usize;
    let mut last = "no completed read".to_owned();
    loop {
        ensure!(Instant::now() < deadline, unavailable(&last));
        let result = timeout_at(deadline, read(next))
            .await
            .map_err(|_| unavailable(&last))?;
        let (reason, retry_after) = match result {
            Ok(WorldCutReadV1::Cut { height, value }) => {
                if height >= minimum_height {
                    ensure!(Instant::now() < deadline, unavailable("late World cut"));
                    return Ok(value);
                }
                (format!("applied State at height {height}"), None)
            }
            Ok(WorldCutReadV1::Busy {
                status,
                retry_after,
            }) => (status.to_string(), retry_after),
            // A stopped or unreachable peer is passed over like a refusing one.
            Err(error)
                if error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|error| error.is_connect() || error.is_timeout()) =>
            {
                (format!("transport failure ({error})"), None)
            }
            Err(error) => return Err(error),
        };
        last = reason;
        next = (next + 1) % validators;
        let wait = if next == 0 {
            retry_after
                .unwrap_or(Duration::from_secs(1))
                .min(Duration::from_secs(5))
        } else {
            Duration::ZERO
        };
        ensure!(Instant::now() + wait < deadline, unavailable(&last));
        tokio::time::sleep(wait).await;
    }
}

enum WorldCutReadV1<T> {
    Cut {
        height: u64,
        value: T,
    },
    /// A transient capacity or cut-capture refusal, with its `Retry-After` hint.
    Busy {
        status: reqwest::StatusCode,
        retry_after: Option<Duration>,
    },
}

async fn world_cut_once(
    root: &Root,
    peer: &iroha_test_network::NetworkPeer,
) -> Result<WorldCutReadV1<Box<NativeResourceNamesStateV1>>> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = format!("amx-fee-audit-{}", NONCE.fetch_add(1, Ordering::Relaxed));
    let challenge: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
    let challenge_hex = hex::encode(challenge);
    let url: reqwest::Url = format!(
        "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{challenge_hex}",
        peer.torii_url().trim_end_matches('/')
    )
    .parse()?;
    let request = fixture::signed_proof_request(
        &root.network.network_id(),
        &genesis_key(root.index),
        reqwest::Method::GET,
        url,
        Vec::new(),
        &nonce,
    )?;
    let mut response = root
        .authenticate_http(request)
        .header("X-Iroha-Finality-Challenge", challenge_hex)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    let status = response.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
    {
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_secs);
        return Ok(WorldCutReadV1::Busy {
            status,
            retry_after,
        });
    }
    ensure!(
        response.status().is_success(),
        "fee World cut unavailable: {}",
        response.status()
    );
    ensure!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            == Some("application/x-norito")
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes
                .len()
                .checked_add(chunk.len())
                .is_some_and(|len| len <= NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1)
        );
        bytes.extend_from_slice(&chunk);
    }
    let cut = decode_unverified_native_resource_names_state_v1(&bytes)?;
    ensure!(
        cut.attestation.body.challenge == challenge
            && cut.attestation.body.network_id == root.network.network_id()
    );
    cut.attestation.verify(root.scope.into())?;
    Ok(WorldCutReadV1::Cut {
        height: cut
            .attestation
            .body
            .finality_proof
            .block_header
            .height()
            .get(),
        value: Box::new(cut),
    })
}

#[cfg(test)]
mod definition_tests {
    use super::*;
    use reqwest::StatusCode;
    use std::future::ready;
    use tokio::time::Instant;

    #[test]
    fn exact_bank_signers_each_pay_once_for_a_successful_metered_carrier() -> Result<()> {
        let profile = BankFeeProfile::ExactPrepare;
        let fee = Quantity::from(130_u32);
        for funded in [profile.primary_funding(), profile.recovery_funding()] {
            let initial = Quantity::from(funded);
            let after = initial.checked_sub(&fee)?;
            check_exact_bank_charge(&initial, funded, true, 128, &fee)?;
            assert!(check_exact_bank_charge(&initial, funded, false, 128, &fee).is_err());
            assert!(check_exact_bank_charge(&after, funded, false, 128, &fee).is_err());
            assert!(check_exact_bank_charge(&after, funded, true, 128, &fee).is_err());
            assert!(check_exact_bank_charge(&initial, funded, true, 129, &fee).is_err());
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn world_cut_skips_lagging_state_and_preserves_exact_or_newer_height() {
        for height in [4, 5] {
            let mut peers = Vec::new();
            let selected = read_world_cut(3, 4, |peer| {
                peers.push(peer);
                ready(Ok(match peer {
                    0 => WorldCutReadV1::Cut {
                        height: 3,
                        value: 3,
                    },
                    1 => WorldCutReadV1::Busy {
                        status: StatusCode::TOO_MANY_REQUESTS,
                        retry_after: Some(Duration::from_secs(5)),
                    },
                    _ => WorldCutReadV1::Cut {
                        height,
                        value: height,
                    },
                }))
            })
            .await
            .unwrap();
            assert_eq!(peers, [0, 1, 2]);
            assert_eq!(selected, height);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn world_cut_lag_cannot_renew_the_deadline_for_an_inflight_read() {
        let start = Instant::now();
        let mut reads = 0;
        let error = read_world_cut(1, 4, |_| {
            reads += 1;
            let first = reads == 1;
            async move {
                if !first {
                    tokio::time::sleep(WORLD_CUT_READ_BOUND).await;
                }
                Ok(WorldCutReadV1::Cut {
                    height: if first { 3 } else { 4 },
                    value: (),
                })
            }
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("applied State at height 3"));
        assert_eq!(reads, 2);
        assert_eq!(start.elapsed(), WORLD_CUT_READ_BOUND);
    }

    #[tokio::test(start_paused = true)]
    async fn world_cut_refuses_late_success_and_propagates_invalid_attestation() {
        let start = Instant::now();
        let late = read_world_cut(1, 4, |_| async {
            tokio::time::sleep_until(start + WORLD_CUT_READ_BOUND).await;
            Ok(WorldCutReadV1::Cut {
                height: 4,
                value: (),
            })
        })
        .await;
        assert!(late.is_err());
        let mut once = Some(eyre!("invalid attestation"));
        let error = read_world_cut(2, 4, |_| {
            ready(Err::<WorldCutReadV1<()>, _>(
                once.take().expect("retried an invalid cut"),
            ))
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "invalid attestation");
    }

    fn capacity() -> QueryError {
        QueryError::Http {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "query_validation_failed".into(),
            message: QueryExecutionFail::CapacityLimit.to_string(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn exact_capacity_retries_only_the_value_read() {
        let start = Instant::now();
        let mut reads = [Err(capacity()), Ok(17_u32)].into_iter();
        let value = read_definition_until(start + Duration::from_secs(2), || {
            ready(reads.next().expect("unexpected extra read"))
        })
        .await
        .unwrap();
        assert_eq!(value, 17);
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn rotation_definitions_share_one_deadline_during_fanout_contention() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(2);
        let busy = || QueryError::Http {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "query_capacity_exceeded".into(),
            message: "cross-dataspace query fanout memory capacity is exhausted".into(),
        };
        let mut reads = [Err(busy()), Ok(17_u32), Err(busy())].into_iter();
        let mut read = || ready(reads.next().expect("retried past the shared deadline"));
        assert_eq!(
            read_definition_until(deadline, &mut read).await.unwrap(),
            17
        );
        let refusal = read_definition_until(deadline, read).await.unwrap_err();
        assert_eq!(refusal.to_string(), busy().to_string());
        assert!(reads.next().is_none());
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn capacity_cannot_renew_the_fee_audit_deadline() {
        let start = Instant::now();
        let mut reads = 0;
        let error = read_definition_until(start + Duration::from_secs(2), || {
            reads += 1;
            assert!(reads <= 2);
            ready(Err::<(), _>(capacity()))
        })
        .await
        .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<QueryError>(),
            Some(QueryError::Http { .. })
        ));
        assert_eq!(reads, 2);
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_or_late_retry_cannot_replace_the_original_refusal() {
        for stalled in [true, false] {
            let deadline = Instant::now() + Duration::from_millis(1_500);
            let mut attempts = 0;
            let error = tokio::time::timeout_at(
                deadline,
                read_definition_until(deadline, || {
                    attempts += 1;
                    let first = attempts == 1;
                    async move {
                        if first {
                            return Err(capacity());
                        }
                        if stalled {
                            std::future::pending::<()>().await;
                        }
                        tokio::time::sleep_until(deadline).await;
                        Ok(())
                    }
                }),
            )
            .await
            .expect("inner read keeps the original refusal")
            .unwrap_err();
            assert_eq!(attempts, 2);
            assert_eq!(Instant::now(), deadline);
            assert_eq!(
                error.downcast_ref::<QueryError>().unwrap().to_string(),
                capacity().to_string()
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn expired_fee_read_never_dispatches() {
        let mut dispatched = false;
        let result = read_definition_until(Instant::now(), || {
            dispatched = true;
            ready(Ok(()))
        })
        .await;
        assert!(result.is_err());
        assert!(!dispatched);
    }

    #[tokio::test(start_paused = true)]
    async fn other_refusals_and_untyped_capacity_text_are_terminal() {
        for after_capacity in [false, true] {
            let busy = QueryExecutionFail::CapacityLimit.to_string();
            for error in [
                QueryError::Http {
                    status: StatusCode::UNAUTHORIZED,
                    code: "query_validation_failed".into(),
                    message: busy.clone(),
                },
                QueryError::Http {
                    status: StatusCode::FORBIDDEN,
                    code: "query_validation_failed".into(),
                    message: busy.clone(),
                },
                QueryError::Http {
                    status: StatusCode::TOO_MANY_REQUESTS,
                    code: "proof_rate_limited".into(),
                    message: busy,
                },
                QueryError::Http {
                    status: StatusCode::TOO_MANY_REQUESTS,
                    code: "query_validation_failed".into(),
                    message: "permanent validation failure".into(),
                },
                QueryError::Http {
                    status: StatusCode::TOO_MANY_REQUESTS,
                    code: "query_capacity_exceeded".into(),
                    message: "response exceeds the byte limit".into(),
                },
                QueryError::Http {
                    status: StatusCode::FORBIDDEN,
                    code: "query_capacity_exceeded".into(),
                    message: FANOUT_BUSY.into(),
                },
                QueryError::Http {
                    status: StatusCode::TOO_MANY_REQUESTS,
                    code: "query_validation_failed".into(),
                    message: FANOUT_BUSY.into(),
                },
                QueryError::Other(eyre!(FANOUT_BUSY)),
                QueryError::Other(eyre!(capacity().to_string())),
            ] {
                let expected = error.to_string();
                let mut errors = after_capacity.then(capacity).into_iter().chain([error]);
                let start = Instant::now();
                let error = read_definition_until(start + Duration::from_secs(2), || {
                    ready(Err::<(), _>(
                        errors.next().expect("terminal refusal was retried"),
                    ))
                })
                .await
                .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<QueryError>().unwrap().to_string(),
                    expected
                );
                assert!(errors.next().is_none());
                assert_eq!(
                    start.elapsed(),
                    Duration::from_secs(u64::from(after_capacity))
                );
            }
        }
    }
}
