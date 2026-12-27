package org.hyperledger.iroha.sdk.client.stream

import java.time.Duration
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

/**
 * Convenience helper that keeps a Torii SSE stream alive by reconnecting when the underlying
 * connection drops. Reconnection delays honour `retry:` hints emitted by the server and use
 * exponential backoff.
 */
class ToriiEventStreamSubscription private constructor(builder: Builder) : AutoCloseable {

    /** Factory used to open event streams (allows dependency injection in tests). */
    fun interface StreamOpener {
        fun open(listener: ToriiEventStreamListener): ToriiEventStream
    }

    private val opener: StreamOpener = builder.opener
    private val delegate: ToriiEventStreamListener = builder.listener
    private val ownsExecutor = builder.executor == null
    private val executor = builder.executor ?: Executors.newSingleThreadScheduledExecutor { worker ->
        Thread(worker, "torii-event-stream-subscription").apply { isDaemon = true }
    }
    private val initialBackoffMs: Long = builder.initialBackoffMs
    private val maxBackoffMs: Long = builder.maxBackoffMs
    // Reserve the attempt before calling schedule(). Either the task or a listener can
    // run before schedule() or open() returns. Only that attempt may publish its handles.
    private val lifecycle = Any()
    private var started = false
    private var closed = false
    private var current: Attempt? = null
    private var nextBackoffMs = initialBackoffMs
    private val observers: List<ToriiEventStreamObserver> = builder.observers.toList()

    /** Starts the subscription, initiating the first stream immediately. */
    fun start(): ToriiEventStreamSubscription {
        synchronized(lifecycle) {
            check(!started) { "subscription already started" }
            started = true
        }
        scheduleReconnect(0, ToriiEventStreamObserver.ReconnectReason.INITIAL)
        return this
    }

    /** Returns `true` when the subscription is actively running. */
    val isRunning: Boolean get() = synchronized(lifecycle) { started && !closed }

    override fun close() {
        val retired = synchronized(lifecycle) {
            if (closed) return
            closed = true
            current.also { current = null }
        }
        // No calls into the transport, the scheduler or application code under lifecycle.
        try {
            retired?.task?.cancel(false)
            retired?.stream?.close()
        } finally {
            if (ownsExecutor) executor.shutdownNow()
        }
    }

    private fun scheduleReconnect(delayMs: Long, reason: ToriiEventStreamObserver.ReconnectReason) {
        val attempt = synchronized(lifecycle) {
            if (closed || current != null) return
            Attempt().also { current = it }
        }
        val delay = Duration.ofMillis(maxOf(0L, delayMs))
        val task = try {
            for (observer in observers) observer.onReconnectScheduled(delay, reason)
            if (!attempt.isCurrent()) return
            executor.schedule(attempt, delay.toMillis(), TimeUnit.MILLISECONDS)
        } catch (failure: RuntimeException) {
            synchronized(lifecycle) {
                if (closed && failure is RejectedExecutionException) return
                if (current === attempt) current = null
            }
            throw failure
        }
        synchronized(lifecycle) {
            if (current === attempt) {
                attempt.task = task
                return
            }
        }
        task.cancel(false)
    }

    private fun computeNextBackoff(current: Long): Long {
        val doubled = minOf(maxBackoffMs, current * 2)
        return if (doubled <= 0) maxBackoffMs else doubled
    }

