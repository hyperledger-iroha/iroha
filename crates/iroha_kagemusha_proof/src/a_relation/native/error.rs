//! The one failure classification shared by every native stage owner.

use core::fmt;

/// Native preparation, source or proof failure. No failure changes a monetary head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Original local checkpoint read refusal; no invalid-input or proof verdict completed.
    DecodeResource(norito::core::DecodeLocalRefusal),
    /// Explicit cancellation; no proof failure or burn verdict is produced.
    Cancelled,
    /// An installed key, descriptor, schema, parameter set or fixed policy differs.
    Artifact,
    /// An original shape, exact tape, canonical claim or source checkpoint differs.
    Input,
    /// A native proof, accumulator or complete decide failed verification.
    Proof,
    /// Installed circuit assignment or proof production failed.
    Prover,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "native stage: {self:?}")
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DecodeResource(original) => Some(original),
            _ => None,
        }
    }
}
impl From<iroha_pasta::Cancelled> for Error {
    fn from(_: iroha_pasta::Cancelled) -> Self {
        Self::Cancelled
    }
}

/// Give every other failure of one source its fixed class. A cancelled source
/// operation stays cancelled and never becomes a verdict on the proof.
macro_rules! classify {
    ($($source:ty => $class:ident),+ $(,)?) => {$(
        impl From<$source> for Error {
            fn from(error: $source) -> Self {
                if error.is_cancelled() {
                    Self::Cancelled
                } else {
                    Self::$class
                }
            }
        }
    )+};
}
classify!(
    iroha_plonk::keys::RebuildError => Artifact,
    iroha_plonk::keys::pk::artifact::Error => Artifact,
    iroha_plonk::VerifyError => Proof,
    iroha_plonk_recursion::Error => Proof,
    iroha_plonk_recursion::terminal::Error => Proof,
    iroha_plonk::ProverError => Prover,
);
impl From<norito::core::DecodeAttemptError> for Error {
    fn from(error: norito::core::DecodeAttemptError) -> Self {
        error
            .into_local_refusal()
            .map_or(Self::Input, Self::DecodeResource)
    }
}
impl Error {
    /// Whether the operation was cancelled instead of proving an invalid input.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_failure_keeps_its_class_and_cancellation_stays_cancellation() {
        assert_eq!(
            Error::from(iroha_plonk::ProverError::Cancelled),
            Error::Cancelled
        );
        assert_eq!(
            Error::from(iroha_plonk::VerifyError::Cancelled),
            Error::Cancelled
        );
        let folded = |error| Error::from(iroha_plonk_recursion::terminal::Error::Fold(error));
        assert_eq!(
            folded(iroha_plonk_recursion::Error::Cancelled),
            Error::Cancelled
        );
        assert_eq!(
            folded(iroha_plonk_recursion::Error::FoldEquation),
            Error::Proof
        );
        assert_eq!(
            Error::from(iroha_plonk_recursion::Error::FoldEquation),
            Error::Proof
        );
    }
}
