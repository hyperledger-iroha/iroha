//! Reclaims local Inrou disks that no committed authority can use again.
//!
//! `service_data/<service>/lease-height-<start>` holds the disks of one economic lease. Its `roots`
//! directory holds one mutable root disk per revision, and `volumes` holds the data disks. A new
//! lease always gets new disks, so an ended lease is kept only for its operator, and only for the
//! configured time. Ended leases together use at most as much storage as the host offers to live
//! ones, so that they can never fill the validator's disk. Their root disks go first, because no
//! guest can boot from them again. Then the data disks of the latest leases stay, each only if it
//! fits beside those that ended after it. Admission bounds the data disks of one lease by the same
//! limit, so the latest ended lease always fits. Within a live lease a rollback can use the
//! preceding root again. Older roots are removed at once: otherwise repeated upgrades would use far
//! more storage than the lease pays for.
//!
//! A file records the committed ledger time at which the runtime first saw that a directory was out
//! of use. The host clock has no influence. Losing the file extends the retention. Entries that this
//! layout does not define are never touched.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use eyre::WrapErr as _;

use super::storage_path_component;

const LEASE_PREFIX: &str = "lease-height-";
pub(super) const ROOTS: &str = "roots";
pub(super) const VOLUMES: &str = "volumes";
/// The suffix of a disk whose first formatting was interrupted. No guest ever mounted it.
pub(super) const INTERRUPTED_FORMAT: &str = "interrupted-format";
/// Holds the ledger time in milliseconds at which the runtime first saw the directory out of use.
const OUT_OF_USE: &str = ".out-of-use";
/// Every record has this length, so a torn one is never read as an earlier time.
const OUT_OF_USE_BYTES: usize = 21;
/// A directory is renamed before its removal, so that nothing uses a half-removed one.
const REMOVED_PREFIX: &str = ".removed-";

/// The disks of one service that its committed lease can still use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LiveLease {
    pub(super) started_height: u64,
    /// Revisions that the ledger currently runs.
    pub(super) revisions: BTreeSet<String>,
}

/// The directory that holds the disks of one lease of a service.
pub(super) fn lease_directory(service_directory: &Path, started_height: u64) -> PathBuf {
    service_directory.join(format!("{LEASE_PREFIX}{started_height:020}"))
}

/// How long and how much of the ended leases a host keeps.
#[derive(Debug, Clone, Copy)]
pub(super) struct Retention {
    /// Measured in committed ledger time.
    pub(super) time: Duration,
    pub(super) maximum_bytes: u64,
}

/// Remove ended leases that `retention` does not cover, and superseded roots of live leases.
///
/// `live` maps a service name to its lease. Its caller has proved that no worker runs for any other
/// lease or revision. `now_ms` is the committed ledger time. One failed removal does not prevent
/// the others.
pub(super) fn reclaim(
    service_data: &Path,
    live: &BTreeMap<String, LiveLease>,
    retention: Retention,
    now_ms: u64,
) -> eyre::Result<()> {
    let live = live
        .iter()
        .map(|(service, lease)| (OsString::from(storage_path_component(service)), lease))
        .collect::<BTreeMap<_, _>>();
    let mut first_error = Ok(());
    let mut ended = Vec::new();
    for service in directories(service_data)? {
        let lease = service.file_name().and_then(|name| live.get(name));
        let result = reclaim_service(&service, lease.copied(), retention.time, now_ms, &mut ended)
            .wrap_err_with(|| format!("reclaim Inrou storage under {}", service.display()));
        first_error = first_error.and(result);
    }
    // Also after an error: the disks that remain may not outgrow the storage.
    let evicted = evict_ended_leases(ended, retention.maximum_bytes);
    first_error.and(evicted)
}

