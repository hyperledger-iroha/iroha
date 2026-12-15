package org.hyperledger.iroha.sdk.client

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.AccountIdBytes
import org.hyperledger.iroha.sdk.core.model.NetworkId

/** Pure JVM conformance against the same inputs consumed by the other SDKs. */
class PaymentQrV1Test {
    private fun vectors(path: String) = generateSequence(File(".").canonicalFile) { it.parentFile }
        .map { File(it, path) }
        .first(File::isFile).let { JsonParser.parse(it.readText()) as Map<*, *> }

    private val fixture = vectors("fixtures/sdk/payment_qr_v1.json")
    private val network = NetworkId.parse(fixture["networkId"] as String)
    private val chain = (fixture["chainDiscriminant"] as Number).toInt()
    private val recipient = fixture["accountId"] as String
    private val asset = "53SSUt68Qn5PdKMMrViDK57X6DG2"

    @Test
    fun sharedRequestsEncodeAndDecodeExactly() {
        val valid = fixture["valid"] as List<*>
        assertTrue(valid.isNotEmpty())
        for (entry in valid) {
            val vector = entry as Map<*, *>
            val fields = vector["fields"] as Map<*, *>
            val digits = vector["digits"] as String
            val name = vector["name"] as String
            val encoded = PaymentQrV1.encode(
                network, chain, recipient, fields["amount"] as String?,
                fields["assetDefinitionId"] as String?, fields["description"] as String?,
            )
            assertEquals(digits, encoded, name)
            val request = PaymentQrV1.decode(digits, network, chain)
            assertEquals(network, request.networkId, name)
            assertEquals(recipient, request.accountId, name)
            assertEquals(fields["amount"], request.amount, name)
            assertEquals(fields["assetDefinitionId"], request.assetDefinitionId, name)
            assertEquals(fields["description"], request.description, name)
        }
    }

    @Test
    fun refusesEveryInvalidSharedRequest() {
        val invalid = fixture["invalid"] as List<*>
        assertTrue(invalid.isNotEmpty())
        for (entry in invalid) {
            val vector = entry as Map<*, *>
            assertFailsWith<IllegalArgumentException>(vector["name"] as String) {
                PaymentQrV1.decode(vector["digits"] as String, network, chain)
            }
        }
    }

    @Test
    fun configuredNetworkAndCanonicalAddressAreRequired() {
        val digits = PaymentQrV1.encode(network, chain, recipient, description = "Coffee")
        val other = NetworkId.fromBytes(network.bytes().apply { this[0]++ })
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.decode(digits, other, chain) }
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.decode(digits, network, 65536) }
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.decode(recipient, network, chain) }
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, 753, recipient, description = "Coffee") }
        for (bad in listOf(" $recipient", recipient + "@domain", recipient.dropLast(1))) {
            assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, chain, bad, description = "Coffee") }
        }
    }

    @Test
    fun allAccountClassesAndSentinelsUseTheSameFixedIdWidth() {
        val accounts = vectors("fixtures/account/id_commitment_vectors.json")["positive"] as List<*>
        assertTrue(accounts.isNotEmpty())
        for (entry in accounts) {
            val id = AccountIdBytes.fromCanonicalHex((entry as Map<*, *>)["canonical_hex"] as String)
            val canonicalDigits = PaymentQrV1.encode(network, chain, id.toI105(chain), assetDefinitionId = asset)
            for (prefix in listOf(0, 1, 369, 753, 65535)) {
                val address = id.toI105(prefix)
                val digits = PaymentQrV1.encode(network, prefix, address, assetDefinitionId = asset)
                assertEquals(canonicalDigits, digits)
                assertEquals(address, PaymentQrV1.decode(digits, network, prefix).accountId)
            }
        }
    }

    @Test
    fun refusesInvalidInputsBeforeRendering() {
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, chain, recipient) }
        assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, chain, recipient, "1", description = "A") }
        for (amount in listOf("12.50", "0", "-1", "01", "1e2", "1".repeat(155))) {
            assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, chain, recipient, amount, asset) }
        }
        for (badAsset in listOf(" $asset", asset + "#" + recipient, asset.dropLast(1))) {
            assertFailsWith<IllegalArgumentException> {
                PaymentQrV1.encode(network, chain, recipient, assetDefinitionId = badAsset)
            }
        }
        val badDescriptions = listOf(
            "", "\uD800", "\uDC00", "🍣".repeat(33), "\t", "\u0085", "\u061C", "\u200F", "\u202E", "\u2066",
        )
        for (bad in badDescriptions) {
            assertFailsWith<IllegalArgumentException> { PaymentQrV1.encode(network, chain, recipient, description = bad) }
        }
        assertFailsWith<IllegalArgumentException> {
            PaymentQrV1.encode(network, chain, recipient, "1".repeat(154), asset, "\"".repeat(128))
        }
    }
}
