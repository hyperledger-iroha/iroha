package org.hyperledger.iroha.sdk.offline.petal

import java.util.Arrays

/**
 * One of the four kana lanes of a card: the polarity lane (`P0`, `P1`) and the glyph lane (`K0`,
 * `K1`) of the band above the square (0) and of the band below it (1). Each is one Reed–Solomon
 * codeword, XOR-whitened with a fixed xorshift32 sequence (see [PetalKana]).
 */
enum class PetalKanaLane(
    /** Band: 0 above the square, 1 below it. */
    val band: Int,
    /** Whether the lane carries the tiles' katakana (`K`) rather than their polarity (`P`). */
    val isGlyph: Boolean,
    /** Codeword length in bytes. */
    val wordLength: Int,
    /** Parity bytes. */
    val parityLength: Int,
    /** Atoms carried. */
    val atoms: Int,
    whiteningSeed: Int,
) {
    /** The light or dark tiles of the band above the square. */
    P0(0, false, PetalKana.KANA_POLARITY_WORD, PetalKana.KANA_POLARITY_PARITY, PetalKana.KANA_POLARITY_ATOMS, 0x504F_4C30), // "POL0"

    /** The katakana of the band above the square. */
    K0(0, true, PetalKana.KANA_GLYPH_WORD, PetalKana.KANA_GLYPH_PARITY, PetalKana.KANA_GLYPH_ATOMS, 0x4B41_4E30), // "KAN0"

    /** The light or dark tiles of the band below the square. */
    P1(1, false, PetalKana.KANA_POLARITY_WORD, PetalKana.KANA_POLARITY_PARITY, PetalKana.KANA_POLARITY_ATOMS, 0x504F_4C31), // "POL1"

    /** The katakana of the band below the square. */
    K1(1, true, PetalKana.KANA_GLYPH_WORD, PetalKana.KANA_GLYPH_PARITY, PetalKana.KANA_GLYPH_ATOMS, 0x4B41_4E31), // "KAN1"
    ;

    /** Data bytes: the atoms, then their check. */
    val dataLength: Int get() = wordLength - parityLength

    /** The byte that names the lane in its check: `0x10 | band << 1 | kind` (polarity 0, glyph 1). */
    val code: Int get() = 0x10 or (band shl 1) or (if (isGlyph) 1 else 0)

    internal val whiteningBytes: ByteArray = PetalXorshift32(whiteningSeed).let { rng ->
        ByteArray(wordLength) { rng.nextByte().toByte() }
    }

    internal val codec = PetalReedSolomon(parityLength)

    /** The fixed whitening sequence of the lane. */
    fun whitening(): ByteArray = whiteningBytes.copyOf()

    companion object {
        /** The four lanes: `P0`, `K0`, `P1`, `K1`. */
        @JvmField
        val ALL: List<PetalKanaLane> = java.util.Collections.unmodifiableList(listOf(P0, K0, P1, K1))

        /** The polarity ([glyph] false) or glyph lane of [band] (`0..1`). */
        @JvmStatic
        fun of(band: Int, glyph: Boolean): PetalKanaLane = when (band) {
            0 -> if (glyph) K0 else P0
            1 -> if (glyph) K1 else P1
            else -> throw IllegalArgumentException("band must be 0..1")
        }
    }
}

/**
 * The kana layer: data in the katakana tiles of the bands above and below the square.
 *
 * The card ([PetalLayout.CARD_HEIGHT]) is the square code with a band of katakana tiles above and
 * below it, in the part of an upright phone's camera frame that the square leaves unused. Each band
 * holds [PetalLayout.KANA_BAND_TILES] tiles ([PetalLayout.kanaTiles]); eight are pilots with fixed
 * symbols and the other [KANA_DATA_TILES] carry two lanes:
 *
 * | lane | cells | codeword | data | parity |
 * |------|-------|----------|------|--------|
 * | `P0`, `P1` polarity | 296 data tiles × 1 bit (light or dark) | 37 B | 20 B | 17 B |
 * | `K0`, `K1` glyph | 298 data tiles × 4 bits (one of sixteen katakana) | 149 B | 116 B | 33 B |
 *
 * Light tiles use ink glyphs. Dark tiles use pink-to-ice glyphs on black.
 * Data tile `i` of a band (its tiles that are not pilots, in reading order) shows bit `i` of the
 * band's polarity codeword (most significant bit first; the last two data tiles, beyond the
 * codeword, are light) and nibble `i` of its glyph codeword (the high nibble of byte `i / 2` for
 * even `i`).
 *
 * Every kana lane carries fountain atoms from its own repair range ([KANA_ID_BASE], see
 * [kanaFirstId]) and a CRC-32C check that binds them to the stream tag, the frame and the lane
 * ([kanaCheck]). The lanes have no header: a reader takes the frame from the square's lanes and
 * also tries the neighbouring frames, because a rolling shutter or a stale frame can show a band
 * from the frame before or after the square.
 *
 * [readKana] first tries both lanes together at small projected glyph sizes. If either
 * check fails, it reads the band with pilots. The square's pose, extended beyond the square,
 * places every tile; each band's pilots are found by a small search around their places, and an
 * affine correction fitted to their offsets moves every tile of the band. The pilots also pick the
 * blur of the glyph templates and the levels that tell light tiles from dark ones. Each data tile
 * then takes the polarity its mean level shows and the glyph whose template correlates best with
 * its samples. Atom ids are raw unsigned 32-bit patterns. All functions are thread-safe; the
 * reader's templates are built once, on first use. [PetalScanSession] reads each band once per
 * shown frame, with scratch buffers it reuses.
 */
object PetalKana {
    /** Data tiles of each band. */
    const val KANA_DATA_TILES = PetalLayout.KANA_BAND_TILES - PetalLayout.KANA_PILOTS

    /** Codeword length of a glyph lane in bytes (two data tiles per byte). */
    const val KANA_GLYPH_WORD = KANA_DATA_TILES / 2

    /** Parity bytes of a glyph lane. */
    const val KANA_GLYPH_PARITY = 33

    /** Atoms carried by each glyph lane. */
    const val KANA_GLYPH_ATOMS = 7

    /** Codeword length of a polarity lane in bytes (eight data tiles per byte). */
    const val KANA_POLARITY_WORD = KANA_DATA_TILES / 8

    /** Parity bytes of a polarity lane. */
    const val KANA_POLARITY_PARITY = 17

    /** Atoms carried by each polarity lane. */
    const val KANA_POLARITY_ATOMS = 1

    /** Bytes of the check that closes a kana lane's data. */
    const val KANA_CHECK_LEN = 4

    /**
     * Fountain id of the first kana atom of frame 0, `2³¹ + 2²⁰` as a raw unsigned 32-bit pattern:
     * just above the turn lanes' range.
     */
    const val KANA_ID_BASE = PetalTurns.TURN_ID_BASE + (1 shl 20)

    /** Kana atom ids reserved per frame (eight per band). */
    private const val KANA_IDS_PER_FRAME = 16

    /** Gaussian blurs (σ in canvas units) of the glyph templates; the pilots pick one per band. */
    @JvmField
    val KANA_BLURS: List<Double> = java.util.Collections.unmodifiableList(listOf(1.0, 1.6, 2.4, 3.4, 4.8))

    /** Samples per tile side: points `(i + ½) · 25 / 12` units from the tile's top-left corner. */
    const val KANA_GRID = 12

    /** Samples per tile side in the coarse pilot search: points `(i + ½) · 25 / 6`. */
    const val KANA_COARSE_GRID = 6

    private const val ATOM_LEN = PetalLanes.ATOM_LEN

    init {
        check(KANA_GLYPH_WORD - KANA_GLYPH_PARITY == KANA_GLYPH_ATOMS * ATOM_LEN + KANA_CHECK_LEN)
        check(KANA_POLARITY_WORD - KANA_POLARITY_PARITY == KANA_POLARITY_ATOMS * ATOM_LEN + KANA_CHECK_LEN)
        check(KANA_GLYPH_ATOMS + KANA_POLARITY_ATOMS <= KANA_IDS_PER_FRAME / PetalLayout.KANA_BANDS)
    }

    /**
     * Fountain id of the first atom [lane] carries in [frame]: `KANA_ID_BASE + 16 · frame + 8 · band`,
     * plus 7 for the polarity lane (the glyph lane's seven atoms come first).
     */
    @JvmStatic
    fun kanaFirstId(frame: Int, lane: PetalKanaLane): Int {
        PetalStream.checkFrame(frame)
        val slot = if (lane.isGlyph) 0 else KANA_GLYPH_ATOMS
        return KANA_ID_BASE + frame * KANA_IDS_PER_FRAME + lane.band * 8 + slot
    }

    /**
     * The check of a kana lane: CRC-32C over the stream tag, the frame (big-endian), the lane's
     * [PetalKanaLane.code] and the [atoms].
     */
    @JvmStatic
    fun kanaCheck(header: PetalLaneHeader, lane: PetalKanaLane, atoms: ByteArray): Int =
        checkOf(header, lane, atoms, atoms.size, ByteArray(4 + atoms.size))

    /** CRC-32C of `tag, frame:u16, code, atoms[0 until length]`, using [scratch] (at least `4 + length` bytes). */
    private fun checkOf(header: PetalLaneHeader, lane: PetalKanaLane, atoms: ByteArray, length: Int, scratch: ByteArray): Int {
        scratch[0] = header.tag.toByte()
        scratch[1] = (header.frame ushr 8).toByte()
        scratch[2] = header.frame.toByte()
        scratch[3] = lane.code.toByte()
        System.arraycopy(atoms, 0, scratch, 4, length)
        return PetalCrc32c.compute(scratch, 0, 4 + length)
    }

    /** The data of a kana lane: its [PetalKanaLane.atoms] [atoms] followed by their [kanaCheck] (big-endian). */
    @JvmStatic
    fun kanaData(header: PetalLaneHeader, lane: PetalKanaLane, atoms: ByteArray): ByteArray {
        require(atoms.size == lane.atoms * ATOM_LEN) { "kana atoms length" }
        val data = atoms.copyOf(lane.dataLength)
        val check = kanaCheck(header, lane, atoms)
        for (index in 0 until KANA_CHECK_LEN) data[atoms.size + index] = (check ushr (24 - 8 * index)).toByte()
        return data
    }

    /** The atoms of kana lane [data] whose check matches [header] and [lane]; `null` otherwise. */
    @JvmStatic
    fun kanaPacket(header: PetalLaneHeader, lane: PetalKanaLane, data: ByteArray): PetalAtomPacket? {
        if (data.size != lane.dataLength) return null
        if (!checkMatches(header, lane, data, ByteArray(lane.dataLength))) return null
        return PetalAtomPacket(header, kanaFirstId(header.frame, lane), data.copyOf(lane.atoms * ATOM_LEN))
    }

    /** Whether the check closing kana lane [data] matches [header] and [lane]. */
    internal fun checkMatches(header: PetalLaneHeader, lane: PetalKanaLane, data: ByteArray, scratch: ByteArray): Boolean {
        val length = lane.atoms * ATOM_LEN
        val check = checkOf(header, lane, data, length, scratch)
        for (index in 0 until KANA_CHECK_LEN) {
            if (data[length + index] != (check ushr (24 - 8 * index)).toByte()) return false
        }
        return true
    }

    /** Encodes kana lane [data] (exactly [PetalKanaLane.dataLength] bytes) into the transmitted (whitened) codeword. */
    @JvmStatic
    fun encodeKanaLane(lane: PetalKanaLane, data: ByteArray): ByteArray {
        require(data.size == lane.dataLength) { "kana data length mismatch" }
        val word = lane.codec.encode(data)
        val whitening = lane.whiteningBytes
        for (index in word.indices) word[index] = (word[index].toInt() xor whitening[index].toInt()).toByte()
        return word
    }

    /**
     * Decodes a transmitted kana codeword, returning its data with how many byte positions the
     * Reed–Solomon decoder rewrote ([PetalLaneResult.corrected]). [erasures] lists byte positions
     * the caller distrusts. The check is not verified here (see [kanaPacket]).
     *
     * @throws PetalReedSolomonException when the word is malformed or uncorrectable.
     */
    @JvmStatic
    @JvmOverloads
    fun decodeKanaLaneCounted(lane: PetalKanaLane, transmitted: ByteArray, erasures: IntArray = IntArray(0)): PetalLaneResult =
        decodeOrNull(lane, transmitted, erasures, erasures.size)
            ?: throw PetalReedSolomonException(
                if (transmitted.size != lane.wordLength || !validErasures(lane, erasures)) {
                    PetalReedSolomonException.Reason.INVALID_SHAPE
                } else {
                    PetalReedSolomonException.Reason.UNCORRECTABLE
                },
            )

    private fun validErasures(lane: PetalKanaLane, erasures: IntArray): Boolean {
        if (erasures.size > lane.parityLength) return false
        val seen = BooleanArray(lane.wordLength)
        for (position in erasures) {
            if (position < 0 || position >= lane.wordLength || seen[position]) return false
            seen[position] = true
        }
        return true
    }

    /** [decodeKanaLaneCounted] without exceptions; uses the first [erasureCount] erasures. */
    internal fun decodeOrNull(lane: PetalKanaLane, transmitted: ByteArray, erasures: IntArray, erasureCount: Int): PetalLaneResult? {
        if (transmitted.size != lane.wordLength) return null
        val whitening = lane.whiteningBytes
        val word = ByteArray(lane.wordLength) { (transmitted[it].toInt() xor whitening[it].toInt()).toByte() }
        val corrected = lane.codec.decodeInPlace(word, erasures, erasureCount)
        if (corrected < 0) return null
        return PetalLaneResult(word.copyOf(lane.dataLength), corrected, erasureCount)
    }

