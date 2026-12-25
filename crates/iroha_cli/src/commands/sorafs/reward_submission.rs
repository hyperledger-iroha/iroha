//! Prepare one authorized payment, retain its locator before dispatch, then report its outcome.
//! No persistent record contains executable wire bytes or grants retry authority.
use super::reward_chain::{RewardChainArgs, RewardHistory};
use super::*;
use eyre::ensure;
use iroha::blocking::Client as BlockingClient;
use iroha_data_model::transaction::Executable;
use iroha_torii_shared::FeeQuoteResponse;
use std::time::Instant;

pub(super) type TransactionHash = HashOf<SignedTransaction>;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::json::JsonSerialize, norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "details")]
pub(super) enum DispatchOutcome {
    Unresolved,
    NotDispatched,
    /// The node reported success. Only verified blocks prove it.
    Confirmed,
    Applied,
    Rejected,
    Expired,
}

impl DispatchOutcome {
    /// Verified blocks still have to give the final result.
    fn is_open(self) -> bool {
        matches!(self, Self::Unresolved | Self::Confirmed)
    }
}

/// The range is half-open and points into the append-only payout vector.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SubmissionRecord {
    pub(super) transaction_hash: String,
    pub(super) first_payout: u64,
    pub(super) end_payout: u64,
    /// Certified tip at which the payment was authorized. Only a later block can hold it.
    pub(super) authorized_height: u64,
    /// Signed creation time plus signed time to live.
    pub(super) expires_at_ms: u64,
    pub(super) outcome: DispatchOutcome,
}

impl SubmissionRecord {
    pub(super) fn hash(&self) -> Result<TransactionHash> {
        self.transaction_hash
            .parse()
            .map_err(|_| eyre!("invalid reward transaction hash"))
    }

    pub(super) fn rows<'a>(
        &self,
        state: &'a IncentivesState,
    ) -> Result<&'a [RelayRewardInstructionV1]> {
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
    let mut authorized = 1;
    for record in &state.submissions {
        let hash = record.hash()?;
        ensure!(
            record.first_payout >= end
                && record.authorized_height >= authorized
                && record.expires_at_ms > 0
                && hash.to_string() == record.transaction_hash
                && hashes.insert(hash),
            "invalid or overlapping reward submission history"
        );
        record.rows(state)?;
        // A transfer file would be a second way to pay the same epochs.
        let rows = record.first_payout..record.end_payout;
        let exported = state.pending_exports.as_ref().is_some_and(|pending| {
            let owed = pending.transfers();
            owed.start < rows.end && rows.start < owed.end
        });
        ensure!(
            !exported
                && !state
                    .pending_files
                    .iter()
                    .filter_map(PendingFile::transfer)
                    .any(|payout| rows.contains(&payout)),
            "a submitted payout must not have a transfer file as well"
        );
        end = record.end_payout;
        authorized = record.authorized_height;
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

/// Record the final result of every submission that verified blocks have not proved yet.
///
/// The command never signs or sends anything, and it also works while payouts are halted.
#[derive(Debug, clap::Args)]
pub struct IncentivesServiceResolveSubmissionsArgs {
    /// Operator-owned incentives ledger.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Verified part of the chain.
    #[command(flatten)]
    pub chain: RewardChainArgs,
    /// Pretty-print the report in text mode.
    #[arg(long, default_value_t = false)]
    pub pretty: bool,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct SubmissionResult {
    transaction_hash: String,
    outcome: DispatchOutcome,
    /// Block that holds the transaction.
    block_height: Option<u64>,
    /// Evidence that is still needed. Absent for a final result.
    missing_evidence: Option<String>,
}

impl Run for IncentivesServiceResolveSubmissionsArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let results = resolve_submissions(&self.state, |state, open| {
            self.chain.read(context, state, open)
        })?;
        output_summary(context, &results, self.pretty)?;
        ensure!(
            results
                .iter()
                .all(|result| result.missing_evidence.is_none()),
            "a submission has no proved result yet"
        );
        Ok(())
    }
}

/// Reading the chain can take long. The ledger stays unlocked meanwhile, so `halt` never waits.
fn resolve_submissions(
    path: &Path,
    read: impl FnOnce(&IncentivesState, BTreeSet<TransactionHash>) -> Result<RewardHistory>,
) -> Result<Vec<SubmissionResult>> {
    let state = load_incentives_state(path)?;
    let open = state
        .submissions
        .iter()
        .filter(|record| record.outcome.is_open())
        .map(SubmissionRecord::hash)
        .collect::<Result<BTreeSet<_>>>()?;
    if open.is_empty() {
        return Ok(Vec::new());
    }
    let history = read(&state, open)?;
    let _state_lock = reward_exports::lock_state_blocking(path)?;
    record_results(path, &mut load_incentives_state(path)?, &history)
}

