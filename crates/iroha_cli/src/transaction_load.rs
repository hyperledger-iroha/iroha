//! Bounded persistent open-loop transaction collection for the first-release scaling gate.
//!
//! This command writes account metadata and verifies every planned effect. The localnet
//! deployment, the lane policy and account routes, and the five-pair verdict belong to
//! `scripts/sumeragi_scaling_gate.py`. Failed collection never publishes a passing trace or
//! replays an ambiguous submission. Every request must also reach `StateApplied` on the required
//! local observer, at the global height, within the same drain clock.

use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

use eyre::{Result, WrapErr, bail, eyre};
use futures::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use iroha::{
    client::{
        AccountClient, AccountTransactionDraft, Client, FeeQuoteRequest, PreparedTransactionPayload,
    },
    config::Config,
    data_model::prelude::*,
};
use iroha_crypto::HashOf;
use iroha_torii_shared::PipelineTransactionStatusResponse;
use norito::json::{self, Value};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::{Run, RunContext};

mod allocation;
mod output;
mod resource;
mod signed_request;
mod terminal_receipt;
mod workload;

const NS: i64 = 1_000_000_000;
const MAX_ROWS: usize = 1_000_000;
const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 16 * 1024;
const MAX_ACCOUNTS: usize = 64;
const TRACE_SCHEMA: &str = "iroha.sumeragi.scaling.trace.v1";
const LOGICAL_DERIVATION: &str = "sha256(seed + ':' + cohort + ':' + decimal_sequence)";

type TransactionHash = HashOf<SignedTransaction>;
type Work<T> = FuturesUnordered<BoxFuture<'static, (usize, T)>>;
type Polls = BinaryHeap<Reverse<(i64, usize, ObservationScope)>>;
type ObservationResult = (
    ObservationScope,
    i64,
    Result<Option<PipelineTransactionStatusResponse>>,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ObservationScope {
    Global,
    Local,
}
impl ObservationScope {
    fn text(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Local => "local",
        }
    }
}

