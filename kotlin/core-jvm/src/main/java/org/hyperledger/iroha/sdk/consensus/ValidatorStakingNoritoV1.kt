// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.consensus

import java.math.BigDecimal
import java.math.BigInteger
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.address.decodeCompactPublicKeyPayload
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader

/** Typed consumer view of the first-release validator and staking Norito records. */
object ValidatorStakingNoritoV1 {
    private const val FLAGS = NoritoHeader.COMPACT_LEN
    private const val XOR_SCALE = 9L

    /** Immutable raw payload for cryptographic values with a separately defined codec. */
    class Bytes(value: ByteArray) {
        private val value = value.copyOf()

        fun bytes(): ByteArray = value.copyOf()

        override fun equals(other: Any?): Boolean = other is Bytes && value.contentEquals(other.value)

        override fun hashCode(): Int = value.contentHashCode()

        /** Rust treats an all-zero identity as absent. */
        internal val isAbsent: Boolean get() = value.all { it == 0.toByte() }
    }

    /** A decoded record re-encodes its exact typed fields with canonical compact lengths. */
    abstract class Record protected constructor(payload: ByteArray, fieldCount: Int) {
        protected val fields: List<ByteArray> = decodeFields(payload, fieldCount)

        fun encode(): ByteArray = encodeFields(fields)

        protected fun raw(index: Int): Bytes = Bytes(fields[index])

        protected fun fixed(index: Int, size: Int): Bytes {
            val bytes = fields[index]
            require(bytes.size == size) { "fixed Norito field has the wrong size" }
            return Bytes(bytes)
        }

        protected fun u16(index: Int): Int = decodeUInt(fields[index], 16).toInt()

        protected fun u32(index: Int): Long = decodeUInt(fields[index], 32)

        protected fun u64(index: Int): Long = decodeUInt(fields[index], 64)

        protected fun network(index: Int): NetworkId = NetworkId.fromBytes(fixed(index, 32).bytes())

        protected fun <T> vector(index: Int, limit: Int, decode: (ByteArray) -> T): List<T> =
            decodeVector(fields[index], limit, decode)

        protected fun <T> option(index: Int, decode: (ByteArray) -> T): T? =
            decodeOption(fields[index], decode)

        protected fun variant(index: Int): Pair<Long, ByteArray> = decodeVariant(fields[index])
    }

    /** Ordered, single-suite roster under one network-bound signing generation. */
    class ValidatorGeneration private constructor(payload: ByteArray) : Record(payload, 3) {
        val networkId: NetworkId = network(0)
        val generation: Long = u64(1)
        private val validatorValues: List<PeerId> = vector(2, 31, PeerId::decode)
        val validators: List<PeerId> get() = validatorValues.toList()

