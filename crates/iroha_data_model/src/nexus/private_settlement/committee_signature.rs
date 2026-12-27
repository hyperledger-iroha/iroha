//! Committee signatures in the signing committee's own consensus suite.
//!
//! A settlement committee is the four-validator committee of one lane, and a lane committee
//! uses one suite: BLS-normal or ML-DSA-65 (`specs/private_settlement.md`, "Committee
//! signature suites"). Every vote, availability share and response attestation a member signs is a
//! [`PrivateSettlementMemberSignatureV1`] in that suite; every three-of-four certificate is a
//! [`PrivateSettlementQuorumSignatureV1`]:
//!
//! - **BLS-normal:** one 96-byte same-message aggregate, verified against the roster's proofs
//!   of possession.
//! - **ML-DSA-65:** the three signers' deterministic ML-DSA-65 signatures (FIPS 204, context
//!   `"iroha/private-settlement"`) in ascending committee order. Individual signatures need
//!   no proof of possession, so an ML-DSA-65 roster carries none.
//!
//! A certificate's suite must equal its roster's suite. The two legs of one settlement may
//! use different suites.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature, mldsa_settlement};
use iroha_model_base::peer::PeerId;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use thiserror::Error;

use super::{
    PRIVATE_SETTLEMENT_BLS_BYTES_V1, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1,
    PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
};

/// ML-DSA-65 signature width carried by an ML-DSA-65 committee member.
pub const PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1: usize = mldsa_settlement::SIGNATURE_LEN;

/// Redacted refusal of a committee signature, safe for logs and public responses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("private-settlement committee signature is invalid")]
pub struct PrivateSettlementSignatureErrorV1;

/// Consensus signature suite of one four-validator settlement committee.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PrivateSettlementCommitteeSuiteV1 {
    /// BLS-normal members; certificates are same-message aggregates.
    BlsNormal,
    /// ML-DSA-65 members; certificates carry three individual signatures.
    MlDsa65,
}

impl PrivateSettlementCommitteeSuiteV1 {
    /// The suite a member key signs in, if it is a committee suite.
    #[must_use]
    pub fn of_key(key: &PublicKey) -> Option<Self> {
        match key.try_algorithm().ok()? {
            Algorithm::BlsNormal => Some(Self::BlsNormal),
            Algorithm::MlDsa => Some(Self::MlDsa65),
            _ => None,
        }
    }

    /// The single suite shared by every validator.
    ///
    /// # Errors
    ///
    /// Refuses an empty roster, a member key outside the committee suites, or a roster
    /// mixing suites.
    pub fn of_validators(validators: &[PeerId]) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        let (first, rest) = validators
            .split_first()
            .ok_or(PrivateSettlementSignatureErrorV1)?;
        let suite = Self::of_key(first.public_key()).ok_or(PrivateSettlementSignatureErrorV1)?;
        if rest
            .iter()
            .any(|peer| Self::of_key(peer.public_key()) != Some(suite))
        {
            return Err(PrivateSettlementSignatureErrorV1);
        }
        Ok(suite)
    }

    /// Proof-of-possession width each roster member carries in this suite, or `None` when
    /// the roster carries no proofs of possession.
    #[must_use]
    pub const fn roster_pop_bytes(self) -> Option<usize> {
        match self {
            Self::BlsNormal => Some(PRIVATE_SETTLEMENT_BLS_BYTES_V1),
            Self::MlDsa65 => None,
        }
    }
}

/// One compressed BLS-normal signature or same-message aggregate.
///
/// The point is a raw byte string of exactly [`PRIVATE_SETTLEMENT_BLS_BYTES_V1`] bytes. The
/// field is private, so every value has that width: binary and JSON decoding and both
/// constructors refuse any other. A `Vec` is used so the binary codec writes the bytes unframed.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito(validate = "Self::checked")]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementBlsSignatureV1"
)]
pub struct PrivateSettlementBlsSignatureV1 {
    /// Compressed BLS-normal G2 point, exactly [`PRIVATE_SETTLEMENT_BLS_BYTES_V1`] bytes.
    #[norito(json = "crate::nexus::private_settlement::committee_signature::bls_bytes_json")]
    bytes: Vec<u8>,
}

impl From<[u8; PRIVATE_SETTLEMENT_BLS_BYTES_V1]> for PrivateSettlementBlsSignatureV1 {
    fn from(bytes: [u8; PRIVATE_SETTLEMENT_BLS_BYTES_V1]) -> Self {
        Self {
            bytes: bytes.to_vec(),
        }
    }
}

impl PrivateSettlementBlsSignatureV1 {
    /// Wrap a compressed point, refusing every width other than 96 bytes.
    ///
    /// # Errors
    ///
    /// A width other than [`PRIVATE_SETTLEMENT_BLS_BYTES_V1`].
    pub fn try_from_slice(bytes: &[u8]) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        if bytes.len() == PRIVATE_SETTLEMENT_BLS_BYTES_V1 {
            Ok(Self {
                bytes: bytes.to_vec(),
            })
        } else {
            Err(PrivateSettlementSignatureErrorV1)
        }
    }

    /// The compressed point, exactly [`PRIVATE_SETTLEMENT_BLS_BYTES_V1`] bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn checked(self) -> Result<Self, norito::Error> {
        if self.bytes.len() == PRIVATE_SETTLEMENT_BLS_BYTES_V1 {
            Ok(self)
        } else {
            Err(norito::Error::LengthMismatch)
        }
    }
}

