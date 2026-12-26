//! Private balance openings, authenticated grants and cross-wallet transfer constraints.

use anyhow::{Result, ensure};
use plonky2::{
    field::types::{Field, PrimeField64},
    hash::hash_types::{HashOut, HashOutTarget},
    iop::{
        target::{BoolTarget, Target},
        witness::{PartialWitness, WitnessWrite},
    },
    plonk::config::Hasher,
};

use crate::{
    B, F, authorization,
    history::{self, COUNT},
    money::{Word, checked_balance, limbs},
    suite::H,
};

pub(crate) type Digest = HashOut<F>;
type HT = HashOutTarget;
pub(crate) const BOOT: u32 = 0;
pub(crate) const LOAD: u32 = 1;
pub(crate) const SEND: u32 = 2;
pub(crate) const RECEIVE: u32 = 3;
pub(crate) const REDEEM: u32 = 4;

// Public input order is immutable. Final columns after the history are the cyclic verifier key.
const ROOT: usize = 0;
const SLOT: usize = 4;
const SEQ: usize = 5;
const OP: usize = 6;
const HEAD: usize = 7;
const TAG: usize = 11;
const EVENT: usize = 15;
const HISTORY: usize = 19;
pub(crate) const WIDTH: usize = HISTORY + 4 * COUNT;

pub(crate) const OWNER: u32 = 101;
pub(crate) const LEAF: u32 = 102;
pub(crate) const NODE: u32 = 103;
const STATE: u32 = 104;
const TRANSFER: u32 = 105;
const CREDIT: u32 = 106;
const EXIT: u32 = 107;
const STEP: u32 = 108;
const INTENT: u32 = 109;

pub(crate) fn hash(domain: u32, parts: &[&[F]]) -> Digest {
    let mut input = vec![F::from_canonical_u32(domain)];
    for p in parts {
        input.extend_from_slice(p);
    }
    H::hash_no_pad(&input)
}

fn digest(b: &mut B, domain: u32, parts: &[&[Target]]) -> HT {
    let mut input = vec![b.constant(F::from_canonical_u32(domain))];
    for p in parts {
        input.extend_from_slice(p);
    }
    b.hash_n_to_hash_no_pad::<H>(input)
}

pub(crate) fn transfer_tag(
    root: Digest,
    sender: u32,
    recipient: u32,
    opening: Digest,
    nonce: Digest,
    amount: u128,
    fee: u128,
) -> Digest {
    hash(
        TRANSFER,
        &[
            &root.elements,
            &[
                F::from_canonical_u32(sender),
                F::from_canonical_u32(recipient),
            ],
            &opening.elements,
            &nonce.elements,
            &limbs(amount),
            &limbs(fee),
        ],
    )
}

pub(crate) fn credit_tag(incoming: &Statement) -> Digest {
    hash(CREDIT, &[&incoming.head.elements, &incoming.tag.elements])
}

/// Commit to the local predecessor and the operation authorized at this step.
pub(crate) fn event_digest(prev: Digest, op: u32, tag: Digest) -> Digest {
    hash(
        STEP,
        &[&prev.elements, &[F::from_canonical_u32(op)], &tag.elements],
    )
}

pub(crate) fn exit_tag(root: Digest, slot: u32, account: Digest, amount: u128) -> Digest {
    hash(
        EXIT,
        &[
            &root.elements,
            &[F::from_canonical_u32(slot)],
            &account.elements,
            &limbs(amount),
        ],
    )
}

/// A verified public statement contains no amount or balance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Statement {
    pub root: Digest,
    pub slot: u32,
    pub seq: u32,
    pub op: u32,
    pub head: Digest,
    pub tag: Digest,
    pub history: [Digest; COUNT],
}
impl Statement {
    // Decoding alone never authorizes a statement. The transport also uses
    // this projection to check canonical re-encoding before cyclic verification.
    pub(crate) fn parse(p: &[F]) -> Result<Self> {
        let h = |start| Digest {
            elements: std::array::from_fn(|i| p[start + i]),
        };
        Ok(Self {
            root: h(ROOT),
            slot: p[SLOT].to_canonical_u64().try_into()?,
            seq: p[SEQ].to_canonical_u64().try_into()?,
            op: p[OP].to_canonical_u64().try_into()?,
            head: h(HEAD),
            tag: h(TAG),
            history: std::array::from_fn(|i| h(HISTORY + 4 * i)),
        })
    }
}

/// The owner proves knowledge of a secret committed by the issuer alongside the signing key.
/// The signed registry and each recursive node use exactly the same root.
pub(crate) struct Opening {
    pub slot: u32,
    pub secret: Digest,
    pub key_id: Digest,
    pub scope: Digest,
    pub allowance: u128,
    pub tree: Digest,
    pub path: [Digest; 2],
}

