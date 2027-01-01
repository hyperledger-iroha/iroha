//! Admission limits of exempt light-client work, over a genuine advance and self-claim.

use super::*;
use crate::{
    queue::{
        EagerAdmissionStateAccess, GossipAdmission, QueueAdmissionStateAccess, SubmissionSource,
    },
    smartcontracts::isi::sccp::{
        admission::classify_from,
        light_clients,
        self_claim::bundled_tests::{Fixture, NETWORK, fixture},
        store,
    },
    state::{State, StateReadOnly, StateView},
    tx::AcceptedTransaction,
};
use iroha_allocation::{AllocationBudget, AllocationReservation};
use iroha_config::parameters::actual::Queue as Config;
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{account::AccountId, isi::InstructionBox, transaction::SignedTransaction};
use iroha_model_base::peer::PeerId;
use iroha_primitives::time::TimeSource;
use std::{
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};

/// Tokens that keep a source from starting anything.
const SHARE: u32 = 8;

fn peer_id(seed: u8) -> PeerId {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    PeerId::new(key.public_key().clone())
}

fn peer(seed: u8) -> SubmissionOrigin {
    SubmissionOrigin::Peer(HashOf::new(&peer_id(seed)))
}

/// The Torii client number `client`.
fn source(client: u32) -> SubmissionSource {
    SubmissionSource::client(IpAddr::V4(Ipv4Addr::from(client)))
}

/// Register the peers of `seeds` in the committed World.
fn register_peers(fixture: &Fixture, seeds: [u8; 2]) {
    fixture.chain.setup_world_at(fixture.now, |stx| {
        for seed in seeds {
            stx.world.peers.push(peer_id(seed));
        }
    });
}

/// A queue at `now_ms` whose light-client bucket no wall-clock time refills: its last
/// observation, which is returned, lies ahead of the clock.
fn queue(now_ms: u64) -> (Queue, Instant) {
    let (_, time) = TimeSource::new_mock(Duration::from_millis(now_ms));
    let queue = Queue::test(Config::default(), &time);
    let ahead = Instant::now() + Duration::from_secs(3_600);
    queue.light_client_ingress.lock().refill(ahead);
    (queue, ahead)
}

fn free(queue: &Queue) -> u64 {
    queue.light_client_ingress.lock().sources.free_ns()
}

fn owe(queue: &Queue, origin: SubmissionOrigin, tokens: u32) {
    queue.light_client_ingress.lock().owe(origin, tokens);
}

/// `instructions` from an authority that is made up from `seed`.
fn from_made_up(
    fixture: &Fixture,
    seed: u8,
    instructions: Vec<InstructionBox>,
) -> SignedTransaction {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    fixture.chain.sign(&key, instructions, fixture.now)
}

fn advance_from(fixture: &Fixture, seed: u8) -> SignedTransaction {
    from_made_up(fixture, seed, vec![fixture.advance.clone().into()])
}

/// The SCCP step of queue admission.
fn classify(
    queue: &Queue,
    view: &StateView<'_>,
    origin: SubmissionOrigin,
    transaction: &SignedTransaction,
) -> Result<SccpAdmissionKeysV1, Error> {
    EagerAdmissionStateAccess::new(view, 2, view.query_ledger_time_ms())
        .with_origin(origin)
        .sccp_exempt_admission(queue, transaction)
        .map(|keys| keys.expect("an exempt transaction has keys"))
}

fn throttled<T>(result: &Result<T, Error>) -> bool {
    matches!(
        result,
        Err(Error::SccpForgeryIngress(
            ForgeryIngressError::LightClientRateLimited
        ))
    )
}

