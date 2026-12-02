//! Member authorization under an explicitly selected ML-DSA-87 transaction definition.
//!
//! The selected definition specifies a fixed Norito member frame carried inside
//! each original signature byte field. Its kind is a single byte. Kind zero
//! carries the account algorithm's exact signature. Kind one carries a nonzero
//! little-endian u64 generation, the 2,592-byte FIPS 204 public key and the
//! 4,627-byte detached signature, in order. No padding or trailing bytes are admitted.
//! The existing transaction payload, membership, quorum and entrypoint identity
//! remain authoritative. State checks each verified binding against the active
//! definition and the original member's authorized enrollment.

use super::{
    MultisigSignature, SignedTransaction, TransactionBuilder, TransactionPayload,
    TransactionSignatureError,
};
use crate::{account::AccountController, runtime::definition::DefinitionId};
use core::num::NonZeroU64;
use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, mldsa87};

/// Root-wide execution service governing external transaction signatures and signer reservations.
pub const SERVICE_NAME: &str = "transaction_authorization_mldsa87_v1";
/// Immutable reference for this signing service's authorization, metering and revocation rules.
pub const SERVICE_CLOSURE: &[u8] = b"iroha.transaction_authorization.mldsa87.v1:external-only:original-member-enrollment:compare-and-set-generation:key-digest:kind0-classic:kind1-generation-key-signature:weighted-canonical-members:primary-first:exact-definition-marker:ordered-generation-check:selected-resource-reserve";
/// Exact signed metadata key for the immutable signing definition.
pub const DEFINITION_METADATA_KEY: &str = "iroha_transaction_authorization_definition";
/// FIPS 204 signature context dedicated to this authorization relation.
pub const SIGNING_CONTEXT: &[u8] = b"iroha:transaction:ml-dsa-87:authorization:v1";
/// Kind, generation, FIPS 204 key and FIPS 204 signature.
pub const ML_DSA_87_MEMBER_BYTES: usize =
    1 + 8 + mldsa87::PUBLIC_KEY_BYTES + mldsa87::SIGNATURE_BYTES;
const KEY_END: usize = 1 + 8 + mldsa87::PUBLIC_KEY_BYTES;

