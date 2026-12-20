// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.offline.wallet

import java.io.File
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.ToriiKagemushaWalletLedgerSelectionV1
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.offline.KagemushaWalletEnrollmentRefusalV1
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir

/** Check the loaded bridge's size contract before using either reported size for allocation. */
internal class NativeWalletFinalityBoundsV1 {
    private val packed = KagemushaWalletNativeV1.finalityBounds()
    val epochBytes = (packed ushr 32).toInt()
    val ledgerBytes = (packed and 0xffff_ffffL).toInt()

    init {
        // compact.rs sets the certificate ceiling. ledger_finality.rs adds one bootstrap
        // output row and the fixed framing allowance. Changes to either need separate review.
        assertEquals(ToriiKagemushaWalletLedgerSelectionV1.EPOCH_MAXIMUM_BYTES, epochBytes)
        assertEquals(ToriiKagemushaWalletLedgerSelectionV1.FINALITY_MAXIMUM_BYTES, ledgerBytes)
        assertEquals(epochBytes + 1024 * 1024 + 16 * 1024, ledgerBytes, "Unexpected ledger finality limit")
    }
}

/** Actual host JNI boundary checks; no installed monetary provider or phone qualification. */
@Tag("host-native")
class KagemushaWalletHostNativeV1Test {
    @TempDir lateinit var directory: File

    @BeforeEach
    fun requireCurrentNativeBridge() {
        assertTrue(NativeSignerBridge.isNativeAvailable(), "The supplied ABI-34 native bridge must load")
        assertEquals(1, KagemushaWalletNativeV1.revision())
    }

    @Test
    fun theKotlinRefusalTableIsExactlyNativesClosedTable() {
        // Native owns the closed design §2.4 table; the SDK relays codes unchanged. Every code,
        // including zero, unknown and platform-inapplicable ones, agrees for both platforms.
        for (android in listOf(true, false)) {
            for (code in (-1..300) + listOf(65_535, 65_536, Int.MAX_VALUE, Int.MIN_VALUE)) {
                val reason = KagemushaWalletEnrollmentRefusalV1.fromCode(code)?.takeIf { it.appliesTo(android) }
                val expected = reason?.let { it.holderClass.ordinal + 1 } ?: -1
                assertEquals(expected, KagemushaWalletNativeV1.enrollmentRefusal(code, android), "code $code android $android")
            }
        }
    }

