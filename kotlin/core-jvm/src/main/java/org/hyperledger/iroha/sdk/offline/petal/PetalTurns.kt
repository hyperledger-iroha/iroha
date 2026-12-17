package org.hyperledger.iroha.sdk.offline.petal

import java.util.Arrays

/**
 * The turn layer: data in the way the lit petals point.
 *
 * A field lane tells the decoder exactly which petals of its sector are lit. The first
 * [TURN_CARRIERS] lit petals of the sector, in the fixed pseudo-random [carrierOrder], carry two
 * more bits each: the petal is turned about its own centre by 0°, 45°, 90° or 135° from its
 * outward direction ([turnAngle]). A turned petal stays inside its own cell, so it moves no light
 * toward its neighbours and the field lanes read as before; a camera that resolves the petals'
 * shapes also reads the sector's turn lane.
 *
 * Each turn lane (`T0`–`T3`) starts with an XOR-whitened RS(90, 68) codeword containing
 * four fountain atoms from the repair range (ids from [TURN_ID_BASE], see [turnFirstId]) and a
 * CRC-32C check that binds them to the stream tag, frame and sector of the field lane they ride
 * on ([turnCheck]). Carrier `j` shows bits `2j` and `2j + 1` of the transmitted codeword (most
 * significant bit first) as a Gray-coded position ([turnPosition]). Every four additional lit
 * petals carry one more Reed–Solomon parity byte, up to 16. A sector with fewer than
 * [TURN_CARRIERS] lit petals turns none (about one sector in 60,000).
 *
 * [readTurns] reads the turn lanes of a decoded capture: every carrier's neighbourhood is sampled
 * in the petal's own outward frame, following a smooth correction of the pose fitted to the
 * carriers' centroids; the blur is the one under which the carriers and their lit neighbours
 * explain the image best; and each carrier takes the turn whose (slightly wider) template matches
 * best once its lit neighbours, at their own decided turns, are subtracted.
 *
 * Atom ids are raw unsigned 32-bit patterns. All functions are thread-safe; the reader's tables
 * are built once, on first use. [PetalScanSession] reads the turn lanes of every capture it
 * decodes, once per shown frame, with scratch buffers it reuses.
 */
object PetalTurns {
    /** Turn positions a carrier petal can take. */
    const val TURN_POSITIONS = 4

    /** Bits one carrier shows. */
    const val TURN_BITS = 2

    /** Carrier petals of a sector's core word. */
    const val TURN_CARRIERS = 360

    /** Length of a turn lane's core word in bytes. */
    const val TURN_WORD = TURN_CARRIERS * TURN_BITS / 8

    /** Parity bytes in the core word of a turn lane. */
    const val TURN_PARITY = 22

    /** Data bytes of a turn lane: the atoms, then their check. */
    const val TURN_DATA = TURN_WORD - TURN_PARITY

    /** Atoms carried by each turn lane. */
    const val TURN_ATOMS = 4

    /** Bytes of the check that closes a turn lane's data. */
    const val TURN_CHECK_LEN = 4

    /**
     * Fountain id of the first turn atom of frame 0, `2³¹` as a raw unsigned 32-bit pattern. The
     * field lanes and lane `D` number their atoms from 0 and never come near it.
     */
    const val TURN_ID_BASE = Int.MIN_VALUE

    /** Gaussian blurs (σ in canvas units) the turn reader fits, sharpest first. */
    @JvmField
    val TURN_BLURS: List<Double> = java.util.Collections.unmodifiableList(listOf(1.0, 1.4, 1.9, 2.5, 3.2, 4.0))

    private const val SECTORS = PetalLayout.SECTORS
    private const val ATOM_LEN = PetalLanes.ATOM_LEN

    /** The carrier order of every sector, sector `s` at `[s · 840, (s + 1) · 840)`. */
    private val CARRIER_ORDERS = IntArray(SECTORS * PetalLanes.FIELD_BITS)

    /** The whitening sequence of every turn lane, sector by sector. */
    private val WHITENING = arrayOfNulls<ByteArray>(SECTORS)

    private val CODEC = PetalReedSolomon(TURN_PARITY)

    /** Maximum number of extra parity bytes that can follow the core turn word. */
    const val TURN_EXTRA = 16
    internal const val MAX_WORD = TURN_WORD + TURN_EXTRA
    internal const val MAX_CARRIERS = MAX_WORD * 4
    private val EXTENDED_CODEC = PetalReedSolomon(TURN_PARITY + TURN_EXTRA)

    // Dividing the core symbols by D(x) = ∏(x ⊕ α^j) over the 16 extra locations
    // embeds RS(90,68) in RS(106,68) without changing any displayed core bits.
    private val SCALE = IntArray(TURN_WORD) { i ->
        val x = PetalGf256.exp(MAX_WORD - 1 - i)
        var d = 1
        for (j in 0 until TURN_EXTRA) d = PetalGf256.mul(d, x xor PetalGf256.exp(j))
        d
    }
    private val INVERSE_SCALE = IntArray(TURN_WORD) { PetalGf256.inv(SCALE[it]) }

    init {
        check(TURN_DATA == TURN_ATOMS * ATOM_LEN + TURN_CHECK_LEN)
        check(MAX_CARRIERS <= PetalLanes.FIELD_BITS)
        check(1 shl TURN_BITS == TURN_POSITIONS)
        check(TURN_CARRIERS * TURN_BITS % 8 == 0)
        // Plain loops instead of constructor lambdas, as in `PetalLayout`'s initializer.
        for (sector in 0 until SECTORS) {
            val rng = PetalXorshift32(0x5452_4E30 + sector) // "TRN0" … "TRN3"
            val whitening = ByteArray(MAX_WORD)
            for (index in whitening.indices) whitening[index] = rng.nextByte().toByte()
            WHITENING[sector] = whitening
        }
        for (sector in 0 until SECTORS) {
            val base = sector * PetalLanes.FIELD_BITS
            System.arraycopy(PetalLayout.SECTOR_ORDER, sector * PetalLayout.SECTOR_CELLS, CARRIER_ORDERS, base, PetalLanes.FIELD_BITS)
            val rng = PetalXorshift32(0x4F52_4430 + sector) // "ORD0" … "ORD3"
            for (i in PetalLanes.FIELD_BITS - 1 downTo 1) {
                val j = Integer.remainderUnsigned(rng.nextInt(), i + 1)
                val swap = CARRIER_ORDERS[base + i]
                CARRIER_ORDERS[base + i] = CARRIER_ORDERS[base + j]
                CARRIER_ORDERS[base + j] = swap
            }
        }
    }

    /**
     * The angle (radians, clockwise on screen) by which a petal at turn position [position] is
     * turned from its outward direction: `π · position / 4`.
     */
    @JvmStatic
    fun turnAngle(position: Int): Double = Math.PI * position.toDouble() / TURN_POSITIONS.toDouble()

    /**
     * The two bits a turn position shows: its Gray code `position ^ (position >> 1)`. Neighbouring
     * positions (135° and 0° neighbour too, a petal turned by 180° differing only by its notch)
     * differ in one bit.
     */
    @JvmStatic
    fun turnLabel(position: Int): Int = position xor (position ushr 1)

    /** The turn position that shows the two bits [label] (the inverse of [turnLabel]). */
    @JvmStatic
    fun turnPosition(label: Int): Int = label xor (label ushr 1)

    /**
     * The order in which the lit petals of sector [sector] (`0..3`) become carriers: its codeword
     * cells (the first `8 ×` [PetalLanes.FIELD_WORD] of [PetalLayout.sectorCells]) shuffled by
     * Fisher–Yates with a [PetalXorshift32] seeded `0x4F524430 + sector` ("ORD0" … "ORD3"): for
     * `i` from 839 down to 1, position `i` swaps with position `nextInt() mod (i + 1)` (unsigned).
     */
    @JvmStatic
    fun carrierOrder(sector: Int): IntArray {
        require(sector in 0 until SECTORS) { "sector index out of range" }
        return CARRIER_ORDERS.copyOfRange(sector * PetalLanes.FIELD_BITS, (sector + 1) * PetalLanes.FIELD_BITS)
    }

    /**
     * The carriers of sector [sector] under the lit map [petals] (one flag per field cell): the
     * first [TURN_CARRIERS] lit cells in [carrierOrder], or `null` when fewer are lit.
     */
    @JvmStatic
    fun carriers(petals: BooleanArray, sector: Int): IntArray? {
        return orderedCarriers(petals, sector, TURN_CARRIERS)
    }

    /** All carrier cells in display order, including complete extra parity bytes when they fit. */
    @JvmStatic
    fun physicalCarriers(petals: BooleanArray, sector: Int): IntArray? = orderedCarriers(petals, sector, MAX_CARRIERS)

    private fun orderedCarriers(petals: BooleanArray, sector: Int, limit: Int): IntArray? {
        require(sector in 0 until SECTORS) { "sector index out of range" }
        require(petals.size >= PetalLayout.FIELD_CELLS) { "a lit map has ${PetalLayout.FIELD_CELLS} flags" }
        val chosen = IntArray(limit)
        return when (val count = fillCarriers(petals, sector, chosen, 0, limit)) {
            0 -> null
            limit -> chosen
            else -> chosen.copyOf(count)
        }
    }

