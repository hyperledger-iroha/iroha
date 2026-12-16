package org.hyperledger.iroha.sdk.offline.petal

import kotlin.math.abs

/**
 * Resolve ambiguous glyphs by solving for byte changes in the binary image of
 * the Reed–Solomon parity checks. A reader reuses this workspace across bands.
 */
internal class PetalKanaResolver {
    private companion object {
        const val TILES = PetalKana.KANA_DATA_TILES
        const val WORD = PetalKana.KANA_GLYPH_WORD
        const val GLYPHS = PetalGlyphs.GLYPH_COUNT
        const val GAP_LIMIT = 6144
        const val PENALTY_LIMIT = 65536
        const val VARIABLES = 230
        const val EXTRA_BITS = 9
        const val MAX_MOVES = VARIABLES + (1 shl EXTRA_BITS)
        const val MAX_JOINS = 32
        const val EXTRA_BATCH = 32
        const val DIRECT_BUCKETS = 1024
        const val PARTS = 4
        const val BUCKETS = 16384
        const val FILTER_BITS = 6 // 64 membership bits per bucket
        const val TRIPLE_PREFIX = 320
        const val THIRD_LIMIT = 384

        // The regular prefix pairs fit 192 rows with 128 slots per row.
        const val PAIR_SHIFT = 7
        const val PAIR_WIDTH = 1 shl PAIR_SHIFT
        const val PAIR_ROWS = 192
        const val WIDE_ROWS = 160
        const val SPATIAL_ROWS = 256

        val NO_ERASURES = IntArray(0)

        // The 67 linear subspaces of a four-bit nibble. Index by the current
        // space and a candidate delta. Zero means the delta is dependent.
        const val SUBSPACES = 67
        val EXTEND = IntArray(SUBSPACES * GLYPHS).also { table ->
            val spaces = IntArray(SUBSPACES)
            spaces[0] = 1
            var count = 1
            for (space in spaces.indices) {
                check(space < count)
                val bits = spaces[space]
                for (delta in 1 until GLYPHS) {
                    if (bits and (1 shl delta) != 0) continue
                    var added = bits
                    for (x in 0 until GLYPHS) {
                        if (bits and (1 shl x) != 0) added = added or (1 shl (x xor delta))
                    }
                    var next = spaces.indexOf(added)
                    if (next < 0) {
                        next = count++
                        spaces[next] = added
                    }
                    table[space * GLYPHS + delta] = next * GLYPHS
                }
            }
        }

        // The first 32 syndrome bytes fit four longs. A change of bit b at
        // position i contributes α^((148-i)j+b) to root j. The 33rd root
        // remains outside the solve and is required for acceptance.
        // Each pair of bits selects zero, either column, or their XOR.
        // This costs 38,144 extra shared bytes and avoids walking the set
        // bits of every move. One nibble needs exactly two lookups.
        val COLUMNS = LongArray(WORD * 16 * PARTS).also { columns ->
            val exp = PetalGf256.EXP
            for (i in 0 until WORD) for (j in 0 until 32) {
                val power = ((WORD - 1 - i) * j) % 255
                val shift = (j and 7) * 8
                for (pair in 0 until 4) {
                    val at = (i * 16 + 4 * pair) * PARTS + j / 8
                    val a = exp[power + 2 * pair].toLong() shl shift
                    val b = exp[power + 2 * pair + 1].toLong() shl shift
                    columns[at + PARTS] = columns[at + PARTS] or a
                    columns[at + 2 * PARTS] = columns[at + 2 * PARTS] or b
                    columns[at + 3 * PARTS] = columns[at + 3 * PARTS] or (a xor b)
                }
            }
        }
    }

    private class PairIndex {
        val present = LongArray(BUCKETS)
        val triples = IntArray(MAX_JOINS)
        val quads = IntArray(3 * MAX_JOINS)
        // Slots 1 .. TRIPLE_PREFIX store singles. Pair slots are offset
        // by that prefix so collisions share the same linked list.
        val links = ShortArray(TRIPLE_PREFIX + (PAIR_ROWS shl PAIR_SHIFT))
    }

    // Gap lists stay live while probing single and double changes.
    // Their hash table and links fit in the unused tail of heads. Only
    // the later triple/quadruple search uses the entire array.
    private val heads = IntArray(BUCKETS)
    private var nextGap = 0
    // Delta zero is never a move. That slot can carry each visible tile's
    // winner and clipped lead into the next correction without another scan.
    private val next = IntArray(TILES * GLYPHS)
    private val keys = IntArray(MAX_MOVES - VARIABLES)
    private val residuals = IntArray(MAX_MOVES - VARIABLES)
    private var pairIndex: PairIndex? = null
    private val span = IntArray(TILES)
    private val moves = IntArray(MAX_MOVES)
    private val hard = ByteArray(WORD)
    private val word = ByteArray(WORD)
    private val check = ByteArray(WORD)

    private val occupied = LongArray(PARTS)
    private val rows = LongArray(PARTS * 64 * PARTS)
    private val pivot = IntArray(VARIABLES)
    private val history = LongArray(VARIABLES * PARTS)
    private val target = LongArray(PARTS)
    private val vector = LongArray(PARTS)