    /**
     * The template value of [glyph] (a light or dark tile) under blur [blur] (an index into
     * [KANA_BLURS]) at grid point `(i, j)`, mean-centred and scaled to unit length: what
     * conformance tests compare an SDK's tables with.
     */
    @JvmStatic
    fun templateProbe(blur: Int, glyph: Int, light: Boolean, i: Int, j: Int): Double {
        require(blur in KANA_BLURS.indices) { "blur index out of range" }
        require(glyph in 0 until PetalGlyphs.GLYPH_COUNT) { "glyph index out of range" }
        require(i in 0 until KANA_GRID && j in 0 until KANA_GRID) { "grid point out of range" }
        val table = if (light) PetalKanaTables.LIGHT else PetalKanaTables.DARK
        return table[PetalKanaTables.offset(blur, glyph) + j * KANA_GRID + i]
    }

    /**
     * The coarse template value of [glyph] (a light or dark tile) at coarse grid point `(i, j)`:
     * what conformance tests compare an SDK's tables with.
     */
    @JvmStatic
    fun coarseTemplateProbe(glyph: Int, light: Boolean, i: Int, j: Int): Double {
        require(glyph in 0 until PetalGlyphs.GLYPH_COUNT) { "glyph index out of range" }
        require(i in 0 until KANA_COARSE_GRID && j in 0 until KANA_COARSE_GRID) { "grid point out of range" }
        val table = if (light) PetalKanaTables.COARSE_LIGHT else PetalKanaTables.COARSE_DARK
        return table[glyph * PetalKanaTables.COARSE_POINTS + j * KANA_COARSE_GRID + i]
    }

    /**
     * Reads the kana lanes of the bands not flagged in [skip] (two flags, band 0 first) of a
     * capture whose square [frame] decoded under [header] (the stream tag and frame its lanes
     * name). For glyphs spanning 5 to 7.5 pixels, first try both lanes at the square pose
     * using integer scores over a 6×6 sample grid. A complete but unverified glyph word
     * can reuse the same samples to correct for nearby tiles and then rescore uncertain
     * glyphs under locally varying blur. Both lanes must verify for the same frame.
     * Otherwise, a lane passes when its Reed–Solomon codeword decodes, with 0, ⅛, ¼, ⅓ or ½ of its
     * parity bytes' worth of its least confident bytes erased, into data whose [kanaCheck] matches
     * [header]'s frame, the frame after it or the frame before it. Polarity gets one additional
     * trial at 13 erasures. A failed polarity lane retries with a threshold fitted to its visible
     * data tiles and 0, 7 or 13 erasures. A failed glyph word can use verified polarity to disambiguate
     * glyphs and rank uncertain bytes, bound to that exact frame. If the full tile still fails
     * and enough detail remains, it reads the tile centres or, under strong blur, a 6×6 grid
     * with edge suppression and optional correction for verified neighbours. Returns four entries in
     * [PetalKanaLane.ALL] order, `null` where no lane was read.
     */
    @JvmStatic
    @JvmOverloads
    fun readKana(
        image: PetalLuma,
        frame: PetalDecodedFrame,
        header: PetalLaneHeader,
        skip: BooleanArray = BooleanArray(PetalLayout.KANA_BANDS),
    ): List<PetalKanaResult?> {
        require(skip.size == PetalLayout.KANA_BANDS) { "skip has one flag per band" }
        val results = arrayOfNulls<PetalKanaResult>(PetalKanaLane.ALL.size)
        PetalKanaReader().read(image, frame, header, skip, results)
        return java.util.Collections.unmodifiableList(results.toList())
    }

    /**
     * What [readKana] sees of band [band] (`0..1`) before any Reed–Solomon correction, for
     * diagnostics; `null` when fewer than two pilots are found or the pilots show no contrast
     * between light and dark tiles.
     */
    @JvmStatic
    fun observeBand(image: PetalLuma, frame: PetalDecodedFrame, band: Int): PetalBandReading? {
        require(band in 0 until PetalLayout.KANA_BANDS) { "band index out of range" }
        return PetalKanaReader().observe(image, frame, band)
    }

    private val POLARITY_TRIALS = intArrayOf(0, 2, 4, 5, 8, 13)
    private val GLYPH_TRIALS = intArrayOf(0, 4, 8, 11, 16)
    private val LEVEL_TRIALS = intArrayOf(0, 7, 13)
    private val SOFT_TRIALS = intArrayOf(7, 15, 23, 29)

    /** Erase the least confident bytes first. A soft glyph read can only match its polarity's exact header. */
    internal fun decodeKanaWord(
        lane: PetalKanaLane,
        header: PetalLaneHeader,
        word: ByteArray,
        confidence: DoubleArray,
        order: IntArray,
        trial: ByteArray,
        checkScratch: ByteArray,
        retry: Boolean = false,
    ): PetalKanaResult? {
        val length = lane.wordLength
        val mask = lane.whiteningBytes
        require(trial.size == length)
        val schedule = when {
            retry && lane.isGlyph -> SOFT_TRIALS
            retry -> LEVEL_TRIALS
            lane.isGlyph -> GLYPH_TRIALS
            else -> POLARITY_TRIALS
        }
        val frames = if (retry && lane.isGlyph) 1 else 3
        for (i in 0 until length) trial[i] = (word[i].toInt() xor mask[i].toInt()).toByte()
        val trials = lane.codec.Trials(trial)
        var previous = 0
        var ranked = false
        for (erasures in schedule) {
            // The schedules are ascending. Keep only the longest prefix a trial
            // can erase. Equal keys stay behind earlier positions, even at the cut.
            if (erasures != 0 && !ranked) {
                PetalNumerics.leastConfident(confidence, length, order, schedule.last())
                ranked = true
            }
            // Erased symbols are zero on the wire and therefore the mask after unwhitening.
            for (index in previous until erasures) {
                val at = order[index]
                trials.replace(at, mask[at])
            }
            previous = erasures
            val corrected = trials.decodeInto(trial, order, erasures)
            if (corrected < 0) continue
            for (step in 0 until frames) {
                // the square's frame, the frame after it, the frame before it
                val candidate = when (step) {
                    0 -> header
                    1 -> PetalLaneHeader(header.tag, (header.frame + 1) and PetalStream.MAX_FRAME)
                    else -> PetalLaneHeader(header.tag, (header.frame - 1) and PetalStream.MAX_FRAME)
                }
                if (checkMatches(candidate, lane, trial, checkScratch)) {
                    return PetalKanaResult(PetalLaneResult(trial.copyOf(lane.dataLength), corrected, erasures), candidate)
                }
            }
        }
        return null
    }
}

/** A kana lane read from a capture, with the header (stream tag and frame) its check matched. */
class PetalKanaResult internal constructor(
    /** The lane data (atoms and check). */
    val result: PetalLaneResult,
    /** The header the check matched: the square's frame or a neighbouring one. */
    val header: PetalLaneHeader,
) {
    override fun equals(other: Any?): Boolean = other is PetalKanaResult && result == other.result && header == other.header

    override fun hashCode(): Int = 31 * result.hashCode() + header.hashCode()
}

/** What a reader decided for one data tile (see [PetalKana.observeBand]). */
class PetalTileReading internal constructor(
    /** Index into [PetalLayout.kanaTiles]. */
    val tile: Int,
    /** Decided polarity. */
    val light: Boolean,
    /** How far the tile's mean level lay from the threshold, in half-contrasts. */
    val lightMargin: Double,
    /** Decided glyph (`0..15`). */
    val glyph: Int,
    /** How far the glyph's correlation led the runner-up's. */
    val glyphLead: Double,
) {
    override fun toString(): String =
        "PetalTileReading(tile=$tile, light=$light, lightMargin=$lightMargin, glyph=$glyph, glyphLead=$glyphLead)"
}

/** What a reader saw of one band (see [PetalKana.observeBand]). */
class PetalBandReading internal constructor(
    /** The blur (σ in canvas units) the pilots chose. */
    val blur: Double,
    /** Pilots found. */
    val pilots: Int,
    /** Every data tile of the band in data order, or `null` for tiles it could not read. */
    val tiles: List<PetalTileReading?>,
)

/** Tile-local coordinate of grid index [i] on either axis of a grid of [side] points. */
private fun gridPoint(i: Int, side: Int): Double = (i.toDouble() + 0.5) * PetalLayout.KANA_TILE / side.toDouble()

// A successful compact read needs the coarse grid without building the blurred templates.
private val compactGrid = DoubleArray(PetalKana.KANA_COARSE_GRID) {
    gridPoint(it, PetalKana.KANA_COARSE_GRID) - PetalLayout.KANA_TILE / 2.0
}

/**
 * The kana reader's templates, built once on first use (class initialisation is lazy and
 * thread-safe): for every blur of [PetalKana.KANA_BLURS], the coverage rasters of the tile's inside
 * and of every glyph's ink, blurred and sampled at the [PetalKana.KANA_GRID] points and
 * mean-centred; a light tile's template is the inside less the ink, a dark tile's the ink, each also
 * scaled to unit length. The coarse templates are the same under blur 3.4 at the
 * [PetalKana.KANA_COARSE_GRID] points.
 */
internal object PetalKanaTables {
    /** Samples of a tile. */
    const val POINTS = PetalKana.KANA_GRID * PetalKana.KANA_GRID

    /** Samples of a tile in the coarse pilot search. */
    const val COARSE_POINTS = PetalKana.KANA_COARSE_GRID * PetalKana.KANA_COARSE_GRID

    /** The blur of the coarse templates (3.4 units). */
    const val COARSE_BLUR = 3

    /** Template raster step in canvas units. */
    private const val RASTER_STEP = 0.5

    /** The raster starts this far outside the tile square, so blur reaches in from the gutter. */
    private const val RASTER_MARGIN = 4.0

    /** Raster side in steps. */
    private const val RASTER_SIDE = 67

    private const val GLYPHS = PetalGlyphs.GLYPH_COUNT

    /** Offset from the tile centre of each grid index: `(i + ½) · 25 / 12 − 12.5` … */
    @JvmField
    val GRID = DoubleArray(PetalKana.KANA_GRID)

    /** … and of the coarse grid: `(i + ½) · 25 / 6 − 12.5`. */
    @JvmField
    val COARSE_GRID = compactGrid

    /** Per blur: the tile's inside at the grid points, mean-centred. */
    @JvmField
    val INSIDE = DoubleArray(PetalKana.KANA_BLURS.size * POINTS)

    /** Per blur, groups of eight glyphs with their mean-centred ink interleaved by sample. */
    @JvmField
    val INK = DoubleArray(PetalKana.KANA_BLURS.size * GLYPHS * POINTS)

    /** Per blur and glyph (`blur · 16 + glyph`): the lengths of the light (inside less ink) and dark (ink) templates. */
    @JvmField
    val LIGHT_NORM = DoubleArray(PetalKana.KANA_BLURS.size * GLYPHS)

    @JvmField
    val DARK_NORM = DoubleArray(LIGHT_NORM.size)

    /** Per blur and glyph (at [offset]): the light and dark templates scaled to unit length. */
    @JvmField
    val LIGHT = DoubleArray(INK.size)

    @JvmField
    val DARK = DoubleArray(INK.size)

    /** Per glyph (`glyph · 36`): the coarse light and dark templates, unit length. */
    @JvmField
    val COARSE_LIGHT = DoubleArray(GLYPHS * COARSE_POINTS)

    @JvmField
    val COARSE_DARK = DoubleArray(COARSE_LIGHT.size)

    init {
        for (i in 0 until PetalKana.KANA_GRID) GRID[i] = gridPoint(i, PetalKana.KANA_GRID) - PetalLayout.KANA_TILE / 2.0
        val inside = raster(-1)
        val inks = Array(GLYPHS) { raster(it) }
        val pass = DoubleArray(RASTER_SIDE * RASTER_SIDE)
        val insideBlurred = DoubleArray(RASTER_SIDE * RASTER_SIDE)
        val inkBlurred = DoubleArray(RASTER_SIDE * RASTER_SIDE)
        val ink = DoubleArray(POINTS)
        val light = DoubleArray(POINTS)
        val coarseInside = DoubleArray(COARSE_POINTS)
        val coarseInk = DoubleArray(COARSE_POINTS)
        val coarseLight = DoubleArray(COARSE_POINTS)
        for (blur in PetalKana.KANA_BLURS.indices) {
            val kernel = RasterBlur(blur)
            kernel.apply(inside, pass, insideBlurred)
            sampleRaster(insideBlurred, PetalKana.KANA_GRID, INSIDE, blur * POINTS)
            for (glyph in 0 until GLYPHS) {
                kernel.apply(inks[glyph], pass, inkBlurred)
                val at = offset(blur, glyph)
                sampleRaster(inkBlurred, PetalKana.KANA_GRID, ink, 0)
                for (p in 0 until POINTS) light[p] = INSIDE[blur * POINTS + p] - ink[p]
                val lightNorm = norm(light, 0, POINTS)
                val darkNorm = norm(ink, 0, POINTS)
                LIGHT_NORM[blur * GLYPHS + glyph] = lightNorm
                DARK_NORM[blur * GLYPHS + glyph] = darkNorm
                val first = offset(blur, glyph - glyph % 8) + glyph % 8
                for (p in 0 until POINTS) {
                    INK[first + 8 * p] = ink[p]
                    LIGHT[at + p] = light[p] / lightNorm
                    DARK[at + p] = ink[p] / darkNorm
                }
                if (blur == COARSE_BLUR) {
                    sampleRaster(insideBlurred, PetalKana.KANA_COARSE_GRID, coarseInside, 0)
                    sampleRaster(inkBlurred, PetalKana.KANA_COARSE_GRID, coarseInk, 0)
                    for (p in 0 until COARSE_POINTS) coarseLight[p] = coarseInside[p] - coarseInk[p]
                    val coarseLightNorm = norm(coarseLight, 0, COARSE_POINTS)
                    val coarseDarkNorm = norm(coarseInk, 0, COARSE_POINTS)
                    for (p in 0 until COARSE_POINTS) {
                        COARSE_LIGHT[glyph * COARSE_POINTS + p] = coarseLight[p] / coarseLightNorm
                        COARSE_DARK[glyph * COARSE_POINTS + p] = coarseInk[p] / coarseDarkNorm
                    }
                }
            }
        }
    }