    /** Returns the number of carriers in complete bytes, zero if the core would be incomplete. */
    internal fun fillCarriers(
        petals: BooleanArray,
        sector: Int,
        out: IntArray,
        offset: Int,
        limit: Int = MAX_CARRIERS,
    ): Int {
        var count = 0
        val base = sector * PetalLanes.FIELD_BITS
        for (index in base until base + PetalLanes.FIELD_BITS) {
            val cell = CARRIER_ORDERS[index]
            if (!petals[cell]) continue
            out[offset + count] = cell
            count += 1
            if (count == limit) break
        }
        return if (count < TURN_CARRIERS) 0 else count / 4 * 4
    }

    /** Fountain id of the first of the [TURN_ATOMS] atoms the turn lane of [sector] carries in [frame]: `2³¹ + 16 · frame + 4 · sector`. */
    @JvmStatic
    fun turnFirstId(frame: Int, sector: Int): Int {
        PetalStream.checkFrame(frame)
        require(sector in 0 until SECTORS) { "sector index out of range" }
        return TURN_ID_BASE + frame * (SECTORS * TURN_ATOMS) + sector * TURN_ATOMS
    }

    /**
     * The check of a turn lane: CRC-32C over the stream tag, the frame (big-endian), the sector
     * and the [atoms], so a turn lane read under the wrong field lane, frame or stream is refused.
     */
    @JvmStatic
    fun turnCheck(header: PetalLaneHeader, sector: Int, atoms: ByteArray): Int {
        require(sector in 0..0xFF) { "sector must be a byte" }
        return checkOf(header, sector, atoms, 0, atoms.size, ByteArray(4 + atoms.size))
    }

    /** CRC-32C of `tag, frame:u16, sector, atoms[offset until offset + length]`, using [scratch] (at least `4 + length` bytes). */
    private fun checkOf(header: PetalLaneHeader, sector: Int, atoms: ByteArray, offset: Int, length: Int, scratch: ByteArray): Int {
        scratch[0] = header.tag.toByte()
        scratch[1] = (header.frame ushr 8).toByte()
        scratch[2] = header.frame.toByte()
        scratch[3] = sector.toByte()
        System.arraycopy(atoms, offset, scratch, 4, length)
        return PetalCrc32c.compute(scratch, 0, 4 + length)
    }

    /** The data of a turn lane: the [TURN_ATOMS] [atoms] followed by their [turnCheck] (big-endian). */
    @JvmStatic
    fun turnData(header: PetalLaneHeader, sector: Int, atoms: ByteArray): ByteArray {
        require(atoms.size == TURN_ATOMS * ATOM_LEN) { "turn atoms length" }
        val data = atoms.copyOf(TURN_DATA)
        val check = turnCheck(header, sector, atoms)
        for (index in 0 until TURN_CHECK_LEN) data[TURN_ATOMS * ATOM_LEN + index] = (check ushr (24 - 8 * index)).toByte()
        return data
    }

    /** The atoms of turn lane [data] whose check matches [header] and [sector]; `null` otherwise. */
    @JvmStatic
    fun turnPacket(header: PetalLaneHeader, sector: Int, data: ByteArray): PetalAtomPacket? {
        if (data.size != TURN_DATA || sector !in 0 until SECTORS) return null
        if (!checkMatches(header, sector, data, ByteArray(TURN_DATA))) return null
        return PetalAtomPacket(header, turnFirstId(header.frame, sector), data.copyOf(TURN_ATOMS * ATOM_LEN))
    }

    /** Whether the check closing turn lane [data] matches [header] and [sector]. */
    private fun checkMatches(header: PetalLaneHeader, sector: Int, data: ByteArray, scratch: ByteArray): Boolean {
        val check = checkOf(header, sector, data, 0, TURN_ATOMS * ATOM_LEN, scratch)
        for (index in 0 until TURN_CHECK_LEN) {
            if (data[TURN_ATOMS * ATOM_LEN + index] != (check ushr (24 - 8 * index)).toByte()) return false
        }
        return true
    }

    /**
     * The whitening sequence of the turn lane of [sector]: one byte per codeword byte from a
     * [PetalXorshift32] seeded `0x54524E30 + sector` ("TRN0" … "TRN3").
     */
    @JvmStatic
    fun turnWhitening(sector: Int): ByteArray {
        require(sector in 0 until SECTORS) { "sector index out of range" }
        return WHITENING[sector]!!.copyOf(TURN_WORD)
    }

    /** Encodes turn lane [data] (exactly [TURN_DATA] bytes) into the transmitted (whitened) codeword. */
    @JvmStatic
    fun encodeTurnLane(sector: Int, data: ByteArray): ByteArray {
        require(sector in 0 until SECTORS) { "sector index out of range" }
        require(data.size == TURN_DATA) { "turn data length mismatch" }
        val word = CODEC.encode(data)
        val whitening = WHITENING[sector]!!
        for (index in word.indices) word[index] = (word[index].toInt() xor whitening[index].toInt()).toByte()
        return word
    }

    /** Appends whitened parity to [core]. Only the complete bytes that fit are displayed. */
    internal fun extendedWord(sector: Int, core: ByteArray): ByteArray {
        val mask = WHITENING[sector]!!
        val scaled = ByteArray(TURN_DATA) { i ->
            val raw = (core[i].toInt() xor mask[i].toInt()) and 0xFF
            PetalGf256.mul(raw, INVERSE_SCALE[i]).toByte()
        }
        val word = EXTENDED_CODEC.encode(scaled)
        System.arraycopy(core, 0, word, 0, TURN_WORD)
        for (i in TURN_WORD until MAX_WORD) word[i] = (word[i].toInt() xor mask[i].toInt()).toByte()
        return word
    }

    /**
     * Decodes a transmitted turn codeword, returning its data with how many byte positions the
     * Reed–Solomon decoder rewrote ([PetalLaneResult.corrected]). [erasures] lists byte positions
     * the caller distrusts. The check is not verified here (see [turnPacket]).
     *
     * @throws PetalReedSolomonException when the word is malformed or uncorrectable.
     */
    @JvmStatic
    @JvmOverloads
    fun decodeTurnLaneCounted(sector: Int, transmitted: ByteArray, erasures: IntArray = IntArray(0)): PetalLaneResult {
        require(sector in 0 until SECTORS) { "sector index out of range" }
        return decodeOrNull(sector, transmitted, erasures, erasures.size)
            ?: throw PetalReedSolomonException(
                if (transmitted.size != TURN_WORD || !validErasures(erasures)) {
                    PetalReedSolomonException.Reason.INVALID_SHAPE
                } else {
                    PetalReedSolomonException.Reason.UNCORRECTABLE
                },
            )
    }

    private fun validErasures(erasures: IntArray): Boolean {
        if (erasures.size > TURN_PARITY) return false
        val seen = BooleanArray(TURN_WORD)
        for (position in erasures) {
            if (position < 0 || position >= TURN_WORD || seen[position]) return false
            seen[position] = true
        }
        return true
    }

    /** [decodeTurnLaneCounted] without exceptions; uses the first [erasureCount] erasures. */
    internal fun decodeOrNull(sector: Int, transmitted: ByteArray, erasures: IntArray, erasureCount: Int): PetalLaneResult? {
        if (transmitted.size != TURN_WORD) return null
        val whitening = WHITENING[sector]!!
        val word = ByteArray(TURN_WORD) { (transmitted[it].toInt() xor whitening[it].toInt()).toByte() }
        val corrected = CODEC.decodeInPlace(word, erasures, erasureCount)
        if (corrected < 0) return null
        return PetalLaneResult(word.copyOf(TURN_DATA), corrected, erasureCount)
    }

    /** The turn position carrier [index] of the core or extended turn codeword [word] shows. */
    @JvmStatic
    fun carrierPosition(word: ByteArray, index: Int): Int {
        require(word.size >= TURN_WORD && index in 0 until minOf(word.size, MAX_WORD) * 4) { "carrier index out of range" }
        return turnPosition(((word[index / 4].toInt() and 0xFF) ushr (6 - 2 * (index % 4))) and 3)
    }

