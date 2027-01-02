// Value, fees and storage rent of the SCCP v1 TON contracts (§5.3.5).
//
// Required values are computed at entry from the current price config with
// `GETGASFEE`, `GETFORWARDFEE` and `GETSTORAGEFEE`; there is no fixed TON
// amount: a mid-flight price change can require a funded recovery retry. The gas
// limits are the per-step maxima (n = 31, q = 21, the largest paths and
// payloads) with headroom, and the size constants cover the largest message
// and state of each kind. `tests/unit/sccp-fees.test.tolk` pins every
// constant against measured gas and actual cell sizes.
//
// Minter floor accounting. Every entry step (checkpoint, finalize, void,
// void_frozen, deploy_buckets, apply_control, retry) requires
// `value ≥ step + max(0, MINTER_FLOOR − stored)`, where `MINTER_FLOOR` covers
// the operations that are open after the step and `stored` is the balance the
// minter had when the transaction started, before its storage
// phase. A get method sees exactly that balance, so a quote does not go
// stale while time passes. The quote adds `sccpMinterStorageGrace()` for
// storage that other minter transactions collect between the quote and the
// send. The entry reserve tops the minter up to `MINTER_FLOOR` but never
// takes more than `value − step`, so the step always keeps the value it was
// checked for. Burns and the bucket replies reserve only the prior balance:
// they never pay toward the floor.

import "@stdlib/gas-payments"
import "sccp-constants"
import "sccp-errors"
import "sccp-recovery"

/// 100 years (§5.3.5 minter and bucket floors).
const SCCP_FLOOR_SECONDS = 3153600000
/// 5 years: TEP-74 reference wallet minimum storage.
const SCCP_WALLET_MIN_STORAGE_SECONDS = 157680000
/// 7 days: storage grace added to every minter quote (§5.3.5). It covers the
/// storage that other minter transactions collect between a quote and the
/// send, which accrued over the minter's idle time before the quote.
const SCCP_STORAGE_GRACE_SECONDS = 604800

// Per-step gas limits: the measured maxima (Acton 1.2.0 emulator) plus
// headroom. `tests/unit/sccp-fees.test.tolk` runs every step at its largest
// inputs and fails when one exceeds its limit. The builder compares
// `gas-current.json` with the reviewed `gas-baseline.json` (specs/sccp.md §5.4).
//
// The four steps that verify a certificate are measured at n = 31 with the
// 21 highest signers, full checkpoint slots, the last leaf of a 512-leaf
// block under a history of 2^32 blocks, a 1024-byte sender and four bucket
// activations.
const SCCP_GAS_MINTER_CHECKPOINT = 250000
const SCCP_GAS_MINTER_FINALIZE = 550000
const SCCP_GAS_MINTER_VOID = 535000
const SCCP_GAS_MINTER_APPLY_CONTROL = 260000
const SCCP_GAS_MINTER_VOID_FROZEN = 300000
const SCCP_GAS_MINTER_DEPLOY_BUCKETS = 800000
const SCCP_GAS_MINTER_RETRY = 80000
/// Bounded dictionary work and one outgoing action per recovery transition.
const SCCP_GAS_RECOVERY = 80000
const SCCP_GAS_MINTER_BURN = 48000
/// The minter's minimal authenticated original-dispatch bounce handler.
const SCCP_GAS_MINTER_BOUNCE = 60000
const SCCP_GAS_WALLET_RECEIVE = 10000
const SCCP_GAS_WALLET_TRANSFER = 8000
/// Includes full 1024-byte recipient validation at the wallet.
const SCCP_GAS_WALLET_BURN = 15000
/// The wallet's bounce step of a refused burn or transfer: it restores the
/// tokens and returns the bounce's value to the owner.
const SCCP_GAS_WALLET_BOUNCE = 6000

