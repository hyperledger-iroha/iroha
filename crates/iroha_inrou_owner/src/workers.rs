//! Census, termination and release of one slot's worker cgroups.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, bail, eyre};

use crate::{OwnerSlot, custody, require_time};

/// Dedicated hierarchy whose direct children are the only Inrou worker groups.
const WORKER_ROOT: &str = "/sys/fs/cgroup/iroha-inrou-v1";
/// `f_type` of the kernel's cgroup-v2 filesystem.
const CGROUP2_SUPER_MAGIC: i128 = 0x6367_7270;
const MAX_ROOT_ENTRIES: usize = 1_024;
const EMPTY_POLL: Duration = Duration::from_millis(10);

/// Kernel operations and custody rules, replaced only by this crate's tests.
pub trait WorkerTree {
    fn root(&self) -> &Path;
    fn require_custody(&self, path: &Path) -> Result<()>;
    fn remove(&self, parent: &File, name: &OsStr) -> Result<()>;
}

/// The host's real cgroup-v2 hierarchy.
pub struct KernelWorkerTree;

impl WorkerTree for KernelWorkerTree {
    fn root(&self) -> &Path {
        Path::new(WORKER_ROOT)
    }

    fn require_custody(&self, path: &Path) -> Result<()> {
        custody::require_root_directory(path, "Inrou worker cgroup")?;
        // `f_type` is signed on Linux and unsigned on other Unix hosts; widen losslessly.
        if i128::from(rustix::fs::statfs(path)?.f_type) != CGROUP2_SUPER_MAGIC {
            bail!(
                "Inrou worker hierarchy {} is not the kernel cgroup-v2 filesystem",
                path.display()
            );
        }
        Ok(())
    }

    fn remove(&self, parent: &File, name: &OsStr) -> Result<()> {
        rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)?;
        Ok(())
    }
}

/// One slot's worker groups, pinned by descriptor since their admission.
pub struct WorkerCensus {
    slot: OwnerSlot,
    /// Absent when the hierarchy has not been created since boot.
    parent: Option<File>,
    workers: Vec<(OsString, File)>,
}

impl WorkerCensus {
    pub fn len(&self) -> usize {
        self.workers.len()
    }
}

/// Require that `slot` retains no worker cgroup, not even an empty one.
///
/// Other slots may have live workers. Their names and custody are checked, never altered.
///
/// # Errors
///
/// Fails when a worker remains or when the hierarchy has unsafe or ambiguous contents.
pub fn require_workers_absent(slot: OwnerSlot, deadline: Instant) -> Result<()> {
    require_absent_in(&KernelWorkerTree, slot, deadline)
}

pub fn require_absent_in(tree: &impl WorkerTree, slot: OwnerSlot, deadline: Instant) -> Result<()> {
    if let Some((name, _)) = census(tree, slot, deadline)?.workers.first() {
        bail!(
            "Inrou owner slot {} retains worker cgroup {}",
            slot.index(),
            tree.root().join(name).display()
        );
    }
    Ok(())
}

