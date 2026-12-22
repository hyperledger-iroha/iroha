//! Parliament's items of the positioned pass over World: every block is run on a World
//! rebuilt from the rows the previous block left, and what a block leaves is a cut restore
//! accepts. Registration proofs are the credential tests' genuine cached ones.

use std::num::NonZeroU64;

use iroha_data_model::{
    block::BlockHeader,
    governance::{
        anonymous_ballot::{
            BallotOutcomeV1, ParliamentCandidateTestingPolicyV1, ParliamentCredentialRecordV1,
        },
        types::AssignmentId,
    },
    parameter::Parameter,
};
use iroha_model_base::chain::ChainId;

use super::*;
use crate::{
    governance::parliament_anonymous::{
        AnonymousAttemptRejectionV1, AnonymousElectionCredentialsV1, AnonymousItemOutcomeV1,
        AnonymousParliamentAttemptStateV1,
        credentials_tests::{
            JURY, answer_public_bodies, close_invitations, drawn_small_jury, jury_effect, register,
        },
        test_driver::{CREATED_HEIGHT, CREATED_MS, Driver, network, public_bodies, pulse},
    },
    runtime::catalog::additions::PARLIAMENT_ANONYMOUS,
    state::{State, World, parliament_anonymous_tables::validate_cut},
};
use iroha_data_model::block::execution_output::validate_governance_start_rows_v1;
use iroha_data_model::governance::types::RiskTierV1;

/// The rows of the three tables between two blocks, and the committed `K` when one is set.
#[derive(Clone, Default)]
pub(in crate::governance::parliament_anonymous) struct Rows {
    pub(in crate::governance::parliament_anonymous) attempts:
        Vec<(GovernanceAttemptId, AnonymousParliamentAttemptStateV1)>,
    pub(in crate::governance::parliament_anonymous) registrations:
        Vec<(AssignmentId, ParliamentCredentialRecordV1)>,
    pub(in crate::governance::parliament_anonymous) boards:
        Vec<(BallotScopeV1, ParliamentBallotBoardRecordV1)>,
    pub(in crate::governance::parliament_anonymous) limit: Option<u16>,
    /// The committed per-block ballot budget `(B_work, B_bytes)`, when one is set.
    pub(in crate::governance::parliament_anonymous) ballot_budget: Option<(u32, u64)>,
    /// The time of the parent block, when the next block has one: the height-progress
    /// ticket is due from it.
    parent_time_ms: Option<u64>,
    /// The `(height, time)` of every block whose next due time disagreed with the due
    /// predicate; tests assert it stays empty after their own checks.
    next_due_disagreements: Vec<(u64, u64)>,
    /// Due-index rows written over the ones the tables give, to make them disagree.
    due_override: Vec<(GovernanceAttemptId, Vec<BallotScopeV1>)>,
    /// Governance proposal records, by content id.
    proposals: Vec<([u8; 32], crate::state::GovernanceProposalRecord)>,
}

pub(in crate::governance::parliament_anonymous) fn header(
    height: u64,
    timestamp_ms: u64,
) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("nonzero height"),
        None,
        None,
        timestamp_ms,
        0,
    )
}

pub(in crate::governance::parliament_anonymous) fn no_pulse(
    _: u64,
) -> Option<AnonymousSortitionPulseV1> {
    None
}

impl Rows {
    /// World as `driver` and its `registrations` are committed.
    fn of(driver: &Driver, registrations: &AnonymousElectionCredentialsV1) -> Self {
        Self {
            attempts: vec![(driver.id(), driver.state.clone())],
            registrations: registrations.clone(),
            ..Self::default()
        }
    }

    /// A State on the driver's network whose World activates the family and keeps the rows.
    pub(in crate::governance::parliament_anonymous) fn state(&self) -> State {
        self.state_with(true)
    }

    /// A State on the driver's network whose World keeps the rows. Without `installed` its
    /// selection does not install the family: rows no restore would accept, kept to observe
    /// that nothing reads them.
    fn state_with(&self, installed: bool) -> State {
        self.state_on(installed, false)
    }

    /// [`Self::state`] whose World also commits the global root scope, as a signed genesis
    /// does: the routing of signerless ballots and their queue admission read it.
    pub(in crate::governance::parliament_anonymous) fn state_on_global_root(&self) -> State {
        self.state_on(true, true)
    }

