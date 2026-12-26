package org.hyperledger.iroha.sdk.client.queue

import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.junit.jupiter.api.io.TempDir
import org.junit.jupiter.api.parallel.ResourceLock
import org.junit.jupiter.api.parallel.Resources

/** Regression tests for local staging and recovery of signed transactions. */
class PendingTransactionQueueTest {
    @TempDir
    lateinit var root: Path

    private fun transaction(id: Int) = SignedTransaction(
        byteArrayOf(id.toByte()), ByteArray(64) { 2 }, TestEd25519Keys.witness(3), "test", "key-$id",
    )

    private fun PendingTransactionQueue.drainIds(): List<Int> =
        drain().map { it.encodedPayload().single().toInt() }

    @Test
    fun appendingAfterAnUnterminatedRecordPreservesBothTransactions() {
        val path = root.resolve("pending.log")
        FilePendingTransactionQueue(path).enqueue(transaction(1))
        val line = Files.readAllLines(path).single()
        Files.write(path, line.toByteArray())

        val queue = FilePendingTransactionQueue(path)
        queue.enqueue(transaction(2))
        assertEquals(2, queue.size())
        assertEquals(listOf(1, 2), FilePendingTransactionQueue(path).drainIds())
    }

    @Test
    fun tornTailRejectsAppendWithoutChangingTheLog() {
        val path = root.resolve("pending.log")
        FilePendingTransactionQueue(path).enqueue(transaction(1))
        Files.write(path, "TlJUMA".toByteArray(), StandardOpenOption.APPEND)
        val before = Files.readAllBytes(path)
        val queue = FilePendingTransactionQueue(path)

        assertFailsWith<IOException> { queue.enqueue(transaction(2)) }
        assertContentEquals(before, Files.readAllBytes(path))
        assertFailsWith<IOException> { queue.drain() }
        assertContentEquals(before, Files.readAllBytes(path))
    }

    @Test
    fun duplicateNumericDirectoryNamesCannotReplayTheSameRecord() {
        val queue = DirectoryPendingTransactionQueue(root)
        queue.enqueue(transaction(1))
        val canonical = root.resolve("pending-00000000000000000000.bin")
        val alias = Files.copy(canonical, root.resolve("pending-0.bin"))
        assertFailsWith<IOException> { queue.drain() }
        assertFailsWith<IOException> { DirectoryPendingTransactionQueue(root) }
        assertContentEquals(Files.readAllBytes(canonical), Files.readAllBytes(alias))
        Files.delete(alias)
        assertEquals(listOf(1), queue.drainIds())
    }

    @Test
    fun interruptedPublicationCannotBecomeAPendingRecord() {
        val queue = DirectoryPendingTransactionQueue(root)
        val unfinished = Files.write(root.resolve(".pending-123.tmp"), byteArrayOf(1))
        val canonical = root.resolve("pending-00000000000000000000.bin")
        val existing = PendingTransactionRecordCodec.encode(transaction(1))
        Files.write(canonical, existing)
        assertFailsWith<IOException> { queue.enqueue(transaction(2)) }
        assertContentEquals(existing, Files.readAllBytes(canonical))
        val reopened = DirectoryPendingTransactionQueue(root)
        reopened.enqueue(transaction(2))
        assertEquals(listOf(1, 2), reopened.drainIds())
        assertEquals(listOf(unfinished), Files.newDirectoryStream(root).use { it.toList() })
    }

    @Test
    @ResourceLock(Resources.LOCALE)
    fun directoryNamesStayReadableAcrossFormatLocales() {
        val original = Locale.getDefault(Locale.Category.FORMAT)
        try {
            Locale.setDefault(Locale.Category.FORMAT, Locale.forLanguageTag("ar-EG-u-nu-arab"))
            DirectoryPendingTransactionQueue(root).enqueue(transaction(1))
        } finally {
            Locale.setDefault(Locale.Category.FORMAT, original)
        }
        assertTrue(Files.exists(root.resolve("pending-00000000000000000000.bin")))
        assertEquals(listOf(1), DirectoryPendingTransactionQueue(root).drainIds())
    }

