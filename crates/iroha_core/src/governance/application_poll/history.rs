//! The only history reads are public queries. A snapshot alone suffices for
//! admission, duplicate detection, block execution, retirement and the tally.
use super::*;
use crate::sumeragi::certified_chain::CertifiedChain;
use iroha_data_model::{
    isi::SetKeyValueBox,
    transaction::{Executable, TransactionEntrypoint},
};
use norito::json::{Map, Value};

const PAGE: usize = 2;
const ROSTER_PAGE: usize = LIMIT / PAGE;

/// No partial page is ever returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// This server cannot supply authenticated history at this height.
    History(u64),
    /// No such page in this poll.
    Missing,
    /// Inconsistent or unavailable committed data.
    State,
}

fn put(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn get(bytes: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        if shift == 63 && *byte > 1 {
            return None;
        }
        n |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return (shift == 0 || *byte != 0).then_some(n);
        }
    }
    None
}

// The first three fields are part of the original session. The ordered
// commitment is independently recomputable from the public responses.
struct Summary {
    opens: u64,
    closes: u64,
    bits: u8,
    seats: usize,
    counts: [u8; 3],
    root: Id,
    registrations: Vec<u64>,
    votes: Vec<(u64, u32)>,
}

impl Poll {
    fn commitment(&self) -> Id {
        let mut h = Sha256::new();
        h.update(b"iroha.app.poll.result.v1");
        h.update(self.session);
        h.update(self.id());
        h.update([self.bits, self.seats.len() as u8]);
        h.update(self.counts);
        for (_, choice, hash, height, index) in &self.entries {
            h.update(height.to_be_bytes());
            h.update(index.to_be_bytes());
            h.update([*choice]);
            h.update(hash);
        }
        h.finalize().into()
    }
    // Only distinct registration heights and ballot positions survive.
    // No account, credential, nullifier, proof, per-vote digest or proof bytes.
    pub(super) fn summary(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(self.opens.to_be_bytes());
        out.extend(self.closes.to_be_bytes());
        out.extend([self.bits, self.seats.len() as u8]);
        out.extend(self.counts);
        out.extend(self.commitment());
        let blocks: std::collections::BTreeSet<_> = self.seats.iter().map(|s| s.2).collect();
        out.push(blocks.len() as u8);
        let mut last = 0;
        for height in blocks {
            put(&mut out, height - last);
            last = height;
        }
        for (_, _, _, height, index) in &self.entries {
            put(&mut out, height - last);
            put(&mut out, u64::from(*index));
            last = *height;
        }
        out
    }
}
impl Summary {
    fn decode(data: &[u8]) -> Option<Self> {
        let (header, mut bytes) = data.split_first_chunk::<54>()?;
        let opens = u64::from_be_bytes(header[..8].try_into().ok()?);
        let closes = u64::from_be_bytes(header[8..16].try_into().ok()?);
        let bits = header[16];
        let seats = usize::from(header[17]);
        let counts: [u8; 3] = header[18..21].try_into().ok()?;
        let root = header[21..53].try_into().ok()?;
        let n = usize::from(header[53]);
        let total = counts.iter().copied().map(usize::from).sum::<usize>();
        if opens >= closes
            || !(20..=22).contains(&bits)
            || !(3..=LIMIT).contains(&seats)
            || !(1..=seats).contains(&n)
            || !(1..=seats).contains(&total)
        {
            return None;
        }
        let mut registrations = Vec::with_capacity(n);
        let mut last = 0u64;
        for _ in 0..n {
            let delta = get(&mut bytes)?;
            if delta == 0 {
                return None;
            }
            last = last.checked_add(delta)?;
            registrations.push(last);
        }
        let mut votes = Vec::with_capacity(total);
        for _ in 0..total {
            last = last.checked_add(get(&mut bytes)?)?;
            let index = u32::try_from(get(&mut bytes)?).ok()?;
            if votes.last().is_some_and(|&v| v >= (last, index)) {
                return None;
            }
            votes.push((last, index));
        }
        bytes.is_empty().then_some(Self {
            opens,
            closes,
            bits,
            seats,
            counts,
            root,
            registrations,
            votes,
        })
    }
}

