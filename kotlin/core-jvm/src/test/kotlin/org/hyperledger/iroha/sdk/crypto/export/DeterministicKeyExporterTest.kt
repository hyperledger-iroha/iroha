package org.hyperledger.iroha.sdk.crypto.export

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.crypto.SoftwareKeyProvider

class DeterministicKeyExporterTest {
    @Test
    fun `import rejects a substituted Ed25519 public key`() {
        val provider = SoftwareKeyProvider(SigningAlgorithm.ED25519)
        val original = provider.generateEphemeral()
        val attacker = provider.generateEphemeral()
        val passphrase = "authenticated-key-pair".toCharArray()
        try {
            val bundle = DeterministicKeyExporter.exportKeyPair(
                original.private,
                original.public,
                "restored-account",
                passphrase,
            )
            val tampered = KeyExportBundle(
                alias = bundle.alias,
                algorithmCode = bundle.algorithmCode,
                publicKey = attacker.public.encoded,
                nonce = bundle.nonce,
                ciphertext = bundle.ciphertext,
                salt = bundle.salt,
                kdfKind = bundle.kdfKind,
                kdfWorkFactor = bundle.kdfWorkFactor,
                version = bundle.version,
            )

            assertFailsWith<KeyExportException> {
                DeterministicKeyExporter.importKeyPair(tampered, passphrase)
            }
        } finally {
            passphrase.fill('\u0000')
        }
    }

    @Test
    fun `import bounds the work factor named by the bundle`() {
        val pair = SoftwareKeyProvider(SigningAlgorithm.ED25519).generateEphemeral()
        val passphrase = "authenticated-key-pair".toCharArray()
        try {
            val exported = DeterministicKeyExporter.exportKeyPair(pair.private, pair.public, "account", passphrase)
            val imported = DeterministicKeyExporter.importKeyPair(
                KeyExportBundle.decode(exported.encode()),
                passphrase,
            )
            assertContentEquals(pair.private.encoded, imported.privateKey.encoded)

            // 17 comes first: without the limit it fails with another message instead of hanging.
            for (workFactor in intArrayOf(17, 0, Int.MAX_VALUE)) {
                val costly = KeyExportBundle(
                    alias = exported.alias,
                    algorithmCode = exported.algorithmCode,
                    publicKey = exported.publicKey,
                    nonce = exported.nonce,
                    ciphertext = exported.ciphertext,
                    salt = exported.salt,
                    kdfKind = exported.kdfKind,
                    kdfWorkFactor = workFactor,
                    version = exported.version,
                )
                val error = assertFailsWith<KeyExportException> {
                    DeterministicKeyExporter.importKeyPair(KeyExportBundle.decode(costly.encode()), passphrase)
                }
                assertEquals("KDF work factor must be 1..16, got $workFactor", error.message)
            }
        } finally {
            passphrase.fill('\u0000')
        }
    }

    @Test
    fun `export rejects an inconsistent Ed25519 key pair`() {
        val provider = SoftwareKeyProvider(SigningAlgorithm.ED25519)
        val privateKey = provider.generateEphemeral().private
        val unrelatedPublicKey = provider.generateEphemeral().public
        val passphrase = "authenticated-key-pair".toCharArray()
        try {
            assertFailsWith<KeyExportException> {
                DeterministicKeyExporter.exportKeyPair(
                    privateKey,
                    unrelatedPublicKey,
                    "inconsistent-account",
                    passphrase,
                )
            }
        } finally {
            passphrase.fill('\u0000')
        }
    }
}