fn accept(
    state: &State,
    transaction: SignedTransaction,
    now_ms: u64,
) -> AcceptedTransaction<'static> {
    let (_, time) = TimeSource::new_mock(Duration::from_millis(now_ms));
    let parameters = state.transaction_admission_parameters();
    AcceptedTransaction::accept_with_time_source(
        transaction,
        state.network_id_ref(),
        parameters.sumeragi().max_clock_drift(),
        parameters.transaction(),
        parameters.require_crypto_policy().unwrap(),
        &time,
    )
    .unwrap()
}

#[test]
fn a_frame_costs_one_token_for_each_signed_step() {
    let work = |updates, attestations, ed25519| SccpVerifierWorkV1 {
        ethereum_light_client_updates: updates,
        bls_vote_attestations: attestations,
        ed25519_signature_checks: ed25519,
        ..SccpVerifierWorkV1::default()
    };
    assert_eq!(tokens(&work(0, 0, 0)), 1, "no frame is free");
    assert_eq!(u64::from(SHARE) * TOKEN_NS, SOURCE_SHARE_NS);
    assert_eq!(tokens(&work(16, 0, 0)), 16);
    assert_eq!(tokens(&work(0, 16, 0)), 16);
    assert_eq!(tokens(&work(0, 0, 1)), 1);
    assert_eq!(tokens(&work(0, 0, 16 * 1_024)), 16);
    assert_eq!(tokens(&work(u32::MAX, u32::MAX, u32::MAX)), u32::MAX);
}

#[test]
fn held_keys_refuse_a_submission_before_its_verification() {
    let fixture = fixture();
    let view = fixture.chain.state().view();
    let (queue, _) = queue(fixture.now);
    let first = advance_from(&fixture, 1);
    let keys = classify(&queue, &view, peer(1), &first).expect("the advance is genuine");
    assert_eq!(free(&queue), BURST_NS - TOKEN_NS, "one verified update");
    queue
        .pending_sccp_exempt
        .lock()
        .claim(first.hash_as_entrypoint(), keys)
        .unwrap();

    // The same authority and network again, from any source. Only the queued claim can refuse
    // this genuine advance here, and it does so before the bucket is asked.
    for origin in [
        peer(1),
        peer(2),
        SubmissionOrigin::Remote,
        SubmissionOrigin::LocalKeeper,
    ] {
        let refused = classify(&queue, &view, origin, &advance_from(&fixture, 1));
        assert!(
            matches!(&refused, Err(Error::NexusFeeAdmissionRejected { reason, .. })
                if reason.contains("pending limit is held")),
            "{origin:?}: {refused:?}"
        );
    }
    assert_eq!(free(&queue), BURST_NS - TOKEN_NS);
    // Another authority has its own pending limit.
    classify(&queue, &view, peer(2), &advance_from(&fixture, 2)).unwrap();
}

#[test]
fn made_up_authorities_share_the_limit_of_their_source_and_can_retry() {
    let fixture = fixture();
    let view = fixture.chain.state().view();
    let (queue, ahead) = queue(fixture.now);
    // The source has used its share. New authorities do not give it more.
    owe(&queue, peer(1), SHARE);
    for seed in 1..=3 {
        let refused = classify(&queue, &view, peer(1), &advance_from(&fixture, seed));
        assert!(throttled(&refused), "{seed}: {refused:?}");
    }
    assert_eq!(free(&queue), BURST_NS - SOURCE_SHARE_NS, "nothing was run");

    // The same advance from an honest peer, from Torii and from the node's own keeper.
    for origin in [
        peer(2),
        SubmissionOrigin::Remote,
        SubmissionOrigin::LocalKeeper,
    ] {
        classify(&queue, &view, origin, &advance_from(&fixture, 4))
            .unwrap_or_else(|error| panic!("{origin:?}: {error}"));
    }
    assert_eq!(
        free(&queue),
        BURST_NS - SOURCE_SHARE_NS - 2 * TOKEN_NS,
        "the node's own keeper takes no token"
    );

    // Three sources repay in equal parts, so the refused bytes pass after a short time.
    let later = ahead + Duration::from_nanos(4 * TOKEN_NS);
    queue.light_client_ingress.lock().refill(later);
    classify(&queue, &view, peer(1), &advance_from(&fixture, 1)).expect("a refusal is no verdict");
}

