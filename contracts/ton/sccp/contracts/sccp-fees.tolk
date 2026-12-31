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
// `value ≥ step + max(0, MINTER_FLOOR − stored)`, where `stored` is the
// balance the minter had when the transaction started, before its storage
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

/// 100 years (§5.3.5 minter and bucket floors: bridge custody).
const SCCP_FLOOR_SECONDS = 3153600000
/// 5 years: TEP-74 reference wallet minimum storage (§5.3.5 wallet floor).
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
// with distinct immutable tails. Native fixtures measure its full DAG and
// require at most 5% headroom. Capacity admission before dispatch makes this
// an enforceable storage bound. Rust TON_MINTER_STATE_BITS / CELLS must match.
const SCCP_MINTER_STATE_BITS = 790000
const SCCP_MINTER_STATE_CELLS = 2380

// StateInit sizes attached to deployments (code + data + root), upper bounds.
// They are also the account state of a bucket or wallet that holds no receipt.
const SCCP_BUCKET_STATE_INIT_BITS = 10400
const SCCP_BUCKET_STATE_INIT_CELLS = 28
const SCCP_WALLET_STATE_INIT_BITS = 13400
const SCCP_WALLET_STATE_INIT_CELLS = 40

// What one recovery receipt adds to the state of the bucket or wallet that
// holds it, upper bounds for every number of receipts and every key: `n` rows
// are `n` leaves and `n − 1` forks. A leaf stores the 66-bit receipt. The edge
// labels hold at most the `n` keys of 72 bits less the two bits that each fork
// spells, and each of the `2n − 1` edges spends at most 9 bits on its label's
// form and length: 66n + 72n − 2(n − 1) + 9(2n − 1) < 154n.
const SCCP_RECEIPT_BITS = 154
const SCCP_RECEIPT_CELLS = 2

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

/// `BUCKET_FLOOR`: 100 years of the storage of a bucket that holds `receipts`
/// recovery receipts, at current prices. A receipt is held for a few blocks,
/// so a bucket reserves for the ones it holds, not for its capacity.
fun sccpBucketFloor(receipts: int): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_FLOOR_SECONDS,
        SCCP_BUCKET_STATE_INIT_BITS + receipts * SCCP_RECEIPT_BITS,
        SCCP_BUCKET_STATE_INIT_CELLS + receipts * SCCP_RECEIPT_CELLS,
    );
}

/// `MINTER_FLOOR`: 100 years of the minter's maximal storage at current prices.
fun sccpMinterFloor(): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_FLOOR_SECONDS,
        SCCP_MINTER_STATE_BITS,
        SCCP_MINTER_STATE_CELLS,
    );
}

/// `WALLET_FLOOR`: five years (TEP-74 reference) of the storage of a wallet
/// that holds `receipts` recovery receipts, at current prices. A mint and a
/// transfer leave a new wallet the same reserve. A wallet that is ever deleted
/// for rent cannot cause a second mint: the minter never repeats a mint whose
/// receipt is absent (`handleRecoveryAck`).
fun sccpWalletFloor(receipts: int): coins {
    return calculateStorageFee(
        SCCP_WORKCHAIN,
        SCCP_WALLET_MIN_STORAGE_SECONDS,
        SCCP_WALLET_STATE_INIT_BITS + receipts * SCCP_RECEIPT_BITS,
        SCCP_WALLET_STATE_INIT_CELLS + receipts * SCCP_RECEIPT_CELLS,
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
/// with the activation's receipt.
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
/// with this receipt. A bucket that already holds receipts was funded for them
/// by their own dispatches, so the line covers any number in flight.
fun sccpConsumeRoundTrip(): coins {
    return sccpRecoveryRoundTrip() + sccpForwardFee(SCCP_MSG_CONSUME_BITS, SCCP_MSG_CONSUME_CELLS) +
        sccpGasFee(SCCP_GAS_RECOVERY) +
        sccpBucketFloor(1) +
        sccpForwardFee(SCCP_MSG_CONSUME_BITS, SCCP_MSG_CONSUME_CELLS);
}

/// Everything after the minter's entry step of a mint whose bucket is active:
/// the consume, the wallet mint with a new wallet and its floor, the
/// `sccp_finalized` event and the excess return.
fun sccpMintDeliveryValue(): coins {
    return sccpConsumeRoundTrip() + sccpGasFee(SCCP_GAS_RECOVERY) + sccpEventForwardFee() +
        sccpForwardFee(
            SCCP_MSG_INTERNAL_TRANSFER_BITS + SCCP_WALLET_STATE_INIT_BITS,
            SCCP_MSG_INTERNAL_TRANSFER_CELLS + SCCP_WALLET_STATE_INIT_CELLS,
        ) +
        sccpGasFee(SCCP_GAS_WALLET_RECEIVE) +
        sccpWalletFloor(1) +
        sccpRecoveryRoundTrip() +
        sccpExcessForwardFee();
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
        sccpMintDeliveryValue() +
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

/// Step value of `sccp_retry` for an operation with `activations` bucket
/// activations left, itself included ([sccpActivationsLeft]). A retry can
/// finish its receipt handshake and then run every later stage of its chain:
/// the remaining activations, the consume and the wallet mint. A mint is the
/// costliest end of a chain, so its delivery bounds a void and a range too.
fun sccpRetryRequiredValue(activations: int): coins {
    return sccpGasFee(SCCP_GAS_MINTER_RETRY) + sccpMintDeliveryValue() +
        activations * sccpBucketActivationCost();
}

/// Bucket activations left in the chain of `operation`, itself included. Only
/// one activation chain exists at a time, and `deployedBuckets` already counts
/// its last bucket (`requireActiveOrNewBucket`). Every other stage has none.
@pure
fun sccpActivationsLeft(operation: RecoveryOperation, deployedBuckets: int): int {
    return operation.stage == SCCP_RECOVERY_ACTIVATE ? deployedBuckets - operation.nonce : 0;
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
        sccpWalletFloor(0);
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
/// `stored`.
fun sccpMinterFloorDeficit(stored: coins): coins {
    val floor = sccpMinterFloor();
    return stored >= floor ? 0 : floor - stored;
}

/// The minter's balance when this transaction started, before its storage
/// phase: the balance a get method sees, so entry checks and quotes agree.
fun sccpMinterStoredBalance(incomingValue: coins): coins {
    return contract.getOriginalBalance() - incomingValue + contract.getStoragePaidPayment();
}

/// Entry value check of a minter step worth `step` (§5.3.5); it runs before
/// any signature is verified, so an underfunded call fails cheaply.
fun sccpCheckEntryValue(incomingValue: coins, step: coins) {
    assert (
        incomingValue >= step + sccpMinterFloorDeficit(sccpMinterStoredBalance(incomingValue))
    ) throw SccpErrors.NotEnoughValue;
}

/// Entry reserve of the minter: `max(MINTER_FLOOR, before)`, but never more
/// than `before + value − step`, so the step keeps the value it was checked
/// for; storage drift beyond what the caller attached stays a deficit for the
/// next caller.
fun sccpReserveMinterFloor(incomingValue: coins, step: coins) {
    val before = contract.getOriginalBalance() - incomingValue;
    reserveGramsOnBalance(
        min(max(sccpMinterFloor(), before), before + incomingValue - step),
        RESERVE_MODE_AT_MOST,
    );
}

/// Quote of a minter step worth `step` for get methods: the step, the floor
/// deficit at the stored balance and the storage grace.
fun sccpMinterQuote(step: coins): coins {
    return step + sccpMinterFloorDeficit(contract.getOriginalBalance()) + sccpMinterStorageGrace();
}
