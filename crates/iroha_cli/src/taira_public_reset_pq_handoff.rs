//! Transfer a signed, attempt-local PQ seat into the working directory.
//! The only transfer is a no-replace rename. Rollback quarantines the
//! containing state directory and can never re-enroll or return a used seat.

use super::super::pq;
use super::*;

pub(super) const DIRECTORY: &str = "pq-finality";
const INTENT: &str = "pq-seat-move.intent.json";

#[derive(Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct MoveIntent {
    schema: String,
    inventory_sha256: String,
    authorization_nonce: String,
    validator: String,
    device: u64,
    inode: u64,
}

struct Transfer<'a> {
    admitted: &'a HostAdmission,
    seat: &'a pq::Seat,
    source: PathBuf,
    destination: PathBuf,
    rollback: PathBuf,
    device: u64,
}

fn private_directory(path: &Path) -> Result<fs::Metadata> {
    require_root_directory(path, true, "private PQ seat directory")?;
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == 0
            && metadata.gid() == 0
            && metadata.mode() & 0o7777 == 0o700,
        "PQ directory must retain direct root:root 0700 custody"
    );
    Ok(metadata)
}

fn check_file(metadata: &fs::Metadata, device: u64) -> Result<()> {
    ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.dev() == device
            && metadata.uid() == 0
            && metadata.gid() == 0
            && metadata.mode() & 0o7777 == 0o600,
        "PQ seat files must be direct, single-link root:root 0600 files"
    );
    Ok(())
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).wrap_err("inspect PQ seat location"),
    }
}

impl<'a> Transfer<'a> {
    fn for_state(admitted: &'a HostAdmission, state: &Path) -> Result<Option<Self>> {
        let Some(plan) = &admitted.inventory.pq_bootstrap else {
            return Ok(None);
        };
        let HostTarget::Validator(validator) = &admitted.target else {
            return Err(eyre!("PQ enrollment requires a validator target"));
        };
        let seat = plan
            .seats
            .iter()
            .find(|seat| seat.validator == validator.slug)
            .ok_or_else(|| eyre!("signed PQ plan lacks this validator"))?;
        let source = guest_path(&seat.source_path);
        require_root_directory(state, false, "PQ working directory")?;
        let device = fs::symlink_metadata(state)?.dev();
        // Admission binds the path components. Recheck the three private
        // directories cutover-<id>/pq/<validator> on the actual guest.
        let mut ancestor = source.as_path();
        for _ in 0..3 {
            ancestor = ancestor
                .parent()
                .ok_or_else(|| eyre!("incomplete PQ seat path"))?;
            ensure!(
                private_directory(ancestor)?.dev() == device,
                "PQ seat and working directory require one atomic filesystem"
            );
        }
        Ok(Some(Self {
            admitted,
            seat,
            source,
            destination: state.join(DIRECTORY),
            rollback: Path::new(&validator.reset_guard)
                .join("rollback")
                .join(&admitted.inventory.authorization_nonce),
            device,
        }))
    }

    // Check custody of the entire offline enrollment without reading any
    // private material. Never walk a running validator's growing vote archive.
    fn check_offline_tree(&self, directory: &Path) -> Result<()> {
        let mut pending = vec![directory.to_owned()];
        while let Some(parent) = pending.pop() {
            ensure_action_deadline(self.admitted)?;
            ensure!(
                private_directory(&parent)?.dev() == self.device,
                "PQ seat crosses a filesystem"
            );
            for entry in fs::read_dir(parent)? {
                ensure_action_deadline(self.admitted)?;
                let path = entry?.path();
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.is_dir() {
                    pending.push(path);
                } else {
                    check_file(&metadata, self.device)?;
                }
            }
        }
        Ok(())
    }

