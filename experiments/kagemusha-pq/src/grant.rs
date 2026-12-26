//! Three-of-four software authorization for one four-wallet experiment.
//!
//! The verifier pins the authority roster, network/asset/epoch scope, circuit
//! and local allocation total. A grant makes no claim about ledger funding.

use anyhow::{Context, Result, ensure};
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};
use plonky2::field::types::{Field, Field64};
use sha2::{Digest as _, Sha384};

use crate::{
    F,
    auth::{self, Domain, Key},
    digest_bytes,
    money::limbs,
    relation::{Digest, LEAF, NODE, OWNER, Opening, hash},
    wire,
};

/// Bound the complete grant before decoding the registry or any signatures.
pub const MAX_GRANT: usize = 36 * 1024;
const MAX_REGISTRY: usize = 24 * 1024;
const SIGNATURE_BYTES: usize = 3309;
const LIMITS: [usize; 5] = [
    MAX_REGISTRY,
    3,
    SIGNATURE_BYTES,
    SIGNATURE_BYTES,
    SIGNATURE_BYTES,
];

/// Raw ML-DSA-65 public key.
pub type PublicKey = [u8; 1952];

/// An ordered set of independently supplied issuer verification keys.
pub struct AuthoritySet {
    keys: [PublicKey; 4],
    digest: [u8; 48],
}

impl AuthoritySet {
    /// Pin all four authority slots, including the one absent from a given quorum.
    pub fn new(keys: [PublicKey; 4]) -> Result<Self> {
        let mut hash = Sha384::new();
        hash.update(b"IROHA-KAGEMUSHA-PQ-AUTHORITIES-V1\0");
        hash.update([3, 4]);
        for (i, key) in keys.iter().enumerate() {
            ensure!(
                *key != [0; 1952] && !keys[..i].contains(key),
                "invalid authority roster"
            );
            hash.update(key);
        }
        Ok(Self {
            keys,
            digest: hash.finalize().into(),
        })
    }
}

/// One unsigned wallet proposal. Every wallet reviews the same ordered four
/// proposals before authorizing its own slot in that allocation.
#[derive(Clone, Copy)]
pub struct Enrollment {
    /// Raw device verification key.
    pub key: PublicKey,
    /// Canonically encoded commitment to the wallet owner's secret.
    pub owner: [u8; 32],
    /// Canonically encoded root of this wallet's one-time event keys.
    pub tree: [u8; 32],
    /// Exact initial load, or zero for a wallet starting without a load.
    pub allowance: u128,
}

/// A wallet's public commitments and maximum initial load.
#[derive(Clone, NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::EntryV1")]
pub struct Entry {
    /// Raw device verification key. The explicit array uses Norito's raw byte field.
    pub key: [u8; 1952],
    /// Canonical little-endian field elements of the private owner's commitment.
    pub owner: [u8; 32],
    /// The exact load amount, or zero for a wallet starting without a load.
    pub allowance: u128,
    /// Canonical root of this wallet's one-time event verification keys.
    pub tree: [u8; 32],
    /// Device ML-DSA-65 authorization of this tree for the exact allocation.
    pub delegation: [u8; 3309],
}

impl Entry {
    /// Authorize one fresh event tree for a slot in the complete allocation.
    /// The issuer must prevent tree reuse across grants and wallet resets.
    pub(crate) fn enroll(
        key: &Key,
        pins: &AuthoritySet,
        scope: [u8; 32],
        circuit: [u8; 32],
        slot: u32,
        roster: &[Enrollment; 4],
    ) -> Result<Self> {
        let proposal = roster.get(slot as usize).context("unknown wallet slot")?;
        ensure!(proposal.key == key.public_key(), "wrong enrollment signer");
        let checked = check_roster(pins, scope, circuit, roster)?;
        let signature = key.sign(
            Domain::Delegation,
            &delegation_fields(&checked.digest, &slot.to_le_bytes()),
        )?;
        Ok(Self {
            key: proposal.key,
            owner: proposal.owner,
            allowance: proposal.allowance,
            tree: proposal.tree,
            delegation: signature.as_slice().try_into()?,
        })
    }