    private inner class Attempt : Runnable, ToriiEventStreamListener {
        var task: ScheduledFuture<*>? = null
        var stream: ToriiEventStream? = null
        private var retryHintMs: Long? = null
        private var connectedAtMs: Long? = null

        fun isCurrent(): Boolean = synchronized(lifecycle) { current === this }

        override fun run() {
            if (!isCurrent()) return
            val opened = try {
                opener.open(this)
            } catch (failure: RuntimeException) {
                onError(failure)
                return
            }
            synchronized(lifecycle) {
                if (current === this) {
                    stream = opened
                    return
                }
            }
            // A synchronous failure or close has already retired this attempt.
            opened.close()
        }

        override fun onOpen() {
            synchronized(lifecycle) {
                if (current !== this) return
                connectedAtMs = System.currentTimeMillis()
            }
            delegate.onOpen()
            if (isCurrent()) for (observer in observers) observer.onStreamOpened()
        }

        override fun onEvent(event: ServerSentEvent) {
            if (isCurrent()) delegate.onEvent(event)
        }

        override fun onRetryHint(duration: Duration) {
            synchronized(lifecycle) {
                if (current !== this) return
                retryHintMs = maxOf(0L, duration.toMillis())
            }
            delegate.onRetryHint(duration)
        }

        override fun onClosed() = finish(null)

        override fun onError(error: Throwable) = finish(error)

        private fun finish(error: Throwable?) {
            val delay = synchronized(lifecycle) {
                if (current !== this) return
                current = null
                val connectedAt = connectedAtMs
                if (connectedAt != null && System.currentTimeMillis() - connectedAt >= STABLE_CONNECTION_MS) {
                    nextBackoffMs = initialBackoffMs
                }
                retryHintMs ?: nextBackoffMs.also { nextBackoffMs = computeNextBackoff(it) }
            }
            // A failing close callback is itself a stream failure. We already own this
            // terminal transition, so a second onError from the transport is stale.
            var reason = ToriiEventStreamObserver.ReconnectReason.STREAM_FAILURE
            try {
                if (error != null) {
                    reportFailure(error)
                } else {
                    try {
                        delegate.onClosed()
                        for (observer in observers) observer.onStreamClosed()
                    } catch (failure: Exception) {
                        reportFailure(failure)
                        throw failure
                    }
                    reason = ToriiEventStreamObserver.ReconnectReason.STREAM_CLOSED
                }
            } finally {
                scheduleReconnect(delay, reason)
            }
        }

        private fun reportFailure(error: Throwable) {
            if (!isRunning) return
            delegate.onError(error)
            for (observer in observers) observer.onStreamFailure(error)
        }
    }

    /** Builder for [ToriiEventStreamSubscription]. */
    class Builder internal constructor(
        internal val listener: ToriiEventStreamListener,
        internal val opener: StreamOpener
    ) {
        internal var executor: ScheduledExecutorService? = null
        internal var initialBackoffMs = 1_000L
        internal var maxBackoffMs = 30_000L
        internal val observers = ArrayList<ToriiEventStreamObserver>()

        /** Borrows the scheduler. Each subscription without one owns its own worker. */
        fun setExecutor(executor: ScheduledExecutorService): Builder {
            this.executor = executor
            return this
        }

        fun setInitialBackoff(duration: Duration?): Builder {
            if (duration != null) this.initialBackoffMs = maxOf(0L, duration.toMillis())
            return this
        }

        fun setMaxBackoff(duration: Duration?): Builder {
            if (duration != null) this.maxBackoffMs = maxOf(0L, duration.toMillis())
            return this
        }

        fun addObserver(observer: ToriiEventStreamObserver): Builder {
            observers.add(observer)
            return this
        }

        fun observers(values: List<ToriiEventStreamObserver>?): Builder {
            observers.clear()
            values?.forEach { addObserver(it) }
            return this
        }

        fun build(): ToriiEventStreamSubscription {
            if (initialBackoffMs == 0L) initialBackoffMs = 1_000L
            if (maxBackoffMs < initialBackoffMs) maxBackoffMs = initialBackoffMs
            return ToriiEventStreamSubscription(this)
        }
    }

    companion object {
        /** How long a connection must stay open before a later failure restarts the backoff. */
        const val STABLE_CONNECTION_MS: Long = 30_000

        /** Returns a builder that opens streams via the provided client/path/options triple. */
        @JvmStatic
        fun builder(
            client: ToriiEventStreamClient,
            path: String,
            options: ToriiEventStreamOptions?,
            listener: ToriiEventStreamListener
        ): Builder {
            val resolved = options ?: ToriiEventStreamOptions.defaultOptions()
            return Builder(listener) { delegate -> client.openSseStream(path, resolved, delegate) }
        }

        /** Returns a builder that uses a custom [StreamOpener]. */
        @JvmStatic
        fun builder(opener: StreamOpener, listener: ToriiEventStreamListener): Builder =
            Builder(listener, opener)
    }
}
