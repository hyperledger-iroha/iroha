//! Durable incentive state and replayable, immutable daemon exports.
use super::*;
use iroha_fs::{OwnerDirectory, PublishMode};

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// The sidecar remains stable across atomic replacements of the ledger itself.
pub(super) fn lock_state(path: &Path) -> Result<fs::File> {
    let dir = OwnerDirectory::open(parent_dir(path))?;
    let mut name = path
        .file_name()
        .ok_or_else(|| eyre!("missing ledger name"))?
        .to_owned();
    name.push(".lock");
    let lock = dir.open_lock(&name)?;
    lock.try_lock()
        .map_err(|err| eyre!("cannot exclusively lock incentives state: {err}"))?;
    dir.require_same_lock(name, &lock)?;
    Ok(lock)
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

/// Only an identical, complete file can satisfy a retry after interrupted publication.
fn publish(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let directory = OwnerDirectory::open(dir)?;
    if let Some(existing) = directory.read_regular_optional(name, bytes.len())? {
        if existing.as_slice() != bytes {
            return Err(eyre!(
                "refusing to overwrite conflicting reward artifact {name}"
            ));
        }
    } else {
        directory.write_atomic(name, bytes, PublishMode::CreateNew)?;
    }
    Ok(())
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
pub(super) struct PendingEpochExports {
    // Half-open interval in the append-only payout vector. The journal contains no
    // independent transfer input and cannot select an arbitrary destination on restart.
    first: u64,
    end: u64,
    instruction_dir: Option<String>,
    transfer_dir: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct DaemonOutput<'a> {
    pub(super) state_path: &'a Path,
    pub(super) instructions: Option<&'a Path>,
    pub(super) transfers: Option<&'a Path>,
    pub(super) archive: Option<&'a Path>,
}

fn directory_key(path: Option<&Path>) -> Result<Option<String>> {
    path.map(|dir| {
        OwnerDirectory::open(dir)?
            .path()
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| eyre!("reward export directory must have a UTF-8 path"))
    })
    .transpose()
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
        if self.instructions.is_some() || self.transfers.is_some() {
            state.pending_exports = Some(PendingEpochExports {
                first: u64::try_from(first)?,
                end: u64::try_from(state.payouts.len())?,
                instruction_dir: directory_key(self.instructions)?,
                transfer_dir: directory_key(self.transfers)?,
            });
        }
        // Persist the replay barrier before any transfer or archive becomes visible.
        save_incentives_state(self.state_path, state)?;
        self.finish_pending(state)
    }

    fn finish_pending(&self, state: &mut IncentivesState) -> Result<()> {
        let Some(pending) = &state.pending_exports else {
            return Ok(());
        };
        if pending.instruction_dir != directory_key(self.instructions)?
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
            if let Some(dir) = self.transfers
                && !payout.is_zero_amount()
            {
                let transfer = payout.to_transfer_instruction(&state.treasury_account);
                publish(
                    dir,
                    &format!("{base}.transfer.to"),
                    &norito::to_bytes(&transfer)?,
                )?;
            }
        }
        state.pending_exports = None;
        save_incentives_state(self.state_path, state)
    }
}

impl PendingEpochExports {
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