    private val saved = ByteArray(WORD)
    private var changed = -1
    private val recalibrated = IntArray(TILES * GLYPHS)
    private val darkField = ScoreField(false)
    private val lightField = ScoreField(true)
    private var neighbourBias: NeighbourBias? = null

    /**
     * Prefer the first low-penalty solution. Keep the earliest costly match
     * if later rankings do no better. Only the selected word is verified.
     */
    fun resolve(
        lane: PetalKanaLane,
        header: PetalLaneHeader,
        scores: IntArray,
        read: BooleanArray,
        light: BooleanArray,
        cache: PetalKanaReader.BroadBand,
    ): PetalKanaResult? {
        require(lane.isGlyph && read.size == TILES && light.size == TILES && scores.size == TILES * GLYPHS)
        changed = -1
        val mask = lane.whiteningBytes
        passes@ for (pass in 0..3) {
            if (pass == 1) recalibrate(scores, read, light)
            if (pass == 2) adjust(lane.band, read, light)
            val pattern = if (pass == 3) {
                val bias = neighbourBias ?: NeighbourBias().also { neighbourBias = it }
                bias.apply(recalibrated, read, light, lane.band, cache, next)
                bias.pattern
            } else null
            val input = if (pass == 0) scores else recalibrated
            val variables = rankMoves(input, read, light, pass, pattern)
            occupied.fill(0)
            readyBlocks = 0
            for (i in 0 until variables) {
                loadMove(i)
                reduce(vector)
                if (!insert(i)) break@passes // dependent basis
            }
            // Work in transmitted glyph order for ranking and penalties.
            // The binary parity target alone needs the unwhitened bytes.
            target.fill(0)
            for (j in 0 until WORD) {
                addColumns(target, j, (hard[j].toInt() xor mask[j].toInt()) and 255)
            }
            reduce(target)
            if (match(variables, input, read, pass)) break
        }
        if (changed < 0) return null
        for (i in 0 until WORD) word[i] = (saved[i].toInt() xor mask[i].toInt()).toByte()
        if (lane.codec.decodeInPlace(word, NO_ERASURES, 0) != 0) return null
        if (!PetalKana.checkMatches(header, lane, word, check)) return null
        return PetalKanaResult(PetalLaneResult(word.copyOf(lane.dataLength), changed, 0), header)
    }

    /**
     * Reuse the optical predictions with the second set of glyph weights.
     * Two signed 32-bit sums share one Long multiply. The generated bounds
     * leave room for rounding and the intercept in each field. Adding 2³¹
     * cancels the low sum's sign extension before the high arithmetic shift.
     */
    private object Recalibration {
        val dark = packed(PetalOpticalWeights.RECALIBRATED_DARK)
        val light = packed(PetalOpticalWeights.RECALIBRATED_LIGHT)

        private fun packed(weights: IntArray): LongArray = LongArray((GLYPHS + 1) * 8) { i ->
            val lo = weights[i * 2].toLong()
            val hi = weights[i * 2 + 1].toLong()
            if (i < GLYPHS * 8) {
                lo + (hi shl 32)
            } else {
                // Fold in the last row's intercept and half-unit rounding bias.
                (lo * 256 + 128) + ((hi * 256 + 128) shl 32)
            }
        }
    }

    /**
     * Estimate the residual bias across one tile polarity. Each centred
     * regression uses its own variance. The final response is the gap
     * between the two best glyphs, used for local confidence scaling.
     */
    private class ScoreField(private val light: Boolean) {
        private var count = 0L
        private val axes = LongArray(5)
        private val sum = LongArray(5)
        private val squares = LongArray(5)
        private val total = LongArray(GLYPHS + 1)
        private val cross = Array(5) { LongArray(GLYPHS + 1) }

        fun clear() {
            count = 0
            sum.fill(0)
            squares.fill(0)
            total.fill(0)
            for (row in cross) row.fill(0)
        }

        private fun locate(tile: Int) {
            val x = PetalLayout.TILE_COLUMN[tile].toLong() - 17
            val y = 2L * PetalLayout.TILE_ROW[tile] - 9
            axes[0] = x
            axes[1] = y
            axes[2] = x * y
            axes[3] = x * x
            axes[4] = y * y
        }

        fun add(tile: Int, scores: IntArray, at: Int, peak: Int) {
            locate(tile)
            count++
            for (k in axes.indices) {
                sum[k] += axes[k]
                squares[k] += axes[k] * axes[k]
            }
            val best = peak and 15
            val expected = if (light) PetalOpticalWeights.EXPECTED_LIGHT else PetalOpticalWeights.EXPECTED_DARK
            for (j in 0..GLYPHS) {
                val value = if (j == GLYPHS) {
                    (peak ushr 4).toLong()
                } else {
                    (scores[at + j] - expected[best * GLYPHS + j]).coerceIn(-32768, 32767).toLong()
                }
                total[j] += value
                cross[0][j] += axes[0] * value
                cross[1][j] += axes[1] * value
                cross[2][j] += axes[2] * value
                cross[3][j] += axes[3] * value
                cross[4][j] += axes[4] * value
            }
        }