    fn identity(&self, directory: &Path) -> Result<MoveIntent> {
        let before = private_directory(directory)?;
        ensure!(
            before.dev() == self.device && before.ino() != 0,
            "PQ seat has an unexpected device or inode"
        );
        ensure!(
            private_directory(&directory.join("export"))?.dev() == self.device,
            "PQ export crosses a filesystem"
        );
        for name in ["pins.norito", "export/enrollment.norito"] {
            check_file(&fs::symlink_metadata(directory.join(name))?, self.device)?;
        }
        pq::verify_seat(self.seat, directory)?;
        let after = private_directory(directory)?;
        ensure!(
            (before.dev(), before.ino()) == (after.dev(), after.ino()),
            "PQ seat was replaced during inspection"
        );
        Ok(MoveIntent {
            schema: "iroha.taira.public-reset.pq-seat-move.v1".to_owned(),
            inventory_sha256: self.admitted.inventory_sha256.clone(),
            authorization_nonce: self.admitted.inventory.authorization_nonce.clone(),
            validator: self.seat.validator.clone(),
            device: before.dev(),
            inode: before.ino(),
        })
    }

    fn check_intent(&self, expected: &MoveIntent) -> Result<()> {
        require_root_directory(&self.rollback, true, "PQ move journal")?;
        verify_generated_marker(&self.rollback, self.admitted, "rollback")?;
        let (actual, _) =
            read_private_json::<MoveIntent>(&self.rollback.join(INTENT), "PQ seat move intent")?;
        ensure!(
            actual == *expected,
            "PQ seat differs from the sealed pre-move identity"
        );
        Ok(())
    }

    fn verify_destination(&self) -> Result<()> {
        require_path_absent(&self.source, "transferred PQ seat source")?;
        self.check_intent(&self.identity(&self.destination)?)?;
        require_path_absent(&self.source, "transferred PQ seat source")
    }

    // Source-only is legitimate exclusively before any boot authority exists.
    // This also protects a rollback recovering an interrupted six-folder layout.
    fn staged(&self, state: &Path) -> Result<MoveIntent> {
        require_path_absent(&self.destination, "unmoved PQ seat destination")?;
        let mut before_boot = false;
        first_boot::finish_interrupted_layout(state, self.admitted, || {
            before_boot = true;
            Ok(())
        })?;
        ensure!(
            before_boot,
            "PQ seat is missing after first-boot preparation"
        );
        self.check_offline_tree(&self.source)?;
        let identity = self.identity(&self.source)?;
        if present(&self.rollback.join(INTENT))? {
            self.check_intent(&identity)?;
        }
        Ok(identity)
    }
}

/// Read-only admission. An occupied predecessor can have its own old state.
pub(super) fn verify_staged(admitted: &HostAdmission) -> Result<()> {
    let state = Path::new(admitted.target.state_root());
    if let Some(transfer) = Transfer::for_state(admitted, state)? {
        transfer.check_offline_tree(&transfer.source)?;
        transfer.identity(&transfer.source)?;
        if admitted.target.is_vacant() {
            require_path_absent(&transfer.destination, "vacant PQ seat destination")?;
        }
    }
    Ok(())
}

/// Called only after the six generated directories and before token publication.
pub(super) fn install(state: &Path, admitted: &HostAdmission) -> Result<()> {
    let Some(transfer) = Transfer::for_state(admitted, state)? else {
        return Ok(());
    };
    private_directory(state)?;
    if !present(&transfer.destination)? {
        let identity = transfer.staged(state)?;
        require_root_directory(&transfer.rollback, true, "PQ move journal")?;
        verify_generated_marker(&transfer.rollback, admitted, "rollback")?;
        publish_root_private_noreplace(
            &transfer.rollback,
            INTENT,
            json::to_json(&identity)?.as_bytes(),
        )?;
        transfer.check_intent(&identity)?;
        ensure!(
            transfer.identity(&transfer.source)? == identity,
            "PQ seat changed before transfer"
        );
        rename_noreplace(&transfer.source, &transfer.destination)?;
    }
    transfer.verify_destination()?;
    transfer.check_offline_tree(&transfer.destination)?;
    // A prior dispatcher could have died after renameat2 but before either
    // parent was durable. Never arm the key until both barriers complete.
    sync_completed_rename(&transfer.source, &transfer.destination, sync_directory)?;
    transfer.verify_destination()
}

pub(super) fn verify_installed(admitted: &HostAdmission) -> Result<()> {
    let state = Path::new(admitted.target.state_root());
    if let Some(transfer) = Transfer::for_state(admitted, state)? {
        private_directory(state)?;
        transfer.verify_destination()?;
    }
    Ok(())
}

