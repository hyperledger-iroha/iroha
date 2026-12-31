#!/usr/bin/env python3
"""Check Rust reducer, ordered persistence, barrier, worker and storage correspondence.

Whole queue and barrier rules and selected kernel branches are matched by rustc
against their Lean renderings. The enclosing production methods and their
connecting calls are pinned through the Sumeragi reviewed-source manifest.
"""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import subprocess

import sumeragi_kura_append_rules as kura_append
import sumeragi_kura_durability_rules as kura_disk
from sumeragi_rust_source import _declaration, _scope, _source_code, _token_pattern, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
MODEL = "Sumeragi.DriverPipeline"
CORE = "crates/iroha_sumeragi/src"
NODE = "crates/iroha_core/src/sumeragi"
MACHINE = f"{CORE}/machine/mod.rs"
ROUND = f"{CORE}/machine/round.rs"
PROPOSAL = f"{CORE}/machine/proposal.rs"
SYNC = f"{CORE}/machine/sync.rs"
TYPES = f"{CORE}/types.rs"
HASH = "crates/iroha_crypto/src/hash.rs"
VOTES = f"{CORE}/machine/votes.rs"
TIMEOUT = f"{CORE}/machine/timeout.rs"
RESTART = f"{CORE}/machine/restart.rs"
TIMERS = f"{CORE}/machine/timers.rs"
DRIVER = f"{NODE}/driver/mod.rs"
INGRESS = f"{NODE}/driver/ingress.rs"
INTAKE = f"{CORE}/machine/intake.rs"
PREPARE_REPLAY = f"{CORE}/machine/prepare_replay.rs"
CRYPTO = f"{CORE}/crypto.rs"
MESSAGE = f"{CORE}/message.rs"
PREIMAGE = f"{CORE}/preimage.rs"
PERSIST = f"{NODE}/driver/persist.rs"
LANE_RUNNER = f"{NODE}/lanes/runner.rs"
LANE_STARTUP = f"{NODE}/lanes/runner/startup.rs"
EXEC = f"{NODE}/driver/exec.rs"
EXECUTOR = f"{NODE}/executor.rs"
TAIRA_RESUME = f"{NODE}/certified_chain/taira_resume.rs"
PUBLICATION = f"{NODE}/executor/publication.rs"
PREPARATION = f"{NODE}/executor/preparation.rs"
REPLAY = f"{NODE}/executor/replay.rs"
EXECUTOR_WORKER = "impl <'s> Worker<'s>"
BARRIER = f"{NODE}/driver/barrier.rs"
NODE_GATE = f"{NODE}/driver/node_gate.rs"
RECORDS = f"{NODE}/records.rs"
STARTUP = f"{NODE}/driver/startup.rs"
FS = "crates/iroha_fs/src"

_BINDINGS = {
    "crates/iroha_crypto/src/lib.rs": ("mod hash;", "pub use hash::*;"),
    HASH: ("type Blake2b256 = Blake2b<U32>;",),
    f"{CORE}/lib.rs": ("pub mod api;", "mod machine;", "pub mod prepare_admission;", "pub mod crypto;", "pub mod safety;",
                       "pub mod topology;", "pub mod types;", "pub mod message;", "pub mod preimage;"),
    MESSAGE: ("vote_content! { Vote, Qc }",),
    MACHINE: ("mod intake;", "mod prepare_replay;", "mod timeout;", "mod timers;", "mod restart;", "mod votes;", "mod proposal;", "mod round;", "mod sync;", "mod control;"),
    SYNC: ("use super::{Core, MAX_WANTS, Via, Want};",),
    f"{CORE}/types.rs": ("pub type ValidatorIndex = u32;", "mod control_witness;",
                         "pub use control_witness::{ControlWitness, MAX_CONTROL_WITNESS_BYTES};"),
    "crates/iroha_core/src/lib.rs": ("#[cfg_attr(test, deny(clippy::large_stack_arrays))] pub mod sumeragi;",),
    f"{NODE}/mod.rs": ("pub mod driver;", "pub mod records;", "pub mod node;", "pub mod crypto;", "pub mod executor;", "pub mod lanes;"),
    f"{NODE}/lanes/mod.rs": ("pub mod runner;", "pub mod step;"),
    LANE_RUNNER: ("mod startup;",),
    EXECUTOR: ("pub(crate) mod publication;", "mod preparation;", "mod replay;"),
    DRIVER: ("pub mod ingress;", "pub mod barrier;", "pub mod persist;", "pub mod exec;", "mod startup;", "pub mod serve;", "mod node_gate;"),
}

