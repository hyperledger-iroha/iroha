// SccpTairaXorMinter: TEP-74 Jetton master of a Taira asset on TON (XOR, or
// KUSD on the KUSD route) with the SCCP v1 bridge built in (specs/sccp.md
// §5.1, §5.3).
//
// There is no owner, admin, upgrade path or setter. The minter trusts one
// thing: a Sumeragi `CommitQC` of Taira's current committee generation over a
// finality header `X`, which is one BLS12-381 aggregate of exactly `q = n − f`
// signers whose keys the minter stores (§5.1.3). Certificates drive the
// committee state machine of §5.1.2 (checkpoints, `high`, rotations and the
// latch) and prove messages and control leaves. The minting pause changes
// only through `sccp_apply_control` / `sccp_apply_control_checkpoint` with a
// Taira control leaf (§5.1.6). The committee state is the current generation
// and three checkpoint slots: it does not grow with rotations.
// Replay flags live in `SccpConsumedBucket` children (512 nonces each), which
// the minter activates once per index (§5.3.4 step 2).
//
// One code serves every TON route. A deployment binds its profile tag in
// `MinterConfig.profileTag`; every entry point requires the chain to report
// that profile's `GLOBALID` (`WrongChain`), and the lane, payload domain,
// asset id, route id and token metadata are those of the bound profile
// (`sccp-profile.tolk`).
//
// Every asynchronous step reserves bounded prepaid custody before dispatch.
// Authenticated receipt deletion completes it; permissionless `sccp_retry`
// recovers lost responses or known failed deliveries. Events use bounce on action
// failure, so a failed event aborts and bounces the whole step.

import "@stdlib/gas-payments"
import "@stdlib/strings"
import "sccp-addresses"
import "sccp-cells"
import "sccp-constants"
import "sccp-crypto"
import "sccp-errors"
import "sccp-fees"
import "sccp-finality"
import "sccp-messages"
import "sccp-profile"
import "sccp-recovery"
import "sccp-refusal"
import "sccp-storage"
import "sccp-verify"

contract SccpTairaXorMinter {
    author: "Hyperledger Iroha"
    version: "1.0.0"
    description: "SCCP v1 Taira XOR or KUSD Jetton master with the bridge built in (TEP-74, TEP-89)"
    storage: MinterStorage
    incomingMessages: MinterMessage
}

type MinterMessage =
    | SccpInit
    | SccpCheckpoint
    | SccpFinalize
    | SccpFinalizeCheckpoint
    | SccpVoidExpired
    | SccpVoidExpiredCheckpoint
    | SccpVoidFrozen
    | SccpApplyControl
    | SccpApplyControlCheckpoint
    | SccpDeployBuckets
    | SccpRetry
    | SccpRecoveryAck
    | BurnNotificationForMinter
    | TopUpTons
    | RequestWalletAddress

/// The certified header a finalize, void or control acts on (§5.1.3), with
/// what obtaining it changed. A stored checkpoint changes nothing.
struct ObtainedX {
    x: XHeader
    /// The signature was verified in this call, so `sccp_certificate` is due
    /// (§5.1.3 step 12). False on the cheap path and for a stored checkpoint.
    fullPath: bool
    /// `^Checkpoints` with the checkpoint of `x` recorded, so
    /// `sccp_checkpointed` is due; null when nothing was recorded.
    checkpoints: cell?
    /// The committee state with `high` raised to `x.height`; null when `high`
    /// did not rise.
    committee: Cell<CommitteeState>?
}

// ---------------------------------------------------------------------------
// Shared checks.

/// Obtains the certified header of a finalize, void or control (§5.1.2
/// "Which entry points may do what"). `source` is the `^TairaCert` of an
/// inline entry point or the `^CheckpointRef` of a `*_checkpoint` one.
///
/// Inline, in this order: `VerifyCertificate` as CUR with the keys from
/// storage (§5.1.3 steps 1–11); V1–V3, where a violation throws
/// `LatchRequired`, because only `sccp_checkpoint` latches; `Live`
/// (`Equivocated` when latched, `CommitteeNotAccepted` when expired). The
/// checkpoint is then recorded and `high` rises. A rotation installs no
/// successor here.
///
/// Checkpoint: the use check of §5.1.3 (`sccpUseCheckpoint`), which includes
/// `Live` and changes nothing.
@inline_ref
fun obtainX(
    source: cell,
    isInline: bool,
    tairaNetworkId: int,
    instance: int,
    equivocated: bool,
    committee: CommitteeState,
    cps: Checkpoints,
    nowMs: int,
): ObtainedX {
    if (!isInline) {
        return {
            x: sccpUseCheckpoint(source, equivocated, committee, cps, nowMs),
            fullPath: false,
            checkpoints: null,
            committee: null,
        };
    }
    val verified = sccpVerifyCertificate(source, tairaNetworkId, instance, committee, cps);
    val x = verified.x;
    val (reason, _, _) = sccpViolation(x, committee, cps);
    assert (reason == 0) throw SccpErrors.LatchRequired;
    sccpRequireLive(equivocated, committee.untilMs, nowMs);
    var obtained: ObtainedX = {
        x,
        fullPath: verified.fullPath,
        checkpoints: null,
        committee: null,
    };
    var slots = cps;
    if (slots.insert(x.height, x.id)) {
        obtained.checkpoints = slots.toCell();
    }
    if (x.height > committee.high) {
        var raised = committee;
        raised.high = x.height;
        obtained.committee = raised.toCell();
    }
    return obtained;
}

/// Buckets a consume on bucket `idx` deploys: 0 when it exists, else
/// `idx − deployed + 1` up to `SCCP_MAX_DEPLOY_AHEAD` (§5.3.4 step 2).
@inline
fun bucketDeployCount(idx: int, deployed: int): int {
    if (idx < deployed) {
        return 0;
    }
    assert (idx < deployed + SCCP_MAX_DEPLOY_AHEAD) throw SccpErrors.BucketNotDeployed;
    return idx - deployed + 1;
}

/// Emits an external-out event (§5.3.3). A failed event fails the action
/// phase and bounces the inbound message, so no step completes without it.
fun emitEvent<TBody>(body: TBody) {
    val event = createExternalLogMessage({ dest: createAddressNone(), body });
    event.send(SEND_MODE_REGULAR | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
}

/// Publishes a certificate that passed the full verification path (§5.1.3
/// step 12), whatever follows it: a checkpoint, a rotation, a latch or a use.
/// `cert` is the `^TairaCert` as it arrived. A step that later aborts drops
/// the event with its other effects.
@inline_ref
fun emitCertificate(height: int, generation: int, cert: cell) {
    emitEvent(SccpCertificateEvent {
        height,
        generation,
        cert: cert as Cell<TairaCert>,
    });
}

/// Sends the events an obtained header owes, in the order of §5.1.3:
/// `sccp_certificate` after a full-path verification, then
/// `sccp_checkpointed` for a recorded checkpoint. `source` is the certificate
/// of the inline form; a stored checkpoint owes no event.
fun emitObtained(obtained: ObtainedX, source: cell) {
    val x = obtained.x;
    if (obtained.fullPath) {
        emitCertificate(x.height, x.generation, source);
    }
    if (obtained.checkpoints != null) {
        emitEvent(SccpCheckpointedEvent {
            height: x.height,
            id: x.id,
        });
    }
}

/// Returns everything above the reserved floor to `response` (TEP-74 excesses).
@inline_ref
fun returnExcess(response: address, queryId: int) {
    val excess = createMessage({
        bounce: BounceMode.NoBounce,
        dest: response,
        value: 0,
        body: ReturnExcessesBack { queryId },
    });
    // SAFETY: every caller reserves the minter's floor or its prior balance
    // first (`sccpReserveMinterFloor`, `sccpReservePriorBalance`,
    // `sccpReserveBouncePriorBalance`), so the balance carried here is only the
    // unspent part of the incoming value.
    excess.send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_IGNORE_ERRORS);
}

