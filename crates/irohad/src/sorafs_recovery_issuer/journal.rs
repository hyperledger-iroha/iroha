//! A chain of immutable signed attempts per authorized copy, independent of ticket rotation.
//!
//! The submission marker is durable *before* the queue call, and one attempt is dispatched
//! at most once. A crash in between can leave an attempt that never reached a queue. Never
//! infer a fresh dispatch right from a local timeout, absence in a queue or a missing receipt.
//!
//! An attempt that can no longer issue its order gets a successor in its own slot. The issuer
//! first proves that from the certified ledger. One atomic rename then publishes the
//! successor, bound to the exact operation it replaces, and no earlier record changes.
//!
//! Private storage must survive restarts. Its native identities detect copied records. It
//! cannot detect rollback of an entire store or recover a deleted submission marker after the
//! owner exits.

use std::cell::Cell;

use eyre::{Result, ensure, eyre};
use iroha_data_model::transaction::SignedTransaction;
use iroha_fs::{FileIdentity, PrivateDirectory};
use iroha_operation_journal::{Journal, NativeRecord, canonical_bytes};
use iroha_version::codec::DecodeVersioned as _;
use norito::json::{JsonDeserialize, JsonSerialize};
use sorafs_manifest::repair::RepairTicketId;

use super::{Attempt, RepairFinalizedCursorV1, Scope};

// The planner caps the order at 64 KiB. Allow room for its transaction, fee and signature.
const MAX_WIRE: usize = 128 * 1024;
const LIMITS: norito::DecodeLimits =
    norito::DecodeLimits::new(MAX_WIRE, MAX_WIRE, 4 * MAX_WIRE, 8 * 1024 * 1024, 64);

#[derive(PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Preparation {
    scope: [u8; 32],
    root: [u8; 32],
    /// Position in the chain, starting at zero.
    attempt: u8,
    /// Operation of the preceding attempt.
    replaces: Option<[u8; 32]>,
}

#[derive(PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Operation {
    commitment: [u8; 32],
    ticket_id: String,
    planned_at_unix_ms: u64,
    height: u64,
    block_hash: [u8; 32],
    wire: String,
}

#[derive(Clone, Copy, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Applied {
    operation: [u8; 32],
    height: u64,
    block_hash: [u8; 32],
}

#[derive(Clone, Copy)]
struct Progress {
    operation: [u8; 32],
    dispatched: bool,
    applied: Option<Applied>,
}

struct Entry {
    attempt: Attempt,
    operation: Operation,
    progress: Progress,
}

fn identity(id: FileIdentity) -> [u8; 32] {
    let (host, volume, object) = id.local_parts();
    let mut hash = blake3::Hasher::new_derive_key("iroha.sorafs.recovery.local-identity.v1");
    hash.update(&[host])
        .update(&volume.to_le_bytes())
        .update(&object);
    *hash.finalize().as_bytes()
}

/// Signed attempts one authorized copy may consume before an operator must act.
pub(super) const MAX_ATTEMPTS: u8 = 16;

/// Every attempt for one authorized copy, oldest first. All their locks stay held together,
/// so a second issuer can neither act on an attempt nor extend the chain.
pub(super) struct Attempts {
    slots: Vec<Slot>,
}

impl Attempts {
    /// Retain the issuer's original root and open the complete chain, creating its first slot.
    pub(super) fn open(root: &PrivateDirectory, scope: &Scope) -> Result<Self> {
        let mut slots = vec![Slot::open_under(root, scope)?];
        while let Some(attempt) = Self::following(slots.len()) {
            let replaces = slots.last().and_then(Slot::retained_operation);
            let Some(slot) = Slot::open_existing(root, scope, attempt, replaces)? else {
                break;
            };
            slots.push(slot);
        }
        Ok(Self { slots })
    }

    fn following(len: usize) -> Option<u8> {
        u8::try_from(len)
            .ok()
            .filter(|attempt| *attempt < MAX_ATTEMPTS)
    }

    /// The only slot that may still prepare or dispatch.
    pub(super) fn current(&self) -> &Slot {
        self.slots.last().expect("a chain retains its first slot")
    }

    pub(super) fn count(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn exhausted(&self) -> bool {
        Self::following(self.slots.len()).is_none()
    }

    /// Publish the slot that replaces the current attempt. The caller must hold certified
    /// proof that the retained operation can never issue its order from now on.
    pub(super) fn succeed(&mut self, root: &PrivateDirectory) -> Result<&Slot> {
        let current = self.current();
        let replaces = current
            .inspect()?
            .map(|entry| entry.progress.operation)
            .ok_or_else(|| eyre!("an unused recovery slot has no successor"))?;
        let attempt = Self::following(self.slots.len())
            .ok_or_else(|| eyre!("recovery attempts exhausted"))?;
        let scope = current.scope.clone();
        self.slots
            .push(Slot::publish(root, &scope, attempt, Some(replaces))?);
        Ok(self.current())
    }
}

/// Exclusive private custody. Only the issuer can verify eligibility and ledger outcomes.
pub(super) struct Slot {
    journal: Journal,
    scope: Scope,
    preparation: Preparation,
    custody: [u8; 32],
    observed: Cell<Option<Progress>>,
}

impl Slot {
    /// The configured root must already exist and retain its original owner-only permissions.
    #[cfg(test)]
    pub(super) fn open(root: &std::path::Path, scope: &Scope) -> Result<Self> {
        ensure!(
            root.is_absolute(),
            "recovery journal requires an absolute root"
        );
        Self::open_under(&PrivateDirectory::open(root)?, scope)
    }

