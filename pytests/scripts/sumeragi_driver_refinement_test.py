"""Exercise the reducer-to-driver source bindings on the production files and isolated mutations."""

import ast
import hashlib
import importlib
import json
import re
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("sumeragi_driver_refinement")


@pytest.fixture(scope="module")
def live(gate):
    return gate.sources()


@pytest.fixture(scope="module")
def lean(gate):
    return gate.lean_rules()


def replace_one(source, old, new):
    assert source.count(old) == 1, f"expected exactly one {old!r}"
    return source.replace(old, new, 1)


def test_live_driver_correspondence(gate, live, lean):
    rules, pins = live
    manifest = json.loads((ROOT / "formal/lean/sumeragi_anchors.json").read_text())
    gate.check_wiring(pins, manifest[gate.MODEL])
    gate.match_rust_tokens(rules, lean, ROOT)


def repeated_keys(source):
    """Name each key that a dict display gives twice; Python keeps only the last value."""
    found = []
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, ast.Dict):
            keys = [ast.unparse(key) for key in node.keys if key is not None]
            found += [key for index, key in enumerate(keys) if key in keys[:index]]
    return found


def test_no_check_table_loses_an_entry_to_a_repeated_key(gate):
    assert repeated_keys("T = {'a': 1, 'b': 2, 'a': 3}") == ["'a'"]
    for path in sorted((ROOT / "scripts/formal").glob("*.py")):
        assert repeated_keys(path.read_text(encoding="utf-8")) == [], path.name
    # The Kura tables are merged into the literals of the script with update().
    source = (ROOT / "scripts/formal/sumeragi_driver_refinement.py").read_text(encoding="utf-8")
    literal = {
        node.targets[0].id: len(node.value.keys)
        for node in ast.parse(source).body
        if isinstance(node, ast.Assign) and isinstance(node.value, ast.Dict)
    }
    for table in ("RULES", "WIRING", "BINDING_TOKENS"):
        merged = [getattr(module, table) for module in (gate.kura_append, gate.kura_disk)]
        assert len(getattr(gate, "_" + table)) == literal["_" + table] + sum(map(len, merged)), table


def test_the_proof_guide_names_existing_rendered_rules():
    """Each rule that the guide calls rendered in part is a rule of the named script's Lean tool."""
    guide = (ROOT / "formal/lean/README.md").read_text(encoding="utf-8")
    table = guide.split("| Script | Rules rendered in part |", 1)[1].split("\n\n", 1)[0]
    rows = re.findall(r"^\| `(\w+\.py)` \| (.+) \|$", table, re.M)
    assert [script for script, _ in rows] == [
        f"sumeragi_{name}_refinement.py" for name in ("driver", "signing", "timeout")
    ]
    modules = "".join(path.read_text(encoding="utf-8") for path in (ROOT / "formal/lean/Sumeragi").glob("*.lean"))
    for script, names in rows:
        (tool,) = set(re.findall(r"tools/(\w+\.lean)", (ROOT / "scripts/formal" / script).read_text(encoding="utf-8")))
        text = (ROOT / "formal/lean/tools" / tool).read_text(encoding="utf-8")
        if tool == "SumeragiDriver.lean":
            text += modules
        rules = re.findall(r"`(\w+)`", names)
        assert rules == sorted(set(rules), key=str.lower)
        assert [rule for rule in rules if f'("{rule}",' not in text] == []


