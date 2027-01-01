//! Pure invocation identities and single-owner canonical execution outputs.
//!
//! `BlockResult` owns these rows separately from immutable network inputs.
//! Shape checks cannot authenticate an event, action, execution, receipt, State
//! observation or finality. Core execution and exact global executed-wire finality
//! must establish those facts; a public model constructor grants no authority.
//!
//! The canonical producer reserves bounded terminal-output capacity before
//! executing callbacks. The adjacent output budget checks exact row capacity;
//! Core authenticates the plan and owns the associated allocation custody.
//! Callers must enforce encoded and allocation limits
//! before decoding, then validate shape. A successful shape check is not acceptance.

use std::collections::BTreeSet;

use iroha_crypto::{Hash, HashOf};
use norito::codec::{Decode, Encode};

mod c10;
use crate::ivm_c10::TransactionRejectionReasonC10V1;
pub use c10::{
    ExecutionOutputC10V1, ExecutionSourceC10V1, ProfiledTransactionRejection,
    TransactionRejectionRef, TransactionResultRef,
};

use super::BlockHeader;
use crate::{
    events::{time::TimeEvent, trigger_completed::TriggerCompletedOutcome},
    governance::anonymous_ballot::{
        AnonymousBallotRejectionV1, GOVERNANCE_START_OUTPUT_BYTES_V1,
        GOVERNANCE_START_OUTPUT_ROWS_V1, GOVERNANCE_START_PRELUDE_ROWS_V1,
        GOVERNANCE_START_ROWS_PER_ITEM_V1, GovernanceBlockStartEventV1,
        GovernanceBlockStartOutputV1, GovernanceOutputAnchorV1,
    },
    transaction::{
        error::TransactionRejectionReason,
        signed::{ExecutionStep, TransactionEntrypoint, TransactionResult},
    },
    trigger::TriggerId,
};

#[path = "trigger_lifecycle.rs"]
mod trigger_lifecycle;
pub(crate) use trigger_lifecycle::action_frame_scanner::charge_typed_nested_frame;
pub use trigger_lifecycle::action_frame_scanner::{
    ActionFrameCaptureFailureV1, ActionFrameProductionFailureV1, ActionFrameScanFailureV1,
    ActionScannerLimitsV1, BoundedActionFrameScannerV1, RetainedActionFrameBytesV1,
};
pub use trigger_lifecycle::{
    LIFECYCLE_HASH_FRAME_BYTES, LIFECYCLE_UNAVAILABLE_FRAME_BYTES, TriggerLifecycleActionCodecV1,
    TriggerLifecycleActionFrameBudgetV1, TriggerLifecycleActionFrameLimitsV1,
    TriggerLifecycleActionFrameV1, TriggerLifecycleActionSemanticsV1,
    TriggerLifecycleActionValidatorV1, TriggerLifecycleChangeV1, TriggerLifecycleEffectV1,
    TriggerLifecycleEffectsV1, TriggerLifecycleOriginV1, TriggerLifecycleOwnerV1,
    TriggerLifecyclePolicyV1, TriggerLifecycleRetryStateV1, TriggerLifecycleStateKindV1,
    TriggerLifecycleStateV1, lifecycle_hash_frame, lifecycle_unavailable_frame,
};

const PIPELINE_CALL_DOMAIN: &[u8] = b"iroha:pipeline-invocation:v1\0";
const TIME_CALL_DOMAIN: &[u8] = b"iroha:time-invocation:v1\0";

/// Fixed canonical failure text used by a pre-reserved output-limit terminal.
///
/// The typed `LimitCheck` and exact bounded row shape, not arbitrary Display
/// text, distinguish this failure from a callback fault or a local allocator
/// failure. The latter must not enter canonical execution results.
pub const EXECUTION_OUTPUT_LIMIT_REASON: &str = "execution output exceeds consensus byte limit";

/// Bounded diagnostic for an actual rejected Network execution whose full error
/// does not fit. Its economic disposition is decided from the original typed
/// rejection before this projection; this never denotes healthy-work rollback.
pub const NETWORK_REJECTION_DIAGNOSTIC_OMITTED: &str = "execution rejected; diagnostic omitted";

/// Bounded projection of a real internal rejection whose diagnostic did not fit.
/// Core decides rollback, quarantine or retry disposition from the original
/// typed error before projection; this never denotes healthy output overflow.
pub const INTERNAL_REJECTION_DIAGNOSTIC_OMITTED: &str = "callback failed; diagnostic omitted";

/// Position of a deterministic pipeline event in its applying carrier.
///
/// Network positions are source indices, not a compressed list of matched
/// events. `BlockApproved` follows every network event. Advertised results are
/// never event inputs; Core must construct events from actual prefix execution.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::PipelineEventPositionV1")]
#[norito(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum PipelineEventPositionV1 {
    /// Actual signed-input event at the complete network-source position.
    Network(u32),
    /// Approved-block event derived from the proposal-only header.
    BlockApproved,
}

/// Untrusted description of the persistent trigger action used by an invocation.
///
/// The digest is not proof of an action or a globally unique incarnation. Core
/// must reload and canonically bind the actual action under exact applying State.
/// Transaction-local lifecycle generations and prepared caches are not inputs.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::TriggerUseV1")]
#[norito(deny_unknown_fields)]
pub struct TriggerUseV1 {
    /// Trigger whose use-time action was selected.
    pub trigger_id: TriggerId,
    /// Persistent registration height; zero is valid for genesis fixtures/state.
    pub registered_at_height: u64,
    /// Canonical persistent use-time action digest, including its actual authority.
    ///
    /// The execution owner authenticates the action in State; no duplicate authority
    /// claim or loaded-cache representation is carried in this descriptor.
    pub action_hash: Hash,
}

/// One pipeline candidate that was actually invoked after use-time revalidation.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::PipelineInvocationV1")]
#[norito(deny_unknown_fields)]
pub struct PipelineInvocationV1 {
    /// Deterministic source event position.
    pub event: PipelineEventPositionV1,
    /// Original matched-ID position; skipped candidates may leave gaps.
    pub candidate_index: u32,
    /// Actual use-time action claim, authenticated only by Core re-execution.
    pub trigger: TriggerUseV1,
}

impl PipelineInvocationV1 {
    /// Derive the pre-body call key from the immutable proposal and descriptor.
    ///
    /// No result, output index, receipt, fragment count or finality enters this
    /// preimage. A caller-supplied proposal hash does not grant authority.
    ///
    /// # Errors
    /// Rejects zero proposal/action identities and canonical encoding errors.
    pub fn execution_call_hash(&self, proposal: HashOf<BlockHeader>) -> Result<Hash, String> {
        validate_action(&self.trigger)?;
        invocation_hash(PIPELINE_CALL_DOMAIN, proposal, self)
    }
}