/// Collect a complete scheduled transaction cohort with persistent SDK clients.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// Required resource capture process and fixed sampling geometry.
    #[command(flatten)]
    resource: resource::Args,
    /// Fresh nonzero lowercase SHA-256-shaped identity for this exact native invocation.
    #[arg(long)]
    invocation_id: String,
    /// Pair index in the fixed five-pair experiment.
    #[arg(long)]
    pair_index: u8,
    /// Declared execution-lane variant; this command does not activate lanes.
    #[arg(long, value_enum)]
    variant: Variant,
    /// Exact lowercase SHA-256 pair seed supplied by the scaling runner.
    #[arg(long)]
    seed: String,
    /// Fixed decimal offers per second, independent of responses.
    #[arg(long)]
    offered_load_tps: String,
    /// Fixed decimal warmup duration, excluded from measurement.
    #[arg(long)]
    warmup_seconds: String,
    /// Fixed decimal measurement duration.
    #[arg(long)]
    measurement_seconds: String,
    /// Fixed warmup and postmeasurement drain duration, at most 300 seconds.
    #[arg(long)]
    drain_seconds: String,
    /// Maximum actual submission lag, at most one quarter of an arrival period.
    #[arg(long)]
    max_submission_lag_ms: String,
    /// Existing funded canonical accounts in fixed order; use a multiple of four, at most 64.
    /// Each nonzero cohort must contain complete pool rounds, with at most 1024 total writes per account.
    #[arg(long = "account-config", value_name = "PATH")]
    account_configs: Vec<PathBuf>,
    /// Required client configuration for the exact peer whose stopped Kura is inspected.
    /// Every request must be `StateApplied` on this peer before the original drain deadline.
    #[arg(long, value_name = "PATH")]
    local_observer_config: PathBuf,
    /// New strict trace path, published only after successful collection.
    #[arg(long, value_name = "PATH")]
    trace_out: PathBuf,
    /// New bounded diagnostic JSON-lines journal, retained on failure.
    #[arg(long, value_name = "PATH")]
    diagnostic_out: PathBuf,
    /// Maximum prepared or preparing requests ahead of the next scheduled offer.
    #[arg(long, default_value_t = 256)]
    preparation_lookahead: usize,
    /// Maximum concurrent quote/sign preparations.
    #[arg(long, default_value_t = 8)]
    preparation_concurrency: usize,
    /// Maximum time before an offer at which preparation can start.
    #[arg(long, default_value_t = 1000)]
    preparation_ahead_ms: u64,
    /// Maximum concurrent submission requests; saturation invalidates the trial.
    #[arg(long, default_value_t = 256)]
    max_submissions: usize,
    /// Maximum offered requests awaiting acknowledgment, global Applied, or local Applied.
    #[arg(long, default_value_t = 4096)]
    max_in_flight: usize,
    /// Maximum concurrent canonical global and peer-local status reads combined.
    #[arg(long, default_value_t = 64)]
    max_status_requests: usize,
    /// Fixed delay between completed nonterminal observations of one hash.
    #[arg(long, default_value_t = 50)]
    poll_interval_ms: u64,
    /// Maximum queued diagnostic events; saturation invalidates the trial.
    #[arg(long, default_value_t = 4096)]
    journal_capacity: usize,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum Variant {
    #[value(name = "one_lane")]
    OneLane,
    #[value(name = "four_lane")]
    FourLane,
}
impl Variant {
    fn text(self) -> &'static str {
        match self {
            Self::OneLane => "one_lane",
            Self::FourLane => "four_lane",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cohort {
    Warmup,
    Measurement,
}
impl Cohort {
    fn text(self) -> &'static str {
        match self {
            Self::Warmup => "warmup",
            Self::Measurement => "measurement",
        }
    }
}

#[derive(Clone, Debug)]
struct Planned {
    cohort: Cohort,
    sequence: usize,
    logical_id: String,
    scheduled_offset_ns: i64,
    account_index: usize,
}
impl Planned {
    fn value(&self) -> Value {
        norito::json!({"cohort": (self.cohort.text()), "sequence": (self.sequence),
            "logical_id": (self.logical_id), "scheduled_offset_ns": (self.scheduled_offset_ns),
            "account_index": (self.account_index)})
    }
}

#[derive(Debug)]
struct Record {
    plan: Planned,
    hash: Option<TransactionHash>,
    offer_ns: Option<i64>,
    acknowledgment_ns: Option<i64>,
    submission_finished: bool,
    applied: Option<(i64, u64)>,
    local_applied: Option<(i64, u64)>,
    failure: Option<String>,
    attempts: usize,
    local_attempts: usize,
}
impl Record {
    fn new(plan: Planned) -> Self {
        Self {
            plan,
            hash: None,
            offer_ns: None,
            acknowledgment_ns: None,
            submission_finished: false,
            applied: None,
            local_applied: None,
            failure: None,
            attempts: 0,
            local_attempts: 0,
        }
    }
    fn settled(&self) -> bool {
        self.submission_finished
            && matches!((self.applied, self.local_applied),
                (Some((_, global_height)), Some((_, local_height))) if global_height == local_height)
    }
    fn trace_value(&self) -> Result<Value> {
        if self.failure.is_some() {
            bail!("failed request cannot become a strict trace row");
        }
        if !self.settled() {
            bail!("strict trace requires matching global and peer-local StateApplied");
        }
        let hash = self
            .hash
            .ok_or_else(|| eyre!("scheduled request has no prepared hash"))?
            .to_string();
        let offer = self
            .offer_ns
            .ok_or_else(|| eyre!("scheduled request was never offered"))?;
        let ack = self
            .acknowledgment_ns
            .ok_or_else(|| eyre!("offered request has no admission acknowledgment"))?;
        let (applied, height) = self
            .applied
            .ok_or_else(|| eyre!("accepted request has no StateApplied"))?;
        Ok(
            norito::json!({"cohort": (self.plan.cohort.text()), "sequence": (self.plan.sequence),
            "logical_id": (self.plan.logical_id), "hash": hash,
            "scheduled_offset_ns": (self.plan.scheduled_offset_ns), "offer_offset_ns": offer,
            "submission_lag_ns": (offer - self.plan.scheduled_offset_ns),
            "acknowledgment": {"offset_ns": ack, "hash": hash, "status": "Accepted", "rejection": null},
            "applied": {"offset_ns": applied, "hash": hash, "scope": "global", "resolved_from": "state",
                "status": "Applied", "block_height": height}}),
        )
    }
    fn diagnostic_value(&self) -> Value {
        norito::json!({"event": "request_final", "plan": (self.plan.value()),
            "hash": (self.hash.map(|hash| hash.to_string())), "offer_offset_ns": (self.offer_ns),
            "acknowledgment_offset_ns": (self.acknowledgment_ns),
            "applied_offset_ns": (self.applied.map(|value| value.0)),
            "block_height": (self.applied.map(|value| value.1)), "status_attempts": (self.attempts),
            "local_applied_offset_ns": (self.local_applied.map(|value| value.0)),
            "local_block_height": (self.local_applied.map(|value| value.1)),
            "local_status_attempts": (self.local_attempts),
            "submission_finished": (self.submission_finished), "failure": (self.failure)})
    }
}

/// The three existing clock checks for one offer. Only failed checks format a diagnostic.
#[derive(Clone, Copy, Debug)]
enum OfferStage {
    Admission,
    BeforeJournal,
    BeforeTransport,
}

#[derive(Clone, Debug)]
struct Schedule {
    rate_numerator: u128,
    rate_denominator: u128,
    warmup_ns: i64,
    measurement_ns: i64,
    drain_ns: i64,
    lag_ns: i64,
}

/// Parse an exact nonnegative decimal without binary floating-point rounding.
fn decimal(value: &str) -> Result<(u128, u128)> {
    if value.is_empty() || value.len() > 48 || value.trim() != value {
        bail!("invalid bounded decimal");
    }
    let (base, exponent) = if let Some(position) = value.find(['e', 'E']) {
        (
            &value[..position],
            value[position + 1..]
                .parse::<i32>()
                .wrap_err("invalid decimal exponent")?,
        )
    } else {
        (value, 0)
    };
    if !(-18..=18).contains(&exponent) {
        bail!("decimal exponent exceeds bound");
    }
    let mut digits = String::new();
    let mut fraction = None;
    for ch in base.chars() {
        if ch == '.' && fraction.is_none() {
            fraction = Some(0_i32);
        } else if ch.is_ascii_digit() {
            digits.push(ch);
            if let Some(count) = &mut fraction {
                *count += 1;
            }
        } else {
            bail!("decimal must contain only unsigned base-ten digits");
        }
    }
    if digits.is_empty() {
        bail!("decimal has no digits");
    }
    let mut numerator = digits
        .parse::<u128>()
        .wrap_err("decimal exceeds integer bound")?;
    let scale = fraction.unwrap_or(0) - exponent;
    if scale.abs() > 18 {
        bail!("decimal precision exceeds 18 places");
    }
    let denominator = if scale >= 0 {
        10_u128.pow(scale.unsigned_abs())
    } else {
        numerator = numerator
            .checked_mul(10_u128.pow(scale.unsigned_abs()))
            .ok_or_else(|| eyre!("decimal overflow"))?;
        1
    };
    Ok((numerator, denominator))
}
fn decimal_ns(value: &str, units: u128) -> Result<i64> {
    let (numerator, denominator) = decimal(value)?;
    let scaled = numerator
        .checked_mul(units)
        .ok_or_else(|| eyre!("time overflow"))?;
    if scaled % denominator != 0 {
        bail!("time must represent exact integer nanoseconds");
    }
    i64::try_from(scaled / denominator).wrap_err("time exceeds signed nanosecond bound")
}
impl Schedule {
    fn from_args(args: &Args) -> Result<Self> {
        let (rate_numerator, rate_denominator) = decimal(&args.offered_load_tps)?;
        if rate_numerator == 0 {
            bail!("offered load must be positive");
        }
        let schedule = Self {
            rate_numerator,
            rate_denominator,
            warmup_ns: decimal_ns(&args.warmup_seconds, NS as u128)?,
            measurement_ns: decimal_ns(&args.measurement_seconds, NS as u128)?,
            drain_ns: decimal_ns(&args.drain_seconds, NS as u128)?,
            lag_ns: decimal_ns(&args.max_submission_lag_ms, 1_000_000)?,
        };
        if schedule.measurement_ns == 0 || !(1..=300 * NS).contains(&schedule.drain_ns) {
            bail!("measurement must be positive and drain must be in (0, 300] seconds");
        }
        let period_numerator = (NS as u128)
            .checked_mul(rate_denominator)
            .ok_or_else(|| eyre!("rate overflow"))?;
        if rate_numerator > period_numerator
            || u128::try_from(schedule.lag_ns)?
                .checked_mul(4)
                .and_then(|v| v.checked_mul(rate_numerator))
                .is_none_or(|v| v > period_numerator)
        {
            bail!("submission lag exceeds one quarter of an arrival period");
        }
        schedule
            .warmup_ns
            .checked_add(schedule.measurement_ns)
            .and_then(|v| v.checked_add(schedule.drain_ns * 2))
            .ok_or_else(|| eyre!("phase bounds overflow"))?;
        if schedule
            .count(Cohort::Warmup)?
            .checked_add(schedule.count(Cohort::Measurement)?)
            .is_none_or(|count| count > MAX_ROWS)
        {
            bail!("schedule exceeds one million requests");
        }
        Ok(schedule)
    }
    fn count(&self, cohort: Cohort) -> Result<usize> {
        let duration = match cohort {
            Cohort::Warmup => self.warmup_ns,
            Cohort::Measurement => self.measurement_ns,
        };
        let numerator = u128::try_from(duration)?
            .checked_mul(self.rate_numerator)
            .ok_or_else(|| eyre!("schedule count overflow"))?;
        let denominator = (NS as u128)
            .checked_mul(self.rate_denominator)
            .ok_or_else(|| eyre!("schedule count overflow"))?;
        usize::try_from(numerator.div_ceil(denominator)).wrap_err("schedule count overflow")
    }
    fn start(&self, cohort: Cohort) -> i64 {
        match cohort {
            Cohort::Warmup => -self.warmup_ns - self.drain_ns,
            Cohort::Measurement => 0,
        }
    }
    fn end(&self, cohort: Cohort) -> i64 {
        match cohort {
            Cohort::Warmup => -self.drain_ns,
            Cohort::Measurement => self.measurement_ns,
        }
    }
    fn deadline(&self, cohort: Cohort) -> i64 {
        match cohort {
            Cohort::Warmup => 0,
            Cohort::Measurement => self.measurement_ns + self.drain_ns,
        }
    }
    fn within_deadline(&self, cohort: Cohort, offset: i64) -> bool {
        offset < self.deadline(cohort)
            || (cohort == Cohort::Measurement && offset == self.deadline(cohort))
    }
    fn plan(&self, seed: &str, account_count: usize) -> Result<Vec<Record>> {
        if account_count == 0 {
            bail!("account pool is empty");
        }
        let account_offset = workload::account_offset(seed, account_count)?;
        let mut records = Vec::new();
        records.try_reserve(self.count(Cohort::Warmup)? + self.count(Cohort::Measurement)?)?;
        for cohort in [Cohort::Warmup, Cohort::Measurement] {
            for index in 0..self.count(cohort)? {
                let sequence = index + 1;
                let logical =
                    Sha256::digest(format!("{seed}:{}:{sequence}", cohort.text()).as_bytes());
                let offset = (index as u128)
                    .checked_mul(NS as u128)
                    .and_then(|v| v.checked_mul(self.rate_denominator))
                    .ok_or_else(|| eyre!("schedule offset overflow"))?
                    / self.rate_numerator;
                let scheduled_offset_ns = self
                    .start(cohort)
                    .checked_add(i64::try_from(offset)?)
                    .ok_or_else(|| eyre!("schedule offset overflow"))?;
                records.push(Record::new(Planned {
                    cohort,
                    sequence,
                    logical_id: hex::encode(logical),
                    scheduled_offset_ns,
                    account_index: (index % account_count + account_offset) % account_count,
                }));
            }
        }
        Ok(records)
    }
    fn offer(&self, plan: &Planned, now: i64, stage: OfferStage) -> Result<()> {
        let lag = now
            .checked_sub(plan.scheduled_offset_ns)
            .ok_or_else(|| eyre!("offer offset overflow"))?;
        if lag < 0 || lag > self.lag_ns || now >= self.end(plan.cohort) {
            // Reuse the failing observation. No extra clock read or journal event, and
            // only closed labels and fixed-width numbers enter the retained failure.
            let end = self.end(plan.cohort);
            let reason = if lag < 0 {
                "early"
            } else if now >= end {
                "phase_end"
            } else {
                "lag"
            };
            bail!(
                "missed fixed offer schedule or submission-lag bound \
                 stage={stage:?} reason={reason} cohort={} sequence={} due_ns={} \
                 observed_ns={now} lag_ns={lag} lag_budget_ns={} phase_end_ns={end}",
                plan.cohort.text(),
                plan.sequence,
                plan.scheduled_offset_ns,
                self.lag_ns,
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Bounds {
    lookahead: usize,
    preparations: usize,
    ahead_ns: i64,
    submissions: usize,
    in_flight: usize,
    observations: usize,
    poll_ns: i64,
}
impl Bounds {
    fn from_args(args: &Args) -> Result<Self> {
        for (name, value, maximum) in [
            ("preparation-lookahead", args.preparation_lookahead, 4096),
            ("preparation-concurrency", args.preparation_concurrency, 32),
            ("max-submissions", args.max_submissions, 4096),
            ("max-in-flight", args.max_in_flight, 16384),
            ("max-status-requests", args.max_status_requests, 256),
            ("journal-capacity", args.journal_capacity, 16384),
        ] {
            if value == 0 || value > maximum {
                bail!("{name} must be in 1..={maximum}");
            }
        }
        if !(1..=30_000).contains(&args.preparation_ahead_ms)
            || !(1..=10_000).contains(&args.poll_interval_ms)
        {
            bail!("preparation/poll duration exceeds its positive bound");
        }
        Ok(Self {
            lookahead: args.preparation_lookahead,
            preparations: args.preparation_concurrency,
            ahead_ns: i64::try_from(args.preparation_ahead_ms)? * 1_000_000,
            submissions: args.max_submissions,
            in_flight: args.max_in_flight,
            observations: args.max_status_requests,
            poll_ns: i64::try_from(args.poll_interval_ms)? * 1_000_000,
        })
    }
}

trait Clock: Send + Sync + 'static {
    fn now(&self) -> i64;
    fn sleep(self: Arc<Self>, offset: i64) -> BoxFuture<'static, i64>;
    fn timer_reached(&self, _offset: i64) {}
}
struct LiveClock {
    started: Instant,
    initial_offset: i64,
}
impl Clock for LiveClock {
    fn now(&self) -> i64 {
        self.initial_offset
            .saturating_add(i64::try_from(self.started.elapsed().as_nanos()).unwrap_or(i64::MAX))
    }
    fn sleep(self: Arc<Self>, offset: i64) -> BoxFuture<'static, i64> {
        async move {
            let delay = u64::try_from(offset.saturating_sub(self.initial_offset).max(0))
                .expect("nonnegative signed delay fits u64");
            tokio::time::sleep_until(self.started + Duration::from_nanos(delay)).await;
            offset
        }
        .boxed()
    }
}

struct Prepared<P> {
    payload: P,
    hash: TransactionHash,
    account_index: usize,
}
trait Backend: Send + Sync + 'static {
    type Payload: Send + Sync + 'static;
    fn prepare(
        self: Arc<Self>,
        plan: Planned,
    ) -> BoxFuture<'static, Result<Prepared<Self::Payload>>>;
    fn submit(
        self: Arc<Self>,
        payload: Prepared<Self::Payload>,
    ) -> BoxFuture<'static, Result<TransactionHash>>;
    fn observe(
        self: Arc<Self>,
        account_index: usize,
        hash: TransactionHash,
        scope: ObservationScope,
    ) -> BoxFuture<'static, Result<Option<PipelineTransactionStatusResponse>>>;
}
#[derive(Clone, Copy)]
struct ObservationRequest {
    index: usize,
    account_index: usize,
    hash: TransactionHash,
    scope: ObservationScope,
    deadline: i64,
}
#[derive(Clone, Copy, Debug)]
struct ObservationStarted {
    index: usize,
    scope: ObservationScope,
}

fn dispatch_observation<B: Backend, C: Clock>(
    backend: Arc<B>,
    clock: Arc<C>,
    started: tokio::sync::mpsc::Sender<ObservationStarted>,
    request: ObservationRequest,
) -> BoxFuture<'static, (usize, ObservationResult)> {
    async move {
        let result = async {
            // Reserve the bounded counter notification before dispatch. A queued
            // future is not an issued read and must not increment either counter.
            let permit = started
                .try_reserve()
                .map_err(|_| eyre!("bounded observation-start notification unavailable"))?;
            // This guard runs on first poll, immediately before the backend call,
            // including a backend whose future construction itself starts work.
            if clock.now() >= request.deadline {
                bail!("observation dispatch reached the fixed phase deadline");
            }
            let future = backend.observe(request.account_index, request.hash, request.scope);
            permit.send(ObservationStarted {
                index: request.index,
                scope: request.scope,
            });
            future.await
        }
        .await;
        (request.index, (request.scope, clock.now(), result))
    }
    .boxed()
}

fn record_observation_start(records: &mut [Record], started: ObservationStarted) -> Result<()> {
    let record = records
        .get_mut(started.index)
        .ok_or_else(|| eyre!("observation start has no scheduled request"))?;
    let attempts = match started.scope {
        ObservationScope::Global => &mut record.attempts,
        ObservationScope::Local => &mut record.local_attempts,
    };
    *attempts = attempts
        .checked_add(1)
        .ok_or_else(|| eyre!("observation issue counter overflow"))?;
    Ok(())
}

fn drain_observation_starts(
    records: &mut [Record],
    started: &mut tokio::sync::mpsc::Receiver<ObservationStarted>,
) -> Result<()> {
    while let Ok(event) = started.try_recv() {
        record_observation_start(records, event)?;
    }
    Ok(())
}

struct SdkBackend {
    clients: Vec<Client>,
    local_observer: Client,
    accounts: Vec<AccountClient>,
    metadata: Metadata,
    fee: FeePaymentIntent,
    journal: Arc<JournalSender>,
    warmup_count: usize,
}
impl Backend for SdkBackend {
    type Payload = signed_request::DurablyPrepared;
    fn prepare(
        self: Arc<Self>,
        plan: Planned,
    ) -> BoxFuture<'static, Result<Prepared<Self::Payload>>> {
        async move {
            let account = self.accounts[plan.account_index].clone();
            let mut metadata = self.metadata.clone();
            let logical_key = "scaling_logical_id".parse::<Name>()?;
            if metadata.contains(&logical_key) {
                bail!(
                    "transaction metadata reserves scaling_logical_id for exact workload identity"
                );
            }
            metadata.insert(logical_key, plan.logical_id.as_str());
            let executable = workload::executable(account.authority(), &plan)?;
            crate::validate_executable_fee_payment(&executable, &self.fee)?;
            let fee = self.fee.clone();
            let prepare_account = account.clone();
            let mut payload = tokio::task::spawn_blocking(move || {
                prepare_account
                    .prepare_transaction(AccountTransactionDraft::new(executable, fee, metadata))
            })
            .await??;
            let quote = account
                .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
                .await?;
            crate::validate_executable_fee_payment(&payload.instructions, &quote.intent)?;
            payload.fee_payment = quote.intent;
            let captured_plan = plan.clone();
            let warmup_count = self.warmup_count;
            let captured = tokio::task::spawn_blocking(move || {
                let transaction = account.sign_transaction(payload)?;
                signed_request::capture(&(transaction), captured_plan, warmup_count)
            })
            .await??;
            // Persistence latency counts against the unchanged preparation/offer
            // schedule. A failed or canceled receipt can never produce a payload.
            let encoded = captured.retain(self.journal.as_ref()).await?;
            Ok(Prepared {
                hash: encoded.hash(),
                payload: encoded,
                account_index: plan.account_index,
            })
        }
        .boxed()
    }
    fn submit(
        self: Arc<Self>,
        payload: Prepared<Self::Payload>,
    ) -> BoxFuture<'static, Result<TransactionHash>> {
        async move {
            let account_index = payload.account_index;
            let transport = payload.payload.into_transport(payload.hash)?;
            self.accounts[account_index]
                .submit_prepared_transaction_payload(&transport)
                .await
        }
        .boxed()
    }
    fn observe(
        self: Arc<Self>,
        account_index: usize,
        hash: TransactionHash,
        scope: ObservationScope,
    ) -> BoxFuture<'static, Result<Option<PipelineTransactionStatusResponse>>> {
        async move {
            match scope {
                ObservationScope::Global => {
                    self.clients[account_index]
                        .fetch_transaction_status_response_global(hash)
                        .await
                }
                ObservationScope::Local => {
                    self.local_observer
                        .fetch_transaction_status_response_local(hash)
                        .await
                }
            }
        }
        .boxed()
    }
}

