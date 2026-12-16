package org.hyperledger.iroha.sdk.offline.petal

/** A detected corner finder. */
class PetalFinder(
    /** Centre `x` in pixel-edge coordinates. */
    val x: Double,
    /** Centre `y` in pixel-edge coordinates. */
    val y: Double,
    /** Apparent outer diameter in pixels. */
    val size: Double,
) {
    override fun equals(other: Any?): Boolean =
        other is PetalFinder && x == other.x && y == other.y && size == other.size

    override fun hashCode(): Int = 31 * (31 * x.hashCode() + y.hashCode()) + size.hashCode()

    override fun toString(): String = "PetalFinder(x=$x, y=$y, size=$size)"
}

/** One plausible set of corner finders for a frame. Immutable. */
class PetalFinderSet internal constructor(
    quad: Array<PetalFinder>,
    /**
     * Index into [corners] of a corner that was not seen but inferred from the
     * other three (hidden by a finger, a glare or the edge of the frame), or `null`.
     */
    val inferred: Int?,
) {
    /** The four corners, clockwise from the one nearest the top-left of the image (an immutable copy). */
    internal val quad: Array<PetalFinder> = quad.copyOf()

    init {
        require(this.quad.size == 4) { "a finder set has four corners" }
        require(inferred == null || inferred in 0 until 4) { "the inferred corner is an index into the four corners" }
    }

    /** The four corners, clockwise from the one nearest the top-left of the image. */
    val corners: List<PetalFinder> get() = quad.toList()

    override fun equals(other: Any?): Boolean =
        other is PetalFinderSet && inferred == other.inferred && quad.contentEquals(other.quad)

    override fun hashCode(): Int = 31 * quad.contentHashCode() + (inferred ?: -1)

    override fun toString(): String = "PetalFinderSet(corners=${quad.toList()}, inferred=$inferred)"
}

/** A 4-connected component of a binarised image. */
class PetalComponent internal constructor(
    /** Pixel count. */
    val area: Int,
    /** Left-most pixel column. */
    val minX: Int,
    /** Right-most pixel column. */
    val maxX: Int,
    /** Top-most pixel row. */
    val minY: Int,
    /** Bottom-most pixel row. */
    val maxY: Int,
    internal val sumX: Double,
    internal val sumY: Double,
    internal val sumXX: Double,
    internal val sumYY: Double,
    internal val sumXY: Double,
) {
    /** Bounding-box width in pixels. */
    val width: Double get() = (maxX - minX + 1).toDouble()

    /** Bounding-box height in pixels. */
    val height: Double get() = (maxY - minY + 1).toDouble()

    /** Centroid `x` (pixel-edge coordinates). */
    val centroidX: Double get() = sumX / area.toDouble()

    /** Centroid `y` (pixel-edge coordinates). */
    val centroidY: Double get() = sumY / area.toDouble()

    /** Ratio of the smaller to the larger principal axis of the blob. */
    val axisRatio: Double get() = PetalLocator.axisRatio(area, sumX, sumY, sumXX, sumYY, sumXY)
}

/**
 * Finding the four corner finders in a camera luma plane.
 *
 * Pipeline: adaptive threshold (local mean via sliding column sums) → 4-connected
 * component labelling → blossom detection (a large, round, isolated blob) →
 * selection of the four finders that form a plausible, similarly sized
 * quadrilateral → intensity-weighted centre refinement. Solid blossoms survive
 * defocus that would fill in the gaps of a ring-shaped marker.
 *
 * When a finger, a glare or the edge of the frame hides one blossom, three
 * large blossoms that form a corner still identify the code: the fourth corner
 * is inferred (and later refined by the decoder).
 */
object PetalLocator {
    /**
     * Binarisation thresholds, from the most to the least permissive: a higher
     * sensitivity separates blurred blossoms from their surroundings.
     */
    private val SENSITIVITIES = doubleArrayOf(0.12, 0.22, 0.34)

    /** Finder candidates combined into quadrilaterals and corners, largest first. */
    private const val MAX_COMBINED = 10

    /**
     * Marks pixels that are clearly brighter than their neighbourhood.
     *
     * [sensitivity] scales the margin above the local mean in units of the
     * image's dynamic range (≈ 0.12 for faint codes, larger values separate
     * blurred finder rings from their cores). Returns a row-major mask.
     */
    @JvmStatic
    fun adaptiveBinarize(image: PetalLuma, sensitivity: Double): BooleanArray {
        val mask = BooleanArray(image.pixels.size)
        if (mask.isEmpty()) return mask
        val threshold = Threshold(image, PetalWorkspace())
        threshold.start(sensitivity)
        for (y in 0 until image.height) threshold.writeRow(y, mask, y * image.width)
        return mask
    }