@pytest.mark.parametrize(("key", "original", "changed"), [
    ("executorResultMismatch", "live.result != qc.result", "false"),
    ("executorEncodeParts", "if slot.is_some()", "if false"),
    ("executorCertRefused", "*parts = Some(original);", "*parts = None;"),
    ("executorPreparePending", "pending.telemetry_origin == origin", "true"),
    ("executorPreparePending", "pending.matches(self.live.as_ref(), block, qc)", "true"),
    ("executorPublicationHashes", "for hash in self.valid.as_ref().network_input_hashes()", "for hash in substitute.network_input_hashes()"),
    ("executorAcquireJournal", "hashes.is_none()", "true"),
    ("executorAcquireJournal", "preparation::buffer_refusal(&error)", "other_refusal()"),
    ("executorPending", "original == qc", "true"),
    ("executorPending", "PublicationPhase::Published", "PublicationPhase::Prepared"),
    ("executorPending", "&self.event_block, &staged.executed", "&staged.executed, &staged.executed"),
    ("executorCommitInner", "pending.matches(self.live.as_ref(), block, qc)", "true"),
    ("executorCommitInner", "live.result != qc.result", "false"),
    ("executorCommitInner", "!certificate.admitted_to(&self.state.ivm_execution_budget())", "false"),
    ("executorCommitInner", "live.publication_queue.clone_from(&self.queue);",
     "live.publication_queue = None;"),
    ("executorFinish", "view.latest_block_hash() != Some(pending.state_hash)", "false"),
    ("executorFinish", "let Some(queue) = &pending.queue", "let Some(queue) = &self.queue"),
    ("executorFinish", "remove_committed_hashes_with_state(\n"
     "                pending.hashes.as_slice().iter().copied(),\n                self.state,",
     "remove_committed_hashes(pending.hashes.as_slice().iter().copied(), None,"),
    ("kuraWrite", "original_qc != *qc", "false"),
    ("kuraIndexWitness", "std::ptr::eq(self.block.as_ref(), indexed)", "true"),
    ("kuraIndexWitness", "self.prepared.for_block(self.block).is_some()", "true"),
    ("kuraIndexWitness", "norito::core::unmetered_encode_root()", "true"),
    ("kuraIndexValidation", "block.validate_execution_result_structure().is_ok()", "true"),
    ("kuraIndexValidation", "block.validate_output_merkle_cache().is_ok()", "true"),
    ("kuraWitnessedFrame", "overlay.verify_valid_execution_witness(valid, witness);", "unchecked_identity(valid);"),
    ("kuraCertifyFrame", "identity == self.identity", "true"),
    ("kuraAppendEvidence", "(identity, self.original_inputs)", "(identity, true)"),
    ("kuraValidateAppend", "owner.for_append(block)", "owner.for_append(&owner.block)"),
    ("kuraValidateIdentity", "if original_inputs {", "if true {"),
    ("kuraValidateAfterInputs", "self.lane_merge().is_some()", "false"),
    ("kuraValidateAfterInputs", "TransactionEntrypoint::External(_)", "_"),
    ("kuraValidateAfterInputs", "norito::core::prepaid_validation_active()", "false"),
    ("kuraValidateAfterInputs", "self.validate_auxiliary_commitments()?;", ""),
    ("kuraValidateAfterInputs", "self.validate_result_rows_and_policy()", "Ok(())"),
    ("kuraValidateProposalCommitments", "self.into()", "ProposalCommitments::bound(owner)"),
    ("kuraValidateProposalWith", "header.merkle_root() != inputs.input_root()", "false"),
    ("kuraValidateProposalWith", "header.execution_context_hash() != inputs.context_hash()", "false"),
    ("kuraValidateProposalWith", "c.context.get().is_some() && c.root.get().is_some()", "true"),
    ("kuraValidateProposalWith", "std::ptr::eq(self, inputs.0)", "true"),
    ("kuraValidateProposalWith", "self.validate_auxiliary_commitments()", "Ok(())"),
    ("kuraInputsUnbound", "Self(block, None)", "Self(block, Some(&SHARED))"),
    ("kuraInputsReusable", "norito::core::unmetered_encode_root()", "true"),
    ("kuraInputsReusable", "norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN", "true"),
    ("kuraInputsContext", "self.1.filter(|_| self.reusable())", "self.1"),
    ("kuraInputsContext", "HashOf::new(bundle)", "self.0.header().execution_context_hash().unwrap()"),
    ("kuraInputsRoot", "self.1.filter(|_| self.reusable())", "self.1"),
    ("kuraInputsRoot", "entries.map(TransactionEntrypoint::hash)", "entries.skip(1).map(TransactionEntrypoint::hash)"),
    ("kuraAuxiliaryCommitments", "self.global_beacon_pulse().map(HashOf::new)", "None"),
    ("kuraRowsAndPolicy", "self.validate_attached_result_structure(result)", "Ok(())"),
    ("kuraAttachedStructure", "self.validate_output_rows(&result.outputs,", "self.validate_output_rows(&[],"),
    ("kuraValidateRows", "row.batch_hash != *owner", "false"),
    ("kuraCompareProposal", "compare.position == compare.expected.len()", "true"),
    ("kuraValidateExecuted", "validate_with(block, root_scope, || None)", "validate_with(block, root_scope, || Some(wrong_identity()))"),
    ("kuraValidateIdentity", "result.execution.transaction_input_commitment != input_commitment()", "false"),
    ("kuraCleanRestart", "self.confirm_commit_marker(&marker)?;", ""),
    ("kuraAuditRestart", "self.confirm_commit_marker(marker)?;", ""),
    ("kuraStageRestart", "self.confirm_commit_marker(&marker)?;", ""),
    ("kuraSyncJournals", "FsyncTarget::Hashes", "FsyncTarget::Index"),
    ("kuraSyncSequence", "self.journal_sync_failed = true;", ""),
    ("kuraRefusedStore", "self.journal_sync_failed", "false"),
    # Rust matches the complete continued string token, including its indentation.
    ("kuraRefusedStore", "\n                         unknown until the store is opened again",
     "\n    unknown until the store is opened again"),
    ("kuraAppendRefuses", "self.ensure_journal_syncs_succeeded()?;", ""),
    ("kuraMarkerRefuses", "self.ensure_journal_syncs_succeeded()?;", ""),
    ("kuraPruneRefuses", "self.ensure_journal_syncs_succeeded()?;", ""),
    ("kuraConfirmMarker", "Self::sync_commit_marker_file(&path, parent)?;", "let _ = parent;"),
    ("kuraConfirmMarker", "self.read_commit_marker()?.as_ref() != Some(expected)", "false"),
    ("kuraExactWire", "Hash::new(&bytes) != wire_hash", "false"),
    ("kuraExactWire", "confirmed.length != slot.length", "false"),
    ("kuraHeightGuard", "actual_height > expected_next_height", "false"),
    ("actionInventory", "Send Broadcast", "Broadcast Send"),
    ("applyEnqueue", "push_back(", "push_front("),
    ("applyNext", "self.halted.is_some() || self.running.is_some()", "self.halted.is_some()"),
    ("applyNext", "self.stage != Stage::Fresh", "self.stage == Stage::Fresh"),
    ("applyStep", "ExecOp::Append(commit)", "ExecOp::Commit(commit)"),
    ("applyPrepare", "if local == commit.qc.result", "if local != commit.qc.result"),
    ("applyPrepare", "self.stage = if self.appended", "self.stage = if !self.appended"),
    ("applyAppend", "if durable {", "if !durable {"),
    ("applyPublish", "self.commits.pop_front()?", "self.commits.pop_back()?"),
    ("applyPublish", "block_hash: commit.qc.block_hash", "block_hash: commit.qc.result"),
    ("applyPublish", "config: *config,", "config: Default::default(),"),
    ("applyUnmatched", "self.running = Some(running);", "self.running = None;"),
    ("applyDoneHead", "let running = running?;", "let running = Running::Commit;"),
    ("applyRetryReady", ".is_pending()", ".is_ready()"),
    ("applyRecoveryRefusal", "Self::Committed(Err(PublicationError::RecoveryRefusal(original)))",
     "Self::Committed(Err(PublicationError::Retryable(original)))"),
    ("bitmapGet", "index % 8", "7 - index % 8"),
    ("bitmapCount", "byte.count_ones()", "byte.count_zeros()"),
    ("bitmapWidth", "last >> (n % 8) == 0", "true"),
    ("bitmapIndices", "0..8u32", "1..8u32"),
    ("bitmapIndexOf", "ValidatorIndex::MAX", "0"),
    ("commitInstallBody", "parent_result: old.result", "parent_result: c.result"),
    ("commitFlushPending", "header.parent_result != front.parent_result", "false"),
    ("commitInstallGuard", "c.height != self.height", "c.height < self.height"),
    ("commitInstallVerify", "!via.trusted()", "via.trusted()"),
    ("commitInstallTrusted", "Self::Formed | Self::Sync", "Self::Status | Self::Sync"),
    ("commitInstallKeys", "!bitmap.is_well_formed(self.n())", "false"),
    ("delayedDispatch", "self.on_body(block)", "drop(block)"),
    ("delayedMaxWants", "= 5", "= 6"),
    ("delayedWant", "self.wants.len() >= MAX_WANTS", "self.wants.len() > MAX_WANTS"),
    ("wantedBodyHash", "!block.admitted_to(&self.body_budget)", "false"),
    ("wantedBodyHash", "block.source().config() != config", "false"),
    ("wantedBodyHash", "self.wants.get(&bh)?", "self.wants.values().next()?"),
    ("wantedBodyHash", "block.header().height != want.height", "false"),
    ("wantedBodyHash", "Some(bh)", "None"),
    ("bodyReceived", "self.wanted_body_hash(&block)", "Some(block.hash(&*self.crypto))"),
    ("bodyReceived", "self.after_body(bh);", ""),
    ("acquisitionDispatch", "if self.in_flight", "if !self.in_flight"),
    ("acquisitionDispatch", "self.work.pop_front()", "self.work.front().cloned()"),
    ("acquisitionDispatch", "self.in_flight = true", "self.in_flight = false"),
    ("servedToLocal", "self.local.extend", "drop"),
    ("completedAcquisitions", "source == block.source()", "source.block_hash() == block.source().block_hash()"),
    ("completedAcquisitions", "!matches!", "matches!"),
    ("pendingAcquisition", "block.source() == source", "true"),
    ("pendingAcquisition", "self.core.wanted_body_hash(block).is_some()", "true"),
    ("pendingAcquisition", "self.local.iter().any", "self.local.iter().all"),
    ("putBody", "self.wants.remove(&bh);", ""),
    ("delayedNeeded", "self.pending_apply.iter()", "self.pending_apply.iter().skip(1)"),
    ("delayedPrune", "wanted.contains(bh)", "!wanted.contains(bh)"),
    ("feedbackTake", "std::mem::take(&mut self.events)", "self.events.clone()"),
    ("feedbackCollect", "self.local.push_back(event)", "self.local.push_front(event)"),
    ("feedbackCollect", "self.core.handle(self.now, event)", "self.core.handle(self.now, Event::Tick)"),
    ("feedbackHandle", "self.core.handle(now, event)", "self.core.handle(now, Event::Tick)"),
    ("feedbackLoop", "kernel.handle(now, event)", "drop(event)"),
    ("feedbackLoop", "let first_output = kernel.out.len();", "let first_output = 0;"),
    ("feedbackLoop", "commit_contradiction(&kernel, first_output)", "commit_contradiction(&kernel, kernel.out.len())"),
    ("feedbackLoop", "return Err(Worker::Loop);", "continue;"),
    ("feedbackHalted", "self.halted.is_some()", "self.halted.is_none()"),
    ("feedbackServeOnly", "msg.instance() == &self.instance", "true"),
    ("feedbackRecovery", "!cfg!", "cfg!"),
    ("feedbackDiverged", "self.halt(HaltReason::ApplyDiverged { height })", "drop(height)"),
    ("feedbackHalt", "self.halted = Some(reason)", "self.halted = None"),
    ("crashReplayRange", "saturating_add(1)", "saturating_add(2)"),
    ("crashReplayPrepare", "CommitTelemetryOrigin::HistoricalReplay", "CommitTelemetryOrigin::Forward"),
    ("crashReplayResult", "result == qc.result", "result != qc.result"),
    ("routeVerifyQC", "pks.len() < needed", "false"),
    ("routeCachedQC", "qc.epoch != active.epoch.id", "false"),
    ("routeSyncCheck", "header.parent_result == self.tip.result", "true"),
    ("routeRecommitCandidate", "tip_height.checked_add(2)", "tip_height.checked_add(1)"),
    ("routeRestoreCandidate", "self.install_commit(qc);", "drop(qc);"),
    ("routeRecommit", "Some(qc.height) == tip_height.checked_add(1)", "true"),
    ("initialRange", "tip.height.saturating_add(2)", "tip.height.saturating_add(3)"),
    ("initialRange", "tip.height.checked_add(2)", "tip.height.checked_add(1)"),
    ("heightSlot", ".get(&height)", ".get(&self.height)"),
    ("slotReady", "Self::Ready(config) => Some(config)", "Self::Ready(config) => None"),
    ("noticeResume", "self.check_anchoring();", ""),
    ("noticeResume", "self.enter_height(next, true)", "self.enter_height(next, false)"),
    ("noticeResume", "a.saturating_add(1) == self.height", "true"),
    ("checkAnchoring", "self.config(t.saturating_add(2))", "self.config(t.saturating_add(1))"),
    ("maybeExecute", "if !parent_ready", "if parent_ready"),
    ("noticeAccept", "self.applied.checked_add(1)", "self.applied.checked_add(2)"),
    ("noticeAccept", "bh == self.tip.block_hash", "true"),
    ("noticeUpdates", "height.checked_add(2)", "height.checked_add(1)"),
    ("noticeUpdates", "if existing == slot", "if existing != slot"),
    ("noticeUpdates", "&& crate::pacemaker::validate_height", "&& ignored::validate_height"),
    ("commitWorkerAppend", "durable: true", "durable: false"),
    ("commitWorkerAppend", "blocks.append(&commit.block, &commit.qc)", "blocks.append(&old.block, &commit.qc)"),
    ("commitWorkerPublish", "executor.commit(&commit.block, &commit.qc)", "executor.commit(&commit.block, &old.qc)"),
    ("commitWorkerPrepare", "executor.prepare(&commit.block, &commit.qc)", "executor.prepare(&other.block, &commit.qc)"),
    ("commitWorkerLoop", "Input::Done(Completion::Exec(done))", "Input::Done(Completion::Exec(old))"),
    ("commitWorkerLoop", "matches!(done, ExecDone::Committed(Ok(_)))", "true"),
    ("commitWorkerLoop", "tx.send(Input::Done(floor)).is_err()", "tx.send(Input::Done(floor)).is_ok()"),
    ("commitWorkerPoll", "if let ExecOp::Build { height, .. } = &op", "if let ExecOp::Commit(height) = &op"),
    ("commitWorkerPoll", "ops.push(Op::Exec(op));", ""),
    ("commitWorkerFloor", "self.exec.aim_build(height, at);", "self.exec.done(now, height);"),
    ("commitWorkerAim", "self.build_pause = None;", "self.running = None;"),
    ("commitWorkerHint", "applied.saturating_add(1)", "applied"),
    ("commitWorkerHint", "catch_unwind(AssertUnwindSafe(|| executor.time_to_next_block()))", "Ok(executor.time_to_next_block())"),
    ("commitWitnessLimit", "= 2048", "= 2047"),
    ("noticePrune", "*h >= floor", "*h > floor"),
    ("noticeDispatch", "*header, config", "*header, original"),
    ("commitCollectEvent", "push_back(event)", "push_front(event)"),
    ("commitDeliverHead", "exec.commit(block, commit_qc)", "exec.skip(block, commit_qc)"),
    ("voteRoute", "self.stage >= 2", "self.stage >= 1"),
    ("voteRoute", "Some(tail) != self.my_index()", "Some(tail) == self.my_index()"),
    ("castVote", "self.route(&vote);", "self.pool_insert(&vote);"),
    ("tryCommitVote", "self.safety.is_none()", "self.safety.is_some()"),
    ("voteHeader", "VoteKind::Commit => crate::api::SigningKind::Commit",
     "VoteKind::Commit => crate::api::SigningKind::Prepare"),
    ("commitSign", "self.sign(me.slot,", "self.sign(me.index,"),
    ("voteFooter", "signer: me.index", "signer: me.slot"),
    ("coreSendVote", "!self.is_local_key(&to)", "self.is_local_key(&to)"),
    ("coreBroadcastVote", "!to.is_empty()", "to.is_empty()"),
    ("voteMemberKey", "committee.get(index)", "committee.get(0)"),
    ("voteProxyTail", "self.order[self.q - 1]", "self.order[0]"),
    ("voteCommitteeGet", "self.members.get(usize_of(index))", "self.members.first()"),
    ("voteUsizeIndex", "usize::try_from(index)", "usize::try_from(0u32)"),
    ("voteMyIndex", "|me| me.index", "|me| 0"),
    ("forwardUnicast", "self.send(vec![to], msg)", "self.send(vec![], msg)"),
    ("deliverWire", "self.shared.frame_limit", "usize::MAX"),
    ("admitPeer", "own.contains(&from) ||", "own.contains(&from) &&"),
    ("receiveOuterGuard", "!shared.alive.load", "shared.alive.load"),
    ("receiveLockedGuard", "try_lock()", "lock()"),
    ("receiveLockedGuard", "if shared.node_gate.is_closed() ||", "if shared.node_gate.is_closed() &&"),
    ("receiveEnqueue", "msg.traffic_class()", "TrafficClass::Bulk"),
    ("lanePush", "queue.remove(oldest)", "queue.pop_back()"),
    ("lanePush", "!is_status(m)", "is_status(m)"),
    ("lanePop", "Bound::Excluded(last)", "Bound::Included(last)"),
    ("lanePop", "queue.pop_front()", "queue.pop_back()"),
    ("ingressPop", "[2, 0, 1]", "[0, 2, 1]"),
    ("receiveVoteHeight", "x.height", "x.view"),
    ("roundHeight", "height <= self.tip.height", "height < self.tip.height"),
    ("roundHeight", "&& !self.awaiting", "&& self.awaiting"),
    ("intakeGuard", "msg.instance() != &self.instance", "msg.instance() == &self.instance"),
    ("receiveOnVote", "!in_window", "in_window"),
    ("receiveOnVote", "self.verifier(&self.cfg).verify_vote(&x).is_err()", "false"),
    ("receiveVerifyKey", "epoch != self.epoch", "epoch == self.epoch"),
    ("receiveSameValue", "a.value() == b.value()", "a.block_hash == b.block_hash"),
    ("receiveContentValue", "(self.block_hash, self.result)", "(self.result, self.block_hash)"),
    ("receivePreimage", "result.as_bytes()", "bh.as_bytes()"),
    ("receiveSigningPrefix", "out.push(kind)", "out.push(KIND_PREPARE)"),
    ("receiveEpoch", "epoch.context.as_bytes()", "Hash32::ZERO.as_bytes()"),
    ("receiveKindByte", "Self::Commit => preimage::KIND_COMMIT", "Self::Commit => preimage::KIND_PREPARE"),
    ("receivePrepareKind", "0x02", "0x03"),
    ("receiveSigTag", 'b"sumeragi/sig"', 'b"sumeragi/qc"'),
    ("poolPut", "*slot = Some(vote)", "*slot = None"),
    ("poolTryForm", "votes.truncate(q)", "votes.truncate(q - 1)"),
    ("poolInsert", "self.try_form_qc(x)", "self.retry_certificates()"),
    ("poolSameHeight", "!self.awaiting", "self.awaiting"),
    ("poolFormQC", "vote.epoch != first.epoch", "vote.epoch == first.epoch"),
    ("poolFormQC", "vote.result != first.result", "vote.result == first.result"),
    ("poolFormQC", "signers.get(vote.signer)", "false"),
    ("poolSeen", "Some(vote.signer) != except", "Some(vote.signer) == except"),
    ("transportOpGate", "return Err(Worker::Loop);", "continue;"),
    ("transportOp", "for peer in &to", "for peer in to.iter().rev()"),
    ("transportOp", "drop(self.net.send(peer, &frame));", "break;"),
    ("transportOp", "if let Some(frame) = serve::frame(&msg)", "if !to.is_empty() && let Some(frame) = serve::frame(&msg)"),
    ("transportFrame", "*msg.instance()", "Hash32([0; 32])"),
    ("transportFrame", "msg.traffic_class()", "TrafficClass::Bulk"),
    ("transportFrame", "bytes: bytes.into()", "bytes: Vec::new().into()"),
    ("transportFrame", "None", "Some(dummy_frame())"),
    ("wireInstance", "Self::Vote(x) => &x.instance", "Self::Vote(x) => &x.epoch"),
    ("wireInstance", "Self::Timeout(t) => &t.instance", "Self::Timeout(t) => &t.epoch"),
    ("wireTag", "Self::Vote(_) => 1", "Self::Vote(_) => 3"),
    ("wireTag", "Self::Timeout(_) => 3", "Self::Timeout(_) => 7"),
    ("wireTrafficClass", "self.wire_tag()", "7"),
    ("wireClassOfTag", "1..=6 | 8 | 10", "2..=6 | 8 | 10"),
    ("wireClassOfTag", "Some(TrafficClass::Control)", "Some(TrafficClass::Bulk)"),
    ("transportContain", "catch_unwind(AssertUnwindSafe(f))", "f()"),
    ("physicalSend", "return SendOutcome::Closed;", "return self.net.send(to, frame);"),
    ("wrapBackpressure", "pending,", "pending: retry(pending),"),
    ("enterTransportGate", "state & CLOSED != 0", "state & CLOSED == 0"),
    ("enterTransportGate", "state.checked_add(OPERATION)", "Some(state.wrapping_add(OPERATION))"),
    ("transportGateConstants", "OPERATION: usize = 2", "OPERATION: usize = 1"),
    ("wrapTransport", "Arc::clone(&shared.node_gate)", "Arc::new(NodeGate::new())"),
    ("dispatchOwners", "net,", "net: Arc::clone(&driver.net),"),
    ("nextInput", "self.core.next_wakeup() <= now", "self.core.next_wakeup() < now"),
    ("kernelWake", ".min(self.persist.wakeup())", ".max(self.persist.wakeup())"),
    ("idleWait", ".min(shared.pending_message_wakeup())", ".max(shared.pending_message_wakeup())"),
    ("idleWait", ".saturating_sub(clock.now())", ".saturating_add(clock.now())"),
    ("coreWakeup", ".min()", ".max()"),
    ("coreWakeup", ".unwrap_or(Millis::MAX)", ".unwrap_or(0)"),
    ("deadlineTable", '("view", self.view_deadline())', '("view", self.probe_deadline())'),
    ("messagePayloadBytes", "_ => 0,", "_ => 8,"),
    ("messagePayloadBytes", "_ => 0,", "WireMessage::Timeout(_) => 1, _ => 0,"),
    ("messagePayloadBytes", "_ => 0,", "WireMessage::Vote(_) => 1, _ => 0,"),
    ("payloadBytes", "=> message_payload_bytes(msg)", "=> 1"),
    ("dispatchTick", "self.on_tick()", "self.finish_call()"),
    ("timeoutAttempt", "filter(|timeout| timeout.view == w)", "filter(|timeout| timeout.view <= w)"),
    ("timeoutAttempt", "t.view != w", "t.view == w"),
    ("timeoutAttempt", "t > w || (t == w && !retry)", "t > w"),
    ("timeoutAttempt", "|| self.high_pqc.clone(), |t| t.high_pqc", "|| self.high_pqc.clone(), |_| self.high_pqc.clone()"),
    ("recordSnapshot", "record.lock.clone_from", "record.timeout = None; record.lock.clone_from"),
    ("prepareArm", "vote.result == result", "true"),
    ("prepareArm", "if admission.result() != result", "if false"),
    ("prepareArm", "self.safety.as_mut()?.prepare_signature = Some(signature.clone());", "self.safety.as_mut()?.prepare_signature = None;"),
    ("prepareSigner", "admission.check(request)?;", "let _ = admission;"),
    ("admissionCheck", "self.0.check(request)", "Ok(())"),
    ("verifyPrepareSignature", "first.view >= last.view", "first.view > last.view"),
    ("verifyPrepareSignature", "!self.verifies_prepare(crypto, *first, signature)", "false"),
    ("verifyPrepareSignature", "self.verifies_prepare(crypto, vote, signature)", "true"),
    ("verifyPrepareVote", "&self.key,", "&another_key,"),
    ("verifyPrepareVote", "&vote.result,", "&vote.block_hash,"),
    ("buildTimeout", "high_pqc.as_ref().map(|qc| qc.view)", "None"),
    ("restoreTimeoutFence", "record.timeout_view()", "None"),
    ("rebuildTimeout", "t.view, t.high_pqc", "t.view, self.high_pqc.clone()"),
    ("installTimeout", "clone_from(&timeout)", "take()"),
    ("buildTimeout", "view: w,\n            high_pqc,", "view: w, high_pqc: None,"),
    ("gated", "Action::StoreBody { .. }", "Action::Broadcast { .. }"),
    ("droppable", "Action::ServeBlocks { .. }", "Action::CommitBlock { .. }"),
    ("persisting", "Some(seq)", "None"),
    ("superseded", "seq >= old", "seq > old"),
    ("admit", "Some(seq) if gated(&action)", "Some(seq) if !gated(&action)"),
    ("hold", "self.held.push_back", "self.held.push_front"),
    ("release", "self.held.front()", "self.held.back()"),
    ("queueNew", "durable: 0", "durable: 1"),
    ("queuePush", "self.last_seq += 1", "self.last_seq += 2"),
    ("pushRecord", "*seq != old", "*seq == old"),
    ("queuedRecord", "r.key == record.key", "true"),
    ("queueNext", "self.queue.pop_front()", "self.queue.pop_back()"),
    ("queueDone", "self.in_flight == Some(seq)", "self.in_flight != Some(seq)"),
    ("queueFailed", "self.queue.push_front", "self.queue.push_back"),
    ("backoffDelay", "self.max.max(1)", "self.max.min(1)"),
    ("routeRecord", "superseded(old, seq)", "superseded(seq, old)"),
    ("routeHeld", "if let Some(effect) = self.barrier.admit(gated)", "if let Some(effect) = Some(gated)"),
    ("completeAck", "self.barrier.release(durable)", "self.barrier.release(seq)"),
    ("completeAck", "acknowledge_dispatched_prepare(seq, durable)", "acknowledge_dispatched_prepare(seq, seq)"),
    ("replayThreshold", "n.saturating_sub(1) / 3", "n / 3"),
    ("replayQuorum", "n - fault_threshold(n)", "n"),
    ("replaySlots", "q.saturating_mul(2)", "q"),
    ("replayBound", "3 * 2 * n + prepare_replay_slots(n)", "3 * 2 * n"),
    ("replayFootprint", "self.votes.len() + self.prepare_replay.votes.len()", "self.votes.len()"),
    ("replayRecover", "self.tip.height != parent", "false"),
    ("replayRecover", "Some(self.height) != parent.checked_add(1)", "false"),
    ("replayRecover", "[first, last]", "[last, first]"),
    ("replayRetain", "self.prepare_replay.votes.first()", "self.prepare_replay.votes.last()"),
    ("replayRetain", "first.view >= last.view", "first.view > last.view"),
    ("replayWrite", "self.core.retain_first_prepare(record);", ""),
    ("replayStored", "record.lock.is_some()", "false"),
    ("replayStored", "hash == prepared.block_hash && len != 0", "true"),
    ("replayStored", "self.verifier(&self.cfg).verify_vote(&vote).ok()?;", ""),
    ("replayAck", "durable == seq", "durable >= seq"),
    ("replayAck", "*id == seq", "true"),
    ("replayDispatch", "&vote.sig == record.prepare_signature.as_ref()?", "true"),
    ("replayAccept", "!= Some(&vote)", "== Some(&vote)"),
    ("replayAccept", "v.view >= vote.view", "v.view > vote.view"),
    ("replayAccept", "votes.retain(|v| v.view == first_view);", "votes.truncate(1);"),
    ("replayRetire", "self.high_pqc.is_some()", "false"),
    ("replayRequest", "!self.prepare_replay.votes.is_empty()", "true"),
    ("replayIntake", "collector.clone().count() >= self.cfg.committee.q()", "votes.len() >= self.cfg.committee.q()"),
    ("replayIntake", "prior.signer == vote.signer", "false"),
    ("replayIntake", "self.verifier(&self.cfg).verify_vote(vote).is_err()", "false"),
    ("replayBroadcast", ".chain(relay)", ""),
    ("replayBroadcast", "pool.iter().filter(|v| v.view == candidate.view).count() == q", "pool.len() == q"),
    ("replayBroadcast", "votes.extend(collector);", "votes.extend(pool);"),
    ("replayBroadcast", "self.verifier(&self.cfg).verify_qc(&qc).is_err()", "false"),
    ("replayRound", "self.receive_prepare_replay(&round);", ""),
    ("replayRefusal", "self.core.request_prepare_replay();", ""),
    ("replayWrite", "_ => None,", "_ => self.dispatched_prepare,"),
    ("completeFailure", "self.persist.failed(seq, write, now)", "self.persist.failed(seq, write, 0)"),
    ("installHighQC", "view > q.view", "view >= q.view"),
    ("localKey", "&k.pk == key", "&k.pk != key"),
    ("timeoutRecipients", "!self.is_local_key(key)", "self.is_local_key(key)"),
    ("enqueueSend", "!self.own.contains(k)", "self.own.contains(k)"),
    ("forwardBroadcast", "self.send(to, msg)", "self.send(Vec::new(), msg)"),
    ("outputLimit", "64", "63"),
    ("drainOutputs", ".drain(..batch)", ".drain(batch..)"),
    ("clearOutputs", "Op::Send { .. } | Op::Exec(_)", "Op::Exec(_)"),
    ("recoveryGuard", "!matches!(", "matches!("),
    ("fileOrder", "file.write_all(tail)?", "file.write_all(head)?"),
    ("fileOrder", "iroha_fs::sync_file_before_rename(&file)?", "let _ = iroha_fs::sync_file_before_rename(&file)"),
    ("fileOrder", "sync_dir(faults, dir)", "Ok(())"),
    ("windowsFileOrder", "file.write_all(tail)?", "file.write_all(head)?"),
    ("windowsFileOrder", "rename_handle(&file, &destination, mode)?;", ""),
    ("windowsFileOrder", "self.sync()?;", ""),
])
def test_changed_decision_rejected(gate, live, lean, key, original, changed):
    rules, _ = live
    mutated = replace_one(rules[key], original, changed)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({key: mutated}, {key: lean[key]}, ROOT)