    /**
     * Reads the turn lanes of the sectors [frame] decoded from [image], except those flagged in
     * [skip] (four flags, sector 0 first).
     *
     * The carriers of every decoded sector are decided (so that each carrier's neighbours are
     * modelled at their own turns), but only the lanes of the sectors not skipped are decoded, and
     * none when the image is too blurred to show turns. A lane passes when its Reed–Solomon
     * codeword decodes, with 0, 2, 5, 7 or 11 of its least confident bytes erased (a byte's
     * confidence is the smallest lead of its four carriers' turns), into data whose [turnCheck]
     * matches its sector's field lane header. If the core fails, try the extended word with
     * missing parity marked as erasures. For directional blur, retries remove the mean score of
     * each position within each of four arcs. A final trial increases neighbour subtraction
     * only when the resulting leads are consistent. Correction and erasure counts exclude the missing
     * suffix. Returns the lane data (atoms and check) per sector:
     * four entries, `null` where no turn lane was read. Sample windows are recycled
     * after each sector. [PetalScanSession] also reuses them across calls.
     */
    @JvmStatic
    @JvmOverloads
    fun readTurns(
        image: PetalLuma,
        frame: PetalDecodedFrame,
        skip: BooleanArray = BooleanArray(SECTORS),
    ): List<PetalLaneResult?> {
        require(skip.size == SECTORS) { "skip has one flag per sector" }
        val results = arrayOfNulls<PetalLaneResult>(SECTORS)
        PetalTurnReader().read(image, frame, skip, results)
        return java.util.Collections.unmodifiableList(results.toList())
    }

    /**
     * What [readTurns] decides for every carrier of the sectors [frame] decoded, before any
     * Reed–Solomon correction and whatever the blur, for diagnostics; `null` when no decoded
     * sector has carriers.
     */
    @JvmStatic
    fun observedTurns(image: PetalLuma, frame: PetalDecodedFrame): PetalObservedTurns? =
        PetalTurnReader().observe(image, frame)

    /**
     * The turn reader's blurred petal template for blur [blur] (an index into [TURN_BLURS]) at a
     * point of the unturned petal's own frame ([along] its axis, [across] it): what conformance
     * tests compare an SDK's tables with.
     */
    @JvmStatic
    fun turnTemplate(blur: Int, along: Double, across: Double): Double {
        require(blur in TURN_BLURS.indices) { "blur index out of range" }
        return PetalTurnTables.at(blur * PetalTurnTables.TEMPLATE_CELLS, along, across)
    }

    /**
     * Tries the core first, then the available extension. An incomplete suffix of the
     * extended word is a known erasure on every attempt and costs no confidence budget.
     */
    internal fun decodeTurnWord(
        sector: Int,
        header: PetalLaneHeader,
        word: ByteArray,
        length: Int,
        confidence: DoubleArray,
        order: IntArray,
        trial: ByteArray,
        checkScratch: ByteArray,
    ): PetalLaneResult? {
        // Build a stable ranking, extending it only after the core fails.
        rankBytes(order, confidence, 0, TURN_WORD)
        for (erasures in CORE_SCHEDULE) {
            System.arraycopy(word, 0, trial, 0, TURN_WORD)
            for (index in 0 until erasures) trial[order[index]] = 0
            val result = decodeOrNull(sector, trial, order, erasures) ?: continue
            if (checkMatches(header, sector, result.dataView, checkScratch)) return result
        }
        if (length <= TURN_WORD) return null

        return decodeExtension(sector, header, word, length, confidence, order, checkScratch, TurnTrial.EXTENDED)
    }

    internal enum class TurnTrial { EXTENDED, CENTERED, SHARPENED }

    /** Only the original extension can reuse the confidence ranking of the core. */
    internal fun decodeExtension(
        sector: Int,
        header: PetalLaneHeader,
        word: ByteArray,
        length: Int,
        confidence: DoubleArray,
        order: IntArray,
        checkScratch: ByteArray,
        trial: TurnTrial,
    ): PetalLaneResult? {
        rankBytes(order, confidence, if (trial == TurnTrial.EXTENDED) TURN_WORD else 0, length)
        val mask = WHITENING[sector]!!
        val scaled = ByteArray(MAX_WORD)
        for (i in 0 until length) {
            val raw = (word[i].toInt() xor mask[i].toInt()) and 0xFF
            scaled[i] = (if (i < TURN_WORD) PetalGf256.mul(raw, INVERSE_SCALE[i]) else raw).toByte()
        }
        val missing = MAX_WORD - length
        val nsym = length - TURN_DATA
        val erased = IntArray(missing + nsym / 2)
        for (i in 0 until missing) erased[i] = length + i
        System.arraycopy(order, 0, erased, missing, nsym / 2)
        val schedule = when (trial) {
            TurnTrial.EXTENDED -> intArrayOf(0, nsym / 8, nsym / 4, nsym / 3, nsym / 2)
            TurnTrial.CENTERED -> intArrayOf(0, nsym / 4, nsym / 2)
            TurnTrial.SHARPENED -> intArrayOf(nsym / 4)
        }
        for (count in schedule) {
            val extended = scaled.copyOf()
            for (i in 0 until count) extended[order[i]] = 0
            val corrected = EXTENDED_CODEC.decodeInPlace(extended, erased, missing + count)
            if (corrected < 0) continue
            val data = ByteArray(TURN_DATA) { i -> PetalGf256.mul(extended[i].toInt() and 0xFF, SCALE[i]).toByte() }
            if (checkMatches(header, sector, data, checkScratch)) {
                return PetalLaneResult(data, maxOf(0, corrected - missing), count)
            }
        }
        return null
    }

    private val CORE_SCHEDULE = intArrayOf(0, TURN_PARITY / 8, TURN_PARITY / 4, TURN_PARITY / 3, TURN_PARITY / 2)

    private fun rankBytes(order: IntArray, confidence: DoubleArray, start: Int, end: Int) {
        for (i in start until end) {
            val key = confidence[i]
            var j = i - 1
            while (j >= 0 && PetalNumerics.totalCompare(confidence[order[j]], key) > 0) {
                order[j + 1] = order[j]
                j -= 1
            }
            order[j + 1] = i
        }
    }
}

/** What the turn reader decided for one capture (see [PetalTurns.observedTurns]). */
class PetalObservedTurns internal constructor(
    /** The blur (Gaussian σ in canvas units) that fits the carriers best. */
    val blur: Double,
    /** Every carrier of the decoded sectors, sector by sector in carrier order. */
    val carriers: List<PetalObservedCarrier>,
)

/** One carrier petal as the turn reader saw it. */
class PetalObservedCarrier internal constructor(
    /** Field cell index (`0..3375`). */
    val cell: Int,
    /** The turn position (`0..3`) decided for it. */
    val position: Int,
    /** How far that position's score led the runner-up's. */
    val lead: Double,
) {
    override fun toString(): String = "PetalObservedCarrier(cell=$cell, position=$position, lead=$lead)"
}

/**
 * The turn reader's fixed tables, built once on first use (class initialisation is lazy and
 * thread-safe): the window grid and its weights, the six blurred petal templates, the weighted
 * kernel of every turn position under every blur, and the near neighbours of every field cell.
 */
internal object PetalTurnTables {
    /** Half the side, in canvas units, of the square a petal template is tabulated over. */
    const val TEMPLATE_HALF = 9.0

    /** Template table step in canvas units. */
    const val TEMPLATE_STEP = 0.25

    /** Template table side in steps. */
    const val TEMPLATE_SIDE = 73

    /** Cells of one template table. */
    const val TEMPLATE_CELLS = TEMPLATE_SIDE * TEMPLATE_SIDE

    /** The window of a carrier is sampled every canvas unit over ±[GRID_HALF] units in its own frame. */
    const val GRID_HALF = 6

    /** Window side in samples. */
    const val GRID_SIDE = 2 * GRID_HALF + 1

    /** Samples of one window. */
    const val POINTS = GRID_SIDE * GRID_SIDE

    /** σ in canvas units of the Gaussian that weights the window. */
    const val WINDOW_SIGMA = 3.6

    /** Lit petals within this distance of a carrier are modelled as its neighbours. */
    const val NEIGHBOUR_DISTANCE = 19.0

    /**
     * A neighbour's template is added or subtracted within this distance of its centre. Radially
     * adjacent cell centres are 11 units apart and the window grid is integral, so a whole number
     * here would put grid points exactly on the boundary, where the last bit of a platform's `sin`
     * and `cos` decides.
     */
    const val NEIGHBOUR_REACH = 9.5

    /** [PetalTurns.TURN_BLURS] as an array. */
    val BLURS = PetalTurns.TURN_BLURS.toDoubleArray()

    /** Sine and cosine of every turn angle. */
    val TURN_SIN = DoubleArray(PetalTurns.TURN_POSITIONS)
    val TURN_COS = DoubleArray(PetalTurns.TURN_POSITIONS)

    /** The window grid, along the outward direction fastest: `a`, `b` and the weight of every sample. */
    val GRID_A = DoubleArray(POINTS)
    val GRID_B = DoubleArray(POINTS)
    val GRID_W = DoubleArray(POINTS)

    // The first centroid pass starts at the origin on both axes.
    private const val CENTROID_SIGMA = 2.6
    const val CENTROID_DENOMINATOR = 2.0 * CENTROID_SIGMA * CENTROID_SIGMA
    val INITIAL_WEIGHTS = DoubleArray(GRID_SIDE) { i ->
        val t = (i - GRID_HALF).toDouble()
        StrictMath.exp(-t * t / CENTROID_DENOMINATOR)
    }

    /** The six templates back to back, [TEMPLATE_CELLS] each (row `j` across, column `i` along). */
    val TEMPLATES = DoubleArray(BLURS.size * TEMPLATE_CELLS)