# Every model renderer in this group supplies the complete method definition.
_RULES = {
    "replayThreshold": (TYPES, None, "pub const fn fault_threshold("),
    "replayQuorum": (TYPES, None, "pub const fn quorum("),
    "replaySlots": (f"{CORE}/api.rs", None, "pub(crate) const fn prepare_replay_slots("),
    "replayBound": (f"{CORE}/api.rs", "Footprint", "pub fn bound(n: usize,"),
    "replayFootprint": (MACHINE, "Core", "fn footprint("),
    "replayRecover": (PREPARE_REPLAY, "Core", "pub(super) fn recover_prepare("),
    "replayRetain": (PREPARE_REPLAY, "Core", "pub fn retain_first_prepare("),
    "replayStored": (PREPARE_REPLAY, "Core", "fn stored_prepare("),
    "replayAck": (DRIVER, "Kernel", "fn acknowledge_dispatched_prepare("),
    "replayDispatch": (PREPARE_REPLAY, "Core", "pub fn dispatched_prepare("),
    "replayAccept": (PREPARE_REPLAY, "Core", "pub fn acknowledge_prepare("),
    "replayRequest": (PREPARE_REPLAY, "Core", "pub fn request_prepare_replay("),
    "replayRetire": (PREPARE_REPLAY, "Core", "pub(super) fn retire_prepare_replay("),
    "replayIntake": (PREPARE_REPLAY, "Core", "pub(super) fn receive_prepare_replay("),
    "replayBroadcast": (PREPARE_REPLAY, "Core", "pub(super) fn replay_prepare("),
    "bitmapGet": (TYPES, "Bitmap", "pub fn get(&self, index: ValidatorIndex) -> bool"),
    "bitmapCount": (TYPES, "Bitmap", "pub fn count_ones(&self)"),
    "bitmapIndexOf": (TYPES, None, "pub(crate) fn index_of(position: usize)"),
    "routeVerifyQC": (CRYPTO, "impl <'a> Verifier<'a>", "pub fn verify_qc("),
    "routeRecommitCandidate": (f"{CORE}/safety.rs", None, "pub fn recommit_candidate("),
    "delayedWant": (SYNC, "Core", "pub(super) fn want("),
    "delayedNeeded": (MACHINE, "Core", "fn needed_bodies("),
    "delayedPrune": (MACHINE, "Core", "fn prune_bodies("),
    "feedbackTake": (EXEC, "ExecSched", "pub fn take_events("),
    "feedbackHalt": (MACHINE, "Core", "fn halt("),
    "checkAnchoring": (INTAKE, "Core", "pub(super) fn check_anchoring("),
    "maybeExecute": (PROPOSAL, "Core", "pub(super) fn maybe_execute("),
    "executorPrepareEntry": (EXECUTOR, "impl Executor for StateExecutor", "fn prepare( &mut self, block: &AvailableBody, commit_qc:"),
    "executorPrepareCall": (EXECUTOR, "StateExecutor", "fn prepare_with_origin( &mut self, block: &AvailableBody, commit_qc:"),
    "executorParentApplied": (EXECUTOR, EXECUTOR_WORKER, "fn parent_applied("),
    "executorPublicationPending": (EXECUTOR, EXECUTOR_WORKER, "fn publication_pending("),
    "executorPublicationHashes": (kura_append.WITNESSED, "WitnessedBlock", "pub(super) fn publication_hashes("),
    "executorStage": (kura_append.STORE, "Staging", "pub fn stage("),
    "executorAdmission": (EXECUTOR, None, "fn require_body_admission("),
    "executorCall": (EXECUTOR, "StateExecutor", "fn call<T>("),
    "executorCommit": (EXECUTOR, "impl Executor for StateExecutor", "fn commit( &mut self, block: &AvailableBody, commit_qc:"),
    "executorPending": (EXECUTOR, "PendingCommit", "fn matches("),
    "executorWorkerCommit": (EXECUTOR, EXECUTOR_WORKER, "fn commit( &mut self, block: &AvailableBody, qc:"),
    "executorCommitWith": (EXECUTOR, EXECUTOR_WORKER, "fn commit_with("),
    "executorCommitInner": (EXECUTOR, EXECUTOR_WORKER, "fn commit_inner("),
    "executorFinish": (EXECUTOR, EXECUTOR_WORKER, "fn finish_commit("),
    "applyEnqueue": (EXEC, "ExecSched", "pub fn commit(&mut self, block:"),
    "applyStep": (EXEC, "ExecSched", "fn commit_step("),
    "applyRetryReady": (EXEC, "ExecSched", "fn commit_retry_ready("),
    "applyRecoveryRefusal": (EXEC, "ExecDone", "fn into_recovery_refusal("),
    "commitInstallTrusted": (MACHINE, "Via", "fn trusted(self)"),
    "commitInstallSources": (MACHINE, "Core", "fn signer_keys(&self, qc:"),
    "commitInstallKeys": (TYPES, "Committee", "pub fn keys_of(&self, bitmap:"),
    "commitInstallBody": (ROUND, "Core", "pub(super) fn install_commit("),
    "commitFlushPending": (ROUND, "Core", "pub(super) fn flush_pending_apply("),
    "noticeUpdates": (ROUND, "Core", "fn applied_config_updates("),
    "noticeContains": (TYPES, "EpochConfig", "pub fn contains(&self, height:"),
    "noticeEpochFollows": (TYPES, "EpochConfig", "pub fn follows(&self, previous:"),
    "noticeConfigFollows": (TYPES, "HeightConfig", "pub fn follows(&self, previous:"),
    "noticeAuthority": (TYPES, "HeightConfig", "pub fn same_authority("),
    "receiveKernel": (DRIVER, "Kernel", "pub fn receive(&mut self, from: PublicKey, msg: WireMessage, class:"),
    "admitPeer": (DRIVER, None, "pub fn admit_message("),
    "deliverWire": (DRIVER, "DriverHandle", "pub fn deliver(&self, from: &PublicKey, frame:"),
    "ingressClass": (INGRESS, None, "pub fn lane(class:"),
    "ingressPop": (INGRESS, "Ingress", "pub fn pop(&mut self)"),
    "lanePush": (INGRESS, "Lane", "fn push(&mut self, from: PublicKey, msg: WireMessage, cap:"),
    "lanePop": (INGRESS, "Lane", "fn pop(&mut self)"),
    "receiveOnVote": (VOTES, "Core", "pub(super) fn on_vote("),
    "receiveCurrent": (INTAKE, "Core", "fn on_current("),
    "receiveSameValue": (VOTES, None, "fn same_value("),
    "receiveVerifyVote": (CRYPTO, "impl <'a> Verifier<'a>", "pub fn verify_vote("),
    "receiveVerifyKey": (CRYPTO, "impl <'a> Verifier<'a>", "fn key("),
    "poolGet": (VOTES, "Pools", "pub(super) fn get("),
    "poolPut": (VOTES, "Pools", "pub(super) fn insert("),
    "poolMatching": (VOTES, "Pools", "fn matching("),
    "poolSeen": (VOTES, "Pools", "fn signers_in_view("),
    "poolSameValue": (VOTES, None, "fn same_value("),
    "poolSameHeight": (MACHINE, "Core", "fn same_height("),
    "receivePreimage": (PREIMAGE, None, "pub fn vote_preimage("),
    "receiveSigningPrefix": (PREIMAGE, None, "fn signing_prefix("),
    "receiveEpoch": (PREIMAGE, None, "fn put_epoch("),
    "receiveKindByte": (MESSAGE, "VoteKind", "pub const fn byte(self) -> u8"),
    "receiveHashBytes": (f"{CORE}/types.rs", "Hash32", "pub const fn as_bytes(&self) -> &[u8; 32]"),
    "poolInsert": (VOTES, "Core", "pub(super) fn pool_insert("),
    "poolTryForm": (VOTES, "Core", "fn try_form_qc("),
    "poolFormQC": (CRYPTO, None, "pub fn form_qc("),
    "poolAggregate": (CRYPTO, None, "fn aggregate_certificate("),
    "wireInstance": (f"{CORE}/message.rs", "WireMessage", "pub fn instance(&self) -> &Hash32"),
    "wireTag": (f"{CORE}/message.rs", "WireMessage", "pub fn wire_tag(&self)"),
    "wireTrafficClass": (f"{CORE}/message.rs", "WireMessage", "pub fn traffic_class(&self)"),
    "wireClassOfTag": (f"{CORE}/message.rs", None, "fn class_of_tag(tag: u32)"),
    "transportFrame": (f"{NODE}/driver/serve.rs", None, "pub fn frame(msg: &WireMessage)"),
    "transportContain": (DRIVER, None, "fn contained(what:"),
    "physicalSend": (DRIVER, "impl <N: Net> Net for NodeNet<N>", "fn send(&self, to: &PublicKey, frame: &Frame)"),
    "wrapBackpressure": (DRIVER, None, "fn gate_send("),
    "enterTransportGate": (NODE_GATE, "NodeGate", "pub(crate) fn enter("),
    "voteRoute": (VOTES, "Core", "pub(super) fn route("),
    "castVote": (VOTES, "Core", "pub(super) fn cast_vote("),
    "tryCommitVote": (VOTES, "Core", "pub(super) fn try_commit("),
    "coreSendVote": (MACHINE, "Core", "fn send("),
    "coreBroadcastVote": (MACHINE, "Core", "fn broadcast("),
    "voteMyIndex": (MACHINE, "Core", "fn my_index("),
    "voteMemberKey": (MACHINE, "Core", "fn member_key("),
    "voteProxyTail": (f"{CORE}/topology.rs", "Round", "pub fn proxy_tail("),
    "voteCommitteeGet": (f"{CORE}/types.rs", "Committee", "pub fn get(&self, index: ValidatorIndex) -> Option<&PublicKey>"),
    "voteUsizeIndex": (f"{CORE}/types.rs", None, "pub(crate) fn usize_of("),
    "localKey": (MACHINE, "Core", "fn is_local_key("),
    "timeoutRecipients": (MACHINE, "Core", "fn members_except_me("),
    "nextInput": (DRIVER, "Kernel", "pub fn next_input("),
    "kernelWake": (DRIVER, "Kernel", "pub fn next_wakeup("),
    "coreWakeup": (TIMERS, "Core", "pub fn next_wakeup("),
    "deadlineTable": (TIMERS, "Core", "pub(super) fn deadlines("),
    "messagePayloadBytes": (BARRIER, None, "pub fn message_payload_bytes("),
    "payloadBytes": (BARRIER, None, "fn payload_bytes("),
    "gated": (BARRIER, None, "pub fn gated("),
    "droppable": (BARRIER, None, "pub fn droppable("),
    "persisting": (BARRIER, "Barrier", "pub fn persisting("),
    "superseded": (BARRIER, "Barrier", "pub fn superseded("),
    "admit": (BARRIER, "Barrier", "pub fn admit("),
    "hold": (BARRIER, "Barrier", "fn hold("),
    "release": (BARRIER, "Barrier", "pub fn release("),
    "queueNew": (PERSIST, "PersistQueue", "pub fn new(backoff:"),
    "queuePush": (PERSIST, "PersistQueue", "pub fn push("),
    "pushRecord": (PERSIST, "PersistQueue", "pub fn push_record("),
    "queuedRecord": (PERSIST, "PersistQueue", "fn queued_record("),
    "queueNext": (PERSIST, "PersistQueue", "pub fn next("),
    "queueDone": (PERSIST, "PersistQueue", "pub fn done("),
    "queueFailed": (PERSIST, "PersistQueue", "pub fn failed("),
    "backoffDelay": (PERSIST, "Backoff", "pub fn delay("),
}

