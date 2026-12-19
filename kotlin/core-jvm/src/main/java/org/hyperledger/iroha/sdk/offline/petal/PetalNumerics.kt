package org.hyperledger.iroha.sdk.offline.petal

/** Floating-point helpers with the reference (Rust `f64`) semantics. */
internal object PetalNumerics {
    /** Map raw double bits to signed integer order and back. The transform is its own inverse. */
    fun orderedBits(bits: Long): Long = bits xor ((bits shr 63) ushr 1)

    /** Rust `f64::total_cmp`: IEEE 754 totalOrder over the raw bits. */
    @JvmStatic
    fun totalCompare(a: Double, b: Double): Int =
        orderedBits(a.toRawBits()).compareTo(orderedBits(b.toRawBits()))

    /** Stable prefix of the confidence ranking used by erasure trials.
     * Equal confidences keep the earlier byte even at the cutoff.
     */
    fun leastConfident(confidence: DoubleArray, length: Int, order: IntArray, keep: Int) {
        for (i in 0 until length) {
            val key = confidence[i]
            var j = i - 1
            if (i >= keep) {
                if (totalCompare(confidence[order[keep - 1]], key) <= 0) continue
                j = keep - 2
            }
            while (j >= 0 && totalCompare(confidence[order[j]], key) > 0) {
                order[j + 1] = order[j]
                j -= 1
            }
            order[j + 1] = i
        }
    }

    /** Rust `f64::min`: a NaN operand is ignored. */
    @JvmStatic
    fun min(a: Double, b: Double): Double = if (a.isNaN()) b else if (b.isNaN()) a else Math.min(a, b)

    /** Rust `f64::max`: a NaN operand is ignored. */
    @JvmStatic
    fun max(a: Double, b: Double): Double = if (a.isNaN()) b else if (b.isNaN()) a else Math.max(a, b)

    /** Rust `f64::round`: half-way cases round away from zero. */
    @JvmStatic
    fun roundHalfAway(value: Double): Double {
        if (value.isNaN() || value.isInfinite()) return value
        val magnitude = Math.abs(value)
        val floor = Math.floor(magnitude)
        val rounded = if (magnitude - floor >= 0.5) floor + 1.0 else floor
        return if (value < 0.0) -rounded else rounded
    }
}