/// Exact state closure during forward reconciliation or rollback. This never
/// moves a seat, even when rollback fills in interrupted directory markers.
pub(super) fn contains_verified_seat(state: &Path, admitted: &HostAdmission) -> Result<bool> {
    let Some(transfer) = Transfer::for_state(admitted, state)? else {
        return Ok(false);
    };
    private_directory(state)?;
    if present(&transfer.destination)? {
        transfer.verify_destination()?;
        Ok(true)
    } else {
        transfer.staged(state)?;
        Ok(false)
    }
}

pub(super) fn verify_rolled_back(admitted: &HostAdmission, fresh: &Path) -> Result<()> {
    if admitted.inventory.pq_bootstrap.is_none() {
        return Ok(());
    }
    if !present(fresh)? {
        // A move intent can only be published once fresh state exists.
        // Rollback keeps that state, even if the seat was never moved.
        require_path_absent(&fresh.with_file_name(INTENT), "unaccounted PQ move intent")?;
        return verify_staged(admitted);
    }
    verify_populated_fresh_state_for_quarantine(fresh, admitted)?;
    if let Some(transfer) = Transfer::for_state(admitted, fresh)?
        && present(&transfer.destination)?
    {
        // Recovery may have gone directly to rollback after a crash in
        // renameat2, before the old attempt directory was synced.
        sync_completed_rename(&transfer.source, &transfer.destination, sync_directory)?;
        transfer.verify_destination()?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{simulated_guest::SimulatedGuest, tests::progress_admission};
    use super::*;

    fn pq_admission() -> HostAdmission {
        let mut admitted = progress_admission();
        admitted.inventory.pq_bootstrap = Some(pq::sample_plan(&admitted.inventory));
        admitted.inventory.beacon_bootstrap = None;
        admitted
    }

    fn directory(path: &Path) -> Result<()> {
        fs::create_dir_all(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
        fs::write(path, bytes)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    fn with_seat(
        check: impl FnOnce(&HostAdmission, &Path, &Path, &Path) -> Result<()>,
    ) -> Result<()> {
        let home = crate::taira_public_reset::private_custody_test_dir("pq-handoff-");
        let guest = SimulatedGuest::activate(home.path())?;
        let mut admitted = pq_admission();
        let HostTarget::Validator(validator) = &mut admitted.target else {
            return Err(eyre!("fixture requires a validator"));
        };
        let state = guest.path(&validator.state_root);
        let guard = guest.path(&validator.reset_guard);
        directory(&state)?;
        directory(&guard)?;
        validator.state_root = state.to_string_lossy().into_owned();
        validator.reset_guard = guard.to_string_lossy().into_owned();
        let seat = &admitted.inventory.pq_bootstrap.as_ref().unwrap().seats[0];
        let source = guest.path(&seat.source_path);
        for path in source.ancestors().take(4) {
            directory(path)?;
        }
        directory(&source.join("export"))?;
        write_private(&source.join("pins.norito"), b"test pins")?;
        write_private(
            &source.join("export/enrollment.norito"),
            seat.validator.as_bytes(),
        )?;
        let rollback = rollback_nonce_root(&admitted)?;
        verify_staged(&admitted)?;
        check(&admitted, &state, &source, &rollback)
    }

    #[test]
    fn pq_host_starts_then_performs_only_three_ordinary_writes() -> Result<()> {
        let mut admitted = pq_admission();
        let plan = host_forward_plan(&admitted);
        assert!(
            !plan
                .iter()
                .any(|key| key.action == HostAction::BeaconActivate.label())
        );
        let after_start = plan
            .iter()
            .rposition(|key| key.action == HostAction::Start.label())
            .unwrap()
            + 1;
        let mut progress = initial_host_progress(&admitted);
        progress.next_forward_ordinal = u16::try_from(after_start)?;
        let canary = build_recovery_intent(&admitted.inventory, ExecutionStep::Canary).unwrap();
        assert_eq!(
            canary
                .mutations
                .iter()
                .map(|child| child.kind.as_str())
                .collect::<Vec<_>>(),
            ["onboarding", "faucet", "write_canary"]
        );
        admitted.request.mutation_phase = "pre_edge".to_owned();
        for child in canary.mutations {
            admitted.request.mutation_kind = child.kind;
            admitted.request.mutation_idempotency_key = child.idempotency_key;
            validate_prepared_mutation_identity(&admitted)?;
            validate_prepared_mutation_progress(&admitted, &progress)?;
        }
        progress.next_forward_ordinal -= 1;
        assert!(validate_prepared_mutation_progress(&admitted, &progress).is_err());
        admitted.request.mutation_kind = "beacon_install".to_owned();
        assert!(validate_prepared_mutation_identity(&admitted).is_err());
        Ok(())
    }

    #[test]
    fn pq_move_recovers_before_token_and_rollback_quarantines_the_original_inode() -> Result<()> {
        with_seat(|admitted, state, source, rollback| {
            let before = private_directory(source)?;
            reconcile_fresh_state_layout(state, admitted)?;
            assert_eq!(
                fs::read_dir(state)?.count(),
                RESET_GENERATED_ENTRIES.len() + 1
            );
            install(state, admitted)?;
            require_path_absent(source, "transferred seat")?;
            require_path_absent(&state.join(first_boot::TOKEN), "early launch authority")?;
            let after = private_directory(&state.join(DIRECTORY))?;
            assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
            // A process interruption between the rename and first-boot publication.
            reconcile_fresh_state(state, admitted)?;
            verify_fresh_state(admitted)?;
            let quarantined = rollback.join("fresh-state.after");
            rename_noreplace(state, &quarantined)?;
            verify_rolled_back(admitted, &quarantined)?;
            require_path_absent(source, "reused seat")?;
            assert_eq!(
                private_directory(&quarantined.join(DIRECTORY))?.ino(),
                before.ino()
            );
            assert!(verify_installed(admitted).is_err());
            Ok(())
        })
    }

    #[test]
    fn pq_rollback_before_move_does_not_install_or_arm() -> Result<()> {
        with_seat(|admitted, state, source, rollback| {
            reconcile_fresh_state_layout(state, admitted)?;
            let quarantined = rollback.join("fresh-state.after");
            rename_noreplace(state, &quarantined)?;
            verify_rolled_back(admitted, &quarantined)?;
            assert!(source.is_dir());
            require_path_absent(&quarantined.join(DIRECTORY), "early seat")?;
            require_path_absent(&quarantined.join(first_boot::TOKEN), "early token")?;
            write_private(&quarantined.join(first_boot::TOKEN), b"")?;
            assert!(verify_rolled_back(admitted, &quarantined).is_err());
            Ok(())
        })
    }

    #[test]
    fn pq_refuses_absence_double_presence_links_hash_drift_and_tree_replacement() -> Result<()> {
        with_seat(|admitted, state, source, _rollback| {
            let destination = state.join(DIRECTORY);
            let aside = source.with_file_name("held");
            fs::rename(source, &aside)?;
            assert!(reconcile_fresh_state(state, admitted).is_err());
            symlink(&aside, source)?;
            assert!(verify_staged(admitted).is_err());
            fs::remove_file(source)?;
            fs::rename(&aside, source)?;
            let pins = source.join("pins.norito");
            fs::hard_link(&pins, &aside)?;
            assert!(verify_staged(admitted).is_err());
            fs::remove_file(&aside)?;
            fs::write(&pins, b"other pins")?;
            assert!(reconcile_fresh_state(state, admitted).is_err());
            fs::write(&pins, b"test pins")?;
            directory(&destination)?;
            assert!(reconcile_fresh_state(state, admitted).is_err());
            require_path_absent(&state.join(first_boot::TOKEN), "early launch authority")?;
            fs::remove_dir(&destination)?;
            reconcile_fresh_state(state, admitted)?;
            directory(source)?;
            assert!(verify_installed(admitted).is_err());
            fs::remove_dir(source)?;
            let enrollment = destination.join("export/enrollment.norito");
            fs::write(&enrollment, b"other enrollment")?;
            assert!(verify_installed(admitted).is_err());
            fs::write(&enrollment, admitted.target.slug().as_bytes())?;
            verify_installed(admitted)?;
            // Substituting a different directory with identical signed bytes
            // must not recover an earlier move.
            fs::rename(&destination, &aside)?;
            directory(&destination)?;
            fs::rename(aside.join("pins.norito"), destination.join("pins.norito"))?;
            fs::rename(aside.join("export"), destination.join("export"))?;
            assert!(verify_installed(admitted).is_err());
            assert!(install(state, admitted).is_err());
            Ok(())
        })
    }
}
