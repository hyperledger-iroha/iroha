//! Ordered release of everything one stopped supervisor left behind.

use std::time::Instant;

use eyre::{Result, WrapErr as _, bail};

use crate::{
    FirewallCensus, OwnerFirewall, OwnerSlotLock, require_time,
    workers::{self, KernelWorkerTree, WorkerCensus},
};

/// What a dead supervisor had left behind on this host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reclaimed {
    /// Worker cgroups that were emptied and removed.
    pub workers: usize,
    /// Whether an owned filter chain was removed.
    pub firewall: bool,
}

impl Reclaimed {
    /// Whether the previous supervisor had already cleaned up after itself.
    #[must_use]
    pub const fn is_clean(self) -> bool {
        self.workers == 0 && !self.firewall
    }
}

/// Release every worker and filter rule that a dead supervisor of this slot left behind.
///
/// Holding `lock` proves that the previous supervisor has exited, because the kernel keeps the
/// lock until then. Its workers therefore have no owner. They are killed, proved empty and
/// removed before the listener firewall is examined, so a missing `iptables` or a chain that
/// somebody else changed never keeps an orphaned guest running.
///
/// A killed process leaves its cgroup before its parent reaps it, and until then it still counts
/// as a process of the slot. The census of the slot therefore repeats until `deadline`.
///
/// # Errors
///
/// Fails without touching the firewall when a worker or a process of the slot cannot be proved
/// dead, and leaves any resource with foreign or ambiguous contents unchanged.
pub fn reclaim_dead_owner(lock: &OwnerSlotLock, deadline: Instant) -> Result<Reclaimed> {
    let slot = lock.slot();
    let orphans = workers::census(&KernelWorkerTree, slot, deadline)?;
    workers::terminate(&orphans, deadline)?;
    let removed_chain = std::cell::Cell::new(false);
    run_reclaim(
        &|| workers::release(&KernelWorkerTree, &orphans, deadline),
        &|| slot.wait_for_no_process(deadline),
        &|| {
            let firewall = OwnerFirewall::resolve(slot)?;
            removed_chain.set(!firewall.census(deadline)?.is_absent());
            firewall.clear(deadline)
        },
    )?;
    Ok(Reclaimed {
        workers: orphans.len(),
        firewall: removed_chain.get(),
    })
}

/// One stopped owner, admitted and locked, whose resources have not been changed yet.
pub struct StoppedOwnerPlan {
    lock: OwnerSlotLock,
    deadline: Instant,
    workers: WorkerCensus,
    firewall: OwnerFirewall,
    chain: FirewallCensus,
}

/// Admit a stopped owner without changing it.
///
/// Several owners can be admitted before the first is changed, so one bad owner stops the whole
/// cohort. Workers must already be empty: this path never kills a process.
///
/// # Errors
///
/// Fails when the owner is not vacant or, unless `cleanup` is set, when it retains any worker
/// cgroup or filter chain.
pub fn preflight_stopped_owner(
    lock: OwnerSlotLock,
    cleanup: bool,
    deadline: Instant,
    require_vacant: &impl Fn() -> Result<()>,
) -> Result<StoppedOwnerPlan> {
    require_time(deadline)?;
    let slot = lock.slot();
    require_vacant()?;
    slot.require_no_process(deadline)?;
    let workers = workers::census(&KernelWorkerTree, slot, deadline)?;
    workers::require_empty(&workers)?;
    let firewall = OwnerFirewall::resolve(slot)?;
    let chain = firewall.census(deadline)?;
    if !cleanup && (workers.len() != 0 || !chain.is_absent()) {
        bail!(
            "stopped Inrou owner slot {} retains {} worker cgroups and {} filter chain",
            slot.index(),
            workers.len(),
            if chain.is_absent() { "no" } else { "its" }
        );
    }
    Ok(StoppedOwnerPlan {
        lock,
        deadline,
        workers,
        firewall,
        chain,
    })
}

/// Release the resources of one admitted owner while its slot lock is still held.
///
/// # Errors
///
/// Fails when the owner stopped being vacant or its resources changed after admission.
pub fn apply_stopped_owner(
    plan: &StoppedOwnerPlan,
    require_vacant: &impl Fn() -> Result<()>,
) -> Result<()> {
    require_time(plan.deadline)?;
    if plan.firewall.census(plan.deadline)? != plan.chain {
        bail!("stopped Inrou owner firewall changed after its admission");
    }
    run_boundary(
        &|| {
            require_vacant()?;
            plan.lock.slot().require_no_process(plan.deadline)
        },
        &|| workers::release(&KernelWorkerTree, &plan.workers, plan.deadline),
        &|| plan.firewall.clear(plan.deadline),
    )
}

