//! The rehearsal of the cut: four seats with invented keys make A+1 and A+2 in one process.
//!
//! Every seat enters through [`PreparedTairaCut::start`]. Core, driver, guard, executor, safety
//! records and body store are the real ones, and the seats really vote. Only tests can do this:
//! the test committee stands in an archive whose A it signed again (`CutStore`,
//! `Cut::rehearsal`), and no other build has that. The keys come from fixed seeds. Messages go
//! through memory, and every file lies in a temporary folder that the test removes.
//!
//! The World is that of a small signed test genesis. So these tests say nothing about the
//! conversion, the captured State, the command line or the start of a node.
//!
//! Each scenario runs in a child process of its own. The views and limits are real time, so run
//! this module by itself with one test thread (`RUST_TEST_THREADS=1`, or `--test-threads=1` and
//! the filter `rehearsal_tests` with `--ignored` and the authenticated archive).
//! The lock in `alone` keeps the scenarios apart only inside one
//! test process, not under a runner that starts one process for each test.
//!
//! A scenario that hangs ends its own process after a limit and prints what it waited for.
//!
//! TODO: delete this file with the feature after the adoption.

use super::*;
use iroha_data_model::{NetworkId, transaction::SignedTransaction};
use iroha_sumeragi::message::WireMessage;
use seats::{
    Agreed, Certificate, Choices, Kind, PrivateCopy, Rehearsal, SCENARIO_LIMIT, Slot, in_time,
    only_transaction, start_process, transaction,
};
use std::collections::BTreeSet;

mod seats;

/// The last archived height of the fixture.
const A: u64 = 3;
const ALL: [usize; 4] = [0, 1, 2, 3];
/// Base time of the views in a test that needs the end of one: five times the default,
/// so that a slow debug build still finishes its part of the first view.
const SHORT: Duration = Duration::from_secs(10);
/// Base time of the views in a test that must stay in the first one.
const LONG: Duration = Duration::from_mins(1);

/// Run `scenario` in a child process that runs only the test `name`.
fn alone(name: &str, scenario: impl FnOnce() + Send + 'static) {
    static ONE_AT_A_TIME: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock();
    let (_, module) = module_path!().split_once("::").unwrap();
    if !crate::unit_test_support::run_in_isolated_harness(&format!("{module}::{name}")) {
        in_time(SCENARIO_LIMIT, name.to_owned(), || {
            // Like the native replay tests, the four-seat fixture needs more
            // stack than a debug libtest worker. Keep the process watchdog active.
            std::thread::Builder::new()
                .name("isolated-cut-rehearsal".into())
                .stack_size(32 * 1024 * 1024)
                .spawn(move || {
                    start_process();
                    scenario();
                })
                .unwrap()
                .join()
                .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
        });
    }
}

fn network(copy: &PrivateCopy) -> NetworkId {
    copy.store.archive.anchor().network_id()
}

/// `count` private copies at A. They take most of the time before the seats start.
fn copies(count: usize) -> Vec<PrivateCopy> {
    let copies = (0..count).map(|_| PrivateCopy::new());
    let copies = copies.collect::<Vec<_>>();
    // Else no certificate would ever form, and the test would say so only at its limit.
    let same = |copy: &PrivateCopy| copy.root() == copies[0].root();
    assert!(copies.iter().all(same), "the copies differ at A");
    copies
}

/// The two transactions of one set of choices.
fn pair(copy: &PrivateCopy, name: &str) -> [SignedTransaction; 2] {
    ["A+1", "A+2"].map(|block| transaction(network(copy), &format!("{name} {block}")))
}

fn index(seat: usize) -> u32 {
    u32::try_from(seat).unwrap()
}

/// The statement of `seat` in the first view of `height`.
fn first_view(kind: Kind, seat: usize, height: u64) -> Slot {
    Slot {
        kind,
        signer: Some(index(seat)),
        height,
        view: 0,
    }
}

const fn proposal(height: u64, view: u64) -> Slot {
    Slot {
        kind: Kind::Proposal,
        signer: None,
        height,
        view,
    }
}

