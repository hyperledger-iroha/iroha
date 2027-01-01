//! Allowance arithmetic, then native claims and advances through the queue.

use super::*;
use crate::{
    queue::Error,
    smartcontracts::isi::sccp::self_claim::bundled_tests::{Fixture, fixture},
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    isi::{InstructionBox, Register},
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::time::TimeSource;
use iroha_sccp::v1::payload::SccpTransferPayloadV1;
use std::num::{NonZeroU32, NonZeroUsize};

const ALICE: SubmissionOrigin =
    SubmissionOrigin::Client(IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1)));
const BOB: SubmissionOrigin =
    SubmissionOrigin::Client(IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 2)));
fn peer(seed: u8) -> SubmissionOrigin {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    SubmissionOrigin::Peer(HashOf::new(&PeerId::new(key.public_key().clone())))
}

/// A queue that tracks two sources with a burst of three updates and two more each second.
fn queue_at(time: &TimeSource) -> Queue {
    Queue::test(
        iroha_config::parameters::actual::Queue {
            sccp_proofs: QueueSccpProofs {
                tracked_sources: NonZeroUsize::new(2).unwrap(),
                verification_rate_per_sec: NonZeroU32::new(2).unwrap(),
                verification_burst: NonZeroU32::new(3).unwrap(),
            },
            ..Default::default()
        },
        time,
    )
}

fn queue() -> Queue {
    queue_at(&TimeSource::new_mock(Duration::default()).1)
}

fn updates(count: u32) -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        ethereum_light_client_updates: count,
        ..SccpVerifierWorkV1::default()
    }
}

/// Whether one attempt of `origin` with `count` updates may start.
fn attempt(queue: &Queue, origin: SubmissionOrigin, count: u32, now: Instant) -> bool {
    let mut charge = ProofCharge::new(origin);
    let result = queue.charge_sccp_proof(&mut charge, &updates(count), now);
    result.is_ok()
}

/// The credit of `origin` as last computed.
fn credit(queue: &Queue, origin: SubmissionOrigin) -> Option<i64> {
    let sources = queue.sccp_proof_ingress.lock();
    let known = sources
        .0
        .iter()
        .find(|known| known.source == origin.source());
    known.map(|known| known.credit)
}

#[test]
fn every_kind_of_work_has_its_price() {
    let none = SccpVerifierWorkV1::default();
    assert_eq!(cost(&none), 50, "no frame is free");
    assert_eq!(cost(&updates(2)), 2_050);
    let attestations = SccpVerifierWorkV1 {
        bls_vote_attestations: 3,
        ..none
    };
    assert_eq!(cost(&attestations), 350);
    let ton = SccpVerifierWorkV1 {
        ed25519_signature_checks: 400,
        ..none
    };
    assert_eq!(cost(&ton), 450);
    let bytes = SccpVerifierWorkV1 {
        proof_bytes: 8 << 20,
        ..none
    };
    assert_eq!(cost(&bytes), 2_098);
    let endless = SccpVerifierWorkV1 {
        proof_bytes: u64::MAX,
        ethereum_light_client_updates: u32::MAX,
        ..none
    };
    assert!(cost(&endless) > cost(&bytes));
}

#[test]
fn a_source_repays_the_work_it_started_before_it_starts_more() {
    let queue = queue();
    let now = Instant::now();
    // The first attempt may be larger than the whole burst: 3,000 - 5,050.
    assert!(attempt(&queue, ALICE, 5, now));
    assert_eq!(credit(&queue, ALICE), Some(-2_050));
    assert!(!attempt(&queue, ALICE, 1, now));
    assert!(
        attempt(&queue, BOB, 1, now),
        "another source is not affected"
    );
    // Two thousandths return each millisecond, and nothing is lost to rounding.
    let paid = now + Duration::from_millis(1_025);
    let unpaid = now + Duration::from_nanos(1_024_999_999);
    assert!(!attempt(&queue, ALICE, 1, unpaid));
    assert!(!attempt(&queue, ALICE, 1, paid), "no debt, but no credit");
    assert!(attempt(&queue, ALICE, 1, paid + Duration::from_millis(1)));
    assert_eq!(credit(&queue, ALICE), Some(2 - 1_050));
    // A long rest gives back the burst and no more.
    assert!(attempt(&queue, ALICE, 0, now + Duration::from_secs(3_600)));
    assert_eq!(credit(&queue, ALICE), Some(3_000 - 50));
    // An earlier clock reading gives nothing back and takes nothing away.
    assert!(attempt(&queue, ALICE, 0, now));
    assert_eq!(credit(&queue, ALICE), Some(3_000 - 100));
}