// Account state sizes including code, data and the account's own cell.
// The maximum minter includes 31 keys, all checkpoints and 512 operation rows
// with distinct immutable tails; each destination includes 512 receipts.
// Native fixtures measure their full DAGs and require at most 5% headroom.
// Capacity admission before dispatch makes these enforceable storage bounds.
// Rust TON_MINTER_BASE_BITS / CELLS must match the minter's empty bound.
//
// A bucket or wallet is priced by the receipts it holds: its size without any,
// plus one dictionary leaf and at most one fork for each receipt. The size at
// `SCCP_RECOVERY_CAPACITY` receipts is the maximum.
const SCCP_BUCKET_BASE_BITS = 9500
const SCCP_BUCKET_BASE_CELLS = 30
const SCCP_WALLET_BASE_BITS = 13300
const SCCP_WALLET_BASE_CELLS = 41
const SCCP_RECEIPT_BITS = 142
const SCCP_RECEIPT_CELLS = 2
const SCCP_BUCKET_STATE_BITS = SCCP_BUCKET_BASE_BITS + SCCP_RECOVERY_CAPACITY * SCCP_RECEIPT_BITS
const SCCP_BUCKET_STATE_CELLS = SCCP_BUCKET_BASE_CELLS + SCCP_RECOVERY_CAPACITY * SCCP_RECEIPT_CELLS
const SCCP_WALLET_STATE_BITS = SCCP_WALLET_BASE_BITS + SCCP_RECOVERY_CAPACITY * SCCP_RECEIPT_BITS
const SCCP_WALLET_STATE_CELLS = SCCP_WALLET_BASE_CELLS + SCCP_RECOVERY_CAPACITY * SCCP_RECEIPT_CELLS
// The minter is priced the same way: its largest state without operations, plus
// a row (operation, tail, one leaf and at most one fork) for each open one.
const SCCP_MINTER_BASE_BITS = 149000
const SCCP_MINTER_BASE_CELLS = 280
const SCCP_OPERATION_BITS = 1250
const SCCP_OPERATION_CELLS = 4
const SCCP_MINTER_STATE_BITS = SCCP_MINTER_BASE_BITS + SCCP_RECOVERY_CAPACITY * SCCP_OPERATION_BITS
const SCCP_MINTER_STATE_CELLS = SCCP_MINTER_BASE_CELLS +
    SCCP_RECOVERY_CAPACITY * SCCP_OPERATION_CELLS
/// Operations that others may open between a quote and the send; a quote covers
/// their rows and the unused part returns with the excess.
const SCCP_QUOTE_OPERATIONS = 8

// StateInit sizes attached to deployments (code + data + root), upper bounds.
const SCCP_BUCKET_STATE_INIT_BITS = 9600
const SCCP_BUCKET_STATE_INIT_CELLS = 28
const SCCP_WALLET_STATE_INIT_BITS = 13400
const SCCP_WALLET_STATE_INIT_CELLS = 40

// Message sizes (header and body cells), upper bounds.
const SCCP_MSG_CONSUME_BITS = 1800
const SCCP_MSG_CONSUME_CELLS = 3
const SCCP_MSG_SMALL_BITS = 1000
const SCCP_MSG_SMALL_CELLS = 2
const SCCP_MSG_INTERNAL_TRANSFER_BITS = 1600
const SCCP_MSG_INTERNAL_TRANSFER_CELLS = 2
const SCCP_MSG_EXT_EVENT_BITS = 1200
const SCCP_MSG_EXT_EVENT_CELLS = 2
/// `sccp_certificate`: the external-out header, the 160-bit body and the four
/// certificate cells it references (800 + 896 + 872 + 896 bits).
const SCCP_MSG_EXT_CERTIFICATE_BITS = 4200
const SCCP_MSG_EXT_CERTIFICATE_CELLS = 6
/// `sccp_transfer_to_taira` with a 1138-byte payload in 10 snake cells.
const SCCP_MSG_EXT_TRANSFER_BITS = 11000
const SCCP_MSG_EXT_TRANSFER_CELLS = 13
/// `burn_notification` with a 1024-byte recipient in 9 snake cells.
const SCCP_MSG_BURN_NOTIFICATION_BITS = 10000
const SCCP_MSG_BURN_NOTIFICATION_CELLS = 13