/// The only destination allowed to acknowledge this exact stage.
fun recoveryDestination(operation: RecoveryOperation, config: MinterConfig): address {
    if (operation.stage == SCCP_RECOVERY_MINT) {
        return sccpWalletAddress(
            operation.tail.load().recipient!,
            contract.getAddress(),
            config.walletCode,
        );
    }
    val index = operation.stage == SCCP_RECOVERY_ACTIVATE
        ? operation.nonce as int
        : operation.nonce >> SCCP_BUCKET_SHIFT;
    return sccpBucketAddress(contract.getAddress(), index, config.bucketCode);
}

/// Dispatches an already reserved row. All sends are ordered regular TON
/// messages; no original is resent while its outcome is unknown.
fun dispatchRecovery(
    operationId: int,
    operation: RecoveryOperation,
    config: MinterConfig,
    queryId: int,
    response: address,
) {
    val body = SccpRecoveryDispatch {
        operationId,
        stage: operation.stage as uint8,
        attempt: operation.attempt,
        nonce: operation.nonce,
        count: operation.count as uint16,
        amount: operation.amount,
        queryId,
        response,
    };
    if (operation.stage == SCCP_RECOVERY_ACTIVATE) {
        createMessage({
            bounce: BounceMode.Only256BitsOfBody,
            value: 0,
            dest: sccpBucketDeployment(contract.getAddress(), operation.nonce, config.bucketCode),
            body,
        }).send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
    } else if (operation.stage == SCCP_RECOVERY_MINT) {
        createMessage({
            bounce: BounceMode.Only256BitsOfBody,
            value: 0,
            dest: sccpWalletDeployment(
                operation.tail.load().recipient!,
                contract.getAddress(),
                config.walletCode,
            ),
            body,
        }).send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
    } else {
        createMessage({
            bounce: BounceMode.Only256BitsOfBody,
            value: 0,
            dest: recoveryDestination(operation, config),
            body,
        }).send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
    }
}

fun dropRecoveryReceipt(
    operationId: int,
    operation: RecoveryOperation,
    config: MinterConfig,
    queryId: int,
    response: address,
) {
    createMessage({
        bounce: BounceMode.Only256BitsOfBody,
        value: 0,
        dest: recoveryDestination(operation, config),
        body: SccpRecoveryDrop {
            operationId,
            stage: operation.stage as uint8,
            attempt: operation.attempt,
            queryId,
            response,
        },
    }).send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
}

/// Allocate the whole chain before any dispatch. Only one activation chain
/// may extend the contiguous prefix at a time; existing active buckets remain
/// usable while it completes. `finalId` is zero for explicit deployment.
fun RecoveryBook.admitActivations(
    mutate self,
    first: int,
    end: int,
    finalId: int,
    queryId: int,
    tail: Cell<ConsumeTail>,
): int {
    var nextId = finalId;
    var index = end;
    while (index > first) {
        index -= 1;
        nextId = self.admit({
            stage: SCCP_RECOVERY_ACTIVATE,
            phase: SCCP_RECOVERY_QUEUED,
            attempt: 1,
            nonce: index,
            amount: 0,
            count: 0,
            nextId,
            queryId,
            result: 0,
            tail,
        });
    }
    var firstOperation = self.operations.mustGet(nextId).load();
    firstOperation.phase = SCCP_RECOVERY_WAIT;
    self.operations.set(nextId, firstOperation.toCell());
    return nextId;
}

fun requireActiveOrNewBucket(book: RecoveryBook, index: int, deployed: int) {
    if (index >= book.activatedBuckets) {
        assert (book.activatedBuckets == deployed) throw SccpErrors.BucketNotActive;
    }
}

/// Prepared ACKs retain the row while deleting the destination receipt.
/// Dropped ACKs alone advance successful effects or free their reservation.
/// An ACK that advances nothing (its row completed or moved on, as after a
/// racing `sccp_retry`) returns its value to its own `response`.
fun handleRecoveryAck(sender: address, incoming: coins, msg: SccpRecoveryAck) {
    var st = MinterStorage.load();
    var book = st.recovery.load();
    // An ACK never pays toward the floor: its value funds only its own step.
    sccpReservePriorBalance(incoming);
    val found = book.operations.get(msg.operationId);
    if (!found.isFound) {
        returnExcess(msg.response, msg.queryId);
        return;
    }
    var operation = found.loadValue().load();
    if (!operation.matches(msg.stage, msg.attempt)) {
        returnExcess(msg.response, msg.queryId);
        return;
    }
    val config = st.config.load();
    assert (sender == recoveryDestination(operation, config)) throw SccpErrors.BadRecovery;
    if (msg.result == SCCP_RECEIPT_MISSING) {
        // Absence is not proof of failure after possible rent deletion. Never
        // remint, clear a replay bit or release a slot from an absent receipt.
        returnExcess(msg.response, msg.queryId);
        return;
    }
    if (operation.phase == SCCP_RECOVERY_WAIT) {
        assert (
            (msg.result == SCCP_RECEIPT_APPLIED) | (msg.result == SCCP_RECEIPT_REJECTED)
        ) throw SccpErrors.BadRecovery;
        assert (
            (msg.result != SCCP_RECEIPT_REJECTED) | (operation.stage == SCCP_RECOVERY_CONSUME) |
            (operation.stage == SCCP_RECOVERY_RANGE)
        ) throw SccpErrors.BadRecovery;
        operation.result = msg.result as uint2;
        operation.phase = SCCP_RECOVERY_DROP;
        book.operations.set(msg.operationId, operation.toCell());
        st.recovery = book.toCell();
        st.save();
        dropRecoveryReceipt(msg.operationId, operation, config, msg.queryId, msg.response);
        return;
    }
    if (operation.phase != SCCP_RECOVERY_DROP) {
        returnExcess(msg.response, msg.queryId);
        return;
    }
    if (msg.result != SCCP_RECEIPT_DROPPED) {
        // A duplicate Prepared ACK cannot run its effect twice.
        dropRecoveryReceipt(msg.operationId, operation, config, msg.queryId, msg.response);
        return;
    }
    val tail = operation.tail.load();
    var nextId = operation.nextId;
    var continueCurrent = false;
    if (operation.stage == SCCP_RECOVERY_ACTIVATE) {
        assert (operation.nonce == book.activatedBuckets) throw SccpErrors.BadRecovery;
        book.activatedBuckets += 1;
    } else if (operation.stage == SCCP_RECOVERY_CONSUME) {
        if (tail.kind == SCCP_CONSUME_KIND_MINT) {
            st.pendingSupply -= operation.amount;
            if (operation.result == SCCP_RECEIPT_APPLIED) {
                // §5.1.4: the cap binds here, the only place the supply
                // grows, once the bucket gave this row the nonce. A rejected
                // duplicate never gets here, so it never holds headroom; a
                // mint the cap cannot take clears its flag again, as after a
                // latch.
                if (st.equivocated | (st.totalSupply + operation.amount > config.maxSupply)) {
                    operation.stage = SCCP_RECOVERY_UNCONSUME;
                } else {
                    st.totalSupply += operation.amount;
                    operation.stage = SCCP_RECOVERY_MINT;
                }
                continueCurrent = true;
            }
        } else if (operation.result == SCCP_RECEIPT_APPLIED) {
            st.opCount = sccpBumpedOpCount(st.opCount);
            emitEvent(SccpVoidedEvent {
                messageId: tail.messageId,
                firstNonce: operation.nonce,
                count: 1,
            });
        }
    } else if (operation.stage == SCCP_RECOVERY_MINT) {
        // A Finalized proof must attest an actual wallet credit, never a
        // tentative dispatch that can still bounce and roll back supply.
        st.opCount = sccpBumpedOpCount(st.opCount);
        emitEvent(SccpFinalizedEvent {
            messageId: tail.messageId,
            nonce: operation.nonce,
        });
    } else if (
        (operation.stage == SCCP_RECOVERY_RANGE) & (operation.result == SCCP_RECEIPT_APPLIED)
    ) {
        st.opCount = sccpBumpedOpCount(st.opCount);
        emitEvent(SccpVoidedEvent {
            messageId: 0,
            firstNonce: operation.nonce,
            count: operation.count as uint16,
        });
    }
    if (continueCurrent) {
        operation.phase = SCCP_RECOVERY_WAIT;
        operation.attempt = 1;
        operation.result = 0;
        book.operations.set(msg.operationId, operation.toCell());
        nextId = msg.operationId;
    } else {
        book.complete(msg.operationId);
        if (nextId != 0) {
            var next = book.operations.mustGet(nextId).load();
            assert (next.phase == SCCP_RECOVERY_QUEUED) throw SccpErrors.BadRecovery;
            next.phase = SCCP_RECOVERY_WAIT;
            book.operations.set(nextId, next.toCell());
        }
    }
    st.recovery = book.toCell();
    st.save();
    if (nextId != 0) {
        dispatchRecovery(
            nextId,
            book.operations.mustGet(nextId).load(),
            config,
            msg.queryId,
            msg.response,
        );
    } else {
        returnExcess(msg.response, msg.queryId);
    }
}

