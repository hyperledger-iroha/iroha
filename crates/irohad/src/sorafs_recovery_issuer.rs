//! Independent local issuance of supplemental orders after certified repair failures.
//!
//! Poll a bounded task page and attempt at most one authorized copy per tick. An
//! unavailable spare or policy grant is reported with its reason and leaves the ticket
//! eligible for later scans.
//!
//! A signed attempt is handed to the queue at most once. No ticket rotation, local
//! timeout or restart can replace one that might still execute. A fresh attempt needs
//! proof that the previous one cannot issue its order any more: certified expiry
//! without inclusion, a certified failed execution, or the certified expiry of the
//! order it issued. An attempt this journal never dispatched may lapse on the local
//! clock. Each copy has a bounded number of attempts with a doubling pause between them.
//! An idle network certifies no later time, so a lost submission waits for its next
//! block. Consensus still decides admission and execution.

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, ensure, eyre};
use iroha_config::parameters::actual::{Root, SorafsRecoveryIssuer as Policy};
use iroha_core::{
    query::signer_finality::certified_block_v1,
    queue::Queue,
    smartcontracts::{
        ValidSingularQuery,
        isi::sorafs::{lost_copy_is_covered, plan_automatic_replication_recovery, routing_loss},
    },
    state::{
        State, StateReadOnlyWithTransactions as _, StateView, TransactionsReadOnly as _,
        WorldReadOnly,
    },
    sumeragi::certified_chain::CertifiedChain,
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::sorafs::IssueReplicationOrder,
    query::sorafs::prelude::FindSorafsRepairTasks,
    sorafs::moderation_ledger::{
        RepairFinalizedCursorV1, RepairLedgerTaskV1, RepairLedgerTerminalKindV1,
    },
    transaction::{
        Executable, FeeChargeKind, FeePaymentIntent, SignedTransaction, TransactionBuilder,
        TransactionEntrypoint,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use mv::storage::StorageReadOnly as _;
use sorafs_manifest::capacity::ReplicationOrderV1;

use crate::runtime_credential::load_account_bound_software_key_v1;
mod journal;
mod transactions;
use journal::{Attempts, Slot};
use transactions::{End, Preparation, Standing, settled};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    network: NetworkId,
    authority: AccountId,
    manifest: [u8; 32],
    provider: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Attempt {
    ticket_id: String,
    planned_at_unix_ms: u64,
    height: u64,
    block_hash: [u8; 32],
    transaction: SignedTransaction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Idle,
    Waiting,
    Submitted,
    Applied,
    ReplicaCompleted([u8; 32]),
    ReplicaOverdue([u8; 32]),
    /// The last attempt cannot take effect. A fresh one follows after a pause.
    Ended(End),
    /// Certified state or the configured window permits no order for this lost copy now.
    Refused {
        after: Option<End>,
        reason: String,
    },
    /// Every permitted attempt ended without a replacement.
    Exhausted,
}

/// How often the log repeats an outcome that may need an operator.
const OPERATOR_NOTICE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Tickets of one copy can be refused for different reasons. Remember this many.
const MAX_COPY_NOTICES: usize = 16;

impl Outcome {
    const fn may_need_operator(&self) -> bool {
        matches!(
            self,
            Self::ReplicaOverdue(_) | Self::Refused { .. } | Self::Exhausted
        )
    }
}

/// A manifest digest and the provider that lost its copy.
type Copy = ([u8; 32], [u8; 32]);

struct Worker {
    policy: Policy,
    root: PrivateDirectory,
    cursor: Option<[u8; 32]>,
    /// Copy considered by the current tick.
    copy: Option<Copy>,
    /// Current outcomes of each copy that the log already has, and when it got them.
    notices: std::collections::BTreeMap<Copy, Vec<(Outcome, Instant)>>,
    state: Arc<State>,
    queue: Arc<Queue>,
    shutdown: ShutdownSignal,
}

fn credential(policy: &Policy) -> Result<KeyPair> {
    let key = load_account_bound_software_key_v1(&policy.credential, &policy.authority)
        .map_err(|_| eyre!("recovery credential unavailable"))?;
    ensure!(
        key.public_key().algorithm() == Algorithm::Ed25519
            && AccountId::new(key.public_key().clone()) == policy.authority,
        "recovery requires the configured direct Ed25519 issuer"
    );
    Ok(key)
}

fn validate_policy(policy: &Policy) -> Result<()> {
    use iroha_config::parameters::defaults::sorafs::repair::RECOVERY_COPY_LIMIT;
    ensure!(
        policy.valid_from_unix_ms > 0
            && policy.valid_from_unix_ms < policy.valid_until_unix_ms
            && policy.valid_until_unix_ms < u64::MAX
            && (1..=3600).contains(&policy.interval_secs)
            && (1..=RECOVERY_COPY_LIMIT).contains(&policy.copies.len())
            && policy
                .copies
                .iter()
                .all(|(manifest, provider)| *manifest != [0; 32] && *provider != [0; 32])
            && policy.credential.is_absolute()
            && policy.journal_dir.is_absolute()
            && policy.credential != policy.journal_dir,
        "invalid recovery authorization"
    );
    policy.fee_payment.validate()?;
    ensure!(
        matches!(policy.fee_payment, FeePaymentIntent::Authority(_))
            && policy
                .fee_payment
                .charge_limits()
                .iter()
                .any(|cap| cap.kind == FeeChargeKind::Nexus),
        "recovery requires an authority-paid fee ceiling"
    );
    Ok(())
}

fn check_role(policy: &Policy, config: &Root) -> Result<()> {
    let key = credential(policy)?;
    let public = key.public_key();
    let storage = &config.torii.sorafs_storage;
    let signers = &storage.native_transaction_signers;
    let finance = &config.torii.sorafs_appeal_finance_settlement;
    let token_signer = storage.stream_tokens.signer.as_ref();
    let raw: [u8; 32] = public
        .to_bytes()
        .1
        .try_into()
        .map_err(|_| eyre!("invalid recovery key"))?;
    ensure!(
        public != config.common.key_pair.public_key()
            && config
                .gov
                .sorafs_pin_policy
                .approval_signers
                .iter()
                .all(|signer| signer.public_key != *public)
            && finance
                .submitter_signers
                .iter()
                .all(|signer| signer.public_key != *public)
            && finance
                .checkpoint_provider
                .as_ref()
                .is_none_or(|signer| signer.public_key != *public)
            && token_signer.is_none_or(|signer| {
                signer
                    .native
                    .as_ref()
                    .is_none_or(|native| native.operator != policy.authority)
                    && ![
                        signer.public_key,
                        signer.observer.authority.public_key,
                        signer.attester.authority.public_key,
                    ]
                    .contains(&raw)
            })
            && [
                &signers.proof_outcome,
                &signers.repair,
                &signers.reserve,
                &signers.orderbook
            ]
            .into_iter()
            .flatten()
            .all(|role| role.public_key != *public)
            && storage
                .provider_ingest_runtime
                .as_ref()
                .is_none_or(|ingest| ingest.completion_signer_public_key != *public)
            && config
                .torii
                .sorafs_repair
                .source
                .as_ref()
                .is_none_or(|source| source.authority != policy.authority)
            && storage
                .stream_tokens
                .admission_native
                .as_ref()
                .is_none_or(|gateway| [
                    &gateway.operator,
                    &gateway.observer,
                    &gateway.reputation_recorder
                ]
                .into_iter()
                .all(|account| account != &policy.authority)),
        "recovery issuance requires a separate key"
    );
    Ok(())
}

pub(super) fn start(
    policy: Policy,
    config: &Root,
    state: Arc<State>,
    queue: Arc<Queue>,
    shutdown: ShutdownSignal,
) -> Result<Child> {
    validate_policy(&policy)?;
    check_role(&policy, config)?;
    ensure!(
        *state.network_id_ref() == NetworkId::from_genesis_hash(config.genesis.expected_hash),
        "recovery issuer network mismatch"
    );
    let mut worker = Worker {
        root: PrivateDirectory::open(&policy.journal_dir)?,
        policy,
        cursor: None,
        copy: None,
        notices: Default::default(),
        state,
        queue,
        shutdown: shutdown.clone(),
    };
    let task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(worker.policy.interval_secs));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = shutdown.receive() => return,
                _ = interval.tick() => {}
            }
            let result = tokio::task::spawn_blocking(move || {
                let outcome = worker.tick();
                worker.report(&outcome);
                worker
            })
            .await;
            let Ok(next) = result else {
                crate::sorafs_service_supervision::stopped_until_shutdown(
                    "recovery issuer",
                    "the issuer task panicked",
                    &shutdown,
                )
                .await;
                return;
            };
            worker = next;
        }
    });
    Ok(Child::new(task, OnShutdown::Wait(Duration::from_secs(10))))
}

