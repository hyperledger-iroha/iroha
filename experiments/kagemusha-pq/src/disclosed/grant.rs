//! Public replay allocations for the disclosed-history experiment.
//!
//! The caller supplies an independent, fresh scope and four issuer pins.
//! Reusing a scope or an LM-OTS key across grants must be prevented at issuance.
//! This local check enforces key separation within a single allocation.

use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use ml_dsa::{EncodedVerifyingKey, MlDsa65, VerifyingKey};
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};
use sha2::{Digest, Sha384};

use crate::auth::{self, Domain, Key};

use super::proof::SUITE;
const MAX_GRANT: usize = 36 * 1024;

/// Ordered owner enrollment. Event verification keys are in sequence order.
#[derive(Clone, Copy, NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::disclosed::ProposalV1")]
pub(super) struct Proposal {
    /// The owner's ML-DSA-65 verification key.
    pub(super) key: [u8; 1952],
    /// Independent LM-OTS identifier for this owner's event keys.
    pub(super) id: [u8; 16],
    /// One LM-OTS public value for each possible event.
    pub(super) keys: [[u8; 32]; 8],
    /// Initial allocation in units of the pinned scope.
    pub(super) allowance: u128,
}

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::disclosed::SignatureV1")]
struct SignatureV1 {
    bytes: [u8; 3309],
}

impl SignatureV1 {
    fn sign(key: &Key, domain: Domain, fields: &[&[u8]]) -> Result<Self> {
        Ok(Self {
            bytes: key.sign(domain, fields)?.as_slice().try_into()?,
        })
    }
}

// All counts are fixed by the schema. The issuer pins are supplied by the
// verifier and are included in the signed allocation digest.
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::disclosed::GrantV1")]
struct GrantV1 {
    version: u8,
    scope: [u8; 32],
    roster: [Proposal; 4],
    delegations: [SignatureV1; 4],
    quorum: [u8; 3],
    approvals: [SignatureV1; 3],
}

/// Verified replay context. Contains public data only.
pub(super) struct Grant {
    roster: [Proposal; 4],
    root: [u8; 48],
    reserve: u128,
}

// Include the non-signing issuer in validation too. Disallow the degenerate
// all-zero public vector even when its 32-byte matrix seed is nonzero.
fn check_key(key: &[u8; 1952]) -> Result<()> {
    ensure!(key[32..].iter().any(|&b| b != 0), "empty ML-DSA vector");
    let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(key.as_slice())
        .map_err(|_| anyhow::anyhow!("invalid ML-DSA key length"))?;
    ensure!(
        VerifyingKey::<MlDsa65>::decode(&encoded).encode() == encoded,
        "noncanonical ML-DSA key"
    );
    Ok(())
}

// A fixed-width, ordered transcript. The root identifies the allocation even
// if another valid quorum certifies it, or an owner signs it again.
fn allocation(
    issuers: &[[u8; 1952]; 4],
    scope: [u8; 32],
    roster: &[Proposal; 4],
) -> Result<([u8; 48], u128)> {
    ensure!(scope != [0; 32], "empty grant scope");
    let mut h = Sha384::new();
    h.update(SUITE);
    h.update(b"\0ALLOCATION\0");
    h.update([3, 4, 4, 8]); // quorum, pins, wallets, events
    h.update(scope);
    for (i, key) in issuers.iter().enumerate() {
        check_key(key)?;
        ensure!(!issuers[..i].contains(key), "duplicate issuer");
        h.update(key);
    }
    let mut reserve = 0u128;
    let mut event_keys = BTreeSet::new();
    for (slot, entry) in roster.iter().enumerate() {
        check_key(&entry.key)?;
        ensure!(!issuers.contains(&entry.key), "issuer is a wallet owner");
        ensure!(entry.id != [0; 16], "empty LM-OTS identifier");
        ensure!(
            roster[..slot]
                .iter()
                .all(|other| { entry.key != other.key && entry.id != other.id }),
            "duplicate owner key or LM-OTS identifier"
        );
        for key in &entry.keys {
            ensure!(
                *key != [0; 32] && event_keys.insert(key),
                "empty or repeated LM-OTS key"
            );
        }
        reserve = reserve
            .checked_add(entry.allowance)
            .context("grant overflow")?;
        h.update([slot as u8]);
        h.update(entry.key.as_slice());
        h.update(entry.id);
        h.update(entry.keys.as_flattened());
        h.update(entry.allowance.to_le_bytes());
    }
    ensure!(reserve != 0, "empty grant");
    Ok((h.finalize().into(), reserve))
}

// The approved suite delegates only the two deterministic transitions.
// All subsequent choices require a signature at that exact event position.
fn delegation<'a>(root: &'a [u8; 48], slot: &'a [u8; 1]) -> Vec<&'a [u8]> {
    if crate::EVENT_APPROVALS {
        vec![
            SUITE,
            b"BOOTSTRAP-ZERO-AND-LOAD-EXACT-ALLOWANCE",
            root,
            slot,
        ]
    } else {
        vec![SUITE, root, slot]
    }
}

