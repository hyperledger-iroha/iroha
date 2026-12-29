//! What a test says the block before A certified. No release contains this file: its gate is that
//! of [`TairaHistoryV1::with_test_committee_for_tests`].
//!
//! No test has a key of the original committee. A and A+1 lie in one epoch, so a test that lets
//! its own keys vote A+1 also has to sign A again. The archive verifier checks that file
//! completely. Only one statement stays untrue: that A-1 certified this committee. The test names
//! it here once, and every walk over the archive finds it. No walk needs a line of its own.
//!
//! Two readers keep a schedule window of their own from genesis on. Before each block they ask
//! [`TairaHistoryV1::test_window_before_archived`]. It gives back the window that it got, except to
//! a reader that stands at A-1 and has an A in hand that a walk of this process has verified.
//!
//! An entry holds for exactly one A. Its key is the certified result, which covers the header, the
//! execution and the schedule of A. That A still has to pass every check of the walk, against the
//! named committee. For every other block, and with an empty table, the walk is that of a release.

use super::{
    ArchivedEdge, FinalityReadError, Image, SumeragiFinalityProof, SumeragiFinalityVerifier,
    TairaHistoryV1,
};
use crate::sumeragi_finality::{
    ConsensusSchedule, ExecutionResultCommitment, ScheduleOutcome, ScheduledConfig, ScheduledSlot,
};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// The schedule that A-1 certified, by the certified result of A.
type Table = BTreeMap<[u8; 32], ScheduleOutcome>;

/// What each named A certified, by its certified result. Only a verified walk adds an entry.
type Verified = BTreeMap<[u8; 32], ExecutionResultCommitment>;

static BEFORE_ARCHIVED: Mutex<Table> = Mutex::new(BTreeMap::new());
static VERIFIED: Mutex<Verified> = Mutex::new(BTreeMap::new());

fn table() -> MutexGuard<'static, Table> {
    BEFORE_ARCHIVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn verified() -> MutexGuard<'static, Verified> {
    VERIFIED.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TairaHistoryV1 {
    /// Let every walk of this process accept the one block A with the certified result
    /// `archived_result`, as if the block before it had certified `schedule`. For tests only.
    ///
    /// # Panics
    /// If `schedule` is invalid in itself, or if this A already has another one.
    // The release check looks for this name in the finished programs.
    #[inline(never)]
    pub fn use_test_committee_before_archived(
        archived_result: [u8; 32],
        schedule: ScheduleOutcome,
    ) {
        schedule.validate().expect("the schedule of A-1 is valid");
        match table().entry(archived_result) {
            Entry::Vacant(free) => {
                free.insert(schedule);
            }
            Entry::Occupied(known) => assert!(
                *known.get() == schedule,
                "one archived block has one block before it"
            ),
        }
    }

    /// The window against which a reader checks the next block, which certified `next`. For tests
    /// only.
    ///
    /// The reader keeps its own window `held` from genesis on, and gets it back for every block but
    /// one: if it stands at A-1, and `next` belongs to an A that a test named and that a walk of
    /// this process verified against that name, it gets the window with the named schedule.
    // The release check looks for this name in the finished programs.
    #[inline(never)]
    #[must_use]
    pub fn test_window_before_archived(
        held: ConsensusSchedule,
        next: &ExecutionResultCommitment,
    ) -> ConsensusSchedule {
        named_window(&table(), &verified(), &held, next).unwrap_or(held)
    }
}

/// The window with the named schedule, if `held` stands at A-1 and `next` belongs to that A.
fn named_window(
    table: &Table,
    verified: &Verified,
    held: &ConsensusSchedule,
    next: &ExecutionResultCommitment,
) -> Option<ConsensusSchedule> {
    let archived_result = verified
        .iter()
        .find_map(|(result, certified)| (certified == next).then_some(result))?;
    before(table, archived_result, held.tip()?).map(|schedule| window(schedule.clone()))
}

/// The three slots that a reader holds after the block with the schedule `before`.
fn window(before: ScheduleOutcome) -> ConsensusSchedule {
    let applied = ScheduledSlot::Ready(ScheduledConfig {
        height: before.height,
        epoch: before.current,
        // The schedule does not repeat the parameters of its own height. The next block replaces
        // this slot and never compares them.
        params: *before.next.params(),
    });
    ConsensusSchedule::from_owned_entries(vec![applied, before.next, before.after_next])
        .expect("a valid schedule gives a valid window")
}

