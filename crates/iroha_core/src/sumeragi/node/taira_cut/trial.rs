//! One block at A+1, executed without a vote.
//!
//! The four seats compare these values before any of them votes. The path is the one of the
//! executor: the parent from the audited archive, the ordinary payload assembly, the ordinary
//! canonical decode, the ordinary validation and the ordinary result. It does not use the
//! executor thread, because that thread executes only an available body, and an available body
//! needs the signature of a committee member. Nothing here takes a key.
//!
//! A+1 carries a certificate of A, and several valid ones can exist: each seat keeps the one
//! that it received. So the certificate is an input. All seats use one proof file of A for the
//! trial. In the real run the proposer decides, and every voter verifies its certificate.
//!
//! Some transactions make a valid block that must not become A+1. After A+1 is final, the four
//! validators sign the State that it left, and the converter refuses a State with other changes
//! than one log entry. So the trial refuses a transaction that runs a trigger, a block that
//! changes a table of that comparison, and a transaction that a lane would carry.
//!
//! Between the execution and its vote a seat also makes the context record of the block and its
//! FASTPQ source. The trial makes both in memory and drops them.
//!
//! The executed overlay is dropped, which rolls it back. The trial writes no block, no record
//! and no snapshot, and it sends no event.

use super::*;
use crate::{
    block::{BlockValidationError, ValidBlock},
    execution_attempt::{
        PolicyDecodeControls, kura_read_attempt_error, prepared_signature_block_attempt_error,
    },
    query::native_context_archive::NativeContextArchiveError,
    runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH,
    smartcontracts::isi::sccp::keepalive::ProgressClock,
    state::{
        NativeLaneStateProof, StateBlock, StateView,
        asset_uid::binding_custody::retry::BindingPreparations,
        world_projection::world_state_accumulator::world_state_cut::{CutError, OriginalSealError},
    },
    sumeragi::{
        certified_chain::{
            ParentServiceError, ParentServicePreparation, SuccessorContextPreparation,
        },
        commitment::{encode_result_preimage, execution_result, result_of_preimage},
        lanes::{
            ProposalReadScope,
            merge::{MergeError, NoLanes, expand_for_validation},
            routing::{GLOBAL_LANE, RoutingSnapshot},
            step::LaneStepError,
        },
        network_topology::Topology,
        payload::{self, Assembly, MergeProposal, PayloadError},
        schedule::ScheduledConfig,
        threads::sumeragi_thread_builder,
    },
    tx::AcceptedTransaction,
};
use iroha_allocation::{ChargedBuffer, ChargedBufferError};
use iroha_crypto::HashOf;
use iroha_data_model::{
    block::{
        BlockHeader, PreparedSignedBlockSignaturesDecode, execution_output::TransactionRejectionRef,
    },
    sumeragi_finality::{KeyedStateRoot, SumeragiFinalityProof},
    transaction::SignedTransaction,
};
use iroha_model_base::state_path::StatePath;
use iroha_sumeragi::{
    message::BlockHeader as CoreHeader, preimage::payload_hash, types::ControlWitness,
};
use ivm::error::ExecutionDeferral;
use mv::{Key, Value, storage::StorageReadOnly};
use sha2::{Digest as _, Sha256};
use std::{borrow::Cow, error::Error as _, fmt::Display};

#[cfg(test)]
mod tests;

/// What one trial of A+1 gives.
///
/// Seats with the same State, transactions in the same order, time and proof file of A get equal
/// values. Compare `proof_sha256` first: with another valid proof file of A, `block`, `result`
/// and possibly `world_state_root` differ although the States are equal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TairaCutTrial {
    /// SHA-256 of the canonical proof file of A that this trial used. It says nothing about the
    /// State.
    pub proof_sha256: [u8; 32],
    /// Hash of the block header.
    pub block: HashOf<BlockHeader>,
    /// Result that a vote for this block would certify.
    pub result: [u8; 32],
    /// World root before the block: the root of the State at A. The only value here that does
    /// not depend on the proof file, the transactions or the time.
    pub parent_world_state_root: KeyedStateRoot,
    /// World root after the block.
    pub world_state_root: KeyedStateRoot,
    /// Index and reason of every transaction that the block carries but rejects.
    pub rejected: Vec<(usize, String)>,
}