    /** Labels 4-connected components of a row-major [mask]; returns the components with area > 0. */
    @JvmStatic
    fun labelComponents(mask: BooleanArray, width: Int, height: Int): List<PetalComponent> {
        require(width >= 0 && height >= 0 && width.toLong() * height.toLong() == mask.size.toLong()) {
            "mask size mismatch"
        }
        val workspace = PetalWorkspace()
        val count = label(width, height, workspace, {}) { _, i -> mask[i] }
        return List(count) { index ->
            PetalComponent(
                workspace.area[index], workspace.minX[index], workspace.maxX[index], workspace.minY[index],
                workspace.maxY[index], workspace.sumX[index], workspace.sumY[index], workspace.sumXX[index],
                workspace.sumYY[index], workspace.sumXY[index],
            )
        }
    }

    /** Detects blossom finders: large, round, isolated blobs, in component order. */
    @JvmStatic
    fun blossoms(components: List<PetalComponent>): List<PetalFinder> {
        val workspace = PetalWorkspace()
        workspace.ensureComponents(components.size)
        components.forEachIndexed { index, component ->
            workspace.area[index] = component.area
            workspace.minX[index] = component.minX
            workspace.maxX[index] = component.maxX
            workspace.minY[index] = component.minY
            workspace.maxY[index] = component.maxY
            workspace.sumX[index] = component.sumX
            workspace.sumY[index] = component.sumY
            workspace.sumXX[index] = component.sumXX
            workspace.sumYY[index] = component.sumYY
            workspace.sumXY[index] = component.sumXY
        }
        return blossoms(workspace, components.size)
    }

    /**
     * Chooses four finders that look like the corners of one code, ordered
     * clockwise (as displayed) from the one nearest the top-left.
     *
     * Lit tiles and merged dots form blob candidates too, so the largest size
     * class is tried first and at most the ten largest candidates are combined:
     * the corner finders are always the biggest isolated round blobs in view.
     */
    @JvmStatic
    fun selectQuad(finders: List<PetalFinder>): List<PetalFinder>? =
        (selectQuadFrom(strongFinders(finders)) ?: selectQuadFrom(finders))?.toList()

    /**
     * Chooses three finders that look like three corners of one code (an `L`:
     * similar sizes, two similar legs at a roughly right angle) and completes the
     * fourth corner as a parallelogram. Returns the clockwise quad with
     * [PetalFinderSet.inferred] naming the completed corner, or `null`.
     */
    @JvmStatic
    fun selectTriple(finders: List<PetalFinder>): PetalFinderSet? = selectTripleFrom(finders)

    /** Sharpens a finder centre with an intensity-weighted centroid (the finder itself when nothing bright is there). */
    @JvmStatic
    fun refineCenter(image: PetalLuma, finder: PetalFinder): PetalFinder = centroid(image, finder) ?: finder

    /**
     * Re-finds a finder near where it is [expected] (from the previous frame's pose).
     *
     * A first centroid over a disc twice the finder's diameter catches a blossom
     * that moved up to about one diameter (nothing else bright is that close to a
     * corner finder); centroids over the finder's own disc then repeat, at most
     * five times, until the centre moves less than a quarter pixel. `null` when
     * nothing bright is there or the result is more than 0.75 diameters from the
     * expected centre, which means the code moved too far for tracking.
     */
    @JvmStatic
    fun follow(image: PetalLuma, expected: PetalFinder): PetalFinder? {
        val wide = centroid(image, PetalFinder(expected.x, expected.y, 2.0 * expected.size)) ?: return null
        var current = PetalFinder(wide.x, wide.y, expected.size)
        for (step in 0 until 5) {
            val next = centroid(image, current) ?: return null
            val dx = next.x - current.x
            val dy = next.y - current.y
            val moved = Math.sqrt(dx * dx + dy * dy)
            current = next
            if (moved < 0.25) break
        }
        val dx = current.x - expected.x
        val dy = current.y - expected.y
        return if (Math.sqrt(dx * dx + dy * dy) <= 0.75 * expected.size) current else null
    }

    /**
     * Locates four seen finders of a code: the first of [candidates] without an
     * inferred corner. Returns the refined finders clockwise from the top-left,
     * or `null`.
     */
    @JvmStatic
    fun locate(image: PetalLuma): List<PetalFinder>? {
        val candidates = Candidates(image, PetalWorkspace())
        while (candidates.hasNext()) {
            val set = candidates.next()
            if (set.inferred == null) return set.corners
        }
        return null
    }

    /** All candidate finder sets for one frame, in the order of [candidates]. */
    @JvmStatic
    fun locateCandidates(image: PetalLuma): List<PetalFinderSet> {
        val out = ArrayList<PetalFinderSet>()
        Candidates(image, PetalWorkspace()).forEach { out += it }
        return out
    }