        fun fit() {
            if (count == 0L) return
            for (k in axes.indices) {
                val variance = count * squares[k] - sum[k] * sum[k]
                val slopes = cross[k]
                for (j in slopes.indices) {
                    val covariance = count * slopes[j] - sum[k] * total[j]
                    slopes[j] = if (variance == 0L) 0L else 256 * covariance / variance
                }
            }
            // Keep the original gap sum as the confidence denominator.
            for (j in 0 until GLYPHS) {
                var intercept = 256 * total[j]
                for (k in axes.indices) intercept -= sum[k] * cross[k][j]
                total[j] = intercept / count
            }
        }

        fun apply(tile: Int, scores: IntArray, at: Int) {
            locate(tile)
            val gradient = (count * axes[0] - sum[0]) * cross[0][GLYPHS] +
                (count * axes[1] - sum[1]) * cross[1][GLYPHS]
            val gain = (256 + gradient / maxOf(1L, total[GLYPHS])).coerceIn(128, 384)
            val scale = if (light) (gain * 9 + 4) / 8 else gain
            for (j in 0 until GLYPHS) {
                val bias = total[j] + axes[0] * cross[0][j] + axes[1] * cross[1][j] +
                    axes[2] * cross[2][j] + axes[3] * cross[3][j] + axes[4] * cross[4][j]
                val value = scores[at + j] - ((bias + 128) shr 8).coerceIn(-32768, 32767)
                scores[at + j] = ((value * scale + 128) shr 8).toInt()
            }
        }
    }

    private fun adjust(band: Int, read: BooleanArray, light: BooleanArray) {
        val tiles = PetalLayout.KANA_DATA_TILES
        val base = band * TILES
        darkField.clear()
        lightField.clear()
        for (i in 0 until TILES) {
            if (!read[i]) continue
            val field = if (light[i]) lightField else darkField
            field.add(tiles[base + i], recalibrated, i * GLYPHS, next[i * GLYPHS])
        }
        darkField.fit()
        lightField.fit()
        for (i in 0 until TILES) {
            if (!read[i]) continue
            val field = if (light[i]) lightField else darkField
            field.apply(tiles[base + i], recalibrated, i * GLYPHS)
        }
    }

    /**
     * After spatial correction, estimate the residual for each neighbour
     * direction and for agreement with the centre polarity. Aggregate once
     * per (centre, mask) combination, then reuse its bias on every such tile.
     */
    private class NeighbourBias {
        val pattern = IntArray(TILES)
        private val counts = IntArray(32)
        private val errors = Array(32) { IntArray(GLYPHS) }
        private val means = Array(17) { IntArray(GLYPHS) }
        private val sizes = IntArray(17)

        fun apply(
            scores: IntArray,
            read: BooleanArray,
            light: BooleanArray,
            band: Int,
            cache: PetalKanaReader.BroadBand,
            peaks: IntArray,
        ) {
            counts.fill(0)
            for (row in errors) row.fill(0)
            for (i in 0 until TILES) {
                if (!read[i]) continue
                val tile = PetalLayout.KANA_DATA_TILES[band * TILES + i]
                val key = cache.mask(tile) + if (light[i]) 16 else 0
                pattern[i] = key
                counts[key]++
                val at = i * GLYPHS
                val best = peaks[at]
                val expected = if (light[i]) PetalOpticalWeights.EXPECTED_LIGHT else PetalOpticalWeights.EXPECTED_DARK
                val row = errors[key]
                for (j in 0 until GLYPHS) {
                    val residual = scores[at + j] - expected[best * GLYPHS + j]
                    row[j] += residual.coerceIn(-3072, 3072)
                }
            }

            // Groups 0..7 are the four raw bit pairs, 8..15 the four
            // agreement pairs, and 16 the global mean over both polarities.
            sizes.fill(0)
            for (row in means) row.fill(0)
            for (key in counts.indices) {
                val count = counts[key]
                if (count == 0) continue
                val row = errors[key]
                for (bit in 0..8) {
                    val group = if (bit == 8) 16 else group(key, bit)
                    sizes[group] += count
                    val sum = means[group]
                    for (j in 0 until GLYPHS) sum[j] += row[j]
                }
            }
            // At most 298 × 3072 × 256 fits in a signed 32-bit accumulator.
            for (group in sizes.indices) {
                val count = sizes[group]
                if (count == 0) continue
                val sum = means[group]
                for (j in 0 until GLYPHS) sum[j] = 256 * sum[j] / count
            }

            // Reuse the pattern sums for the fitted correction in score units.
            for (key in counts.indices) {
                if (counts[key] == 0) continue
                val row = errors[key]
                row.fill(0)
                for (bit in 0..7) {
                    val response = means[group(key, bit)]
                    val weight = if (bit < 4) 3 else 6
                    for (j in 0 until GLYPHS) row[j] += weight * (response[j] - means[16][j])
                }
                for (j in 0 until GLYPHS) row[j] = (row[j] + 512) shr 10
            }
            for (i in 0 until TILES) {
                if (!read[i]) continue
                val row = errors[pattern[i]]
                val at = i * GLYPHS
                for (j in 0 until GLYPHS) scores[at + j] -= row[j]
            }
        }