    /**
     * The template of turn position `p` under blur `σ` on the window grid, turned by `π·p/4`, at
     * `[(σ · 4 + p) · POINTS, … + POINTS)`: the model of a carrier at its own turn.
     */
    val TURNED = DoubleArray(BLURS.size * PetalTurns.TURN_POSITIONS * POINTS)

    /** The kernel of turn position `p` under blur `σ`, the grid weights times [TURNED], at the same offsets. */
    val KERNELS = DoubleArray(BLURS.size * PetalTurns.TURN_POSITIONS * POINTS)

    /**
     * The cells within [NEIGHBOUR_DISTANCE] of every field cell (itself excluded), in index order,
     * at `NEAR_START[c] until NEAR_START[c + 1]`: the other cell, its centre in this cell's outward
     * frame (`along`, `across`) and its outward direction relative to this cell's.
     */
    val NEAR_START = IntArray(PetalLayout.FIELD_CELLS + 1)
    val NEAR_CELL: ShortArray
    val NEAR_ALONG: DoubleArray
    val NEAR_ACROSS: DoubleArray
    val NEAR_ROTATION: ShortArray
    val ROTATION_SIN: DoubleArray
    val ROTATION_COS: DoubleArray
    val NEAR_SPANS: ByteArray

    init {
        for (position in 0 until PetalTurns.TURN_POSITIONS) {
            val angle = PetalTurns.turnAngle(position)
            TURN_SIN[position] = StrictMath.sin(angle)
            TURN_COS[position] = StrictMath.cos(angle)
        }
        var at = 0
        for (b in -GRID_HALF..GRID_HALF) {
            for (a in -GRID_HALF..GRID_HALF) {
                val x = a.toDouble()
                val y = b.toDouble()
                GRID_A[at] = x
                GRID_B[at] = y
                GRID_W[at] = StrictMath.exp(-(x * x + y * y) / (2.0 * WINDOW_SIGMA * WINDOW_SIGMA))
                at += 1
            }
        }
        // The coverage of every table cell by the unturned petal (4 × 4 samples per cell); it is
        // the same for every blur. The samples of a cell lie within an eighth of a unit of its
        // centre, so a cell whose centre is that far outside the petal's bounding box is empty.
        val side = TEMPLATE_SIDE
        val cover = DoubleArray(TEMPLATE_CELLS)
        val reachAlong = PetalLayout.PETAL_HALF_LENGTH_EXACT + TEMPLATE_STEP / 2.0
        val reachAcross = PetalLayout.PETAL_HALF_WIDTH_EXACT + TEMPLATE_STEP / 2.0
        for (j in 0 until side) {
            for (i in 0 until side) {
                val along = -TEMPLATE_HALF + i.toDouble() * TEMPLATE_STEP
                val across = -TEMPLATE_HALF + j.toDouble() * TEMPLATE_STEP
                if (Math.abs(along) > reachAlong || Math.abs(across) > reachAcross) continue
                var hits = 0
                for (sj in 0 until 4) {
                    for (si in 0 until 4) {
                        val da = (si.toDouble() - 1.5) * TEMPLATE_STEP / 4.0
                        val dc = (sj.toDouble() - 1.5) * TEMPLATE_STEP / 4.0
                        if (PetalLayout.petalLit(along + da, across + dc, 0.0, 1.0)) hits += 1
                    }
                }
                cover[j * side + i] = hits.toDouble() / 16.0
            }
        }
        val rows = DoubleArray(TEMPLATE_CELLS)
        for ((index, sigma) in BLURS.withIndex()) {
            // blurred by a Gaussian of σ truncated at 3σ: rows, then columns; taps outside the
            // table count as zero, and the kernel is normalised by its full sum
            val radius = Math.ceil(3.0 * sigma / TEMPLATE_STEP).toInt()
            val taps = DoubleArray(2 * radius + 1)
            var norm = -0.0
            for (t in taps.indices) {
                val k = (t - radius).toDouble() * TEMPLATE_STEP
                taps[t] = StrictMath.exp(-(k * k) / (2.0 * sigma * sigma))
                norm += taps[t]
            }
            blur(cover, rows, taps, radius, norm, true)
            blur(rows, TEMPLATES, taps, radius, norm, false, index * TEMPLATE_CELLS)
        }
        for (blur in BLURS.indices) {
            val template = blur * TEMPLATE_CELLS
            for (position in 0 until PetalTurns.TURN_POSITIONS) {
                val sin = TURN_SIN[position]
                val cos = TURN_COS[position]
                val kernel = (blur * PetalTurns.TURN_POSITIONS + position) * POINTS
                for (g in 0 until POINTS) {
                    val a = GRID_A[g]
                    val b = GRID_B[g]
                    TURNED[kernel + g] = at(template, a * cos + b * sin, -a * sin + b * cos)
                    KERNELS[kernel + g] = GRID_W[g] * TURNED[kernel + g]
                }
            }
        }
        // Bands are 11 units apart, so only adjacent bands can be within 19 units.
        var cells = ShortArray(PetalLayout.FIELD_CELLS * 8)
        var along = DoubleArray(cells.size)
        var across = DoubleArray(cells.size)
        var angles = DoubleArray(cells.size)
        var count = 0
        val limit = NEIGHBOUR_DISTANCE * NEIGHBOUR_DISTANCE
        val xs = PetalLayout.CELL_X
        val ys = PetalLayout.CELL_Y
        for (cell in 0 until PetalLayout.FIELD_CELLS) {
            val x = xs[cell]
            val y = ys[cell]
            val angle = PetalLayout.CELL_ANGLE[cell]
            val sin = PetalLayout.CELL_SIN[cell]
            val cos = PetalLayout.CELL_COS[cell]
            val band = PetalLayout.CELL_BAND[cell]
            val first = PetalLayout.BAND_OFFSETS[maxOf(band - 1, 0)]
            val last = PetalLayout.BAND_OFFSETS[minOf(band + 2, PetalLayout.BAND_COUNT)]
            NEAR_START[cell] = count
            for (other in first until last) {
                if (other == cell) continue
                val dx = xs[other] - x
                val dy = ys[other] - y
                if (dx * dx + dy * dy > limit) continue
                if (count == cells.size) {
                    cells = cells.copyOf(2 * count)
                    along = along.copyOf(2 * count)
                    across = across.copyOf(2 * count)
                    angles = angles.copyOf(2 * count)
                }
                cells[count] = other.toShort()
                along[count] = dx * cos + dy * sin
                across[count] = -dx * sin + dy * cos
                angles[count] = PetalLayout.CELL_ANGLE[other] - angle
                count += 1
            }
        }
        NEAR_START[PetalLayout.FIELD_CELLS] = count
        NEAR_CELL = cells.copyOf(count)
        NEAR_ALONG = along.copyOf(count)
        NEAR_ACROSS = across.copyOf(count)
        NEAR_SPANS = neighbourSpans(NEAR_ALONG, NEAR_ACROSS)
        // Many neighbours have bit-identical relative angles. Index those angles once and
        // tabulate each possible rotation exactly as the reader would evaluate it. Applying
        // angle-addition identities here would round the model's samples differently.
        val unique = angles.copyOf(count)
        Arrays.sort(unique)
        var size = 0
        for (angle in unique) {
            if (size == 0 || java.lang.Double.compare(unique[size - 1], angle) != 0) unique[size++] = angle
        }
        check(size <= Short.MAX_VALUE)
        NEAR_ROTATION = ShortArray(count) {
            Arrays.binarySearch(unique, 0, size, angles[it]).toShort()
        }
        ROTATION_SIN = DoubleArray(size * PetalTurns.TURN_POSITIONS)
        ROTATION_COS = DoubleArray(ROTATION_SIN.size)
        for (i in 0 until size) {
            for (turn in 0 until PetalTurns.TURN_POSITIONS) {
                val angle = unique[i] + PetalTurns.turnAngle(turn)
                val index = i * PetalTurns.TURN_POSITIONS + turn
                ROTATION_SIN[index] = StrictMath.sin(angle)
                ROTATION_COS[index] = StrictMath.cos(angle)
            }
        }
    }