def test_premature_rename_rejected(gate, live, lean):
    tail = live[0]["fileOrder"]
    segment = "takeover.publish(&temp, &target)?;"
    moved = replace_one(tail, segment, "")
    moved = replace_one(moved, "file.write_all(tail)?;", segment + "file.write_all(tail)?;")
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({"fileOrder": moved}, {"fileOrder": lean["fileOrder"]}, ROOT)


def test_signing_before_persistence_is_rejected(gate, live, lean):
    method = live[0]["timeoutAttempt"]
    moved = replace_one(method, "self.persist();", "")
    moved = replace_one(moved, "self.mine.timeout = Some(timeout.clone());",
                        "self.persist(); self.mine.timeout = Some(timeout.clone());")
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({"timeoutAttempt": moved}, {"timeoutAttempt": lean["timeoutAttempt"]}, ROOT)


def test_due_tick_after_local_input_is_rejected(gate, live, lean):
    source = live[0]["nextInput"]
    begin = source.index("if self.core.next_wakeup()")
    end = source.index("}", begin) + 1
    branch = source[begin:end]
    moved = replace_one(source, branch, "")
    moved = replace_one(moved, "let (from, msg)", branch + "\n        let (from, msg)")
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({"nextInput": moved}, {"nextInput": lean["nextInput"]}, ROOT)


