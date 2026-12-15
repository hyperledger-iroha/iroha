//! Priced settlement intent: the swap term and the two identities that exist
//! before any note, proof or certificate.
//!
//! The bundle identifier `B` and the leg proof-binding digest `I` commit to the
//! ordinary intent material and to the swap term, predecessor head included.
//! Neither contains a leg statement, a successor head, a ciphertext, a proof
//! digest, an availability ticket or a certificate, so both are known before
//! either note is built. The ordinary validator still derives its own
//! identifier and binding from the ordinary material alone: a priced leg cannot
//! become an ordinary leg by dropping the term.

use super::{
    PRICED_PRIVATE_SETTLEMENT_LEGS_V1, PRICED_PRIVATE_SETTLEMENT_VERSION_V1, PricedBundleIdV1,
    PrivateSwapValidationErrorV1, SwapConfigDigestV1, SwapDirectionV1, SwapOrderCommitmentV1,
    SwapPoolConfigV1, SwapPoolHeadV1, SwapPoolIdV1, priced_canonical_hash,
};
use crate::{
    NetworkId,
    account::{AccountId, MultisigPolicy},
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementBundleIdMaterialV1,
        PrivateSettlementBundleLegMaterialV1, PrivateSettlementProofIntentV1,
    },
    transaction::FeePaymentIntent,
};
use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

const BUNDLE_ID_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:bundle-id:v1\0";
const PROOF_BINDING_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:proof-binding:v1\0";

/// Swap term of a priced settlement intent.
///
/// The predecessor head is part of the term: a sponsor cannot substitute
/// another predecessor or order without changing the bundle identifier.
#[derive(
    Clone,
    Copy,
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
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PrivateSwapTermV1")]
pub struct PrivateSwapTermV1 {
    /// Swap pool that prices the settlement.
    pub pool_id: SwapPoolIdV1,
    /// Digest of that pool's immutable configuration.
    pub config_digest: SwapConfigDigestV1,
    /// Which asset the payer supplies.
    pub direction: SwapDirectionV1,
    /// Ordinal, in canonical route order, of the leg that pays the input asset.
    pub paying_ordinal: u8,
    /// Ordinal, in canonical route order, of the leg that delivers the output asset.
    pub delivering_ordinal: u8,
    /// Commitment to the payer's private order.
    pub order_cm: SwapOrderCommitmentV1,
    /// Exact pool head the swap transition starts from.
    pub predecessor: SwapPoolHeadV1,
}

impl PrivateSwapTermV1 {
    /// Validate the term's own shape.
    ///
    /// The two ordinals are a permutation of `[0, 1]`, no digest is the
    /// reserved zero value and the successor epoch does not overflow.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidSwapTerm`].
    pub fn validate(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        let ordinals_are_a_permutation = matches!(
            (self.paying_ordinal, self.delivering_ordinal),
            (0, 1) | (1, 0)
        );
        if !ordinals_are_a_permutation
            || self.pool_id.is_zero()
            || self.config_digest.is_zero()
            || self.order_cm.is_zero()
            || self.predecessor.root.is_zero()
            || self.predecessor.epoch.checked_add(1).is_none()
        {
            return Err(PrivateSwapValidationErrorV1::InvalidSwapTerm);
        }
        Ok(())
    }
}

/// Preimage record of the priced bundle identifier `B`.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedIdMaterialV1")]
pub(super) struct PricedIdMaterialV1 {
    pub(super) version: u8,
    pub(super) ordinary: PrivateSettlementBundleIdMaterialV1,
    pub(super) swap: PrivateSwapTermV1,
}

/// Preimage record of the leg proof-binding digest `I`.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedBindingMaterialV1")]
pub(super) struct PricedBindingMaterialV1 {
    pub(super) version: u8,
    pub(super) bundle_id: PricedBundleIdV1,
    pub(super) ordinary: PrivateSettlementBundleIdMaterialV1,
    pub(super) swap: PrivateSwapTermV1,
}

