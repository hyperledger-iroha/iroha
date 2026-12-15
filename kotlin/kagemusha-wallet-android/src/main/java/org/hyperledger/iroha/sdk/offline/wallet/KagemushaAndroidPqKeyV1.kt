// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.wallet

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Signature
import java.security.cert.X509Certificate
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.crypto.keystore.attestation.AndroidKeyAttestationOriginalV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqAuthorityV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqPinV1

/**
 * A hardware ML-DSA-65 endorsement key, independent of the payment and confirmation keys.
 * The issuer must validate the complete original attestation and authorize the exact key
 * binding. Local readback establishes neither issuer approval nor a protected wallet head.
 * Run creation, reopening and endorsement on a worker thread.
 */
class KagemushaAndroidPqKeyV1 private constructor(
    private val context: Context,
    private val token: ByteArray,
    private val pin: ByteArray,
    private val evidence: List<ByteArray>,
) {
    /** Opaque local lookup token. Keep it separate from the independently trusted key pin. */
    fun handle(): ByteArray = token.copyOf()

    /** The exact 1,952-byte raw public key. */
    fun publicKey(): ByteArray = pin.copyOf()

    /** Leaf-first DER for issuer verification of enrollment, including the challenge. */
    fun attestationChain(): List<ByteArray> = evidence.map { it.copyOf() }

    /** Prove possession of the attested key for this credential under the intended issuer policy. */
    @Synchronized
    fun enrollmentProof(authority: IrohaPeerSpartanPqAuthorityV1, credential: ByteArray): ByteArray {
        val device = IrohaPeerSpartanPqPinV1(credential, pin)
        val material = checkedKey()
        val proof = material.sign(authority.possessionDigest(device, material.challenge))
        authority.verifyPossession(device, material.challenge, proof)
        return proof
    }

    /** Pure ML-DSA-65 on the wallet's domain-separated 48-byte digest. */
    @JvmSynthetic
    @Synchronized
    internal fun signDigest(digest: ByteArray): ByteArray {
        val message = PqKeyPolicyV1.digest(digest)
        return checkedKey().sign(message)
    }

    /** Check for a missing or replaced endorsement key before requesting an irreversible debit. */
    @JvmSynthetic
    @Synchronized
    internal fun requireAvailable() {
        checkedKey()
    }

    private fun checkedKey(): PqKeyStoreV1.Material {
        requireCustody(context)
        val current = PqKeyStoreV1.read(PqKeyStoreV1.store(), token, pin)
        check(current.chain.size == evidence.size &&
            evidence.indices.all { evidence[it].contentEquals(current.chain[it]) }) {
            "Endorsement evidence changed"
        }
        return current
    }

    override fun toString(): String = "KagemushaAndroidPqKeyV1([REDACTED])"

    companion object {
        /** Platform capability only. Creation still checks the generated hardware key. */
        @JvmStatic
        fun isSupported(context: Context): Boolean =
            PqKeyPolicyV1.supported(Build.VERSION.SDK_INT) { version ->
                context.packageManager.hasSystemFeature(PackageManager.FEATURE_HARDWARE_KEYSTORE, version)
            }

        private fun requireCustody(context: Context) {
            check(isSupported(context)) { "Hardware ML-DSA-65 requires Android API 37 and KeyMint 5" }
            val environment = KagemushaWalletAndroidSystemEnvironmentV1(context)
            check(!context.isDeviceProtectedStorage && !environment.isDeviceProtectedStorage() &&
                environment.isUserUnlocked()) { "Credential-encrypted storage unavailable" }
            check(kagemushaWalletAndroidCustodyRefusalV1(environment) == null) { "Wallet backup policy refused" }
        }

        /** Generate under a new random handle using the issuer's 32-byte challenge digest. */
        @JvmStatic
        fun create(context: Context, challenge: ByteArray): KagemushaAndroidPqKeyV1 {
            val expected = PqKeyPolicyV1.identifier(challenge)
            requireCustody(context)
            val token = PqKeyPolicyV1.identifier(ByteArray(32).also { SecureRandom().nextBytes(it) })
            val alias = PqKeyPolicyV1.alias(token)
            val store = PqKeyStoreV1.store()
            return PqKeyPolicyV1.createNew(
                occupied = { store.containsAlias(alias) },
                remove = { store.deleteEntry(alias) },
            ) {
                val pin = PqKeyStoreV1.generate(alias, expected)
                val material = PqKeyStoreV1.read(store, token, pin)
                check(MessageDigest.isEqual(expected, material.challenge)) { "Attestation challenge mismatch" }
                KagemushaAndroidPqKeyV1(context.applicationContext ?: context, token, pin, material.chain)
            }
        }

        /** Reopen exactly the independently authorized key. A missing or changed key is terminal. */
        @JvmStatic
        fun reopen(context: Context, handle: ByteArray, expectedPublicKey: ByteArray): KagemushaAndroidPqKeyV1 {
            val token = PqKeyPolicyV1.identifier(handle)
            require(MlDsaPublicKeyAdmission.isValid(expectedPublicKey)) { "Invalid endorsement pin" }
            val pin = expectedPublicKey.copyOf()
            requireCustody(context)
            val material = PqKeyStoreV1.read(PqKeyStoreV1.store(), token, pin)
            return KagemushaAndroidPqKeyV1(context.applicationContext ?: context, token, pin, material.chain)
        }
    }
}

