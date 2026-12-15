//! Offline protocol over a locally trusted grant. The owner lives in memory.
//! No caller can import a balance, select a verifier from a message or supply a verdict.

use crate::{
    Engine, F,
    auth::{self, Domain, Key},
    digest_bytes,
    grant::{Entry, Grant},
    history::{self, COUNT, EVENTS, WALLETS},
    recursive::Proof,
    relation::{self, BOOT, Digest, LOAD, Opening, RECEIVE, REDEEM, SEND, Statement, Step},
    wire,
};
use anyhow::{Result, anyhow, ensure};
use plonky2::field::types::Field;
use sha2::{Digest as _, Sha384};

use crate::approvals::{Approvals, MAX_BYTES};

const SIGNATURE: usize = 3309;

fn random_digest() -> Result<Digest> {
    let mut words = [F::ZERO; 4];
    for w in &mut words {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|_| anyhow!("entropy unavailable"))?;
        *w = F::from_canonical_u64(u64::from_le_bytes(bytes) >> 1);
    }
    let d = Digest { elements: words };
    ensure!(d != Digest::ZERO, "zero secret");
    Ok(d)
}

fn original<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    Ok(bytes.try_into()?)
}

fn parse_digest(bytes: &[u8]) -> Result<Digest> {
    crate::grant::decode_digest(&original(bytes)?)
}

fn signed(key: &Key, domain: Domain, fields: &[&[u8]]) -> Result<Vec<u8>> {
    let signature = key.sign(domain, fields)?;
    let mut wrapped = fields.to_vec();
    wrapped.push(&signature);
    wire::pack(domain, &wrapped)
}

fn guard_capacity(state: &Statement, closing: bool) -> Result<()> {
    ensure!(
        state.op != REDEEM && usize::try_from(state.seq)? + 1 + usize::from(!closing) < EVENTS,
        "terminal or exhausted wallet"
    );
    Ok(())
}

/// A software-only enrollment secret and independent ML-DSA key.
/// Neither is serialized or sent to the payer.
pub struct Identity {
    secret: Digest,
    key: Key,
}
impl Identity {
    /// Generate a fresh wallet from OS entropy.
    pub fn generate() -> Result<Self> {
        Ok(Self {
            secret: random_digest()?,
            key: Key::generate()?,
        })
    }
    /// Return the public enrollment candidate for issuer approval.
    pub fn entry(&self, allowance: u128) -> Entry {
        Entry {
            key: self.key.public_key(),
            owner: digest_bytes(relation::hash(relation::OWNER, &[&self.secret.elements])),
            allowance,
        }
    }
}

struct Terms {
    sender: u32,
    recipient: u32,
    opening: Digest,
    nonce: Digest,
    amount: u128,
    fee: u128,
}
impl Terms {
    fn parse(grant: &Grant, bytes: &[u8]) -> Result<Self> {
        let f = wire::unpack(
            Domain::Request,
            bytes,
            &[32, 4, 4, 32, 32, 16, 16, SIGNATURE],
        )?;
        let sender = u32::from_le_bytes(original(&f[1])?);
        let recipient = u32::from_le_bytes(original(&f[2])?);
        ensure!(
            f[0] == digest_bytes(grant.root()) && sender != recipient,
            "request scope or role"
        );
        grant.entry(sender)?;
        let key = &grant.entry(recipient)?.key;
        auth::verify(
            key,
            Domain::Request,
            &[&f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6]],
            &f[7],
        )?;
        let t = Self {
            sender,
            recipient,
            opening: parse_digest(&f[3])?,
            nonce: parse_digest(&f[4])?,
            amount: u128::from_le_bytes(original(&f[5])?),
            fee: u128::from_le_bytes(original(&f[6])?),
        };
        ensure!(
            t.amount > 0
                && t.opening != Digest::ZERO
                && t.nonce != Digest::ZERO
                && t.amount.checked_add(t.fee).is_some(),
            "invalid request terms"
        );
        Ok(t)
    }
    fn tag(&self, grant: &Grant) -> Digest {
        relation::transfer_tag(
            grant.root(),
            self.sender,
            self.recipient,
            self.opening,
            self.nonce,
            self.amount,
            self.fee,
        )
    }
}

