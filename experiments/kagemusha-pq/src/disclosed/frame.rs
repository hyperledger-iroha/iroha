//! A single canonical Norito frame for each leg. No private-profile decoder,
//! attachments, transport-side lookups or algorithm negotiation.

use super::{
    Grant,
    proof::{EVENTS, Head, MAX_PROOF, Nonce, Proof, SUITE, Terms, take},
};
use crate::auth::{self, Domain, Key};
use anyhow::{Result, bail, ensure};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use sha2::{Digest, Sha384};

pub(super) const MAX: usize = 10_033;
const VERSION: u8 = 1;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::disclosed::FrameV1")]
pub(super) struct FrameV1 {
    pub version: u8,
    pub stage: u8,
    pub slot: u8,
    pub body: Vec<u8>,
    pub signature: [u8; 3309],
}

fn stage(domain: Domain) -> Result<u8> {
    Ok(match domain {
        Domain::Request => 2,
        Domain::Payment => 3,
        Domain::Credit => 4,
        Domain::Redemption => 5,
        Domain::OwnerPrefix if crate::EVENT_APPROVALS => 6,
        _ => bail!("invalid disclosed frame role"),
    })
}

impl FrameV1 {
    fn context(&self, grant: &Grant) -> Head {
        auth::digest(
            Domain::OwnerPrefix,
            &[SUITE, grant.root(), &[self.version, self.stage, self.slot]],
        )
    }

    pub fn seal(
        grant: &Grant,
        key: &Key,
        slot: u8,
        role: Domain,
        parent: &[u8],
        body: Vec<u8>,
    ) -> Result<Vec<u8>> {
        ensure!(
            !body.is_empty() && body.len() <= MAX_PROOF && parent.len() <= MAX,
            "invalid frame input"
        );
        ensure!(
            grant.entry(usize::from(slot))?.key == key.public_key(),
            "wrong frame owner"
        );
        let mut f = Self {
            version: VERSION,
            stage: stage(role)?,
            slot,
            body,
            signature: [0; 3309],
        };
        let ctx = f.context(grant);
        let p = Sha384::digest(parent);
        let fields: &[&[u8]] = &[p.as_slice(), &f.body, &ctx];
        let signature = match role {
            Domain::Payment | Domain::Credit => auth::sign_bound(key, role, fields)?,
            _ => key.sign(role, fields)?,
        };
        f.signature = signature.as_slice().try_into()?;
        let bytes = norito::encode_canonical(&f)?;
        ensure!(
            bytes.len() <= MAX && f.body.len() <= MAX_PROOF,
            "oversized signed proof"
        );
        Ok(bytes)
    }

    pub fn open(grant: &Grant, role: Domain, parent: &[u8], bytes: &[u8]) -> Result<Self> {
        ensure!(
            (1..=MAX).contains(&bytes.len()) && parent.len() <= MAX,
            "frame too large or empty"
        );
        let limits = DecodeLimits::new(MAX_PROOF, MAX, MAX, MAX * 4, 8);
        let f: Self = norito::decode_canonical_with_limits(bytes, limits)?;
        ensure!(
            f.version == VERSION && f.stage == stage(role)? && !f.body.is_empty(),
            "wrong frame context"
        );
        let key = &grant.entry(usize::from(f.slot))?.key;
        let ctx = f.context(grant);
        let p = Sha384::digest(parent);
        let fields: &[&[u8]] = &[p.as_slice(), &f.body, &ctx];
        match role {
            Domain::Payment | Domain::Credit => auth::verify(
                key,
                role,
                &[&ctx, &auth::binding(role, fields)],
                &f.signature,
            )?,
            _ => auth::verify(key, role, fields, &f.signature)?,
        }
        Ok(f)
    }
}

pub(super) struct Quote {
    pub terms: Terms,
    pub prior: Head,
    pub nonce: Nonce,
    pub history: Option<Proof>,
}

