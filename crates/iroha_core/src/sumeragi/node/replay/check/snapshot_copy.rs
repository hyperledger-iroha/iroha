//! Account for the tiered writer's hard links before reading a shared original.

use std::{collections::BTreeMap, ffi::OsString, io, path::Path};

use iroha_fs::{FileSnapshot, OwnerDirectory};

use super::{ReplayCheckError, copy_extent, copy_failure};

/// Group by native volume and file ID, retaining the original directory handles.
/// The number of simultaneously open leaf files is bounded by one link set.
#[derive(Default)]
pub(super) struct SharedLeaves(BTreeMap<(u64, [u8; 16]), SharedLeaf>);

struct SharedLeaf {
    before: FileSnapshot,
    segment: OsString,
    name: OsString,
    // One name per generation, including generations moved to DA storage.
    aliases: BTreeMap<OsString, (OwnerDirectory, OwnerDirectory)>,
}

impl SharedLeaves {
    /// Defer only published, multiply linked snapshot leaves. All other files
    /// still go through the single-link journal reader.
    pub(super) fn defer(
        &mut self,
        root: &Path,
        path: &Path,
        input: &OwnerDirectory,
        output: &OwnerDirectory,
    ) -> io::Result<bool> {
        let mut parts = path.strip_prefix(root).map_err(io::Error::other)?.iter();
        let (Some(store), Some(generation), Some(segment), Some(name), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Ok(false);
        };
        if (store != "tiered_state" && store != "da_wsv_snapshots")
            || !crate::state::is_tiered_snapshot_leaf(generation, segment, name)
        {
            return Ok(false);
        }
        let before = input.open_snapshot_input(name)?.snapshot()?;
        let (_, id, _, custody, ..) = before.local_parts();
        if custody[1] == 1 {
            return Ok(false);
        }
        let leaf = self.0.entry(id).or_insert_with(|| SharedLeaf {
            before,
            segment: segment.into(),
            name: name.into(),
            aliases: BTreeMap::new(),
        });
        if leaf.before != before
            || leaf.segment != segment
            || leaf.name != name
            || leaf.aliases.contains_key(generation)
        {
            return Err(io::Error::other("inconsistent tiered snapshot alias"));
        }
        leaf.aliases
            .insert(generation.into(), (input.retain()?, output.retain()?));
        Ok(true)
    }

    pub(super) fn copy(
        self,
        copied: &mut u64,
        progress: &mut dyn FnMut(u64),
    ) -> Result<(), ReplayCheckError> {
        for leaf in self.0.into_values() {
            let (first, _) = leaf.aliases.values().next().expect("nonempty alias group");
            leaf.copy(copied, progress)
                .map_err(copy_failure(&first.path().join(&leaf.name)))?;
        }
        Ok(())
    }
}

impl SharedLeaf {
    fn copy(&self, copied: &mut u64, progress: &mut dyn FnMut(u64)) -> io::Result<()> {
        let (_, _, length, custody, ..) = self.before.local_parts();
        if self.aliases.len() as u64 != custody[1] {
            return Err(io::Error::other("unaccounted tiered snapshot hard link"));
        }
        // Pin every distinct name at once before reading any bytes. Each
        // destination is a fresh private file, never an alias of another copy.
        let mut readers = Vec::with_capacity(self.aliases.len());
        for (input, output) in self.aliases.values() {
            let reader = input.open_snapshot_input(&self.name)?;
            if reader.snapshot()? != self.before {
                return Err(io::Error::other("tiered snapshot changed before copy"));
            }
            readers.push((reader, output));
        }
        for (reader, output) in &mut readers {
            *copied += copy_extent(reader, length, output, &self.name)?;
            progress(*copied);
        }
        for (reader, _) in &readers {
            if reader.snapshot()? != self.before {
                return Err(io::Error::other("tiered snapshot changed during copy"));
            }
        }
        Ok(())
    }
}