    private fun neighbourSpans(along: DoubleArray, across: DoubleArray): ByteArray {
        // One byte per row packs the first and exclusive last columns of
        // the circular support. The first byte bounds the nonempty rows.
        check(GRID_SIDE < 16)
        val spans = ByteArray(along.size * (GRID_SIDE + 1))
        val reachSquared = NEIGHBOUR_REACH * NEIGHBOUR_REACH
        for (near in along.indices) {
            val at = near * (GRID_SIDE + 1)
            val x = along[near]
            val y = across[near]
            val gap = maxOf(0.0, Math.abs(x) - GRID_HALF)
            val gapSquared = gap * gap
            var firstRow = GRID_SIDE
            var lastRow = 0
            for (b in 0 until GRID_SIDE) {
                val ub = b - GRID_HALF - y
                val ubSquared = ub * ub
                if (gapSquared + ubSquared > reachSquared) continue
                // Round both ends of the chord to the nearest column. Each
                // end may be one sample outside. Keep the original squared
                // distance test authoritative, even at an integral endpoint.
                val radius = Math.sqrt(reachSquared - ubSquared)
                var first = maxOf(0, (x + GRID_HALF + 0.5 - radius).toInt())
                var last = minOf(GRID_SIDE - 1, (x + GRID_HALF + 0.5 + radius).toInt())
                val left = first - GRID_HALF - x
                val right = last - GRID_HALF - x
                if (left * left + ubSquared > reachSquared) first += 1
                if (right * right + ubSquared > reachSquared) last -= 1
                if (first > last) continue
                if (firstRow == GRID_SIDE) firstRow = b
                lastRow = b + 1
                spans[at + 1 + b] = (first or ((last + 1) shl 4)).toByte()
            }
            spans[at] = (firstRow or (lastRow shl 4)).toByte()
        }
        return spans
    }

    /**
     * One blur pass of a template table: along rows (`i`) or along columns (`j`), into
     * `out[outOffset …]`. Taps run in order over the cells inside the table (the others count as
     * zero); a row of zeros blurs along itself to zeros.
     */
    private fun blur(
        source: DoubleArray,
        out: DoubleArray,
        taps: DoubleArray,
        radius: Int,
        norm: Double,
        rows: Boolean,
        outOffset: Int = 0,
    ) {
        val side = TEMPLATE_SIDE
        for (j in 0 until side) {
            if (rows) {
                var empty = true
                for (i in 0 until side) if (source[j * side + i] != 0.0) empty = false
                if (empty) {
                    Arrays.fill(out, outOffset + j * side, outOffset + (j + 1) * side, 0.0)
                    continue
                }
            }
            for (i in 0 until side) {
                val centre = if (rows) i else j
                val first = maxOf(0, radius - centre)
                val last = minOf(taps.size - 1, radius + side - 1 - centre)
                val step = if (rows) 1 else side
                var at = j * side + i + (first - radius) * step
                var sum = 0.0
                for (t in first..last) {
                    sum += taps[t] * source[at]
                    at += step
                }
                out[outOffset + j * side + i] = sum / norm
            }
        }
    }

    /** The template at `TEMPLATES[template …]` at a point of the petal's own frame (bilinear; zero outside the table). */
    fun at(template: Int, along: Double, across: Double): Double {
        val x = (along + TEMPLATE_HALF) / TEMPLATE_STEP
        val y = (across + TEMPLATE_HALF) / TEMPLATE_STEP
        val last = (TEMPLATE_SIDE - 1).toDouble()
        if (!(x >= 0.0 && y >= 0.0 && x < last && y < last)) return 0.0
        val i = x.toInt()
        val j = y.toInt()
        val fx = x - i.toDouble()
        val fy = y - j.toDouble()
        val t = TEMPLATES
        val row = template + j * TEMPLATE_SIDE + i
        val top = t[row] * (1.0 - fx) + t[row + 1] * fx
        val bottom = t[row + TEMPLATE_SIDE] * (1.0 - fx) + t[row + TEMPLATE_SIDE + 1] * fx
        return top * (1.0 - fy) + bottom * fy
    }
}

/**
 * The turn reader with its scratch buffers (`decide_turns` and `read_turns` of the reference):
 * sample windows are allocated on demand and recycled across sectors and captures.
 * Not thread-safe: one reader per decoding thread (a [PetalWorkspace] holds one).
 */
internal class PetalTurnReader {
    private companion object {
        const val SECTORS = PetalLayout.SECTORS
        const val CARRIERS = PetalTurns.MAX_CARRIERS
        const val POINTS = PetalTurnTables.POINTS
        const val SIDE = PetalTurnTables.GRID_SIDE
        const val HALF = PetalTurnTables.GRID_HALF

        /** From this fitted blur on (3.2 units), the camera cannot resolve the turns and the reader stops. */
        const val BLUR_LIMIT = 4

        /** The warp and the blur are fitted on every this-many-th carrier. */
        const val SAMPLE_STEP = 17

        /** The 17th smallest of a window's 169 samples (its 10th percentile) becomes 0 … */
        const val LOW_RANK = POINTS / 10

        /** … and its 166th smallest (its 98th percentile) becomes 1. */
        const val HIGH_RANK = POINTS * 98 / 100

        /** Bins of the sample counts of [normalise]: one per grey level. */
        const val BINS = 256
    }

    private val lit = BooleanArray(PetalLayout.FIELD_CELLS)
    private val headers = arrayOfNulls<PetalLaneHeader>(SECTORS)
    private val rangeStart = IntArray(SECTORS)
    private val rangeSize = IntArray(SECTORS)
    private val carrierCells = IntArray(SECTORS * CARRIERS)
    private var carrierCount = 0
    private val carrierOf = IntArray(PetalLayout.FIELD_CELLS)
    // One live slot per sampled carrier. A carrier can be sampled ahead
    // of its sector if a neighbour or the blur fit needs its position.
    private val windows = arrayOfNulls<DoubleArray>(SECTORS * CARRIERS)
    private val spareWindows = java.util.ArrayDeque<DoubleArray>()

    /** Number of reusable sample buffers between captures. */
    internal val cachedWindows: Int get() = spareWindows.size

    private var image: PetalLuma? = null
    private var pose: PetalPose? = null
    private val scratch = DoubleArray(POINTS)
    private val candidates = Array(PetalTurns.TURN_BLURS.size) { IntArray(SECTORS * CARRIERS) }
    private var positions = candidates[0]
    private val leads = DoubleArray(SECTORS * CARRIERS)
    private val finalScores = DoubleArray(SECTORS * CARRIERS * PetalTurns.TURN_POSITIONS)
    private val sharpenedScores = DoubleArray(CARRIERS * PetalTurns.TURN_POSITIONS)
    private val arcs = IntArray(CARRIERS)
    private val arcCounts = IntArray(4)
    private val arcMeans = DoubleArray(4 * PetalTurns.TURN_POSITIONS)
    private var fitted = 0

    /** The lead of the last [decide]. */
    internal var lead = 0.0
        private set

    // normalise
    private val bins = IntArray(BINS)
    // Each bin links its samples in reverse grid order. Its count bounds traversal,
    // so heads and links need no clearing between windows.
    private val heads = IntArray(BINS)
    private val next = IntArray(POINTS)
    private val binMembers = DoubleArray(POINTS)

    // pose, centroid and warp
    private val point = DoubleArray(6)
    private val alongWeights = DoubleArray(SIDE)
    private val acrossWeights = DoubleArray(SIDE)
    private var centroidA = 0.0
    private var centroidB = 0.0
    private val sampledX = DoubleArray((SECTORS * CARRIERS + SAMPLE_STEP - 1) / SAMPLE_STEP)
    private val sampledY = DoubleArray(sampledX.size)
    private val offsetsX = DoubleArray(sampledX.size)
    private val offsetsY = DoubleArray(sampledX.size)
    private val monomials = DoubleArray(10)
    private val normal = Array(10) { DoubleArray(12) }
    private val energies = DoubleArray(sampledX.size)
    private val fitX = DoubleArray(10)
    private val fitY = DoubleArray(10)

    // codewords
    private val word = ByteArray(PetalTurns.MAX_WORD)
    private val confidence = DoubleArray(PetalTurns.MAX_WORD)
    private val order = IntArray(PetalTurns.MAX_WORD)
    private val trial = ByteArray(PetalTurns.TURN_WORD)
    private val checkScratch = ByteArray(PetalTurns.TURN_DATA)

    /** [PetalTurns.readTurns] into [results] (four entries, cleared first). */
    fun read(image: PetalLuma, frame: PetalDecodedFrame, skip: BooleanArray, results: Array<PetalLaneResult?>) {
        Arrays.fill(results, null)
        var need = 0
        for (sector in 0 until SECTORS) if (!skip[sector]) need = need or (1 shl sector)
        decideTurns(image, frame, need, results)
    }

    private fun decodeSector(sector: Int, header: PetalLaneHeader, start: Int): PetalLaneResult? {
        Arrays.fill(word, 0.toByte())
        Arrays.fill(confidence, Double.MAX_VALUE)
        for (j in 0 until rangeSize[sector]) {
            val label = PetalTurns.turnLabel(positions[start + j])
            word[j / 4] = (word[j / 4].toInt() or (label shl (6 - 2 * (j % 4)))).toByte()
            confidence[j / 4] = PetalNumerics.min(confidence[j / 4], leads[start + j])
        }
        return PetalTurns.decodeTurnWord(
            sector, header, word, rangeSize[sector] / 4, confidence, order, trial, checkScratch,
        ) ?: recoverCentered(sector, header, carrierCells, finalScores, start, rangeSize[sector])
            ?: recoverSharpened(sector, header, start, rangeSize[sector])
    }