    @Test
    fun corruptTailLeavesAllDirectoryRecordsAvailableForRecovery() {
        val queue = DirectoryPendingTransactionQueue(root)
        queue.enqueue(transaction(1))
        queue.enqueue(transaction(2))
        val first = root.resolve("pending-00000000000000000000.bin")
        val last = root.resolve("pending-00000000000000000001.bin")
        val original = Files.readAllBytes(first)
        val repair = Files.readAllBytes(last)
        Files.write(last, byteArrayOf(1))
        assertFailsWith<IOException> { queue.drain() }
        assertEquals(2, queue.size())
        assertContentEquals(original, Files.readAllBytes(first))
        Files.write(last, repair)
        assertEquals(listOf(1, 2), queue.drainIds())
    }

    @Test
    fun directoryHandlesKeepInsertionOrderAcrossDrains() {
        val first = DirectoryPendingTransactionQueue(root)
        val second = DirectoryPendingTransactionQueue(root.resolve("."))
        first.enqueue(transaction(1))
        second.enqueue(transaction(2))
        second.enqueue(transaction(3))
        assertEquals(listOf(1, 2, 3), first.drainIds())
        second.enqueue(transaction(4))
        first.enqueue(transaction(5))
        assertEquals(listOf(4, 5), second.drainIds())
        assertEquals(0, first.size())
    }

    @Test
    fun directoryDrainsReturnEachEntryOnce() {
        assertSingleDrain(DirectoryPendingTransactionQueue(root), DirectoryPendingTransactionQueue(root))
    }

    @Test
    fun fileDrainsReturnEachEntryOnce() {
        val file = root.resolve("queue")
        assertSingleDrain(FilePendingTransactionQueue(file), FilePendingTransactionQueue(file))
    }

    private fun assertSingleDrain(first: PendingTransactionQueue, second: PendingTransactionQueue) {
        val ids = (1..32).toList()
        for (id in ids) first.enqueue(transaction(id))
        val pool = Executors.newFixedThreadPool(2)
        val ready = CountDownLatch(2)
        val start = CountDownLatch(1)
        try {
            val drains = listOf(first, second).map { queue ->
                pool.submit<List<Int>> {
                    ready.countDown()
                    start.await()
                    queue.drainIds()
                }
            }
            assertTrue(ready.await(20, TimeUnit.SECONDS))
            start.countDown()
            val results = drains.map { it.get(20, TimeUnit.SECONDS) }
            assertEquals(listOf(emptyList(), ids), results.sortedBy { it.size })
        } finally {
            pool.shutdownNow()
        }
    }

    @Test
    fun reopenedDirectoryAppendsAfterHighestPersistedId() {
        val existing = root.resolve("pending-00000000000000000007.bin")
        Files.write(existing, PendingTransactionRecordCodec.encode(transaction(1)))
        val queue = DirectoryPendingTransactionQueue(root)
        queue.enqueue(transaction(2))
        assertTrue(Files.exists(root.resolve("pending-00000000000000000008.bin")))
        assertEquals(listOf(1, 2), queue.drainIds())
    }

    @Test
    fun exhaustedDirectoryIdsCannotProduceInvisibleRecords() {
        val last = root.resolve("pending-09223372036854775807.bin")
        Files.write(last, PendingTransactionRecordCodec.encode(transaction(1)))
        val queue = DirectoryPendingTransactionQueue(root)
        assertFailsWith<IOException> { queue.enqueue(transaction(2)) }
        assertEquals(listOf(1), queue.drainIds())
        queue.enqueue(transaction(3))
        assertEquals(listOf(3), queue.drainIds())
    }

    @Test
    fun outOfRangeDirectoryIdFailsWithoutDiscardingRecords() {
        val invalid = root.resolve("pending-09223372036854775808.bin")
        val record = PendingTransactionRecordCodec.encode(transaction(1))
        Files.write(invalid, record)
        assertFailsWith<IOException> { DirectoryPendingTransactionQueue(root) }
        assertContentEquals(record, Files.readAllBytes(invalid))
    }
}
