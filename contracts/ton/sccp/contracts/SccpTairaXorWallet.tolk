// SccpTairaXorWallet: TEP-74 Jetton wallet of a Taira asset on TON (§5.3).
//
// Standard transfers and receipts. A burn MUST carry the SCCP custom payload
// `sccp_burn_to_taira` (§5.3.4 "Burn"), so no value can be burned without a
// Taira record; plain TEP-74 burns are rejected. A transfer or burn that
// bounces restores the tokens and returns the bounce's TON to the owner.

import "@stdlib/gas-payments"
import "sccp-addresses"
import "sccp-cells"
import "sccp-constants"
import "sccp-errors"
import "sccp-fees"
import "sccp-messages"
import "sccp-recovery"
import "sccp-recovery-wire"
import "sccp-refusal"
import "sccp-storage"

contract SccpTairaXorWallet {
    author: "Hyperledger Iroha"
    version: "1.0.0"
    description: "SCCP v1 Taira XOR or KUSD Jetton wallet (TEP-74); burns require the SCCP payload"
    storage: WalletStorage
    incomingMessages: WalletMessage
}

type WalletMessage =
    | AskToTransfer
    | AskToBurn
    | InternalTransferStep
    | TopUpTons
    | SccpRecoveryDispatch
    | SccpRecoveryConfirm
    | SccpRecoveryDrop

type WalletBounce = InternalTransferStep | BurnNotificationForMinter

/// Sends the value of the current message that the wallet does not keep to
/// `to` as TEP-74 excesses. The wallet keeps (`raw_reserve`, mode 2) the
/// greater of its storage minimum and its balance before the message, less the
/// storage this step collected and with any storage it still owes, so the send
/// carries only value the message brought. The send ignores errors: the
/// caller's token update never depends on it.
@inline_ref
fun returnAboveReserve(to: address, queryId: int, incomingValue: coins) {
    val toLeaveOnBalance = contract.getOriginalBalance() - incomingValue +
        contract.getStorageDuePayment();
    reserveGramsOnBalance(max(toLeaveOnBalance, sccpWalletMinStorage()), RESERVE_MODE_AT_MOST);
    val excessesMsg = createMessage({
        bounce: BounceMode.NoBounce,
        dest: to,
        value: 0,
        body: ReturnExcessesBack { queryId },
    });
    excessesMsg.send(SEND_MODE_CARRY_ALL_BALANCE | SEND_MODE_IGNORE_ERRORS);
}

/// A bounced transfer or burn notification proves that the peer wallet or the
/// minter applied nothing, so the tokens return to this wallet. The bounce also
/// carries what is left of the TON the owner attached to the refused request.
/// It goes on to the owner (256 bounced bits cannot carry the request's
/// response address): no other wallet step could ever release it.
///
/// The tokens are committed before the return is built and the send ignores
/// errors, so custody never depends on the return: a bounce too poor to pay
/// for it still restores the balance. [returnAboveReserve] keeps the wallet's
/// prior balance, so a bounce pays out only value it carried.
///
/// `sccpBurnRequiredValue` has a line for this step, and the step raises its
/// gas limit to that line first: when prices rose in flight and the bounce no
/// longer buys the step, the wallet pays the rest from its balance rather than
/// lose the tokens (§5.3.5). Only messages this wallet sent bounce here, and
/// it sends no bounceable message that a stranger can cause.
fun onBouncedMessage(in: InMessageBounced) {
    setGasLimit(SCCP_GAS_WALLET_BOUNCE);
    in.bouncedBody.skipBouncedPrefix();

    if (in.bouncedBody.preloadUint(32) == 0x53435244) {
        // A bounced recovery ACK leaves both tokens and receipt intact.
        return;
    }
    val msg = lazy WalletBounce.fromSlice(in.bouncedBody);
    val (queryId, restoreAmount) = match (msg) {
        InternalTransferStep => (msg.queryId, msg.jettonAmount),
        BurnNotificationForMinter => (msg.queryId, msg.jettonAmount),
    };

    var storage = lazy WalletStorage.load();
    storage.jettonBalance += restoreAmount;
    storage.save();
    commitContractDataAndActions();
    returnAboveReserve(storage.ownerAddress, queryId, in.valueCoins);
}