_BACKEND_IMPL = """impl <N, R, B, K, C, E> {owner}<N, R, B, K, C, E> where
    N: Net + 'static, R: RecordStore + 'static, B: BodyStore + 'static,
    K: BlockStore + 'static, C: Clock + 'static, E: Executor + 'static,"""

# The Apple helper branch is selected only for its explicit vendor cfg and file
# path. Match the unmasked original literals with rustc as well as their ownership.
_BINDING_TOKENS = {
    "bitmapMaxCommittee": (TYPES, "pub const MAX_COMMITTEE_SIZE: usize = 1024;"),
    "qcHashDomain": (PREIMAGE, 'pub const TAG_QC: &[u8] = b"sumeragi/qc";'),
    "blockHashDomain": (PREIMAGE, 'pub const TAG_BLOCK: &[u8] = b"sumeragi/block";'),
    "platformUnix": (f"{FS}/lib.rs", '#[cfg(unix)] #[path = "unix.rs"] mod platform;'),
    "windowsOwner": (f"{FS}/lib.rs", "#[cfg(windows)] pub mod windows;"),
    "platformWindows": (f"{FS}/lib.rs", "#[cfg(windows)] use windows as platform;"),
    "platformApple": (f"{FS}/unix.rs", '#[cfg(target_vendor = "apple")] #[path = "apple_sync.rs"] pub(super) mod apple_sync;'),
    "barrierCommand": (f"{FS}/apple_sync.rs", "const F_BARRIERFSYNC: i32 = 85;"),
    "recordExtension": (RECORDS, 'const RECORD_EXTENSION: &str = "record";'),
    "tmpSuffix": (RECORDS, 'const TEMP_SUFFIX: &str = "tmp";'),
}

_WORKER_NEW = """fn new(driver: Driver<N, R, B, K, C, E>, config: DriverConfig, start: DriverStart,)
    -> Result<(Self, Option<RetirementJob>), DriverError> {
    let (admitted, retirement) = WorkerAdmission::new(&driver, &config, &start)?;
    Ok((Self::from_admission(driver, config, start, admitted), retirement,)) }"""