    /// Open the first slot under the issuer's original root without re-opening its path.
    pub(super) fn open_under(root: &PrivateDirectory, scope: &Scope) -> Result<Self> {
        match Self::open_existing(root, scope, 0, None)? {
            Some(slot) => Ok(slot),
            None => Self::publish(root, scope, 0, None),
        }
    }

    fn preparation(
        root: &PrivateDirectory,
        scope: &Scope,
        attempt: u8,
        replaces: Option<[u8; 32]>,
    ) -> Result<(Preparation, String)> {
        let mut hash = blake3::Hasher::new_derive_key("iroha.sorafs.recovery.slot.v1");
        hash.update(scope.network.as_bytes())
            .update(&norito::encode_canonical(&scope.authority)?)
            .update(&scope.manifest)
            .update(&scope.provider);
        let scope = *hash.finalize().as_bytes();
        let name = format!("recovery-{}-{attempt}", hex::encode(scope));
        let preparation = Preparation {
            scope,
            root: identity(root.identity()?),
            attempt,
            replaces,
        };
        Ok((preparation, name))
    }

    /// Publish an initialized request and lock in one no-replace rename. A competing
    /// creator or uncertain publication must be reconciled at the same name later.
    fn publish(
        root: &PrivateDirectory,
        scope: &Scope,
        attempt: u8,
        replaces: Option<[u8; 32]>,
    ) -> Result<Self> {
        let (preparation, name) = Self::preparation(root, scope, attempt, replaces)?;
        let bytes = canonical_bytes(&preparation)?;
        root.publish_private_child(&name, &[("lock", &[]), ("preparation.json", &bytes)])?;
        Self::open_existing(root, scope, attempt, replaces)?
            .ok_or_else(|| eyre!("published recovery slot disappeared"))
    }

    fn open_existing(
        root: &PrivateDirectory,
        scope: &Scope,
        attempt: u8,
        replaces: Option<[u8; 32]>,
    ) -> Result<Option<Self>> {
        let (preparation, name) = Self::preparation(root, scope, attempt, replaces)?;
        let Some(journal) = Journal::open_optional_child(root, &name)? else {
            return Ok(None);
        };
        let directory = root.open_child(&name)?;
        let lock = directory.open_read("lock")?;
        ensure!(lock.metadata()?.len() == 0, "invalid recovery lock");
        let mut hash = blake3::Hasher::new_derive_key("iroha.sorafs.recovery.custody.v1");
        hash.update(&preparation.scope)
            .update(&preparation.root)
            .update(&identity(directory.identity()?))
            .update(&identity(FileIdentity::of(&lock)?));
        let slot = Self {
            journal,
            scope: scope.clone(),
            preparation,
            custody: *hash.finalize().as_bytes(),
            observed: Cell::new(None),
        };
        slot.inspect()?;
        Ok(Some(slot))
    }

    /// The operation this held slot last showed, if any.
    fn retained_operation(&self) -> Option<[u8; 32]> {
        self.observed.get().map(|progress| progress.operation)
    }

    fn operation(&self, attempt: &Attempt) -> Result<Operation> {
        ensure!(
            RepairTicketId::is_valid_str(&attempt.ticket_id)
                && attempt.planned_at_unix_ms > 0
                && attempt.height > 0
                && attempt.block_hash != [0; 32]
                && attempt.transaction.network_id() == Some(&self.scope.network)
                && attempt.transaction.authority() == &self.scope.authority,
            "invalid recovery attempt binding"
        );
        let wire = attempt
            .transaction
            .wire_plan_v1()?
            .into_vec_bounded(MAX_WIRE)?;
        let mut hash = blake3::Hasher::new_derive_key("iroha.sorafs.recovery.operation.v1");
        hash.update(&self.custody)
            .update(&attempt.planned_at_unix_ms.to_le_bytes())
            .update(&attempt.height.to_le_bytes())
            .update(&attempt.block_hash)
            .update(&(attempt.ticket_id.len() as u64).to_le_bytes())
            .update(attempt.ticket_id.as_bytes())
            .update(&wire);
        Ok(Operation {
            commitment: *hash.finalize().as_bytes(),
            ticket_id: attempt.ticket_id.clone(),
            planned_at_unix_ms: attempt.planned_at_unix_ms,
            height: attempt.height,
            block_hash: attempt.block_hash,
            wire: hex::encode(wire),
        })
    }