/// One actual matched scheduled-Time occurrence, independent of display steps.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::TimeInvocationV1")]
#[norito(deny_unknown_fields)]
pub struct TimeInvocationV1 {
    /// Original deterministic schedule position, including retry ordering.
    pub schedule_index: u32,
    /// Actual parent/current time interval, which Core must independently verify.
    pub event: TimeEvent,
    /// Actual use-time action claim, authenticated only by Core re-execution.
    pub trigger: TriggerUseV1,
}

impl TimeInvocationV1 {
    /// Derive a pre-body call key that distinguishes equal displayed programs.
    ///
    /// # Errors
    /// Rejects zero identities, overflowing interval arithmetic and encoding errors.
    pub fn execution_call_hash(&self, proposal: HashOf<BlockHeader>) -> Result<Hash, String> {
        validate_action(&self.trigger)?;
        self.event
            .interval
            .since_ms
            .checked_add(self.event.interval.length_ms)
            .ok_or_else(|| "Time invocation interval overflows u64".to_owned())?;
        invocation_hash(TIME_CALL_DOMAIN, proposal, self)
    }
}

/// Diagnostic root instructions retained only for a rolled-back invocation.
///
/// Program-bearing variants never claim application. The output-limit variant
/// explicitly omits program bytes. Successful trigger roots appear first in the
/// single full result sequence and never also occur in this diagnostic.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::TriggerFailureRootV1")]
#[norito(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TriggerFailureRootV1 {
    /// Root failed; this is only the existing declared instruction projection.
    DeclaredInstructionProjection(ExecutionStep),
    /// Root returned this step, but a later chained failure rolled it back.
    ReturnedBeforeRollback(ExecutionStep),
    /// The invocation was rolled back because its complete output did not fit.
    /// No unbounded program projection or partial successful trace is retained.
    /// Valid only in the exact bounded output-limit rejection row.
    OmittedByOutputLimit,
    /// A real invocation rejection was retained without its oversized diagnostic.
    /// Valid only with the exact bounded internal-rejection result and sole root
    /// failure completion. This is not a declaration of an executed root step.
    OmittedAfterRejection,
}

/// Completion owned by one output's execution call, not a synthetic entrypoint.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::InvocationCompletionV1")]
#[norito(deny_unknown_fields)]
pub struct InvocationCompletionV1 {
    /// Actual local invocation ordinal, allocated before execution; root is zero.
    pub callback_index: u32,
    /// Trigger that produced this completion.
    pub trigger_id: TriggerId,
    /// Retained callback outcome; shape does not authenticate this claim.
    pub outcome: TriggerCompletedOutcome,
}

/// One canonical top-level execution owner and its full result, stored once.
///
/// Successful internal results contain root first, then chained steps. Nested
/// by-call/data execution inherits this row's call key and never creates another
/// top-level result. Completion records are children of this sole row.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::ExecutionOutputV1")]
#[norito(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ExecutionOutputV1 {
    /// Full result owned by one authenticated network input.
    Network(NetworkExecutionOutputV1),
    /// Full result owned by one pipeline invocation.
    Pipeline(PipelineExecutionOutputV1),
    /// Full result owned by one scheduled invocation.
    Time(TimeExecutionOutputV1),
    /// Explicit complete lifecycle coverage for a post-activation Network input.
    /// Appended after all historical tags; absence is never an empty trace.
    NetworkWithLifecycle(NetworkExecutionOutputV2),
    /// Explicit complete lifecycle coverage for a post-activation Pipeline invocation.
    PipelineWithLifecycle(PipelineExecutionOutputV2),
    /// Explicit complete lifecycle coverage for a post-activation Time invocation.
    TimeWithLifecycle(TimeExecutionOutputV2),
    /// One committed output of the governance block-start pass
    /// (`specs/parliament_private_ballot_design.md` §12.3). Appended after all earlier tags.
    /// These rows precede every Network row of their block, in emission order, and belong to
    /// no input, invocation or execution call.
    GovernanceBlockStart(GovernanceBlockStartOutputV1),
    /// Full result owned by one selected C10 execution.
    C10(ExecutionOutputC10V1),
}

/// Full execution result for one network source; the input body is not duplicated.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::NetworkExecutionOutputV1")]
#[norito(deny_unknown_fields)]
pub struct NetworkExecutionOutputV1 {
    /// Position in the complete ordinary or native network projection.
    pub input_index: u32,
    /// Full applied or rejected result, including independent per-leg receipts.
    pub result: TransactionResult,
    /// Applied completion records owned by this input's execution call.
    /// Empty on rejection because the whole input's callback state is rolled back.
    pub completions: Vec<InvocationCompletionV1>,
}

/// Full result of one independently applied or rolled-back pipeline invocation.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::PipelineExecutionOutputV1")]
#[norito(deny_unknown_fields)]
pub struct PipelineExecutionOutputV1 {
    /// Pre-body event/action occurrence claim.
    pub invocation: PipelineInvocationV1,
    /// Full result, including root-first successful trace and receipts.
    pub result: TransactionResult,
    /// Explicitly absent on success; diagnostic only after rollback.
    #[norito(required)]
    pub failure_root: Option<TriggerFailureRootV1>,
    /// Completion records owned by this exact root call.
    /// Rejection retains only callback zero's failure for the whole invocation.
    pub completions: Vec<InvocationCompletionV1>,
}

/// Full result of one scheduled occurrence, without a synthetic network input.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::TimeExecutionOutputV1")]
#[norito(deny_unknown_fields)]
pub struct TimeExecutionOutputV1 {
    /// Pre-body schedule/action occurrence claim.
    pub invocation: TimeInvocationV1,
    /// Full result, including root-first successful trace and receipts.
    pub result: TransactionResult,
    /// Explicitly absent on success; diagnostic only after rollback.
    #[norito(required)]
    pub failure_root: Option<TriggerFailureRootV1>,
    /// Completion records owned by this exact root call.
    /// Rejection retains only callback zero's failure for the whole invocation.
    pub completions: Vec<InvocationCompletionV1>,
}

/// Trace-bearing successors retain the historical result and invocation model.
/// Their new enum tags and mandatory trace do not upgrade historical evidence.
/// Canonical production must select them only at an authenticated activation;
/// old rows remain available for replay of the retained chain. New full-coverage
/// verification must use `validate_execution_outputs_with_lifecycle_v1` and must
/// separately authenticate activation and the complete scanned range.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::NetworkExecutionOutputV2")]
#[norito(deny_unknown_fields)]
pub struct NetworkExecutionOutputV2 {
    /// Original single-owner result, preserving its call and use hash definitions.
    pub execution: NetworkExecutionOutputV1,
    /// Required complete journal; never inferred from a historical row or default.
    pub trigger_lifecycle: TriggerLifecycleEffectsV1,
}

