//! Closed startup diagnostics shared by the main process owner and bounded background work.

use super::readiness;
use crate::managed::service_bootstrap::diagnostics;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Phase {
    Selection,
    InitialReadiness,
    Bootstrap,
    Carrier0,
    Carrier1,
    Carrier2,
    Carrier3,
    Catalog,
    Restart,
    Receipt,
    PromotedCatalog,
    ProviderAdvertisement,
    Discovery,
    CustodyRenewal,
    ProgramAdmission,
    CustodyMaterial,
    StreamTokenRevision,
    CarrierPeers,
    GatewayValidation,
    DiscoveryPreparation,
    ProviderObservation,
    AggregateObservation,
    FinalValidation,
    ValidatorStart,
    ValidatorListeners,
}
impl Phase {
    fn description(self) -> &'static str {
        match self {
            Self::ProgramAdmission => {
                "verifying the installed runtime and opening its control session"
            }
            Self::Selection => "retaining the original generated service selection",
            Self::InitialReadiness => "proving the original readiness transaction",
            Self::ValidatorStart => "starting the four owned validator processes",
            Self::ValidatorListeners => {
                "waiting for all four validators to adopt their reserved listeners"
            }
            Self::Bootstrap => "recovering and advancing the original native service bootstrap",
            Self::CustodyMaterial => "retaining current native custody material",
            Self::StreamTokenRevision => "preparing the current stream-token runtime revision",
            Self::Carrier0 => "confirming the original bootstrap carrier on validator 0",
            Self::Carrier1 => "confirming the original bootstrap carrier on validator 1",
            Self::Carrier2 => "confirming the original bootstrap carrier on validator 2",
            Self::Carrier3 => "confirming the original bootstrap carrier on validator 3",
            Self::CarrierPeers => {
                "confirming the original bootstrap carrier on all four validators"
            }
            Self::Catalog => "publishing the exact generated gateway catalog",
            Self::Restart => "restarting the owned validators with the retained service revision",
            Self::Receipt => "reproving the same readiness transaction after restart",
            Self::PromotedCatalog => "checking the exact promoted catalog after restart",
            Self::ProviderAdvertisement => "publishing the original provider advertisement",
            Self::Discovery => "authenticating current native provider and signer discovery",
            Self::GatewayValidation => "checking the owned gateways and their launch configuration",
            Self::DiscoveryPreparation => "checking the original provider plans and enrollments",
            Self::ProviderObservation => "checking each provider observation and its signed expiry",
            Self::AggregateObservation => "checking the combined provider observations",
            Self::FinalValidation => "revalidating the owned gateways after native discovery",
            Self::CustodyRenewal => "recovering and advancing the exact bounded custody renewal",
        }
    }
}