/// The block that the first leader of A+1 proposed.
fn first_offer(run: &Rehearsal) -> Hash32 {
    let offer = |run: &Rehearsal| run.record(|record| record.block(proposal(A + 1, 0)));
    run.wait("the first leader proposed", |run| offer(run).is_some());
    offer(run).unwrap()
}

/// Hand the second transaction to `seats`, which all applied A+1, and check both final blocks.
fn finish_second(
    run: &Rehearsal,
    seats: &[usize],
    first: &SignedTransaction,
    second: &SignedTransaction,
) {
    run.hand_in(seats, second);
    run.wait_applied(seats, A + 2);
    run.require_same(seats, A + 1, first);
    run.require_same(seats, A + 2, second);
    run.require_same_state(seats);
}

/// Four seats vote both blocks. All hold the same ledger bytes, consensus headers, certified
/// results and State roots, and each block carries exactly its chosen transaction. A third
/// transaction gets no block.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn four_seats_make_both_blocks_with_the_same_bytes_results_and_roots() {
    alone(
        "four_seats_make_both_blocks_with_the_same_bytes_results_and_roots",
        || {
            let copies = copies(4);
            let [first, second] = pair(&copies[0], "present");
            let network = network(&copies[0]);
            let choices = Choices::first([&first, &second]);
            let mut run = Rehearsal::new();
            for (seat, copy) in copies.into_iter().enumerate() {
                run.start(seat, copy, &choices);
            }
            run.hand_in(&ALL, &first);
            run.wait_applied(&ALL, A + 1);
            assert!(
                run.record(|record| record.block(proposal(A + 2, 0)))
                    .is_none()
            );
            finish_second(&run, &ALL, &first, &second);
            let [one, two] = [A + 1, A + 2].map(|height| Agreed::of(&run.block(0, height)));
            assert_eq!([one.header.height, two.header.height], [A + 1, A + 2]);
            assert_eq!(two.header.parent_hash, one.header.hash(&BlsCrypto::new()));

            // A third transaction finds no place: the choices name none for A+3.
            run.hand_in(&ALL, &transaction(network, "third"));
            let view = run.highest_view() + 1;
            run.wait("a complete view of A+3 without a proposal", |run| {
                run.record(|record| {
                    let certified = record.certificates(Some(A + 3));
                    certified
                        .iter()
                        .any(|found| found.kind == Kind::Timeout && found.view >= view)
                })
            });
            run.finish();
        },
    );
}

/// The leader of A+1 runs with choices of its own and proposes a valid block with a foreign
/// transaction. No other seat votes for it. The next leader's block becomes final, and the
/// deviating seat finishes it too.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_foreign_block_gets_no_certificate_and_the_next_leader_finishes() {
    alone(
        "a_foreign_block_gets_no_certificate_and_the_next_leader_finishes",
        || {
            let copies = copies(4);
            let [first, second] = pair(&copies[0], "present");
            let foreign = transaction(network(&copies[0]), "foreign");
            let [leader, others @ ..] = copies[0].order();
            let choices = Choices::first([&first, &second]);
            let deviating = Choices::replacing([&foreign, &second], [&first, &second]);
            let mut run = Rehearsal::with_views(SHORT);
            for (seat, copy) in copies.into_iter().enumerate() {
                let own = if seat == leader { &deviating } else { &choices };
                run.start(seat, copy, own);
            }
            run.hand_in(&[leader], &foreign);
            run.hand_in(&others, &first);
            run.wait_applied(&ALL, A + 1);

            let offered = first_offer(&run);
            let voters = run.record(|record| record.voters(Kind::Prepare, offered));
            assert!(
                voters.is_subset(&BTreeSet::from([index(leader)])),
                "{voters:?}"
            );
            assert!(
                run.record(|record| record.voters(Kind::Commit, offered))
                    .is_empty()
            );
            let certified = run.record(|record| record.certificates(None));
            assert!(certified.iter().all(|found| found.block != Some(offered)));
            let agreed = run.require_same(&ALL, A + 1, &first);
            assert!(agreed.header.origin_view > 0);
            assert_ne!(agreed.header.hash(&BlsCrypto::new()), offered);

            finish_second(&run, &ALL, &first, &second);
            run.finish();
        },
    );
}

