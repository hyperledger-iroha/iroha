//! Privacy ticket payloads used by the `SoraNet` anonymity layer.
//!
//! The types defined here mirror the specification captured in `specs/soranet/zk_ticket_plan.md`.
//! They intentionally keep the schema lean so Halo2 commitments can be layered on top without
//! frequent changes. The cryptographic proof plumbing (commitments, nullifier checks, Halo2
//! verification) lives in the host runtime and the `iroha_zkp_halo2` crate.
use super::Digest32;

use crate::account::{AccountId, SignerKeyError};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use iroha_crypto::{PrivateKey, PublicKey, Signature, SignatureOf};
use iroha_model_base::metadata::Metadata;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
const LEAF_TAG_BLINDED_CID: &[u8] = b"soranet.ticket.body.blinded_cid.v1";
const LEAF_TAG_SCOPE: &[u8] = b"soranet.ticket.body.scope.v1";
const LEAF_TAG_MAX_USES: &[u8] = b"soranet.ticket.body.max_uses.v1";
const LEAF_TAG_VALID_AFTER: &[u8] = b"soranet.ticket.body.valid_after.v1";
const LEAF_TAG_VALID_UNTIL: &[u8] = b"soranet.ticket.body.valid_until.v1";
const LEAF_TAG_ISSUER_ID: &[u8] = b"soranet.ticket.body.issuer_id.v1";
const LEAF_TAG_SALT_EPOCH: &[u8] = b"soranet.ticket.body.salt_epoch.v1";
const LEAF_TAG_POLICY_FLAGS: &[u8] = b"soranet.ticket.body.policy_flags.v1";
const LEAF_TAG_METADATA: &[u8] = b"soranet.ticket.body.metadata.v1";
const NODE_DOMAIN: &[u8] = b"soranet.ticket.body.node.v1";
/// Errors raised during ticket commitment verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TicketCommitmentError {
    /// Embedded commitment does not match the canonical Merkle commitment derived from the body.
    #[error("ticket commitment mismatch")]
    Mismatch {
        /// Commitment computed from the body fields.
        expected: Digest32,
        /// Commitment supplied within the envelope.
        actual: Digest32,
    },
}
/// Errors raised during ticket signature verification.
/// Detailed causes are owned out of line to keep the error compact on all targets.
#[derive(Debug, PartialEq, Eq)]
pub enum TicketSignatureError {
    /// The embedded ticket commitment does not match the body.
    Commitment(Box<TicketCommitmentError>),
    /// The carried issuer key does not bind `body.issuer_id`: the issuer is a
    /// multisig or protocol account, or the key is another account's
    /// (`specs/account_id_commitment.md` section 6.2). Reported before the
    /// signature is verified.
    IssuerKeyMismatch,
    /// The issuer signature is malformed or does not verify.
    Signature(Box<iroha_crypto::Error>),
}
impl core::fmt::Display for TicketSignatureError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Commitment(error) => core::fmt::Display::fmt(error, formatter),
            Self::IssuerKeyMismatch => {
                formatter.write_str("ticket issuer key does not match the issuer")
            }
            Self::Signature(error) => {
                write!(formatter, "ticket signature verification failed: {error}")
            }
        }
    }
}
impl std::error::Error for TicketSignatureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Commitment(error) => std::error::Error::source(error.as_ref()),
            Self::IssuerKeyMismatch => None,
            // Expose the owned crypto cause, not the Box introduced for compact storage.
            Self::Signature(error) => Some(error.as_ref()),
        }
    }
}
impl From<TicketCommitmentError> for TicketSignatureError {
    fn from(error: TicketCommitmentError) -> Self {
        Self::Commitment(Box::new(error))
    }
}
impl From<iroha_crypto::Error> for TicketSignatureError {
    fn from(error: iroha_crypto::Error) -> Self {
        Self::Signature(Box::new(error))
    }
}
/// Ticket capability scope.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "scope", content = "value")]
#[allow(clippy::exhaustive_enums)]
pub enum TicketScopeV1 {
    /// Ticket permits read-only access.
    Read,
    /// Ticket permits write operations (e.g., upload, mutate).
    Write,
    /// Ticket grants administrative operations (e.g., revoke, delegate).
    Admin,
}
/// Canonical ticket payload describing the blinded CID and policy window.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct TicketBodyV1 {
    /// Blinded content identifier protected by the `SoraNet` salt schedule.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub blinded_cid: Digest32,
    /// Capability scope granted to the holder.
    pub scope: TicketScopeV1,
    /// Maximum number of times the ticket may be redeemed.
    pub max_uses: u16,
    /// Timestamp (seconds since Unix epoch) after which the ticket becomes valid.
    pub valid_after: u64,
    /// Timestamp (seconds since Unix epoch) when the ticket expires.
    pub valid_until: u64,
    /// Issuer account authorised to mint tickets.
    pub issuer_id: AccountId,
    /// Salt epoch expected by relays (ties ticket to blinded CID derivation).
    pub salt_epoch: u32,
    /// Policy flags (bitfield) controlling optional behaviours (e.g., deterministic nonce).
    pub policy_flags: u32,
    /// Optional metadata surfaced to relays/gateways (audience, region, etc.).
    #[norito(default)]
    pub metadata: Metadata,
}
impl TicketBodyV1 {
    /// Compute the canonical BLAKE3 Merkle commitment for this ticket body.
    #[must_use]
    pub fn compute_commitment(&self) -> Digest32 {
        compute_ticket_commitment(self)
    }
}
/// Ticket envelope bundling the body, cryptographic commitment, proof, and signature.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
pub struct TicketEnvelopeV1 {
    /// Canonical ticket body.
    pub body: TicketBodyV1,
    /// Commitment over ticket fields (exact hash computed in host runtime).
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub commitment: Digest32,
    /// Halo2 proof bytes verifying the commitment/nullifier constraints.
    #[norito(json = "crate::json_helpers::base64_vec")]
    pub zk_proof: Vec<u8>,
    /// Issuer signature sealing the ticket body + commitment.
    pub signature: Signature,
    /// The issuer's key, carried after the signature and outside the signed
    /// bytes (`specs/account_id_commitment.md` section 6.2). Private: it is
    /// read only through [`Self::issuer_key`], which binds it to
    /// `body.issuer_id`.
    issuer_key: PublicKey,
    /// Nullifier used to detect replay; actual validation occurs host-side.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub nullifier: Digest32,
}
#[derive(Clone, Debug, PartialEq, Eq, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::ticket::TicketSignaturePayloadV1")]
struct TicketSignaturePayloadV1 {
    body: TicketBodyV1,
    commitment: Digest32,
}
impl<'a> norito::core::DecodeFromSlice<'a> for TicketBodyV1 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let mut cursor = bytes;
        let start_len = cursor.len();
        let value = Self::decode(&mut cursor)?;
        let consumed = start_len - cursor.len();
        Ok((value, consumed))
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for TicketEnvelopeV1 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let mut cursor = bytes;
        let start_len = cursor.len();
        let value = Self::decode(&mut cursor)?;
        let consumed = start_len - cursor.len();
        Ok((value, consumed))
    }
}
impl TicketEnvelopeV1 {
    /// Build and sign a ticket envelope with a commitment derived from `body`.
    ///
    /// # Errors
    ///
    /// Returns [`iroha_crypto::Error::Other`] when the body issuer does not match the signing key,
    /// or a signing error when the cryptographic backend rejects the private key.
    pub fn try_sign(
        body: TicketBodyV1,
        zk_proof: Vec<u8>,
        nullifier: Digest32,
        private_key: &PrivateKey,
    ) -> Result<Self, iroha_crypto::Error> {
        let issuer_public_key = PublicKey::from(private_key.clone());
        if body.issuer_id.bind_signer_key(&issuer_public_key).is_err() {
            return Err(iroha_crypto::Error::Other(
                "ticket issuer_id does not match signing private key".to_owned(),
            ));
        }
        let commitment = body.compute_commitment();
        let signature_payload = TicketSignaturePayloadV1 {
            body: body.clone(),
            commitment,
        };
        let signature = SignatureOf::try_new(private_key, &signature_payload)?.into();
        Ok(Self {
            body,
            commitment,
            zk_proof,
            signature,
            issuer_key: issuer_public_key,
            nullifier,
        })
    }
    /// Assemble an envelope from its parts, for a signature produced elsewhere.
    /// Nothing is checked here: [`Self::verify_signature`] checks the
    /// commitment, binds the key and verifies the signature, as for a decoded
    /// envelope.
    #[must_use]
    pub fn new(
        body: TicketBodyV1,
        commitment: Digest32,
        zk_proof: Vec<u8>,
        signature: Signature,
        issuer_key: PublicKey,
        nullifier: Digest32,
    ) -> Self {
        Self {
            body,
            commitment,
            zk_proof,
            signature,
            issuer_key,
            nullifier,
        }
    }
    /// Returns `true` if the ticket has expired relative to `timestamp`.
    #[must_use]
    pub fn is_expired(&self, timestamp: u64) -> bool {
        timestamp >= self.body.valid_until
    }
    /// Returns `true` if the ticket is not yet active at `timestamp`.
    #[must_use]
    pub fn is_not_yet_active(&self, timestamp: u64) -> bool {
        timestamp < self.body.valid_after
    }
    /// Returns a display hint describing the ticket scope.
    #[must_use]
    pub fn scope_label(&self) -> &'static str {
        match self.body.scope {
            TicketScopeV1::Read => "read",
            TicketScopeV1::Write => "write",
            TicketScopeV1::Admin => "admin",
        }
    }
    /// Verifies that the embedded commitment matches the canonical Merkle commitment over the body.
    ///
    /// This helper provides a lightweight host-side check that ensures the Halo2 proof payload can
    /// be validated against the ticket metadata without embedding the proving stack in the data
    /// model crate.
    ///
    /// # Errors
    ///
    /// Returns [`TicketCommitmentError::Mismatch`] when the commitment stored in the envelope does
    /// not match the value derived from the ticket body fields.
    pub fn verify_commitment(&self) -> Result<(), TicketCommitmentError> {
        let expected = self.body.compute_commitment();
        if expected == self.commitment {
            Ok(())
        } else {
            Err(TicketCommitmentError::Mismatch {
                expected,
                actual: self.commitment,
            })
        }
    }
    /// Returns `true` when the commitment embedded in the envelope is missing or does not match the
    /// canonical commitment derived from the body.
    #[must_use]
    pub fn commitment_is_placeholder(&self) -> bool {
        self.verify_commitment().is_err()
    }
    /// Verifies the issuer signature over the canonical body plus commitment payload, in the
    /// order of `specs/account_id_commitment.md` section 6.2: the commitment, the issuer's class
    /// and the carried key's binding, then the signature.
    ///
    /// # Errors
    ///
    /// Returns [`TicketSignatureError`] when the commitment is stale, the carried issuer key does
    /// not bind the issuer, the signature payload is malformed, or signature verification fails.
    pub fn verify_signature(&self) -> Result<(), TicketSignatureError> {
        self.verify_commitment()?;
        let issuer_public_key = self
            .issuer_key()
            .map_err(|_| TicketSignatureError::IssuerKeyMismatch)?;
        let signature =
            super::signature_for_public_key_algorithm(issuer_public_key, &self.signature)?;
        SignatureOf::<TicketSignaturePayloadV1>::from_signature(signature)
            .verify(issuer_public_key, &self.signature_payload())
            .map_err(TicketSignatureError::from)
    }
    /// The carried issuer key, once it binds `body.issuer_id` as
    /// `AccountId::new(issuer_key) == body.issuer_id`
    /// (`specs/account_id_commitment.md` section 6.2). The class is checked
    /// first.
    ///
    /// After the commitment check a verifier maps both errors to
    /// [`TicketSignatureError::IssuerKeyMismatch`] before it verifies the
    /// signature.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol issuer, and
    /// [`SignerKeyError::KeyMismatch`] for a key that is not the issuer's.
    pub fn issuer_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.body.issuer_id.bind_signer_key(&self.issuer_key)
    }
    fn signature_payload(&self) -> TicketSignaturePayloadV1 {
        TicketSignaturePayloadV1 {
            body: self.body.clone(),
            commitment: self.commitment,
        }
    }
}
fn compute_ticket_commitment(body: &TicketBodyV1) -> Digest32 {
    let mut leaves = Vec::with_capacity(9);
    leaves.push(hash_leaf(LEAF_TAG_BLINDED_CID, body.blinded_cid.as_slice()));
    let scope_bytes = body.scope.encode();
    leaves.push(hash_leaf(LEAF_TAG_SCOPE, scope_bytes.as_slice()));
    let max_uses_bytes = body.max_uses.to_le_bytes();
    leaves.push(hash_leaf(LEAF_TAG_MAX_USES, &max_uses_bytes));
    let valid_after_bytes = body.valid_after.to_le_bytes();
    leaves.push(hash_leaf(LEAF_TAG_VALID_AFTER, &valid_after_bytes));
    let valid_until_bytes = body.valid_until.to_le_bytes();
    leaves.push(hash_leaf(LEAF_TAG_VALID_UNTIL, &valid_until_bytes));
    let issuer_bytes = body.issuer_id.encode();
    leaves.push(hash_leaf(LEAF_TAG_ISSUER_ID, issuer_bytes.as_slice()));
    let salt_epoch_bytes = body.salt_epoch.to_le_bytes();
    leaves.push(hash_leaf(LEAF_TAG_SALT_EPOCH, &salt_epoch_bytes));
    let policy_flags_bytes = body.policy_flags.to_le_bytes();
    leaves.push(hash_leaf(LEAF_TAG_POLICY_FLAGS, &policy_flags_bytes));
    let metadata_bytes = body.metadata.encode();
    leaves.push(hash_leaf(LEAF_TAG_METADATA, metadata_bytes.as_slice()));
    merkle_root(leaves)
}
fn hash_leaf(domain: &[u8], value: &[u8]) -> Digest32 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    let len = u32::try_from(value.len()).expect("ticket leaf exceeds u32 length");
    hasher.update(&len.to_le_bytes());
    hasher.update(value);
    finalize_hash(&hasher)
}
fn hash_node(left: &Digest32, right: &Digest32) -> Digest32 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(NODE_DOMAIN);
    hasher.update(left);
    hasher.update(right);
    finalize_hash(&hasher)
}
fn merkle_root(mut leaves: Vec<Digest32>) -> Digest32 {
    debug_assert!(!leaves.is_empty());
    while leaves.len() > 1 {
        let mut next = Vec::with_capacity(leaves.len().div_ceil(2));
        for chunk in leaves.chunks(2) {
            let combined = match chunk {
                [left, right] => hash_node(left, right),
                [single] => hash_node(single, single),
                _ => unreachable!("chunks() never yields empty slice"),
            };
            next.push(combined);
        }
        leaves = next;
    }
    leaves[0]
}
fn finalize_hash(hasher: &blake3::Hasher) -> Digest32 {
    let mut out = [0_u8; 32];
    let clone = hasher.clone();
    out.copy_from_slice(clone.finalize().as_bytes());
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_model_base::domain::DomainId;
    use norito::codec::{Decode, Encode};
    const SMALL_ORDER_ED25519_R: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_R: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    fn sample_issuer_keypair() -> KeyPair {
        KeyPair::try_from_seed(vec![0xA5; 32], Algorithm::Ed25519)
            .expect("derive checked Soranet ticket fixture issuer keypair")
    }
    fn sample_body() -> TicketBodyV1 {
        let _domain = DomainId::try_new("wonderland", "universal").expect("static domain is valid");
        let issuer_key = sample_issuer_keypair();
        let issuer_id = AccountId::new(issuer_key.public_key().clone());
        TicketBodyV1 {
            blinded_cid: [0xBA; 32],
            scope: TicketScopeV1::Read,
            max_uses: 3,
            valid_after: 10,
            valid_until: 20,
            issuer_id,
            salt_epoch: 42,
            policy_flags: 0,
            metadata: Metadata::default(),
        }
    }
    #[test]
    fn ticket_envelope_roundtrip() {
        let envelope = sample_envelope();
        let bytes = envelope.encode();
        let decoded =
            TicketEnvelopeV1::decode(&mut bytes.as_slice()).expect("decode ticket envelope");
        assert_eq!(envelope, decoded);
    }
    fn sample_envelope() -> TicketEnvelopeV1 {
        let body = sample_body();
        let commitment = body.compute_commitment();
        TicketEnvelopeV1 {
            body,
            commitment,
            zk_proof: Vec::new(),
            signature: Signature::try_from_bytes(&[0x42u8; 64])
                .expect("nonzero ticket signature fixture"),
            issuer_key: sample_issuer_keypair().public_key().clone(),
            nullifier: [0u8; 32],
        }
    }
    fn signed_sample_envelope() -> TicketEnvelopeV1 {
        let issuer_key = sample_issuer_keypair();
        TicketEnvelopeV1::try_sign(
            sample_body(),
            Vec::new(),
            [0u8; 32],
            issuer_key.private_key(),
        )
        .expect("sign checked SoraNet ticket envelope")
    }
    fn signature_with_malformed_ed25519_r(
        signature: &Signature,
        replacement_r: &[u8; 32],
    ) -> Signature {
        let mut payload = signature.payload().to_vec();
        payload[..replacement_r.len()].copy_from_slice(replacement_r);
        Signature::from_bytes(&payload)
    }
    fn other_issuer_keypair() -> KeyPair {
        KeyPair::try_from_seed(vec![0xA6; 32], Algorithm::Ed25519)
            .expect("derive checked second issuer keypair")
    }
    fn multisig_issuer() -> AccountId {
        AccountId::new_multisig(
            crate::account::MultisigPolicy::new(
                1,
                vec![
                    crate::account::MultisigMember::new(
                        sample_issuer_keypair().public_key().clone(),
                        1,
                    )
                    .expect("member"),
                    crate::account::MultisigMember::new(
                        other_issuer_keypair().public_key().clone(),
                        1,
                    )
                    .expect("member"),
                ],
            )
            .expect("policy"),
        )
    }
    /// The forgery input: an envelope naming the sample issuer, carrying and
    /// signed by another key over the unchanged signed bytes.
    fn forged_envelope() -> TicketEnvelopeV1 {
        let forger = other_issuer_keypair();
        let body = sample_body();
        let commitment = body.compute_commitment();
        let signature = SignatureOf::try_new(
            forger.private_key(),
            &TicketSignaturePayloadV1 {
                body: body.clone(),
                commitment,
            },
        )
        .expect("the forger signs")
        .into();
        TicketEnvelopeV1::new(
            body,
            commitment,
            Vec::new(),
            signature,
            forger.public_key().clone(),
            [0u8; 32],
        )
    }
    #[test]
    fn ticket_envelope_carries_the_issuer_key_right_after_the_signature() {
        #[derive(Encode)]
        struct ExpectedLayout {
            body: TicketBodyV1,
            commitment: Digest32,
            zk_proof: Vec<u8>,
            signature: Signature,
            issuer_key: PublicKey,
            nullifier: Digest32,
        }
        let envelope = signed_sample_envelope();
        let expected = ExpectedLayout {
            body: envelope.body.clone(),
            commitment: envelope.commitment,
            zk_proof: envelope.zk_proof.clone(),
            signature: envelope.signature.clone(),
            issuer_key: sample_issuer_keypair().public_key().clone(),
            nullifier: envelope.nullifier,
        };
        assert_eq!(envelope.encode(), expected.encode());
        let text = norito::json::to_json(&envelope).expect("ticket envelope JSON");
        let at = |member: &str| {
            text.find(&format!("\"{member}\""))
                .unwrap_or_else(|| panic!("ticket envelope JSON lacks `{member}`"))
        };
        assert!(at("signature") < at("issuer_key") && at("issuer_key") < at("nullifier"));
    }
    #[test]
    fn try_sign_keeps_the_signed_bytes_and_carries_the_bound_key() {
        let envelope = signed_sample_envelope();
        let payload = TicketSignaturePayloadV1 {
            body: envelope.body.clone(),
            commitment: envelope.commitment,
        };
        // The signed bytes are the body and commitment, without the key.
        let expected: Signature =
            SignatureOf::try_new(sample_issuer_keypair().private_key(), &payload)
                .expect("sign the unchanged payload")
                .into();
        assert_eq!(envelope.signature, expected);
        assert_eq!(
            envelope.issuer_key(),
            Ok(sample_issuer_keypair().public_key())
        );
        assert_eq!(envelope.verify_signature(), Ok(()));
    }
    #[test]
    fn issuer_key_binds_the_carried_key_to_the_issuer() {
        let forged = forged_envelope();
        assert_eq!(forged.issuer_key(), Err(SignerKeyError::KeyMismatch));
        let mut multisig = signed_sample_envelope();
        multisig.body.issuer_id = multisig_issuer();
        assert_eq!(
            multisig.issuer_key(),
            Err(SignerKeyError::NotSingleKey(
                crate::account::AccountClass::Multisig
            ))
        );
    }
    #[test]
    fn verify_signature_refuses_a_key_that_does_not_bind_the_issuer() {
        // The forger's signature is valid under the carried key, so only the
        // binding refuses the envelope.
        let forged = forged_envelope();
        assert_eq!(
            forged.verify_commitment(),
            Ok(()),
            "the forgery passes the commitment check"
        );
        assert_eq!(
            forged.verify_signature(),
            Err(TicketSignatureError::IssuerKeyMismatch)
        );
        // A multisig issuer is refused by its class with the same error.
        let mut multisig = signed_sample_envelope();
        multisig.body.issuer_id = multisig_issuer();
        multisig.commitment = multisig.body.compute_commitment();
        assert_eq!(
            multisig.verify_signature(),
            Err(TicketSignatureError::IssuerKeyMismatch)
        );
    }
    #[test]
    fn verify_signature_checks_the_commitment_then_the_binding_then_the_signature() {
        // The binding is reported before the signature: a mismatched key with
        // a signature that verifies under no key.
        let mut unsigned = forged_envelope();
        unsigned.signature = Signature::from_bytes(&[0u8; 64]);
        assert_eq!(
            unsigned.verify_signature(),
            Err(TicketSignatureError::IssuerKeyMismatch)
        );
        // The commitment is reported before the binding.
        let mut stale = forged_envelope();
        stale.body.max_uses += 1;
        assert!(matches!(
            stale.verify_signature(),
            Err(TicketSignatureError::Commitment(_))
        ));
    }
    #[test]
    fn issuer_key_mismatch_reads_as_a_binding_failure() {
        let error = TicketSignatureError::IssuerKeyMismatch;
        assert_eq!(
            error.to_string(),
            "ticket issuer key does not match the issuer"
        );
        assert!(std::error::Error::source(&error).is_none());
    }
    #[test]
    fn ticket_envelope_decoders_and_encoders_agree_and_require_the_issuer_key() {
        let envelope = signed_sample_envelope();
        let bytes = envelope.encode();
        assert_eq!(
            TicketEnvelopeV1::decode(&mut bytes.as_slice()).expect("decode ticket envelope"),
            envelope
        );
        let (sliced, used) =
            <TicketEnvelopeV1 as norito::core::DecodeFromSlice>::decode_from_slice(&bytes)
                .expect("slice-decode ticket envelope");
        assert_eq!((sliced, used), (envelope.clone(), bytes.len()));
        for cut in 0..bytes.len() {
            assert!(
                TicketEnvelopeV1::decode(&mut &bytes[..cut]).is_err(),
                "an envelope cut at byte {cut} decodes"
            );
        }
        let value = norito::json::to_value(&envelope).expect("ticket envelope JSON");
        assert_eq!(
            norito::json::from_value::<TicketEnvelopeV1>(value.clone()).unwrap(),
            envelope
        );
        let mut missing = value;
        missing
            .as_object_mut()
            .expect("ticket envelope JSON object")
            .remove("issuer_key");
        assert!(norito::json::from_value::<TicketEnvelopeV1>(missing).is_err());
    }
    #[test]
    fn detects_expiration_boundaries() {
        let ticket = sample_envelope();
        assert!(!ticket.is_expired(19));
        assert!(ticket.is_expired(20));
        assert!(ticket.is_expired(25));
    }
    #[test]
    fn detects_activation_window() {
        let ticket = sample_envelope();
        assert!(ticket.is_not_yet_active(5));
        assert!(!ticket.is_not_yet_active(10));
        assert!(!ticket.is_not_yet_active(15));
    }
    #[test]
    fn scope_labels_match_variants() {
        let mut ticket = sample_envelope();
        assert_eq!(ticket.scope_label(), "read");
        ticket.body.scope = TicketScopeV1::Write;
        assert_eq!(ticket.scope_label(), "write");
        ticket.body.scope = TicketScopeV1::Admin;
        assert_eq!(ticket.scope_label(), "admin");
    }
    #[test]
    fn commitment_verification_succeeds_for_matching_body() {
        let mut ticket = sample_envelope();
        assert_eq!(ticket.verify_commitment(), Ok(()));
        assert!(!ticket.commitment_is_placeholder());
        ticket.commitment[0] ^= 0xFF;
        assert!(ticket.verify_commitment().is_err());
        assert!(ticket.commitment_is_placeholder());
    }
    #[test]
    fn commitment_changes_with_body_mutation() {
        let body = sample_body();
        let commitment = body.compute_commitment();
        assert_ne!(commitment, [0u8; 32]);
        let mut tweaked = body.clone();
        tweaked.max_uses += 1;
        assert_ne!(tweaked.compute_commitment(), commitment);
    }
    #[test]
    fn ticket_signature_verifies_body_and_commitment() {
        signed_sample_envelope()
            .verify_signature()
            .expect("checked ticket signature verifies");
    }
    #[test]
    fn ticket_signature_rejects_stale_commitment() {
        let mut ticket = signed_sample_envelope();
        ticket.body.max_uses += 1;
        let expected = ticket.body.compute_commitment();
        let actual = ticket.commitment;
        assert!(matches!(
            ticket.verify_signature(),
            Err(TicketSignatureError::Commitment(error))
                if *error == (TicketCommitmentError::Mismatch { expected, actual })
        ));
    }
    #[test]
    fn ticket_try_sign_rejects_issuer_private_key_mismatch() {
        let wrong_key = KeyPair::try_from_seed(vec![0xA6; 32], Algorithm::Ed25519)
            .expect("derive checked alternate ticket keypair");
        let err = TicketEnvelopeV1::try_sign(
            sample_body(),
            Vec::new(),
            [0u8; 32],
            wrong_key.private_key(),
        )
        .expect_err("issuer mismatch must reject before signing");
        assert!(matches!(
            err,
            iroha_crypto::Error::Other(ref message)
                if message == "ticket issuer_id does not match signing private key"
        ));
        // A multisig issuer has no single signing key, even for a member's key.
        let mut body = sample_body();
        body.issuer_id = AccountId::new_multisig(
            crate::account::MultisigPolicy::new(
                1,
                vec![
                    crate::account::MultisigMember::new(
                        sample_issuer_keypair().public_key().clone(),
                        1,
                    )
                    .expect("member"),
                ],
            )
            .expect("policy"),
        );
        let err = TicketEnvelopeV1::try_sign(
            body,
            Vec::new(),
            [0u8; 32],
            sample_issuer_keypair().private_key(),
        )
        .expect_err("a multisig issuer must reject before signing");
        assert!(matches!(
            err,
            iroha_crypto::Error::Other(ref message)
                if message == "ticket issuer_id does not match signing private key"
        ));
    }
    #[test]
    fn ticket_signature_rejects_all_zero_signature_material() {
        let mut ticket = signed_sample_envelope();
        ticket.signature = Signature::from_bytes(&[0u8; 64]);
        assert!(matches!(
            ticket.verify_signature(),
            Err(TicketSignatureError::Signature(_))
        ));
    }
    #[test]
    fn ticket_signature_rejects_malformed_ed25519_signature_r() {
        let valid_signature = signed_sample_envelope().signature;
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_ED25519_R),
            ("noncanonical", NONCANONICAL_ED25519_R),
        ] {
            let mut ticket = signed_sample_envelope();
            ticket.signature = signature_with_malformed_ed25519_r(&valid_signature, &replacement_r);
            assert!(
                matches!(
                    ticket.verify_signature(),
                    Err(TicketSignatureError::Signature(error))
                        if *error == iroha_crypto::Error::BadSignature
                ),
                "{label} ticket signature R must fail Ed25519 admission"
            );
        }
    }
}

#[cfg(test)]
mod captured_ticket_schema_tests;
