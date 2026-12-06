package org.hyperledger.iroha.sdk.connect

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.security.SecureRandom
import java.util.Arrays
import org.bouncycastle.crypto.generators.MLKEMKeyPairGenerator
import org.bouncycastle.crypto.kems.MLKEMGenerator
import org.bouncycastle.crypto.kems.MLKEMExtractor
import org.bouncycastle.crypto.params.MLKEMKeyGenerationParameters
import org.bouncycastle.crypto.params.MLKEMParameters
import org.bouncycastle.crypto.params.MLKEMPrivateKeyParameters
import org.bouncycastle.crypto.params.MLKEMPublicKeyParameters
import org.bouncycastle.crypto.InvalidCipherTextException
import org.bouncycastle.crypto.digests.Blake2bDigest
import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.generators.HKDFBytesGenerator
import org.bouncycastle.crypto.modes.ChaCha20Poly1305
import org.bouncycastle.crypto.params.AEADParameters
import org.bouncycastle.crypto.params.HKDFParameters
import org.bouncycastle.crypto.params.KeyParameter
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.address.algorithmForCurveId
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.requireCanonicalI105Address
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission

/** Cryptographic helpers for the wallet-role Connect session. */
object ConnectCrypto {

    private const val KEY_LENGTH = 32
    private const val NONCE_LENGTH = 12
    private const val AEAD_TAG_BITS = 128
    internal const val APP_KEY_BYTES = 1184
    private const val PKE_SECRET_BYTES = 1152
    internal const val WALLET_CT_BYTES = 1088
    private val suite = MLKEMParameters.ml_kem_768
    private val SESSION_ID_DOMAIN = "iroha-connect|sid|ml-kem-768|".toByteArray(StandardCharsets.UTF_8)
    private val RELAY_AUTH_DOMAIN = "iroha-connect|relay-auth|v1".toByteArray(StandardCharsets.UTF_8)

    class KeyPair internal constructor(publicKey: ByteArray, privateKey: ByteArray) {
        private val _publicKey: ByteArray = publicKey.copyOf()
        private val _privateKey: ByteArray = privateKey.copyOf()

        fun publicKey(): ByteArray = _publicKey.clone()
        fun privateKey(): ByteArray = _privateKey.clone()
    }

    class DirectionKeys internal constructor(appToWallet: ByteArray, walletToApp: ByteArray) {
        private val _appToWallet: ByteArray = appToWallet.copyOf()
        private val _walletToApp: ByteArray = walletToApp.copyOf()

        fun appToWallet(): ByteArray = _appToWallet.clone()
        fun walletToApp(): ByteArray = _walletToApp.clone()

        fun keyForDirection(direction: ConnectDirection): ByteArray =
            if (direction == ConnectDirection.APP_TO_WALLET) appToWallet() else walletToApp()
    }

    @JvmStatic
    fun generateKeyPair(): KeyPair {
        val generator = MLKEMKeyPairGenerator()
        generator.init(MLKEMKeyGenerationParameters(SecureRandom(), suite))
        val pair = generator.generateKeyPair()
        val privateKey = pair.private as MLKEMPrivateKeyParameters
        return try {
            KeyPair((pair.public as MLKEMPublicKeyParameters).encoded, privateKey.encoded)
        } finally {
            privateKey.destroy()
        }
    }

    internal fun parseAppPublicKey(bytes: ByteArray): MLKEMPublicKeyParameters {
        requireLength(bytes, APP_KEY_BYTES, "appPublicKey")
        if (isAllZero(bytes)) throw ConnectProtocolException("all-zero appPublicKey")
        return try {
            MLKEMPublicKeyParameters(suite, bytes)
        } catch (ex: IllegalArgumentException) {
            throw ConnectProtocolException("invalid ML-KEM-768 appPublicKey", ex)
        }
    }