# These complete items are reviewed source anchors. Their opaque helper calls,
# filesystem and worker scheduling are interfaces to the proofs.
_WIRING = {
    # The import is an independently verified initial condition for the ordinary driver.
    # Bind the actual branches that can supply its tip, record bytes and first parent root.
    "approvedContinuity": (f"{NODE}/node/adoption.rs", None, "pub(super) fn continuity("),
    "approvedActivation": (f"{NODE}/node/adoption.rs", "Continuity", "pub(super) fn confirm("),
    "approvedInit": (f"{NODE}/node/adoption.rs", None, "pub(super) fn init("),
    "approvedTip": ("crates/iroha_core/src/state/native_execution_tip.rs", "NativeExecutionTip", "pub(crate) fn approved_predecessor("),
    "approvedSnapshot": ("crates/iroha_core/src/state/keyed_state/recovery.rs", "State", "fn authenticated_snapshot_header("),
    "approvedContext": (TAIRA_RESUME, None, "pub(super) fn taira_root("),
    "approvedBoundary": (f"{NODE}/certified_chain/taira_prefix.rs", "ArchiveBoundary", "pub(super) fn check("),
    "approvedSource": (f"{NODE}/certified_chain/taira_prefix.rs", None, "pub(super) fn checked_root<'h>("),
    "approvedExecution": (EXECUTOR, EXECUTOR_WORKER, "fn prepare_original_result("),
    "restartReplayRange": (f"{NODE}/node.rs", None, "fn prepare_with_checkpoint_writer_inner("),
    "restartGenesis": (f"{NODE}/node.rs", None, "fn prepare_genesis("),
    "restartReplayState": (f"{NODE}/node.rs", None, "fn prepare_restored("),
    # An isolated replay must retain the copied lane root and a certified successor.
    "restartArchivedSuffix": (f"{NODE}/node.rs", "IsolatedSource", "fn admits_archived_suffix("),
    "restartCurrentIdentity": (f"{NODE}/node.rs", None, "fn restored_current_identity("),
    "restartTairaIdentity": (f"{NODE}/node.rs", None, "fn restored_taira_identity("),
    "restartReplayWorker": (REPLAY, "impl Worker<'_>", "fn replay_with_encoder("),
    "restartReplayRetire": (REPLAY, "impl Worker<'_>", "fn retire_completed_replay("),
    "routeSyncBuffer": (SYNC, "Core", "pub(super) fn process_sync_buffer("),
    "routeNextProposal": (INTAKE, "Core", "fn on_next_proposal("),
    "routeStatus": (INTAKE, "Core", "pub(super) fn on_status("),
    "routeCachedTC": (MACHINE, "Core", "fn verify_tc_cached("),
    "routeCheckTC": (CRYPTO, "impl <'a> Verifier<'a>", "pub fn verify_tc("),
    "routeCheckKnownTC": (CRYPTO, "impl <'a> Verifier<'a>", "pub fn verify_tc_with_verified_high_qc("),
    "routeCheckTCInner": (CRYPTO, "impl <'a> Verifier<'a>", "fn verify_tc_inner("),
    "routeCacheQC": (MACHINE, "Core", "fn cache_cert_qc("),
    "routeCacheHit": (MACHINE, "CertCache", "fn hit(&mut self, digest:"),
    "routeCacheContains": (MACHINE, "CertCache", "fn contains(&self, digest:"),
    "routeCacheInsert": (MACHINE, "CertCache", "fn insert(&mut self, digest:"),
    "routeCacheReset": (MACHINE, "CertCache", "fn reset(&mut self, cap:"),
    "routeFormTC": (TIMEOUT, "Core", "pub(super) fn try_form_tc("),
    "onTick": (TIMERS, "Core", "pub(super) fn on_tick("),
    "qcDigestEntry": (MESSAGE, "Qc", "pub fn digest(&self, crypto:"),
    "qcDigest": (PREIMAGE, None, "pub fn qc_digest("),
    "qcDigestPreimage": (PREIMAGE, None, "pub fn qc_digest_preimage("),
    "executorInstance": (TAIRA_RESUME, None, "pub(crate) fn authenticated_instance("),
    "executorRoot": (TAIRA_RESUME, None, "pub(crate) fn authenticated_root("),
    "executorTaira": (TAIRA_RESUME, None, "pub(super) fn taira_context("),
    "executorArchiveWire": (TAIRA_RESUME, None, "fn check_archived_wire("),
    "executorVerifyPrepared": (EXECUTOR, EXECUTOR_WORKER, "fn verify_prepared_certificate("),
    "executorWorkerOrigin": (EXECUTOR, EXECUTOR_WORKER, "fn prepare_with_origin( &mut self, block: &AvailableBody, qc:"),
    "executorEncoder": (EXECUTOR, EXECUTOR_WORKER, "fn prepare_with_encoder("),
    "executorOperations": (EXECUTOR, EXECUTOR_WORKER, "fn prepare_with_operations("),
    "executorEncodingFailure": (PREPARATION, None, "pub(super) fn encoding_failure("),
    "executorCertificateFailure": (PREPARATION, None, "pub(super) fn certificate_failure("),
    "executorBlockFailure": (PREPARATION, None, "pub(super) fn block_failure("),
    "executorServe": (EXECUTOR, EXECUTOR_WORKER, "fn serve(&mut self, request: Request)"),
    "executorPrepareInner": (EXECUTOR, EXECUTOR_WORKER, "fn prepare_inner("),
    "executorRefusal": (PUBLICATION, None, "pub(crate) fn original_refusal("),
    "executorRecovery": (PUBLICATION, None, "pub(super) fn original_recovery("),
    "readControlContext": (MACHINE, "Core", "pub fn control_work_context("),
    "appliedParentContext": (f"{CORE}/machine/control.rs", "Core", "pub(super) fn application_control_context("),
    "blockHeaderHash": (MESSAGE, "BlockHeader", "pub fn hash(&self, crypto: &dyn Crypto)"),
    "blockHash": (PREIMAGE, None, "pub fn block_hash(crypto:"),
    "headerPreimage": (PREIMAGE, None, "pub fn block_hash_preimage("),
    "headerRound": (PREIMAGE, None, "fn put_round("),
    "headerKeys": (PREIMAGE, None, "fn put_keys("),
    "headerLength": (PREIMAGE, None, "fn put_len32("),
    "headerDigest": (CRYPTO, "pub trait Crypto", "fn hash(&self, bytes: &[u8])"),
    "nativeHeaderDigest": (f"{NODE}/crypto.rs", "impl Crypto for BlsCrypto", "fn hash_chunks(&self, chunks:"),
    "headerHashChunks": (HASH, "Hash", "pub fn new_from_chunks("),
    "headerHashFinal": (HASH, None, "fn finalize_blake2b("),
    "headerHashMarker": (HASH, "Hash", "pub fn prehashed("),
    "runExec": (DRIVER, None, "fn run_exec<E: Executor, K: BlockStore + ?Sized>("),
    "applyNextMethod": (EXEC, "ExecSched", "pub fn next(&mut self, now: Millis)"),
    "applyDoneMethod": (EXEC, "ExecSched", "pub fn done(&mut self, now: Millis, done: ExecDone)"),
    "applyRememberWait": (EXEC, "ExecSched", "fn retain_commit_wait("),
    "applyClearWait": (EXEC, "ExecSched", "fn clear_commit_wait("),
    "applyBackoff": (EXEC, "ExecSched", "fn retry(&mut self, now:"),
    "applyHaltRecovery": (EXEC, "ExecSched", "fn require_recovery(&mut self, height:"),
    "applyHaltOriginal": (EXEC, "ExecSched", "fn require_recovery_refusal("),
    "installHeight": (ROUND, "Core", "pub(super) fn commit_height("),
    "applyNotice": (ROUND, "Core", "pub(super) fn on_block_applied("),
    "wantedBodyHash": (SYNC, "Core", "pub fn wanted_body_hash("),
    "serveNext": (f"{NODE}/driver/serve.rs", "ServeSched", "pub fn next(&mut self, now: Millis)"),
    "serveDone": (f"{NODE}/driver/serve.rs", "ServeSched", "pub fn done(&mut self, now: Millis, served: Served)"),
    "bodyReceived": (SYNC, "Core", "pub(super) fn on_body("),
    "bodyResumed": (SYNC, "Core", "pub(super) fn after_body("),
    "putBody": (PROPOSAL, "Core", "pub(super) fn put_body("),
    "restartNew": (RESTART, "Core", "pub fn new("),
    "restartBlank": (RESTART, "Core", "fn blank("),
    "restartCheckInit": (RESTART, None, "fn check_init("),
    "installRestart": (RESTART, "Core", "fn restore(&mut self, states:"),
    "checkRecommit": (f"{CORE}/safety.rs", None, "pub fn check_recommit<'a>("),
    "cachedQC": (MACHINE, "Core", "fn verify_qc_cached("),
    "heightSlot": (MACHINE, "Core", "fn config(&self, height:"),
    "slotReady": (TYPES, "ConfigSlot", "pub fn ready(&self)"),
    "bitmapWidth": (TYPES, "Bitmap", "pub fn is_well_formed(&self, n:"),
    "bitmapIndices": (TYPES, "Bitmap", "pub fn ones(&self)"),
    "voteContentMacro": (MESSAGE, None, "macro_rules! vote_content {"),
    "ownedFrameMacro": (MESSAGE, None, "macro_rules! availability_iterators {"),
    "deliverDecoded": (DRIVER, "DriverHandle", "pub fn deliver_message("),
    "ingressPush": (INGRESS, "Ingress", "pub fn push(&mut self, from: PublicKey, msg: WireMessage, class:"),
    "statusSlot": (INGRESS, None, "fn is_status("),
    "messageIntake": (INTAKE, "Core", "pub(super) fn on_message("),
    "roundIntake": (INTAKE, "Core", "fn on_round_message("),
    "oldHeight": (INTAKE, "Core", "fn on_committed_height("),
    "nextHeight": (INTAKE, "Core", "fn on_next_height("),
    "haltedIntake": (INTAKE, "Core", "pub(super) fn serve_only("),
    "roundMessageHeight": (MESSAGE, "WireMessage", "pub fn round_height("),
    "wireLimits": (MESSAGE, "WireMessage", "pub fn check_limits(&self)"),
    "wireOwned": (MESSAGE, "WireMessage", "pub fn owned_bytes_admitted_to("),
    "wireAdmitOwned": (MESSAGE, "WireMessage", "pub fn admit_owned_bytes("),
    "wireEncode": (MESSAGE, "WireMessage", "pub fn encode(&self) -> Result<Vec<u8>, CodecError>"),
    "wireDecode": (MESSAGE, "WireMessage", "pub fn decode(bytes: &[u8], max_frame: usize)"),
    "wireDecodeBounded": (MESSAGE, None, "fn decode_bounded<T>("),
    "action": (f"{CORE}/api.rs", None, "pub enum Action {"),
    "handleCore": (MACHINE, "Core", "pub fn handle(&mut self, now:"),
    "persist": (MACHINE, "Core", "fn persist("),
    "broadcast": (MACHINE, "Core", "fn broadcast("),
    "sign": (MACHINE, "Core", "fn sign("),
    "onQcLock": (f"{CORE}/machine/votes.rs", "Core", "pub(super) fn on_qc("),
    "signTimeout": (TIMEOUT, "Core", "pub(super) fn sign_timeout("),
    "buildTimeout": (TIMEOUT, "Core", "pub(super) fn build_timeout("),
    "recordVote": (VOTES, "Core", "pub(super) fn record_vote("),
    "defaultPrepare": (f"{CORE}/crypto.rs", "pub trait Signer: Send + Sync", "fn sign_prepare("),
    "nativePrepareSigner": (f"{NODE}/crypto.rs", None, "impl Signer for KeyPairSigner {"),
    "certifiedFor": (f"{CORE}/machine/proposal.rs", "Core", "pub(super) fn certified_results("),
    "admissionCheck": (f"{CORE}/prepare_admission.rs", "ExecutionAdmission", "pub fn check("),
    "verifyPrepareVote": (f"{CORE}/safety.rs", "SafetyRecord", "fn verifies_prepare("),
    "verifyPrepareSignature": (f"{CORE}/safety.rs", "SafetyRecord", "pub fn prepare_signature_verifies("),
    "restoreRound": (RESTART, "Core", "pub(super) fn restore_round("),
    "laneCreation": (f"{NODE}/lanes/step.rs", None, "fn create("),
    "spawnLanes": (LANE_RUNNER, "LaneRunner", "pub fn spawn(inputs: LaneRunnerInputs)"),
    "laneBoot": (LANE_RUNNER, "LaneRunner", "fn new(inputs: LaneRunnerInputs) -> std::io::Result<Self>"),
    "laneReconcile": (LANE_RUNNER, "Inner", "fn reconcile(self: &Arc<Self>)"),
    "laneEligible": (LANE_STARTUP, "Inner", "fn startup_eligible("),
    "prepareLane": (LANE_STARTUP, "Inner", "fn prepare_lane("),
    "laneProvenance": (LANE_STARTUP, None, "fn may_seed_lane("),
    "installRecords": (PERSIST, None, "pub fn install_records<R: RecordStore + ?Sized>("),
    "installUnderLock": (PERSIST, None, "pub(in crate::sumeragi) fn install_records_with<R: RecordStore + ?Sized>("),
    "reconcileStore": (PERSIST, None, "pub fn reconcile_store_id<R: RecordStore + ?Sized>("),
    "startNode": (f"{NODE}/node.rs", "Prepared", "pub fn start<N: Net + 'static>(self,"),
    "guardSigningKey": (f"{NODE}/node.rs", None, "pub(in crate::sumeragi) fn guard_signing_key("),
    "bindSigningKey": (NODE_GATE, "NodeGate", "pub(in crate::sumeragi) fn bind_signing_key("),
    "keyContradicted": (NODE_GATE, "NodeGate", "pub(super) fn contradicted("),
    "commitContradiction": (NODE_GATE, "NodeGate", "pub(super) fn commit_contradiction("),
    "closeNodeGate": (NODE_GATE, "NodeGate", "pub(crate) fn close("),
    "driverNew": (DRIVER, _BACKEND_IMPL.format(owner="Driver"), "pub fn new("),
    "driverSpawn": (DRIVER, _BACKEND_IMPL.format(owner="Driver"), "pub fn spawn("),
    "spawn": (STARTUP, None, "pub fn spawn<N, R, B, K, C, E>("),
    "workerAdmission": (STARTUP, "WorkerAdmission", "fn new<N, R, B, K, C, E>("),
    "workerFromAdmission": (STARTUP, _BACKEND_IMPL.format(owner="WorkerStart"), "fn from_admission("),
    "startKernel": (DRIVER, "Kernel", "pub fn start(start: KernelStart)"),
    "barrierNew": (BARRIER, "Barrier", "pub fn new(limits:"),
    "barrierFields": (BARRIER, None, "pub struct Barrier {"),
    "handle": (DRIVER, "Kernel", "pub fn handle(&mut self, now:"),
    "route": (DRIVER, "Kernel", "pub fn route("),
    "effect": (DRIVER, "Kernel", "fn effect("),
    "send": (DRIVER, "Kernel", "fn send(&mut self, to:"),
    "collect": (DRIVER, "Kernel", "fn collect("),
    "complete": (DRIVER, "Kernel", "pub fn complete("),
    "poll": (DRIVER, "Kernel", "pub fn poll(&mut self, now:"),
    "nextInput": (DRIVER, "Kernel", "pub fn next_input("),
    "dispatch": (DRIVER, "Workers", "fn dispatch("),
    "runLoop": (DRIVER, None, "fn run_loop("),
    "spawnWorkers": (STARTUP, _BACKEND_IMPL.format(owner="WorkerStart"), "fn spawn_workers("),
    "enqueueInput": (DRIVER, "DriverInputs", "fn send(&self, input: Input)"),
    "perform": (PERSIST, None, "pub fn perform<R, B>("),
    "writeRecord": (RECORDS, "impl RecordStore for FileRecordStore", "fn write(&self, instance:"),
    "openRecordStore": (RECORDS, "FileRecordStore", "pub fn open(records_dir:"),
    "openWithFaults": (RECORDS, "FileRecordStore", "pub fn open_with_faults("),
    "instanceDir": (RECORDS, "FileRecordStore", "pub fn instance_dir("),
    "recordName": (RECORDS, "FileRecordStore", "pub fn record_name("),
    "contradictionPath": (RECORDS, "FileRecordStore", "fn contradiction_path("),
    "markContradiction": (RECORDS, "FileRecordStore", "pub(in crate::sumeragi) fn mark_contradiction("),
    "checkSigningKey": (RECORDS, "FileRecordStore", "pub(in crate::sumeragi) fn check_signing_key("),
    "durableDir": (RECORDS, "FileRecordStore", "fn durable_dir("),
    "createDir": (RECORDS, None, "pub fn create_dir_durable("),
    "atomicWrite": (RECORDS, None, "pub fn write_atomic("),
    "syncDir": (RECORDS, None, "pub fn sync_dir("),
    "syncFile": (f"{FS}/lib.rs", None, "pub fn sync_file_before_rename("),
    "appleSync": (f"{FS}/apple_sync.rs", None, "pub(crate) fn before_rename("),
    "appleBarrierOrFlush": (f"{FS}/apple_sync.rs", None, "fn barrier_or_flush("),
    "appleBarrier": (f"{FS}/apple_sync.rs", None, "fn barrier(file:"),
    # Windows maps the same staged head, tail, file flush, rename and directory
    # barrier to the shared NTFS writer. Pin the dispatch and actual handle operations
    # as well as the record-store adapter whose fault events exercise that order.
    "observedWrite": (f"{FS}/lib.rs", "OwnerDirectory", "pub fn write_atomic_observed("),
    "windowsWrite": (f"{FS}/windows.rs", "Directory", "pub(super) fn write_atomic_observed("),
    "windowsStage": (f"{FS}/windows.rs", "Directory", "pub(super) fn write_atomic_from_staging_observed("),
    "windowsOpen": (f"{FS}/windows.rs", None, "fn open_file("),
    "windowsPath": (f"{FS}/windows.rs", None, "fn wide_path("),
    "windowsRename": (f"{FS}/windows.rs", None, "fn rename_handle("),
    "windowsRenamePolicy": (f"{FS}/windows.rs", None, "fn rename_handle_with_policy("),
    "windowsSync": (f"{FS}/windows.rs", "Directory", "pub(super) fn sync("),
    "windowsSyncLink": (f"{FS}/windows.rs", None, "fn sync_retained_directory_link("),
    "windowsBarrier": (f"{FS}/windows.rs", None, "fn sync_directory_metadata("),
}