// The issuer certifies every exact delegation, alongside the roster root
// and the ordered set of participating issuers.
fn certification<'a>(
    root: &'a [u8; 48],
    quorum: &'a [u8; 3],
    delegations: &'a [SignatureV1; 4],
) -> [&'a [u8]; 7] {
    [
        SUITE,
        root,
        quorum,
        &delegations[0].bytes,
        &delegations[1].bytes,
        &delegations[2].bytes,
        &delegations[3].bytes,
    ]
}

/// Collect four software owner delegations, then certify them with issuers
/// zero through two. All signers must see the same complete proposal.
pub(super) fn issue(
    issuers: &[Key; 4],
    scope: [u8; 32],
    roster: [Proposal; 4],
    owners: [&Key; 4],
) -> Result<Vec<u8>> {
    let (root, _) = allocation(&issuers.each_ref().map(Key::public_key), scope, &roster)?;
    for (entry, owner) in roster.iter().zip(owners) {
        ensure!(entry.key == owner.public_key(), "incorrect owner signer");
    }
    let [a, b, c, d] = [0usize, 1, 2, 3].map(|slot| {
        SignatureV1::sign(
            owners[slot],
            Domain::Delegation,
            &delegation(&root, &[slot as u8]),
        )
    });
    let delegations = [a?, b?, c?, d?];
    let quorum = [0, 1, 2];
    let fields = certification(&root, &quorum, &delegations);
    let [a, b, c] = quorum.map(|i| SignatureV1::sign(&issuers[i as usize], Domain::Grant, &fields));
    let bytes = norito::encode_canonical(&GrantV1 {
        version: 1,
        scope,
        roster,
        delegations,
        quorum,
        approvals: [a?, b?, c?],
    })?;
    ensure!(bytes.len() <= MAX_GRANT, "oversized grant");
    Ok(bytes)
}

impl Grant {
    /// Authenticate one complete grant under independently supplied pins.
    pub(super) fn verify(
        issuers: &[[u8; 1952]; 4],
        scope: [u8; 32],
        reserve: u128,
        bytes: &[u8],
    ) -> Result<Self> {
        ensure!((1..=MAX_GRANT).contains(&bytes.len()), "grant length");
        let grant: GrantV1 = norito::decode_canonical(bytes)?;
        ensure!(grant.version == 1 && grant.scope == scope, "grant context");
        let [a, b, c] = grant.quorum;
        ensure!(a < b && b < c && c < 4, "invalid grant quorum");
        let (root, total) = allocation(issuers, scope, &grant.roster)?;
        ensure!(total == reserve, "incorrect grant reserve");
        let fields = certification(&root, &grant.quorum, &grant.delegations);
        for (i, signature) in grant.quorum.into_iter().zip(&grant.approvals) {
            auth::verify(
                &issuers[i as usize],
                Domain::Grant,
                &fields,
                &signature.bytes,
            )?;
        }
        for (slot, signature) in grant.delegations.iter().enumerate() {
            auth::verify(
                &grant.roster[slot].key,
                Domain::Delegation,
                &delegation(&root, &[slot as u8]),
                &signature.bytes,
            )?;
        }
        Ok(Self {
            roster: grant.roster,
            root,
            reserve,
        })
    }

    /// Scope of all transfers and settlements authorized by this allocation.
    pub(super) fn root(&self) -> &[u8; 48] {
        &self.root
    }

    /// Return the authenticated enrollment for one wallet slot.
    pub(super) fn entry(&self, slot: usize) -> Result<&Proposal> {
        self.roster.get(slot).context("unknown wallet slot")
    }