fn base(session: Id, height: u64) -> Map {
    let mut m = Map::new();
    m.insert("version".into(), Value::from(1u64));
    m.insert("session".into(), Value::String(hex::encode(session)));
    m.insert("height".into(), Value::from(height));
    m
}
fn entry(height: u64, index: u32, choice: u8, hash: &Id) -> Value {
    Value::Array(vec![
        Value::from(height),
        Value::from(u64::from(index)),
        Value::from(u64::from(choice)),
        Value::String(hex::encode(hash)),
    ])
}

/// Project a compact public board or a retained final result. No history I/O.
/// # Errors
/// Rejects unsupported roots and corrupt state.
pub fn project(
    world: &impl WorldReadOnly,
    session: Id,
    now: u64,
    height: u64,
) -> Result<Value, &'static str> {
    if !available(world) {
        return Err("anonymous ballot service unavailable");
    }
    let mut response = base(session, height);
    response.insert("time_ms".into(), Value::from(now));
    let mut body = Map::new();
    let (opens, closes, bits, seats, counts, root) =
        if let Some(bytes) = world.smart_contract_state().get(&key(&session)) {
            let poll = Poll::decode(session, bytes).map_err(|()| "invalid application poll")?;
            body.insert(
                "commitments".into(),
                Value::Array(
                    poll.seats
                        .iter()
                        .map(|seat| Value::String(hex::encode(seat.1)))
                        .collect(),
                ),
            );
            let mut entries = Vec::with_capacity(poll.entries.len());
            for (_, choice, hash, at, index) in &poll.entries {
                if *at > height {
                    return Err("future application vote");
                }
                entries.push(entry(*at, *index, *choice, hash));
            }
            body.insert("entries".into(), Value::Array(entries));
            (
                poll.opens,
                poll.closes,
                poll.bits,
                poll.seats.len(),
                poll.counts,
                poll.commitment(),
            )
        } else if let Some(bytes) = world.smart_contract_state().get(&result(&session)) {
            let summary = Summary::decode(bytes).ok_or("invalid application result")?;
            body.insert(
                "roster_pages".into(),
                Value::from(summary.registrations.len().div_ceil(PAGE) as u64),
            );
            body.insert("first_height".into(), Value::from(summary.registrations[0]));
            body.insert(
                "last_height".into(),
                Value::from(summary.votes[summary.votes.len() - 1].0),
            );
            (
                summary.opens,
                summary.closes,
                summary.bits,
                summary.seats,
                summary.counts,
                summary.root,
            )
        } else {
            response.insert("poll".into(), Value::Null);
            return Ok(Value::Object(response));
        };
    body.insert("opens_ms".into(), Value::from(opens));
    body.insert("closes_ms".into(), Value::from(closes));
    body.insert("stamp_bits".into(), Value::from(u64::from(bits)));
    body.insert("seats".into(), Value::from(seats as u64));
    body.insert(
        "counts".into(),
        Value::Array(counts.map(|n| Value::from(u64::from(n))).to_vec()),
    );
    body.insert("root".into(), Value::String(hex::encode(root)));
    response.insert("poll".into(), Value::Object(body));
    Ok(Value::Object(response))
}

pub(super) fn registered(
    input: &TransactionEntrypoint,
    network: &NetworkId,
    session: Id,
) -> Option<Value> {
    let signed = match input {
        TransactionEntrypoint::External(signed) => signed,
        TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
        _ => return None,
    };
    let Executable::Instructions(items) = signed.instructions() else {
        return None;
    };
    let [item] = items.as_ref() else {
        return None;
    };
    let SetKeyValueBox::Account(kv) = item.as_any().downcast_ref::<SetKeyValueBox>()? else {
        return None;
    };
    if kv.key.as_ref() != ENROLL || &kv.object != signed.authority() {
        return None;
    }
    let value = kv.value.try_into_any_norito::<String>().ok()?;
    let mut data = [0; 208];
    hex::decode_to_slice(&value, &mut data).ok()?;
    let (candidate, _, _, commitment) = registration(network, &data);
    (candidate == session).then(|| Value::String(hex::encode(commitment)))
}