    /** Offset of a glyph in [LIGHT] and [DARK], or a group in [INK] when glyph is 0 or 8. */
    fun offset(blur: Int, glyph: Int): Int = (blur * GLYPHS + glyph) * POINTS

    /**
     * Coverage on the template raster of the tile's inside ([glyph] `-1`) or of [glyph]'s ink:
     * raster point `a` is at `−4 + a / 2` units; each value is the share of its 4 × 4 sub-points
     * `(m − 1.5) / 8` units around it that are covered.
     */
    private fun raster(glyph: Int): DoubleArray {
        val table = DoubleArray(RASTER_SIDE * RASTER_SIDE)
        for (b in 0 until RASTER_SIDE) {
            for (a in 0 until RASTER_SIDE) {
                val u0 = -RASTER_MARGIN + a.toDouble() * RASTER_STEP
                val v0 = -RASTER_MARGIN + b.toDouble() * RASTER_STEP
                var hits = 0
                for (n in 0 until 4) {
                    for (m in 0 until 4) {
                        val u = u0 + (m.toDouble() - 1.5) / 8.0
                        val v = v0 + (n.toDouble() - 1.5) / 8.0
                        val covered = if (glyph < 0) PetalLayout.kanaInside(u, v) else PetalLayout.inked(glyph, u, v)
                        if (covered) hits += 1
                    }
                }
                table[b * RASTER_SIDE + a] = hits.toDouble() / 16.0
            }
        }
        return table
    }

    /**
     * One separable Gaussian kernel per blur, shared by the inside and all glyphs.
     * Bilinear interpolation only needs two adjacent raster positions per grid
     * coordinate. The pilot blur also serves the coarse grid.
     */
    internal class RasterBlur(blur: Int) {
        private val reach: Int
        private val weights: DoubleArray
        private val positions: IntArray

        init {
            val sigma = PetalKana.KANA_BLURS[blur]
            reach = Math.ceil(3.0 * sigma / RASTER_STEP).toInt()
            weights = DoubleArray(2 * reach + 1)
            for (k in -reach..reach) {
                val d = k.toDouble() * RASTER_STEP
                weights[k + reach] = StrictMath.exp(-(d * d) / (2.0 * sigma * sigma))
            }
            val sum = weights.sum()
            for (index in weights.indices) weights[index] /= sum

            val coarse = if (blur == COARSE_BLUR) PetalKana.KANA_COARSE_GRID else 0
            positions = IntArray(2 * (PetalKana.KANA_GRID + coarse))
            var at = 0
            for (side in intArrayOf(PetalKana.KANA_GRID, coarse)) {
                for (i in 0 until side) {
                    val low = ((gridPoint(i, side) + RASTER_MARGIN) / RASTER_STEP).toInt()
                    positions[at++] = low
                    positions[at++] = low + 1
                }
            }
        }

        /** Write only the cells used by [sampleRaster]. Keep each sum in increasing tap order. */
        fun apply(source: DoubleArray, pass: DoubleArray, out: DoubleArray) {
            // Every row contributes to the vertical pass, but only at the sampled columns.
            for (x in positions) {
                val first = maxOf(-reach, -x)
                val last = minOf(reach, RASTER_SIDE - 1 - x)
                for (y in 0 until RASTER_SIDE) {
                    val at = y * RASTER_SIDE + x
                    var acc = 0.0
                    for (k in first..last) acc += weights[k + reach] * source[at + k]
                    pass[at] = acc
                }
            }
            for (y in positions) {
                val first = maxOf(-reach, -y)
                val last = minOf(reach, RASTER_SIDE - 1 - y)
                for (x in positions) {
                    val at = y * RASTER_SIDE + x
                    var acc = 0.0
                    for (k in first..last) acc += weights[k + reach] * pass[at + k * RASTER_SIDE]
                    out[at] = acc
                }
            }
        }
    }

    /** A blurred raster at the [side] × [side] grid points (bilinear) into `out[offset …]`, mean-centred. */
    private fun sampleRaster(table: DoubleArray, side: Int, out: DoubleArray, offset: Int) {
        for (j in 0 until side) {
            for (i in 0 until side) {
                val fa = (gridPoint(i, side) + RASTER_MARGIN) / RASTER_STEP
                val fb = (gridPoint(j, side) + RASTER_MARGIN) / RASTER_STEP
                val a0 = Math.floor(fa).toInt()
                val b0 = Math.floor(fb).toInt()
                val ta = fa - a0.toDouble()
                val tb = fb - b0.toDouble()
                val top = table[b0 * RASTER_SIDE + a0] * (1.0 - ta) + table[b0 * RASTER_SIDE + a0 + 1] * ta
                val bottom = table[(b0 + 1) * RASTER_SIDE + a0] * (1.0 - ta) + table[(b0 + 1) * RASTER_SIDE + a0 + 1] * ta
                out[offset + j * side + i] = top * (1.0 - tb) + bottom * tb
            }
        }
        val n = side * side
        var sum = 0.0
        for (p in 0 until n) sum += out[offset + p]
        val mean = sum / n.toDouble()
        for (p in 0 until n) out[offset + p] = out[offset + p] - mean
    }

    /**
     * At the largest pilot blur, adjacent samples often share one sensor
     * pixel. Pool each 2×2 template block and model stray light from the
     * four edges before scoring, once for all frames.
     */
    internal object BroadBlur {
        private const val SIDE = PetalKana.KANA_COARSE_GRID
        // Centred sum and difference of opposing 4^(-distance) profiles,
        // scaled to integers. The two axes are orthogonal and sum to zero.
        private val axes = arrayOf(
            doubleArrayOf(38.0, -13.0, -25.0, -25.0, -13.0, 38.0),
            doubleArrayOf(341.0, 84.0, 16.0, -16.0, -84.0, -341.0),
        )
        val light = project(LIGHT, axes, 0.9375)
        val dark = project(DARK, axes, 0.9375)

        /** For weak bands, remove the predicted light from adjacent tiles before ranking glyphs. */
        object Neighbours {
            // Opposing 3^(-distance) profiles for the wider blur.
            private val axes = arrayOf(
                doubleArrayOf(23.0, -7.0, -16.0, -16.0, -7.0, 23.0),
                doubleArrayOf(121.0, 39.0, 9.0, -9.0, -39.0, -121.0),
            )
            val light = project(LIGHT, axes, 0.75, smooth = true)
            val dark = project(DARK, axes, 0.75, smooth = true)
            val lightBias = biases(light, 12.0)
            val darkBias = biases(dark, 18.0)

            // Project each neighbour pattern once. Runtime correction is one subtraction per glyph.
            private fun biases(weights: DoubleArray, amplitude: Double): DoubleArray {
                val edge = doubleArrayOf(1.0, 1.0 / 3, 1.0 / 9, 1.0 / 27, 1.0 / 81, 1.0 / 243)
                val out = DoubleArray(16 * GLYPHS)
                for (mask in 1..15) for (p in 0 until COARSE_POINTS) {
                    val x = p % SIDE
                    val y = p / SIDE
                    var spill = 0.0
                    if (mask and 1 != 0) spill += edge[x]
                    if (mask and 2 != 0) spill += edge[SIDE - 1 - x]
                    if (mask and 4 != 0) spill += edge[y]
                    if (mask and 8 != 0) spill += edge[SIDE - 1 - y]
                    for (g in 0 until GLYPHS) {
                        val i = (g - g % 8) * COARSE_POINTS + p * 8 + g % 8
                        out[mask * GLYPHS + g] += spill * amplitude * weights[i]
                    }
                }
                return out
            }
        }

        /** Separable [1, 3, 1] / 5, extending the nearest sample at each border. */
        private fun smoothAxis(t: DoubleArray, scratch: DoubleArray, step: Int) {
            t.copyInto(scratch)
            for (p in t.indices) {
                val k = p / step % SIDE
                val left = if (k == 0) p else p - step
                val right = if (k == SIDE - 1) p else p + step
                t[p] = (scratch[left] + scratch[p] * 3.0 + scratch[right]) / 5.0
            }
        }

        private fun project(full: DoubleArray, axes: Array<DoubleArray>, reduction: Double, smooth: Boolean = false): DoubleArray {
            val out = DoubleArray(GLYPHS * COARSE_POINTS)
            val t = DoubleArray(COARSE_POINTS)
            val v = DoubleArray(COARSE_POINTS)
            for (glyph in 0 until GLYPHS) {
                val base = offset(PetalKana.KANA_BLURS.lastIndex, glyph)
                val stride = PetalKana.KANA_GRID
                for (p in t.indices) {
                    val i = base + 2 * ((p / SIDE) * stride + p % SIDE)
                    t[p] = (full[i] + full[i + 1] + full[i + stride] + full[i + stride + 1]) * 0.25
                }
                if (smooth) {
                    smoothAxis(t, v, 1)
                    smoothAxis(t, v, SIDE)
                }
                val mean = t.average()
                for (p in t.indices) {
                    t[p] -= mean
                    v[p] = t[p]
                }
                // Retain more stroke contrast when the neighbour bias is known.
                for (axis in axes) {
                    var dx = 0.0
                    var dy = 0.0
                    for (p in t.indices) {
                        dx += t[p] * axis[p % SIDE]
                        dy += t[p] * axis[p / SIDE]
                    }
                    val scale = reduction / (SIDE * axis.sumOf { it * it })
                    for (p in t.indices) v[p] -= (dx * axis[p % SIDE] + dy * axis[p / SIDE]) * scale
                }
                // Normalize in this weighted metric. Store in the same blocks as templateDots.
                var energy = 0.0
                for (p in t.indices) energy += v[p] * t[p]
                val length = Math.sqrt(energy)
                val first = (glyph - glyph % 8) * COARSE_POINTS + glyph % 8
                for (p in t.indices) out[first + 8 * p] = v[p] / length
            }
            return out
        }

        /** Half confidence at a normalized lead of 1/64, or 1/128 after neighbour correction. */
        fun confidence(scores: DoubleArray, first: Int, energy: Double, corrected: Boolean = false): Double {
            if (energy <= 1e-9) return 0.0
            var second = -Double.MAX_VALUE
            for (g in scores.indices) if (g != first && scores[g] > second) second = scores[g]
            val gap = scores[first] - second
            val power = gap * gap
            val divisor = if (corrected) 16384.0 else 4096.0
            return power / (power + energy / divisor)
        }
    }

    /** Built only if a failed glyph word qualifies for a read of the tile centres. */
    internal object Centres {
        private const val BORDER = 2
        private const val SIDE = PetalKana.KANA_GRID - 2 * BORDER
        const val POINTS = SIDE * SIDE
        val grid = GRID.copyOfRange(BORDER, BORDER + SIDE)
        val light = crop(LIGHT)
        val dark = crop(DARK)

        /** Keep the original sample spacing. Re-centre and normalize on the smaller support. */
        private fun crop(full: DoubleArray): DoubleArray {
            val out = DoubleArray(PetalKana.KANA_BLURS.size * GLYPHS * POINTS)
            val values = DoubleArray(POINTS)
            for (blur in PetalKana.KANA_BLURS.indices) for (glyph in 0 until GLYPHS) {
                val base = offset(blur, glyph)
                var sum = 0.0
                for (j in 0 until SIDE) for (i in 0 until SIDE) {
                    val value = full[base + (BORDER + j) * PetalKana.KANA_GRID + BORDER + i]
                    values[j * SIDE + i] = value
                    sum += value
                }
                val mean = sum / POINTS
                for (i in values.indices) values[i] -= mean
                val length = norm(values, 0, POINTS)
                // Same groups of eight as the full ink table.
                val first = (blur * GLYPHS + glyph - glyph % 8) * POINTS + glyph % 8
                for (p in values.indices) out[first + 8 * p] = values[p] / length
            }
            return out
        }
    }

    /** The length of `values[offset until offset + count]`, at least `1e-12`. */
    private fun norm(values: DoubleArray, offset: Int, count: Int): Double {
        var sum = 0.0
        for (p in 0 until count) sum += values[offset + p] * values[offset + p]
        return PetalNumerics.max(Math.sqrt(sum), 1e-12)
    }
}

/**
 * The kana reader with its scratch buffers (`observe_band` and `read_kana` of the reference),
 * reused between captures. Not thread-safe: one reader per decoding thread (a [PetalWorkspace]
 * holds one).
 */
internal class PetalKanaReader {
    private companion object {
        const val BANDS = PetalLayout.KANA_BANDS
        const val PILOTS = PetalLayout.KANA_PILOTS
        const val DATA = PetalKana.KANA_DATA_TILES
        const val POINTS = PetalKanaTables.POINTS
        const val GRID_SIDE = PetalKana.KANA_GRID
        const val TAPS = PetalKanaTables.COARSE_POINTS
        const val GLYPHS = PetalGlyphs.GLYPH_COUNT
        const val PADDED_COLUMNS = PetalLayout.KANA_COLUMNS + 2

        /** Step of the coarse pilot search in canvas units. */
        const val COARSE_STEP = 2.0

        /** A pilot whose coarse correlation is below this is not followed further. */
        const val PILOT_COARSE_MIN = 0.35

        /** A pilot whose final correlation is below this is not used. */
        const val PILOT_MIN = 0.5

        val BLURS = PetalKana.KANA_BLURS.size
    }

    private var image: PetalLuma? = null
    private var pose: PetalPose? = null
    private val point = DoubleArray(6)
    private var samples = DoubleArray(POINTS)
    // Swap buffers between full-grid tiles. Only visible, non-flat tiles
    // participate, so the pair may cross a clipped stretch or a pilot.
    private var previousSamples = DoubleArray(POINTS)
    private val previousScores = DoubleArray(PetalGlyphs.GLYPH_COUNT)

