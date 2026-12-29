//! Signed governance reads that answer for the calling account
//! (`specs/governance_api.md`, "Account reads").
//!
//! Every list is one bounded page of committed state. Rules come from Core: a row says what the
//! next block accepts from the caller, never what a client could guess.

use std::{
    net::SocketAddr,
    ops::Bound::{Excluded, Unbounded},
};

use axum::{
    extract::{ConnectInfo, Extension, Path, State as AppHandle},
    http::HeaderMap,
};
use iroha_core::{
    governance::{
        account_reads::{
            CitizenshipBondBlockerV1, citizenship_bond_blockers, parliament_member_view,
        },
        parliament::{
            ParliamentAttemptStateV1, ParliamentDecisionModeV1, ParliamentMemberActionKindV1,
            ParliamentMemberActionV1, ParliamentMemberInvitationV1, ParliamentMemberSeatV1,
        },
    },
    smartcontracts::isi::{
        citizen_referendum::{
            CitizenReferendumRefusal, CitizenReferendumWindows, PlainBallotRefusal,
            creation_refusal, is_citizen, plain_ballot_advice,
        },
        escrow::account_reads::{
            AssetEscrowActionV1, AssetEscrowPageV1, escrow_actions, escrows_in_status,
            may_read_escrow, may_resolve_disputes, party_escrows,
        },
    },
    state::{
        GovernanceReferendumMode, GovernanceReferendumRecord, GovernanceReferendumStatus, State,
        StateQueryView, StateReadOnly as _, WorldReadOnly as _, plain_governance_tally,
    },
};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, EscrowId},
    governance::{
        citizen_referendum::{
            CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1, CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1,
        },
        conviction::PlainVotingResultV1,
        is_valid_governance_selector_v1,
        types::{
            AssignmentId, BallotAttemptId, BodyElectionAttemptId, BodyInstanceId,
            BodyInstanceStatusV1, DeliberationPhaseV1, GovernanceAttemptId,
            GovernanceAttemptStatusV1, GovernanceStageV1, ParliamentBody, ProposalContentId,
            ProposalKind, RiskTierV1,
        },
    },
};
use mv::storage::StorageReadOnly as _;

use super::is_stored_typed_proposal_fingerprint;
use crate::{
    Error, JsonBody, NoritoStringQuery, SharedAppState,
    app_auth::VerifiedCanonicalRequest,
    check_access,
    json_macros::{JsonDeserialize, JsonSerialize},
};

/// Layout version of every response in this module.
const VERSION: u16 = 1;
/// Rows of a page when the caller names no limit.
const DEFAULT_LIMIT: usize = 25;
/// Most rows of one page, and most bond blockers of one answer.
const MAX_LIMIT: usize = 50;

/// Query of one page. Both values stay text, because a cursor can consist of digits only.
#[derive(Debug, Default, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct PageQueryV1 {
    /// `next_cursor` of the page before.
    #[norito(default)]
    pub cursor: Option<String>,
    /// Rows to return, from 1 to 50.
    #[norito(default)]
    pub limit: Option<String>,
}

/// Query of one docket page.
#[derive(Debug, Default, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct DocketQueryV1 {
    /// `DISPUTED` or `RESOLVED`.
    #[norito(default)]
    pub status: Option<String>,
    /// `next_cursor` of the page before.
    #[norito(default)]
    pub cursor: Option<String>,
    /// Rows to return, from 1 to 50.
    #[norito(default)]
    pub limit: Option<String>,
}

/// Query of a read that has no parameters, so every parameter is an unknown one.
#[derive(Debug, Default, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct NoQueryV1 {}

fn bad_request(code: &'static str, message: impl Into<String>) -> Error {
    Error::AppQueryValidation {
        code,
        message: message.into(),
    }
}

fn inconsistent(message: impl Into<String>) -> Error {
    Error::Query(ValidationFail::InternalError(message.into()))
}

fn page_limit(limit: Option<&str>) -> Result<usize, Error> {
    let Some(text) = limit else {
        return Ok(DEFAULT_LIMIT);
    };
    text.parse::<usize>()
        .ok()
        .filter(|limit| (1..=MAX_LIMIT).contains(limit) && limit.to_string() == text)
        .ok_or_else(|| {
            bad_request(
                "invalid_limit",
                format!("limit must be a number from 1 to {MAX_LIMIT}"),
            )
        })
}

/// The list that a cursor belongs to. The tag starts the cursor, so no list accepts another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorScope {
    Referenda,
    Attempts,
    Escrows,
    DisputedEscrows,
    ResolvedEscrows,
}

impl CursorScope {
    const fn tag(self) -> &'static [u8; 8] {
        match self {
            Self::Referenda => b"gvrefd01",
            Self::Attempts => b"gvatmp01",
            Self::Escrows => b"gvescr01",
            Self::DisputedEscrows => b"gvdisp01",
            Self::ResolvedEscrows => b"gvrslv01",
        }
    }

    fn encode(self, key: &[u8]) -> String {
        hex::encode([self.tag(), key].concat())
    }

    /// Read the key of the last row that the caller saw.
    fn decode<K>(
        self,
        cursor: Option<&str>,
        key: impl FnOnce(&[u8]) -> Option<K>,
    ) -> Result<Option<K>, Error> {
        /// Tag and longest referendum ID, in hexadecimal.
        const MAX_TEXT: usize = 2 * (8 + 128);
        let Some(text) = cursor else {
            return Ok(None);
        };
        let canonical = text.len() <= MAX_TEXT
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        canonical
            .then(|| hex::decode(text).ok())
            .flatten()
            .as_deref()
            .and_then(|frame| frame.strip_prefix(self.tag()))
            .and_then(key)
            .map(Some)
            .ok_or_else(|| {
                bad_request(
                    "invalid_cursor",
                    "cursor must be the next_cursor of the same list",
                )
            })
    }
}

fn referendum_key(bytes: &[u8]) -> Option<String> {
    let id = core::str::from_utf8(bytes).ok()?;
    is_valid_governance_selector_v1(id).then(|| id.to_owned())
}

fn escrow_key(bytes: &[u8]) -> Option<EscrowId> {
    let bytes = <[u8; Hash::LENGTH]>::try_from(bytes).ok()?;
    Hash::from_marked_bytes(bytes).map(EscrowId::new)
}

/// Committed height and time behind one answer.
#[derive(Debug, JsonSerialize)]
pub struct LedgerClockV1 {
    /// Latest committed height.
    pub current_height: String,
    /// Creation time of the latest committed block.
    pub current_block_timestamp_ms: String,
    /// Target time between blocks, from the chain's parameters.
    pub target_block_time_ms: String,
}