# These are the reviewed lint/derive attributes directly on the selected item.
# A cfg on the item, its impl, or the file module path changes its ownership check.
_ATTRIBUTES = {
    "approvedSnapshot": "#[inline(never)]",
    "approvedInit": '#[expect(clippy::result_large_err, reason = "Retain original typed startup failures.")]',
    "installRecords": "#[allow(clippy::too_many_arguments)]",
    "installUnderLock": "#[allow(clippy::too_many_arguments)]",
    "restartReplayRange": '#[expect(clippy::result_large_err, reason = "Retain the original typed local refusal.")]',
    "restartBlank": "#[allow(clippy::too_many_lines)]",
    "headerHashChunks": "#[must_use]",
    "applyDoneMethod": "#[allow(clippy::too_many_lines)]",
    "applyRecoveryRefusal": '''#[expect(clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]''',
    "receivePreimage": '#[allow(clippy::too_many_arguments, reason = "one per §3.3 layout field")]',
    "wireOwned": "#[must_use]",
    "action": '''#[derive(Clone, PartialEq, Eq, Debug)]
        #[allow(clippy::large_enum_variant, reason = "driver takes blocks by value")]''',
    "spawnWorkers": "#[allow(clippy::too_many_lines)]",
    "barrierFields": "#[derive(Debug, Default)]",
    "startNode": '''#[expect(clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]''',
    "enqueueInput": '''#[expect(clippy::result_large_err,
        reason = "A failed send returns the original owned message without allocating."
    )]''',
}