/// Trace-bearing Pipeline invocation result with its complete lifecycle journal.
/// The original invocation and result keep their existing identities; canonical
/// production still requires authenticated activation and exact committed effects.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::PipelineExecutionOutputV2")]
#[norito(deny_unknown_fields)]
pub struct PipelineExecutionOutputV2 {
    /// Original single-owner result, preserving its call and use hash definitions.
    pub execution: PipelineExecutionOutputV1,
    /// Required complete journal; never inferred from a historical row or default.
    pub trigger_lifecycle: TriggerLifecycleEffectsV1,
}

/// Trace-bearing scheduled invocation result with its complete lifecycle journal.
/// Committed retry or exhaustion effects follow the actual rollback and policy
/// transaction; this wrapper alone proves neither execution nor activation.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::block::execution_output::TimeExecutionOutputV2")]
#[norito(deny_unknown_fields)]
pub struct TimeExecutionOutputV2 {
    /// Original single-owner result, preserving its call and use hash definitions.
    pub execution: TimeExecutionOutputV1,
    /// Required complete journal; never inferred from a historical row or default.
    pub trigger_lifecycle: TriggerLifecycleEffectsV1,
}

/// Borrowed fields common to historical and trace-bearing rows. This view grants
/// no lifecycle coverage; callers must inspect the enclosing variant separately.
enum ExecutionOutputRef<'a> {
    Network(u32),
    Pipeline(&'a PipelineInvocationV1, &'a Option<TriggerFailureRootV1>),
    Time(&'a TimeInvocationV1, &'a Option<TriggerFailureRootV1>),
    /// A governance block-start row: no input, invocation, result or completion.
    Governance(&'a GovernanceBlockStartOutputV1),
}

/// The result every governance block-start row projects: applied, with an empty trace. The
/// pass applies its transition before it emits the row, and the row itself is the record.
fn governance_start_result() -> &'static TransactionResult {
    static APPLIED: std::sync::OnceLock<TransactionResult> = std::sync::OnceLock::new();
    APPLIED.get_or_init(|| TransactionResult::new(Ok(Vec::new())))
}

/// Borrowed random access to the complete network-input projection.
///
/// Implementations must expose the same immutable ordering throughout a check.
/// This view grants no authentication authority. It avoids flattening native
/// groups by cloning their transaction bodies, or scanning from the start for
/// every output. Core must separately authenticate the source and its custody.
pub trait ExecutionInputs {
    /// Exact count of network sources in the current projection.
    fn input_count(&self) -> usize;
    /// Borrow a source by zero-based canonical index.
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint>;
}

impl ExecutionInputs for [TransactionEntrypoint] {
    fn input_count(&self) -> usize {
        self.len()
    }
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        self.get(index)
    }
}

impl<const N: usize> ExecutionInputs for [TransactionEntrypoint; N] {
    fn input_count(&self) -> usize {
        N
    }
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        self.get(index)
    }
}

impl ExecutionInputs for Vec<TransactionEntrypoint> {
    fn input_count(&self) -> usize {
        self.len()
    }
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        self.get(index)
    }
}

impl ExecutionInputs for super::SignedBlock {
    fn input_count(&self) -> usize {
        self.network_entrypoint_count()
    }
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        self.network_entrypoint_at(index)
    }
}

impl ExecutionOutputV1 {
    /// Borrow the Network execution in either carrier. This projection grants
    /// no lifecycle coverage; hashes and inclusion proofs must bind the full row.
    pub fn network(&self) -> Option<&NetworkExecutionOutputV1> {
        match self {
            Self::Network(row) => Some(row),
            Self::NetworkWithLifecycle(row) => Some(&row.execution),
            _ => None,
        }
    }

    /// Canonical input position for a network result of any selected family.
    pub fn network_index(&self) -> Option<u32> {
        match self.execution_ref() {
            ExecutionOutputRef::Network(index) => Some(index),
            _ => None,
        }
    }

    /// Check the input and output coordinates of a selected Network row.
    ///
    /// A governance prefix can shift Network outputs by at most the block-start row limit.
    /// The caller authenticates both membership paths against their independent Merkle roots.
    pub fn matches_network_proof_positions(&self, entry_leaf: u32, output_leaf: u32) -> bool {
        self.network_index() == Some(entry_leaf)
            && output_leaf.checked_sub(entry_leaf).is_some_and(|prefix| {
                prefix <= crate::governance::anonymous_ballot::GOVERNANCE_START_OUTPUT_ROWS_V1
            })
    }

    /// Borrow the governance block-start output of a governance-start row.
    pub fn governance_block_start(&self) -> Option<&GovernanceBlockStartOutputV1> {
        match self {
            Self::GovernanceBlockStart(output) => Some(output),
            _ => None,
        }
    }

