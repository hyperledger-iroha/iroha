package org.hyperledger.iroha.sdk.offline.petal

/**
 * Resolve ambiguous glyphs by solving for byte changes in the binary image of
 * the Reed–Solomon parity checks. A reader reuses this workspace across bands.
 */
internal class PetalKanaResolver {
    private companion object {
        const val TILES = PetalKana.KANA_DATA_TILES
        const val WORD = PetalKana.KANA_GLYPH_WORD
        const val GLYPHS = PetalGlyphs.GLYPH_COUNT
        const val GAP_LIMIT = 3072
        const val MAX_MOVES = 384
        const val VARIABLES = 224
        const val PARTS = 4
        val NO_ERASURES = IntArray(0)

        // The first 32 syndrome bytes fit four longs. A change of bit b at
        // position i contributes α^((148-i)j+b) to root j. The 33rd root
        // remains outside the solve and is required for acceptance.
        val COLUMNS = LongArray(WORD * 8 * PARTS).also { columns ->
            val exp = PetalGf256.EXP
            for (i in 0 until WORD) for (j in 0 until 32) {
                val power = ((WORD - 1 - i) * j) % 255
                val shift = (j and 7) * 8
                for (bit in 0 until 8) {
                    val at = (i * 8 + bit) * PARTS + j / 8
                    columns[at] = columns[at] or (exp[power + bit].toLong() shl shift)
                }
            }
        }
    }

    private val heads = IntArray(GAP_LIMIT)
    private val next = IntArray(TILES * GLYPHS)
    private val span = IntArray(TILES)
    private val moves = IntArray(MAX_MOVES)
    private val hard = ByteArray(WORD)
    private val word = ByteArray(WORD)
    private val check = ByteArray(WORD)

    private val occupied = LongArray(PARTS)
    private val rows = LongArray(PARTS * 64 * PARTS)
    private val pivot = IntArray(VARIABLES)
    private val history = LongArray(MAX_MOVES * PARTS)
    private val target = LongArray(PARTS)
    private val vector = LongArray(PARTS)

    /** Use the first matching solution only. Its entire word and exact lane header must verify. */
    fun resolve(
        lane: PetalKanaLane,
        header: PetalLaneHeader,
        scores: IntArray,
        read: BooleanArray,
    ): PetalKanaResult? {
        require(lane.isGlyph && read.size == TILES && scores.size == TILES * GLYPHS)
        val count = rankMoves(scores, read)
        val variables = minOf(count, VARIABLES)
        occupied.fill(0)
        for (i in 0 until variables) {
            loadMove(i)
            reduce(vector)
            if (!insert(i)) return null
        }
        target.fill(0)
        val mask = lane.whiteningBytes
        for (i in 0 until WORD) {
            val value = (hard[i].toInt() xor mask[i].toInt()) and 255
            hard[i] = value.toByte()
            addColumns(target, i, value)
        }
        hard.copyInto(word)
        reduce(target)
        if (!match(variables, count)) return null

        // A pivot represents its original move plus previously inserted pivots.
        // Expanding in reverse insertion order recovers the actual byte changes.
        for (i in variables - 1 downTo 0) {
            val p = pivot[i]
            if ((target[p / 64] and (1L shl (p and 63))) == 0L) continue
            applyMove(i)
            for (k in 0 until PARTS) target[k] = target[k] xor history[i * PARTS + k]
        }
        if (lane.codec.decodeInPlace(word, NO_ERASURES, 0) != 0) return null
        if (!PetalKana.checkMatches(header, lane, word, check)) return null
        var changed = 0
        for (i in 0 until WORD) if (word[i] != hard[i]) changed++
        return PetalKanaResult(PetalLaneResult(word.copyOf(lane.dataLength), changed, 0), header)
    }