/// Save the results of the submissions that `history` was read for. A final result never changes.
fn record_results(
    path: &Path,
    state: &mut IncentivesState,
    history: &RewardHistory,
) -> Result<Vec<SubmissionResult>> {
    let mut results = Vec::new();
    let mut changed = false;
    for record in &mut state.submissions {
        let hash = record.hash()?;
        if !history.listed.contains(&hash) {
            continue;
        }
        let missing_evidence = match history.outcome(record) {
            Ok(outcome) => {
                ensure!(
                    record.outcome.is_open() || record.outcome == outcome,
                    "the ledger records {hash} as {:?}, but the verified blocks show {outcome:?}",
                    record.outcome
                );
                changed |= record.outcome != outcome;
                record.outcome = outcome;
                None
            }
            Err(missing) => Some(format!("{missing:#}")),
        };
        results.push(SubmissionResult {
            transaction_hash: record.transaction_hash.clone(),
            outcome: record.outcome,
            block_height: history.payments.get(&hash).map(|payment| payment.height),
            missing_evidence,
        });
    }
    if changed {
        save_incentives_state(path, state)?;
    }
    Ok(results)
}

/// This one-use in-memory owner can be constructed only from the current finality observation.
pub(super) struct PreparedSubmission {
    client: BlockingClient,
    transaction: SignedTransaction,
    fee_quote: FeeQuoteResponse,
    first_payout: u64,
    authorized_height: u64,
    deadline: Instant,
}

pub(super) fn now_ms() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

/// Expiry that the signature covers. A block created later never holds the transaction.
fn signed_expiry_ms(transaction: &SignedTransaction) -> Result<u64> {
    let payload = transaction.payload();
    payload
        .time_to_live_ms
        .and_then(|ttl| payload.creation_time_ms.checked_add(ttl.get()))
        .ok_or_else(|| eyre!("reward transaction requires a bounded signed TTL"))
}

fn still_valid(deadline: Instant, expires_at_ms: u64) -> bool {
    Instant::now() < deadline && now_ms().is_ok_and(|now| now < expires_at_ms)
}

/// `budget` is the approved budget that produced the authorized transfers.
pub(super) fn prepare<C: RunContext>(
    context: &C,
    state: &IncentivesState,
    budget: &RewardConfig,
    authorized: reward_finality::AuthorizedSubmission,
) -> Result<Option<PreparedSubmission>> {
    require_submission_authority(budget, context)?;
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
    .wrap_err("could not prepare a fee-quoted reward transaction before publication")?;
    fee_quote
        .validate_for_signed_payload(transaction.payload())
        .map_err(|err| eyre!("reward fee quote differs from the signed payload: {err}"))?;
    let expires_at_ms = signed_expiry_ms(&transaction)?;
    ensure!(
        height.checked_add(1) == Some(fee_quote.observation.next_block_height)
            && ledger_time_ms == fee_quote.observation.ledger_time_ms
            && transaction.authority() == &budget.treasury_account
            && transaction.network_id() == Some(&budget.epoch_policy.network_id)
            && expires_at_ms <= expiry
            && still_valid(deadline, expires_at_ms),
        "reward quote no longer matches the authorized tip, account or signing window"
    );
    Ok(Some(PreparedSubmission {
        client,
        transaction,
        fee_quote,
        first_payout: u64::try_from(state.payouts.len())?,
        authorized_height: height,
        deadline,
    }))
}