/// The schedule that the table gives the block at `height`, if that block is the one before the A
/// with the certified result `archived_result`.
pub(super) fn schedule(archived_result: &[u8; 32], height: u64) -> Option<ScheduleOutcome> {
    before(&table(), archived_result, height).cloned()
}

/// Verify `proof` against the committee that the table names, if it is an A of the table.
///
/// `None` for every other block. A refusal leaves `native` as it was.
pub(super) fn advance(
    native: &mut SumeragiFinalityVerifier,
    proof: &SumeragiFinalityProof,
) -> Option<Result<ArchivedEdge, FinalityReadError>> {
    let mut expected = expected(&table(), native, proof)?;
    // This call comes back here and finds the named schedule in place, so it goes on.
    let edge = super::advance(&mut expected, proof);
    if let Ok(archived) = &edge {
        if let Some((_, tip)) = expected.decisions.last_key_value() {
            let certified = archived.certified_result.commitment().clone();
            verified().insert(tip.result.0, certified);
        }
        *native = expected;
    }
    Some(edge)
}

fn before<'a>(
    table: &'a Table,
    archived_result: &[u8; 32],
    height: u64,
) -> Option<&'a ScheduleOutcome> {
    table
        .get(archived_result)
        .filter(|schedule| schedule.height == height)
}

/// The verifier at A-1 with the named schedule, if `proof` is an A of `table`.
fn expected(
    table: &Table,
    native: &SumeragiFinalityVerifier,
    proof: &SumeragiFinalityProof,
) -> Option<SumeragiFinalityVerifier> {
    let height = proof.height().checked_sub(1)?;
    // Only a walk that stands directly before a named height reads the file once more.
    if native.authenticated_height() != Some(height)
        || !table.values().any(|schedule| schedule.height == height)
    {
        return None;
    }
    // A file that does not verify by itself is refused on the ordinary way.
    let (decision, ..) = Image::read(proof).ok()?.check(proof).ok()?;
    let schedule = before(table, &decision.result.0, height)?;
    let mut expected = native.clone();
    let tip = expected.decisions.get_mut(&height)?;
    if tip.schedule == *schedule {
        return None;
    }
    tip.schedule = schedule.clone();
    Some(expected)
}

#[cfg(test)]
mod tests {
    use super::super::{
        TairaOriginV1,
        tests::{proof, reseeded},
    };
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// A walk that stands at `height` of the public originals.
    fn walk_to(height: u64) -> TairaHistoryV1 {
        let mut walk = TairaOriginV1::authenticate(&proof(1))
            .unwrap()
            .into_history();
        for next in 2..=height {
            walk.advance(&proof(next)).unwrap();
        }
        walk
    }

    fn certified(walk: &TairaHistoryV1) -> ScheduleOutcome {
        let (_, tip) = walk.native.decisions.last_key_value().unwrap();
        tip.schedule.clone()
    }