    /// Checked sum of the four allowances.
    pub(super) fn reserve(&self) -> u128 {
        self.reserve
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: [u8; 32] = [7; 32];

    fn keys() -> Result<[Key; 4]> {
        Ok([
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
        ])
    }

    fn proposals(owners: &[Key; 4]) -> [Proposal; 4] {
        std::array::from_fn(|slot| Proposal {
            key: owners[slot].public_key(),
            id: [slot as u8 + 1; 16],
            keys: std::array::from_fn(|i| [(8 * slot + i + 1) as u8; 32]),
            allowance: [90, 10, 0, 0][slot],
        })
    }

    #[test]
    fn pinned_canonical_grant_and_quorum() -> Result<()> {
        let issuers = keys()?;
        let owners = keys()?;
        let pins = issuers.each_ref().map(Key::public_key);
        let roster = proposals(&owners);
        let bytes = issue(&issuers, SCOPE, roster, owners.each_ref())?;
        let verify = |data: &[u8]| Grant::verify(&pins, SCOPE, 100, data);
        let checked = verify(&bytes)?;
        assert_eq!(checked.reserve(), 100);
        assert_eq!(checked.root(), &allocation(&pins, SCOPE, &roster)?.0);
        for (i, entry) in roster.iter().enumerate() {
            let actual = checked.entry(i)?;
            assert_eq!(actual.id, entry.id);
            assert_eq!(actual.keys, entry.keys);
            assert_eq!(actual.key, entry.key);
            assert_eq!(actual.allowance, entry.allowance);
        }
        assert!(checked.entry(4).is_err());
        assert!(Grant::verify(&pins, [8; 32], 100, &bytes).is_err());
        assert!(Grant::verify(&pins, SCOPE, 101, &bytes).is_err());
        assert!(verify(&bytes[1..]).is_err());
        assert!(verify(&bytes[..bytes.len() - 1]).is_err());
        assert!(verify(&[&bytes[..], &[0]].concat()).is_err());
        assert!(verify(&vec![0; MAX_GRANT + 1]).is_err());
        let mut other = pins;
        other[3] = Key::generate()?.public_key();
        assert!(Grant::verify(&other, SCOPE, 100, &bytes).is_err());
        other[3] = pins[0];
        assert!(allocation(&other, SCOPE, &roster).is_err());
        other[3] = [0; 1952];
        other[3][0] = 1;
        assert!(allocation(&other, SCOPE, &roster).is_err());

        let mut frame: GrantV1 = norito::decode_canonical(&bytes)?;
        assert_eq!(norito::encode_canonical(&frame)?, bytes);
        for quorum in [[0, 1, 1], [2, 1, 0], [0, 2, 4], [0, 1, 3]] {
            frame.quorum = quorum;
            assert!(verify(&norito::encode_canonical(&frame)?).is_err());
        }
        let fields = certification(checked.root(), &frame.quorum, &frame.delegations);
        for (sig, i) in frame.approvals.iter_mut().zip(frame.quorum) {
            *sig = SignatureV1::sign(&issuers[i as usize], Domain::Grant, &fields)?;
        }
        assert_eq!(
            verify(&norito::encode_canonical(&frame)?)?.root(),
            checked.root()
        );
        frame.approvals[2].bytes[0] ^= 1;
        assert!(verify(&norito::encode_canonical(&frame)?).is_err());
        Ok(())
    }

    #[test]
    fn failed_issuance_for_reused_keys_and_invalid_balances() -> Result<()> {
        let issuers = keys()?;
        let owners = keys()?;
        let roster = proposals(&owners);
        let bad = |r| issue(&issuers, SCOPE, r, owners.each_ref()).is_err();
        assert!(issue(&issuers, [0; 32], roster, owners.each_ref()).is_err());
        let mut wrong = owners.each_ref();
        wrong.swap(0, 1);
        assert!(issue(&issuers, SCOPE, roster, wrong).is_err());
        for key in [[0; 1952], issuers[3].public_key(), roster[2].key] {
            let mut changed = roster;
            changed[0].key = key;
            assert!(allocation(&issuers.each_ref().map(Key::public_key), SCOPE, &changed).is_err());
        }
        for id in [[0; 16], roster[2].id] {
            let mut changed = roster;
            changed[3].id = id;
            assert!(bad(changed));
        }
        for key in [[0; 32], roster[3].keys[0], roster[2].keys[7]] {
            let mut changed = roster;
            changed[3].keys[7] = key;
            assert!(bad(changed));
        }
        let mut changed = roster;
        changed[0].allowance = u128::MAX;
        assert!(bad(changed));
        for entry in &mut changed {
            entry.allowance = 0;
        }
        assert!(bad(changed));
        Ok(())
    }

    #[test]
    fn issuer_quorum_cannot_reuse_consent_for_a_different_roster() -> Result<()> {
        let issuers = keys()?;
        let owners = keys()?;
        let pins = issuers.each_ref().map(Key::public_key);
        let original = issue(&issuers, SCOPE, proposals(&owners), owners.each_ref())?;
        let prior: GrantV1 = norito::decode_canonical(&original)?;
        for i in 0..4 {
            let mut roster = proposals(&owners);
            roster[3].keys[7][0] ^= 1;
            let bytes = issue(&issuers, SCOPE, roster, owners.each_ref())?;
            let mut frame: GrantV1 = norito::decode_canonical(&bytes)?;
            let checked = Grant::verify(&pins, SCOPE, 100, &bytes)?;
            frame.delegations[i].bytes = prior.delegations[i].bytes;
            let fields = certification(checked.root(), &frame.quorum, &frame.delegations);
            for (sig, j) in frame.approvals.iter_mut().zip(frame.quorum) {
                *sig = SignatureV1::sign(&issuers[j as usize], Domain::Grant, &fields)?;
            }
            let forged = norito::encode_canonical(&frame)?;
            assert!(Grant::verify(&pins, SCOPE, 100, &forged).is_err());
        }
        Ok(())
    }
}