        private fun group(key: Int, bit: Int): Int {
            // Light neighbours agree with a light centre. Invert the
            // four neighbour bits for agreement with a dark centre.
            val mask = if (bit < 4 || key >= 16) key else key.inv()
            return 2 * bit + ((mask ushr (bit and 3)) and 1)
        }
    }

    private fun recalibrate(scores: IntArray, read: BooleanArray, light: BooleanArray) {
        val out = recalibrated
        for (i in 0 until TILES) {
            val at = i * GLYPHS
            if (!read[i]) {
                out.fill(0, at, at + GLYPHS)
                continue
            }
            val weights = if (light[i]) Recalibration.light else Recalibration.dark
            val base = GLYPHS * 8
            var a = weights[base]
            var b = weights[base + 1]
            var c = weights[base + 2]
            var d = weights[base + 3]
            var e = weights[base + 4]
            var f = weights[base + 5]
            var g = weights[base + 6]
            var h = weights[base + 7]
            for (j in 0 until GLYPHS) {
                val value = scores[at + j].toLong()
                val k = 8 * j
                a += value * weights[k]
                b += value * weights[k + 1]
                c += value * weights[k + 2]
                d += value * weights[k + 3]
                e += value * weights[k + 4]
                f += value * weights[k + 5]
                g += value * weights[k + 6]
                h += value * weights[k + 7]
            }
            out[at] = a.toInt() shr 8
            out[at + 1] = ((a + 0x80000000L) shr 40).toInt()
            out[at + 2] = b.toInt() shr 8
            out[at + 3] = ((b + 0x80000000L) shr 40).toInt()
            out[at + 4] = c.toInt() shr 8
            out[at + 5] = ((c + 0x80000000L) shr 40).toInt()
            out[at + 6] = d.toInt() shr 8
            out[at + 7] = ((d + 0x80000000L) shr 40).toInt()
            out[at + 8] = e.toInt() shr 8
            out[at + 9] = ((e + 0x80000000L) shr 40).toInt()
            out[at + 10] = f.toInt() shr 8
            out[at + 11] = ((f + 0x80000000L) shr 40).toInt()
            out[at + 12] = g.toInt() shr 8
            out[at + 13] = ((g + 0x80000000L) shr 40).toInt()
            out[at + 14] = h.toInt() shr 8
            out[at + 15] = ((h + 0x80000000L) shr 40).toInt()
        }
    }

    /**
     * The spatial ranking alone uses evidence from other pairs of glyphs
     * separated by the same XOR. Prefer the strongest support in either
     * direction, breaking equal magnitudes by the lower glyph index.
     * The adjustment cannot change eligibility, the hard decision, or the
     * scores used to judge an exact match.
     */
    private fun spatialGap(scores: IntArray, at: Int, best: Int, glyph: Int, gap: Int): Int {
        val delta = best xor glyph
        val value = scores[at + glyph]
        val top = scores[at + best]
        var gain = 0
        for (k in 0 until GLYPHS) {
            val high = scores[at + k]
            val distance = value - scores[at + (k xor delta)]
            // For a positive gap the glyph itself pairs with the winner
            // and fails the distance check. The winner gives zero support.
            if ((distance or (high - value)) < 0) continue
            val support = minOf(320, top - high) - minOf(320, distance)
            if (abs(support) > abs(gain)) gain = support
        }
        return (gap - gain / 4).coerceIn(1, GAP_LIMIT - 1)
    }

    /**
     * Build only the leading basis. Keep the remaining alternatives in
     * gap order until needed. Slot numbers encode the XOR directly, while
     * reverse insertion keeps tile and glyph indices ascending at ties.
     */
    private fun rankMoves(
        scores: IntArray,
        read: BooleanArray,
        light: BooleanArray,
        pass: Int,
        pattern: IntArray?,
    ): Int {
        heads.fill(-1, 0, GAP_LIMIT)
        hard.fill(0)
        for (i in TILES - 1 downTo 0) {
            val at = i * GLYPHS
            var best = 0
            val visible = read[i]
            var high = scores[at]
            var scale = 64
            if (visible) {
                var runner = Int.MIN_VALUE
                for (g in 1 until GLYPHS) {
                    val score = scores[at + g]
                    if (score > high) {
                        runner = high
                        best = g
                        high = score
                    } else {
                        runner = maxOf(runner, score)
                    }
                }
                if (pass == 1) next[at] = (minOf(2048, high - runner) shl 4) or best
                if (pass == 2) next[at] = best
                // Rank ambiguous optical changes by verified polarity. In
                // the last pass a weak, broad peak in a uniform neighbourhood
                // also merits earlier consideration. Pattern bits encode the
                // centre above the four neighbour signs, including pilots.
                if (pass == 0 && high - runner in 1..1023) {
                    scale = if (light[i]) 61 else 67
                } else if (pattern != null && high < 6144) {
                    val signs = pattern[i]
                    if (high < 4096 && (signs == 0 || signs == 31)) {
                        var positive = 0
                        for (g in 0 until GLYPHS) if (scores[at + g] > 0) positive++
                        if (positive >= 12) scale = 40
                    }
                    // With light neighbours on both sides, check for a close
                    // second and third behind an isolated winner. Count the
                    // winner too and keep the uniform-region rule first.
                    if (scale == 64 && signs and 3 == 3 && high - runner in 1024 until 1536) {
                        var close = 0
                        for (g in 0 until GLYPHS) {
                            if (scores[at + g] <= runner - 32) continue
                            close++
                            if (close == 3) {
                                scale = 48
                                break
                            }
                        }
                    }
                }
            }
            val shift = if (i and 1 == 0) 4 else 0
            hard[i / 2] = (hard[i / 2].toInt() or (best shl shift)).toByte()
            for (g in GLYPHS - 1 downTo 0) {
                if (g == best) continue
                val gap = if (visible) high - scores[at + g] else 0
                if (gap !in 0 until GAP_LIMIT) continue
                // Only the bucket key changes. Eligibility and final costs
                // use the original gaps. Fixed-point rounding preserves ties at zero.
                val key = if (pass == 2 && gap > 0) {
                    spatialGap(scores, at, best, g, gap)
                } else {
                    minOf(GAP_LIMIT - 1, (gap * scale + 32) ushr 6)
                }
                val slot = at + (best xor g)
                next[slot] = heads[key]
                heads[key] = slot
            }
        }
        // Start with only the zero delta reachable. Each accepted move
        // doubles that space, limiting each tile to four alternatives.
        span.fill(0)
        nextGap = 0
        return collectMoves(0, VARIABLES)
    }