/// No answer of a node is a final result. A false refusal would release the same transfers for a
/// second payment, and a false success would block every later payment of the ledger.
fn classify(expected: TransactionHash, result: &Result<TransactionHash>) -> DispatchOutcome {
    match result {
        Ok(actual) if *actual == expected => DispatchOutcome::Confirmed,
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
            format!("failed to save the outcome of reward transaction {hash}; do not pay again")
        })?;
    }
    ensure!(
        outcome == DispatchOutcome::Confirmed,
        "reward transaction {hash} has outcome {outcome:?}; do not pay again. \
         `resolve-submissions` finds the final result in verified blocks"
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
        authorized_height: prepared.authorized_height,
        expires_at_ms: signed_expiry_ms(&prepared.transaction)?,
        outcome: DispatchOutcome::Unresolved,
    };
    record_and_dispatch(path, state, record, prepared.deadline, || {
        let result = prepared
            .client
            .submit_transaction_and_wait(&prepared.transaction);
        if let Err(error) = &result {
            eprintln!("the node did not confirm the payment: {error:#}");
        }
        classify(hash, &result)
    })?;
    // Preserve the ordinary successful CLI receipt. A broken output stream cannot
    // turn a durable Confirmed outcome back into an unknown submission.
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
    use super::super::reward_chain::fixture::{Chain, treasury};
    use super::super::reward_state::HaltRecord;
    use super::*;
    use crate::commands::sorafs::tests::{TestContext, incentives_submission_fixture};
    use iroha::client::TransactionFinalityFailure;
    use iroha_data_model::{
        testing::native_finality::NativeFinalityFixture, transaction::TransactionBuilder,
    };
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    fn hash(label: &[u8]) -> TransactionHash {
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(label))
    }

    fn record() -> SubmissionRecord {
        SubmissionRecord {
            transaction_hash: hash(b"retained").to_string(),
            first_payout: 0,
            end_payout: 2,
            authorized_height: 2,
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
            DispatchOutcome::Confirmed,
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
            assert_eq!(result.is_ok(), outcome == DispatchOutcome::Confirmed);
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
    fn incentives_submission_rejects_a_second_payment_path_and_an_unknown_authorization() {
        let mut state = incentives_submission_fixture();
        state.submissions.push(record());
        state.submissions[0].first_payout = 1;
        validate_records(&state).unwrap();
        state.submissions[0].authorized_height = 0;
        assert!(validate_records(&state).is_err());
        state.submissions[0].authorized_height = 2;

        for (payout, valid) in [(0, true), (1, false)] {
            let content = PendingContent::Transfer { payout };
            state.pending_files =
                vec![PendingFile::new(Path::new("transfer.to"), content).unwrap()];
            assert_eq!(validate_records(&state).is_ok(), valid);
            let content = PendingContent::Instruction { payout };
            state.pending_files = vec![PendingFile::new(Path::new("reward.to"), content).unwrap()];
            validate_records(&state).unwrap();
        }
        for (end, valid) in [(1_u64, true), (2, false)] {
            state.pending_exports = Some(
                norito::json::from_value(norito::json!({
                    "first": 0,
                    "end": end,
                    "instruction_dir": "instructions",
                    "transfer_dir": "transfers",
                }))
                .unwrap(),
            );
            assert_eq!(validate_records(&state).is_ok(), valid);
        }
    }

    #[test]
    fn incentives_submission_records_the_signed_expiry() {
        let signer = treasury();
        let mut builder = TransactionBuilder::new(
            Chain::new().native.network_id(),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        builder.set_creation_time(Duration::from_millis(1_000));
        builder.set_ttl(Duration::from_millis(250));
        let state = incentives_submission_fixture();
        let transaction = builder
            .with_instructions([state.payout_transfer(&state.payouts[0]).unwrap()])
            .sign(signer.private_key());
        assert_eq!(signed_expiry_ms(&transaction).unwrap(), 1_250);
    }

    /// Ledger with one unresolved submission, authorized at the trusted checkpoint of `chain`.
    fn save_unresolved(path: &Path, chain: &Chain, hash: TransactionHash) -> IncentivesState {
        let mut state = incentives_submission_fixture();
        state.submissions.push(SubmissionRecord {
            transaction_hash: hash.to_string(),
            authorized_height: chain.trusted.checkpoint().height(),
            expires_at_ms: chain.time_ms(),
            ..record()
        });
        save_incentives_state(path, &state).unwrap();
        state
    }

    /// Resolve from the whole fixture chain.
    fn resolve(path: &Path, chain: &Chain) -> Result<Vec<SubmissionResult>> {
        resolve_submissions(path, |_, open| {
            chain.read(&open.into_iter().collect::<Vec<_>>())
        })
    }

    fn owed(state: &IncentivesState) -> Vec<InstructionBox> {
        state
            .payouts
            .iter()
            .map(|payout| state.payout_transfer(payout).unwrap())
            .collect()
    }

    #[test]
    fn incentives_crash_before_dispatch_is_resolved_from_verified_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ledger.json");
        let mut state = incentives_submission_fixture();
        let submitted = record();
        let expiry = submitted.expires_at_ms;
        let deadline = Instant::now() + Duration::from_secs(30);
        catch_unwind(AssertUnwindSafe(|| {
            record_and_dispatch(&path, &mut state, submitted, deadline, || {
                panic!("crash before dispatch")
            })
        }))
        .unwrap_err();

        // Block 2 precedes the expiry by one millisecond and block 3 is created exactly at it.
        let mut chain =
            Chain::from_genesis(NativeFinalityFixture::start_at("reward-chain", expiry - 2));
        assert_eq!(chain.time_ms(), expiry - 1);
        chain.idle();
        let saved = fs::read(&path).unwrap();
        let results = resolve(&path, &chain).unwrap();
        assert_eq!(results[0].outcome, DispatchOutcome::Unresolved);
        let missing = results[0].missing_evidence.as_deref().unwrap();
        assert!(missing.contains(&format!("created after {expiry} ms")));
        assert_eq!(fs::read(&path).unwrap(), saved);

        chain.idle();
        let results = resolve(&path, &chain).unwrap();
        assert_eq!(results[0].outcome, DispatchOutcome::Expired);
        assert!(results[0].missing_evidence.is_none());
        let state = load_incentives_state(&path).unwrap();
        assert_eq!(state.submissions[0].outcome, DispatchOutcome::Expired);

        // Nothing is left to resolve, so another run neither reads the chain nor saves.
        let saved = fs::read(&path).unwrap();
        let mut context = TestContext::new();
        IncentivesServiceResolveSubmissionsArgs {
            state: path.clone(),
            chain: RewardChainArgs {
                trusted_checkpoint: PathBuf::from("unused.nrt"),
                checkpoint_blake3: String::new(),
                finality_peer: Vec::new(),
                through_height: 0,
                proof_timeout: 0,
            },
            pretty: false,
        }
        .run(&mut context)
        .unwrap();
        assert_eq!(context.outputs(), ["[]"]);
        assert_eq!(fs::read(&path).unwrap(), saved);
    }

    #[test]
    fn incentives_resolve_records_the_result_of_the_finalized_block() {
        for (applied, outcome) in [
            (true, DispatchOutcome::Applied),
            (false, DispatchOutcome::Rejected),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("ledger.json");
            let mut chain = Chain::new();
            let transfers = owed(&incentives_submission_fixture());
            let hash = chain.pay(&treasury(), transfers, applied);
            let mut state = save_unresolved(&path, &chain, hash);
            // A halt stops payments, not the accounting of what already left.
            state.halted = Some(HaltRecord {
                reason: "incident".into(),
                halted_at_unix: 1,
            });
            save_incentives_state(&path, &state).unwrap();
            let results = resolve(&path, &chain).unwrap();
            assert_eq!(results[0].outcome, outcome);
            assert_eq!(results[0].block_height, Some(3));
            let resolved = load_incentives_state(&path).unwrap();
            assert_eq!(resolved.submissions[0].outcome, outcome);
            assert!(resolved.halted.is_some());
        }
    }

    /// The relays would stay unpaid, and every later owed transfer would be blocked.
    #[test]
    fn incentives_verified_blocks_correct_a_false_confirmation_of_a_node() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ledger.json");
        let mut chain = Chain::new();
        let mut state = save_unresolved(&path, &chain, hash(b"in no block"));
        state.submissions[0].outcome = DispatchOutcome::Confirmed;
        state.submissions[0].expires_at_ms = chain.time_ms() + 1;
        save_incentives_state(&path, &state).unwrap();
        chain.idle();
        let results = resolve(&path, &chain).unwrap();
        assert_eq!(results[0].outcome, DispatchOutcome::Confirmed);
        assert!(results[0].missing_evidence.is_some());

        // A block after the signed expiry proves that no block can hold the transaction.
        chain.idle();
        let results = resolve(&path, &chain).unwrap();
        assert_eq!(results[0].outcome, DispatchOutcome::Expired);
        let saved = load_incentives_state(&path).unwrap();
        assert_eq!(saved.submissions[0].outcome, DispatchOutcome::Expired);

        // A true confirmation becomes final in the same way.
        let hash = chain.pay(&treasury(), owed(&state), true);
        state.submissions[0].transaction_hash = hash.to_string();
        save_incentives_state(&path, &state).unwrap();
        let results = resolve(&path, &chain).unwrap();
        assert_eq!(results[0].outcome, DispatchOutcome::Applied);
    }

    #[test]
    fn incentives_resolve_never_replaces_a_final_result() {
        let mut chain = Chain::new();
        let transfers = owed(&incentives_submission_fixture());
        let hash = chain.pay(&treasury(), transfers, true);
        for (concurrent, accepted) in [
            (DispatchOutcome::Applied, true),
            (DispatchOutcome::Rejected, false),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("ledger.json");
            let mut state = save_unresolved(&path, &chain, hash);
            let result = resolve_submissions(&path, |_, _| {
                // The ledger is free while the chain is read, and another command uses it.
                let _lock = lock_state(&path).unwrap();
                state.submissions[0].outcome = concurrent;
                save_incentives_state(&path, &state).unwrap();
                chain.read(&[hash])
            });
            assert_eq!(result.is_ok(), accepted);
            let saved = load_incentives_state(&path).unwrap();
            assert_eq!(saved.submissions[0].outcome, concurrent);
        }
    }

    #[test]
    fn incentives_no_answer_of_a_node_releases_a_second_payment() {
        let expected = hash(b"expected");
        assert_eq!(
            classify(expected, &Ok(expected)),
            DispatchOutcome::Confirmed
        );
        assert_eq!(
            classify(expected, &Ok(hash(b"other"))),
            DispatchOutcome::Unresolved
        );
        for kind in ["Rejected", "Expired"] {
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
            assert_eq!(
                classify(expected, &Err(eyre::Report::new(failure))),
                DispatchOutcome::Unresolved
            );
        }
    }
}