#[derive(Clone, Copy)]
pub(crate) struct Step {
    pub op: u32,
    pub balance: u128,
    pub amount: u128,
    pub fee: u128,
    pub peer: u32,
    pub opening: Digest,
    pub nonce: Digest,
}
impl Step {
    pub(crate) fn empty(op: u32, balance: u128, amount: u128) -> Self {
        Self {
            op,
            balance,
            amount,
            fee: 0,
            peer: 0,
            opening: Digest::ZERO,
            nonce: Digest::ZERO,
        }
    }
}

pub(crate) struct Inputs {
    op: Target,
    slot: Target,
    peer: Target,
    secret: HT,
    tree: HT,
    authorization: authorization::Targets,
    key_id: HT,
    scope: HT,
    path: [HT; 2],
    opening: HT,
    nonce: HT,
    allowance: Word,
    old: Word,
    amount: Word,
    fee: Word,
}
impl Inputs {
    pub(crate) fn new(b: &mut B) -> Self {
        Self {
            op: b.add_virtual_target(),
            slot: b.add_virtual_target(),
            peer: b.add_virtual_target(),
            secret: b.add_virtual_hash(),
            tree: b.add_virtual_hash(),
            authorization: authorization::Targets::new(b),
            key_id: b.add_virtual_hash(),
            scope: b.add_virtual_hash(),
            path: std::array::from_fn(|_| b.add_virtual_hash()),
            opening: b.add_virtual_hash(),
            nonce: b.add_virtual_hash(),
            allowance: b.add_virtual_target_arr(),
            old: b.add_virtual_target_arr(),
            amount: b.add_virtual_target_arr(),
            fee: b.add_virtual_target_arr(),
        }
    }
    pub(crate) fn set(
        &self,
        pw: &mut PartialWitness<F>,
        owner: &Opening,
        step: &Step,
        signature: &authorization::Signature,
    ) -> Result<()> {
        self.authorization.set(pw, signature)?;
        for (t, v) in [
            (self.slot, owner.slot),
            (self.op, step.op),
            (self.peer, step.peer),
        ] {
            pw.set_target(t, F::from_canonical_u32(v))?;
        }
        for (t, v) in [
            (self.secret, owner.secret),
            (self.tree, owner.tree),
            (self.key_id, owner.key_id),
            (self.scope, owner.scope),
            (self.path[0], owner.path[0]),
            (self.path[1], owner.path[1]),
            (self.opening, step.opening),
            (self.nonce, step.nonce),
        ] {
            pw.set_hash_target(t, v)?;
        }
        for (ts, v) in [
            (self.allowance, owner.allowance),
            (self.old, step.balance),
            (self.amount, step.amount),
            (self.fee, step.fee),
        ] {
            for (t, x) in ts.into_iter().zip(limbs(v)) {
                pw.set_target(t, x)?;
            }
        }
        Ok(())
    }

    fn registry_root(&self, b: &mut B) -> HT {
        let bits = b.split_le(self.slot, 2);
        for t in self.allowance {
            b.range_check(t, 32);
        }
        let owner = digest(b, OWNER, &[&self.secret.elements]);
        let mut node = digest(
            b,
            LEAF,
            &[
                &self.scope.elements,
                &[self.slot],
                &owner.elements,
                &self.key_id.elements,
                &self.allowance,
                &self.tree.elements,
            ],
        );
        for (bit, other) in bits.into_iter().zip(self.path) {
            let left = choose(b, bit, other, node);
            let right = choose(b, bit, node, other);
            node = digest(b, NODE, &[&left.elements, &right.elements]);
        }
        node
    }

