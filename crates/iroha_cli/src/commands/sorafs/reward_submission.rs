//! Prepare one authorized payment, retain its locator before dispatch, then report its outcome.
//! No persistent record contains executable wire bytes or grants retry authority.
use super::*;
use eyre::ensure;
use iroha::{blocking::Client as BlockingClient, client::TransactionFinalityFailure};
use iroha_data_model::transaction::Executable;
use iroha_torii_shared::FeeQuoteResponse;
use std::time::Instant;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::json::JsonSerialize, norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "details")]
enum DispatchOutcome {
    Unresolved,
    NotDispatched,
    Applied,
    Rejected,
    Expired,
}

/// The range is half-open and points into the append-only payout vector.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SubmissionRecord {
    transaction_hash: String,
    first_payout: u64,
    end_payout: u64,
    expires_at_ms: u64,
    outcome: DispatchOutcome,
}

impl SubmissionRecord {
    fn rows<'a>(&self, state: &'a IncentivesState) -> Result<&'a [RelayRewardInstructionV1]> {
        let first = usize::try_from(self.first_payout)?;
        let end = usize::try_from(self.end_payout)?;
        let rows = state
            .payouts
            .get(first..end)
            .ok_or_else(|| eyre!("invalid payout submission range"))?;
        ensure!(
            rows.iter().any(|row| !row.is_zero_amount()),
            "submission has no payable relay epochs"
        );
        Ok(rows)
    }
}

pub(super) fn validate_records(state: &IncentivesState) -> Result<()> {
    ensure!(
        state.submissions.is_empty() || state.submission_checkpoint.is_some(),
        "reward submission history is missing its authorization checkpoint"
    );
    let mut hashes = BTreeSet::new();
    let mut end = 0;
    for record in &state.submissions {
        let hash: HashOf<SignedTransaction> = record
            .transaction_hash
            .parse()
            .map_err(|_| eyre!("invalid reward transaction hash"))?;
        ensure!(
            record.first_payout >= end
                && record.expires_at_ms > 0
                && hash.to_string() == record.transaction_hash
                && hashes.insert(hash),
            "invalid or overlapping reward submission history"
        );
        record.rows(state)?;
        end = record.end_payout;
    }
    Ok(())
}

/// Read the saved outcomes without a client configuration or network request.
#[derive(Debug, clap::Args)]
pub struct IncentivesServiceSubmissionStatusArgs {
    /// Operator-owned incentives ledger.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Pretty-print the local status report in text mode.
    #[arg(long, default_value_t = false)]
    pub pretty: bool,
}

#[derive(norito::json::JsonSerialize)]
struct PayableEpoch {
    relay_id_hex: String,
    epoch: u32,
}

#[derive(norito::json::JsonSerialize)]
struct SubmissionStatus {
    submission: SubmissionRecord,
    payable_epochs: Vec<PayableEpoch>,
}

impl Run for IncentivesServiceSubmissionStatusArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        // Atomic state replacement gives readers a complete snapshot. Never open metrics
        // sinks, sign, post or infer a network verdict from the current time.
        let state = load_incentives_state(&self.state)?;
        let mut reports = Vec::with_capacity(state.submissions.len());
        for submission in &state.submissions {
            let payable_epochs = submission
                .rows(&state)?
                .iter()
                .filter(|row| !row.is_zero_amount())
                .map(|row| PayableEpoch {
                    relay_id_hex: hex::encode(row.relay_id),
                    epoch: row.epoch,
                })
                .collect();
            reports.push(SubmissionStatus {
                submission: submission.clone(),
                payable_epochs,
            });
        }
        output_summary(context, &reports, self.pretty)
    }
}

/// This one-use in-memory owner can be constructed only from the current finality observation.
pub(super) struct PreparedSubmission {
    client: BlockingClient,
    transaction: SignedTransaction,
    fee_quote: FeeQuoteResponse,
    first_payout: u64,
    deadline: Instant,
    expires_at_ms: u64,
}

fn now_ms() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn still_valid(deadline: Instant, expires_at_ms: u64) -> bool {
    Instant::now() < deadline && now_ms().is_ok_and(|now| now < expires_at_ms)
}