    fn inspect(&self) -> Result<Option<Entry>> {
        let entry = norito::with_decode_limits_scope(LIMITS, || {
            self.journal.read_native_inventory_scope(|reader| {
                ensure!(
                    reader
                        .read_native::<Preparation>(NativeRecord::Request)?
                        .as_ref()
                        == Some(&self.preparation),
                    "recovery slot lost its original scope"
                );
                // Neither additional stage is valid here, regardless of its contents.
                for stage in [NativeRecord::Payload, NativeRecord::Retired] {
                    ensure!(
                        reader.read_native::<bool>(stage)?.is_none(),
                        "unexpected recovery stage"
                    );
                }
                let Some(operation) = reader.read_native::<Operation>(NativeRecord::Operation)?
                else {
                    ensure!(!reader.has_dispatch_evidence()?, "missing signed recovery");
                    return Ok(None);
                };
                ensure!(
                    operation.wire.len() <= 2 * MAX_WIRE,
                    "oversized signed recovery"
                );
                norito::core::reserve_decode_allocation(operation.wire.len() / 2)?;
                let wire = hex::decode(&operation.wire)?;
                let attempt = Attempt {
                    ticket_id: operation.ticket_id.clone(),
                    planned_at_unix_ms: operation.planned_at_unix_ms,
                    height: operation.height,
                    block_hash: operation.block_hash,
                    transaction: SignedTransaction::decode_all_versioned(&wire)?,
                };
                ensure!(
                    self.operation(&attempt)? == operation,
                    "recovery original differs"
                );
                let dispatched = reader.submission_recorded(&operation)?;
                let applied = self.journal.read_applied_evidence::<Applied>()?;
                if let Some(receipt) = applied {
                    ensure!(
                        dispatched
                            && receipt.operation == operation.commitment
                            && receipt.height > operation.height
                            && receipt.block_hash != [0; 32],
                        "invalid recovery application evidence"
                    );
                }
                let progress = Progress {
                    operation: operation.commitment,
                    dispatched,
                    applied,
                };
                Ok(Some(Entry {
                    attempt,
                    operation,
                    progress,
                }))
            })
        })?;
        if let Some(old) = self.observed.get() {
            ensure!(
                entry.as_ref().is_some_and(|e| {
                    e.progress.operation == old.operation
                        && (!old.dispatched || e.progress.dispatched)
                        && (old.applied.is_none() || old.applied == e.progress.applied)
                }),
                "held recovery journal regressed"
            );
        }
        self.observed.set(entry.as_ref().map(|e| e.progress));
        Ok(entry)
    }

    fn exact(&self, attempt: &Attempt) -> Result<Entry> {
        let entry = self
            .inspect()?
            .ok_or_else(|| eyre!("recovery has no signed original"))?;
        ensure!(
            entry.operation == self.operation(attempt)?,
            "substituted recovery attempt"
        );
        Ok(entry)
    }

    pub(super) fn read(&self) -> Result<Option<Attempt>> {
        Ok(self.inspect()?.map(|entry| entry.attempt))
    }

    pub(super) fn store(&self, attempt: &Attempt) -> Result<()> {
        let record = self.operation(attempt)?;
        if let Some(entry) = self.inspect()? {
            ensure!(
                entry.operation == record,
                "recovery original already retained"
            );
        } else {
            self.journal.write_operation(&record)?;
            self.exact(attempt)?;
        }
        Ok(())
    }

    pub(super) fn dispatched(&self, attempt: &Attempt) -> Result<bool> {
        Ok(self.exact(attempt)?.progress.dispatched)
    }

    /// Only a fresh durable marker permits the caller's single queue attempt.
    pub(super) fn mark_dispatch(&self, attempt: &Attempt) -> Result<bool> {
        let entry = self.exact(attempt)?;
        if entry.progress.dispatched {
            return Ok(false);
        }
        let first = self.journal.record_submission(&entry.operation)?;
        ensure!(
            self.dispatched(attempt)?,
            "missing recovery submission marker"
        );
        Ok(first)
    }

    pub(super) fn application(&self, attempt: &Attempt) -> Result<Option<RepairFinalizedCursorV1>> {
        Ok(self
            .exact(attempt)?
            .progress
            .applied
            .map(|receipt| RepairFinalizedCursorV1 {
                height: receipt.height,
                block_hash: receipt.block_hash,
            }))
    }

    pub(super) fn mark_applied(
        &self,
        attempt: &Attempt,
        height: u64,
        block_hash: [u8; 32],
    ) -> Result<()> {
        let entry = self.exact(attempt)?;
        ensure!(
            entry.progress.dispatched && height > attempt.height && block_hash != [0; 32],
            "recovery application requires a later certified cut after dispatch"
        );
        let receipt = Applied {
            operation: entry.operation.commitment,
            height,
            block_hash,
        };
        self.journal.write_applied_evidence(&receipt)?;
        ensure!(
            self.exact(attempt)?.progress.applied == Some(receipt),
            "recovery application evidence differs"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