fn verify_payment(
    engine: &Engine,
    grant: &Grant,
    t: &Terms,
    request: &[u8],
    payment: &[u8],
) -> Result<(Proof, Statement, Approvals)> {
    let f = wire::unpack(
        Domain::Payment,
        payment,
        &[48, engine.proof_bytes(), MAX_BYTES, SIGNATURE],
    )?;
    ensure!(
        f[0].as_slice() == Sha384::digest(request).as_slice(),
        "request substitution"
    );
    auth::verify(
        &grant.entry(t.sender)?.key,
        Domain::Payment,
        &[&f[0], &f[1], &f[2]],
        &f[3],
    )?;
    let (incoming, sent) = engine.read(&f[1])?;
    ensure!(
        sent.op == SEND
            && sent.root == grant.root()
            && sent.slot == t.sender
            && sent.tag == t.tag(grant),
        "foreign payment"
    );
    let approvals = Approvals::verify(grant, &sent, &f[2])?;
    Ok((incoming, sent, approvals))
}

fn verify_credit(
    engine: &Engine,
    grant: &Grant,
    t: &Terms,
    sent: &Statement,
    payment: &[u8],
    status: &[u8],
) -> Result<Statement> {
    let f = wire::unpack(
        Domain::Credit,
        status,
        &[48, engine.proof_bytes(), MAX_BYTES, SIGNATURE],
    )?;
    ensure!(
        f[0].as_slice() == Sha384::digest(payment).as_slice(),
        "payment substitution"
    );
    let recipient = t.recipient;
    auth::verify(
        &grant.entry(recipient)?.key,
        Domain::Credit,
        &[&f[0], &f[1], &f[2]],
        &f[3],
    )?;
    let (_, received) = engine.read(&f[1])?;
    ensure!(
        received.op == RECEIVE
            && received.root == grant.root()
            && received.slot == recipient
            && received.tag == relation::credit_tag(sent),
        "credit mismatch"
    );
    Approvals::verify(grant, &received, &f[2])?;
    Ok(received)
}

/// Check a public transcript under locally pinned verification data. Returns
/// (payer, payee, amount, fee). A transcript does not authorize a new credit.
pub fn verify_transfer(
    engine: &Engine,
    grant: &Grant,
    request: &[u8],
    payment: &[u8],
    status: &[u8],
) -> Result<(u32, u32, u128, u128)> {
    let (terms, _) = checked_transcript(engine, grant, request, payment, status)?;
    Ok((terms.sender, terms.recipient, terms.amount, terms.fee))
}

fn checked_transcript(
    engine: &Engine,
    grant: &Grant,
    request: &[u8],
    payment: &[u8],
    status: &[u8],
) -> Result<(Terms, Statement)> {
    ensure!(grant.circuit() == engine.key_id(), "wrong proof circuit");
    let terms = Terms::parse(grant, request)?;
    let (_, sent, _) = verify_payment(engine, grant, &terms, request, payment)?;
    let received = verify_credit(engine, grant, &terms, &sent, payment, status)?;
    ensure!(
        received.seq > 0
            && received.history[terms.recipient as usize * EVENTS + received.seq as usize - 1]
                == terms.opening,
        "wrong receive predecessor"
    );
    Ok((terms, received))
}

struct Pending {
    terms: Terms,
    payment: Vec<u8>,
}

/// Volatile experimental wallet. A single owner serializes updates. This does not
/// provide crash recovery or the hardware guarantee against copying a spending secret.
pub struct Wallet<'a> {
    engine: &'a Engine,
    grant: &'a Grant,
    owner: Opening,
    key: Key,
    balance: u128,
    proof: Proof,
    state: Statement,
    approvals: Approvals,
    requested: Option<Vec<u8>>,
    redemption: Option<Vec<u8>>,
    pending: Option<Pending>,
    paid: Vec<Digest>,
    credits: Vec<([u8; 48], Vec<u8>)>,
}