    fn execution_ref(&self) -> ExecutionOutputRef<'_> {
        match self {
            Self::Network(row)
            | Self::NetworkWithLifecycle(NetworkExecutionOutputV2 { execution: row, .. }) => {
                ExecutionOutputRef::Network(row.input_index)
            }
            Self::Pipeline(row)
            | Self::PipelineWithLifecycle(PipelineExecutionOutputV2 { execution: row, .. }) => {
                ExecutionOutputRef::Pipeline(&row.invocation, &row.failure_root)
            }
            Self::Time(row)
            | Self::TimeWithLifecycle(TimeExecutionOutputV2 { execution: row, .. }) => {
                ExecutionOutputRef::Time(&row.invocation, &row.failure_root)
            }
            Self::GovernanceBlockStart(row) => ExecutionOutputRef::Governance(row),
            Self::C10(row) => match &row.source {
                ExecutionSourceC10V1::Network(index) => ExecutionOutputRef::Network(*index),
                ExecutionSourceC10V1::Pipeline {
                    invocation,
                    failure_root,
                } => ExecutionOutputRef::Pipeline(invocation, failure_root),
                ExecutionSourceC10V1::Time {
                    invocation,
                    failure_root,
                } => ExecutionOutputRef::Time(invocation, failure_root),
            },
        }
    }

    /// Borrow explicit lifecycle coverage; `None` means historical, not empty.
    pub fn trigger_lifecycle(&self) -> Option<&TriggerLifecycleEffectsV1> {
        match self {
            Self::Network(_)
            | Self::Pipeline(_)
            | Self::Time(_)
            | Self::GovernanceBlockStart(_) => None,
            Self::NetworkWithLifecycle(row) => Some(&row.trigger_lifecycle),
            Self::PipelineWithLifecycle(row) => Some(&row.trigger_lifecycle),
            Self::TimeWithLifecycle(row) => Some(&row.trigger_lifecycle),
            Self::C10(row) => row.trigger_lifecycle.as_ref(),
        }
    }

    /// Require the explicit complete carrier without claiming native authority.
    ///
    /// # Errors
    /// Rejects historical output. There is no legacy-absence-to-empty conversion.
    pub fn require_trigger_lifecycle(&self) -> Result<&TriggerLifecycleEffectsV1, String> {
        self.trigger_lifecycle()
            .ok_or_else(|| "historical execution output has no complete lifecycle coverage".into())
    }

    /// Construct an explicit post-activation healthy-work overflow terminal.
    /// The owner must reserve this exact new row, roll back all body effects,
    /// and authenticate activation; this constructor supplies no such proof.
    pub fn network_lifecycle_output_limit_rejection(input_index: u32) -> Self {
        let Self::Network(execution) = Self::network_output_limit_rejection(input_index) else {
            unreachable!("fixed Network terminal constructor")
        };
        Self::NetworkWithLifecycle(NetworkExecutionOutputV2 {
            execution,
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: Vec::new(),
            },
        })
    }

    /// Construct a post-activation Pipeline overflow terminal after full rollback.
    /// This does not encode a genuine rejection's committed quarantine effects.
    pub fn pipeline_lifecycle_output_limit_rejection(invocation: PipelineInvocationV1) -> Self {
        let Self::Pipeline(execution) = Self::pipeline_output_limit_rejection(invocation) else {
            unreachable!("fixed Pipeline terminal constructor")
        };
        Self::PipelineWithLifecycle(PipelineExecutionOutputV2 {
            execution,
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: Vec::new(),
            },
        })
    }

    /// Construct a post-activation Time overflow terminal after full rollback.
    /// This does not encode a genuine rejection's committed retry-state effects.
    pub fn time_lifecycle_output_limit_rejection(invocation: TimeInvocationV1) -> Self {
        let Self::Time(execution) = Self::time_output_limit_rejection(invocation) else {
            unreachable!("fixed Time terminal constructor")
        };
        Self::TimeWithLifecycle(TimeExecutionOutputV2 {
            execution,
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: Vec::new(),
            },
        })
    }

    /// Construct the bounded terminal reserved for one ordinary network source.
    ///
    /// This is a proposed fallback, not evidence that execution has occurred.
    /// An anonymous ballot cannot use this fallback as a canonical result.
    pub fn network_output_limit_rejection(input_index: u32) -> Self {
        Self::Network(NetworkExecutionOutputV1 {
            input_index,
            result: output_limit_result(),
            completions: Vec::new(),
        })
    }

    /// Construct the bounded terminal before invoking a pipeline callback.
    ///
    /// The caller must authenticate this descriptor and roll back the complete
    /// invocation before publishing the fallback. This does not quarantine it.
    pub fn pipeline_output_limit_rejection(invocation: PipelineInvocationV1) -> Self {
        let completion = output_limit_completion(&invocation.trigger);
        Self::Pipeline(PipelineExecutionOutputV1 {
            invocation,
            result: output_limit_result(),
            failure_root: Some(TriggerFailureRootV1::OmittedByOutputLimit),
            completions: vec![completion],
        })
    }

    /// Construct the bounded terminal before invoking one scheduled occurrence.
    ///
    /// The caller must authenticate the actual schedule/action and roll back the
    /// complete invocation before publishing this capacity failure.
    pub fn time_output_limit_rejection(invocation: TimeInvocationV1) -> Self {
        let completion = output_limit_completion(&invocation.trigger);
        Self::Time(TimeExecutionOutputV1 {
            invocation,
            result: output_limit_result(),
            failure_root: Some(TriggerFailureRootV1::OmittedByOutputLimit),
            completions: vec![completion],
        })
    }

    /// Check the exact bounded terminal shape without authenticating its origin.
    ///
    /// This checks the typed reason, receipt absence, omitted internal diagnostic
    /// and sole root completion. It does not classify arbitrary error strings.
    pub fn is_output_limit_rejection(&self) -> bool {
        if !matches!(
            self.result().as_ref(),
            Err(TransactionRejectionRef::Baseline(TransactionRejectionReason::LimitCheck(error))
              | TransactionRejectionRef::C10(TransactionRejectionReasonC10V1::LimitCheck(error)))
                if error.reason == EXECUTION_OUTPUT_LIMIT_REASON
        ) || !self.result().batch_transfer_outcomes().is_empty()
            || self.result().nexus_fee_receipt().is_some()
            || !self.result().contract_events().is_empty()
            || self.trigger_lifecycle().is_some_and(|trace| {
                let effects = trace.effects();
                if effects.is_empty() { return false; }
                let ExecutionOutputRef::Time(invocation, _) = self.execution_ref() else { return true; };
                !matches!(effects, [effect]
                    if effect.trigger_id == invocation.trigger.trigger_id
                        && effect.origin == (TriggerLifecycleOriginV1::InvocationPolicy {
                            callback_index: 0,
                            policy: TriggerLifecyclePolicyV1::ConsumeTimeProgress,
                        })
                        && matches!(&effect.change, TriggerLifecycleChangeV1::Update { before, after }
                            if before.kind == TriggerLifecycleStateKindV1::Time
                                && after.kind == TriggerLifecycleStateKindV1::Time
                                && before.retry_state == after.retry_state))
            })
        {
            return false;
        }
        let (trigger, diagnostic) = match self.execution_ref() {
            ExecutionOutputRef::Network(_) => return self.completions().is_empty(),
            ExecutionOutputRef::Governance(_) => return false,
            ExecutionOutputRef::Pipeline(invocation, diagnostic) => {
                (&invocation.trigger, diagnostic)
            }
            ExecutionOutputRef::Time(invocation, diagnostic) => (&invocation.trigger, diagnostic),
        };
        matches!(diagnostic, Some(TriggerFailureRootV1::OmittedByOutputLimit))
            && matches!(self.completions(), [completion]
                if completion.callback_index == 0
                    && completion.trigger_id == trigger.trigger_id
                    && matches!(&completion.outcome, TriggerCompletedOutcome::Failure(reason)
                        if reason == EXECUTION_OUTPUT_LIMIT_REASON))
    }

    /// Recognize the exact bounded real-internal-rejection diagnostic shape.
    ///
    /// This does not authenticate execution or authorize quarantine/retry effects.
    /// The distinct omitted-root tag prevents confusion with healthy overflow.
    pub fn is_internal_rejection_diagnostic_omitted(&self) -> bool {
        let (trigger, diagnostic) = match self.execution_ref() {
            ExecutionOutputRef::Network(_) | ExecutionOutputRef::Governance(_) => return false,
            ExecutionOutputRef::Pipeline(invocation, diagnostic) => {
                (&invocation.trigger, diagnostic)
            }
            ExecutionOutputRef::Time(invocation, diagnostic) => (&invocation.trigger, diagnostic),
        };
        matches!(self.result().as_ref(),
            Err(TransactionRejectionRef::Baseline(TransactionRejectionReason::LimitCheck(error))
              | TransactionRejectionRef::C10(TransactionRejectionReasonC10V1::LimitCheck(error)))
                if error.reason == INTERNAL_REJECTION_DIAGNOSTIC_OMITTED)
            && self.result().batch_transfer_outcomes().is_empty()
            && self.result().nexus_fee_receipt().is_none()
            && self.result().contract_events().is_empty()
            && matches!(
                diagnostic,
                Some(TriggerFailureRootV1::OmittedAfterRejection)
            )
            && matches!(self.completions(), [completion]
                if completion.callback_index == 0
                    && completion.trigger_id == trigger.trigger_id
                    && matches!(&completion.outcome, TriggerCompletedOutcome::Failure(reason)
                        if reason == INTERNAL_REJECTION_DIAGNOSTIC_OMITTED))
    }

    /// Borrow the one full result without projecting away its receipts. A governance
    /// block-start row has no execution: it projects the applied empty trace.
    pub fn result(&self) -> TransactionResultRef<'_> {
        match self {
            Self::Network(row)
            | Self::NetworkWithLifecycle(NetworkExecutionOutputV2 { execution: row, .. }) => {
                TransactionResultRef::Baseline(&row.result)
            }
            Self::Pipeline(row)
            | Self::PipelineWithLifecycle(PipelineExecutionOutputV2 { execution: row, .. }) => {
                TransactionResultRef::Baseline(&row.result)
            }
            Self::Time(row)
            | Self::TimeWithLifecycle(TimeExecutionOutputV2 { execution: row, .. }) => {
                TransactionResultRef::Baseline(&row.result)
            }
            Self::GovernanceBlockStart(_) => {
                TransactionResultRef::Baseline(governance_start_result())
            }
            Self::C10(row) => TransactionResultRef::C10(&row.result),
        }
    }

    /// Borrow this output's sole ordered completion collection.
    pub fn completions(&self) -> &[InvocationCompletionV1] {
        match self {
            Self::Network(row)
            | Self::NetworkWithLifecycle(NetworkExecutionOutputV2 { execution: row, .. }) => {
                &row.completions
            }
            Self::Pipeline(row)
            | Self::PipelineWithLifecycle(PipelineExecutionOutputV2 { execution: row, .. }) => {
                &row.completions
            }
            Self::Time(row)
            | Self::TimeWithLifecycle(TimeExecutionOutputV2 { execution: row, .. }) => {
                &row.completions
            }
            Self::GovernanceBlockStart(_) => &[],
            Self::C10(row) => &row.completions,
        }
    }

    /// Resolve the actual call owner from source index or pre-body invocation.
    ///
    /// Network `SealedReveal` uses the inner signed call identity; it retains its
    /// distinct outer source identity through `input_index`. No output enters the hash.
    /// Byte-identical anonymous ballots share this hash; their separate occurrences
    /// are owned by their canonical `input_index`, without callbacks or side outputs.
    ///
    /// # Errors
    /// Rejects absent network inputs and invalid invocation preimages.
    pub fn execution_call_hash<S: ExecutionInputs + ?Sized>(
        &self,
        proposal: HashOf<BlockHeader>,
        network_inputs: &S,
    ) -> Result<Hash, String> {
        match self.execution_ref() {
            ExecutionOutputRef::Network(input_index) => Ok(Hash::from(
                network_input(network_inputs, input_index)?.execution_call_hash(),
            )),
            ExecutionOutputRef::Pipeline(invocation, _) => invocation.execution_call_hash(proposal),
            ExecutionOutputRef::Time(invocation, _) => invocation.execution_call_hash(proposal),
            ExecutionOutputRef::Governance(_) => {
                Err("a governance block-start output has no execution call".into())
            }
        }
    }

    /// Validate one row's local structure without authenticating execution.
    ///
    /// This checks source positions, registration chronology, trace/diagnostic
    /// shape and completion order. It cannot establish callback completeness,
    /// actual receipts, action policy, resource feasibility or finality.
    /// Anonymous ballot rows have no trigger trace or side outputs and permit
    /// only their two typed rejection reasons; this does not verify the ballot.
    ///
    /// # Errors
    /// Rejects malformed source, root, rollback receipt, or completion claims.
    pub fn validate_structure<S: ExecutionInputs + ?Sized>(
        &self,
        proposal_height: u64,
        network_inputs: &S,
    ) -> Result<(), String> {
        if proposal_height == 0 {
            return Err("execution output proposal height is zero".into());
        }
        let internal = match self.execution_ref() {
            ExecutionOutputRef::Governance(output) => {
                // The pass that emitted the row is not authenticated here: only its anchor
                // kind, its block and its own row cap. The partition and the order of the
                // rows of one block are checked over the complete collection.
                output.validate().map_err(|error| error.to_string())?;
                if output.anchor.height() != proposal_height {
                    return Err("governance block-start output names another block".into());
                }
                if governance_start_row_bytes(self)? > output.row_cap_bytes() {
                    return Err("governance block-start output exceeds its row cap".into());
                }
                return Ok(());
            }
            ExecutionOutputRef::Network(input_index) => {
                let result = self.result();
                let completions = self.completions();
                let input = network_input(network_inputs, input_index)?;
                if matches!(input, TransactionEntrypoint::AnonymousBallot(_)) {
                    let TransactionResultRef::Baseline(result) = result else {
                        return Err("anonymous ballot requires its native output family".into());
                    };
                    match &result.0 {
                        Ok(steps) if steps.is_empty() => {}
                        Err(TransactionRejectionReason::AnonymousBallot(
                            AnonymousBallotRejectionV1::OutsideCastingWindow
                            | AnonymousBallotRejectionV1::DuplicateNullifier,
                        )) => {}
                        _ => {
                            return Err(
                                "anonymous ballot output must be an empty success or a canonical ballot rejection"
                                    .into(),
                            );
                        }
                    }
                    if !completions.is_empty()
                        || !result.batch_transfer_outcomes().is_empty()
                        || result.nexus_fee_receipt().is_some()
                        || !result.contract_events().is_empty()
                        || self
                            .trigger_lifecycle()
                            .is_some_and(|trace| !trace.effects().is_empty())
                    {
                        return Err("anonymous ballot output cannot retain side outputs".into());
                    }
                } else if matches!(
                    result.as_ref(),
                    Err(TransactionRejectionRef::Baseline(
                        TransactionRejectionReason::AnonymousBallot(_)
                    ) | TransactionRejectionRef::C10(
                        TransactionRejectionReasonC10V1::AnonymousBallot(_)
                    ))
                ) {
                    return Err(
                        "ordinary Network output cannot contain an anonymous ballot rejection"
                            .into(),
                    );
                }
                if let Some(receipt) = result.nexus_fee_receipt() {
                    receipt.validate_for_network_input(input, proposal_height)?;
                }
                if result.is_err() && !completions.is_empty() {
                    return Err("rolled-back Network output retains callback completions".into());
                }
                None
            }
            ExecutionOutputRef::Pipeline(invocation, failure_root) => {
                if let PipelineEventPositionV1::Network(input_index) = invocation.event
                    && !matches!(
                        network_input(network_inputs, input_index)?,
                        TransactionEntrypoint::External(_) | TransactionEntrypoint::SealedReveal(_)
                    )
                {
                    return Err("pipeline event source has no signed transaction event".into());
                }
                Some((&invocation.trigger, failure_root))
            }
            ExecutionOutputRef::Time(invocation, failure_root) => {
                invocation
                    .event
                    .interval
                    .since_ms
                    .checked_add(invocation.event.interval.length_ms)
                    .ok_or_else(|| "Time invocation interval overflows u64".to_owned())?;
                Some((&invocation.trigger, failure_root))
            }
        };
        let result = self.result();
        if result.is_err() && !result.contract_events().is_empty() {
            return Err("rejected execution output cannot publish contract emissions".into());
        }
        for event in result.contract_events() {
            if !event.definition.validate() {
                return Err("contract emission has an invalid source definition".into());
            }
            let schema = norito::encode_canonical(&event.definition.payload_type)
                .map_err(|error| error.to_string())?;
            if event.payload.schema_hash
                != crate::smart_contract::entrypoint::entrypoint_return_schema_hash_v1(&schema)
                || event
                    .definition
                    .payload_type
                    .word_kinds_for_atoms(&event.payload.atoms)
                    .is_none()
            {
                return Err("contract emission payload does not match its exact schema".into());
            }
        }
        if result.is_err() && !result.batch_transfer_outcomes().is_empty() {
            return Err("rolled-back output retains batch-transfer receipts".into());
        }
        if let Some((trigger, failure_root)) = internal {
            if matches!(
                result.as_ref(),
                Err(TransactionRejectionRef::Baseline(
                    TransactionRejectionReason::AnonymousBallot(_)
                ) | TransactionRejectionRef::C10(
                    TransactionRejectionReasonC10V1::AnonymousBallot(_)
                ))
            ) {
                return Err("internal output cannot contain an anonymous ballot rejection".into());
            }
            if result.nexus_fee_receipt().is_some() {
                return Err("internal output cannot publish a Network Nexus receipt".into());
            }
            validate_action(trigger)?;
            if trigger.registered_at_height >= proposal_height {
                return Err("internal action was not registered before applying height".into());
            }
            match (result.as_ref(), failure_root) {
                (Ok(steps), None)
                    if steps
                        .first()
                        .is_some_and(|step| step.id == trigger.trigger_id) => {}
                (Err(_), Some(_)) => {}
                _ => {
                    return Err("internal result root or failure diagnostic is inconsistent".into());
                }
            }
            if result.is_err()
                && !matches!(self.completions(), [completion]
                    if completion.callback_index == 0
                        && completion.trigger_id == trigger.trigger_id
                        && matches!(completion.outcome, TriggerCompletedOutcome::Failure(_)))
            {
                return Err("rolled-back internal output must retain only its root failure".into());
            }
            if matches!(
                failure_root,
                Some(TriggerFailureRootV1::OmittedByOutputLimit)
            ) && !self.is_output_limit_rejection()
            {
                return Err("omitted root is not an exact bounded output-limit terminal".into());
            }
            if matches!(
                failure_root,
                Some(TriggerFailureRootV1::OmittedAfterRejection)
            ) && !self.is_internal_rejection_diagnostic_omitted()
            {
                return Err("omitted root is not an exact bounded internal rejection".into());
            }
            if self.completions().first().is_some_and(|completion| {
                completion.callback_index == 0 && completion.trigger_id != trigger.trigger_id
            }) {
                return Err("root completion names a different trigger".into());
            }
        }
        if self
            .completions()
            .windows(2)
            .any(|pair| pair[0].callback_index >= pair[1].callback_index)
        {
            return Err("completion callback positions are duplicated or unordered".into());
        }
        if let Some(trace) = self.trigger_lifecycle() {
            let owner = match self.execution_ref() {
                ExecutionOutputRef::Network(_) => TriggerLifecycleOwnerV1::Network,
                ExecutionOutputRef::Pipeline(invocation, _) => {
                    TriggerLifecycleOwnerV1::Pipeline(&invocation.trigger)
                }
                ExecutionOutputRef::Time(invocation, _) => {
                    TriggerLifecycleOwnerV1::Time(&invocation.trigger)
                }
                ExecutionOutputRef::Governance(_) => {
                    unreachable!("a governance block-start row returned before its trace")
                }
            };
            trace.validate_structure(
                owner,
                proposal_height,
                self.completions(),
                result.is_err(),
            )?;
        }
        Ok(())
    }
}