#[test]
fn a_self_claim_pays_for_every_bundled_frame_but_starts_only_once() {
    let fixture = fixture();
    let view = fixture.chain.state().view();
    let bundle = fixture.chain.sign(
        &fixture.key,
        [
            fixture.advance.clone().into(),
            fixture.submit.clone().into(),
        ],
        fixture.now,
    );
    let (queue, _) = queue(fixture.now);
    owe(&queue, peer(1), SHARE);
    let refused = classify(&queue, &view, peer(1), &bundle);
    assert!(throttled(&refused), "{refused:?}");
    assert_eq!(free(&queue), BURST_NS - SOURCE_SHARE_NS);

    // The first frame uses up the share of the second source. The claim still finishes.
    owe(&queue, peer(2), SHARE - 1);
    classify(&queue, &view, peer(2), &bundle).expect("the bundle is genuine");
    assert_eq!(
        free(&queue),
        BURST_NS - 2 * SOURCE_SHARE_NS - TOKEN_NS,
        "the advance and the proof cost one token each"
    );
    assert!(throttled(&classify(&queue, &view, peer(2), &bundle)));
}

#[test]
fn a_flood_delays_neither_the_local_keeper_nor_the_gossip_of_another_peer() {
    let fixture = fixture();
    register_peers(&fixture, [1, 2]);
    let state = fixture.chain.state();
    let (queue, _) = queue(fixture.now);
    owe(&queue, SubmissionOrigin::Remote, SHARE);
    owe(&queue, peer(1), SHARE);
    let accepted = |seed| accept(state, advance_from(&fixture, seed), fixture.now);

    let refused = queue
        .push_with_lane_with_state(accepted(1), state)
        .map_err(|failure| failure.err);
    assert!(throttled(&refused), "{refused:?}");
    queue
        .push_local_keeper_with_state(accepted(1), state)
        .expect("the node's own keeper does not wait behind remote submissions");

    // Gossip counts against the registered peer that produced it.
    let deliver = |seed, peer: &PeerId| {
        queue
            .with_ingress_admission(state, 3, |admission| {
                admission.attribute_gossip_to(peer);
                let transaction = accepted(seed);
                let plan = admission.route_plan(&transaction).unwrap();
                match admission.admit_gossip(transaction, &plan, None) {
                    GossipAdmission::Pushed(pushed) => pushed.map_err(|failure| failure.err),
                    other => panic!("the plan is the queue's own: {other:?}"),
                }
            })
            .unwrap()
    };
    let refused = deliver(2, &peer_id(1));
    assert!(throttled(&refused), "{refused:?}");
    // A made-up peer brings no allowance of its own: it shares the one of all remote sources.
    let refused = deliver(2, &peer_id(3));
    assert!(throttled(&refused), "{refused:?}");
    deliver(2, &peer_id(2)).expect("another peer delivers the same advance");

    // The same rule holds if no shared admission can start and each input is admitted alone.
    let deliver_alone = |peer: Option<&PeerId>| {
        let transaction = accepted(3);
        let plan = queue.route_plan_with_state(&transaction, state).unwrap();
        match queue.admit_gossip_with_state(transaction, state, &plan, peer) {
            GossipAdmission::Pushed(pushed) => pushed.map_err(|failure| failure.err),
            other => panic!("the plan is the queue's own: {other:?}"),
        }
    };
    for busy in [None, Some(&peer_id(1)), Some(&peer_id(3))] {
        let refused = deliver_alone(busy);
        assert!(throttled(&refused), "{busy:?}: {refused:?}");
    }
    deliver_alone(Some(&peer_id(2))).expect("the peer's own allowance pays");
    assert_eq!(queue.active_len(), 3);
    assert_eq!(queue.pending_sccp_exempt.lock().len(), 3);
}