/// Remove from the ended leases what does not fit in `maximum_bytes`.
fn evict_ended_leases(mut ended: Vec<(u64, PathBuf)>, maximum_bytes: u64) -> eyre::Result<()> {
    ended.sort();
    let mut first_error = Ok(());
    let mut used_bytes = 0_u64;
    for (_, lease) in &ended {
        used_bytes = used_bytes.saturating_add(allocated_bytes(lease)?);
    }
    // No guest can use these again, and they hold no data volume of the customer.
    for (_, lease) in &ended {
        if used_bytes <= maximum_bytes {
            return first_error;
        }
        let result = remove_unusable_disks(lease).map(|freed| {
            used_bytes = used_bytes.saturating_sub(freed);
        });
        first_error = first_error.and(result);
    }
    if used_bytes <= maximum_bytes {
        return first_error;
    }
    let mut kept_bytes = 0_u64;
    for (_, lease) in ended.into_iter().rev() {
        let lease_bytes = allocated_bytes(&lease)?;
        let with_lease = kept_bytes.saturating_add(lease_bytes);
        if with_lease <= maximum_bytes {
            kept_bytes = with_lease;
            continue;
        }
        iroha_logger::warn!(
            directory = %lease.display(),
            lease_bytes,
            kept_bytes,
            maximum_bytes,
            "removing the disks of an ended Inrou lease before its retention ends, because the leases that ended later use the storage"
        );
        let result = remove(&lease).map_err(Into::into);
        first_error = first_error.and(result);
    }
    first_error
}

/// Remove the root disks and the interrupted data disks of an ended lease. Returns their storage.
fn remove_unusable_disks(lease: &Path) -> eyre::Result<u64> {
    let roots = lease.join(ROOTS);
    let mut freed = 0;
    if directories(lease)?.contains(&roots) {
        freed = allocated_bytes(&roots)?;
        iroha_logger::warn!(
            directory = %roots.display(),
            freed,
            "removing the root disks of an ended Inrou lease, because ended leases use too much storage"
        );
        remove(&roots)?;
    }
    for disk in interrupted_disks(&lease.join(VOLUMES))? {
        let bytes = file_allocated_bytes(&fs::symlink_metadata(&disk)?);
        fs::remove_file(&disk)?;
        freed = freed.saturating_add(bytes);
    }
    Ok(freed)
}

/// The disks below `directory` that were set aside after an interrupted format.
fn interrupted_disks(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut disks = Vec::new();
    for entry in entries(directory)? {
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            disks.extend(interrupted_disks(&entry.path())?);
        } else if file_type.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|suffix| suffix == INTERRUPTED_FORMAT)
        {
            disks.push(entry.path());
        }
    }
    Ok(disks)
}

/// Storage that no running guest uses and that this host still keeps.
#[cfg(all(unix, any(target_os = "linux", test)))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct HeldStorage {
    ended_lease_bytes: u64,
    /// The ledger time at which the last ended lease is removed.
    ended_until_ms: u64,
    superseded_root_bytes: u64,
    interrupted_disk_bytes: u64,
}

#[cfg(all(unix, any(target_os = "linux", test)))]
impl std::fmt::Display for HeldStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ended leases hold {} bytes", self.ended_lease_bytes)?;
        if self.ended_lease_bytes > 0 {
            write!(
                f,
                ", the last of them until the ledger time {} ms",
                self.ended_until_ms
            )?;
        }
        write!(
            f,
            "; preceding root disks hold {} bytes until the next upgrade or the end of their lease; disks set aside after an interrupted format hold {} bytes until the end of their lease",
            self.superseded_root_bytes, self.interrupted_disk_bytes
        )
    }
}

