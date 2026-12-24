package org.hyperledger.iroha.sdk.kaigi

import java.math.BigInteger
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1

/** Typed access to one JSON object of a Torii answer about a call. [label] names it in refusals. */
internal class KaigiAnswerV1 private constructor(private val label: String, private val fields: Map<*, *>) {
    constructor(label: String, response: String) : this(label, parse(label, response))

    fun optional(name: String): Any? = fields[name]

    fun text(name: String): String = fields[name] as? String ?: throw lacks(name)

    fun flag(name: String): Boolean = fields[name] as? Boolean ?: throw lacks(name)

    /** Whether [name] is the account whose canonical payload is [account]. */
    fun names(name: String, account: ByteArray): Boolean =
        read { KaigiWirePayloadEncoderV1.account(text(name)) }.contentEquals(account)

    fun callId(): KaigiInstructionUtils.CallId {
        val parts = text("call_id").split(':', limit = 2)
        if (parts.size != 2) throw invalidStatement("$label has an invalid call_id")
        return KaigiInstructionUtils.CallId(parts[0], parts[1])
    }

    fun status(): String {
        val status = text("status")
        if (status !in STATUSES) throw invalidStatement("$label has an unknown status")
        return status
    }

    /** The run of the call, which only a typed call has. */
    fun instance(networkId: NetworkId): KaigiCallInstanceV1? {
        if ("instance_hex" !in fields.keys) return null
        return read { KaigiCallInstanceV1(networkId, callId(), hex32("instance_hex")) }
    }

    fun unsigned(name: String, bits: Int): Long {
        val value = when (val number = fields[name]) {
            is Long -> BigInteger.valueOf(number)
            is BigInteger -> number
            else -> throw lacks(name)
        }
        if (value.signum() < 0 || value.bitLength() > bits) throw invalidStatement("$name exceeds $bits bits")
        return value.toLong()
    }

    /** Exactly 64 lower-case hexadecimal digits. */
    fun hex32(name: String): ByteArray {
        val value = text(name)
        if (!HEX_32.matches(value)) throw invalidStatement("$name must be 64 lower-case hex digits")
        return ByteArray(32) { value.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    }

    /** The object [name], if the answer has one. It has exactly the fields [names]. */
    fun child(name: String, vararg names: String): KaigiAnswerV1? {
        if (name !in fields.keys) return null
        val child = fields[name]
        if (child !is Map<*, *> || child.keys != names.toSet()) {
            throw invalidStatement("$name must have exactly the fields ${names.joinToString()}")
        }
        return KaigiAnswerV1(name, child)
    }

    /** Build a value from these fields, reporting an invalid one as an invalid statement. */
    fun <T> read(build: KaigiAnswerV1.() -> T): T = try {
        build()
    } catch (error: IllegalArgumentException) {
        throw invalidStatement("invalid $label: ${error.message}")
    }

    private fun lacks(name: String) = invalidStatement("$label lacks $name")

    private companion object {
        val STATUSES = setOf("active", "expired", "ended")
        val HEX_32 = Regex("[0-9a-f]{64}")

        fun parse(label: String, response: String): Map<*, *> = try {
            JsonParser.parse(response) as? Map<*, *>
        } catch (error: IllegalStateException) {
            null
        } ?: throw invalidStatement("$label is not a JSON object")
    }
}

/** Refuse a call without an instance, which is not a typed call. */
internal fun requireTyped(instance: KaigiCallInstanceV1?): KaigiCallInstanceV1 =
    instance ?: throw invalidStatement("the call is not a typed call")
