//! Reclaims local Inrou disks that no committed authority can use again.
//!
//! `service_data/<service>/lease-height-<start>` holds the disks of one economic lease. Its `roots`
//! directory holds one mutable root disk per revision, and `volumes` holds the data disks. A new
//! lease always gets new disks, so an ended lease is kept only for its operator, and only for the
//! configured time. Ended leases together use at most as much storage as the host offers to live
//! ones: the earliest are removed first, so that they can never fill the validator's disk. Within a
//! live lease a rollback can use the preceding root again. Older roots are removed at once:
//! otherwise repeated upgrades would use far more storage than the lease pays for.
//!
//! A file records when the runtime first saw that a directory was out of use. Losing it extends the
//! retention. Entries that this layout does not define are never touched.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use eyre::WrapErr as _;

use super::storage_path_component;

const LEASE_PREFIX: &str = "lease-height-";
const ROOTS: &str = "roots";
/// Its modification time is when the runtime first saw the directory out of use.
const OUT_OF_USE: &str = ".out-of-use";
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
    pub(super) time: Duration,
    pub(super) maximum_bytes: u64,
}

/// Remove ended leases that `retention` does not cover, and superseded roots of live leases.
///
/// `live` maps a service name to its lease. Its caller has proved that no worker runs for any other
/// lease or revision. One failed removal does not prevent the others.
pub(super) fn reclaim(
    service_data: &Path,
    live: &BTreeMap<String, LiveLease>,
    retention: Retention,
    now: SystemTime,
) -> eyre::Result<()> {
    let live = live
        .iter()
        .map(|(service, lease)| (OsString::from(storage_path_component(service)), lease))
        .collect::<BTreeMap<_, _>>();
    let mut first_error = Ok(());
    let mut ended = Vec::new();
    for service in directories(service_data)? {
        let lease = service.file_name().and_then(|name| live.get(name));
        let result = reclaim_service(&service, lease.copied(), retention.time, now, &mut ended)
            .wrap_err_with(|| format!("reclaim Inrou storage under {}", service.display()));
        first_error = first_error.and(result);
    }
    first_error.and(evict_ended_leases(ended, retention.maximum_bytes))
}

/// Remove the leases that ended first until the others use at most `maximum_bytes`.
fn evict_ended_leases(
    mut ended: Vec<(SystemTime, PathBuf)>,
    maximum_bytes: u64,
) -> eyre::Result<()> {
    ended.sort();
    let mut used_bytes = 0_u64;
    for (_, lease) in ended.into_iter().rev() {
        used_bytes = used_bytes.saturating_add(allocated_bytes(&lease)?);
        if used_bytes > maximum_bytes {
            iroha_logger::warn!(
                directory = %lease.display(),
                maximum_bytes,
                "removing the disks of an ended Inrou lease before its retention ends, because ended leases use too much storage"
            );
            remove(&lease)?;
        }
    }
    Ok(())
}

/// The storage that a directory really uses. Disk images are sparse.
#[cfg(unix)]
fn allocated_bytes(directory: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt as _;
    let mut bytes = 0_u64;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        // This never follows a link.
        let metadata = entry.metadata()?;
        bytes = bytes.saturating_add(if metadata.is_dir() {
            allocated_bytes(&entry.path())?
        } else {
            metadata.blocks().saturating_mul(512)
        });
    }
    Ok(bytes)
}
/// Only Linux hosts guests, so there are no disks to measure.
#[cfg(not(unix))]
fn allocated_bytes(_directory: &Path) -> io::Result<u64> {
    Ok(0)
}

