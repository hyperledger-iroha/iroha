//! Contains the end-point querying logic.  This is where you need to
//! add any custom end-point related logic.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::{self, Write as _},
    future::Future,
    num::{NonZeroU32, NonZeroU64},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex, OnceLock, Weak},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use bytes::Bytes;
use derive_more::Display;
use eyre::{Result, WrapErr, eyre};
use futures_util::{Stream, StreamExt, stream};
use http_default::{AsyncWebSocketStream, WebSocketStream};
pub use iroha_config::client_api::{
    ConfidentialGas as ConfidentialGasDTO, ConfigGetDTO, ConfigUpdateDTO, Logger as LoggerDTO,
};
use iroha_config::parameters::actual::SorafsRolloutPhase;
use iroha_crypto::{Algorithm, Hash, Signature};
use iroha_data_model::{
    DATA_MODEL_VERSION, ValidationFail,
    alias::AliasIndex,
    alias_setup::{
        AccountAliasName, AliasAssetTotalV1, AliasAutoRenewPlanRequestV1, AliasFramedInstructionV1,
        AliasIntentV1, AliasLeaseAcquisitionV1, AliasLeaseRenewPlanRequestV1,
        AliasLifecycleOperationV1, AliasLifecyclePlanDispositionV1,
        AliasLifecycleTransactionPlanBodyV1, AliasLifecycleTransactionPlanV1, AliasPlanAnchorV1,
        AliasPlanDispositionV1, AliasPlanResourceV1, AliasQuoteGuardV1, AliasSetupPlanRequestV1,
        AliasSetupReportV1, AliasTransactionPlanBodyV1, AliasTransactionPlanV1,
    },
    block::consensus::{
        EvidenceRecord, SumeragiDiagnosticsStatus, SumeragiQcEntry, SumeragiQcSnapshot,
    },
    block::consensus_v2::SumeragiV2Status,
    da::{
        commitment::{DaCommitmentProof, DaProofPolicyBundle},
        ingest::{DaIngestReceipt, DaIngestRequest},
        pin_intent::DaPinIntentProof,
        types::{BlobDigest, ExtraMetadata},
    },
    nexus::{
        AssetPermissionManifest, FeeSponsorProgramId, LaneLifecycleParameterV1, LaneLifecyclePlan,
        LaneLifecycleStatusV1, UniversalAccountId,
    },
    privacy::PrivacyCapabilitySnapshotV1,
};
use iroha_logger::prelude::*;
use iroha_primitives::numeric::{Numeric, Quantity};
pub use iroha_telemetry::metrics::{Status, TxGossipSnapshot, Uptime};
pub use iroha_torii_shared::sorafs_hedging_billing_api::BillingAcknowledgementProofV1 as SorafsBillingAcknowledgementProof;
pub use iroha_torii_shared::validation_fee_api::{
    VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES, VALIDATION_FEE_POLICY_PROOF_VERSION_V1,
    VALIDATION_FEE_PROPOSAL_API_VERSION_V1, ValidationFeeCurrentPolicyProofRequestV1,
    ValidationFeeCurrentPolicyProofV1, ValidationFeePlainBallotDirectionV1,
    ValidationFeePlainBallotDraftRequestV1, ValidationFeePlainBallotDraftResponseV1,
    ValidationFeeProposalDetailV1, ValidationFeeProposalDraftPayloadV1,
    ValidationFeeProposalDraftRequestV1, ValidationFeeProposalDraftResponseV1,
    ValidationFeeProposalInstructionDraftV1, ValidationFeeProposalListV1,
    ValidationFeeProposalRecordV1, ValidationFeeVerifiedPolicyProjectionV1,
};
use iroha_torii_shared::{
    AccountReadResponse, ErrorEnvelope, FeeQuoteRequest, FeeQuoteResponse,
    FeeSponsorProgramByIdRequest, NORITO_V1_WEBSOCKET_SUBPROTOCOL,
    PipelineTransactionStatusResponse, TriggerCompletionListResponse,
    offline_api::{
        OfflineOperationKind, OfflineOperationReference, OfflineOperationResult,
        OfflineOperationState, OfflineOperationStatus, OfflineReadiness, OfflineRedeemRequest,
        OfflineTopUpRequest,
    },
    uri as torii_uri,
};
use iroha_version::codec::{DecodeVersioned, EncodeVersioned};
use norito::{
    decode_from_bytes,
    derive::{JsonDeserialize, JsonSerialize},
    json::{Map as JsonMap, Value as JsonValue},
    to_bytes,
};
use sha2::{Digest as _, Sha256};
use sorafs_manifest::{
    alias_cache::{decode_alias_proof, unix_now_secs},
    pdp::PdpCommitmentV1,
    repair::RepairTicketId,
};
use sorafs_orchestrator::{
    AnonymityPolicy, OrchestratorConfig, PolicyOverride, RolloutPhase, TransportPolicy,
    WriteModeHint, fetch_via_gateway as orchestrator_fetch_via_gateway,
    prelude::{
        CarBuildPlan, FetchSession as SorafsFetchOutcome,
        GatewayFetchConfig as SorafsGatewayFetchConfig,
        GatewayProviderInput as SorafsGatewayProviderInput, GuardSet, RelayDirectory,
    },
};
use thiserror::Error;
use url::Url;

use self::{blocks_api::AsyncBlockStream, events_api::AsyncEventStream};
pub use crate::query::QueryError;
use crate::{
    config::Config,
    crypto::{HashOf, KeyPair},
    da::{
        DaCommitmentListRequest, DaCommitmentListResponse, DaCommitmentProofRequest,
        DaCommitmentProofResponse, DaCommitmentVerifyResponse, DaIngestParams, DaManifestBundle,
        DaManifestPersistedPaths, DaPinIntentListRequest, DaPinIntentListResponse,
        DaPinIntentQueryRequest, DaPinIntentVerifyResponse, DaProofArtifactMetadata, DaProofConfig,
        PDP_COMMITMENT_HEADER, build_car_plan_from_manifest, build_da_request,
        decode_pdp_commitment_header, generate_da_proof_artifact, generate_da_proof_summary,
    },
    data_model::{
        ChainId,
        block::SignedBlock,
        consensus::Qc,
        events::pipeline::{
            BlockEventFilter, BlockStatus, PipelineEventBox, PipelineEventFilterBox,
            TransactionEventFilter, TransactionStatus,
        },
        prelude::*,
        transaction::{
            TransactionBuilder, TransactionEntrypoint, error::TransactionRejectionReason,
        },
    },
    http::{Method as HttpMethod, RequestBuilder, Response, StatusCode},
    http_default::{self, DefaultRequest, DefaultRequestBuilder, WebSocketError, WebSocketMessage},
    nexus::{CrossLaneTransferProof, verify_lane_relay_envelopes},
    subscriptions::{
        SubscriptionActionRequest, SubscriptionActionResponse, SubscriptionCreateRequest,
        SubscriptionCreateResponse, SubscriptionGetResponse, SubscriptionListParams,
        SubscriptionListResponse, SubscriptionPlanCreateRequest, SubscriptionPlanCreateResponse,
        SubscriptionPlanListParams, SubscriptionPlanListResponse, SubscriptionUsageRequest,
    },
};
// (No query imports needed here)

const APPLICATION_JSON: &str = "application/json";
const PRIVACY_CAPABILITIES_RESPONSE_MAX_BYTES: usize = 256 * 1024;
const SCCP_CAPABILITIES_RESPONSE_MAX_BYTES: usize = 64 * 1024;
const SCCP_RECENT_RESPONSE_MAX_BYTES: usize = 8 * 1024 * 1024;
const SCCP_JSON_RESPONSE_MAX_BYTES: usize = 64 * 1024 * 1024;
const VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES: usize = 4 * 1024 * 1024;
const VALIDATION_FEE_PROOF_RESPONSE_MAX_BYTES: usize =
    iroha_torii_shared::validation_fee_api::VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES;
const CONTRACT_CODE_ARTIFACT_MAX_BYTES: usize = 16 * 1024 * 1024;
const CONTRACT_CODE_ARTIFACT_BASE64_MAX_BYTES: usize =
    CONTRACT_CODE_ARTIFACT_MAX_BYTES.div_ceil(3) * 4;
const CONTRACT_CODE_ARTIFACT_RESPONSE_MAX_BYTES: usize =
    CONTRACT_CODE_ARTIFACT_BASE64_MAX_BYTES + 128;
const ZK_VK_DRAFT_MAX_TRANSACTION_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES: usize =
    iroha_sccp::SCCP_TAIRA_MAX_ENCODED_PROOF_BYTES_V1;
const SCCP_DESTINATION_NORITO_RESPONSE_MAX_BYTES: usize =
    iroha_sccp::SCCP_GROTH16_BN254_MAX_ENCODED_ARTIFACT_BYTES_V1;
const ACCEPT_NORITO_PREFERRED: &str = "application/x-norito, application/json;q=0.8";
const ACCEPT_JSON_PREFERRED: &str = "application/json, application/x-norito;q=0.8";
const SORAFS_MODERATION_TRANSACTION_TTL: Duration = Duration::from_millis(5 * 60 * 1_000);
const HEADER_ACCOUNT: &str = "x-iroha-account";
const HEADER_SIGNATURE: &str = "x-iroha-signature";
const HEADER_TIMESTAMP_MS: &str = "x-iroha-timestamp-ms";
const HEADER_NONCE: &str = "x-iroha-nonce";
const HEADER_SORA_CLIENT: &str = "x-sorafs-client";
const HEADER_SORA_NONCE: &str = "x-sorafs-nonce";
const HEADER_OPERATOR_PUBLIC_KEY: &str = "x-iroha-operator-public-key";
const HEADER_OPERATOR_TIMESTAMP_MS: &str = "x-iroha-operator-timestamp-ms";
const HEADER_OPERATOR_NONCE: &str = "x-iroha-operator-nonce";
const HEADER_OPERATOR_SIGNATURE: &str = "x-iroha-operator-signature";
pub(crate) const APPLICATION_NORITO: &str = "application/x-norito";

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
struct ContractCodeBytesResponse {
    code_b64: String,
}

/// Preferred response wire format for Torii endpoints that support negotiation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WireFormatPreference {
    /// Prefer canonical Norito responses and accept JSON fallback.
    #[default]
    NoritoPreferred,
    /// Prefer JSON responses and accept Norito fallback.
    JsonPreferred,
    /// Accept only Norito responses.
    NoritoOnly,
    /// Accept only JSON responses.
    JsonOnly,
}

impl WireFormatPreference {
    pub(crate) fn accept_header(self) -> &'static str {
        match self {
            Self::NoritoPreferred => ACCEPT_NORITO_PREFERRED,
            Self::JsonPreferred => ACCEPT_JSON_PREFERRED,
            Self::NoritoOnly => APPLICATION_NORITO,
            Self::JsonOnly => APPLICATION_JSON,
        }
    }
}

fn apply_fee_quote_intent(
    payload: &mut TransactionPayload,
    recommended_intent: FeePaymentIntent,
) -> Result<()> {
    if !payload
        .fee_payment
        .has_same_payer_and_gas_bound(&recommended_intent)
    {
        return Err(eyre!(
            "fee quote changed the selected payer, sponsor-program revision, or gas bound"
        ));
    }
    payload.fee_payment = recommended_intent;
    Ok(())
}

fn alias_setup_dependency_rank(intent: &AliasIntentV1) -> u8 {
    match intent {
        AliasIntentV1::Dataspace(_) => 0,
        AliasIntentV1::Domain(_) => 1,
        AliasIntentV1::AccountAlias(_) => 2,
    }
}

/// Decode and verify every exact instruction frame in an alias setup plan.
///
/// This verifies the domain-separated plan-body hash, rejects blocker/conflict
/// plans, requires the setup-only instruction surface, and proves that each
/// framed instruction survives a registry decode/re-encode without changing
/// either its stable wire identifier or bytes.  Resource-to-instruction indexes
/// are also checked so a plan cannot hide an extra executable instruction.
///
/// # Errors
///
/// Returns an error when the plan version or hash is invalid, the plan is not
/// executable, a frame is unknown or non-canonical, or its resource mapping is
/// incomplete or inconsistent.
#[expect(
    clippy::too_many_lines,
    reason = "the ordered setup-plan verifier keeps every first-error check in protocol order"
)]
pub fn decode_and_verify_alias_setup_plan(
    plan: &AliasTransactionPlanV1,
) -> Result<Vec<InstructionBox>> {
    if plan.body.version != AliasTransactionPlanBodyV1::VERSION {
        return Err(eyre!(
            "unsupported alias setup plan version {}; expected {}",
            plan.body.version,
            AliasTransactionPlanBodyV1::VERSION,
        ));
    }
    let mut canonical_body = plan.body.clone();
    canonical_body.canonicalize_unordered_fields();
    if canonical_body != plan.body {
        return Err(eyre!(
            "alias setup plan totals and diagnostics are not canonically ordered"
        ));
    }
    if !plan.verify_hash() {
        return Err(eyre!(
            "alias setup plan hash does not match its canonical body"
        ));
    }
    if !plan.body.blockers.is_empty() {
        return Err(eyre!(
            "alias setup plan contains {} blocker(s) and is not executable",
            plan.body.blockers.len(),
        ));
    }
    if plan
        .body
        .resources
        .iter()
        .any(|resource| resource.disposition == AliasPlanDispositionV1::Conflict)
    {
        return Err(eyre!(
            "alias setup plan contains a conflicting resource and is not executable"
        ));
    }
    if plan.body.resources.is_empty() {
        return Err(eyre!(
            "alias setup plan must contain at least one resource and EnsureAlias instruction"
        ));
    }
    if plan.body.instructions.len() != plan.body.resources.len() {
        return Err(eyre!(
            "alias setup plan must contain exactly one EnsureAlias instruction per resource"
        ));
    }

    let mut instructions = Vec::with_capacity(plan.body.instructions.len());
    for (index, frame) in plan.body.instructions.iter().enumerate() {
        if frame.wire_id != iroha_data_model::isi::alias_setup::EnsureAlias::WIRE_ID {
            return Err(eyre!(
                "alias setup instruction {index} uses disallowed wire id `{}`",
                frame.wire_id,
            ));
        }
        let instruction = iroha_data_model::isi::decode_instruction_from_pair(
            &frame.wire_id,
            &frame.framed_payload,
        )
        .wrap_err_with(|| format!("decode alias setup instruction frame {index}"))?;
        let (wire_id, reencoded) = iroha_data_model::isi::framed_instruction_payload(&instruction)
            .ok_or_else(|| eyre!("alias setup instruction {index} is not registered"))?;
        if wire_id != frame.wire_id || reencoded != frame.framed_payload {
            return Err(eyre!(
                "alias setup instruction {index} is not canonically framed"
            ));
        }
        instructions.push(instruction);
    }

    let mut referenced = vec![false; instructions.len()];
    let mut previous_instruction_index = None;
    let mut previous_resource_rank = None;
    let mut quote_totals = BTreeMap::new();
    let mut quoted_valid_until_ms = u64::MAX;
    for (resource_index, resource) in plan.body.resources.iter().enumerate() {
        let resource_rank = alias_setup_dependency_rank(&resource.intent);
        if previous_resource_rank.is_some_and(|previous| resource_rank < previous) {
            return Err(eyre!(
                "alias setup resources are not in dataspace/domain/account dependency order"
            ));
        }
        previous_resource_rank = Some(resource_rank);
        let instruction_index = resource.instruction_index.ok_or_else(|| {
            eyre!(
                "alias setup resource {resource_index} has no EnsureAlias instruction for apply-time revalidation"
            )
        })?;
        let instruction_index = usize::try_from(instruction_index)
            .map_err(|_| eyre!("alias setup resource {resource_index} index is out of range"))?;
        let Some(instruction) = instructions.get(instruction_index) else {
            return Err(eyre!(
                "alias setup resource {resource_index} references missing instruction {instruction_index}"
            ));
        };
        if previous_instruction_index.is_some_and(|previous| instruction_index <= previous) {
            return Err(eyre!(
                "alias setup resource instruction indexes are not strictly ordered"
            ));
        }
        previous_instruction_index = Some(instruction_index);
        if referenced[instruction_index] {
            return Err(eyre!(
                "alias setup instruction {instruction_index} is referenced more than once"
            ));
        }
        referenced[instruction_index] = true;
        let ensure = instruction
            .as_any()
            .downcast_ref::<iroha_data_model::isi::alias_setup::EnsureAlias>()
            .ok_or_else(|| {
                eyre!("alias setup instruction {instruction_index} is not EnsureAlias")
            })?;
        if ensure.intent != resource.intent {
            return Err(eyre!(
                "alias setup resource {resource_index} does not match instruction {instruction_index}"
            ));
        }
        match (&resource.quote, resource.disposition) {
            (Some(quote), AliasPlanDispositionV1::Create) => {
                if quote.target != resource.intent.target() {
                    return Err(eyre!(
                        "alias setup resource {resource_index} quote targets a different resource"
                    ));
                }
                if quote.guard != ensure.quote_guard {
                    return Err(eyre!(
                        "alias setup resource {resource_index} quote guard does not match its instruction"
                    ));
                }
                if quote.exact_amount > quote.guard.max_amount {
                    return Err(eyre!(
                        "alias setup resource {resource_index} exact quote exceeds its authorized cap"
                    ));
                }
                let current = quote_totals
                    .get(&quote.guard.expected_payment_asset)
                    .cloned()
                    .unwrap_or_else(Quantity::zero);
                let total = current
                    .try_add(&quote.exact_amount)
                    .wrap_err("alias setup quoted total overflow")?;
                quote_totals.insert(quote.guard.expected_payment_asset.clone(), total);
                quoted_valid_until_ms = quoted_valid_until_ms.min(quote.guard.valid_until_ms);
            }
            (None, AliasPlanDispositionV1::Create) => {
                return Err(eyre!(
                    "alias setup create resource {resource_index} is missing its exact quote"
                ));
            }
            (Some(_), _) => {
                return Err(eyre!(
                    "alias setup non-create resource {resource_index} must not carry an acquisition quote"
                ));
            }
            (None, _) => {}
        }
    }
    if let Some(unreferenced) = referenced.iter().position(|is_referenced| !is_referenced) {
        return Err(eyre!(
            "alias setup instruction {unreferenced} is not referenced by a resource"
        ));
    }
    let calculated_totals: Vec<_> = quote_totals
        .into_iter()
        .map(|(payment_asset, amount)| AliasAssetTotalV1 {
            payment_asset,
            amount,
        })
        .collect();
    if calculated_totals != plan.body.totals_by_asset {
        return Err(eyre!(
            "alias setup plan totals do not match its exact resource quotes"
        ));
    }
    if plan.body.valid_until_ms == 0 || plan.body.valid_until_ms == u64::MAX {
        return Err(eyre!(
            "alias setup plan must carry a finite, nonzero deadline"
        ));
    }
    if plan.body.valid_until_ms > quoted_valid_until_ms {
        return Err(eyre!(
            "alias setup plan deadline exceeds an exact resource quote guard"
        ));
    }

    Ok(instructions)
}

/// Verify that an alias setup plan is the complete canonical result for one request.
///
/// This extends [`decode_and_verify_alias_setup_plan`] by sorting the requested
/// `EnsureAlias` instructions with the planner's public dependency order and
/// comparing every acquisition term, quote guard, and resolved intent against
/// the decoded response frames. A partial or substituted response therefore
/// fails before it can be persisted or signed.
///
/// # Errors
///
/// Returns an error when the request version is unsupported, targets are
/// duplicated, the plan itself is invalid, or the plan is not an exact complete
/// rendering of the request.
pub fn decode_and_verify_alias_setup_plan_for_request(
    request: &AliasSetupPlanRequestV1,
    plan: &AliasTransactionPlanV1,
) -> Result<Vec<InstructionBox>> {
    if request.schema_version != AliasSetupPlanRequestV1::VERSION {
        return Err(eyre!(
            "unsupported alias setup request version {}; expected {}",
            request.schema_version,
            AliasSetupPlanRequestV1::VERSION,
        ));
    }
    if request.intents.is_empty() {
        return Err(eyre!(
            "alias setup request must contain at least one EnsureAlias intent"
        ));
    }

    let mut expected = request.intents.clone();
    expected.sort_by(|left, right| {
        alias_setup_dependency_rank(&left.intent)
            .cmp(&alias_setup_dependency_rank(&right.intent))
            .then_with(|| left.intent.target().cmp(&right.intent.target()))
    });
    if expected
        .windows(2)
        .any(|pair| pair[0].intent.target() == pair[1].intent.target())
    {
        return Err(eyre!(
            "alias setup request contains more than one intent for the same resource"
        ));
    }

    let instructions = decode_and_verify_alias_setup_plan(plan)?;
    if instructions.len() != expected.len() {
        return Err(eyre!(
            "alias setup plan is partial: request contains {} resources but plan contains {}",
            expected.len(),
            instructions.len(),
        ));
    }
    for (index, (expected, actual)) in expected.iter().zip(&instructions).enumerate() {
        let actual = actual
            .as_any()
            .downcast_ref::<iroha_data_model::isi::alias_setup::EnsureAlias>()
            .ok_or_else(|| eyre!("alias setup instruction {index} is not EnsureAlias"))?;
        if actual != expected {
            return Err(eyre!(
                "alias setup instruction {index} does not exactly match the signed planning request"
            ));
        }
    }
    Ok(instructions)
}

/// Decode and verify the exact instruction committed by an alias lifecycle plan.
///
/// This validates the domain-separated plan hash, canonical set ordering, the
/// operation-specific wire identifier and decode/re-encode identity, renewal
/// quote/cap/totals/deadline consistency, and no-op shape. No transaction is
/// created or submitted.
///
/// # Errors
///
/// Returns an error when the plan is malformed, non-canonical, blocked,
/// internally inconsistent, or carries a substituted lifecycle instruction.
#[expect(
    clippy::too_many_lines,
    reason = "the lifecycle verifier keeps its ordered V1 framing and quote checks together"
)]
pub fn decode_and_verify_alias_lifecycle_plan(
    plan: &AliasLifecycleTransactionPlanV1,
) -> Result<Option<InstructionBox>> {
    if plan.body.version != AliasLifecycleTransactionPlanBodyV1::VERSION {
        return Err(eyre!(
            "unsupported alias lifecycle plan version {}; expected {}",
            plan.body.version,
            AliasLifecycleTransactionPlanBodyV1::VERSION,
        ));
    }
    let mut canonical_body = plan.body.clone();
    canonical_body.canonicalize_unordered_fields();
    if canonical_body != plan.body {
        return Err(eyre!(
            "alias lifecycle plan totals and diagnostics are not canonically ordered"
        ));
    }
    if !plan.verify_hash() {
        return Err(eyre!(
            "alias lifecycle plan hash does not match its canonical body"
        ));
    }
    if !plan.body.blockers.is_empty() {
        return Err(eyre!(
            "alias lifecycle plan contains {} blocker(s) and is not executable",
            plan.body.blockers.len(),
        ));
    }

    if plan.body.disposition == AliasLifecyclePlanDispositionV1::NoOp {
        if !matches!(
            &plan.body.operation,
            AliasLifecycleOperationV1::ConfigureAutoRenew(_)
        ) {
            return Err(eyre!(
                "only an exact auto-renew configuration may produce a lifecycle no-op"
            ));
        }
        if plan.body.instruction.is_some()
            || plan.body.quote.is_some()
            || !plan.body.totals_by_asset.is_empty()
        {
            return Err(eyre!(
                "alias lifecycle no-op must not carry an instruction, quote, or charge"
            ));
        }
        return Ok(None);
    }

    let frame = plan
        .body
        .instruction
        .as_ref()
        .ok_or_else(|| eyre!("alias lifecycle apply plan is missing its exact instruction"))?;
    let expected_wire_id = match &plan.body.operation {
        AliasLifecycleOperationV1::RenewLease(_) => {
            iroha_data_model::isi::alias_setup::RenewAliasLease::WIRE_ID
        }
        AliasLifecycleOperationV1::ConfigureAutoRenew(_) => {
            iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew::WIRE_ID
        }
    };
    if frame.wire_id != expected_wire_id {
        return Err(eyre!(
            "alias lifecycle instruction uses wire id `{}`; expected `{expected_wire_id}`",
            frame.wire_id,
        ));
    }
    let instruction =
        iroha_data_model::isi::decode_instruction_from_pair(&frame.wire_id, &frame.framed_payload)
            .wrap_err("decode alias lifecycle instruction frame")?;
    let (wire_id, reencoded) = iroha_data_model::isi::framed_instruction_payload(&instruction)
        .ok_or_else(|| eyre!("alias lifecycle instruction is not registered"))?;
    if wire_id != frame.wire_id || reencoded != frame.framed_payload {
        return Err(eyre!(
            "alias lifecycle instruction is not canonically framed"
        ));
    }

    match &plan.body.operation {
        AliasLifecycleOperationV1::RenewLease(expected) => {
            let actual = instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::alias_setup::RenewAliasLease>()
                .ok_or_else(|| eyre!("alias lifecycle instruction is not RenewAliasLease"))?;
            if actual != expected {
                return Err(eyre!(
                    "alias lifecycle renewal instruction differs from the committed operation"
                ));
            }
            let quote = plan
                .body
                .quote
                .as_ref()
                .ok_or_else(|| eyre!("alias lifecycle renewal is missing its exact quote"))?;
            let quote_guard_matches_operation = quote.guard == expected.quote_guard;
            if quote.target != expected.target
                || !quote_guard_matches_operation
                || quote.expires_at_ms != expected.target_expiry_ms
            {
                return Err(eyre!(
                    "alias lifecycle renewal quote does not match its exact operation"
                ));
            }
            if quote.exact_amount > quote.guard.max_amount {
                return Err(eyre!(
                    "alias lifecycle renewal exact quote exceeds its authorized cap"
                ));
            }
            let expected_totals = vec![AliasAssetTotalV1 {
                payment_asset: quote.guard.expected_payment_asset.clone(),
                amount: quote.exact_amount.clone(),
            }];
            if plan.body.totals_by_asset != expected_totals {
                return Err(eyre!(
                    "alias lifecycle renewal total does not match its exact quote"
                ));
            }
            if plan.body.valid_until_ms != quote.guard.valid_until_ms {
                return Err(eyre!(
                    "alias lifecycle renewal deadline does not match its quote guard"
                ));
            }
        }
        AliasLifecycleOperationV1::ConfigureAutoRenew(expected) => {
            let actual = instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew>()
                .ok_or_else(|| {
                    eyre!("alias lifecycle instruction is not ConfigureAliasAutoRenew")
                })?;
            if actual != expected {
                return Err(eyre!(
                    "alias lifecycle auto-renew instruction differs from the committed operation"
                ));
            }
            if plan.body.quote.is_some() || !plan.body.totals_by_asset.is_empty() {
                return Err(eyre!(
                    "auto-renew configuration plan must not carry a lease quote or charge"
                ));
            }
        }
    }

    Ok(Some(instruction))
}

/// Verify a lifecycle plan against its exact signed renewal request.
///
/// # Errors
///
/// Returns an error for an unsupported request version or any substituted
/// operation, in addition to all errors from
/// [`decode_and_verify_alias_lifecycle_plan`].
pub fn decode_and_verify_alias_renewal_plan_for_request(
    request: &AliasLeaseRenewPlanRequestV1,
    plan: &AliasLifecycleTransactionPlanV1,
) -> Result<InstructionBox> {
    if request.schema_version != AliasLeaseRenewPlanRequestV1::VERSION {
        return Err(eyre!(
            "unsupported alias renewal request version {}; expected {}",
            request.schema_version,
            AliasLeaseRenewPlanRequestV1::VERSION,
        ));
    }
    if plan.body.operation != AliasLifecycleOperationV1::RenewLease(request.renewal.clone()) {
        return Err(eyre!(
            "alias lifecycle plan does not match the signed renewal request"
        ));
    }
    decode_and_verify_alias_lifecycle_plan(plan)?
        .ok_or_else(|| eyre!("alias lease renewal cannot be a no-op plan"))
}

/// Verify a lifecycle plan against its exact signed auto-renew request.
///
/// # Errors
///
/// Returns an error for an unsupported request version or any substituted
/// operation, in addition to all errors from
/// [`decode_and_verify_alias_lifecycle_plan`].
pub fn decode_and_verify_alias_auto_renew_plan_for_request(
    request: &AliasAutoRenewPlanRequestV1,
    plan: &AliasLifecycleTransactionPlanV1,
) -> Result<Option<InstructionBox>> {
    if request.schema_version != AliasAutoRenewPlanRequestV1::VERSION {
        return Err(eyre!(
            "unsupported alias auto-renew request version {}; expected {}",
            request.schema_version,
            AliasAutoRenewPlanRequestV1::VERSION,
        ));
    }
    if plan.body.operation
        != AliasLifecycleOperationV1::ConfigureAutoRenew(request.configuration.clone())
    {
        return Err(eyre!(
            "alias lifecycle plan does not match the signed auto-renew request"
        ));
    }
    decode_and_verify_alias_lifecycle_plan(plan)
}

// Integration scenarios involving DA/RBC can legitimately spend a few seconds
// in the mempool before proposal assembly starts; keep the queue grace period
// generous enough to avoid spurious timeouts.

const ACCOUNT_ONBOARDING_RECEIPT_HASH_DOMAIN_V1: &[u8] =
    b"iroha:account-onboarding-plan-receipt:v1\0";

/// Secret-free intent accepted by the sponsored account-onboarding planner.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::Encode,
    norito::derive::Decode,
)]
#[norito(deny_unknown_fields)]
pub struct AccountOnboardingPlanRequestV1 {
    /// Request layout version. The only supported value is `1`.
    pub version: u8,
    /// Catalog-free account alias such as `merchant@banka.paynet`.
    pub alias: String,
    /// Canonical domainless account identifier to create or repair.
    pub account_id: String,
    /// Optional unscoped permission names selected from the server allowlist.
    #[norito(default)]
    pub permissions: Vec<String>,
}

impl AccountOnboardingPlanRequestV1 {
    /// Current planner request layout version.
    pub const VERSION: u8 = 1;

    /// Construct a canonical, secret-free sponsored onboarding intent.
    ///
    /// # Errors
    /// Returns an error if the alias or account identifier is not canonical, or
    /// if a permission name is empty or malformed.
    pub fn try_new(
        alias: impl Into<String>,
        account_id: &AccountId,
        permissions: impl IntoIterator<Item = String>,
    ) -> Result<Self> {
        Self {
            version: Self::VERSION,
            alias: alias.into(),
            account_id: account_id.to_string(),
            permissions: permissions.into_iter().collect(),
        }
        .canonicalized()
    }

    fn canonicalized(&self) -> Result<Self> {
        if self.version != Self::VERSION {
            return Err(eyre!(
                "unsupported account onboarding request version {}; expected {}",
                self.version,
                Self::VERSION,
            ));
        }
        let alias = self
            .alias
            .parse::<AccountAliasName>()
            .map_err(|error| eyre!("invalid account onboarding alias: {error}"))?
            .to_string();
        ensure_canonical_i105_account_id(&self.account_id, "account_id")?;
        let parsed_account = AccountId::parse_encoded(&self.account_id)
            .map_err(|error| eyre!("invalid canonical account_id: {error}"))?
            .into_account_id();
        let account_id = parsed_account.to_string();
        if account_id != self.account_id {
            return Err(eyre!(
                "account_id must use the canonical domainless representation"
            ));
        }

        let mut permissions = Vec::with_capacity(self.permissions.len());
        for permission in &self.permissions {
            let canonical = permission.trim();
            if canonical.is_empty() {
                return Err(eyre!(
                    "account onboarding permission name must not be empty"
                ));
            }
            canonical
                .parse::<Name>()
                .map_err(|error| eyre!("invalid account onboarding permission name: {error}"))?;
            permissions.push(canonical.to_owned());
        }
        permissions.sort();
        permissions.dedup();
        Ok(Self {
            version: Self::VERSION,
            alias,
            account_id,
            permissions,
        })
    }
}

/// Canonical body committed by a stateless sponsored-onboarding receipt.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::Encode,
    norito::derive::Decode,
)]
#[norito(deny_unknown_fields)]
pub struct AccountOnboardingPlanBodyV1 {
    /// Receipt body layout version. The only supported value is `1`.
    pub version: u8,
    /// Canonical request embedded for stateless apply-time revalidation.
    pub request: AccountOnboardingPlanRequestV1,
    /// Configured Torii authority and transaction payer.
    pub authority: AccountId,
    /// Chain to which this receipt is bound.
    pub chain_id: ChainId,
    /// Committed world-state anchor used during planning.
    pub anchor: AliasPlanAnchorV1,
    /// Canonical account-alias resource and live-state classification.
    pub resource: AliasPlanResourceV1,
    /// Lease terms used only if the alias remains absent at apply time.
    pub acquisition: AliasLeaseAcquisitionV1,
    /// Policy, asset, cap, and deadline bounds revalidated at apply time.
    pub quote_guard: AliasQuoteGuardV1,
    /// Exact framed instructions for the one server-signed transaction.
    pub instructions: Vec<AliasFramedInstructionV1>,
    /// Optional native auto-renew follow-up that the owner must sign locally.
    #[norito(default)]
    pub owner_auto_renew_instruction: Option<AliasFramedInstructionV1>,
    /// Last block timestamp at which this receipt may be applied.
    pub valid_until_ms: u64,
}

impl AccountOnboardingPlanBodyV1 {
    /// Current canonical receipt body layout version.
    pub const VERSION: u8 = 1;

    /// Compute the domain-separated hash signed by the onboarding authority.
    #[must_use]
    pub fn canonical_hash(&self) -> Hash {
        use norito::codec::Encode as _;

        let encoded = self.encode();
        Hash::new_from_chunks(&[
            ACCOUNT_ONBOARDING_RECEIPT_HASH_DOMAIN_V1,
            encoded.as_slice(),
        ])
    }
}

/// Stateless signed receipt returned by sponsored account-onboarding planning.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::Encode,
    norito::derive::Decode,
)]
#[norito(deny_unknown_fields)]
pub struct AccountOnboardingPlanReceiptV1 {
    /// Canonical receipt body.
    pub body: AccountOnboardingPlanBodyV1,
    /// Domain-separated hash of [`Self::body`].
    pub plan_hash: Hash,
    /// Onboarding-authority signature over [`Self::plan_hash`].
    pub signature: Signature,
}

impl AccountOnboardingPlanReceiptV1 {
    /// Verify the body hash and configured-authority signature.
    #[must_use]
    pub fn verify(&self) -> bool {
        self.plan_hash == self.body.canonical_hash()
            && self
                .body
                .authority
                .try_signatory()
                .is_some_and(|signatory| {
                    self.signature
                        .verify(signatory, self.plan_hash.as_ref())
                        .is_ok()
                })
    }
}

/// Verify a sponsored onboarding receipt against the exact secret-free request.
///
/// The receipt hash and signature, normalized request, resource disposition,
/// lease quote guard, and every framed instruction are checked locally. The
/// returned instructions are diagnostic only: sponsored apply must submit the
/// exact receipt to Torii and must never sign these instructions with a client
/// key.
///
/// # Errors
/// Returns an error if the receipt is stale, substituted, conflicting, or not
/// canonically framed.
#[expect(
    clippy::too_many_lines,
    reason = "the onboarding verifier preserves the receipt's ordered fail-closed checks"
)]
pub fn decode_and_verify_account_onboarding_plan_for_request(
    request: &AccountOnboardingPlanRequestV1,
    receipt: &AccountOnboardingPlanReceiptV1,
) -> Result<Vec<InstructionBox>> {
    let canonical_request = request.canonicalized()?;
    if receipt.body.version != AccountOnboardingPlanBodyV1::VERSION {
        return Err(eyre!(
            "unsupported account onboarding receipt version {}; expected {}",
            receipt.body.version,
            AccountOnboardingPlanBodyV1::VERSION,
        ));
    }
    if receipt.body.request != canonical_request {
        return Err(eyre!(
            "account onboarding receipt does not match the exact normalized request"
        ));
    }
    if !receipt.verify() {
        return Err(eyre!(
            "account onboarding receipt hash or authority signature is invalid"
        ));
    }
    if receipt.body.resource.disposition == AliasPlanDispositionV1::Conflict {
        return Err(eyre!(
            "account onboarding receipt contains a conflicting resource"
        ));
    }
    let AliasIntentV1::AccountAlias(intent) = &receipt.body.resource.intent else {
        return Err(eyre!(
            "account onboarding receipt resource is not an account alias"
        ));
    };
    if intent.alias.canonical_text() != canonical_request.alias
        || intent.target_account.to_string() != canonical_request.account_id
        || intent.provision != iroha_data_model::alias_setup::AccountProvisionV1::Create
        || intent.role != iroha_data_model::alias_setup::AccountAliasRoleV1::Primary
    {
        return Err(eyre!(
            "account onboarding receipt resource differs from the requested account and alias"
        ));
    }
    if receipt.body.quote_guard.valid_until_ms != receipt.body.valid_until_ms {
        return Err(eyre!(
            "account onboarding receipt deadline differs from its quote guard"
        ));
    }
    if receipt.body.valid_until_ms == 0 || receipt.body.valid_until_ms == u64::MAX {
        return Err(eyre!(
            "account onboarding receipt must carry a finite, nonzero deadline"
        ));
    }
    match (
        receipt.body.resource.disposition,
        &receipt.body.resource.quote,
    ) {
        (AliasPlanDispositionV1::Create, Some(quote)) => {
            if quote.target != receipt.body.resource.intent.target()
                || quote.guard != receipt.body.quote_guard
                || quote.exact_amount > quote.guard.max_amount
            {
                return Err(eyre!(
                    "account onboarding receipt carries an invalid acquisition quote"
                ));
            }
        }
        (AliasPlanDispositionV1::Create, None) => {
            return Err(eyre!(
                "account onboarding create receipt is missing its exact acquisition quote"
            ));
        }
        (_, Some(_)) => {
            return Err(eyre!(
                "account onboarding no-op or repair receipt must not carry a lease quote"
            ));
        }
        (_, None) => {}
    }

    if receipt.body.instructions.is_empty() {
        if receipt.body.resource.disposition != AliasPlanDispositionV1::NoOp
            || receipt.body.resource.instruction_index.is_some()
        {
            return Err(eyre!(
                "only an exact unchanged onboarding receipt may omit instructions"
            ));
        }
    } else if receipt.body.resource.instruction_index != Some(0) {
        return Err(eyre!(
            "account onboarding executable receipt must reference instruction zero"
        ));
    }

    let mut instructions = Vec::with_capacity(receipt.body.instructions.len());
    for (index, frame) in receipt.body.instructions.iter().enumerate() {
        let instruction = iroha_data_model::isi::decode_instruction_from_pair(
            &frame.wire_id,
            &frame.framed_payload,
        )
        .wrap_err_with(|| format!("decode account onboarding instruction frame {index}"))?;
        let (wire_id, reencoded) = iroha_data_model::isi::framed_instruction_payload(&instruction)
            .ok_or_else(|| eyre!("account onboarding instruction {index} is not registered"))?;
        if wire_id != frame.wire_id || reencoded != frame.framed_payload {
            return Err(eyre!(
                "account onboarding instruction {index} is not canonically framed"
            ));
        }
        instructions.push(instruction);
    }
    if let Some(first) = instructions.first() {
        let ensure = first
            .as_any()
            .downcast_ref::<iroha_data_model::isi::alias_setup::EnsureAlias>()
            .ok_or_else(|| eyre!("account onboarding first instruction is not EnsureAlias"))?;
        if ensure.intent != receipt.body.resource.intent
            || ensure.acquisition != receipt.body.acquisition
            || ensure.quote_guard != receipt.body.quote_guard
        {
            return Err(eyre!(
                "account onboarding EnsureAlias frame differs from the receipt body"
            ));
        }
    }

    if let Some(frame) = &receipt.body.owner_auto_renew_instruction {
        if frame.wire_id != iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew::WIRE_ID {
            return Err(eyre!(
                "account onboarding owner auto-renew frame uses an unexpected wire id"
            ));
        }
        let instruction = iroha_data_model::isi::decode_instruction_from_pair(
            &frame.wire_id,
            &frame.framed_payload,
        )
        .wrap_err("decode account onboarding owner auto-renew frame")?;
        let (wire_id, reencoded) = iroha_data_model::isi::framed_instruction_payload(&instruction)
            .ok_or_else(|| eyre!("account onboarding owner auto-renew frame is not registered"))?;
        if wire_id != frame.wire_id || reencoded != frame.framed_payload {
            return Err(eyre!(
                "account onboarding owner auto-renew frame is not canonical"
            ));
        }
        let configuration = instruction
            .as_any()
            .downcast_ref::<iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew>()
            .ok_or_else(|| {
                eyre!("account onboarding owner auto-renew frame has the wrong instruction type")
            })?;
        if configuration.target != receipt.body.resource.intent.target() {
            return Err(eyre!(
                "account onboarding owner auto-renew frame targets a different alias"
            ));
        }
    }
    Ok(instructions)
}

/// Apply request containing exactly one previously issued onboarding receipt.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::Encode,
    norito::derive::Decode,
)]
#[norito(deny_unknown_fields)]
pub struct AccountOnboardingApplyRequestV1 {
    /// Exact stateless receipt returned by the planning endpoint.
    pub receipt: AccountOnboardingPlanReceiptV1,
}

/// Sponsored onboarding apply result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, norito::derive::Encode, norito::derive::Decode)]
pub enum AccountOnboardingStatusV1 {
    /// One atomic transaction was queued.
    #[codec(index = 0)]
    Queued,
    /// Missing derived or allowlisted ancillary state was queued for repair.
    #[codec(index = 1)]
    Repaired,
    /// Exact desired state already existed; no transaction was queued.
    #[codec(index = 2)]
    Unchanged,
}

/// Result returned after applying a sponsored onboarding receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountOnboardingResponseV1 {
    /// Canonical target account identifier.
    pub account_id: String,
    /// Canonical account alias.
    pub alias: String,
    /// Queued transaction hash, absent for an exact unchanged replay.
    pub tx_hash_hex: Option<String>,
    /// Apply result classification.
    pub status: AccountOnboardingStatusV1,
    /// Live alias disposition observed immediately before apply.
    pub disposition: AliasPlanDispositionV1,
}

/// Canonical account-alias resolution returned by Torii.
///
/// The fields are private so callers cannot construct a response whose textual
/// alias or account spelling differs from its typed value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountAliasResolutionV1 {
    alias: AccountAliasName,
    account_id: AccountId,
    index: Option<AliasIndex>,
    source: Option<String>,
}

impl AccountAliasResolutionV1 {
    /// Construct one invariant-preserving alias resolution.
    ///
    /// # Errors
    /// Returns an error if the alias or source is not canonical.
    pub fn try_new(
        alias: AccountAliasName,
        account_id: AccountId,
        index: Option<AliasIndex>,
        source: Option<String>,
    ) -> Result<Self> {
        ensure_typed_account_alias_is_canonical(&alias, "alias")?;
        let source = canonical_alias_read_source(source, "source")?;
        Ok(Self {
            alias,
            account_id,
            index,
            source,
        })
    }

    /// Return the resolved canonical alias.
    #[must_use]
    pub fn alias(&self) -> &AccountAliasName {
        &self.alias
    }

    /// Return the canonical target account.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// Return the stable alias index when Torii supplied one.
    #[must_use]
    pub fn index(&self) -> Option<AliasIndex> {
        self.index
    }

    /// Return Torii's canonical resolution-source identifier.
    #[must_use]
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

impl norito::json::JsonSerialize for AccountAliasResolutionV1 {
    fn json_serialize(&self, out: &mut String) {
        let wire = AccountAliasResolutionWireV1 {
            alias: self.alias.to_string(),
            account_id: self.account_id.to_string(),
            index: self.index.map(|index| index.0),
            source: self.source.clone(),
        };
        norito::json::JsonSerialize::json_serialize(&wire, out);
    }
}

/// Canonical account-alias binding returned for an exact alias index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountAliasIndexResolutionV1 {
    index: AliasIndex,
    alias: AccountAliasName,
    account_id: AccountId,
    source: Option<String>,
}

impl AccountAliasIndexResolutionV1 {
    /// Construct one invariant-preserving index resolution.
    ///
    /// # Errors
    /// Returns an error if the alias or source is not canonical.
    pub fn try_new(
        index: AliasIndex,
        alias: AccountAliasName,
        account_id: AccountId,
        source: Option<String>,
    ) -> Result<Self> {
        ensure_typed_account_alias_is_canonical(&alias, "alias")?;
        let source = canonical_alias_read_source(source, "source")?;
        Ok(Self {
            index,
            alias,
            account_id,
            source,
        })
    }

    /// Return the exact resolved index.
    #[must_use]
    pub fn index(&self) -> AliasIndex {
        self.index
    }

    /// Return the canonical alias bound to the index.
    #[must_use]
    pub fn alias(&self) -> &AccountAliasName {
        &self.alias
    }

    /// Return the canonical target account.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// Return Torii's canonical resolution-source identifier.
    #[must_use]
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

impl norito::json::JsonSerialize for AccountAliasIndexResolutionV1 {
    fn json_serialize(&self, out: &mut String) {
        let wire = AccountAliasIndexResolutionWireV1 {
            index: self.index.0,
            alias: self.alias.to_string(),
            account_id: self.account_id.to_string(),
            source: self.source.clone(),
        };
        norito::json::JsonSerialize::json_serialize(&wire, out);
    }
}

/// Canonical selector for listing aliases bound to one account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountAliasesByAccountRequestV1 {
    account_id: AccountId,
    dataspace: Option<Name>,
    domain: Option<Name>,
}

impl AccountAliasesByAccountRequestV1 {
    /// Construct a selector and normalize textual scope labels with the same
    /// catalog-free rules as [`AccountAliasName`].
    ///
    /// A domain filter is meaningful only together with its parent dataspace.
    ///
    /// # Errors
    /// Returns an error for an invalid scope label or a domain without a
    /// dataspace.
    pub fn try_new(
        account_id: &AccountId,
        dataspace: Option<&str>,
        domain: Option<&str>,
    ) -> Result<Self> {
        let (dataspace, domain) = match (dataspace, domain) {
            (None, None) => (None, None),
            (None, Some(_)) => {
                return Err(eyre!(
                    "an account-alias domain filter requires a dataspace filter"
                ));
            }
            (Some(dataspace), domain) => {
                let probe = AccountAliasName::try_new("lookup", domain, dataspace)
                    .map_err(|error| eyre!("invalid account-alias list scope: {error}"))?;
                (Some(probe.dataspace), probe.domain)
            }
        };
        Ok(Self {
            account_id: account_id.clone(),
            dataspace,
            domain,
        })
    }

    /// Return the exact target account.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// Return the optional canonical dataspace filter.
    #[must_use]
    pub fn dataspace(&self) -> Option<&Name> {
        self.dataspace.as_ref()
    }

    /// Return the optional exact alias-domain filter.
    #[must_use]
    pub fn domain(&self) -> Option<&Name> {
        self.domain.as_ref()
    }
}

impl norito::json::JsonSerialize for AccountAliasesByAccountRequestV1 {
    fn json_serialize(&self, out: &mut String) {
        let wire = AccountAliasesByAccountRequestWireV1 {
            account_id: self.account_id.to_string(),
            dataspace: self.dataspace.as_ref().map(ToString::to_string),
            domain: self.domain.as_ref().map(ToString::to_string),
        };
        norito::json::JsonSerialize::json_serialize(&wire, out);
    }
}

/// One canonical account-alias row returned by the by-account lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountAliasListItemV1 {
    alias: AccountAliasName,
    is_primary: bool,
}

impl AccountAliasListItemV1 {
    /// Construct one invariant-preserving list row.
    ///
    /// # Errors
    /// Returns an error if the typed alias is not canonical.
    pub fn try_new(alias: AccountAliasName, is_primary: bool) -> Result<Self> {
        ensure_typed_account_alias_is_canonical(&alias, "alias")?;
        Ok(Self { alias, is_primary })
    }

    /// Return the canonical account alias.
    #[must_use]
    pub fn alias(&self) -> &AccountAliasName {
        &self.alias
    }

    /// Return the alias's canonical dataspace label.
    #[must_use]
    pub fn dataspace(&self) -> &Name {
        &self.alias.dataspace
    }

    /// Return the alias's optional exact domain label.
    #[must_use]
    pub fn domain(&self) -> Option<&Name> {
        self.alias.domain.as_ref()
    }

    /// Return whether this is the account's primary alias.
    #[must_use]
    pub fn is_primary(&self) -> bool {
        self.is_primary
    }
}

impl norito::json::JsonSerialize for AccountAliasListItemV1 {
    fn json_serialize(&self, out: &mut String) {
        let wire = AccountAliasListItemWireV1 {
            alias: self.alias.to_string(),
            dataspace: self.alias.dataspace.to_string(),
            domain: self.alias.domain.as_ref().map(ToString::to_string),
            is_primary: self.is_primary,
        };
        norito::json::JsonSerialize::json_serialize(&wire, out);
    }
}

/// Deterministically ordered aliases bound to one exact account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountAliasesByAccountV1 {
    account_id: AccountId,
    items: Vec<AccountAliasListItemV1>,
    source: Option<String>,
}

impl AccountAliasesByAccountV1 {
    /// Construct a canonical response, sorting rows by canonical alias text.
    ///
    /// # Errors
    /// Returns an error for duplicate aliases or a non-canonical source.
    pub fn try_new(
        account_id: AccountId,
        mut items: Vec<AccountAliasListItemV1>,
        source: Option<String>,
    ) -> Result<Self> {
        items.sort_by(|left, right| alias_text_cmp(left.alias(), right.alias()));
        if items
            .windows(2)
            .any(|items| items[0].alias() == items[1].alias())
        {
            return Err(eyre!(
                "account-alias list must not contain duplicate aliases"
            ));
        }
        let source = canonical_alias_read_source(source, "source")?;
        Ok(Self {
            account_id,
            items,
            source,
        })
    }

    /// Return the exact target account.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// Return the exact number of visible rows after filtering.
    #[must_use]
    pub fn total(&self) -> u64 {
        u64::try_from(self.items.len()).expect("alias list length fits in u64")
    }

    /// Return the canonical, deterministically ordered rows.
    #[must_use]
    pub fn items(&self) -> &[AccountAliasListItemV1] {
        &self.items
    }

    /// Return Torii's canonical resolution-source identifier.
    #[must_use]
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

impl norito::json::JsonSerialize for AccountAliasesByAccountV1 {
    fn json_serialize(&self, out: &mut String) {
        let wire = AccountAliasesByAccountWireV1 {
            account_id: self.account_id.to_string(),
            total: self.total(),
            items: self
                .items
                .iter()
                .map(|item| AccountAliasListItemWireV1 {
                    alias: item.alias.to_string(),
                    dataspace: item.alias.dataspace.to_string(),
                    domain: item.alias.domain.as_ref().map(ToString::to_string),
                    is_primary: item.is_primary,
                })
                .collect(),
            source: self.source.clone(),
        };
        norito::json::JsonSerialize::json_serialize(&wire, out);
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasResolveRequestWireV1 {
    alias: String,
}

#[derive(Clone, Copy, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasResolveIndexRequestWireV1 {
    index: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasResolutionWireV1 {
    alias: String,
    account_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    index: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasIndexResolutionWireV1 {
    index: u64,
    alias: String,
    account_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasesByAccountRequestWireV1 {
    account_id: String,
    #[norito(skip_serializing_if = "Option::is_none")]
    dataspace: Option<String>,
    #[norito(skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasListItemWireV1 {
    alias: String,
    dataspace: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    is_primary: bool,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAliasesByAccountWireV1 {
    account_id: String,
    total: u64,
    items: Vec<AccountAliasListItemWireV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountOnboardingResponseWireV1 {
    account_id: String,
    alias: String,
    #[norito(default)]
    tx_hash_hex: Option<String>,
    status: String,
    disposition: AliasPlanDispositionV1,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Selector-explicit request for the Torii multisig authority-spec API.
pub struct MultisigSpecRequest {
    /// Active concrete multisig account id.
    #[norito(default)]
    pub multisig_account_id: Option<iroha_data_model::account::AccountId>,
    /// Stable multisig alias in canonical `name@domain.dataspace` or `name@dataspace` form.
    #[norito(default)]
    pub multisig_account_alias: Option<String>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Exact active multisig authority spec returned by Torii.
pub struct MultisigSpecResponse {
    /// Canonical multisig account id resolved by the server.
    pub resolved_multisig_account_id: iroha_data_model::account::AccountId,
    /// Native multisig authority policy bound to the resolved account.
    pub spec: iroha_executor_data_model::isi::multisig::MultisigSpec,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Fixed SCCP V1 route-registry capacity limits.
pub struct SccpRegistryLimits {
    /// Maximum governed lanes retained by the registry.
    pub max_governed_lanes: u32,
    /// Maximum nonterminal route revisions across all lanes.
    pub max_live_governed_routes: u32,
    /// Maximum nonterminal route revisions in one lane.
    pub max_live_routes_per_lane: u32,
    /// Maximum retained route revisions in one lane, including retired revisions.
    pub max_retained_routes_per_lane: u32,
    /// Maximum retained native trust anchors in one lane.
    pub max_retained_native_trust_anchors_per_lane: u32,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Consensus-critical SCCP proof and verifier-work limits.
pub struct SccpResourceLimits {
    /// Maximum successful outbound SCCP messages committed by one block.
    pub max_outbound_messages_per_block: u32,
    /// Maximum canonical bytes retained for one outbound SCCP payload.
    pub max_outbound_message_payload_bytes: u64,
    /// Maximum payload-bearing outbound messages awaiting destination proof acceptance.
    pub max_pending_outbound_messages: u64,
    /// Maximum canonical outbound payload bytes awaiting destination proof acceptance.
    pub max_pending_outbound_payload_bytes: u64,
    /// Maximum closed SCCP proofs in one transaction.
    pub max_proofs_per_transaction: u32,
    /// Maximum closed SCCP proofs committed in one block.
    pub max_proofs_per_block: u32,
    /// Maximum canonical bytes retained for one closed SCCP proof.
    pub max_proof_bytes_per_proof: u64,
    /// Maximum aggregate SCCP proof bytes in one transaction.
    pub max_proof_bytes_per_transaction: u64,
    /// Maximum aggregate SCCP proof bytes committed in one block.
    pub max_proof_bytes_per_block: u64,
    /// Maximum native-finality continuation headers in one transaction.
    pub max_native_headers_per_transaction: u32,
    /// Maximum native-finality continuation headers committed in one block.
    pub max_native_headers_per_block: u32,
    /// Maximum Ethereum light-client updates in one transaction.
    pub max_ethereum_light_client_updates_per_transaction: u32,
    /// Maximum Ethereum light-client updates committed in one block.
    pub max_ethereum_light_client_updates_per_block: u32,
    /// Maximum framed native-finality header bytes in one transaction.
    pub max_native_header_bytes_per_transaction: u64,
    /// Maximum framed native-finality header bytes committed in one block.
    pub max_native_header_bytes_per_block: u64,
    /// Maximum secp256k1 recoveries in one transaction.
    pub max_secp256k1_recoveries_per_transaction: u32,
    /// Maximum secp256k1 recoveries committed in one block.
    pub max_secp256k1_recoveries_per_block: u32,
    /// Maximum BLS aggregate-signature checks in one transaction.
    pub max_bls_aggregate_checks_per_transaction: u32,
    /// Maximum BLS aggregate-signature checks committed in one block.
    pub max_bls_aggregate_checks_per_block: u32,
    /// Maximum BLS key-validation and signer-contribution work in one transaction.
    pub max_bls_signer_contributions_per_transaction: u32,
    /// Maximum BLS key-validation and signer-contribution work committed in one block.
    pub max_bls_signer_contributions_per_block: u32,
    /// Maximum BN254 pairing-product checks in one transaction.
    pub max_bn254_pairing_checks_per_transaction: u32,
    /// Maximum BN254 pairing-product checks committed in one block.
    pub max_bn254_pairing_checks_per_block: u32,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Public SCCP capability snapshot advertised by the node.
pub struct SccpCapabilities {
    /// Capability schema version. First release is exactly `1`.
    pub version: u8,
    /// Hex-encoded digest of the authoritative typed route registry.
    pub registry_revision: String,
    /// Authoritative typed route-registry endpoint.
    pub registry_path: String,
    /// Finalized SORA message-bundle endpoint template.
    pub message_bundle_path: String,
    /// Query-free state-derived Groth16 request endpoint template.
    pub proof_request_path: String,
    /// Newest-first indexed outbound-message endpoint.
    pub recent_messages_path: String,
    /// Fixed SCCP V1 route-registry capacity limits.
    pub registry_limits: SccpRegistryLimits,
    /// Consensus-critical proof and deterministic verifier-work limits.
    pub resource_limits: SccpResourceLimits,
    /// Closed destination-proof submission endpoint when the application API is enabled.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub proof_submit_path: Option<String>,
    /// Protocol-native inbound proof endpoint when the application API is enabled.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub native_message_submit_path: Option<String>,
}

fn expected_sccp_registry_limits() -> SccpRegistryLimits {
    SccpRegistryLimits {
        max_governed_lanes: u32::try_from(iroha_data_model::bridge::SCCP_V1_MAX_GOVERNED_LANES)
            .expect("SCCP governed-lane limit fits u32"),
        max_live_governed_routes: u32::try_from(
            iroha_data_model::bridge::SCCP_V1_MAX_LIVE_GOVERNED_ROUTES,
        )
        .expect("SCCP global live-route limit fits u32"),
        max_live_routes_per_lane: u32::try_from(
            iroha_data_model::bridge::SCCP_V1_MAX_LIVE_ROUTES_PER_LANE,
        )
        .expect("SCCP lane live-route limit fits u32"),
        max_retained_routes_per_lane: u32::try_from(
            iroha_data_model::bridge::SCCP_V1_MAX_RETAINED_ROUTES_PER_LANE,
        )
        .expect("SCCP retained-route limit fits u32"),
        max_retained_native_trust_anchors_per_lane: u32::try_from(
            iroha_data_model::bridge::SCCP_V1_MAX_RETAINED_NATIVE_TRUST_ANCHORS_PER_LANE,
        )
        .expect("SCCP retained-anchor limit fits u32"),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the V1 resource-limit validator keeps ordered cross-field checks in one audit surface"
)]
fn validate_sccp_resource_limits(limits: SccpResourceLimits) -> Result<()> {
    macro_rules! require_nonzero {
        ($($field:ident),+ $(,)?) => {
            $(if limits.$field == 0 {
                return Err(eyre!(
                    "SCCP capabilities resource_limits.{} must be nonzero",
                    stringify!($field)
                ));
            })+
        };
    }
    require_nonzero!(
        max_outbound_messages_per_block,
        max_outbound_message_payload_bytes,
        max_pending_outbound_messages,
        max_pending_outbound_payload_bytes,
        max_proofs_per_transaction,
        max_proofs_per_block,
        max_proof_bytes_per_proof,
        max_proof_bytes_per_transaction,
        max_proof_bytes_per_block,
        max_native_headers_per_transaction,
        max_native_headers_per_block,
        max_ethereum_light_client_updates_per_transaction,
        max_ethereum_light_client_updates_per_block,
        max_native_header_bytes_per_transaction,
        max_native_header_bytes_per_block,
        max_secp256k1_recoveries_per_transaction,
        max_secp256k1_recoveries_per_block,
        max_bls_aggregate_checks_per_transaction,
        max_bls_aggregate_checks_per_block,
        max_bls_signer_contributions_per_transaction,
        max_bls_signer_contributions_per_block,
        max_bn254_pairing_checks_per_transaction,
        max_bn254_pairing_checks_per_block,
    );
    macro_rules! require_json_safe {
        ($($field:ident),+ $(,)?) => {
            $(if limits.$field > iroha_data_model::bridge::SCCP_V1_JSON_SAFE_INTEGER_MAX {
                return Err(eyre!(
                    "SCCP capabilities resource_limits.{} exceeds the V1 JSON-safe integer maximum",
                    stringify!($field)
                ));
            })+
        };
    }
    require_json_safe!(
        max_outbound_message_payload_bytes,
        max_pending_outbound_messages,
        max_pending_outbound_payload_bytes,
        max_proof_bytes_per_proof,
        max_proof_bytes_per_transaction,
        max_proof_bytes_per_block,
        max_native_header_bytes_per_transaction,
        max_native_header_bytes_per_block,
    );
    if limits.max_outbound_messages_per_block
        != iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1
        || limits.max_outbound_message_payload_bytes
            != u64::try_from(iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGE_MAX_PAYLOAD_BYTES_V1)
                .expect("SCCP outbound payload bound fits u64")
    {
        return Err(eyre!(
            "SCCP capabilities advertise incompatible fixed outbound message limits"
        ));
    }
    if limits.max_proof_bytes_per_proof > limits.max_proof_bytes_per_transaction {
        return Err(eyre!(
            "SCCP capabilities per-proof byte limit must not exceed its transaction limit"
        ));
    }
    macro_rules! require_transaction_within_block {
        ($transaction:ident, $block:ident, $label:literal) => {
            if limits.$transaction > limits.$block {
                return Err(eyre!(
                    "SCCP capabilities transaction {} limit must not exceed its block limit",
                    $label
                ));
            }
        };
    }
    require_transaction_within_block!(
        max_proofs_per_transaction,
        max_proofs_per_block,
        "proof count"
    );
    require_transaction_within_block!(
        max_proof_bytes_per_transaction,
        max_proof_bytes_per_block,
        "proof bytes"
    );
    require_transaction_within_block!(
        max_native_headers_per_transaction,
        max_native_headers_per_block,
        "native headers"
    );
    require_transaction_within_block!(
        max_ethereum_light_client_updates_per_transaction,
        max_ethereum_light_client_updates_per_block,
        "Ethereum light-client updates"
    );
    require_transaction_within_block!(
        max_native_header_bytes_per_transaction,
        max_native_header_bytes_per_block,
        "native header bytes"
    );
    require_transaction_within_block!(
        max_secp256k1_recoveries_per_transaction,
        max_secp256k1_recoveries_per_block,
        "secp256k1 recoveries"
    );
    require_transaction_within_block!(
        max_bls_aggregate_checks_per_transaction,
        max_bls_aggregate_checks_per_block,
        "BLS aggregate checks"
    );
    require_transaction_within_block!(
        max_bls_signer_contributions_per_transaction,
        max_bls_signer_contributions_per_block,
        "BLS signer contributions"
    );
    require_transaction_within_block!(
        max_bn254_pairing_checks_per_transaction,
        max_bn254_pairing_checks_per_block,
        "BN254 pairing checks"
    );
    Ok(())
}

fn validate_sccp_capabilities(capabilities: &SccpCapabilities) -> Result<()> {
    if capabilities.version != 1 {
        return Err(eyre!("SCCP capabilities version must be exactly 1"));
    }
    decode_exact_prefixed_nonzero_sccp_hex32(
        &capabilities.registry_revision,
        "SCCP capabilities registry revision",
    )?;
    if capabilities.registry_limits != expected_sccp_registry_limits() {
        return Err(eyre!(
            "SCCP capabilities registry_limits must equal the fixed V1 limits"
        ));
    }
    validate_sccp_resource_limits(capabilities.resource_limits)?;
    for (actual, expected, label) in [
        (
            capabilities.registry_path.as_str(),
            "/v1/sccp/registry",
            "registry_path",
        ),
        (
            capabilities.message_bundle_path.as_str(),
            "/v1/sccp/proofs/message/{message_id}",
            "message_bundle_path",
        ),
        (
            capabilities.proof_request_path.as_str(),
            "/v1/sccp/proof-requests/{message_id}",
            "proof_request_path",
        ),
        (
            capabilities.recent_messages_path.as_str(),
            "/v1/sccp/messages/recent",
            "recent_messages_path",
        ),
    ] {
        if actual != expected {
            return Err(eyre!(
                "SCCP capabilities {label} must be the exact first-release path `{expected}`"
            ));
        }
    }
    match (
        capabilities.proof_submit_path.as_deref(),
        capabilities.native_message_submit_path.as_deref(),
    ) {
        (None, None) | (Some("/v1/bridge/proofs/submit"), Some("/v1/bridge/messages")) => {}
        _ => {
            return Err(eyre!(
                "SCCP capabilities must advertise both exact submit paths or neither"
            ));
        }
    }
    Ok(())
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Exact response returned by either SCCP bridge submit endpoint.
pub struct SccpBridgeSubmitResponse {
    /// Whether Torii submitted the transaction to the pipeline.
    pub submitted: bool,
    /// Closed SCCP payload kind admitted or prepared by the request.
    pub payload_kind: String,
    /// Hex-encoded canonical SCCP message id.
    pub message_id_hex: String,
    /// Bridge proof backend label stored in the registry.
    pub backend: String,
    /// SCCP domain of the exact external counterparty.
    pub counterparty_domain: u32,
    /// Canonical exact-network profile key of the external counterparty.
    pub counterparty_chain: String,
    /// Hex-encoded exact historical SCCP route-configuration commitment.
    pub route_configuration_hash_hex: String,
    /// Inclusive first source height covered by the proof.
    pub range_start_height: u64,
    /// Inclusive last source height covered by the proof.
    pub range_end_height: u64,
    /// Transaction creation timestamp in Unix milliseconds.
    pub creation_time_ms: u64,
    /// Canonical submitted transaction hash, present only after submission.
    pub tx_hash_hex: Option<String>,
    /// Canonical Norito transaction-payload bytes, present only during preparation.
    pub transaction_payload_b64: Option<String>,
    /// Exact 32-byte transaction signing prehash, present only during preparation.
    pub signing_message_b64: Option<String>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Canonical readback and proof-request links for a recent SCCP message.
pub struct SccpRecentMessageLinks {
    /// Canonical SCCP bundle lookup path.
    pub bundle_path: String,
    /// Query-free canonical Groth16 request lookup path.
    pub proof_request_path: String,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Compact newest-first SCCP outbound message discovery record.
pub struct SccpRecentMessage {
    /// Height of the finalized SORA block that anchored the message.
    pub height: u64,
    /// Zero-based position in the finalized SCCP commitment tree.
    pub commitment_index: u32,
    /// Hex-encoded canonical lane-bound SCCP message id.
    pub message_id_hex: String,
    /// Stable logical SCCP payload kind.
    pub kind: String,
    /// Exact SORA source profile committed by the message.
    pub source_profile: String,
    /// Exact external destination profile committed by the message.
    pub target_profile: String,
    /// Hex-encoded destination binding committed when the message was recorded.
    pub destination_binding_hash: String,
    /// Hex-encoded immutable governed route configuration.
    pub route_configuration_hash: String,
    /// Numeric SCCP target domain.
    pub target_domain: u32,
    /// Decoded asset id when representable as text.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    /// Decoded route id when representable as text.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub route_id: Option<String>,
    /// Decoded recipient when representable as text.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    /// Exact non-negative transfer quantity projected from the fixed SCCP scalar.
    pub amount: Quantity,
    /// Required normalized decoded payload projection.
    pub payload_projection: iroha_sccp::SccpPayloadProjectionV1,
    /// Canonical bundle and proof-request links.
    pub links: SccpRecentMessageLinks,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Compound continuation returned by recent SCCP discovery.
pub struct SccpRecentCursor {
    /// Height of the last returned item.
    pub from: u64,
    /// Commitment index of the last returned item.
    pub after_index: u32,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Newest-first committed SCCP message discovery response.
pub struct SccpRecentMessages {
    /// Newest-first committed outbound SCCP messages.
    pub items: Vec<SccpRecentMessage>,
    /// Continuation for the next page when additional entries exist.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub next: Option<SccpRecentCursor>,
}

fn sccp_recent_projection_text(value: &iroha_sccp::SccpNormalizedCodecValueV1) -> Option<&str> {
    match value {
        iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText { value } => Some(value.as_str()),
        _ => None,
    }
}

fn sccp_recent_projection_value_is_canonical(
    value: &iroha_sccp::SccpNormalizedCodecValueV1,
) -> bool {
    let (codec, bytes): (u8, &[u8]) = match value {
        iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText { value } => {
            (iroha_sccp::SCCP_CODEC_CANONICAL_TEXT, value.as_bytes())
        }
        iroha_sccp::SccpNormalizedCodecValueV1::EvmAddress20 { bytes } => {
            (iroha_sccp::SCCP_CODEC_EVM_ADDRESS20, bytes)
        }
        iroha_sccp::SccpNormalizedCodecValueV1::TronAddress21 { bytes } => {
            (iroha_sccp::SCCP_CODEC_TRON_ADDRESS21, bytes)
        }
        iroha_sccp::SccpNormalizedCodecValueV1::SolanaPubkey32 { bytes } => {
            (iroha_sccp::SCCP_CODEC_SOLANA_PUBKEY32, bytes)
        }
    };
    iroha_sccp::decode_sccp_normalized_codec_value(codec, bytes).as_ref() == Some(value)
}

fn validate_sccp_recent_projection(
    item: &SccpRecentMessage,
    source: iroha_data_model::bridge::SccpNetworkV1,
    target: iroha_data_model::bridge::SccpNetworkV1,
    label: &str,
) -> Result<()> {
    let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) = &item.payload_projection;
    let recipient_matches_target = matches!(
        (target, &transfer.recipient),
        (
            iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet
                | iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia
                | iroha_data_model::bridge::SccpNetworkV1::BscMainnet
                | iroha_data_model::bridge::SccpNetworkV1::BscTestnet,
            iroha_sccp::SccpNormalizedCodecValueV1::EvmAddress20 { .. },
        ) | (
            iroha_data_model::bridge::SccpNetworkV1::TronMainnet
                | iroha_data_model::bridge::SccpNetworkV1::TronNile
                | iroha_data_model::bridge::SccpNetworkV1::TronShasta,
            iroha_sccp::SccpNormalizedCodecValueV1::TronAddress21 { .. },
        ) | (
            iroha_data_model::bridge::SccpNetworkV1::SolanaTestnet,
            iroha_sccp::SccpNormalizedCodecValueV1::SolanaPubkey32 { .. },
        )
    );
    if transfer.version != 1
        || transfer.source_domain != source.domain_id()
        || transfer.dest_domain != target.domain_id()
        || transfer.route_revision == 0
        || transfer.asset_home_domain != iroha_sccp::SCCP_DOMAIN_SORA
        || transfer.amount == 0
        || !matches!(
            &transfer.sender,
            iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText { .. }
        )
        || !recipient_matches_target
        || [
            &transfer.asset_id,
            &transfer.sender,
            &transfer.recipient,
            &transfer.route_id,
        ]
        .into_iter()
        .any(|value| !sccp_recent_projection_value_is_canonical(value))
        || item.asset_id.as_deref() != sccp_recent_projection_text(&transfer.asset_id)
        || item.route_id.as_deref() != sccp_recent_projection_text(&transfer.route_id)
        || item.recipient.as_deref() != sccp_recent_projection_text(&transfer.recipient)
    {
        return Err(eyre!(
            "{label} summary does not exactly match its required payload projection"
        ));
    }
    Ok(())
}

fn sccp_recent_quantity_from_atomic(amount: u128, label: &str) -> Result<Quantity> {
    let numeric = Numeric::try_new(
        amount,
        iroha_data_model::bridge::SCCP_V1_XOR_PAYLOAD_AMOUNT_SCALE,
    )
    .map_err(|error| eyre!("{label} amount exceeds the SCCP numeric domain: {error}"))?;
    Quantity::from_canonical_numeric(numeric)
        .map_err(|error| eyre!("{label} amount is not an exact quantity: {error}"))
}

#[expect(
    clippy::too_many_lines,
    reason = "the recent-message decoder preserves canonical ordering and role checks in wire order"
)]
fn validate_sccp_recent_messages(messages: &SccpRecentMessages) -> Result<()> {
    if messages.items.len() > 50 {
        return Err(eyre!(
            "SCCP recent response exceeds the 50-item protocol cap"
        ));
    }
    let mut message_ids = std::collections::BTreeSet::new();
    let mut previous_height = u64::MAX;
    let mut previous_commitment_index = None;
    for (index, item) in messages.items.iter().enumerate() {
        let label = format!("SCCP recent item {index}");
        if item.height == 0 || item.height > previous_height {
            return Err(eyre!(
                "{label} must have a positive height in newest-first order"
            ));
        }
        if item.commitment_index
            >= iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1
        {
            return Err(eyre!("{label} has an out-of-range commitment index"));
        }
        if item.height == previous_height {
            if previous_commitment_index
                .is_some_and(|previous| item.commitment_index != previous + 1)
            {
                return Err(eyre!(
                    "{label} must follow the previous same-height commitment index"
                ));
            }
        } else if index != 0 && item.commitment_index != 0 {
            return Err(eyre!(
                "{label} must begin an older block at commitment index zero"
            ));
        }
        previous_height = item.height;
        previous_commitment_index = Some(item.commitment_index);
        let message_id =
            decode_exact_nonzero_sccp_hex32(&item.message_id_hex, &format!("{label} message id"))?;
        if !message_ids.insert(message_id) {
            return Err(eyre!("SCCP recent response contains duplicate message ids"));
        }
        if item.kind != "transfer" {
            return Err(eyre!("{label} has an unsupported or retired payload kind"));
        }
        let source =
            iroha_data_model::bridge::SccpNetworkV1::from_profile_key(&item.source_profile)
                .ok_or_else(|| eyre!("{label} has an unsupported source profile"))?;
        let target =
            iroha_data_model::bridge::SccpNetworkV1::from_profile_key(&item.target_profile)
                .ok_or_else(|| eyre!("{label} has an unsupported target profile"))?;
        let lane = iroha_data_model::bridge::SccpLaneIdV1 { source, target };
        if source != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
            || !target.is_external()
            || !lane.is_well_formed()
            || item.target_domain != target.domain_id()
        {
            return Err(eyre!(
                "{label} does not describe an exact Taira-to-external lane"
            ));
        }
        let binding = decode_exact_prefixed_nonzero_sccp_hex32(
            &item.destination_binding_hash,
            &format!("{label} destination binding hash"),
        )?;
        let configuration = decode_exact_prefixed_nonzero_sccp_hex32(
            &item.route_configuration_hash,
            &format!("{label} route configuration hash"),
        )?;
        if binding == configuration || binding == message_id || configuration == message_id {
            return Err(eyre!("{label} reuses a role-separated commitment"));
        }
        let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) = &item.payload_projection;
        let expected_amount = sccp_recent_quantity_from_atomic(transfer.amount, &label)?;
        if expected_amount.is_zero() || item.amount != expected_amount {
            return Err(eyre!(
                "{label} amount must exactly project the governed SCCP atomic scalar"
            ));
        }
        validate_sccp_recent_projection(item, source, target, &label)?;
        let expected_bundle = format!("/v1/sccp/proofs/message/{}", item.message_id_hex);
        let expected_request = format!("/v1/sccp/proof-requests/{}", item.message_id_hex);
        if item.links.bundle_path != expected_bundle
            || item.links.proof_request_path != expected_request
        {
            return Err(eyre!("{label} contains a mismatched SCCP readback link"));
        }
    }
    match (messages.next, messages.items.last()) {
        (Some(next), Some(last))
            if next.from == last.height && next.after_index == last.commitment_index => {}
        (Some(_), Some(_)) => {
            return Err(eyre!(
                "SCCP recent continuation must identify the last returned item"
            ));
        }
        (Some(_), None) => {
            return Err(eyre!(
                "SCCP recent continuation is forbidden for an empty page"
            ));
        }
        (None, _) => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Optional history window for recent SCCP message discovery.
pub struct SccpRecentMessagesQuery {
    /// Inclusive block height from which to scan backwards.
    pub from: Option<u64>,
    /// Last commitment index already consumed at `from`.
    pub after_index: Option<u32>,
    /// Maximum number of messages to return; Torii caps this at 50.
    pub limit: Option<u64>,
}

impl SccpRecentMessagesQuery {
    /// Validate the closed first-release history window.
    ///
    /// # Errors
    ///
    /// Returns an error for block height zero, an unpaired/out-of-range commitment cursor, or a
    /// result limit outside `1..=50`.
    pub fn validate(self) -> Result<()> {
        if self.from == Some(0) {
            return Err(eyre!(
                "SCCP recent query `from` must be a positive block height"
            ));
        }
        if self.after_index.is_some() && self.from.is_none() {
            return Err(eyre!(
                "SCCP recent query `after_index` requires the paired `from` height"
            ));
        }
        if self.after_index.is_some_and(|index| {
            index >= iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1
        }) {
            return Err(eyre!(
                "SCCP recent query `after_index` must be between 0 and 511"
            ));
        }
        if self.limit.is_some_and(|limit| !(1..=50).contains(&limit)) {
            return Err(eyre!("SCCP recent query `limit` must be between 1 and 50"));
        }
        Ok(())
    }

    fn apply_to_url(self, url: &mut Url) -> Result<()> {
        self.validate()?;
        if let Some(from) = self.from {
            url.query_pairs_mut().append_pair("from", &from.to_string());
        }
        if let Some(after_index) = self.after_index {
            url.query_pairs_mut()
                .append_pair("after_index", &after_index.to_string());
        }
        if let Some(limit) = self.limit {
            url.query_pairs_mut()
                .append_pair("limit", &limit.to_string());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize)]
#[norito(deny_unknown_fields)]
/// Exact request for a finalized SCCP destination proof.
///
/// The proof artifact contains the state-derived request, governed route,
/// verification key, semantic profile, finality anchor, and proof result.
/// Callers cannot override any route material with query parameters.
pub struct SccpDestinationProofSubmitRequest {
    /// Account authorizing the bridge-proof transaction.
    pub authority: iroha_data_model::account::AccountId,
    /// Explicit authority or exact sponsor-program fee payer selection.
    pub fee_payment: FeePaymentIntent,
    /// Optional canonical padded-base64 signature for the authority's key algorithm.
    #[norito(default)]
    pub signature_b64: Option<String>,
    /// Exact canonical transaction payload returned by preparation.
    ///
    /// Direct submission requires this field together with `signature_b64`; preparation requires
    /// both to be absent.
    #[norito(default)]
    pub transaction_payload_b64: Option<String>,
    /// Canonical padded-base64 Norito SCCP Groth16 artifact.
    pub destination_proof_b64: String,
    /// Optional fixed creation timestamp for deterministic detached signing.
    #[norito(default)]
    pub creation_time_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize)]
#[norito(deny_unknown_fields)]
/// Exact request for protocol-native external-to-SORA admission.
pub struct SccpNativeMessageSubmitRequest {
    /// Account authorizing the bridge-message transaction.
    pub authority: iroha_data_model::account::AccountId,
    /// Explicit authority or exact sponsor-program fee payer selection.
    pub fee_payment: FeePaymentIntent,
    /// Optional canonical padded-base64 signature for the authority's key algorithm.
    #[norito(default)]
    pub signature_b64: Option<String>,
    /// Exact canonical transaction payload returned by preparation.
    ///
    /// Direct submission requires this field together with `signature_b64`; preparation requires
    /// both to be absent.
    #[norito(default)]
    pub transaction_payload_b64: Option<String>,
    /// Canonical padded-base64 Norito native inbound SCCP proof.
    pub native_proof_b64: String,
    /// Optional fixed creation timestamp for deterministic detached signing.
    #[norito(default)]
    pub creation_time_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize)]
#[norito(deny_unknown_fields)]
/// Exact caller-side request for an SCCP route-governance proposal draft.
pub struct SccpRouteGovernanceDraftRequest {
    /// Atomic closed registry action proposed for enactment.
    pub action: iroha_data_model::isi::bridge::SccpRouteGovernanceActionV1,
    /// Optional inclusive referendum window.
    #[norito(default)]
    pub window: Option<iroha_data_model::isi::governance::AtWindow>,
    /// Optional exact voting mode (`Zk` or `Plain`).
    #[norito(default)]
    pub mode: Option<iroha_data_model::isi::governance::VotingMode>,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
/// One canonical instruction returned by the SCCP governance draft endpoint.
pub struct SccpRouteGovernanceInstructionDraft {
    /// Registered instruction wire identifier.
    pub wire_id: String,
    /// Lowercase hexadecimal canonical framed instruction bytes.
    pub payload_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
/// Exact validated response from the SCCP route-governance draft endpoint.
pub struct SccpRouteGovernanceDraftResponse {
    /// Whether draft construction succeeded.
    pub ok: bool,
    /// Deterministic lowercase action proposal id.
    pub proposal_id: String,
    /// Exactly one typed `ProposeSccpRouteGovernance` instruction.
    pub tx_instructions: Vec<SccpRouteGovernanceInstructionDraft>,
}

/// Result of verifying one or more bounded validation-fee checkpoint-promotion pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationFeePolicyProofCatchUp {
    /// Final proof page containing the most recent observed registry snapshot.
    pub final_page: ValidationFeeCurrentPolicyProofV1,
    /// Number of independently verified pages.
    pub pages_verified: u32,
    /// Height of the promoted durable checkpoint.
    pub promoted_checkpoint_height: u64,
    /// Context id of the promoted durable checkpoint.
    pub promoted_checkpoint_context_id: [u8; 32],
}

fn canonical_validation_fee_draft_instruction(
    request: &ValidationFeeProposalDraftRequestV1,
) -> Result<(
    iroha_data_model::governance::types::ProposalKind,
    InstructionBox,
)> {
    use iroha_data_model::{
        governance::types::ProposalKind,
        isi::governance::{
            ProposeValidationFeePayoutLifecycle, ProposeValidationFeePolicy, VotingMode,
        },
    };

    if request.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1 {
        return Err(eyre!("unsupported validation-fee proposal draft version"));
    }
    if request
        .referendum_window
        .is_some_and(|window| window.upper < window.lower)
    {
        return Err(eyre!("validation-fee referendum window is reversed"));
    }
    if request.mode == Some(VotingMode::Zk) {
        return Err(eyre!(
            "validation-fee governance supports plain referendum voting only"
        ));
    }
    if let Some(reason) = request.plain_electorate_rules.invariant_error() {
        return Err(eyre!(
            "invalid validation-fee PLAIN electorate rules: {reason}"
        ));
    }
    let proposal_kind = request
        .proposal
        .proposal_kind(&request.plain_electorate_rules);
    let instruction = match &request.proposal {
        ValidationFeeProposalDraftPayloadV1::Policy {
            policy,
            payout_lifecycle_proposal_id,
        } => {
            if let Some(reason) = policy.policy_invariant_error() {
                return Err(eyre!("invalid validation-fee policy: {reason}"));
            }
            match (
                policy.treasury_payout_binding.as_ref(),
                payout_lifecycle_proposal_id,
            ) {
                (None, None) => {}
                (Some(_), Some(id)) if *id != [0; 32] => {}
                (Some(_), _) => {
                    return Err(eyre!(
                        "payout-enabled policy requires a non-zero lifecycle proposal id"
                    ));
                }
                (None, Some(_)) => {
                    return Err(eyre!(
                        "policy without a payout binding cannot select a lifecycle proposal"
                    ));
                }
            }
            let kind = ProposalKind::ValidationFeePolicy(
                iroha_data_model::governance::types::ValidationFeePolicyProposal {
                    policy: policy.clone(),
                    payout_lifecycle_proposal_id: *payout_lifecycle_proposal_id,
                    plain_electorate_rules: request.plain_electorate_rules.clone(),
                },
            );
            debug_assert_eq!(kind, proposal_kind);
            let instruction: InstructionBox = ProposeValidationFeePolicy {
                policy: policy.clone(),
                payout_lifecycle_proposal_id: *payout_lifecycle_proposal_id,
                referendum_window: request.referendum_window,
                mode: Some(VotingMode::Plain),
                plain_electorate_rules: request.plain_electorate_rules.clone(),
            }
            .into();
            instruction
        }
        ValidationFeeProposalDraftPayloadV1::PayoutLifecycle { payout_binding } => {
            if let Some(reason) = payout_binding.invariant_error() {
                return Err(eyre!("invalid validation-fee payout lifecycle: {reason}"));
            }
            let lifecycle_seal = payout_binding
                .lifecycle_seal()
                .wrap_err("failed to derive validation-fee payout lifecycle seal")?;
            if lifecycle_seal == [0; 32] {
                return Err(eyre!(
                    "validation-fee payout lifecycle derives an invalid zero seal"
                ));
            }
            let instruction: InstructionBox = ProposeValidationFeePayoutLifecycle {
                payout_binding: payout_binding.clone(),
                referendum_window: request.referendum_window,
                mode: Some(VotingMode::Plain),
                plain_electorate_rules: request.plain_electorate_rules.clone(),
            }
            .into();
            instruction
        }
    };
    Ok((proposal_kind, instruction))
}

fn validate_validation_fee_draft_response(
    response: &ValidationFeeProposalDraftResponseV1,
    request: &ValidationFeeProposalDraftRequestV1,
) -> Result<InstructionBox> {
    if response.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1 {
        return Err(eyre!(
            "validation-fee draft response has an unsupported version"
        ));
    }
    let (expected_kind, expected_instruction) =
        canonical_validation_fee_draft_instruction(request)?;
    if response.proposal_kind != expected_kind
        || response.proposal_id != hex::encode(expected_kind.fingerprint())
    {
        return Err(eyre!(
            "validation-fee draft response differs from the exact requested proposal"
        ));
    }
    let [draft] = response.tx_instructions.as_slice() else {
        return Err(eyre!(
            "validation-fee draft must contain exactly one instruction"
        ));
    };
    if draft.payload_hex.is_empty()
        || draft.payload_hex.len() % 2 != 0
        || !draft
            .payload_hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(eyre!(
            "validation-fee instruction payload must be lowercase canonical hex"
        ));
    }
    let payload =
        hex::decode(&draft.payload_hex).wrap_err("failed to decode validation-fee draft")?;
    let instruction = iroha_data_model::isi::decode_instruction_from_pair(&draft.wire_id, &payload)
        .wrap_err("failed to decode native validation-fee proposal instruction")?;
    if iroha_data_model::isi::Instruction::id(&*instruction)
        != iroha_data_model::isi::Instruction::id(&*expected_instruction)
        || iroha_data_model::isi::Instruction::dyn_encode(&*instruction)
            != iroha_data_model::isi::Instruction::dyn_encode(&*expected_instruction)
    {
        return Err(eyre!(
            "validation-fee draft returned a different native instruction"
        ));
    }
    Ok(instruction)
}

fn validate_validation_fee_plain_ballot_draft_response(
    response: &ValidationFeePlainBallotDraftResponseV1,
    proposal_id: &str,
    request: &ValidationFeePlainBallotDraftRequestV1,
) -> Result<InstructionBox> {
    if request.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1
        || response.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1
    {
        return Err(eyre!(
            "validation-fee PLAIN ballot draft has an unsupported version"
        ));
    }
    if response.proposal_id != proposal_id
        || response.owner != request.owner
        || response.direction != request.direction
    {
        return Err(eyre!(
            "validation-fee PLAIN ballot draft differs from the requested proposal, owner, or direction"
        ));
    }
    let [draft] = response.tx_instructions.as_slice() else {
        return Err(eyre!(
            "validation-fee PLAIN ballot draft must contain exactly one instruction"
        ));
    };
    if draft.payload_hex.is_empty()
        || draft.payload_hex.len() % 2 != 0
        || !draft
            .payload_hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(eyre!(
            "validation-fee PLAIN ballot instruction payload must be lowercase canonical hex"
        ));
    }
    let payload = hex::decode(&draft.payload_hex)
        .wrap_err("failed to decode validation-fee PLAIN ballot draft")?;
    let instruction = iroha_data_model::isi::decode_instruction_from_pair(&draft.wire_id, &payload)
        .wrap_err("failed to decode native validation-fee PLAIN ballot instruction")?;
    let ballot = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::governance::CastPlainBallot>()
        .ok_or_else(|| {
            eyre!("validation-fee PLAIN ballot draft returned a different instruction type")
        })?;
    if ballot.referendum_id != proposal_id
        || ballot.owner != request.owner
        || ballot.amount.is_zero()
        || ballot.duration_blocks == 0
        || ballot.direction != request.direction.native_code()
        || response.amount != ballot.amount.to_string()
        || response.duration_blocks != ballot.duration_blocks.to_string()
    {
        return Err(eyre!(
            "validation-fee PLAIN ballot response differs from its exact native instruction"
        ));
    }
    let (wire_id, canonical_payload) =
        iroha_data_model::isi::framed_instruction_payload(&instruction)
            .ok_or_else(|| eyre!("validation-fee PLAIN ballot instruction is not registered"))?;
    if wire_id != draft.wire_id || hex::encode(canonical_payload) != draft.payload_hex {
        return Err(eyre!(
            "validation-fee PLAIN ballot instruction is not canonically framed"
        ));
    }
    Ok(instruction)
}

fn parse_canonical_validation_fee_u64(value: &str, field: &str) -> Result<u64> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(eyre!(
            "validation-fee proposal {field} must be a canonical unsigned decimal integer"
        ));
    }
    value.parse::<u64>().wrap_err_with(|| {
        format!("validation-fee proposal {field} is outside the unsigned 64-bit integer range")
    })
}

fn parse_canonical_validation_fee_u128(value: &str, field: &str) -> Result<u128> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(eyre!(
            "validation-fee proposal {field} must be a canonical unsigned decimal integer"
        ));
    }
    value.parse::<u128>().wrap_err_with(|| {
        format!("validation-fee proposal {field} is outside the unsigned 128-bit integer range")
    })
}

fn validate_validation_fee_proposal_record(record: &ValidationFeeProposalRecordV1) -> Result<u64> {
    use iroha_data_model::{governance::types::ProposalKind, isi::governance::VotingMode};
    let expected_id = hex::encode(record.proposal_kind.fingerprint());
    if record.proposal_id != expected_id
        || record.referendum.mode != VotingMode::Plain
        || !matches!(
            record.proposal_kind,
            ProposalKind::ValidationFeePolicy(_) | ProposalKind::ValidationFeePayoutLifecycle(_)
        )
    {
        return Err(eyre!(
            "validation-fee proposal read response is not bound to its exact native proposal"
        ));
    }
    let created_height =
        parse_canonical_validation_fee_u64(&record.created_height, "created_height")?;
    parse_canonical_validation_fee_u64(
        &record.parliament_snapshot.selection_epoch,
        "parliament_snapshot.selection_epoch",
    )?;
    if let Some(height) = record.enacted_at_height.as_deref() {
        parse_canonical_validation_fee_u64(height, "enacted_at_height")?;
    }
    for stage in &record.pipeline.stages {
        parse_canonical_validation_fee_u64(&stage.started_at, "pipeline.started_at")?;
        if let Some(height) = stage.deadline.as_deref() {
            parse_canonical_validation_fee_u64(height, "pipeline.deadline")?;
        }
        if let Some(height) = stage.completed_at.as_deref() {
            parse_canonical_validation_fee_u64(height, "pipeline.completed_at")?;
        }
    }
    Ok(created_height)
}

fn validate_validation_fee_proposal_detail(detail: &ValidationFeeProposalDetailV1) -> Result<()> {
    parse_canonical_validation_fee_u64(&detail.current_height, "current_height")?;
    for progress in &detail.body_progress {
        parse_canonical_validation_fee_u64(&progress.required, "body_progress.required")?;
        parse_canonical_validation_fee_u64(&progress.approve, "body_progress.approve")?;
        parse_canonical_validation_fee_u64(&progress.reject, "body_progress.reject")?;
        parse_canonical_validation_fee_u64(&progress.abstain, "body_progress.abstain")?;
    }
    parse_canonical_validation_fee_u128(&detail.tally.approve, "tally.approve")?;
    parse_canonical_validation_fee_u128(&detail.tally.reject, "tally.reject")?;
    parse_canonical_validation_fee_u128(&detail.tally.abstain, "tally.abstain")?;
    parse_canonical_validation_fee_u128(&detail.tally.turnout, "tally.turnout")?;
    parse_canonical_validation_fee_u128(&detail.tally.min_turnout, "tally.min_turnout")?;
    parse_canonical_validation_fee_u64(
        &detail.tally.approval_threshold_numerator,
        "tally.approval_threshold_numerator",
    )?;
    parse_canonical_validation_fee_u64(
        &detail.tally.approval_threshold_denominator,
        "tally.approval_threshold_denominator",
    )?;
    for lock in detail.locks.locks.values() {
        parse_canonical_validation_fee_u64(&lock.expiry_height, "locks.expiry_height")?;
        parse_canonical_validation_fee_u64(&lock.duration_blocks, "locks.duration_blocks")?;
    }
    Ok(())
}

fn sccp_route_governance_proposal_id(
    action: &iroha_data_model::isi::bridge::SccpRouteGovernanceActionV1,
) -> Result<[u8; 32]> {
    use blake2::{Blake2b512, Digest as _};

    let canonical = norito::codec::Encode::encode(action);
    let action_len: u32 = canonical
        .len()
        .try_into()
        .map_err(|_| eyre!("SCCP route governance action exceeds 2^32 bytes"))?;
    let mut input = Vec::with_capacity(
        b"iroha:gov:sccp-route-governance:proposal:v1|".len()
            + core::mem::size_of::<u32>()
            + canonical.len(),
    );
    input.extend_from_slice(b"iroha:gov:sccp-route-governance:proposal:v1|");
    input.extend_from_slice(&action_len.to_le_bytes());
    input.extend_from_slice(&canonical);
    let digest = Blake2b512::digest(input);
    let mut proposal_id = [0_u8; 32];
    proposal_id.copy_from_slice(&digest[..32]);
    Ok(proposal_id)
}

fn validate_sccp_route_governance_draft_response(
    response: &SccpRouteGovernanceDraftResponse,
    request: &SccpRouteGovernanceDraftRequest,
) -> Result<()> {
    if !response.ok {
        return Err(eyre!(
            "SCCP route-governance draft response is not successful"
        ));
    }
    let expected_proposal_id = sccp_route_governance_proposal_id(&request.action)?;
    if decode_exact_nonzero_sccp_hex32(&response.proposal_id, "SCCP route-governance proposal id")?
        != expected_proposal_id
    {
        return Err(eyre!(
            "SCCP route-governance proposal id does not match the requested action"
        ));
    }
    let [draft] = response.tx_instructions.as_slice() else {
        return Err(eyre!(
            "SCCP route-governance draft must contain exactly one instruction"
        ));
    };
    if draft.payload_hex.is_empty()
        || draft.payload_hex.len() % 2 != 0
        || !draft
            .payload_hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(eyre!(
            "SCCP route-governance instruction payload must be lowercase canonical hex"
        ));
    }
    let payload = hex::decode(&draft.payload_hex)
        .wrap_err("failed to decode SCCP route-governance instruction payload")?;
    let instruction = iroha_data_model::isi::decode_instruction_from_pair(&draft.wire_id, &payload)
        .wrap_err("failed to decode SCCP route-governance instruction draft")?;
    let proposed = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::governance::ProposeSccpRouteGovernance>()
        .ok_or_else(|| {
            eyre!("SCCP route-governance draft returned a different instruction type")
        })?;
    if proposed.action != request.action
        || proposed.window != request.window
        || proposed.mode != request.mode
    {
        return Err(eyre!(
            "SCCP route-governance instruction does not match the exact requested action, window, and mode"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum SccpBridgeExpectedProofPayload {
    Destination(iroha_data_model::bridge::BridgeSccpDestinationProofV1),
    Native {
        encoded_envelope: Vec<u8>,
        backend: iroha_data_model::bridge::BridgeNativeProofBackendV1,
    },
}

#[derive(Clone, Debug)]
enum SccpBridgeExpectedRouteBinding {
    Exact([u8; 32]),
    GovernedNative(Box<iroha_sccp::SccpNativeInboundMessageProofV1>),
}

#[derive(Clone, Debug)]
struct SccpBridgeSubmitExpectation {
    authority: iroha_data_model::account::AccountId,
    fee_payment: FeePaymentIntent,
    creation_time_ms: Option<u64>,
    payload_kind: String,
    message_id: [u8; 32],
    counterparty: iroha_data_model::bridge::SccpNetworkV1,
    backend: String,
    route_binding: SccpBridgeExpectedRouteBinding,
    range_start_height: u64,
    range_end_height: u64,
    proof_payload: SccpBridgeExpectedProofPayload,
}

fn resolve_sccp_expected_route_configuration_hash(
    expectation: &SccpBridgeSubmitExpectation,
    registry: Option<&iroha_data_model::bridge::SccpRegistryV1>,
) -> Result<[u8; 32]> {
    let native = match &expectation.route_binding {
        SccpBridgeExpectedRouteBinding::Exact(route_configuration_hash) => {
            return Ok(*route_configuration_hash);
        }
        SccpBridgeExpectedRouteBinding::GovernedNative(native) => native,
    };

    let registry = registry.ok_or_else(|| {
        eyre!("native SCCP submission requires the authoritative typed route registry")
    })?;
    registry
        .validate()
        .map_err(|error| eyre!("node returned an invalid SCCP registry: {error}"))?;

    let lane_id = native.source.lane;
    let lane = registry
        .lanes
        .iter()
        .find(|candidate| candidate.lane_id == lane_id)
        .ok_or_else(|| {
            eyre!(
                "native SCCP lane {}->{} is not governed by the authoritative registry",
                lane_id.source.profile_key(),
                lane_id.target.profile_key()
            )
        })?;
    let submitted_anchor = native.source.trust_anchor;
    let (trust_anchor, inclusive_successor_boundary) = lane
        .native_trust_anchor_interval(submitted_anchor.anchor_hash)
        .ok_or_else(|| eyre!("native SCCP proof names no retained governed trust anchor"))?;
    if trust_anchor != submitted_anchor {
        return Err(eyre!(
            "native SCCP proof forges retained governed trust-anchor material"
        ));
    }
    if trust_anchor.backend != native.source.proof.backend() {
        return Err(eyre!(
            "native SCCP proof backend does not match the governed lane trust anchor"
        ));
    }
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &native.payload;
    let route = lane
        .routes
        .iter()
        .find(|route| {
            route.route_id.as_bytes() == transfer.route_id.as_slice()
                && route.asset_key.as_bytes() == transfer.asset_id.as_slice()
                && route.revision == transfer.route_revision
                && iroha_data_model::bridge::sccp_source_identity_hash_v1(
                    &route.source_identity,
                ) == Some(native.source.source_identity_hash)
        })
        .ok_or_else(|| {
            eyre!(
                "native SCCP payload and authenticated source identity select no retained governed route"
            )
        })?;
    if !route.activation.allows_inbound() && !route.activation.is_terminal() {
        return Err(eyre!(
            "native SCCP payload and authenticated source identity select no inbound-active governed route"
        ));
    }
    let validated = iroha_sccp::verify_sccp_native_inbound_message_proof_v1(
        native,
        &route.source_identity,
        trust_anchor,
    )
    .map_err(|error| eyre!("native SCCP proof failed governed verification: {error}"))?;
    if !trust_anchor.admits_anchor_interval_height(
        validated.anchor_interval_height,
        inclusive_successor_boundary,
    ) {
        return Err(eyre!(
            "native SCCP proof consensus progress is outside its governed trust-anchor interval"
        ));
    }
    if !route.allows_inbound_at(validated.anchor_interval_height) {
        return Err(eyre!(
            "native SCCP proof is above the retired route's authenticated anchor-interval cutoff"
        ));
    }
    route
        .route_configuration_hash()
        .map_err(|error| eyre!("governed SCCP route has no exact configuration hash: {error}"))
}

fn validate_taira_only_sccp_registry(
    registry: &iroha_data_model::bridge::SccpRegistryV1,
) -> Result<()> {
    registry
        .validate()
        .map_err(|error| eyre!("node returned an invalid SCCP registry: {error}"))?;
    if registry.lanes.iter().any(|lane| {
        lane.lane_id.target != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
            || !lane.lane_id.source.is_external()
            || lane.routes.iter().any(|route| {
                route.lane_id.target != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
            })
    }) {
        return Err(eyre!(
            "node returned an SCCP registry outside the exact first-release Taira surface"
        ));
    }
    Ok(())
}

fn validate_sccp_taira_client_chain(chain: &ChainId) -> Result<()> {
    if chain.to_string() != iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1 {
        return Err(eyre!(
            "SCCP submit endpoints require the exact public Taira chain id `{}`",
            iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1
        ));
    }
    Ok(())
}

fn validate_sccp_creation_time(creation_time_ms: Option<u64>) -> Result<()> {
    if creation_time_ms == Some(0) {
        return Err(eyre!("creation_time_ms must be a positive integer"));
    }
    Ok(())
}

fn decode_sccp_detached_signature(signature_b64: &str) -> Result<Signature> {
    const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
    let maximum_base64 = 4 * MAX_SIGNATURE_BYTES.div_ceil(3);
    let bytes = decode_canonical_sccp_base64(signature_b64, "signature_b64", maximum_base64)?;
    if bytes.len() > MAX_SIGNATURE_BYTES {
        return Err(eyre!(
            "signature_b64 exceeds the {MAX_SIGNATURE_BYTES}-byte protocol bound"
        ));
    }
    Signature::try_from_bytes(&bytes)
        .map_err(|error| eyre!("signature_b64 must contain one admitted signature: {error}"))
}

fn validate_sccp_submit_signing_state(
    authority: &iroha_data_model::account::AccountId,
    signature_b64: Option<&str>,
    transaction_payload_b64: Option<&str>,
    creation_time_ms: Option<u64>,
) -> Result<bool> {
    validate_sccp_creation_time(creation_time_ms)?;
    match (signature_b64, transaction_payload_b64) {
        (None, None) => Ok(false),
        (Some(signature), Some(_)) => {
            if creation_time_ms.is_none() {
                return Err(eyre!(
                    "signed SCCP submission requires an explicit positive creation_time_ms"
                ));
            }
            if authority.try_signatory().is_none() {
                return Err(eyre!(
                    "multisig authorities cannot use the direct SCCP signature path"
                ));
            }
            decode_sccp_detached_signature(signature)?;
            Ok(true)
        }
        _ => Err(eyre!(
            "SCCP signing state is invalid: preparation requires neither signature_b64 nor transaction_payload_b64, while direct submission requires both"
        )),
    }
}

fn validate_sccp_taira_transfer_recipient(payload: &iroha_sccp::SccpPayloadV1) -> Result<()> {
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = payload;
    if transfer.recipient_codec != iroha_sccp::SCCP_CODEC_CANONICAL_TEXT {
        return Err(eyre!(
            "native SCCP transfer recipient must use canonical-text I105 encoding"
        ));
    }
    let literal = std::str::from_utf8(&transfer.recipient)
        .map_err(|_| eyre!("native SCCP transfer recipient must be valid UTF-8 I105 text"))?;
    let address = iroha_data_model::account::AccountAddress::parse_encoded(
        literal,
        Some(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1),
    )
    .map_err(|error| {
        eyre!("native SCCP transfer recipient must be a canonical Taira/test I105 account: {error}")
    })?;
    let canonical = address
        .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
        .map_err(|error| {
            eyre!("native SCCP transfer recipient cannot be rendered canonically: {error}")
        })?;
    if canonical != literal {
        return Err(eyre!(
            "native SCCP transfer recipient must use its exact canonical Taira I105 spelling"
        ));
    }
    let account = address.to_account_id().map_err(|error| {
        eyre!("native SCCP transfer recipient cannot be decoded as an account: {error}")
    })?;
    let signatory = account.try_signatory().ok_or_else(|| {
        eyre!("native SCCP transfer recipient must be a single-key Ed25519 account")
    })?;
    if !matches!(signatory.try_algorithm(), Ok(Algorithm::Ed25519)) {
        return Err(eyre!(
            "native SCCP transfer recipient must be a single-key Ed25519 account"
        ));
    }
    Ok(())
}

fn preflight_sccp_destination_submit(
    request: &SccpDestinationProofSubmitRequest,
) -> Result<SccpBridgeSubmitExpectation> {
    request
        .fee_payment
        .validate()
        .map_err(|error| eyre!("invalid SCCP fee_payment: {error}"))?;
    validate_sccp_submit_signing_state(
        &request.authority,
        request.signature_b64.as_deref(),
        request.transaction_payload_b64.as_deref(),
        request.creation_time_ms,
    )?;
    let bytes = decode_canonical_sccp_base64(
        &request.destination_proof_b64,
        "destination_proof_b64",
        iroha_sccp::SCCP_GROTH16_BN254_MAX_BASE64_ARTIFACT_BYTES_V1,
    )?;
    let artifact =
        iroha_sccp::decode_canonical_sccp_groth16_bn254_proof_artifact_v1(&bytes).ok_or_else(
            || {
                eyre!(
                    "destination_proof_b64 must contain one canonical, bounded, pairing-verified SCCP Groth16 artifact"
                )
            },
        )?;
    let bundle =
        iroha_sccp::decode_canonical_taira_sccp_message_bundle_v1(&artifact.request.bundle_bytes)
            .ok_or_else(|| {
            eyre!("destination proof request must contain one canonical finalized SCCP bundle")
        })?;
    let lane = bundle.commitment.context.lane;
    if artifact.request.version != 1
        || artifact.version != 1
        || artifact.request.source_network != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
        || artifact.request.source_network != lane.source
        || artifact.request.target_network != lane.target
        || !lane.is_well_formed()
        || !lane.source.is_sora()
        || !lane.target.is_external()
        || artifact.request.public_inputs.message_id != bundle.commitment.message_id
        || artifact.request.destination_binding_hash
            != bundle.commitment.context.destination_binding_hash
        || artifact.request.route_configuration_hash
            != bundle.commitment.context.route_configuration_hash
    {
        return Err(eyre!(
            "destination proof must be bound to one exact finalized Taira-to-external message and governed route"
        ));
    }
    let destination = iroha_sccp::bridge_sccp_destination_proof_v1(&artifact).ok_or_else(|| {
        eyre!("destination proof cannot be wrapped in the closed SCCP bridge container")
    })?;
    let height = artifact.request.public_inputs.finality_height;
    if height == 0 {
        return Err(eyre!("destination proof finality height must be positive"));
    }
    Ok(SccpBridgeSubmitExpectation {
        authority: request.authority.clone(),
        fee_payment: request.fee_payment.clone(),
        creation_time_ms: request.creation_time_ms,
        payload_kind: iroha_sccp::sccp_message_payload_kind_key(&bundle.payload).to_owned(),
        message_id: bundle.commitment.message_id,
        counterparty: lane.target,
        backend: artifact.request.backend.backend_label().to_owned(),
        route_binding: SccpBridgeExpectedRouteBinding::Exact(
            artifact.request.route_configuration_hash,
        ),
        range_start_height: height,
        range_end_height: height,
        proof_payload: SccpBridgeExpectedProofPayload::Destination(destination),
    })
}

fn preflight_sccp_native_submit(
    request: &SccpNativeMessageSubmitRequest,
) -> Result<SccpBridgeSubmitExpectation> {
    request
        .fee_payment
        .validate()
        .map_err(|error| eyre!("invalid SCCP fee_payment: {error}"))?;
    validate_sccp_submit_signing_state(
        &request.authority,
        request.signature_b64.as_deref(),
        request.transaction_payload_b64.as_deref(),
        request.creation_time_ms,
    )?;
    let (native, encoded_envelope) = decode_sccp_native_proof_b64(&request.native_proof_b64)?;
    validate_sccp_taira_transfer_recipient(&native.payload)?;
    let lane = native.source.lane;
    if !lane.is_well_formed()
        || !lane.source.is_external()
        || lane.target != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
        || iroha_sccp::sccp_message_source_domain(&native.payload) != lane.source.domain_id()
        || iroha_sccp::sccp_message_target_domain(&native.payload) != lane.target.domain_id()
        || native.source.message_id == [0; 32]
    {
        return Err(eyre!(
            "native proof payload must match one exact external-to-SORA lane and nonzero message id"
        ));
    }
    let backend = native.source.proof.backend();
    if !backend.supports_source_network(lane.source) {
        return Err(eyre!(
            "native proof backend does not support its exact source network"
        ));
    }
    let height = native.source.source_finality.height;
    if height == 0 {
        return Err(eyre!("native proof finality height must be positive"));
    }
    Ok(SccpBridgeSubmitExpectation {
        authority: request.authority.clone(),
        fee_payment: request.fee_payment.clone(),
        creation_time_ms: request.creation_time_ms,
        payload_kind: iroha_sccp::sccp_message_payload_kind_key(&native.payload).to_owned(),
        message_id: native.source.message_id,
        counterparty: lane.source,
        backend: backend.backend_label().to_owned(),
        route_binding: SccpBridgeExpectedRouteBinding::GovernedNative(Box::new(native)),
        range_start_height: height,
        range_end_height: height,
        proof_payload: SccpBridgeExpectedProofPayload::Native {
            encoded_envelope,
            backend,
        },
    })
}

fn decode_canonical_sccp_base64(encoded: &str, field: &str, maximum: usize) -> Result<Vec<u8>> {
    if encoded.is_empty() || encoded.len() > maximum {
        return Err(eyre!(
            "{field} length must be between 1 and {maximum} bytes"
        ));
    }
    if !encoded.len().is_multiple_of(4) {
        return Err(eyre!("{field} must use canonical padded base64"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.as_bytes())
        .map_err(|error| eyre!("invalid {field}: {error}"))?;
    if base64::engine::general_purpose::STANDARD.encode(&bytes) != encoded {
        return Err(eyre!("{field} must use canonical padded base64"));
    }
    Ok(bytes)
}

fn decode_sccp_native_proof_b64(
    encoded: &str,
) -> Result<(iroha_sccp::SccpNativeInboundMessageProofV1, Vec<u8>)> {
    let bytes = decode_canonical_sccp_base64(
        encoded,
        "native_proof_b64",
        iroha_sccp::SCCP_NATIVE_ADMISSION_MAX_BASE64_BYTES_V1,
    )?;
    let proof = iroha_sccp::decode_sccp_native_inbound_message_proof_v1(&bytes)
        .map_err(|error| eyre!("invalid native SCCP proof: {error}"))?;
    Ok((proof, bytes))
}

fn decode_exact_nonzero_sccp_hex32(value: &str, field: &str) -> Result<[u8; 32]> {
    if value.len() != 64
        || !value
            .as_bytes()
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(eyre!(
            "{field} must be exactly 32 lowercase hexadecimal bytes"
        ));
    }
    let mut decoded = [0_u8; 32];
    hex::decode_to_slice(value, &mut decoded)
        .map_err(|_| eyre!("{field} must be exactly 32 lowercase hexadecimal bytes"))?;
    if decoded.iter().all(|byte| *byte == 0) {
        return Err(eyre!("{field} must not be zero"));
    }
    Ok(decoded)
}

fn decode_exact_prefixed_nonzero_sccp_hex32(value: &str, field: &str) -> Result<[u8; 32]> {
    let value = value
        .strip_prefix("0x")
        .ok_or_else(|| eyre!("{field} must use canonical lowercase 0x-prefixed hex"))?;
    decode_exact_nonzero_sccp_hex32(value, field)
}

fn validate_sccp_message_bundle_for_request(
    bundle: &iroha_sccp::TairaSccpMessageProofV1,
    expected_message_id: [u8; 32],
) -> Result<()> {
    if !iroha_sccp::verify_message_bundle_structure(bundle)
        || iroha_sccp::canonical_taira_sccp_message_bundle_bytes_checked(bundle).is_none()
    {
        return Err(eyre!("node returned a noncanonical SCCP message bundle"));
    }
    let lane = bundle.commitment.context.lane;
    if lane.source != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
        || !lane.target.is_external()
        || !lane.is_well_formed()
    {
        return Err(eyre!(
            "node returned an SCCP message bundle outside the exact Taira-to-external surface"
        ));
    }
    if bundle.commitment.message_id != expected_message_id {
        return Err(eyre!(
            "node returned an SCCP message bundle for a different message id"
        ));
    }
    Ok(())
}

fn validate_sccp_proof_request_for_message(
    request: &iroha_sccp::SccpGroth16Bn254ProofRequestV1,
    expected_message_id: [u8; 32],
) -> Result<()> {
    if iroha_sccp::encode_canonical_sccp_groth16_bn254_proof_request_v1(request).is_none() {
        return Err(eyre!(
            "node returned a noncanonical SCCP Groth16 proof request"
        ));
    }
    if request.source_network != iroha_data_model::bridge::SccpNetworkV1::SoraTaira
        || !request.target_network.is_external()
    {
        return Err(eyre!(
            "node returned an SCCP Groth16 proof request outside the exact Taira-to-external surface"
        ));
    }
    if request.public_inputs.message_id != expected_message_id {
        return Err(eyre!(
            "node returned an SCCP Groth16 proof request for a different message id"
        ));
    }
    Ok(())
}

fn decode_sccp_bridge_transaction_payload(
    encoded: &str,
) -> Result<(
    iroha_data_model::transaction::signed::TransactionPayload,
    Vec<u8>,
)> {
    const MAX_TRANSACTION_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
    let maximum_base64 = 4 * MAX_TRANSACTION_PAYLOAD_BYTES.div_ceil(3);

    let bytes = decode_canonical_sccp_base64(encoded, "transaction_payload_b64", maximum_base64)?;
    if bytes.len() > MAX_TRANSACTION_PAYLOAD_BYTES {
        return Err(eyre!(
            "transaction_payload_b64 exceeds the {MAX_TRANSACTION_PAYLOAD_BYTES}-byte protocol bound"
        ));
    }
    let _guard = norito::core::PayloadCtxGuard::enter(&bytes);
    let mut cursor = std::io::Cursor::new(bytes.as_slice());
    let payload =
        <iroha_data_model::transaction::signed::TransactionPayload as norito::codec::Decode>::decode(
            &mut cursor,
        )
        .map_err(|error| {
            eyre!(
                "transaction_payload_b64 must contain one canonical transaction payload: {error}"
            )
        })?;
    if usize::try_from(cursor.position()).ok() != Some(bytes.len())
        || norito::codec::encode_adaptive(&payload) != bytes
    {
        return Err(eyre!(
            "transaction_payload_b64 must contain exactly one canonical transaction payload"
        ));
    }
    Ok((payload, bytes))
}

fn validate_sccp_transaction_metadata(
    metadata: &iroha_data_model::metadata::Metadata,
) -> Result<()> {
    if metadata.is_empty() {
        return Ok(());
    }
    Err(eyre!(
        "SCCP transaction metadata must be empty; fee selection belongs in fee_payment"
    ))
}

fn validate_sccp_bridge_transaction_payload(
    payload: &iroha_data_model::transaction::signed::TransactionPayload,
    expectation: &SccpBridgeSubmitExpectation,
    expected_route_configuration_hash: Option<[u8; 32]>,
    expected_chain: &ChainId,
    expected_creation_time_ms: u64,
) -> Result<()> {
    use iroha_data_model::{bridge::BridgeProofPayload, transaction::Executable};

    if &payload.chain != expected_chain {
        return Err(eyre!(
            "bridge submit response transaction payload targets the wrong chain"
        ));
    }
    if payload.authority != expectation.authority {
        return Err(eyre!(
            "bridge submit response transaction payload authority does not match the request"
        ));
    }
    if !expectation
        .fee_payment
        .has_same_payer_and_gas_bound(&payload.fee_payment)
    {
        return Err(eyre!(
            "SCCP transaction payload changed the requested fee payer, sponsor revision, or gas bound"
        ));
    }
    if payload.creation_time_ms == 0 || payload.creation_time_ms != expected_creation_time_ms {
        return Err(eyre!(
            "SCCP transaction payload creation time does not match the explicit request or response"
        ));
    }
    if payload.time_to_live_ms.is_some() || payload.nonce.is_some() {
        return Err(eyre!(
            "SCCP transaction payload must not contain a TTL or nonce"
        ));
    }
    validate_sccp_transaction_metadata(&payload.metadata)?;
    let Executable::Instructions(instructions) = &payload.instructions else {
        return Err(eyre!(
            "bridge submit response transaction payload must contain instructions"
        ));
    };
    if instructions.len() != 1 {
        return Err(eyre!(
            "bridge submit response transaction payload must contain exactly one instruction"
        ));
    }
    let submit = instructions[0]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::bridge::SubmitBridgeProof>()
        .ok_or_else(|| {
            eyre!("bridge submit response transaction payload must contain only SubmitBridgeProof")
        })?;
    let proof = &submit.proof;
    let route_configuration_hash = match &proof.payload {
        BridgeProofPayload::NativeProtocol(native) => native.route_configuration_hash,
        BridgeProofPayload::SccpDestination(destination) => destination.route_configuration_hash,
        BridgeProofPayload::Ics(_) | BridgeProofPayload::TransparentZk(_) => {
            return Err(eyre!(
                "SCCP transaction payload cannot contain a generic bridge proof"
            ));
        }
    };
    if proof.range.start_height != expectation.range_start_height
        || proof.range.end_height != expectation.range_end_height
        || expected_route_configuration_hash
            .map_or(route_configuration_hash == [0; 32], |expected| {
                route_configuration_hash != expected
            })
        || proof.backend_label() != expectation.backend
    {
        return Err(eyre!(
            "SCCP transaction payload bridge proof does not match the requested proof"
        ));
    }
    match (&expectation.proof_payload, &proof.payload) {
        (
            SccpBridgeExpectedProofPayload::Destination(expected),
            BridgeProofPayload::SccpDestination(actual),
        ) if actual == expected => Ok(()),
        (
            SccpBridgeExpectedProofPayload::Native {
                encoded_envelope,
                backend,
            },
            BridgeProofPayload::NativeProtocol(actual),
        ) if actual.backend == *backend && actual.encoded_envelope == *encoded_envelope => Ok(()),
        _ => Err(eyre!(
            "bridge submit response transaction proof family or artifact does not match the request"
        )),
    }
}

fn exact_sccp_client_transaction_builder(
    payload: &iroha_data_model::transaction::signed::TransactionPayload,
    canonical_payload_bytes: &[u8],
) -> Result<TransactionBuilder> {
    let mut builder = TransactionBuilder::new(
        payload.chain.clone(),
        payload.authority.clone(),
        payload.fee_payment.clone(),
    );
    builder.set_creation_time(Duration::from_millis(payload.creation_time_ms));
    let builder = builder
        .with_executable(payload.instructions.clone())
        .with_metadata(payload.metadata.clone());
    if builder.encode_payload() != canonical_payload_bytes {
        return Err(eyre!(
            "decoded SCCP TransactionPayload could not be reconstructed byte-identically"
        ));
    }
    Ok(builder)
}

fn preflight_sccp_direct_transaction(
    transaction_payload_b64: &str,
    signature_b64: &str,
    expectation: &SccpBridgeSubmitExpectation,
    expected_route_configuration_hash: Option<[u8; 32]>,
    expected_chain: &ChainId,
) -> Result<[u8; 32]> {
    let expected_creation_time_ms = expectation.creation_time_ms.ok_or_else(|| {
        eyre!("signed SCCP submission requires an explicit positive creation_time_ms")
    })?;
    let (payload, payload_bytes) = decode_sccp_bridge_transaction_payload(transaction_payload_b64)?;
    validate_sccp_bridge_transaction_payload(
        &payload,
        expectation,
        expected_route_configuration_hash,
        expected_chain,
        expected_creation_time_ms,
    )?;
    let signature = decode_sccp_detached_signature(signature_b64)?;
    let transaction = exact_sccp_client_transaction_builder(&payload, &payload_bytes)?
        .build_with_signature(signature);
    transaction
        .verify_signature()
        .map_err(|error| eyre!("SCCP detached signature does not verify: {error}"))?;
    if transaction.multisig_signatures().is_some()
        || norito::codec::encode_adaptive(transaction.payload()) != payload_bytes
    {
        return Err(eyre!(
            "direct SCCP transaction construction changed the prepared payload or added multisig data"
        ));
    }
    let mut tx_hash = [0_u8; 32];
    tx_hash.copy_from_slice(transaction.hash().as_ref());
    Ok(tx_hash)
}

#[expect(
    clippy::too_many_lines,
    reason = "the bridge response decoder keeps all ordered request-binding checks in one V1 verifier"
)]
fn decode_sccp_bridge_submit_response(
    value: JsonValue,
    expectation: &SccpBridgeSubmitExpectation,
    expected_route_configuration_hash: [u8; 32],
    expected_chain: &ChainId,
    expected_submitted_tx_hash: Option<[u8; 32]>,
) -> Result<SccpBridgeSubmitResponse> {
    const FIELDS: [&str; 13] = [
        "submitted",
        "payload_kind",
        "message_id_hex",
        "backend",
        "counterparty_domain",
        "counterparty_chain",
        "route_configuration_hash_hex",
        "range_start_height",
        "range_end_height",
        "creation_time_ms",
        "tx_hash_hex",
        "transaction_payload_b64",
        "signing_message_b64",
    ];

    let JsonValue::Object(fields) = &value else {
        return Err(eyre!("bridge submit response must be a JSON object"));
    };
    if let Some(field) = fields
        .keys()
        .find(|field| !FIELDS.contains(&field.as_str()))
    {
        return Err(eyre!(
            "bridge submit response contains unknown field {field}"
        ));
    }
    if let Some(field) = FIELDS.iter().find(|field| !fields.contains_key(**field)) {
        return Err(eyre!(
            "bridge submit response is missing required field {field}"
        ));
    }
    let response: SccpBridgeSubmitResponse = norito::json::from_value(value)
        .map_err(|error| eyre!("invalid bridge submit response: {error}"))?;

    if response.payload_kind != expectation.payload_kind || response.payload_kind != "transfer" {
        return Err(eyre!(
            "bridge submit response.payload_kind does not match the requested transfer"
        ));
    }
    if decode_exact_nonzero_sccp_hex32(
        &response.message_id_hex,
        "bridge submit response.message_id_hex",
    )? != expectation.message_id
    {
        return Err(eyre!(
            "bridge submit response.message_id_hex does not match the requested SCCP message"
        ));
    }
    if response.backend != expectation.backend
        || response.backend.is_empty()
        || response.backend.len() > 128
        || !response
            .backend
            .as_bytes()
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_'))
    {
        return Err(eyre!(
            "bridge submit response.backend does not match the requested closed proof backend"
        ));
    }
    if response.counterparty_chain != expectation.counterparty.profile_key()
        || response.counterparty_domain != expectation.counterparty.domain_id()
        || !expectation.counterparty.is_external()
    {
        return Err(eyre!(
            "bridge submit response counterparty does not match the request's exact external network"
        ));
    }
    if decode_exact_nonzero_sccp_hex32(
        &response.route_configuration_hash_hex,
        "bridge submit response.route_configuration_hash_hex",
    )? != expected_route_configuration_hash
    {
        return Err(eyre!(
            "bridge submit response.route_configuration_hash_hex does not match the governed route"
        ));
    }
    if response.range_start_height != expectation.range_start_height
        || response.range_end_height != expectation.range_end_height
    {
        return Err(eyre!(
            "bridge submit response proof height range does not match the requested proof"
        ));
    }
    if response.creation_time_ms == 0
        || expectation
            .creation_time_ms
            .is_some_and(|expected| expected != response.creation_time_ms)
    {
        return Err(eyre!(
            "bridge submit response.creation_time_ms does not match the request"
        ));
    }

    match (
        expected_submitted_tx_hash,
        response.submitted,
        &response.tx_hash_hex,
        &response.transaction_payload_b64,
        &response.signing_message_b64,
    ) {
        (Some(expected_tx_hash), true, Some(tx_hash), None, None) => {
            if decode_exact_nonzero_sccp_hex32(tx_hash, "bridge submit response.tx_hash_hex")?
                != expected_tx_hash
            {
                return Err(eyre!(
                    "bridge submit response.tx_hash_hex does not match the exact signed transaction"
                ));
            }
        }
        (None, false, None, Some(transaction_payload), Some(signing_message)) => {
            let (payload, payload_bytes) =
                decode_sccp_bridge_transaction_payload(transaction_payload)?;
            let signing_message_bytes = decode_canonical_sccp_base64(
                signing_message,
                "bridge submit response.signing_message_b64",
                44,
            )?;
            if signing_message_bytes.len() != iroha_crypto::Hash::LENGTH
                || signing_message_bytes.as_slice()
                    != iroha_crypto::Hash::new(&payload_bytes).as_ref()
            {
                return Err(eyre!(
                    "bridge submit response.signing_message_b64 must be the exact transaction-payload prehash"
                ));
            }
            validate_sccp_bridge_transaction_payload(
                &payload,
                expectation,
                Some(expected_route_configuration_hash),
                expected_chain,
                response.creation_time_ms,
            )?;
        }
        _ => {
            return Err(eyre!(
                "bridge submit response signing state is inconsistent with submitted"
            ));
        }
    }
    Ok(response)
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Selector-explicit request for the Torii multisig proposals query API.
pub struct MultisigProposalsQueryRequest {
    /// Active concrete multisig account id.
    #[norito(default)]
    pub multisig_account_id: Option<iroha_data_model::account::AccountId>,
    /// Stable multisig alias in canonical `name@domain.dataspace` or `name@dataspace` form.
    #[norito(default)]
    pub multisig_account_alias: Option<String>,
    /// Optional lifecycle status filters.
    #[norito(default)]
    pub status: Vec<String>,
    /// Opaque cursor returned by the preceding page.
    #[norito(default)]
    pub cursor: Option<String>,
    /// Optional page size.
    #[norito(default)]
    pub limit: Option<u64>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Multisig proposal entry returned by the Torii multisig proposals API.
pub struct MultisigProposalEntry {
    /// Stable proposal identifier.
    pub proposal_id: String,
    /// Deterministic hash of the proposal instructions.
    pub instructions_hash: String,
    /// Canonical operation type inferred from the proposal payload.
    pub operation_type: String,
    /// Optional machine-readable intent payload for structured operation families.
    #[norito(default)]
    pub intent: Option<Json>,
    /// Proposal payload and approval state.
    pub proposal: iroha_executor_data_model::isi::multisig::MultisigProposalValue,
    /// Proposal lifecycle status.
    pub status: String,
    /// Terminal timestamp for finalized, canceled, or expired proposals.
    #[norito(default)]
    pub terminal_at_ms: Option<u64>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Response payload returned by the Torii multisig proposals query API.
pub struct MultisigProposalsQueryResponse {
    /// Canonical multisig account id resolved by the server.
    pub resolved_multisig_account_id: iroha_data_model::account::AccountId,
    /// Matching proposal entries.
    pub proposals: Vec<MultisigProposalEntry>,
    /// Opaque cursor for the next page, absent when this page is final.
    #[norito(default)]
    pub next_cursor: Option<String>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Selector-explicit request for one multisig proposal.
pub struct MultisigProposalsResolveRequest {
    /// Active concrete multisig account id.
    #[norito(default)]
    pub multisig_account_id: Option<iroha_data_model::account::AccountId>,
    /// Stable multisig alias in canonical `name@domain.dataspace` or `name@dataspace` form.
    #[norito(default)]
    pub multisig_account_alias: Option<String>,
    /// Stable proposal identifier; mutually exclusive with `instructions_hash`.
    #[norito(default)]
    pub proposal_id: Option<String>,
    /// Deterministic instruction hash; mutually exclusive with `proposal_id`.
    #[norito(default)]
    pub instructions_hash: Option<String>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Response payload returned by the Torii multisig proposal resolve API.
pub struct MultisigProposalResolveResponse {
    /// Canonical multisig account id resolved by the server.
    pub resolved_multisig_account_id: iroha_data_model::account::AccountId,
    /// Stable proposal identifier.
    pub proposal_id: String,
    /// Deterministic instruction hash.
    pub instructions_hash: String,
    /// Canonical operation type inferred from the proposal payload.
    pub operation_type: String,
    /// Optional machine-readable intent payload.
    #[norito(default)]
    pub intent: Option<Json>,
    /// Proposal payload and approval state.
    pub proposal: iroha_executor_data_model::isi::multisig::MultisigProposalValue,
    /// Proposal lifecycle status.
    pub status: String,
    /// Terminal timestamp for finalized, canceled, or expired proposals.
    #[norito(default)]
    pub terminal_at_ms: Option<u64>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
/// Request payload for proposing a generic multisig instruction batch.
#[norito(deny_unknown_fields)]
pub struct MultisigProposeRequest {
    /// Active concrete multisig account id.
    #[norito(default)]
    pub multisig_account_id: Option<iroha_data_model::account::AccountId>,
    /// Stable multisig alias in canonical `name@domain.dataspace` or `name@dataspace` format.
    #[norito(default)]
    pub multisig_account_alias: Option<String>,
    /// Signer account submitting this proposal participation.
    pub signer_account_id: iroha_data_model::account::AccountId,
    /// Optional Ed25519 public key (hex) used for detached submit.
    #[norito(default)]
    pub public_key_hex: Option<String>,
    /// Optional detached Ed25519 signature (base64) over `signing_message_b64`.
    #[norito(default)]
    pub signature_b64: Option<String>,
    /// Optional fixed creation timestamp for deterministic detached flows.
    #[norito(default)]
    pub creation_time_ms: Option<u64>,
    /// Explicit signature-bound payer, sponsor revision, fee limits, and gas bound.
    pub fee_payment: FeePaymentIntent,
    /// Optional user-facing transfer memo forwarded to transaction metadata.
    #[norito(default)]
    pub memo: Option<String>,
    /// Instruction batch to wrap inside the multisig proposal.
    pub instructions: Vec<iroha_data_model::isi::InstructionBox>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
/// Response payload returned by multisig participation endpoints.
pub struct MultisigResponse {
    /// Whether processing succeeded.
    pub ok: bool,
    /// Active concrete multisig account id used after selector resolution.
    pub resolved_multisig_account_id: iroha_data_model::account::AccountId,
    /// Whether a transaction was submitted.
    #[norito(default)]
    pub submitted: Option<bool>,
    /// Stable proposal id when available.
    #[norito(default)]
    pub proposal_id: Option<String>,
    /// Deterministic instructions hash when available.
    #[norito(default)]
    pub instructions_hash: Option<String>,
    /// Submitted participation transaction hash when available.
    #[norito(default)]
    pub tx_hash_hex: Option<String>,
    /// Executed transaction hash once quorum has executed.
    #[norito(default)]
    pub executed_tx_hash_hex: Option<String>,
    /// Creation timestamp for detached signing workflows.
    #[norito(default)]
    pub creation_time_ms: Option<u64>,
    /// Optional detached signing message bytes.
    #[norito(default)]
    pub signing_message_b64: Option<String>,
}

const DEFAULT_MAX_QUEUED_DURATION: Duration = Duration::from_secs(60);
const HEADER_SORA_PROOF: &str = "sora-proof";
const HEADER_SORA_NAME: &str = "sora-name";
const HEADER_SORA_PROOF_STATUS: &str = "sora-proof-status";

/// `Result` with [`QueryError`] as an error
pub type QueryResult<T> = core::result::Result<T, QueryError>;

fn parse_canonical_i105_account_id(value: &str, field: &str) -> Result<AccountId> {
    let trimmed = value.trim();
    if trimmed != value {
        return Err(eyre!("{field} must not contain surrounding whitespace"));
    }
    let parsed = AccountId::parse_encoded(trimmed)
        .map_err(|err| eyre!("{field} must be a canonical I105 account id: {err}"))?;
    if parsed.canonical() != value {
        return Err(eyre!(
            "{field} must use the canonical domainless I105 representation"
        ));
    }
    Ok(parsed.into_account_id())
}

fn ensure_canonical_i105_account_id(value: &str, field: &str) -> Result<()> {
    parse_canonical_i105_account_id(value, field).map(drop)
}

fn parse_canonical_account_alias(value: &str, field: &str) -> Result<AccountAliasName> {
    let alias = value
        .parse::<AccountAliasName>()
        .map_err(|error| eyre!("invalid {field}: {error}"))?;
    if alias.to_string() != value {
        return Err(eyre!(
            "{field} must use its canonical textual representation"
        ));
    }
    Ok(alias)
}

fn ensure_typed_account_alias_is_canonical(alias: &AccountAliasName, field: &str) -> Result<()> {
    if !alias.is_canonical() {
        return Err(eyre!("{field} must be a canonical account alias"));
    }
    let canonical = alias.to_string();
    let reparsed = parse_canonical_account_alias(&canonical, field)?;
    if reparsed != *alias {
        return Err(eyre!("{field} must be a canonical account alias"));
    }
    Ok(())
}

fn canonical_alias_read_source(source: Option<String>, field: &str) -> Result<Option<String>> {
    let Some(source) = source else {
        return Ok(None);
    };
    let bytes = source.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !bytes[0].is_ascii_lowercase()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
    {
        return Err(eyre!(
            "{field} must be a canonical lowercase ASCII identifier"
        ));
    }
    Ok(Some(source))
}

fn alias_text_cmp(left: &AccountAliasName, right: &AccountAliasName) -> std::cmp::Ordering {
    left.to_string().cmp(&right.to_string())
}

fn decode_account_alias_resolution(
    response: &Response<Vec<u8>>,
    expected_alias: &AccountAliasName,
) -> Result<Option<AccountAliasResolutionV1>> {
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        StatusCode::OK => {
            let wire: AccountAliasResolutionWireV1 = norito::json::from_slice(response.body())
                .wrap_err("decode account-alias resolution response")?;
            let alias = parse_canonical_account_alias(&wire.alias, "response.alias")?;
            if &alias != expected_alias {
                return Err(eyre!(
                    "account-alias response selector differs from the requested alias"
                ));
            }
            let account_id =
                parse_canonical_i105_account_id(&wire.account_id, "response.account_id")?;
            AccountAliasResolutionV1::try_new(
                alias,
                account_id,
                wire.index.map(AliasIndex),
                wire.source,
            )
            .map(Some)
        }
        status => Err(eyre!(
            "account-alias resolution failed with HTTP status {status}"
        )),
    }
}

fn decode_account_alias_index_resolution(
    response: &Response<Vec<u8>>,
    expected_index: AliasIndex,
) -> Result<Option<AccountAliasIndexResolutionV1>> {
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        StatusCode::OK => {
            let wire: AccountAliasIndexResolutionWireV1 = norito::json::from_slice(response.body())
                .wrap_err("decode account-alias index resolution response")?;
            if wire.index != expected_index.0 {
                return Err(eyre!(
                    "account-alias index response selector differs from the requested index"
                ));
            }
            let alias = parse_canonical_account_alias(&wire.alias, "response.alias")?;
            let account_id =
                parse_canonical_i105_account_id(&wire.account_id, "response.account_id")?;
            AccountAliasIndexResolutionV1::try_new(
                AliasIndex(wire.index),
                alias,
                account_id,
                wire.source,
            )
            .map(Some)
        }
        status => Err(eyre!(
            "account-alias index resolution failed with HTTP status {status}"
        )),
    }
}

fn decode_account_aliases_by_account(
    response: &Response<Vec<u8>>,
    request: &AccountAliasesByAccountRequestV1,
) -> Result<Option<AccountAliasesByAccountV1>> {
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        StatusCode::OK => {
            let wire: AccountAliasesByAccountWireV1 = norito::json::from_slice(response.body())
                .wrap_err("decode account aliases-by-account response")?;
            if wire.account_id != request.account_id().to_string() {
                return Err(eyre!(
                    "account aliases-by-account response selector differs from the requested account"
                ));
            }
            let account_id =
                parse_canonical_i105_account_id(&wire.account_id, "response.account_id")?;
            if &account_id != request.account_id() {
                return Err(eyre!(
                    "account aliases-by-account response selector differs from the requested account"
                ));
            }
            if wire.total != u64::try_from(wire.items.len()).unwrap_or(u64::MAX) {
                return Err(eyre!(
                    "account aliases-by-account response total differs from its item count"
                ));
            }

            let mut previous_alias: Option<String> = None;
            let mut items = Vec::with_capacity(wire.items.len());
            for (index, item) in wire.items.into_iter().enumerate() {
                if previous_alias
                    .as_ref()
                    .is_some_and(|previous| previous >= &item.alias)
                {
                    return Err(eyre!(
                        "account aliases-by-account response items are not in strict canonical alias order at index {index}"
                    ));
                }
                previous_alias = Some(item.alias.clone());
                let alias = parse_canonical_account_alias(
                    &item.alias,
                    &format!("response.items[{index}].alias"),
                )?;
                if item.dataspace != alias.dataspace.as_ref()
                    || item.domain.as_deref() != alias.domain.as_ref().map(AsRef::as_ref)
                {
                    return Err(eyre!(
                        "account aliases-by-account response item {index} has scope fields that differ from its alias"
                    ));
                }
                if request
                    .dataspace()
                    .is_some_and(|expected| expected != &alias.dataspace)
                    || request
                        .domain()
                        .is_some_and(|expected| alias.domain.as_ref() != Some(expected))
                {
                    return Err(eyre!(
                        "account aliases-by-account response item {index} falls outside the requested scope"
                    ));
                }
                items.push(AccountAliasListItemV1::try_new(alias, item.is_primary)?);
            }
            let source = canonical_alias_read_source(wire.source, "response.source")?;
            Ok(Some(AccountAliasesByAccountV1 {
                account_id,
                items,
                source,
            }))
        }
        status => Err(eyre!(
            "account aliases-by-account lookup failed with HTTP status {status}"
        )),
    }
}

fn onboarding_disposition_transition_allowed(
    planned: AliasPlanDispositionV1,
    live: AliasPlanDispositionV1,
) -> bool {
    use AliasPlanDispositionV1::{Create, NoOp, Repair};

    matches!(
        (planned, live),
        (Create, Create | Repair | NoOp) | (Repair, Repair | NoOp) | (NoOp, NoOp)
    )
}

fn validate_account_onboarding_token(token: &str) -> Result<&str> {
    let bytes = token.as_bytes();
    if !(32..=256).contains(&bytes.len()) || !bytes.iter().all(|byte| (0x21..=0x7e).contains(byte))
    {
        return Err(eyre!(
            "account onboarding token must contain 32 through 256 printable ASCII bytes without spaces"
        ));
    }
    Ok(token)
}

#[derive(Clone, Copy)]
enum OptionalQueryParam<'a> {
    Text(&'static str, Option<&'a str>),
    U32(&'static str, Option<u32>),
    U64(&'static str, Option<u64>),
    True(&'static str, Option<bool>),
}

fn apply_request_query(
    mut request: DefaultRequestBuilder,
    params: &[OptionalQueryParam<'_>],
) -> DefaultRequestBuilder {
    for param in params {
        request = match *param {
            OptionalQueryParam::Text(name, Some(value)) => request.param(name, value),
            OptionalQueryParam::U32(name, Some(value)) => request.param(name, &value),
            OptionalQueryParam::U64(name, Some(value)) => request.param(name, &value),
            OptionalQueryParam::True(name, Some(true)) => request.param(name, "true"),
            _ => request,
        };
    }
    request
}

fn append_url_query(url: &mut Url, params: &[OptionalQueryParam<'_>]) {
    let mut query = url.query_pairs_mut();
    for param in params {
        match *param {
            OptionalQueryParam::Text(name, Some(value)) => {
                query.append_pair(name, value);
            }
            OptionalQueryParam::U32(name, Some(value)) => {
                query.append_pair(name, &value.to_string());
            }
            OptionalQueryParam::U64(name, Some(value)) => {
                query.append_pair(name, &value.to_string());
            }
            OptionalQueryParam::True(name, Some(true)) => {
                query.append_pair(name, "true");
            }
            _ => {}
        }
    }
}

/// Filters for `/v1/zk/prover/reports` listing/counting/deletion endpoints.
#[derive(Debug, Default, Clone)]
pub struct ZkProverReportsFilter<'a> {
    /// Only successful reports
    pub ok_only: Option<bool>,
    /// Only failed reports
    pub failed_only: Option<bool>,
    /// Only error messages (alias for failed-only in some endpoints)
    pub errors_only: Option<bool>,
    /// Exact id filter
    pub id: Option<&'a str>,
    /// Content-type substring filter
    pub content_type: Option<&'a str>,
    /// Require a particular ZK1 tag (e.g., PROF, IPAK)
    pub has_tag: Option<&'a str>,
    /// Limit number of results
    pub limit: Option<u32>,
    /// Lower bound for `processed_ms`
    pub since_ms: Option<u64>,
    /// Upper bound for `processed_ms`
    pub before_ms: Option<u64>,
    /// Return only ids
    pub ids_only: Option<bool>,
    /// Sort order (`asc`/`desc`)
    pub order: Option<&'a str>,
    /// Offset for pagination
    pub offset: Option<u32>,
    /// Return only the latest matching report
    pub latest: Option<bool>,
    /// Return only messages payloads
    pub messages_only: Option<bool>,
}

/// Unsigned verifying-key registry transaction returned for local signing.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ZkVkTransactionDraft {
    /// Always `false`; Torii has not submitted this transaction.
    pub submitted: bool,
    /// Canonical Norito `TransactionPayload` bytes encoded as padded base64.
    pub transaction_payload_b64: String,
    /// Exact transaction-payload prehash encoded as padded base64.
    pub signing_message_b64: String,
}

impl ZkProverReportsFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::True("ok_only", self.ok_only),
                OptionalQueryParam::True("failed_only", self.failed_only),
                OptionalQueryParam::True("errors_only", self.errors_only),
                OptionalQueryParam::Text("id", self.id),
                OptionalQueryParam::Text("content_type", self.content_type),
                OptionalQueryParam::Text("has_tag", self.has_tag),
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U64("since_ms", self.since_ms),
                OptionalQueryParam::U64("before_ms", self.before_ms),
                OptionalQueryParam::True("ids_only", self.ids_only),
                OptionalQueryParam::Text("order", self.order),
                OptionalQueryParam::U32("offset", self.offset),
                OptionalQueryParam::True("latest", self.latest),
                OptionalQueryParam::True("messages_only", self.messages_only),
            ],
        )
    }
}

/// Filters for `/v1/zk/proofs` list/count endpoints.
#[derive(Debug, Default, Clone)]
pub struct ZkProofsFilter<'a> {
    /// Exact backend (e.g., `halo2/ipa`).
    pub backend: Option<&'a str>,
    /// Status filter (`Submitted`, `Verified`, `Rejected`).
    pub status: Option<&'a str>,
    /// Require a specific ZK1 TLV tag (4 ASCII characters).
    pub has_tag: Option<&'a str>,
    /// Minimum `verified_at_height` (inclusive).
    pub verified_from_height: Option<u64>,
    /// Maximum `verified_at_height` (inclusive).
    pub verified_until_height: Option<u64>,
    /// Maximum number of results (server caps at 1000).
    pub limit: Option<u32>,
    /// Offset for server-side pagination.
    pub offset: Option<u32>,
    /// Sort order (`asc` or `desc`).
    pub order: Option<&'a str>,
    /// Return only `{ backend, hash }` objects when true.
    pub ids_only: Option<bool>,
}

impl ZkProofsFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::Text("backend", self.backend),
                OptionalQueryParam::Text("status", self.status),
                OptionalQueryParam::Text("has_tag", self.has_tag),
                OptionalQueryParam::U64("verified_from_height", self.verified_from_height),
                OptionalQueryParam::U64("verified_until_height", self.verified_until_height),
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U32("offset", self.offset),
                OptionalQueryParam::Text("order", self.order),
                OptionalQueryParam::True("ids_only", self.ids_only),
            ],
        )
    }
}

fn validate_zk_proofs_filter(filter: &ZkProofsFilter<'_>) -> Result<()> {
    if let Some(backend) = filter.backend {
        require_verifier_backend_registry_label_v1(backend, "zk proofs filter backend")?;
    }
    Ok(())
}

fn validate_zk_ivm_json(value: &norito::json::Value, context: &str) -> Result<()> {
    let object = require_json_object(value, context)?;
    require_json_vk_ref(object, context, None)?;
    Ok(())
}

fn validate_zk_vk_submission_json(
    value: &norito::json::Value,
    context: &str,
    require_gas_schedule_id: bool,
) -> Result<()> {
    const FIELDS: [&str; 17] = [
        "authority",
        "backend",
        "name",
        "version",
        "circuit_id",
        "public_inputs_schema_hash_hex",
        "curve",
        "gas_schedule_id",
        "vk_len",
        "max_proof_bytes",
        "metadata_uri_cid",
        "vk_bytes_cid",
        "activation_height",
        "withdraw_height",
        "commitment_hex",
        "vk_bytes",
        "status",
    ];

    let object = require_json_object(value, context)?;
    if let Some(field) = object
        .keys()
        .find(|field| !FIELDS.contains(&field.as_str()))
    {
        return Err(eyre!("{context} contains unknown field {field}"));
    }
    let backend = require_json_backend_field(object, "backend", &format!("{context}.backend"))?;
    require_json_vk_name_field(object, "name", &format!("{context}.name"))?;
    let authority =
        require_json_non_empty_string_field(object, "authority", &format!("{context}.authority"))?;
    ensure_canonical_i105_account_id(authority, &format!("{context}.authority"))?;
    require_json_positive_u32_field(object, "version", &format!("{context}.version"))?;
    require_json_non_empty_string_field(object, "circuit_id", &format!("{context}.circuit_id"))?;
    require_json_hex32_field(
        object,
        "public_inputs_schema_hash_hex",
        &format!("{context}.public_inputs_schema_hash_hex"),
    )?;
    if require_gas_schedule_id {
        require_json_non_empty_string_field(
            object,
            "gas_schedule_id",
            &format!("{context}.gas_schedule_id"),
        )?;
    } else {
        validate_optional_json_non_empty_string_field(
            object,
            "gas_schedule_id",
            &format!("{context}.gas_schedule_id"),
        )?;
    }
    validate_optional_json_non_empty_string_field(object, "curve", &format!("{context}.curve"))?;
    validate_optional_json_non_empty_string_field(
        object,
        "metadata_uri_cid",
        &format!("{context}.metadata_uri_cid"),
    )?;
    validate_optional_json_non_empty_string_field(
        object,
        "vk_bytes_cid",
        &format!("{context}.vk_bytes_cid"),
    )?;
    validate_optional_json_u32_field(
        object,
        "max_proof_bytes",
        &format!("{context}.max_proof_bytes"),
    )?;
    validate_optional_json_status_field(object, "status", &format!("{context}.status"))?;
    validate_optional_json_height_range(object, context)?;
    validate_optional_json_vk_submission_bytes(object, backend, context)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum ZkVkDraftOperation {
    Register,
    Update,
}

fn decode_canonical_zk_vk_base64(
    value: &str,
    max_decoded_bytes: usize,
    context: &str,
) -> Result<Vec<u8>> {
    let max_encoded_bytes = max_decoded_bytes.div_ceil(3).saturating_mul(4);
    if value.len() > max_encoded_bytes {
        return Err(eyre!("{context} exceeds its decoded byte limit"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .wrap_err_with(|| format!("{context} must be canonical padded base64"))?;
    if bytes.is_empty()
        || bytes.len() > max_decoded_bytes
        || base64::engine::general_purpose::STANDARD.encode(&bytes) != value
    {
        return Err(eyre!("{context} must be non-empty canonical padded base64"));
    }
    Ok(bytes)
}

fn decode_zk_vk_hex32(value: &str, context: &str) -> Result<[u8; 32]> {
    let normalized = normalize_hex32_lower(value, context)?;
    let bytes = hex::decode(normalized).wrap_err_with(|| format!("decode {context}"))?;
    let mut output = [0_u8; 32];
    output.copy_from_slice(&bytes);
    Ok(output)
}

fn expected_zk_vk_record_from_request(
    request: &norito::json::Value,
) -> Result<iroha_data_model::proof::VerifyingKeyRecord> {
    use iroha_data_model::{
        confidential::ConfidentialStatus,
        proof::{VerifyingKeyBox, VerifyingKeyRecord},
    };

    let object = require_json_object(request, "verifying-key draft request")?;
    let backend =
        require_json_backend_field(object, "backend", "verifying-key draft request.backend")?;
    let version =
        require_json_positive_u32_field(object, "version", "verifying-key draft request.version")?;
    let circuit_id = require_json_non_empty_string_field(
        object,
        "circuit_id",
        "verifying-key draft request.circuit_id",
    )?;
    let schema_hash = decode_zk_vk_hex32(
        require_json_non_empty_string_field(
            object,
            "public_inputs_schema_hash_hex",
            "verifying-key draft request.public_inputs_schema_hash_hex",
        )?,
        "verifying-key draft request.public_inputs_schema_hash_hex",
    )?;
    let backend_tag = iroha_data_model::zk::verifier_backend_registry_tag_v1(backend)
        .ok_or_else(|| eyre!("verifying-key draft request uses an unsupported backend"))?;
    let vk_bytes = validate_optional_json_base64_bytes_field(
        object,
        "vk_bytes",
        "verifying-key draft request.vk_bytes",
    )?;
    let commitment = match (
        vk_bytes.as_ref(),
        object
            .get("commitment_hex")
            .and_then(norito::json::Value::as_str),
    ) {
        (Some(bytes), _) => decode_zk_vk_hex32(
            &zk_vk_commitment_hex(backend, bytes)?,
            "verifying-key draft computed commitment",
        )?,
        (None, Some(commitment)) => {
            decode_zk_vk_hex32(commitment, "verifying-key draft request.commitment_hex")?
        }
        (None, None) => {
            return Err(eyre!(
                "verifying-key draft request must provide commitment material"
            ));
        }
    };
    let vk_len = if let Some(bytes) = vk_bytes.as_ref() {
        u32::try_from(bytes.len()).wrap_err("verifying-key draft key length exceeds u32")?
    } else {
        validate_optional_json_positive_u32_field(
            object,
            "vk_len",
            "verifying-key draft request.vk_len",
        )?
        .ok_or_else(|| eyre!("verifying-key draft request.vk_len is required"))?
    };
    let mut record = VerifyingKeyRecord::new_with_owner(
        version,
        circuit_id,
        None,
        "core",
        backend_tag,
        object
            .get("curve")
            .and_then(norito::json::Value::as_str)
            .unwrap_or("unknown"),
        schema_hash,
        commitment,
    );
    record.vk_len = vk_len;
    record.max_proof_bytes = validate_optional_json_u32_field(
        object,
        "max_proof_bytes",
        "verifying-key draft request.max_proof_bytes",
    )?
    .unwrap_or(0);
    record.gas_schedule_id = object
        .get("gas_schedule_id")
        .and_then(norito::json::Value::as_str)
        .map(str::to_owned);
    record.metadata_uri_cid = object
        .get("metadata_uri_cid")
        .and_then(norito::json::Value::as_str)
        .map(str::to_owned);
    record.vk_bytes_cid = object
        .get("vk_bytes_cid")
        .and_then(norito::json::Value::as_str)
        .map(str::to_owned);
    record.activation_height = object
        .get("activation_height")
        .and_then(norito::json::Value::as_u64);
    record.withdraw_height = object
        .get("withdraw_height")
        .and_then(norito::json::Value::as_u64);
    record.key = vk_bytes.map(|bytes| VerifyingKeyBox::new(backend.into(), bytes));
    record.status = match object.get("status").and_then(norito::json::Value::as_str) {
        None | Some("Active") => ConfidentialStatus::Active,
        Some("Proposed") => ConfidentialStatus::Proposed,
        Some("Withdrawn") => ConfidentialStatus::Withdrawn,
        Some(status) => {
            return Err(eyre!(
                "verifying-key draft request uses invalid status {status}"
            ));
        }
    };
    Ok(record)
}

fn decode_zk_vk_transaction_draft(
    body: &[u8],
    request: &norito::json::Value,
    expected_chain: &ChainId,
    operation: ZkVkDraftOperation,
) -> Result<ZkVkTransactionDraft> {
    let draft: ZkVkTransactionDraft = norito::json::from_slice(body)
        .wrap_err("decode verifying-key transaction draft response")?;
    if draft.submitted {
        return Err(eyre!(
            "verifying-key transaction draft must not claim server submission"
        ));
    }

    let payload_bytes = decode_canonical_zk_vk_base64(
        &draft.transaction_payload_b64,
        ZK_VK_DRAFT_MAX_TRANSACTION_PAYLOAD_BYTES,
        "verifying-key draft transaction_payload_b64",
    )?;
    let builder = TransactionBuilder::decode_payload(&payload_bytes)
        .wrap_err("decode canonical verifying-key transaction payload")?;
    let signing_message = decode_canonical_zk_vk_base64(
        &draft.signing_message_b64,
        Hash::LENGTH,
        "verifying-key draft signing_message_b64",
    )?;
    if signing_message.as_slice() != HashOf::new(builder.payload()).as_ref() {
        return Err(eyre!(
            "verifying-key draft signing_message_b64 does not match the transaction payload"
        ));
    }

    let object = require_json_object(request, "verifying-key draft request")?;
    let authority = parse_canonical_i105_account_id(
        require_json_non_empty_string_field(
            object,
            "authority",
            "verifying-key draft request.authority",
        )?,
        "verifying-key draft request.authority",
    )?;
    if builder.payload().chain != *expected_chain || builder.payload().authority != authority {
        return Err(eyre!(
            "verifying-key draft transaction payload changed the requested chain or authority"
        ));
    }

    let backend =
        require_json_backend_field(object, "backend", "verifying-key draft request.backend")?;
    let name = require_json_vk_name_field(object, "name", "verifying-key draft request.name")?;
    let expected_record = expected_zk_vk_record_from_request(request)?;
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        &builder.payload().instructions
    else {
        return Err(eyre!(
            "verifying-key draft transaction payload must contain native instructions"
        ));
    };
    if instructions.len() != 1 {
        return Err(eyre!(
            "verifying-key draft transaction payload must contain exactly one instruction"
        ));
    }
    let id_matches = match operation {
        ZkVkDraftOperation::Register => instructions[0]
            .as_any()
            .downcast_ref::<iroha_data_model::isi::verifying_keys::RegisterVerifyingKey>()
            .is_some_and(|instruction| {
                instruction.id.backend.as_str() == backend
                    && instruction.id.name == name
                    && instruction.record == expected_record
            }),
        ZkVkDraftOperation::Update => instructions[0]
            .as_any()
            .downcast_ref::<iroha_data_model::isi::verifying_keys::UpdateVerifyingKey>()
            .is_some_and(|instruction| {
                instruction.id.backend.as_str() == backend
                    && instruction.id.name == name
                    && instruction.record == expected_record
            }),
    };
    if !id_matches {
        return Err(eyre!(
            "verifying-key draft transaction payload does not contain the requested registry operation"
        ));
    }
    Ok(draft)
}

fn require_json_object<'a>(
    value: &'a norito::json::Value,
    context: &str,
) -> Result<&'a norito::json::Map> {
    value
        .as_object()
        .ok_or_else(|| eyre!("{context} must be a JSON object"))
}

fn require_json_backend_field<'a>(
    object: &'a norito::json::Map,
    field: &str,
    context: &str,
) -> Result<&'a str> {
    let backend = object
        .get(field)
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre!("{context} must be a string"))?;
    require_verifier_backend_registry_label_v1(backend, context)
}

fn require_json_non_empty_string_field<'a>(
    object: &'a norito::json::Map,
    field: &str,
    context: &str,
) -> Result<&'a str> {
    let value = object
        .get(field)
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre!("{context} must be a string"))?;
    if value.trim().is_empty() {
        return Err(eyre!("{context} must be non-empty"));
    }
    Ok(value)
}

fn require_json_vk_name_field<'a>(
    object: &'a norito::json::Map,
    field: &str,
    context: &str,
) -> Result<&'a str> {
    let value = require_json_non_empty_string_field(object, field, context)?;
    if value.contains(':') {
        return Err(eyre!("{context} must not contain ':'"));
    }
    Ok(value)
}

fn validate_optional_json_non_empty_string_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<()> {
    match object.get(field) {
        None => Ok(()),
        Some(value) if value.is_null() => Ok(()),
        Some(_) => {
            require_json_non_empty_string_field(object, field, context)?;
            Ok(())
        }
    }
}

fn require_json_positive_u32_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<u32> {
    let value = object
        .get(field)
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre!("{context} must be a positive u32"))?;
    if value == 0 || value > u64::from(u32::MAX) {
        return Err(eyre!("{context} must be a positive u32"));
    }
    Ok(u32::try_from(value).expect("value is bounded to u32"))
}

fn validate_optional_json_positive_u32_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<Option<u32>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let value = value
        .as_u64()
        .ok_or_else(|| eyre!("{context} must be a positive u32"))?;
    if value == 0 || value > u64::from(u32::MAX) {
        return Err(eyre!("{context} must be a positive u32"));
    }
    Ok(Some(u32::try_from(value).expect("value is bounded to u32")))
}

fn validate_optional_json_u32_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<Option<u32>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let value = value
        .as_u64()
        .ok_or_else(|| eyre!("{context} must be a u32"))?;
    if value > u64::from(u32::MAX) {
        return Err(eyre!("{context} must be a u32"));
    }
    Ok(Some(u32::try_from(value).expect("value is bounded to u32")))
}

fn require_json_hex32_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<String> {
    let value = object
        .get(field)
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre!("{context} must be a 32-byte hex string"))?;
    normalize_hex32_lower(value, context)
}

fn validate_optional_json_hex32_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<Option<String>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let value = value
        .as_str()
        .ok_or_else(|| eyre!("{context} must be a 32-byte hex string"))?;
    Ok(Some(normalize_hex32_lower(value, context)?))
}

fn validate_optional_json_status_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<()> {
    let Some(value) = object.get(field) else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let status = value
        .as_str()
        .ok_or_else(|| eyre!("{context} must be a string"))?;
    if !matches!(status, "Proposed" | "Active" | "Withdrawn") {
        return Err(eyre!("{context} must be Proposed, Active, or Withdrawn"));
    }
    Ok(())
}

fn validate_optional_json_height_range(object: &norito::json::Map, context: &str) -> Result<()> {
    let activation = validate_optional_json_u64_field(
        object,
        "activation_height",
        &format!("{context}.activation_height"),
    )?;
    let withdraw = validate_optional_json_u64_field(
        object,
        "withdraw_height",
        &format!("{context}.withdraw_height"),
    )?;
    if let (Some(activation), Some(withdraw)) = (activation, withdraw)
        && withdraw < activation
    {
        return Err(eyre!(
            "{context}.withdraw_height must be greater than or equal to {context}.activation_height"
        ));
    }
    Ok(())
}

fn validate_optional_json_u64_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<Option<u64>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_u64()
        .ok_or_else(|| eyre!("{context} must be a non-negative integer"))
        .map(Some)
}

fn validate_optional_json_vk_submission_bytes(
    object: &norito::json::Map,
    backend: &str,
    context: &str,
) -> Result<()> {
    let commitment_hex = validate_optional_json_hex32_field(
        object,
        "commitment_hex",
        &format!("{context}.commitment_hex"),
    )?;
    let vk_len =
        validate_optional_json_positive_u32_field(object, "vk_len", &format!("{context}.vk_len"))?;
    let vk_bytes = validate_optional_json_base64_bytes_field(
        object,
        "vk_bytes",
        &format!("{context}.vk_bytes"),
    )?;
    match (vk_bytes.as_ref(), commitment_hex.as_ref()) {
        (None, None) => {
            return Err(eyre!(
                "{context} must provide either vk_bytes or commitment_hex"
            ));
        }
        (None, Some(_)) if vk_len.is_none() => {
            return Err(eyre!(
                "{context}.vk_len is required when vk_bytes is omitted"
            ));
        }
        _ => {}
    }
    if let Some(bytes) = vk_bytes.as_ref() {
        if let Some(expected_len) = vk_len {
            let actual_len = u32::try_from(bytes.len())
                .map_err(|_| eyre!("{context}.vk_bytes length must fit u32"))?;
            if expected_len != actual_len {
                return Err(eyre!("{context}.vk_len must match vk_bytes length"));
            }
        }
        if let Some(commitment_hex) = commitment_hex.as_ref() {
            let expected = zk_vk_commitment_hex(backend, bytes)?;
            if &expected != commitment_hex {
                return Err(eyre!(
                    "{context}.commitment_hex must match domain-separated SHA-256 of backend and vk_bytes"
                ));
            }
        }
    }
    Ok(())
}

fn validate_optional_json_base64_bytes_field(
    object: &norito::json::Map,
    field: &str,
    context: &str,
) -> Result<Option<Vec<u8>>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let value = value
        .as_str()
        .ok_or_else(|| eyre!("{context} must be a base64 string"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .wrap_err_with(|| format!("{context} must be valid base64"))?;
    if bytes.is_empty() {
        return Err(eyre!("{context} must not be empty"));
    }
    if bytes.len() > u32::MAX as usize {
        return Err(eyre!("{context} length must fit in a u32"));
    }
    Ok(Some(bytes))
}

fn zk_vk_commitment_hex(backend: &str, bytes: &[u8]) -> Result<String> {
    let backend_len = u64::try_from(backend.len()).wrap_err("backend length must fit in u64")?;
    let bytes_len = u64::try_from(bytes.len()).wrap_err("vk_bytes length must fit in u64")?;
    let mut hasher = Sha256::new();
    hasher.update(b"iroha:zk:v1:vk");
    hasher.update(backend_len.to_be_bytes());
    hasher.update(backend.as_bytes());
    hasher.update(bytes_len.to_be_bytes());
    hasher.update(bytes);
    Ok(hex::encode(hasher.finalize()))
}

fn require_json_vk_ref(
    object: &norito::json::Map,
    context: &str,
    expected_backend: Option<&str>,
) -> Result<()> {
    let vk_ref = object
        .get("vk_ref")
        .and_then(norito::json::Value::as_object)
        .ok_or_else(|| eyre!("{context}.vk_ref must be a JSON object"))?;
    let backend =
        require_json_backend_field(vk_ref, "backend", &format!("{context}.vk_ref.backend"))?;
    if let Some(expected) = expected_backend
        && backend != expected
    {
        return Err(eyre!(
            "{context}.vk_ref.backend must match {context}.backend"
        ));
    }
    require_json_non_empty_string_field(vk_ref, "name", &format!("{context}.vk_ref.name"))?;
    Ok(())
}

fn require_verifier_backend_registry_label_v1<'a>(
    backend: &'a str,
    context: &str,
) -> Result<&'a str> {
    if !is_verifier_backend_registry_label_v1(backend) {
        return Err(eyre!(
            "{context} is not an exact supported verifier-registry label: `{backend}`"
        ));
    }
    Ok(backend)
}

fn is_verifier_backend_registry_label_v1(backend: &str) -> bool {
    iroha_data_model::zk::is_verifier_backend_registry_label_v1(backend)
}

fn normalize_hex32_lower(value: &str, context: &str) -> Result<String> {
    normalize_hex_lower::<32>(value, context)
}

fn normalize_hex_lower<const N: usize>(value: &str, context: &str) -> Result<String> {
    let value = value.trim();
    let hex_value = value.strip_prefix("0x").unwrap_or(value);
    let bytes = hex::decode(hex_value)
        .wrap_err_with(|| format!("{context} must be a {N}-byte hex string"))?;
    if bytes.len() != N {
        return Err(eyre!("{context} must be a {N}-byte hex string"));
    }
    Ok(hex::encode(bytes))
}

fn validate_canonical_standard_base64(
    value: &str,
    max_decoded_bytes: usize,
    context: &str,
) -> Result<()> {
    let max_encoded_bytes = max_decoded_bytes
        .saturating_mul(4)
        .div_ceil(3)
        .saturating_add(4);
    if value.is_empty() || value.len() > max_encoded_bytes {
        return Err(eyre!("{context} must encode 1..={max_decoded_bytes} bytes"));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value)
        .wrap_err_with(|| format!("{context} must use padded standard base64"))?;
    if decoded.is_empty() || decoded.len() > max_decoded_bytes {
        return Err(eyre!("{context} must encode 1..={max_decoded_bytes} bytes"));
    }
    if base64::engine::general_purpose::STANDARD.encode(&decoded) != value {
        return Err(eyre!("{context} must use canonical padded standard base64"));
    }
    Ok(())
}

fn require_non_empty_path_segment<'a>(value: &'a str, context: &str) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(eyre!("{context} must be a non-empty string"));
    }
    Ok(trimmed)
}

/// Filters for `/v1/sorafs/pin` listing endpoint.
#[derive(Debug, Default, Clone)]
pub struct SorafsPinListFilter<'a> {
    /// Maximum number of manifests to return.
    pub limit: Option<u32>,
    /// Offset for pagination.
    pub offset: Option<u32>,
    /// Optional status filter (`pending`, `approved`, `retired`).
    pub status: Option<&'a str>,
}

impl SorafsPinListFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U32("offset", self.offset),
                OptionalQueryParam::Text("status", self.status),
            ],
        )
    }
}

/// Filters for `/v1/sorafs/aliases` listing endpoint.
#[derive(Debug, Default, Clone)]
pub struct SorafsAliasListFilter<'a> {
    /// Maximum number of aliases to return.
    pub limit: Option<u32>,
    /// Offset for pagination.
    pub offset: Option<u32>,
    /// Optional namespace filter.
    pub namespace: Option<&'a str>,
    /// Optional manifest digest filter (hex-encoded).
    pub manifest_digest: Option<&'a str>,
}

impl SorafsAliasListFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U32("offset", self.offset),
                OptionalQueryParam::Text("namespace", self.namespace),
                OptionalQueryParam::Text("manifest_digest", self.manifest_digest),
            ],
        )
    }
}

/// Filters for `/v1/sorafs/replication` listing endpoint.
#[derive(Debug, Default, Clone)]
pub struct SorafsReplicationListFilter<'a> {
    /// Maximum number of replication orders to return.
    pub limit: Option<u32>,
    /// Offset for pagination.
    pub offset: Option<u32>,
    /// Optional status filter (`pending`, `completed`, `expired`).
    pub status: Option<&'a str>,
    /// Optional manifest digest filter (hex-encoded).
    pub manifest_digest: Option<&'a str>,
}

impl SorafsReplicationListFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U32("offset", self.offset),
                OptionalQueryParam::Text("status", self.status),
                OptionalQueryParam::Text("manifest_digest", self.manifest_digest),
            ],
        )
    }
}

/// Optional finalized-block anchor shared by authoritative `SoraFS` repair reads.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsRepairFinalizedAnchor<'a> {
    /// Non-zero finalized block height.
    pub expected_finalized_height: Option<u64>,
    /// Canonical lowercase finalized block hash.
    pub expected_finalized_block_hash_hex: Option<&'a str>,
}

impl SorafsRepairFinalizedAnchor<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::U64(
                    "expected_finalized_height",
                    self.expected_finalized_height,
                ),
                OptionalQueryParam::Text(
                    "expected_finalized_block_hash_hex",
                    self.expected_finalized_block_hash_hex,
                ),
            ],
        )
    }
}

/// Filters for the finalized `/v1/sorafs/audit/repair/tasks` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsRepairTasksFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsRepairFinalizedAnchor<'a>,
    /// Bounded page size (1 through 500).
    pub limit: Option<u32>,
    /// Canonical lowercase exclusive task-id cursor.
    pub after_task_id_hex: Option<&'a str>,
}

impl SorafsRepairTasksFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            self.finalized.apply(req),
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::Text("after_task_id_hex", self.after_task_id_hex),
            ],
        )
    }
}

/// Filters for the finalized `/v1/sorafs/audit/repair/events` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsRepairEventsFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsRepairFinalizedAnchor<'a>,
    /// Bounded page size (1 through 500).
    pub limit: Option<u32>,
    /// Exclusive event sequence; all four `after_*` fields must be supplied together.
    pub after_sequence: Option<u64>,
    /// Committing block height for the exclusive cursor.
    pub after_block_height: Option<u64>,
    /// Canonical lowercase committing block hash for the exclusive cursor.
    pub after_block_hash_hex: Option<&'a str>,
    /// Event index within the committing block.
    pub after_event_index: Option<u32>,
}

impl SorafsRepairEventsFilter<'_> {
    fn apply(&self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            self.finalized.apply(req),
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U64("after_sequence", self.after_sequence),
                OptionalQueryParam::U64("after_block_height", self.after_block_height),
                OptionalQueryParam::Text("after_block_hash_hex", self.after_block_hash_hex),
                OptionalQueryParam::U32("after_event_index", self.after_event_index),
            ],
        )
    }
}

/// Filters for `/v1/sorafs/moderation/quarantine` listing endpoint.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsModerationQuarantineFilter {
    /// Maximum number of quarantine records to return.
    pub limit: Option<u32>,
}

impl SorafsModerationQuarantineFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Filters for `/v1/sorafs/moderation/model-registry` listing endpoint.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsModerationModelRegistryFilter {
    /// Maximum number of registry records to return from each registry section.
    pub limit: Option<u32>,
}

impl SorafsModerationModelRegistryFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Filters for `/v1/sorafs/moderation/ballots` listing endpoint.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsModerationBallotsFilter {
    /// Maximum number of ballots, commits, and reveals to return.
    pub limit: Option<u32>,
}

impl SorafsModerationBallotsFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Filters for `/v1/sorafs/moderation/ballots/events` listing endpoint.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsModerationBallotEventsFilter {
    /// Optional event sequence to resume from.
    pub since: Option<u64>,
    /// Maximum number of events to return.
    pub limit: Option<u32>,
}

impl SorafsModerationBallotEventsFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(
            req,
            &[
                OptionalQueryParam::U64("since", self.since),
                OptionalQueryParam::U32("limit", self.limit),
            ],
        )
    }
}

/// Filters for `SoraFS` transparency readback endpoints.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsTransparencyReadbackFilter {
    /// Maximum number of records to return.
    pub limit: Option<u32>,
}

impl SorafsTransparencyReadbackFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Filters for `SoraFS` appeal finance readback endpoints.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsAppealFinanceReadbackFilter {
    /// Maximum number of records to return.
    pub limit: Option<u32>,
}

impl SorafsAppealFinanceReadbackFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Optional finalized-block anchor shared by authoritative `SoraFS` reserve reads.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsReserveFinalizedAnchor<'a> {
    /// Non-zero finalized block height.
    pub expected_finalized_height: Option<u64>,
    /// Canonical lowercase finalized block hash.
    pub expected_finalized_block_hash_hex: Option<&'a str>,
}

impl SorafsReserveFinalizedAnchor<'_> {
    fn apply_to_url(self, url: &mut Url) {
        append_url_query(
            url,
            &[
                OptionalQueryParam::U64(
                    "expected_finalized_height",
                    self.expected_finalized_height,
                ),
                OptionalQueryParam::Text(
                    "expected_finalized_block_hash_hex",
                    self.expected_finalized_block_hash_hex,
                ),
            ],
        );
    }
}

/// Filters for the finalized `/v1/sorafs/reserve/providers` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsReserveProvidersReadbackFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsReserveFinalizedAnchor<'a>,
    /// Maximum number of provider records to return.
    pub limit: Option<u32>,
    /// Canonical lowercase exclusive provider-id cursor.
    pub after_provider_id_hex: Option<&'a str>,
}

impl SorafsReserveProvidersReadbackFilter<'_> {
    fn apply_to_url(self, url: &mut Url) {
        self.finalized.apply_to_url(url);
        append_url_query(
            url,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::Text("after_provider_id_hex", self.after_provider_id_hex),
            ],
        );
    }
}

/// Filters for the finalized `/v1/sorafs/reserve/movements` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsReserveMovementReadbackFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsReserveFinalizedAnchor<'a>,
    /// Maximum number of movement records to return.
    pub limit: Option<u32>,
    /// Canonical lowercase exclusive movement-id cursor.
    pub after_movement_id_hex: Option<&'a str>,
}

impl SorafsReserveMovementReadbackFilter<'_> {
    fn apply_to_url(self, url: &mut Url) {
        self.finalized.apply_to_url(url);
        append_url_query(
            url,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::Text("after_movement_id_hex", self.after_movement_id_hex),
            ],
        );
    }
}

/// Filters for the finalized `/v1/sorafs/reserve/appeals` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsReserveAppealReadbackFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsReserveFinalizedAnchor<'a>,
    /// Maximum number of appeal records to return.
    pub limit: Option<u32>,
    /// Canonical lowercase exclusive appeal-id cursor.
    pub after_appeal_id_hex: Option<&'a str>,
}

impl SorafsReserveAppealReadbackFilter<'_> {
    fn apply_to_url(self, url: &mut Url) {
        self.finalized.apply_to_url(url);
        append_url_query(
            url,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::Text("after_appeal_id_hex", self.after_appeal_id_hex),
            ],
        );
    }
}

/// Filters for the finalized `/v1/sorafs/reserve/events` page.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsReserveEventsReadbackFilter<'a> {
    /// Optional finalized-block anchor.
    pub finalized: SorafsReserveFinalizedAnchor<'a>,
    /// Maximum number of committed events to return.
    pub limit: Option<u32>,
    /// Exclusive event sequence; all four `after_*` fields must be supplied together.
    pub after_sequence: Option<u64>,
    /// Committing block height for the exclusive cursor.
    pub after_block_height: Option<u64>,
    /// Canonical lowercase committing block hash for the exclusive cursor.
    pub after_block_hash_hex: Option<&'a str>,
    /// Event index within the committing block.
    pub after_event_index: Option<u32>,
}

impl SorafsReserveEventsReadbackFilter<'_> {
    fn apply_to_url(self, url: &mut Url) {
        self.finalized.apply_to_url(url);
        append_url_query(
            url,
            &[
                OptionalQueryParam::U32("limit", self.limit),
                OptionalQueryParam::U64("after_sequence", self.after_sequence),
                OptionalQueryParam::U64("after_block_height", self.after_block_height),
                OptionalQueryParam::Text("after_block_hash_hex", self.after_block_hash_hex),
                OptionalQueryParam::U32("after_event_index", self.after_event_index),
            ],
        );
    }
}

const SORAFS_HEDGING_BILLING_MAX_PAGE_ITEMS_V1: u16 = 100;
const SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1: usize = 1024 * 1024;
const SORAFS_BILLING_STATEMENT_RESPONSE_MAX_BYTES_V1: usize = 22 * 1024 * 1024;

fn require_nonzero_lower_hex32<'a>(value: &'a str, context: &str) -> Result<&'a str> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(eyre!(
            "{context} must be exactly 64 lowercase hexadecimal characters"
        ));
    }
    if value.bytes().all(|byte| byte == b'0') {
        return Err(eyre!("{context} must be non-zero"));
    }
    Ok(value)
}

fn require_sorafs_hedging_billing_page_limit(limit: u16) -> Result<u16> {
    if !(1..=SORAFS_HEDGING_BILLING_MAX_PAGE_ITEMS_V1).contains(&limit) {
        return Err(eyre!(
            "SoraFS hedging/billing page limit must be within 1..={SORAFS_HEDGING_BILLING_MAX_PAGE_ITEMS_V1}"
        ));
    }
    Ok(limit)
}

/// Required exact-checkpoint filter for an owner-isolated billing statement page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsBillingStatementListFilter<'a> {
    /// Non-zero canonical lowercase checkpoint fingerprint.
    pub expected_checkpoint_fingerprint_hex: &'a str,
    /// Optional exclusive non-zero canonical lowercase statement identifier.
    pub after_statement_id_hex: Option<&'a str>,
    /// Required bounded page size in the inclusive range 1 through 100.
    pub limit: u16,
}

impl SorafsBillingStatementListFilter<'_> {
    fn apply_to_url(self, url: &mut Url) -> Result<()> {
        let checkpoint = require_nonzero_lower_hex32(
            self.expected_checkpoint_fingerprint_hex,
            "expected checkpoint fingerprint",
        )?;
        let limit = require_sorafs_hedging_billing_page_limit(self.limit)?;
        url.query_pairs_mut()
            .append_pair("expected_checkpoint_fingerprint", checkpoint);
        if let Some(after) = self.after_statement_id_hex {
            url.query_pairs_mut().append_pair(
                "after_statement_id",
                require_nonzero_lower_hex32(after, "after statement identifier")?,
            );
        }
        url.query_pairs_mut()
            .append_pair("limit", &limit.to_string());
        Ok(())
    }
}

/// Required exact-checkpoint filter for finalized hedging projection pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsHedgingProjectionFilter<'a> {
    /// Non-zero canonical lowercase checkpoint fingerprint.
    pub expected_checkpoint_fingerprint_hex: &'a str,
    /// Optional exclusive non-zero canonical lowercase projection cursor.
    pub after_hex: Option<&'a str>,
    /// Required bounded page size in the inclusive range 1 through 100.
    pub limit: u16,
}

impl SorafsHedgingProjectionFilter<'_> {
    fn apply_to_url(self, url: &mut Url) -> Result<()> {
        let checkpoint = require_nonzero_lower_hex32(
            self.expected_checkpoint_fingerprint_hex,
            "expected checkpoint fingerprint",
        )?;
        let limit = require_sorafs_hedging_billing_page_limit(self.limit)?;
        url.query_pairs_mut()
            .append_pair("expected_checkpoint_fingerprint", checkpoint);
        if let Some(after) = self.after_hex {
            url.query_pairs_mut().append_pair(
                "after",
                require_nonzero_lower_hex32(after, "hedging projection cursor")?,
            );
        }
        url.query_pairs_mut()
            .append_pair("limit", &limit.to_string());
        Ok(())
    }
}

/// Filters for `/v1/sorafs/moderation/screening-results` listing endpoint.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsModerationScreeningResultsFilter {
    /// Maximum number of screening records to return.
    pub limit: Option<u32>,
}

impl SorafsModerationScreeningResultsFilter {
    fn apply(self, req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        apply_request_query(req, &[OptionalQueryParam::U32("limit", self.limit)])
    }
}

/// Request body for submitting authenticated moderation screening evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsModerationScreeningResultRequest<'a> {
    /// Non-zero 32-byte idempotency key encoded as hexadecimal.
    pub idempotency_key_hex: &'a str,
    /// Canonical authority kind: `signed_result` or `committee_aggregate`.
    pub evidence_kind: &'a str,
    /// Canonical padded standard-base64 Norito signed result or aggregate.
    pub authority_b64: &'a str,
    /// Complete canonical signed-member inventory for a committee aggregate.
    pub committee_member_results_b64: &'a [String],
}

/// Request body for marking one local moderation quarantine record reviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsModerationQuarantineReviewRequest<'a> {
    /// Operator identity recorded in the local checkpoint.
    pub reviewed_by: &'a str,
    /// Unix timestamp in seconds; omitted values let Torii apply server time.
    pub reviewed_at_unix: Option<u64>,
    /// Optional operator notes recorded with the transition.
    pub notes: Option<&'a str>,
}

/// Request body for releasing one reviewed local moderation quarantine record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsModerationQuarantineReleaseRequest<'a> {
    /// Release authority identity recorded in the local checkpoint.
    pub release_authority: &'a str,
    /// Unix timestamp in seconds; omitted values let Torii apply server time.
    pub released_at_unix: Option<u64>,
    /// Optional release notes recorded with the transition.
    pub notes: Option<&'a str>,
}

/// Request body for sealing one local moderation quarantine payload object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SorafsModerationQuarantineObjectStoreRequest<'a> {
    /// Plaintext payload bytes. Torii stores standard base64 in JSON.
    pub payload: &'a [u8],
    /// Unix timestamp in seconds; omitted values let Torii apply server time.
    pub captured_at_unix: Option<u64>,
    /// Optional content type label recorded with the object.
    pub content_type: Option<&'a str>,
    /// Optional object notes recorded with the object.
    pub notes: Option<&'a str>,
}

/// Optional overrides supplied when requesting a `SoraFS` stream token.
#[derive(Debug, Default, Clone, Copy)]
pub struct SorafsTokenOverrides {
    /// Override the default TTL (seconds) configured on the gateway.
    pub ttl_secs: Option<u64>,
    /// Override the maximum concurrent stream budget.
    pub max_streams: Option<u16>,
    /// Override the sustained throughput limit (bytes per second).
    pub rate_limit_bytes: Option<u64>,
    /// Override the allowed requests per minute.
    pub requests_per_minute: Option<u32>,
}

/// Optional tuning knobs applied when orchestrating `SoraFS` gateway fetches.
#[derive(Debug, Default, Clone)]
pub struct SorafsGatewayFetchOptions {
    /// Maximum retry attempts per chunk before aborting the session.
    pub retry_budget: Option<usize>,
    /// Hard cap on the number of providers used in a session.
    pub max_peers: Option<usize>,
    /// Override the telemetry region label emitted with orchestrator metrics.
    pub telemetry_region: Option<String>,
    /// Override the default `soranet-first` transport policy. Use
    /// [`TransportPolicy::DirectOnly`] only when staging a downgrade or when a compliance policy
    /// temporarily forbids relay use; pass [`TransportPolicy::SoranetStrict`] to require PQ relays.
    pub transport_policy: Option<TransportPolicy>,
    /// Override the staged anonymity policy applied to `SoraNet` providers (defaults to Stage A / `anon-guard-pq`).
    pub anonymity_policy: Option<AnonymityPolicy>,
    /// Optional guard cache describing pinned `SoraNet` relays.
    pub guard_set: Option<GuardSet>,
    /// Optional `SoraNet` directory describing the available relays.
    pub relay_directory: Option<RelayDirectory>,
    /// Optional write-mode hint to tighten PQ requirements (e.g., uploads).
    pub write_mode_hint: Option<WriteModeHint>,
    /// Overrides forcing a specific transport/anonymity stage for this request.
    pub policy_override: PolicyOverride,
    /// Optional scoreboard controls used for adoption evidence.
    pub scoreboard: Option<SorafsGatewayScoreboardOptions>,
    /// Expected cache version advertised by successful gateway responses.
    pub expected_cache_version: Option<String>,
}

/// Scoreboard persistence and evaluation overrides for gateway fetches.
#[derive(Debug, Default, Clone)]
pub struct SorafsGatewayScoreboardOptions {
    /// Persist the scoreboard JSON artefact to the provided path.
    pub persist_path: Option<PathBuf>,
    /// Override the Unix timestamp (seconds) used when evaluating adverts.
    pub now_unix_secs: Option<u64>,
    /// Optional metadata blob (serialized as JSON) persisted alongside the scoreboard entries.
    pub metadata: Option<JsonValue>,
    /// Human-readable label describing the telemetry stream that produced the scoreboard snapshot.
    pub telemetry_source_label: Option<String>,
}

/// Response returned after submitting a DA ingest request via [`Client::submit_da_blob`].
#[derive(Debug, Clone)]
pub struct DaIngestSubmitResult {
    /// Status string reported by Torii (typically `accepted`).
    pub status: String,
    /// Whether the submission reused an existing manifest/sequence pair.
    pub duplicate: bool,
    /// Parsed ingest receipt, when the server returns one.
    pub receipt: Option<DaIngestReceipt>,
    /// Rendered JSON form of the receipt for logging/persistence.
    pub receipt_json: Option<String>,
    /// Optional PDP commitment advertised via the `sora-pdp-commitment` header.
    pub pdp_commitment: Option<PdpCommitmentV1>,
    /// Canonical client blob identifier bound to the payload.
    pub client_blob_id: BlobDigest,
    /// Raw payload length in bytes.
    pub payload_len: usize,
}

/// File-system artefacts emitted when persisting DA ingest requests/results.
#[derive(Debug, Clone)]
pub struct DaIngestPersistedPaths {
    /// Path to the Norito-encoded ingest request.
    pub request_raw: PathBuf,
    /// Path to the rendered ingest request JSON.
    pub request_json: PathBuf,
    /// Path to the Norito-encoded receipt, when present.
    pub receipt_raw: Option<PathBuf>,
    /// Path to the rendered receipt JSON, when present.
    pub receipt_json: Option<PathBuf>,
    /// Path to the response header JSON (e.g., PDP commitment), when present.
    pub response_headers_json: Option<PathBuf>,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
struct DaIngestResponsePayload {
    status: String,
    duplicate: bool,
    receipt: Option<DaIngestReceipt>,
}

/// Aggregated artefacts returned by [`Client::prove_da_availability`].
#[derive(Debug, Clone)]
pub struct DaAvailabilityProof {
    /// Manifest/chunk plan bundle used for verification.
    pub manifest: DaManifestBundle,
    /// Detailed orchestrator session, including chunk receipts and provider telemetry.
    pub fetch_session: SorafsFetchOutcome,
    /// `PoR` summary mirroring `iroha da prove --json-out`.
    pub proof_summary: JsonValue,
    /// Sampling configuration used to derive the proof summary.
    pub proof_config: DaProofConfig,
}

/// File system artefacts produced when persisting a DA availability proof.
#[derive(Debug, Clone)]
pub struct DaAvailabilityProofPersistedPaths {
    /// Paths to the manifest artefacts written to disk.
    pub manifest: DaManifestPersistedPaths,
    /// Path to the assembled payload fetched from the gateway.
    pub payload_path: PathBuf,
    /// Path to the rendered proof summary JSON.
    pub proof_summary_path: PathBuf,
    /// Path to the persisted scoreboard JSON, when enabled.
    pub scoreboard_path: Option<PathBuf>,
}

fn derive_scoreboard_telemetry_label(
    explicit: Option<&str>,
    options: &SorafsGatewayFetchOptions,
    chain_id: &ChainId,
) -> String {
    if let Some(label) = explicit {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(region) = options.telemetry_region.as_deref() {
        let trimmed = region.trim();
        if !trimmed.is_empty() {
            return format!("region:{trimmed}");
        }
    }
    format!("chain:{chain_id}")
}

fn base_scoreboard_metadata() -> JsonMap {
    let mut map = JsonMap::new();
    map.insert("version".into(), JsonValue::from(env!("CARGO_PKG_VERSION")));
    map.insert("use_scoreboard".into(), JsonValue::from(true));
    map.insert("allow_implicit_metadata".into(), JsonValue::from(false));
    map.insert("gateway_manifest_provided".into(), JsonValue::Null);
    map
}

fn ensure_scoreboard_metadata(
    metadata: Option<JsonValue>,
    telemetry_label: Option<&str>,
    assume_now: u64,
) -> JsonValue {
    let mut map = match metadata {
        Some(JsonValue::Object(map)) => map,
        Some(other) => return other,
        None => base_scoreboard_metadata(),
    };
    let insert_if_absent = |map: &mut JsonMap, key: &str, value: JsonValue| match map.get(key) {
        Some(existing) if !existing.is_null() => {}
        _ => {
            map.insert(key.into(), value);
        }
    };
    insert_if_absent(&mut map, "assume_now", JsonValue::from(assume_now));
    if let Some(label) = telemetry_label
        && !label.is_empty()
    {
        insert_if_absent(&mut map, "telemetry_source", JsonValue::from(label));
    }
    JsonValue::Object(map)
}

fn annotate_scoreboard_with_gateway_context(
    metadata: &mut JsonValue,
    gateway_config: &SorafsGatewayFetchConfig,
) {
    let JsonValue::Object(map) = metadata else {
        return;
    };

    let manifest_id = gateway_config.manifest_id_hex.trim().to_ascii_lowercase();
    map.insert("gateway_manifest_id".into(), JsonValue::from(manifest_id));

    let manifest_cid_value =
        gateway_config
            .expected_manifest_cid_hex
            .as_deref()
            .map_or(JsonValue::Null, |cid| {
                let trimmed = cid.trim();
                if trimmed.is_empty() {
                    JsonValue::Null
                } else {
                    JsonValue::from(trimmed.to_ascii_lowercase())
                }
            });
    map.insert("gateway_manifest_cid".into(), manifest_cid_value);

    map.insert(
        "gateway_manifest_provided".into(),
        JsonValue::from(gateway_config.manifest_envelope_b64.is_some()),
    );
}

fn normalize_storage_ticket_hex(value: &str) -> Result<String> {
    let trimmed = value
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if trimmed.len() != 64 {
        return Err(eyre!(
            "storage ticket must contain 64 hexadecimal characters (got {})",
            trimmed.len()
        ));
    }
    hex::decode(trimmed).map_err(|err| eyre!("invalid storage ticket hex: {err}"))?;
    Ok(trimmed.to_ascii_lowercase())
}

fn normalize_message_id_hex(value: &str) -> Result<String> {
    let value = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    if value.len() != 64 {
        return Err(eyre!(
            "message id must contain 64 hexadecimal characters (got {})",
            value.len()
        ));
    }
    let decoded = hex::decode(value).map_err(|err| eyre!("invalid message id: {err}"))?;
    if decoded.iter().all(|byte| *byte == 0) {
        return Err(eyre!("message id must not be zero"));
    }
    Ok(value.to_ascii_lowercase())
}

/// Aggregated portfolio totals returned by the UAID portfolio endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UaidPortfolioTotals {
    /// Number of ledger accounts referencing the UAID.
    pub accounts: u64,
    /// Total count of non-zero asset positions across those accounts.
    pub positions: u64,
}

/// Asset position grouped under a UAID-backed account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidPortfolioAsset {
    /// Concrete canonical asset identifier.
    pub asset_id: String,
    /// Canonical asset definition identifier.
    pub asset_definition_id: String,
    /// Norito numeric quantity (string encoded to preserve precision).
    pub quantity: String,
}

/// Account entry returned by the UAID portfolio endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidPortfolioAccount {
    /// Ledger account identifier.
    pub account_id: String,
    /// Optional human-readable label attached to the account.
    pub label: Option<String>,
    /// Sorted list of asset positions held by the account.
    pub assets: Vec<UaidPortfolioAsset>,
}

/// Dataspace slice aggregating UAID holdings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidPortfolioDataspace {
    /// Numeric dataspace identifier.
    pub dataspace_id: u64,
    /// Optional dataspace alias resolved from the catalog.
    pub dataspace_alias: Option<String>,
    /// Accounts bound to the UAID inside this dataspace.
    pub accounts: Vec<UaidPortfolioAccount>,
}

/// Response returned by `/v1/accounts/{uaid}/portfolio`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidPortfolioResponse {
    /// Canonical UAID literal (`uaid:<64-hex>`).
    pub uaid: String,
    /// Aggregated totals spanning every dataspace.
    pub totals: UaidPortfolioTotals,
    /// Dataspace-specific holdings.
    pub dataspaces: Vec<UaidPortfolioDataspace>,
}

/// Dataspace bindings entry returned by `/v1/space-directory/uaids/{uaid}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidBindingsDataspace {
    /// Dataspace identifier.
    pub dataspace_id: u64,
    /// Optional alias assigned to the dataspace.
    pub dataspace_alias: Option<String>,
    /// Accounts within the dataspace that reference the UAID.
    pub accounts: Vec<String>,
}

/// Response returned by `/v1/space-directory/uaids/{uaid}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidBindingsResponse {
    /// Canonical UAID literal (`uaid:<64-hex>`).
    pub uaid: String,
    /// Dataspace bindings tracked by the Space Directory.
    pub dataspaces: Vec<UaidBindingsDataspace>,
}

/// Snapshot returned by `/v1/explorer/accounts/{account_id}/qr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerAccountQrSnapshot {
    /// Canonical account identifier (I105).
    pub canonical_id: String,
    /// Rendered literal (I105).
    pub literal: String,
    /// I105 prefix for the network.
    pub network_prefix: u16,
    /// QR error-correction label (`L`, `M`, `Q`, `H`).
    pub error_correction: String,
    /// Module width/height in pixels.
    pub modules: u32,
    /// QR version number reported by the renderer.
    pub qr_version: u8,
    /// Inline SVG payload for direct embedding.
    pub svg: String,
}

impl ExplorerAccountQrSnapshot {
    fn from_value(value: JsonValue) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("explorer account qr response must be an object"));
        };
        let canonical_id = require_string(
            map.get("canonical_id"),
            "explorer account qr response.canonical_id",
        )?
        .to_owned();
        let literal =
            require_string(map.get("literal"), "explorer account qr response.literal")?.to_owned();
        let network_prefix = parse_required_u64(
            map.get("network_prefix"),
            "explorer account qr response.network_prefix",
        )?;
        let network_prefix = u16::try_from(network_prefix).map_err(|_| {
            eyre!(
                "explorer account qr response.network_prefix must fit in a u16 (got {network_prefix})"
            )
        })?;
        let modules =
            parse_required_u64(map.get("modules"), "explorer account qr response.modules")?;
        let modules = u32::try_from(modules).map_err(|_| {
            eyre!("explorer account qr response.modules must fit in a u32 (got {modules})")
        })?;
        let qr_version = parse_required_u64(
            map.get("qr_version"),
            "explorer account qr response.qr_version",
        )?;
        let qr_version = u8::try_from(qr_version).map_err(|_| {
            eyre!("explorer account qr response.qr_version must fit in a u8 (got {qr_version})")
        })?;
        let error_correction = require_string(
            map.get("error_correction"),
            "explorer account qr response.error_correction",
        )?
        .to_owned();
        let svg = require_string(map.get("svg"), "explorer account qr response.svg")?.to_owned();
        Ok(Self {
            canonical_id,
            literal,
            network_prefix,
            error_correction,
            modules,
            qr_version,
            svg,
        })
    }
}

/// Query parameters accepted by the UAID portfolio endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UaidPortfolioQuery {
    /// Optional exact asset-id filter.
    pub asset_id: Option<String>,
}

impl UaidPortfolioQuery {
    fn apply(&self, mut builder: DefaultRequestBuilder) -> Result<DefaultRequestBuilder> {
        if let Some(asset_id) = self.asset_id.as_deref() {
            let normalized = iroha_data_model::asset::AssetId::parse_literal(asset_id)
                .map_err(|err| eyre!("uaid portfolio query.asset_id is invalid: {err}"))?
                .to_string();
            builder = builder.param("asset_id", &normalized);
        }
        Ok(builder)
    }
}

/// Query parameters accepted by the UAID bindings endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UaidBindingsQuery;

impl UaidBindingsQuery {
    fn apply(self, builder: DefaultRequestBuilder) -> DefaultRequestBuilder {
        let _ = self;
        builder
    }
}

/// Revocation metadata attached to a manifest lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidManifestRevocation {
    /// Epoch when the manifest was revoked.
    pub epoch: u64,
    /// Optional reason string supplied by governance.
    pub reason: Option<String>,
}

/// Lifecycle summary attached to a UAID manifest record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidManifestLifecycle {
    /// Epoch when the manifest became active.
    pub activated_epoch: Option<u64>,
    /// Epoch when the manifest expired (if scheduled).
    pub expired_epoch: Option<u64>,
    /// Revocation metadata when the manifest was explicitly denied.
    pub revocation: Option<UaidManifestRevocation>,
}

/// Manifest status reported by `/v1/space-directory/uaids/{uaid}/manifests`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UaidManifestStatus {
    /// Manifest is pending activation.
    Pending,
    /// Manifest is currently active.
    Active,
    /// Manifest reached its expiry epoch.
    Expired,
    /// Manifest was revoked before expiry (deny wins).
    Revoked,
}

impl UaidManifestStatus {
    fn from_str(raw: &str, context: &str) -> Result<Self> {
        match raw {
            "Pending" => Ok(Self::Pending),
            "Active" => Ok(Self::Active),
            "Expired" => Ok(Self::Expired),
            "Revoked" => Ok(Self::Revoked),
            _ => Err(eyre!(
                "{context} must be Pending, Active, Expired, or Revoked"
            )),
        }
    }
}

/// Filter for `/v1/space-directory/uaids/{uaid}/manifests`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UaidManifestStatusFilter {
    /// Return only active manifests.
    Active,
    /// Return pending/expired/revoked manifests.
    Inactive,
    /// Return every manifest regardless of lifecycle.
    All,
}

impl UaidManifestStatusFilter {
    fn as_query_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::All => "all",
        }
    }
}

/// Query parameters accepted by the UAID manifest endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UaidManifestQuery {
    /// Optional dataspace filter.
    pub dataspace_id: Option<u64>,
    /// Optional lifecycle filter.
    pub status: Option<UaidManifestStatusFilter>,
    /// Maximum number of manifests to return.
    pub limit: Option<u32>,
    /// Number of manifests to skip before collecting results.
    pub offset: Option<u32>,
}

impl UaidManifestQuery {
    fn apply(&self, mut builder: DefaultRequestBuilder) -> DefaultRequestBuilder {
        if let Some(id) = self.dataspace_id {
            builder = builder.param("dataspace", &id);
        }
        if let Some(status) = self.status {
            builder = builder.param("status", status.as_query_str());
        }
        if let Some(limit) = self.limit {
            builder = builder.param("limit", &limit);
        }
        if let Some(offset) = self.offset {
            builder = builder.param("offset", &offset);
        }
        builder
    }
}

/// UAID manifest entry returned by `/v1/space-directory/uaids/{uaid}/manifests`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidManifestRecord {
    /// Dataspace identifier.
    pub dataspace_id: u64,
    /// Optional dataspace alias resolved from the catalog.
    pub dataspace_alias: Option<String>,
    /// Canonical manifest digest (hex string).
    pub manifest_hash: String,
    /// Lifecycle status.
    pub status: UaidManifestStatus,
    /// Lifecycle metadata emitted by the Space Directory.
    pub lifecycle: UaidManifestLifecycle,
    /// Accounts bound to the manifest.
    pub accounts: Vec<String>,
    /// Canonical manifest payload.
    pub manifest: AssetPermissionManifest,
}

/// Response returned by `/v1/space-directory/uaids/{uaid}/manifests`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaidManifestsResponse {
    /// Canonical UAID literal (`uaid:<64-hex>`).
    pub uaid: String,
    /// Optional total count returned by Torii when pagination is enabled.
    pub total: Option<u64>,
    /// Manifest entries visible to the caller.
    pub manifests: Vec<UaidManifestRecord>,
}

impl UaidPortfolioResponse {
    fn from_value(value: JsonValue) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("uaid portfolio response must be an object"));
        };
        let uaid_raw = require_string(map.get("uaid"), "uaid portfolio response.uaid")?;
        let uaid = canonicalize_uaid_literal(uaid_raw, "uaid portfolio response.uaid")?;

        let totals = match map.get("totals") {
            Some(JsonValue::Object(obj)) => {
                let accounts = parse_optional_u64(
                    obj.get("accounts"),
                    "uaid portfolio response.totals.accounts",
                )?
                .unwrap_or(0);
                let positions = parse_optional_u64(
                    obj.get("positions"),
                    "uaid portfolio response.totals.positions",
                )?
                .unwrap_or(0);
                UaidPortfolioTotals {
                    accounts,
                    positions,
                }
            }
            Some(JsonValue::Null) | None => UaidPortfolioTotals {
                accounts: 0,
                positions: 0,
            },
            Some(_) => {
                return Err(eyre!(
                    "uaid portfolio response.totals must be an object when present"
                ));
            }
        };

        let dataspace_entries =
            owned_array(map.get("dataspaces"), "uaid portfolio response.dataspaces")?;
        let dataspaces = dataspace_entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                UaidPortfolioDataspace::from_value(
                    entry,
                    &format!("uaid portfolio response.dataspaces[{index}]"),
                )
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(Self {
            uaid,
            totals,
            dataspaces,
        })
    }
}

impl UaidPortfolioDataspace {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let dataspace_id =
            parse_required_u64(map.get("dataspace_id"), &format!("{context}.dataspace_id"))?;
        let dataspace_alias = parse_optional_string(
            map.get("dataspace_alias"),
            &format!("{context}.dataspace_alias"),
        )?;
        let account_entries = owned_array(map.get("accounts"), &format!("{context}.accounts"))?;
        let accounts = account_entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                UaidPortfolioAccount::from_value(entry, &format!("{context}.accounts[{index}]"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            dataspace_id,
            dataspace_alias,
            accounts,
        })
    }
}

impl UaidPortfolioAccount {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let account_id =
            require_string(map.get("account_id"), &format!("{context}.account_id"))?.to_owned();
        let label = parse_optional_string(map.get("label"), &format!("{context}.label"))?;
        let asset_entries = owned_array(map.get("assets"), &format!("{context}.assets"))?;
        let assets = asset_entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                UaidPortfolioAsset::from_value(entry, &format!("{context}.assets[{index}]"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            account_id,
            label,
            assets,
        })
    }
}

impl UaidPortfolioAsset {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let asset_id =
            require_string(map.get("asset_id"), &format!("{context}.asset_id"))?.to_owned();
        let asset_definition_id = require_string(
            map.get("asset_definition_id"),
            &format!("{context}.asset_definition_id"),
        )?
        .to_owned();
        let quantity =
            require_string(map.get("quantity"), &format!("{context}.quantity"))?.to_owned();
        Ok(Self {
            asset_id,
            asset_definition_id,
            quantity,
        })
    }
}

impl UaidBindingsResponse {
    fn from_value(value: JsonValue) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("uaid bindings response must be an object"));
        };
        let uaid_raw = require_string(map.get("uaid"), "uaid bindings response.uaid")?;
        let uaid = canonicalize_uaid_literal(uaid_raw, "uaid bindings response.uaid")?;
        let dataspace_entries =
            owned_array(map.get("dataspaces"), "uaid bindings response.dataspaces")?;
        let dataspaces = dataspace_entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                UaidBindingsDataspace::from_value(
                    entry,
                    &format!("uaid bindings response.dataspaces[{index}]"),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { uaid, dataspaces })
    }
}

impl UaidBindingsDataspace {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let dataspace_id =
            parse_required_u64(map.get("dataspace_id"), &format!("{context}.dataspace_id"))?;
        let dataspace_alias = parse_optional_string(
            map.get("dataspace_alias"),
            &format!("{context}.dataspace_alias"),
        )?;
        let accounts = string_array(map.get("accounts"), &format!("{context}.accounts"))?;
        Ok(Self {
            dataspace_id,
            dataspace_alias,
            accounts,
        })
    }
}

impl UaidManifestsResponse {
    fn from_value(value: JsonValue) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("uaid manifests response must be an object"));
        };
        let uaid_raw = require_string(map.get("uaid"), "uaid manifests response.uaid")?;
        let uaid = canonicalize_uaid_literal(uaid_raw, "uaid manifests response.uaid")?;
        let total = parse_optional_u64(map.get("total"), "uaid manifests response.total")?;
        let manifest_entries =
            owned_array(map.get("manifests"), "uaid manifests response.manifests")?;
        let manifests = manifest_entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                UaidManifestRecord::from_value(
                    entry,
                    &format!("uaid manifests response.manifests[{index}]"),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            uaid,
            total,
            manifests,
        })
    }
}

impl UaidManifestRecord {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let dataspace_id =
            parse_required_u64(map.get("dataspace_id"), &format!("{context}.dataspace_id"))?;
        let dataspace_alias = parse_optional_string(
            map.get("dataspace_alias"),
            &format!("{context}.dataspace_alias"),
        )?;
        let manifest_hash_raw = require_string(
            map.get("manifest_hash"),
            &format!("{context}.manifest_hash"),
        )?;
        let manifest_hash =
            canonicalize_hex32_literal(manifest_hash_raw, &format!("{context}.manifest_hash"))?;
        let status_raw = require_string(map.get("status"), &format!("{context}.status"))?;
        let status = UaidManifestStatus::from_str(status_raw, &format!("{context}.status"))?;
        let lifecycle_value = map
            .get("lifecycle")
            .cloned()
            .unwrap_or_else(|| JsonValue::Object(JsonMap::new()));
        let lifecycle =
            UaidManifestLifecycle::from_value(lifecycle_value, &format!("{context}.lifecycle"))?;
        let accounts = string_array(map.get("accounts"), &format!("{context}.accounts"))?;
        let manifest_value = map
            .get("manifest")
            .ok_or_else(|| eyre!("{context}.manifest is missing"))?;
        let manifest = parse_manifest(manifest_value, &format!("{context}.manifest"))?;
        Ok(Self {
            dataspace_id,
            dataspace_alias,
            manifest_hash,
            status,
            lifecycle,
            accounts,
            manifest,
        })
    }
}

impl UaidManifestLifecycle {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let activated_epoch = parse_optional_u64(
            map.get("activated_epoch"),
            &format!("{context}.activated_epoch"),
        )?;
        let expired_epoch = parse_optional_u64(
            map.get("expired_epoch"),
            &format!("{context}.expired_epoch"),
        )?;
        let revocation = match map.get("revocation") {
            Some(JsonValue::Null) | None => None,
            Some(other) => Some(UaidManifestRevocation::from_value(
                other.clone(),
                &format!("{context}.revocation"),
            )?),
        };
        Ok(Self {
            activated_epoch,
            expired_epoch,
            revocation,
        })
    }
}

impl UaidManifestRevocation {
    fn from_value(value: JsonValue, context: &str) -> Result<Self> {
        let JsonValue::Object(map) = value else {
            return Err(eyre!("{context} must be an object"));
        };
        let epoch = parse_required_u64(map.get("epoch"), &format!("{context}.epoch"))?;
        let reason = parse_optional_string(map.get("reason"), &format!("{context}.reason"))?;
        Ok(Self { epoch, reason })
    }
}

fn canonicalize_uaid_literal(literal: &str, context: &str) -> Result<String> {
    let trimmed = literal.trim();
    if trimmed.is_empty() {
        return Err(eyre!("{context} must be a non-empty UAID literal"));
    }
    let uaid = UniversalAccountId::from_str(trimmed).wrap_err_with(|| {
        format!("{context} must be `uaid:<hex>` or a 64-hex digest with LSB set to 1")
    })?;
    Ok(uaid.to_string())
}

fn canonicalize_hex32_literal(literal: &str, context: &str) -> Result<String> {
    let trimmed = literal.trim();
    if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(eyre!(
            "{context} must contain exactly 64 hexadecimal characters"
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn validate_multisig_response(response: &MultisigResponse) -> Result<()> {
    if !response.ok {
        return Err(eyre!("multisig response.ok must be true"));
    }

    for (field, value) in [
        (
            "multisig response.instructions_hash",
            &response.instructions_hash,
        ),
        ("multisig response.tx_hash_hex", &response.tx_hash_hex),
        (
            "multisig response.executed_tx_hash_hex",
            &response.executed_tx_hash_hex,
        ),
    ] {
        if let Some(value) = value {
            canonicalize_hex32_literal(value, field)?;
        }
    }

    if let Some(value) = &response.signing_message_b64 {
        let literal = value.trim();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(literal)
            .map_err(|err| eyre!("multisig response.signing_message_b64 must be base64: {err}"))?;
        if decoded.is_empty() {
            return Err(eyre!(
                "multisig response.signing_message_b64 must not decode to empty bytes"
            ));
        }
    }

    Ok(())
}

fn validate_multisig_read_selector(
    multisig_account_id: Option<&iroha_data_model::account::AccountId>,
    multisig_account_alias: Option<&str>,
) -> Result<()> {
    match (multisig_account_id, multisig_account_alias) {
        (Some(_), None) => Ok(()),
        (None, Some(alias)) if !alias.is_empty() && alias.trim() == alias => Ok(()),
        (None, Some(_)) => Err(eyre!(
            "multisig_account_alias must be an exact non-empty canonical literal"
        )),
        _ => Err(eyre!(
            "exactly one of multisig_account_id or multisig_account_alias must be set"
        )),
    }
}

fn validate_multisig_proposal_read_selector(
    proposal_id: Option<&str>,
    instructions_hash: Option<&str>,
) -> Result<()> {
    let literal = match (proposal_id, instructions_hash) {
        (Some(value), None) | (None, Some(value)) => value,
        _ => {
            return Err(eyre!(
                "exactly one of proposal_id or instructions_hash must be set"
            ));
        }
    };
    if literal.is_empty() || literal.trim() != literal {
        return Err(eyre!(
            "proposal selector must be an exact non-empty canonical instruction hash"
        ));
    }
    let parsed = literal
        .parse::<iroha_crypto::HashOf<Vec<iroha_data_model::isi::InstructionBox>>>()
        .wrap_err("proposal selector must be a canonical instruction hash")?;
    if parsed.to_string() != literal {
        return Err(eyre!(
            "proposal selector must use canonical lowercase instruction-hash encoding"
        ));
    }
    Ok(())
}

fn require_string<'a>(value: Option<&'a JsonValue>, context: &str) -> Result<&'a str> {
    match value {
        Some(JsonValue::String(text)) => Ok(text),
        Some(other) => Err(eyre!("{context} must be a string (got {other:?})")),
        None => Err(eyre!("{context} is missing")),
    }
}

fn parse_optional_string(value: Option<&JsonValue>, context: &str) -> Result<Option<String>> {
    match value {
        Some(JsonValue::String(text)) => Ok(Some(text.to_owned())),
        Some(JsonValue::Null) | None => Ok(None),
        Some(other) => Err(eyre!(
            "{context} must be a string when present (got {other:?})"
        )),
    }
}

fn signed_transaction_schema_hash_hex() -> String {
    hex::encode(<SignedTransaction as norito::core::NoritoSerialize>::schema_hash())
}

fn parse_signed_transaction_schema_hash_hex(
    capabilities: &JsonValue,
) -> core::result::Result<String, TransactionSchemaCompatibilityError> {
    let expected = signed_transaction_schema_hash_hex();
    let field = "node capabilities signed_transaction_schema_hash_hex";
    let advertised = match parse_optional_string(
        capabilities.get("signed_transaction_schema_hash_hex"),
        field,
    ) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return Err(TransactionSchemaCompatibilityError::Missing { expected });
        }
        Err(err) => {
            return Err(TransactionSchemaCompatibilityError::Invalid {
                expected,
                actual: None,
                details: err.to_string(),
            });
        }
    };

    if advertised.len() != 32 {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must be 32 lowercase hex chars"
                .to_string(),
        });
    }
    if !advertised.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must contain only hex digits".to_string(),
        });
    }
    if advertised.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(TransactionSchemaCompatibilityError::Invalid {
            expected,
            actual: Some(advertised),
            details: "signed_transaction_schema_hash_hex must be lowercase hex".to_string(),
        });
    }

    if advertised == expected {
        Ok(advertised)
    } else {
        Err(TransactionSchemaCompatibilityError::Mismatch {
            expected,
            actual: advertised,
        })
    }
}

fn parse_required_u64(value: Option<&JsonValue>, context: &str) -> Result<u64> {
    let Some(raw) = value else {
        return Err(eyre!("{context} is missing"));
    };
    parse_u64(raw, context)
}

fn parse_optional_u64(value: Option<&JsonValue>, context: &str) -> Result<Option<u64>> {
    match value {
        Some(JsonValue::Null) | None => Ok(None),
        Some(other) => parse_u64(other, context).map(Some),
    }
}

fn parse_u64(value: &JsonValue, context: &str) -> Result<u64> {
    match value {
        JsonValue::Number(number) => number
            .as_u64()
            .ok_or_else(|| eyre!("{context} must be a non-negative integer")),
        JsonValue::String(text) => text
            .parse::<u64>()
            .wrap_err_with(|| format!("{context} must be a non-negative integer string")),
        other => Err(eyre!(
            "{context} must be a non-negative integer (got {other:?})"
        )),
    }
}

fn owned_array(value: Option<&JsonValue>, context: &str) -> Result<Vec<JsonValue>> {
    match value {
        Some(JsonValue::Array(items)) => Ok(items.clone()),
        Some(JsonValue::Null) | None => Ok(Vec::new()),
        Some(other) => Err(eyre!("{context} must be an array (got {other:?})")),
    }
}

fn string_array(value: Option<&JsonValue>, context: &str) -> Result<Vec<String>> {
    let entries = owned_array(value, context)?;
    entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            JsonValue::String(text) => Ok(text),
            other => Err(eyre!("{context}[{index}] must be a string (got {other:?})")),
        })
        .collect()
}

fn parse_manifest(value: &JsonValue, context: &str) -> Result<AssetPermissionManifest> {
    norito::json::from_value(value.clone())
        .wrap_err_with(|| format!("{context} must be a valid AssetPermissionManifest"))
}

/// Alias binding supplied when registering a `SoraFS` pin manifest.
#[derive(Debug, Clone, Copy)]
pub struct SorafsPinAlias<'a> {
    /// Namespace portion of the alias (for example `sora`).
    pub namespace: &'a str,
    /// Local name bound within the namespace (for example `docs`).
    pub name: &'a str,
    /// Alias proof payload supplied as raw bytes; the client encodes it as canonical padded base64.
    pub proof: &'a [u8],
}

/// Arguments required to register a `SoraFS` manifest with the pin registry.
#[derive(Clone, Copy)]
pub struct SorafsPinRegisterArgs<'a> {
    /// Exact canonical Norito `ManifestV1` bytes to register.
    pub manifest_payload: &'a [u8],
    /// Epoch at which the registration was submitted.
    pub submitted_epoch: u64,
    /// Optional alias binding to attach to the manifest entry.
    pub alias: Option<SorafsPinAlias<'a>>,
    /// Optional predecessor manifest hash when rotating registrations.
    pub successor_of: Option<[u8; 32]>,
}

const SORAFS_PIN_REGISTER_MAX_ALIAS_SEGMENT_BYTES: usize = 128;
const SORAFS_PIN_REGISTER_MAX_ALIAS_PROOF_BYTES: usize = 1024 * 1024;

/// Canonical `SoraFS` moderation command route for a caller-signed native transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SorafsModerationCommandRoute {
    /// `SubmitSorafsModerationAppeal`.
    SubmitAppeal,
    /// `RegisterSorafsModerationJurorEligibility`.
    RegisterEligibility,
    /// `FinalizeSorafsModerationSortition`.
    FinalizeSortition,
    /// `AcceptSorafsModerationJurorAssignment`.
    AcceptAssignment,
    /// `ActivateSorafsModerationCase`.
    ActivateCase,
    /// `SubmitSorafsModerationCommit`.
    SubmitCommit,
    /// `RaiseSorafsModerationChallenge`.
    RaiseChallenge,
    /// `ResolveSorafsModerationChallenge`.
    ResolveChallenge,
    /// `SubmitSorafsModerationReveal`.
    SubmitReveal,
    /// `FinalizeSorafsModerationCase`.
    FinalizeCase,
}

impl SorafsModerationCommandRoute {
    fn path(self) -> &'static str {
        match self {
            Self::SubmitAppeal => "v1/sorafs/moderation/ballots",
            Self::RegisterEligibility => "v1/sorafs/moderation/ballots/eligibility",
            Self::FinalizeSortition => "v1/sorafs/moderation/ballots/sortition",
            Self::AcceptAssignment => "v1/sorafs/moderation/ballots/assignments/accept",
            Self::ActivateCase => "v1/sorafs/moderation/ballots/activate",
            Self::SubmitCommit => "v1/sorafs/moderation/ballots/commits",
            Self::RaiseChallenge => "v1/sorafs/moderation/ballots/challenges",
            Self::ResolveChallenge => "v1/sorafs/moderation/ballots/challenges/resolve",
            Self::SubmitReveal => "v1/sorafs/moderation/ballots/reveals",
            Self::FinalizeCase => "v1/sorafs/moderation/ballots/tally",
        }
    }
}

/// Canonical `SoraFS` repair command route for a caller-signed native transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SorafsRepairCommandRoute {
    /// `SubmitSorafsRepairTask`.
    Report,
    /// `ApplySorafsRepairTaskAction::Escalate`.
    Slash,
    /// `ApplySorafsRepairTaskAction::Claim`.
    Claim,
    /// `ApplySorafsRepairTaskAction::Renew`.
    Heartbeat,
    /// `ApplySorafsRepairTaskAction::Complete`.
    Complete,
    /// `ApplySorafsRepairTaskAction::Fail`.
    Fail,
    /// `SubmitSorafsRepairAppeal`.
    Appeal,
}

impl SorafsRepairCommandRoute {
    fn path(self) -> &'static str {
        match self {
            Self::Report => "v1/sorafs/audit/repair/report",
            Self::Slash => "v1/sorafs/audit/repair/slash",
            Self::Claim => "v1/sorafs/audit/repair/claim",
            Self::Heartbeat => "v1/sorafs/audit/repair/heartbeat",
            Self::Complete => "v1/sorafs/audit/repair/complete",
            Self::Fail => "v1/sorafs/audit/repair/fail",
            Self::Appeal => "v1/sorafs/audit/repair/appeal",
        }
    }
}

/// Canonical `SoraFS` reserve command route for a caller-signed native transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SorafsReserveCommandRoute {
    /// `RequestSorafsReserveMovement::TopUp`.
    TopUp,
    /// `RequestSorafsReserveMovement::Withdrawal`.
    Withdrawal,
    /// `DecideSorafsReserveMovement` for the exact route-bound movement.
    MovementDecision([u8; 32]),
    /// `DrawSorafsReserveCredit`.
    CreditDraw,
    /// `RepaySorafsReserveCredit`.
    CreditRepay,
    /// `SubmitSorafsReserveAppeal`.
    Appeal,
    /// `DecideSorafsReserveAppeal` for the exact route-bound appeal.
    AppealDecision([u8; 32]),
}

impl SorafsReserveCommandRoute {
    fn path(self) -> String {
        match self {
            Self::TopUp => "v1/sorafs/reserve/top-up".to_owned(),
            Self::Withdrawal => "v1/sorafs/reserve/withdraw".to_owned(),
            Self::MovementDecision(movement_id) => format!(
                "v1/sorafs/reserve/movements/{}/decision",
                hex::encode(movement_id)
            ),
            Self::CreditDraw => "v1/sorafs/reserve/credit/draw".to_owned(),
            Self::CreditRepay => "v1/sorafs/reserve/credit/repay".to_owned(),
            Self::Appeal => "v1/sorafs/reserve/appeals".to_owned(),
            Self::AppealDecision(appeal_id) => format!(
                "v1/sorafs/reserve/appeals/{}/decision",
                hex::encode(appeal_id)
            ),
        }
    }
}

/// Errors returned when executing a `SoraFS` orchestrated fetch.
#[derive(Debug, Error)]
pub enum SorafsFetchError {
    /// Wrapper around gateway/orchestrator failures.
    #[error(transparent)]
    Orchestrator(#[from] sorafs_orchestrator::GatewayOrchestratorError),
}

/// Errors raised when the Torii node's data model version is incompatible.
#[derive(Debug, Error, Clone)]
pub enum DataModelCompatibilityError {
    /// Node capabilities did not include `data_model_version`.
    #[error("Torii node did not advertise data_model_version; expected {expected}")]
    Missing {
        /// The client data model version.
        expected: u32,
    },
    /// Node data model version does not match the client's.
    #[error("Torii node data_model_version {actual} does not match client version {expected}")]
    Mismatch {
        /// The client data model version.
        expected: u32,
        /// The node data model version.
        actual: u32,
    },
    /// Node data model version payload could not be parsed.
    #[error("Torii node data_model_version is invalid ({details}); expected {expected}")]
    Invalid {
        /// The client data model version.
        expected: u32,
        /// Details about the invalid payload.
        details: String,
    },
}

/// Errors raised when the Torii node's signed-transaction schema hash is incompatible.
#[derive(Debug, Error, Clone)]
pub enum TransactionSchemaCompatibilityError {
    /// Node capabilities did not include `signed_transaction_schema_hash_hex`.
    #[error("Torii node did not advertise signed_transaction_schema_hash_hex; expected {expected}")]
    Missing {
        /// The client `SignedTransaction` schema hash.
        expected: String,
    },
    /// Node signed transaction schema hash does not match the client's.
    #[error(
        "Torii node signed_transaction_schema_hash_hex {actual} does not match client schema {expected}"
    )]
    Mismatch {
        /// The client `SignedTransaction` schema hash.
        expected: String,
        /// The node `SignedTransaction` schema hash.
        actual: String,
    },
    /// Node signed transaction schema hash payload could not be parsed.
    #[error(
        "Torii node signed_transaction_schema_hash_hex is invalid ({details}); expected {expected}"
    )]
    Invalid {
        /// The client `SignedTransaction` schema hash.
        expected: String,
        /// The node-advertised value when present.
        actual: Option<String>,
        /// Details about the invalid payload.
        details: String,
    },
}

/// Cached compatibility state for the Torii node.
#[derive(Debug, Clone)]
pub enum DataModelCompatibility {
    /// Compatibility check has not been performed yet.
    Unchecked,
    /// Node data model version matches the client.
    Compatible,
    /// Node data model version and signed transaction schema hash both match the client.
    SubmitCompatible,
    /// Node data model version is incompatible.
    Incompatible(DataModelCompatibilityError),
    /// Node signed transaction schema hash is incompatible for submissions.
    SchemaIncompatible(TransactionSchemaCompatibilityError),
}

type DataModelCompatibilityState = Arc<Mutex<DataModelCompatibility>>;

#[derive(Clone, Copy)]
enum CompatibilityScope {
    DataModel,
    TransactionSubmit,
}

#[derive(Clone, Copy)]
enum ResponseMediaType {
    Json,
    Norito,
}

fn data_model_compatibility_cache_key(
    chain: &ChainId,
    torii_url: &Url,
    account: &AccountId,
) -> String {
    format!("{chain}|{}|{account}", torii_url.as_str())
}

fn shared_data_model_compatibility_state(
    chain: &ChainId,
    torii_url: &Url,
    account: &AccountId,
) -> DataModelCompatibilityState {
    static CACHE: OnceLock<Mutex<HashMap<String, Weak<Mutex<DataModelCompatibility>>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = data_model_compatibility_cache_key(chain, torii_url, account);

    let mut guard = cache.lock().expect("data model compatibility cache lock");
    if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
        return existing;
    }

    let state = Arc::new(Mutex::new(DataModelCompatibility::Unchecked));
    guard.insert(key, Arc::downgrade(&state));
    state
}

/// Filters for `/v1/sumeragi/evidence` listing endpoint.
#[derive(Debug, Default, Clone)]
pub struct SumeragiEvidenceListFilter<'a> {
    /// Maximum number of entries to return (server caps at 1000).
    pub limit: Option<u32>,
    /// Offset into the persisted evidence list.
    pub offset: Option<u32>,
    /// Optional filter by evidence kind (`DoublePrepare`, `InvalidQc`, etc.).
    pub kind: Option<&'a str>,
}

impl SumeragiEvidenceListFilter<'_> {
    fn apply(&self, mut req: DefaultRequestBuilder) -> DefaultRequestBuilder {
        for (key, value) in self.param_entries() {
            req = req.param(key, &value);
        }
        req
    }

    fn param_entries(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::with_capacity(3);
        if let Some(limit) = self.limit {
            out.push(("limit", limit.to_string()));
        }
        if let Some(offset) = self.offset {
            out.push(("offset", offset.to_string()));
        }
        if let Some(kind) = self.kind {
            out.push(("kind", kind.to_string()));
        }
        out
    }
}

/// Phantom struct that handles Transaction API HTTP response
#[derive(Clone, Copy)]
struct TransactionResponseHandler;

impl TransactionResponseHandler {
    fn handle(resp: &Response<Vec<u8>>) -> Result<()> {
        if matches!(resp.status(), StatusCode::OK | StatusCode::ACCEPTED) {
            Ok(())
        } else {
            Err(
                ResponseReport::with_msg("Unexpected transaction response", resp)
                    .unwrap_or_else(core::convert::identity)
                    .into(),
            )
        }
    }
}

fn async_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .expect("Failed to build async HTTP client")
    })
}

async fn async_client_response_to_response(
    response: reqwest::Response,
) -> Result<Response<Vec<u8>>> {
    let status = response.status();
    let headers: Vec<_> = response
        .headers()
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let body = response
        .bytes()
        .await
        .wrap_err("Failed to get async response as bytes")?;

    let mut builder = Response::builder().status(status);
    let headers_map = builder
        .headers_mut()
        .ok_or_else(|| eyre!("Failed to get headers map reference."))?;
    for (key, value) in headers {
        headers_map.insert(key, value);
    }
    builder
        .body(body.to_vec())
        .wrap_err("Failed to construct response bytes body")
}

/// Decode a `/status` response body, preferring Norito and falling back to JSON.
fn decode_status_response(resp: &Response<Vec<u8>>) -> Result<Status> {
    if resp.status() != StatusCode::OK {
        return Err(ResponseReport::with_msg("Unexpected status response", resp)
            .unwrap_or_else(core::convert::identity)
            .into());
    }

    let body = resp.body();
    let is_json = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/json"));

    if is_json {
        norito::json::from_slice(body).map_err(Into::into)
    } else {
        decode_from_bytes::<Status>(body)
            .map_err(|err| eyre!("failed to decode status Norito payload: {err}"))
    }
}

/// Decode and validate a `/v1/nexus/lifecycle` status response.
fn decode_lane_lifecycle_status_response(
    resp: &Response<Vec<u8>>,
) -> Result<LaneLifecycleStatusV1> {
    if resp.status() != StatusCode::OK {
        return Err(ResponseReport::with_msg(
            "Unexpected Nexus lane lifecycle status response",
            resp,
        )
        .unwrap_or_else(core::convert::identity)
        .into());
    }

    let is_json = resp
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|content_type| content_type.starts_with(APPLICATION_JSON));
    let status = if is_json {
        norito::json::from_slice::<LaneLifecycleStatusV1>(resp.body())
            .wrap_err("failed to decode Nexus lane lifecycle status JSON")?
    } else {
        decode_from_bytes::<LaneLifecycleStatusV1>(resp.body())
            .map_err(|err| eyre!("failed to decode Nexus lane lifecycle status Norito: {err}"))?
    };
    status
        .validate()
        .wrap_err("invalid Nexus lane lifecycle status")?;
    Ok(status)
}

fn decode_parameters_response(
    resp: &Response<Vec<u8>>,
) -> Result<iroha_data_model::parameter::Parameters> {
    if resp.status() != StatusCode::OK {
        return Err(
            ResponseReport::with_msg("Unexpected parameters response", resp)
                .unwrap_or_else(core::convert::identity)
                .into(),
        );
    }

    norito::json::from_slice(resp.body()).map_err(Into::into)
}

fn require_http_status(
    response: &Response<Vec<u8>>,
    expected: StatusCode,
    action: &str,
) -> Result<()> {
    if response.status() != expected {
        return Err(eyre!(
            "{action} with HTTP status: {}. {}",
            response.status(),
            std::str::from_utf8(response.body()).unwrap_or("")
        ));
    }
    Ok(())
}

fn require_report_status(
    response: &Response<Vec<u8>>,
    expected: StatusCode,
    context: &str,
) -> Result<()> {
    if response.status() != expected {
        return Err(ResponseReport::with_msg(context, response)
            .unwrap_or_else(core::convert::identity)
            .into());
    }
    Ok(())
}

fn parse_http_json_response(
    response: &Response<Vec<u8>>,
    expected: StatusCode,
    action: &str,
) -> Result<JsonValue> {
    require_http_status(response, expected, action)?;
    Ok(norito::json::from_slice(response.body())?)
}

fn require_http_status_brief(
    response: &Response<Vec<u8>>,
    expected: StatusCode,
    action: &str,
) -> Result<()> {
    if response.status() != expected {
        return Err(eyre!(
            "{action}: {} {}",
            response.status(),
            std::str::from_utf8(response.body()).unwrap_or("")
        ));
    }
    Ok(())
}

fn parse_http_json_response_brief(
    response: &Response<Vec<u8>>,
    expected: StatusCode,
    action: &str,
) -> Result<JsonValue> {
    require_http_status_brief(response, expected, action)?;
    Ok(norito::json::from_slice(response.body())?)
}

#[cfg(test)]
fn decode_parameters_for_test(
    resp: &Response<Vec<u8>>,
) -> Result<iroha_data_model::parameter::Parameters> {
    decode_parameters_response(resp)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

fn commit_qc_json_payload(hash_hex: &str, qc_opt: Option<Qc>) -> norito::json::Value {
    use norito::json::{Map, Value};
    let mut map = Map::new();
    map.insert(
        "subject_block_hash".into(),
        Value::from(hash_hex.to_string()),
    );
    if let Some(qc) = qc_opt {
        let validator_set = Value::Array(
            qc.validator_set
                .iter()
                .map(|peer| Value::from(peer.to_string()))
                .collect(),
        );
        let mut qc_map = Map::new();
        qc_map.insert("phase".into(), Value::from(format!("{:?}", qc.phase)));
        qc_map.insert(
            "parent_state_root".into(),
            Value::from(format!("{}", qc.parent_state_root)),
        );
        qc_map.insert(
            "post_state_root".into(),
            Value::from(format!("{}", qc.post_state_root)),
        );
        qc_map.insert("height".into(), Value::from(qc.height));
        qc_map.insert("view".into(), Value::from(qc.view));
        qc_map.insert("epoch".into(), Value::from(qc.epoch));
        qc_map.insert("mode_tag".into(), Value::from(qc.mode_tag));
        qc_map.insert(
            "validator_set_hash".into(),
            Value::from(format!("{}", qc.validator_set_hash)),
        );
        qc_map.insert(
            "validator_set_hash_version".into(),
            Value::from(qc.validator_set_hash_version),
        );
        qc_map.insert("validator_set".into(), validator_set);
        qc_map.insert(
            "signers_bitmap".into(),
            Value::from(bytes_to_hex(&qc.aggregate.signers_bitmap)),
        );
        qc_map.insert(
            "bls_aggregate_signature".into(),
            Value::from(bytes_to_hex(&qc.aggregate.bls_aggregate_signature)),
        );
        map.insert("commit_qc".into(), Value::Object(qc_map));
    } else {
        map.insert("commit_qc".into(), Value::Null);
    }
    Value::Object(map)
}

fn sumeragi_qc_json_payload(snapshot: SumeragiQcSnapshot) -> norito::json::Value {
    use norito::json::{Map, Value};

    fn entry_to_value(entry: &SumeragiQcEntry) -> Value {
        let mut map = Map::new();
        map.insert("height".into(), Value::from(entry.height));
        map.insert("view".into(), Value::from(entry.view));
        map.insert(
            "subject_block_hash".into(),
            entry
                .subject_block_hash
                .map_or(Value::Null, |h| Value::from(format!("{h}"))),
        );
        Value::Object(map)
    }

    let mut root = Map::new();
    root.insert("highest_qc".into(), entry_to_value(&snapshot.highest_qc));
    root.insert("locked_qc".into(), entry_to_value(&snapshot.locked_qc));
    Value::Object(root)
}

impl Client {
    fn parse_json_ok_response(
        response: &Response<Vec<u8>>,
        context: &'static str,
    ) -> Result<norito::json::Value> {
        require_report_status(response, StatusCode::OK, context)?;
        norito::json::from_slice(response.body())
            .map_err(|error| eyre!("{context}: failed to decode JSON payload: {error}"))
    }

    fn response_content_type(response: &Response<Vec<u8>>) -> &str {
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    fn is_json_content_type(content_type: &str) -> bool {
        let media_type = content_type
            .split(';')
            .next()
            .map(str::trim)
            .unwrap_or_default();
        let media_type_lower = media_type.to_ascii_lowercase();
        media_type.eq_ignore_ascii_case(APPLICATION_JSON)
            || (media_type_lower.starts_with("application/") && media_type_lower.ends_with("+json"))
    }

    fn is_sccp_json_content_type(content_type: &str) -> bool {
        Self::is_exact_json_content_type(content_type)
    }

    fn is_exact_json_content_type(content_type: &str) -> bool {
        content_type
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|media_type| media_type.eq_ignore_ascii_case(APPLICATION_JSON))
    }

    fn is_norito_content_type(content_type: &str) -> bool {
        content_type
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|media_type| media_type.eq_ignore_ascii_case(APPLICATION_NORITO))
    }

    fn require_response_media_type(
        response: &Response<Vec<u8>>,
        expected: ResponseMediaType,
        context: &str,
    ) -> Result<()> {
        let content_type = Self::response_content_type(response);
        let valid = match expected {
            ResponseMediaType::Json => Self::is_exact_json_content_type(content_type),
            ResponseMediaType::Norito => Self::is_norito_content_type(content_type),
        };
        if !valid {
            return Err(eyre!(
                "{context} response has invalid content type {content_type}"
            ));
        }
        Ok(())
    }

    fn parse_typed_json_ok_response<T>(
        response: &Response<Vec<u8>>,
        context: &'static str,
    ) -> Result<T>
    where
        T: norito::json::JsonDeserializeOwned,
    {
        if response.status() != StatusCode::OK && response.status() != StatusCode::ACCEPTED {
            return Err(eyre!(
                "{context}: {} {}",
                response.status(),
                std::str::from_utf8(response.body()).unwrap_or("")
            ));
        }
        let content_type = Self::response_content_type(response);
        if !Self::is_json_content_type(content_type) {
            return Err(eyre!(
                "{context}: invalid content-type `{content_type}` (expected application/json)"
            ));
        }
        norito::json::from_slice(response.body())
            .map_err(|error| eyre!("{context}: failed to decode JSON payload: {error}"))
    }

    fn parse_negotiated_typed_response<T>(
        response: &Response<Vec<u8>>,
        expected_status: StatusCode,
        context: &'static str,
    ) -> Result<T>
    where
        T: norito::json::JsonDeserializeOwned,
        for<'de> T: norito::NoritoDeserialize<'de>,
    {
        if response.status() != expected_status {
            return Err(ResponseReport::with_msg(context, response)
                .unwrap_or_else(core::convert::identity)
                .into());
        }

        let content_type = Self::response_content_type(response);
        let media_type = content_type
            .split(';')
            .next()
            .map(str::trim)
            .unwrap_or_default();
        if Self::is_json_content_type(content_type) {
            return norito::json::from_slice(response.body())
                .map_err(|error| eyre!("{context}: failed to decode JSON payload: {error}"));
        }
        if media_type.eq_ignore_ascii_case(APPLICATION_NORITO) {
            return decode_from_bytes(response.body())
                .map_err(|error| eyre!("{context}: failed to decode Norito payload: {error}"));
        }
        Err(eyre!(
            "{context}: invalid content-type `{content_type}` (expected application/json or application/x-norito)"
        ))
    }

    fn require_lower_hex_32(value: &str, field: &str) -> Result<()> {
        if value.len() == Hash::LENGTH * 2
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Ok(());
        }
        Err(eyre!(
            "{field} must be exactly 64 lowercase hexadecimal characters"
        ))
    }

    fn validate_offline_operation_reference(
        response: &Response<Vec<u8>>,
        reference: &OfflineOperationReference,
        operation_id: &str,
        expected_kind: OfflineOperationKind,
        submitted_at_ms: u64,
    ) -> Result<()> {
        Self::require_lower_hex_32(&reference.operation_id, "operation_id")?;
        if reference.operation_id != operation_id {
            return Err(eyre!(
                "offline operation response id does not match the signed request"
            ));
        }
        if reference.kind != expected_kind || reference.state != OfflineOperationState::Pending {
            return Err(eyre!(
                "offline operation response kind or initial state does not match the request"
            ));
        }
        Self::require_lower_hex_32(&reference.transaction_hash, "transaction_hash")?;
        if reference.submitted_at_ms != submitted_at_ms {
            return Err(eyre!(
                "offline operation response submission time does not match the signed request"
            ));
        }

        let expected_status_uri = format!("/v1/offline/operations/{operation_id}");
        if reference.status_uri != expected_status_uri {
            return Err(eyre!(
                "offline operation response contains a non-canonical status URI"
            ));
        }
        let location = response
            .headers()
            .get(http::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| eyre!("offline operation response is missing Location"))?;
        if location != expected_status_uri {
            return Err(eyre!(
                "offline operation Location does not match the typed status URI"
            ));
        }
        let retry_after = response
            .headers()
            .get(http::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| eyre!("offline operation response has no valid Retry-After"))?;
        let _ = retry_after;
        Ok(())
    }

    fn validate_offline_operation_status(
        status: &OfflineOperationStatus,
        expected_operation_id: &str,
    ) -> Result<()> {
        let (operation_id, transaction_hash, applied_finality) = match status {
            OfflineOperationStatus::Pending {
                operation_id,
                transaction_hash,
                ..
            }
            | OfflineOperationStatus::Rejected {
                operation_id,
                transaction_hash,
                ..
            } => (operation_id, transaction_hash, None),
            OfflineOperationStatus::Applied {
                operation_id,
                result,
            } => {
                let (transaction_hash, finalized_block_height, server_time_ms) = match result {
                    OfflineOperationResult::TopUp(result) => (
                        &result.transaction_hash,
                        result.finalized_block_height,
                        result.server_time_ms,
                    ),
                    OfflineOperationResult::Redeem(result) => (
                        &result.transaction_hash,
                        result.finalized_block_height,
                        result.server_time_ms,
                    ),
                };
                (
                    operation_id,
                    transaction_hash,
                    Some((finalized_block_height, server_time_ms)),
                )
            }
        };
        Self::require_lower_hex_32(operation_id, "operation_id")?;
        if operation_id != expected_operation_id {
            return Err(eyre!(
                "offline operation status id does not match the requested resource"
            ));
        }
        if let Some((finalized_block_height, server_time_ms)) = applied_finality {
            if finalized_block_height == 0 {
                return Err(eyre!(
                    "offline applied result finalized_block_height must be at least 1"
                ));
            }
            if server_time_ms == 0 {
                return Err(eyre!(
                    "offline applied result server_time_ms must be at least 1"
                ));
            }
        }
        Self::require_lower_hex_32(transaction_hash, "transaction_hash")
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each argument names one independent first-release verifier binding or limit"
    )]
    fn validate_offline_readiness_verifier(
        readiness: &OfflineReadiness,
        verifier: Option<&iroha_torii_shared::offline_api::OfflineActiveTransferVerifier>,
        field: &str,
        unavailable_blocker: &str,
        expected_role: &str,
        expected_circuit_id: &str,
        expected_schema_hash: Option<[u8; 32]>,
        max_allowed_proof_bytes: u32,
    ) -> Result<()> {
        let has_unavailable_blocker = readiness
            .blockers
            .iter()
            .any(|blocker| blocker.code == unavailable_blocker);
        let Some(verifier) = verifier else {
            if !has_unavailable_blocker {
                return Err(eyre!(
                    "offline readiness response omitted {field} without a {unavailable_blocker} blocker"
                ));
            }
            return Ok(());
        };
        if has_unavailable_blocker {
            return Err(eyre!(
                "offline readiness response contains both {field} and a {unavailable_blocker} blocker"
            ));
        }
        if verifier.id.backend != "halo2/ipa"
            || verifier.id.name != expected_role
            || verifier.circuit_id != expected_circuit_id
        {
            return Err(eyre!(
                "offline readiness response contains substituted {field} metadata"
            ));
        }
        if verifier.version == 0 {
            return Err(eyre!(
                "offline readiness response selected {field} with version zero"
            ));
        }
        Self::require_lower_hex_32(&verifier.commitment, &format!("{field}.commitment"))?;
        Self::require_lower_hex_32(
            &verifier.public_inputs_schema_hash,
            &format!("{field}.public_inputs_schema_hash"),
        )?;
        if verifier.commitment.bytes().all(|byte| byte == b'0')
            || verifier
                .public_inputs_schema_hash
                .bytes()
                .all(|byte| byte == b'0')
        {
            return Err(eyre!(
                "offline readiness response contains zero {field} metadata"
            ));
        }
        if let Some(expected_schema_hash) = expected_schema_hash
            && verifier.public_inputs_schema_hash != hex::encode(expected_schema_hash)
        {
            return Err(eyre!(
                "offline readiness response contains a substituted {field} public-input schema"
            ));
        }
        if verifier.max_proof_bytes == 0 || verifier.max_proof_bytes > max_allowed_proof_bytes {
            return Err(eyre!(
                "offline readiness response selected {field} with an invalid proof limit"
            ));
        }
        if verifier.activation_height > readiness.evaluated_block_height {
            return Err(eyre!(
                "offline readiness response selected {field} before activation"
            ));
        }
        if verifier.withdrawal_height.is_some_and(|withdrawal_height| {
            withdrawal_height <= verifier.activation_height
                || readiness.evaluated_block_height >= withdrawal_height
        }) {
            return Err(eyre!(
                "offline readiness response selected {field} outside its activation window"
            ));
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the artifact-set verifier keeps its authenticated digest and activation checks ordered"
    )]
    fn validate_offline_readiness_artifact_set(readiness: &OfflineReadiness) -> Result<()> {
        let has_blocker = |code: &str| {
            readiness
                .blockers
                .iter()
                .any(|blocker| blocker.code == code)
        };
        let registry_blocker_count = [
            "recursive_v4_registry_unavailable",
            "recursive_v4_registry_malformed",
        ]
        .into_iter()
        .filter(|code| has_blocker(code))
        .count();
        let recursive_verifiers = (
            readiness.active_recursive_step_eq_verifier.as_ref(),
            readiness.active_recursive_step_ep_verifier.as_ref(),
        );

        let Some(artifact_set) = readiness.artifact_set.as_ref() else {
            if registry_blocker_count != 1 {
                return Err(eyre!(
                    "offline readiness response omitted artifact_set without exactly one authenticated V4 registry blocker"
                ));
            }
            if recursive_verifiers.0.is_some() || recursive_verifiers.1.is_some() {
                return Err(eyre!(
                    "offline readiness response exposes recursive verifiers without an authenticated artifact_set"
                ));
            }
            if readiness.proof_backend_available {
                return Err(eyre!(
                    "offline readiness response exposes a proof backend without an authenticated artifact_set"
                ));
            }
            return Ok(());
        };

        if registry_blocker_count != 0 {
            return Err(eyre!(
                "offline readiness response contains both artifact_set and an authenticated V4 registry blocker"
            ));
        }
        let (Some(vesta_verifier), Some(pallas_verifier)) = recursive_verifiers else {
            return Err(eyre!(
                "offline readiness response contains artifact_set without both recursive verifiers"
            ));
        };
        if !iroha_data_model::offline::is_kagemusha_portable_identifier(&artifact_set.generation) {
            return Err(eyre!(
                "offline readiness response contains an invalid artifact_set generation"
            ));
        }
        let mut artifact_digests = std::collections::BTreeSet::new();
        for (field, digest) in [
            ("manifest_sha256", &artifact_set.manifest_sha256),
            ("release_policy_sha256", &artifact_set.release_policy_sha256),
            (
                "release_attestation_sha256",
                &artifact_set.release_attestation_sha256,
            ),
        ] {
            Self::require_lower_hex_32(digest, &format!("artifact_set.{field}"))?;
            if digest.bytes().all(|byte| byte == b'0') {
                return Err(eyre!(
                    "offline readiness response contains a zero artifact_set.{field} digest"
                ));
            }
            if !artifact_digests.insert(digest.as_str()) {
                return Err(eyre!(
                    "offline readiness response reuses an authenticated artifact digest"
                ));
            }
        }
        if artifact_set.activation_height == 0
            || artifact_set.withdrawal_height <= artifact_set.activation_height
            || readiness.evaluated_block_height < artifact_set.activation_height
            || readiness.evaluated_block_height >= artifact_set.withdrawal_height
        {
            return Err(eyre!(
                "offline readiness response selected artifact_set outside its activation window"
            ));
        }
        if artifact_set.max_proof_bytes == 0
            || artifact_set.max_proof_bytes
                > iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4
        {
            return Err(eyre!(
                "offline readiness response contains an invalid artifact_set proof limit"
            ));
        }
        if artifact_set.asset_scale
            > iroha_data_model::offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
            || readiness.asset_scale != Some(artifact_set.asset_scale)
        {
            return Err(eyre!(
                "offline readiness response artifact_set is not bound to the live asset scale"
            ));
        }
        for (field, verifier) in [
            ("active_recursive_step_eq_verifier", vesta_verifier),
            ("active_recursive_step_ep_verifier", pallas_verifier),
        ] {
            if verifier.activation_height != artifact_set.activation_height
                || verifier.withdrawal_height != Some(artifact_set.withdrawal_height)
                || verifier.max_proof_bytes != artifact_set.max_proof_bytes
            {
                return Err(eyre!(
                    "offline readiness response {field} is not bound to artifact_set"
                ));
            }
        }
        Ok(())
    }

    /// Evaluate whether one asset definition is ready for offline payments.
    ///
    /// A normal not-ready domain state is returned as `Ok` with `ready == false`.
    ///
    /// # Errors
    /// Returns an error for transport failures, non-success responses, malformed negotiated
    /// representations, or a response that is not bound to the requested asset definition.
    #[expect(
        clippy::too_many_lines,
        reason = "the readiness decoder keeps ordered first-release blocker and verifier checks together"
    )]
    pub fn get_offline_readiness(
        &self,
        asset_definition_id: &AssetDefinitionId,
    ) -> Result<OfflineReadiness> {
        let asset_definition_id = asset_definition_id.to_string();
        let mut url = join_torii_url(&self.torii_url, torii_uri::OFFLINE_READINESS);
        url.query_pairs_mut()
            .append_pair("asset_definition_id", &asset_definition_id);
        let response = self.send_builder(
            self.default_request(HttpMethod::GET, url)
                .header("Accept", self.wire_format_preference.accept_header()),
        )?;
        let readiness: OfflineReadiness = Self::parse_negotiated_typed_response(
            &response,
            StatusCode::OK,
            "Failed to evaluate offline readiness",
        )?;
        if readiness.asset_definition_id != asset_definition_id {
            return Err(eyre!(
                "offline readiness response is not bound to the requested asset definition"
            ));
        }
        Self::require_lower_hex_32(&readiness.evaluated_block_hash, "evaluated_block_hash")?;
        if readiness.required_bridge_abi_version
            != iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4
            || readiness.max_hops
                != iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2
        {
            return Err(eyre!(
                "offline readiness response does not describe the first-release Kagemusha contract"
            ));
        }
        let has_blocker = |code: &str| {
            readiness
                .blockers
                .iter()
                .any(|blocker| blocker.code == code)
        };
        let mut blocker_codes = std::collections::BTreeSet::new();
        for blocker in &readiness.blockers {
            let code = blocker.code.as_str();
            if code.is_empty()
                || code.len() > 64
                || !code
                    .as_bytes()
                    .first()
                    .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                || !code.as_bytes()[1..]
                    .iter()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
                || !blocker_codes.insert(code)
            {
                return Err(eyre!(
                    "offline readiness response contains an invalid or duplicate blocker code"
                ));
            }
            let message = blocker.message.as_str();
            let message_chars = message.chars().count();
            if message_chars == 0
                || message_chars > 1_024
                || message
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace)
                || message
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace)
                || message
                    .chars()
                    .any(|character| matches!(character, '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}'))
            {
                return Err(eyre!(
                    "offline readiness response contains an invalid blocker message"
                ));
            }
        }
        let scale_unavailable = has_blocker("asset_scale_unavailable");
        let scale_unsupported = has_blocker("asset_scale_unsupported");
        match readiness.asset_scale {
            None if !scale_unavailable || scale_unsupported => {
                return Err(eyre!(
                    "offline readiness response omitted the live asset scale without exactly the asset_scale_unavailable blocker"
                ));
            }
            Some(scale)
                if scale > iroha_data_model::offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
                    && (!scale_unsupported || scale_unavailable) =>
            {
                return Err(eyre!(
                    "offline readiness response exposes an unsupported asset scale without exactly the asset_scale_unsupported blocker"
                ));
            }
            Some(scale)
                if scale <= iroha_data_model::offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
                    && (scale_unavailable || scale_unsupported) =>
            {
                return Err(eyre!(
                    "offline readiness response has an inconsistent asset scale blocker"
                ));
            }
            _ => {}
        }
        let confidential_proof_limit =
            u32::try_from(iroha_data_model::offline::KAGEMUSHA_TOPUP_SHIELD_MAX_PROOF_BYTES_V2)
                .expect("Kagemusha proof limit fits u32");
        Self::validate_offline_readiness_verifier(
            &readiness,
            readiness.active_transfer_verifier.as_ref(),
            "active_transfer_verifier",
            "transfer_verifier_unavailable",
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
            "halo2/pasta/ipa/confidential-transfer-2x2-merkle16-axiom-poseidon-v3",
            None,
            confidential_proof_limit,
        )?;
        Self::validate_offline_readiness_verifier(
            &readiness,
            readiness.active_topup_shield_verifier.as_ref(),
            "active_topup_shield_verifier",
            "topup_shield_verifier_unavailable",
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
            "halo2/pasta/ipa/kagemusha-topup-shield-merkle16-axiom-poseidon-v3",
            None,
            confidential_proof_limit,
        )?;
        Self::validate_offline_readiness_verifier(
            &readiness,
            readiness.active_unshield_verifier.as_ref(),
            "active_unshield_verifier",
            "unshield_verifier_unavailable",
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
            "halo2/pasta/ipa/confidential-unshield-change-merkle16-axiom-poseidon-v4",
            None,
            confidential_proof_limit,
        )?;
        Self::validate_offline_readiness_verifier(
            &readiness,
            readiness.active_recursive_step_eq_verifier.as_ref(),
            "active_recursive_step_eq_verifier",
            "recursive_step_eq_verifier_unavailable",
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
            None,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4,
        )?;
        Self::validate_offline_readiness_verifier(
            &readiness,
            readiness.active_recursive_step_ep_verifier.as_ref(),
            "active_recursive_step_ep_verifier",
            "recursive_step_ep_verifier_unavailable",
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
            None,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4,
        )?;
        Self::validate_offline_readiness_artifact_set(&readiness)?;
        let mut verifier_ids = std::collections::BTreeSet::new();
        let mut verifier_commitments = std::collections::BTreeSet::new();
        let mut verifier_schema_hashes = std::collections::BTreeSet::new();
        for verifier in [
            readiness.active_transfer_verifier.as_ref(),
            readiness.active_topup_shield_verifier.as_ref(),
            readiness.active_unshield_verifier.as_ref(),
            readiness.active_recursive_step_eq_verifier.as_ref(),
            readiness.active_recursive_step_ep_verifier.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if !verifier_ids.insert((verifier.id.backend.as_str(), verifier.id.name.as_str()))
                || !verifier_commitments.insert(verifier.commitment.as_str())
                || !verifier_schema_hashes.insert(verifier.public_inputs_schema_hash.as_str())
            {
                return Err(eyre!(
                    "offline readiness response reuses verifier identity material across roles"
                ));
            }
        }
        if readiness.proof_backend_available == has_blocker("proof_backend_unavailable") {
            return Err(eyre!(
                "offline readiness response has an inconsistent proof backend blocker"
            ));
        }
        let expected_recursive_lineage_supported = readiness.proof_backend_available
            && readiness.artifact_set.is_some()
            && readiness.active_recursive_step_eq_verifier.is_some()
            && readiness.active_recursive_step_ep_verifier.is_some();
        if readiness.recursive_lineage_supported != expected_recursive_lineage_supported {
            return Err(eyre!(
                "offline readiness response has an inconsistent exact ABI-21 recursive lineage capability"
            ));
        }
        if readiness.recursive_lineage_supported == has_blocker("recursive_lineage_unavailable") {
            return Err(eyre!(
                "offline readiness response has an inconsistent recursive lineage blocker"
            ));
        }
        let expected_ready = readiness.proof_backend_available
            && readiness.recursive_lineage_supported
            && readiness.artifact_set.is_some()
            && readiness.asset_scale.is_some_and(|scale| {
                scale <= iroha_data_model::offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
            })
            && readiness.active_transfer_verifier.is_some()
            && readiness.active_topup_shield_verifier.is_some()
            && readiness.active_unshield_verifier.is_some()
            && readiness.active_recursive_step_eq_verifier.is_some()
            && readiness.active_recursive_step_ep_verifier.is_some()
            && readiness.blockers.is_empty();
        if readiness.ready != expected_ready {
            return Err(eyre!(
                "offline readiness response has an inconsistent complete ABI-21 readiness claim"
            ));
        }
        Ok(readiness)
    }

    /// Submit a signed online-to-offline top-up operation.
    ///
    /// The signed operation ID is also sent as the HTTP idempotency key. Identical retries return
    /// the original operation resource; a changed request under that key is rejected by Torii.
    ///
    /// # Errors
    /// Returns an error when local request binding validation, encoding, transport, response
    /// decoding, or response-to-request binding validation fails.
    pub fn submit_offline_top_up(
        &self,
        request: &OfflineTopUpRequest,
    ) -> Result<OfflineOperationReference> {
        request
            .validate_public_binding()
            .wrap_err("invalid offline top-up request")?;
        self.submit_offline_operation(
            torii_uri::OFFLINE_TOP_UP,
            request,
            request.operation_id,
            request.authorization.issued_at_ms,
            OfflineOperationKind::TopUp,
        )
    }

    /// Submit a signed offline redemption operation.
    ///
    /// The signed operation ID is also sent as the HTTP idempotency key. Identical retries return
    /// the original operation resource; a changed request under that key is rejected by Torii.
    ///
    /// # Errors
    /// Returns an error when local request binding validation, encoding, transport, response
    /// decoding, or response-to-request binding validation fails.
    pub fn submit_offline_redeem(
        &self,
        request: &OfflineRedeemRequest,
    ) -> Result<OfflineOperationReference> {
        request
            .validate_public_binding()
            .wrap_err("invalid offline redemption request")?;
        self.submit_offline_operation(
            torii_uri::OFFLINE_REDEEM,
            request,
            request.operation_id,
            request.authorization.issued_at_ms,
            OfflineOperationKind::Redeem,
        )
    }

    fn submit_offline_operation<T>(
        &self,
        path: &str,
        request: &T,
        operation_id: [u8; 32],
        submitted_at_ms: u64,
        kind: OfflineOperationKind,
    ) -> Result<OfflineOperationReference>
    where
        T: norito::NoritoSerialize,
    {
        if operation_id == [0; 32] {
            return Err(eyre!("offline operation_id must not be zero"));
        }
        let operation_id = bytes_to_hex(&operation_id);
        let body = to_bytes(request).wrap_err("failed to encode offline request as Norito")?;
        let url = join_torii_url(&self.torii_url, path);
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_NORITO)
                .header("Accept", self.wire_format_preference.accept_header())
                .header("Idempotency-Key", &operation_id)
                .body(body),
        )?;
        let reference: OfflineOperationReference = Self::parse_negotiated_typed_response(
            &response,
            StatusCode::ACCEPTED,
            "Failed to submit offline operation",
        )?;
        Self::validate_offline_operation_reference(
            &response,
            &reference,
            &operation_id,
            kind,
            submitted_at_ms,
        )?;
        Ok(reference)
    }

    /// Fetch the current state of one offline operation.
    ///
    /// # Errors
    /// Returns an error for a malformed operation ID, transport failure, non-success response,
    /// malformed negotiated representation, or a response bound to another operation.
    pub fn get_offline_operation_status(
        &self,
        operation_id: &str,
    ) -> Result<OfflineOperationStatus> {
        Self::require_lower_hex_32(operation_id, "operation_id")?;
        let path = torii_uri::OFFLINE_OPERATION.replace("{operation_id}", operation_id);
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_builder(
            self.default_request(HttpMethod::GET, url)
                .header("Accept", self.wire_format_preference.accept_header()),
        )?;
        let status: OfflineOperationStatus = Self::parse_negotiated_typed_response(
            &response,
            StatusCode::OK,
            "Failed to fetch offline operation",
        )?;
        Self::validate_offline_operation_status(&status, operation_id)?;
        Ok(status)
    }

    fn build_evidence_request_body(evidence_hex: &str) -> Result<Vec<u8>> {
        let mut payload = norito::json::Map::new();
        payload.insert(
            "evidence_hex".to_owned(),
            norito::json::Value::from(evidence_hex),
        );
        Ok(norito::json::to_vec(&norito::json::Value::from(payload))?)
    }

    fn evidence_status_payload(status: StatusCode) -> norito::json::Value {
        let mut status_map = norito::json::Map::new();
        status_map.insert(
            "status".to_owned(),
            norito::json::Value::from(status.as_u16()),
        );
        norito::json::Value::from(status_map)
    }

    fn parse_evidence_post_response(response: &Response<Vec<u8>>) -> Result<norito::json::Value> {
        if !matches!(response.status(), StatusCode::OK | StatusCode::ACCEPTED) {
            return Err(
                ResponseReport::with_msg("Failed to submit sumeragi evidence", response)
                    .unwrap_or_else(core::convert::identity)
                    .into(),
            );
        }
        if response.body().is_empty() {
            return Ok(Self::evidence_status_payload(response.status()));
        }
        Ok(norito::json::from_slice(response.body())?)
    }

    /// GET `/v1/sumeragi/status` — consensus status snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_status(&self) -> Result<SumeragiV2Status> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/status");
        let resp = self.send_get_url(url, APPLICATION_NORITO, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get sumeragi status")?;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if content_type.starts_with(APPLICATION_NORITO) {
            let status = decode_from_bytes::<SumeragiV2Status>(resp.body())
                .map_err(|err| eyre!("Failed to decode sumeragi status Norito payload: {err}"))?;
            status
                .validate()
                .map_err(|err| eyre!("Invalid Sumeragi v2 status payload: {err}"))?;
            return Ok(status);
        }
        let status = norito::json::from_slice::<SumeragiV2Status>(resp.body())
            .map_err(|e| eyre!("Failed to decode sumeragi status JSON payload: {e}"))?;
        status
            .validate()
            .map_err(|err| eyre!("Invalid Sumeragi v2 status payload: {err}"))?;
        Ok(status)
    }

    /// GET `/v1/sumeragi/status` — consensus status snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_status_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/status");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get sumeragi status")?;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if content_type.starts_with(APPLICATION_NORITO) {
            match decode_from_bytes::<SumeragiV2Status>(resp.body()) {
                Ok(status) => {
                    status
                        .validate()
                        .map_err(|err| eyre!("Invalid Sumeragi v2 status payload: {err}"))?;
                    return norito::json::to_value(&status)
                        .map_err(|err| eyre!("Failed to render Sumeragi v2 status JSON: {err}"));
                }
                Err(norito_err) => {
                    let status = norito::json::from_slice::<SumeragiV2Status>(resp.body())
                        .map_err(|json_err| {
                            eyre!(
                                "Failed to decode sumeragi status Norito payload: {norito_err}; JSON fallback also failed: {json_err}"
                            )
                        })?;
                    status
                        .validate()
                        .map_err(|err| eyre!("Invalid Sumeragi v2 status payload: {err}"))?;
                    return norito::json::to_value(&status)
                        .map_err(|err| eyre!("Failed to render Sumeragi v2 status JSON: {err}"));
                }
            }
        }
        let status = norito::json::from_slice::<SumeragiV2Status>(resp.body())
            .map_err(|err| eyre!("Failed to decode sumeragi status JSON payload: {err}"))?;
        status
            .validate()
            .map_err(|err| eyre!("Invalid Sumeragi v2 status payload: {err}"))?;
        norito::json::to_value(&status)
            .map_err(|err| eyre!("Failed to render Sumeragi v2 status JSON: {err}"))
    }

    /// GET `/v1/sumeragi/diagnostics` with typed decoding and evidence validation.
    ///
    /// This helper decodes [`SumeragiDiagnosticsStatus`] and rejects malformed
    /// Native AMX receipt groups or participant-application rows as well as
    /// invalid lane relay envelopes (e.g., mismatched settlement hashes or
    /// DA/QC bindings).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, decoding fails, or any
    /// diagnostics evidence fails verification.
    pub fn get_sumeragi_diagnostics(&self) -> Result<SumeragiDiagnosticsStatus> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/diagnostics");
        let resp = self.send_get_url(url, APPLICATION_NORITO, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get sumeragi diagnostics")?;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let wire = if content_type.starts_with(APPLICATION_NORITO) {
            decode_from_bytes::<SumeragiDiagnosticsStatus>(resp.body()).map_err(|err| {
                eyre!("Failed to decode sumeragi diagnostics Norito payload: {err}")
            })?
        } else {
            norito::json::from_slice(resp.body())?
        };
        if let Some(npos) = &wire.npos {
            npos.validate()
                .map_err(|reason| eyre!("Invalid NPoS diagnostics payload: {reason}"))?;
        }
        wire.validate_native_amx_receipts()
            .map_err(|reason| eyre!("Invalid Native AMX receipt diagnostics payload: {reason}"))?;
        wire.validate_native_amx_participant_applications()
            .map_err(|reason| {
                eyre!("Invalid Native AMX participant diagnostics payload: {reason}")
            })?;
        wire.validate_autonomous_lane_executions()
            .map_err(|reason| eyre!("Invalid autonomous lane diagnostics payload: {reason}"))?;
        for envelope in &wire.lane_relay_envelopes {
            envelope
                .verify()
                .map_err(|err| eyre!("Invalid lane relay envelope in status payload: {err}"))?;
        }
        Ok(wire)
    }

    /// GET `/v1/sumeragi/diagnostics` and return verified cross-lane transfer proofs.
    ///
    /// This helper enforces lane relay envelope validation (settlement hash, DA hash, QC subject)
    /// and rejects duplicate `(lane_id, dataspace_id, block_height)` tuples before returning the
    /// wrapped proof objects.
    ///
    /// # Errors
    /// Returns an error if the status request fails or if relay envelopes fail validation or deduplication.
    pub fn get_cross_lane_transfer_proofs(&self) -> Result<Vec<CrossLaneTransferProof>> {
        let status = self.get_sumeragi_diagnostics()?;
        verify_lane_relay_envelopes(&status.lane_relay_envelopes)?;
        Ok(status
            .lane_relay_envelopes
            .into_iter()
            .map(CrossLaneTransferProof::new)
            .collect())
    }

    /// GET `/v1/nexus/public-lanes/{lane}/validators` — lifecycle snapshot for public-lane validators.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_public_lane_validators(&self, lane_id: LaneId) -> Result<JsonValue> {
        let url = join_torii_url(
            &self.torii_url,
            &format!("v1/nexus/public-lanes/{}/validators", lane_id.as_u32()),
        );
        let req = self.default_request(HttpMethod::GET, url);
        let resp = self.send_builder(req)?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to get public lane validators",
        )?;
        norito::json::from_slice(resp.body()).map_err(Into::into)
    }

    /// GET `/v1/nexus/public-lanes/{lane}/stake` — bonded stake per validator/staker.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_public_lane_stake(
        &self,
        lane_id: LaneId,
        validator: Option<&str>,
    ) -> Result<JsonValue> {
        let url = join_torii_url(
            &self.torii_url,
            &format!("v1/nexus/public-lanes/{}/stake", lane_id.as_u32()),
        );
        let mut req = self.default_request(HttpMethod::GET, url);
        if let Some(value) = validator {
            if value.is_empty() {
                return Err(eyre!("validator filter must not be empty"));
            }
            req = req.param("validator", value);
        }
        let resp = self.send_builder(req)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get public lane stake")?;
        norito::json::from_slice(resp.body()).map_err(Into::into)
    }

    /// GET `/v1/nexus/public-lanes/{lane}/rewards/pending` — pending rewards for an account.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_public_lane_pending_rewards(
        &self,
        lane_id: LaneId,
        account: &str,
        upto_epoch: Option<u64>,
    ) -> Result<JsonValue> {
        if account.is_empty() {
            return Err(eyre!("account filter must not be empty"));
        }
        let url = join_torii_url(
            &self.torii_url,
            &format!("v1/nexus/public-lanes/{}/rewards/pending", lane_id.as_u32()),
        );
        let mut req = self
            .default_request(HttpMethod::GET, url)
            .param("account", account);
        if let Some(epoch) = upto_epoch {
            req = req.param("upto_epoch", &epoch);
        }
        let resp = self.send_builder(req)?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to get public lane pending rewards",
        )?;
        norito::json::from_slice(resp.body()).map_err(Into::into)
    }

    /// GET `/v1/sumeragi/commit-qcs/{block_hash}` — full commit QC record for a parent block hash.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_commit_qc_json(&self, hash_hex: &str) -> Result<norito::json::Value> {
        let url = join_torii_url(
            &self.torii_url,
            &format!("v1/sumeragi/commit-qcs/{hash_hex}"),
        );
        let resp = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_NORITO)
            .build()?
            .send()?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get sumeragi commit_qc")?;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if content_type.starts_with(APPLICATION_NORITO) {
            let qc_opt = decode_from_bytes::<Option<Qc>>(resp.body())
                .map_err(|err| eyre!("Failed to decode commit_qc Norito payload: {err}"))?;
            return Ok(commit_qc_json_payload(hash_hex, qc_opt));
        }
        norito::json::from_slice(resp.body()).map_err(Into::into)
    }

    /// GET `/v1/sumeragi/vrf/penalties/:epoch` — VRF penalties snapshot for the given epoch.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_vrf_penalties_json(&self, epoch: u64) -> Result<norito::json::Value> {
        let url = join_torii_url(
            &self.torii_url,
            &format!("v1/sumeragi/vrf/penalties/{epoch}"),
        );
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi vrf penalties")
    }

    /// GET `/v1/sumeragi/vrf/epoch/:epoch` — VRF epoch snapshot (participants, randomness state).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_vrf_epoch_json(&self, epoch: u64) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, &format!("v1/sumeragi/vrf/epoch/{epoch}"));
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi vrf epoch")
    }

    /// GET `/v1/sumeragi/leader` — leader index snapshot with optional PRF context.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_leader_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/leader");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi leader")
    }

    /// GET `/v1/sumeragi/params` — on-chain Sumeragi parameters snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_params_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/params");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi params")
    }

    /// GET `/v1/parameters` — full parameter snapshot (system + custom).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_parameters(&self) -> Result<iroha_data_model::parameter::Parameters> {
        let url = join_torii_url(&self.torii_url, "v1/parameters");
        let resp = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        decode_parameters_response(&resp)
    }

    /// GET `/v1/sumeragi/qc` — `HighestQC`/`LockedQC` snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_qc_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/qc");
        let resp = self.send_get_url(url, APPLICATION_NORITO, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get sumeragi qc")?;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if content_type.starts_with(APPLICATION_NORITO) {
            let wire = decode_from_bytes::<SumeragiQcSnapshot>(resp.body())
                .map_err(|e| eyre!("Failed to decode sumeragi qc Norito payload: {e}"))?;
            return Ok(sumeragi_qc_json_payload(wire));
        }
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// GET `/v1/sumeragi/pacemaker` — pacemaker timers/config snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_pacemaker_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/pacemaker");
        let resp = self.send_builder(
            self.operator_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON),
        )?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi pacemaker")
    }

    /// GET `/v1/sumeragi/phases` — latest per-phase latencies (ms).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_phases_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/phases");
        let resp = self.send_builder(
            self.operator_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON),
        )?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi phases")
    }

    /// GET `/v1/sumeragi/telemetry` — aggregated telemetry snapshot.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sumeragi_telemetry_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/telemetry");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_json_ok_response(&resp, "Failed to get sumeragi telemetry")
    }

    /// GET `/v1/sumeragi/evidence/count` — total persisted evidence entries.
    ///
    /// # Errors
    /// Returns an error if the request fails or the response is non-OK/invalid JSON.
    pub fn get_sumeragi_evidence_count_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/evidence/count");
        let response = self.send_get_url(url, APPLICATION_JSON, None)?;
        let value =
            Self::parse_json_ok_response(&response, "Failed to get sumeragi evidence count")?;
        Ok(value)
    }

    /// GET `/v1/sumeragi/evidence` — list persisted evidence entries.
    ///
    /// # Errors
    /// Returns an error if the request fails or the response is non-OK/invalid JSON.
    pub fn get_sumeragi_evidence_list_json(
        &self,
        filter: &SumeragiEvidenceListFilter<'_>,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/evidence");
        let req = filter
            .apply(self.default_request(HttpMethod::GET, url))
            .header("Accept", APPLICATION_JSON);
        let response = self.send_builder(req)?;
        let value =
            Self::parse_json_ok_response(&response, "Failed to get sumeragi evidence list")?;
        Ok(value)
    }

    /// GET `/v1/sumeragi/evidence` — list persisted evidence entries (Norito wire).
    ///
    /// Sets `Accept: application/x-norito` and decodes the `(total, Vec<EvidenceRecord>)` payload.
    ///
    /// # Errors
    /// Returns an error if the request fails, the response is non-OK, or Norito decoding fails.
    pub fn get_sumeragi_evidence_list_wire(
        &self,
        filter: &SumeragiEvidenceListFilter<'_>,
    ) -> Result<(u64, Vec<EvidenceRecord>)> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/evidence");
        let req = filter
            .apply(self.default_request(HttpMethod::GET, url))
            .header("Accept", APPLICATION_NORITO);
        let response = self.send_builder(req)?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to get sumeragi evidence list",
        )?;
        let decoded: (u64, Vec<EvidenceRecord>) =
            decode_from_bytes(response.body()).map_err(|err| {
                eyre!("Failed to decode sumeragi evidence list Norito payload: {err}")
            })?;
        Ok(decoded)
    }

    /// POST `/v1/sumeragi/evidence` — submit Norito-framed evidence (hex string).
    ///
    /// # Errors
    /// Returns an error if the request fails, the response is unexpected, or JSON parsing fails.
    pub fn post_sumeragi_evidence_hex(&self, evidence_hex: &str) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sumeragi/evidence");
        let body = Self::build_evidence_request_body(evidence_hex)?;
        let response = self.send_builder(
            // Evidence submission is an operator endpoint guarded by operator signatures.
            self.operator_signed_request(HttpMethod::POST, url, body)?
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON),
        )?;
        let value = Self::parse_evidence_post_response(&response)?;
        Ok(value)
    }
}

#[cfg(test)]
fn mk_response(status: StatusCode, body: Vec<u8>, content_type: Option<&str>) -> Response<Vec<u8>> {
    let mut builder = Response::builder().status(status);
    if let Some(ct) = content_type {
        builder = builder.header("content-type", ct);
    }
    builder.body(body).unwrap()
}

#[cfg(test)]
mod offline_client_tests;

#[cfg(test)]
fn lifecycle_status(enabled: bool) -> LaneLifecycleStatusV1 {
    let catalog = LaneCatalog::default();
    let incarnations = std::collections::BTreeMap::from([(
        LaneId::SINGLE,
        Hash::new(b"client-lifecycle-status-incarnation"),
    )]);
    LaneLifecycleStatusV1::new(enabled, &catalog, &incarnations).expect("valid lifecycle status")
}

#[cfg(test)]
mod status_tests;

#[cfg(test)]
mod evidence_filter_tests;

#[cfg(test)]
mod evidence_response_tests;

#[cfg(test)]
fn default_alias_policy() -> sorafs_manifest::alias_cache::AliasCachePolicy {
    sorafs_manifest::alias_cache::AliasCachePolicy::new(
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_POSITIVE_TTL_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_REFRESH_WINDOW_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_HARD_EXPIRY_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_NEGATIVE_TTL_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_REVOCATION_TTL_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_ROTATION_MAX_AGE_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_SUCCESSOR_GRACE_SECS,
        ),
        std::time::Duration::from_secs(
            iroha_config::parameters::defaults::torii::SORAFS_ALIAS_GOVERNANCE_GRACE_SECS,
        ),
    )
}

#[cfg(test)]
fn capabilities_body_with(
    data_model_version: Option<u32>,
    signed_transaction_schema_hash_hex: Option<&str>,
) -> String {
    let mut fields = Vec::new();
    if let Some(version) = data_model_version {
        fields.push(format!(r#""data_model_version":{version}"#));
    }
    if let Some(hash) = signed_transaction_schema_hash_hex {
        fields.push(format!(r#""signed_transaction_schema_hash_hex":"{hash}""#));
    }
    format!("{{{}}}", fields.join(","))
}

#[cfg(test)]
fn compatible_capabilities_body() -> String {
    capabilities_body_with(
        Some(DATA_MODEL_VERSION),
        Some(&signed_transaction_schema_hash_hex()),
    )
}

#[cfg(test)]
fn checked_random_keypair() -> KeyPair {
    KeyPair::try_random().expect("generate checked client fixture keypair")
}

#[cfg(test)]
#[path = "client/evidence_http_tests.rs"]
mod evidence_http_tests;

/// Private structure to incapsulate error reporting for HTTP response.
pub(crate) struct ResponseReport(pub(crate) eyre::Report);

fn decode_norito_error_body(response: &Response<Vec<u8>>) -> Option<String> {
    let is_norito = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|ct| ct.starts_with(APPLICATION_NORITO));
    if !is_norito {
        return None;
    }

    let body = response.body();
    if let Ok(envelope) = decode_from_bytes::<ErrorEnvelope>(body) {
        return Some(format_error_envelope(&envelope));
    }
    if let Ok(validation_fail) = decode_from_bytes::<ValidationFail>(body) {
        let detail = match &validation_fail {
            ValidationFail::QueryFailed(fail) => fail.to_string(),
            ValidationFail::InstructionFailed(fail) => fail.to_string(),
            _ => validation_fail.to_string(),
        };
        return Some(detail);
    }
    None
}

fn decode_json_error_body(response: &Response<Vec<u8>>) -> Option<String> {
    let is_json = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|ct| {
            let media_type = ct.split(';').next().map(str::trim).unwrap_or_default();
            let media_type_lower = media_type.to_ascii_lowercase();
            media_type.eq_ignore_ascii_case(APPLICATION_JSON)
                || (media_type_lower.starts_with("application/")
                    && media_type_lower.ends_with("+json"))
        });
    if !is_json {
        return None;
    }
    norito::json::from_slice::<ErrorEnvelope>(response.body())
        .ok()
        .map(|envelope| format_error_envelope(&envelope))
}

fn format_error_envelope(envelope: &ErrorEnvelope) -> String {
    let mut message = format!("{}: {}", envelope.code(), envelope.message());
    let Some(details) = envelope.details.as_ref() else {
        return message;
    };
    if let Some(reject_code) = details.reject_code.as_deref() {
        let _ = write!(message, "; reject_code={reject_code}");
    }
    if let Some(queue) = details.queue.as_ref() {
        let _ = write!(
            message,
            "; queue={} queued={}/{} saturated={}",
            queue.state, queue.queued, queue.capacity, queue.saturated
        );
    }
    if let Some(retry_after_seconds) = details.retry_after_seconds {
        let _ = write!(message, "; retry_after_seconds={retry_after_seconds}");
    }
    if let Some(endpoint) = details.endpoint.as_deref() {
        let _ = write!(message, "; endpoint={endpoint}");
    }
    if let Some(field) = details.field.as_deref() {
        let _ = write!(message, "; field={field}");
    }
    if let Some(expected) = details.expected.as_deref() {
        let _ = write!(message, "; expected={expected}");
    }
    if let Some(actual) = details.actual.as_deref() {
        let _ = write!(message, "; actual={actual}");
    }
    if let Some(profile) = details.profile.as_deref() {
        let _ = write!(message, "; profile={profile}");
    }
    if let Some(chain_discriminant) = details.chain_discriminant {
        let _ = write!(message, "; chain_discriminant={chain_discriminant}");
    }
    if let Some(tx_hash) = details.tx_hash.as_deref() {
        let _ = write!(message, "; tx_hash={tx_hash}");
    }
    if let Some(last_status) = details.last_status.as_deref() {
        let _ = write!(message, "; last_status={last_status}");
    }
    if let Some(hint) = details.hint.as_deref() {
        let _ = write!(message, "; hint={hint}");
    }
    if let Some(axt) = details.axt.as_ref()
        && let Some(code) = axt.code.as_deref()
    {
        let _ = write!(message, "; axt_code={code}");
    }
    message
}

impl ResponseReport {
    fn route_diagnostics_suffix(response: &Response<Vec<u8>>) -> String {
        const DIAGNOSTIC_HEADERS: &[(&str, &str)] = &[
            ("x-iroha-routed-by", "routed by"),
            ("x-iroha-route-lane-id", "route lane"),
            ("x-iroha-route-dataspace-id", "route dataspace"),
            (
                "x-iroha-route-unavailable-reason",
                "route unavailable reason",
            ),
            ("x-iroha-route-authoritative-total", "authoritative peers"),
            (
                "x-iroha-route-authoritative-offline",
                "offline authoritative peers",
            ),
            (
                "x-iroha-route-loop-prevention-drops",
                "loop prevention drops",
            ),
            ("x-iroha-fanout-routes-attempted", "fanout attempted"),
            ("x-iroha-fanout-routes-succeeded", "fanout succeeded"),
            ("x-iroha-fanout-routes-failed", "fanout failed"),
            ("x-iroha-fanout-routes-unavailable", "fanout unavailable"),
            ("x-iroha-fanout-routes-not-found", "fanout not found"),
            ("x-iroha-fanout-first-failure", "fanout first failure"),
        ];

        let diagnostics = DIAGNOSTIC_HEADERS
            .iter()
            .filter_map(|(header, label)| {
                response
                    .headers()
                    .get(*header)
                    .and_then(|value| value.to_str().ok())
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("{label}: {value}"))
            })
            .collect::<Vec<_>>();

        if diagnostics.is_empty() {
            String::new()
        } else {
            format!("; route diagnostics: {}", diagnostics.join(", "))
        }
    }

    /// Constructs report with provided message
    ///
    /// # Errors
    /// If response body isn't a valid utf-8 string
    pub(crate) fn with_msg<S: AsRef<str>>(
        msg: S,
        response: &Response<Vec<u8>>,
    ) -> Result<Self, Self> {
        let status = response.status();
        let reject_suffix = response
            .headers()
            .get("x-iroha-reject-code")
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
            .map_or_else(String::new, |code| format!("; reject code: {code}"));
        let route_suffix = Self::route_diagnostics_suffix(response);
        let msg = msg.as_ref();

        if let Some(body) = decode_norito_error_body(response) {
            return Ok(Self(eyre!(
                "{msg}; status: {status}{reject_suffix}{route_suffix}; response body: {body}"
            )));
        }

        if let Some(body) = decode_json_error_body(response) {
            return Ok(Self(eyre!(
                "{msg}; status: {status}{reject_suffix}{route_suffix}; response body: {body}"
            )));
        }

        if let Ok(body) = std::str::from_utf8(response.body()) {
            return Ok(Self(eyre!(
                "{msg}; status: {status}{reject_suffix}{route_suffix}; response body: {body}"
            )));
        }

        Err(Self(eyre!(
            "{msg}; status: {status}{reject_suffix}{route_suffix}; body isn't a valid utf-8 string"
        )))
    }
}

impl From<ResponseReport> for eyre::Report {
    #[inline]
    fn from(report: ResponseReport) -> Self {
        report.0
    }
}

/// Transaction pipeline/confirmation status resolved from Torii.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize)]
#[norito(tag = "kind", content = "content")]
pub enum TxConfirmationStatus {
    /// Transaction is still queued locally.
    Queued,
    /// Transaction was approved for a block, optionally with the block height.
    Approved(Option<NonZeroU64>),
    /// Transaction reached Kura persistence.
    Committed,
    /// Transaction was applied successfully.
    Applied,
    /// Transaction was rejected, optionally with a structured rejection reason.
    Rejected(Option<TransactionRejectionReason>),
    /// Transaction expired before execution.
    Expired,
}

/// Default timeout used by the explicit transaction-wait helper.
pub const DEFAULT_TRANSACTION_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default poll interval used by the explicit transaction-wait helper.
pub const DEFAULT_TRANSACTION_WAIT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Pipeline statuses that may terminate an explicit wait request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionWaitTerminalStatus {
    /// Stop when the transaction is first observed in the queue.
    Queued,
    /// Stop when the transaction is approved for inclusion in a block.
    Approved,
    /// Stop when the transaction reaches Kura persistence.
    Committed,
    /// Stop when the transaction is fully applied.
    Applied,
    /// Stop when the transaction is rejected.
    Rejected,
    /// Stop when the transaction expires before execution.
    Expired,
}

impl TransactionWaitTerminalStatus {
    /// Return the canonical Torii pipeline status label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Approved => "Approved",
            Self::Committed => "Committed",
            Self::Applied => "Applied",
            Self::Rejected => "Rejected",
            Self::Expired => "Expired",
        }
    }
}

/// Options controlling the explicit transaction-wait helper.
#[derive(Debug, Clone)]
pub struct TransactionWaitOptions {
    /// Maximum time to spend polling before the wait fails.
    pub timeout: Duration,
    /// Interval between `/v1/pipeline/transactions/status` polls.
    pub poll_interval: Duration,
    /// Statuses that should stop the wait before an applied/rejected/expired outcome.
    pub terminal_statuses: Vec<TransactionWaitTerminalStatus>,
}

impl Default for TransactionWaitOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TRANSACTION_WAIT_TIMEOUT,
            poll_interval: DEFAULT_TRANSACTION_WAIT_POLL_INTERVAL,
            terminal_statuses: vec![TransactionWaitTerminalStatus::Applied],
        }
    }
}

/// Structured result returned by the explicit transaction-wait helper.
#[derive(Debug, Clone, JsonSerialize)]
pub struct TransactionWaitOutcome {
    /// Hex-encoded signed transaction hash that was polled.
    pub hash: String,
    /// Pipeline status kind that stopped the wait.
    pub terminal_kind: String,
    /// Number of status polls issued before the wait completed.
    pub attempts: u64,
    /// Wall-clock time spent waiting, in milliseconds.
    pub elapsed_ms: u64,
    /// Block height reported for the terminal status when available.
    pub block_height: Option<u64>,
    /// Rejection reason reported for rejected transactions.
    pub rejection_reason: Option<iroha_data_model::transaction::error::TransactionRejectionReason>,
    /// Status read scope used by Torii.
    pub scope: String,
    /// Source used by Torii to resolve the terminal status.
    pub resolved_from: String,
    /// One-line finality summary supplied by Torii.
    pub summary: String,
    /// Structured diagnostics supplied by Torii.
    pub diagnostics: Vec<iroha_torii_shared::PipelineDiagnostic>,
    /// Trigger completions supplied by Torii when available.
    pub trigger_completions: Vec<iroha_torii_shared::TriggerCompletionSummary>,
    /// Final typed pipeline status payload returned by Torii.
    pub r#final: PipelineTransactionStatusResponse,
}

#[derive(Debug)]
struct TxConfirmationFinalError {
    report: eyre::Report,
}

impl TxConfirmationFinalError {
    fn new(report: eyre::Report) -> Self {
        Self { report }
    }
}

impl fmt::Display for TxConfirmationFinalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.report)
    }
}

impl std::error::Error for TxConfirmationFinalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.report.as_ref())
    }
}

fn tx_confirmation_final_report(report: eyre::Report) -> eyre::Report {
    TxConfirmationFinalError::new(report).into()
}

fn is_final_tx_confirmation_error(err: &eyre::Report) -> bool {
    err.chain()
        .any(|cause| cause.downcast_ref::<TxConfirmationFinalError>().is_some())
}

fn should_fallback_after_confirmation_error(err: &eyre::Report) -> bool {
    !is_final_tx_confirmation_error(err)
}

fn is_tx_confirmation_connection_refused(err: &eyre::Report) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::ConnectionRefused)
    })
}

fn mark_tx_confirmation_transport_error_final(
    err: eyre::Report,
    context: &'static str,
) -> eyre::Report {
    if is_tx_confirmation_connection_refused(&err) {
        tx_confirmation_final_report(err.wrap_err(context))
    } else {
        err
    }
}

fn unwrap_final_tx_confirmation_error(err: eyre::Report) -> eyre::Report {
    match err.downcast::<TxConfirmationFinalError>() {
        Ok(final_err) => {
            let maybe_reason = final_err
                .report
                .chain()
                .find_map(|cause| cause.downcast_ref::<TransactionRejectionReason>())
                .cloned();
            if let Some(reason) = maybe_reason {
                eyre::Report::from(reason)
            } else {
                final_err.report
            }
        }
        Err(err) => err,
    }
}

/// Iroha client
#[derive(Clone, Display)]
#[display("{}@{torii_url}", key_pair.public_key())]
/// Main entry point used by external applications to communicate with an Iroha
/// peer.  The client is lightweight and holds only configuration data needed
/// to build and sign transactions.
pub struct Client {
    /// Unique id of the blockchain. Used for simple replay attack protection.
    pub chain: ChainId,
    /// Url for accessing Iroha node
    pub torii_url: Url,
    /// Accounts keypair
    pub key_pair: KeyPair,
    /// Transaction time to live in milliseconds
    pub transaction_ttl: Option<Duration>,
    /// Transaction status timeout
    pub transaction_status_timeout: Duration,
    /// Timeout for Torii HTTP requests.
    pub torii_request_timeout: Duration,
    /// Current account
    pub account: AccountId,
    /// HTTP headers which will be appended to each request.
    ///
    /// Canonical account-authenticated requests replace any configured authentication headers
    /// with fresh values. Explicitly unsigned alias reads strip those headers entirely.
    pub headers: HashMap<String, String>,
    /// Optional key pair used to sign operator-only endpoint requests.
    pub operator_key_pair: Option<KeyPair>,
    /// If `true` add nonce, which makes different hashes for
    /// transactions which occur repeatedly and/or simultaneously
    pub add_transaction_nonce: bool,
    /// Alias cache policy enforced when validating `SoraFS` alias proofs.
    pub alias_cache_policy: sorafs_manifest::alias_cache::AliasCachePolicy,
    /// Default `SoraNet` anonymity policy stage applied to gateway fetches.
    pub default_anonymity_policy: AnonymityPolicy,
    /// Rollout phase controlling the default anonymity policy.
    pub rollout_phase: SorafsRolloutPhase,
    /// Cached Torii compatibility state for queries and transaction submissions.
    pub data_model_compatibility: Arc<Mutex<DataModelCompatibility>>,
    /// Default response wire-format preference for negotiated Torii endpoints.
    pub wire_format_preference: WireFormatPreference,
}

/// A signed transaction prepared for repeated or high-throughput submission.
///
/// The payload stores the canonical versioned `SignedTransaction` bytes together
/// with the matching signed transaction hash, so submitters can avoid re-encoding
/// and re-hashing while preserving the normal Torii transaction endpoint.
#[derive(Clone, Debug)]
pub struct PreparedTransactionPayload {
    bytes: Bytes,
    hash: HashOf<SignedTransaction>,
}

impl PreparedTransactionPayload {
    /// Return the signed transaction hash associated with this payload.
    pub fn hash(&self) -> HashOf<SignedTransaction> {
        self.hash
    }

    /// Return the canonical versioned `SignedTransaction` bytes.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("chain", &self.chain)
            .field("torii_url", &self.torii_url)
            .field("public_key", &self.key_pair.public_key())
            .field("transaction_ttl", &self.transaction_ttl)
            .field(
                "transaction_status_timeout",
                &self.transaction_status_timeout,
            )
            .field("torii_request_timeout", &self.torii_request_timeout)
            .field("account", &self.account)
            .field("headers", &self.headers)
            .field(
                "operator_public_key",
                &self
                    .operator_key_pair
                    .as_ref()
                    .map(|key_pair| key_pair.public_key().to_string()),
            )
            .field("add_transaction_nonce", &self.add_transaction_nonce)
            .field("alias_cache_policy", &self.alias_cache_policy)
            .field(
                "default_anonymity_policy",
                &self.default_anonymity_policy.label(),
            )
            .field("rollout_phase", &self.rollout_phase.label())
            .field("data_model_compatibility", &"<cached>")
            .field("wire_format_preference", &self.wire_format_preference)
            .finish()
    }
}

/// Representation of `Iroha` client.
impl Client {
    /// Constructor for client from configuration
    #[inline]
    pub fn new(configuration: Config) -> Self {
        Self::with_headers(configuration, HashMap::new())
    }

    /// Constructor for client from configuration and headers
    ///
    /// *Authorization* header will be added if `basic_auth` is presented
    #[inline]
    pub fn with_headers(
        Config {
            chain,
            account,
            account_chain_discriminant: _account_chain_discriminant,
            torii_api_url,
            torii_request_timeout,
            key_pair,
            basic_auth,
            transaction_add_nonce,
            transaction_ttl,
            transaction_status_timeout,
            connect_queue_root: _connect_queue_root,
            soracloud_http_witness_file: _soracloud_http_witness_file,
            sorafs_alias_cache,
            sorafs_anonymity_policy,
            sorafs_rollout_phase,
        }: Config,
        mut headers: HashMap<String, String>,
    ) -> Self {
        if let Some(basic_auth) = basic_auth {
            let credentials = format!(
                "{}:{}",
                basic_auth.web_login,
                basic_auth.password.expose_secret()
            );
            let engine = base64::engine::general_purpose::STANDARD;
            let encoded = base64::engine::Engine::encode(&engine, credentials);
            headers.insert(String::from("Authorization"), format!("Basic {encoded}"));
        }

        let data_model_compatibility =
            shared_data_model_compatibility_state(&chain, &torii_api_url, &account);

        Self {
            chain,
            torii_url: torii_api_url,
            key_pair,
            transaction_ttl: Some(transaction_ttl),
            transaction_status_timeout,
            torii_request_timeout,
            account,
            headers,
            operator_key_pair: None,
            add_transaction_nonce: transaction_add_nonce,
            alias_cache_policy: sorafs_alias_cache,
            default_anonymity_policy: sorafs_anonymity_policy,
            rollout_phase: sorafs_rollout_phase,
            data_model_compatibility,
            wire_format_preference: WireFormatPreference::default(),
        }
    }

    /// Set the default response wire-format preference for negotiated Torii endpoints.
    pub fn set_wire_format_preference(&mut self, preference: WireFormatPreference) {
        self.wire_format_preference = preference;
    }

    /// Return a clone of this client with a different wire-format preference.
    #[must_use]
    pub fn with_wire_format_preference(mut self, preference: WireFormatPreference) -> Self {
        self.set_wire_format_preference(preference);
        self
    }

    /// Configure the key pair used to sign operator-only endpoint requests.
    pub fn set_operator_key_pair(&mut self, key_pair: KeyPair) {
        self.operator_key_pair = Some(key_pair);
    }

    pub(crate) fn default_request(&self, method: HttpMethod, url: Url) -> DefaultRequestBuilder {
        // Do not set a default `Accept` header here.
        //
        // Many endpoints negotiate JSON vs Norito based on `Accept`. A default `Accept:
        // application/json` would be appended alongside a later `Accept: application/x-norito`,
        // and some servers/frameworks only observe the first header value. Callers set `Accept`
        // explicitly when needed; otherwise modern Torii defaults to Norito.
        let mut builder = DefaultRequestBuilder::new(method, url).headers(&self.headers);
        if self.torii_request_timeout != Duration::ZERO {
            builder = builder.timeout(self.torii_request_timeout);
        }
        builder
    }

    fn request_without_canonical_account_auth(
        &self,
        method: HttpMethod,
        url: Url,
    ) -> DefaultRequestBuilder {
        let headers = self.headers.iter().filter(|(name, _)| {
            ![
                HEADER_ACCOUNT,
                HEADER_SIGNATURE,
                HEADER_TIMESTAMP_MS,
                HEADER_NONCE,
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        });
        let mut builder = DefaultRequestBuilder::new(method, url).headers(headers);
        if self.torii_request_timeout != Duration::ZERO {
            builder = builder.timeout(self.torii_request_timeout);
        }
        builder
    }

    fn send_builder(&self, builder: DefaultRequestBuilder) -> Result<Response<Vec<u8>>> {
        let request = builder.build()?;
        self.send_prepared_request(request)
    }

    fn send_path(&self, method: HttpMethod, path: &str) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, path);
        self.send_builder(self.default_request(method, url))
    }

    fn send_get_url(
        &self,
        url: Url,
        accept: &str,
        max_response_bytes: Option<usize>,
    ) -> Result<Response<Vec<u8>>> {
        let mut request = self
            .default_request(HttpMethod::GET, url)
            .header(http::header::ACCEPT, accept);
        if let Some(max_response_bytes) = max_response_bytes {
            request = request.max_response_bytes(max_response_bytes);
        }
        self.send_builder(request)
    }

    fn send_get_path(
        &self,
        path: &str,
        accept: &str,
        max_response_bytes: Option<usize>,
    ) -> Result<Response<Vec<u8>>> {
        self.send_get_url(
            join_torii_url(&self.torii_url, path),
            accept,
            max_response_bytes,
        )
    }

    fn send_json_post_url(
        &self,
        url: Url,
        body: Vec<u8>,
        max_response_bytes: Option<usize>,
    ) -> Result<Response<Vec<u8>>> {
        let mut request = self
            .default_request(HttpMethod::POST, url)
            .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
            .header(http::header::ACCEPT, APPLICATION_JSON);
        if let Some(max_response_bytes) = max_response_bytes {
            request = request.max_response_bytes(max_response_bytes);
        }
        self.send_builder(request.body(body))
    }

    fn send_path_with_body(
        &self,
        method: HttpMethod,
        path: &str,
        content_type: &str,
        accept: Option<&str>,
        body: Vec<u8>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, path);
        let mut request = self
            .default_request(method, url)
            .header(http::header::CONTENT_TYPE, content_type);
        if let Some(accept) = accept {
            request = request.header(http::header::ACCEPT, accept);
        }
        self.send_builder(request.body(body))
    }

    fn send_json_builder_direct(
        &self,
        builder: DefaultRequestBuilder,
    ) -> Result<Response<Vec<u8>>> {
        Ok(builder
            .header(http::header::ACCEPT, APPLICATION_JSON)
            .build()?
            .send()?)
    }

    fn send_path_with_body_direct(
        &self,
        method: HttpMethod,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, path);
        Ok(self
            .default_request(method, url)
            .header(http::header::CONTENT_TYPE, content_type)
            .body(body)
            .build()?
            .send()?)
    }

    fn send_json_post_url_direct(&self, url: Url, body: Vec<u8>) -> Result<Response<Vec<u8>>> {
        Ok(self
            .default_request(HttpMethod::POST, url)
            .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
            .header(http::header::ACCEPT, APPLICATION_JSON)
            .body(body)
            .build()?
            .send()?)
    }

    fn post_json_value_direct(
        &self,
        path: &str,
        value: &JsonValue,
        action: &str,
    ) -> Result<JsonValue> {
        let body = norito::json::to_vec(value)?;
        let response =
            self.send_path_with_body_direct(HttpMethod::POST, path, APPLICATION_JSON, body)?;
        parse_http_json_response_brief(&response, StatusCode::OK, action)
    }

    fn get_json_brief(&self, path: &str, action: &str) -> Result<JsonValue> {
        let response = self.send_path(HttpMethod::GET, path)?;
        parse_http_json_response_brief(&response, StatusCode::OK, action)
    }

    fn send_account_signed_json(&self, url: Url, body: Vec<u8>) -> Result<Response<Vec<u8>>> {
        self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )
    }

    fn send_account_signed_get_json(&self, url: Url) -> Result<Response<Vec<u8>>> {
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )
    }

    fn send_prepared_request(&self, request: DefaultRequest) -> Result<Response<Vec<u8>>> {
        let response = request.send()?;
        self.enforce_alias_policy(&response)?;
        Ok(response)
    }

    fn canonical_query_string(raw: Option<&str>) -> String {
        let Some(raw) = raw else {
            return String::new();
        };
        if raw.is_empty() {
            return String::new();
        }
        let mut pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw.as_bytes())
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        pairs.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in pairs {
            serializer.append_pair(&key, &value);
        }
        serializer.finish()
    }

    fn canonical_request_message(method: &HttpMethod, url: &Url, body: &[u8]) -> Vec<u8> {
        let query = Self::canonical_query_string(url.query());
        let mut hasher = Sha256::new();
        hasher.update(body);
        let body_hash = hasher.finalize();
        format!(
            "{}\n{}\n{}\n{}",
            method.as_str().to_ascii_uppercase(),
            url.path(),
            query,
            hex::encode(body_hash)
        )
        .into_bytes()
    }

    fn operator_request_message(
        method: &HttpMethod,
        url: &Url,
        body: &[u8],
        timestamp_ms: u64,
        nonce: &str,
    ) -> Vec<u8> {
        let mut message = Self::canonical_request_message(method, url, body);
        message.extend_from_slice(b"\n");
        message.extend_from_slice(timestamp_ms.to_string().as_bytes());
        message.extend_from_slice(b"\n");
        message.extend_from_slice(nonce.as_bytes());
        message
    }

    fn signed_request_nonce() -> Result<String> {
        Self::signed_request_nonce_with_rng(&mut rand::rngs::OsRng)
    }

    fn signed_request_nonce_with_rng<R: rand::rand_core::TryCryptoRng>(
        rng: &mut R,
    ) -> Result<String> {
        let mut nonce_bytes = [0_u8; 12];
        rand::rand_core::TryRngCore::try_fill_bytes(rng, &mut nonce_bytes)
            .map_err(|error| eyre!("signed request nonce OS RNG failed: {error}"))?;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce_bytes))
    }

    fn transaction_nonce_with_rng<R: rand::rand_core::TryCryptoRng + ?Sized>(
        rng: &mut R,
    ) -> Result<NonZeroU32> {
        for _ in 0..16 {
            let value = rand::rand_core::TryRngCore::try_next_u32(rng)
                .map_err(|error| eyre!("transaction nonce OS RNG failed: {error}"))?;
            if let Some(nonce) = NonZeroU32::new(value) {
                return Ok(nonce);
            }
        }

        Err(eyre!("transaction nonce OS RNG returned zero repeatedly"))
    }

    fn apply_transaction_defaults_with_rng<R: rand::rand_core::TryCryptoRng + ?Sized>(
        &self,
        tx_builder: &mut TransactionBuilder,
        rng: &mut R,
    ) -> Result<()> {
        if let Some(transaction_ttl) = self.transaction_ttl {
            tx_builder.set_ttl(transaction_ttl);
        }
        if self.add_transaction_nonce {
            tx_builder.set_nonce(Self::transaction_nonce_with_rng(rng)?);
        }

        Ok(())
    }

    fn account_signed_request(
        &self,
        method: HttpMethod,
        url: Url,
        body: Vec<u8>,
    ) -> Result<DefaultRequestBuilder> {
        let timestamp_ms: u64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let nonce = Self::signed_request_nonce()?;
        let message = Self::operator_request_message(&method, &url, &body, timestamp_ms, &nonce);
        let signature = Signature::try_new(self.key_pair.private_key(), &message)
            .wrap_err("failed to sign account request headers")?;
        let signature_b64 = base64::engine::general_purpose::STANDARD.encode(signature.payload());
        let mut builder = self
            .request_without_canonical_account_auth(method, url)
            .header(HEADER_ACCOUNT, &self.account.to_string())
            .header(HEADER_SIGNATURE, &signature_b64)
            .header(HEADER_TIMESTAMP_MS, &timestamp_ms.to_string())
            .header(HEADER_NONCE, &nonce);

        if !body.is_empty() {
            builder = builder.body(body);
        }

        Ok(builder)
    }

    fn operator_signed_request(
        &self,
        method: HttpMethod,
        url: Url,
        body: Vec<u8>,
    ) -> Result<DefaultRequestBuilder> {
        let operator_headers = if let Some(operator_key_pair) = self.operator_key_pair.as_ref() {
            let timestamp_ms: u64 = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX);
            let nonce = Self::signed_request_nonce()?;
            let message =
                Self::operator_request_message(&method, &url, &body, timestamp_ms, nonce.as_str());
            let signature = Signature::try_new(operator_key_pair.private_key(), &message)
                .wrap_err("failed to sign operator request headers")?;
            let public_key = operator_key_pair.public_key().to_string();
            let timestamp = timestamp_ms.to_string();
            let signature_b64 =
                base64::engine::general_purpose::STANDARD.encode(signature.payload());

            Some((public_key, timestamp, nonce, signature_b64))
        } else {
            None
        };
        let mut builder = self.default_request(method, url);

        if let Some((public_key, timestamp, nonce, signature_b64)) = operator_headers {
            builder = builder
                .header(HEADER_OPERATOR_PUBLIC_KEY, &public_key)
                .header(HEADER_OPERATOR_TIMESTAMP_MS, &timestamp)
                .header(HEADER_OPERATOR_NONCE, &nonce)
                .header(HEADER_OPERATOR_SIGNATURE, &signature_b64);
        }

        if body.is_empty() {
            Ok(builder)
        } else {
            Ok(builder.body(body))
        }
    }

    fn build_sorafs_gateway_fetch_config(
        &self,
        options: &SorafsGatewayFetchOptions,
    ) -> (OrchestratorConfig, Option<usize>) {
        let telemetry_region = options
            .telemetry_region
            .clone()
            .or_else(|| Some(self.chain.to_string()));
        let mut config = OrchestratorConfig {
            telemetry_region,
            ..OrchestratorConfig::default()
        };
        let rollout_phase = match self.rollout_phase {
            SorafsRolloutPhase::Canary => RolloutPhase::Canary,
            SorafsRolloutPhase::Ramp => RolloutPhase::Ramp,
            SorafsRolloutPhase::Default => RolloutPhase::Default,
        };
        config = config.with_rollout_phase(rollout_phase);
        let phase_default_policy = config.anonymity_policy;
        if self.default_anonymity_policy != phase_default_policy {
            config.anonymity_policy = self.default_anonymity_policy;
            config.anonymity_policy_override = Some(self.default_anonymity_policy);
        }
        config.write_mode = options.write_mode_hint.unwrap_or(WriteModeHint::ReadOnly);
        if let Some(budget) = options.retry_budget {
            config.fetch.per_chunk_retry_limit = if budget == 0 { None } else { Some(budget) };
        }
        let max_peers = options
            .max_peers
            .and_then(|value| if value == 0 { None } else { Some(value) });
        let mut explicit_transport = options.transport_policy.is_some_and(|policy| {
            config.transport_policy = policy;
            true
        });
        let mut explicit_anonymity = options.anonymity_policy.is_some_and(|policy| {
            config.anonymity_policy = policy;
            config.anonymity_policy_override = Some(policy);
            true
        });
        config.policy_override = options.policy_override.clone();
        if config.policy_override.transport_policy.is_some() {
            explicit_transport = true;
        }
        if config.policy_override.anonymity_policy.is_some() {
            explicit_anonymity = true;
        }
        if let Some(guard_set) = options.guard_set.clone() {
            config.guard_set = Some(guard_set);
        }
        if let Some(directory) = options.relay_directory.clone() {
            config.relay_directory = Some(directory);
        }
        if let Some(scoreboard) = &options.scoreboard {
            if let Some(path) = scoreboard.persist_path.as_ref() {
                config.scoreboard.persist_path = Some(path.clone());
            }
            if let Some(now) = scoreboard.now_unix_secs {
                config.scoreboard.now_unix_secs = now;
            }
            let telemetry_label = derive_scoreboard_telemetry_label(
                scoreboard.telemetry_source_label.as_deref(),
                options,
                &self.chain,
            );
            config.scoreboard.persist_metadata = Some(ensure_scoreboard_metadata(
                scoreboard.metadata.clone(),
                Some(telemetry_label.as_str()),
                config.scoreboard.now_unix_secs,
            ));
        }
        if config.write_mode.enforces_pq_only() {
            if !explicit_anonymity {
                config.anonymity_policy = AnonymityPolicy::StrictPq;
                config.anonymity_policy_override = Some(AnonymityPolicy::StrictPq);
            }
            if !explicit_transport {
                config.transport_policy = TransportPolicy::SoranetStrict;
            }
        }
        (config, max_peers)
    }

    fn enforce_alias_policy(&self, response: &Response<Vec<u8>>) -> Result<()> {
        if response.status() != StatusCode::OK {
            return Ok(());
        }

        let headers = response.headers();
        let proof_header = match headers.get(HEADER_SORA_PROOF) {
            Some(value) => value,
            None => return Ok(()),
        };

        let proof_b64 = proof_header
            .to_str()
            .wrap_err("Sora-Proof header must contain valid ASCII")?;
        let proof_bytes = base64::engine::general_purpose::STANDARD
            .decode(proof_b64.as_bytes())
            .wrap_err("failed to decode Sora-Proof header as base64")?;
        let bundle = decode_alias_proof(&proof_bytes)
            .wrap_err("invalid alias proof bundle in Sora-Proof header")?;

        let evaluation = self.alias_cache_policy.evaluate(&bundle, unix_now_secs());

        if evaluation.state.is_servable() {
            return Ok(());
        }

        let alias_label = headers
            .get(HEADER_SORA_NAME)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("<unknown>");
        let status_header = headers
            .get(HEADER_SORA_PROOF_STATUS)
            .and_then(|value| value.to_str().ok());

        let status_label = evaluation.status_label();
        let status_hint = status_header
            .map(|hdr| format!("; header reported {hdr}"))
            .unwrap_or_default();

        Err(eyre!(
            "alias proof for `{alias_label}` rejected: state {status_label}{status_hint} (age {} seconds)",
            evaluation.age.as_secs()
        ))
    }

    /// Builds a transaction with an explicit signature-bound fee payment intent.
    ///
    /// Prefer [`Self::try_build_transaction`] when callers need to handle OS
    /// entropy failures from configured transaction nonce generation or
    /// signing failures from the configured signature backend.
    ///
    /// # Panics
    /// Panics if `transaction_add_nonce` is enabled and OS entropy is
    /// unavailable while generating a transaction nonce, or if signing fails.
    pub fn build_transaction<Exec: Into<Executable>>(
        &self,
        instructions: Exec,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> SignedTransaction {
        self.try_build_transaction(instructions, fee_payment, metadata)
            .expect("failed to build transaction")
    }

    /// Builds a transaction with an explicit signature-bound fee payment intent.
    ///
    /// # Errors
    /// Fails if configured transaction nonce generation cannot read OS entropy,
    /// or if the configured signature backend cannot sign the transaction.
    pub fn try_build_transaction<Exec: Into<Executable>>(
        &self,
        instructions: Exec,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<SignedTransaction> {
        self.try_build_transaction_with_rng(
            instructions,
            fee_payment,
            metadata,
            &mut rand::rngs::OsRng,
        )
    }

    /// Build, but do not sign, the exact payload used by fee quoting.
    ///
    /// The returned payload already contains the client's deterministic
    /// transaction defaults (creation time, TTL, and optional nonce). Callers
    /// may replace only `fee_payment` with the fixed-point intent returned by
    /// `/v1/fees/quote`, then pass the same payload to
    /// [`Self::try_sign_transaction_payload`].
    ///
    /// # Errors
    ///
    /// Fails if configured nonce generation cannot read OS entropy or the fee
    /// payment intent is structurally invalid.
    pub fn try_build_transaction_payload<Exec: Into<Executable>>(
        &self,
        instructions: Exec,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<TransactionPayload> {
        self.try_build_transaction_payload_with_rng(
            instructions,
            fee_payment,
            metadata,
            &mut rand::rngs::OsRng,
        )
    }

    fn try_build_transaction_payload_with_rng<Exec, R>(
        &self,
        instructions: Exec,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
        rng: &mut R,
    ) -> Result<TransactionPayload>
    where
        Exec: Into<Executable>,
        R: rand::rand_core::TryCryptoRng + ?Sized,
    {
        let mut builder =
            TransactionBuilder::new(self.chain.clone(), self.account.clone(), fee_payment)
                .with_executable(instructions.into());
        self.apply_transaction_defaults_with_rng(&mut builder, rng)?;
        builder
            .with_metadata(metadata)
            .into_payload()
            .wrap_err("build exact unsigned client transaction payload")
    }

    fn try_build_transaction_with_rng<Exec, R>(
        &self,
        instructions: Exec,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
        rng: &mut R,
    ) -> Result<SignedTransaction>
    where
        Exec: Into<Executable>,
        R: rand::rand_core::TryCryptoRng + ?Sized,
    {
        let mut tx_builder =
            TransactionBuilder::new(self.chain.clone(), self.account.clone(), fee_payment)
                .with_executable(instructions.into());

        self.apply_transaction_defaults_with_rng(&mut tx_builder, rng)?;

        tx_builder
            .with_metadata(metadata)
            .try_sign(self.key_pair.private_key())
            .wrap_err("sign client transaction")
    }

    /// Builds a transaction from a collection of items convertible into `InstructionBox`.
    ///
    /// This avoids re-boxing already boxed instructions.
    /// Prefer [`Self::try_build_transaction_from_items`] when callers need to
    /// handle OS entropy failures from configured transaction nonce generation
    /// or signing failures from the configured signature backend.
    ///
    /// # Panics
    /// Panics if `transaction_add_nonce` is enabled and OS entropy is
    /// unavailable while generating a transaction nonce, or if signing fails.
    pub fn build_transaction_from_items<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> SignedTransaction
    where
        I: Into<InstructionBox>,
    {
        self.try_build_transaction_from_items(instructions, fee_payment, metadata)
            .expect("failed to build transaction items with explicit fee payment")
    }

    /// Builds a transaction from a collection of items convertible into `InstructionBox`.
    ///
    /// This avoids re-boxing already boxed instructions.
    ///
    /// # Errors
    /// Fails if configured transaction nonce generation cannot read OS entropy,
    /// or if the configured signature backend cannot sign the transaction.
    pub fn try_build_transaction_from_items<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<SignedTransaction>
    where
        I: Into<InstructionBox>,
    {
        self.try_build_transaction_from_items_with_rng(
            instructions,
            fee_payment,
            metadata,
            &mut rand::rngs::OsRng,
        )
    }

    /// Build, but do not sign, an exact payload from instruction items.
    ///
    /// # Errors
    ///
    /// Fails if configured nonce generation cannot read OS entropy or the fee
    /// payment intent is structurally invalid.
    pub fn try_build_transaction_payload_from_items<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<TransactionPayload>
    where
        I: Into<InstructionBox>,
    {
        let mut builder =
            TransactionBuilder::new(self.chain.clone(), self.account.clone(), fee_payment)
                .with_instructions(instructions);
        self.apply_transaction_defaults_with_rng(&mut builder, &mut rand::rngs::OsRng)?;
        builder
            .with_metadata(metadata)
            .into_payload()
            .wrap_err("build exact unsigned client transaction payload from items")
    }

    fn try_build_transaction_from_items_with_rng<I, R>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
        rng: &mut R,
    ) -> Result<SignedTransaction>
    where
        I: Into<InstructionBox>,
        R: rand::rand_core::TryCryptoRng + ?Sized,
    {
        let mut tx_builder =
            TransactionBuilder::new(self.chain.clone(), self.account.clone(), fee_payment)
                .with_instructions(instructions);

        self.apply_transaction_defaults_with_rng(&mut tx_builder, rng)?;

        tx_builder
            .with_metadata(metadata)
            .try_sign(self.key_pair.private_key())
            .wrap_err("sign client transaction from instruction items")
    }

    /// Encode and hash a signed transaction once for later submission.
    pub fn prepare_transaction_payload(
        &self,
        transaction: &SignedTransaction,
    ) -> PreparedTransactionPayload {
        PreparedTransactionPayload {
            bytes: Bytes::from(transaction.encode_versioned()),
            hash: transaction.hash(),
        }
    }

    /// Try to sign a transaction.
    ///
    /// # Errors
    /// Fails if the configured signature backend cannot sign the transaction.
    pub fn try_sign_transaction(
        &self,
        transaction: TransactionBuilder,
    ) -> Result<SignedTransaction> {
        transaction
            .try_sign(self.key_pair.private_key())
            .wrap_err("sign client transaction builder")
    }

    /// Sign the exact payload previously quoted by Torii.
    ///
    /// Unlike the general builder signing path, this method rejects an
    /// authority/key mismatch instead of normalizing the authority, ensuring
    /// that quote and signature cover byte-identical payloads.
    ///
    /// # Errors
    ///
    /// Fails if the payload is invalid, uses a non-single-key authority, names
    /// an authority different from this client's key, or signing fails.
    pub fn try_sign_transaction_payload(
        &self,
        payload: TransactionPayload,
    ) -> Result<SignedTransaction> {
        let signatory = payload.authority.try_signatory().ok_or_else(|| {
            eyre!("direct quote-to-sign requires a single-key transaction authority")
        })?;
        if signatory != self.key_pair.public_key() {
            return Err(eyre!(
                "quoted transaction authority does not match the client signing key"
            ));
        }
        TransactionBuilder::from_payload(payload)
            .wrap_err("reconstruct quoted transaction payload")?
            .try_sign(self.key_pair.private_key())
            .wrap_err("sign exact quoted transaction payload")
    }

    /// Quote and sign one exact unsigned transaction payload.
    ///
    /// Torii may replace only the canonical per-component charge maxima. The
    /// selected authority or exact sponsor-program revision and the executable
    /// gas bound must remain identical to the caller's signed request.
    ///
    /// # Errors
    ///
    /// Returns an error when fee quoting fails, the quote changes the selected
    /// payer or gas bound, or the exact quoted payload cannot be signed by this
    /// client.
    pub fn quote_and_sign_transaction_payload(
        &self,
        mut payload: TransactionPayload,
    ) -> Result<SignedTransaction> {
        let quote = self
            .quote_fees(&payload)
            .wrap_err("quote exact unsigned transaction payload")?;
        apply_fee_quote_intent(&mut payload, quote.intent)
            .wrap_err("apply exact fee quote to unsigned transaction payload")?;
        self.try_sign_transaction_payload(payload)
    }

    /// Signs transaction.
    ///
    /// Prefer [`Self::try_sign_transaction`] when callers need to handle
    /// signing failures from the configured signature backend.
    ///
    /// # Panics
    /// Panics if the configured signature backend cannot sign the transaction.
    pub fn sign_transaction(&self, transaction: TransactionBuilder) -> SignedTransaction {
        self.try_sign_transaction(transaction)
            .expect("failed to sign transaction")
    }

    /// Instructions API entry point. Submits one Iroha Special Instruction to `Iroha` peers.
    /// Returns submitted transaction's hash or error string.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit<I>(
        &self,
        isi: I,
        fee_payment: FeePaymentIntent,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all([isi], fee_payment)
    }

    /// Instructions API entry point. Submits several Iroha Special Instructions to `Iroha` peers.
    /// Returns submitted transaction's hash or error string.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_all<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all_with_metadata(instructions, fee_payment, Metadata::default())
    }

    /// Instructions API entry point. Submits one Iroha Special Instruction to `Iroha` peers.
    /// Allows to specify [`Metadata`] of [`TransactionBuilder`].
    /// Returns submitted transaction's hash or error string.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_with_metadata<I>(
        &self,
        instruction: I,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all_with_metadata([instruction], fee_payment, metadata)
    }

    /// Instructions API entry point. Submits several Iroha Special Instructions to `Iroha` peers.
    /// Allows to specify [`Metadata`] of [`TransactionBuilder`].
    /// Returns submitted transaction's hash or error string.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_all_with_metadata<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        let payload =
            self.try_build_transaction_payload_from_items(instructions, fee_payment, metadata)?;
        let transaction = self.quote_and_sign_transaction_payload(payload)?;
        self.submit_transaction(&transaction)
    }

    pub(crate) fn ensure_data_model_compatibility(&self) -> Result<()> {
        self.ensure_compatibility(CompatibilityScope::DataModel)
    }

    fn ensure_transaction_submit_compatibility(&self) -> Result<()> {
        self.ensure_compatibility(CompatibilityScope::TransactionSubmit)
    }

    fn ensure_compatibility(&self, scope: CompatibilityScope) -> Result<()> {
        let mut cached = self
            .data_model_compatibility
            .lock()
            .expect("data model compatibility lock");
        match (scope, cached.clone()) {
            (CompatibilityScope::DataModel, DataModelCompatibility::Unchecked)
            | (
                CompatibilityScope::TransactionSubmit,
                DataModelCompatibility::Unchecked | DataModelCompatibility::Compatible,
            ) => {}
            (
                CompatibilityScope::DataModel,
                DataModelCompatibility::Compatible
                | DataModelCompatibility::SubmitCompatible
                | DataModelCompatibility::SchemaIncompatible(_),
            )
            | (CompatibilityScope::TransactionSubmit, DataModelCompatibility::SubmitCompatible) => {
                return Ok(());
            }
            (_, DataModelCompatibility::Incompatible(err)) => return Err(err.into()),
            (
                CompatibilityScope::TransactionSubmit,
                DataModelCompatibility::SchemaIncompatible(err),
            ) => return Err(err.into()),
        }

        let Some(capabilities) = self.get_node_capabilities_json_for_compatibility()? else {
            return Ok(());
        };
        let outcome = match parse_optional_u64(
            capabilities.get("data_model_version"),
            "node capabilities data_model_version",
        ) {
            Ok(None) => {
                DataModelCompatibility::Incompatible(DataModelCompatibilityError::Missing {
                    expected: DATA_MODEL_VERSION,
                })
            }
            Ok(Some(raw)) => {
                let parsed = match u32::try_from(raw) {
                    Ok(value) if value > 0 => Ok(value),
                    Ok(_) => Err(DataModelCompatibilityError::Invalid {
                        expected: DATA_MODEL_VERSION,
                        details: "data_model_version must be >= 1".to_string(),
                    }),
                    Err(_) => Err(DataModelCompatibilityError::Invalid {
                        expected: DATA_MODEL_VERSION,
                        details: format!("data_model_version {raw} is out of range"),
                    }),
                };
                match parsed {
                    Ok(actual) if actual == DATA_MODEL_VERSION => match scope {
                        CompatibilityScope::DataModel => DataModelCompatibility::Compatible,
                        CompatibilityScope::TransactionSubmit => {
                            match parse_signed_transaction_schema_hash_hex(&capabilities) {
                                Ok(_) => DataModelCompatibility::SubmitCompatible,
                                Err(err) => DataModelCompatibility::SchemaIncompatible(err),
                            }
                        }
                    },
                    Ok(actual) => DataModelCompatibility::Incompatible(
                        DataModelCompatibilityError::Mismatch {
                            expected: DATA_MODEL_VERSION,
                            actual,
                        },
                    ),
                    Err(err) => DataModelCompatibility::Incompatible(err),
                }
            }
            Err(err) => {
                DataModelCompatibility::Incompatible(DataModelCompatibilityError::Invalid {
                    expected: DATA_MODEL_VERSION,
                    details: err.to_string(),
                })
            }
        };

        *cached = outcome.clone();

        match (scope, outcome) {
            (
                CompatibilityScope::DataModel,
                DataModelCompatibility::Compatible | DataModelCompatibility::SubmitCompatible,
            )
            | (CompatibilityScope::TransactionSubmit, DataModelCompatibility::SubmitCompatible) => {
                Ok(())
            }
            (_, DataModelCompatibility::Incompatible(err)) => Err(err.into()),
            (
                CompatibilityScope::TransactionSubmit,
                DataModelCompatibility::SchemaIncompatible(err),
            ) => Err(err.into()),
            (CompatibilityScope::DataModel, DataModelCompatibility::SchemaIncompatible(_)) => {
                unreachable!("data model compatibility evaluation cannot produce schema errors")
            }
            (CompatibilityScope::DataModel, DataModelCompatibility::Unchecked) => {
                unreachable!("data model compatibility cannot remain unchecked after evaluation")
            }
            (CompatibilityScope::TransactionSubmit, DataModelCompatibility::Compatible) => {
                unreachable!("submit compatibility evaluation must not stop at data model only")
            }
            (CompatibilityScope::TransactionSubmit, DataModelCompatibility::Unchecked) => {
                unreachable!(
                    "transaction submit compatibility cannot remain unchecked after evaluation"
                )
            }
        }
    }

    /// Submit a prebuilt transaction.
    /// Returns submitted transaction's hash or error string.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails, if it response with error, or if the node
    /// submit compatibility advert is missing or incompatible. On HTTP 200, the node must
    /// advertise both `data_model_version` and `signed_transaction_schema_hash_hex`. If
    /// `/v1/node/capabilities` responds with HTTP 404, HTTP 429, or transient 5xx statuses, the
    /// compatibility probe is treated as transient and deferred.
    pub fn submit_transaction(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        iroha_logger::trace!(tx=?transaction, "Submitting");
        let payload = self.prepare_transaction_payload(transaction);
        let hash = payload.hash();
        let req = self.prepare_transaction_payload_request::<DefaultRequestBuilder>(&payload);
        let response = req
            .build()?
            .send()
            .wrap_err_with(|| format!("Failed to send transaction with hash {hash:?}"))?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit an already encoded transaction payload.
    ///
    /// # Errors
    /// Fails if sending the transaction to the peer fails, if Torii returns a non-success
    /// response, or if the submit compatibility advert is missing or incompatible.
    pub fn submit_prepared_transaction_payload(
        &self,
        payload: &PreparedTransactionPayload,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        let hash = payload.hash();
        let response = self
            .prepare_transaction_payload_request::<DefaultRequestBuilder>(payload)
            .build()?
            .send()
            .wrap_err_with(|| format!("Failed to send transaction with hash {hash:?}"))?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit a prebuilt transaction with the asynchronous HTTP transport.
    ///
    /// Returns the submitted transaction's hash once Torii accepts the request.
    ///
    /// # Errors
    /// Fails if sending the transaction to the peer fails, if Torii returns a non-success
    /// response, or if the submit compatibility advert is missing or incompatible.
    pub async fn submit_transaction_async(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        let payload = self.prepare_transaction_payload(transaction);
        self.submit_prepared_transaction_payload_async(&payload)
            .await
    }

    /// Submit an already encoded transaction payload with the asynchronous HTTP transport.
    ///
    /// Returns the submitted transaction's hash once Torii accepts the request.
    ///
    /// # Errors
    /// Fails if sending the transaction to the peer fails, if Torii returns a non-success
    /// response, or if the submit compatibility advert is missing or incompatible.
    pub async fn submit_prepared_transaction_payload_async(
        &self,
        payload: &PreparedTransactionPayload,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        let hash = payload.hash();
        iroha_logger::trace!(%hash, "Submitting prepared transaction payload");

        let mut request = async_http_client()
            .post(join_torii_url(&self.torii_url, torii_uri::TRANSACTION))
            .timeout(self.torii_request_timeout)
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", self.wire_format_preference.accept_header());
        for (name, value) in self.transaction_headers_without_content_type() {
            request = request.header(name, value);
        }

        let response = request
            .body(payload.bytes.clone())
            .send()
            .await
            .wrap_err_with(|| format!("Failed to send transaction with hash {hash:?}"))?;
        let response = async_client_response_to_response(response).await?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit already encoded transaction payloads with the asynchronous batched transport.
    ///
    /// Returns the submitted transaction hashes once Torii accepts the whole batch.
    ///
    /// # Errors
    /// Fails if sending the batch to the peer fails, if Torii returns a non-success response, if
    /// the accepted-count acknowledgement does not match the requested batch size, or if the submit
    /// compatibility advert is missing or incompatible.
    pub async fn submit_prepared_transaction_payload_batch_async(
        &self,
        payloads: &[PreparedTransactionPayload],
    ) -> Result<Vec<HashOf<SignedTransaction>>> {
        self.ensure_transaction_submit_compatibility()?;
        if payloads.is_empty() {
            return Ok(Vec::new());
        }
        let hashes = payloads
            .iter()
            .map(PreparedTransactionPayload::hash)
            .collect::<Vec<_>>();
        let body = payloads
            .iter()
            .map(|payload| payload.as_bytes().to_vec())
            .collect::<Vec<_>>();
        let body = to_bytes(&body).wrap_err("failed to encode transaction batch as Norito")?;

        let mut request = async_http_client()
            .post(join_torii_url(
                &self.torii_url,
                torii_uri::TRANSACTIONS_BATCH,
            ))
            .timeout(self.torii_request_timeout)
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", self.wire_format_preference.accept_header())
            .header("Prefer", "return=minimal");
        for (name, value) in self.transaction_headers_without_content_type() {
            request = request.header(name, value);
        }

        let response = request
            .body(body)
            .send()
            .await
            .wrap_err("Failed to send transaction batch")?;
        let response = async_client_response_to_response(response).await?;
        TransactionResponseHandler::handle(&response)?;
        let accepted_count = response
            .headers()
            .get("x-iroha-transactions-accepted")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        if accepted_count != payloads.len() {
            return Err(eyre!(
                "transaction batch accepted {accepted_count} item(s), expected {}",
                payloads.len()
            ));
        }
        Ok(hashes)
    }

    /// Submit the prebuilt transaction and wait until it is either rejected or applied.
    /// If rejected, return the rejection reason.
    /// Note: `Committed` is emitted after Kura persistence (before WSV apply), so
    /// confirmation always waits for `Applied` to ensure state updates are visible.
    ///
    /// # Errors
    /// Fails if sending a transaction to a peer fails or there is an error in the response
    pub fn submit_transaction_blocking(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        let (init_sender, init_receiver) = tokio::sync::oneshot::channel();
        let (submit_result_sender, submit_result_receiver) =
            tokio::sync::oneshot::channel::<Result<(), eyre::Report>>();
        let hash = transaction.hash();
        let entry_hash = transaction.hash_as_entrypoint();
        tracing::debug!(%hash, ?transaction, "Submitting transaction");

        thread::scope(|spawner| {
            let submitter_handle = spawner.spawn(move || {
                // Wait for the listener connection attempt so we don't miss early
                // events, but still proceed even if setup fails.
                let _ = init_receiver.blocking_recv();
                let result = self.submit_transaction(transaction).map(|_| ());
                let _ = submit_result_sender.send(result);
            });

            let confirmation_res = self.listen_for_tx_confirmation(
                init_sender,
                submit_result_receiver,
                hash,
                entry_hash,
            );

            match submitter_handle.join() {
                Ok(()) => confirmation_res,
                Err(_) => Err(eyre!("Transaction submitter thread panicked")),
            }
        })
    }

    fn tx_confirmation_filters(hash: HashOf<SignedTransaction>) -> Vec<PipelineEventFilterBox> {
        vec![
            TransactionEventFilter::default().for_hash(hash).into(),
            PipelineEventFilterBox::from(
                BlockEventFilter::default().for_status(BlockStatus::Applied),
            ),
            PipelineEventFilterBox::from(
                BlockEventFilter::default().for_status(BlockStatus::Committed),
            ),
        ]
    }

    #[allow(clippy::too_many_lines)]
    fn listen_for_tx_confirmation(
        &self,
        init_sender: tokio::sync::oneshot::Sender<bool>,
        submit_result_receiver: tokio::sync::oneshot::Receiver<Result<(), eyre::Report>>,
        hash: HashOf<SignedTransaction>,
        entry_hash: HashOf<TransactionEntrypoint>,
    ) -> Result<HashOf<SignedTransaction>> {
        debug!(
            %hash,
            timeout_ms = %self.transaction_status_timeout.as_millis(),
            "starting tx confirmation listener"
        );
        let deadline = tokio::time::Instant::now() + self.transaction_status_timeout;
        thread::scope(|scope| {
            let client = self;
            scope
                .spawn(move || -> Result<HashOf<SignedTransaction>> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    rt.block_on(async {
                        let timeout_err = || Self::tx_confirmation_timeout_report(client.transaction_status_timeout);
                        let filters = Self::tx_confirmation_filters(hash);
                        let connect_timeout =
                            Self::tx_confirmation_connect_timeout(client.transaction_status_timeout);
                        let connect_deadline = tokio::time::Instant::now() + connect_timeout;
                        let event_iterator_result = tokio::time::timeout_at(
                            connect_deadline,
                            client.listen_for_events_async(filters),
                        )
                        .await
                        .map_err(Into::into)
                        .and_then(std::convert::identity)
                        .wrap_err("Failed to establish event listener connection");
                        // Signal the submitter thread after attempting to connect so we
                        // avoid missing early events when the stream is available.
                        let _ = init_sender.send(true);
                        let mut event_iterator = match event_iterator_result {
                            Ok(iter) => Some(iter),
                            Err(err) => {
                                warn!(
                                    %hash,
                                    ?err,
                                    timeout_ms = %connect_timeout.as_millis(),
                                    "tx confirmation listener setup failed; continuing with status polling"
                                );
                                None
                            }
                        };
                        let max_queued_duration = if client.transaction_status_timeout
                            == Duration::ZERO
                        {
                            DEFAULT_MAX_QUEUED_DURATION
                        } else {
                            client.transaction_status_timeout
                        };
                        let poll_interval =
                            Self::tx_confirmation_poll_interval(client.transaction_status_timeout);
                        let mut submit_result_receiver = Some(submit_result_receiver);
                        let hash_for_check = hash;
                        let entry_hash_for_check = entry_hash;
                        let result = if let Some(ref mut iterator) = event_iterator {
                            tokio::time::timeout_at(
                                deadline,
                                Self::listen_for_tx_confirmation_loop(
                                    iterator,
                                    hash,
                                    max_queued_duration,
                                    poll_interval,
                                    submit_result_receiver.take(),
                                    || {
                                        client.transaction_confirmation_status(
                                            hash_for_check,
                                            entry_hash_for_check,
                                        )
                                    },
                                ),
                            )
                            .await
                        } else {
                            let mut empty_stream = stream::empty::<Result<EventBox>>();
                            tokio::time::timeout_at(
                                deadline,
                                listen_for_tx_confirmation_stream_with_status_check(
                                    &mut empty_stream,
                                    hash,
                                    max_queued_duration,
                                    poll_interval,
                                    submit_result_receiver.take(),
                                    || {
                                        client.transaction_confirmation_status(
                                            hash_for_check,
                                            entry_hash_for_check,
                                        )
                                    },
                                ),
                            )
                            .await
                        };
                        if let Some(iterator) = event_iterator {
                            let close_timeout = Self::tx_confirmation_connect_timeout(
                                client.transaction_status_timeout,
                            );
                            if !Self::close_tx_confirmation_stream_with_timeout(
                                close_timeout,
                                iterator.close(),
                            )
                            .await
                            {
                                warn!(
                                    %hash,
                                    timeout_ms = %close_timeout.as_millis(),
                                    "timed out closing tx confirmation stream"
                                );
                            }
                        }
                        match result {
                                Ok(inner) => match inner {
                                    Ok(ok) => Ok(ok),
                                    Err(err) => {
                                        if !should_fallback_after_confirmation_error(&err) {
                                            return Err(unwrap_final_tx_confirmation_error(err));
                                        }
                                        let err = err.wrap_err(timeout_err());
                                        warn!(
                                        %hash,
                                        ?err,
                                        "tx confirmation stream returned error; falling back to pipeline status query"
                                    );
                                    Self::resolve_committed_fallback(
                                        || client.transaction_confirmation_status(hash, entry_hash),
                                        hash,
                                        Duration::from_millis(200),
                                        3,
                                        "transaction confirmation stream failed; fallback status check failed",
                                        err,
                                    )
                                    .await
                                }
                            },
                            Err(_elapsed) => {
                                warn!(
                                    %hash,
                                    "tx confirmation timed out; falling back to pipeline status query"
                                );
                                Self::resolve_committed_fallback(
                                    || client.transaction_confirmation_status(hash, entry_hash),
                                    hash,
                                    Duration::from_millis(200),
                                    3,
                                    "transaction confirmation timed out; fallback status check failed",
                                    timeout_err(),
                                )
                                .await
                            }
                        }
                    })
                })
                .join()
                .unwrap_or_else(|_| Err(eyre!("tx confirmation listener thread panicked")))
        })
    }

    async fn listen_for_tx_confirmation_loop<F>(
        event_iterator: &mut AsyncEventStream,
        hash: HashOf<SignedTransaction>,
        max_queued_duration: Duration,
        poll_interval: Duration,
        submit_result_receiver: Option<tokio::sync::oneshot::Receiver<Result<(), eyre::Report>>>,
        status_check: F,
    ) -> Result<HashOf<SignedTransaction>>
    where
        F: FnMut() -> Result<Option<TxConfirmationStatus>>,
    {
        listen_for_tx_confirmation_stream_with_status_check(
            event_iterator,
            hash,
            max_queued_duration,
            poll_interval,
            submit_result_receiver,
            status_check,
        )
        .await
    }

    fn tx_confirmation_timeout_report(timeout: Duration) -> eyre::Report {
        eyre!(
            "haven't got tx confirmation within {:?} (configured with `transaction.status_timeout_ms`)",
            timeout
        )
    }

    fn tx_confirmation_connect_timeout(timeout: Duration) -> Duration {
        if timeout == Duration::ZERO {
            return Duration::from_millis(500);
        }
        let min = Duration::from_millis(200);
        let max = Duration::from_secs(5);
        let candidate = timeout / 10;
        let bounded = if candidate < min {
            min
        } else if candidate > max {
            max
        } else {
            candidate
        };
        bounded.min(timeout)
    }

    async fn close_tx_confirmation_stream_with_timeout<F>(close_timeout: Duration, close: F) -> bool
    where
        F: Future<Output = ()>,
    {
        tokio::time::timeout(close_timeout, close).await.is_ok()
    }

    fn tx_confirmation_poll_interval(timeout: Duration) -> Duration {
        if timeout == Duration::ZERO {
            return Duration::from_millis(500);
        }
        let min = Duration::from_millis(200);
        let max = Duration::from_secs(2);
        let candidate = timeout / 40;
        if candidate < min {
            min
        } else if candidate > max {
            max
        } else {
            candidate
        }
    }

    async fn resolve_committed_fallback<F>(
        check: F,
        hash: HashOf<SignedTransaction>,
        delay: Duration,
        retries: usize,
        context: &'static str,
        fallback_err: eyre::Report,
    ) -> Result<HashOf<SignedTransaction>>
    where
        F: FnMut() -> Result<Option<TxConfirmationStatus>>,
    {
        let outcome = Self::retry_transaction_committed(check, delay, retries)
            .await
            .wrap_err(context)?;
        outcome.map_or_else(
            || Err(fallback_err),
            |result| match result {
                TxConfirmationStatus::Applied => Ok(hash),
                TxConfirmationStatus::Rejected(Some(reason)) => {
                    Err(tx_rejection_to_report(&reason))
                }
                TxConfirmationStatus::Rejected(None) => Err(eyre!("Transaction rejected")),
                TxConfirmationStatus::Expired => Err(eyre!("Transaction expired")),
                TxConfirmationStatus::Committed
                | TxConfirmationStatus::Queued
                | TxConfirmationStatus::Approved(_) => {
                    Err(eyre!("Transaction status not finalized"))
                }
            },
        )
    }

    async fn retry_transaction_committed<F>(
        mut check: F,
        delay: Duration,
        retries: usize,
    ) -> Result<Option<TxConfirmationStatus>>
    where
        F: FnMut() -> Result<Option<TxConfirmationStatus>>,
    {
        let mut last_err: Option<eyre::Report> = None;
        for attempt in 0..=retries {
            match check() {
                Ok(Some(outcome)) => match outcome {
                    status @ (TxConfirmationStatus::Queued
                    | TxConfirmationStatus::Approved(_)
                    | TxConfirmationStatus::Committed) => {
                        debug!(
                            attempt,
                            ?delay,
                            status = ?status,
                            "tx confirmation status not final; retrying"
                        );
                        if attempt == retries {
                            return Ok(None);
                        }
                        tokio::time::sleep(delay).await;
                    }
                    other => return Ok(Some(other)),
                },
                Ok(None) => {
                    debug!(
                        attempt,
                        ?delay,
                        "tx confirmation status not ready; retrying"
                    );
                    if attempt == retries {
                        return Ok(None);
                    }
                    tokio::time::sleep(delay).await;
                }
                Err(err) => {
                    if is_final_tx_confirmation_error(&err) {
                        return Err(unwrap_final_tx_confirmation_error(err));
                    }
                    debug!(attempt, ?delay, ?err, "tx confirmation status check failed");
                    last_err = Some(err);
                    if attempt == retries {
                        break;
                    }
                    tokio::time::sleep(delay).await;
                }
            }
        }
        Err(last_err.unwrap_or_else(|| eyre!("retry_transaction_committed exhausted")))
    }

    fn committed_transaction_matches_hash(
        tx: &crate::data_model::query::CommittedTransaction,
        target: HashOf<SignedTransaction>,
        entry_hash: HashOf<TransactionEntrypoint>,
    ) -> bool {
        if tx.entrypoint_hash().as_ref() == entry_hash.as_ref() {
            return true;
        }
        if hashes_match(&target, tx.entrypoint_hash().as_ref()) {
            return true;
        }
        match tx.entrypoint() {
            crate::data_model::transaction::TransactionEntrypoint::External(entry) => {
                entry.hash() == target
            }
            crate::data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                reveal.signed_transaction().hash() == target
            }
            crate::data_model::transaction::TransactionEntrypoint::SealedCommitment(_)
            | crate::data_model::transaction::TransactionEntrypoint::Time(_)
            | crate::data_model::transaction::TransactionEntrypoint::PrivateKaigi(_) => false,
        }
    }

    fn transaction_confirmation_status(
        &self,
        hash: HashOf<SignedTransaction>,
        entry_hash: HashOf<TransactionEntrypoint>,
    ) -> Result<Option<TxConfirmationStatus>> {
        match self.transaction_pipeline_status(hash, entry_hash) {
            Ok(Some(TxConfirmationStatus::Rejected(None))) => self
                .transaction_committed(hash, entry_hash)
                .map(|committed| committed.or(Some(TxConfirmationStatus::Rejected(None))))
                .map_err(|err| {
                    mark_tx_confirmation_transport_error_final(
                        err,
                        "committed transaction query failed because Torii is unreachable",
                    )
                }),
            Ok(Some(status)) => Ok(Some(status)),
            Ok(None) => self.transaction_committed(hash, entry_hash).map_err(|err| {
                mark_tx_confirmation_transport_error_final(
                    err,
                    "committed transaction query failed because Torii is unreachable",
                )
            }),
            Err(err) => {
                if is_tx_confirmation_connection_refused(&err) {
                    return Err(tx_confirmation_final_report(err.wrap_err(
                        "pipeline transaction status query failed because Torii is unreachable",
                    )));
                }
                warn!(
                    %hash,
                    ?err,
                    "pipeline status query failed; falling back to committed query"
                );
                self.transaction_committed(hash, entry_hash).map_err(|err| {
                    mark_tx_confirmation_transport_error_final(
                        err,
                        "committed transaction query failed because Torii is unreachable",
                    )
                })
            }
        }
    }

    fn transaction_pipeline_status(
        &self,
        hash: HashOf<SignedTransaction>,
        _entry_hash: HashOf<TransactionEntrypoint>,
    ) -> Result<Option<TxConfirmationStatus>> {
        match self.get_transaction_status_response_with_scope(hash, Some("local")) {
            Ok(Some(payload)) => Ok(tx_confirmation_status_from_pipeline_response(&payload)),
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn get_transaction_status_response_with_scope(
        &self,
        hash: HashOf<SignedTransaction>,
        scope: Option<&str>,
    ) -> Result<Option<PipelineTransactionStatusResponse>> {
        let hash_hex = bytes_to_hex(hash.as_ref());
        let url = join_torii_url(&self.torii_url, "v1/pipeline/transactions/status");
        let builder = self
            .default_request(HttpMethod::GET, url)
            .param("hash", &hash_hex)
            .header("Accept", APPLICATION_JSON);
        let builder = if let Some(scope) = scope {
            builder.param("scope", scope)
        } else {
            builder
        };
        let resp = self.send_builder(builder)?;
        match resp.status() {
            StatusCode::OK | StatusCode::ACCEPTED => {
                if resp.body().is_empty() {
                    return Ok(None);
                }
                let payload: PipelineTransactionStatusResponse =
                    Self::parse_typed_json_ok_response(
                        &resp,
                        "Failed to get pipeline transaction status",
                    )?;
                Ok(Some(payload))
            }
            StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(None),
            status => Err(eyre!(
                "Failed to get pipeline transaction status: {} {}",
                status,
                std::str::from_utf8(resp.body()).unwrap_or("")
            )),
        }
    }

    /// GET `/v1/pipeline/transactions/status` — typed pipeline status lookup by signed transaction hash.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response has an unexpected content type,
    /// or the typed JSON payload cannot be decoded.
    pub fn get_transaction_status_response(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> Result<Option<PipelineTransactionStatusResponse>> {
        self.get_transaction_status_response_with_scope(hash, None)
    }

    /// GET `/v1/pipeline/transactions/status?scope=local` — typed pipeline status lookup
    /// using explicit peer-local routing.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response has an unexpected content type,
    /// or the typed JSON payload cannot be decoded.
    pub fn get_transaction_status_response_local(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> Result<Option<PipelineTransactionStatusResponse>> {
        self.get_transaction_status_response_with_scope(hash, Some("local"))
    }

    /// GET `/v1/pipeline/transactions/status?scope=global` — typed pipeline status lookup
    /// using explicit global/fanout routing.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response has an unexpected content type,
    /// or the typed JSON payload cannot be decoded.
    pub fn get_transaction_status_response_auto(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> Result<Option<PipelineTransactionStatusResponse>> {
        self.get_transaction_status_response_with_scope(hash, Some("global"))
    }

    /// GET `/v1/triggers/completed` — list historical trigger completions from committed blocks.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response has an unexpected content type,
    /// or the typed JSON payload cannot be decoded.
    #[allow(clippy::too_many_arguments)]
    pub fn get_trigger_completions(
        &self,
        trigger_id: Option<&str>,
        entrypoint_hash: Option<&str>,
        outcome: Option<&str>,
        from_height: Option<u64>,
        to_height: Option<u64>,
        limit: Option<u64>,
        scan_limit_blocks: Option<u64>,
    ) -> Result<TriggerCompletionListResponse> {
        let url = join_torii_url(&self.torii_url, "v1/triggers/completed");
        let mut builder = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        if let Some(trigger_id) = trigger_id {
            builder = builder.param("id", trigger_id);
        }
        if let Some(entrypoint_hash) = entrypoint_hash {
            builder = builder.param("entrypoint_hash", entrypoint_hash);
        }
        if let Some(outcome) = outcome {
            builder = builder.param("outcome", outcome);
        }
        if let Some(from_height) = from_height {
            builder = builder.param("from_height", &from_height.to_string());
        }
        if let Some(to_height) = to_height {
            builder = builder.param("to_height", &to_height.to_string());
        }
        if let Some(limit) = limit {
            builder = builder.param("limit", &limit.to_string());
        }
        if let Some(scan_limit_blocks) = scan_limit_blocks {
            builder = builder.param("scan_limit_blocks", &scan_limit_blocks.to_string());
        }
        let resp = self.send_builder(builder)?;
        match resp.status() {
            StatusCode::OK | StatusCode::ACCEPTED => {
                Self::parse_typed_json_ok_response(&resp, "Failed to get trigger completions")
            }
            status => Err(eyre!(
                "Failed to get trigger completions: {} {}",
                status,
                std::str::from_utf8(resp.body()).unwrap_or("")
            )),
        }
    }

    /// GET `/v1/pipeline/transactions/status` — convenience status lookup mapped to [`TxConfirmationStatus`].
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response has an unexpected content type,
    /// or the typed JSON payload cannot be decoded.
    pub fn get_transaction_status(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> Result<Option<TxConfirmationStatus>> {
        Ok(self
            .get_transaction_status_response(hash)?
            .as_ref()
            .and_then(tx_confirmation_status_from_pipeline_response))
    }

    /// Poll `/v1/pipeline/transactions/status` until the transaction reaches a configured stop state.
    ///
    /// Applied, rejected, and expired always stop the wait because they are terminal outcomes.
    ///
    /// # Errors
    /// Returns an error if polling fails consistently, the endpoint returns an unknown status kind,
    /// or the timeout elapses before a stop state is observed.
    pub fn wait_for_transaction_terminal_status(
        &self,
        hash: HashOf<SignedTransaction>,
        options: TransactionWaitOptions,
    ) -> Result<TransactionWaitOutcome> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(self.wait_for_transaction_terminal_status_async(hash, options))
    }

    async fn wait_for_transaction_terminal_status_async(
        &self,
        hash: HashOf<SignedTransaction>,
        options: TransactionWaitOptions,
    ) -> Result<TransactionWaitOutcome> {
        let TransactionWaitOptions {
            timeout,
            poll_interval,
            terminal_statuses,
        } = options;
        let start = Instant::now();
        let poll_interval = if poll_interval == Duration::ZERO {
            Duration::from_millis(1)
        } else {
            poll_interval
        };
        let stop_statuses = if terminal_statuses.is_empty() {
            TransactionWaitOptions::default().terminal_statuses
        } else {
            terminal_statuses
        };
        let poll_scope = transaction_wait_status_scope(&stop_statuses);
        let target_description = format_transaction_wait_target(&stop_statuses);
        let mut attempts = 0_u64;
        let mut last_status: Option<String> = None;

        loop {
            attempts = attempts.saturating_add(1);
            if let Some(response) =
                self.get_transaction_status_response_with_scope(hash, Some(poll_scope))?
            {
                let kind = response.status.kind.as_str();
                last_status = Some(kind.to_owned());
                if tx_confirmation_status_from_pipeline_response(&response).is_none() {
                    return Err(eyre!(
                        "unsupported pipeline status kind `{kind}` for transaction {}; last_status={kind}",
                        response.hash
                    ));
                }
                if should_stop_waiting_on_pipeline_kind(kind, &stop_statuses) {
                    let block_height = response.status.block_height;
                    let rejection_reason = response.status.rejection_reason.clone();
                    let scope = response.scope.clone();
                    let resolved_from = response.resolved_from.clone();
                    let summary = response.summary.clone();
                    let diagnostics = response.diagnostics.clone();
                    let trigger_completions = response.trigger_completions.clone();
                    return Ok(TransactionWaitOutcome {
                        hash: response.hash.clone(),
                        terminal_kind: kind.to_owned(),
                        attempts,
                        elapsed_ms: elapsed_ms_u64(start.elapsed()),
                        block_height,
                        rejection_reason,
                        scope,
                        resolved_from,
                        summary,
                        diagnostics,
                        trigger_completions,
                        r#final: response,
                    });
                }
                if should_error_on_unrequested_transaction_failure(kind, &stop_statuses) {
                    return Err(eyre!(
                        "transaction {} reached terminal failure status `{kind}` before {target_description}; last_status={kind}",
                        response.hash
                    ));
                }
            }

            let elapsed = start.elapsed();
            if elapsed >= timeout {
                let last_status = last_status.unwrap_or_else(|| "not_observed".to_owned());
                return Err(eyre!(
                    "transaction did not reach {target_description} within {} ms; last_status={last_status}",
                    timeout.as_millis()
                ));
            }
            tokio::time::sleep(poll_interval.min(timeout.saturating_sub(elapsed))).await;
        }
    }

    fn transaction_committed(
        &self,
        hash: HashOf<SignedTransaction>,
        entry_hash: HashOf<TransactionEntrypoint>,
    ) -> Result<Option<TxConfirmationStatus>> {
        use crate::data_model::query::{
            CommittedTxFilters,
            dsl::CompoundPredicate,
            parameters::{FetchSize, Pagination},
            transaction::prelude::FindTransactions,
        };

        let one = NonZeroU64::new(1).expect("nonzero");
        let filters = CommittedTxFilters {
            entry_eq: Some(entry_hash),
            ..Default::default()
        };
        let snapshot = self
            .query(FindTransactions::new())
            .filter(CompoundPredicate::from_filters(filters))
            .with_pagination(Pagination::new(Some(one), 0))
            .with_fetch_size(FetchSize::new(Some(one)))
            .execute_all()?;
        let outcome = snapshot
            .iter()
            .find(|tx| Self::committed_transaction_matches_hash(tx, hash, entry_hash))
            .map(|tx| tx_confirmation_status_from_committed_result(tx.result()));
        debug!(
            %hash,
            snapshot_len = snapshot.len(),
            found = outcome.is_some(),
            "transaction_committed snapshot check"
        );
        Ok(outcome)
    }

    fn transaction_headers_without_content_type(&self) -> HashMap<String, String> {
        let mut headers = self.headers.clone();
        headers.retain(|name, _| !name.eq_ignore_ascii_case("content-type"));
        headers
    }

    fn prepare_transaction_payload_request<B: RequestBuilder>(
        &self,
        payload: &PreparedTransactionPayload,
    ) -> B {
        // Public Torii ingress accepts a versioned SignedTransaction; internal
        // TransactionEntrypoint wrapping happens on the server boundary.
        B::new(
            HttpMethod::POST,
            join_torii_url(&self.torii_url, torii_uri::TRANSACTION),
        )
        .headers(self.transaction_headers_without_content_type())
        .header("Content-Type", APPLICATION_NORITO)
        .header("Accept", self.wire_format_preference.accept_header())
        .body(payload.as_bytes().to_vec())
    }

    /// Submits and waits until the transaction is either rejected or committed.
    /// Returns rejection reason if transaction was rejected.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_blocking<I>(
        &self,
        instruction: I,
        fee_payment: FeePaymentIntent,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all_blocking(core::iter::once(instruction), fee_payment)
    }

    /// Submits and waits until the transaction is either rejected or committed.
    /// Returns rejection reason if transaction was rejected.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_all_blocking<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all_blocking_with_metadata(instructions, fee_payment, Metadata::default())
    }

    /// Submits and waits until the transaction is either rejected or committed.
    /// Allows to specify [`Metadata`] of [`TransactionBuilder`].
    /// Returns rejection reason if transaction was rejected.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_blocking_with_metadata<I>(
        &self,
        instruction: I,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        self.submit_all_blocking_with_metadata(core::iter::once(instruction), fee_payment, metadata)
    }

    /// Submits and waits until the transaction is either rejected or committed.
    /// Allows to specify [`Metadata`] of [`TransactionBuilder`].
    /// Returns rejection reason if transaction was rejected.
    ///
    /// # Errors
    /// Fails if sending transaction to peer fails or if it response with error
    pub fn submit_all_blocking_with_metadata<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>>
    where
        I: Into<InstructionBox>,
    {
        const MULTISIG_SIGNATORY: &str = "MULTISIG_SIGNATORY";
        let instructions: Vec<InstructionBox> = instructions.into_iter().map(Into::into).collect();

        // Guard against reserved multisig role names being registered by regular clients.
        // Server-side executors should enforce this, but we also short-circuit here to
        // avoid committing an invalid transaction when the executor is missing the check.
        for instr in &instructions {
            if let Some(RegisterBox::Role(register_role)) =
                instr.as_any().downcast_ref::<RegisterBox>()
                && register_role
                    .object()
                    .id()
                    .name()
                    .as_ref()
                    .starts_with(MULTISIG_SIGNATORY)
            {
                return Err(eyre!(
                    "reserved multisig role names may not be registered by clients"
                ));
            }
        }

        let payload =
            self.try_build_transaction_payload_from_items(instructions, fee_payment, metadata)?;
        let transaction = self.quote_and_sign_transaction_payload(payload)?;
        self.submit_transaction_blocking(&transaction)
    }

    /// Connect (through `WebSocket`) to listen for `Iroha` `pipeline` and `data` events.
    /// Pipeline events are emitted from the commit worker thread, so ordering with data events
    /// is not single-threaded.
    ///
    /// # Errors
    /// - Forwards from [`Self::events_handler`]
    /// - Forwards from `events_api::EventIterator::new`
    pub fn listen_for_events(
        &self,
        event_filters: impl IntoIterator<Item = impl Into<EventFilterBox>>,
    ) -> Result<impl Iterator<Item = Result<EventBox>>> {
        events_api::EventIterator::new(self.events_handler(event_filters)?)
    }

    /// Connect asynchronously (through `WebSocket`) to listen for `Iroha` `pipeline` and `data` events.
    /// Pipeline events are emitted from the commit worker thread, so ordering with data events
    /// is not single-threaded.
    ///
    /// # Errors
    /// - Forwards from [`Self::events_handler`]
    /// - Forwards from `events_api::AsyncEventStream::new`
    pub async fn listen_for_events_async(
        &self,
        event_filters: impl IntoIterator<Item = impl Into<EventFilterBox>> + Send,
    ) -> Result<AsyncEventStream> {
        events_api::AsyncEventStream::new(self.events_handler(event_filters)?).await
    }

    /// Constructs an Events API handler. With it, you can use any WS client you want.
    ///
    /// # Errors
    /// Fails if handler construction fails
    #[inline]
    pub fn events_handler(
        &self,
        event_filters: impl IntoIterator<Item = impl Into<EventFilterBox>>,
    ) -> Result<events_api::flow::Init> {
        events_api::flow::Init::new(
            event_filters.into_iter().map(Into::into).collect(),
            self.headers.clone(),
            join_torii_url(&self.torii_url, torii_uri::SUBSCRIPTION),
        )
    }

    /// Connect (through `WebSocket`) to listen for `Iroha` blocks
    ///
    /// # Errors
    /// - Forwards from [`Self::events_handler`]
    /// - Forwards from `blocks_api::BlockIterator::new`
    pub fn listen_for_blocks(
        &self,
        height: NonZeroU64,
    ) -> Result<impl Iterator<Item = Result<SignedBlock>>> {
        blocks_api::BlockIterator::new(self.blocks_handler(height)?)
    }

    /// Connect asynchronously (through `WebSocket`) to listen for `Iroha` blocks
    ///
    /// # Errors
    /// - Forwards from [`Self::events_handler`]
    /// - Forwards from `blocks_api::BlockIterator::new`
    pub async fn listen_for_blocks_async(&self, height: NonZeroU64) -> Result<AsyncBlockStream> {
        blocks_api::AsyncBlockStream::new(self.blocks_handler(height)?).await
    }

    /// Construct a handler for Blocks API. With this handler you can use any WS client you want.
    ///
    /// # Errors
    /// - if handler construction fails
    #[inline]
    pub fn blocks_handler(&self, height: NonZeroU64) -> Result<blocks_api::flow::Init> {
        blocks_api::flow::Init::new(
            height,
            self.headers.clone(),
            join_torii_url(&self.torii_url, torii_uri::BLOCKS_STREAM),
        )
    }

    /// Get value of config on peer
    ///
    /// # Errors
    /// Fails if sending request or decoding fails
    /// Fetch node configuration via `/v1/config`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, response is non-OK, or decoding fails.
    pub fn get_config(&self) -> Result<ConfigGetDTO> {
        let url = join_torii_url(&self.torii_url, torii_uri::CONFIGURATION);
        let resp = self.send_builder(
            self.operator_signed_request(HttpMethod::GET, url, Vec::new())?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON),
        )?;

        require_http_status(&resp, StatusCode::OK, "Failed to get configuration")?;
        let s = std::str::from_utf8(resp.body()).wrap_err("Invalid UTF-8")?;
        norito::json::from_json_fast_smart::<ConfigGetDTO>(s).map_err(|e| eyre!("{e}"))
    }

    /// Convenience helper returning only the confidential gas schedule.
    ///
    /// # Errors
    /// Returns an error if fetching the configuration fails or the payload cannot be decoded.
    pub fn get_confidential_gas_schedule(&self) -> Result<ConfidentialGasDTO> {
        self.get_config().map(|cfg| cfg.confidential_gas)
    }

    /// Send a request to change the configuration of a specified field.
    ///
    /// # Errors
    /// If sending request or decoding fails
    /// Update node configuration via `/v1/config`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails or response is non-OK.
    pub fn set_config(&self, dto: &ConfigUpdateDTO) -> Result<()> {
        // Prefer Norito's fast JSON writer when available
        let body = norito::json::to_json(dto)
            .map(std::string::String::into_bytes)
            .wrap_err(format!("Failed to serialize {dto:?}"))?;
        let url = join_torii_url(&self.torii_url, torii_uri::CONFIGURATION);
        let resp = self.send_builder(
            self.operator_signed_request(HttpMethod::POST, url, body)?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON),
        )?;

        require_http_status(&resp, StatusCode::ACCEPTED, "Failed to post configuration")?;

        Ok(())
    }

    /// Gets network status seen from the peer
    ///
    /// Tries Norito first (preferred, compact and stable), then gracefully falls back
    /// to JSON if the server responds with a JSON payload.
    ///
    /// # Errors
    /// Fails if sending request or decoding fails for both Norito and JSON formats.
    /// Fetch node `/status`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, response is non-OK, or decoding fails.
    pub fn get_status(&self) -> Result<Status> {
        let mut builder = DefaultRequestBuilder::new(
            HttpMethod::GET,
            join_torii_url(&self.torii_url, torii_uri::STATUS),
        )
        .headers(self.headers.clone());
        if self.torii_request_timeout != Duration::ZERO {
            builder = builder.timeout(self.torii_request_timeout);
        }
        let resp = self.send_builder(builder.header(
            http::header::ACCEPT,
            self.wire_format_preference.accept_header(),
        ))?;
        match decode_status_response(&resp) {
            Ok(status) => Ok(status),
            Err(first_err) => {
                let json_resp = self.send_builder(
                    self.default_request(
                        HttpMethod::GET,
                        join_torii_url(&self.torii_url, torii_uri::STATUS),
                    )
                    .header(http::header::ACCEPT, APPLICATION_JSON),
                )?;
                match decode_status_response(&json_resp) {
                    Ok(status) => Ok(status),
                    Err(json_err) => Err(eyre!(
                        "Norito decode failed: {first}; JSON fallback failed: {second}",
                        first = first_err,
                        second = json_err
                    )),
                }
            }
        }
    }

    #[cfg(test)]
    fn decode_status_for_test(resp: &Response<Vec<u8>>) -> Result<Status> {
        decode_status_response(resp)
    }

    /// Prepares http-request to implement [`Self::get_status`] on your own.
    ///
    /// # Errors
    /// Fails if request build fails
    pub fn prepare_status_request<B: RequestBuilder>(&self) -> B {
        B::new(
            HttpMethod::GET,
            join_torii_url(&self.torii_url, torii_uri::STATUS),
        )
        .headers(self.headers.clone())
    }

    /// Fetch and validate the exact current Nexus lane catalog and incarnation commitments.
    ///
    /// # Errors
    /// Returns an error for non-success responses, malformed JSON/Norito,
    /// unsupported status versions, non-canonical catalogs, or hash mismatch.
    pub fn get_lane_lifecycle_status(&self) -> Result<LaneLifecycleStatusV1> {
        let response = self.send_builder(
            self.default_request(
                HttpMethod::GET,
                join_torii_url(&self.torii_url, torii_uri::NEXUS_LANE_LIFECYCLE),
            )
            .header(
                http::header::ACCEPT,
                self.wire_format_preference.accept_header(),
            ),
        )?;
        decode_lane_lifecycle_status_response(&response)
    }

    /// Fetch the current lane catalog and submit a consensus-replayed lifecycle update.
    ///
    /// The transaction uses `SetParameter(nexus_lane_lifecycle_v1)` and is signed
    /// by this client's configured account key. A concurrent catalog change is
    /// surfaced as the normal blocking transaction rejection; this helper never
    /// retries against newly fetched catalog or incarnation commitments without
    /// caller review.
    ///
    /// # Errors
    /// Returns an error when Nexus is disabled, status validation fails, the
    /// signed transaction is rejected (including stale catalog or incarnation
    /// commitments), or finality cannot be observed.
    pub fn submit_lane_lifecycle_blocking(
        &self,
        plan: LaneLifecyclePlan,
    ) -> Result<HashOf<SignedTransaction>> {
        let status = self.get_lane_lifecycle_status()?;
        if !status.nexus_enabled {
            return Err(eyre!(
                "Nexus lane lifecycle is disabled on the serving node"
            ));
        }
        let catalog = status
            .validate()
            .wrap_err("invalid Nexus lane lifecycle status")?;
        let parameter = LaneLifecycleParameterV1::new(&catalog, &status.incarnations, plan)
            .wrap_err("failed to bind Nexus lane incarnation commitments")?
            .into_custom_parameter();
        self.submit_blocking(
            SetParameter::new(Parameter::Custom(parameter)),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
    }

    #[cfg(test)]
    fn decode_lane_lifecycle_status_for_test(
        response: &Response<Vec<u8>>,
    ) -> Result<LaneLifecycleStatusV1> {
        decode_lane_lifecycle_status_response(response)
    }

    /// Fetch the active Torii API version (block header version string).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, response is non-OK, or decoding fails.
    ///
    pub fn get_server_version(&self) -> Result<String> {
        let resp = self
            .default_request(
                HttpMethod::GET,
                join_torii_url(&self.torii_url, torii_uri::API_VERSION),
            )
            .header(http::header::ACCEPT, "text/plain")
            .build()?
            .send()?;

        require_http_status(&resp, StatusCode::OK, "Failed to get server version")?;
        let body = std::str::from_utf8(resp.body())
            .wrap_err("Server version response was not valid UTF-8")?
            .trim();
        if body.is_empty() {
            return Err(eyre!("Server version response was empty"));
        }
        Ok(body.to_string())
    }

    /// Convenience: fetch recent shielded roots as JSON from the app API `/v1/zk/roots` endpoint.
    /// This is an operator/testing helper and not consensus‑critical.
    ///
    /// # Errors
    /// - Network or HTTP build errors
    /// - Non‑200 response
    /// - JSON decode failure
    pub fn get_zk_roots_json(&self, asset_id: &str, max: u32) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/zk/roots");
        let body = norito::json::to_vec(&norito::json!({
            "asset_id": asset_id,
            "max": max,
        }))?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", "application/json")
                .body(body),
        )?;
        require_http_status(&resp, StatusCode::OK, "Failed to get zk roots")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// Fetch current execution witness snapshot as JSON from `/v1/debug/witness`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_debug_witness_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/debug/witness");
        let resp = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        require_http_status(&resp, StatusCode::OK, "Failed to get witness (json)")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// Fetch current execution witness snapshot as Norito-encoded bytes.
    /// Prefers Accept-driven `/v1/debug/witness` and falls back to `.bin`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails or both endpoints return non-OK responses.
    pub fn get_debug_witness_norito(&self) -> Result<Vec<u8>> {
        // Try Accept-driven path first
        let url = join_torii_url(&self.torii_url, "v1/debug/witness");
        let resp = self.send_prepared_request(
            self.default_request(HttpMethod::GET, url)
                .header("Accept", "application/x-norito")
                .build()?,
        )?;
        require_http_status(&resp, StatusCode::OK, "Failed to get witness (norito)")?;
        Ok(resp.into_body())
    }

    /// Canonical-account-signed POST `/v1/aliases/setup/plan`.
    ///
    /// The endpoint is read-only: the request contains only declarative setup
    /// intents and returns the exact ordinary-transaction instruction frames a
    /// client may later verify, sign, and submit.
    ///
    /// # Errors
    /// Returns an error if request serialization, canonical request signing, or
    /// the HTTP call fails.
    pub fn post_alias_setup_plan(
        &self,
        request: &AliasSetupPlanRequestV1,
    ) -> Result<Response<Vec<u8>>> {
        if request.schema_version != AliasSetupPlanRequestV1::VERSION {
            return Err(eyre!(
                "unsupported alias setup request version {}; expected {}",
                request.schema_version,
                AliasSetupPlanRequestV1::VERSION,
            ));
        }
        let url = join_torii_url(&self.torii_url, "v1/aliases/setup/plan");
        let body = norito::json::to_vec(request)?;
        self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )
    }

    /// Request and fully verify one executable alias setup plan.
    ///
    /// In addition to verifying the plan hash and exact instruction frames,
    /// this binds the response to this client's configured account and chain and
    /// rejects expired plans.
    ///
    /// # Errors
    /// Returns an error for request failures, non-success planner responses,
    /// malformed JSON, an invalid plan, an authority/chain mismatch, or expiry.
    pub fn plan_alias_setup(
        &self,
        request: &AliasSetupPlanRequestV1,
    ) -> Result<AliasTransactionPlanV1> {
        let response = self.post_alias_setup_plan(request)?;
        if response.status() != StatusCode::OK {
            let status = response.status();
            let detail = String::from_utf8_lossy(response.body());
            let detail = detail.trim();
            if status == StatusCode::CONFLICT {
                return Err(eyre!(
                    "alias setup conflicts with live state; no executable plan was returned{}",
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                ));
            }
            return Err(eyre!(
                "alias setup planning failed with HTTP status {status}{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }
        let plan: AliasTransactionPlanV1 = norito::json::from_slice(response.body())
            .wrap_err("decode alias setup transaction plan")?;
        self.verify_alias_setup_plan_for_request(request, &plan)?;
        Ok(plan)
    }

    /// Verify an alias setup plan against this client's signing context.
    ///
    /// The returned vector contains the exact ordered instructions that may be
    /// placed into one ordinary transaction. No transaction is created or sent.
    ///
    /// # Errors
    /// Returns an error when plan verification fails, the plan belongs to a
    /// different authority or chain, or its deadline has passed.
    pub fn verify_alias_setup_plan(
        &self,
        plan: &AliasTransactionPlanV1,
    ) -> Result<Vec<InstructionBox>> {
        if plan.body.authority != self.account {
            return Err(eyre!(
                "alias setup plan authority `{}` does not match client authority `{}`",
                plan.body.authority,
                self.account,
            ));
        }
        if plan.body.chain_id != self.chain {
            return Err(eyre!(
                "alias setup plan chain `{}` does not match client chain `{}`",
                plan.body.chain_id,
                self.chain,
            ));
        }
        let now_ms: u64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        if now_ms > plan.body.valid_until_ms {
            return Err(eyre!(
                "alias setup plan expired at {} (current time is {now_ms})",
                plan.body.valid_until_ms,
            ));
        }
        decode_and_verify_alias_setup_plan(plan)
    }

    /// Verify a plan against both this client and the exact signed planner request.
    ///
    /// # Errors
    /// Returns an error for any context, deadline, hash, frame, ordering,
    /// completeness, acquisition-term, or quote-guard mismatch.
    pub fn verify_alias_setup_plan_for_request(
        &self,
        request: &AliasSetupPlanRequestV1,
        plan: &AliasTransactionPlanV1,
    ) -> Result<Vec<InstructionBox>> {
        self.verify_alias_setup_plan(plan)?;
        decode_and_verify_alias_setup_plan_for_request(request, plan)
    }

    /// Verify, locally sign, and submit one alias setup plan.
    ///
    /// The complete ordered `EnsureAlias` vector is placed into one ordinary
    /// transaction and sent through the existing transaction endpoint. The
    /// planner is never called again and the plan is never split.
    ///
    /// # Errors
    /// Returns an error when plan verification, fee quoting, local signing, or
    /// transaction submission fails.
    pub fn submit_alias_setup_plan(
        &self,
        plan: &AliasTransactionPlanV1,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>> {
        let instructions = self.verify_alias_setup_plan(plan)?;
        self.submit_all_with_metadata(instructions, fee_payment, metadata)
            .wrap_err("submit verified alias setup plan")
    }

    /// Verify, locally sign, submit, and wait for one alias setup plan.
    ///
    /// # Errors
    /// Returns an error when plan verification, fee quoting, local signing,
    /// submission, or final transaction confirmation fails.
    pub fn submit_alias_setup_plan_blocking(
        &self,
        plan: &AliasTransactionPlanV1,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<HashOf<SignedTransaction>> {
        let instructions = self.verify_alias_setup_plan(plan)?;
        self.submit_all_blocking_with_metadata(instructions, fee_payment, metadata)
            .wrap_err("submit and confirm verified alias setup plan")
    }

    /// Canonical-account-signed POST `/v1/aliases/lease/renew/plan`.
    ///
    /// # Errors
    /// Returns an error if request serialization, canonical request signing, or
    /// the read-only planner HTTP call fails.
    pub fn post_alias_lease_renew_plan(
        &self,
        request: &AliasLeaseRenewPlanRequestV1,
    ) -> Result<Response<Vec<u8>>> {
        if request.schema_version != AliasLeaseRenewPlanRequestV1::VERSION {
            return Err(eyre!(
                "unsupported alias renewal request version {}; expected {}",
                request.schema_version,
                AliasLeaseRenewPlanRequestV1::VERSION,
            ));
        }
        let url = join_torii_url(&self.torii_url, "v1/aliases/lease/renew/plan");
        let body = norito::json::to_vec(request)?;
        self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )
    }

    /// Request and fully verify one executable alias lease-renewal plan.
    ///
    /// # Errors
    /// Returns an error for HTTP, structured conflict, decoding, context,
    /// deadline, plan hash, quote, or exact-frame verification failures.
    pub fn plan_alias_lease_renewal(
        &self,
        request: &AliasLeaseRenewPlanRequestV1,
    ) -> Result<AliasLifecycleTransactionPlanV1> {
        let response = self.post_alias_lease_renew_plan(request)?;
        if response.status() != StatusCode::OK {
            let status = response.status();
            let detail = String::from_utf8_lossy(response.body());
            return Err(eyre!(
                "alias lease renewal planning failed with HTTP status {status}{}",
                if detail.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", detail.trim())
                }
            ));
        }
        let plan: AliasLifecycleTransactionPlanV1 = norito::json::from_slice(response.body())
            .wrap_err("decode alias lease renewal transaction plan")?;
        self.verify_alias_renewal_plan_for_request(request, &plan)?;
        Ok(plan)
    }

    /// Canonical-account-signed POST `/v1/aliases/auto-renew/plan`.
    ///
    /// # Errors
    /// Returns an error if request serialization, canonical request signing, or
    /// the read-only planner HTTP call fails.
    pub fn post_alias_auto_renew_plan(
        &self,
        request: &AliasAutoRenewPlanRequestV1,
    ) -> Result<Response<Vec<u8>>> {
        if request.schema_version != AliasAutoRenewPlanRequestV1::VERSION {
            return Err(eyre!(
                "unsupported alias auto-renew request version {}; expected {}",
                request.schema_version,
                AliasAutoRenewPlanRequestV1::VERSION,
            ));
        }
        let url = join_torii_url(&self.torii_url, "v1/aliases/auto-renew/plan");
        let body = norito::json::to_vec(request)?;
        self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )
    }

    /// Request and fully verify one alias auto-renew configuration plan.
    ///
    /// Exact existing configuration returns a verified no-op plan with no
    /// instruction. Changed configuration returns one exact ordinary-transaction
    /// instruction.
    ///
    /// # Errors
    /// Returns an error for HTTP, structured conflict, decoding, context,
    /// deadline, plan hash, or exact-frame verification failures.
    pub fn plan_alias_auto_renew(
        &self,
        request: &AliasAutoRenewPlanRequestV1,
    ) -> Result<AliasLifecycleTransactionPlanV1> {
        let response = self.post_alias_auto_renew_plan(request)?;
        if response.status() != StatusCode::OK {
            let status = response.status();
            let detail = String::from_utf8_lossy(response.body());
            return Err(eyre!(
                "alias auto-renew planning failed with HTTP status {status}{}",
                if detail.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", detail.trim())
                }
            ));
        }
        let plan: AliasLifecycleTransactionPlanV1 = norito::json::from_slice(response.body())
            .wrap_err("decode alias auto-renew transaction plan")?;
        self.verify_alias_auto_renew_plan_for_request(request, &plan)?;
        Ok(plan)
    }

    /// Verify an alias lifecycle plan against this client's signing context.
    ///
    /// # Errors
    /// Returns an error when hash/frame verification fails, the plan belongs to
    /// another authority or chain, or its deadline has passed.
    pub fn verify_alias_lifecycle_plan(
        &self,
        plan: &AliasLifecycleTransactionPlanV1,
    ) -> Result<Option<InstructionBox>> {
        if plan.body.authority != self.account {
            return Err(eyre!(
                "alias lifecycle plan authority `{}` does not match client authority `{}`",
                plan.body.authority,
                self.account,
            ));
        }
        if plan.body.chain_id != self.chain {
            return Err(eyre!(
                "alias lifecycle plan chain `{}` does not match client chain `{}`",
                plan.body.chain_id,
                self.chain,
            ));
        }
        let now_ms: u64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        if now_ms > plan.body.valid_until_ms {
            return Err(eyre!(
                "alias lifecycle plan expired at {} (current time is {now_ms})",
                plan.body.valid_until_ms,
            ));
        }
        decode_and_verify_alias_lifecycle_plan(plan)
    }

    /// Verify a lifecycle plan against an exact signed lease-renewal request.
    ///
    /// # Errors
    /// Returns an error for context, expiry, hash, quote, frame, or request mismatch.
    pub fn verify_alias_renewal_plan_for_request(
        &self,
        request: &AliasLeaseRenewPlanRequestV1,
        plan: &AliasLifecycleTransactionPlanV1,
    ) -> Result<InstructionBox> {
        self.verify_alias_lifecycle_plan(plan)?;
        decode_and_verify_alias_renewal_plan_for_request(request, plan)
    }

    /// Verify a lifecycle plan against an exact signed auto-renew request.
    ///
    /// # Errors
    /// Returns an error for context, expiry, hash, frame, or request mismatch.
    pub fn verify_alias_auto_renew_plan_for_request(
        &self,
        request: &AliasAutoRenewPlanRequestV1,
        plan: &AliasLifecycleTransactionPlanV1,
    ) -> Result<Option<InstructionBox>> {
        self.verify_alias_lifecycle_plan(plan)?;
        decode_and_verify_alias_auto_renew_plan_for_request(request, plan)
    }

    /// Verify, locally sign, and submit one alias lifecycle plan.
    ///
    /// A verified no-op returns `Ok(None)` without creating a transaction.
    ///
    /// # Errors
    /// Returns an error when plan verification, fee quoting, local signing, or
    /// transaction submission fails.
    pub fn submit_alias_lifecycle_plan(
        &self,
        plan: &AliasLifecycleTransactionPlanV1,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<Option<HashOf<SignedTransaction>>> {
        let Some(instruction) = self.verify_alias_lifecycle_plan(plan)? else {
            return Ok(None);
        };
        self.submit_all_with_metadata([instruction], fee_payment, metadata)
            .map(Some)
            .wrap_err("submit verified alias lifecycle plan")
    }

    /// Verify, locally sign, submit, and wait for one alias lifecycle plan.
    ///
    /// A verified no-op returns `Ok(None)` without creating a transaction.
    ///
    /// # Errors
    /// Returns an error when plan verification, fee quoting, local signing,
    /// submission, or final transaction confirmation fails.
    pub fn submit_alias_lifecycle_plan_blocking(
        &self,
        plan: &AliasLifecycleTransactionPlanV1,
        fee_payment: FeePaymentIntent,
        metadata: Metadata,
    ) -> Result<Option<HashOf<SignedTransaction>>> {
        let Some(instruction) = self.verify_alias_lifecycle_plan(plan)? else {
            return Ok(None);
        };
        self.submit_all_blocking_with_metadata([instruction], fee_payment, metadata)
            .map(Some)
            .wrap_err("submit and confirm verified alias lifecycle plan")
    }

    /// Token-authenticated, read-only `POST /v1/accounts/onboard/plan`.
    ///
    /// The dedicated credential is sent only in the onboarding header. The
    /// request body contains no key, raw token, payment proof, or payer field.
    ///
    /// # Errors
    /// Returns an error if request normalization, token validation, JSON
    /// encoding, request construction, or the HTTP call fails.
    pub fn post_account_onboarding_plan(
        &self,
        request: &AccountOnboardingPlanRequestV1,
        onboarding_token: &str,
    ) -> Result<Response<Vec<u8>>> {
        let canonical_request = request.canonicalized()?;
        let token = validate_account_onboarding_token(onboarding_token)?;
        let url = join_torii_url(&self.torii_url, "v1/accounts/onboard/plan");
        let body = norito::json::to_vec(&canonical_request)?;
        self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON)
                .header("x-iroha-onboarding-token", token)
                .body(body),
        )
    }

    /// Request and locally verify a stateless sponsored-onboarding receipt.
    ///
    /// # Errors
    /// Returns an error for HTTP failure, receipt decoding, request substitution,
    /// an invalid signer/hash, a different chain, expiry, or non-canonical frames.
    pub fn plan_account_onboarding(
        &self,
        request: &AccountOnboardingPlanRequestV1,
        onboarding_token: &str,
    ) -> Result<AccountOnboardingPlanReceiptV1> {
        let response = self.post_account_onboarding_plan(request, onboarding_token)?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "account onboarding planning failed with HTTP status {}",
                response.status()
            ));
        }
        let receipt: AccountOnboardingPlanReceiptV1 = norito::json::from_slice(response.body())
            .wrap_err("decode account onboarding plan receipt")?;
        self.verify_account_onboarding_plan_for_request(request, &receipt)?;
        Ok(receipt)
    }

    /// Verify a sponsored onboarding receipt in this client's chain context.
    ///
    /// # Errors
    /// Returns an error for a substituted request, invalid receipt signature or
    /// frames, chain mismatch, or expired deadline.
    pub fn verify_account_onboarding_plan_for_request(
        &self,
        request: &AccountOnboardingPlanRequestV1,
        receipt: &AccountOnboardingPlanReceiptV1,
    ) -> Result<Vec<InstructionBox>> {
        if receipt.body.chain_id != self.chain {
            return Err(eyre!(
                "account onboarding receipt chain `{}` does not match client chain `{}`",
                receipt.body.chain_id,
                self.chain,
            ));
        }
        let now_ms: u64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        if now_ms > receipt.body.valid_until_ms {
            return Err(eyre!(
                "account onboarding receipt expired at {} (current time is {now_ms})",
                receipt.body.valid_until_ms,
            ));
        }
        decode_and_verify_account_onboarding_plan_for_request(request, receipt)
    }

    /// Token-authenticated apply of one exact sponsored-onboarding receipt.
    ///
    /// # Errors
    /// Returns an error if the receipt is invalid for this client, token
    /// validation or JSON encoding fails, or the HTTP call fails.
    pub fn post_account_onboarding_apply(
        &self,
        receipt: &AccountOnboardingPlanReceiptV1,
        onboarding_token: &str,
    ) -> Result<Response<Vec<u8>>> {
        self.verify_account_onboarding_plan_for_request(&receipt.body.request, receipt)?;
        let token = validate_account_onboarding_token(onboarding_token)?;
        let url = join_torii_url(&self.torii_url, "v1/accounts/onboard");
        let body = norito::json::to_vec(&AccountOnboardingApplyRequestV1 {
            receipt: receipt.clone(),
        })?;
        self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header(http::header::CONTENT_TYPE, APPLICATION_JSON)
                .header(http::header::ACCEPT, APPLICATION_JSON)
                .header("x-iroha-onboarding-token", token)
                .body(body),
        )
    }

    /// Revalidate and apply one stateless sponsored-onboarding receipt.
    ///
    /// Exact replay returns [`AccountOnboardingStatusV1::Unchanged`] without a
    /// transaction hash. Create and repair results contain one queued hash.
    ///
    /// # Errors
    /// Returns an error for receipt, token, HTTP, response-decoding, or response
    /// consistency failures.
    pub fn apply_account_onboarding(
        &self,
        receipt: &AccountOnboardingPlanReceiptV1,
        onboarding_token: &str,
    ) -> Result<AccountOnboardingResponseV1> {
        let response = self.post_account_onboarding_apply(receipt, onboarding_token)?;
        if !matches!(response.status(), StatusCode::OK | StatusCode::ACCEPTED) {
            return Err(eyre!(
                "account onboarding apply failed with HTTP status {}",
                response.status()
            ));
        }
        let wire: AccountOnboardingResponseWireV1 = norito::json::from_slice(response.body())
            .wrap_err("decode account onboarding apply response")?;
        let status = match wire.status.as_str() {
            "Queued" => AccountOnboardingStatusV1::Queued,
            "Repaired" => AccountOnboardingStatusV1::Repaired,
            "Unchanged" => AccountOnboardingStatusV1::Unchanged,
            _ => {
                return Err(eyre!(
                    "account onboarding response has unknown status `{}`",
                    wire.status
                ));
            }
        };
        let result = AccountOnboardingResponseV1 {
            account_id: wire.account_id,
            alias: wire.alias,
            tx_hash_hex: wire.tx_hash_hex,
            status,
            disposition: wire.disposition,
        };
        ensure_canonical_i105_account_id(&result.account_id, "response.account_id")?;
        let alias = result
            .alias
            .parse::<AccountAliasName>()
            .map_err(|error| eyre!("invalid response alias: {error}"))?
            .to_string();
        if result.account_id != receipt.body.request.account_id
            || alias != receipt.body.request.alias
            || result.alias != alias
        {
            return Err(eyre!(
                "account onboarding response account or alias differs from the receipt"
            ));
        }
        if !onboarding_disposition_transition_allowed(
            receipt.body.resource.disposition,
            result.disposition,
        ) {
            return Err(eyre!(
                "account onboarding response disposition is not an allowed transition from the receipt"
            ));
        }
        match result.status {
            AccountOnboardingStatusV1::Unchanged => {
                if response.status() != StatusCode::OK
                    || result.tx_hash_hex.is_some()
                    || result.disposition != AliasPlanDispositionV1::NoOp
                {
                    return Err(eyre!(
                        "unchanged account onboarding response has an invalid status, hash, or disposition"
                    ));
                }
            }
            AccountOnboardingStatusV1::Queued => {
                let tx_hash = result.tx_hash_hex.as_deref().ok_or_else(|| {
                    eyre!("queued account onboarding response is missing tx_hash_hex")
                })?;
                if response.status() != StatusCode::ACCEPTED
                    || result.disposition != AliasPlanDispositionV1::Create
                    || tx_hash.len() != 64
                    || tx_hash != tx_hash.to_ascii_lowercase()
                    || hex::decode(tx_hash).is_err()
                {
                    return Err(eyre!(
                        "queued account onboarding response has an invalid status or tx_hash_hex"
                    ));
                }
            }
            AccountOnboardingStatusV1::Repaired => {
                let tx_hash = result.tx_hash_hex.as_deref().ok_or_else(|| {
                    eyre!("repaired account onboarding response is missing tx_hash_hex")
                })?;
                if response.status() != StatusCode::ACCEPTED
                    || !matches!(
                        result.disposition,
                        AliasPlanDispositionV1::Repair | AliasPlanDispositionV1::NoOp
                    )
                    || tx_hash.len() != 64
                    || tx_hash != tx_hash.to_ascii_lowercase()
                    || hex::decode(tx_hash).is_err()
                {
                    return Err(eyre!(
                        "repaired account onboarding response has an invalid status, hash, or disposition"
                    ));
                }
            }
        }
        Ok(result)
    }

    /// Fetch the authenticated account-onboarding readiness report.
    ///
    /// The dedicated credential is sent only in the onboarding header and is
    /// never serialized into a request body.
    ///
    /// # Errors
    /// Returns an error if the token is empty, the HTTP call fails, Torii
    /// rejects the credential, or the shared readiness report cannot be decoded.
    pub fn get_account_onboarding_readiness(
        &self,
        onboarding_token: &str,
    ) -> Result<AliasSetupReportV1> {
        let onboarding_token = validate_account_onboarding_token(onboarding_token)?;
        let url = join_torii_url(&self.torii_url, "v1/accounts/onboarding/readiness");
        let response = self.send_builder(
            self.default_request(HttpMethod::GET, url)
                .header("x-iroha-onboarding-token", onboarding_token)
                .header(http::header::ACCEPT, APPLICATION_JSON),
        )?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "account onboarding readiness failed with HTTP status {}",
                response.status()
            ));
        }
        norito::json::from_slice(response.body())
            .wrap_err("decode account onboarding readiness report")
    }

    /// Resolve a canonical account alias without account authentication.
    ///
    /// This variant is intended for aliases in public dataspaces. Restricted
    /// dataspaces reject unsigned requests without revealing whether the alias exists.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested alias.
    ///
    /// # Errors
    /// Returns an error if the typed alias is invalid, request construction,
    /// JSON serialization, or HTTP transport fails, or Torii returns a
    /// malformed, non-canonical, or substituted response.
    pub fn resolve_account_alias_unsigned(
        &self,
        alias: &AccountAliasName,
    ) -> Result<Option<AccountAliasResolutionV1>> {
        ensure_typed_account_alias_is_canonical(alias, "alias")?;
        let url = join_torii_url(&self.torii_url, "v1/aliases/resolve");
        let body = norito::json::to_vec(&AccountAliasResolveRequestWireV1 {
            alias: alias.to_string(),
        })?;
        let response = self.send_builder(
            self.request_without_canonical_account_auth(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        decode_account_alias_resolution(&response, alias)
    }

    /// Resolve a canonical account alias with canonical account authentication.
    ///
    /// The request carries the configured account, signature, timestamp, and nonce headers.
    /// Use this variant when resolving aliases in restricted dataspaces.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested alias.
    ///
    /// # Errors
    /// Returns an error if the typed alias is invalid, request signing,
    /// construction, JSON serialization, or HTTP transport fails, or Torii
    /// returns a malformed, non-canonical, or substituted response.
    pub fn resolve_account_alias_authenticated(
        &self,
        alias: &AccountAliasName,
    ) -> Result<Option<AccountAliasResolutionV1>> {
        ensure_typed_account_alias_is_canonical(alias, "alias")?;
        let url = join_torii_url(&self.torii_url, "v1/aliases/resolve");
        let body = norito::json::to_vec(&AccountAliasResolveRequestWireV1 {
            alias: alias.to_string(),
        })?;
        let response = self.send_account_signed_json(url, body)?;
        decode_account_alias_resolution(&response, alias)
    }

    /// Resolve an exact alias index without account authentication.
    ///
    /// This variant is intended for indexes in public dataspaces. Restricted
    /// dataspaces reject unsigned requests without revealing whether the index exists.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested index.
    ///
    /// # Errors
    /// Returns an error if request construction, JSON serialization, or HTTP
    /// transport fails, or Torii returns a malformed, non-canonical, or
    /// substituted response.
    pub fn resolve_account_alias_index_unsigned(
        &self,
        index: AliasIndex,
    ) -> Result<Option<AccountAliasIndexResolutionV1>> {
        let url = join_torii_url(&self.torii_url, "v1/aliases/resolve-index");
        let body = norito::json::to_vec(&AccountAliasResolveIndexRequestWireV1 { index: index.0 })?;
        let response = self.send_builder(
            self.request_without_canonical_account_auth(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        decode_account_alias_index_resolution(&response, index)
    }

    /// Resolve an exact alias index with canonical account authentication.
    ///
    /// The request carries the configured account, signature, timestamp, and nonce headers.
    /// Use this variant when resolving indexes in restricted dataspaces.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested index.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, JSON serialization,
    /// or HTTP transport fails, or Torii returns a malformed, non-canonical,
    /// or substituted response.
    pub fn resolve_account_alias_index_authenticated(
        &self,
        index: AliasIndex,
    ) -> Result<Option<AccountAliasIndexResolutionV1>> {
        let url = join_torii_url(&self.torii_url, "v1/aliases/resolve-index");
        let body = norito::json::to_vec(&AccountAliasResolveIndexRequestWireV1 { index: index.0 })?;
        let response = self.send_account_signed_json(url, body)?;
        decode_account_alias_index_resolution(&response, index)
    }

    /// List aliases bound to an account without account authentication.
    ///
    /// Results contain only entries visible through public dataspace policy. Restricted entries
    /// are filtered before pagination and totals are calculated.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested account and filters.
    ///
    /// # Errors
    /// Returns an error if request construction, JSON serialization, or HTTP
    /// transport fails, or Torii returns malformed, non-canonical,
    /// non-deterministically ordered, or substituted data.
    pub fn list_account_aliases_unsigned(
        &self,
        request: &AccountAliasesByAccountRequestV1,
    ) -> Result<Option<AccountAliasesByAccountV1>> {
        let url = join_torii_url(&self.torii_url, "v1/aliases/by-account");
        let body = norito::json::to_vec(request)?;
        let response = self.send_builder(
            self.request_without_canonical_account_auth(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        decode_account_aliases_by_account(&response, request)
    }

    /// List aliases bound to an account with canonical account authentication.
    ///
    /// The request carries the configured account, signature, timestamp, and nonce headers so
    /// Torii can include restricted aliases that the configured account may resolve.
    /// A `404` is returned as `Ok(None)`; successful responses are strictly
    /// pinned to the requested account and filters.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, JSON serialization,
    /// or HTTP transport fails, or Torii returns malformed, non-canonical,
    /// non-deterministically ordered, or substituted data.
    pub fn list_account_aliases_authenticated(
        &self,
        request: &AccountAliasesByAccountRequestV1,
    ) -> Result<Option<AccountAliasesByAccountV1>> {
        let url = join_torii_url(&self.torii_url, "v1/aliases/by-account");
        let body = norito::json::to_vec(request)?;
        let response = self.send_account_signed_json(url, body)?;
        decode_account_aliases_by_account(&response, request)
    }

    /// Account-signed GET `/v1/accounts/{account_id}/permissions` retaining the exact response.
    ///
    /// The route returns effective permissions (direct grants plus assigned-role grants) for one
    /// exact account. Callers that use the result for policy convergence should additionally
    /// require the `x-iroha-account-permission-semantics: effective-v1` response header.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, or the HTTP call fails.
    pub fn get_account_permissions_response(
        &self,
        account_id: &AccountId,
    ) -> Result<Response<Vec<u8>>> {
        self.get_account_permissions_page_response(account_id, 500, 0)
    }

    /// Account-signed page of effective permissions for one exact account.
    ///
    /// Query pagination is included before canonical request signing and count mode is always
    /// `exact`, allowing callers to fail closed while traversing a response larger than one page.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, or the HTTP call fails.
    pub fn get_account_permissions_page_response(
        &self,
        account_id: &AccountId,
        limit: u64,
        offset: u64,
    ) -> Result<Response<Vec<u8>>> {
        let path = format!("v1/accounts/{account_id}/permissions");
        let mut url = join_torii_url(&self.torii_url, &path);
        let limit = limit.to_string();
        let offset = offset.to_string();
        url.query_pairs_mut()
            .append_pair("limit", &limit)
            .append_pair("offset", &offset)
            .append_pair("count_mode", "exact");
        self.send_account_signed_get_json(url)
    }

    /// Account-signed POST `/v1/fee-sponsor-programs/by-id` retaining the exact response.
    ///
    /// # Errors
    /// Returns an error if request signing, JSON serialization, construction, or the HTTP call
    /// fails.
    pub fn post_fee_sponsor_program_by_id(
        &self,
        program_id: &FeeSponsorProgramId,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(
            &self.torii_url,
            torii_uri::FEE_SPONSOR_PROGRAM_BY_ID.trim_start_matches('/'),
        );
        let body = norito::json::to_vec(&FeeSponsorProgramByIdRequest::new(program_id))?;
        self.send_account_signed_json(url, body)
    }

    /// Account-signed `POST /v1/fees/quote` retaining the exact response.
    ///
    /// The request carries the exact unsigned non-fee transaction fields plus
    /// payer, sponsor revision, and gas selection. Torii never accepts an
    /// out-of-band payer or route override; insert its returned fixed-point
    /// intent into this payload before signing.
    ///
    /// # Errors
    /// Returns an error if request signing, JSON serialization, construction,
    /// or the HTTP call fails.
    pub fn post_fee_quote_response(
        &self,
        payload: &TransactionPayload,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(
            &self.torii_url,
            torii_uri::FEES_QUOTE.trim_start_matches('/'),
        );
        let body = norito::json::to_vec(&FeeQuoteRequest {
            payload: payload.clone(),
        })?;
        self.send_account_signed_json(url, body)
    }

    /// Quote the exact fee intent that must be inserted before signing a payload.
    ///
    /// # Errors
    /// Returns an error if Torii rejects the payload or the typed response
    /// cannot be decoded.
    pub fn quote_fees(&self, payload: &TransactionPayload) -> Result<FeeQuoteResponse> {
        let response = self.post_fee_quote_response(payload)?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to quote transaction fees",
        )?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode typed fee quote response")
    }

    /// Convenience: POST `/v1/assets/aliases/resolve` with an asset alias literal.
    ///
    /// # Errors
    /// Returns an error if request construction, NORITO serialization, or the HTTP call fails.
    pub fn post_asset_alias_resolve(&self, alias: &str) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/assets/aliases/resolve");
        let body = norito::json::to_vec(&norito::json!({ "alias": alias }))?;
        self.default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .body(body)
            .build()?
            .send()
    }

    /// Compatibility helper: POST `/v1/aliases/resolve` with an account-alias literal.
    ///
    /// New code should prefer [`Self::resolve_account_alias_unsigned`] or
    /// [`Self::resolve_account_alias_authenticated`] for strict typed response
    /// substitution checks.
    ///
    /// # Errors
    /// Returns an error if request construction, JSON serialization, or the HTTP call fails.
    pub fn post_alias_resolve(&self, alias: &str) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/aliases/resolve");
        let body = norito::json::to_vec(&norito::json!({ "alias": alias }))?;
        self.default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .body(body)
            .build()?
            .send()
    }

    /// Convenience: POST `/v1/accounts/resolve` with an account literal.
    ///
    /// # Errors
    /// Returns an error if request construction, NORITO serialization, or the HTTP call fails.
    pub fn post_account_resolve(&self, literal: &str) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/accounts/resolve");
        let body = norito::json::to_vec(&norito::json!({ "literal": literal }))?;
        self.default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .body(body)
            .build()?
            .send()
    }

    /// Convenience: account-signed, selector-explicit POST `/v1/multisig/spec`.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, JSON serialization, the HTTP call,
    /// or closed-schema response decoding fails.
    pub fn post_multisig_spec(
        &self,
        request: &MultisigSpecRequest,
    ) -> Result<MultisigSpecResponse> {
        validate_multisig_read_selector(
            request.multisig_account_id.as_ref(),
            request.multisig_account_alias.as_deref(),
        )?;
        let url = join_torii_url(&self.torii_url, "v1/multisig/spec");
        let body = norito::json::to_vec(request)?;
        let resp = self.send_account_signed_json(url, body)?;
        require_http_status(&resp, StatusCode::OK, "Failed to read multisig spec")?;
        let decoded: MultisigSpecResponse = norito::json::from_slice(resp.body())
            .map_err(|err| eyre!("failed to decode closed multisig spec response: {err}"))?;
        if request
            .multisig_account_id
            .as_ref()
            .is_some_and(|expected| expected != &decoded.resolved_multisig_account_id)
        {
            return Err(eyre!(
                "multisig spec response resolved account does not match the requested account"
            ));
        }
        Ok(decoded)
    }

    /// Convenience: account-signed, selector-explicit POST `/v1/multisig/proposals/query`.
    ///
    /// # Errors
    /// Returns an error if request construction, JSON serialization, the HTTP call,
    /// or response decoding fails.
    pub fn post_multisig_proposals_query(
        &self,
        request: &MultisigProposalsQueryRequest,
    ) -> Result<MultisigProposalsQueryResponse> {
        validate_multisig_read_selector(
            request.multisig_account_id.as_ref(),
            request.multisig_account_alias.as_deref(),
        )?;
        let url = join_torii_url(&self.torii_url, "v1/multisig/proposals/query");
        let body = norito::json::to_vec(request)?;
        let resp = self.send_account_signed_json(url, body)?;
        require_http_status(&resp, StatusCode::OK, "Failed to query multisig proposals")?;
        let decoded: MultisigProposalsQueryResponse = norito::json::from_slice(resp.body())
            .map_err(|err| {
                eyre!("failed to decode closed multisig proposals query response: {err}")
            })?;
        if request
            .multisig_account_id
            .as_ref()
            .is_some_and(|expected| expected != &decoded.resolved_multisig_account_id)
        {
            return Err(eyre!(
                "multisig proposals query response resolved account does not match the requested account"
            ));
        }
        Ok(decoded)
    }

    /// Convenience: selector-explicit POST `/v1/multisig/proposals/resolve`.
    ///
    /// # Errors
    /// Returns an error if the authority or proposal selector is not exact, request
    /// construction or JSON serialization fails, the HTTP call fails, or the response
    /// cannot be decoded.
    pub fn post_multisig_proposals_resolve(
        &self,
        request: &MultisigProposalsResolveRequest,
    ) -> Result<MultisigProposalResolveResponse> {
        validate_multisig_read_selector(
            request.multisig_account_id.as_ref(),
            request.multisig_account_alias.as_deref(),
        )?;
        validate_multisig_proposal_read_selector(
            request.proposal_id.as_deref(),
            request.instructions_hash.as_deref(),
        )?;
        let url = join_torii_url(&self.torii_url, "v1/multisig/proposals/resolve");
        let body = norito::json::to_vec(request)?;
        let resp = self.send_account_signed_json(url, body)?;
        require_http_status(&resp, StatusCode::OK, "Failed to resolve multisig proposal")?;
        let decoded: MultisigProposalResolveResponse = norito::json::from_slice(resp.body())
            .map_err(|err| {
                eyre!("failed to decode closed multisig proposal resolve response: {err}")
            })?;
        if request
            .multisig_account_id
            .as_ref()
            .is_some_and(|expected| expected != &decoded.resolved_multisig_account_id)
        {
            return Err(eyre!(
                "multisig proposal resolve response resolved account does not match the requested account"
            ));
        }
        let proposal_id_matches_request = request
            .proposal_id
            .as_ref()
            .is_none_or(|expected| expected == &decoded.proposal_id);
        let instructions_hash_matches_request = request
            .instructions_hash
            .as_ref()
            .is_none_or(|expected| expected == &decoded.instructions_hash);
        if !proposal_id_matches_request
            || !instructions_hash_matches_request
            || decoded.proposal_id != decoded.instructions_hash
        {
            return Err(eyre!(
                "multisig proposal resolve response does not match the exact requested proposal"
            ));
        }
        Ok(decoded)
    }

    /// Convenience: POST `/v1/multisig/propose` with a typed instruction batch.
    ///
    /// `InstructionBox` values are encoded in JSON as base64 native Norito frames,
    /// which lets callers avoid manually shaping JSON instruction objects.
    ///
    /// # Errors
    /// Returns an error if request construction, JSON serialization, the HTTP call,
    /// or response decoding fails.
    pub fn post_multisig_propose(
        &self,
        request: &MultisigProposeRequest,
    ) -> Result<MultisigResponse> {
        let body =
            norito::json::to_vec(request).wrap_err("failed to encode multisig propose request")?;
        let url = join_torii_url(&self.torii_url, "v1/multisig/propose");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to propose multisig instruction batch",
        )?;
        let decoded = norito::json::from_slice(response.body())
            .map_err(|err| eyre!("failed to decode multisig propose response: {err}"))?;
        validate_multisig_response(&decoded)
            .wrap_err("failed to validate multisig propose response")?;
        Ok(decoded)
    }

    /// Convenience: GET `/v1/sorafs/pin` to list manifests in the pin registry.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_pin_registry(
        &self,
        filter: &SorafsPinListFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/pin");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/pin/{digest}` to inspect a specific manifest record.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_pin_manifest(&self, digest_hex: &str) -> Result<Response<Vec<u8>>> {
        let path = format!("v1/sorafs/pin/{digest_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))?;
        self.enforce_alias_policy(&response)?;
        Ok(response)
    }

    /// Convenience: POST `/v1/sorafs/pin/register` to submit a manifest to the pin registry.
    ///
    /// The client builds, fee-quotes, and signs exactly one native `RegisterPinManifest`
    /// instruction locally. Torii receives only the versioned signed transaction; the client's
    /// private key never enters the request body.
    ///
    /// # Errors
    /// Returns an error if the manifest payload is not exact canonical Norito, the local
    /// transaction cannot be quoted or signed, request construction fails, or Torii rejects it.
    pub fn post_sorafs_pin_register(
        &self,
        params: SorafsPinRegisterArgs<'_>,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/pin/register");
        let instruction = Self::build_sorafs_pin_register_instruction(params)?;
        let payload = self.try_build_transaction_payload_from_items(
            [InstructionBox::from(instruction)],
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        )?;
        let transaction = self.quote_and_sign_transaction_payload(payload)?;
        let resp = self
            .default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", APPLICATION_JSON)
            .body(transaction.encode_versioned())
            .build()?;
        let resp = self.send_prepared_request(resp)?;
        if resp.status() != StatusCode::ACCEPTED {
            return Err(eyre!(
                "Failed to register pin manifest: {} {}",
                resp.status(),
                std::str::from_utf8(resp.body()).unwrap_or("")
            ));
        }
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// Build a signed DA ingest request using the client's key pair.
    ///
    /// This mirrors `iroha da submit --no-submit`, returning the Norito payload so callers can
    /// persist it to disk or inspect the JSON before publishing.
    ///
    /// # Errors
    ///
    /// Returns an error if signing the DA ingest payload fails.
    pub fn build_da_ingest_request(
        &self,
        payload: impl Into<Vec<u8>>,
        params: &DaIngestParams,
        metadata: ExtraMetadata,
        manifest_bytes: Option<Vec<u8>>,
    ) -> Result<DaIngestRequest> {
        build_da_request(
            payload.into(),
            params,
            metadata,
            &self.key_pair,
            manifest_bytes,
        )
    }

    /// Submit a DA blob to `/v1/da/ingest` and return the Torii receipt.
    ///
    /// This is equivalent to running `iroha da submit` with the provided parameters.
    ///
    /// # Errors
    ///
    /// Returns an error if building the request fails or the HTTP submission is rejected.
    pub fn submit_da_blob(
        &self,
        payload: impl Into<Vec<u8>>,
        params: &DaIngestParams,
        metadata: ExtraMetadata,
        manifest_bytes: Option<Vec<u8>>,
    ) -> Result<DaIngestSubmitResult> {
        let request = self.build_da_ingest_request(payload, params, metadata, manifest_bytes)?;
        self.submit_prepared_da_request(&request)
    }

    /// Build and persist a DA ingest request without submitting it to Torii.
    ///
    /// This mirrors `iroha da submit --no-submit`, writing `da_request.{norito,json}` into
    /// `output_dir` so callers can inspect or publish the request later.
    ///
    /// # Errors
    ///
    /// Returns an error if request signing fails or the request artefacts cannot
    /// be encoded or written to disk.
    pub fn write_da_ingest_request(
        &self,
        payload: impl Into<Vec<u8>>,
        params: &DaIngestParams,
        metadata: ExtraMetadata,
        manifest_bytes: Option<Vec<u8>>,
        output_dir: impl AsRef<Path>,
    ) -> Result<DaIngestPersistedPaths> {
        let request = self.build_da_ingest_request(payload, params, metadata, manifest_bytes)?;
        Self::persist_da_ingest_artifacts(&request, None, None, output_dir)
    }

    /// Submit a DA ingest request and persist the CLI-compatible artefacts.
    ///
    /// Writes `da_request.{norito,json}` and, when present, `da_receipt.{norito,json}` plus
    /// `da_response_headers.json` into `output_dir`, mirroring `iroha da submit`.
    ///
    /// # Errors
    ///
    /// Returns an error if request signing fails, the HTTP submission fails, or
    /// any artefact cannot be written to disk.
    pub fn submit_da_blob_to_dir(
        &self,
        payload: impl Into<Vec<u8>>,
        params: &DaIngestParams,
        metadata: ExtraMetadata,
        manifest_bytes: Option<Vec<u8>>,
        output_dir: impl AsRef<Path>,
    ) -> Result<(DaIngestSubmitResult, DaIngestPersistedPaths)> {
        let request = self.build_da_ingest_request(payload, params, metadata, manifest_bytes)?;
        // Persist the request up front so the caller retains the Norito bytes even if submit fails.
        Self::persist_da_ingest_artifacts(&request, None, None, &output_dir)?;
        let result = self.submit_prepared_da_request(&request)?;
        let persisted = Self::persist_da_ingest_artifacts(
            &request,
            result.receipt.as_ref(),
            result.pdp_commitment.as_ref(),
            output_dir,
        )?;
        Ok((result, persisted))
    }

    fn submit_prepared_da_request(
        &self,
        request: &DaIngestRequest,
    ) -> Result<DaIngestSubmitResult> {
        let body =
            norito::json::to_vec(request).wrap_err("failed to encode DA ingest request JSON")?;
        let url = join_torii_url(&self.torii_url, "v1/da/ingest");
        let response = self
            .default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .header("Accept", APPLICATION_JSON)
            .body(body)
            .build()?;
        let response = self.send_prepared_request(response)?;
        let status_code = response.status();
        if status_code != StatusCode::ACCEPTED && status_code != StatusCode::OK {
            return Err(
                ResponseReport::with_msg("failed to submit DA ingest request", &response)
                    .unwrap_or_else(core::convert::identity)
                    .into(),
            );
        }
        let (payload, receipt_json, pdp_commitment) = Self::decode_da_ingest_response(
            response.body(),
            response.headers().get(PDP_COMMITMENT_HEADER),
        )?;
        Ok(DaIngestSubmitResult {
            status: payload.status,
            duplicate: payload.duplicate,
            receipt: payload.receipt,
            receipt_json,
            pdp_commitment,
            client_blob_id: request.client_blob_id,
            payload_len: request.payload.len(),
        })
    }

    /// Decode a JSON DA ingest response payload plus optional PDP commitment header.
    fn decode_da_ingest_response(
        response_bytes: &[u8],
        header: Option<&http::header::HeaderValue>,
    ) -> Result<(
        DaIngestResponsePayload,
        Option<String>,
        Option<PdpCommitmentV1>,
    )> {
        let payload: DaIngestResponsePayload = norito::json::from_slice(response_bytes)
            .wrap_err("failed to decode DA ingest response")?;
        let receipt_json = match payload.receipt.as_ref() {
            Some(receipt) => Some(
                norito::json::to_json_pretty(receipt)
                    .wrap_err("failed to render DA ingest receipt JSON")?,
            ),
            None => None,
        };
        let pdp_commitment = match header {
            Some(value) => {
                let raw = value
                    .to_str()
                    .wrap_err("sora-pdp-commitment header must contain ASCII")?;
                Some(decode_pdp_commitment_header(raw)?)
            }
            None => None,
        };
        Ok((payload, receipt_json, pdp_commitment))
    }

    fn persist_da_ingest_artifacts(
        request: &DaIngestRequest,
        receipt: Option<&DaIngestReceipt>,
        pdp_commitment: Option<&PdpCommitmentV1>,
        output_dir: impl AsRef<Path>,
    ) -> Result<DaIngestPersistedPaths> {
        let output_dir = output_dir.as_ref();
        if output_dir.as_os_str().is_empty() {
            return Err(eyre!("DA ingest artifact directory must not be empty"));
        }
        std::fs::create_dir_all(output_dir).wrap_err_with(|| {
            format!(
                "failed to create DA ingest artifact directory `{}`",
                output_dir.display()
            )
        })?;

        let request_raw = output_dir.join("da_request.norito");
        let request_json = output_dir.join("da_request.json");
        let request_bytes =
            to_bytes(request).wrap_err("failed to encode DA ingest request as Norito")?;
        let request_json_body = norito::json::to_json_pretty(request)
            .map_err(|err| eyre!("failed to render DA ingest request JSON: {err}"))?;
        std::fs::write(&request_raw, &request_bytes)
            .wrap_err_with(|| format!("failed to write `{}`", request_raw.display()))?;
        std::fs::write(&request_json, format!("{request_json_body}\n"))
            .wrap_err_with(|| format!("failed to write `{}`", request_json.display()))?;

        let (receipt_raw, receipt_json, response_headers_json) = receipt
            .map(|receipt| -> Result<(_, _, _)> {
                let raw_path = output_dir.join("da_receipt.norito");
                let json_path = output_dir.join("da_receipt.json");
                let receipt_bytes =
                    to_bytes(receipt).wrap_err("failed to encode DA receipt as Norito")?;
                let receipt_json_body = norito::json::to_json_pretty(receipt)
                    .map_err(|err| eyre!("failed to render DA receipt JSON: {err}"))?;
                std::fs::write(&raw_path, &receipt_bytes)
                    .wrap_err_with(|| format!("failed to write `{}`", raw_path.display()))?;
                std::fs::write(&json_path, format!("{receipt_json_body}\n"))
                    .wrap_err_with(|| format!("failed to write `{}`", json_path.display()))?;

                let headers_path = pdp_commitment
                    .map(|commitment| -> Result<_> {
                        let mut headers = JsonMap::new();
                        let encoded = to_bytes(commitment)
                            .wrap_err("failed to encode PDP commitment for header JSON")?;
                        headers.insert(
                            PDP_COMMITMENT_HEADER.into(),
                            JsonValue::from(
                                base64::engine::general_purpose::STANDARD.encode(encoded),
                            ),
                        );
                        let rendered = norito::json::to_json_pretty(&JsonValue::Object(headers))
                            .map_err(|err| {
                                eyre!("failed to render DA response header JSON: {err}")
                            })?;
                        let path = output_dir.join("da_response_headers.json");
                        std::fs::write(&path, format!("{rendered}\n"))
                            .wrap_err_with(|| format!("failed to write `{}`", path.display()))?;
                        Ok(path)
                    })
                    .transpose()?;

                Ok((Some(raw_path), Some(json_path), headers_path))
            })
            .transpose()?
            .unwrap_or((None, None, None));

        Ok(DaIngestPersistedPaths {
            request_raw,
            request_json,
            receipt_raw,
            receipt_json,
            response_headers_json,
        })
    }

    fn build_da_proof_summary_from_session(
        bundle: &DaManifestBundle,
        session: &SorafsFetchOutcome,
        proof: &DaProofConfig,
    ) -> Result<(JsonValue, DaProofConfig)> {
        let payload = session.outcome.assemble_payload();
        let manifest = bundle.decode_manifest()?;
        let applied = proof.clone();
        let summary = generate_da_proof_summary(&manifest, &payload, &applied)?;
        Ok((summary, applied))
    }

    /// Fetch the canonical DA manifest + chunk-plan bundle for a storage ticket.
    ///
    /// This is equivalent to running `iroha da get-blob --storage-ticket=...` and returns the
    /// Norito manifest bytes, rendered JSON, and chunk plan emitted by Torii.
    ///
    /// # Errors
    ///
    /// Returns an error if the storage ticket is malformed, the HTTP request fails, or the response
    /// payload cannot be decoded.
    pub fn get_da_manifest_bundle(&self, storage_ticket_hex: &str) -> Result<DaManifestBundle> {
        let normalized = normalize_storage_ticket_hex(storage_ticket_hex)?;
        let path = format!("v1/da/manifests/{normalized}");
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to fetch DA manifest bundle",
        )?;
        let value: JsonValue = norito::json::from_slice(response.body())
            .wrap_err("failed to parse DA manifest response")?;
        DaManifestBundle::from_json(&value)
    }

    /// Fetch the active DA commitment proof-policy bundle from `/v1/da/proof-policies`.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP request fails or the response cannot be decoded.
    pub fn get_da_proof_policies(&self) -> Result<DaProofPolicyBundle> {
        let url = join_torii_url(&self.torii_url, "v1/da/proof-policies");
        let response = self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to fetch DA proof policies",
        )?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA proof policies response")
    }

    /// Fetch a stable DA proof-policy snapshot from `/v1/da/proof-policies/snapshot`.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP request fails or the response cannot be decoded.
    pub fn get_da_proof_policy_snapshot(&self) -> Result<DaProofPolicyBundle> {
        let url = join_torii_url(&self.torii_url, "v1/da/proof-policies/snapshot");
        let response = self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to fetch DA proof policy snapshot",
        )?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA proof policy snapshot response")
    }

    /// Query commitment records from `/v1/da/commitments`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn list_da_commitments(
        &self,
        request: &DaCommitmentListRequest,
    ) -> Result<DaCommitmentListResponse> {
        let body =
            norito::json::to_vec(request).wrap_err("failed to encode DA commitments request")?;
        let url = join_torii_url(&self.torii_url, "v1/da/commitments");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(&response, StatusCode::OK, "failed to list DA commitments")?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA commitments response")
    }

    /// Build a commitment proof from `/v1/da/commitments/prove`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn prove_da_commitment(
        &self,
        request: &DaCommitmentProofRequest,
    ) -> Result<Option<DaCommitmentProofResponse>> {
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode DA commitment proof request")?;
        let url = join_torii_url(&self.torii_url, "v1/da/commitments/prove");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(&response, StatusCode::OK, "failed to prove DA commitment")?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA commitment proof response")
    }

    /// Verify a commitment proof against `/v1/da/commitments/verify`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn verify_da_commitment(
        &self,
        proof: &DaCommitmentProof,
    ) -> Result<DaCommitmentVerifyResponse> {
        let body = norito::json::to_vec(proof).wrap_err("failed to encode DA commitment proof")?;
        let url = join_torii_url(&self.torii_url, "v1/da/commitments/verify");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to verify DA commitment proof",
        )?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA commitment verify response")
    }

    /// Query pin intent records from `/v1/da/pin-intents`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn list_da_pin_intents(
        &self,
        request: &DaPinIntentListRequest,
    ) -> Result<DaPinIntentListResponse> {
        let body =
            norito::json::to_vec(request).wrap_err("failed to encode DA pin intent request")?;
        let url = join_torii_url(&self.torii_url, "v1/da/pin-intents");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(&response, StatusCode::OK, "failed to list DA pin intents")?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA pin intent list response")
    }

    /// Build a pin intent proof from `/v1/da/pin-intents/prove`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn prove_da_pin_intent(
        &self,
        request: &DaPinIntentQueryRequest,
    ) -> Result<Option<DaPinIntentProof>> {
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode DA pin intent proof request")?;
        let url = join_torii_url(&self.torii_url, "v1/da/pin-intents/prove");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(&response, StatusCode::OK, "failed to prove DA pin intent")?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA pin intent proof response")
    }

    /// Verify a pin intent proof against `/v1/da/pin-intents/verify`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request is rejected or the response cannot be decoded.
    pub fn verify_da_pin_intent(
        &self,
        proof: &DaPinIntentProof,
    ) -> Result<DaPinIntentVerifyResponse> {
        let body = norito::json::to_vec(proof).wrap_err("failed to encode DA pin intent proof")?;
        let url = join_torii_url(&self.torii_url, "v1/da/pin-intents/verify");
        let response = self.send_json_post_url_direct(url, body)?;
        require_report_status(
            &response,
            StatusCode::OK,
            "failed to verify DA pin intent proof",
        )?;
        norito::json::from_slice(response.body())
            .wrap_err("failed to decode DA pin intent verify response")
    }

    /// Fetch a DA manifest bundle and persist the artefacts to `output_dir`.
    ///
    /// This mirrors the behaviour of `iroha da get-blob`, emitting the Norito
    /// manifest bytes plus JSON copies so downstream tooling can reuse the
    /// stored artefacts without invoking the CLI binary.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest bundle cannot be fetched or the artefacts fail to persist.
    pub fn fetch_da_manifest_to_dir(
        &self,
        storage_ticket_hex: &str,
        output_dir: impl AsRef<Path>,
    ) -> Result<DaManifestPersistedPaths> {
        let bundle = self.get_da_manifest_bundle(storage_ticket_hex)?;
        let label = bundle.storage_ticket_hex.clone();
        bundle.persist_to_dir(output_dir, &label)
    }

    /// Build a CAR plan for the provided DA manifest bundle.
    ///
    /// The returned plan can be fed directly into [`Self::sorafs_fetch_via_gateway`] to reproduce
    /// the `iroha da get` behaviour programmatically.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest fails to decode or chunk metadata is invalid.
    pub fn build_da_car_plan(bundle: &DaManifestBundle) -> Result<CarBuildPlan> {
        let manifest = bundle.decode_manifest()?;
        build_car_plan_from_manifest(&manifest)
    }

    /// Generate a `PoR` summary for the provided payload using the supplied manifest bundle.
    ///
    /// This mirrors the `iroha da prove --json-out` output so SDK consumers can attach the same
    /// artefacts without shelling out to the CLI.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest cannot be decoded, the payload does not match the manifest,
    /// or `PoR` proofs cannot be constructed.
    pub fn prove_da_payload(
        bundle: &DaManifestBundle,
        payload: &[u8],
        proof: &DaProofConfig,
    ) -> Result<JsonValue> {
        let manifest = bundle.decode_manifest()?;
        generate_da_proof_summary(&manifest, payload, proof)
    }

    /// Build a CLI-compatible DA proof artefact with manifest/payload annotations.
    ///
    /// This mirrors the JSON that `iroha da prove --json-out` emits, letting SDKs attach
    /// the same provenance metadata without invoking the CLI.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest fails to decode or proof derivation is unsuccessful.
    pub fn build_da_proof_artifact(
        bundle: &DaManifestBundle,
        payload: &[u8],
        proof: &DaProofConfig,
        metadata: &DaProofArtifactMetadata,
    ) -> Result<JsonValue> {
        let manifest = bundle.decode_manifest()?;
        generate_da_proof_artifact(&manifest, payload, proof, metadata)
    }

    /// Persist a DA proof artefact to disk (defaults to pretty JSON + newline).
    ///
    /// Returns the rendered artefact so callers can attach it to additional outputs without
    /// re-reading the file.
    ///
    /// # Errors
    ///
    /// Returns an error if the artefact cannot be rendered or written to disk.
    pub fn write_da_proof_artifact(
        bundle: &DaManifestBundle,
        payload: &[u8],
        proof: &DaProofConfig,
        metadata: &DaProofArtifactMetadata,
        output_path: impl AsRef<Path>,
        pretty: bool,
    ) -> Result<JsonValue> {
        let artifact = Self::build_da_proof_artifact(bundle, payload, proof, metadata)?;
        let output_path = output_path.as_ref();
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).wrap_err_with(|| {
                format!(
                    "failed to create DA proof artefact directory `{}`",
                    parent.display()
                )
            })?;
        }
        let rendered = if pretty {
            norito::json::to_json_pretty(&artifact)
        } else {
            norito::json::to_json(&artifact)
        }
        .map_err(|err| eyre!("failed to render DA proof artefact JSON: {err}"))?;
        std::fs::write(output_path, format!("{rendered}\n")).wrap_err_with(|| {
            format!(
                "failed to write DA proof artefact to `{}`",
                output_path.display()
            )
        })?;
        Ok(artifact)
    }

    /// Reproduce the `iroha da prove-availability` flow with the Rust client.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest cannot be fetched, the bundle reconciliation fails,
    /// or proof generation encounters an error.
    pub async fn prove_da_availability(
        &self,
        storage_ticket_hex: &str,
        gateway_config: SorafsGatewayFetchConfig,
        providers: impl IntoIterator<Item = SorafsGatewayProviderInput>,
        fetch_options: SorafsGatewayFetchOptions,
        proof_config: DaProofConfig,
    ) -> Result<DaAvailabilityProof> {
        let manifest = self.get_da_manifest_bundle(storage_ticket_hex)?;
        let plan = Self::build_da_car_plan(&manifest)?;
        let session = self
            .sorafs_fetch_via_gateway(&plan, gateway_config, providers, fetch_options)
            .await?;
        let (proof_summary, applied_config) =
            Self::build_da_proof_summary_from_session(&manifest, &session, &proof_config)?;
        Ok(DaAvailabilityProof {
            manifest,
            fetch_session: session,
            proof_summary,
            proof_config: applied_config,
        })
    }

    /// Reproduce `iroha da prove-availability`, persisting artefacts to `output_dir`.
    ///
    /// Writes:
    /// - Manifest bundle (`manifest_<ticket>.norito/json`, `chunk_plan_<ticket>.json`)
    /// - Assembled payload (`payload_<ticket>.car`)
    /// - Proof summary JSON (`proof_summary_<ticket>.json`, matching CLI format)
    ///
    /// # Errors
    ///
    /// Returns an error if any network call fails, output can’t be written, or proof generation
    /// encounters an error.
    pub async fn prove_da_availability_to_dir(
        &self,
        storage_ticket_hex: &str,
        gateway_config: SorafsGatewayFetchConfig,
        providers: impl IntoIterator<Item = SorafsGatewayProviderInput>,
        fetch_options: SorafsGatewayFetchOptions,
        proof_config: DaProofConfig,
        output_dir: impl AsRef<Path>,
    ) -> Result<(DaAvailabilityProof, DaAvailabilityProofPersistedPaths)> {
        let output_dir = output_dir.as_ref();
        if output_dir.as_os_str().is_empty() {
            return Err(eyre!("output directory must not be empty"));
        }
        std::fs::create_dir_all(output_dir).wrap_err_with(|| {
            format!(
                "failed to create DA proof output directory `{}`",
                output_dir.display()
            )
        })?;

        let mut fetch_options = fetch_options;
        let scoreboard_path = {
            let configured = fetch_options
                .scoreboard
                .as_ref()
                .and_then(|options| options.persist_path.clone());
            let derived = configured.unwrap_or_else(|| output_dir.join("scoreboard.json"));
            if fetch_options.scoreboard.is_none() {
                fetch_options.scoreboard = Some(SorafsGatewayScoreboardOptions {
                    persist_path: Some(derived.clone()),
                    ..SorafsGatewayScoreboardOptions::default()
                });
            } else if let Some(options) = fetch_options.scoreboard.as_mut()
                && options.persist_path.is_none()
            {
                options.persist_path = Some(derived.clone());
            }
            Some(derived)
        };

        let proof = self
            .prove_da_availability(
                storage_ticket_hex,
                gateway_config,
                providers,
                fetch_options,
                proof_config,
            )
            .await?;

        let manifest_paths = proof
            .manifest
            .persist_to_dir(output_dir, &proof.manifest.storage_ticket_hex)?;
        let manifest_label = manifest_paths
            .manifest_raw
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.strip_prefix("manifest_"))
            .ok_or_else(|| {
                eyre!(
                    "persisted manifest path `{}` missing expected prefix",
                    manifest_paths.manifest_raw.display()
                )
            })?;

        let payload_path = output_dir.join(format!("payload_{manifest_label}.car"));
        let payload_bytes = proof.fetch_session.outcome.assemble_payload();
        std::fs::write(&payload_path, &payload_bytes).wrap_err_with(|| {
            format!(
                "failed to write fetched payload to `{}`",
                payload_path.display()
            )
        })?;

        let proof_summary_path = output_dir.join(format!("proof_summary_{manifest_label}.json"));
        let metadata = DaProofArtifactMetadata::new(
            manifest_paths.manifest_raw.display().to_string(),
            payload_path.display().to_string(),
        );
        let proof_summary = Self::build_da_proof_artifact(
            &proof.manifest,
            &payload_bytes,
            &proof.proof_config,
            &metadata,
        )?;
        let rendered_summary = norito::json::to_json_pretty(&proof_summary)
            .wrap_err("failed to render proof summary JSON")?;
        std::fs::write(&proof_summary_path, format!("{rendered_summary}\n")).wrap_err_with(
            || {
                format!(
                    "failed to write proof summary to `{}`",
                    proof_summary_path.display()
                )
            },
        )?;

        let paths = DaAvailabilityProofPersistedPaths {
            manifest: manifest_paths,
            payload_path,
            proof_summary_path,
            scoreboard_path,
        };
        Ok((proof, paths))
    }

    fn validate_sorafs_pin_alias_segment(value: &str, field: &str) -> Result<()> {
        let bytes = value.as_bytes();
        if bytes.is_empty()
            || bytes.len() > SORAFS_PIN_REGISTER_MAX_ALIAS_SEGMENT_BYTES
            || !bytes.iter().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(*byte, b'.' | b'-' | b'_')
            })
        {
            return Err(eyre!(
                "{field} must contain 1..={SORAFS_PIN_REGISTER_MAX_ALIAS_SEGMENT_BYTES} \
                 lowercase ASCII letters, digits, '.', '-', or '_'"
            ));
        }
        Ok(())
    }

    fn sorafs_pin_alias_binding(
        alias: SorafsPinAlias<'_>,
    ) -> Result<iroha_data_model::sorafs::pin_registry::ManifestAliasBinding> {
        Self::validate_sorafs_pin_alias_segment(alias.namespace, "alias.namespace")?;
        Self::validate_sorafs_pin_alias_segment(alias.name, "alias.name")?;
        if alias.proof.is_empty() || alias.proof.len() > SORAFS_PIN_REGISTER_MAX_ALIAS_PROOF_BYTES {
            return Err(eyre!(
                "alias.proof must contain 1..={SORAFS_PIN_REGISTER_MAX_ALIAS_PROOF_BYTES} bytes"
            ));
        }
        Ok(
            iroha_data_model::sorafs::pin_registry::ManifestAliasBinding {
                namespace: alias.namespace.to_owned(),
                name: alias.name.to_owned(),
                proof: alias.proof.to_vec(),
            },
        )
    }

    fn validate_sorafs_pin_register_manifest_payload(manifest_payload: &[u8]) -> Result<()> {
        if manifest_payload.is_empty()
            || manifest_payload.len() > sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES
        {
            return Err(eyre!(
                "manifest_payload must contain 1..={} bytes",
                sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES
            ));
        }
        sorafs_manifest::decode_manifest_v1_canonical(manifest_payload)
            .wrap_err("failed to decode canonical manifest_payload for pin registration")?;
        Ok(())
    }

    fn build_sorafs_pin_register_instruction(
        params: SorafsPinRegisterArgs<'_>,
    ) -> Result<iroha_data_model::isi::sorafs::RegisterPinManifest> {
        let SorafsPinRegisterArgs {
            manifest_payload,
            submitted_epoch,
            alias,
            successor_of,
        } = params;
        Self::validate_sorafs_pin_register_manifest_payload(manifest_payload)?;
        let alias = alias.map(Self::sorafs_pin_alias_binding).transpose()?;
        let successor_of = successor_of
            .map(|successor| {
                if successor == [0; 32] {
                    return Err(eyre!("successor_of must not be the all-zero digest"));
                }
                Ok(iroha_data_model::sorafs::pin_registry::ManifestDigest::new(
                    successor,
                ))
            })
            .transpose()?;

        Ok(iroha_data_model::isi::sorafs::RegisterPinManifest::new(
            manifest_payload.to_vec(),
            submitted_epoch,
            alias,
            successor_of,
        ))
    }

    /// Convenience: GET `/v1/sorafs/aliases` to list manifest alias bindings.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_aliases(
        &self,
        filter: &SorafsAliasListFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/aliases");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/replication` to list replication orders.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_replication_orders(
        &self,
        filter: &SorafsReplicationListFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/replication");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch chain-authoritative `SoraFS` repair counters at an optional finalized anchor.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_repair_status(
        &self,
        finalized: &SorafsRepairFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/audit/repair/status");
        self.send_json_builder_direct(finalized.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch a bounded finalized page of chain-authoritative `SoraFS` repair tasks.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_repair_tasks(
        &self,
        filter: &SorafsRepairTasksFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/audit/repair/tasks");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch one chain-authoritative `SoraFS` repair task by canonical ticket ID.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_repair_task(
        &self,
        ticket_id: &str,
        finalized: &SorafsRepairFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let ticket_id = RepairTicketId(ticket_id.to_owned());
        ticket_id
            .validate()
            .map_err(|error| eyre!("invalid SoraFS repair ticket identifier: {error}"))?;
        let path = format!("v1/sorafs/audit/repair/tasks/{}", ticket_id.0);
        let url = join_torii_url(&self.torii_url, &path);
        self.send_json_builder_direct(finalized.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch a bounded finalized page of committed `SoraFS` repair events.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_repair_events(
        &self,
        filter: &SorafsRepairEventsFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/audit/repair/events");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Submit a caller-signed transaction to one exact `SoraFS` repair command route.
    ///
    /// Torii requires exactly one route-matching native repair instruction and uses the same
    /// strict durable admission contract as the canonical transaction endpoint.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_transaction(
        &self,
        route: SorafsRepairCommandRoute,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        let payload = self.prepare_transaction_payload(transaction);
        let hash = payload.hash();
        let response = DefaultRequestBuilder::new(
            HttpMethod::POST,
            join_torii_url(&self.torii_url, route.path()),
        )
        .headers(self.transaction_headers_without_content_type())
        .header("Content-Type", APPLICATION_NORITO)
        .header("Accept", self.wire_format_preference.accept_header())
        .body(payload.as_bytes().to_vec())
        .build()?
        .send()
        .wrap_err_with(|| format!("Failed to submit SoraFS repair transaction {hash:?}"))?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit one `SubmitSorafsRepairTask` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_report(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Report, transaction)
    }

    /// Submit one `ApplySorafsRepairTaskAction::Escalate` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_slash(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Slash, transaction)
    }

    /// Submit one `ApplySorafsRepairTaskAction::Claim` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_claim(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Claim, transaction)
    }

    /// Submit one `ApplySorafsRepairTaskAction::Renew` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_heartbeat(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Heartbeat, transaction)
    }

    /// Submit one `ApplySorafsRepairTaskAction::Complete` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_complete(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Complete, transaction)
    }

    /// Submit one `ApplySorafsRepairTaskAction::Fail` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_fail(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Fail, transaction)
    }

    /// Submit one `SubmitSorafsRepairAppeal` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_repair_appeal(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_repair_transaction(SorafsRepairCommandRoute::Appeal, transaction)
    }

    /// Fetch the supervised `SoraFS` billing projector status.
    ///
    /// # Errors
    /// Returns an error if canonical request signing, request construction, the HTTP call fails,
    /// or the response exceeds the 1 MiB JSON bound.
    pub fn get_sorafs_billing_status(&self) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/billing/status");
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Fetch one exact-checkpoint owner-isolated page of published billing statements.
    ///
    /// # Errors
    /// Returns an error if the checkpoint, cursor, or limit is noncanonical, canonical request
    /// signing or request construction fails, the HTTP call fails, or the response exceeds the
    /// 1 MiB JSON bound.
    pub fn get_sorafs_billing_statements(
        &self,
        filter: SorafsBillingStatementListFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/billing/statements");
        filter.apply_to_url(&mut url)?;
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Fetch one exact owned published billing statement as canonical Norito bytes.
    ///
    /// # Errors
    /// Returns an error if the statement identifier or checkpoint fingerprint is noncanonical,
    /// canonical request signing or request construction fails, the HTTP call fails, or the
    /// response exceeds the 22 MiB canonical statement bound.
    pub fn get_sorafs_billing_statement(
        &self,
        statement_id_hex: &str,
        expected_checkpoint_fingerprint_hex: &str,
    ) -> Result<Response<Vec<u8>>> {
        let statement_id =
            require_nonzero_lower_hex32(statement_id_hex, "billing statement identifier")?;
        let checkpoint = require_nonzero_lower_hex32(
            expected_checkpoint_fingerprint_hex,
            "expected checkpoint fingerprint",
        )?;
        let mut url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/sorafs/billing/statements",
            &[statement_id],
        );
        url.query_pairs_mut()
            .append_pair("expected_checkpoint_fingerprint", checkpoint);
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_NORITO)
                .max_response_bytes(SORAFS_BILLING_STATEMENT_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Submit one canonical owner acknowledgement for a published billing statement.
    ///
    /// # Errors
    /// Returns an error if identifiers or proof fields are noncanonical, Norito serialization or
    /// canonical request signing fails, request construction or the HTTP call fails, or the
    /// response exceeds the 1 MiB JSON bound.
    pub fn post_sorafs_billing_statement_acknowledgement(
        &self,
        statement_id_hex: &str,
        expected_checkpoint_fingerprint_hex: &str,
        proof: &SorafsBillingAcknowledgementProof,
    ) -> Result<Response<Vec<u8>>> {
        let statement_id =
            require_nonzero_lower_hex32(statement_id_hex, "billing statement identifier")?;
        let checkpoint = require_nonzero_lower_hex32(
            expected_checkpoint_fingerprint_hex,
            "expected checkpoint fingerprint",
        )?;
        proof.validate()?;
        let body = norito::to_bytes(proof)
            .wrap_err("failed to encode canonical billing acknowledgement proof")?;
        let mut url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/sorafs/billing/statements",
            &[statement_id, "acknowledgements"],
        );
        url.query_pairs_mut()
            .append_pair("expected_checkpoint_fingerprint", checkpoint);
        self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .header("Content-Type", APPLICATION_NORITO)
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Fetch payload-free `SoraFS` billing delivery reconciliation status.
    ///
    /// # Errors
    /// Returns an error if canonical request signing, request construction, the HTTP call fails,
    /// or the response exceeds the 1 MiB JSON bound.
    pub fn get_sorafs_billing_reconciliation(&self) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/billing/reconciliation");
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Fetch one exact-checkpoint page of finalized `SoraFS` hedging exposure.
    ///
    /// Automatic hedge execution is not exposed by this read-only client method.
    ///
    /// # Errors
    /// Returns an error if the checkpoint, cursor, or limit is noncanonical, canonical request
    /// signing or request construction fails, the HTTP call fails, or the response exceeds the
    /// 1 MiB JSON bound.
    pub fn get_sorafs_hedging_exposure(
        &self,
        filter: SorafsHedgingProjectionFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        self.get_sorafs_hedging_projection("v1/sorafs/hedging/exposure", filter)
    }

    /// Fetch one exact-checkpoint page of governed `SoraFS` hedge intents.
    ///
    /// This method returns intent projections only and cannot submit hedge execution.
    ///
    /// # Errors
    /// Returns an error if the checkpoint, cursor, or limit is noncanonical, canonical request
    /// signing or request construction fails, the HTTP call fails, or the response exceeds the
    /// 1 MiB JSON bound.
    pub fn get_sorafs_hedging_intents(
        &self,
        filter: SorafsHedgingProjectionFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        self.get_sorafs_hedging_projection("v1/sorafs/hedging/intents", filter)
    }

    fn get_sorafs_hedging_projection(
        &self,
        route: &str,
        filter: SorafsHedgingProjectionFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, route);
        filter.apply_to_url(&mut url)?;
        self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1),
        )
    }

    /// Convenience: GET `/v1/sorafs/moderation/quarantine` to list local moderation quarantine records.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_moderation_quarantine(
        &self,
        filter: SorafsModerationQuarantineFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/quarantine");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/moderation/model-registry` to list local model registry records.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_moderation_model_registry(
        &self,
        filter: SorafsModerationModelRegistryFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/model-registry");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/model-registry/repro-manifests`.
    ///
    /// `manifest_bytes` must be the canonical Norito reproducibility manifest bytes.
    ///
    /// # Errors
    /// Returns an error if the payload is empty, request construction,
    /// serialization, signing, or the HTTP call fails.
    pub fn post_sorafs_moderation_model_registry_repro_manifest(
        &self,
        manifest_bytes: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(
            &self.torii_url,
            "v1/sorafs/moderation/model-registry/repro-manifests",
        );
        let body = Self::sorafs_moderation_model_registry_manifest_body(manifest_bytes)?;
        self.send_account_signed_json(url, body)
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/model-registry/corpora`.
    ///
    /// `manifest_bytes` must be the canonical Norito adversarial corpus manifest bytes.
    ///
    /// # Errors
    /// Returns an error if the payload is empty, request construction,
    /// serialization, signing, or the HTTP call fails.
    pub fn post_sorafs_moderation_model_registry_corpus(
        &self,
        manifest_bytes: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(
            &self.torii_url,
            "v1/sorafs/moderation/model-registry/corpora",
        );
        let body = Self::sorafs_moderation_model_registry_manifest_body(manifest_bytes)?;
        self.send_account_signed_json(url, body)
    }

    /// Fetch a bounded page of finalized chain-authoritative moderation cases.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_moderation_ballots(
        &self,
        filter: SorafsModerationBallotsFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/ballots");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch one finalized chain-authoritative moderation case projection.
    ///
    /// # Errors
    /// Returns an error if identifiers are blank, request construction, or the HTTP call fails.
    pub fn get_sorafs_moderation_ballot(
        &self,
        case_id: &str,
        round_id: &str,
        filter: SorafsModerationBallotsFilter,
    ) -> Result<Response<Vec<u8>>> {
        let case_id = require_non_empty_path_segment(case_id, "case_id")?;
        let round_id = require_non_empty_path_segment(round_id, "round_id")?;
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/sorafs/moderation/ballots",
            &[case_id, round_id],
        );
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Fetch the payload-free no-show projection for one finalized moderation case.
    ///
    /// # Errors
    /// Returns an error if identifiers are blank, request construction, or the HTTP call fails.
    pub fn get_sorafs_moderation_ballot_no_show_plan(
        &self,
        case_id: &str,
        round_id: &str,
    ) -> Result<Response<Vec<u8>>> {
        let case_id = require_non_empty_path_segment(case_id, "case_id")?;
        let round_id = require_non_empty_path_segment(round_id, "round_id")?;
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/sorafs/moderation/ballots",
            &[case_id, round_id, "no-show-plan"],
        );
        self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))
    }

    /// Fetch a bounded page of typed committed moderation events.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_moderation_ballot_events(
        &self,
        filter: SorafsModerationBallotEventsFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/ballots/events");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Build an exact caller-signed native `SoraFS` moderation transaction.
    ///
    /// # Errors
    /// Returns an error if the configured signing key cannot sign the exact V1 envelope.
    pub fn try_build_sorafs_moderation_transaction<I>(
        &self,
        instruction: I,
    ) -> Result<SignedTransaction>
    where
        I: Into<InstructionBox>,
    {
        let mut builder = TransactionBuilder::new(
            self.chain.clone(),
            self.account.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .with_metadata(Metadata::default());
        builder.set_ttl(SORAFS_MODERATION_TRANSACTION_TTL);
        self.try_sign_transaction(builder)
            .wrap_err("sign exact caller-owned native SoraFS moderation transaction")
    }

    /// Submit a caller-signed transaction to one exact `SoraFS` moderation command route.
    ///
    /// Torii requires one route-matching native instruction, the V1 TTL, no
    /// nonce, empty metadata, and a signature whose authority matches the
    /// instruction's caller role.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_moderation_transaction(
        &self,
        route: SorafsModerationCommandRoute,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        let payload = self.prepare_transaction_payload(transaction);
        let hash = payload.hash();
        let response = DefaultRequestBuilder::new(
            HttpMethod::POST,
            join_torii_url(&self.torii_url, route.path()),
        )
        .headers(self.transaction_headers_without_content_type())
        .header("Content-Type", APPLICATION_NORITO)
        .header("Accept", self.wire_format_preference.accept_header())
        .body(payload.as_bytes().to_vec())
        .build()?
        .send()
        .wrap_err_with(|| format!("Failed to submit SoraFS moderation transaction {hash:?}"))?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit one `SubmitSorafsModerationCommit` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_moderation_ballot_commit(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_moderation_transaction(
            SorafsModerationCommandRoute::SubmitCommit,
            transaction,
        )
    }

    /// Submit one `SubmitSorafsModerationReveal` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_moderation_ballot_reveal(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_moderation_transaction(
            SorafsModerationCommandRoute::SubmitReveal,
            transaction,
        )
    }

    /// Submit one governed `FinalizeSorafsModerationCase` transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_moderation_ballot_tally(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_moderation_transaction(
            SorafsModerationCommandRoute::FinalizeCase,
            transaction,
        )
    }

    /// Convenience: GET `/v1/sorafs/transparency/cycles`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_transparency_cycles(
        &self,
        filter: SorafsTransparencyReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/transparency/cycles");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/transparency/cycles/{cycle_id_hex}`.
    ///
    /// # Errors
    /// Returns an error if the cycle id is malformed, request construction,
    /// or the HTTP call fails.
    pub fn get_sorafs_transparency_cycle(
        &self,
        cycle_id_hex: &str,
        filter: SorafsTransparencyReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let cycle_id_hex = normalize_hex_lower::<16>(cycle_id_hex, "cycle_id_hex")?;
        let path = format!("v1/sorafs/transparency/cycles/{cycle_id_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/transparency/cycles/{cycle_id_hex}/entries/{entry_id_hex}`.
    ///
    /// # Errors
    /// Returns an error if either id is malformed, request construction,
    /// or the HTTP call fails.
    pub fn get_sorafs_transparency_cycle_entry(
        &self,
        cycle_id_hex: &str,
        entry_id_hex: &str,
    ) -> Result<Response<Vec<u8>>> {
        let cycle_id_hex = normalize_hex_lower::<16>(cycle_id_hex, "cycle_id_hex")?;
        let entry_id_hex = normalize_hex_lower::<16>(entry_id_hex, "entry_id_hex")?;
        let path = format!("v1/sorafs/transparency/cycles/{cycle_id_hex}/entries/{entry_id_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))
    }

    /// Convenience: GET `/v1/sorafs/transparency/explorer`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_transparency_explorer(
        &self,
        filter: SorafsTransparencyReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/transparency/explorer");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/transparency/tokens`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_transparency_token_issuances(
        &self,
        filter: SorafsTransparencyReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/transparency/tokens");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: signed POST `/v1/sorafs/transparency/source-entries/{source_kind}`.
    ///
    /// # Errors
    /// Returns an error if the source kind is blank, the payload is not JSON,
    /// request construction fails, signing fails, or the HTTP call fails.
    pub fn post_sorafs_transparency_source_entry_json(
        &self,
        source_kind: &str,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        let source_kind = require_non_empty_path_segment(source_kind, "source_kind")?;
        let payload = Self::sorafs_json_request_body(payload, "transparency source entry")?;
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/sorafs/transparency/source-entries",
            &[source_kind],
        );
        self.send_account_signed_json(url, payload)
    }

    /// Convenience: signed POST `/v1/sorafs/transparency/tokens/issuances`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_transparency_token_issuance_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/transparency/tokens/issuances",
            payload,
            "transparency proof-token issuance",
        )
    }

    /// Convenience: signed POST `/v1/sorafs/transparency/privacy-aggregates/source-events`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_transparency_privacy_aggregate_source_event_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/transparency/privacy-aggregates/source-events",
            payload,
            "transparency privacy aggregate source event",
        )
    }

    /// Convenience: signed POST `/v1/sorafs/transparency/privacy-aggregates/publish-due`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_transparency_privacy_aggregate_publish_due_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/transparency/privacy-aggregates/publish-due",
            payload,
            "transparency privacy aggregate publish-due",
        )
    }

    /// Submit a caller-signed transaction to one exact `SoraFS` reserve command route.
    ///
    /// Torii requires exactly one route-matching native reserve instruction and uses the same
    /// strict durable admission contract as the canonical transaction endpoint.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_transaction(
        &self,
        route: SorafsReserveCommandRoute,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.ensure_transaction_submit_compatibility()?;
        let payload = self.prepare_transaction_payload(transaction);
        let hash = payload.hash();
        let response = DefaultRequestBuilder::new(
            HttpMethod::POST,
            join_torii_url(&self.torii_url, &route.path()),
        )
        .headers(self.transaction_headers_without_content_type())
        .header("Content-Type", APPLICATION_NORITO)
        .header("Accept", self.wire_format_preference.accept_header())
        .body(payload.as_bytes().to_vec())
        .build()?
        .send()
        .wrap_err_with(|| format!("Failed to submit SoraFS reserve transaction {hash:?}"))?;
        TransactionResponseHandler::handle(&response)?;
        Ok(hash)
    }

    /// Submit one reserve top-up request transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_top_up(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(SorafsReserveCommandRoute::TopUp, transaction)
    }

    /// Submit one reserve withdrawal request transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_withdrawal(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(SorafsReserveCommandRoute::Withdrawal, transaction)
    }

    /// Submit one governed reserve movement-decision transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_movement_decision(
        &self,
        movement_id: [u8; 32],
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(
            SorafsReserveCommandRoute::MovementDecision(movement_id),
            transaction,
        )
    }

    /// Submit one governed reserve credit-draw transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_credit_draw(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(SorafsReserveCommandRoute::CreditDraw, transaction)
    }

    /// Submit one provider-authenticated reserve credit-repayment transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_credit_repayment(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(SorafsReserveCommandRoute::CreditRepay, transaction)
    }

    /// Submit one provider-authenticated reserve appeal transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_appeal(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(SorafsReserveCommandRoute::Appeal, transaction)
    }

    /// Submit one governed reserve appeal-decision transaction.
    ///
    /// # Errors
    /// Returns an error if compatibility validation, request construction, admission, or the
    /// HTTP call fails.
    pub fn post_sorafs_reserve_appeal_decision(
        &self,
        appeal_id: [u8; 32],
        transaction: &SignedTransaction,
    ) -> Result<HashOf<SignedTransaction>> {
        self.post_sorafs_reserve_transaction(
            SorafsReserveCommandRoute::AppealDecision(appeal_id),
            transaction,
        )
    }

    /// Fetch the active chain-authoritative reserve policy at an optional finalized anchor.
    ///
    /// # Errors
    /// Returns an error if request construction, signing, or the HTTP call fails.
    pub fn get_sorafs_reserve_policy(
        &self,
        finalized: SorafsReserveFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/reserve/policy");
        finalized.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch a finalized page of chain-authoritative provider reserve accounts.
    ///
    /// # Errors
    /// Returns an error if request construction, signing, or the HTTP call fails.
    pub fn get_sorafs_reserve_providers(
        &self,
        filter: SorafsReserveProvidersReadbackFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/reserve/providers");
        filter.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch one chain-authoritative provider reserve account.
    ///
    /// # Errors
    /// Returns an error if the provider ID is malformed, request construction, signing, or the
    /// HTTP call fails.
    pub fn get_sorafs_reserve_provider(
        &self,
        provider_id_hex: &str,
        finalized: SorafsReserveFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let provider_id_hex = normalize_hex_lower::<32>(provider_id_hex, "provider_id_hex")?;
        let path = format!("v1/sorafs/reserve/providers/{provider_id_hex}");
        let mut url = join_torii_url(&self.torii_url, &path);
        finalized.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch a finalized page of chain-authoritative reserve movements.
    ///
    /// # Errors
    /// Returns an error if request construction, signing, or the HTTP call fails.
    pub fn get_sorafs_reserve_movements(
        &self,
        filter: SorafsReserveMovementReadbackFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/reserve/movements");
        filter.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch one chain-authoritative reserve movement.
    ///
    /// # Errors
    /// Returns an error if the movement ID is malformed, request construction, signing, or the
    /// HTTP call fails.
    pub fn get_sorafs_reserve_movement(
        &self,
        movement_id_hex: &str,
        finalized: SorafsReserveFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let movement_id_hex = normalize_hex_lower::<32>(movement_id_hex, "movement_id_hex")?;
        let path = format!("v1/sorafs/reserve/movements/{movement_id_hex}");
        let mut url = join_torii_url(&self.torii_url, &path);
        finalized.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch a finalized page of chain-authoritative reserve appeals.
    ///
    /// # Errors
    /// Returns an error if request construction, signing, or the HTTP call fails.
    pub fn get_sorafs_reserve_appeals(
        &self,
        filter: SorafsReserveAppealReadbackFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/reserve/appeals");
        filter.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch one chain-authoritative reserve appeal.
    ///
    /// # Errors
    /// Returns an error if the appeal ID is malformed, request construction, signing, or the
    /// HTTP call fails.
    pub fn get_sorafs_reserve_appeal(
        &self,
        appeal_id_hex: &str,
        finalized: SorafsReserveFinalizedAnchor<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let appeal_id_hex = normalize_hex_lower::<32>(appeal_id_hex, "appeal_id_hex")?;
        let path = format!("v1/sorafs/reserve/appeals/{appeal_id_hex}");
        let mut url = join_torii_url(&self.torii_url, &path);
        finalized.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Fetch a finalized page of committed reserve-ledger events.
    ///
    /// # Errors
    /// Returns an error if request construction, signing, or the HTTP call fails.
    pub fn get_sorafs_reserve_events(
        &self,
        filter: SorafsReserveEventsReadbackFilter<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let mut url = join_torii_url(&self.torii_url, "v1/sorafs/reserve/events");
        filter.apply_to_url(&mut url);
        self.send_account_signed_get_json(url)
    }

    /// Convenience: GET `/v1/sorafs/appeals/pricing/config`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_appeal_pricing_config(&self) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/appeals/pricing/config");
        self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))
    }

    /// Convenience: GET `/v1/sorafs/appeals/pricing/status`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_appeal_pricing_status(&self) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/appeals/pricing/status");
        self.send_json_builder_direct(self.default_request(HttpMethod::GET, url))
    }

    /// Convenience: POST `/v1/sorafs/appeals/pricing/quote`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction, or
    /// the HTTP call fails.
    pub fn post_sorafs_appeal_pricing_quote_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/appeals/pricing/quote");
        let payload = Self::sorafs_json_request_body(payload, "appeal pricing quote")?;
        self.default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .header("Accept", APPLICATION_JSON)
            .body(payload)
            .build()?
            .send()
    }

    /// Convenience: signed POST `/v1/sorafs/appeals/finance/deposits`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_appeal_finance_deposit_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/appeals/finance/deposits",
            payload,
            "appeal finance deposit",
        )
    }

    /// Convenience: signed POST `/v1/sorafs/appeals/finance/deposits/confirm`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_appeal_finance_deposit_confirm_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/appeals/finance/deposits/confirm",
            payload,
            "appeal finance deposit confirmation",
        )
    }

    /// Convenience: signed GET `/v1/sorafs/appeals/finance/deposits/{escrow_id_hex}`.
    ///
    /// # Errors
    /// Returns an error if the escrow id is malformed, request construction
    /// fails, signing fails, or the HTTP call fails.
    pub fn get_sorafs_appeal_finance_deposit(
        &self,
        escrow_id_hex: &str,
    ) -> Result<Response<Vec<u8>>> {
        let escrow_id_hex = normalize_hex_lower::<32>(escrow_id_hex, "escrow_id_hex")?;
        let path = format!("v1/sorafs/appeals/finance/deposits/{escrow_id_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        self.send_account_signed_get_json(url)
    }

    /// Convenience: signed POST `/v1/sorafs/appeals/finance/deposits/settle`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_appeal_finance_deposit_settle_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/appeals/finance/deposits/settle",
            payload,
            "appeal finance deposit settlement",
        )
    }

    /// Convenience: signed POST `/v1/sorafs/appeals/finance/deposits/reconcile`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_appeal_finance_deposit_reconcile_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/appeals/finance/deposits/reconcile",
            payload,
            "appeal finance deposit settlement reconciliation",
        )
    }

    /// Convenience: signed POST `/v1/sorafs/appeals/finance/deposits/submit-settlement`.
    ///
    /// # Errors
    /// Returns an error if the payload is not JSON, request construction fails,
    /// signing fails, or the HTTP call fails.
    pub fn post_sorafs_appeal_finance_deposit_submit_settlement_json(
        &self,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        self.post_sorafs_signed_json(
            "v1/sorafs/appeals/finance/deposits/submit-settlement",
            payload,
            "appeal finance deposit settlement submission",
        )
    }

    /// Convenience: GET `/v1/sorafs/appeals/finance/reports`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_appeal_finance_reports(
        &self,
        filter: SorafsAppealFinanceReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/appeals/finance/reports");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/appeals/finance/weekly-rollups`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_appeal_finance_weekly_rollups(
        &self,
        filter: SorafsAppealFinanceReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/appeals/finance/weekly-rollups");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/appeals/finance/settlement-receipts`.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_appeal_finance_settlement_receipts(
        &self,
        filter: SorafsAppealFinanceReadbackFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(
            &self.torii_url,
            "v1/sorafs/appeals/finance/settlement-receipts",
        );
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: GET `/v1/sorafs/moderation/screening-results` to list local screening records.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn get_sorafs_moderation_screening_results(
        &self,
        filter: SorafsModerationScreeningResultsFilter,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/screening-results");
        self.send_json_builder_direct(filter.apply(self.default_request(HttpMethod::GET, url)))
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/screening-results`.
    ///
    /// # Errors
    /// Returns an error if request construction, validation, serialization,
    /// signing, or the HTTP call fails.
    pub fn post_sorafs_moderation_screening_result(
        &self,
        request: &SorafsModerationScreeningResultRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/moderation/screening-results");
        let body = Self::sorafs_moderation_screening_result_body(request)?;
        self.send_account_signed_json(url, body)
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/quarantine/{id}/review`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, request construction
    /// or serialization fails, signing fails, or the HTTP call fails.
    pub fn post_sorafs_moderation_quarantine_review(
        &self,
        quarantine_id_hex: &str,
        request: &SorafsModerationQuarantineReviewRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review");
        let url = join_torii_url(&self.torii_url, &path);
        let body = Self::sorafs_moderation_quarantine_review_body(request)?;
        self.send_account_signed_json(url, body)
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/quarantine/{id}/release`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, request construction
    /// or serialization fails, signing fails, or the HTTP call fails.
    pub fn post_sorafs_moderation_quarantine_release(
        &self,
        quarantine_id_hex: &str,
        request: &SorafsModerationQuarantineReleaseRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/release");
        let url = join_torii_url(&self.torii_url, &path);
        let body = Self::sorafs_moderation_quarantine_release_body(request)?;
        self.send_account_signed_json(url, body)
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/quarantine/{id}/appeal-handoff`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, payload validation
    /// fails, request construction fails, signing fails, or the HTTP call fails.
    pub fn post_sorafs_moderation_quarantine_appeal_handoff_json(
        &self,
        quarantine_id_hex: &str,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff");
        let url = join_torii_url(&self.torii_url, &path);
        let payload =
            Self::sorafs_json_request_body(payload, "moderation quarantine appeal handoff")?;
        self.send_account_signed_json(url, payload)
    }

    /// Convenience: signed GET `/v1/sorafs/moderation/quarantine/{id}/operator-panel`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, request construction
    /// fails, signing fails, or the HTTP call fails.
    pub fn get_sorafs_moderation_quarantine_operator_panel(
        &self,
        quarantine_id_hex: &str,
        filter: SorafsModerationQuarantineFilter,
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel");
        let mut url = join_torii_url(&self.torii_url, &path);
        if let Some(limit) = filter.limit {
            url.query_pairs_mut()
                .append_pair("limit", &limit.to_string());
        }
        self.send_account_signed_get_json(url)
    }

    /// Convenience: signed POST `/v1/sorafs/moderation/quarantine/{id}/object`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, request construction
    /// or serialization fails, signing fails, or the HTTP call fails.
    pub fn post_sorafs_moderation_quarantine_object(
        &self,
        quarantine_id_hex: &str,
        request: &SorafsModerationQuarantineObjectStoreRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/object");
        let url = join_torii_url(&self.torii_url, &path);
        let body = Self::sorafs_moderation_quarantine_object_store_body(request)?;
        self.send_account_signed_json(url, body)
    }

    /// Convenience: signed GET `/v1/sorafs/moderation/quarantine/{id}/object`.
    ///
    /// # Errors
    /// Returns an error if the quarantine id is malformed, request construction
    /// fails, signing fails, or the HTTP call fails.
    pub fn get_sorafs_moderation_quarantine_object(
        &self,
        quarantine_id_hex: &str,
    ) -> Result<Response<Vec<u8>>> {
        let quarantine_id_hex = normalize_hex_lower::<16>(quarantine_id_hex, "quarantine_id_hex")?;
        let path = format!("v1/sorafs/moderation/quarantine/{quarantine_id_hex}/object");
        let url = join_torii_url(&self.torii_url, &path);
        self.send_account_signed_get_json(url)
    }

    fn sorafs_required_text(value: &str, field: &str) -> Result<String> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(eyre!("{field} must not be empty"));
        }
        Ok(trimmed.to_owned())
    }

    fn sorafs_optional_text(value: Option<&str>, field: &str) -> Result<Option<String>> {
        value
            .map(|text| Self::sorafs_required_text(text, field))
            .transpose()
    }

    fn sorafs_moderation_model_registry_manifest_body(manifest_bytes: &[u8]) -> Result<Vec<u8>> {
        if manifest_bytes.is_empty() {
            return Err(eyre!("manifest_bytes must not be empty"));
        }
        let mut map = JsonMap::new();
        map.insert(
            "manifest_b64".into(),
            JsonValue::from(base64::engine::general_purpose::STANDARD.encode(manifest_bytes)),
        );
        Ok(norito::json::to_vec(&JsonValue::Object(map))?)
    }

    fn sorafs_json_request_body(payload: &[u8], context: &str) -> Result<Vec<u8>> {
        if payload.is_empty() {
            return Err(eyre!("{context} payload must not be empty"));
        }
        let value: JsonValue = norito::json::from_slice(payload)
            .wrap_err_with(|| format!("failed to decode {context} JSON"))?;
        Ok(norito::json::to_vec(&value)?)
    }

    fn post_sorafs_signed_json(
        &self,
        path: &str,
        payload: &[u8],
        context: &str,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, path);
        let payload = Self::sorafs_json_request_body(payload, context)?;
        self.send_account_signed_json(url, payload)
    }

    fn sorafs_moderation_quarantine_review_body(
        request: &SorafsModerationQuarantineReviewRequest<'_>,
    ) -> Result<Vec<u8>> {
        let reviewed_by = Self::sorafs_required_text(request.reviewed_by, "reviewed_by")?;
        let notes = Self::sorafs_optional_text(request.notes, "notes")?;
        let mut map = JsonMap::new();
        map.insert("reviewed_by".into(), JsonValue::from(reviewed_by));
        map.insert(
            "reviewed_at_unix".into(),
            request
                .reviewed_at_unix
                .map_or(JsonValue::Null, JsonValue::from),
        );
        map.insert(
            "notes".into(),
            notes.map_or(JsonValue::Null, JsonValue::from),
        );
        Ok(norito::json::to_vec(&JsonValue::Object(map))?)
    }

    fn sorafs_moderation_screening_result_body(
        request: &SorafsModerationScreeningResultRequest<'_>,
    ) -> Result<Vec<u8>> {
        const AUTHORITY_MAX_BYTES: usize = 256 * 1024;
        const MEMBER_MAX_BYTES: usize = 64 * 1024;
        const COMMITTEE_MAX_RESULTS: usize = 64;
        let idempotency_key_hex =
            normalize_hex_lower::<32>(request.idempotency_key_hex, "idempotency_key_hex")?;
        if idempotency_key_hex.bytes().all(|byte| byte == b'0') {
            return Err(eyre!("idempotency_key_hex must not be all zeroes"));
        }
        let evidence_kind = Self::sorafs_required_text(request.evidence_kind, "evidence_kind")?;
        if !matches!(
            evidence_kind.as_str(),
            "signed_result" | "committee_aggregate"
        ) {
            return Err(eyre!(
                "evidence_kind must be `signed_result` or `committee_aggregate`"
            ));
        }
        validate_canonical_standard_base64(
            request.authority_b64,
            AUTHORITY_MAX_BYTES,
            "authority_b64",
        )?;
        match evidence_kind.as_str() {
            "signed_result" if !request.committee_member_results_b64.is_empty() => {
                return Err(eyre!(
                    "signed_result must not include committee_member_results_b64"
                ));
            }
            "committee_aggregate"
                if request.committee_member_results_b64.is_empty()
                    || request.committee_member_results_b64.len() > COMMITTEE_MAX_RESULTS =>
            {
                return Err(eyre!(
                    "committee_member_results_b64 must contain 1..={COMMITTEE_MAX_RESULTS} signed results"
                ));
            }
            _ => {}
        }
        let committee_member_results_b64 = request
            .committee_member_results_b64
            .iter()
            .enumerate()
            .map(|(index, encoded)| {
                validate_canonical_standard_base64(
                    encoded,
                    MEMBER_MAX_BYTES,
                    &format!("committee_member_results_b64[{index}]"),
                )?;
                Ok(JsonValue::from(encoded.clone()))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut map = JsonMap::new();
        map.insert(
            "idempotency_key_hex".into(),
            JsonValue::from(idempotency_key_hex),
        );
        map.insert("evidence_kind".into(), JsonValue::from(evidence_kind));
        map.insert(
            "authority_b64".into(),
            JsonValue::from(request.authority_b64),
        );
        map.insert(
            "committee_member_results_b64".into(),
            JsonValue::Array(committee_member_results_b64),
        );
        Ok(norito::json::to_vec(&JsonValue::Object(map))?)
    }

    fn sorafs_moderation_quarantine_release_body(
        request: &SorafsModerationQuarantineReleaseRequest<'_>,
    ) -> Result<Vec<u8>> {
        let release_authority =
            Self::sorafs_required_text(request.release_authority, "release_authority")?;
        let notes = Self::sorafs_optional_text(request.notes, "notes")?;
        let mut map = JsonMap::new();
        map.insert(
            "release_authority".into(),
            JsonValue::from(release_authority),
        );
        map.insert(
            "released_at_unix".into(),
            request
                .released_at_unix
                .map_or(JsonValue::Null, JsonValue::from),
        );
        map.insert(
            "notes".into(),
            notes.map_or(JsonValue::Null, JsonValue::from),
        );
        Ok(norito::json::to_vec(&JsonValue::Object(map))?)
    }

    fn sorafs_moderation_quarantine_object_store_body(
        request: &SorafsModerationQuarantineObjectStoreRequest<'_>,
    ) -> Result<Vec<u8>> {
        if request.payload.is_empty() {
            return Err(eyre!("payload must not be empty"));
        }
        let content_type = Self::sorafs_optional_text(request.content_type, "content_type")?;
        let notes = Self::sorafs_optional_text(request.notes, "notes")?;
        let mut map = JsonMap::new();
        map.insert(
            "payload_b64".into(),
            JsonValue::from(base64::engine::general_purpose::STANDARD.encode(request.payload)),
        );
        map.insert(
            "captured_at_unix".into(),
            request
                .captured_at_unix
                .map_or(JsonValue::Null, JsonValue::from),
        );
        map.insert(
            "content_type".into(),
            content_type.map_or(JsonValue::Null, JsonValue::from),
        );
        map.insert(
            "notes".into(),
            notes.map_or(JsonValue::Null, JsonValue::from),
        );
        Ok(norito::json::to_vec(&JsonValue::Object(map))?)
    }

    /// Convenience: POST `/v1/sorafs/storage/token` to mint a stream token.
    ///
    /// # Errors
    /// Returns an error if request construction or the HTTP call fails.
    pub fn post_sorafs_storage_token(
        &self,
        manifest_id_hex: &str,
        provider_id_hex: &str,
        client_id: &str,
        nonce: &str,
        overrides: &SorafsTokenOverrides,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/sorafs/storage/token");
        let mut map = norito::json::Map::new();
        map.insert(
            "manifest_id_hex".into(),
            norito::json::Value::from(manifest_id_hex),
        );
        map.insert(
            "provider_id_hex".into(),
            norito::json::Value::from(provider_id_hex),
        );
        map.insert(
            "ttl_secs".into(),
            overrides
                .ttl_secs
                .map_or(norito::json::Value::Null, norito::json::Value::from),
        );
        map.insert(
            "max_streams".into(),
            overrides
                .max_streams
                .map_or(norito::json::Value::Null, |value| {
                    norito::json::Value::from(u64::from(value))
                }),
        );
        map.insert(
            "rate_limit_bytes".into(),
            overrides
                .rate_limit_bytes
                .map_or(norito::json::Value::Null, norito::json::Value::from),
        );
        map.insert(
            "requests_per_minute".into(),
            overrides
                .requests_per_minute
                .map_or(norito::json::Value::Null, norito::json::Value::from),
        );
        let body = norito::json::to_vec(&norito::json::Value::Object(map))?;
        self.default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .header(HEADER_SORA_CLIENT, client_id)
            .header(HEADER_SORA_NONCE, nonce)
            .body(body)
            .build()?
            .send()
    }

    /// Execute a multi-provider fetch via the `SoraFS` orchestrator using gateway stream tokens.
    ///
    /// The `options` parameter exposes retry-budget and provider selection controls used when
    /// constructing the underlying orchestrator configuration.
    ///
    /// # Errors
    /// Returns [`SorafsFetchError`] when provider descriptors are invalid or the orchestrator
    /// encounters an error during the fetch loop.
    pub async fn sorafs_fetch_via_gateway(
        &self,
        plan: &CarBuildPlan,
        gateway_config: SorafsGatewayFetchConfig,
        providers: impl IntoIterator<Item = SorafsGatewayProviderInput>,
        options: SorafsGatewayFetchOptions,
    ) -> Result<SorafsFetchOutcome, SorafsFetchError> {
        let provider_inputs: Vec<SorafsGatewayProviderInput> = providers.into_iter().collect();
        #[cfg(test)]
        if let Some(hook) = evidence_http_tests::sorafs_fetch_hook() {
            return hook(plan, &gateway_config, &provider_inputs, &options);
        }
        let (mut orchestrator_config, max_peers) = self.build_sorafs_gateway_fetch_config(&options);
        if let Some(metadata) = orchestrator_config.scoreboard.persist_metadata.as_mut() {
            annotate_scoreboard_with_gateway_context(metadata, &gateway_config);
        }
        orchestrator_fetch_via_gateway(
            orchestrator_config,
            plan,
            gateway_config,
            provider_inputs,
            None,
            max_peers,
        )
        .await
        .map_err(SorafsFetchError::from)
    }

    /// Convenience: POST a ZK verify-batch request to `/v1/zk/verify-batch` with a
    /// Norito-encoded `Vec<OpenVerifyEnvelope>` in the body. Returns JSON `{ ok, statuses }`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_zk_verify_batch_norito(&self, body: &[u8]) -> Result<norito::json::Value> {
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/verify-batch",
            APPLICATION_NORITO,
            body.to_vec(),
        )?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to verify-batch (norito)")
    }

    /// Convenience: POST a ZK verify-batch request to `/v1/zk/verify-batch` with a
    /// JSON array of base64-encoded Norito `OpenVerifyEnvelope` items. Returns JSON `{ ok, statuses }`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_zk_verify_batch_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        let body = norito::json::to_vec(value)?;
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/verify-batch",
            APPLICATION_JSON,
            body,
        )?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to verify-batch (json)")
    }

    /// Convenience: POST `/v1/zk/ivm/derive` with a JSON DTO body.
    ///
    /// The request body is expected to match the Torii app API DTO:
    /// `{ vk_ref: { backend, name }, authority, fee_payment, metadata, bytecode }`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_zk_ivm_derive_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        validate_zk_ivm_json(value, "zk ivm derive json")?;
        let body = norito::json::to_vec(value)?;
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/ivm/derive",
            APPLICATION_JSON,
            body,
        )?;
        parse_http_json_response(
            &response,
            StatusCode::OK,
            "Failed to derive ivm proved payload (json)",
        )
    }

    /// Convenience: POST a ZK IVM prove job to `/v1/zk/ivm/prove` with a JSON DTO body.
    ///
    /// The request body is expected to match the Torii app API DTO:
    /// `{ vk_ref: { backend, name }, authority, fee_payment, metadata, bytecode, proved? }`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_zk_ivm_prove_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        validate_zk_ivm_json(value, "zk ivm prove json")?;
        let body = norito::json::to_vec(value)?;
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/ivm/prove",
            APPLICATION_JSON,
            body,
        )?;
        parse_http_json_response(
            &response,
            StatusCode::OK,
            "Failed to submit ivm prove job (json)",
        )
    }

    /// Convenience: GET a ZK IVM prove job status from `/v1/zk/ivm/prove/{job_id}` (JSON).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_zk_ivm_prove_job_json(&self, job_id: &str) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::GET, &format!("v1/zk/ivm/prove/{job_id}"))?;
        parse_http_json_response(
            &response,
            StatusCode::OK,
            "Failed to get ivm prove job (json)",
        )
    }

    /// Convenience: DELETE a ZK IVM prove job from `/v1/zk/ivm/prove/{job_id}` (JSON).
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn delete_zk_ivm_prove_job_json(&self, job_id: &str) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::DELETE, &format!("v1/zk/ivm/prove/{job_id}"))?;
        parse_http_json_response(
            &response,
            StatusCode::OK,
            "Failed to delete ivm prove job (json)",
        )
    }

    /// Convenience: POST `/v1/zk/vote/tally` with a JSON DTO body `{ election_id }`.
    /// Returns JSON `{ finalized: bool, tally: [u64; N] }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_zk_vote_tally_json(&self, election_id: &str) -> Result<norito::json::Value> {
        let body = norito::json::to_vec(&norito::json!({
            "election_id": election_id,
        }))?;
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/vote/tally",
            APPLICATION_JSON,
            body,
        )?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to get vote tally")
    }

    /// Upload an attachment to the app API `/v1/zk/attachments`.
    /// Returns JSON metadata `{ id, size, content_type, created_ms }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is not `201 Created`, or response JSON deserialization fails.
    pub fn post_zk_attachment(
        &self,
        body: &[u8],
        content_type: &str,
    ) -> Result<norito::json::Value> {
        let response = self.send_path_with_body_direct(
            HttpMethod::POST,
            "v1/zk/attachments",
            content_type,
            body.to_vec(),
        )?;
        parse_http_json_response(
            &response,
            StatusCode::CREATED,
            "Failed to upload attachment",
        )
    }

    /// POST `/v1/gov/proposals/deploy-contract` with a JSON DTO body.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_propose_deploy_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        self.post_json_value_direct(
            "v1/gov/proposals/deploy-contract",
            value,
            "Failed to propose-deploy",
        )
    }

    /// POST `/v1/gov/proposals/sccp-route-governance` with one typed action.
    ///
    /// The endpoint returns only an instruction draft. Signing material is
    /// never sent to Torii; callers inspect and sign the returned instruction
    /// locally through the normal transaction pipeline.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid action/window, transport or HTTP
    /// failure, a non-JSON response, or a response whose proposal id or framed
    /// instruction differs from the exact request.
    pub fn post_sccp_route_governance_draft(
        &self,
        request: &SccpRouteGovernanceDraftRequest,
    ) -> Result<SccpRouteGovernanceDraftResponse> {
        request
            .action
            .validate_static()
            .map_err(|error| eyre!("invalid SCCP route-governance action: {error}"))?;
        if request
            .window
            .is_some_and(|window| window.upper < window.lower)
        {
            return Err(eyre!(
                "SCCP route-governance window.upper must be greater than or equal to window.lower"
            ));
        }
        let url = join_torii_url(
            &self.torii_url,
            iroha_torii_shared::uri::GOV_PROPOSE_SCCP_ROUTE_GOVERNANCE,
        );
        let body = norito::json::to_vec(request)?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(SCCP_JSON_RESPONSE_MAX_BYTES)
                .body(body),
        )?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to draft SCCP route governance",
        )?;
        let content_type = Self::response_content_type(&resp);
        if !Self::is_sccp_json_content_type(content_type) {
            return Err(eyre!(
                "SCCP route-governance draft response has invalid content type {content_type}"
            ));
        }
        let response: SccpRouteGovernanceDraftResponse = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode typed SCCP route-governance draft response")?;
        validate_sccp_route_governance_draft_response(&response, request)?;
        Ok(response)
    }

    /// Fetch and verify one bounded validation-fee policy proof page.
    ///
    /// The caller supplies a previously trusted checkpoint. The returned page
    /// must begin at that exact height/context and advances by at most 63
    /// blocks, authenticating the complete registry through the Commit-QC
    /// ordinary-write root.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid anchor, transport/HTTP failure,
    /// non-Norito response, malformed proof, or any finality/registry/witness
    /// verification failure.
    pub fn get_validation_fee_current_policy_proof_page(
        &self,
        trusted_checkpoint_height: u64,
        trusted_checkpoint_context_id: [u8; 32],
    ) -> Result<ValidationFeeCurrentPolicyProofV1> {
        let request = ValidationFeeCurrentPolicyProofRequestV1 {
            version: VALIDATION_FEE_POLICY_PROOF_VERSION_V1,
            trusted_checkpoint_height,
        };
        let body = to_bytes(&request)
            .wrap_err("failed to encode validation-fee proof request as Norito")?;
        let url = join_torii_url(
            &self.torii_url,
            torii_uri::VALIDATION_FEE_CURRENT_POLICY_PROOF,
        );
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_NORITO)
                .header("Accept", APPLICATION_NORITO)
                .max_response_bytes(VALIDATION_FEE_PROOF_RESPONSE_MAX_BYTES)
                .body(body),
        )?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to fetch validation-fee policy proof",
        )?;
        let content_type = Self::response_content_type(&response);
        if !content_type.starts_with(APPLICATION_NORITO) {
            return Err(eyre!(
                "validation-fee policy proof response has invalid content type {content_type}"
            ));
        }
        let proof: ValidationFeeCurrentPolicyProofV1 = decode_from_bytes(response.body())
            .wrap_err("failed to decode validation-fee policy proof")?;
        proof
            .verify_against(
                self.chain.clone(),
                trusted_checkpoint_height,
                trusted_checkpoint_context_id,
            )
            .map_err(|error| eyre!("validation-fee policy proof verification failed: {error}"))?;
        Ok(proof)
    }

    /// Repeatedly verify bounded validation-fee proof pages until Torii's observed tip.
    ///
    /// Applications that persist checkpoints should call the page method
    /// directly and durably store each returned height/context before
    /// requesting the next page. This convenience method verifies the same
    /// sequence in memory and returns the final promoted checkpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when any page fails or does not advance, or when a
    /// hostile endpoint attempts an unbounded pagination loop.
    pub fn catch_up_validation_fee_current_policy_proof(
        &self,
        trusted_checkpoint_height: u64,
        trusted_checkpoint_context_id: [u8; 32],
    ) -> Result<ValidationFeePolicyProofCatchUp> {
        const MAX_PAGES_PER_CALL: u32 = 4_096;

        let mut checkpoint_height = trusted_checkpoint_height;
        let mut checkpoint_context_id = trusted_checkpoint_context_id;
        for pages_verified in 1..=MAX_PAGES_PER_CALL {
            let page = self.get_validation_fee_current_policy_proof_page(
                checkpoint_height,
                checkpoint_context_id,
            )?;
            if page.evaluated_block_height < checkpoint_height
                || (page.more_available && page.evaluated_block_height == checkpoint_height)
            {
                return Err(eyre!("validation-fee checkpoint promotion did not advance"));
            }
            checkpoint_height = page.evaluated_block_height;
            checkpoint_context_id = *page.evaluated_context_id.0.as_ref();
            if !page.more_available {
                return Ok(ValidationFeePolicyProofCatchUp {
                    final_page: page,
                    pages_verified,
                    promoted_checkpoint_height: checkpoint_height,
                    promoted_checkpoint_context_id: checkpoint_context_id,
                });
            }
        }
        Err(eyre!(
            "validation-fee checkpoint promotion exceeded {MAX_PAGES_PER_CALL} pages"
        ))
    }

    /// List all typed validation-fee Parliament proposals.
    ///
    /// # Errors
    ///
    /// Returns an error for transport/HTTP/JSON failure or a response whose
    /// proposal id, kind, version, or voting mode is inconsistent.
    pub fn list_validation_fee_proposals(&self) -> Result<ValidationFeeProposalListV1> {
        let url = join_torii_url(&self.torii_url, torii_uri::VALIDATION_FEE_PROPOSALS);
        let response = self.send_get_url(
            url,
            APPLICATION_JSON,
            Some(VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to list validation-fee proposals",
        )?;
        let result: ValidationFeeProposalListV1 = norito::json::from_slice(response.body())
            .wrap_err("failed to decode validation-fee proposal list")?;
        if result.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1 {
            return Err(eyre!(
                "validation-fee proposal list has an unsupported version"
            ));
        }
        let mut order_keys = Vec::with_capacity(result.proposals.len());
        for proposal in &result.proposals {
            let created_height = validate_validation_fee_proposal_record(proposal)?;
            order_keys.push((created_height, proposal.proposal_id.as_str()));
        }
        if order_keys.windows(2).any(|pair| pair[0] > pair[1]) {
            return Err(eyre!(
                "validation-fee proposal list is not canonically ordered"
            ));
        }
        Ok(result)
    }

    /// Read one typed validation-fee Parliament proposal.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed id, transport/HTTP/JSON failure, or a
    /// response not bound to the requested native proposal fingerprint.
    pub fn get_validation_fee_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<ValidationFeeProposalDetailV1> {
        Self::require_lower_hex_32(proposal_id, "proposal_id")?;
        let path = torii_uri::VALIDATION_FEE_PROPOSAL_DETAIL.replace("{proposal_id}", proposal_id);
        let url = join_torii_url(&self.torii_url, &path);
        let response = self.send_get_url(
            url,
            APPLICATION_JSON,
            Some(VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to get validation-fee proposal",
        )?;
        let result: ValidationFeeProposalDetailV1 = norito::json::from_slice(response.body())
            .wrap_err("failed to decode validation-fee proposal detail")?;
        if result.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1
            || result.proposal.proposal_id != proposal_id
        {
            return Err(eyre!(
                "validation-fee proposal detail differs from the requested id or version"
            ));
        }
        validate_validation_fee_proposal_record(&result.proposal)?;
        validate_validation_fee_proposal_detail(&result)?;
        Ok(result)
    }

    /// Draft one exact native validation-fee proposal for local signing.
    ///
    /// # Errors
    ///
    /// Returns an error before HTTP for ZK mode or malformed payloads, and
    /// rejects any server response whose proposal kind/id/instruction differs
    /// from the exact request.
    pub fn post_validation_fee_proposal_draft(
        &self,
        request: &ValidationFeeProposalDraftRequestV1,
    ) -> Result<ValidationFeeProposalDraftResponseV1> {
        let _ = canonical_validation_fee_draft_instruction(request)?;
        let url = join_torii_url(&self.torii_url, torii_uri::VALIDATION_FEE_PROPOSAL_DRAFT);
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode validation-fee proposal draft")?;
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES)
                .body(body),
        )?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to draft validation-fee proposal",
        )?;
        let result: ValidationFeeProposalDraftResponseV1 =
            norito::json::from_slice(response.body())
                .wrap_err("failed to decode validation-fee proposal draft response")?;
        let _ = validate_validation_fee_draft_response(&result, request)?;
        Ok(result)
    }

    /// Draft, locally sign, and submit one native validation-fee proposal.
    ///
    /// # Errors
    ///
    /// Returns an error if strict draft validation or normal transaction
    /// submission fails.
    pub fn submit_validation_fee_proposal(
        &self,
        request: &ValidationFeeProposalDraftRequestV1,
        fee_payment: FeePaymentIntent,
    ) -> Result<HashOf<SignedTransaction>> {
        let response = self.post_validation_fee_proposal_draft(request)?;
        let instruction = validate_validation_fee_draft_response(&response, request)?;
        self.submit(instruction, fee_payment)
    }

    /// Draft one exact proposal-bound validation-fee PLAIN ballot for local signing.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed proposal id, unsupported request
    /// version, transport/HTTP/JSON failure, or a response whose owner,
    /// direction, amount, duration, or native instruction differs from the
    /// exact requested ballot.
    pub fn post_validation_fee_plain_ballot_draft(
        &self,
        proposal_id: &str,
        request: &ValidationFeePlainBallotDraftRequestV1,
    ) -> Result<ValidationFeePlainBallotDraftResponseV1> {
        Self::require_lower_hex_32(proposal_id, "proposal_id")?;
        if request.version != VALIDATION_FEE_PROPOSAL_API_VERSION_V1 {
            return Err(eyre!(
                "validation-fee PLAIN ballot draft has an unsupported version"
            ));
        }
        let path =
            torii_uri::VALIDATION_FEE_PLAIN_BALLOT_DRAFT.replace("{proposal_id}", proposal_id);
        let url = join_torii_url(&self.torii_url, &path);
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode validation-fee PLAIN ballot draft")?;
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES)
                .body(body),
        )?;
        require_http_status_brief(
            &response,
            StatusCode::OK,
            "Failed to draft validation-fee PLAIN ballot",
        )?;
        let result: ValidationFeePlainBallotDraftResponseV1 =
            norito::json::from_slice(response.body())
                .wrap_err("failed to decode validation-fee PLAIN ballot draft response")?;
        let _ = validate_validation_fee_plain_ballot_draft_response(&result, proposal_id, request)?;
        Ok(result)
    }

    /// POST `/v1/gov/ballots/zk` with a JSON DTO body.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_ballot_zk_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        self.post_json_value_direct("v1/gov/ballots/zk", value, "Failed to submit zk ballot")
    }

    /// POST `/v1/gov/ballots/plain` with a JSON DTO body.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_ballot_plain_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        self.post_json_value_direct(
            "v1/gov/ballots/plain",
            value,
            "Failed to submit plain ballot",
        )
    }

    /// POST `/v1/gov/protected-namespaces` with a JSON body `{ namespaces: [..] }` to apply directly.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_protected_set_json(
        &self,
        namespaces: &[String],
    ) -> Result<norito::json::Value> {
        let mut payload = norito::json::Map::new();
        let ns = namespaces.to_owned();
        payload.insert("namespaces".into(), norito::json::to_value(&ns)?);
        self.post_json_value_direct(
            "v1/gov/protected-namespaces",
            &norito::json::Value::from(payload),
            "Failed to apply protected namespaces",
        )
    }

    /// POST `/v1/gov/finalize` with a JSON DTO body.
    /// Expected body shape: `{ referendum_id: String, proposal_id: Hex64 }`.
    /// Returns JSON with `{ ok, tx_instructions: [{ wire_id, payload_hex }] }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_finalize_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        self.post_json_value_direct("v1/gov/finalize", value, "Failed to build finalize tx")
    }

    /// POST `/v1/gov/enact` with a JSON DTO body.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn post_gov_enact_json(&self, value: &norito::json::Value) -> Result<norito::json::Value> {
        self.post_json_value_direct("v1/gov/enact", value, "Failed to build enact tx")
    }

    /// GET `/v1/gov/proposals/{id}`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_proposal_json(&self, id_hex: &str) -> Result<norito::json::Value> {
        self.get_json_brief(
            &format!("v1/gov/proposals/{id_hex}"),
            "Failed to get proposal",
        )
    }

    /// GET `/v1/gov/locks/{rid}`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_locks_json(&self, rid: &str) -> Result<norito::json::Value> {
        self.get_json_brief(&format!("v1/gov/locks/{rid}"), "Failed to get locks")
    }

    /// GET `/v1/gov/council/current`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_council_json(&self) -> Result<norito::json::Value> {
        self.get_json_brief("v1/gov/council/current", "Failed to get council")
    }

    /// GET `/v1/gov/citizens`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_citizens_json(&self) -> Result<norito::json::Value> {
        self.get_json_brief("v1/gov/citizens", "Failed to get citizens")
    }

    /// GET `/v1/gov/referenda/{id}`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_referendum_json(&self, id: &str) -> Result<norito::json::Value> {
        self.get_json_brief(
            &format!("v1/gov/referenda/{id}"),
            "Failed to get referendum",
        )
    }

    /// GET `/v1/gov/tally/{id}`
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_tally_json(&self, id: &str) -> Result<norito::json::Value> {
        self.get_json_brief(&format!("v1/gov/tally/{id}"), "Failed to get tally")
    }

    /// GET `/v1/gov/unlocks/stats` (operator/audit stats)
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_unlock_stats_json(&self) -> Result<norito::json::Value> {
        self.get_json_brief("v1/gov/unlocks/stats", "Failed to get unlock stats")
    }

    /// GET `/v1/gov/protected-namespaces` (current protected namespaces list)
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_protected_namespaces_json(&self) -> Result<norito::json::Value> {
        self.get_json_brief(
            "v1/gov/protected-namespaces",
            "Failed to get protected namespaces",
        )
    }

    /// GET `/v1/gov/contracts/{contract_address}`
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or response JSON deserialization fails.
    pub fn get_gov_contract_json(
        &self,
        contract_address: &iroha_data_model::smart_contract::ContractAddress,
    ) -> Result<norito::json::Value> {
        let resp = self.get_gov_contract_response(contract_address)?;
        parse_http_json_response_brief(&resp, StatusCode::OK, "Failed to get governed contract")
    }

    /// GET `/v1/gov/contracts/{contract_address}` and retain the exact response bytes.
    ///
    /// This is intended for callers that enforce a closed response schema and must detect
    /// duplicate JSON fields before decoding. The request uses canonical account signing.
    ///
    /// # Errors
    /// Returns an error if request signing, construction, or transport fails.
    pub fn get_gov_contract_response(
        &self,
        contract_address: &iroha_data_model::smart_contract::ContractAddress,
    ) -> Result<Response<Vec<u8>>> {
        let path = format!("v1/gov/contracts/{contract_address}");
        let url = join_torii_url(&self.torii_url, &path);
        self.send_builder(self.account_signed_request(HttpMethod::GET, url, Vec::new())?)
    }

    /// Account-signed GET `/v1/contracts/code-bytes/{code_hash}` and decode a bounded,
    /// canonical base64 artifact whose digest exactly matches `code_hash`.
    ///
    /// # Errors
    /// Returns an error if request signing or transport fails, the response is non-OK,
    /// oversized or not a closed JSON object, base64 is not canonical, or the artifact
    /// does not match the requested hash.
    pub fn get_contract_code_bytes(&self, code_hash_hex: &str) -> Result<Vec<u8>> {
        if code_hash_hex.len() != 64
            || !code_hash_hex
                .as_bytes()
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(eyre!(
                "contract code hash must be exactly 32 lowercase hexadecimal bytes"
            ));
        }
        let mut expected_hash = [0_u8; 32];
        hex::decode_to_slice(code_hash_hex, &mut expected_hash)
            .wrap_err("failed to decode exact contract code hash")?;
        let path = format!("v1/contracts/code-bytes/{code_hash_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        let resp = self.send_builder(
            self.account_signed_request(HttpMethod::GET, url, Vec::new())?
                .header("Accept", APPLICATION_JSON)
                .max_response_bytes(CONTRACT_CODE_ARTIFACT_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get code bytes")?;
        if resp.body().len() > CONTRACT_CODE_ARTIFACT_RESPONSE_MAX_BYTES {
            return Err(eyre!(
                "contract code response exceeds the first-release artifact limit"
            ));
        }
        let response: ContractCodeBytesResponse = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode closed contract code response")?;
        let code = decode_canonical_sccp_base64(
            &response.code_b64,
            "contract code response.code_b64",
            CONTRACT_CODE_ARTIFACT_BASE64_MAX_BYTES,
        )?;
        if code.len() > CONTRACT_CODE_ARTIFACT_MAX_BYTES {
            return Err(eyre!(
                "contract code artifact exceeds the first-release artifact limit"
            ));
        }
        if *iroha_crypto::Hash::new(&code).as_ref() != expected_hash {
            return Err(eyre!(
                "contract code artifact digest does not match the requested hash"
            ));
        }
        Ok(code)
    }

    /// GET `/v1/contracts/code/{code_hash}` and return manifest JSON
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_contract_manifest_json(&self, code_hash_hex: &str) -> Result<norito::json::Value> {
        self.get_json_brief(
            &format!("v1/contracts/code/{code_hash_hex}"),
            "Failed to get contract manifest",
        )
    }

    /// POST `/v1/contracts/call` with a JSON body.
    ///
    /// Torii first prepares the canonical contract executable. This client then
    /// quotes that exact unsigned payload, replaces only `fee_payment`, signs
    /// it with `private_key`, and submits it through the transaction pipeline.
    /// When `private_key` is absent, the returned scaffold and signing message
    /// already contain the fixed-point quoted intent for external signing.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    #[allow(clippy::too_many_arguments)]
    #[expect(
        clippy::too_many_lines,
        reason = "the contract-call workflow keeps prepare, quote, bind, sign, and submit checks in order"
    )]
    pub fn post_contract_call_json(
        &self,
        authority: &iroha_data_model::account::AccountId,
        private_key: Option<&iroha_crypto::PrivateKey>,
        contract_address: Option<&iroha_data_model::smart_contract::ContractAddress>,
        contract_alias: Option<&iroha_data_model::smart_contract::ContractAlias>,
        entrypoint: &str,
        payload: Option<&norito::json::Value>,
        creation_time_ms: Option<u64>,
        fee_payment: &FeePaymentIntent,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/contracts/call");
        let mut body = norito::json::Map::new();
        body.insert("authority".into(), authority.to_string().into());
        if let Some(contract_address) = contract_address {
            body.insert(
                "contract_address".into(),
                norito::json::to_value(contract_address)?,
            );
        }
        if let Some(contract_alias) = contract_alias {
            body.insert(
                "contract_alias".into(),
                norito::json::to_value(contract_alias)?,
            );
        }
        body.insert("entrypoint".into(), entrypoint.into());
        if let Some(payload) = payload {
            body.insert("payload".into(), payload.clone());
        }
        if let Some(creation_time_ms) = creation_time_ms {
            body.insert("creation_time_ms".into(), creation_time_ms.into());
        }
        body.insert("fee_payment".into(), norito::json::to_value(fee_payment)?);
        let payload = norito::json::to_vec(&norito::json::Value::Object(body))?;
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(payload),
        )?;
        let mut response_value =
            Self::parse_json_ok_response(&response, "contract call prepare request")?;
        let scaffold_b64 = response_value
            .get("signed_transaction_b64")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| {
                eyre!("contract call prepare response omitted signed_transaction_b64")
            })?;
        let scaffold_bytes = base64::engine::general_purpose::STANDARD
            .decode(scaffold_b64.as_bytes())
            .wrap_err("decode contract call transaction scaffold")?;
        if base64::engine::general_purpose::STANDARD.encode(&scaffold_bytes) != scaffold_b64 {
            return Err(eyre!(
                "contract call transaction scaffold must use canonical padded base64"
            ));
        }
        let scaffold = SignedTransaction::decode_all_versioned(&scaffold_bytes)
            .wrap_err("decode versioned contract call transaction scaffold")?;
        let mut exact_payload = scaffold.payload().clone();
        if &exact_payload.authority != authority {
            return Err(eyre!(
                "contract call scaffold authority does not match the requested authority"
            ));
        }

        let mut workflow_client = self.clone();
        if let Some(private_key) = private_key {
            let key_pair = KeyPair::from_private_key(private_key.clone())
                .wrap_err("derive contract call signing key pair")?;
            let derived_authority = AccountId::new(key_pair.public_key().clone());
            if &derived_authority != authority {
                return Err(eyre!(
                    "contract call private key does not match the requested authority"
                ));
            }
            workflow_client.key_pair = key_pair;
            workflow_client.account = authority.clone();
        } else if &self.account != authority {
            return Err(eyre!(
                "contract call quote authentication requires the client account to match the requested authority"
            ));
        }

        let quote = workflow_client
            .quote_fees(&exact_payload)
            .wrap_err("quote exact contract call transaction payload")?;
        let recommended_intent = quote.intent;
        apply_fee_quote_intent(&mut exact_payload, recommended_intent.clone())?;

        let response_object = response_value
            .as_object_mut()
            .ok_or_else(|| eyre!("contract call response must be a JSON object"))?;
        if let Some(receipt) = response_object
            .get_mut("operation_receipt")
            .and_then(norito::json::Value::as_object_mut)
        {
            receipt.insert(
                "fee_payment".to_owned(),
                norito::json::to_value(&recommended_intent)?,
            );
        }

        if let Some(private_key) = private_key {
            let signed = TransactionBuilder::from_payload(exact_payload)
                .wrap_err("reconstruct quoted contract call payload")?
                .try_sign(private_key)
                .wrap_err("sign quoted contract call payload")?;
            let tx_hash_hex = hex::encode(signed.hash().as_ref());
            let entrypoint_hash_hex = hex::encode(signed.hash_as_entrypoint().as_ref());
            workflow_client
                .submit_transaction(&signed)
                .wrap_err("submit quoted contract call transaction")?;

            response_object.insert("submitted".to_owned(), true.into());
            response_object.insert("tx_hash_hex".to_owned(), tx_hash_hex.clone().into());
            response_object.insert(
                "entrypoint_hash_hex".to_owned(),
                entrypoint_hash_hex.clone().into(),
            );
            response_object.insert(
                "pipeline_status".to_owned(),
                norito::json::to_value(&PipelineTransactionStatusResponse::new(
                    tx_hash_hex.clone(),
                    iroha_torii_shared::PipelineTransactionStatus {
                        kind: "Queued".to_owned(),
                        block_height: None,
                        rejection_reason: None,
                    },
                    "local".to_owned(),
                    "queue".to_owned(),
                ))?,
            );
            for field in [
                "transaction_scaffold_b64",
                "signed_transaction_b64",
                "signing_message_b64",
            ] {
                response_object.insert(field.to_owned(), norito::json::Value::Null);
            }
            if let Some(receipt) = response_object
                .get_mut("operation_receipt")
                .and_then(norito::json::Value::as_object_mut)
            {
                receipt.insert("status".to_owned(), "submitted".into());
                receipt.insert("tx_hash_hex".to_owned(), tx_hash_hex.into());
                receipt.insert("entrypoint_hash_hex".to_owned(), entrypoint_hash_hex.into());
            }
        } else {
            let scaffold_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
                .wrap_err("generate quoted contract call scaffold key")?;
            let quoted_builder = TransactionBuilder::from_payload(exact_payload)
                .wrap_err("reconstruct quoted contract call scaffold")?;
            let placeholder_signature = Signature::try_new(
                scaffold_key.private_key(),
                &quoted_builder.payload_hash_bytes(),
            )
            .wrap_err("build quoted contract call scaffold signature")?;
            let quoted_scaffold = quoted_builder.build_with_signature(placeholder_signature);
            let scaffold_b64 = base64::engine::general_purpose::STANDARD
                .encode(quoted_scaffold.encode_versioned());
            let signing_message_b64 = base64::engine::general_purpose::STANDARD
                .encode(HashOf::new(quoted_scaffold.payload()).as_ref());
            response_object.insert(
                "entrypoint_hash_hex".to_owned(),
                hex::encode(quoted_scaffold.hash_as_entrypoint().as_ref()).into(),
            );
            response_object.insert(
                "transaction_scaffold_b64".to_owned(),
                scaffold_b64.clone().into(),
            );
            response_object.insert("signed_transaction_b64".to_owned(), scaffold_b64.into());
            response_object.insert("signing_message_b64".to_owned(), signing_message_b64.into());
        }

        Ok(response_value)
    }

    /// POST `/v1/contracts/view` with a JSON body.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn post_contract_view_json(
        &self,
        authority: &iroha_data_model::account::AccountId,
        contract_address: Option<&iroha_data_model::smart_contract::ContractAddress>,
        contract_alias: Option<&iroha_data_model::smart_contract::ContractAlias>,
        entrypoint: &str,
        payload: Option<&norito::json::Value>,
        gas_limit: u64,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/contracts/view");
        let mut body = norito::json::Map::new();
        body.insert("authority".into(), authority.to_string().into());
        if let Some(contract_address) = contract_address {
            body.insert(
                "contract_address".into(),
                norito::json::to_value(contract_address)?,
            );
        }
        if let Some(contract_alias) = contract_alias {
            body.insert(
                "contract_alias".into(),
                norito::json::to_value(contract_alias)?,
            );
        }
        body.insert("entrypoint".into(), entrypoint.into());
        if let Some(payload) = payload {
            body.insert("payload".into(), payload.clone());
        }
        body.insert("gas_limit".into(), gas_limit.into());
        let payload = norito::json::to_vec(&norito::json::Value::Object(body))?;
        let response = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(payload),
        )?;
        Self::parse_json_ok_response(&response, "contract view request")
    }

    /// Convenience: POST `/v1/contracts/aliases/resolve` with a contract alias literal.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails or the request cannot be serialized.
    pub fn post_contract_alias_resolve(
        &self,
        contract_alias: &iroha_data_model::smart_contract::ContractAlias,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/contracts/aliases/resolve");
        let payload = norito::json::to_vec(&norito::json!({
            "contract_alias": contract_alias,
        }))?;
        self.send_account_signed_json(url, payload)
    }

    /// Convenience: POST `/v1/contracts/deployment-state` for the configured
    /// deployment authority and one exact contract alias.
    ///
    /// The response bytes are intentionally left raw so callers can decode a
    /// closed schema and bind every deployment CAS input to one ledger view.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails or the request cannot be serialized.
    pub fn post_contract_deployment_state(
        &self,
        contract_alias: &iroha_data_model::smart_contract::ContractAlias,
    ) -> Result<Response<Vec<u8>>> {
        let url = join_torii_url(&self.torii_url, "v1/contracts/deployment-state");
        let payload = norito::json::to_vec(&norito::json!({
            "authority": (self.account.to_string()),
            "contract_alias": contract_alias,
        }))?;
        self.send_account_signed_json(url, payload)
    }

    /// POST `/v1/subscriptions/plans` with a JSON subscription plan payload.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn create_subscription_plan(
        &self,
        request: &SubscriptionPlanCreateRequest,
    ) -> Result<SubscriptionPlanCreateResponse> {
        let url = join_torii_url(&self.torii_url, "v1/subscriptions/plans");
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode subscription plan create request")?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        let payload = Self::parse_json_ok_response(&resp, "subscription plan create request")?;
        norito::json::from_value(payload)
            .wrap_err("failed to decode subscription plan create response")
    }

    /// GET `/v1/subscriptions/plans` with optional query parameters.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn list_subscription_plans(
        &self,
        params: &SubscriptionPlanListParams,
    ) -> Result<SubscriptionPlanListResponse> {
        let url = join_torii_url(&self.torii_url, "v1/subscriptions/plans");
        let mut req = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        if let Some(provider) = &params.provider {
            req = req.param("provider", provider);
        }
        if let Some(limit) = params.limit {
            req = req.param("limit", &limit);
        }
        if params.offset > 0 {
            req = req.param("offset", &params.offset);
        }
        let resp = self.send_builder(req)?;
        let payload = Self::parse_json_ok_response(&resp, "subscription plan list request")?;
        norito::json::from_value(payload)
            .wrap_err("failed to decode subscription plan list response")
    }

    /// POST `/v1/subscriptions` with a subscription creation payload.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn create_subscription(
        &self,
        request: &SubscriptionCreateRequest,
    ) -> Result<SubscriptionCreateResponse> {
        let url = join_torii_url(&self.torii_url, "v1/subscriptions");
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode subscription create request")?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        let payload = Self::parse_json_ok_response(&resp, "subscription create request")?;
        norito::json::from_value(payload).wrap_err("failed to decode subscription create response")
    }

    /// GET `/v1/subscriptions` with optional query parameters.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn list_subscriptions(
        &self,
        params: &SubscriptionListParams,
    ) -> Result<SubscriptionListResponse> {
        let url = join_torii_url(&self.torii_url, "v1/subscriptions");
        let mut req = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        if let Some(owner) = &params.owned_by {
            req = req.param("owned_by", owner);
        }
        if let Some(provider) = &params.provider {
            req = req.param("provider", provider);
        }
        if let Some(status) = &params.status {
            req = req.param("status", status);
        }
        if let Some(limit) = params.limit {
            req = req.param("limit", &limit);
        }
        if params.offset > 0 {
            req = req.param("offset", &params.offset);
        }
        let resp = self.send_builder(req)?;
        let payload = Self::parse_json_ok_response(&resp, "subscription list request")?;
        norito::json::from_value(payload).wrap_err("failed to decode subscription list response")
    }

    /// GET `/v1/subscriptions/{subscription_id}`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn get_subscription(&self, subscription_id: &NftId) -> Result<SubscriptionGetResponse> {
        let path = format!("v1/subscriptions/{subscription_id}");
        let url = join_torii_url(&self.torii_url, &path);
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        let payload = Self::parse_json_ok_response(&resp, "subscription get request")?;
        norito::json::from_value(payload).wrap_err("failed to decode subscription get response")
    }

    /// POST `/v1/subscriptions/{subscription_id}/pause`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn pause_subscription(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        self.post_subscription_action(subscription_id, "pause", request)
            .wrap_err("pause subscription request failed")
    }

    /// POST `/v1/subscriptions/{subscription_id}/resume`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn resume_subscription(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        self.post_subscription_action(subscription_id, "resume", request)
            .wrap_err("resume subscription request failed")
    }

    /// POST `/v1/subscriptions/{subscription_id}/cancel`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn cancel_subscription(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        self.post_subscription_action(subscription_id, "cancel", request)
            .wrap_err("cancel subscription request failed")
    }

    /// POST `/v1/subscriptions/{subscription_id}/keep`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn keep_subscription(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        self.post_subscription_action(subscription_id, "keep", request)
            .wrap_err("keep subscription request failed")
    }

    /// POST `/v1/subscriptions/{subscription_id}/charge-now`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn charge_subscription_now(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        self.post_subscription_action(subscription_id, "charge-now", request)
            .wrap_err("charge subscription request failed")
    }

    /// POST `/v1/subscriptions/{subscription_id}/usage`.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn record_subscription_usage(
        &self,
        subscription_id: &NftId,
        request: &SubscriptionUsageRequest,
    ) -> Result<SubscriptionActionResponse> {
        let path = format!("v1/subscriptions/{subscription_id}/usage");
        let url = join_torii_url(&self.torii_url, &path);
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode subscription usage request")?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        let payload = Self::parse_json_ok_response(&resp, "subscription usage request")?;
        norito::json::from_value(payload).wrap_err("failed to decode subscription usage response")
    }

    fn post_subscription_action(
        &self,
        subscription_id: &NftId,
        action: &str,
        request: &SubscriptionActionRequest,
    ) -> Result<SubscriptionActionResponse> {
        let path = format!("v1/subscriptions/{subscription_id}/{action}");
        let url = join_torii_url(&self.torii_url, &path);
        let body = norito::json::to_vec(request)
            .wrap_err("failed to encode subscription action request")?;
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .header("Accept", APPLICATION_JSON)
                .body(body),
        )?;
        let payload = Self::parse_json_ok_response(&resp, "subscription action request")?;
        norito::json::from_value(payload).wrap_err("failed to decode subscription action response")
    }

    /// GET `/v1/runtime/abi/active`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_runtime_abi_active_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/runtime/abi/active");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get runtime ABI active")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// POST `/v1/contracts/call/simulate` with a JSON body.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    #[allow(clippy::too_many_arguments)]
    pub fn post_contract_call_simulate_json(
        &self,
        authority: &iroha_data_model::account::AccountId,
        contract_address: Option<&iroha_data_model::smart_contract::ContractAddress>,
        contract_alias: Option<&iroha_data_model::smart_contract::ContractAlias>,
        entrypoint: &str,
        payload: Option<&norito::json::Value>,
        gas_limit: u64,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/contracts/call/simulate");
        let mut body = norito::json::Map::new();
        body.insert("authority".into(), authority.to_string().into());
        if let Some(contract_address) = contract_address {
            body.insert(
                "contract_address".into(),
                norito::json::to_value(contract_address)?,
            );
        }
        if let Some(contract_alias) = contract_alias {
            body.insert(
                "contract_alias".into(),
                norito::json::to_value(contract_alias)?,
            );
        }
        body.insert("entrypoint".into(), entrypoint.into());
        if let Some(payload) = payload {
            body.insert("payload".into(), payload.clone());
        }
        body.insert("gas_limit".into(), gas_limit.into());
        let body = norito::json::to_vec(&norito::json::Value::from(body))?;
        let resp = self.send_json_post_url_direct(url, body)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to simulate contract call")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// GET `/v1/runtime/abi/hash`
    /// Returns `{ policy: "V1", abi_hash_hex: "<64-hex>" }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_runtime_abi_hash_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/runtime/abi/hash");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get runtime ABI hash")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// GET `/v1/node/capabilities`
    /// Returns `{ abi_version: n, data_model_version: n, signed_transaction_schema_hash_hex: "...", crypto: { ... } }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    fn get_node_capabilities_json_for_compatibility(&self) -> Result<Option<norito::json::Value>> {
        let url = join_torii_url(&self.torii_url, "v1/node/capabilities");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("unknown");
            warn!(
                "node capabilities probe was rate-limited (retry-after: {retry_after}); deferring compatibility check"
            );
            return Ok(None);
        }
        if resp.status().is_server_error() {
            warn!(
                "node capabilities probe returned transient server error status={}; deferring compatibility check",
                resp.status()
            );
            return Ok(None);
        }
        if resp.status() == StatusCode::NOT_FOUND {
            warn!("node capabilities probe returned 404; deferring compatibility check");
            return Ok(None);
        }
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get node capabilities")?;
        Ok(Some(
            norito::json::from_slice(resp.body())
                .wrap_err("failed to decode node capabilities JSON")?,
        ))
    }

    /// GET `/v1/node/capabilities`
    /// Returns `{ abi_version: n, data_model_version: n, signed_transaction_schema_hash_hex: "...", crypto: { ... } }`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_node_capabilities_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/node/capabilities");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get node capabilities")?;
        norito::json::from_slice(resp.body()).wrap_err("failed to decode node capabilities JSON")
    }

    /// GET `/v1/privacy/capabilities`.
    ///
    /// Returns the authoritative committed privacy capability snapshot as
    /// validated canonical JSON. Static SDK catalogs are not consulted.
    ///
    /// # Errors
    ///
    /// Returns an error for a failed request, non-OK status, non-JSON media
    /// type, oversized response, unknown or malformed field, noncanonical
    /// protocol ordering, or any invalid profile/activation binding.
    pub fn get_privacy_capabilities_json(&self) -> Result<norito::json::Value> {
        let resp = self.send_get_path(
            "v1/privacy/capabilities",
            APPLICATION_JSON,
            Some(PRIVACY_CAPABILITIES_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get privacy capabilities")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "privacy capabilities")?;
        let snapshot: PrivacyCapabilitySnapshotV1 = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode typed privacy capabilities JSON")?;
        snapshot
            .validate()
            .map_err(|error| eyre!("node returned invalid privacy capabilities: {error}"))?;
        norito::json::to_value(&snapshot)
            .wrap_err("failed to render validated privacy capabilities JSON")
    }

    /// GET `/v1/privacy/capabilities`.
    ///
    /// Returns the authoritative committed privacy capability snapshot as one
    /// canonical typed Norito payload.
    ///
    /// # Errors
    ///
    /// Returns an error for a failed request, non-OK status, non-Norito media
    /// type, oversized response, noncanonical or malformed encoding, or any
    /// invalid profile/activation binding.
    pub fn get_privacy_capabilities(&self) -> Result<PrivacyCapabilitySnapshotV1> {
        let resp = self.send_get_path(
            "v1/privacy/capabilities",
            APPLICATION_NORITO,
            Some(PRIVACY_CAPABILITIES_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get privacy capabilities")?;
        Self::require_response_media_type(
            &resp,
            ResponseMediaType::Norito,
            "privacy capabilities",
        )?;
        let snapshot: PrivacyCapabilitySnapshotV1 = norito::decode_from_bytes(resp.body())
            .wrap_err("failed to decode privacy capabilities")?;
        if !norito::to_bytes(&snapshot)
            .is_ok_and(|canonical| canonical.as_slice() == resp.body().as_slice())
        {
            return Err(eyre!(
                "privacy capabilities response is not one canonical Norito payload"
            ));
        }
        snapshot
            .validate()
            .map_err(|error| eyre!("node returned invalid privacy capabilities: {error}"))?;
        Ok(snapshot)
    }

    /// GET `/v1/sccp/capabilities`.
    /// Returns the public SCCP capability snapshot as JSON.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sccp_capabilities_json(&self) -> Result<norito::json::Value> {
        let resp = self.send_get_path(
            "v1/sccp/capabilities",
            APPLICATION_JSON,
            Some(SCCP_CAPABILITIES_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP capabilities")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "SCCP capabilities")?;
        let capabilities: SccpCapabilities = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode typed SCCP capabilities JSON")?;
        validate_sccp_capabilities(&capabilities)
            .wrap_err("node returned invalid SCCP capabilities")?;
        norito::json::to_value(&capabilities)
            .wrap_err("failed to render validated SCCP capabilities JSON")
    }

    /// GET `/v1/sccp/capabilities`.
    /// Returns the public SCCP capability snapshot as a typed Norito payload.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or the Norito payload
    /// cannot be decoded into the typed SCCP capability structure.
    pub fn get_sccp_capabilities(&self) -> Result<SccpCapabilities> {
        let resp = self.send_get_path(
            "v1/sccp/capabilities",
            APPLICATION_NORITO,
            Some(SCCP_CAPABILITIES_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP capabilities")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Norito, "SCCP capabilities")?;
        let capabilities: SccpCapabilities = norito::decode_from_bytes(resp.body())
            .wrap_err("failed to decode SCCP capabilities")?;
        if !norito::to_bytes(&capabilities)
            .is_ok_and(|canonical| canonical.as_slice() == resp.body().as_slice())
        {
            return Err(eyre!(
                "SCCP capabilities response is not one canonical Norito payload"
            ));
        }
        validate_sccp_capabilities(&capabilities)
            .wrap_err("node returned invalid SCCP capabilities")?;
        Ok(capabilities)
    }

    /// GET `/v1/sccp/registry`.
    /// Returns the authoritative typed SCCP registry as JSON.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_sccp_registry_json(&self) -> Result<norito::json::Value> {
        let resp = self.send_get_path(
            "v1/sccp/registry",
            APPLICATION_JSON,
            Some(SCCP_JSON_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP registry")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "SCCP registry")?;
        let registry: iroha_data_model::bridge::SccpRegistryV1 =
            norito::json::from_slice(resp.body())
                .wrap_err("failed to decode typed SCCP registry JSON")?;
        registry
            .validate()
            .map_err(|error| eyre!("node returned an invalid SCCP registry: {error}"))?;
        validate_taira_only_sccp_registry(&registry)?;
        norito::json::to_value(&registry).wrap_err("failed to render validated SCCP registry JSON")
    }

    /// GET `/v1/sccp/registry`.
    /// Returns the authoritative typed SCCP registry as a Norito payload.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or the Norito payload
    /// cannot be decoded and validated as the closed first-release registry.
    pub fn get_sccp_registry(&self) -> Result<iroha_data_model::bridge::SccpRegistryV1> {
        let resp = self.send_get_path(
            "v1/sccp/registry",
            APPLICATION_NORITO,
            Some(SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP registry")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Norito, "SCCP registry")?;
        let registry: iroha_data_model::bridge::SccpRegistryV1 =
            norito::decode_from_bytes(resp.body()).wrap_err("failed to decode SCCP registry")?;
        if !norito::to_bytes(&registry)
            .is_ok_and(|canonical| canonical.as_slice() == resp.body().as_slice())
        {
            return Err(eyre!(
                "SCCP registry response is not one canonical Norito payload"
            ));
        }
        registry
            .validate()
            .map_err(|error| eyre!("node returned an invalid SCCP registry: {error}"))?;
        validate_taira_only_sccp_registry(&registry)?;
        Ok(registry)
    }

    /// GET `/v1/sccp/messages/recent` using Torii's default history window.
    /// Returns exact outbound message contexts as JSON.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn get_sccp_recent_messages_json(&self) -> Result<norito::json::Value> {
        self.get_sccp_recent_messages_json_with_query(SccpRecentMessagesQuery::default())
    }

    /// GET `/v1/sccp/messages/recent` with an explicit history window.
    /// Returns exact outbound message contexts as JSON.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON decoding fails.
    pub fn get_sccp_recent_messages_json_with_query(
        &self,
        query: SccpRecentMessagesQuery,
    ) -> Result<norito::json::Value> {
        let mut url = join_torii_url(&self.torii_url, "v1/sccp/messages/recent");
        query.apply_to_url(&mut url)?;
        let resp =
            self.send_get_url(url, APPLICATION_JSON, Some(SCCP_RECENT_RESPONSE_MAX_BYTES))?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get recent SCCP messages")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "recent SCCP messages")?;
        let messages: SccpRecentMessages = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode typed recent SCCP messages JSON")?;
        validate_sccp_recent_messages(&messages)
            .wrap_err("node returned an invalid recent SCCP message snapshot")?;
        norito::json::to_value(&messages)
            .wrap_err("failed to render validated recent SCCP messages JSON")
    }

    /// GET `/v1/sccp/messages/recent` using Torii's default history window.
    /// Returns a typed exact-context snapshot.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or Norito decoding fails.
    pub fn get_sccp_recent_messages(&self) -> Result<SccpRecentMessages> {
        self.get_sccp_recent_messages_with_query(SccpRecentMessagesQuery::default())
    }

    /// GET `/v1/sccp/messages/recent` with an explicit history window.
    /// Returns a typed exact-context snapshot.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or Norito decoding fails.
    pub fn get_sccp_recent_messages_with_query(
        &self,
        query: SccpRecentMessagesQuery,
    ) -> Result<SccpRecentMessages> {
        let mut url = join_torii_url(&self.torii_url, "v1/sccp/messages/recent");
        query.apply_to_url(&mut url)?;
        let resp = self.send_get_url(
            url,
            APPLICATION_NORITO,
            Some(SCCP_RECENT_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get recent SCCP messages")?;
        Self::require_response_media_type(
            &resp,
            ResponseMediaType::Norito,
            "recent SCCP messages",
        )?;
        let messages: SccpRecentMessages = norito::decode_from_bytes(resp.body())
            .wrap_err("failed to decode recent SCCP message snapshot")?;
        if !norito::to_bytes(&messages)
            .is_ok_and(|canonical| canonical.as_slice() == resp.body().as_slice())
        {
            return Err(eyre!(
                "recent SCCP messages response is not one canonical Norito payload"
            ));
        }
        validate_sccp_recent_messages(&messages)
            .wrap_err("node returned an invalid recent SCCP message snapshot")?;
        Ok(messages)
    }

    /// GET `/v1/sccp/proofs/message/{message_id}`.
    /// Returns one finalized SCCP message bundle as JSON.
    ///
    /// # Errors
    /// Returns an error for a malformed or zero message id, transport failure,
    /// non-OK response, or malformed JSON.
    pub fn get_sccp_message_bundle_json(
        &self,
        message_id_hex: &str,
    ) -> Result<norito::json::Value> {
        let message_id_hex = normalize_message_id_hex(message_id_hex)?;
        let expected = decode_exact_nonzero_sccp_hex32(&message_id_hex, "message id")?;
        let path = format!("v1/sccp/proofs/message/{message_id_hex}");
        let resp =
            self.send_get_path(&path, APPLICATION_JSON, Some(SCCP_JSON_RESPONSE_MAX_BYTES))?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP message bundle")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "SCCP message bundle")?;
        let bundle: iroha_sccp::TairaSccpMessageProofV1 = norito::json::from_slice(resp.body())
            .wrap_err("failed to decode typed SCCP message bundle JSON")?;
        validate_sccp_message_bundle_for_request(&bundle, expected)?;
        norito::json::to_value(&bundle)
            .wrap_err("failed to render validated SCCP message bundle JSON")
    }

    /// GET `/v1/sccp/proofs/message/{message_id}`.
    /// Returns one canonical finalized SCCP message bundle.
    ///
    /// # Errors
    /// Returns an error for a malformed or zero message id, transport failure,
    /// non-OK response, or a noncanonical/mismatched bundle.
    pub fn get_sccp_message_bundle(
        &self,
        message_id_hex: &str,
    ) -> Result<iroha_sccp::TairaSccpMessageProofV1> {
        let message_id_hex = normalize_message_id_hex(message_id_hex)?;
        let expected = decode_exact_nonzero_sccp_hex32(&message_id_hex, "message id")?;
        let path = format!("v1/sccp/proofs/message/{message_id_hex}");
        let resp = self.send_get_path(
            &path,
            APPLICATION_NORITO,
            Some(SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get SCCP message bundle")?;
        Self::require_response_media_type(&resp, ResponseMediaType::Norito, "SCCP message bundle")?;
        let bundle = iroha_sccp::decode_taira_sccp_message_proof(resp.body())
            .ok_or_else(|| eyre!("node returned a noncanonical SCCP message bundle"))?;
        validate_sccp_message_bundle_for_request(&bundle, expected)?;
        Ok(bundle)
    }

    /// GET /v1/sccp/proof-requests/{message_id}.
    /// Returns the state-derived Groth16 prover request as JSON.
    ///
    /// # Errors
    /// Returns an error for a malformed or zero message id, transport failure,
    /// non-OK response, or malformed JSON.
    pub fn get_sccp_groth16_proof_request_json(
        &self,
        message_id_hex: &str,
    ) -> Result<norito::json::Value> {
        let message_id_hex = normalize_message_id_hex(message_id_hex)?;
        let expected = decode_exact_nonzero_sccp_hex32(&message_id_hex, "message id")?;
        let path = format!("v1/sccp/proof-requests/{message_id_hex}");
        let resp =
            self.send_get_path(&path, APPLICATION_JSON, Some(SCCP_JSON_RESPONSE_MAX_BYTES))?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to get SCCP Groth16 proof request",
        )?;
        Self::require_response_media_type(
            &resp,
            ResponseMediaType::Json,
            "SCCP Groth16 proof request",
        )?;
        let request: iroha_sccp::SccpGroth16Bn254ProofRequestV1 =
            norito::json::from_slice(resp.body())
                .wrap_err("failed to decode typed SCCP Groth16 proof request JSON")?;
        validate_sccp_proof_request_for_message(&request, expected)?;
        norito::json::to_value(&request)
            .wrap_err("failed to render validated SCCP Groth16 proof request JSON")
    }

    /// GET /v1/sccp/proof-requests/{message_id}.
    /// Returns the canonical, self-consistent, state-derived Groth16 request.
    ///
    /// # Errors
    /// Returns an error for a malformed or zero message id, transport failure,
    /// non-OK response, or a noncanonical/mismatched request.
    pub fn get_sccp_groth16_proof_request(
        &self,
        message_id_hex: &str,
    ) -> Result<iroha_sccp::SccpGroth16Bn254ProofRequestV1> {
        let message_id_hex = normalize_message_id_hex(message_id_hex)?;
        let expected = decode_exact_nonzero_sccp_hex32(&message_id_hex, "message id")?;
        let path = format!("v1/sccp/proof-requests/{message_id_hex}");
        let resp = self.send_get_path(
            &path,
            APPLICATION_NORITO,
            Some(SCCP_DESTINATION_NORITO_RESPONSE_MAX_BYTES),
        )?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to get SCCP Groth16 proof request",
        )?;
        Self::require_response_media_type(
            &resp,
            ResponseMediaType::Norito,
            "SCCP Groth16 proof request",
        )?;
        let request = iroha_sccp::decode_canonical_sccp_groth16_bn254_proof_request_v1(resp.body())
            .ok_or_else(|| eyre!("node returned a noncanonical SCCP Groth16 proof request"))?;
        validate_sccp_proof_request_for_message(&request, expected)?;
        Ok(request)
    }

    /// POST /v1/bridge/proofs/submit.
    /// Preflights and submits one canonical, pairing-verified destination artifact.
    ///
    /// # Errors
    /// Returns an error if the artifact or detached signature is noncanonical,
    /// the HTTP request fails, the response is non-OK, or the response and
    /// signable transaction payload do not match the requested proof.
    pub fn post_sccp_destination_proof(
        &self,
        request: &SccpDestinationProofSubmitRequest,
    ) -> Result<SccpBridgeSubmitResponse> {
        validate_sccp_taira_client_chain(&self.chain)?;
        let expectation = preflight_sccp_destination_submit(request)?;
        let expected_route_configuration_hash =
            resolve_sccp_expected_route_configuration_hash(&expectation, None)?;
        let expected_submitted_tx_hash = match (
            request.transaction_payload_b64.as_deref(),
            request.signature_b64.as_deref(),
        ) {
            (Some(payload), Some(signature)) => Some(preflight_sccp_direct_transaction(
                payload,
                signature,
                &expectation,
                Some(expected_route_configuration_hash),
                &self.chain,
            )?),
            (None, None) => None,
            _ => unreachable!("preflight rejected a mixed SCCP signing state"),
        };
        let url = join_torii_url(&self.torii_url, "v1/bridge/proofs/submit");
        let body = norito::json::to_vec(request)?;
        let resp = self.send_json_post_url(url, body, Some(SCCP_JSON_RESPONSE_MAX_BYTES))?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to submit SCCP destination proof",
        )?;
        Self::require_response_media_type(
            &resp,
            ResponseMediaType::Json,
            "SCCP destination-proof",
        )?;
        let response = norito::json::from_slice(resp.body())
            .map_err(|error| eyre!("failed to decode SCCP destination-proof response: {error}"))?;
        decode_sccp_bridge_submit_response(
            response,
            &expectation,
            expected_route_configuration_hash,
            &self.chain,
            expected_submitted_tx_hash,
        )
    }

    /// POST /v1/bridge/messages.
    /// Preflights and submits one canonical protocol-native inbound proof.
    ///
    /// # Errors
    /// Returns an error if the proof or detached signature is noncanonical,
    /// the HTTP request fails, the response is non-OK, or the response and
    /// signable transaction payload do not match the requested proof.
    pub fn post_sccp_native_message(
        &self,
        request: &SccpNativeMessageSubmitRequest,
    ) -> Result<SccpBridgeSubmitResponse> {
        validate_sccp_taira_client_chain(&self.chain)?;
        let expectation = preflight_sccp_native_submit(request)?;
        let direct_submit = match (
            request.transaction_payload_b64.as_deref(),
            request.signature_b64.as_deref(),
        ) {
            (Some(payload), Some(signature)) => {
                // Reject every payload/signature error that does not depend on governance before
                // issuing the registry request.
                preflight_sccp_direct_transaction(
                    payload,
                    signature,
                    &expectation,
                    None,
                    &self.chain,
                )?;
                Some((payload, signature))
            }
            (None, None) => None,
            _ => unreachable!("preflight rejected a mixed SCCP signing state"),
        };
        // The native proof authenticates an emitter and exact governed route.
        // Resolve and fully verify it against the authoritative typed
        // registry before asking Torii to construct a value-moving transaction.
        let registry = self.get_sccp_registry()?;
        let expected_route_configuration_hash =
            resolve_sccp_expected_route_configuration_hash(&expectation, Some(&registry))?;
        let expected_submitted_tx_hash = direct_submit
            .map(|(payload, signature)| {
                preflight_sccp_direct_transaction(
                    payload,
                    signature,
                    &expectation,
                    Some(expected_route_configuration_hash),
                    &self.chain,
                )
            })
            .transpose()?;
        let url = join_torii_url(&self.torii_url, "v1/bridge/messages");
        let body = norito::json::to_vec(request)?;
        let resp = self.send_json_post_url(url, body, Some(SCCP_JSON_RESPONSE_MAX_BYTES))?;
        require_http_status_brief(
            &resp,
            StatusCode::OK,
            "Failed to submit SCCP native message",
        )?;
        Self::require_response_media_type(&resp, ResponseMediaType::Json, "SCCP native-message")?;
        let response = norito::json::from_slice(resp.body())
            .map_err(|error| eyre!("failed to decode SCCP native-message response: {error}"))?;
        decode_sccp_bridge_submit_response(
            response,
            &expectation,
            expected_route_configuration_hash,
            &self.chain,
            expected_submitted_tx_hash,
        )
    }
    /// GET `/v1/runtime/metrics`
    /// Returns a JSON summary of runtime metrics (ABI count and upgrade events counters).
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_runtime_metrics_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/runtime/metrics");
        let resp = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get runtime metrics")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// GET `/v1/runtime/upgrades`
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_runtime_upgrades_json(&self) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/runtime/upgrades");
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to get runtime upgrades")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// GET `/v1/accounts/{account_id}` — canonical account materialization read.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, the response is not
    /// typed JSON, or JSON deserialization fails.
    pub fn get_account_read(&self, account_id: &AccountId) -> Result<AccountReadResponse> {
        let path = format!("v1/accounts/{account_id}");
        let url = join_torii_url(&self.torii_url, &path);
        let resp = self.send_get_url(url, APPLICATION_JSON, None)?;
        Self::parse_typed_json_ok_response(&resp, "account get request")
    }

    /// GET `/v1/accounts/{uaid}/portfolio` — aggregated holdings for a UAID.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_uaid_portfolio(&self, uaid: &str) -> Result<UaidPortfolioResponse> {
        self.get_uaid_portfolio_with_query(uaid, None)
    }

    /// GET `/v1/accounts/{uaid}/portfolio` — aggregated holdings for a UAID with query parameters.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_uaid_portfolio_with_query(
        &self,
        uaid: &str,
        query: Option<UaidPortfolioQuery>,
    ) -> Result<UaidPortfolioResponse> {
        let canonical = canonicalize_uaid_literal(uaid, "get_uaid_portfolio.uaid")?;
        let path = format!("v1/accounts/{canonical}/portfolio");
        let url = join_torii_url(&self.torii_url, &path);
        let builder = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        let builder = if let Some(options) = query {
            options.apply(builder)?
        } else {
            builder
        };
        let resp = self.send_builder(builder)?;
        let payload = Self::parse_json_ok_response(&resp, "uaid portfolio request")?;
        UaidPortfolioResponse::from_value(payload)
    }

    /// GET `/v1/space-directory/uaids/{uaid}` — dataspace bindings for a UAID.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_uaid_bindings(&self, uaid: &str) -> Result<UaidBindingsResponse> {
        self.get_uaid_bindings_with_query(uaid, None)
    }

    /// GET `/v1/space-directory/uaids/{uaid}` — dataspace bindings with query parameters.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_uaid_bindings_with_query(
        &self,
        uaid: &str,
        query: Option<UaidBindingsQuery>,
    ) -> Result<UaidBindingsResponse> {
        let canonical = canonicalize_uaid_literal(uaid, "get_uaid_bindings_with_query.uaid")?;
        let path = format!("v1/space-directory/uaids/{canonical}");
        let url = join_torii_url(&self.torii_url, &path);
        let builder = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        let builder = if let Some(options) = query {
            options.apply(builder)
        } else {
            builder
        };
        let resp = self.send_builder(builder)?;
        let payload = Self::parse_json_ok_response(&resp, "uaid bindings request")?;
        UaidBindingsResponse::from_value(payload)
    }

    /// GET `/v1/space-directory/uaids/{uaid}/manifests` — capability manifests bound to a UAID.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_uaid_manifests(
        &self,
        uaid: &str,
        query: Option<UaidManifestQuery>,
    ) -> Result<UaidManifestsResponse> {
        let canonical = canonicalize_uaid_literal(uaid, "get_uaid_manifests.uaid")?;
        let path = format!("v1/space-directory/uaids/{canonical}/manifests");
        let url = join_torii_url(&self.torii_url, &path);
        let builder = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        let builder = if let Some(options) = query {
            options.apply(builder)
        } else {
            builder
        };
        let resp = self.send_builder(builder)?;
        let payload = Self::parse_json_ok_response(&resp, "uaid manifests request")?;
        UaidManifestsResponse::from_value(payload)
    }

    /// GET `/v1/explorer/accounts/{account_id}/qr` — share-ready QR metadata.
    ///
    /// # Errors
    /// Returns an error if the account id fails validation, the HTTP request fails,
    /// the response is non-OK, or JSON deserialization fails.
    pub fn get_explorer_account_qr(&self, account_id: &str) -> Result<ExplorerAccountQrSnapshot> {
        let trimmed = account_id.trim();
        if trimmed.is_empty() {
            return Err(eyre!(
                "get_explorer_account_qr.account_id must not be empty or whitespace"
            ));
        }
        let path = format!("v1/explorer/accounts/{trimmed}/qr");
        let url = join_torii_url(&self.torii_url, &path);
        let builder = self
            .default_request(HttpMethod::GET, url)
            .header("Accept", APPLICATION_JSON);
        let resp = self.send_builder(builder)?;
        let payload = Self::parse_json_ok_response(&resp, "explorer account qr request")?;
        ExplorerAccountQrSnapshot::from_value(payload)
    }

    /// POST `/v1/runtime/upgrades/propose` with a JSON DTO body (manifest).
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn post_runtime_propose_upgrade_json(
        &self,
        value: &norito::json::Value,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/runtime/upgrades/propose");
        let body = norito::json::to_vec(value)?;
        let resp = self
            .default_request(HttpMethod::POST, url)
            .header("Content-Type", APPLICATION_JSON)
            .body(body)
            .build()?
            .send()?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to propose runtime upgrade")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// POST `/v1/runtime/upgrades/activate/:id` (id hex in path)
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn post_runtime_activate_upgrade_json(&self, id_hex: &str) -> Result<norito::json::Value> {
        let path = format!("v1/runtime/upgrades/activate/{id_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .body(Vec::new()),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to activate runtime upgrade")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// POST `/v1/runtime/upgrades/cancel/:id` (id hex in path)
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn post_runtime_cancel_upgrade_json(&self, id_hex: &str) -> Result<norito::json::Value> {
        let path = format!("v1/runtime/upgrades/cancel/{id_hex}");
        let url = join_torii_url(&self.torii_url, &path);
        let resp = self.send_builder(
            self.default_request(HttpMethod::POST, url)
                .header("Content-Type", APPLICATION_JSON)
                .body(Vec::new()),
        )?;
        require_http_status_brief(&resp, StatusCode::OK, "Failed to cancel runtime upgrade")?;
        Ok(norito::json::from_slice(resp.body())?)
    }

    /// List attachments via `/v1/zk/attachments`. Returns JSON array of metadata objects.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_attachments_list(&self) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::GET, "v1/zk/attachments")?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to list attachments")
    }

    /// List proof records via `/v1/zk/proofs` with optional filters.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_proofs_list_filtered(
        &self,
        filter: &ZkProofsFilter,
    ) -> Result<norito::json::Value> {
        validate_zk_proofs_filter(filter)?;
        let url = join_torii_url(&self.torii_url, "v1/zk/proofs");
        let mut req = self.default_request(HttpMethod::GET, url);
        req = filter.apply(req);
        let response = self.send_builder(req)?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to list proofs")
    }

    /// Count proof records via `/v1/zk/proofs/count` with optional filters.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or the JSON body is malformed.
    pub fn get_zk_proofs_count(&self, filter: &ZkProofsFilter) -> Result<u64> {
        validate_zk_proofs_filter(filter)?;
        let url = join_torii_url(&self.torii_url, "v1/zk/proofs/count");
        let mut req = self.default_request(HttpMethod::GET, url);
        req = filter.apply(req);
        let response = self.send_builder(req)?;
        require_http_status(&response, StatusCode::OK, "Failed to count proofs")?;
        let v: norito::json::Value = norito::json::from_slice(response.body())?;
        v.get("count")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre!("invalid count response"))
    }

    /// Fetch a single proof record via `/v1/zk/proof/{backend}/{hash}`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_proof_json(&self, backend: &str, hash_hex: &str) -> Result<norito::json::Value> {
        let backend = require_verifier_backend_registry_label_v1(backend, "zk proof backend")?;
        let hash_hex = normalize_hex32_lower(hash_hex, "zk proof hash")?;
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            "v1/zk/proof",
            &[backend, hash_hex.as_str()],
        );
        let response = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to fetch proof")
    }

    /// Inspect proof retention configuration and live counters via `/v1/proofs/retention`.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_proof_retention_status(&self) -> Result<iroha_torii_shared::ProofRetentionStatus> {
        let url = join_torii_url(
            &self.torii_url,
            iroha_torii_shared::uri::PROOF_RETENTION_STATUS.trim_start_matches('/'),
        );
        let response = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        require_http_status(
            &response,
            StatusCode::OK,
            "Failed to fetch proof retention status",
        )?;
        Ok(norito::json::from_slice(response.body())?)
    }

    /// List prover reports via `/v1/zk/prover/reports` with optional server-side filters.
    /// If a filter field is `None`, it is omitted.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_prover_reports_list_filtered(
        &self,
        filter: &ZkProverReportsFilter,
    ) -> Result<norito::json::Value> {
        let url = join_torii_url(&self.torii_url, "v1/zk/prover/reports");
        let mut req = self.default_request(HttpMethod::GET, url);
        req = filter.apply(req);
        let response = self.send_builder(req)?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to list prover reports")
    }

    /// Get count of prover reports via `/v1/zk/prover/reports/count` with optional filters.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON parse fails.
    pub fn get_zk_prover_reports_count(&self, filter: &ZkProverReportsFilter) -> Result<u64> {
        let url = join_torii_url(&self.torii_url, "v1/zk/prover/reports/count");
        let mut req = self.default_request(HttpMethod::GET, url);
        req = filter.apply(req);
        let response = self.send_builder(req)?;
        require_http_status(
            &response,
            StatusCode::OK,
            "Failed to get prover reports count",
        )?;
        let v: norito::json::Value = norito::json::from_slice(response.body())?;
        v.get("count")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre!("invalid count response"))
    }

    /// Fetch attachment bytes by id via `/v1/zk/attachments/{id}`.
    /// Returns the raw bytes and optional content-type.
    /// # Errors
    /// Returns an error if the HTTP request fails or the response is non-OK.
    pub fn get_zk_attachment_raw(&self, id: &str) -> Result<(Vec<u8>, Option<String>)> {
        let response = self.send_path(HttpMethod::GET, &format!("v1/zk/attachments/{id}"))?;
        require_http_status(&response, StatusCode::OK, "Failed to fetch attachment")?;
        let ct = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok().map(str::to_owned));
        Ok((response.body().clone(), ct))
    }

    /// Delete attachment by id via `/v1/zk/attachments/{id}`.
    /// # Errors
    /// Returns an error if the HTTP request fails or the response is not `204 No Content`.
    pub fn delete_zk_attachment(&self, id: &str) -> Result<()> {
        let response = self.send_path(HttpMethod::DELETE, &format!("v1/zk/attachments/{id}"))?;
        require_http_status(
            &response,
            StatusCode::NO_CONTENT,
            "Failed to delete attachment",
        )
    }

    /// List prover reports via `/v1/zk/prover/reports`. Returns a JSON array of reports.
    /// This is a non‑consensus, app‑facing helper.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_prover_reports_list(&self) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::GET, "v1/zk/prover/reports")?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to list prover reports")
    }

    /// Fetch a single prover report JSON by id via `/v1/zk/prover/reports/{id}`.
    /// Returns a JSON object describing the report.
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_prover_report_json(&self, id: &str) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::GET, &format!("v1/zk/prover/reports/{id}"))?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to get prover report")
    }

    /// Delete a prover report by id via `/v1/zk/prover/reports/{id}`.
    /// # Errors
    /// Returns an error if the HTTP request fails or the response is not `204 No Content`.
    pub fn delete_zk_prover_report(&self, id: &str) -> Result<()> {
        let response = self.send_path(HttpMethod::DELETE, &format!("v1/zk/prover/reports/{id}"))?;
        require_http_status(
            &response,
            StatusCode::NO_CONTENT,
            "Failed to delete prover report",
        )
    }

    /// Bulk delete prover reports via `/v1/zk/prover/reports` with filters.
    /// Returns the number of deleted reports.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON parse fails.
    pub fn delete_zk_prover_reports_filtered(&self, filter: &ZkProverReportsFilter) -> Result<u64> {
        let url = join_torii_url(&self.torii_url, "v1/zk/prover/reports");
        let mut req = self.default_request(HttpMethod::DELETE, url);
        req = filter.apply(req);
        let response = self.send_builder(req)?;
        require_http_status(
            &response,
            StatusCode::OK,
            "Failed to bulk delete prover reports",
        )?;
        let v: norito::json::Value = norito::json::from_slice(response.body())?;
        v.get("deleted")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre!("invalid delete response"))
    }

    /// Prepare a verifying-key registration transaction for local signing.
    ///
    /// The request must not contain a private key. The returned canonical
    /// payload can be signed locally and submitted through the ordinary signed
    /// transaction endpoint.
    ///
    /// # Errors
    /// Returns an error if the request is malformed, the HTTP request fails,
    /// or Torii returns an invalid or request-mismatched draft.
    pub fn post_zk_vk_register(&self, value: &norito::json::Value) -> Result<ZkVkTransactionDraft> {
        validate_zk_vk_submission_json(value, "zk vk register json", true)?;
        let body = norito::json::to_vec(value)?;
        let response = self.send_path_with_body(
            HttpMethod::POST,
            "v1/zk/vk/register",
            APPLICATION_JSON,
            None,
            body,
        )?;
        require_http_status(
            &response,
            StatusCode::OK,
            "Failed to prepare VK registration",
        )?;
        decode_zk_vk_transaction_draft(
            response.body(),
            value,
            &self.chain,
            ZkVkDraftOperation::Register,
        )
    }

    /// Prepare a verifying-key update transaction for local signing.
    ///
    /// The request must not contain a private key. The returned canonical
    /// payload can be signed locally and submitted through the ordinary signed
    /// transaction endpoint.
    ///
    /// # Errors
    /// Returns an error if the request is malformed, the HTTP request fails,
    /// or Torii returns an invalid or request-mismatched draft.
    pub fn post_zk_vk_update(&self, value: &norito::json::Value) -> Result<ZkVkTransactionDraft> {
        validate_zk_vk_submission_json(value, "zk vk update json", false)?;
        let body = norito::json::to_vec(value)?;
        let response = self.send_path_with_body(
            HttpMethod::POST,
            "v1/zk/vk/update",
            APPLICATION_JSON,
            None,
            body,
        )?;
        require_http_status(&response, StatusCode::OK, "Failed to prepare VK update")?;
        decode_zk_vk_transaction_draft(
            response.body(),
            value,
            &self.chain,
            ZkVkDraftOperation::Update,
        )
    }

    /// Convenience: GET `/v1/zk/vk` as JSON Value.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_vk_list_json(&self) -> Result<norito::json::Value> {
        let response = self.send_path(HttpMethod::GET, "v1/zk/vk")?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to list VKs")
    }

    /// Convenience: GET `/v1/zk/vk/{backend}/{name}` as JSON Value.
    ///
    /// # Errors
    /// Returns an error if the HTTP request fails, the response is non-OK, or JSON deserialization fails.
    pub fn get_zk_vk_json(&self, backend: &str, name: &str) -> Result<norito::json::Value> {
        let backend =
            require_verifier_backend_registry_label_v1(backend, "zk verifying key backend")?;
        let name = require_non_empty_path_segment(name, "zk verifying key name")?;
        let url = join_torii_url_with_path_segments(&self.torii_url, "v1/zk/vk", &[backend, name]);
        let response = self.send_builder(self.default_request(HttpMethod::GET, url))?;
        parse_http_json_response(&response, StatusCode::OK, "Failed to get VK")
    }
}

fn tx_confirmation_status_from_pipeline_response(
    payload: &PipelineTransactionStatusResponse,
) -> Option<TxConfirmationStatus> {
    tx_confirmation_status_from_kind(
        &payload.status.kind,
        payload.status.rejection_reason.clone(),
        payload.status.block_height.and_then(NonZeroU64::new),
    )
}

fn tx_confirmation_status_from_kind(
    kind: &str,
    rejection: Option<TransactionRejectionReason>,
    block_height: Option<NonZeroU64>,
) -> Option<TxConfirmationStatus> {
    match kind {
        "Queued" => Some(TxConfirmationStatus::Queued),
        "Approved" => Some(TxConfirmationStatus::Approved(block_height)),
        "Committed" => Some(TxConfirmationStatus::Committed),
        "Applied" => Some(TxConfirmationStatus::Applied),
        "Rejected" => Some(TxConfirmationStatus::Rejected(rejection)),
        "Expired" => Some(TxConfirmationStatus::Expired),
        _ => None,
    }
}

fn tx_confirmation_status_from_committed_result(
    result: &crate::data_model::transaction::TransactionResult,
) -> TxConfirmationStatus {
    match &result.0 {
        Ok(_) => TxConfirmationStatus::Applied,
        Err(reason) => TxConfirmationStatus::Rejected(Some(reason.clone())),
    }
}

fn should_stop_waiting_on_pipeline_kind(
    kind: &str,
    terminal_statuses: &[TransactionWaitTerminalStatus],
) -> bool {
    matches!(kind, "Applied")
        || terminal_statuses
            .iter()
            .any(|status| status.as_str().eq_ignore_ascii_case(kind))
}

fn transaction_wait_status_scope(
    terminal_statuses: &[TransactionWaitTerminalStatus],
) -> &'static str {
    if terminal_statuses.iter().any(|status| {
        matches!(
            status,
            TransactionWaitTerminalStatus::Queued
                | TransactionWaitTerminalStatus::Approved
                | TransactionWaitTerminalStatus::Committed
        )
    }) {
        "local"
    } else {
        "global"
    }
}

fn should_error_on_unrequested_transaction_failure(
    kind: &str,
    terminal_statuses: &[TransactionWaitTerminalStatus],
) -> bool {
    matches!(kind, "Rejected" | "Expired")
        && !terminal_statuses
            .iter()
            .any(|status| status.as_str().eq_ignore_ascii_case(kind))
}

fn format_transaction_wait_target(terminal_statuses: &[TransactionWaitTerminalStatus]) -> String {
    terminal_statuses
        .iter()
        .map(|status| status.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn elapsed_ms_u64(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[doc(hidden)]
pub async fn listen_for_tx_confirmation_stream<S>(
    event_iterator: &mut S,
    hash: HashOf<SignedTransaction>,
    max_queued_duration: Duration,
) -> Result<HashOf<SignedTransaction>>
where
    S: Stream<Item = Result<EventBox>> + Unpin,
{
    listen_for_tx_confirmation_stream_with_status_check(
        event_iterator,
        hash,
        max_queued_duration,
        Duration::ZERO,
        None,
        || Ok(None),
    )
    .await
}

#[allow(clippy::too_many_lines)]
async fn listen_for_tx_confirmation_stream_with_status_check<S, F>(
    event_iterator: &mut S,
    hash: HashOf<SignedTransaction>,
    max_queued_duration: Duration,
    poll_interval: Duration,
    submit_result_receiver: Option<tokio::sync::oneshot::Receiver<Result<(), eyre::Report>>>,
    mut status_check: F,
) -> Result<HashOf<SignedTransaction>>
where
    S: Stream<Item = Result<EventBox>> + Unpin,
    F: FnMut() -> Result<Option<TxConfirmationStatus>>,
{
    // Keep track of the block height in which the transaction was approved
    // so we can later detect the corresponding block finalization event.
    let mut block_height = None;
    // Track when the transaction first entered the queue.
    let mut queued_at: Option<tokio::time::Instant> = None;
    let poll_enabled = poll_interval != Duration::ZERO;
    let poll_interval = if poll_enabled {
        poll_interval
    } else {
        Duration::from_secs(3600)
    };
    let first_poll_at = tokio::time::Instant::now() + poll_interval;
    let mut poll = tokio::time::interval_at(first_poll_at, poll_interval);
    if poll_enabled {
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    }
    let mut stream_open = true;
    let mut submit_result_receiver = submit_result_receiver;

    loop {
        tokio::select! {
            biased;
            submit_outcome = async {
                submit_result_receiver
                    .as_mut()
                    .expect("submit result branch is gated by receiver presence")
                    .await
            }, if submit_result_receiver.is_some() => {
                match submit_outcome {
                    Ok(Ok(())) => {
                        debug!(%hash, "transaction submission acknowledged; awaiting terminal status");
                        submit_result_receiver = None;
                    }
                    Ok(Err(err)) => {
                        return Err(tx_confirmation_final_report(err));
                    }
                    Err(_recv_err) => return Err(tx_confirmation_final_report(eyre!(
                        "transaction submitter thread exited before reporting submit result"
                    ))),
                }
            }
            () = async move {
                let queued_at =
                    queued_at.expect("queued timeout branch is gated by queued_at presence");
                tokio::time::sleep_until(queued_at + max_queued_duration).await;
            }, if queued_at.is_some() => {
                let elapsed = queued_at
                    .map(|queued_at| queued_at.elapsed())
                    .unwrap_or_default();
                warn!(%hash, ?elapsed, "transaction remained queued");
                return Err(tx_confirmation_final_report(eyre!(
                    "transaction queued for too long"
                )));
            }
            _ = poll.tick(), if poll_enabled => {
                match status_check() {
                    Ok(Some(status)) => match status {
                        TxConfirmationStatus::Queued => {
                            if let Some(first) = queued_at {
                                let elapsed = first.elapsed();
                                if elapsed >= max_queued_duration {
                                    warn!(%hash, ?elapsed, "transaction remained queued");
                                    return Err(tx_confirmation_final_report(eyre!(
                                        "transaction queued for too long"
                                    )));
                                }
                            } else {
                                queued_at = Some(tokio::time::Instant::now());
                                debug!(%hash, "transaction entered queue");
                            }
                        }
                        TxConfirmationStatus::Approved(height) => {
                            if let Some(height) = height {
                                block_height = Some(height);
                            }
                        }
                        TxConfirmationStatus::Committed => {
                            debug!(%hash, "transaction committed; awaiting applied");
                        }
                        TxConfirmationStatus::Applied => return Ok(hash),
                        TxConfirmationStatus::Rejected(Some(reason)) => {
                            return Err(tx_confirmation_final_report(tx_rejection_to_report(
                                &reason,
                            )));
                        }
                        TxConfirmationStatus::Rejected(None) => {
                            return Err(tx_confirmation_final_report(eyre!(
                                "Transaction rejected"
                            )));
                        }
                        TxConfirmationStatus::Expired => {
                            return Err(tx_confirmation_final_report(eyre!(
                                "Transaction expired"
                            )));
                        }
                    },
                    Ok(None) => {}
                    Err(err) => {
                        debug!(%hash, ?err, "pipeline status poll failed; retrying");
                    }
                }
            }
            event = event_iterator.next(), if stream_open => {
                let mut handle_event = |this_event: PipelineEventBox| {
                    match this_event {
                        PipelineEventBox::Transaction(transaction_event) => {
                            match transaction_event.status() {
                                TransactionStatus::Queued => {
                                    if let Some(first) = queued_at {
                                        let elapsed = first.elapsed();
                                        if elapsed >= max_queued_duration {
                                            warn!(%hash, ?elapsed, "transaction remained queued");
                                            return Some(Err(tx_confirmation_final_report(eyre!(
                                                "transaction queued for too long"
                                            ))));
                                        }
                                        // Duplicate queued notifications are possible; keep waiting.
                                    } else {
                                        queued_at = Some(tokio::time::Instant::now());
                                        debug!(%hash, "transaction entered queue");
                                    }
                                }
                                TransactionStatus::Approved => {
                                    debug!(
                                        %hash,
                                        height = ?transaction_event.block_height(),
                                        "transaction approved"
                                    );
                                    let next_height = transaction_event.block_height();
                                    block_height = next_height;
                                }
                                TransactionStatus::Rejected(reason) => {
                                    warn!(%hash, ?reason, "transaction rejected during confirmation stream");
                                    return Some(Err(tx_confirmation_final_report(
                                        tx_rejection_to_report(reason),
                                    )));
                                }
                                TransactionStatus::Expired => {
                                    warn!(%hash, "transaction expired during confirmation stream");
                                    return Some(Err(tx_confirmation_final_report(eyre!(
                                        "Transaction expired"
                                    ))));
                                }
                            }
                        }
                        PipelineEventBox::Block(block_event) => {
                            let event_height = block_event.header().height();
                            if block_height.is_none() && poll_enabled {
                                match status_check() {
                                    Ok(Some(status)) => match status {
                                        TxConfirmationStatus::Queued => {
                                            if let Some(first) = queued_at {
                                                let elapsed = first.elapsed();
                                                if elapsed >= max_queued_duration {
                                                    warn!(%hash, ?elapsed, "transaction remained queued");
                                                    return Some(Err(tx_confirmation_final_report(eyre!(
                                                        "transaction queued for too long"
                                                    ))));
                                                }
                                            } else {
                                                queued_at = Some(tokio::time::Instant::now());
                                                debug!(%hash, "transaction entered queue");
                                            }
                                        }
                                        TxConfirmationStatus::Approved(height) => {
                                            if let Some(height) = height {
                                                block_height = Some(height);
                                            }
                                        }
                                        TxConfirmationStatus::Committed => {
                                            debug!(%hash, "transaction committed; awaiting applied");
                                        }
                                        TxConfirmationStatus::Applied => return Some(Ok(hash)),
                                        TxConfirmationStatus::Rejected(Some(reason)) => {
                                            return Some(Err(tx_confirmation_final_report(
                                                tx_rejection_to_report(&reason),
                                            )));
                                        }
                                        TxConfirmationStatus::Rejected(None) => {
                                            return Some(Err(tx_confirmation_final_report(eyre!(
                                                "Transaction rejected"
                                            ))));
                                        }
                                        TxConfirmationStatus::Expired => {
                                            return Some(Err(tx_confirmation_final_report(eyre!(
                                                "Transaction expired"
                                            ))));
                                        }
                                    },
                                    Ok(None) => {}
                                    Err(err) => {
                                        debug!(
                                            %hash,
                                            ?err,
                                            "status check failed while correlating block event; waiting"
                                        );
                                    }
                                }
                            }

                            if Some(event_height) == block_height {
                                match block_event.status() {
                                    BlockStatus::Applied => {
                                        debug!(
                                            %hash,
                                            height = block_event.header().height().get(),
                                            status = ?block_event.status(),
                                            "transaction applied observed in block event"
                                        );
                                        if !poll_enabled {
                                            return Some(Ok(hash));
                                        }
                                        match status_check() {
                                            Ok(Some(TxConfirmationStatus::Applied)) => {
                                                return Some(Ok(hash));
                                            }
                                            Ok(Some(TxConfirmationStatus::Rejected(Some(
                                                reason,
                                            )))) => {
                                                warn!(
                                                    %hash,
                                                    ?reason,
                                                    "transaction rejected after applied block event"
                                                );
                                                return Some(Err(tx_confirmation_final_report(
                                                    tx_rejection_to_report(&reason),
                                                )));
                                            }
                                            Ok(Some(TxConfirmationStatus::Rejected(None))) => {
                                                return Some(Err(tx_confirmation_final_report(
                                                    eyre!("Transaction rejected"),
                                                )));
                                            }
                                            Ok(Some(TxConfirmationStatus::Expired)) => {
                                                return Some(Err(tx_confirmation_final_report(
                                                    eyre!("Transaction expired"),
                                                )));
                                            }
                                            Ok(Some(
                                                TxConfirmationStatus::Queued
                                                | TxConfirmationStatus::Approved(_)
                                                | TxConfirmationStatus::Committed,
                                            )
                                            | None) => {
                                                debug!(
                                                    %hash,
                                                    "block applied observed before final transaction status; waiting"
                                                );
                                            }
                                            Err(err) => {
                                                debug!(
                                                    %hash,
                                                    ?err,
                                                    "status check failed after applied block event; waiting"
                                                );
                                            }
                                        }
                                    }
                                    BlockStatus::Committed if !poll_enabled => {
                                        debug!(
                                            %hash,
                                            height = block_event.header().height().get(),
                                            status = ?block_event.status(),
                                            "transaction committed observed in block event"
                                        );
                                        return Some(Ok(hash));
                                    }
                                    BlockStatus::Committed => {
                                        debug!(
                                            %hash,
                                            height = block_event.header().height().get(),
                                            status = ?block_event.status(),
                                            "transaction committed observed in block event"
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        PipelineEventBox::Warning(_w) => {
                            // Ignore warnings for tx confirmation flow
                        }
                        PipelineEventBox::Merge(_merge_event) => {
                            // Merge-ledger commits are orthogonal to transaction confirmation flow
                        }
                        PipelineEventBox::Witness(_witness) => {
                            // Witness events do not influence transaction confirmation flow.
                        }
                    }
                    None
                };

                match event {
                    Some(Ok(EventBox::Pipeline(this_event))) => {
                        if let Some(result) = handle_event(this_event) {
                            return result;
                        }
                    }
                    Some(Ok(EventBox::PipelineBatch(events))) => {
                        for this_event in events {
                            if let Some(result) = handle_event(this_event) {
                                return result;
                            }
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        if poll_enabled {
                            warn!(%hash, ?err, "tx confirmation stream error; falling back to pipeline status query");
                            stream_open = false;
                        } else {
                            return Err(err);
                        }
                    }
                    None => {
                        if poll_enabled {
                            warn!(%hash, "tx confirmation stream closed; falling back to pipeline status query");
                            stream_open = false;
                        } else {
                            warn!(
                                %hash,
                                "event stream closed before tx reached committed/applied"
                            );
                            return Err(eyre!(
                                "Connection dropped without `Committed/Applied` or `Rejected` event",
                            ));
                        }
                    }
                }
            }
        }
    }
}

#[allow(dead_code)]
fn contains_tx_hash(
    batch: &crate::data_model::query::QueryOutputBatchBoxTuple,
    target: HashOf<SignedTransaction>,
) -> bool {
    use crate::data_model::query::QueryOutputBatchBox as Batch;
    batch.iter().any(|b| match b {
        Batch::CommittedTransaction(v) => v
            .iter()
            .any(|tx| tx.entrypoint_hash().as_ref() == target.as_ref()),
        _ => false,
    })
}

fn hashes_match(target: &HashOf<SignedTransaction>, entry_hash: impl AsRef<[u8]>) -> bool {
    target.as_ref() == entry_hash.as_ref()
}

#[cfg(test)]
mod subscription_http_tests;

#[cfg(test)]
mod tx_hash_tests;

#[cfg(test)]
mod tx_confirmation_stream_tests;

fn tx_rejection_to_report(
    reason: &crate::data_model::transaction::error::TransactionRejectionReason,
) -> eyre::Report {
    // Attach the innermost cause if available, so callers can match
    // on precise messages like "Failed to find asset: `...`".
    use crate::data_model::{
        ValidationFail, isi::error::InstructionExecutionError, query::error::QueryExecutionFail,
    };

    if let crate::data_model::transaction::error::TransactionRejectionReason::Validation(
        ValidationFail::InstructionFailed(
            InstructionExecutionError::Query(QueryExecutionFail::Find(find))
            | InstructionExecutionError::Find(find),
        ),
    ) = reason
    {
        return eyre::Report::from(find.clone()).wrap_err("Transaction rejected");
    }

    if let crate::data_model::transaction::error::TransactionRejectionReason::Validation(
        ValidationFail::NotPermitted(msg),
    ) = reason
    {
        return eyre!(msg.clone()).wrap_err("Transaction rejected");
    }

    if let crate::data_model::transaction::error::TransactionRejectionReason::Validation(
        ValidationFail::InstructionFailed(instruction_err),
    ) = reason
    {
        if let InstructionExecutionError::AccountAdmission(admission) = instruction_err {
            return eyre::Report::from(admission.clone())
                .wrap_err("Transaction rejected during implicit account admission");
        }

        let mut innermost: &(dyn std::error::Error + 'static) = instruction_err;
        while let Some(source) = std::error::Error::source(innermost) {
            innermost = source;
        }
        let innermost_msg = innermost.to_string();

        // Preserve the structured instruction error as the root cause so callers can inspect it.
        return eyre::Report::from(instruction_err.clone())
            .wrap_err(format!("Transaction rejected: {innermost_msg}"));
    }

    // Preserve the structured rejection reason as the root cause so callers can downcast.
    eyre::Report::from(reason.clone()).wrap_err("Transaction rejected")
}

pub(crate) fn join_torii_url(url: &Url, path: &str) -> Url {
    // This is needed to prevent "https://iroha-peer.jp/peer1/".join("/query") == "https://iroha-peer.jp/query"
    let path = path.strip_prefix('/').unwrap_or(path);

    // This is needed to prevent "https://iroha-peer.jp/peer1".join("query") == "https://iroha-peer.jp/query"
    // Note: trailing slash is added to url at config user layer if needed
    assert!(
        url.path().ends_with('/'),
        "Torii url must end with trailing slash"
    );

    url.join(path).expect("Valid URI")
}

fn join_torii_url_with_path_segments(url: &Url, path: &str, segments: &[&str]) -> Url {
    let mut url = join_torii_url(url, path);
    {
        let mut path_segments = url
            .path_segments_mut()
            .expect("Torii url must be a base URL");
        for segment in segments {
            path_segments.push(segment);
        }
    }
    url
}

#[cfg(test)]
mod url_join_tests;

/// Logic for `sync` and `async` Iroha websocket streams
pub mod stream_api {
    use futures_util::{SinkExt, Stream, StreamExt};

    use super::*;
    use crate::{
        http::ws::conn_flow::{Events, Init, InitData},
        http_default::DefaultWebSocketRequestBuilder,
    };

    fn validate_selected_subprotocol(response: &http_default::WebSocketResponse) -> Result<()> {
        let selected = response
            .headers()
            .get(::http::header::SEC_WEBSOCKET_PROTOCOL)
            .and_then(|value| value.to_str().ok());
        if selected == Some(NORITO_V1_WEBSOCKET_SUBPROTOCOL) {
            Ok(())
        } else {
            Err(eyre!(
                "Torii WebSocket did not select required subprotocol `{NORITO_V1_WEBSOCKET_SUBPROTOCOL}`"
            ))
        }
    }

    /// Iterator for getting messages from the `WebSocket` stream.
    pub(super) struct SyncIterator<E> {
        stream: WebSocketStream,
        handler: E,
        terminated: bool,
    }

    impl<E> SyncIterator<E> {
        /// Construct `SyncIterator` and send the subscription request.
        ///
        /// # Errors
        /// - Request failed to build
        /// - `connect` failed
        /// - Sending failed
        /// - Message not received in stream during connection or subscription
        /// - Message is an error
        pub fn new<I: Init<DefaultWebSocketRequestBuilder>>(
            handler: I,
        ) -> Result<SyncIterator<I::Next>> {
            trace!("Creating `SyncIterator`");
            let InitData {
                first_message,
                req,
                next: next_handler,
            } = Init::<http_default::DefaultWebSocketRequestBuilder>::init(handler);

            let (mut stream, response) = req.build()?.connect_with_response()?;
            validate_selected_subprotocol(&response)?;
            stream.send(WebSocketMessage::Binary(first_message.into()))?;

            trace!("`SyncIterator` created successfully");
            Ok(SyncIterator {
                stream,
                handler: next_handler,
                terminated: false,
            })
        }
    }

    impl<E: Events> Iterator for SyncIterator<E> {
        type Item = Result<E::Event>;

        fn next(&mut self) -> Option<Self::Item> {
            if self.terminated {
                return None;
            }
            loop {
                match self.stream.read() {
                    Ok(WebSocketMessage::Binary(message)) => {
                        match self.handler.message(message.to_vec()) {
                            Ok(event) => return Some(Ok(event)),
                            Err(err) => {
                                self.terminated = true;
                                return Some(Err(eyre!(
                                    "failed to decode Torii WebSocket binary message: {err}"
                                )));
                            }
                        }
                    }
                    Ok(WebSocketMessage::Close(frame)) => {
                        self.terminated = true;
                        return match frame {
                            Some(frame) if u16::from(frame.code) == 1000 => None,
                            Some(frame) => Some(Err(eyre!(
                                "Torii WebSocket stream closed with code {}: {}",
                                u16::from(frame.code),
                                frame.reason
                            ))),
                            None => Some(Err(eyre!(
                                "Torii WebSocket stream closed without a status code"
                            ))),
                        };
                    }
                    Ok(WebSocketMessage::Ping(_) | WebSocketMessage::Pong(_)) => (),
                    Ok(WebSocketMessage::Text(_)) => {
                        self.terminated = true;
                        return Some(Err(eyre!(
                            "Torii WebSocket sent an unexpected text data frame"
                        )));
                    }
                    Ok(WebSocketMessage::Frame(_)) => {
                        self.terminated = true;
                        return Some(Err(eyre!(
                            "Torii WebSocket exposed an unexpected raw frame"
                        )));
                    }
                    Err(WebSocketError::ConnectionClosed | WebSocketError::AlreadyClosed) => {
                        self.terminated = true;
                        return None;
                    }
                    Err(err) => {
                        self.terminated = true;
                        return Some(Err(err.into()));
                    }
                }
            }
        }
    }

    impl<E> Drop for SyncIterator<E> {
        fn drop(&mut self) {
            let mut close = || -> eyre::Result<()> {
                match self.stream.close(None) {
                    Ok(()) => {}
                    Err(WebSocketError::ConnectionClosed | WebSocketError::AlreadyClosed) => {
                        return Ok(());
                    }
                    Err(error) => Err(error)?,
                }
                // NOTE: drive close handshake to completion
                loop {
                    match self.stream.read() {
                        Ok(_) => {}
                        Err(WebSocketError::ConnectionClosed | WebSocketError::AlreadyClosed) => {
                            return Ok(());
                        }
                        Err(error) => Err(error)?,
                    }
                }
            };

            trace!("Closing WebSocket connection");
            let _ = close().map_err(|e| error!(%e));
            trace!("WebSocket connection closed");
        }
    }

    /// Async stream for getting messages from the `WebSocket` stream.
    pub struct AsyncStream<E> {
        stream: AsyncWebSocketStream,
        handler: E,
        terminated: bool,
    }

    impl<E> AsyncStream<E> {
        /// Construct [`AsyncStream`] and send the subscription request.
        ///
        /// # Errors
        /// - Request failed to build
        /// - `connect_async` failed
        /// - Sending failed
        /// - Message not received in stream during connection or subscription
        /// - Message is an error
        #[allow(clippy::future_not_send)]
        pub async fn new<I: Init<DefaultWebSocketRequestBuilder>>(
            handler: I,
        ) -> Result<AsyncStream<I::Next>> {
            trace!("Creating `AsyncStream`");
            let InitData {
                first_message,
                req,
                next: next_handler,
            } = Init::<http_default::DefaultWebSocketRequestBuilder>::init(handler);

            let (mut stream, response) = req.build()?.connect_async_with_response().await?;
            validate_selected_subprotocol(&response)?;
            stream
                .send(WebSocketMessage::Binary(first_message.into()))
                .await?;

            trace!("`AsyncStream` created successfully");
            Ok(AsyncStream {
                stream,
                handler: next_handler,
                terminated: false,
            })
        }
    }

    impl<E: Send> AsyncStream<E> {
        /// Close websocket
        /// # Errors
        /// - Server fails to send `Close` message
        /// - Closing the websocket connection itself fails.
        pub async fn close(mut self) {
            let close = async {
                <_ as SinkExt<_>>::close(&mut self.stream).await?;
                Ok(())
            };

            trace!("Closing WebSocket connection");
            let _ = close.await.map_err(|e: eyre::Report| error!(%e));
            trace!("WebSocket connection closed");
        }
    }

    impl<E: Events + Unpin> Stream for AsyncStream<E> {
        type Item = Result<E::Event>;

        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            if self.terminated {
                return std::task::Poll::Ready(None);
            }
            loop {
                break match futures_util::ready!(self.stream.poll_next_unpin(cx)) {
                    Some(Ok(WebSocketMessage::Binary(message))) => {
                        match self.handler.message(message.to_vec()) {
                            Ok(event) => std::task::Poll::Ready(Some(Ok(event))),
                            Err(err) => {
                                self.terminated = true;
                                std::task::Poll::Ready(Some(Err(eyre!(
                                    "failed to decode Torii WebSocket binary message: {err}"
                                ))))
                            }
                        }
                    }
                    Some(Ok(WebSocketMessage::Close(frame))) => {
                        self.terminated = true;
                        let error = match frame {
                            Some(frame) if u16::from(frame.code) == 1000 => None,
                            Some(frame) => Some(eyre!(
                                "Torii WebSocket stream closed with code {}: {}",
                                u16::from(frame.code),
                                frame.reason
                            )),
                            None => {
                                Some(eyre!("Torii WebSocket stream closed without a status code"))
                            }
                        };
                        std::task::Poll::Ready(error.map(Err))
                    }
                    Some(Ok(WebSocketMessage::Ping(_) | WebSocketMessage::Pong(_))) => continue,
                    Some(Ok(WebSocketMessage::Text(_))) => {
                        self.terminated = true;
                        std::task::Poll::Ready(Some(Err(eyre!(
                            "Torii WebSocket sent an unexpected text data frame"
                        ))))
                    }
                    Some(Ok(WebSocketMessage::Frame(_))) => {
                        self.terminated = true;
                        std::task::Poll::Ready(Some(Err(eyre!(
                            "Torii WebSocket exposed an unexpected raw frame"
                        ))))
                    }
                    Some(Err(err)) => {
                        self.terminated = true;
                        std::task::Poll::Ready(Some(Err(err.into())))
                    }
                    None => {
                        self.terminated = true;
                        std::task::Poll::Ready(None)
                    }
                };
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn upgrade_response(protocol: Option<&str>) -> http_default::WebSocketResponse {
            let mut builder = ::http::Response::builder().status(101);
            if let Some(protocol) = protocol {
                builder = builder.header(::http::header::SEC_WEBSOCKET_PROTOCOL, protocol);
            }
            builder.body(None).expect("upgrade response")
        }

        #[test]
        fn selected_subprotocol_must_match_exactly() {
            validate_selected_subprotocol(&upgrade_response(Some(NORITO_V1_WEBSOCKET_SUBPROTOCOL)))
                .expect("canonical protocol");

            for protocol in [None, Some("IROHA-NORITO-V1"), Some("other-protocol")] {
                let error = validate_selected_subprotocol(&upgrade_response(protocol))
                    .expect_err("missing or different protocol must fail");
                assert!(
                    error
                        .to_string()
                        .contains("did not select required subprotocol")
                );
            }
        }
    }
}

fn canonical_norito_websocket_headers(
    mut headers: HashMap<String, String>,
) -> Result<HashMap<String, String>> {
    for (name, value) in &headers {
        if name.eq_ignore_ascii_case("last-event-id") {
            return Err(eyre!(
                "Last-Event-ID is unsupported on canonical Norito WebSocket streams"
            ));
        }
        if name.eq_ignore_ascii_case("sec-websocket-protocol")
            && value != NORITO_V1_WEBSOCKET_SUBPROTOCOL
        {
            return Err(eyre!(
                "conflicting Sec-WebSocket-Protocol `{value}`; expected `{NORITO_V1_WEBSOCKET_SUBPROTOCOL}`"
            ));
        }
    }
    headers.retain(|name, _| !name.eq_ignore_ascii_case("sec-websocket-protocol"));
    headers.insert(
        "Sec-WebSocket-Protocol".to_owned(),
        NORITO_V1_WEBSOCKET_SUBPROTOCOL.to_owned(),
    );
    Ok(headers)
}

/// Logic related to Events API client implementation.
pub mod events_api {

    use super::*;
    use crate::http::ws::{
        conn_flow::{Events as FlowEvents, Init as FlowInit, InitData},
        transform_ws_url,
    };

    /// Events API flow. For documentation and usage examples, refer to [`crate::http::ws::conn_flow`].
    pub mod flow {
        use super::*;

        /// Initialization struct for Events API flow.
        pub struct Init {
            /// TORII URL
            url: Url,
            /// HTTP request headers
            headers: HashMap<String, String>,
            /// Event filter
            filters: Vec<EventFilterBox>,
        }

        impl Init {
            /// Construct new item with provided filter, headers and url.
            ///
            /// # Errors
            /// Fails if [`transform_ws_url`] fails.
            #[inline]
            pub(in super::super) fn new(
                filters: Vec<EventFilterBox>,
                headers: HashMap<String, String>,
                url: Url,
            ) -> Result<Self> {
                if filters.is_empty() {
                    return Err(eyre!("event WebSocket requires at least one filter"));
                }
                Ok(Self {
                    url: transform_ws_url(url)?,
                    headers: canonical_norito_websocket_headers(headers)?,
                    filters,
                })
            }
        }

        impl<R: RequestBuilder> FlowInit<R> for Init {
            type Next = Events;

            fn init(self) -> InitData<R, Self::Next> {
                let Self {
                    url,
                    headers,
                    filters,
                } = self;

                let msg = norito::to_bytes(&EventSubscriptionRequest::new(filters))
                    .expect("encode event subscription request");
                InitData::new(R::new(HttpMethod::GET, url).headers(headers), msg, Events)
            }
        }

        /// Events handler for Events API flow
        #[derive(Debug, Copy, Clone)]
        pub struct Events;

        impl FlowEvents for Events {
            type Event = crate::data_model::prelude::EventBox;

            fn message(&self, message: Vec<u8>) -> Result<Self::Event> {
                let event_socket_message: EventMessage = decode_from_bytes(&message)?;
                Ok(event_socket_message.into())
            }
        }
    }

    /// Iterator for getting events from the `WebSocket` stream.
    pub(super) type EventIterator = stream_api::SyncIterator<flow::Events>;

    /// Async stream for getting events from the `WebSocket` stream.
    pub type AsyncEventStream = stream_api::AsyncStream<flow::Events>;
}

mod blocks_api {
    use super::*;
    use crate::http::ws::{
        conn_flow::{Events as FlowEvents, Init as FlowInit, InitData},
        transform_ws_url,
    };

    /// Blocks API flow. For documentation and usage examples, refer to [`crate::http::ws::conn_flow`].
    pub mod flow {
        use std::num::NonZeroU64;

        use super::*;
        use crate::data_model::block::stream::*;

        /// Initialization struct for Blocks API flow.
        pub struct Init {
            /// Block height from which to start streaming blocks
            height: NonZeroU64,
            /// HTTP request headers
            headers: HashMap<String, String>,
            /// TORII URL
            url: Url,
        }

        impl Init {
            /// Construct new item with provided headers and url.
            ///
            /// # Errors
            /// If [`transform_ws_url`] fails.
            #[inline]
            pub(in super::super) fn new(
                height: NonZeroU64,
                headers: HashMap<String, String>,
                url: Url,
            ) -> Result<Self> {
                Ok(Self {
                    height,
                    headers: canonical_norito_websocket_headers(headers)?,
                    url: transform_ws_url(url)?,
                })
            }
        }

        impl<R: RequestBuilder> FlowInit<R> for Init {
            type Next = Events;

            fn init(self) -> InitData<R, Self::Next> {
                let Self {
                    height,
                    headers,
                    url,
                } = self;

                let msg = norito::to_bytes(&BlockSubscriptionRequest::new(height))
                    .expect("encode block subscription request");
                InitData::new(R::new(HttpMethod::GET, url).headers(headers), msg, Events)
            }
        }

        /// Events handler for Blocks API flow
        #[derive(Debug, Copy, Clone)]
        pub struct Events;

        impl FlowEvents for Events {
            type Event = SignedBlock;

            fn message(&self, message: Vec<u8>) -> Result<Self::Event> {
                let block_message: BlockMessage = decode_from_bytes(&message)?;
                Ok(block_message.into())
            }
        }
    }

    /// Iterator for getting blocks from the `WebSocket` stream.
    pub(super) type BlockIterator = stream_api::SyncIterator<flow::Events>;

    /// Async stream for getting blocks from the `WebSocket` stream.
    pub type AsyncBlockStream = stream_api::AsyncStream<flow::Events>;
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod response_report;
