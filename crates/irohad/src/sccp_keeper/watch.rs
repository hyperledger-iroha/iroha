//! Independent bounded destination discovery and original-state forgery submission.

use std::{
    ops::Bound::{Excluded, Unbounded},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use iroha_allocation::{AllocationBudget, AllocationReservation};
use iroha_core::smartcontracts::isi::sccp::{forgery, read::native::SccpNativeReadControl};
use iroha_data_model::{
    isi::sccp::SubmitSccpForgeryEvidenceV1, sccp::deployment::SccpDeploymentV1,
};
use iroha_sccp::{
    ton_watch,
    v1::{
        destination_abi::*,
        evm_abi::{CommitteeViewV1, decode_committee_state_return},
    },
};
use iroha_sccp_rpc::{
    RpcError,
    evm::{
        BlockId, BlockTag, DestinationLogDirection, DestinationLogPage, DestinationReceiptCursor,
        EvmCallRequest, EvmLog, MAX_DESTINATION_LOG_BLOCKS, decode_certificate,
    },
    ton::AccountId as TonAccount,
};

use super::*;

const SCAN_PAGE: usize = 64;
const EVM_RECHECK_BLOCKS: u64 = 64;
/// Bound receipt requests per range even with a long or fast poll.
const EVM_RECEIPT_PAGES: usize = 4;
const CURSOR_POOL_BYTES: usize = 8 << 20;
const SOURCE_POOL_BYTES: usize = 128 << 20;
const ALERT_LEAD_MS: u64 = 3 * 24 * 60 * 60 * 1000;

/// The default wallet closes sends before the destination freezes. Missing time for a full
/// nominal transfer means the operator must check the rotation chain immediately.
fn send_alert_due(now_ms: u64, last_send_ms: Option<u64>) -> bool {
    last_send_ms.is_none_or(|last| now_ms >= last.saturating_sub(ALERT_LEAD_MS))
}

/// A later, unknown generation must not hide the original rotation (§5.1).
/// Remember just the earliest generation to retry and the newest page that
/// needs it. A descending scan from that page also covers every older one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Deferred<T> {
    generation: u64,
    newest: T,
}

impl<T: Copy> Deferred<T> {
    fn record(saved: &mut Option<Self>, generation: u64, page: T, height: impl Fn(T) -> u64) {
        let pending = saved.get_or_insert(Self {
            generation,
            newest: page,
        });
        pending.generation = pending.generation.min(generation);
        if height(page) > height(pending.newest) {
            pending.newest = page;
        }
    }

