//! Native40 input to the private public-polynomial publisher.
//!
//! Consume both complete key polynomials and one independently pinned opening
//! snapshot. The key must already be in coefficient order. The source never
//! samples entropy, changes bases, or derives absent limbs. The pin provides
//! consistency only. A governed key ceremony and live proof correspondence
//! remain separate requirements.

use zeroize::Zeroizing;

use super::super::{
    RnsPolynomial, bytes_mod_u64,
    collective::negacyclic_multiply_signed_rhs_two_limb_v1,
    hash_rns_polynomial, mod_add, mod_mul,
    rns_native_profile::ZK_AMS_MKHE_RNS_NATIVE_NEGACYCLIC_ROOTS_V1,
    rns_native_rlwe_source_statement::{
        SourceComponentV1, absolute_main_slot_v1, validate_canonical_plaintext_chunk_v1,
        validate_signed_chunk_v1, validate_source_snapshot_identity_v1,
    },
    rns_native_source::{
        ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1, ZkAmsMkheRnsNativeSecretChunkV1,
        ZkAmsMkheRnsNativeSourceArenaV1 as Arena, ZkAmsMkheRnsNativeSourceLayoutV1,
        ZkAmsMkheRnsNativeSourceReceiptV1,
    },
    signed_mod, t256_centered_residue_with_modulus_residue,
};
use super::{
    BgvProfile, CANONICAL_COEFFICIENTS_V1, CHUNKS_PER_OBJECT_V1, COEFFICIENTS_PER_CHUNK_V1,
    Keccak256, OBJECTS_V1, RnsNativeGovernedSourceProfileV1,
    RnsNativePublicPolynomialChunkRequestV1, RnsNativePublicPolynomialCoefficientSourceV1,
    RnsNativePublicPolynomialPositionV1, RnsNativePublicPolynomialPublishedSetV1,
    RnsNativePublicPolynomialPublisherErrorV1 as Error, RnsNativePublicPolynomialRoleV1 as Role,
    RnsNativePublicPolynomialSourceTerminalV1, SOURCE_CHUNK_CALLS_V1,
    ZK_AMS_MKHE_RELEASE_RING_DEGREE_V1 as DEGREE, ZkAmsMkheDirectObjectCasPublicationV1,
    publish_rns_native_public_polynomials_v1,
};
use crate::vega::VEGA_T256_SCALAR_MODULUS_BE_V1;

const OWNER_DOMAIN: &[u8] = b"iroha.zk-ams.v1.mkhe.rns-native.publication.owner";
const SOURCE_DOMAIN: &[u8] = b"iroha.zk-ams.v1.mkhe.rns-native.publication.openings";

/// Move-only coefficient key and its expected publication context. The
/// external commitment covers both polynomials, their roles, the full profile,
/// the epoch and roster, and the exact authenticated two-arena receipt.
pub(in crate::vega::zk_ams::mkhe) struct RnsNativePublicationKeyV1 {
    profile: RnsNativeGovernedSourceProfileV1,
    epoch: u64,
    roster_digest: [u8; 32],
    a: RnsPolynomial,
    b: RnsPolynomial,
    receipt: ZkAmsMkheRnsNativeSourceReceiptV1,
    owner_digest: [u8; 32],
}

impl RnsNativePublicationKeyV1 {
    pub(in crate::vega::zk_ams::mkhe) fn new_v1(
        profile: &BgvProfile,
        epoch: u64,
        roster_digest: [u8; 32],
        a: RnsPolynomial,
        b: RnsPolynomial,
        receipt: ZkAmsMkheRnsNativeSourceReceiptV1,
        expected_owner_digest: [u8; 32],
    ) -> Result<Self, Error> {
        let seal = RnsNativeGovernedSourceProfileV1::from_profile_v1(profile)?;
        if epoch == 0
            || roster_digest == [0; 32]
            || expected_owner_digest == [0; 32]
            || a.is_zero()
            || b.is_zero()
            || a == b
        {
            return Err(Error::InvalidSource);
        }
        let mut hash = Keccak256::new();
        hash.update(OWNER_DOMAIN);
        hash.update(&seal.digest);
        hash.update(&epoch.to_be_bytes());
        hash.update(&roster_digest);
        hash.update(&receipt.receipt_digest);
        // The canonical hasher checks the exact degree, limb count and every
        // modulus bound before absorbing residues in limb-major order.
        hash_rns_polynomial(&mut hash, &a, profile).map_err(|_| Error::InvalidSource)?;
        hash_rns_polynomial(&mut hash, &b, profile).map_err(|_| Error::InvalidSource)?;
        let owner_digest = hash.finalize();
        if owner_digest != expected_owner_digest {
            return Err(Error::InvalidSource);
        }
        Ok(Self {
            profile: seal,
            epoch,
            roster_digest,
            a,
            b,
            receipt,
            owner_digest,
        })
    }

    pub(in crate::vega::zk_ams::mkhe) const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(in crate::vega::zk_ams::mkhe) const fn roster_digest(&self) -> [u8; 32] {
        self.roster_digest
    }

