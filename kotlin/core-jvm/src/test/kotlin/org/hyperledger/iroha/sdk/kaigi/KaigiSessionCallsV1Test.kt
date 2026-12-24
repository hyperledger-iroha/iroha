package org.hyperledger.iroha.sdk.kaigi

import java.io.File
import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.JsonEncoder
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.InstructionBox
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter

/** Typed-call instructions and vouchers over the fixture that every SDK shares. A missing native export fails. */
class KaigiSessionCallsV1Test {
    private val fixture = loadFixture()
    private val network = NetworkId.fromBytes(hex(text(fixture, "network_id")))
    private val callId = KaigiInstructionUtils.CallId(text(fixture, "domain_id"), text(fixture, "call_name"))
    private val call = KaigiCallInstanceV1(network, callId, hex(text(fixture, "instance")))
    private val payer = text(fixture, "payer_id")
    private val voucherPublicKey = hex(text(fixture, "voucher_public_key"))

    @Test
    fun `builders encode the fixture instructions`() {
        val voucher = KaigiUsageVoucherV1.fromFrame(base64(text(fixture, "voucher")))
        val built = voucherKey().use { key ->
            mapOf(
                "setMediaKey" to KaigiSessionCallsV1.setMediaKey(
                    callId, KaigiMediaKeyIdV1.of(text(fixture, "media_public_key")),
                ),
                "withdrawMediaKey" to KaigiSessionCallsV1.withdrawMediaKey(callId),
                "setTariff" to KaigiSessionCallsV1.setTariff(callId, tariff()),
                "fundUsage" to KaigiSessionCallsV1.fundUsage(call, tariff(), key, text(fixture, "deposit")),
                "topUpUsage" to KaigiSessionCallsV1.topUpUsage(call, tariff(), key, text(fixture, "top_up")),
                "claimUsage" to KaigiSessionCallsV1.claimUsage(call, voucher, voucherPublicKey),
                "refundUsage" to KaigiSessionCallsV1.refundUsage(callId, payer),
                "prune" to KaigiSessionCallsV1.prune(callId),
            )
        }
        val cases = list("instructions")
        assertEquals(cases.map { text(it, "name") }, built.keys.toList())
        for (case in cases) {
            val name = text(case, "name")
            val instruction: InstructionBox = built.getValue(name)
            assertEquals(text(case, "wire_id"), instruction.name)
            assertContentEquals(
                base64(text(case, "instruction")), NoritoJavaCodecAdapter.encodeInstructionBox(instruction), name,
            )
        }
    }

    @Test
    fun `media key ids come from the complete public key`() {
        val id = KaigiMediaKeyIdV1.of(text(fixture, "media_public_key"))
        assertContentEquals(hex(text(fixture, "media_key_id")), id.bytes())
        assertEquals(KaigiMediaKeyIdV1(id.bytes()), id)
        for (invalid in listOf("", "not a key", text(fixture, "media_public_key").lowercase())) {
            assertRefused(KaigiProofErrorCodeV1.INVALID_INPUT) { KaigiMediaKeyIdV1.of(invalid) }
        }
        assertFailsWith<IllegalArgumentException> { KaigiMediaKeyIdV1(ByteArray(32)) }
    }

    @Test
    fun `vouchers match the shared digest signature and frame`() {
        val body = body()
        assertContentEquals(base64(text(fixture, "voucher_body")), body.frame())
        assertContentEquals(hex(text(fixture, "voucher_digest")), body.signingDigest())
        val voucher = voucherKey().use { it.sign(body) }
        assertEquals(body, voucher.body)
        assertContentEquals(hex(text(fixture, "voucher_signature")), voucher.signature())
        assertContentEquals(base64(text(fixture, "voucher")), voucher.frame())
        assertEquals(voucher, KaigiUsageVoucherV1.fromFrame(voucher.frame()))
        voucher.verify(voucherPublicKey)
    }

