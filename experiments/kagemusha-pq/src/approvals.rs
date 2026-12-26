//! The active ML-DSA-65 signature authenticates the reconstructed frame and the
//! owner's ordered prefix. The recursive proof authenticates inherited
//! history through each enrolled wallet's event keys. No ancestor signature
//! or auxiliary approval bytes are accepted on the wire.

use anyhow::{Context, Result, bail, ensure};

use crate::{
    auth::{self, Domain, Key},
    digest_bytes,
    grant::{Grant, PublicKey},
    history::{EVENTS, WALLETS},
    relation::{BOOT, Digest, LOAD, RECEIVE, REDEEM, SEND, Statement, credit_tag},
    wire,
};

pub(crate) const SIZE: usize = 3309;
const HASH: usize = 48;
pub(crate) const MAX_BYTES: usize = HASH;

// Retain the signed request's recipient context until the credit is checked,
// even when the payer had never encountered that recipient before.
#[derive(Clone, Copy)]
struct Request {
    recipient: u32,
    opening: Digest,
    prefix: [u8; HASH],
}

#[derive(Clone)]
struct Approval {
    state: Statement,
    request: Option<Request>,
    binding: [u8; HASH],
    signature: Vec<u8>,
    local: bool,
}

impl Approval {
    fn check(&self, public: &[u8]) -> Result<()> {
        let prefix = request_prefix(&self.state, false)?;
        auth::verify(
            public,
            domain(self.state.op)?,
            &[&prefix, &self.binding],
            &self.signature,
        )
    }

    fn check_credit(&self, received: &Statement) -> Result<()> {
        let sent = &self.state;
        let request = self.request.context("missing payment request")?;
        ensure!(
            sent.op == SEND
                && received.op == RECEIVE
                && sent.slot != received.slot
                && received.slot == request.recipient
                && sent.root == received.root
                && received.tag == credit_tag(sent),
            "wrong approval parents"
        );
        let old = prefixes(sent)?;
        let new = prefixes(received)?;
        for (prior, row) in old.into_iter().zip(new) {
            ensure!(row.starts_with(prior), "conflicting debit prefix");
        }
        let slot = received.slot as usize;
        let row = new[slot];
        ensure!(
            row.len() > 1
                && row.len() > old[slot].len()
                && row[row.len() - 2] == request.opening
                && commitment(received.root, slot, &row[..row.len() - 1]) == request.prefix,
            "wrong credit predecessor"
        );
        Ok(())
    }
}

/// The single active approval, empty only before Bootstrap.
#[derive(Clone, Default)]
pub(crate) struct Approvals(Option<Approval>);

/// Context supplied by the authenticated request or preceding payment.
#[derive(Clone, Copy)]
pub(crate) enum Delivery<'a> {
    Payment {
        recipient: u32,
        opening: Digest,
        prefix: [u8; HASH],
    },
    Credit(&'a Approvals),
    Redemption,
}

impl<'a> Delivery<'a> {
    fn sent(self) -> Option<&'a Approvals> {
        if let Self::Credit(debit) = self {
            Some(debit)
        } else {
            None
        }
    }

    // Check the payer's existing history before the expensive proof.
    // Recheck against the actual proved Send before signing or accepting it.
    pub(crate) fn check_recipient(self, state: &Statement) -> Result<Option<u32>> {
        let Self::Payment {
            recipient,
            opening,
            prefix,
        } = self
        else {
            bail!("expected a payment request");
        };
        ensure!(
            recipient != state.slot && opening != Digest::ZERO,
            "invalid recipient"
        );
        let rows = prefixes(state)?;
        let heads = rows.get(recipient as usize).context("unknown recipient")?;
        if heads.last() == Some(&opening) {
            ensure!(
                commitment(state.root, recipient as usize, heads) == prefix,
                "conflicting requested prefix"
            );
            Ok(Some(recipient))
        } else {
            ensure!(!heads.contains(&opening), "stale request prefix");
            Ok(None)
        }
    }

    fn check(self, state: &Statement) -> Result<Option<Request>> {
        match (state.op, self) {
            (
                SEND,
                Self::Payment {
                    recipient,
                    opening,
                    prefix,
                },
            ) => {
                self.check_recipient(state)?;
                Ok(Some(Request {
                    recipient,
                    opening,
                    prefix,
                }))
            }
            (RECEIVE, Self::Credit(payment)) => {
                payment.active()?.check_credit(state)?;
                Ok(None)
            }
            (REDEEM, Self::Redemption) => Ok(None),
            _ => bail!("invalid approval source"),
        }
    }
}

