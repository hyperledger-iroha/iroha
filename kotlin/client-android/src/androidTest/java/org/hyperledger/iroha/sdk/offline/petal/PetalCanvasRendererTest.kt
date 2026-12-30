// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.petal

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.util.DisplayMetrics
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

/** Exercises the Android sender's bitmap and vector paths before display or camera blur. */
@RunWith(AndroidJUnit4::class)
class PetalCanvasRendererTest {
    @Test
    fun smallCardsRetainBothGlyphBandsAcrossCanvasDensities() {
        val encoder = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val renderer = PetalCanvasRenderer()
        // About 6.5, 7.2 and 8.6 physical pixels per glyph box. A centred card can start
        // between pixels when a view has one spare pixel after padding.
        for (width in intArrayOf(288, 320, 384)) {
            for (extra in 0..1) {
                val counter = if (extra == 0) 0 else 13
                val card = PetalDrawList.of(encoder.cells(counter))
                val w = width + 8 + extra
                val h = PetalRenderer.cardHeightPx(width) + 8 + extra
                val label = "width=$width frame=$counter"
                val pixels = render(renderer, card, width, w, h, DisplayMetrics.DENSITY_DEFAULT)
                val dense = render(renderer, card, width, w, h, DisplayMetrics.DENSITY_XHIGH)
                assertArrayEquals("$label changed with bitmap density", pixels, dense)

                // The square supplies the frame identity. Check both glyph lanes
                // independently even if all the non-glyph lanes already decoded.
                val image = luma(w, h, pixels)
                val frame = checkNotNull(PetalDecoder.decode(image).frame) { "$label missing square" }
                val header = checkNotNull(frame.atomPackets().firstOrNull()?.header ?: frame.beacon()?.header)
                assertEquals(label, PetalLaneHeader(encoder.meta.tag, counter), header)
                val expected = encoder.laneData(counter)
                val read = PetalKana.readKana(image, frame, header)
                for (lane in PetalKanaLane.ALL) {
                    val result = checkNotNull(read[lane.ordinal]) { "$label missing $lane" }
                    assertEquals("$label $lane", header, result.header)
                    assertArrayEquals("$label $lane", expected.kana(lane), result.result.data)
                }
            }
        }
    }

    @Test
    fun compactBandsMatchPhysicalPixelsAcrossFramesOriginsAndPalettes() {
        val encoder = PetalStreamEncoder(ByteArray(900) { it.toByte() }, 2)
        val renderer = PetalCanvasRenderer()
        val bitmap = Bitmap.createBitmap(340, 536, Bitmap.Config.ARGB_8888)
        try {
            bitmap.density = DisplayMetrics.DENSITY_XHIGH
            val canvas = Canvas(bitmap)
            canvas.translate(2.5f, 3.75f)
            fun checkBands(frame: Int, width: Float, x: Float, y: Float, palette: PetalPalette = PetalPalette.DEFAULT) {
                val card = PetalDrawList.of(encoder.cells(frame), palette)
                renderer.draw(canvas, card, x - 2.5f, y - 3.75f, width)
                val left = Math.floor(x.toDouble()).toInt()
                val top = Math.floor(y.toDouble()).toInt()
                val raster = PetalKanaRaster(width.toDouble(), x.toDouble() - left, y.toDouble() - top, palette)
                for (band in 0 until PetalLayout.KANA_BANDS) {
                    val w = raster.pixelWidth
                    val h = raster.height(band)
                    val expected = IntArray(w * h)
                    val actual = IntArray(w * h)
                    raster.render(card, band, expected)
                    bitmap.getPixels(actual, 0, w, left + raster.left, top + raster.top(band), w, h)
                    assertArrayEquals("frame=$frame width=$width x=$x y=$y band=$band", expected, actual)
                }
            }

            // Centring a 320 × 521.25 card in 522 rows leaves 3/8 px at its top.
            checkBands(0, 320f, 0f, 0.375f)
            checkBands(1, 320f, 3f, 4.375f)
            checkBands(1, 320f, -0.5f, 4.375f)
            checkBands(1, 320f, -0.5f, 4.125f)
            checkBands(1, 320f, -0.5f, 4.125f, PetalPalette(0x120820, 0xFFEECC, 0xEE5588, 0x332244))
            checkBands(2, 480f / PetalStreamView.CARD_ASPECT, 12.625f, 0f)
        } finally {
            bitmap.recycle()
        }
    }