/// A selected authorization failed before it could be bound to enrolled State.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The exact required definition identity is absent, malformed or conflicting.
    #[error("missing or conflicting transaction authorization definition")]
    Definition,
    /// The typed member proof is malformed or has the wrong length.
    #[error("invalid selected member authorization frame")]
    Frame,
    /// A selected transaction contains only ordinary account signatures.
    #[error("at least one ML-DSA-87 authorization is required")]
    MissingMlDsa87,
    /// The selected root's ordinary algorithm policy denied a classic member.
    #[error("classic member algorithm is not admitted")]
    ClassicPolicy,
    /// An ordinary signature or key fails its exact admission relation.
    #[error("classic member signature failed: {0:?}")]
    Classic(iroha_crypto::SignatureVerificationError),
    /// An ML-DSA-87 signature, context, key or backend failed.
    #[error(transparent)]
    MlDsa87(#[from] mldsa87::VerificationError),
    /// An original transaction construction or controller requirement failed.
    #[error(transparent)]
    Transaction(#[from] TransactionSignatureError),
    /// A value required for the signed preimage could not be encoded.
    #[error(transparent)]
    Encoding(#[from] norito::Error),
    /// Creating the selected signature failed.
    #[cfg(feature = "pqc")]
    #[error(transparent)]
    Signing(#[from] iroha_crypto::Error),
}

/// Read the signed lowercase hexadecimal definition identifier without allocating.
///
/// # Errors
/// Rejects every other value in the dedicated field. Call this only when the
/// root selects an implementation that interprets this metadata key.
pub fn requested_definition(payload: &TransactionPayload) -> Result<Option<DefinitionId>, Error> {
    let Some(value) = payload.metadata.get(DEFINITION_METADATA_KEY) else {
        return Ok(None);
    };
    let bytes = value.get().as_bytes();
    let (Some(b'"'), Some(b'"')) = (bytes.first(), bytes.last()) else {
        return Err(Error::Definition);
    };
    if bytes.len() != 66 {
        return Err(Error::Definition);
    }
    let digits = &bytes[1..65];
    if !digits
        .iter()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return Err(Error::Definition);
    }
    let mut id = [0; 32];
    hex::decode_to_slice(digits, &mut id).map_err(|_| Error::Definition)?;
    Ok(Some(DefinitionId(id)))
}

/// The digest stored by an original account member's governed enrollment.
pub fn public_key_digest(key: mldsa87::PublicKey<'_>) -> Hash {
    Hash::new_from_chunks(&[
        b"iroha:transaction:ml-dsa-87:enrollment-key:v1\0",
        key.as_bytes(),
    ])
}

/// Fixed prehash for this exact definition, transaction, original controller
/// member, enrollment generation and enrolled public key. The FIPS 204 context
/// is [`SIGNING_CONTEXT`].
///
/// # Errors
/// Returns an error if the signer's original canonical identity cannot be encoded.
pub fn signing_hash(
    definition: DefinitionId,
    payload_hash: HashOf<TransactionPayload>,
    signer: &PublicKey,
    generation: NonZeroU64,
    public_key: mldsa87::PublicKey<'_>,
) -> Result<Hash, Error> {
    let member_hash = HashOf::try_new(signer)?;
    Ok(Hash::new_from_chunks(&[
        b"iroha:transaction:ml-dsa-87:signing:v1\0",
        &definition.0,
        payload_hash.as_ref(),
        member_hash.as_ref(),
        &generation.get().to_le_bytes(),
        public_key_digest(public_key).as_ref(),
    ]))
}

/// A participant whose ML-DSA-87 proof was checked against the exact signed payload.
#[derive(Clone, Copy, Debug)]
pub struct MemberBinding<'a> {
    /// Original account controller member identity.
    pub signer: &'a PublicKey,
    /// Exact enrollment generation.
    pub generation: NonZeroU64,
    /// The key that verified the participant's ML-DSA-87 signature.
    pub public_key: mldsa87::PublicKey<'a>,
}

/// The two canonical, explicitly tagged selected member authorization forms.
#[derive(Clone, Copy, Debug)]
pub enum AuthorizationProofRef<'a> {
    /// Original signer algorithm and ordinary signature bytes.
    Classic(&'a [u8]),
    /// Governed enrollment and its fixed-size signature.
    MlDsa87 {
        /// Exact enrollment generation.
        generation: NonZeroU64,
        /// Borrowed ML-DSA-87 key.
        public_key: mldsa87::PublicKey<'a>,
        /// Borrowed ML-DSA-87 detached signature.
        signature: mldsa87::Signature<'a>,
    },
}

impl<'a> AuthorizationProofRef<'a> {
    /// Borrow the member frame using the original signer's known algorithm geometry.
    ///
    /// # Errors
    /// Rejects unknown tags, zero generation, invalid geometry, padding and trailing bytes.
    pub fn decode(bytes: &'a [u8], classic: Algorithm) -> Result<Self, Error> {
        match bytes.split_first() {
            Some((0, proof)) if proof.len() == classic.signature_payload_len() => {
                Ok(Self::Classic(proof))
            }
            Some((1, _)) if bytes.len() == ML_DSA_87_MEMBER_BYTES => {
                let generation = NonZeroU64::new(u64::from_le_bytes(
                    bytes[1..9].try_into().map_err(|_| Error::Frame)?,
                ))
                .ok_or(Error::Frame)?;
                Ok(Self::MlDsa87 {
                    generation,
                    public_key: mldsa87::PublicKey::from_bytes(&bytes[9..KEY_END])?,
                    signature: mldsa87::Signature::from_bytes(&bytes[KEY_END..])?,
                })
            }
            _ => Err(Error::Frame),
        }
    }

    /// Produce the exact selected member frame for a previously validated value.
    ///
    /// # Errors
    /// Rejects an incorrect ordinary signature width before retaining bytes.
    pub fn encode(self, classic: Algorithm) -> Result<iroha_crypto::Signature, Error> {
        let mut bytes = Vec::new();
        match self {
            Self::Classic(proof) => {
                if proof.len() != classic.signature_payload_len() {
                    return Err(Error::Frame);
                }
                bytes.reserve_exact(1 + proof.len());
                bytes.push(0);
                bytes.extend_from_slice(proof);
            }
            Self::MlDsa87 {
                generation,
                public_key,
                signature,
            } => {
                bytes.reserve_exact(ML_DSA_87_MEMBER_BYTES);
                bytes.push(1);
                bytes.extend_from_slice(&generation.get().to_le_bytes());
                bytes.extend_from_slice(public_key.as_bytes());
                bytes.extend_from_slice(signature.as_bytes());
            }
        }
        Ok(iroha_crypto::Signature::from_owned_bytes(bytes))
    }
}

type Member<'a> = (&'a PublicKey, &'a iroha_crypto::Signature);

#[derive(Clone, Copy, Debug)]
struct Members<'a> {
    single: Option<Member<'a>>,
    bundle: &'a [MultisigSignature],
}
impl<'a> Members<'a> {
    fn iter(self) -> impl Iterator<Item = Member<'a>> {
        self.single
            .into_iter()
            .chain(self.bundle.iter().map(|e| (&e.signer, &*e.signature)))
    }

    fn for_transaction(tx: &'a SignedTransaction) -> Result<Self, Error> {
        let primary = tx.signature().payload();
        match (tx.authority().controller(), tx.multisig_signatures()) {
            (AccountController::Single(signer), None) => Ok(Self {
                single: Some((signer, primary)),
                bundle: &[],
            }),
            (AccountController::Single(_), Some(_)) => {
                Err(TransactionSignatureError::UnexpectedMultisigSignatures.into())
            }
            (AccountController::Multisig(_), None) => {
                Err(TransactionSignatureError::MissingMultisigSignatures.into())
            }
            (AccountController::Multisig(policy), Some(bundle)) => {
                let first = bundle
                    .signatures
                    .first()
                    .ok_or(TransactionSignatureError::NoSignatures)?;
                if bundle.signatures.len() > policy.members().len() || &*first.signature != primary
                {
                    return Err(Error::Frame);
                }
                bundle.validate_canonical()?;
                Ok(Self {
                    single: None,
                    bundle: &bundle.signatures,
                })
            }
        }
    }
}