/// The signed Request covers the exact current owner row. A Credit must
/// extend the same row by one event even when the payer knew fewer heads.
pub(crate) fn request_prefix(state: &Statement, before_credit: bool) -> Result<[u8; HASH]> {
    let rows = prefixes(state)?;
    let slot = state.slot as usize;
    let mut heads = rows[slot];
    if before_credit {
        ensure!(
            state.op == RECEIVE && heads.len() > 1,
            "missing receive predecessor"
        );
        heads = &heads[..heads.len() - 1];
    }
    Ok(commitment(state.root, slot, heads))
}

/// Only the active signature has been authenticated. Call verify after the
/// cyclic proof succeeds, before using the history or updating a wallet.
pub(crate) struct Authenticated {
    signer: PublicKey,
    domain: Domain,
    prefix: [u8; HASH],
    binding: [u8; HASH],
    signature: Vec<u8>,
}

fn domain(op: u32) -> Result<Domain> {
    match op {
        BOOT | LOAD => Ok(Domain::OwnerPrefix),
        SEND => Ok(Domain::Payment),
        RECEIVE => Ok(Domain::Credit),
        REDEEM => Ok(Domain::Redemption),
        _ => bail!("unknown approval operation"),
    }
}

fn check_fields(role: Domain, fields: &[&[u8]]) -> Result<()> {
    match (role, fields) {
        (Domain::Payment | Domain::Credit, [parent, proof]) => {
            ensure!(
                parent.len() == HASH && !proof.is_empty(),
                "invalid transfer fields"
            );
        }
        (Domain::Redemption, [slot, amount, proof]) => {
            ensure!(
                slot.len() == 4 && amount.len() == 16 && !proof.is_empty(),
                "invalid redemption fields"
            );
        }
        _ => bail!("invalid signed frame"),
    }
    Ok(())
}

type Prefixes<'a> = [&'a [Digest]; WALLETS];

fn prefixes(state: &Statement) -> Result<Prefixes<'_>> {
    let mut out: Prefixes<'_> = [&[]; WALLETS];
    for (prefix, row) in out.iter_mut().zip(state.history.as_chunks::<EVENTS>().0) {
        let n = row
            .iter()
            .position(|&h| h == Digest::ZERO)
            .unwrap_or(EVENTS);
        ensure!(
            row[n..].iter().all(|&h| h == Digest::ZERO),
            "gap in owner history"
        );
        *prefix = &row[..n];
    }
    let active = out
        .get(state.slot as usize)
        .context("unknown approval owner")?;
    ensure!(
        active.len().checked_sub(1) == Some(state.seq as usize)
            && active.last() == Some(&state.head),
        "wrong active owner prefix"
    );
    Ok(out)
}

// One part under the OwnerPrefix role. The root pins the grant and its key
// roster. Both the owner slot and the number of heads are little-endian u32.
fn commitment(root: Digest, slot: usize, heads: &[Digest]) -> [u8; HASH] {
    let mut data = Vec::with_capacity(40 + 32 * heads.len());
    data.extend_from_slice(&digest_bytes(root));
    data.extend_from_slice(&(slot as u32).to_le_bytes());
    data.extend_from_slice(&(heads.len() as u32).to_le_bytes());
    for &head in heads {
        data.extend_from_slice(&digest_bytes(head));
    }
    auth::digest(Domain::OwnerPrefix, &[&data])
}

impl Approvals {
    fn active(&self) -> Result<&Approval> {
        self.0.as_ref().context("missing owner approval")
    }

