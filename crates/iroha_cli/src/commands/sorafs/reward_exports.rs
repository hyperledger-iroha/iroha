//! Durable incentive state and replayable, immutable daemon exports.
use super::*;
use iroha_fs::{OwnerDirectory, PublishMode};

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Acquire the ledger lock. `acquire` returns `false` when another process holds it.
/// The sidecar remains stable across atomic replacements of the ledger itself.
fn lock_state_with(
    path: &Path,
    acquire: impl FnOnce(&fs::File) -> Result<bool>,
) -> Result<Option<fs::File>> {
    let dir = OwnerDirectory::open(parent_dir(path))?;
    let mut name = path
        .file_name()
        .ok_or_else(|| eyre!("missing ledger name"))?
        .to_owned();
    name.push(".lock");
    let lock = dir.open_lock(&name)?;
    if !acquire(&lock)? {
        return Ok(None);
    }
    dir.require_same_lock(name, &lock)?;
    Ok(Some(lock))
}

/// `None` means that another process holds the lock. Every other failure is an error.
pub(super) fn try_lock_state(path: &Path) -> Result<Option<fs::File>> {
    lock_state_with(path, |lock| match lock.try_lock() {
        Ok(()) => Ok(true),
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(err)) => {
            Err(err).wrap_err("cannot exclusively lock incentives state")
        }
    })
}

pub(super) fn lock_state(path: &Path) -> Result<fs::File> {
    try_lock_state(path)?.ok_or_else(|| {
        eyre!("cannot exclusively lock incentives state: another command is using it")
    })
}

/// Wait for the current holder to finish.
pub(super) fn lock_state_blocking(path: &Path) -> Result<fs::File> {
    lock_state_with(path, |lock| {
        lock.lock()
            .wrap_err("cannot exclusively lock incentives state")?;
        Ok(true)
    })?
    .ok_or_else(|| eyre!("cannot exclusively lock incentives state"))
}

pub(super) fn save_state(path: &Path, bytes: &[u8]) -> Result<()> {
    OwnerDirectory::open(parent_dir(path))?.write_atomic(
        path.file_name()
            .ok_or_else(|| eyre!("missing ledger name"))?,
        bytes,
        PublishMode::Replace,
    )?;
    Ok(())
}

/// `true` when the complete file is already there. Any other content is a conflict.
fn already_published(directory: &OwnerDirectory, name: &str, bytes: &[u8]) -> Result<bool> {
    let conflict = || format!("refusing to overwrite conflicting reward artifact {name}");
    match directory
        .read_regular_optional(name, bytes.len())
        .wrap_err_with(conflict)?
    {
        None => Ok(false),
        Some(existing) if existing.as_slice() == bytes => Ok(true),
        Some(_) => Err(eyre!(conflict())),
    }
}

/// Only an identical, complete file can satisfy a retry after interrupted publication.
fn publish(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let directory = OwnerDirectory::open(dir)?;
    if !already_published(&directory, name, bytes)? {
        directory.write_atomic(name, bytes, PublishMode::CreateNew)?;
    }
    Ok(())
}

fn split_file_path(path: &Path) -> Result<(&Path, &str)> {
    let name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| eyre!("output `{}` needs a UTF-8 file name", path.display()))?;
    Ok((parent_dir(path), name))
}

/// Publish one file completely or not at all. Conflicting content is never replaced.
pub(super) fn publish_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let (dir, name) = split_file_path(path)?;
    publish(dir, name, bytes)
}

/// Content of an owed file, as a reference into the ledger. The ledger itself holds the values,
/// so an edited journal cannot introduce a transfer.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::json::JsonSerialize, norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "details")]
pub(super) enum PendingContent {
    /// Reward instruction at this index of the payout vector.
    Instruction { payout: u64 },
    /// Treasury transfer for the payout at this index.
    Transfer { payout: u64 },
    /// Treasury transfer for a dispute credit.
    Credit { dispute: DisputeId },
}

