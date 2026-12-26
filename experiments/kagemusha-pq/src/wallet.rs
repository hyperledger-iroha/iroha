//! Offline protocol over a locally trusted grant. The owner lives in memory.
//! No caller can import a balance, select a verifier from a message or supply a verdict.

use crate::{
    Engine, F, Verifier,
    auth::{self, Domain, Key},
    authorization::Signer,
    digest_bytes,
    grant::{AuthoritySet, Enrollment, Entry, Grant},
    history::{self, COUNT, EVENTS, WALLETS},
    recursive::{Proof, Transfer},
    relation::{self, BOOT, Digest, LOAD, Opening, RECEIVE, REDEEM, SEND, Statement, Step},
    wire,
};
use anyhow::{Context, Result, anyhow, ensure};
use plonky2::field::types::Field;
use sha2::{Digest as _, Sha384};

use crate::approvals::{
    Approvals, Authenticated, Delivery, MAX_BYTES, SIZE as SIGNATURE, request_prefix,
};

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
    signer: Signer,
    enrolled: bool,
}
impl Identity {
    /// Generate a fresh wallet from OS entropy.
    pub fn generate() -> Result<Self> {
        Ok(Self {
            secret: random_digest()?,
            key: Key::generate()?,
            signer: Signer::generate()?,
            enrolled: false,
        })
    }
    /// Return the public data for the proposed allocation. No approval is issued.
    pub fn enrollment(&self, allowance: u128) -> Enrollment {
        Enrollment {
            key: self.key.public_key(),
            owner: digest_bytes(relation::hash(relation::OWNER, &[&self.secret.elements])),
            tree: digest_bytes(self.signer.root()),
            allowance,
        }
    }

    /// Authorize this exact allocation once. Retain the result for issuer retries.
    /// Each party must review the full ordered roster and the issuer identities.
    pub fn entry(
        &mut self,
        pins: &AuthoritySet,
        scope: [u8; 32],
        circuit: [u8; 32],
        slot: u32,
        roster: &[Enrollment; 4],
    ) -> Result<Entry> {
        ensure!(!self.enrolled, "event tree already delegated");
        let mine = roster
            .get(slot as usize)
            .ok_or_else(|| anyhow!("unknown enrollment slot"))?;
        let expected = self.enrollment(mine.allowance);
        ensure!(
            mine.owner == expected.owner && mine.tree == expected.tree && mine.key == expected.key,
            "wrong local enrollment"
        );
        let entry = Entry::enroll(&self.key, pins, scope, circuit, slot, roster)?;
        self.enrolled = true;
        Ok(entry)
    }
}

struct Terms {
    recipient_prefix: [u8; 48],
    sender: u32,
    recipient: u32,
    opening: Digest,
    nonce: Digest,
    amount: u128,
    fee: u128,
}
impl Terms {
    fn delivery(&self) -> Delivery<'static> {
        Delivery::Payment {
            recipient: self.recipient,
            opening: self.opening,
            prefix: self.recipient_prefix,
        }
    }

    fn parse(grant: &Grant, bytes: &[u8]) -> Result<Self> {
        let f = wire::unpack(
            Domain::Request,
            bytes,
            &[32, 4, 4, 32, 32, 16, 16, 48, SIGNATURE],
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
            &[&f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6], &f[7]],
            &f[8],
        )?;
        let t = Self {
            recipient_prefix: original(&f[7])?,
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
                && t.amount
                    .checked_add(t.fee)
                    .is_some_and(|cost| cost <= grant.reserve()),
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

    fn payment(&self, grant: &Grant) -> Transfer<'static> {
        Transfer::Payment {
            root: grant.root(),
            sender: self.sender,
            tag: self.tag(grant),
        }
    }

    fn credit<'a>(&self, sent: &'a Statement) -> Transfer<'a> {
        Transfer::Credit {
            sent,
            recipient: self.recipient,
            opening: self.opening,
        }
    }
}