    fn unsigned(&self) -> Enrollment {
        Enrollment {
            key: self.key,
            owner: self.owner,
            tree: self.tree,
            allowance: self.allowance,
        }
    }
}

// This grants no authority to sign an external payment, credit or redemption frame.
fn delegation_fields<'a>(digest: &'a [u8; 48], slot: &'a [u8; 4]) -> [&'a [u8]; 3] {
    [b"RECURSIVE-EVENT-INTENTS-ONLY-V1", digest, slot]
}

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::RegistryV1")]
struct RegistryV1 {
    authorities: [u8; 48],
    scope: [u8; 32],
    circuit: [u8; 32],
    entries: [Entry; 4],
}

/// Hash arbitrary bytes to four field elements. Each 96-bit chunk is a fresh
/// hash output, never a field encoding supplied by a peer.
pub(crate) fn id(bytes: &[u8]) -> Digest {
    let digest = Sha384::new()
        .chain_update(b"IROHA-KAGEMUSHA-PQ-ID-V1\0")
        .chain_update((bytes.len() as u64).to_be_bytes())
        .chain_update(bytes)
        .finalize();
    let mut elements = [F::ZERO; 4];
    for (element, chunk) in elements.iter_mut().zip(digest.as_chunks::<12>().0) {
        let mut wide = [0; 16];
        wide[..12].copy_from_slice(chunk);
        *element = F::from_noncanonical_u128(u128::from_le_bytes(wide));
    }
    Digest { elements }
}

pub(crate) fn decode_digest(bytes: &[u8; 32]) -> Result<Digest> {
    let mut elements = [F::ZERO; 4];
    for (element, chunk) in elements.iter_mut().zip(bytes.as_chunks::<8>().0) {
        let word = u64::from_le_bytes(*chunk);
        ensure!(word < F::ORDER, "noncanonical grant digest");
        *element = F::from_canonical_u64(word);
    }
    Ok(Digest { elements })
}

struct CheckedRoster {
    digest: [u8; 48],
    reserve: u128,
    commitments: [(Digest, Digest); 4],
}

// A fixed-width transcript. The ordered issuer digest covers all four pins,
// independent of the signing quorum. Count and slot are little-endian u32,
// allowance is little-endian u128. The unsigned roster excludes delegations
// so all devices can sign independently after reviewing the same proposal.
fn check_roster(
    pins: &AuthoritySet,
    scope: [u8; 32],
    circuit: [u8; 32],
    roster: &[Enrollment; 4],
) -> Result<CheckedRoster> {
    ensure!(scope != [0; 32], "empty grant scope");
    ensure!(decode_digest(&circuit)? != Digest::ZERO, "empty circuit");
    let mut hash = Sha384::new();
    hash.update(b"IROHA-KAGEMUSHA-PQ-ENROLLMENT-ROSTER-V1\0");
    hash.update(pins.digest);
    hash.update(scope);
    hash.update(circuit);
    hash.update((roster.len() as u32).to_le_bytes());
    let mut reserve = 0u128;
    let mut commitments = [(Digest::ZERO, Digest::ZERO); 4];
    for (i, entry) in roster.iter().enumerate() {
        ensure!(
            entry.key != [0; 1952] && !pins.keys.contains(&entry.key),
            "invalid or shared issuer and wallet key"
        );
        let owner = decode_digest(&entry.owner)?;
        let tree = decode_digest(&entry.tree)?;
        ensure!(owner != Digest::ZERO, "empty wallet owner");
        ensure!(tree != Digest::ZERO && tree != owner, "invalid event tree");
        commitments[i] = (owner, tree);
        ensure!(
            roster[..i].iter().all(|prior| {
                prior.key != entry.key
                    && prior.owner != entry.owner
                    && prior.tree != entry.tree
                    && prior.tree != entry.owner
                    && prior.owner != entry.tree
            }),
            "repeated wallet key, owner or event tree"
        );
        reserve = reserve
            .checked_add(entry.allowance)
            .context("grant amount overflow")?;
        hash.update((i as u32).to_le_bytes());
        hash.update(entry.key.as_slice());
        hash.update(entry.owner);
        hash.update(entry.allowance.to_le_bytes());
        hash.update(entry.tree);
    }
    ensure!(reserve > 0, "zero grant reserve");
    Ok(CheckedRoster {
        digest: hash.finalize().into(),
        reserve,
        commitments,
    })
}