    fn state_on(&self, installed: bool, global_root: bool) -> State {
        let world = World::new();
        if installed {
            crate::runtime::activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module)
                .expect("activate the anonymous family");
        }
        let mut block = world.block();
        if global_root {
            block
                .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                    iroha_data_model::block::consensus::SumeragiRootScope::Global,
                ))
                .expect("commit the global root scope");
        }
        block
            .set_parameter_for_testing(Parameter::Custom(
                ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
                    .to_custom_parameter()
                    .expect("candidate policy"),
            ))
            .expect("select candidate testing");
        if self.limit.is_some() || self.ballot_budget.is_some() {
            let default = ParliamentBallotParametersV1::default();
            let (reservations, bytes) = self.ballot_budget.unwrap_or((
                default.max_verification_reservations_per_block,
                default.max_verifier_input_bytes_per_block,
            ));
            let ballot = ParliamentBallotParametersV1 {
                max_nonterminal_attempts: self.limit.unwrap_or(default.max_nonterminal_attempts),
                max_verification_reservations_per_block: reservations,
                max_verifier_input_bytes_per_block: bytes,
                ..default
            };
            block
                .set_parameter_for_testing(Parameter::Custom(
                    ballot.to_custom_parameter().expect("ballot parameters"),
                ))
                .expect("commit the ballot parameters");
        }
        for (id, attempt) in &self.attempts {
            block
                .parliament_anonymous_attempts
                .insert(*id, attempt.clone());
        }
        for (assignment, record) in &self.registrations {
            block
                .parliament_anonymous_registrations
                .insert(*assignment, *record);
        }
        for (scope, board) in &self.boards {
            block
                .parliament_anonymous_boards
                .insert(*scope, board.clone());
        }
        for (id, record) in &self.proposals {
            block.governance_proposals.insert(*id, record.clone());
        }
        crate::state::parliament_anonymous_tables::seed_due_index(&mut block);
        for (id, scopes) in &self.due_override {
            block.parliament_anonymous_due.insert(*id, scopes.clone());
        }
        block.commit();
        State::new_with_chain_and_network_id_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("parliament-anonymous-pass-tests"),
            network(),
        )
    }

    /// Run the pass of the block `(height, timestamp_ms)` and keep the rows it leaves.
    /// `restorable` checks them as a restored cut.
    fn run(
        &mut self,
        height: u64,
        timestamp_ms: u64,
        pulse_at: impl Fn(u64) -> Option<AnonymousSortitionPulseV1>,
        restorable: bool,
    ) -> Result<AnonymousPassReportV1, GovernancePassErrorV1<AnonymousPassWorldErrorV1>> {
        self.run_with(height, timestamp_ms, pulse_at, restorable, |_| {})
    }

    /// [`Self::run`], then `inputs` on the same block before its rows are kept: the block's
    /// Network inputs execute after its pass.
    pub(in crate::governance::parliament_anonymous) fn run_with(
        &mut self,
        height: u64,
        timestamp_ms: u64,
        pulse_at: impl Fn(u64) -> Option<AnonymousSortitionPulseV1>,
        restorable: bool,
        inputs: impl FnOnce(&mut crate::state::StateBlock<'_>),
    ) -> Result<AnonymousPassReportV1, GovernancePassErrorV1<AnonymousPassWorldErrorV1>> {
        let state = self.state();
        let mut block = state.block(header(height, timestamp_ms));
        // Tables that disagree have no due answer; the pass reports them.
        let due_at = |time_ms| {
            parliament_due(&block.world, height, time_ms, self.parent_time_ms, |slot| {
                pulse_at(slot).is_some()
            })
        };
        let due = due_at(timestamp_ms).ok();
        let next = parliament_next_due_ms(&block.world, height, self.parent_time_ms, |slot| {
            pulse_at(slot).is_some()
        })
        .ok();
        if let (Some(due), Some(next)) = (due, next) {
            let exact = next.is_none_or(|next| {
                due_at(next).ok() == Some(true)
                    && (next == 0 || due_at(next - 1).ok() == Some(false))
            });
            if due != next.is_some_and(|next| next <= timestamp_ms) || !exact {
                self.next_due_disagreements.push((height, timestamp_ms));
            }
        }
        let report = run_parliament_pass(&mut block, pulse_at, self.parent_time_ms)?;
        if let Some(due) = due {
            assert_eq!(
                due,
                report.governance_due_applied(),
                "the due predicate holds exactly when the pass applies work"
            );
        }
        inputs(&mut block);
        if restorable {
            validate_cut(&block.world, &network(), height)
                .expect("the pass leaves a cut restore accepts");
        }
        self.attempts = block
            .world
            .parliament_anonymous_attempts
            .iter()
            .map(|(id, attempt)| (*id, attempt.clone()))
            .collect();
        self.registrations = block
            .world
            .parliament_anonymous_registrations
            .iter()
            .map(|(assignment, record)| (*assignment, *record))
            .collect();
        self.boards = block
            .world
            .parliament_anonymous_boards
            .iter()
            .map(|(scope, board)| (*scope, board.clone()))
            .collect();
        Ok(report)
    }

    /// A block without a pulse whose rows restore.
    pub(in crate::governance::parliament_anonymous) fn block(
        &mut self,
        height: u64,
        timestamp_ms: u64,
    ) -> AnonymousPassReportV1 {
        self.run(height, timestamp_ms, no_pulse, true)
            .expect("the pass")
    }

    pub(in crate::governance::parliament_anonymous) fn attempt(
        &self,
    ) -> &AnonymousParliamentAttemptStateV1 {
        &self.attempts[0].1
    }

    /// Casting windows the committed rows count as open.
    fn open_windows(&self) -> usize {
        let state = self.state();
        let block = state.block(header(1, 1));
        open_casting_windows(&due_rows(&block.world).expect("due rows").boards)
    }

    /// Every block so far had Parliament work due exactly from its next due time on.
    fn assert_next_due_agreed(&self) {
        assert!(
            self.next_due_disagreements.is_empty(),
            "the next due time agrees with the due predicate: {:?}",
            self.next_due_disagreements
        );
    }

    /// The earliest due time of the attempt's live lifecycle items.
    pub(in crate::governance::parliament_anonymous) fn next_due(&self) -> u64 {
        self.attempt().lifecycle_items().expect("items")[0].due_ms
    }
}

/// Rows whose small jury sealed in World, with the block of the seal, its outputs, and the
/// reducer's own outcomes of the same block.
fn sealed_in_world() -> (
    Rows,
    Driver,
    AnonymousPassReportV1,
    Vec<AnonymousItemOutcomeV1>,
) {
    let mut driver = drawn_small_jury();
    let mut records = Vec::new();
    register(&mut driver, &mut records, 0..3);
    answer_public_bodies(&mut driver);
    let mut rows = Rows::of(&driver, &records);
    let outcomes = close_invitations(&mut driver, &records);
    let report = rows.block(driver.height, driver.now_ms);
    (rows, driver, report, outcomes)
}

/// Rows whose jury is in Deliberation with its board sealed and unscheduled, and the height
/// of the last block. The public bodies conclude through recorded endorsements, which are
/// transactions: the reducer records them here.
pub(in crate::governance::parliament_anonymous) fn jury_in_deliberation() -> (Rows, u64) {
    let (mut rows, mut driver, _, _) = sealed_in_world();
    assert_eq!(rows.attempt(), &driver.state);
    for body in public_bodies() {
        driver.conclude_public(body);
    }
    rows.attempts = vec![(driver.id(), driver.state.clone())];
    let mut height = driver.height;
    for _ in 0..4 {
        height += 1;
        let report = rows.block(height, rows.next_due());
        assert_eq!(report.processed, 1);
        assert!(report.outputs().is_empty());
    }
    assert_eq!(rows.attempt().opening_at_ms(JURY), None);
    assert_eq!(rows.boards[0].1.opening_at_ms, None);
    (rows, height)
}