    pub(in crate::vega::zk_ams::mkhe) const fn receipt(&self) -> ZkAmsMkheRnsNativeSourceReceiptV1 {
        self.receipt
    }

    fn limb(&self, role: Role, limb: usize) -> &[u64] {
        let key = match role {
            Role::PublicA | Role::CiphertextC1 => &self.a,
            Role::PublicB | Role::CiphertextC0 => &self.b,
        };
        &key.coefficients[limb * DEGREE..(limb + 1) * DEGREE]
    }
}

/// Scratch belongs to one sequential traversal. Only the current record's
/// opening and two arithmetic limbs are live. Secret buffers are wiped on
/// error and on normal completion.
struct NativeCoefficients<'a, S> {
    snapshot: &'a mut S,
    layout: ZkAmsMkheRnsNativeSourceLayoutV1,
    key: RnsNativePublicationKeyV1,
    identity: [u8; 32],
    next: usize,
    poisoned: bool,
    message: Zeroizing<Vec<[u8; 32]>>,
    ephemeral: Zeroizing<Vec<i64>>,
    error: Zeroizing<Vec<i64>>,
    product: Zeroizing<Vec<u64>>,
    scratch: Zeroizing<Vec<u64>>,
}

impl<'a, S: ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1> NativeCoefficients<'a, S> {
    fn begin(key: RnsNativePublicationKeyV1, snapshot: &'a mut S) -> Result<Self, Error> {
        let layout = snapshot.layout();
        layout.validate().map_err(|_| Error::InvalidSource)?;
        key.receipt
            .validate(layout)
            .map_err(|_| Error::InvalidSource)?;
        validate_source_snapshot_identity_v1(snapshot, layout, &key.receipt)
            .map_err(|_| Error::InvalidSource)?;
        let mut hash = Keccak256::new();
        hash.update(SOURCE_DOMAIN);
        hash.update(&key.owner_digest);
        hash.update(&layout.source_binding_digest());
        let identity = hash.finalize();
        if identity == [0; 32] || identity == key.owner_digest {
            return Err(Error::InvalidSource);
        }
        Ok(Self {
            snapshot,
            layout,
            key,
            identity,
            next: 0,
            poisoned: false,
            message: Zeroizing::new(vec![[0; 32]; DEGREE]),
            ephemeral: Zeroizing::new(vec![0; DEGREE]),
            error: Zeroizing::new(vec![0; DEGREE]),
            product: Zeroizing::new(vec![0; DEGREE]),
            scratch: Zeroizing::new(vec![0; DEGREE]),
        })
    }

    fn check_snapshot(&self) -> Result<(), Error> {
        if self.snapshot.layout() != self.layout
            || self.snapshot.snapshot_digest(Arena::Main) != self.key.receipt.main_snapshot_digest
            || self.snapshot.snapshot_digest(Arena::Nonce) != self.key.receipt.nonce_snapshot_digest
        {
            return Err(Error::InvalidSource);
        }
        Ok(())
    }

    fn read_component(&mut self, record: usize, component: SourceComponentV1) -> Result<(), Error> {
        let mut nonzero = false;
        let mut offset = 0;
        for block in 0..component.block_count() {
            let slot = absolute_main_slot_v1(record, component, block)
                .map_err(|_| Error::InvalidPosition)?;
            let chunk = self
                .snapshot
                .read_slot(Arena::Main, slot)
                .map_err(|_| Error::InvalidSource)?;
            self.check_snapshot()?;
            if chunk.arena() != Arena::Main {
                return Err(Error::InvalidSource);
            }
            let bytes = chunk.as_slice();
            if component == SourceComponentV1::CanonicalPlaintext {
                validate_canonical_plaintext_chunk_v1(bytes)
                    .map_err(|_| Error::InvalidCoefficient)?;
                let values = bytes.as_chunks::<32>().0;
                self.message[offset..offset + values.len()].copy_from_slice(values);
                offset += values.len();
            } else {
                validate_signed_chunk_v1(bytes, component, &mut nonzero)
                    .map_err(|_| Error::InvalidCoefficient)?;
                let destination = if component == SourceComponentV1::Ephemeral {
                    &mut self.ephemeral
                } else {
                    &mut self.error
                };
                for value in bytes.as_chunks::<8>().0 {
                    destination[offset] = i64::from_be_bytes(*value);
                    offset += 1;
                }
            }
        }
        if offset != DEGREE || (component == SourceComponentV1::Ephemeral && !nonzero) {
            return Err(Error::InvalidCoefficient);
        }
        Ok(())
    }