impl RegistryV1 {
    fn check(&self, pins: &AuthoritySet) -> Result<(u128, [(Digest, Digest); 4])> {
        ensure!(self.authorities == pins.digest, "wrong grant authorities");
        let roster = self.entries.each_ref().map(Entry::unsigned);
        let checked = check_roster(pins, self.scope, self.circuit, &roster)?;
        for (i, entry) in self.entries.iter().enumerate() {
            auth::verify(
                &entry.key,
                Domain::Delegation,
                &delegation_fields(&checked.digest, &(i as u32).to_le_bytes()),
                &entry.delegation,
            )?;
        }
        Ok((checked.reserve, checked.commitments))
    }
}

/// Sign one registry with three distinct pinned software keys. Each signature
/// covers the same canonical registry and the exact ordered quorum.
pub fn issue(
    pins: &AuthoritySet,
    scope: [u8; 32],
    circuit: [u8; 32],
    entries: &[Entry; 4],
    mut signers: [(usize, &Key); 3],
) -> Result<Vec<u8>> {
    let registry = RegistryV1 {
        authorities: pins.digest,
        scope,
        circuit,
        entries: entries.clone(),
    };
    registry.check(pins)?;
    signers.sort_unstable_by_key(|&(index, _)| index);
    ensure!(
        signers[0].0 < signers[1].0 && signers[1].0 < signers[2].0,
        "repeated grant signer"
    );
    for (index, key) in signers {
        ensure!(
            pins.keys.get(index) == Some(&key.public_key()),
            "wrong grant signer"
        );
    }
    let body = norito::encode_canonical(&registry)?;
    ensure!(body.len() <= MAX_REGISTRY, "oversized grant registry");
    let quorum = signers.map(|(index, _)| index as u8);
    let [a, b, c] = signers.map(|(_, key)| key.sign(Domain::Grant, &[&body, &quorum]));
    let bytes = wire::pack(Domain::Grant, &[&body, &quorum, &a?, &b?, &c?])?;
    ensure!(bytes.len() <= MAX_GRANT, "oversized grant");
    Ok(bytes)
}

fn node(left: Digest, right: Digest) -> Digest {
    hash(NODE, &[&left.elements, &right.elements])
}

/// Verified allocation and the depth-two Merkle tree used by the wallet relation.
pub struct Grant {
    registry: RegistryV1,
    reserve: u128,
    scope: Digest,
    leaves: [Digest; 4],
    parents: [Digest; 2],
    root: Digest,
}

impl Grant {
    /// Verify the pinned authority quorum and local allocation before deriving the witness tree.
    pub fn verify(
        pins: &AuthoritySet,
        scope: [u8; 32],
        circuit: [u8; 32],
        expected_reserve: u128,
        bytes: &[u8],
    ) -> Result<Self> {
        ensure!(bytes.len() <= MAX_GRANT, "oversized grant");
        let fields = wire::unpack(Domain::Grant, bytes, &LIMITS)?;
        let body = &fields[0];
        let quorum = &fields[1];
        ensure!(
            quorum.len() == 3 && quorum[0] < quorum[1] && quorum[1] < quorum[2] && quorum[2] < 4,
            "invalid grant quorum"
        );
        // This schema contains only fixed-width fields and fixed-size arrays.
        let registry: RegistryV1 = norito::decode_canonical(body)?;
        ensure!(
            registry.scope == scope && registry.circuit == circuit,
            "wrong grant context"
        );
        for (&index, signature) in quorum.iter().zip(&fields[2..]) {
            auth::verify(
                &pins.keys[usize::from(index)],
                Domain::Grant,
                &[body, quorum],
                signature,
            )?;
        }
        let (reserve, commitments) = registry.check(pins)?;
        ensure!(reserve == expected_reserve, "wrong grant reserve");
        // All four authorities, network/asset/epoch, circuit and wallet entries
        // determine the proof scope. Equivalent quorums yield one allocation root.
        let scope = id(body);
        let leaves = std::array::from_fn(|i| {
            let entry = &registry.entries[i];
            let (owner, tree) = commitments[i];
            hash(
                LEAF,
                &[
                    &scope.elements,
                    &[F::from_canonical_u32(i as u32)],
                    &owner.elements,
                    &id(&entry.key).elements,
                    &limbs(entry.allowance),
                    &tree.elements,
                ],
            )
        });
        let parents = [node(leaves[0], leaves[1]), node(leaves[2], leaves[3])];
        Ok(Self {
            registry,
            reserve,
            scope,
            leaves,
            parents,
            root: node(parents[0], parents[1]),
        })
    }

