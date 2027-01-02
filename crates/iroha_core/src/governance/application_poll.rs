//! Non-binding application polls. Native state lives under a reserved namespace.
//! Enrollment is account-authenticated. Only a proof can add a public ballot.
//! No ballot here can produce a Parliament result, transfer or callback.
use super::parliament_anonymous::ballot_input::{
    BallotInputErrorV1 as Failure, BallotInputOutcomeV1 as Outcome,
};
use crate::state::{StateReadOnly, StateTransaction, WorldReadOnly};
use iroha_data_model::governance::anonymous_ballot::{
    CanonicalAnonymousBallotEnvelopeV1, Digest512,
};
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

pub(crate) mod mldsa;

/// Self-only SetKeyValue selector for the public enrollment transaction.
pub(crate) const ENROLL: &str = "app_poll_register_v1";
// Raw programs cannot write under sc/. A scoped caller always has a
// 64-hex contract owner segment, so no deployed contract can own these keys.
const PREFIX: &str = "sc/application_poll_v1/";
const LIMIT: usize = 100;
const MAX_STORED_POLL_BYTES: usize = 128 * 1024;
pub(crate) const CONTEXT_BYTES: u64 = 128 * LIMIT as u64 + 64;
type Id = [u8; 32];
// One successful, fee-paying enrollment reserves a complete future entry.
const TOTAL_SEATS: u32 = 65_536;
const ACCOUNT_SEATS: u32 = 16;
const DAY: u64 = 86_400_000;
const NOTICE: u64 = 30 * DAY;
const DURATION: u64 = 90 * DAY;
const DAILY_SEATS: u32 = 200;
const DAILY_OWNER: usize = 4;
// No waiting vote for an open parent can lose its board on block start:
// retirement uses the previous block's clock, seven days after close.
const RETENTION: u64 = 7 * DAY;
const RETIRE_PER_BLOCK: usize = 4;
const STAMP_PARAMETER: &str = "application_poll_stamp_v1";
type Seat = (Id, [u8; 128], u64);
type Entry = ([u8; 128], u8, Id, u64, u32);
type Stored = ((u64, u64, u8), Vec<Seat>, Vec<Entry>, [u8; 3]);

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
fn path(suffix: &str) -> StatePath {
    format!("{PREFIX}{suffix}")
        .parse()
        .expect("bounded native key")
}
fn account(id: &Id) -> StatePath {
    path(&format!("owner/{}", hex::encode(id)))
}
fn result(session: &Id) -> StatePath {
    path(&format!("result/{}", hex::encode(session)))
}
fn expiry(at: u64, session: &Id) -> StatePath {
    path(&format!("expiry/{at:016x}/{}", hex::encode(session)))
}
fn counter(world: &impl WorldReadOnly, name: &StatePath) -> Result<u32, ()> {
    world
        .smart_contract_state()
        .get(name)
        .map(|v| {
            v.as_slice()
                .try_into()
                .map(u32::from_be_bytes)
                .map_err(|_| ())
        })
        .unwrap_or(Ok(0))
}
fn set_counter(tx: &mut StateTransaction<'_, '_>, name: StatePath, value: u32) {
    if value == 0 {
        tx.world.smart_contract_state.remove(name);
    } else {
        tx.world
            .smart_contract_state
            .insert(name, value.to_be_bytes().to_vec());
    }
}
// The next slot is the oldest of the last 200 successful enrollments.
// Unlike a calendar-day counter, this cannot admit two bursts across midnight.
// Never recycle a timestamp on retirement or consult this limit when voting.
fn next_seat(
    world: &impl WorldReadOnly,
    owner: &Id,
    now: u64,
) -> Result<(StatePath, u32), &'static str> {
    let invalid = "invalid application poll enrollment window";
    let slot = counter(world, &path("next")).map_err(|_| invalid)?;
    if slot >= DAILY_SEATS {
        return Err(invalid);
    }
    let name = path(&format!("admission/{slot:03}"));
    let mut held = 0;
    for (key, value) in world
        .smart_contract_state()
        .range(path("admission/000")..=path("admission/199"))
    {
        let record: &[u8; 40] = value.as_slice().try_into().map_err(|_| invalid)?;
        let previous = u64::from_be_bytes(record[..8].try_into().map_err(|_| invalid)?);
        if now.saturating_sub(previous) >= DAY {
            continue;
        }
        if key == &name {
            return Err("application poll enrollment limit in the last 24 hours");
        }
        if record[8..] == owner[..] {
            held += 1;
            if held >= DAILY_OWNER {
                return Err("account poll enrollment limit in the last 24 hours");
            }
        }
    }
    Ok((name, (slot + 1) % DAILY_SEATS))
}