#[test]
fn a_started_attempt_is_never_refused_half_way() {
    let queue = queue();
    let now = Instant::now();
    let mut charge = ProofCharge::new(ALICE);
    for _ in 0..16 {
        queue
            .charge_sccp_proof(&mut charge, &updates(2), now)
            .expect("the attempt has started");
    }
    assert_eq!(credit(&queue, ALICE), Some(3_000 - 16 * 2_050));
    assert!(!attempt(&queue, ALICE, 0, now));
}

#[test]
fn sources_are_told_apart_and_bounded() {
    let ip = |text: &str| SubmissionSource::client(text.parse().unwrap()).0;
    assert_eq!(SubmissionSource::default().0, SubmissionOrigin::Remote);
    // One IPv6 subscriber holds a /64; an IPv4 address is one source in either notation.
    assert_eq!(
        ip("2001:db8:1:2::1").source(),
        ip("2001:db8:1:2:f::9").source()
    );
    assert_ne!(
        ip("2001:db8:1:2::1").source(),
        ip("2001:db8:1:3::1").source()
    );
    assert_eq!(ip("::ffff:192.0.2.1").source(), ALICE);
    assert_ne!(ALICE.source(), BOB.source());
    assert_eq!(peer(1), peer(1));
    assert_ne!(peer(1), peer(2));

    let queue = queue();
    let now = Instant::now();
    for origin in [ALICE, BOB, ALICE, peer(7)] {
        assert!(attempt(&queue, origin, 0, now));
    }
    assert_eq!(credit(&queue, BOB), None, "the least recently used source");
    assert_eq!(credit(&queue, ALICE), Some(2_900));
    assert_eq!(credit(&queue, peer(7)), Some(2_950));
}

#[test]
fn a_refund_returns_exactly_what_the_attempt_took() {
    let queue = queue();
    let now = Instant::now();
    let mut charge = ProofCharge::new(ALICE);
    queue.refund_sccp_proof(&charge, now);
    assert_eq!(credit(&queue, ALICE), None, "nothing was taken");
    assert!(attempt(&queue, ALICE, 1, now));
    for _ in 0..2 {
        queue
            .charge_sccp_proof(&mut charge, &updates(4), now)
            .unwrap();
    }
    queue.refund_sccp_proof(&charge, now);
    assert_eq!(credit(&queue, ALICE), Some(3_000 - 1_050));
    queue.refund_sccp_proof(&charge, now + Duration::from_secs(3_600));
    assert_eq!(credit(&queue, ALICE), Some(3_000), "never above the burst");
}

#[test]
fn a_refund_for_an_unused_frame_keeps_earlier_verification_charged() {
    let queue = queue();
    let now = Instant::now();
    let mut charge = ProofCharge::new(ALICE);
    for checks in [1, 4] {
        queue
            .charge_sccp_proof(&mut charge, &updates(checks), now)
            .unwrap();
    }
    queue.refund_unused_sccp_frame(&mut charge, now);
    queue.refund_unused_sccp_frame(&mut charge, now);
    assert_eq!(credit(&queue, ALICE), Some(3_000 - 1_050));
    assert_eq!(charge.charged, 1_050);
}

#[test]
fn the_local_keeper_is_not_paced() {
    let queue = queue();
    for _ in 0..8 {
        assert!(attempt(
            &queue,
            SubmissionOrigin::LocalKeeper,
            512,
            Instant::now()
        ));
    }
    assert!(queue.sccp_proof_ingress.lock().0.is_empty());
}

