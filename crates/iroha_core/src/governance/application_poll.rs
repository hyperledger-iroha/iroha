//! Non-binding application polls. Native state lives under a reserved namespace.
//! Enrollment is account-authenticated. Only a proof can add a public ballot.
//! No ballot here can produce a Parliament result, transfer or callback.
use super::parliament_anonymous::ballot_input::{
    BallotInputErrorV1 as Failure, BallotInputOutcomeV1 as Outcome,
};
use crate::state::{StateTransaction, WorldReadOnly};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::anonymous_ballot::{
        AnonymousBallotEnvelopeV1 as Envelope, AnonymousBallotRejectionV1 as Reject,
        BallotScopeV1 as Scope, NullifierV1,
    },
    isi::error::InstructionExecutionError,
};
use iroha_model_base::state_path::StatePath;
use iroha_parliament_ballot::{
    application::{self, Error as ProofError},
    ballot::{BlockInvalidReasonV1 as Invalid, VerificationUnavailableV1 as Local},
};
use mv::storage::StorageReadOnly;
use sha2::{Digest, Sha256};

mod history;
pub(crate) mod mldsa;
pub use history::project_page;

fn threshold(world: &impl WorldReadOnly) -> Result<bool, ()> {
    crate::runtime::catalog::single_rebind::threshold_poll_owner(world.runtime_selection())
        .map_err(|_| ())
}

/// Admission and execution use the same work policy for the signed owner.
pub(crate) fn required_stamp(world: &impl WorldReadOnly) -> Result<u32, ()> {
    Ok(if threshold(world)? {
        u32::from(history::STAMP_BITS)
    } else {
        application::STAMP_BITS
    })
}

/// Self-only SetKeyValue selector for the public enrollment transaction.
pub(crate) const ENROLL: &str = "app_poll_register_v1";
// Raw programs cannot write under sc/. A scoped caller always has a
// 64-hex contract owner segment, so no deployed contract can own these keys.
const PREFIX: &str = "sc/application_poll_v1/";
const LIMIT: usize = 100;
const MAX_STORED_POLL_BYTES: usize = 128 * 1024;
pub(crate) const CONTEXT_BYTES: u64 = 128 * LIMIT as u64 + 64;
type Id = [u8; 32];
type Seat = (Id, [u8; 128]);
type Entry = ([u8; 128], u8, Id);
type Stored = ((u64, u64), Vec<Seat>, Vec<Entry>, [u8; 3]);

pub(crate) fn selected(world: &impl WorldReadOnly) -> bool {
    crate::runtime::application_polls_enabled(world.runtime_selection()).unwrap_or(false)
}

fn available(world: &impl WorldReadOnly) -> bool {
    selected(world) && crate::tx::anonymous_ballot_entrypoint_installed(world)
}

fn key(session: &Id) -> StatePath {
    format!("{PREFIX}{}", hex::encode(session))
        .parse()
        .expect("bounded native key")
}
pub(crate) fn scope_key(scope: &Scope) -> StatePath {
    key(scope.as_bytes()[..32]
        .try_into()
        .expect("fixed application session"))
}
fn proof_key(session: &Id, digest: &Id) -> StatePath {
    format!("{PREFIX}{}/{}", hex::encode(session), hex::encode(digest))
        .parse()
        .expect("bounded native key")
}
fn digest(parts: &[&[u8]]) -> Id {
    let mut h = Sha256::new();
    for part in parts {
        h.update(part);
    }
    h.finalize().into()
}

pub(crate) struct Poll {
    session: Id,
    opens: u64,
    closes: u64,
    seats: Vec<Seat>,
    entries: Vec<Entry>,
    counts: [u8; 3],
}