    fn resume(
        saved: &mut Option<Self>,
        current: u64,
        older: &mut Option<T>,
        height: impl Fn(T) -> u64,
    ) {
        if let Some(pending) = saved.take_if(|p| p.generation <= current)
            && older.is_none_or(|cursor| height(cursor) < height(pending.newest))
        {
            *older = Some(pending.newest);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EvmCursor {
    /// First block of the next recent scan, including the reorganisation overlap.
    next: Option<u64>,
    /// Last block still pending in the independent descending scan.
    older: Option<u64>,
    deferred: Option<Deferred<u64>>,
    /// A partial block is independent of the last fully inspected range.
    recent_receipts: Option<DestinationReceiptCursor>,
    older_receipts: Option<DestinationReceiptCursor>,
}

impl EvmCursor {
    fn retry_deferred(&mut self, generation: u64) {
        let Some(pending) = self.deferred.filter(|p| p.generation <= generation) else {
            return;
        };
        // The lowest generation and newest block can come from different
        // pages. Either consumed prefix below that high-water mark can
        // contain a certificate that is now verifiable.
        for progress in [&mut self.recent_receipts, &mut self.older_receipts] {
            if progress.is_some_and(|c| c.block <= pending.newest) {
                *progress = None;
            }
        }
        Deferred::resume(&mut self.deferred, generation, &mut self.older, |h| h);
    }
}

/// Save each successfully inspected receipt page immediately. A refused
/// submission, timeout or malformed response must leave that page retryable.
/// A changed block invalidates only its own partial walk.
fn inspect_evm_range(
    progress: &mut Option<DestinationReceiptCursor>,
    mut fetch: impl FnMut(Option<DestinationReceiptCursor>) -> eyre::Result<DestinationLogPage>,
    mut inspect: impl FnMut(&DestinationLogPage) -> eyre::Result<bool>,
) -> eyre::Result<Option<(u64, u64)>> {
    for _ in 0..EVM_RECEIPT_PAGES {
        let page = match fetch(*progress) {
            Ok(page) => page,
            Err(error) => {
                if matches!(
                    error.downcast_ref::<RpcError>(),
                    Some(RpcError::DestinationChanged { .. })
                ) {
                    *progress = None;
                }
                return Err(error);
            }
        };
        if !inspect(&page)? {
            return Ok(None);
        }
        *progress = page.receipts.and_then(|r| r.next);
        if progress.is_none() {
            return Ok(Some((page.from, page.through)));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, Default)]
struct TonCursor {
    newest: Option<ton_watch::Cursor>,
    catchup: Option<ton_watch::Cursor>,
    tip: Option<ton_watch::Cursor>,
    older: Option<ton_watch::Cursor>,
    deferred: Option<Deferred<ton_watch::Cursor>>,
}

impl TonCursor {
    /// Keep one catch-up target until its chain reconnects. A tip obtained
    /// from an untrusted endpoint stays tentative until its first page passes.
    fn with_tip(mut self, latest: ton_watch::Cursor) -> eyre::Result<Self> {
        if let Some(tip) = self.tip.or(self.newest)
            && latest != tip
            && latest.lt <= tip.lt
        {
            return Err(InvalidWatchData(
                "TON watch tip regressed or conflicts with retained history",
            )
            .into());
        }
        if self.catchup.is_none() && self.newest != Some(latest) {
            self.tip = Some(latest);
            self.catchup = Some(latest);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy)]
struct Row {
    revision: u32,
    deployment: SccpDeploymentV1,
    generation: u64,
    until_ms: u64,
    evm: EvmCursor,
    ton: TonCursor,
}

impl Row {
    /// Publish only completed pages. The first RPC head can be wrong, and
    /// failover can return a head below even the retained overlap. Re-read a
    /// bounded window there, preserving any older work still below it.
    /// The visitor returns the actual inclusive bounds after any narrowing,
    /// or `None` while receipts or a submission remain outstanding.
    fn scan_evm(
        &mut self,
        head: u64,
        committee: CommitteeViewV1,
        mut inspect_range: impl FnMut(
            u64,
            u64,
            DestinationLogDirection,
            &mut Option<DestinationReceiptCursor>,
        ) -> eyre::Result<Option<(u64, u64)>>,
    ) -> eyre::Result<()> {
        use DestinationLogDirection::{Backward, Forward};
        let span = MAX_DESTINATION_LOG_BLOCKS - 1;
        let (from, through, direction) = match self.evm.next {
            Some(next) if next <= head => (next, next.saturating_add(span).min(head), Forward),
            _ => (head.saturating_sub(span), head, Backward),
        };
        // Finish a busy tip even when more blocks arrive between polls.
        // A lower failover head must be free to establish a new starting range.
        if self.evm.recent_receipts.is_some_and(|c| c.block > head) {
            self.evm.recent_receipts = None;
        }
        let Some((first, last)) =
            inspect_range(from, through, direction, &mut self.evm.recent_receipts)?
        else {
            return Ok(());
        };
        let older = match (self.evm.next, self.evm.older) {
            (None, _) => first.checked_sub(1),
            (_, Some(end)) if end >= first => first.checked_sub(1),
            (_, pending) => pending,
        };
        // Apply overlap only at the tip. A dense catch-up page can be
        // just one block, and re-reading it forever would prevent progress.
        let next = if last == head {
            self.generation = committee.generation;
            self.until_ms = committee.until_ms;
            last.saturating_sub(EVM_RECHECK_BLOCKS - 1).max(first)
        } else {
            last + 1
        };
        self.evm.next = Some(next);
        self.evm.older = older;
        if self
            .evm
            .older_receipts
            .is_some_and(|c| Some(c.block) != older)
        {
            self.evm.older_receipts = None;
        }
        if let Some(end) = older
            && let Some((start, _)) = inspect_range(
                end.saturating_sub(span),
                end,
                Backward,
                &mut self.evm.older_receipts,
            )?
        {
            self.evm.older = start.checked_sub(1);
        }
        Ok(())
    }

    // Apply only to a tentative copy until the entire linked page passes.
    fn observe_ton(&mut self, progress: ton_watch::Progress) {
        match progress {
            ton_watch::Progress::Rotation(pair) if pair.installed.generation > self.generation => {
                self.generation = pair.installed.generation;
                self.until_ms = pair.installed.until_ms;
            }
            _ => iroha_logger::debug!(
                revision = self.revision,
                ?progress,
                "SCCP TON destination progress observed"
            ),
        }
    }
}

/// Actual vector backing is reserved before it exists and retired before its allowance.
#[derive(Default)]
struct Rows {
    rows: Vec<Row>,
    charge: Option<AllocationReservation>,
}

impl Rows {
    fn insert(&mut self, row: &Row, budget: &AllocationBudget) -> eyre::Result<()> {
        match self
            .rows
            .binary_search_by_key(&row.revision, |r| r.revision)
        {
            Ok(index) => {
                if self.rows[index].deployment != row.deployment {
                    self.rows[index] = *row;
                }
            }
            Err(index) => {
                if self.rows.len() == self.rows.capacity() {
                    let capacity = self
                        .rows
                        .len()
                        .checked_add(SCAN_PAGE)
                        .ok_or_else(|| eyre::eyre!("watch cursor extent overflow"))?;
                    let charge = budget.try_reserve_bytes(
                        capacity
                            .checked_mul(size_of::<Row>())
                            .ok_or_else(|| eyre::eyre!("watch cursor extent overflow"))?,
                    )?;
                    let mut replacement = Vec::new();
                    replacement.try_reserve_exact(capacity)?;
                    replacement.append(&mut self.rows);
                    self.rows = replacement;
                    self.charge = Some(charge);
                }
                self.rows.insert(index, *row);
            }
        }
        Ok(())
    }
}

/// An answer passed transport checks but failed watch-specific validation.
/// Transport failures already own failover. Local refusal leaves the endpoint alone.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct InvalidWatchData(&'static str);

enum Source {
    Evm(EvmClient),
    Ton(Box<LiteClient>),
}
impl Source {
    fn rotate_after_refusal(&self, error: &eyre::Report) {
        if !error.is::<InvalidWatchData>() {
            return;
        }
        match self {
            Self::Evm(client) => client.transport().rotate_preferred(),
            Self::Ton(client) => client.rotate_preferred(),
        }
    }
}

struct Lane {
    network: SccpNetworkV1,
    source: Source,
    budget: PollBudget,
    cursors: AllocationBudget,
    work: AllocationBudget,
    rows: Rows,
    revision_after: u32,
    selected: usize,
}

/// Keep cancellation with the supervisor. Aborting a lane can detach its
/// blocking worker, including one between two requests for a dense page.
#[derive(Default)]
struct WatchShutdown {
    stop: Arc<AtomicBool>,
    budgets: [PollBudget; ROUTES.len()],
}

impl Drop for WatchShutdown {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let now = Instant::now();
        for budget in &self.budgets {
            budget.set_deadline(Some(now));
        }
    }
}

/// Watch every route's contract independently; one slow endpoint never delays another duty.
pub(super) async fn run(
    host: Arc<NodeHost>,
    config: SccpLightClientKeeper,
    seed: u64,
    shutdown: ShutdownSignal,
) {
    let mut tasks = JoinSet::new();
    let workers = WatchShutdown::default();
    for (network, budget) in ROUTES.into_iter().zip(&workers.budgets) {
        tasks.spawn(run_lane(
            Arc::clone(&host),
            config.clone(),
            seed,
            network,
            Arc::clone(&workers.stop),
            budget.clone(),
        ));
    }
    shutdown.receive().await;
    drop(workers);
    tasks.shutdown().await;
}

async fn run_lane(
    host: Arc<NodeHost>,
    config: SccpLightClientKeeper,
    seed: u64,
    network: SccpNetworkV1,
    stop: Arc<AtomicBool>,
    budget: PollBudget,
) {
    let builder = config.clone();
    let lane = join_recoverable(spawn_blocking_recoverable(move || {
        Lane::new(&builder, seed, network, budget)
    }))
    .await;
    let mut lane = if let Ok(Ok(lane)) = lane {
        lane
    } else {
        health::Health::Poll(network, health::Duty::Watch, false).report();
        iroha_logger::warn!(
            network = network.profile_key(),
            "SCCP watch endpoints unavailable"
        );
        return;
    };
    let mut cadence = Cadence::new(config.poll_interval, lane_seed(seed, network));
    let mut wait = cadence.first();
    loop {
        tokio::time::sleep(wait).await;
        let host = Arc::clone(&host);
        let poll_stop = Arc::clone(&stop);
        let duration = config.poll_budget;
        let poll = spawn_blocking_recoverable(move || {
            let _poll = lane.budget.start(duration);
            let control = SccpNativeReadControl {
                deadline: lane.budget.deadline().unwrap_or_else(Instant::now),
                stop: &poll_stop,
            };
            let result = lane.poll(&host, control);
            (lane, result)
        });
        let Ok((returned, result)) = join_recoverable(poll).await else {
            health::Health::Poll(network, health::Duty::Watch, false).report();
            return;
        };
        lane = returned;
        health::Health::Poll(network, health::Duty::Watch, result.is_ok()).report();
        wait = match result {
            Ok(()) => cadence.after_success(),
            Err(error) => {
                iroha_logger::warn!(%error, network = network.profile_key(), "SCCP watch poll unavailable");
                lane.source.rotate_after_refusal(&error);
                cadence.after_failure()
            }
        };
    }
}

impl Lane {
    fn new(
        config: &SccpLightClientKeeper,
        seed: u64,
        network: SccpNetworkV1,
        budget: PollBudget,
    ) -> eyre::Result<Self> {
        let source = match network {
            SccpNetworkV1::EthereumMainnet | SccpNetworkV1::BscMainnet => {
                let kind = if network == SccpNetworkV1::EthereumMainnet {
                    HttpEndpointKind::EthereumExecution
                } else {
                    HttpEndpointKind::Bsc
                };
                Source::Evm(EvmClient::new(
                    HttpTransport::from_keeper_config(config, kind, seed)?
                        .with_budget(budget.clone()),
                ))
            }
            SccpNetworkV1::TonMainnet
            | SccpNetworkV1::TonTestnet
            | SccpNetworkV1::TonTestnetKusd => Source::Ton(Box::new(
                LiteClient::from_keeper_config(network, config, seed)?.with_budget(budget.clone()),
            )),
            SccpNetworkV1::SoraTaira => eyre::bail!("Taira is not a destination"),
        };
        Ok(Self {
            network,
            source,
            budget,
            cursors: AllocationBudget::new(CURSOR_POOL_BYTES),
            work: AllocationBudget::new(SOURCE_POOL_BYTES),
            rows: Rows::default(),
            revision_after: 0,
            selected: 0,
        })
    }

    fn poll(&mut self, host: &NodeHost, control: SccpNativeReadControl<'_>) -> eyre::Result<()> {
        {
            let view = watch_view(host, control)?;
            let Some(route) = store::routes::get(view.world(), &self.network) else {
                return Ok(());
            };
            let mut count = 0;
            for (revision, record) in route
                .revisions
                .range((Excluded(self.revision_after), Unbounded))
                .take(SCAN_PAGE)
            {
                check(control)?;
                self.rows.insert(
                    &Row {
                        revision: *revision,
                        deployment: record.deployment,
                        generation: record.initial_committee.generation,
                        until_ms: record.initial_committee.until_ms,
                        evm: EvmCursor::default(),
                        ton: TonCursor::default(),
                    },
                    &self.cursors,
                )?;
                self.revision_after = *revision;
                count += 1;
            }
            if count < SCAN_PAGE {
                self.revision_after = 0;
            }
        }
        if self.rows.rows.is_empty() {
            return Ok(());
        }
        self.selected %= self.rows.rows.len();
        let index = self.selected;
        self.selected += 1;
        let mut row = self.rows.rows[index];
        let registration = {
            let view = watch_view(host, control)?;
            store::routes::get(view.world(), &self.network)
                .and_then(|route| route.revisions.get(&row.revision))
                .filter(|record| record.deployment == row.deployment)
                .map(|record| {
                    (
                        record.activation.is_live(),
                        *store::parameters::get(view.world()),
                        *store::committee_current::get(view.world()),
                    )
                })
        };
        let Some((live, parameters, current)) = registration else {
            self.rows.rows.remove(index);
            return Ok(());
        };
        let result = match (&self.source, row.deployment) {
            (Source::Evm(client), SccpDeploymentV1::Evm(deployment)) => {
                row.evm.retry_deferred(current);
                self.poll_evm(client, deployment.address, &mut row, host, control)
            }
            (Source::Ton(client), SccpDeploymentV1::Ton(deployment)) => {
                Deferred::resume(&mut row.ton.deferred, current, &mut row.ton.older, |c| c.lt);
                self.poll_ton(client, deployment.master_account, &mut row, host, control)
            }
            _ => eyre::bail!("registered deployment family differs"),
        };
        self.rows.rows[index] = row;
        let now_ms = wall_clock_ms();
        let default_send_until_ms = parameters.and_then(|p| p.default_send_until_ms(row.until_ms));
        if live && send_alert_due(now_ms, default_send_until_ms) {
            iroha_logger::warn!(
                network = self.network.profile_key(),
                revision = row.revision,
                until_ms = row.until_ms,
                ?default_send_until_ms,
                health = "sccp_destination_send_deadline",
                "SCCP default wallet send deadline is within three days or unavailable. Check committee-sync (untrusted destination observation)"
            );
        }
        if now_ms.saturating_add(ALERT_LEAD_MS) >= row.until_ms {
            iroha_logger::warn!(
                network = self.network.profile_key(),
                revision = row.revision,
                until_ms = row.until_ms,
                health = "sccp_destination_expiry",
                "SCCP destination expiry is within three days (untrusted destination observation)"
            );
        }
        result
    }

    fn poll_evm(
        &self,
        client: &EvmClient,
        address: [u8; 20],
        row: &mut Row,
        host: &NodeHost,
        control: SccpNativeReadControl<'_>,
    ) -> eyre::Result<()> {
        let expected_chain = if self.network == SccpNetworkV1::EthereumMainnet {
            1
        } else {
            56
        };
        check(control)?;
        if client.chain_id()? != expected_chain {
            return Err(InvalidWatchData("watch RPC chain id differs").into());
        }
        check(control)?;
        let head = client.block_number()?;
        check(control)?;
        let state = client.call(
            &EvmCallRequest::new(address, SELECTOR_COMMITTEE_STATE.to_vec()),
            BlockId::Tag(BlockTag::Number(head)),
        )?;
        let committee = decode_committee_state_return(&state)
            .wrap_err(InvalidWatchData("invalid EVM watch committee state"))?;
        let revision = row.revision;
        let mut deferred = row.evm.deferred;
        let topics = [
            TOPIC_CERTIFICATE,
            TOPIC_COMMITTEE_ROTATED,
            TOPIC_CHECKPOINTED,
            TOPIC_LATCHED,
        ];
        let result = row.scan_evm(head, committee, |first, last, direction, progress| {
            inspect_evm_range(
                progress,
                |cursor| {
                    check(control)?;
                    Ok(match cursor {
                        Some(cursor) => {
                            client.resume_destination_watch_page(address, &topics, cursor)?
                        }
                        None => {
                            client.destination_log_page(address, first, last, &topics, direction)?
                        }
                    })
                },
                |page| {
                    let mut future = None;
                    let complete = inspect_evm_page(
                        &page.logs,
                        self.network,
                        revision,
                        control,
                        |evidence| inspect(host, evidence, &self.work, control, &mut future),
                    )?;
                    if complete && let Some(generation) = future {
                        Deferred::record(&mut deferred, generation, page.through, |h| h);
                    }
                    Ok(complete)
                },
            )
        });
        row.evm.deferred = deferred;
        result
    }

    fn poll_ton(
        &self,
        client: &LiteClient,
        account: [u8; 32],
        row: &mut Row,
        host: &NodeHost,
        control: SccpNativeReadControl<'_>,
    ) -> eyre::Result<()> {
        let id = TonAccount {
            workchain: 0,
            address: account,
        };
        check(control)?;
        let at = client.get_masterchain_info()?.last;
        check(control)?;
        let state = client.get_account_state(at, id)?;
        check(control)?;
        let latest = ton_watch::account_cursor(self.network, &state.proof, &account)
            .ok_or(InvalidWatchData("TON watch account cursor unavailable"))?;
        let mut observed = *row;
        observed.ton = row.ton.with_tip(latest)?;
        for older in [false, true] {
            let Some(cursor) = (if older {
                observed.ton.older
            } else {
                observed.ton.catchup
            }) else {
                continue;
            };
            check(control)?;
            let page = client.get_transactions(16, id, cursor.lt, cursor.hash)?;
            check(control)?;
            let mut refusal = None;
            let mut pending = false;
            let mut future = None;
            let next = ton_watch::certificates_since(
                &page.transactions,
                &account,
                cursor,
                if older { None } else { observed.ton.newest },
                |cert| {
                    let evidence = SubmitSccpForgeryEvidenceV1 {
                        qc: cert.qc,
                        header: cert.header,
                        aggregate_signature: cert.aggregate_signature,
                        anchor: None,
                    };
                    match inspect(host, evidence, &self.work, control, &mut future) {
                        Ok(true) => true,
                        Ok(false) => {
                            pending = true;
                            false
                        }
                        Err(error) => {
                            refusal = Some(error);
                            false
                        }
                    }
                },
                |progress| observed.observe_ton(progress),
            );
            if let Some(error) = refusal {
                return Err(error);
            }
            let next = match next {
                Ok(next) => next,
                Err(ton_watch::CertificatePageError::VisitorRefused) if pending => return Ok(()),
                Err(_) => {
                    return Err(InvalidWatchData(
                        "TON watch transaction page malformed or unlinked",
                    )
                    .into());
                }
            };
            if let Some(generation) = future {
                Deferred::record(&mut observed.ton.deferred, generation, cursor, |c| c.lt);
            }
            if older {
                observed.ton.older = next;
            } else if observed.ton.newest.is_none() || next.is_none() {
                if observed.ton.newest.is_none() {
                    observed.ton.older = next;
                }
                observed.ton.newest = observed.ton.tip;
                observed.ton.catchup = None;
            } else {
                observed.ton.catchup = next;
            }
            check(control)?;
            *row = observed;
        }
        check(control)
    }
}

/// An undecodable RPC row must hold this range for retry, even if later
/// signatures are useful. Cancellation, native verification errors and a
/// queued submission still stop work immediately under the original budget.
fn inspect_evm_page(
    logs: &[EvmLog],
    network: SccpNetworkV1,
    revision: u32,
    control: SccpNativeReadControl<'_>,
    mut visit: impl FnMut(SubmitSccpForgeryEvidenceV1) -> eyre::Result<bool>,
) -> eyre::Result<bool> {
    let mut malformed = None;
    for log in logs {
        check(control)?;
        if log.removed {
            continue;
        }
        if log.topics.first() != Some(&TOPIC_CERTIFICATE) {
            iroha_logger::debug!(
                network = network.profile_key(),
                revision,
                "SCCP destination progress event observed"
            );
            continue;
        }
        match decode_certificate(log) {
            Ok(evidence) => {
                if !visit(evidence)? {
                    return Ok(false);
                }
            }
            Err(error) => {
                malformed.get_or_insert(error);
            }
        }
    }
    if let Some(error) = malformed {
        return Err(error).wrap_err(InvalidWatchData("invalid EVM watch certificate"));
    }
    // Empty responses and the last inspection can also exhaust the poll.
    check(control)?;
    Ok(true)
}

fn check(control: SccpNativeReadControl<'_>) -> eyre::Result<()> {
    eyre::ensure!(!control.stop.load(Ordering::Acquire), "watch stopped");
    eyre::ensure!(
        Instant::now() < control.deadline,
        "watch poll deadline expired"
    );
    Ok(())
}

// A busy publication defers this poll. Never spin on a committing State
// while retaining the lane's blocking worker and poll budget.
fn watch_view<'a>(
    host: &'a NodeHost,
    control: SccpNativeReadControl<'_>,
) -> eyre::Result<iroha_core::state::StateView<'a>> {
    check(control)?;
    let view = host.state.try_view_once()?;
    check(control)?;
    Ok(view)
}

/// Continue past a certificate that cannot be evidence. A future generation
/// might reflect local sync lag, so schedule a fresh native check on catch-up.
fn inspect_refusal(
    error: forgery::ForgeryVerificationError,
    header: &[u8],
    future: &mut Option<u64>,
) -> eyre::Result<bool> {
    use forgery::ForgeryVerificationError as Error;
    match error {
        Error::NotEvidence | Error::EvidenceExpired | Error::BadSignature => Ok(true),
        Error::EvidenceUnknownGeneration => {
            let generation =
                iroha_sccp::v1::finality::SccpFinalityHeaderV1::parse(header)?.generation();
            *future = Some(future.map_or(generation, |old| old.min(generation)));
            Ok(true)
        }
        error => Err(error.into()),
    }
}

/// True continues discovery. False retains the source page until publication.
fn inspect(
    host: &NodeHost,
    mut evidence: SubmitSccpForgeryEvidenceV1,
    budget: &AllocationBudget,
    control: SccpNativeReadControl<'_>,
    future: &mut Option<u64>,
) -> eyre::Result<bool> {
    let now = wall_clock_ms();
    {
        let view = watch_view(host, control)?;
        let mut checked = forgery::verify_committed(&view, &evidence, now, budget, control);
        if matches!(
            checked,
            Err(forgery::ForgeryVerificationError::WitnessRequired)
        ) {
            let height =
                iroha_sccp::v1::finality::SccpFinalityHeaderV1::parse(&evidence.header)?.height();
            evidence.anchor = Some(forgery::keeper::anchor_witness(
                &view, height, budget, control,
            )?);
            checked = forgery::verify_committed(&view, &evidence, now, budget, control);
        }
        match checked {
            Ok(candidate) => {
                // Retire whatever step 7 refuses, not only this exact record: another
                // certificate may already name every signer and the generation, and a
                // retried duplicate would pin the watch cursor on this item.
                if candidate.is_duplicate_in(view.world(), budget)? {
                    return Ok(true);
                }
            }
            Err(error) => return inspect_refusal(error, &evidence.header, future),
        }
    }
    check(control)?;
    submit_transaction_if(
        &host.state,
        &host.queue,
        &host.key,
        evidence.into(),
        now,
        || check(control),
    )?;
    iroha_logger::warn!(
        health = "sccp_forgery_submitted",
        "SCCP watch submitted original-state verified destination forgery evidence"
    );
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evm_watch_retries_bad_ranges_without_skipping_later_evidence() {
        use iroha_sccp::v1::{
            evm_abi::{AbiToken, encode_tokens},
            finality::SccpFinalityHeaderV1,
            hashes::word_u64,
        };
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../../fixtures/sccp/evm_calldata_v1.json"
        ))
        .unwrap();
        let row = &fixture["scenario"]["certificate_150_rotation"];
        let bytes = |field: &str| {
            hex::decode(row[field].as_str().unwrap().strip_prefix("0x").unwrap()).unwrap()
        };
        let header = SccpFinalityHeaderV1::parse(&bytes("header")).unwrap();
        let valid = EvmLog {
            address: [2; 20],
            topics: vec![
                TOPIC_CERTIFICATE,
                word_u64(header.height()),
                word_u64(header.generation()),
            ],
            data: encode_tokens(
                &["qc", "header", "signature_evm"].map(|name| AbiToken::Bytes(bytes(name))),
            ),
            log_index: Some(1),
            transaction_index: Some(0),
            transaction_hash: Some([3; 32]),
            block_hash: Some([4; 32]),
            block_number: Some(15),
            removed: false,
        };
        let mut bad = valid.clone();
        bad.log_index = Some(0);
        bad.data.clear();
        let logs = [
            bad,
            valid.clone(),
            EvmLog {
                log_index: Some(2),
                ..valid
            },
        ];
        let stop = AtomicBool::new(false);
        let control = SccpNativeReadControl {
            stop: &stop,
            deadline: Instant::now() + std::time::Duration::from_secs(120),
        };
        let network = SccpNetworkV1::EthereumMainnet;
        let mut visited = 0;
        let result = inspect_evm_page(&logs, network, 1, control, |evidence| {
            assert_eq!(evidence.header.as_slice(), bytes("header"));
            assert!(evidence.anchor.is_none());
            visited += 1;
            Ok(true)
        });
        assert!(result.unwrap_err().is::<InvalidWatchData>());
        assert_eq!(visited, 2);
        assert!(inspect_evm_page(&logs[1..], network, 1, control, |_| Ok(true)).unwrap());
        // A later generation may be unknown locally. It cannot be queued,
        // but the next certificate must still reach the native verifier.
        use forgery::ForgeryVerificationError as Error;
        let mut future = None;
        let mut seen = 0;
        assert!(
            !inspect_evm_page(&logs[1..], network, 1, control, |evidence| {
                seen += 1;
                if seen == 1 {
                    return inspect_refusal(
                        Error::EvidenceUnknownGeneration,
                        &evidence.header,
                        &mut future,
                    );
                }
                Ok(false)
            })
            .unwrap()
        );
        assert_eq!(seen, 2);
        assert_eq!(future, Some(header.generation()));
        assert!(
            inspect_refusal(
                Error::Unavailable("syncing"),
                header.as_bytes(),
                &mut future
            )
            .is_err()
        );
        assert!(inspect_refusal(Error::EvidenceUnknownGeneration, &[], &mut future).is_err());
        let mut queued = 0;
        assert!(
            !inspect_evm_page(&logs, network, 1, control, |_| {
                queued += 1;
                Ok(false)
            })
            .unwrap()
        );
        assert_eq!(queued, 1);
        let refusal = inspect_evm_page(&logs, network, 1, control, |_| {
            eyre::bail!("native refusal")
        })
        .unwrap_err();
        assert_eq!(refusal.to_string(), "native refusal");
        stop.store(true, Ordering::Release);
        assert!(inspect_evm_page(&logs, network, 1, control, |_| panic!("cancelled")).is_err());
        assert!(inspect_evm_page(&[], network, 1, control, |_| unreachable!()).is_err());
        stop.store(false, Ordering::Release);
        assert!(
            inspect_evm_page(&logs[1..2], network, 1, control, |_| {
                stop.store(true, Ordering::Release);
                Ok(true)
            })
            .is_err()
        );
    }