    /** Resume at the next unvisited glyph, even within a tied bucket. */
    private fun collectMoves(start: Int, limit: Int): Int {
        var count = start
        for (gap in nextGap until GAP_LIMIT) {
            var index = heads[gap]
            while (index >= 0) {
                val i = index / GLYPHS
                val delta = index and 15
                index = next[index]
                val shift = if (i and 1 == 0) 4 else 0
                val extended = EXTEND[span[i] + delta]
                if (extended == 0) continue
                span[i] = extended
                // Tiles are high nibble first, syndrome columns low
                // bits first. Pack two 12-bit indices and the byte delta.
                // Both indices begin with the eight-bit byte position.
                val base = (i xor 1) * 8
                val a = base + (delta and 3)
                val b = base + 4 + (delta ushr 2)
                moves[count++] = (b shl 20) or (a shl 8) or (delta shl shift)
                if (count == limit) {
                    heads[gap] = index
                    nextGap = gap
                    return count
                }
            }
        }
        return count
    }

    private fun applyMove(i: Int) {
        val pos = moves[i] ushr 24
        word[pos] = (word[pos].toInt() xor moves[i]).toByte()
    }

    private fun loadMove(i: Int) {
        val move = moves[i]
        val a = ((move ushr 8) and 0xfff) * PARTS
        val b = (move ushr 20) * PARTS
        for (k in 0 until PARTS) vector[k] = COLUMNS[a + k] xor COLUMNS[b + k]
    }

    private fun addColumns(out: LongArray, pos: Int, value: Int) {
        val base = pos * 16
        val a = (base + (value and 3)) * PARTS
        val b = (base + 4 + ((value ushr 2) and 3)) * PARTS
        val c = (base + 8 + ((value ushr 4) and 3)) * PARTS
        val d = (base + 12 + (value ushr 6)) * PARTS
        for (k in 0 until PARTS) {
            out[k] = out[k] xor COLUMNS[a + k] xor COLUMNS[b + k] xor COLUMNS[c + k] xor COLUMNS[d + k]
        }
    }

    // A complete group of four consecutive pivots never changes again in
    // this ranking. Tabulate their combined XOR for every incoming nibble.
    // At most 57 groups occupy 29,184 bytes. Entry zero is always zero.
    private val blocks = LongArray((VARIABLES / 4) * 16 * PARTS)
    private var readyBlocks = 0

    private fun extendBlocks() {
        while (readyBlocks < VARIABLES / 4) {
            val first = readyBlocks * 4
            val part = first / 64
            if ((occupied[part] ushr first) and 15L != 15L) break
            val base = readyBlocks * 16 * PARTS
            // Each pivot row excludes its pivot and changes only higher
            // bits. Build those combinations first. Applying a lower row
            // then selects the already known combination for the rest.
            for (bit in 3 downTo 0) {
                val row = (first + bit) * PARTS
                val delta = (rows[row + part] ushr first).toInt() and 15
                val flag = 1 shl bit
                for (high in 0 until 16 step (2 * flag)) {
                    val at = base + (high + flag) * PARTS
                    val rest = base + (high xor delta) * PARTS
                    for (k in part until PARTS) blocks[at + k] = rows[row + k] xor blocks[rest + k]
                }
            }
            readyBlocks++
        }
    }

    /**
     * Keep selected coefficients in pivot bits while reducing the rest
     * to the exact residual. A block has precisely the effect of applying
     * its four rows in pivot order, including the recorded coefficients.
     */
    private fun reduce(v: LongArray) {
        var b = v[1]
        var c = v[2]
        var d = v[3]
        v[0] = reducePart(0, v[0]) { basis, at ->
            b = b xor basis[at + 1]
            c = c xor basis[at + 2]
            d = d xor basis[at + 3]
        }
        v[1] = reducePart(1, b) { basis, at ->
            c = c xor basis[at + 2]
            d = d xor basis[at + 3]
        }
        v[2] = reducePart(2, c) { basis, at -> d = d xor basis[at + 3] }
        v[3] = reducePart(3, d) { _, _ -> }
    }