    /// Return the two selectors that control verification of the local and incoming parents.
    pub(crate) fn constrain(
        &self,
        b: &mut B,
        own: &[Target],
        peer: &[Target],
    ) -> (BoolTarget, BoolTarget) {
        let zero = b.zero();
        let empty = HT {
            elements: [zero; 4],
        };
        let [boot, load, send, receive, exit] = [BOOT, LOAD, SEND, RECEIVE, REDEEM].map(|kind| {
            let value = b.constant(F::from_canonical_u32(kind));
            b.is_equal(self.op, value)
        });
        let selected = b.add_many([boot, load, send, receive, exit].map(|flag| flag.target));
        b.assert_one(selected);
        let active = b.not(boot);
        let payment = b.or(send, receive);
        let debit = b.or(send, exit);
        let root = self.registry_root(b);
        bind(b, active, root, read(own, ROOT));
        bind(b, receive, root, read(peer, ROOT));
        b.conditional_assert_eq(active.target, self.slot, own[SLOT]);
        let redeem = b.constant(F::from_canonical_u32(REDEEM));
        let closed = b.is_equal(own[OP], redeem);
        b.conditional_assert_eq(active.target, closed.target, zero);
        let prev = choose(b, active, read(own, HEAD), empty);
        let old = digest(
            b,
            STATE,
            &[
                &root.elements,
                &self.secret.elements,
                &[self.slot, own[SEQ]],
                &self.old,
                &read(own, EVENT).elements,
            ],
        );
        bind(b, active, old, prev);
        let one = b.one();
        let next = b.add(own[SEQ], one);
        let seq = b.select(boot, zero, next);
        let last = b.constant(F::from_canonical_usize(history::EVENTS - 1));
        let terminal = b.is_equal(seq, last);
        b.conditional_assert_eq(terminal.target, exit.target, one);
        bind(b, exit, self.opening, self.key_id);
        // Only the immediate successor of a zero-balance Bootstrap can consume the grant.
        b.conditional_assert_eq(load.target, own[OP], zero);
        for (limb, grant) in self.amount.into_iter().zip(self.allowance) {
            b.conditional_assert_eq(load.target, limb, grant);
        }

        b.range_check(self.peer, 2);
        let same = b.is_equal(self.slot, self.peer);
        b.conditional_assert_eq(payment.target, same.target, zero);
        let sender = b.select(receive, self.peer, self.slot);
        let recipient = b.select(receive, self.slot, self.peer);
        let opening = choose(b, receive, prev, self.opening);
        let terms = digest(
            b,
            TRANSFER,
            &[
                &root.elements,
                &[sender, recipient],
                &opening.elements,
                &self.nonce.elements,
                &self.amount,
                &self.fee,
            ],
        );
        let sent = b.constant(F::from_canonical_u32(SEND));
        b.conditional_assert_eq(receive.target, peer[OP], sent);
        b.conditional_assert_eq(receive.target, peer[SLOT], self.peer);
        bind(b, receive, read(peer, TAG), terms);
        let receipt = digest(b, CREDIT, &[&read(peer, HEAD).elements, &terms.elements]);
        let redemption = digest(
            b,
            EXIT,
            &[
                &root.elements,
                &[self.slot],
                &self.opening.elements,
                &self.amount,
            ],
        );
        let tag = choose(b, send, terms, empty);
        let tag = choose(b, receive, receipt, tag);
        let tag = choose(b, exit, redemption, tag);

        // The receiver proves the same fee in the Send tag but pays none of it.
        let charged = self.fee.map(|t| {
            b.range_check(t, 32);
            b.conditional_assert_eq(exit.target, t, zero);
            b.select(receive, zero, t)
        });
        let new = checked_balance(b, self.old, self.amount, charged, boot, debit);
        for t in new {
            b.conditional_assert_eq(exit.target, t, zero);
        }
        let event = digest(b, STEP, &[&prev.elements, &[self.op], &tag.elements]);
        let head = digest(
            b,
            STATE,
            &[
                &root.elements,
                &self.secret.elements,
                &[self.slot, seq],
                &new,
                &event.elements,
            ],
        );
        let own_history =
            std::array::from_fn(|i| choose(b, active, read(own, HISTORY + 4 * i), empty));
        let peer_history = std::array::from_fn(|i| read(peer, HISTORY + 4 * i));
        let history = history::extend(b, own_history, peer_history, receive, self.slot, seq, head);
        // The signature is checked against the exact constrained statement,
        // including every imported row. No message or leaf index is provided
        // by the prover. The cyclic key is separately pinned by the grant.
        let mut statement = Vec::with_capacity(WIDTH);
        statement.extend_from_slice(&root.elements);
        statement.extend_from_slice(&[self.slot, seq, self.op]);
        for value in [head, tag, event].into_iter().chain(history) {
            statement.extend_from_slice(&value.elements);
        }
        assert_eq!(statement.len(), WIDTH);
        let message = digest(b, INTENT, &[&statement]);
        self.authorization.constrain(b, seq, message, self.tree);
        b.register_public_inputs(&statement);
        assert_eq!(b.num_public_inputs(), WIDTH);
        (active, receive)
    }
}
fn read(row: &[Target], offset: usize) -> HT {
    HT {
        elements: std::array::from_fn(|i| row[offset + i]),
    }
}
fn choose(b: &mut B, yes: BoolTarget, left: HT, right: HT) -> HT {
    HT {
        elements: std::array::from_fn(|i| b.select(yes, left.elements[i], right.elements[i])),
    }
}
fn bind(b: &mut B, when: BoolTarget, a: HT, c: HT) {
    for (x, y) in a.elements.into_iter().zip(c.elements) {
        b.conditional_assert_eq(when.target, x, y);
    }
}