// ---------------------------------------------------------------------------
// Finalize and void (§5.1.5, §5.1.8, §5.3.4 steps 1–2).

/// The minter step of `sccp_finalize*` (kind mint) and `sccp_void_expired*`
/// (kind void). `source` is the `^TairaCert` of the inline form or the
/// `^CheckpointRef` of the checkpoint form, and `message` the `^MessageProof`.
///
/// Checks, in this order (§5.1.2 "Check order and errors", §5.3.4 finalize
/// step 1); the first failure is the exit code:
///
/// 1. `initialized` (`NotInitialized`) and `GLOBALID` equal to the bound
///    profile (`WrongChain`);
/// 2. the proof cell and the payload with its recipient (`BadSnake`,
///    `BadPayload`, `BadRecipient`), before `X`, because the required value
///    depends on the payload nonce;
/// 3. the bucket of the nonce is at most four past the deployed ones
///    (`BucketNotDeployed`);
/// 4. the entry value (`NotEnoughValue`), before any signature work;
/// 5. `X` and `Live` (`obtainX`);
/// 6. mint only: no effective pause (`MintingIsPaused`);
/// 7. the block reference (`BadSnake`, `BadProof`);
/// 8. the deadline (`DeadlinePassed` for a mint, `DeadlineNotReached` for a
///    void);
/// 9. the leaf path (`BadSnake`, `BadProof`);
/// 10. void only: `nonceArgument` is the payload nonce (`BadNonce`);
/// 11. mint only: the supply cap against the completed supply alone
///     (`SupplyCapExceeded`), an early refusal; the cap binds when the
///     consume is applied.
///
/// The step then adds a mint to the pending supply, stores what an inline
/// certificate changed, activates the missing buckets and sends
/// `sccp_consume` to the bucket of the nonce. The bucket's reply completes or
/// reports its retained applied or rejected result.
@inline_ref
fun handleConsumeRequest(
    valueCoins: coins,
    kind: int,
    queryId: int,
    response: address,
    nonceArgument: int,
    source: cell,
    isInline: bool,
    message: cell,
) {
    var st = lazy MinterStorage.load();
    assert (st.initialized) throw SccpErrors.NotInitialized;
    val config = st.config.load();
    val profile = sccpRequireBoundChain(config.profileTag);
    val isMint = kind == SCCP_CONSUME_KIND_MINT;
    val proof = sccpOpenMessageProof(message);
    val minter = contract.getAddress();
    val minterHash = minter.accountId();
    val payload = sccpParseInboundPayload(
        profile,
        proof.payload,
        config.routeRevision,
        minterHash,
    );
    val idx = payload.nonce >> SCCP_BUCKET_SHIFT;
    val deployed = st.deployedBuckets;
    val deployCount = bucketDeployCount(idx, deployed);
    var recovery = st.recovery.load();
    requireActiveOrNewBucket(recovery, idx, deployed);
    recovery.requireRoom(deployCount + 1);
    val required = isMint
        ? sccpFinalizeRequiredValue(deployCount)
        : sccpVoidRequiredValue(deployCount);
    // §5.3.5: the value is checked before any signature is verified.
    sccpCheckEntryValue(valueCoins, required);

    val nowMs = sccpNowMs();
    val obtained = obtainX(
        source,
        isInline,
        config.tairaNetworkId,
        config.consensusInstance,
        st.equivocated,
        st.committee.load(),
        Checkpoints.load(st.checkpoints),
        nowMs,
    );
    if (isMint) {
        assert (
            !sccpEffectivePause(st.parliamentPaused, st.fastPauseUntilMs, nowMs)
        ) throw SccpErrors.MintingIsPaused;
    }
    val (sccpRoot, messageCount) = sccpCheckBlockRef(proof.block, obtained.x);
    if (isMint) {
        assert (nowMs <= payload.deadlineMs) throw SccpErrors.DeadlinePassed;
    } else {
        assert (nowMs > payload.deadlineMs) throw SccpErrors.DeadlineNotReached;
    }
    val messageId = sccpInboundMessageId(profile, config.tairaNetworkId, payload.payloadHash);
    sccpVerifyLeaf(
        sccpTransferLeaf(messageId, minterHash),
        proof.leafIndex,
        proof.pathLen,
        proof.path,
        sccpRoot,
        messageCount,
    );
    if (!isMint) {
        // §5.1.8: after the leaf path and before the consumed set
        assert (nonceArgument == payload.nonce) throw SccpErrors.BadNonce;
    }

    var amount = 0;
    var recipient: address? = null;
    if (isMint) {
        amount = payload.amount;
        // Early refusal against completed supply only: the binding check is
        // at the applied consume (`handleRecoveryAck`). `pending_supply` is
        // not counted, so in-flight duplicates cannot hold headroom.
        assert (st.totalSupply + amount <= config.maxSupply) throw SccpErrors.SupplyCapExceeded;
        st.pendingSupply += amount;
        recipient = address.fromWorkchainAndHash(SCCP_WORKCHAIN, payload.recipientHash);
    }
    if (deployCount > 0) {
        st.deployedBuckets = idx + 1;
    }
    // the checkpoint and the raised `high` of an inline certificate
    if (obtained.checkpoints != null) {
        st.checkpoints = obtained.checkpoints;
    }
    if (obtained.committee != null) {
        st.committee = obtained.committee;
    }
    val tail: ConsumeTail = {
        kind,
        recipient,
        response,
        messageId,
    };
    val operationId = recovery.admit({
        stage: SCCP_RECOVERY_CONSUME,
        phase: deployCount > 0 ? SCCP_RECOVERY_QUEUED : SCCP_RECOVERY_WAIT,
        attempt: 1,
        nonce: payload.nonce,
        amount,
        count: 1,
        nextId: 0,
        queryId,
        result: 0,
        tail: tail.toCell(),
    });
    val firstId = deployCount > 0
        ? recovery.admitActivations(deployed, idx + 1, operationId, queryId, tail.toCell())
        : operationId;
    st.recovery = recovery.toCell();
    st.save();
    sccpReserveMinterFloor(valueCoins, required);
    emitObtained(obtained, source);
    dispatchRecovery(
        firstId,
        recovery.operations.mustGet(firstId).load(),
        config,
        queryId,
        response,
    );
}