@inline
fun sccpGasFee(gas: int): coins {
    return calculateGasFee(SCCP_WORKCHAIN, gas);
}

@inline
fun sccpForwardFee(bits: int, cells: int): coins {
    return calculateForwardFee(SCCP_WORKCHAIN, bits, cells);
}

/// `BUCKET_FLOOR(n)`: 100 years of a bucket holding `receipts` receipts at
/// current prices.
fun sccpBucketFloor(receipts: int): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_FLOOR_SECONDS,
        SCCP_BUCKET_BASE_BITS + receipts * SCCP_RECEIPT_BITS,
        SCCP_BUCKET_BASE_CELLS + receipts * SCCP_RECEIPT_CELLS,
    );
}

/// `MINTER_FLOOR(n)`: 100 years of the minter with `operations` open operations
/// at current prices.
fun sccpMinterFloor(operations: int): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_FLOOR_SECONDS,
        SCCP_MINTER_BASE_BITS + operations * SCCP_OPERATION_BITS,
        SCCP_MINTER_BASE_CELLS + operations * SCCP_OPERATION_CELLS,
    );
}

/// Storage a freshly deployed wallet keeps (TEP-74 reference: 5 years).
fun sccpWalletMinStorage(): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_WALLET_MIN_STORAGE_SECONDS,
        SCCP_WALLET_STATE_INIT_BITS,
        SCCP_WALLET_STATE_INIT_CELLS,
    );
}

/// A wallet holding `receipts` bridge receipts prepays the same 100-year
/// custody horizon as the minter and buckets, before it credits any minted
/// tokens.
fun sccpWalletRecoveryFloor(receipts: int): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_FLOOR_SECONDS,
        SCCP_WALLET_BASE_BITS + receipts * SCCP_RECEIPT_BITS,
        SCCP_WALLET_BASE_CELLS + receipts * SCCP_RECEIPT_CELLS,
    );
}

/// Dispatch, Prepared, Drop and Dropped: each side has a bounded dictionary
/// operation. This also funds the most expensive recovery confirmation step.
fun sccpRecoveryRoundTrip(): coins {
    return 4 *
        (sccpGasFee(SCCP_GAS_RECOVERY) +
            sccpForwardFee(SCCP_MSG_CONSUME_BITS, SCCP_MSG_CONSUME_CELLS));
}

/// Value attached to an activation dispatch: the bucket's gas and its floor
/// with the activation's own receipt.
fun sccpBucketActivationValue(): coins {
    return sccpGasFee(SCCP_GAS_RECOVERY) + sccpBucketFloor(1);
}

/// Cost of one bucket activation sent by the minter (value plus forwarding
/// with the bucket StateInit, paid separately).
fun sccpBucketActivationCost(): coins {
    return sccpBucketActivationValue() + sccpRecoveryRoundTrip() +
        sccpForwardFee(
            SCCP_MSG_SMALL_BITS + SCCP_BUCKET_STATE_INIT_BITS,
            SCCP_MSG_SMALL_CELLS + SCCP_BUCKET_STATE_INIT_CELLS,
        );
}

/// Bucket round trip of one consume (a consume dispatch never carries a
/// StateInit): forwarding there and back, bucket gas and the bucket floor
/// top-up.
fun sccpConsumeRoundTrip(): coins {
    return sccpRecoveryRoundTrip() + sccpForwardFee(SCCP_MSG_CONSUME_BITS, SCCP_MSG_CONSUME_CELLS) +
        sccpGasFee(SCCP_GAS_RECOVERY) +
        sccpBucketFloor(1) +
        sccpForwardFee(SCCP_MSG_CONSUME_BITS, SCCP_MSG_CONSUME_CELLS);
}