// The parent is the exact already authenticated Request or Payment.
// Derive the prefix only from the reconstructed statement. It remains
// untrusted until both the signature and the proof have been checked.
fn transfer_fields(
    context: Transfer<'_>,
    parent: &[u8],
    frame: &[u8],
    limit: usize,
) -> Result<[Vec<u8>; 4]> {
    let (proof, statement, signature) = context.unpack(frame, limit)?;
    Ok([
        Sha384::digest(parent).to_vec(),
        proof,
        request_prefix(&statement, false)?.to_vec(),
        signature,
    ])
}

fn authenticate_transfer(
    public: &[u8],
    context: Transfer<'_>,
    parent: &[u8],
    frame: &[u8],
    limit: usize,
) -> Result<(Authenticated, Vec<u8>)> {
    let fields = transfer_fields(context, parent, frame, limit)?;
    let bound = Approvals::authenticate(public, context.domain(), &fields)?;
    let [_, proof, _, _] = fields;
    Ok((bound, proof))
}

fn verify_payment(
    engine: &Verifier,
    grant: &Grant,
    t: &Terms,
    request: &[u8],
    payment: &[u8],
) -> Result<(Proof, Statement, Approvals)> {
    let (bound, proof) = authenticate_transfer(
        &grant.entry(t.sender)?.key,
        t.payment(grant),
        request,
        payment,
        engine.proof_bytes(),
    )
    .context("request substitution or invalid payment")?;
    let (incoming, sent) = engine.read(&proof)?;
    ensure!(
        sent.op == SEND
            && sent.root == grant.root()
            && sent.slot == t.sender
            && sent.tag == t.tag(grant),
        "foreign payment"
    );
    let approvals = bound.verify(grant, &sent, t.delivery())?;
    Ok((incoming, sent, approvals))
}

fn verify_credit(
    engine: &Verifier,
    grant: &Grant,
    t: &Terms,
    sent: &Statement,
    sent_approvals: &Approvals,
    payment: &[u8],
    status: &[u8],
) -> Result<Statement> {
    let recipient = t.recipient;
    let (bound, proof) = authenticate_transfer(
        &grant.entry(recipient)?.key,
        t.credit(sent),
        payment,
        status,
        engine.proof_bytes(),
    )
    .context("payment substitution or invalid credit")?;
    let (_, received) = engine.read(&proof)?;
    ensure!(
        received.op == RECEIVE
            && received.root == grant.root()
            && received.slot == recipient
            && received.tag == relation::credit_tag(sent),
        "credit mismatch"
    );
    ensure!(
        (1..EVENTS).contains(&(received.seq as usize))
            && received.history[t.recipient as usize * EVENTS + received.seq as usize - 1]
                == t.opening,
        "wrong receive predecessor"
    );
    ensure!(
        request_prefix(&received, true)? == t.recipient_prefix,
        "wrong receive prefix"
    );
    bound.verify(grant, &received, Delivery::Credit(sent_approvals))?;
    Ok(received)
}

/// Check a public transcript under locally pinned verification data. Returns
/// (payer, payee, amount, fee). A transcript does not authorize a new credit.
pub fn verify_transfer(
    engine: &Verifier,
    grant: &Grant,
    request: &[u8],
    payment: &[u8],
    status: &[u8],
) -> Result<(u32, u32, u128, u128)> {
    let (terms, _) = checked_transcript(engine, grant, request, payment, status)?;
    Ok((terms.sender, terms.recipient, terms.amount, terms.fee))
}

fn checked_transcript(
    engine: &Verifier,
    grant: &Grant,
    request: &[u8],
    payment: &[u8],
    status: &[u8],
) -> Result<(Terms, Statement)> {
    ensure!(grant.circuit() == engine.key_id(), "wrong proof circuit");
    let terms = Terms::parse(grant, request)?;
    let (_, sent, approvals) = verify_payment(engine, grant, &terms, request, payment)?;
    let received = verify_credit(engine, grant, &terms, &sent, &approvals, payment, status)?;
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
    signer: Signer,
    balance: u128,
    proof: Proof,
    state: Statement,
    approvals: Approvals,
    requested: Option<Vec<u8>>,
    reserved_send: Option<Vec<u8>>,
    redemption: Option<Vec<u8>>,
    pending: Option<Pending>,
    paid: Vec<Digest>,
    credits: Vec<([u8; 48], Vec<u8>)>,
}