/// One committed snapshot with the height that the next block will have.
struct Snapshot<'state> {
    view: StateQueryView<'state>,
    height: u64,
}

impl<'state> Snapshot<'state> {
    fn of(state: &'state State) -> Result<Self, Error> {
        let view = state.query_view();
        let height = u64::try_from(view.height())
            .map_err(|_| inconsistent("the committed height exceeds u64"))?;
        Ok(Self { view, height })
    }

    fn next_height(&self) -> u64 {
        self.height.saturating_add(1)
    }

    fn clock(&self, state: &State) -> Result<LedgerClockV1, Error> {
        // The cached header spares a block read, if it belongs to this snapshot.
        let cached = state
            .latest_block_header_fast()
            .filter(|header| Some(header.hash()) == self.view.latest_block_hash())
            .map(|header| header.creation_time());
        let created = match cached {
            Some(time) => Some(time),
            None => self.view.latest_block_creation_time().map_err(|_| {
                Error::AppServiceUnavailable {
                    code: "ledger_clock_unavailable",
                    message: "the latest block cannot be read now".to_owned(),
                }
            })?,
        };
        let parameters = self.view.world().parameters();
        Ok(LedgerClockV1 {
            current_height: self.height.to_string(),
            current_block_timestamp_ms: created.map_or(0, |time| time.as_millis()).to_string(),
            target_block_time_ms: parameters.sumeragi().block_cadence_ms.to_string(),
        })
    }
}

/// Page of standalone referenda.
#[derive(Debug, JsonSerialize)]
pub struct ReferendaPageV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// Whether the caller can create a referendum.
    pub creation: ReferendumCreationV1,
    /// Rows in ascending ID order.
    pub referenda: Vec<ReferendumRowV1>,
    /// Cursor of the next page.
    pub next_cursor: Option<String>,
}

/// Limits for a creation in the next block, and the reason why the caller has none.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumCreationV1 {
    /// Whether nothing about the caller or the network prevents a creation.
    pub available: bool,
    /// What prevents it.
    pub refusal: Option<&'static str>,
    /// The caller's referendum that has not closed.
    pub active_referendum_id: Option<String>,
    /// Lowest first voting height.
    pub earliest_start_height: String,
    /// Highest first voting height.
    pub latest_start_height: String,
    /// Shortest window, counting both ends.
    pub minimum_window_blocks: String,
    /// Longest window, counting both ends.
    pub maximum_window_blocks: String,
    /// Longest title in UTF-8 bytes.
    pub title_max_bytes: usize,
    /// Longest question in UTF-8 bytes.
    pub question_max_bytes: usize,
}

/// One standalone referendum and the caller's place in it.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumRowV1 {
    /// Referendum ID.
    pub referendum_id: String,
    /// `CITIZEN` or `STANDALONE`.
    pub origin: &'static str,
    /// `PLAIN` or `ZK`.
    pub mode: &'static str,
    /// `PROPOSED`, `OPEN` or `CLOSED`.
    pub status: &'static str,
    /// First voting height.
    pub start_height: String,
    /// Last voting height.
    pub end_height: String,
    /// Author and words of a citizen referendum.
    pub proposal: Option<ReferendumProposalV1>,
    /// Voting policy frozen at creation.
    pub policy: Option<ReferendumPolicyV1>,
    /// Weights so far, or the final ones.
    pub tally: ReferendumTallyV1,
    /// Recorded decision.
    pub decision: Option<ReferendumDecisionV1>,
    /// The caller's ballot.
    pub own_ballot: Option<OwnBallotV1>,
    /// What the caller can do in the next block.
    pub ballot: Option<BallotAdviceV1>,
}

/// Author and words of a citizen referendum.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumProposalV1 {
    /// Citizen who created it.
    pub proposer: String,
    /// Title.
    pub title: String,
    /// Question.
    pub question: String,
    /// Digest of a document outside the ledger.
    pub details_digest: Option<Hash>,
    /// Height of the creation.
    pub created_at_height: String,
}

/// Frozen public voting policy.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumPolicyV1 {
    /// Asset of the bonds.
    pub asset_definition_id: String,
    /// Decimal places of the asset.
    pub asset_scale: u32,
    /// Blocks of lock that add one conviction step.
    pub conviction_step_blocks: String,
    /// Highest conviction multiplier.
    pub max_conviction: String,
    /// Numerator of the approval threshold.
    pub approval_threshold_numerator: String,
    /// Denominator of the approval threshold.
    pub approval_threshold_denominator: String,
    /// Least total weight for a decision.
    pub minimum_turnout: String,
    /// Least bond of one ballot.
    pub minimum_bond: String,
    /// Account that holds the bonds.
    pub bond_escrow_account: String,
    /// Account that receives slashed bonds.
    pub slash_receiver_account: String,
}

/// Weights of the three choices.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumTallyV1 {
    /// Weight in favour.
    pub approve: String,
    /// Weight against.
    pub reject: String,
    /// Weight of the abstentions.
    pub abstain: String,
    /// Retained ballots.
    pub ballots: String,
}

/// Decision recorded when the referendum closed.
#[derive(Debug, JsonSerialize)]
pub struct ReferendumDecisionV1 {
    /// Weight in favour.
    pub approve: String,
    /// Weight against.
    pub reject: String,
    /// Weight of the abstentions.
    pub abstain: String,
    /// Whether the referendum passed under its frozen policy.
    pub approved: bool,
}

/// The caller's retained ballot.
#[derive(Debug, JsonSerialize)]
pub struct OwnBallotV1 {
    /// `AYE`, `NAY` or `ABSTAIN`.
    pub direction: &'static str,
    /// Bonded amount.
    pub amount: String,
    /// Amount taken from the bond.
    pub slashed: String,
    /// Blocks of lock that the ballot asked for.
    pub duration_blocks: String,
    /// Height at which the bond comes back.
    pub expiry_height: String,
    /// Weight in the tally.
    pub weight: String,
}

/// What the caller can do in a public referendum in the next block.
#[derive(Debug, JsonSerialize)]
pub struct BallotAdviceV1 {
    /// Instruction that the next block accepts.
    pub action: Option<&'static str>,
    /// Why it accepts none.
    pub refusal: Option<&'static str>,
    /// Least bond.
    pub minimum_amount: String,
    /// Shortest lock.
    pub minimum_duration_blocks: String,
}