// ---------------------------------------------------------------------------
// Parliament and fast-pause controls (§5.1.6).

/// The minter step of `sccp_apply_control*`. `source` is the `^TairaCert` of
/// the inline form or the `^CheckpointRef` of the checkpoint form, and
/// `control` the `^ControlProof`. The step is permissionless and is not
/// blocked by the pause.
///
/// Checks, in this order; the first failure is the exit code:
///
/// 1. `initialized` (`NotInitialized`) and `GLOBALID` equal to the bound
///    profile (`WrongChain`);
/// 2. the proof cell (`BadSnake`);
/// 3. the entry value (`NotEnoughValue`), before any signature work;
/// 4. `X` and `Live` (`obtainX`);
/// 5. the block reference (`BadSnake`, `BadProof`);
/// 6. the leaf path of the §3.4 control leaf, computed from the minter's own
///    profile, network id, account id and revision and the supplied fields
///    (`BadSnake`, `BadProof`);
/// 7. the §3.4 constraints (`BadControl`);
/// 8. `control_nonce` above the stored one (`StaleControl`). Gaps are
///    allowed: only the newest control needs to be applied.
///
/// It then sets `parliament_paused`, the clamped `fast_pause_until_ms` and
/// `control_nonce`, counts the operation and emits `sccp_control_applied`.
@inline_ref
fun handleApplyControl(
    valueCoins: coins,
    queryId: int,
    response: address,
    source: cell,
    isInline: bool,
    control: cell,
) {
    var st = lazy MinterStorage.load();
    assert (st.initialized) throw SccpErrors.NotInitialized;
    val config = st.config.load();
    val profile = sccpRequireBoundChain(config.profileTag);
    val proof = sccpOpenControlProof(control);
    val required = sccpApplyControlRequiredValue();
    // §5.3.5: the value is checked before any signature is verified.
    sccpCheckEntryValue(valueCoins, required);

    val nowMs = sccpNowMs();
    val obtained = obtainX(
        source,
        isInline,
        config.tairaNetworkId,
        config.consensusInstance,
        st.equivocated,
        st.committee.load(),
        Checkpoints.load(st.checkpoints),
        nowMs,
    );
    val (sccpRoot, messageCount) = sccpCheckBlockRef(proof.block, obtained.x);
    sccpVerifyLeaf(
        sccpControlLeaf(
            profile,
            config.tairaNetworkId,
            contract.getAddress().accountId(),
            config.routeRevision,
            proof.controlNonce,
            proof.track,
            proof.parliamentPaused,
            proof.fastPauseUntilMs,
            proof.certificateId,
            proof.effectHash,
        ),
        proof.leafIndex,
        proof.pathLen,
        proof.path,
        sccpRoot,
        messageCount,
    );
    sccpCheckControl(proof.track, proof.fastPauseUntilMs, proof.certificateId, proof.effectHash);
    assert (proof.controlNonce > st.controlNonce) throw SccpErrors.StaleControl;

    val fastPauseUntilMs = sccpAppliedFastPauseUntilMs(proof.fastPauseUntilMs, nowMs);
    st.parliamentPaused = proof.parliamentPaused;
    st.fastPauseUntilMs = fastPauseUntilMs;
    st.controlNonce = proof.controlNonce;
    st.opCount = sccpBumpedOpCount(st.opCount);
    // the checkpoint and the raised `high` of an inline certificate
    if (obtained.checkpoints != null) {
        st.checkpoints = obtained.checkpoints;
    }
    if (obtained.committee != null) {
        st.committee = obtained.committee;
    }
    st.save();

    sccpReserveMinterFloor(valueCoins, required);
    emitObtained(obtained, source);
    emitEvent(SccpControlAppliedEvent {
        controlNonce: proof.controlNonce,
        track: proof.track,
        parliamentPaused: proof.parliamentPaused,
        fastPauseUntilMs,
        certificateId: proof.certificateId,
    });
    returnExcess(response, queryId);
}

// ---------------------------------------------------------------------------
// Checkpoints and rotations (§5.1.2, §5.1.3).