/// Keep formatting out of the interval between the offer and transport checks.
struct Offer {
    index: usize,
    hash: TransactionHash,
    offset_ns: i64,
}
impl Offer {
    fn value(&self) -> Value {
        norito::json!({
            "event": "offer", "index": (self.index),
            "hash": (self.hash.to_string()), "offset_ns": (self.offset_ns)
        })
    }
}
trait Recorder: Send + Sync + 'static {
    fn record(&self, event: Value) -> Result<()>;
    fn record_offer(&self, offer: Offer) -> Result<()> {
        self.record(offer.value())
    }
}
enum JournalCommand {
    Record(Value),
    Offer(Offer),
    Barrier(mpsc::SyncSender<()>),
    // Box only the large request owner to keep every queue slot compact;
    // channel capacity and the canonical frame bound still limit retention.
    RetainSignedRequest(
        Box<signed_request::SignedRequest>,
        tokio::sync::oneshot::Sender<signed_request::DurableReceipt>,
    ),
}
struct JournalSender(mpsc::SyncSender<JournalCommand>);
impl JournalSender {
    async fn retain_signed_request(
        &self,
        request: signed_request::SignedRequest,
    ) -> Result<signed_request::DurableReceipt> {
        let (acknowledgment, completed) = tokio::sync::oneshot::channel();
        self.0
            .try_send(JournalCommand::RetainSignedRequest(
                Box::new(request),
                acknowledgment,
            ))
            .map_err(|_| eyre!("bounded signed request writer is saturated or unavailable"))?;
        completed
            .await
            .map_err(|_| eyre!("signed request did not receive durable acknowledgment"))
    }
}
impl Recorder for JournalSender {
    fn record(&self, event: Value) -> Result<()> {
        self.0
            .try_send(JournalCommand::Record(event))
            .map_err(|_| eyre!("bounded diagnostic writer is saturated or unavailable"))
    }
    fn record_offer(&self, offer: Offer) -> Result<()> {
        self.0
            .try_send(JournalCommand::Offer(offer))
            .map_err(|_| eyre!("bounded diagnostic writer is saturated or unavailable"))
    }
}
struct Journal {
    sender: Arc<JournalSender>,
    worker: std::thread::JoinHandle<Result<output::RetainedLoadFile>>,
}