    #[test]
    fn watcher_alerts_before_the_default_send_horizon_is_lost() {
        let mut parameters = iroha_data_model::sccp::params::SccpParametersV1::taira_default();
        let until = parameters.committee_validity_ms;
        let last = parameters.default_send_until_ms(until).unwrap();
        assert!(!send_alert_due(last - ALERT_LEAD_MS - 1, Some(last)));
        assert!(send_alert_due(last - ALERT_LEAD_MS, Some(last)));
        assert!(send_alert_due(last + 1, Some(last)));
        assert!(send_alert_due(0, None));
        parameters.outbound_ttl_ms += 1;
        assert!(send_alert_due(
            last - ALERT_LEAD_MS - 1,
            parameters.default_send_until_ms(until)
        ));
    }

    #[test]
    fn only_watch_validation_rotates_after_the_transport_has_returned() {
        use iroha_sccp_rpc::{
            FailoverPolicy,
            ton::{LiteClientConfig, LiteServerSet},
        };
        let mut config = SccpLightClientKeeper::default();
        config.endpoints.bsc = ["http://127.0.0.1:1", "http://127.0.0.1:2"]
            .into_iter()
            .map(|url| url.parse().unwrap())
            .collect();
        let evm = Source::Evm(EvmClient::new(
            HttpTransport::from_keeper_config(&config, HttpEndpointKind::Bsc, 0).unwrap(),
        ));
        let key = "n4VDnSCUuSpjnCyUk9e3QOOd6o0ItSWYbTnW3Wnn8wk=";
        let servers = LiteServerSet::parse(
            SccpNetworkV1::TonMainnet,
            &[&format!("127.0.0.1:1:{key}"), &format!("127.0.0.1:2:{key}")],
        )
        .unwrap();
        let ton = Source::Ton(Box::new(LiteClient::new(
            servers,
            LiteClientConfig::default(),
            FailoverPolicy::default(),
        )));
        for source in [evm, ton] {
            let preferred = |source: &Source| match source {
                Source::Evm(client) => client.transport().endpoints().preferred(),
                Source::Ton(client) => client.servers().preferred(),
            };
            let first = preferred(&source);
            let rejected = InvalidWatchData("invalid watch response").into();
            source.rotate_after_refusal(&rejected);
            assert_eq!(preferred(&source), (first + 1) % 2);
            // The transport has already moved on. A second rotation here
            // would move a two-endpoint lane back to the failing server.
            let transport = iroha_sccp_rpc::RpcError::Exhausted {
                failures: Vec::new(),
            }
            .into();
            source.rotate_after_refusal(&transport);
            source.rotate_after_refusal(&eyre::eyre!("local allocation refused"));
            assert_eq!(preferred(&source), (first + 1) % 2);
            source.rotate_after_refusal(&rejected);
            assert_eq!(preferred(&source), first);
        }
    }