/// The minter step of `sccp_checkpoint`: one certificate of
/// `submitCheckpoints`. It is permissionless, works while paused and does not
/// count toward `op_count`.
///
/// Checks, in this order; the first failure is the exit code:
///
/// 1. `initialized` (`NotInitialized`) and `GLOBALID` equal to the bound
///    profile (`WrongChain`);
/// 2. the entry value (`NotEnoughValue`), before any signature work;
/// 3. `Live` (`Equivocated` when latched, `CommitteeNotAccepted` when
///    expired);
/// 4. `VerifyCertificate` as CUR with the keys from storage (§5.1.3 steps
///    1–11).
///
/// A violation V1–V3 then latches: `equivocated = true`, `cur.untilMs = 0`,
/// `sccp_latched`, and the excess returns to `response`. The latch is an
/// outcome and never throws; the keys of a successor are not read, so a
/// violating certificate latches whatever `nextKeys` holds.
///
/// Otherwise the updates of §5.1.2 apply: the checkpoint is recorded when its
/// height is absent and a slot takes it, `high` rises and a rotation installs
/// the successor. Every installation emits the checked `sccp_checkpointed`
/// immediately before `sccp_committee_rotated`, including a handoff already
/// recorded inline. A rotation to another root requires `nextKeys` with the keys of
/// `X.next_committee_root` (`BadCommittee`, `BadSnake`), which replace the
/// stored `KeyChunk` chain; a heartbeat keeps the chain and does not read
/// `nextKeys`. A successor that is already expired is installed all the same:
/// the state persists and the minter is `Frozen` from then on. A certificate
/// that changes nothing throws `NothingToDo`.
@inline_ref
fun handleCheckpoint(
    valueCoins: coins,
    queryId: int,
    response: address,
    cert: cell,
    nextKeys: cell?,
) {
    var st = lazy MinterStorage.load();
    assert (st.initialized) throw SccpErrors.NotInitialized;
    val config = st.config.load();
    sccpRequireBoundChain(config.profileTag);
    val required = sccpCheckpointRequiredValue();
    // §5.3.5: the value is checked before any signature is verified.
    sccpCheckEntryValue(valueCoins, required);

    val nowMs = sccpNowMs();
    var committee = st.committee.load();
    sccpRequireLive(st.equivocated, committee.untilMs, nowMs);
    var cps = Checkpoints.load(st.checkpoints);
    val verified = sccpVerifyCertificate(
        cert,
        config.tairaNetworkId,
        config.consensusInstance,
        committee,
        cps,
    );
    val x = verified.x;

    val (reason, a, b) = sccpViolation(x, committee, cps);
    if (reason != 0) {
        st.equivocated = true;
        committee.untilMs = 0;
        st.committee = committee.toCell();
        st.save();

        sccpReserveMinterFloor(valueCoins, required);
        if (verified.fullPath) {
            emitCertificate(x.height, x.generation, cert);
        }
        emitEvent(SccpLatchedEvent {
            reason,
            generation: x.generation,
            height: x.height,
            a,
            b,
        });
        returnExcess(response, queryId);
        return;
    }

    val recorded = cps.insert(x.height, x.id);
    var committeeChanged = false;
    if (x.height > committee.high) {
        committee.high = x.height;
        committeeChanged = true;
    }
    val isRotation = x.isRotation();
    if (isRotation) {
        // the successor's keys are checked only now, after V1–V3
        if (x.nextCommitteeRoot != committee.root) {
            committee.n = sccpRequireSuccessorKeys(nextKeys, x.nextCommitteeRoot);
            committee.keys = nextKeys!;
        }
        committee.root = x.nextCommitteeRoot;
        committee.untilMs = sccpRotationUntilMs(x, nowMs);
        // X6 bounds a rotation's height and generation by 2^64 − 2. No V3
        // fired, so `high` already is the handoff height; it is written as
        // §5.1.2 update 3 states the successor.
        committee.start = x.height + 1;
        committee.high = x.height;
        committee.generation = x.generation + 1;
        committeeChanged = true;
    }
    assert (recorded | committeeChanged) throw SccpErrors.NothingToDo;
    if (recorded) {
        st.checkpoints = cps.toCell();
    }
    if (committeeChanged) {
        st.committee = committee.toCell();
    }
    st.save();

    sccpReserveMinterFloor(valueCoins, required);
    if (verified.fullPath) {
        emitCertificate(x.height, x.generation, cert);
    }
    // A cached rotation passed the exact stored-id check. Repeat that binding
    // for this transaction's proof without rewriting the slot or republishing a QC.
    if (recorded | isRotation) {
        emitEvent(SccpCheckpointedEvent {
            height: x.height,
            id: x.id,
        });
    }
    if (isRotation) {
        emitEvent(SccpCommitteeRotatedEvent {
            generation: committee.generation,
            root: committee.root,
            untilMs: committee.untilMs,
            start: committee.start,
        });
    }
    returnExcess(response, queryId);
}

// ---------------------------------------------------------------------------
// Message dispatch.

/// A refused bounceable message throws. For a non-bounceable refusal during
/// dispatch, restore the prior data and return the excess to the sender,
/// except for an incoming `excesses` message. An underfunded `burn_notification`
/// fails before dispatch and can only return value by bouncing.
fun onInternalMessage(in: InMessage) {
    // §5.3.5: prices can rise between a wallet's burn step and this one. A
    // burn notification is checked against this step at this transaction's
    // prices before anything else, so a burn that this step could not complete
    // is refused for the least gas the code allows, and its bounce, which
    // still carries almost all of its value, restores the tokens. A step that
    // ran out of gas would keep the whole value and send no bounce.
    if (in.body.remainingBitsCount() >= 32) {
        // `burn_notification` (BurnNotificationForMinter)
        if (in.body.preloadUint(32) == 0x7bdd97de) {
            assert (in.valueCoins >= sccpBurnMinterValue()) throw SccpErrors.NotEnoughValue;
        }
    }
    val data = contract.getData();
    try {
        dispatchMinterMessage(in.senderAddress, in.valueCoins, in.body);
    } catch (exitCode) {
        if (!sccpReturnsRefusal(in.body)) {
            throw exitCode;
        }
        contract.setData(data);
        sccpDropActions();
        sccpReserveBouncePriorBalance(in.valueCoins);
        returnExcess(in.senderAddress, sccpQueryIdOf(in.body));
        commitContractDataAndActions();
        throw exitCode;
    }
}