/// One deterministic ML-DSA-65 settlement signature.
///
/// The signature is a raw byte string of exactly
/// [`PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1`] bytes. The field is private, so every
/// value has that width: binary and JSON decoding and both constructors refuse any other. A
/// `Vec` is used so the binary codec writes the bytes unframed.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito(validate = "Self::checked")]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementMlDsa65SignatureV1"
)]
pub struct PrivateSettlementMlDsa65SignatureV1 {
    /// FIPS 204 signature bytes, exactly [`PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1`].
    #[norito(json = "crate::nexus::private_settlement::committee_signature::ml_dsa65_bytes_json")]
    bytes: Vec<u8>,
}

impl From<[u8; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1]>
    for PrivateSettlementMlDsa65SignatureV1
{
    fn from(bytes: [u8; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1]) -> Self {
        Self {
            bytes: bytes.to_vec(),
        }
    }
}

impl PrivateSettlementMlDsa65SignatureV1 {
    /// Wrap a signature, refusing every width other than 3,309 bytes.
    ///
    /// # Errors
    ///
    /// A width other than [`PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1`].
    pub fn try_from_slice(bytes: &[u8]) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        if bytes.len() == PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1 {
            Ok(Self {
                bytes: bytes.to_vec(),
            })
        } else {
            Err(PrivateSettlementSignatureErrorV1)
        }
    }

    /// The signature, exactly [`PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1`] bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn checked(self) -> Result<Self, norito::Error> {
        if self.bytes.len() == PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1 {
            Ok(self)
        } else {
            Err(norito::Error::LengthMismatch)
        }
    }
}

/// The three ML-DSA-65 signatures of an exact three-of-four quorum.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementMlDsa65QuorumV1"
)]
pub struct PrivateSettlementMlDsa65QuorumV1 {
    /// Signatures of the signer bitmap's members in ascending committee order.
    #[norito(json = "crate::nexus::private_settlement::committee_signature::three_items_json")]
    pub signatures: [PrivateSettlementMlDsa65SignatureV1; 3],
}

/// One committee member's signature in its committee's suite.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "suite",
    content = "signature",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementMemberSignatureV1"
)]
pub enum PrivateSettlementMemberSignatureV1 {
    /// A BLS-normal member signature.
    BlsNormal(PrivateSettlementBlsSignatureV1),
    /// A deterministic ML-DSA-65 member signature.
    MlDsa65(PrivateSettlementMlDsa65SignatureV1),
}

/// The signature of an exact three-of-four quorum in its committee's suite.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "suite",
    content = "signature",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::nexus::private_settlement::PrivateSettlementQuorumSignatureV1"
)]
pub enum PrivateSettlementQuorumSignatureV1 {
    /// Same-message aggregate of the three BLS-normal signatures.
    BlsNormal(PrivateSettlementBlsSignatureV1),
    /// The three ML-DSA-65 signatures in ascending committee order.
    MlDsa65(PrivateSettlementMlDsa65QuorumV1),
}

impl PrivateSettlementMemberSignatureV1 {
    /// Sign a settlement preimage with a committee member key in that key's suite.
    ///
    /// ML-DSA-65 signing is deterministic, so a restarted member re-creates a recorded
    /// signature byte for byte.
    ///
    /// # Errors
    ///
    /// Refuses a key outside the committee suites or a preimage the suite refuses.
    pub fn sign(
        key_pair: &KeyPair,
        preimage: &[u8],
    ) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        match PrivateSettlementCommitteeSuiteV1::of_key(key_pair.public_key())
            .ok_or(PrivateSettlementSignatureErrorV1)?
        {
            PrivateSettlementCommitteeSuiteV1::BlsNormal => {
                let signature = Signature::try_new(key_pair.private_key(), preimage)
                    .map_err(|_| PrivateSettlementSignatureErrorV1)?;
                PrivateSettlementBlsSignatureV1::try_from_slice(signature.payload())
                    .map(Self::BlsNormal)
            }
            PrivateSettlementCommitteeSuiteV1::MlDsa65 => {
                let bytes = mldsa_settlement::sign(key_pair.private_key(), preimage)
                    .map_err(|_| PrivateSettlementSignatureErrorV1)?;
                Ok(Self::MlDsa65(bytes.into()))
            }
        }
    }

    /// Suite of this signature.
    #[must_use]
    pub const fn suite(&self) -> PrivateSettlementCommitteeSuiteV1 {
        match self {
            Self::BlsNormal(_) => PrivateSettlementCommitteeSuiteV1::BlsNormal,
            Self::MlDsa65(_) => PrivateSettlementCommitteeSuiteV1::MlDsa65,
        }
    }

    /// Raw signature bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::BlsNormal(signature) => &signature.bytes,
            Self::MlDsa65(signature) => signature.bytes.as_slice(),
        }
    }

    /// Verify this signature by `signer` over `preimage`.
    ///
    /// # Errors
    ///
    /// Refuses a signature whose suite differs from the signer key's suite, or one that does
    /// not verify.
    pub fn verify(
        &self,
        signer: &PublicKey,
        preimage: &[u8],
    ) -> Result<(), PrivateSettlementSignatureErrorV1> {
        if PrivateSettlementCommitteeSuiteV1::of_key(signer) != Some(self.suite()) {
            return Err(PrivateSettlementSignatureErrorV1);
        }
        match self {
            Self::BlsNormal(signature) => Signature::try_from_bytes(&signature.bytes)
                .map_err(|_| PrivateSettlementSignatureErrorV1)?
                .verify(signer, preimage)
                .map_err(|_| PrivateSettlementSignatureErrorV1),
            Self::MlDsa65(signature) => {
                if mldsa_settlement::verify(signer, preimage, signature.bytes.as_slice()) {
                    Ok(())
                } else {
                    Err(PrivateSettlementSignatureErrorV1)
                }
            }
        }
    }
}