fn wall_ms() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn authorized(policy: &Policy, ms: u64) -> bool {
    (policy.valid_from_unix_ms..policy.valid_until_unix_ms).contains(&ms)
}

fn matches_loss(policy: &Policy, task: &RepairLedgerTaskV1) -> bool {
    policy
        .copies
        .contains(&(task.manifest_digest, task.provider_id))
        && task.terminal_outcome.as_ref().is_some_and(|outcome| {
            matches!(
                outcome.kind,
                RepairLedgerTerminalKindV1::Failed(_) | RepairLedgerTerminalKindV1::Escalated(_)
            ) && authorized(policy, outcome.finalized_at_unix_ms)
        })
}

/// Bind query and planning time to the exact tip of this view.
fn certified_tip(view: &StateView<'_>) -> Result<(RepairFinalizedCursorV1, u64)> {
    let height = u64::try_from(view.height())?;
    let block_hash = *view
        .latest_block_hash()
        .ok_or_else(|| eyre!("missing recovery tip"))?
        .as_ref();
    let chain = CertifiedChain::new(view).map_err(|_| eyre!("unavailable certified chain"))?;
    let tip = certified_block_v1(&chain, height, block_hash)
        .map_err(|_| eyre!("uncertified recovery tip"))?;
    Ok((
        RepairFinalizedCursorV1 { height, block_hash },
        tip.block_time_ms(),
    ))
}