    /**
     * Only a failed sector needs the scores before neighbour subtraction. Recompute them
     * from the retained windows at the same blur, with a single sector of scratch. No
     * pixels are resampled and no corrected positions or raw leads change.
     */
    private fun recoverSharpened(sector: Int, header: PetalLaneHeader, start: Int, count: Int): PetalLaneResult? {
        val blur = minOf(fitted + 1, PetalTurns.TURN_BLURS.size - 1)
        for (i in 0 until count) {
            val index = start + i
            decide(windows[index]!!, 0, blur, sharpenedScores, 4 * i, positionOnly = true)
            for (k in 0 until 4) {
                val at = 4 * i + k
                sharpenedScores[at] = 1.875 * finalScores[4 * index + k] - 0.875 * sharpenedScores[at]
            }
        }
        return recoverCentered(sector, header, carrierCells, sharpenedScores, start, count, sharpened = true)
    }

    /**
     * Directional blur can favour a particular turn over a short arc. Remove each
     * position's mean score within the arc, leaving the raw decisions and fit intact.
     */
    internal fun recoverCentered(
        sector: Int,
        header: PetalLaneHeader,
        cells: IntArray,
        scores: DoubleArray,
        start: Int,
        count: Int,
        sharpened: Boolean = false,
    ): PetalLaneResult? {
        val scoreStart = if (sharpened) 0 else start
        Arrays.fill(arcCounts, 0)
        Arrays.fill(arcMeans, 0.0)
        for (i in 0 until count) {
            val cell = cells[start + i]
            val band = PetalLayout.CELL_BAND[cell]
            val slot = PetalLayout.CELL_SLOT[cell]
            val arc = ((2 * slot + band % 2) * 8 / PetalLayout.bandSlots(band)) % 4
            arcs[i] = arc
            arcCounts[arc] += 1
            for (k in 0 until 4) arcMeans[4 * arc + k] += scores[4 * (scoreStart + i) + k]
        }
        for (k in arcMeans.indices) arcMeans[k] /= maxOf(1, arcCounts[k / 4]).toDouble()
        Arrays.fill(word, 0.toByte())
        Arrays.fill(confidence, Double.MAX_VALUE)
        var sum = 0.0
        var squared = 0.0
        for (i in 0 until count) {
            val at = 4 * (scoreStart + i)
            val mean = 4 * arcs[i]
            val position = pickTurn(
                scores[at] - arcMeans[mean], scores[at + 1] - arcMeans[mean + 1],
                scores[at + 2] - arcMeans[mean + 2], scores[at + 3] - arcMeans[mean + 3],
            )
            val label = PetalTurns.turnLabel(position)
            word[i / 4] = (word[i / 4].toInt() or (label shl (6 - 2 * (i % 4)))).toByte()
            confidence[i / 4] = PetalNumerics.min(confidence[i / 4], lead)
            if (sharpened) {
                sum += lead
                squared += lead * lead
            }
        }
        // The extra subtraction can also amplify noise. Require consistent leads
        // before spending the final Reed–Solomon attempt.
        if (sharpened && !(sum > 0.0 && 4.0 * sum * sum >= 3.0 * count * squared)) return null
        val mode = if (sharpened) PetalTurns.TurnTrial.SHARPENED else PetalTurns.TurnTrial.CENTERED
        return PetalTurns.decodeExtension(sector, header, word, count / 4, confidence, order, checkScratch, mode)
    }

    /** [PetalTurns.observedTurns]. */
    fun observe(image: PetalLuma, frame: PetalDecodedFrame): PetalObservedTurns? {
        if (!decideTurns(image, frame, (1 shl SECTORS) - 1, null)) return null
        val carriers = ArrayList<PetalObservedCarrier>(carrierCount)
        for (index in 0 until carrierCount) carriers += PetalObservedCarrier(carrierCells[index], positions[index], leads[index])
        return PetalObservedTurns(PetalTurnTables.BLURS[fitted], java.util.Collections.unmodifiableList(carriers))
    }

    /**
     * Decides the turn of every carrier of the sectors [frame] decoded, when a sector whose bit is
     * set in [need] has carriers. When [results] is supplied, stop at [BLUR_LIMIT]
     * and decode each requested sector as soon as its turns are known.
     * Returns whether it decided: the turns are then in [positions] and [leads], sector by sector
     * from [rangeStart], and the fitted blur in [fitted].
     *
     * 1. The lit petals of the decoded sectors come from their field lanes, and the carriers of
     *    each from [PetalTurns.physicalCarriers].
     * 2. The pose's smooth error: for every carrier in steps of [SAMPLE_STEP], the window is
     *    sampled at its cell centre and normalised, and its centroid turned into a canvas offset;
     *    a cubic fitted to the offsets over the canvas moves every carrier's window, which is then
     *    sampled and normalised.
     * 3. The blur: for every carrier in steps of [SAMPLE_STEP], the model of the petal at its best
     *    turn plus its lit neighbours at theirs (each decided on its own window, unturned when it
     *    carries nothing) is correlated with the window, weighted by the window Gaussian; the blur
     *    with the largest sum fits best.
     * 4. With the next wider blur's kernels, correct each carrier in order by subtracting
     *    its lit neighbours at their latest turns. Compute an uncorrected turn only when
     *    a preceding carrier needs it.
     */
    private fun decideTurns(image: PetalLuma, frame: PetalDecodedFrame, need: Int, results: Array<PetalLaneResult?>?): Boolean {
        if (image.width <= 0 || image.height <= 0) return false
        // the lit petals of every sector that decoded
        Arrays.fill(lit, false)
        Arrays.fill(headers, null)
        for (sector in 0 until SECTORS) {
            val data = frame.fields[sector]?.dataView ?: continue
            if (data.size != PetalLanes.FIELD_DATA) continue
            headers[sector] = PetalLaneHeader(data[0].toInt() and 0xFF, ((data[1].toInt() and 0xFF) shl 8) or (data[2].toInt() and 0xFF))
            val word = PetalLanes.encodeLane(PetalLane.field(sector), data)
            val base = sector * PetalLayout.SECTOR_CELLS
            for (bit in 0 until PetalLanes.FIELD_BITS) {
                lit[PetalLayout.SECTOR_ORDER[base + bit]] = ((word[bit / 8].toInt() ushr (7 - bit % 8)) and 1) == 1
            }
        }
        // the carriers of every decoded sector, sector by sector in carrier order
        carrierCount = 0
        var correctionEnd = 0
        for (sector in 0 until SECTORS) {
            rangeStart[sector] = -1
            if (headers[sector] == null) continue
            val size = PetalTurns.fillCarriers(lit, sector, carrierCells, carrierCount)
            if (size > 0) {
                rangeStart[sector] = carrierCount
                rangeSize[sector] = size
                carrierCount += size
                if (need and (1 shl sector) != 0) correctionEnd = carrierCount
            }
        }
        if (correctionEnd == 0) return false
        val count = carrierCount
        Arrays.fill(carrierOf, -1)
        for (index in 0 until count) carrierOf[carrierCells[index]] = index
        try {
            this.image = image
            this.pose = frame.pose
            return decideCarriers(image, frame.pose, count, correctionEnd, need, results)
        } finally {
            // A failed blur fit or an early stop can leave sampled windows
            // outside the completed sectors. Never carry them into another image.
            recycle(0, count)
            // the reader outlives the capture: let go of it
            this.image = null
            this.pose = null
        }
    }