/// Accept `instructions` signed by the key of `seed` as Torii and gossip do.
fn accepted(
    fixture: &Fixture,
    time: &TimeSource,
    key: &KeyPair,
    instructions: Vec<InstructionBox>,
) -> AcceptedTransaction<'static> {
    let state = fixture.chain.state();
    let parameters = state.transaction_admission_parameters();
    AcceptedTransaction::accept_with_time_source(
        fixture.chain.sign(key, instructions, fixture.now),
        state.network_id_ref(),
        parameters.sumeragi().max_clock_drift(),
        parameters.transaction(),
        parameters.require_crypto_policy().unwrap(),
        time,
    )
    .unwrap()
}

#[test]
fn the_queue_paces_native_proofs_by_who_submits_them() {
    let _retirement_pin = crossbeam_epoch::pin();
    let fixture = fixture();
    let state = fixture.chain.state();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(fixture.now));
    let queue = queue_at(&time);
    let advance = |seed| {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        accepted(&fixture, &time, &key, vec![fixture.advance.clone().into()])
    };
    // Its last work lies ahead of the wall clock, so nothing refills meanwhile.
    let later = Instant::now() + Duration::from_secs(3_600);
    assert!(attempt(&queue, ALICE, 512, later));

    let refused = queue
        .push_submission_with_state(advance(0x61), state, None, SubmissionSource(ALICE))
        .unwrap_err();
    assert!(matches!(refused.err, Error::Full), "{:?}", refused.err);
    queue
        .push_submission_with_state(advance(0x61), state, None, SubmissionSource(BOB))
        .expect("the same bytes from a source with credit");
    let after_bob = credit(&queue, BOB).unwrap();
    assert!(after_bob < 3_000, "{after_bob}");
    // A transaction without fee-exempt proofs is not paced.
    let log = iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "paid".to_owned());
    let ordinary = accepted(&fixture, &time, &fixture.key, vec![log.into()]);
    if let Err(refused) =
        queue.push_submission_with_state(ordinary, state, None, SubmissionSource(ALICE))
    {
        assert!(!matches!(refused.err, Error::Full), "{:?}", refused.err);
    }
    // This node's own keeper passes when no other source can.
    assert!(attempt(&queue, SubmissionOrigin::Remote, 512, later));
    assert!(matches!(
        queue
            .push_with_lane_with_state(advance(0x62), state)
            .unwrap_err()
            .err,
        Error::Full
    ));
    queue
        .push_local_keeper_with_state(advance(0x62), state)
        .expect("the local keeper");
    assert_eq!(queue.active_len(), 2);
}

#[test]
fn a_node_paces_the_clients_whose_proofs_it_only_passes_on() {
    let _retirement_pin = crossbeam_epoch::pin();
    let fixture = fixture();
    let state = fixture.chain.state();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(fixture.now));
    let queue = queue_at(&time);
    let advance = || fixture.advance.clone().into();
    let exempt = accepted(&fixture, &time, &fixture.key, vec![advance()]);
    queue
        .charge_forwarded_proofs(SubmissionSource(ALICE), &exempt, state)
        .expect("a source with credit");
    // The receiver takes one update from this node, so the client pays for four.
    let left = credit(&queue, ALICE).unwrap();
    assert!(left <= 3_000 - FORWARDED * UPDATE, "{left}");
    assert_eq!(queue.active_len(), 0, "nothing is queued here");
    // Neither a transaction without proofs nor one that pays for them is charged.
    let log = || {
        InstructionBox::from(iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "paid".to_owned(),
        ))
    };
    for paid in [vec![log()], vec![log(), advance()]] {
        let paid = accepted(&fixture, &time, &fixture.key, paid);
        queue
            .charge_forwarded_proofs(SubmissionSource(BOB), &paid, state)
            .unwrap();
        assert_eq!(credit(&queue, BOB), None);
    }
    // Its last work lies ahead of the wall clock, so nothing refills meanwhile.
    let later = Instant::now() + Duration::from_secs(3_600);
    assert!(attempt(&queue, ALICE, 512, later));
    assert!(matches!(
        queue.charge_forwarded_proofs(SubmissionSource(ALICE), &exempt, state),
        Err(Error::Full)
    ));
    queue
        .charge_forwarded_proofs(SubmissionSource(BOB), &exempt, state)
        .expect("another source is not affected");
}