impl<'a> Wallet<'a> {
    /// Prove enrollment and an empty balance for the independently approved slot.
    pub fn bootstrap(
        engine: &'a Engine,
        grant: &'a Grant,
        slot: u32,
        id: Identity,
    ) -> Result<Self> {
        ensure!(
            grant.circuit() == engine.key_id() && grant.entry(slot)?.key == id.key.public_key(),
            "wrong installation or signer"
        );
        let owner = grant.opening(slot, id.secret)?;
        let proof = engine.prove(&owner, &Step::empty(BOOT, 0, 0), None, None)?;
        let state = Statement::parse(&proof.public_inputs)?;
        ensure!(
            state.root == grant.root() && state.slot == slot && state.op == BOOT,
            "bootstrap mismatch"
        );
        Ok(Self {
            engine,
            grant,
            owner,
            approvals: Approvals::default().extend(None, &id.key, &state)?,
            key: id.key,
            balance: 0,
            proof,
            state,
            requested: None,
            redemption: None,
            pending: None,
            paid: Vec::new(),
            credits: Vec::new(),
        })
    }

    /// Spendable units retained by this local owner.
    pub fn balance(&self) -> u128 {
        self.balance
    }

    /// Sequence number authenticated by the latest proof, starting at zero.
    pub fn sequence(&self) -> u32 {
        self.state.seq
    }

    /// One issuer-authorized Load, immediately after Bootstrap.
    pub fn load(&mut self) -> Result<()> {
        self.ready(false)?;
        let amount = self.owner.allowance;
        ensure!(
            self.state.op == BOOT && amount != 0,
            "grant consumed or empty"
        );
        let (proof, state) = self.advance(&Step::empty(LOAD, self.balance, amount), None)?;
        let approvals = self.approvals.extend(None, &self.key, &state)?;
        self.commit(proof, state, amount, approvals);
        Ok(())
    }

    fn ready(&self, closing: bool) -> Result<()> {
        guard_capacity(&self.state, closing)?;
        ensure!(
            self.pending.is_none() && self.requested.is_none(),
            "operation already reserved"
        );
        Ok(())
    }
    fn advance(&self, step: &Step, incoming: Option<&Proof>) -> Result<(Proof, Statement)> {
        guard_capacity(&self.state, step.op == REDEEM)?;
        let proof = self
            .engine
            .prove(&self.owner, step, Some(&self.proof), incoming)?;
        let state = Statement::parse(&proof.public_inputs)?;
        ensure!(
            state.root == self.state.root
                && state.slot == self.state.slot
                && state.seq == self.state.seq + 1
                && state.op == step.op,
            "successor mismatch"
        );
        Ok((proof, state))
    }
    fn commit(&mut self, proof: Proof, state: Statement, balance: u128, approvals: Approvals) {
        self.approvals = approvals;
        self.proof = proof;
        self.state = state;
        self.balance = balance;
    }

    /// Reserve the current recipient head for exactly one payer and quote.
    pub fn request(&mut self, payer: u32, amount: u128, fee: u128) -> Result<Vec<u8>> {
        self.ready(false)?;
        self.grant.entry(payer)?;
        ensure!(
            self.state.op != BOOT || self.owner.allowance == 0,
            "load the approved allowance first"
        );
        ensure!(
            payer != self.owner.slot
                && amount > 0
                && amount.checked_add(fee).is_some()
                && self.balance.checked_add(amount).is_some(),
            "invalid request"
        );
        let nonce = random_digest()?;
        let record = signed(
            &self.key,
            Domain::Request,
            &[
                &digest_bytes(self.grant.root()),
                &payer.to_le_bytes(),
                &self.owner.slot.to_le_bytes(),
                &digest_bytes(self.state.head),
                &digest_bytes(nonce),
                &amount.to_le_bytes(),
                &fee.to_le_bytes(),
            ],
        )?;
        self.requested = Some(record.clone());
        Ok(record)
    }