/// Check canonical source/phase order and top-level call ownership.
///
/// Governance block-start rows come first and fit their partition
/// ([`validate_governance_start_rows_v1`]). Exactly one Network row precedes internal rows
/// for each supplied network input. Pipeline candidates and Time schedule positions may have gaps after
/// actual use-time skips. Internal events/actions remain untrusted claims.
/// Only anonymous Network inputs may repeat a call hash, with each occurrence
/// still owned by its unique source index. Every other call hash remains unique.
/// This is an allocated-value shape check, not an ingress/resource policy.
///
/// # Errors
/// Rejects missing/duplicate/foreign source rows, phase/order violations,
/// inconsistent Time intervals, duplicate calls and malformed local row shape.
pub fn validate_execution_outputs_v1<S: ExecutionInputs + ?Sized>(
    outputs: &[ExecutionOutputV1],
    proposal: HashOf<BlockHeader>,
    proposal_height: u64,
    network_inputs: &S,
) -> Result<(), String> {
    if proposal_height == 0 || Hash::from(proposal) == Hash::prehashed([0; Hash::LENGTH]) {
        return Err("execution output proposal identity or height is zero".into());
    }
    if u32::try_from(outputs.len()).is_err() || u32::try_from(network_inputs.input_count()).is_err()
    {
        return Err("execution output position exceeds u32".into());
    }
    let governance_rows = validate_governance_start_rows_v1(outputs, proposal_height)?;
    let outputs = &outputs[governance_rows..];
    let mut calls = Vec::with_capacity(outputs.len());
    let rows = validate_execution_rows(
        outputs,
        proposal,
        proposal_height,
        network_inputs,
        &mut calls,
    );
    // `calls` holds the rows before the first other error, so a repeat among them comes first.
    if repeats_ordinary_call(&mut calls) {
        return Err("multiple outputs claim one execution call".into());
    }
    if rows? != network_inputs.input_count() {
        return Err("execution outputs omit a network source".into());
    }
    Ok(())
}