impl Poll {
    fn decode(session: Id, bytes: &[u8]) -> Result<Self, ()> {
        if bytes.len() > MAX_STORED_POLL_BYTES {
            return Err(());
        }
        let ((opens, closes), seats, entries, counts): Stored =
            norito::decode_canonical(bytes).map_err(|_| ())?;
        if opens >= closes
            || seats.is_empty()
            || seats.len() > LIMIT
            || entries.len() > seats.len()
            || !seats.windows(2).all(|w| w[0].1 < w[1].1)
            || seats[0].1 == [0; 128]
            || seats
                .iter()
                .map(|s| s.0)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != seats.len()
            || !entries.windows(2).all(|w| w[0].0 < w[1].0)
        {
            return Err(());
        }
        let mut actual = [0u8; 3];
        for (_, choice, _) in &entries {
            *actual.get_mut(usize::from(*choice)).ok_or(())? += 1;
        }
        if actual != counts {
            return Err(());
        }
        Ok(Self {
            session,
            opens,
            closes,
            seats,
            entries,
            counts,
        })
    }
    fn encode(&self) -> Result<Vec<u8>, ()> {
        norito::encode_canonical(&(
            (self.opens, self.closes),
            self.seats.clone(),
            self.entries.clone(),
            self.counts,
        ))
        .map_err(|_| ())
    }
    fn list(&self) -> Vec<[u8; 128]> {
        self.seats.iter().map(|seat| seat.1).collect()
    }
    fn id(&self) -> Id {
        digest(&[
            b"uranai.taira.sealed.v1",
            &self.session,
            self.list().as_flattened(),
        ])
    }
    pub(crate) fn open(&self, now: u64) -> bool {
        self.seats.len() >= 3 && (self.opens..self.closes).contains(&now)
    }
    pub(crate) fn decided(&self, nf: &NullifierV1, now: u64) -> bool {
        now >= self.closes
            || self
                .entries
                .binary_search_by_key(nf.as_bytes(), |entry| entry.0)
                .is_ok()
    }
    fn register(
        &mut self,
        now: u64,
        authority: Id,
        commitment: [u8; 128],
    ) -> Result<(), &'static str> {
        if now >= self.opens || self.opens >= self.closes || !self.entries.is_empty() {
            return Err("application poll enrollment closed");
        }
        if self.seats.len() >= LIMIT
            || commitment == [0; 128]
            || self
                .seats
                .iter()
                .any(|s| s.0 == authority || s.1 == commitment)
        {
            return Err("invalid, repeated or excess application poll enrollment");
        }
        self.seats.push((authority, commitment));
        self.seats.sort_unstable_by_key(|seat| seat.1);
        Ok(())
    }
    pub(crate) fn verify(&self, envelope: &Envelope) -> Result<(), ProofError> {
        application::verify(&self.session, &self.id(), &self.list(), envelope)
    }
}

/// Whether a public submission names a sealed application board on the
/// threshold foundation. Parliament retains precedence on any scope collision.
/// The caller must still admit the complete ballot through the normal queue.
pub fn is_threshold_ballot(world: &impl WorldReadOnly, scope: &Scope) -> bool {
    threshold(world) == Ok(true)
        && world.parliament_anonymous_boards().get(scope).is_none()
        && matches!(lookup(world, scope), Ok(Some(_)))
}

/// A poll never supplants a Parliament scope. The caller always checks the
/// dedicated Parliament table first. A corrupt board is a local refusal.
pub(crate) fn lookup(world: &impl WorldReadOnly, scope: &Scope) -> Result<Option<Poll>, ()> {
    if !available(world) {
        return Ok(None);
    }
    let session: Id = scope.as_bytes()[..32].try_into().map_err(|_| ())?;
    let Some(bytes) = world.smart_contract_state().get(&key(&session)) else {
        return Ok(None);
    };
    let poll = Poll::decode(session, bytes)?;
    Ok((poll.seats.len() >= 3 && poll.id()[..] == scope.as_bytes()[32..]).then_some(poll))
}

fn registration(network: &NetworkId, payload: &[u8; 208]) -> (Id, u64, u64, [u8; 128]) {
    let session = digest(&[b"iroha.app.poll.v1", network.as_bytes(), &payload[..80]]);
    let opens = u64::from_be_bytes(payload[64..72].try_into().expect("fixed opening"));
    let closes = u64::from_be_bytes(payload[72..80].try_into().expect("fixed closing"));
    (
        session,
        opens,
        closes,
        payload[80..].try_into().expect("fixed commitment"),
    )
}

pub(crate) fn enroll(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    target: &AccountId,
    value: &str,
) -> Result<(), InstructionExecutionError> {
    let reject =
        |reason: &'static str| InstructionExecutionError::InvariantViolation(reason.into());
    if authority != target || !available(&tx.world) {
        return Err(reject(
            "application poll requires its signer and the anonymous ballot service",
        ));
    }
    if mldsa::required(&tx.world).map_err(|()| reject("invalid application poll owner"))?
        && (!std::mem::take(&mut tx.direct_mldsa_poll_enrollment) || !mldsa::eligible_schedule(tx))
    {
        return Err(reject(
            "poll requires direct ML-DSA-65 enrollment and consensus",
        ));
    }
    let mut payload = [0; 208];
    if value.len() != 416
        || value.bytes().any(|b| b.is_ascii_uppercase())
        || hex::decode_to_slice(value, &mut payload).is_err()
    {
        return Err(reject("invalid application poll enrollment"));
    }
    let (session, opens, closes, commitment) = registration(&tx.network_id, &payload);
    if threshold(&tx.world).map_err(|()| reject("invalid poll foundation"))?
        && !history::valid_window(tx.block_unix_timestamp_ms(), opens, closes)
    {
        return Err(reject(
            "application poll outside registration or duration limits",
        ));
    }
    let path = key(&session);
    let mut poll = match tx.world.smart_contract_state.get(&path) {
        Some(bytes) => {
            Poll::decode(session, bytes).map_err(|()| reject("invalid application poll state"))?
        }
        None => Poll {
            session,
            opens,
            closes,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        },
    };
    poll.register(
        tx.block_unix_timestamp_ms(),
        digest(&[authority.id_bytes().as_bytes()]),
        commitment,
    )
    .map_err(reject)?;
    tx.world.smart_contract_state.insert(
        path,
        poll.encode()
            .map_err(|()| reject("application poll encoding failed"))?,
    );
    Ok(())
}

