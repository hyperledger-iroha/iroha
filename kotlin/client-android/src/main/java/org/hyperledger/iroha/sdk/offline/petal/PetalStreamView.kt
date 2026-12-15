package org.hyperledger.iroha.sdk.offline.petal

import android.content.Context
import android.graphics.Canvas
import android.util.AttributeSet
import android.view.View

/**
 * A portrait [View] that plays a Petal stream: frame `0, 1, 2, …` of a
 * [PetalStreamEncoder] at [framesPerSecond], wrapping after frame 65535. Each
 * frame is a card of 1024 × 1668 design units: the square code with a band of
 * katakana tiles above and below it, as large as the view's content area allows.
 * Each frame sends fresh atoms and a rotating field beacon. Lane `D` repeats
 * the beacon every fourth frame.
 *
 * It is framework-agnostic: use it from XML layouts, from code, or from
 * Jetpack Compose through `AndroidView`. Call [setStream], then [start]; the
 * view keeps the screen on while it plays and pauses its timer while it is
 * detached from a window. Frames are encoded on the UI thread (about 0.5 ms per
 * frame for a 12 KB payload on a desktop JVM, the turn and kana lanes' repair
 * atoms included) and drawn by a [PetalCanvasRenderer], one path per colour,
 * every lit petal turned and notched. Use from the UI thread only.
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

    /** Colours of the frames; changing them redraws the current frame. */
    var palette: PetalPalette = PetalPalette.DEFAULT
        set(value) {
            field = value
            encoder?.let { showFrame(it, frame) }
        }

    /**
     * Display rate in frames per second (`0 < fps <= 60`, default [DEFAULT_FRAMES_PER_SECOND]).
     */
    var framesPerSecond: Double = DEFAULT_FRAMES_PER_SECOND
        set(value) {
            require(value > 0.0 && value <= 60.0) { "frames per second must be in (0, 60]" }
            field = value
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
            showFrame(current, (frame + 1) and PetalStream.MAX_FRAME)
            postOnAnimationDelayed(this, frameIntervalMillis())
        }
    }

    /** Shows [encoder] from frame 0, or clears the view when `null`. */
    fun setStream(encoder: PetalStreamEncoder?) {
        this.encoder = encoder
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
        val width = getDefaultSize(suggestedMinimumWidth, widthMeasureSpec)
        val height = getDefaultSize(suggestedMinimumHeight, heightMeasureSpec)
        // the largest card that fits, padding included
        val horizontal = paddingLeft + paddingRight
        val vertical = paddingTop + paddingBottom
        val cardWidth = minOf((width - horizontal).toFloat(), (height - vertical) / CARD_ASPECT).coerceAtLeast(0f)
        setMeasuredDimension(
            Math.round(cardWidth) + horizontal,
            Math.round(PetalCanvasRenderer.cardHeight(cardWidth)) + vertical,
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
        if (running && encoder != null && isAttachedToWindow) postOnAnimationDelayed(advance, frameIntervalMillis())
    }

    private fun frameIntervalMillis(): Long = Math.max(1L, Math.round(1000.0 / framesPerSecond))

    companion object {
        /**
         * Default display rate: 12 frames a second, of which a 30 fps camera reads practically
         * every frame (`specs/petal_stream.md` §5.4).
         */
        const val DEFAULT_FRAMES_PER_SECOND = 12.0

        /** Height over width of a card: 1668 / 1024. */
        const val CARD_ASPECT = (PetalDrawList.CARD_HEIGHT / PetalDrawList.CANVAS).toFloat()
    }
}
