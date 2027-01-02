//! Ordered receipts and bounded public history for the threshold poll owner.
//! The canonical proof stays in the committed block. State stores its location
//! under the receipt, so a voter never has to supply proof files to a reader.

use super::{Id, Poll, WorldReadOnly, available, digest, key, proof_key};
use crate::state::CanonicalHistorySource;
use iroha_data_model::transaction::TransactionEntrypoint;
use mv::storage::StorageReadOnly;
use norito::json::{Map, Value};
use sha2::{Digest, Sha256};
use std::num::NonZeroUsize;

pub(super) const STAMP_BITS: u8 = 22;
const PAGE_SIZE: usize = 2;
const DAY_MS: u64 = 86_400_000;

pub(super) fn valid_window(now: u64, opens: u64, closes: u64) -> bool {
    now < opens && opens < closes && opens - now <= 30 * DAY_MS && closes - opens <= 90 * DAY_MS
}

#[derive(Clone, Copy)]
struct Receipt {
    height: u64,
    position: u32,
    choice: u8,
    hash: Id,
}

impl Receipt {
    fn row(&self) -> Value {
        Value::Array(vec![
            Value::from(self.height),
            Value::from(u64::from(self.position)),
            Value::from(u64::from(self.choice)),
            Value::String(hex::encode(self.hash)),
        ])
    }

    fn frame(&self, history: &CanonicalHistorySource<'_>) -> Result<String, &'static str> {
        let height = usize::try_from(self.height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or("invalid poll height")?;
        let block = history
            .block(height)
            .map_err(|_| "poll history unavailable")?;
        let position = usize::try_from(self.position).map_err(|_| "invalid poll position")?;
        let Some(TransactionEntrypoint::AnonymousBallot(frame)) =
            block.network_entrypoint_at(position)
        else {
            return Err("missing poll input");
        };
        // Only an accepted input creates a committed location. Authenticate its
        // exact proposal bytes against that receipt, independent of attached outputs.
        if digest(&[frame.as_bytes()]) != self.hash {
            return Err("poll input differs from the committed receipt");
        }
        Ok(hex::encode(frame.as_bytes()))
    }
}

fn ordered(
    world: &impl WorldReadOnly,
    poll: &Poll,
    height: u64,
) -> Result<Vec<Receipt>, &'static str> {
    let mut rows = Vec::with_capacity(poll.entries.len());
    for (_, choice, hash) in &poll.entries {
        let location = world
            .smart_contract_state()
            .get(&proof_key(&poll.session, hash))
            .ok_or("missing poll location")?;
        let (at, position): (u64, u32) =
            norito::decode_canonical(location).map_err(|_| "invalid poll location")?;
        if at == 0 || at > height {
            return Err("poll location outside committed history");
        }
        rows.push(Receipt {
            height: at,
            position,
            choice: *choice,
            hash: *hash,
        });
    }
    rows.sort_unstable_by_key(|row| (row.height, row.position));
    if rows
        .windows(2)
        .any(|pair| (pair[0].height, pair[0].position) == (pair[1].height, pair[1].position))
    {
        return Err("repeated poll location");
    }
    Ok(rows)
}

fn result_root(poll: &Poll, rows: &[Receipt]) -> Id {
    let mut h = Sha256::new();
    h.update(b"iroha.app.poll.result.v1");
    h.update(poll.session);
    h.update(poll.id());
    h.update([STAMP_BITS, poll.seats.len() as u8]);
    h.update(poll.counts);
    for row in rows {
        h.update(row.height.to_be_bytes());
        h.update(row.position.to_be_bytes());
        h.update([row.choice]);
        h.update(row.hash);
    }
    h.finalize().into()
}

pub(super) fn summary(
    world: &impl WorldReadOnly,
    poll: &Poll,
    height: u64,
) -> Result<Value, &'static str> {
    let rows = ordered(world, poll, height)?;
    let mut body = Map::new();
    body.insert("opens_ms".into(), Value::from(poll.opens));
    body.insert("closes_ms".into(), Value::from(poll.closes));
    body.insert("seats".into(), Value::from(poll.seats.len() as u64));
    body.insert("stamp_bits".into(), Value::from(u64::from(STAMP_BITS)));
    body.insert(
        "commitments".into(),
        Value::Array(
            poll.seats
                .iter()
                .map(|(_, seat)| Value::String(hex::encode(seat)))
                .collect(),
        ),
    );
    body.insert(
        "entries".into(),
        Value::Array(rows.iter().map(Receipt::row).collect()),
    );
    body.insert(
        "counts".into(),
        Value::Array(poll.counts.map(|n| Value::from(u64::from(n))).to_vec()),
    );
    body.insert(
        "root".into(),
        Value::String(hex::encode(result_root(poll, &rows))),
    );
    Ok(Value::Object(body))
}