/// GET `/v1/gov/referenda` — one page of standalone referenda, as `caller` sees them.
///
/// # Errors
/// Refuses an invalid limit or cursor, and reports a stored referendum that breaks its own policy.
pub fn referenda(
    state: &State,
    caller: &AccountId,
    query: &PageQueryV1,
) -> Result<JsonBody<ReferendaPageV1>, Error> {
    let limit = page_limit(query.limit.as_deref())?;
    let scope = CursorScope::Referenda;
    let after = scope.decode(query.cursor.as_deref(), referendum_key)?;
    let governance = state.governance_snapshot();
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    let height = snapshot.next_height();

    let start = after.map_or(Unbounded, Excluded);
    let mut rows = world
        .governance_referenda()
        .range((start, Unbounded))
        // A typed proposal is voted on in Parliament, whatever else uses its fingerprint.
        .filter(|(id, _)| !is_stored_typed_proposal_fingerprint(world, id))
        .take(limit + 1)
        .collect::<Vec<_>>();
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = rows
        .last()
        .filter(|_| has_more)
        .map(|(id, _)| scope.encode(id.as_bytes()));
    let referenda = rows
        .into_iter()
        .map(|(id, record)| {
            let locks = world.governance_locks().get(id);
            let words = world.citizen_referenda().get(id);
            let policy = match record.mode {
                GovernanceReferendumMode::Plain => {
                    Some(record.plain_policy().map_err(inconsistent)?)
                }
                GovernanceReferendumMode::Zk => None,
            };
            let own_ballot = locks
                .and_then(|locks| locks.locks.get(caller))
                .map(|lock| -> Result<_, Error> {
                    let weight = policy.map_or(Ok(0), |policy| {
                        policy.weight(&lock.amount, lock.duration_blocks)
                    });
                    Ok(OwnBallotV1 {
                        direction: match lock.direction {
                            0 => "AYE",
                            1 => "NAY",
                            2 => "ABSTAIN",
                            _ => return Err(inconsistent("a ballot has no valid choice")),
                        },
                        amount: lock.amount.to_string(),
                        slashed: lock.slashed.to_string(),
                        duration_blocks: lock.duration_blocks.to_string(),
                        expiry_height: lock.expiry_height.to_string(),
                        weight: weight
                            .map_err(|error| inconsistent(error.to_string()))?
                            .to_string(),
                    })
                })
                .transpose()?;
            let ballot = match policy {
                Some(_) => Some(ballot_advice(
                    plain_ballot_advice(world, &governance, id, record, caller, height)
                        .map_err(inconsistent)?,
                )),
                None => None,
            };
            let [approve, reject, abstain] =
                referendum_weights(world, id, record, snapshot.height)?.map(|w| w.to_string());
            Ok(ReferendumRowV1 {
                referendum_id: id.clone(),
                origin: if words.is_some() {
                    "CITIZEN"
                } else {
                    "STANDALONE"
                },
                mode: match record.mode {
                    GovernanceReferendumMode::Plain => "PLAIN",
                    GovernanceReferendumMode::Zk => "ZK",
                },
                status: match record.status {
                    GovernanceReferendumStatus::Proposed => "PROPOSED",
                    GovernanceReferendumStatus::Open => "OPEN",
                    GovernanceReferendumStatus::Closed => "CLOSED",
                },
                start_height: record.h_start.to_string(),
                end_height: record.h_end.to_string(),
                proposal: words.map(|words| ReferendumProposalV1 {
                    proposer: words.proposer.to_string(),
                    title: words.title.clone(),
                    question: words.question.clone(),
                    details_digest: words.details_digest,
                    created_at_height: words.created_at_height.to_string(),
                }),
                policy: policy.map(|policy| ReferendumPolicyV1 {
                    asset_definition_id: policy.asset_definition_id.to_string(),
                    asset_scale: policy.asset_scale,
                    conviction_step_blocks: policy.conviction_step_blocks.to_string(),
                    max_conviction: policy.max_conviction.to_string(),
                    approval_threshold_numerator: policy.approval_threshold_numerator.to_string(),
                    approval_threshold_denominator: policy
                        .approval_threshold_denominator
                        .to_string(),
                    minimum_turnout: policy.minimum_turnout.to_string(),
                    minimum_bond: policy.minimum_bond.to_string(),
                    bond_escrow_account: policy.bond_escrow_account.to_string(),
                    slash_receiver_account: policy.slash_receiver_account.to_string(),
                }),
                tally: ReferendumTallyV1 {
                    approve,
                    reject,
                    abstain,
                    ballots: locks.map_or(0, |locks| locks.locks.len()).to_string(),
                },
                decision: match &record.plain_result {
                    PlainVotingResultV1::Decided(decision) => Some(ReferendumDecisionV1 {
                        approve: decision.approve.to_string(),
                        reject: decision.reject.to_string(),
                        abstain: decision.abstain.to_string(),
                        approved: decision.approved,
                    }),
                    PlainVotingResultV1::Pending | PlainVotingResultV1::NotApplicable => None,
                },
                own_ballot,
                ballot,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;

    let windows = CitizenReferendumWindows::at(&governance, height);
    let refusal = creation_refusal(world, &governance, caller, height)
        .map_err(|error| inconsistent(error.to_string()))?;
    let (code, active_referendum_id) = match refusal {
        None => (None, None),
        Some(CitizenReferendumRefusal::NotSelected) => (Some("FEATURE_NOT_ACTIVE"), None),
        Some(CitizenReferendumRefusal::PlainVotingDisabled) => {
            (Some("PLAIN_VOTING_DISABLED"), None)
        }
        Some(CitizenReferendumRefusal::CitizenshipRequired) => (Some("CITIZENSHIP_REQUIRED"), None),
        Some(CitizenReferendumRefusal::ActiveReferendum(id)) => {
            (Some("ACTIVE_REFERENDUM_EXISTS"), Some(id))
        }
    };
    Ok(JsonBody(ReferendaPageV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        creation: ReferendumCreationV1 {
            available: code.is_none(),
            refusal: code,
            active_referendum_id,
            earliest_start_height: windows.earliest_start.to_string(),
            latest_start_height: windows.latest_start.to_string(),
            minimum_window_blocks: windows.minimum_blocks.to_string(),
            maximum_window_blocks: windows.maximum_blocks.to_string(),
            title_max_bytes: CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1,
            question_max_bytes: CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1,
        },
        referenda,
        next_cursor,
    }))
}

fn ballot_advice(
    advice: iroha_core::smartcontracts::isi::citizen_referendum::PlainBallotAdvice,
) -> BallotAdviceV1 {
    let refusal = advice.refusal.map(|refusal| match refusal {
        PlainBallotRefusal::PlainVotingDisabled => "PLAIN_VOTING_DISABLED",
        PlainBallotRefusal::NotOpenYet => "NOT_OPEN_YET",
        PlainBallotRefusal::Closed => "CLOSED",
        PlainBallotRefusal::CitizenshipRequired => "CITIZENSHIP_REQUIRED",
        PlainBallotRefusal::PermissionRequired => "BALLOT_PERMISSION_REQUIRED",
        PlainBallotRefusal::Slashed => "BALLOT_SLASHED",
    });
    let refusal = refusal.or_else(|| advice.at_capacity.then_some("BALLOT_CAPACITY_REACHED"));
    let action = if advice.update {
        "UPDATE_PLAIN_CONVICTION"
    } else {
        "CAST_PLAIN_BALLOT"
    };
    BallotAdviceV1 {
        action: refusal.is_none().then_some(action),
        refusal,
        minimum_amount: advice.minimum_amount.to_string(),
        minimum_duration_blocks: advice.minimum_duration_blocks.to_string(),
    }
}

/// Approve, reject and abstain weights at a committed height.
pub(super) fn referendum_weights(
    world: &impl iroha_core::state::WorldReadOnly,
    id: &String,
    record: &GovernanceReferendumRecord,
    height: u64,
) -> Result<[u128; 3], Error> {
    match record.mode {
        GovernanceReferendumMode::Plain => {
            plain_governance_tally(record, world.governance_locks().get(id), height)
                .map_err(crate::routing::conversion_error)
        }
        GovernanceReferendumMode::Zk => Ok(world
            .elections()
            .get(id)
            .filter(|election| election.finalized && election.tally.len() >= 2)
            .map_or([0; 3], |election| {
                [0, 1, 2].map(|choice| election.tally.get(choice).copied().unwrap_or(0))
            })),
    }
}

/// Page of Parliament attempts.
#[derive(Debug, JsonSerialize)]
pub struct ParliamentAttemptsPageV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// Rows in ascending ID order.
    pub attempts: Vec<ParliamentAttemptRowV1>,
    /// Cursor of the next page.
    pub next_cursor: Option<String>,
}

/// One Parliament attempt and the caller's place in it.
#[derive(Debug, JsonSerialize)]
pub struct ParliamentAttemptRowV1 {
    /// Attempt ID.
    pub governance_attempt_id: GovernanceAttemptId,
    /// ID of the proposal content that every retry shares.
    pub proposal_content_id: ProposalContentId,
    /// Proposal family.
    pub proposal_kind: &'static str,
    /// Account that submitted the proposal.
    pub proposer: String,
    /// Number of the retry.
    pub sequence: u32,
    /// Risk tier.
    pub risk_tier: &'static str,
    /// Current stage.
    pub stage: &'static str,
    /// Attempt status.
    pub status: &'static str,
    /// Height of the final outcome.
    pub terminal_height: Option<String>,
    /// Required bodies in pipeline order.
    pub bodies: Vec<ParliamentBodyRowV1>,
    /// The caller's seats.
    pub own_seats: Vec<OwnSeatV1>,
    /// The caller's invitations.
    pub own_invitations: Vec<OwnInvitationV1>,
    /// What the next block accepts from the caller.
    pub actions: Vec<MemberActionV1>,
}

/// One required body.
#[derive(Debug, JsonSerialize)]
pub struct ParliamentBodyRowV1 {
    /// Body.
    pub body: ParliamentBody,
    /// `PUBLIC_FINDING` or `HIDDEN_BINDING_BALLOT`.
    pub decision_mode: &'static str,
    /// Status of the seated instance.
    pub body_status: Option<&'static str>,
    /// Phase of a deliberation.
    pub deliberation_phase: Option<&'static str>,
}

/// A seat of the caller.
#[derive(Debug, JsonSerialize)]
pub struct OwnSeatV1 {
    /// Body.
    pub body: ParliamentBody,
    /// Seated instance.
    pub body_instance_id: BodyInstanceId,
    /// Seat.
    pub assignment_id: AssignmentId,
    /// Whether the caller gave the seat up.
    pub absent: bool,
    /// Finding that the caller endorsed.
    pub endorsed_result_root: Option<String>,
}

/// An invitation of the caller.
#[derive(Debug, JsonSerialize)]
pub struct OwnInvitationV1 {
    /// Body.
    pub body: ParliamentBody,
    /// Draw that named the caller.
    pub election_attempt_id: BodyElectionAttemptId,
    /// `PRIMARY` or `ALTERNATE`.
    pub rank: &'static str,
    /// `ACCEPTED` or `DECLINED`.
    pub response: Option<&'static str>,
    /// Last height for an answer.
    pub close_height: Option<String>,
}

/// A transition that the next block accepts from the caller.
#[derive(Debug, JsonSerialize)]
pub struct MemberActionV1 {
    /// What the caller can do.
    pub kind: &'static str,
    /// Body.
    pub body: ParliamentBody,
    /// Draw of an invitation.
    pub election_attempt_id: Option<BodyElectionAttemptId>,
    /// Seated instance.
    pub body_instance_id: Option<BodyInstanceId>,
    /// Seat.
    pub assignment_id: Option<AssignmentId>,
    /// Hidden ballot.
    pub ballot_attempt_id: Option<BallotAttemptId>,
    /// Last height at which the action is accepted.
    pub deadline_height: Option<String>,
}

/// GET `/v1/gov/parliament/attempts` — one page of Parliament attempts, as `caller` sees them.
///
/// # Errors
/// Refuses an invalid limit or cursor, and reports an attempt without its stored proposal.
pub fn parliament_attempts(
    state: &State,
    caller: &AccountId,
    query: &PageQueryV1,
) -> Result<JsonBody<ParliamentAttemptsPageV1>, Error> {
    let limit = page_limit(query.limit.as_deref())?;
    let scope = CursorScope::Attempts;
    let after = scope.decode(query.cursor.as_deref(), |key| {
        <[u8; 32]>::try_from(key).ok().map(GovernanceAttemptId::new)
    })?;
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    let start = after.map_or(Unbounded, Excluded);
    let mut rows = world
        .parliament_attempts()
        .range((start, Unbounded))
        .take(limit + 1)
        .collect::<Vec<_>>();
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = rows
        .last()
        .filter(|_| has_more)
        .map(|(id, _)| scope.encode(id.as_bytes()));
    let attempts = rows
        .into_iter()
        .map(|(_, attempt)| attempt_row(world, attempt, caller, snapshot.next_height()))
        .collect::<Result<_, _>>()?;
    Ok(JsonBody(ParliamentAttemptsPageV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        attempts,
        next_cursor,
    }))
}

fn attempt_row(
    world: &impl iroha_core::state::WorldReadOnly,
    state: &ParliamentAttemptStateV1,
    caller: &AccountId,
    height: u64,
) -> Result<ParliamentAttemptRowV1, Error> {
    let attempt = state.attempt();
    let content = state.proposal_content_id();
    let (proposal_kind, proposer) = world
        .governance_proposals()
        .get(content.as_bytes())
        .map(|record| (proposal_kind(&record.kind), &record.proposer))
        .or_else(|| {
            world
                .sorafs_authority_proposals()
                .get(content.as_bytes())
                .map(|record| ("SORAFS_AUTHORITY", &record.proposer))
        })
        .ok_or_else(|| inconsistent("a Parliament attempt has no stored proposal"))?;
    let member = parliament_member_view(world, state, caller, height);
    Ok(ParliamentAttemptRowV1 {
        governance_attempt_id: attempt.id,
        proposal_content_id: content,
        proposal_kind,
        proposer: proposer.to_string(),
        sequence: attempt.sequence,
        risk_tier: match attempt.risk_tier {
            RiskTierV1::Routine => "ROUTINE",
            RiskTierV1::Standard => "STANDARD",
            RiskTierV1::Constitutional => "CONSTITUTIONAL",
            RiskTierV1::Emergency => "EMERGENCY",
        },
        stage: stage(attempt.stage),
        status: match attempt.status {
            GovernanceAttemptStatusV1::Active => "ACTIVE",
            GovernanceAttemptStatusV1::Certified => "CERTIFIED",
            GovernanceAttemptStatusV1::Rejected => "REJECTED",
            GovernanceAttemptStatusV1::Enacted => "ENACTED",
            GovernanceAttemptStatusV1::Superseded => "SUPERSEDED",
            GovernanceAttemptStatusV1::ExecutionFailed => "EXECUTION_FAILED",
        },
        terminal_height: state.terminal_height().map(|height| height.to_string()),
        bodies: state
            .required_bodies()
            .iter()
            .map(|required| {
                let status = state
                    .sealed_body_for_role(required.body)
                    .map(|body| body_status(body.instance().status));
                ParliamentBodyRowV1 {
                    body: required.body,
                    decision_mode: match required.decision_mode {
                        ParliamentDecisionModeV1::PublicFinding => "PUBLIC_FINDING",
                        ParliamentDecisionModeV1::HiddenBindingBallot => "HIDDEN_BINDING_BALLOT",
                    },
                    body_status: status.map(|(status, _)| status),
                    deliberation_phase: status.and_then(|(_, phase)| phase),
                }
            })
            .collect(),
        own_seats: member.seats.into_iter().map(own_seat).collect(),
        own_invitations: member.invitations.into_iter().map(own_invitation).collect(),
        actions: member.actions.into_iter().map(member_action).collect(),
    })
}

fn own_seat(seat: ParliamentMemberSeatV1) -> OwnSeatV1 {
    OwnSeatV1 {
        body: seat.body,
        body_instance_id: seat.body_instance_id,
        assignment_id: seat.assignment_id,
        absent: seat.absent,
        endorsed_result_root: seat.endorsed_result_root.map(hex::encode),
    }
}

fn own_invitation(invitation: ParliamentMemberInvitationV1) -> OwnInvitationV1 {
    OwnInvitationV1 {
        body: invitation.body,
        election_attempt_id: invitation.election_attempt_id,
        rank: if invitation.alternate {
            "ALTERNATE"
        } else {
            "PRIMARY"
        },
        response: invitation
            .accepted
            .map(|accepted| if accepted { "ACCEPTED" } else { "DECLINED" }),
        close_height: invitation.close_height.map(|height| height.to_string()),
    }
}

fn member_action(action: ParliamentMemberActionV1) -> MemberActionV1 {
    use ParliamentMemberActionKindV1 as Kind;

    let mut row = MemberActionV1 {
        kind: "",
        body: action.body,
        election_attempt_id: None,
        body_instance_id: None,
        assignment_id: None,
        ballot_attempt_id: None,
        deadline_height: action.deadline_height.map(|height| height.to_string()),
    };
    match action.kind {
        Kind::RecordInvitationResponse {
            election_attempt_id,
        } => {
            row.kind = "RECORD_INVITATION_RESPONSE";
            row.election_attempt_id = Some(election_attempt_id);
        }
        Kind::RecordAttemptAbsence {
            body_instance_id,
            assignment_id,
        } => {
            row.kind = "RECORD_ATTEMPT_ABSENCE";
            row.body_instance_id = Some(body_instance_id);
            row.assignment_id = Some(assignment_id);
        }
        Kind::EndorsePublicFinding { body_instance_id } => {
            row.kind = "ENDORSE_PUBLIC_FINDING";
            row.body_instance_id = Some(body_instance_id);
        }
        Kind::RegisterBallotParticipant { ballot_attempt_id } => {
            row.kind = "REGISTER_BALLOT_PARTICIPANT";
            row.ballot_attempt_id = Some(ballot_attempt_id);
        }
        Kind::RecordBallotDropout { ballot_attempt_id } => {
            row.kind = "RECORD_BALLOT_DROPOUT";
            row.ballot_attempt_id = Some(ballot_attempt_id);
        }
    }
    row
}

fn proposal_kind(kind: &ProposalKind) -> &'static str {
    match kind {
        ProposalKind::DeployContract(_) => "DEPLOY_CONTRACT",
        ProposalKind::RuntimeUpgrade(_) => "RUNTIME_UPGRADE",
        ProposalKind::SccpRouteGovernance(_) => "SCCP_ROUTE_GOVERNANCE",
        ProposalKind::ValidationFeePolicy(_) => "VALIDATION_FEE_POLICY",
        ProposalKind::ValidationFeePayoutLifecycle(_) => "VALIDATION_FEE_PAYOUT_LIFECYCLE",
        ProposalKind::MusubiRegistryGovernance(_) => "MUSUBI_REGISTRY_GOVERNANCE",
        ProposalKind::SorafsProviderGovernance(_) => "SORAFS_PROVIDER_GOVERNANCE",
        ProposalKind::ContractLifecycleGovernance(_) => "CONTRACT_LIFECYCLE_GOVERNANCE",
        ProposalKind::ContractEmergencyHold(_) => "CONTRACT_EMERGENCY_HOLD",
        ProposalKind::EconomicMandate(_) => "ECONOMIC_MANDATE",
        ProposalKind::GlobalDataTriggerPermissionGovernance(_) => {
            "GLOBAL_DATA_TRIGGER_PERMISSION_GOVERNANCE"
        }
    }
}