    /** The samples, mean and energy of the last [sampleTile] or [sampleDot]. */
    private var count = 0
    private var mean = 0.0
    private var energy = 0.0

    // the best shift of the last search and its correlation
    private var bestX = 0.0
    private var bestY = 0.0
    private var bestScore = 0.0

    // pilots: kept after the coarse search, then found
    private val coarseTile = IntArray(PILOTS)
    private val coarseX = DoubleArray(PILOTS)
    private val coarseY = DoubleArray(PILOTS)
    private var coarseCount = 0
    private val fitX = DoubleArray(PILOTS * BLURS)
    private val fitY = DoubleArray(PILOTS * BLURS)
    private val fitScore = DoubleArray(PILOTS * BLURS)
    private val fitLevel = DoubleArray(PILOTS * BLURS)
    private val foundCentreX = DoubleArray(PILOTS)
    private val foundCentreY = DoubleArray(PILOTS)
    private val foundShiftX = DoubleArray(PILOTS)
    private val foundShiftY = DoubleArray(PILOTS)
    private val foundLevel = DoubleArray(PILOTS)
    private val foundLight = BooleanArray(PILOTS)
    private var foundCount = 0

    // shift field and level lines
    private val fieldX = DoubleArray(3)
    private val fieldY = DoubleArray(3)
    private var fieldCentre = 0.0
    private val normal = Array(3) { DoubleArray(3) }
    private val solveMatrix = Array(3) { DoubleArray(3) }
    private val rightX = DoubleArray(3)
    private val rightY = DoubleArray(3)
    private val solveRight = DoubleArray(3)
    private val solution = DoubleArray(3)
    private val basis = DoubleArray(3)
    private val lineX = DoubleArray(PILOTS)
    private val lineY = DoubleArray(PILOTS)
    private var lightIntercept = 0.0
    private var lightSlope = 0.0
    private var darkIntercept = 0.0
    private var darkSlope = 0.0
    private var lineIntercept = 0.0
    private var lineSlope = 0.0

    // the band's readings, in data order
    private var blur = 0
    private val tileRead = BooleanArray(DATA)
    private val tileLight = BooleanArray(DATA)
    private val tileLevel = DoubleArray(DATA)
    private val presentLevels = DoubleArray(PetalKana.KANA_POLARITY_WORD * 8)
    private val tileMargin = DoubleArray(DATA)
    private val tileGlyph = IntArray(DATA)
    private val tileLead = DoubleArray(DATA)
    private val scores = DoubleArray(PetalGlyphs.GLYPH_COUNT)
    private val compactScores = IntArray(GLYPHS)
    private val lightScores = DoubleArray(DATA * PetalGlyphs.GLYPH_COUNT)
    private val darkScores = DoubleArray(DATA * PetalGlyphs.GLYPH_COUNT)

    // codewords
    private val polarity = ByteArray(PetalKana.KANA_POLARITY_WORD)
    private val polarityConfidence = DoubleArray(PetalKana.KANA_POLARITY_WORD)
    private val glyphs = ByteArray(PetalKana.KANA_GLYPH_WORD)
    private val glyphConfidence = DoubleArray(PetalKana.KANA_GLYPH_WORD)
    private val order = IntArray(PetalKana.KANA_GLYPH_WORD)
    private val polarityTrial = ByteArray(PetalKana.KANA_POLARITY_WORD)
    private val glyphTrial = ByteArray(PetalKana.KANA_GLYPH_WORD)
    private val checkScratch = ByteArray(4 + PetalKana.KANA_GLYPH_ATOMS * PetalLanes.ATOM_LEN)

    /** [PetalKana.readKana] into [results] (four entries in [PetalKanaLane.ALL] order, cleared first). */
    fun read(
        image: PetalLuma,
        frame: PetalDecodedFrame,
        header: PetalLaneHeader,
        skip: BooleanArray,
        results: Array<PetalKanaResult?>,
    ) {
        Arrays.fill(results, null)
        val compact = image.width > 0 && image.height > 0 && compactScale(frame.pose)
        if (compact) {
            this.image = image
            this.pose = frame.pose
        }
        for (band in 0 until BANDS) {
            if (skip[band]) continue
            if (compact && readCompact(band, header, results)) continue
            if (!observeInto(image, frame, band)) continue
            Arrays.fill(polarity, 0.toByte())
            Arrays.fill(polarityConfidence, Double.MAX_VALUE)
            Arrays.fill(glyphs, 0.toByte())
            Arrays.fill(glyphConfidence, Double.MAX_VALUE)
            for (i in 0 until DATA) {
                val read = tileRead[i]
                val light = read && tileLight[i]
                val margin = if (read) tileMargin[i] else 0.0
                val glyph = if (read) tileGlyph[i] else 0
                val lead = if (read) tileLead[i] else 0.0
                if (i < PetalKana.KANA_POLARITY_WORD * 8) {
                    if (light) polarity[i / 8] = (polarity[i / 8].toInt() or (1 shl (7 - i % 8))).toByte()
                    polarityConfidence[i / 8] = PetalNumerics.min(polarityConfidence[i / 8], margin)
                }
                val nibble = if (i % 2 == 0) glyph shl 4 else glyph
                glyphs[i / 2] = (glyphs[i / 2].toInt() or nibble).toByte()
                glyphConfidence[i / 2] = PetalNumerics.min(glyphConfidence[i / 2], lead)
            }
            val polarityLane = PetalKanaLane.of(band, false)
            val glyphLane = PetalKanaLane.of(band, true)
            val signs = PetalKana.decodeKanaWord(polarityLane, header, polarity, polarityConfidence, order, polarityTrial, checkScratch)
                ?: recoverPolarity(polarityLane, header, tileRead, tileLevel)
            results[2 * band] = signs
            results[2 * band + 1] = PetalKana.decodeKanaWord(glyphLane, header, glyphs, glyphConfidence, order, glyphTrial, checkScratch)
                ?: signs?.let { recoverGlyphs(glyphLane, it, tileRead, lightScores, darkScores, tileLead) }
        }
        this.image = null
        this.pose = null
    }

    /** Root mean square of the two projected glyph spans is between 5 and 7.5 pixels. */
    internal fun compactScale(pose: PetalPose): Boolean {
        val centre = PetalLayout.CANVAS / 2.0
        val half = PetalLayout.KANA_GLYPH_BOX / 2.0
        pose.applyInto(centre - half, centre, point, 0)
        pose.applyInto(centre + half, centre, point, 2)
        val x = point[2] - point[0]
        val y = point[3] - point[1]
        pose.applyInto(centre, centre - half, point, 0)
        pose.applyInto(centre, centre + half, point, 2)
        val u = point[2] - point[0]
        val v = point[3] - point[1]
        val span = (x * x + y * y) + (u * u + v * v)
        return span >= 50.0 && span <= 112.5
    }

    /** Sample at the unshifted square pose. Only commit a complete, frame-matched pair. */
    private fun readCompact(band: Int, header: PetalLaneHeader, results: Array<PetalKanaResult?>): Boolean {
        val cache = broadBand ?: BroadBand().also { broadBand = it }
        val taps = cache.samples
        val frame = image!!
        val visible = bandInImage(band, pose!!, frame.width, frame.height)
        var missing = 0
        for (i in 0 until DATA) {
            val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
            tileRead[i] = visible || tileInImage(tile)
            if (i % 2 == 1 && (!tileRead[i - 1] || !tileRead[i])) {
                if (++missing > PetalKana.KANA_GLYPH_PARITY) return false
            }
            if (!tileRead[i]) continue
            mapTile(PetalLayout.TILE_X[tile], PetalLayout.TILE_Y[tile], 0.0, 0.0)
            var sum = 0
            val start = i * TAPS
            eachSample(frame, point, compactGrid) { p, raw ->
                val value = (raw + 0.5).toInt()
                taps[start + p] = value.toDouble()
                sum += value
            }
            tileLevel[i] = sum.toDouble()
        }
        val lane = PetalKanaLane.of(band, false)
        val verified = recoverPolarity(lane, header, tileRead, tileLevel) ?: return false
        cache.prepare(band, PetalKana.encodeKanaLane(lane, verified.result.dataView))
        val decoded = compactGlyphs(band, verified.header, cache) ?: return false
        results[2 * band] = verified
        results[2 * band + 1] = decoded
        return true
    }

    private fun compactGlyphs(band: Int, header: PetalLaneHeader, cache: BroadBand): PetalKanaResult? {
        var darkSum = 0
        var darkCount = 0
        var lightSum = 0
        var lightCount = 0
        for (i in 0 until DATA) {
            if (!tileRead[i]) continue
            tileLight[i] = cache.light(PetalLayout.KANA_DATA_TILES[band * DATA + i])
            if (tileLight[i]) {
                lightSum += tileLevel[i].toInt()
                lightCount += TAPS
            } else {
                darkSum += tileLevel[i].toInt()
                darkCount += TAPS
            }
        }
        if (lightCount == 0 || darkCount == 0) return null
        val dark = (darkSum + darkCount / 2) / darkCount
        val light = (lightSum + lightCount / 2) / lightCount

        val lane = PetalKanaLane.of(band, true)
        var correction: CompactCorrection? = null
        var optical: OpticalCorrection? = null
        for (pass in 0..2) {
            // Reed–Solomon works on glyphTrial. Each retry sees a complete, untouched
            // set of predictions from the preceding pass on exactly the same tiles.
            if (pass == 1) {
                correction = compactCorrection ?: CompactCorrection().also { compactCorrection = it }
                correction.prepare(band, cache, tileRead, tileLight, glyphs, dark, light)
            } else if (pass == 2) {
                optical = opticalCorrection ?: OpticalCorrection(checkNotNull(correction)).also { opticalCorrection = it }
                optical.prepare(band, cache, tileRead, tileLight, glyphs, dark, light)
            }
            val limit = if (optical == null) 68.0 else 52.0
            val uncertainty = compactWord(band, cache, dark, light, correction, optical, limit)
            if (uncertainty > limit) return null
            // A weak word may still guide the next prediction or the final
            // binary solve. Keep the ordinary Reed–Solomon retry limit.
            if (uncertainty > 48.0) continue
            val result = PetalKana.decodeKanaWord(
                lane, header, glyphs, glyphConfidence, order, glyphTrial, checkScratch, retry = true,
            )
            if (result != null) return result
        }
        // The optical word reused the most confident refined predictions. Fill
        // in just those missing score rows before considering alternative glyphs.
        val model = checkNotNull(optical)
        for (i in 0 until DATA) {
            if (!tileRead[i] || tileLead[i] < 0.9) continue
            val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
            val lit = tileLight[i]
            opticalDot(model, cache, tile, i, lit, if (lit) light else dark)
        }
        val resolver = compactResolver ?: PetalKanaResolver().also { compactResolver = it }
        return resolver.resolve(lane, header, model.scores, tileRead, tileLight, cache)
    }

    /** Uncertainty is monotone, so a word above its pass limit can stop early. */
    private fun compactWord(
        band: Int,
        cache: BroadBand,
        dark: Int,
        light: Int,
        correction: CompactCorrection?,
        optical: OpticalCorrection?,
        limit: Double,
    ): Double {
        val lightWeights = if (correction == null) DirectScores.light else RefinedScores.light
        val darkWeights = if (correction == null) DirectScores.dark else RefinedScores.dark
        glyphs.fill(0)
        glyphConfidence.fill(1.0)
        var uncertainty = 0.0
        for (i in 0 until DATA) {
            val byte = i / 2
            if (tileRead[i]) {
                val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
                val first: Int
                // A refined gap of at least 768 gives confidence >= 0.9 exactly.
                if (optical != null && tileLead[i] >= 0.9) {
                    first = optical.prediction(cache.cell(tile))
                    glyphConfidence[byte] *= tileLead[i]
                } else {
                    val lit = tileLight[i]
                    val pedestal = if (lit) light else dark
                    if (optical == null) {
                        val weights = if (lit) lightWeights else darkWeights
                        compactDot(cache.samples, i * TAPS, pedestal, weights, cache.mask(tile))
                        correction?.add(cache, tile, lit, weights.rows, compactScores)
                    } else {
                        opticalDot(optical, cache, tile, i, lit, pedestal)
                    }
                    var best = 0
                    var second = Int.MIN_VALUE
                    for (g in 1 until GLYPHS) {
                        val score = compactScores[g]
                        if (score > compactScores[best]) {
                            second = compactScores[best]
                            best = g
                        } else if (score > second) {
                            second = score
                        }
                    }
                    first = best
                    val d = compactScores[first].toDouble() - second
                    val confidence = d * d / (d * d + 65536.0)
                    if (correction != null && optical == null) tileLead[i] = confidence
                    glyphConfidence[byte] *= confidence
                }
                val nibble = if (i % 2 == 0) first shl 4 else first
                glyphs[byte] = (glyphs[byte].toInt() or nibble).toByte()
            } else {
                glyphConfidence[byte] = 0.0
            }
            if (i % 2 == 1) {
                uncertainty += 1.0 - glyphConfidence[byte]
                if (uncertainty > limit) break
            }
        }
        return uncertainty
    }

    private var compactCorrection: CompactCorrection? = null
    private var opticalCorrection: OpticalCorrection? = null
    private var compactResolver: PetalKanaResolver? = null

    /**
     * Reuse a failed word's samples and guesses to estimate the local bias in each
     * glyph score. Fit light and dark tiles separately in strips of 12 columns.
     * The padded prediction grid never contains pilots, holes or clipped tiles.
     */
    private class CompactCorrection {
        private companion object {
            const val COLUMNS = 12
            const val STRIPS = (PetalLayout.KANA_COLUMNS + COLUMNS - 1) / COLUMNS
            const val GROUPS = 2 * STRIPS

            // The first 41 rows use compactDot's layout. The rest describe
            // individual neighbouring glyphs, then the three group features.
            const val NEIGHBOUR = TAPS + 5
            const val GROUP_TAPS = NEIGHBOUR + 4 * GLYPHS
            const val GROUP_GLYPH = GROUP_TAPS + TAPS
            const val GROUP_MASK = GROUP_GLYPH + GLYPHS
        }