    pub(crate) fn root(&self) -> Digest {
        self.root
    }

    /// Return the authenticated entry at one two-bit slot.
    pub fn entry(&self, slot: u32) -> Result<&Entry> {
        self.registry
            .entries
            .get(slot as usize)
            .context("unknown wallet slot")
    }

    pub(crate) fn opening(&self, slot: u32, secret: Digest) -> Result<Opening> {
        let entry = self.entry(slot)?;
        ensure!(
            entry.owner == digest_bytes(hash(OWNER, &[&secret.elements])),
            "wrong wallet owner"
        );
        let i = slot as usize;
        Ok(Opening {
            slot,
            secret,
            key_id: id(&entry.key),
            scope: self.scope,
            allowance: entry.allowance,
            tree: decode_digest(&entry.tree)?,
            path: [self.leaves[i ^ 1], self.parents[(i >> 1) ^ 1]],
        })
    }

    /// Sum of the four authorized local test allocations.
    pub fn reserve(&self) -> u128 {
        self.reserve
    }

    /// Circuit digest selected by the verifier.
    pub fn circuit(&self) -> [u8; 32] {
        self.registry.circuit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: [u8; 32] = [1; 32];
    const CIRCUIT: [u8; 32] = [2; 32];
    const TOTAL: u128 = (1 << 112) + 9;

    fn keys() -> Result<[Key; 4]> {
        Ok([
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
            Key::generate()?,
        ])
    }

    fn proposals(devices: &[Key; 4]) -> [Enrollment; 4] {
        std::array::from_fn(|i| Enrollment {
            key: devices[i].public_key(),
            owner: digest_bytes(hash(OWNER, &[&id(&[i as u8]).elements])),
            tree: digest_bytes(id(&[0xee, i as u8])),
            allowance: [1u128 << 112, 4, 5, 0][i],
        })
    }

    fn authorize(
        devices: &[Key; 4],
        pins: &AuthoritySet,
        roster: &[Enrollment; 4],
    ) -> Result<[Entry; 4]> {
        let [a, b, c, d] = [0, 1, 2, 3]
            .map(|i| Entry::enroll(&devices[i], pins, SCOPE, CIRCUIT, i as u32, roster));
        Ok([a?, b?, c?, d?])
    }

    fn wallets(pins: &AuthoritySet) -> Result<[Entry; 4]> {
        let devices = keys()?;
        authorize(&devices, pins, &proposals(&devices))
    }

    // A genuine issuer quorum cannot substitute for wallet consent.
    fn sign_unchecked(
        pins: &AuthoritySet,
        entries: [Entry; 4],
        authorities: &[Key; 4],
    ) -> Result<Vec<u8>> {
        let body = norito::encode_canonical(&RegistryV1 {
            authorities: pins.digest,
            scope: SCOPE,
            circuit: CIRCUIT,
            entries,
        })?;
        let quorum = [0u8, 1, 2];
        let [a, b, c] =
            quorum.map(|i| authorities[i as usize].sign(Domain::Grant, &[&body, &quorum]));
        wire::pack(Domain::Grant, &[&body, &quorum, &a?, &b?, &c?])
    }

    #[test]
    fn digest_encoding_is_canonical() -> Result<()> {
        // Independent SHA-384 and integer reduction, four little-endian 96-bit chunks.
        let value = id(b"grant test");
        assert_eq!(
            value.elements,
            [
                0xcef3_e6af_9ed1_9887,
                0x27aa_050d_7903_656d,
                0x2c21_e71c_3a02_1226,
                0x4643_738a_95d5_85ac,
            ]
            .map(F::from_canonical_u64)
        );
        assert_eq!(decode_digest(&digest_bytes(value))?, value);
        for i in 0..4 {
            let mut encoded = digest_bytes(value);
            encoded[i * 8..i * 8 + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            assert!(decode_digest(&encoded).is_err());
        }
        Ok(())
    }

    #[test]
    fn every_opening_reconstructs_the_same_circuit_root() -> Result<()> {
        let authorities = keys()?;
        let pins = AuthoritySet::new(authorities.each_ref().map(Key::public_key))?;
        let entries = wallets(&pins)?;
        let signers = [3, 0, 2].map(|i| (i, &authorities[i]));
        let bytes = issue(&pins, SCOPE, CIRCUIT, &entries, signers)?;
        let grant = Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL, &bytes)?;
        assert_eq!(grant.reserve(), TOTAL);
        assert_eq!(grant.circuit(), CIRCUIT);
        for slot in 0..4 {
            let secret = id(&[slot as u8]);
            let opening = grant.opening(slot, secret)?;
            let entry = grant.entry(slot)?;
            assert_eq!(entry.key, entries[slot as usize].key);
            assert_eq!(opening.key_id, id(&entry.key));
            assert_eq!(opening.allowance, entry.allowance);
            assert_eq!(digest_bytes(opening.tree), entry.tree);
            let mut current = hash(
                LEAF,
                &[
                    &opening.scope.elements,
                    &[F::from_canonical_u32(opening.slot)],
                    &hash(OWNER, &[&opening.secret.elements]).elements,
                    &opening.key_id.elements,
                    &limbs(opening.allowance),
                    &opening.tree.elements,
                ],
            );
            for (depth, sibling) in opening.path.into_iter().enumerate() {
                current = if slot & (1 << depth) == 0 {
                    node(current, sibling)
                } else {
                    node(sibling, current)
                };
            }
            assert_eq!(current, grant.root());
            assert!(grant.opening(slot, id(&[(slot ^ 1) as u8])).is_err());
        }
        assert!(grant.entry(4).is_err());
        assert!(grant.opening(u32::MAX, Digest::ZERO).is_err());
        assert!(Grant::verify(&pins, [4; 32], CIRCUIT, TOTAL, &bytes).is_err());
        assert!(Grant::verify(&pins, SCOPE, [5; 32], TOTAL, &bytes).is_err());
        assert!(Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL - 1, &bytes).is_err());
        Ok(())
    }

