//! Reconcile every paid carrier with authenticated fee-account balances and burned supply.

use super::*;
use iroha::query::QueryError;
use iroha_data_model::{
    asset::AssetValue,
    block::consensus::NexusFeeSettlementV1,
    nexus::FeeDebitSource,
    query::{asset::FindAssetDefinitionById, error::QueryExecutionFail},
};
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
};

// Progress is returned only after the newer cut and every carrier through it have
// been independently authenticated. It is never inferred from a transport error.
#[derive(Debug, PartialEq, Eq)]
pub enum FeeCut {
    Exact,
    Advanced { observed: u64 },
}

// query_single dispatches a signed nonce exactly once. Its decoded public error
// carries no Retry-After, so use the harness poll floor only for Torii's exact
// parallel-query refusal. Never resend the original bytes or restart the audit.
async fn fee_definition_until<T, F, Fut>(deadline: tokio::time::Instant, mut read: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = iroha::client::QueryResult<T>>,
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
                            && code == "query_validation_failed"
                            && message == &QueryExecutionFail::CapacityLimit.to_string()
                ) =>
            {
                let wake = Instant::now() + Duration::from_millis(200);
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
    const EXHAUSTED: &str = "fee definition query deadline exhausted";
    Err(match last {
        Some(error) => eyre::Report::from(error).wrap_err(EXHAUSTED),
        None => eyre!(EXHAUSTED),
    })
}

