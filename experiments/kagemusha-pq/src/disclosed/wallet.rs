//! In-memory software owners and offline settlement for the disclosed study.
//! TODO: atomic rollback-resistant storage is required for one-use custody.

use super::{
    Grant,
    frame::{FrameV1, Quote},
    grant::Proposal,
    ots,
    proof::{Checked, EVENTS, Event, OWNERS, Proof, State, Terms},
};
use crate::auth::{Domain, Key};
use anyhow::{Context, Result, anyhow, ensure};

pub(super) struct Owner {
    pub key: Key,
    keys: ots::Keys,
}
impl Owner {
    pub fn generate() -> Result<Self> {
        Ok(Self {
            key: Key::generate()?,
            keys: ots::Keys::generate()?,
        })
    }
    pub fn proposal(&self, allowance: u128) -> Proposal {
        Proposal {
            key: self.key.public_key(),
            id: self.keys.id(),
            keys: self.keys.public_keys(),
            allowance,
        }
    }
}

pub(super) struct Transfer {
    pub request: Vec<u8>,
    pub payment: Vec<u8>,
    pub credit: Vec<u8>,
}

fn payment_proof(
    g: &Grant,
    quote: &Quote,
    request: &[u8],
    payment: &[u8],
) -> Result<(Proof, State)> {
    let f = FrameV1::open(g, Domain::Payment, request, payment)?;
    let t = quote.terms;
    ensure!(f.slot == t.from, "payment from wrong owner");
    let p = Proof::decode(&f.body)?;
    ensure!(
        p.tip(t.from)?.1
            == Event::Send {
                to: t.to,
                amount: t.amount,
                fee: t.fee,
                offer: t.commitment(g, &quote.prior, &quote.nonce)
            },
        "debit does not match quote"
    );
    let state = p.verify(g, t.from)?.tip(t.from)?;
    quote.preflight(&p, true)?;
    Ok((p, state))
}

// Verify from the original three frames, with no cached balance or prior
// receipt. Every mutable holder uses the same public verifier.
pub(super) fn verify_transfer(
    g: &Grant,
    request: &[u8],
    payment: &[u8],
    credit: &[u8],
) -> Result<Terms> {
    Ok(checked_transfer(g, request, payment, credit)?.0)
}

fn checked_transfer(
    g: &Grant,
    request: &[u8],
    payment: &[u8],
    credit: &[u8],
) -> Result<(Terms, Proof)> {
    let quote = Quote::open(g, request)?;
    let t = quote.terms;
    let (debit, state) = payment_proof(g, &quote, request, payment)?;
    let f = FrameV1::open(g, Domain::Credit, payment, credit)?;
    ensure!(f.slot == t.to, "credit from wrong owner");
    let p = Proof::decode(&f.body)?;
    let send = debit.tip(t.from)?.0;
    ensure!(
        p.tip(t.to)?.1
            == Event::Receive {
                debit: send,
                nonce: quote.nonce
            },
        "wrong credit parent"
    );
    let checked = p.verify(g, t.to)?;
    let row = &checked.states[usize::from(t.to)];
    ensure!(
        row.len() >= 2 && row[row.len() - 2].head == quote.prior,
        "wrong recipient predecessor"
    );
    ensure!(
        checked.tip(t.from)?.head == state.head,
        "credit uses a different debit"
    );
    // Reconstruct the exact receipt including all original authorization
    // bytes so an equal head cannot silently substitute other signatures.
    if let Some(mut expected) = quote.history {
        expected.merge(&debit)?;
        let i = usize::from(t.to);
        expected.rows[i].push(p.tip(t.to)?.1);
        let last = p.approvals[i]
            .last_chunk::<{ ots::BYTES }>()
            .context("missing receipt approval")?;
        expected.approvals[i].extend_from_slice(last);
        ensure!(p == expected, "unexpected receipt history");
    }
    Ok((t, p))
}

enum Pending {
    Idle,
    Request(Terms, Vec<u8>),
    Payment(Terms, Vec<u8>, Vec<u8>),
    // If an error occurs after consuming a one-time key, fail closed.
    Locked,
}

pub(super) struct Wallet<'a> {
    grant: &'a Grant,
    owner: Owner,
    slot: u8,
    proof: Proof,
    // Authenticated receipt histories, also when outside our causal proof.
    // Never transmitted. A remote later tip cannot erase an observed fork.
    seen: Proof,
    state: State,
    pending: Pending,
    // Bound by the number of committed Receive events (at most six).
    receipts: Vec<(Vec<u8>, Vec<u8>)>,
    exit: Option<Vec<u8>>,
}