    @Test
    fun `every fixture voucher negative is refused with its code`() {
        val negatives = list("voucher_negatives")
        assertTrue(negatives.size >= 11)
        for (negative in negatives) {
            val code = KaigiProofErrorCodeV1.values().single { it.value.toLong() == negative["code"] }
            assertRefused(code, text(negative, "name")) {
                KaigiUsageVoucherV1.fromFrame(base64(negative["voucher"] as String? ?: text(fixture, "voucher")))
                    .verify((negative["voucher_key"] as String?)?.let(::hex) ?: voucherPublicKey)
            }
        }
        for (negative in list("claim_negatives")) {
            val voucher = KaigiUsageVoucherV1.fromFrame(base64(text(negative, "voucher")))
            voucher.verify(voucherPublicKey)
            assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT, text(negative, "name")) {
                KaigiSessionCallsV1.claimUsage(call, voucher, voucherPublicKey)
            }
        }
        val frame = base64(text(fixture, "voucher"))
        for (size in listOf(0, 39, 40, frame.size - 1)) {
            assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) { KaigiUsageVoucherV1.fromFrame(frame.copyOf(size)) }
        }
    }

    @Test
    fun `claims need the key of the deposit`() {
        val voucher = KaigiUsageVoucherV1.fromFrame(base64(text(fixture, "voucher")))
        KaigiVoucherKeyV1.generate().use { other ->
            assertRefused(KaigiProofErrorCodeV1.PROOF_REJECTED) {
                KaigiSessionCallsV1.claimUsage(call, voucher, other.publicKey())
            }
        }
    }

    @Test
    fun `values that the ledger always refuses are refused locally`() {
        val price = text(fixture, "price_per_minute")
        val window = fixture["claim_window_ms"] as Long
        fun tariff(price: String, window: Long) = KaigiTariffV1(text(fixture, "asset_definition_id"), price, window)
        for (refused in fixture["refused_claim_windows_ms"] as List<*>) {
            assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) { tariff(price, refused as Long) }
        }
        for (refused in fixture["refused_prices"] as List<*>) {
            assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) { tariff(refused as String, window) }
        }
        tariff(price, KaigiTariffV1.CLAIM_WINDOW_MIN_MS)
        tariff(price, KaigiTariffV1.CLAIM_WINDOW_MAX_MS)
        voucherKey().use { key ->
            for (refused in fixture["refused_deposits"] as List<*>) {
                assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) {
                    KaigiSessionCallsV1.fundUsage(call, tariff(), key, refused as String)
                }
            }
            for (refused in fixture["refused_top_ups"] as List<*>) {
                assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) {
                    KaigiSessionCallsV1.topUpUsage(call, tariff(), key, refused as String)
                }
            }
            KaigiSessionCallsV1.fundUsage(call, tariff(), key, price)
        }
        assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT) { KaigiUsageVoucherBodyV1(call, payer, 0, 0) }
        assertFailsWith<IllegalArgumentException> { tariff("0.250", window) }
        assertFailsWith<IllegalArgumentException> { KaigiCallInstanceV1(network, callId, ByteArray(32)) }
    }

    @Test
    fun `voucher keys are owned redacted and cleared`() {
        val key = voucherKey()
        assertContentEquals(voucherPublicKey, key.publicKey())
        assertEquals("KaigiVoucherKeyV1([REDACTED])", key.toString())
        assertContentEquals(hex(text(fixture, "voucher_seed")), key.exportCopy())
        var owned = ByteArray(0)
        key.borrow { owned = it }
        key.close()
        assertContentEquals(ByteArray(32), owned)
        assertFailsWith<IllegalStateException> { key.sign(body()) }
        KaigiVoucherKeyV1.generate().use { first ->
            KaigiVoucherKeyV1.generate().use { second ->
                assertFalse(first.publicKey().contentEquals(second.publicKey()))
            }
        }
        assertRefused(KaigiProofErrorCodeV1.INVALID_INPUT) { KaigiVoucherKeyV1(ByteArray(31)) }
    }

    @Test
    fun `answers of Torii carry what a member needs to pay`() {
        val view = callView()
        assertEquals("active", view.status)
        assertEquals(tariff(), view.tariff)
        assertEquals(call, view.callInstance())
        assertNotEquals(call, KaigiCallInstanceV1(network, callId, hex(text(fixture, "media_key_id"))))
        val paying = participation()
        assertEquals(call, paying.callInstance())
        val answered = child(child(child(fixture, "reads"), "participation"), "deposit")
        val deposit = assertNotNull(paying.deposit)
        assertEquals(fixture["voucher_serial"], deposit.serial)
        assertContentEquals(voucherPublicKey, deposit.voucherPublicKey())
        assertEquals(text(fixture, "deposit"), deposit.funded)
        assertEquals(text(answered, "paid"), deposit.paid)
        assertEquals(answered["claimed_ms"], deposit.claimedMs)
        assertEquals(0L, deposit.meteredMs)
        assertEquals(answered["present_since_ms"], deposit.presentSinceMs)
        assertNull(deposit.departedAtMs)

        val left = answered + mapOf("present_since_ms" to null, "departed_at_ms" to 1_700_000_002_000L)
        val departed = assertNotNull(participation("deposit" to left).deposit)
        assertNull(departed.presentSinceMs)
        assertEquals(1_700_000_002_000L, departed.departedAtMs)
    }

    @Test
    fun `a call without an instance is not a typed call`() {
        val view = callView("instance_hex" to null, "tariff" to null)
        val member = participation("instance_hex" to null, "deposit" to null)
        assertNull(view.tariff)
        assertNull(member.deposit)
        for (read in listOf<() -> KaigiCallInstanceV1>(view::callInstance, member::callInstance)) {
            val refused = assertFailsWith<KaigiProofExceptionV1> { read() }
            assertEquals(KaigiProofErrorCodeV1.INVALID_STATEMENT, refused.code)
            assertEquals("the call is not a typed call", refused.message)
        }
    }

    @Test
    fun `every altered answer of Torii is refused`() {
        val negatives = child(fixture, "reads")["negatives"] as List<*>
        assertEquals(20, negatives.size)
        for (negative in negatives.map { it as Map<*, *> }) {
            val change = text(negative, "field") to negative["value"]
            assertRefused(KaigiProofErrorCodeV1.INVALID_STATEMENT, text(negative, "name")) {
                if (text(negative, "read") == "call") callView(change) else participation(change)
            }
        }
    }

    private fun callView(vararg changes: Pair<String, Any?>) =
        KaigiCallViewV1.of(network, callId, answer("call", changes))

    private fun participation(vararg changes: Pair<String, Any?>) = KaigiParticipationV1.of(
        network, callId, KaigiWirePayloadEncoderV1.account(payer), answer("participation", changes),
    )

    /** The shared answer with some fields changed; a null field is absent. */
    private fun answer(read: String, changes: Array<out Pair<String, Any?>>): String =
        JsonEncoder.encode((child(child(fixture, "reads"), read) + changes).filterValues { it != null })

    private fun tariff() = KaigiTariffV1(
        text(fixture, "asset_definition_id"), text(fixture, "price_per_minute"), fixture["claim_window_ms"] as Long,
    )

    private fun body() = KaigiUsageVoucherBodyV1(
        call, payer, fixture["voucher_serial"] as Long, fixture["voucher_cumulative_ms"] as Long,
    )

    private fun voucherKey() = KaigiVoucherKeyV1(hex(text(fixture, "voucher_seed")))

    private fun assertRefused(code: KaigiProofErrorCodeV1, label: String? = null, action: () -> Any?) {
        val refused = assertFailsWith<KaigiProofExceptionV1>(label) { action() }
        assertEquals(code, refused.code, "$label: ${refused.message}")
        assertFalse(refused.message.isNullOrEmpty(), label)
    }

    private fun list(key: String): List<Map<*, *>> = (fixture[key] as List<*>).map { it as Map<*, *> }
    @Suppress("UNCHECKED_CAST")
    private fun child(holder: Map<*, *>, key: String): Map<String, Any?> =
        requireNotNull(holder[key]) { key } as Map<String, Any?>

    private fun text(holder: Map<*, *>, key: String): String = requireNotNull(holder[key]) { key } as String
    private fun base64(value: String): ByteArray = Base64.getDecoder().decode(value)
    private fun hex(value: String): ByteArray =
        ByteArray(value.length / 2) { value.substring(it * 2, it * 2 + 2).toInt(16).toByte() }

    private fun loadFixture(): Map<*, *> {
        var directory: File? = File(".").canonicalFile
        while (directory != null && !File(directory, FIXTURE).isFile) directory = directory.parentFile
        return JsonParser.parse(File(requireNotNull(directory) { FIXTURE }, FIXTURE).readText()) as Map<*, *>
    }

    private companion object {
        const val FIXTURE = "fixtures/kaigi/session_instructions_v1.json"
    }
}