@pytest.mark.parametrize(("item", "first", "second"), [
    ("castVote", "self.route(&vote);", "self.pool_insert(&vote);"),
    ("tryCommitVote", "self.persist();", "self.cast_vote(me, VoteKind::Commit, (bh, result));"),
])
def test_vote_call_order_checked(gate, live, lean, item, first, second):
    source = live[0][item]
    moved = replace_one(source, first, "")
    moved = replace_one(moved, second, second + first)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({item: moved}, {item: lean[item]}, ROOT)


@pytest.mark.parametrize(("key", "original", "changed"), [
    ("deliverDecoded", "if queued {", "if !queued {"),
    ("wireDecodeBounded", "norito::decode_canonical(bytes)", "norito::decode_canonical(&bytes[1..])"),
    ("ownedFrameMacro", "Self::PayloadManifest(value)=>Some", "Self::PayloadManifest(value)=>None"),
    ("messageIntake", "self.on_round_message(from, round)", "self.serve_only(from, round)"),
    ("headerPreimage", "header.parent_result.as_bytes()", "header.parent_hash.as_bytes()"),
    ("headerHashMarker", "Self::LENGTH - 1", "0"),
    ("appliedParentContext", "self.tip.height == self.applied", "self.tip.height >= self.applied"),
    ("wantedBodyHash", "block.source().instance() != self.instance", "false"),
    ("restartReplayRange", ".verify_replayed_state_commitment()", ".ignore_replayed_state_commitment()"),
    ("restartGenesis", "state.kura().has_taira_archive()", "false"),
    ("executorInstance", "authenticated_root(view)", "other_root(view)"),
    ("executorRoot", "match taira_context(view)?", "match None"),
    ("executorTaira", "parent.result() != pins.archived_result", "false"),
    ("executorTaira", "tip.result().0 != pins.current_result", "false"),
    ("executorTaira", "anchor.record.height != cut.height", "false"),
    ("executorTaira", "kura.get_durable_block_hash(index) != Some(hash)", "false"),
    ("executorArchiveWire", "Hash::new(bytes.as_slice()) != audited", "false"),
    ("restartArchivedSuffix", "last_archived < restored", "last_archived <= restored"),
    ("restartArchivedSuffix", "height < stored", "height <= stored"),
    ("restartArchivedSuffix", "self.fastpq_target.is_none()", "true"),
    ("restartArchivedSuffix", 'self.lanes == copied_root.join("lanes")', "true"),
    ("restartReplayState", "!kura.is_temporary_staging()", "false"),
    ("restartReplayState", ".authenticate_restored_keyed_state()", ".ignore_restored_keyed_state()"),
    ("restartReplayState", "!kura.is_temporary_staging()", "false"),
    ("restartReplayState", "&& isolated_source.is_none()", "&& true"),
    ("restartArchivedSuffix", 'self.lanes == copied_root.join("lanes")', "true"),
    ("restartArchivedSuffix", "last_archived < restored", "last_archived <= restored"),
    ("restartArchivedSuffix", "height < stored", "height <= stored"),
    ("restartReplayRetire", "if original != qc", "if false"),
    ("routeCacheReset", "self.set.clear();", "self.set.reserve(1);"),
    ("routeCachedTC", "self.cert_cache.insert(qc_digest);", "drop(qc_digest);"),
    ("routeNextProposal", "Via::ParentQc", "Via::Formed"),
    ("routeStatus", "self.commit_height(qc.clone(), Via::Status)", "self.commit_height(qc.clone(), Via::Formed)"),
    ("onTick", "self.sign_timeout(self.view);", "self.sign_timeout(0);"),
    ("qcDigest", "crypto.hash(&qc_digest_preimage(qc))", "Hash32::ZERO"),
    ("qcDigestPreimage", "out.extend_from_slice(qc.result.as_bytes());", ""),
    ("restartNew", "check_init(&init, &*crypto, &configs)?;", ""),
    ("restartBlank", "applied: tip.height", "applied: 0"),
    ("restartCheckInit", "if !later_valid", "if false"),
    ("installHeight", "self.install_commit(c);", "drop(c);"),
    ("handleCore", "self.on_tick()", "self.finish_call()"),
    ("handle", "self.route(actions);", "self.route(actions.into_iter().rev().collect());"),
    ("startNode", "FileRecordStore::open(&config.records_dir", "FileRecordStore::open(&config.installation_log"),
    ("startNode", "guard_signing_key(&node_gate, &records, &key, &driver)?;", ""),
    ("laneCreation", "height.saturating_add(2)", "height.saturating_add(1)"),
    ("spawnLanes", "Self::new(inputs)?", "Self::new(unchecked)?"),
    ("laneBoot", "applied.max(record.height)", "record.height"),
    ("laneBoot", "record.instance == inputs.global_instance", "true"),
    ("laneBoot", "RecordState::Absent => None", "RecordState::Absent => Some(0)"),
    ("laneReconcile", "record.active_from > applied", "false"),
    ("laneEligible", "record.incarnation == key.1", "true"),
    ("prepareLane", "self.boot_height", "Some(0)"),
    ("laneProvenance", "active_from > height", "active_from >= height"),
    ("laneProvenance", "Some(false)", "Some(true)"),
    ("installRecords", "generated || assert_fresh", "true"),
    ("installUnderLock", "let _installation = store.installation();", ""),
    ("installUnderLock", "may_seed(&log, key, generated)", "generated"),
    ("reconcileStore", "generated: false", "generated: true"),
    ("guardSigningKey", "cause.is::<super::records::ContradictedKey>()", "false"),
    ("bindSigningKey", "records.check_signing_key(key)?;", ""),
    ("bindSigningKey", "signing.key != *key", "false"),
    ("keyContradicted", "load(Ordering::Acquire)", "load(Ordering::Relaxed)"),
    ("commitContradiction", "LocalFault::RecordContradicted { .. }", "LocalFault::RecordContradicted { height: 0, .. }"),
    ("commitContradiction", "mark_contradiction(&signing.key)", "check_signing_key(&signing.key)"),
    ("closeNodeGate", "fetch_or(CLOSED,", "fetch_or(0,"),
    ("startKernel", "kernel.route(actions.clone())", "kernel.route(Vec::new())"),
    ("signTimeout", "self.persist();", "if false { self.persist(); }"),
    ("buildTimeout", "signer: me.index", "signer: 0"),
    ("nativePrepareSigner", "fn public_key(&self)", "fn sign_prepare_override(&self) {} fn public_key(&self)"),
    ("certifiedFor", "out.push(q.result)", "out.clear()"),
    ("kuraCommitPending", "self.read_synced_commit_marker(&expected_marker)", "self.read_commit_marker()"),
    ("kuraStoreBlock", "self.store_block_with_index_witness(block, None)", "Ok(())"),
    ("kuraProposalComparison", "!block.matches_publication_proposal_wire(wire)?", "false"),
    ("kuraPublicationProjection", "self.lane_merge().is_none()", "true"),
    ("kuraPublicationProjection", "frame_probe(&self.payload, frame)", "None"),
    ("kuraPublicationProjection", "Self::matches_proposal_wire(&proposal, wire,", "Self::matches_proposal_wire(&proposal, &[],"),
    ("kuraPublicationProjection", "Proposal::new(self)?.checked_payload_len()", "Ok(0)"),
    ("kuraPublicationProjection", "self.matches_original_proposal_wire(wire)", "Ok(true)"),
    ("kuraProposalComparison", "block.lane_merge().is_some()", "false"),
    ("kuraProposalComparison", "!parent::closed_transfer_body(block)", "false"),
    ("kuraPublicationField", "std::ptr::eq(p.block, block)", "true"),
    ("kuraPublicationField", "p.registry.current()", "true"),
    ("kuraPublicationField", "core::unmetered_encode_root()", "true"),
    ("kuraPublicationField", "core::max_archive_len() == p.archive_limit", "true"),
    ("kuraParentPublish", "Image::ptr_eq(&witness.image, image)", "true"),
    ("kuraParentCache", "SharedSignedBlock::ptr_eq(block, &resident)", "true"),
    ("kuraParentCache", "if image.wire.as_slice() != wire {", "if false {"),
    ("kuraCompareRanges", "verify_exact_payload(&Elements(values), bytes)", "verify_exact_payload(&Elements(values), &[])"),
    ("kuraRangeVisit", "job.1 = None;", "return;"),
    ("kuraRangeFill", "written != self.widths", "false"),
    ("kuraRangeFrame", "std::ptr::eq(bytes, self.body)", "true"),
    ("kuraProposalWriter", "self.0.truncate(0)", "self.0.truncate(1)"),
    ("kuraCanonicalStoredWire", "commit_certificate: self.commit_certificate.as_ref().map(OutputFieldRef)", "commit_certificate: None"),
    ("kuraStoredMap", "template.matches(row)", "true"),
    ("kuraProjectionEntrypoints", "self.0.iter()", "self.0.iter().rev()"),
    ("kuraStoredTemplate", "row.width == self.quantities.len()", "true"),
    ("kuraStoredTemplate", "row.delta.from_smt_witness == self.first.from_smt_witness", "true"),
    ("kuraStoredTemplate", "self.hashes.iter().zip(row.hashes)", "self.hashes.iter().zip(row.hashes.into_iter().rev())"),
    ("kuraCanonicalStoredWire", "norito::core::to_bytes_in_with_prefix(&stored, &mut frame, &[Self::WIRE_VERSION])?", "frame.extend_from_slice(bytes)"),
    ("kuraCanonicalStoredWire", "hint as u64 <= norito::core::max_archive_len()", "true"),
    ("kuraCheckStorageBudget", "Self::block_required_bytes(block, measured.as_mut())?", "0"),
    ("kuraBlockRequiredBytes", ".saturating_add(SIZE_OF_BLOCK_HASH)", ""),
    ("kuraBuildIndex", "!Self::index_outputs_valid(block, witness)", "false"),
    ("kuraAppendBatch", "self.read_synced_commit_marker(&stage.new_marker)", "self.read_commit_marker()"),
    ("kuraSyncMarker", "Self::sync_commit_marker_file_after(path, parent, None)", "Ok(())"),
    ("kuraSyncMarkerAfter", "sync_dir(parent)", "Ok(())"),
    ("kuraSyncMarkerAfter", "if !fresh.is_some_and(", "if fresh.is_some_and("),
    ("kuraWriteMarker", "fresh.as_ref())?;", "None)?;"),
    ("kuraCaptureCapacity", "if self.frozen_execution_output_capacity.is_some()", "if false"),
    ("kuraCaptureCapacity", "&& self.genesis_runtime_foundation.is_none()", ""),
    ("kuraCaptureCapacity", "crate::runtime::lifecycle_support::c10_outputs_required(&self.world)", "false"),
    ("kuraC10OutputsRequired", "c10_for_selection(world, world.runtime_selection())", "false"),
    ("kuraC10ForSelection", "super::catalog::ivm_c10::selected(selection)", "false"),
    ("kuraC10ForSelection", "!world.c10_contract_profiles().is_empty()", "false"),
    ("kuraC10ForSelection", "!world.c10_triggers().is_empty()", "false"),
    ("kuraBoundSeal", "attachment.verify_binding(sealed).is_ok()", "true"),
    ("kuraValidWire", "wire.0 <= norito::core::max_archive_len()", "true"),
    ("kuraValidWire", "!norito::core::encode_work_accounting_active()", "true"),
    ("kuraValidMutation", "self.sealed_wire = None;", ""),
    ("kuraValidSign", "self.block_mut()", "self.block"),
    ("kuraValidReplace", "self.block_mut().replace_signatures(signatures)", "self.block.replace_signatures(signatures)"),
    ("kuraValidWitness", "|| Ok(measured)", "|| Ok(stale)"),
    ("kuraVerifiedAttachment", "self.bound_seal(&attachment)?", "self.unchecked_seal()?"),
    ("kuraSealAfterAttach", "attachment.block.commit_certificate().is_none()", "true"),
    ("kuraSealAfterAttach", "self.stage_keyed_output_membership(proposal.checked()?)?;", ""),
    ("kuraMintSeal", "state.stage_keyed_output_membership(block)?;", ""),
    ("kuraReceiptSelection", "!crate::runtime::keyed_state::selected(current)", "false"),
    ("kuraStageKeyedMembership", "self.stage_prepaid_ordinary_carrier_membership(block, height)", "Ok(())"),
    ("kuraStageKeyedMembership", "ExecutionOutputSealError::Membership(original)", "ExecutionOutputSealError::Owner(original.to_string())"),
    ("kuraStageKeyedMembership", "stage_prepaid_ordinary_carrier_membership(block, height)", "stage_unfunded(block, height)"),
    ("kuraPrepaidMembership", "if !matches {", "if false {"),
    ("kuraMembershipSource", "self.filled_source == Some(binding)", "true"),
    ("kuraSealBoundMeasurement", "std::ptr::eq(measured.block, block)", "true"),
    ("kuraCheckWitnessWith", "if norito::core::decode_limits_active()", "if false"),
    ("kuraValidateSealWith", "appended_outputs_revalidate(block, &limits, wire_bytes)", "true"),
    ("kuraAppendRevalidate", "block.validate_execution_result_structure().is_ok()", "true"),
    ("kuraAppendExtent", "metadata.len() == end", "metadata.len() >= end"),
    ("kuraProposalNew", "verified: Cell::new(false)", "verified: Cell::new(true)"),
    ("kuraProposalChecked", "!reusable || !self.verified.get()", "!self.verified.get()"),
    ("kuraProposalChecked", "TransactionEntrypoint::External(_)", "_"),
    ("kuraProposalInstall", "self.checked()", "Ok(&self.block)"),
    ("kuraProposalCommitRows", "self.validate_output_rows(&outputs, &fastpq_transcripts)", "Ok(())"),
    ("kuraInstallSourceOutputs", "Arc::ptr_eq(&seal.inventory, inventory)", "true"),
    ("kuraWitnessFrames", "self.chain == chain_discriminant()", "true"),
    ("kuraWitnessFrames", "entries.next().is_none()", "true"),
    ("kuraWitnessSequence", "writer, self.count", "writer, 0"),
    ("kuraWitnessPayload", "writer, self.frames", "writer, &wire.fastpq_transcripts"),
    ("kuraRecorderMutation", "self.invalidate();", ""),
    ("kuraDrainedWitness", "std::ptr::eq(self.inventory?, inventory)", "true"),
    ("kuraRetainQuantityWitness", "write.key.first() == KEY.first()", "false"),
    ("kuraRetainQuantityWitness", "reservation.remaining_bytes() != 0", "false"),
    ("kuraQuantitySourceCut", "source.verify_current(block)?;", ""),
    ("kuraQuantitySourceCut", "census.retained_archive_for_work(block)", "Ok(census.retained_archive())"),
    ("kuraHashQuantityWitness", "frames.try_hash(wire.get())", "None"),
    ("kuraHashQuantityWitness", "(Some(frames), Some(pool)) if frames.ready(wire.get())", "(Some(frames), Some(pool))"),
    ("kuraHashQuantityWitness", "Ok((CapturedExecWitness::retain(wire, hash, rows)?, output))", "Ok((CapturedExecWitness { wire, hash, rows, native: None }, output))"),
    ("kuraJoinQuantityHash", ".verify_source_binding()", ".skip_source_binding()"),
    ("kuraInputsComputed", "HashOf<super::BlockExecutionContextBundle>", "Hash"),
    ("kuraInputsBound", "owner.inputs()", "(owner.inputs().0, other.inputs().1)"),
    ("kuraProposalForValidation", "input.lane_merge().is_none()", "true"),
    ("kuraProposalForValidation", "matches!(e, TransactionEntrypoint::External(_))", "true"),
    ("kuraProposalCommitments", "ProposalCommitments::bound(self)", "self.block.into()"),
    ("kuraProposalInputs", "self.computed.as_ref()", "None"),
    ("kuraInstallStaged", "self.checked()", "Ok(&self.block)"),
    ("kuraInstallStaged", "validated != Some(true)", "false"),
    ("kuraInstallStaged", "length > limit", "false"),
    ("kuraHashCheckedResult", "result: Some(OutputFieldRef(result))", "result: None"),
    ("kuraHashBlockProjection", "&[Self::WIRE_VERSION]", "&[]"),
    ("kuraTypedOutputLeaf", "Hash::new(&bytes[..len])", "Hash::new(&bytes)"),
    ("kuraStagedResultWriter", "[..self.used]", "[..]"),
    ("kuraOutputTree", "outputs.iter().map(payload::output_leaf_hash)", "outputs.iter().rev().map(payload::output_leaf_hash)"),
    ("kuraScheduledOutputTree", "&outputs[index]", "&outputs[0]"),
    ("kuraOutputRows", "self.outputs.get(index)?", "self.outputs.get(0)?"),
    ("kuraOutputRows", "slots.as_slice().get(index)?", "slots.as_slice().get(0)?"),
    ("kuraOutputRows", "!std::ptr::eq(fastpq_transcripts, self.transcripts)", "false"),
    ("kuraIndexedTree", "let start = index * 128;", "let start = index * 64;"),
    ("kuraMintSeal", "None => MeasuredOutputAttachment::measure(block)?,", "None => { let attachment = MeasuredOutputAttachment::measure(&*block)?; block.retain_unchecked(); attachment }"),
    ("kuraMerkleView", "return Err(MerkleError::InconsistentCachedNodes);", "continue;"),
    ("route", "for action in actions {", "for action in actions.into_iter().rev() {"),
    ("effect", "self.exec.halted()", "None"),
    ("send", "if !to.is_empty()", "if to.is_empty()"),
    ("complete", "match result {", "match Ok(()) {"),
    ("poll", "self.persist.next(now)", "self.persist.next(0)"),
    ("dispatch", ".send((seq, write))", ".send((0, write))"),
    ("runLoop", "kernel.complete(clock.now(), completion)", "drop(completion)"),
    ("spawnWorkers", "Completion::Persisted { seq, result }", "Completion::Persisted { seq, result: Ok(()) }"),
    ("workerAdmission", "let (sender, rx) = mpsc::channel();", "let (sender, _) = mpsc::channel(); let (_, rx) = mpsc::channel();"),
    ("enqueueInput", "self.sender.send(input)?;", "drop(input);"),
    ("perform", "Err(write)", "Ok(())"),
    ("writeRecord", "self.durable_dir(&dir)?;", "let _ = self.durable_dir(&dir);"),
    ("contradictionPath", 'with_extension("contradicted")', 'with_extension("tmp")'),
    ("markContradiction", "fs::create_dir(&path)", "Ok(())"),
    ("markContradiction", "sync_dir(&*self.faults, &self.records_dir)", "Ok(())"),
    ("checkSigningKey", "fs::symlink_metadata", "fs::metadata"),
    ("checkSigningKey", "error.kind() == io::ErrorKind::NotFound", "true"),
    ("syncFile", "file.sync_all()", "Ok(())"),
    ("appleSync", "barrier_or_flush(file)", "Ok(())"),
    ("appleBarrierOrFlush", "match barrier(file)", "match Ok(())"),
    ("appleBarrierOrFlush", "file.sync_all()", "Ok(())"),
    ("appleBarrierOrFlush", "result => result,", "result => Ok(()),"),
    ("appleBarrier", "!= -1", "== -1"),
    ("createDir", "parent.map_or(Ok(()), |parent| sync_dir(faults, parent))", "Ok(())"),
    ("syncDir", "File::open(dir)?.sync_all()", "Ok(())"),
    ("syncDir", "iroha_fs::OwnerDirectory::open(dir)?.sync()", "Ok(())"),
    ("atomicWrite", "AtomicWriteStep::Publish => FsStep::Rename", "AtomicWriteStep::Publish => FsStep::SyncDir"),
    ("windowsSync", "sync_retained_directory_link(self.current())?;", ""),
    ("windowsOpen", "FILE_FLAG_WRITE_THROUGH", "0"),
    ("windowsPath", "checked.push(checked_name(name)?);", "checked.push(name);"),
])
def test_changed_enclosing_method_invalidates_its_anchor(gate, live, key, original, changed):
    path, owner, declaration = gate._WIRING[key]
    text = (ROOT / path).read_text()
    _, before = gate._item(text, gate._source_code(text), key, path, owner, declaration)
    mutated = replace_one(text, before, replace_one(before, original, changed))
    _, after = gate._item(mutated, gate._source_code(mutated), key, path, owner, declaration)
    anchor = f"{path}::{declaration}"
    with pytest.raises(ValueError, match="Review changes"):
        gate.check_wiring({anchor: hashlib.sha256(after.encode()).hexdigest()}, {anchor: live[1][anchor]})