        private val counts = IntArray(GROUPS)
        private val sums = IntArray(GROUPS * TAPS)
        private val bias = IntArray(GROUPS * GLYPHS)
        val guesses = IntArray(PADDED_COLUMNS * (PetalLayout.KANA_ROWS + 2))
        val offsets = intArrayOf(-1, 1, -PADDED_COLUMNS, PADDED_COLUMNS)

        /** Signed one-based glyph IDs leave zero for absent neighbours. */
        fun save(cell: Int, word: ByteArray, i: Int, lit: Boolean): Int {
            val guess = (word[i / 2].toInt() ushr (if (i % 2 == 0) 4 else 0)) and 15
            guesses[cell] = if (lit) guess + 1 else -1 - guess
            return guess
        }

        private fun group(tile: Int, light: Boolean): Int =
            PetalLayout.TILE_COLUMN[tile] / COLUMNS + if (light) STRIPS else 0

        fun prepare(
            band: Int,
            cache: BroadBand,
            read: BooleanArray,
            light: BooleanArray,
            word: ByteArray,
            darkLevel: Int,
            lightLevel: Int,
        ) {
            counts.fill(0)
            sums.fill(0)
            bias.fill(0)
            guesses.fill(0)
            val taps = cache.samples
            for (i in 0 until DATA) {
                if (!read[i]) continue
                val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
                val lit = light[i]
                val group = group(tile, lit)
                val guess = save(cache.cell(tile), word, i, lit)
                counts[group]++
                val pedestal = if (lit) lightLevel else darkLevel
                val start = group * TAPS
                for (p in 0 until TAPS) sums[start + p] += taps[i * TAPS + p].toInt() - pedestal

                val weights = if (lit) PetalKanaWeights.REFINED_LIGHT else PetalKanaWeights.REFINED_DARK
                val at = group * GLYPHS
                val row = (GROUP_GLYPH + guess) * GLYPHS
                for (g in 0 until GLYPHS) bias[at + g] += weights[row + g]
                val mask = cache.mask(tile)
                for (bit in 0 until 4) {
                    if (mask and (1 shl bit) == 0) continue
                    val edge = (GROUP_MASK + bit) * GLYPHS
                    for (g in 0 until GLYPHS) bias[at + g] += weights[edge + g]
                }
            }

            // Linearity lets us multiply the summed taps once per group.
            for (group in 0 until GROUPS) {
                val n = counts[group]
                if (n == 0) continue
                val weights = if (group < STRIPS) PetalKanaWeights.REFINED_DARK else PetalKanaWeights.REFINED_LIGHT
                val at = group * GLYPHS
                for (p in 0 until TAPS) {
                    val sum = sums[group * TAPS + p]
                    val row = (GROUP_TAPS + p) * GLYPHS
                    for (g in 0 until GLYPHS) bias[at + g] += sum * weights[row + g]
                }
                for (g in 0 until GLYPHS) bias[at + g] /= n
            }
        }

        /** Add the group mean and signed contributions from the original neighbouring glyphs. */
        fun add(cache: BroadBand, tile: Int, light: Boolean, weights: IntArray, scores: IntArray) {
            val at = group(tile, light) * GLYPHS
            for (g in 0 until GLYPHS) scores[g] += bias[at + g]
            addNeighbours(cache.cell(tile), NEIGHBOUR, weights, scores)
        }

        fun addNeighbours(cell: Int, firstRow: Int, weights: IntArray, scores: IntArray) {
            for (side in offsets.indices) {
                val guess = guesses[cell + offsets[side]]
                if (guess == 0) continue
                val row = (firstRow + side * GLYPHS + Math.abs(guess) - 1) * GLYPHS
                if (guess > 0) {
                    for (g in 0 until GLYPHS) scores[g] += weights[row + g]
                } else {
                    for (g in 0 until GLYPHS) scores[g] -= weights[row + g]
                }
            }
        }
    }

    /**
     * Fit the broad residual of each polarity after both compact words fail.
     * Pool the existing 6×6 samples into nine 2×2 sums. All visible tiles
     * inform the fit, but only weak predictions need the larger classifier.
     */
    private class OpticalCorrection(val correction: CompactCorrection) {
        companion object {
            private const val BLOCKS = 9
            private const val TERMS = 6
            private const val ADJACENT = TAPS + BLOCKS
            private const val CROSS = ADJACENT + 4 * BLOCKS
            const val FEATURES = CROSS + BLOCKS * TERMS
            const val NEIGHBOUR = FEATURES + 4
            const val INTERCEPT = NEIGHBOUR + 4 * GLYPHS

            // Sum the four mask contributions once for each polarity and mask.
            private val maskProfiles = IntArray(2 * 16 * BLOCKS).also { sums ->
                val profiles = PetalOpticalWeights.PROFILES
                for (side in 0..1) for (mask in 0 until 16) {
                    val at = (side * 16 + mask) * BLOCKS
                    for (bit in 0 until 4) {
                        if (mask and (1 shl bit) == 0) continue
                        val row = (side * (GLYPHS + 4) + GLYPHS + bit) * BLOCKS
                        for (k in 0 until BLOCKS) sums[at + k] += profiles[row + k]
                    }
                }
            }
        }

        /** Replace the three moment sums in place by intercept and slopes in sixteenths. */
        private class Plane {
            private var n = 0
            private var sx = 0
            private var sy = 0
            private var xx = 0
            private var yy = 0
            private val base = IntArray(BLOCKS)
            private val dx = IntArray(BLOCKS)
            private val dy = IntArray(BLOCKS)

            fun clear() {
                n = 0
                sx = 0
                sy = 0
                xx = 0
                yy = 0
                base.fill(0)
                dx.fill(0)
                dy.fill(0)
            }

            fun observe(tile: Int, blocks: IntArray, start: Int, profile: Int, mask: Int) {
                val x = PetalLayout.TILE_COLUMN[tile] - 17
                val y = 2 * PetalLayout.TILE_ROW[tile] - 9
                n++
                sx += x
                sy += y
                xx += x * x
                yy += y * y
                val profiles = PetalOpticalWeights.PROFILES
                for (k in 0 until BLOCKS) {
                    val residual = 8 * blocks[start + k] - profiles[profile + k] - maskProfiles[mask + k]
                    base[k] += residual
                    dx[k] += x * residual
                    dy[k] += y * residual
                }
            }

            fun fit() {
                val count = n.toLong()
                val vx = count * xx - sx.toLong() * sx
                val vy = count * yy - sy.toLong() * sy
                for (k in 0 until BLOCKS) {
                    val sum = base[k].toLong()
                    val bx = if (vx == 0L) 0L else 16L * (count * dx[k] - sx * sum) / vx
                    val by = if (vy == 0L) 0L else 16L * (count * dy[k] - sy * sum) / vy
                    base[k] = ((16L * sum - bx * sx - by * sy) / count).toInt()
                    dx[k] = bx.toInt()
                    dy[k] = by.toInt()
                }
            }

            fun predict(tile: Int, features: IntArray): Int {
                val x = PetalLayout.TILE_COLUMN[tile] - 17
                val y = 2 * PetalLayout.TILE_ROW[tile] - 9
                var sum = 0
                for (k in 0 until BLOCKS) {
                    val residual = ((base[k] + x * dx[k] + y * dy[k] + 8) shr 4).coerceIn(-512, 512)
                    features[TAPS + k] = residual
                    sum += residual
                }
                return sum
            }
        }

        private val dark = Plane()
        private val light = Plane()
        private val pooled = IntArray(correction.guesses.size * BLOCKS)
        private val terms = IntArray(TERMS)
        val features = IntArray(FEATURES)
        val scores = IntArray(DATA * GLYPHS)

        fun prepare(
            band: Int,
            cache: BroadBand,
            read: BooleanArray,
            lit: BooleanArray,
            word: ByteArray,
            darkLevel: Int,
            lightLevel: Int,
        ) {
            dark.clear()
            light.clear()
            pooled.fill(0)
            terms[4] = (2 * (lightLevel - darkLevel - 50)).coerceIn(-32, 32)
            val taps = cache.samples
            for (i in 0 until DATA) {
                if (!read[i]) continue
                val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
                val cell = cache.cell(tile)
                // The same cells were visible in the preceding pass. Replace
                // their guesses before scoring any tile, leaving holes at zero.
                val guess = correction.save(cell, word, i, lit[i])
                val side = if (lit[i]) 1 else 0
                val offset = 4 * if (lit[i]) lightLevel else darkLevel
                val start = cell * BLOCKS
                var p = i * TAPS
                for (k in 0 until BLOCKS) {
                    pooled[start + k] = (taps[p] + taps[p + 1] + taps[p + 6] + taps[p + 7]).toInt() - offset
                    p += if (k % 3 == 2) 8 else 2
                }
                val profile = (side * (GLYPHS + 4) + guess) * BLOCKS
                val mask = (side * 16 + cache.mask(tile)) * BLOCKS
                val plane = if (lit[i]) light else dark
                plane.observe(tile, pooled, start, profile, mask)
            }
            // compactGlyphs requires both polarities before starting any pass.
            dark.fit()
            light.fit()
        }

        fun prediction(cell: Int): Int = Math.abs(correction.guesses[cell]) - 1

        fun describe(tile: Int, cell: Int, samples: DoubleArray, start: Int, lit: Boolean, pedestal: Int) {
            val f = features
            for (p in 0 until TAPS) f[p] = samples[start + p].toInt() - pedestal
            val total = (if (lit) light else dark).predict(tile, f)
            val vertical = f[TAPS + 6] + f[TAPS + 7] + f[TAPS + 8] - f[TAPS] - f[TAPS + 1] - f[TAPS + 2]
            val horizontal = f[TAPS + 2] + f[TAPS + 5] + f[TAPS + 8] - f[TAPS] - f[TAPS + 3] - f[TAPS + 6]
            // Round to nearest with ties toward positive infinity, including negative inputs.
            terms[0] = (total + 36).floorDiv(72).coerceIn(-32, 32)
            terms[1] = (vertical + 18).floorDiv(36).coerceIn(-32, 32)
            terms[2] = (horizontal + 12).floorDiv(24).coerceIn(-32, 32)
            terms[3] = (9 * f[TAPS + 4] - total + 36).floorDiv(72).coerceIn(-32, 32)
            terms[5] = ((pedestal - (if (lit) 182 else 133) + 1) shr 1).coerceIn(-32, 32)
            for (side in correction.offsets.indices) {
                val from = (cell + correction.offsets[side]) * BLOCKS
                System.arraycopy(pooled, from, f, ADJACENT + side * BLOCKS, BLOCKS)
            }
            var at = CROSS
            for (p in 0 until BLOCKS) {
                val value = pooled[cell * BLOCKS + p]
                for (k in 0 until TERMS) f[at++] = (value * terms[k] + 16) shr 5
            }
        }
    }

    private fun opticalDot(optical: OpticalCorrection, cache: BroadBand, tile: Int, i: Int, lit: Boolean, pedestal: Int) {
        val cell = cache.cell(tile)
        optical.describe(tile, cell, cache.samples, i * TAPS, lit, pedestal)
        val weights = if (lit) OpticalScores.light else OpticalScores.dark
        val features = optical.features
        scoreFeatures(weights, cache.mask(tile), OpticalCorrection.FEATURES) { p -> features[p] }
        optical.correction.addNeighbours(cell, OpticalCorrection.NEIGHBOUR, weights.rows, compactScores)
        System.arraycopy(compactScores, 0, optical.scores, i * GLYPHS, GLYPHS)
    }

    private fun compactDot(taps: DoubleArray, start: Int, pedestal: Int, weights: PackedWeights, neighbours: Int) {
        scoreFeatures(weights, neighbours, TAPS) { p -> taps[start + p].toInt() - pedestal }
    }

    /**
     * Six multiplies per feature evaluate all sixteen glyphs. Four packed
     * triples hold signed sums of 21, 21 and 22 bits. Put columns 1, 4, 7
     * and 10 in the wider field to accommodate the optical weights. The
     * last four columns use two pairs of 32-bit sums. These bounds apply
     * before adding the per-mask biases and neighbour terms.
     *
     * Pack by addition. Offsetting each lower sum by half its range before
     * extraction cancels its sign extension into the adjacent field.
     */
    private class PackedWeights(val rows: IntArray, count: Int, biasRow: Int) {
        val packed = LongArray(count * 6).also { out ->
            for (row in 0 until count) {
                val base = row * GLYPHS
                val to = row * 6
                for (p in 0..3) {
                    val k = base + 3 * p
                    out[to + p] = rows[k].toLong() + (rows[k + 2].toLong() shl 21) + (rows[k + 1].toLong() shl 42)
                }
                out[to + 4] = rows[base + 12].toLong() + (rows[base + 13].toLong() shl 32)
                out[to + 5] = rows[base + 14].toLong() + (rows[base + 15].toLong() shl 32)
            }
        }

        // Pre-sum the intercept and edge weights for each possible mask.
        val biases = IntArray(16 * GLYPHS) { i ->
            val mask = i / GLYPHS
            val g = i % GLYPHS
            var value = rows[biasRow * GLYPHS + g]
            for (bit in 0 until 4) {
                if (mask and (1 shl bit) != 0) value += rows[(count + bit) * GLYPHS + g]
            }
            value
        }
    }

    private object DirectScores {
        val light = PackedWeights(PetalKanaWeights.LIGHT, TAPS, TAPS + 4)
        val dark = PackedWeights(PetalKanaWeights.DARK, TAPS, TAPS + 4)
    }