const fn stage(stage: GovernanceStageV1) -> &'static str {
    match stage {
        GovernanceStageV1::Qualification => "QUALIFICATION",
        GovernanceStageV1::Rules => "RULES",
        GovernanceStageV1::Agenda => "AGENDA",
        GovernanceStageV1::Interest => "INTEREST",
        GovernanceStageV1::Review => "REVIEW",
        GovernanceStageV1::Coordination => "COORDINATION",
        GovernanceStageV1::Mpc => "MPC",
        GovernanceStageV1::Fma => "FMA",
        GovernanceStageV1::Oversight => "OVERSIGHT",
        GovernanceStageV1::PolicyJury => "POLICY_JURY",
        GovernanceStageV1::ConfirmationJury => "CONFIRMATION_JURY",
        GovernanceStageV1::Certification => "CERTIFICATION",
        GovernanceStageV1::Enactment => "ENACTMENT",
    }
}

const fn body_status(status: BodyInstanceStatusV1) -> (&'static str, Option<&'static str>) {
    let name = match status {
        BodyInstanceStatusV1::AwaitingSortition => "AWAITING_SORTITION",
        BodyInstanceStatusV1::AcceptingInvitations => "ACCEPTING_INVITATIONS",
        BodyInstanceStatusV1::RosterSealed => "ROSTER_SEALED",
        BodyInstanceStatusV1::Deliberating(phase) => {
            let phase = match phase {
                DeliberationPhaseV1::Orientation => "ORIENTATION",
                DeliberationPhaseV1::Evidence => "EVIDENCE",
                DeliberationPhaseV1::Questions => "QUESTIONS",
                DeliberationPhaseV1::Responses => "RESPONSES",
                DeliberationPhaseV1::Deliberation => "DELIBERATION",
                DeliberationPhaseV1::Reflection => "REFLECTION",
                DeliberationPhaseV1::Vote => "VOTE",
            };
            return ("DELIBERATING", Some(phase));
        }
        BodyInstanceStatusV1::Balloting => "BALLOTING",
        BodyInstanceStatusV1::Approved => "APPROVED",
        BodyInstanceStatusV1::Rejected => "REJECTED",
        BodyInstanceStatusV1::NoQuorum => "NO_QUORUM",
        BodyInstanceStatusV1::NoResult => "NO_RESULT",
        BodyInstanceStatusV1::Superseded => "SUPERSEDED",
    };
    (name, None)
}