/// Whether `message` is a vote of `kind` in A+1.
fn is_vote(message: &WireMessage, kind: Kind) -> bool {
    let WireMessage::Vote(vote) = message else {
        return false;
    };
    vote.height == A + 1 && Kind::from(vote.kind) == kind
}

/// Stop the second voter of A+1 as soon as it signed `kind`, and start it again on a new copy
/// with its own records.
///
/// The vote gets lost, and the restarted seat hears nothing until it sent that vote again. So it
/// has no proposal to vote for, and the vote can only come from its record. The reserve seat hears
/// nothing until A+1 is final, so the certificate of the other two needs exactly this vote.
fn stopped_after(kind: Kind) {
    let mut copies = copies(5);
    let again = copies.pop().unwrap();
    let [first, second] = pair(&again, "present");
    let choices = Choices::first([&first, &second]);
    let [_, voter, _, reserve] = again.order();
    let mut run = Rehearsal::with_views(LONG);
    run.lose(move |from, to, message| {
        from == reserve
            || to == reserve
            || ((from == voter || to == voter) && is_vote(message, kind))
    });
    for (seat, copy) in copies.into_iter().enumerate() {
        run.start(seat, copy, &choices);
    }
    run.hand_in(&ALL, &first);
    let vote = first_view(kind, voter, A + 1);
    run.wait(&format!("the {kind:?} of seat {voter}"), |run| {
        run.record(|record| record.sent(vote)) > 0
    });
    run.stop(voter);
    let before = run.record(|record| record.sent(vote));
    let certified = run.record(|record| record.certificates(Some(A + 1)));
    assert!(
        certified.iter().all(|found| found.kind != kind),
        "{certified:?}"
    );

    run.lose(move |from, to, _| from == reserve || to == reserve || to == voter);
    run.start(voter, again, &choices);
    run.wait(&format!("the same {kind:?} from the record"), |run| {
        run.record(|record| record.sent(vote)) > before
    });
    run.lose(move |from, to, _| from == reserve || to == reserve);
    let three = ALL.into_iter().filter(|seat| *seat != reserve);
    let three = three.collect::<Vec<_>>();
    run.wait_applied(&three, A + 1);
    // The first view did not end, so its certificate holds this vote. That both sendings are the
    // same bytes is what `finish` checks for every statement.
    let agreed = run.require_same(&three, A + 1, &first);
    assert_eq!(agreed.header.origin_view, 0);
    run.deliver_all();
    run.wait_applied(&ALL, A + 1);
    finish_second(&run, &ALL, &first, &second);
    run.finish();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_seat_stopped_after_its_prepare_signs_only_the_same_vote_again() {
    alone(
        "a_seat_stopped_after_its_prepare_signs_only_the_same_vote_again",
        || stopped_after(Kind::Prepare),
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_seat_stopped_after_its_commit_signs_only_the_same_vote_again() {
    alone(
        "a_seat_stopped_after_its_commit_signs_only_the_same_vote_again",
        || stopped_after(Kind::Commit),
    );
}

/// The first proposal of A+1 never arrives. The view ends with a certificate, the next leader
/// proposes another block, and that one becomes final and names the skipped leader.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_lost_first_proposal_changes_the_view_and_a_second_block_is_final() {
    alone(
        "a_lost_first_proposal_changes_the_view_and_a_second_block_is_final",
        || {
            let copies = copies(4);
            let [first, second] = pair(&copies[0], "present");
            let choices = Choices::first([&first, &second]);
            let [leader, ..] = copies[0].order();
            let mut run = Rehearsal::with_views(SHORT);
            run.lose(move |from, _, message| {
                from == leader
                    && match message {
                        WireMessage::Proposal(message) => {
                            (message.proposal.height, message.proposal.view) == (A + 1, 0)
                        }
                        WireMessage::PayloadManifest(manifest) => {
                            (manifest.header.height, manifest.header.origin_view) == (A + 1, 0)
                        }
                        WireMessage::PayloadChunk(row) => row.height == A + 1,
                        _ => false,
                    }
            });
            for (seat, copy) in copies.into_iter().enumerate() {
                run.start(seat, copy, &choices);
            }
            run.hand_in(&ALL, &first);
            run.wait_applied(&ALL, A + 1);

            let lost = first_offer(&run);
            let agreed = run.require_same(&ALL, A + 1, &first);
            assert!(agreed.header.origin_view > 0);
            assert_ne!(agreed.header.hash(&BlsCrypto::new()), lost);
            assert!(agreed.header.skipped_leaders.contains(&run.key(leader)));
            let certified = run.record(|record| record.certificates(Some(A + 1)));
            assert!(
                certified
                    .iter()
                    .any(|found| (found.kind, found.view) == (Kind::Timeout, 0))
            );
            assert!(certified.iter().all(|found| found.block != Some(lost)));

            run.deliver_all();
            finish_second(&run, &ALL, &first, &second);
            run.finish();
        },
    );
}

/// Three seats finish both blocks. The fourth starts afterwards at A and gets them from the
/// others. No transaction is handed to it.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_late_fourth_seat_fetches_both_blocks() {
    alone("a_late_fourth_seat_fetches_both_blocks", || {
        let mut copies = copies(4);
        let [first, second] = pair(&copies[0], "present");
        let choices = Choices::first([&first, &second]);
        let late = copies[0].order()[3];
        let copy = copies.pop().unwrap();
        let present = ALL.into_iter().filter(|seat| *seat != late);
        let present = present.collect::<Vec<_>>();
        let mut run = Rehearsal::new();
        for (seat, copy) in present.iter().zip(copies) {
            run.start(*seat, copy, &choices);
        }
        run.hand_in(&present, &first);
        run.wait_applied(&present, A + 1);
        finish_second(&run, &present, &first, &second);

        run.start(late, copy, &choices);
        run.wait_applied(&[late], A + 2);
        run.require_same(&ALL, A + 1, &first);
        run.require_same(&ALL, A + 2, &second);
        run.require_same_state(&ALL);
        run.finish();
    });
}

/// The step that finishes the cut replays both blocks on a new copy at A. They pass only in
/// order, and the State ends with the same root as that of a seat that voted.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_new_copy_replays_both_blocks_in_order_to_the_same_root() {
    alone(
        "a_new_copy_replays_both_blocks_in_order_to_the_same_root",
        || {
            let mut copies = copies(5);
            let mut fresh = copies.pop().unwrap();
            let [first, second] = pair(&fresh, "present");
            let choices = Choices::first([&first, &second]);
            let mut run = Rehearsal::new();
            for (seat, copy) in copies.into_iter().enumerate() {
                run.start(seat, copy, &choices);
            }
            run.hand_in(&ALL, &first);
            run.wait_applied(&ALL, A + 1);
            finish_second(&run, &ALL, &first, &second);

            let blocks = [A + 1, A + 2].map(|height| run.block(0, height));
            let refused = fresh.replay(&blocks[1]).unwrap_err().to_string();
            assert!(
                refused.contains("cannot replay height 5 on a State at height 3"),
                "{refused}"
            );
            for (height, block) in [A + 1, A + 2].into_iter().zip(&blocks) {
                fresh.replay(block).unwrap();
                assert_eq!(fresh.prepared.applied().unwrap(), height);
                assert!(Agreed::of(&fresh.block(height)) == Agreed::of(block));
            }
            let root = |state: &State| state.verify_replayed_state_commitment().unwrap();
            assert!(root(fresh.store.state()) == root(run.state(0)));
            run.finish();
        },
    );
}