impl PreparedTairaCut {
    /// Execute one block at A+1 without a vote, as a value to compare between the seats.
    ///
    /// `proof_of_a` is the one proof file of A that all seats use for the trial. It need not be
    /// the file in the archive of this seat. It is verified under the committee of A, and it must
    /// certify the audited block and result of A. `transactions` keep their order. `time_ms` is
    /// the block time that the seats agreed on. It may lie in the past: the clock of this machine
    /// decides nothing. Nothing is committed, stored or sent, no key is used, and a later call
    /// starts again from the State at A.
    ///
    /// The real A+1 has another result: its time is the clock of its proposer, and its certificate
    /// of A is the one of its proposer. Neither A+1 nor A+2 may need a beacon pulse, because the
    /// run has no beacon signer. [`prepare_at_taira_cut`] refuses such an A.
    ///
    /// The context record and the FASTPQ source that a seat makes before its vote are made too,
    /// and dropped. [`Self::recording_time`] tells how long that took. Without a FASTPQ source a
    /// seat votes all the same, so a missing one is no refusal here either.
    ///
    /// Only A+1 is executed here. What the State does at the start of A+2 is not tried.
    ///
    /// # Errors
    /// A State or a store above A, a proof that is no valid proof of the audited A, no
    /// transaction, a transaction that belongs to a lane or runs a trigger, a block time below
    /// the earliest one that the parent and the transactions allow, a block that the ordinary
    /// validation refuses or that changes a table which the validators compare after A+1, a block
    /// whose context record is refused, for example above its size limit, or a local resource
    /// refusal. After "the execution panicked" the caller must drop this value and the State: the
    /// ordinary executor restarts in that case too.
    pub fn trial(
        &mut self,
        proof_of_a: &SumeragiFinalityProof,
        transactions: Vec<SignedTransaction>,
        time_ms: u64,
    ) -> Result<TairaCutTrial, NodeError> {
        let archived = self.archived.height();
        if self.applied()? != archived {
            return Err(refused(format!(
                "a trial of the Taira cut needs the State exactly at height {archived}"
            )));
        }
        let certified = self
            .state
            .kura()
            .taira_cut_tip_from(proof_of_a)
            .map_err(|error| {
                trial_error(kura_read_attempt_error(error, |error| {
                    format!("the proof file does not prove the archived block A: {error}")
                }))
            })?;
        let budget = self.state.ivm_execution_budget();
        let parent = ParentServicePreparation::certified_parent_carrier(&certified, &budget)
            .map_err(|error| trial_error(parent_refusal(error)))?;
        let (made, recording) = Unvoted {
            state: &self.state,
            contexts: &self.contexts,
            crypto: &self.crypto,
            instance: self.identity.instance,
            root_scope: self.identity.root_scope,
            genesis_account: &self.genesis_account,
            consensus_mode: ConsensusMode::Npos,
            certified: Some(&certified),
            proof_sha256: proof_digest(proof_of_a).map_err(trial_error)?,
        }
        .run(&parent, transactions, time_ms)?;
        self.recording = recording;
        Ok(made)
    }

    /// How long the last successful [`Self::trial`] took for the context record and the FASTPQ
    /// source. The time of the trial includes it. No two seats need the same time, so it is no
    /// value to compare.
    #[must_use]
    pub const fn recording_time(&self) -> Duration {
        self.recording
    }
}

/// SHA-256 of the canonical bytes of a proof, which are the bytes of its file.
fn proof_digest(proof: &SumeragiFinalityProof) -> Result<[u8; 32], Attempt<String>> {
    let bytes = norito::encode_canonical(proof).map_err(refuse)?;
    Ok(Sha256::digest(bytes).into())
}

/// One execution on the tip of a State. It holds no key and keeps nothing.
struct Unvoted<'a> {
    state: &'a State,
    /// Makes the context record. Nothing is published to it.
    contexts: &'a NativeContextArchive,
    crypto: &'a BlsCrypto,
    instance: Hash32,
    root_scope: SumeragiRootScope,
    genesis_account: &'a AccountId,
    consensus_mode: ConsensusMode,
    /// The decision of A whose certificate the block carries. `None` for a parent that is a
    /// current block and brings its own certificate.
    certified: Option<&'a Arc<TairaSourceAnchorV1>>,
    /// Digest of the proof that certifies the parent.
    proof_sha256: [u8; 32],
}