@pytest.mark.parametrize(("key", "old", "new"), [
    ("kuraValidSign", "pub(crate) mod valid {", "#[cfg(test)] pub(crate) mod valid {"),
    ("qcDigestEntry", "impl Qc {", "#[cfg(test)] impl Qc {"),
    ("wireLimits", "impl WireMessage {", "#[cfg(test)] impl WireMessage {"),
    ("lanePop", "impl Lane {", "#[cfg(any())] impl Lane {"),
    ("route", "impl Kernel {", "#[cfg(test)] impl Kernel {"),
    ("runLoop", "fn run_loop(", "mod alternate { fn run_loop("),
    ("spawnWorkers", "impl<N, R, B, K, C, E> WorkerStart", "impl<N, R, B, K, C, E> ShadowWorkers"),
    ("startNode", "impl Prepared {", "#[cfg(test)] impl Prepared {"),
    ("commitContradiction", "impl NodeGate {", "#[cfg(test)] impl NodeGate {"),
    ("checkSigningKey", "impl FileRecordStore {", "#[cfg(test)] impl FileRecordStore {"),
    ("writeRecord", "impl RecordStore for FileRecordStore", "impl RecordStore for ShadowRecordStore"),
    ("perform", "pub fn perform<R, B>(", "#[cfg(any())] pub fn perform<R, B>("),
    ("release", "pub fn release(", "#[cfg(test)] pub fn release("),
    ("restartBlank", "fn blank(", "#[cfg(test)] fn blank("),
    ("queueDone", "pub fn done(&mut self, seq:", "#[cfg(test)] pub fn done(&mut self, seq:"),
    ("defaultPrepare", "pub trait Signer: Send + Sync {", "pub trait AlternativeSigner: Send + Sync {"),
])
def test_conditional_and_shadow_owners_rejected(gate, key, old, new):
    path, owner, declaration = (gate._RULES | gate._WIRING)[key]
    text = replace_one((ROOT / path).read_text(), old, new)
    with pytest.raises(ValueError):
        gate._item(text, gate._source_code(text), key, path, owner, declaration)


