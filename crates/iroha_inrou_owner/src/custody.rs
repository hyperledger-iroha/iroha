//! Root path custody shared by the lock, cgroup and firewall-program checks.

use std::{
    fs::{self, File},
    io::Read as _,
    os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
    path::{Component, Path, PathBuf},
};

use eyre::{Result, WrapErr as _, bail, eyre};

/// Largest kernel control or procfs file this crate reads.
const MAX_KERNEL_TEXT_BYTES: u64 = 64 * 1024;

/// Require every ancestor of `path` to be a direct root-owned directory others cannot write.
pub fn require_root_ancestors(path: &Path, label: &str) -> Result<()> {
    if !path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::CurDir | Component::Prefix(_)
            )
        })
    {
        bail!("{label} must be an absolute normalized path");
    }
    let parent = path
        .parent()
        .ok_or_else(|| eyre!("{label} has no parent"))?;
    for ancestor in parent.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)
            .wrap_err_with(|| format!("inspect {label} ancestor {}", ancestor.display()))?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != 0
            || metadata.mode() & 0o022 != 0
        {
            bail!(
                "{label} ancestor {} must be a direct root-owned directory without group or other write access",
                ancestor.display()
            );
        }
    }
    Ok(())
}

/// Require `path` and all of its ancestors to be direct root-owned directories.
pub fn require_root_directory(path: &Path, label: &str) -> Result<()> {
    require_root_ancestors(path, label)?;
    let metadata = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("inspect {label} {}", path.display()))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
    {
        bail!(
            "{label} {} must be a direct root-owned directory without group or other write access",
            path.display()
        );
    }
    Ok(())
}

/// Open one directory without following a link in its final component.
pub fn open_directory(path: &Path) -> std::io::Result<File> {
    Ok(File::from(rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?))
}

/// Require `path` to still name the directory that `opened` retains.
pub fn revalidate_directory(path: &Path, opened: &File) -> Result<()> {
    let named = fs::symlink_metadata(path)?;
    let opened = opened.metadata()?;
    if !named.is_dir()
        || named.file_type().is_symlink()
        || (named.dev(), named.ino()) != (opened.dev(), opened.ino())
    {
        bail!("Inrou owner directory {} changed identity", path.display());
    }
    Ok(())
}

/// Read one bounded regular kernel file relative to a retained directory.
pub fn read_text_at(parent: &File, name: &str) -> std::io::Result<String> {
    let file = File::from(rustix::fs::openat(
        parent,
        name,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(format!(
            "Inrou owner evidence `{name}` is not a regular kernel file"
        )));
    }
    let mut text = String::new();
    file.take(MAX_KERNEL_TEXT_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_KERNEL_TEXT_BYTES {
        return Err(std::io::Error::other(format!(
            "Inrou owner evidence `{name}` exceeds its {MAX_KERNEL_TEXT_BYTES}-byte bound"
        )));
    }
    Ok(text)
}

/// Admission-relevant metadata of one path component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryMetadata {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl EntryMetadata {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::symlink_metadata(path).ok()?;
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            mode: metadata.mode(),
            uid: metadata.uid(),
            gid: metadata.gid(),
            links: metadata.nlink(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }

    const fn trusted_directory(self) -> bool {
        self.mode & 0o170_000 == 0o040_000
            && self.uid == 0
            && self.gid == 0
            && self.mode & 0o022 == 0
    }

    const fn trusted_executable(self) -> bool {
        self.mode & 0o170_000 == 0o100_000
            && self.uid == 0
            && self.gid == 0
            && self.links == 1
            && self.mode & 0o111 != 0
            && self.mode & 0o7022 == 0
    }
}

/// Admit an executable whose complete lookup, links included, stays in root custody.
///
/// The returned path keeps the admitted name. The xtables multi-call binary selects its behaviour
/// from `argv[0]`, so executing the canonical link target would run a different program.
pub fn admit_root_executable(candidate: &Path) -> Option<PathBuf> {
    admit_root_executable_with(candidate, EntryMetadata::read, |path| {
        fs::read_link(path).ok()
    })
}