/// Whether the caller's citizenship bond can be released.
#[derive(Debug, JsonSerialize)]
pub struct CitizenshipReleaseV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// The caller.
    pub account_id: String,
    /// Whether the caller's bond reaches the configured amount.
    pub is_citizen: bool,
    /// The caller's bond.
    pub bonded_amount: Option<String>,
    /// Whether the next block accepts `UnregisterCitizen`.
    pub releasable: bool,
    /// What holds the bond.
    pub blockers: Vec<BondBlockerV1>,
    /// Whether more than the listed reasons exist.
    pub blockers_truncated: bool,
}

/// One reason why the bond stays in custody.
#[derive(Debug, JsonSerialize)]
pub struct BondBlockerV1 {
    /// `OPEN_REFERENDUM_PROPOSAL`, `OPEN_REFERENDUM_BALLOT`, `PARLIAMENT_ATTEMPT` or
    /// `ANONYMOUS_PARLIAMENT_ATTEMPT`, in this order.
    pub code: &'static str,
    /// Referendum that the caller created, or that has the caller's ballot.
    pub referendum_id: Option<String>,
    /// Attempt that refers to the caller.
    pub governance_attempt_id: Option<GovernanceAttemptId>,
    /// Exact heights for which this caller is still a retained candidate.
    pub pending_pulse_slots: Vec<String>,
    /// No expiry or slot substitution is active under the original rule.
    pub pulse_remedy: Option<&'static str>,
}

