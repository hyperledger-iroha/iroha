package org.hyperledger.iroha.sdk.client.queue

import java.io.IOException
import java.lang.ref.WeakReference
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Path
import java.util.WeakHashMap
import org.hyperledger.iroha.sdk.tx.SignedTransaction

/**
 * Explicit local staging for transactions created while a device is offline.
 *
 * Implementations should preserve insertion order and avoid dropping entries unless an error is
 * returned to the caller. SDK transports never drain, submit, or fill this queue automatically;
 * callers must reconcile each transaction hash before deciding whether it can be replaced.
 */
interface PendingTransactionQueue {

    /**
     * Adds a transaction to the queue.
     *
     * @param transaction signed transaction ready for submission
     * @throws IOException when persistence fails
     */
    @Throws(IOException::class)
    fun enqueue(transaction: SignedTransaction)

    /**
     * Removes and returns all queued transactions in insertion order.
     *
     * @return list of transactions for explicit reconciliation or operator handling
     * @throws IOException when persistence fails
     */
    @Throws(IOException::class)
    fun drain(): List<SignedTransaction>

    /**
     * Returns the number of queued entries. Implementations may compute this lazily (e.g., by
     * inspecting the backing store), so callers should avoid invoking this method on hot paths.
     *
     * @throws IOException when persistence fails
     */
    @Throws(IOException::class)
    fun size(): Int

    /**
     * Identifier used by telemetry emitters when exporting queue metrics. Implementations can
     * override this to provide a stable name across releases.
     */
    fun telemetryQueueName(): String = this::class.java.simpleName
}

/** Finish writing one record before the queue reports success or publishes its filename. */
internal fun FileChannel.writePendingRecord(record: ByteArray) {
    val bytes = ByteBuffer.wrap(record)
    while (bytes.hasRemaining()) {
        if (write(bytes) <= 0) throw IOException("No progress writing the pending transaction record")
    }
    force(true)
}

/** All handles on one backing path share this monitor and its directory sequence within the JVM. */
internal class PendingQueueStorage private constructor(val path: Path) {
    var highestDirectoryId = -1L

    companion object {
        // Keep neither the path nor its monitor alive once the last handle is gone.
        private val open = WeakHashMap<Path, WeakReference<PendingQueueStorage>>()

        fun forPath(path: Path): PendingQueueStorage {
            val canonical = path.toRealPath()
            return synchronized(open) {
                // Insert the exact key held by storage, even when replacing a cleared reference.
                val storage = open.remove(canonical)?.get() ?: PendingQueueStorage(canonical)
                open[storage.path] = WeakReference(storage)
                storage
            }
        }
    }
}