/// Read two sequential ballots in arrival order. Pages 50–99 recover the
/// registered commitments of retired polls, two distinct enrollment blocks
/// at a time. Only coordinates from committed state can trigger a block read.
/// # Errors
/// Refuses partial history, inconsistent evidence and unknown pages.
pub fn page(view: &impl StateReadOnly, session: Id, number: usize) -> Result<Value, ReadError> {
    use ReadError::{History, Missing, State};
    let world = view.world();
    if !available(world) {
        return Err(State);
    }
    let (registrations, votes, active) =
        if let Some(bytes) = world.smart_contract_state().get(&key(&session)) {
            let poll = Poll::decode(session, bytes).map_err(|()| State)?;
            (
                Vec::new(),
                poll.entries.iter().map(|v| (v.3, v.4)).collect(),
                Some(poll),
            )
        } else {
            let bytes = world
                .smart_contract_state()
                .get(&result(&session))
                .ok_or(Missing)?;
            let summary = Summary::decode(bytes).ok_or(State)?;
            (summary.registrations, summary.votes, None)
        };
    let mut response = base(session, view.height() as u64);
    response.insert("page".into(), Value::from(number as u64));
    if number >= ROSTER_PAGE {
        let heights = registrations
            .chunks(PAGE)
            .nth(number - ROSTER_PAGE)
            .ok_or(Missing)?;
        let history = CertifiedChain::new(view).map_err(|_| History(heights[0]))?;
        let mut seats = Vec::new();
        for &at in heights {
            let original = history
                .authenticated_execution(at)
                .map_err(|_| History(at))?;
            let block = original.block();
            let before = seats.len();
            for (index, input) in block.network_entrypoints().enumerate() {
                if let Some(seat) = registered(input, view.network_id(), session) {
                    let (_, row) = block
                        .network_execution_output_at(u32::try_from(index).map_err(|_| State)?)
                        .ok_or(State)?;
                    if row.result().is_ok() {
                        if seats.len() >= LIMIT {
                            return Err(State);
                        }
                        seats.push(seat);
                    }
                }
            }
            if seats.len() == before {
                return Err(State);
            }
        }
        response.insert("commitments".into(), Value::Array(seats));
    } else {
        let positions = votes.chunks(PAGE).nth(number).ok_or(Missing)?;
        let history = CertifiedChain::new(view).map_err(|_| History(positions[0].0))?;
        let mut frames = Vec::new();
        let mut entries = Vec::new();
        for (offset, &(at, index)) in positions.iter().enumerate() {
            let original = history
                .authenticated_execution(at)
                .map_err(|_| History(at))?;
            let block = original.block();
            let (_, row) = block.network_execution_output_at(index).ok_or(State)?;
            let Some(TransactionEntrypoint::AnonymousBallot(frame)) =
                block.network_entrypoint_at(index as usize)
            else {
                return Err(State);
            };
            let envelope = frame.envelope().map_err(|_| State)?;
            let hash = digest(&[frame.as_bytes()]);
            let vote = &envelope.ballot;
            let choice = vote.vote.proof_code();
            if row.result().is_err()
                || envelope.network_id != *view.network_id()
                || vote.scope.as_bytes()[..32] != session[..]
            {
                return Err(State);
            }
            if let Some(ref poll) = active {
                let expected = &poll.entries[number * PAGE + offset];
                if expected.2 != hash
                    || expected.1 != choice
                    || &expected.0 != vote.nullifier.as_bytes()
                    || poll.id()[..] != vote.scope.as_bytes()[32..]
                {
                    return Err(State);
                }
            }
            entries.push(entry(at, index, choice, &hash));
            frames.push(Value::String(hex::encode(frame.as_bytes())));
        }
        response.insert("entries".into(), Value::Array(entries));
        response.insert("frames".into(), Value::Array(frames));
    }
    Ok(Value::Object(response))
}