fn bounded_write(
    writer: &mut impl Write,
    written: &mut usize,
    bytes: &[u8],
    limit: usize,
) -> Result<()> {
    let total = written
        .checked_add(bytes.len())
        .ok_or_else(|| eyre!("artifact byte count overflow"))?;
    if limit == 0 || limit > MAX_FILE_BYTES || total > limit {
        bail!("collector artifact exceeds its admitted allocation; truncation is forbidden");
    }
    writer.write_all(bytes)?;
    *written = total;
    Ok(())
}
impl Journal {
    fn start(
        path: &Path,
        capacity: usize,
        allocation: allocation::JournalAllocation,
    ) -> Result<Self> {
        #[cfg(test)]
        {
            Self::start_inner(path, capacity, allocation, None)
        }
        #[cfg(not(test))]
        {
            Self::start_inner(path, capacity, allocation)
        }
    }
    #[cfg(test)]
    fn start_with_post_sync_hook(
        path: &Path,
        capacity: usize,
        allocation: allocation::JournalAllocation,
        hook: impl FnMut(usize) + Send + 'static,
    ) -> Result<Self> {
        Self::start_inner(path, capacity, allocation, Some(Box::new(hook)))
    }
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Consume the move-only admitted journal reservation when starting its sole writer."
    )]
    fn start_inner(
        path: &Path,
        capacity: usize,
        allocation: allocation::JournalAllocation,
        #[cfg(test)] mut post_sync_hook: Option<Box<dyn FnMut(usize) + Send>>,
    ) -> Result<Self> {
        let limit = allocation.max_bytes;
        let original = output::JournalOutput::create(path, limit)?;
        let file = original.writer_file()?;
        let (sender, receiver) = mpsc::sync_channel::<JournalCommand>(capacity);
        let worker = std::thread::spawn(move || {
            let mut writer = terminal_receipt::DigestWriter::new(BufWriter::new(file));
            let mut written = 0;
            let mut retained_requests = BTreeSet::new();
            for command in receiver {
                let event = match command {
                    JournalCommand::Record(event) => event,
                    JournalCommand::Offer(offer) => offer.value(),
                    JournalCommand::RetainSignedRequest(request, acknowledgment) => {
                        if acknowledgment.is_closed() || !retained_requests.insert(request.index())
                        {
                            bail!("signed request acknowledgment is canceled or identity repeats");
                        }
                        #[cfg(test)]
                        let post_sync_index = request.index();
                        let receipt = request.persist(&mut writer, &mut written, limit)?;
                        #[cfg(test)]
                        if let Some(hook) = post_sync_hook.as_mut() {
                            hook(post_sync_index);
                        }
                        acknowledgment.send(receipt).map_err(|_| {
                            eyre!("signed request durable acknowledgment was canceled")
                        })?;
                        continue;
                    }
                    JournalCommand::Barrier(acknowledgment) => {
                        writer.flush()?;
                        writer.get_ref().sync_all()?;
                        let _ = acknowledgment.send(());
                        continue;
                    }
                };
                let mut bytes = json::to_vec(&event)?;
                if bytes.len() > MAX_EVENT_BYTES {
                    bail!("diagnostic event exceeds bounded record size");
                }
                // Reserve the entire JSONL record including its delimiter before writing.
                bytes.push(b'\n');
                bounded_write(&mut writer, &mut written, &bytes, limit)?;
            }
            writer.flush()?;
            writer.get_ref().sync_all()?;
            let (writer, identity) = writer.finish()?;
            drop(writer);
            original.seal(identity)
        });
        Ok(Self {
            sender: Arc::new(JournalSender(sender)),
            worker,
        })
    }
    fn blocking_record(&self, event: Value) -> Result<()> {
        self.sender
            .0
            .send(JournalCommand::Record(event))
            .map_err(|_| eyre!("diagnostic writer failed"))
    }
    fn flush_before_collection(&self) -> Result<()> {
        let (acknowledgment, completed) = mpsc::sync_channel(1);
        self.sender
            .0
            .send(JournalCommand::Barrier(acknowledgment))
            .map_err(|_| eyre!("diagnostic writer failed before collection"))?;
        completed
            .recv()
            .map_err(|_| eyre!("scheduled request journal did not reach durable storage"))
    }
    fn finish(self) -> Result<output::RetainedLoadFile> {
        drop(self.sender);
        self.worker
            .join()
            .map_err(|_| eyre!("diagnostic writer panicked"))?
    }
}