fn pass_anchor(output: &GovernanceBlockStartOutputV1) -> GovernanceAnchorV1 {
    assert_eq!(output.validate(), Ok(()));
    *output.anchor.pass_anchor().expect("a positioned output")
}

#[test]
fn the_world_pass_seals_and_publishes_what_the_reducer_plans() {
    let (mut rows, driver, report, outcomes) = sealed_in_world();
    assert_eq!(rows.attempts, vec![(driver.id(), driver.state.clone())]);
    let sealed = jury_effect(&outcomes)
        .board
        .as_ref()
        .expect("the jury sealed");
    assert_eq!(
        rows.boards
            .iter()
            .map(|(_, board)| board)
            .collect::<Vec<_>>(),
        [&sealed.board]
    );
    let scope = *typed_board(sealed.board.clone()).expect("board").scope();
    assert_eq!(rows.boards[0].0, scope);
    let applied = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, AnonymousItemOutcomeV1::Applied(_)))
        .count();
    assert_eq!(usize::try_from(report.processed), Ok(applied));
    assert_eq!(report.clocks, 0);
    assert!(report.governance_due_applied());
    let outputs = report.outputs();
    let [output] = outputs.as_slice() else {
        panic!("only the jury's seal publishes: {outputs:?}")
    };
    assert_eq!(
        output.event,
        GovernanceBlockStartEventV1::SealedCredentialListPublished(sealed.published.clone())
    );
    let anchor = pass_anchor(output);
    assert_eq!(
        (anchor.height, anchor.timestamp_ms),
        (driver.height, driver.now_ms)
    );
    assert_eq!(
        rows.attempt().body(JURY).expect("sealed jury").sealed_at(),
        anchor
    );

    // Every positioned item emitted its receipt first, and the rows are a valid leading
    // sequence of their block. The seal's receipt names the board World stored.
    let receipts = report.receipts();
    assert_eq!(receipts.len(), applied);
    assert_eq!(
        validate_governance_start_rows_v1(report.rows.rows(), driver.height),
        Ok(applied + 1)
    );
    let applied_receipts: Vec<_> = receipts
        .iter()
        .map(|receipt| match receipt.event {
            GovernanceBlockStartEventV1::LifecycleApplied(applied) => (receipt.anchor, applied),
            ref other => panic!("a lifecycle receipt: {other:?}"),
        })
        .collect();
    let seals: Vec<_> = applied_receipts
        .iter()
        .filter(|(_, applied)| applied.board.is_some())
        .collect();
    let [(sealed_at, seal)] = seals.as_slice() else {
        panic!("one item stored a board: {seals:?}")
    };
    assert_eq!(*sealed_at, output.anchor);
    assert!(matches!(
        seal.item,
        GovernanceLifecycleItemV1::CloseInvitations { body: JURY, .. }
    ));
    assert_eq!(
        seal.board,
        Some(LifecycleBoardDigestV1 {
            scope,
            record_digest: board_record_digest_v1(&sealed.board).expect("digest"),
        })
    );
    // The last receipt carries the State the block left.
    let (_, last) = applied_receipts.last().expect("a receipt");
    let left = rows.attempt();
    assert_eq!(
        (
            last.governance_attempt_id,
            last.status,
            last.stage,
            last.attempt_state_digest
        ),
        (
            driver.id(),
            left.attempt().status,
            left.attempt().stage,
            attempt_state_digest_v1(left).expect("digest")
        )
    );

    // Nothing is due one millisecond later, and an idle block changes nothing.
    let before = rows.clone();
    let idle = rows.block(driver.height + 1, driver.now_ms + 1);
    assert!(!idle.governance_due_applied());
    assert!(idle.outputs().is_empty());
    assert_eq!(rows.attempts, before.attempts);
    assert_eq!(rows.boards, before.boards);
    assert_eq!(rows.registrations, before.registrations);
}

#[test]
fn a_carried_pulse_draws_its_generation_once_and_a_missing_pulse_is_not_due() {
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    driver.register_initial();
    let slot = driver.state.awaiting_slots()[0];
    let height = slot.max(driver.height + 1);
    let now_ms = driver.now_ms + 1_000;
    let mut rows = Rows::of(&driver, &Vec::new());

    // Admission counts the candidate height's own slot as potential due work.
    {
        let state = rows.state();
        let block = state.block(header(height, now_ms));
        let due = |available: bool| {
            parliament_due(&block.world, height, now_ms, None, |wanted| {
                available && wanted == height
            })
            .expect("a due answer")
        };
        assert_eq!((due(true), due(false)), (slot == height, false));
    }

    // The slot's block without its pulse draws nothing.
    let before = rows.clone();
    let missing = rows.block(height, now_ms);
    assert!(!missing.governance_due_applied());
    assert_eq!(rows.attempts, before.attempts);

    let carried = |wanted: u64| (wanted == slot).then(|| pulse(wanted));
    let drawn = rows
        .run(height, now_ms, carried, true)
        .expect("the pass draws");
    assert_eq!((drawn.processed, drawn.clocks), (1, 0));
    assert!(drawn.outputs().is_empty());
    driver.advance_to_slot();
    assert_eq!((driver.height, driver.now_ms), (height, now_ms));
    assert_eq!(rows.attempt(), &driver.state);

    // The generation consumed its pulse: a later block carrying it draws nothing.
    let again = rows
        .run(height + 1, now_ms + 1, carried, true)
        .expect("the pass");
    assert_eq!(again.processed, 0);
    assert_eq!(rows.attempt(), &driver.state);
    rows.assert_next_due_agreed();
}