/// Ruling 55, the first half. One seat has new choices, and the others still vote a block of the
/// earlier ones. Without a certificate the seat neither votes nor stops. With one it finishes.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_block_of_earlier_choices_waits_for_its_certificate() {
    alone(
        "a_block_of_earlier_choices_waits_for_its_certificate",
        || {
            let copies = copies(4);
            let earlier = pair(&copies[0], "earlier");
            let present = pair(&copies[0], "present");
            let before = Choices::first(earlier.each_ref());
            let after = Choices::replacing(present.each_ref(), earlier.each_ref());
            let [leader, renewed, tail, reserve] = copies[0].order();
            let mut run = Rehearsal::with_views(LONG);
            run.lose(|_, _, message| is_vote(message, Kind::Prepare));
            for (seat, copy) in copies.into_iter().enumerate() {
                run.start(seat, copy, if seat == renewed { &after } else { &before });
            }
            run.hand_in(&[leader, tail, reserve], &earlier[0]);
            run.hand_in(&[renewed], &present[0]);
            run.wait(&format!("seat {renewed} has no verdict"), |run| {
                run.failed(renewed, A + 1)
            });
            // `wait` also requires that no seat halted.
            let vote = first_view(Kind::Prepare, renewed, A + 1);
            assert_eq!(run.record(|record| record.sent(vote)), 0);
            let certified = run.record(|record| record.certificates(Some(A + 1)));
            assert!(certified.is_empty(), "{certified:?}");
            assert_eq!(run.height(renewed), A);

            run.deliver_all();
            run.wait_applied(&ALL, A + 1);
            let agreed = run.require_same(&ALL, A + 1, &earlier[0]);
            assert_eq!(agreed.header.origin_view, 0);
            run.finish();
        },
    );
}