        init {
            require(fields[0].any { it != 0.toByte() } && validatorValues.size >= 4 &&
                (validatorValues.size - 1) % 3 == 0) {
                "validator generation requires a network and exact 3f + 1 roster"
            }
            val suite = validatorValues.first().algorithm
            val width = when (suite) {
                SigningAlgorithm.BLS_NORMAL -> 48
                SigningAlgorithm.ML_DSA -> 1_952
                else -> throw IllegalArgumentException("unsupported validator suite")
            }
            require(validatorValues.all {
                it.algorithm == suite && it.publicKey.bytes().size == width
            }) { "validator generation requires one voting suite" }
            for (index in 1 until validatorValues.size) {
                require(compareBytes(validatorValues[index - 1].publicKey.bytes(),
                    validatorValues[index].publicKey.bytes()) < 0) {
                    "validator generation keys must be strictly ordered and unique"
                }
            }
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): ValidatorGeneration = ValidatorGeneration(payload)
        }
    }

    /** Installed DKG session and exact public transcript commitment. */
    class InstalledBeacon private constructor(payload: ByteArray) : Record(payload, 2) {
        val sessionId: Bytes = fixed(0, 32)
        val transcriptHash: Bytes = fixed(1, 32)

        companion object {
            fun decode(payload: ByteArray): InstalledBeacon = InstalledBeacon(payload)
        }
    }

    /** Signed policy. Only the installed threshold suite carries a transcript. */
    sealed interface BeaconBinding {
        data object Bootstrap : BeaconBinding
        class Installed(val beacon: InstalledBeacon) : BeaconBinding
        data object PqV1 : BeaconBinding
    }

    /** Authorization of one scheduling epoch under a separately retained generation. */
    class EpochAuthorization private constructor(payload: ByteArray) : Record(payload, 11) {
        val version: Int = u16(0)
        val networkId: NetworkId = network(1)
        val epoch: Long = u64(2)
        val firstHeight: Long = u64(3)
        val lastHeight: Long = u64(4)
        val authorityGeneration: Long = u64(5)
        val authorityId: Bytes = fixed(6, 32)
        val beacon: BeaconBinding
        val previousAuthorizationId: Bytes = fixed(8, 32)
        val transitionId: Bytes = fixed(9, 32)
        val decision: Decision

        init {
            require(firstHeight != 0L && unsigned(lastHeight) >= unsigned(firstHeight)) {
                "invalid epoch authorization interval"
            }
            val binding = variant(7)
            beacon = when (binding.first) {
                0L -> {
                    require(fields[7].size == 4) { "bootstrap beacon must be a unit variant" }
                    BeaconBinding.Bootstrap
                }
                1L -> BeaconBinding.Installed(InstalledBeacon.decode(binding.second))
                2L -> {
                    require(fields[7].size == 4) { "PQ beacon must be a unit variant" }
                    BeaconBinding.PqV1
                }
                else -> throw IllegalArgumentException("unknown beacon epoch binding")
            }
            val disposition = variant(10)
            require(fields[10].size == 4) { "epoch decision must be a unit variant" }
            decision = Decision.entries.firstOrNull { it.tag == disposition.first }
                ?: throw IllegalArgumentException("unknown epoch decision")
            require(version == 1 || (version == 2 && unsigned(epoch) >= BigInteger.valueOf(3) &&
                decision == Decision.ACTIVATE && beacon is BeaconBinding.Installed)) {
                "invalid voting upgrade"
            }
            require(when (val policy = beacon) {
                BeaconBinding.Bootstrap -> decision == Decision.GENESIS
                is BeaconBinding.Installed -> decision != Decision.GENESIS &&
                    !policy.beacon.sessionId.isAbsent && !policy.beacon.transcriptHash.isAbsent
                BeaconBinding.PqV1 -> true
            }) { "incompatible beacon decision" }
            require(!authorityId.isAbsent) { "epoch authorization names no authority" }
            require(if (decision == Decision.GENESIS) {
                epoch == 0L && authorityGeneration == 0L && firstHeight == 1L &&
                    previousAuthorizationId.isAbsent && transitionId.isAbsent
            } else {
                // Only plain retention names no frozen attempt.
                epoch != 0L && firstHeight != 1L && !previousAuthorizationId.isAbsent &&
                    transitionId.isAbsent == (decision == Decision.RETAIN)
            }) { "epoch authorization contradicts its decision" }
        }

        enum class Decision(val tag: Long) {
            GENESIS(0), ACTIVATE(1), RETAIN(2), RETAIN_AND_CANCEL(3),
        }

        companion object {
            fun decode(payload: ByteArray): EpochAuthorization = EpochAuthorization(payload)
        }
    }

    /** Frozen attempt, generation and the three exclusive DKG cutoffs. */
    class DkgSession private constructor(payload: ByteArray) : Record(payload, 12) {
        val version: Int = u16(0)
        val networkId: NetworkId = network(1)
        val sessionId: Bytes = fixed(2, 32)
        val attemptId: Bytes = fixed(3, 32)
        val authorityGeneration: Long = u64(4)
        val rosterHash: Bytes = fixed(5, 32)
        val committeeSize: Int = u16(6)
        val threshold: Int = u16(7)
        val startHeight: Long = u64(8)
        val commitmentsEndHeight: Long = u64(9)
        val deliveriesEndHeight: Long = u64(10)
        val acceptancesEndHeight: Long = u64(11)

        init {
            require(version == 1 && committeeSize in 4..31 && (committeeSize - 1) % 3 == 0) {
                "invalid DKG committee geometry"
            }
            require(threshold == (committeeSize - 1) / 3 + 1) { "invalid DKG threshold" }
            require(startHeight != 0L && unsigned(startHeight) < unsigned(commitmentsEndHeight) &&
                unsigned(commitmentsEndHeight) < unsigned(deliveriesEndHeight) &&
                unsigned(deliveriesEndHeight) < unsigned(acceptancesEndHeight)) {
                "invalid DKG cutoffs"
            }
        }

        companion object {
            fun decode(payload: ByteArray): DkgSession = DkgSession(payload)
        }
    }

    /** Attempt-bound hybrid encryption key signed by its exact recipient seat. */
    class DkgRecipientKey private constructor(payload: ByteArray) : Record(payload, 5) {
        val recipientIndex: Int = u16(0)
        val validator: Bytes = raw(1)
        val x25519PublicKey: Bytes = fixed(2, 32)
        val mlkem768PublicKey: Bytes = decodeByteVector(fields[3])
        val signature: Bytes = decodeSignature(fields[4], expectedBytes = 96)

        init {
            require(PeerId.decode(fields[1]).algorithm == SigningAlgorithm.BLS_NORMAL) {
                "DKG recipient requires a BLS-normal validator"
            }
        }

        companion object {
            fun decode(payload: ByteArray): DkgRecipientKey = DkgRecipientKey(payload)
        }
    }

    /** Dealer-signed ciphertext for one private contribution. */
    class DkgEncryptedShare private constructor(payload: ByteArray) : Record(payload, 9) {
        val dealerIndex: Int = u16(0)
        val recipientIndex: Int = u16(1)
        val dealerCommitmentHash: Bytes = fixed(2, 32)
        val recipientKeyHash: Bytes = fixed(3, 32)
        val deliveryHeight: Long = u64(4)
        val ephemeralX25519PublicKey: Bytes = fixed(5, 32)
        val mlkem768Ciphertext: Bytes = decodeByteVector(fields[6])
        val encryptedShare: Bytes = decodeByteVector(fields[7])
        val signature: Bytes = decodeSignature(fields[8], expectedBytes = 96)

        companion object {
            fun decode(payload: ByteArray): DkgEncryptedShare = DkgEncryptedShare(payload)
        }
    }

    /** Recipient-signed acknowledgement of an exact encrypted edge. */
    class DkgShareAcceptance private constructor(payload: ByteArray) : Record(payload, 6) {
        val dealerIndex: Int = u16(0)
        val recipientIndex: Int = u16(1)
        val dealerCommitmentHash: Bytes = fixed(2, 32)
        val encryptedShareHash: Bytes = fixed(3, 32)
        val acceptedHeight: Long = u64(4)
        val signature: Bytes = decodeSignature(fields[5], expectedBytes = 96)

        companion object {
            fun decode(payload: ByteArray): DkgShareAcceptance = DkgShareAcceptance(payload)
        }
    }

    /** Signed public dealer commitment and knowledge proof. */
    class DkgDealerCommitment private constructor(payload: ByteArray) : Record(payload, 4) {
        val dealerIndex: Int = u16(0)
        private val coefficientValues: List<Bytes> = vector(1, 32) { bytes ->
            decodeFixedByteArray(bytes, 96)
        }
        val coefficientCommitments: List<Bytes> get() = coefficientValues.toList()
        val constantTermProof: DkgConstantProof = DkgConstantProof.decode(fields[2])
        val signature: Bytes = decodeSignature(fields[3], expectedBytes = 96)

        companion object {
            fun decode(payload: ByteArray): DkgDealerCommitment = DkgDealerCommitment(payload)
        }
    }

    /** Exact canonical widths of the dealer's constant-term knowledge proof. */
    class DkgConstantProof private constructor(payload: ByteArray) : Record(payload, 2) {
        val commitment: Bytes = fixed(0, 96)
        val response: Bytes = fixed(1, 32)

        companion object {
            fun decode(payload: ByteArray): DkgConstantProof = DkgConstantProof(payload)
        }
    }

    /** Complete signed public all-edge ceremony transcript. */
    class DkgTranscript private constructor(payload: ByteArray) : Record(payload, 10) {
        val session: DkgSession = DkgSession.decode(fields[0])
        val generatorH: Bytes = fixed(1, 96)
        val generatorV: Bytes = fixed(2, 96)
        private val dealerValues: List<DkgDealerCommitment> =
            vector(3, 31, DkgDealerCommitment::decode)
        val dealerCommitments: List<DkgDealerCommitment> get() = dealerValues.toList()
        private val recipientValues: List<DkgRecipientKey> = vector(4, 31, DkgRecipientKey::decode)
        val recipientKeys: List<DkgRecipientKey> get() = recipientValues.toList()
        private val encryptedValues: List<DkgEncryptedShare> = vector(5, 31 * 31, DkgEncryptedShare::decode)
        val encryptedShares: List<DkgEncryptedShare> get() = encryptedValues.toList()
        private val acceptanceValues: List<DkgShareAcceptance> =
            vector(6, 31 * 31, DkgShareAcceptance::decode)
        val shareAcceptances: List<DkgShareAcceptance> get() = acceptanceValues.toList()
        private val qualifiedValues: List<Int> = vector(7, 31) { decodeUInt(it, 16).toInt() }
        val qualifiedDealers: List<Int> get() = qualifiedValues.toList()
        val eventHash: Bytes = fixed(8, 32)
        val finalizedAtHeight: Long = u64(9)

        companion object {
            fun decode(payload: ByteArray): DkgTranscript = DkgTranscript(payload)
        }
    }

    /** Frozen monetary and scheduling eligibility; network authority is checked by finality. */
    class ElectionPolicy private constructor(payload: ByteArray) : Record(payload, 7) {
        val xorAssetDefinitionId: Bytes = decodeFixedByteArray(fields[0], 16)
        val assetScope: AssetScope
        val assetScale: Long = u32(2)
        val minSelfBond: Quantity = Quantity.decode(fields[3])
        val minNominationBond: Quantity = Quantity.decode(fields[4])
        val maxValidators: Long = u32(5)
        /** Unsigned u64 bits, as with the other Norito height fields. */
        val epochLengthBlocks: Long = u64(6)

        init {
            require(fields[1].contentEquals(byteArrayOf(0, 0, 0, 0))) {
                "validator election custody requires the Global asset scope"
            }
            assetScope = AssetScope.GLOBAL
            val definition = xorAssetDefinitionId.bytes()
            require((definition[6].toInt() and 0xf0) == 0x40 &&
                (definition[8].toInt() and 0xc0) == 0x80 &&
                !definition.contentEquals(RETIRED_SYNTHETIC_XOR)) {
                "invalid or retired synthetic XOR asset definition"
            }
            require(assetScale == XOR_SCALE && minSelfBond.mantissa.signum() > 0 &&
                minNominationBond.mantissa.signum() > 0 &&
                minSelfBond.scale <= assetScale && minNominationBond.scale <= assetScale &&
                maxValidators in 4L..31L && (maxValidators - 1) % 3 == 0L &&
                unsigned(epochLengthBlocks) >= BigInteger.valueOf(3)) {
                "invalid frozen validator election policy"
            }
        }

        enum class AssetScope { GLOBAL }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): ElectionPolicy = ElectionPolicy(payload)
        }
    }

    /** Original voting key and possession proof. The native verifier authenticates these bytes. */
    class CommitteeMember private constructor(payload: ByteArray) : Record(payload, 2) {
        val validator: Bytes = raw(0)
        val algorithm: SigningAlgorithm
        val publicKey: Bytes
        val proofOfPossession: Bytes = decodeByteVector(fields[1])

        init {
            // PeerId wraps PublicKey's sequence of algorithm byte followed by compressed key.
            val key = decodeVector(decodeFields(fields[0], 1).single(), 1_953) {
                require(it.size == 1) { "non-canonical public-key byte" }
                it.single()
            }
            val proofSize = proofOfPossession.bytes().size
            algorithm = when {
                key.size == 49 && key[0] == 2.toByte() && proofSize == 96 -> SigningAlgorithm.BLS_NORMAL
                key.size == 1_953 && key[0] == 4.toByte() && proofSize == 3_309 -> SigningAlgorithm.ML_DSA
                else -> throw IllegalArgumentException("unsupported committee key or possession proof")
            }
            publicKey = Bytes(key.drop(1).toByteArray())
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): CommitteeMember = CommitteeMember(payload)
        }
    }

    /** Authenticated election inputs for E+2, frozen at the E boundary. */
    class CommitteePreparation private constructor(payload: ByteArray) : Record(payload, 13) {
        val version: Int = u16(0)
        val networkId: NetworkId = network(1)
        val selectionEpoch: Long = u64(2)
        val selectionHeight: Long = u64(3)
        val selectionAnchor: Bytes = fixed(4, 32)
        val targetEpoch: Long = u64(5)
        val firstHeight: Long = u64(6)
        val lastHeight: Long = u64(7)
        val authorityGeneration: Long = u64(8)
        val preparingAuthorizationId: Bytes = fixed(9, 32)
        val electionSeed: Bytes = fixed(10, 32)
        val eligibility: ElectionPolicy = ElectionPolicy.decode(fields[11])
        private val members: List<CommitteeMember> = vector(12, 31, CommitteeMember::decode)
        val committee: List<CommitteeMember> get() = members.toList()

        init {
            val selected = unsigned(selectionEpoch)
            val selection = unsigned(selectionHeight)
            val first = unsigned(firstHeight)
            val last = unsigned(lastHeight)
            val upgrade = version == 2 && selectionEpoch != 0L &&
                members.firstOrNull()?.algorithm == SigningAlgorithm.ML_DSA
            require((version == 1 || upgrade) && fields[1].any { it != 0.toByte() } &&
                selectionAnchor.bytes().any { it != 0.toByte() } && selectionHeight != 0L &&
                authorityGeneration != 0L && selected.add(BigInteger.valueOf(2)) == unsigned(targetEpoch) &&
                first > selection.add(BigInteger.ONE) && last >= first &&
                last.subtract(first).add(BigInteger.ONE) == unsigned(eligibility.epochLengthBlocks) &&
                preparingAuthorizationId.bytes().any { it != 0.toByte() } &&
                electionSeed.bytes().any { it != 0.toByte() }) {
                "invalid frozen committee scheduling or identity"
            }
            require(members.size >= 4 && (members.size - 1) % 3 == 0 &&
                members.size.toLong() <= eligibility.maxValidators) {
                "invalid frozen committee geometry"
            }
            for (index in 1 until members.size) {
                require(members[index].algorithm == members[0].algorithm &&
                    compareBytes(members[index - 1].publicKey.bytes(), members[index].publicKey.bytes()) < 0) {
                    "committee keys must be strictly ordered and unique"
                }
            }
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): CommitteePreparation = CommitteePreparation(payload)
        }
    }

    /** Exact installed beacon transcript prepared for activation. */
    class CommitteeCredentials private constructor(payload: ByteArray) : Record(payload, 1) {
        val beacon: InstalledBeacon = InstalledBeacon.decode(fields[0])

        companion object {
            fun decode(payload: ByteArray): CommitteeCredentials = CommitteeCredentials(payload)
        }
    }

    /** Seat-indexed proof payloads retained until the certified boundary. */
    class SeatReadiness private constructor(payload: ByteArray) : Record(payload, 2) {
        val validatorIndex: Long = u32(0)
        val beaconPossession: Bytes = raw(1)

        companion object {
            fun decode(payload: ByteArray): SeatReadiness = SeatReadiness(payload)
        }
    }

    /** ML-DSA-65 readiness envelope. Only the native verifier authenticates its signature. */
    class PqSeatReadiness private constructor(payload: ByteArray) : Record(payload, 2) {
        val validatorIndex: Long = u32(0)
        val signature: Bytes

        init {
            require(validatorIndex in 0L..30L && fields[1].size == 8 + 3_309) {
                "invalid PQ seat or signature width"
            }
            signature = decodeByteVector(fields[1])
            require(signature.bytes().any { it != 0.toByte() }) { "empty PQ readiness signature" }
        }

        companion object {
            fun decode(payload: ByteArray): PqSeatReadiness = PqSeatReadiness(payload)
        }
    }

    /** Atomic preparation, readiness and certified outcome record. */
    class CommitteeTransition private constructor(payload: ByteArray) : Record(payload, 5) {
        val preparation: CommitteePreparation = CommitteePreparation.decode(fields[0])
        val credentials: CommitteeCredentials? = option(1, CommitteeCredentials::decode)
        private val readinessValues: List<SeatReadiness> = vector(2, 31, SeatReadiness::decode)
        val readiness: List<SeatReadiness> get() = readinessValues.toList()
        private val pqValues: List<PqSeatReadiness> = vector(3, 31, PqSeatReadiness::decode)
        val pqReadiness: List<PqSeatReadiness> get() = pqValues.toList()
        val outcome: EpochAuthorization? = option(4, EpochAuthorization::decode)

        init {
            if (pqValues.isNotEmpty() || outcome?.beacon == BeaconBinding.PqV1) validatePqShape()
        }

        private fun validatePqShape() {
            val members = preparation.committee
            require(credentials == null && readinessValues.isEmpty() && preparation.version == 1 &&
                members.first().algorithm == SigningAlgorithm.ML_DSA) {
                "mixed PQ and threshold readiness"
            }
            pqValues.forEachIndexed { index, seat ->
                require(seat.validatorIndex < members.size &&
                    (index == 0 || pqValues[index - 1].validatorIndex < seat.validatorIndex)) {
                    "invalid PQ seat order or membership"
                }
            }
            val terminal = outcome ?: return
            require(terminal.beacon == BeaconBinding.PqV1 && terminal.networkId == preparation.networkId &&
                terminal.epoch == preparation.targetEpoch && terminal.firstHeight == preparation.firstHeight &&
                terminal.lastHeight == preparation.lastHeight &&
                terminal.previousAuthorizationId == preparation.preparingAuthorizationId) {
                "mismatched PQ outcome"
            }
            require(when (terminal.decision) {
                EpochAuthorization.Decision.ACTIVATE -> pqValues.size == members.size &&
                    terminal.authorityGeneration == preparation.authorityGeneration
                EpochAuthorization.Decision.RETAIN_AND_CANCEL ->
                    terminal.authorityGeneration == preparation.authorityGeneration - 1
                else -> false
            }) { "invalid PQ activation or cancellation" }
        }

        companion object {
            fun decode(payload: ByteArray): CommitteeTransition = CommitteeTransition(payload)
        }
    }

    private fun requireCanonicalAccount(payload: ByteArray) {
        val accountId = AccountIdCodec.decodePayload(payload, FLAGS)
        require(AccountIdCodec.encodePayload(accountId, FLAGS).contentEquals(payload)) {
            "staking account is not canonical"
        }
    }

    /** Exact asset balance bucket, including its data space scope. */
    class AssetId private constructor(payload: ByteArray) : Record(payload, 3) {
        val account: Bytes = raw(0)
        val definition: Bytes = decodeFixedByteArray(fields[1], 16)
        val scopeDataspace: Long?

        init {
            requireCanonicalAccount(fields[0])
            val scope = variant(2)
            scopeDataspace = when (scope.first) {
                0L -> {
                    require(fields[2].size == 4) { "global asset scope must be a unit variant" }
                    null
                }
                // DataSpaceId is a one-field Norito newtype inside the scope variant.
                1L -> decodeUInt(decodeFields(scope.second, 1)[0], 64)
                else -> throw IllegalArgumentException("unknown asset balance scope")
            }
        }

        companion object {
            fun decode(payload: ByteArray): AssetId = AssetId(payload)
        }
    }

    /** Canonical nonnegative fixed-point quantity. */
    class Quantity private constructor(payload: ByteArray) : Record(payload, 2) {
        val mantissa: BigInteger
        val scale: Long = u32(1)

        init {
            val decoder = NoritoDecoder(fields[0], FLAGS)
            val byteCount = decoder.readUInt(32)
            require(byteCount <= 64) { "quantity mantissa exceeds 512 bits" }
            val value = decoder.readBytes(byteCount.toInt())
            require(decoder.remaining() == 0) {
                "quantity mantissa has trailing bytes"
            }
            mantissa = if (value.isEmpty()) BigInteger.ZERO else BigInteger(value.reversedArray())
            val canonical = if (mantissa.signum() == 0) {
                byteArrayOf()
            } else {
                mantissa.toByteArray().reversedArray()
            }
            require(mantissa.signum() >= 0 &&
                canonical.contentEquals(value)) {
                "quantity mantissa is not canonical and nonnegative"
            }
            require(scale <= 28 &&
                (scale == 0L || (mantissa.signum() > 0 && mantissa.mod(BigInteger.TEN) != BigInteger.ZERO))) {
                "quantity has a non-canonical decimal scale"
            }
        }

        companion object {
            fun decode(payload: ByteArray): Quantity = Quantity(payload)
        }
    }

    /** Exact peer identity bound by a bond, using the existing native public-key admission.
     * Possession and retained validator-tenure authority remain native execution checks.
     */
    class PeerId private constructor(payload: ByteArray) : Record(payload, 1) {
        val algorithm: SigningAlgorithm
        val publicKey: Bytes

        init {
            val key = vector(0, 8_259) {
                require(it.size == 1) { "non-canonical peer public-key byte" }
                it.single()
            }.toByteArray()
            require(key.isNotEmpty()) { "peer public key is empty" }
            algorithm = SigningAlgorithm.fromBridgeCode(key[0].toInt() and 0xff)
            val admitted = requireNotNull(decodeCompactPublicKeyPayload(key)) {
                "invalid peer public key"
            }
            publicKey = Bytes(admitted.keyBytes)
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): PeerId = PeerId(payload)
        }
    }

    /** Exact new-validator eligibility boundary. */
    class MonetaryRegistration private constructor(payload: ByteArray) : Record(payload, 1) {
        val activationHeight: Long = u64(0)

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): MonetaryRegistration = MonetaryRegistration(payload)
        }
    }

    /** Exact validator tenure and peer observed by an additional stake operation. */
    class MonetaryBond private constructor(payload: ByteArray) : Record(payload, 2) {
        val activationHeight: Long = u64(0)
        val peerId: PeerId = PeerId.decode(fields[1])

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): MonetaryBond = MonetaryBond(payload)
        }
    }

    /** Exact retained withdrawal request, including Rust Hash's marked 32-byte encoding. */
    class MonetaryUnbond private constructor(payload: ByteArray) : Record(payload, 2) {
        val activationHeight: Long = u64(0)
        val requestHash: Bytes = fixed(1, 32)

        init {
            require(requestHash.bytes()[31].toInt() and 1 == 1) {
                "withdrawal request hash lacks the Iroha marker"
            }
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): MonetaryUnbond = MonetaryUnbond(payload)
        }
    }

    /** Exact tenure and complete eligible custody exposure before a privileged slash. */
    class MonetarySlash private constructor(payload: ByteArray) : Record(payload, 2) {
        val activationHeight: Long = u64(0)
        val slashableExposure: Quantity = Quantity.decode(fields[1])

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): MonetarySlash = MonetarySlash(payload)
        }
    }

    /** Signed operation-specific staking precondition. Each variant owns its exact Rust layout. */
    sealed class MonetaryPrecondition {
        abstract val activationHeight: Long
        abstract val kind: Kind
        protected abstract val value: Record

        class Registration(val registration: MonetaryRegistration) : MonetaryPrecondition() {
            override val activationHeight: Long get() = registration.activationHeight
            override val kind: Kind get() = Kind.REGISTRATION
            override val value: Record get() = registration
        }
        class Bond(val bond: MonetaryBond) : MonetaryPrecondition() {
            override val activationHeight: Long get() = bond.activationHeight
            override val kind: Kind get() = Kind.BOND
            override val value: Record get() = bond
        }
        class Unbond(val unbond: MonetaryUnbond) : MonetaryPrecondition() {
            override val activationHeight: Long get() = unbond.activationHeight
            override val kind: Kind get() = Kind.UNBOND
            override val value: Record get() = unbond
        }
        class Slash(val slash: MonetarySlash) : MonetaryPrecondition() {
            override val activationHeight: Long get() = slash.activationHeight
            override val kind: Kind get() = Kind.SLASH
            override val value: Record get() = slash
        }

        fun encode(): ByteArray = NoritoEncoder(FLAGS).apply {
            writeUInt(kind.tag, 32)
            val payload = value.encode()
            writeLength(payload.size.toLong(), true)
            writeBytes(payload)
        }.toByteArray()

        enum class Kind(val tag: Long) {
            REGISTRATION(0), BOND(1), UNBOND(2), SLASH(3),
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): MonetaryPrecondition {
                val (tag, value) = decodeVariant(payload)
                val decoded = when (tag) {
                    0L -> Registration(MonetaryRegistration.decode(value))
                    1L -> Bond(MonetaryBond.decode(value))
                    2L -> Unbond(MonetaryUnbond.decode(value))
                    3L -> Slash(MonetarySlash.decode(value))
                    else -> throw IllegalArgumentException("unknown staking monetary precondition")
                }
                require(decoded.encode().contentEquals(payload)) { "non-canonical staking precondition length" }
                return decoded
            }
        }
    }

    /** Signed global XOR transfer with at most nine decimal places and its custody precondition. */
    class MonetaryPlan private constructor(payload: ByteArray) : Record(payload, 6) {
        val networkScope: NetworkId?
        val validUntilHeight: Long = u64(1)
        val sourceAsset: AssetId = AssetId.decode(fields[2])
        val destinationAsset: AssetId = AssetId.decode(fields[3])
        val amount: Quantity = Quantity.decode(fields[4])
        val precondition: MonetaryPrecondition = MonetaryPrecondition.decode(fields[5])

        init {
            val scope = variant(0)
            networkScope = when (scope.first) {
                0L -> {
                    require(fields[0].size == 4) { "genesis monetary scope must be a unit variant" }
                    null
                }
                1L -> NetworkId.fromBytes(scope.second)
                else -> throw IllegalArgumentException("unknown staking monetary scope")
            }
            require(validUntilHeight != 0L && precondition.activationHeight != 0L &&
                amount.mantissa.signum() > 0 && amount.scale <= XOR_SCALE) {
                "invalid staking monetary plan"
            }
            if (precondition is MonetaryPrecondition.Slash) {
                val exposure = precondition.slash.slashableExposure
                require(BigDecimal(exposure.mantissa, exposure.scale.toInt()) >=
                    BigDecimal(amount.mantissa, amount.scale.toInt())) {
                    "slash exceeds retained exposure"
                }
            }
            require(sourceAsset.definition == destinationAsset.definition &&
                sourceAsset.scopeDataspace == null && destinationAsset.scopeDataspace == null) {
                "staking transfer requires global balances of the same asset definition"
            }
        }

        companion object {
            fun decode(payload: ByteArray): MonetaryPlan = MonetaryPlan(payload)
        }
    }

    /** Fee reward payment bound to its custody and the original beneficiary's claim sequence.
     * Native execution authenticates beneficiary ownership and the signing recipient.
     */
    class FeeRewardClaim private constructor(payload: ByteArray) : Record(payload, 7) {
        val lifecycleSeal: Bytes = fixed(0, 32)
        val beneficiaryId: Bytes = raw(1)
        val beneficiaryRevision: Long = u64(2)
        val sourceAsset: AssetId = AssetId.decode(fields[3])
        val destinationAsset: AssetId = AssetId.decode(fields[4])
        val amount: Quantity = Quantity.decode(fields[5])
        val expectedClaimSequence: Long = u64(6)

        init {
            requireCanonicalAccount(fields[1])
            require(lifecycleSeal.bytes().any { it.toInt() != 0 } &&
                amount.mantissa.signum() > 0 && amount.scale <= XOR_SCALE &&
                sourceAsset.scopeDataspace == null && destinationAsset.scopeDataspace == null &&
                sourceAsset.definition == destinationAsset.definition) {
                "invalid fee reward claim custody or amount"
            }
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): FeeRewardClaim = FeeRewardClaim(payload)
        }
    }

    /** Exact authenticated claim for automatically accrued funded validator rewards.
     * Native execution authenticates the signer, beneficiary and custody preconditions.
     */
    class RewardClaimPlan private constructor(payload: ByteArray) : Record(payload, 3) {
        val networkScope: NetworkId?
        val validUntilHeight: Long = u64(1)
        val feeClaim: FeeRewardClaim = FeeRewardClaim.decode(fields[2])

        init {
            val scope = variant(0)
            networkScope = when (scope.first) {
                0L -> {
                    require(fields[0].size == 4) { "genesis monetary scope must be a unit variant" }
                    null
                }
                1L -> NetworkId.fromBytes(scope.second)
                else -> throw IllegalArgumentException("unknown staking monetary scope")
            }
            require(validUntilHeight != 0L) { "reward plan expiry must be positive" }
        }

        companion object {
            @JvmStatic
            fun decode(payload: ByteArray): RewardClaimPlan = RewardClaimPlan(payload)
        }
    }

    /** Validator rebind with mandatory replacement-peer consent. */
    class RebindPeer private constructor(payload: ByteArray) : Record(payload, 4) {
        // LaneId is a one-field Norito newtype around the u32 lane number.
        val laneId: Long = decodeUInt(decodeFields(fields[0], 1)[0], 32)
        val validator: Bytes = raw(1)
        val peerId: Bytes = raw(2)
        val peerSignature: Bytes = decodeSignature(fields[3])

        init {
            requireCanonicalAccount(fields[1])
            PeerId.decode(fields[2])
        }

        companion object {
            fun decode(payload: ByteArray): RebindPeer = RebindPeer(payload)
        }
    }

    // AssetDefinitionId::derive_from_components("nexus.universal", "xor"): rejected identity,
    // never an accepted network XOR default. The authenticated policy supplies the real identity.
    private val RETIRED_SYNTHETIC_XOR = "5ecd1e80ac7d4d18b22772091a73fc13"
        .chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    private fun unsigned(value: Long): BigInteger = BigInteger.valueOf(value).let {
        if (value < 0) it.add(BigInteger.ONE.shiftLeft(64)) else it
    }

    private fun compareBytes(left: ByteArray, right: ByteArray): Int {
        for (index in 0 until minOf(left.size, right.size)) {
            val comparison = (left[index].toInt() and 0xff).compareTo(right[index].toInt() and 0xff)
            if (comparison != 0) return comparison
        }
        return left.size.compareTo(right.size)
    }

    private fun decodeFields(payload: ByteArray, count: Int): List<ByteArray> {
        val decoder = NoritoDecoder(payload, FLAGS)
        val fields = List(count) {
            val length = decoder.readLength(true)
            decoder.readBytes(length.toInt())
        }
        require(decoder.remaining() == 0) { "Norito record contains trailing fields" }
        require(encodeFields(fields).contentEquals(payload)) {
            "Norito record contains non-canonical field lengths"
        }
        return fields
    }

    private fun encodeFields(fields: List<ByteArray>): ByteArray {
        val encoder = NoritoEncoder(FLAGS)
        fields.forEach { field ->
            encoder.writeLength(field.size.toLong(), true)
            encoder.writeBytes(field)
        }
        return encoder.toByteArray()
    }

    private fun decodeUInt(payload: ByteArray, bits: Int): Long {
        val decoder = NoritoDecoder(payload, FLAGS)
        val value = decoder.readUInt(bits)
        require(decoder.remaining() == 0) { "integer field contains trailing bytes" }
        return value
    }

    // Signature and SignatureOf both carry a ConstVec<u8>. Retain the signed field verbatim.
    private fun decodeSignature(payload: ByteArray, expectedBytes: Int? = null): Bytes {
        val decoder = NoritoDecoder(payload, FLAGS)
        val count = decoder.readCount()
        require(count > 0 && count * 2 == decoder.remaining().toLong() &&
            (expectedBytes == null || count == expectedBytes.toLong())) { "invalid staking signature length" }
        var payloadBits = 0
        repeat(count.toInt()) {
            require(decoder.readLength(true) == 1L) { "non-canonical signature byte" }
            payloadBits = payloadBits or decoder.readByte()
        }
        require(payloadBits != 0) { "staking signature payload is all zero" }
        require(decoder.remaining() == 0) { "staking signature contains trailing bytes" }
        return Bytes(payload)
    }

    private fun decodeByteVector(payload: ByteArray): Bytes {
        val decoder = NoritoDecoder(payload, FLAGS)
        val length = decoder.readUInt(64)
        require(length in 0..Int.MAX_VALUE.toLong()) { "byte vector exceeds SDK bound" }
        val value = decoder.readBytes(length.toInt())
        require(decoder.remaining() == 0) { "byte vector contains trailing bytes" }
        return Bytes(value)
    }

    private fun decodeFixedByteArray(payload: ByteArray, count: Int): Bytes {
        val decoder = NoritoDecoder(payload, FLAGS)
        val bytes = ByteArray(count) {
            require(decoder.readLength(true) == 1L) { "non-canonical fixed byte array" }
            decoder.readByte().toByte()
        }
        require(decoder.remaining() == 0) { "fixed byte array contains trailing bytes" }
        return Bytes(bytes)
    }

    private fun <T> decodeVector(
        payload: ByteArray,
        limit: Int,
        decode: (ByteArray) -> T,
    ): List<T> {
        val decoder = NoritoDecoder(payload, FLAGS)
        val count = decoder.readUInt(64)
        require(count in 0..limit.toLong()) { "Norito vector exceeds protocol bound" }
        val values = List(count.toInt()) {
            val length = decoder.readLength(true)
            decode(decoder.readBytes(length.toInt()))
        }
        require(decoder.remaining() == 0) { "Norito vector contains trailing bytes" }
        return values
    }

    private fun <T> decodeOption(payload: ByteArray, decode: (ByteArray) -> T): T? {
        val decoder = NoritoDecoder(payload, FLAGS)
        val tag = decoder.readByte()
        val value = when (tag) {
            0 -> null
            1 -> {
                val length = decoder.readLength(true)
                decode(decoder.readBytes(length.toInt()))
            }
            else -> throw IllegalArgumentException("unknown Norito option tag")
        }
        require(decoder.remaining() == 0) { "Norito option contains trailing bytes" }
        return value
    }

    private fun decodeVariant(payload: ByteArray): Pair<Long, ByteArray> {
        val decoder = NoritoDecoder(payload, FLAGS)
        val tag = decoder.readUInt(32)
        val value = if (decoder.remaining() == 0) {
            byteArrayOf()
        } else {
            val length = decoder.readLength(true)
            decoder.readBytes(length.toInt())
        }
        require(decoder.remaining() == 0) { "Norito variant contains trailing bytes" }
        return tag to value
    }
}