/// Excess return to `response`.
fun sccpExcessForwardFee(): coins {
    return sccpForwardFee(SCCP_MSG_SMALL_BITS, SCCP_MSG_SMALL_CELLS);
}

/// External-out event of the minter.
fun sccpEventForwardFee(): coins {
    return sccpForwardFee(SCCP_MSG_EXT_EVENT_BITS, SCCP_MSG_EXT_EVENT_CELLS);
}

/// The `sccp_certificate` external-out message of a full-path verification
/// (§5.1.3 step 12).
fun sccpCertificateForwardFee(): coins {
    return sccpForwardFee(SCCP_MSG_EXT_CERTIFICATE_BITS, SCCP_MSG_EXT_CERTIFICATE_CELLS);
}

/// Events an inline certificate can add to its step: `sccp_certificate` and
/// `sccp_checkpointed`. The `*_checkpoint` forms send neither and get the
/// difference back with the excess.
fun sccpInlineCertificateFees(): coins {
    return sccpCertificateForwardFee() + sccpEventForwardFee();
}

/// Step value of `sccp_checkpoint`: the minter step with a key-changing
/// rotation, `sccp_certificate`, two events (`sccp_checkpointed` and
/// `sccp_committee_rotated`, or `sccp_latched` alone) and the excess return.
fun sccpCheckpointRequiredValue(): coins {
    return sccpGasFee(SCCP_GAS_MINTER_CHECKPOINT) + sccpCertificateForwardFee() +
        2 * sccpEventForwardFee() +
        sccpExcessForwardFee();
}

/// Step value of a finalize that activates `deployCount` buckets (0 when the
/// nonce's bucket is active).
fun sccpFinalizeRequiredValue(deployCount: int): coins {
    return sccpGasFee(SCCP_GAS_MINTER_FINALIZE) + sccpInlineCertificateFees() +
        sccpConsumeRoundTrip() +
        sccpGasFee(SCCP_GAS_RECOVERY) +
        sccpEventForwardFee() +
        sccpForwardFee(
            SCCP_MSG_INTERNAL_TRANSFER_BITS + SCCP_WALLET_STATE_INIT_BITS,
            SCCP_MSG_INTERNAL_TRANSFER_CELLS + SCCP_WALLET_STATE_INIT_CELLS,
        ) +
        sccpGasFee(SCCP_GAS_WALLET_RECEIVE) +
        sccpWalletRecoveryFloor(1) +
        sccpRecoveryRoundTrip() +
        sccpExcessForwardFee() +
        deployCount * sccpBucketActivationCost();
}

/// Step value of a void that activates `deployCount` buckets.
fun sccpVoidRequiredValue(deployCount: int): coins {
    return sccpGasFee(SCCP_GAS_MINTER_VOID) + sccpInlineCertificateFees() + sccpConsumeRoundTrip() +
        sccpGasFee(SCCP_GAS_RECOVERY) +
        sccpEventForwardFee() +
        sccpExcessForwardFee() +
        deployCount * sccpBucketActivationCost();
}

/// Value the minter attaches to `sccp_consume_range`: bucket gas and floor,
/// the reply and the minter's handling of it.
fun sccpRangeConsumeValue(): coins {
    return sccpRecoveryRoundTrip() + sccpGasFee(SCCP_GAS_RECOVERY) + sccpBucketFloor(1) +
        sccpForwardFee(SCCP_MSG_SMALL_BITS, SCCP_MSG_SMALL_CELLS) +
        sccpGasFee(SCCP_GAS_RECOVERY) +
        sccpEventForwardFee();
}

/// Step value of `sccp_void_frozen` activating `deployCount` buckets.
fun sccpVoidFrozenRequiredValue(deployCount: int): coins {
    return sccpGasFee(SCCP_GAS_MINTER_VOID_FROZEN) +
        sccpForwardFee(SCCP_MSG_SMALL_BITS, SCCP_MSG_SMALL_CELLS) +
        sccpRangeConsumeValue() +
        sccpExcessForwardFee() +
        deployCount * sccpBucketActivationCost();
}

