//! Offline readback of the two restored Taira stores. Keep historical decoding
//! in the adoption importer. This exporter never reconstructs a transaction,
//! reads a key, signs, or copies rows from the staged proof inventory.

use super::{Config, MatchedReplay, ReplayCheckStart, sorafs_authority_inspect};
use iroha_data_model::sumeragi_finality::MAX_FINALITY_BLOCK_BYTES;
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{ffi::OsString, path::Path};

pub(super) struct Destination {
    parent: PrivateDirectory,
    name: OsString,
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}

impl Destination {
    /// Pin the private output parent before opening the stopped store.
    pub(super) fn open(
        config: &Config,
        path: &Path,
        config_path: Option<&Path>,
    ) -> Result<Self, String> {
        let path = sorafs_authority_inspect::output_destination(config, path, config_path)?;
        let custody = std::env::current_dir().map_err(io)?.join("pq-finality");
        if path.starts_with(custody) {
            return Err("readback overlaps commissioned Taira history".into());
        }
        Ok(Self {
            parent: PrivateDirectory::open(path.parent().ok_or("missing output parent")?)
                .map_err(io)?,
            name: path.file_name().ok_or("missing output name")?.to_owned(),
        })
    }

    /// Called after the signed origin, compatibility and full cold replay agree.
    /// A later snapshot is useful for restart testing but is not the migration image.
    pub(super) fn export(self, matched: MatchedReplay<'_>) -> Result<(), String> {
        let kura = matched.state.kura();
        let through = kura
            .taira_encoding_boundary()
            .ok_or("missing Taira archive boundary")?
            .last_archived;
        require_migration_snapshot(through, &matched.report.start, matched.tip_height)?;
        let index = matched.state.taira_replay_membership()?;
        self.publish(through, index, |height, write| {
            kura.visit_taira_original(height, write)
        })
    }