/// Pin every worker group of `slot` and validate the complete hierarchy around them.
pub fn census(tree: &impl WorkerTree, slot: OwnerSlot, deadline: Instant) -> Result<WorkerCensus> {
    let root = tree.root();
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = root.parent() {
                tree.require_custody(parent)?;
            }
            return Ok(WorkerCensus {
                slot,
                parent: None,
                workers: Vec::new(),
            });
        }
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    tree.require_custody(root)?;
    let parent = custody::open_directory(root)?;
    custody::revalidate_directory(root, &parent)?;
    if !custody::read_text_at(&parent, "cgroup.procs")?
        .trim()
        .is_empty()
    {
        bail!("Inrou worker hierarchy contains a process outside every worker cgroup");
    }
    let mut workers = Vec::new();
    for (index, entry) in fs::read_dir(root)?.enumerate() {
        require_time(deadline)?;
        if index >= MAX_ROOT_ENTRIES {
            bail!("Inrou worker hierarchy exceeds its {MAX_ROOT_ENTRIES}-entry scan bound");
        }
        let entry = entry?;
        let kind = match entry.file_type() {
            // Another slot's supervisor removed its worker since the directory was read.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            kind => kind?,
        };
        if kind.is_symlink() || (!kind.is_dir() && !kind.is_file()) {
            bail!(
                "Inrou worker hierarchy contains unsafe entry {}",
                entry.path().display()
            );
        }
        if !kind.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let owner = name
            .to_str()
            .ok_or_else(|| eyre!("Inrou worker hierarchy contains a non-UTF-8 name"))
            .and_then(OwnerSlot::from_worker_name)?;
        if owner != slot {
            continue; // Its own supervisor checks it, and may remove it at any time.
        }
        tree.require_custody(&entry.path())?;
        let worker = custody::open_directory(&entry.path())?;
        custody::revalidate_directory(&entry.path(), &worker)?;
        // Nothing is removed recursively. A nested group is another owner's work.
        for child in fs::read_dir(entry.path())? {
            let child = child?;
            if !child.file_type()?.is_file() {
                bail!(
                    "Inrou worker cgroup contains nested or unsafe entry {}",
                    child.path().display()
                );
            }
        }
        workers.push((name, worker));
    }
    custody::revalidate_directory(root, &parent)?;
    Ok(WorkerCensus {
        slot,
        parent: Some(parent),
        workers,
    })
}

/// Require every pinned worker to be empty without changing it.
pub fn require_empty(census: &WorkerCensus) -> Result<()> {
    for (name, worker) in &census.workers {
        if !is_empty(worker)? {
            bail!(
                "Inrou worker cgroup {} is still populated",
                name.to_string_lossy()
            );
        }
    }
    Ok(())
}