/// File that a saved command still owes the operator.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct PendingFile {
    path: String,
    content: PendingContent,
}

impl PendingFile {
    pub(super) fn new(path: &Path, content: PendingContent) -> Result<Self> {
        let absolute = std::path::absolute(path)?;
        split_file_path(&absolute)?;
        Ok(Self {
            path: absolute
                .to_str()
                .ok_or_else(|| eyre!("output `{}` needs a UTF-8 path", path.display()))?
                .to_owned(),
            content,
        })
    }

    /// Payout whose treasury transfer this file holds.
    pub(super) fn transfer(&self) -> Option<u64> {
        match self.content {
            PendingContent::Transfer { payout } => Some(payout),
            PendingContent::Instruction { .. } | PendingContent::Credit { .. } => None,
        }
    }

    fn bytes(&self, state: &IncentivesState, service: &RelayPayoutService) -> Result<Vec<u8>> {
        let payout = |index: u64| {
            state
                .payouts
                .get(usize::try_from(index)?)
                .ok_or_else(|| eyre!("owed reward file names an unknown payout"))
        };
        Ok(match self.content {
            PendingContent::Instruction { payout: index } => norito::to_bytes(payout(index)?)?,
            PendingContent::Transfer { payout: index } => {
                norito::to_bytes(&state.payout_transfer(payout(index)?)?)?
            }
            PendingContent::Credit { dispute } => {
                let credit = service
                    .expected_transfers()?
                    .into_iter()
                    .find(|entry| entry.dispute_id == Some(dispute))
                    .ok_or_else(|| eyre!("owed reward file names an unknown credit"))?;
                norito::to_bytes(&credit.transfer)?
            }
        })
    }
}

/// Journal the files of the command that is about to save the ledger. A destination that holds
/// other content fails here, before the ledger changes.
pub(super) fn stage_files(
    state: &mut IncentivesState,
    service: &RelayPayoutService,
    files: Vec<PendingFile>,
) -> Result<()> {
    for (index, file) in files.iter().enumerate() {
        if files[..index].iter().any(|other| other.path == file.path) {
            return Err(eyre!("two reward files share the path `{}`", file.path));
        }
        let (dir, name) = split_file_path(Path::new(&file.path))?;
        already_published(
            &OwnerDirectory::open(dir)?,
            name,
            &file.bytes(state, service)?,
        )?;
    }
    state.pending_files = files;
    Ok(())
}

/// Write the journaled files of a saved ledger, then clear the journal.
pub(super) fn finish_files(
    state_path: &Path,
    state: &mut IncentivesState,
    service: &RelayPayoutService,
) -> Result<()> {
    if state.pending_files.is_empty() {
        return Ok(());
    }
    for file in &state.pending_files {
        publish_file(Path::new(&file.path), &file.bytes(state, service)?)?;
    }
    state.pending_files.clear();
    save_incentives_state(state_path, state)
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
pub(super) struct PendingEpochExports {
    // Half-open interval in the append-only payout vector. The journal contains no
    // independent transfer input and cannot select an arbitrary destination on restart.
    first: u64,
    end: u64,
    instruction_dir: Option<String>,
    transfer_dir: String,
}

#[derive(Clone, Copy)]
pub(super) struct DaemonOutput<'a> {
    pub(super) state_path: &'a Path,
    pub(super) instructions: Option<&'a Path>,
    pub(super) transfers: &'a Path,
    pub(super) archive: Option<&'a Path>,
}

fn directory_key(path: &Path) -> Result<String> {
    OwnerDirectory::open(path)?
        .path()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| eyre!("reward export directory must have a UTF-8 path"))
}

