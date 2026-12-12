//! Independent local issuance of supplemental orders after certified repair failures.
//!
//! Poll a bounded task page and attempt at most one original copy per tick. An
//! unavailable spare or policy grant leaves the ticket eligible for later scans.
//! Once a transaction exists, no ticket rotation, timeout or restart can replace
//! it under the same retained journal. Consensus still decides admission and execution.

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, ensure, eyre};
use iroha_config::parameters::actual::{Root, SorafsRecoveryIssuer as Policy};
use iroha_core::{
    query::signer_finality::certified_block_v1,
    queue::Queue,
    smartcontracts::{
        ValidSingularQuery,
        isi::sorafs::{plan_automatic_replication_recovery, routing_loss},
    },
    state::{State, StateView, WorldReadOnly},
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
use journal::Slot;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Idle,
    Waiting,
    Submitted,
    Applied,
    ReplicaCompleted([u8; 32]),
    ReplicaOverdue([u8; 32]),
}

struct Worker {
    policy: Policy,
    root: PrivateDirectory,
    cursor: Option<[u8; 32]>,
    notices: std::collections::BTreeMap<([u8; 32], [u8; 32]), Outcome>,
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
                (worker, outcome)
            })
            .await;
            let Ok((next, outcome)) = result else {
                iroha_logger::error!("SoraFS recovery issuer task failed");
                shutdown.send();
                return;
            };
            worker = next;
            match outcome {
                Ok(Outcome::Idle | Outcome::Waiting) => {}
                Ok(Outcome::Submitted) => {
                    iroha_logger::info!("SoraFS recovery order queued for consensus")
                }
                Ok(Outcome::Applied) => {
                    iroha_logger::info!("SoraFS recovery order execution certified")
                }
                Ok(Outcome::ReplicaCompleted(id)) => {
                    iroha_logger::info!(order = %hex::encode(id), "SoraFS replacement provider completion certified")
                }
                Ok(Outcome::ReplicaOverdue(id)) => {
                    iroha_logger::warn!(order = %hex::encode(id), "SoraFS replacement lacks a certified completion past its deadline, inspect the provider and reconcile manually")
                }
                Err(_) => iroha_logger::warn!(
                    "SoraFS recovery check failed closed, inspect the issuer journal and certified ledger"
                ),
            }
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
        let Some(task) = self.discover()? else {
            return Ok(Outcome::Idle);
        };
        let scope = Scope {
            network: *self.state.network_id_ref(),
            authority: self.policy.authority.clone(),
            manifest: task.manifest_digest,
            provider: task.provider_id,
        };
        let slot = Slot::open_under(&self.root, &scope)?;
        let attempt = match slot.read()? {
            Some(attempt) => {
                if attempt.ticket_id != task.ticket_id {
                    return Ok(Outcome::Idle);
                }
                if let Some(application) = slot.application(&attempt)? {
                    return self.observe_replacement(
                        &scope,
                        &attempt,
                        application,
                        wall_ms()? / 1000,
                    );
                }
                if slot.dispatched(&attempt)? {
                    return self.reconcile(&scope, &slot, &attempt);
                }
                attempt
            }
            None => {
                let Some(attempt) = self.prepare(&scope, task.ticket_id)? else {
                    return Ok(Outcome::Waiting);
                };
                slot.store(&attempt)?;
                attempt
            }
        };
        self.dispatch(&scope, &slot, &attempt)
    }
}

#[cfg(test)]
mod certified_tests;
#[cfg(test)]
mod tests;