    fn encrypt_limb(&mut self, position: RnsNativePublicPolynomialPositionV1) -> Result<(), Error> {
        let record = usize::from(position.record.ok_or(Error::InvalidPosition)?);
        let limb = usize::from(position.limb);
        let c0 = position.role == Role::CiphertextC0;
        if limb == 0 {
            if c0 {
                let nonce = self
                    .snapshot
                    .read_slot(Arena::Nonce, record as u64)
                    .map_err(|_| Error::InvalidSource)?;
                self.check_snapshot()?;
                if nonce.arena() != Arena::Nonce
                    || nonce.as_slice().len() != Arena::Nonce.plaintext_bytes() as usize
                {
                    return Err(Error::InvalidSource);
                }
                self.read_component(record, SourceComponentV1::CanonicalPlaintext)?;
            }
            self.read_component(record, SourceComponentV1::Ephemeral)?;
            self.read_component(
                record,
                if c0 {
                    SourceComponentV1::ErrorZero
                } else {
                    SourceComponentV1::ErrorOne
                },
            )?;
            validate_source_snapshot_identity_v1(self.snapshot, self.layout, &self.key.receipt)
                .map_err(|_| Error::InvalidSource)?;
        }
        let modulus = position.modulus;
        self.product
            .copy_from_slice(self.key.limb(position.role, limb));
        negacyclic_multiply_signed_rhs_two_limb_v1(
            &mut self.product,
            &mut self.scratch,
            &self.ephemeral,
            modulus,
            ZK_AMS_MKHE_RNS_NATIVE_NEGACYCLIC_ROOTS_V1[limb],
        )
        .map_err(|_| Error::InvalidCoefficient)?;
        let t = bytes_mod_u64(&VEGA_T256_SCALAR_MODULUS_BE_V1, modulus);
        for (index, value) in self.product.iter_mut().enumerate() {
            let error = mod_mul(signed_mod(self.error[index], modulus), t, modulus);
            *value = mod_add(*value, error, modulus);
            if c0 {
                let message =
                    t256_centered_residue_with_modulus_residue(&self.message[index], modulus, t);
                *value = mod_add(*value, message, modulus);
            }
        }
        Ok(())
    }
}

impl<S: ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1> RnsNativePublicPolynomialCoefficientSourceV1
    for NativeCoefficients<'_, S>
{
    fn governed_profile_v1(&mut self) -> Result<RnsNativeGovernedSourceProfileV1, Error> {
        Ok(self.key.profile)
    }

    fn source_identity_v1(&mut self) -> Result<[u8; 32], Error> {
        if self.poisoned || self.check_snapshot().is_err() {
            self.poisoned = true;
            return Err(Error::InvalidSource);
        }
        Ok(self.identity)
    }

    fn fill_next_chunk_v1(
        &mut self,
        request: RnsNativePublicPolynomialChunkRequestV1,
        destination: &mut [u64; COEFFICIENTS_PER_CHUNK_V1],
    ) -> Result<(), Error> {
        self.source_identity_v1()?;
        self.poisoned = true;
        let position =
            RnsNativePublicPolynomialPositionV1::from_ordinal_v1(self.next / CHUNKS_PER_OBJECT_V1)?;
        let chunk = self.next % CHUNKS_PER_OBJECT_V1;
        if RnsNativePublicPolynomialChunkRequestV1::new_v1(position, chunk)? != request {
            return Err(Error::InvalidOrder);
        }
        let coefficients = match position.role {
            Role::PublicA | Role::PublicB => {
                self.key.limb(position.role, usize::from(position.limb))
            }
            Role::CiphertextC0 | Role::CiphertextC1 => {
                if chunk == 0 {
                    self.encrypt_limb(position)?;
                }
                &self.product
            }
        };
        let start = chunk * COEFFICIENTS_PER_CHUNK_V1;
        destination.copy_from_slice(&coefficients[start..start + COEFFICIENTS_PER_CHUNK_V1]);
        self.next += 1;
        self.poisoned = false;
        Ok(())
    }

    fn finish_source_v1(self) -> Result<RnsNativePublicPolynomialSourceTerminalV1, Error> {
        if self.poisoned || self.next != SOURCE_CHUNK_CALLS_V1 {
            return Err(Error::Incomplete);
        }
        validate_source_snapshot_identity_v1(self.snapshot, self.layout, &self.key.receipt)
            .map_err(|_| Error::InvalidSource)?;
        RnsNativePublicPolynomialSourceTerminalV1::new_v1(
            self.identity,
            OBJECTS_V1 as u16,
            CANONICAL_COEFFICIENTS_V1,
            self.key.owner_digest,
        )
    }
}

/// Publish all roles into a single CAS. The caller keeps the same snapshot
/// for pre-transcript facts and retains any opening and resource owners.
pub(in crate::vega::zk_ams::mkhe) fn publish_rns_native_openings_v1<S, P>(
    key: RnsNativePublicationKeyV1,
    snapshot: &mut S,
    publisher: P,
) -> Result<RnsNativePublicPolynomialPublishedSetV1<P>, Error>
where
    S: ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1,
    P: ZkAmsMkheDirectObjectCasPublicationV1,
{
    publish_rns_native_public_polynomials_v1(NativeCoefficients::begin(key, snapshot)?, publisher)
}

#[cfg(test)]
#[path = "rns_native_public_polynomial_source_tests.rs"]
mod tests;