/// Read up to two complete ballot frames from a single committed history cut.
/// Pages refer to ordered inputs. No account, nullifier or receipt can be queried.
///
/// # Errors
/// Rejects inactive polls, unoccupied pages, inconsistent records and missing blocks.
pub fn project_page(
    world: &impl WorldReadOnly,
    history: &CanonicalHistorySource<'_>,
    session: Id,
    height: u64,
    page: u8,
) -> Result<Value, &'static str> {
    if page >= 50
        || !available(world)
        || !super::threshold(world).map_err(|_| "invalid poll owner")?
    {
        return Err("poll page unavailable");
    }
    let bytes = world
        .smart_contract_state()
        .get(&key(&session))
        .ok_or("no poll")?;
    let poll = Poll::decode(session, bytes).map_err(|_| "corrupt application poll")?;
    let rows = ordered(world, &poll, height)?;
    let rows = rows
        .chunks(PAGE_SIZE)
        .nth(usize::from(page))
        .ok_or("unoccupied poll page")?;
    let frames = rows
        .iter()
        .map(|row| row.frame(history).map(Value::String))
        .collect::<Result<Vec<_>, _>>()?;
    let mut body = Map::new();
    body.insert("version".into(), Value::from(1_u64));
    body.insert("session".into(), Value::String(hex::encode(session)));
    body.insert("height".into(), Value::from(height));
    body.insert("page".into(), Value::from(u64::from(page)));
    body.insert(
        "entries".into(),
        Value::Array(rows.iter().map(Receipt::row).collect()),
    );
    body.insert("frames".into(), Value::Array(frames));
    Ok(Value::Object(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_and_casting_windows_are_bounded() {
        assert!(valid_window(0, 30 * DAY_MS, 120 * DAY_MS));
        assert!(!valid_window(0, 30 * DAY_MS + 1, 120 * DAY_MS));
        assert!(!valid_window(0, 30 * DAY_MS, 120 * DAY_MS + 1));
        assert!(!valid_window(1, 1, 2));
        assert!(!valid_window(1, 3, 3));
        assert!(!valid_window(u64::MAX, 0, 1));
    }

    #[test]
    fn result_root_matches_the_browser_receipt_transcript() {
        let poll = Poll {
            opens: 10,
            closes: 20,
            session: [17; 32],
            seats: (1..=3).map(|i| ([i; 32], [i; 128])).collect(),
            counts: [1, 1, 0],
            entries: vec![([1; 128], 0, [3; 32]), ([2; 128], 1, [4; 32])],
        };
        let a = Receipt {
            height: 7,
            position: 1,
            choice: 1,
            hash: [4; 32],
        };
        let b = Receipt {
            height: 7,
            position: 3,
            choice: 0,
            hash: [3; 32],
        };
        let root = result_root(&poll, &[a, b]);
        assert_eq!(
            hex::encode(root),
            "7671a807a293c6d257b58e56bd7ce8df29dffd176b626d56e81ec28e92e8fe0d"
        );
        assert_ne!(root, result_root(&poll, &[b, a]));
        assert_ne!(root, result_root(&poll, &[a, Receipt { position: 4, ..b }]));
    }
}
