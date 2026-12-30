//! Finite source retries around completed local verification, before any submission.

use super::BuildError;
use crate::SourceSelection;
use iroha_sccp::light_client::SccpLcError;

/// The last original failure of a build-and-verify operation.
#[derive(Debug)]
pub enum VerifiedBuildError {
    /// Building from the selected source failed.
    Build(BuildError),
    /// Completed local verification rejected the built evidence.
    Verify(SccpLcError),
}
impl core::fmt::Display for VerifiedBuildError {
    fn fmt(&self, output: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Build(error) => write!(output, "building source evidence: {error}"),
            Self::Verify(error) => write!(output, "verifying source evidence: {error}"),
        }
    }
}
impl std::error::Error for VerifiedBuildError {}
impl VerifiedBuildError {
    /// Whether the sources failed to give usable evidence. Otherwise the light client's state
    /// or the verifier's policy refuses it.
    #[must_use]
    pub fn is_source_failure(&self) -> bool {
        match self {
            Self::Build(_) => true,
            Self::Verify(error) => error.is_invalid_source_data(),
        }
    }
}

/// Build and verify from each source selection of `source` in turn, starting at the current one,
/// until one attempt succeeds.
///
/// Each verification must start from the same original committed state and selected profile;
/// never reuse a replay mutated by a failed attempt. Only a failure that another source can
/// repair ([`BuildError::another_source_may_help`], or a typed invalid-source verification
/// error) is tried again, so one stale, lagging or lying endpoint does not decide the result.
/// This helper performs no signing or submission.
///
/// # Errors
/// Preserves the last build or verification failure; state, freshness, profile and physical
/// resource errors stop immediately.
pub fn build_verified<T>(
    source: &(impl SourceSelection + ?Sized),
    mut build: impl FnMut() -> Result<T, BuildError>,
    mut verify: impl FnMut(&T) -> Result<(), SccpLcError>,
) -> Result<T, VerifiedBuildError> {
    let (first, attempts) = (source.selection(), source.selections().max(1));
    let mut attempt = 1;
    loop {
        let (error, retry) = match build() {
            Ok(value) => match verify(&value) {
                Ok(()) => return Ok(value),
                Err(error) => (
                    VerifiedBuildError::Verify(error),
                    error.is_invalid_source_data(),
                ),
            },
            Err(error) => {
                let retry = error.another_source_may_help();
                (VerifiedBuildError::Build(error), retry)
            }
        };
        if !retry || attempt == attempts {
            return Err(error);
        }
        // The requests of this attempt moved the selection themselves.
        source.select(first + attempt);
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::bridge::SccpNetworkV1;
    use std::cell::{Cell, RefCell};

    /// A selection that records where each attempt started.
    struct Source {
        count: usize,
        at: Cell<usize>,
        started: RefCell<Vec<usize>>,
    }

    impl Source {
        fn new(count: usize, at: usize) -> Self {
            Self {
                count,
                at: Cell::new(at),
                started: RefCell::default(),
            }
        }

        fn start(&self) -> usize {
            self.started.borrow_mut().push(self.selection());
            self.selection()
        }
    }

    impl SourceSelection for Source {
        fn selections(&self) -> usize {
            self.count
        }
        fn selection(&self) -> usize {
            self.at.get() % self.count
        }
        fn select(&self, index: usize) {
            self.at.set(index);
        }
    }

    #[test]
    fn an_invalid_proof_is_rebuilt_elsewhere_and_unverified_data_never_returned() {
        let source = Source::new(2, 1);
        let result = build_verified(
            &source,
            || Ok(source.start()),
            |value| {
                if *value == 1 {
                    Err(SccpLcError::MalformedFrame("source"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.unwrap(), 0);
        assert_eq!(*source.started.borrow(), [1, 0]);
    }

    #[test]
    fn every_selection_has_one_turn_wherever_the_requests_moved_meanwhile() {
        // The requests of an attempt leave the selection at an endpoint that answered, past
        // one that discredited itself, or anywhere else.
        for moved in 0..4 {
            let source = Source::new(4, 3);
            let error = build_verified(
                &source,
                || {
                    source.start();
                    source.select(moved);
                    Ok(())
                },
                |()| Err(SccpLcError::MalformedFrame("source")),
            )
            .unwrap_err();
            assert!(error.is_source_failure());
            assert!(matches!(
                error,
                VerifiedBuildError::Verify(SccpLcError::MalformedFrame("source"))
            ));
            assert_eq!(*source.started.borrow(), [3, 0, 1, 2]);
        }
    }

    #[test]
    fn refusals_by_state_or_verifier_policy_are_final() {
        for refusal in [
            SccpLcError::Frozen(SccpNetworkV1::BscMainnet),
            SccpLcError::UnknownSigningSet { set_id: 1 },
        ] {
            let source = Source::new(3, 0);
            let result = build_verified(&source, || Ok(source.start()), |_| Err(refusal));
            let error = result.unwrap_err();
            assert!(!error.is_source_failure());
            assert!(matches!(error, VerifiedBuildError::Verify(actual) if actual == refusal));
            assert_eq!(*source.started.borrow(), [0]);
        }
    }

    #[test]
    fn build_failures_try_another_source_only_if_one_can_help() {
        let refused = || {
            BuildError::Rpc(crate::RpcError::JsonRpc {
                endpoint: "e".into(),
                code: -32000,
                message: "missing trie node".into(),
                data: None,
            })
        };
        let exhausted = || {
            BuildError::Rpc(crate::RpcError::Exhausted {
                failures: Vec::new(),
            })
        };
        let cases: [(&dyn Fn() -> BuildError, usize); 5] = [
            (&|| BuildError::Inconsistent("bad root".into()), 2),
            (&|| BuildError::NotServed("block 5".into()), 2),
            (&refused, 2),
            (&exhausted, 1),
            (&|| BuildError::Unavailable("no checkpoint".into()), 1),
        ];
        for (failure, builds) in cases {
            let source = Source::new(3, 0);
            let result = build_verified(
                &source,
                || match source.start() {
                    0 => Err(failure()),
                    selected => Ok(selected),
                },
                |_| Ok(()),
            );
            assert_eq!(result.is_ok(), builds == 2, "{}", failure());
            assert!(result.err().is_none_or(|error| error.is_source_failure()));
            assert_eq!(source.started.borrow().len(), builds);
        }
    }
}