/// GET `/v1/gov/citizenship/release` — whether `caller` can take the citizenship bond back.
///
/// # Errors
/// Fails when the latest block cannot be read.
pub fn citizenship_release(
    state: &State,
    caller: &AccountId,
) -> Result<JsonBody<CitizenshipReleaseV1>, Error> {
    let governance = state.governance_snapshot();
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    let bond = world.citizens().get(caller).map(|record| &record.amount);
    let mut blockers = Vec::new();
    if bond.is_some() {
        let height = snapshot.next_height();
        blockers.extend(citizenship_bond_blockers(world, caller, height).take(MAX_LIMIT + 1));
    }
    let blockers_truncated = blockers.len() > MAX_LIMIT;
    blockers.truncate(MAX_LIMIT);
    Ok(JsonBody(CitizenshipReleaseV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        account_id: caller.to_string(),
        is_citizen: is_citizen(world, &governance, caller),
        bonded_amount: bond.map(ToString::to_string),
        releasable: bond.is_some() && blockers.is_empty(),
        blockers: blockers
            .into_iter()
            .map(|blocker| match blocker {
                CitizenshipBondBlockerV1::OpenReferendumProposal(id) => BondBlockerV1 {
                    code: "OPEN_REFERENDUM_PROPOSAL",
                    referendum_id: Some(id),
                    governance_attempt_id: None,
                    pending_pulse_slots: Vec::new(),
                    pulse_remedy: None,
                },
                CitizenshipBondBlockerV1::OpenReferendumBallot(id) => BondBlockerV1 {
                    code: "OPEN_REFERENDUM_BALLOT",
                    referendum_id: Some(id),
                    governance_attempt_id: None,
                    pending_pulse_slots: Vec::new(),
                    pulse_remedy: None,
                },
                CitizenshipBondBlockerV1::ParliamentAttempt(id) => BondBlockerV1 {
                    code: "PARLIAMENT_ATTEMPT",
                    referendum_id: None,
                    governance_attempt_id: Some(id),
                    pending_pulse_slots: Vec::new(),
                    pulse_remedy: None,
                },
                CitizenshipBondBlockerV1::AnonymousParliamentAttempt(id) => {
                    let slots = world
                        .parliament_anonymous_attempts()
                        .get(&id)
                        .filter(|attempt| attempt.attempt().id == id)
                        .map(|attempt| {
                            iroha_core::governance::economic_participation::holds::pending_slots(
                                attempt, caller,
                            )
                        })
                        .unwrap_or_default();
                    BondBlockerV1 {
                        code: "ANONYMOUS_PARLIAMENT_ATTEMPT",
                        referendum_id: None,
                        governance_attempt_id: Some(id),
                        pulse_remedy: (!slots.is_empty()).then_some("WAIT_FOR_EXACT_PULSE"),
                        pending_pulse_slots: slots
                            .into_iter()
                            .map(|slot| slot.to_string())
                            .collect(),
                    }
                }
            })
            .collect(),
        blockers_truncated,
    }))
}