#[test]
fn a_jury_ballot_runs_from_reflection_to_its_closure_in_world() {
    let (mut rows, mut height) = jury_in_deliberation();
    let id = rows.attempts[0].0;

    // Entering Reflection fixes the opening time on the board before G2c is listed.
    height += 1;
    let reflection_ms = rows.next_due();
    let mut outputs = rows.block(height, reflection_ms).outputs();
    let opening_at = rows
        .attempt()
        .opening_at_ms(JURY)
        .expect("Reflection schedules");
    assert_eq!(rows.boards[0].1.opening_at_ms, Some(opening_at));
    if rows.boards[0].1.opening.is_none() {
        // The notice had not elapsed: the ballot opens at the first pass at its time.
        assert!(outputs.is_empty() && opening_at > reflection_ms);
        height += 1;
        let report = rows.block(height, opening_at);
        assert_eq!(report.processed, 1);
        outputs = report.outputs();
    }
    let s0 = rows.boards[0].1.opening.expect("casting opened");
    let [opened] = outputs.as_slice() else {
        panic!("one opening: {outputs:?}")
    };
    assert_eq!(pass_anchor(opened), s0);
    let GovernanceBlockStartEventV1::CastingOpened(event) = &opened.event else {
        panic!("an opening: {opened:?}")
    };
    assert_eq!(
        (event.scope, event.opening_at_ms),
        (rows.boards[0].0, opening_at)
    );
    assert_eq!(rows.open_windows(), 1);

    // The successor block establishes the clock: unpositioned and outside the budget.
    height = s0.height + 1;
    let clock_ms = s0.timestamp_ms + 1;
    let report = rows.block(height, clock_ms);
    assert_eq!((report.clocks, report.processed), (1, 0));
    assert!(report.governance_due_applied());
    let outputs = report.outputs();
    let [clock] = outputs.as_slice() else {
        panic!("one clock: {outputs:?}")
    };
    assert_eq!(clock.validate(), Ok(()));
    assert_eq!(
        clock.anchor,
        GovernanceOutputAnchorV1::CastingClockPrelude {
            height,
            timestamp_ms: clock_ms
        }
    );
    let GovernanceBlockStartEventV1::CastingClockEstablished(established) = &clock.event else {
        panic!("a clock: {clock:?}")
    };
    assert_eq!(established.scope, rows.boards[0].0);
    let closing_ms = established.closing_ms;
    assert_eq!(closing_ms, clock_ms + established.casting_window_ms);
    assert_eq!(rows.boards[0].1.opening, Some(s0), "s0 is preserved");

    // One millisecond before the closing time nothing closes.
    height += 1;
    let early = rows.block(height, closing_ms - 1);
    assert!(!early.governance_due_applied());

    // The closure decides the attempt in the same item: no ballot was cast.
    height += 1;
    let report = rows.block(height, closing_ms);
    assert_eq!((report.clocks, report.processed), (0, 1));
    let outputs = report.outputs();
    let [closed] = outputs.as_slice() else {
        panic!("one closure: {outputs:?}")
    };
    let GovernanceBlockStartEventV1::BallotClosed(closure) = &closed.event else {
        panic!("a closure: {closed:?}")
    };
    assert_eq!(pass_anchor(closed), closure.closure_anchor);
    assert_eq!((closure.opening_anchor, closure.body_role), (s0, JURY));
    assert_ne!(closure.outcome, BallotOutcomeV1::Approved);
    assert_eq!(rows.boards[0].1.closure.as_ref(), Some(closure));
    assert_eq!(
        rows.attempt().attempt().status,
        GovernanceAttemptStatusV1::Rejected
    );
    assert!(matches!(
        rows.attempt().rejection(),
        Some(AnonymousAttemptRejectionV1::Ballot(recorded)) if **recorded == *closure
    ));
    assert_eq!(rows.attempts[0].0, id);
    assert_eq!(rows.open_windows(), 0);

    // A terminal attempt has no due item.
    let after = rows.block(height + 1, closing_ms + 1);
    assert!(!after.governance_due_applied());
    rows.assert_next_due_agreed();
}

#[test]
fn the_next_due_time_is_the_earliest_time_parliament_work_falls_due() {
    let next = |rows: &Rows, height: u64, parent_time_ms: Option<u64>, pulse: bool| {
        let state = rows.state();
        let block = state.block(header(height, 1));
        parliament_next_due_ms(&block.world, height, parent_time_ms, |_| pulse)
            .expect("a due answer")
    };
    // No attempt: no time makes Parliament work due.
    assert_eq!(next(&Rows::default(), 2, Some(1), true), None);

    // A deliberating jury: the earliest live lifecycle item.
    let (rows, height) = jury_in_deliberation();
    assert_eq!(next(&rows, height + 1, None, false), Some(rows.next_due()));

    // A generation awaiting its slot: the ticket from the parent cadence, unless the slot's
    // pulse is available, which makes the draw due at any time.
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    driver.register_initial();
    let rows = Rows::of(&driver, &Vec::new());
    let slot = driver.state.awaiting_slots()[0];
    let cadence = block_cadence_ms(&rows);
    let lifecycle = rows
        .attempt()
        .lifecycle_items()
        .expect("items")
        .first()
        .map(|item| item.due_ms);
    let parent_ms = driver.now_ms;
    let ticket = parent_ms + cadence;
    let early_parent_ms = lifecycle.map_or(parent_ms, |due| {
        due.checked_sub(cadence + 1)
            .expect("lifecycle deadlines lie past one cadence")
    });
    assert_eq!(
        next(&rows, driver.height + 1, Some(early_parent_ms), false),
        Some(early_parent_ms + cadence),
        "the height-progress ticket is the next due time"
    );
    assert_eq!(
        next(&rows, driver.height + 1, Some(parent_ms), false),
        Some(lifecycle.map_or(ticket, |due| due.min(ticket)))
    );
    assert_eq!(next(&rows, slot, Some(parent_ms), true), Some(0));
    // Past its slot without the pulse the generation leaves no ticket.
    assert_eq!(next(&rows, slot + 1, Some(parent_ms), false), lifecycle);
}

