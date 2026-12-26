package org.hyperledger.iroha.sdk.json

import java.math.BigInteger
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.hyperledger.iroha.sdk.client.DaJson
import org.hyperledger.iroha.sdk.client.HttpErrorMessageExtractor
import org.hyperledger.iroha.sdk.client.JsonEncoder
import org.hyperledger.iroha.sdk.core.model.JsonValue
import org.hyperledger.iroha.sdk.sorafs.JsonWriter as GatewayJson

class JsonWriterTest {
    @Test
    fun stringsAndMemberNamesUseTheSameEscapesAcrossWriters() {
        val text = "\u0000\u000B\u001F\b\u000C\n\r\t\"\\/雪🙂"
        val quoted = "\"\\u0000\\u000b\\u001f\\b\\f\\n\\r\\t\\\"\\\\/雪🙂\""
        val value = mapOf(text to listOf(text, null, true))
        val expected = "{$quoted:[$quoted,null,true]}"
        assertEquals(quoted, JsonValue.string(text).canonicalJson)
        assertEquals(expected, Json.parse(expected).toJsonString())
        assertEquals(expected, JsonValue.parse(expected).canonicalJson)
        assertEquals(expected, JsonEncoder.encode(value))
        assertEquals(expected, GatewayJson.encode(value))
        assertEquals(expected, DaJson.encode(value).toString(Charsets.UTF_8))
    }

    @Test
    fun callersRetainTheirOwnOrderingAndValueRules() {
        val input = linkedMapOf("z" to listOf(1, 2), "a" to emptyMap<String, Any>())
        assertEquals("{\"z\":[1,2],\"a\":{}}", GatewayJson.encode(input))
        assertEquals("[1,2]", GatewayJson.encode(linkedSetOf(1, 2)))
        val sorted = "{\"a\":{},\"z\":[1,2]}"
        assertEquals(sorted, JsonEncoder.encode(input))
        assertEquals(sorted, DaJson.encode(input).toString(Charsets.UTF_8))
        val large = BigInteger("18446744073709551615")
        assertEquals("[$large]", DaJson.encode(listOf(large)).toString(Charsets.UTF_8))
        assertFailsWith<IllegalArgumentException> { DaJson.encode(listOf(1.5)) }
        assertFailsWith<IllegalArgumentException> { GatewayJson.encode(intArrayOf(1)) }
        assertFailsWith<IllegalStateException> { JsonEncoder.encode(setOf(1)) }
    }

    @Test
    fun errorsPreferStructuredMessagesThenSortedJsonThenPlainText() {
        fun message(body: String) = HttpErrorMessageExtractor.extractMessage(body.toByteArray())
        assertEquals("try later", message("{\"errors\":[{\"detail\":\" try later \"}]}"))
        assertEquals(
            "{\"a\":[true,null],\"z\":{\"b\":-0.0,\"c\":\"\\u001f\"}}",
            message("""{ "z": {"c":"\u001f","b":-0}, "a": [true,null] }"""),
        )
        assertEquals("bad {", message("  bad {  "))
        assertEquals("x".repeat(512) + "...", message("x".repeat(513)))
    }
}