fn stamp(world: &impl WorldReadOnly) -> Option<u8> {
    let id: iroha_data_model::parameter::CustomParameterId = STAMP_PARAMETER.parse().ok()?;
    let val = world.parameters().custom().get(&id)?;
    norito::json::from_str::<u8>(val.payload().get())
        .ok()
        .filter(|n| (20..=22).contains(n))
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
    bits: u8,
    seats: Vec<Seat>,
    entries: Vec<Entry>,
    counts: [u8; 3],
}

impl Poll {
    fn decode(session: Id, bytes: &[u8]) -> Result<Self, ()> {
        if bytes.len() > MAX_STORED_POLL_BYTES {
            return Err(());
        }
        let ((opens, closes, bits), seats, entries, counts): Stored =
            norito::decode_canonical(bytes).map_err(|_| ())?;
        if !(20..=22).contains(&bits)
            || opens >= closes
            || closes - opens > DURATION
            || closes.checked_add(RETENTION).is_none()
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
            || !entries
                .windows(2)
                .all(|w| (w[0].3, w[0].4) < (w[1].3, w[1].4))
            || entries
                .iter()
                .map(|e| e.0)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != entries.len()
        {
            return Err(());
        }
        let mut actual = [0u8; 3];
        for (_, choice, ..) in &entries {
            *actual.get_mut(usize::from(*choice)).ok_or(())? += 1;
        }
        if actual != counts {
            return Err(());
        }
        Ok(Self {
            session,
            opens,
            closes,
            bits,
            seats,
            entries,
            counts,
        })
    }
    fn encode(&self) -> Result<Vec<u8>, ()> {
        norito::encode_canonical(&(
            (self.opens, self.closes, self.bits),
            self.seats.clone(),
            self.entries.clone(),
            self.counts,
        ))
        .map_err(|_| ())
    }
    pub(crate) fn list(&self) -> Vec<[u8; 128]> {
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
        now >= self.closes || self.entries.iter().any(|entry| &entry.0 == nf.as_bytes())
    }
    fn register(
        &mut self,
        now: u64,
        height: u64,
        authority: Id,
        commitment: [u8; 128],
    ) -> Result<(), &'static str> {
        if now >= self.opens
            || self.opens - now > NOTICE
            || self.opens >= self.closes
            || self.closes - self.opens > DURATION
            || self.closes.checked_add(RETENTION).is_none()
            || !self.entries.is_empty()
        {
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
        self.seats.push((authority, commitment, height));
        self.seats.sort_unstable_by_key(|seat| seat.1);
        Ok(())
    }
    pub(crate) fn precheck(
        &self,
        network: &NetworkId,
        envelope: &Envelope,
    ) -> Result<(Digest512, u32), ProofError> {
        let checked = application::precheck(network, envelope)?;
        if checked.1 < u32::from(self.bits) {
            return Err(ProofError::Invalid(Invalid::InsufficientStamp));
        }
        Ok(checked)
    }
    pub(crate) fn verify(&self, envelope: &Envelope) -> Result<(), ProofError> {
        application::verify(&self.session, &self.id(), &self.list(), envelope)
    }
}

/// A poll never supplants a Parliament scope. The caller always checks the
/// dedicated Parliament table first. A corrupt board is a local refusal.
pub(crate) fn lookup(world: &impl WorldReadOnly, scope: &Scope) -> Result<Option<Poll>, ()> {
    if !available(world) {
        return Ok(None);
    }
    stored_poll(world, scope)
}
fn stored_poll(world: &impl WorldReadOnly, scope: &Scope) -> Result<Option<Poll>, ()> {
    let Some(bytes) = world.smart_contract_state().get(&scope_key(scope)) else {
        return Ok(None);
    };
    poll_for_scope(scope, bytes)
}

