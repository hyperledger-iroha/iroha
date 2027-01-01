//! Replay shell for scripts/formal/fastpq_ledger_replay.py.
//! The script inserts unchanged Rust bodies at each source marker.
//! Inputs are projections of fully covered transactions in prepared order.
use iroha_crypto::Hash;
use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

type Key = [u8; 32];
type Value = NonZeroUsize;
type HistoryReader<'a> = History;

/// The logical content of the sorted runs. Lookups return the height by value.
#[derive(Default)]
struct History(BTreeMap<Key, Value>);
impl History {
    fn get<Q>(&self, key: &Q) -> Option<Value>
    where
        Key: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.0.get(key).copied()
    }
}

struct Payload(Vec<u8>);
struct Identities {
    entrypoint_hash: Key,
}
struct InputsChecked;
impl InputsChecked {
    fn covers(&self, _: &Payload) -> bool {
        true
    }
}
impl Payload {
    fn try_hash_as_entrypoint(&self) -> Result<Key, ()> {
        let mut bytes = vec![0u8; 4];
        let mut n = self.0.len();
        while n >= 128 {
            bytes.push((n as u8) | 128);
            n >>= 7;
        }
        bytes.push(n as u8);
        bytes.extend_from_slice(&self.0);
        Ok(Hash::new(bytes).into())
    }

    fn block_input_identities(&self, _: &InputsChecked) -> Option<Identities> {
        Some(Identities {
            entrypoint_hash: self.try_hash_as_entrypoint().ok()?,
        })
    }
}
struct Reveal {
    envelope: Key,
    intent: Payload,
    authorized: bool,
}
impl Reveal {
    fn signed_transaction(&self) -> &Payload {
        &self.intent
    }
}

enum TransactionEntrypoint {
    External(Payload),
    SealedCommitment(Key),
    SealedReveal(Reveal),
    AnonymousBallot(Key),
}
impl TransactionEntrypoint {
    fn hash(&self) -> Key {
        match self {
            Self::External(p) => p.try_hash_as_entrypoint().unwrap(),
            Self::SealedCommitment(k) | Self::AnonymousBallot(k) => *k,
            Self::SealedReveal(r) => r.envelope,
        }
    }
    fn payload(&self) -> Option<&Payload> {
        match self {
            Self::External(p) => Some(p),
            Self::SealedReveal(r) => Some(&r.intent),
            _ => None,
        }
    }
}
trait Identified {
    type Hash;
}
impl Identified for TransactionEntrypoint {
    type Hash = Key;
}
struct HashOf;
impl HashOf {
    fn try_new(tx: &TransactionEntrypoint) -> Result<Key, ()> {
        Ok(tx.hash())
    }
}
fn carrier_encoding_refusal(_: ()) {}
fn carrier_outer_identity(entrypoint: &TransactionEntrypoint) -> Result<Option<Key>, ()> {
    // @outer
}
fn authenticated_signed_replay_alias(
    _: &(),
    _: u64,
    entrypoint: &TransactionEntrypoint,
) -> Result<Option<Key>, ()> {
    match entrypoint {
        TransactionEntrypoint::SealedReveal(r) if r.authorized => {
            r.intent.try_hash_as_entrypoint().map(Some)
        }
        _ => Ok(None),
    }
}
fn visit_keys(
    world: &(),
    height: u64,
    entrypoints: &[TransactionEntrypoint],
    mut visit: impl FnMut(Key, Option<Key>),
) -> Result<(), ()> {
    // @visitor
}
struct Block(Vec<TransactionEntrypoint>);
impl Block {
    fn external_entrypoints_slice(&self) -> &[TransactionEntrypoint] {
        &self.0
    }
}
struct Prepared<'a> {
    signed: Option<&'a Payload>,
}
#[derive(Clone)]
struct BlockInfo {
    height: Value,
    transactions: BTreeSet<Key>,
}
// @membership