#[test]
fn a_full_casting_set_defers_the_opening_without_a_position() {
    let (mut rows, mut height) = jury_in_deliberation();
    let reflection_ms = rows.next_due();
    // One window is already open, and the chain admits one: a row that occupies the slot
    // and never closes here.
    let occupied = BallotScopeV1::new([0xee; 64]);
    let mut occupant = rows.boards[0].1.clone();
    occupant.body_instance_id = BodyInstanceId::new([0xee; 32]);
    occupant.opening_at_ms = Some(reflection_ms - 1);
    occupant.opening = Some(GovernanceAnchorV1 {
        height,
        position: 0,
        timestamp_ms: reflection_ms - 1,
    });
    occupant.casting_clock = Some(
        iroha_data_model::governance::anonymous_ballot::BallotCastingClockV1 {
            height: height + 1,
            timestamp_ms: u64::MAX / 2,
        },
    );
    rows.boards.push((occupied, occupant));
    rows.limit = Some(1);
    let real = |rows: &Rows| {
        rows.boards
            .iter()
            .find(|(scope, _)| *scope != occupied)
            .expect("the jury's board")
            .1
            .clone()
    };

    // Reflection takes position 0 and schedules the board.
    height += 1;
    let reflected = rows
        .run(height, reflection_ms, no_pulse, false)
        .expect("the pass");
    assert_eq!(reflected.processed, 1);
    assert!(reflected.outputs().is_empty());
    let opening_at = real(&rows).opening_at_ms.expect("scheduled at Reflection");
    assert_eq!(real(&rows).opening, None);

    // At its opening time the ballot finds no slot: no position, no charge, no output.
    height += 1;
    let due_ms = opening_at.max(reflection_ms + 1);
    let deferred = rows.run(height, due_ms, no_pulse, false).expect("the pass");
    assert!(!deferred.governance_due_applied());
    assert_eq!(real(&rows).opening, None);

    // A second slot opens the deferred opening at its own pass: `s0` is that anchor.
    rows.limit = Some(2);
    height += 1;
    let opened = rows
        .run(height, due_ms + 1, no_pulse, false)
        .expect("the pass");
    assert_eq!(opened.processed, 1);
    assert_eq!(
        real(&rows).opening,
        Some(GovernanceAnchorV1 {
            height,
            position: 0,
            timestamp_ms: due_ms + 1,
        })
    );
    assert_eq!(real(&rows).opening_at_ms, Some(opening_at));
    rows.assert_next_due_agreed();
}

#[test]
fn the_casting_limit_is_the_committed_parameter_or_its_default() {
    let default = usize::from(ParliamentBallotParametersV1::default().max_nonterminal_attempts);
    let limit = |rows: Rows| {
        let state = rows.state();
        let block = state.block(header(1, 1));
        casting_window_limit(&block.world).expect("a valid committed limit")
    };
    assert_eq!(limit(Rows::default()), default);
    assert_eq!(
        limit(Rows {
            limit: Some(1),
            ..Rows::default()
        }),
        1
    );
}

#[test]
fn tables_that_disagree_abandon_the_block_without_a_verdict_of_their_own() {
    let (mut rows, height) = jury_in_deliberation();
    // A due index that names a board World does not keep.
    let now_ms = rows.next_due();
    let (scope, _) = rows.boards.remove(0);
    rows.due_override = vec![(rows.attempts[0].0, vec![scope])];
    let error = rows
        .run(height + 1, now_ms, no_pulse, false)
        .expect_err("an index naming no stored board");
    let GovernancePassErrorV1::Owner(error) = error else {
        panic!("the owner's error is preserved: {error:?}")
    };
    assert!(matches!(error, AnonymousPassWorldErrorV1::World(_)));
    assert!(!error.is_local());
    assert!(!AnonymousPassWorldErrorV1::from(Error::StaleItem).is_local());
}

#[test]
fn eligible_citizens_meet_the_frozen_bond_in_account_order() {
    use iroha_primitives::numeric::Quantity;

    use crate::{
        governance::parliament_anonymous::test_driver::citizens, state::CitizenshipRecord,
    };

    let accounts = citizens(4);
    let world = World::new();
    let mut block = world.block();
    for (bond, account) in [7_u64, 5, 4, 5].into_iter().zip(&accounts) {
        block.citizens.insert(
            account.clone(),
            CitizenshipRecord::new(account.clone(), Quantity::from(bond), 1),
        );
    }
    block.commit();
    let state = State::new_with_chain_and_network_id_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        ChainId::from("parliament-anonymous-pass-tests"),
        network(),
    );
    let mut block = state.block(header(1, 1));
    let tx = block.transaction();
    let mut expected = vec![
        accounts[0].clone(),
        accounts[1].clone(),
        accounts[3].clone(),
    ];
    expected.sort_unstable();
    assert_eq!(
        eligible_citizens(&tx.world.citizens, &Quantity::from(5_u64)),
        expected
    );
    assert!(eligible_citizens(&tx.world.citizens, &Quantity::from(8_u64)).is_empty());
}

/// The committed block cadence of the World `rows` are committed in.
fn block_cadence_ms(rows: &Rows) -> u64 {
    let state = rows.state();
    let block = state.block(header(1, 1));
    block.world.parameters().sumeragi().block_cadence_ms.get()
}