pub async fn audit(root: &Root, height: u64, deadline: tokio::time::Instant) -> Result<FeeCut> {
    ensure!(
        (2..=128).contains(&height),
        "fee audit exceeded the fixture's finite history bound"
    );
    Box::pin(tokio::time::timeout_at(deadline, async {
        // The ordinary query supplies only an original value. It becomes evidence only
        // after its exact canonical preimage matches the independently authenticated cut.
        let bounded = root
            .client(&genesis_key(root.index))
            .with_request_deadline(deadline.into_std())?;
        let account_client = bounded.account_client();
        let definition = Box::pin(fee_definition_until(deadline, || {
            account_client.query_single(FindAssetDefinitionById::new(fee_asset()))
        }))
        .await?;
        let cut = world_cut(root).await?;
        let observed = cut.attestation.body.finality_proof.block_header.height().get();
        ensure!(
            observed >= height && observed <= 128,
            "fee audit root {} requires the exact quiescent certified tip: expected {height}, observed {observed}",
            root.index
        );
        let mut verifier = root.verifier()?;
        let mut balances = BTreeMap::from([
            (
                account(&genesis_key(root.index)),
                Quantity::from(1_000_000_u32),
            ),
            (account(&relay(root.index)), Quantity::from(1_000_000_u32)),
        ]);
        let initial_supply = if root.index == 0 {
            // The one real H2 bootstrap transfer establishes the successor needed
            // by bank genesis. It conserves supply and precedes every AMX carrier.
            balances.insert(account(&genesis_key(0)), Quantity::from(999_999_u32));
            balances.insert(account(&relay(0)), Quantity::from(1_000_001_u32));
            2_000_000_u32
        } else {
            for bank in 0..2 {
                balances.insert(account(&payer(bank)), Quantity::from(1_000_000_u32));
            }
            4_000_000_u32
        };
        let mut burned = Quantity::zero();
        let mut tip = None;
        for next in verifier.authenticated_height().unwrap_or(0) + 1..=observed {
            let proof = if next == observed {
                cut.attestation.body.finality_proof.clone()
            } else {
                finality_proof(root.client(&genesis_key(root.index)).client(), next, root.scope)
                    .await?
            };
            let block = verifier.verify(&proof)?;
            if next > 1 {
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
                    );
                    let FeeDebitSource::Account(owner) = &fee.debit_source else {
                        return Err(eyre!("fixture unexpectedly charged a sponsor vault"));
                    };
                    let balance = balances
                        .get_mut(owner)
                        .ok_or_else(|| eyre!("fee receipt debits an unseeded fixture account"))?;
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
            // carrier after status polling selected the prior cut. The definition
            // query may precede that cut, so it is not used as a monetary preimage.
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
        for (owner, amount) in balances {
            let asset = AssetId::with_scope(fee_asset(), owner, scope);
            if amount.is_zero() {
                world.verify_asset_absent(&asset)?;
            } else {
                world.verify_table_value("world.assets", &asset, &AssetValue::new(amount))?;
            }
        }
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
pub async fn world_cut(root: &Root) -> Result<NativeResourceNamesStateV1> {
    let deadline = tokio::time::Instant::now() + WORLD_CUT_READ_BOUND;
    let validators = root
        .network
        .validators()
        .iter()
        .chain(root.network.committee_validators())
        .collect::<Vec<_>>();
    ensure!(!validators.is_empty(), "fee World cut needs a validator");
    let mut next = 0_usize;
    loop {
        let (refusal, retry_after) = match world_cut_once(root, validators[next]).await {
            Ok(WorldCutReadV1::Cut(cut)) => return Ok(*cut),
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
        next = (next + 1) % validators.len();
        let wait = if next == 0 {
            retry_after
                .unwrap_or(Duration::from_secs(1))
                .min(Duration::from_secs(5))
        } else {
            Duration::ZERO
        };
        ensure!(
            tokio::time::Instant::now() + wait < deadline,
            "fee World cut unavailable: {refusal} from every validator until the end of {WORLD_CUT_READ_BOUND:?}"
        );
        tokio::time::sleep(wait).await;
    }
}

enum WorldCutReadV1 {
    Cut(Box<NativeResourceNamesStateV1>),
    /// A transient capacity or cut-capture refusal, with its `Retry-After` hint.
    Busy {
        status: reqwest::StatusCode,
        retry_after: Option<Duration>,
    },
}

async fn world_cut_once(
    root: &Root,
    peer: &iroha_test_network::NetworkPeer,
) -> Result<WorldCutReadV1> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = format!("amx-fee-audit-{}", NONCE.fetch_add(1, Ordering::Relaxed));
    let challenge: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
    let challenge_hex = hex::encode(challenge);
    let url: reqwest::Url = format!(
        "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{challenge_hex}",
        peer.torii_url().trim_end_matches('/')
    )
    .parse()?;
    let timestamp = now_ms()?;
    let key = genesis_key(root.index);
    let headers = signed_read_headers(
        &root.network.network_id(),
        &key,
        &reqwest::Method::GET,
        &url,
        &[],
        timestamp,
        &nonce,
    )?;
    let mut response = root
        .authenticate_http(
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?
                .get(url),
        )
        .header("Accept", "application/x-norito")
        .header("X-Iroha-Finality-Challenge", challenge_hex)
        .headers(headers)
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
    Ok(WorldCutReadV1::Cut(Box::new(cut)))
}

#[cfg(test)]
mod fee_definition_tests {
    use super::*;
    use reqwest::StatusCode;
    use std::future::ready;
    use tokio::time::Instant;

    fn capacity() -> QueryError {
        QueryError::Http {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "query_validation_failed".into(),
            message: QueryExecutionFail::CapacityLimit.to_string(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn capacity_reissues_the_read_and_returns_only_the_original_value() {
        let start = Instant::now();
        let mut attempts = 0;
        let value = fee_definition_until(start + Duration::from_secs(1), || {
            attempts += 1;
            ready(if attempts == 1 {
                Err(capacity())
            } else {
                Ok(fee_asset())
            })
        })
        .await
        .unwrap();
        assert_eq!(value, fee_asset());
        assert_eq!(attempts, 2);
        assert_eq!(start.elapsed(), Duration::from_millis(200));
    }

    #[tokio::test(start_paused = true)]
    async fn other_rejections_and_malformed_responses_are_terminal_even_after_capacity() {
        for terminal in [
            QueryError::Http {
                status: StatusCode::UNAUTHORIZED,
                code: "query_validation_failed".into(),
                message: QueryExecutionFail::CapacityLimit.to_string(),
            },
            QueryError::Http {
                status: StatusCode::FORBIDDEN,
                code: "query_validation_failed".into(),
                message: QueryExecutionFail::CapacityLimit.to_string(),
            },
            QueryError::Http {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: "unrelated".into(),
                message: QueryExecutionFail::CapacityLimit.to_string(),
            },
            QueryError::Http {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: "query_validation_failed".into(),
                message: "different rejection".into(),
            },
            QueryError::Other(eyre!("429 query_validation_failed: invalid response")),
        ] {
            let expected = terminal.to_string();
            let mut errors = [capacity(), terminal].into_iter();
            let start = Instant::now();
            let error = fee_definition_until(start + Duration::from_secs(1), || {
                ready(Err::<(), _>(errors.next().expect("no further retries")))
            })
            .await
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<QueryError>().unwrap().to_string(),
                expected
            );
            assert_eq!(start.elapsed(), Duration::from_millis(200));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_wait_or_redispatch_when_the_next_poll_would_reach_the_deadline() {
        for (budget_ms, attempts_expected, elapsed_ms) in
            [(200, 1, 0), (350, 2, 200), (400, 2, 200)]
        {
            let start = Instant::now();
            let deadline = start + Duration::from_millis(budget_ms);
            let mut attempts = 0;
            let error = tokio::time::timeout_at(
                deadline,
                fee_definition_until(deadline, || {
                    attempts += 1;
                    ready(Err::<(), _>(capacity()))
                }),
            )
            .await
            .expect("return the refusal before the outer deadline")
            .unwrap_err();
            assert_eq!(attempts, attempts_expected);
            assert_eq!(start.elapsed(), Duration::from_millis(elapsed_ms));
            assert_eq!(
                error.downcast_ref::<QueryError>().unwrap().to_string(),
                capacity().to_string()
            );
        }
        let mut dispatched = false;
        let result = fee_definition_until(Instant::now(), || {
            dispatched = true;
            ready(Ok(()))
        })
        .await;
        assert!(result.is_err());
        assert!(!dispatched, "expired deadline must not dispatch");
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_or_late_retry_cannot_replace_the_original_refusal() {
        for stalled in [true, false] {
            let deadline = Instant::now() + Duration::from_millis(350);
            let mut attempts = 0;
            let error = tokio::time::timeout_at(
                deadline,
                fee_definition_until(deadline, || {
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
}