    private object RefinedScores {
        val light = PackedWeights(PetalKanaWeights.REFINED_LIGHT, TAPS, TAPS + 4)
        val dark = PackedWeights(PetalKanaWeights.REFINED_DARK, TAPS, TAPS + 4)
    }

    private object OpticalScores {
        val light = PackedWeights(PetalOpticalWeights.LIGHT, OpticalCorrection.FEATURES, OpticalCorrection.INTERCEPT)
        val dark = PackedWeights(PetalOpticalWeights.DARK, OpticalCorrection.FEATURES, OpticalCorrection.INTERCEPT)
    }

    private inline fun scoreFeatures(
        weights: PackedWeights,
        neighbours: Int,
        count: Int,
        value: (Int) -> Int,
    ) {
        val packed = weights.packed
        val offset = (1L shl 20) + (1L shl 41)
        var a = offset
        var b = offset
        var c = offset
        var d = offset
        var e = 0L
        var f = 0L
        var at = 0
        for (p in 0 until count) {
            val tap = value(p).toLong()
            a += tap * packed[at]
            b += tap * packed[at + 1]
            c += tap * packed[at + 2]
            d += tap * packed[at + 3]
            e += tap * packed[at + 4]
            f += tap * packed[at + 5]
            at += 6
        }
        val biases = weights.biases
        val bias = neighbours * GLYPHS
        compactScores[0] = (a.toInt() and 0x1fffff) - 0x100000 + biases[bias]
        compactScores[1] = (a shr 42).toInt() + biases[bias + 1]
        compactScores[2] = ((a ushr 21).toInt() and 0x1fffff) - 0x100000 + biases[bias + 2]
        compactScores[3] = (b.toInt() and 0x1fffff) - 0x100000 + biases[bias + 3]
        compactScores[4] = (b shr 42).toInt() + biases[bias + 4]
        compactScores[5] = ((b ushr 21).toInt() and 0x1fffff) - 0x100000 + biases[bias + 5]
        compactScores[6] = (c.toInt() and 0x1fffff) - 0x100000 + biases[bias + 6]
        compactScores[7] = (c shr 42).toInt() + biases[bias + 7]
        compactScores[8] = ((c ushr 21).toInt() and 0x1fffff) - 0x100000 + biases[bias + 8]
        compactScores[9] = (d.toInt() and 0x1fffff) - 0x100000 + biases[bias + 9]
        compactScores[10] = (d shr 42).toInt() + biases[bias + 10]
        compactScores[11] = ((d ushr 21).toInt() and 0x1fffff) - 0x100000 + biases[bias + 11]
        compactScores[12] = e.toInt() + biases[bias + 12]
        compactScores[13] = ((e + 0x80000000L) shr 32).toInt() + biases[bias + 13]
        compactScores[14] = f.toInt() + biases[bias + 14]
        compactScores[15] = ((f + 0x80000000L) shr 32).toInt() + biases[bias + 15]
    }

    /** A failed pilot threshold gets one independent fit to the observed polarity tiles. */
    internal fun recoverPolarity(
        lane: PetalKanaLane,
        header: PetalLaneHeader,
        read: BooleanArray,
        levels: DoubleArray,
    ): PetalKanaResult? {
        var count = 0
        for (i in presentLevels.indices) if (read[i]) presentLevels[count++] = levels[i]
        if (count == 0) return null
        val threshold = PetalDecoder.twoMeans(presentLevels, count)
        Arrays.fill(polarity, 0.toByte())
        Arrays.fill(polarityConfidence, Double.MAX_VALUE)
        for (i in presentLevels.indices) {
            val byte = i / 8
            if (read[i] && levels[i] > threshold) {
                polarity[byte] = (polarity[byte].toInt() or (1 shl (7 - i % 8))).toByte()
            }
            val margin = if (read[i]) Math.abs(levels[i] - threshold) else 0.0
            polarityConfidence[byte] = PetalNumerics.min(polarityConfidence[byte], margin)
        }
        return PetalKana.decodeKanaWord(lane, header, polarity, polarityConfidence, order, polarityTrial, checkScratch, retry = true)
    }

    private enum class GlyphRead { FULL, INTERIOR, BROAD, CORRECTED }

    /**
     * The compact read and broad-blur retries reuse the same 6 × 6 sample storage.
     * Preparing the neighbour grid invalidates the previous retry's cache.
     */
    internal class BroadBand {
        private val stride = PADDED_COLUMNS
        private val grid = IntArray(stride * (PetalLayout.KANA_ROWS + 2))
        val samples = DoubleArray(DATA * PetalKanaTables.COARSE_POINTS)
        val energies = DoubleArray(DATA)
        var savedThrough = -1

        fun cell(tile: Int): Int =
            (PetalLayout.TILE_ROW[tile] + 1) * stride + PetalLayout.TILE_COLUMN[tile] + 1

        fun prepare(band: Int, signs: ByteArray) {
            savedThrough = -1
            grid.fill(0)
            for (p in 0 until PILOTS) {
                val tile = PetalLayout.KANA_PILOT_TILES[band * PILOTS + p]
                if (PetalLayout.KANA_PILOT_LIGHT[p]) grid[cell(tile)] = 1
            }
            for (i in 0 until DATA) {
                if (i >= signs.size * 8 || (signs[i / 8].toInt() ushr (7 - i % 8)) and 1 != 0) {
                    grid[cell(PetalLayout.KANA_DATA_TILES[band * DATA + i])] = 1
                }
            }
        }

        fun light(tile: Int): Boolean = grid[cell(tile)] != 0

        fun mask(tile: Int): Int {
            val j = cell(tile)
            return grid[j - 1] or (grid[j + 1] shl 1) or (grid[j - stride] shl 2) or (grid[j + stride] shl 3)
        }
    }

    private var broadBand: BroadBand? = null

    /**
     * Reconstruct the polarity word, including its parity bytes. Only a failed glyph
     * lane pays for the soft read. The two final tiles are always light.
     */
    internal fun recoverGlyphs(
        lane: PetalKanaLane,
        verified: PetalKanaResult,
        read: BooleanArray,
        light: DoubleArray,
        dark: DoubleArray,
        leads: DoubleArray,
    ): PetalKanaResult? {
        val signs = PetalKana.encodeKanaLane(PetalKanaLane.of(lane.band, false), verified.result.dataView)
        val skipFull = blur == PetalKana.KANA_BLURS.lastIndex && fullReadTooUncertain(signs, read, light, dark)
        if (!skipFull) {
            softGlyphs(lane, verified.header, signs, read, light, dark, GlyphRead.FULL)?.let { return it }
        }
        val lead = centreLead(read, leads)
        if (blur != PetalKana.KANA_BLURS.lastIndex) {
            return if (lead >= 0.06) softGlyphs(lane, verified.header, signs, read, light, dark, GlyphRead.INTERIOR) else null
        }
        if (lead < 11.0 / 256) return null
        val band = if (lead < 1.0 / 16) {
            val workspace = broadBand ?: BroadBand().also { broadBand = it }
            workspace.prepare(lane.band, signs)
            workspace
        } else null
        if (lead >= 3.0 / 64) {
            softGlyphs(lane, verified.header, signs, read, light, dark, GlyphRead.BROAD, band)?.let { return it }
        }
        if (band == null) return null
        return softGlyphs(lane, verified.header, signs, read, light, dark, GlyphRead.CORRECTED, band)
    }

    /** Mean original lead on visible tiles, or zero if clipping exceeds the byte parity budget. */
    internal fun centreLead(read: BooleanArray, leads: DoubleArray): Double {
        var missing = 0
        var present = 0
        var sum = 0.0
        for (i in 0 until DATA) {
            if (read[i]) {
                sum += leads[i]
                present++
            }
            if (i % 2 == 1 && (!read[i - 1] || !read[i])) {
                if (++missing > PetalKana.KANA_GLYPH_PARITY) return 0.0
            }
        }
        return sum / present
    }

    /** Sample halfway between the square pose and pilot fit for both retry grids. */
    private fun scoreCentre(band: Int, index: Int, light: Boolean, mode: GlyphRead, cache: BroadBand?) {
        val tile = PetalLayout.KANA_DATA_TILES[band * DATA + index]
        val offset = index * PetalKanaTables.COARSE_POINTS
        if (cache != null && index <= cache.savedThrough) {
            count = PetalKanaTables.COARSE_POINTS
            cache.samples.copyInto(samples, 0, offset, offset + count)
            energy = cache.energies[index]
        } else {
            val x = PetalLayout.TILE_X[tile]
            val y = PetalLayout.TILE_Y[tile]
            val half = PetalLayout.KANA_TILE / 2.0
            shiftAt(x + half, y + half)
            val grid = if (mode == GlyphRead.INTERIOR) PetalKanaTables.Centres.grid else PetalKanaTables.COARSE_GRID
            sampleTile(x, y, solution[0] * 0.5, solution[1] * 0.5, grid)
            if (mode == GlyphRead.BROAD && cache != null) {
                samples.copyInto(cache.samples, offset, 0, count)
                cache.energies[index] = energy
                cache.savedThrough = index
            }
        }
        if (energy <= 1e-9) {
            Arrays.fill(scores, 0.0)
            return
        }
        if (mode == GlyphRead.CORRECTED) {
            val table = PetalKanaTables.BroadBlur.Neighbours
            templateDots(if (light) table.light else table.dark, 0)
            val bias = if (light) table.lightBias else table.darkBias
            val start = cache!!.mask(tile) * PetalGlyphs.GLYPH_COUNT
            for (g in scores.indices) scores[g] -= bias[start + g]
            return
        }
        if (mode == GlyphRead.BROAD) {
            val table = PetalKanaTables.BroadBlur
            templateDots(if (light) table.light else table.dark, 0)
            return
        }
        val templates = if (light) PetalKanaTables.Centres.light else PetalKanaTables.Centres.dark
        templateDots(templates, blur * PetalGlyphs.GLYPH_COUNT * PetalKanaTables.Centres.POINTS)
        val root = Math.sqrt(energy)
        for (g in scores.indices) scores[g] /= root
    }

    /**
     * Reject a hopeless full-grid read before evaluating thousands of exponentials.
     * For x <= 0, max(0, 1 + x/64)^64 <= exp(x), so the resulting probability
     * is an upper bound. Use a margin for rounding. Never rank or accept a word
     * from this bound, and still try the independent grid.
     */
    internal fun fullReadTooUncertain(
        signs: ByteArray,
        read: BooleanArray,
        light: DoubleArray,
        dark: DoubleArray,
    ): Boolean {
        var uncertainty = 0.0
        var weight = 1.0
        for (i in 0 until DATA) {
            if (read[i]) {
                val isLight = i >= signs.size * 8 || (signs[i / 8].toInt() ushr (7 - i % 8)) and 1 != 0
                val values = if (isLight) light else dark
                val offset = i * PetalGlyphs.GLYPH_COUNT
                val best = values[offset + bestGlyph(values, offset)]
                val scale = 0.125 / (1.01 - best)
                var mass = 0.0
                for (g in 0 until PetalGlyphs.GLYPH_COUNT) {
                    var p = 1.0 + (values[offset + g] - best) * scale
                    if (p <= 0.0) continue
                    p *= p
                    p *= p
                    p *= p
                    p *= p
                    p *= p
                    mass += p * p
                }
                weight /= mass
            } else {
                weight = 0.0
            }
            if (i % 2 == 1) {
                uncertainty += 1.0 - weight
                if (uncertainty > 48.0 + 1e-8) return true
                weight = 1.0
            }
        }
        return false
    }

    /** All trials use the same polarity, uncertainty limit, erasures and exact frame check. */
    private fun softGlyphs(
        lane: PetalKanaLane,
        header: PetalLaneHeader,
        signs: ByteArray,
        read: BooleanArray,
        light: DoubleArray,
        dark: DoubleArray,
        mode: GlyphRead,
        cache: BroadBand? = null,
    ): PetalKanaResult? {
        Arrays.fill(glyphs, 0.toByte())
        Arrays.fill(glyphConfidence, 1.0)
        val centres = mode != GlyphRead.FULL
        val broad = mode == GlyphRead.BROAD || mode == GlyphRead.CORRECTED
        var uncertainty = 0.0
        for (i in 0 until DATA) {
            val byte = i / 2
            if (read[i]) {
                val isLight = i >= signs.size * 8 || (signs[i / 8].toInt() ushr (7 - i % 8)) and 1 != 0
                if (centres) scoreCentre(lane.band, i, isLight, mode, cache)
                val values = if (centres) scores else if (isLight) light else dark
                val offset = if (centres) 0 else i * PetalGlyphs.GLYPH_COUNT
                val first = bestGlyph(values, offset)
                val nibble = if (i % 2 == 0) first shl 4 else first
                glyphs[byte] = (glyphs[byte].toInt() or nibble).toByte()
                glyphConfidence[byte] *= if (broad) {
                    PetalKanaTables.BroadBlur.confidence(scores, first, energy, mode == GlyphRead.CORRECTED)
                } else {
                    // Normalize all 16 correlations. Poor template matches spread the mass.
                    val best = values[offset + first]
                    var mass = 0.0
                    for (g in 0 until PetalGlyphs.GLYPH_COUNT) {
                        mass += StrictMath.exp((values[offset + g] - best) * 8.0 / (1.01 - best))
                    }
                    1.0 / mass
                }
            } else {
                glyphConfidence[byte] = 0.0
            }
            if (i % 2 == 1) {
                uncertainty += 1.0 - glyphConfidence[byte]
                if (uncertainty > 48.0) return null
            }
        }
        return PetalKana.decodeKanaWord(lane, header, glyphs, glyphConfidence, order, glyphTrial, checkScratch, retry = true)
    }

    /** Correlation ties go to the first glyph in the alphabet. */
    private fun bestGlyph(values: DoubleArray, offset: Int): Int {
        var first = 0
        for (g in 1 until PetalGlyphs.GLYPH_COUNT) if (values[offset + g] > values[offset + first]) first = g
        return first
    }