/// Independently construct the exact statement to authorize before proving.
/// The signer sees one fixed-length digest covering the grant, sequence,
/// operation, tags, state and every history cell in the circuit's public order.
pub(crate) struct Intent {
    pub statement: Statement,
    event: Digest,
}

impl Intent {
    pub(crate) fn message(&self) -> Digest {
        let s = &self.statement;
        let mut input = Vec::with_capacity(WIDTH);
        input.extend_from_slice(&s.root.elements);
        input.extend([s.slot, s.seq, s.op].map(F::from_canonical_u32));
        for value in [s.head, s.tag, self.event].iter().chain(&s.history) {
            input.extend_from_slice(&value.elements);
        }
        assert_eq!(input.len(), WIDTH);
        hash(INTENT, &[&input])
    }

    pub(crate) fn new(
        root: Digest,
        owner: &Opening,
        step: Step,
        prior: Option<&Statement>,
        incoming: Option<&Statement>,
    ) -> Result<Self> {
        let slot = owner.slot;
        let op = step.op;
        ensure!(
            prior.is_some() == (op != BOOT) && incoming.is_some() == (op == RECEIVE),
            "wrong intent parents"
        );
        let (prev, seq, mut history) = if let Some(p) = prior {
            ensure!(
                p.root == root && p.slot == slot && p.op != REDEEM,
                "invalid local predecessor"
            );
            (
                p.head,
                p.seq
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("sequence overflow"))?,
                p.history,
            )
        } else {
            (Digest::ZERO, 0, [Digest::ZERO; COUNT])
        };
        ensure!(
            (slot as usize) < history::WALLETS
                && (seq as usize) < history::EVENTS
                && (op == REDEEM || (seq as usize) + 1 < history::EVENTS),
            "invalid event position"
        );
        ensure!((op == BOOT) == (step.amount == 0), "invalid event amount");
        ensure!(
            matches!(op, SEND | RECEIVE) || step.fee == 0,
            "unexpected fee"
        );
        if matches!(op, SEND | RECEIVE) {
            ensure!(
                (step.peer as usize) < history::WALLETS
                    && step.peer != slot
                    && (op != RECEIVE || step.opening == prev),
                "invalid counterparty or opening"
            );
        }
        let (tag, balance) = match op {
            BOOT => {
                ensure!(step.balance == 0, "nonempty initial state");
                (Digest::ZERO, Some(0))
            }
            LOAD => {
                ensure!(
                    prior.is_some_and(|p| p.op == BOOT)
                        && step.balance == 0
                        && step.amount == owner.allowance,
                    "invalid load"
                );
                (Digest::ZERO, Some(step.amount))
            }
            SEND => {
                let tag = transfer_tag(
                    root,
                    slot,
                    step.peer,
                    step.opening,
                    step.nonce,
                    step.amount,
                    step.fee,
                );
                (
                    tag,
                    step.balance
                        .checked_sub(step.amount)
                        .and_then(|b| b.checked_sub(step.fee)),
                )
            }
            RECEIVE => {
                let sent = incoming.ok_or_else(|| anyhow::anyhow!("missing sender"))?;
                ensure!(
                    sent.op == SEND
                        && sent.root == root
                        && sent.slot == step.peer
                        && sent.tag
                            == transfer_tag(
                                root,
                                step.peer,
                                slot,
                                prev,
                                step.nonce,
                                step.amount,
                                step.fee
                            ),
                    "wrong debit intent"
                );
                history::merge(&mut history, &sent.history)?;
                (credit_tag(sent), step.balance.checked_add(step.amount))
            }
            REDEEM => {
                ensure!(
                    step.amount == step.balance && step.opening == owner.key_id,
                    "invalid exit intent"
                );
                (exit_tag(root, slot, owner.key_id, step.amount), Some(0))
            }
            _ => anyhow::bail!("invalid authorization operation"),
        };
        let balance = balance.ok_or_else(|| anyhow::anyhow!("invalid authorized balance"))?;
        let event = event_digest(prev, op, tag);
        let head = hash(
            STATE,
            &[
                &root.elements,
                &owner.secret.elements,
                &[F::from_canonical_u32(slot), F::from_canonical_u32(seq)],
                &limbs(balance),
                &event.elements,
            ],
        );
        let position = slot as usize * history::EVENTS + seq as usize;
        ensure!(
            head != Digest::ZERO && history[position] == Digest::ZERO,
            "occupied event position"
        );
        history[position] = head;
        Ok(Self {
            statement: Statement {
                root,
                slot,
                seq,
                op,
                head,
                tag,
                history,
            },
            event,
        })
    }
}