/// What the last [`reclaim`] kept, for the operator who has to find free space.
#[cfg(all(unix, any(target_os = "linux", test)))]
pub(super) fn held_storage(service_data: &Path, retention: Duration) -> io::Result<HeldStorage> {
    let retention_ms = u64::try_from(retention.as_millis()).unwrap_or(u64::MAX);
    let mut held = HeldStorage::default();
    for service in directories(service_data)? {
        for lease in directories(&service)? {
            if lease_started_height(&lease).is_none() {
                continue;
            }
            if let Some(since_ms) = read_out_of_use(&lease)? {
                held.ended_lease_bytes = held
                    .ended_lease_bytes
                    .saturating_add(allocated_bytes(&lease)?);
                held.ended_until_ms = held
                    .ended_until_ms
                    .max(since_ms.saturating_add(retention_ms));
                continue;
            }
            for root in directories(&lease.join(ROOTS))? {
                if read_out_of_use(&root)?.is_some() {
                    held.superseded_root_bytes = held
                        .superseded_root_bytes
                        .saturating_add(allocated_bytes(&root)?);
                }
            }
            for disk in interrupted_disks(&lease.join(VOLUMES))? {
                held.interrupted_disk_bytes = held
                    .interrupted_disk_bytes
                    .saturating_add(file_allocated_bytes(&fs::symlink_metadata(&disk)?));
            }
        }
    }
    Ok(held)
}

/// The storage that a directory really uses. Disk images are sparse.
fn allocated_bytes(directory: &Path) -> io::Result<u64> {
    let mut bytes = 0_u64;
    for entry in entries(directory)? {
        // This never follows a link.
        let metadata = entry.metadata()?;
        bytes = bytes.saturating_add(if metadata.is_dir() {
            allocated_bytes(&entry.path())?
        } else {
            file_allocated_bytes(&metadata)
        });
    }
    Ok(bytes)
}
#[cfg(unix)]
fn file_allocated_bytes(metadata: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::blocks(metadata).saturating_mul(512)
}
/// Only Linux hosts guests, so there are no disks to measure.
#[cfg(not(unix))]
fn file_allocated_bytes(_metadata: &fs::Metadata) -> u64 {
    0
}

fn reclaim_service(
    service: &Path,
    live: Option<&LiveLease>,
    retention: Duration,
    now_ms: u64,
    ended: &mut Vec<(u64, PathBuf)>,
) -> eyre::Result<()> {
    finish_removals(service)?;
    for lease in directories(service)? {
        let Some(started_height) = lease_started_height(&lease) else {
            continue;
        };
        match live.filter(|live| live.started_height == started_height) {
            Some(live) => {
                clear_out_of_use(&lease)?;
                reclaim_superseded_roots(&lease.join(ROOTS), &live.revisions, now_ms)?;
            }
            None => {
                finish_removals(&lease)?;
                let since = out_of_use_since(&lease, now_ms)?;
                if Duration::from_millis(now_ms.saturating_sub(since)) >= retention {
                    iroha_logger::info!(
                        directory = %lease.display(),
                        "removing the disks of an ended Inrou lease"
                    );
                    remove(&lease)?;
                } else {
                    ended.push((since, lease));
                }
            }
        }
    }
    Ok(())
}

fn reclaim_superseded_roots(
    roots: &Path,
    revisions: &BTreeSet<String>,
    now_ms: u64,
) -> eyre::Result<()> {
    finish_removals(roots)?;
    let current = revisions
        .iter()
        .map(|revision| OsString::from(storage_path_component(revision)))
        .collect::<BTreeSet<_>>();
    let mut superseded = Vec::new();
    for root in directories(roots)? {
        if root.file_name().is_some_and(|name| current.contains(name)) {
            clear_out_of_use(&root)?;
        } else {
            superseded.push((out_of_use_since(&root, now_ms)?, root));
        }
    }
    superseded.sort();
    superseded.pop();
    for (_, root) in superseded {
        iroha_logger::info!(
            directory = %root.display(),
            "removing the root disk of a superseded Inrou revision"
        );
        remove(&root)?;
    }
    Ok(())
}

fn lease_started_height(lease: &Path) -> Option<u64> {
    let started_height = lease
        .file_name()?
        .to_str()?
        .strip_prefix(LEASE_PREFIX)?
        .parse()
        .ok()?;
    (lease_directory(lease.parent()?, started_height) == lease).then_some(started_height)
}