/// Whether one call hash has several owners that are not all anonymous Network inputs.
/// Sorting puts the owners of one hash next to each other, with an ordinary owner first, so
/// the first two of them decide.
fn repeats_ordinary_call(calls: &mut [(Hash, bool)]) -> bool {
    calls.sort_unstable();
    calls
        .array_windows::<2>()
        .any(|[(first, anonymous), (second, _)]| first == second && !*anonymous)
}

/// Check every row after the governance block-start rows on its own and against its
/// predecessors, and count the Network rows. Each checked row appends its call hash and
/// whether an anonymous Network input owns it; the caller refuses repeated calls.
fn validate_execution_rows<S: ExecutionInputs + ?Sized>(
    outputs: &[ExecutionOutputV1],
    proposal: HashOf<BlockHeader>,
    proposal_height: u64,
    network_inputs: &S,
    calls: &mut Vec<(Hash, bool)>,
) -> Result<usize, String> {
    let mut network_count = 0_usize;
    let mut phase = 0_u8;
    let mut previous_pipeline = None;
    let mut previous_time = None;
    let mut time_event = None;
    let mut pipeline_triggers = BTreeSet::new();
    for output in outputs {
        output.validate_structure(proposal_height, network_inputs)?;
        match output.execution_ref() {
            ExecutionOutputRef::Network(input_index) => {
                if phase != 0 || usize::try_from(input_index).ok() != Some(network_count) {
                    return Err("network outputs are missing, duplicated or unordered".into());
                }
                network_count += 1;
            }
            ExecutionOutputRef::Pipeline(invocation, _) => {
                if phase == 2 {
                    return Err("pipeline output follows Time phase".into());
                }
                phase = 1;
                let position = (invocation.event, invocation.candidate_index);
                if previous_pipeline.is_some_and(|previous| previous >= position)
                    || !pipeline_triggers
                        .insert((invocation.event, invocation.trigger.trigger_id.clone()))
                {
                    return Err("pipeline candidate is duplicated or unordered".into());
                }
                previous_pipeline = Some(position);
            }
            ExecutionOutputRef::Time(invocation, _) => {
                phase = 2;
                if previous_time.is_some_and(|previous| previous >= invocation.schedule_index)
                    || time_event.is_some_and(|previous| previous != invocation.event)
                {
                    return Err("Time positions or interval are inconsistent".into());
                }
                previous_time = Some(invocation.schedule_index);
                time_event = Some(invocation.event);
            }
            ExecutionOutputRef::Governance(_) => {
                return Err("governance block-start output follows an execution row".into());
            }
        }
        let (call, anonymous_network) = match output.execution_ref() {
            ExecutionOutputRef::Network(input_index) => {
                // Resolve once for both the call identity and the exception's
                // owner kind, preserving bounded random-access input validation.
                let input = network_input(network_inputs, input_index)?;
                (
                    Hash::from(input.execution_call_hash()),
                    matches!(input, TransactionEntrypoint::AnonymousBallot(_)),
                )
            }
            _ => (output.execution_call_hash(proposal, network_inputs)?, false),
        };
        calls.push((call, anonymous_network));
    }
    Ok(network_count)
}