    #[test]
    fn shutdown_stops_detached_workers_and_expires_every_transport_budget() {
        let workers = WatchShutdown::default();
        let stop = Arc::clone(&workers.stop);
        let budgets = workers.budgets.clone();
        let _polls = budgets
            .each_ref()
            .map(|b| b.start(Duration::from_secs(120)));
        assert!(!stop.load(Ordering::Acquire));
        drop(workers);
        assert!(stop.load(Ordering::Acquire));
        for budget in budgets {
            assert!(budget.deadline().unwrap() <= Instant::now());
        }
    }

    #[tokio::test]
    async fn a_stopped_or_expired_watch_defers_even_an_idle_poll() {
        let (state, queue) = super::super::tests::node();
        let host = NodeHost {
            state,
            queue,
            key: KeyPair::from_seed(vec![5; 32], iroha_crypto::Algorithm::Ed25519),
            l5_cursors: parking_lot::Mutex::default(),
        };
        let mut lane = Lane::new(
            &SccpLightClientKeeper::default(),
            0,
            SccpNetworkV1::TonMainnet,
            PollBudget::new(),
        )
        .unwrap();
        let stop = AtomicBool::new(true);
        let live = SccpNativeReadControl {
            stop: &stop,
            deadline: Instant::now() + Duration::from_secs(120),
        };
        assert!(lane.poll(&host, live).is_err());
        stop.store(false, Ordering::Release);
        let expired = SccpNativeReadControl {
            deadline: Instant::now(),
            ..live
        };
        assert!(lane.poll(&host, expired).is_err());
        lane.poll(&host, live).unwrap();
        assert!(lane.rows.rows.is_empty());
    }