/// Page of the caller's escrows.
#[derive(Debug, JsonSerialize)]
pub struct AssetEscrowsPageV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// Rows in ascending ID order.
    pub escrows: Vec<AssetEscrowRowV1>,
    /// Cursor of the next page.
    pub next_cursor: Option<String>,
}

/// One escrow.
#[derive(Debug, JsonSerialize)]
pub struct AssetEscrowReadV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// The escrow.
    pub escrow: AssetEscrowRowV1,
}

/// Page of the court docket.
#[derive(Debug, JsonSerialize)]
pub struct CourtDocketPageV1 {
    /// Response layout version.
    pub version: u16,
    /// Ledger time of the answer.
    pub clock: LedgerClockV1,
    /// Status of every row.
    pub status: &'static str,
    /// Rows in ascending ID order.
    pub disputes: Vec<AssetEscrowRowV1>,
    /// Cursor of the next page.
    pub next_cursor: Option<String>,
}

/// One escrow and what the caller can do with it.
#[derive(Debug, JsonSerialize)]
pub struct AssetEscrowRowV1 {
    /// Escrow ID.
    pub escrow_id: Hash,
    /// `MARKETPLACE`, `LOCK` or `CONDITIONAL`.
    pub kind: &'static str,
    /// Escrow status.
    pub status: &'static str,
    /// Seller.
    pub seller: String,
    /// Buyer.
    pub buyer: Option<String>,
    /// Asset in custody.
    pub asset_definition_id: String,
    /// Amount at opening.
    pub amount: String,
    /// Amount in custody.
    pub remaining_amount: String,
    /// Account that holds the amount.
    pub custody: String,
    /// Account that can draw a lock down.
    pub release_authority: Option<String>,
    /// Expiry of a lock.
    pub expires_at_ms: Option<String>,
    /// Release conditions of a conditional escrow.
    pub condition_count: usize,
    /// Evidence of the parties.
    pub evidence_hashes: Vec<Hash>,
    /// Time of the opening.
    pub created_at_ms: String,
    /// Time of the acceptance.
    pub accepted_at_ms: Option<String>,
    /// Time of the payment notice.
    pub payment_sent_at_ms: Option<String>,
    /// Time of the dispute.
    pub disputed_at_ms: Option<String>,
    /// Time of the end.
    pub closed_at_ms: Option<String>,
    /// Decision of the court.
    pub resolution: Option<EscrowResolutionV1>,
    /// `SELLER` or `BUYER`.
    pub caller_role: Option<&'static str>,
    /// What the next block accepts from the caller.
    pub actions: Vec<&'static str>,
}

/// Decision of the court in one escrow.
#[derive(Debug, JsonSerialize)]
pub struct EscrowResolutionV1 {
    /// Court member who decided.
    pub resolver: String,
    /// Amount for the buyer.
    pub buyer_amount: String,
    /// Amount for the seller.
    pub seller_amount: String,
    /// Evidence for the decision.
    pub evidence_hashes: Vec<Hash>,
    /// Time of the decision.
    pub resolved_at_ms: String,
}

/// GET `/v1/gov/escrows` — one page of the escrows in which `caller` is a party.
///
/// # Errors
/// Refuses an invalid limit or cursor.
pub fn escrows(
    state: &State,
    caller: &AccountId,
    query: &PageQueryV1,
) -> Result<JsonBody<AssetEscrowsPageV1>, Error> {
    let limit = page_limit(query.limit.as_deref())?;
    let scope = CursorScope::Escrows;
    let after = scope.decode(query.cursor.as_deref(), escrow_key)?;
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    let page = party_escrows(world, caller, after.as_ref(), limit);
    let (escrows, next_cursor) = escrow_rows(world, &page, scope, caller);
    Ok(JsonBody(AssetEscrowsPageV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        escrows,
        next_cursor,
    }))
}

/// GET `/v1/gov/escrows/{escrow_id}` — one escrow that `caller` may read.
///
/// # Errors
/// Refuses an ID that is not canonical. An escrow that the caller may not read is not found,
/// exactly like one that does not exist.
pub fn escrow(
    state: &State,
    caller: &AccountId,
    escrow_id: &str,
) -> Result<JsonBody<AssetEscrowReadV1>, Error> {
    let id = super::parse_exact_lower_hex32_path("escrow_id", escrow_id)
        .ok()
        .and_then(|bytes| escrow_key(&bytes))
        .ok_or_else(|| {
            bad_request(
                "invalid_escrow_id",
                "escrow_id must be the 64 lowercase hexadecimal characters of a hash",
            )
        })?;
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    let record = world
        .asset_escrows()
        .get(&id)
        .filter(|record| may_read_escrow(world, record, caller))
        .ok_or_else(|| Error::AppNotFound {
            code: "escrow_not_found",
            message: "no such escrow for this account".to_owned(),
        })?;
    let court = may_resolve_disputes(world, caller);
    Ok(JsonBody(AssetEscrowReadV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        escrow: escrow_row(world, record, caller, court),
    }))
}

/// GET `/v1/gov/court/disputes` — one page of the court docket.
///
/// # Errors
/// Refuses an invalid status, limit or cursor, and every caller without the court permission.
pub fn court_disputes(
    state: &State,
    caller: &AccountId,
    query: &DocketQueryV1,
) -> Result<JsonBody<CourtDocketPageV1>, Error> {
    let (status, name, scope) = match query.status.as_deref() {
        None | Some("DISPUTED") => (
            AssetEscrowStatus::Disputed,
            "DISPUTED",
            CursorScope::DisputedEscrows,
        ),
        Some("RESOLVED") => (
            AssetEscrowStatus::Resolved,
            "RESOLVED",
            CursorScope::ResolvedEscrows,
        ),
        Some(_) => {
            return Err(bad_request(
                "invalid_status",
                "status must be DISPUTED or RESOLVED",
            ));
        }
    };
    let limit = page_limit(query.limit.as_deref())?;
    let after = scope.decode(query.cursor.as_deref(), escrow_key)?;
    let snapshot = Snapshot::of(state)?;
    let world = snapshot.view.world();
    if !may_resolve_disputes(world, caller) {
        return Err(Error::AppForbidden {
            code: "court_permission_required",
            message: "the docket is open to holders of CanResolveEscrowDispute".to_owned(),
        });
    }
    let page = escrows_in_status(world, status, after.as_ref(), limit);
    let (disputes, next_cursor) = escrow_rows(world, &page, scope, caller);
    Ok(JsonBody(CourtDocketPageV1 {
        version: VERSION,
        clock: snapshot.clock(state)?,
        status: name,
        disputes,
        next_cursor,
    }))
}