    fn publish(
        self,
        through: u64,
        index: Vec<([u8; 32], u64)>,
        mut read: impl FnMut(u64, &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String>,
    ) -> Result<(), String> {
        // One membership file and an incomplete marker accompany the journal.
        let count = usize::try_from(through)
            .ok()
            .and_then(|n| n.checked_add(2))
            .ok_or("invalid archive length")?;
        let bytes = norito::encode_canonical(&index).map_err(|e| e.to_string())?;
        // This invocation alone writes its fresh stage. Leave the marker in
        // place until the final name has been acquired without replacement.
        let name = format!("partial-taira-{:032x}", rand::random::<u128>());
        let stage = self.parent.create_child(&name).map_err(io)?;
        let attempted = (|| {
            stage
                .write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
                .map_err(io)?;
            write_checked(&stage, "membership.norito", &bytes)?;
            for height in 1..=through {
                read(height, &mut |wire| {
                    if wire.is_empty() || wire.len() > MAX_FINALITY_BLOCK_BYTES {
                        return Err(format!("invalid Kura wire length at {height}"));
                    }
                    write_checked(&stage, &format!("{height}.wire"), wire)
                })?;
            }
            if stage.entries(count).map_err(io)?.len() != count {
                return Err("incomplete restored Taira inventory".into());
            }
            stage.sync().map_err(io)?;
            let published = stage
                .rename_to_sibling(&self.name, PublishMode::CreateNew)
                .map_err(io)?;
            if !published.remove_private("INCOMPLETE").map_err(io)? {
                return Err("missing Taira export marker".into());
            }
            published.sync().map_err(io)?;
            published.revalidate().map_err(io)
        })();
        attempted.map_err(|error| {
            format!(
                "{error}. Reconcile private stage {} and destination {} before retrying",
                self.parent.path().join(name).display(),
                self.parent.path().join(self.name).display(),
            )
        })
    }
}

fn require_migration_snapshot(
    through: u64,
    start: &ReplayCheckStart,
    tip: u64,
) -> Result<(), String> {
    if !matches!(start, ReplayCheckStart::Snapshot(height)
        if through.checked_add(1) == Some(*height) && *height < tip)
    {
        return Err(
            "Taira readback requires the first restored snapshot and a certified successor".into(),
        );
    }
    Ok(())
}

fn write_checked(directory: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<(), String> {
    directory
        .write_atomic(name, bytes, PublishMode::CreateNew)
        .map_err(io)?;
    if directory.read(name, bytes.len()).map_err(io)?.as_slice() != bytes {
        return Err(format!(
            "restored Taira export changed during readback: {name}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_requires_first_current_snapshot_and_its_successor() {
        assert!(require_migration_snapshot(5528, &ReplayCheckStart::Genesis, 5530).is_err());
        let first = ReplayCheckStart::Snapshot(5529);
        require_migration_snapshot(5528, &first, 5530).unwrap();
        assert!(require_migration_snapshot(5528, &first, 5529).is_err());
        assert!(require_migration_snapshot(5527, &first, 5530).is_err());
        assert!(require_migration_snapshot(5529, &first, 5530).is_err());
        assert!(require_migration_snapshot(u64::MAX, &first, 5530).is_err());
    }

    #[test]
    fn export_refuses_uncommissioned_network_before_opening_output() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let config = super::super::tests::store_config(&root);
        let output = root.join("readback");
        let build = iroha_core::release_identity::CompiledBuildMetadata::from_compiled_parts(
            "test", None, None, None, None, None,
        );
        let err =
            super::super::run_check_replay(&config, false, build, Some(&output), None).unwrap_err();
        assert!(format!("{err:?}").contains("original Taira network"));
        assert!(!output.exists());
    }

    #[test]
    fn readback_preserves_original_bytes_and_never_replaces_a_directory() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let config = super::super::tests::store_config(&root);
        let parent = PrivateDirectory::open_or_create(root.join("private")).unwrap();
        let path = parent.path().join("readback");
        let destination = Destination::open(&config, &path, None).unwrap();
        let racing = Destination::open(&config, &path, None).unwrap();
        let rows = vec![([1; 32], 1), ([3; 32], 2)];
        destination
            .publish(2, rows.clone(), |h, write| write(&h.to_be_bytes()))
            .unwrap();
        assert!(Destination::open(&config, &path, None).is_err());
        assert!(
            racing
                .publish(1, rows.clone(), |_, write| write(b"other"))
                .is_err()
        );
        // The losing publication cannot be mistaken for a completed export.
        let entries = parent.entries(2).unwrap();
        let stage = entries.iter().find(|name| *name != "readback").unwrap();
        assert!(
            parent
                .open_child(stage)
                .unwrap()
                .read("INCOMPLETE", 1)
                .is_ok()
        );
        let output = parent.open_child("readback").unwrap();
        assert_eq!(output.entries(3).unwrap().len(), 3);
        assert_eq!(
            output.read("membership.norito", 4096).unwrap().as_slice(),
            norito::encode_canonical(&rows).unwrap()
        );
        for height in 1..=2u64 {
            assert_eq!(
                output.read(format!("{height}.wire"), 8).unwrap().as_slice(),
                &height.to_be_bytes()
            );
        }
    }

    #[test]
    fn missing_or_failed_journal_reads_never_publish_a_partial_readback() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let config = super::super::tests::store_config(&root);
        let parent = PrivateDirectory::open_or_create(root.join("private")).unwrap();
        let path = parent.path().join("readback");
        let rows = vec![([1; 32], 1)];
        for mode in 0..3 {
            let result = Destination::open(&config, &path, None).unwrap().publish(
                2,
                rows.clone(),
                |h, write| {
                    if h == 1 {
                        return write(b"first");
                    }
                    match mode {
                        0 => Ok(()),
                        1 => write(&[]),
                        _ => Err("read error".into()),
                    }
                },
            );
            let message = result.unwrap_err();
            let entries = parent.entries(3).unwrap();
            assert!(entries.iter().any(|name| {
                message.contains(parent.path().join(name).display().to_string().as_str())
            }));
            assert!(!path.exists());
        }
    }
}