/// Decode the exact row of the requested sealed board. Proposal, validation
/// and execution use the same scope binding, each on its own view.
pub(crate) fn poll_for_scope(scope: &Scope, bytes: &[u8]) -> Result<Option<Poll>, ()> {
    let session: Id = scope.as_bytes()[..32].try_into().map_err(|_| ())?;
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
    if !std::mem::take(&mut tx.direct_application_enrollment)
        || authority != target
        || !available(&tx.world)
    {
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
    let poll_path = key(&session);
    let mut poll = match tx.world.smart_contract_state.get(&poll_path) {
        Some(bytes) => {
            Poll::decode(session, bytes).map_err(|()| reject("invalid application poll state"))?
        }
        None => Poll {
            bits: stamp(&tx.world)
                .ok_or_else(|| reject("missing or invalid application poll stamp policy"))?,
            session,
            opens,
            closes,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        },
    };
    let owner = digest(&[authority.id_bytes().as_bytes()]);
    let all = path("total");
    let own = account(&owner);
    let total = counter(&tx.world, &all).map_err(|_| reject("invalid seat counter"))?;
    let held = counter(&tx.world, &own).map_err(|_| reject("invalid account seat counter"))?;
    if total >= TOTAL_SEATS || held >= ACCOUNT_SEATS {
        return Err(reject("application poll seats at capacity"));
    }
    let now = tx.block_unix_timestamp_ms();
    let (slot, next) = next_seat(&tx.world, &owner, now).map_err(reject)?;
    poll.register(now, tx._curr_block.height().get(), owner, commitment)
        .map_err(reject)?;
    tx.world.smart_contract_state.insert(
        poll_path,
        poll.encode()
            .map_err(|()| reject("application poll encoding failed"))?,
    );
    // A board that never reached quorum cannot carry a ballot at opening.
    // Move its sole deadline exactly when the third registration succeeds.
    if poll.seats.len() == 1 {
        tx.world
            .smart_contract_state
            .insert(expiry(opens, &session), session.to_vec());
    } else if poll.seats.len() == 3 {
        tx.world
            .smart_contract_state
            .remove(expiry(opens, &session));
        tx.world
            .smart_contract_state
            .insert(expiry(closes + RETENTION, &session), session.to_vec());
    }
    tx.world
        .smart_contract_state
        .insert(slot, [now.to_be_bytes().as_slice(), &owner].concat());
    set_counter(tx, path("next"), next);
    set_counter(tx, all, total + 1);
    set_counter(tx, own, held + 1);
    Ok(())
}

// The caller has opened a private block journal. Nothing here needs historical
// blocks, or time, permissions or other input from the node running the pass.
pub(crate) fn due(world: &impl WorldReadOnly, now: u64) -> Vec<(StatePath, Vec<u8>)> {
    world
        .smart_contract_state()
        .range(expiry(0, &[0; 32])..=expiry(now, &[255; 32]))
        .take(RETIRE_PER_BLOCK)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub(crate) fn retire(
    tx: &mut StateTransaction<'_, '_>,
    items: Vec<(StatePath, Vec<u8>)>,
) -> Result<(), ()> {
    let all = path("total");
    let mut total = counter(&tx.world, &all)?;
    for (index, bytes) in items {
        let session: Id = bytes.try_into().map_err(|_| ())?;
        let row = key(&session);
        let poll = Poll::decode(session, tx.world.smart_contract_state.get(&row).ok_or(())?)?;
        let deadline = if poll.seats.len() < 3 {
            poll.opens
        } else {
            poll.closes + RETENTION
        };
        if index != expiry(deadline, &session) || deadline > tx.block_unix_timestamp_ms() {
            return Err(());
        }
        if !poll.entries.is_empty() {
            tx.world
                .smart_contract_state
                .insert(result(&session), poll.summary());
        }
        for seat in &poll.seats {
            let name = account(&seat.0);
            let held = counter(&tx.world, &name)?.checked_sub(1).ok_or(())?;
            set_counter(tx, name, held);
        }
        total = total.checked_sub(poll.seats.len() as u32).ok_or(())?;
        tx.world.smart_contract_state.remove(row);
        tx.world.smart_contract_state.remove(index);
    }
    set_counter(tx, all, total);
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
    frame: &CanonicalAnonymousBallotEnvelopeV1,
    input_index: u32,
) -> Result<Outcome, Failure> {
    let ballot = &envelope.ballot;
    // Input admission and the carrier are bound to the parent. A change
    // taking effect at this height can withdraw permission to count, but
    // cannot make an already selected valid ballot invalidate the block.
    let mut poll = stored_poll(&tx.world, &ballot.scope)
        .map_err(|()| refusal())?
        .ok_or(Failure::BlockInvalid(Invalid::UnknownScope))?;
    poll.precheck(&tx.network_id, envelope).map_err(classify)?;
    poll.verify(envelope).map_err(classify)?;
    let now = tx.block_unix_timestamp_ms();
    if !available(&tx.world)
        || !poll.open(now)
        || (mldsa::required(&tx.world).map_err(|()| refusal())? && !mldsa::eligible_schedule(tx))
    {
        return Ok(Outcome::Rejected(Reject::OutsideCastingWindow));
    }
    if poll.decided(&ballot.nullifier, now) {
        return Ok(Outcome::Rejected(Reject::DuplicateNullifier));
    }
    if poll.entries.len() >= poll.seats.len() {
        return Err(Failure::BlockInvalid(Invalid::ProofRejected));
    }
    let choice = ballot.vote.proof_code();
    let hash = digest(&[frame.as_bytes()]);
    poll.entries.push((
        *ballot.nullifier.as_bytes(),
        choice,
        hash,
        tx._curr_block.height().get(),
        input_index,
    ));
    poll.counts[usize::from(choice)] += 1;
    let stored = poll.encode().map_err(|()| refusal())?;
    tx.world
        .smart_contract_state
        .insert(key(&poll.session), stored);
    Ok(Outcome::Accepted)
}

#[cfg(test)]
mod capacity;
#[cfg(test)]
mod enrollment;
mod history;
#[cfg(all(test, feature = "xmss-finality", feature = "iroha-core-tests"))]
mod interop;
#[cfg(test)]
mod transitions;
pub use history::{ReadError, page, project};

#[cfg(test)]
pub(crate) fn test_ballot() -> ([[u8; 128]; 3], CanonicalAnonymousBallotEnvelopeV1) {
    use iroha_data_model::governance::anonymous_ballot::AdmissionNonceV1;
    let (seats, frame) = application::application_fixture_v1();
    let mut envelope = frame.envelope().unwrap();
    // First 22-bit stamp from Uranai tools/ballot/test.mjs, little endian.
    let mut nonce = [0; 32];
    nonce[..3].copy_from_slice(&[0x9e, 0x46, 0x4f]);
    envelope.ballot.stamp.nonce = AdmissionNonceV1::new(nonce);
    (
        seats,
        CanonicalAnonymousBallotEnvelopeV1::from_canonical_bytes(
            envelope.encode_canonical_bounded().unwrap(),
        )
        .unwrap(),
    )
}

#[cfg(test)]
fn test_stamp(bits: u8) -> iroha_data_model::parameter::Parameter {
    use iroha_data_model::parameter::{CustomParameter, Parameter};
    Parameter::Custom(CustomParameter::new(
        STAMP_PARAMETER.parse().unwrap(),
        iroha_primitives::json::Json::new(bits),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_ballot_is_accepted_once_and_publicly_replayable() {
        exercise_ballot(false, None);
    }

    #[test]
    fn application_poll_from_genesis_accepts_a_browser_vote_without_parliament() {
        exercise_ballot(true, None);
    }

    pub(super) fn exercise_ballot(from_genesis: bool, change: Option<transitions::Change>) {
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
        let (seats, frame) = test_ballot();
        let envelope = frame.envelope().unwrap();
        let mut world = World::new();
        assert!(!crate::tx::anonymous_ballot_entrypoint_installed(
            &world.view()
        ));
        if from_genesis {
            let parameter =
                crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1(
                )
                .unwrap();
            let found = crate::runtime::release_catalog()
                .unwrap()
                .global_foundation(parameter.id())
                .unwrap();
            crate::runtime::ironwood::install_selection_for_test(
                &mut world,
                &found.selection,
                found.definitions.clone(),
            );
            assert!(!crate::runtime::parliament_anonymous_installed(&found.selection).unwrap());
        } else {
            activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
            assert!(!selected(&world.view()));
            activate_additions_for_testing(&world, APPLICATION_POLLS.module).unwrap();
        }
        assert!(crate::tx::anonymous_ballot_entrypoint_installed(
            &world.view()
        ));
        let mut global = world.block();
        global
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                SumeragiRootScope::Global,
            ))
            .expect("select the global root");
        global.set_parameter_for_testing(test_stamp(22)).unwrap();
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
            assert!(instruction.clone().execute(who, &mut tx).is_err());
            tx.direct_application_enrollment = true;
            instruction.execute(who, &mut tx).unwrap();
            tx.apply();
        }
        enrollment.commit_world_overlay_for_testing().unwrap();
        // The third seat moved the opening deadline past the voting window.
        assert!(due(&state.world_view(), 1_700_001).is_empty());
        // Admission must find the application board even though Parliament
        // contains no election, and offer it under the shared block budget.
        let (time, clock) = TimeSource::new_mock(Duration::from_millis(1_700_000));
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
        if let Some(change) = change {
            transitions::check_change(&state, &queue, &frame, change, from_genesis);
            return;
        }
        transitions::check_queue(&state, &queue, &time, &envelope);
        drop(queue);
        // A change set due at this height closes the module after the proposer chose this
        // vote from the parent state. The vote is refused; the block stays valid.
        {
            use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
            let mut closing = state.block(header(6, 1_700_000));
            let mut tx = closing.try_transaction().unwrap();
            let root = tx.world.runtime_selection.get_mut();
            let definition = root
                .bindings
                .iter()
                .find(|binding| binding.wire_id == APPLICATION_POLLS.rebinds[0])
                .unwrap()
                .implementation;
            root.restrictions.push(RestrictionEntryV1 {
                definition,
                restriction: RestrictionV1::AdmissionClosed(6),
            });
            root.restrictions.sort_by_key(|entry| entry.definition);
            assert!(!selected(&tx.world));
            assert_eq!(
                execute_ballot_input(&mut tx, &frame, 0, !from_genesis),
                Ok(Outcome::Rejected(Reject::OutsideCastingWindow))
            );
        }
        let mut voting = state.block(header(6, 1_700_000));
        let mut tx = voting.try_transaction().unwrap();
        assert_eq!(
            execute_ballot_input(&mut tx, &frame, 0, !from_genesis),
            Ok(Outcome::Accepted)
        );
        tx.apply();
        let mut duplicate = voting.try_transaction().unwrap();
        assert_eq!(
            execute_ballot_input(&mut duplicate, &frame, 1, !from_genesis),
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
            execute_ballot_input(&mut tx, &frame, 0, !from_genesis),
            Ok(Outcome::Rejected(Reject::OutsideCastingWindow))
        );
        let snapshot = project(&tx.world, poll.session, 1_900_000, 7).unwrap();
        let text = norito::json::to_string(&snapshot).unwrap();
        assert!(text.contains(r#""counts":[0,1,0]"#));
        assert!(!text.contains(&hex::encode(envelope.ballot.proof.as_bytes())));
        assert!(text.contains(&hex::encode(digest(&[frame.as_bytes()]))));
        assert_eq!(poll.entries[0].3, 6);
        assert_eq!(poll.entries[0].4, 0);
        drop(tx);
        drop(closed);
        // This store has no old blocks. Execution and counts above still
        // succeeded, while an attempt to fetch history cannot omit the vote.
        assert!(matches!(
            page(&state.view(), poll.session, 0),
            Err(ReadError::History(6))
        ));
        assert!(!text.contains(&ALICE_ID.to_string()));
    }

    #[test]
    fn application_poll_reserved_space_covers_all_accepted_votes() {
        let mut poll = Poll {
            session: [7; 32],
            opens: 10,
            closes: 20,
            bits: 22,
            seats: vec![],
            entries: vec![],
            counts: [0; 3],
        };
        for i in 1..=LIMIT as u8 {
            poll.seats.push(([i; 32], [i; 128], u64::from(i)));
            poll.entries
                .push(([i; 128], 1, [i; 32], 1000 + u64::from(i), u32::MAX));
            poll.counts[1] += 1;
            let bytes = poll.encode().unwrap();
            assert!(bytes.len() <= 128 * 1024);
            let recovered = Poll::decode(poll.session, &bytes).unwrap();
            assert_eq!(poll.summary(), recovered.summary());
        }
    }

    #[test]
    fn enrollment_is_unique_sorted_and_frozen_and_counts_are_checked() {
        let mut board = Poll {
            session: [1; 32],
            bits: 22,
            opens: 10,
            closes: 20,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        };
        for i in [3, 1, 2] {
            board.register(9, 1, [i; 32], [i; 128]).unwrap();
        }
        assert!(board.register(9, 1, [3; 32], [4; 128]).is_err());
        assert!(board.register(9, 1, [4; 32], [3; 128]).is_err());
        assert!(board.register(10, 1, [4; 32], [4; 128]).is_err());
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
            bits: 22,
            seats: Vec::new(),
            entries: Vec::new(),
            counts: [0; 3],
        };
        for i in 1..=100_u8 {
            poll.register(9, u64::from(i), [i; 32], [i; 128]).unwrap();
        }
        assert!(poll.register(9, 101, [101; 32], [101; 128]).is_err());
        assert_eq!(poll.seats.len(), LIMIT);

        poll.entries = (1..=100_u8)
            .map(|i| ([i; 128], (i - 1) % 3, [i; 32], 101, u32::from(i)))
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
        poll.seats.push(([101; 32], [101; 128], 101));
        let overfull = poll.encode().unwrap();
        assert!(overfull.len() <= MAX_STORED_POLL_BYTES);
        assert!(Poll::decode(poll.session, &overfull).is_err());

        // A well-framed oversized record must fail before Norito allocates the roster.
        poll.seats.resize(1_024, ([102; 32], [102; 128], 102));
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
