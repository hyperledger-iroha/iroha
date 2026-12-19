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
    evm::{BlockId, BlockTag, EvmCallRequest, EvmLog, decode_certificate},
    ton::AccountId as TonAccount,
};

use super::*;

const SCAN_PAGE: usize = 64;
const EVM_PAGE_BLOCKS: u64 = 2_048;
const EVM_RECHECK_BLOCKS: u64 = 64;
const CURSOR_POOL_BYTES: usize = 8 << 20;
const SOURCE_POOL_BYTES: usize = 128 << 20;
const ALERT_LEAD_MS: u64 = 3 * 24 * 60 * 60 * 1000;

/// The default wallet closes sends before the destination freezes. Missing time for a full
/// nominal transfer means the operator must check the rotation chain immediately.
fn send_alert_due(now_ms: u64, last_send_ms: Option<u64>) -> bool {
    last_send_ms.is_none_or(|last| now_ms >= last.saturating_sub(ALERT_LEAD_MS))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EvmCursor {
    /// First block of the next recent scan, including the reorganisation overlap.
    next: Option<u64>,
    /// Last block still pending in the independent descending scan.
    older: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct TonCursor {
    newest: Option<ton_watch::Cursor>,
    catchup: Option<ton_watch::Cursor>,
    tip: Option<ton_watch::Cursor>,
    older: Option<ton_watch::Cursor>,
}

impl TonCursor {
    /// Keep one catch-up target until its chain reconnects. A tip obtained
    /// from an untrusted endpoint stays tentative until its first page passes.
    fn with_tip(mut self, latest: ton_watch::Cursor) -> eyre::Result<Self> {
        if let Some(tip) = self.tip.or(self.newest)
            && latest != tip
            && latest.lt <= tip.lt
        {
            eyre::bail!("TON watch tip regressed or conflicts with retained history");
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
    fn scan_evm(
        &mut self,
        head: u64,
        committee: CommitteeViewV1,
        mut inspect_range: impl FnMut(u64, u64) -> eyre::Result<bool>,
    ) -> eyre::Result<()> {
        let first = self
            .evm
            .next
            .filter(|&next| next <= head)
            .unwrap_or_else(|| head.saturating_sub(EVM_PAGE_BLOCKS - 1));
        let last = first.saturating_add(EVM_PAGE_BLOCKS - 1).min(head);
        if !inspect_range(first, last)? {
            return Ok(());
        }
        let older = match (self.evm.next, self.evm.older) {
            (None, _) => first.checked_sub(1),
            (_, Some(end)) if end >= first => first.checked_sub(1),
            (_, pending) => pending,
        };
        self.evm = EvmCursor {
            next: Some(last.saturating_sub(EVM_RECHECK_BLOCKS - 1)),
            older,
        };
        // The view was read at head. A partial catch-up page cannot
        // justify changing the last observed expiry at an unseen height.
        if last == head {
            self.generation = committee.generation;
            self.until_ms = committee.until_ms;
        }
        if let Some(end) = older {
            let start = end.saturating_sub(EVM_PAGE_BLOCKS - 1);
            if inspect_range(start, end)? {
                self.evm.older = start.checked_sub(1);
            }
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

enum Source {
    Evm(EvmClient),
    Ton(Box<LiteClient>),
}
impl Source {
    fn rotate_after_refusal(&self) {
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

/// Watch the configured networks independently; one slow endpoint never delays another duty.
pub(super) async fn run(
    host: Arc<NodeHost>,
    config: SccpLightClientKeeper,
    seed: u64,
    shutdown: ShutdownSignal,
) {
    let mut tasks = JoinSet::new();
    for network in NETWORKS {
        let host = Arc::clone(&host);
        let config = config.clone();
        let shutdown = shutdown.clone();
        tasks.spawn(async move { run_lane(host, config, seed, network, shutdown).await });
    }
    shutdown.receive().await;
    tasks.shutdown().await;
}

async fn run_lane(
    host: Arc<NodeHost>,
    config: SccpLightClientKeeper,
    seed: u64,
    network: SccpNetworkV1,
    shutdown: ShutdownSignal,
) {
    let builder = config.clone();
    let lane = join_recoverable(spawn_blocking_recoverable(move || {
        Lane::new(&builder, seed, network)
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
        shutdown.receive().await;
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let mut cadence = Cadence::new(config.poll_interval, lane_seed(seed, network));
    let mut wait = cadence.first();
    loop {
        tokio::select! { () = tokio::time::sleep(wait) => {}, () = shutdown.receive() => return }
        let host = Arc::clone(&host);
        let poll_stop = Arc::clone(&stop);
        let duration = config.poll_budget;
        let poll = spawn_blocking_recoverable(move || {
            let _poll = lane.budget.start(duration);
            let control = SccpNativeReadControl {
                deadline: Instant::now() + duration,
                stop: &poll_stop,
            };
            let result = lane.poll(&host, control);
            (lane, result)
        });
        let finished = tokio::select! {
            result = join_recoverable(poll) => result,
            () = shutdown.receive() => { stop.store(true, Ordering::Release); return; }
        };
        let Ok((returned, result)) = finished else {
            health::Health::Poll(network, health::Duty::Watch, false).report();
            shutdown.receive().await;
            return;
        };
        lane = returned;
        health::Health::Poll(network, health::Duty::Watch, result.is_ok()).report();
        wait = match result {
            Ok(()) => cadence.after_success(),
            Err(error) => {
                iroha_logger::warn!(%error, network = network.profile_key(), "SCCP watch poll unavailable");
                lane.source.rotate_after_refusal();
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
    ) -> eyre::Result<Self> {
        let budget = PollBudget::new();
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
            SccpNetworkV1::TonMainnet | SccpNetworkV1::TonTestnet => Source::Ton(Box::new(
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
            let view = host.state.view();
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
            let view = host.state.view();
            store::routes::get(view.world(), &self.network)
                .and_then(|route| route.revisions.get(&row.revision))
                .filter(|record| record.deployment == row.deployment)
                .map(|record| {
                    (
                        record.activation.is_live(),
                        *store::parameters::get(view.world()),
                    )
                })
        };
        let Some((live, parameters)) = registration else {
            self.rows.rows.remove(index);
            return Ok(());
        };
        let result = match (&self.source, row.deployment) {
            (Source::Evm(client), SccpDeploymentV1::Evm(deployment)) => {
                self.poll_evm(client, deployment.address, &mut row, host, control)
            }
            (Source::Ton(client), SccpDeploymentV1::Ton(deployment)) => {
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
        eyre::ensure!(
            client.chain_id()? == expected_chain,
            "watch RPC chain id differs"
        );
        let head = client.block_number()?;
        let state = client.call(
            &EvmCallRequest::new(address, SELECTOR_COMMITTEE_STATE.to_vec()),
            BlockId::Tag(BlockTag::Number(head)),
        )?;
        let committee = decode_committee_state_return(&state)?;
        let revision = row.revision;
        row.scan_evm(head, committee, |first, last| {
            check(control)?;
            let logs = client.destination_logs(
                address,
                first,
                last,
                &[
                    TOPIC_CERTIFICATE,
                    TOPIC_COMMITTEE_ROTATED,
                    TOPIC_CHECKPOINTED,
                    TOPIC_LATCHED,
                ],
            )?;
            inspect_evm_page(&logs, self.network, revision, control, |evidence| {
                inspect(host, evidence, &self.work, control)
            })
        })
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
        let at = client.get_masterchain_info()?.last;
        let state = client.get_account_state(at, id)?;
        let latest = ton_watch::account_cursor(self.network, &state.proof, &account)
            .ok_or_else(|| eyre::eyre!("TON watch account cursor unavailable"))?;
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
            let mut refusal = None;
            let mut pending = false;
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
                    match inspect(host, evidence, &self.work, control) {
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
                Err(_) => eyre::bail!("TON watch transaction page malformed or unlinked"),
            };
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
            *row = observed;
        }
        Ok(())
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
        return Err(error.into());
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

/// True retires this discovery item; false retains its source page until publication.
fn inspect(
    host: &NodeHost,
    mut evidence: SubmitSccpForgeryEvidenceV1,
    budget: &AllocationBudget,
    control: SccpNativeReadControl<'_>,
) -> eyre::Result<bool> {
    check(control)?;
    let now = wall_clock_ms();
    {
        let view = host.state.view();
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
            Err(
                forgery::ForgeryVerificationError::NotEvidence
                | forgery::ForgeryVerificationError::EvidenceExpired
                | forgery::ForgeryVerificationError::BadSignature,
            ) => return Ok(true),
            Err(error) => return Err(error.into()),
        }
    }
    submit_transaction_at(&host.state, &host.queue, &host.key, evidence.into(), now)?;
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
        assert!(result.is_err());
        assert_eq!(visited, 2);
        assert!(inspect_evm_page(&logs[1..], network, 1, control, |_| Ok(true)).unwrap());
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
    fn refused_watch_pages_rotate_both_endpoint_families() {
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
            source.rotate_after_refusal();
            assert_eq!(preferred(&source), (first + 1) % 2);
            source.rotate_after_refusal();
            assert_eq!(preferred(&source), first);
        }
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

    #[test]
    fn first_evm_refusal_or_queued_evidence_cannot_pin_the_next_endpoint() {
        for queued in [false, true] {
            let mut row = evm_row();
            let result = row.scan_evm(u64::MAX, COMMITTEE, |first, last| {
                assert_eq!((first, last), (u64::MAX - 2047, u64::MAX));
                eyre::ensure!(queued, "refused page");
                Ok(false)
            });
            assert_eq!(result.is_ok(), queued);
            assert_eq!(row.evm, EvmCursor::default());
            assert_eq!((row.generation, row.until_ms), (1, 100));
            let mut calls = Vec::new();
            row.scan_evm(5000, COMMITTEE, |first, last| {
                calls.push((first, last));
                Ok(true)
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
            let result = row.scan_evm(5000, COMMITTEE, |first, last| {
                if (first, last) == (2953, 5000) {
                    return Ok(true);
                }
                assert_eq!((first, last), (905, 2952));
                eyre::ensure!(queued, "refused backfill");
                Ok(false)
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
            row.scan_evm(8000, newer, |first, last| {
                calls.push((first, last));
                Ok(true)
            })
            .unwrap();
            assert_eq!(calls, [(4937, 6984), (905, 2952)]);
            assert_eq!((row.generation, row.until_ms), (2, 200));
            calls.clear();
            row.scan_evm(8000, newer, |first, last| {
                calls.push((first, last));
                Ok(true)
            })
            .unwrap();
            assert_eq!(calls, [(6921, 8000), (0, 904)]);
            assert_eq!((row.generation, row.until_ms), (3, 300));
            assert_eq!(row.evm.older, None);
        }
    }

    #[test]
    fn evm_head_regression_rechecks_the_tip_without_skipping_pending_history() {
        for (head, expected) in [
            (4500, vec![(2453, 4500), (0, 904)]),
            (2500, vec![(453, 2500), (0, 452)]),
            (0, vec![(0, 0)]),
        ] {
            let mut row = evm_row();
            row.scan_evm(5000, COMMITTEE, |_, _| Ok(true)).unwrap();
            let before = row.evm;
            row.scan_evm(head, COMMITTEE, |_, _| Ok(false)).unwrap();
            assert_eq!(row.evm, before);
            let mut calls = Vec::new();
            row.scan_evm(head, COMMITTEE, |first, last| {
                calls.push((first, last));
                Ok(true)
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
