// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline

import java.io.File
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.bouncycastle.math.ec.rfc8032.Ed25519
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.testing.MlDsa65TestVectors

/** Public interoperability inputs with fixed, test-only key seeds. */
class IrohaPeerSpartanPqAuthorityV1Test {
    private val device = key(42)
    private val issuer = key(43)
    private val parameters = ByteArray(32) { 0x11 }
    private val policy = ByteArray(32) { 0x55 }
    private val authority = IrohaPeerSpartanPqAuthorityV1(parameters, policy, issuer.publicKey)
    private val credential = testCredential()
    private val pin = IrohaPeerSpartanPqPinV1(credential, device.publicKey)

    @Test
    fun possessionBindsTheChallengeDeviceAndExactAuthorizationAndCannotReplaceIssuance() {
        val challenge = ByteArray(32) { 0x33 }
        val message = authority.possessionDigest(pin, challenge)
        assertContentEquals(hex("191eabce1955b1f399828869460993b12ef9eaf88dadb024b2141c79522e55b7" +
            "ace152dfe30ad00314795e8d7376dd01"), message)
        val proof = sign(device, message)
        authority.verifyPossession(pin, challenge, proof)
        rejected { authority.verify(pin, proof) }
        rejected { authority.verifyPossession(pin, challenge, sign(issuer, message)) }
        rejected { authority.verifyPossession(pin, challenge.changed(1), proof) }
        rejected { authority.verifyPossession(IrohaPeerSpartanPqPinV1(credential.changed(300), device.publicKey), challenge, proof) }
        rejected { authority.possessionDigest(pin, ByteArray(32)) }
        rejected { authority.possessionDigest(pin, challenge.copyOf(31)) }
    }

    @Test
    fun authorizationMatchesIndependentDigestAndRotatesWithPolicy() {
        // Python hashlib over the 249-byte transcript with Node/OpenSSL public keys.
        val digest = authority.authorizationDigest(pin)
        assertContentEquals(hex("e521f7366f119bdc59a1c88fdb1d3b3abcc8dc161d94adb7882b745f4f46226d" +
            "11c212217361722c2eada7bc48888139"), digest)
        val signature = sign(issuer, digest)
        assertEquals(3_309, signature.size)
        authority.verify(pin, signature)
        val next = IrohaPeerSpartanPqAuthorityV1(parameters, ByteArray(32) { 0x56 }, issuer.publicKey)
        val rotated = next.authorizationDigest(pin)
        assertContentEquals(hex("23ab4a1558808377c500ea7824f468c22108fb8ee3d35114c8d5c1997398e211" +
            "1610c5c6d33ab39f3d9cf30a1b4f2d61"), rotated)
        rejected { next.verify(pin, signature) }
        val replace = sign(issuer, rotated)
        next.verify(pin, replace)
        rejected { authority.verify(pin, replace) }
    }

    @Test
    fun independentSignaturesVerifyForTheirOwnPurposeOnly() {
        val challenge = ByteArray(32) { 0x33 }
        val proof = MlDsa65TestVectors.signature("possession")
        val authorization = MlDsa65TestVectors.signature("authorization")
        authority.verifyPossession(pin, challenge, proof)
        authority.verify(pin, authorization)
        rejected { authority.verify(pin, proof) }
        rejected { authority.verifyPossession(pin, challenge, authorization) }
        rejected { authority.verifyPossession(pin, challenge.changed(0), proof) }
        for (offset in listOf(0, 48, 3_248, 3_308)) {
            rejected { authority.verifyPossession(pin, challenge, proof.changed(offset)) }
            rejected { authority.verify(pin, authorization.changed(offset)) }
        }
    }

    @Test
    fun verifiesIssuerAndAllOriginalsWithoutSelfAuthorization() {
        val digest = authority.authorizationDigest(pin)
        val signature = sign(issuer, digest)
        val other = key(44)
        rejected { authority.verify(pin, sign(device, digest)) }
        rejected { IrohaPeerSpartanPqAuthorityV1(parameters, policy, other.publicKey).verify(pin, signature) }
        rejected { IrohaPeerSpartanPqAuthorityV1(parameters.changed(0), policy, issuer.publicKey).verify(pin, signature) }
        rejected { authority.verify(IrohaPeerSpartanPqPinV1(credential, other.publicKey), signature) }
        for (offset in listOf(2, 34, 66, 98, 500, 595)) {
            val altered = IrohaPeerSpartanPqPinV1(credential.changed(offset), device.publicKey)
            rejected { authority.verify(altered, signature) }
        }
        val issuerPin = IrohaPeerSpartanPqPinV1(credential, issuer.publicKey)
        rejected { authority.authorizationDigest(issuerPin) }
        rejected { authority.verify(issuerPin, signature) }
        for (bad in listOf(signature.changed(0), signature.copyOf(3_308), signature + 0.toByte(), ByteArray(3_309))) {
            rejected { authority.verify(pin, bad) }
        }
    }