    /** [PetalKana.observeBand]. */
    fun observe(image: PetalLuma, frame: PetalDecodedFrame, band: Int): PetalBandReading? {
        if (!observeInto(image, frame, band)) return null
        val tiles = ArrayList<PetalTileReading?>(DATA)
        for (i in 0 until DATA) {
            tiles += if (tileRead[i]) {
                PetalTileReading(PetalLayout.KANA_DATA_TILES[band * DATA + i], tileLight[i], tileMargin[i], tileGlyph[i], tileLead[i])
            } else {
                null
            }
        }
        this.image = null
        this.pose = null
        return PetalBandReading(PetalKana.KANA_BLURS[blur], foundCount, java.util.Collections.unmodifiableList(tiles))
    }

    /**
     * Reads band [band]'s data tiles into the tile arrays; `false` when fewer than two pilots are
     * found or the pilots show no contrast between light and dark tiles.
     */
    private fun observeInto(image: PetalLuma, frame: PetalDecodedFrame, band: Int): Boolean {
        if (image.width <= 0 || image.height <= 0) return false
        this.image = image
        this.pose = frame.pose
        // coarse search of every pilot in view
        coarseCount = 0
        for (p in 0 until PILOTS) {
            val tile = PetalLayout.KANA_PILOT_TILES[band * PILOTS + p]
            if (!tileInImage(tile)) continue
            coarsePilot(tile)
            if (bestScore >= PILOT_COARSE_MIN) {
                coarseTile[coarseCount] = tile
                coarseX[coarseCount] = bestX
                coarseY[coarseCount] = bestY
                coarseCount += 1
            }
        }
        if (coarseCount < 2) return false
        // Score each of the nine shifts once against all blur templates.
        for (c in 0 until coarseCount) {
            scoreShift(c, 0, BLURS, coarseX[c], coarseY[c], reset = true)
            refinePilot(c, 0, BLURS, 1.0)
        }
        // Sum in pilot order. Equal scores keep the first blur.
        blur = 0
        var best = -Double.MAX_VALUE
        for (index in PetalKana.KANA_BLURS.indices) {
            var sum = 0.0
            for (c in 0 until coarseCount) {
                sum += fitScore[c * BLURS + index]
            }
            if (sum > best) {
                best = sum
                blur = index
            }
        }
        foundCount = 0
        for (c in 0 until coarseCount) {
            val tile = coarseTile[c]
            refinePilot(c, blur, blur + 1, 0.5)
            refinePilot(c, blur, blur + 1, 0.25)
            val at = c * BLURS + blur
            if (fitScore[at] < PILOT_MIN) continue
            val half = PetalLayout.KANA_TILE / 2.0
            foundCentreX[foundCount] = PetalLayout.TILE_X[tile] + half
            foundCentreY[foundCount] = PetalLayout.TILE_Y[tile] + half
            foundShiftX[foundCount] = fitX[at]
            foundShiftY[foundCount] = fitY[at]
            foundLevel[foundCount] = fitLevel[at]
            foundLight[foundCount] = PetalLayout.KANA_PILOT_LIGHT[PetalLayout.TILE_PILOT[tile]]
            foundCount += 1
        }
        if (foundCount < 2) return false
        fitShiftField()
        if (!levelLine(true)) return false
        lightIntercept = lineIntercept
        lightSlope = lineSlope
        if (!levelLine(false)) return false
        darkIntercept = lineIntercept
        darkSlope = lineSlope
        val inside = PetalKanaTables.INSIDE
        val ink = PetalKanaTables.INK
        val visible = bandInImage(band, frame.pose, image.width, image.height)
        var pending = -1
        var pendingInside = 0.0
        var pendingRoot = 0.0
        val inkOffset = PetalKanaTables.offset(blur, 0)
        for (i in 0 until DATA) {
            val tile = PetalLayout.KANA_DATA_TILES[band * DATA + i]
            tileRead[i] = false
            if (!visible && !tileInImage(tile)) continue
            val x0 = PetalLayout.TILE_X[tile]
            val y0 = PetalLayout.TILE_Y[tile]
            val half = PetalLayout.KANA_TILE / 2.0
            val centreX = x0 + half
            val x = (centreX - PetalLayout.CANVAS / 2.0) / 512.0
            val high = lightIntercept + lightSlope * x
            val low = darkIntercept + darkSlope * x
            val halfContrast = (high - low) / 2.0
            if (halfContrast <= 1.0) continue
            val threshold = (high + low) / 2.0
            shiftAt(centreX, y0 + half)
            val insideDot = sampleDot(x0, y0, solution[0], solution[1], PetalKanaTables.GRID, inside, blur * POINTS)
            tileRead[i] = true
            tileLevel[i] = mean
            tileLight[i] = mean > threshold
            tileMargin[i] = Math.abs(mean - threshold) / halfContrast
            if (!(energy > 1e-9)) {
                val offset = i * PetalGlyphs.GLYPH_COUNT
                Arrays.fill(lightScores, offset, offset + PetalGlyphs.GLYPH_COUNT, 0.0)
                Arrays.fill(darkScores, offset, offset + PetalGlyphs.GLYPH_COUNT, 0.0)
                tileGlyph[i] = 0
                tileLead[i] = 0.0
                continue
            }
            val root = Math.sqrt(energy)
            if (pending < 0) {
                val tmp = previousSamples
                previousSamples = samples
                samples = tmp
                pending = i
                pendingInside = insideDot
                pendingRoot = root
            } else {
                pairDots(ink, inkOffset)
                rankTile(pending, pendingInside, pendingRoot, previousScores)
                rankTile(i, insideDot, root, scores)
                pending = -1
            }
        }
        // With an odd number of tiles, restore the unmatched sample buffer
        // for a single score even if later flat tiles overwrote the other one.
        if (pending >= 0) {
            val tmp = previousSamples
            previousSamples = samples
            samples = tmp
            templateDots(ink, inkOffset)
            rankTile(pending, pendingInside, pendingRoot, scores)
        }
        return true
    }

    /** A light template is the inside less the ink, so the same dot products give both polarities. */
    private fun rankTile(i: Int, insideDot: Double, root: Double, scores: DoubleArray) {
        val lightNorm = PetalKanaTables.LIGHT_NORM
        val darkNorm = PetalKanaTables.DARK_NORM
        val normOffset = blur * PetalGlyphs.GLYPH_COUNT
        val offset = i * PetalGlyphs.GLYPH_COUNT
        var first = 0
        var best = -Double.MAX_VALUE
        var second = -Double.MAX_VALUE
        for (g in 0 until PetalGlyphs.GLYPH_COUNT) {
            val inkDot = scores[g]
            val norms = normOffset + g
            val light = (insideDot - inkDot) / lightNorm[norms] / root
            val dark = inkDot / darkNorm[norms] / root
            lightScores[offset + g] = light
            darkScores[offset + g] = dark
            // Both correlations are finite. Rank them during this pass.
            // Equal scores keep the earlier glyph.
            val score = if (light > dark) light else dark
            if (score > best) {
                second = best
                best = score
                first = g
            } else if (score > second) {
                second = score
            }
        }
        tileGlyph[i] = first
        tileLead[i] = best - second
    }

    /** Share each template load across two tiles. Keep both sums in grid order. */
    private fun pairDots(templates: DoubleArray, start: Int) {
        val av = previousSamples
        val bv = samples
        val aScores = previousScores
        val bScores = scores
        for (group in 0 until PetalGlyphs.GLYPH_COUNT / 8) {
            val base = 8 * group
            var at = start + base * POINTS
            var a0 = 0.0
            var a1 = 0.0
            var a2 = 0.0
            var a3 = 0.0
            var a4 = 0.0
            var a5 = 0.0
            var a6 = 0.0
            var a7 = 0.0
            var b0 = 0.0
            var b1 = 0.0
            var b2 = 0.0
            var b3 = 0.0
            var b4 = 0.0
            var b5 = 0.0
            var b6 = 0.0
            var b7 = 0.0
            for (i in 0 until POINTS) {
                val x = av[i]
                val y = bv[i]
                val t0 = templates[at]
                a0 += x * t0
                b0 += y * t0
                val t1 = templates[at + 1]
                a1 += x * t1
                b1 += y * t1
                val t2 = templates[at + 2]
                a2 += x * t2
                b2 += y * t2
                val t3 = templates[at + 3]
                a3 += x * t3
                b3 += y * t3
                val t4 = templates[at + 4]
                a4 += x * t4
                b4 += y * t4
                val t5 = templates[at + 5]
                a5 += x * t5
                b5 += y * t5
                val t6 = templates[at + 6]
                a6 += x * t6
                b6 += y * t6
                val t7 = templates[at + 7]
                a7 += x * t7
                b7 += y * t7
                at += 8
            }
            aScores[base] = a0
            aScores[base + 1] = a1
            aScores[base + 2] = a2
            aScores[base + 3] = a3
            aScores[base + 4] = a4
            aScores[base + 5] = a5
            aScores[base + 6] = a6
            aScores[base + 7] = a7
            bScores[base] = b0
            bScores[base + 1] = b1
            bScores[base + 2] = b2
            bScores[base + 3] = b3
            bScores[base + 4] = b4
            bScores[base + 5] = b5
            bScores[base + 6] = b6
            bScores[base + 7] = b7
        }
    }

    /**
     * Coarse search of a pilot: shifts on a [COARSE_STEP] grid within its reach, sampled on the
     * coarse grid under the coarse template; leaves the best shift in [bestX], [bestY] and its
     * correlation in [bestScore].
     */
    private fun coarsePilot(tile: Int) {
        val pilot = PetalLayout.TILE_PILOT[tile]
        val glyph = PetalLayout.KANA_PILOT_GLYPHS[pilot]
        val template = if (PetalLayout.KANA_PILOT_LIGHT[pilot]) PetalKanaTables.COARSE_LIGHT else PetalKanaTables.COARSE_DARK
        val offset = glyph * PetalKanaTables.COARSE_POINTS
        val steps = Math.floor(pilotReach(PetalLayout.TILE_Y[tile] + PetalLayout.KANA_TILE / 2.0) / COARSE_STEP).toInt()
        var bx = 0.0
        var by = 0.0
        var best = -Double.MAX_VALUE
        for (dy in -steps..steps) {
            for (dx in -steps..steps) {
                val sx = COARSE_STEP * dx.toDouble()
                val sy = COARSE_STEP * dy.toDouble()
                val product = sampleDot(
                    PetalLayout.TILE_X[tile], PetalLayout.TILE_Y[tile], sx, sy,
                    PetalKanaTables.COARSE_GRID, template, offset,
                )
                val score = if (energy <= 1e-9) 0.0 else product / Math.sqrt(energy)
                if (score > best) {
                    bx = sx
                    by = sy
                    best = score
                }
            }
        }
        bestX = bx
        bestY = by
        bestScore = best
    }

    /**
     * Try the eight neighbours in row order, keeping the previous winner's score and level at
     * the centre. Blurs are searched together only when they share the same starting shift.
     */
    private fun refinePilot(c: Int, first: Int, end: Int, step: Double) {
        val centreX = fitX[c * BLURS + first]
        val centreY = fitY[c * BLURS + first]
        for (dy in -1..1) {
            for (dx in -1..1) {
                if (dx == 0 && dy == 0) continue
                scoreShift(c, first, end, centreX + step * dx.toDouble(), centreY + step * dy.toDouble())
            }
        }
    }

    /**
     * The first shift initializes every candidate. Strict comparison then keeps the centre on
     * a tie, including when a reader is reused.
     */
    private fun scoreShift(c: Int, first: Int, end: Int, sx: Double, sy: Double, reset: Boolean = false) {
        val tile = coarseTile[c]
        val pilot = PetalLayout.TILE_PILOT[tile]
        val glyph = PetalLayout.KANA_PILOT_GLYPHS[pilot]
        val templates = if (PetalLayout.KANA_PILOT_LIGHT[pilot]) PetalKanaTables.LIGHT else PetalKanaTables.DARK
        sampleRaw(PetalLayout.TILE_X[tile], PetalLayout.TILE_Y[tile], sx, sy, PetalKanaTables.GRID)
        val values = samples
        val m = mean
        val offset = PetalKanaTables.offset(first, glyph)
        val out = scores
        var e = 0.0
        var d0 = 0.0
        if (end == first + 1) {
            for (p in 0 until POINTS) {
                val v = values[p] - m
                e += v * v
                d0 += v * templates[offset + p]
            }
        } else {
            // The first pass scores all five blurs. Share the centred
            // tap without changing the order in any of the five sums.
            val stride = POINTS * PetalGlyphs.GLYPH_COUNT
            var d1 = 0.0
            var d2 = 0.0
            var d3 = 0.0
            var d4 = 0.0
            for (p in 0 until POINTS) {
                val v = values[p] - m
                val j = offset + p
                e += v * v
                d0 += v * templates[j]
                d1 += v * templates[j + stride]
                d2 += v * templates[j + 2 * stride]
                d3 += v * templates[j + 3 * stride]
                d4 += v * templates[j + 4 * stride]
            }
            out[1] = d1
            out[2] = d2
            out[3] = d3
            out[4] = d4
        }
        out[first] = d0
        val root = if (e <= 1e-9) 0.0 else Math.sqrt(e)
        for (index in first until end) {
            val product = out[index]
            val score = if (root == 0.0) 0.0 else product / root
            val at = c * BLURS + index
            if (reset || score > fitScore[at]) {
                fitX[at] = sx
                fitY[at] = sy
                fitScore[at] = score
                fitLevel[at] = mean
            }
        }
    }

    /**
     * Compute the first template product while centring each sample and
     * accumulating energy. Each sum keeps its original grid order. Retain
     * the centred samples for the glyph templates.
     */
    private fun sampleDot(
        x: Double,
        y: Double,
        sx: Double,
        sy: Double,
        grid: DoubleArray,
        templates: DoubleArray,
        offset: Int,
    ): Double {
        sampleRaw(x, y, sx, sy, grid)
        val m = mean
        val values = samples
        var dot = 0.0
        var e = 0.0
        for (i in 0 until count) {
            val centred = values[i] - m
            values[i] = centred
            e += centred * centred
            dot += centred * templates[offset + i]
        }
        energy = e
        return dot
    }

