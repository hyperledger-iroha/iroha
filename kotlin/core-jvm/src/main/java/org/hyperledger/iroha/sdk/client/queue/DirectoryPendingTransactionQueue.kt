package org.hyperledger.iroha.sdk.client.queue

import java.io.IOException
import java.nio.channels.FileChannel
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.util.regex.Pattern
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.norito.NoritoException

/**
 * Directory-backed pending queue that persists each transaction as a discrete envelope file.
 *
 * This variant is intended for OEM/governed environments that want a stable on-disk layout
 * (one file per queued transaction) rather than a single append-only log. Entries survive process
 * restarts and preserve insertion order via monotonically increasing file names.
 */
class DirectoryPendingTransactionQueue @Throws(IOException::class) constructor(
    rootDir: Path
) : PendingTransactionQueue {

    private val storage = PendingQueueStorage.forPath(Files.createDirectories(rootDir))

    init {
        synchronized(storage) {
            Files.newDirectoryStream(storage.path).use { entries ->
                for (entry in entries) {
                    val id = entryId(entry) ?: continue
                    storage.highestDirectoryId = maxOf(storage.highestDirectoryId, id)
                }
            }
        }
    }

    @Throws(IOException::class)
    override fun enqueue(transaction: SignedTransaction) {
        val encoded: ByteArray
        try {
            encoded = PendingTransactionRecordCodec.encode(transaction)
        } catch (ex: NoritoException) {
            throw IOException("Failed to encode pending transaction record", ex)
        }
        synchronized(storage) {
            if (storage.highestDirectoryId == Long.MAX_VALUE) {
                throw IOException("Pending transaction directory sequence is exhausted")
            }
            val id = storage.highestDirectoryId + 1
            val path = storage.path.resolve(formatEntryName(id))
            // ATOMIC_MOVE can replace an existing target. Preserve create-new semantics
            // under the shared path lock when a record has appeared since we opened.
            if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) throw FileAlreadyExistsException(path.toString())
            val temporary = Files.createTempFile(storage.path, ".pending-", ".tmp")
            try {
                FileChannel.open(temporary, StandardOpenOption.WRITE).use { it.writePendingRecord(encoded) }
                Files.move(temporary, path, StandardCopyOption.ATOMIC_MOVE)
            } catch (failure: Exception) {
                try {
                    Files.deleteIfExists(temporary)
                } catch (cleanup: IOException) {
                    failure.addSuppressed(cleanup)
                }
                throw failure
            }
            storage.highestDirectoryId = id
        }
    }

    @Throws(IOException::class)
    override fun drain(): List<SignedTransaction> = synchronized(storage) {
        val entries = listEntriesInOrder()
        // A corrupt or unreadable entry must leave the entire batch available for recovery.
        val transactions = entries.map { decodeEnvelope(Files.readAllBytes(it)) }
        for (entry in entries) Files.delete(entry)
        if (storage.highestDirectoryId == Long.MAX_VALUE) storage.highestDirectoryId = -1L
        transactions
    }

    @Throws(IOException::class)
    override fun size(): Int = synchronized(storage) {
        Files.newDirectoryStream(storage.path).use { entries -> entries.count { entryId(it) != null } }
    }

    override fun telemetryQueueName(): String = "oem_directory"

    @Throws(IOException::class)
    private fun listEntriesInOrder(): List<Path> =
        Files.newDirectoryStream(storage.path).use { entries ->
            entries.mapNotNull { path -> entryId(path)?.let { it to path } }
                .sortedBy { it.first }
                .map { it.second }
        }

    companion object {
        private val ENTRY_PATTERN = Pattern.compile("^pending-(\\d+)\\.bin$")

        @Throws(IOException::class)
        private fun entryId(path: Path): Long? {
            val name = path.fileName.toString()
            val matcher = ENTRY_PATTERN.matcher(name)
            if (!matcher.matches()) return null
            return matcher.group(1).toLongOrNull()
                ?.takeIf { formatEntryName(it) == name }
                ?: throw IOException("Invalid pending transaction directory entry id")
        }

        @Throws(IOException::class)
        private fun decodeEnvelope(payload: ByteArray): SignedTransaction {
            try {
                return PendingTransactionRecordCodec.decode(payload)
            } catch (ex: NoritoException) {
                throw IOException("Failed to decode pending transaction record", ex)
            }
        }

        private fun formatEntryName(id: Long): String =
            "pending-${id.toString().padStart(20, '0')}.bin"
    }
}