    @Test
    fun rejectsEmptyAndWrongLengthRootsAndCopiesMutableInputs() {
        val publicKey = issuer.publicKey
        for (bad in listOf(ByteArray(32), ByteArray(31) { 1 }, ByteArray(33) { 1 })) {
            rejected { IrohaPeerSpartanPqAuthorityV1(bad, policy, publicKey) }
            rejected { IrohaPeerSpartanPqAuthorityV1(parameters, bad, publicKey) }
        }
        for (bad in listOf(ByteArray(1_952), publicKey.copyOf(1_951), publicKey + 0.toByte())) {
            rejected { IrohaPeerSpartanPqAuthorityV1(parameters, policy, bad) }
        }
        val independent = IrohaPeerSpartanPqAuthorityV1(parameters, policy, publicKey)
        val expected = authority.authorizationDigest(pin)
        publicKey.fill(0)
        parameters.fill(0)
        policy.fill(0)
        independent.parameterId().fill(0)
        independent.policyDigest().fill(0)
        independent.issuerKey().fill(0)
        independent.authorizationDigest(pin).fill(0)
        assertContentEquals(ByteArray(32) { 0x11 }, independent.parameterId())
        assertContentEquals(ByteArray(32) { 0x55 }, independent.policyDigest())
        assertContentEquals(issuer.publicKey, independent.issuerKey())
        assertContentEquals(expected, independent.authorizationDigest(pin))
        independent.verify(pin, sign(issuer, expected))
        assertEquals("IrohaPeerSpartanPqAuthorityV1(originals=[REDACTED])", independent.toString())
    }

    private companion object {
        fun key(seed: Int) = MlDsa65TestVectors.key(seed)

        fun sign(key: MlDsa65TestVectors.Key, message: ByteArray): ByteArray = key.sign(message)

        fun ByteArray.changed(index: Int) = copyOf().apply { this[index] = (this[index].toInt() xor 1).toByte() }

        fun rejected(block: () -> Unit) {
            assertFailsWith<IllegalArgumentException>(block = block)
        }
    }
}

private fun hex(value: String) = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

private fun testCredential() = byteArrayOf(1, 0) + ByteArray(32) { 0x51 } + ByteArray(32) { 0x52 } +
    ByteArray(32) { 3 } + ByteArray(32) { 4 } +
    hex("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296" +
        "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5") +
    ByteArray(401) { 33 }

/** An issuer service without the native bridge must refuse even genuine signatures. */
class IrohaPeerSpartanPqNativeUnavailableTest {
    @Test
    fun genuineSignaturesAreRefusedInAFreshJvmWithoutTheNativeBridge() {
        val directory = Files.createTempDirectory("iroha-spartan-pq-native-absent-").toFile()
        try {
            val output = File(directory, "probe.log")
            val classpath = listOf(SpartanPqNativeAbsenceProbe::class.java, IrohaPeerSpartanPqAuthorityV1::class.java,
                Unit::class.java, Ed25519::class.java).map {
                File(it.protectionDomain.codeSource.location.toURI()).absolutePath
            }.distinct().joinToString(File.pathSeparator)
            val process = ProcessBuilder(File(System.getProperty("java.home"), "bin/java").absolutePath,
                "-Djava.library.path=${directory.absolutePath}", "-cp", classpath,
                SpartanPqNativeAbsenceProbe::class.java.name)
                .redirectErrorStream(true).redirectOutput(output).start()
            assertTrue(process.waitFor(30, TimeUnit.SECONDS), "native absence probe did not exit")
            assertEquals(0, process.exitValue(), output.readText())
            assertEquals("3 genuine signatures refused without the native bridge", output.readText().trim())
        } finally {
            directory.deleteRecursively()
        }
    }
}

/** Fresh-process probe over the public calls, with OpenSSL signatures that verify elsewhere. */
object SpartanPqNativeAbsenceProbe {
    @JvmStatic
    fun main(args: Array<String>) {
        check(args.isEmpty() && !NativeSignerBridge.isNativeAvailable())
        val authority = IrohaPeerSpartanPqAuthorityV1(
            ByteArray(32) { 0x11 }, ByteArray(32) { 0x55 }, MlDsa65TestVectors.key(43).publicKey)
        val pin = IrohaPeerSpartanPqPinV1(testCredential(), MlDsa65TestVectors.key(42).publicKey)
        val proof = MlDsa65TestVectors.signature("possession")
        val calls = listOf<() -> Unit>(
            { authority.verify(pin, MlDsa65TestVectors.signature("authorization")) },
            { authority.verifyPossession(pin, ByteArray(32) { 0x33 }, proof) },
            { verifySpartanPqSignatureV1(MlDsa65TestVectors.key(43).publicKey, MlDsa65TestVectors.signature("payment")) {
                hex("a171447dff6dd45718ca9b1eede1bf38d273900fcd40d4471c3d627199d69b35" +
                    "475cc31fc87a9dd1ae10ef4c9cc044b6")
            } },
        )
        for (call in calls) {
            val failure = try { call(); null } catch (error: RuntimeException) { error }
            check(failure is IllegalStateException &&
                failure.message == "connect_norito_bridge is not available in this runtime") { "Unexpected: $failure" }
        }
        println("${calls.size} genuine signatures refused without the native bridge")
    }
}