    /**
     * Candidate finder sets for one frame, produced lazily in the order a decoder
     * should try them, so that a clean frame costs one binarisation.
     *
     * For each binarisation threshold in turn (sensitivities 0.12, 0.22, 0.34):
     * four finders of the largest size class that form a quad. Then, from the
     * first threshold that had them, three large finders forming a corner —
     * completed by the nearest smaller blob within 0.3 legs of where the fourth
     * corner belongs (steep tilt makes the far finder small) — then the first
     * quad that smaller blobs form, and last the same three finders with the
     * fourth corner inferred (the nearby blob may have been merged ring dots, a
     * quad may have been clutter).
     */
    @JvmStatic
    fun candidates(image: PetalLuma): Iterator<PetalFinderSet> = Candidates(image, PetalWorkspace())

    /** The lazy iterator of [candidates]; binarisation buffers live in [workspace]. */
    internal class Candidates(private val image: PetalLuma, private val workspace: PetalWorkspace) :
        Iterator<PetalFinderSet> {
        private var stage = if (image.width == 0 || image.height == 0) SENSITIVITIES.size + 1 else 0
        private var threshold: Threshold? = null
        private var completed: Array<PetalFinder>? = null
        private var smaller: Array<PetalFinder>? = null
        private var inferred: Array<PetalFinder>? = null
        private var missing = -1
        private val tail = ArrayList<PetalFinderSet>(3)
        private var pending: PetalFinderSet? = null

        override fun hasNext(): Boolean {
            if (pending == null) pending = advance()
            return pending != null
        }

        override fun next(): PetalFinderSet {
            if (!hasNext()) throw NoSuchElementException()
            val next = pending!!
            pending = null
            return next
        }

        private fun refined(quad: Array<PetalFinder>): Array<PetalFinder> = Array(4) { refineCenter(image, quad[it]) }

        private fun advance(): PetalFinderSet? {
            while (stage < SENSITIVITIES.size) {
                val sensitivity = SENSITIVITIES[stage]
                stage += 1
                val local = threshold ?: Threshold(image, workspace).also { threshold = it }
                local.start(sensitivity)
                val row = local.mask
                val count = label(image.width, image.height, workspace, { local.writeRow(it, row, 0) }) { x, _ -> row[x] }
                val finders = blossoms(workspace, count)
                val strong = strongFinders(finders)
                if (inferred == null) {
                    val triple = selectTripleFrom(strong)
                    if (triple != null) {
                        val m = triple.inferred!!
                        completed = completeTriple(finders, triple.quad, m)?.let(::refined)
                        inferred = Array(4) { if (it == m) triple.quad[it] else refineCenter(image, triple.quad[it]) }
                        missing = m
                    }
                }
                if (smaller == null) smaller = selectQuadFrom(finders)?.let(::refined)
                val quad = selectQuadFrom(strong)
                if (quad != null) return PetalFinderSet(refined(quad), null)
            }
            if (stage == SENSITIVITIES.size) {
                stage += 1
                completed?.let { tail += PetalFinderSet(it, null) }
                smaller?.let { tail += PetalFinderSet(it, null) }
                inferred?.let { tail += PetalFinderSet(it, missing) }
                completed = null
                smaller = null
                inferred = null
            }
            return if (tail.isEmpty()) null else tail.removeAt(0)
        }
    }

    /** Ratio of the smaller to the larger principal axis of a blob's second moments. */
    internal fun axisRatio(area: Int, sumX: Double, sumY: Double, sumXX: Double, sumYY: Double, sumXY: Double): Double {
        val n = area.toDouble()
        val cx = sumX / n
        val cy = sumY / n
        val vxx = sumXX / n - cx * cx
        val vyy = sumYY / n - cy * cy
        val vxy = sumXY / n - cx * cy
        val mean = 0.5 * (vxx + vyy)
        val difference = vxx - vyy
        val spread = Math.sqrt(0.25 * (difference * difference) + vxy * vxy)
        val major = mean + spread
        val minor = PetalNumerics.max(mean - spread, 0.0)
        return if (major <= 0.0) 0.0 else Math.sqrt(minor / major)
    }

    /**
     * Exact clipped box means in O(width) scratch. Each finished column holds at most
     * 129 pixels. Prefix differences wrap modulo 2^32, but each box contains
     * at most 129 × 129 samples, so the difference always fits a signed Int.
     */
    private class Threshold(image: PetalLuma, workspace: PetalWorkspace) {
        private val pixels = image.pixels
        private val w = image.width
        private val h = image.height
        private val radius = (minOf(w, h) / 8).coerceIn(12, 64)
        private val columns: IntArray
        private val prefix: IntArray
        private val range: Double
        private val floor: Int
        // Luma values at or below the floor keep -1, which rejects
        // every nonnegative box sum in the interior loop.
        private val cutoffs = IntArray(256) { -1 }
        private var margin = 0.0
        private var rows = 0

