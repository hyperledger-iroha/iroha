package org.hyperledger.iroha.sdk.connect

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.WireLayout

class ConnectEnvelopeCodecTest {
    @Test
    fun closeControlPreservesBothRolesAndRejectsUnknownTags() {
        for (role in listOf(ConnectRole.APP, ConnectRole.WALLET)) {
            val bytes = ConnectEnvelopeCodec.encodeControlCloseEnvelope(1L, role, 200, "Done", false)
            val close = ConnectEnvelopeCodec.decodeEnvelope(bytes).payload as ConnectEnvelopeCodec.ControlClosePayload
            assertEquals(role, close.role)
        }
        val unknown = NoritoDecoder(byteArrayOf(0, 1, 0, 0), WireLayout.FIXED)
        assertFailsWith<IllegalArgumentException> { ROLE_ADAPTER.decode(unknown) }
    }

    @Test
    fun walletSignatureInheritsFieldLengthsAndRejectsTrailingBytes() {
        val bytes = byteArrayOf(42)
        val value = WalletSignature(7, bytes)
        bytes[0] = 0
        val encoder = NoritoEncoder(WireLayout.COMPACT)
        WalletSignature.Adapter.encode(encoder, value)
        val expected = byteArrayOf(4, 7, 0, 0, 0, 10, 1, 0, 0, 0, 0, 0, 0, 0, 1, 42)
        assertContentEquals(expected, encoder.toByteArray())
        val decoded = WalletSignature.Adapter.decode(NoritoDecoder(expected, WireLayout.COMPACT))
        assertEquals(7, decoded.algorithm)
        assertContentEquals(byteArrayOf(42), decoded.signature())

        val badLength = byteArrayOf(5, 7, 0, 0, 0, 0)
        val error = assertFailsWith<IllegalArgumentException> {
            WalletSignature.Adapter.decode(NoritoDecoder(badLength, WireLayout.COMPACT))
        }
        assertEquals("wallet_signature.algorithm trailing bytes: 1", error.message)
    }

    @Test
    fun aigisSignResultUsesTheSigningAlgorithmTagForItsRegisteredCurve() {
        val algorithm = "aigis-sig2-sm3"
        assertEquals(algorithm, org.hyperledger.iroha.sdk.address.algorithmForCurveId(17))
        assertEquals(algorithm, org.hyperledger.iroha.sdk.crypto.SigningAlgorithm.fromBridgeCode(12).wireName)
        val signature = ByteArray(2445) { it.toByte() }
        val envelope = ConnectEnvelopeCodec.encodeSignResultOkEnvelope(7L, signature, algorithm)
        val result = ConnectEnvelopeCodec.decodeEnvelope(envelope).payload as ConnectEnvelopeCodec.SignResultOkPayload
        assertEquals(algorithm, result.algorithm)
        assertContentEquals(signature, result.signature())
    }

    @Test
    fun directionTagsRejectValuesThatOnlyMatchAfterByteTruncation() {
        assertEquals(ConnectDirection.APP_TO_WALLET, ConnectDirection.fromTag(0))
        assertEquals(ConnectDirection.WALLET_TO_APP, ConnectDirection.fromTag(1))

        for (tag in listOf(-256, -255, 256, 257)) {
            assertFailsWith<IllegalArgumentException> {
                ConnectDirection.fromTag(tag)
            }
        }
    }

    @Test
    fun signResultOkAcceptsExactEd25519Algorithm() {
        val signature = ByteArray(64) { it.toByte() }

        val encoded = ConnectEnvelopeCodec.encodeSignResultOkEnvelope(7L, signature, "ed25519")
        val decoded = ConnectEnvelopeCodec.decodeEnvelope(encoded)

        assertEquals(7L, decoded.sequence)
        assertEquals(ConnectEnvelopeCodec.PayloadKind.SIGN_RESULT_OK, decoded.payload.kind())
        val payload = decoded.payload as ConnectEnvelopeCodec.SignResultOkPayload
        assertEquals("ed25519", payload.algorithm)
        assertEquals(signature.toList(), payload.signature().toList())
    }

    @Test
    fun signResultOkRejectsNonExactControlAndUnicodeConfusableAlgorithms() {
        val signature = ByteArray(64) { 0x55 }

        for (algorithm in listOf(
            "",
            " ",
            "ED25519",
            " Ed25519 ",
            "ed25519 ",
            "SECP256K1",
            "ed\t25519",
            "ed\u200B25519",
            "\u0435d25519",
            "ed\uFF0D25519",
        )) {
            assertFailsWith<ConnectProtocolException> {
                ConnectEnvelopeCodec.encodeSignResultOkEnvelope(7L, signature, algorithm)
            }
        }
    }

    @Test
    fun ciphertextFrameRoundTripsAeadBytesWithCanonicalFlags() {
        val sessionId = ByteArray(32) { (0xA0 + it).toByte() }
        val key = ByteArray(32) { (0x11 + it).toByte() }
        val envelope = ConnectEnvelopeCodec.encodeSignResultErrEnvelope(
            2L,
            "USER_DENIED",
            "Rejected by test",
        )
        val ciphertext = ConnectCrypto.encryptEnvelope(
            envelope,
            key,
            sessionId,
            ConnectDirection.WALLET_TO_APP,
            2L,
        )
        val frame = ConnectFrameCodec.encodeCiphertextFrame(
            sessionId,
            ConnectDirection.WALLET_TO_APP,
            2L,
            ciphertext,
        )
        val decodedFrame = ConnectFrameCodec.decode(frame)

        assertEquals(FrameType.CIPHERTEXT, decodedFrame.type)
        val decodedCiphertext = assertNotNull(decodedFrame.ciphertext)
        val plaintext = ConnectCrypto.decryptCiphertext(
            decodedCiphertext.aead(),
            key,
            sessionId,
            ConnectDirection.WALLET_TO_APP,
            2L,
        )
        val decodedEnvelope = ConnectEnvelopeCodec.decodeEnvelope(plaintext)

        assertEquals(ConnectEnvelopeCodec.PayloadKind.SIGN_RESULT_ERR, decodedEnvelope.payload.kind())
    }
}
