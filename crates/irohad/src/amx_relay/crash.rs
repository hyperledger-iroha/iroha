//! Publication cuts shared by the isolated workflow tests and disposable validator.
//! The launcher selects one journal directory and destination before startup. No
//! network message or node configuration can arm a cut.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use super::PendingCustody;
use eyre::{Result, ensure, eyre};
use iroha::workflow::{
    Digest32, TransactionStateV1 as State, WorkflowId, WorkflowJournalV1, WorkflowKindV1,
    WorkflowRunnerLease, WorkflowStorage, WorkflowStorageDurability, WorkflowStorageError,
    WorkflowStorageErrorKind,
};
use iroha_fs::{OwnerDirectory, PublishMode};

pub(super) const INTERRUPTED: i32 = 71;
// The flag selects a cut after successful CAS (true) or immediately before it.
pub(super) const CUTS: [(State, bool); 10] = [
    (State::Planned, true),
    (State::Prepared, true),
    (State::Proving, true),
    (State::ReadyToSign, true),
    (State::Signed, true),
    (State::Submitting, true), // intent durable, no transport yet
    (State::Pending, false),   // transport succeeded, acknowledgment lost
    (State::Pending, true),
    (State::Finalized, false), // native checkpoint durable, journal still pending
    (State::Finalized, true),
];

struct Target {
    index: usize,
    journal: PathBuf,
    network: String,
}

static TARGET: OnceLock<Target> = OnceLock::new();

/// Arm only this disposable launcher's first matching AMX publication.
///
/// # Errors
/// Refuses incomplete or out-of-bounds selections and reconfiguration.
pub fn install_test_amx_crash(index: usize, journal: PathBuf, network: String) -> Result<()> {
    ensure!(
        index < CUTS.len()
            && journal.is_absolute()
            && journal.file_name().is_some()
            && !network.is_empty(),
        "invalid AMX publication cut"
    );
    TARGET
        .set(Target {
            index,
            journal,
            network,
        })
        .map_err(|_| eyre!("AMX publication cut already installed"))
}

pub(super) fn validate_target(
    journal: &Path,
    mut routes: impl Iterator<Item = String>,
) -> Result<()> {
    let Some(target) = TARGET.get() else {
        return Ok(());
    };
    ensure!(
        journal == target.journal && routes.any(|network| network == target.network),
        "disposable AMX publication target is outside the launched routes"
    );
    Ok(())
}

pub(super) fn scoped_storage(
    files: Arc<dyn WorkflowStorage>,
    network: &str,
    custody: Arc<PendingCustody>,
) -> Result<Arc<dyn WorkflowStorage>> {
    let Some(target) = TARGET.get().filter(|target| target.network == network) else {
        return Ok(files);
    };
    let journal = &target.journal;
    // Keep the receipt outside the journal's closed inventory. The retained
    // owner refuses directory replacement and the atomic writer never clobbers.
    let owner = OwnerDirectory::open(journal.parent().expect("checked absolute journal"))?;
    let mut name = journal
        .file_name()
        .expect("checked basename")
        .to_os_string();
    name.push(format!(".crash-{}", target.index));
    ensure!(
        owner.open_regular_optional(&name)?.is_none(),
        "AMX publication receipt already exists"
    );
    Ok(Arc::new(InterruptedStore {
        files,
        cut: CUTS[target.index],
        network: target.network.clone(),
        receipt: Some((owner, name, custody)),
    }))
}

pub(super) struct InterruptedStore {
    pub(super) files: Arc<dyn WorkflowStorage>,
    pub(super) cut: (State, bool),
    pub(super) network: String,
    // The write-uncertainty control has no process exit or receipt.
    pub(super) receipt: Option<(OwnerDirectory, OsString, Arc<PendingCustody>)>,
}

impl WorkflowStorage for InterruptedStore {
    fn durability(&self) -> WorkflowStorageDurability {
        self.files.durability()
    }

    fn load(&self, id: &WorkflowId) -> Result<Option<Vec<u8>>, WorkflowStorageError> {
        self.files.load(id)
    }

    fn acquire_runner(
        &self,
        id: &WorkflowId,
    ) -> Result<Box<dyn WorkflowRunnerLease>, WorkflowStorageError> {
        self.files.acquire_runner(id)
    }

