//! Reconcile an authenticated validator's stopped Inrou owner before publishing stop evidence.

use super::*;
#[cfg(any(target_os = "linux", all(test, unix)))]
use iroha_inrou_owner::{OwnerSlot, OwnerSlotLock, apply_stopped_owner, preflight_stopped_owner};

pub(in crate::taira_public_reset) fn validate_config_slot(
    slug: &str,
    inrou: &iroha_config::parameters::actual::SoracloudRuntimeInrou,
) -> Result<()> {
    let slot = owner_slot(slug)?;
    let identity = iroha_config::parameters::defaults::soracloud_runtime::INROU_PORTABLE_VM_ID_BASE
        + u32::try_from(slot)?;
    if !inrou.enabled
        || inrou.portable_vm_uid.map(std::num::NonZeroU32::get) != Some(identity)
        || inrou.portable_vm_gid.map(std::num::NonZeroU32::get) != Some(identity)
    {
        return Err(eyre!(
            "validator Inrou identity differs from its canonical owner slot"
        ));
    }
    Ok(())
}

fn owner_slot(slug: &str) -> Result<usize> {
    super::super::VALIDATOR_SLUGS
        .iter()
        .position(|expected| *expected == slug)
        .ok_or_else(|| eyre!("stopped Inrou cleanup requires an exact validator owner"))
}

#[cfg(any(target_os = "linux", all(test, unix)))]
pub(super) fn reconcile(admitted: &HostAdmission, cleanup: bool) -> Result<()> {
    let HostTarget::Validator(validator) = &admitted.target else {
        return Ok(());
    };
    let slot = OwnerSlot::new(owner_slot(&validator.slug)?)?;
    let vacant = || require_stopped_owner_absence(admitted);
    let deadline = admitted.action_deadline;
    // The candidate scope cannot erase ownership left by the admitted old runtime.
    // A core-only candidate never starts Inrou, so a vacant/disabled prior runtime
    // needs no guest tooling. Still prove absence of the reserved worker identity
    // and owner paths before accepting this boundary.
    if !admitted.inventory.qualification_scope.includes_inrou()
        && !prior_inrou_enabled(validator)?
        && !retained_owner_lock(slot)?
    {
        vacant()?;
        // The remaining census reads this machine's own worker processes and cgroups.
        #[cfg(all(test, unix))]
        if simulated_guest::is_active() {
            return Ok(());
        }
        slot.require_no_process(deadline)?;
        iroha_inrou_owner::require_workers_absent(slot, deadline)?;
        return vacant();
    }
    let lock = OwnerSlotLock::acquire(slot, cleanup)?;
    let plan = preflight_stopped_owner(lock, cleanup, deadline, &vacant)?;
    apply_stopped_owner(&plan, &vacant)
}

