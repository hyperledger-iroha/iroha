package org.hyperledger.iroha.sdk.client

import java.time.Duration
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ThreadLocalRandom
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.json.JsonNumber

/** One read-only quote, with fresh authentication per capacity retry and one cancellation owner. */
internal class FeeQuoteRetryV1<T>(
    private val deadlines: ScheduledExecutorService,
    private val retries: ScheduledExecutorService,
    timeout: Duration,
    private val freshAuthentication: Boolean,
    private val request: () -> TransportRequest,
    private val beforeDispatch: (TransportRequest) -> Unit,
    private val execute: (TransportRequest) -> CompletableFuture<TransportResponse>,
    private val consume: (TransportRequest, TransportResponse) -> T,
    private val failed: (TransportRequest, Throwable) -> Unit,
    private val nanoTime: () -> Long = System::nanoTime,
) {
    val result = CompletableFuture<T>()
    // Publish and cancel timers under one lock. Signers, observers and
    // transport calls run outside it so cancellation can still proceed.
    private val timerLock = Any()
    private val budgetNanos = (if (timeout.isZero) Duration.ofSeconds(15)
        else minOf(timeout, Duration.ofSeconds(15))).toNanos()
    private val started = nanoTime()
    private var attempts = 0
    @Volatile private var lastCapacity: ToriiApiException? = null
    @Volatile private var active: CompletableFuture<TransportResponse>? = null
    private var waiting: ScheduledFuture<*>? = null
    private var deadline: ScheduledFuture<*>? = null

    fun start(): CompletableFuture<T> {
        result.whenComplete { _, _ ->
            synchronized(timerLock) {
                waiting?.cancel(false)
                deadline?.cancel(false)
            }
            active?.cancel(false)
        }
        try {
            synchronized(timerLock) {
                if (result.isDone) return result
                deadline = deadlines.schedule(::timeout, remainingNanos(), TimeUnit.NANOSECONDS)
            }
            dispatch()
        } catch (error: Exception) {
            result.completeExceptionally(error)
        }
        return result
    }

    private fun remainingNanos(): Long = budgetNanos - (nanoTime() - started)

    private fun timeout() {
        result.completeExceptionally(lastCapacity ?: TimeoutException("fee quote exceeded its bounded deadline"))
    }

    // Check the clock after synchronous callbacks even if the timer has yet to run.
    private fun ended(remaining: Long = remainingNanos()): Boolean {
        if (!result.isDone && remaining <= 0L) timeout()
        return result.isDone
    }

    private fun dispatch() {
        if (ended()) return
        var current: TransportRequest? = null
        try {
            val signed = request() // Never replay the prior nonce or signature.
            if (ended()) return
            // Keep one immutable request for all observer callbacks. Only
            // the transport needs a copy with the remaining HTTP timeout.
            current = signed
            beforeDispatch(signed)
            val remaining = remainingNanos()
            if (ended(remaining)) return
            val sent = TransportRequest(signed.method, signed.uri, signed.headers, signed.body,
                Duration.ofNanos(remaining), signed.maximumResponseBytes)
            if (ended()) return
            attempts++
            val upstream = execute(sent)
            active = upstream
            // Cancellation during execute() could not see the upstream yet.
            if (ended()) {
                if (!upstream.isDone) upstream.cancel(false)
                return
            }
            upstream.whenComplete { response, failure ->
                active = null
                if (ended()) return@whenComplete
                try {
                    if (failure != null) throw unwrap(failure)
                    // Check the destination before consuming either a price or a
                    // capacity response that would authorize another signature.
                    response.requireTransactionRead(signed.uri, "Fee quote")
                    val quote = consume(signed, response)
                    if (!ended()) result.complete(quote)
                } catch (error: Throwable) {
                    if (ended()) return@whenComplete
                    // An observer may throw its own ToriiApiException after a
                    // successful response. Only a real 429 permits a retry.
                    if (response?.statusCode == 429 && error is ToriiApiException && error.status == 429 &&
                        freshAuthentication && attempts < 4) {
                        lastCapacity = error
                        report(signed, error)
                        if (!ended()) scheduleRetry(response, error)
                        return@whenComplete
                    }
                    report(signed, error)
                    if (ended()) return@whenComplete
                    if (upstream.isCancelled) result.cancel(false)
                    else result.completeExceptionally(error)
                }
            }
        } catch (error: Throwable) {
            if (ended()) return
            current?.let { report(it, error) }
            if (!ended()) result.completeExceptionally(error)
        }
    }

    private fun scheduleRetry(response: TransportResponse, error: ToriiApiException) {
        val delay = retryDelayMillis(attempts, response, error)
        if (delay >= TimeUnit.NANOSECONDS.toMillis(remainingNanos())) {
            result.completeExceptionally(error)
            return
        }
        try {
            synchronized(timerLock) {
                if (!result.isDone) waiting = retries.schedule(::dispatch, delay, TimeUnit.MILLISECONDS)
            }
        } catch (scheduleError: Exception) {
            result.completeExceptionally(scheduleError)
        }
    }

    private fun report(request: TransportRequest, error: Throwable) {
        try { failed(request, error) } catch (observer: Throwable) {
            if (observer !== error) error.addSuppressed(observer)
        }
    }

    private fun unwrap(error: Throwable): Throwable =
        if (error is CompletionException && error.cause != null) unwrap(error.cause!!) else error

    companion object {
        internal fun retryDelayMillis(attempt: Int, response: TransportResponse, error: ToriiApiException): Long {
            val exponential = 250L shl (attempt - 1).coerceIn(0, 2)
            val header = response.headers["Retry-After"]?.singleOrNull()?.trim()
            val headerDelay = header?.let { value ->
                if (value.isNotEmpty() && value.all { it in '0'..'9' }) secondsMillis(value)
                else try {
                    (ZonedDateTime.parse(value, DateTimeFormatter.RFC_1123_DATE_TIME).toInstant().toEpochMilli() -
                        System.currentTimeMillis()).coerceAtLeast(0)
                } catch (_: Exception) { null }
            } ?: 0
            val typedDelay = (error.details?.get("retry_after_seconds") as? JsonNumber)?.text
                ?.takeIf { it.isNotEmpty() && it.all { char -> char in '0'..'9' } }
                ?.let(::secondsMillis) ?: 0
            val minimum = maxOf(exponential, headerDelay, typedDelay)
            return if (minimum > Long.MAX_VALUE - 100) Long.MAX_VALUE
                else minimum + ThreadLocalRandom.current().nextLong(101)
        }

        private fun secondsMillis(value: String): Long = value.toLongOrNull()?.let {
            if (it <= Long.MAX_VALUE / 1_000) it * 1_000 else Long.MAX_VALUE
        } ?: Long.MAX_VALUE
    }
}