        init {
            require((w + 1L) * (h + 1L) <= Int.MAX_VALUE) { "image is too large" }
            workspace.ensureColumns(w)
            columns = workspace.columns
            prefix = workspace.prefix
            val histogram = IntArray(256)
            for (value in pixels) histogram[value.toInt() and 255] += 1
            val total = pixels.size.toDouble()
            val low = percentile(histogram, total, 0.02)
            range = PetalNumerics.max(percentile(histogram, total, 0.995) - low, 8.0)
            floor = (low + 0.2 * range).toInt()
        }

        /** Reset on each sensitivity pass. The first row adds the lower edge. */
        fun start(sensitivity: Double) {
            margin = PetalNumerics.max(sensitivity * range, 5.0)
            // Interior boxes share one area. Tabulate the last passing
            // integer sum for each luma using the original floating-point
            // comparison at the boundary, including exact equality.
            // One sum step changes the mean by at least 1 / 129², so
            // rounding can affect only a neighbour of the estimated cutoff.
            val side = 2 * radius + 1
            val area = (side * side).toDouble()
            for (v in floor + 1..255) {
                if (v <= margin) {
                    cutoffs[v] = -1
                    continue
                }
                val sum = ((v - margin) * area).toInt()
                cutoffs[v] = when {
                    v <= sum / area + margin -> sum - 1
                    v > (sum + 1) / area + margin -> sum + 1
                    else -> sum
                }
            }
            columns.fill(0, 0, w)
            for (y in 0 until minOf(h, radius)) {
                val base = y * w
                for (x in 0 until w) columns[x] += pixels[base + x].toInt() and 255
            }
        }

        private fun beginRow(y: Int) {
            val entering = y + radius
            val leaving = y - radius - 1
            rows = minOf(h, entering + 1) - maxOf(0, y - radius)
            // Most rows have both edges. Update the column window and
            // its prefix in one pass while each new sum is in a register.
            if (entering < h && leaving >= 0) {
                val add = entering * w
                val sub = leaving * w
                var sum = 0
                for (x in 0 until w) {
                    val value = columns[x] + (pixels[add + x].toInt() and 255) - (pixels[sub + x].toInt() and 255)
                    columns[x] = value
                    sum += value
                    prefix[x + 1] = sum
                }
                return
            }
            if (entering < h) {
                val base = entering * w
                for (x in 0 until w) columns[x] += pixels[base + x].toInt() and 255
            }
            if (leaving >= 0) {
                val base = leaving * w
                for (x in 0 until w) columns[x] -= pixels[base + x].toInt() and 255
            }
            var sum = 0
            for (x in 0 until w) {
                sum += columns[x]
                prefix[x + 1] = sum
            }
        }

        val mask = BooleanArray(w)

        fun writeRow(y: Int, out: BooleanArray, offset: Int) {
            beginRow(y)
            val base = y * w
            // The interior uses the precomputed thresholds throughout.
            // Keep clipping and floating-point comparisons at the edges.
            val first = if (rows == 2 * radius + 1 && 2 * radius < w) radius else w
            val end = if (first == w) w else w - radius
            for (x in 0 until first) out[offset + x] = edge(x, base + x)
            for (x in first until end) {
                val value = pixels[base + x].toInt() and 255
                out[offset + x] = prefix[x + radius + 1] - prefix[x - radius] <= cutoffs[value]
            }
            for (x in end until w) out[offset + x] = edge(x, base + x)
        }

        private fun edge(x: Int, index: Int): Boolean {
            val value = pixels[index].toInt() and 255
            if (value <= floor) return false
            val left = maxOf(0, x - radius)
            val right = minOf(w, x + radius + 1)
            val mean = (prefix[right] - prefix[left]).toDouble() / ((right - left) * rows).toDouble()
            return value > mean + margin
        }
    }

    private fun percentile(histogram: IntArray, total: Double, fraction: Double): Double {
        val target = total * fraction
        var seen = 0.0
        for (level in 0 until 256) {
            seen += histogram[level].toDouble()
            if (seen >= target) return level.toDouble()
        }
        return 255.0
    }