impl DaemonOutput<'_> {
    /// A journal is a retry cursor. A restart still needs the original signed reports,
    /// approved destinations and corresponding bonds before any new export can appear.
    pub(super) fn recover(
        &self,
        state: &mut IncentivesState,
        service: &RelayPayoutService,
        config: &DaemonConfig,
        reports: &Path,
    ) -> Result<()> {
        let Some(pending) = &state.pending_exports else {
            return Ok(());
        };
        let now = unix_now();
        for payout in pending.payouts(state)? {
            let relay = config
                .entry(&payout.relay_id)
                .ok_or_else(|| eyre!("missing pending relay config"))?;
            let report =
                read_finalized_epoch(&reports.join(epoch_filename(payout.relay_id, payout.epoch)))?;
            let bond = read_bond_entry(&relay.bond_path)?;
            let (verified, _) = service.reward_engine().compute_reward(
                &report,
                &bond,
                relay.beneficiary.clone(),
                now,
            )?;
            if &verified != payout {
                return Err(eyre!("pending reward differs from verified epoch"));
            }
        }
        self.finish_pending(state)
    }

    pub(super) fn checkpoint(&self, state: &mut IncentivesState, first: usize) -> Result<()> {
        if first == state.payouts.len() {
            return Ok(());
        }
        state.pending_exports = Some(PendingEpochExports {
            first: u64::try_from(first)?,
            end: u64::try_from(state.payouts.len())?,
            instruction_dir: self.instructions.map(directory_key).transpose()?,
            transfer_dir: directory_key(self.transfers)?,
        });
        // Persist the replay barrier before any transfer or archive becomes visible.
        save_incentives_state(self.state_path, state)?;
        self.finish_pending(state)
    }

    fn finish_pending(&self, state: &mut IncentivesState) -> Result<()> {
        let Some(pending) = &state.pending_exports else {
            return Ok(());
        };
        if pending.instruction_dir != self.instructions.map(directory_key).transpose()?
            || pending.transfer_dir != directory_key(self.transfers)?
        {
            return Err(eyre!(
                "pending reward exports require their original output directories and payout range"
            ));
        }
        for payout in pending.payouts(state)? {
            let base = format!(
                "relay-{}-epoch-{}",
                hex::encode(payout.relay_id),
                payout.epoch
            );
            if let Some(dir) = self.instructions {
                publish(
                    dir,
                    &format!("{base}.reward.to"),
                    &norito::to_bytes(payout)?,
                )?;
            }
            if !payout.is_zero_amount() {
                publish(
                    self.transfers,
                    &format!("{base}.transfer.to"),
                    &norito::to_bytes(&state.payout_transfer(payout)?)?,
                )?;
            }
        }
        state.pending_exports = None;
        save_incentives_state(self.state_path, state)
    }
}

impl PendingEpochExports {
    /// Payouts whose treasury transfers a restart still exports.
    pub(super) fn transfers(&self) -> std::ops::Range<u64> {
        self.first..self.end
    }

    fn payouts<'a>(&self, state: &'a IncentivesState) -> Result<&'a [RelayRewardInstructionV1]> {
        let range = usize::try_from(self.first)?..usize::try_from(self.end)?;
        state
            .payouts
            .get(range)
            .filter(|values| !values.is_empty())
            .ok_or_else(|| eyre!("invalid pending payout range"))
    }
}