/// A refused message that can bounce goes back with its value: the step
/// throws. One that cannot bounce would leave its value here for good, as no
/// wallet step releases TON it holds: it is refused all the same, with its
/// exit code, but with the data the step found and with one action,
/// [returnAboveReserve] to its sender (`sccp-refusal.tolk`).
fun onInternalMessage(in: InMessage) {
    val data = contract.getData();
    try {
        dispatchWalletMessage(in.senderAddress, in.valueCoins, in.originalForwardFee, in.body);
    } catch (exitCode) {
        if (!sccpReturnsRefusal(in.body)) {
            throw exitCode;
        }
        contract.setData(data);
        sccpDropActions();
        returnAboveReserve(in.senderAddress, sccpQueryIdOf(in.body), in.valueCoins);
        commitContractDataAndActions();
        throw exitCode;
    }
}

@inline
fun dispatchWalletMessage(
    senderAddress: address,
    valueCoins: coins,
    originalForwardFee: coins,
    body: slice,
) {
    val msg = lazy WalletMessage.fromSlice(body);

    match (msg) {
        AskToTransfer => {
            msg.forwardPayload.checkIsCorrectTlbEither();
            assert (sccpIsBasechainStd(msg.transferRecipient)) throw SccpErrors.WrongWorkchain;
            assert (
                valueCoins > sccpTransferRequiredValue(msg.forwardTonAmount, originalForwardFee)
            ) throw SccpErrors.NotEnoughValue;

            var storage = lazy WalletStorage.load();
            assert (senderAddress == storage.ownerAddress) throw SccpErrors.NotOwner;
            assert (storage.jettonBalance >= msg.jettonAmount) throw SccpErrors.BalanceError;
            // The minter can neither spend nor burn tokens, so they would stay there for good.
            // An owner who returns tokens to Taira burns them.
            assert (msg.transferRecipient != storage.minterAddress) throw SccpErrors.BadRecipient;
            storage.jettonBalance -= msg.jettonAmount;
            storage.save();

            val deployMsg = createMessage({
                bounce: BounceMode.Only256BitsOfBody,
                dest: sccpWalletDeployment(
                    msg.transferRecipient,
                    storage.minterAddress,
                    contract.getCode(),
                ),
                value: 0,
                body: InternalTransferStep {
                    queryId: msg.queryId,
                    jettonAmount: msg.jettonAmount,
                    transferInitiator: storage.ownerAddress,
                    sendExcessesTo: msg.sendExcessesTo,
                    forwardTonAmount: msg.forwardTonAmount,
                    forwardPayload: msg.forwardPayload,
                },
            });
            deployMsg.send(
                SEND_MODE_CARRY_ALL_REMAINING_MESSAGE_VALUE | SEND_MODE_BOUNCE_ON_ACTION_FAIL,
            );
        }

        InternalTransferStep => {
            var storage = lazy WalletStorage.load();
            {
                assert (msg.transferInitiator != null) throw SccpErrors.NotValidWallet;
                assert (
                    senderAddress ==
                    sccpWalletAddress(
                        msg.transferInitiator!,
                        storage.minterAddress,
                        contract.getCode(),
                    )
                ) throw SccpErrors.NotValidWallet;
            }
            storage.jettonBalance += msg.jettonAmount;
            storage.save();

            if (msg.forwardTonAmount != 0) {
                val notifyOwnerMsg = createMessage({
                    bounce: BounceMode.NoBounce,
                    dest: storage.ownerAddress,
                    value: msg.forwardTonAmount,
                    body: TransferNotificationForRecipient {
                        queryId: msg.queryId,
                        jettonAmount: msg.jettonAmount,
                        transferInitiator: msg.transferInitiator,
                        forwardPayload: msg.forwardPayload,
                    },
                });
                notifyOwnerMsg.send(
                    SEND_MODE_PAY_FEES_SEPARATELY | SEND_MODE_BOUNCE_ON_ACTION_FAIL,
                );
            }

            if (msg.sendExcessesTo != null) {
                returnAboveReserve(msg.sendExcessesTo, msg.queryId, valueCoins);
            }
        }

        AskToBurn => {
            // §5.3.4 Burn step 2: the SCCP custom payload is mandatory.
            assert (msg.customPayload != null) throw SccpErrors.BadBurnPayload;
            val sccpPayload = msg.customPayload!;
            // The fee bound includes at most nine recipient cells. Validate the
            // entire ordinary canonical snake before debiting or forwarding.
            sccpParseBurnToTaira(sccpPayload);
            assert (msg.jettonAmount > 0) throw SccpErrors.BadAmount;
            assert (valueCoins > sccpBurnRequiredValue()) throw SccpErrors.NotEnoughValue;

            var storage = lazy WalletStorage.load();
            assert (senderAddress == storage.ownerAddress) throw SccpErrors.NotOwner;
            assert (storage.jettonBalance >= msg.jettonAmount) throw SccpErrors.BalanceError;
            storage.jettonBalance -= msg.jettonAmount;
            storage.save();

            val notifyMinterMsg = createMessage({
                bounce: BounceMode.Only256BitsOfBody,
                dest: storage.minterAddress,
                value: 0,
                body: BurnNotificationForMinter {
                    queryId: msg.queryId,
                    jettonAmount: msg.jettonAmount,
                    burnInitiator: storage.ownerAddress,
                    sendExcessesTo: msg.sendExcessesTo,
                    sccp: sccpPayload as Cell<SccpBurnToTaira>,
                },
            });
            notifyMinterMsg.send(
                SEND_MODE_CARRY_ALL_REMAINING_MESSAGE_VALUE | SEND_MODE_BOUNCE_ON_ACTION_FAIL,
            );
        }

        SccpRecoveryDispatch => {
            var storage = WalletStorage.load();
            assert (senderAddress == storage.minterAddress) throw SccpErrors.NotMinter;
            assert (
                (msg.stage == SCCP_RECOVERY_MINT) & (msg.operationId > 0)
            ) throw SccpErrors.BadRecovery;
            assert (
                (msg.amount > 0) & (msg.amount < SCCP_TON_AMOUNT_LIMIT)
            ) throw SccpErrors.BadAmount;
            var receipts = storage.recovery.load();
            val existing = receipts.existing(msg.operationId, msg.stage, msg.attempt);
            if (existing == null) {
                assert (
                    contract.getOriginalBalance() >=
                    sccpWalletRecoveryFloor(receipts.count + 1) +
                    sccpGasFee(SCCP_GAS_WALLET_RECEIVE)
                ) throw SccpErrors.NotEnoughValue;
                receipts.record(msg.operationId, msg.stage, msg.attempt, SCCP_RECEIPT_APPLIED);
                storage.jettonBalance += msg.amount;
                storage.recovery = receipts.toCell();
                storage.save();
            }
            sccpReserveFloor(sccpWalletRecoveryFloor(receipts.count), valueCoins);
            sccpSendRecoveryAck(
                storage.minterAddress,
                msg.operationId,
                msg.stage,
                msg.attempt,
                SCCP_RECEIPT_APPLIED,
                msg.queryId,
                msg.response,
            );
        }
        SccpRecoveryConfirm => {
            val storage = WalletStorage.load();
            assert (senderAddress == storage.minterAddress) throw SccpErrors.NotMinter;
            val result = storage.recovery.load().confirm(msg.operationId, msg.stage, msg.attempt);
            sccpReservePriorBalance(valueCoins);
            sccpSendRecoveryAck(
                storage.minterAddress,
                msg.operationId,
                msg.stage,
                msg.attempt,
                result,
                msg.queryId,
                msg.response,
            );
        }
        SccpRecoveryDrop => {
            var storage = WalletStorage.load();
            assert (senderAddress == storage.minterAddress) throw SccpErrors.NotMinter;
            var receipts = storage.recovery.load();
            receipts.drop(msg.operationId, msg.stage, msg.attempt);
            storage.recovery = receipts.toCell();
            storage.save();
            sccpReservePriorBalance(valueCoins);
            sccpSendRecoveryAck(
                storage.minterAddress,
                msg.operationId,
                msg.stage,
                msg.attempt,
                SCCP_RECEIPT_DROPPED,
                msg.queryId,
                msg.response,
            );
        }

        TopUpTons => {
            // accept value
        }

        else => throw SccpErrors.InvalidMessage,
    }
}

get fun get_wallet_data(): JettonWalletDataReply {
    val storage = lazy WalletStorage.load();

    return {
        jettonBalance: storage.jettonBalance,
        ownerAddress: storage.ownerAddress,
        minterAddress: storage.minterAddress,
        jettonWalletCode: contract.getCode(),
    };
}

/// Minimal value an SCCP burn must carry (strictly more is required).
get fun burn_required_value(): int {
    return sccpBurnRequiredValue();
}