#[test]
fn a_peer_is_not_charged_for_the_genuine_claims_it_passes_on() {
    let _retirement_pin = crossbeam_epoch::pin();
    let fixture = fixture();
    let state = fixture.chain.state();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(fixture.now));
    // A claimant without an account registers it in the claim (§4.12.4).
    let claimant = AccountId::new(fixture.key.public_key().clone());
    let claim = |submit| {
        let bundle = vec![
            Register::account(Account::new(claimant.clone())).into(),
            fixture.advance.clone().into(),
            submit,
        ];
        accepted(&fixture, &time, &fixture.key, bundle)
    };
    let genuine = claim(fixture.submit.clone().into());
    for (origin, charged) in [(peer(7), false), (ALICE, true)] {
        let queue = queue_at(&time);
        queue
            .push_submission_with_state(genuine.clone(), state, None, SubmissionSource(origin))
            .expect("a genuine claim");
        assert_eq!(credit(&queue, origin).unwrap() < 3_000, charged);
    }
    // A claim that fails, and an advance that anyone could sign again, stay charged.
    let mut payload = SccpTransferPayloadV1::decode(&fixture.submit.payload).unwrap();
    payload.nonce += 1;
    let mut other_payload = fixture.submit.clone();
    other_payload.payload = payload.encode().unwrap();
    let queue = queue_at(&time);
    queue
        .push_submission_with_state(
            claim(other_payload.into()),
            state,
            None,
            SubmissionSource(peer(7)),
        )
        .expect_err("the event does not bind this payload");
    assert!(credit(&queue, peer(7)).unwrap() < 3_000);
    let keeper = KeyPair::from_seed(vec![0x63; 32], Algorithm::Ed25519);
    let advance = accepted(
        &fixture,
        &time,
        &keeper,
        vec![fixture.advance.clone().into()],
    );
    let queue = queue_at(&time);
    queue
        .push_submission_with_state(advance, state, None, SubmissionSource(peer(7)))
        .unwrap();
    assert!(credit(&queue, peer(7)).unwrap() < 3_000);
}

/// A wallet that retries through another node makes two copies of one claim, and each node
/// passes its copy on again and again.
#[test]
fn another_copy_of_a_pending_claim_costs_no_proof_check() {
    let _retirement_pin = crossbeam_epoch::pin();
    let fixture = fixture();
    let state = fixture.chain.state();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(fixture.now));
    let copy = |key: &KeyPair, instructions: Vec<InstructionBox>, earlier: u64| {
        let parameters = state.transaction_admission_parameters();
        AcceptedTransaction::accept_with_time_source(
            fixture.chain.sign(key, instructions, fixture.now - earlier),
            state.network_id_ref(),
            parameters.sumeragi().max_clock_drift(),
            parameters.transaction(),
            parameters.require_crypto_policy().unwrap(),
            &time,
        )
        .unwrap()
    };
    let claimant = AccountId::new(fixture.key.public_key().clone());
    let claim = vec![
        Register::account(Account::new(claimant)).into(),
        fixture.advance.clone().into(),
        fixture.submit.clone().into(),
    ];
    let keeper = KeyPair::from_seed(vec![0x63; 32], Algorithm::Ed25519);
    let advance = vec![fixture.advance.clone().into()];
    for (key, instructions) in [(&fixture.key, claim), (&keeper, advance)] {
        let queue = queue_at(&time);
        queue
            .push_submission_with_state(
                copy(key, instructions.clone(), 0),
                state,
                None,
                SubmissionSource(ALICE),
            )
            .expect("the first copy");
        let refused = queue
            .push_submission_with_state(
                copy(key, instructions, 1),
                state,
                None,
                SubmissionSource(peer(7)),
            )
            .unwrap_err();
        assert!(
            matches!(
                &refused.err,
                Error::NexusFeeAdmissionRejected { reason, .. } if reason.contains("pending")
            ),
            "{:?}",
            refused.err
        );
        assert_eq!(credit(&queue, peer(7)), None, "nothing was checked");
        assert_eq!(queue.active_len(), 1);
    }
}