    /// Verify the quote and debit the exact caller-approved recipient, amount and fee.
    /// On successful return the old balance has already been replaced.
    pub fn send(
        &mut self,
        request: &[u8],
        recipient: u32,
        amount: u128,
        fee: u128,
    ) -> Result<Vec<u8>> {
        self.ready(false)?;
        let t = Terms::parse(self.grant, request)?;
        ensure!(
            (t.sender, t.recipient, t.amount, t.fee) == (self.owner.slot, recipient, amount, fee),
            "review mismatch"
        );
        ensure!(
            !self.paid.contains(&t.opening),
            "receiver opening already paid"
        );
        let balance = self
            .balance
            .checked_sub(amount)
            .and_then(|v| v.checked_sub(fee))
            .ok_or_else(|| anyhow!("insufficient funds"))?;
        let step = Step {
            op: SEND,
            balance: self.balance,
            amount,
            fee,
            peer: recipient,
            opening: t.opening,
            nonce: t.nonce,
        };
        let (proof, state) = self.advance(&step, None)?;
        ensure!(state.tag == t.tag(self.grant), "debit terms changed");
        let approvals = self.approvals.extend(None, &self.key, &state)?;
        let payment = signed(
            &self.key,
            Domain::Payment,
            &[
                &Sha384::digest(request),
                &proof.to_bytes(),
                &approvals.encode(),
            ],
        )?;
        let pending = Pending {
            terms: t,
            payment: payment.clone(),
        };
        self.paid.push(pending.terms.opening);
        self.pending = Some(pending);
        self.commit(proof, state, balance, approvals);
        Ok(payment)
    }

    /// Recover the exact outstanding quote if transport failed after signing.
    pub fn pending_request(&self) -> Option<&[u8]> {
        self.requested.as_deref()
    }

    /// Recover the exact terminal record after a failed handoff. The local
    /// settlement book remains responsible for rejecting repeat payouts.
    pub fn redemption_note(&self) -> Option<&[u8]> {
        self.redemption.as_deref()
    }

    /// Re-deliver a retained debit without spending again while this owner is alive.
    pub fn pending_payment(&self) -> Option<&[u8]> {
        self.pending.as_ref().map(|p| p.payment.as_slice())
    }

    /// Verify the signed Payment and both lineages, then issue a proved credit.
    pub fn receive(&mut self, payment: &[u8]) -> Result<Vec<u8>> {
        let request = self
            .requested
            .as_deref()
            .ok_or_else(|| anyhow!("no active request"))?;
        let t = Terms::parse(self.grant, request)?;
        ensure!(
            t.recipient == self.owner.slot && t.opening == self.state.head,
            "stale opening"
        );
        let (incoming, sent, peer_approvals) =
            verify_payment(self.engine, self.grant, &t, request, payment)?;
        let mut union = self.state.history;
        history::merge(&mut union, &sent.history)?;
        let remaining = self.owner.slot as usize * EVENTS + self.state.seq as usize + 1;
        guard_capacity(&self.state, false)?;
        ensure!(union[remaining] == Digest::ZERO, "conflicting continuation");
        let balance = self
            .balance
            .checked_add(t.amount)
            .ok_or_else(|| anyhow!("balance overflow"))?;
        let step = Step {
            op: RECEIVE,
            balance: self.balance,
            amount: t.amount,
            fee: t.fee,
            peer: t.sender,
            opening: t.opening,
            nonce: t.nonce,
        };
        let (proof, state) = self.advance(&step, Some(&incoming))?;
        ensure!(state.tag == relation::credit_tag(&sent), "credit binding");
        let approvals = self
            .approvals
            .extend(Some(&peer_approvals), &self.key, &state)?;
        let status = signed(
            &self.key,
            Domain::Credit,
            &[
                &Sha384::digest(payment),
                &proof.to_bytes(),
                &approvals.encode(),
            ],
        )?;
        self.credits
            .push((Sha384::digest(payment).into(), status.clone()));
        self.requested = None;
        self.commit(proof, state, balance, approvals);
        Ok(status)
    }

