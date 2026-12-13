package org.hyperledger.iroha.sdk.address

import java.io.File
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.Executable
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.WireLayout
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs

/**
 * Pins the bytes the SDK writes for an account id at both of its codecs, the transaction payload
 * authority and the instruction `AccountId` payload, against `specs/account_id_commitment.md`
 * section 2.3: the payload of a `Vec<u8>` holding the 50 ID bytes. The count `0x32` is a
 * little-endian `u64` in both minor-0 layouts and a varint in the dense layout; inside a record
 * the active layout's field prefix comes first (`0x3a` under `COMPACT_LEN`).
 *
 * Accounts are the positive vectors of `fixtures/account/id_commitment_vectors.json`: every
 * account class and the ed25519, secp256k1, ML-DSA-65, ML-DSA-87, SM2 and Aigis curves. The
 * literals are computed in pure JVM code; writing an account needs the native address validator,
 * refusing one does not.
 */
class AccountIdWirePinTest {
    @Test
    fun theWorkedExampleIsTheCountedIdInEveryLayout() {
        val id = hex(V1_ID)
        val account = AccountAddress.fromCanonicalBytes(id)
        assertContentEquals(hex("3200000000000000") + id, AccountIdCodec.encodePayload(account, NoritoHeader.COMPACT_LEN))
        assertContentEquals(hex("3200000000000000") + id, AccountIdCodec.encodePayload(account, 0))
        assertContentEquals(hex("32") + id, AccountIdCodec.encodePayload(account, WireLayout.DENSE.code))
        for (flags in listOf(NoritoHeader.COMPACT_LEN, 0, WireLayout.DENSE.code)) {
            val payload = AccountIdCodec.encodePayload(account, flags)
            assertEquals(account, AccountIdCodec.decodePayload(payload, flags))
        }
        val field = NoritoEncoder(NoritoHeader.COMPACT_LEN)
        val bare = AccountIdCodec.encodePayload(account, NoritoHeader.COMPACT_LEN)
        field.writeLength(bare.size.toLong(), true)
        field.writeBytes(bare)
        assertEquals(59, field.toByteArray().size)
        assertEquals(0x3a, field.toByteArray()[0].toInt())
    }

    @Test
    fun instructionAccountIdPayloadsAreTheCountedIdBytes() {
        for ((name, id) in accounts()) {
            val literal = AccountIdBytes.parse(id).toI105(CHAIN)
            val payload = TransferWirePayloadEncoder.encodeAccountIdPayload(literal)
            assertContentEquals(U64_COUNT + id, payload, name)
            assertEquals(literal, TransferWirePayloadEncoder.decodeAccountIdPayload(payload, CHAIN), name)
        }
    }

    @Test
    fun transactionAuthoritiesAreTheCountedIdBytes() {
        val adapter = NoritoJavaCodecAdapter(CHAIN)
        for ((name, id) in accounts()) {
            val literal = AccountIdBytes.parse(id).toI105(CHAIN)
            val payload = TransactionPayload(
                networkId = NETWORK_ID,
                authority = literal,
                creationTimeMs = 1_000L,
                executable = Executable.instructions(emptyList()),
                timeToLiveMs = 100_000L,
                nonce = 7L,
                feePayment = FeePaymentIntent.authority(emptyList()),
            )
            val encoded = adapter.encodeTransaction(payload)
            // The authority field: its compact field prefix, then the counted ID bytes.
            val field = byteArrayOf(0x3a) + U64_COUNT + id
            assertEquals(1, occurrences(encoded, field), name)
            assertEquals(literal, adapter.decodeTransaction(encoded).authority, name)
        }
    }

    /** Pure JVM: the section 2.3 parser refuses these before any native call. */
    @Test
    fun countsOtherThanFiftyAndRetiredLayoutsAreRefusedWithTheParserError() {
        val id = hex(V1_ID)
        val cases = listOf(
            hex("0000000000000000") to AccountAddressErrorCode.INVALID_LENGTH,
            hex("3100000000000000") + id.copyOf(49) to AccountAddressErrorCode.INVALID_LENGTH,
            hex("3300000000000000") + id + 0 to AccountAddressErrorCode.INVALID_LENGTH,
            hex("3200000000000000") + id.copyOf().also { it[0] = 0x0C } to AccountAddressErrorCode.INVALID_CURVE_BYTE,
            // The retired embedded single-key layout of the same key: header 0x02, normalization 1.
            hex("2400000000000000") + hex("02000120") +
                hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a") to
                AccountAddressErrorCode.INVALID_NORM_VERSION,
        )
        for ((payload, code) in cases) {
            val error = assertFailsWith<IllegalArgumentException> {
                AccountIdCodec.decodePayload(payload, NoritoHeader.COMPACT_LEN)
            }
            assertEquals(code, assertIs<AccountAddressException>(error.cause).code)
        }
        assertFailsWith<IllegalArgumentException> {
            AccountIdCodec.decodePayload(hex("3200000000000000") + id.copyOf(10), NoritoHeader.COMPACT_LEN)
        }
    }

    private fun accounts(): Map<String, ByteArray> {
        val commitments = loadJson("fixtures/account/id_commitment_vectors.json")
        val accounts = LinkedHashMap<String, ByteArray>()
        for (vector in (commitments["positive"] as List<*>).map { it as Map<*, *> }) {
            accounts[vector["case_id"] as String] = hex(vector["id_hex"] as String)
        }
        assertEquals(10, accounts.size, "expected every fixture account: ${accounts.keys}")
        return accounts
    }

    private fun occurrences(haystack: ByteArray, needle: ByteArray): Int =
        (0..haystack.size - needle.size).count { start ->
            needle.indices.all { haystack[start + it] == needle[it] }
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
        const val CHAIN = AccountAddress.DEFAULT_I105_DISCRIMINANT
        const val V1_ID =
            "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10"
        val U64_COUNT = byteArrayOf(0x32, 0, 0, 0, 0, 0, 0, 0)
        val NETWORK_ID: NetworkId = NetworkId.parse(
            "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
        )
    }
}
