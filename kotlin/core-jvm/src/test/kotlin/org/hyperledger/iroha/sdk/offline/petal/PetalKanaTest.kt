package org.hyperledger.iroha.sdk.offline.petal

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Ports of the reference `kana`, `glyphs` and card `layout` tests. */
class PetalKanaTest {
    private fun decode(lane: PetalKanaLane, header: PetalLaneHeader, word: ByteArray, confidence: DoubleArray) =
        PetalKana.decodeKanaWord(
            lane, header, word, confidence, IntArray(word.size), ByteArray(word.size), ByteArray(lane.dataLength),
        )

    @Test
    fun compactReaderUsesTheProjectedGlyphSize() {
        val reader = PetalKanaReader()
        fun accepts(size: Double): Boolean {
            val scale = size / PetalLayout.KANA_GLYPH_BOX
            val h = PetalHomography(doubleArrayOf(0.0, -scale, 416.0, scale, 0.0, 30.0, 0.0, 0.0, 1.0))
            return reader.compactScale(PetalPose.plain(h))
        }
        assertFalse(accepts(4.99))
        assertTrue(accepts(5.01))
        assertTrue(accepts(7.49))
        assertFalse(accepts(7.51))
    }

    @Test
    fun wholeBandBoundsRespectClippingDistortionAndProjectivePoles() {
        val reader = PetalKanaReader()
        fun pose(x: Double, k: Double = 0.0, pole: Double = 0.0): PetalPose {
            val h = PetalHomography(doubleArrayOf(0.0, -0.25, x, 0.25, 0.0, 112.0, pole, 0.0, 1.0))
            return PetalPose(h, k, 320.0, 240.0, 320.0 * 320.0)
        }
        for (band in 0..1) {
            for (k in doubleArrayOf(0.0, -0.12, 0.12)) {
                val p = pose(448.0, k)
                assertTrue(reader.bandInImage(band, p, 640, 480))
                for (tile in PetalLayout.KANA_DATA_TILES) {
                    if (PetalLayout.TILE_BAND[tile] != band) continue
                    for (corner in 0..3) {
                        val x = PetalLayout.TILE_X[tile] + (corner and 1) * PetalLayout.KANA_TILE
                        val y = PetalLayout.TILE_Y[tile] + (corner shr 1) * PetalLayout.KANA_TILE
                        val mapped = p.apply(x, y)
                        assertTrue(mapped[0] >= 0 && mapped[0] < 640 && mapped[1] >= 0 && mapped[1] < 480)
                    }
                }
            }
            assertFalse(reader.bandInImage(band, pose(448.0, pole = -0.001), 640, 480))
            assertFalse(reader.bandInImage(band, pose(448.0, 2.0), 640, 480))
        }
        assertFalse(reader.bandInImage(0, pose(560.0), 640, 480))
        assertTrue(reader.bandInImage(1, pose(560.0), 640, 480))
        assertFalse(reader.bandInImage(1, pose(320.0), 640, 480))
    }

    @Test
    fun narrowBlurredBandsVerifyTogetherAndRespectFrameAndSkip() {
        val encoder = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        checkNarrowBands(encoder, 41881, "narrow_320_480p.y")
    }

    @Test
    fun spillRankingRecoversTheAndroidCardAndKeepsConfidentGlyphs() {
        val reader = PetalKanaReader()
        val card = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val rng = PetalXorshift32(20_261_215)
        val stream = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        // The lower Android band needs the runner-up adjustment. Reuse the
        // decoder on a rounded image where a stronger peak must keep its rank.
        checkNarrowBands(card, 15447, "narrow_320_android.y", intArrayOf(20, 41), reader)
        checkNarrowBands(stream, 36937, "narrow_320_legacy.y", intArrayOf(35, -1), reader) {
            ((it + 12) / 25 * 25 * 82 + 50) / 100
        }
        checkNarrowBands(card, 15447, "narrow_320_android.y", intArrayOf(20, 41), reader)
    }

    @Test
    fun spatialPairsShareStorageWithTheOtherRankings() {
        val reader = PetalKanaReader()
        val card = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val rng = PetalXorshift32(20_261_215)
        val stream = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        // K0 needs spatial extras 204, 252, 296 and 447. Reuse the same
        // links for an early pair on the spill pass, then the late pair again.
        repeat(2) {
            checkNarrowBands(card, 44150, "narrow_320_spatial.y", intArrayOf(34, 16), reader, intArrayOf(0, 7))
            checkNarrowBands(stream, 36937, "narrow_320_legacy.y", intArrayOf(32, 22), reader) {
                it / 14 * 14 * 79 / 100
            }
        }
    }

    @Test
    fun stripCorrectionRecoversBothGlyphWordsUnderHeavyBlur() {
        val rng = PetalXorshift32(20_261_215)
        val encoder = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y")
        // At 90% luma the upper word also needs the local optical estimate.
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y") { it * 9 / 10 }
    }