impl Worker {
    fn discover(&mut self) -> Result<Option<RepairLedgerTaskV1>> {
        let view = self.state.view();
        let (tip, ledger_ms) = certified_tip(&view)?;
        if ledger_ms < self.policy.valid_from_unix_ms {
            return Ok(None);
        }
        let page = FindSorafsRepairTasks::new(Some(tip), self.cursor, 16)
            .execute(&view)
            .map_err(|_| eyre!("repair task page unavailable"))?;
        ensure!(page.finalized_cursor == tip, "repair task page moved");
        // Advance before any fallible custody or planning work. One blocked ticket
        // must never starve a later loss, including another ticket on this pair.
        let mut tasks = page.tasks.into_iter();
        let selected = tasks.find(|task| matches_loss(&self.policy, task));
        self.cursor = match &selected {
            Some(task) if tasks.len() != 0 => Some(task.task_id),
            _ if page.has_more => page.next_after_task_id,
            _ => None,
        };
        Ok(selected)
    }

    fn tick(&mut self) -> Result<Outcome> {
        self.copy = None;
        let Some(task) = self.discover()? else {
            return Ok(Outcome::Idle);
        };
        let scope = Scope {
            network: *self.state.network_id_ref(),
            authority: self.policy.authority.clone(),
            manifest: task.manifest_digest,
            provider: task.provider_id,
        };
        self.copy = Some((scope.manifest, scope.provider));
        let mut attempts = Attempts::open(&self.root, &scope)?;
        let ended = if let Some(attempt) = attempts.current().read()? {
            let slot = attempts.current();
            let end = match self.standing(&scope, slot, &attempt)? {
                Standing::Current(outcome) => return Ok(outcome),
                Standing::Undispatched if attempt.ticket_id == task.ticket_id => {
                    return self.dispatch(&scope, slot, &attempt);
                }
                Standing::Undispatched => return Ok(Outcome::Idle),
                Standing::Ended(end) => end,
            };
            if attempts.exhausted() {
                return Ok(if settled(&self.state.view(), &scope)? {
                    Outcome::Idle
                } else {
                    self.notify(&scope, Outcome::Exhausted)
                });
            }
            if !self.may_retry(&attempt, attempts.count())? {
                return Ok(self.notify(&scope, Outcome::Ended(end)));
            }
            Some(end)
        } else {
            None
        };
        let next = match self.prepare(&scope, task.ticket_id)? {
            Preparation::Signed(next) => next,
            Preparation::Refused(reason) => {
                let refused = Outcome::Refused {
                    after: ended,
                    reason,
                };
                return Ok(self.notify(&scope, refused));
            }
            Preparation::Skipped => return Ok(Outcome::Waiting),
        };
        let slot = if ended.is_some() {
            attempts.succeed(&self.root)?
        } else {
            attempts.current()
        };
        slot.store(&next)?;
        // A fresh attempt reports its own end, also when it ends like the one before.
        self.notices.remove(&(scope.manifest, scope.provider));
        self.dispatch(&scope, slot, &next)
    }