    fn evm_row() -> Row {
        Row {
            revision: 1,
            deployment: SccpDeploymentV1::Evm(
                iroha_data_model::sccp::deployment::SccpEvmDeploymentV1 {
                    address: [1; 20],
                    runtime_code_hash: [2; 32],
                },
            ),
            generation: 1,
            until_ms: 100,
            evm: EvmCursor::default(),
            ton: TonCursor::default(),
        }
    }

    const COMMITTEE: CommitteeViewV1 = CommitteeViewV1 {
        generation: 2,
        until_ms: 200,
        root: [3; 32],
        start: 10,
        high: 15,
    };

    fn receipt_cursor(block: u64, tx: u64) -> DestinationReceiptCursor {
        format!("receipt:{block}:{tx}:3:3:21000:{}", "12".repeat(32))
            .parse()
            .unwrap()
    }

    fn receipt_page(block: u64, next: Option<DestinationReceiptCursor>) -> DestinationLogPage {
        DestinationLogPage {
            from: block,
            through: block,
            logs: vec![],
            receipts: Some(iroha_sccp_rpc::evm::DestinationReceiptPage {
                timestamp: 12,
                next,
            }),
        }
    }

    #[test]
    fn receipt_walk_saves_only_inspected_prefixes_and_reopens_changed_blocks() {
        let mut progress = None;
        let first = receipt_cursor(9, 1);
        let second = receipt_cursor(9, 2);
        let pending = inspect_evm_range(
            &mut progress,
            |input| {
                Ok(receipt_page(
                    9,
                    Some(if input.is_none() { first } else { second }),
                ))
            },
            |page| Ok(page.receipts.unwrap().next == Some(first)),
        )
        .unwrap();
        assert_eq!(pending, None, "queued work must not advance a block");
        assert_eq!(progress, Some(first));
        let refused = inspect_evm_range(
            &mut progress,
            |input| {
                assert_eq!(input, Some(first));
                Ok(receipt_page(9, Some(second)))
            },
            |_| eyre::bail!("refused certificate"),
        );
        assert!(refused.is_err());
        assert_eq!(progress, Some(first));
        let timeout = inspect_evm_range(
            &mut progress,
            |input| match input {
                Some(cursor) if cursor == first => Ok(receipt_page(9, Some(second))),
                _ => eyre::bail!("poll deadline"),
            },
            |_| Ok(true),
        );
        assert!(timeout.is_err());
        assert_eq!(progress, Some(second));
        let changed = inspect_evm_range(
            &mut progress,
            |_| Err(RpcError::DestinationChanged { block: 9 }.into()),
            |_| panic!("cannot inspect a changed block"),
        );
        assert!(changed.is_err());
        assert_eq!(progress, None);
    }

