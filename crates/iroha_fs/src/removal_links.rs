//! Account for the names of immutable, multiply linked files in a locked removal tree.

use super::{FileIdentity, changed, denied};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
};

#[derive(Default)]
pub(super) struct RemovalLinks {
    groups: HashMap<FileIdentity, LinkGroup>,
    removing: bool,
}

struct LinkGroup {
    initial: u64,
    names: HashSet<(FileIdentity, OsString)>,
}

impl RemovalLinks {
    pub(super) fn removing(&self) -> bool {
        self.removing
    }

    pub(super) fn observe(
        &mut self,
        parent: FileIdentity,
        name: &OsStr,
        id: FileIdentity,
        count: u64,
    ) -> io::Result<()> {
        // Single-link files retain the ordinary native validation in both walks.
        if count == 1 && !self.groups.contains_key(&id) {
            return Ok(());
        }
        let entry = (parent, name.to_os_string());
        if self.removing {
            let group = self.groups.get_mut(&id).ok_or_else(changed)?;
            if group.names.len() as u64 != count || !group.names.remove(&entry) {
                return Err(changed());
            }
            if group.names.is_empty() {
                self.groups.remove(&id);
            }
        } else {
            let group = self.groups.entry(id).or_insert_with(|| LinkGroup {
                initial: count,
                names: HashSet::new(),
            });
            if group.initial != count || !group.names.insert(entry) {
                return Err(changed());
            }
        }
        Ok(())
    }

    pub(super) fn begin_removal(&mut self) -> io::Result<()> {
        if self
            .groups
            .values()
            .any(|g| g.names.len() as u64 != g.initial)
        {
            return Err(denied("file has links outside the removal tree"));
        }
        self.removing = true;
        Ok(())
    }

    pub(super) fn finish(self) -> io::Result<()> {
        if self.groups.is_empty() {
            Ok(())
        } else {
            Err(changed())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_count_duplicate_or_substituted_name_cannot_authorize_removal() {
        let id = FileIdentity {
            volume: 1,
            object: [1; 16],
        };
        let parent = FileIdentity {
            volume: 1,
            object: [2; 16],
        };
        let mut links = RemovalLinks::default();
        links.observe(parent, OsStr::new("old"), id, 2).unwrap();
        assert!(links.observe(parent, OsStr::new("old"), id, 2).is_err());
        links.observe(parent, OsStr::new("new"), id, 2).unwrap();
        links.begin_removal().unwrap();
        assert!(links.observe(parent, OsStr::new("other"), id, 2).is_err());
        assert!(links.observe(parent, OsStr::new("old"), id, 3).is_err());
        links.observe(parent, OsStr::new("old"), id, 2).unwrap();
        assert!(links.finish().is_err());
    }
}