/// Cryptographically checked member proofs. State still checks every returned
/// binding against the selected root's authorized enrollment.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedAuthorization<'a>(Members<'a>);
impl<'a> VerifiedAuthorization<'a> {
    /// Enumerate every ML-DSA-87 participant in original canonical member order.
    pub fn bindings(&self) -> impl Iterator<Item = MemberBinding<'a>> {
        self.0.iter().filter_map(|(signer, proof)| {
            let algorithm = signer.try_algorithm().expect("verified immutable signer");
            match AuthorizationProofRef::decode(proof.payload(), algorithm)
                .expect("verified immutable authorization")
            {
                AuthorizationProofRef::Classic(_) => None,
                AuthorizationProofRef::MlDsa87 {
                    generation,
                    public_key,
                    ..
                } => Some(MemberBinding {
                    signer,
                    generation,
                    public_key,
                }),
            }
        })
    }
}

/// Verify all member cryptography, original controller weights and canonical
/// ordering, using the caller's selected classic-algorithm admission policy.
///
/// # Errors
/// Returns the first failed signature, definition, frame, policy or membership check.
pub fn verify_authorization(
    transaction: &SignedTransaction,
    definition: DefinitionId,
    mut admits_classic: impl FnMut(Algorithm) -> bool,
) -> Result<VerifiedAuthorization<'_>, Error> {
    let payload = transaction.payload();
    if requested_definition(payload)? != Some(definition) {
        return Err(Error::Definition);
    }
    let members = Members::for_transaction(transaction)?;
    let mut collected = 0u32;
    let mut has_ml = false;
    // Check every length, original policy member and kind before hashing a
    // potentially large transaction or invoking a cryptographic backend.
    for (signer, proof) in members.iter() {
        if let AccountController::Multisig(policy) = transaction.authority().controller() {
            let weight = policy
                .member_weight(signer)
                .ok_or(TransactionSignatureError::UnknownMultisigSigner)?;
            collected = collected.saturating_add(u32::from(weight));
        }
        let algorithm = signer.try_algorithm().map_err(|_| Error::Frame)?;
        match AuthorizationProofRef::decode(proof.payload(), algorithm)? {
            AuthorizationProofRef::Classic(_) if !admits_classic(algorithm) => {
                return Err(Error::ClassicPolicy);
            }
            AuthorizationProofRef::Classic(_) => {}
            AuthorizationProofRef::MlDsa87 { .. } => has_ml = true,
        }
    }
    if !has_ml {
        return Err(Error::MissingMlDsa87);
    }
    if let AccountController::Multisig(policy) = transaction.authority().controller()
        && collected < u32::from(policy.threshold())
    {
        return Err(TransactionSignatureError::InsufficientMultisigWeight {
            collected,
            required: policy.threshold(),
        }
        .into());
    }
    payload
        .validate_fee_payment_intent()
        .map_err(|e| TransactionSignatureError::InvalidFeePaymentIntent(e.to_string()))?;
    let hash = HashOf::try_new(payload)?;
    for (signer, proof) in members.iter() {
        let algorithm = signer.try_algorithm().map_err(|_| Error::Frame)?;
        match AuthorizationProofRef::decode(proof.payload(), algorithm)? {
            AuthorizationProofRef::Classic(signature) => {
                iroha_crypto::verify_signature_bytes_borrowed(signature, signer, hash.as_ref())
                    .map_err(Error::Classic)?;
            }
            AuthorizationProofRef::MlDsa87 {
                generation,
                public_key,
                signature,
            } => {
                let message = signing_hash(definition, hash, signer, generation, public_key)?;
                public_key.verify(SIGNING_CONTEXT, message.as_ref(), signature)?;
            }
        }
    }
    Ok(VerifiedAuthorization(members))
}