impl<'a> Wallet<'a> {
    pub fn bootstrap(grant: &'a Grant, slot: u8, owner: Owner) -> Result<Self> {
        let entry = grant.entry(usize::from(slot))?;
        ensure!(
            entry.key == owner.key.public_key()
                && entry.id == owner.keys.id()
                && entry.keys == owner.keys.public_keys(),
            "wrong owner enrollment"
        );
        let mut w = Self {
            grant,
            owner,
            slot,
            proof: Proof::default(),
            seen: Proof::default(),
            state: State::EMPTY,
            pending: Pending::Idle,
            receipts: Vec::new(),
            exit: None,
        };
        w.advance(Event::Boot, None, None)?;
        Ok(w)
    }
    pub fn balance(&self) -> u128 {
        self.state.balance
    }

    // Validate both inputs and the resulting closure before consuming any
    // key. From signing through publication the state is fail-closed.
    fn advance(
        &mut self,
        event: Event,
        source: Option<&Proof>,
        frame: Option<(Domain, &[u8])>,
    ) -> Result<Vec<u8>> {
        let mut p = self.proof.clone();
        if let Some(source) = source {
            p.merge(source)?;
        }
        let i = usize::from(self.slot);
        ensure!(
            p.rows[i] == self.proof.rows[i],
            "peer supplied a newer local history"
        );
        let q = p.rows[i].len();
        ensure!(q < EVENTS, "event budget exhausted");
        p.rows[i].push(event);
        let next = p.replay(self.grant, self.slot)?.tip(self.slot)?;
        let mut observed = self.seen.clone();
        observed.merge(&p)?;
        self.pending = Pending::Locked;
        if event.needs_approval() {
            let signature = self.owner.keys.sign(q, &next.head)?;
            if crate::EVENT_APPROVALS {
                p.approvals[i].extend(signature);
            } else {
                p.approvals[i] = signature;
            }
        } else {
            self.owner.keys.retire(q)?;
        }
        p.verify(self.grant, self.slot)?;
        observed.approvals[i].clone_from(&p.approvals[i]);
        let bytes = if let Some((role, parent)) = frame {
            FrameV1::seal(
                self.grant,
                &self.owner.key,
                self.slot,
                role,
                parent,
                p.encode()?,
            )?
        } else {
            Vec::new()
        };
        self.seen = observed;
        self.proof = p;
        self.state = next;
        self.pending = Pending::Idle;
        Ok(bytes)
    }