    /** Derives the canonical session identifier bound to one exact deployment and launch nonce. */
    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun deriveSessionId(
        networkId: NetworkId,
        appPublicKey: ByteArray,
        nonce: ByteArray,
    ): ByteArray {
        parseAppPublicKey(appPublicKey)
        requireLength(nonce, 16, "nonce")
        if (isAllZero(nonce)) {
            throw ConnectProtocolException("nonce must not be all-zero")
        }
        return blake2b32(SESSION_ID_DOMAIN, networkId.bytes(), appPublicKey, nonce)
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun encapsulate(appPublicKey: ByteArray, sessionId: ByteArray): Pair<ByteArray, DirectionKeys> {
        requireLength(sessionId, KEY_LENGTH, "sessionId")
        val encapsulated = MLKEMGenerator(SecureRandom()).generateEncapsulated(parseAppPublicKey(appPublicKey))
        return try {
            Pair(encapsulated.encapsulation, directionKeys(encapsulated.secret, sessionId))
        } finally {
            encapsulated.destroy()
        }
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun decapsulate(privateKey: ByteArray, walletCiphertext: ByteArray, sessionId: ByteArray): DirectionKeys {
        requireLength(privateKey, 2400, "privateKey")
        requireLength(walletCiphertext, WALLET_CT_BYTES, "walletCiphertext")
        requireLength(sessionId, KEY_LENGTH, "sessionId")
        if (isAllZero(walletCiphertext)) throw ConnectProtocolException("all-zero walletCiphertext")
        // The expanded key is dkPKE || ek || H(ek) || z. The provider checks H(ek).
        parseAppPublicKey(privateKey.copyOfRange(PKE_SECRET_BYTES, PKE_SECRET_BYTES + APP_KEY_BYTES))
        if ((privateKey.size - 32 until privateKey.size).all { privateKey[it] == 0.toByte() }) {
            throw ConnectProtocolException("all-zero ML-KEM-768 rejection seed")
        }
        for (i in 0 until PKE_SECRET_BYTES step 3) {
            val middle = privateKey[i + 1].toInt() and 0xff
            val first = (privateKey[i].toInt() and 0xff) or ((middle and 0x0f) shl 8)
            val second = (middle ushr 4) or ((privateKey[i + 2].toInt() and 0xff) shl 4)
            if (first >= 3329 || second >= 3329) {
                throw ConnectProtocolException("noncanonical ML-KEM-768 decapsulation key")
            }
        }
        return try {
            val key = MLKEMPrivateKeyParameters(suite, privateKey)
            try {
                directionKeys(MLKEMExtractor(key).extractSecret(walletCiphertext), sessionId)
            } finally {
                key.destroy()
            }
        } catch (ex: IllegalArgumentException) {
            throw ConnectProtocolException("invalid ML-KEM-768 decapsulation key", ex)
        }
    }

    private fun directionKeys(shared: ByteArray, sessionId: ByteArray): DirectionKeys {
        val salt = blake2b32(
            "iroha-connect|salt|ml-kem-768|".toByteArray(StandardCharsets.UTF_8),
            sessionId,
        )
        val appKey = hkdfExpand(
            shared, salt,
            "iroha-connect|k_app".toByteArray(StandardCharsets.UTF_8),
        )
        val walletKey = hkdfExpand(
            shared, salt,
            "iroha-connect|k_wallet".toByteArray(StandardCharsets.UTF_8),
        )
        Arrays.fill(shared, 0.toByte())
        return DirectionKeys(appKey, walletKey)
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun encryptEnvelope(
        envelope: ByteArray,
        key: ByteArray,
        sessionId: ByteArray,
        direction: ConnectDirection,
        sequence: Long,
    ): ByteArray {
        requireLength(key, KEY_LENGTH, "key")
        requireLength(sessionId, KEY_LENGTH, "sessionId")

        val nonce = nonceFromSequence(sequence)
        val aad = buildAad(sessionId, direction, sequence)
        return runAead(true, key, nonce, aad, envelope)
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun decryptCiphertext(
        ciphertext: ByteArray,
        key: ByteArray,
        sessionId: ByteArray,
        direction: ConnectDirection,
        sequence: Long,
    ): ByteArray {
        requireLength(key, KEY_LENGTH, "key")
        requireLength(sessionId, KEY_LENGTH, "sessionId")

        val nonce = nonceFromSequence(sequence)
        val aad = buildAad(sessionId, direction, sequence)
        return runAead(false, key, nonce, aad, ciphertext)
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun buildApprovePreimage(
        networkId: NetworkId,
        sessionId: ByteArray,
        appPublicKey: ByteArray,
        walletCiphertext: ByteArray,
        accountId: String?,
        permissionsHash: ByteArray?,
        proofHash: ByteArray?,
        relayAuthHash: ByteArray,
    ): ByteArray {
        requireLength(sessionId, KEY_LENGTH, "sessionId")
        parseAppPublicKey(appPublicKey)
        requireLength(walletCiphertext, WALLET_CT_BYTES, "walletCiphertext")
        if (permissionsHash != null) requireLength(permissionsHash, KEY_LENGTH, "permissionsHash")
        if (proofHash != null) requireLength(proofHash, KEY_LENGTH, "proofHash")
        requireLength(relayAuthHash, KEY_LENGTH, "relayAuthHash")
        val normalizedAccountId = try {
            requireCanonicalI105Address(accountId ?: "", "accountId")
        } catch (ex: IllegalArgumentException) {
            throw ConnectProtocolException(
                ex.message ?: "accountId must use a canonical I105 encoded account literal",
                ex,
            )
        }

        val prefix = "iroha-connect|approve|v1".toByteArray(StandardCharsets.UTF_8)
        val accountBytes = normalizedAccountId.toByteArray(StandardCharsets.UTF_8)
        val fields = mutableListOf(
            "domain" to prefix,
            "kem" to "ml-kem-768".toByteArray(StandardCharsets.US_ASCII),
            "network_id" to networkId.bytes(),
            "constraints" to blake2b32(encodeConstraints(networkId)),
            "sid" to sessionId,
            "app_pk" to appPublicKey,
            "wallet_ct" to walletCiphertext,
            "account_id" to accountBytes,
        )
        if (permissionsHash != null) fields += "permissions" to permissionsHash
        if (proofHash != null) fields += "proof" to proofHash
        fields += "relay_auth" to relayAuthHash

        var size = 0
        for ((tag, value) in fields) {
            size += 2 + tag.toByteArray(StandardCharsets.UTF_8).size + 8 + value.size
        }
        val buffer = ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN)
        for ((tag, value) in fields) {
            val tagBytes = tag.toByteArray(StandardCharsets.UTF_8)
            buffer.putShort(tagBytes.size.toShort())
            buffer.put(tagBytes)
            buffer.putLong(value.size.toLong())
            buffer.put(value)
        }
        return buffer.array()
    }

    /** Verifies an approval against the exact single-key account and session bindings. */
    @JvmStatic
    fun verifyApprovalSignature(
        networkId: NetworkId,
        sessionId: ByteArray,
        appPublicKey: ByteArray,
        walletCiphertext: ByteArray,
        accountId: String?,
        permissionsHash: ByteArray?,
        proofHash: ByteArray?,
        relayAuthHash: ByteArray,
        algorithm: String,
        signature: ByteArray,
    ): Boolean {
        val suite = SigningAlgorithm.entries.firstOrNull { it.wireName == algorithm } ?: return false
        return try {
            val canonicalAccount = requireCanonicalI105Address(accountId ?: "", "accountId")
            val signatory = AccountAddress.fromI105(canonicalAccount, null)
                .singleKeyPayload() ?: return false
            if (algorithmForCurveId(signatory.curveId) != suite.wireName) return false
            val preimage = buildApprovePreimage(
                networkId,
                sessionId,
                appPublicKey,
                walletCiphertext,
                canonicalAccount,
                permissionsHash,
                proofHash,
                relayAuthHash,
            )
            if (suite != SigningAlgorithm.ED25519) {
                return NativeSignerBridge.isNativeAvailable() &&
                    NativeSignerBridge.verifyDetached(suite, signatory.publicKey, preimage, signature)
            }
            if (signature.size != 64 || !Ed25519PublicKeyAdmission.isValid(signatory.publicKey)) return false
            val verifier = Ed25519Signer()
            verifier.init(false, Ed25519PublicKeyParameters(signatory.publicKey, 0))
            verifier.update(preimage, 0, preimage.size)
            verifier.verifySignature(signature)
        } catch (_: Exception) {
            false
        }
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun relayAuthHash(sessionId: ByteArray, relayToken: String): ByteArray {
        requireLength(sessionId, KEY_LENGTH, "sessionId")
        if (relayToken.isBlank()) {
            throw ConnectProtocolException("relayToken must not be empty")
        }
        val tokenBytes = relayToken.toByteArray(StandardCharsets.UTF_8)
        val digest = SHA256Digest()
        digest.update(RELAY_AUTH_DOMAIN, 0, RELAY_AUTH_DOMAIN.size)
        digest.update(sessionId, 0, sessionId.size)
        digest.update(tokenBytes, 0, tokenBytes.size)
        val out = ByteArray(KEY_LENGTH)
        digest.doFinal(out, 0)
        return out
    }

    @JvmStatic
    @Throws(ConnectProtocolException::class)
    fun nonceFromSequence(sequence: Long): ByteArray {
        requireNonNegativeSequence(sequence)
        val nonce = ByteArray(NONCE_LENGTH)
        val buffer = ByteBuffer.wrap(nonce).order(ByteOrder.LITTLE_ENDIAN)
        buffer.putInt(0)
        buffer.putLong(sequence)
        return nonce
    }

    private fun buildAad(
        sessionId: ByteArray,
        direction: ConnectDirection,
        sequence: Long,
    ): ByteArray {
        val prefix = "connect:v1".toByteArray(StandardCharsets.UTF_8)
        val buffer = ByteBuffer
            .allocate(prefix.size + KEY_LENGTH + 1 + Long.SIZE_BYTES + 1)
            .order(ByteOrder.LITTLE_ENDIAN)
        buffer.put(prefix)
        buffer.put(sessionId)
        buffer.put(if (direction == ConnectDirection.APP_TO_WALLET) 0.toByte() else 1.toByte())
        buffer.putLong(sequence)
        buffer.put(1.toByte())
        return buffer.array()
    }

    @Throws(ConnectProtocolException::class)
    private fun runAead(
        encrypt: Boolean,
        key: ByteArray,
        nonce: ByteArray,
        aad: ByteArray,
        input: ByteArray,
    ): ByteArray {
        try {
            val cipher = ChaCha20Poly1305()
            val params = AEADParameters(KeyParameter(key), AEAD_TAG_BITS, nonce, aad)
            cipher.init(encrypt, params)
            val out = ByteArray(cipher.getOutputSize(input.size))
            var written = cipher.processBytes(input, 0, input.size, out, 0)
            written += cipher.doFinal(out, written)
            return out.copyOf(written)
        } catch (ex: InvalidCipherTextException) {
            throw ConnectProtocolException(
                if (encrypt) "Connect encryption failed" else "Connect decryption failed", ex,
            )
        } catch (ex: RuntimeException) {
            throw ConnectProtocolException("Connect AEAD failure", ex)
        }
    }

    @Throws(ConnectProtocolException::class)
    private fun hkdfExpand(ikm: ByteArray, salt: ByteArray, info: ByteArray): ByteArray {
        try {
            val hkdf = HKDFBytesGenerator(SHA256Digest())
            hkdf.init(HKDFParameters(ikm, salt, info))
            val out = ByteArray(KEY_LENGTH)
            hkdf.generateBytes(out, 0, out.size)
            return out
        } catch (ex: RuntimeException) {
            throw ConnectProtocolException("Connect HKDF expansion failed", ex)
        }
    }

    private fun blake2b32(vararg segments: ByteArray): ByteArray {
        val digest = Blake2bDigest(256)
        for (segment in segments) {
            digest.update(segment, 0, segment.size)
        }
        val out = ByteArray(KEY_LENGTH)
        digest.doFinal(out, 0)
        return out
    }

    private fun encodeConstraints(networkId: NetworkId): ByteArray =
        ByteBuffer.allocate(java.lang.Long.BYTES + NetworkId.BYTE_LENGTH)
            .order(ByteOrder.LITTLE_ENDIAN)
            .putLong(NetworkId.BYTE_LENGTH.toLong())
            .put(networkId.bytes())
            .array()

    private fun isAllZero(value: ByteArray): Boolean {
        for (b in value) {
            if (b.toInt() != 0) return false
        }
        return true
    }

    @Throws(ConnectProtocolException::class)
    private fun requireNonNegativeSequence(sequence: Long) {
        if (sequence < 0L) {
            throw ConnectProtocolException("sequence must be non-negative")
        }
    }

    @Throws(ConnectProtocolException::class)
    private fun requireLength(value: ByteArray?, expected: Int, name: String) {
        if (value == null || value.size != expected) {
            val actual = value?.size ?: 0
            throw ConnectProtocolException("$name must contain $expected bytes (got $actual)")
        }
    }
}