    /**
     * Samples the tile whose top-left corner is `(x, y)` (square coordinates), moved by
     * `(sx, sy)`, at the [grid] × [grid] points into [samples]: the pose maps the tile's centre `o`
     * and the points one unit to its right and below it (`o + u`, `o + v`), and grid point `(a, b)`
     * from the centre is sampled at `(o + b·v) + a·u`.
     * Save the sum divided by the sample count in [mean] for centring.
     */
    private fun sampleRaw(x: Double, y: Double, sx: Double, sy: Double, grid: DoubleArray) {
        mapTile(x, y, sx, sy)
        val sum = sampleGrid(image!!, point, grid, samples)
        count = grid.size * grid.size
        mean = sum / count.toDouble()
    }

    private fun mapTile(x: Double, y: Double, sx: Double, sy: Double) {
        val pose = pose!!
        val p = point
        val half = PetalLayout.KANA_TILE / 2.0
        val cx = x + half + sx
        val cy = y + half + sy
        pose.applyInto(cx, cy, p, 0)
        pose.applyInto(cx + 1.0, cy, p, 2)
        pose.applyInto(cx, cy + 1.0, p, 4)
    }

    /** The verified-polarity retry needs only glyph templates, with no inside dot. */
    private fun sampleTile(x: Double, y: Double, sx: Double, sy: Double, grid: DoubleArray) {
        sampleRaw(x, y, sx, sy, grid)
        val m = mean
        var e = 0.0
        for (k in 0 until count) {
            val centred = samples[k] - m
            samples[k] = centred
            e += centred * centred
        }
        energy = e
    }

    /**
     * Bilinear samples in grid order, plus their sum. All grids lie strictly within
     * the square. Its affine extrema bound every tap even with tilt or mirroring. Use
     * the same row-then-column arithmetic for the bounds as for the samples.
     */
    internal fun sampleGrid(image: PetalLuma, p: DoubleArray, grid: DoubleArray, out: DoubleArray): Double {
        var sum = 0.0
        eachSample(image, p, grid) { index, value ->
            out[index] = value
            sum += value
        }
        return sum
    }

    private inline fun eachSample(
        image: PetalLuma,
        p: DoubleArray,
        grid: DoubleArray,
        accept: (Int, Double) -> Unit,
    ) {
        val ux = p[2] - p[0]
        val uy = p[3] - p[1]
        val vx = p[4] - p[0]
        val vy = p[5] - p[1]
        val half = PetalLayout.KANA_TILE / 2.0
        val bx = half * Math.abs(vx)
        val by = half * Math.abs(vy)
        val ax = half * Math.abs(ux)
        val ay = half * Math.abs(uy)
        val pixels = image.pixels
        val width = image.width
        var index = 0
        if (!(p[0] - bx - ax >= 0.5 && p[0] + bx + ax < width - 0.5 &&
                p[1] - by - ay >= 0.5 && p[1] + by + ay < image.height - 0.5)) {
            for (b in grid) {
                val rowX = p[0] + b * vx
                val rowY = p[1] + b * vy
                for (a in grid) {
                    val value = image.sample(rowX + a * ux, rowY + a * uy)
                    accept(index++, value)
                }
            }
            return
        }
        for (b in grid) {
            val rowX = p[0] + b * vx
            val rowY = p[1] + b * vy
            for (a in grid) {
                val fx = rowX + a * ux - 0.5
                val fy = rowY + a * uy - 0.5
                val x0 = fx.toInt()
                val y0 = fy.toInt()
                val tx = fx - x0.toDouble()
                val ty = fy - y0.toDouble()
                val at = y0 * width + x0
                val top = (pixels[at].toInt() and 255) * (1.0 - tx) + (pixels[at + 1].toInt() and 255) * tx
                val bottom = (pixels[at + width].toInt() and 255) * (1.0 - tx) + (pixels[at + width + 1].toInt() and 255) * tx
                val value = top * (1.0 - ty) + bottom * ty
                accept(index++, value)
            }
        }
    }

    /** Eight independent sums share each sample load. Each sum keeps the original grid order. */
    private fun templateDots(templates: DoubleArray, offset: Int) {
        val values = samples
        val n = count
        for (group in 0 until PetalGlyphs.GLYPH_COUNT / 8) {
            val glyph = 8 * group
            var at = offset + glyph * n
            var a = 0.0
            var b = 0.0
            var c = 0.0
            var d = 0.0
            var e = 0.0
            var f = 0.0
            var g = 0.0
            var h = 0.0
            for (i in 0 until n) {
                val v = values[i]
                a += v * templates[at]
                b += v * templates[at + 1]
                c += v * templates[at + 2]
                d += v * templates[at + 3]
                e += v * templates[at + 4]
                f += v * templates[at + 5]
                g += v * templates[at + 6]
                h += v * templates[at + 7]
                at += 8
            }
            scores[glyph] = a
            scores[glyph + 1] = b
            scores[glyph + 2] = c
            scores[glyph + 3] = d
            scores[glyph + 4] = e
            scores[glyph + 5] = f
            scores[glyph + 6] = g
            scores[glyph + 7] = h
        }
    }

    /**
     * Certify the whole unshifted band with interval bounds in the order of
     * PetalPose.applyInto. If the denominator may cross zero, or if any bound
     * reaches the frame edge, keep checking each tile's four corners as usual.
     */
    internal fun bandInImage(band: Int, pose: PetalPose, width: Int, height: Int): Boolean {
        val side = PetalLayout.CANVAS
        val top = if (band == 0) -PetalLayout.KANA_BAND_HEIGHT else side + PetalLayout.KANA_GAP
        val bottom = if (band == 0) -PetalLayout.KANA_GAP else side + PetalLayout.KANA_BAND_HEIGHT
        val m = pose.homography.m
        val bounds = point
        for (row in 0..2) {
            val at = 3 * row
            val x = m[at] * side
            val y0 = m[at + 1] * top
            val y1 = m[at + 1] * bottom
            bounds[row] = Math.min(x, 0.0) + Math.min(y0, y1) + m[at + 2]
            bounds[row + 3] = Math.max(x, 0.0) + Math.max(y0, y1) + m[at + 2]
        }
        val minW = bounds[2]
        val maxW = bounds[5]
        if (!(minW > 0.0 && maxW.isFinite())) return false
        for (axis in 0..1) {
            val lo = bounds[axis]
            val hi = bounds[axis + 3]
            bounds[axis] = lo / if (lo < 0.0) minW else maxW
            bounds[axis + 3] = hi / if (hi > 0.0) minW else maxW
        }
        if (pose.distortion == 0.0) {
            return bounds[0] >= 0.0 && bounds[3] < width && bounds[1] >= 0.0 && bounds[4] < height
        }
        val cx = pose.centerX
        val cy = pose.centerY
        val dx = Math.max(Math.abs(bounds[0] - cx), Math.abs(bounds[3] - cx))
        val dy = Math.max(Math.abs(bounds[1] - cy), Math.abs(bounds[4] - cy))
        val factor = 1.0 + pose.distortion * (dx * dx + dy * dy) / pose.scale2
        val reach = Math.max(1.0, Math.abs(factor))
        return cx - dx * reach >= 0.0 && cx + dx * reach < width &&
            cy - dy * reach >= 0.0 && cy + dy * reach < height
    }

    /** Whether every corner of [tile] maps inside the image. */
    private fun tileInImage(tile: Int): Boolean {
        val image = image!!
        val pose = pose!!
        val x = PetalLayout.TILE_X[tile]
        val y = PetalLayout.TILE_Y[tile]
        val side = PetalLayout.KANA_TILE
        val width = image.width.toDouble()
        val height = image.height.toDouble()
        for (corner in 0 until 4) {
            val u = if (corner % 2 == 1) side else 0.0
            val v = if (corner >= 2) side else 0.0
            pose.applyInto(x + u, y + v, point, 0)
            val px = point[0]
            val py = point[1]
            if (!(px >= 0.0 && py >= 0.0 && px < width && py < height)) return false
        }
        return true
    }

    /**
     * How far (canvas units) the pose can miss a pilot centred `y` units down the square (negative
     * above it): 4 units at the square's edge, growing by 10 over a band's 290-unit height.
     */
    private fun pilotReach(y: Double): Double {
        val beyond = if (y < 0.0) -y else y - PetalLayout.CANVAS
        return 4.0 + 10.0 * PetalNumerics.min(PetalNumerics.max(beyond, 0.0) / 290.0, 1.2)
    }

    /**
     * Fits the band's shift field to the found pilots: per axis an affine function of the tile
     * centre (`x` scaled by 512 around the square's middle, `y` by 145 around the pilots' mean) by
     * least squares, or their mean shift when fewer than three pilots fit one.
     */
    private fun fitShiftField() {
        val n = foundCount.toDouble()
        var sumY = 0.0
        for (p in 0 until foundCount) sumY += foundCentreY[p]
        fieldCentre = sumY / n
        var meanX = 0.0
        for (p in 0 until foundCount) meanX += foundShiftX[p]
        var meanY = 0.0
        for (p in 0 until foundCount) meanY += foundShiftY[p]
        fieldX[0] = meanX / n
        fieldX[1] = 0.0
        fieldX[2] = 0.0
        fieldY[0] = meanY / n
        fieldY[1] = 0.0
        fieldY[2] = 0.0
        if (foundCount < 3) return
        for (i in 0 until 3) {
            Arrays.fill(normal[i], 0.0)
            rightX[i] = 0.0
            rightY[i] = 0.0
        }
        for (p in 0 until foundCount) {
            basis[0] = 1.0
            basis[1] = (foundCentreX[p] - PetalLayout.CANVAS / 2.0) / 512.0
            basis[2] = (foundCentreY[p] - fieldCentre) / 145.0
            for (i in 0 until 3) {
                for (j in 0 until 3) normal[i][j] += basis[i] * basis[j]
                rightX[i] += basis[i] * foundShiftX[p]
                rightY[i] += basis[i] * foundShiftY[p]
            }
        }
        if (!solve3(rightX)) return
        val x0 = solution[0]
        val x1 = solution[1]
        val x2 = solution[2]
        if (!solve3(rightY)) return
        fieldX[0] = x0
        fieldX[1] = x1
        fieldX[2] = x2
        fieldY[0] = solution[0]
        fieldY[1] = solution[1]
        fieldY[2] = solution[2]
    }

    /** The shift of the field at the tile centre `(x, y)`, into `solution[0]`, `solution[1]`. */
    private fun shiftAt(x: Double, y: Double) {
        val b1 = (x - PetalLayout.CANVAS / 2.0) / 512.0
        val b2 = (y - fieldCentre) / 145.0
        val sx = fieldX[0] * 1.0 + fieldX[1] * b1 + fieldX[2] * b2
        val sy = fieldY[0] * 1.0 + fieldY[1] * b1 + fieldY[2] * b2
        solution[0] = sx
        solution[1] = sy
    }

    /**
     * Solves `normal · s = right` by Gauss–Jordan elimination with partial pivoting into
     * [solution]; `false` when a pivot is below `1e-9`. Of equal pivots the last wins, as Rust's
     * `max_by` picks.
     */
    private fun solve3(right: DoubleArray): Boolean {
        val m = solveMatrix
        val r = solveRight
        for (i in 0 until 3) {
            System.arraycopy(normal[i], 0, m[i], 0, 3)
            r[i] = right[i]
        }
        for (col in 0 until 3) {
            var pivot = col
            for (row in col + 1 until 3) {
                if (PetalNumerics.totalCompare(Math.abs(m[row][col]), Math.abs(m[pivot][col])) >= 0) pivot = row
            }
            if (Math.abs(m[pivot][col]) < 1e-9) return false
            val swapRow = m[col]
            m[col] = m[pivot]
            m[pivot] = swapRow
            val swapValue = r[col]
            r[col] = r[pivot]
            r[pivot] = swapValue
            for (row in 0 until 3) {
                if (row == col) continue
                val factor = m[row][col] / m[col][col]
                val pivotRow = m[col]
                for (k in col until 3) m[row][k] -= factor * pivotRow[k]
                r[row] -= factor * r[col]
            }
        }
        solution[0] = r[0] / m[0][0]
        solution[1] = r[1] / m[1][1]
        solution[2] = r[2] / m[2][2]
        return true
    }

    /**
     * A level that varies linearly across the band, fitted by least squares to the levels of the
     * light ([light]) or dark found pilots against `(x − 512) / 512`; a constant when the pilots do
     * not spread. Leaves it in [lineIntercept] and [lineSlope]; `false` without such pilots.
     */
    private fun levelLine(light: Boolean): Boolean {
        var count = 0
        for (p in 0 until foundCount) {
            if (foundLight[p] != light) continue
            lineX[count] = (foundCentreX[p] - PetalLayout.CANVAS / 2.0) / 512.0
            lineY[count] = foundLevel[p]
            count += 1
        }
        if (count == 0) return false
        val n = count.toDouble()
        var sx = 0.0
        for (p in 0 until count) sx += lineX[p]
        val mx = sx / n
        var sy = 0.0
        for (p in 0 until count) sy += lineY[p]
        val my = sy / n
        var sxx = 0.0
        for (p in 0 until count) sxx += (lineX[p] - mx) * (lineX[p] - mx)
        if (sxx < 1e-6) {
            lineIntercept = my
            lineSlope = 0.0
            return true
        }
        var sxy = 0.0
        for (p in 0 until count) sxy += (lineX[p] - mx) * (lineY[p] - my)
        val slope = sxy / sxx
        lineIntercept = my - slope * mx
        lineSlope = slope
        return true
    }
}