fn classify_observation(
    expected: TransactionHash,
    response: &PipelineTransactionStatusResponse,
    scope: ObservationScope,
) -> Result<Option<u64>> {
    if response.hash != expected.to_string() || response.scope != scope.text() {
        bail!("status response does not bind exact requested hash/scope");
    }
    match (
        response.status.kind.as_str(),
        response.resolved_from.as_str(),
    ) {
        ("Applied", "state") => response
            .status
            .block_height
            .filter(|height| *height > 0)
            .map(Some)
            .ok_or_else(|| eyre!("StateApplied has no positive authoritative height")),
        ("Rejected" | "Expired", "state") => {
            bail!("accepted transaction reached fixed state terminal failure")
        }
        ("Queued" | "Approved" | "Committed", "cache" | "queue" | "state")
        | ("Applied" | "Rejected" | "Expired", "cache" | "queue") => Ok(None),
        _ => bail!("unknown transaction status or provenance"),
    }
}

struct Submission {
    response_ns: i64,
    result: Result<TransactionHash>,
}

fn retain_failure(record: &mut Record, failure: &mut Option<String>, message: impl Into<String>) {
    let message = message.into();
    if record.failure.is_none() {
        record.failure = Some(message.clone());
    }
    if failure.is_none() {
        *failure = Some(message);
    }
}

/// Prepared payload storage and the exact hashes already seen in this run.
struct PreparationState<'a, P> {
    prepared: &'a mut BTreeMap<usize, Prepared<P>>,
    seen_hashes: &'a mut BTreeSet<TransactionHash>,
}

/// Cohort records and pending work updated by one completed operation.
struct CompletionState<'a, R> {
    records: &'a mut [Record],
    schedule: &'a Schedule,
    cohort: Cohort,
    recorder: &'a R,
    active: &'a mut BTreeSet<usize>,
    outstanding: &'a mut BTreeSet<usize>,
    polls: &'a mut Polls,
}

/// Fixed cohort geometry and the records collected under those bounds.
struct PhaseRun<'a> {
    schedule: &'a Schedule,
    bounds: &'a Bounds,
    records: &'a mut [Record],
    range: std::ops::Range<usize>,
    cohort: Cohort,
}

fn complete_preparation<P, R: Recorder>(
    index: usize,
    result: Result<Prepared<P>>,
    records: &mut [Record],
    PreparationState {
        prepared,
        seen_hashes,
    }: PreparationState<'_, P>,
    recorder: &R,
    now: i64,
    failure: &mut Option<String>,
) {
    match result {
        Ok(payload) => {
            records[index].hash = Some(payload.hash);
            if !seen_hashes.insert(payload.hash) {
                retain_failure(
                    &mut records[index],
                    failure,
                    "prepared transaction hash is duplicated within the run",
                );
            }
            if let Err(error) = recorder.record(norito::json!({"event": "prepared", "index": index,
                "hash": (payload.hash.to_string()), "offset_ns": now}))
            {
                retain_failure(&mut records[index], failure, error.to_string());
            }
            prepared.insert(index, payload);
        }
        Err(_) => retain_failure(
            &mut records[index],
            failure,
            "preparation failed; external error detail is not retained",
        ),
    }
}

fn complete_submission<R: Recorder>(
    index: usize,
    completed: &Submission,
    CompletionState {
        records,
        schedule,
        cohort,
        recorder,
        active,
        outstanding,
        ..
    }: CompletionState<'_, R>,
    failure: &mut Option<String>,
) {
    records[index].submission_finished = true;
    match completed.result {
        Ok(hash)
            if Some(hash) == records[index].hash
                && records[index]
                    .offer_ns
                    .is_some_and(|offer| offer <= completed.response_ns)
                && schedule.within_deadline(cohort, completed.response_ns) =>
        {
            records[index].acknowledgment_ns = Some(completed.response_ns);
            if let Err(error) = recorder.record(norito::json!({"event": "accepted", "index": index,
                            "hash": (hash.to_string()), "offset_ns": (completed.response_ns)}))
            {
                retain_failure(&mut records[index], failure, error.to_string());
            }
        }
        Ok(_) => retain_failure(
            &mut records[index],
            failure,
            "submission acknowledgment hash/time does not bind exact offered request",
        ),
        Err(_) => retain_failure(
            &mut records[index],
            failure,
            "submission failed or ambiguous; no replay; external error detail is not retained",
        ),
    }
    if records[index].settled() {
        active.remove(&index);
        outstanding.remove(&index);
    }
}

fn status_diagnostic(
    index: usize,
    offset: i64,
    expected: TransactionHash,
    response: &PipelineTransactionStatusResponse,
    scope: ObservationScope,
) -> Value {
    // Even a failed decoder or hostile test transport must not put arbitrary
    // remote text into durable evidence. Keep exact identity-match observations
    // and bounded status vocabulary; qualification still uses the full response.
    let source = match response.resolved_from.as_str() {
        "state" => "state",
        "cache" => "cache",
        "queue" => "queue",
        _ => "unknown",
    };
    let status = match response.status.kind.as_str() {
        "Queued" => "Queued",
        "Approved" => "Approved",
        "Committed" => "Committed",
        "Applied" => "Applied",
        "Rejected" => "Rejected",
        "Expired" => "Expired",
        _ => "unknown",
    };
    match scope {
        ObservationScope::Global => {
            norito::json!({"event": "status", "index": index, "offset_ns": offset,
            "expected_hash": (expected.to_string()), "hash_matches": (response.hash == expected.to_string()),
            "global_scope_matches": (response.scope == "global"), "resolved_from": source,
            "status": status, "block_height": (response.status.block_height)})
        }
        ObservationScope::Local => {
            norito::json!({"event": "local_status", "index": index, "offset_ns": offset,
            "expected_hash": (expected.to_string()), "hash_matches": (response.hash == expected.to_string()),
            "local_scope_matches": (response.scope == "local"), "resolved_from": source,
            "status": status, "block_height": (response.status.block_height)})
        }
    }
}

fn complete_observation<R: Recorder>(
    index: usize,
    scope: ObservationScope,
    offset: i64,
    result: Result<Option<PipelineTransactionStatusResponse>>,
    CompletionState {
        records,
        schedule,
        cohort,
        recorder,
        active,
        outstanding,
        polls,
    }: CompletionState<'_, R>,
    poll_ns: i64,
    failure: &mut Option<String>,
) -> Result<()> {
    let hash = records[index]
        .hash
        .ok_or_else(|| eyre!("observation lost its exact hash"))?;
    let outcome = result.and_then(|response| {
        if let Some(response) = response {
            recorder.record(status_diagnostic(index, offset, hash, &response, scope))?;
            classify_observation(hash, &response, scope)
        } else {
            recorder.record(
                norito::json!({"event": (match scope { ObservationScope::Global => "status_missing", ObservationScope::Local => "local_status_missing" }), "index": index, "offset_ns": offset,
                            "hash": (hash.to_string())}),
            )?;
            Ok(None)
        }
    });
    match outcome {
        Ok(Some(height))
            if records[index].offer_ns.is_some_and(|offer| offset > offer)
                && schedule.within_deadline(cohort, offset) =>
        {
            match scope {
                ObservationScope::Global => records[index].applied = Some((offset, height)),
                ObservationScope::Local => records[index].local_applied = Some((offset, height)),
            }
            if let (Some((_, global_height)), Some((_, local_height))) =
                (records[index].applied, records[index].local_applied)
                && global_height != local_height
            {
                retain_failure(
                    &mut records[index],
                    failure,
                    "global and peer-local StateApplied disagree on the exact block height",
                );
            }
            if records[index].settled() {
                active.remove(&index);
                outstanding.remove(&index);
            }
        }
        Ok(Some(_)) => retain_failure(
            &mut records[index],
            failure,
            "StateApplied observation is outside its exact offer/deadline window",
        ),
        Ok(None) => polls.push(Reverse((offset.saturating_add(poll_ns), index, scope))),
        Err(_) => retain_failure(
            &mut records[index],
            failure,
            "authoritative observation failed; external error detail is not retained",
        ),
    }
    Ok(())
}