    /**
     * Label in row-major order, preserving first-pixel order for each component.
     * During camera scanning, apply the threshold here to avoid an image-sized mask.
     */
    private inline fun label(
        w: Int,
        h: Int,
        workspace: PetalWorkspace,
        beginRow: (Int) -> Unit,
        bright: (Int, Int) -> Boolean,
    ): Int {
        workspace.ensureLabels(w * h)
        val labels = workspace.labels
        var parent = workspace.parent
        parent[0] = 0
        var next = 1
        for (y in 0 until h) {
            beginRow(y)
            val base = y * w
            for (x in 0 until w) {
                val i = base + x
                if (!bright(x, i)) {
                    labels[i] = 0
                    continue
                }
                val left = if (x > 0) labels[i - 1] else 0
                val up = if (y > 0) labels[i - w] else 0
                labels[i] = if (left == 0 && up == 0) {
                    if (next == parent.size) {
                        workspace.growParent(next + 1)
                        parent = workspace.parent
                    }
                    parent[next] = next
                    next += 1
                    next - 1
                } else if (up == 0 || left == up) {
                    left
                } else if (left == 0) {
                    up
                } else {
                    val a = findRoot(parent, left)
                    val b = findRoot(parent, up)
                    val keep = if (a < b) a else b
                    val drop = if (a < b) b else a
                    parent[drop] = keep
                    keep
                }
            }
        }
        // Union links always point to earlier labels. Ascending order
        // resolves every root once before accumulating its pixel moments.
        for (id in 1 until next) parent[id] = parent[parent[id]]
        workspace.ensureComponents(next)
        val area = workspace.area
        val minX = workspace.minX
        val maxX = workspace.maxX
        val minY = workspace.minY
        val maxY = workspace.maxY
        val sumX = workspace.sumX
        val sumY = workspace.sumY
        val sumXX = workspace.sumXX
        val sumYY = workspace.sumYY
        val sumXY = workspace.sumXY
        java.util.Arrays.fill(area, 0, next, 0)
        java.util.Arrays.fill(sumX, 0, next, 0.0)
        java.util.Arrays.fill(sumY, 0, next, 0.0)
        java.util.Arrays.fill(sumXX, 0, next, 0.0)
        java.util.Arrays.fill(sumYY, 0, next, 0.0)
        java.util.Arrays.fill(sumXY, 0, next, 0.0)
        for (y in 0 until h) {
            val base = y * w
            val py = y + 0.5
            for (x in 0 until w) {
                val labelValue = labels[base + x]
                if (labelValue == 0) continue
                val root = parent[labelValue]
                if (area[root] == 0) {
                    minX[root] = x
                    maxX[root] = x
                    minY[root] = y
                }
                area[root] += 1
                if (x < minX[root]) minX[root] = x
                if (x > maxX[root]) maxX[root] = x
                maxY[root] = y
                val px = x + 0.5
                sumX[root] += px
                sumY[root] += py
                sumXX[root] += px * px
                sumYY[root] += py * py
                sumXY[root] += px * py
            }
        }
        // Keep the components with area > 0, in root-label order (in place: target <= source).
        var count = 0
        for (root in 0 until next) {
            if (area[root] == 0) continue
            if (count != root) {
                area[count] = area[root]
                minX[count] = minX[root]
                maxX[count] = maxX[root]
                minY[count] = minY[root]
                maxY[count] = maxY[root]
                sumX[count] = sumX[root]
                sumY[count] = sumY[root]
                sumXX[count] = sumXX[root]
                sumYY[count] = sumYY[root]
                sumXY[count] = sumXY[root]
            }
            count += 1
        }
        return count
    }

    private fun findRoot(parent: IntArray, start: Int): Int {
        var label = start
        while (parent[label] != label) {
            parent[label] = parent[parent[label]]
            label = parent[label]
        }
        return label
    }

    /** Detects blossoms among the first [count] workspace components. */
    private fun blossoms(workspace: PetalWorkspace, count: Int): ArrayList<PetalFinder> {
        val area = workspace.area
        val centroidX = workspace.centroidX
        val centroidY = workspace.centroidY
        for (index in 0 until count) {
            centroidX[index] = workspace.sumX[index] / area[index].toDouble()
            centroidY[index] = workspace.sumY[index] / area[index].toDouble()
        }
        val found = ArrayList<PetalFinder>()
        for (index in 0 until count) {
            val blobArea = area[index]
            if (blobArea < 100) continue
            val width = (workspace.maxX[index] - workspace.minX[index] + 1).toDouble()
            val height = (workspace.maxY[index] - workspace.minY[index] + 1).toDouble()
            val size = PetalNumerics.max(width, height)
            val fill = blobArea.toDouble() / (width * height)
            if (size < 14.0 || !(fill >= 0.45 && fill <= 0.9)) continue
            val ratio = axisRatio(
                blobArea, workspace.sumX[index], workspace.sumY[index],
                workspace.sumXX[index], workspace.sumYY[index], workspace.sumXY[index],
            )
            if (ratio < 0.5) continue
            val x = centroidX[index]
            val y = centroidY[index]
            // isolation: nothing else of substance close by
            val minimumArea = 0.015 * blobArea.toDouble()
            val reach = 0.8 * size
            var crowded = false
            for (other in 0 until count) {
                val otherArea = area[other]
                if (other == index || otherArea < 8 || otherArea.toDouble() < minimumArea) continue
                val dx = centroidX[other] - x
                val dy = centroidY[other] - y
                if (Math.sqrt(dx * dx + dy * dy) < reach) {
                    crowded = true
                    break
                }
            }
            if (!crowded) found += PetalFinder(x, y, size)
        }
        return found
    }