/// All four seats vote for a block of the earlier choices and lose their votes of the kind
/// `lost`. The first view ends. Then all of them stop and come back with the new choices, on new
/// copies and with their own records.
///
/// Gives the run, the earlier and the present transactions, and that block.
fn all_change_their_choices(lost: Kind) -> (Rehearsal, [[SignedTransaction; 2]; 2], Hash32) {
    let mut copies = copies(8);
    let renewed = copies.split_off(4);
    let earlier = pair(&copies[0], "earlier");
    let present = pair(&copies[0], "present");
    let before = Choices::first(earlier.each_ref());
    let after = Choices::replacing(present.each_ref(), earlier.each_ref());
    let mut run = Rehearsal::with_views(SHORT);
    run.lose(move |_, _, message| is_vote(message, lost));
    for (seat, copy) in copies.into_iter().enumerate() {
        run.start(seat, copy, &before);
    }
    run.hand_in(&ALL, &earlier[0]);
    let offered = first_offer(&run);
    run.wait("three Prepare votes and the end of the first view", |run| {
        run.record(|record| {
            let certified = record.certificates(Some(A + 1));
            let ended = |found: &Certificate| (found.kind, found.view) == (Kind::Timeout, 0);
            record.voters(Kind::Prepare, offered).len() >= 3 && certified.iter().any(ended)
        })
    });
    assert!(ALL.iter().all(|seat| run.height(*seat) == A));
    for seat in ALL {
        run.stop(seat);
    }
    if lost == Kind::Commit {
        run.deliver_all();
    } else {
        // The votes for the blocks of the earlier choices stay lost. Else the seats can still
        // make the certificate out of their records, and then the earlier block is final. That
        // is right too, but it is the other test.
        let old = run.record(|record| record.proposed(A + 1));
        run.lose(move |_, _, message| {
            matches!(message, WireMessage::Vote(vote) if old.contains(&vote.block_hash))
        });
    }
    for (seat, copy) in renewed.into_iter().enumerate() {
        run.start(seat, copy, &after);
    }
    run.hand_in(&ALL, &present[0]);
    run.wait_applied(&ALL, A + 1);
    (run, [earlier, present], offered)
}

/// Ruling 55 as the operators use it. Three seats prepared a block of the earlier choices and
/// there is a certificate for that, but no Commit. Then all four take the new choices. The next
/// leader offers the same block again, and all finish it with its earlier transaction.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_prepared_block_of_earlier_choices_is_finished_after_all_changed() {
    alone(
        "a_prepared_block_of_earlier_choices_is_finished_after_all_changed",
        || {
            let (run, [earlier, present], offered) = all_change_their_choices(Kind::Commit);
            let certified = run.record(|record| record.certificates(Some(A + 1)));
            let prepared = |found: &Certificate| {
                (found.kind, found.view, found.block) == (Kind::Prepare, 0, Some(offered))
            };
            assert!(certified.iter().any(prepared), "{certified:?}");
            let agreed = run.require_same(&ALL, A + 1, &earlier[0]);
            assert_eq!(agreed.header.origin_view, 0);
            assert_eq!(agreed.header.hash(&BlsCrypto::new()), offered);
            // The unused new first transaction still lies in every queue.
            finish_second(&run, &ALL, &earlier[0], &present[1]);
            run.finish();
        },
    );
}

