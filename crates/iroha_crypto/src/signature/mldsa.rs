//! Borrowed ML-DSA envelopes with the existing native verification relation.

use crate::{Algorithm, Error, error::ParseError};

#[cfg(not(feature = "pqc"))]
use crate::{CryptoOperation, UnsupportedImplementation};

/// The FIPS 204 parameter sets with distinct Iroha key identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Parameters {
    Dsa65,
    Dsa87,
}
impl Parameters {
    pub(crate) const fn for_algorithm(algorithm: Algorithm) -> Option<Self> {
        match algorithm {
            Algorithm::MlDsa => Some(Self::Dsa65),
            Algorithm::MlDsa87 => Some(Self::Dsa87),
            _ => None,
        }
    }

    pub(crate) const fn algorithm(self) -> Algorithm {
        match self {
            Self::Dsa65 => Algorithm::MlDsa,
            Self::Dsa87 => Algorithm::MlDsa87,
        }
    }
    #[cfg(feature = "pqc")]
    pub(crate) const fn backend(self) -> soranet_pq::MlDsaSuite {
        match self {
            Self::Dsa65 => soranet_pq::MlDsaSuite::MlDsa65,
            Self::Dsa87 => soranet_pq::MlDsaSuite::MlDsa87,
        }
    }
}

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

pub(crate) fn validate_public_key(
    parameters: Parameters,
    bytes: &[u8],
) -> Result<(), KeyRejection> {
    let expected = match parameters {
        Parameters::Dsa65 => crate::ML_DSA_65_PUBLIC_KEY_BYTES,
        Parameters::Dsa87 => crate::ML_DSA_87_PUBLIC_KEY_BYTES,
    };
    if bytes.len() != expected {
        return Err(KeyRejection::Length);
    }
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(KeyRejection::AllZero);
    }
    Ok(())
}

/// Check the public key before the signature, preserving ordinary API precedence.
/// One-shot verification streams the public matrix into fixed-size polynomial buffers.
pub(crate) fn verify(
    parameters: Parameters,
    key: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), Rejection> {
    verify_with_context(parameters, key, &[], signature, message)
}

pub(crate) fn verify_with_context(
    parameters: Parameters,
    key: &[u8],
    context: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), Rejection> {
    validate_public_key(parameters, key).map_err(Rejection::Key)?;
    #[cfg(feature = "pqc")]
    {
        if signature.len() != parameters.algorithm().signature_payload_len()
            || signature.iter().all(|byte| *byte == 0)
        {
            return Err(Rejection::Signature);
        }
        match parameters {
            Parameters::Dsa65 if context.is_empty() => {
                crate::verify_mldsa65_detached(signature, message, key)
                    .map_err(|_| Rejection::Signature)
            }
            _ => soranet_pq::verify_mldsa(parameters.backend(), key, context, message, signature)
                .map_err(|_| Rejection::Signature),
        }
    }
    #[cfg(not(feature = "pqc"))]
    {
        let _ = (context, signature, message);
        Err(Rejection::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm: parameters.algorithm(),
                operation: CryptoOperation::VerifySignature,
            },
        ))
    }
}

#[cfg(test)]
#[path = "mldsa_tests.rs"]
mod tests;
