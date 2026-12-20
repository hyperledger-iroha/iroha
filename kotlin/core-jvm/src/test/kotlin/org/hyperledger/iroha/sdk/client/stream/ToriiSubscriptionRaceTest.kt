package org.hyperledger.iroha.sdk.client.stream

import java.io.IOException
import java.time.Duration
import java.util.concurrent.Callable
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.stream.ToriiEventStreamObserver.ReconnectReason

/** Gate the two publications that can race a synchronous listener callback. */
class ToriiSubscriptionRaceTest {
    private class Handle : ToriiEventStream {
        val closes = AtomicInteger()
        private val done = CompletableFuture<Void>()

        override fun isOpen() = !done.isDone
        override fun completion() = done
        override fun close() {
            closes.incrementAndGet()
            done.complete(null)
        }
    }

    @Test
    fun closeDuringOpenRetiresTheLateHandleAndSuppressesFurtherDelivery() {
        val executor = ScheduledThreadPoolExecutor(1)
        val allowOpen = CompletableFuture<Void>()
        val opened = CountDownLatch(1)
        val allowReturn = CompletableFuture<Void>()
        val handle = Handle()
        val callbacks = CopyOnWriteArrayList<String>()
        val schedules = CopyOnWriteArrayList<ReconnectReason>()
        lateinit var source: ToriiEventStreamListener
        val subscription = ToriiEventStreamSubscription.builder(
            ToriiEventStreamSubscription.StreamOpener { listener ->
                source = listener
                listener.onOpen()
                opened.countDown()
                allowReturn.join()
                handle
            },
            object : ToriiEventStreamListener {
                override fun onOpen() { callbacks += "open" }
                override fun onEvent(event: ServerSentEvent) { callbacks += "event" }
                override fun onRetryHint(duration: Duration) { callbacks += "hint" }
                override fun onClosed() { callbacks += "closed" }
                override fun onError(error: Throwable) { callbacks += "error" }
            },
        ).setExecutor(executor).addObserver(object : ToriiEventStreamObserver {
            override fun onStreamOpened() { callbacks += "observer open" }
            override fun onStreamClosed() { callbacks += "observer closed" }
            override fun onStreamFailure(error: Throwable) { callbacks += "observer failure" }
            override fun onReconnectScheduled(delay: Duration, reason: ReconnectReason) {
                schedules += reason
            }
        }).build()

        try {
            // Publish the scheduled task first, isolating the stream-handle race.
            executor.execute { allowOpen.join() }
            subscription.start()
            allowOpen.complete(null)
            assertTrue(opened.await(5, TimeUnit.SECONDS))
            val beforeClose = callbacks.toList()
            assertTrue("open" in beforeClose)
            subscription.close()
            assertFalse(subscription.isRunning)
            assertFalse(executor.isShutdown)
            allowReturn.complete(null)
            // The single borrowed worker runs this barrier after open() returns.
            assertEquals(7, executor.submit(Callable { 7 }).get(5, TimeUnit.SECONDS))
            source.onOpen()
            source.onEvent(ServerSentEvent("message", "late", null))
            source.onRetryHint(Duration.ofMillis(1))
            source.onClosed()
            source.onError(IOException("late failure"))
            subscription.close()
            assertEquals(1, handle.closes.get(), "the handle returned after close must be retired once")
            assertFalse(handle.isOpen())
            assertEquals(beforeClose, callbacks.toList(), "delivery continued after close")
            assertEquals(listOf(ReconnectReason.INITIAL), schedules.toList())
        } finally {
            allowOpen.complete(null)
            allowReturn.complete(null)
            subscription.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun failureInsideOpenStillReconnectsWhenTaskStartsBeforeScheduleReturns() {
        val entered = CountDownLatch(1)
        val allowFailure = CompletableFuture<Void>()
        val executor = object : ScheduledThreadPoolExecutor(1) {
            private val first = AtomicBoolean(true)

            override fun schedule(command: Runnable, delay: Long, unit: TimeUnit): ScheduledFuture<*> {
                val initial = first.getAndSet(false)
                val future = super.schedule(command, delay, unit)
                // The first task has consumed its slot before we expose its Future.
                if (initial) assertTrue(entered.await(5, TimeUnit.SECONDS), "opener did not start")
                return future
            }
        }
        val attempts = AtomicInteger()
        val reopened = CountDownLatch(1)
        val failure = IOException("refused while opening")
        val errors = CopyOnWriteArrayList<Throwable>()
        val schedules = CopyOnWriteArrayList<Pair<ReconnectReason, Duration>>()
        val backoff = Duration.ofMillis(5)
        val subscription = ToriiEventStreamSubscription.builder(
            ToriiEventStreamSubscription.StreamOpener { listener ->
                if (attempts.incrementAndGet() == 1) {
                    entered.countDown()
                    allowFailure.join()
                    listener.onError(failure)
                    Handle().also { it.close() }
                } else {
                    listener.onOpen()
                    Handle()
                }
            },
            object : ToriiEventStreamListener {
                override fun onOpen() = reopened.countDown()
                override fun onEvent(event: ServerSentEvent) = Unit
                override fun onError(error: Throwable) { errors += error }
            },
        ).setExecutor(executor).setInitialBackoff(backoff).setMaxBackoff(backoff)
            .addObserver(object : ToriiEventStreamObserver {
                override fun onReconnectScheduled(delay: Duration, reason: ReconnectReason) {
                    schedules += reason to delay
                }
            }).build()

        try {
            subscription.start()
            // The first Future is now published, but its opener is still running.
            allowFailure.complete(null)
            executor.submit(Callable { Unit }).get(5, TimeUnit.SECONDS)
            assertEquals(listOf<Throwable>(failure), errors.toList())
            assertEquals(
                listOf(ReconnectReason.INITIAL to Duration.ZERO, ReconnectReason.STREAM_FAILURE to backoff),
                schedules.toList(),
                "a running opener must not occupy the retry slot",
            )
            assertTrue(reopened.await(5, TimeUnit.SECONDS), "the scheduled retry must actually open")
            assertEquals(2, attempts.get())
        } finally {
            allowFailure.complete(null)
            subscription.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun throwingCloseCallbackReportsTheFailureAndSchedulesOneRetry() {
        val executor = ScheduledThreadPoolExecutor(1)
        val failure = IllegalStateException("close failed")
        val reported = CopyOnWriteArrayList<Throwable>()
        val schedules = CopyOnWriteArrayList<Pair<ReconnectReason, Duration>>()
        val attempts = AtomicInteger()
        val reopened = CountDownLatch(1)
        val hint = Duration.ofMillis(3)
        val subscription = ToriiEventStreamSubscription.builder(
            ToriiEventStreamSubscription.StreamOpener { listener ->
                if (attempts.incrementAndGet() == 1) {
                    listener.onRetryHint(hint)
                    listener.onClosed()
                } else {
                    reopened.countDown()
                }
                Handle()
            },
            object : ToriiEventStreamListener {
                override fun onEvent(event: ServerSentEvent) = Unit
                override fun onClosed() { throw failure }
                override fun onError(error: Throwable) { reported += error }
            },
        ).setExecutor(executor).addObserver(object : ToriiEventStreamObserver {
            override fun onReconnectScheduled(delay: Duration, reason: ReconnectReason) {
                schedules += reason to delay
            }
        }).build()
        try {
            subscription.start()
            executor.submit(Callable { Unit }).get(5, TimeUnit.SECONDS)
            assertEquals(listOf<Throwable>(failure), reported.toList())
            assertEquals(
                listOf(ReconnectReason.INITIAL to Duration.ZERO, ReconnectReason.STREAM_FAILURE to hint),
                schedules.toList(),
            )
            assertTrue(reopened.await(5, TimeUnit.SECONDS))
            assertEquals(2, attempts.get())
        } finally {
            subscription.close()
            executor.shutdownNow()
        }
    }

    @Test
    fun closingOneSubscriptionLeavesAnotherBuiltFromTheSameBuilderUsable() {
        val opened = CountDownLatch(1)
        val builder = ToriiEventStreamSubscription.builder(
            ToriiEventStreamSubscription.StreamOpener { listener ->
                listener.onOpen()
                Handle()
            },
            object : ToriiEventStreamListener {
                override fun onOpen() = opened.countDown()
                override fun onEvent(event: ServerSentEvent) = Unit
            },
        )
        val first = builder.build()
        val second = builder.build()
        try {
            first.close()
            second.start()
            assertTrue(opened.await(5, TimeUnit.SECONDS))
        } finally {
            second.close()
            first.close()
        }
    }
}
