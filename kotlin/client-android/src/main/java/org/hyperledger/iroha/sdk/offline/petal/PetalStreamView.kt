package org.hyperledger.iroha.sdk.offline.petal

import android.content.Context
import android.graphics.Canvas
import android.os.SystemClock
import android.util.AttributeSet
import android.view.View

/**
 * A portrait [View] that plays a Petal stream: frame `0, 1, 2, …` of a
 * [PetalStreamEncoder], wrapping after frame 65535. The first systematic
 * pass runs at up to 12 fps and recovery at up to 10 fps. Every fourth card
 * lasts an extra 1/60 s unless the caller sets a fixed [framesPerSecond].
 * Each frame is a card of 1024 × 1668 design units: the square code with a band of
 * katakana tiles above and below it, as large as the view's content area allows.
 * Each frame sends fresh atoms and a rotating field beacon. Lane `D` repeats
 * the beacon every fourth frame.
 *
 * It is framework-agnostic: use it from XML layouts, from code, or from
 * Jetpack Compose through `AndroidView`. Call [setStream], then [start]; the
 * view keeps the screen on while it plays and pauses its timer while it is
 * detached from a window. Frames are encoded on the UI thread (about 0.5 ms per
 * frame for a 12 KB payload on a desktop JVM, the turn and kana lanes' repair
 * atoms included) and drawn by a [PetalCanvasRenderer]. It reuses paths for
 * the square and caches katakana coverage for small cards. Use from the UI
 * thread only.
 */
class PetalStreamView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {
    private val renderer = PetalCanvasRenderer()
    private var encoder: PetalStreamEncoder? = null
    private var drawList: PetalDrawList? = null
    private var running = false
    private var index = 0L
    private var deadline = 0L
    private var fixedPlayback: PetalPlayback? = null

    /** Colours of the frames; changing them redraws the current frame. */
    var palette: PetalPalette = PetalPalette.DEFAULT
        set(value) {
            field = value
            encoder?.let { showFrame(it, frame) }
        }

    /** The current display rate. Setting it selects a fixed rate for the entire stream. */
    var framesPerSecond: Double
        get() = (fixedPlayback ?: encoder?.playback)?.framesPerSecond(index) ?: DEFAULT_FRAMES_PER_SECOND
        set(value) {
            require(value > 0.0 && value <= 60.0) { "frames per second must be in (0, 60]" }
            fixedPlayback = PetalPlayback.fixed(value)
            reschedule()
        }

    /** Resume automatic pacing at the current counter. */
    fun useAutomaticPlayback() {
        fixedPlayback = null
        reschedule()
    }

    /** The frame number currently shown. */
    var frame: Int = 0
        private set

    /** Whether the stream is advancing. */
    val isRunning: Boolean get() = running

    private val advance = object : Runnable {
        override fun run() {
            val current = encoder
            if (!running || current == null) return
            index += 1
            showFrame(current, current.playback.counterAt(index))
            scheduleNext(current)
        }
    }

    /** Shows [encoder] from frame 0, or clears the view when `null`. */
    fun setStream(encoder: PetalStreamEncoder?) {
        this.encoder = encoder
        index = 0L
        if (encoder == null) {
            frame = 0
            drawList = null
            invalidate()
        } else {
            showFrame(encoder, 0)
        }
        reschedule()
    }

    /** Starts advancing frames. */
    fun start() {
        running = true
        keepScreenOn = true
        reschedule()
    }

    /** Stops on the current frame. */
    fun stop() {
        running = false
        keepScreenOn = false
        removeCallbacks(advance)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        reschedule()
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(advance)
        super.onDetachedFromWindow()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        // A scrolling parent may leave one axis unbounded. The other axis then
        // determines the whole card, including both bands. With neither bound,
        // use the artwork's design size as the intrinsic size.
        fun available(spec: Int, padding: Int): Double =
            if (MeasureSpec.getMode(spec) == MeasureSpec.UNSPECIFIED) Double.POSITIVE_INFINITY
            else (MeasureSpec.getSize(spec) - padding).coerceAtLeast(0).toDouble()

        val horizontal = paddingLeft + paddingRight
        val vertical = paddingTop + paddingBottom
        val limit = minOf(available(widthMeasureSpec, horizontal), available(heightMeasureSpec, vertical) / CARD_ASPECT)
        val cardWidth = if (limit.isFinite()) limit else PetalDrawList.CANVAS
        // Round outwards so a fractional last row cannot shrink the card on
        // redraw. Honour exact parent bounds even when onDraw must centre it.
        val width = Math.ceil(cardWidth).toInt() + horizontal
        val height = Math.ceil(cardWidth * CARD_ASPECT).toInt() + vertical
        setMeasuredDimension(
            resolveSize(maxOf(width, suggestedMinimumWidth), widthMeasureSpec),
            resolveSize(maxOf(height, suggestedMinimumHeight), heightMeasureSpec),
        )
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val list = drawList ?: return
        val availableWidth = (width - paddingLeft - paddingRight).toFloat()
        val availableHeight = (height - paddingTop - paddingBottom).toFloat()
        val cardWidth = minOf(availableWidth, availableHeight / CARD_ASPECT)
        if (cardWidth <= 0f) return
        val cardHeight = PetalCanvasRenderer.cardHeight(cardWidth)
        renderer.draw(
            canvas,
            list,
            paddingLeft + (availableWidth - cardWidth) / 2f,
            paddingTop + (availableHeight - cardHeight) / 2f,
            cardWidth,
        )
    }

    private fun showFrame(encoder: PetalStreamEncoder, number: Int) {
        frame = number
        drawList = PetalDrawList.of(encoder.cells(number), palette)
        invalidate()
    }

    private fun reschedule() {
        removeCallbacks(advance)
        deadline = SystemClock.uptimeMillis()
        if (running && isAttachedToWindow) encoder?.let(::scheduleNext)
    }

    private fun scheduleNext(current: PetalStreamEncoder) {
        val timing = fixedPlayback ?: current.playback
        // Round cumulative deadlines to preserve the extra tick without drift.
        val start = Math.round(timing.secondsAt(index) * 1000.0)
        val end = Math.round(timing.secondsAt(index + 1) * 1000.0)
        val interval = (end - start).coerceAtLeast(1L)
        val now = SystemClock.uptimeMillis()
        deadline = maxOf(now, deadline + minOf(interval, Long.MAX_VALUE - deadline))
        postOnAnimationDelayed(advance, deadline - now)
    }

    companion object {
        /** Initial display rate before any stream is set. */
        const val DEFAULT_FRAMES_PER_SECOND = PetalPlayback.OPENING_FPS

        /** Height over width of a card: 1668 / 1024. */
        const val CARD_ASPECT = (PetalDrawList.CARD_HEIGHT / PetalDrawList.CANVAS).toFloat()
    }
}
