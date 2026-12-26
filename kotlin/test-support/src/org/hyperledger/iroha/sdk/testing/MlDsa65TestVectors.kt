package org.hyperledger.iroha.sdk.testing

import java.io.File
import java.util.Properties
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm

/**
 * Public ML-DSA-65 test keys and signatures made by OpenSSL, independently of the native verifier
 * under test. The fixture records each command. These keys authorize nothing.
 */
object MlDsa65TestVectors {
    private const val FIXTURE = "fixtures/kagemusha/spartan_pq_ml_dsa_65.properties"

    private val values: Properties by lazy {
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, FIXTURE) }.first(File::isFile)
        Properties().apply { file.reader(Charsets.US_ASCII).use(::load) }
    }

    /** The key whose 32-byte seed repeats [seed]. */
    class Key internal constructor(private val seed: Int) {
        val publicKey: ByteArray get() = bytes("key.$seed.public")

        /** A fresh native signature over raw bytes with empty context. */
        fun sign(message: ByteArray): ByteArray =
            NativeSignerBridge.signDetached(SigningAlgorithm.ML_DSA, bytes("key.$seed.secret"), message)
    }

    fun key(seed: Int) = Key(seed)

    /** One of the fixed OpenSSL signatures described in the fixture. */
    fun signature(name: String): ByteArray = bytes("signature.$name")

    private fun bytes(name: String): ByteArray =
        checkNotNull(values.getProperty(name)) { "Missing test vector $name" }
            .chunked(2).map { it.toInt(16).toByte() }.toByteArray()
}