    /// Retrieve the exact signed receipt for a payment already credited, without
    /// a second proof, credit, or state transition.
    pub fn receipt(&self, payment: &[u8]) -> Option<&[u8]> {
        if payment.len() > wire::MAX_FRAME_BYTES {
            return None;
        }
        let digest: [u8; 48] = Sha384::digest(payment).into();
        self.credits
            .iter()
            .find(|(key, _)| *key == digest)
            .map(|(_, bytes)| bytes.as_slice())
    }

    /// Verify a returned credit against the exact pending debit. No credit can refund a payer.
    pub fn acknowledge(&mut self, status: &[u8]) -> Result<()> {
        let pending = self
            .pending
            .as_ref()
            .ok_or_else(|| anyhow!("no pending payment"))?;
        verify_credit(
            self.engine,
            self.grant,
            &pending.terms,
            &self.state,
            &pending.payment,
            status,
        )?;
        self.pending = None;
        Ok(())
    }

    /// Close the local wallet with a proof of its complete remaining balance.
    /// The payout is bound to the holder's own grant key.
    pub fn redeem(&mut self) -> Result<Vec<u8>> {
        self.ready(true)?;
        ensure!(self.balance > 0, "empty wallet");
        let mut step = Step::empty(REDEEM, self.balance, self.balance);
        step.opening = self.owner.key_id;
        let (proof, state) = self.advance(&step, None)?;
        let approvals = self.approvals.extend(None, &self.key, &state)?;
        let note = signed(
            &self.key,
            Domain::Redemption,
            &[
                &self.owner.slot.to_le_bytes(),
                &self.balance.to_le_bytes(),
                &proof.to_bytes(),
                &approvals.encode(),
            ],
        )?;
        self.redemption = Some(note.clone());
        self.commit(proof, state, 0, approvals);
        Ok(note)
    }
}