    // The owner appends precisely one head. Every other row must be exactly
    // the longer compatible input row, with no holes or invented extensions.
    fn check_extension(&self, other: Option<&Self>, key: &Key, state: &Statement) -> Result<()> {
        let rows = prefixes(state)?;
        let slot = state.slot as usize;
        let local: Prefixes<'_> = if let Some(previous) = &self.0 {
            let prior = &previous.state;
            ensure!(
                previous.local
                    && prior.root == state.root
                    && prior.slot == state.slot
                    && prior.op != REDEEM
                    && state.op != BOOT
                    && (state.op != LOAD || prior.op == BOOT),
                "wrong local approval parent"
            );
            previous.check(&key.public_key())?;
            prefixes(prior)?
        } else {
            ensure!(state.op == BOOT, "missing local approval parent");
            [&[]; WALLETS]
        };
        let incoming: Prefixes<'_> = if let Some(peer) = other {
            prefixes(&peer.active()?.state)?
        } else {
            ensure!(state.op != RECEIVE, "missing debit approvals");
            [&[]; WALLETS]
        };
        for (i, row) in rows.into_iter().enumerate() {
            ensure!(
                row.starts_with(local[i]) && row.starts_with(incoming[i]),
                "conflicting approval parents"
            );
            if i == slot {
                ensure!(
                    row.len() == local[i].len() + 1 && incoming[i].len() <= local[i].len(),
                    "expected one fresh local head"
                );
            } else {
                ensure!(
                    row == local[i] || row == incoming[i],
                    "unapproved owner extension"
                );
            }
        }
        Ok(())
    }

    /// Bootstrap and Load stay local. Neither can authorize a wire frame.
    pub(crate) fn extend(
        &self,
        other: Option<&Self>,
        key: &Key,
        state: &Statement,
    ) -> Result<Self> {
        ensure!(
            matches!(state.op, BOOT | LOAD) && other.is_none(),
            "expected a local approval"
        );
        self.check_extension(other, key, state)?;
        let prefix = request_prefix(state, false)?;
        let binding = auth::digest(Domain::OwnerPrefix, &[b"LOCAL", &state.op.to_le_bytes()]);
        Ok(Self(Some(Approval {
            state: state.clone(),
            request: None,
            binding,
            signature: key.sign(Domain::OwnerPrefix, &[&prefix, &binding])?,
            local: true,
        })))
    }

    /// Bind the complete proof frame and precisely one active prefix. Only
    /// the transport layer projects the fields after this signature exists.
    pub(crate) fn seal(
        &self,
        delivery: Delivery<'_>,
        key: &Key,
        state: &Statement,
        fields: &[&[u8]],
    ) -> Result<Self> {
        let role = domain(state.op)?;
        check_fields(role, fields)?;
        let request = delivery.check(state)?;
        self.check_extension(delivery.sent(), key, state)?;
        let prefix = request_prefix(state, false)?;
        let mut frame = fields.to_vec();
        frame.push(&prefix);
        let binding = auth::binding(role, &frame);
        let signature = auth::sign_bound(key, role, &frame)?;
        Ok(Self(Some(Approval {
            state: state.clone(),
            request,
            binding,
            signature,
            local: true,
        })))
    }

    /// Signature over the original proof, exact parent and owner prefix.
    pub(crate) fn signature(&self) -> Result<&[u8]> {
        Ok(&self.active()?.signature)
    }

    /// Settlement has no preceding transfer context. Keep the standalone
    /// proof and prefix so the authority can verify an exit in isolation.
    pub(crate) fn seal_redemption(
        &self,
        key: &Key,
        state: &Statement,
        fields: &[&[u8]],
    ) -> Result<(Self, Vec<u8>)> {
        let approved = self.seal(Delivery::Redemption, key, state, fields)?;
        let prefix = request_prefix(state, false)?;
        let mut frame = fields.to_vec();
        frame.extend([prefix.as_slice(), approved.signature()?]);
        let bytes = wire::pack(Domain::Redemption, &frame)?;
        Ok((approved, bytes))
    }

    /// Authenticate the reconstructed frame before doing any expensive FRI work.
    /// The signer is independently selected from the request or redemption.
    pub(crate) fn authenticate(
        public: &[u8],
        domain: Domain,
        fields: &[Vec<u8>],
    ) -> Result<Authenticated> {
        let (signature, rest) = fields.split_last().context("missing owner signature")?;
        let (blob, body) = rest.split_last().context("missing prefix commitment")?;
        let mut parts: Vec<_> = body.iter().map(Vec::as_slice).collect();
        check_fields(domain, &parts)?;
        let prefix: [u8; HASH] = blob
            .as_slice()
            .try_into()
            .context("invalid prefix length")?;
        ensure!(signature.len() == SIZE, "invalid signature length");
        parts.push(&prefix);
        let binding = auth::binding(domain, &parts);
        auth::verify(public, domain, &[&prefix, &binding], signature)?;
        Ok(Authenticated {
            signer: public.try_into()?,
            domain,
            prefix,
            binding,
            signature: signature.clone(),
        })
    }
}