/// The same without a certificate. The votes for the earlier block stand in all records and hold
/// nobody back: a later leader's block with the new transaction is final.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn old_votes_without_a_certificate_do_not_stop_the_new_choices() {
    alone(
        "old_votes_without_a_certificate_do_not_stop_the_new_choices",
        || {
            let (run, [_, present], offered) = all_change_their_choices(Kind::Prepare);
            let certified = run.record(|record| record.certificates(None));
            assert!(certified.iter().all(|found| found.block != Some(offered)));
            let agreed = run.require_same(&ALL, A + 1, &present[0]);
            assert!(agreed.header.origin_view > 0);
            finish_second(&run, &ALL, &present[0], &present[1]);
            run.finish();
        },
    );
}

/// Ruling 55, the second half. A+1 is final with the earlier transaction. Then all seats have
/// the new choices, and the unused new first transaction still lies in every queue. A+2 carries
/// only the new second one.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn after_an_earlier_first_block_the_second_carries_only_the_new_transaction() {
    alone(
        "after_an_earlier_first_block_the_second_carries_only_the_new_transaction",
        || {
            let mut copies = copies(7);
            let mut spare = copies.split_off(4);
            let earlier = pair(&copies[0], "earlier");
            let present = pair(&copies[0], "present");
            let before = Choices::first(earlier.each_ref());
            let after = Choices::replacing(present.each_ref(), earlier.each_ref());
            let [leader, renewed, tail, reserve] = copies[0].order();
            let restarted = [leader, tail, reserve];
            let mut run = Rehearsal::with_views(LONG);
            for (seat, copy) in copies.into_iter().enumerate() {
                run.start(seat, copy, if seat == renewed { &after } else { &before });
            }
            // The renewed seat keeps this transaction: A+1 does not use it.
            run.hand_in(&[renewed], &present[0]);
            run.hand_in(&restarted, &earlier[0]);
            run.wait_applied(&ALL, A + 1);
            let kept = run.block(renewed, A + 1);
            assert_eq!(only_transaction(&kept), &earlier[0]);

            // The others come back with the new choices, on new copies that replayed A+1.
            for copy in &mut spare {
                copy.replay(&kept).unwrap();
            }
            for (seat, copy) in restarted.into_iter().zip(spare) {
                run.stop(seat);
                run.start(seat, copy, &after);
            }
            run.hand_in(&restarted, &present[0]);
            finish_second(&run, &ALL, &earlier[0], &present[1]);
            run.finish();
        },
    );
}

/// The control. Two seats prepare the same block and reach no certificate, neither for the block
/// nor for the end of the view. A third one is enough for both blocks.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn two_seats_finish_nothing_and_a_third_is_enough() {
    alone("two_seats_finish_nothing_and_a_third_is_enough", || {
        let mut copies = copies(3);
        let [first, second] = pair(&copies[0], "present");
        let choices = Choices::first([&first, &second]);
        let [leader, third, tail, _] = copies[0].order();
        let copy = copies.pop().unwrap();
        let two = [leader, tail];
        let mut run = Rehearsal::with_views(SHORT);
        for (seat, copy) in two.into_iter().zip(copies) {
            run.start(seat, copy, &choices);
        }
        run.hand_in(&two, &first);
        run.wait("both seats gave up the first view", |run| {
            two.iter().all(|seat| {
                let timeout = first_view(Kind::Timeout, *seat, A + 1);
                run.record(|record| record.sent(timeout)) > 0
            })
        });
        let offered = first_offer(&run);
        let voters = run.record(|record| record.voters(Kind::Prepare, offered));
        assert_eq!(voters, BTreeSet::from(two.map(index)));
        let certified = run.record(|record| record.certificates(None));
        assert!(certified.is_empty(), "{certified:?}");
        assert!(two.iter().all(|seat| run.height(*seat) == A));

        run.start(third, copy, &choices);
        run.hand_in(&[third], &first);
        let three = [leader, third, tail];
        run.wait_applied(&three, A + 1);
        finish_second(&run, &three, &first, &second);
        run.finish();
    });
}
