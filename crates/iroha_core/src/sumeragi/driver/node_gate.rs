//! Permanent node-wide admission latch for native consensus storage faults.
//!
//! Kura creates the gate before startup. Global and lane instances retain that exact gate;
//! closure is irreversible for its storage owner. Entry linearizes before closure or fails.
//! An already admitted operation retains its original owner until it returns; closure does
//! not interrupt publication or invent a replacement execution. Every later kernel step,
//! worker operation and output dispatch must enter again, so buffered effects cannot escape.

use std::{
    io,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use super::{Backoff, HaltReason, Kernel, LocalFault, Op, PublicKey, Report};
use crate::sumeragi::records::FileRecordStore;

/// The global instance and every native lane use the same active key and records root.
#[derive(Debug)]
struct SigningStore {
    records: Arc<FileRecordStore>,
    key: PublicKey,
    backoff: Backoff,
    refused: AtomicBool,
}

const CLOSED: usize = 1;
const OPERATION: usize = 2;

/// Shared admission state for every native instance using one canonical storage owner.
#[derive(Debug, Default)]
pub struct NodeGate {
    state: AtomicUsize,
    signing: OnceLock<SigningStore>,
}
impl NodeGate {
    /// Construct the storage owner's initially open gate, before any instance starts.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: AtomicUsize::new(0),
            signing: OnceLock::new(),
        }
    }

    /// Check before every installation, including a delayed lane start. A different
    /// active key or records root cannot share this running storage owner.
    pub(in crate::sumeragi) fn bind_signing_key(
        &self,
        records: &Arc<FileRecordStore>,
        key: &PublicKey,
        backoff: Backoff,
    ) -> io::Result<()> {
        records.check_signing_key(key)?;
        let signing = self.signing.get_or_init(|| SigningStore {
            records: Arc::clone(records),
            key: key.clone(),
            backoff,
            refused: AtomicBool::new(false),
        });
        if signing.key != *key || signing.records.records_dir() != records.records_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Sumeragi storage owner already bound to another key or records root",
            ));
        }
        Ok(())
    }

    /// An SR46 stop takes precedence over the generic closed-storage diagnostic.
    pub(super) fn contradicted(&self) -> bool {
        self.signing
            .get()
            .is_some_and(|s| s.refused.load(Ordering::Acquire))
    }

    /// Commit SR46 before polling, publishing status or calling an observer. The fault is
    /// immediate even when an older write holds the Halt action at the effect barrier.
    /// A crash with no surviving mark loses this input and none of its effects escaped.
    /// Once an entry survives, even an interrupted directory sync refuses the key.
    pub(super) fn commit_contradiction(
        &self,
        kernel: &Kernel,
        first_output: usize,
    ) -> Option<LocalFault> {
        // Only the newly routed operations can report this input. Do not rescan a backlog.
        let fault = kernel
            .out
            .range(first_output.min(kernel.out.len())..)
            .find_map(|op| match op {
                Op::Report(Report::Fault(fault @ LocalFault::RecordContradicted { .. })) => {
                    Some(*fault)
                }
                _ => None,
            })?;
        let signing = self.signing.get()?;
        if kernel.core().status().halted != Some(HaltReason::SafetyRecordInconsistent) {
            return None;
        }
        // HC838: lose the contradiction on restart.
        if cfg!(all(test, sumeragi_core_mutation = "HC838")) {
            return None;
        }
        // No successful halt is visible until storage has accepted the mark. If disk
        // service fails, also prevent any sibling instance from using this key during retry.
        let mut failures = 0_u32;
        while let Err(error) = signing.records.mark_contradiction(&signing.key) {
            self.close();
            failures = failures.saturating_add(1);
            iroha_logger::error!(%error, failures, "cannot persist Sumeragi key refusal, retrying");
            std::thread::sleep(Duration::from_millis(signing.backoff.delay(failures)));
        }
        signing.refused.store(true, Ordering::Release);
        self.close();
        Some(fault)
    }

    /// Whether canonical storage has permanently stopped new consensus operations.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.state.load(Ordering::Acquire) & CLOSED != 0
    }

    /// Close without waiting on an operation that may itself be reporting a storage fault.
    pub(crate) fn close(&self) {
        self.state.fetch_or(CLOSED, Ordering::AcqRel);
    }

    /// Admit one operation before closure, with a stack-only owner that cannot reopen it.
    pub(crate) fn enter(&self) -> Option<Operation<'_>> {
        self.state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                if state & CLOSED != 0 {
                    return None;
                }
                state.checked_add(OPERATION)
            })
            .ok()
            .map(|_| Operation(self))
    }
}

pub struct Operation<'gate>(&'gate NodeGate);
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        self.0.state.fetch_sub(OPERATION, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn original_operation_finishes_without_reopening_closed_gate() {
        let gate = NodeGate::new();
        let original = gate.enter().expect("admit original operation");
        assert!(!gate.is_closed());
        gate.close();
        gate.close();
        assert!(gate.is_closed());
        assert!(gate.enter().is_none());
        assert_eq!(gate.state.load(Ordering::Acquire), OPERATION + CLOSED);
        drop(original);
        assert_eq!(gate.state.load(Ordering::Acquire), CLOSED);
        assert!(gate.enter().is_none());
    }

    #[test]
    fn every_instance_observes_closure_even_if_its_handle_is_obtained_later() {
        let gate = Arc::new(NodeGate::new());
        let global = Arc::clone(&gate);
        let lane = Arc::clone(&gate);
        let original = lane.enter().unwrap();
        global.close();
        assert!(lane.enter().is_none());
        assert!(Arc::clone(&gate).enter().is_none());
        drop(original);
        assert!(gate.is_closed());
    }

    #[test]
    fn concurrent_completion_and_closure_preserve_closed_bit() {
        for _ in 0..64 {
            let gate = Arc::new(NodeGate::new());
            let original = gate.enter().unwrap();
            let barrier = Arc::new(Barrier::new(2));
            let peer_gate = Arc::clone(&gate);
            let peer_barrier = Arc::clone(&barrier);
            let closer = std::thread::spawn(move || {
                peer_barrier.wait();
                peer_gate.close();
            });
            barrier.wait();
            drop(original);
            closer.join().unwrap();
            assert_eq!(gate.state.load(Ordering::Acquire), CLOSED);
            assert!(gate.enter().is_none());
        }
    }

    #[test]
    fn saturated_operation_count_refuses_without_wraparound() {
        let gate = NodeGate {
            state: AtomicUsize::new(usize::MAX - 1),
            ..NodeGate::new()
        };
        assert!(gate.enter().is_none());
        assert!(!gate.is_closed());
        gate.close();
        assert!(gate.is_closed());
        assert!(gate.enter().is_none());
    }
}