async fn collect_phase<B: Backend, C: Clock, R: Recorder>(
    backend: Arc<B>,
    clock: Arc<C>,
    recorder: Arc<R>,
    PhaseRun {
        schedule,
        bounds,
        records,
        range,
        cohort,
    }: PhaseRun<'_>,
    seen_hashes: &mut BTreeSet<TransactionHash>,
) -> Result<()> {
    let deadline = schedule.deadline(cohort);
    let mut preparations: Work<Result<Prepared<B::Payload>>> = Work::new();
    let mut submissions: Work<Submission> = Work::new();
    let mut observations: Work<ObservationResult> = Work::new();
    let mut prepared = BTreeMap::new();
    let mut active = BTreeSet::new();
    let mut outstanding = BTreeSet::new();
    let mut polls = BinaryHeap::new();
    // At most one start can be pending for each slot in the original combined
    // observation pool. These internal notifications are not new journal rows.
    let (observation_start_tx, mut observation_start_rx) =
        tokio::sync::mpsc::channel::<ObservationStarted>(bounds.observations);
    let mut next_prepare = range.start;
    let mut next_offer = range.start;
    let mut failure = None;

    loop {
        drain_observation_starts(records, &mut observation_start_rx)?;
        // Give a signed, due offer the first poll when both pools have space.
        // At capacity and at phase close, consume ready replies first so their
        // recorded completion times can release slots on this exact boundary.
        let scheduled =
            (next_offer < range.end).then(|| records[next_offer].plan.scheduled_offset_ns);
        let offer_due =
            || scheduled.is_some_and(|offset| (offset..deadline).contains(&clock.now()));
        let dispatch_first = |submitting: usize, pending: usize| {
            submitting < bounds.submissions
                && pending < bounds.in_flight
                && prepared.contains_key(&next_offer)
                && offer_due()
        };
        while (failure.is_some() || !dispatch_first(submissions.len(), outstanding.len()))
            && let Some(Some((index, completed))) = submissions.next().now_or_never()
        {
            complete_submission(
                index,
                &completed,
                CompletionState {
                    records,
                    schedule,
                    cohort,
                    recorder: recorder.as_ref(),
                    active: &mut active,
                    outstanding: &mut outstanding,
                    polls: &mut polls,
                },
                &mut failure,
            );
        }
        while (failure.is_some() || !dispatch_first(submissions.len(), outstanding.len()))
            && let Some(Some((index, (scope, offset, result)))) = observations.next().now_or_never()
        {
            // Polling a future may dispatch and complete a read in one step.
            drain_observation_starts(records, &mut observation_start_rx)?;
            complete_observation(
                index,
                scope,
                offset,
                result,
                CompletionState {
                    records,
                    schedule,
                    cohort,
                    recorder: recorder.as_ref(),
                    active: &mut active,
                    outstanding: &mut outstanding,
                    polls: &mut polls,
                },
                bounds.poll_ns,
                &mut failure,
            )?;
        }
        // Also drain starts from futures which dispatched but are still pending.
        drain_observation_starts(records, &mut observation_start_rx)?;
        let now = clock.now();
        let closing = now >= deadline;
        if failure.is_none() && !closing {
            while !(offer_due() && prepared.contains_key(&next_offer))
                && next_prepare < range.end
                && preparations.len() < bounds.preparations
                && next_prepare - next_offer < bounds.lookahead
                && records[next_prepare]
                    .plan
                    .scheduled_offset_ns
                    .saturating_sub(bounds.ahead_ns)
                    <= now
            {
                let index = next_prepare;
                let future = backend.clone().prepare(records[index].plan.clone());
                preparations.push(async move { (index, future.await) }.boxed());
                next_prepare += 1;
            }
            // A completed signer can become ready on the offer timer itself. Consume
            // ready results before deciding whether this original slot is usable.
            while !(offer_due() && prepared.contains_key(&next_offer))
                && let Some(Some((index, result))) = preparations.next().now_or_never()
            {
                complete_preparation(
                    index,
                    result,
                    records,
                    PreparationState {
                        prepared: &mut prepared,
                        seen_hashes,
                    },
                    recorder.as_ref(),
                    clock.now(),
                    &mut failure,
                );
            }
            let now = clock.now();
            if failure.is_none()
                && next_offer < range.end
                && records[next_offer].plan.scheduled_offset_ns <= now
                && (prepared.contains_key(&next_offer)
                    || now
                        >= records[next_offer]
                            .plan
                            .scheduled_offset_ns
                            .saturating_add(schedule.lag_ns))
            {
                let index = next_offer;
                let admission = schedule.offer(&records[index].plan, now, OfferStage::Admission);
                let can_offer = admission.and_then(|()| {
                    if submissions.len() >= bounds.submissions || outstanding.len() >= bounds.in_flight {
                        bail!("bounded submission or outstanding observation capacity exhausted at fixed offer");
                    }
                    if !prepared.contains_key(&index) { bail!("signed transaction was not ready at its fixed offer"); }
                    Ok(())
                });
                if let Err(error) = can_offer {
                    retain_failure(&mut records[index], &mut failure, error.to_string());
                } else {
                    let payload = prepared
                        .remove(&index)
                        .ok_or_else(|| eyre!("prepared request disappeared"))?;
                    // Poll this exact submission immediately. Enqueuing it first
                    // would let older, already-woken futures run ahead of it.
                    let offset = clock.now();
                    let plan = &records[index].plan;
                    let before_journal = schedule.offer(plan, offset, OfferStage::BeforeJournal);
                    let start = before_journal.and_then(|()| {
                        recorder.record_offer(Offer {
                            index,
                            hash: payload.hash,
                            offset_ns: offset,
                        })?;
                        // A delayed journal must not authorize a late send.
                        schedule.offer(plan, clock.now(), OfferStage::BeforeTransport)
                    });
                    if let Err(error) = start {
                        retain_failure(&mut records[index], &mut failure, error.to_string());
                        continue;
                    }
                    let request = backend.clone().submit(payload);
                    let clock = clock.clone();
                    let mut submission = async move {
                        let result = request.await;
                        (
                            index,
                            Submission {
                                response_ns: clock.now(),
                                result,
                            },
                        )
                    }
                    .boxed();
                    let immediate = submission.as_mut().now_or_never();
                    records[index].offer_ns = Some(offset);
                    active.insert(index);
                    outstanding.insert(index);
                    for scope in [ObservationScope::Global, ObservationScope::Local] {
                        polls.push(Reverse((offset, index, scope)));
                    }
                    if let Some((_, completed)) = immediate {
                        // A first poll can finish at the next offer boundary.
                        // Account for any known failure before admitting more.
                        complete_submission(
                            index,
                            &completed,
                            CompletionState {
                                records,
                                schedule,
                                cohort,
                                recorder: recorder.as_ref(),
                                active: &mut active,
                                outstanding: &mut outstanding,
                                polls: &mut polls,
                            },
                            &mut failure,
                        );
                    } else {
                        submissions.push(submission);
                    }
                    next_offer += 1;
                    continue;
                }
            }
        }

        let prioritize_offer = failure.is_none()
            && prepared.contains_key(&next_offer)
            && submissions.len() < bounds.submissions
            && outstanding.len() < bounds.in_flight;
        while !closing
            && observations.len() < bounds.observations
            && !(prioritize_offer && offer_due())
        {
            let Some(Reverse((due, index, scope))) = polls.peek().copied() else {
                break;
            };
            if due > now {
                break;
            }
            polls.pop();
            let observed = match scope {
                ObservationScope::Global => records[index].applied,
                ObservationScope::Local => records[index].local_applied,
            };
            if !active.contains(&index) || observed.is_some() {
                continue;
            }
            let hash = records[index]
                .hash
                .ok_or_else(|| eyre!("offered request lost its exact hash"))?;
            let account = records[index].plan.account_index;
            // One poll of FuturesUnordered can start several pending reads.
            // Start each here so a signed offer that becomes due during
            // dispatch takes priority before we start another scope.
            let mut observation = dispatch_observation(
                backend.clone(),
                clock.clone(),
                observation_start_tx.clone(),
                ObservationRequest {
                    index,
                    account_index: account,
                    hash,
                    scope,
                    deadline,
                },
            );
            if let Some(completed) = observation.as_mut().now_or_never() {
                // Preserve the original completion time and charge this slot
                // until the ordinary completion path consumes its result.
                observations.push(futures::future::ready(completed).boxed());
            } else {
                observations.push(observation);
            }
        }

        if failure.is_none()
            && next_offer == range.end
            && active.is_empty()
            && submissions.is_empty()
            && observations.is_empty()
            && preparations.is_empty()
            && cohort == Cohort::Warmup
        {
            break;
        }
        if failure.is_some()
            && active.is_empty()
            && submissions.is_empty()
            && observations.is_empty()
            && preparations.is_empty()
        {
            break;
        }
        let mut wake = deadline;
        if failure.is_none() && next_offer < range.end {
            let scheduled = records[next_offer].plan.scheduled_offset_ns;
            let offer_wake = if scheduled <= now && !prepared.contains_key(&next_offer) {
                scheduled.saturating_add(schedule.lag_ns)
            } else {
                scheduled
            };
            wake = wake.min(offer_wake);
        }
        if failure.is_none()
            && next_prepare < range.end
            && preparations.len() < bounds.preparations
            && next_prepare - next_offer < bounds.lookahead
        {
            wake = wake.min(
                records[next_prepare]
                    .plan
                    .scheduled_offset_ns
                    .saturating_sub(bounds.ahead_ns),
            );
        }
        if observations.len() < bounds.observations
            && let Some(Reverse((due, _, _))) = polls.peek()
        {
            wake = wake.min(*due);
        }
        let timer = clock.clone().sleep(wake.max(now));
        // The timer below wakes this task. Recheck the clock on every poll:
        // a select guard alone only runs before the first sleep, so a reply
        // waking alongside the offer timer could otherwise take precedence.
        tokio::select! {
            biased;
            () = std::future::poll_fn(|_| {
                if offer_due() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
            }), if prioritize_offer => continue,
            Some(started) = observation_start_rx.recv() => {
                record_observation_start(records, started)?;
            }
            Some((index, completed)) = submissions.next(), if !submissions.is_empty() => {
                complete_submission(index, &completed, CompletionState { records, schedule, cohort, recorder: recorder.as_ref(), active: &mut active, outstanding: &mut outstanding, polls: &mut polls }, &mut failure);
            }
            Some((index, result)) = preparations.next(), if !preparations.is_empty() => {
                complete_preparation(index, result, records, PreparationState { prepared: &mut prepared, seen_hashes },
                    recorder.as_ref(), clock.now(), &mut failure);
            }

            Some((index, (scope, offset, result))) = observations.next(), if !observations.is_empty() => {
                drain_observation_starts(records, &mut observation_start_rx)?;
                complete_observation(index, scope, offset, result, CompletionState { records, schedule, cohort, recorder: recorder.as_ref(), active: &mut active, outstanding: &mut outstanding, polls: &mut polls }, bounds.poll_ns, &mut failure)?;
            }
            reached = timer => {
                if closing {
                    // The biased arms above consume all already-ready completions,
                    // retaining their captured timestamps, before final accounting.
                    // Measurement accepts exactly T+D; warmup still requires <0.
                    for index in range.clone() {
                        if !records[index].settled() {
                            retain_failure(&mut records[index], &mut failure,
                                "scheduled request unsettled at fixed phase deadline");
                        }
                    }
                    break;
                }
                clock.timer_reached(reached);
            }
        }
    }
    if let Some(failure) = failure {
        bail!(failure);
    }
    for index in range {
        if !records[index].settled() || records[index].failure.is_some() {
            bail!("phase has an incomplete scheduled request");
        }
    }
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Consume the move-only admitted trace reservation at its sole publication attempt."
)]
fn publish_trace(
    path: &Path,
    args: &Args,
    records: &[Record],
    allocation: allocation::TraceAllocation,
) -> Result<output::RetainedLoadFile> {
    let limit = allocation.max_bytes;
    // Retain the original parent and stage descriptor through no-replace publication.
    // On failure the owned partial file remains diagnostic evidence.
    let mut staged = output::TraceOutput::create(path, limit)?;
    let mut writer = terminal_receipt::DigestWriter::new(BufWriter::new(staged.file_mut()));
    let mut written = 0;
    let header = norito::json!({"schema": TRACE_SCHEMA, "pair_index": (args.pair_index),
        "variant": (args.variant.text()), "seed": (args.seed),
        "clock": "monotonic_nanoseconds_relative_to_measurement_start",
        "logical_id_derivation": LOGICAL_DERIVATION,
        "transaction_hash_source": "iroha_data_model::transaction::SignedTransaction::hash"});
    let mut bytes = json::to_vec(&header)?;
    if bytes.pop() != Some(b'}') {
        bail!("trace header did not encode as a JSON object");
    }
    bounded_write(&mut writer, &mut written, &bytes, limit)?;
    bounded_write(&mut writer, &mut written, b",\"transactions\":[", limit)?;
    for (index, record) in records.iter().enumerate() {
        if index != 0 {
            bounded_write(&mut writer, &mut written, b",", limit)?;
        }
        bounded_write(
            &mut writer,
            &mut written,
            &json::to_vec(&record.trace_value()?)?,
            limit,
        )?;
    }
    bounded_write(&mut writer, &mut written, b"]}\n", limit)?;
    let (writer, expected) = writer.finish()?;
    drop(writer);
    let published = staged.publish()?;
    if published.identity()? != expected {
        bail!("trace readback differs from written bytes");
    }
    Ok(published)
}