/// Complete canonical frame length of one governance block-start row: every limit of the
/// governance-start partition is measured on the complete [`ExecutionOutputV1`] row frame.
fn governance_start_row_bytes(row: &ExecutionOutputV1) -> Result<u64, String> {
    u64::try_from(norito::canonical_frame_len(row).map_err(|error| error.to_string())?)
        .map_err(|_| "governance block-start row length exceeds u64".into())
}

/// Count the governance block-start rows that lead `outputs`.
#[must_use]
pub fn governance_start_row_count_v1(outputs: &[ExecutionOutputV1]) -> usize {
    outputs
        .iter()
        .take_while(|output| matches!(output, ExecutionOutputV1::GovernanceBlockStart(_)))
        .count()
}

/// Check the governance block-start rows that lead `outputs` against the governance-start
/// partition of the block at `proposal_height`, and return how many there are.
///
/// The prelude's casting clocks come first, at most
/// [`GOVERNANCE_START_PRELUDE_ROWS_V1`] and one per scope. The rows of the positioned items
/// follow in processing order: positions never decrease, a position has at most
/// [`GOVERNANCE_START_ROWS_PER_ITEM_V1`] rows, and its first row is its receipt. Every row
/// names this block and one block time and fits its own cap; together they fit
/// [`GOVERNANCE_START_OUTPUT_ROWS_V1`] rows and [`GOVERNANCE_START_OUTPUT_BYTES_V1`] complete
/// row bytes. This is a shape check: it does not authenticate the pass that emitted the rows.
///
/// # Errors
/// The first rule a row violates.
pub fn validate_governance_start_rows_v1(
    outputs: &[ExecutionOutputV1],
    proposal_height: u64,
) -> Result<usize, String> {
    let count = governance_start_row_count_v1(outputs);
    if count > GOVERNANCE_START_OUTPUT_ROWS_V1 as usize {
        return Err("governance block-start rows exceed their partition".into());
    }
    let mut bytes = 0_u64;
    let mut timestamp_ms = None;
    let mut clocked = BTreeSet::new();
    // The position of the last positioned row and how many rows it has so far.
    let mut position: Option<(u32, u32)> = None;
    for row in &outputs[..count] {
        let ExecutionOutputV1::GovernanceBlockStart(output) = row else {
            unreachable!("counted as a leading governance block-start row")
        };
        output.validate().map_err(|error| error.to_string())?;
        if output.anchor.height() != proposal_height {
            return Err("governance block-start output names another block".into());
        }
        if timestamp_ms.is_some_and(|first| first != output.anchor.timestamp_ms()) {
            return Err("governance block-start outputs name two block times".into());
        }
        let row_bytes = governance_start_row_bytes(row)?;
        if row_bytes > output.row_cap_bytes() {
            return Err("governance block-start output exceeds its row cap".into());
        }
        timestamp_ms = Some(output.anchor.timestamp_ms());
        bytes = bytes
            .checked_add(row_bytes)
            .filter(|bytes| *bytes <= GOVERNANCE_START_OUTPUT_BYTES_V1)
            .ok_or("governance block-start rows exceed their byte partition")?;
        match (&output.anchor, &output.event) {
            (
                GovernanceOutputAnchorV1::CastingClockPrelude { .. },
                GovernanceBlockStartEventV1::CastingClockEstablished(clock),
            ) => {
                if position.is_some() {
                    return Err("a casting clock follows a positioned governance output".into());
                }
                if !clocked.insert(clock.scope)
                    || clocked.len() > GOVERNANCE_START_PRELUDE_ROWS_V1 as usize
                {
                    return Err("the casting-clock prelude repeats a scope or exceeds K".into());
                }
            }
            (GovernanceOutputAnchorV1::Pass(anchor), event) => {
                position = Some(match position {
                    Some((previous, _)) if anchor.position < previous => {
                        return Err("governance block-start positions decrease".into());
                    }
                    Some((previous, rows)) if anchor.position == previous => {
                        if rows >= GOVERNANCE_START_ROWS_PER_ITEM_V1 || event.is_receipt() {
                            return Err(
                                "a positioned governance item emits a receipt, then at most one output"
                                    .into(),
                            );
                        }
                        (previous, rows + 1)
                    }
                    _ => {
                        if !event.is_receipt() {
                            return Err(
                                "a positioned governance item must emit its receipt first".into()
                            );
                        }
                        (anchor.position, 1)
                    }
                });
            }
            (GovernanceOutputAnchorV1::CastingClockPrelude { .. }, _) => {
                unreachable!("validated: only a casting clock carries the prelude anchor")
            }
        }
    }
    Ok(count)
}