pub(super) fn prepare<C: RunContext>(
    context: &C,
    state: &IncentivesState,
    authorized: reward_finality::AuthorizedSubmission,
) -> Result<Option<PreparedSubmission>> {
    require_submission_authority(state, context)?;
    let (transfers, deadline, height, ledger_time_ms) = authorized.into_parts()?;
    if transfers.is_empty() {
        return Ok(None);
    }
    let fees = context.transaction_fee_payment()?;
    let metadata = context.transaction_metadata().cloned().unwrap_or_default();
    let client = BlockingClient::from_client(
        context
            .client_from_config()?
            .with_request_deadline(deadline),
    )?;
    let wall_time = now_ms()?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let expiry = wall_time
        .checked_add(u64::try_from(remaining.as_millis())?)
        .ok_or_else(|| eyre!("reward signing deadline overflow"))?;
    ensure!(
        expiry > wall_time,
        "reward authority expired before quotation"
    );
    let (transaction, fee_quote) = crate::quote_and_sign_transaction_with_expiry(
        &client,
        Executable::from(transfers),
        fees,
        metadata,
        expiry,
    )
    .map_err(|_| eyre!("could not prepare a fee-quoted reward transaction before publication"))?;
    fee_quote
        .validate_for_signed_payload(transaction.payload())
        .map_err(|_| eyre!("reward fee quote differs from the signed payload"))?;
    let payload = transaction.payload();
    let expires_at_ms = payload
        .time_to_live_ms
        .and_then(|ttl| payload.creation_time_ms.checked_add(ttl.get()))
        .ok_or_else(|| eyre!("reward transaction requires a bounded signed TTL"))?;
    ensure!(
        height.checked_add(1) == Some(fee_quote.observation.next_block_height)
            && ledger_time_ms == fee_quote.observation.ledger_time_ms
            && transaction.authority() == &state.treasury_account
            && transaction.network_id() == Some(&state.reward_config.epoch_policy.network_id)
            && expires_at_ms <= expiry
            && still_valid(deadline, expires_at_ms),
        "reward quote no longer matches the authorized tip, account or signing window"
    );
    Ok(Some(PreparedSubmission {
        client,
        transaction,
        fee_quote,
        first_payout: u64::try_from(state.payouts.len())?,
        deadline,
        expires_at_ms,
    }))
}

fn classify(
    expected: HashOf<SignedTransaction>,
    result: Result<HashOf<SignedTransaction>>,
) -> DispatchOutcome {
    match result {
        Ok(actual) if actual == expected => DispatchOutcome::Applied,
        // The blocking client can attach fixed failure as context when it has
        // also recovered the typed admission reason. Preserve either form.
        Err(error) => match error
            .downcast_ref::<TransactionFinalityFailure>()
            .or_else(|| {
                error
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<TransactionFinalityFailure>())
            })
            .filter(|failure| failure.validate_for_hash(expected).is_ok())
            .map(|failure| failure.response().status.kind.as_str())
        {
            Some("Rejected") => DispatchOutcome::Rejected,
            Some("Expired") => DispatchOutcome::Expired,
            _ => DispatchOutcome::Unresolved,
        },
        _ => DispatchOutcome::Unresolved,
    }
}

fn record_and_dispatch(
    path: &Path,
    state: &mut IncentivesState,
    record: SubmissionRecord,
    deadline: Instant,
    dispatch: impl FnOnce() -> DispatchOutcome,
) -> Result<()> {
    ensure!(
        record.outcome == DispatchOutcome::Unresolved,
        "new reward submission must begin unresolved"
    );
    let hash = record.transaction_hash.clone();
    let expiry = record.expires_at_ms;
    let index = state.submissions.len();
    state.submissions.push(record);
    validate_records(state)?;
    ensure!(
        still_valid(deadline, expiry),
        "reward authority expired before ledger publication"
    );
    save_incentives_state(path, state)?;
    // A crash from this point on leaves the original hash locked against a second issuance.
    let outcome = if still_valid(deadline, expiry) {
        dispatch()
    } else {
        DispatchOutcome::NotDispatched
    };
    if outcome != DispatchOutcome::Unresolved {
        state.submissions[index].outcome = outcome;
        save_incentives_state(path, state).wrap_err_with(|| {
            format!("failed to retain reward outcome for {hash}; reconcile without reissuing")
        })?;
    }
    ensure!(
        outcome == DispatchOutcome::Applied,
        "reward transaction {hash} has outcome {outcome:?}; reconcile without reissuing"
    );
    Ok(())
}