/// Step value of `sccp_deploy_buckets` for `count` buckets.
fun sccpDeployBucketsRequiredValue(count: int): coins {
    return sccpGasFee(SCCP_GAS_MINTER_DEPLOY_BUCKETS) + count * sccpBucketActivationCost() +
        sccpExcessForwardFee();
}

/// Step value of `sccp_apply_control*`: the minter step, the events of an
/// inline certificate, the `sccp_control_applied` event and the excess return.
fun sccpApplyControlRequiredValue(): coins {
    return sccpGasFee(SCCP_GAS_MINTER_APPLY_CONTROL) + sccpInlineCertificateFees() +
        sccpEventForwardFee() +
        sccpExcessForwardFee();
}

/// Step value of `sccp_retry`: the minter step, the costlier of the two
/// retried messages and the excess return.
fun sccpRetryRequiredValue(): coins {
    // Any recovery stage can finish its receipt handshake and then dispatch
    // the next stage. A complete maximum activation batch is a safe bound.
    return sccpFinalizeRequiredValue(SCCP_MAX_DEPLOY_BUCKETS_PER_CALL);
}

/// The part of an SCCP burn that reaches the minter: the minter step, the
/// `sccp_transfer_to_taira` external message, the excess return and the
/// wallet's bounce step. The minter checks a burn notification against it at
/// its own prices before anything else (`SccpTairaXorMinter`).
@inline
fun sccpBurnMinterValue(): coins {
    return sccpGasFee(SCCP_GAS_MINTER_BURN) +
        sccpForwardFee(SCCP_MSG_EXT_TRANSFER_BITS, SCCP_MSG_EXT_TRANSFER_CELLS) +
        sccpExcessForwardFee() +
        sccpGasFee(SCCP_GAS_WALLET_BOUNCE);
}

/// Minimal value of an SCCP burn sent to a wallet: the wallet step, the
/// `burn_notification` with a maximal recipient and [sccpBurnMinterValue].
/// The burn never pays toward the minter floor.
///
/// At unchanged prices the notification carries at least
/// [sccpBurnMinterValue]: the wallet step and the notification cost no more
/// than their lines. The minter's line for the wallet's bounce step is for a
/// burn it refuses: the bounce must run the wallet's bounce step, which
/// restores the tokens. A refusal costs the minter at most its step and sends
/// neither the event nor the excess, whose two forward fees cover the bounce
/// and the wallet's return to the owner (one lump price each). An accepted
/// burn returns the line with the excess.
///
/// Out of line: the wallet's burn check and its getter share one copy, which
/// keeps the wallet StateInit inside `SCCP_WALLET_STATE_INIT_BITS`.
@inline_ref
fun sccpBurnRequiredValue(): coins {
    return sccpGasFee(SCCP_GAS_WALLET_BURN) +
        sccpForwardFee(SCCP_MSG_BURN_NOTIFICATION_BITS, SCCP_MSG_BURN_NOTIFICATION_CELLS) +
        sccpBurnMinterValue();
}

/// Minimal value of a wallet-to-wallet transfer (TEP-74 reference formula).
/// It has no line for the sender wallet's bounce step. A refused transfer
/// bounces with what the recipient did not spend of this value, its storage
/// among it, which pays that step at ordinary price relations.
fun sccpTransferRequiredValue(forwardTonAmount: int, fwdFee: int): coins {
    val forwardCount = forwardTonAmount != 0 ? 2 : 1;
    return forwardTonAmount + forwardCount * fwdFee +
        calculateForwardFeeWithoutLumpPrice(
            SCCP_WORKCHAIN,
            SCCP_WALLET_STATE_INIT_BITS,
            SCCP_WALLET_STATE_INIT_CELLS,
        ) +
        sccpGasFee(SCCP_GAS_WALLET_TRANSFER) +
        sccpGasFee(SCCP_GAS_WALLET_RECEIVE) +
        sccpWalletMinStorage();
}