/// The real directories in `parent` that are not being removed.
fn directories(parent: &Path) -> io::Result<Vec<PathBuf>> {
    let mut directories = Vec::new();
    for entry in entries(parent)? {
        if entry.file_type()?.is_dir() && !is_removed(&entry.file_name()) {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

/// The entries of a directory. A missing one has none.
fn entries(directory: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.collect(),
    }
}

fn is_removed(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with(REMOVED_PREFIX))
}

fn remove(directory: &Path) -> io::Result<()> {
    let mut name = OsString::from(REMOVED_PREFIX);
    name.push(directory.file_name().unwrap_or_default());
    let removed = directory.with_file_name(name);
    fs::rename(directory, &removed)?;
    fs::remove_dir_all(removed)
}

/// Finish what an interrupted [`remove`] left behind.
fn finish_removals(parent: &Path) -> io::Result<()> {
    for entry in entries(parent)? {
        if entry.file_type()?.is_dir() && is_removed(&entry.file_name()) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// The recorded ledger time. This records `now_ms` if there is no valid earlier time.
fn out_of_use_since(directory: &Path, now_ms: u64) -> io::Result<u64> {
    // Reclaim never runs behind the ledger that wrote the record, so a later time comes from
    // another network.
    if let Some(since) = read_out_of_use(directory)?.filter(|since| *since <= now_ms) {
        return Ok(since);
    }
    clear_out_of_use(directory)?;
    fs::File::create_new(directory.join(OUT_OF_USE))?
        .write_all(out_of_use_record(now_ms).as_bytes())?;
    Ok(now_ms)
}

fn out_of_use_record(since_ms: u64) -> String {
    format!("{since_ms:020}\n")
}

fn read_out_of_use(directory: &Path) -> io::Result<Option<u64>> {
    let marker = directory.join(OUT_OF_USE);
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        metadata => {
            let metadata = metadata?;
            if !metadata.is_file() || metadata.len() != OUT_OF_USE_BYTES as u64 {
                return Ok(None);
            }
        }
    }
    let record = fs::read(&marker)?;
    Ok(std::str::from_utf8(&record)
        .ok()
        .and_then(|record| record.strip_suffix('\n'))
        .filter(|record| record.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|record| record.parse().ok()))
}

fn clear_out_of_use(directory: &Path) -> io::Result<()> {
    match fs::remove_file(directory.join(OUT_OF_USE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETENTION: Duration = Duration::from_secs(3_600);
    const RETENTION_MS: u64 = 3_600_000;
    /// A committed ledger time.
    const NOW: u64 = 1_000_000_000;

    struct Host {
        directory: tempfile::TempDir,
    }

    impl Host {
        fn new() -> Self {
            Self {
                directory: tempfile::tempdir().expect("service data directory"),
            }
        }

        fn lease(&self, service: &str, started_height: u64) -> PathBuf {
            let service = self.directory.path().join(storage_path_component(service));
            lease_directory(&service, started_height)
        }

        fn root(&self, revision: &str) -> PathBuf {
            self.lease("web", 7)
                .join(ROOTS)
                .join(storage_path_component(revision))
        }

        fn reclaim(&self, live: &[(&str, u64, &[&str])], now_ms: u64) {
            self.reclaim_within(u64::MAX, live, now_ms);
        }

        fn reclaim_within(&self, maximum_bytes: u64, live: &[(&str, u64, &[&str])], now_ms: u64) {
            let retention = Retention {
                time: RETENTION,
                maximum_bytes,
            };
            let live = live
                .iter()
                .map(|(service, started_height, revisions)| {
                    let lease = LiveLease {
                        started_height: *started_height,
                        revisions: revisions.iter().map(ToString::to_string).collect(),
                    };
                    (service.to_string(), lease)
                })
                .collect();
            reclaim(self.directory.path(), &live, retention, now_ms).expect("reclaim storage");
        }
    }

    fn create_disk(directory: &Path) {
        fs::create_dir_all(directory).expect("disk directory");
        fs::write(directory.join("disk.raw"), b"tenant data").expect("disk");
    }

    /// Record that the directory left use before `NOW`.
    fn end_before_now(directory: &Path, elapsed_ms: u64) {
        fs::write(
            directory.join(OUT_OF_USE),
            out_of_use_record(NOW - elapsed_ms),
        )
        .expect("out-of-use record");
    }

    #[cfg(unix)]
    const DISK: u64 = 1024 * 1024;

    /// A sparse file that uses `disks` times [`DISK`].
    #[cfg(unix)]
    fn allocate(path: &Path, disks: u64) {
        fs::create_dir_all(path.parent().expect("disk directory")).expect("disk directory");
        let disk = fs::File::create(path).expect("large disk");
        disk.set_len(1024 * DISK).expect("sparse length");
        let data = vec![7; usize::try_from(disks * DISK).expect("disk bytes")];
        (&disk).write_all(&data).expect("disk data");
        disk.sync_all().expect("allocate the data");
    }

    #[test]
    fn an_ended_lease_is_kept_for_its_retention_and_a_live_one_always() {
        let host = Host::new();
        for (service, started_height) in [("web", 3), ("web", 7), ("gone", 5)] {
            create_disk(&host.lease(service, started_height).join("volumes"));
        }
        host.reclaim(&[("web", 7, &["1"])], NOW);
        host.reclaim(&[("web", 7, &["1"])], NOW + RETENTION_MS - 1);
        assert!(host.lease("web", 3).is_dir() && host.lease("gone", 5).is_dir());

        host.reclaim(&[("web", 7, &["1"])], NOW + RETENTION_MS);
        assert!(!host.lease("web", 3).exists() && !host.lease("gone", 5).exists());
        assert!(host.lease("web", 7).join("volumes/disk.raw").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn ended_leases_that_use_too_much_storage_are_removed_earliest_first() {
        let host = Host::new();
        for (service, started_height, ended_ms_ago) in [
            ("web", 3, 10),
            ("gone", 5, 30),
            ("left", 9, 20),
            ("web", 7, 0),
        ] {
            let lease = host.lease(service, started_height);
            create_disk(&lease.join(VOLUMES));
            // A sparse disk counts with what it uses, not with its length.
            allocate(&lease.join(VOLUMES).join("large.raw"), 1);
            if ended_ms_ago > 0 {
                end_before_now(&lease, ended_ms_ago);
            }
        }
        host.reclaim_within(5 * DISK, &[("web", 7, &["1"])], NOW);
        assert!(host.lease("gone", 5).is_dir(), "everything fits");

        host.reclaim_within(5 * DISK / 2, &[("web", 7, &["1"])], NOW);
        assert!(!host.lease("gone", 5).exists(), "the earliest is removed");
        assert!(host.lease("left", 9).is_dir() && host.lease("web", 3).is_dir());

        // A live lease never counts and is never removed.
        host.reclaim_within(0, &[("web", 7, &["1"])], NOW);
        assert!(!host.lease("left", 9).exists() && !host.lease("web", 3).exists());
        assert!(host.lease("web", 7).join("volumes/large.raw").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn one_large_ended_lease_costs_nobody_a_data_volume() {
        // Admission counts one root and the data volumes of a lease. The host also keeps the
        // preceding root, so a lease that was upgraded can use more than the limit.
        const LIMIT: u64 = 6 * DISK;
        let host = Host::new();
        let (latest, earlier) = (host.lease("large", 9), host.lease("small", 3));
        allocate(&latest.join(ROOTS).join("1/rootfs.raw"), 4);
        allocate(&latest.join(ROOTS).join("2/rootfs.raw"), 4);
        allocate(&latest.join(VOLUMES).join("data/lease.raw"), 1);
        let set_aside = latest
            .join(VOLUMES)
            .join(format!("data/lease.raw.{INTERRUPTED_FORMAT}"));
        allocate(&set_aside, 1);
        allocate(&earlier.join(ROOTS).join("1/rootfs.raw"), 1);
        allocate(&earlier.join(VOLUMES).join("data/lease.raw"), 1);
        end_before_now(&latest, 10);
        end_before_now(&earlier, 20);

        host.reclaim_within(LIMIT, &[], NOW);
        for lease in [&latest, &earlier] {
            assert!(!lease.join(ROOTS).exists());
            assert!(lease.join(VOLUMES).join("data/lease.raw").is_file());
        }
        assert!(!set_aside.exists(), "no guest ever mounted this disk");
    }

    #[cfg(unix)]
    #[test]
    fn a_removed_lease_leaves_its_storage_to_earlier_ones() {
        const LIMIT: u64 = 7 * DISK / 2;
        let host = Host::new();
        for (service, disks, ended_ms_ago) in
            [("latest", 3, 10), ("middle", 2, 20), ("earliest", 0, 30)]
        {
            let lease = host.lease(service, 3);
            create_disk(&lease.join(VOLUMES));
            if disks > 0 {
                allocate(&lease.join(VOLUMES).join("large.raw"), disks);
            }
            end_before_now(&lease, ended_ms_ago);
        }
        host.reclaim_within(LIMIT, &[], NOW);
        // Admission lets the data volumes of one lease use at most the limit.
        assert!(allocated_bytes(&host.lease("latest", 3)).expect("latest lease") <= LIMIT);
        assert!(host.lease("latest", 3).is_dir(), "the latest always fits");
        assert!(!host.lease("middle", 3).exists());
        assert!(
            host.lease("earliest", 3).is_dir(),
            "the removed lease no longer uses anything"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_removal_does_not_prevent_the_others() {
        let host = Host::new();
        for (service, ended_ms_ago, blocked) in [
            ("expired", RETENTION_MS, true),
            ("latest", 10, true),
            ("earlier", 20, false),
        ] {
            let lease = host.lease(service, 3);
            allocate(&lease.join(VOLUMES).join("large.raw"), 1);
            end_before_now(&lease, ended_ms_ago);
            if blocked {
                // A directory cannot be renamed to a file.
                let name = lease.file_name().expect("lease name").to_string_lossy();
                fs::write(lease.with_file_name(format!("{REMOVED_PREFIX}{name}")), b"")
                    .expect("blocker");
            }
        }
        let retention = Retention {
            time: RETENTION,
            maximum_bytes: 0,
        };
        let error = reclaim(host.directory.path(), &BTreeMap::new(), retention, NOW)
            .expect_err("the expired lease cannot be removed");
        assert!(
            format!("{error:#}").contains("reclaim Inrou storage under"),
            "the first error is reported: {error:#}"
        );
        assert!(host.lease("expired", 3).is_dir() && host.lease("latest", 3).is_dir());
        assert!(!host.lease("earlier", 3).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_storage_that_no_guest_uses_is_named_with_its_end() {
        let host = Host::new();
        let live = host.lease("web", 7);
        for revision in ["1", "2"] {
            allocate(&host.root(revision).join("rootfs.raw"), 1);
        }
        allocate(&live.join(VOLUMES).join("data/lease.raw"), 1);
        allocate(
            &live
                .join(VOLUMES)
                .join(format!("data/lease.raw.{INTERRUPTED_FORMAT}")),
            2,
        );
        allocate(
            &host.lease("gone", 3).join(VOLUMES).join("data/lease.raw"),
            3,
        );
        host.reclaim(&[("web", 7, &["2"])], NOW);

        let held = held_storage(host.directory.path(), RETENTION).expect("held storage");
        assert_eq!(held.ended_until_ms, NOW + RETENTION_MS);
        // The filesystem may use a little more than the data itself.
        let near =
            |bytes: u64, disks: u64| (disks * DISK..disks * DISK + DISK / 2).contains(&bytes);
        assert!(near(held.ended_lease_bytes, 3), "{held:?}");
        assert!(near(held.superseded_root_bytes, 1), "{held:?}");
        assert!(near(held.interrupted_disk_bytes, 2), "{held:?}");
        let text = held.to_string();
        assert!(
            text.contains(&format!("until the ledger time {} ms", NOW + RETENTION_MS)),
            "{text}"
        );
        assert_eq!(
            held_storage(&host.directory.path().join("absent"), RETENTION).expect("no storage"),
            HeldStorage::default()
        );
    }

    #[test]
    fn a_lease_that_the_ledger_names_again_starts_a_new_retention() {
        // A node that replays its chain does not know the service for a while.
        let host = Host::new();
        create_disk(&host.lease("web", 7));
        host.reclaim(&[], NOW);
        assert!(host.lease("web", 7).join(OUT_OF_USE).is_file());
        host.reclaim(&[("web", 7, &["1"])], NOW + 2 * RETENTION_MS);
        assert!(!host.lease("web", 7).join(OUT_OF_USE).exists());
        host.reclaim(&[], NOW + 2 * RETENTION_MS);
        host.reclaim(&[], NOW + 3 * RETENTION_MS - 1);
        assert!(host.lease("web", 7).join("disk.raw").is_file());
    }

    #[test]
    fn an_unusable_out_of_use_record_starts_a_new_retention() {
        let host = Host::new();
        let lease = host.lease("web", 7);
        create_disk(&lease);
        for damaged in [
            "",
            "1\n",
            "0000000000000000001",
            "-0000000000000000001\n",
            "\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            // Another network had a later time.
            out_of_use_record(NOW + 1).as_str(),
        ] {
            fs::write(lease.join(OUT_OF_USE), damaged).expect("damaged record");
            host.reclaim(&[], NOW);
            assert!(lease.join("disk.raw").is_file(), "{damaged:?}");
            assert_eq!(
                read_out_of_use(&lease).expect("new record"),
                Some(NOW),
                "{damaged:?}"
            );
        }
        assert_eq!(out_of_use_record(u64::MAX).len(), OUT_OF_USE_BYTES);
    }

    #[test]
    fn only_the_preceding_root_survives_repeated_upgrades() {
        let host = Host::new();
        for revision in ["1", "2", "3", "4"] {
            create_disk(&host.root(revision));
        }
        // The times of the upgrades, not the revision names, decide which root is the latest.
        for (revision, superseded_ms_ago) in [("1", 10), ("2", 30), ("3", 20)] {
            end_before_now(&host.root(revision), superseded_ms_ago);
        }
        host.reclaim(&[("web", 7, &["4"])], NOW);
        assert!(host.root("4").join("disk.raw").is_file());
        assert!(host.root("1").join("disk.raw").is_file());
        assert!(!host.root("2").exists() && !host.root("3").exists());

        // During a canary both revisions run. A rollback then uses the preceding root again.
        host.reclaim(&[("web", 7, &["1", "4"])], NOW);
        assert!(!host.root("1").join(OUT_OF_USE).exists());
        host.reclaim(&[("web", 7, &["1"])], NOW + 100 * RETENTION_MS);
        assert!(host.root("1").join("disk.raw").is_file());
        assert!(host.root("4").join("disk.raw").is_file());
    }

    #[test]
    fn an_interrupted_removal_is_finished_and_foreign_entries_stay() {
        let host = Host::new();
        let service = host.lease("web", 7).parent().expect("service").to_owned();
        let half_removed = service.join(format!(
            "{REMOVED_PREFIX}{LEASE_PREFIX}00000000000000000003"
        ));
        create_disk(&half_removed);
        // An operator must resolve a revision-private store. The other names are not canonical.
        let foreign = ["revisions", "lease-height-3", "backup"].map(|name| service.join(name));
        for directory in &foreign {
            create_disk(directory);
        }
        host.reclaim(&[], NOW);
        host.reclaim(&[], NOW + 100 * RETENTION_MS);
        assert!(!half_removed.exists());
        for directory in &foreign {
            assert!(directory.join("disk.raw").is_file(), "{directory:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_a_lease_is_never_followed() {
        let host = Host::new();
        let outside = tempfile::tempdir().expect("outside directory");
        create_disk(outside.path());
        let lease = host.lease("web", 3);
        fs::create_dir_all(lease.parent().expect("service")).expect("service directory");
        std::os::unix::fs::symlink(outside.path(), &lease).expect("link");
        host.reclaim(&[], NOW);
        host.reclaim(&[], NOW + 2 * RETENTION_MS);
        assert!(outside.path().join("disk.raw").is_file());
        assert!(!outside.path().join(OUT_OF_USE).exists());
    }
}
