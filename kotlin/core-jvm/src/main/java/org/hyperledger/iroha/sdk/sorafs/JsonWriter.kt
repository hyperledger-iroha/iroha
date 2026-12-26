package org.hyperledger.iroha.sdk.sorafs

import org.hyperledger.iroha.sdk.json.JsonWriter.writeArray
import org.hyperledger.iroha.sdk.json.JsonWriter.writeString

/** Minimal JSON writer for the SoraFS helpers. */
internal object JsonWriter {

    @JvmStatic
    fun encode(value: Any?): String = buildString { write(this, value) }

    @JvmStatic
    fun encodeBytes(value: Any?): ByteArray =
        encode(value).toByteArray(Charsets.UTF_8)

    @Suppress("UNCHECKED_CAST")
    private fun write(builder: StringBuilder, value: Any?) {
        when (value) {
            null -> builder.append("null")
            is String -> writeString(value, builder)
            is Number -> builder.append(value)
            is Boolean -> builder.append(if (value) "true" else "false")
            is Map<*, *> -> writeObject(builder, value as Map<String, Any>)
            is Iterable<*> -> writeArray(value, builder) { write(builder, it) }
            else -> {
                if (value.javaClass.isArray) {
                    throw IllegalArgumentException("array values are not supported: ${value.javaClass}")
                }
                throw IllegalArgumentException("Unsupported JSON value: $value")
            }
        }
    }

    private fun writeObject(builder: StringBuilder, map: Map<String, Any>) {
        builder.append('{')
        val iterator = map.entries.iterator()
        while (iterator.hasNext()) {
            val entry = iterator.next()
            writeString(entry.key, builder)
            builder.append(':')
            write(builder, entry.value)
            if (iterator.hasNext()) {
                builder.append(',')
            }
        }
        builder.append('}')
    }
}