    @Test
    fun blurredGlyphsRecoverWithUpToFourAdditionalDifferences() {
        val rng = PetalXorshift32(20_261_215)
        val encoder = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(23, 19)) { it * 4 / 5 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(19, 23)) { it / 14 * 14 }
        // Both bands use the wider list at step 16. Step 18 requires a pair on K1.
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(20, 25)) { it / 16 * 16 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(19, 27)) { it / 18 * 18 }
        // After dimming, K1 needs four extra changes on the first ranking.
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(22, 30)) { it / 18 * 18 * 95 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(34, 31)) { it / 13 * 13 * 91 / 100 }
    }

    @Test
    fun dimQuantizedSamplesRecoverWithRecalibrationAndFourMoveJoins() {
        val rng = PetalXorshift32(20_261_215)
        val encoder = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(23, 30)) { it / 9 * 9 * 81 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(26, 27)) { it / 10 * 10 * 79 / 100 }
    }

    @Test
    fun spatialCorrectionRecoversBothBandsUnderHeavyBlur() {
        val rng = PetalXorshift32(20_261_215)
        val encoder = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(43, 34)) { it / 19 * 19 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(38, 39)) { it / 15 * 15 * 79 / 100 }
    }

    @Test
    fun boundedSearchRecoversOppositeBandsOnTheSameReader() {
        val rng = PetalXorshift32(20_261_215)
        val encoder = PetalStreamEncoder(ByteArray(15_411) { rng.nextByte().toByte() }, 2)
        val reader = PetalKanaReader()
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(41, 32), reader) { it / 19 * 19 * 95 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(23, 26), reader) { it / 18 * 18 * 90 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(44, 32), reader) { it / 19 * 19 * 98 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(44, 30), reader) { it / 19 * 19 * 91 / 100 }
        // The lower band needs the spatial ranking to account for paired readings.
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(30, 33), reader) { it / 17 * 17 * 78 / 100 }
        // The optical adjustment restores both bands at 77%. At 86% the
        // spill adjustment restores K1 while K0 still has no verified word.
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(28, 39), reader) { it / 15 * 15 * 77 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(-1, 38), reader) { it / 19 * 19 * 86 / 100 }
        checkNarrowBands(encoder, 36937, "narrow_320_legacy.y", intArrayOf(41, 32), reader) { it / 19 * 19 * 95 / 100 }
    }

    @Test
    fun packedDotProductsStayInsideTheirSignedFields() {
        for ((count, table) in listOf(
            36 to PetalKanaWeights.DARK, 36 to PetalKanaWeights.LIGHT,
            36 to PetalKanaWeights.REFINED_DARK, 36 to PetalKanaWeights.REFINED_LIGHT,
            135 to PetalOpticalWeights.DARK, 135 to PetalOpticalWeights.LIGHT,
        )) {
            // Raw taps, fitted residuals and pooled sums have distinct bounds.
            for (g in 0 until 16) {
                var bound = 0L
                for (row in 0 until count) {
                    val weight = table[16 * row + g]
                    assertTrue(weight in -152..152)
                    val magnitude = when {
                        row < 36 -> 255L
                        row < 45 -> 512L
                        else -> 1020L
                    }
                    bound += magnitude * kotlin.math.abs(weight)
                }
                val bits = when {
                    g >= 12 -> 32
                    g % 3 == 1 -> 22
                    else -> 21
                }
                assertTrue(bound < (1L shl (bits - 1)), "Column $g bound $bound exceeds $bits signed bits")
            }
        }
    }

    @Test
    fun packedRecalibrationHasRoomForTheOpticalScoresAndRoundedIntercept() {
        for ((optical, weights) in listOf(
            PetalOpticalWeights.DARK to PetalOpticalWeights.RECALIBRATED_DARK,
            PetalOpticalWeights.LIGHT to PetalOpticalWeights.RECALIBRATED_LIGHT,
        )) {
            val scoreBounds = LongArray(16) { g ->
                (0 until 204).sumOf { row ->
                    val magnitude = when (row) {
                        in 0..35 -> 255L
                        in 36..44 -> 512L
                        in 45..134 -> 1020L
                        else -> 1L
                    }
                    magnitude * kotlin.math.abs(optical[16 * row + g])
                }
            }
            for (g in 0 until 16) {
                val offset = 256L * weights[256 + g] + 128L
                val bound = kotlin.math.abs(offset) + scoreBounds.indices.sumOf { row ->
                    scoreBounds[row] * kotlin.math.abs(weights[16 * row + g])
                }
                assertTrue(bound <= Int.MAX_VALUE, "Packed column $g can reach $bound")
            }
        }
    }

    @Test
    fun groupedSyndromesRecoverEveryNibbleDifferenceAcrossTheEntireWord() {
        val resolver = PetalKanaResolver()
        val cache = PetalKanaReader.BroadBand()
        val lane = PetalKanaLane.K1
        val header = PetalLaneHeader(129, 53)
        val data = PetalKana.kanaData(header, lane, ByteArray(lane.dataLength - 4) { it.toByte() })
        val word = PetalKana.encodeKanaLane(lane, data)
        val read = BooleanArray(word.size * 2) { true }
        val light = BooleanArray(read.size)
        // At most 28 bytes give 224 independent bits. Include the parity
        // tail and change both nibbles of every affected byte.
        for (first in word.indices step 28) {
            val end = minOf(first + 28, word.size)
            val scores = IntArray(read.size * 16) { -6144 }
            for (i in read.indices) {
                val glyph = (word[i / 2].toInt() ushr (4 - 4 * (i % 2))) and 15
                if (i / 2 !in first until end) {
                    scores[i * 16 + glyph] = 0
                    continue
                }
                val best = glyph xor (1 + i % 15)
                // Odd strides permute all 16 deltas, interleaving dependent
                // and independent moves in different orders across tiles.
                for (rank in 0 until 16) {
                    val delta = (rank * (2 * i + 1)) and 15
                    scores[i * 16 + (best xor delta)] = -rank
                }
            }
            val result = assertNotNull(resolver.resolve(lane, header, scores, read, light, cache)).result
            assertContentEquals(data, result.data)
            assertEquals(end - first, result.corrected)
            assertEquals(0, result.erasures)
        }
    }

    @Test
    fun tripleSearchRespectsPrefixAndGapLimitsAtTheEndOfTheList() {
        val resolver = PetalKanaResolver()
        val cache = PetalKanaReader.BroadBand()
        val lane = PetalKanaLane.K0
        val header = PetalLaneHeader(129, 53)
        val data = PetalKana.kanaData(header, lane, ByteArray(lane.dataLength - 4) { it.toByte() })
        val word = PetalKana.encodeKanaLane(lane, data)
        val read = BooleanArray(word.size * 2) { true }
        val light = BooleanArray(read.size)
        fun attempt(middle: Int, lastGap: Int): PetalKanaResult? {
            val rows = IntArray(read.size * 16) { -6144 }
            for (i in read.indices) {
                val glyph = (word[i / 2].toInt() ushr (4 - 4 * (i % 2))) and 15
                val best = glyph xor when {
                    i < 56 -> 15
                    i == 58 || i == middle -> 1
                    i == 185 -> 2
                    else -> 0
                }
                rows[i * 16 + best] = 0
                // Four independent changes per tile, ordered by tile then bit.
                for (bit in 0 until 4) {
                    val rank = 4 * i + bit
                    val gap = if (rank == 741) lastGap else if (rank > 741) 6144 else rank + 1
                    rows[i * 16 + (best xor (1 shl bit))] = -gap
                }
            }
            return resolver.resolve(lane, header, rows, read, light, cache)
        }
        // Last allowed alternative at index 511 after the 230 pivots.
        val recovered = assertNotNull(attempt(119, 6143))
        assertContentEquals(data, recovered.result.data)
        assertEquals(31, recovered.result.corrected)
        assertEquals(0, recovered.result.erasures)
        assertContentEquals(data, assertNotNull(attempt(137, 6143)).result.data)
        assertNull(attempt(138, 6143))
        assertNull(attempt(119, 6144))
        assertContentEquals(data, assertNotNull(attempt(119, 6143)).result.data)
    }

    @Test
    fun expensiveMatchesStayInReserveAcrossRankingsButNeverAcrossReads() {
        val resolver = PetalKanaResolver()
        val cache = PetalKanaReader.BroadBand()
        val lane = PetalKanaLane.K0
        val header = PetalLaneHeader(4, 0)
        val data = PetalKana.kanaData(header, lane, ByteArray(lane.dataLength - 4))
        val word = PetalKana.encodeKanaLane(lane, data)
        val read = BooleanArray(2 * word.size) { true }
        val light = BooleanArray(read.size) { true }
        fun attempt(parity: Int, firstGap: Int): PetalKanaResult {
            val scores = IntArray(read.size * 16)
            var changed = 0
            for (i in read.indices) {
                val g = (word[i / 2].toInt() ushr (4 - 4 * (i % 2))) and 15
                scores[16 * i + g] = 262_144
                if (i % 2 == 0 && g >= 2 && g % 2 == parity && changed < 16) {
                    scores[16 * i + (g xor 1)] = 262_144 + if (changed == 0) firstGap else 4096
                    changed++
                }
            }
            assertEquals(16, changed)
            val result = assertNotNull(resolver.resolve(lane, header, scores, read, light, cache))
            assertContentEquals(data, result.result.data)
            assertEquals(0, result.result.erasures)
            return result
        }
        // At 65,536, recalibration finds the even glyphs directly. The odd
        // glyphs still need all sixteen corrections from the reserved word.
        assertEquals(16, attempt(0, 4095).result.corrected)
        assertEquals(0, attempt(0, 4096).result.corrected)
        assertEquals(16, attempt(1, 4096).result.corrected)
        assertNull(resolver.resolve(lane, header, IntArray(read.size * 16), read, light, cache))
    }

    @Test
    fun boundedJoinChoosesByImageCostBeforeOneVerificationAndResetsBetweenBands() {
        val lane = PetalKanaLane.K0
        val header = PetalLaneHeader(4, 0)
        val data = PetalKana.kanaData(header, lane, ByteArray(lane.dataLength - 4))
        val word = PetalKana.encodeKanaLane(lane, data)
        val resolver = PetalKanaResolver()
        val cache = PetalKanaReader.BroadBand()
        val read = BooleanArray(2 * word.size) { true }
        val light = BooleanArray(read.size)
        fun attempt(stride: Int, scale: Int, vararg extras: Int, tieExtras: Boolean = false): PetalKanaResult? {
            fun position(rank: Int) = rank * stride % (4 * read.size)
            val hard = IntArray(read.size) { i -> (word[i / 2].toInt() ushr (4 - 4 * (i % 2))) and 15 }
            for (index in extras) {
                val bit = position(230 + index)
                hard[bit / 4] = hard[bit / 4] xor (1 shl (bit % 4))
            }
            val scores = IntArray(16 * read.size) { 8192 - 743 * scale }
            for (i in hard.indices) scores[16 * i + hard[i]] = 8192
            for (rank in 0 until 742) {
                val bit = position(rank)
                val alt = hard[bit / 4] xor (1 shl (bit % 4))
                val gap = if (tieExtras && rank >= 230) 231 else rank + 1
                scores[16 * (bit / 4) + alt] = 8192 - gap * scale
            }
            return resolver.resolve(lane, header, scores, read, light, cache)
        }
        fun checkOrder(stride: Int, first: IntArray, second: IntArray) {
            // Both matches look affordable. If the first fails the independent
            // checks, the reader must not try the second one.
            assertContentEquals(data, assertNotNull(attempt(stride, 1, *first)).result.data)
            assertNull(attempt(stride, 1, *second))
            // Increase all score gaps so the first now conflicts with the image.
            assertContentEquals(data, assertNotNull(attempt(stride, 8, *second)).result.data)
        }
        // Resume across a 32-move batch boundary, then reuse the same
        // resolver after a hit in the very last slot.
        assertContentEquals(data, assertNotNull(attempt(37, 1, 31)).result.data)
        assertContentEquals(data, assertNotNull(attempt(37, 1, 31, 32)).result.data)
        assertContentEquals(data, assertNotNull(attempt(37, 1, 511)).result.data)
        // A single bucket spans all 16 batches, with the second correction
        // in its final tile. Neither the cursor nor the tile span may reset.
        assertContentEquals(data, assertNotNull(attempt(1, 1, 32, 510, tieExtras = true)).result.data)
        assertContentEquals(data, assertNotNull(attempt(37, 1, 32)).result.data)

        // The smaller middle index wins for triples. Quadruples favour the
        // latest prefix pair. Even a late triple outranks an earlier quadruple.
        checkOrder(37, intArrayOf(3, 9, 418), intArrayOf(1, 10, 290))
        checkOrder(3, intArrayOf(27, 100, 102, 511), intArrayOf(30, 34, 102, 511))
        checkOrder(37, intArrayOf(0, 319, 511), intArrayOf(1, 72, 78, 376))

        // The last allowed exact match and the first one beyond the bound.
        assertContentEquals(data, assertNotNull(attempt(3, 8, 40, 116, 251, 435)).result.data)
        assertNull(attempt(3, 8, 64, 114, 263, 490))
        assertContentEquals(data, assertNotNull(attempt(3, 8, 40, 116, 251, 435)).result.data)
    }

    @Test
    fun binaryResolutionRequiresExactParityAndTheVerifiedHeaderEvenWithMissingNibbles() {
        val resolver = PetalKanaResolver()
        val cache = PetalKanaReader.BroadBand()
        val lane = PetalKanaLane.K1
        val header = PetalLaneHeader(42, 900)
        val data = PetalKana.kanaData(header, lane, ByteArray(lane.dataLength - 4) { 0xa3.toByte() })
        val word = PetalKana.encodeKanaLane(lane, data)
        val read = BooleanArray(word.size * 2) { true }
        val light = BooleanArray(read.size)
        fun scores(): IntArray {
            val values = IntArray(read.size * 16) { -3072 }
            for (i in read.indices) {
                val glyph = (word[i / 2].toInt() ushr (4 - (i % 2) * 4)) and 15
                values[i * 16 + glyph] = 0
            }
            return values
        }
        val rows = scores()
        for (i in 0 until 50 step 2) {
            read[i] = false
            rows.fill(0, 16 * i, 16 * (i + 1))
        }
        val recovered = assertNotNull(resolver.resolve(lane, header, rows, read, light, cache))
        assertContentEquals(data, recovered.result.data)
        assertEquals(0, recovered.result.erasures)
        assertEquals((0 until 25).count { (word[it].toInt() and 0xf0) != 0 }, recovered.result.corrected)
        assertNull(resolver.resolve(lane, PetalLaneHeader(42, 901), rows, read, light, cache))
        assertNull(resolver.resolve(lane, PetalLaneHeader(43, 900), rows, read, light, cache))
        assertNull(resolver.resolve(PetalKanaLane.K0, header, rows, read, light, cache))
        // A nonzero parity tail with roots 0..31 leaves the searched syndromes
        // and the CRC intact. The reserved root still has to reject this word.
        read.fill(true)
        val tail = PetalReedSolomon(32).encode(byteArrayOf(1))
        for (j in tail.indices) {
            val p = data.size + j
            word[p] = (word[p].toInt() xor tail[j].toInt()).toByte()
        }
        assertNull(resolver.resolve(lane, header, scores(), read, light, cache))
        assertContentEquals(data, recovered.result.data)
    }

    private fun checkNarrowBands(
        encoder: PetalStreamEncoder,
        counter: Int,
        fixture: String,
        corrections: IntArray? = null,
        reader: PetalKanaReader = PetalKanaReader(),
        erasures: IntArray = intArrayOf(0, 0),
        transform: (Int) -> Int = { it },
    ) {
        val header = PetalLaneHeader(encoder.meta.tag, counter)
        val data = java.nio.file.Files.readAllBytes(PetalTestSupport.fixturePath(fixture))
        for (i in data.indices) data[i] = transform(data[i].toInt() and 255).toByte()
        val image = assertNotNull(PetalLuma.fromRaw(640, 480, data))
        val frame = assertNotNull(PetalDecoder.decode(image).frame)
        val results = arrayOfNulls<PetalKanaResult>(PetalKanaLane.ALL.size)
        val expected = encoder.laneData(counter)
        for (skip in listOf(BooleanArray(2), booleanArrayOf(false, true), booleanArrayOf(true, false))) {
            reader.read(image, frame, PetalLaneHeader(header.tag, counter + 1), skip, results)
            for (lane in PetalKanaLane.ALL) {
                if (skip[lane.band] || (lane.isGlyph && corrections?.get(lane.band) == -1)) {
                    assertNull(results[lane.ordinal])
                } else {
                    val result = assertNotNull(results[lane.ordinal])
                    assertEquals(header, result.header)
                    assertContentEquals(expected.kana(lane), result.result.data)
                    if (lane.isGlyph && corrections != null) {
                        assertEquals(corrections[lane.band], result.result.corrected)
                        assertEquals(erasures[lane.band], result.result.erasures)
                    }
                }
            }
        }
        reader.read(image, frame, PetalLaneHeader(header.tag xor 1, counter), BooleanArray(2), results)
        assertTrue(results.all { it == null })
        reader.read(image, frame, PetalLaneHeader(header.tag, counter + 2), BooleanArray(2), results)
        assertTrue(results.all { it == null })
    }

    @Test
    fun interiorAndClippedTileSamplesMatchTheScalarReaderBitForBit() {
        val reader = PetalKanaReader()
        val image = assertNotNull(PetalLuma.fromRaw(65, 47, ByteArray(65 * 47) { (it * 37 + it / 65 * 13).toByte() }))
        val single = assertNotNull(PetalLuma.fromRaw(1, 1, byteArrayOf(117)))
        val poses = listOf(
            doubleArrayOf(32.25, 22.75, 33.3, 22.91, 32.42, 23.68),
            doubleArrayOf(32.25, 22.75, 31.59, 22.03, 31.67, 23.16),
            doubleArrayOf(1.0, 0.5, 0.125, 0.55, 1.2, 1.875),
            doubleArrayOf(64.5, 46.5, 65.0, 46.25, 64.5, 47.125),
            doubleArrayOf(13.0, 13.0, 14.0, 13.0, 13.0, 14.0),
            doubleArrayOf(52.0, 34.0, 53.0, 34.0, 52.0, 35.0),
        )
        for (grid in listOf(PetalKanaTables.GRID, PetalKanaTables.COARSE_GRID)) {
            val samples = DoubleArray(grid.size * grid.size)
            val side = PetalLayout.KANA_TILE
            for (luma in listOf(image, single)) for (p in poses) {
                val actual = reader.sampleGrid(luma, p, grid, samples)
                var expected = 0.0
                for (j in grid.indices) for (i in grid.indices) {
                    val b = (j + 0.5) * side / grid.size - side / 2
                    val a = (i + 0.5) * side / grid.size - side / 2
                    val x = p[0] + b * (p[4] - p[0]) + a * (p[2] - p[0])
                    val y = p[1] + b * (p[5] - p[1]) + a * (p[3] - p[1])
                    val value = luma.sample(x, y)
                    assertEquals(value.toRawBits(), samples[j * grid.size + i].toRawBits())
                    expected += value
                }
                assertEquals(expected.toRawBits(), actual.toRawBits())
            }
        }
    }

    @Test
    fun sparseBlurMatchesDenseConvolutionAtEveryInterpolationTap() {
        val side = 67
        val step = 0.5
        val margin = 4.0
        val source = DoubleArray(side * side) { ((it * 29 + it / side) % 37).toDouble() }
        for ((index, sigma) in PetalKana.KANA_BLURS.withIndex()) {
            val reach = Math.ceil(3.0 * sigma / step).toInt()
            val weights = DoubleArray(2 * reach + 1) {
                val d = (it - reach) * step
                StrictMath.exp(-(d * d) / (2.0 * sigma * sigma))
            }
            val sum = weights.sum()
            var dense = source
            for (horizontal in listOf(true, false)) {
                val input = dense
                dense = DoubleArray(input.size) { at ->
                    var value = 0.0
                    for (k in -reach..reach) {
                        val x = at % side + if (horizontal) k else 0
                        val y = at / side + if (horizontal) 0 else k
                        if (x in 0 until side && y in 0 until side) value += (weights[k + reach] / sum) * input[y * side + x]
                    }
                    value
                }
            }
            val sparse = DoubleArray(source.size) { Double.NaN }
            PetalKanaTables.RasterBlur(index).apply(source, sparse.copyOf(), sparse)
            for (grid in listOf(PetalKana.KANA_GRID, PetalKana.KANA_COARSE_GRID)) {
                if (grid == PetalKana.KANA_COARSE_GRID && index != PetalKanaTables.COARSE_BLUR) continue
                val taps = (0 until grid).flatMap {
                    val low = (((it + 0.5) * PetalLayout.KANA_TILE / grid + margin) / step).toInt()
                    listOf(low, low + 1)
                }
                for (y in taps) for (x in taps) {
                    val at = y * side + x
                    assertEquals(dense[at].toRawBits(), sparse[at].toRawBits(), "blur $index at ($x, $y)")
                }
            }
        }
    }

    @Test
    fun interleavedInkPreservesBothPolaritiesAtEveryGridPoint() {
        val side = PetalKana.KANA_GRID
        for (blur in PetalKana.KANA_BLURS.indices) {
            for (glyph in 0 until PetalGlyphs.GLYPH_COUNT) {
                val norm = blur * PetalGlyphs.GLYPH_COUNT + glyph
                val block = PetalKanaTables.offset(blur, glyph / 8 * 8)
                for (p in 0 until side * side) {
                    val ink = PetalKanaTables.INK[block + 8 * p + glyph % 8]
                    val inside = PetalKanaTables.INSIDE[blur * side * side + p]
                    val dark = ink / PetalKanaTables.DARK_NORM[norm]
                    val light = (inside - ink) / PetalKanaTables.LIGHT_NORM[norm]
                    assertEquals(PetalKana.templateProbe(blur, glyph, false, p % side, p / side), dark)
                    assertEquals(PetalKana.templateProbe(blur, glyph, true, p % side, p / side), light)
                }
            }
        }
    }

    @Test
    fun cleanWordsSkipRankingAndRetriesRestoreScratchWithoutChangingResults() {
        val header = PetalLaneHeader(93, 1234)
        for (lane in PetalKanaLane.ALL) {
            val data = PetalKana.kanaData(header, lane, ByteArray(16 * lane.atoms) { (17 * it + 34).toByte() })
            val word = PetalKana.encodeKanaLane(lane, data)
            val order = IntArray(word.size) { -1 }
            val trial = ByteArray(word.size)
            val confidence = DoubleArray(word.size) { 1.0 }
            val scratch = ByteArray(data.size)
            fun read(input: ByteArray, expected: PetalLaneHeader) =
                PetalKana.decodeKanaWord(lane, expected, input, confidence, order, trial, scratch)
            val clean = assertNotNull(read(word, header))
            assertTrue(order.all { it == -1 })
            val damaged = word.copyOf()
            for (i in 0..lane.parityLength / 2) damaged[i] = (damaged[i].toInt() xor 0x53).toByte()
            val original = damaged.copyOf()
            assertNull(read(damaged, PetalLaneHeader(94, 1234)))
            val corrected = assertNotNull(read(damaged, header))
            assertEquals(if (lane.isGlyph) 4 else 2, corrected.result.erasures)
            assertContentEquals(original, damaged)
            trial.fill(23)
            assertContentEquals(data, clean.result.data)
            assertContentEquals(data, corrected.result.data)
        }
    }

    @Test
    fun boundedErasuresMatchStableFullRankingForEverySchedule() {
        val header = PetalLaneHeader(93, 1234)
        val wrong = PetalLaneHeader(94, header.frame)
        for (lane in PetalKanaLane.ALL) {
            val n = lane.wordLength
            val data = PetalKana.kanaData(header, lane, ByteArray(16 * lane.atoms) { (it + 1).toByte() })
            val word = PetalKana.encodeKanaLane(lane, data)
            val cases = listOf(
                DoubleArray(n) { 1.0 },
                DoubleArray(n) { (n - it).toDouble() },
                DoubleArray(n) { ((it * 53) % 19).toDouble() },
                DoubleArray(n) { if (it % 7 == 0) -0.0 else 0.0 },
            )
            for (retry in listOf(false, true)) for (confidence in cases) {
                val keep = if (!lane.isGlyph) 13 else if (retry) 29 else 16
                val order = IntArray(n) { -1 }
                // Refuse the valid word under a different tag to force all erasure trials.
                assertNull(PetalKana.decodeKanaWord(lane, wrong, word, confidence, order, ByteArray(n), ByteArray(data.size), retry))
                val sorted = confidence.indices.sortedWith { a, b -> PetalNumerics.totalCompare(confidence[a], confidence[b]) }
                assertEquals(sorted.take(keep), order.take(keep))
                assertTrue((keep until n).all { order[it] == -1 })
            }
        }
    }

    @Test
    fun rawPolarityFitsOnlyVisibleDataTilesAndChecksTheFrame() {
        val lane = PetalKanaLane.P1
        val header = PetalLaneHeader(9, 0)
        val data = PetalKana.kanaData(header, lane, ByteArray(16) { 11 })
        val word = PetalKana.encodeKanaLane(lane, data)
        val read = BooleanArray(PetalKana.KANA_DATA_TILES) { true }
        val levels = DoubleArray(read.size) { 1e6 }
        val reader = PetalKanaReader()
        for (missing in intArrayOf(0, 10, 13)) {
            for (i in 0 until word.size * 8) {
                read[i] = i >= missing * 8
                val lit = (word[i / 8].toInt() ushr (7 - i % 8)) and 1 != 0
                levels[i] = if (!read[i]) 1e6 else if (lit) 89.0 else 85.0
            }
            val got = assertNotNull(reader.recoverPolarity(lane, PetalLaneHeader(9, 65535), read, levels))
            assertContentEquals(data, got.result.data)
            assertEquals(header, got.header)
            assertEquals(if (missing == 10) 7 else missing, got.result.erasures)
            assertNull(reader.recoverPolarity(lane, PetalLaneHeader(9, 3), read, levels))
        }
        read.fill(false, 0, word.size * 8)
        assertNull(reader.recoverPolarity(lane, header, read, levels))
    }

    @Test
    fun extendedPolarityRequiresAMatchingCrcEvenAtWrap() {
        val lane = PetalKanaLane.P0
        val header = PetalLaneHeader(33, 0)
        val data = PetalKana.kanaData(header, lane, ByteArray(16) { 11 })
        val word = PetalKana.encodeKanaLane(lane, data)
        val confidence = DoubleArray(word.size) { 1.0 }
        for (i in 0 until 13) {
            word[i] = (word[i].toInt() xor 0x53).toByte()
            confidence[i] = 0.0
        }
        val recovered = assertNotNull(decode(lane, PetalLaneHeader(33, 65535), word, confidence))
        assertEquals(header, recovered.header)
        assertContentEquals(data, recovered.result.data)
        assertEquals(13, recovered.result.erasures)
        assertNull(decode(lane, PetalLaneHeader(34, 65535), word, confidence))
    }

    @Test
    fun softGlyphsRecoverThirtyDamagedBytesOnlyUnderVerifiedPolarity() {
        val header = PetalLaneHeader(44, 2)
        val p = PetalKanaLane.P0
        val k = PetalKanaLane.K0
        val signs = PetalKana.encodeKanaLane(p, PetalKana.kanaData(header, p, ByteArray(16) { 42 }))
        val verified = assertNotNull(decode(p, header, signs, DoubleArray(signs.size)))
        val data = PetalKana.kanaData(header, k, ByteArray(112) { 7 })
        val word = PetalKana.encodeKanaLane(k, data)
        val seen = BooleanArray(PetalKana.KANA_DATA_TILES) { it != 0 }
        val leads = DoubleArray(seen.size)
        val light = DoubleArray(seen.size * 16)
        val dark = DoubleArray(light.size)
        for (i in seen.indices) {
            val values = if (i >= 296 || (signs[i / 8].toInt() ushr (7 - i % 8)) and 1 != 0) light else dark
            val glyph = (word[i / 2].toInt() ushr (if (i % 2 == 0) 4 else 0)) and 15
            values[16 * i + glyph] = 0.9
            if (i < 60 && i % 2 == 0) {
                values[16 * i + (glyph xor 1)] = 0.9001
                word[i / 2] = (word[i / 2].toInt() xor 0x10).toByte()
            }
        }
        assertNull(decode(k, header, word, DoubleArray(word.size)))
        val reader = PetalKanaReader()
        val result = assertNotNull(reader.recoverGlyphs(k, verified, seen, light, dark, leads))
        assertContentEquals(data, result.result.data)
        assertEquals(29, result.result.erasures)
        val other = PetalKanaResult(verified.result, PetalLaneHeader(header.tag, 3))
        assertNull(reader.recoverGlyphs(k, other, seen, light, dark, leads))
        seen.fill(false)
        assertNull(reader.recoverGlyphs(k, verified, seen, light, dark, leads))
    }

    @Test
    fun centreTemplatesRetainTheOriginalSpacingAndRenormalizeEachPolarity() {
        val centres = PetalKanaTables.Centres
        assertContentEquals(PetalKanaTables.GRID.copyOfRange(2, 10), centres.grid)
        for (light in listOf(false, true)) for (blur in PetalKana.KANA_BLURS.indices) {
            val table = if (light) centres.light else centres.dark
            for (glyph in 0 until PetalGlyphs.GLYPH_COUNT) {
                val crop = DoubleArray(64) { i ->
                    PetalKana.templateProbe(blur, glyph, light, 2 + i % 8, 2 + i / 8)
                }
                val mean = crop.average()
                val norm = Math.sqrt(crop.sumOf { (it - mean) * (it - mean) })
                val first = (blur * PetalGlyphs.GLYPH_COUNT + glyph / 8 * 8) * 64 + glyph % 8
                for (p in crop.indices) assertEquals((crop[p] - mean) / norm, table[first + 8 * p], 1e-12)
            }
        }
    }

    @Test
    fun fullGridBoundOnlyRejectsWordsThatExceedTheExactUncertaintyLimit() {
        val reader = PetalKanaReader()
        val signs = ByteArray(PetalKana.KANA_POLARITY_WORD) { (it * 37).toByte() }
        val n = PetalKana.KANA_DATA_TILES
        val present = BooleanArray(n) { true }
        val clear = DoubleArray(n * 16) { if (it % 16 == 7) 1.0 else 0.0 }
        val flat = DoubleArray(n * 16)
        assertTrue(reader.fullReadTooUncertain(signs, present, flat, flat))
        assertFalse(reader.fullReadTooUncertain(signs, present, clear, clear))
        // The exact limit is allowed. A pair with either tile missing contributes one.
        for (i in 0 until 96 step 2) present[i] = false
        assertFalse(reader.fullReadTooUncertain(signs, present, clear, clear))
        present[96] = false
        assertTrue(reader.fullReadTooUncertain(signs, present, clear, clear))

        val random = java.util.Random(106)
        var rejected = 0
        repeat(64) { run ->
            val scale = (run + 1) / 64.0
            val light = DoubleArray(n * 16) { random.nextDouble() * scale }
            val dark = DoubleArray(n * 16) { random.nextDouble() * scale }
            for (i in present.indices) present[i] = random.nextDouble() > 0.02
            if (reader.fullReadTooUncertain(signs, present, light, dark)) {
                rejected++
                val weights = DoubleArray(n / 2) { 1.0 }
                for (i in present.indices) {
                    val isLight = i >= signs.size * 8 || (signs[i / 8].toInt() and (128 ushr (i % 8))) != 0
                    val row = (if (isLight) light else dark).copyOfRange(i * 16, (i + 1) * 16)
                    val best = row.max()
                    val mass = row.sumOf { StrictMath.exp((it - best) * 8.0 / (1.01 - best)) }
                    weights[i / 2] *= if (present[i]) 1.0 / mass else 0.0
                }
                assertTrue(weights.sumOf { 1.0 - it } > 48.0)
            }
        }
        assertTrue(rejected in 1..63)
    }

    @Test
    fun broadBlurTemplatesIdentifyEveryPooledGlyph() {
        val table = PetalKanaTables.BroadBlur
        for (light in listOf(false, true)) {
            val weights = if (light) table.light else table.dark
            fun at(glyph: Int, p: Int) = weights[glyph / 8 * 8 * 36 + p * 8 + glyph % 8]
            val expected = if (light) 0.1932135022770359 else -0.08506717349999725
            assertEquals(expected, at(12, 13), 1e-12)
            for (glyph in 0 until 16) {
                val pooled = DoubleArray(36)
                for (y in 0 until 12) for (x in 0 until 12) {
                    pooled[y / 2 * 6 + x / 2] += PetalKana.templateProbe(4, glyph, light, x, y) / 4.0
                }
                val scores = DoubleArray(16) { g -> pooled.indices.sumOf { pooled[it] * at(g, it) } }
                assertEquals(0.0, pooled.indices.sumOf { at(glyph, it) }, 1e-12)
                assertEquals(glyph, scores.indices.maxBy { scores[it] })
                assertTrue(table.confidence(scores, glyph, pooled.sumOf { it * it }) > 0.0)
            }
        }
    }

    @Test
    fun correctedScoresUseTheWiderBlurAndVerifiedNeighbours() {
        val table = PetalKanaTables.BroadBlur.Neighbours
        val index = 8 * 36 + 13 * 8 + 4 // Point 13, glyph 12 in the second block.
        assertEquals(-0.023755836280412, table.dark[index], 1e-12)
        assertEquals(0.227312848909399, table.light[index], 1e-12)
        assertEquals(-13.173213059812518, table.darkBias[5 * 16 + 12], 1e-12)
        assertEquals(1.524004569980471, table.lightBias[5 * 16 + 12], 1e-12)

        val band = PetalKanaReader.BroadBand()
        for (b in 0..1) {
            fun mask(i: Int) = band.mask(PetalLayout.KANA_DATA_TILES[b * PetalKana.KANA_DATA_TILES + i])
            band.prepare(b, ByteArray(PetalKana.KANA_POLARITY_WORD) { -1 })
            assertEquals(11, mask(0))
            assertEquals(if (b == 0) 11 else 15, mask(23))
            band.savedThrough = 77
            band.prepare(b, ByteArray(PetalKana.KANA_POLARITY_WORD))
            assertEquals(-1, band.savedThrough)
            assertEquals(1, mask(0)) // Fixed light pilot on the left.
            assertEquals(0, mask(1))
            assertEquals(2, mask(295)) // Both trailing data tiles stay light.
            assertEquals(3, mask(297))
        }
    }

    @Test
    fun broadBlurConfidenceUsesTheNormalizedLead() {
        val table = PetalKanaTables.BroadBlur
        val scores = DoubleArray(16)
        assertEquals(0.0, table.confidence(scores, 0, 0.0))
        scores[7] = 1.0
        scores[11] = 1.0
        assertEquals(0.0, table.confidence(scores, 7, 1.0))
        scores[11] += 1.0 / 64.0
        assertEquals(0.5, table.confidence(scores, 11, 1.0))
        assertEquals(0.5, table.confidence(DoubleArray(16) { scores[it] * 2 }, 11, 4.0))
        assertEquals(0.5, table.confidence(scores, 11, 4.0, corrected = true))
        assertEquals(0.0, table.confidence(scores, 11, 0.0, corrected = true))
    }

    @Test
    fun centreRetryCountsClippedBytesOnceAndIgnoresStaleLeads() {
        val reader = PetalKanaReader()
        val read = BooleanArray(PetalKana.KANA_DATA_TILES) { it >= 66 }
        val leads = DoubleArray(read.size) { if (read[it]) 0.0625 else Double.NaN }
        assertEquals(0.0625, reader.centreLead(read, leads))
        read[67] = false
        assertEquals(0.0, reader.centreLead(read, leads))
        read[67] = true
        leads.fill(0.059, 66)
        assertEquals(0.059, reader.centreLead(read, leads), 1e-12)
    }

    @Test
    fun sixPixelGlyphsRecoverBothVerifiedBandsAfterTheFullTileReadFails() {
        val encoder = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val counter = 25
        val source = PetalRenderer.render(encoder.cells(counter), PetalRenderOptions(768, 2))
        // At 60% of 480 px the glyph box is 6.47 px wide before tilt.
        val config = PetalCaptureConfig.modern().copy(
            width = 640, height = 480, fill = 0.6, rotationDeg = 95.0, tiltXDeg = 5.0, tiltYDeg = -7.0,
            blurSigma = 1.2, noise = 5.0, seed = 3,
        )
        val image = PetalCameraSimulator.capture(source, config)
        val frame = assertNotNull(PetalDecoder.decode(image).frame)
        val header = PetalLaneHeader(encoder.meta.tag, counter)
        val expected = encoder.laneData(counter)
        // The full grid misreads more bytes than the lower band's entire parity budget.
        val reading = assertNotNull(PetalKana.observeBand(image, frame, 1))
        val word = encoder.words(counter).kana(PetalKanaLane.K1)
        val errors = word.indices.count { i ->
            reading.tiles[2 * i]?.glyph != ((word[i].toInt() ushr 4) and 15) ||
                reading.tiles[2 * i + 1]?.glyph != (word[i].toInt() and 15)
        }
        assertTrue(errors > PetalKana.KANA_GLYPH_PARITY)

        val reader = PetalKanaReader()
        val results = arrayOfNulls<PetalKanaResult>(PetalKanaLane.ALL.size)
        val skip = BooleanArray(2)
        reader.read(image, frame, PetalLaneHeader(header.tag, counter - 1), skip, results)
        for (lane in PetalKanaLane.ALL) {
            val result = assertNotNull(results[lane.ordinal])
            assertEquals(header, result.header)
            assertContentEquals(expected.kana(lane), result.result.data)
        }
        reader.read(image, frame, PetalLaneHeader(header.tag xor 1, counter), skip, results)
        assertTrue(results.all { it == null })
    }

    @Test
    fun heavyBlurRecoversSixPixelGlyphsAboveAndBelowTheBroadReadThreshold() {
        val encoder = PetalStreamEncoder(ByteArray(900) { (it * 0x9E3779B1L ushr 11).toByte() }, 2)
        val reader = PetalKanaReader()
        val results = arrayOfNulls<PetalKanaResult>(PetalKanaLane.ALL.size)
        val base = PetalCaptureConfig.modern().copy(width = 640, height = 480, fill = 0.6, blurSigma = 1.6, noise = 5.0)
        // Trials 2 and 20 of the reference upright sweep. One reuses a previous
        // 6×6 read and the other must start with an empty cache on the same reader.
        val poses = listOf(
            38619 to base.copy(
                rotationDeg = 279.7647820119158, tiltXDeg = 6.518455763486234, tiltYDeg = 1.8633399569410418,
                shiftX = 0.023873657609675657, shiftY = 0.0009449231687756812, gradientDeg = 22.14283949718658, seed = 3,
            ),
            13765 to base.copy(
                rotationDeg = 93.553803630798, tiltXDeg = 0.35970941362275966, tiltYDeg = -0.8708414168191858,
                shiftX = -0.026537927207564743, shiftY = -0.023552083734210427, gradientDeg = 143.07949637551846, seed = 21,
            ),
        )
        for ((counter, config) in poses) {
            val source = PetalRenderer.render(encoder.cells(counter), PetalRenderOptions(768, 2))
            val image = PetalCameraSimulator.capture(source, PetalCameraSimulator.fitToFrame(config, 4.0))
            val frame = assertNotNull(PetalDecoder.decode(image).frame)
            val observation = assertNotNull(reader.observe(image, frame, 0))
            val lead = observation.tiles.filterNotNull().map { it.glyphLead }.average()
            assertTrue(lead >= 11.0 / 256 && lead < 1.0 / 16)
            assertEquals(counter == 38619, lead >= 3.0 / 64)
            val header = PetalLaneHeader(encoder.meta.tag, counter)
            val skip = booleanArrayOf(false, true)
            reader.read(image, frame, PetalLaneHeader(header.tag, counter - 1), skip, results)
            val result = assertNotNull(results[PetalKanaLane.K0.ordinal])
            assertEquals(header, result.header)
            assertContentEquals(encoder.laneData(counter).kana(PetalKanaLane.K0), result.result.data)
            reader.read(image, frame, PetalLaneHeader(header.tag xor 1, counter), skip, results)
            assertTrue(results.all { it == null })
        }
    }

    @Test
    fun pairedTilesSkipAFlatTileAndScoreTheUnmatchedLastTile() {
        val encoder = PetalStreamEncoder(PetalTestSupport.payload(3_000, 3), 2)
        val image = PetalTestSupport.renderLuma(encoder, 3, 448, 2)
        val frame = assertNotNull(PetalDecoder.decode(image).frame)
        val reader = PetalKanaReader()
        val clean = assertNotNull(reader.observe(image, frame, 0)).tiles
        assertTrue(clean.all { it != null && it.glyphLead > 0.0 })
        // Remove contrast from one tile far from the pilots. This changes
        // pairing for the rest of the band, leaving the last tile alone.
        val tile = assertNotNull(clean[75]).tile
        val half = PetalLayout.KANA_TILE / 2.0
        val centre = frame.pose.apply(PetalLayout.TILE_X[tile] + half, PetalLayout.TILE_Y[tile] + half)
        val pixels = image.pixels.copyOf()
        for (dy in -8..8) {
            val start = (centre[1].toInt() + dy) * image.width + centre[0].toInt() - 8
            pixels.fill(100, start, start + 17)
        }
        val flat = assertNotNull(PetalLuma.fromRaw(image.width, image.height, pixels))
        val changed = assertNotNull(reader.observe(flat, frame, 0)).tiles
        assertEquals(0.0, assertNotNull(changed[75]).glyphLead)
        assertEquals(297, changed.count { it != null && it.glyphLead > 0.0 })
        for (i in clean.indices) {
            val expected = assertNotNull(clean[i])
            // The patch can also touch the edge of an adjacent tile.
            val dx = PetalLayout.TILE_COLUMN[tile] - PetalLayout.TILE_COLUMN[expected.tile]
            val dy = PetalLayout.TILE_ROW[tile] - PetalLayout.TILE_ROW[expected.tile]
            if (dx in -1..1 && dy in -1..1) continue
            val actual = assertNotNull(changed[i])
            assertEquals(expected.glyph, actual.glyph)
            assertEquals(expected.glyphLead.toBits(), actual.glyphLead.toBits(), "data tile $i")
        }
    }

    @Test
    fun sharedPilotSamplesPreserveTheIndependentBlurFits() {
        // The two bands select different blurs. Check the original independent searches'
        // confidence values at opposite edges, then switch back on the same reader.
        val encoder = PetalStreamEncoder(PetalTestSupport.payload(3_000, 3), 2)
        val image = PetalTestSupport.renderLuma(encoder, 3, 448, 2)
        val frame = assertNotNull(PetalDecoder.decode(image).frame)
        val reader = PetalKanaReader()
        for (band in intArrayOf(0, 1, 0)) {
            val reading = assertNotNull(reader.observe(image, frame, band))
            assertEquals(if (band == 0) 1.0 else 1.6, reading.blur)
            assertEquals(if (band == 0) 8 else 7, reading.pilots)
            val first = assertNotNull(reading.tiles.first())
            val last = assertNotNull(reading.tiles.last())
            assertEquals(if (band == 0) 0.8342696396711171 else 2.060917520858152, first.lightMargin, 1e-12)
            assertEquals(if (band == 0) 0.2829870531766412 else 0.30403336295517747, last.glyphLead, 1e-12)
        }
    }

    @Test
    fun laneSizesAndIdsAreConsistent() {
        assertEquals(149, PetalKana.KANA_GLYPH_WORD)
        assertEquals(37, PetalKana.KANA_POLARITY_WORD)
        assertEquals(PetalLayout.KANA_TILE_COUNT, PetalLayout.kanaTiles().size)
        assertEquals(PetalKana.KANA_DATA_TILES, PetalLayout.kanaDataTiles(0).size)
        val ids = HashSet<Long>()
        for (frame in intArrayOf(0, 1, 65_535)) {
            for (lane in PetalKanaLane.ALL) {
                for (k in 0 until lane.atoms) assertTrue(ids.add(PetalTestSupport.u32(PetalKana.kanaFirstId(frame, lane) + k)))
            }
        }
        // above every turn atom id and below the u32 limit
        assertTrue(
            PetalTestSupport.u32(PetalKana.kanaFirstId(0, PetalKanaLane.K0)) >=
                PetalTestSupport.u32(PetalTurns.turnFirstId(65_535, 3)) + 4,
        )
        assertTrue(PetalTestSupport.u32(PetalKana.kanaFirstId(65_535, PetalKanaLane.P1)) < 0xFFFF_FFFFL - 16)
        assertEquals(listOf("P0", "K0", "P1", "K1"), PetalKanaLane.ALL.map { it.name })
        assertEquals(listOf(0x10, 0x11, 0x12, 0x13), PetalKanaLane.ALL.map { it.code })
    }

    @Test
    fun whiteningIsBalancedAndDistinctPerLane() {
        val all = PetalKanaLane.ALL.map { it.whitening() }
        for ((lane, whitening) in PetalKanaLane.ALL.zip(all)) {
            val ones = whitening.sumOf { Integer.bitCount(it.toInt() and 0xFF) }
            val bits = whitening.size * 8
            assertTrue(ones > bits * 35 / 100 && ones < bits * 65 / 100, "$lane")
        }
        assertFalse(all[1].copyOf(37).contentEquals(all[0]))
        assertFalse(all[1].contentEquals(all[3]))
    }

    @Test
    fun symbolsRoundtripThroughCodewords() {
        val header = PetalLaneHeader(0x5A, 77)
        val words = ArrayList<ByteArray>()
        val atoms = ArrayList<ByteArray>()
        for (lane in PetalKanaLane.ALL) {
            val laneAtoms = if (lane.isGlyph) {
                ByteArray(112) { (((it * 7) and 0xFF) xor lane.band).toByte() }
            } else {
                ByteArray(16) { (it xor lane.band).toByte() }
            }
            atoms += laneAtoms
            words += PetalKana.encodeKanaLane(lane, PetalKana.kanaData(header, lane, laneAtoms))
        }
        val base = PetalFrameCells.of(BooleanArray(PetalLayout.TOTAL_SLOTS), BooleanArray(PetalLayout.FIELD_CELLS))
        val cells = base.withKana(words)
        for (band in 0 until PetalLayout.KANA_BANDS) {
            val polarity = PetalKanaLane.of(band, false)
            val glyph = PetalKanaLane.of(band, true)
            assertContentEquals(words[polarity.ordinal], cells.kanaPolarityWord(band))
            assertContentEquals(words[glyph.ordinal], cells.kanaGlyphWord(band))
            val data = PetalKana.decodeKanaLaneCounted(glyph, words[glyph.ordinal]).data
            val packet = assertNotNull(PetalKana.kanaPacket(header, glyph, data), "check matches")
            assertEquals(PetalKana.kanaFirstId(77, glyph), packet.firstId)
            assertContentEquals(atoms[glyph.ordinal], packet.atoms().reduce { a, b -> a + b })
            // the check refuses another frame, band or kind
            assertNull(PetalKana.kanaPacket(PetalLaneHeader(0x5A, 78), glyph, data))
            assertNull(PetalKana.kanaPacket(header, PetalKanaLane.of(1 - band, true), data))
            val polarityData = PetalKana.decodeKanaLaneCounted(polarity, words[polarity.ordinal]).data
            assertContentEquals(atoms[polarity.ordinal], assertNotNull(PetalKana.kanaPacket(header, polarity, polarityData)).atom(0))
        }
        // pilots keep their symbols; the data tiles beyond the polarity codeword are light
        for ((index, tile) in PetalLayout.kanaTiles().withIndex()) {
            if (!tile.isPilot) continue
            assertEquals(PetalLayout.kanaPilotGlyph(tile.pilot), cells.kanaGlyph(index))
            assertEquals(PetalLayout.isKanaPilotLight(tile.pilot), cells.isKanaLight(index))
        }
        for (band in 0 until PetalLayout.KANA_BANDS) {
            val data = PetalLayout.kanaDataTiles(band)
            assertTrue(cells.isKanaLight(data[296]) && cells.isKanaLight(data[297]))
        }
        assertEquals(cells, PetalFrameCells.of(cells.dots(), cells.petals(), cells.turns(), cells.kanaGlyphs(), cells.kanaLight()))
    }

    @Test
    fun templatesAreUnitAndTellGlyphsApart() {
        val points = PetalKana.KANA_GRID * PetalKana.KANA_GRID
        for (blur in PetalKana.KANA_BLURS.indices) {
            for (glyph in 0 until PetalGlyphs.GLYPH_COUNT) {
                for (light in listOf(true, false)) {
                    var norm = 0.0
                    for (p in 0 until points) {
                        val value = PetalKana.templateProbe(blur, glyph, light, p % PetalKana.KANA_GRID, p / PetalKana.KANA_GRID)
                        norm += value * value
                    }
                    assertEquals(1.0, norm, 1e-9, "blur $blur glyph $glyph light $light")
                }
            }
        }
        // at the sharpest blur no two light templates correlate above 0.8
        for (a in 0 until PetalGlyphs.GLYPH_COUNT) {
            for (b in a + 1 until PetalGlyphs.GLYPH_COUNT) {
                var dot = 0.0
                for (p in 0 until points) {
                    val i = p % PetalKana.KANA_GRID
                    val j = p / PetalKana.KANA_GRID
                    dot += PetalKana.templateProbe(0, a, true, i, j) * PetalKana.templateProbe(0, b, true, i, j)
                }
                assertTrue(dot < 0.8, "glyphs $a and $b: $dot")
            }
        }
    }

    @Test
    fun theCardHolds306TilesPerBandAndEightPilotsEach() {
        assertEquals(322.0, PetalLayout.KANA_BAND_HEIGHT)
        assertEquals(1668.0, PetalLayout.CARD_HEIGHT)
        val tiles = PetalLayout.kanaTiles()
        for (band in 0 until PetalLayout.KANA_BANDS) {
            val inBand = tiles.filter { it.band == band }
            assertEquals(306, inBand.size, "band $band")
            assertEquals(PetalLayout.KANA_PILOTS, inBand.count { it.isPilot })
            assertEquals(306 - PetalLayout.KANA_PILOTS, PetalLayout.kanaDataTiles(band).size)
            for ((pilot, tile) in PetalLayout.kanaPilotTiles(band).withIndex()) assertEquals(pilot, tiles[tile].pilot)
        }
        // the bands mirror each other about the square's middle
        for (tile in tiles.filter { it.band == 0 }) {
            val mirror = assertNotNull(
                tiles.firstOrNull { it.band == 1 && it.column == tile.column && it.row == PetalLayout.KANA_ROWS - 1 - tile.row },
                "mirrored tile",
            )
            assertEquals(0.0, mirror.y + PetalLayout.KANA_TILE - PetalLayout.CANVAS + tile.y, 1e-9)
            assertEquals(tile.pilot, mirror.pilot)
        }
        // every tile centre maps back to its tile, and the square holds none
        val out = DoubleArray(3)
        for ((index, tile) in tiles.withIndex()) {
            assertTrue(PetalLayout.kanaTileAt(tile.centerX, tile.centerY, out))
            assertEquals(index, out[0].toInt())
        }
        assertFalse(PetalLayout.kanaTileAt(512.0, 512.0, out))
    }

    @Test
    fun everyGlyphHasInkInsideTheDesignGridAndStaysDistinct() {
        fun coverage(glyph: Int): DoubleArray {
            val cell = PetalGlyphs.GLYPH_GRID / 8.0
            return DoubleArray(64) { i ->
                val u = (i % 8).toDouble()
                val v = (i / 8).toDouble()
                var inked = 0
                for (sy in 0 until 8) {
                    for (sx in 0 until 8) {
                        val x = (u + (sx + 0.5) / 8.0) * cell
                        val y = (v + (sy + 0.5) / 8.0) * cell
                        if (PetalGlyphs.isInked(glyph, x, y)) inked += 1
                    }
                }
                inked / 64.0
            }
        }
        for (glyph in 0 until PetalGlyphs.GLYPH_COUNT) {
            assertTrue(coverage(glyph).sum() > 6.0, "glyph $glyph")
            for (stroke in PetalGlyphs.strokes(glyph)) for (value in stroke) assertTrue(value in 2.0..30.0)
        }
        fun feature(glyph: Int): DoubleArray {
            val values = coverage(glyph)
            val mean = values.average()
            val centred = values.map { it - mean }
            val norm = Math.sqrt(centred.sumOf { it * it })
            return centred.map { it / norm }.toDoubleArray()
        }
        for (a in 0 until PetalGlyphs.GLYPH_COUNT) {
            for (b in a + 1 until PetalGlyphs.GLYPH_COUNT) {
                val dot = feature(a).zip(feature(b)).sumOf { (x, y) -> x * y }
                assertTrue(1.0 - dot > 0.2, "glyphs $a and $b: ${1.0 - dot}")
            }
        }
    }

    @Test
    fun everyGlyphStrokeLiesInsideItsRoundedTile() {
        // what lets a native canvas stroke the glyphs without clipping them to the tile
        val inset = (PetalLayout.KANA_TILE - PetalLayout.KANA_GLYPH_BOX) / 2.0
        val scale = PetalGlyphs.GLYPH_GRID / PetalLayout.KANA_GLYPH_BOX
        for (glyph in 0 until PetalGlyphs.GLYPH_COUNT) {
            var u = -1.0
            while (u <= 26.0) {
                var v = -1.0
                while (v <= 26.0) {
                    if (PetalGlyphs.isInked(glyph, (u - inset) * scale, (v - inset) * scale)) {
                        assertTrue(PetalLayout.kanaInside(u, v), "glyph $glyph inked outside its tile at ($u, $v)")
                    }
                    v += 0.05
                }
                u += 0.05
            }
        }
        assertEquals(PetalGlyphs.STROKE_WIDTH * PetalLayout.KANA_GLYPH_BOX / PetalGlyphs.GLYPH_GRID, PetalDrawList.KANA_STROKE_WIDTH)
        assertEquals(inset + 22.0 / scale, PetalDrawList.kanaGlyphStrokes(0)[0][0])
    }
}