    private inline fun reducePart(part: Int, initial: Long, propagate: (LongArray, Int) -> Unit): Long {
        val first = part * 16
        val count = (readyBlocks - first).coerceIn(0, 16)
        var value = initial
        for (n in 0 until count) {
            val bits = (value ushr (4 * n)).toInt() and 15
            val at = ((first + n) * 16 + bits) * PARTS
            value = value xor blocks[at + part]
            propagate(blocks, at)
        }
        if (count == 16) return value

        // The incomplete suffix can contain gaps. Visit only active pivots.
        val mask = occupied[part] and (-1L shl (count * 4))
        var active = mask and value
        while (active != 0L) {
            val at = (part * 64 + active.countTrailingZeroBits()) * PARTS
            val delta = rows[at + part]
            value = value xor delta
            active = (active and (active - 1L)) xor (delta and mask)
            propagate(rows, at)
        }
        return value
    }

    /**
     * Extra moves exist only after exactly 230 independent pivots. Pack
     * the remaining 26 positions into an Int. A pivot reduces to the XOR
     * of its row's higher bits, so high-to-low substitution gives a direct
     * map from syndrome bytes to the complete residual. Entry zero stays
     * zero between solves. No candidate information is lost.
     */
    private val projection = IntArray(32 * 256)

    private fun prepareProjection() {
        val table = projection
        var free = 0
        for (byte in 31 downTo 0) {
            val base = byte * 256
            // Long shifts use the low six bits, i.e. the offset in this word.
            val mask = (occupied[byte / 8] ushr (8 * byte)).toInt()
            for (bit in 7 downTo 0) {
                val flag = 1 shl bit
                val delta = if (mask and flag == 0) {
                    1 shl free++
                } else {
                    // In this byte only bits above the pivot can be set.
                    val row = (8 * byte + bit) * PARTS
                    var value = 0
                    for (p in byte until 32) {
                        val index = (rows[row + p / 8] ushr (8 * p)).toInt() and 255
                        value = value xor table[p * 256 + index]
                    }
                    value
                }
                for (bits in 0 until 256 step (2 * flag)) {
                    table[base + bits + flag] = table[base + bits] xor delta
                }
            }
        }
        check(free == 256 - VARIABLES)
    }

    private fun project(v: LongArray): Int {
        val table = projection
        var value = 0
        for (part in 0 until PARTS) {
            val word = v[part]
            val base = part * 2048
            value = value xor table[base + (word.toInt() and 255)]
            value = value xor table[base + 256 + ((word ushr 8).toInt() and 255)]
            value = value xor table[base + 512 + ((word ushr 16).toInt() and 255)]
            value = value xor table[base + 768 + ((word ushr 24).toInt() and 255)]
            value = value xor table[base + 1024 + ((word ushr 32).toInt() and 255)]
            value = value xor table[base + 1280 + ((word ushr 40).toInt() and 255)]
            value = value xor table[base + 1536 + ((word ushr 48).toInt() and 255)]
            value = value xor table[base + 1792 + (word ushr 56).toInt()]
        }
        return value
    }

    /** Reject a dependent leading move instead of silently changing the search order. */
    private fun insert(i: Int): Boolean {
        var p = -1
        for (k in 0 until PARTS) {
            val used = vector[k] and occupied[k]
            history[i * PARTS + k] = used
            val residual = vector[k] xor used
            vector[k] = residual
            if (p < 0 && residual != 0L) p = k * 64 + residual.countTrailingZeroBits()
        }
        if (p < 0) return false
        pivot[i] = p
        val bit = 1L shl (p and 63)
        occupied[p / 64] = occupied[p / 64] or bit
        vector[p / 64] = vector[p / 64] xor bit
        for (k in 0 until PARTS) rows[p * PARTS + k] = vector[k]
        if (p / 4 == readyBlocks) extendBlocks()
        return true
    }

    private fun key(bits: Int): Int = (bits xor (bits ushr 16)) and ((BUCKETS shl FILTER_BITS) - 1)

    /** Add one extra change to the candidate and its combined syndrome. */
    private fun addExtra(extra: Int) {
        val index = VARIABLES + extra
        applyMove(index)
        val move = moves[index]
        val a = ((move ushr 8) and 0xfff) * PARTS
        val b = (move ushr 20) * PARTS
        for (k in 0 until PARTS) vector[k] = vector[k] xor COLUMNS[a + k] xor COLUMNS[b + k]
    }