    /// Log what a tick did, and for which copy.
    fn report(&self, outcome: &Result<Outcome>) {
        let (manifest, provider) = self
            .copy
            .map_or_else(Default::default, |(manifest, provider)| {
                (hex::encode(manifest), hex::encode(provider))
            });
        match outcome {
            Ok(Outcome::Idle | Outcome::Waiting) => {}
            Ok(Outcome::Submitted) => {
                iroha_logger::info!(%manifest, %provider, "SoraFS recovery order queued for consensus")
            }
            Ok(Outcome::Applied) => {
                iroha_logger::info!(%manifest, %provider, "SoraFS recovery order execution certified")
            }
            Ok(Outcome::ReplicaCompleted(id)) => {
                iroha_logger::info!(%manifest, %provider, order = %hex::encode(id), "SoraFS replacement provider completion certified")
            }
            Ok(Outcome::ReplicaOverdue(id)) => {
                iroha_logger::warn!(%manifest, %provider, order = %hex::encode(id), "SoraFS replacement lacks a certified completion past its deadline, inspect the provider and reconcile manually")
            }
            Ok(Outcome::Ended(end)) => {
                iroha_logger::warn!(
                    %manifest,
                    %provider,
                    ?end,
                    "SoraFS recovery attempt ended without a replacement, a fresh one follows after a pause"
                )
            }
            Ok(Outcome::Refused {
                after: Some(End::Expired),
                reason,
            }) => {
                iroha_logger::warn!(
                    %manifest,
                    %provider,
                    %reason,
                    "SoraFS replacement order expired without a completion and no other order is possible yet, report a new repair failure of this copy to authorize one"
                )
            }
            Ok(Outcome::Refused { after, reason }) => {
                iroha_logger::warn!(
                    %manifest,
                    %provider,
                    previous = ?after,
                    %reason,
                    "SoraFS cannot order a replacement for this lost copy, it is planned again on every scan"
                )
            }
            Ok(Outcome::Exhausted) => {
                iroha_logger::error!(
                    %manifest,
                    %provider,
                    "SoraFS recovery exhausted its attempts for this copy, replace it manually"
                )
            }
            Err(error) => iroha_logger::warn!(
                %manifest,
                %provider,
                error = %format!("{error:#}"),
                "SoraFS recovery check failed closed, inspect the issuer journal and certified ledger"
            ),
        }
    }
}

#[cfg(test)]
mod certified_tests;
#[cfg(test)]
mod tests;