    #[test]
    fn a_partial_tip_survives_new_blocks_and_is_independent_of_backfill() {
        let mut row = evm_row();
        let mut calls = 0;
        row.scan_evm(9, COMMITTEE, |_, _, _, progress| {
            inspect_evm_range(
                progress,
                |input| {
                    assert_eq!(input, (calls > 0).then(|| receipt_cursor(9, calls)));
                    calls += 1;
                    Ok(receipt_page(9, Some(receipt_cursor(9, calls))))
                },
                |_| Ok(true),
            )
        })
        .unwrap();
        assert_eq!(calls, EVM_RECEIPT_PAGES as u64);
        assert_eq!((row.evm.next, row.evm.older), (None, None));
        assert_eq!((row.generation, row.until_ms), (1, 100));

        // The new head must not skip the remaining transactions at height 9.
        row.scan_evm(10, COMMITTEE, |_, end, _, progress| {
            if end == 10 {
                assert_eq!(*progress, Some(receipt_cursor(9, calls)));
                return inspect_evm_range(progress, |_| Ok(receipt_page(9, None)), |_| Ok(true));
            }
            assert_eq!(end, 8);
            assert!(progress.is_none());
            *progress = Some(receipt_cursor(8, 2));
            Ok(None)
        })
        .unwrap();
        assert_eq!((row.evm.next, row.evm.older), (Some(10), Some(8)));
        assert_eq!((row.generation, row.until_ms), (1, 100));
        row.scan_evm(10, COMMITTEE, |_, end, _, progress| {
            if end == 10 {
                assert!(progress.is_none());
                return Ok(Some((10, 10)));
            }
            assert_eq!(*progress, Some(receipt_cursor(8, 2)));
            inspect_evm_range(progress, |_| Ok(receipt_page(8, None)), |_| Ok(true))
        })
        .unwrap();
        assert_eq!((row.generation, row.until_ms), (2, 200));
        assert_eq!(row.evm.older, Some(7));
        assert!(row.evm.older_receipts.is_none());
    }