# Each match arm is a complete brace-delimited token group. The surrounding
# pinned item fixes its outer match, evaluation order and reachability.
_ARMS = {
    "replayRound": ("messageIntake", "round => {"),
    "replayRefusal": ("poll", "if self.custody.refused() != self.replay_refusals {"),
    "replayWrite": ("poll", "if let Some((seq, mut write)) = self.persist.next(now) {"),
    "crashReplayResult": ("restartReplayWorker", "match self.prepare_with_origin(block, qc, CommitTelemetryOrigin::HistoricalReplay)? {"),
    "routeRestoreCandidate": ("installRestart", "if let Some(record) = recommit_candidate(&records, t) && (self.config(record.height).is_some() || !Self::record_has_round_certificates(record)) {"),
    "feedbackLoop": ("runLoop", "if let Some(event) = kernel.next_input(now) {"),
    "feedbackHalted": ("handleCore", "if self.halted.is_some() {"),
    "feedbackRecovery": ("handleCore", "Event::PublicationRecoveryRequired { height } => {"),
    "executorPrepareDispatch": ("executorServe", "Request::Prepare(block, qc, origin, reply) => {"),
    "executorPreparePending": ("executorPrepareInner", "if let Some(pending) = &self.pending_commit {"),
    "executorAcquireJournal": ("executorPrepareInner", "if hashes.is_none() {"),
    "executorResultMismatch": ("executorPrepareInner", "if live.result != qc.result {"),
    "executorEncodeParts": ("executorPrepareInner", """for (slot, part) in [
        (header_wire, super::commitment::CertificatePart::Header(block.header()),),
        (qc_wire, super::commitment::CertificatePart::Qc(qc)),
        (availability_wire, super::commitment::CertificatePart::Availability(&live.availability),),
    ] {"""),
    "executorCertRefused": ("executorPrepareInner", "Err((original, error)) => {"),
    "executorDispatch": ("executorServe", "Request::Commit(block, qc, reply) => {"),
    "commitWorkerPoll": ("poll", "if let Some(op) = self.exec.next(now) {"),
    "commitWorkerAppend": ("runExec", "ExecOp::Append(commit) => {"),
    "commitWorkerPublish": ("runExec", "ExecOp::Commit(commit) => {"),
    "commitWorkerLoop": ("spawnWorkers", "for op in exec_rx {"),
    "applyPrepare": ("applyDoneMethod", "(Running::Prepare, ExecDone::Prepared(result)) => {"),
    "applyAppend": ("applyDoneMethod", "(Running::Append, ExecDone::Appended { durable, deferred }) => {"),
    "applyPublish": ("applyDoneMethod", "(Running::Commit, ExecDone::Committed(result)) => match result {"),
    "applyUnmatched": ("applyDoneMethod", "(running, done) => {"),
    "routeRecord": ("route", "Action::PersistSafety(record) => {"),
    "routeHeld": ("route", "gated => {"),
    "completeAck": ("complete", "Ok(()) => {"),
    "completeFailure": ("complete", "Err(write) => {"),
}

for key in ("guardSigningKey", "restartGenesis", "restartReplayWorker", "restartReplayRetire", "executorPrepareCall", "executorVerifyPrepared", "executorWorkerOrigin", "executorEncoder",
            "executorOperations", "executorAdmission", "executorWorkerCommit", "executorCommitWith", "executorCommitInner",
            "executorFinish", "executorPrepareInner", "approvedExecution"):
    _ATTRIBUTES[key] = _ATTRIBUTES["applyRecoveryRefusal"]

_RULES.update(kura_append.RULES | kura_disk.RULES)
_WIRING.update(kura_append.WIRING | kura_disk.WIRING)
_ATTRIBUTES.update(kura_append.ATTRIBUTES | kura_disk.ATTRIBUTES)
_BINDING_TOKENS.update(kura_append.BINDING_TOKENS | kura_disk.BINDING_TOKENS)
_ARMS.update(kura_disk.ARMS)


def wiring_anchors() -> dict[str, tuple[str, ...]]:
    """Use the same item ids for the manifest and the owner-checked source gate."""
    items = defaultdict(list)
    for path, _, declaration in _WIRING.values():
        items[path].append(declaration)
    return {path: tuple(declarations) for path, declarations in items.items()}


def _item(text, code, key, path, owner, declaration):
    """Return the item and full original lines for the reviewed-source manifest."""
    attr = _ATTRIBUTES.get(key, "")
    # read_body expects the first body brace after the supplied *prefix*.
    prefix = declaration.removesuffix("{").rstrip()
    if path == kura_append.VALID:
        # The builder and ValidBlock both implement try_sign. Require the
        # unconditional valid module and the method in its declared impl.
        module = read_body(text, code, "pub(crate) mod valid", None, path)
        masked = _source_code(module)
        start = masked.index("{") + 1
        item = read_body(module[start:-1], masked[start:-1], _source_code(f"{attr} {prefix}"), owner, path)
    elif key in {"lanePop", "wireLimits", "wireEncode", "noticeEpochFollows", "noticeConfigFollows", "blockHeaderHash", "qcDigestEntry"}:
        # The file has another method of the same name and signature. Require the
        # single unconditional owner first, then the single method inside that impl.
        impl = read_body(text, code, f"impl {owner}", None, path)
        item = read_body(impl, _source_code(impl), _source_code(f"{attr} {prefix}"), owner, path)
    else:
        item = read_body(text, code, _source_code(f"{attr} {prefix}"), owner, path)
    hit = re.search(_token_pattern(prefix), _source_code(item))
    item = item[hit.start():]
    # The contract manifest hashes the original complete lines including indent/newline.
    pos = text.index(item)
    if text.find(item, pos + 1) != -1:
        raise ValueError(f"{path}: duplicated reviewed Rust item {key}")
    start = text.rfind("\n", 0, pos) + 1
    end = text.find("\n", pos + len(item))
    lines = text[start:end+1] if end != -1 else text[start:]
    return item, lines


def _arm(text, prefix):
    code = _source_code(text)
    hits = list(re.finditer(_token_pattern(prefix), code))
    if len(hits) != 1:
        raise ValueError(f"expected one match arm for {prefix}")
    depth = 1
    for brace in re.compile(r"[{}]").finditer(code, hits[0].end()):
        depth += 1 if brace[0] == "{" else -1
        if depth == 0:
            return text[hits[0].start():brace.end()]
    raise ValueError(f"incomplete match arm for {prefix}")


def _action_inventory(item: str) -> str:
    """Read variant names in declaration order, including tuple, unit and struct cases."""
    code = _source_code(item)
    body = code[code.index("{") + 1:code.rindex("}")]
    names = []
    start = 0
    for comma in re.finditer(",", body):
        if _scope(body, comma.start())[0]:
            continue
        variant = body[start:comma.start()].strip()
        name = re.fullmatch(r"(\w+)(?:\s*(?:\(.*\)|\{.*\}))?", variant, re.DOTALL)
        if not name:
            raise ValueError(f"unsupported Action variant declaration: {variant}")
        names.append(name[1])
        start = comma.end()
    if body[start:].strip():
        raise ValueError("missing trailing comma on the last Action variant")
    return " ".join(names)


def _statements(item: str, prefix: str, count: int = 1) -> str:
    """Extract straight-line, semicolon-terminated expressions in the pinned method."""
    code = _source_code(item)
    hits = list(re.finditer(_token_pattern(prefix), code))
    if len(hits) != 1:
        raise ValueError(f"expected one statement starting with {prefix}")
    end = hits[0].end()
    for _ in range(count):
        end = code.index(";", end) + 1
    return item[hits[0].start():end]