#[cfg(any(target_os = "linux", all(test, unix)))]
fn retained_owner_lock(slot: OwnerSlot) -> Result<bool> {
    match fs::symlink_metadata(slot.lock_path()) {
        Ok(_) => Ok(true), // Full custody validation happens before any cleanup.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(target_os = "linux", all(test, unix)))]
fn prior_inrou_enabled(validator: &ValidatorV1) -> Result<bool> {
    use iroha_config::base::toml::MAX_TOML_SOURCE_BYTES;
    if validator.is_vacant() {
        return Ok(false);
    }
    let entry = validator.admitted_release()?.artifact("config")?;
    let path = Path::new(&entry.path);
    require_root_no_symlink_ancestors(path, "stopped prior validator config")?;
    let (file, snapshot) = open_pinned_regular(path, "stopped prior validator config")?;
    if snapshot.uid != 0
        || snapshot.mode & 0o7777 != u32::from(entry.mode)
        || snapshot.len != entry.size
    {
        return Err(eyre!("stopped prior validator config custody drifted"));
    }
    let bytes = zeroize::Zeroizing::new(read_pinned_bytes(
        path,
        "stopped prior validator config",
        file,
        &snapshot,
        MAX_TOML_SOURCE_BYTES,
    )?);
    if sha256_hex(&bytes) != entry.sha256 {
        return Err(eyre!(
            "stopped prior validator config differs from the admitted bytes"
        ));
    }
    prior_inrou_owner_from_config(&validator.slug, path, &bytes)
}

/// Read only the admitted owner's typed settings. Full Root parsing would reopen
/// unrelated credential and identity files, including paths moved during recovery.
/// The caller has already authenticated the complete config bytes and custody.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn prior_inrou_owner_from_config(slug: &str, path: &Path, bytes: &[u8]) -> Result<bool> {
    use iroha_config::{
        base::{read::ConfigReader, toml::TomlSource},
        parameters::{actual, user},
    };
    let text =
        std::str::from_utf8(bytes).map_err(|_| eyre!("prior validator config is not UTF-8"))?;
    let table: toml::Table =
        toml::from_str(text).map_err(|_| eyre!("prior validator config is not TOML"))?;
    let mut source = TomlSource::new_sensitive(
        path.to_path_buf(),
        table,
        crate::soracloud::zeroize_taira_toml_table,
    );
    let root = source.table_mut();
    if root.contains_key("extends") {
        return Err(eyre!(
            "prior validator owner requires a self-contained config"
        ));
    }
    let inrou = match root.get("soracloud_runtime") {
        None => toml::Table::new(),
        Some(runtime) => {
            let runtime = runtime
                .as_table()
                .ok_or_else(|| eyre!("prior soracloud_runtime is not a table"))?;
            match runtime.get("inrou") {
                None => toml::Table::new(),
                Some(inrou) => inrou
                    .as_table()
                    .ok_or_else(|| eyre!("prior Inrou config is not a table"))?
                    .clone(),
            }
        }
    };
    let parsed = ConfigReader::new()
        .without_env()
        .with_toml_source(TomlSource::new_sensitive(
            path.to_path_buf(),
            inrou,
            crate::soracloud::zeroize_taira_toml_table,
        ))
        .read_and_complete::<user::SoracloudRuntimeInrou>()
        .map_err(|_| eyre!("prior Inrou owner failed typed admission"))?;
    // Only these fields decide stopped-owner authority; no guest resource or
    // unrelated daemon credential is used by this projection.
    prior_inrou_config_enabled(
        slug,
        &actual::SoracloudRuntimeInrou {
            enabled: parsed.enabled,
            portable_vm_uid: parsed.portable_vm_uid,
            portable_vm_gid: parsed.portable_vm_gid,
            ..Default::default()
        },
    )
}

#[cfg(any(target_os = "linux", all(test, unix)))]
fn prior_inrou_config_enabled(
    slug: &str,
    inrou: &iroha_config::parameters::actual::SoracloudRuntimeInrou,
) -> Result<bool> {
    if inrou.enabled {
        validate_config_slot(slug, inrou)?;
    }
    Ok(inrou.enabled)
}

#[cfg(not(any(target_os = "linux", all(test, unix))))]
pub(super) fn reconcile(admitted: &HostAdmission, _cleanup: bool) -> Result<()> {
    if matches!(admitted.target, HostTarget::Edge(_)) {
        Ok(())
    } else {
        Err(eyre!("stopped Inrou owner cleanup requires Linux"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn stopped_owner_cleanup_authority_requires_exact_config_slot() -> Result<()> {
        use iroha_config::parameters::actual::SoracloudRuntimeInrou;
        use std::num::NonZeroU32;
        for (slot, slug) in super::super::super::VALIDATOR_SLUGS.iter().enumerate() {
            let identity = NonZeroU32::new(70000 + u32::try_from(slot)?);
            let mut config = SoracloudRuntimeInrou {
                enabled: true,
                portable_vm_uid: identity,
                portable_vm_gid: identity,
                ..Default::default()
            };
            validate_config_slot(slug, &config)?;
            assert!(prior_inrou_config_enabled(slug, &config)?);
            config.portable_vm_gid = NonZeroU32::new(70000 + (u32::try_from(slot)? + 1) % 4);
            assert!(validate_config_slot(slug, &config).is_err());
            assert!(prior_inrou_config_enabled(slug, &config).is_err());
            config.portable_vm_gid = identity;
            config.enabled = false;
            assert!(validate_config_slot(slug, &config).is_err());
            assert!(!prior_inrou_config_enabled(slug, &config)?);
        }
        assert!(owner_slot("taira-validator-0").is_err());
        Ok(())
    }

    #[test]
    fn stopped_owner_projection_ignores_unrelated_credentials_and_keeps_typed_defaults()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let absent = directory.path().join("not-provisioned.key");
        assert!(!absent.exists());
        let source = format!(
            "private_key_file = {0:?}\nsoranet_transport_private_key_file = {0:?}\n\
             [genesis]\nexpected_hash_file = {0:?}\n\
             [torii.account_onboarding]\nprivate_key_file = {0:?}\n\
             [torii.faucet]\nprivate_key_file = {0:?}\n",
            absent.to_string_lossy()
        );
        let path = directory.path().join("admitted.toml");
        assert!(!std::hint::black_box(
            iroha_config::parameters::defaults::soracloud_runtime::INROU_ENABLED
        ));
        assert!(!prior_inrou_owner_from_config(
            "taira-validator-1",
            &path,
            source.as_bytes()
        )?);
        let enabled = format!(
            "{source}\n[soracloud_runtime.inrou]\nenabled = true\nportable_vm_uid = 70000\nportable_vm_gid = 70000\n"
        );
        assert!(prior_inrou_owner_from_config(
            "taira-validator-1",
            &path,
            enabled.as_bytes()
        )?);
        assert!(
            prior_inrou_owner_from_config("taira-validator-2", &path, enabled.as_bytes()).is_err()
        );
        for malformed in [
            "[soracloud_runtime.inrou]\nenabled = \"false\"\n",
            "[soracloud_runtime.inrou]\nportable_vm_uid = 0\n",
            "[soracloud_runtime.inrou]\nenabled = true\n",
            "[soracloud_runtime]\ninrou = false\n",
            "soracloud_runtime = false\n",
            "extends = \"untrusted.toml\"\n",
        ] {
            assert!(
                prior_inrou_owner_from_config("taira-validator-1", &path, malformed.as_bytes())
                    .is_err()
            );
        }
        assert!(!absent.exists());
        Ok(())
    }
}