impl Unvoted<'_> {
    /// [`Self::execute`] on a thread of its own, which ends before this returns.
    ///
    /// Block execution needs the stack size of the consensus threads. The status registers of
    /// the process stay unchanged, as in an isolated replay.
    fn run(
        &self,
        parent: &SignedBlock,
        transactions: Vec<SignedTransaction>,
        time_ms: u64,
    ) -> Result<(TairaCutTrial, Duration), NodeError> {
        std::thread::scope(|scope| {
            sumeragi_thread_builder("sumeragi-cut-trial")
                .spawn_scoped(scope, move || {
                    let _observations = crate::status::isolate_replay_observations();
                    self.execute(parent, transactions, time_ms)
                })
                .map_err(NodeError::ExecutorStart)?
                .join()
                .unwrap_or_else(|_| Err(refuse("the execution panicked")))
                .map_err(trial_error)
        })
    }

    /// Assemble the block as a proposer does, then execute it as a voter does.
    fn execute(
        &self,
        parent: &SignedBlock,
        transactions: Vec<SignedTransaction>,
        time_ms: u64,
    ) -> Result<(TairaCutTrial, Duration), Attempt<String>> {
        let view = self.state.view();
        let tip = view
            .native_execution_tip()
            .filter(|tip| tip.iroha_hash() == parent.hash())
            .ok_or_else(|| refuse("the parent is not the tip of the State"))?;
        let schedule = view.world().consensus_schedule().clone();
        let scheduled = schedule
            .ready(tip.height().saturating_add(1))
            .map_err(refuse)?;
        require_lane_zero(&view, &transactions, tip.height())?;
        let mut parent_service = ParentServicePreparation::default();
        parent_service
            .prepare(&view, tip.height())
            .map_err(parent_refusal)?;
        if let Some(certified) = self.certified {
            parent_service
                .certify_parent_at_cut(&view, certified)
                .map_err(parent_refusal)?;
        }
        parent_service
            .prepare_producer_copy(&view, parent, self.state.pipeline_parallelism().pool())
            .map_err(parent_refusal)?;
        drop(view);
        let payload = self.assemble(parent, scheduled, &parent_service, transactions, time_ms)?;
        self.validate(tip, scheduled, parent_service, &payload, time_ms)
    }

    /// The canonical payload of the block, exactly at the agreed time.
    ///
    /// It takes nothing from the local queue for data availability, which can differ by seat.
    fn assemble(
        &self,
        parent: &SignedBlock,
        scheduled: &ScheduledConfig,
        parent_service: &ParentServicePreparation,
        transactions: Vec<SignedTransaction>,
        time_ms: u64,
    ) -> Result<Vec<u8>, Attempt<String>> {
        // The ordinary validation below checks every signature and limit at the block time.
        let accepted = transactions
            .into_iter()
            .map(|transaction| AcceptedTransaction::new_unchecked(Cow::Owned(transaction)))
            .collect::<Vec<AcceptedTransaction<'static>>>();
        let proposed_time = Duration::from_millis(time_ms);
        let block = payload::assemble_with_parent_service(
            self.state,
            Assembly {
                parent,
                view: 0,
                cadence: Duration::from_millis(scheduled.params.block_time_ms),
                proposed_time,
            },
            &accepted,
            &MergeProposal::default(),
            Some(parent_service),
            false,
        )
        .map_err(payload_refusal)?;
        // The assembly moves a time below the floor up to it. The seats agreed on one time.
        let earliest = block.header().creation_time();
        if earliest != proposed_time {
            return Err(refuse(format!(
                "the earliest possible block time is {} ms, not the agreed {time_ms} ms",
                earliest.as_millis()
            )));
        }
        payload::encode(&block).map_err(payload_refusal)
    }

    /// Decode and execute the payload in the order of the executor.
    fn validate(
        &self,
        tip: NativeExecutionTip,
        scheduled: &ScheduledConfig,
        mut parent_service: ParentServicePreparation,
        payload: &[u8],
        time_ms: u64,
    ) -> Result<(TairaCutTrial, Duration), Attempt<String>> {
        let height = tip.height().saturating_add(1);
        let budget = self.state.ivm_execution_budget();
        let mut source = ChargedBuffer::new(payload.len(), &budget).map_err(refuse)?;
        source.append(payload).map_err(refuse)?;
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&budget)
            .map_err(|error| prepared_signature_block_attempt_error(error, |reason| reason))?;
        let block = payload::decode_prepared(&source, &mut decoder).map_err(payload_refusal)?;
        // No body was made available and nobody proposed, so the header names no row table and
        // the first member. The execution reads neither.
        let header = CoreHeader {
            instance: self.instance,
            epoch: scheduled.height_config().map_err(refuse)?.epoch.id,
            height,
            origin_view: 0,
            parent_hash: tip.core_hash(),
            parent_result: tip.result(),
            payload_hash: payload_hash(self.crypto, payload),
            availability_digest: Hash32::ZERO,
            payload_len: u32::try_from(payload.len()).map_err(refuse)?,
            proposer: 0,
            skipped_leaders: Vec::new(),
            control_witness: ControlWitness::empty(),
        };

        let view = self.state.view();
        // A voter needs this reading of the due work. Its age does not matter here: that check
        // compares the block time with the local clock.
        if self.root_scope == SumeragiRootScope::Global {
            let _clock = ProgressClock::capture_on_global_root(
                view.world(),
                Some(tip.creation_time_ms()),
                height,
                time_ms,
            )
            .map_err(refuse)?;
        }
        let pool = self.state.pipeline_parallelism().pool();
        let inputs = ValidBlock::gate_inputs_before_validation(&block, &view, pool.as_deref());
        parent_service
            .prepare_original_proposal_qc(&view, &block, inputs.as_ref(), pool.as_deref())
            .map_err(parent_refusal)?;
        let held = inputs
            .map(crate::tx::BlockInputsChecked::into_refusals)
            .unwrap_or_default();
        drop(view);
        let mut successor = SuccessorContextPreparation::default();
        successor.adopt_parent(&parent_service);
        // The payload has no merge section, so no lane store is asked.
        let expansion = expand_for_validation(
            self.state,
            &block,
            &NoLanes,
            Duration::ZERO,
            &mut ProposalReadScope::new(),
            held,
        )
        .map_err(merge_refusal)?;
        let topology = Topology::new(
            scheduled
                .epoch
                .committee
                .iter()
                .map(|member| member.validator.clone())
                .collect::<Vec<_>>(),
        );
        let custody = self
            .state
            .world
            .sccp_committee_generations
            .allocation_budget();
        let bindings = BindingPreparations::try_new(custody).map_err(Attempt::Deferred)?;
        let policies = PolicyDecodeControls::try_new(custody).map_err(Attempt::Deferred)?;
        let (valid, overlay) = ValidBlock::validate_sumeragi_block(
            block,
            &topology,
            self.genesis_account,
            Duration::from_millis(scheduled.params.block_time_ms),
            self.consensus_mode,
            self.root_scope,
            expansion,
            &header,
            payload,
            self.state,
            None,
            &bindings,
            Some(&parent_service),
            &mut successor,
            &policies,
        )
        .unpack(|_| {})
        .map_err(|(_, error)| validation_refusal(*error))?;
        self.conclude(&valid, overlay)
    }

    /// The result that the executor would hand to a vote, and the time for the records that it
    /// makes before. The overlay ends here, uncommitted.
    fn conclude(
        &self,
        valid: &ValidBlock,
        mut overlay: Box<StateBlock<'_>>,
    ) -> Result<(TairaCutTrial, Duration), Attempt<String>> {
        let block: &SignedBlock = valid.as_ref();
        let rejected = rejections(block)?;
        if let Some(table) = changed_table(self.state.view().world(), overlay.world()) {
            return Err(refuse(format!(
                "the block changes the table {table}. The validators compare it with the State \
                 at A when A+1 is final, and they would refuse the State then"
            )));
        }
        let budget = self.state.ivm_execution_budget();
        overlay.take_sumeragi_lanes().map_err(|error| match error {
            LaneStepError::Deferred(original) => Attempt::Deferred(original),
            error => refuse(error),
        })?;
        let inputs = overlay.take_sumeragi_execution_inputs().map_err(refuse)?;
        let _config = inputs.get().schedule.applied_config().map_err(refuse)?;
        let mut witness = overlay
            .take_exec_witness()
            .ok_or_else(|| refuse("the execution witness is missing"))?;
        let lanes = NativeLaneStateProof::from_witness(&witness, &budget).map_err(refuse)?;
        let transition = overlay.seal_original_execution().map_err(|error| {
            let (OriginalSealError::Commitment(error) | OriginalSealError::Journal(error)) = error;
            match error {
                CutError::Deferred(original) => Attempt::Deferred(original),
                CutError::Invalid(reason) => refuse(reason),
            }
        })?;
        let verified = overlay
            .verified_valid_execution_output(valid)
            .map_err(refuse)?;
        let result = execution_result(
            &mut witness,
            verified,
            &transition,
            inputs,
            lanes,
            self.root_scope.into(),
        )
        .map_err(refuse)?;
        // The steps of the executor before a vote, in its order. They only fill memory. `publish`
        // would write the record, and nothing calls it here.
        let started = Instant::now();
        let pool = self.state.pipeline_parallelism().pool();
        let mut record = self
            .contexts
            .prepare(&overlay, block, &result, &witness)
            .map_err(record_refusal)?;
        self.contexts
            .prepare_amx_intents(&mut record, &overlay, block, &result, &witness)
            .map_err(record_refusal)?;
        self.contexts
            .prepare_fastpq_source(&mut record, block, &result, &witness, pool.as_deref())
            .map_err(record_refusal)?;
        let recording = started.elapsed();
        let preimage = encode_result_preimage(&result, &budget).map_err(refuse)?;
        let result = result_of_preimage(preimage.as_slice())
            .ok_or_else(|| refuse("the encoded result is malformed"))?;
        let made = TairaCutTrial {
            proof_sha256: self.proof_sha256,
            block: block.hash(),
            result: result.0,
            parent_world_state_root: transition.parent_world_state_root,
            world_state_root: transition.world_state_root,
            rejected,
        };
        Ok((made, recording))
    }
}