fn refusal() -> Failure {
    Failure::Unavailable(Local::ScopeLookup)
}
fn classify(error: ProofError) -> Failure {
    match error {
        ProofError::Invalid(reason) => Failure::BlockInvalid(reason),
        ProofError::Local(reason) => Failure::Unavailable(reason),
    }
}

/// Re-run all checks inside the block journal. No mempool verdict is trusted.
pub(crate) fn execute(
    tx: &mut StateTransaction<'_, '_>,
    envelope: &Envelope,
    input_index: u32,
) -> Result<Outcome, Failure> {
    let ballot = &envelope.ballot;
    let mut poll = lookup(&tx.world, &ballot.scope)
        .map_err(|()| refusal())?
        .ok_or(Failure::BlockInvalid(Invalid::UnknownScope))?;
    if mldsa::required(&tx.world).map_err(|()| refusal())? && !mldsa::eligible_schedule(tx) {
        return Err(Failure::BlockInvalid(Invalid::UnknownScope));
    }
    let (_, work) = application::precheck(&tx.network_id, envelope).map_err(classify)?;
    if work < required_stamp(&tx.world).map_err(|()| refusal())? {
        return Err(Failure::BlockInvalid(Invalid::InsufficientStamp));
    }
    poll.verify(envelope).map_err(classify)?;
    let now = tx.block_unix_timestamp_ms();
    if !poll.open(now) {
        return Ok(Outcome::Rejected(Reject::OutsideCastingWindow));
    }
    if poll.decided(&ballot.nullifier, now) {
        return Ok(Outcome::Rejected(Reject::DuplicateNullifier));
    }
    if poll.entries.len() >= poll.seats.len() {
        return Err(Failure::BlockInvalid(Invalid::ProofRejected));
    }
    let choice = ballot.vote.proof_code();
    let frame = envelope.encode_canonical_bounded().map_err(|_| refusal())?;
    let (hash, evidence) = if threshold(&tx.world).map_err(|()| refusal())? {
        let location =
            norito::encode_canonical(&(tx.block_height(), input_index)).map_err(|_| refusal())?;
        (digest(&[&frame]), location)
    } else {
        // Preserve the historical v1 record digest and storage layout.
        (
            digest(&[
                &[choice],
                ballot.nullifier.as_bytes(),
                ballot.auth_v.as_bytes(),
                ballot.proof.as_bytes(),
            ]),
            frame,
        )
    };
    poll.entries
        .push((*ballot.nullifier.as_bytes(), choice, hash));
    poll.entries.sort_unstable_by_key(|row| row.0);
    poll.counts[usize::from(choice)] += 1;
    let stored = poll.encode().map_err(|()| refusal())?;
    tx.world
        .smart_contract_state
        .insert(proof_key(&poll.session, &hash), evidence);
    tx.world
        .smart_contract_state
        .insert(key(&poll.session), stored);
    Ok(Outcome::Accepted)
}