pub(super) fn archive_report(
    source: &Path,
    destination: &Path,
    name: &str,
    expected: blake3::Hash,
) -> Result<()> {
    if fs::canonicalize(source)? == fs::canonicalize(destination)? {
        return Err(eyre!(
            "closed epoch source and archive must be separate directories"
        ));
    }
    let inbox = OwnerDirectory::open(source)?;
    let bytes = inbox.read_regular(
        name,
        sorafs_orchestrator::incentives::MAX_FINALIZED_EPOCH_BYTES,
    )?;
    if blake3::hash(&bytes) != expected {
        return Err(eyre!("finalized epoch changed before archival: {name}"));
    }
    publish(destination, name, &bytes)?;
    inbox.remove_regular(name)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::{
        incentives_submission_fixture, sample_budget_id, sample_budget_id_hex,
    };

    fn owed(dir: &Path) -> Vec<PendingFile> {
        [
            ("instruction.to", PendingContent::Instruction { payout: 0 }),
            ("transfer.to", PendingContent::Transfer { payout: 0 }),
        ]
        .map(|(name, content)| PendingFile::new(&dir.join(name), content).unwrap())
        .into()
    }

    #[test]
    fn incentives_interrupted_exports_finish_before_the_next_command() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let mut state = incentives_submission_fixture();
        let service = build_payout_service(&state, sample_budget_id()).unwrap();
        stage_files(&mut state, &service, owed(dir.path())).unwrap();
        // Crash after the ledger was saved and the first file was written.
        save_incentives_state(&path, &state).unwrap();
        let instruction = dir.path().join("instruction.to");
        fs::write(&instruction, norito::to_bytes(&state.payouts[0]).unwrap()).unwrap();

        let (restarted, _) = load_state_service(&path, &sample_budget_id_hex()).unwrap();
        assert!(restarted.pending_files.is_empty());
        assert!(
            load_incentives_state(&path)
                .unwrap()
                .pending_files
                .is_empty()
        );
        assert_eq!(
            fs::read(dir.path().join("transfer.to")).unwrap(),
            norito::to_bytes(&state.payout_transfer(&state.payouts[0]).unwrap()).unwrap()
        );
        // Once the operator collects a file, it is never written again.
        fs::remove_file(dir.path().join("transfer.to")).unwrap();
        load_state_service(&path, &sample_budget_id_hex()).unwrap();
        assert!(!dir.path().join("transfer.to").exists());
    }

    #[test]
    fn incentives_export_conflicts_stop_the_command_and_keep_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let mut state = incentives_submission_fixture();
        let service = build_payout_service(&state, sample_budget_id()).unwrap();
        let transfer = dir.path().join("transfer.to");
        fs::write(&transfer, b"occupied").unwrap();
        assert!(stage_files(&mut state, &service, owed(dir.path())).is_err());
        assert!(state.pending_files.is_empty());
        fs::remove_file(&transfer).unwrap();
        stage_files(&mut state, &service, owed(dir.path())).unwrap();
        save_incentives_state(&path, &state).unwrap();
        fs::write(&transfer, b"occupied").unwrap();
        assert!(load_state_service(&path, &sample_budget_id_hex()).is_err());
        assert_eq!(fs::read(&transfer).unwrap(), b"occupied");
        assert_eq!(load_incentives_state(&path).unwrap().pending_files.len(), 2);
    }

    #[test]
    fn incentives_export_journal_names_only_ledger_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = incentives_submission_fixture();
        let service = build_payout_service(&state, sample_budget_id()).unwrap();
        for content in [
            PendingContent::Instruction { payout: 2 },
            PendingContent::Transfer { payout: u64::MAX },
            PendingContent::Credit { dispute: 0 },
        ] {
            let file = PendingFile::new(&dir.path().join("out.to"), content).unwrap();
            assert!(stage_files(&mut state, &service, vec![file]).is_err());
        }
        let twice = PendingContent::Instruction { payout: 0 };
        let file = || PendingFile::new(&dir.path().join("out.to"), twice).unwrap();
        assert!(stage_files(&mut state, &service, vec![file(), file()]).is_err());
        assert!(PendingFile::new(Path::new("/"), twice).is_err());
    }

    #[test]
    fn incentives_lock_contention_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let held = try_lock_state(&path).unwrap().unwrap();
        assert!(try_lock_state(&path).unwrap().is_none());
        assert!(
            lock_state(&path)
                .unwrap_err()
                .to_string()
                .contains("using it")
        );
        let waiting = thread::spawn({
            let path = path.clone();
            move || lock_state_blocking(&path).map(drop)
        });
        drop(held);
        waiting.join().unwrap().unwrap();
        lock_state(&path).unwrap();
        // A real failure stays one.
        assert!(try_lock_state(&dir.path().join("absent/ledger.json")).is_err());
    }
}
