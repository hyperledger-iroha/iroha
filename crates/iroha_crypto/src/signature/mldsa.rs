//! Borrowed ML-DSA envelopes with the existing native verification relation.

use crate::{Error, ML_DSA_65_PUBLIC_KEY_BYTES, error::ParseError};

#[cfg(not(feature = "pqc"))]
use crate::{Algorithm, CryptoOperation, UnsupportedImplementation};

/// Fixed key-validation diagnostics; ordinary API adapters retain their exact text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyRejection {
    Length,
    AllZero,
}
impl KeyRejection {
    pub(crate) fn into_parse_error(self) -> ParseError {
        ParseError::Invalid(
            match self {
                Self::Length => "invalid ML-DSA public key length",
                Self::AllZero => "invalid ML-DSA public key: all-zero material",
            }
            .to_owned(),
        )
    }
}

/// Fixed verification rejection; no allocation is needed to retain a rejection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    Key(KeyRejection),
    #[cfg(any(feature = "pqc", test))]
    Signature,
    #[cfg(not(feature = "pqc"))]
    UnsupportedImplementation(UnsupportedImplementation),
}
impl Rejection {
    pub(crate) fn into_error(self) -> Error {
        match self {
            Self::Key(reason) => Error::Parse(reason.into_parse_error()),
            #[cfg(any(feature = "pqc", test))]
            Self::Signature => Error::BadSignature,
            #[cfg(not(feature = "pqc"))]
            Self::UnsupportedImplementation(original) => Error::UnsupportedImplementation(original),
        }
    }
}

pub(crate) fn validate_public_key(bytes: &[u8]) -> Result<(), KeyRejection> {
    if bytes.len() != ML_DSA_65_PUBLIC_KEY_BYTES {
        return Err(KeyRejection::Length);
    }
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(KeyRejection::AllZero);
    }
    Ok(())
}

/// Check the public key before the signature, preserving ordinary API precedence.
/// One-shot verification streams the public matrix into fixed-size polynomial buffers.
pub(crate) fn verify(key: &[u8], signature: &[u8], message: &[u8]) -> Result<(), Rejection> {
    verify_with_context(key, &[], signature, message)
}

pub(crate) fn verify_with_context(
    key: &[u8],
    context: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), Rejection> {
    validate_public_key(key).map_err(Rejection::Key)?;
    #[cfg(feature = "pqc")]
    {
        if signature.len() != crate::ML_DSA_65_SIGNATURE_BYTES
            || signature.iter().all(|byte| *byte == 0)
        {
            return Err(Rejection::Signature);
        }
        if context.is_empty() {
            crate::verify_mldsa65_detached(signature, message, key)
                .map_err(|_| Rejection::Signature)
        } else {
            soranet_pq::verify_mldsa(
                soranet_pq::MlDsaSuite::MlDsa65,
                key,
                context,
                message,
                signature,
            )
            .map_err(|_| Rejection::Signature)
        }
    }
    #[cfg(not(feature = "pqc"))]
    {
        let _ = (context, signature, message);
        Err(Rejection::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm: Algorithm::MlDsa,
                operation: CryptoOperation::VerifySignature,
            },
        ))
    }
}

#[cfg(test)]
#[path = "mldsa_tests.rs"]
mod tests;