/// Local reconciliation under one grant. Independent recipients can accept
/// two forks before reconciliation. Only the first consistent branch can settle here.
pub struct Settlement<'a> {
    engine: &'a Engine,
    grant: &'a Grant,
    accepted: [Digest; COUNT],
    redeemed: [bool; WALLETS],
    remaining: u128,
}
impl<'a> Settlement<'a> {
    /// Start from an independently authenticated reserve. Production replay storage is absent.
    pub fn new(engine: &'a Engine, grant: &'a Grant) -> Result<Self> {
        ensure!(engine.key_id() == grant.circuit(), "wrong circuit");
        Ok(Self {
            engine,
            grant,
            accepted: [Digest::ZERO; COUNT],
            redeemed: [false; WALLETS],
            remaining: grant.reserve(),
        })
    }
    /// Units not yet released by this local book, including debited fees.
    pub fn remaining(&self) -> u128 {
        self.remaining
    }
    /// Verify a transcript and require its entire credit history to appear in
    /// previously accepted payouts. A valid transfer from an unrelated fork
    /// cannot explain the current book. No settlement state is mutated.
    pub fn covered_transfer(
        &self,
        request: &[u8],
        payment: &[u8],
        status: &[u8],
    ) -> Result<(u32, u32, u128, u128)> {
        let (terms, credit) =
            checked_transcript(self.engine, self.grant, request, payment, status)?;
        ensure!(
            self.accepted
                .iter()
                .zip(&credit.history)
                .all(|(seen, head)| *head == Digest::ZERO || seen == head),
            "transfer outside settled history"
        );
        Ok((terms.sender, terms.recipient, terms.amount, terms.fee))
    }
    /// Verify the payout and atomically merge compatible branches in this book.
    /// Returns the enrolled destination slot and the exact amount.
    pub fn settle(&mut self, note: &[u8]) -> Result<(u32, u128)> {
        let f = wire::unpack(
            Domain::Redemption,
            note,
            &[4, 16, self.engine.proof_bytes(), MAX_BYTES, SIGNATURE],
        )?;
        let slot = u32::from_le_bytes(original(&f[0])?);
        let amount = u128::from_le_bytes(original(&f[1])?);
        let payee = self.grant.entry(slot)?;
        ensure!(
            !self.redeemed[slot as usize] && amount > 0,
            "repeated or empty payout"
        );
        auth::verify(
            &payee.key,
            Domain::Redemption,
            &[&f[0], &f[1], &f[2], &f[3]],
            &f[4],
        )?;
        let (_, proof) = self.engine.read(&f[2])?;
        Approvals::verify(self.grant, &proof, &f[3])?;
        let tag = relation::exit_tag(
            self.grant.root(),
            slot,
            crate::grant::id(&payee.key),
            amount,
        );
        ensure!(
            proof.op == REDEEM
                && proof.slot == slot
                && proof.root == self.grant.root()
                && proof.tag == tag,
            "redemption mismatch"
        );
        let remaining = self
            .remaining
            .checked_sub(amount)
            .ok_or_else(|| anyhow!("reserve exhausted"))?;
        history::merge(&mut self.accepted, &proof.history)?;
        self.remaining = remaining;
        self.redeemed[slot as usize] = true;
        Ok((slot, amount))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grant::{AuthoritySet, issue};
    use crate::relation::WIDTH;

    #[test]
    fn final_event_is_reserved_for_redemption() {
        let mut state = Statement {
            root: Digest::ZERO,
            slot: 0,
            seq: (EVENTS - 2) as u32,
            op: RECEIVE,
            head: Digest::ZERO,
            tag: Digest::ZERO,
            history: [Digest::ZERO; COUNT],
        };
        assert!(guard_capacity(&state, false).is_err());
        assert!(guard_capacity(&state, true).is_ok());
        state.seq += 1;
        assert!(guard_capacity(&state, true).is_err());
        state.seq = 1;
        state.op = REDEEM;
        assert!(guard_capacity(&state, false).is_err());
        assert!(guard_capacity(&state, true).is_err());
    }

    #[test]
    fn proved_payment_rejects_changed_ancestors_and_settlement_forks() -> Result<()> {
        let engine = Engine::compile()?;
        let keys = [
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
        ];
        let pins = AuthoritySet::new(keys.each_ref().map(Key::public_key))?;
        let alice = Identity::generate()?;
        let bob = Identity::generate()?;
        let entries = [
            alice.entry(100),
            bob.entry(0),
            Identity::generate()?.entry(100),
            Identity::generate()?.entry(0),
        ];
        let bytes = issue(
            &pins,
            [9; 32],
            engine.key_id(),
            &entries,
            [(0, &keys[0]), (2, &keys[2]), (3, &keys[3])],
        )?;
        let grant = Grant::verify(&pins, [9; 32], engine.key_id(), 200, &bytes)?;
        let mut a = Wallet::bootstrap(&engine, &grant, 0, alice)?;
        let mut b = Wallet::bootstrap(&engine, &grant, 1, bob)?;
        assert!(a.request(1, 1, 0).is_err());
        assert!(b.load().is_err());
        assert!(
            engine
                .prove(&a.owner, &Step::empty(LOAD, 0, 101), Some(&a.proof), None)
                .is_err()
        );
        a.load()?;
        assert!(a.load().is_err());
        let loaded = a.proof.clone();
        let mut wrong_key = loaded.clone();
        wrong_key.public_inputs[WIDTH] += F::ONE;
        assert!(engine.verify(&wrong_key).is_err());
        let mut alternate = Step::empty(REDEEM, 100, 100);
        alternate.opening = a.owner.key_id;
        assert!(
            engine
                .prove(&a.owner, &alternate, Some(&wrong_key), None)
                .is_err()
        );
        // An honestly generated but incompatible branch, as can occur after
        // a rollback of software storage. No fake proof or success flag.
        let fork = engine.prove(&a.owner, &alternate, Some(&loaded), None)?;
        let fork_note = signed(
            &a.key,
            Domain::Redemption,
            &[
                &0u32.to_le_bytes(),
                &100u128.to_le_bytes(),
                &fork.to_bytes(),
                &a.approvals
                    .extend(None, &a.key, &Statement::parse(&fork.public_inputs)?)?
                    .encode(),
            ],
        )?;
        let request = b.request(0, 10, 1)?;
        assert_eq!(b.pending_request(), Some(request.as_slice()));
        assert!(b.request(0, 10, 1).is_err());
        assert!(a.send(&request, 1, 10, 0).is_err());
        assert!(a.send(&request, 2, 10, 1).is_err());
        assert!(a.send(&request, 1, 9, 1).is_err());
        let payment = a.send(&request, 1, 10, 1)?;
        assert_eq!(a.pending_payment(), Some(payment.as_slice()));
        assert!(a.redeem().is_err());
        assert_eq!(a.balance(), 89);
        // Sign a modified proof with the correct key to exercise proof rejection
        // independently of the detached signature verifier.
        let mut altered = a.proof.clone();
        altered.proof.wires_cap.0[0].elements[0] += F::ONE;
        let invalid = signed(
            &a.key,
            Domain::Payment,
            &[
                &Sha384::digest(&request),
                &altered.to_bytes(),
                &a.approvals.encode(),
            ],
        )?;
        assert!(b.receive(&invalid).is_err());
        // Keep the recursive proof and current envelope signature valid while
        // replacing only the ancestor's authorization.
        let mut changed = a.approvals.encode();
        changed[0] ^= 1;
        let unauthenticated = signed(
            &a.key,
            Domain::Payment,
            &[&Sha384::digest(&request), &a.proof.to_bytes(), &changed],
        )?;
        assert!(b.receive(&unauthenticated).is_err());
        assert_eq!((b.balance(), b.sequence()), (0, 0));
        let terms = Terms::parse(&grant, &request)?;
        let mut step = Step {
            op: RECEIVE,
            balance: 0,
            amount: 10,
            fee: 1,
            peer: 0,
            opening: terms.opening,
            nonce: terms.nonce,
        };
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&altered))
                .is_err()
        );
        step.amount = 11;
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&a.proof))
                .is_err()
        );
        step.amount = 10;
        step.balance = 100;
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&a.proof))
                .is_err()
        );
        let credit = b.receive(&payment)?;
        assert!(b.pending_request().is_none());
        assert!(b.receive(&payment).is_err());
        assert_eq!(b.receipt(&payment), Some(credit.as_slice()));
        assert_eq!(b.receipt(&invalid), None);
        assert_eq!((b.balance(), b.sequence()), (10, 1));
        assert_eq!(
            verify_transfer(&engine, &grant, &request, &payment, &credit)?,
            (0, 1, 10, 1)
        );
        assert!(a.acknowledge(&payment).is_err());
        a.acknowledge(&credit)?;
        assert!(a.acknowledge(&credit).is_err());
        assert!(a.send(&request, 1, 10, 1).is_err());
        let note_b = b.redeem()?;
        let note_a = a.redeem()?;
        assert_eq!(a.redemption_note(), Some(note_a.as_slice()));
        assert!(a.redeem().is_err());
        assert!(b.request(0, 10, 0).is_err());
        let mut book = Settlement::new(&engine, &grant)?;
        assert_eq!(book.settle(&note_b)?, (1, 10));
        // Sufficient reserve for either continuation. The fork must still fail.
        assert_eq!(book.remaining(), 190);
        assert!(book.settle(&fork_note).is_err());
        assert_eq!(book.remaining(), 190);
        assert_eq!(book.settle(&note_a)?, (0, 89));
        assert!(book.settle(&note_b).is_err());
        assert_eq!(book.remaining(), 101);
        assert_eq!(
            book.covered_transfer(&request, &payment, &credit)?,
            (0, 1, 10, 1)
        );
        let mut reversed = Settlement::new(&engine, &grant)?;
        assert_eq!(reversed.settle(&fork_note)?, (0, 100));
        assert!(reversed.settle(&note_b).is_err());
        assert_eq!(reversed.remaining(), 100);
        assert!(
            reversed
                .covered_transfer(&request, &payment, &credit)
                .is_err()
        );
        Ok(())
    }
}