/// Public poll at a committed state cut, with no account or receipt filter.
/// The threshold owner exposes proof frames separately through [`project_page`].
/// # Errors
/// Refuses an unavailable service, corrupt record or missing proof.
pub fn project(
    world: &impl WorldReadOnly,
    session: Id,
    now: u64,
    height: u64,
) -> Result<norito::json::Value, &'static str> {
    if !available(world) {
        return Err("anonymous ballot service unavailable");
    }
    use norito::json::{Map, Value};
    let mut result = Map::new();
    result.insert("version".into(), Value::from(1_u64));
    result.insert("session".into(), Value::String(hex::encode(session)));
    result.insert("height".into(), Value::from(height));
    result.insert("time_ms".into(), Value::from(now));
    let Some(bytes) = world.smart_contract_state().get(&key(&session)) else {
        result.insert("poll".into(), Value::Null);
        return Ok(Value::Object(result));
    };
    let poll = Poll::decode(session, bytes).map_err(|()| "corrupt application poll")?;
    if threshold(world).map_err(|()| "invalid poll foundation")? {
        result.insert("poll".into(), history::summary(world, &poll, height)?);
        return Ok(Value::Object(result));
    }
    let seats: Vec<_> = poll
        .seats
        .iter()
        .map(|seat| Value::String(hex::encode(seat.1)))
        .collect();
    let mut records = Vec::with_capacity(poll.entries.len());
    for (nullifier, choice, hash) in &poll.entries {
        let frame = world
            .smart_contract_state()
            .get(&proof_key(&session, hash))
            .ok_or("missing application proof")?;
        let ballot = Envelope::decode_canonical_bounded(frame)
            .map_err(|_| "invalid application proof frame")?
            .ballot;
        let record = [
            &[*choice][..],
            ballot.nullifier.as_bytes(),
            ballot.auth_v.as_bytes(),
            ballot.proof.as_bytes(),
        ]
        .concat();
        if ballot.nullifier.as_bytes() != nullifier
            || ballot.vote.proof_code() != *choice
            || digest(&[&record]) != *hash
        {
            return Err("application proof disagrees with its record");
        }
        records.push(Value::String(hex::encode(record)));
    }
    let mut body = Map::new();
    body.insert("opens_ms".into(), Value::from(poll.opens));
    body.insert("closes_ms".into(), Value::from(poll.closes));
    body.insert("commitments".into(), Value::Array(seats));
    body.insert(
        "counts".into(),
        Value::Array(poll.counts.map(|n| Value::from(u64::from(n))).to_vec()),
    );
    body.insert("records".into(), Value::Array(records));
    result.insert("poll".into(), Value::Object(body));
    Ok(Value::Object(result))
}