#[test]
fn a_flood_of_one_client_does_not_keep_out_another_client() {
    let fixture = fixture();
    let state = fixture.chain.state();
    let (queue, _) = queue(fixture.now);
    // The first address has started far more than a burst.
    owe(&queue, source(1).0, 1_000);
    let accepted = |seed| accept(state, advance_from(&fixture, seed), fixture.now);

    let submit = |seed, source| {
        queue
            .push_submission_with_state(accepted(seed), state, None, source)
            .map_err(|failure| failure.err)
    };
    for seed in 1..=3 {
        let refused = submit(seed, source(1));
        assert!(throttled(&refused), "{seed}: {refused:?}");
    }
    submit(4, source(2)).expect("another client submits one advance");

    // The same in a shared admission, which takes each transaction for its own client.
    let batch = queue
        .with_ingress_admission(state, 4, |admission| {
            [(5, source(1)), (6, source(3))].map(|(seed, source)| {
                let transaction = accepted(seed);
                let plan = admission.route_plan(&transaction).unwrap();
                admission.attribute_submissions_to(source);
                admission
                    .push(transaction, plan)
                    .map_err(|failure| failure.err)
            })
        })
        .unwrap();
    assert!(throttled(&batch[0]), "{batch:?}");
    assert!(batch[1].is_ok(), "{batch:?}");

    // And one claim. The gossip of a peer and what it forwards use separate allowances.
    let view = state.view();
    let bundle = fixture.chain.sign(
        &fixture.key,
        [
            fixture.advance.clone().into(),
            fixture.submit.clone().into(),
        ],
        fixture.now,
    );
    assert!(throttled(&classify(&queue, &view, source(1).0, &bundle)));
    classify(&queue, &view, source(4).0, &bundle).expect("another client submits one claim");
    let forwarder = SubmissionSource::forwarder(&peer_id(1)).0;
    owe(&queue, forwarder, SHARE);
    assert!(throttled(&classify(&queue, &view, forwarder, &bundle)));
    classify(&queue, &view, peer(1), &bundle).expect("the gossip of the same peer");
}

#[test]
fn all_clients_together_share_one_limit_and_one_bounded_table() {
    let now = Instant::now();
    let empty = || LightClientBucket {
        sources: PairingBucket::full(now),
        clients: Debts::none(),
    };
    let start = |bucket: &mut LightClientBucket, client: u32, tokens: u32| {
        let origin = source(client).0;
        let started = bucket.may_start(origin);
        if started {
            bucket.owe(origin, tokens);
        }
        started
    };

    // However many addresses submit at once, 32 small submissions or four large ones start.
    let mut large = empty();
    let started = (0..10_000).filter(|client| start(&mut large, *client, 16));
    assert_eq!(started.count(), 4);
    let mut small = empty();
    let started = (0..10_000).filter(|client| start(&mut small, *client, 1));
    assert_eq!(started.count(), 32);
    assert_eq!(small.clients.amounts().count(), 32);

    // A peer starts all the same, and gets half of the time and not one part in 33.
    assert!(small.may_start(peer(1)));
    small.owe(peer(1), SHARE);
    small.refill(now + Duration::from_secs(1));
    assert_eq!(small.sources.owed_by(&peer(1)), 4 * TOKEN_NS);

    // A minute of new addresses gets the rate of the bucket and what four of them may owe.
    let mut bucket = empty();
    let mut client = 0;
    let mut work = 0;
    for tick in 0..600_u32 {
        bucket.refill(now + tick * Duration::from_millis(100));
        for _ in 0..100 {
            client += 1;
            if start(&mut bucket, client, 16) {
                work += 16;
            }
        }
        assert!(bucket.clients.amounts().count() <= 32);
        assert_eq!(
            bucket.clients.amounts().sum::<u64>(),
            bucket.sources.owed_by(&SubmissionOrigin::Remote)
        );
    }
    assert!(
        (8 * 59..=8 * 60 + 4 * (16 + SHARE)).contains(&work),
        "{work}"
    );
}