impl Authenticated {
    /// Tie the active signature to the proved statement and its exact parent.
    /// The caller has verified the recursive proof against the enrolled tree.
    pub(crate) fn verify(
        self,
        grant: &Grant,
        state: &Statement,
        delivery: Delivery<'_>,
    ) -> Result<Approvals> {
        ensure!(
            state.root == grant.root()
                && domain(state.op)? == self.domain
                && self.signer == grant.entry(state.slot)?.key,
            "wrong approval context"
        );
        ensure!(
            self.prefix == request_prefix(state, false)?,
            "wrong active approval"
        );
        let request = delivery.check(state)?;
        if let Some(payment) = delivery.sent() {
            let prior = payment.active()?;
            prior.check(&grant.entry(prior.state.slot)?.key)?;
        }
        Ok(Approvals(Some(Approval {
            state: state.clone(),
            request,
            binding: self.binding,
            signature: self.signature,
            local: false,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        grant::{AuthoritySet, Entry, id, issue},
        history::COUNT,
    };

    fn keys() -> Result<[Key; WALLETS]> {
        Ok([
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
        ])
    }

    fn grant(owners: &[Key; WALLETS]) -> Result<Grant> {
        let issuers = keys()?;
        let pins = AuthoritySet::new(issuers.each_ref().map(Key::public_key))?;
        let roster = std::array::from_fn(|i| crate::grant::Enrollment {
            key: owners[i].public_key(),
            owner: digest_bytes(id(&[i as u8])),
            tree: digest_bytes(id(&[7, i as u8])),
            allowance: 1,
        });
        let [a, b, c, d] = [0, 1, 2, 3]
            .map(|i| Entry::enroll(&owners[i], &pins, [1; 32], [2; 32], i as u32, &roster));

        let entries = [a?, b?, c?, d?];
        let bytes = issue(
            &pins,
            [1; 32],
            [2; 32],
            &entries,
            [(0, &issuers[0]), (1, &issuers[1]), (3, &issuers[3])],
        )?;
        Grant::verify(&pins, [1; 32], [2; 32], WALLETS as u128, &bytes)
    }

    // These unit tests isolate authentication of public heads. The wallet
    // integration tests obtain the same statements from cyclic proof verification.
    fn state(grant: &Grant, slot: usize, op: u32, rows: [&[u8]; WALLETS]) -> Statement {
        let mut history = [Digest::ZERO; COUNT];
        for (row, labels) in history.as_chunks_mut::<EVENTS>().0.iter_mut().zip(rows) {
            for (head, label) in row.iter_mut().zip(labels) {
                *head = id(&[*label]);
            }
        }
        let seq = rows[slot].len() - 1;
        Statement {
            root: grant.root(),
            slot: slot as u32,
            seq: seq as u32,
            op,
            head: history[slot * EVENTS + seq],
            tag: Digest::ZERO,
            history,
        }
    }

    const BODY: &[&[u8]] = &[&[42; HASH], b"public proof bytes"];

    fn signed_fields(approval: &Approvals) -> Result<Vec<Vec<u8>>> {
        let active = approval.active()?;
        Ok(vec![
            BODY[0].to_vec(),
            BODY[1].to_vec(),
            request_prefix(&active.state, false)?.to_vec(),
            approval.signature()?.to_vec(),
        ])
    }

    // Sign independently of the local wallet extension path.
    fn debit_fields(owners: &[Key; WALLETS], sent: &Statement) -> Result<Vec<Vec<u8>>> {
        let prefix = request_prefix(sent, false)?;
        let mut fields = vec![
            BODY[0].to_vec(),
            BODY[1].to_vec(),
            prefix.to_vec(),
            Vec::new(),
        ];
        resign(&mut fields, &owners[sent.slot as usize], Domain::Payment)?;
        Ok(fields)
    }

    fn addressed_to(prior: &Statement) -> Result<Delivery<'static>> {
        Ok(Delivery::Payment {
            recipient: prior.slot,
            opening: prior.head,
            prefix: request_prefix(prior, false)?,
        })
    }

    fn resign(fields: &mut [Vec<u8>], key: &Key, role: Domain) -> Result<()> {
        fields[3] = auth::sign_bound(key, role, &[&fields[0], &fields[1], &fields[2]])?;
        Ok(())
    }

    fn to_new_recipient(sent: &Statement) -> Delivery<'static> {
        Delivery::Payment {
            recipient: (sent.slot + 1) % WALLETS as u32,
            opening: id(b"another opening"),
            prefix: [42; HASH],
        }
    }

    fn debit(grant: &Grant, sent: &Statement, fields: &[Vec<u8>]) -> Result<Approvals> {
        Approvals::authenticate(&grant.entry(sent.slot)?.key, Domain::Payment, fields)?.verify(
            grant,
            sent,
            to_new_recipient(sent),
        )
    }

    #[test]
    fn extension_binds_the_entire_prefix_before_signing() -> Result<()> {
        let owners = keys()?;
        let grant = grant(&owners)?;
        let key = &owners[3];
        let first = state(&grant, 3, BOOT, [&[], &[], &[], &[1]]);
        let boot = Approvals::default().extend(None, key, &first)?;
        let loaded = state(&grant, 3, LOAD, [&[], &[], &[], &[1, 2]]);
        let approval = boot.extend(None, key, &loaded)?;
        let mut damaged = boot.clone();
        damaged.0.as_mut().unwrap().signature[1] ^= 1;
        assert!(damaged.extend(None, key, &loaded).is_err());
        let fork = state(&grant, 3, LOAD, [&[], &[], &[], &[9, 2]]);
        assert!(boot.extend(None, key, &fork).is_err());
        assert!(boot.extend(None, &owners[1], &loaded).is_err());
        assert!(approval.extend(None, key, &loaded).is_err());
        assert!(boot.seal(Delivery::Redemption, key, &loaded, BODY).is_err());

        let sent = state(&grant, 3, SEND, [&[], &[], &[], &[1, 2, 3]]);
        assert!(approval.extend(None, key, &sent).is_err());
        assert!(
            boot.seal(to_new_recipient(&sent), key, &sent, BODY)
                .is_err()
        );
        let payment = approval.seal(to_new_recipient(&sent), key, &sent, BODY)?;
        let fields = signed_fields(&payment)?;
        assert_eq!(fields[2].len(), HASH);
        assert_eq!(fields[3], payment.active()?.signature);
        debit(&grant, &sent, &fields)?;
        let mut message = digest_bytes(sent.root).to_vec();
        message.extend_from_slice(&3u32.to_le_bytes());
        message.extend_from_slice(&3u32.to_le_bytes());
        for label in 1..=3 {
            message.extend_from_slice(&digest_bytes(id(&[label])));
        }
        assert_eq!(fields[2], auth::digest(Domain::OwnerPrefix, &[&message]));
        // Correct current key, valid envelope, wrong root, slot, count or head.
        for offset in [0, 32, 36, 40] {
            let mut other = message.clone();
            other[offset] ^= 1;
            let mut wrong = fields.clone();
            wrong[2] = auth::digest(Domain::OwnerPrefix, &[&other]).to_vec();
            resign(&mut wrong, key, Domain::Payment)?;
            let authenticated =
                Approvals::authenticate(&key.public_key(), Domain::Payment, &wrong)?;
            assert!(
                authenticated
                    .verify(&grant, &sent, to_new_recipient(&sent))
                    .is_err()
            );
        }
        let mut gap = sent.clone();
        gap.history[3 * EVENTS + 1] = Digest::ZERO;
        assert!(
            approval
                .seal(to_new_recipient(&gap), key, &gap, BODY)
                .is_err()
        );
        assert!(debit(&grant, &gap, &fields).is_err());
        let mut wrong = sent.clone();
        wrong.root = id(b"foreign");
        assert!(debit(&grant, &wrong, &fields).is_err());
        wrong = sent.clone();
        wrong.op = RECEIVE;
        assert!(debit(&grant, &wrong, &fields).is_err());
        let mut foreign = fields.clone();
        resign(&mut foreign, &owners[2], Domain::Payment)?;
        let authenticated =
            Approvals::authenticate(&owners[2].public_key(), Domain::Payment, &foreign)?;
        assert!(
            authenticated
                .verify(&grant, &sent, to_new_recipient(&sent))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn exact_frame_and_role_required_before_proof_verification() -> Result<()> {
        let owners = keys()?;
        let grant = grant(&owners)?;
        let sent = state(&grant, 0, SEND, [&[1, 2], &[], &[], &[]]);
        let fields = debit_fields(&owners, &sent)?;
        let public = owners[0].public_key();
        let check = |f: &[Vec<u8>]| Approvals::authenticate(&public, Domain::Payment, f);
        check(&fields)?;
        assert!(Approvals::authenticate(&public, Domain::Credit, &fields).is_err());
        assert!(Approvals::authenticate(&public, Domain::OwnerPrefix, &fields).is_err());
        for i in 0..fields.len() {
            let mut bad = fields.clone();
            bad[i][0] ^= 1;
            assert!(check(&bad).is_err());
            let mut bad = fields.clone();
            bad[i].pop();
            assert!(check(&bad).is_err());
            let mut bad = fields.clone();
            bad[i].push(0);
            assert!(check(&bad).is_err());
        }
        for len in 0..fields.len() {
            assert!(check(&fields[..len]).is_err());
        }
        // A valid signature under the retired one-head role has the same byte
        // length. Neither it nor an isolated owner-prefix signature can seal a frame.
        use ml_dsa::{MlDsa65, Signature, Signer, SigningKey, Verifier, VerifyingKey};
        use sha2::{Digest as _, Sha384};
        let key = SigningKey::<MlDsa65>::from_seed(&[31u8; 32].into());
        let old_public: &VerifyingKey<MlDsa65> = key.as_ref();
        let digest = Sha384::new()
            .chain_update(b"IROHA-KAGEMUSHA-PQ-MLDSA65-SHA384-V1\0HEAD\0")
            .chain_update(1u64.to_be_bytes())
            .chain_update(68u64.to_be_bytes())
            .chain_update(digest_bytes(sent.root))
            .chain_update(0u32.to_le_bytes())
            .chain_update(digest_bytes(sent.head))
            .finalize();
        let signature: Signature<MlDsa65> = key.sign(&digest);
        assert!(old_public.verify(&digest, &signature).is_ok());
        let mut old = fields.clone();
        old[3] = signature.encode().to_vec();
        assert!(
            Approvals::authenticate(old_public.encode().as_slice(), Domain::Payment, &old).is_err()
        );
        old[3] = owners[0].sign(Domain::OwnerPrefix, &[&old[2]])?;
        assert!(check(&old).is_err());
        old[2] = old[3].clone();
        old[3] = owners[0].sign(Domain::Payment, &[&old[0], &old[1], &old[2]])?;
        assert!(check(&old).is_err());
        Ok(())
    }

    #[test]
    fn all_rows_use_one_prefix_and_even_signed_suffixes_are_rejected() -> Result<()> {
        let owners = keys()?;
        let grant = grant(&owners)?;
        let sent = state(&grant, 0, SEND, [&[1, 2, 3], &[4, 5], &[7, 8], &[10, 11]]);
        let fields = debit_fields(&owners, &sent)?;
        assert_eq!(fields[2].len(), 48);
        debit(&grant, &sent, &fields)?;
        let mut gap = sent.clone();
        gap.history[EVENTS] = Digest::ZERO;
        assert!(debit(&grant, &gap, &fields).is_err());

        // A valid payment signature from another wallet must never be
        // appended, even under an authentic signature covering that suffix.
        let other = commitment(sent.root, 1, prefixes(&sent)?[1]);
        let digest = auth::binding(Domain::Payment, &[BODY[0], BODY[1], &other]);
        let signature = owners[1].sign(Domain::Payment, &[&other, &digest])?;
        let mut suffix = digest.to_vec();
        suffix.extend_from_slice(&signature);
        for len in [1, HASH, suffix.len()] {
            let mut bad = fields.clone();
            bad[2].extend_from_slice(&suffix[..len]);
            let binding = auth::binding(Domain::Payment, &[&bad[0], &bad[1], &bad[2]]);
            bad[3] = owners[0].sign(Domain::Payment, &[&bad[2][..HASH], &binding])?;
            auth::verify(
                &owners[0].public_key(),
                Domain::Payment,
                &[&bad[2][..HASH], &binding],
                &bad[3],
            )?;
            assert!(
                Approvals::authenticate(&owners[0].public_key(), Domain::Payment, &bad).is_err()
            );
            let packed =
                wire::wrong_schema(Domain::Payment, &[&bad[0], &bad[1], &bad[2], &bad[3]])?;
            assert!(wire::unpack(Domain::Payment, &packed, &[HASH, 512, MAX_BYTES, SIZE]).is_err());
            assert!(wire::TransferFrameV1::unpack(Domain::Payment, &packed, 512).is_err());
        }
        Ok(())
    }

    // Build the receiver's local history through a previous credit so the
    // next merge has independent ancestors on both sides.
    fn local_credit(grant: &Grant, owners: &[Key; WALLETS], third: u8) -> Result<Approvals> {
        let first = state(grant, 1, BOOT, [&[], &[4], &[], &[]]);
        let boot = Approvals::default().extend(None, &owners[1], &first)?;
        let prior = state(grant, 3, SEND, [&[1], &[], &[third], &[10, 11]]);
        let payment = Approvals::authenticate(
            &owners[3].public_key(),
            Domain::Payment,
            &debit_fields(owners, &prior)?,
        )?
        .verify(grant, &prior, addressed_to(&first)?)?;
        let mut received = state(grant, 1, RECEIVE, [&[1], &[4, 5], &[third], &[10, 11]]);
        received.tag = credit_tag(&prior);
        boot.seal(Delivery::Credit(&payment), &owners[1], &received, BODY)
    }

    #[test]
    fn credit_merges_both_complete_prefixes_and_rechecks_the_payment() -> Result<()> {
        let owners = keys()?;
        let grant = grant(&owners)?;
        let sent = state(&grant, 0, SEND, [&[1, 2, 3], &[4], &[7, 8], &[10]]);
        let local = local_credit(&grant, &owners, 7)?;
        let mut received = state(
            &grant,
            1,
            RECEIVE,
            [&[1, 2, 3], &[4, 5, 6], &[7, 8], &[10, 11]],
        );
        received.tag = credit_tag(&sent);
        let payment = Approvals::authenticate(
            &owners[0].public_key(),
            Domain::Payment,
            &debit_fields(&owners, &sent)?,
        )?
        .verify(&grant, &sent, addressed_to(&local.active()?.state)?)?;
        let credit = local.seal(Delivery::Credit(&payment), &owners[1], &received, BODY)?;
        let fields = signed_fields(&credit)?;
        assert_eq!(fields[2].len(), HASH);
        let authenticate = |fields: &[Vec<u8>]| {
            Approvals::authenticate(&owners[1].public_key(), Domain::Credit, fields)
        };
        let checked =
            authenticate(&fields)?.verify(&grant, &received, Delivery::Credit(&payment))?;
        assert_eq!(checked.active()?.signature, credit.active()?.signature);
        assert!(
            authenticate(&fields)?
                .verify(&grant, &received, Delivery::Redemption)
                .is_err()
        );
        let mut damaged = payment.clone();
        damaged.0.as_mut().unwrap().signature[1] ^= 1;
        assert!(
            authenticate(&fields)?
                .verify(&grant, &received, Delivery::Credit(&damaged))
                .is_err()
        );
        for offset in [0, 1] {
            let mut wrong = payment.clone();
            let request = wrong.0.as_mut().unwrap().request.as_mut().unwrap();
            if offset == 0 {
                request.opening = id(b"wrong predecessor");
            } else {
                request.prefix[0] ^= 1;
            }
            assert!(
                authenticate(&fields)?
                    .verify(&grant, &received, Delivery::Credit(&wrong))
                    .is_err()
            );
            assert!(
                local
                    .seal(Delivery::Credit(&wrong), &owners[1], &received, BODY)
                    .is_err()
            );
        }
        let mut wrong = received.clone();
        wrong.tag = id(b"wrong parent");
        assert!(
            authenticate(&fields)?
                .verify(&grant, &wrong, Delivery::Credit(&payment))
                .is_err()
        );
        // Correctly signed fork with an unchanged final head.
        let mut fork = received.clone();
        fork.history[EVENTS] = id(&[99]);
        let mut bad = fields.clone();
        bad[2][..HASH].copy_from_slice(&commitment(fork.root, 1, prefixes(&fork)?[1]));
        resign(&mut bad, &owners[1], Domain::Credit)?;
        assert!(
            authenticate(&bad)?
                .verify(&grant, &fork, Delivery::Credit(&payment))
                .is_err()
        );
        assert!(
            local
                .seal(Delivery::Credit(&payment), &owners[1], &fork, BODY)
                .is_err()
        );
        let other = local_credit(&grant, &owners, 98)?;
        assert!(
            other
                .seal(Delivery::Credit(&payment), &owners[1], &received, BODY)
                .is_err()
        );
        let mut unapproved = received.clone();
        unapproved.history[3 * EVENTS + 2] = id(&[12]);
        assert!(
            local
                .seal(Delivery::Credit(&payment), &owners[1], &unapproved, BODY)
                .is_err()
        );
        let mut shortened = received;
        shortened.history[2 * EVENTS + 1] = Digest::ZERO;
        assert!(
            local
                .seal(Delivery::Credit(&payment), &owners[1], &shortened, BODY)
                .is_err()
        );
        assert!(
            authenticate(&fields)?
                .verify(&grant, &shortened, Delivery::Credit(&payment))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn recipient_binding_and_redemption_survive_the_next_payment() -> Result<()> {
        let owners = keys()?;
        let grant = grant(&owners)?;
        let sent = state(&grant, 0, SEND, [&[1, 2], &[], &[], &[]]);
        let prior = state(&grant, 1, BOOT, [&[], &[3], &[], &[]]);
        let mut received = state(&grant, 1, RECEIVE, [&[1, 2], &[3, 4], &[], &[]]);
        received.tag = credit_tag(&sent);
        let first = state(&grant, 0, BOOT, [&[1], &[], &[], &[]]);
        let boot = Approvals::default().extend(None, &owners[0], &first)?;
        let payment = boot.seal(addressed_to(&prior)?, &owners[0], &sent, BODY)?;
        let local = Approvals::default().extend(None, &owners[1], &prior)?;
        let credit = local.seal(Delivery::Credit(&payment), &owners[1], &received, BODY)?;
        let fields = signed_fields(&credit)?;
        assert_eq!(fields[2].len(), HASH);
        let checked = Approvals::authenticate(&owners[1].public_key(), Domain::Credit, &fields)?
            .verify(&grant, &received, Delivery::Credit(&payment))?;
        assert_eq!(checked.active()?.signature, credit.active()?.signature);
        let next = state(&grant, 1, SEND, [&[1, 2], &[3, 4, 5], &[], &[]]);
        // A returning recipient must request the exact known prefix.
        let same = Delivery::Payment {
            recipient: 0,
            opening: sent.head,
            prefix: request_prefix(&sent, false)?,
        };
        assert_eq!(same.check_recipient(&received)?, Some(0));
        let saved = credit.seal(same, &owners[1], &next, BODY)?;
        let short = signed_fields(&saved)?;
        assert_eq!(short[2].len(), HASH);
        let authenticate =
            || Approvals::authenticate(&owners[1].public_key(), Domain::Payment, &short);
        let input = authenticate()?.verify(&grant, &next, same)?;
        assert_eq!(input.active()?.signature, saved.active()?.signature);
        let wrong = Delivery::Payment {
            recipient: 0,
            opening: sent.head,
            prefix: [0; HASH],
        };
        assert!(credit.seal(wrong, &owners[1], &next, BODY).is_err());
        assert!(authenticate()?.verify(&grant, &next, wrong).is_err());
        let stale = Delivery::Payment {
            recipient: 0,
            opening: sent.history[0],
            prefix: [0; HASH],
        };
        assert!(credit.seal(stale, &owners[1], &next, BODY).is_err());
        assert!(stale.check_recipient(&received).is_err());
        assert!(wrong.check_recipient(&received).is_err());
        let mut unrelated = state(&grant, 2, RECEIVE, [&[1, 2], &[3, 4, 5], &[7, 8], &[]]);
        unrelated.tag = credit_tag(&next);
        assert!(input.active()?.check_credit(&unrelated).is_err());
        let mut reply = state(&grant, 0, RECEIVE, [&[1, 2, 6], &[3, 4, 5], &[], &[]]);
        reply.tag = credit_tag(&next);
        assert_eq!(request_prefix(&reply, true)?, request_prefix(&sent, false)?);
        let response = payment.seal(Delivery::Credit(&input), &owners[0], &reply, BODY)?;
        let reply_fields = signed_fields(&response)?;
        Approvals::authenticate(&owners[0].public_key(), Domain::Credit, &reply_fields)?.verify(
            &grant,
            &reply,
            Delivery::Credit(&saved),
        )?;
        let returned = saved;
        let terminal = state(&grant, 1, REDEEM, [&[1, 2], &[3, 4, 5, 6], &[], &[]]);
        let (closed, note) = returned.seal_redemption(
            &owners[1],
            &terminal,
            &[&1u32.to_le_bytes(), &1u128.to_le_bytes(), BODY[1]],
        )?;
        assert!(
            input
                .seal(
                    Delivery::Redemption,
                    &owners[1],
                    &terminal,
                    &[&1u32.to_le_bytes(), &1u128.to_le_bytes(), BODY[1]]
                )
                .is_err()
        );
        let fields = wire::unpack(Domain::Redemption, &note, &[4, 16, 512, MAX_BYTES, SIZE])?;
        let check = |fields: &[Vec<u8>]| {
            Approvals::authenticate(&owners[1].public_key(), Domain::Redemption, fields)
        };
        check(&fields)?.verify(&grant, &terminal, Delivery::Redemption)?;
        for offset in 0..fields.len() {
            let mut changed = fields.clone();
            changed[offset][0] ^= 1;
            assert!(check(&changed).is_err());
        }
        assert!(
            closed
                .seal(to_new_recipient(&next), &owners[1], &next, BODY)
                .is_err()
        );
        Ok(())
    }
}