fn load_client(config: Config) -> Result<Client> {
    // Bursts of status reads leave pooled HTTP/1 connections idle. A later
    // scheduled read can race Torii closing one at its next-header deadline.
    // Keep the SDK context and close each exchange instead of retrying a
    // failed observation or an ambiguous signed submission.
    Ok(Client::builder(config)
        .headers(std::collections::HashMap::from([(
            "Connection".to_owned(),
            "close".to_owned(),
        )]))
        .build()?)
}

fn local_observer_client(observer: Config, source: &Config) -> Result<Client> {
    if observer.network_id != source.network_id || observer.chain != source.chain {
        bail!("local observer changes the selected chain or genesis network");
    }
    load_client(observer)
}

impl Run for Args {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        terminal_receipt::validate_invocation(&self.invocation_id)?;
        if context.input_instructions() || context.output_instructions() {
            bail!("transaction load does not accept instruction stdin/stdout modes");
        }
        if !(1..=5).contains(&self.pair_index)
            || self.seed.len() != 64
            || !self
                .seed
                .bytes()
                .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
        {
            bail!("load requires a five-pair index and canonical lowercase SHA-256 seed");
        }
        if self.trace_out == self.diagnostic_out || self.trace_out.try_exists()? {
            bail!("trace and diagnostic outputs must be distinct, absent files");
        }
        let schedule = Schedule::from_args(&self)?;
        let bounds = Bounds::from_args(&self)?;
        let resource_plan = resource::Plan::new(&self.resource, &schedule, &bounds)?;
        let expected_budget =
            allocation::Expected::new(&self, &schedule, resource_plan.interval_ns)?;
        let configs = if self.account_configs.is_empty() {
            vec![context.config().clone()]
        } else {
            if self.account_configs.len() > MAX_ACCOUNTS {
                bail!("account pool exceeds {MAX_ACCOUNTS}");
            }
            self.account_configs
                .iter()
                .map(|path| {
                    Config::load_file(path)
                        .map_err(|_| eyre!("account configuration cannot be loaded"))
                })
                .collect::<Result<Vec<_>>>()?
        };
        let mut clients = Vec::new();
        let mut accounts = Vec::new();
        let mut authorities = BTreeSet::new();
        for config in configs {
            if config.network_id != context.config().network_id
                || config.chain != context.config().chain
            {
                bail!("account pool changes the selected network");
            }
            let client = load_client(config)?;
            let account = client
                .account_client()
                .map_err(|_| eyre!("account context cannot be bound"))?;
            if !authorities.insert(account.authority().clone()) {
                bail!("account pool duplicates a signing authority");
            }
            clients.push(client);
            accounts.push(account);
        }
        let observer_config = Config::load_file(&self.local_observer_config)
            .map_err(|_| eyre!("required local observer configuration cannot be loaded"))?;
        let local_observer = local_observer_client(observer_config, context.config())?;
        workload::validate_schedule(&schedule, accounts.len())?;
        let mut records = schedule.plan(&self.seed, accounts.len())?;
        // Deployment evidence owns peer identity. Endpoint paths and transport errors
        // can carry secrets, so the journal binds only the public account pool.
        let public_accounts: Vec<Value> = accounts
            .iter()
            .map(|account| norito::json!({"authority": (account.authority().to_string())}))
            .collect();
        let metadata = context.transaction_metadata().cloned().unwrap_or_default();
        let fee = context.transaction_fee_payment()?;
        let warmup_count = schedule.count(Cohort::Warmup)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(bounds.preparations)
            .enable_all()
            .build()?;
        // One retained child admits every output allocation before any writer
        // or capture directory can be opened. Its original deadline stays armed.
        let (resource_session, writers) = runtime.block_on(resource::Session::admit(
            &self.resource,
            resource_plan,
            expected_budget,
        ))?;
        resource_session.check_admission_deadline()?;
        let allocations = writers.value();
        let journal = Journal::start(&self.diagnostic_out, self.journal_capacity, writers.journal)?;
        let backend = Arc::new(SdkBackend {
            clients,
            local_observer,
            accounts,
            metadata,
            fee,
            journal: journal.sender.clone(),
            warmup_count,
        });
        journal.blocking_record(norito::json!({"event": "plan", "schema": "iroha.sumeragi.scaling.collector_journal.v1",
            "pair_index": (self.pair_index), "variant": (self.variant.text()), "seed": (self.seed),
            "allocations": allocations,
            "accounts": public_accounts, "account_selection": (workload::ACCOUNT_SELECTION),
            "local_applied_required": true,
            "workload": (workload::WORKLOAD_ID), "max_effects_per_account": (workload::MAX_EFFECTS_PER_ACCOUNT),
            "scheduled_requests": (records.len()), "warmup_ns": (schedule.warmup_ns), "measurement_ns": (schedule.measurement_ns),
            "drain_ns": (schedule.drain_ns), "submission_lag_bound_ns": (schedule.lag_ns),
            "preparation_lookahead": (bounds.lookahead), "preparation_concurrency": (bounds.preparations),
            "preparation_ahead_ns": (bounds.ahead_ns), "max_submissions": (bounds.submissions),
            "max_in_flight": (bounds.in_flight), "max_status_requests": (bounds.observations), "poll_interval_ns": (bounds.poll_ns)}))?;
        journal.flush_before_collection()?;
        let outcome = runtime.block_on(async {
            resource_session.preflight(resource_plan, journal.sender.as_ref()).await?;
            // These rows are still durable before Clock starts, but cannot spend
            // or reset the one admission/preflight deadline.
            for (index, record) in records.iter().enumerate() {
                journal.blocking_record(norito::json!({"event": "scheduled", "index": index, "plan": (record.plan.value())}))?;
            }
            journal.flush_before_collection()?;
            for client in backend.clients.iter().chain(std::iter::once(&backend.local_observer)) {
                client.refresh_capabilities().await.map_err(|_| {
                    eyre!("capability preflight failed; external error detail is not retained")
                })?;
            }
            // The blocking SDK rejects even block_in_place on an entered runtime.
            // Await each original signer's one-shot query before starting the clock.
            let baselines = workload::preflight(backend.as_ref(), &records, journal.sender.as_ref()).await?;
            let initial_offset = schedule
                .start(Cohort::Warmup)
                .checked_sub(bounds.ahead_ns)
                .ok_or_else(|| eyre!("collector clock origin overflows"))?;
            let clock = Arc::new(LiveClock {
                started: Instant::now(),
                initial_offset,
            });
            let recorder = journal.sender.clone();
            recorder.record(
                norito::json!({"event": "clock_started", "initial_offset_ns": initial_offset}),
            )?;
            let warmup_end = schedule.count(Cohort::Warmup)?;
            let total = records.len();
            let mut hashes = BTreeSet::new();
            // Both futures run to completion: a failed probe must not cancel an
            // in-flight submission or erase its bounded transaction drain.
            let transactions = async {
                collect_phase(
                    backend.clone(),
                    clock.clone(),
                    recorder.clone(),
                    PhaseRun { schedule: &schedule, bounds: &bounds, records: &mut records, range: 0..warmup_end, cohort: Cohort::Warmup },
                    &mut hashes,
                )
                .await?;
                collect_phase(
                    backend.clone(),
                    clock.clone(),
                    recorder.clone(),
                    PhaseRun { schedule: &schedule, bounds: &bounds, records: &mut records, range: warmup_end..total, cohort: Cohort::Measurement },
                    &mut hashes,
                )
                .await?;
                Ok::<(), eyre::Report>(())
            };
            let sampling = resource_session.collect(clock.clone(), recorder.clone(), resource_plan);
            let (transaction_outcome, resource_outcome) = futures::join!(transactions, sampling);
            transaction_outcome?;
            recorder.record(norito::json!({"event": "workload_postconditions_started"}))?;
            workload::verify(backend.as_ref(), &records, &baselines, recorder.as_ref()).await?;
            resource_outcome
        });
        for record in &mut records {
            if !record.settled() && record.failure.is_none() {
                record.failure = Some(
                    if record.offer_ns.is_some() {
                        "offered request remains unsettled after collector failure"
                    } else {
                        "scheduled request was not offered after collector failure"
                    }
                    .to_owned(),
                );
            }
            journal.blocking_record(record.diagnostic_value())?;
        }
        journal.blocking_record(
            norito::json!({"event": "collection_finished", "passed": (outcome.is_ok()),
            "failure": (outcome.as_ref().err().map(ToString::to_string))}),
        )?;
        // Release the backend's sender before joining the sole journal owner.
        drop(backend);
        let journal = journal.finish()?;
        outcome?;
        let trace = publish_trace(&self.trace_out, &self, &records, writers.trace)?;
        terminal_receipt::emit(
            &self,
            records.len(),
            journal,
            trace,
            &mut std::io::stdout().lock(),
        )
    }
}

#[cfg(test)]
mod tests;