    /**
     * Rank a complete solution without using its verification outcome.
     * The projection is linear, so one reduction suffices for all extras
     * together. Preserve the reduced target for the next exact hit.
     */
    private fun consider(
        scores: IntArray,
        read: BooleanArray,
        variables: Int,
        a: Int = -1,
        b: Int = -1,
        c: Int = -1,
        d: Int = -1,
    ): Boolean {
        hard.copyInto(word)
        if (a < 0) {
            target.copyInto(vector)
        } else {
            vector.fill(0)
            addExtra(a)
            if (b >= 0) addExtra(b)
            if (c >= 0) addExtra(c)
            if (d >= 0) addExtra(d)
            reduce(vector)
            for (k in 0 until PARTS) vector[k] = vector[k] xor target[k]
        }

        // Each pivot represents its original move plus earlier pivots.
        // Reverse substitution recovers the true changes to the hard word.
        // The selection mask is zero or all ones, avoiding an unpredictable
        // branch for every pivot of every exact match.
        // Keep the four coefficient words in locals through reverse substitution.
        var v0 = vector[0]
        var v1 = vector[1]
        var v2 = vector[2]
        var v3 = vector[3]
        for (j in variables - 1 downTo 0) {
            val p = pivot[j]
            val part = when (p ushr 6) {
                0 -> v0
                1 -> v1
                2 -> v2
                else -> v3
            }
            val selected = -((part ushr p) and 1L)
            val pos = moves[j] ushr 24
            word[pos] = (word[pos].toInt() xor (moves[j] and selected.toInt())).toByte()
            val at = j * PARTS
            v0 = v0 xor (history[at] and selected)
            v1 = v1 xor (history[at + 1] and selected)
            v2 = v2 xor (history[at + 2] and selected)
            v3 = v3 xor (history[at + 3] and selected)
        }

        var penalty = 0L
        var differences = 0
        for (j in 0 until WORD) {
            if (word[j] == hard[j]) continue
            differences++
            val from = hard[j].toInt() and 255
            val to = word[j].toInt() and 255
            val hi = 2 * j * GLYPHS
            val lo = hi + GLYPHS
            if (read[2 * j]) penalty += scores[hi + (from ushr 4)] - scores[hi + (to ushr 4)]
            if (read[2 * j + 1]) penalty += scores[lo + (from and 15)] - scores[lo + (to and 15)]
            // All costs are nonnegative. Once the first candidate is
            // saved, a costly alternative cannot replace it.
            if (changed >= 0 && penalty >= PENALTY_LIMIT) return false
        }
        changed = differences
        word.copyInto(saved)
        return penalty < PENALTY_LIMIT
    }

    /** Try zero extras, then each single extra j before the pairs (0,j) through (j-1,j). */
    private fun match(variables: Int, scores: IntArray, read: BooleanArray, pass: Int): Boolean {
        var free = 0L
        for (i in 0 until PARTS) {
            vector[i] = target[i] and occupied[i].inv()
            free = free or vector[i]
        }
        if (free == 0L) return consider(scores, read, variables)
        if (variables < VARIABLES) return false
        prepareProjection()
        val wanted = project(vector)
        val wantedKey = key(wanted)
        val direct = GAP_LIMIT
        val links = direct + DIRECT_BUCKETS
        heads.fill(-1, direct, links)
        var extras = 0
        // A direct hit ends this ranking. Collect extras in small batches
        // so common early hits need only a fraction of the remaining moves.
        for (limit in EXTRA_BATCH..residuals.size step EXTRA_BATCH) {
            val end = collectMoves(VARIABLES + extras, VARIABLES + limit) - VARIABLES
            for (j in extras until end) {
                loadMove(VARIABLES + j)
                val residual = project(vector)
                val needed = wanted xor residual
                if (needed == 0) return consider(scores, read, variables, j)
                val hash = key(residual)
                var i = heads[direct + ((hash xor wantedKey) and (DIRECT_BUCKETS - 1))]
                var earliest = -1
                while (i >= 0) {
                    if (residuals[i] == needed) earliest = i
                    i = heads[links + i]
                }
                if (earliest >= 0) return consider(scores, read, variables, earliest, j)
                keys[j] = hash
                residuals[j] = residual
                val bucket = direct + (hash and (DIRECT_BUCKETS - 1))
                heads[links + j] = heads[bucket]
                heads[bucket] = j
            }
            extras = end
            if (end < limit) break
        }
        return extras >= 3 && join(extras, wantedKey, wanted, scores, read, pass)
    }

