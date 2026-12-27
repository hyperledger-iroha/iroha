package org.hyperledger.iroha.sdk.client

import org.hyperledger.iroha.sdk.json.JsonWriter

/** Minimal JSON encoder mirroring the structures parsed by `JsonParser` (sorted keys). */
object JsonEncoder {

    @JvmStatic
    fun encode(value: Any?): String = buildString { write(this, value) }

    private fun write(builder: StringBuilder, value: Any?) {
        when (value) {
            null -> builder.append("null")
            is String -> JsonWriter.writeString(value, builder)
            is Number -> builder.append(value)
            is Boolean -> builder.append(if (value) "true" else "false")
            is Map<*, *> -> {
                val keys = value.keys.map { key ->
                    require(key is String) { "JSON object keys must be strings" }
                    key
                }.sorted()
                JsonWriter.writeObject(keys, builder) { write(builder, value[it]) }
            }
            is List<*> -> JsonWriter.writeArray(value, builder) { write(builder, it) }
            else -> throw IllegalStateException("Unsupported JSON value: ${value::class.java}")
        }
    }
}
