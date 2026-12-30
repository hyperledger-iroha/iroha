package org.hyperledger.iroha.sdk.offline.petal

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF

/**
 * Draws a [PetalDrawList] onto an [android.graphics.Canvas].
 *
 * The card is painted into the rectangle of `width` pixels from `(left, top)`
 * and [cardHeight] of it tall, in the order [PetalDrawList] documents:
 * background, finder blossoms (discs, notches and pink accents), the faint `天`
 * backdrop clipped to its disc, the lit petals, the lit ring dots, then the
 * katakana tiles of the bands above and below the square. Every petal is drawn
 * antialiased with its notch, along its axis (its outward direction plus its
 * turn): the notch tells a petal from one turned by half a turn, and the turn
 * reader's templates include it. The square uses one reused path per colour.
 * Small cards use [PetalKanaRaster] for the bands when the canvas maps each
 * unit to a display pixel. Other sizes and transformed cards use vector tiles
 * and glyphs. Uses API 19 or older graphics calls (`Path.op` for the clipped
 * backdrop). Not thread-safe: draw from the UI (or one render) thread.
 */
class PetalCanvasRenderer {
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }

    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = PetalDrawList.KANA_STROKE_WIDTH.toFloat()
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }

    /** Every glyph's strokes in tile-local units, built once. */
    private val glyphs = Array(PetalGlyphs.GLYPH_COUNT) { glyph ->
        Path().apply {
            for (polyline in PetalDrawList.kanaGlyphStrokes(glyph)) {
                moveTo(polyline[0].toFloat(), polyline[1].toFloat())
                var at = 2
                while (at + 1 < polyline.size) {
                    lineTo(polyline[at].toFloat(), polyline[at + 1].toFloat())
                    at += 2
                }
            }
        }
    }

    private val lightTiles = Path()
    private val inkGlyphs = Path()
    private val darkGlyphs = Array(PetalLayout.KANA_ROWS) { Path() }
    private val tileRect = RectF()

    private val finderDiscs = Path()
    private val finderNotches = Path()
    private val finderAccents = Path()
    private val backdrop = Path()
    private val backdropClip = Path()
    private var backdropClipped = false
    private var discSource: List<PetalCircle>? = null
    private var notchSource: List<PetalCircle>? = null
    private var backdropSource: List<PetalRect>? = null

    /** One petal pointing along `+x` and centred on the origin, minus its notch. */
    private val unitPetal = notchedPetal()
    private val placement = Matrix()
    private val transform = FloatArray(9)
    private var bands: BandBitmaps? = null

    private val lightPetals = Path()
    private val pinkPetals = Path()
    private val dots = Array(PetalLayout.RING_COUNT) { Path() }

    init {
        val center = PetalDrawList.CANVAS.toFloat() / 2f
        backdropClip.addCircle(center, center, PetalDrawList.BACKDROP_RADIUS.toFloat(), Path.Direction.CW)
    }

    /** Paints [drawList] into the card [width] pixels wide (and [cardHeight] of it tall) at `(left, top)`. */
    fun draw(canvas: Canvas, drawList: PetalDrawList, left: Float, top: Float, width: Float) {
        prepareShapes(drawList)
        val palette = drawList.palette
        val raster = bandBitmaps(canvas, left, top, width.toDouble(), palette)
        val outer = canvas.save()
        canvas.translate(left, top)
        val scale = width / PetalDrawList.CANVAS.toFloat()
        canvas.scale(scale, scale)
        val side = PetalDrawList.CANVAS.toFloat()
        fill.color = opaque(palette.background)
        canvas.drawRect(0f, 0f, side, PetalDrawList.CARD_HEIGHT.toFloat(), fill)
        // everything else is in square coordinates
        canvas.translate(0f, PetalDrawList.SQUARE_TOP.toFloat())

        fill.color = opaque(palette.light)
        canvas.drawPath(finderDiscs, fill)
        fill.color = opaque(palette.background)
        canvas.drawPath(finderNotches, fill)
        fill.color = opaque(palette.pink)
        canvas.drawPath(finderAccents, fill)

        fill.color = opaque(palette.backdrop)
        if (backdropClipped) {
            canvas.drawPath(backdrop, fill)
        } else {
            val clip = canvas.save()
            canvas.clipPath(backdropClip)
            canvas.drawPath(backdrop, fill)
            canvas.restoreToCount(clip)
        }

        lightPetals.rewind()
        pinkPetals.rewind()
        for (petal in drawList.petals) {
            // the unit petal turned to the petal's axis, then moved to its centre
            placement.setRotate(Math.toDegrees(petal.angle).toFloat())
            placement.postTranslate(petal.centerX.toFloat(), petal.centerY.toFloat())
            (if (petal.light) lightPetals else pinkPetals).addPath(unitPetal, placement)
        }
        fill.color = opaque(palette.light)
        canvas.drawPath(lightPetals, fill)
        fill.color = opaque(palette.pink)
        canvas.drawPath(pinkPetals, fill)

        for (path in dots) path.rewind()
        for (dot in drawList.dots) {
            dots[dot.ring].addCircle(dot.x.toFloat(), dot.y.toFloat(), dot.radius.toFloat(), Path.Direction.CW)
        }
        for (ring in dots.indices) {
            fill.color = opaque(palette.ringColor(ring))
            canvas.drawPath(dots[ring], fill)
        }

        if (raster == null) drawVectorBands(canvas, drawList)
        canvas.restoreToCount(outer)
        raster?.draw(canvas, drawList, left, top)
    }

    /** Include fractional parent translations when aligning the samples to the display. */
    @Suppress("DEPRECATION") // Check the caller's transform before choosing a pixel grid.
    private fun bandBitmaps(
        canvas: Canvas,
        left: Float,
        top: Float,
        width: Double,
        palette: PetalPalette,
    ): BandBitmaps? {
        if (!PetalKanaRaster.supports(width)) return null
        canvas.getMatrix(placement)
        placement.getValues(transform)
        if (transform[Matrix.MSCALE_X] != 1f || transform[Matrix.MSCALE_Y] != 1f ||
            transform[Matrix.MSKEW_X] != 0f || transform[Matrix.MSKEW_Y] != 0f ||
            transform[Matrix.MPERSP_0] != 0f || transform[Matrix.MPERSP_1] != 0f ||
            transform[Matrix.MPERSP_2] != 1f
        ) return null
        val x = (left + transform[Matrix.MTRANS_X]).toDouble()
        val y = (top + transform[Matrix.MTRANS_Y]).toDouble()
        val phaseX = x - Math.floor(x)
        val phaseY = y - Math.floor(y)
        // A tiny negative translation can round to 1 after subtracting its floor.
        if (!(phaseX < 1.0 && phaseY < 1.0)) return null
        val current = bands
        if (current != null && current.width == width && current.phaseX == phaseX &&
            current.phaseY == phaseY && current.palette == palette
        ) return current
        return BandBitmaps(width, phaseX, phaseY, palette).also { bands = it }
    }

    /** A canvas may replay both draws later. Share scratch pixels but keep distinct images. */
    private class BandBitmaps(
        val width: Double,
        val phaseX: Double,
        val phaseY: Double,
        val palette: PetalPalette,
    ) {
        private val raster = PetalKanaRaster(width, phaseX, phaseY, palette)
        private val pixels = IntArray(raster.pixelWidth * maxOf(raster.height(0), raster.height(1)))
        private val images = Array(PetalLayout.KANA_BANDS) { band ->
            Bitmap.createBitmap(raster.pixelWidth, raster.height(band), Bitmap.Config.ARGB_8888).apply {
                density = Bitmap.DENSITY_NONE
                setHasAlpha(false)
            }
        }

        fun draw(canvas: Canvas, drawList: PetalDrawList, left: Float, top: Float) {
            val x = left - phaseX.toFloat() + raster.left
            val y = top - phaseY.toFloat()
            for (band in images.indices) {
                val image = images[band]
                raster.render(drawList, band, pixels)
                image.setPixels(pixels, 0, raster.pixelWidth, 0, 0, raster.pixelWidth, raster.height(band))
                canvas.drawBitmap(image, x, y + raster.top(band), null)
            }
        }
    }

    /** Light tiles filled, then every glyph stroked in its tile's ink. */
    private fun drawVectorBands(canvas: Canvas, drawList: PetalDrawList) {
        val palette = drawList.palette
        lightTiles.rewind()
        inkGlyphs.rewind()
        for (path in darkGlyphs) path.rewind()
        val tileSide = PetalDrawList.KANA_TILE.toFloat()
        val corner = PetalDrawList.KANA_CORNER.toFloat()
        for (tile in drawList.kanaTiles) {
            val x = tile.x.toFloat()
            val y = tile.y.toFloat()
            if (tile.light) {
                tileRect.set(x, y, x + tileSide, y + tileSide)
                lightTiles.addRoundRect(tileRect, corner, corner, Path.Direction.CW)
                inkGlyphs.addPath(glyphs[tile.glyph], x, y)
            } else {
                darkGlyphs[tile.rowFromSquare].addPath(glyphs[tile.glyph], x, y)
            }
        }
        fill.color = opaque(palette.light)
        canvas.drawPath(lightTiles, fill)
        stroke.color = opaque(palette.ink)
        canvas.drawPath(inkGlyphs, stroke)
        for (row in darkGlyphs.indices) {
            stroke.color = opaque(palette.darkGlyphColor(row))
            canvas.drawPath(darkGlyphs[row], stroke)
        }
    }

    /** Builds the finder and backdrop paths the first time (draw lists share them between frames). */
    private fun prepareShapes(drawList: PetalDrawList) {
        if (drawList.finderDiscs !== discSource || drawList.finderNotches !== notchSource) {
            finderDiscs.rewind()
            for (disc in drawList.finderDiscs) {
                finderDiscs.addCircle(disc.x.toFloat(), disc.y.toFloat(), disc.radius.toFloat(), Path.Direction.CW)
            }
            finderNotches.rewind()
            for (notch in drawList.finderNotches) {
                finderNotches.addCircle(notch.x.toFloat(), notch.y.toFloat(), notch.radius.toFloat(), Path.Direction.CW)
            }
            finderAccents.rewind()
            for (accent in drawList.finderAccents) {
                finderAccents.addCircle(accent.x.toFloat(), accent.y.toFloat(), accent.radius.toFloat(), Path.Direction.CW)
            }
            discSource = drawList.finderDiscs
            notchSource = drawList.finderNotches
        }
        if (drawList.backdropCells !== backdropSource) {
            backdrop.rewind()
            for (cell in drawList.backdropCells) {
                backdrop.addRect(cell.left.toFloat(), cell.top.toFloat(), cell.right.toFloat(), cell.bottom.toFloat(), Path.Direction.CW)
            }
            // clip once; should the boolean operation fail, every frame clips with the circle instead
            backdropClipped = backdrop.op(backdropClip, Path.Op.INTERSECT)
            backdropSource = drawList.backdropCells
        }
    }

    companion object {
        /** Height of a card drawn [width] pixels wide. */
        @JvmStatic
        fun cardHeight(width: Float): Float = width * (PetalDrawList.CARD_HEIGHT / PetalDrawList.CANVAS).toFloat()

        private fun opaque(rgb: Int): Int = rgb or 0xFF00_0000.toInt()

        /**
         * The petal of `specs/petal_stream.md` §2.3 in its own frame, built from two arcs so that
         * no boolean path operation can lose its notch: the ellipse of half-length
         * [PetalDrawList.PETAL_HALF_LENGTH] along `+x` and half-width
         * [PetalDrawList.PETAL_HALF_WIDTH], the long way round from one point where the notch (a
         * disc of radius [PetalDrawList.PETAL_NOTCH_RADIUS] centred
         * [PetalDrawList.PETAL_NOTCH_DISTANCE] along `+x`) meets it to the other, then the notch's
         * arc back inside the ellipse. Arc angles of an oval are parametric: the point at angle `t`
         * is `(a cos t, b sin t)`.
         */
        private fun notchedPetal(): Path {
            val a = PetalDrawList.PETAL_HALF_LENGTH
            val b = PetalDrawList.PETAL_HALF_WIDTH
            val d = PetalDrawList.PETAL_NOTCH_DISTANCE
            val r = PetalDrawList.PETAL_NOTCH_RADIUS
            // the notch circle meets the ellipse where x²(1 − b²/a²) − 2dx + d² + b² − r² = 0
            val qa = 1.0 - b * b / (a * a)
            val qc = d * d + b * b - r * r
            val x = (2.0 * d - Math.sqrt(4.0 * d * d - 4.0 * qa * qc)) / (2.0 * qa)
            val y = b * Math.sqrt(1.0 - x * x / (a * a))
            val ellipseStart = Math.toDegrees(Math.atan2(y / b, x / a)).toFloat()
            val notchHalf = Math.toDegrees(Math.atan2(y, d - x)).toFloat()
            return Path().apply {
                arcTo(RectF(-a.toFloat(), -b.toFloat(), a.toFloat(), b.toFloat()), ellipseStart, 360f - 2f * ellipseStart, true)
                arcTo(RectF((d - r).toFloat(), -r.toFloat(), (d + r).toFloat(), r.toFloat()), 180f + notchHalf, -2f * notchHalf, false)
                close()
            }
        }
    }
}