/** Platform-independent readback rules exercised without generating or importing a private key. */
internal object PqKeyPolicyV1 {
    // RFC 9881. SubjectPublicKeyInfo for id-ml-dsa-65, absent parameters,
    // an exact 1,952-byte BIT STRING and zero unused bits.
    private val prefix = byteArrayOf(
        0x30, 0x82.toByte(), 0x07, 0xb2.toByte(), 0x30, 0x0b, 0x06, 0x09,
        0x60, 0x86.toByte(), 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12,
        0x03, 0x82.toByte(), 0x07, 0xa1.toByte(), 0x00,
    )

    fun supported(api: Int, hasKeystore: (Int) -> Boolean): Boolean =
        api >= 37 && hasKeystore(500)

    fun identifier(value: ByteArray): ByteArray {
        require(value.size == 32) { "Invalid endorsement identifier width" }
        return value.copyOf().also { copy -> require(copy.any { it != 0.toByte() }) }
    }

    fun digest(value: ByteArray): ByteArray {
        require(value.size == 48) { "Invalid endorsement digest width" }
        return value.copyOf()
    }

    fun alias(token: ByteArray): String =
        identifier(token).joinToString("", prefix = "kgm-pq65-v1-") { "%02x".format(it.toInt() and 255) }

    fun raw(spki: ByteArray): ByteArray {
        require(spki.size == prefix.size + MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH &&
            prefix.indices.all { spki[it] == prefix[it] }) { "Invalid ML-DSA-65 public key encoding" }
        return spki.copyOfRange(prefix.size, spki.size).also { require(MlDsaPublicKeyAdmission.isValid(it)) }
    }

    fun checkHardware(level: Int, origin: Int, purposes: Int, uses: Int, digests: Array<out String>) {
        check((level == KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT ||
            level == KeyProperties.SECURITY_LEVEL_STRONGBOX) &&
            origin == KeyProperties.ORIGIN_GENERATED && purposes == KeyProperties.PURPOSE_SIGN &&
            uses == KeyProperties.UNRESTRICTED_USAGE_COUNT &&
            digests.singleOrNull() == KeyProperties.DIGEST_NONE) { "Endorsement key policy mismatch" }
    }

    fun <T> createNew(occupied: () -> Boolean, remove: () -> Unit, create: () -> T): T {
        check(!occupied()) { "Endorsement handle already occupied" }
        return try {
            create()
        } catch (failure: Throwable) {
            try {
                remove()
                check(!occupied()) { "Failed to remove unaccepted endorsement key" }
            } catch (cleanup: Throwable) {
                failure.addSuppressed(cleanup)
            }
            throw failure
        }
    }
}

@android.annotation.TargetApi(37)
private object PqKeyStoreV1 {
    private const val STORE = "AndroidKeyStore"

    fun store(): KeyStore = KeyStore.getInstance(STORE).apply { load(null) }

    fun generate(alias: String, challenge: ByteArray): ByteArray {
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
            .setDigests(KeyProperties.DIGEST_NONE)
            .setAttestationChallenge(challenge.copyOf())
            .build()
        val pair = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_ML_DSA_65, STORE).run {
            initialize(spec)
            generateKeyPair()
        }
        check(pair.private.encoded == null) { "Exportable endorsement key" }
        return PqKeyPolicyV1.raw(pair.public.encoded)
    }

    fun read(store: KeyStore, token: ByteArray, pin: ByteArray): Material {
        val alias = PqKeyPolicyV1.alias(token)
        val key = store.getKey(alias, null) as? PrivateKey ?: error("Endorsement key unavailable")
        check(key.encoded == null && (key.algorithm == KeyProperties.KEY_ALGORITHM_ML_DSA ||
            key.algorithm == KeyProperties.KEY_ALGORITHM_ML_DSA_65)) { "Unexpected endorsement key" }
        val info = KeyFactory.getInstance(KeyProperties.KEY_ALGORITHM_ML_DSA, STORE)
            .getKeySpec(key, KeyInfo::class.java)
        check(info.keystoreAlias == alias) { "Wrong endorsement key handle" }
        PqKeyPolicyV1.checkHardware(info.securityLevel, info.origin, info.purposes,
            info.remainingUsageCount, info.digests)
        val chain = store.getCertificateChain(alias) ?: error("Missing endorsement attestation")
        check(chain.size in 2..KAGEMUSHA_WALLET_ANDROID_CHAIN_MAX_CERTIFICATES_V1)
        val certificates = chain.map { it as? X509Certificate ?: error("Expected X.509 attestation") }
        val evidence = certificates.map { certificate ->
            val der = certificate.encoded
            check(der.size in 1..KAGEMUSHA_WALLET_ANDROID_CERTIFICATE_MAX_BYTES_V1)
            der.copyOf()
        }
        val leaf = certificates.first()
        check(MessageDigest.isEqual(PqKeyPolicyV1.raw(leaf.publicKey.encoded), pin)) { "Endorsement pin mismatch" }
        val challenge = PqKeyPolicyV1.identifier(AndroidKeyAttestationOriginalV1.challenge(certificates))
        return Material(key, leaf, evidence, challenge)
    }

    class Material(
        private val key: PrivateKey,
        private val leaf: X509Certificate,
        val chain: List<ByteArray>,
        val challenge: ByteArray,
    ) {
        @JvmSynthetic
        internal fun sign(message: ByteArray): ByteArray {
            require(message.size == 48)
            val signature = Signature.getInstance(KeyProperties.KEY_ALGORITHM_ML_DSA).run {
                initSign(key)
                update(message)
                sign()
            }
            check(SignatureAdmission.isValid(SigningAlgorithm.ML_DSA, signature))
            val valid = Signature.getInstance(KeyProperties.KEY_ALGORITHM_ML_DSA).run {
                initVerify(leaf.publicKey)
                update(message)
                verify(signature)
            }
            check(valid) { "Hardware endorsement verification failed" }
            return signature
        }
    }
}
