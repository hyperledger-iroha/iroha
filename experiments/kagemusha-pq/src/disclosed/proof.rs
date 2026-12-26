//! A bounded, disclosed proof of both parent chains. No private-circuit wire
//! format, delegation, verifier key or receipt is accepted by this relation.

use super::{Grant, ots};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256, Sha384};

pub(super) const OWNERS: usize = 4;
pub(super) const EVENTS: usize = 8;
pub(super) type Head = [u8; 48];
pub(super) type Nonce = [u8; 32];
pub(super) const EMPTY: Head = [0; 48];
pub(super) const SUITE: &[u8] = if crate::EVENT_APPROVALS {
    b"KAGEMUSHA-PQ-EVENT-APPROVALS-V1"
} else {
    b"KAGEMUSHA-PQ-DISCLOSED-V1"
};
// Count each debit and each receipt separately. Leave room for closing
// the history even after redeeming the largest admissible credit.
const TRANSFER_EVENTS: usize = 4;
pub(super) const MAX_PROOF: usize = if crate::EVENT_APPROVALS {
    OWNERS * 3 + TRANSFER_EVENTS * (65 + ots::BYTES) + 1 + ots::BYTES
} else {
    OWNERS * (1 + 1 + 6 * 65 + 1 + ots::BYTES)
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Terms {
    pub from: u8,
    pub to: u8,
    pub amount: u128,
    pub fee: u128,
}

impl Terms {
    pub fn charge(self, grant: &Grant) -> Result<u128> {
        ensure!(
            self.from != self.to && self.amount != 0,
            "invalid parties or amount"
        );
        grant.entry(usize::from(self.from))?;
        grant.entry(usize::from(self.to))?;
        let charge = self
            .amount
            .checked_add(self.fee)
            .context("charge overflow")?;
        ensure!(charge <= grant.reserve(), "charge above reserve");
        Ok(charge)
    }

    pub fn commitment(self, grant: &Grant, prior: &Head, nonce: &Nonce) -> [u8; 32] {
        Sha256::new()
            .chain_update(SUITE)
            .chain_update(b"/offer")
            .chain_update(grant.root())
            .chain_update([self.from, self.to])
            .chain_update(self.amount.to_le_bytes())
            .chain_update(self.fee.to_le_bytes())
            .chain_update(prior)
            .chain_update(nonce)
            .finalize()
            .into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Boot,
    Load,
    Send {
        to: u8,
        amount: u128,
        fee: u128,
        offer: [u8; 32],
    },
    Receive {
        debit: u8,
        nonce: Nonce,
    },
    Exit,
}

impl Event {
    pub fn needs_approval(self) -> bool {
        !crate::EVENT_APPROVALS || !matches!(self, Self::Boot | Self::Load)
    }

    // The top three bits of each transfer byte discriminate its role.
    // A Receive names the exact (owner, sequence) of its second parent.
    fn put(self, dst: &mut Vec<u8>) {
        match self {
            Self::Boot => dst.push(0),
            Self::Load => dst.push(1),
            Self::Exit => dst.push(2),
            Self::Send {
                to,
                amount,
                fee,
                offer,
            } => {
                dst.push(0x20 | to);
                dst.extend(amount.to_le_bytes());
                dst.extend(fee.to_le_bytes());
                dst.extend(offer);
            }
            Self::Receive { debit, nonce } => {
                dst.push(0x40 | debit);
                dst.extend(nonce);
            }
        }
    }

    fn get(bytes: &mut &[u8]) -> Result<Self> {
        let [op] = take(bytes)?;
        Ok(match op {
            0 => Self::Boot,
            1 => Self::Load,
            2 => Self::Exit,
            0x20..=0x23 => Self::Send {
                to: op & 3,
                amount: u128::from_le_bytes(take(bytes)?),
                fee: u128::from_le_bytes(take(bytes)?),
                offer: take(bytes)?,
            },
            0x40..=0x5f => Self::Receive {
                debit: op & 31,
                nonce: take(bytes)?,
            },
            _ => bail!("unknown disclosed event"),
        })
    }
}

pub(super) fn take<const N: usize>(src: &mut &[u8]) -> Result<[u8; N]> {
    let (a, b) = src
        .split_first_chunk::<N>()
        .context("truncated proof field")?;
    *src = b;
    Ok(*a)
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Proof {
    pub rows: [Vec<Event>; OWNERS],
    pub approvals: [Vec<u8>; OWNERS],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct State {
    pub head: Head,
    pub balance: u128,
    pub payout: u128,
}

impl State {
    pub const EMPTY: Self = Self {
        head: EMPTY,
        balance: 0,
        payout: 0,
    };
}

pub(super) struct Checked {
    pub states: [Vec<State>; OWNERS],
}

impl Checked {
    pub fn tip(&self, owner: u8) -> Result<State> {
        self.states
            .get(usize::from(owner))
            .and_then(|s| s.last())
            .copied()
            .context("missing checked tip")
    }
}

impl Proof {
    fn approval_bytes(row: &[Event]) -> usize {
        let count = if crate::EVENT_APPROVALS {
            row.iter().filter(|e| e.needs_approval()).count()
        } else {
            usize::from(!row.is_empty())
        };
        count * ots::BYTES
    }

    // Apply to a single proof, never to the union of settled or seen histories.
    // pending reserves space for a debit plus credit before either is signed.
    pub fn has_capacity(&self, pending: usize) -> bool {
        if !crate::EVENT_APPROVALS {
            return true;
        }
        let mut transfers = 0;
        let mut exits = 0;
        for event in self.rows.iter().flatten() {
            match event {
                Event::Boot | Event::Load => (),
                Event::Send { .. } | Event::Receive { .. } => transfers += 1,
                Event::Exit => exits += 1,
            }
        }
        pending <= TRANSFER_EVENTS
            && transfers <= TRANSFER_EVENTS - pending
            && exits <= usize::from(pending == 0)
    }

    pub fn check_capacity(&self, pending: usize) -> Result<()> {
        ensure!(
            self.has_capacity(pending),
            "transfer approval budget exhausted"
        );
        Ok(())
    }

    pub fn row(&self, owner: u8) -> Result<&[Event]> {
        self.rows
            .get(usize::from(owner))
            .map(Vec::as_slice)
            .context("invalid owner")
    }

    pub fn tip(&self, owner: u8) -> Result<(u8, Event)> {
        let row = self.row(owner)?;
        let event = *row.last().context("missing proof owner")?;
        ensure!(row.len() <= EVENTS, "row too long");
        Ok((owner * 8 + (row.len() - 1) as u8, event))
    }

    // Only combine projections of already verified proofs. A longer prefix
    // authenticates all earlier heads, including their precise second parents.
    pub fn merge(&mut self, other: &Self) -> Result<()> {
        for (a, b) in self.rows.iter().zip(&other.rows) {
            ensure!(
                a.starts_with(b) || b.starts_with(a),
                "conflicting wallet histories"
            );
        }
        if crate::EVENT_APPROVALS {
            for (a, b) in self.approvals.iter().zip(&other.approvals) {
                ensure!(
                    a.starts_with(b) || b.starts_with(a),
                    "conflicting event approvals"
                );
            }
        }
        for i in 0..OWNERS {
            if other.rows[i].len() > self.rows[i].len() {
                self.rows[i].clone_from(&other.rows[i]);
                self.approvals[i].clone_from(&other.approvals[i]);
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check_capacity(0)?;
        let mut out = Vec::with_capacity(MAX_PROOF);
        for row in &self.rows {
            ensure!(row.len() <= EVENTS, "oversized event row");
            out.push(row.len() as u8);
        }
        for (row, sig) in self.rows.iter().zip(&self.approvals) {
            ensure!(
                sig.len() == Self::approval_bytes(row),
                "wrong approval length"
            );
            for event in row {
                match event {
                    Event::Send { to, .. } => ensure!(*to < 4, "invalid recipient"),
                    Event::Receive { debit, .. } => {
                        ensure!(*debit < 32, "invalid sender reference")
                    }
                    _ => {}
                }
                event.put(&mut out);
            }
            out.extend(sig);
        }
        ensure!(out.len() <= MAX_PROOF, "oversized disclosed proof");
        Ok(out)
    }

    pub fn decode(mut bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_PROOF, "oversized disclosed proof");
        let original = bytes;
        let lengths = take::<OWNERS>(&mut bytes)?;
        let mut p = Self::default();
        for (i, len) in lengths.into_iter().enumerate() {
            ensure!(usize::from(len) <= EVENTS, "oversized row");
            for _ in 0..len {
                p.rows[i].push(Event::get(&mut bytes)?);
            }
            let n = Self::approval_bytes(&p.rows[i]);
            let (signatures, rest) = bytes.split_at_checked(n).context("truncated approvals")?;
            p.approvals[i] = signatures.to_vec();
            bytes = rest;
        }
        ensure!(
            bytes.is_empty() && p.encode()? == original,
            "noncanonical disclosed proof"
        );
        Ok(p)
    }

    // Exactly the causal cone of one root is allowed. A DFS validates each
    // distinct node once, including both parents of every Receive. An invalid
    // reference, cycle or unrelated suffix is fatal even under a valid signature.
    pub fn replay(&self, grant: &Grant, root: u8) -> Result<Checked> {
        let mut walk = Walk {
            proof: self,
            grant,
            active: 0,
            consumed: 0,
            cache: [None; OWNERS * EVENTS],
        };
        walk.visit(self.tip(root)?.0)?;
        let mut states: [Vec<State>; OWNERS] = std::array::from_fn(|_| Vec::new());
        for (i, row) in self.rows.iter().enumerate() {
            ensure!(row.len() <= EVENTS, "too many events");
            for j in 0..row.len() {
                states[i].push(walk.cache[i * EVENTS + j].context("unreachable history")?);
            }
        }
        self.check_capacity(0)?;
        Ok(Checked { states })
    }

    pub fn verify(&self, grant: &Grant, root: u8) -> Result<Checked> {
        let checked = self.replay(grant, root)?;
        for (i, row) in checked.states.iter().enumerate() {
            let mut signatures = self.approvals[i].as_slice();
            for (q, state) in row.iter().enumerate() {
                if !self.rows[i][q].needs_approval()
                    || (!crate::EVENT_APPROVALS && q + 1 < row.len())
                {
                    continue;
                }
                let key = grant.entry(i)?;
                let (sig, rest) = signatures
                    .split_at_checked(ots::BYTES)
                    .context("missing event approval")?;
                ots::verify(&key.id, q, &key.keys[q], &state.head, sig)?;
                signatures = rest;
            }
            ensure!(signatures.is_empty(), "approval without history");
        }
        Ok(checked)
    }
}

struct Walk<'a> {
    proof: &'a Proof,
    grant: &'a Grant,
    active: u32,
    consumed: u32,
    cache: [Option<State>; OWNERS * EVENTS],
}

impl Walk<'_> {
    fn visit(&mut self, id: u8) -> Result<State> {
        let idx = usize::from(id);
        ensure!(idx < self.cache.len(), "bad parent index");
        let bit = 1u32 << idx;
        ensure!(self.active & bit == 0, "causal cycle");
        if let Some(state) = self.cache[idx] {
            return Ok(state);
        }
        self.active |= bit;
        let owner = id / 8;
        let seq = idx % EVENTS;
        let entry = self.grant.entry(usize::from(owner))?;
        let event = *self
            .proof
            .row(owner)?
            .get(seq)
            .context("missing monetary parent")?;
        ensure!(
            (seq == 0) == matches!(event, Event::Boot),
            "invalid bootstrap"
        );
        ensure!(
            seq < EVENTS - 1 || event == Event::Exit,
            "last event reserved for redemption"
        );
        let prev = if seq == 0 {
            State::EMPTY
        } else {
            self.visit(id - 1)?
        };
        // A fully spent wallet closes with a zero payout. Terminality
        // depends on the event itself, independently of the paid amount.
        ensure!(
            seq == 0 || self.proof.row(owner)?[seq - 1] != Event::Exit,
            "successor after exit"
        );
        if seq == 1 {
            ensure!(
                (entry.allowance > 0) == matches!(event, Event::Load),
                "incorrect load sequence"
            );
        }
        let mut source = EMPTY;
        let mut payout = 0;
        let balance = match event {
            Event::Boot => 0,
            Event::Load => {
                ensure!(seq == 1 && entry.allowance > 0, "load outside allowance");
                entry.allowance
            }
            Event::Send {
                to,
                amount,
                fee,
                offer,
            } => {
                let charge = Terms {
                    from: owner,
                    to,
                    amount,
                    fee,
                }
                .charge(self.grant)?;
                ensure!(offer != [0; 32], "empty quote commitment");
                ensure!(
                    !self.proof.row(owner)?[..seq].contains(&event),
                    "replayed debit"
                );
                prev.balance
                    .checked_sub(charge)
                    .context("insufficient balance")?
            }
            Event::Receive { debit, nonce } => {
                ensure!(
                    debit < 32 && debit / 8 != owner && nonce != [0; 32],
                    "invalid receive"
                );
                let send = self.visit(debit)?;
                let mask = 1u32 << debit;
                ensure!(self.consumed & mask == 0, "duplicate receive");
                self.consumed |= mask;
                let Event::Send {
                    to,
                    amount,
                    fee,
                    offer,
                } = self.proof.row(debit / 8)?[usize::from(debit % 8)]
                else {
                    bail!("credit parent is not a debit")
                };
                let terms = Terms {
                    from: debit / 8,
                    to,
                    amount,
                    fee,
                };
                ensure!(
                    to == owner && terms.commitment(self.grant, &prev.head, &nonce) == offer,
                    "quote does not open debit"
                );
                source = send.head;
                prev.balance
                    .checked_add(amount)
                    .context("balance overflow")?
            }
            Event::Exit => {
                ensure!(
                    prev.balance != 0
                        || (crate::EVENT_APPROVALS
                            && seq > 0
                            && matches!(self.proof.row(owner)?[seq - 1], Event::Send { .. })),
                    "empty redemption"
                );
                payout = prev.balance;
                0
            }
        };
        ensure!(balance <= self.grant.reserve(), "balance above reserve");
        let mut body = Vec::with_capacity(65);
        event.put(&mut body);
        let head = Sha384::new()
            .chain_update(SUITE)
            .chain_update(b"/event")
            .chain_update(self.grant.root())
            .chain_update([id])
            .chain_update(prev.head)
            .chain_update(source)
            .chain_update(balance.to_le_bytes())
            .chain_update(payout.to_le_bytes())
            .chain_update(body)
            .finalize()
            .into();
        ensure!(head != EMPTY, "empty event hash");
        let state = State {
            head,
            balance,
            payout,
        };
        self.cache[idx] = Some(state);
        self.active &= !bit;
        Ok(state)
    }
}