    pub fn load(&mut self) -> Result<()> {
        ensure!(
            matches!(self.pending, Pending::Idle) && self.exit.is_none(),
            "wallet busy"
        );
        self.advance(Event::Load, None, None)?;
        Ok(())
    }
    pub fn request(&mut self, t: Terms) -> Result<Vec<u8>> {
        if let Pending::Request(old, ref bytes) = self.pending {
            ensure!(old == t, "different pending request");
            return Ok(bytes.clone());
        }
        let row = self.proof.row(self.slot)?;
        let allowance = self.grant.entry(usize::from(self.slot))?.allowance;
        ensure!(
            matches!(self.pending, Pending::Idle) && self.exit.is_none() && self.slot == t.to,
            "request unavailable"
        );
        ensure!(
            row.len() < EVENTS - 1 && (allowance == 0 || row.len() >= 2),
            "load first or redeem"
        );
        self.proof.check_capacity(2)?;
        let charge = t.charge(self.grant)?;
        ensure!(
            self.balance()
                .checked_add(charge)
                .is_some_and(|n| n <= self.grant.reserve()),
            "impossible request"
        );
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| anyhow!("nonce entropy unavailable"))?;
        ensure!(nonce != [0; 32], "empty nonce");
        let bytes = Quote {
            terms: t,
            prior: self.state.head,
            nonce,
            history: crate::EVENT_APPROVALS.then(|| self.proof.clone()),
        }
        .seal(self.grant, &self.owner.key)?;
        self.pending = Pending::Request(t, bytes.clone());
        Ok(bytes)
    }
    pub fn send(&mut self, request: &[u8], terms: Terms) -> Result<Vec<u8>> {
        if let Pending::Payment(old, ref req, ref bytes) = self.pending {
            ensure!(terms == old && request == req, "different pending debit");
            return Ok(bytes.clone());
        }
        ensure!(
            matches!(self.pending, Pending::Idle) && self.exit.is_none() && terms.from == self.slot,
            "send unavailable"
        );
        let quote = Quote::open(self.grant, request)?;
        ensure!(terms == quote.terms, "unapproved debit terms");
        if let Some(history) = &quote.history {
            ensure!(
                history.row(terms.to)?.starts_with(self.seen.row(terms.to)?),
                "recipient predates acknowledged history"
            );
            self.seen.clone().merge(history)?;
        }
        quote.preflight(&self.proof, false)?;
        let event = Event::Send {
            to: terms.to,
            amount: terms.amount,
            fee: terms.fee,
            offer: terms.commitment(self.grant, &quote.prior, &quote.nonce),
        };
        let bytes = self.advance(event, None, Some((Domain::Payment, request)))?;
        self.pending = Pending::Payment(terms, request.to_vec(), bytes.clone());
        Ok(bytes)
    }

    // A payer may certify permanent exhaustion, never a transient
    // balance error. The signature binds the exact reserved request.
    pub fn refusal(&self, request: &[u8]) -> Result<Vec<u8>> {
        let quote = Quote::open(self.grant, request)?;
        ensure!(
            quote.terms.from == self.slot && matches!(self.pending, Pending::Idle),
            "refusal unavailable"
        );
        quote.prove_exhaustion(self.grant, &self.proof)?;
        FrameV1::seal(
            self.grant,
            &self.owner.key,
            self.slot,
            Domain::OwnerPrefix,
            request,
            self.proof.encode()?,
        )
    }

    pub fn release_request(&mut self, refusal: &[u8]) -> Result<()> {
        let Pending::Request(terms, ref request) = self.pending else {
            anyhow::bail!("no reserved quote");
        };
        let frame = FrameV1::open(self.grant, Domain::OwnerPrefix, request, refusal)?;
        ensure!(frame.slot == terms.from, "wrong refusing payer");
        let quote = Quote::open(self.grant, request)?;
        let payer = Proof::decode(&frame.body)?;
        payer.verify(self.grant, frame.slot)?;
        ensure!(
            payer
                .row(terms.from)?
                .starts_with(self.seen.row(terms.from)?),
            "refusal predates observed history"
        );
        quote.prove_exhaustion(self.grant, &payer)?;
        self.seen.merge(&payer)?;
        self.pending = Pending::Idle;
        Ok(())
    }

    pub fn receive(&mut self, payment: &[u8]) -> Result<Vec<u8>> {
        if let Some((_, credit)) = self.receipts.iter().find(|(paid, _)| paid == payment) {
            return Ok(credit.clone());
        }
        let Pending::Request(terms, ref request) = self.pending else {
            anyhow::bail!("no reserved quote");
        };
        let quote = Quote::open(self.grant, request)?;
        ensure!(
            quote.terms == terms && quote.prior == self.state.head,
            "stale quote"
        );
        let (source, _) = payment_proof(self.grant, &quote, request, payment)?;
        let event = Event::Receive {
            debit: source.tip(terms.from)?.0,
            nonce: quote.nonce,
        };
        let bytes = self.advance(event, Some(&source), Some((Domain::Credit, payment)))?;
        self.receipts.push((payment.to_vec(), bytes.clone()));
        Ok(bytes)
    }

    pub fn acknowledge(&mut self, credit: &[u8]) -> Result<()> {
        let Pending::Payment(terms, ref request, ref payment) = self.pending else {
            anyhow::bail!("no pending debit");
        };
        let (verified, proof) = checked_transfer(self.grant, request, payment, credit)?;
        ensure!(verified == terms, "unexpected credit");
        self.seen.merge(&proof)?;
        self.pending = Pending::Idle;
        Ok(())
    }

    pub fn redeem(&mut self) -> Result<Vec<u8>> {
        if let Some(exit) = &self.exit {
            return Ok(exit.clone());
        }
        ensure!(matches!(self.pending, Pending::Idle), "wallet busy");
        let bytes = self.advance(Event::Exit, None, Some((Domain::Redemption, &[])))?;
        self.exit = Some(bytes.clone());
        Ok(bytes)
    }
}

