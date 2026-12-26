package org.hyperledger.iroha.sdk.connect

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.security.MessageDigest
import java.security.NoSuchAlgorithmException
import java.util.concurrent.locks.ReentrantLock
import kotlin.io.encoding.Base64
import kotlin.io.encoding.ExperimentalEncodingApi

/**
 * Connect queue journal with independent limits per direction (IOS-CONNECT-003).
 * Handles in one JVM serialize operations on the same session and direction.
 *
 * A single encoded record exceeding [JournalConfiguration.maxBytesPerQueue] raises
 * [ConnectJournalException] without changing the queue. For accepted appends, expired records
 * are removed before the oldest live records are evicted to meet the count and byte limits.
 */
class ConnectQueueJournal @Throws(ConnectJournalException::class) constructor(
    sessionId: ByteArray,
    private val configuration: JournalConfiguration = JournalConfiguration(),
) {
    private val _sessionId: ByteArray = sessionId.copyOf()
    private val storage = ConnectQueueStorage(_sessionId, configuration.rootDirectory)
    private val appQueue = ConnectJournalFile(
        ConnectDirection.APP_TO_WALLET, storage.appQueuePath, configuration,
    )
    private val walletQueue = ConnectJournalFile(
        ConnectDirection.WALLET_TO_APP, storage.walletQueuePath, configuration,
    )

    @Throws(ConnectJournalException::class)
    fun append(direction: ConnectDirection, sequence: Long, ciphertext: ByteArray) {
        append(direction, sequence, ciphertext, timestampNow(), null)
    }

    @Throws(ConnectJournalException::class)
    fun append(
        direction: ConnectDirection,
        sequence: Long,
        ciphertext: ByteArray,
        receivedAtMs: Long,
        ttlOverrideMs: Long?,
    ) {
        if (ciphertext.size > configuration.maxBytesPerQueue - ConnectJournalRecord.ENCODED_OVERHEAD) {
            throw ConnectJournalException("encoded journal record exceeds maxBytesPerQueue")
        }
        val retention = ttlOverrideMs ?: configuration.retentionMillis
        val expiresAt = Math.addExact(receivedAtMs, maxOf(retention, 1L))
        val digest = ConnectJournalRecord.computePayloadHash(ciphertext)
        val record = ConnectJournalRecord(direction, sequence, digest, ciphertext, receivedAtMs, expiresAt)
        fileFor(direction).append(record, receivedAtMs)
    }

    @Throws(ConnectJournalException::class)
    fun records(direction: ConnectDirection): List<ConnectJournalRecord> =
        records(direction, timestampNow())

    @Throws(ConnectJournalException::class)
    fun records(direction: ConnectDirection, nowMillis: Long): List<ConnectJournalRecord> =
        fileFor(direction).records(nowMillis)

    @Throws(ConnectJournalException::class)
    fun popOldest(direction: ConnectDirection, count: Int): List<ConnectJournalRecord> =
        popOldest(direction, count, timestampNow())

    @Throws(ConnectJournalException::class)
    fun popOldest(
        direction: ConnectDirection,
        count: Int,
        nowMillis: Long,
    ): List<ConnectJournalRecord> = fileFor(direction).popOldest(count, nowMillis)

    private fun fileFor(direction: ConnectDirection): ConnectJournalFile =
        if (direction == ConnectDirection.APP_TO_WALLET) appQueue else walletQueue

    private class ConnectQueueStorage(
        sessionId: ByteArray,
        rootDirectory: Path,
    ) {
        private val sessionDirectory: Path
        val appQueuePath: Path
        val walletQueuePath: Path

        init {
            val directoryName = hashSessionId(sessionId)
            sessionDirectory = rootDirectory.toAbsolutePath().normalize()
                .resolve(directoryName).normalize()
            appQueuePath = sessionDirectory.resolve("app_to_wallet.queue")
            walletQueuePath = sessionDirectory.resolve("wallet_to_app.queue")
        }

        @Throws(IOException::class)
        fun ensureSessionDirectory() {
            Files.createDirectories(sessionDirectory)
        }

        companion object {
            @OptIn(ExperimentalEncodingApi::class)
            @Throws(ConnectJournalException::class)
            private fun hashSessionId(sessionId: ByteArray): String {
                try {
                    val digest = MessageDigest.getInstance("SHA-256")
                    val hash = digest.digest(sessionId)
                    val builder = StringBuilder(hash.size * 2)
                    for (b in hash) {
                        builder.append(String.format("%02x", b))
                    }
                    return builder.toString()
                } catch (_: NoSuchAlgorithmException) {
                    return Base64.UrlSafe.encode(sessionId).replace('=', '_')
                } catch (ex: Exception) {
                    throw ConnectJournalException("failed to hash Connect session id", ex)
                }
            }
        }
    }

    private inner class ConnectJournalFile(
        direction: ConnectDirection,
        private val path: Path,
        private val configuration: JournalConfiguration,
    ) {
        private val lock = journalLock(path, direction)

        @Throws(ConnectJournalException::class)
        fun append(record: ConnectJournalRecord, nowMillis: Long) {
            lock.lock()
            try {
                storage.ensureSessionDirectory()
                val records = readLocked()
                records.add(record)
                pruneExpired(records, nowMillis)
                pruneLimits(records)
                writeLocked(records)
            } catch (ex: IOException) {
                throw ConnectJournalException("failed to append journal record", ex)
            } finally {
                lock.unlock()
            }
        }

        @Throws(ConnectJournalException::class)
        fun records(nowMillis: Long): List<ConnectJournalRecord> {
            lock.lock()
            try {
                val records = readLocked()
                if (pruneExpired(records, nowMillis)) {
                    writeLocked(records)
                }
                return records.toList()
            } finally {
                lock.unlock()
            }
        }

        @Throws(ConnectJournalException::class)
        fun popOldest(count: Int, nowMillis: Long): List<ConnectJournalRecord> {
            require(count > 0) { "count must be positive" }
            lock.lock()
            try {
                val records = readLocked()
                val expired = pruneExpired(records, nowMillis)
                val toRemove = minOf(count, records.size)
                val removed = records.take(toRemove)
                records.subList(0, toRemove).clear()
                if (expired || toRemove > 0) {
                    writeLocked(records)
                }
                return removed
            } finally {
                lock.unlock()
            }
        }

        @Throws(ConnectJournalException::class)
        private fun readLocked(): MutableList<ConnectJournalRecord> {
            if (!Files.exists(path)) {
                return ArrayList()
            }
            try {
                val bytes = Files.readAllBytes(path)
                val records = ArrayList<ConnectJournalRecord>()
                var offset = 0
                while (offset < bytes.size) {
                    val result = ConnectJournalRecord.decode(bytes, offset)
                    records.add(result.record)
                    offset += result.bytesConsumed
                }
                return records
            } catch (ex: IOException) {
                throw ConnectJournalException("failed to read journal file", ex)
            }
        }

        @Throws(ConnectJournalException::class)
        private fun writeLocked(records: List<ConnectJournalRecord>) {
            try {
                if (records.isEmpty()) {
                    Files.deleteIfExists(path)
                    return
                }
                val buffer = ByteArrayOutputStream()
                for (record in records) {
                    val encoded = record.encode()
                    buffer.write(encoded, 0, encoded.size)
                }
                val temp = path.resolveSibling(
                    "${path.fileName}.tmp-${System.nanoTime()}",
                )
                Files.createDirectories(path.parent)
                Files.write(
                    temp,
                    buffer.toByteArray(),
                    StandardOpenOption.CREATE,
                    StandardOpenOption.WRITE,
                    StandardOpenOption.TRUNCATE_EXISTING,
                )
                Files.move(temp, path, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
            } catch (ex: IOException) {
                throw ConnectJournalException("failed to write journal file", ex)
            }
        }

        private fun pruneExpired(records: MutableList<ConnectJournalRecord>, nowMillis: Long): Boolean {
            val iterator = records.iterator()
            var changed = false
            while (iterator.hasNext()) {
                val record = iterator.next()
                if (record.expiresAtMs <= nowMillis) {
                    iterator.remove()
                    changed = true
                }
            }
            return changed
        }

        private fun pruneLimits(records: MutableList<ConnectJournalRecord>) {
            // Count backwards from the newest record to avoid overflowing a sum of frame sizes.
            val earliest = maxOf(0, records.size - configuration.maxRecordsPerQueue)
            var first = records.size
            var remaining = configuration.maxBytesPerQueue
            while (first > earliest) {
                val length = records[first - 1].encodedLength()
                if (length > remaining) break
                remaining -= length
                first--
            }
            if (first > 0) records.subList(0, first).clear()
        }
    }

    companion object {
        // Bound lock storage across sessions. Key on the hashed session directory name so
        // different paths to the same root still protect the entire read/modify/write cycle.
        private val locks = Array(64) { ReentrantLock() }

        private fun journalLock(path: Path, direction: ConnectDirection): ReentrantLock {
            val sessionName = path.parent.fileName.toString()
            val key = 31 * sessionName.hashCode() + direction.ordinal
            return locks[Math.floorMod(key, locks.size)]
        }

        private fun timestampNow(): Long = System.currentTimeMillis()
    }
}