/// Release the killed workers of a dead owner first. The kernel has reported them empty, so a
/// process that still waits to be reaped does not keep them. The firewall stays closed until the
/// owner is vacant.
fn run_reclaim(
    release_workers: &impl Fn() -> Result<()>,
    await_vacant: &impl Fn() -> Result<()>,
    clear_firewall: &impl Fn() -> Result<()>,
) -> Result<()> {
    release_workers()?;
    await_vacant().wrap_err("prove the dead Inrou owner vacant before opening its firewall")?;
    clear_firewall()
}

/// Keep the firewall closed until every process and worker of the owner is gone.
fn run_boundary(
    require_vacant: &impl Fn() -> Result<()>,
    release_workers: &impl Fn() -> Result<()>,
    clear_firewall: &impl Fn() -> Result<()>,
) -> Result<()> {
    require_vacant().wrap_err("prove the Inrou owner vacant before releasing its workers")?;
    release_workers()?;
    require_vacant().wrap_err("prove the Inrou owner vacant before opening its firewall")?;
    clear_firewall()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use eyre::eyre;

    use super::*;
    use crate::{
        OwnerSlot,
        workers::tests::{FixtureTree, soon},
    };

    #[test]
    fn firewall_opens_only_after_the_owner_is_vacant_twice() -> Result<()> {
        let events = RefCell::new(Vec::new());
        let record = |event: &'static str| {
            events.borrow_mut().push(event);
            Ok(())
        };
        run_boundary(&|| record("vacant"), &|| record("workers"), &|| {
            record("firewall")
        })?;
        assert_eq!(
            *events.borrow(),
            ["vacant", "workers", "vacant", "firewall"]
        );

        for refused in 1..=2 {
            let checks = Cell::new(0);
            let firewall = Cell::new(false);
            let result = run_boundary(
                &|| {
                    checks.set(checks.get() + 1);
                    if checks.get() == refused {
                        return Err(eyre!("owner returned"));
                    }
                    Ok(())
                },
                &|| Ok(()),
                &|| {
                    firewall.set(true);
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert!(!firewall.get(), "check {refused}");
        }
        assert!(
            run_boundary(&|| Ok(()), &|| Err(eyre!("worker retained")), &|| panic!(
                "the firewall must stay closed"
            ))
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_dead_owner_loses_its_empty_workers_before_its_last_process_is_judged() -> Result<()> {
        let events = RefCell::new(Vec::new());
        let record = |event: &'static str| {
            events.borrow_mut().push(event);
            Ok(())
        };
        run_reclaim(&|| record("workers"), &|| record("vacant"), &|| {
            record("firewall")
        })?;
        assert_eq!(*events.borrow(), ["workers", "vacant", "firewall"]);

        events.borrow_mut().clear();
        assert!(
            run_reclaim(
                &|| record("workers"),
                &|| Err(eyre!("a process of the slot never ends")),
                &|| record("firewall"),
            )
            .is_err()
        );
        assert_eq!(*events.borrow(), ["workers"]);
        assert!(
            run_reclaim(&|| Err(eyre!("worker retained")), &|| Ok(()), &|| panic!(
                "the firewall must stay closed"
            ))
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn orphaned_worker_is_terminated_released_and_never_confused_with_a_sibling() -> Result<()> {
        let tree = FixtureTree::new();
        let own = tree.worker(1, 'a');
        let sibling = tree.worker(2, 'b');
        FixtureTree::populate(&sibling);
        let slot = OwnerSlot::new(1)?;
        let orphans = workers::census(&tree, slot, soon())?;
        workers::terminate(&orphans, soon())?;
        run_reclaim(
            &|| workers::release(&tree, &orphans, soon()),
            &|| Ok(()),
            &|| {
                assert!(!own.exists());
                Ok(())
            },
        )?;
        assert_eq!(std::fs::read_to_string(sibling.join("cgroup.kill"))?, "");
        assert_eq!(
            std::fs::read_to_string(sibling.join("cgroup.procs"))?,
            "123\n"
        );
        Ok(())
    }

    #[test]
    fn reclaimed_reports_whether_anything_was_left() {
        assert!(Reclaimed::default().is_clean());
        assert!(
            !Reclaimed {
                workers: 1,
                firewall: false
            }
            .is_clean()
        );
        assert!(
            !Reclaimed {
                workers: 0,
                firewall: true
            }
            .is_clean()
        );
    }
}