    #[test]
    fn device_delegation_binds_all_event_authority_fields() -> Result<()> {
        let authorities = keys()?;
        let pins = AuthoritySet::new(authorities.each_ref().map(Key::public_key))?;
        let signers = [0, 1, 2].map(|i| (i, &authorities[i]));
        let devices = keys()?;
        let roster = proposals(&devices);
        let mut entries = authorize(&devices, &pins, &roster)?;
        let entry = &entries[1];
        let mut transcript = Vec::from(&b"IROHA-KAGEMUSHA-PQ-ENROLLMENT-ROSTER-V1\0"[..]);
        transcript.extend(pins.digest);
        transcript.extend(SCOPE);
        transcript.extend(CIRCUIT);
        transcript.extend(4u32.to_le_bytes());
        for (i, wallet) in entries.iter().enumerate() {
            transcript.extend((i as u32).to_le_bytes());
            transcript.extend_from_slice(&wallet.key);
            transcript.extend(wallet.owner);
            transcript.extend(wallet.allowance.to_le_bytes());
            transcript.extend(wallet.tree);
        }
        let digest = Sha384::digest(&transcript);
        let fields: &[&[u8]] = &[
            b"RECURSIVE-EVENT-INTENTS-ONLY-V1",
            &digest,
            &1u32.to_le_bytes(),
        ];
        auth::verify(&entry.key, Domain::Delegation, fields, &entry.delegation)?;
        assert!(auth::verify(&entry.key, Domain::Payment, fields, &entry.delegation).is_err());
        assert!(
            auth::verify(
                &entry.key,
                Domain::Delegation,
                &[fields[0], &digest, &0u32.to_le_bytes()],
                &entry.delegation,
            )
            .is_err()
        );
        assert!(Entry::enroll(&devices[0], &pins, SCOPE, CIRCUIT, 1, &roster).is_err());
        assert!(issue(&pins, [3; 32], CIRCUIT, &entries, signers).is_err());
        assert!(issue(&pins, SCOPE, [4; 32], &entries, signers).is_err());
        let invalid = |input: &[Entry; 4]| issue(&pins, SCOPE, CIRCUIT, input, signers).is_err();
        entries.swap(0, 1);
        assert!(invalid(&entries));
        entries.swap(0, 1);
        let original = entries[0].clone();
        entries[0].key = Key::generate()?.public_key();
        assert!(invalid(&entries));
        entries[0] = original.clone();
        entries[0].owner[0] ^= 1;
        assert!(invalid(&entries));
        entries[0] = original.clone();
        entries[0].tree[0] ^= 1;
        assert!(invalid(&entries));
        entries[0] = original.clone();
        entries[0].allowance -= 1;
        assert!(invalid(&entries));
        entries[0] = original;
        entries[0].delegation[0] ^= 1;
        assert!(invalid(&entries));

        let bytes = sign_unchecked(&pins, entries, &authorities)?;
        assert!(Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL, &bytes).is_err());
        Ok(())
    }

    #[test]
    fn changing_another_owner_requires_every_wallet_to_reauthorize() -> Result<()> {
        let authorities = keys()?;
        let pins = AuthoritySet::new(authorities.each_ref().map(Key::public_key))?;
        let signers = [0, 1, 2].map(|i| (i, &authorities[i]));
        let devices = keys()?;
        let mut roster = proposals(&devices);
        let original = authorize(&devices, &pins, &roster)?;
        roster[3].owner = digest_bytes(id(b"replacement owner"));
        let updated = authorize(&devices, &pins, &roster)?;
        let valid = issue(&pins, SCOPE, CIRCUIT, &updated, signers)?;
        Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL, &valid)?;
        // Each of the other three slots still has the same key, owner,
        // allowance and tree. Replacing just one signature must fail.
        for i in 0..3 {
            let mut mixed = updated.clone();
            mixed[i].delegation = original[i].delegation;
            assert!(issue(&pins, SCOPE, CIRCUIT, &mixed, signers).is_err());
            let bytes = sign_unchecked(&pins, mixed, &authorities)?;
            assert!(Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL, &bytes).is_err());
        }
        Ok(())
    }

    #[test]
    fn event_trees_are_nonzero_canonical_and_exclusive() -> Result<()> {
        let authorities = keys()?;
        let pins = AuthoritySet::new(authorities.each_ref().map(Key::public_key))?;
        let devices = keys()?;
        let mut roster = proposals(&devices);
        let mut entries = authorize(&devices, &pins, &roster)?;
        let enroll = |slot, roster: &[Enrollment; 4]| {
            Entry::enroll(&devices[0], &pins, SCOPE, CIRCUIT, slot, roster)
        };
        assert!(enroll(4, &roster).is_err());
        let signers = [0, 1, 2].map(|i| (i, &authorities[i]));
        for invalid in [
            [0; 32],
            [255; 32],
            roster[0].owner,
            roster[1].tree,
            roster[1].owner,
        ] {
            roster[0].tree = invalid;
            assert!(enroll(0, &roster).is_err());
            // Another wallet should also refuse to authorize this roster.
            assert!(Entry::enroll(&devices[2], &pins, SCOPE, CIRCUIT, 2, &roster).is_err());
            entries[0].tree = invalid;
            assert!(issue(&pins, SCOPE, CIRCUIT, &entries, signers).is_err());
        }
        Ok(())
    }

    #[test]
    fn signatures_cannot_cross_quorums_or_authority_rosters() -> Result<()> {
        let authorities = keys()?;
        let mut roster = authorities.each_ref().map(Key::public_key);
        let pins = AuthoritySet::new(roster)?;
        let devices = keys()?;
        let wallets = proposals(&devices);
        let entries = authorize(&devices, &pins, &wallets)?;
        let first = [0, 1, 2].map(|i| (i, &authorities[i]));
        let second = [0, 1, 3].map(|i| (i, &authorities[i]));
        let a = issue(&pins, SCOPE, CIRCUIT, &entries, first)?;
        let b = issue(&pins, SCOPE, CIRCUIT, &entries, second)?;
        let verify = |bytes: &[u8]| Grant::verify(&pins, SCOPE, CIRCUIT, TOTAL, bytes);
        let root = verify(&a)?.root();
        assert_eq!(root, verify(&b)?.root());
        let mut fields = wire::unpack(Domain::Grant, &a, &LIMITS)?;
        let other = wire::unpack(Domain::Grant, &b, &LIMITS)?;
        let reframe = |fields: &[Vec<u8>]| {
            wire::pack(
                Domain::Grant,
                &fields.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            )
        };
        // The first signer is identical but signed a different list of signers.
        let original = std::mem::replace(&mut fields[2], other[2].clone());
        assert!(verify(&reframe(&fields)?).is_err());
        fields[2] = original;
        for i in 2..5 {
            fields[i][0] ^= 1;
            assert!(verify(&reframe(&fields)?).is_err());
            fields[i][0] ^= 1;
        }
        for wrong in [[0, 0, 2], [1, 0, 2], [0, 1, 4]] {
            fields[1] = wrong.to_vec();
            assert!(verify(&reframe(&fields)?).is_err());
        }
        // Only the non-signing fourth authority changes.
        roster[3] = Key::generate()?.public_key();
        let replacements = AuthoritySet::new(roster)?;
        assert!(Grant::verify(&replacements, SCOPE, CIRCUIT, TOTAL, &a).is_err());
        assert!(issue(&replacements, SCOPE, CIRCUIT, &entries, first).is_err());
        let stale = sign_unchecked(&replacements, entries, &authorities)?;
        assert!(Grant::verify(&replacements, SCOPE, CIRCUIT, TOTAL, &stale).is_err());
        let fresh = authorize(&devices, &replacements, &wallets)?;
        let updated = issue(&replacements, SCOPE, CIRCUIT, &fresh, first)?;
        let replacement = Grant::verify(&replacements, SCOPE, CIRCUIT, TOTAL, &updated)?;
        assert_ne!(root, replacement.root());
        assert!(verify(&updated).is_err());
        // Even a correctly framed registry using the new authority digest
        // must carry signatures issued over that registry.
        fields[0] = wire::unpack(Domain::Grant, &updated, &LIMITS)?.remove(0);
        fields[1] = vec![0, 1, 2];
        assert!(Grant::verify(&replacements, SCOPE, CIRCUIT, TOTAL, &reframe(&fields)?).is_err());
        assert!(verify(&a[..a.len() - 1]).is_err());
        assert!(verify(&vec![0; MAX_GRANT + 1]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_duplicate_identities_malformed_fields_and_bad_totals() -> Result<()> {
        let authorities = keys()?;
        let mut roster = authorities.each_ref().map(Key::public_key);
        let pins = AuthoritySet::new(roster)?;
        roster[3] = roster[1];
        assert!(AuthoritySet::new(roster).is_err());
        roster[3] = [0; 1952];
        assert!(AuthoritySet::new(roster).is_err());
        let entries = wallets(&pins)?;
        let signers = [0, 1, 2].map(|i| (i, &authorities[i]));
        for invalid in [signers[0], (2, &authorities[0]), (4, &authorities[2])] {
            assert!(
                issue(
                    &pins,
                    SCOPE,
                    CIRCUIT,
                    &entries,
                    [signers[0], signers[1], invalid]
                )
                .is_err()
            );
        }
        assert!(issue(&pins, SCOPE, [255; 32], &entries, signers).is_err());
        let bad = |input: &[Entry; 4]| issue(&pins, SCOPE, CIRCUIT, input, signers).is_err();
        let mut changed = entries.clone();
        changed[0].key = entries[1].key;
        assert!(bad(&changed));
        changed[0].key = authorities[0].public_key();
        assert!(bad(&changed));
        changed[0] = entries[0].clone();
        changed[0].owner = entries[1].owner;
        assert!(bad(&changed));
        changed[0].owner = [255; 32];
        assert!(bad(&changed));
        changed[0] = entries[0].clone();
        changed[0].allowance = u128::MAX;
        assert!(bad(&changed));
        for entry in &mut changed {
            entry.allowance = 0;
        }
        assert!(bad(&changed));
        Ok(())
    }
}