pub(super) fn publish<C: RunContext>(
    context: &mut C,
    path: &Path,
    state: &mut IncentivesState,
    prepared: Option<PreparedSubmission>,
) -> Result<()> {
    let Some(prepared) = prepared else {
        return save_incentives_state(path, state);
    };
    let hash = prepared.transaction.hash();
    let record = SubmissionRecord {
        transaction_hash: hash.to_string(),
        first_payout: prepared.first_payout,
        end_payout: u64::try_from(state.payouts.len())?,
        expires_at_ms: prepared.expires_at_ms,
        outcome: DispatchOutcome::Unresolved,
    };
    record_and_dispatch(path, state, record, prepared.deadline, || {
        classify(
            hash,
            prepared
                .client
                .submit_transaction_and_wait(&prepared.transaction),
        )
    })?;
    // Preserve the ordinary successful CLI receipt. A broken output stream cannot
    // turn a durable Applied outcome back into an unknown submission.
    match context.output_format() {
        CliOutputFormat::Json => context.print_data(&crate::json_utils::json_object(
            crate::transaction_submission_receipt_fields(
                hash,
                &prepared.transaction,
                &prepared.fee_quote,
            )?,
        )?),
        CliOutputFormat::Text => {
            let i18n = context.i18n().clone();
            crate::print_fee_quote_text(context, &prepared.fee_quote)?;
            context.println(i18n.t("info.tx_submitted"))?;
            context.println(format!("{}: {}", i18n.t("label.hash"), hash))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::{TestContext, incentives_submission_fixture};
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

    fn hash(label: &[u8]) -> HashOf<SignedTransaction> {
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(label))
    }

    fn record() -> SubmissionRecord {
        SubmissionRecord {
            transaction_hash: hash(b"retained").to_string(),
            first_payout: 0,
            end_payout: 2,
            expires_at_ms: now_ms().unwrap() + 60_000,
            outcome: DispatchOutcome::Unresolved,
        }
    }

    #[test]
    fn incentives_offline_publication_never_creates_a_submission_or_receipt() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ledger.json");
        let mut state = incentives_submission_fixture();
        state.submission_checkpoint = None;
        let mut context = TestContext::new();
        publish(&mut context, &path, &mut state, None).unwrap();
        let restored = load_incentives_state(&path).unwrap();
        assert_eq!(restored.payouts, state.payouts);
        assert!(restored.submission_checkpoint.is_none());
        assert!(restored.submissions.is_empty());
        assert!(context.outputs().is_empty());
    }

    #[test]
    fn incentives_submission_persists_locator_before_post_and_never_reissues() {
        let fixture = incentives_submission_fixture();
        for outcome in [
            DispatchOutcome::Applied,
            DispatchOutcome::Unresolved,
            DispatchOutcome::NotDispatched,
            DispatchOutcome::Rejected,
            DispatchOutcome::Expired,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("ledger.json");
            let mut state = fixture.clone();
            let deadline = Instant::now() + Duration::from_secs(30);
            let submitted = record();
            let result =
                record_and_dispatch(&path, &mut state, submitted.clone(), deadline, || {
                    let retained = load_incentives_state(&path).unwrap();
                    assert_eq!(retained.payouts, fixture.payouts);
                    assert_eq!(retained.submissions.len(), 1);
                    assert_eq!(
                        retained.submissions[0].transaction_hash,
                        submitted.transaction_hash
                    );
                    assert_eq!(retained.submissions[0].outcome, DispatchOutcome::Unresolved);
                    outcome
                });
            assert_eq!(result.is_ok(), outcome == DispatchOutcome::Applied);
            let mut restarted = load_incentives_state(&path).unwrap();
            assert_eq!(restarted.submissions[0].outcome, outcome);
            let before = fs::read(&path).unwrap();
            let mut context = TestContext::new();
            IncentivesServiceSubmissionStatusArgs {
                state: path.clone(),
                pretty: false,
            }
            .run(&mut context)
            .unwrap();
            let status: Value = norito::json::from_str(&context.outputs()[0]).unwrap();
            assert_eq!(
                status[0]["submission"]["transaction_hash"].as_str(),
                Some(submitted.transaction_hash.as_str())
            );
            assert_eq!(
                status[0]["submission"]["outcome"],
                norito::json::to_value(&outcome).unwrap()
            );
            assert_eq!(status[0]["payable_epochs"][0]["epoch"].as_u64(), Some(7));
            assert_eq!(status[0]["payable_epochs"][1]["epoch"].as_u64(), Some(8));
            assert!(!context.outputs()[0].contains("signed_transaction"));
            assert!(
                record_and_dispatch(&path, &mut restarted, submitted, deadline, || {
                    panic!("replay after restart")
                })
                .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn incentives_submission_expiry_and_write_failures_prevent_post() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture = incentives_submission_fixture();
        let path = tmp.path().join("ledger.json");
        let deadline = Instant::now() + Duration::from_secs(30);
        let expired = SubmissionRecord {
            expires_at_ms: 1,
            ..record()
        };
        for (candidate, limit) in [(record(), Instant::now()), (expired, deadline)] {
            assert!(
                record_and_dispatch(&path, &mut fixture.clone(), candidate, limit, || {
                    panic!("expired payment")
                })
                .is_err()
            );
            assert!(!path.exists());
        }
        fs::write(&path, b"occupied").unwrap();
        assert!(
            record_and_dispatch(
                &path.join("ledger.json"),
                &mut fixture.clone(),
                record(),
                deadline,
                || { panic!("dispatch without durable recording") }
            )
            .is_err()
        );
    }

    #[test]
    fn incentives_submission_rejects_invalid_hash_range_and_empty_payment() {
        let mut state = incentives_submission_fixture();
        state.submissions.push(record());
        state.submissions[0].transaction_hash = "malformed".to_owned();
        assert!(validate_records(&state).is_err());
        state.submissions[0] = record();
        state.submissions[0].end_payout = 3;
        assert!(validate_records(&state).is_err());
        state.submissions[0] = record();
        let checkpoint = state.submission_checkpoint.take();
        assert!(validate_records(&state).is_err());
        state.submission_checkpoint = checkpoint;
        state.payouts[0].payout_amount = Quantity::from(0_u32);
        validate_records(&state).unwrap();
        state.payouts[1].payout_amount = Quantity::from(0_u32);
        assert!(validate_records(&state).is_err());
    }

    #[test]
    fn incentives_submission_requires_exact_state_resolved_hash_for_terminal_outcomes() {
        let expected = hash(b"expected");
        let other = hash(b"other");
        assert_eq!(classify(expected, Ok(expected)), DispatchOutcome::Applied);
        assert_eq!(classify(expected, Ok(other)), DispatchOutcome::Unresolved);
        assert_eq!(
            classify(expected, Err(eyre!("Rejected"))),
            DispatchOutcome::Unresolved
        );
        for (kind, outcome) in [
            ("Rejected", DispatchOutcome::Rejected),
            ("Expired", DispatchOutcome::Expired),
        ] {
            let response = PipelineTransactionStatusResponse::new(
                expected.to_string(),
                PipelineTransactionStatus {
                    kind: kind.to_owned(),
                    block_height: None,
                },
                "global".to_owned(),
                "state".to_owned(),
            );
            let failure = TransactionFinalityFailure::from_response(expected, response)
                .unwrap()
                .unwrap();
            let wrapped = || Err(eyre::Report::new(failure.clone()).wrap_err("confirmation"));
            assert_eq!(classify(expected, wrapped()), outcome);
            assert_eq!(classify(other, wrapped()), DispatchOutcome::Unresolved);
            let reason = eyre!("admission reason").wrap_err(failure);
            assert_eq!(classify(expected, Err(reason)), outcome);
        }
    }
}
