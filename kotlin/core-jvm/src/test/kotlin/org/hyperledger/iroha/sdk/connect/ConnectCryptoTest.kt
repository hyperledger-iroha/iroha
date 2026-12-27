package org.hyperledger.iroha.sdk.connect

import java.nio.ByteBuffer
import java.util.Base64
import java.nio.file.Paths
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.Blake2b
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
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
        val accountKey = ConnectCrypto.accountPublicKeyFrame(
            SigningAlgorithm.ML_DSA, approval.bytes("account_public_key_hex"),
        )
        val signature = approval.bytes("signature_hex")
        val relay = session.bytes("relay_auth_hash_hex")

        assertContentEquals(sid, ConnectCrypto.deriveSessionId(network, appKey, session.bytes("nonce_hex")))
        val keys = ConnectCrypto.decapsulate(session.bytes("app_sk_hex"), ciphertext, sid)
        assertContentEquals(session.bytes("k_app_hex"), keys.appToWallet())
        assertContentEquals(session.bytes("k_wallet_hex"), keys.walletToApp())
        assertTrue(ConnectCrypto.verifyApprovalSignature(
            network, sid, appKey, ciphertext, account, accountKey, null, null, relay, "ml-dsa", signature,
        ))
        assertTrue(!ConnectCrypto.verifyApprovalSignature(
            network, sid, appKey, ciphertext, account, accountKey, null, null, relay, "ed25519", signature,
        ))
        assertContentEquals((frames["open"] as Map<*, *>).bytes("hex"),
            ConnectFrameCodec.encodeOpenFrame(sid, appKey, network))
        assertContentEquals((frames["approve"] as Map<*, *>).bytes("hex"),
            ConnectFrameCodec.encodeApproveFrame(sid, 1, ciphertext, account, accountKey, signature))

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
        assertFalse(wallet.appToWallet().contentEquals(wallet.walletToApp()))
        val other = ConnectCrypto.decapsulate(app.privateKey(), ct, ByteArray(32) { 3 })
        assertFalse(wallet.appToWallet().contentEquals(other.appToWallet()))
        assertFalse(wallet.walletToApp().contentEquals(other.walletToApp()))
        val badHash = app.privateKey().also { it[it.size - 64] = (it[it.size - 64].toInt() xor 1).toByte() }
        assertFailsWith<ConnectProtocolException> { ConnectCrypto.decapsulate(badHash, ct, sid) }
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.decapsulate(app.privateKey(), ByteArray(ConnectCrypto.WALLET_CT_BYTES), sid)
        }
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
    fun nativeMlKemRejectsWrongWidthsBeforeDerivingDirectionKeys() {
        val app = ConnectCrypto.generateKeyPair()
        val sid = ByteArray(32) { 7 }
        val ct = ConnectCrypto.encapsulate(app.publicKey(), sid).first
        val appKey = ByteArray(32)
        val walletKey = ByteArray(32)
        val secret = app.privateKey()
        try {
            assertFalse(NativeSignerBridge.validateConnectAppPublicKey(ByteArray(ConnectCrypto.APP_KEY_BYTES)))
            assertFalse(NativeSignerBridge.validateConnectAppPublicKey(app.publicKey() + 0.toByte()))
            assertFalse(NativeSignerBridge.connectMlKemEncapsulate(
                app.publicKey(), sid.copyOf(31), ct, appKey, walletKey,
            ))
            assertFalse(NativeSignerBridge.connectMlKemDecapsulate(
                secret, ct, sid.copyOf(33), appKey, walletKey,
            ))
            assertFalse(NativeSignerBridge.connectMlKemDecapsulate(
                secret, ct.copyOf(ct.size - 1), sid, appKey, walletKey,
            ))
            assertFalse(NativeSignerBridge.connectMlKemDecapsulate(
                secret, ct, sid, ByteArray(31), walletKey,
            ))
            assertContentEquals(ByteArray(32), appKey)
            assertContentEquals(ByteArray(32), walletKey)
        } finally {
            secret.fill(0)
            appKey.fill(0)
            walletKey.fill(0)
        }
    }

    @Test
    fun invalidEncapsulationKeyIsRejectedAcrossSessionOpenAndApproval() {
        val network = TestNetworkIds.canonical()
        val sid = ByteArray(32) { 9 }
        val key = ConnectCrypto.generateKeyPair().publicKey()
        val invalid = key.copyOf().also { it[0] = -1; it[1] = -1 }
        val open = ConnectFrameCodec.encodeOpenFrame(sid, key, network)
        val offset = (0..open.size - key.size).single { start ->
            open.copyOfRange(start, start + key.size).contentEquals(key)
        }
        invalid.copyInto(open, offset)
        assertFailsWith<ConnectProtocolException> { ConnectFrameCodec.decode(open) }
        assertFailsWith<ConnectProtocolException> { ConnectFrameCodec.encodeOpenFrame(sid, invalid, network) }
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.deriveSessionId(network, invalid, ByteArray(16) { 1 })
        }
        val accountKey = ConnectCrypto.accountPublicKeyFrame(
            SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x44),
        )
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.buildApprovePreimage(
                network, sid, invalid, ByteArray(ConnectCrypto.WALLET_CT_BYTES) { 1 },
                sampleI105(0x44), accountKey, null, null, ByteArray(32) { 4 },
            )
        }
    }

    @Test
    fun buildApprovePreimageRejectsDomainQualifiedAccountAlias() {
        val networkId = TestNetworkIds.canonical()
        val sessionId = ByteArray(32) { 0x10 }
        val appPublic = ConnectCrypto.generateKeyPair().publicKey()
        val walletPublic = ByteArray(1088) { 0x30 }
        val account = sampleI105(0x44)
        val accountKey = ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x44))
        val relayAuth = ByteArray(32) { 0x55 }

        val preimage = ConnectCrypto.buildApprovePreimage(
            networkId,
            sessionId,
            appPublic,
            walletPublic,
            account,
            accountKey,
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
        assertContentEquals(accountKey, reader.readTagged("account_public_key"))
        assertContentEquals(relayAuth, reader.readTagged("relay_auth"))
        assertEquals(0, reader.remaining())

        val err = assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.buildApprovePreimage(
                networkId,
                sessionId,
                appPublic,
                walletPublic,
                "$account@banka.dataspace",
                accountKey,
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
        val accountKey = ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, signer.generatePublicKey().encoded)
        val preimage = ConnectCrypto.buildApprovePreimage(
            networkId,
            sid,
            appPublic,
            walletPublic,
            account,
            accountKey,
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
            key: ByteArray = accountKey,
            relay: ByteArray = relayAuth,
            sig: ByteArray = signature,
        ): Boolean = ConnectCrypto.verifyApprovalSignature(
            network,
            sid,
            appPublic,
            walletPublic,
            accountId,
            key,
            null,
            null,
            relay,
            "ed25519",
            sig,
        )

        assertTrue(verifies())
        assertTrue(!verifies(network = TestNetworkIds.fromSeed(7)))
        assertTrue(!verifies(accountId = sampleI105(0x45)))
        assertTrue(!verifies(key = ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x45))))
        assertTrue(!verifies(key = accountKey + byteArrayOf(0)))
        assertTrue(!verifies(relay = ConnectCrypto.relayAuthHash(sid, "other-relay")))
        assertTrue(!verifies(sig = signature.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() }))
        assertTrue(!ConnectCrypto.verifyApprovalSignature(
            networkId, sid, appPublic, walletPublic, account, accountKey, null, null, relayAuth,
            "Ed25519", signature,
        ))
    }

    @Test
    fun approvalKeyIsTheCanonicalPublicKeyFrameAndMustBuildTheAccount() {
        // Section 6.4: `norito::encode_canonical(&PublicKey)`, the 40-byte header of the frame
        // `iroha_crypto::PublicKey` followed by the key's `ConstVec<u8>` of `algorithm tag || key`:
        // the u64 count 33, then every byte framed as `[len = 1][byte]` (a varint length under
        // the frame's COMPACT_LEN flag).
        val key = TestEd25519Keys.publicKey(0x44)
        val frame = ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, key)
        val tagged = byteArrayOf(0) + key
        val payload = ByteBuffer.allocate(8 + 2 * tagged.size).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(tagged.size.toLong()).apply { for (b in tagged) put(1).put(b) }.array()
        assertEquals(74, payload.size)
        val schemaHash = MessageDigest.getInstance("SHA-256")
            .digest("norito:v1:type-name\u0000iroha_crypto::PublicKey".toByteArray(StandardCharsets.UTF_8))
            .copyOf(16)
        assertEquals(40 + payload.size, frame.size)
        assertContentEquals("NRT0".toByteArray(StandardCharsets.US_ASCII), frame.copyOfRange(0, 4))
        assertContentEquals(byteArrayOf(0, 0), frame.copyOfRange(4, 6))
        assertContentEquals(schemaHash, frame.copyOfRange(6, 22))
        assertEquals(0, frame[22].toInt())
        assertEquals(payload.size.toLong(), ByteBuffer.wrap(frame, 23, 8).order(ByteOrder.LITTLE_ENDIAN).long)
        assertEquals(0x02, frame[39].toInt())
        assertContentEquals(payload, frame.copyOfRange(40, frame.size))

        val networkId = TestNetworkIds.canonical()
        val sid = ByteArray(32) { 0x11 }
        val appPublic = ConnectCrypto.generateKeyPair().publicKey()
        val ciphertext = ByteArray(1088) { 0x31 }
        val relayAuth = ByteArray(32) { 0x56 }
        val account = sampleI105(0x44)
        fun preimage(accountId: String, accountKey: ByteArray) = ConnectCrypto.buildApprovePreimage(
            networkId, sid, appPublic, ciphertext, accountId, accountKey, null, null, relayAuth,
        )
        preimage(account, frame)
        val foreign = ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x45))
        val uncompactFrame = frame.copyOf().also { it[39] = 0 }
        val multisig = AccountAddress.fromMultisigPolicy(
            MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(0x01, 1, key))),
        ).toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        for ((accountId, accountKey) in listOf(
            account to foreign,
            account to frame + byteArrayOf(0),
            account to frame.copyOf(frame.size - 1),
            account to uncompactFrame,
            account to payload,
            account to ByteArray(0),
            multisig to frame,
        )) {
            assertFailsWith<ConnectProtocolException> { preimage(accountId, accountKey) }
            assertFailsWith<ConnectProtocolException> {
                ConnectFrameCodec.encodeApproveFrame(sid, 1, ciphertext, accountId, accountKey, ByteArray(64) { 1 })
            }
        }
        assertFailsWith<ConnectProtocolException> {
            ConnectCrypto.accountPublicKeyFrame(SigningAlgorithm.ED25519, ByteArray(31))
        }

        // The Approve body carries the bare key payload as its own field right after `account_id`:
        // the field length, then the `ConstVec<u8>` in the Connect layout, whose lengths are u64.
        val approve = ConnectFrameCodec.encodeApproveFrame(sid, 1, ciphertext, account, frame, ByteArray(64) { 1 })
        val keyField = ByteBuffer.allocate(8 + 9 * tagged.size).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(tagged.size.toLong()).apply { for (b in tagged) putLong(1L).put(b) }.array()
        val field = ByteBuffer.allocate(8 + keyField.size).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(keyField.size.toLong()).put(keyField).array()
        val accountBytes = account.toByteArray(StandardCharsets.UTF_8)
        val keyAt = indexOf(approve, field)
        assertTrue(keyAt > 0)
        assertContentEquals(accountBytes, approve.copyOfRange(keyAt - accountBytes.size, keyAt))
        // The field's zero-flag bytes and the bare tagged key are not the frame: the preimage, which
        // signs the decoded key's frame, and the encoder take neither.
        assertEquals(305, keyField.size)
        for (notAFrame in listOf(keyField, tagged)) {
            assertFailsWith<ConnectProtocolException> { preimage(account, notAFrame) }
            assertFailsWith<ConnectProtocolException> {
                ConnectFrameCodec.encodeApproveFrame(sid, 1, ciphertext, account, notAFrame, ByteArray(64) { 1 })
            }
        }
    }

    private fun indexOf(haystack: ByteArray, needle: ByteArray): Int =
        (0..haystack.size - needle.size).firstOrNull { start ->
            needle.indices.all { haystack[start + it] == needle[it] }
        } ?: -1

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