/// Reserves `max(floor, balance before this message)` (mode 2): the account
/// never drops below its floor or its prior balance, and every later
/// "carry all balance" send forwards only the incoming value. Buckets only.
fun sccpReserveFloor(floor: coins, incomingValue: coins) {
    val before = contract.getOriginalBalance() - incomingValue;
    reserveGramsOnBalance(max(floor, before), RESERVE_MODE_AT_MOST);
}

/// Reserves the balance before this message (mode 2): the incoming value pays
/// the whole step and nothing goes toward a floor (burns and bucket replies).
fun sccpReservePriorBalance(incomingValue: coins) {
    reserveGramsOnBalance(contract.getOriginalBalance() - incomingValue, RESERVE_MODE_AT_MOST);
}

/// [sccpReservePriorBalance] for a bounce. A bounce is credited before its
/// storage phase, so storage it paid can leave the balance below its value; the
/// reserve is then zero rather than negative, so a bounce handler cannot throw
/// here after its custody update.
fun sccpReserveBouncePriorBalance(incomingValue: coins) {
    reserveGramsOnBalance(
        max(0, contract.getOriginalBalance() - incomingValue),
        RESERVE_MODE_AT_MOST,
    );
}

/// Storage the minter would pay for `SCCP_STORAGE_GRACE_SECONDS` at its
/// maximal size: the slack every quote adds (§5.3.5).
fun sccpMinterStorageGrace(): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_STORAGE_GRACE_SECONDS,
        SCCP_MINTER_STATE_BITS,
        SCCP_MINTER_STATE_CELLS,
    );
}

/// Part of `MINTER_FLOOR` that a caller pays when the minter's balance is
/// `stored` and `operations` are open after the call.
fun sccpMinterFloorDeficit(stored: coins, operations: int): coins {
    val floor = sccpMinterFloor(operations);
    return stored >= floor ? 0 : floor - stored;
}

/// The minter's balance when this transaction started, before its storage
/// phase: the balance a get method sees, so entry checks and quotes agree.
fun sccpMinterStoredBalance(incomingValue: coins): coins {
    return contract.getOriginalBalance() - incomingValue + contract.getStoragePaidPayment();
}

/// Entry value check of a minter step worth `step` that leaves `operations`
/// open (§5.3.5); it runs before any signature is verified, so an underfunded
/// call fails cheaply.
fun sccpCheckEntryValue(incomingValue: coins, step: coins, operations: int) {
    assert (
        incomingValue >=
        step + sccpMinterFloorDeficit(sccpMinterStoredBalance(incomingValue), operations)
    ) throw SccpErrors.NotEnoughValue;
}

/// Entry reserve of the minter: `max(MINTER_FLOOR, before)`, but never more
/// than `before + value − step`, so the step keeps the value it was checked
/// for; storage drift beyond what the caller attached stays a deficit for the
/// next caller.
fun sccpReserveMinterFloor(incomingValue: coins, step: coins, operations: int) {
    val before = contract.getOriginalBalance() - incomingValue;
    reserveGramsOnBalance(
        min(max(sccpMinterFloor(operations), before), before + incomingValue - step),
        RESERVE_MODE_AT_MOST,
    );
}

/// Quote of a minter step worth `step` for get methods, when `operations` are
/// open after it: the step, the floor deficit at the stored balance, room for
/// `SCCP_QUOTE_OPERATIONS` more, and the storage grace.
fun sccpMinterQuote(step: coins, operations: int): coins {
    val deficit = sccpMinterFloorDeficit(
        contract.getOriginalBalance(),
        operations + SCCP_QUOTE_OPERATIONS,
    );
    return step + deficit + sccpMinterStorageGrace();
}