#[test]
fn the_height_progress_ticket_is_due_from_the_parent_cadence_and_ends_at_its_slot() {
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    driver.register_initial();
    let slot = driver.state.awaiting_slots()[0];
    let height = driver.height + 1;
    assert!(slot > height + 1, "the generation awaits a slot ahead");
    let now_ms = driver.now_ms + 1_000;
    let mut rows = Rows::of(&driver, &Vec::new());
    let cadence = block_cadence_ms(&rows);
    let before = rows.clone();

    // One millisecond before the parent's cadence deadline the ticket is not due, and a
    // block without a parent time has none.
    rows.parent_time_ms = Some(now_ms - cadence + 1);
    let early = rows.block(height, now_ms);
    assert!(
        !early.governance_due_applied(),
        "a height-progress ticket is not due before the parent's cadence deadline"
    );
    rows.parent_time_ms = None;
    assert!(!rows.block(height, now_ms).governance_due_applied());

    // At the deadline the pass consumes it as G1's first item. It changes no row.
    rows.parent_time_ms = Some(now_ms - cadence);
    let advanced = rows.block(height, now_ms);
    assert_eq!((advanced.processed, advanced.clocks), (1, 0));
    assert!(advanced.outputs().is_empty());
    assert_eq!(
        advanced.receipts(),
        [GovernanceBlockStartOutputV1 {
            anchor: GovernanceOutputAnchorV1::Pass(GovernanceAnchorV1 {
                height,
                position: 0,
                timestamp_ms: now_ms,
            }),
            event: GovernanceBlockStartEventV1::NativeSlotAdvanced(NativeSlotAdvancedV1 {
                target_height: slot,
                cursor_height: height - 1,
                ticket_height: height,
            }),
        }]
    );
    assert_eq!(rows.attempts, before.attempts);

    // The block of the slot consumes the last ticket, then draws from its carried pulse.
    let carried = |wanted: u64| (wanted == slot).then(|| pulse(wanted));
    let at_slot = rows.run(slot, now_ms, carried, true).expect("the pass");
    assert_eq!(at_slot.processed, 2);
    let receipts = at_slot.receipts();
    let positions: Vec<_> = receipts
        .iter()
        .map(|receipt| pass_anchor(receipt).position)
        .collect();
    assert_eq!(positions, [0, 1]);
    assert_eq!(
        receipts[0].event,
        GovernanceBlockStartEventV1::NativeSlotAdvanced(NativeSlotAdvancedV1 {
            target_height: slot,
            cursor_height: slot - 1,
            ticket_height: slot,
        })
    );
    assert!(matches!(
        receipts[1].event,
        GovernanceBlockStartEventV1::LifecycleApplied(applied)
            if applied.item == GovernanceLifecycleItemV1::DrawGeneration { slot }
    ));

    // A slot that passed without its pulse leaves no ticket: no keepalive loop follows it.
    let mut missed = before;
    missed.parent_time_ms = Some(now_ms - cadence);
    assert!(
        !missed.block(slot + 1, now_ms).governance_due_applied(),
        "a slot that passed without its pulse leaves no height-progress ticket"
    );
    rows.assert_next_due_agreed();
    missed.assert_next_due_agreed();
}

#[test]
fn an_item_whose_rows_do_not_fit_the_partition_stays_due() {
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    driver.register_initial();
    let slot = driver.state.awaiting_slots()[0];
    let rows = Rows::of(&driver, &Vec::new());
    let state = rows.state();
    let block = state.block(header(slot, driver.now_ms + 1_000));
    let draw = GovernancePassItemV1::Draw {
        slot,
        attempt: driver.id(),
    };
    let lapsed = GovernancePassItemV1::Draw {
        slot: slot + 1,
        attempt: driver.id(),
    };
    let limit = casting_window_limit(&block.world).expect("limit");

    // A partition that holds every row it may.
    let mut full = GovernanceStartOutputBudgetV1::new();
    full.close_prelude();
    let mut position = 0;
    while full.fits(GovernanceStartItemCeilingV1::Receipt) {
        full.admit_item(
            GovernanceStartItemCeilingV1::Receipt,
            vec![GovernanceBlockStartOutputV1 {
                anchor: GovernanceOutputAnchorV1::Pass(GovernanceAnchorV1 {
                    height: slot,
                    position,
                    timestamp_ms: driver.now_ms + 1_000,
                }),
                event: GovernanceBlockStartEventV1::NativeSlotAdvanced(NativeSlotAdvancedV1 {
                    target_height: slot,
                    cursor_height: slot - 1,
                    ticket_height: slot,
                }),
            }],
        )
        .expect("a row that fits");
        position += 1;
    }

    let empty = GovernanceStartOutputBudgetV1::new();
    assert_eq!(
        inspect(&block, draw, limit, &empty).expect("occurrence"),
        GovernanceOccurrenceV1::Live
    );
    assert_eq!(
        inspect(&block, draw, limit, &full).expect("occurrence"),
        GovernanceOccurrenceV1::NoOutputCapacity,
        "an item whose rows do not fit the governance-start partition stays due"
    );
    // An occurrence that passed lapses whatever the partition holds: it emits nothing.
    for rows in [&empty, &full] {
        assert_eq!(
            inspect(&block, lapsed, limit, rows).expect("occurrence"),
            GovernanceOccurrenceV1::Lapsed
        );
    }
    // The ceilings: a binding seal, a closure and an opening emit one ballot output more.
    let body = JURY;
    let id = driver.id();
    for (item, ceiling) in [
        (draw, GovernanceStartItemCeilingV1::Receipt),
        (
            GovernancePassItemV1::HeightProgress,
            GovernanceStartItemCeilingV1::Receipt,
        ),
        (
            GovernancePassItemV1::Close {
                due_ms: 0,
                attempt: id,
                body,
            },
            GovernanceStartItemCeilingV1::ReceiptAndOutput,
        ),
        (
            GovernancePassItemV1::Open {
                due_ms: 0,
                attempt: id,
                body,
            },
            GovernanceStartItemCeilingV1::ReceiptAndOutput,
        ),
    ] {
        assert_eq!(output_ceiling(item), ceiling);
    }
}