/// Public terms of a priced settlement that exist before any proof.
///
/// `material` is the ordinary intent material, embedded verbatim: network,
/// authority-context height, expiry, sponsor, fee-intent digest,
/// reimbursement terms and the two ordered leg materials. The reimbursement
/// terms keep the ordinary convention unchanged; whoever records a Commit
/// certificate or releases after expiry pays their own fee.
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
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedSettlementIntentV1")]
pub struct PricedSettlementIntentV1 {
    /// Wire version; must be [`PRICED_PRIVATE_SETTLEMENT_VERSION_V1`].
    pub version: u8,
    /// Derived identifier; validated against `material` and `swap`.
    pub bundle_id: PricedBundleIdV1,
    /// Exact public fee payer, assets and limits of the registration carrier.
    pub public_fee_intent: FeePaymentIntent,
    /// Ordinary public intent material.
    pub material: PrivateSettlementBundleIdMaterialV1,
    /// Swap term.
    pub swap: PrivateSwapTermV1,
}

impl PricedSettlementIntentV1 {
    /// Build an intent from caller terms, deriving the fee digest and `B`.
    ///
    /// `sponsor_policy` is the sponsor's multisig policy, `None` for a
    /// single-key sponsor (`specs/account_id_commitment.md` section 6.2). The
    /// ordinary constructor builds the material, so the producer binds it to
    /// `sponsor` exactly as an ordinary intent does (section 5.1), and `B`
    /// covers it.
    ///
    /// # Errors
    ///
    /// Returns a typed error for invalid terms, a policy that does not bind
    /// `sponsor` (`OrdinaryIntent(SponsorWitness)`) or a canonical encoding
    /// failure.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        network_id: NetworkId,
        authority_context_height: u64,
        expiry_height: u64,
        sponsor: AccountId,
        sponsor_policy: Option<MultisigPolicy>,
        public_fee_intent: FeePaymentIntent,
        reimbursement_terms_commitment: Hash,
        reimbursement_leg_ordinal: u8,
        legs: [PrivateSettlementBundleLegMaterialV1; 2],
        swap: PrivateSwapTermV1,
    ) -> Result<Self, PrivateSwapValidationErrorV1> {
        let material = PrivateSettlementProofIntentV1::new(
            network_id,
            authority_context_height,
            expiry_height,
            sponsor,
            sponsor_policy,
            public_fee_intent.clone(),
            reimbursement_terms_commitment,
            reimbursement_leg_ordinal,
            legs.to_vec(),
        )
        .map_err(PrivateSwapValidationErrorV1::OrdinaryIntent)?
        .material;
        let bundle_id = Self::bundle_id_of(&material, &swap)
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        let intent = Self {
            version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
            bundle_id,
            public_fee_intent,
            material,
            swap,
        };
        intent.validate()?;
        Ok(intent)
    }

    /// The priced bundle identifier `B` of ordinary material and a swap term.
    ///
    /// `H("iroha:nexus:priced-private-settlement:bundle-id:v1\0",
    /// PricedIdMaterialV1 { version: 1, ordinary, swap })`.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the material cannot be encoded.
    pub fn bundle_id_of(
        material: &PrivateSettlementBundleIdMaterialV1,
        swap: &PrivateSwapTermV1,
    ) -> Result<PricedBundleIdV1, norito::Error> {
        priced_canonical_hash(
            BUNDLE_ID_DOMAIN_V1,
            &PricedIdMaterialV1 {
                version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
                ordinary: material.clone(),
                swap: *swap,
            },
        )
        .map(PricedBundleIdV1)
    }

    /// Recompute `B` from this intent's material and term.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the material cannot be encoded.
    pub fn computed_bundle_id(&self) -> Result<PricedBundleIdV1, norito::Error> {
        Self::bundle_id_of(&self.material, &self.swap)
    }

    /// The leg proof-binding digest `I`.
    ///
    /// `H("iroha:nexus:priced-private-settlement:proof-binding:v1\0",
    /// PricedBindingMaterialV1 { version: 1, bundle_id: B, ordinary, swap })`.
    /// Both leg proofs bind it, and the swap statement carries its bytes.
    ///
    /// # Errors
    ///
    /// Returns a Norito error when the material cannot be encoded.
    pub fn proof_binding_digest(&self) -> Result<Hash, norito::Error> {
        priced_canonical_hash(
            PROOF_BINDING_DOMAIN_V1,
            &PricedBindingMaterialV1 {
                version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
                bundle_id: self.bundle_id,
                ordinary: self.material.clone(),
                swap: self.swap,
            },
        )
    }

    /// Last height at which the bundle can register or complete.
    #[must_use]
    pub const fn expiry_height(&self) -> u64 {
        self.material.expiry_height
    }

    /// Leg material of the paying leg, when the term's ordinal is in range.
    #[must_use]
    pub fn paying_leg(&self) -> Option<&PrivateSettlementBundleLegMaterialV1> {
        self.material
            .legs
            .get(usize::from(self.swap.paying_ordinal))
    }

    /// Leg material of the delivering leg, when the term's ordinal is in range.
    #[must_use]
    pub fn delivering_leg(&self) -> Option<&PrivateSettlementBundleLegMaterialV1> {
        self.material
            .legs
            .get(usize::from(self.swap.delivering_ordinal))
    }

    /// Validate every public term.
    ///
    /// The ordinary material is checked by the ordinary intent validator under
    /// its own independently derived identifier, so the ordinary rules cannot
    /// drift: non-zero context height, expiry after the context, a valid fee
    /// intent whose digest matches, canonical ordinals, strictly increasing
    /// routes in distinct data spaces and non-zero commitments. The priced
    /// rules add exactly two legs, a well-formed swap term and `B`.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.version != PRICED_PRIVATE_SETTLEMENT_VERSION_V1 {
            return Err(PrivateSwapValidationErrorV1::UnsupportedVersion {
                actual: self.version,
            });
        }
        let mut ordinary = PrivateSettlementProofIntentV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            bundle_id: Hash::prehashed([0; Hash::LENGTH]),
            public_fee_intent: self.public_fee_intent.clone(),
            material: self.material.clone(),
        };
        ordinary.bundle_id = ordinary
            .computed_bundle_id()
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        ordinary
            .validate()
            .map_err(PrivateSwapValidationErrorV1::OrdinaryIntent)?;
        if self.material.legs.len() != PRICED_PRIVATE_SETTLEMENT_LEGS_V1 {
            return Err(PrivateSwapValidationErrorV1::LegCount {
                count: self.material.legs.len(),
            });
        }
        self.swap.validate()?;
        let computed = self
            .computed_bundle_id()
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        if self.bundle_id != computed {
            return Err(PrivateSwapValidationErrorV1::BundleIdMismatch);
        }
        Ok(())
    }

    /// Check the economic roles against the pool's immutable configuration.
    ///
    /// The term names the pool and its configuration digest; the paying leg is
    /// the note pool of the asset the payer supplies and the delivering leg is
    /// the note pool of the asset the payer receives.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidSwapTerm`] on any mismatch.
    pub fn validate_against_config(
        &self,
        config: &SwapPoolConfigV1,
    ) -> Result<(), PrivateSwapValidationErrorV1> {
        let invalid = PrivateSwapValidationErrorV1::InvalidSwapTerm;
        if self.swap.pool_id != config.pool_id || self.swap.config_digest != config.digest() {
            return Err(invalid);
        }
        #[expect(
            clippy::suspicious_operation_groupings,
            reason = "each leg field is compared with the binding field it must equal; \
                      the binding names the leg's note pool `note_pool_id`"
        )]
        let side_matches = |leg: Option<&PrivateSettlementBundleLegMaterialV1>,
                            binding: &super::SwapAssetBindingV1| {
            leg.is_some_and(|leg| {
                super::SwapAssetBindingV1 {
                    route: leg.route,
                    note_pool_id: leg.pool_id,
                    asset_binding_commitment: leg.asset_binding_commitment,
                } == *binding
            })
        };
        if !side_matches(self.paying_leg(), config.input_binding(self.swap.direction))
            || !side_matches(
                self.delivering_leg(),
                config.output_binding(self.swap.direction),
            )
        {
            return Err(invalid);
        }
        Ok(())
    }
}