impl Quote {
    pub fn seal(self, grant: &Grant, key: &Key) -> Result<Vec<u8>> {
        let mut body = Vec::with_capacity(113);
        body.push(self.terms.from);
        body.extend(self.terms.amount.to_le_bytes());
        body.extend(self.terms.fee.to_le_bytes());
        body.extend(self.prior);
        body.extend(self.nonce);
        ensure!(
            self.history.is_some() == crate::EVENT_APPROVALS,
            "wrong request format"
        );
        if let Some(history) = self.history {
            history.check_capacity(2)?;
            body.extend(history.encode()?);
        }
        FrameV1::seal(grant, key, self.terms.to, Domain::Request, &[], body)
    }
    pub fn open(grant: &Grant, request: &[u8]) -> Result<Self> {
        let f = FrameV1::open(grant, Domain::Request, &[], request)?;
        let mut bytes = f.body.as_slice();
        let terms = Terms {
            from: take::<1>(&mut bytes)?[0],
            to: f.slot,
            amount: u128::from_le_bytes(take(&mut bytes)?),
            fee: u128::from_le_bytes(take(&mut bytes)?),
        };
        let charge = terms.charge(grant)?;
        let prior = take(&mut bytes)?;
        let nonce = take(&mut bytes)?;
        ensure!(prior != [0; 48] && nonce != [0; 32], "invalid quote body");
        let history = if crate::EVENT_APPROVALS {
            let p = Proof::decode(bytes)?;
            p.check_capacity(2)?;
            let row = p.row(terms.to)?;
            let allowance = grant.entry(usize::from(terms.to))?.allowance;
            let tip = p.verify(grant, terms.to)?.tip(terms.to)?;
            ensure!(
                tip.head == prior && row.len() < EVENTS - 1 && (allowance == 0 || row.len() >= 2),
                "incorrect quote history"
            );
            ensure!(
                tip.balance
                    .checked_add(charge)
                    .is_some_and(|n| n <= grant.reserve()),
                "impossible request"
            );
            Some(p)
        } else {
            ensure!(bytes.is_empty(), "trailing request bytes");
            None
        };
        Ok(Self {
            terms,
            prior,
            nonce,
            history,
        })
    }

    // A sender that has already committed this offer can never issue
    // a refusal, even if that debit itself consumed the remaining space.
    // Otherwise the union only grows under compatible future extensions.
    pub fn prove_exhaustion(&self, grant: &Grant, payer: &Proof) -> Result<()> {
        let recipient = self
            .history
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing recipient history"))?;
        let offer = self.terms.commitment(grant, &self.prior, &self.nonce);
        ensure!(!payer.row(self.terms.from)?.iter().any(|event|
            matches!(event, super::proof::Event::Send {offer: earlier, ..} if earlier == &offer)
        ), "debit already committed");
        let mut merged = payer.clone();
        merged.merge(recipient)?;
        // Accept a terminal sender too. Both conditions are permanent.
        ensure!(!merged.has_capacity(2), "transfer still possible");
        Ok(())
    }

    // No party may contribute a future local row for the other party.
    // A payment contains the debit already. Before signing reserve both
    // event slots over the union, counting shared prefixes only once.
    pub fn preflight(&self, payer: &Proof, includes_debit: bool) -> Result<()> {
        if let Some(recipient) = &self.history {
            let Terms { from, to, .. } = self.terms;
            let prefix = payer.row(from)?;
            let signed = prefix.len().checked_sub(usize::from(includes_debit));
            ensure!(
                signed.is_some_and(|n| recipient.rows[usize::from(from)].len() <= n)
                    && recipient.row(to)?.starts_with(payer.row(to)?),
                "stale transfer history"
            );
            let mut merged = payer.clone();
            merged.merge(recipient)?;
            merged.check_capacity(if includes_debit { 1 } else { 2 })?;
        }
        Ok(())
    }
}