@inline
fun dispatchMinterMessage(senderAddress: address, valueCoins: coins, body: slice) {
    val msg = lazy MinterMessage.fromSlice(body);

    match (msg) {
        BurnNotificationForMinter => {
            var st = lazy MinterStorage.load();
            assert (st.initialized) throw SccpErrors.NotInitialized;
            val config = st.config.load();
            val profile = sccpRequireBoundChain(config.profileTag);
            val owner = msg.burnInitiator;
            assert (
                senderAddress == sccpWalletAddress(owner, contract.getAddress(), config.walletCode)
            ) throw SccpErrors.NotValidWallet;
            assert (sccpIsBasechainStd(owner)) throw SccpErrors.WrongWorkchain;
            val amount = msg.jettonAmount;
            assert ((amount > 0) & (amount < SCCP_TON_AMOUNT_LIMIT)) throw SccpErrors.BadAmount;
            val (recipientChunks, recipientLen) = sccpParseBurnToTaira(msg.sccp);

            // §5.1.7: source nonces are 0 ..= 2^64 − 2. An exhausted counter
            // throws `BadNonce` here, before any state change, and the bounce
            // of `burn_notification` restores the wallet balance.
            val nonce = st.outboundNonce;
            val nextNonce = sccpNextOutboundNonce(nonce);
            val payload = sccpBuildOutboundPayload(
                profile,
                nonce,
                config.routeRevision,
                amount,
                owner.accountId(),
                recipientChunks,
                recipientLen,
            );
            val messageId = sccpOutboundMessageId(
                profile,
                config.tairaNetworkId,
                payload.payloadHash,
            );
            st.totalSupply -= amount;
            st.outboundNonce = nextNonce;
            st.opCount = sccpBumpedOpCount(st.opCount);
            st.save();

            // §5.3.5: a burn never pays toward the minter floor, and a failed
            // event bounces `burn_notification`, which restores the wallet.
            sccpReservePriorBalance(valueCoins);
            emitEvent(SccpTransferToTairaEvent {
                messageId,
                nonce,
                sender: owner,
                amount,
                payload: payload.cell,
            });
            if (msg.sendExcessesTo != null) {
                returnExcess(msg.sendExcessesTo, msg.queryId);
            }
        }

        SccpCheckpoint => {
            handleCheckpoint(valueCoins, msg.queryId, msg.response, msg.cert, msg.nextKeys);
        }

        SccpFinalize => {
            handleConsumeRequest(
                valueCoins,
                SCCP_CONSUME_KIND_MINT,
                msg.queryId,
                msg.response,
                0,
                msg.cert,
                true,
                msg.message,
            );
        }

        SccpFinalizeCheckpoint => {
            handleConsumeRequest(
                valueCoins,
                SCCP_CONSUME_KIND_MINT,
                msg.queryId,
                msg.response,
                0,
                msg.ref,
                false,
                msg.message,
            );
        }

        SccpVoidExpired => {
            handleConsumeRequest(
                valueCoins,
                SCCP_CONSUME_KIND_VOID,
                msg.queryId,
                msg.response,
                msg.nonce,
                msg.cert,
                true,
                msg.message,
            );
        }

        SccpVoidExpiredCheckpoint => {
            handleConsumeRequest(
                valueCoins,
                SCCP_CONSUME_KIND_VOID,
                msg.queryId,
                msg.response,
                msg.nonce,
                msg.ref,
                false,
                msg.message,
            );
        }

        SccpApplyControl => {
            handleApplyControl(
                valueCoins,
                msg.queryId,
                msg.response,
                msg.cert,
                true,
                msg.control,
            );
        }

        SccpApplyControlCheckpoint => {
            handleApplyControl(
                valueCoins,
                msg.queryId,
                msg.response,
                msg.ref,
                false,
                msg.control,
            );
        }

        SccpRecoveryAck => {
            handleRecoveryAck(senderAddress, valueCoins, msg);
        }

        SccpVoidFrozen => {
            // §5.1.8: the range is checked before `Frozen`.
            var st = lazy MinterStorage.load();
            assert (st.initialized) throw SccpErrors.NotInitialized;
            val config = st.config.load();
            sccpRequireBoundChain(config.profileTag);
            val first = msg.firstNonce;
            val count = msg.count;
            assert ((count >= 1) & (count <= SCCP_MAX_VOID_FROZEN_RANGE)) throw SccpErrors.BadRange;
            // One bucket. A bucket ends at a multiple of 512, so the last
            // nonce of a valid range is at most 2^64 − 1.
            val idx = first >> SCCP_BUCKET_SHIFT;
            assert (((first + count - 1) >> SCCP_BUCKET_SHIFT) == idx) throw SccpErrors.BadRange;
            // `Frozen`: latched or past `cur.untilMs`, permanently (§5.1.2)
            assert (
                !sccpIsLive(st.equivocated, st.committee.load().untilMs, sccpNowMs())
            ) throw SccpErrors.NotFrozen;
            val deployed = st.deployedBuckets;
            val deployCount = bucketDeployCount(idx, deployed);
            var recovery = st.recovery.load();
            requireActiveOrNewBucket(recovery, idx, deployed);
            recovery.requireRoom(deployCount + 1);
            val required = sccpVoidFrozenRequiredValue(deployCount);
            sccpCheckEntryValue(valueCoins, required);
            val tail = ConsumeTail {
                kind: SCCP_CONSUME_KIND_VOID,
                recipient: null,
                response: msg.response,
                messageId: 0,
            }.toCell();
            val operationId = recovery.admit({
                stage: SCCP_RECOVERY_RANGE,
                phase: deployCount > 0 ? SCCP_RECOVERY_QUEUED : SCCP_RECOVERY_WAIT,
                attempt: 1,
                nonce: first,
                amount: 0,
                count: count as uint10,
                nextId: 0,
                queryId: msg.queryId,
                result: 0,
                tail,
            });
            val firstId = deployCount > 0
                ? recovery.admitActivations(deployed, idx + 1, operationId, msg.queryId, tail)
                : operationId;
            if (deployCount > 0) {
                st.deployedBuckets = idx + 1;
            }
            st.recovery = recovery.toCell();
            st.save();
            sccpReserveMinterFloor(valueCoins, required);
            dispatchRecovery(
                firstId,
                recovery.operations.mustGet(firstId).load(),
                config,
                msg.queryId,
                msg.response,
            );
        }

        SccpDeployBuckets => {
            var st = MinterStorage.load();
            assert (st.initialized) throw SccpErrors.NotInitialized;
            val config = st.config.load();
            sccpRequireBoundChain(config.profileTag);
            val count = msg.count;
            assert (
                (count >= 1) & (count <= SCCP_MAX_DEPLOY_BUCKETS_PER_CALL)
            ) throw SccpErrors.BadRange;
            var recovery = st.recovery.load();
            requireActiveOrNewBucket(recovery, st.deployedBuckets, st.deployedBuckets);
            recovery.requireRoom(count);
            val required = sccpDeployBucketsRequiredValue(count);
            sccpCheckEntryValue(valueCoins, required);
            val tail = ConsumeTail {
                kind: SCCP_CONSUME_KIND_VOID,
                recipient: null,
                response: msg.response,
                messageId: 0,
            }.toCell();
            val firstId = recovery.admitActivations(
                st.deployedBuckets,
                st.deployedBuckets + count,
                0,
                msg.queryId,
                tail,
            );
            st.deployedBuckets += count;
            st.recovery = recovery.toCell();
            st.save();
            sccpReserveMinterFloor(valueCoins, required);
            dispatchRecovery(
                firstId,
                recovery.operations.mustGet(firstId).load(),
                config,
                msg.queryId,
                msg.response,
            );
        }

        SccpRetry => {
            var st = MinterStorage.load();
            assert (st.initialized) throw SccpErrors.NotInitialized;
            val config = st.config.load();
            sccpRequireBoundChain(config.profileTag);
            var recovery = st.recovery.load();
            val found = recovery.operations.get(msg.operationId);
            assert (found.isFound) throw SccpErrors.NothingToRetry;
            var operation = found.loadValue().load();
            assert (operation.phase != SCCP_RECOVERY_QUEUED) throw SccpErrors.BadRecovery;
            val required = sccpRetryRequiredValue(
                sccpActivationsLeft(operation, st.deployedBuckets),
            );
            sccpCheckEntryValue(valueCoins, required);
            sccpReserveMinterFloor(valueCoins, required);
            if (operation.phase == SCCP_RECOVERY_FAILED) {
                operation.retry();
                recovery.operations.set(msg.operationId, operation.toCell());
                st.recovery = recovery.toCell();
                st.save();
                dispatchRecovery(msg.operationId, operation, config, msg.queryId, msg.response);
            } else if (operation.phase == SCCP_RECOVERY_DROP) {
                dropRecoveryReceipt(msg.operationId, operation, config, msg.queryId, msg.response);
            } else {
                createMessage({
                    bounce: BounceMode.Only256BitsOfBody,
                    value: 0,
                    dest: recoveryDestination(operation, config),
                    body: SccpRecoveryConfirm {
                        operationId: msg.operationId,
                        stage: operation.stage as uint8,
                        attempt: operation.attempt,
                        queryId: msg.queryId,
                        response: msg.response,
                    },
                }).send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_BOUNCE_ON_ACTION_FAIL);
            }
        }

        SccpInit => {
            // §5.3.1: completes the deployment, once and for anyone. Taira
            // recomputes the minter address from the canonical initial data
            // (§4.14.3 P3); these checks hold the deployed data to it. The
            // data binds the TON profile: this chain must be the one of
            // `config.profileTag`.
            var st = MinterStorage.load();
            assert (!st.initialized) throw SccpErrors.AlreadyInitialized;
            val config = st.config.load();
            sccpRequireBoundChain(config.profileTag);
            // Canonical initial data: no latch, zero counters and supplies,
            // no pause, no bucket, no checkpoint and no retry.
            assert (
                (!st.equivocated) & (st.totalSupply == 0) & (st.pendingSupply == 0) &
                (st.outboundNonce == 0) &
                (st.opCount == 0) &
                (st.controlNonce == 0) &
                (!st.parliamentPaused) &
                (st.fastPauseUntilMs == 0) &
                (st.deployedBuckets == 0) &
                Checkpoints.isCanonicalEmpty(st.checkpoints) &
                (st.recovery.hash() == RecoveryBook.empty().toCell().hash())
            ) throw SccpErrors.BadConfig;
            // A deployable configuration and pin (§5.1.1). The bound tag
            // names one of the TON profiles, so no profile lookup after
            // this point meets an unknown tag. The cap is below 2^96,
            // as `RegisterRoute` requires: supply never leaves the TON amount
            // range (§3.2).
            val pin = config.initial.load();
            assert (
                sccpIsTonProfileTag(config.profileTag) & (config.tairaNetworkId != 0) &
                (config.consensusInstance != 0) &
                (config.routeRevision != 0) &
                (config.maxSupply != 0) &
                (config.maxSupply < SCCP_TON_AMOUNT_LIMIT) &
                (pin.generation >= 1) &
                (pin.root != 0) &
                (pin.start >= 1)
            ) throw SccpErrors.BadConfig;
            // The stored keys are the committee of the pinned root: a valid
            // `n`, the canonical ordinary `KeyChunk` list (`BadSnake`),
            // strictly ascending keys and their keccak root.
            val committee = st.committee.load();
            assert (committee.root == pin.root) throw SccpErrors.BadCommittee;
            sccpRequireStoredCommittee(committee.keys, committee.n, pin.root);
            // The remaining committee fields are the pin, with `high = start − 1`.
            assert (
                (committee.generation == pin.generation) & (committee.start == pin.start) &
                (committee.high == pin.start - 1) &
                (committee.untilMs == pin.untilMs)
            ) throw SccpErrors.BadConfig;
            // `now_ms < until_ms ≤ now_ms + MAX_VALIDITY_MS + MAX_INIT_SLACK_MS`
            assert (sccpInitUntilMsIsValid(sccpNowMs(), pin.untilMs)) throw SccpErrors.BadConfig;
            st.initialized = true;
            st.save();
        }

        RequestWalletAddress => {
            val st = lazy MinterStorage.load();
            val config = st.config.load();
            val ownerAddress: Cell<address>? = msg.includeOwnerAddress
                ? msg.ownerAddress.toCell()
                : null;
            var walletAddress: address? = null;
            if (sccpIsBasechainStd(msg.ownerAddress)) {
                walletAddress = sccpWalletAddress(
                    msg.ownerAddress,
                    contract.getAddress(),
                    config.walletCode,
                );
            }
            val respondMsg = createMessage({
                bounce: BounceMode.NoBounce,
                dest: senderAddress,
                value: 0,
                body: ResponseWalletAddress {
                    queryId: msg.queryId,
                    jettonWalletAddress: walletAddress,
                    ownerAddress,
                },
            });
            respondMsg.send(
                SEND_MODE_CARRY_ALL_REMAINING_MESSAGE_VALUE | SEND_MODE_BOUNCE_ON_ACTION_FAIL,
            );
        }

        TopUpTons => {
            // anyone may add to the minter floor (§5.3.5)
        }

        else => {
            assert (body.isEmpty()) throw SccpErrors.InvalidMessage;
        }
    }
}

