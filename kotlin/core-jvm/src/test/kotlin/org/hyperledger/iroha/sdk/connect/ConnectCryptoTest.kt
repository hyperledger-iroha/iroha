package org.hyperledger.iroha.sdk.connect

import java.nio.ByteBuffer
import java.util.Base64
import java.nio.file.Paths
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.Blake2b
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class ConnectCryptoTest {
    @Test
    fun rustMlKemAndMlDsaApprovalMatchTheWalletWire() {
        fun fixture(name: String) = JsonParser.parse(
            Paths.get("../../fixtures/connect/$name.json").toFile().readText(),
        ) as Map<*, *>
        fun Map<*, *>.bytes(field: String) = (get(field) as String).chunked(2)
            .map { it.toInt(16).toByte() }.toByteArray()

        val session = fixture("session_vectors")
        val frames = fixture("relay_frames_v1")
        val approval = session["approval"] as Map<*, *>
        val network = NetworkId.parse(session["network_id"] as String)
        val sid = session.bytes("sid_hex")
        val appKey = session.bytes("app_pk_hex")
        val ciphertext = approval.bytes("wallet_ct_hex")
        val account = approval["account_id"] as String
        val signature = approval.bytes("signature_hex")
        val relay = session.bytes("relay_auth_hash_hex")

        assertContentEquals(sid, ConnectCrypto.deriveSessionId(network, appKey, session.bytes("nonce_hex")))
        val keys = ConnectCrypto.decapsulate(session.bytes("app_sk_hex"), ciphertext, sid)
        assertContentEquals(session.bytes("k_app_hex"), keys.appToWallet())
        assertContentEquals(session.bytes("k_wallet_hex"), keys.walletToApp())
        assertTrue(ConnectCrypto.verifyApprovalSignature(
            network, sid, appKey, ciphertext, account, null, null, relay, "ml-dsa", signature,
        ))
        assertTrue(!ConnectCrypto.verifyApprovalSignature(
            network, sid, appKey, ciphertext, account, null, null, relay, "ed25519", signature,
        ))
        assertContentEquals((frames["open"] as Map<*, *>).bytes("hex"),
            ConnectFrameCodec.encodeOpenFrame(sid, appKey, network))
        assertContentEquals((frames["approve"] as Map<*, *>).bytes("hex"),
            ConnectFrameCodec.encodeApproveFrame(sid, 1, ciphertext, account, signature))

        val reply = fixture("sign_result_ok_v1")
        val envelope = Base64.getDecoder().decode(reply["envelope_base64"] as String)
        val frame = ConnectFrameCodec.decode(Base64.getDecoder().decode(reply["frame_base64"] as String))
        assertContentEquals(envelope, ConnectCrypto.decryptCiphertext(
            requireNotNull(frame.ciphertext).aead(), keys.walletToApp(), sid, frame.direction, frame.sequence,
        ))
        val replySignature = reply.bytes("signature_hex")
        assertContentEquals(envelope, ConnectEnvelopeCodec.encodeSignResultOkEnvelope(2, replySignature, "ml-dsa"))
        val result = ConnectEnvelopeCodec.decodeEnvelope(envelope).payload as ConnectEnvelopeCodec.SignResultOkPayload
        assertEquals("ml-dsa", result.algorithm)
        assertContentEquals(replySignature, result.signature())
        val wrongSchema = envelope.copyOf()
        wrongSchema[6] = (wrongSchema[6].toInt() xor 1).toByte()
        assertFailsWith<ConnectProtocolException> { ConnectEnvelopeCodec.decodeEnvelope(wrongSchema) }

    }

    @Test
    fun mlKemRoundTripAndRejection() {
        val app = ConnectCrypto.generateKeyPair()
        val sid = ByteArray(32) { 2 }
        val (ct, wallet) = ConnectCrypto.encapsulate(app.publicKey(), sid)
        val recovered = ConnectCrypto.decapsulate(app.privateKey(), ct, sid)
        assertContentEquals(wallet.appToWallet(), recovered.appToWallet())
        assertContentEquals(wallet.walletToApp(), recovered.walletToApp())
        assertFailsWith<ConnectProtocolException> { ConnectCrypto.encapsulate(ByteArray(32), sid) }
        val badPublic = app.publicKey().also { it[0] = -1; it[1] = -1 }
        assertFailsWith<ConnectProtocolException> { ConnectCrypto.encapsulate(badPublic, sid) }
        val badPrivate = app.privateKey().also { it[0] = -1; it[1] = -1 }
        assertFailsWith<ConnectProtocolException> { ConnectCrypto.decapsulate(badPrivate, ct, sid) }
        val missingSeed = app.privateKey().also { it.fill(0, it.size - 32, it.size) }
        assertFailsWith<ConnectProtocolException> { ConnectCrypto.decapsulate(missingSeed, ct, sid) }
        ct[0] = (ct[0].toInt() xor 1).toByte()
        assertTrue(!wallet.appToWallet().contentEquals(ConnectCrypto.decapsulate(app.privateKey(), ct, sid).appToWallet()))
    }

    @Test
    fun buildApprovePreimageRejectsDomainQualifiedAccountAlias() {
        val networkId = TestNetworkIds.canonical()
        val sessionId = ByteArray(32) { 0x10 }
        val appPublic = ConnectCrypto.generateKeyPair().publicKey()
        val walletPublic = ByteArray(1088) { 0x30 }
        val account = sampleI105(0x44)
        val relayAuth = ByteArray(32) { 0x55 }

        val preimage = ConnectCrypto.buildApprovePreimage(
            networkId,
            sessionId,
            appPublic,
            walletPublic,
            account,
            null,
            null,
            relayAuth,
        )
        val reader = ByteBuffer.wrap(preimage).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals("iroha-connect|approve|v1", reader.readTaggedUtf8("domain"))
        assertEquals("ml-kem-768", reader.readTaggedUtf8("kem"))
        assertContentEquals(networkId.bytes(), reader.readTagged("network_id"))
        val constraints = ByteBuffer.allocate(40).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(32L)
            .put(networkId.bytes())
            .array()
        assertContentEquals(Blake2b.digest256(constraints), reader.readTagged("constraints"))
        assertContentEquals(sessionId, reader.readTagged("sid"))
        assertContentEquals(appPublic, reader.readTagged("app_pk"))
        assertContentEquals(walletPublic, reader.readTagged("wallet_ct"))
        assertEquals(account, reader.readTaggedUtf8("account_id"))
        assertContentEquals(relayAuth, reader.readTagged("relay_auth"))
        assertEquals(0, reader.remaining())

        val err = assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.buildApprovePreimage(
                networkId,
                sessionId,
                appPublic,
                walletPublic,
                "$account@banka.dataspace",
                null,
                null,
                relayAuth,
            )
        }
        assertTrue(err.message.orEmpty().contains("canonical I105 encoded"))
    }

    @Test
    fun sessionIdBindsExactNetworkAppKeyAndNonce() {
        val networkId = TestNetworkIds.canonical()
        val appPublic = ConnectCrypto.generateKeyPair().publicKey()
        val nonce = ByteArray(16) { (it + 33).toByte() }
        val sid = ConnectCrypto.deriveSessionId(networkId, appPublic, nonce)

        assertEquals(32, sid.size)
        assertTrue(!sid.contentEquals(
            ConnectCrypto.deriveSessionId(TestNetworkIds.fromSeed(99), appPublic, nonce),
        ))
        assertTrue(!sid.contentEquals(
            ConnectCrypto.deriveSessionId(networkId, ConnectCrypto.generateKeyPair().publicKey(), nonce),
        ))
        assertTrue(!sid.contentEquals(
            ConnectCrypto.deriveSessionId(networkId, appPublic, nonce.copyOf().also { it[0]++ }),
        ))
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.deriveSessionId(networkId, ByteArray(32), nonce)
        }
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.deriveSessionId(networkId, appPublic, ByteArray(16))
        }
    }

    @Test
    fun approvalSignatureRejectsNetworkAccountRelayAndSignatureSubstitution() {
        val signer = Ed25519PrivateKeyParameters(ByteArray(32) { 0x42 }, 0)
        val account = AccountAddress
            .fromAccount(signer.generatePublicKey().encoded, "ed25519")
            .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val networkId = TestNetworkIds.canonical()
        val sid = ByteArray(32) { (it + 1).toByte() }
        val appPublic = ConnectCrypto.generateKeyPair().publicKey()
        val walletPublic = ByteArray(1088) { (it + 21).toByte() }
        val relayAuth = ConnectCrypto.relayAuthHash(sid, "relay-token")
        val preimage = ConnectCrypto.buildApprovePreimage(
            networkId,
            sid,
            appPublic,
            walletPublic,
            account,
            null,
            null,
            relayAuth,
        )
        val signature = Ed25519Signer().run {
            init(true, signer)
            update(preimage, 0, preimage.size)
            generateSignature()
        }

        fun verifies(
            network: org.hyperledger.iroha.sdk.core.model.NetworkId = networkId,
            accountId: String = account,
            relay: ByteArray = relayAuth,
            sig: ByteArray = signature,
        ): Boolean = ConnectCrypto.verifyApprovalSignature(
            network,
            sid,
            appPublic,
            walletPublic,
            accountId,
            null,
            null,
            relay,
            "ed25519",
            sig,
        )

        assertTrue(verifies())
        assertTrue(!verifies(network = TestNetworkIds.fromSeed(7)))
        assertTrue(!verifies(accountId = sampleI105(0x45)))
        assertTrue(!verifies(relay = ConnectCrypto.relayAuthHash(sid, "other-relay")))
        assertTrue(!verifies(sig = signature.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() }))
        assertTrue(!ConnectCrypto.verifyApprovalSignature(
            networkId, sid, appPublic, walletPublic, account, null, null, relayAuth,
            "Ed25519", signature,
        ))
    }

    private fun ByteBuffer.readTaggedUtf8(expectedTag: String): String =
        String(readTagged(expectedTag), StandardCharsets.UTF_8)

    private fun ByteBuffer.readTagged(expectedTag: String): ByteArray {
        val tagLength = short.toInt() and 0xffff
        val tagBytes = ByteArray(tagLength)
        get(tagBytes)
        assertEquals(expectedTag, String(tagBytes, StandardCharsets.UTF_8))

        val valueLength = long
        require(valueLength >= 0L && valueLength <= Int.MAX_VALUE) {
            "invalid tagged value length: $valueLength"
        }
        val value = ByteArray(valueLength.toInt())
        get(value)
        return value
    }

    private fun sampleI105(fill: Int): String = AccountAddress
        .fromAccount(TestEd25519Keys.publicKey(fill), "ed25519")
        .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
}