    fn result_of(height: u64) -> [u8; 32] {
        walk_to(height).tip().2
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn a_walk_finds_a_schedule_only_for_exactly_the_named_block() {
        let walk = walk_to(2);
        let named = reseeded(certified(&walk));
        let found = |table: &Table, walk: &TairaHistoryV1, height| {
            expected(table, &walk.native, &proof(height)).is_some()
        };
        let table = Table::from([(result_of(3), named.clone())]);
        assert!(found(&table, &walk, 3));
        // An empty table, and one that names another result.
        assert!(!found(&Table::new(), &walk, 3));
        assert!(!found(&Table::from([([7; 32], named.clone())]), &walk, 3));
        // Another height, before and after A-1.
        assert!(!found(&table, &walk_to(1), 2));
        assert!(!found(&table, &walk_to(1), 3));
        assert!(!found(&table, &walk_to(3), 3));
        let early = Table::from([(result_of(2), named)]);
        assert!(!found(&early, &walk_to(1), 2));
        // The file must verify by itself first.
        let mut corrupt = proof(3);
        *corrupt.block_wire.last_mut().unwrap() ^= 1;
        assert!(expected(&table, &walk.native, &corrupt).is_none());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn a_named_schedule_replaces_that_of_the_tip_and_nothing_else() {
        let walk = walk_to(2);
        let named = reseeded(certified(&walk));
        let table = Table::from([(result_of(3), named.clone())]);
        let mut changed = expected(&table, &walk.native, &proof(3)).unwrap();
        // The original A is not a block of the named committee.
        assert!(super::super::advance(&mut changed, &proof(3)).is_err());
        assert_eq!(changed.decisions[&2].schedule, named);
        changed.decisions.get_mut(&2).unwrap().schedule = certified(&walk);
        assert_eq!(changed.decisions, walk.native.decisions);

        // The other way round, only the named schedule lets the block pass.
        let mut wrong = walk.clone().with_test_committee_for_tests(named);
        assert!(wrong.advance(&proof(3)).is_err());
        let table = Table::from([(result_of(3), certified(&walk))]);
        let mut right = expected(&table, &wrong.native, &proof(3)).unwrap();
        // With the named schedule in place there is nothing left to do, so no walk runs in circles.
        assert!(expected(&table, &right, &proof(3)).is_none());
        super::super::advance(&mut right, &proof(3)).unwrap();
        assert_eq!(right.decisions, walk_to(3).native.decisions);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn the_table_of_the_process_keeps_one_schedule_for_each_result() {
        // No block has this result, so no other test of this process sees the entry.
        let result = *b"no block has this result........";
        let named = reseeded(certified(&walk_to(2)));
        assert_eq!(schedule(&result, 2), None);
        for _ in 0..2 {
            TairaHistoryV1::use_test_committee_before_archived(result, named.clone());
        }
        assert_eq!(schedule(&result, 2), Some(named.clone()));
        assert_eq!(schedule(&result, 3), None);
        let refused = |other: ScheduleOutcome| {
            catch_unwind(AssertUnwindSafe(|| {
                TairaHistoryV1::use_test_committee_before_archived(result, other);
            }))
            .is_err()
        };
        assert!(refused(certified(&walk_to(2))));
        let mut invalid = named.clone();
        invalid.current.leader_seed[0] ^= 1;
        assert!(refused(invalid));
        assert_eq!(schedule(&result, 2), Some(named));
        // The originals go on as before.
        walk_to(3);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn a_reader_with_its_own_window_gets_the_named_one_only_at_exactly_the_verified_block() {
        let before = walk_to(2);
        let edge = super::super::advance(&mut before.native.clone(), &proof(3)).unwrap();
        let archived = edge.certified_result.commitment();
        // The window is the one that a reader has built from genesis on.
        let first = ConsensusSchedule::from_genesis_outcome(&certified(&walk_to(1))).unwrap();
        let second = first.advanced(&certified(&before)).unwrap();
        assert_eq!(window(certified(&before)), second);

        let named = reseeded(certified(&before));
        let table = Table::from([(result_of(3), named.clone())]);
        let known = Verified::from([(result_of(3), archived.clone())]);
        let replaced = named_window(&table, &known, &second, archived).unwrap();
        assert_eq!(replaced, window(named));
        // It takes a block of the named committee and refuses the original one.
        let theirs = reseeded(archived.schedule.clone());
        replaced.advanced(&theirs).unwrap();
        assert!(replaced.advanced(&archived.schedule).is_err());
        assert!(second.advanced(&theirs).is_err());

        // Not named, not verified, or another block in hand.
        assert!(named_window(&Table::new(), &known, &second, archived).is_none());
        assert!(named_window(&table, &Verified::new(), &second, archived).is_none());
        let mut other = archived.clone();
        other.schedule = theirs;
        assert!(named_window(&table, &known, &second, &other).is_none());
        // A reader that stands before A-1, or already at A.
        assert!(named_window(&table, &known, &first, archived).is_none());
        let third = second.advanced(&archived.schedule).unwrap();
        assert!(named_window(&table, &known, &third, archived).is_none());
        // The tables above belong to this test. The table of the process names no original block,
        // so every other reader gets its own window back.
        let same = TairaHistoryV1::test_window_before_archived(second.clone(), archived);
        assert_eq!(same, second);
    }
}