#[test]
fn the_dispatch_runs_parliament_only_on_a_root_that_installs_the_family() {
    use crate::{
        smartcontracts::isi::sccp::parliament_iface::{
            governance_due, governance_due_on_global_root, next_governance_progress_at_ms,
            next_governance_progress_on_global_root,
        },
        state::governance_start::run_on_global_chain,
    };

    // A new attempt: `StartQualification` is due from the block after its creation.
    let driver = Driver::new(RiskTierV1::Standard, 3);
    let rows = Rows::of(&driver, &Vec::new());
    let (height, now_ms) = (CREATED_HEIGHT + 1, CREATED_MS + 1);
    for installed in [false, true] {
        let state = rows.state_with(installed);
        let mut block = state.block(header(height, now_ms));
        assert_eq!(
            governance_due_on_global_root(&block.world, None, height, now_ms),
            Ok(installed),
            "a root that does not install the anonymous family has no Parliament due work"
        );
        // This World names no committed root scope: it is no global chain, whose pass alone
        // runs Parliament's items, so it has no Parliament due work either way.
        assert_eq!(
            governance_due(&block.world, None, height, now_ms),
            Ok(false)
        );
        // The keeper's deadline is the qualification start's due time, the creation time.
        assert_eq!(
            next_governance_progress_on_global_root(&block.world, None, height),
            Ok(installed.then_some(CREATED_MS))
        );
        assert_eq!(
            next_governance_progress_at_ms(&block.world, None, height),
            Ok(None)
        );
        let mut calls = 0;
        run_on_global_chain::<()>(&mut block, |_| {
            calls += 1;
            Ok(())
        })
        .expect("the pass");
        assert_eq!(calls, 1, "the step before the enactments runs exactly once");
        assert_eq!(
            block.parliament_pass_ran(),
            installed,
            "only a pass that ran Parliament's items lets the block execute ballot inputs"
        );
        let stored = block
            .world
            .parliament_anonymous_attempts
            .get(&driver.id())
            .expect("the seeded attempt");
        if installed {
            assert!(block.governance_due_applied());
            let committed = block.governance_start_rows().expect("a reserved partition");
            assert_eq!(
                validate_governance_start_rows_v1(committed, height),
                Ok(1),
                "the qualification start emits its receipt"
            );
            assert_eq!(
                stored.qualification_due_ms(),
                Some(now_ms + crate::governance::parliament_anonymous::test_driver::WINDOW_MS)
            );
        } else {
            assert!(
                !block.governance_due_applied(),
                "a root whose selection does not install the anonymous family runs no Parliament item"
            );
            assert!(block.governance_start_rows().is_none());
            assert_eq!(stored, &driver.state);
        }
    }
}