    /**
     * The intensity-weighted centroid of the bright part of the disc of diameter
     * `finder.size` around [finder], or `null` when that disc has less than 20
     * levels of contrast (nothing bright is there).
     */
    private fun centroid(image: PetalLuma, finder: PetalFinder): PetalFinder? {
        val reach = finder.size * 0.5
        // Pixels outside the image are skipped, so only the rows and columns inside it are
        // visited (in the reference order); clamping first keeps the index arithmetic exact.
        val radius = Math.ceil(reach).toLong().coerceIn(-LOOP_LIMIT, LOOP_LIMIT)
        val cx = Math.floor(finder.x).toLong().coerceIn(-LOOP_LIMIT, LOOP_LIMIT)
        val cy = Math.floor(finder.y).toLong().coerceIn(-LOOP_LIMIT, LOOP_LIMIT)
        val width = image.width
        val height = image.height
        val pixels = image.pixels
        val top = maxOf(cy - radius, 0L)
        val bottom = minOf(cy + radius, height - 1L)
        val left = maxOf(cx - radius, 0L)
        val right = minOf(cx + radius, width - 1L)
        // no pixel of the disc is inside the image: no contrast
        if (top > bottom || left > right) return null
        val y0 = top.toInt()
        val y1 = bottom.toInt()
        val x0 = left.toInt()
        val x1 = right.toInt()
        val centre = finder.x.toInt().coerceIn(x0, x1)
        var floor = 255
        var peak = 0
        discRows(finder, reach, centre, x0, x1, y0, y1) { y, first, last ->
            if (floor != 0 || peak != 255) {
                val row = y * width
                for (x in first..last) {
                    val value = pixels[row + x].toInt() and 255
                    if (value < floor) floor = value
                    if (value > peak) peak = value
                }
            }
        }
        if (peak - floor < 20) return null
        val threshold = floor + 0.5 * (peak - floor)
        var sw = 0.0
        var sx = 0.0
        var sy = 0.0
        discRows(finder, reach, centre, x0, x1, y0, y1) { y, first, last ->
            val row = y * width
            val py = y + 0.5
            for (x in first..last) {
                val weight = (pixels[row + x].toInt() and 255) - threshold
                if (weight > 0.0) {
                    sw += weight
                    sx += weight * (x + 0.5)
                    sy += weight * py
                }
            }
        }
        return if (sw > 0.0) PetalFinder(sx / sw, sy / sw, finder.size) else null
    }

    /**
     * A disc intersects a scanline in one interval containing the nearest
     * column [centre]. Walk both ends from the previous row and visit pixels
     * in the original order. The ends expand then contract, so each pass
     * needs O(width + height) square roots and no per-row scratch.
     */
    private inline fun discRows(
        finder: PetalFinder,
        reach: Double,
        centre: Int,
        x0: Int,
        x1: Int,
        y0: Int,
        y1: Int,
        visit: (Int, Int, Int) -> Unit,
    ) {
        var first = centre
        var last = centre
        for (y in y0..y1) {
            val dy = y + 0.5 - finder.y
            val dy2 = dy * dy
            if (!inDisc(centre, finder.x, dy2, reach)) continue
            while (first > x0 && inDisc(first - 1, finder.x, dy2, reach)) first--
            while (first < centre && !inDisc(first, finder.x, dy2, reach)) first++
            while (last < x1 && inDisc(last + 1, finder.x, dy2, reach)) last++
            while (last > centre && !inDisc(last, finder.x, dy2, reach)) last--
            visit(y, first, last)
        }
    }

    // Keep the reference square root at the boundary. Squaring reach
    // instead can drop a pixel when the radius rounds to its distance.
    private fun inDisc(x: Int, cx: Double, dy2: Double, reach: Double): Boolean {
        val dx = x + 0.5 - cx
        return Math.sqrt(dx * dx + dy2) <= reach
    }

    /** Pixel coordinates beyond this are far outside any decodable image. */
    private const val LOOP_LIMIT = 1L shl 31