def _check_links(texts, masked):
    masked = {**masked, kura_append.LIB: kura_append.mask_test_lint(masked[kura_append.LIB])}
    _declaration(masked[kura_append.BLOCK], "pub const WIRE_VERSION: u8 = 1;", "SignedBlock", kura_append.BLOCK)
    kura_disk.check_includes(texts[kura_disk.KURA], masked[kura_disk.KURA])
    for path, declarations in _BINDINGS.items():
        for declaration in declarations:
            _declaration(masked[path], declaration, None, path)
    _declaration(masked[MESSAGE],
                 "availability_iterators! { availability_frames, iter, []; availability_frames_mut, iter_mut, [mut]; }",
                 "WireMessage", MESSAGE)
    linked = {}
    expected = {}
    for key, (path, declaration) in _BINDING_TOKENS.items():
        hit = _declaration(masked[path], _source_code(declaration), None, path)
        linked[key] = texts[path][hit.start():hit.end()]
        expected[key] = declaration
    linked["workerNew"] = read_body(texts[STARTUP], masked[STARTUP], _WORKER_NEW.split("->")[0],
                                    _BACKEND_IMPL.format(owner="WorkerStart"), STARTUP)
    match_rust_tokens(linked, expected | {"workerNew": _WORKER_NEW}, ROOT)


def sources(root: Path = ROOT):
    """Resolve production owners, then extract the rules and hash the enclosing wiring."""
    paths = set(_BINDINGS) | {p for p, _, _ in (_RULES | _WIRING).values()}
    paths.update(path for path, _ in _BINDING_TOKENS.values())
    witness_path = f"{CORE}/types/control_witness.rs"
    paths.add(witness_path)
    texts = {path: (root / path).read_text(encoding="utf-8") for path in paths}
    masked = {path: _source_code(text) for path, text in texts.items()}
    _check_links(texts, masked)
    items = {}
    pins = {}
    for key, (path, owner, declaration) in (_RULES | _WIRING).items():
        item, original = _item(texts[path], masked[path], key, path, owner, declaration)
        items[key] = item
        if key in _WIRING:
            pins[f"{path}::{declaration}"] = hashlib.sha256(original.encode()).hexdigest()
    rules = {key: items[key] for key in _RULES}
    # These complete methods are also enclosing wiring with reviewed hashes.
    for key in ("wantedBodyHash", "bodyReceived", "putBody", "heightSlot", "slotReady",
                "bitmapWidth", "bitmapIndices"):
        rules[key] = items[key]
    rules["routeCachedQC"] = items["cachedQC"]
    rules["routeRecommit"] = items["checkRecommit"]
    rules["servedToLocal"] = _statements(items["complete"], "self.local.extend(self.serve.done(")
    rules["feedbackCollect"] = items["collect"]
    rules["feedbackHandle"] = items["handle"]
    rules["feedbackServeOnly"] = items["haltedIntake"]
    for key, (method, prefix, count) in kura_disk.STATEMENTS.items():
        rules[key] = _statements(items[method], prefix, count)
    # Retain all executable tokens before the next scheduler family. The
    # done prefix includes extraction of terminal originals before tag checks.
    for key, method, begin, end in (
        ("applyNext", "applyNextMethod", "if self.halted.is_some() || self.running.is_some()",
         "if let Some(original) = self.proposal_recovery.as_ref()"),
        ("applyDoneHead", "applyDoneMethod", "let running = self.running.take();",
         "match (running, done) {"),
    ):
        text = items[method]
        code = _source_code(text)
        start = list(re.finditer(_token_pattern(begin), code))
        stop = list(re.finditer(_token_pattern(end), code))
        if len(start) != 1 or len(stop) != 1 or stop[0].start() <= start[0].end():
            raise ValueError(f"unexpected scheduler control flow for {key}")
        rules[key] = text[start[0].start():stop[0].start()]
    for key, name in (("receiveSigTag", "TAG_SIG"), ("receivePrepareKind", "KIND_PREPARE"),
                      ("receiveCommitKind", "KIND_COMMIT")):
        hit = _declaration(masked[PREIMAGE], f"pub const {name}:", None, PREIMAGE)
        end = masked[PREIMAGE].index(";", hit.end()) + 1
        rules[key] = texts[PREIMAGE][hit.start():end]
    limit = _declaration(masked[witness_path], "pub const MAX_CONTROL_WITNESS_BYTES:", None, witness_path)
    end = masked[witness_path].index(";", limit.end()) + 1
    rules["commitWitnessLimit"] = texts[witness_path][limit.start():end]
    limit = _declaration(masked[MACHINE], "const MAX_WANTS:", None, MACHINE)
    end = masked[MACHINE].index(";", limit.end()) + 1
    rules["delayedMaxWants"] = texts[MACHINE][limit.start():end]
    loop = items["runLoop"]
    wait = list(re.finditer(_token_pattern("let wait = kernel") + r"[^;]*;", _source_code(loop)))
    if len(wait) != 1:
        raise ValueError("expected one idle wait calculation in run_loop")
    rules["idleWait"] = loop[wait[0].start():wait[0].end()]
    for name, method, pattern in (
        ("crashReplayRange", "restartReplayRange", "let stored = blocks.height(); for height in restored.max(GENESIS_HEIGHT).saturating_add(1)..=stored"),
        ("delayedDispatch", "handleCore", "Event::BodyAvailable { block } => self.on_body(block),"),
        ("feedbackDiverged", "handleCore", "Event::ApplyDiverged { height, .. } => self.halt(HaltReason::ApplyDiverged { height }),"),
        ("commitWorkerSend", "dispatch", "Op::Exec(op) => self.exec.send(op).map_err(|_| Worker::Exec)?,"),
        ("noticeDispatch", "handleCore", "Event::BlockApplied { height, block_hash, header, config, } => self.on_block_applied(height, block_hash, *header, config),"),
        ("commitDeliverHead", "effect", "Action::CommitBlock { block, commit_qc } => self.exec.commit(block, commit_qc),"),
        ("dispatchMessage", "handleCore", "Event::Message { from, msg } => self.on_message(&from, msg),"),
        ("receiveVoteHeight", "roundMessageHeight", "Self::Vote(x) => Some(x.height),"),
        ("receiveVoteLimits", "wireLimits", "Self::Vote(_) | Self::SyncRequest(_) | Self::PayloadRequest(_) => Ok(()),"),
    ):
        matches = list(re.finditer(_token_pattern(pattern), _source_code(items[method])))
        if len(matches) != 1:
            raise ValueError(f"expected one {name} in {method}")
        rules[name] = items[method][matches[0].start():matches[0].end()]
    # Pin the enclosing macro and its unconditional Vote/Qc invocation. Match
    # the generated methods literally, leaving Rust macro metavariables outside
    # the capture-free rustc comparison.
    content = items["voteContentMacro"]
    for name, prefix in (("receiveContentPreimage", "pub fn preimage(&self) -> Vec<u8> {"),
                         ("receiveContentValue", "pub fn value(&self) -> (Hash32, Hash32) {")):
        rules[name] = _arm(content, prefix)
    rules["receiveEnqueue"] = _statements(items["deliverDecoded"], "let class = msg.traffic_class()", 2)
    rules["timeoutAttempt"] = items["signTimeout"]
    rules["buildTimeout"] = items["buildTimeout"]
    rules["prepareArm"] = _arm(items["recordVote"], "let sig = if kind == VoteKind::Prepare {")
    record_vote = items["recordVote"]
    prepare_end = record_vote.index(rules["prepareArm"]) + len(rules["prepareArm"])
    vote = re.search(_token_pattern("let vote = Vote {"), _source_code(record_vote))
    if vote is None or prepare_end > vote.start():
        raise ValueError("expected the recorded wire vote after the Prepare signer")
    rules["voteHeader"] = _statements(record_vote, "let signing_kind =", 2)
    rules["commitSign"] = record_vote[prepare_end:vote.start()]
    rules["voteFooter"] = record_vote[vote.start():record_vote.rindex("}")]
    rules["prepareSigner"] = items["defaultPrepare"]
    rules["admissionCheck"] = items["admissionCheck"]
    rules["verifyPrepareVote"] = items["verifyPrepareVote"]
    rules["verifyPrepareSignature"] = items["verifyPrepareSignature"]
    rules["recordSnapshot"] = items["persist"]
    restore = items["restoreRound"]
    rules["restoreTimeoutFence"] = _statements(restore, "self.timeout_view =")
    rules["rebuildTimeout"] = _statements(restore, "let timeout =")
    rules["installTimeout"] = _statements(restore, "self.safety =", 2)
    core = items["handleCore"]
    dispatch = list(re.finditer(_token_pattern("Event::Tick =>") + r"[^,]+,", _source_code(core)))
    if len(dispatch) != 1:
        raise ValueError("expected one Tick dispatch arm in Core::handle")
    # Retain original tokens, including any literals the ownership scanner masked.
    rules["dispatchTick"] = core[dispatch[0].start():dispatch[0].end()]
    rules["actionInventory"] = _action_inventory(items["action"])
    rules.update({key: _arm(items[method], prefix) for key, (method, prefix) in _ARMS.items()})
    rules["commitInstallGuard"] = _arm(items["installHeight"], "if self.awaiting || c.kind != VoteKind::Commit || c.height != self.height {")
    rules["commitInstallVerify"] = _arm(items["installHeight"], "if !via.trusted() && !self.verify_qc_cached(&c) {")
    rules["commitInstallCall"] = _statements(items["installHeight"], "self.install_commit(")
    rules["commitBodyResume"] = _statements(items["bodyResumed"], "self.flush_pending_apply(")
    rules["commitWorkerCollect"] = _statements(items["complete"], "self.collect()")
    rules["commitCollectEvent"] = _statements(items["collect"], "self.local.push_back(event)")
    rules["noticePrune"] = _statements(items["applyNotice"], "let floor =", 2)
    notice = items["applyNotice"]
    resume = notice.index(rules["noticePrune"]) + len(rules["noticePrune"])
    rules["noticeResume"] = notice[resume:notice.rindex("}")]
    rules["enqueueSend"] = items["send"]
    rules["drainOutputs"] = _statements(items["poll"], "let batch =", 2)
    rules["clearOutputs"] = _statements(items["collect"], "self.out.retain(")
    rules["wrapTransport"] = _statements(items["workerAdmission"], "let net: Arc<dyn Net> =")
    rules["dispatchOwners"] = _statements(items["spawnWorkers"], "let workers = Workers {")
    gate_start = _declaration(masked[NODE_GATE], "const CLOSED: usize =", None, NODE_GATE)
    gate_end = _declaration(masked[NODE_GATE], "const OPERATION: usize =", None, NODE_GATE)
    rules["transportGateConstants"] = texts[NODE_GATE][gate_start.start():masked[NODE_GATE].index(";", gate_end.end()) + 1]
    declaration = "pub const MAX_OPS_PER_POLL: usize ="
    limit = _declaration(masked[DRIVER], declaration, None, DRIVER)
    limit_end = masked[DRIVER].index(";", limit.end()) + 1
    rules["outputLimit"] = texts[DRIVER][limit.start():limit_end]
    for name, item, begin, end in (
        ("routeSyncCheck", "routeSyncBuffer", 'let linked = cfg!(', "let bh = entry.commit_qc.block_hash;"),
        ("initialRange", "restartCheckInit", "if configs.len() != init.configs.len()", "let first = configs"),
        ("commitWorkerPrepare", "runExec", "ExecOp::Prepare(commit) =>", "ExecOp::Append(commit) =>"),
        ("noticeAccept", "applyNotice", "let committed = if", "self.remember_header(header);"),
        ("receiveOuterGuard", "deliverDecoded", "if shared.node_gate.is_closed() || !shared.alive.load(Ordering::Acquire) ||", "let deliver ="),
        ("receiveLockedGuard", "deliverDecoded", "let Some(mut pending)", "if pending.message.is_some()"),
        ("intakeGuard", "messageIntake", "if msg.instance()", "match msg {"),
        ("roundHeight", "roundIntake", "let Some(height)", "match msg {"),
        ("acquisitionDispatch", "serveNext", "if self.in_flight", "if self.failed.as_ref().is_some_and"),
        ("completedAcquisitions", "serveDone", "self.in_flight = false;", "for (key, bytes) in &served.charges"),
        ("pendingAcquisition", "effect", "#[cfg(not(all(test, sumeragi_core_mutation =", "if matches!("),
        ("recoveryGuard", "effect", "if matches!(", "match action {"),
        ("transportOpGate", "dispatch", "let Some(_operation)", "match op {"),
        ("transportOp", "dispatch", "Op::Send {", "Op::Serve(request)"),
        ("forwardUnicast", "effect", "Action::Send {", "Action::Broadcast {"),
        ("forwardBroadcast", "effect", "Action::Broadcast {", "Action::CommitBlock {"),
        ("installHighQC", "onQcLock", "if self.high_pqc.as_ref().is_none_or(", "let is_lock ="),
    ):
        code = _source_code(items[item])
        left = list(re.finditer(_token_pattern(begin), code))
        right = list(re.finditer(_token_pattern(end), code))
        if len(left) != 1 or len(right) != 1 or left[0].end() > right[0].start():
            raise ValueError(f"expected one {name} branch in {item}")
        rules[name] = items[item][left[0].start():right[0].start()]
    atomic = items["atomicWrite"]
    start = re.search(_token_pattern("faults.before(FsStep::WriteTemp,"), _source_code(atomic))
    if start is None:
        raise ValueError("missing first write of staged bytes")
    rules["fileOrder"] = atomic[start.start():atomic.rindex("}")]
    # Records stage in their destination directory. A second, different staging
    # parent is never used by this adapter.
    native = items["windowsStage"]
    code = _source_code(native)
    first = list(re.finditer(_token_pattern("before(AtomicWriteStep::WriteHead,"), code))
    last = list(re.finditer(_token_pattern("self.sync()?;"), code))
    if len(first) != 1 or len(last) != 1 or first[0].start() >= last[0].start():
        raise ValueError("expected one NTFS write through its directory barrier")
    rules["windowsFileOrder"] = native[first[0].start():last[0].end()]
    return rules, pins