    fn compare_and_store(
        &self,
        id: &WorkflowId,
        expected: Option<&Digest32>,
        record: &[u8],
    ) -> Result<(), WorkflowStorageError> {
        let journal = WorkflowJournalV1::decode_record(record).map_err(|_| {
            WorkflowStorageError::new(
                WorkflowStorageErrorKind::Unavailable,
                "cannot classify AMX publication",
            )
        })?;
        let (state, after) = self.cut;
        let stop = journal.id() == *id
            && journal.identity.kind == WorkflowKindV1::AmxRelay
            && journal.identity.driver == super::driver_identity()
            && journal.identity.network == self.network
            && matches!(journal.steps.as_slice(), [step] if step.transaction.as_ref().is_some_and(|tx| tx.state == state));
        if !stop || after {
            self.files.compare_and_store(id, expected, record)?;
        }
        if !stop {
            return Ok(());
        }
        if let Some((owner, name, custody)) = &self.receipt {
            // Reopen the signed record through the ordinary bounded decoder.
            // A journal label alone must never count as a durable checkpoint.
            let operation = journal.steps[0]
                .transaction
                .as_ref()
                .expect("matched transaction");
            if custody
                .check_interrupted_publication(journal.identity.request_context_digest, operation)
                .is_err()
            {
                std::process::exit(73);
            }
            // Only this child exits. Avoid running relay, lease and journal
            // destructors. A failed or colliding receipt cannot count as a cut.
            let published =
                owner.write_private_atomic(name, id.to_hex().as_bytes(), PublishMode::CreateNew);
            std::process::exit(if published.is_ok() { INTERRUPTED } else { 72 });
        }
        Err(WorkflowStorageError::new(
            WorkflowStorageErrorKind::WriteUncertain,
            "interrupted relay publication",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::workflow::{
        MemoryWorkflowStorage, StepDescriptorV1, WorkflowBindingV1, WorkflowPlanV1,
    };

    #[test]
    fn invalid_crash_selections_leave_the_original_store_unarmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workflow-0");
        assert!(install_test_amx_crash(CUTS.len(), path.clone(), "bank-a".into()).is_err());
        assert!(install_test_amx_crash(0, "relative".into(), "bank-a".into()).is_err());
        assert!(install_test_amx_crash(0, path.clone(), String::new()).is_err());
        validate_target(&path, ["bank-a".into()].into_iter()).unwrap();
    }

    #[test]
    fn foreign_journal_passes_through_and_failed_publication_never_fires_a_cut() {
        let store = InterruptedStore {
            files: Arc::new(MemoryWorkflowStorage::default()),
            cut: CUTS[0],
            network: "bank-a".into(),
            receipt: None,
        };
        let plan = WorkflowPlanV1 {
            kind: WorkflowKindV1::AmxRelay,
            instance: "delivery".into(),
            driver: super::super::driver_identity(),
            request_context_digest: [1; 32],
            steps: vec![StepDescriptorV1::transaction("relay", [1; 32])],
        };
        for network in ["bank-b", "bank-a"] {
            let binding = WorkflowBindingV1 {
                network: network.into(),
                authority: "relay_funder_fixture".into(),
            };
            let mut journal = WorkflowJournalV1::new(&plan, &binding, 1).unwrap();
            journal.sequence = 1;
            let id = journal.id();
            let record = journal.encode_record().unwrap();
            assert_eq!(
                store.compare_and_store(&id, None, &[]).unwrap_err().kind,
                WorkflowStorageErrorKind::Unavailable
            );
            assert_eq!(
                store
                    .compare_and_store(&id, Some(&[2; 32]), &record)
                    .unwrap_err()
                    .kind,
                WorkflowStorageErrorKind::Conflict
            );
            assert_eq!(store.load(&id).unwrap(), None);
            let result = store.compare_and_store(&id, None, &record);
            if network == "bank-a" {
                assert_eq!(
                    result.unwrap_err().kind,
                    WorkflowStorageErrorKind::WriteUncertain
                );
            } else {
                result.unwrap();
            }
            assert_eq!(store.load(&id).unwrap(), Some(record));
        }
    }
}