    /** Steps 2 to 4 of [decideTurns] for its [count] carriers. */
    private fun decideCarriers(
        image: PetalLuma,
        pose: PetalPose,
        count: Int,
        correctionEnd: Int,
        need: Int,
        results: Array<PetalLaneResult?>?,
    ): Boolean {
        // the pose's smooth error, from the centroids of a sample of the carriers
        var sampled = 0
        for (index in 0 until count step SAMPLE_STEP) {
            val cell = carrierCells[index]
            sampleWindow(image, pose, cell, 0.0, 0.0, scratch, 0)
            centroid(scratch)
            val sin = PetalLayout.CELL_SIN[cell]
            val cos = PetalLayout.CELL_COS[cell]
            sampledX[sampled] = PetalLayout.CELL_X[cell]
            sampledY[sampled] = PetalLayout.CELL_Y[cell]
            offsetsX[sampled] = centroidA * cos - centroidB * sin
            offsetsY[sampled] = centroidA * sin + centroidB * cos
            sampled += 1
        }
        fitCubic(sampled)
        // every carrier's window follows the fitted correction; it is sampled when first needed,
        // so a capture too blurred for turns costs the windows of the blur fit only
        // the blur under which a sample of the carriers, each at its best turn with its lit
        // neighbours at theirs, explains the windows best
        val model = scratch
        var fitted = 0
        var bestScore = Double.NEGATIVE_INFINITY
        for (blur in PetalTurnTables.BLURS.indices) {
            val template = blur * PetalTurnTables.TEMPLATE_CELLS
            // a carrier's best turn under this blur, decided on its own window when first needed
            positions = candidates[blur]
            Arrays.fill(positions, 0, count, -1)
            var score = 0.0
            for (i in 0 until count step SAMPLE_STEP) {
                val turn = turnOf(i, blur)
                System.arraycopy(PetalTurnTables.TURNED, (blur * PetalTurns.TURN_POSITIONS + turn) * POINTS, model, 0, POINTS)
                val cell = carrierCells[i]
                for (near in PetalTurnTables.NEAR_START[cell] until PetalTurnTables.NEAR_START[cell + 1]) {
                    val other = PetalTurnTables.NEAR_CELL[near].toInt()
                    if (!lit[other]) continue
                    val j = carrierOf[other]
                    val position = if (j < 0) 0 else turnOf(j, blur)
                    addNeighbour(model, 0, template, near, position, 1.0)
                }
                var cross = 0.0
                var mm = 0.0
                val samples = window(i)
                val index = i / SAMPLE_STEP
                // Only the model varies across blur candidates.
                if (blur == 0) {
                    var xx = 0.0
                    for (g in 0 until POINTS) {
                        val x = samples[g]
                        xx += PetalTurnTables.GRID_W[g] * x * x
                    }
                    energies[index] = xx
                }
                for (g in 0 until POINTS) {
                    val w = PetalTurnTables.GRID_W[g]
                    val x = samples[g]
                    val m = model[g]
                    cross += w * x * m
                    mm += w * m * m
                }
                score += cross / PetalNumerics.max(Math.sqrt(mm * energies[index]), 1e-9)
            }
            if (score > bestScore) {
                bestScore = score
                fitted = blur
            }
        }
        this.fitted = fitted
        if (results != null && fitted >= BLUR_LIMIT) return false
        // the turns, decided with the next wider blur
        val blur = minOf(fitted + 1, PetalTurnTables.BLURS.size - 1)
        val template = blur * PetalTurnTables.TEMPLATE_CELLS
        // Earlier neighbours already have their corrected positions. Later ones need
        // only their own-window decision, memoised by turnOf until their turn to update.
        // Nothing after the last requested sector can change a completed correction.
        // The blur fit has already decided some neighbours from their original windows.
        positions = candidates[blur]
        for (sector in 0 until SECTORS) {
            val start = rangeStart[sector]
            if (start < 0) continue
            if (start >= correctionEnd) break
            val end = start + rangeSize[sector]
            for (index in start until end) {
                System.arraycopy(window(index), 0, scratch, 0, POINTS)
                val cell = carrierCells[index]
                for (near in PetalTurnTables.NEAR_START[cell] until PetalTurnTables.NEAR_START[cell + 1]) {
                    val other = PetalTurnTables.NEAR_CELL[near].toInt()
                    if (!lit[other]) continue
                    val j = carrierOf[other]
                    val position = if (j < 0) 0 else turnOf(j, blur)
                    addNeighbour(scratch, 0, template, near, position, -1.0)
                }
                positions[index] = decide(scratch, 0, blur, finalScores, 4 * index)
                leads[index] = lead
            }
            if (results != null && (need and (1 shl sector)) != 0) {
                results[sector] = decodeSector(sector, headers[sector]!!, start)
            }
            // Later sectors use the corrected positions of these neighbours.
            // Only this sector's own retries need the original windows.
            recycle(start, end)
        }
        return true
    }

    private fun recycle(start: Int, end: Int) {
        for (i in start until end) {
            val samples = windows[i] ?: continue
            spareWindows.addFirst(samples)
            windows[i] = null
        }
    }

    /** Sample once per capture, keeping the original window for any retry. */
    private fun window(index: Int): DoubleArray {
        windows[index]?.let { return it }
        val samples = spareWindows.pollFirst() ?: DoubleArray(POINTS)
        val cell = carrierCells[index]
        monomials(PetalLayout.CELL_X[cell], PetalLayout.CELL_Y[cell])
        var dx = -0.0
        var dy = -0.0
        for (i in 0 until 10) {
            dx += monomials[i] * fitX[i]
            dy += monomials[i] * fitY[i]
        }
        sampleWindow(image!!, pose!!, cell, dx, dy, samples, 0)
        windows[index] = samples
        return samples
    }

    /** The latest position, initially the best turn of the carrier's own window under [blur]. */
    private fun turnOf(index: Int, blur: Int): Int {
        val known = positions[index]
        if (known >= 0) return known
        val position = decide(window(index), 0, blur, positionOnly = true)
        positions[index] = position
        return position
    }

    /**
     * The best turn position for the window at `window[offset …]` under blur [blur] (scores
     * `Σ window · kernel` in grid order; ties: the lower position), with how far its score leads
     * the runner-up's in [lead].
     */
    internal fun decide(
        window: DoubleArray,
        offset: Int,
        blur: Int,
        scores: DoubleArray? = null,
        scoreOffset: Int = 0,
        positionOnly: Boolean = false,
    ): Int {
        val kernels = PetalTurnTables.KERNELS
        val k0 = blur * PetalTurns.TURN_POSITIONS * POINTS
        val k1 = k0 + POINTS
        val k2 = k1 + POINTS
        val k3 = k2 + POINTS
        // iterator sums start from -0.0
        var s0 = -0.0
        var s1 = -0.0
        var s2 = -0.0
        var s3 = -0.0
        for (g in 0 until POINTS) {
            val x = window[offset + g]
            s0 += x * kernels[k0 + g]
            s1 += x * kernels[k1 + g]
            s2 += x * kernels[k2 + g]
            s3 += x * kernels[k3 + g]
        }
        if (scores != null) {
            scores[scoreOffset] = s0
            scores[scoreOffset + 1] = s1
            scores[scoreOffset + 2] = s2
            scores[scoreOffset + 3] = s3
        }
        return pickTurn(s0, s1, s2, s3, positionOnly)
    }

    private fun pickTurn(s0: Double, s1: Double, s2: Double, s3: Double, positionOnly: Boolean = false): Int {
        var best = 0
        var bestScore = s0
        if (s1 > bestScore) {
            best = 1
            bestScore = s1
        }
        if (s2 > bestScore) {
            best = 2
            bestScore = s2
        }
        if (s3 > bestScore) {
            best = 3
            bestScore = s3
        }
        if (positionOnly) return best
        var runnerUp = Double.NEGATIVE_INFINITY
        if (best != 0) runnerUp = PetalNumerics.max(runnerUp, s0)
        if (best != 1) runnerUp = PetalNumerics.max(runnerUp, s1)
        if (best != 2) runnerUp = PetalNumerics.max(runnerUp, s2)
        if (best != 3) runnerUp = PetalNumerics.max(runnerUp, s3)
        lead = bestScore - runnerUp
        return best
    }

    /**
     * Adds [sign] × the template of the neighbour at entry [near] of the neighbour table, turned
     * to position [turn], to the window at `window[offset …]`, at the grid points within
     * [PetalTurnTables.NEIGHBOUR_REACH] of the neighbour's centre.
     */
    private fun addNeighbour(window: DoubleArray, offset: Int, template: Int, near: Int, turn: Int, sign: Double) {
        val rotation = PetalTurnTables.NEAR_ROTATION[near] * PetalTurns.TURN_POSITIONS + turn
        val sin = PetalTurnTables.ROTATION_SIN[rotation]
        val cos = PetalTurnTables.ROTATION_COS[rotation]
        val along = PetalTurnTables.NEAR_ALONG[near]
        val across = PetalTurnTables.NEAR_ACROSS[near]
        val spans = PetalTurnTables.NEAR_SPANS
        val at = near * (SIDE + 1)
        val rows = spans[at].toInt() and 255
        for (b in (rows and 15) until (rows ushr 4)) {
            val ub = b - HALF - across
            val ubSin = ub * sin
            val ubCos = ub * cos
            val row = offset + b * SIDE
            val cols = spans[at + 1 + b].toInt() and 255
            for (a in (cols and 15) until (cols ushr 4)) {
                val ua = a - HALF - along
                window[row + a] += sign * PetalTurnTables.at(template, ua * cos + ubSin, -ua * sin + ubCos)
            }
        }
    }