    #[test]
    fn a_newer_deferred_block_cannot_hide_an_older_partial_prefix() {
        let mut row = evm_row();
        row.evm.next = Some(10);
        row.evm.older = Some(9);
        row.evm.recent_receipts = Some(receipt_cursor(10, 2));
        row.evm.older_receipts = Some(receipt_cursor(9, 3));
        Deferred::record(&mut row.evm.deferred, 3, 9, |h| h);
        Deferred::record(&mut row.evm.deferred, 4, 10, |h| h);
        row.evm.retry_deferred(3);
        let mut ends = Vec::new();
        row.scan_evm(10, COMMITTEE, |_, end, _, progress| {
            assert!(progress.is_none(), "must recheck the prefix of block {end}");
            ends.push(end);
            Ok(Some((end, end)))
        })
        .unwrap();
        assert_eq!(ends, [10, 9]);
        assert_eq!(row.evm.older, Some(8));
    }

    #[test]
    fn a_lower_head_or_newly_known_generation_reopens_the_affected_receipts() {
        let mut row = evm_row();
        row.evm.next = Some(90);
        row.evm.recent_receipts = Some(receipt_cursor(90, 1));
        row.evm.older = Some(80);
        row.evm.older_receipts = Some(receipt_cursor(80, 1));
        Deferred::record(&mut row.evm.deferred, 3, 80, |h| h);
        row.evm.retry_deferred(2);
        assert!(row.evm.older_receipts.is_some());
        row.evm.retry_deferred(3);
        assert!(row.evm.older_receipts.is_none());
        assert_eq!(row.evm.older, Some(80));
        assert!(row.evm.recent_receipts.is_some());
        row.evm.older_receipts = Some(receipt_cursor(80, 1));
        row.scan_evm(5, COMMITTEE, |first, last, _, progress| {
            assert!(progress.is_none());
            assert_eq!((first, last), (0, 5));
            Ok(Some((first, last)))
        })
        .unwrap();
        assert_eq!(
            row.evm,
            EvmCursor {
                next: Some(0),
                ..EvmCursor::default()
            }
        );
    }

    #[test]
    fn first_evm_refusal_or_queued_evidence_cannot_pin_the_next_endpoint() {
        for queued in [false, true] {
            let mut row = evm_row();
            let result = row.scan_evm(u64::MAX, COMMITTEE, |first, last, _, _| {
                assert_eq!((first, last), (u64::MAX - 2047, u64::MAX));
                eyre::ensure!(queued, "refused page");
                Ok(None)
            });
            assert_eq!(result.is_ok(), queued);
            assert_eq!(row.evm, EvmCursor::default());
            assert_eq!((row.generation, row.until_ms), (1, 100));
            let mut calls = Vec::new();
            row.scan_evm(5000, COMMITTEE, |first, last, _, _| {
                calls.push((first, last));
                Ok(Some((first, last)))
            })
            .unwrap();
            assert_eq!(calls, [(2953, 5000), (905, 2952)]);
            assert_eq!((row.generation, row.until_ms), (2, 200));
            assert_eq!((row.evm.next, row.evm.older), (Some(4937), Some(904)));
        }
    }

    #[test]
    fn recent_watch_and_older_backfill_have_independent_bounded_progress() {
        for queued in [false, true] {
            let mut row = evm_row();
            let result = row.scan_evm(5000, COMMITTEE, |first, last, _, _| {
                if (first, last) == (2953, 5000) {
                    return Ok(Some((first, last)));
                }
                assert_eq!((first, last), (905, 2952));
                eyre::ensure!(queued, "refused backfill");
                Ok(None)
            });
            assert_eq!(result.is_ok(), queued);
            assert_eq!((row.generation, row.until_ms), (2, 200));
            assert_eq!((row.evm.next, row.evm.older), (Some(4937), Some(2952)));
            let newer = CommitteeViewV1 {
                generation: 3,
                until_ms: 300,
                ..COMMITTEE
            };
            let mut calls = Vec::new();
            row.scan_evm(8000, newer, |first, last, _, _| {
                calls.push((first, last));
                Ok(Some((first, last)))
            })
            .unwrap();
            assert_eq!(calls, [(4937, 6984), (905, 2952)]);
            assert_eq!((row.generation, row.until_ms), (2, 200));
            calls.clear();
            row.scan_evm(8000, newer, |first, last, _, _| {
                calls.push((first, last));
                Ok(Some((first, last)))
            })
            .unwrap();
            assert_eq!(calls, [(6985, 8000), (0, 904)]);
            assert_eq!((row.generation, row.until_ms), (3, 300));
            assert_eq!(row.evm.older, None);
        }
    }

    #[test]
    fn deferred_pages_reopen_at_the_first_known_generation_without_skipping_older_work() {
        let mut row = evm_row();
        for (generation, end) in [(8, 6500), (7, 4000), (9, 7000)] {
            Deferred::record(&mut row.evm.deferred, generation, end, |h| h);
        }
        row.evm.next = Some(8000);
        row.evm.older = Some(3000);
        row.evm.retry_deferred(6);
        assert_eq!(row.evm.older, Some(3000));
        row.evm.retry_deferred(7);
        assert!(row.evm.deferred.is_none());
        let mut calls = Vec::new();
        row.scan_evm(8100, COMMITTEE, |first, last, _, _| {
            calls.push((first, last));
            Ok(Some((first, last)))
        })
        .unwrap();
        assert_eq!(calls, [(8000, 8100), (4953, 7000)]);
        assert_eq!(row.evm.older, Some(4952));

        let latest = ton_watch::Cursor {
            lt: 25,
            hash: [3; 32],
        };
        let earlier = ton_watch::Cursor {
            lt: 15,
            hash: [2; 32],
        };
        let mut ton = TonCursor::default();
        Deferred::record(&mut ton.deferred, 4, earlier, |c| c.lt);
        Deferred::record(&mut ton.deferred, 5, latest, |c| c.lt);
        Deferred::resume(&mut ton.deferred, 4, &mut ton.older, |c| c.lt);
        assert_eq!(ton.older, Some(latest));
        Deferred::record(&mut ton.deferred, 6, earlier, |c| c.lt);
        Deferred::resume(&mut ton.deferred, 6, &mut ton.older, |c| c.lt);
        assert_eq!(
            ton.older,
            Some(latest),
            "a pending newer page already covers this retry"
        );
        assert!(ton.deferred.is_none());
    }