// Reconcile a set of independently verified exit histories. Check all
// conflicts and the remaining reserve before publishing any change.
pub(super) struct Book<'a> {
    grant: &'a Grant,
    history: Proof,
    paid: [bool; OWNERS],
    pub remaining: u128,
}
impl<'a> Book<'a> {
    pub fn new(grant: &'a Grant) -> Self {
        Self {
            grant,
            history: Proof::default(),
            paid: [false; OWNERS],
            remaining: grant.reserve(),
        }
    }
    // Both parties must have closed and the signed receipt's complete
    // causal history must occur in the accepted exits. Compatibility
    // with a shorter (or absent) prefix alone is insufficient.
    pub fn cover(&self, leg: &Transfer) -> Result<Terms> {
        let (t, proof) = checked_transfer(self.grant, &leg.request, &leg.payment, &leg.credit)?;
        ensure!(
            self.paid[usize::from(t.from)] && self.paid[usize::from(t.to)],
            "unsettled transfer"
        );
        ensure!(
            self.history
                .rows
                .iter()
                .zip(&proof.rows)
                .all(|(row, prior)| row.starts_with(prior)),
            "transfer outside settled history"
        );
        if crate::EVENT_APPROVALS {
            ensure!(
                self.history
                    .approvals
                    .iter()
                    .zip(&proof.approvals)
                    .all(|(settled, prior)| settled.starts_with(prior)),
                "approval outside settled history"
            );
        }
        Ok(t)
    }

