package org.hyperledger.iroha.sdk.client.queue

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import kotlin.io.encoding.Base64
import kotlin.io.encoding.ExperimentalEncodingApi
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.norito.NoritoException

/**
 * File-backed queue that persists transactions as Base64-encoded records separated by newlines.
 *
 * Each line contains a Base64-encoded canonical pending-transaction record.
 *
 * The queue preserves insertion order and truncates the file after decoding all entries.
 */
@OptIn(ExperimentalEncodingApi::class)
class FilePendingTransactionQueue @Throws(IOException::class) constructor(
    queueFile: Path
) : PendingTransactionQueue {

    private val lock: PendingQueueStorage
    private val queueFile: Path

    init {
        val parent = queueFile.parent
        if (parent != null) {
            Files.createDirectories(parent)
        }
        if (!Files.exists(queueFile)) {
            try {
                Files.createFile(queueFile)
            } catch (_: java.nio.file.FileAlreadyExistsException) {
            }
        }
        lock = PendingQueueStorage.forPath(queueFile)
        this.queueFile = lock.path
    }

    @Throws(IOException::class)
    override fun enqueue(transaction: SignedTransaction) {
        val line: String
        try {
            line = Base64.encode(PendingTransactionRecordCodec.encode(transaction))
        } catch (ex: NoritoException) {
            throw IOException("Failed to encode pending transaction record", ex)
        }
        synchronized(lock) {
            FileChannel.open(
                queueFile,
                StandardOpenOption.CREATE,
                StandardOpenOption.READ,
                StandardOpenOption.WRITE,
            ).use { channel ->
                val end = channel.size()
                val separator = System.lineSeparator()
                val prefix = if (needsSeparator(channel, end)) separator else ""
                val bytes = (prefix + line + separator).toByteArray(StandardCharsets.UTF_8)
                channel.position(end)
                try {
                    channel.writePendingRecord(bytes)
                } catch (failure: IOException) {
                    try {
                        channel.truncate(end)
                    } catch (rollback: IOException) {
                        failure.addSuppressed(rollback)
                    }
                    throw failure
                }
            }
        }
    }

    // A crash can leave a complete record without its newline. Check the exceptional
    // tail before appending, or the next Base64 record will merge with it.
    private fun needsSeparator(channel: FileChannel, end: Long): Boolean {
        if (end == 0L) return false
        val last = ByteBuffer.allocate(1)
        if (channel.read(last, end - 1) != 1) throw IOException("Cannot read the pending queue tail")
        if (last.get(0) == '\n'.code.toByte() || last.get(0) == '\r'.code.toByte()) return false
        val tail = Files.newBufferedReader(queueFile, StandardCharsets.UTF_8).useLines { it.lastOrNull() }
        if (!tail.isNullOrBlank()) decodeEntry(tail)
        return true
    }

    @Throws(IOException::class)
    override fun drain(): List<SignedTransaction> {
        synchronized(lock) {
            if (!Files.exists(queueFile)) {
                return emptyList()
            }
            val lines = Files.readAllLines(queueFile, StandardCharsets.UTF_8)
            val transactions = ArrayList<SignedTransaction>(lines.size)
            for (line in lines) {
                if (line.trim().isEmpty()) continue
                transactions.add(decodeEntry(line))
            }
            Files.write(queueFile, ByteArray(0), StandardOpenOption.TRUNCATE_EXISTING)
            return transactions
        }
    }

    @Throws(IOException::class)
    override fun size(): Int {
        synchronized(lock) {
            if (!Files.exists(queueFile)) return 0
            var count = 0
            for (line in Files.readAllLines(queueFile, StandardCharsets.UTF_8)) {
                if (line.trim().isNotEmpty()) count++
            }
            return count
        }
    }

    /** Removes all queued transactions without returning them. Primarily useful for tests. */
    @Throws(IOException::class)
    fun clear() {
        synchronized(lock) {
            if (Files.exists(queueFile)) {
                Files.write(queueFile, ByteArray(0), StandardOpenOption.TRUNCATE_EXISTING)
            }
        }
    }

    override fun telemetryQueueName(): String = "file"

    @Throws(IOException::class)
    private fun decodeEntry(line: String): SignedTransaction {
        val envelopeBytes: ByteArray
        try {
            envelopeBytes = Base64.decode(line)
        } catch (ex: IllegalArgumentException) {
            throw IOException("Failed to decode queue entry", ex)
        }
        try {
            return PendingTransactionRecordCodec.decode(envelopeBytes)
        } catch (ex: NoritoException) {
            throw IOException("Failed to decode queue entry", ex)
        }
    }

}