def check_wiring(actual: dict[str, str], pinned: dict[str, str]) -> None:
    changed = [name for name in sorted(actual.keys() | pinned.keys()) if actual.get(name) != pinned.get(name)]
    if changed:
        raise ValueError("Review changes to the reducer/driver wiring:\n" + "\n".join(changed))


def lean_rules() -> dict[str, str]:
    lean = ROOT / "formal/lean"
    subprocess.run(["lake", "build", MODEL, "Sumeragi.VoteIngress", "Sumeragi.ReceiveVote",
                    "Sumeragi.VotePreimage", "Sumeragi.CommitInstall", "Sumeragi.CommitApply", "Sumeragi.CertifiedApply", "Sumeragi.CommitWorker",
                    "Sumeragi.KuraAppend", "Sumeragi.KuraReopen", "Sumeragi.ExecutorPublication",
                    "Sumeragi.ExecutorPrepare", "Sumeragi.DelayedApply", "Sumeragi.DriverFeedback",
                    "Sumeragi.TipWindow", "Sumeragi.HeightResume", "Sumeragi.CrashApplication", "Sumeragi.RouteInstall",
                    "Sumeragi.AvailabilityCompletionQueue", "Sumeragi.CertificateBitmap"], cwd=lean, check=True)
    output = subprocess.check_output(["lake", "env", "lean", "--run", "tools/SumeragiDriver.lean"], cwd=lean, text=True)
    return json.loads(output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check the reviewed driver path (default)")
    parser.parse_args()
    try:
        rules, pins = sources()
        manifest = json.loads((ROOT / "formal/lean/sumeragi_anchors.json").read_text(encoding="utf-8"))
        check_wiring(pins, manifest[MODEL])
        match_rust_tokens(rules, lean_rules(), ROOT)
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print(f"Matched {len(rules)} Lean driver rules and {len(pins)} reviewed reducer, kernel, worker and file items.")


if __name__ == "__main__":
    main()