#[cfg(test)]
#[cfg(all(feature = "xmss-finality", feature = "iroha-core-tests"))]
mod interop;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_ballot_is_accepted_once_and_publicly_replayable() {
        use crate::{
            governance::parliament_anonymous::ballot_input::execute_ballot_input,
            queue::Queue,
            runtime::{
                activate_additions_for_testing,
                catalog::additions::{APPLICATION_POLLS, PARLIAMENT_ANONYMOUS},
            },
            smartcontracts::Execute,
            state::{State, World},
            tx::AcceptedTransaction,
        };
        use iroha_data_model::{
            block::{BlockHeader, consensus::SumeragiRootScope},
            isi::SetKeyValue,
            transaction::TransactionEntrypoint,
        };
        use iroha_model_base::chain::ChainId;
        use iroha_primitives::{json::Json, time::TimeSource};
        use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID};
        use std::{borrow::Cow, num::NonZeroUsize, sync::Arc, time::Duration};
        let (seats, frame) = application::application_fixture_v1();
        let envelope = frame.envelope().unwrap();
        let world = World::new();
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        assert!(!selected(&world.view()));
        activate_additions_for_testing(&world, APPLICATION_POLLS.module).unwrap();
        let mut global = world.block();
        global
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                SumeragiRootScope::Global,
            ))
            .expect("select the global root");
        global.commit();
        let state = State::new_with_chain_and_network_id_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("application-poll-tests"),
            envelope.network_id,
        );
        let header =
            |height: u64, now| BlockHeader::new(height.try_into().unwrap(), None, None, now, 0);
        let mut enrollment = state.block(header(5, 1_699_999));
        for (seat, who) in seats.iter().zip([&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID]) {
            let mut tx = enrollment.try_transaction().unwrap();
            let payload = [
                &[11; 32][..],
                &[12; 32],
                &1_700_000_u64.to_be_bytes(),
                &1_900_000_u64.to_be_bytes(),
                seat,
            ]
            .concat();
            let instruction = SetKeyValue::account(
                who.clone(),
                ENROLL.parse().unwrap(),
                Json::new(hex::encode(payload)),
            );
            instruction.execute(who, &mut tx).unwrap();
            tx.apply();
        }
        enrollment.commit_world_overlay_for_testing().unwrap();
        // Admission must find the application board even though Parliament
        // contains no election, and offer it under the shared block budget.
        let (_, clock) = TimeSource::new_mock(Duration::from_millis(1_700_000));
        let queue = Arc::new(Queue::test(Default::default(), &clock));
        let input = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
            TransactionEntrypoint::AnonymousBallot(frame.clone()),
        ));
        queue
            .push(input, state.view())
            .expect("admit the application vote");
        let offered = queue
            .bounded_pending_inputs(&state.view(), NonZeroUsize::new(8).unwrap())
            .expect("healthy queue");
        assert_eq!(offered.len(), 1);
        drop(offered);
        drop(queue);
        let mut voting = state.block(header(6, 1_700_000));
        let mut tx = voting.try_transaction().unwrap();
        assert_eq!(
            execute_ballot_input(&mut tx, &frame, 0),
            Ok(Outcome::Accepted)
        );
        tx.apply();
        let mut duplicate = voting.try_transaction().unwrap();
        assert_eq!(
            execute_ballot_input(&mut duplicate, &frame, 1),
            Ok(Outcome::Rejected(Reject::DuplicateNullifier))
        );
        drop(duplicate);
        voting.commit_world_overlay_for_testing().unwrap();
        let mut closed = state.block(header(7, 1_900_000));
        let mut tx = closed.try_transaction().unwrap();
        let poll = lookup(&tx.world, &envelope.ballot.scope).unwrap().unwrap();
        assert_eq!(poll.counts, [0, 1, 0]);
        assert_eq!(poll.entries.len(), 1);
        assert_eq!(
            execute_ballot_input(&mut tx, &frame, 0),
            Ok(Outcome::Rejected(Reject::OutsideCastingWindow))
        );
        let snapshot = project(&tx.world, poll.session, 1_900_000, 7).unwrap();
        let text = norito::json::to_string(&snapshot).unwrap();
        assert!(text.contains(r#""counts":[0,1,0]"#));
        assert!(text.contains(&hex::encode(envelope.ballot.proof.as_bytes())));
        assert!(!text.contains(&ALICE_ID.to_string()));
    }

    #[test]
    fn enrollment_is_unique_sorted_and_frozen_and_counts_are_checked() {
        let mut board = Poll {
            session: [1; 32],
            opens: 10,
            closes: 20,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        };
        for i in [3, 1, 2] {
            board.register(9, [i; 32], [i; 128]).unwrap();
        }
        assert!(board.register(9, [3; 32], [4; 128]).is_err());
        assert!(board.register(9, [4; 32], [3; 128]).is_err());
        assert!(board.register(10, [4; 32], [4; 128]).is_err());
        let b = Poll::decode(board.session, &board.encode().unwrap()).unwrap();
        assert_eq!(b.list(), vec![[1; 128], [2; 128], [3; 128]]);
        assert!(!b.open(9) && b.open(10) && b.open(19) && !b.open(20));
        assert!(!b.decided(&NullifierV1::new([9; 128]), 19));
        assert!(b.decided(&NullifierV1::new([9; 128]), 20));
        board.counts[1] = 1;
        assert!(Poll::decode(board.session, &board.encode().unwrap()).is_err());
    }

    #[test]
    fn poll_storage_and_enrollment_limits_are_enforced() {
        let mut poll = Poll {
            session: [1; 32],
            opens: 10,
            closes: 20,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        };
        for i in 1..=100_u8 {
            poll.register(9, [i; 32], [i; 128]).unwrap();
        }
        assert!(poll.register(9, [101; 32], [101; 128]).is_err());
        assert_eq!(poll.seats.len(), LIMIT);

        poll.entries = (1..=100_u8)
            .map(|i| ([i; 128], (i - 1) % 3, [i; 32]))
            .collect();
        poll.counts = [34, 33, 33];
        let stored = poll.encode().unwrap();
        assert!(stored.len() <= MAX_STORED_POLL_BYTES);
        let restored = Poll::decode(poll.session, &stored).unwrap();
        assert_eq!(restored.seats, poll.seats);
        assert_eq!(restored.entries, poll.entries);
        assert_eq!(restored.counts, poll.counts);
        assert_eq!(restored.encode().unwrap(), stored);

        // An otherwise valid roster of 101 must fail independently of the byte limit.
        poll.seats.push(([101; 32], [101; 128]));
        let overfull = poll.encode().unwrap();
        assert!(overfull.len() <= MAX_STORED_POLL_BYTES);
        assert!(Poll::decode(poll.session, &overfull).is_err());

        // A well-framed oversized record must fail before Norito allocates the roster.
        poll.seats.resize(1_024, ([102; 32], [102; 128]));
        let oversized = poll.encode().unwrap();
        assert!(oversized.len() > MAX_STORED_POLL_BYTES);
        let (result, usage) = norito::core::with_decode_limits_measured(
            norito::canonical_decode_limits(oversized.len()),
            || Poll::decode(poll.session, &oversized),
        );
        assert!(result.is_err());
        assert_eq!(usage.total_allocated_bytes(), 0);
    }
}