fn reclaim_service(
    service: &Path,
    live: Option<&LiveLease>,
    retention: Duration,
    now: SystemTime,
    ended: &mut Vec<(SystemTime, PathBuf)>,
) -> eyre::Result<()> {
    finish_removals(service)?;
    for lease in directories(service)? {
        let Some(started_height) = lease_started_height(&lease) else {
            continue;
        };
        match live.filter(|live| live.started_height == started_height) {
            Some(live) => {
                clear_out_of_use(&lease)?;
                reclaim_superseded_roots(&lease.join(ROOTS), &live.revisions)?;
            }
            None => {
                // A clock that moved backwards yields no elapsed time and keeps the disks.
                let since = out_of_use_since(&lease)?;
                if now
                    .duration_since(since)
                    .is_ok_and(|elapsed| elapsed >= retention)
                {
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

fn reclaim_superseded_roots(roots: &Path, revisions: &BTreeSet<String>) -> eyre::Result<()> {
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
            superseded.push((out_of_use_since(&root)?, root));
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
    let entries = match fs::read_dir(parent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() && !is_removed(&entry.file_name()) {
            directories.push(entry.path());
        }
    }
    Ok(directories)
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
    let entries = match fs::read_dir(parent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() && is_removed(&entry.file_name()) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

fn out_of_use_since(directory: &Path) -> io::Result<SystemTime> {
    let marker = directory.join(OUT_OF_USE);
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::File::create_new(&marker)?.metadata()?.modified()
        }
        metadata => metadata?.modified(),
    }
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

        fn reclaim(&self, live: &[(&str, u64, &[&str])], now: SystemTime) {
            self.reclaim_within(u64::MAX, live, now);
        }

        fn reclaim_within(
            &self,
            maximum_bytes: u64,
            live: &[(&str, u64, &[&str])],
            now: SystemTime,
        ) {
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
            reclaim(self.directory.path(), &live, retention, now).expect("reclaim storage");
        }
    }

    fn create_disk(directory: &Path) {
        fs::create_dir_all(directory).expect("disk directory");
        fs::write(directory.join("disk.raw"), b"tenant data").expect("disk");
    }

    #[test]
    fn an_ended_lease_is_kept_for_its_retention_and_a_live_one_always() {
        let host = Host::new();
        for (service, started_height) in [("web", 3), ("web", 7), ("gone", 5)] {
            create_disk(&host.lease(service, started_height).join("volumes"));
        }
        let start = SystemTime::now();
        host.reclaim(&[("web", 7, &["1"])], start);
        host.reclaim(&[("web", 7, &["1"])], start + RETENTION / 2);
        assert!(host.lease("web", 3).is_dir() && host.lease("gone", 5).is_dir());

        host.reclaim(&[("web", 7, &["1"])], start + 2 * RETENTION);
        assert!(!host.lease("web", 3).exists() && !host.lease("gone", 5).exists());
        assert!(host.lease("web", 7).join("volumes/disk.raw").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn ended_leases_that_use_too_much_storage_are_removed_earliest_first() {
        const DISK: u64 = 1024 * 1024;
        let host = Host::new();
        let now = SystemTime::now();
        for (service, started_height, seconds_ago) in [
            ("web", 3, 10),
            ("gone", 5, 30),
            ("left", 9, 20),
            ("web", 7, 0),
        ] {
            let lease = host.lease(service, started_height);
            create_disk(&lease.join("volumes"));
            // A sparse disk counts with what it uses, not with its length.
            let disk = fs::File::create(lease.join("volumes/large.raw")).expect("large disk");
            disk.set_len(1024 * DISK).expect("sparse length");
            let data = vec![7; usize::try_from(DISK).expect("disk bytes")];
            io::Write::write_all(&mut &disk, &data).expect("disk data");
            disk.sync_all().expect("allocate the data");
            if seconds_ago > 0 {
                fs::File::create(lease.join(OUT_OF_USE))
                    .and_then(|marker| marker.set_modified(now - Duration::from_secs(seconds_ago)))
                    .expect("ended lease");
            }
        }
        host.reclaim_within(5 * DISK, &[("web", 7, &["1"])], now);
        assert!(host.lease("gone", 5).is_dir(), "everything fits");

        host.reclaim_within(5 * DISK / 2, &[("web", 7, &["1"])], now);
        assert!(!host.lease("gone", 5).exists(), "the earliest is removed");
        assert!(host.lease("left", 9).is_dir() && host.lease("web", 3).is_dir());

        // A live lease never counts and is never removed.
        host.reclaim_within(0, &[("web", 7, &["1"])], now);
        assert!(!host.lease("left", 9).exists() && !host.lease("web", 3).exists());
        assert!(host.lease("web", 7).join("volumes/large.raw").is_file());
    }

    #[test]
    fn a_lease_that_the_ledger_names_again_starts_a_new_retention() {
        // A node that replays its chain does not know the service for a while.
        let host = Host::new();
        create_disk(&host.lease("web", 7));
        let start = SystemTime::now();
        host.reclaim(&[], start);
        assert!(host.lease("web", 7).join(OUT_OF_USE).is_file());
        host.reclaim(&[("web", 7, &["1"])], start + 2 * RETENTION);
        assert!(!host.lease("web", 7).join(OUT_OF_USE).exists());
        host.reclaim(&[], start + RETENTION / 2);
        assert!(host.lease("web", 7).join("disk.raw").is_file());
    }

    #[test]
    fn a_clock_that_moved_backwards_keeps_the_disks() {
        let host = Host::new();
        create_disk(&host.lease("web", 7));
        host.reclaim(&[], SystemTime::now());
        host.reclaim(&[], SystemTime::now() - 100 * RETENTION);
        assert!(host.lease("web", 7).join("disk.raw").is_file());
    }

    #[test]
    fn only_the_preceding_root_survives_repeated_upgrades() {
        let host = Host::new();
        let now = SystemTime::now();
        for revision in ["1", "2", "3", "4"] {
            create_disk(&host.root(revision));
        }
        // The times of the upgrades, not the revision names, decide which root is the latest.
        for (revision, seconds_ago) in [("1", 10), ("2", 30), ("3", 20)] {
            fs::File::create(host.root(revision).join(OUT_OF_USE))
                .and_then(|marker| marker.set_modified(now - Duration::from_secs(seconds_ago)))
                .expect("superseded root");
        }
        host.reclaim(&[("web", 7, &["4"])], now);
        assert!(host.root("4").join("disk.raw").is_file());
        assert!(host.root("1").join("disk.raw").is_file());
        assert!(!host.root("2").exists() && !host.root("3").exists());

        // During a canary both revisions run. A rollback then uses the preceding root again.
        host.reclaim(&[("web", 7, &["1", "4"])], now);
        assert!(!host.root("1").join(OUT_OF_USE).exists());
        host.reclaim(&[("web", 7, &["1"])], now + 100 * RETENTION);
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
        host.reclaim(&[], SystemTime::now());
        host.reclaim(&[], SystemTime::now() + 100 * RETENTION);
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
        host.reclaim(&[], SystemTime::now());
        host.reclaim(&[], SystemTime::now() + 2 * RETENTION);
        assert!(outside.path().join("disk.raw").is_file());
        assert!(!outside.path().join(OUT_OF_USE).exists());
    }
}