fn admit_root_executable_with(
    candidate: &Path,
    mut metadata: impl FnMut(&Path) -> Option<EntryMetadata>,
    mut read_link: impl FnMut(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let safe_text = |value: &str| {
        !value.is_empty()
            && !value.contains("//")
            && !value.contains('\\')
            && !value.ends_with('/')
            && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    };
    let text = std::str::from_utf8(candidate.as_os_str().as_bytes()).ok()?;
    if !text.starts_with('/')
        || !safe_text(text)
        || text.split('/').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    let mut pending: std::collections::VecDeque<String> =
        text.split('/').skip(1).map(str::to_owned).collect();
    let mut current = PathBuf::from("/");
    let root = metadata(&current)?;
    if !root.trusted_directory() {
        return None;
    }
    let mut observed = vec![(current.clone(), root, None)];
    let mut links = 0_u8;
    while let Some(part) = pending.pop_front() {
        if part == "." {
            continue;
        }
        if part == ".." {
            current.pop();
            continue;
        }
        let component = current.join(part);
        let entry = metadata(&component)?;
        let target = if entry.mode & 0o170_000 == 0o120_000 {
            links = links.checked_add(1)?;
            if links > 40 || entry.uid != 0 || entry.gid != 0 || entry.links != 1 {
                return None;
            }
            let link = read_link(&component)?;
            let link_text = link.to_str()?;
            if !safe_text(link_text) {
                return None;
            }
            if link_text.starts_with('/') {
                current = PathBuf::from("/");
            }
            for part in link_text
                .strip_prefix('/')
                .unwrap_or(link_text)
                .split('/')
                .rev()
            {
                pending.push_front(part.to_owned());
            }
            Some(link)
        } else {
            if !pending.is_empty() && !entry.trusted_directory() {
                return None;
            }
            current.clone_from(&component);
            None
        };
        observed.push((component, entry, target));
    }
    if !metadata(&current)?.trusted_executable() {
        return None;
    }
    for (path, before, target) in observed {
        if metadata(&path)? != before || (target.is_some() && read_link(&path) != target) {
            return None;
        }
    }
    Some(candidate.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, ffi::OsStr};

    use super::*;

    #[test]
    fn root_directory_custody_is_exact() {
        require_root_directory(Path::new("/usr"), "system directory").unwrap();
        for unsafe_path in ["usr", "/usr/../usr", "/usr/missing"] {
            assert!(require_root_directory(Path::new(unsafe_path), "unsafe").is_err());
        }
        let owned = tempfile::tempdir().unwrap();
        assert!(require_root_directory(owned.path(), "user directory").is_err());
        assert!(require_root_ancestors(&owned.path().join("file"), "user file").is_err());
    }

    fn alternatives_fixture() -> (BTreeMap<PathBuf, EntryMetadata>, BTreeMap<PathBuf, PathBuf>) {
        let directory = EntryMetadata {
            device: 1,
            inode: 1,
            mode: 0o040_755,
            uid: 0,
            gid: 0,
            links: 1,
            size: 0,
            modified: (1, 0),
            changed: (1, 0),
        };
        let mut metadata = BTreeMap::new();
        for (index, path) in ["/", "/usr", "/usr/sbin", "/etc", "/etc/alternatives"]
            .into_iter()
            .enumerate()
        {
            metadata.insert(
                PathBuf::from(path),
                EntryMetadata {
                    inode: index as u64 + 1,
                    ..directory
                },
            );
        }
        let links = BTreeMap::from([
            (PathBuf::from("/sbin"), PathBuf::from("usr/sbin")),
            (
                PathBuf::from("/usr/sbin/iptables"),
                PathBuf::from("/etc/alternatives/iptables"),
            ),
            (
                PathBuf::from("/etc/alternatives/iptables"),
                PathBuf::from("../../usr/sbin/iptables-nft"),
            ),
            (
                PathBuf::from("/usr/sbin/iptables-nft"),
                PathBuf::from("xtables-nft-multi"),
            ),
        ]);
        for (index, path) in links.keys().enumerate() {
            metadata.insert(
                path.clone(),
                EntryMetadata {
                    inode: index as u64 + 10,
                    mode: 0o120_777,
                    ..directory
                },
            );
        }
        metadata.insert(
            PathBuf::from("/usr/sbin/xtables-nft-multi"),
            EntryMetadata {
                inode: 20,
                mode: 0o100_755,
                ..directory
            },
        );
        (metadata, links)
    }

    #[test]
    fn executable_admission_accepts_merged_usr_alternatives_and_preserves_dispatch_name() {
        let (metadata, links) = alternatives_fixture();
        for name in ["/usr/sbin/iptables", "/sbin/iptables"] {
            let path = Path::new(name);
            let admitted = admit_root_executable_with(
                path,
                |path| metadata.get(path).copied(),
                |path| links.get(path).cloned(),
            )
            .expect("root-custodied merged-/usr and alternatives entries must be admitted");
            assert_eq!(admitted, path);
            assert_eq!(
                admitted.file_name(),
                Some(OsStr::new("iptables")),
                "xtables must receive the original iptables entry name for argv[0] dispatch"
            );
            assert_ne!(admitted, Path::new("/usr/sbin/xtables-nft-multi"));
        }
    }

    #[test]
    fn executable_admission_rejects_untrusted_alias_chain_and_target() {
        let (metadata, links) = alternatives_fixture();
        let alternatives = Path::new("/etc/alternatives");
        let alias = Path::new("/etc/alternatives/iptables");
        let resolved = Path::new("/usr/sbin/xtables-nft-multi");
        let mut cases = Vec::new();
        for path in [alternatives, alias, resolved] {
            for field in ["uid", "gid"] {
                let mut invalid = metadata[path];
                if field == "uid" {
                    invalid.uid = 70_000;
                } else {
                    invalid.gid = 70_000;
                }
                cases.push((path, invalid));
            }
        }
        for mode in [0o040_777, 0o100_755] {
            cases.push((
                alternatives,
                EntryMetadata {
                    mode,
                    ..metadata[alternatives]
                },
            ));
        }
        for mode in [0o104_755, 0o102_755, 0o100_777, 0o100_644, 0o040_755] {
            cases.push((
                resolved,
                EntryMetadata {
                    mode,
                    ..metadata[resolved]
                },
            ));
        }
        for path in [alias, resolved] {
            cases.push((
                path,
                EntryMetadata {
                    links: 2,
                    ..metadata[path]
                },
            ));
        }
        for (path, invalid) in cases {
            let mut entries = metadata.clone();
            entries.insert(path.to_path_buf(), invalid);
            assert!(
                admit_root_executable_with(
                    Path::new("/usr/sbin/iptables"),
                    |path| entries.get(path).copied(),
                    |path| links.get(path).cloned(),
                )
                .is_none(),
                "must reject unchecked intermediate/target custody at {}: {invalid:?}",
                path.display()
            );
        }
    }

    #[test]
    fn executable_admission_rejects_changed_or_cyclic_aliases() {
        let (metadata, links) = alternatives_fixture();
        let alias = Path::new("/etc/alternatives/iptables");
        let candidate = Path::new("/usr/sbin/iptables");
        for target in [
            "/usr/sbin/iptables",
            "/missing",
            "xtables//multi",
            "xtables/",
            "/usr/sbin/xtables-nft-multi/.",
        ] {
            let mut targets = links.clone();
            targets.insert(alias.to_path_buf(), PathBuf::from(target));
            assert!(
                admit_root_executable_with(
                    candidate,
                    |path| metadata.get(path).copied(),
                    |path| targets.get(path).cloned(),
                )
                .is_none(),
                "must reject malformed, cyclic or unresolved target {target}"
            );
        }
        let mut reads = 0;
        assert!(
            admit_root_executable_with(
                candidate,
                |path| metadata.get(path).copied(),
                |path| {
                    if path == alias {
                        reads += 1;
                        if reads > 1 {
                            return Some(PathBuf::from("/usr/sbin/other"));
                        }
                    }
                    links.get(path).cloned()
                },
            )
            .is_none(),
            "a changed intermediate alias must fail admission"
        );
        let mut inspections = 0;
        assert!(
            admit_root_executable_with(
                candidate,
                |path| {
                    let mut entry = metadata.get(path).copied()?;
                    if path == alias {
                        inspections += 1;
                        if inspections > 1 {
                            entry.inode += 1;
                        }
                    }
                    Some(entry)
                },
                |path| links.get(path).cloned(),
            )
            .is_none(),
            "a replaced intermediate inode must fail admission"
        );
    }
}