#[derive(Default)]
struct Index {
    tip: Option<BlockInfo>,
    history: History,
}
impl Index {
    fn get(&self, key: &Key) -> Option<Value> {
        membership_at_cut(self.tip.as_ref(), &self.history, false, key)
    }
    fn get_each(&self, keys: &[Key], _pool: Option<&()>) -> Vec<Option<Value>> {
        keys.iter().map(|key| self.get(key)).collect()
    }
    fn update(&mut self, op: MembershipPublication) {
        match op {
            MembershipPublication::Repeated => (),
            MembershipPublication::Replace { current } => self.tip = Some(current),
            MembershipPublication::Advance { _previous, current } => {
                if let Some(tip) = _previous {
                    for key in tip.transactions {
                        self.history.0.insert(key, tip.height);
                    }
                }
                self.tip = Some(current);
            }
        }
    }
}
enum MembershipPublication {
    Repeated,
    Replace {
        current: BlockInfo,
    },
    Advance {
        _previous: Option<BlockInfo>,
        current: BlockInfo,
    },
}
enum TransactionsBlockError {
    MissingInsertBlock,
    HeightOverflow,
    HeightMismatch {
        expected_current_height: usize,
        actual_current_height: usize,
    },
}
struct Staged {
    current_block: Option<BlockInfo>,
    revert: bool,
}
impl Staged {
    fn admit(
        &self,
        previous_block: Option<BlockInfo>,
    ) -> Result<MembershipPublication, TransactionsBlockError> {
        // @publication
    }
}

fn vectors(
    block: &Block,
    prepared_txs: &[Prepared<'_>],
    transactions: &Index,
    inputs_checked: &InputsChecked,
    pool: Option<&()>,
) -> (Vec<Option<Value>>, Vec<Option<Value>>) {
    // The body names the type of its keys. Here every identity is a plain Key.
    type HashOf<T> = <T as Identified>::Hash;
    // @vectors
}
fn clear(
    committed_heights: &[Option<Value>],
    committed_carrier_heights: &[Option<Value>],
    expected_block_height: usize,
) -> bool {
    if CARRIER_TEST {
        return false;
    }
    for committed_height in committed_heights {
        if SIGNED_TEST {
            return false;
        }
    }
    true
}
fn heights(rows: &[Option<Value>]) -> String {
    rows.iter()
        .map(|h| h.map_or(0, Value::get).to_string())
        .collect::<Vec<_>>()
        .join(",")
}
fn trace(s: &mut Index, n: usize, revert: bool, block: Block, probes: &[Key]) {
    let mut keys = vec![];
    visit_keys(&(), n as u64, &block.0, |k, a| {
        keys.push(k);
        keys.extend(a);
    })
    .unwrap();
    // @sort
    let prepared: Vec<_> = block
        .0
        .iter()
        .filter_map(TransactionEntrypoint::payload)
        .map(|p| Prepared { signed: Some(p) })
        .collect();
    let (signed, carriers) = vectors(&block, &prepared, s, &InputsChecked, None);
    let ok = clear(&signed, &carriers, n);
    let hex = keys
        .iter()
        .map(|k| k.iter().map(|x| format!("{x:02x}")).collect::<String>())
        .collect::<Vec<_>>()
        .join(",");
    let op = Staged {
        current_block: Value::new(n).map(|height| BlockInfo {
            height,
            transactions: keys.into_iter().collect(),
        }),
        revert,
    }
    .admit(s.tip.clone());
    let published = op.is_ok();
    let apply = ok && published && !matches!(op, Ok(MembershipPublication::Repeated));
    if apply {
        if let Ok(pub_op) = op {
            s.update(pub_op);
        }
    } else if let Err(TransactionsBlockError::HeightMismatch {
        expected_current_height,
        actual_current_height,
    }) = op
    {
        assert_ne!(expected_current_height, actual_current_height);
    }
    let probe = |undo| {
        heights(
            &probes
                .iter()
                .map(|k| membership_at_cut(s.tip.as_ref(), &s.history, undo, k))
                .collect::<Vec<_>>(),
        )
    };
    println!(
        "{hex}|{}|{}|{ok}|{published}|{apply}|{}|{}",
        heights(&signed),
        heights(&carriers),
        probe(false),
        probe(true)
    );
}

fn payload(seed: u8) -> Payload {
    Payload(vec![seed; seed as usize])
}
fn main() {
    use TransactionEntrypoint::*;
    let mut s = Index::default();
    // @fixtures
}