    /**
     * The finders of the largest size class: lit tiles and merged dots form blob
     * candidates too, but the corner finders are the biggest isolated round blobs in view.
     */
    internal fun strongFinders(finders: List<PetalFinder>): List<PetalFinder> {
        var largest = 0.0
        for (finder in finders) largest = PetalNumerics.max(largest, finder.size)
        return finders.filter { it.size >= 0.55 * largest }
    }

    /**
     * The ten largest candidates, largest first (ties keep discovery order), so that
     * clutter in a busy scene cannot push the real finders out of the set that is combined.
     */
    private fun ranked(finders: List<PetalFinder>): Array<PetalFinder> {
        val ranked = arrayOfNulls<PetalFinder>(minOf(finders.size, MAX_COMBINED))
        var n = 0
        for (candidate in finders) {
            var at = n
            while (at > 0 && PetalNumerics.totalCompare(candidate.size, ranked[at - 1]!!.size) > 0) at -= 1
            if (at >= ranked.size) continue
            for (k in minOf(n, ranked.size - 1) downTo at + 1) ranked[k] = ranked[k - 1]
            ranked[at] = candidate
            if (n < ranked.size) n += 1
        }
        return Array(n) { ranked[it]!! }
    }

    private fun selectTripleFrom(finders: List<PetalFinder>): PetalFinderSet? {
        val ranked = ranked(finders)
        val n = ranked.size
        var bestScore = 0.0
        var best: Array<PetalFinder>? = null
        var bestInferred = -1
        val set = arrayOfNulls<PetalFinder>(3)
        val corner4 = arrayOfNulls<PetalFinder>(4)
        for (a in 0 until n) {
            for (b in a + 1 until n) {
                for (c in b + 1 until n) {
                    set[0] = ranked[a]
                    set[1] = ranked[b]
                    set[2] = ranked[c]
                    var smin = Double.MAX_VALUE
                    var smax = 0.0
                    var sizeSum = -0.0
                    for (finder in set) {
                        smin = PetalNumerics.min(smin, finder!!.size)
                        smax = PetalNumerics.max(smax, finder.size)
                        sizeSum += finder.size
                    }
                    if (smax / smin > 1.9) continue
                    val meanSize = sizeSum / 3.0
                    for (corner in 0 until 3) {
                        val k = set[corner]!!
                        val p = set[(corner + 1) % 3]!!
                        val q = set[(corner + 2) % 3]!!
                        val ux = p.x - k.x
                        val uy = p.y - k.y
                        val vx = q.x - k.x
                        val vy = q.y - k.y
                        val lu = Math.sqrt(ux * ux + uy * uy)
                        val lv = Math.sqrt(vx * vx + vy * vy)
                        if (lu <= 0.0 || lv <= 0.0) continue
                        val legs = PetalNumerics.max(lu, lv) / PetalNumerics.min(lu, lv)
                        val cos = (ux * vx + uy * vy) / (lu * lv)
                        // canvas geometry: side / finder diameter = 880 / 120
                        val ratio = 0.5 * (lu + lv) / meanSize
                        if (legs > 2.0 || Math.abs(cos) > 0.5 || !(ratio >= 4.8 && ratio <= 10.5)) continue
                        val fourth = PetalFinder(p.x + q.x - k.x, p.y + q.y - k.y, meanSize)
                        corner4[0] = k
                        corner4[1] = p
                        corner4[2] = q
                        corner4[3] = fourth
                        val quad = orderClockwise(corner4) ?: continue
                        var inferred = -1
                        for (i in 0 until 4) {
                            if (sameBits(quad[i].x, fourth.x) && sameBits(quad[i].y, fourth.y)) {
                                inferred = i
                                break
                            }
                        }
                        if (inferred < 0) continue
                        val score = (smax / smin - 1.0) + (legs - 1.0) + Math.abs(cos) + Math.abs((ratio - 7.33) / 7.33)
                        if (best == null || score < bestScore) {
                            bestScore = score
                            best = quad
                            bestInferred = inferred
                        }
                    }
                }
            }
        }
        return best?.let { PetalFinderSet(it, bestInferred) }
    }

    private fun sameBits(a: Double, b: Double): Boolean =
        java.lang.Double.doubleToRawLongBits(a) == java.lang.Double.doubleToRawLongBits(b)