impl PrivateSettlementQuorumSignatureV1 {
    /// Suite of this certificate signature.
    #[must_use]
    pub const fn suite(&self) -> PrivateSettlementCommitteeSuiteV1 {
        match self {
            Self::BlsNormal(_) => PrivateSettlementCommitteeSuiteV1::BlsNormal,
            Self::MlDsa65(_) => PrivateSettlementCommitteeSuiteV1::MlDsa65,
        }
    }

    /// Combine the three members' signatures of one quorum.
    ///
    /// `signatures` must be in ascending committee order and already verified individually
    /// over the same preimage; [`Self::verify`] checks the result against the roster.
    ///
    /// # Errors
    ///
    /// Refuses mixed suites or a BLS aggregation failure.
    pub fn from_members(
        signatures: [&PrivateSettlementMemberSignatureV1; 3],
    ) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        match signatures {
            [
                PrivateSettlementMemberSignatureV1::BlsNormal(first),
                PrivateSettlementMemberSignatureV1::BlsNormal(second),
                PrivateSettlementMemberSignatureV1::BlsNormal(third),
            ] => {
                let aggregate = iroha_crypto::bls_normal_aggregate_signatures(&[
                    first.bytes.as_slice(),
                    second.bytes.as_slice(),
                    third.bytes.as_slice(),
                ])
                .map_err(|_| PrivateSettlementSignatureErrorV1)?;
                PrivateSettlementBlsSignatureV1::try_from_slice(&aggregate).map(Self::BlsNormal)
            }
            [
                PrivateSettlementMemberSignatureV1::MlDsa65(first),
                PrivateSettlementMemberSignatureV1::MlDsa65(second),
                PrivateSettlementMemberSignatureV1::MlDsa65(third),
            ] => Ok(Self::MlDsa65(PrivateSettlementMlDsa65QuorumV1 {
                signatures: [first.clone(), second.clone(), third.clone()],
            })),
            _ => Err(PrivateSettlementSignatureErrorV1),
        }
    }

    /// Sign `preimage` as three committee members and combine their signatures.
    ///
    /// `key_pairs` must be the signing members in ascending committee order.
    ///
    /// # Errors
    ///
    /// Refuses a key outside the committee suites, mixed suites, or a BLS aggregation failure.
    pub fn sign_by_members(
        key_pairs: [&KeyPair; 3],
        preimage: &[u8],
    ) -> Result<Self, PrivateSettlementSignatureErrorV1> {
        let [first, second, third] =
            key_pairs.map(|key_pair| PrivateSettlementMemberSignatureV1::sign(key_pair, preimage));
        Self::from_members([&first?, &second?, &third?])
    }

    /// Combine exactly three distinct members' signatures keyed by committee index.
    ///
    /// Returns the signer bitmap and the quorum signature. Each signature must already be
    /// verified over the same preimage; [`Self::verify`] checks the result against the roster.
    ///
    /// # Errors
    ///
    /// Refuses a set that is not exactly three indices below four, mixed suites, or a BLS
    /// aggregation failure.
    pub fn from_indexed_members(
        signatures: &BTreeMap<usize, PrivateSettlementMemberSignatureV1>,
    ) -> Result<(u8, Self), PrivateSettlementSignatureErrorV1> {
        let mut signers_bitmap = 0_u8;
        let mut ordered = Vec::with_capacity(signatures.len());
        for (&index, signature) in signatures {
            if index >= PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1 {
                return Err(PrivateSettlementSignatureErrorV1);
            }
            signers_bitmap |= 1_u8 << index;
            ordered.push(signature);
        }
        let ordered: [&PrivateSettlementMemberSignatureV1; 3] = ordered
            .try_into()
            .map_err(|_| PrivateSettlementSignatureErrorV1)?;
        Ok((signers_bitmap, Self::from_members(ordered)?))
    }

    /// Verify this quorum signature over `preimage` by the members `signers_bitmap` selects.
    ///
    /// `validators` and `validator_pops` are the roster in committee order; `validator_pops`
    /// is empty for an ML-DSA-65 roster. The roster must hold four distinct keys, so no
    /// member's signature can stand for two, and the bitmap must select exactly three of them.
    ///
    /// # Errors
    ///
    /// Refuses a suite that differs from the roster's, a malformed bitmap, a roster that
    /// repeats a key, or a signature that does not verify.
    pub fn verify(
        &self,
        preimage: &[u8],
        validators: &[PeerId],
        validator_pops: &[Vec<u8>],
        signers_bitmap: u8,
    ) -> Result<(), PrivateSettlementSignatureErrorV1> {
        if validators.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1
            || validators.iter().collect::<BTreeSet<_>>().len() != validators.len()
            || u32::from(signers_bitmap) >> PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1 != 0
            || signers_bitmap.count_ones() != u32::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
            || PrivateSettlementCommitteeSuiteV1::of_validators(validators)? != self.suite()
        {
            return Err(PrivateSettlementSignatureErrorV1);
        }
        let signers = (0..PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1)
            .filter(|index| signers_bitmap & (1_u8 << index) != 0)
            .collect::<Vec<_>>();
        match self {
            Self::BlsNormal(aggregate) => {
                if validator_pops.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1 {
                    return Err(PrivateSettlementSignatureErrorV1);
                }
                let keys = signers
                    .iter()
                    .map(|&index| validators[index].public_key())
                    .collect::<Vec<_>>();
                let pops = signers
                    .iter()
                    .map(|&index| validator_pops[index].as_slice())
                    .collect::<Vec<_>>();
                iroha_crypto::bls_normal_verify_preaggregated_same_message(
                    preimage,
                    &aggregate.bytes,
                    &keys,
                    &pops,
                )
                .map_err(|_| PrivateSettlementSignatureErrorV1)
            }
            Self::MlDsa65(quorum) => {
                if !validator_pops.is_empty()
                    || signers
                        .iter()
                        .zip(&quorum.signatures)
                        .any(|(&index, signature)| {
                            !mldsa_settlement::verify(
                                validators[index].public_key(),
                                preimage,
                                signature.bytes.as_slice(),
                            )
                        })
                {
                    return Err(PrivateSettlementSignatureErrorV1);
                }
                Ok(())
            }
        }
    }

    /// Canonical wire bytes this signature occupies: 96 for BLS-normal, three ML-DSA-65
    /// signatures otherwise. Framing is excluded.
    #[must_use]
    pub const fn signature_bytes(&self) -> usize {
        match self {
            Self::BlsNormal(_) => PRIVATE_SETTLEMENT_BLS_BYTES_V1,
            Self::MlDsa65(_) => {
                PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1
                    * PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1 as usize
            }
        }
    }

    /// Flip one bit of the first member signature, for negative tests.
    #[cfg(test)]
    pub(crate) fn flip_bit_for_tests(&mut self, byte: usize) {
        match self {
            Self::BlsNormal(aggregate) => {
                let len = aggregate.bytes.len();
                aggregate.bytes[byte % len] ^= 1;
            }
            Self::MlDsa65(quorum) => {
                let len = quorum.signatures[0].bytes.len();
                quorum.signatures[0].bytes[byte % len] ^= 1;
            }
        }
    }
}

