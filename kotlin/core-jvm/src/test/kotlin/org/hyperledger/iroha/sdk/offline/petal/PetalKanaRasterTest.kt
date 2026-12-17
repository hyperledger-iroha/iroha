package org.hyperledger.iroha.sdk.offline.petal

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/** The compact bands use the same tile cuts and strokes as the vector draw list. */
class PetalKanaRasterTest {
    @Test
    fun coverageRequiresIndependentTilesAndStrokesBelowTwoPixels() {
        val palette = PetalPalette.DEFAULT
        assertFalse(PetalKanaRaster.supports(255.99))
        assertTrue(PetalKanaRaster.supports(256.0))
        assertTrue(PetalKanaRaster.supports(438.0))
        assertFalse(PetalKanaRaster.supports(439.0))
        assertFalse(PetalKanaRaster.supports(2 * PetalLayout.CANVAS / PetalDrawList.KANA_STROKE_WIDTH))
        assertFailsWith<IllegalArgumentException> { PetalKanaRaster(320.0, -0.5, 0.0, palette) }
        assertFailsWith<IllegalArgumentException> { PetalKanaRaster(320.0, 0.0, 1.0, palette) }
        val raster = PetalKanaRaster(320.0, 0.0, 0.0, palette)
        assertFailsWith<IllegalArgumentException> { raster.height(2) }
    }

    @Test
    fun translatedBandsMatchDirectCoverageForBothPolaritiesAndEveryGlyph() {
        val palette = PetalPalette(0x171713, 0xffedf6, 0xff9cd7, 0x260A4E)
        val encoder = PetalStreamEncoder(PetalTestSupport.payload(700, 2), 2)
        val seen = BooleanArray(32)
        for (width in listOf(256.0, 480.0 * 1024 / 1668, 320.0, 438.0)) {
            val phaseX = 0.4375
            val phaseY = 0.625
            val scale = width / 128.0
            val raster = PetalKanaRaster(width, phaseX, phaseY, palette)
            val scratch = IntArray(raster.pixelWidth * maxOf(raster.height(0), raster.height(1)) + 1) { 31 }
            for (band in 0..1) {
                val list = PetalDrawList.of(encoder.cells(band), palette)
                raster.render(list, band, scratch)
                assertEquals(31, scratch.last())
                val first = band * PetalLayout.KANA_BAND_TILES
                val last = first + PetalLayout.KANA_BAND_TILES
                for (i in first until last) {
                    val tile = list.kanaTiles[i]
                    seen[tile.glyph + if (tile.light) 16 else 0] = true
                    val x = Math.round(tile.x * scale + 8 * phaseX).toInt()
                    val y = Math.round((tile.y + PetalLayout.SQUARE_TOP) * scale + 8 * phaseY).toInt()
                    val side = Math.ceil(25 * scale).toInt()
                    for (py in y / 8..(y + side - 1) / 8) for (px in x / 8..(x + side - 1) / 8) {
                        var inside = 0
                        var ink = 0
                        for (dy in 0..7) for (dx in 0..7) {
                            val u = (px * 8 - x + dx + 0.5) / scale
                            val v = (py * 8 - y + dy + 0.5) / scale
                            if (PetalLayout.kanaInside(u, v)) inside++
                            if (PetalLayout.kanaInked(tile.glyph, u, v)) ink++
                        }
                        val at = (py - raster.top(band)) * raster.pixelWidth + px - raster.left
                        assertEquals(expectedColour(palette, tile, inside, ink), scratch[at], "tile $i pixel $px,$py")
                    }
                }
            }
        }
        assertTrue(seen.all { it })
    }

    private fun expectedColour(palette: PetalPalette, tile: PetalDrawTile, inside: Int, ink: Int): Int {
        fun weight(count: Int) = Math.round(4096 * StrictMath.pow(count / 64.0, 0.625)).toInt()
        val coverage = weight(inside)
        val bright = weight(if (tile.light) inside - ink else ink)
        val high = if (tile.light) palette.light else palette.darkGlyphColor(tile.rowFromSquare)
        val low = if (tile.light) palette.ink else palette.background
        var result = 0xff
        for (shift in 16 downTo 0 step 8) {
            val channel = (high ushr shift and 255) * bright + (low ushr shift and 255) * (coverage - bright) +
                (palette.background ushr shift and 255) * (4096 - coverage)
            result = result shl 8 or ((channel + 2048) / 4096)
        }
        return result
    }

    @Test
    fun smallSenderRecoversTheTopBandAtSixtyPercentFillUnderHeavyBlur() {
        // Trial 2 in the Rust 480p upright sweep. The nominal stroke on this
        // sender spans 1.46 pixels and the camera blur has sigma 1.6 pixels.
        val counter = 38619
        val encoder = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val source = PetalRenderer.render(encoder.cells(counter), PetalRenderOptions(320, 2))
        val config = PetalCaptureConfig.modern().copy(
            width = 640, height = 480, fill = 0.6, blurSigma = 1.6, noise = 5.0,
            rotationDeg = 279.7647820119158, tiltXDeg = 6.518455763486234, tiltYDeg = 1.8633399569410418,
            shiftX = 0.023873657609675657, shiftY = 0.0009449231687756812, gradientDeg = 22.14283949718658, seed = 3,
        )
        val image = PetalCameraSimulator.capture(source, PetalCameraSimulator.fitToFrame(config, 4.0))
        val frame = assertNotNull(PetalDecoder.decode(image).frame)
        val header = PetalLaneHeader(encoder.meta.tag, counter)
        val read = PetalKana.readKana(image, frame, header)
        for (lane in listOf(PetalKanaLane.P0, PetalKanaLane.K0, PetalKanaLane.P1)) {
            val result = assertNotNull(read[lane.ordinal])
            assertEquals(header, result.header)
            assertContentEquals(encoder.laneData(counter).kana(lane), result.result.data)
        }
    }
}
