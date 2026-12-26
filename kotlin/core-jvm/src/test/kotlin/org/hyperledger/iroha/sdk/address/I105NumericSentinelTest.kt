package org.hyperledger.iroha.sdk.address

import java.io.File
import org.hyperledger.iroha.sdk.client.JsonParser
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/**
 * An I105 literal's sentinel is read as Rust reads it (`account/address/decode.rs`
 * `decode_i105_literal_with_embedded_discriminant`). The payload alphabet starts with the digits
 * 1 to 9, so `n52…` may be chain 5 with a payload that starts with `2`: every canonical reading of
 * one to five digits is decoded, parsed and re-encoded, and exactly one may spell the literal.
 */
class I105NumericSentinelTest {
    @Test
    fun numericSentinelBeforeAPayloadThatStartsWithADigit() {
        val address = AccountAddress.fromCanonicalBytes(vectorId("V7"))
        for (discriminant in DISCRIMINANTS) {
            val literal = address.toI105(discriminant)
            val sentinel = "n$discriminant"
            assertTrue(literal.startsWith(sentinel))
            assertTrue(literal[sentinel.length] in '1'..'9', "the payload must start with a digit symbol: $literal")

            assertContentEquals(address.canonicalBytes, AccountAddress.fromI105(literal, null).canonicalBytes)
            assertContentEquals(address.canonicalBytes, AccountAddress.fromI105(literal, discriminant).canonicalBytes)
            assertContentEquals(address.canonicalBytes, AccountAddress.parseEncoded(literal, discriminant).canonicalBytes)
            assertEquals(discriminant, AccountAddress.detectI105Discriminant(literal))
            assertEquals(literal, requireCanonicalI105Address(literal, "accountId"))

            // The chain a greedy reading of the sentinel digits would report.
            val greedy = literal.substring(1, sentinel.length + 1).toInt()
            val error = assertFailsWith<AccountAddressException> { AccountAddress.fromI105(literal, greedy) }
            assertEquals(AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX, error.code)
            assertTrue(error.message!!.endsWith("found $discriminant"), error.message)
        }
    }

    @Test
    fun literalWithTwoChecksumReadingsIsReadUnderTheOneThatParses() {
        // Under n4 the payload decodes to 0x00 followed by this account and its checksum matches;
        // the header byte 0x00 does not parse, so Rust reads chain 41.
        val account = hex(TWO_READING_ID_HEX)
        val decoded = AccountAddress.fromI105(TWO_READING_LITERAL, null)
        assertContentEquals(account, decoded.canonicalBytes)
        assertEquals(TWO_READING_LITERAL, decoded.toI105(41))
        assertEquals(41, AccountAddress.detectI105Discriminant(TWO_READING_LITERAL))
        val error = assertFailsWith<AccountAddressException> { AccountAddress.fromI105(TWO_READING_LITERAL, 4) }
        assertEquals(AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX, error.code)
    }

    @Test
    fun sentinelThatIsNotCanonicalIsRefused() {
        val address = AccountAddress.fromCanonicalBytes(vectorId("V2"))
        val payload = address.toI105(5).substring(2)
        for (sentinel in listOf("n05", "n0", "n753", "n369", "n65536", "n123456", "x", "")) {
            val literal = sentinel + payload
            assertFailsWith<AccountAddressException>(literal) { AccountAddress.fromI105(literal, null) }
            assertEquals(null, AccountAddress.detectI105Discriminant(literal), literal)
        }
    }

    @Test
    fun everyRustAddressVectorKeepsItsChain() {
        val fixture = loadJson("fixtures/account/address_vectors.json")
        val cases = ((fixture["cases"] as Map<*, *>)["positive"] as List<*>).map { it as Map<*, *> }
        assertTrue(cases.isNotEmpty())
        for (vector in cases) {
            val encodings = vector["encodings"] as Map<*, *>
            val i105 = encodings["i105"] as Map<*, *>
            val literal = i105["string"] as String
            val prefix = (i105["prefix"] as Number).toInt()
            assertEquals(prefix, AccountAddress.detectI105Discriminant(literal), literal)
            val address = AccountAddress.fromI105(literal, prefix)
            assertEquals("0x" + (encodings["canonical_hex"] as String).removePrefix("0x"), address.canonicalHex())
        }
    }

    private fun vectorId(caseId: String): ByteArray {
        val fixture = loadJson("fixtures/account/id_commitment_vectors.json")
        val vector = (fixture["positive"] as List<*>).map { it as Map<*, *> }.single { it["case_id"] == caseId }
        return hex(vector["id_hex"] as String)
    }

    private fun loadJson(path: String): Map<*, *> {
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, path) }.first(File::isFile)
        return JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>
    }

    private fun hex(text: String): ByteArray {
        val digits = text.removePrefix("0x")
        return ByteArray(digits.length / 2) { digits.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
    }

    private companion object {
        val DISCRIMINANTS = listOf(5, 42, 421, 4242)

        // A synthetic ID with the same Bech32m checksum as its zero-prefixed bytes.
        const val TWO_READING_ID_HEX = "0404f518be6bbb69a8173171d36cff3b973785a39493868465ea03853a92cc25f79e05fcef4484e50d9dbff09b1058fcba10"
        const val TWO_READING_LITERAL = "n41QﾒﾄkﾖsﾑvmｦｾC8ﾓﾕfｵ13CｷAﾏEJeﾕvN2rｹ6rjyﾀﾆヰfｴQｱJﾌ3RVVｹVejsVejzxPXS4WB"
    }
}