/// Refuse a transaction that no proposer takes into A+1 or A+2.
///
/// A proposer skips a young transaction whose route is another lane than 0. The trial builds its
/// block without the queue, and the rules of a block accept such a transaction, so nothing else
/// here sees it. The signer can decide the route, for example by the data space of its alias.
/// Each transaction can come into either block, so both heights count.
fn require_lane_zero(
    view: &StateView<'_>,
    transactions: &[SignedTransaction],
    tip: u64,
) -> Result<(), Attempt<String>> {
    let routing = RoutingSnapshot::of(view).map_err(Attempt::Deferred)?;
    let inputs = routing.inputs(view.world());
    for (index, transaction) in transactions.iter().enumerate() {
        let accepted = AcceptedTransaction::new_unchecked(Cow::Borrowed(transaction));
        for height in [tip.saturating_add(1), tip.saturating_add(2)] {
            let route = inputs.route(&accepted, height).map_err(Attempt::Deferred)?;
            if route != Some(GLOBAL_LANE) {
                let target =
                    route.map_or_else(|| "no lane".to_owned(), |lane| format!("lane {lane}"));
                return Err(refuse(format!(
                    "transaction {} belongs to {target} at height {height}, so no seat would \
                     propose it. Take another signer",
                    index + 1
                )));
            }
        }
    }
    Ok(())
}

