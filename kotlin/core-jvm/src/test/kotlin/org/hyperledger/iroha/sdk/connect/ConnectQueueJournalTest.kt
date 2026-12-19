package org.hyperledger.iroha.sdk.connect

import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.junit.jupiter.api.io.TempDir

/** Exercises concurrent handles, byte limits and expiry against persisted Connect records. */
class ConnectQueueJournalTest {
    @TempDir
    lateinit var root: Path

    private val direction = ConnectDirection.APP_TO_WALLET
    private val ciphertext = byteArrayOf(1, 2, 3)
    private val frameBytes = ConnectJournalRecord(
        direction, 1L, ConnectJournalRecord.computePayloadHash(ciphertext), ciphertext, 100L, 200L,
    ).encode().size

    private fun journal(bytes: Int, count: Int = 32, directory: Path = root) = ConnectQueueJournal(
        ByteArray(32) { 1 },
        JournalConfiguration(directory, count, bytes, 100L),
    )

    private fun sharedFrame(): ByteArray {
        val path = Paths.get("..", "..", "fixtures", "sdk", "connect_journal_record_v1.hex")
        return String(Files.readAllBytes(path), Charsets.US_ASCII).trim().hexToByteArray()
    }

    @Test
    fun journalHashesExactCiphertextWithBlake3AndMatchesSharedFrame() {
        val expected = sharedFrame()
        val queue = journal(expected.size)
        queue.append(direction, 1L, "payload-hash".toByteArray(), 0L, 60_000L)
        val record = queue.records(direction, 1L).single()
        assertEquals(
            "0c9013aace0ce95d2142a591dac6a41e84b9723221ef528768652f724aa75ba3",
            record.payloadHash().toHexString(),
        )
        assertContentEquals(expected, record.encode())
    }

    @Test
    fun sharedFrameRoundTripsWithFixedWidthFields() {
        val expected = sharedFrame()
        val header = expected.copyOfRange(0, NoritoHeader.HEADER_LENGTH)
        val payload = expected.copyOfRange(NoritoHeader.HEADER_LENGTH, expected.size)
        for (padding in listOf(0, 8)) {
            val frame = header + ByteArray(padding) + payload
            val decoded = ConnectJournalRecord.decode(frame, 0)
            assertEquals(frame.size, decoded.bytesConsumed)
            assertContentEquals(expected, decoded.record.encode())
        }
    }

    @Test
    fun journalRejectsNonzeroLayoutFlags() {
        for (flags in listOf(NoritoHeader.COMPACT_LEN, 0x80)) {
            val frame = sharedFrame()
            frame[NoritoHeader.HEADER_LENGTH - 1] = flags.toByte()
            assertFailsWith<ConnectJournalException> { ConnectJournalRecord.decode(frame, 0) }
        }
    }

    private fun <T> concurrentHandles(action: (ConnectQueueJournal, Int) -> T): List<T> {
        val pool = Executors.newFixedThreadPool(2)
        val start = CyclicBarrier(2)
        try {
            val tasks = listOf(root, root.resolve(".")).mapIndexed { index, directory ->
                val handle = journal(16 * frameBytes, directory = directory)
                pool.submit<T> {
                    start.await(20, TimeUnit.SECONDS)
                    action(handle, index)
                }
            }
            return tasks.map { it.get(30, TimeUnit.SECONDS) }
        } finally {
            pool.shutdownNow()
        }
    }

    @Test
    fun concurrentAppendsRetainEveryRecord() {
        val wallet = ConnectDirection.WALLET_TO_APP
        concurrentHandles { handle, index ->
            for (i in 0L until 8L) {
                handle.append(wallet, 2L * i + index, ciphertext, 100L, null)
            }
        }
        val records = journal(16 * frameBytes).records(wallet, 101L)
        assertEquals((0L until 16L).toList(), records.map { it.sequence }.sorted())
    }

    @Test
    fun concurrentPopsReturnDisjointOrderedBatches() {
        val queue = journal(16 * frameBytes)
        for (sequence in 0L until 16L) {
            queue.append(direction, sequence, ciphertext, 100L, null)
        }
        val batches = concurrentHandles { handle, _ ->
            handle.popOldest(direction, 8, 101L).map { it.sequence }
        }
        assertEquals((0L until 16L).chunked(8), batches.sortedBy { it.firstOrNull() })
        assertTrue(queue.records(direction, 101L).isEmpty())
    }

    @Test
    fun oversizedRecordCannotDisplaceAnExactFit() {
        val queue = journal(frameBytes)
        queue.append(direction, 1L, ciphertext, 100L, null)
        val result = runCatching {
            queue.append(direction, 2L, ciphertext + byteArrayOf(4), 101L, null)
        }
        val retained = journal(frameBytes).records(direction, 102L)
        assertEquals(listOf(1L), retained.map { it.sequence })
        assertContentEquals(ciphertext, retained.single().ciphertext())
        assertIs<ConnectJournalException>(result.exceptionOrNull())
    }

    @Test
    fun countLimitRetainsTheNewestRecordWhenBothFitBySize() {
        val queue = journal(2 * frameBytes, count = 1)
        queue.append(direction, 1L, ciphertext, 100L, null)
        queue.append(direction, 2L, ciphertext, 101L, null)
        assertEquals(2L, queue.popOldest(direction, 1, 102L).single().sequence)
        assertTrue(queue.records(direction, 102L).isEmpty())
    }

    @Test
    fun byteLimitKeepsTheNewestCompleteFramesIncludingAnExactFit() {
        val queue = journal(2 * frameBytes)
        for (sequence in 1L..3L) {
            queue.append(direction, sequence, ciphertext, 100L + sequence, null)
        }
        assertEquals(listOf(2L, 3L), queue.records(direction, 104L).map { it.sequence })
    }

    @Test
    fun expirationPrecedesCountAndByteEvictionEvenForANewerRecord() {
        val queue = journal(2 * frameBytes, count = 2)
        queue.append(direction, 1L, ciphertext, 100L, null)
        queue.append(direction, 2L, ciphertext, 101L, 1L)
        queue.append(direction, 3L, ciphertext, 102L, null)
        assertEquals(listOf(1L, 3L), queue.records(direction, 102L).map { it.sequence })
    }

    @Test
    fun poppingOnlyExpiredRecordsPersistsTheirRemovalAcrossClockRollback() {
        val queue = journal(frameBytes)
        queue.append(direction, 1L, ciphertext, 100L, 1L)
        assertTrue(queue.popOldest(direction, 1, 101L).isEmpty())
        assertTrue(journal(frameBytes).records(direction, 100L).isEmpty())
    }
}
