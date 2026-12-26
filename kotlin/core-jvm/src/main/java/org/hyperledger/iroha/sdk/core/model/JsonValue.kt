package org.hyperledger.iroha.sdk.core.model

import java.math.BigDecimal
import java.math.BigInteger
import java.nio.charset.StandardCharsets
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.json.JsonWriter

/** One canonical JSON value suitable for the signed Norito metadata wire. */
class JsonValue private constructor(val canonicalJson: String) {
    override fun equals(other: Any?): Boolean =
        other is JsonValue && canonicalJson == other.canonicalJson

    override fun hashCode(): Int = canonicalJson.hashCode()

    override fun toString(): String = canonicalJson

    companion object {
        /** Encodes a string as one canonical JSON value. */
        @JvmStatic
        fun string(value: String): JsonValue =
            parse(buildString(value.length + 2) { JsonWriter.writeString(value, this) })

        /** Encodes an integer as one canonical JSON value. */
        @JvmStatic
        fun number(value: Long): JsonValue = JsonValue(value.toString())

        /** Encodes a boolean as one canonical JSON value. */
        @JvmStatic
        fun bool(value: Boolean): JsonValue = JsonValue(if (value) "true" else "false")

        /** Returns the canonical JSON null value. */
        @JvmStatic
        fun nullValue(): JsonValue = JsonValue("null")

        /** Parses a JSON document and discards every alternate lexical spelling. */
        @JvmStatic
        fun parse(json: String): JsonValue = JsonValue(CanonicalMetadataJson.canonicalize(json))

        /**
         * Accepts a decoded signed-wire value only when it already uses the canonical spelling.
         *
         * Binary decoding must reject rather than silently rewrite signed bytes.
         */
        internal fun fromCanonicalWire(json: String): JsonValue {
            val canonical = CanonicalMetadataJson.canonicalize(json)
            require(canonical == json) {
                "JsonValue wire payload is valid but not in canonical lexical form"
            }
            return JsonValue(canonical)
        }
    }
}

/** Canonicalizer matching the Norito `Json` value model and compact writer. */
private object CanonicalMetadataJson {
    private const val MAX_JSON_BYTES = 1_048_576
    private val MAX_U64 = BigInteger("18446744073709551615")
    private val MIN_I64 = BigInteger.valueOf(Long.MIN_VALUE)

    fun canonicalize(json: String): String {
        require(json.length <= MAX_JSON_BYTES) {
            "JsonValue exceeds the $MAX_JSON_BYTES-byte UTF-8 limit"
        }
        require(json.toByteArray(StandardCharsets.UTF_8).size <= MAX_JSON_BYTES) {
            "JsonValue exceeds the $MAX_JSON_BYTES-byte UTF-8 limit"
        }
        val parsed = try {
            JsonParser.parse(json)
        } catch (error: IllegalStateException) {
            throw IllegalArgumentException("JsonValue must contain exactly one valid JSON value", error)
        }
        val canonical = buildString { writeValue(this, parsed) }
        require(canonical.toByteArray(StandardCharsets.UTF_8).size <= MAX_JSON_BYTES) {
            "canonical JsonValue exceeds the $MAX_JSON_BYTES-byte UTF-8 limit"
        }
        return canonical
    }

    private fun writeValue(out: StringBuilder, value: Any?) {
        when (value) {
            null -> out.append("null")
            is Boolean -> out.append(if (value) "true" else "false")
            is String -> JsonWriter.writeString(value, out)
            is Long -> out.append(value)
            is BigInteger -> writeBigInteger(out, value)
            is BigDecimal -> out.append(formatFinite(value.toDouble()))
            is Double -> out.append(formatFinite(value))
            is Map<*, *> -> {
                val keys = value.keys.map { key ->
                    require(key is String) { "JSON object keys must be strings" }
                    key
                }.sortedWith(Comparator(::compareUnicodeScalars))
                JsonWriter.writeObject(keys, out) { writeValue(out, value[it]) }
            }
            is List<*> -> JsonWriter.writeArray(value, out) { writeValue(out, it) }
            else -> throw IllegalArgumentException(
                "unsupported parsed JSON value: ${value::class.java.name}",
            )
        }
    }

    private fun writeBigInteger(out: StringBuilder, value: BigInteger) {
        if (
            (value.signum() >= 0 && value <= MAX_U64) ||
            (value.signum() < 0 && value >= MIN_I64)
        ) {
            out.append(value)
            return
        }
        out.append(formatFinite(value.toDouble()))
    }

    /** Formats a parsed JSON float with Norito's finite-f64 Ryu presentation rules. */
    private fun formatFinite(value: Double): String {
        require(value.isFinite()) { "JSON floating-point number is outside the finite f64 range" }
        val bits = java.lang.Double.doubleToRawLongBits(value)
        val negative = bits < 0
        val magnitude = kotlin.math.abs(value)
        if (magnitude == 0.0) return if (negative) "-0.0" else "0.0"
        // Java's historical spelling for the least subnormal is not the
        // shortest Ryu spelling selected by Norito.
        if (magnitude == Double.MIN_VALUE) return if (negative) "-5e-324" else "5e-324"

        val decimal = BigDecimal.valueOf(magnitude).stripTrailingZeros()
        val digits = decimal.unscaledValue().abs().toString()
        val exponent = -decimal.scale()
        val decimalPoint = digits.length + exponent
        val body = when {
            exponent >= 0 && decimalPoint <= 16 ->
                digits + "0".repeat(decimalPoint - digits.length) + ".0"
            decimalPoint > 0 && decimalPoint <= 16 ->
                digits.substring(0, decimalPoint) + "." + digits.substring(decimalPoint)
            decimalPoint > -5 && decimalPoint <= 0 ->
                "0." + "0".repeat(-decimalPoint) + digits
            digits.length == 1 -> digits + exponentSuffix(decimalPoint - 1)
            else -> digits.first() + "." + digits.substring(1) + exponentSuffix(decimalPoint - 1)
        }
        return if (negative) "-$body" else body
    }

    private fun exponentSuffix(exponent: Int): String =
        if (exponent < 0) "e$exponent" else "e+$exponent"

    private fun compareUnicodeScalars(left: String, right: String): Int {
        var leftIndex = 0
        var rightIndex = 0
        while (leftIndex < left.length && rightIndex < right.length) {
            val leftScalar = Character.codePointAt(left, leftIndex)
            val rightScalar = Character.codePointAt(right, rightIndex)
            if (leftScalar != rightScalar) return leftScalar.compareTo(rightScalar)
            leftIndex += Character.charCount(leftScalar)
            rightIndex += Character.charCount(rightScalar)
        }
        return (left.length - leftIndex).compareTo(right.length - rightIndex)
    }
}