    @Test
    fun scaledCanvasKeepsVectorDetailAtTheDestinationSize() {
        val renderer = PetalCanvasRenderer()
        val card = PetalDrawList.of(PetalStreamEncoder(ByteArray(900) { it.toByte() }, 2).cells(7))
        val width = 640
        val w = width + 8
        val h = PetalRenderer.cardHeightPx(width) + 8
        val direct = render(renderer, card, width, w, h, DisplayMetrics.DENSITY_DEFAULT)
        val scaled = render(renderer, card, width, w, h, DisplayMetrics.DENSITY_DEFAULT, canvasScale = 2f)
        assertArrayEquals(direct, scaled)
    }

    @Test
    fun tinySquareAloneRecoversPayloadAtFiveCapturesPerSecond() {
        val payload = ByteArray(8192) { (it * 0x9E3779B1L ushr 11).toByte() }
        val encoder = PetalStreamEncoder(payload, 2)
        val renderer = PetalCanvasRenderer()
        val session = PetalScanSession()
        // Crop both bands out completely. This must still work if a different
        // Android rasterizer happens to make even subpixel strokes legible.
        val size = 160
        val top = (size - PetalCanvasRenderer.cardHeight(size.toFloat())) / 2f
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        try {
            val canvas = Canvas(bitmap)
            val pixels = IntArray(size * size)
            for (sample in 0 until 60) {
                val timestamp = sample * 200L
                val index = encoder.playback.frameAt(timestamp / 1000.0)
                val counter = encoder.playback.counterAt(index)
                renderer.draw(canvas, PetalDrawList.of(encoder.cells(counter)), 0f, top, size.toFloat())
                bitmap.getPixels(pixels, 0, size, 0, 0, size, size)
                val outcome = session.push(luma(size, size, pixels), timestamp)
                assertEquals(0L, outcome.progress.integrityFailures)
                assertEquals(0L, session.stats().kanaLanes)
                val completed = outcome.completed ?: continue
                assertEquals(encoder.meta, completed.meta)
                assertArrayEquals(payload, completed.payload)
                return
            }
            throw AssertionError("Square-only transfer incomplete, ${session.stats()}")
        } finally {
            bitmap.recycle()
        }
    }

    private fun luma(w: Int, h: Int, pixels: IntArray): PetalLuma {
        val rgb = ByteArray(pixels.size * 3)
        for ((i, pixel) in pixels.withIndex()) {
            rgb[3 * i] = Color.red(pixel).toByte()
            rgb[3 * i + 1] = Color.green(pixel).toByte()
            rgb[3 * i + 2] = Color.blue(pixel).toByte()
        }
        return checkNotNull(PetalRgb.fromRaw(w, h, rgb)).toLuma()
    }

    private fun render(
        renderer: PetalCanvasRenderer,
        card: PetalDrawList,
        width: Int,
        w: Int,
        h: Int,
        density: Int,
        canvasScale: Float = 1f,
    ): IntArray {
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        try {
            bitmap.density = density
            val canvas = Canvas(bitmap)
            val saves = canvas.saveCount
            val left = (w - width) / 2f
            val top = (h - PetalCanvasRenderer.cardHeight(width.toFloat())) / 2f
            canvas.scale(canvasScale, canvasScale)
            renderer.draw(canvas, card, left / canvasScale, top / canvasScale, width / canvasScale)
            assertEquals(saves, canvas.saveCount)
            // The opaque background reaches all four corners just inside the card,
            // while the margin beyond antialiased edge pixels stays transparent.
            for (x in intArrayOf(0, w - 1)) {
                for (y in intArrayOf(0, h - 1)) {
                    assertEquals(0, Color.alpha(bitmap.getPixel(x, y)))
                    val insetX = if (x == 0) 6 else w - 7
                    val insetY = if (y == 0) 6 else h - 7
                    assertEquals(255, Color.alpha(bitmap.getPixel(insetX, insetY)))
                }
            }
            return IntArray(w * h).also { bitmap.getPixels(it, 0, w, 0, 0, w, h) }
        } finally {
            bitmap.recycle()
        }
    }
}