/// Whether the converter compares this row of the contract storage: the receipt of operation 1,
/// the multisig accounts, their signers and the reserved names of old proposals.
fn compared_row(path: &str) -> bool {
    path == CERTIFICATE_PATH
        || path == "multisig/reservation"
        || [
            "multisig/account/",
            "multisig/signatory/",
            "multisig/reservation/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// The first table in which `after` differs from `before` and that the converter compares.
///
/// When A+1 is final, the four validators sign the State at A+1 as operation 4. Before that,
/// `verify_new_state` and `held` in `commission.rs` of `taira-verify-history` compare these
/// tables with the State at A and with the signed choices. A refusal there comes too late,
/// because nobody can go back. Here the same difference costs nothing.
///
/// This list and the one of those two functions belong together: change both. The comparison of
/// the manifests is stricter here: there only a replaced one is read.
fn changed_table(before: &impl WorldReadOnly, after: &impl WorldReadOnly) -> Option<&'static str> {
    fn equal<K: Key, V: Value + PartialEq>(
        before: &impl StorageReadOnly<K, V>,
        after: &impl StorageReadOnly<K, V>,
    ) -> bool {
        before.iter().eq(after.iter())
    }
    fn compared(world: &impl WorldReadOnly) -> impl Iterator<Item = (&StatePath, &Vec<u8>)> {
        world
            .smart_contract_state()
            .iter()
            .filter(|(path, _)| compared_row(path.as_ref()))
    }
    [
        (
            "contract_code",
            equal(before.contract_code(), after.contract_code()),
        ),
        (
            "contract_manifests",
            equal(before.contract_manifests(), after.contract_manifests()),
        ),
        (
            "contract_instances",
            equal(before.contract_instances(), after.contract_instances()),
        ),
        (
            "runtime_selection",
            before.runtime_selection() == after.runtime_selection(),
        ),
        (
            "runtime_definitions",
            equal(before.runtime_definitions(), after.runtime_definitions()),
        ),
        ("smart_contract_state", compared(before).eq(compared(after))),
    ]
    .into_iter()
    .find_map(|(table, equal)| (!equal).then_some(table))
}

/// Index and reason of every rejected transaction.
///
/// A transaction without a result is an error. So is one that ran a trigger: a trigger belongs
/// to somebody else and can change more than the transaction that fired it. If the trigger
/// failed, the transaction is rejected, and the reason names the trigger run.
fn rejections(block: &SignedBlock) -> Result<Vec<(usize, String)>, Attempt<String>> {
    let mut rejected = Vec::new();
    for index in 0..block.external_entrypoints_slice().len() {
        let (_, output) = u32::try_from(index)
            .ok()
            .and_then(|index| block.network_execution_output_at(index))
            .ok_or_else(|| refuse(format!("transaction {index} has no result")))?;
        match output.result().as_ref() {
            Err(reason) => rejected.push((index, reason_with_causes(reason))),
            Ok(steps) if steps.is_empty() => {}
            Ok(steps) => {
                let names = steps
                    .iter()
                    .map(|step| step.id.to_string())
                    .collect::<Vec<_>>();
                return Err(refuse(format!(
                    "transaction {} runs triggers in the same block: {}. Take one that runs none",
                    index + 1,
                    names.join(", ")
                )));
            }
        }
    }
    Ok(rejected)
}

/// The outer reason names only a class. The causes say what happened.
fn reason_with_causes(reason: TransactionRejectionRef<'_>) -> String {
    let mut text = reason.to_string();
    let mut cause = match reason {
        TransactionRejectionRef::Baseline(reason) => reason.source(),
        TransactionRejectionRef::C10(reason) => reason.source(),
    };
    while let Some(error) = cause {
        text.push_str(": ");
        text.push_str(&error.to_string());
        cause = error.source();
    }
    text
}

fn refuse(reason: impl Display) -> Attempt<String> {
    Attempt::Rejected(reason.to_string())
}

fn trial_error(error: Attempt<String>) -> NodeError {
    match error {
        Attempt::Deferred(original) => NodeError::Deferred(original),
        Attempt::Rejected(reason) => refused(format!("the trial of A+1 is refused: {reason}")),
    }
}

fn parent_refusal(error: ParentServiceError) -> Attempt<String> {
    match error {
        ParentServiceError::Deferred(original) => Attempt::Deferred(original),
        error => refuse(error),
    }
}

/// A lack of memory stays a deferral, as in the executor. Every other cause is a refusal.
fn record_refusal(error: NativeContextArchiveError) -> Attempt<String> {
    match error {
        NativeContextArchiveError::Allocation(ChargedBufferError::Admission(original)) => {
            Attempt::Deferred(original.into())
        }
        NativeContextArchiveError::Allocation(ChargedBufferError::Allocator { .. }) => {
            Attempt::Deferred(ExecutionDeferral::AllocationUnavailable.into())
        }
        error => refuse(format!(
            "the context record of the block cannot be made: {error}"
        )),
    }
}

fn payload_refusal(error: PayloadError) -> Attempt<String> {
    match error {
        PayloadError::RoutingDeferred(original)
        | PayloadError::DecodeResource(original)
        | PayloadError::SccpForgeryDeferred(original) => Attempt::Deferred(original),
        error => refuse(error),
    }
}

fn merge_refusal(error: MergeError) -> Attempt<String> {
    match error {
        MergeError::RoutingDeferred(original) | MergeError::ResourceDeferred(original) => {
            Attempt::Deferred(original)
        }
        error => refuse(error),
    }
}

fn validation_refusal(error: BlockValidationError) -> Attempt<String> {
    match error {
        BlockValidationError::ExecutionDeferred(original) => Attempt::Deferred(original),
        error => refuse(error),
    }
}