/// A member's explicit signing method under the selected definition.
#[cfg(feature = "pqc")]
#[derive(Clone, Copy)]
pub enum SigningMember<'a> {
    /// Original member's classic signing key.
    Classic(&'a iroha_crypto::PrivateKey),
    /// Original member and its governed, generation-bound ML-DSA-87 credential.
    MlDsa87 {
        /// Original controller member.
        signer: &'a PublicKey,
        /// Exact enrollment generation.
        generation: NonZeroU64,
        /// ML-DSA-87 signing capability.
        key: &'a mldsa87::KeyPair,
    },
}

impl TransactionBuilder {
    /// Bind a transaction payload to the selected authorization definition.
    ///
    /// # Errors
    /// Rejects an existing conflicting or malformed marker.
    pub fn with_mldsa87_definition(mut self, definition: DefinitionId) -> Result<Self, Error> {
        if let Some(existing) = requested_definition(&self.payload)? {
            return if existing == definition {
                Ok(self)
            } else {
                Err(Error::Definition)
            };
        }
        self.payload.metadata.insert(
            DEFINITION_METADATA_KEY
                .parse()
                .expect("static metadata key"),
            definition.to_string().as_str(),
        );
        self.rebind_attachments();
        Ok(self)
    }

    /// Sign with the original controller's canonical single or multisig members.
    /// The receiving root still has to authorize every supplied enrollment and
    /// the classic signer algorithms.
    ///
    /// # Errors
    /// Rejects malformed payloads, preexisting signature bundles, wrong authorities,
    /// all-classic proofs, insufficient weight and signature failures.
    #[cfg(feature = "pqc")]
    pub fn sign_with_mldsa87_definition(
        self,
        definition: DefinitionId,
        signers: &[SigningMember<'_>],
    ) -> Result<SignedTransaction, Error> {
        let builder = self.with_mldsa87_definition(definition)?;
        builder.validate_payload_state()?;
        if builder.multisig_signatures.is_some() {
            return Err(Error::Frame);
        }
        let max = match builder.payload.authority.controller() {
            AccountController::Single(_) => 1,
            AccountController::Multisig(policy) => policy.members().len(),
        };
        if signers.is_empty() || signers.len() > max {
            return Err(Error::Frame);
        }
        if !signers
            .iter()
            .any(|m| matches!(m, SigningMember::MlDsa87 { .. }))
        {
            return Err(Error::MissingMlDsa87);
        }
        let hash = HashOf::try_new(&builder.payload)?;
        let mut entries = Vec::with_capacity(signers.len());
        for member in signers {
            let (identity, frame) = match *member {
                SigningMember::Classic(secret) => {
                    let original = PublicKey::from_private_key(secret)?;
                    let proof = iroha_crypto::Signature::try_new(secret, hash.as_ref())?;
                    let frame = AuthorizationProofRef::Classic(proof.payload())
                        .encode(original.try_algorithm().map_err(|_| Error::Frame)?)?;
                    (original, frame)
                }
                SigningMember::MlDsa87 {
                    signer,
                    generation,
                    key,
                } => {
                    let public_key = key.public_key();
                    let message = signing_hash(definition, hash, signer, generation, public_key)?;
                    let signed = key
                        .sign(SIGNING_CONTEXT, message.as_ref())
                        .map_err(|error| iroha_crypto::Error::Signing(error.to_string()))?;
                    let signature = mldsa87::Signature::from_bytes(signed.as_bytes())?;
                    let frame = AuthorizationProofRef::MlDsa87 {
                        generation,
                        public_key,
                        signature,
                    }
                    .encode(signer.try_algorithm().map_err(|_| Error::Frame)?)?;
                    (signer.clone(), frame)
                }
            };
            entries.push(MultisigSignature::new(
                identity,
                iroha_crypto::SignatureOf::from_signature(frame),
            ));
        }
        let bundle = super::MultisigSignatures::new(entries);
        bundle.validate_canonical()?;
        let first = bundle
            .signatures
            .first()
            .ok_or(TransactionSignatureError::NoSignatures)?;
        let primary = (*first.signature).clone();
        let tx = match builder.payload.authority.controller() {
            AccountController::Single(expected) => {
                if expected != &first.signer {
                    return Err(TransactionSignatureError::AuthorityKeyMismatch.into());
                }
                builder.build_with_signature(primary)
            }
            AccountController::Multisig(_) => builder
                .with_multisig_signatures(bundle)
                .build_with_signature(primary),
        };
        verify_authorization(&tx, definition, |_| true)?;
        Ok(tx)
    }
}

#[cfg(test)]
#[path = "mldsa87_tests.rs"]
mod tests;