    #[test]
    fn dense_evm_pages_cover_both_edges_without_repeating_a_short_catchup() {
        use DestinationLogDirection::{Backward, Forward};
        let mut row = evm_row();
        let mut requests = Vec::new();
        // Every query can fit only one block. The initial read keeps the
        // tip, the backfill walks down and each partial catch-up walks up.
        let mut one_block = |from, through, direction, _: &mut Option<DestinationReceiptCursor>| {
            requests.push((from, through, direction));
            let height = match direction {
                Forward => from,
                Backward => through,
            };
            Ok(Some((height, height)))
        };
        row.scan_evm(3, COMMITTEE, &mut one_block).unwrap();
        assert_eq!((row.evm.next, row.evm.older), (Some(3), Some(1)));
        let newer = CommitteeViewV1 {
            generation: 3,
            until_ms: 300,
            ..COMMITTEE
        };
        for next in [4, 5] {
            row.scan_evm(5, newer, &mut one_block).unwrap();
            assert_eq!(row.evm.next, Some(next));
            assert_eq!((row.generation, row.until_ms), (2, 200));
        }
        row.scan_evm(5, newer, &mut one_block).unwrap();
        assert_eq!((row.generation, row.until_ms), (3, 300));
        assert_eq!((row.evm.next, row.evm.older), (Some(5), None));
        assert_eq!(
            requests,
            [
                (0, 3, Backward),
                (0, 2, Backward),
                (3, 5, Forward),
                (0, 1, Backward),
                (4, 5, Forward),
                (0, 0, Backward),
                (5, 5, Forward),
            ]
        );
    }

    #[test]
    fn evm_head_regression_rechecks_the_tip_without_skipping_pending_history() {
        for (head, expected) in [
            (4500, vec![(2453, 4500), (0, 904)]),
            (2500, vec![(453, 2500), (0, 452)]),
            (0, vec![(0, 0)]),
        ] {
            let mut row = evm_row();
            row.scan_evm(5000, COMMITTEE, |first, last, _, _| Ok(Some((first, last))))
                .unwrap();
            let before = row.evm;
            row.scan_evm(head, COMMITTEE, |_, _, _, _| Ok(None))
                .unwrap();
            assert_eq!(row.evm, before);
            let mut calls = Vec::new();
            row.scan_evm(head, COMMITTEE, |first, last, _, _| {
                calls.push((first, last));
                Ok(Some((first, last)))
            })
            .unwrap();
            assert_eq!(calls, expected);
            assert_eq!(row.evm.next, Some(head.saturating_sub(63)));
            assert_eq!(row.evm.older, None);
        }
    }

    #[test]
    fn original_cursor_pool_refuses_before_allocating_rows() {
        let mut rows = Rows::default();
        let row = evm_row();
        assert!(rows.insert(&row, &AllocationBudget::new(0)).is_err());
        assert!(rows.rows.is_empty());
        let budget = AllocationBudget::new(CURSOR_POOL_BYTES);
        rows.insert(&row, &budget).unwrap();
        rows.insert(&row, &budget).unwrap();
        assert_eq!(rows.rows.len(), 1);
        assert!(rows.charge.is_some());
    }

    #[test]
    fn ton_tip_is_tentative_and_must_advance_the_entire_saved_cursor() {
        let cursor = |lt, byte| ton_watch::Cursor {
            lt,
            hash: [byte; 32],
        };
        let tip = cursor(20, 2);
        let retained = TonCursor {
            newest: Some(tip),
            tip: Some(tip),
            older: Some(cursor(10, 1)),
            catchup: None,
            deferred: None,
        };
        assert!(retained.with_tip(cursor(19, 1)).is_err());
        assert!(retained.with_tip(cursor(20, 3)).is_err());
        assert!(retained.with_tip(tip).unwrap().catchup.is_none());
        let new = cursor(30, 3);
        let staged = retained.with_tip(new).unwrap();
        assert_eq!((retained.tip, retained.catchup), (Some(tip), None));
        assert_eq!((staged.newest, staged.older), (Some(tip), retained.older));
        assert_eq!((staged.tip, staged.catchup), (Some(new), Some(new)));
        assert!(staged.with_tip(tip).is_err());
        assert!(staged.with_tip(cursor(30, 4)).is_err());
        let next = staged.with_tip(cursor(31, 4)).unwrap();
        assert_eq!((next.tip, next.catchup), (Some(new), Some(new)));
    }

    #[test]
    fn ton_watch_only_moves_its_observed_deadline_for_a_newer_paired_rotation() {
        use iroha_data_model::sccp::deployment::{
            SccpCommitteePinV1, SccpTonCodeRefV1, SccpTonDeploymentV1,
        };
        use iroha_sccp::light_client::proof::SccpRotationObservationV1;
        let code = SccpTonCodeRefV1 {
            hash: [8; 32],
            depth: 1,
        };
        let mut row = Row {
            revision: 1,
            deployment: SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                master_account: [1; 32],
                minter_code: code,
                wallet_code: code,
                bucket_code: code,
            }),
            generation: 1,
            until_ms: 100,
            evm: EvmCursor::default(),
            ton: TonCursor::default(),
        };
        row.observe_ton(ton_watch::Progress::Checkpoint {
            height: 4,
            checkpoint_id: [9; 32],
        });
        assert_eq!((row.generation, row.until_ms), (1, 100));
        for (generation, until_ms) in [(3, 300), (2, 200), (3, 333)] {
            row.observe_ton(ton_watch::Progress::Rotation(SccpRotationObservationV1 {
                installed: SccpCommitteePinV1 {
                    generation,
                    committee_root: [2; 32],
                    until_ms,
                    start_height: 5,
                },
                checkpoint_id: [9; 32],
                source_time_ms: 10,
            }));
            assert_eq!((row.generation, row.until_ms), (3, 300));
        }
    }
}