#[test]
fn a_running_claim_finishes_although_other_clients_filled_the_table() {
    let now = Instant::now();
    let mut bucket = LightClientBucket {
        sources: PairingBucket::full(now),
        clients: Debts::none(),
    };
    // The first frame of a claim is repaid while it is verified, and 32 others start meanwhile.
    let claimant = source(0).0;
    bucket.owe(claimant, 1);
    bucket.refill(now + Duration::from_nanos(TOKEN_NS));
    assert_eq!(bucket.clients.amounts().count(), 0);
    for client in 1..=32 {
        assert!(bucket.may_start(source(client).0));
        bucket.owe(source(client).0, 1);
    }
    assert!(!bucket.may_start(claimant));

    // The next frame of the claim does not ask again. Its cost still counts for all clients.
    bucket.owe(claimant, 1);
    assert_eq!(bucket.clients.amounts().count(), 33);
    assert_eq!(
        bucket.sources.owed_by(&SubmissionOrigin::Remote),
        33 * TOKEN_NS
    );
    assert!(!bucket.may_start(source(33).0));
    bucket.refill(now + Duration::from_nanos(34 * TOKEN_NS));
    assert_eq!(bucket.clients.amounts().count(), 0, "paid debts leave");
}

#[test]
fn a_refund_takes_back_no_more_than_its_charge_still_owes() {
    let now = Instant::now();
    let mut bucket = LightClientBucket {
        sources: PairingBucket::full(now),
        clients: Debts::none(),
    };
    let (client, other) = (source(1).0, source(2).0);
    let owed = |bucket: &LightClientBucket| {
        (
            bucket.clients.of(&client) / TOKEN_NS,
            bucket.clients.of(&other) / TOKEN_NS,
            bucket.sources.owed_by(&SubmissionOrigin::Remote) / TOKEN_NS,
            bucket.sources.owed_by(&peer(1)) / TOKEN_NS,
        )
    };
    bucket.owe(client, 3);
    bucket.owe(other, 2);
    bucket.owe(client, 16);
    assert!(!bucket.may_start(client));
    bucket.refund(client, 16);
    assert_eq!(owed(&bucket), (3, 2, 5, 0), "earlier work stays charged");
    assert!(bucket.may_start(client));
    bucket.owe(peer(1), 16);
    bucket.refund(peer(1), 16);
    assert_eq!(owed(&bucket), (3, 2, 5, 0));

    // One second repays eight tokens. A refund does not turn them into credit for later work.
    bucket.owe(client, 16);
    bucket.refill(now + Duration::from_secs(1));
    assert_eq!(owed(&bucket), (13, 0, 13, 0));
    bucket.refund(client, 16);
    assert_eq!(owed(&bucket), (0, 0, 0, 0));
    bucket.owe(client, 1);
    assert_eq!(owed(&bucket), (1, 0, 1, 0));
}

/// The limits of a submission to a node whose memory runs short once the verification of a frame
/// was let through.
struct ShortOfMemory<'queue> {
    limits: LightClientAdmission<'queue>,
    pool: AllocationBudget,
    /// Frames that still find enough memory.
    good_frames: usize,
    /// Bytes that are left for the next frame.
    left: usize,
    occupied: Option<AllocationReservation>,
}

impl LightClientIngress for ShortOfMemory<'_> {
    fn claim(&mut self, keys: &SccpAdmissionKeysV1) -> Result<(), SccpAdmissionRejectV1> {
        self.limits.claim(keys)
    }

    fn verify(&mut self, work: &SccpVerifierWorkV1) -> Result<(), SccpAdmissionRejectV1> {
        self.limits.verify(work)?;
        if self.good_frames > 0 {
            self.good_frames -= 1;
            return Ok(());
        }
        let free = self.pool.limit_bytes() - self.pool.reserved_bytes();
        self.occupied = Some(self.pool.try_reserve_bytes(free - self.left).unwrap());
        Ok(())
    }

    fn unused(&mut self) {
        self.limits.unused();
    }
}