#[test]
fn parliament_progress_spends_the_budget_before_sccp_reconciliation() {
    use crate::smartcontracts::isi::sccp::{
        governance_clock::SccpPassOwnerV1, keepalive, reconciliation,
        reconciliation_store as records, store, test_support::sample_route,
    };
    use iroha_data_model::{
        bridge::SccpNetworkV1,
        sccp::{
            deployment::SccpDeploymentV1, native::SccpQuarantineV1,
            reconciliation::SccpReconciliationRatioV1, registry::SccpRouteActivationV1,
        },
    };

    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.qualify();
    driver.register_initial();
    let rows = Rows::of(&driver, &Vec::new());
    let state = rows.state_on_global_root();
    let height = driver.height + 1;
    let now = driver.now_ms + 1_000;
    let parent_time = now - block_cadence_ms(&rows);
    assert!(driver.state.awaiting_slots()[0] > height + 1);

    let network = SccpNetworkV1::EthereumMainnet;
    let mut parent = state.block(header(height - 1, parent_time));
    let limit = keepalive::clock_parameters(&parent.world)
        .unwrap()
        .governance_block_start_work_units;
    let mut tx = parent.transaction();
    let mut route = sample_route(network);
    let template = route.revisions[&1].clone();
    for revision in 1..=limit {
        let mut row = template.clone();
        row.revision = revision;
        let SccpDeploymentV1::Evm(deployment) = &mut row.deployment else {
            panic!("EVM route")
        };
        deployment.address[..4].copy_from_slice(&revision.to_be_bytes());
        row.destination_word = row.deployment.destination_word();
        row.activation = SccpRouteActivationV1::InboundOnly;
        row.quarantine = Some(SccpQuarantineV1 {
            certificate_id: [1; 32],
            since_height: 1,
        });
        row.liability = 100;
        store::destination_words::insert(&mut tx, row.destination_word, (network, revision))
            .unwrap();
        route.revisions.insert(revision, row);
    }
    store::routes::insert(&mut tx, network, route).unwrap();
    for revision in 1..=limit {
        reconciliation::open(&mut tx, network, revision, now - parent_time).unwrap();
        records::add_pending_refund(&mut tx, (network, revision), 20).unwrap();
        let mut record = *records::get(&*tx.world, &(network, revision)).unwrap();
        record.forged_supply = 20;
        records::put(&mut tx, (network, revision), record).unwrap();
    }
    tx.apply();
    parent.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(header(height, now));
    let report = run_governance_pass(
        &mut block,
        Some(ParliamentPassInputsV1 {
            pulse_at: no_pulse,
            parent_time_ms: Some(parent_time),
        }),
        &mut SccpPassOwnerV1::<()>::default(),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(report.processed, limit);
    let receipts = report.receipts();
    assert_eq!(receipts.len(), 1);
    assert_eq!(pass_anchor(&receipts[0]).position, 0);
    assert!(matches!(
        receipts[0].event,
        GovernanceBlockStartEventV1::NativeSlotAdvanced(_)
    ));
    let ratio = Some(SccpReconciliationRatioV1 {
        backing: 80,
        denominator: 100,
    });
    for revision in 1..limit {
        assert_eq!(
            records::get(&block.world, &(network, revision))
                .unwrap()
                .rho,
            ratio
        );
    }
    assert!(!reconciliation::is_reconciled(&block.world, network, limit));
    assert_eq!(
        records::earliest_due(&block.world, now),
        Some((now, network, limit))
    );
    block.commit_world_overlay_for_testing().unwrap();

    let mut next = state.block(header(height + 1, now + 1));
    let report = run_governance_pass(
        &mut next,
        Some(ParliamentPassInputsV1 {
            pulse_at: no_pulse,
            parent_time_ms: Some(now),
        }),
        &mut SccpPassOwnerV1::<()>::default(),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(
        records::get(&next.world, &(network, limit)).unwrap().rho,
        ratio
    );
    assert_eq!(records::earliest_due(&next.world, u64::MAX), None);
}

mod binding_enactment {
    //! The G3 enactment of a binding certificate through the positioned pass: it is due at
    //! the certificate's enactment time, a moved compare-and-set head supersedes the attempt,
    //! and a refused effect leaves no effect write and marks the attempt and its proposal
    //! `ExecutionFailed`.

    use iroha_data_model::{
        governance::{
            anonymous_ballot::{ParliamentBallotPurposeV1, digests::proposal_digest_v1},
            types::{
                GovernanceAttemptStatusV1, GovernanceExpectedHeadV1, ProposalContentId,
                ProposalKind, SccpRouteGovernanceProposal,
            },
        },
        sccp::{
            governance::{
                SccpGovernanceActionV1, SccpGovernanceProposalV1, SccpGovernanceSubjectV1,
                SccpSetParametersActionV1,
            },
            params::SccpParametersV1,
        },
    };

    use super::*;
    use crate::{
        governance::parliament_anonymous::test_driver::certified_attempt_for,
        runtime::taira_keyed_state::fixture_authority,
        state::{GovernanceProposalRecord, GovernanceProposalStatus},
    };

    const CHAIN: &str = "parliament-anonymous-pass-tests";

    fn kind() -> ProposalKind {
        ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
            proposal: Box::new(SccpGovernanceProposalV1 {
                network_id: network(),
                base_revisions: vec![(SccpGovernanceSubjectV1::Parameters, 0).into()],
                actions: vec![SccpGovernanceActionV1::SetParameters(
                    SccpSetParametersActionV1 {
                        next: SccpParametersV1::taira_default(),
                    },
                )],
            }),
        })
    }

    /// A State holding the certified attempt and its Proposed record. Without `matching_head`
    /// the certificate names another head of the same subjects than the one the World has.
    fn state(matching_head: bool) -> (State, GovernanceAttemptId, u64) {
        let authority = fixture_authority::grant(&ChainId::from(CHAIN), network());
        let kind = kind();
        let current = {
            let blank = Rows::default().state();
            let mut block = blank.block(header(CREATED_HEIGHT, CREATED_MS));
            let stx = block.transaction();
            crate::smartcontracts::isi::world::isi::parliament_expected_head_v1(&kind, &stx)
                .expect("head")
        };
        let head = match current {
            _ if matching_head => current,
            GovernanceExpectedHeadV1::Present(mut other) => {
                other.version += 1;
                other.head_root = [0x5e; 32];
                GovernanceExpectedHeadV1::Present(other)
            }
            GovernanceExpectedHeadV1::Absent(_) => panic!("an SCCP head is always present"),
        };
        let (id, attempt) = certified_attempt_for(
            ParliamentBallotPurposeV1::TairaTestnet(authority),
            ProposalContentId::derive_v1(&kind),
            proposal_digest_v1(&kind).expect("digest"),
            kind.effect_preimage_hash_v1(),
            head,
        );
        let due = attempt
            .enactment_due_ms()
            .expect("a binding certificate is due");
        let record = GovernanceProposalRecord {
            proposer: crate::governance::parliament_anonymous::test_driver::citizens(1).remove(0),
            kind: kind.clone(),
            created_height: CREATED_HEIGHT,
            status: GovernanceProposalStatus::Proposed,
        };
        let rows = Rows {
            attempts: vec![(id, attempt)],
            proposals: vec![(kind.fingerprint(), record)],
            ..Rows::default()
        };
        (rows.state(), id, due)
    }

    /// The attempt status, the proposal status and the parameters revision after the pass of
    /// the block at `at_ms`.
    fn outcome(
        state: &State,
        id: GovernanceAttemptId,
        at_ms: u64,
    ) -> (GovernanceAttemptStatusV1, GovernanceProposalStatus, u64) {
        let mut block = state.block(header(CREATED_HEIGHT + 1_000, at_ms));
        run_parliament_pass(&mut block, no_pulse, None).expect("the pass");
        let attempt = block
            .world
            .parliament_anonymous_attempts
            .get(&id)
            .expect("attempt")
            .attempt()
            .status;
        let record = block
            .world
            .governance_proposals
            .get(&kind().fingerprint())
            .expect("record")
            .status;
        let revision = crate::smartcontracts::isi::sccp::store::governance_revision(
            &block.world,
            &SccpGovernanceSubjectV1::Parameters,
        );
        (attempt, record, revision)
    }

    #[test]
    fn a_moved_head_supersedes_the_due_certificate() {
        let (state, id, due) = state(false);
        {
            let block = state.block(header(CREATED_HEIGHT + 1_000, due));
            let height = CREATED_HEIGHT + 1_000;
            assert_eq!(
                parliament_next_due_ms(&block.world, height, None, |_| false).ok(),
                Some(Some(due)),
                "the due predicate lists the enactment at its due time"
            );
            assert_eq!(
                parliament_due(&block.world, height, due - 1, None, |_| false).ok(),
                Some(false)
            );
            assert_eq!(
                parliament_due(&block.world, height, due, None, |_| false).ok(),
                Some(true)
            );
        }
        assert_eq!(
            outcome(&state, id, due - 1).0,
            GovernanceAttemptStatusV1::Certified,
            "nothing is enacted before its due time"
        );
        assert_eq!(
            outcome(&state, id, due),
            (
                GovernanceAttemptStatusV1::Superseded,
                GovernanceProposalStatus::Superseded,
                0
            )
        );
    }

    #[test]
    fn a_refused_effect_fails_the_attempt_and_its_proposal_without_writes() {
        // No SCCP exists on this World, so the enactor refuses the effect.
        let (state, id, due) = state(true);
        assert_eq!(
            outcome(&state, id, due),
            (
                GovernanceAttemptStatusV1::ExecutionFailed,
                GovernanceProposalStatus::ExecutionFailed,
                0
            )
        );
    }
}
