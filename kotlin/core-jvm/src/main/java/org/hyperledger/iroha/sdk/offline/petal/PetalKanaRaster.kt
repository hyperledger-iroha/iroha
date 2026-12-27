package org.hyperledger.iroha.sdk.offline.petal

/**
 * Pixel coverage for the katakana bands on a small display. At 320 px a
 * stroke spans only 1.46 pixels. Integrate each outline at eighth-pixel
 * resolution and compensate for lost brightness where it cuts a pixel.
 *
 * Build once per card width, palette and fractional pixel origin. [phaseX]
 * and [phaseY] are the fractions of the card's top-left position after
 * subtracting its floor. All output offsets are relative to that floor.
 * The band rectangles lie entirely inside the card and outside its square.
 */
class PetalKanaRaster(
    width: Double,
    phaseX: Double,
    phaseY: Double,
    private val palette: PetalPalette,
) {
    companion object {
        private const val SUB = 8
        private const val AREA = SUB * SUB
        private const val LEVELS = AREA + 1
        private const val TILES = PetalLayout.KANA_BAND_TILES

        /** Whether a card this many physical pixels wide uses the compact raster. */
        @JvmStatic
        fun supports(width: Double): Boolean =
            width * (PetalLayout.KANA_PITCH - PetalLayout.KANA_TILE) >= PetalLayout.CANVAS &&
                width * PetalDrawList.KANA_STROKE_WIDTH < 2 * PetalLayout.CANVAS

        // Fixed-point coverage. Opaque endpoints retain the palette exactly.
        private val weights = IntArray(LEVELS) {
            Math.round(4096.0 * StrictMath.pow(it.toDouble() / AREA, 5.0 / 8.0)).toInt()
        }
    }

    init {
        require(supports(width))
        require(phaseX >= 0 && phaseX < 1 && phaseY >= 0 && phaseY < 1)
    }

    private val scale = width / PetalLayout.CANVAS * SUB
    private val side = Math.ceil(PetalLayout.KANA_TILE * scale).toInt()
    private val stride = side + SUB
    private val x = IntArray(PetalLayout.KANA_TILE_COUNT) {
        Math.round(PetalLayout.TILE_X[it] * scale + phaseX * SUB).toInt()
    }
    private val y = IntArray(PetalLayout.KANA_TILE_COUNT) {
        Math.round((PetalLayout.TILE_Y[it] + PetalLayout.SQUARE_TOP) * scale + phaseY * SUB).toInt()
    }

    /** Horizontal offset of both band rectangles, in pixels. */
    val left: Int = x.min() / SUB

    /** Row stride and width of either band, in pixels. */
    val pixelWidth: Int = (x.max() + side + SUB - 1) / SUB - left

    /** Vertical offset in pixels of the top (0) or bottom (1) band. */
    fun top(band: Int): Int {
        require(band in 0 until PetalLayout.KANA_BANDS)
        return y[band * TILES] / SUB
    }

    /** Number of rows in a band. Fractional placement can give the bands different heights. */
    fun height(band: Int): Int {
        val first = top(band)
        return (y[(band + 1) * TILES - 1] + side + SUB - 1) / SUB - first
    }

    private val coverage = buildCoverage()
    private val light = IntArray(LEVELS * LEVELS)
    private val dark = IntArray(PetalLayout.KANA_ROWS * LEVELS)

    init {
        for (inside in 0..AREA) {
            for (ink in 0..inside) {
                light[inside * LEVELS + ink] = colour(palette.light, palette.ink, weights[inside], weights[inside - ink])
            }
            for (row in 0 until PetalLayout.KANA_ROWS) {
                dark[row * LEVELS + inside] = colour(palette.darkGlyphColor(row), palette.background, weights[inside], weights[inside])
            }
        }
    }

    private fun colour(bright: Int, dim: Int, total: Int, lit: Int): Int {
        fun channel(shift: Int): Int {
            val a = bright ushr shift and 255
            val b = dim ushr shift and 255
            val c = palette.background ushr shift and 255
            return (a * lit + b * (total - lit) + c * (4096 - total) + 2048) ushr 12
        }
        return (255 shl 24) or (channel(16) shl 16) or (channel(8) shl 8) or channel(0)
    }

    /**
     * Rasterize each segment inside its expanded bounding box. Each mask
     * stores one bit per glyph and one for the rounded tile. Retain the
     * tile-local sample coordinates and stroke test of PetalLayout.inked.
     */
    private fun buildCoverage(): Array<ByteArray> {
        val tile = PetalGlyphs.GLYPH_COUNT
        val mask = IntArray(stride * stride)
        val inset = (PetalLayout.KANA_TILE - PetalLayout.KANA_GLYPH_BOX) / 2.0
        val grid = PetalGlyphs.GLYPH_GRID / PetalLayout.KANA_GLYPH_BOX
        val axis = DoubleArray(stride) { (it - 0.5) / scale }
        for (v in 1..side) {
            for (u in 1..side) {
                if (PetalLayout.kanaInside(axis[u], axis[v])) mask[v * stride + u] = 1 shl tile
            }
        }
        for (i in axis.indices) axis[i] = (axis[i] - inset) * grid
        for (glyph in 0 until tile) {
            for (stroke in PetalGlyphs.strokes(glyph)) {
                for (i in 0 until stroke.size - 2 step 2) {
                    stamp(mask, axis, 1 shl glyph, stroke[i], stroke[i + 1], stroke[i + 2], stroke[i + 3])
                }
            }
        }
        // A summed-area table lets every pixel phase share the subpixel mask.
        val sum = IntArray(mask.size)
        return Array(tile + 1) { glyph ->
            val out = ByteArray(mask.size)
            for (v in 1 until stride) {
                var row = 0
                val y1 = v * stride
                val y0 = maxOf(0, v - SUB) * stride
                for (u in 1 until stride) {
                    val j = y1 + u
                    row += (mask[j] ushr glyph) and 1
                    sum[j] = sum[j - stride] + row
                    val x0 = maxOf(0, u - SUB)
                    out[j] = (sum[j] - sum[y1 + x0] - sum[y0 + u] + sum[y0 + x0]).toByte()
                }
            }
            out
        }
    }

    private fun stamp(mask: IntArray, axis: DoubleArray, bit: Int, ax: Double, ay: Double, bx: Double, by: Double) {
        val r = PetalGlyphs.STROKE_WIDTH / 2.0
        var x0 = 1
        var y0 = 1
        var x1 = side
        var y1 = side
        while (x0 < side && axis[x0] < minOf(ax, bx) - r) x0++
        while (y0 < side && axis[y0] < minOf(ay, by) - r) y0++
        while (x1 > 1 && axis[x1] > maxOf(ax, bx) + r) x1--
        while (y1 > 1 && axis[y1] > maxOf(ay, by) + r) y1--
        for (v in y0..y1) {
            val y = v * stride
            for (u in x0..x1) {
                val j = y + u
                if (mask[j] != 0 && PetalGlyphs.segmentDistance(axis[u], axis[v], ax, ay, bx, by) <= r) {
                    mask[j] = mask[j] or bit
                }
            }
        }
    }

    /**
     * Paint one band of [drawList] into [argb] in opaque row-major ARGB.
     * Reuse an array of at least [pixelWidth] times [height] entries.
     */
    fun render(drawList: PetalDrawList, band: Int, argb: IntArray) {
        require(drawList.palette == palette)
        clear(band, argb)
        for (i in band * TILES until (band + 1) * TILES) {
            val tile = drawList.kanaTiles[i]
            draw(i, tile.glyph, tile.light, tile.rowFromSquare, band, argb)
        }
    }

    /** Same coverage as the display, written straight to the full software card. */
    internal fun render(cells: PetalFrameCells, width: Int, rgb: ByteArray) {
        val pixels = IntArray(pixelWidth * maxOf(height(0), height(1)))
        for (band in 0 until PetalLayout.KANA_BANDS) {
            clear(band, pixels)
            for (i in band * TILES until (band + 1) * TILES) {
                draw(i, cells.kanaGlyphView[i].toInt(), cells.kanaLightView[i], rowFromSquare(i), band, pixels)
            }
            for (y in 0 until height(band)) {
                var at = ((top(band) + y) * width + left) * 3
                for (x in 0 until pixelWidth) {
                    val colour = pixels[y * pixelWidth + x]
                    rgb[at++] = (colour ushr 16).toByte()
                    rgb[at++] = (colour ushr 8).toByte()
                    rgb[at++] = colour.toByte()
                }
            }
        }
    }

    private fun clear(band: Int, argb: IntArray) {
        val end = height(band) * pixelWidth
        require(argb.size >= end)
        argb.fill(palette.background or (255 shl 24), 0, end)
    }

    private fun draw(i: Int, glyph: Int, filled: Boolean, row: Int, band: Int, argb: IntArray) {
        val mask = coverage[glyph]
        val tile = coverage[PetalGlyphs.GLYPH_COUNT]
        val firstX = SUB - x[i] % SUB
        val firstY = SUB - y[i] % SUB
        var start = (y[i] / SUB - top(band)) * pixelWidth + x[i] / SUB - left
        for (v in firstY until stride step SUB) {
            var at = start
            for (u in firstX until stride step SUB) {
                val j = v * stride + u
                val ink = mask[j].toInt()
                argb[at++] = if (filled) light[tile[j] * LEVELS + ink] else dark[row * LEVELS + ink]
            }
            start += pixelWidth
        }
    }
}