#[test]
fn a_frame_costs_nothing_if_memory_ran_out_before_its_verification() {
    // As in `self_claim::bundled_tests`: nothing else may give memory back to the pool while
    // this test keeps it full, neither retired cells nor the worker of the chain.
    let _retirement_pin = crossbeam_epoch::pin();
    let fixture = fixture();
    let (queue, _) = queue(fixture.now);
    let advance = advance_from(&fixture, 1);
    let bundle = fixture.chain.sign(
        &fixture.key,
        [
            fixture.advance.clone().into(),
            fixture.submit.clone().into(),
        ],
        fixture.now,
    );
    let state = Arc::clone(fixture.chain.state());
    drop(fixture);
    let view = state.view();
    let refuse = |origin, transaction: &SignedTransaction, good_frames, left| {
        let mut proof = ProofCharge::new(origin);
        let mut ingress = ShortOfMemory {
            limits: LightClientAdmission::new(&queue, &mut proof),
            pool: view.execution_budget(),
            good_frames,
            left,
            occupied: None,
        };
        let refused = classify_from(view.world(), &view, 2, transaction, &mut ingress)
            .expect_err("the node has no memory for the verification");
        assert!(refused.deferred.is_some(), "{refused}");
        assert!(ingress.limits.into_refusal().is_none());
    };
    let owed = |origin| queue.light_client_ingress.lock().sources.owed_by(&origin);

    // The verifier did not even start, so only the earlier debt of the source is left.
    owe(&queue, peer(1), 1);
    refuse(peer(1), &advance, 0, 0);
    assert_eq!(owed(peer(1)), TOKEN_NS);
    owe(&queue, source(1).0, 1);
    refuse(source(1).0, &advance, 0, 0);
    assert_eq!(owed(SubmissionOrigin::Remote), TOKEN_NS);
    refuse(SubmissionOrigin::LocalKeeper, &advance, 0, 0);

    // There is room for the rows of the result, but not for the 512 keys that sign the update.
    // By then the verifier has checked the next committee, so the charge stays.
    refuse(peer(2), &advance, 0, 8 * 1_024);
    assert_eq!(owed(peer(2)), TOKEN_NS);

    // The bundled advance was verified. Only the proof after it costs nothing.
    refuse(peer(3), &bundle, 1, 0);
    assert_eq!(owed(peer(3)), TOKEN_NS);
    classify(&queue, &view, peer(3), &bundle).expect("the same bytes pass with enough memory");
    assert_eq!(owed(peer(3)), 3 * TOKEN_NS);
}

#[test]
fn block_execution_never_asks_the_admission_limits() {
    let fixture = fixture();
    let state = fixture.chain.state();
    let (queue, _) = queue(fixture.now);
    owe(&queue, SubmissionOrigin::Remote, SHARE);
    let transaction = advance_from(&fixture, 9);
    {
        let view = state.view();
        assert!(
            throttled(&classify(
                &queue,
                &view,
                SubmissionOrigin::Remote,
                &transaction
            )),
            "the source has used its share"
        );
    }
    // A block that carries the refused advance executes it, on this node as on every other.
    let head = |state: &State| {
        store::light_clients::get(state.view().world(), &NETWORK)
            .unwrap()
            .state_hash
    };
    let before = head(state);
    fixture.chain.setup_world_at(fixture.now, |stx| {
        light_clients::execute_advance(
            &fixture.advance,
            &AccountId::new(fixture.key.public_key().clone()),
            stx,
        )
        .expect("block execution has no admission limit");
    });
    assert_ne!(head(state), before);
}