/// Require explicit lifecycle coverage for every output in one complete block.
///
/// This adds carrier and complete Action-frame validation requirements to all
/// original ownership/receipt/shape checks. There is no default validator. The
/// supplied implementation must satisfy the bounded full-payload contract; a
/// header-only or test-only decoder is not a production verifier. Frame counters
/// span this entire block. Outer decode/index/scratch funding is still required.
/// It does not infer an activation height, authenticate a checkpoint, or establish
/// complete history. The native verifier must enforce the selected activation and
/// absence of gaps across its full certified range. An empty output list is valid
/// only under those original block/input checks; it says nothing about old history.
///
/// # Errors
/// Refuses historical or mixed carriers and any malformed output collection. Leading
/// governance block-start rows are outside this coverage: they run no trigger.
pub fn validate_execution_outputs_with_lifecycle_v1<
    S: ExecutionInputs + ?Sized,
    V: TriggerLifecycleActionValidatorV1 + ?Sized,
>(
    outputs: &[ExecutionOutputV1],
    proposal: HashOf<BlockHeader>,
    proposal_height: u64,
    network_inputs: &S,
    frame_limits: TriggerLifecycleActionFrameLimitsV1,
    action_validator: &mut V,
) -> Result<(), String> {
    validate_execution_outputs_with_lifecycle_budget_v1(
        outputs,
        proposal,
        proposal_height,
        network_inputs,
        &mut TriggerLifecycleActionFrameBudgetV1::new(frame_limits),
        action_validator,
    )
}

/// Validate one block while retaining the caller's cumulative lifecycle range budget.
///
/// Use the same budget and Action validator for every block in one admitted proof
/// range. Every failure, including missing carriers or invalid row shape, closes
/// the range. No subsequent empty block or empty journal can clear that refusal.
/// The caller still authenticates activation, block identities and a gapless
/// history; this function does not grant those authorities from claimed rows.
///
/// # Errors
/// Refuses an already failed range, absent or mixed coverage, malformed output
/// ownership, and any Action frame or semantic validation failure.
pub fn validate_execution_outputs_with_lifecycle_budget_v1<
    S: ExecutionInputs + ?Sized,
    V: TriggerLifecycleActionValidatorV1 + ?Sized,
>(
    outputs: &[ExecutionOutputV1],
    proposal: HashOf<BlockHeader>,
    proposal_height: u64,
    network_inputs: &S,
    budget: &mut TriggerLifecycleActionFrameBudgetV1,
    action_validator: &mut V,
) -> Result<(), String> {
    if budget.is_refused() {
        return Err("lifecycle Action frame validation range already refused".into());
    }
    let result = (|| {
        // Governance block-start rows run no trigger and carry no lifecycle journal.
        let executions = &outputs[governance_start_row_count_v1(outputs)..];
        for output in executions {
            output.require_trigger_lifecycle()?;
        }
        validate_execution_outputs_v1(outputs, proposal, proposal_height, network_inputs)?;
        for output in executions {
            output
                .require_trigger_lifecycle()?
                .validate_action_frames(budget, action_validator)?;
        }
        Ok(())
    })();
    if result.is_err() {
        budget.refuse();
    }
    result
}

fn validate_action(trigger: &TriggerUseV1) -> Result<(), String> {
    if trigger.action_hash == Hash::prehashed([0; Hash::LENGTH]) {
        return Err("trigger use-time action digest is zero".into());
    }
    Ok(())
}

fn network_input<S: ExecutionInputs + ?Sized>(
    inputs: &S,
    index: u32,
) -> Result<&TransactionEntrypoint, String> {
    let entry = usize::try_from(index)
        .ok()
        .and_then(|index| inputs.input_at(index))
        .ok_or_else(|| "execution output network source is absent".to_owned())?;
    Ok(entry)
}

fn output_limit_result() -> TransactionResult {
    use crate::transaction::error::{TransactionLimitError, TransactionRejectionReason};

    TransactionResult::new(Err(TransactionRejectionReason::LimitCheck(
        TransactionLimitError {
            reason: EXECUTION_OUTPUT_LIMIT_REASON.to_owned(),
        },
    )))
}

fn output_limit_completion(trigger: &TriggerUseV1) -> InvocationCompletionV1 {
    InvocationCompletionV1 {
        callback_index: 0,
        trigger_id: trigger.trigger_id.clone(),
        outcome: TriggerCompletedOutcome::Failure(EXECUTION_OUTPUT_LIMIT_REASON.to_owned()),
    }
}

fn invocation_hash<T: norito::NoritoSerialize>(
    domain: &[u8],
    proposal: HashOf<BlockHeader>,
    descriptor: &T,
) -> Result<Hash, String> {
    if Hash::from(proposal) == Hash::prehashed([0; Hash::LENGTH]) {
        return Err("invocation proposal identity is zero".into());
    }
    let bytes = norito::encode_canonical(descriptor).map_err(|error| error.to_string())?;
    Ok(Hash::new_from_chunks(&[domain, proposal.as_ref(), &bytes]))
}

#[cfg(test)]
#[path = "execution_output_tests.rs"]
mod tests;