/// An original bounce proves the destination transaction did not apply its
/// effect. This bounded handler allocates no new row; its gas is prepaid
/// before dispatch. Confirmation/Drop bounces retain phase.
///
/// A bounce of a dispatch, confirmation or deletion whose operation is still
/// retained then returns its value, above the prior balance, to that
/// operation's `response`: 256 bounced bits cannot carry the `response` of the
/// exchange itself. The return ignores errors, so custody never depends on it.
/// Any other bounce keeps its value.
fun onBouncedMessage(in: InMessageBounced) {
    setGasLimitToMaximum();
    in.bouncedBody.skipBouncedPrefix();
    val opcode = in.bouncedBody.loadUint(32);
    // dispatch, confirmation and deletion share their first 168 bits
    if ((opcode != 0x53435241) & (opcode != 0x53435242) & (opcode != 0x53435243)) {
        return;
    }
    val operationId = in.bouncedBody.loadUint(64);
    val stage = in.bouncedBody.loadUint(8);
    val attempt = in.bouncedBody.loadUint(64);
    var st = MinterStorage.load();
    var book = st.recovery.load();
    val found = book.operations.get(operationId);
    if (!found.isFound) {
        return;
    }
    var operation = found.loadValue().load();
    val tail = operation.tail.load();
    if (
        (opcode == 0x53435241) & operation.matches(stage, attempt) &
        (operation.phase == SCCP_RECOVERY_WAIT)
    ) {
        assert (
            in.senderAddress == recoveryDestination(operation, st.config.load())
        ) throw SccpErrors.BadRecovery;
        if ((stage == SCCP_RECOVERY_CONSUME) | (stage == SCCP_RECOVERY_RANGE)) {
            // This authenticated original failure applied no replay flag.
            // Release the pending claim and its slot; a new public proof may
            // try again.
            if ((stage == SCCP_RECOVERY_CONSUME) & (tail.kind == SCCP_CONSUME_KIND_MINT)) {
                st.pendingSupply -= operation.amount;
            }
            book.complete(operationId);
        } else {
            if (stage == SCCP_RECOVERY_MINT) {
                st.totalSupply -= operation.amount;
                operation.stage = SCCP_RECOVERY_UNCONSUME;
                operation.attempt = 0;
            }
            operation.phase = SCCP_RECOVERY_FAILED;
            book.operations.set(operationId, operation.toCell());
        }
        st.recovery = book.toCell();
        st.save();
    }
    sccpReserveBouncePriorBalance(in.valueCoins);
    returnExcess(tail.response, operation.queryId);
}

// ---------------------------------------------------------------------------
// Get methods (§5.3.6).

/// `value` as 64 uppercase hexadecimal digits, the body of a `NetworkId`
/// literal on Taira.
fun sccpHexString(value: uint256): string {
    var digits = beginCell();
    var shift = 256;
    repeat (64) {
        shift -= 4;
        val digit = (value >> shift) & 15;
        digits.storeUint(digit + (digit < 10 ? 48 : 55), 8);
    }
    return digits.endCell() as unknown as string;
}