/// JSON codec of a BLS-normal point: base64 of exactly 96 bytes.
pub(crate) mod bls_bytes_json {
    pub(crate) use crate::json_helpers::base64_exact_vec::{serialize, serialize_bounded};

    pub(crate) fn deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Vec<u8>, norito::json::Error> {
        crate::json_helpers::base64_exact_vec::deserialize_exact::<
            { super::PRIVATE_SETTLEMENT_BLS_BYTES_V1 },
        >(parser)
    }
}

/// JSON codec of an ML-DSA-65 signature: base64 of exactly 3,309 bytes.
pub(crate) mod ml_dsa65_bytes_json {
    pub(crate) use crate::json_helpers::base64_exact_vec::{serialize, serialize_bounded};

    pub(crate) fn deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Vec<u8>, norito::json::Error> {
        crate::json_helpers::base64_exact_vec::deserialize_exact::<
            { super::PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1 },
        >(parser)
    }
}

/// JSON codec of a fixed three-element array.
pub(crate) mod three_items_json {
    use norito::json::{
        BoundedJsonError, Error, JsonDeserialize, JsonSerialize, JsonWriteSink, Parser,
    };

    pub(crate) fn serialize<T: JsonSerialize>(values: &[T; 3], out: &mut String) {
        out.push('[');
        for (index, value) in values.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            value.json_serialize(out);
        }
        out.push(']');
    }

    pub(crate) fn serialize_bounded<T: JsonSerialize>(
        values: &[T; 3],
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        out.begin_container()?;
        let result = (|| {
            out.push('[')?;
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    out.push(',')?;
                }
                value.json_serialize_to(out)?;
            }
            out.push(']')
        })();
        out.end_container();
        result
    }

    pub(crate) fn deserialize<T: JsonDeserialize>(
        parser: &mut Parser<'_>,
    ) -> Result<[T; 3], Error> {
        let (items, _) = parser.parse_array_with(
            |count| {
                if count != 3 {
                    return Err(Error::Message(
                        "an ML-DSA-65 quorum requires exactly three signatures".into(),
                    ));
                }
                Ok(([None, None, None], 0usize))
            },
            T::json_deserialize,
            |(items, index), item| {
                if let Some(slot) = items.get_mut(*index) {
                    *slot = Some(item);
                }
                *index += 1;
            },
        )?;
        let [first, second, third] = items;
        let missing = || Error::Message("an ML-DSA-65 quorum signature is missing".into());
        Ok([
            first.ok_or_else(missing)?,
            second.ok_or_else(missing)?,
            third.ok_or_else(missing)?,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `purpose ‖ u64_le(4) ‖ "body"`: an exactly framed committee preimage. The purpose is the
    // production constant, so this file holds no second copy of that domain.
    const PURPOSE: &[u8] = super::super::PHASE_SIGNATURE_DOMAIN_V1;
    const FRAMED_BODY: &[u8] = b"\x04\0\0\0\0\0\0\0body";
    const PREIMAGE_BYTES: [u8; PURPOSE.len() + FRAMED_BODY.len()] = {
        let mut bytes = [0_u8; PURPOSE.len() + FRAMED_BODY.len()];
        let mut index = 0;
        while index < PURPOSE.len() {
            bytes[index] = PURPOSE[index];
            index += 1;
        }
        while index < bytes.len() {
            bytes[index] = FRAMED_BODY[index - PURPOSE.len()];
            index += 1;
        }
        bytes
    };
    const PREIMAGE: &[u8] = &PREIMAGE_BYTES;

    fn committee(algorithm: Algorithm, first_seed: u8) -> Vec<KeyPair> {
        (0..4)
            .map(|index| KeyPair::from_seed(vec![first_seed + index; 32], algorithm))
            .collect()
    }

    fn roster(keys: &[KeyPair]) -> (Vec<PeerId>, Vec<Vec<u8>>) {
        let validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect();
        let pops = if keys[0].public_key().try_algorithm().ok() == Some(Algorithm::BlsNormal) {
            keys.iter()
                .map(|key| iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("PoP"))
                .collect()
        } else {
            Vec::new()
        };
        (validators, pops)
    }

    fn quorum(keys: &[KeyPair], signers: [usize; 3]) -> PrivateSettlementQuorumSignatureV1 {
        let signatures = signers.map(|index| {
            PrivateSettlementMemberSignatureV1::sign(&keys[index], PREIMAGE).expect("sign")
        });
        PrivateSettlementQuorumSignatureV1::from_members(signatures.each_ref()).expect("quorum")
    }

    #[test]
    fn the_preimage_is_the_phase_purpose_followed_by_one_framed_body() {
        assert_eq!(PURPOSE.last(), Some(&0));
        assert_eq!(PREIMAGE.len(), PURPOSE.len() + 12);
        assert!(PREIMAGE.starts_with(PURPOSE));
        assert_eq!(&PREIMAGE[PURPOSE.len()..], FRAMED_BODY);
        assert_eq!(&FRAMED_BODY[..8], 4_u64.to_le_bytes().as_slice());
        assert_eq!(&FRAMED_BODY[8..], b"body".as_slice());
    }

    #[test]
    fn suites_follow_member_keys_and_refuse_mixed_rosters() {
        let bls = roster(&committee(Algorithm::BlsNormal, 1)).0;
        let mldsa = roster(&committee(Algorithm::MlDsa, 9)).0;
        assert_eq!(
            PrivateSettlementCommitteeSuiteV1::of_validators(&bls),
            Ok(PrivateSettlementCommitteeSuiteV1::BlsNormal)
        );
        assert_eq!(
            PrivateSettlementCommitteeSuiteV1::of_validators(&mldsa),
            Ok(PrivateSettlementCommitteeSuiteV1::MlDsa65)
        );
        let mut mixed = bls.clone();
        mixed[2] = mldsa[2].clone();
        assert!(PrivateSettlementCommitteeSuiteV1::of_validators(&mixed).is_err());
        assert!(PrivateSettlementCommitteeSuiteV1::of_validators(&[]).is_err());
        let ed25519 = PeerId::from(
            KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert!(PrivateSettlementCommitteeSuiteV1::of_validators(&[ed25519]).is_err());
    }

    #[test]
    fn member_signatures_verify_in_their_own_suite_only() {
        for algorithm in [Algorithm::BlsNormal, Algorithm::MlDsa] {
            let keys = committee(algorithm, 20);
            let signature =
                PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("sign");
            assert_eq!(
                signature,
                PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("again"),
                "{algorithm:?} signing is deterministic"
            );
            signature
                .verify(keys[0].public_key(), PREIMAGE)
                .expect("verifies");
            assert!(signature.verify(keys[1].public_key(), PREIMAGE).is_err());
            assert!(signature.verify(keys[0].public_key(), b"other").is_err());
        }
        let bls = committee(Algorithm::BlsNormal, 30);
        let mldsa = committee(Algorithm::MlDsa, 40);
        let bls_signature =
            PrivateSettlementMemberSignatureV1::sign(&bls[0], PREIMAGE).expect("sign");
        assert!(
            bls_signature
                .verify(mldsa[0].public_key(), PREIMAGE)
                .is_err()
        );
        let ed25519 = KeyPair::from_seed(vec![3; 32], Algorithm::Ed25519);
        assert!(PrivateSettlementMemberSignatureV1::sign(&ed25519, PREIMAGE).is_err());
    }

    #[test]
    fn quorums_verify_against_their_roster_and_bitmap() {
        for (algorithm, seed) in [(Algorithm::BlsNormal, 50), (Algorithm::MlDsa, 60)] {
            let keys = committee(algorithm, seed);
            let (validators, pops) = roster(&keys);
            let certificate = quorum(&keys, [0, 2, 3]);
            certificate
                .verify(PREIMAGE, &validators, &pops, 0b1101)
                .expect("verifies");
            for bitmap in [0b0111, 0b1111, 0b0011, 0b1_0101] {
                assert!(
                    certificate
                        .verify(PREIMAGE, &validators, &pops, bitmap)
                        .is_err(),
                    "{algorithm:?} bitmap {bitmap:#b}"
                );
            }
            assert!(
                certificate
                    .verify(b"another message", &validators, &pops, 0b1101)
                    .is_err()
            );
            let mut reordered = validators.clone();
            reordered.swap(0, 1);
            assert!(
                certificate
                    .verify(PREIMAGE, &reordered, &pops, 0b1101)
                    .is_err()
            );
        }
    }

    #[test]
    fn quorums_refuse_rosters_that_repeat_a_key() {
        for (algorithm, seed) in [(Algorithm::BlsNormal, 70), (Algorithm::MlDsa, 80)] {
            let keys = committee(algorithm, seed);
            // Members 0 and 1 share a key: their signatures are one member's twice.
            let repeated = [
                keys[0].clone(),
                keys[0].clone(),
                keys[2].clone(),
                keys[3].clone(),
            ];
            let (validators, pops) = roster(&repeated);
            let certificate = quorum(&repeated, [0, 1, 2]);
            assert!(
                certificate
                    .verify(PREIMAGE, &validators, &pops, 0b0111)
                    .is_err(),
                "{algorithm:?}"
            );
            let (distinct, distinct_pops) = roster(&keys);
            quorum(&keys, [0, 1, 2])
                .verify(PREIMAGE, &distinct, &distinct_pops, 0b0111)
                .expect("a distinct roster verifies");
        }
    }

    #[test]
    fn signing_by_members_matches_combining_member_signatures() {
        for (algorithm, seed) in [(Algorithm::BlsNormal, 90), (Algorithm::MlDsa, 95)] {
            let keys = committee(algorithm, seed);
            let signed = PrivateSettlementQuorumSignatureV1::sign_by_members(
                [&keys[0], &keys[1], &keys[3]],
                PREIMAGE,
            )
            .expect("sign by members");
            assert_eq!(signed, quorum(&keys, [0, 1, 3]), "{algorithm:?}");
        }
        let bls = committee(Algorithm::BlsNormal, 90);
        let mldsa = committee(Algorithm::MlDsa, 95);
        assert!(
            PrivateSettlementQuorumSignatureV1::sign_by_members(
                [&bls[0], &bls[1], &mldsa[2]],
                PREIMAGE
            )
            .is_err()
        );
    }

    #[test]
    fn mldsa_quorums_refuse_pops_swapped_signatures_and_other_suites() {
        let keys = committee(Algorithm::MlDsa, 70);
        let (validators, _) = roster(&keys);
        let certificate = quorum(&keys, [0, 1, 2]);
        assert_eq!(
            certificate.signature_bytes(),
            3 * PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1
        );
        assert!(
            certificate
                .verify(PREIMAGE, &validators, &vec![vec![0; 3_309]; 4], 0b0111)
                .is_err()
        );
        let PrivateSettlementQuorumSignatureV1::MlDsa65(mut swapped) = certificate.clone() else {
            panic!("ML-DSA-65 quorum");
        };
        swapped.signatures.swap(0, 1);
        assert!(
            PrivateSettlementQuorumSignatureV1::MlDsa65(swapped)
                .verify(PREIMAGE, &validators, &[], 0b0111)
                .is_err()
        );
        let bls = committee(Algorithm::BlsNormal, 80);
        let (bls_validators, bls_pops) = roster(&bls);
        assert!(
            certificate
                .verify(PREIMAGE, &bls_validators, &bls_pops, 0b0111)
                .is_err()
        );
        let mixed = [
            PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("sign"),
            PrivateSettlementMemberSignatureV1::sign(&bls[1], PREIMAGE).expect("sign"),
            PrivateSettlementMemberSignatureV1::sign(&keys[2], PREIMAGE).expect("sign"),
        ];
        assert!(PrivateSettlementQuorumSignatureV1::from_members(mixed.each_ref()).is_err());
    }

    #[test]
    fn signatures_round_trip_through_norito_and_json() {
        for (algorithm, seed) in [(Algorithm::BlsNormal, 90), (Algorithm::MlDsa, 100)] {
            let keys = committee(algorithm, seed);
            let member =
                PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("sign");
            let certificate = quorum(&keys, [1, 2, 3]);
            let bytes = norito::encode_canonical(&member).expect("encode");
            assert_eq!(
                norito::decode_canonical::<PrivateSettlementMemberSignatureV1>(&bytes)
                    .expect("decode"),
                member
            );
            let bytes = norito::encode_canonical(&certificate).expect("encode");
            assert_eq!(
                norito::decode_canonical::<PrivateSettlementQuorumSignatureV1>(&bytes)
                    .expect("decode"),
                certificate
            );
            for json in [
                norito::json::to_json(&member).expect("json"),
                norito::json::to_json(&certificate).expect("json"),
            ] {
                assert!(json.contains("\"suite\""), "{json}");
            }
            let json = norito::json::to_json(&certificate).expect("json");
            assert_eq!(
                norito::json::from_json::<PrivateSettlementQuorumSignatureV1>(&json)
                    .expect("from json"),
                certificate
            );
        }
    }

    #[test]
    fn signature_bytes_encode_raw_and_refuse_every_other_width() {
        // Raw byte strings: a certificate costs its signature bytes plus a few framing bytes,
        // not two bytes per signature byte.
        for (algorithm, seed, width) in [
            (Algorithm::BlsNormal, 110, PRIVATE_SETTLEMENT_BLS_BYTES_V1),
            (
                Algorithm::MlDsa,
                120,
                PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1,
            ),
        ] {
            let keys = committee(algorithm, seed);
            let member =
                PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("sign");
            let encoded = norito::encode_canonical(&member).expect("encode").len();
            assert!(
                (width..width + 64).contains(&encoded),
                "{algorithm:?}: {encoded} bytes"
            );
            let certificate = quorum(&keys, [0, 1, 2]);
            let encoded = norito::encode_canonical(&certificate)
                .expect("encode")
                .len();
            let signed = certificate.signature_bytes();
            assert!(
                (signed..signed + 128).contains(&encoded),
                "{algorithm:?}: {encoded} bytes"
            );
        }

        for width in [
            PRIVATE_SETTLEMENT_BLS_BYTES_V1 - 1,
            PRIVATE_SETTLEMENT_BLS_BYTES_V1 + 1,
        ] {
            let wrong = PrivateSettlementBlsSignatureV1 {
                bytes: vec![7; width],
            };
            let bytes = norito::encode_canonical(&wrong).expect("encode");
            assert!(norito::decode_canonical::<PrivateSettlementBlsSignatureV1>(&bytes).is_err());
            let json = norito::json::to_json(&wrong).expect("json");
            assert!(norito::json::from_json::<PrivateSettlementBlsSignatureV1>(&json).is_err());
            assert_eq!(
                PrivateSettlementBlsSignatureV1::try_from_slice(&wrong.bytes),
                Err(PrivateSettlementSignatureErrorV1)
            );
        }
        let keys = committee(Algorithm::MlDsa, 130);
        let PrivateSettlementMemberSignatureV1::MlDsa65(mut short) =
            PrivateSettlementMemberSignatureV1::sign(&keys[0], PREIMAGE).expect("sign")
        else {
            panic!("an ML-DSA key signs in ML-DSA-65");
        };
        short.bytes.pop();
        let bytes = norito::encode_canonical(&short).expect("encode");
        assert!(norito::decode_canonical::<PrivateSettlementMlDsa65SignatureV1>(&bytes).is_err());
        let json = norito::json::to_json(&short).expect("json");
        assert!(norito::json::from_json::<PrivateSettlementMlDsa65SignatureV1>(&json).is_err());
        assert_eq!(
            PrivateSettlementMemberSignatureV1::MlDsa65(short)
                .verify(keys[0].public_key(), PREIMAGE),
            Err(PrivateSettlementSignatureErrorV1)
        );
    }

    /// The layout the width-checked types had while their bytes were a public field.
    #[derive(Encode)]
    struct RawBytes {
        bytes: Vec<u8>,
    }

    /// Every way into a width-checked signature accepts `width` and refuses its neighbours.
    ///
    /// `raw` builds the value without the check, which only this module can do, so the wire
    /// form of a wrong width stays testable.
    fn assert_one_width<T>(
        width: usize,
        raw: impl Fn(Vec<u8>) -> T,
        from_slice: impl Fn(&[u8]) -> Result<T, PrivateSettlementSignatureErrorV1>,
        nested: impl Fn(T) -> PrivateSettlementQuorumSignatureV1,
    ) where
        T: Clone
            + core::fmt::Debug
            + PartialEq
            + Encode
            + norito::NoritoSerialize
            + for<'de> norito::NoritoDeserialize<'de>
            + norito::json::JsonSerialize
            + norito::json::JsonDeserialize,
    {
        for candidate in [0, 1, width - 1, width, width + 1, 2 * width] {
            let bytes = vec![0xA7; candidate];
            let value = raw(bytes.clone());
            // The wire forms are those of the plain byte vector, whatever the width.
            assert_eq!(
                Encode::encode(&value),
                Encode::encode(&RawBytes {
                    bytes: bytes.clone()
                }),
                "width {candidate}"
            );
            let binary = norito::encode_canonical(&value).expect("encode");
            let json = norito::json::to_json(&value).expect("json");
            let certificate = nested(value.clone());
            let nested_binary = norito::encode_canonical(&certificate).expect("encode");
            let nested_json = norito::json::to_json(&certificate).expect("json");
            let decoded = [
                from_slice(&bytes).ok(),
                norito::decode_canonical::<T>(&binary).ok(),
                norito::json::from_json::<T>(&json).ok(),
            ];
            let nested_decoded = [
                norito::decode_canonical::<PrivateSettlementQuorumSignatureV1>(&nested_binary).ok(),
                norito::json::from_json::<PrivateSettlementQuorumSignatureV1>(&nested_json).ok(),
            ];
            if candidate == width {
                assert!(decoded.iter().all(|item| item.as_ref() == Some(&value)));
                assert!(
                    nested_decoded
                        .iter()
                        .all(|item| item.as_ref() == Some(&certificate))
                );
            } else {
                assert!(
                    decoded.iter().all(Option::is_none),
                    "width {candidate}: {decoded:?}"
                );
                assert!(
                    nested_decoded.iter().all(Option::is_none),
                    "nested width {candidate}: {nested_decoded:?}"
                );
            }
        }
    }

    #[test]
    fn signatures_have_one_width_in_memory_and_in_every_wire_form() {
        assert_one_width(
            PRIVATE_SETTLEMENT_BLS_BYTES_V1,
            |bytes| PrivateSettlementBlsSignatureV1 { bytes },
            PrivateSettlementBlsSignatureV1::try_from_slice,
            PrivateSettlementQuorumSignatureV1::BlsNormal,
        );
        let full: PrivateSettlementMlDsa65SignatureV1 =
            [0x11; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1].into();
        // The odd signature sits last, behind two well-formed ones.
        assert_one_width(
            PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1,
            |bytes| PrivateSettlementMlDsa65SignatureV1 { bytes },
            PrivateSettlementMlDsa65SignatureV1::try_from_slice,
            |value| {
                PrivateSettlementQuorumSignatureV1::MlDsa65(PrivateSettlementMlDsa65QuorumV1 {
                    signatures: [full.clone(), full.clone(), value],
                })
            },
        );
        assert_eq!(
            full.as_bytes(),
            [0x11; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1]
        );
        let point: PrivateSettlementBlsSignatureV1 = [0x22; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into();
        assert_eq!(point.as_bytes(), [0x22; PRIVATE_SETTLEMENT_BLS_BYTES_V1]);
    }

    fn authority(keys: &[KeyPair]) -> super::super::PrivateSettlementCommitteeAuthorityV1 {
        let (validators, validator_pops) = roster(keys);
        super::super::PrivateSettlementCommitteeAuthorityV1 {
            route: super::super::PrivateSettlementRouteV1 {
                dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
                lane_id: iroha_model_base::topology::LaneId::new(7),
                lane_incarnation: iroha_crypto::Hash::new([7]),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops,
        }
    }

    #[test]
    fn rosters_carry_pops_exactly_when_their_suite_aggregates() {
        let bls = authority(&committee(Algorithm::BlsNormal, 110));
        let mldsa = authority(&committee(Algorithm::MlDsa, 120));
        bls.validate().expect("BLS roster with four PoPs");
        mldsa.validate().expect("ML-DSA-65 roster without PoPs");
        super::super::validate_private_settlement_authority_cryptography_v1(&bls)
            .expect("BLS PoPs verify");
        super::super::validate_private_settlement_authority_cryptography_v1(&mldsa)
            .expect("ML-DSA-65 roster needs no PoPs");
        assert_eq!(
            bls.suite(),
            Ok(PrivateSettlementCommitteeSuiteV1::BlsNormal)
        );
        assert_eq!(
            mldsa.suite(),
            Ok(PrivateSettlementCommitteeSuiteV1::MlDsa65)
        );

        let mut with_pops = mldsa.clone();
        with_pops.validator_pops =
            vec![vec![0; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1]; 4];
        assert!(with_pops.validate().is_err());
        let mut without_pops = bls.clone();
        without_pops.validator_pops.clear();
        assert!(without_pops.validate().is_err());
        let mut mixed = bls.clone();
        mixed.validators[3] = mldsa.validators[3].clone();
        mixed.validator_set_hash = iroha_crypto::HashOf::new(&mixed.validators);
        assert!(mixed.validate().is_err());
        let mut bad_pop = bls;
        bad_pop.validator_pops[1][0] ^= 1;
        bad_pop.validate().expect("width still matches");
        assert!(
            super::super::validate_private_settlement_authority_cryptography_v1(&bad_pop).is_err()
        );
    }

    #[test]
    fn authorities_verify_members_and_quorums_of_their_own_suite() {
        for (algorithm, seed) in [(Algorithm::BlsNormal, 130), (Algorithm::MlDsa, 140)] {
            let keys = committee(algorithm, seed);
            let authority = authority(&keys);
            let vote = PrivateSettlementMemberSignatureV1::sign(&keys[2], PREIMAGE).expect("sign");
            assert_eq!(
                authority.verify_member_signature(&authority.validators[2], &vote, PREIMAGE),
                Ok(2)
            );
            assert!(
                authority
                    .verify_member_signature(&authority.validators[1], &vote, PREIMAGE)
                    .is_err()
            );
            let outsider = committee(algorithm, seed + 50);
            let foreign =
                PrivateSettlementMemberSignatureV1::sign(&outsider[0], PREIMAGE).expect("sign");
            let outsider_peer = PeerId::from(outsider[0].public_key().clone());
            assert!(
                authority
                    .verify_member_signature(&outsider_peer, &foreign, PREIMAGE)
                    .is_err()
            );
            let certificate = quorum(&keys, [1, 2, 3]);
            authority
                .verify_quorum_signature(&certificate, 0b1110, PREIMAGE)
                .expect("quorum verifies");
            assert!(
                authority
                    .verify_quorum_signature(&certificate, 0b0111, PREIMAGE)
                    .is_err()
            );
        }
    }
}