impl<'a> Wallet<'a> {
    /// Prove enrollment and an empty balance for the independently approved slot.
    /// Keep the enrolled identity in the caller's slot until every fallible
    /// operation succeeds. On error, retry the same approved installation.
    pub fn bootstrap(
        engine: &'a Engine,
        grant: &'a Grant,
        slot: u32,
        identity: &mut Option<Identity>,
    ) -> Result<Self> {
        let id = identity
            .as_mut()
            .ok_or_else(|| anyhow!("identity consumed"))?;
        ensure!(
            grant.circuit() == engine.key_id() && grant.entry(slot)?.key == id.key.public_key(),
            "wrong installation or signer"
        );
        let owner = grant.opening(slot, id.secret)?;
        ensure!(
            id.enrolled && owner.tree == id.signer.root(),
            "wrong event tree"
        );
        let step = Step::empty(BOOT, 0, 0);
        let intent = relation::Intent::new(grant.root(), &owner, step, None, None)?;
        let signature = id.signer.authorize(0, intent.message())?;
        let proof = engine.prove(&owner, &step, None, None, &signature)?;
        let state = Statement::parse(&proof.public_inputs)?;
        ensure!(state == intent.statement, "bootstrap mismatch");
        let approvals = Approvals::default().extend(None, &id.key, &state)?;
        let id = identity
            .take()
            .ok_or_else(|| anyhow!("identity consumed"))?;
        Ok(Self {
            engine,
            grant,
            owner,
            approvals,
            key: id.key,
            signer: id.signer,
            balance: 0,
            proof,
            state,
            requested: None,
            reserved_send: None,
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
        let (proof, state) = self.advance(&Step::empty(LOAD, self.balance, amount), None, None)?;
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
    fn advance(
        &mut self,
        step: &Step,
        incoming: Option<(&Proof, &Statement)>,
        send_request: Option<&[u8]>,
    ) -> Result<(Proof, Statement)> {
        ensure!(
            send_request.is_some() == (step.op == SEND),
            "wrong request role"
        );
        if let Some(reserved) = self.reserved_send.as_deref() {
            ensure!(Some(reserved) == send_request, "different reserved request");
        }
        guard_capacity(&self.state, step.op == REDEEM)?;
        ensure!(step.balance == self.balance, "wrong local balance");
        let intent = relation::Intent::new(
            self.grant.root(),
            &self.owner,
            *step,
            Some(&self.state),
            incoming.map(|(_, s)| s),
        )?;
        // Reserve before exposing any secret half to the prover. After a
        // proof failure this signer only repeats the identical intent.
        let signature = self
            .signer
            .authorize(intent.statement.seq, intent.message())?;
        // The event commits the economic terms. Retain the exact signed
        // envelope too, including the peer's prefix, until debit commit.
        if let Some(request) = send_request {
            self.reserved_send.get_or_insert_with(|| request.to_vec());
        }
        let proof = self.engine.prove(
            &self.owner,
            step,
            Some(&self.proof),
            incoming.map(|(p, _)| p),
            &signature,
        )?;
        let state = Statement::parse(&proof.public_inputs)?;
        ensure!(state == intent.statement, "successor mismatch");
        Ok((proof, state))
    }
    fn commit(&mut self, proof: Proof, state: Statement, balance: u128, approvals: Approvals) {
        self.approvals = approvals;
        self.reserved_send = None;
        self.proof = proof;
        self.state = state;
        self.balance = balance;
    }

    /// Reserve the current recipient head for exactly one payer and quote.
    pub fn request(&mut self, payer: u32, amount: u128, fee: u128) -> Result<Vec<u8>> {
        self.ready(false)?;
        // Never issue a quote while a failed outgoing proof still owns
        // the next event. The payer could spend against an unusable quote.
        ensure!(
            !self.signer.reserved_after(self.state.seq),
            "retry reserved event first"
        );
        self.grant.entry(payer)?;
        ensure!(
            self.state.op != BOOT || self.owner.allowance == 0,
            "load the approved allowance first"
        );
        ensure!(
            payer != self.owner.slot
                && amount > 0
                && amount
                    .checked_add(fee)
                    .and_then(|cost| self.balance.checked_add(cost))
                    .is_some_and(|total| total <= self.grant.reserve()),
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
                &request_prefix(&self.state, false)?,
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
        t.delivery().check_recipient(&self.state)?;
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
        let (proof, state) = self.advance(&step, None, Some(request))?;
        ensure!(state.tag == t.tag(self.grant), "debit terms changed");
        let compact = self.engine.compact(&proof)?;
        let approvals = self.approvals.seal(
            t.delivery(),
            &self.key,
            &state,
            &[&Sha384::digest(request), &compact],
        )?;
        let payment = t
            .payment(self.grant)
            .pack(&compact, approvals.signature()?)?;
        let pending = Pending {
            terms: t,
            payment: payment.clone(),
        };
        self.paid.push(pending.terms.opening);
        self.pending = Some(pending);
        self.commit(proof, state, balance, approvals);
        Ok(payment)
    }

    /// Retrieve the signed incoming quote retained across a failed debit.
    /// Retry `send` with the same quote and independently reviewed terms.
    pub fn reserved_send_request(&self) -> Option<&[u8]> {
        self.reserved_send.as_deref()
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
            t.recipient == self.owner.slot
                && t.opening == self.state.head
                && t.recipient_prefix == request_prefix(&self.state, false)?,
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
        let (proof, state) = self.advance(&step, Some((&incoming, &sent)), None)?;
        ensure!(state.tag == relation::credit_tag(&sent), "credit binding");
        let compact = self.engine.compact(&proof)?;
        let approvals = self.approvals.seal(
            Delivery::Credit(&peer_approvals),
            &self.key,
            &state,
            &[&Sha384::digest(payment), &compact],
        )?;
        let status = t.credit(&sent).pack(&compact, approvals.signature()?)?;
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
            &self.approvals,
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
        let (proof, state) = self.advance(&step, None, None)?;
        let (approvals, note) = self.approvals.seal_redemption(
            &self.key,
            &state,
            &[
                &self.owner.slot.to_le_bytes(),
                &self.balance.to_le_bytes(),
                &self.engine.compact(&proof)?,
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
    engine: &'a Verifier,
    grant: &'a Grant,
    accepted: [Digest; COUNT],
    redeemed: [bool; WALLETS],
    remaining: u128,
}
impl<'a> Settlement<'a> {
    /// Start from an independently authenticated reserve. Production replay storage is absent.
    pub fn new(engine: &'a Verifier, grant: &'a Grant) -> Result<Self> {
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
        let bound = Approvals::authenticate(&payee.key, Domain::Redemption, &f)?;
        let (_, proof) = self.engine.read(&f[2])?;
        bound.verify(self.grant, &proof, Delivery::Redemption)?;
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
    use crate::grant::issue;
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

    fn reseal(
        key: &Key,
        context: Transfer<'_>,
        parent: &[u8],
        proof: &[u8],
        blob: &[u8],
    ) -> Result<Vec<u8>> {
        // Deliberately sign malformed extensions without the wallet encoder.
        let domain = context.domain();
        let digest = auth::binding(domain, &[parent, proof, blob]);
        let sig = key.sign(domain, &[&blob[..48], &digest])?;
        context.pack(proof, &sig)
    }

    #[test]
    fn proved_payment_rejects_changed_ancestors_and_settlement_forks() -> Result<()> {
        use sha2::Sha384;
        let original = Engine::compile()?;
        let bytes = original.public_setup()?;
        let expected: [u8; 48] = Sha384::digest(&bytes).into();
        let pin = original.key_id();
        // Computed with the unmodified backend. This also checks the mobile
        // copy cycles, constants, sigma commitments and recursive geometry.
        assert_eq!(
            pin.map(|byte| format!("{byte:02x}")).concat(),
            "7807752b31e0ec9440fb8cc436b3a07e639f35771aba99be7cece81144246233"
        );
        let mut changed = bytes.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(Verifier::from_approved(&changed, expected, pin).is_err());
        assert!(Verifier::from_approved(&bytes, expected, [0; 32]).is_err());
        assert!(Verifier::from_approved(&bytes[..last], expected, pin).is_err());
        assert!(Verifier::from_approved(&vec![0; crate::MAX_SETUP + 1], expected, pin).is_err());
        let public = Verifier::from_approved(&bytes, expected, pin)?;
        assert_eq!(public.public_setup()?, bytes);
        let cached = Verifier::from_approved(&bytes, expected, pin)?;
        {
            let columns = original.export_public_columns(expected)?;
            let checksum: [u8; 48] = Sha384::digest(&columns).into();
            assert!(
                cached
                    .install_public_columns(&columns, [0; 48], expected)
                    .is_err()
            );
            assert!(
                cached
                    .install_public_columns(&columns, checksum, [0; 48])
                    .is_err()
            );
            assert!(
                cached
                    .install_public_columns(&columns[..columns.len() - 1], checksum, expected)
                    .is_err()
            );
            cached.install_public_columns(&columns, checksum, expected)?;
            assert!(
                cached
                    .install_public_columns(&columns, checksum, expected)
                    .is_err()
            );
            assert_eq!(cached.export_public_columns(expected)?, columns);
        }
        drop(original);
        let engine = Engine::from_verifier(Verifier::from_approved(&bytes, expected, pin)?)?;
        assert_eq!(engine.key_id(), pin);
        let keys = [
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
        ];
        let pins = AuthoritySet::new(keys.each_ref().map(Key::public_key))?;
        let mut alice = Identity::generate()?;
        let mut bob = Identity::generate()?;
        let mut c = Identity::generate()?;
        let mut d = Identity::generate()?;
        let mut roster = [
            alice.enrollment(100),
            bob.enrollment(0),
            c.enrollment(100),
            d.enrollment(0),
        ];
        roster[0].tree[0] ^= 1;
        assert!(alice.entry(&pins, [9; 32], pin, 0, &roster).is_err());
        roster[0].tree[0] ^= 1;
        let entries = [
            alice.entry(&pins, [9; 32], pin, 0, &roster)?,
            bob.entry(&pins, [9; 32], pin, 1, &roster)?,
            c.entry(&pins, [9; 32], pin, 2, &roster)?,
            d.entry(&pins, [9; 32], pin, 3, &roster)?,
        ];
        assert!(alice.entry(&pins, [8; 32], pin, 0, &roster).is_err());
        let bytes = issue(
            &pins,
            [9; 32],
            engine.key_id(),
            &entries,
            [(0, &keys[0]), (2, &keys[2]), (3, &keys[3])],
        )?;
        let grant = Grant::verify(&pins, [9; 32], engine.key_id(), 200, &bytes)?;
        let mut held = Some(alice);
        assert!(Wallet::bootstrap(&engine, &grant, 1, &mut held).is_err());
        let alice = held.as_mut().expect("wrong slot preserves enrollment");
        let owner = grant.opening(0, alice.secret)?;
        let boot = Step::empty(BOOT, 0, 0);
        let intent = relation::Intent::new(grant.root(), &owner, boot, None, None)?;
        let signature = alice.signer.authorize(0, intent.message())?;
        assert!(
            engine
                .prove(&owner, &boot, None, None, &signature.tampered_for_test())
                .is_err()
        );
        assert!(alice.signer.authorize(0, Digest::ZERO).is_err());
        let mut a = Wallet::bootstrap(&engine, &grant, 0, &mut held)?;
        assert!(held.is_none());
        assert!(Wallet::bootstrap(&engine, &grant, 0, &mut held).is_err());
        let mut b = Wallet::bootstrap(&engine, &grant, 1, &mut Some(bob))?;
        for (amount, fee) in [(201, 0), (200, 1), (u128::MAX, 1)] {
            assert!(b.request(0, amount, fee).is_err());
            assert!(b.pending_request().is_none());
        }
        assert!(a.request(1, 1, 0).is_err());
        assert!(b.load().is_err());
        let load_intent = relation::Intent::new(
            grant.root(),
            &a.owner,
            Step::empty(LOAD, 0, 100),
            Some(&a.state),
            None,
        )?;
        let signature = a.signer.authorize(1, load_intent.message())?;
        // A modified witness must fail under the real recursive verifier.
        assert!(
            engine
                .prove(
                    &a.owner,
                    &Step::empty(LOAD, 0, 100),
                    Some(&a.proof),
                    None,
                    &signature.tampered_for_test()
                )
                .is_err()
        );
        assert!(a.signer.authorize(1, Digest::ZERO).is_err());
        assert!(
            engine
                .prove(
                    &a.owner,
                    &Step::empty(LOAD, 0, 101),
                    Some(&a.proof),
                    None,
                    &signature
                )
                .is_err()
        );
        a.load()?;
        assert!(a.load().is_err());
        assert!(a.request(1, 100, 1).is_err());
        assert!(a.pending_request().is_none());
        let loaded = a.proof.clone();
        let mut wrong_key = loaded.clone();
        wrong_key.public_inputs[WIDTH] += F::ONE;
        assert!(engine.verify(&wrong_key).is_err());
        let mut alternate = Step::empty(REDEEM, 100, 100);
        alternate.opening = a.owner.key_id;
        // This deliberately compromised, test-only snapshot models rollback.
        // The live signer never issues two intents for one event.
        let mut rolled_back = a.signer.snapshot_for_test();
        let alternate_intent =
            relation::Intent::new(grant.root(), &a.owner, alternate, Some(&a.state), None)?;
        let fork_signature = rolled_back.authorize(2, alternate_intent.message())?;
        assert!(
            engine
                .prove(
                    &a.owner,
                    &alternate,
                    Some(&wrong_key),
                    None,
                    &fork_signature
                )
                .is_err()
        );
        // An honestly generated but incompatible branch, as can occur after
        // a rollback of software storage. No fake proof or success flag.
        let fork = engine.prove(&a.owner, &alternate, Some(&loaded), None, &fork_signature)?;
        let (_, fork_note) = a.approvals.seal_redemption(
            &a.key,
            &Statement::parse(&fork.public_inputs)?,
            &[
                &0u32.to_le_bytes(),
                &100u128.to_le_bytes(),
                &engine.compact(&fork)?,
            ],
        )?;
        let request = b.request(0, 10, 1)?;
        assert_eq!(b.pending_request(), Some(request.as_slice()));
        assert!(b.request(0, 10, 1).is_err());
        assert!(a.send(&request, 1, 10, 0).is_err());
        assert!(a.send(&request, 2, 10, 1).is_err());
        assert!(a.send(&request, 1, 9, 1).is_err());
        // Feed the real prover an invalid previous proof. The wallet must
        // preserve both the signed quote and the one-time key reservation.
        assert!(a.reserved_send_request().is_none());
        a.proof = wrong_key;
        assert!(a.send(&request, 1, 10, 1).is_err());
        assert_eq!(a.reserved_send_request(), Some(request.as_slice()));
        assert!(a.pending_payment().is_none());
        assert_eq!((a.balance(), a.sequence()), (100, 1));
        a.proof = loaded;
        let mut fields = wire::unpack(
            Domain::Request,
            &request,
            &[32, 4, 4, 32, 32, 16, 16, 48, SIGNATURE],
        )?;
        fields[7][0] ^= 1;
        let unsigned: Vec<_> = fields[..8].iter().map(Vec::as_slice).collect();
        let changed = signed(&b.key, Domain::Request, &unsigned)?;
        let original = Terms::parse(&grant, &request)?;
        let other = Terms::parse(&grant, &changed)?;
        assert_eq!(original.tag(&grant), other.tag(&grant));
        assert!(a.send(&changed, 1, 10, 1).is_err());
        assert_eq!(a.reserved_send_request(), Some(request.as_slice()));
        assert!(a.request(1, 1, 0).is_err());
        assert!(a.pending_request().is_none());
        assert!(a.redeem().is_err());
        let retry = a.reserved_send_request().unwrap().to_vec();
        let payment = a.send(&retry, 1, 10, 1)?;
        assert!(a.reserved_send_request().is_none());
        assert_eq!(a.pending_payment(), Some(payment.as_slice()));
        assert!(a.signer.authorize(2, alternate_intent.message()).is_err());
        assert!(a.redeem().is_err());
        assert_eq!(a.balance(), 89);
        // Sign a modified proof with the correct key to exercise proof rejection
        // independently of the detached signature verifier.
        let mut altered = a.proof.clone();
        altered.proof.wires_cap.0[0].elements[0] += F::ONE;
        let terms = Terms::parse(&grant, &request)?;
        let debit = terms.payment(&grant);
        let parts = transfer_fields(debit, &request, &payment, engine.proof_bytes())?;
        assert_eq!(parts[2].len(), 48);
        assert_eq!(parts[0], Sha384::digest(&request).as_slice());
        assert_eq!(parts[1], engine.compact(&a.proof)?);
        assert_eq!(parts[2], request_prefix(&a.state, false)?);
        assert_eq!(parts[3], a.approvals.signature()?);
        let expanded = wire::wrong_schema(
            Domain::Payment,
            &[&parts[0], &parts[1], &parts[2], &parts[3]],
        )?;
        assert!(expanded.len() >= payment.len() + 161);
        assert!(b.receive(&expanded).is_err());
        assert!(
            authenticate_transfer(
                &a.key.public_key(),
                debit,
                &changed,
                &payment,
                engine.proof_bytes()
            )
            .is_err()
        );
        let invalid = reseal(
            &a.key,
            debit,
            &parts[0],
            &crate::recursive::test_transport(&public, &a.proof)?,
            &parts[2],
        )?;
        authenticate_transfer(
            &a.key.public_key(),
            debit,
            &request,
            &invalid,
            engine.proof_bytes(),
        )?;
        assert!(b.receive(&invalid).is_err());
        // Reconstructing the prefix rejects a signature over a false one.
        let mut changed = parts[2].clone();
        changed[0] ^= 1;
        let unauthenticated = reseal(&a.key, debit, &parts[0], &parts[1], &changed)?;
        assert!(b.receive(&unauthenticated).is_err());
        // Detached signatures over the old set of fields cannot substitute for a binding.
        let raw = a
            .key
            .sign(Domain::Payment, &[&parts[0], &parts[1], &parts[2]])?;
        let detached = debit.pack(&parts[1], &raw)?;
        assert!(b.receive(&detached).is_err());
        assert_eq!((b.balance(), b.sequence()), (0, 0));
        let mut step = Step {
            op: RECEIVE,
            balance: 0,
            amount: 10,
            fee: 1,
            peer: 0,
            opening: terms.opening,
            nonce: terms.nonce,
        };
        let receive_intent =
            relation::Intent::new(grant.root(), &b.owner, step, Some(&b.state), Some(&a.state))?;
        let approval = b.signer.authorize(1, receive_intent.message())?;
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&altered), &approval)
                .is_err()
        );
        step.amount = 11;
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&a.proof), &approval)
                .is_err()
        );
        step.amount = 10;
        step.balance = 100;
        assert!(
            engine
                .prove(&b.owner, &step, Some(&b.proof), Some(&a.proof), &approval)
                .is_err()
        );
        let credit = b.receive(&payment)?;
        let sent = a.state.clone();
        let receipt = terms.credit(&sent);
        let parts = transfer_fields(receipt, &payment, &credit, engine.proof_bytes())?;
        assert_eq!(parts[2].len(), 48);
        assert_eq!(parts[0], Sha384::digest(&payment).as_slice());
        assert_eq!(parts[1], engine.compact(&b.proof)?);
        assert_eq!(parts[2], request_prefix(&b.state, false)?);
        assert_eq!(parts[3], b.approvals.signature()?);
        let expanded = wire::wrong_schema(
            Domain::Credit,
            &[&parts[0], &parts[1], &parts[2], &parts[3]],
        )?;
        // The three debit heads and the independently requested predecessor
        // are authenticated without repeating their bytes.
        assert!(expanded.len() >= credit.len() + 161 + 4 * 32);
        assert!(a.acknowledge(&expanded).is_err());
        assert!(
            authenticate_transfer(
                &b.key.public_key(),
                receipt,
                &invalid,
                &credit,
                engine.proof_bytes()
            )
            .is_err()
        );
        let mut wrong_prefix = parts[2].clone();
        wrong_prefix[0] ^= 1;
        let mut redundant = parts[2].clone();
        redundant.extend_from_slice(&[0; 48 + SIGNATURE]);
        for bad in [wrong_prefix, redundant] {
            let wrong = reseal(&b.key, receipt, &parts[0], &parts[1], &bad)?;
            assert!(a.acknowledge(&wrong).is_err());
            assert_eq!(a.pending_payment(), Some(payment.as_slice()));
        }
        let truncated = wire::wrong_schema(
            Domain::Credit,
            &[&parts[0], &parts[1], &parts[2][..47], &parts[3]],
        )?;
        assert!(a.acknowledge(&truncated).is_err());
        assert_eq!(a.pending_payment(), Some(payment.as_slice()));
        assert!(b.pending_request().is_none());
        assert!(b.receive(&payment).is_err());
        assert_eq!(b.receipt(&payment), Some(credit.as_slice()));
        assert_eq!(b.receipt(&invalid), None);
        assert_eq!((b.balance(), b.sequence()), (10, 1));
        assert_eq!(
            verify_transfer(&engine, &grant, &request, &payment, &credit)?,
            (0, 1, 10, 1)
        );
        assert_eq!(
            verify_transfer(&cached, &grant, &request, &payment, &credit)?,
            (0, 1, 10, 1)
        );
        // Keep both real proofs, change only the signed Request prefix and
        // re-sign both envelope links. The recipient predecessor must still
        // match the entire history after independently checking both proofs.
        let mut quote = wire::unpack(
            Domain::Request,
            &request,
            &[32, 4, 4, 32, 32, 16, 16, 48, SIGNATURE],
        )?;
        quote[7][0] ^= 1;
        let bad_quote = signed(
            &b.key,
            Domain::Request,
            &quote[..8].iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )?;
        let original = transfer_fields(debit, &request, &payment, engine.proof_bytes())?;
        let linked = reseal(
            &a.key,
            debit,
            &Sha384::digest(&bad_quote),
            &original[1],
            &original[2],
        )?;
        let reply = reseal(
            &b.key,
            receipt,
            &Sha384::digest(&linked),
            &parts[1],
            &parts[2],
        )?;
        let refusal = verify_transfer(&engine, &grant, &bad_quote, &linked, &reply).unwrap_err();
        assert_eq!(refusal.to_string(), "wrong receive prefix");
        assert!(a.acknowledge(&payment).is_err());
        a.acknowledge(&credit)?;
        assert!(a.acknowledge(&credit).is_err());
        assert!(a.send(&request, 1, 10, 1).is_err());
        let note_b = b.redeem()?;
        let note_a = a.redeem()?;
        crate::journal::test_recovery(
            &public,
            &grant,
            &note_a,
            &note_b,
            &fork_note,
            [&request, &payment, &credit],
        )?;
        assert_eq!(a.redemption_note(), Some(note_a.as_slice()));
        assert!(a.redeem().is_err());
        assert!(b.request(0, 10, 0).is_err());
        let mut book = Settlement::new(&public, &grant)?;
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