/// TEP-64 on-chain content of `profile`'s token, built at run time from
/// constants and the bound network (§5.3.1). Both assets have 9 decimals on
/// Taira and on TON. The description tells holders which Taira network
/// redeems the token: a Taira reset strands the supply (§4.18).
fun buildJettonContent(
    profile: SccpTonProfile,
    tairaNetworkId: uint256,
): Cell<OnchainMetadataReply> {
    val kusd = profile.isKusd();
    val name = kusd ? "Taira KUSD" : "Taira XOR";
    val symbol = kusd ? "tKUSD" : "tXOR";
    var metadata: OnchainMetadataReply = { contentDict: [] };
    metadata.contentDict.set("name".sha256(), name.prefixWith00());
    metadata.contentDict.set("symbol".sha256(), symbol.prefixWith00());
    metadata.contentDict.set("decimals".sha256(), "9".prefixWith00());
    val description = StringBuilder
        .create()
        .append(kusd ? "Taira test KUSD" : "Taira test XOR")
        .append("; redeemable only on Taira network ")
        .append(sccpHexString(tairaNetworkId))
        .build();
    metadata.contentDict.set("description".sha256(), description.prefixWith00());
    return metadata.toCell();
}

get fun get_jetton_data(): JettonDataReply {
    val st = lazy MinterStorage.load();
    val config = st.config.load();
    return {
        totalSupply: st.totalSupply,
        mintable: true,
        adminAddress: null,
        jettonContent: buildJettonContent({ tag: config.profileTag }, config.tairaNetworkId),
        jettonWalletCode: config.walletCode,
    };
}

get fun get_wallet_address(ownerAddress: address): address {
    val st = lazy MinterStorage.load();
    val config = st.config.load();
    return sccpWalletAddress(ownerAddress, contract.getAddress(), config.walletCode);
}

/// The bridge state in the order of §5.3.6. `effectivePaused` is the pause
/// at the time of the call: `parliamentPaused ∨ now_ms < fastPauseUntilMs`.
get fun get_sccp_state(): SccpStateReply {
    val st = MinterStorage.load();
    val config = st.config.load();
    val pin = config.initial.load();
    val committee = st.committee.load();
    return {
        initialized: st.initialized,
        equivocated: st.equivocated,
        tairaNetworkId: config.tairaNetworkId,
        consensusInstance: config.consensusInstance,
        routeRevision: config.routeRevision,
        initialGeneration: pin.generation,
        initialRoot: pin.root,
        initialStart: pin.start,
        initialUntilMs: pin.untilMs,
        root: committee.root,
        untilMs: committee.untilMs,
        start: committee.start,
        high: committee.high,
        generation: committee.generation,
        outboundNonce: st.outboundNonce,
        opCount: st.opCount,
        parliamentPaused: st.parliamentPaused,
        fastPauseUntilMs: st.fastPauseUntilMs,
        effectivePaused: sccpEffectivePause(st.parliamentPaused, st.fastPauseUntilMs, sccpNowMs()),
        controlNonce: st.controlNonce,
        totalSupply: st.totalSupply,
        pendingSupply: st.pendingSupply,
        maxSupply: config.maxSupply,
        deployedBuckets: st.deployedBuckets,
    };
}

/// The current committee generation `cur` with its `^KeyChunk` list of `n`
/// compressed keys in canonical order (§5.1.1). A latch shows as `untilMs = 0`
/// with `equivocated` set in `get_sccp_state`.
get fun get_sccp_committee(): SccpCommitteeReply {
    val st = lazy MinterStorage.load();
    val committee = st.committee.load();
    return {
        root: committee.root,
        untilMs: committee.untilMs,
        start: committee.start,
        high: committee.high,
        generation: committee.generation,
        n: committee.n,
        keys: committee.keys,
    };
}

/// The stored checkpoints (§5.1.3): `count` slots `(height, keccak256(X))` in
/// ascending height order, unused slots zero. A `*_checkpoint` message names
/// one of them by its `X`.
get fun get_sccp_checkpoints(): SccpCheckpointsReply {
    val st = lazy MinterStorage.load();
    val cps = Checkpoints.load(st.checkpoints);
    return {
        count: cps.count,
        height0: cps.h0,
        id0: cps.id0,
        height1: cps.h1,
        id1: cps.id1,
        height2: cps.h2,
        id2: cps.id2,
    };
}

get fun get_bucket_address(index: int): address {
    val st = lazy MinterStorage.load();
    val config = st.config.load();
    return sccpBucketAddress(contract.getAddress(), index, config.bucketCode);
}

/// Deploy count a consume of `nonce` would need now (at most 4 ahead).
fun deployCountForNonce(nonce: int): int {
    val st = lazy MinterStorage.load();
    return bucketDeployCount(nonce >> SCCP_BUCKET_SHIFT, st.deployedBuckets);
}

/// `finalize_required_value()` for the message with outbound `nonce` (§5.3.5).
get fun finalize_required_value(nonce: int): int {
    return sccpMinterQuote(sccpFinalizeRequiredValue(deployCountForNonce(nonce)));
}

/// `void_required_value()` for the message with outbound `nonce` (§5.3.5).
get fun void_required_value(nonce: int): int {
    return sccpMinterQuote(sccpVoidRequiredValue(deployCountForNonce(nonce)));
}

/// Required value of `sccp_void_frozen` starting at `firstNonce`.
get fun void_frozen_required_value(firstNonce: int): int {
    return sccpMinterQuote(sccpVoidFrozenRequiredValue(deployCountForNonce(firstNonce)));
}

/// Required value of `sccp_deploy_buckets` for `count` buckets.
get fun deploy_buckets_required_value(count: int): int {
    return sccpMinterQuote(sccpDeployBucketsRequiredValue(count));
}

/// Required value of `sccp_apply_control` and `sccp_apply_control_checkpoint`.
get fun apply_control_required_value(): int {
    return sccpMinterQuote(sccpApplyControlRequiredValue());
}

/// Required value of one `sccp_checkpoint`, with or without `next_keys`.
get fun checkpoint_required_value(): int {
    return sccpMinterQuote(sccpCheckpointRequiredValue());
}

/// Required value of `sccp_retry` for the retained operation `operationId`:
/// the stages its chain still has to run (§5.3.5). `NothingToRetry` when no
/// such operation is retained.
get fun retry_required_value(operationId: int): int {
    val st = MinterStorage.load();
    val found = st.recovery.load().operations.get(operationId);
    assert (found.isFound) throw SccpErrors.NothingToRetry;
    return sccpMinterQuote(
        sccpRetryRequiredValue(
            sccpActivationsLeft(found.loadValue().load(), st.deployedBuckets),
        ),
    );
}

/// `MINTER_FLOOR` at current prices (§5.3.5).
get fun minter_floor(): int {
    return sccpMinterFloor();
}

/// Exact retained recovery row; null after authenticated completion.
get fun get_sccp_recovery(operationId: int): cell? {
    val st = MinterStorage.load();
    val entry = st.recovery.load().operations.get(operationId);
    return entry.isFound ? entry.loadValue() : null;
}

/// Bounded custody inventory `(occupied, next_id, activated_bucket_prefix)`.
get fun get_sccp_recovery_state(): (int, int, int) {
    val book = MinterStorage.load().recovery.load();
    return (book.count, book.nextId, book.activatedBuckets);
}