    /**
     * Visit a suffix (k,l) once for both triples and quadruples. At k the
     * table contains every eligible single or pair strictly before k. A
     * triple precedes every quadruple. Defer at most [MAX_JOINS] quadruples
     * until the higher-priority triples have used their share of the budget.
     */
    private fun join(
        extras: Int,
        wantedKey: Int,
        wanted: Int,
        scores: IntArray,
        read: BooleanArray,
        pass: Int,
    ): Boolean {
        val table = pairIndex ?: PairIndex().also { pairIndex = it }
        val pairs = table.links
        // Store each bit from the sign end of its 64-bit bucket. Shifting
        // back by the same hash puts a possible match in the sign bit.
        val present = table.present
        val first = heads
        first.fill(0)
        present.fill(0)
        val triples = table.triples
        val quads = table.quads
        val spatial = pass == 2
        val firstLimit = when (pass) {
            0 -> 96
            2 -> 104
            else -> 128
        }
        val secondLimit = if (spatial) SPATIAL_ROWS else PAIR_ROWS
        var deferred = 0
        var remaining = MAX_JOINS
        for (k in 1 until minOf(extras - 1, THIRD_LIMIT)) {
            val j = k - 1
            if (k < TRIPLE_PREFIX) {
                val hash = keys[j]
                val bucket = hash ushr FILTER_BITS
                pairs[k] = first[bucket].toShort()
                first[bucket] = k
                present[bucket] = present[bucket] or (Long.MIN_VALUE ushr hash)
            } else if (deferred >= remaining) {
                break
            }
            if (j < secondLimit && deferred < remaining) {
                val key = keys[j]
                val late = j >= PAIR_ROWS
                val start = if (late) PAIR_ROWS else 0
                val end = when {
                    late -> j
                    pass == 3 && j >= 176 -> 40
                    pass == 3 && j >= 152 -> 80
                    pass == 2 && j >= WIDE_ROWS -> 16
                    pass == 1 && j >= WIDE_ROWS -> 48
                    else -> minOf(j, firstLimit)
                }
                // The spatial window 192 <= i < j < 256 maps to rows 0..63
                // with columns 64..127. Regular pairs always have i < j,
                // so this triangle is unused and needs no additional links.
                val row = if (late) ((j - PAIR_ROWS) shl PAIR_SHIFT) - PAIR_WIDTH else j shl PAIR_SHIFT
                for (i in start until end) {
                    val hash = key xor keys[i]
                    val bucket = hash ushr FILTER_BITS
                    val packed = TRIPLE_PREFIX + row + i
                    pairs[packed] = first[bucket].toShort()
                    first[bucket] = packed
                    present[bucket] = present[bucket] or (Long.MIN_VALUE ushr hash)
                }
            }
            val key = keys[k] xor wantedKey
            val rhs = residuals[k] xor wanted
            var count = 0
            var l = k + 1
            while (l < extras) {
                val hash: Int
                if (l <= extras - 4) {
                    val h0 = key xor keys[l]
                    val h1 = key xor keys[l + 1]
                    val h2 = key xor keys[l + 2]
                    val h3 = key xor keys[l + 3]
                    val b0 = present[h0 ushr FILTER_BITS] shl h0
                    val b1 = present[h1 ushr FILTER_BITS] shl h1
                    val b2 = present[h2 ushr FILTER_BITS] shl h2
                    val b3 = present[h3 ushr FILTER_BITS] shl h3
                    if ((b0 or b1 or b2 or b3) >= 0L) {
                        l += 4
                        continue
                    }
                    hash = when {
                        b0 < 0L -> h0
                        b1 < 0L -> {
                            l++
                            h1
                        }
                        b2 < 0L -> {
                            l += 2
                            h2
                        }
                        else -> {
                            l += 3
                            h3
                        }
                    }
                } else {
                    hash = key xor keys[l]
                    if ((present[hash ushr FILTER_BITS] shl hash) >= 0L) {
                        l++
                        continue
                    }
                }
                // The filter only selects candidates. Check the full residual below.
                val index = l++
                val bucket = hash ushr FILTER_BITS
                var slot = first[bucket]
                val need = rhs xor residuals[index]
                while (slot != 0) {
                    if (slot <= TRIPLE_PREFIX) {
                        val i = slot - 1
                        if (k < TRIPLE_PREFIX && residuals[i] == need) {
                            // At fixed k order by i, then l. Keep only the
                            // prefix that can still enter the trial budget.
                            val rank = (i shl EXTRA_BITS) or index
                            if (count < remaining || rank < triples[count - 1]) {
                                var at = minOf(count, remaining - 1)
                                while (at > 0 && rank < triples[at - 1]) {
                                    triples[at] = triples[at - 1]
                                    at--
                                }
                                triples[at] = rank
                                if (count < remaining) count++
                            }
                        }
                    } else if (deferred < remaining) {
                        // Increasing k and l, then newest pair first
                        // (decreasing j and i) within a shared suffix.
                        val packed = slot - TRIPLE_PREFIX
                        var a = packed and (PAIR_WIDTH - 1)
                        var b = packed ushr PAIR_SHIFT
                        if (a > b) {
                            a += PAIR_WIDTH
                            b += PAIR_ROWS
                        }
                        if ((residuals[a] xor residuals[b]) == need) {
                            val at = 3 * deferred++
                            quads[at] = (b shl EXTRA_BITS) or a
                            quads[at + 1] = k
                            quads[at + 2] = index
                        }
                    }
                    slot = pairs[slot].toInt()
                }
            }
            for (n in 0 until count) {
                val rank = triples[n]
                val i = rank ushr EXTRA_BITS
                val last = rank and ((1 shl EXTRA_BITS) - 1)
                if (consider(scores, read, VARIABLES, i, k, last)) return true
            }
            remaining -= count
            if (remaining == 0) return false
        }
        for (n in 0 until minOf(remaining, deferred)) {
            val at = 3 * n
            val i = quads[at] and ((1 shl EXTRA_BITS) - 1)
            val j = quads[at] ushr EXTRA_BITS
            if (consider(scores, read, VARIABLES, i, j, quads[at + 1], quads[at + 2])) return true
        }
        return false
    }
}