/// Kill every process in the pinned workers and wait until the kernel reports them empty.
///
/// The caller must hold the slot lock, which proves that these workers have no live supervisor.
pub fn terminate(census: &WorkerCensus, deadline: Instant) -> Result<()> {
    for (name, worker) in &census.workers {
        let label = || {
            format!(
                "terminate orphaned Inrou worker cgroup {}",
                name.to_string_lossy()
            )
        };
        File::from(
            rustix::fs::openat(
                worker,
                "cgroup.kill",
                rustix::fs::OFlags::WRONLY
                    | rustix::fs::OFlags::NOFOLLOW
                    | rustix::fs::OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .wrap_err_with(label)?,
        )
        .write_all(b"1")
        .wrap_err_with(label)?;
        while !is_empty(worker)? {
            require_time(deadline).wrap_err_with(label)?;
            std::thread::sleep(EMPTY_POLL);
        }
    }
    Ok(())
}

/// Remove the pinned workers after proving again that each is unchanged and empty.
pub fn release(tree: &impl WorkerTree, census: &WorkerCensus, deadline: Instant) -> Result<()> {
    let root = tree.root();
    if let Some(parent) = &census.parent {
        for (name, worker) in &census.workers {
            require_time(deadline)?;
            tree.require_custody(root)?;
            custody::revalidate_directory(root, parent)?;
            let path: PathBuf = root.join(name);
            tree.require_custody(&path)?;
            custody::revalidate_directory(&path, worker)?;
            if !is_empty(worker)? {
                bail!(
                    "Inrou worker cgroup {} became populated before its release",
                    path.display()
                );
            }
            tree.remove(parent, name)
                .wrap_err_with(|| format!("release Inrou worker cgroup {}", path.display()))?;
        }
        custody::revalidate_directory(root, parent)?;
    }
    require_absent_in(tree, census.slot, deadline)
}

fn is_empty(worker: &File) -> Result<bool> {
    let events = custody::read_text_at(worker, "cgroup.events")?;
    let mut populated = events
        .lines()
        .filter_map(|line| line.strip_prefix("populated "));
    let empty = match (populated.next(), populated.next()) {
        (Some("0"), None) => true,
        (Some("1"), None) => false,
        _ => bail!("Inrou worker cgroup has malformed population evidence"),
    };
    Ok(empty
        && custody::read_text_at(worker, "cgroup.procs")?
            .trim()
            .is_empty())
}

#[cfg(test)]
pub mod tests {
    use std::{cell::RefCell, os::unix::fs::symlink};

    use super::*;

    /// Ordinary directories that stand in for the kernel hierarchy.
    pub struct FixtureTree {
        pub directory: tempfile::TempDir,
        pub removed: RefCell<Vec<OsString>>,
    }

    impl FixtureTree {
        pub fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join("cgroup.procs"), "").unwrap();
            Self {
                directory,
                removed: RefCell::default(),
            }
        }

        pub fn worker(&self, slot: usize, tag: char) -> PathBuf {
            let name = format!("worker-{slot}-{}", tag.to_string().repeat(64));
            let path = self.directory.path().join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("cgroup.kill"), "").unwrap();
            fs::write(path.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
            fs::write(path.join("cgroup.procs"), "").unwrap();
            path
        }

        pub fn populate(worker: &Path) {
            fs::write(worker.join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
            fs::write(worker.join("cgroup.procs"), "123\n").unwrap();
        }
    }

    impl WorkerTree for FixtureTree {
        fn root(&self) -> &Path {
            self.directory.path()
        }

        fn require_custody(&self, path: &Path) -> Result<()> {
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                bail!("fixture directory custody changed");
            }
            Ok(())
        }

        fn remove(&self, _parent: &File, name: &OsStr) -> Result<()> {
            // The kernel removes a group's control files with it.
            fs::remove_dir_all(self.root().join(name))?;
            self.removed.borrow_mut().push(name.to_owned());
            Ok(())
        }
    }

    pub fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    fn slot(index: usize) -> OwnerSlot {
        OwnerSlot::new(index).unwrap()
    }

    #[test]
    fn kernel_tree_rejects_an_ordinary_root_owned_directory() {
        let error = KernelWorkerTree
            .require_custody(Path::new("/usr"))
            .unwrap_err();
        assert!(error.to_string().contains("is not the kernel cgroup-v2"));
    }

    #[test]
    fn release_removes_only_empty_workers_of_the_selected_slot() -> Result<()> {
        let tree = FixtureTree::new();
        let own = tree.worker(2, 'a');
        let foreign = tree.worker(3, 'b');
        FixtureTree::populate(&foreign);
        assert!(require_absent_in(&tree, slot(2), soon()).is_err());
        assert!(own.exists(), "a census never changes the hierarchy");
        let census = census(&tree, slot(2), soon())?;
        require_empty(&census)?;
        release(&tree, &census, soon())?;
        assert!(!own.exists());
        assert_eq!(fs::read_to_string(foreign.join("cgroup.procs"))?, "123\n");
        assert_eq!(fs::read_to_string(foreign.join("cgroup.kill"))?, "");
        assert_eq!(tree.removed.borrow().len(), 1);
        require_absent_in(&tree, slot(2), soon())?;
        // Replaying a finished release changes nothing.
        release(&tree, &super::census(&tree, slot(2), soon())?, soon())?;
        assert_eq!(tree.removed.borrow().len(), 1);
        Ok(())
    }

    #[test]
    fn populated_worker_blocks_release_until_it_is_terminated() -> Result<()> {
        let tree = FixtureTree::new();
        let own = tree.worker(1, 'a');
        FixtureTree::populate(&own);
        let pinned = census(&tree, slot(1), soon())?;
        assert!(require_empty(&pinned).is_err());
        assert!(release(&tree, &pinned, soon()).is_err());
        assert!(tree.removed.borrow().is_empty());

        // An unkillable process keeps the worker: termination is bounded, never assumed.
        assert!(terminate(&pinned, Instant::now() + Duration::from_millis(30)).is_err());
        assert_eq!(fs::read_to_string(own.join("cgroup.kill"))?, "1");
        assert!(own.exists());

        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                fs::write(own.join("cgroup.procs"), "").unwrap();
                fs::write(own.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
            });
            // A concurrent rewrite can expose an empty evidence file, which must not read as empty.
            loop {
                match terminate(&pinned, soon()) {
                    Ok(()) => break,
                    Err(error) => assert!(error.to_string().contains("malformed"), "{error:#}"),
                }
            }
        });
        release(&tree, &pinned, soon())?;
        assert!(!own.exists());
        Ok(())
    }

    #[test]
    fn census_rejects_every_ambiguous_hierarchy() -> Result<()> {
        for name in [
            format!("worker-{}", "a".repeat(64)),
            format!("worker-4-{}", "a".repeat(64)),
            format!("worker-01-{}", "a".repeat(64)),
            format!("worker-+1-{}", "a".repeat(64)),
            format!("worker-1-{}", "A".repeat(64)),
            "worker-1-short".to_owned(),
            "foreign".to_owned(),
        ] {
            let tree = FixtureTree::new();
            fs::create_dir(tree.root().join(&name))?;
            assert!(census(&tree, slot(0), soon()).is_err(), "{name}");
        }
        let nested = FixtureTree::new();
        fs::create_dir(nested.worker(2, 'a').join("nested"))?;
        assert!(census(&nested, slot(2), soon()).is_err());

        let linked = FixtureTree::new();
        symlink("missing", linked.root().join("link"))?;
        assert!(census(&linked, slot(2), soon()).is_err());

        let unscoped = FixtureTree::new();
        fs::write(unscoped.root().join("cgroup.procs"), "77\n")?;
        assert!(census(&unscoped, slot(2), soon()).is_err());
        Ok(())
    }

    #[test]
    fn census_leaves_the_workers_of_another_slot_to_their_supervisor() -> Result<()> {
        struct Racing(FixtureTree);
        impl WorkerTree for Racing {
            fn root(&self) -> &Path {
                self.0.root()
            }

            fn require_custody(&self, path: &Path) -> Result<()> {
                // The supervisor of slot 3 removes its worker right after the directory was read.
                if path.to_string_lossy().contains("worker-3-") {
                    fs::remove_dir_all(path)?;
                }
                self.0.require_custody(path)
            }

            fn remove(&self, parent: &File, name: &OsStr) -> Result<()> {
                self.0.remove(parent, name)
            }
        }
        let tree = Racing(FixtureTree::new());
        let own = tree.0.worker(2, 'a');
        tree.0.worker(3, 'b');
        let census = census(&tree, slot(2), soon())?;
        assert_eq!(census.len(), 1);
        release(&tree, &census, soon())?;
        assert!(!own.exists());
        Ok(())
    }

    #[test]
    fn missing_hierarchy_is_an_empty_census() -> Result<()> {
        struct Missing(tempfile::TempDir, PathBuf);
        impl WorkerTree for Missing {
            fn root(&self) -> &Path {
                &self.1
            }
            fn require_custody(&self, path: &Path) -> Result<()> {
                assert_eq!(path, self.0.path());
                Ok(())
            }
            fn remove(&self, _: &File, _: &OsStr) -> Result<()> {
                unreachable!("an absent hierarchy has no workers")
            }
        }
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("absent");
        let tree = Missing(directory, root);
        let census = census(&tree, slot(0), soon())?;
        assert_eq!(census.len(), 0);
        release(&tree, &census, soon())
    }

    #[test]
    fn worker_replaced_after_its_census_is_never_removed() -> Result<()> {
        let tree = FixtureTree::new();
        let own = tree.worker(0, 'a');
        let pinned = census(&tree, slot(0), soon())?;
        fs::rename(&own, tree.directory.path().join("retained"))?;
        tree.worker(0, 'a');
        assert!(release(&tree, &pinned, soon()).is_err());
        assert!(tree.removed.borrow().is_empty());
        assert!(release(&tree, &pinned, Instant::now()).is_err());
        Ok(())
    }
}