    pub fn settle(&mut self, exit: &[u8]) -> Result<(u8, u128)> {
        let f = FrameV1::open(self.grant, Domain::Redemption, &[], exit)?;
        let i = usize::from(f.slot);
        ensure!(!self.paid[i], "duplicate redemption");
        let p = Proof::decode(&f.body)?;
        ensure!(p.tip(f.slot)?.1 == Event::Exit, "not a redemption");
        let Checked { states } = p.verify(self.grant, f.slot)?;
        let payout = states[i].last().context("missing exit")?.payout;
        let remaining = self
            .remaining
            .checked_sub(payout)
            .context("overdrawn grant")?;
        let mut next = self.history.clone();
        next.merge(&p)?;
        self.history = next;
        self.remaining = remaining;
        self.paid[i] = true;
        Ok((f.slot, payout))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{allocate, exchange};
    use super::*;

    #[test]
    fn receipts_are_remembered_without_becoming_unrelated_dependencies() -> Result<()> {
        let allocation = allocate([70, 30, 0, 0])?;
        let grant = &allocation.grant;
        let [a, b, _, _] = allocation.owners;
        let mut a = Wallet::bootstrap(grant, 0, a)?;
        let mut b = Wallet::bootstrap(grant, 1, b)?;
        a.load()?;
        b.load()?;
        let prior = b.state.head;
        let history = b.proof.clone();
        let terms = Terms {
            from: 0,
            to: 1,
            amount: 7,
            fee: 1,
        };
        let first = exchange(&mut a, &mut b, terms, "first")?;
        assert!(a.proof.rows[1].is_empty());
        assert_eq!(a.seen.rows[1], b.proof.rows[1]);
        // A correctly signed, fresh nonce on a prefix that predates the receipt.
        let stale = Quote {
            terms,
            prior,
            nonce: [13; 32],
            history: crate::EVENT_APPROVALS.then_some(history),
        }
        .seal(grant, &b.owner.key)?;
        Quote::open(grant, &stale)?;
        if crate::EVENT_APPROVALS {
            assert_eq!(
                a.send(&stale, terms).unwrap_err().to_string(),
                "recipient predates acknowledged history"
            );
            assert_eq!(a.balance(), 62);
        }
        let mut fork = b.proof.clone();
        fork.rows[1][2] = Event::Send {
            to: 2,
            amount: 1,
            fee: 0,
            offer: [7; 32],
        };
        let saved = a.seen.clone();
        assert!(a.seen.merge(&fork).is_err());
        assert_eq!(a.seen, saved);
        let second = exchange(&mut a, &mut b, terms, "second")?;
        assert_eq!(a.seen.rows[1], b.proof.rows[1]);
        let mut book = Book::new(grant);
        assert_eq!(book.settle(&a.redeem()?)?, (0, 54));
        assert_eq!(book.settle(&b.redeem()?)?, (1, 44));
        assert_eq!(book.cover(&first)?, terms);
        assert_eq!(book.cover(&second)?, terms);
        if crate::EVENT_APPROVALS {
            book.history.approvals[0][36] ^= 1;
            assert_eq!(
                book.cover(&first).unwrap_err().to_string(),
                "approval outside settled history"
            );
        }
        Ok(())
    }

    #[test]
    fn preflight_preserves_the_exit_and_one_time_key_at_capacity() -> Result<()> {
        let allocation = allocate([100, 0, 0, 0])?;
        let grant = &allocation.grant;
        let [a, b, c, _] = allocation.owners;
        let mut a = Wallet::bootstrap(grant, 0, a)?;
        let mut b = Wallet::bootstrap(grant, 1, b)?;
        let mut c = Wallet::bootstrap(grant, 2, c)?;
        a.load()?;
        let first = exchange(&mut a, &mut b, super::super::FIRST, "first")?;
        let second = exchange(&mut b, &mut a, super::super::SECOND, "second")?;
        let terms = Terms {
            from: 0,
            to: 2,
            amount: 2,
            fee: 0,
        };
        let request = c.request(terms)?;
        let mut book = Book::new(grant);
        let payout = if crate::EVENT_APPROVALS {
            let saved = a.proof.clone();
            assert!(a.request(super::super::SECOND).is_err());
            for _ in 0..2 {
                assert_eq!(
                    a.send(&request, terms).unwrap_err().to_string(),
                    "transfer approval budget exhausted"
                );
                assert_eq!(a.balance(), 94);
                assert_eq!(a.proof, saved);
            }
            // Neither incoming nor outgoing requests have consumed the exit key.
            94
        } else {
            let payment = a.send(&request, terms)?;
            a.acknowledge(&c.receive(&payment)?)?;
            assert_eq!(book.settle(&c.redeem()?)?, (2, 2));
            92
        };
        assert_eq!(book.settle(&a.redeem()?)?, (0, payout));
        assert_eq!(book.settle(&b.redeem()?)?, (1, 5));
        assert_eq!(book.cover(&first)?, super::super::FIRST);
        assert_eq!(book.cover(&second)?, super::super::SECOND);
        assert_eq!(book.remaining, 1);
        Ok(())
    }

    #[test]
    fn later_exit_approval_cannot_establish_coverage_of_an_unrelated_credit() -> Result<()> {
        let allocation = allocate([70, 30, 0, 0])?;
        let grant = &allocation.grant;
        let [a, b, _, _] = allocation.owners;
        let mut a = Wallet::bootstrap(grant, 0, a)?;
        let mut b = Wallet::bootstrap(grant, 1, b)?;
        a.load()?;
        b.load()?;
        let leg = exchange(
            &mut a,
            &mut b,
            Terms {
                from: 0,
                to: 1,
                amount: 9,
                fee: 1,
            },
            "coverage",
        )?;
        let mut book = Book::new(grant);
        // Two later prefix endorsements are individually valid but omit
        // both sides of the earlier transfer. No one-time key is reused.
        for mut wallet in [a, b] {
            let i = usize::from(wallet.slot);
            let mut fork = Proof::default();
            fork.rows[i] = vec![
                Event::Boot,
                Event::Load,
                Event::Send {
                    to: 2,
                    amount: 1,
                    fee: 0,
                    offer: [7; 32],
                },
                Event::Exit,
            ];
            let head = fork.replay(grant, wallet.slot)?.tip(wallet.slot)?.head;
            if crate::EVENT_APPROVALS {
                fork.approvals[i].clone_from(&wallet.proof.approvals[i]);
            }
            fork.approvals[i].extend(wallet.owner.keys.sign(3, &head)?);
            let note = FrameV1::seal(
                grant,
                &wallet.owner.key,
                wallet.slot,
                Domain::Redemption,
                &[],
                fork.encode()?,
            )?;
            if crate::EVENT_APPROVALS {
                assert!(book.settle(&note).is_err());
            } else {
                book.settle(&note)?;
            }
        }
        if crate::EVENT_APPROVALS {
            assert_eq!(book.remaining, 100);
            assert!(book.cover(&leg).is_err());
            return Ok(());
        }
        assert_eq!(
            book.cover(&leg).unwrap_err().to_string(),
            "transfer outside settled history"
        );
        assert_eq!(book.remaining, 2);
        Ok(())
    }
}