    @Test
    fun registrationRelocationCallsActualJniAndRefusesMalformedOriginalData() {
        val error = assertFailsWith<KagemushaWalletExceptionV1> {
            KagemushaWalletInstallationOriginalsV1.relocateRegistrationSource(byteArrayOf(1), directory.absolutePath)
        }
        assertEquals(-1, error.status)
        assertTrue(directory.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun loadOriginalHeightOutputUsesActualJniAndClearsRefusedData() {
        val id = ByteArray(32) { 1 }
        fun validate(output: LongArray, receipt: ByteArray = byteArrayOf(1),
            finality: ByteArray = byteArrayOf(2)) =
            KagemushaWalletLoadOriginalNativeV1.validate(id, id, id,
                "not-a-canonical-account".toByteArray(Charsets.UTF_8), receipt, finality, output)
        for (length in listOf(0, 2)) {
            val output = LongArray(length) { 37 }
            assertEquals(-1, validate(output))
            assertTrue(output.all { it == 37L })
        }
        val output = longArrayOf(37)
        assertEquals(-1, validate(output))
        assertEquals(0L, output[0])
        output[0] = 41
        assertEquals(-1, validate(output, receipt = ByteArray(513)))
        assertEquals(0L, output[0])
        output[0] = 43
        assertEquals(-1, validate(output, finality = ByteArray(256 * 1024 + 1)))
        assertEquals(0L, output[0])
    }

    @Test
    fun epochSetupUsesActualJniAndRejectsMalformedInputsBeforeOwnerLookup() {
        fun call(selector: Int, low: Long = 0, high: Long = 0, token: Long = 0,
            identity: ByteArray = ByteArray(32), first: ByteArray = byteArrayOf(),
            second: ByteArray = byteArrayOf(), third: ByteArray = byteArrayOf()) =
            assertNotNull(KagemushaWalletNativeV1.setup(0, if (selector == 52 || selector == 55) 0 else 1, identity, selector, low, high,
                token, first, second, third))
        val managedMax = ToriiKagemushaWalletLedgerSelectionV1.EPOCH_MAXIMUM_BYTES
        assertEquals(1_048_576, managedMax)
        val managed = KagemushaWalletSetupInputV1(53, first = ByteArray(managedMax)).first()
        assertEquals(managedMax, managed.size)
        assertFailsWith<IllegalArgumentException> {
            KagemushaWalletSetupInputV1(53, first = ByteArray(managedMax + 1))
        }
        val nativeMax = NativeWalletFinalityBoundsV1().epochBytes
        for (reply in listOf(call(52), call(53, first = byteArrayOf(1)),
            call(53, first = managed), call(53, first = ByteArray(nativeMax)),
            call(53, low = -1, first = byteArrayOf(1)))) {
            assertEquals(-2, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
        val malformed = listOf(
            call(52, low = 1), call(52, first = byteArrayOf(1)),
            call(53), call(53, high = 1, first = byteArrayOf(1)),
            call(53, token = 1, first = byteArrayOf(1)),
            call(53, identity = ByteArray(32) { 1 }, first = byteArrayOf(1)),
            call(53, first = ByteArray(nativeMax + 1)),
            call(53, first = byteArrayOf(1), second = byteArrayOf(1)),
            call(53, first = byteArrayOf(1), third = byteArrayOf(1)),
        )
        for (reply in malformed) {
            assertEquals(-1, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
    }

    @Test
    fun fullLedgerAttemptsReachOwnerLookupOnlyWithinFinalityLimit() {
        val limit = NativeWalletFinalityBoundsV1().ledgerBytes
        val claim = ByteArray(16_384)
        val wire = ByteArray(65_536)
        // An invalid owner distinguishes accepted intake (-2) from a malformed frame (-1).
        for ((size, status) in listOf(limit to -2, limit + 1 to -1)) {
            val proof = ByteArray(size)
            fun call(selector: Int, first: ByteArray, second: ByteArray, third: ByteArray) =
                assertNotNull(KagemushaWalletNativeV1.setup(
                    0, 1, ByteArray(32), selector, 0, 0, 0, first, second, third))
            assertEquals(status, call(34, claim, wire, proof).status)
            assertEquals(status, call(36, wire, proof, byteArrayOf()).status)
        }
    }

    @Test
    fun durableReceiptAndPaymentCompanionSetupUseActualJniAndCheckBoundsBeforeOwnerLookup() {
        // Handle zero cannot own a wallet. These originals exercise intake shape only:
        // admitted selectors reach owner lookup (-2), while malformed calls stop at -1.
        fun call(selector: Int, identity: ByteArray, first: ByteArray = byteArrayOf(1),
            second: ByteArray = byteArrayOf(), third: ByteArray = byteArrayOf(),
            low: Long = 0, high: Long = 0, token: Long = 0) =
            assertNotNull(KagemushaWalletNativeV1.setup(0, if (selector == 52 || selector == 55) 0 else 1, identity, selector, low, high,
                token, first, second, third))
        for (selector in listOf(56, 55)) {
            val id = if (selector == 56) ByteArray(32) { 1 } else ByteArray(32)
            for (length in listOf(1, 10_034)) {
                val reply = call(selector, id, first = ByteArray(length) { 1 })
                assertEquals(-2, reply.status, "selector $selector length $length must reach owner lookup")
                assertEquals(-1, reply.reason)
                assertEquals(0, reply.platformCode)
                assertTrue(reply.bytes().isEmpty())
            }
            val wrongIdentity = if (selector == 56) ByteArray(32) else ByteArray(32) { 1 }
            val malformed = listOf(
                "empty identity" to call(selector, byteArrayOf()),
                "short identity" to call(selector, ByteArray(31)),
                "long identity" to call(selector, ByteArray(33)),
                "wrong identity value" to call(selector, wrongIdentity),
                "empty original" to call(selector, id, first = byteArrayOf()),
                "oversized original" to call(selector, id, first = ByteArray(10_035)),
                "second original" to call(selector, id, second = byteArrayOf(1)),
                "third original" to call(selector, id, third = byteArrayOf(1)),
                "low amount" to call(selector, id, low = 1),
                "high amount" to call(selector, id, high = 1),
                "token" to call(selector, id, token = 1),
            )
            for ((label, reply) in malformed) {
                assertEquals(-1, reply.status, "selector $selector $label must fail before owner lookup")
                assertEquals(-1, reply.reason)
                assertEquals(0, reply.platformCode)
                assertTrue(reply.bytes().isEmpty())
            }
        }
    }

    @Test
    fun closeLoadsReplayUsesActualJniAndCannotInventAPriorClosure() {
        val id = ByteArray(32) { 9 }
        fun call(identity: ByteArray = id, token: Long = 0, first: ByteArray = byteArrayOf()) =
            assertNotNull(KagemushaWalletNativeV1.setup(0, 1, identity, 19, 0, 0, token,
                first, byteArrayOf(), byteArrayOf()))
        val unknown = call()
        assertEquals(-2, unknown.status)
        assertTrue(unknown.bytes().isEmpty())
        for (reply in listOf(call(ByteArray(32)), call(id.copyOf(31)), call(token = 1),
            call(first = byteArrayOf(1)))) {
            assertEquals(-1, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
    }

    @Test
    fun heldFeeClaimUsesActualJniAndRequiresAnOwnerAndAllThreeOriginals() {
        fun call(exchange: Long = 0, first: ByteArray = byteArrayOf(1), second: ByteArray = byteArrayOf(2),
            third: ByteArray = byteArrayOf(3)) =
            assertNotNull(KagemushaWalletNativeV1.setup(0, exchange, ByteArray(32), 60, 0, 0, 0,
                first, second, third))
        val unknown = call()
        assertEquals(-2, unknown.status)
        assertTrue(unknown.bytes().isEmpty())
        for (reply in listOf(call(exchange = 1), call(first = byteArrayOf()), call(second = byteArrayOf()),
            call(third = byteArrayOf()), call(first = ByteArray(10_035)), call(second = ByteArray(10_035)),
            call(third = ByteArray(16_385)))) {
            assertEquals(-1, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
    }

    @Test
    fun unloadSetupUsesActualJniAndNeverInventsACompletedClaim() {
        val id = ByteArray(32) { 9 }
        fun call(identity: ByteArray = id, beneficiary: ByteArray = byteArrayOf(), token: Long = 0) =
            assertNotNull(KagemushaWalletNativeV1.setup(0, 0, identity, 45, 0, 0, token,
                beneficiary, byteArrayOf(), byteArrayOf()))
        val unknown = call()
        assertEquals(-2, unknown.status)
        assertEquals(-1, unknown.reason)
        assertEquals(0, unknown.platformCode)
        assertTrue(unknown.bytes().isEmpty())
        for (invalid in listOf(call(ByteArray(32)), call(beneficiary = ByteArray(16_385)), call(token = 1))) {
            assertEquals(-1, invalid.status)
            assertTrue(invalid.bytes().isEmpty())
        }
    }

    @Test
    fun unavailableArtifactsNeverOpenAnOwnerOrMutateCustody() {
        val keys = TestKeyStoreV1()
        val platform = KagemushaWalletAndroidPlatformV1.create(TestEnvironmentV1(directory), keys)
        fun files() = directory.walkTopDown().filter { it.isFile }
            .associate { it.relativeTo(directory).path to it.readBytes().toList() }
        val before = files()
        val probes = keys.getKeyCalls
        val id = ByteArray(32) { 1 }
        repeat(2) {
            val error = assertFailsWith<KagemushaWalletExceptionV1> {
                KagemushaWalletRuntimeV1(Long.MAX_VALUE, Any()).begin(KagemushaWalletOpenOriginalsV1(id, id, id, id, id))
            }
            assertEquals(KagemushaWalletExceptionV1.ARTIFACTS_UNAVAILABLE, error.status)
        }
        assertEquals(before, files())
        assertEquals(probes, keys.getKeyCalls)
        assertTrue(keys.generated.isEmpty())
        assertEquals(0, keys.signCalls)
        assertEquals(0, keys.deleteCalls)
    }

    @Test
    fun unknownHandlesReturnExactFailureObjectsAndNeverCompletionBytes() {
        val id = ByteArray(32) { 1 }
        for (operation in 1..5) {
            val first = if (operation == 1 || operation == 4 || operation == 5) id else byteArrayOf()
            val second = if (operation == 4) id else byteArrayOf()
            val reply = assertNotNull(KagemushaWalletNativeV1.call(0, operation, first, second))
            assertEquals(-2, reply.status)
            assertEquals(-1, reply.reason)
            assertEquals(0, reply.platformCode)
            assertTrue(reply.bytes().isEmpty())
        }
        val execute = assertNotNull(KagemushaWalletNativeV1.execute(0, 1, id, 9, 0, 0, byteArrayOf(), byteArrayOf(), byteArrayOf()))
        assertEquals(-2, execute.status)
        assertTrue(execute.bytes().isEmpty())
        val snapshot = assertNotNull(KagemushaWalletNativeV1.snapshot(0))
        assertEquals(-2, snapshot.status)
        assertEquals(-1, snapshot.reason)
        assertEquals(0, snapshot.platformCode)
        assertFailsWith<KagemushaWalletExceptionV1> { KagemushaWalletSnapshotV1(snapshot) }
        assertEquals(-2, KagemushaWalletNativeV1.close(0))
        assertEquals(-2, KagemushaWalletNativeV1.activity(0, 1, 0))
        assertEquals(-1, KagemushaWalletNativeV1.activity(0, 2, 0))
    }

    @Test
    fun malformedNativeCallsRejectBeforeUnknownHandleLookup() {
        val id = ByteArray(32) { 1 }
        val platform = KagemushaWalletAndroidPlatformV1.create(TestEnvironmentV1(directory), TestKeyStoreV1())
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.openBeginWithAccountKey(0, byteArrayOf(), id, id, id, id)).status)
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.openBeginWithAccountKey(0, id, id, ByteArray(4097), id, id)).status)
        assertEquals(-4, assertNotNull(KagemushaWalletNativeV1.openFinishWithAccountKey(0, id, ByteArray(64))).status)
        // The account key is exactly 32 bytes at begin and finish, refused before owner lookup.
        for (key in listOf(byteArrayOf(), ByteArray(31), ByteArray(33))) {
            assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.openBeginWithAccountKey(0, id, id, id, key, id)).status)
            assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.openFinishWithAccountKey(0, key, ByteArray(64))).status)
        }
        assertEquals(-4, KagemushaWalletNativeV1.openCancel(0))
        val cases = listOf(
            Triple(0, byteArrayOf(), byteArrayOf()),
            Triple(1, ByteArray(31), byteArrayOf()),
            Triple(2, byteArrayOf(1), byteArrayOf()),
            Triple(3, byteArrayOf(), byteArrayOf(1)),
            Triple(4, ByteArray(31), id),
            Triple(4, id, ByteArray(31)),
            Triple(99, byteArrayOf(), byteArrayOf()),
        )
        for (selector in 0..10) {
            val reply = assertNotNull(KagemushaWalletNativeV1.execute(0, 1, id, selector, 0, 0,
                ByteArray(2_228_737), byteArrayOf(), byteArrayOf()))
            assertEquals(-1, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
        for ((operation, first, second) in cases) {
            val reply = assertNotNull(KagemushaWalletNativeV1.call(0, operation, first, second))
            assertEquals(-1, reply.status)
            assertEquals(-1, reply.reason)
            assertEquals(0, reply.platformCode)
            assertTrue(reply.bytes().isEmpty())
        }
    }

    @Test
    fun spartanAccountCallsTakeExactlyA32ByteKeyBeforeOwnerLookup() {
        // Both begin forms and authorize refuse any key but 32 bytes (-1) before the handle is
        // looked up; a 32-byte key passes the boundary and finds no owner (-4).
        val handle = -1L
        val credential = ByteArray(596) { 1 }
        val certificate = ByteArray(172) { 2 }
        val account = ByteArray(8) { 3 }
        val asset = ByteArray(8) { 4 }
        val result = ByteArray(64) { 5 }
        val signature = ByteArray(64) { 6 }
        val absent = byteArrayOf()
        fun begin(key: ByteArray) =
            assertNotNull(NativeSpartanBridge.beginAccountWithAccountKey(handle, credential, certificate, account, key, asset)).status
        fun beginResult(key: ByteArray) =
            assertNotNull(NativeSpartanBridge.beginAccountWithAccountKey(handle, result, absent, account, key, absent)).status
        fun authorize(key: ByteArray) =
            assertNotNull(NativeSpartanBridge.authorizeAccountWithAccountKey(handle, key, signature)).status
        for (key in listOf(byteArrayOf(), ByteArray(31), ByteArray(33))) {
            assertEquals(-1, begin(key), "split form, key of ${key.size} bytes")
            assertEquals(-1, beginResult(key), "result form, key of ${key.size} bytes")
            assertEquals(-1, authorize(key), "authorize, key of ${key.size} bytes")
        }
        val key = ByteArray(32) { 7 }
        assertEquals(-4, begin(key))
        assertEquals(-4, beginResult(key))
        assertEquals(-4, authorize(key))
    }

    @Test
    fun enrollmentOriginalsRequireNativeProvisioningAndBoundsPrecedeLookup() {
        fun enrollment(selector: Int, first: ByteArray = byteArrayOf(), second: ByteArray = byteArrayOf(),
            third: ByteArray = byteArrayOf(), certificates: Array<ByteArray> = emptyArray(), key: ByteArray = byteArrayOf()) =
            assertNotNull(KagemushaWalletNativeV1.enrollmentWithAccountKey(Long.MAX_VALUE, selector, first, second, key, third, certificates))
        val id = ByteArray(32) { 1 }
        val originals = listOf(
            enrollment(0, id, id, id, key = id), enrollment(1, ByteArray(64), key = id), enrollment(2),
            // Android E5 is the KeyMint chain only (2-8 certificates); no token rides along.
            enrollment(3, certificates = arrayOf(byteArrayOf(2), byteArrayOf(3))),
            enrollment(3, certificates = Array(4) { ByteArray(16384) { 7 } }),
            enrollment(4, id, byteArrayOf(1), byteArrayOf(2)), enrollment(5, ByteArray(64), key = id),
            enrollment(6, byteArrayOf(1)), enrollment(7), enrollment(8, key = id), enrollment(9, byteArrayOf(1)), enrollment(10),
            enrollment(12, byteArrayOf(1), byteArrayOf(2), key = id),
        )
        for (reply in originals) {
            assertEquals(-4, reply.status)
            assertEquals(-1, reply.reason)
            assertEquals(0, reply.platformCode)
            assertTrue(reply.bytes().isEmpty())
        }
        val malformed = listOf(
            enrollment(0, ByteArray(33), id, id, key = id), enrollment(1, ByteArray(65), key = id),
            // Selectors 0, 1, 5, 8 and 12 require exactly a 32-byte account key; others take none.
            enrollment(0, id, id, id), enrollment(0, id, id, id, key = ByteArray(31)),
            enrollment(1, ByteArray(64), key = ByteArray(33)), enrollment(5, ByteArray(64)), enrollment(8),
            enrollment(12, byteArrayOf(1), byteArrayOf(2)), enrollment(2, key = id), enrollment(10, key = id),
            enrollment(2, byteArrayOf(1)), enrollment(3, ByteArray(65537)),
            // A retired Play Integrity token, a short, long or oversized chain are refused.
            enrollment(3, byteArrayOf(1), certificates = arrayOf(byteArrayOf(2), byteArrayOf(3))),
            enrollment(3, certificates = arrayOf(byteArrayOf(2))),
            enrollment(3, certificates = Array(9) { byteArrayOf(1) }),
            enrollment(3, certificates = arrayOf(byteArrayOf(2), ByteArray(16385))),
            enrollment(3, certificates = Array(5) { ByteArray(16384) { 7 } }),
            enrollment(4, id, byteArrayOf(1), ByteArray(4097)),
            enrollment(10, byteArrayOf(1)), enrollment(9, ByteArray(2049)), enrollment(6, ByteArray(262145)), enrollment(7, byteArrayOf(1)), enrollment(99),
        )
        for (reply in malformed) {
            assertEquals(-1, reply.status)
            assertTrue(reply.bytes().isEmpty())
        }
    }
    @Test
    fun realReviewJniReturnsSeparateFailuresWithoutAdmittingUnknownOwners() {
        val id = ByteArray(32) { 1 }
        // Both required original slots must pass the shape gate before the unknown owner.
        val reply = assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 1, 0, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf(2)))
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 1, 0, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf())).status)
        assertEquals(-2, reply.status); assertEquals(-1, reply.reason); assertEquals(0, reply.platformCode)
        // Strict negative Review parsing checks every private zero token/high/detail/bytes
        // field. A malformed negative reply yields INVALID_NATIVE_OUTPUT rather than -2.
        assertTrue(reply.cleanupToken()==null)
        val refusal=assertFailsWith<KagemushaWalletExceptionV1> {
            reply.decision(Any(), id, KagemushaWalletReviewProjectionV1.Kind.SEND)
        }
        assertEquals(-2,refusal.status)
        for (selector in listOf(0, 2, 9, 99)) {
            assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, selector, 0, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf())).status)
        }
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 1, 1, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf())).status)
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 1, 0, 0, 0, byteArrayOf(), ByteArray(10_035), byteArrayOf())).status)
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 8, 1, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf())).status)
        val execution = assertNotNull(KagemushaWalletNativeV1.executeReviewed(0, 1, 1))
        assertEquals(-2, execution.status); assertTrue(execution.bytes().isEmpty())
        assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, ByteArray(31), 1, 0, 0, 0, byteArrayOf(), byteArrayOf(1), byteArrayOf(2))).status)
        for (identity in listOf(ByteArray(32), ByteArray(33))) {
            assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, identity, 1, 0, 0,
                0, byteArrayOf(), byteArrayOf(1), byteArrayOf(2))).status)
        }
        // RetainedPreparing (2) carries no projection; it must reach owner admission
        // for both money paths without granting an unknown owner a review capability.
        for ((selector, amount) in listOf(1 to 0L, 8 to 1L)) {
            val retained = assertNotNull(KagemushaWalletNativeV1.review(
                0, 1, id, selector, amount, 0, 2, byteArrayOf(),
                if (selector == 1) byteArrayOf(1) else byteArrayOf(),
                if (selector == 1) byteArrayOf(2) else byteArrayOf(),
            ))
            assertEquals(-2, retained.status)
            assertEquals(-1, retained.reason)
            assertEquals(0, retained.platformCode)
            assertTrue(retained.cleanupToken() == null)
        }
        for ((tag, expected) in listOf(3 to byteArrayOf(), 2 to byteArrayOf(1), 0 to byteArrayOf(1), 1 to byteArrayOf())) {
            assertEquals(-1, assertNotNull(KagemushaWalletNativeV1.review(0, 1, id, 1, 0, 0,
                tag, expected, byteArrayOf(1), byteArrayOf(2))).status)
        }
        assertEquals(-2, KagemushaWalletNativeV1.discardReview(0, 1, 1))
    }

    /**
     * Step 3 renamed every KAGEMUSHA export and JNI method whose argument list changed and kept no
     * alias. An `external fun` binds by its JNI name at its first call, so a stale declaration or
     * library fails there with `UnsatisfiedLinkError` rather than passing other arguments, as long
     * as the old names are gone. The current names must be present too: that proves the scan
     * reads this library's symbol names, so their absence is meaningful.
     */
    @Test
    fun theBridgeExportsOnlyTheAccountKeyNamesOfTheChangedEntries() {
        val name = System.mapLibraryName("connect_norito_bridge")
        val library = System.getProperty("java.library.path").orEmpty().split(File.pathSeparator)
            .filter { it.isNotEmpty() }.map { File(it, name) }.firstOrNull(File::isFile)
        val exported = exportedWalletNames(assertNotNull(library, "no $name on java.library.path"))
        for ((retired, current) in RENAMED_WALLET_ENTRIES) {
            assertTrue(current in exported, "$name must export $current")
            assertTrue(exported.none { it == retired || it.startsWith("${retired}__") },
                "$name must not export $retired or any of its overloads")
            if (current.startsWith(WALLET_JNI)) {
                // JNI tries the short name first. Only the reviewed descriptor may resolve.
                val short = current.substringBefore("__")
                assertEquals(setOf(current), exported.filterTo(mutableSetOf()) {
                    it == short || it.startsWith("${short}__")
                }, "unexpected JNI entry for $short")
            }
        }
    }
}

