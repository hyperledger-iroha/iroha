//! Root custody of one canonical Inrou worker-owner slot.
//!
//! A Linux host reserves four locked identities for Inrou `PortableVM` workers. The validator
//! that owns a slot also owns three kernel-visible things: the slot's advisory lock, the
//! `worker-<slot>-*` groups below the dedicated cgroup-v2 hierarchy, and one filter chain that
//! keeps other users away from the supervisor's loopback listener.
//!
//! Those things outlive a supervisor that is killed. This crate is the only place that decides
//! whether they may be removed. Two callers share it: the daemon, which reclaims its own dead
//! predecessor before it hosts again, and the Taira maintenance command, which cleans a stopped
//! cohort or the slot of one dead owner. Both hold the exclusive slot lock first, so neither can
//! act on a live supervisor.
//!
//! Removal is exact. Worker names, custody and emptiness are proved before a group is released, and
//! process absence before a chain is removed. A chain is removed only when its complete contents are
//! one of the states that installing or clearing it can leave behind. Everything else fails closed,
//! and other slots are read but never changed.
//!
//! The kernel interfaces exist only on Linux. The crate compiles on other Unix hosts so its
//! decisions can be tested there; every entry point then fails when it reaches a missing interface.

#[cfg(unix)]
mod command;
#[cfg(unix)]
mod custody;
#[cfg(unix)]
mod firewall;
#[cfg(unix)]
mod reclaim;
#[cfg(unix)]
mod slot;
#[cfg(unix)]
mod workers;

#[cfg(unix)]
pub use custody::admit_root_executable;
#[cfg(unix)]
pub use firewall::{FirewallCensus, OwnerFirewall};
#[cfg(unix)]
pub use reclaim::{
    Reclaimed, StoppedOwnerPlan, apply_stopped_owner, preflight_stopped_owner, reclaim_dead_owner,
};
#[cfg(unix)]
pub use slot::{OwnerSlot, OwnerSlotLock};
#[cfg(unix)]
pub use workers::require_workers_absent;

/// Return an error once `deadline` has passed.
#[cfg(unix)]
fn require_time(deadline: std::time::Instant) -> eyre::Result<()> {
    if std::time::Instant::now() >= deadline {
        eyre::bail!("Inrou owner operation exceeded its deadline");
    }
    Ok(())
}