#[derive(Default)]
pub(super) struct Progress {
    phase: AtomicU8,
    pub(super) readiness: readiness::Progress,
    pub(super) bootstrap: std::sync::Arc<diagnostics::Progress>,
}
impl Progress {
    pub(super) fn enter(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::Release);
    }
    /// A separate diagnostic for overlapped work, starting at this exact activation phase.
    /// Later phases entered on either side never reach the other.
    pub(super) fn fork(&self) -> Self {
        let forked = Self::default();
        forked
            .phase
            .store(self.phase.load(Ordering::Acquire), Ordering::Release);
        forked
    }
    pub(super) fn phase(&self) -> Phase {
        match self.phase.load(Ordering::Acquire) {
            1 => Phase::InitialReadiness,
            2 => Phase::Bootstrap,
            3 => Phase::Carrier0,
            4 => Phase::Carrier1,
            5 => Phase::Carrier2,
            6 => Phase::Carrier3,
            7 => Phase::Catalog,
            8 => Phase::Restart,
            9 => Phase::Receipt,
            10 => Phase::PromotedCatalog,
            11 => Phase::ProviderAdvertisement,
            12 => Phase::Discovery,
            13 => Phase::CustodyRenewal,
            14 => Phase::ProgramAdmission,
            15 => Phase::CustodyMaterial,
            16 => Phase::StreamTokenRevision,
            17 => Phase::CarrierPeers,
            18 => Phase::GatewayValidation,
            19 => Phase::DiscoveryPreparation,
            20 => Phase::ProviderObservation,
            21 => Phase::AggregateObservation,
            22 => Phase::FinalValidation,
            23 => Phase::ValidatorStart,
            24 => Phase::ValidatorListeners,
            _ => Phase::Selection,
        }
    }
    pub(super) fn deadline(&self) -> Failure {
        // The owner can observe expiry before the bounded proof worker returns its
        // own error. Preserve the actual proof phase on both paths.
        if self.phase() == Phase::InitialReadiness
            && let Some(failure) = self.readiness.observed_deadline()
        {
            return Failure::Readiness(failure);
        }
        self.failure(Cause::Deadline)
    }
    pub(super) fn unconfirmed(&self) -> Failure {
        self.failure(Cause::Unconfirmed)
    }
    pub(super) fn cancelled(&self) -> Failure {
        self.failure(Cause::Cancelled)
    }
    fn failure(&self, cause: Cause) -> Failure {
        if self.phase() == Phase::Bootstrap
            && let Some(snapshot) = self.bootstrap.snapshot()
        {
            return Failure::BootstrapProgress { cause, snapshot };
        }
        Failure::Activation {
            phase: self.phase(),
            cause,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    Deadline,
    Cancelled,
    Unconfirmed,
}

/// No remote body or arbitrary error string can enter retained startup status.
#[allow(
    variant_size_differences,
    reason = "Closed bootstrap observations travel by value so a failure never allocates."
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Readiness(readiness::Failure),
    ObservationExpired,
    ValidatorExited {
        index: u8,
    },
    Bootstrap(crate::managed::ManagedBootstrapFailure),
    Activation {
        phase: Phase,
        cause: Cause,
    },
    BootstrapProgress {
        cause: Cause,
        snapshot: diagnostics::Snapshot,
    },
}
impl From<readiness::Failure> for Failure {
    fn from(value: readiness::Failure) -> Self {
        Self::Readiness(value)
    }
}
impl Failure {
    pub(super) fn message(self) -> String {
        match self {
            Self::Readiness(failure) => failure.message(),
            Self::Bootstrap(reason) => reason.to_string(),
            // The log name identifies the validator in every frontend's own numbering.
            Self::ValidatorExited { index } => {
                format!("a supervised validator exited; inspect its retained log peer{index}.log")
            }
            Self::ObservationExpired => "generated service readiness observation expired; fresh authenticated activation is required".into(),
            Self::BootstrapProgress { cause, snapshot } => {
                let prefix = Self::Activation { phase: Phase::Bootstrap, cause }.message();
                format!("{prefix}; bootstrap observations:{}", snapshot.message())
            }
            Self::Activation { phase, cause } => {
                let cause = match cause {
                    Cause::Deadline => "startup deadline expired",
                    Cause::Cancelled => "startup was cancelled",
                    Cause::Unconfirmed => "startup could not be confirmed",
                };
                format!("{cause} while {}", phase.description())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_deadline_carries_only_closed_observations() {
        let progress = Progress::default();
        progress.enter(Phase::Bootstrap);
        assert_eq!(
            progress.deadline(),
            Failure::Activation {
                phase: Phase::Bootstrap,
                cause: Cause::Deadline
            }
        );
        progress.bootstrap.parent_begin(true);
        progress
            .bootstrap
            .parent_finish::<()>(&Err(crate::managed::Error::Invalid(
                "private endpoint/key/body".into(),
            )));
        let failure = progress.deadline();
        assert!(matches!(
            failure,
            Failure::BootstrapProgress {
                cause: Cause::Deadline,
                ..
            }
        ));
        let message = failure.message();
        assert!(message.starts_with("startup deadline expired while recovering and advancing the original native service bootstrap"));
        assert!(message.contains(
            "parent=Advance/Parent,calls=1,attempts=1,outcome=Error,last_error=Some(Invalid)"
        ));
        assert!(!message.contains("private endpoint/key/body"));
        progress.enter(Phase::Catalog);
        assert_eq!(
            progress.deadline(),
            Failure::Activation {
                phase: Phase::Catalog,
                cause: Cause::Deadline
            }
        );
    }
}