private const val WALLET_JNI = "Java_org_hyperledger_iroha_sdk_offline_wallet_"

/** Retired name to current name: the five C exports and the five JNI methods renamed in step 3. */
private val RENAMED_WALLET_ENTRIES = listOf(
    "connect_norito_kagemusha_wallet_open_begin_v1" to "connect_norito_kagemusha_wallet_open_begin_with_account_key_v1",
    "connect_norito_kagemusha_wallet_open_finish_v1" to "connect_norito_kagemusha_wallet_open_finish_with_account_key_v1",
    "connect_norito_kagemusha_spartan_begin_account_v1" to "connect_norito_kagemusha_spartan_begin_account_with_account_key_v1",
    "connect_norito_kagemusha_spartan_authorize_account_v1" to "connect_norito_kagemusha_spartan_authorize_account_with_account_key_v1",
    "connect_norito_kagemusha_wallet_enrollment_v1" to "connect_norito_kagemusha_wallet_enrollment_with_account_key_v1",
    "${WALLET_JNI}KagemushaWalletNativeV1_openBegin" to "${WALLET_JNI}KagemushaWalletNativeV1_openBeginWithAccountKey__J_3B_3B_3B_3B_3B",
    "${WALLET_JNI}KagemushaWalletNativeV1_openFinish" to "${WALLET_JNI}KagemushaWalletNativeV1_openFinishWithAccountKey__J_3B_3B",
    "${WALLET_JNI}KagemushaWalletNativeV1_enrollment" to "${WALLET_JNI}KagemushaWalletNativeV1_enrollmentWithAccountKey__JI_3B_3B_3B_3B_3_3B",
    "${WALLET_JNI}NativeSpartanBridge_beginAccount" to "${WALLET_JNI}NativeSpartanBridge_beginAccountWithAccountKey__J_3B_3B_3B_3B_3B",
    "${WALLET_JNI}NativeSpartanBridge_authorizeAccount" to "${WALLET_JNI}NativeSpartanBridge_authorizeAccountWithAccountKey__J_3B_3B",
)

/**
 * The KAGEMUSHA C and wallet JNI names in [library]'s symbol strings. A dynamic symbol string
 * table stores each exported name between NUL bytes, with the Mach-O `_` prefix on Apple hosts;
 * the file is mapped, not read onto the heap, and scanned once without an external tool.
 */
private fun exportedWalletNames(library: File): Set<String> {
    val names = HashSet<String>()
    java.io.RandomAccessFile(library, "r").use { file ->
        val buffer = file.channel.map(java.nio.channels.FileChannel.MapMode.READ_ONLY, 0, file.length())
        val run = StringBuilder()
        var clean = true
        for (index in 0 until buffer.limit()) {
            val byte = buffer.get(index).toInt()
            when {
                byte == 0 -> {
                    val name = if (run.startsWith("_")) run.substring(1) else run.toString()
                    if (clean && (name.startsWith("connect_norito_kagemusha_") || name.startsWith(WALLET_JNI))) names.add(name)
                    run.setLength(0)
                    clean = true
                }
                clean && byte in 0x21..0x7e && run.length < 256 -> run.append(byte.toChar())
                else -> clean = false
            }
        }
    }
    return names
}
