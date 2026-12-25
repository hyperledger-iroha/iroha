//! Fail-closed Rust client surface for atomic private settlement Torii routes.
//!
//! Account-authenticated operations use the client's transaction authority.
//! Committee and auditor operations require an explicitly supplied role key so
//! consensus, auditor, and ordinary operator identities never share implicit
//! client state.

use super::*;

pub(super) mod admission;
pub use admission::PrivateSettlementAdmissionError;
pub mod finality_custody;
mod leg_fanout;
mod operation;
mod priced;
pub use priced::{PrivateSwapHttpError, PrivateSwapQuorumPatienceV1, PrivateSwapQuorumV1};
#[cfg(feature = "test-network-private-settlement-evidence")]
mod test_network_balances;
mod verified;
mod verified_abort;
mod verified_outcome;
pub use finality_custody::{
    FilePrivateSettlementFinality, MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES,
    PrivateSettlementFinalityStorageError,
};
pub use operation::{
    PrivateSettlementError, PrivateSettlementLegEvidence, PrivateSettlementOperation,
    PrivateSettlementRecovery, PrivateSettlementRequest, PrivateSettlementResult,
    PrivateSettlementRunOptions,
};
pub use verified::{PrivateSettlementReceiptError, VerifiedPrivateSettlementReceipt};
pub use verified_abort::VerifiedPrivateSettlementAbort;
pub use verified_outcome::VerifiedPrivateSettlementOutcome;

use iroha_data_model::{
    isi::private_settlement::{
        AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
        RegisterAtomicPrivateSettlementPrepareV1,
    },
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, AtomicPrivateSettlementV1,
        PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAuthorityCatalogV1, PrivateSettlementAvailabilityShareV1,
        PrivateSettlementCommitBundleV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementDeltaV1, PrivateSettlementLegReceiptV1, PrivateSettlementPhaseBodyV1,
        PrivateSettlementPhaseCertificateV1, PrivateSettlementPhaseV1,
        PrivateSettlementPhaseVoteV1, PrivateSettlementPrepareBarrierV1,
        PrivateSettlementProvisionalLegMaterialV1, PrivateSettlementQuorumSignatureV1,
        PrivateSettlementSidecarAvailabilityBodyV1, PrivateSettlementSidecarAvailabilityV1,
        validate_private_settlement_authority_cryptography_v1,
    },
    transaction::Executable,
};
use iroha_model_base::peer::PeerId;
use iroha_torii_shared::private_settlement_api::{
    PrivateSettlementAuditApprovalRequestV1, PrivateSettlementAuditApprovalResponseV1,
    PrivateSettlementAuditorCapsuleRequestV1, PrivateSettlementAuditorCapsuleResponseV1,
    PrivateSettlementAvailabilityShareRequestV1, PrivateSettlementAvailabilityShareResponseV1,
    PrivateSettlementBundleReceiptResponseV1, PrivateSettlementBundleStatusResponseV1,
    PrivateSettlementBundleSubmitRequestV1, PrivateSettlementBundleSubmitResponseV1,
    PrivateSettlementCommitVoteRequestV1, PrivateSettlementCommitteeProofResponseV1,
    PrivateSettlementLegStatusResponseV1, PrivateSettlementLegUploadRequestV1,
    PrivateSettlementLegUploadResponseV1, PrivateSettlementLifecycleDtoV1,
    PrivateSettlementPhaseCertificateRequestV1, PrivateSettlementPhaseCertificateResponseV1,
    PrivateSettlementPhaseCertificatesResponseV1, PrivateSettlementPhaseVoteResponseV1,
    PrivateSettlementPrepareVoteRequestV1, PrivateSettlementRetainedCapsuleRequestV1,
    PrivateSettlementRetainedCapsuleResponseV1, PrivateSettlementRetainedProofRequestV1,
    PrivateSettlementRetainedProofResponseV1,
    validate_private_settlement_audit_approval_response_v1,
    validate_private_settlement_auditor_capsule_response_v1,
    validate_private_settlement_auditor_identity_v1,
    validate_private_settlement_committee_proof_response_v1,
    validate_private_settlement_retained_capsule_response_v1,
    validate_private_settlement_retained_proof_response_v1,
};
use leg_fanout::{
    collect_private_settlement_leg_results_observed_v1, collect_private_settlement_leg_results_v1,
    collect_private_settlement_legs_v1,
};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum decoded HTTP response size for private-settlement certificate and carrier reads.
pub const PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1: usize = 32 * 1024 * 1024;

// Diagnostic values are closed local categories or recognized public codes.
// Never retain the request URL, headers, body, or arbitrary transport/server text.
#[derive(Clone, Copy, Debug, thiserror::Error)]
enum PrivateSettlementAvailabilityFailureV1 {
    #[error("invalid_provisional_material")]
    InvalidMaterial,
    #[error("manifest_sponsor_required")]
    SponsorRequired,
    #[error("request_encoding_failed")]
    RequestEncoding,
    #[error("request_signing_failed")]
    RequestSigning,
    #[error("transport_failed")]
    Transport,
    #[error("transport_timeout")]
    TransportTimeout,
    #[error("transport_connection")]
    TransportConnection,
    #[error("transport_io={0:?}")]
    TransportIo(std::io::ErrorKind),
    #[error("transport_{0}")]
    TransportStage(&'static str),
    #[error("http_status={status}, public_code={public_code:?}")]
    Http {
        status: u16,
        public_code: Option<&'static str>,
    },
    #[error("invalid_response_content_type")]
    InvalidContentType,
    #[error("invalid_response_json")]
    InvalidJson,
    #[error("invalid_availability_share")]
    InvalidShare,
    #[error("substituted_response_binding")]
    SubstitutedResponse,
    #[error("substituted_endpoint_identity")]
    SubstitutedIdentity,
    #[error("admission_refused={0}")]
    Admission(PrivateSettlementAdmissionError),
    #[error("request_failed")]
    Request,
}

// io::Error::source skips the payload itself. A blocking response
// reader can put the only typed HTTP error inside that payload.
fn transport_causes(
    error: &eyre::Report,
) -> impl Iterator<Item = &(dyn std::error::Error + 'static)> {
    std::iter::successors(error.chain().next(), |&cause| {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return Some(io.get_ref()?);
        }
        cause.source()
    })
}

impl PrivateSettlementAvailabilityFailureV1 {
    /// The closed category of one member's failed request, without its message text.
    fn of(error: &eyre::Report) -> Self {
        if let Some(failure) = error.downcast_ref::<Self>() {
            return *failure;
        }
        if let Some(refusal) = error.downcast_ref::<PrivateSettlementAdmissionError>() {
            return Self::Admission(*refusal);
        }
        if let Some(response) = error.downcast_ref::<PrivateSettlementHttpStatusErrorV1>() {
            return Self::Http {
                status: response.status.as_u16(),
                public_code: response.public_code,
            };
        }
        if transport_causes(error).any(|cause| {
            cause.is::<std::io::Error>()
                || cause.is::<reqwest::Error>()
                || cause.is::<hyper::Error>()
                || cause.is::<crate::blocking::BlockingCallError>()
                || matches!(
                    cause.downcast_ref::<crate::Error>(),
                    Some(crate::Error::ResponseTooLarge { .. })
                )
        }) {
            return Self::transport(error);
        }
        Self::Request
    }

    fn transport(error: &eyre::Report) -> Self {
        let causes = || transport_causes(error);
        if causes().any(|cause| {
            cause
                .downcast_ref::<reqwest::Error>()
                .is_some_and(reqwest::Error::is_timeout)
                || cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::TimedOut)
        }) {
            Self::TransportTimeout
        } else if crate::http_default::transport_failure_is_transient(error) {
            // Diagnose a lost connection separately from bounds, policy or local
            // dispatch failures. A lost reply never authorizes replay of the POST.
            Self::TransportConnection
        } else {
            // Keep the most specific typed cause. In particular a local I/O
            // refusal can be wrapped in a generic HTTP request error. These
            // categories are diagnostic only and never drive retry policy.
            let mut failure = Self::Transport;
            for cause in causes() {
                if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                    failure = Self::TransportIo(io.kind());
                    if io.kind() != std::io::ErrorKind::Other {
                        return failure;
                    }
                }
                if cause.is::<crate::blocking::BlockingCallError>() {
                    return Self::TransportStage("blocking_guard");
                }
                if matches!(
                    cause.downcast_ref::<crate::Error>(),
                    Some(crate::Error::ResponseTooLarge { .. })
                ) {
                    return Self::TransportStage("response_limit");
                }
                if let Some(http) = cause.downcast_ref::<hyper::Error>() {
                    if http.is_parse() {
                        return Self::TransportStage("http_parse");
                    }
                    if http.is_body_write_aborted() {
                        return Self::TransportStage("body_write_aborted");
                    }
                }
                if let Some(request) = cause.downcast_ref::<reqwest::Error>() {
                    failure = Self::TransportStage(if request.is_connect() {
                        "connect"
                    } else if request.is_builder() {
                        "builder"
                    } else if request.is_body() || request.is_decode() {
                        "body"
                    } else {
                        "request"
                    });
                }
            }
            failure
        }
    }
}

#[derive(Debug)]
struct PrivateSettlementAvailabilityQuorumFailureV1 {
    valid_shares: usize,
    // Bounded to the four roster positions by the collector below.
    failures: Vec<(usize, PrivateSettlementAvailabilityFailureV1)>,
}

impl std::fmt::Display for PrivateSettlementAvailabilityQuorumFailureV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "private-settlement availability quorum is unavailable: valid_shares={}, required_quorum={}",
            self.valid_shares, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1
        )?;
        for (index, failure) in &self.failures {
            write!(formatter, "; roster[{index}]={failure}")?;
        }
        Ok(())
    }
}

impl std::error::Error for PrivateSettlementAvailabilityQuorumFailureV1 {}

/// A response with another HTTP status than its route promises. The public code is one of
/// the recognized codes and stays out of the message, like everything else in the body.
#[derive(Debug, thiserror::Error)]
#[error("{context}: unexpected HTTP status {status}; expected {expected}")]
struct PrivateSettlementHttpStatusErrorV1 {
    context: &'static str,
    status: StatusCode,
    expected: StatusCode,
    public_code: Option<&'static str>,
}

/// Which members failed one committee request and why, by roster position. It explains a
/// missing quorum and never decides a retry.
#[derive(Debug)]
struct PrivateSettlementCommitteeFailuresV1(Vec<(usize, PrivateSettlementAvailabilityFailureV1)>);

impl PrivateSettlementCommitteeFailuresV1 {
    fn of<'a>(failures: impl IntoIterator<Item = (usize, &'a eyre::Report)>) -> Self {
        Self(
            failures
                .into_iter()
                .map(|(index, error)| (index, PrivateSettlementAvailabilityFailureV1::of(error)))
                .collect(),
        )
    }

    /// The latest failure of each member that has not since acknowledged a repeated request.
    fn latest(failures: &[(usize, eyre::Report)], acknowledged: &[usize]) -> Self {
        let latest: BTreeMap<_, _> = failures
            .iter()
            .filter(|(index, _)| !acknowledged.contains(index))
            .map(|(index, error)| (*index, error))
            .collect();
        Self::of(latest)
    }

    fn of_responses<T>(responses: &[Result<T>]) -> Self {
        Self::of(
            responses
                .iter()
                .enumerate()
                .filter_map(|(index, response)| Some((index, response.as_ref().err()?))),
        )
    }

    /// Put these causes below the error the caller already receives: the preferred
    /// admission refusal if a member refused, else the missing quorum.
    fn explain(
        self,
        missing: eyre::Report,
        admission: Option<PrivateSettlementAdmissionError>,
    ) -> eyre::Report {
        if self.0.is_empty() {
            return missing;
        }
        let causes = eyre::Report::new(self);
        match admission {
            Some(refusal) => causes.wrap_err(refusal),
            None => causes.wrap_err(missing),
        }
    }
}

impl std::fmt::Display for PrivateSettlementCommitteeFailuresV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("private-settlement committee requests failed")?;
        for (index, failure) in &self.0 {
            write!(formatter, "; roster[{index}]={failure}")?;
        }
        Ok(())
    }
}

impl std::error::Error for PrivateSettlementCommitteeFailuresV1 {}

/// Fewer than three distinct, roster-aligned, verified committee votes for one
/// leg's Prepare or Commit phase.
///
/// Its display is exactly `private-settlement phase quorum is unavailable`;
/// match this type rather than that text. The error source states the
/// verified-vote count, names every endpoint that answered with another
/// roster member's vote and, for Commit, every endpoint that answered with the
/// uniform phase rejection. When an endpoint of the failed pass answered with a
/// typed [`PrivateSettlementAdmissionError`], the preferred such refusal is
/// returned instead of this error: an observed refusal, not necessarily the one
/// that decided the quorum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSettlementPhaseQuorumError {
    detail: PrivateSettlementPhaseQuorumDetailV1,
}

impl PrivateSettlementPhaseQuorumError {
    /// Distinct roster-aligned verified votes that were collected (fewer than three).
    #[must_use]
    pub fn verified_votes(&self) -> usize {
        self.detail.verified_votes
    }

    /// Zero-based roster indices whose endpoint answered with a vote verified
    /// for another roster member. Such a vote was excluded, never counted.
    #[must_use]
    pub fn substituted_roster_indices(&self) -> &[usize] {
        &self.detail.substituted_roster
    }

    /// Zero-based roster indices whose endpoint refused its Commit vote with
    /// the uniform `400 private_settlement_phase_rejected`. The member's Commit
    /// signer gives that answer for every failed phase check, and the route
    /// gives it for a malformed barrier and past the member's Commit deadline,
    /// so it names no cause: a member whose State has not yet applied the
    /// Register answers it, and so does a member past its Commit deadline or
    /// one refusing the barrier for another reason. Earlier gates of the route
    /// answer otherwise (for example 403, 404, 429 or 503), and such a member is
    /// not listed here. A refusal is never counted as a vote. Always empty for
    /// Prepare.
    #[must_use]
    pub fn phase_rejected_roster_indices(&self) -> &[usize] {
        &self.detail.phase_rejected_roster
    }

    // Whether the members that refused with the uniform phase rejection could, had they
    // voted, complete the quorum with the votes already verified.
    pub(in crate::client) fn refusals_could_complete_quorum(&self) -> bool {
        self.detail
            .verified_votes
            .saturating_add(self.detail.phase_rejected_roster.len())
            >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
    }
}

impl std::fmt::Display for PrivateSettlementPhaseQuorumError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("private-settlement phase quorum is unavailable")
    }
}

impl std::error::Error for PrivateSettlementPhaseQuorumError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.detail)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PrivateSettlementPhaseQuorumDetailV1 {
    verified_votes: usize,
    // Bounded to the four roster positions by the collectors.
    substituted_roster: Vec<usize>,
    // Commit only, bounded likewise.
    phase_rejected_roster: Vec<usize>,
}

impl std::fmt::Display for PrivateSettlementPhaseQuorumDetailV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "verified_votes={}, required_quorum={}",
            self.verified_votes, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1
        )?;
        for index in &self.substituted_roster {
            write!(formatter, "; roster[{index}]=substituted_endpoint_identity")?;
        }
        for index in &self.phase_rejected_roster {
            write!(formatter, "; roster[{index}]=phase_rejected")?;
        }
        Ok(())
    }
}

impl std::error::Error for PrivateSettlementPhaseQuorumDetailV1 {}

/// One Commit voter's uniform `400 private_settlement_phase_rejected` answer.
///
/// The Commit signer answers every failed phase check alike, as the route does a
/// malformed barrier and a vote past the member's Commit deadline, so this names
/// no cause. Earlier gates of the route answer otherwise. It is never counted as
/// a vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrivateSettlementCommitVoteRejectedV1;

impl std::fmt::Display for PrivateSettlementCommitVoteRejectedV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .write_str("private-settlement Commit vote failed: private_settlement_phase_rejected")
    }
}

impl std::error::Error for PrivateSettlementCommitVoteRejectedV1 {}

// Whether `response` is the uniform phase rejection: status 400 with the recognized public
// code `private_settlement_phase_rejected`.
fn private_settlement_phase_rejected_v1(response: &Response<Vec<u8>>) -> bool {
    response.status() == StatusCode::BAD_REQUEST
        && private_settlement_availability_public_code_v1(response)
            == Some("private_settlement_phase_rejected")
}

/// One member's `409 private_settlement_conflict` answer to a certified leg upload.
///
/// The member's sidecar store already holds material for this record that differs from the
/// upload (for example the same record under another availability certificate) and wrote
/// nothing; it never replaces a stored record. It is never counted as an acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrivateSettlementLegUploadConflictV1;

impl std::fmt::Display for PrivateSettlementLegUploadConflictV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("private-settlement leg upload failed: private_settlement_conflict")
    }
}

impl std::error::Error for PrivateSettlementLegUploadConflictV1 {}

// Whether `response` is the store conflict: status 409 with the recognized public code
// `private_settlement_conflict`. Other 409 codes (such as `private_settlement_invalid_transition`)
// are not.
fn private_settlement_conflict_v1(response: &Response<Vec<u8>>) -> bool {
    response.status() == StatusCode::CONFLICT
        && private_settlement_availability_public_code_v1(response)
            == Some("private_settlement_conflict")
}

/// One leg's answers to a promotion, each member's last definitive answer: the roster index and
/// acknowledgement of every member that stored the upload or already held it, and the roster
/// indices of the members that refused it with [`PrivateSettlementLegUploadConflictV1`]. A
/// member's later answer (a rehydration's last) replaces its earlier one, so no member is in
/// both lists. Any other failure of a member is in neither list.
#[derive(Debug, Default)]
struct PrivateSettlementLegPromotionV1 {
    acknowledged: Vec<(usize, PrivateSettlementLegUploadResponseV1)>,
    conflicted: Vec<usize>,
}

/// One promotion's per-leg answers together with its selected result.
///
/// `legs` holds one entry per selected leg, in selection order: the definitive answers of every
/// leg whose committee requests ran, whether or not that leg or a sibling then failed, and an
/// empty entry for a leg whose requests never started. `result` is the error the promotion selected, exactly
/// as the leg fan-out and the promotion quorum rule chose it. The two are only taken together.
#[derive(Debug)]
#[must_use]
struct PrivateSettlementPromotionV1 {
    legs: Vec<PrivateSettlementLegPromotionV1>,
    result: Result<()>,
}

impl PrivateSettlementPromotionV1 {
    /// The per-leg answers and the selected result.
    fn into_parts(self) -> (Vec<PrivateSettlementLegPromotionV1>, Result<()>) {
        (self.legs, self.result)
    }
}

/// The single uploads of one selected leg: the roster members sent one upload each, and whether
/// each of them may be rehydrated once (a challenge).
#[derive(Clone, Debug, PartialEq, Eq)]
struct PrivateSettlementMemberUploadsV1 {
    /// The roster indices sent one upload each.
    members: Vec<usize>,
    /// Whether a listed member whose upload fails other than by
    /// [`PrivateSettlementLegUploadConflictV1`] or an admission refusal gets one availability
    /// request with the original material and, when it answers with its own share, one more
    /// upload.
    rehydrate: bool,
}

/// Every member's last definitive answer to one promotion, per selected leg, recorded as each
/// upload returns: `Some` an acknowledgement, `None` the store conflict.
struct PrivateSettlementPromotionAnswersV1(
    std::sync::Mutex<Vec<BTreeMap<usize, Option<PrivateSettlementLegUploadResponseV1>>>>,
);

impl PrivateSettlementPromotionAnswersV1 {
    fn new(legs: usize) -> Self {
        Self(std::sync::Mutex::new(vec![BTreeMap::new(); legs]))
    }

    /// Record member `member`'s answer of selected leg `selected` when it is definitive, and
    /// return the answer unchanged.
    fn record(
        &self,
        selected: usize,
        member: usize,
        response: Result<PrivateSettlementLegUploadResponseV1>,
    ) -> Result<PrivateSettlementLegUploadResponseV1> {
        let answer = match &response {
            Ok(acknowledgement) => Some(Some(*acknowledgement)),
            Err(error) if error.is::<PrivateSettlementLegUploadConflictV1>() => Some(None),
            Err(_) => None,
        };
        if let Some(answer) = answer {
            // Each entry is written whole, so a panic elsewhere cannot leave one half-written.
            let mut legs = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(leg) = legs.get_mut(selected) {
                leg.insert(member, answer);
            }
        }
        response
    }

    fn into_legs(self) -> Vec<PrivateSettlementLegPromotionV1> {
        self.0
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            .map(|answers| {
                let mut leg = PrivateSettlementLegPromotionV1::default();
                for (member, answer) in answers {
                    match answer {
                        Some(acknowledgement) => leg.acknowledged.push((member, acknowledgement)),
                        None => leg.conflicted.push(member),
                    }
                }
                leg
            })
            .collect()
    }
}

/// The committee authority supplied for one Commit leg is not the authority that
/// the Prepare barrier's catalog assigns to that leg.
///
/// Every Commit call that takes a separate authority returns it before sending any
/// request. Another internally valid roster for the same route would otherwise
/// receive the registered Prepare QC and could certify a Commit QC that the
/// barrier never names. Its display is exactly
/// `private-settlement Commit authority differs from the barrier`; match this type
/// rather than that text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementCommitAuthorityError {
    leg_ordinal: u8,
}

impl PrivateSettlementCommitAuthorityError {
    /// The leg whose supplied authority differs from the barrier's.
    #[must_use]
    pub fn leg_ordinal(&self) -> u8 {
        self.leg_ordinal
    }
}

impl std::fmt::Display for PrivateSettlementCommitAuthorityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("private-settlement Commit authority differs from the barrier")
    }
}

impl std::error::Error for PrivateSettlementCommitAuthorityError {}

// Responses are in roster (or leg) order. Keep the first equally ranked cause.
fn preferred_admission<'a>(
    errors: impl Iterator<Item = &'a eyre::Report>,
) -> Option<PrivateSettlementAdmissionError> {
    preferred_refusal(
        errors
            .filter_map(eyre::Report::downcast_ref::<PrivateSettlementAdmissionError>)
            .copied(),
    )
}

fn preferred_refusal(
    refusals: impl Iterator<Item = PrivateSettlementAdmissionError>,
) -> Option<PrivateSettlementAdmissionError> {
    refusals.min_by_key(|error| match error {
        PrivateSettlementAdmissionError::UploadNotAdmissible => 0,
        PrivateSettlementAdmissionError::SponsorQuotaExceeded => 1,
        PrivateSettlementAdmissionError::Overloaded { .. }
        | PrivateSettlementAdmissionError::AccountBusy { .. }
        | PrivateSettlementAdmissionError::AdmissionPending { .. } => 2,
    })
}

// One committee fan-out's typed admission refusals, classified once: how many members
// refused and the preferred cause, which is `None` exactly when none refused.
fn committee_refusals<T>(
    responses: &[Result<T>],
) -> (usize, Option<PrivateSettlementAdmissionError>) {
    let refusals = responses
        .iter()
        .filter_map(|response| {
            response
                .as_ref()
                .err()?
                .downcast_ref::<PrivateSettlementAdmissionError>()
                .copied()
        })
        .collect::<Vec<_>>();
    (refusals.len(), preferred_refusal(refusals.into_iter()))
}

fn committee_admission<T>(responses: &[Result<T>]) -> Option<PrivateSettlementAdmissionError> {
    committee_refusals(responses).1
}

fn private_settlement_availability_public_code_v1(
    response: &Response<Vec<u8>>,
) -> Option<&'static str> {
    const CODES: &[&str] = &[
        "request_payload_too_large",
        "request_body_read_failed",
        "request_json_invalid",
        "request_timeout",
        "rate_limited",
        "request_rate_limited",
        "service_unavailable",
        "bad_request",
        "not_found",
        "method_not_allowed",
        "conflict",
        "gone",
        "request_content_type_unsupported",
        "unprocessable_entity",
        "not_implemented",
        "bad_gateway",
        "gateway_timeout",
        "internal_server_error",
        "http_error",
        "route_unavailable",
        "unauthorized",
        "forbidden",
        "private_settlement_overloaded",
        "private_settlement_account_busy",
        "private_settlement_admission_pending",
        "private_settlement_sponsor_quota_exceeded",
        "private_settlement_upload_not_admissible",
        "private_settlement_unavailable",
        "private_settlement_invalid_request",
        "private_settlement_phase_rejected",
        "private_settlement_conflict",
        "private_settlement_invalid_transition",
        "private_settlement_capacity_exceeded",
        "private_settlement_service_unavailable",
        "private_settlement_height_unavailable",
        "private_settlement_sponsor_required",
        "private_settlement_control_invalid",
        "private_settlement_controlled_loss",
    ];
    let recognized = |value: &str| CODES.iter().copied().find(|known| *known == value);
    let mut headers = response.headers().get_all("x-iroha-reject-code").iter();
    if let Some(header) = headers.next()
        && headers.next().is_none()
        && header.as_bytes().len() <= 96
        && let Ok(value) = header.to_str()
        && let Some(code) = recognized(value)
    {
        return Some(code);
    }
    // Extract only a recognized public code. Discard all messages and details,
    // and avoid parsing arbitrary large rejection bodies for diagnostics.
    if response.body().len() > 4096
        || !Client::is_json_content_type(Client::response_content_type(response))
    {
        return None;
    }
    let value: norito::json::Value = norito::json::from_slice(response.body()).ok()?;
    recognized(value.get("code")?.as_str()?)
}

fn decode_private_settlement_availability_response_v1(
    response: &Response<Vec<u8>>,
) -> Result<PrivateSettlementAvailabilityShareResponseV1> {
    if response.status() != StatusCode::OK {
        return Err(eyre!(PrivateSettlementAvailabilityFailureV1::Http {
            status: response.status().as_u16(),
            public_code: private_settlement_availability_public_code_v1(response),
        }));
    }
    if !Client::is_json_content_type(Client::response_content_type(response)) {
        return Err(eyre!(
            PrivateSettlementAvailabilityFailureV1::InvalidContentType
        ));
    }
    norito::json::from_slice(response.body())
        .map_err(|_| eyre!(PrivateSettlementAvailabilityFailureV1::InvalidJson))
}

fn collect_private_settlement_availability_shares_v1(
    authority: &PrivateSettlementCommitteeAuthorityV1,
    request: impl FnMut(usize) -> Result<PrivateSettlementAvailabilityShareResponseV1>,
) -> Result<Vec<PrivateSettlementAvailabilityShareV1>> {
    let roster_len = PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1;
    if authority.validators.len() != roster_len {
        return Err(eyre!(
            "private-settlement availability requires the four-validator roster"
        ));
    }
    let mut shares = Vec::with_capacity(roster_len);
    let mut failures = Vec::with_capacity(roster_len);
    let responses: [_; PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1] = std::array::from_fn(request);
    let admission = committee_admission(&responses);
    for (index, response) in responses.into_iter().enumerate() {
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                failures.push((index, PrivateSettlementAvailabilityFailureV1::of(&error)));
                continue;
            }
        };
        // A share verified for another roster member never counts for this
        // endpoint's slot; its own endpoint's response is the only one counted.
        if response.share.signer != authority.validators[index] {
            failures.push((
                index,
                PrivateSettlementAvailabilityFailureV1::SubstitutedIdentity,
            ));
            continue;
        }
        shares.push(response.share);
    }
    if shares.len() < usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        let missing = eyre!(PrivateSettlementAvailabilityQuorumFailureV1 {
            valid_shares: shares.len(),
            failures,
        });
        // The refusal keeps its retry rules. The other members' causes stay below it.
        return Err(match admission {
            Some(refusal) => missing.wrap_err(refusal),
            None => missing,
        });
    }
    Ok(shares)
}

/// Issue one independent request per committee member and join every initiated worker.
///
/// Results retain roster order, including ordinary request rejections. A local
/// worker launch or panic is a fatal orchestration error, never an unavailable
/// validator vote. No response is consumed until all initiated requests finish.
///
/// Each worker enters the calling thread's Tokio runtime context, if it has one, so
/// the blocking-call guard refuses a request on a worker exactly as it would refuse
/// the same request on the calling thread.
fn collect_private_settlement_committee_responses_v1<T, F>(request: F) -> Result<Vec<Result<T>>>
where
    T: Send,
    F: Fn(usize) -> Result<T> + Sync,
{
    const REQUESTS: usize = PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1;
    let runtime = tokio::runtime::Handle::try_current().ok();
    std::thread::scope(|scope| {
        let request = &request;
        let runtime = &runtime;
        let children: [_; REQUESTS] = std::array::from_fn(|index| {
            std::thread::Builder::new()
                .name(format!("aps-committee-{index}"))
                .spawn_scoped(scope, move || {
                    let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
                    request(index)
                })
        });
        // Array::map completes every join before Result collection can return
        // the first roster-ordered orchestration error. Do not fuse these into
        // an iterator that could short-circuit and discard an initiated owner.
        let joined = children.map(|child| {
            child.map_or_else(
                |_| {
                    Err(eyre!(
                        "private-settlement committee request worker could not start"
                    ))
                },
                |child| {
                    child
                        .join()
                        .map_err(|_| eyre!("private-settlement committee request worker panicked"))
                },
            )
        });
        joined.into_iter().collect()
    })
}

fn validate_private_settlement_audit_approval_request_identity_v1(
    network_id: &NetworkId,
    auditor_signing_key: &PublicKey,
    request: &PrivateSettlementAuditApprovalRequestV1,
) -> Result<()> {
    request
        .audit_policy
        .validate()
        .map_err(|_| eyre!("private-settlement auditor approval identity is invalid"))?;
    let auditor = request
        .audit_policy
        .body
        .auditors
        .iter()
        .find(|auditor| auditor.auditor_id == request.approval.body.auditor_id)
        .ok_or_else(|| eyre!("private-settlement auditor approval identity is invalid"))?;
    if request.approval.body.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || &request.approval.body.network_id != network_id
        || request.approval.body.route.dataspace_id != request.audit_policy.body.dataspace_id
        || request.approval.body.audit_policy_digest != request.audit_policy.policy_digest
        || request.approval.body.audit_key_epoch != request.audit_policy.body.key_epoch
        || &auditor.signing_key != auditor_signing_key
    {
        return Err(eyre!(
            "private-settlement auditor approval identity is invalid"
        ));
    }
    request
        .approval
        .verify_signature(auditor_signing_key)
        .map_err(|_| eyre!("private-settlement auditor approval identity is invalid"))
}

fn private_settlement_resource_path_v1(kind: &str, identifier: &Hash, suffix: &str) -> String {
    format!("v1/nexus/private-settlements/{kind}/{identifier}{suffix}")
}

#[cfg(test)]
struct ExactPrivateSettlementQuorumViewV1<T> {
    representative: T,
    count: usize,
    authoritative_heights: Vec<u64>,
}

struct PrivateSettlementAuthenticatedQuorumCandidateV1<T> {
    endpoint_index: usize,
    authority: PrivateSettlementCommitteeAuthorityV1,
    responder: PeerId,
    canonical_view: Vec<u8>,
    authoritative_height: u64,
    response: T,
}

struct ExactPrivateSettlementAuthenticatedQuorumViewV1<T> {
    responses: Vec<(u64, T)>,
    responders: BTreeSet<PeerId>,
}

fn validate_private_settlement_endpoint_v1(endpoint: &Url) -> Result<()> {
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.cannot_be_a_base()
        || endpoint.host().is_none()
        || !endpoint.path().ends_with('/')
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(eyre!("private-settlement committee endpoint is invalid"));
    }
    Ok(())
}

/// Require four distinct canonical HTTP(S) base URLs for a settlement committee.
/// Endpoint order must be supplied separately in the authenticated roster order.
///
/// # Errors
/// Rejects credentials, query/fragment components, non-base URLs, missing trailing
/// slashes, unsupported schemes, duplicates and any committee size other than four.
pub fn validate_private_settlement_committee_endpoints_v1(endpoints: &[Url]) -> Result<()> {
    for endpoint in endpoints {
        validate_private_settlement_endpoint_v1(endpoint)?;
    }
    let unique = endpoints.iter().map(Url::as_str).collect::<BTreeSet<_>>();
    if endpoints.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1
        || unique.len() != PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1
    {
        return Err(eyre!(
            "private-settlement committee endpoints must be four distinct URLs"
        ));
    }
    Ok(())
}

// Every leg's committee list, checked before the first request of a multi-leg call,
// so an invalid later leg never leaves earlier committees holding material.
fn validate_committee_endpoint_matrix_v1(committee_endpoints: &[Vec<Url>]) -> Result<()> {
    for endpoints in committee_endpoints {
        validate_private_settlement_committee_endpoints_v1(endpoints)?;
    }
    Ok(())
}

fn admit_private_settlement_auditor_responder_v1(
    authority: &PrivateSettlementCommitteeAuthorityV1,
    endpoint_index: usize,
    responder: &PeerId,
    admitted: &mut BTreeSet<PeerId>,
) -> Result<()> {
    if authority.validators.get(endpoint_index) != Some(responder) {
        return Err(eyre!(
            "private-settlement auditor endpoint identity is substituted"
        ));
    }
    if !admitted.insert(responder.clone()) {
        return Err(eyre!(
            "private-settlement auditor responder identity is duplicated"
        ));
    }
    Ok(())
}

fn select_private_settlement_authenticated_quorum_v1<T>(
    expected_authority: Option<&PrivateSettlementCommitteeAuthorityV1>,
    candidates: Vec<PrivateSettlementAuthenticatedQuorumCandidateV1<T>>,
) -> Result<T> {
    let mut views = BTreeMap::<Vec<u8>, ExactPrivateSettlementAuthenticatedQuorumViewV1<T>>::new();
    for candidate in candidates {
        let authority = if let Some(expected) = expected_authority {
            if candidate.authority != *expected {
                continue;
            }
            expected
        } else {
            &candidate.authority
        };
        let entry = views.entry(candidate.canonical_view).or_insert_with(|| {
            ExactPrivateSettlementAuthenticatedQuorumViewV1 {
                responses: Vec::with_capacity(PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1),
                responders: BTreeSet::new(),
            }
        });
        if admit_private_settlement_auditor_responder_v1(
            authority,
            candidate.endpoint_index,
            &candidate.responder,
            &mut entry.responders,
        )
        .is_err()
        {
            continue;
        }
        entry
            .responses
            .push((candidate.authoritative_height, candidate.response));
    }
    let mut exact = views
        .into_values()
        .find(|view| view.responses.len() >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1))
        .ok_or_else(|| eyre!("private-settlement exact auditor quorum is unavailable"))?
        .responses;
    exact.sort_by_key(|(authoritative_height, _)| *authoritative_height);
    let median_index = exact.len() / 2;
    Ok(exact.swap_remove(median_index).1)
}

#[cfg(test)]
fn collect_exact_private_settlement_quorum_v1<T, Request, Normalize>(
    endpoints: &[Url],
    mut request: Request,
    mut normalize: Normalize,
    unavailable_message: &'static str,
) -> Result<(T, u64)>
where
    Request: FnMut(&Url) -> Result<T>,
    Normalize: FnMut(&T) -> Result<(Vec<u8>, u64)>,
{
    validate_private_settlement_committee_endpoints_v1(endpoints)?;
    let mut views = BTreeMap::<Vec<u8>, ExactPrivateSettlementQuorumViewV1<T>>::new();
    for endpoint in endpoints {
        let Ok(response) = request(endpoint) else {
            continue;
        };
        let Ok((canonical_view, authoritative_height)) = normalize(&response) else {
            continue;
        };
        let entry =
            views
                .entry(canonical_view)
                .or_insert_with(|| ExactPrivateSettlementQuorumViewV1 {
                    representative: response,
                    count: 0,
                    authoritative_heights: Vec::with_capacity(
                        PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
                    ),
                });
        entry.count = entry.count.saturating_add(1);
        entry.authoritative_heights.push(authoritative_height);
    }
    views
        .into_values()
        .find(|view| view.count >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1))
        .map(|mut view| {
            view.authoritative_heights.sort_unstable();
            // With at least three responses and at most one Byzantine member,
            // the middle order statistic is bounded by honest observations.
            // A lone high or low outlier therefore cannot choose the policy
            // evaluation height.
            let quorum_height = view.authoritative_heights[view.authoritative_heights.len() / 2];
            (view.representative, quorum_height)
        })
        .ok_or_else(|| eyre!(unavailable_message))
}

fn private_settlement_leg_ordinal_for_payload_v1(
    manifest: &AtomicPrivateSettlementV1,
    payload_digest: Hash,
) -> Result<u8> {
    let mut matches = manifest
        .legs
        .iter()
        .filter(|leg| leg.payload_digest == payload_digest);
    let ordinal = matches
        .next()
        .map(|leg| leg.ordinal)
        .ok_or_else(|| eyre!("private-settlement payload is not in the manifest"))?;
    if matches.next().is_some() {
        return Err(eyre!("private-settlement payload digest is duplicated"));
    }
    Ok(ordinal)
}

fn exact_private_settlement_carrier_v1(
    transaction: &SignedTransaction,
) -> Result<&AtomicPrivateSettlementV1> {
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Err(eyre!(
            "private-settlement bundle submission requires one direct carrier"
        ));
    };
    if instructions.len() != 1 {
        return Err(eyre!(
            "private-settlement bundle submission requires one direct carrier"
        ));
    }
    let instruction = instructions[0].as_any();
    if let Some(carrier) = instruction.downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>() {
        return Ok(&carrier.barrier.manifest);
    }
    if let Some(carrier) = instruction.downcast_ref::<FinalizeAtomicPrivateSettlementV1>() {
        return Ok(&carrier.commit_bundle.manifest);
    }
    if let Some(carrier) = instruction.downcast_ref::<AbortAtomicPrivateSettlementV1>() {
        return Ok(&carrier.manifest);
    }
    Err(eyre!(
        "private-settlement bundle submission requires one direct carrier"
    ))
}

/// Transaction admission's size rule for one signed direct carrier.
///
/// Admission measures the canonical signed frame, not the bare wire bytes,
/// against `max_carrier_bytes`: the governed limit for a Register, which must
/// also cover the Finalize/Abort continuation it reserves, and the fixed
/// cleanup frame for Finalize and Abort. The Register, Finalize and Abort
/// builders and the durable workflow apply it to the actual signed bytes after
/// the signer returns them, before returning or journaling them, and the
/// workflow again before dispatch. These paths therefore return, journal or send
/// only carriers within this size rule, which says nothing about admission's
/// other checks.
/// `Client::submit_private_settlement_bundle_v1` sends the carrier it is given
/// without this check. A measurement failure is a refusal.
fn carrier_within_admission_limit_v1(
    transaction: &SignedTransaction,
    wire_bytes: usize,
    max_carrier_bytes: u64,
) -> bool {
    let Some(frame_bytes) = SignedTransaction::canonical_frame_len_from_wire_len_v1(wire_bytes)
        .and_then(|bytes| u64::try_from(bytes).ok())
    else {
        return false;
    };
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return false;
    };
    max_carrier_bytes != 0
        && frame_bytes <= max_carrier_bytes
        && instructions.iter().all(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
                .is_none_or(|register| {
                    iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
                        transaction,
                        register,
                    )
                    .is_ok_and(|reserved| reserved <= max_carrier_bytes)
                })
        })
}

/// Admission's canonical-frame limit for a Finalize or Abort within the caller's allowance.
///
/// Admission takes cleanup under the fixed cleanup frame, never the governed Register
/// limit; the allowance, between one byte and the V1 receipt ceiling, can only tighten it.
fn private_settlement_cleanup_carrier_limit_v1(max_carrier_bytes: u64) -> Result<u64> {
    let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
        .expect("private-settlement V1 carrier ceiling fits u64");
    if !(1..=hard_max).contains(&max_carrier_bytes) {
        return Err(eyre!(
            "private-settlement carrier byte allowance is invalid"
        ));
    }
    Ok(max_carrier_bytes
        .min(iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1))
}

// Only an immutable request can carry forward its structural checks. Direct
// uploads accept untrusted materials and must validate them before use.
#[derive(Clone, Copy)]
enum AvailabilityMaterials<'a> {
    Direct(&'a [PrivateSettlementProvisionalLegMaterialV1]),
    Prepared(&'a operation::PrivateSettlementRequest),
}

impl<'a> AvailabilityMaterials<'a> {
    fn legs(self) -> &'a [PrivateSettlementProvisionalLegMaterialV1] {
        match self {
            Self::Direct(materials) => materials,
            Self::Prepared(request) => request.materials(),
        }
    }
}

// Check the whole supplied certificate snapshot, even on a resumed round.
fn private_settlement_manifest_with_availability_v1(
    source: AvailabilityMaterials<'_>,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
) -> Result<AtomicPrivateSettlementV1> {
    let materials = source.legs();
    let first = materials
        .first()
        .ok_or_else(|| eyre!("private-settlement provisional leg set is empty"))?;
    if materials.len() != first.manifest.legs.len() || certificates.len() != materials.len() {
        return Err(eyre!(
            "private-settlement availability snapshot is incomplete"
        ));
    }
    let mut manifest = first.manifest.clone();
    for (index, (material, certificate)) in materials.iter().zip(certificates).enumerate() {
        if let AvailabilityMaterials::Direct(_) = source {
            material
                .validate()
                .map_err(|_| eyre!("private-settlement provisional leg is invalid"))?;
        }
        if material.manifest != first.manifest
            || usize::from(material.statement.leg_ordinal) != index
            || certificate.body != material.availability_body
        {
            return Err(eyre!(
                "private-settlement availability snapshot is substituted"
            ));
        }
        validate_availability_certificate_v1(certificate, &material.committee_authority)?;
        manifest.legs[index].availability_certificate_digest = certificate.digest()?;
    }
    manifest
        .validate()
        .map_err(|_| eyre!("private-settlement final manifest is invalid"))?;
    Ok(manifest)
}

fn validate_availability_certificate_v1(
    certificate: &PrivateSettlementSidecarAvailabilityV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<()> {
    certificate
        .validate_shape()
        .map_err(|_| eyre!("private-settlement availability certificate is invalid"))?;
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| eyre!("private-settlement availability certificate is invalid"))?;
    let authority_digest = authority
        .digest()
        .map_err(|_| eyre!("private-settlement availability certificate is invalid"))?;
    if certificate.body.route != authority.route
        || certificate.body.authority_digest != authority_digest
    {
        return Err(eyre!(
            "private-settlement availability certificate is invalid"
        ));
    }
    let preimage = certificate
        .signature_preimage()
        .map_err(|_| eyre!("private-settlement availability certificate is invalid"))?;
    authority
        .verify_quorum_signature(
            &certificate.quorum_signature,
            certificate.signers_bitmap,
            &preimage,
        )
        .map_err(|_| eyre!("private-settlement availability certificate is invalid"))
}

fn validate_availability_share_v1(
    share: &PrivateSettlementAvailabilityShareV1,
    body: &PrivateSettlementSidecarAvailabilityBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<usize> {
    share
        .validate_shape()
        .map_err(|_| eyre!("private-settlement availability share is invalid"))?;
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| eyre!("private-settlement availability share is invalid"))?;
    let authority_digest = authority
        .digest()
        .map_err(|_| eyre!("private-settlement availability share is invalid"))?;
    if &share.body != body
        || body.route != authority.route
        || body.authority_digest != authority_digest
    {
        return Err(eyre!("private-settlement availability share is invalid"));
    }
    authority
        .verify_member_signature(
            &share.signer,
            &share.signature,
            &body
                .signature_preimage()
                .map_err(|_| eyre!("private-settlement availability share is invalid"))?,
        )
        .map_err(|_| eyre!("private-settlement availability share is invalid"))
}

fn aggregate_availability_shares_v1(
    body: PrivateSettlementSidecarAvailabilityBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    shares: &[PrivateSettlementAvailabilityShareV1],
) -> Result<PrivateSettlementSidecarAvailabilityV1> {
    if shares.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(eyre!("private-settlement availability quorum is invalid"));
    }
    let mut indexed = BTreeMap::new();
    for share in shares {
        let index = validate_availability_share_v1(share, &body, authority)?;
        if indexed.insert(index, share.signature.clone()).is_some() {
            return Err(eyre!("private-settlement availability share is invalid"));
        }
    }
    let (signers_bitmap, quorum_signature) =
        PrivateSettlementQuorumSignatureV1::from_indexed_members(&indexed)
            .map_err(|_| eyre!("private-settlement availability share is invalid"))?;
    let certificate = PrivateSettlementSidecarAvailabilityV1 {
        body,
        signers_bitmap,
        quorum_signature,
    };
    validate_availability_certificate_v1(&certificate, authority)?;
    Ok(certificate)
}

fn canonical_availability_share_quorum_v1(
    shares: &[PrivateSettlementAvailabilityShareV1],
) -> Result<&[PrivateSettlementAvailabilityShareV1]> {
    shares
        .get(..usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1))
        .ok_or_else(|| eyre!("private-settlement availability quorum is unavailable"))
}

fn private_settlement_reserved_prepared_digest_v1() -> Hash {
    Hash::prehashed([0; Hash::LENGTH])
}

fn phase_signature_preimage_v1(body: &PrivateSettlementPhaseBodyV1) -> Result<Vec<u8>> {
    body.signature_preimage()
        .map_err(|_| eyre!("private-settlement phase body encoding failed"))
}

fn prepared_bundle_digest_v1(
    manifest: &AtomicPrivateSettlementV1,
    authority_catalog: &PrivateSettlementAuthorityCatalogV1,
    deltas: &[PrivateSettlementDeltaV1],
    prepare_certificates: &[PrivateSettlementPhaseCertificateV1],
) -> Result<Hash> {
    if authority_catalog.validate_for_manifest(manifest).is_err()
        || deltas.len() != manifest.legs.len()
        || prepare_certificates.len() != manifest.legs.len()
    {
        return Err(eyre!("private-settlement Prepare barrier is incomplete"));
    }
    PrivateSettlementPrepareBarrierV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: manifest.clone(),
        authority_catalog: authority_catalog.clone(),
        deltas: deltas.to_vec(),
        prepare_certificates: prepare_certificates.to_vec(),
        prepared_bundle_digest: private_settlement_reserved_prepared_digest_v1(),
    }
    .computed_prepared_bundle_digest()
    .map_err(|_| eyre!("private-settlement Prepare barrier encoding failed"))
}

fn expected_phase_body_v1(
    manifest: &AtomicPrivateSettlementV1,
    leg_ordinal: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
) -> Result<PrivateSettlementPhaseBodyV1> {
    manifest
        .validate()
        .map_err(|_| eyre!("private-settlement phase manifest is invalid"))?;
    authority
        .validate()
        .map_err(|_| eyre!("private-settlement phase authority is invalid"))?;
    let leg = manifest
        .legs
        .get(usize::from(leg_ordinal))
        .ok_or_else(|| eyre!("private-settlement phase leg is invalid"))?;
    let reserved = private_settlement_reserved_prepared_digest_v1();
    if authority.route != leg.route
        || match phase {
            PrivateSettlementPhaseV1::Prepare => prepared_bundle_digest != reserved,
            PrivateSettlementPhaseV1::Commit => prepared_bundle_digest == reserved,
        }
    {
        return Err(eyre!("private-settlement phase binding is invalid"));
    }
    Ok(PrivateSettlementPhaseBodyV1 {
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest
            .manifest_digest()
            .map_err(|_| eyre!("private-settlement phase manifest encoding failed"))?,
        leg_ordinal,
        route: leg.route,
        delta_digest: leg.delta_digest,
        authority_digest: authority
            .digest()
            .map_err(|_| eyre!("private-settlement phase authority encoding failed"))?,
        prepared_bundle_digest,
        phase,
        authority_context_height: manifest.authority_context_height,
        expiry_height: manifest.expiry_height,
    })
}

// The phase-body check accepts any valid roster for the leg's route. A Commit call that takes
// a separate authority therefore compares it with the one the barrier's catalog assigns to
// the leg before sending anything, so another roster can neither receive the registered
// Prepare QC nor certify a Commit QC the barrier does not name.
fn require_barrier_commit_authority_v1(
    barrier: &PrivateSettlementPrepareBarrierV1,
    leg_ordinal: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<()> {
    let assigned = barrier
        .authority_catalog
        .authority_for_leg(&barrier.manifest, usize::from(leg_ordinal))
        .map_err(|_| eyre!("private-settlement authority catalog is invalid"))?;
    if &assigned != authority {
        return Err(PrivateSettlementCommitAuthorityError { leg_ordinal }.into());
    }
    Ok(())
}

fn validate_phase_vote_v1(
    vote: &PrivateSettlementPhaseVoteV1,
    expected_body: &PrivateSettlementPhaseBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<usize> {
    vote.validate_shape()
        .map_err(|_| eyre!("private-settlement phase vote is invalid"))?;
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| eyre!("private-settlement phase vote is invalid"))?;
    if &vote.body != expected_body || vote.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1 {
        return Err(eyre!("private-settlement phase vote is invalid"));
    }
    authority
        .verify_member_signature(
            &vote.signer,
            &vote.signature,
            &phase_signature_preimage_v1(&vote.body)?,
        )
        .map_err(|_| eyre!("private-settlement phase vote is invalid"))
}

// A certificate kept from an earlier read of one leg is checked again against that leg's
// exact expected statement and authority before it is reused.
fn revalidate_carried_certificate_v1(
    manifest: &AtomicPrivateSettlementV1,
    payload_digest: Hash,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
    certificate: &PrivateSettlementPhaseCertificateV1,
) -> Result<()> {
    let ordinal = private_settlement_leg_ordinal_for_payload_v1(manifest, payload_digest)?;
    let expected =
        expected_phase_body_v1(manifest, ordinal, authority, phase, prepared_bundle_digest)?;
    validate_phase_certificate_v1(certificate, &expected, ordinal, authority)
}

fn validate_phase_certificate_v1(
    certificate: &PrivateSettlementPhaseCertificateV1,
    expected_body: &PrivateSettlementPhaseBodyV1,
    authority_catalog_index: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<()> {
    certificate
        .validate_shape()
        .map_err(|_| eyre!("private-settlement phase certificate is invalid"))?;
    if &certificate.body != expected_body
        || certificate.authority_catalog_index != authority_catalog_index
        || expected_body.authority_digest
            != authority
                .digest()
                .map_err(|_| eyre!("private-settlement phase certificate is invalid"))?
    {
        return Err(eyre!("private-settlement phase certificate is invalid"));
    }
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| eyre!("private-settlement phase certificate is invalid"))?;
    authority
        .verify_quorum_signature(
            &certificate.quorum_signature,
            certificate.signers_bitmap,
            &phase_signature_preimage_v1(expected_body)?,
        )
        .map_err(|_| eyre!("private-settlement phase certificate is invalid"))
}

#[derive(Clone, Copy)]
enum PrivateSettlementPhaseRecoveryV1<'a> {
    Prepare,
    Commit {
        prepared_bundle_digest: Hash,
        expected_prepare: &'a PrivateSettlementPhaseCertificateV1,
    },
}

/// What one recovery read of a leg's four-member committee established.
///
/// A genuine certificate proves only that its body was certified. Durable custody is the
/// number of distinct roster members whose bound reply carries an equivalent certificate:
/// a member signs Commit only over its own durable Prepare QC.
#[derive(Debug)]
struct PrivateSettlementPhaseCustodyV1 {
    /// Canonical genuine certificate among the bound replies, if any member returned one.
    certificate: Option<PrivateSettlementPhaseCertificateV1>,
    /// Distinct roster members whose bound reply carries a genuine certificate.
    holders: usize,
    /// Distinct roster members that returned a valid bound reply, with or without one.
    answered: usize,
    /// Roster indices whose valid bound reply carried no Prepare certificate.
    prepare_missing: Vec<usize>,
    /// Preferred typed admission refusal among the failed reads.
    admission: Option<PrivateSettlementAdmissionError>,
    /// Distinct roster members whose read was refused with typed admission. Classified
    /// together with `admission`, which is `None` exactly when this is zero.
    refused: usize,
}

impl PrivateSettlementPhaseCustodyV1 {
    /// Require three valid bound replies before the read may conclude anything.
    fn require_answer_quorum(self) -> Result<Self> {
        if self.answered < usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
            if let Some(cause) = self.admission {
                return Err(cause.into());
            }
            return Err(eyre!(
                "private-settlement phase recovery requires three valid committee responses"
            ));
        }
        Ok(self)
    }

    /// The recovered certificate only when three distinct members hold it durably.
    fn quorum_certificate(self) -> Option<PrivateSettlementPhaseCertificateV1> {
        if self.holders < usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
            return None;
        }
        self.certificate
    }

    /// The read-only resume probe of one Prepare leg; it never changes a member.
    ///
    /// Fewer than three bound replies leave Prepare pending: a member holding only its
    /// provisional upload answers 404 until the journal-bound promotion is repeated, and
    /// only active continuation repeats it. A typed admission refusal is returned only
    /// when the members that did not refuse cannot form a quorum. While three can, the
    /// probe is pending; if active continuation's promotion, vote or handoff pass then
    /// falls short, it returns an observed typed refusal from that pass, if any.
    /// A certificate held by fewer than three members is pending as well: active
    /// continuation redistributes it before Prepare completes.
    fn into_prepare_probe(self) -> Result<Option<PrivateSettlementPhaseCertificateV1>> {
        let quorum = usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1);
        if self.answered < quorum {
            if PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1.saturating_sub(self.refused) >= quorum {
                return Ok(None);
            }
            return self.admission.map_or(Ok(None), |cause| Err(cause.into()));
        }
        Ok(self.quorum_certificate())
    }
}

fn phase_certificate_acknowledgement_is_valid_v1(
    phase: PrivateSettlementPhaseV1,
    lifecycle: PrivateSettlementLifecycleDtoV1,
) -> bool {
    match phase {
        PrivateSettlementPhaseV1::Prepare => matches!(
            lifecycle,
            PrivateSettlementLifecycleDtoV1::Prepared
                | PrivateSettlementLifecycleDtoV1::CommitCertified
        ),
        PrivateSettlementPhaseV1::Commit => {
            lifecycle == PrivateSettlementLifecycleDtoV1::CommitCertified
        }
    }
}

// One result per roster member: `Ok(false)` marks a member that was not asked
// because it did not vote. Three exact acknowledgements from distinct
// configured members complete the handoff, so one failed handoff cannot veto.
// Below that, a typed admission refusal or else the first failure in roster
// order is returned.
//
// An acknowledgement is unsigned and carries only public fields (bundle,
// payload, leg, phase, lifecycle): no responder signature and no digest of the
// stored QC. A member that already stores a quorum-equivalent QC (same phase
// body and authority-catalog index) keeps it and acknowledges, so the signer
// bitmap and aggregate signature it retains may differ from the posted QC.
// Given authenticated distinct roster peers, at most one Byzantine member and
// functioning honest storage, three acknowledgements imply that at least two
// honest responders retained a valid certificate for the same phase body and
// authority-catalog index at handoff. Without authenticated channels they are
// only the coordinator's observation: an active network adversary can forge
// them. The QC's validity rests on its three member signatures, never on this
// count.
fn require_phase_certificate_handoff_quorum_v1(handoffs: Vec<Result<bool>>) -> Result<()> {
    let acknowledged = handoffs
        .iter()
        .filter(|handoff| matches!(handoff, Ok(true)))
        .count();
    if acknowledged >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Ok(());
    }
    if let Some(cause) = committee_admission(&handoffs) {
        return Err(cause.into());
    }
    Err(handoffs
        .into_iter()
        .find_map(Result::err)
        .unwrap_or_else(|| {
            eyre!("private-settlement phase certificate handoff quorum is unavailable")
        }))
}

fn aggregate_phase_votes_v1(
    body: &PrivateSettlementPhaseBodyV1,
    authority_catalog_index: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    votes: &[PrivateSettlementPhaseVoteV1],
) -> Result<PrivateSettlementPhaseCertificateV1> {
    if votes.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(eyre!("private-settlement phase quorum is invalid"));
    }
    let mut indexed = BTreeMap::new();
    for vote in votes {
        let index = validate_phase_vote_v1(vote, body, authority)?;
        if indexed.insert(index, vote.signature.clone()).is_some() {
            return Err(eyre!("private-settlement phase vote is duplicated"));
        }
    }
    let (signers_bitmap, quorum_signature) =
        PrivateSettlementQuorumSignatureV1::from_indexed_members(&indexed)
            .map_err(|_| eyre!("private-settlement phase aggregation failed"))?;
    let certificate = PrivateSettlementPhaseCertificateV1 {
        body: *body,
        authority_catalog_index,
        signers_bitmap,
        quorum_signature,
    };
    validate_phase_certificate_v1(&certificate, body, authority_catalog_index, authority)?;
    Ok(certificate)
}

// `votes` are distinct and roster-aligned; `substituted_roster` and `phase_rejected_roster`
// only name the excluded or refusing endpoints in the error.
fn canonical_phase_vote_quorum_v1<'votes>(
    votes: &'votes [PrivateSettlementPhaseVoteV1],
    substituted_roster: &[usize],
    phase_rejected_roster: &[usize],
) -> Result<&'votes [PrivateSettlementPhaseVoteV1]> {
    votes
        .get(..usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1))
        .ok_or_else(|| {
            eyre::Report::new(PrivateSettlementPhaseQuorumError {
                detail: PrivateSettlementPhaseQuorumDetailV1 {
                    verified_votes: votes.len(),
                    substituted_roster: substituted_roster.to_vec(),
                    phase_rejected_roster: phase_rejected_roster.to_vec(),
                },
            })
        })
}

fn validate_prepare_barrier_v1(barrier: &PrivateSettlementPrepareBarrierV1) -> Result<()> {
    barrier
        .validate_shape()
        .map_err(|_| eyre!("private-settlement Prepare barrier is invalid"))?;
    for (index, (certificate, _delta)) in barrier
        .prepare_certificates
        .iter()
        .zip(&barrier.deltas)
        .enumerate()
    {
        let ordinal = u8::try_from(index)
            .map_err(|_| eyre!("private-settlement Prepare barrier is invalid"))?;
        let authority = barrier
            .authority_catalog
            .authority_for_leg(&barrier.manifest, index)
            .map_err(|_| eyre!("private-settlement Prepare barrier is invalid"))?;
        let expected = expected_phase_body_v1(
            &barrier.manifest,
            ordinal,
            &authority,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_digest_v1(),
        )?;
        validate_phase_certificate_v1(certificate, &expected, ordinal, &authority)?;
        if barrier.deltas[index]
            .digest()
            .map_err(|_| eyre!("private-settlement Prepare barrier is invalid"))?
            != expected.delta_digest
        {
            return Err(eyre!("private-settlement Prepare barrier is invalid"));
        }
    }
    if barrier.prepared_bundle_digest
        != prepared_bundle_digest_v1(
            &barrier.manifest,
            &barrier.authority_catalog,
            &barrier.deltas,
            &barrier.prepare_certificates,
        )?
    {
        return Err(eyre!("private-settlement Prepare barrier is invalid"));
    }
    Ok(())
}

fn validate_leg_status_response_v1(
    requested: Hash,
    response: &PrivateSettlementLegStatusResponseV1,
) -> Result<()> {
    if response.payload_digest != requested
        || response.route.dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL
        || response.stored_at_height == 0
        || response.lifecycle_height < response.stored_at_height
        || response.expiry_height <= response.stored_at_height
    {
        return Err(eyre!(
            "private-settlement leg status response is invalid or substituted"
        ));
    }
    Ok(())
}

fn validate_phase_certificates_response_v1(
    requested: Hash,
    response: &PrivateSettlementPhaseCertificatesResponseV1,
) -> Result<()> {
    if response.payload_digest != requested {
        return Err(eyre!(
            "private-settlement phase-certificate recovery response is substituted"
        ));
    }
    let validate = |certificate: &PrivateSettlementPhaseCertificateV1,
                    phase: PrivateSettlementPhaseV1|
     -> Result<()> {
        certificate.validate_shape().map_err(|_| {
            eyre!("private-settlement phase-certificate recovery response is invalid")
        })?;
        if certificate.body.bundle_id != response.bundle_id
            || certificate.body.leg_ordinal != response.leg_ordinal
            || certificate.body.phase != phase
        {
            return Err(eyre!(
                "private-settlement phase-certificate recovery response is substituted"
            ));
        }
        Ok(())
    };
    if let Some(prepare) = response.prepare_certificate.as_ref() {
        validate(prepare, PrivateSettlementPhaseV1::Prepare)?;
    }
    if let Some(commit) = response.commit_certificate.as_ref() {
        validate(commit, PrivateSettlementPhaseV1::Commit)?;
        let prepare = response.prepare_certificate.as_ref().ok_or_else(|| {
            eyre!("private-settlement phase-certificate recovery response is incomplete")
        })?;
        if commit.body.network_id != prepare.body.network_id
            || commit.body.manifest_digest != prepare.body.manifest_digest
            || commit.body.route != prepare.body.route
            || commit.body.delta_digest != prepare.body.delta_digest
            || commit.body.authority_digest != prepare.body.authority_digest
            || commit.body.authority_context_height != prepare.body.authority_context_height
            || commit.body.expiry_height != prepare.body.expiry_height
        {
            return Err(eyre!(
                "private-settlement phase-certificate recovery response is inconsistent"
            ));
        }
    }
    if response.lifecycle == PrivateSettlementLifecycleDtoV1::CommitCertified
        && (response.prepare_certificate.is_none() || response.commit_certificate.is_none())
    {
        return Err(eyre!(
            "private-settlement phase-certificate recovery response is incomplete"
        ));
    }
    Ok(())
}

fn phase_certificates_are_quorum_equivalent_v1(
    left: &PrivateSettlementPhaseCertificateV1,
    right: &PrivateSettlementPhaseCertificateV1,
) -> bool {
    left.body == right.body && left.authority_catalog_index == right.authority_catalog_index
}

fn retain_canonical_phase_certificate_v1(
    recovered: &mut Option<PrivateSettlementPhaseCertificateV1>,
    candidate: PrivateSettlementPhaseCertificateV1,
) {
    if recovered
        .as_ref()
        .is_none_or(|existing| &candidate < existing)
    {
        *recovered = Some(candidate);
    }
}

fn validate_bundle_status_response_v1(
    requested: Hash,
    response: &PrivateSettlementBundleStatusResponseV1,
) -> Result<()> {
    if let Some(manifest) = &response.manifest {
        manifest
            .validate()
            .map_err(|_| eyre!("private-settlement bundle status is invalid or substituted"))?;
        if manifest.bundle_id != requested {
            return Err(eyre!(
                "private-settlement bundle status is invalid or substituted"
            ));
        }
    }
    match response.lifecycle {
        PrivateSettlementLifecycleDtoV1::Finalized
        | PrivateSettlementLifecycleDtoV1::Aborted
        | PrivateSettlementLifecycleDtoV1::Expired => {
            if response.finalized_height.is_none() {
                return Err(eyre!(
                    "private-settlement bundle status is invalid or substituted"
                ));
            }
        }
        _ if response.finalized_height.is_some() => {
            return Err(eyre!(
                "private-settlement bundle status is invalid or substituted"
            ));
        }
        _ => {}
    }
    Ok(())
}

fn validate_bundle_receipt_response_v1(
    requested: Hash,
    response: &PrivateSettlementBundleReceiptResponseV1,
) -> Result<()> {
    match response {
        PrivateSettlementBundleReceiptResponseV1::Pending { bundle_id, .. } => {
            if *bundle_id != requested {
                return Err(eyre!(
                    "private-settlement receipt is invalid or substituted"
                ));
            }
        }
        PrivateSettlementBundleReceiptResponseV1::Finalized(receipt) => {
            receipt
                .validate_shape()
                .map_err(|_| eyre!("private-settlement receipt is invalid or substituted"))?;
            if receipt.manifest.bundle_id != requested {
                return Err(eyre!(
                    "private-settlement receipt is invalid or substituted"
                ));
            }
        }
        PrivateSettlementBundleReceiptResponseV1::Aborted(receipt) => {
            receipt
                .validate()
                .map_err(|_| eyre!("private-settlement receipt is invalid or substituted"))?;
            if receipt.bundle_id != requested {
                return Err(eyre!(
                    "private-settlement receipt is invalid or substituted"
                ));
            }
        }
    }
    Ok(())
}

// Authenticate Commit certificates against the caller-validated complete Prepare barrier.
fn build_private_settlement_commit_bundle_v1(
    barrier: &PrivateSettlementPrepareBarrierV1,
    commit_certificates: &[PrivateSettlementPhaseCertificateV1],
) -> Result<PrivateSettlementCommitBundleV1> {
    if commit_certificates.len() != barrier.manifest.legs.len() {
        return Err(eyre!(
            "private-settlement finalization Commit barrier is incomplete"
        ));
    }

    let mut legs = Vec::with_capacity(barrier.manifest.legs.len());
    for (index, ((delta, prepare), commit)) in barrier
        .deltas
        .iter()
        .zip(&barrier.prepare_certificates)
        .zip(commit_certificates)
        .enumerate()
    {
        let ordinal = u8::try_from(index)
            .map_err(|_| eyre!("private-settlement finalization ordinal is invalid"))?;
        let authority = barrier
            .authority_catalog
            .authority_for_leg(&barrier.manifest, index)
            .map_err(|_| eyre!("private-settlement authority catalog is invalid"))?;
        let expected = expected_phase_body_v1(
            &barrier.manifest,
            ordinal,
            &authority,
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest,
        )?;
        validate_phase_certificate_v1(commit, &expected, ordinal, &authority)?;
        legs.push(PrivateSettlementLegReceiptV1 {
            delta: delta.clone(),
            prepare: prepare.clone(),
            commit: commit.clone(),
        });
    }

    let bundle = PrivateSettlementCommitBundleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: barrier.manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs,
    };
    bundle
        .clone()
        .into_receipt(barrier.manifest.authority_context_height)
        .validate_shape()
        .map_err(|_| eyre!("private-settlement finalization bundle is invalid"))?;
    Ok(bundle)
}

fn validate_private_settlement_sponsor_context_v1(
    manifest: &AtomicPrivateSettlementV1,
    network_id: &NetworkId,
    sponsor: &AccountId,
    context: &'static str,
) -> Result<()> {
    if &manifest.network_id != network_id || manifest.sponsor() != sponsor {
        return Err(eyre!("{context}"));
    }
    Ok(())
}

/// The immutable inputs for one leg and phase in one committee pass. No
/// signature, nonce, transport result or cross-attempt cache is shared.
struct PhaseVoteRequest<'a> {
    authority: &'a PrivateSettlementCommitteeAuthorityV1,
    expected: PrivateSettlementPhaseBodyV1,
    payload_digest: Hash,
    encoded: Vec<u8>,
}

impl Client {
    fn decode_private_settlement_response_v1<T>(
        response: &Response<Vec<u8>>,
        context: &'static str,
    ) -> Result<T>
    where
        T: norito::json::JsonDeserializeOwned,
    {
        Self::decode_private_settlement_response_with_status_v1(response, StatusCode::OK, context)
    }

    fn decode_private_settlement_accepted_response_v1<T>(
        response: &Response<Vec<u8>>,
        context: &'static str,
    ) -> Result<T>
    where
        T: norito::json::JsonDeserializeOwned,
    {
        Self::decode_private_settlement_response_with_status_v1(
            response,
            StatusCode::ACCEPTED,
            context,
        )
    }

    fn decode_private_settlement_response_with_status_v1<T>(
        response: &Response<Vec<u8>>,
        expected_status: StatusCode,
        context: &'static str,
    ) -> Result<T>
    where
        T: norito::json::JsonDeserializeOwned,
    {
        if response.status() != expected_status {
            return Err(eyre!(PrivateSettlementHttpStatusErrorV1 {
                context,
                status: response.status(),
                expected: expected_status,
                public_code: private_settlement_availability_public_code_v1(response),
            }));
        }
        let content_type = Self::response_content_type(response);
        if !Self::is_json_content_type(content_type) {
            return Err(eyre!(
                "{context}: invalid content-type (expected application/json)"
            ));
        }
        norito::json::from_slice(response.body())
            .map_err(|_| eyre!("{context}: invalid JSON response"))
    }

    /// Read the redacted APS state commitment from this exact test-network validator.
    ///
    /// The route and this method are compiled only for the feature-isolated
    /// release harness. The request uses the client's configured operator key;
    /// Torii additionally requires that identity to be the local validator.
    ///
    /// # Errors
    ///
    /// Fails if operator signing is unavailable, Torii rejects the identity,
    /// the response is cacheable, or the strict V1 response cannot be decoded.
    #[cfg(feature = "test-network-private-settlement-evidence")]
    pub fn private_settlement_test_network_state_evidence_v1(
        &self,
    ) -> Result<super::PrivateSettlementTestNetworkStateEvidenceResponseV1> {
        let url = join_torii_url(
            &self.torii_url,
            "v1/nexus/private-settlements/test-network/state-commitment",
        );
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .operator_signed_request(HttpMethod::GET, url.clone(), Vec::new())?
                .header("Accept", APPLICATION_JSON))
        })?;
        let cache_control = response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok());
        if cache_control != Some("private, no-store") {
            return Err(eyre!(
                "private-settlement test-network state evidence is missing no-store"
            ));
        }
        let decoded: super::PrivateSettlementTestNetworkStateEvidenceResponseV1 =
            Self::decode_private_settlement_response_v1(
                &response,
                "private-settlement test-network state evidence failed",
            )?;
        if decoded.format_version != 1
            || decoded.commitment == Hash::prehashed([0_u8; Hash::LENGTH])
            || decoded.ledger_commitment == Hash::prehashed([0_u8; Hash::LENGTH])
            || decoded.replicated_staged_lock_commitment == Hash::prehashed([0_u8; Hash::LENGTH])
            || decoded.staged_lock_commitment == Hash::prehashed([0_u8; Hash::LENGTH])
        {
            return Err(eyre!(
                "private-settlement test-network state evidence is malformed"
            ));
        }
        Ok(decoded)
    }

    /// Ask one committee endpoint to durably persist provisional material and sign it.
    ///
    /// The request is authenticated as the manifest sponsor. The returned
    /// share is verified locally against the exact request body and authority.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, local binding
    /// errors, request signing/transport failure, Torii rejection, or a
    /// malformed/substituted share.
    pub fn request_private_settlement_availability_share_v1(
        &self,
        endpoint: &Url,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> Result<PrivateSettlementAvailabilityShareResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = self.encode_private_settlement_availability_request_v1(material)?;
        self.send_private_settlement_availability_request_v1(endpoint, material, &body)
    }

    // Encoding is independent of endpoint identity. One committee can share this exact
    // immutable body while every request keeps a fresh endpoint-bound nonce/signature.
    fn encode_private_settlement_availability_request_v1(
        &self,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> std::result::Result<Vec<u8>, PrivateSettlementAvailabilityFailureV1> {
        material
            .validate()
            .map_err(|_| PrivateSettlementAvailabilityFailureV1::InvalidMaterial)?;
        if material.manifest.sponsor() != &self.account {
            return Err(PrivateSettlementAvailabilityFailureV1::SponsorRequired);
        }
        let request = PrivateSettlementAvailabilityShareRequestV1 {
            material: material.clone(),
        };
        norito::json::to_vec(&request)
            .map_err(|_| PrivateSettlementAvailabilityFailureV1::RequestEncoding)
    }

    fn send_private_settlement_availability_request_v1(
        &self,
        endpoint: &Url,
        material: &PrivateSettlementProvisionalLegMaterialV1,
        body: &[u8],
    ) -> Result<PrivateSettlementAvailabilityShareResponseV1> {
        let url = join_torii_url(
            endpoint,
            "v1/nexus/private-settlements/legs/availability-shares",
        );
        let response = self
            .send_private_settlement_builder_v1(|| {
                Ok(self
                    .account_signed_request(HttpMethod::POST, url.clone(), body.to_vec())
                    .map_err(|_| eyre!(PrivateSettlementAvailabilityFailureV1::RequestSigning))?
                    .header("Content-Type", APPLICATION_JSON)
                    .header("Accept", APPLICATION_JSON))
            })
            .map_err(|error| {
                if error.is::<PrivateSettlementAdmissionError>()
                    || error.is::<PrivateSettlementAvailabilityFailureV1>()
                {
                    error
                } else {
                    eyre!(PrivateSettlementAvailabilityFailureV1::transport(&error))
                }
            })?;
        let decoded = decode_private_settlement_availability_response_v1(&response)?;
        validate_availability_share_v1(
            &decoded.share,
            &material.availability_body,
            &material.committee_authority,
        )
        .map_err(|_| eyre!(PrivateSettlementAvailabilityFailureV1::InvalidShare))?;
        if decoded.bundle_id != material.manifest.bundle_id
            || decoded.payload_digest != material.availability_body.payload_digest
            || decoded.leg_ordinal != material.statement.leg_ordinal
        {
            return Err(eyre!(
                PrivateSettlementAvailabilityFailureV1::SubstitutedResponse
            ));
        }
        Ok(decoded)
    }

    /// Collect and aggregate exactly three shares from four roster-aligned endpoints.
    ///
    /// Endpoints must be supplied in the same order as the authority roster.
    /// Unavailable endpoints are skipped; every accepted response must be
    /// signed by the validator at its endpoint's roster index. A share signed
    /// by another roster member is excluded and reported for its endpoint.
    ///
    /// # Errors
    ///
    /// Fails before any request unless the endpoints are four distinct valid base
    /// URLs, and fails if fewer than three exact shares can be verified. When
    /// admission prevents quorum, the typed refusal is returned.
    /// Other quorum failures include the valid-share count, required quorum and a
    /// bounded failure category for each failed zero-based roster index.
    /// HTTP failures include status and a recognized public rejection code when
    /// available; request contents, endpoint URLs and raw error bodies are omitted.
    pub fn certify_private_settlement_leg_availability_v1(
        &self,
        committee_endpoints: &[Url],
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> Result<PrivateSettlementSidecarAvailabilityV1> {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        let body = self.encode_private_settlement_availability_request_v1(material)?;
        if committee_endpoints.len() != material.committee_authority.validators.len() {
            return Err(eyre!(
                "private-settlement availability endpoints must match the four-validator roster"
            ));
        }
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.send_private_settlement_availability_request_v1(
                &committee_endpoints[index],
                material,
                &body,
            )
        })?;
        let mut responses = responses.into_iter();
        let shares = collect_private_settlement_availability_shares_v1(
            &material.committee_authority,
            |_| {
                responses
                    .next()
                    .ok_or_else(|| eyre!("missing committee response"))?
            },
        )?;
        let selected = canonical_availability_share_quorum_v1(&shares)?;
        aggregate_availability_shares_v1(
            material.availability_body,
            &material.committee_authority,
            selected,
        )
    }

    /// Ask one participant endpoint to independently verify, stage, and vote Prepare.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, sponsor/binding
    /// errors, transport rejection, or a malformed or substituted node vote.
    pub fn request_private_settlement_prepare_vote_v1(
        &self,
        endpoint: &Url,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseVoteResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let request = self.encode_prepare_vote_v1(manifest, payload_digest, authority)?;
        self.send_phase_vote_v1(endpoint, &request)
    }

    fn encode_prepare_vote_v1<'a>(
        &self,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &'a PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PhaseVoteRequest<'a>> {
        manifest
            .validate()
            .map_err(|_| eyre!("private-settlement Prepare manifest is invalid"))?;
        if manifest.sponsor() != &self.account {
            return Err(eyre!(
                "private-settlement Prepare requires the manifest sponsor"
            ));
        }
        let ordinal = private_settlement_leg_ordinal_for_payload_v1(manifest, payload_digest)?;
        let expected = expected_phase_body_v1(
            manifest,
            ordinal,
            authority,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_digest_v1(),
        )?;
        let request = PrivateSettlementPrepareVoteRequestV1 {
            manifest: manifest.clone(),
            payload_digest,
        };
        let encoded = norito::json::to_vec(&request)
            .wrap_err("failed to encode private-settlement Prepare request")?;
        Ok(PhaseVoteRequest {
            authority,
            expected,
            payload_digest,
            encoded,
        })
    }

    // The caller has checked the single endpoint or the entire roster.
    // Keep signing inside the transport retry closure for every endpoint.
    fn send_phase_vote_v1(
        &self,
        endpoint: &Url,
        request: &PhaseVoteRequest<'_>,
    ) -> Result<PrivateSettlementPhaseVoteResponseV1> {
        let (route, failure, substitution) = match request.expected.phase {
            PrivateSettlementPhaseV1::Prepare => (
                "v1/nexus/private-settlements/phases/prepare-votes",
                "private-settlement Prepare vote failed",
                "private-settlement Prepare response is substituted",
            ),
            PrivateSettlementPhaseV1::Commit => (
                "v1/nexus/private-settlements/phases/commit-votes",
                "private-settlement Commit vote failed",
                "private-settlement Commit response is substituted",
            ),
        };
        let url = join_torii_url(endpoint, route);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .account_signed_request(HttpMethod::POST, url.clone(), request.encoded.clone())?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        if request.expected.phase == PrivateSettlementPhaseV1::Commit
            && private_settlement_phase_rejected_v1(&response)
        {
            return Err(eyre::Report::new(PrivateSettlementCommitVoteRejectedV1));
        }
        let decoded: PrivateSettlementPhaseVoteResponseV1 =
            Self::decode_private_settlement_response_v1(&response, failure)?;
        validate_phase_vote_v1(&decoded.vote, &request.expected, request.authority)?;
        if decoded.bundle_id != request.expected.bundle_id
            || decoded.payload_digest != request.payload_digest
            || decoded.leg_ordinal != request.expected.leg_ordinal
        {
            return Err(eyre!("{substitution}"));
        }
        Ok(decoded)
    }

    /// Fsync one exact aggregate participant certificate on a selected signer endpoint.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, sponsor/binding
    /// errors, transport rejection, or a substituted acknowledgement.
    pub fn persist_private_settlement_phase_certificate_v1(
        &self,
        endpoint: &Url,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        certificate: &PrivateSettlementPhaseCertificateV1,
    ) -> Result<PrivateSettlementPhaseCertificateResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        if manifest.sponsor() != &self.account {
            return Err(eyre!(
                "private-settlement phase persistence requires the manifest sponsor"
            ));
        }
        let request = PrivateSettlementPhaseCertificateRequestV1 {
            manifest: manifest.clone(),
            payload_digest,
            certificate: certificate.clone(),
        };
        let body = norito::json::to_vec(&request)
            .wrap_err("failed to encode private-settlement phase certificate")?;
        let url = join_torii_url(endpoint, "v1/nexus/private-settlements/phases/certificates");
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .account_signed_request(HttpMethod::POST, url.clone(), body.clone())?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded: PrivateSettlementPhaseCertificateResponseV1 =
            Self::decode_private_settlement_response_v1(
                &response,
                "private-settlement phase certificate persistence failed",
            )?;
        if decoded.bundle_id != manifest.bundle_id
            || decoded.payload_digest != payload_digest
            || decoded.leg_ordinal != certificate.body.leg_ordinal
            || decoded.phase != certificate.body.phase
            || !phase_certificate_acknowledgement_is_valid_v1(
                certificate.body.phase,
                decoded.lifecycle,
            )
        {
            return Err(eyre!(
                "private-settlement phase certificate acknowledgement is substituted"
            ));
        }
        Ok(decoded)
    }

    // Local binding failures are errors. Every endpoint outcome is only counted: the
    // callers decide what the counted replies establish.
    fn recover_private_settlement_phase_certificate_v1(
        &self,
        committee_endpoints: &[Url],
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        recovery: PrivateSettlementPhaseRecoveryV1<'_>,
    ) -> Result<PrivateSettlementPhaseCustodyV1> {
        // Both public recovery reads come through here: no member is asked unless
        // all four configured bases are valid and distinct.
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        let (phase, prepared_bundle_digest, expected_prepare) = match recovery {
            PrivateSettlementPhaseRecoveryV1::Prepare => (
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_digest_v1(),
                None,
            ),
            PrivateSettlementPhaseRecoveryV1::Commit {
                prepared_bundle_digest,
                expected_prepare,
            } => (
                PrivateSettlementPhaseV1::Commit,
                prepared_bundle_digest,
                Some(expected_prepare),
            ),
        };
        if committee_endpoints.len() != authority.validators.len() {
            return Err(eyre!(
                "private-settlement recovery endpoints must match the four-validator roster"
            ));
        }
        if manifest.sponsor() != &self.account {
            return Err(eyre!(
                "private-settlement phase recovery requires the manifest sponsor"
            ));
        }
        let ordinal = private_settlement_leg_ordinal_for_payload_v1(manifest, payload_digest)?;
        let expected =
            expected_phase_body_v1(manifest, ordinal, authority, phase, prepared_bundle_digest)?;
        let expected_prepare_body = expected_phase_body_v1(
            manifest,
            ordinal,
            authority,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_digest_v1(),
        )?;
        let mut recovered: Option<PrivateSettlementPhaseCertificateV1> = None;
        let mut valid_responses = 0_usize;
        let mut holders = 0_usize;
        let mut prepare_missing = Vec::new();
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.private_settlement_phase_certificates_from_v1(
                &committee_endpoints[index],
                payload_digest,
            )
        })?;
        // The refusal count and the preferred cause come from one classification.
        let (refused, admission) = committee_refusals(&responses);
        for (index, response) in responses.into_iter().enumerate() {
            let response = match response {
                Ok(response) => response,
                Err(_) => continue,
            };
            if response.bundle_id != manifest.bundle_id || response.leg_ordinal != ordinal {
                continue;
            }
            let lacks_prepare = response.prepare_certificate.is_none();
            if let Some(prepare) = response.prepare_certificate.as_ref() {
                if validate_phase_certificate_v1(
                    prepare,
                    &expected_prepare_body,
                    ordinal,
                    authority,
                )
                .is_err()
                {
                    continue;
                }
                if expected_prepare.is_some_and(|expected| {
                    !phase_certificates_are_quorum_equivalent_v1(expected, prepare)
                }) {
                    continue;
                }
            }
            let candidate = match phase {
                PrivateSettlementPhaseV1::Prepare => response.prepare_certificate,
                PrivateSettlementPhaseV1::Commit => response.commit_certificate,
            };
            if let Some(candidate) = candidate {
                if validate_phase_certificate_v1(&candidate, &expected, ordinal, authority).is_err()
                {
                    continue;
                }
                // Every valid certificate certifies this exact body and catalog index, so
                // all of them are quorum-equivalent: each reply is one distinct holder.
                retain_canonical_phase_certificate_v1(&mut recovered, candidate);
                holders += 1;
            }
            if lacks_prepare {
                prepare_missing.push(index);
            }
            valid_responses += 1;
        }
        Ok(PrivateSettlementPhaseCustodyV1 {
            certificate: recovered,
            holders,
            answered: valid_responses,
            prepare_missing,
            admission,
            refused,
        })
    }

    /// Recover one exact Prepare QC whose durable custody holds on a committee quorum.
    ///
    /// At least three endpoints must answer. Quorum-equivalent certificates
    /// over the same body are ordered canonically; their signer-set encodings
    /// do not alter the normalized complete-bundle digest. A genuine certificate
    /// returned by fewer than three distinct roster members yields `None`: those
    /// members alone cannot sign Commit, which requires each signer's own durable
    /// Prepare QC. [`Self::recover_or_certify_private_settlement_prepare_v1`]
    /// redistributes such a certificate.
    ///
    /// # Errors
    ///
    /// Fails before any request for a client that is not the manifest sponsor
    /// or unless the endpoints are four distinct valid committee bases, checked
    /// locally; the caller supplies them in authenticated roster order. Then
    /// fails only when a local request worker cannot be started or joined, or
    /// with fewer than three valid endpoint responses, with an observed typed
    /// admission refusal when there is one. A reply for another
    /// bundle or leg, or one carrying a certificate that fails validation, is
    /// excluded rather than failing the read, so one malformed reply beside
    /// three valid ones is tolerated.
    pub fn recover_private_settlement_prepare_certificate_v1(
        &self,
        committee_endpoints: &[Url],
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<Option<PrivateSettlementPhaseCertificateV1>> {
        Ok(self
            .recover_private_settlement_phase_certificate_v1(
                committee_endpoints,
                manifest,
                payload_digest,
                authority,
                PrivateSettlementPhaseRecoveryV1::Prepare,
            )?
            .require_answer_quorum()?
            .quorum_certificate())
    }

    /// Recover one exact durable Commit QC against an already recovered barrier.
    ///
    /// # Errors
    ///
    /// Fails before any request on an invalid barrier, with
    /// [`PrivateSettlementCommitAuthorityError`] for an authority other than the
    /// one the barrier's catalog assigns to this leg, for a client that is not
    /// the manifest sponsor, or unless the endpoints are four distinct valid
    /// committee bases, checked locally; the caller supplies them in
    /// authenticated roster order. Then fails only when a local request worker
    /// cannot be started or joined, or with fewer than three valid endpoint
    /// responses, with an observed typed admission refusal when there is one.
    /// A reply with malformed evidence, a certificate that fails
    /// validation, or a Prepare QC whose certified statement differs from the
    /// barrier's is excluded rather than failing the read, so one such reply
    /// beside three valid ones is tolerated.
    pub fn recover_private_settlement_commit_certificate_v1(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<Option<PrivateSettlementPhaseCertificateV1>> {
        Ok(self
            .commit_custody_v1(committee_endpoints, payload_digest, barrier, authority)?
            .0
            .require_answer_quorum()?
            .certificate)
    }

    // One Commit recovery read of a leg's committee, with that leg's registered Prepare QC.
    fn commit_custody_v1<'barrier>(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &'barrier PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<(
        PrivateSettlementPhaseCustodyV1,
        &'barrier PrivateSettlementPhaseCertificateV1,
    )> {
        validate_prepare_barrier_v1(barrier)?;
        let ordinal =
            private_settlement_leg_ordinal_for_payload_v1(&barrier.manifest, payload_digest)?;
        require_barrier_commit_authority_v1(barrier, ordinal, authority)?;
        let expected_prepare = barrier
            .prepare_certificates
            .get(usize::from(ordinal))
            .ok_or_else(|| eyre!("private-settlement Prepare barrier is incomplete"))?;
        let custody = self.recover_private_settlement_phase_certificate_v1(
            committee_endpoints,
            &barrier.manifest,
            payload_digest,
            authority,
            PrivateSettlementPhaseRecoveryV1::Commit {
                prepared_bundle_digest: barrier.prepared_bundle_digest,
                expected_prepare,
            },
        )?;
        Ok((custody, expected_prepare))
    }

    /// Fan out to all four validators, select exactly three votes canonically,
    /// and hand the QC back to every successfully staged node, requiring three
    /// exact acknowledgements. An acknowledgement is unsigned public status and
    /// does not prove that the member stored the QC.
    ///
    /// Exactly four scoped requests run concurrently and all initiated requests
    /// finish before response selection or certificate handoff. Endpoint order
    /// must exactly match the authority roster. Request failures and an
    /// otherwise valid vote signed by another roster member never count toward
    /// quorum; one such endpoint cannot veto three roster-aligned votes.
    /// On rejection, later endpoints may already hold durable Prepare staging;
    /// recovery remains responsible for that staging and any interrupted QC handoff.
    ///
    /// # Errors
    ///
    /// Fails before any request for a non-four-node roster or endpoints that are
    /// not four distinct valid base URLs. Fails for fewer than three valid
    /// roster-aligned votes ([`PrivateSettlementPhaseQuorumError`], or an
    /// observed typed admission refusal from that pass instead), or fewer than
    /// three exact certificate-handoff acknowledgements.
    pub fn certify_private_settlement_prepare_v1(
        &self,
        committee_endpoints: &[Url],
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        self.certify_private_settlement_prepare_with_recovered_v1(
            committee_endpoints,
            manifest,
            payload_digest,
            authority,
            None,
            false,
        )
    }

    /// Recover an existing Prepare QC or safely create one after checking every node.
    ///
    /// This is the restart-safe counterpart to
    /// [`Self::certify_private_settlement_prepare_v1`]. All four recovery reads
    /// must reach quorum before fresh votes are allowed. A certificate that
    /// three distinct members already report holding is returned from that
    /// read, without new votes or handoffs. A certificate orphaned by an
    /// interrupted prior handoff on fewer members is reused and redistributed,
    /// while another valid signer subset over the same body remains logically
    /// equivalent. The result is returned only after three distinct members
    /// report the certificate durably held.
    ///
    /// # Errors
    ///
    /// Fails under the recovery or certification conditions documented by the
    /// corresponding lower-level methods.
    pub fn recover_or_certify_private_settlement_prepare_v1(
        &self,
        committee_endpoints: &[Url],
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        let custody = self
            .recover_private_settlement_phase_certificate_v1(
                committee_endpoints,
                manifest,
                payload_digest,
                authority,
                PrivateSettlementPhaseRecoveryV1::Prepare,
            )?
            .require_answer_quorum()?;
        // Three members already report an equivalent QC, so Prepare is complete for
        // this leg. No vote is requested: this leg's Prepare route may be closed by now.
        if custody.holders >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
            && let Some(complete) = custody.certificate
        {
            return Ok(complete);
        }
        self.certify_private_settlement_prepare_with_recovered_v1(
            committee_endpoints,
            manifest,
            payload_digest,
            authority,
            custody.certificate,
            true,
        )
    }

    fn certify_private_settlement_prepare_with_recovered_v1(
        &self,
        committee_endpoints: &[Url],
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        recovered: Option<PrivateSettlementPhaseCertificateV1>,
        verify_durable_handoff: bool,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        if committee_endpoints.len() != authority.validators.len() {
            return Err(eyre!(
                "private-settlement Prepare endpoints must match the four-validator roster"
            ));
        }
        let request = self.encode_prepare_vote_v1(manifest, payload_digest, authority)?;
        let body = &request.expected;
        let ordinal = body.leg_ordinal;
        // The validated authority fixes this operation to four roster-indexed
        // requests. Every request is joined before any response is checked,
        // and no QC handoff starts until three roster-aligned votes verify.
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.send_phase_vote_v1(&committee_endpoints[index], &request)
        })?;
        let mut votes = Vec::with_capacity(authority.validators.len());
        let mut responders = Vec::with_capacity(authority.validators.len());
        let mut substituted = Vec::new();
        let admission = committee_admission(&responses);
        for (index, response) in responses.into_iter().enumerate() {
            let Ok(response) = response else {
                continue;
            };
            // A vote verified for another roster member never counts for this
            // endpoint's slot, and its endpoint is not handed the certificate.
            if response.vote.signer != authority.validators[index] {
                substituted.push(index);
                continue;
            }
            votes.push(response.vote);
            responders.push(index);
        }
        // Prepare refusals are not classified: they name no member.
        let selected = canonical_phase_vote_quorum_v1(&votes, &substituted, &[])
            .map_err(|error| admission.map_or(error, eyre::Report::new))?;
        let certificate = if let Some(certificate) = recovered {
            validate_phase_certificate_v1(&certificate, body, ordinal, authority)?;
            certificate
        } else {
            aggregate_phase_votes_v1(body, ordinal, authority, selected)?
        };
        // Every staged responder is asked; three exact acknowledgements suffice.
        let handoffs = collect_private_settlement_committee_responses_v1(|index| {
            if !responders.contains(&index) {
                return Ok(false);
            }
            self.persist_private_settlement_phase_certificate_v1(
                &committee_endpoints[index],
                manifest,
                payload_digest,
                &certificate,
            )?;
            Ok(true)
        })?;
        require_phase_certificate_handoff_quorum_v1(handoffs)?;
        if verify_durable_handoff {
            let confirmed = self
                .recover_private_settlement_prepare_certificate_v1(
                    committee_endpoints,
                    manifest,
                    payload_digest,
                    authority,
                )?
                .ok_or_else(|| eyre!("private-settlement recovered Prepare QC was not durable"))?;
            if !phase_certificates_are_quorum_equivalent_v1(&confirmed, &certificate) {
                return Err(eyre!(
                    "private-settlement recovered Prepare statement did not converge durably"
                ));
            }
        }
        Ok(certificate)
    }

    /// Build the exact complete all-Prepare barrier used by every Commit vote.
    ///
    /// # Errors
    ///
    /// Rejects incomplete, reordered, substituted, or cryptographically invalid material.
    pub fn build_private_settlement_prepare_barrier_v1(
        manifest: AtomicPrivateSettlementV1,
        authority_catalog: &[PrivateSettlementCommitteeAuthorityV1],
        deltas: Vec<PrivateSettlementDeltaV1>,
        prepare_certificates: Vec<PrivateSettlementPhaseCertificateV1>,
    ) -> Result<PrivateSettlementPrepareBarrierV1> {
        let authority_catalog =
            PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, authority_catalog)
                .map_err(|_| eyre!("private-settlement authority catalog is invalid"))?;
        let prepared_bundle_digest = prepared_bundle_digest_v1(
            &manifest,
            &authority_catalog,
            &deltas,
            &prepare_certificates,
        )?;
        let barrier = PrivateSettlementPrepareBarrierV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest,
            authority_catalog,
            deltas,
            prepare_certificates,
            prepared_bundle_digest,
        };
        validate_prepare_barrier_v1(&barrier)?;
        Ok(barrier)
    }

    /// Prepare every canonical participant leg and construct the complete barrier.
    ///
    /// The whole matrix is checked before any request. Legs are then certified within the
    /// bounded leg fan-out (at most four committees together); every started leg joins
    /// before the first failure in leg order is returned.
    ///
    /// # Errors
    ///
    /// Fails before any request on incomplete endpoint/authority/delta matrices
    /// or any leg's invalid endpoint list, and on any per-leg verification,
    /// quorum, or certificate-persistence failure.
    pub fn prepare_private_settlement_bundle_v1(
        &self,
        committee_endpoints: &[Vec<Url>],
        manifest: &AtomicPrivateSettlementV1,
        authority_catalog: &[PrivateSettlementCommitteeAuthorityV1],
        deltas: &[PrivateSettlementDeltaV1],
    ) -> Result<PrivateSettlementPrepareBarrierV1> {
        if committee_endpoints.len() != manifest.legs.len()
            || authority_catalog.len() != manifest.legs.len()
            || deltas.len() != manifest.legs.len()
        {
            return Err(eyre!("private-settlement Prepare matrix is incomplete"));
        }
        // The whole matrix is checked before any committee is asked to stage or vote.
        validate_committee_endpoint_matrix_v1(committee_endpoints)?;
        for (index, delta) in deltas.iter().enumerate() {
            if usize::from(delta.leg_ordinal) != index
                || delta
                    .digest()
                    .map_err(|_| eyre!("private-settlement delta encoding failed"))?
                    != manifest.legs[index].delta_digest
            {
                return Err(eyre!("private-settlement Prepare matrix is substituted"));
            }
        }
        let certificates = collect_private_settlement_legs_v1(manifest.legs.len(), |index| {
            self.certify_private_settlement_prepare_v1(
                &committee_endpoints[index],
                manifest,
                manifest.legs[index].payload_digest,
                &authority_catalog[index],
            )
        })?;
        Self::build_private_settlement_prepare_barrier_v1(
            manifest.clone(),
            authority_catalog,
            deltas.to_vec(),
            certificates,
        )
    }

    /// Restart-safe Prepare certification and complete-barrier reconstruction.
    ///
    /// Every committee is queried to quorum for an orphaned valid Prepare QC
    /// before fresh certification. Quorum-equivalent signer subsets reconstruct
    /// the same normalized prepared-bundle digest after a coordinator restart.
    /// Legs run within the bounded leg fan-out, as in
    /// [`Self::prepare_private_settlement_bundle_v1`].
    ///
    /// # Errors
    ///
    /// Fails before any request on an incomplete or substituted matrix or any
    /// leg's invalid endpoint list, and on any unavailable recovery quorum,
    /// invalid certified statements, or a certification/handoff failure.
    pub fn recover_or_prepare_private_settlement_bundle_v1(
        &self,
        committee_endpoints: &[Vec<Url>],
        manifest: &AtomicPrivateSettlementV1,
        authority_catalog: &[PrivateSettlementCommitteeAuthorityV1],
        deltas: &[PrivateSettlementDeltaV1],
    ) -> Result<PrivateSettlementPrepareBarrierV1> {
        if committee_endpoints.len() != manifest.legs.len()
            || authority_catalog.len() != manifest.legs.len()
            || deltas.len() != manifest.legs.len()
        {
            return Err(eyre!("private-settlement Prepare matrix is incomplete"));
        }
        // The whole matrix is checked before any committee is asked to stage or vote.
        validate_committee_endpoint_matrix_v1(committee_endpoints)?;
        for (index, delta) in deltas.iter().enumerate() {
            if usize::from(delta.leg_ordinal) != index
                || delta
                    .digest()
                    .map_err(|_| eyre!("private-settlement delta encoding failed"))?
                    != manifest.legs[index].delta_digest
            {
                return Err(eyre!("private-settlement Prepare matrix is substituted"));
            }
        }
        let certificates = collect_private_settlement_legs_v1(manifest.legs.len(), |index| {
            self.recover_or_certify_private_settlement_prepare_v1(
                &committee_endpoints[index],
                manifest,
                manifest.legs[index].payload_digest,
                &authority_catalog[index],
            )
        })?;
        Self::build_private_settlement_prepare_barrier_v1(
            manifest.clone(),
            authority_catalog,
            deltas.to_vec(),
            certificates,
        )
    }

    /// Ask one participant endpoint for a Commit vote over the exact complete barrier.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, invalid barrier
    /// material, an authority other than the one the barrier's catalog assigns
    /// to this leg ([`PrivateSettlementCommitAuthorityError`], before any
    /// request), transport rejection, or a malformed or substituted node vote.
    /// The member's uniform `400 private_settlement_phase_rejected` refusal
    /// displays as `private-settlement Commit vote failed:
    /// private_settlement_phase_rejected`.
    pub fn request_private_settlement_commit_vote_v1(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseVoteResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let request = self.encode_commit_vote_v1(payload_digest, barrier, authority)?;
        self.send_phase_vote_v1(endpoint, &request)
    }

    fn encode_commit_vote_v1<'a>(
        &self,
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &'a PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PhaseVoteRequest<'a>> {
        validate_prepare_barrier_v1(barrier)?;
        if barrier.manifest.sponsor() != &self.account {
            return Err(eyre!(
                "private-settlement Commit requires the manifest sponsor"
            ));
        }
        let ordinal =
            private_settlement_leg_ordinal_for_payload_v1(&barrier.manifest, payload_digest)?;
        require_barrier_commit_authority_v1(barrier, ordinal, authority)?;
        let expected = expected_phase_body_v1(
            &barrier.manifest,
            ordinal,
            authority,
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest,
        )?;
        let request = PrivateSettlementCommitVoteRequestV1 {
            payload_digest,
            barrier: barrier.clone(),
        };
        let encoded = norito::json::to_vec(&request)
            .wrap_err("failed to encode private-settlement Commit request")?;
        Ok(PhaseVoteRequest {
            authority,
            expected,
            payload_digest,
            encoded,
        })
    }

    /// Fan out to all four validators, select exactly three Commit votes
    /// canonically, and hand the QC back to every successful responder,
    /// requiring three exact acknowledgements. An acknowledgement is unsigned
    /// public status and does not prove that the member stored the QC.
    ///
    /// A Commit vote needs the member's own durable Prepare QC. As in
    /// [`Self::recover_or_certify_private_settlement_commit_v1`], one custody
    /// read of the committee first selects every valid bound responder that
    /// reports no Prepare QC, and the registered barrier's certificate for this
    /// leg is handed to it. Unlike that collector, this one sets no read
    /// threshold: after a failed or inconclusive read it still asks every member
    /// for a vote. The repair adds no acknowledgement threshold. A member's
    /// failed read or repair is not reported, but a local worker that cannot be
    /// created or joined is an error. A member whose read or repair failed may
    /// still vote if it already holds its Prepare QC, though holding it does not
    /// guarantee a vote, and a successful repair restores only that
    /// prerequisite; Torii checks every other condition. Forming the QC still
    /// takes three exact roster-aligned votes, and completing the handoff three
    /// exact acknowledgements. Statements about individual members assume the
    /// endpoints are in authenticated roster order.
    ///
    /// # Errors
    ///
    /// Fails before any request on an invalid barrier, with
    /// [`PrivateSettlementCommitAuthorityError`] for an authority other than the
    /// one the barrier's catalog assigns to this leg, for a client that is not
    /// the manifest sponsor, or for endpoints that are not four distinct valid
    /// base URLs. Fails for incomplete local Prepare persistence, fewer than three
    /// exact roster-aligned votes ([`PrivateSettlementPhaseQuorumError`], or an
    /// observed typed admission refusal from that pass instead), or fewer than
    /// three exact Commit-QC handoff acknowledgements.
    pub fn certify_private_settlement_commit_v1(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        let (custody, registered_prepare) =
            self.commit_custody_v1(committee_endpoints, payload_digest, barrier, authority)?;
        self.repair_missed_prepare_handoffs_v1(
            committee_endpoints,
            payload_digest,
            barrier,
            registered_prepare,
            &custody.prepare_missing,
        )?;
        self.certify_private_settlement_commit_with_recovered_v1(
            committee_endpoints,
            payload_digest,
            barrier,
            authority,
            None,
            false,
        )
    }

    /// Recover an existing Commit QC or safely create one after checking every node.
    ///
    /// A Commit QC that three distinct members already report holding is
    /// returned from the first read, without repair, votes or handoffs: past this
    /// leg's Commit deadline its members refuse new votes. A QC on fewer members
    /// is redistributed after a successful vote pass, as in
    /// [`Self::recover_or_certify_private_settlement_prepare_v1`].
    ///
    /// A Commit vote needs the member's own durable Prepare QC. This collector
    /// first requires three valid bound replies to its read. Before asking for
    /// votes, every answering member that reports no Prepare QC (for example one
    /// whose Prepare handoff was lost after three others acknowledged) is handed
    /// the registered barrier's certificate for this leg. The repair adds no
    /// acknowledgement threshold. A member's failed repair is not reported, but a
    /// local worker that cannot be created or joined is an error; a member whose
    /// repair failed may still vote if it already holds its Prepare QC. Torii
    /// accepts the repair past the Prepare deadline only inside the Commit
    /// window and only for a certificate quorum-equivalent to the leg's
    /// registered one. Forming a new QC still takes three exact votes, and
    /// completing the handoff three exact acknowledgements.
    ///
    /// # Errors
    ///
    /// Fails before any request with [`PrivateSettlementCommitAuthorityError`]
    /// for an authority other than the one the barrier's catalog assigns to this
    /// leg, and otherwise under the recovery or certification conditions
    /// documented by the corresponding lower-level methods.
    pub fn recover_or_certify_private_settlement_commit_v1(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        let (custody, registered_prepare) =
            self.commit_custody_v1(committee_endpoints, payload_digest, barrier, authority)?;
        let custody = custody.require_answer_quorum()?;
        if custody.holders >= usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
            && let Some(complete) = custody.certificate
        {
            return Ok(complete);
        }
        self.repair_missed_prepare_handoffs_v1(
            committee_endpoints,
            payload_digest,
            barrier,
            registered_prepare,
            &custody.prepare_missing,
        )?;
        self.certify_private_settlement_commit_with_recovered_v1(
            committee_endpoints,
            payload_digest,
            barrier,
            authority,
            custody.certificate,
            true,
        )
    }

    // Hand the registered barrier's Prepare QC for this leg to each listed member: a valid
    // bound responder that reported none, such as a staged member whose Prepare handoff was
    // lost. Best effort: a failed repair is not reported and sets no acknowledgement
    // threshold. The member still votes if it already holds the QC (a lost acknowledgement
    // can follow a successful write), and the vote and handoff quorums decide as without it.
    fn repair_missed_prepare_handoffs_v1(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        registered_prepare: &PrivateSettlementPhaseCertificateV1,
        missing: &[usize],
    ) -> Result<()> {
        if missing.is_empty() {
            return Ok(());
        }
        let _repairs = collect_private_settlement_committee_responses_v1(|index| {
            if missing.contains(&index) {
                self.persist_private_settlement_phase_certificate_v1(
                    &committee_endpoints[index],
                    &barrier.manifest,
                    payload_digest,
                    registered_prepare,
                )?;
            }
            Ok(())
        })?;
        Ok(())
    }

    fn certify_private_settlement_commit_with_recovered_v1(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        recovered: Option<PrivateSettlementPhaseCertificateV1>,
        verify_durable_handoff: bool,
    ) -> Result<PrivateSettlementPhaseCertificateV1> {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        if committee_endpoints.len() != authority.validators.len() {
            return Err(eyre!(
                "private-settlement Commit endpoints must match the four-validator roster"
            ));
        }
        let request = self.encode_commit_vote_v1(payload_digest, barrier, authority)?;
        let body = &request.expected;
        let ordinal = body.leg_ordinal;
        let mut votes = Vec::with_capacity(authority.validators.len());
        let mut responders = Vec::with_capacity(authority.validators.len());
        let mut substituted = Vec::new();
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.send_phase_vote_v1(&committee_endpoints[index], &request)
        })?;
        let admission = committee_admission(&responses);
        let mut rejected = Vec::new();
        for (index, response) in responses.into_iter().enumerate() {
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    // Named in the error only; a refusal never counts as a vote.
                    if error.is::<PrivateSettlementCommitVoteRejectedV1>() {
                        rejected.push(index);
                    }
                    continue;
                }
            };
            // As for Prepare: another member's vote is excluded, never counted.
            if response.vote.signer != authority.validators[index] {
                substituted.push(index);
                continue;
            }
            votes.push(response.vote);
            responders.push(index);
        }
        let selected = canonical_phase_vote_quorum_v1(&votes, &substituted, &rejected)
            .map_err(|error| admission.map_or(error, eyre::Report::new))?;
        let certificate = if let Some(certificate) = recovered {
            validate_phase_certificate_v1(&certificate, body, ordinal, authority)?;
            certificate
        } else {
            aggregate_phase_votes_v1(body, ordinal, authority, selected)?
        };
        // Every staged responder is asked; three exact acknowledgements suffice.
        let handoffs = collect_private_settlement_committee_responses_v1(|index| {
            if !responders.contains(&index) {
                return Ok(false);
            }
            self.persist_private_settlement_phase_certificate_v1(
                &committee_endpoints[index],
                &barrier.manifest,
                payload_digest,
                &certificate,
            )?;
            Ok(true)
        })?;
        require_phase_certificate_handoff_quorum_v1(handoffs)?;
        if verify_durable_handoff {
            let confirmed = self
                .recover_private_settlement_commit_certificate_v1(
                    committee_endpoints,
                    payload_digest,
                    barrier,
                    authority,
                )?
                .ok_or_else(|| eyre!("private-settlement recovered Commit QC was not durable"))?;
            if !phase_certificates_are_quorum_equivalent_v1(&confirmed, &certificate) {
                return Err(eyre!(
                    "private-settlement recovered Commit statement did not converge durably"
                ));
            }
        }
        Ok(certificate)
    }

    /// Commit every participant leg against one exact complete Prepare barrier.
    ///
    /// Every leg's authority resolves before any request. Legs are then certified within
    /// the bounded leg fan-out (at most four committees together); every started leg joins
    /// before the first failure in leg order is returned.
    ///
    /// # Errors
    ///
    /// Fails before any request on an incomplete endpoint matrix or any leg's
    /// invalid endpoint list, and on any per-leg Commit quorum or persistence error.
    pub fn commit_private_settlement_bundle_v1(
        &self,
        committee_endpoints: &[Vec<Url>],
        barrier: &PrivateSettlementPrepareBarrierV1,
    ) -> Result<Vec<PrivateSettlementPhaseCertificateV1>> {
        validate_prepare_barrier_v1(barrier)?;
        if committee_endpoints.len() != barrier.manifest.legs.len() {
            return Err(eyre!("private-settlement Commit matrix is incomplete"));
        }
        // Every leg's endpoints and authority are checked before any committee is
        // asked for a Commit vote.
        validate_committee_endpoint_matrix_v1(committee_endpoints)?;
        let authorities = (0..committee_endpoints.len())
            .map(|index| {
                barrier
                    .authority_catalog
                    .authority_for_leg(&barrier.manifest, index)
                    .map_err(|_| eyre!("private-settlement authority catalog is invalid"))
            })
            .collect::<Result<Vec<_>>>()?;
        collect_private_settlement_legs_v1(committee_endpoints.len(), |index| {
            self.certify_private_settlement_commit_v1(
                &committee_endpoints[index],
                barrier.manifest.legs[index].payload_digest,
                barrier,
                &authorities[index],
            )
        })
    }

    /// Restart-safe Commit certification for every participant leg.
    ///
    /// Every four-validator committee is queried to quorum for orphaned durable
    /// QCs before any fresh Commit certificate is created. Legs run within the
    /// bounded leg fan-out, as in [`Self::commit_private_settlement_bundle_v1`].
    ///
    /// # Errors
    ///
    /// Fails before any request on an incomplete endpoint matrix or any leg's
    /// invalid endpoint list, and on any per-leg recovery, certification,
    /// substitution, or persistence error.
    pub fn recover_or_commit_private_settlement_bundle_v1(
        &self,
        committee_endpoints: &[Vec<Url>],
        barrier: &PrivateSettlementPrepareBarrierV1,
    ) -> Result<Vec<PrivateSettlementPhaseCertificateV1>> {
        validate_prepare_barrier_v1(barrier)?;
        if committee_endpoints.len() != barrier.manifest.legs.len() {
            return Err(eyre!("private-settlement Commit matrix is incomplete"));
        }
        // Every leg's endpoints and authority are checked before any committee is
        // asked for a Commit vote.
        validate_committee_endpoint_matrix_v1(committee_endpoints)?;
        let authorities = (0..committee_endpoints.len())
            .map(|index| {
                barrier
                    .authority_catalog
                    .authority_for_leg(&barrier.manifest, index)
                    .map_err(|_| eyre!("private-settlement authority catalog is invalid"))
            })
            .collect::<Result<Vec<_>>>()?;
        collect_private_settlement_legs_v1(committee_endpoints.len(), |index| {
            self.recover_or_certify_private_settlement_commit_v1(
                &committee_endpoints[index],
                barrier.manifest.legs[index].payload_digest,
                barrier,
                &authorities[index],
            )
        })
    }

    /// Construct the exact sponsor-signed global all-Prepare registration request.
    ///
    /// This control carrier must reach global finality before any participant
    /// committee is asked for a Commit vote. It uses the manifest's bounded
    /// public fee intent through the ordinary transaction admission path; no
    /// fee-free control-plane exception is constructed.
    ///
    /// # Errors
    ///
    /// Rejects an invalid or incomplete barrier, sponsor/network/fee
    /// substitution, signing or canonical encoding failure, a direct
    /// instruction over the limit, and a signed carrier that admission would
    /// refuse: its canonical frame or its reserved Finalize/Abort continuation
    /// exceeds `max_carrier_bytes`.
    pub fn build_private_settlement_prepare_registration_request_v1(
        &self,
        barrier: &PrivateSettlementPrepareBarrierV1,
        max_carrier_bytes: u64,
    ) -> Result<PrivateSettlementBundleSubmitRequestV1> {
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("private-settlement V1 carrier ceiling fits u64");
        if !(1..=hard_max).contains(&max_carrier_bytes) {
            return Err(eyre!(
                "private-settlement governed carrier byte limit is invalid"
            ));
        }
        validate_prepare_barrier_v1(barrier)?;
        validate_private_settlement_sponsor_context_v1(
            &barrier.manifest,
            &self.network_id,
            &self.account,
            "private-settlement Prepare registration sponsor or network binding is invalid",
        )?;
        let instruction = RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone());
        let instruction_bytes = u64::try_from(
            norito::encode_canonical(&instruction)
                .map_err(|_| eyre!("private-settlement Prepare registration encoding failed"))?
                .len(),
        )
        .map_err(|_| eyre!("private-settlement Prepare registration is too large"))?;
        if instruction_bytes > max_carrier_bytes {
            return Err(eyre!(
                "private-settlement Prepare registration exceeds the governed byte limit"
            ));
        }
        let expected_manifest = barrier.manifest.clone();
        let transaction = {
            let account = self.account_client()?;
            account
                .prepare_transaction(crate::client::AccountTransactionDraft::new(
                    [InstructionBox::from(instruction)],
                    expected_manifest.public_fee_intent.clone(),
                    Metadata::default(),
                ))
                .and_then(|payload| account.sign_transaction(payload))
        }?;
        let signed_manifest = exact_private_settlement_carrier_v1(&transaction)?;
        if signed_manifest != &expected_manifest
            || transaction.network_id() != Some(&expected_manifest.network_id)
            || transaction.authority() != expected_manifest.sponsor()
            || transaction.fee_payment_intent() != &expected_manifest.public_fee_intent
        {
            return Err(eyre!(
                "private-settlement Prepare registration signed carrier binding is invalid"
            ));
        }
        let wire_bytes = transaction
            .encode_wire_v1()
            .map_err(|_| {
                eyre!("private-settlement Prepare registration transaction encoding failed")
            })?
            .len();
        if !carrier_within_admission_limit_v1(&transaction, wire_bytes, max_carrier_bytes) {
            return Err(eyre!(
                "private-settlement Prepare registration signed carrier exceeds the governed byte limit"
            ));
        }
        Ok(PrivateSettlementBundleSubmitRequestV1 { transaction })
    }

    /// Submit the exact all-Prepare control-lock carrier and wait for global
    /// state-resolved `Applied` finality.
    ///
    /// Commit fanout must start only after this method returns successfully;
    /// committee Commit voters consult the replicated lock and therefore
    /// reject an admission-only or cache-only registration.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as
    /// [`Self::build_private_settlement_prepare_registration_request_v1`] and
    /// [`Self::submit_private_settlement_bundle_v1`]. After Torii accepts the
    /// submission, the error chain tells the two remaining failures apart:
    ///
    /// - [`TransactionFinalityFailure`]: the registration was rejected or
    ///   expired in global State. It can no longer become `Applied`.
    /// - [`TransactionDispatchOutcomeUnknownError`]: the wait ended without a
    ///   final answer, for example at the end of `wait_options`. The
    ///   registration can still become `Applied`. Wait for the transaction hash
    ///   that the error carries, or read the bundle status. Do not call this
    ///   method again: it signs a new transaction, which pays its own fee.
    pub fn register_private_settlement_prepare_and_wait_v1(
        &self,
        barrier: &PrivateSettlementPrepareBarrierV1,
        max_carrier_bytes: u64,
        wait_options: TransactionWaitOptions,
    ) -> Result<PrivateSettlementBundleSubmitResponseV1> {
        let request = self
            .build_private_settlement_prepare_registration_request_v1(barrier, max_carrier_bytes)?;
        let identity =
            TransactionDispatchOutcomeUnknownIdentity::for_transaction(&request.transaction);
        let accepted = self.submit_private_settlement_bundle_v1(&request)?;
        self.wait_for_transaction_applied(request.transaction.hash(), wait_options)
            .map_err(|error| {
                finalize_transaction_confirmation_error(error, Some(&identity.into()))
            })?;
        Ok(accepted)
    }

    /// Construct one exact sponsor-signed public abort-marker request.
    ///
    /// The returned request contains only the immutable public manifest and
    /// non-sensitive reason class. Submit it through
    /// [`Self::submit_private_settlement_bundle_v1`]. Torii and consensus apply
    /// the authoritative-height rule: `Expired` is admissible only after the
    /// manifest expiry, while the other reason classes are admissible only
    /// through expiry.
    ///
    /// `max_carrier_bytes` is the caller's local allowance for the carrier's
    /// canonical signed frame, as for `PrivateSettlementRequest::new`. It is not
    /// the governed Register limit: admission takes Finalize and Abort under the
    /// fixed cleanup frame (`PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1`)
    /// whatever that limit is, so passing it here could refuse a cleanup that
    /// admission accepts. The canonical boxed abort instruction, and then the
    /// canonical frame of the actual signed transaction, are held to the fixed
    /// cleanup frame within the allowance before the request is returned.
    ///
    /// # Errors
    ///
    /// Rejects an allowance of zero or above the V1 receipt ceiling, an invalid
    /// manifest, sponsor/network/fee substitution, signing or canonical encoding
    /// failure, or a carrier whose instruction or signed frame exceeds the fixed
    /// cleanup frame within the allowance.
    pub fn build_private_settlement_abort_request_v1(
        &self,
        manifest: &AtomicPrivateSettlementV1,
        reason: PrivateSettlementAbortReasonV1,
        max_carrier_bytes: u64,
    ) -> Result<PrivateSettlementBundleSubmitRequestV1> {
        let limit = private_settlement_cleanup_carrier_limit_v1(max_carrier_bytes)?;
        manifest
            .validate()
            .map_err(|_| eyre!("private-settlement abort manifest is invalid"))?;
        validate_private_settlement_sponsor_context_v1(
            manifest,
            &self.network_id,
            &self.account,
            "private-settlement abort sponsor or network binding is invalid",
        )?;

        let instruction = AbortAtomicPrivateSettlementV1::new(manifest.clone(), reason);
        let boxed_instruction = InstructionBox::from(instruction);
        let instruction_bytes = u64::try_from(
            norito::encode_canonical(&boxed_instruction)
                .map_err(|_| eyre!("private-settlement abort carrier encoding failed"))?
                .len(),
        )
        .map_err(|_| eyre!("private-settlement abort carrier is too large"))?;
        if instruction_bytes > limit {
            return Err(eyre!(
                "private-settlement abort carrier exceeds the cleanup frame within the allowance"
            ));
        }

        let expected_manifest = manifest.clone();
        let transaction = {
            let account = self.account_client()?;
            account
                .prepare_transaction(crate::client::AccountTransactionDraft::new(
                    [boxed_instruction],
                    expected_manifest.public_fee_intent.clone(),
                    Metadata::default(),
                ))
                .and_then(|payload| account.sign_transaction(payload))
        }?;
        let signed_manifest = exact_private_settlement_carrier_v1(&transaction)?;
        if signed_manifest != &expected_manifest
            || transaction.network_id() != Some(&expected_manifest.network_id)
            || transaction.authority() != expected_manifest.sponsor()
            || transaction.fee_payment_intent() != &expected_manifest.public_fee_intent
        {
            return Err(eyre!(
                "private-settlement abort signed carrier binding is invalid"
            ));
        }
        let wire_bytes = transaction
            .encode_wire_v1()
            .map_err(|_| eyre!("private-settlement abort transaction encoding failed"))?
            .len();
        if !carrier_within_admission_limit_v1(&transaction, wire_bytes, limit) {
            return Err(eyre!(
                "private-settlement abort signed carrier exceeds the cleanup frame within the allowance"
            ));
        }
        Ok(PrivateSettlementBundleSubmitRequestV1 { transaction })
    }

    /// Construct the exact sponsor-signed global finalization request for one complete barrier.
    ///
    /// `max_carrier_bytes` is the caller's local allowance for the carrier's
    /// canonical signed frame, as for `PrivateSettlementRequest::new`. It is not
    /// the governed Register limit: admission takes Finalize and Abort under the
    /// fixed cleanup frame (`PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1`)
    /// whatever that limit is, so passing it here could refuse a cleanup that
    /// admission accepts. The boxed finalization instruction, and then the
    /// canonical frame of the actual signed transaction, are held to the fixed
    /// cleanup frame within the allowance before the request is returned.
    ///
    /// # Errors
    ///
    /// Rejects an allowance of zero or above the V1 receipt ceiling, an
    /// incomplete or substituted barrier, any missing, duplicated, reordered,
    /// mis-bound, or unauthenticated Commit certificate, a sponsor/network/fee
    /// mismatch, signing or encoding failure, or a carrier whose instruction or
    /// signed frame exceeds the fixed cleanup frame within the allowance.
    pub fn build_private_settlement_finalization_request_v1(
        &self,
        barrier: &PrivateSettlementPrepareBarrierV1,
        commit_certificates: &[PrivateSettlementPhaseCertificateV1],
        max_carrier_bytes: u64,
    ) -> Result<PrivateSettlementBundleSubmitRequestV1> {
        let limit = private_settlement_cleanup_carrier_limit_v1(max_carrier_bytes)?;
        validate_prepare_barrier_v1(barrier)?;
        validate_private_settlement_sponsor_context_v1(
            &barrier.manifest,
            &self.network_id,
            &self.account,
            "private-settlement finalization sponsor or network binding is invalid",
        )?;
        let bundle = build_private_settlement_commit_bundle_v1(barrier, commit_certificates)?;
        let instruction_bytes = u64::try_from(
            bundle
                .canonical_carrier_bytes_len()
                .map_err(|_| eyre!("private-settlement finalization carrier encoding failed"))?,
        )
        .map_err(|_| eyre!("private-settlement finalization carrier is too large"))?;
        if instruction_bytes > limit {
            return Err(eyre!(
                "private-settlement finalization carrier exceeds the cleanup frame within the allowance"
            ));
        }

        let expected_manifest = barrier.manifest.clone();
        let transaction = {
            let account = self.account_client()?;
            account
                .prepare_transaction(crate::client::AccountTransactionDraft::new(
                    [InstructionBox::from(
                        FinalizeAtomicPrivateSettlementV1::new(bundle),
                    )],
                    expected_manifest.public_fee_intent.clone(),
                    Metadata::default(),
                ))
                .and_then(|payload| account.sign_transaction(payload))
        }?;
        let signed_manifest = exact_private_settlement_carrier_v1(&transaction)?;
        if signed_manifest != &expected_manifest
            || transaction.network_id() != Some(&expected_manifest.network_id)
            || transaction.authority() != expected_manifest.sponsor()
            || transaction.fee_payment_intent() != &expected_manifest.public_fee_intent
        {
            return Err(eyre!(
                "private-settlement finalization signed carrier binding is invalid"
            ));
        }
        let wire_bytes = transaction
            .encode_wire_v1()
            .map_err(|_| eyre!("private-settlement finalization transaction encoding failed"))?
            .len();
        if !carrier_within_admission_limit_v1(&transaction, wire_bytes, limit) {
            return Err(eyre!(
                "private-settlement finalization signed carrier exceeds the cleanup frame within the allowance"
            ));
        }
        Ok(PrivateSettlementBundleSubmitRequestV1 { transaction })
    }

    /// Upload one encrypted, fixed-shape settlement leg with sponsor authentication.
    ///
    /// # Errors
    ///
    /// Fails on local structural inconsistency, request signing/transport failure,
    /// Torii rejection, or a substituted response identity.
    pub fn upload_private_settlement_leg_v1(
        &self,
        request: &PrivateSettlementLegUploadRequestV1,
    ) -> Result<PrivateSettlementLegUploadResponseV1> {
        self.upload_private_settlement_leg_to_v1(&self.torii_url, request)
    }

    /// Upload one certified leg to a selected participant endpoint.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, and under the same
    /// conditions as [`Self::upload_private_settlement_leg_v1`]. A `409
    /// private_settlement_conflict` answer, from a member that already holds other material
    /// for this record, fails with the message
    /// `private-settlement leg upload failed: private_settlement_conflict`.
    pub fn upload_private_settlement_leg_to_v1(
        &self,
        endpoint: &Url,
        request: &PrivateSettlementLegUploadRequestV1,
    ) -> Result<PrivateSettlementLegUploadResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = self.encode_private_settlement_upload_v1(request)?;
        self.send_private_settlement_upload_v1(endpoint, request, &body)
    }

    // These checks depend only on the original sponsor and leg, never the destination.
    fn encode_private_settlement_upload_v1(
        &self,
        request: &PrivateSettlementLegUploadRequestV1,
    ) -> Result<Vec<u8>> {
        request
            .manifest
            .validate()
            .map_err(|_| eyre!("private-settlement leg upload is invalid"))?;
        request
            .payload
            .validate_against(&request.manifest, &request.audit_policy)
            .map_err(|_| eyre!("private-settlement leg upload is invalid"))?;
        validate_availability_certificate_v1(
            &request.payload.availability,
            &request.committee_authority,
        )
        .map_err(|_| eyre!("private-settlement leg upload is invalid"))?;
        if request.manifest.sponsor() != &self.account {
            return Err(eyre!(
                "private-settlement leg upload requires the manifest sponsor"
            ));
        }
        norito::json::to_vec(request).wrap_err("failed to encode private-settlement leg upload")
    }

    // Both callers validate endpoints before preparing the body. Each attempt still signs
    // its own URL and checks the reply against the leg that supplied these exact bytes.
    fn send_private_settlement_upload_v1(
        &self,
        endpoint: &Url,
        request: &PrivateSettlementLegUploadRequestV1,
        body: &[u8],
    ) -> Result<PrivateSettlementLegUploadResponseV1> {
        let url = join_torii_url(endpoint, "v1/nexus/private-settlements/legs");
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .account_signed_request(HttpMethod::POST, url.clone(), body.to_vec())?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        if private_settlement_conflict_v1(&response) {
            return Err(eyre::Report::new(PrivateSettlementLegUploadConflictV1));
        }
        let decoded: PrivateSettlementLegUploadResponseV1 =
            Self::decode_private_settlement_response_v1(
                &response,
                "private-settlement leg upload failed",
            )?;
        if decoded.bundle_id != request.manifest.bundle_id
            || decoded.payload_digest != request.payload.availability.body.payload_digest
            || decoded.leg_ordinal != request.payload.statement.leg_ordinal
        {
            return Err(eyre!(
                "private-settlement leg upload response is substituted"
            ));
        }
        Ok(decoded)
    }

    /// Certify every leg, finalize one common manifest, and promote each leg on a healthy quorum.
    ///
    /// `committee_endpoints[leg][validator]` is aligned with the canonical leg
    /// ordinal and that leg's four-validator authority roster. Exactly three
    /// shares per leg are aggregated after all four endpoints have been tried;
    /// the completed sidecar is then submitted to every available responder.
    /// The leg set is checked before any request. Legs are certified, and then
    /// promoted, within the bounded leg fan-out (at most four committees
    /// together): every certificate exists before any promotion, and every
    /// started leg joins before the first failure in leg order is returned.
    ///
    /// # Errors
    ///
    /// Fails on inconsistent provisional manifests or endpoint matrices (any
    /// leg's invalid endpoint list fails before any request), insufficient
    /// shares, final manifest validation, or fewer than `q = n - f`
    /// exact upload acknowledgements for any leg. These acknowledgements are a
    /// transport preflight; the independent Prepare QC remains protocol authority.
    pub fn certify_and_upload_private_settlement_legs_v1(
        &self,
        materials: &[PrivateSettlementProvisionalLegMaterialV1],
        committee_endpoints: &[Vec<Url>],
    ) -> Result<Vec<PrivateSettlementLegUploadResponseV1>> {
        let first = materials
            .first()
            .ok_or_else(|| eyre!("private-settlement provisional leg set is empty"))?;
        if materials.len() != first.manifest.legs.len()
            || committee_endpoints.len() != materials.len()
        {
            return Err(eyre!(
                "private-settlement provisional leg set is incomplete"
            ));
        }
        first
            .manifest
            .validate_provisional()
            .map_err(|_| eyre!("private-settlement provisional manifest is invalid"))?;
        // The whole leg set and every leg's endpoints are checked before any
        // committee receives provisional material.
        validate_committee_endpoint_matrix_v1(committee_endpoints)?;
        for (index, material) in materials.iter().enumerate() {
            if material.manifest != first.manifest
                || usize::from(material.statement.leg_ordinal) != index
            {
                return Err(eyre!(
                    "private-settlement provisional leg set is inconsistent"
                ));
            }
        }
        // Every leg's certificate is complete before any leg is promoted.
        let certificates = collect_private_settlement_legs_v1(materials.len(), |index| {
            self.certify_private_settlement_leg_availability_v1(
                &committee_endpoints[index],
                &materials[index],
            )
        })?;
        self.promote_private_settlement_legs_v1(materials, &certificates, committee_endpoints)
    }

    // Promote the original exact availability snapshot using q = n - f bound endpoint
    // acknowledgements as transport preflight. These unsigned acknowledgements are not
    // committee authority: Prepare independently verifies the proof and obtains its QC.
    // Original availability signers are not a mandatory later liveness set.
    fn promote_private_settlement_legs_v1(
        &self,
        materials: &[PrivateSettlementProvisionalLegMaterialV1],
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
        committee_endpoints: &[Vec<Url>],
    ) -> Result<Vec<PrivateSettlementLegUploadResponseV1>> {
        let legs = (0..materials.len()).collect::<Vec<_>>();
        self.promote_selected_legs_v1(materials, certificates, committee_endpoints, &legs)
    }

    /// Promote only the listed legs, in the order given, each to its whole committee under
    /// the promotion quorum rule. The final manifest and every leg's endpoint list are still
    /// checked over the whole bundle before any request.
    fn promote_selected_legs_v1(
        &self,
        materials: &[PrivateSettlementProvisionalLegMaterialV1],
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
        committee_endpoints: &[Vec<Url>],
        legs: &[usize],
    ) -> Result<Vec<PrivateSettlementLegUploadResponseV1>> {
        let selection = legs.iter().map(|leg| (*leg, None)).collect::<Vec<_>>();
        let (answers, result) = self
            .promote_leg_members_v1(
                AvailabilityMaterials::Direct(materials),
                certificates,
                committee_endpoints,
                &selection,
            )
            .into_parts();
        result?;
        Ok(answers
            .into_iter()
            .flat_map(|leg| leg.acknowledged)
            .map(|(_, response)| response)
            .collect())
    }

    /// Promote the listed legs, in the order given, and return each leg's answers beside the
    /// promotion's selected result: the acknowledgements with the acknowledging member's
    /// roster index, and the members that refused it with the store conflict, of every leg
    /// whose committee requests ran, whether or not that leg or a sibling then failed. A leg
    /// listed with `None` is promoted to its whole committee under the promotion quorum rule:
    /// `n - f` acknowledgements, with at most one rehydration of each failed endpoint, else the
    /// preferred admission refusal or the first failure. A leg listed with members is sent one
    /// upload per listed member, and a shortfall there is no failure: the caller already holds
    /// the acknowledgements it counts. Those uploads get no rehydration unless they are a
    /// challenge (`rehydrate`): then a listed member whose upload fails other than by
    /// [`PrivateSettlementLegUploadConflictV1`] or an admission refusal gets one availability
    /// request with the original material, under the whole-committee path's signer check, and,
    /// when it answers, one more upload. The final manifest and every leg's endpoint list are
    /// still checked over the whole bundle before any request.
    fn promote_leg_members_v1(
        &self,
        source: AvailabilityMaterials<'_>,
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
        committee_endpoints: &[Vec<Url>],
        selection: &[(usize, Option<PrivateSettlementMemberUploadsV1>)],
    ) -> PrivateSettlementPromotionV1 {
        let answers = PrivateSettlementPromotionAnswersV1::new(selection.len());
        let result = self.promote_recorded_legs_v1(
            source,
            certificates,
            committee_endpoints,
            selection,
            &answers,
        );
        PrivateSettlementPromotionV1 {
            legs: answers.into_legs(),
            result,
        }
    }

    // [`Self::promote_leg_members_v1`], recording every member's definitive answer in `answers`
    // as its upload returns.
    fn promote_recorded_legs_v1(
        &self,
        source: AvailabilityMaterials<'_>,
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
        committee_endpoints: &[Vec<Url>],
        selection: &[(usize, Option<PrivateSettlementMemberUploadsV1>)],
        answers: &PrivateSettlementPromotionAnswersV1,
    ) -> Result<()> {
        let final_manifest =
            private_settlement_manifest_with_availability_v1(source, certificates)?;
        let materials = source.legs();
        validate_private_settlement_sponsor_context_v1(
            &final_manifest,
            &self.network_id,
            &self.account,
            "private-settlement promotion sponsor or network binding is invalid",
        )?;
        if committee_endpoints.len() != materials.len() {
            return Err(eyre!(
                "private-settlement promotion endpoint matrix is incomplete"
            ));
        }
        for (material, endpoints) in materials.iter().zip(committee_endpoints) {
            validate_private_settlement_committee_endpoints_v1(endpoints)?;
            if endpoints.len() != material.committee_authority.validators.len() {
                return Err(eyre!(
                    "private-settlement promotion endpoints do not match authority"
                ));
            }
        }
        if selection.iter().any(|(leg, members)| {
            *leg >= materials.len()
                || members.as_ref().is_some_and(|uploads| {
                    uploads
                        .members
                        .iter()
                        .any(|member| *member >= committee_endpoints[*leg].len())
                })
        }) {
            return Err(eyre!(
                "private-settlement promotion names no such leg or member"
            ));
        }
        // Each leg promotes to its own committee; legs overlap within the bounded leg
        // fan-out, and every started leg joins before any result is returned. Each member's
        // definitive answer is recorded as its upload returns, so a leg that falls short and
        // a sibling's failure leave every answer already received in `answers`.
        collect_private_settlement_legs_v1(selection.len(), |selected| {
            let (leg, members) = (selection[selected].0, selection[selected].1.as_ref());
            let (material, certificate, endpoints) = (
                &materials[leg],
                &certificates[leg],
                &committee_endpoints[leg],
            );
            if members.is_some_and(|uploads| uploads.members.is_empty()) {
                return Ok(());
            }
            let request = PrivateSettlementLegUploadRequestV1 {
                manifest: final_manifest.clone(),
                audit_policy: material.audit_policy.clone(),
                committee_authority: material.committee_authority.clone(),
                payload: material.payload_with_certificate(certificate.clone()),
            };
            // Rehydration restores the same original material. It never changes the
            // final certificate or sponsor, so even a second attempt uses these bytes.
            let body = self.encode_private_settlement_upload_v1(&request)?;
            let upload = |index: usize| {
                answers.record(
                    selected,
                    index,
                    self.send_private_settlement_upload_v1(&endpoints[index], &request, &body),
                )
            };
            // The entire endpoint matrix was validated before dispatch. Prepare the
            // original provisional bytes once per challenged leg, only on demand.
            // Every endpoint still gets its own signed request and checked response.
            let provisional = std::sync::LazyLock::new(|| {
                self.encode_private_settlement_availability_request_v1(material)
            });
            let rehydrate = |index: usize| -> Result<_> {
                let bytes = provisional.as_ref().map_err(|error| *error)?;
                let hydrated = self.send_private_settlement_availability_request_v1(
                    &endpoints[index],
                    material,
                    bytes,
                )?;
                if hydrated.share.signer != material.committee_authority.validators[index] {
                    return Ok(None);
                }
                upload(index).map(Some)
            };
            if let Some(uploads) = members {
                // A failed upload here is no failure: only its definitive answer is kept. A
                // challenge rehydrates a listed member at most once, and only after an upload
                // that failed other than by the store conflict or an admission refusal: the
                // exact original material, the whole-committee path's signer check, and then
                // one more upload, whose answer replaces the first.
                collect_private_settlement_committee_responses_v1(|index| {
                    if !uploads.members.contains(&index) {
                        return Ok(None);
                    }
                    match upload(index) {
                        Err(error)
                            if uploads.rehydrate
                                && !error.is::<PrivateSettlementLegUploadConflictV1>()
                                && !error.is::<PrivateSettlementAdmissionError>() =>
                        {
                            rehydrate(index)
                        }
                        answered => answered.map(Some),
                    }
                })?;
                return Ok(());
            }
            let n = material.committee_authority.validators.len();
            let required = n - (n - 1) / 3;
            let mut promoted = 0;
            let mut failures = Vec::with_capacity(n);
            let mut rehydratable = Vec::with_capacity(n);
            let mut acknowledged = Vec::with_capacity(n);
            let uploaded = collect_private_settlement_committee_responses_v1(upload)?;
            for (index, response) in uploaded.into_iter().enumerate() {
                match response {
                    Ok(_) => promoted += 1,
                    Err(error) => {
                        // Missing original material can be repaired. Admission refusals
                        // have their own retry rules and cannot establish missing custody.
                        if !error.is::<PrivateSettlementAdmissionError>() {
                            rehydratable.push(index);
                        }
                        failures.push((index, error));
                    }
                }
            }
            if promoted < required && promoted + rehydratable.len() >= required {
                // A returned replica may have missed the original provisional upload.
                // Rehydrate only failed endpoints, with the exact original material,
                // at most once per replica in this call. A verified new share confirms
                // its identity/custody but is never selected into a new certificate. A
                // rehydrated member's answer replaces its first one.
                let rehydrated = collect_private_settlement_committee_responses_v1(|index| {
                    if !rehydratable.contains(&index) {
                        return Ok(None);
                    }
                    rehydrate(index)
                })?;
                for (index, result) in rehydrated.into_iter().enumerate() {
                    match result {
                        Ok(Some(_)) => {
                            promoted += 1;
                            acknowledged.push(index);
                        }
                        Err(error) => failures.push((index, error)),
                        Ok(None) => {}
                    }
                }
            }
            if promoted < required {
                let causes = PrivateSettlementCommitteeFailuresV1::latest(&failures, &acknowledged);
                if let Some(refusal) = preferred_admission(failures.iter().map(|(_, error)| error))
                {
                    return Err(eyre!(causes).wrap_err(refusal));
                }
                let error = failures
                    .into_iter()
                    .next()
                    .map_or_else(|| eyre!("private-settlement promotion has no quorum"), |(_, error)| error);
                return Err(error).wrap_err(causes).wrap_err(format!("private-settlement promotion acknowledgements unavailable ({promoted}/{required})"));
            }
            Ok(())
        })
        .map(drop)
    }

    /// Read one account-authenticated, redacted leg lifecycle projection.
    ///
    /// # Errors
    ///
    /// Fails on request signing/transport failure, Torii rejection, or a
    /// malformed/substituted status response.
    pub fn private_settlement_leg_status_v1(
        &self,
        payload_digest: Hash,
    ) -> Result<PrivateSettlementLegStatusResponseV1> {
        let path = private_settlement_resource_path_v1("legs", &payload_digest, "/status");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .account_signed_request(HttpMethod::GET, url.clone(), Vec::new())?
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement leg status failed",
        )?;
        validate_leg_status_response_v1(payload_digest, &decoded)?;
        Ok(decoded)
    }

    /// Recover exact locally durable Prepare and Commit QCs from one participant node.
    ///
    /// This sponsor-authenticated read is intended for coordinator restart
    /// recovery. It returns only public quorum material and never proof bytes,
    /// capsules, approvals, or audit plaintext.
    ///
    /// # Errors
    ///
    /// Fails on an invalid endpoint base before any request, request
    /// signing/transport failure, authorization denial, or a
    /// malformed/substituted recovery response.
    pub fn private_settlement_phase_certificates_from_v1(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
    ) -> Result<PrivateSettlementPhaseCertificatesResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let path =
            private_settlement_resource_path_v1("legs", &payload_digest, "/phase-certificates");
        let url = join_torii_url(endpoint, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .account_signed_request(HttpMethod::GET, url.clone(), Vec::new())?
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement phase-certificate recovery failed",
        )?;
        validate_phase_certificates_response_v1(payload_digest, &decoded)?;
        Ok(decoded)
    }

    /// Recover exact locally durable Prepare and Commit QCs from the default Torii node.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as
    /// [`Self::private_settlement_phase_certificates_from_v1`].
    pub fn private_settlement_phase_certificates_v1(
        &self,
        payload_digest: Hash,
    ) -> Result<PrivateSettlementPhaseCertificatesResponseV1> {
        self.private_settlement_phase_certificates_from_v1(&self.torii_url, payload_digest)
    }

    /// Fetch proof material as one exact committee validator identity.
    ///
    /// Encrypted capsule bytes are never returned by this route.
    ///
    /// # Errors
    ///
    /// Fails on identity signing/transport failure, authorization denial, or a
    /// malformed/substituted proof view.
    pub fn private_settlement_committee_proof_v1(
        &self,
        payload_digest: Hash,
        validator_key: &KeyPair,
    ) -> Result<PrivateSettlementCommitteeProofResponseV1> {
        let path = private_settlement_resource_path_v1("legs", &payload_digest, "/committee-proof");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .identity_signed_request(validator_key, HttpMethod::GET, url.clone(), Vec::new())?
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement committee proof fetch failed",
        )?;
        validate_private_settlement_committee_proof_response_v1(
            &self.network_id,
            payload_digest,
            &decoded,
        )
        .map_err(|_| eyre!("private-settlement committee response is invalid or substituted"))?;
        Ok(decoded)
    }

    /// Fetch, as one exact committee validator identity, the material that
    /// `endpoint`'s availability share covers, whether or not that validator
    /// promoted its record.
    ///
    /// The request names the exact final manifest and the availability
    /// certificate it binds for the leg; the response is checked against both,
    /// so a responder can return only the bytes the certificate covers.
    /// Encrypted capsule bytes are never returned.
    ///
    /// # Errors
    ///
    /// Fails on identity signing/transport failure, authorization denial or
    /// unavailability, or a malformed/substituted retained view.
    pub fn private_settlement_retained_proof_from_v1(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
        request: &PrivateSettlementRetainedProofRequestV1,
        validator_key: &KeyPair,
    ) -> Result<PrivateSettlementRetainedProofResponseV1> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode private-settlement retained proof request")?;
        let path = private_settlement_resource_path_v1("legs", &payload_digest, "/retained-proof");
        let url = join_torii_url(endpoint, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .identity_signed_request(
                    validator_key,
                    HttpMethod::POST,
                    url.clone(),
                    body.clone(),
                )?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement retained proof fetch failed",
        )?;
        validate_private_settlement_retained_proof_response_v1(
            &self.network_id,
            payload_digest,
            request,
            &decoded,
        )
        .map_err(|_| eyre!("private-settlement retained view is invalid or substituted"))?;
        Ok(decoded)
    }

    /// Fetch, as a governed auditor, the retained encrypted capsule that
    /// `endpoint`'s availability share covers, whether or not that validator
    /// promoted its record.
    ///
    /// The request names the exact final manifest, the certificate it binds for
    /// the leg and the current governed policy authorizing the read. Proof bytes
    /// are absent. As for [`Self::private_settlement_auditor_capsule_from_v1`],
    /// the signer's key must be a governed auditor key not reused by the
    /// committee.
    ///
    /// # Errors
    ///
    /// Fails on identity signing/transport failure, authorization denial or
    /// unavailability, or a malformed/substituted retained view.
    pub fn private_settlement_retained_capsule_from_v1<S>(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
        request: &PrivateSettlementRetainedCapsuleRequestV1,
        auditor_signer: &S,
    ) -> Result<PrivateSettlementRetainedCapsuleResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        validate_private_settlement_endpoint_v1(endpoint)?;
        request
            .audit_policy
            .validate()
            .map_err(|_| eyre!("private-settlement auditor access policy is invalid"))?;
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode private-settlement retained capsule request")?;
        let path =
            private_settlement_resource_path_v1("legs", &payload_digest, "/retained-capsule");
        let url = join_torii_url(endpoint, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .identity_signed_request_with_signer(
                    auditor_signer,
                    HttpMethod::POST,
                    url.clone(),
                    body.clone(),
                )?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement retained capsule fetch failed",
        )?;
        validate_private_settlement_retained_capsule_response_v1(
            &self.network_id,
            payload_digest,
            request,
            &decoded,
        )
        .map_err(|_| eyre!("private-settlement retained view is invalid or substituted"))?;
        Ok(decoded)
    }

    /// Fetch one padded encrypted capsule from an exact committee endpoint.
    ///
    /// `auditor_signer` may be supplied by a deployment-owned signing service.
    /// Its advertised key must be an exact governed auditor signing key and
    /// must not be reused by the participant committee.
    ///
    /// # Errors
    ///
    /// Fails on identity signing/transport failure, authorization denial, or a
    /// malformed/substituted auditor view.
    pub fn private_settlement_auditor_capsule_from_v1<S>(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
        request: &PrivateSettlementAuditorCapsuleRequestV1,
        auditor_signer: &S,
    ) -> Result<PrivateSettlementAuditorCapsuleResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        let auditor_signing_key = auditor_signer.public_key().clone();
        validate_private_settlement_endpoint_v1(endpoint)?;
        request
            .audit_policy
            .validate()
            .map_err(|_| eyre!("private-settlement auditor access policy is invalid"))?;
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode private-settlement auditor capsule request")?;
        let path = private_settlement_resource_path_v1("legs", &payload_digest, "/audit-capsule");
        let url = join_torii_url(endpoint, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .identity_signed_request_with_signer(
                    auditor_signer,
                    HttpMethod::POST,
                    url.clone(),
                    body.clone(),
                )?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement auditor capsule fetch failed",
        )?;
        validate_private_settlement_auditor_capsule_response_v1(
            &self.network_id,
            payload_digest,
            request,
            &decoded,
        )
        .map_err(|_| eyre!("private-settlement auditor response is invalid or substituted"))?;
        validate_private_settlement_auditor_identity_v1(&auditor_signing_key, &decoded)
            .map_err(|_| eyre!("private-settlement auditor response is invalid or substituted"))?;
        Ok(decoded)
    }

    fn private_settlement_auditor_capsule_quorum_inner_v1<S>(
        &self,
        committee_endpoints: &[Url],
        expected_authority: Option<&PrivateSettlementCommitteeAuthorityV1>,
        payload_digest: Hash,
        request: &PrivateSettlementAuditorCapsuleRequestV1,
        auditor_signer: &S,
    ) -> Result<PrivateSettlementAuditorCapsuleResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        if let Some(authority) = expected_authority {
            validate_private_settlement_authority_cryptography_v1(authority)
                .map_err(|_| eyre!("private-settlement expected committee authority is invalid"))?;
            if authority.validators.len() != committee_endpoints.len() {
                return Err(eyre!(
                    "private-settlement auditor endpoints must match the expected authority roster"
                ));
            }
        }

        let mut candidates = Vec::with_capacity(committee_endpoints.len());
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.private_settlement_auditor_capsule_from_v1(
                &committee_endpoints[index],
                payload_digest,
                request,
                auditor_signer,
            )
        })?;
        let admission = committee_admission(&responses);
        let failures = PrivateSettlementCommitteeFailuresV1::of_responses(&responses);
        for (endpoint_index, response) in responses.into_iter().enumerate() {
            let Ok(response) = response else {
                continue;
            };
            let mut canonical_view = response.view_digest_material();
            canonical_view.authoritative_height = 0;
            if matches!(
                response.lifecycle,
                PrivateSettlementLifecycleDtoV1::Collecting
                    | PrivateSettlementLifecycleDtoV1::Audited
            ) {
                canonical_view.lifecycle_code =
                    PrivateSettlementLifecycleDtoV1::Collecting.attestation_code();
            }
            let encoded = norito::encode_canonical(&canonical_view)
                .map_err(|_| eyre!("private-settlement auditor quorum response is invalid"))?;
            candidates.push(PrivateSettlementAuthenticatedQuorumCandidateV1 {
                endpoint_index,
                authority: response.committee_authority.clone(),
                responder: response.responder_attestation.body.responder.clone(),
                canonical_view: encoded,
                authoritative_height: response.authoritative_height,
                response,
            });
        }
        select_private_settlement_authenticated_quorum_v1(expected_authority, candidates)
            .map_err(|missing| failures.explain(missing, admission))
    }

    /// Fetch one authority-pinned committee-quorum auditor view.
    ///
    /// Exactly four distinct endpoints must be aligned with the ordered
    /// `expected_authority.validators` roster. Every accepted response carries
    /// a purpose-separated BLS attestation by the validator at that endpoint's
    /// roster index. At least three views must be identical after normalizing
    /// the approval-retry lifecycle and height; the returned view is the
    /// actually signed middle-height response, so no authenticated field is
    /// rewritten after verification.
    ///
    /// # Errors
    ///
    /// Fails on malformed endpoints or fewer than three exact, unique,
    /// authority- and roster-aligned authenticated views. Substituted,
    /// misaligned, and duplicate responses are excluded from the quorum.
    pub fn private_settlement_auditor_capsule_quorum_for_authority_v1<S>(
        &self,
        committee_endpoints: &[Url],
        expected_authority: &PrivateSettlementCommitteeAuthorityV1,
        payload_digest: Hash,
        request: &PrivateSettlementAuditorCapsuleRequestV1,
        auditor_signer: &S,
    ) -> Result<PrivateSettlementAuditorCapsuleResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        self.private_settlement_auditor_capsule_quorum_inner_v1(
            committee_endpoints,
            Some(expected_authority),
            payload_digest,
            request,
            auditor_signer,
        )
    }

    /// Fetch an authenticated quorum without an external authority trust anchor.
    ///
    /// This compatibility surface verifies node signatures and endpoint/roster
    /// alignment, but learns the authority from the responses themselves. It
    /// is unsuitable for production coordination; production callers must use
    /// [`Self::private_settlement_auditor_capsule_quorum_for_authority_v1`]
    /// with a separately governed authority record.
    ///
    /// # Errors
    ///
    /// Fails under the same response, identity, and quorum checks as the pinned
    /// method, except that no external authority equality check is possible.
    pub fn private_settlement_auditor_capsule_quorum_v1<S>(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        request: &PrivateSettlementAuditorCapsuleRequestV1,
        auditor_signer: &S,
    ) -> Result<PrivateSettlementAuditorCapsuleResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        self.private_settlement_auditor_capsule_quorum_inner_v1(
            committee_endpoints,
            None,
            payload_digest,
            request,
            auditor_signer,
        )
    }

    /// Fetch one padded encrypted capsule from the default Torii endpoint.
    ///
    /// This software-key compatibility adapter delegates to
    /// [`Self::private_settlement_auditor_capsule_from_v1`].
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as the endpoint-aware method.
    pub fn private_settlement_auditor_capsule_v1(
        &self,
        payload_digest: Hash,
        request: &PrivateSettlementAuditorCapsuleRequestV1,
        auditor_signing_key: &KeyPair,
    ) -> Result<PrivateSettlementAuditorCapsuleResponseV1> {
        self.private_settlement_auditor_capsule_from_v1(
            &self.torii_url,
            payload_digest,
            request,
            &BorrowedKeyPairIdentityRequestSignerV1::new(auditor_signing_key),
        )
    }

    /// Submit one auditor approval to one self-authenticating endpoint.
    ///
    /// `auditor_signer` authenticates the transport request. The client first
    /// verifies that the already purpose-separated approval signature was made
    /// by the same advertised key. The response signature and self-asserted
    /// authority are verified, but this single-endpoint compatibility method
    /// has no external authority/endpoint trust anchor and is not a production
    /// quorum coordination surface.
    ///
    /// # Errors
    ///
    /// Fails on identity mismatch, request signing/transport failure, Torii
    /// rejection, or a malformed/substituted acknowledgement.
    pub fn submit_private_settlement_audit_approval_to_v1<S>(
        &self,
        endpoint: &Url,
        payload_digest: Hash,
        auditor_signer: &S,
        request: &PrivateSettlementAuditApprovalRequestV1,
    ) -> Result<PrivateSettlementAuditApprovalResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        let auditor_signing_key = auditor_signer.public_key().clone();
        validate_private_settlement_endpoint_v1(endpoint)?;
        validate_private_settlement_audit_approval_request_identity_v1(
            &self.network_id,
            &auditor_signing_key,
            request,
        )?;
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode private-settlement auditor approval")?;
        let path = private_settlement_resource_path_v1("legs", &payload_digest, "/audit-approvals");
        let url = join_torii_url(endpoint, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .identity_signed_request_with_signer(
                    auditor_signer,
                    HttpMethod::POST,
                    url.clone(),
                    body.clone(),
                )?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded: PrivateSettlementAuditApprovalResponseV1 =
            Self::decode_private_settlement_response_v1(
                &response,
                "private-settlement auditor approval failed",
            )?;
        validate_private_settlement_audit_approval_response_v1(payload_digest, request, &decoded)
            .map_err(|_| eyre!("private-settlement auditor approval response is substituted"))?;
        Ok(decoded)
    }

    fn submit_private_settlement_audit_approval_quorum_inner_v1<S>(
        &self,
        committee_endpoints: &[Url],
        expected_authority: Option<&PrivateSettlementCommitteeAuthorityV1>,
        payload_digest: Hash,
        auditor_signer: &S,
        request: &PrivateSettlementAuditApprovalRequestV1,
    ) -> Result<PrivateSettlementAuditApprovalResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        validate_private_settlement_committee_endpoints_v1(committee_endpoints)?;
        if let Some(authority) = expected_authority {
            validate_private_settlement_authority_cryptography_v1(authority)
                .map_err(|_| eyre!("private-settlement expected committee authority is invalid"))?;
            if authority.validators.len() != committee_endpoints.len() {
                return Err(eyre!(
                    "private-settlement approval endpoints must match the expected authority roster"
                ));
            }
        }
        let auditor_signing_key = auditor_signer.public_key().clone();
        validate_private_settlement_audit_approval_request_identity_v1(
            &self.network_id,
            &auditor_signing_key,
            request,
        )?;
        let mut candidates = Vec::with_capacity(committee_endpoints.len());
        let responses = collect_private_settlement_committee_responses_v1(|index| {
            self.submit_private_settlement_audit_approval_to_v1(
                &committee_endpoints[index],
                payload_digest,
                auditor_signer,
                request,
            )
        })?;
        let admission = committee_admission(&responses);
        let failures = PrivateSettlementCommitteeFailuresV1::of_responses(&responses);
        for (endpoint_index, response) in responses.into_iter().enumerate() {
            let Ok(response) = response else {
                continue;
            };
            let mut canonical_view = response.acknowledgement_digest_material();
            canonical_view.authoritative_height = 0;
            canonical_view.newly_recorded = false;
            let encoded = norito::encode_canonical(&canonical_view)
                .map_err(|_| eyre!("private-settlement approval acknowledgement is invalid"))?;
            candidates.push(PrivateSettlementAuthenticatedQuorumCandidateV1 {
                endpoint_index,
                authority: response.committee_authority.clone(),
                responder: response.responder_attestation.body.responder.clone(),
                canonical_view: encoded,
                authoritative_height: response.authoritative_height,
                response,
            });
        }
        select_private_settlement_authenticated_quorum_v1(expected_authority, candidates)
            .map_err(|missing| failures.explain(missing, admission))
    }

    /// Submit one approval to an authority-pinned four-validator committee.
    ///
    /// All four distinct endpoints must be ordered like
    /// `expected_authority.validators`. Every accepted acknowledgement is
    /// purpose-separated, BLS-authenticated by the exact endpoint responder,
    /// and counted at most once. One unavailable or substituted endpoint is
    /// excluded without vetoing three exact roster-aligned acknowledgements.
    /// `newly_recorded` and authoritative height are retry observations: they
    /// are normalized only for quorum grouping, and an actually signed
    /// middle-height response is returned unchanged.
    ///
    /// # Errors
    ///
    /// Fails before dispatch for malformed endpoints, authority, or approval
    /// identity, or after all attempts when fewer than three exact unique
    /// authenticated acknowledgements exist.
    pub fn submit_private_settlement_audit_approval_quorum_for_authority_v1<S>(
        &self,
        committee_endpoints: &[Url],
        expected_authority: &PrivateSettlementCommitteeAuthorityV1,
        payload_digest: Hash,
        auditor_signer: &S,
        request: &PrivateSettlementAuditApprovalRequestV1,
    ) -> Result<PrivateSettlementAuditApprovalResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        self.submit_private_settlement_audit_approval_quorum_inner_v1(
            committee_endpoints,
            Some(expected_authority),
            payload_digest,
            auditor_signer,
            request,
        )
    }

    /// Submit one approval quorum without an external authority trust anchor.
    ///
    /// This compatibility surface verifies response signatures and internally
    /// self-asserted rosters, but it is unsuitable for production coordination.
    /// Production callers must use
    /// [`Self::submit_private_settlement_audit_approval_quorum_for_authority_v1`].
    ///
    /// # Errors
    ///
    /// Fails under the same response and quorum checks as the authority-pinned
    /// method, except external authority equality cannot be established.
    pub fn submit_private_settlement_audit_approval_quorum_v1<S>(
        &self,
        committee_endpoints: &[Url],
        payload_digest: Hash,
        auditor_signer: &S,
        request: &PrivateSettlementAuditApprovalRequestV1,
    ) -> Result<PrivateSettlementAuditApprovalResponseV1>
    where
        S: IdentityRequestSignerV1 + ?Sized,
    {
        self.submit_private_settlement_audit_approval_quorum_inner_v1(
            committee_endpoints,
            None,
            payload_digest,
            auditor_signer,
            request,
        )
    }

    /// Submit one approval through the software key to the default Torii endpoint.
    ///
    /// This compatibility adapter delegates to
    /// [`Self::submit_private_settlement_audit_approval_to_v1`] and is likewise
    /// unsuitable as a production quorum trust anchor.
    ///
    /// # Errors
    ///
    /// Fails under the same conditions as the endpoint-aware method.
    pub fn submit_private_settlement_audit_approval_v1(
        &self,
        payload_digest: Hash,
        auditor_signing_key: &KeyPair,
        request: &PrivateSettlementAuditApprovalRequestV1,
    ) -> Result<PrivateSettlementAuditApprovalResponseV1> {
        self.submit_private_settlement_audit_approval_to_v1(
            &self.torii_url,
            payload_digest,
            &BorrowedKeyPairIdentityRequestSignerV1::new(auditor_signing_key),
            request,
        )
    }

    /// Submit one exact sponsor-signed global Prepare-lock, finalization, or abort carrier.
    ///
    /// # Errors
    ///
    /// Fails before dispatch if the transaction is not the exact direct carrier
    /// for this client sponsor, or after dispatch if Torii returns a substituted
    /// carrier identity.
    pub fn submit_private_settlement_bundle_v1(
        &self,
        request: &PrivateSettlementBundleSubmitRequestV1,
    ) -> Result<PrivateSettlementBundleSubmitResponseV1> {
        let manifest = exact_private_settlement_carrier_v1(&request.transaction)?;
        if manifest.sponsor() != &self.account
            || request.transaction.authority() != &self.account
            || request.transaction.fee_payment_intent() != &manifest.public_fee_intent
        {
            return Err(eyre!(
                "private-settlement bundle carrier sponsor binding is invalid"
            ));
        }
        let expected_bundle = manifest.bundle_id;
        let expected_carrier = Hash::from(request.transaction.hash());
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode private-settlement bundle carrier")?;
        let url = join_torii_url(&self.torii_url, "v1/nexus/private-settlements/bundles");
        // This route forwards to ordinary transaction ingress. An HTTP refusal
        // cannot prove the signed carrier never reached it. Its workflow owns replay.
        let response = self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1),
        )?;
        let decoded: PrivateSettlementBundleSubmitResponseV1 =
            Self::decode_private_settlement_accepted_response_v1(
                &response,
                "private-settlement bundle submission failed",
            )?;
        if decoded.bundle_id != expected_bundle || decoded.carrier_id != expected_carrier {
            return Err(eyre!("private-settlement bundle response is substituted"));
        }
        Ok(decoded)
    }

    /// Read the public allowlisted lifecycle for one bundle.
    ///
    /// # Errors
    ///
    /// Fails on transport/Torii error or a malformed/substituted status.
    pub fn private_settlement_bundle_status_v1(
        &self,
        bundle_id: Hash,
    ) -> Result<PrivateSettlementBundleStatusResponseV1> {
        let path = private_settlement_resource_path_v1("bundles", &bundle_id, "");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .request_without_iroha_identity_auth(HttpMethod::GET, url.clone())
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement bundle status failed",
        )?;
        validate_bundle_status_response_v1(bundle_id, &decoded)?;
        Ok(decoded)
    }

    /// Read the public terminal receipt or pending marker for one bundle.
    ///
    /// # Errors
    ///
    /// Fails on transport/Torii error or a malformed/substituted receipt.
    pub fn private_settlement_bundle_receipt_v1(
        &self,
        bundle_id: Hash,
    ) -> Result<PrivateSettlementBundleReceiptResponseV1> {
        let path = private_settlement_resource_path_v1("bundles", &bundle_id, "/receipt");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_private_settlement_builder_v1(|| {
            Ok(self
                .request_without_iroha_identity_auth(HttpMethod::GET, url.clone())
                .header("Accept", APPLICATION_JSON))
        })?;
        let decoded = Self::decode_private_settlement_response_v1(
            &response,
            "private-settlement bundle receipt failed",
        )?;
        validate_bundle_receipt_response_v1(bundle_id, &decoded)?;
        Ok(decoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::evidence_http_tests::{
        SnapshotStore, base_url, client_with_base_url, respond_with, with_mock_http,
    };
    use crate::client::tests::assert_canonical_account_signed_request;
    use iroha_data_model::nexus::{
        PRIVATE_SETTLEMENT_BLS_BYTES_V1, PrivateSettlementBlsSignatureV1,
        PrivateSettlementMemberSignatureV1, PrivateSettlementMlDsa65SignatureV1,
        PrivateSettlementRouteV1,
    };

    fn corrupt_bls_v1(signature: &mut PrivateSettlementBlsSignatureV1) {
        let mut bytes = signature.as_bytes().to_vec();
        bytes[0] ^= 1;
        *signature = PrivateSettlementBlsSignatureV1::try_from_slice(&bytes).expect("same width");
    }

    fn corrupt_ml_dsa_v1(signature: &mut PrivateSettlementMlDsa65SignatureV1) {
        let mut bytes = signature.as_bytes().to_vec();
        bytes[0] ^= 1;
        *signature =
            PrivateSettlementMlDsa65SignatureV1::try_from_slice(&bytes).expect("same width");
    }

    /// Flip one bit of a member signature in whichever suite it is.
    pub(super) fn corrupt_member_signature_v1(signature: &mut PrivateSettlementMemberSignatureV1) {
        match signature {
            PrivateSettlementMemberSignatureV1::BlsNormal(signature) => corrupt_bls_v1(signature),
            PrivateSettlementMemberSignatureV1::MlDsa65(signature) => corrupt_ml_dsa_v1(signature),
        }
    }

    /// Flip one bit of a quorum signature in whichever suite it is.
    pub(super) fn corrupt_quorum_signature_v1(signature: &mut PrivateSettlementQuorumSignatureV1) {
        match signature {
            PrivateSettlementQuorumSignatureV1::BlsNormal(signature) => corrupt_bls_v1(signature),
            PrivateSettlementQuorumSignatureV1::MlDsa65(quorum) => {
                corrupt_ml_dsa_v1(&mut quorum.signatures[0]);
            }
        }
    }
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
    use iroha_test_samples::private_settlement::{
        availability_material_fixture_v1, finalization_authority_v1, finalization_manifest_v1,
    };
    use std::{
        num::NonZeroU64,
        sync::{Arc, Mutex},
    };

    /// Requires every four requests of one phase to be in flight together.
    #[derive(Default)]
    pub(super) struct CommitteeOverlap {
        entered: Mutex<BTreeMap<&'static str, usize>>,
        changed: std::sync::Condvar,
        timed_out: std::sync::atomic::AtomicBool,
    }
    impl CommitteeOverlap {
        // A bounded gate makes sequential dispatch fail instead of deadlocking the suite.
        pub(super) fn enter(&self, phase: &'static str) -> Result<()> {
            let mut entered = self.entered.lock().expect("committee overlap count");
            let count = entered.entry(phase).or_default();
            *count += 1;
            let target = count.div_ceil(4) * 4;
            self.changed.notify_all();
            let (entered, _) = self
                .changed
                .wait_timeout_while(entered, Duration::from_secs(5), |entered| {
                    entered[phase] < target
                })
                .expect("committee overlap wait");
            if entered[phase] < target {
                self.timed_out
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                return Err(eyre!("all four {phase} requests must overlap"));
            }
            Ok(())
        }
    }

    #[test]
    fn fanout_workers_answer_the_blocking_call_guard_like_the_calling_thread() {
        let committee = || {
            collect_private_settlement_committee_responses_v1(|_| {
                Ok(crate::blocking::reject_inside_async_runtime().is_err())
            })
            .expect("every committee worker starts and is joined")
            .into_iter()
            .map(|refused| refused.expect("the probe never fails"))
            .collect::<Vec<_>>()
        };
        // A leg worker's own committee workers inherit the context the leg entered.
        let legs = || {
            collect_private_settlement_legs_v1(6, |_| {
                Ok((
                    crate::blocking::reject_inside_async_runtime().is_err(),
                    committee(),
                ))
            })
            .expect("every leg worker starts and is joined")
        };
        assert!(crate::blocking::reject_inside_async_runtime().is_ok());
        assert_eq!(
            committee(),
            [false; 4],
            "outside a runtime neither the caller nor a worker is refused"
        );
        assert_eq!(legs(), vec![(false, vec![false; 4]); 6]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("fixture runtime");
        let _context = runtime.enter();
        assert!(crate::blocking::reject_inside_async_runtime().is_err());
        assert_eq!(
            committee(),
            [true; 4],
            "a request refused on the calling thread stays refused on its worker"
        );
        assert_eq!(legs(), vec![(true, vec![true; 4]); 6]);
    }

    #[test]
    fn concurrent_fanouts_send_nothing_when_the_calling_thread_is_refused() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, leg.ordinal);
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let transport = with_mock_http(
            respond_with(
                &snapshots,
                Response::builder()
                    .status(StatusCode::OK)
                    .body(Vec::new())
                    .expect("fixture response"),
            ),
            |transport| transport,
        );
        let client = client.with_test_http_transport(transport);
        let endpoints = committee_endpoint_fixture_v1();
        // The blocking-call guard refuses every request issued on this thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("fixture runtime");
        let _context = runtime.enter();
        let availability = client
            .certify_private_settlement_leg_availability_v1(
                &availability_endpoints_fixture_v1(),
                &material,
            )
            .expect_err("every availability request is refused");
        let availability = format!("{availability:#}");
        assert!(availability.contains("valid_shares=0"));
        for index in 0..4 {
            assert!(availability.contains(&format!("roster[{index}]=transport_blocking_guard")));
        }
        assert!(
            client
                .recover_private_settlement_commit_certificate_v1(
                    &endpoints,
                    leg.payload_digest,
                    &barrier,
                    &authority,
                )
                .expect_err("every recovery read is refused")
                .to_string()
                .contains("three valid committee responses")
        );
        assert!(
            client
                .certify_private_settlement_commit_v1(
                    &endpoints,
                    leg.payload_digest,
                    &barrier,
                    &authority,
                )
                .expect_err("every Commit vote request is refused")
                .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                .is_some_and(|error| error.verified_votes() == 0)
        );
        assert!(
            client
                .commit_private_settlement_bundle_v1(
                    &vec![endpoints; barrier.manifest.legs.len()],
                    &barrier,
                )
                .expect_err("every leg's Commit vote requests are refused")
                .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                .is_some_and(|error| error.verified_votes() == 0)
        );
        assert!(
            snapshots.lock().expect("snapshots").is_empty(),
            "no worker sends a request the calling thread is refused"
        );
    }

    #[test]
    fn committee_request_fanout_overlaps_and_restores_reverse_completion_order() {
        use std::sync::mpsc;
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let (release_tx, release_rx): (Vec<_>, Vec<_>) =
            (0..4).map(|_| mpsc::channel::<()>()).unzip();
        let release_rx = release_rx.into_iter().map(Mutex::new).collect::<Vec<_>>();
        let timeout = Duration::from_secs(5);
        let responses = std::thread::scope(|scope| {
            let controller = scope.spawn(move || {
                let started = (0..4)
                    .map(|_| started_rx.recv_timeout(timeout).expect("all four overlap"))
                    .collect::<BTreeSet<_>>();
                assert_eq!(started, BTreeSet::from([0, 1, 2, 3]));
                for index in (0..4).rev() {
                    release_tx[index].send(()).expect("release live request");
                    assert_eq!(
                        finished_rx.recv_timeout(timeout).expect("request finished"),
                        index
                    );
                }
            });
            let responses = collect_private_settlement_committee_responses_v1(|index| {
                started_tx.send(index).expect("controller exists");
                release_rx[index]
                    .lock()
                    .expect("release receiver")
                    .recv_timeout(timeout)
                    .expect("controller releases request");
                finished_tx
                    .send(index)
                    .expect("controller observes completion");
                if index == 1 {
                    Err(eyre!("ordinary request rejection"))
                } else {
                    Ok(index)
                }
            });
            controller.join().expect("completion controller");
            responses.expect("all request owners joined")
        });
        assert_eq!(responses.len(), 4);
        assert_eq!(*responses[0].as_ref().expect("roster zero"), 0);
        assert!(
            responses[1]
                .as_ref()
                .expect_err("request rejection retained")
                .to_string()
                .contains("ordinary request rejection")
        );
        assert_eq!(*responses[2].as_ref().expect("roster two"), 2);
        assert_eq!(*responses[3].as_ref().expect("roster three"), 3);
    }

    #[test]
    fn committee_request_fanout_joins_every_worker_after_an_early_panic() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Finished<'a>(&'a AtomicUsize, usize);
        impl Drop for Finished<'_> {
            fn drop(&mut self) {
                self.0.fetch_or(1 << self.1, Ordering::SeqCst);
            }
        }
        let finished = AtomicUsize::new(0);
        let result = collect_private_settlement_committee_responses_v1(|index| {
            let _finished = Finished(&finished, index);
            assert_ne!(index, 0, "intentional request-worker panic");
            Ok(index)
        });
        assert!(
            result
                .expect_err("worker panic must fail closed")
                .to_string()
                .contains("request worker panicked")
        );
        assert_eq!(
            finished.load(Ordering::SeqCst),
            0b1111,
            "a returned error must not detach any initiated request"
        );
    }

    #[test]
    fn prepare_vote_fanout_preserves_quorum_rejection_and_durable_recovery() {
        // Each case uses the real request/response validation and BLS signatures
        // through the existing client-owned mock transport, without a network.
        // Case 4 recovers a QC held by two members and redistributes it; case 7
        // recovers one that four members hold, which completes Prepare at once.
        for case in 0..8 {
            let client = client_with_base_url(base_url());
            let (manifest, _) = finalization_manifest_v1(&client.network_id, &client.account);
            let (authority, keys) = finalization_authority_v1(manifest.legs[0].route, 0);
            let payload_digest = manifest.legs[0].payload_digest;
            let body = expected_phase_body_v1(
                &manifest,
                0,
                &authority,
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_digest_v1(),
            )
            .expect("valid Prepare body");
            let votes = phase_votes_v1(&authority, &keys, &body, &[0, 1, 2, 3]);
            let recovered = aggregate_phase_votes_v1(
                &body,
                0,
                &authority,
                &phase_votes_v1(&authority, &keys, &body, &[0, 1, 3]),
            )
            .expect("independent recovered signer subset");
            let responses = votes
                .iter()
                .enumerate()
                .map(|(index, vote)| {
                    let mut vote = vote.clone();
                    if case == 2 && index == 0 {
                        corrupt_member_signature_v1(&mut vote.signature);
                    }
                    if case == 3 && index == 0 {
                        // Valid cryptography from the wrong roster endpoint is excluded;
                        // with another request below unavailable, two aligned votes remain.
                        vote = votes[1].clone();
                    }
                    let mut response = PrivateSettlementPhaseVoteResponseV1 {
                        bundle_id: manifest.bundle_id,
                        payload_digest,
                        leg_ordinal: 0,
                        vote,
                    };
                    if case == 2 && index == 2 {
                        response.payload_digest = Hash::new(b"substituted-response-payload");
                    }
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", APPLICATION_JSON)
                        .body(norito::json::to_vec(&response).expect("vote response JSON"))
                        .expect("vote HTTP response")
                })
                .collect::<Vec<_>>();
            let ack = PrivateSettlementPhaseCertificateResponseV1 {
                bundle_id: manifest.bundle_id,
                payload_digest,
                leg_ordinal: 0,
                phase: PrivateSettlementPhaseV1::Prepare,
                lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
            };
            let recovery_response = PrivateSettlementPhaseCertificatesResponseV1 {
                bundle_id: manifest.bundle_id,
                payload_digest,
                leg_ordinal: 0,
                lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
                prepare_certificate: Some(recovered.clone()),
                commit_certificate: None,
            };
            let events = Arc::new(Mutex::new(Vec::new()));
            let observed = Arc::clone(&events);
            let handed_off = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&handed_off);
            let handed_to = Arc::new(Mutex::new(BTreeSet::new()));
            let stored = Arc::clone(&handed_to);
            let endpoints = committee_endpoint_fixture_v1();
            let overlap = CommitteeOverlap::default();
            let result = with_mock_http(
                move |snapshot| {
                    let index = usize::from(snapshot.url.port().expect("fixture port") - 24_000);
                    if case == 0 || case == 4 {
                        let phase = if snapshot.url.path().ends_with("/prepare-votes") {
                            "vote"
                        } else if snapshot.url.path().ends_with("/phases/certificates") {
                            "persist"
                        } else {
                            "recover"
                        };
                        overlap.enter(phase)?;
                    }
                    if snapshot.url.path().ends_with("/prepare-votes") {
                        observed.lock().expect("event log").push(("vote", index));
                        if (case == 1 && index == 1) || (case == 3 && index == 3) {
                            return Err(eyre!("unavailable fixture endpoint"));
                        }
                        return Ok(responses[index].clone());
                    }
                    if snapshot.url.path().ends_with("/phases/certificates") {
                        observed.lock().expect("event log").push(("persist", index));
                        let request: PrivateSettlementPhaseCertificateRequestV1 =
                            norito::json::from_slice(&snapshot.body)
                                .expect("exact QC handoff request");
                        recorded
                            .lock()
                            .expect("handoff log")
                            .push(request.certificate);
                        stored.lock().expect("handoff members").insert(index);
                        let mut response = ack;
                        if case == 5 && index == 2 {
                            response.lifecycle = PrivateSettlementLifecycleDtoV1::Audited;
                        }
                        return Ok(Response::builder()
                            .status(StatusCode::OK)
                            .header("Content-Type", APPLICATION_JSON)
                            .body(norito::json::to_vec(&response).expect("handoff JSON"))
                            .expect("handoff response"));
                    }
                    assert!(snapshot.url.path().ends_with("/phase-certificates"));
                    observed.lock().expect("event log").push(("recover", index));
                    let mut response = recovery_response.clone();
                    if case == 6 && index >= 2 {
                        response.payload_digest = Hash::new(b"recovery-quorum-rejected");
                    }
                    // Members 2 and 3 hold the orphaned QC only once it is handed to them.
                    if case == 4
                        && index >= 2
                        && !stored.lock().expect("handoff members").contains(&index)
                    {
                        response.prepare_certificate = None;
                    }
                    Ok(Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", APPLICATION_JSON)
                        .body(norito::json::to_vec(&response).expect("recovery JSON"))
                        .expect("recovery response"))
                },
                |transport| {
                    let client = client.clone().with_test_http_transport(transport);
                    if case == 4 || case == 6 || case == 7 {
                        client.recover_or_certify_private_settlement_prepare_v1(
                            &endpoints,
                            &manifest,
                            payload_digest,
                            &authority,
                        )
                    } else {
                        client.certify_private_settlement_prepare_v1(
                            &endpoints,
                            &manifest,
                            payload_digest,
                            &authority,
                        )
                    }
                },
            );
            let events = events.lock().expect("events");
            if case == 6 {
                assert!(
                    result
                        .expect_err("failed recovery blocks fresh votes")
                        .to_string()
                        .contains("three valid committee responses")
                );
                assert_eq!(
                    events.iter().copied().collect::<BTreeSet<_>>(),
                    BTreeSet::from([
                        ("recover", 0),
                        ("recover", 1),
                        ("recover", 2),
                        ("recover", 3)
                    ])
                );
                assert!(handed_off.lock().expect("handoffs").is_empty());
                continue;
            }
            if case == 7 {
                // Three or more members already report the QC: it is returned from the
                // recovery read alone, without new votes or handoffs.
                assert_eq!(result.expect("Prepare is already complete"), recovered);
                assert_eq!(
                    events.iter().copied().collect::<BTreeSet<_>>(),
                    BTreeSet::from([
                        ("recover", 0),
                        ("recover", 1),
                        ("recover", 2),
                        ("recover", 3)
                    ])
                );
                assert_eq!(events.len(), 4);
                assert!(handed_off.lock().expect("handoffs").is_empty());
                continue;
            }
            let prefix = if case == 4 { 4 } else { 0 };
            assert_eq!(
                events[prefix..prefix + 4]
                    .iter()
                    .map(|(phase, index)| {
                        assert_eq!(*phase, "vote");
                        *index
                    })
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([0, 1, 2, 3])
            );
            if case == 2 || case == 3 {
                let error = result.expect_err("fewer than three aligned valid votes must fail");
                let typed = error
                    .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                    .expect("typed phase quorum error");
                assert_eq!(typed.verified_votes(), 2);
                let substituted: &[usize] = if case == 3 { &[0] } else { &[] };
                assert_eq!(typed.substituted_roster_indices(), substituted);
                assert_eq!(
                    format!("{error:#}").contains("roster[0]=substituted_endpoint_identity"),
                    case == 3
                );
                assert_eq!(events.len(), 4);
                assert!(handed_off.lock().expect("handoffs").is_empty());
                continue;
            }
            let expected_responders = if case == 1 {
                vec![0, 2, 3]
            } else {
                vec![0, 1, 2, 3]
            };
            assert_eq!(
                events
                    .iter()
                    .filter_map(|(phase, index)| (*phase == "persist").then_some(*index))
                    .collect::<BTreeSet<_>>(),
                expected_responders.into_iter().collect::<BTreeSet<_>>()
            );
            if case == 5 {
                // One substituted acknowledgement of four leaves three exact acknowledgements.
                assert_eq!(events.len(), 8, "all initiated QC handoffs are joined");
            }
            let certificate = result.expect("complete exact quorum and handoff quorum");
            assert_eq!(
                certificate.signers_bitmap,
                if case == 1 {
                    0b1101
                } else if case == 4 {
                    0b1011
                } else {
                    0b0111
                }
            );
            validate_phase_certificate_v1(&certificate, &body, 0, &authority)
                .expect("returned QC cryptographically validates");
            assert!(
                handed_off
                    .lock()
                    .expect("handoffs")
                    .iter()
                    .all(|qc| qc == &certificate)
            );
            if case == 4 {
                assert_eq!(certificate, recovered, "preserve recovered aggregate bytes");
                let recovery = BTreeSet::from([
                    ("recover", 0),
                    ("recover", 1),
                    ("recover", 2),
                    ("recover", 3),
                ]);
                assert_eq!(
                    events[..4].iter().copied().collect::<BTreeSet<_>>(),
                    recovery
                );
                assert_eq!(
                    events[12..].iter().copied().collect::<BTreeSet<_>>(),
                    recovery
                );
            }
        }
    }

    #[test]
    fn commit_fanout_preserves_original_qc_and_joins_failed_handoffs() {
        // Refuse the first zero, one or two of four handoffs.
        for rejected_handoffs in [0, 1, 2] {
            let client = client_with_base_url(base_url());
            let (barrier, certificates) = finalization_fixture_v1(&client);
            let (authority, keys) = finalization_authority_v1(barrier.manifest.legs[0].route, 0);
            let payload_digest = barrier.manifest.legs[0].payload_digest;
            let expected = certificates[0].clone();
            let votes = phase_votes_v1(&authority, &keys, &expected.body, &[0, 1, 2, 3]);
            let recovery = PrivateSettlementPhaseCertificatesResponseV1 {
                bundle_id: barrier.manifest.bundle_id,
                payload_digest,
                leg_ordinal: 0,
                lifecycle: PrivateSettlementLifecycleDtoV1::CommitCertified,
                prepare_certificate: Some(barrier.prepare_certificates[0].clone()),
                commit_certificate: Some(expected.clone()),
            };
            let overlap = CommitteeOverlap::default();
            let persisted = Arc::new(Mutex::new(BTreeSet::new()));
            let recorded = Arc::clone(&persisted);
            // Member 0 alone holds the orphaned QC until it is handed out; a member that
            // acknowledges a handoff holds it from then on. Three holders would already
            // complete Commit, which the collector returns without votes or handoffs.
            let holders = Arc::new(Mutex::new(BTreeSet::from([0_usize])));
            let custody = Arc::clone(&holders);
            let original = expected.clone();
            let result = with_mock_http(
                move |snapshot| {
                    let index = usize::from(snapshot.url.port().expect("fixture port") - 24_000);
                    let body = if snapshot.url.path().ends_with("/commit-votes") {
                        overlap.enter("commit")?;
                        norito::json::to_vec(&PrivateSettlementPhaseVoteResponseV1 {
                            bundle_id: recovery.bundle_id,
                            payload_digest,
                            leg_ordinal: 0,
                            vote: votes[index].clone(),
                        })?
                    } else if snapshot.url.path().ends_with("/phases/certificates") {
                        overlap.enter("persist")?;
                        let request: PrivateSettlementPhaseCertificateRequestV1 =
                            norito::json::from_slice(&snapshot.body)?;
                        assert_eq!(request.certificate, original);
                        recorded.lock().expect("persisted roster").insert(index);
                        if index < rejected_handoffs {
                            return Err(eyre!("original handoff unavailable"));
                        }
                        custody.lock().expect("member custody").insert(index);
                        norito::json::to_vec(&PrivateSettlementPhaseCertificateResponseV1 {
                            bundle_id: recovery.bundle_id,
                            payload_digest,
                            leg_ordinal: 0,
                            phase: PrivateSettlementPhaseV1::Commit,
                            lifecycle: PrivateSettlementLifecycleDtoV1::CommitCertified,
                        })?
                    } else {
                        assert!(snapshot.url.path().ends_with("/phase-certificates"));
                        overlap.enter("recover")?;
                        let mut response = recovery.clone();
                        if !custody.lock().expect("member custody").contains(&index) {
                            response.commit_certificate = None;
                            response.lifecycle = PrivateSettlementLifecycleDtoV1::Prepared;
                        }
                        norito::json::to_vec(&response)?
                    };
                    Ok(Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", APPLICATION_JSON)
                        .body(body)?)
                },
                |transport| {
                    client
                        .clone()
                        .with_test_http_transport(transport)
                        .recover_or_certify_private_settlement_commit_v1(
                            &committee_endpoint_fixture_v1(),
                            payload_digest,
                            &barrier,
                            &authority,
                        )
                },
            );
            assert_eq!(
                *persisted.lock().expect("all handoffs joined"),
                BTreeSet::from([0, 1, 2, 3])
            );
            // The orphan's holder plus every member that acknowledged its handoff.
            assert_eq!(
                *holders.lock().expect("member custody"),
                (0..4)
                    .filter(|index| *index == 0 || *index >= rejected_handoffs)
                    .collect::<BTreeSet<_>>()
            );
            if rejected_handoffs < 2 {
                // Three exact acknowledgements remain, and the reread finds the QC.
                assert_eq!(result.expect("exact original Commit QC"), expected);
            } else {
                assert!(
                    format!(
                        "{:#}",
                        result.expect_err("two refused handoffs must refuse")
                    )
                    .contains("original handoff unavailable")
                );
            }
        }
    }

    /// How one committee endpoint answers a scripted Prepare or Commit round.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ScriptedMemberV1 {
        /// Its own valid vote, then an exact durable acknowledgement.
        Aligned,
        /// Another roster member's genuine vote over the same body.
        SignedBy(usize),
        /// Its own genuine vote over another bundle, claimed for this one.
        OtherBundle,
        /// The vote request fails.
        Unavailable,
        /// Its own valid vote, then the certificate handoff request fails.
        HandoffFails,
        /// Its own valid vote, then an acknowledgement with a lifecycle the phase forbids.
        HandoffSubstituted,
        /// Its own valid vote, then Torii refuses the handoff with typed admission.
        HandoffRefusedByAdmission,
        /// Its own valid vote, then an exact acknowledgement without persisting the QC.
        AcknowledgesWithoutPersisting,
        /// Commit only: staged, but missed the Prepare QC handoff. It refuses to vote
        /// Commit until handed the registered Prepare QC, which it then stores.
        MissedPrepare,
        /// As [`Self::MissedPrepare`], but the Prepare QC repair request fails.
        MissedPrepareRepairFails,
    }

    /// Torii's redacted refusal of a phase request.
    fn scripted_phase_rejected_v1() -> Result<Response<Vec<u8>>> {
        Ok(Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header("Content-Type", APPLICATION_JSON)
            .body(norito::json::to_vec(&ErrorEnvelope::new(
                "private_settlement_phase_rejected",
                "rejected",
            ))?)?)
    }

    struct ScriptedPhaseRoundV1 {
        result: Result<PrivateSettlementPhaseCertificateV1>,
        body: PrivateSettlementPhaseBodyV1,
        authority: PrivateSettlementCommitteeAuthorityV1,
        events: Vec<(&'static str, usize)>,
        /// The QC of the phase under test that each member holds after the round.
        held: [Option<PrivateSettlementPhaseCertificateV1>; 4],
    }

    impl ScriptedPhaseRoundV1 {
        fn asked(&self, step: &str) -> BTreeSet<usize> {
            self.events
                .iter()
                .filter_map(|(observed, index)| (*observed == step).then_some(*index))
                .collect()
        }

        fn count(&self, step: &str) -> usize {
            self.events
                .iter()
                .filter(|(observed, _)| *observed == step)
                .count()
        }
    }

    /// Run one leg's real Prepare or Commit collector against scripted endpoints
    /// that hold nothing for the phase yet.
    fn scripted_phase_round_v1(
        phase: PrivateSettlementPhaseV1,
        members: [ScriptedMemberV1; 4],
        recover: bool,
    ) -> ScriptedPhaseRoundV1 {
        let client = client_with_base_url(base_url());
        scripted_phase_round_holding_v1(&client, phase, members, recover, Default::default())
    }

    /// Run one leg's real Prepare or Commit collector against scripted endpoints.
    ///
    /// Votes carry genuine BLS signatures and every response passes the SDK's
    /// own per-request validation. Each member keeps its own custody, starting
    /// from `held`: an exact handoff stores the posted QC unless the member
    /// already stores an equivalent one, which it keeps, and its recovery read
    /// reports only what that member stores. With `recover`, the restart-safe
    /// variant first reads and finally rereads the leg's durable certificates.
    /// The sponsor `client` fixes the bundle, so rounds with one client share it.
    fn scripted_phase_round_holding_v1(
        client: &Client,
        phase: PrivateSettlementPhaseV1,
        members: [ScriptedMemberV1; 4],
        recover: bool,
        held: [Option<PrivateSettlementPhaseCertificateV1>; 4],
    ) -> ScriptedPhaseRoundV1 {
        let (barrier, _) = finalization_fixture_v1(client);
        let payload_digest = barrier.manifest.legs[0].payload_digest;
        let (authority, keys) = finalization_authority_v1(barrier.manifest.legs[0].route, 0);
        // In a Commit round every member already holds the leg's Prepare QC.
        let (prepared_bundle_digest, held_prepare, lifecycle, forbidden) = match phase {
            PrivateSettlementPhaseV1::Prepare => (
                private_settlement_reserved_prepared_digest_v1(),
                None,
                PrivateSettlementLifecycleDtoV1::Prepared,
                PrivateSettlementLifecycleDtoV1::Audited,
            ),
            PrivateSettlementPhaseV1::Commit => (
                barrier.prepared_bundle_digest,
                Some(barrier.prepare_certificates[0].clone()),
                PrivateSettlementLifecycleDtoV1::CommitCertified,
                PrivateSettlementLifecycleDtoV1::Prepared,
            ),
        };
        let body = expected_phase_body_v1(
            &barrier.manifest,
            0,
            &authority,
            phase,
            prepared_bundle_digest,
        )
        .expect("scripted phase body");
        let votes = phase_votes_v1(&authority, &keys, &body, &[0, 1, 2, 3]);
        let elsewhere = PrivateSettlementPhaseBodyV1 {
            bundle_id: Hash::new(b"another bundle"),
            manifest_digest: Hash::new(b"another manifest"),
            ..body
        };
        let elsewhere = phase_votes_v1(&authority, &keys, &elsewhere, &[0, 1, 2, 3]);
        let recovery = PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: barrier.manifest.bundle_id,
            payload_digest,
            leg_ordinal: 0,
            lifecycle,
            prepare_certificate: held_prepare,
            commit_certificate: None,
        };
        let acknowledgement = PrivateSettlementPhaseCertificateResponseV1 {
            bundle_id: barrier.manifest.bundle_id,
            payload_digest,
            leg_ordinal: 0,
            phase,
            lifecycle,
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&events);
        let held = Arc::new(Mutex::new(held));
        let custody = Arc::clone(&held);
        // Members that missed the Prepare handoff and have since stored the registered QC.
        let registered_prepare = barrier.prepare_certificates[0].clone();
        let repaired = Arc::new(Mutex::new(BTreeSet::new()));
        let prepare_custody = Arc::clone(&repaired);
        let lacks_prepare = move |index: usize| {
            matches!(
                members[index],
                ScriptedMemberV1::MissedPrepare | ScriptedMemberV1::MissedPrepareRepairFails
            ) && !prepare_custody
                .lock()
                .expect("prepare custody")
                .contains(&index)
        };
        let endpoints = committee_endpoint_fixture_v1();
        let result = with_mock_http(
            move |snapshot| {
                let index = usize::from(snapshot.url.port().expect("fixture port") - 24_000);
                let path = snapshot.url.path();
                let body = if path.ends_with("/prepare-votes") || path.ends_with("/commit-votes") {
                    observed.lock().expect("event log").push(("vote", index));
                    let vote = match members[index] {
                        ScriptedMemberV1::Unavailable => {
                            return Err(eyre!("scripted vote unavailable"));
                        }
                        ScriptedMemberV1::SignedBy(signer) => votes[signer].clone(),
                        ScriptedMemberV1::OtherBundle => elsewhere[index].clone(),
                        ScriptedMemberV1::MissedPrepare
                        | ScriptedMemberV1::MissedPrepareRepairFails
                            if lacks_prepare(index) =>
                        {
                            return scripted_phase_rejected_v1();
                        }
                        ScriptedMemberV1::Aligned
                        | ScriptedMemberV1::HandoffFails
                        | ScriptedMemberV1::HandoffSubstituted
                        | ScriptedMemberV1::HandoffRefusedByAdmission
                        | ScriptedMemberV1::AcknowledgesWithoutPersisting
                        | ScriptedMemberV1::MissedPrepare
                        | ScriptedMemberV1::MissedPrepareRepairFails => votes[index].clone(),
                    };
                    norito::json::to_vec(&PrivateSettlementPhaseVoteResponseV1 {
                        bundle_id: acknowledgement.bundle_id,
                        payload_digest,
                        leg_ordinal: 0,
                        vote,
                    })?
                } else if path.ends_with("/phases/certificates") {
                    observed.lock().expect("event log").push(("handoff", index));
                    let posted: PrivateSettlementPhaseCertificateRequestV1 =
                        norito::json::from_slice(&snapshot.body)?;
                    if posted.certificate.body.phase != phase {
                        // A Prepare QC in a Commit round repairs a staged member's
                        // custody only as the registered certificate; no vote is made.
                        observed
                            .lock()
                            .expect("event log")
                            .push(("prepare-repair", index));
                        if members[index] == ScriptedMemberV1::MissedPrepareRepairFails {
                            return Err(eyre!("scripted Prepare repair unavailable"));
                        }
                        if posted.certificate.body.phase != PrivateSettlementPhaseV1::Prepare
                            || !phase_certificates_are_quorum_equivalent_v1(
                                &registered_prepare,
                                &posted.certificate,
                            )
                        {
                            return scripted_phase_rejected_v1();
                        }
                        repaired.lock().expect("prepare custody").insert(index);
                        return Ok(Response::builder()
                            .status(StatusCode::OK)
                            .header("Content-Type", APPLICATION_JSON)
                            .body(norito::json::to_vec(
                                &PrivateSettlementPhaseCertificateResponseV1 {
                                    phase: PrivateSettlementPhaseV1::Prepare,
                                    lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
                                    ..acknowledgement
                                },
                            )?)?);
                    }
                    let mut response = acknowledgement;
                    match members[index] {
                        ScriptedMemberV1::HandoffFails => {
                            return Err(eyre!("scripted handoff unavailable"));
                        }
                        ScriptedMemberV1::HandoffRefusedByAdmission => {
                            return Ok(Response::builder()
                                .status(StatusCode::TOO_MANY_REQUESTS)
                                .header("Content-Type", APPLICATION_JSON)
                                .body(norito::json::to_vec(&ErrorEnvelope::new(
                                    "private_settlement_account_busy",
                                    "busy",
                                ))?)?);
                        }
                        ScriptedMemberV1::HandoffSubstituted => response.lifecycle = forbidden,
                        ScriptedMemberV1::AcknowledgesWithoutPersisting => {}
                        ScriptedMemberV1::Aligned
                        | ScriptedMemberV1::SignedBy(_)
                        | ScriptedMemberV1::OtherBundle
                        | ScriptedMemberV1::Unavailable
                        | ScriptedMemberV1::MissedPrepare
                        | ScriptedMemberV1::MissedPrepareRepairFails => {
                            // As the sidecar does, a member that already stores a
                            // quorum-equivalent QC keeps it, with its own signer
                            // set, and acknowledges; a different statement conflicts.
                            let mut slots = custody.lock().expect("member custody");
                            if let Some(stored) = slots[index].as_ref() {
                                if !phase_certificates_are_quorum_equivalent_v1(
                                    stored,
                                    &posted.certificate,
                                ) {
                                    return Err(eyre!("scripted member stores another statement"));
                                }
                            } else {
                                slots[index] = Some(posted.certificate);
                            }
                        }
                    }
                    norito::json::to_vec(&response)?
                } else {
                    assert!(path.ends_with("/phase-certificates"));
                    observed.lock().expect("event log").push(("recover", index));
                    // A member reports exactly the QC it stores for this phase,
                    // and the lifecycle that goes with it.
                    let mut response = recovery.clone();
                    if lacks_prepare(index) {
                        response.prepare_certificate = None;
                    }
                    let stored = custody.lock().expect("member custody")[index].clone();
                    if stored.is_none() {
                        response.lifecycle = forbidden;
                    }
                    match phase {
                        PrivateSettlementPhaseV1::Prepare => response.prepare_certificate = stored,
                        PrivateSettlementPhaseV1::Commit => response.commit_certificate = stored,
                    }
                    norito::json::to_vec(&response)?
                };
                Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", APPLICATION_JSON)
                    .body(body)?)
            },
            |transport| {
                let client = client.clone().with_test_http_transport(transport);
                match (phase, recover) {
                    (PrivateSettlementPhaseV1::Prepare, false) => client
                        .certify_private_settlement_prepare_v1(
                            &endpoints,
                            &barrier.manifest,
                            payload_digest,
                            &authority,
                        ),
                    (PrivateSettlementPhaseV1::Prepare, true) => client
                        .recover_or_certify_private_settlement_prepare_v1(
                            &endpoints,
                            &barrier.manifest,
                            payload_digest,
                            &authority,
                        ),
                    (PrivateSettlementPhaseV1::Commit, false) => client
                        .certify_private_settlement_commit_v1(
                            &endpoints,
                            payload_digest,
                            &barrier,
                            &authority,
                        ),
                    (PrivateSettlementPhaseV1::Commit, true) => client
                        .recover_or_certify_private_settlement_commit_v1(
                            &endpoints,
                            payload_digest,
                            &barrier,
                            &authority,
                        ),
                }
            },
        );
        let events = events.lock().expect("event log").clone();
        let held = held.lock().expect("member custody").clone();
        ScriptedPhaseRoundV1 {
            result,
            body,
            authority,
            events,
            held,
        }
    }

    // One leg collector's roster-alignment rule, with and without restart recovery.
    fn assert_substituted_vote_is_excluded_and_never_counted_v1(phase: PrivateSettlementPhaseV1) {
        use ScriptedMemberV1::{Aligned, SignedBy, Unavailable};
        for recover in [false, true] {
            // One endpoint answers with another member's genuine vote: it is excluded,
            // never counted for its slot, and never handed the certificate.
            for (members, bitmap, responders) in [
                ([SignedBy(1), Aligned, Aligned, Aligned], 0b1110, [1, 2, 3]),
                ([Aligned, Aligned, Aligned, SignedBy(0)], 0b0111, [0, 1, 2]),
            ] {
                let round = scripted_phase_round_v1(phase, members, recover);
                let certificate = round.result.as_ref().unwrap_or_else(|error| {
                    panic!("{phase:?}: one substituted endpoint vetoed the round: {error:#}")
                });
                validate_phase_certificate_v1(certificate, &round.body, 0, &round.authority)
                    .expect("returned QC cryptographically validates");
                if !recover {
                    assert_eq!(certificate.signers_bitmap, bitmap);
                }
                assert_eq!(round.asked("vote"), BTreeSet::from([0, 1, 2, 3]));
                assert_eq!(round.asked("handoff"), BTreeSet::from(responders));
            }
            // Fewer than three aligned votes fail closed before any handoff and name
            // each substituted endpoint. A relayed vote never stands in for its signer.
            for (members, substituted) in [
                ([SignedBy(1), Aligned, Aligned, Unavailable], vec![0_usize]),
                ([SignedBy(1), Unavailable, Aligned, Aligned], vec![0]),
                ([SignedBy(1), SignedBy(0), Aligned, Aligned], vec![0, 1]),
            ] {
                let round = scripted_phase_round_v1(phase, members, recover);
                let error = round
                    .result
                    .as_ref()
                    .expect_err("two aligned votes are not a quorum");
                let typed = error
                    .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                    .expect("typed phase quorum error");
                assert_eq!(typed.verified_votes(), 2);
                assert_eq!(typed.substituted_roster_indices(), substituted.as_slice());
                let text = format!("{error:#}");
                for index in substituted {
                    assert!(
                        text.contains(&format!("roster[{index}]=substituted_endpoint_identity")),
                        "{phase:?}: {text}"
                    );
                }
                assert_eq!(round.count("handoff"), 0);
            }
        }
    }

    #[test]
    fn prepare_collector_excludes_a_substituted_vote_and_still_requires_three_aligned() {
        assert_substituted_vote_is_excluded_and_never_counted_v1(PrivateSettlementPhaseV1::Prepare);
    }

    #[test]
    fn commit_collector_excludes_a_substituted_vote_and_still_requires_three_aligned() {
        assert_substituted_vote_is_excluded_and_never_counted_v1(PrivateSettlementPhaseV1::Commit);
    }

    // A member of the same committee answers with its own genuine vote for another bundle.
    #[test]
    fn phase_collectors_refuse_a_vote_for_another_bundle_and_certify_the_other_three() {
        use ScriptedMemberV1::{Aligned, OtherBundle, Unavailable};
        for phase in [
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        ] {
            for (members, bitmap, responders) in [
                ([OtherBundle, Aligned, Aligned, Aligned], 0b1110, [1, 2, 3]),
                ([Aligned, Aligned, Aligned, OtherBundle], 0b0111, [0, 1, 2]),
            ] {
                let round = scripted_phase_round_v1(phase, members, false);
                let certificate = round.result.as_ref().unwrap_or_else(|error| {
                    panic!("{phase:?}: one vote for another bundle blocked the round: {error:#}")
                });
                validate_phase_certificate_v1(certificate, &round.body, 0, &round.authority)
                    .expect("returned QC cryptographically validates");
                assert_eq!(certificate.signers_bitmap, bitmap);
                assert_eq!(round.asked("handoff"), BTreeSet::from(responders));
            }
            let round =
                scripted_phase_round_v1(phase, [OtherBundle, Aligned, Aligned, Unavailable], false);
            let error = round
                .result
                .as_ref()
                .expect_err("two votes are not a quorum");
            let typed = error
                .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                .expect("typed phase quorum error");
            assert_eq!(typed.verified_votes(), 2);
        }
    }

    #[test]
    fn member_replies_for_another_bundle_are_refused_in_both_committee_suites() {
        let (bls, bls_keys, body) = phase_fixture_v1();
        let ml_dsa_keys = (0xB1_u8..=0xB4)
            .map(|seed| iroha_crypto::KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
            .collect::<Vec<_>>();
        let validators = ml_dsa_keys
            .iter()
            .map(|key| iroha_model_base::peer::PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let ml_dsa = PrivateSettlementCommitteeAuthorityV1 {
            route: bls.route,
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: Vec::new(),
        };
        for (authority, keys) in [(&bls, &bls_keys), (&ml_dsa, &ml_dsa_keys)] {
            let body = PrivateSettlementPhaseBodyV1 {
                authority_digest: authority.digest().expect("authority digest"),
                ..body
            };
            let foreign = PrivateSettlementPhaseBodyV1 {
                bundle_id: Hash::new(b"another bundle"),
                ..body
            };
            let vote = &phase_votes_v1(authority, keys, &foreign, &[2])[0];
            assert_eq!(
                validate_phase_vote_v1(vote, &foreign, authority).expect("genuine elsewhere"),
                2
            );
            assert!(validate_phase_vote_v1(vote, &body, authority).is_err());

            let share = &availability_shares_v1(authority, keys)[2];
            let mut requested = share.body;
            requested.bundle_id = Hash::new(b"requested bundle");
            assert_eq!(
                validate_availability_share_v1(share, &share.body, authority)
                    .expect("genuine elsewhere"),
                2
            );
            assert!(validate_availability_share_v1(share, &requested, authority).is_err());
        }
    }

    // One leg collector's certificate-handoff threshold, with and without the reread.
    fn assert_three_exact_handoffs_suffice_and_two_fail_closed_v1(phase: PrivateSettlementPhaseV1) {
        use ScriptedMemberV1::{Aligned, HandoffFails, HandoffSubstituted, Unavailable};
        for recover in [false, true] {
            // Both Commit collectors read custody once before the votes; only the
            // restart-safe variants reread the durable QC afterwards.
            let reads = if recover || phase == PrivateSettlementPhaseV1::Commit {
                4
            } else {
                0
            };
            let rereads = if recover { 4 } else { 0 };
            // Four staged responders, one refused or substituted acknowledgement:
            // three exact acknowledgements complete the handoff.
            for failing in [HandoffFails, HandoffSubstituted] {
                let round =
                    scripted_phase_round_v1(phase, [Aligned, Aligned, failing, Aligned], recover);
                let certificate = round.result.as_ref().unwrap_or_else(|error| {
                    panic!("{phase:?}: one failed handoff vetoed the round: {error:#}")
                });
                validate_phase_certificate_v1(certificate, &round.body, 0, &round.authority)
                    .expect("returned QC cryptographically validates");
                assert_eq!(round.asked("handoff"), BTreeSet::from([0, 1, 2, 3]));
                // The restart-safe variant still rereads the durable QC afterwards.
                assert_eq!(round.count("recover"), reads + rereads);
            }
            // Two failed handoffs leave two durable copies: fail closed with the
            // first failure in roster order.
            let round = scripted_phase_round_v1(
                phase,
                [Aligned, HandoffFails, HandoffSubstituted, Aligned],
                recover,
            );
            let error = round
                .result
                .as_ref()
                .expect_err("two handoffs are not a quorum");
            assert!(
                format!("{error:#}").contains("scripted handoff unavailable"),
                "{phase:?}: {error:#}"
            );
            assert_eq!(round.count("recover"), reads);
            // Three voters: the fourth member is never asked and never counts, so a
            // single failed handoff leaves only two acknowledgements.
            let round = scripted_phase_round_v1(
                phase,
                [HandoffFails, Aligned, Aligned, Unavailable],
                recover,
            );
            let error = round
                .result
                .as_ref()
                .expect_err("two handoffs are not a quorum");
            assert!(
                format!("{error:#}").contains("scripted handoff unavailable"),
                "{phase:?}: {error:#}"
            );
            assert_eq!(round.asked("handoff"), BTreeSet::from([0, 1, 2]));
            assert_eq!(round.count("recover"), reads);
        }
    }

    #[test]
    fn prepare_handoff_needs_three_exact_acknowledgements_not_every_responder() {
        assert_three_exact_handoffs_suffice_and_two_fail_closed_v1(
            PrivateSettlementPhaseV1::Prepare,
        );
    }

    #[test]
    fn commit_handoff_needs_three_exact_acknowledgements_not_every_responder() {
        assert_three_exact_handoffs_suffice_and_two_fail_closed_v1(
            PrivateSettlementPhaseV1::Commit,
        );
    }

    #[test]
    fn phase_certificate_handoff_quorum_counts_only_exact_acknowledgements() {
        let busy = PrivateSettlementAdmissionError::AccountBusy { retry_after: None };
        // Three acknowledgements tolerate one unasked member or one refusal.
        for fourth in [Ok(false), Err(eyre!("handoff refused")), Err(busy.into())] {
            require_phase_certificate_handoff_quorum_v1(vec![Ok(true), Ok(true), fourth, Ok(true)])
                .expect("three exact acknowledgements");
        }
        // An unasked member never counts as an acknowledgement.
        let error = require_phase_certificate_handoff_quorum_v1(vec![
            Ok(true),
            Ok(false),
            Ok(true),
            Err(eyre!("handoff refused")),
        ])
        .expect_err("two acknowledgements are not a quorum");
        assert_eq!(error.to_string(), "handoff refused");
        // Below quorum a typed admission refusal is preferred, else the first failure.
        let error = require_phase_certificate_handoff_quorum_v1(vec![
            Err(eyre!("first refusal")),
            Ok(true),
            Err(busy.into()),
            Ok(true),
        ])
        .expect_err("two acknowledgements are not a quorum");
        assert_eq!(error.downcast_ref(), Some(&busy));
        let error = require_phase_certificate_handoff_quorum_v1(vec![
            Ok(true),
            Err(eyre!("first refusal")),
            Err(eyre!("second refusal")),
            Ok(true),
        ])
        .expect_err("two acknowledgements are not a quorum");
        assert_eq!(error.to_string(), "first refusal");
        assert!(
            require_phase_certificate_handoff_quorum_v1((0..4).map(|_| Ok(false)).collect())
                .is_err()
        );
    }

    // The three-versus-two handoff boundary against each member's own custody.
    fn assert_handoff_boundary_with_member_custody_v1(phase: PrivateSettlementPhaseV1) {
        use ScriptedMemberV1::{
            AcknowledgesWithoutPersisting, Aligned, HandoffFails, HandoffRefusedByAdmission,
            Unavailable,
        };
        let holders = |round: &ScriptedPhaseRoundV1| -> BTreeSet<usize> {
            round
                .held
                .iter()
                .enumerate()
                .filter_map(|(index, held)| held.is_some().then_some(index))
                .collect()
        };
        // Three exact acknowledgements: exactly those three members store the
        // returned QC, and the restart-safe reread finds it in their custody.
        for recover in [false, true] {
            let round =
                scripted_phase_round_v1(phase, [Aligned, Aligned, HandoffFails, Aligned], recover);
            let certificate = round
                .result
                .as_ref()
                .unwrap_or_else(|error| panic!("{phase:?}: {error:#}"));
            assert_eq!(holders(&round), BTreeSet::from([0, 1, 3]));
            assert!(round.held.iter().flatten().all(|held| held == certificate));
        }
        // Two acknowledgements fail closed although two members already store the
        // QC. Member 1 does not vote, so that QC is signed by members 0, 2 and 3.
        let sponsor = client_with_base_url(base_url());
        let failed = scripted_phase_round_holding_v1(
            &sponsor,
            phase,
            [Aligned, Unavailable, HandoffFails, Aligned],
            true,
            Default::default(),
        );
        failed
            .result
            .as_ref()
            .expect_err("two acknowledgements are not a quorum");
        assert_eq!(holders(&failed), BTreeSet::from([0, 3]));
        let stored = failed.held[0].clone().expect("member 0 stores the QC");
        assert_eq!(stored.signers_bitmap, 0b1101);
        // A retry without recovery forms the lowest-three QC from all four votes:
        // an equivalent QC with another signer set. Members 0 and 3 keep the QC
        // they store and still acknowledge, so an acknowledgement does not show
        // which encoding a member retains.
        let regenerated = scripted_phase_round_holding_v1(
            &sponsor,
            phase,
            [Aligned; 4],
            false,
            failed.held.clone(),
        );
        let fresh = regenerated
            .result
            .as_ref()
            .unwrap_or_else(|error| panic!("{phase:?}: {error:#}"));
        assert_eq!(fresh.signers_bitmap, 0b0111);
        assert!(phase_certificates_are_quorum_equivalent_v1(fresh, &stored));
        assert_ne!(fresh, &stored);
        assert_eq!(
            regenerated.held,
            [
                Some(stored.clone()),
                Some(fresh.clone()),
                Some(fresh.clone()),
                Some(stored.clone()),
            ]
        );
        // A restart that reaches every member recovers the stored QC and hands it
        // to both members that missed it. All four votes would now select the
        // other signer set, so returning the stored QC shows it was reused, not
        // formed again.
        let repaired = scripted_phase_round_holding_v1(
            &sponsor,
            phase,
            [Aligned; 4],
            true,
            failed.held.clone(),
        );
        assert_eq!(
            repaired
                .result
                .as_ref()
                .unwrap_or_else(|error| panic!("{phase:?}: {error:#}")),
            &stored
        );
        assert_eq!(holders(&repaired), BTreeSet::from([0, 1, 2, 3]));
        assert!(repaired.held.iter().flatten().all(|held| held == &stored));
        // An acknowledgement is not proof of storage: a member that acknowledges
        // without persisting still counts, so three acknowledgements can leave two
        // stored copies. The fresh collector returns the QC. The restart-safe
        // reread finds it on those two, which completes Commit but not Prepare: a
        // Commit vote needs the voter's own Prepare QC, so restart-safe Prepare
        // completes only when three distinct members report holding it.
        for recover in [false, true] {
            let round = scripted_phase_round_v1(
                phase,
                [
                    Aligned,
                    AcknowledgesWithoutPersisting,
                    Aligned,
                    HandoffFails,
                ],
                recover,
            );
            if recover && phase == PrivateSettlementPhaseV1::Prepare {
                let error = round
                    .result
                    .as_ref()
                    .expect_err("two Prepare holders do not complete Prepare");
                assert!(
                    error
                        .to_string()
                        .contains("recovered Prepare QC was not durable"),
                    "{error:#}"
                );
            } else {
                round
                    .result
                    .as_ref()
                    .unwrap_or_else(|error| panic!("{phase:?}: {error:#}"));
            }
            assert_eq!(holders(&round), BTreeSet::from([0, 2]));
        }
        // Torii refusing one handoff with typed admission cannot veto three exact
        // acknowledgements; below three the typed refusal is returned.
        let round = scripted_phase_round_v1(
            phase,
            [Aligned, Aligned, HandoffRefusedByAdmission, Aligned],
            false,
        );
        round
            .result
            .as_ref()
            .unwrap_or_else(|error| panic!("{phase:?}: {error:#}"));
        assert_eq!(holders(&round), BTreeSet::from([0, 1, 3]));
        let round = scripted_phase_round_v1(
            phase,
            [Aligned, HandoffFails, HandoffRefusedByAdmission, Aligned],
            false,
        );
        let error = round
            .result
            .as_ref()
            .expect_err("two acknowledgements are not a quorum");
        assert_eq!(
            error.downcast_ref(),
            Some(&PrivateSettlementAdmissionError::AccountBusy { retry_after: None }),
            "{phase:?}: {error:#}"
        );
    }

    #[test]
    fn prepare_handoff_boundary_holds_against_member_custody_and_typed_admission() {
        assert_handoff_boundary_with_member_custody_v1(PrivateSettlementPhaseV1::Prepare);
    }

    #[test]
    fn commit_handoff_boundary_holds_against_member_custody_and_typed_admission() {
        assert_handoff_boundary_with_member_custody_v1(PrivateSettlementPhaseV1::Commit);
    }

    // A staged member that missed its Prepare QC handoff is repaired from the registered
    // barrier by the fresh (`recover == false`) and the restart-safe leg collector alike.
    fn assert_commit_repairs_a_missed_prepare_handoff_v1(recover: bool) {
        use ScriptedMemberV1::{Aligned, MissedPrepare, MissedPrepareRepairFails, Unavailable};
        let commit = PrivateSettlementPhaseV1::Commit;
        let holders = |round: &ScriptedPhaseRoundV1| -> BTreeSet<usize> {
            round
                .held
                .iter()
                .enumerate()
                .filter_map(|(index, held)| held.is_some().then_some(index))
                .collect()
        };
        // Member 3 staged its leg but missed the Prepare QC handoff, and member 0,
        // which holds the Prepare QC, withholds its Commit vote. Only the repair
        // from the registered barrier leaves three members able to vote.
        let round = scripted_phase_round_v1(
            commit,
            [Unavailable, Aligned, Aligned, MissedPrepare],
            recover,
        );
        let certificate = round.result.as_ref().unwrap_or_else(|error| {
            panic!("Commit (recover: {recover}) must repair member 3's Prepare custody: {error:#}")
        });
        validate_phase_certificate_v1(certificate, &round.body, 0, &round.authority)
            .expect("returned QC cryptographically validates");
        assert_eq!(certificate.signers_bitmap, 0b1110);
        assert_eq!(round.asked("prepare-repair"), BTreeSet::from([3]));
        assert_eq!(holders(&round), BTreeSet::from([1, 2, 3]));
        // The repair targets come from one custody read of the whole committee.
        assert_eq!(round.asked("recover"), BTreeSet::from([0, 1, 2, 3]));
        // The repair is best effort: a failed repair cannot veto three other voters,
        assert_eq!(
            scripted_phase_round_v1(
                commit,
                [Aligned, Aligned, Aligned, MissedPrepareRepairFails],
                recover
            )
            .result
            .as_ref()
            .unwrap_or_else(|error| panic!(
                "a failed repair vetoed Commit (recover: {recover}): {error:#}"
            ))
            .signers_bitmap,
            0b0111
        );
        // and with a withheld vote it leaves two voters: the typed quorum error.
        let round = scripted_phase_round_v1(
            commit,
            [Unavailable, Aligned, Aligned, MissedPrepareRepairFails],
            recover,
        );
        let error = round
            .result
            .as_ref()
            .expect_err("two Commit voters are not a quorum");
        assert!(
            error
                .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                .is_some_and(|error| error.verified_votes() == 2),
            "{error:#}"
        );
        assert_eq!(round.asked("prepare-repair"), BTreeSet::from([3]));
        assert!(holders(&round).is_empty());
    }

    #[test]
    fn commit_repairs_a_missed_prepare_handoff_before_collecting_votes() {
        assert_commit_repairs_a_missed_prepare_handoff_v1(true);
    }

    #[test]
    fn fresh_commit_repairs_a_missed_prepare_handoff_before_collecting_votes() {
        assert_commit_repairs_a_missed_prepare_handoff_v1(false);
    }

    #[test]
    fn recovery_returns_a_qc_three_members_hold_without_new_votes() {
        use ScriptedMemberV1::Aligned;
        for phase in [
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        ] {
            let sponsor = client_with_base_url(base_url());
            let formed = scripted_phase_round_holding_v1(
                &sponsor,
                phase,
                [Aligned; 4],
                false,
                Default::default(),
            );
            let stored = formed
                .result
                .as_ref()
                .unwrap_or_else(|error| panic!("{phase:?}: {error:#}"))
                .clone();
            // Members 0, 1 and 2 hold the QC; member 3 does not.
            let mut held = formed.held.clone();
            held[3] = None;
            assert_eq!(held.iter().flatten().count(), 3);
            let resumed =
                scripted_phase_round_holding_v1(&sponsor, phase, [Aligned; 4], true, held.clone());
            assert_eq!(
                resumed
                    .result
                    .as_ref()
                    .unwrap_or_else(|error| panic!("{phase:?}: {error:#}")),
                &stored
            );
            // One read of the committee and nothing else: past the leg's own window the
            // members would refuse a vote or an ordinary handoff.
            assert_eq!(resumed.count("recover"), 4, "{phase:?}");
            assert_eq!(resumed.events.len(), 4, "{phase:?}: {:?}", resumed.events);
            assert_eq!(resumed.held, held, "{phase:?}");
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct MockExactQuorumViewV1 {
        view: u8,
        authoritative_height: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct MockApprovalAcknowledgementV1 {
        collected: u8,
        required: u8,
        newly_recorded: bool,
        authoritative_height: u64,
    }

    fn committee_endpoint_fixture_v1() -> Vec<Url> {
        (0_u16..4)
            .map(|index| {
                Url::parse(&format!("http://127.0.0.1:{}", 24_000 + index))
                    .expect("committee endpoint fixture is valid")
            })
            .collect()
    }

    #[test]
    fn auditor_reads_and_approvals_overlap_but_unavailable_quorum_never_succeeds() {
        use iroha_data_model::nexus::{
            PrivateSettlementAuditApprovalBodyV1, PrivateSettlementAuditApprovalV1,
        };
        let client = client_with_base_url(base_url());
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let auditor = KeyPair::from_seed(vec![0xE1; 32], Algorithm::Ed25519);
        let signer = BorrowedKeyPairIdentityRequestSignerV1::new(&auditor);
        let body = PrivateSettlementAuditApprovalBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: client.network_id,
            bundle_id: material.manifest.bundle_id,
            leg_ordinal: 0,
            route: material.statement.route,
            auditor_id: AccountId::new(auditor.public_key().clone()),
            audit_policy_digest: material.audit_policy.policy_digest,
            audit_key_epoch: material.audit_policy.body.key_epoch,
            statement_digest: material.delta.statement_digest,
            proof_digest: Hash::new(b"structural audit fanout proof"),
            capsule_digest: material.statement.audit_capsule_digest,
            delta_digest: material.manifest.legs[0].delta_digest,
            anchor_root: material.delta.anchor_root,
            authority_digest: material.availability_body.authority_digest,
            authority_context_height: material.manifest.authority_context_height,
            expiry_height: material.manifest.expiry_height,
        };
        let approval = PrivateSettlementAuditApprovalRequestV1 {
            audit_policy: material.audit_policy.clone(),
            approval: PrivateSettlementAuditApprovalV1::sign(body, auditor.private_key())
                .expect("signed fixture approval"),
        };
        let capsule = PrivateSettlementAuditorCapsuleRequestV1 {
            audit_policy: material.audit_policy.clone(),
        };
        for is_approval in [false, true] {
            let overlap = Arc::new(CommitteeOverlap::default());
            let entered = Arc::clone(&overlap);
            let result = with_mock_http(
                move |snapshot| {
                    assert!(snapshot.url.path().ends_with(if is_approval {
                        "/audit-approvals"
                    } else {
                        "/audit-capsule"
                    }));
                    entered.enter("auditor")?;
                    Ok(Response::builder()
                        .status(StatusCode::SERVICE_UNAVAILABLE)
                        .header("Content-Type", APPLICATION_JSON)
                        .body(Vec::new())?)
                },
                |transport| {
                    let client = client.clone().with_test_http_transport(transport);
                    if is_approval {
                        client
                            .submit_private_settlement_audit_approval_quorum_for_authority_v1(
                                &committee_endpoint_fixture_v1(),
                                &material.committee_authority,
                                material.payload_digest().unwrap(),
                                &signer,
                                &approval,
                            )
                            .map(|_| ())
                    } else {
                        client
                            .private_settlement_auditor_capsule_quorum_for_authority_v1(
                                &committee_endpoint_fixture_v1(),
                                &material.committee_authority,
                                material.payload_digest().unwrap(),
                                &capsule,
                                &signer,
                            )
                            .map(|_| ())
                    }
                },
            );
            assert!(
                result.is_err(),
                "parallel transport grants no authority without a quorum"
            );
            assert_eq!(overlap.entered.lock().unwrap()["auditor"], 4);
            assert!(!overlap.timed_out.load(std::sync::atomic::Ordering::SeqCst));
        }
    }

    #[test]
    fn auditor_responder_must_be_unique_and_endpoint_roster_aligned() {
        let validators = (0_u8..4)
            .map(|index| {
                iroha_model_base::peer::PeerId::from(
                    iroha_crypto::KeyPair::from_seed(
                        vec![0x91_u8.saturating_add(index); 32],
                        Algorithm::BlsNormal,
                    )
                    .public_key()
                    .clone(),
                )
            })
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(71),
                lane_id: LaneId::new(5),
                lane_incarnation: Hash::new(b"auditor responder roster incarnation"),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators: validators.clone(),
            validator_pops: vec![vec![0xA5; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        };
        let mut admitted = BTreeSet::new();
        admit_private_settlement_auditor_responder_v1(&authority, 0, &validators[0], &mut admitted)
            .expect("first aligned responder");
        assert!(
            admit_private_settlement_auditor_responder_v1(
                &authority,
                0,
                &validators[0],
                &mut admitted,
            )
            .is_err(),
            "the same responder cannot be counted through a second URL"
        );
        assert!(
            admit_private_settlement_auditor_responder_v1(
                &authority,
                1,
                &validators[0],
                &mut BTreeSet::new(),
            )
            .is_err(),
            "an endpoint cannot authenticate as a different roster index"
        );
    }

    fn mock_auditor_quorum_candidate_v1(
        authority: &PrivateSettlementCommitteeAuthorityV1,
        endpoint_index: usize,
        responder_index: usize,
        view: u8,
        authoritative_height: u64,
    ) -> PrivateSettlementAuthenticatedQuorumCandidateV1<MockExactQuorumViewV1> {
        PrivateSettlementAuthenticatedQuorumCandidateV1 {
            endpoint_index,
            authority: authority.clone(),
            responder: authority.validators[responder_index].clone(),
            canonical_view: vec![view],
            authoritative_height,
            response: MockExactQuorumViewV1 {
                view,
                authoritative_height,
            },
        }
    }

    #[test]
    fn auditor_quorum_ignores_one_substituted_responder() {
        let validators = (0_u8..4)
            .map(|index| {
                PeerId::from(
                    KeyPair::from_seed(
                        vec![0xA1_u8.saturating_add(index); 32],
                        Algorithm::BlsNormal,
                    )
                    .public_key()
                    .clone(),
                )
            })
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(72),
                lane_id: LaneId::new(6),
                lane_incarnation: Hash::new(b"auditor quorum liveness incarnation"),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: vec![vec![0xA6; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        };
        let candidates = vec![
            mock_auditor_quorum_candidate_v1(&authority, 0, 0, 7, 11),
            mock_auditor_quorum_candidate_v1(&authority, 1, 1, 7, 13),
            mock_auditor_quorum_candidate_v1(&authority, 2, 2, 7, 17),
            // Endpoint three is Byzantine and replays validator zero's identity.
            mock_auditor_quorum_candidate_v1(&authority, 3, 0, 7, 19),
        ];
        let response =
            select_private_settlement_authenticated_quorum_v1(Some(&authority), candidates)
                .expect("three aligned responders form quorum despite one substitution");
        assert_eq!(response.view, 7);
        assert_eq!(response.authoritative_height, 13);
    }

    #[test]
    fn auditor_quorum_rejects_fewer_than_three_aligned_responders() {
        let validators = (0_u8..4)
            .map(|index| {
                PeerId::from(
                    KeyPair::from_seed(
                        vec![0xB1_u8.saturating_add(index); 32],
                        Algorithm::BlsNormal,
                    )
                    .public_key()
                    .clone(),
                )
            })
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(73),
                lane_id: LaneId::new(6),
                lane_incarnation: Hash::new(b"auditor quorum subthreshold incarnation"),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: vec![vec![0xA7; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        };
        let candidates = vec![
            mock_auditor_quorum_candidate_v1(&authority, 0, 0, 7, 11),
            mock_auditor_quorum_candidate_v1(&authority, 1, 1, 7, 13),
            mock_auditor_quorum_candidate_v1(&authority, 2, 0, 7, 17),
            mock_auditor_quorum_candidate_v1(&authority, 3, 1, 7, 19),
        ];
        assert!(
            select_private_settlement_authenticated_quorum_v1(Some(&authority), candidates)
                .is_err(),
            "two aligned and two substituted responders cannot form quorum"
        );
    }

    #[test]
    fn exact_quorum_rejects_duplicate_committee_urls_before_dispatch() {
        let mut endpoints = committee_endpoint_fixture_v1();
        endpoints[3] = endpoints[0].clone();
        let mut attempts = 0_usize;
        let result = collect_exact_private_settlement_quorum_v1(
            &endpoints,
            |_| {
                attempts += 1;
                Ok(MockExactQuorumViewV1 {
                    view: 7,
                    authoritative_height: 10,
                })
            },
            |response| Ok((vec![response.view], response.authoritative_height)),
            "mock exact quorum unavailable",
        );
        assert!(result.is_err());
        assert_eq!(attempts, 0, "invalid endpoint rosters fail before I/O");
    }

    // Committee lists every fresh request must refuse before sending anything: one
    // URL repeated in two slots, and a base that request paths cannot extend.
    fn invalid_committee_endpoint_lists_v1() -> [(&'static str, Vec<Url>); 2] {
        let mut repeated = committee_endpoint_fixture_v1();
        repeated[3] = repeated[2].clone();
        let mut malformed = committee_endpoint_fixture_v1();
        malformed[3] =
            Url::parse("http://127.0.0.1:24003/committee").expect("URL without a trailing slash");
        [("repeated", repeated), ("malformed", malformed)]
    }

    // Run one call against a recording transport: the requests it sent, and its
    // error, its success or its panic.
    fn requests_sent_by_v1(
        client: &Client,
        call: impl FnOnce(&Client) -> Result<()>,
    ) -> (usize, String) {
        let empty = Response::builder()
            .status(StatusCode::OK)
            .body(Vec::new())
            .expect("empty response");
        requests_answered_by_v1(client, empty, call)
    }

    // As `requests_sent_by_v1`, with every request answered by `response`.
    fn requests_answered_by_v1(
        client: &Client,
        response: Response<Vec<u8>>,
        call: impl FnOnce(&Client) -> Result<()>,
    ) -> (usize, String) {
        let requests: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let outcome = with_mock_http(respond_with(&requests, response), |transport| {
            let client = client.clone().with_test_http_transport(transport);
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(&client)))
        });
        let outcome = match outcome {
            Err(_) => "panicked".to_owned(),
            Ok(Ok(())) => "succeeded".to_owned(),
            Ok(Err(error)) => format!("{error:#}"),
        };
        (requests.lock().expect("request log").len(), outcome)
    }

    #[test]
    fn fresh_collectors_refuse_an_invalid_endpoint_list_before_any_request() {
        let client = client_with_base_url(base_url());
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, 0);
        let mut outcomes = Vec::new();
        for (list, endpoints) in invalid_committee_endpoint_lists_v1() {
            outcomes.push((
                list,
                "availability",
                requests_sent_by_v1(&client, |client| {
                    client
                        .certify_private_settlement_leg_availability_v1(&endpoints, &material)
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "Prepare",
                requests_sent_by_v1(&client, |client| {
                    client
                        .certify_private_settlement_prepare_v1(
                            &endpoints,
                            &barrier.manifest,
                            leg.payload_digest,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "recover or Prepare",
                requests_sent_by_v1(&client, |client| {
                    client
                        .recover_or_certify_private_settlement_prepare_v1(
                            &endpoints,
                            &barrier.manifest,
                            leg.payload_digest,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "Commit",
                requests_sent_by_v1(&client, |client| {
                    client
                        .certify_private_settlement_commit_v1(
                            &endpoints,
                            leg.payload_digest,
                            &barrier,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "recover or Commit",
                requests_sent_by_v1(&client, |client| {
                    client
                        .recover_or_certify_private_settlement_commit_v1(
                            &endpoints,
                            leg.payload_digest,
                            &barrier,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
        }
        assert!(
            outcomes.iter().all(|(_, _, (requests, outcome))| {
                *requests == 0 && outcome.starts_with("private-settlement committee endpoint")
            }),
            "{outcomes:#?}"
        );
    }

    #[test]
    fn certificate_recovery_reads_refuse_an_invalid_endpoint_list_before_any_request() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, 0);
        // Every member asked answers validly and stores nothing yet, so three
        // valid bases alone would complete an empty recovery.
        let stores_nothing = Response::builder()
            .status(StatusCode::OK)
            .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
            .body(
                norito::json::to_vec(&PrivateSettlementPhaseCertificatesResponseV1 {
                    bundle_id: barrier.manifest.bundle_id,
                    payload_digest: leg.payload_digest,
                    leg_ordinal: 0,
                    lifecycle: PrivateSettlementLifecycleDtoV1::Audited,
                    prepare_certificate: None,
                    commit_certificate: None,
                })
                .expect("encode recovery response"),
            )
            .expect("recovery response");
        let read = |endpoints: &[Url], phase: PrivateSettlementPhaseV1| {
            requests_answered_by_v1(&client, stores_nothing.clone(), |client| match phase {
                PrivateSettlementPhaseV1::Prepare => client
                    .recover_private_settlement_prepare_certificate_v1(
                        endpoints,
                        &barrier.manifest,
                        leg.payload_digest,
                        &authority,
                    )
                    .map(drop),
                PrivateSettlementPhaseV1::Commit => client
                    .recover_private_settlement_commit_certificate_v1(
                        endpoints,
                        leg.payload_digest,
                        &barrier,
                        &authority,
                    )
                    .map(drop),
            })
        };
        let phases = [
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        ];
        // The configured list reaches all four members and recovers nothing.
        for phase in phases {
            assert_eq!(
                read(committee_endpoint_fixture_v1().as_slice(), phase),
                (4, "succeeded".to_owned()),
                "{phase:?}"
            );
        }
        // Three valid bases and an invalid fourth: no member is asked.
        let mut unsupported = committee_endpoint_fixture_v1();
        unsupported[3] =
            Url::parse("ftp://127.0.0.1:24003/").expect("URL with an unsupported scheme");
        let mut outcomes = Vec::new();
        for (list, endpoints) in invalid_committee_endpoint_lists_v1()
            .into_iter()
            .chain([("unsupported", unsupported)])
        {
            for phase in phases {
                outcomes.push((list, phase, read(endpoints.as_slice(), phase)));
            }
        }
        assert!(
            outcomes.iter().all(|(_, _, (requests, outcome))| {
                *requests == 0 && outcome.starts_with("private-settlement committee endpoint")
            }),
            "{outcomes:#?}"
        );
    }

    #[test]
    fn bundle_entry_points_check_every_leg_endpoint_list_before_any_request() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let authorities = barrier
            .manifest
            .legs
            .iter()
            .map(|leg| finalization_authority_v1(leg.route, leg.ordinal).0)
            .collect::<Vec<_>>();
        let mut outcomes = Vec::new();
        for (list, invalid) in invalid_committee_endpoint_lists_v1() {
            // The first leg's list is valid; only the later leg's list is not.
            let matrix = vec![committee_endpoint_fixture_v1(), invalid];
            assert_eq!(matrix.len(), barrier.manifest.legs.len());
            outcomes.push((
                list,
                "Prepare bundle",
                requests_sent_by_v1(&client, |client| {
                    client
                        .prepare_private_settlement_bundle_v1(
                            &matrix,
                            &barrier.manifest,
                            &authorities,
                            &barrier.deltas,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "recover or Prepare bundle",
                requests_sent_by_v1(&client, |client| {
                    client
                        .recover_or_prepare_private_settlement_bundle_v1(
                            &matrix,
                            &barrier.manifest,
                            &authorities,
                            &barrier.deltas,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "Commit bundle",
                requests_sent_by_v1(&client, |client| {
                    client
                        .commit_private_settlement_bundle_v1(&matrix, &barrier)
                        .map(drop)
                }),
            ));
            outcomes.push((
                list,
                "recover or Commit bundle",
                requests_sent_by_v1(&client, |client| {
                    client
                        .recover_or_commit_private_settlement_bundle_v1(&matrix, &barrier)
                        .map(drop)
                }),
            ));
        }
        assert!(
            outcomes.iter().all(|(_, _, (requests, outcome))| {
                *requests == 0 && outcome.starts_with("private-settlement committee endpoint")
            }),
            "{outcomes:#?}"
        );
    }

    #[test]
    fn single_endpoint_requests_refuse_an_invalid_base_without_panicking() {
        let client = client_with_base_url(base_url());
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, 0);
        let mut outcomes = Vec::new();
        for endpoint in [
            Url::parse("http://127.0.0.1:24000/committee").expect("no trailing slash"),
            Url::parse("http://127.0.0.1:24000/?replica=0").expect("with a query"),
        ] {
            outcomes.push((
                "availability share",
                requests_sent_by_v1(&client, |client| {
                    client
                        .request_private_settlement_availability_share_v1(&endpoint, &material)
                        .map(drop)
                }),
            ));
            outcomes.push((
                "Prepare vote",
                requests_sent_by_v1(&client, |client| {
                    client
                        .request_private_settlement_prepare_vote_v1(
                            &endpoint,
                            &barrier.manifest,
                            leg.payload_digest,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                "certificate handoff",
                requests_sent_by_v1(&client, |client| {
                    client
                        .persist_private_settlement_phase_certificate_v1(
                            &endpoint,
                            &barrier.manifest,
                            leg.payload_digest,
                            &barrier.prepare_certificates[0],
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                "Commit vote",
                requests_sent_by_v1(&client, |client| {
                    client
                        .request_private_settlement_commit_vote_v1(
                            &endpoint,
                            leg.payload_digest,
                            &barrier,
                            &authority,
                        )
                        .map(drop)
                }),
            ));
            outcomes.push((
                "certificate read",
                requests_sent_by_v1(&client, |client| {
                    client
                        .private_settlement_phase_certificates_from_v1(
                            &endpoint,
                            leg.payload_digest,
                        )
                        .map(drop)
                }),
            ));
        }
        assert!(
            outcomes.iter().all(|(_, (requests, outcome))| {
                *requests == 0 && outcome == "private-settlement committee endpoint is invalid"
            }),
            "{outcomes:#?}"
        );
    }

    #[test]
    fn exact_quorum_attempts_all_four_and_rejects_two_successes() {
        let endpoints = committee_endpoint_fixture_v1();
        let mut attempts = 0_usize;
        let result = collect_exact_private_settlement_quorum_v1(
            &endpoints,
            |_| {
                let attempt = attempts;
                attempts += 1;
                if attempt < 2 {
                    Ok(MockExactQuorumViewV1 {
                        view: 7,
                        authoritative_height: 10,
                    })
                } else {
                    Err(eyre!("mock endpoint unavailable"))
                }
            },
            |response| Ok((vec![response.view], response.authoritative_height)),
            "mock exact quorum unavailable",
        );
        assert!(result.is_err());
        assert_eq!(attempts, 4, "every committee endpoint must be attempted");
    }

    #[test]
    fn exact_quorum_rejects_split_two_plus_two_views() {
        let endpoints = committee_endpoint_fixture_v1();
        let mut attempts = 0_usize;
        let result = collect_exact_private_settlement_quorum_v1(
            &endpoints,
            |_| {
                let attempt = attempts;
                attempts += 1;
                Ok(MockExactQuorumViewV1 {
                    view: if attempt < 2 { 7 } else { 8 },
                    authoritative_height: 10 + u64::try_from(attempt).expect("attempt fits u64"),
                })
            },
            |response| Ok((vec![response.view], response.authoritative_height)),
            "mock exact quorum unavailable",
        );
        assert!(result.is_err());
        assert_eq!(attempts, 4);
    }

    #[test]
    fn exact_quorum_ignores_one_substituted_view_and_returns_middle_matching_height() {
        let endpoints = committee_endpoint_fixture_v1();
        let responses = [
            MockExactQuorumViewV1 {
                view: 7,
                authoritative_height: 11,
            },
            MockExactQuorumViewV1 {
                view: 7,
                authoritative_height: 19,
            },
            MockExactQuorumViewV1 {
                view: 8,
                authoritative_height: 200,
            },
            MockExactQuorumViewV1 {
                view: 7,
                authoritative_height: 17,
            },
        ];
        let mut attempts = 0_usize;
        let (response, quorum_height) = collect_exact_private_settlement_quorum_v1(
            &endpoints,
            |_| {
                let response = responses[attempts];
                attempts += 1;
                Ok(response)
            },
            |response| Ok((vec![response.view], response.authoritative_height)),
            "mock exact quorum unavailable",
        )
        .expect("three identical views form a quorum");
        assert_eq!(attempts, 4);
        assert_eq!(response.view, 7);
        assert_eq!(quorum_height, 17);
    }

    #[test]
    fn exact_quorum_height_rejects_one_same_view_high_outlier() {
        let endpoints = committee_endpoint_fixture_v1();
        let responses = [11_u64, 12, 13, 200];
        let mut attempts = 0_usize;
        let (_, quorum_height) = collect_exact_private_settlement_quorum_v1(
            &endpoints,
            |_| {
                let authoritative_height = responses[attempts];
                attempts += 1;
                Ok(MockExactQuorumViewV1 {
                    view: 7,
                    authoritative_height,
                })
            },
            |response| Ok((vec![response.view], response.authoritative_height)),
            "mock exact quorum unavailable",
        )
        .expect("four identical views form a quorum despite one height outlier");
        assert_eq!(attempts, 4);
        assert_eq!(quorum_height, 13, "one high outlier cannot select height");
    }

    #[test]
    fn approval_acknowledgement_quorum_ignores_one_substituted_responder() {
        let keys = (0_u8..4)
            .map(|index| KeyPair::from_seed(vec![0xC1 + index; 32], Algorithm::BlsNormal))
            .collect::<Vec<_>>();
        let validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(74),
                lane_id: LaneId::new(7),
                lane_incarnation: Hash::new(b"approval acknowledgement quorum incarnation"),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: vec![vec![0xA8; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        };
        let candidate = |endpoint_index: usize,
                         responder_index: usize,
                         newly_recorded: bool,
                         authoritative_height: u64| {
            let response = MockApprovalAcknowledgementV1 {
                collected: 1,
                required: 1,
                newly_recorded,
                authoritative_height,
            };
            PrivateSettlementAuthenticatedQuorumCandidateV1 {
                endpoint_index,
                authority: authority.clone(),
                responder: authority.validators[responder_index].clone(),
                canonical_view: vec![response.collected, response.required, 1],
                authoritative_height,
                response,
            }
        };
        let candidates = vec![
            candidate(0, 0, true, 11),
            candidate(1, 1, false, 13),
            candidate(2, 2, true, 17),
            candidate(3, 0, false, 19),
        ];
        let response =
            select_private_settlement_authenticated_quorum_v1(Some(&authority), candidates)
                .expect("three aligned signed acknowledgements form quorum");
        assert_eq!(response.authoritative_height, 13);
        assert!(!response.newly_recorded);
    }

    #[test]
    fn approval_acknowledgement_quorum_rejects_fewer_than_three_aligned_responders() {
        let validators = (0_u8..4)
            .map(|index| {
                PeerId::from(
                    KeyPair::from_seed(vec![0xD1 + index; 32], Algorithm::BlsNormal)
                        .public_key()
                        .clone(),
                )
            })
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(75),
                lane_id: LaneId::new(7),
                lane_incarnation: Hash::new(b"approval acknowledgement subquorum incarnation"),
            },
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: vec![vec![0xA9; PRIVATE_SETTLEMENT_BLS_BYTES_V1]; 4],
        };
        let candidates = [(0, 0), (1, 1), (2, 0), (3, 1)]
            .into_iter()
            .map(|(endpoint_index, responder_index)| {
                let response = MockApprovalAcknowledgementV1 {
                    collected: 1,
                    required: 1,
                    newly_recorded: endpoint_index == 0,
                    authoritative_height: 11 + u64::try_from(endpoint_index).expect("index fits"),
                };
                PrivateSettlementAuthenticatedQuorumCandidateV1 {
                    endpoint_index,
                    authority: authority.clone(),
                    responder: authority.validators[responder_index].clone(),
                    canonical_view: vec![response.collected, response.required, 1],
                    authoritative_height: response.authoritative_height,
                    response,
                }
            })
            .collect();
        assert!(
            select_private_settlement_authenticated_quorum_v1(Some(&authority), candidates)
                .is_err(),
            "two aligned and two substituted acknowledgement responders cannot form quorum"
        );
    }

    fn phase_fixture_v1() -> (
        PrivateSettlementCommitteeAuthorityV1,
        Vec<iroha_crypto::KeyPair>,
        PrivateSettlementPhaseBodyV1,
    ) {
        let route = iroha_data_model::nexus::PrivateSettlementRouteV1 {
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(31),
            lane_id: iroha_model_base::topology::LaneId::new(7),
            lane_incarnation: Hash::new(b"client-phase-incarnation"),
        };
        let keys = (0_u8..4)
            .map(|index| {
                iroha_crypto::KeyPair::from_seed(
                    vec![0x81_u8.saturating_add(index); 32],
                    Algorithm::BlsNormal,
                )
            })
            .collect::<Vec<_>>();
        let validators = keys
            .iter()
            .map(|key| iroha_model_base::peer::PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route,
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: keys
                .iter()
                .map(|key| {
                    iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("validator PoP")
                })
                .collect(),
        };
        let body = PrivateSettlementPhaseBodyV1 {
            network_id: iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
                iroha_data_model::block::BlockHeader,
            >::from_untyped_unchecked(
                Hash::new(b"client-phase-network"),
            )),
            bundle_id: Hash::new(b"client-phase-bundle"),
            manifest_digest: Hash::new(b"client-phase-manifest"),
            leg_ordinal: 0,
            route,
            delta_digest: Hash::new(b"client-phase-delta"),
            authority_digest: authority.digest().expect("authority digest"),
            prepared_bundle_digest: private_settlement_reserved_prepared_digest_v1(),
            phase: PrivateSettlementPhaseV1::Prepare,
            authority_context_height: 10,
            expiry_height: 100,
        };
        (authority, keys, body)
    }

    pub(super) fn phase_votes_v1(
        authority: &PrivateSettlementCommitteeAuthorityV1,
        keys: &[iroha_crypto::KeyPair],
        body: &PrivateSettlementPhaseBodyV1,
        indexes: &[usize],
    ) -> Vec<PrivateSettlementPhaseVoteV1> {
        let preimage = phase_signature_preimage_v1(body).expect("phase preimage");
        indexes
            .iter()
            .map(|index| PrivateSettlementPhaseVoteV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                body: *body,
                signer: authority.validators[*index].clone(),
                signature: PrivateSettlementMemberSignatureV1::sign(&keys[*index], &preimage)
                    .expect("phase signature"),
            })
            .collect()
    }

    fn availability_shares_v1(
        authority: &PrivateSettlementCommitteeAuthorityV1,
        keys: &[iroha_crypto::KeyPair],
    ) -> Vec<PrivateSettlementAvailabilityShareV1> {
        let body = PrivateSettlementSidecarAvailabilityBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
                iroha_data_model::block::BlockHeader,
            >::from_untyped_unchecked(
                Hash::new(b"client-availability-network"),
            )),
            bundle_id: Hash::new(b"client-availability-bundle"),
            leg_ordinal: 0,
            route: authority.route,
            authority_digest: authority.digest().expect("authority digest"),
            authority_context_height: 10,
            payload_digest: Hash::new(b"client-availability-payload"),
            payload_bytes: 128,
            retention_until_height: 100,
        };
        let preimage = body.signature_preimage().expect("availability preimage");
        keys.iter()
            .enumerate()
            .map(|(index, key)| PrivateSettlementAvailabilityShareV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                body,
                signer: authority.validators[index].clone(),
                signature: PrivateSettlementMemberSignatureV1::sign(key, &preimage)
                    .expect("availability signature"),
            })
            .collect()
    }

    pub(super) fn finalization_fixture_v1(
        client: &Client,
    ) -> (
        PrivateSettlementPrepareBarrierV1,
        Vec<PrivateSettlementPhaseCertificateV1>,
    ) {
        let (manifest, deltas) = finalization_manifest_v1(&client.network_id, &client.account);
        let authority_material = manifest
            .legs
            .iter()
            .map(|leg| finalization_authority_v1(leg.route, leg.ordinal))
            .collect::<Vec<_>>();
        let authorities = authority_material
            .iter()
            .map(|(authority, _)| authority.clone())
            .collect::<Vec<_>>();
        let prepare_certificates = authority_material
            .iter()
            .enumerate()
            .map(|(index, (authority, keys))| {
                let ordinal = u8::try_from(index).expect("fixture ordinal fits u8");
                let body = expected_phase_body_v1(
                    &manifest,
                    ordinal,
                    authority,
                    PrivateSettlementPhaseV1::Prepare,
                    private_settlement_reserved_prepared_digest_v1(),
                )
                .expect("finalization fixture Prepare body");
                aggregate_phase_votes_v1(
                    &body,
                    ordinal,
                    authority,
                    &phase_votes_v1(authority, keys, &body, &[0, 1, 2]),
                )
                .expect("finalization fixture Prepare QC")
            })
            .collect::<Vec<_>>();
        let barrier = Client::build_private_settlement_prepare_barrier_v1(
            manifest,
            &authorities,
            deltas,
            prepare_certificates,
        )
        .expect("finalization fixture barrier validates");
        let commits = authority_material
            .iter()
            .enumerate()
            .map(|(index, (authority, keys))| {
                let ordinal = u8::try_from(index).expect("fixture ordinal fits u8");
                let body = expected_phase_body_v1(
                    &barrier.manifest,
                    ordinal,
                    authority,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                )
                .expect("finalization fixture Commit body");
                aggregate_phase_votes_v1(
                    &body,
                    ordinal,
                    authority,
                    &phase_votes_v1(authority, keys, &body, &[0, 1, 2]),
                )
                .expect("finalization fixture Commit QC")
            })
            .collect();
        (barrier, commits)
    }

    #[test]
    fn sponsor_context_checks_network_and_authority_independently() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let manifest = &barrier.manifest;
        validate_private_settlement_sponsor_context_v1(
            manifest,
            &client.network_id,
            &client.account,
            "binding mismatch",
        )
        .expect("exact sponsor context");
        let other_network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"private-settlement-other-network"),
        ));
        let (other_sponsor, _) = iroha_test_samples::gen_account_in("other-settlement-sponsor");
        for (network_id, sponsor) in [
            (&other_network, &client.account),
            (&client.network_id, &other_sponsor),
        ] {
            let error = validate_private_settlement_sponsor_context_v1(
                manifest,
                network_id,
                sponsor,
                "binding mismatch",
            )
            .expect_err("each independent context substitution must fail");
            assert_eq!(error.to_string(), "binding mismatch");
        }
    }

    fn phase_recovery_response_fixture_v1(
        response: &PrivateSettlementPhaseCertificatesResponseV1,
    ) -> Response<Vec<u8>> {
        Response::builder()
            .status(StatusCode::OK)
            .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
            .body(norito::json::to_vec(response).expect("encode recovery fixture"))
            .expect("response build")
    }

    #[test]
    fn a_carried_certificate_is_reused_only_for_its_exact_leg_statement() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let manifest = &barrier.manifest;
        assert!(manifest.legs.len() >= 2);
        let leg = &manifest.legs[0];
        let authority = barrier
            .authority_catalog
            .authority_for_leg(manifest, 0)
            .expect("fixture authority");
        let (other, _) = finalization_authority_v1(leg.route, 1);
        let (prepare, commit) = (
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        );
        let reserved = private_settlement_reserved_prepared_digest_v1();
        let barrier_digest = barrier.prepared_bundle_digest;
        revalidate_carried_certificate_v1(
            manifest,
            leg.payload_digest,
            &authority,
            prepare,
            reserved,
            &barrier.prepare_certificates[0],
        )
        .expect("the leg's Prepare QC");
        revalidate_carried_certificate_v1(
            manifest,
            leg.payload_digest,
            &authority,
            commit,
            barrier_digest,
            &commits[0],
        )
        .expect("the leg's Commit QC");
        // Another barrier, leg, roster or phase refuses the same Commit QC.
        for (payload, roster, phase, digest) in [
            (
                leg.payload_digest,
                &authority,
                commit,
                Hash::new(b"another barrier"),
            ),
            (
                manifest.legs[1].payload_digest,
                &authority,
                commit,
                barrier_digest,
            ),
            (leg.payload_digest, &other, commit, barrier_digest),
            (leg.payload_digest, &authority, prepare, reserved),
        ] {
            assert!(
                revalidate_carried_certificate_v1(
                    manifest,
                    payload,
                    roster,
                    phase,
                    digest,
                    &commits[0]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn commit_calls_refuse_a_roster_the_barrier_does_not_assign_before_any_request() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let endpoints = committee_endpoint_fixture_v1();
        let leg = &barrier.manifest.legs[0];
        // Another committee's internally valid roster, bound to leg 0's route: a stale or
        // contradictory configuration. The barrier's catalog assigns leg 0 a different one.
        let (other, _) = finalization_authority_v1(leg.route, 1);
        assert_ne!(
            other,
            barrier
                .authority_catalog
                .authority_for_leg(&barrier.manifest, 0)
                .expect("fixture authority")
        );
        expected_phase_body_v1(
            &barrier.manifest,
            0,
            &other,
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest,
        )
        .expect("the roster's shape and route alone pass the phase-body check");
        // Every member would answer that it misses the Prepare QC, the reply that selects
        // it for the registered certificate's repair.
        let response = PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: barrier.manifest.bundle_id,
            payload_digest: leg.payload_digest,
            leg_ordinal: 0,
            lifecycle: PrivateSettlementLifecycleDtoV1::Audited,
            prepare_certificate: None,
            commit_certificate: None,
        };
        for call in [
            "certify_private_settlement_commit_v1",
            "recover_or_certify_private_settlement_commit_v1",
            "recover_private_settlement_commit_certificate_v1",
            "request_private_settlement_commit_vote_v1",
        ] {
            let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
            let result = with_mock_http(
                respond_with(&snapshots, phase_recovery_response_fixture_v1(&response)),
                |transport| {
                    let client = client.clone().with_test_http_transport(transport);
                    match call {
                        "certify_private_settlement_commit_v1" => client
                            .certify_private_settlement_commit_v1(
                                &endpoints,
                                leg.payload_digest,
                                &barrier,
                                &other,
                            )
                            .map(drop),
                        "recover_or_certify_private_settlement_commit_v1" => client
                            .recover_or_certify_private_settlement_commit_v1(
                                &endpoints,
                                leg.payload_digest,
                                &barrier,
                                &other,
                            )
                            .map(drop),
                        "recover_private_settlement_commit_certificate_v1" => client
                            .recover_private_settlement_commit_certificate_v1(
                                &endpoints,
                                leg.payload_digest,
                                &barrier,
                                &other,
                            )
                            .map(drop),
                        _ => client
                            .request_private_settlement_commit_vote_v1(
                                &endpoints[0],
                                leg.payload_digest,
                                &barrier,
                                &other,
                            )
                            .map(drop),
                    }
                },
            );
            let sent = snapshots
                .lock()
                .expect("snapshots")
                .iter()
                .map(|request| request.url.path().to_owned())
                .collect::<Vec<_>>();
            assert!(
                sent.is_empty(),
                "{call} sent {} requests for a roster the barrier does not assign: {sent:?}; \
                 result: {result:?}",
                sent.len()
            );
            let error = result.expect_err("a contradictory roster is refused");
            assert_eq!(
                error.downcast_ref::<PrivateSettlementCommitAuthorityError>(),
                Some(&PrivateSettlementCommitAuthorityError { leg_ordinal: 0 }),
                "{call}: {error:#}"
            );
        }
    }

    #[test]
    fn recovery_scope_selects_bound_certificates_and_rejects_substitution() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let endpoints = committee_endpoint_fixture_v1();
        let payload_digest = barrier.manifest.legs[0].payload_digest;
        let authority = barrier
            .authority_catalog
            .authority_for_leg(&barrier.manifest, 0)
            .expect("fixture authority");
        let response = PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: barrier.manifest.bundle_id,
            payload_digest,
            leg_ordinal: 0,
            lifecycle: PrivateSettlementLifecycleDtoV1::CommitCertified,
            prepare_certificate: Some(barrier.prepare_certificates[0].clone()),
            commit_certificate: Some(commits[0].clone()),
        };
        for phase in [
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementPhaseV1::Commit,
        ] {
            let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
            let recovered = with_mock_http(
                respond_with(&snapshots, phase_recovery_response_fixture_v1(&response)),
                |transport| {
                    let context = client.clone().with_test_http_transport(transport);
                    match phase {
                        PrivateSettlementPhaseV1::Prepare => context
                            .recover_private_settlement_prepare_certificate_v1(
                                &endpoints,
                                &barrier.manifest,
                                payload_digest,
                                &authority,
                            ),
                        PrivateSettlementPhaseV1::Commit => context
                            .recover_private_settlement_commit_certificate_v1(
                                &endpoints,
                                payload_digest,
                                &barrier,
                                &authority,
                            ),
                    }
                },
            )
            .expect("exact committee recovery")
            .expect("certificate exists");
            let expected = match phase {
                PrivateSettlementPhaseV1::Prepare => &barrier.prepare_certificates[0],
                PrivateSettlementPhaseV1::Commit => &commits[0],
            };
            assert_eq!(&recovered, expected);
            assert_eq!(snapshots.lock().expect("snapshots").len(), 4);
        }
        let mut substituted = response;
        substituted
            .commit_certificate
            .as_mut()
            .expect("fixture Commit certificate")
            .body
            .prepared_bundle_digest = Hash::new(b"substituted-recovery-barrier");
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let error = with_mock_http(
            respond_with(&snapshots, phase_recovery_response_fixture_v1(&substituted)),
            |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .recover_private_settlement_commit_certificate_v1(
                        &endpoints,
                        payload_digest,
                        &barrier,
                        &authority,
                    )
            },
        )
        .expect_err("Commit recovery cannot substitute its prepared bundle");
        assert!(
            error
                .to_string()
                .contains("three valid committee responses")
        );
        assert_eq!(snapshots.lock().expect("snapshots").len(), 4);
    }

    #[test]
    fn resource_paths_are_exact_and_query_free() {
        let digest = Hash::new(b"private-settlement-client-path");
        let encoded = digest.to_string();
        assert_eq!(
            private_settlement_resource_path_v1("legs", &digest, "/status"),
            format!("v1/nexus/private-settlements/legs/{encoded}/status")
        );
        assert_eq!(
            private_settlement_resource_path_v1("bundles", &digest, "/receipt"),
            format!("v1/nexus/private-settlements/bundles/{encoded}/receipt")
        );
        assert_eq!(
            private_settlement_resource_path_v1("legs", &digest, "/phase-certificates"),
            format!("v1/nexus/private-settlements/legs/{encoded}/phase-certificates")
        );
    }

    #[test]
    fn client_phase_aggregation_requires_exact_three_distinct_valid_votes() {
        let (authority, keys, body) = phase_fixture_v1();
        let exact = phase_votes_v1(&authority, &keys, &body, &[0, 1, 3]);
        let certificate =
            aggregate_phase_votes_v1(&body, 0, &authority, &exact).expect("exact quorum");
        assert_eq!(certificate.signers_bitmap, 0b1011);
        assert!(validate_phase_certificate_v1(&certificate, &body, 0, &authority).is_ok());

        assert!(
            aggregate_phase_votes_v1(
                &body,
                0,
                &authority,
                &phase_votes_v1(&authority, &keys, &body, &[0, 1]),
            )
            .is_err()
        );
        assert!(
            aggregate_phase_votes_v1(
                &body,
                0,
                &authority,
                &phase_votes_v1(&authority, &keys, &body, &[0, 1, 2, 3]),
            )
            .is_err()
        );

        let mut duplicate = phase_votes_v1(&authority, &keys, &body, &[0, 1, 2]);
        duplicate[1] = duplicate[0].clone();
        assert!(aggregate_phase_votes_v1(&body, 0, &authority, &duplicate).is_err());
        let mut malformed = phase_votes_v1(&authority, &keys, &body, &[0, 1, 2]);
        corrupt_member_signature_v1(&mut malformed[2].signature);
        assert!(aggregate_phase_votes_v1(&body, 0, &authority, &malformed).is_err());

        let all_four = phase_votes_v1(&authority, &keys, &body, &[0, 1, 2, 3]);
        let selected = canonical_phase_vote_quorum_v1(&all_four, &[], &[])
            .expect("four-endpoint fanout deterministically selects a quorum");
        assert_eq!(selected.len(), 3);
        assert_eq!(selected[0].signer, authority.validators[0]);
        assert_eq!(selected[1].signer, authority.validators[1]);
        assert_eq!(selected[2].signer, authority.validators[2]);
        assert!(
            canonical_phase_vote_quorum_v1(
                &phase_votes_v1(&authority, &keys, &body, &[0, 1],),
                &[],
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn phase_quorum_unavailable_is_a_typed_error_with_a_stable_display() {
        let (authority, keys, body) = phase_fixture_v1();
        let error = canonical_phase_vote_quorum_v1(
            &phase_votes_v1(&authority, &keys, &body, &[0, 1]),
            &[],
            &[],
        )
        .expect_err("two votes are not a quorum");
        assert_eq!(
            error.to_string(),
            "private-settlement phase quorum is unavailable"
        );
        assert!(
            error.downcast_ref::<&'static str>().is_none()
                && error.downcast_ref::<String>().is_none(),
            "callers must not have to match the display text"
        );
        let typed = error
            .downcast_ref::<PrivateSettlementPhaseQuorumError>()
            .expect("typed phase quorum error");
        assert_eq!(typed.verified_votes(), 2);
        assert!(typed.substituted_roster_indices().is_empty());
        assert!(format!("{error:#}").contains("verified_votes=2, required_quorum=3"));
        // The match an integration harness can use on the prepared operation's cause.
        let wrapped: std::result::Result<(), _> = Err(PrivateSettlementError::Protocol(error));
        assert!(matches!(
            &wrapped,
            Err(PrivateSettlementError::Protocol(cause))
                if cause.downcast_ref::<PrivateSettlementPhaseQuorumError>().is_some()
                    && cause.to_string() == "private-settlement phase quorum is unavailable"
        ));
    }

    #[test]
    fn commit_phase_rejections_are_named_and_never_counted_as_votes() {
        let (authority, keys, body) = phase_fixture_v1();
        let votes = phase_votes_v1(&authority, &keys, &body, &[0, 1]);
        let error = canonical_phase_vote_quorum_v1(&votes, &[], &[2, 3])
            .expect_err("two votes and two refusals are not a quorum");
        let typed = error
            .downcast_ref::<PrivateSettlementPhaseQuorumError>()
            .expect("typed phase quorum error");
        assert_eq!(typed.verified_votes(), 2);
        assert_eq!(typed.phase_rejected_roster_indices(), &[2, 3]);
        assert!(typed.refusals_could_complete_quorum());
        assert!(format!("{error:#}").contains(
            "verified_votes=2, required_quorum=3; roster[2]=phase_rejected; roster[3]=phase_rejected"
        ));
        assert_eq!(
            error.to_string(),
            "private-settlement phase quorum is unavailable"
        );
        // One vote and one refusal could not complete a quorum of three, nor could votes alone.
        for (voted, refused) in [(1, &[3][..]), (2, &[][..]), (0, &[1, 2][..])] {
            let short = canonical_phase_vote_quorum_v1(&votes[..voted], &[], refused)
                .expect_err("not a quorum");
            assert!(
                !short
                    .downcast_ref::<PrivateSettlementPhaseQuorumError>()
                    .unwrap()
                    .refusals_could_complete_quorum(),
                "{voted} votes, refusals {refused:?}"
            );
        }
        // Only status 400 with the recognized public code is the uniform phase rejection.
        let reply = |status: u16, code: &str| {
            Response::builder()
                .status(status)
                .header("Content-Type", APPLICATION_JSON)
                .body(norito::json::to_vec(&ErrorEnvelope::new(code, "redacted")).unwrap())
                .unwrap()
        };
        assert!(private_settlement_phase_rejected_v1(&reply(
            400,
            "private_settlement_phase_rejected"
        )));
        for (status, code) in [
            (404, "private_settlement_phase_rejected"),
            (400, "private_settlement_invalid_request"),
            (404, "private_settlement_unavailable"),
            (503, "private_settlement_overloaded"),
        ] {
            assert!(
                !private_settlement_phase_rejected_v1(&reply(status, code)),
                "{status} {code}"
            );
        }
        assert_eq!(
            PrivateSettlementCommitVoteRejectedV1.to_string(),
            "private-settlement Commit vote failed: private_settlement_phase_rejected"
        );
    }

    #[test]
    fn only_409_with_the_store_conflict_code_is_an_upload_conflict() {
        let reply = |status: u16, code: &str| {
            Response::builder()
                .status(status)
                .header("Content-Type", APPLICATION_JSON)
                .body(norito::json::to_vec(&ErrorEnvelope::new(code, "redacted")).unwrap())
                .unwrap()
        };
        assert!(private_settlement_conflict_v1(&reply(
            409,
            "private_settlement_conflict"
        )));
        for (status, code) in [
            (409, "private_settlement_invalid_transition"),
            (409, "conflict"),
            (400, "private_settlement_conflict"),
            (503, "private_settlement_overloaded"),
        ] {
            assert!(
                !private_settlement_conflict_v1(&reply(status, code)),
                "{status} {code}"
            );
        }
        assert_eq!(
            PrivateSettlementLegUploadConflictV1.to_string(),
            "private-settlement leg upload failed: private_settlement_conflict"
        );
    }

    #[test]
    fn phase_certificate_recovery_response_is_exact_and_monotonic() {
        let (authority, keys, prepare_body) = phase_fixture_v1();
        let prepare = aggregate_phase_votes_v1(
            &prepare_body,
            0,
            &authority,
            &phase_votes_v1(&authority, &keys, &prepare_body, &[0, 1, 2]),
        )
        .expect("Prepare QC");
        let payload_digest = Hash::new(b"client-recovered-phase-payload");
        let prepared = PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: prepare_body.bundle_id,
            payload_digest,
            leg_ordinal: 0,
            lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
            prepare_certificate: Some(prepare.clone()),
            commit_certificate: None,
        };
        assert!(validate_phase_certificates_response_v1(payload_digest, &prepared).is_ok());

        let mut incomplete = prepared.clone();
        incomplete.lifecycle = PrivateSettlementLifecycleDtoV1::CommitCertified;
        assert!(validate_phase_certificates_response_v1(payload_digest, &incomplete).is_err());

        let mut commit_body = prepare_body;
        commit_body.phase = PrivateSettlementPhaseV1::Commit;
        commit_body.prepared_bundle_digest = Hash::new(b"client-recovered-prepared-bundle");
        let commit = aggregate_phase_votes_v1(
            &commit_body,
            0,
            &authority,
            &phase_votes_v1(&authority, &keys, &commit_body, &[0, 1, 2]),
        )
        .expect("Commit QC");
        let complete = PrivateSettlementPhaseCertificatesResponseV1 {
            lifecycle: PrivateSettlementLifecycleDtoV1::CommitCertified,
            commit_certificate: Some(commit),
            ..prepared
        };
        assert!(validate_phase_certificates_response_v1(payload_digest, &complete).is_ok());

        let mut substituted = complete;
        substituted.payload_digest = Hash::new(b"substituted-recovery-payload");
        assert!(validate_phase_certificates_response_v1(payload_digest, &substituted).is_err());
    }

    #[test]
    fn phase_certificate_acknowledgement_accepts_monotonic_prepare_replay() {
        assert!(phase_certificate_acknowledgement_is_valid_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementLifecycleDtoV1::Prepared,
        ));
        assert!(phase_certificate_acknowledgement_is_valid_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementLifecycleDtoV1::CommitCertified,
        ));
        assert!(!phase_certificate_acknowledgement_is_valid_v1(
            PrivateSettlementPhaseV1::Prepare,
            PrivateSettlementLifecycleDtoV1::Audited,
        ));
        assert!(phase_certificate_acknowledgement_is_valid_v1(
            PrivateSettlementPhaseV1::Commit,
            PrivateSettlementLifecycleDtoV1::CommitCertified,
        ));
        assert!(!phase_certificate_acknowledgement_is_valid_v1(
            PrivateSettlementPhaseV1::Commit,
            PrivateSettlementLifecycleDtoV1::Prepared,
        ));
    }

    #[test]
    fn recovered_phase_certificates_normalize_quorum_equivalent_signer_sets() {
        let (authority, keys, body) = phase_fixture_v1();
        let first = aggregate_phase_votes_v1(
            &body,
            0,
            &authority,
            &phase_votes_v1(&authority, &keys, &body, &[0, 1, 2]),
        )
        .expect("first exact quorum");
        let second = aggregate_phase_votes_v1(
            &body,
            0,
            &authority,
            &phase_votes_v1(&authority, &keys, &body, &[1, 2, 3]),
        )
        .expect("second exact quorum");
        assert_ne!(first, second);
        assert!(phase_certificates_are_quorum_equivalent_v1(&first, &second));

        let expected = std::cmp::min(first.clone(), second.clone());
        let mut recovered = None;
        retain_canonical_phase_certificate_v1(&mut recovered, second);
        retain_canonical_phase_certificate_v1(&mut recovered, first.clone());
        assert_eq!(recovered, Some(expected));

        let mut different_statement = first;
        different_statement.body.delta_digest = Hash::new(b"different recovered statement");
        assert!(!phase_certificates_are_quorum_equivalent_v1(
            recovered.as_ref().expect("canonical recovery"),
            &different_statement,
        ));
    }

    #[test]
    fn prepare_registration_builder_constructs_one_exact_fee_bound_carrier() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let request = client
            .build_private_settlement_prepare_registration_request_v1(
                &barrier,
                u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                    .expect("hard carrier ceiling fits u64"),
            )
            .expect("complete Prepare barrier builds a registration request");

        assert_eq!(
            exact_private_settlement_carrier_v1(&request.transaction)
                .expect("registration is an exact direct carrier"),
            &barrier.manifest
        );
        assert_eq!(request.transaction.authority(), barrier.manifest.sponsor());
        assert_eq!(
            request.transaction.fee_payment_intent(),
            &barrier.manifest.public_fee_intent
        );
        let Executable::Instructions(instructions) = request.transaction.instructions() else {
            panic!("registration builder emitted a non-instruction executable");
        };
        let [instruction] = instructions.as_ref() else {
            panic!("registration builder did not emit exactly one instruction");
        };
        let registration = instruction
            .as_any()
            .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
            .expect("sole instruction is the Prepare registration carrier");
        assert_eq!(registration.barrier, barrier);
    }

    #[test]
    fn prepare_registration_builder_refuses_one_byte_below_the_continuation_reservation() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let unbounded = client
            .build_private_settlement_prepare_registration_request_v1(
                &barrier,
                u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                    .expect("hard carrier ceiling fits u64"),
            )
            .expect("complete Prepare barrier builds a registration request");
        let reserved = iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
            &unbounded.transaction,
            &RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
        )
        .expect("admission sizes the original continuation");
        let frame = SignedTransaction::canonical_frame_len_from_wire_len_v1(
            unbounded
                .transaction
                .encode_wire_v1()
                .expect("registration encodes")
                .len(),
        )
        .expect("registration frame length fits");
        // Admission requires both the canonical frame and the reservation to fit;
        // the reservation is the larger of the two.
        assert!(u64::try_from(frame).expect("frame length fits u64") < reserved);

        let exact = client
            .build_private_settlement_prepare_registration_request_v1(&barrier, reserved)
            .expect("admission accepts a Register at its exact reservation");
        assert_eq!(
            iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
                &exact.transaction,
                &RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
            )
            .expect("admission sizes the original continuation"),
            reserved
        );
        assert!(
            client
                .build_private_settlement_prepare_registration_request_v1(&barrier, reserved - 1)
                .is_err(),
            "admission refuses a Register one byte below its reservation"
        );
    }

    #[test]
    fn abort_builder_constructs_one_exact_fee_bound_carrier() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
        let request = client
            .build_private_settlement_abort_request_v1(
                &barrier.manifest,
                reason,
                u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                    .expect("hard carrier ceiling fits u64"),
            )
            .expect("valid manifest builds an abort request");

        assert_eq!(
            exact_private_settlement_carrier_v1(&request.transaction)
                .expect("abort is an exact direct carrier"),
            &barrier.manifest
        );
        assert_eq!(
            request.transaction.network_id(),
            Some(&barrier.manifest.network_id)
        );
        assert_eq!(request.transaction.authority(), barrier.manifest.sponsor());
        assert_eq!(
            request.transaction.fee_payment_intent(),
            &barrier.manifest.public_fee_intent
        );
        let Executable::Instructions(instructions) = request.transaction.instructions() else {
            panic!("abort builder emitted a non-instruction executable");
        };
        let [instruction] = instructions.as_ref() else {
            panic!("abort builder did not emit exactly one instruction");
        };
        let abort = instruction
            .as_any()
            .downcast_ref::<AbortAtomicPrivateSettlementV1>()
            .expect("sole instruction is the abort carrier");
        assert_eq!(abort.manifest, barrier.manifest);
        assert_eq!(abort.reason, reason);
    }

    #[test]
    fn abort_builder_rejects_invalid_manifest_sponsor_and_frame_bounds() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let reason = PrivateSettlementAbortReasonV1::SidecarUnavailable;
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("hard carrier ceiling fits u64");

        assert!(
            client
                .build_private_settlement_abort_request_v1(&barrier.manifest, reason, 0)
                .is_err()
        );
        assert!(
            client
                .build_private_settlement_abort_request_v1(&barrier.manifest, reason, hard_max + 1,)
                .is_err()
        );

        let request = client
            .build_private_settlement_abort_request_v1(&barrier.manifest, reason, hard_max)
            .expect("hard ceiling admits fixture");
        // Admission measures the canonical signed frame, not the bare wire.
        let exact_signed_frame = SignedTransaction::canonical_frame_len_from_wire_len_v1(
            request
                .transaction
                .encode_wire_v1()
                .expect("fixture signed abort transaction encodes")
                .len(),
        )
        .and_then(|frame| u64::try_from(frame).ok())
        .expect("fixture signed abort frame length fits u64");
        client
            .build_private_settlement_abort_request_v1(
                &barrier.manifest,
                reason,
                exact_signed_frame,
            )
            .expect("an exact signed-frame bound is inclusive");
        assert!(
            client
                .build_private_settlement_abort_request_v1(
                    &barrier.manifest,
                    reason,
                    exact_signed_frame - 1,
                )
                .is_err()
        );

        let mut malformed = barrier.manifest.clone();
        malformed.bundle_id = Hash::new(b"substituted-client-abort-bundle");
        assert!(
            client
                .build_private_settlement_abort_request_v1(&malformed, reason, hard_max)
                .is_err()
        );

        let (outsider, _) = iroha_test_samples::gen_account_in("client-abort-outsider");
        // `new` is the only way to set the sponsor, together with its (single-key: absent)
        // policy (`specs/account_id_commitment.md` section 6.2).
        let original = &barrier.manifest;
        let mut substituted_sponsor = AtomicPrivateSettlementV1::new(
            original.version,
            original.network_id,
            original.bundle_id,
            original.authority_context_height,
            original.expiry_height,
            outsider,
            None,
            original.public_fee_intent.clone(),
            original.fee_intent_digest,
            original.reimbursement_terms_commitment,
            original.reimbursement_leg_ordinal,
            original.legs.clone(),
        );
        substituted_sponsor.bundle_id = substituted_sponsor
            .computed_bundle_id()
            .expect("substituted sponsor manifest hashes");
        substituted_sponsor
            .validate()
            .expect("substituted sponsor manifest remains structurally valid");
        assert!(
            client
                .build_private_settlement_abort_request_v1(&substituted_sponsor, reason, hard_max,)
                .is_err()
        );
    }

    #[test]
    fn cleanup_builders_hold_the_signed_frame_to_the_cleanup_frame_within_the_allowance() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let cleanup =
            iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1;
        let abort = |allowance| {
            client.build_private_settlement_abort_request_v1(
                &barrier.manifest,
                PrivateSettlementAbortReasonV1::Expired,
                allowance,
            )
        };
        let finalize = |allowance| {
            client.build_private_settlement_finalization_request_v1(&barrier, &commits, allowance)
        };
        let builders: [(
            &str,
            &dyn Fn(u64) -> Result<PrivateSettlementBundleSubmitRequestV1>,
        ); 2] = [("abort", &abort), ("finalize", &finalize)];
        for (name, build) in builders {
            let request = build(cleanup).expect("the full cleanup allowance builds the fixture");
            let wire = request
                .transaction
                .encode_wire_v1()
                .expect("the fixture cleanup encodes")
                .len();
            assert!(
                carrier_within_admission_limit_v1(&request.transaction, wire, cleanup),
                "{name}: admission's fixed cleanup frame accepts the fixture cleanup"
            );
            let frame = SignedTransaction::canonical_frame_len_from_wire_len_v1(wire)
                .and_then(|frame| u64::try_from(frame).ok())
                .expect("the fixture frame length fits u64");
            let wire = u64::try_from(wire).expect("the fixture wire length fits u64");
            // Admission measures the canonical frame, which is larger than the bare wire.
            assert!(frame > wire, "{name}: the canonical frame exceeds the wire");
            build(frame).unwrap_or_else(|error| {
                panic!("{name}: an allowance of exactly the canonical frame is inclusive: {error}")
            });
            assert!(
                build(frame - 1).is_err(),
                "{name}: an allowance one byte below the canonical frame is refused"
            );
            assert!(
                build(wire).is_err(),
                "{name}: an allowance of the bare wire length is below the frame and is refused"
            );
        }
    }

    #[test]
    fn blocking_prepare_registration_retries_until_state_applied() {
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let admitted: Arc<Mutex<Option<(String, Hash, Hash)>>> = Arc::new(Mutex::new(None));
        let status_polls = Arc::new(Mutex::new(0_u64));
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let responder = {
            let snapshots = Arc::clone(&snapshots);
            let admitted = Arc::clone(&admitted);
            let status_polls = Arc::clone(&status_polls);
            move |snapshot: crate::http_default::RequestSnapshot| {
                let path = snapshot.url.path().to_owned();
                snapshots
                    .lock()
                    .expect("snapshot lock")
                    .push(snapshot.clone());
                if path == "/v1/nexus/private-settlements/bundles" {
                    let request: PrivateSettlementBundleSubmitRequestV1 =
                        norito::json::from_slice(&snapshot.body)
                            .expect("decode submitted Prepare registration");
                    let manifest = exact_private_settlement_carrier_v1(&request.transaction)
                        .expect("submitted registration is exact");
                    let signed_hash = request.transaction.hash();
                    let signed_hash_literal = signed_hash.to_string();
                    let carrier_id = Hash::from(signed_hash);
                    *admitted.lock().expect("admission lock") =
                        Some((signed_hash_literal, carrier_id, manifest.bundle_id));
                    let response = PrivateSettlementBundleSubmitResponseV1 {
                        bundle_id: manifest.bundle_id,
                        accepted_at_height: 9,
                        carrier_id,
                    };
                    return Ok(Response::builder()
                        .status(StatusCode::ACCEPTED)
                        .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                        .body(norito::json::to_vec(&response).expect("encode admission response"))
                        .expect("admission response"));
                }
                assert_eq!(path, "/v1/pipeline/transactions/status");
                let (hash, _, _) = admitted
                    .lock()
                    .expect("admission lock")
                    .clone()
                    .expect("status cannot precede admission");
                let mut polls = status_polls.lock().expect("status poll lock");
                *polls += 1;
                let resolved_from = match *polls {
                    1 => "cache",
                    2 => "state",
                    _ => panic!("no status read may follow state finality"),
                };
                let response = norito::json!({
                    "hash": hash,
                    "status": { "kind": "Applied", "block_height": 10 },
                    "scope": "global",
                    "resolved_from": resolved_from
                });
                Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                    .body(
                        norito::json::to_vec(&response)
                            .expect("encode transaction status response"),
                    )
                    .expect("transaction status response"))
            }
        };

        let accepted = with_mock_http(responder, |mock_transport| {
            let client = client
                .clone()
                .with_test_http_transport(mock_transport.clone());

            client.register_private_settlement_prepare_and_wait_v1(
                &barrier,
                u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                    .expect("hard carrier ceiling fits u64"),
                // The scripted responses end this wait after two polls, whatever the host's
                // speed. `transaction_wait_tests` covers the deadline.
                TransactionWaitOptions {
                    poll_interval: Duration::from_millis(1),
                    ..TransactionWaitOptions::default()
                },
            )
        })
        .expect("registration waits through cache-only status until state finality");
        let (_, carrier_id, bundle_id) = admitted
            .lock()
            .expect("admission lock")
            .clone()
            .expect("registration was submitted");
        assert_eq!(accepted.carrier_id, carrier_id);
        assert_eq!(accepted.bundle_id, bundle_id);
        assert_eq!(*status_polls.lock().expect("status poll lock"), 2);
        let paths = snapshots
            .lock()
            .expect("snapshot lock")
            .iter()
            .map(|snapshot| snapshot.url.path().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                "/v1/nexus/private-settlements/bundles",
                "/v1/pipeline/transactions/status",
                "/v1/pipeline/transactions/status",
            ]
        );
    }

    #[test]
    fn prepare_registration_wait_types_an_unknown_outcome_apart_from_a_final_failure() {
        // A zero wait ends before the first status read, so no clock decides this test.
        for (timeout, expected_reads) in [(Duration::ZERO, 0), (Duration::from_secs(30), 1)] {
            let submitted: Arc<Mutex<Option<Hash>>> = Arc::new(Mutex::new(None));
            let reads = Arc::new(Mutex::new(0_u64));
            let client = client_with_base_url(base_url());
            let (barrier, _) = finalization_fixture_v1(&client);
            let responder = {
                let submitted = Arc::clone(&submitted);
                let reads = Arc::clone(&reads);
                move |snapshot: crate::http_default::RequestSnapshot| {
                    let (status, body) = if snapshot.url.path()
                        == "/v1/nexus/private-settlements/bundles"
                    {
                        let request: PrivateSettlementBundleSubmitRequestV1 =
                            norito::json::from_slice(&snapshot.body)
                                .expect("decode submitted Prepare registration");
                        let manifest = exact_private_settlement_carrier_v1(&request.transaction)
                            .expect("submitted registration is exact");
                        let carrier_id = Hash::from(request.transaction.hash());
                        assert_eq!(
                            submitted.lock().expect("lock").replace(carrier_id),
                            None,
                            "one registration is submitted"
                        );
                        let response = PrivateSettlementBundleSubmitResponseV1 {
                            bundle_id: manifest.bundle_id,
                            accepted_at_height: 9,
                            carrier_id,
                        };
                        (StatusCode::ACCEPTED, norito::json::to_vec(&response))
                    } else {
                        assert_eq!(snapshot.url.path(), "/v1/pipeline/transactions/status");
                        *reads.lock().expect("lock") += 1;
                        let hash = submitted.lock().expect("lock").expect("submitted first");
                        let response = norito::json!({
                            "hash": (hash.to_string()),
                            "status": { "kind": "Expired" },
                            "scope": "global",
                            "resolved_from": "state"
                        });
                        (StatusCode::OK, norito::json::to_vec(&response))
                    };
                    Ok(Response::builder()
                        .status(status)
                        .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                        .body(body.expect("encode response"))
                        .expect("response"))
                }
            };
            let error = with_mock_http(responder, |mock_transport| {
                client
                    .clone()
                    .with_test_http_transport(mock_transport.clone())
                    .register_private_settlement_prepare_and_wait_v1(
                        &barrier,
                        u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                            .expect("hard carrier ceiling fits u64"),
                        TransactionWaitOptions {
                            timeout,
                            poll_interval: Duration::from_millis(1),
                        },
                    )
            })
            .expect_err("the registration is not applied");
            let unknown = error
                .chain()
                .find_map(|cause| cause.downcast_ref::<TransactionDispatchOutcomeUnknownError>());
            let failure = error
                .chain()
                .find_map(|cause| cause.downcast_ref::<TransactionFinalityFailure>());
            assert_eq!(*reads.lock().expect("lock"), expected_reads);
            if expected_reads == 0 {
                let unknown = unknown.expect("an unanswered wait keeps the transaction identity");
                assert_eq!(
                    Some(Hash::from(*unknown.signed_transaction_hash())),
                    *submitted.lock().expect("lock")
                );
                assert!(failure.is_none());
            } else {
                assert!(failure.is_some(), "an expired registration is final");
                assert!(unknown.is_none());
            }
        }
    }

    #[test]
    fn finalization_builder_constructs_one_exact_sponsor_signed_carrier() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let request = client
            .build_private_settlement_finalization_request_v1(
                &barrier,
                &commits,
                u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
                    .expect("hard carrier ceiling fits u64"),
            )
            .expect("complete certified barrier builds a finalization request");

        let signed_manifest = exact_private_settlement_carrier_v1(&request.transaction)
            .expect("builder emits an exact direct carrier");
        assert_eq!(signed_manifest, &barrier.manifest);
        assert_eq!(
            request.transaction.network_id(),
            Some(&barrier.manifest.network_id)
        );
        assert_eq!(request.transaction.authority(), barrier.manifest.sponsor());
        assert_eq!(
            request.transaction.fee_payment_intent(),
            &barrier.manifest.public_fee_intent
        );
        let Executable::Instructions(instructions) = request.transaction.instructions() else {
            panic!("finalization builder emitted a non-instruction executable");
        };
        assert_eq!(instructions.len(), 1);
        let carrier = instructions[0]
            .as_any()
            .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
            .expect("sole instruction is the finalization carrier");
        assert_eq!(carrier.commit_bundle.manifest, barrier.manifest);
        assert_eq!(
            carrier.commit_bundle.authority_catalog,
            barrier.authority_catalog
        );
        assert_eq!(
            carrier.commit_bundle.legs.len(),
            barrier.manifest.legs.len()
        );
        for (index, leg) in carrier.commit_bundle.legs.iter().enumerate() {
            assert_eq!(leg.delta, barrier.deltas[index]);
            assert_eq!(leg.prepare, barrier.prepare_certificates[index]);
            assert_eq!(leg.commit, commits[index]);
        }
    }

    #[test]
    fn finalization_builder_enforces_allowance_and_exact_signed_frame_bounds() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("hard carrier ceiling fits u64");
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &commits, 0)
                .is_err()
        );
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &commits, hard_max + 1,)
                .is_err()
        );

        let first = client
            .build_private_settlement_finalization_request_v1(&barrier, &commits, hard_max)
            .expect("hard ceiling admits fixture");
        // Admission measures the canonical signed frame, not the bare wire.
        let exact_signed_frame = SignedTransaction::canonical_frame_len_from_wire_len_v1(
            first
                .transaction
                .encode_wire_v1()
                .expect("fixture signed transaction encodes")
                .len(),
        )
        .and_then(|frame| u64::try_from(frame).ok())
        .expect("fixture signed frame length fits u64");
        client
            .build_private_settlement_finalization_request_v1(
                &barrier,
                &commits,
                exact_signed_frame,
            )
            .expect("an exact signed-frame bound is inclusive");
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &barrier,
                    &commits,
                    exact_signed_frame - 1,
                )
                .is_err()
        );
    }

    #[test]
    fn finalization_builder_rejects_missing_duplicate_reordered_and_substituted_commits() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("hard carrier ceiling fits u64");
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &barrier,
                    &commits[..1],
                    hard_max,
                )
                .is_err()
        );

        let duplicate = vec![commits[0].clone(), commits[0].clone()];
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &duplicate, hard_max,)
                .is_err()
        );
        let mut reordered = commits.clone();
        reordered.reverse();
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &reordered, hard_max,)
                .is_err()
        );

        let other_client = client_with_base_url(base_url());
        let (_, other_commits) = finalization_fixture_v1(&other_client);
        let mut substituted = commits.clone();
        substituted[0] = other_commits[0].clone();
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &substituted, hard_max,)
                .is_err()
        );

        let mut unauthenticated = commits;
        corrupt_quorum_signature_v1(&mut unauthenticated[0].quorum_signature);
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &barrier,
                    &unauthenticated,
                    hard_max,
                )
                .is_err()
        );
    }

    #[test]
    fn finalization_builder_rejects_commit_digest_phase_and_route_mismatches() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("hard carrier ceiling fits u64");

        let mut wrong_digest = commits.clone();
        wrong_digest[0].body.prepared_bundle_digest =
            Hash::new(b"substituted-client-prepared-bundle");
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &barrier,
                    &wrong_digest,
                    hard_max,
                )
                .is_err()
        );

        let mut wrong_phase = commits.clone();
        wrong_phase[0].body.phase = PrivateSettlementPhaseV1::Prepare;
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &wrong_phase, hard_max,)
                .is_err()
        );

        let mut wrong_route = commits;
        wrong_route[0].body.route = barrier.manifest.legs[1].route;
        assert!(
            client
                .build_private_settlement_finalization_request_v1(&barrier, &wrong_route, hard_max,)
                .is_err()
        );
    }

    #[test]
    fn finalization_builder_and_submission_fail_closed_on_envelope_binding() {
        let client = client_with_base_url(base_url());
        let (barrier, commits) = finalization_fixture_v1(&client);
        let hard_max = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)
            .expect("hard carrier ceiling fits u64");

        let other_client = client_with_base_url(base_url());
        let (other_barrier, other_commits) = finalization_fixture_v1(&other_client);
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &other_barrier,
                    &other_commits,
                    hard_max,
                )
                .is_err()
        );

        let mut wrong_network_client = client.clone();
        wrong_network_client.network_id =
            iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
                iroha_data_model::block::BlockHeader,
            >::from_untyped_unchecked(
                Hash::new(b"substituted-client-finalization-network"),
            ));
        assert!(
            wrong_network_client
                .build_private_settlement_finalization_request_v1(&barrier, &commits, hard_max,)
                .is_err()
        );

        let mut substituted_fee_barrier = barrier.clone();
        substituted_fee_barrier.manifest.public_fee_intent =
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1));
        assert!(
            client
                .build_private_settlement_finalization_request_v1(
                    &substituted_fee_barrier,
                    &commits,
                    hard_max,
                )
                .is_err()
        );

        let valid = client
            .build_private_settlement_finalization_request_v1(&barrier, &commits, hard_max)
            .expect("valid finalization request");
        let Executable::Instructions(instructions) = valid.transaction.instructions() else {
            panic!("valid builder result is not an instruction transaction");
        };
        let carrier = instructions[0]
            .as_any()
            .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
            .expect("valid builder result contains a finalization carrier")
            .clone();
        let multiple = {
            let account = client
                .account_client()
                .expect("bind private-settlement fixture account");
            account
                .prepare_transaction(crate::client::AccountTransactionDraft::new(
                    [
                        InstructionBox::from(carrier.clone()),
                        InstructionBox::from(carrier.clone()),
                    ],
                    barrier.manifest.public_fee_intent.clone(),
                    Metadata::default(),
                ))
                .and_then(|payload| account.sign_transaction(payload))
        }
        .expect("fixture multi-carrier transaction signs");
        assert!(exact_private_settlement_carrier_v1(&multiple).is_err());
        assert!(
            client
                .submit_private_settlement_bundle_v1(&PrivateSettlementBundleSubmitRequestV1 {
                    transaction: multiple
                })
                .is_err()
        );

        let wrong_fee = {
            let account = client
                .account_client()
                .expect("bind private-settlement fixture account");
            account
                .prepare_transaction(crate::client::AccountTransactionDraft::new(
                    [InstructionBox::from(carrier)],
                    FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1)),
                    Metadata::default(),
                ))
                .and_then(|payload| account.sign_transaction(payload))
        }
        .expect("fixture fee-substituted transaction signs");
        assert!(
            client
                .submit_private_settlement_bundle_v1(&PrivateSettlementBundleSubmitRequestV1 {
                    transaction: wrong_fee
                })
                .is_err()
        );
    }

    #[test]
    fn availability_fanout_selects_the_canonical_three_of_four() {
        let (authority, keys, _) = phase_fixture_v1();
        let all_four = availability_shares_v1(&authority, &keys);
        let selected = canonical_availability_share_quorum_v1(&all_four)
            .expect("four-endpoint availability fanout has a quorum");
        assert_eq!(selected.len(), 3);
        assert_eq!(selected[0].signer, authority.validators[0]);
        assert_eq!(selected[1].signer, authority.validators[1]);
        assert_eq!(selected[2].signer, authority.validators[2]);
        let certificate = aggregate_availability_shares_v1(all_four[0].body, &authority, selected)
            .expect("canonical availability quorum");
        assert_eq!(certificate.signers_bitmap, 0b0111);
        assert!(canonical_availability_share_quorum_v1(&all_four[..2]).is_err());
    }

    fn availability_response_fixture_v1(
        share: PrivateSettlementAvailabilityShareV1,
    ) -> PrivateSettlementAvailabilityShareResponseV1 {
        PrivateSettlementAvailabilityShareResponseV1 {
            bundle_id: share.body.bundle_id,
            payload_digest: share.body.payload_digest,
            leg_ordinal: share.body.leg_ordinal,
            disposition: iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1::Stored,
            share,
        }
    }

    pub(super) fn availability_endpoints_fixture_v1() -> Vec<Url> {
        (0..4)
            .map(|index| {
                Url::parse(&format!("http://availability-{index}.mock/")).expect("fixture endpoint")
            })
            .collect()
    }

    #[test]
    fn availability_public_certifier_retains_all_four_http_rejections_without_private_text() {
        const CANARY: &str = "availability-response-auth-capsule-canary";
        let client = client_with_base_url(base_url());
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let endpoints = availability_endpoints_fixture_v1();
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let response = Response::builder()
            .status(413)
            .header("Content-Type", APPLICATION_JSON)
            .header("x-iroha-reject-code", "request_payload_too_large")
            .body(
                format!(r#"{{"code":"request_payload_too_large","message":"{CANARY}"}}"#)
                    .into_bytes(),
            )
            .expect("fixture HTTP rejection");
        let error = with_mock_http(respond_with(&snapshots, response), |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .certify_private_settlement_leg_availability_v1(&endpoints, &material)
        })
        .expect_err("all four HTTP rejections prevent quorum");
        let requests = snapshots.lock().expect("snapshot lock");
        assert_eq!(requests.len(), 4);
        assert_eq!(
            requests
                .iter()
                .map(|request| request.url.host_str())
                .collect::<BTreeSet<_>>(),
            endpoints.iter().map(Url::host_str).collect::<BTreeSet<_>>()
        );
        let expected_body = norito::json::to_vec(&PrivateSettlementAvailabilityShareRequestV1 {
            material: material.clone(),
        })
        .unwrap();
        let mut nonces = BTreeSet::new();
        for request in requests.iter() {
            assert_eq!(request.body, expected_body);
            assert_canonical_account_signed_request(&client, request);
            let nonce = request
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(HEADER_NONCE))
                .unwrap();
            assert!(
                nonces.insert(nonce.1.clone()),
                "each endpoint request retains its own nonce"
            );
            assert_eq!(
                request.url.path(),
                "/v1/nexus/private-settlements/legs/availability-shares"
            );
            let decoded: PrivateSettlementAvailabilityShareRequestV1 =
                norito::json::from_slice(&request.body).expect("real provisional request JSON");
            assert_eq!(decoded.material, material);
        }
        let text = format!("{error:#}");
        assert!(text.contains("valid_shares=0"));
        for index in 0..4 {
            assert!(text.contains(&format!("roster[{index}]=http_status=413")));
        }
        assert!(text.contains("request_payload_too_large"));
        for text in [text, format!("{error:?}")] {
            assert!(!text.contains(CANARY));
            assert!(!text.contains("availability-request-proof-canary"));
            assert!(!text.contains(".mock"));
        }
    }

    #[test]
    fn availability_encoding_rejects_invalid_material_and_sponsor_before_any_request() {
        let client = client_with_base_url(base_url());
        let foreign_sponsor = iroha_test_samples::gen_account_in("foreign-availability-sponsor").0;
        for invalid_material in [false, true] {
            // Either this client's own invalid original, or a valid original that another
            // account sponsors. A client context cannot hold an account its key does not own.
            let sponsor = if invalid_material {
                &client.account
            } else {
                &foreign_sponsor
            };
            let (mut material, _) = availability_material_fixture_v1(&client.network_id, sponsor);
            if invalid_material {
                material.availability_body.payload_bytes = 0;
            }
            let selected_client = client.clone();
            let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
            let error = with_mock_http(
                respond_with(
                    &snapshots,
                    Response::builder()
                        .status(StatusCode::OK)
                        .body(Vec::new())
                        .unwrap(),
                ),
                |transport| {
                    selected_client
                        .with_test_http_transport(transport)
                        .certify_private_settlement_leg_availability_v1(
                            &availability_endpoints_fixture_v1(),
                            &material,
                        )
                },
            )
            .expect_err("invalid original cannot dispatch any request");
            assert!(snapshots.lock().unwrap().is_empty());
            let cause = error.downcast_ref::<PrivateSettlementAvailabilityFailureV1>();
            if invalid_material {
                assert!(matches!(
                    cause,
                    Some(PrivateSettlementAvailabilityFailureV1::InvalidMaterial)
                ));
            } else {
                assert!(matches!(
                    cause,
                    Some(PrivateSettlementAvailabilityFailureV1::SponsorRequired)
                ));
            }
        }
    }

    #[test]
    fn availability_public_certifier_tolerates_one_http_failure_and_verifies_three_real_shares() {
        let client = client_with_base_url(base_url());
        let (material, shares) =
            availability_material_fixture_v1(&client.network_id, &client.account);
        let endpoints = availability_endpoints_fixture_v1();
        let expected = aggregate_availability_shares_v1(
            material.availability_body,
            &material.committee_authority,
            &[shares[0].clone(), shares[2].clone(), shares[3].clone()],
        )
        .expect("expected exact-three certificate");
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&snapshots);
        let response_endpoints = endpoints.clone();
        let overlap = CommitteeOverlap::default();
        let certificate = with_mock_http(
            move |request| {
                overlap.enter("availability")?;
                let index = response_endpoints
                    .iter()
                    .position(|endpoint| endpoint.host_str() == request.url.host_str())
                    .expect("requested fixture endpoint");
                captured.lock().expect("snapshot lock").push(request);
                let (status, body) = if index == 1 {
                    (
                        503,
                        br#"{"code":"service_unavailable","message":"unavailable"}"#.to_vec(),
                    )
                } else {
                    (
                        200,
                        norito::json::to_vec(&availability_response_fixture_v1(
                            shares[index].clone(),
                        ))
                        .expect("fixture signed response"),
                    )
                };
                Ok(Response::builder()
                    .status(status)
                    .header("Content-Type", APPLICATION_JSON)
                    .body(body)
                    .expect("fixture response"))
            },
            |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .certify_private_settlement_leg_availability_v1(&endpoints, &material)
            },
        )
        .expect("one endpoint failure is tolerated through the real public request method");
        assert_eq!(certificate, expected);
        assert_eq!(certificate.signers_bitmap, 0b1101);
        assert_eq!(snapshots.lock().expect("snapshot lock").len(), 4);
    }

    #[test]
    fn availability_public_certifier_refuses_a_share_for_another_bundle() {
        let client = client_with_base_url(base_url());
        let (material, mut shares) =
            availability_material_fixture_v1(&client.network_id, &client.account);
        let (authority, keys) = finalization_authority_v1(material.statement.route, 0);
        assert_eq!(authority, material.committee_authority);
        let expected =
            aggregate_availability_shares_v1(material.availability_body, &authority, &shares[1..])
                .expect("the other three members' certificate");
        // The first member's genuine share for another bundle, claimed for this one.
        let claimed = availability_response_fixture_v1(shares[0].clone());
        shares[0].body.bundle_id = Hash::new(b"another bundle");
        shares[0].signature = PrivateSettlementMemberSignatureV1::sign(
            &keys[0],
            &shares[0].body.signature_preimage().expect("preimage"),
        )
        .expect("availability signature");
        validate_availability_share_v1(&shares[0], &shares[0].body, &authority)
            .expect("genuine elsewhere");
        let endpoints = availability_endpoints_fixture_v1();
        let hosts = endpoints.clone();
        let certificate = with_mock_http(
            move |request| {
                let index = hosts
                    .iter()
                    .position(|endpoint| endpoint.host_str() == request.url.host_str())
                    .expect("requested fixture endpoint");
                let response = PrivateSettlementAvailabilityShareResponseV1 {
                    share: shares[index].clone(),
                    ..claimed.clone()
                };
                Ok(Response::builder()
                    .status(200)
                    .header("Content-Type", APPLICATION_JSON)
                    .body(norito::json::to_vec(&response)?)?)
            },
            |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .certify_private_settlement_leg_availability_v1(&endpoints, &material)
            },
        )
        .expect("one share for another bundle does not block the quorum");
        assert_eq!(certificate, expected);
        assert_eq!(certificate.signers_bitmap, 0b1110);
    }

    #[test]
    fn availability_collection_preserves_every_three_of_four_quorum_and_roster_failure() {
        let (authority, keys, _) = phase_fixture_v1();
        let all_four = availability_shares_v1(&authority, &keys);
        for available in 0_u8..16 {
            let mut requested = Vec::new();
            let result = collect_private_settlement_availability_shares_v1(&authority, |index| {
                requested.push(index);
                if available & (1 << index) == 0 {
                    Err(eyre!(PrivateSettlementAvailabilityFailureV1::Http {
                        status: 503,
                        public_code: Some("private_settlement_service_unavailable"),
                    }))
                } else {
                    Ok(availability_response_fixture_v1(all_four[index].clone()))
                }
            });
            assert_eq!(requested, vec![0, 1, 2, 3]);
            let count = available.count_ones() as usize;
            if count >= 3 {
                let shares = result.expect("one unavailable endpoint is tolerated");
                let selected =
                    canonical_availability_share_quorum_v1(&shares).expect("exact quorum");
                assert_eq!(selected.len(), 3);
                let certificate =
                    aggregate_availability_shares_v1(all_four[0].body, &authority, selected)
                        .expect("valid exact-three certificate");
                let expected = (0..4)
                    .filter(|index| available & (1 << index) != 0)
                    .take(3)
                    .fold(0_u8, |mask, index| mask | (1 << index));
                assert_eq!(certificate.signers_bitmap, expected);
                assert_eq!(certificate.signers_bitmap.count_ones(), 3);
            } else {
                let error = result.expect_err("fewer than three must fail");
                let details = error
                    .downcast_ref::<PrivateSettlementAvailabilityQuorumFailureV1>()
                    .expect("typed bounded quorum detail");
                assert_eq!(details.valid_shares, count);
                let expected = (0..4)
                    .filter(|index| available & (1 << index) == 0)
                    .collect::<Vec<_>>();
                assert_eq!(
                    details
                        .failures
                        .iter()
                        .map(|(index, _)| *index)
                        .collect::<Vec<_>>(),
                    expected
                );
                let text = format!("{error:#}");
                assert!(text.contains(&format!("valid_shares={count}, required_quorum=3")));
                for index in expected {
                    assert!(text.contains(&format!("roster[{index}]=http_status=503")));
                }
            }
        }
    }

    #[test]
    fn availability_collection_excludes_substituted_roster_identities_and_names_them() {
        let (authority, keys, _) = phase_fixture_v1();
        let shares = availability_shares_v1(&authority, &keys);
        // Each endpoint answers with the genuine share of the named member, or fails.
        for (answers, expected_bitmap) in [
            ([Some(0), Some(1), Some(2), Some(0)], Some(0b0111_u8)),
            // roster[1]'s share arrives twice and still counts once.
            ([Some(1), Some(1), Some(2), Some(3)], Some(0b1110)),
            ([Some(1), Some(1), Some(2), None], None),
            ([Some(1), Some(0), Some(2), Some(3)], None),
        ] {
            let result = collect_private_settlement_availability_shares_v1(&authority, |index| {
                answers[index].map_or_else(
                    || {
                        Err(eyre!(PrivateSettlementAvailabilityFailureV1::Http {
                            status: 503,
                            public_code: None,
                        }))
                    },
                    |signer: usize| Ok(availability_response_fixture_v1(shares[signer].clone())),
                )
            });
            let substituted = (0..4)
                .filter(|index| answers[*index].is_some_and(|signer| signer != *index))
                .collect::<Vec<_>>();
            if let Some(bitmap) = expected_bitmap {
                let collected =
                    result.expect("one substituted endpoint cannot veto three aligned shares");
                assert_eq!(collected.len(), 3);
                let certificate = aggregate_availability_shares_v1(
                    shares[0].body,
                    &authority,
                    canonical_availability_share_quorum_v1(&collected).expect("exact quorum"),
                )
                .expect("valid exact-three certificate");
                assert_eq!(certificate.signers_bitmap, bitmap);
            } else {
                let error = result.expect_err("fewer than three aligned shares fail closed");
                let details = error
                    .downcast_ref::<PrivateSettlementAvailabilityQuorumFailureV1>()
                    .expect("typed bounded quorum detail");
                assert_eq!(details.valid_shares, 2);
                for index in &substituted {
                    assert!(
                        details
                            .failures
                            .iter()
                            .any(|(failed, cause)| failed == index
                                && matches!(
                                    cause,
                                    PrivateSettlementAvailabilityFailureV1::SubstitutedIdentity
                                ))
                    );
                }
                let text = format!("{error:#}");
                for index in substituted {
                    assert!(
                        text.contains(&format!("roster[{index}]=substituted_endpoint_identity")),
                        "{text}"
                    );
                }
            }
        }
    }

    #[test]
    fn availability_public_certifier_excludes_a_substituted_endpoint_and_certifies_three_shares() {
        let client = client_with_base_url(base_url());
        let (material, shares) =
            availability_material_fixture_v1(&client.network_id, &client.account);
        let endpoints = availability_endpoints_fixture_v1();
        let expected = aggregate_availability_shares_v1(
            material.availability_body,
            &material.committee_authority,
            &[shares[0].clone(), shares[2].clone(), shares[3].clone()],
        )
        .expect("expected exact-three certificate");
        let response_endpoints = endpoints.clone();
        let certificate = with_mock_http(
            move |request| {
                let index = response_endpoints
                    .iter()
                    .position(|endpoint| endpoint.host_str() == request.url.host_str())
                    .expect("requested fixture endpoint");
                // roster[1]'s endpoint relays roster[0]'s genuine share for the same body.
                let signer = if index == 1 { 0 } else { index };
                Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", APPLICATION_JSON)
                    .body(norito::json::to_vec(&availability_response_fixture_v1(
                        shares[signer].clone(),
                    ))?)?)
            },
            |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .certify_private_settlement_leg_availability_v1(&endpoints, &material)
            },
        )
        .expect("a substituted endpoint is excluded, not a veto");
        assert_eq!(certificate, expected);
        assert_eq!(certificate.signers_bitmap, 0b1101);
    }

    #[test]
    fn admission_refusals_survive_prepare_commit_and_recovery_quorum_collection() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, 0);
        let endpoints = committee_endpoint_fixture_v1();
        let requests: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let response = Response::builder()
            .status(StatusCode::TOO_MANY_REQUESTS)
            .header("Content-Type", APPLICATION_JSON)
            .body(
                norito::json::to_vec(&ErrorEnvelope::new(
                    "private_settlement_account_busy",
                    "busy",
                ))
                .unwrap(),
            )
            .unwrap();
        with_mock_http(respond_with(&requests, response), |transport| {
            let client = client.clone().with_test_http_transport(transport);
            for error in [
                client
                    .certify_private_settlement_prepare_v1(
                        &endpoints,
                        &barrier.manifest,
                        leg.payload_digest,
                        &authority,
                    )
                    .unwrap_err(),
                client
                    .certify_private_settlement_commit_v1(
                        &endpoints,
                        leg.payload_digest,
                        &barrier,
                        &authority,
                    )
                    .unwrap_err(),
                client
                    .recover_private_settlement_prepare_certificate_v1(
                        &endpoints,
                        &barrier.manifest,
                        leg.payload_digest,
                        &authority,
                    )
                    .unwrap_err(),
                client
                    .recover_private_settlement_commit_certificate_v1(
                        &endpoints,
                        leg.payload_digest,
                        &barrier,
                        &authority,
                    )
                    .unwrap_err(),
            ] {
                assert_eq!(
                    error.downcast_ref(),
                    Some(&PrivateSettlementAdmissionError::AccountBusy { retry_after: None })
                );
            }
        });
        // Four calls of four requests each, and the fresh Commit collector's best-effort
        // custody read of four more before its votes.
        assert_eq!(requests.lock().unwrap().len(), 20);
    }

    #[test]
    fn each_phase_fans_out_exact_bytes_with_distinct_member_signatures() {
        let client = client_with_base_url(base_url());
        let (barrier, _) = finalization_fixture_v1(&client);
        let leg = &barrier.manifest.legs[0];
        let (authority, _) = finalization_authority_v1(leg.route, 0);
        let endpoints = committee_endpoint_fixture_v1();
        let payload_digest = leg.payload_digest;
        let prepare = norito::json::to_vec(&PrivateSettlementPrepareVoteRequestV1 {
            manifest: barrier.manifest.clone(),
            payload_digest,
        })
        .unwrap();
        let commit = norito::json::to_vec(&PrivateSettlementCommitVoteRequestV1 {
            payload_digest,
            barrier: barrier.clone(),
        })
        .unwrap();
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let response = Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header("Content-Type", APPLICATION_JSON)
            .body(
                norito::json::to_vec(&ErrorEnvelope::new(
                    "private_settlement_phase_rejected",
                    "rejected",
                ))
                .unwrap(),
            )
            .unwrap();
        with_mock_http(respond_with(&snapshots, response), |transport| {
            let client = client.clone().with_test_http_transport(transport);
            let result = client.certify_private_settlement_prepare_v1(
                &endpoints,
                &barrier.manifest,
                payload_digest,
                &authority,
            );
            assert!(
                result
                    .unwrap_err()
                    .is::<PrivateSettlementPhaseQuorumError>()
            );
            let result = client.certify_private_settlement_commit_v1(
                &endpoints,
                payload_digest,
                &barrier,
                &authority,
            );
            assert!(
                result
                    .unwrap_err()
                    .is::<PrivateSettlementPhaseQuorumError>()
            );
        });
        let snapshots = snapshots.lock().unwrap();
        let mut nonces = BTreeSet::new();
        for (path, encoded) in [("prepare-votes", prepare), ("commit-votes", commit)] {
            let mut members = BTreeSet::new();
            for req in snapshots.iter().filter(|r| r.url.path().ends_with(path)) {
                assert_eq!(req.body, encoded);
                assert_canonical_account_signed_request(&client, req);
                let nonce = req
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(HEADER_NONCE))
                    .unwrap();
                assert!(nonces.insert(nonce.1.clone()));
                assert!(members.insert(req.url.port()));
            }
            assert_eq!(
                members,
                endpoints.iter().map(Url::port).collect::<BTreeSet<_>>()
            );
            assert_eq!(members.len(), 4);
        }
    }

    #[test]
    fn admission_refusals_surface_only_when_availability_quorum_fails() {
        use PrivateSettlementAdmissionError::{
            AccountBusy, SponsorQuotaExceeded, UploadNotAdmissible,
        };
        let (authority, keys, _) = phase_fixture_v1();
        let shares = availability_shares_v1(&authority, &keys);
        let busy = AccountBusy { retry_after: None };
        let available = collect_private_settlement_availability_shares_v1(&authority, |index| {
            if index == 2 {
                Err(UploadNotAdmissible.into())
            } else {
                Ok(availability_response_fixture_v1(shares[index].clone()))
            }
        })
        .unwrap();
        assert_eq!(available.len(), 3);
        for expected in [busy, SponsorQuotaExceeded, UploadNotAdmissible] {
            let error =
                collect_private_settlement_availability_shares_v1(
                    &authority,
                    |index| match index {
                        0 => Err(eyre!("validator unavailable")),
                        1 => Err(busy.into()),
                        2 => Err(expected.into()),
                        _ => Ok(availability_response_fixture_v1(shares[index].clone())),
                    },
                )
                .unwrap_err();
            assert_eq!(error.downcast_ref(), Some(&expected));
            // The refusal decides the caller's retry. The other causes stay readable.
            assert_eq!(error.to_string(), expected.to_string());
            let details = error
                .downcast_ref::<PrivateSettlementAvailabilityQuorumFailureV1>()
                .expect("the refusal keeps the quorum detail");
            assert_eq!(details.valid_shares, 1);
            let text = format!("{error:#}");
            for cause in [
                "roster[0]=request_failed".to_owned(),
                "roster[1]=admission_refused=private_settlement_account_busy".to_owned(),
                format!("roster[2]=admission_refused={expected}"),
            ] {
                assert!(text.contains(&cause), "{text}");
            }
        }
    }

    #[test]
    fn committee_failures_name_each_member_without_any_response_text() {
        const CANARY: &str = "private-settlement-member-response-canary";
        let status = |status: u16, code: &str| {
            let response = Response::builder()
                .status(status)
                .header("Content-Type", APPLICATION_JSON)
                .body(format!(r#"{{"code":"{code}","message":"{CANARY}"}}"#).into_bytes())
                .unwrap();
            Client::decode_private_settlement_response_v1::<norito::json::Value>(
                &response,
                "private-settlement member test",
            )
            .unwrap_err()
        };
        let lagging = status(404, "private_settlement_unavailable");
        assert_eq!(
            lagging.to_string(),
            "private-settlement member test: unexpected HTTP status 404 Not Found; expected 200 OK"
        );
        // The route-loss harness accepts a status report only as one plain error.
        assert_eq!(lagging.chain().count(), 1);
        let timeout =
            || eyre!(std::io::Error::new(std::io::ErrorKind::TimedOut, CANARY)).wrap_err(CANARY);
        let busy = PrivateSettlementAdmissionError::AccountBusy { retry_after: None };
        for (refused, outer) in [
            (false, "missing quorum"),
            (true, "private_settlement_account_busy"),
        ] {
            let responses: [Result<()>; 4] = [
                Err(status(404, "private_settlement_unavailable")),
                Ok(()),
                Err(timeout()),
                Err(if refused { busy.into() } else { eyre!(CANARY) }),
            ];
            let error = PrivateSettlementCommitteeFailuresV1::of_responses(&responses)
                .explain(eyre!("missing quorum"), committee_admission(&responses));
            assert_eq!(error.to_string(), outer);
            assert_eq!(error.downcast_ref(), refused.then_some(&busy));
            let text = format!("{error:#}");
            assert!(
                text.contains(
                    "roster[0]=http_status=404, public_code=Some(\"private_settlement_unavailable\")"
                ),
                "{text}"
            );
            assert!(!text.contains("roster[1]"));
            assert!(text.contains("roster[2]=transport_timeout"));
            let last = if refused {
                "roster[3]=admission_refused=private_settlement_account_busy"
            } else {
                "roster[3]=request_failed"
            };
            assert!(text.contains(last), "{text}");
            assert!(!text.contains(CANARY) && !format!("{error:?}").contains(CANARY));
        }
        // Members that answered but disagree leave the missing quorum unchanged.
        let answered: [Result<()>; 4] = std::array::from_fn(|_| Ok(()));
        let error = PrivateSettlementCommitteeFailuresV1::of_responses(&answered)
            .explain(eyre!("missing quorum"), None);
        assert_eq!(format!("{error:#}"), "missing quorum");
        // A later answer replaces a member's first failure. A later acknowledgement removes it.
        let failures = [
            (0, timeout()),
            (2, timeout()),
            (0, eyre!(CANARY)),
            (3, eyre!(CANARY)),
        ];
        assert_eq!(
            PrivateSettlementCommitteeFailuresV1::latest(&failures, &[2]).to_string(),
            "private-settlement committee requests failed; roster[0]=request_failed; \
             roster[3]=request_failed"
        );
    }

    #[test]
    fn availability_collection_rejects_invalid_roster_before_requesting() {
        let (mut authority, _, _) = phase_fixture_v1();
        authority.validators.pop();
        let error = collect_private_settlement_availability_shares_v1(&authority, |_| {
            panic!("invalid roster must not initiate a request")
        })
        .expect_err("four validator roster required");
        assert!(error.to_string().contains("four-validator roster"));
    }

    #[test]
    fn availability_http_diagnostics_keep_status_and_only_recognized_public_codes() {
        const CANARY: &str = "private-proof-capsule-auth-response-canary";
        for (status, header, body, expected) in [
            (413, None, CANARY.to_owned(), None),
            (
                400,
                None,
                format!(r#"{{"code":"private_settlement_phase_rejected","message":"{CANARY}"}}"#),
                Some("private_settlement_phase_rejected"),
            ),
            (
                400,
                None,
                format!(r#"{{"code":"request_json_invalid","message":"{CANARY}"}}"#),
                Some("request_json_invalid"),
            ),
            (
                429,
                Some("request_rate_limited"),
                CANARY.to_owned(),
                Some("request_rate_limited"),
            ),
            (
                503,
                None,
                r#"{"code":"service_unavailable","message":"public rejection"}"#.to_owned(),
                Some("service_unavailable"),
            ),
            (
                413,
                Some("request_payload_too_large"),
                CANARY.to_owned(),
                Some("request_payload_too_large"),
            ),
            (
                503,
                None,
                format!(
                    r#"{{"code":"private_settlement_service_unavailable","details":"{CANARY}"}}"#
                ),
                Some("private_settlement_service_unavailable"),
            ),
            (403, Some(CANARY), format!(r#"{{"code":"{CANARY}"}}"#), None),
            (500, None, "x".repeat(4097), None),
            (
                500,
                None,
                format!(r#"{{"code":"private_settlement_unavailable","code":"{CANARY}"}}"#),
                None,
            ),
        ] {
            let mut builder = Response::builder()
                .status(status)
                .header("Content-Type", APPLICATION_JSON);
            if let Some(header) = header {
                builder = builder.header("x-iroha-reject-code", header);
            }
            let response = builder.body(body.into_bytes()).expect("failure response");
            let error = decode_private_settlement_availability_response_v1(&response)
                .expect_err("HTTP rejection");
            let Some(PrivateSettlementAvailabilityFailureV1::Http {
                status: actual,
                public_code,
            }) = error.downcast_ref::<PrivateSettlementAvailabilityFailureV1>()
            else {
                panic!("typed HTTP failure");
            };
            assert_eq!(*actual, status);
            assert_eq!(*public_code, expected);
            for text in [format!("{error:#}"), format!("{error:?}")] {
                assert!(text.contains(&status.to_string()));
                assert!(!text.contains(CANARY));
            }
            assert!(error.to_string().len() < 256);
        }
    }

    #[test]
    fn availability_public_codes_reject_duplicate_oversized_and_non_json_sources() {
        let response = |headers: &[&str], content_type: &str, body: Vec<u8>| {
            let mut builder = Response::builder()
                .status(413)
                .header("Content-Type", content_type);
            for header in headers {
                builder = builder.header("x-iroha-reject-code", *header);
            }
            builder.body(body).expect("response")
        };
        let known = br#"{"code":"private_settlement_unavailable"}"#.to_vec();
        assert_eq!(
            private_settlement_availability_public_code_v1(&response(
                &["request_payload_too_large", "request_payload_too_large"],
                "text/plain",
                vec![]
            )),
            None
        );
        assert_eq!(
            private_settlement_availability_public_code_v1(&response(
                &[&"x".repeat(97)],
                APPLICATION_JSON,
                vec![]
            )),
            None
        );
        assert_eq!(
            private_settlement_availability_public_code_v1(&response(
                &[],
                "text/plain",
                known.clone()
            )),
            None
        );
        let mut oversized = known;
        oversized.resize(4097, b' ');
        assert_eq!(
            private_settlement_availability_public_code_v1(&response(
                &[],
                APPLICATION_JSON,
                oversized
            )),
            None
        );
    }

    #[test]
    fn availability_decoder_accepts_exact_json_and_sanitizes_malformed_success() {
        const CANARY: &str = "private-invalid-json-content-type-canary";
        let (authority, keys, _) = phase_fixture_v1();
        let share = availability_shares_v1(&authority, &keys).remove(0);
        let dto = availability_response_fixture_v1(share);
        let response = Response::builder()
            .status(200)
            .header("Content-Type", APPLICATION_JSON)
            .body(norito::json::to_vec(&dto).expect("encode share"))
            .expect("response");
        let decoded = decode_private_settlement_availability_response_v1(&response)
            .expect("exact share JSON");
        assert_eq!(decoded.share.signer, dto.share.signer);
        for (content_type, expected) in [
            (APPLICATION_JSON, "invalid_response_json"),
            (CANARY, "invalid_response_content_type"),
        ] {
            let response = Response::builder()
                .status(200)
                .header("Content-Type", content_type)
                .body(CANARY.as_bytes().to_vec())
                .expect("response");
            let error = decode_private_settlement_availability_response_v1(&response)
                .expect_err("malformed response");
            assert_eq!(error.to_string(), expected);
            assert!(!format!("{error:#}").contains(CANARY));
        }
    }

    #[test]
    fn availability_transport_and_unknown_error_chains_never_enter_quorum_diagnostics() {
        const CANARY: &str = "secret-url-proof-capsule-authorization-canary";
        let timeout = eyre::Report::new(std::io::Error::new(std::io::ErrorKind::TimedOut, CANARY))
            .wrap_err(CANARY);
        assert!(matches!(
            PrivateSettlementAvailabilityFailureV1::transport(&timeout),
            PrivateSettlementAvailabilityFailureV1::TransportTimeout
        ));
        for kind in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::ConnectionRefused,
            std::io::ErrorKind::UnexpectedEof,
            std::io::ErrorKind::BrokenPipe,
        ] {
            let lost = eyre::Report::new(std::io::Error::new(kind, CANARY)).wrap_err(CANARY);
            let diagnostic = PrivateSettlementAvailabilityFailureV1::transport(&lost);
            assert_eq!(diagnostic.to_string(), "transport_connection");
            assert!(!format!("{diagnostic:?}").contains(CANARY));
        }
        for kind in [
            std::io::ErrorKind::InvalidData,
            std::io::ErrorKind::AddrNotAvailable,
        ] {
            let inner = std::io::Error::new(kind, CANARY);
            let local = eyre::Report::new(std::io::Error::other(inner)).wrap_err(CANARY);
            assert_eq!(
                PrivateSettlementAvailabilityFailureV1::transport(&local).to_string(),
                format!("transport_io={kind:?}")
            );
        }
        let bounded = eyre::Report::new(crate::Error::ResponseTooLarge {
            maximum: 1,
            actual: Some(2),
        })
        .wrap_err(CANARY);
        assert_eq!(
            PrivateSettlementAvailabilityFailureV1::transport(&bounded).to_string(),
            "transport_response_limit"
        );
        let invalid = reqwest::Client::new()
            .get(format!("http://[/{CANARY}"))
            .build()
            .expect_err("invalid host");
        let build = eyre::Report::new(invalid).wrap_err(CANARY);
        assert_eq!(
            PrivateSettlementAvailabilityFailureV1::transport(&build).to_string(),
            "transport_builder"
        );
        let arbitrary = eyre!(CANARY);
        assert!(matches!(
            PrivateSettlementAvailabilityFailureV1::transport(&arbitrary),
            PrivateSettlementAvailabilityFailureV1::Transport
        ));
        let (authority, _, _) = phase_fixture_v1();
        let error =
            collect_private_settlement_availability_shares_v1(&authority, |index| match index {
                0 => Err(eyre!(PrivateSettlementAvailabilityFailureV1::Http {
                    status: 413,
                    public_code: None
                })
                .wrap_err(CANARY)),
                1 => Err(eyre!(
                    PrivateSettlementAvailabilityFailureV1::TransportTimeout
                )),
                2 => Err(eyre!(PrivateSettlementAvailabilityFailureV1::InvalidShare)),
                _ => Err(eyre!(CANARY).wrap_err(CANARY)),
            })
            .expect_err("all four fail");
        let text = format!("{error:#}");
        assert!(text.contains("valid_shares=0, required_quorum=3"));
        for (index, expected) in [
            "http_status=413",
            "transport_timeout",
            "invalid_availability_share",
            "request_failed",
        ]
        .iter()
        .enumerate()
        {
            assert!(text.contains(&format!("roster[{index}]={expected}")));
        }
        assert!(!text.contains(CANARY));
        assert!(!format!("{error:?}").contains(CANARY));
        assert!(text.len() < 1024);
    }

    #[test]
    fn pending_receipt_rejects_identifier_substitution() {
        let requested = Hash::new(b"requested-private-settlement-bundle");
        let substituted = Hash::new(b"substituted-private-settlement-bundle");
        let response = PrivateSettlementBundleReceiptResponseV1::Pending {
            bundle_id: substituted,
        };
        assert!(validate_bundle_receipt_response_v1(requested, &response).is_err());
    }

    #[test]
    fn nonterminal_status_rejects_a_finalized_height() {
        let bundle_id = Hash::new(b"private-settlement-status-bundle");
        let response = PrivateSettlementBundleStatusResponseV1 {
            manifest: None,
            lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
            finalized_height: Some(42),
        };
        assert!(validate_bundle_status_response_v1(bundle_id, &response).is_err());
    }

    #[test]
    fn response_decoders_require_the_exact_route_status_without_echoing_bodies() {
        const CANARY: &str = "private-settlement-response-body-canary";
        let payload = norito::json!({"canary": CANARY});
        let body = norito::json::to_vec(&payload).expect("encode response payload");
        let response = |status| {
            Response::builder()
                .status(status)
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .body(body.clone())
                .expect("response build")
        };

        let decoded: norito::json::Value = Client::decode_private_settlement_response_v1(
            &response(StatusCode::OK),
            "private-settlement exact-200 test",
        )
        .expect("ordinary routes accept 200");
        assert_eq!(decoded, payload);
        let decoded: norito::json::Value = Client::decode_private_settlement_accepted_response_v1(
            &response(StatusCode::ACCEPTED),
            "private-settlement exact-202 test",
        )
        .expect("bundle admission accepts 202");
        assert_eq!(decoded, payload);

        for status in [
            StatusCode::ACCEPTED,
            StatusCode::CREATED,
            StatusCode::NO_CONTENT,
        ] {
            let error = Client::decode_private_settlement_response_v1::<norito::json::Value>(
                &response(status),
                "private-settlement exact-200 test",
            )
            .expect_err("ordinary routes reject alternate 2xx responses");
            assert!(error.to_string().contains("expected 200 OK"));
            assert!(!error.to_string().contains(CANARY));
        }
        for status in [StatusCode::OK, StatusCode::CREATED, StatusCode::NO_CONTENT] {
            let error =
                Client::decode_private_settlement_accepted_response_v1::<norito::json::Value>(
                    &response(status),
                    "private-settlement exact-202 test",
                )
                .expect_err("bundle admission rejects alternate 2xx responses");
            assert!(error.to_string().contains("expected 202 Accepted"));
            assert!(!error.to_string().contains(CANARY));
        }

        let malformed = Response::builder()
            .status(StatusCode::OK)
            .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
            .body(format!(r#"{{"{CANARY}":1,"{CANARY}":2}}"#).into_bytes())
            .expect("malformed response build");
        let error = Client::decode_private_settlement_response_v1::<norito::json::Value>(
            &malformed,
            "private-settlement malformed response test",
        )
        .expect_err("malformed response is rejected without retaining parser details");
        assert_eq!(
            error.to_string(),
            "private-settlement malformed response test: invalid JSON response"
        );
        assert!(!error.to_string().contains(CANARY));

        let malicious_content_type = Response::builder()
            .status(StatusCode::OK)
            .header(http::header::CONTENT_TYPE, format!("text/{CANARY}"))
            .body(body)
            .expect("malicious content-type response build");
        let error = Client::decode_private_settlement_response_v1::<norito::json::Value>(
            &malicious_content_type,
            "private-settlement content-type response test",
        )
        .expect_err("untrusted content type is rejected without echoing it");
        assert!(!error.to_string().contains(CANARY));
    }

    #[test]
    fn public_bundle_status_strips_iroha_identity_headers_but_retains_gateway_auth() {
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let mut client = client_with_base_url(base_url());
        client
            .headers
            .insert("Authorization".to_owned(), "Basic gateway".to_owned());
        for header in [
            HEADER_ACCOUNT,
            HEADER_SIGNATURE,
            HEADER_TIMESTAMP_MS,
            HEADER_NONCE,
            HEADER_OPERATOR_PUBLIC_KEY,
            HEADER_OPERATOR_TIMESTAMP_MS,
            HEADER_OPERATOR_NONCE,
            HEADER_OPERATOR_SIGNATURE,
        ] {
            client
                .headers
                .insert(header.to_owned(), "must-not-leak".to_owned());
        }
        let bundle_id = Hash::new(b"public-private-settlement-status");
        let _ = with_mock_http(
            respond_with(
                &snapshots,
                Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Vec::new())
                    .expect("response build"),
            ),
            |mock_transport| {
                let client = client
                    .clone()
                    .with_test_http_transport(mock_transport.clone());
                client.private_settlement_bundle_status_v1(bundle_id)
            },
        )
        .expect_err("mocked missing bundle fails");
        let snapshots = snapshots.lock().expect("lock snapshots");
        assert_eq!(snapshots.len(), 1);
        let request = &snapshots[0];
        assert_eq!(request.method, HttpMethod::GET);
        assert!(request.url.query().is_none());
        assert!(request.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && value == "Basic gateway"
        }));
        for header in [
            HEADER_ACCOUNT,
            HEADER_SIGNATURE,
            HEADER_TIMESTAMP_MS,
            HEADER_NONCE,
            HEADER_OPERATOR_PUBLIC_KEY,
            HEADER_OPERATOR_TIMESTAMP_MS,
            HEADER_OPERATOR_NONCE,
            HEADER_OPERATOR_SIGNATURE,
        ] {
            assert!(
                !request
                    .headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(header)),
                "public query leaked {header}"
            );
        }
    }

    #[test]
    fn committee_fetch_uses_the_explicit_identity_key() {
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let client = client_with_base_url(base_url());
        let validator = checked_random_keypair();
        let payload_digest = Hash::new(b"committee-private-settlement-proof");
        let _ = with_mock_http(
            respond_with(
                &snapshots,
                Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Vec::new())
                    .expect("response build"),
            ),
            |mock_transport| {
                let client = client
                    .clone()
                    .with_test_http_transport(mock_transport.clone());
                client.private_settlement_committee_proof_v1(payload_digest, &validator)
            },
        )
        .expect_err("mocked unauthorized committee read fails");
        let snapshots = snapshots.lock().expect("lock snapshots");
        assert_eq!(snapshots.len(), 1);
        let request = &snapshots[0];
        assert_eq!(request.method, HttpMethod::GET);
        assert!(request.url.path().ends_with("/committee-proof"));
        assert!(request.body.is_empty());
        let expected_key = validator
            .public_key()
            .try_to_multihash_string()
            .expect("encode validator key");
        assert!(request.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case(HEADER_OPERATOR_PUBLIC_KEY) && value == &expected_key
        }));
    }

    #[test]
    fn retained_leg_fetches_post_the_exact_request_under_the_identity_key() {
        let client = client_with_base_url(base_url());
        let (material, _) = availability_material_fixture_v1(&client.network_id, &client.account);
        let (authority, keys, _) = phase_fixture_v1();
        let shares = availability_shares_v1(&authority, &keys);
        let availability =
            aggregate_availability_shares_v1(shares[0].body, &authority, &shares[..3])
                .expect("canonical availability certificate");
        let endpoint = Url::parse("http://committee-2.mock/").expect("committee endpoint");
        let validator = checked_random_keypair();
        let payload_digest = availability.body.payload_digest;
        let proof_request = PrivateSettlementRetainedProofRequestV1 {
            manifest: material.manifest.clone(),
            availability: availability.clone(),
        };
        let capsule_request = PrivateSettlementRetainedCapsuleRequestV1 {
            manifest: material.manifest.clone(),
            availability,
            audit_policy: material.audit_policy.clone(),
        };
        let unavailable = || {
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Vec::new())
                .expect("response build")
        };
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let _ = with_mock_http(respond_with(&snapshots, unavailable()), |mock_transport| {
            client
                .clone()
                .with_test_http_transport(mock_transport.clone())
                .private_settlement_retained_proof_from_v1(
                    &endpoint,
                    payload_digest,
                    &proof_request,
                    &validator,
                )
        })
        .expect_err("an unavailable retained leg fails");
        let auditor = checked_random_keypair();
        let _ = with_mock_http(respond_with(&snapshots, unavailable()), |mock_transport| {
            client
                .clone()
                .with_test_http_transport(mock_transport.clone())
                .private_settlement_retained_capsule_from_v1(
                    &endpoint,
                    payload_digest,
                    &capsule_request,
                    &BorrowedKeyPairIdentityRequestSignerV1::new(&auditor),
                )
        })
        .expect_err("an unavailable retained capsule fails");
        let snapshots = snapshots.lock().expect("lock snapshots");
        assert_eq!(snapshots.len(), 2);
        for (request, suffix, body, key) in [
            (
                &snapshots[0],
                "/retained-proof",
                norito::json::to_vec(&proof_request).expect("proof request JSON"),
                &validator,
            ),
            (
                &snapshots[1],
                "/retained-capsule",
                norito::json::to_vec(&capsule_request).expect("capsule request JSON"),
                &auditor,
            ),
        ] {
            assert_eq!(request.method, HttpMethod::POST);
            assert_eq!(request.url.host_str(), Some("committee-2.mock"));
            assert!(request.url.path().ends_with(suffix), "{}", request.url);
            assert_eq!(request.body, body);
            let expected_key = key
                .public_key()
                .try_to_multihash_string()
                .expect("encode identity key");
            assert!(request.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case(HEADER_OPERATOR_PUBLIC_KEY) && value == &expected_key
            }));
            assert!(
                !request
                    .headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(HEADER_ACCOUNT)),
                "identity-bound reads carry no account signature"
            );
        }
    }

    #[test]
    fn phase_certificate_recovery_uses_sponsor_auth_and_exact_path() {
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let client = client_with_base_url(base_url());
        let payload_digest = Hash::new(b"sponsor-phase-recovery-payload");
        let response = PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: Hash::new(b"sponsor-phase-recovery-bundle"),
            payload_digest,
            leg_ordinal: 0,
            lifecycle: PrivateSettlementLifecycleDtoV1::Audited,
            prepare_certificate: None,
            commit_certificate: None,
        };
        let response_body = norito::json::to_vec(&response).expect("encode recovery response");
        let decoded = with_mock_http(
            respond_with(
                &snapshots,
                Response::builder()
                    .status(StatusCode::OK)
                    .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                    .body(response_body)
                    .expect("response build"),
            ),
            |mock_transport| {
                let client = client
                    .clone()
                    .with_test_http_transport(mock_transport.clone());
                client.private_settlement_phase_certificates_v1(payload_digest)
            },
        )
        .expect("sponsor recovery response");
        assert_eq!(decoded, response);

        let snapshots = snapshots.lock().expect("lock snapshots");
        assert_eq!(snapshots.len(), 1);
        let request = &snapshots[0];
        assert_eq!(request.method, HttpMethod::GET);
        assert_eq!(
            request.url.path(),
            format!("/v1/nexus/private-settlements/legs/{payload_digest}/phase-certificates")
        );
        assert!(request.body.is_empty());
        assert!(
            request
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(HEADER_ACCOUNT))
        );
        assert!(
            request
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(HEADER_SIGNATURE))
        );
    }
}