def test_valid_block_signer_ignores_builder_and_comment_braces(gate):
    path, owner, declaration = gate._WIRING["kuraValidSign"]
    source = (ROOT / path).read_text()
    text = replace_one(source, "pub(crate) mod valid {", "pub(crate) mod valid /* { */ {")
    item, _ = gate._item(text, gate._source_code(text), "kuraValidSign", path, owner, declaration)
    assert "self.block_mut()" in item


def test_conditional_module_edges_rejected(gate):
    for path, declarations in gate._BINDINGS.items():
        text = (ROOT / path).read_text()
        for edge in declarations:
            # Keep the expected inner lint attribute, and insert an outer cfg right on the module.
            old = edge.rsplit("]", 1)[-1].strip()
            code = replace_one(text, old, "#[cfg(test)] " + old)
            with pytest.raises(ValueError):
                gate._declaration(gate._source_code(code), edge, None, path)


@pytest.mark.parametrize(("path", "before", "after"), [
    ("crates/iroha_core/src/kura.rs", 'include!("kura/canonical_wire_identity.rs");',
     '#[cfg(test)] include!("kura/canonical_wire_identity.rs");'),
    ("crates/iroha_core/src/lib.rs", "pub mod runtime;", '#[path = "other.rs"] pub mod runtime;'),
    ("crates/iroha_core/src/runtime.rs", "pub(crate) mod lifecycle_support;",
     '#[path = "other.rs"] pub(crate) mod lifecycle_support;'),
    ("crates/iroha_core/src/lib.rs", "pub mod state;", '#[path = "other.rs"] pub mod state;'),
    ("crates/iroha_core/src/state.rs", "mod output_capacity;", '#[path = "other.rs"] mod output_capacity;'),
    ("crates/iroha_core/src/state.rs", "mod carrier_source_admission;", '#[cfg(test)] mod carrier_source_admission;'),
    ("crates/iroha_core/src/state/output_capacity.rs", '#[path = "output_producer.rs"]', '#[path = "alternative.rs"]'),
    ("crates/iroha_core/src/state/output_producer.rs", '#[path = "output_seal.rs"]', '#[path = "alternative.rs"]'),
    ("crates/iroha_core/src/state/output_producer.rs", '#[path = "output_network.rs"]', '#[path = "alternative.rs"]'),
    ("crates/iroha_data_model/src/block/mod.rs", "pub const WIRE_VERSION: u8 = 1;", "pub const WIRE_VERSION: u8 = 2;"),
    ("crates/iroha_sumeragi/src/message.rs", "availability_frames_mut, iter_mut, [mut];",
     "availability_frames_mut, iter_mut, [];"),
    ("crates/iroha_fs/src/unix.rs", '#[path = "apple_sync.rs"]', '#[path = "alternative.rs"]'),
    ("crates/iroha_sumeragi/src/preimage.rs", 'pub const TAG_QC: &[u8] = b"sumeragi/qc";',
     'pub const TAG_QC: &[u8] = b"sumeragi/tc";'),
    ("crates/iroha_fs/src/lib.rs", '#[path = "unix.rs"]', '#[path = "alternative.rs"]'),
    ("crates/iroha_fs/src/apple_sync.rs", "const F_BARRIERFSYNC: i32 = 85;", "const F_BARRIERFSYNC: i32 = 1;"),
    ("crates/iroha_core/src/sumeragi/records.rs", 'const TEMP_SUFFIX: &str = "tmp";', 'const TEMP_SUFFIX: &str = "record";'),
    ("crates/iroha_core/src/sumeragi/driver/startup.rs", "WorkerAdmission::new(&driver, &config, &start)?", "admit_another_worker(&driver, &config, &start)?"),
])
def test_changed_platform_and_worker_links_rejected(gate, path, before, after):
    paths = set(gate._BINDINGS) | {link[0] for link in gate._BINDING_TOKENS.values()} | {gate.STARTUP, gate.kura_append.BLOCK, path}
    texts = {p: (ROOT / p).read_text() for p in paths}
    texts[path] = replace_one(texts[path], before, after)
    with pytest.raises(ValueError):
        gate._check_links(texts, {p: gate._source_code(text) for p, text in texts.items()})