fn escrow_rows(
    world: &impl iroha_core::state::WorldReadOnly,
    page: &AssetEscrowPageV1<'_>,
    scope: CursorScope,
    caller: &AccountId,
) -> (Vec<AssetEscrowRowV1>, Option<String>) {
    let court = may_resolve_disputes(world, caller);
    let next_cursor = page
        .records
        .last()
        .filter(|_| page.has_more)
        .map(|record| scope.encode(record.id.as_hash().as_ref()));
    let rows = page
        .records
        .iter()
        .map(|record| escrow_row(world, record, caller, court))
        .collect();
    (rows, next_cursor)
}

fn escrow_row(
    world: &impl iroha_core::state::WorldReadOnly,
    record: &AssetEscrowRecord,
    caller: &AccountId,
    court: bool,
) -> AssetEscrowRowV1 {
    let time = |value: Option<u64>| value.map(|value| value.to_string());
    AssetEscrowRowV1 {
        escrow_id: *record.id.as_hash(),
        kind: match record.kind {
            AssetEscrowKind::Marketplace => "MARKETPLACE",
            AssetEscrowKind::Lock => "LOCK",
            AssetEscrowKind::Conditional => "CONDITIONAL",
        },
        status: match record.status {
            AssetEscrowStatus::Open => "OPEN",
            AssetEscrowStatus::Accepted => "ACCEPTED",
            AssetEscrowStatus::PaymentSent => "PAYMENT_SENT",
            AssetEscrowStatus::Disputed => "DISPUTED",
            AssetEscrowStatus::Released => "RELEASED",
            AssetEscrowStatus::Cancelled => "CANCELLED",
            AssetEscrowStatus::Resolved => "RESOLVED",
            AssetEscrowStatus::Locked => "LOCKED",
            AssetEscrowStatus::DrawnDown => "DRAWN_DOWN",
            AssetEscrowStatus::Expired => "EXPIRED",
        },
        seller: record.seller.to_string(),
        buyer: record.buyer.as_ref().map(ToString::to_string),
        asset_definition_id: record.asset_definition.to_string(),
        amount: record.amount.to_string(),
        remaining_amount: record.remaining_amount.to_string(),
        custody: record.custody.to_string(),
        release_authority: record.release_authority.as_ref().map(ToString::to_string),
        expires_at_ms: time(record.expires_at_ms),
        condition_count: record.conditions.len(),
        evidence_hashes: record.evidence_hashes.clone(),
        created_at_ms: record.created_at_ms.to_string(),
        accepted_at_ms: time(record.accepted_at_ms),
        payment_sent_at_ms: time(record.payment_sent_at_ms),
        disputed_at_ms: time(record.disputed_at_ms),
        closed_at_ms: time(record.closed_at_ms),
        resolution: record
            .resolution
            .as_ref()
            .map(|resolution| EscrowResolutionV1 {
                resolver: resolution.resolver.to_string(),
                buyer_amount: resolution.buyer_amount.to_string(),
                seller_amount: resolution.seller_amount.to_string(),
                evidence_hashes: resolution.evidence_hashes.clone(),
                resolved_at_ms: resolution.resolved_at_ms.to_string(),
            }),
        caller_role: if record.seller == *caller {
            Some("SELLER")
        } else if record.buyer.as_ref() == Some(caller) {
            Some("BUYER")
        } else {
            None
        },
        actions: escrow_actions(world, record, caller, court)
            .into_iter()
            .map(|action| match action {
                AssetEscrowActionV1::Accept => "ACCEPT_ASSET_ESCROW",
                AssetEscrowActionV1::MarkPaymentSent => "MARK_ESCROW_PAYMENT_SENT",
                AssetEscrowActionV1::Release => "RELEASE_ASSET_ESCROW",
                AssetEscrowActionV1::Cancel => "CANCEL_ASSET_ESCROW",
                AssetEscrowActionV1::OpenDispute => "OPEN_ESCROW_DISPUTE",
                AssetEscrowActionV1::ResolveDispute => "RESOLVE_ESCROW_DISPUTE",
            })
            .collect(),
    }
}

/// Serve [`referenda`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`referenda`] does.
pub async fn handle_referenda(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    NoritoStringQuery(query): NoritoStringQuery<PageQueryV1>,
) -> Result<JsonBody<ReferendaPageV1>, Error> {
    check_access(&app, &headers, Some(remote.ip()), "v1/gov/referenda").await?;
    referenda(&app.state, &verified.account, &query)
}

/// Serve [`parliament_attempts`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`parliament_attempts`] does.
pub async fn handle_parliament_attempts(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    NoritoStringQuery(query): NoritoStringQuery<PageQueryV1>,
) -> Result<JsonBody<ParliamentAttemptsPageV1>, Error> {
    let endpoint = "v1/gov/parliament/attempts";
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    parliament_attempts(&app.state, &verified.account, &query)
}

/// Serve [`citizenship_release`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`citizenship_release`] does.
pub async fn handle_citizenship_release(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<JsonBody<CitizenshipReleaseV1>, Error> {
    let endpoint = "v1/gov/citizenship/release";
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    citizenship_release(&app.state, &verified.account)
}

/// Serve [`escrows`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`escrows`] does.
pub async fn handle_escrows(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    NoritoStringQuery(query): NoritoStringQuery<PageQueryV1>,
) -> Result<JsonBody<AssetEscrowsPageV1>, Error> {
    check_access(&app, &headers, Some(remote.ip()), "v1/gov/escrows").await?;
    escrows(&app.state, &verified.account, &query)
}

/// Serve [`escrow`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`escrow`] does.
pub async fn handle_escrow(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(escrow_id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<JsonBody<AssetEscrowReadV1>, Error> {
    let endpoint = "v1/gov/escrows/{escrow_id}";
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    escrow(&app.state, &verified.account, &escrow_id)
}

/// Serve [`court_disputes`] to the account that signed the request.
///
/// # Errors
/// Fails on refused access and as [`court_disputes`] does.
pub async fn handle_court_disputes(
    AppHandle(app): AppHandle<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    NoritoStringQuery(query): NoritoStringQuery<DocketQueryV1>,
) -> Result<JsonBody<CourtDocketPageV1>, Error> {
    let endpoint = "v1/gov/court/disputes";
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    court_disputes(&app.state, &verified.account, &query)
}

#[cfg(test)]
mod tests;