    /** Bucket by gap. Reverse insertion gives ascending tile and glyph indices at ties. */
    private fun rankMoves(scores: IntArray, read: BooleanArray): Int {
        heads.fill(-1)
        hard.fill(0)
        for (i in TILES - 1 downTo 0) {
            val at = i * GLYPHS
            var best = 0
            if (read[i]) {
                for (g in 1 until GLYPHS) if (scores[at + g] > scores[at + best]) best = g
            }
            val shift = if (i and 1 == 0) 4 else 0
            hard[i / 2] = (hard[i / 2].toInt() or (best shl shift)).toByte()
            for (g in GLYPHS - 1 downTo 0) {
                if (g == best) continue
                val gap = if (read[i]) scores[at + best] - scores[at + g] else 0
                if (gap !in 0 until GAP_LIMIT) continue
                next[at + g] = heads[gap]
                heads[gap] = at + g
            }
        }
        // Each bit of span marks one reachable nibble. An independent change
        // doubles the span, limiting each tile to four retained alternatives.
        span.fill(1)
        var count = 0
        for (head in heads) {
            var index = head
            while (index >= 0) {
                val i = index / GLYPHS
                val glyph = index and 15
                index = next[index]
                val shift = if (i and 1 == 0) 4 else 0
                val delta = glyph xor ((hard[i / 2].toInt() ushr shift) and 15)
                var bits = span[i]
                if (bits and (1 shl delta) != 0) continue
                var extended = bits
                while (bits != 0) {
                    extended = extended or (1 shl (bits.countTrailingZeroBits() xor delta))
                    bits = bits and (bits - 1)
                }
                span[i] = extended
                moves[count++] = ((i / 2) shl 8) or (delta shl shift)
                if (count == MAX_MOVES) return count
            }
        }
        return count
    }

    private fun applyMove(i: Int) {
        val pos = moves[i] ushr 8
        word[pos] = (word[pos].toInt() xor moves[i]).toByte()
    }

    private fun loadMove(i: Int) {
        vector.fill(0)
        addColumns(vector, moves[i] ushr 8, moves[i] and 255)
    }

    private fun addColumns(out: LongArray, pos: Int, value: Int) {
        val columns = COLUMNS
        var bits = value
        while (bits != 0) {
            val at = (pos * 8 + bits.countTrailingZeroBits()) * PARTS
            for (k in 0 until PARTS) out[k] = out[k] xor columns[at + k]
            bits = bits and (bits - 1)
        }
    }

    /**
     * Rows have no bits below their pivot and omit the pivot itself. This lets
     * us leave the selected coefficients in the pivot bits of v while reducing
     * the remaining bits to the exact residual, with four longs of working state.
     */
    private fun reduce(v: LongArray) {
        val basis = rows
        for (k in 0 until PARTS) {
            var pending = occupied[k]
            while (true) {
                val active = v[k] and pending
                if (active == 0L) break
                val bit = active.countTrailingZeroBits()
                val at = (k * 64 + bit) * PARTS
                for (p in k until PARTS) v[p] = v[p] xor basis[at + p]
                pending = pending and (-2L shl bit)
            }
        }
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
        return true
    }

    /** Try zero extras, then each single extra j before the pairs (0,j) through (j-1,j). */
    private fun match(variables: Int, count: Int): Boolean {
        val free0 = occupied[0].inv()
        val free1 = occupied[1].inv()
        val free2 = occupied[2].inv()
        val free3 = occupied[3].inv()
        val a = target[0] and free0
        val b = target[1] and free1
        val c = target[2] and free2
        val d = target[3] and free3
        if (a or b or c or d == 0L) return true
        for (j in variables until count) {
            loadMove(j)
            reduce(vector)
            val r0 = a xor (vector[0] and free0)
            val r1 = b xor (vector[1] and free1)
            val r2 = c xor (vector[2] and free2)
            val r3 = d xor (vector[3] and free3)
            if (r0 or r1 or r2 or r3 != 0L) {
                var i = variables
                // Later bits are usually free. Check that part first.
                while (i < j) {
                    val at = i * PARTS
                    if (history[at + 3] and free3 == r3 && history[at + 2] and free2 == r2 &&
                        history[at + 1] and free1 == r1 && history[at] and free0 == r0
                    ) break
                    i++
                }
                if (i == j) {
                    for (k in 0 until PARTS) history[j * PARTS + k] = vector[k]
                    continue
                }
                applyMove(i)
                for (k in 0 until PARTS) target[k] = target[k] xor history[i * PARTS + k]
            }
            applyMove(j)
            for (k in 0 until PARTS) target[k] = target[k] xor vector[k]
            return true
        }
        return false
    }
}