def test_joined_replay_observers_use_native_wire_and_independent_disk(gate):
    fixture = ROOT / "crates/iroha_core/tests/sumeragi_driver_replay"
    joined = (fixture / "joined.rs").read_text()
    store = (fixture / "publication.rs").read_text()
    form = gate.read_body(joined, gate._source_code(joined), "pub(super) fn form(", None, "joined.rs")
    observation = gate.read_body(store, gate._source_code(store), "pub(super) fn observation(", None, "publication.rs")
    rules = {
        "voteFrame": gate._statements(form, "let frame = serve::frame(", 4),
        "formedFrame": gate._statements(form, "let qc = formed.expect(", 6),
        "journalRead": gate._arm(observation, "if disk >= height {"),
        "frameIdentity": gate.read_body(store, gate._source_code(store), "pub(super) fn frame_identity(", None, "publication.rs"),
    }
    # These test-only observations must still cross the live wire encoder and the
    # reopened journal. A copied expected digest can otherwise make both sides agree.
    expected = {
        "voteFrame": """
            let frame = serve::frame(&WireMessage::Vote(vote)).unwrap();
            trace.push(format!("vote {idx} {}", hex::encode(&frame.bytes[..])));
            let msg = WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap();
            kernel.receive(peer.clone(), msg.clone(), frame.class);""",
        "formedFrame": """
            let qc = formed.expect("locally formed certificate");
            assert_eq!(kernel.core().committed_qc(), Some(&qc));
            assert_eq!(kernel.core().status().applied_height, parent);
            assert_eq!(kernel.core().status().footprint.pending_apply, 1);
            trace.push(format!("qc {}", hex::encode(&serve::frame(&WireMessage::Qc(qc.clone())).unwrap().bytes[..])));
            trace.push(format!("body {}", hex::encode(iroha_sumeragi::preimage::block_hash_preimage(h))));""",
        "journalRead": """
            if disk >= height {
                let block = block.expect("original committed carrier");
                let path = Kura::canonical_storage_path(&kura.store_root());
                let mut reader = BlockStore::open_read_only(path).unwrap();
                let mut index = [BlockIndex::default()];
                reader.read_block_indices(u64::try_from(height - 1).unwrap(), &mut index).unwrap();
                let wire = reader.block_bytes(index[0].start, index[0].length).unwrap();
                assert_eq!(Some(wire), prepared_wire, "journal retains the original prepared bytes");
                assert_eq!(wire, block.encode_wire().unwrap());
                frame_identity(&block, wire)
            }""",
        "frameIdentity": """
            pub(super) fn frame_identity(block: &SignedBlock, wire: &[u8]) -> String {
                let certificate = block.commit_certificate().expect("original certificate");
                let qc: Qc = norito::decode_canonical(certificate.commit_qc()).unwrap();
                format!("{} {} {} {}", hex::encode(qc.block_hash.0), hex::encode(qc.result.0),
                        hex::encode(qc.digest(&BlsCrypto::new()).0), hex::encode(Hash::new(wire).as_ref()))
            }""",
    }
    gate.match_rust_tokens(rules, expected, ROOT)