    /**
     * Samples and normalises [image] on the window grid of the petal at [cell], centred `(shiftX, shiftY)` canvas
     * units off the cell centre, in the petal's outward frame (grid rows across, columns along),
     * into `out[offset …]`. Within a window the pose is taken as affine: with `o` the image point
     * of the centre and `u`, `v` the image steps of one unit along and across, grid point `(a, b)`
     * is sampled at `(o + b·v) + a·u`.
     */
    internal fun sampleWindow(
        image: PetalLuma,
        pose: PetalPose,
        cell: Int,
        shiftX: Double,
        shiftY: Double,
        out: DoubleArray,
        offset: Int,
    ) {
        val x = PetalLayout.CELL_X[cell] + shiftX
        val y = PetalLayout.CELL_Y[cell] + shiftY
        val sin = PetalLayout.CELL_SIN[cell]
        val cos = PetalLayout.CELL_COS[cell]
        val p = point
        pose.applyInto(x, y, p, 0)
        pose.applyInto(x + cos, y + sin, p, 2)
        pose.applyInto(x - sin, y + cos, p, 4)
        val ux = p[2] - p[0]
        val uy = p[3] - p[1]
        val vx = p[4] - p[0]
        val vy = p[5] - p[1]
        // A window is affine. Its extrema occur at corners, evaluated in the
        // same row-then-column order as the samples, even for a mirrored pose.
        val bx = HALF * Math.abs(vx)
        val by = HALF * Math.abs(vy)
        val ax = HALF * Math.abs(ux)
        val ay = HALF * Math.abs(uy)
        val pixels = image.pixels
        val width = image.width
        Arrays.fill(bins, 0)
        var index = offset
        if (!(p[0] - bx - ax >= 0.5 && p[0] + bx + ax < width - 0.5 &&
                p[1] - by - ay >= 0.5 && p[1] + by + ay < image.height - 0.5)) {
            for (bi in -HALF..HALF) {
                val rowX = p[0] + bi * vx
                val rowY = p[1] + bi * vy
                for (ai in -HALF..HALF) {
                    out[index++] = image.sample(rowX + ai * ux, rowY + ai * uy)
                }
            }
            for (g in offset until offset + POINTS) {
                val value = out[g]
                if (!(value >= 0.0 && value < BINS) || (value == 0.0 && value.toRawBits() != 0L)) {
                    normalise(out, offset, false)
                    return
                }
                val bin = value.toInt()
                bins[bin] += 1
                next[g - offset] = heads[bin]
                heads[bin] = g - offset
            }
            normalise(out, offset, true)
            return
        }
        for (bi in -HALF..HALF) {
            val rowX = p[0] + bi * vx
            val rowY = p[1] + bi * vy
            for (ai in -HALF..HALF) {
                val fx = rowX + ai * ux - 0.5
                val fy = rowY + ai * uy - 0.5
                val x0 = fx.toInt()
                val y0 = fy.toInt()
                val tx = fx - x0.toDouble()
                val ty = fy - y0.toDouble()
                val at = y0 * width + x0
                val top = (pixels[at].toInt() and 255) * (1.0 - tx) + (pixels[at + 1].toInt() and 255) * tx
                val bottom = (pixels[at + width].toInt() and 255) * (1.0 - tx) + (pixels[at + width + 1].toInt() and 255) * tx
                val value = top * (1.0 - ty) + bottom * ty
                val bin = value.toInt()
                bins[bin] += 1
                next[index - offset] = heads[bin]
                heads[bin] = index - offset
                out[index++] = value
            }
        }
        normalise(out, offset, true)
    }

    /**
     * Rescales the window at `window[offset …]` so that its 10th percentile (of 169 samples, the
     * 17th smallest) becomes 0 and its 98th (the 166th smallest) 1 (a span below one grey level
     * counts as one), clamped to −0.2 … 1.2.
     */
    private fun normalise(window: DoubleArray, offset: Int, plain: Boolean) {
        // Image samples lie in 0 … 255: count them by their integer part, find the bins that hold
        // the two ranks, and rank only the samples of those bins. With no NaN and no -0.0 the
        // numeric order is `total_cmp`'s.
        val bottom: Double
        val top: Double
        if (plain) {
            var below = 0
            var lowBin = 0
            while (below + bins[lowBin] <= LOW_RANK) {
                below += bins[lowBin]
                lowBin += 1
            }
            val lowIndex = LOW_RANK - below
            var above = 0
            var highBin = BINS - 1
            while (above + bins[highBin] <= POINTS - 1 - HIGH_RANK) {
                above += bins[highBin]
                highBin -= 1
            }
            val highIndex = bins[highBin] - 1 - (POINTS - 1 - HIGH_RANK - above)
            bottom = fromBin(window, offset, lowBin, lowIndex)
            top = fromBin(window, offset, highBin, highIndex)
        } else {
            // a broken pose: rank the samples by `total_cmp` the slow way
            val sorted = window.copyOfRange(offset, offset + POINTS)
            for (i in 1 until POINTS) {
                val value = sorted[i]
                var j = i - 1
                while (j >= 0 && PetalNumerics.totalCompare(sorted[j], value) > 0) {
                    sorted[j + 1] = sorted[j]
                    j -= 1
                }
                sorted[j + 1] = value
            }
            bottom = sorted[LOW_RANK]
            top = sorted[HIGH_RANK]
        }
        val span = PetalNumerics.max(top - bottom, 1.0)
        for (g in offset until offset + POINTS) {
            var value = (window[g] - bottom) / span
            if (value < -0.2) value = -0.2
            if (value > 1.2) value = 1.2
            window[g] = value
        }
    }

    /** The rank-th smallest of the samples linked from one integer bin. */
    private fun fromBin(window: DoubleArray, offset: Int, bin: Int, rank: Int): Double {
        val count = bins[bin]
        val values = binMembers
        var at = heads[bin]
        if (count == 1) return window[offset + at]
        for (i in 0 until count) {
            values[i] = window[offset + at]
            at = next[at]
        }
        for (i in 1 until count) {
            val value = values[i]
            var j = i - 1
            while (j >= 0 && values[j] > value) {
                values[j + 1] = values[j]
                j -= 1
            }
            values[j + 1] = value
        }
        return values[rank]
    }

    /**
     * The centroid (along, across) of the light of a normalised window into [centroidA] and
     * [centroidB]: every sample weighs its level (clamped to 0 … 1) times a Gaussian of σ
     * [CENTROID_SIGMA] that starts at the window centre and follows the centroid three times; the
     * Gaussian is its along factor times its across factor.
     */
    private fun centroid(window: DoubleArray) {
        var ea = 0.0
        var eb = 0.0
        val k = PetalTurnTables.CENTROID_DENOMINATOR
        // This window is scratch. Clip its intensities once for all three passes.
        for (i in 0 until POINTS) {
            val level = window[i]
            if (level < 0.0) window[i] = 0.0
            if (level > 1.0) window[i] = 1.0
        }
        for (round in 0 until 3) {
            if (round == 0) {
                PetalTurnTables.INITIAL_WEIGHTS.copyInto(alongWeights)
                PetalTurnTables.INITIAL_WEIGHTS.copyInto(acrossWeights)
            } else {
                for (i in 0 until SIDE) {
                    val t = (i - HALF).toDouble()
                    alongWeights[i] = StrictMath.exp(-(t - ea) * (t - ea) / k)
                    acrossWeights[i] = StrictMath.exp(-(t - eb) * (t - eb) / k)
                }
            }
            var sum = 0.0
            var sa = 0.0
            var sb = 0.0
            for (j in 0 until SIDE) {
                val b = (j - HALF).toDouble()
                for (i in 0 until SIDE) {
                    val a = (i - HALF).toDouble()
                    val level = window[j * SIDE + i]
                    val w = level * alongWeights[i] * acrossWeights[j]
                    sum += w
                    sa += w * a
                    sb += w * b
                }
            }
            if (sum <= 0.0) break
            ea = sa / sum
            eb = sb / sum
        }
        centroidA = ea
        centroidB = eb
    }

    /** The ten cubic monomials of the canvas point `(x, y)`, centred on the canvas and scaled by 384, into [monomials]. */
    private fun monomials(x: Double, y: Double) {
        val u = (x - 512.0) / 384.0
        val v = (y - 512.0) / 384.0
        val f = monomials
        f[0] = 1.0
        f[1] = u
        f[2] = v
        f[3] = u * u
        f[4] = u * v
        f[5] = v * v
        f[6] = u * u * u
        f[7] = u * u * v
        f[8] = u * v * v
        f[9] = v * v * v
    }

    /**
     * Fit both offsets at the first [count] carrier centres. They share the
     * same normal matrix, so a single elimination with two right-hand sides
     * gives [fitX] and [fitY] with identical summation and pivot order. Add
     * 10⁻⁶ to the diagonal and skip pivots with magnitude below 10⁻¹².
     */
    private fun fitCubic(count: Int) {
        val a = normal
        for (row in a) Arrays.fill(row, 0.0)
        val f = monomials
        for (p in 0 until count) {
            monomials(sampledX[p], sampledY[p])
            for (r in 0 until 10) {
                val row = a[r]
                for (c in 0 until 10) row[c] += f[r] * f[c]
                row[10] += f[r] * offsetsX[p]
                row[11] += f[r] * offsetsY[p]
            }
        }
        for (r in 0 until 10) a[r][r] += 1e-6
        for (col in 0 until 10) {
            var pivot = col
            for (r in col + 1 until 10) if (Math.abs(a[r][col]) > Math.abs(a[pivot][col])) pivot = r
            val swap = a[col]
            a[col] = a[pivot]
            a[pivot] = swap
            val pivotRow = a[col]
            val p = pivotRow[col]
            if (Math.abs(p) < 1e-12) continue
            for (c in col..11) pivotRow[c] /= p
            for (r in 0 until 10) {
                if (r == col) continue
                val row = a[r]
                val factor = row[col]
                for (c in col..11) row[c] -= factor * pivotRow[c]
            }
        }
        for (r in 0 until 10) {
            fitX[r] = a[r][10]
            fitY[r] = a[r][11]
        }
    }
}