    /**
     * A blob of at least 0.3 × the finder size within 0.3 legs of the [missing]
     * corner of [quad] completes it into a seen quad; `null` when there is none
     * or the result is not convex.
     */
    internal fun completeTriple(finders: List<PetalFinder>, quad: Array<PetalFinder>, missing: Int): Array<PetalFinder>? {
        val d = quad[missing]
        fun distance(f: PetalFinder): Double {
            val dx = f.x - d.x
            val dy = f.y - d.y
            return Math.sqrt(dx * dx + dy * dy)
        }
        val leg = 0.5 * (distance(quad[(missing + 1) % 4]) + distance(quad[(missing + 3) % 4]))
        var fourth: PetalFinder? = null
        var nearest = 0.0
        for (finder in finders) {
            if (!(finder.size >= 0.3 * d.size && distance(finder) <= 0.3 * leg)) continue
            val gap = distance(finder)
            // the first of equally near blobs wins (`min_by`)
            if (fourth == null || PetalNumerics.totalCompare(gap, nearest) < 0) {
                fourth = finder
                nearest = gap
            }
        }
        if (fourth == null) return null
        val full = arrayOfNulls<PetalFinder>(4)
        for (i in 0 until 4) full[i] = if (i == missing) fourth else quad[i]
        return orderClockwise(full)
    }

    private fun selectQuadFrom(finders: List<PetalFinder>): Array<PetalFinder>? {
        if (finders.size < 4) return null
        val ranked = ranked(finders)
        val n = ranked.size
        var bestScore = 0.0
        var best: Array<PetalFinder>? = null
        val set = arrayOfNulls<PetalFinder>(4)
        val sides = DoubleArray(4)
        for (a in 0 until n) {
            for (b in a + 1 until n) {
                for (c in b + 1 until n) {
                    for (d in c + 1 until n) {
                        set[0] = ranked[a]
                        set[1] = ranked[b]
                        set[2] = ranked[c]
                        set[3] = ranked[d]
                        var smin = Double.MAX_VALUE
                        var smax = 0.0
                        var sizeSum = -0.0
                        for (finder in set) {
                            smin = PetalNumerics.min(smin, finder!!.size)
                            smax = PetalNumerics.max(smax, finder.size)
                            sizeSum += finder.size
                        }
                        if (smax / smin > 1.9) continue
                        val quad = orderClockwise(set) ?: continue
                        var lmin = Double.MAX_VALUE
                        var lmax = 0.0
                        var sideSum = -0.0
                        for (i in 0 until 4) {
                            val p = quad[i]
                            val q = quad[(i + 1) % 4]
                            val dx = p.x - q.x
                            val dy = p.y - q.y
                            sides[i] = Math.sqrt(dx * dx + dy * dy)
                        }
                        for (side in sides) {
                            lmin = PetalNumerics.min(lmin, side)
                            lmax = PetalNumerics.max(lmax, side)
                            sideSum += side
                        }
                        val meanSize = sizeSum / 4.0
                        // canvas geometry: side / finder diameter = 880 / 120
                        val ratio = (sideSum / 4.0) / meanSize
                        if (lmax / lmin > 2.6 || !(ratio >= 4.8 && ratio <= 10.5)) continue
                        val score = (smax / smin - 1.0) + (lmax / lmin - 1.0) + Math.abs((ratio - 7.33) / 7.33)
                        if (best == null || score < bestScore) {
                            bestScore = score
                            best = quad
                        }
                    }
                }
            }
        }
        return best
    }

    /**
     * Orders four finders clockwise (as displayed, `y` down) starting from the
     * one nearest the top-left of the quadrilateral's bounding box; `null` when
     * they do not form a convex quadrilateral.
     */
    private fun orderClockwise(set: Array<PetalFinder?>): Array<PetalFinder>? {
        val quad = Array(4) { set[it]!! }
        val cx = (quad[0].x + quad[1].x + quad[2].x + quad[3].x) / 4.0
        val cy = (quad[0].y + quad[1].y + quad[2].y + quad[3].y) / 4.0
        val angles = DoubleArray(4) { StrictMath.atan2(quad[it].y - cy, quad[it].x - cx) }
        // Stable insertion sort by angle (atan2 grows clockwise on screen because y points down).
        for (i in 1 until 4) {
            val finder = quad[i]
            val angle = angles[i]
            var j = i - 1
            while (j >= 0 && PetalNumerics.totalCompare(angles[j], angle) > 0) {
                quad[j + 1] = quad[j]
                angles[j + 1] = angles[j]
                j -= 1
            }
            quad[j + 1] = finder
            angles[j + 1] = angle
        }
        for (i in 0 until 4) {
            val o = quad[i]
            val a = quad[(i + 1) % 4]
            val b = quad[(i + 2) % 4]
            if ((a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x) <= 0.0) return null
        }
        var start = 0
        for (i in 1 until 4) {
            if (PetalNumerics.totalCompare(quad[i].x + quad[i].y, quad[start].x + quad[start].y) < 0) start = i
        }
        return Array(4) { quad[(start + it) % 4] }
    }
}
