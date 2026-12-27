import Foundation

/// One of the four kana lanes of a card: the polarity lane (`P0`, `P1`) and the
/// glyph lane (`K0`, `K1`) of the band above the square (0) and of the band
/// below it (1). Each is one Reed–Solomon codeword, XOR-whitened with a fixed
/// xorshift32 sequence (see ``PetalKana``).
public enum PetalKanaLane: Int, CaseIterable, Hashable, Sendable {
    /// The light or dark tiles of the band above the square.
    case p0
    /// The katakana of the band above the square.
    case k0
    /// The light or dark tiles of the band below the square.
    case p1
    /// The katakana of the band below the square.
    case k1

    /// The polarity (`glyph` false) or glyph lane of `band` (`0..<2`); `nil`
    /// for a band out of range.
    public init?(band: Int, glyph: Bool) {
        guard (0..<PetalLayout.kanaBands).contains(band) else { return nil }
        self.init(rawValue: 2 * band + (glyph ? 1 : 0))
    }

    /// Band: 0 above the square, 1 below it.
    public var band: Int { rawValue / 2 }
    /// Whether the lane carries the tiles' katakana (`K`) rather than their
    /// polarity (`P`).
    public var isGlyph: Bool { rawValue % 2 == 1 }
    /// The lane's name in reports: `P0`, `K0`, `P1` or `K1`.
    public var name: String { (isGlyph ? "K" : "P") + String(band) }
    /// Codeword length in bytes.
    public var wordLength: Int { isGlyph ? PetalKana.glyphWordLength : PetalKana.polarityWordLength }
    /// Parity bytes.
    public var parityLength: Int { isGlyph ? PetalKana.glyphParityLength : PetalKana.polarityParityLength }
    /// Data bytes: the atoms, then their check.
    public var dataLength: Int { wordLength - parityLength }
    /// Atoms carried.
    public var atomCount: Int { isGlyph ? PetalKana.glyphAtomCount : PetalKana.polarityAtomCount }
    /// The byte that names the lane in its check: `0x10 | band << 1 | kind`
    /// (polarity 0, glyph 1).
    public var code: UInt8 { UInt8(0x10 | band << 1 | (isGlyph ? 1 : 0)) }
    /// The fixed whitening sequence of the lane: one byte per codeword byte
    /// from a ``PetalXorshift32`` seeded "POL0", "POL1" (polarity) or "KAN0",
    /// "KAN1" (glyphs).
    public var whitening: [UInt8] { Self.whitenings[rawValue] }

    var codec: PetalReedSolomon { isGlyph ? Self.glyphCode : Self.polarityCode }

    private static let whitenings: [[UInt8]] = allCases.map { lane in
        var rng = PetalXorshift32(seed: (lane.isGlyph ? 0x4B41_4E30 : 0x504F_4C30) &+ UInt32(lane.band))
        return (0..<lane.wordLength).map { _ in rng.nextByte() }
    }
    private static let polarityCode = PetalReedSolomon(validatedParityLength: PetalKana.polarityParityLength)
    private static let glyphCode = PetalReedSolomon(validatedParityLength: PetalKana.glyphParityLength)
}

/// A kana lane read from a capture, with the header (stream tag and frame) its
/// check matched.
public struct PetalKanaResult: Equatable, Sendable {
    /// The lane data (atoms and check).
    public let result: PetalLaneResult
    /// The header the check matched: the square's frame or a neighbouring one.
    public let header: PetalLaneHeader
}

/// What a reader decided for one data tile (see
/// ``PetalKana/observeBand(_:frame:band:)``).
public struct PetalKanaTileReading: Equatable, Sendable {
    /// Index into ``PetalLayout/kanaTiles``.
    public let tile: Int
    /// Decided polarity.
    public let light: Bool
    /// How far the tile's mean level lay from the threshold, in half-contrasts.
    public let lightMargin: Double
    /// Decided glyph (`0..<16`).
    public let glyph: Int
    /// How far the glyph's correlation led the runner-up's.
    public let glyphLead: Double
}

/// What a reader saw of one band (see ``PetalKana/observeBand(_:frame:band:)``).
public struct PetalKanaBandReading: Equatable, Sendable {
    /// The blur (σ in canvas units) the pilots chose.
    public let blur: Double
    /// Pilots found.
    public let pilots: Int
    /// Every data tile of the band in data order, or `nil` for tiles it could
    /// not read.
    public let tiles: [PetalKanaTileReading?]
}

/// The kana layer of Petal Stream: data in the katakana tiles of the bands
/// above and below the square (port of `crates/iroha_petal/src/kana.rs`).
///
/// The card (``PetalLayout/cardHeight``) is the square code with a band of
/// katakana tiles above and below it, in the part of an upright phone's camera
/// frame that the square leaves unused. Each band holds
/// ``PetalLayout/kanaBandTiles`` tiles (``PetalLayout/kanaTiles``); eight are
/// pilots with fixed symbols (``PetalLayout/kanaPilotSymbols``) and the other
/// ``dataTiles`` carry two lanes:
///
/// | lane | cells | codeword | data | parity |
/// |------|-------|----------|------|--------|
/// | `P0`, `P1` polarity | 296 data tiles × 1 bit (light or dark) | 37 B | 20 B | 17 B |
/// | `K0`, `K1` glyph | 298 data tiles × 4 bits (one of sixteen katakana) | 149 B | 116 B | 33 B |
///
/// Light tiles use ink glyphs. Dark tiles use pink-to-ice glyphs on black.
/// Data tile `i` of a band (its tiles that are not
/// pilots, in reading order) shows bit `i` of the band's polarity codeword
/// (most significant bit first; the last two data tiles, beyond the codeword,
/// are light) and nibble `i` of its glyph codeword (the high nibble of byte
/// `i / 2` for even `i`).
///
/// Every kana lane carries fountain atoms from its own repair range
/// (``idBase``, see ``kanaFirstID(frame:lane:)``) and a CRC-32C check that
/// binds them to the stream tag, the frame and the lane
/// (``kanaCheck(_:lane:atoms:)``). The lanes have no header: a reader takes the
/// frame from the square's lanes and also tries the neighbouring frames,
/// because a rolling shutter or a stale frame can show a band from the frame
/// before or after the square.
///
/// ``readKana(_:frame:header:skip:)`` reads the bands of a decoded capture. The
/// square's pose, extended beyond the square, places every tile; each band's
/// pilots are found by a small search around their places, and an affine
/// correction fitted to their offsets moves every tile of the band. The pilots
/// also pick the blur of the glyph templates and the levels that tell light
/// tiles from dark ones. Each data tile then takes the polarity its mean level
/// shows and the glyph whose template correlates best with its samples. The
/// reader's templates are built once, on first use; every function is
/// thread-safe.
public enum PetalKana {
    /// Data tiles of each band.
    public static let dataTiles = PetalLayout.kanaBandTiles - PetalLayout.kanaPilots
    /// Codeword length of a glyph lane in bytes (two data tiles per byte).
    public static let glyphWordLength = dataTiles / 2
    /// Parity bytes of a glyph lane.
    public static let glyphParityLength = 33
    /// Atoms carried by each glyph lane.
    public static let glyphAtomCount = 7
    /// Codeword length of a polarity lane in bytes (eight data tiles per byte).
    public static let polarityWordLength = dataTiles / 8
    /// Parity bytes of a polarity lane.
    public static let polarityParityLength = 17
    /// Atoms carried by each polarity lane.
    public static let polarityAtomCount = 1
    /// Bytes of the check that closes a kana lane's data.
    public static let checkLength = 4
    /// Fountain id of the first kana atom of frame 0, `2³¹ + 2²⁰`: just above
    /// the turn lanes' range.
    public static let idBase: UInt32 = PetalTurns.idBase + (1 << 20)
    /// Kana atom ids reserved per frame (eight per band).
    static let idsPerFrame: UInt32 = 16
    /// Gaussian blurs (σ in canvas units) of the glyph templates; the pilots
    /// pick one per band.
    public static let blurs: [Double] = [1.0, 1.6, 2.4, 3.4, 4.8]
    /// Samples per tile side: points `(i + ½) · 25 / 12` units from the tile's
    /// top-left corner.
    public static let grid = 12
    /// Samples per tile side in the coarse pilot search: points `(i + ½) · 25 / 6`.
    public static let coarseGrid = 6

    /// Fountain id of the first atom `lane` carries in `frame`:
    /// `idBase + 16 · frame + 8 · band`, plus 7 for the polarity lane (the
    /// glyph lane's seven atoms come first).
    public static func kanaFirstID(frame: UInt16, lane: PetalKanaLane) -> UInt32 {
        let slot: UInt32 = lane.isGlyph ? 0 : UInt32(glyphAtomCount)
        return idBase &+ UInt32(frame) &* idsPerFrame &+ UInt32(lane.band) &* 8 &+ slot
    }

    /// The check of a kana lane: CRC-32C over the stream tag, the frame
    /// (big-endian), the lane's ``PetalKanaLane/code`` and the atoms.
    public static func kanaCheck(_ header: PetalLaneHeader, lane: PetalKanaLane, atoms: [UInt8]) -> UInt32 {
        checkOf(header, lane: lane, atoms: atoms[...])
    }

    private static func checkOf(_ header: PetalLaneHeader, lane: PetalKanaLane, atoms: ArraySlice<UInt8>) -> UInt32 {
        var bytes: [UInt8] = [
            header.tag,
            UInt8(truncatingIfNeeded: header.frame >> 8),
            UInt8(truncatingIfNeeded: header.frame),
            lane.code,
        ]
        bytes.append(contentsOf: atoms)
        return IrohaPeerCRC32CV1.checksum(bytes)
    }

    /// The data of a kana lane: its ``PetalKanaLane/atomCount`` atoms followed
    /// by their ``kanaCheck(_:lane:atoms:)`` (big-endian).
    ///
    /// - Throws: ``PetalCodecError/invalidShape`` unless `atoms` holds exactly
    ///   the lane's atoms.
    public static func kanaData(_ header: PetalLaneHeader, lane: PetalKanaLane, atoms: [UInt8]) throws -> [UInt8] {
        guard atoms.count == lane.atomCount * PetalLane.atomLength else { throw PetalCodecError.invalidShape }
        return kanaDataValidated(header, lane: lane, atoms: atoms)
    }

    static func kanaDataValidated(_ header: PetalLaneHeader, lane: PetalKanaLane, atoms: [UInt8]) -> [UInt8] {
        let check = kanaCheck(header, lane: lane, atoms: atoms)
        var data = atoms
        data.reserveCapacity(lane.dataLength)
        data.append(UInt8(truncatingIfNeeded: check >> 24))
        data.append(UInt8(truncatingIfNeeded: check >> 16))
        data.append(UInt8(truncatingIfNeeded: check >> 8))
        data.append(UInt8(truncatingIfNeeded: check))
        return data
    }

    /// The atoms of kana lane `data` whose check matches `header` and `lane`;
    /// `nil` for a length mismatch or a wrong check.
    public static func kanaPacket(_ header: PetalLaneHeader, lane: PetalKanaLane, data: [UInt8]) -> PetalAtomPacket? {
        guard data.count == lane.dataLength, checkMatches(header, lane: lane, data: data) else { return nil }
        let atomLength = PetalLane.atomLength
        return PetalAtomPacket(
            header: header,
            firstID: kanaFirstID(frame: header.frame, lane: lane),
            atoms: (0..<lane.atomCount).map { index in
                Array(data[(index * atomLength)..<((index + 1) * atomLength)])
            }
        )
    }

    /// Whether the check closing kana lane `data` matches `header` and `lane`.
    private static func checkMatches(_ header: PetalLaneHeader, lane: PetalKanaLane, data: [UInt8]) -> Bool {
        let split = lane.atomCount * PetalLane.atomLength
        let check = checkOf(header, lane: lane, atoms: data[..<split])
        return data[split] == UInt8(truncatingIfNeeded: check >> 24)
            && data[split + 1] == UInt8(truncatingIfNeeded: check >> 16)
            && data[split + 2] == UInt8(truncatingIfNeeded: check >> 8)
            && data[split + 3] == UInt8(truncatingIfNeeded: check)
    }

    /// Encodes kana lane `data` into the transmitted (whitened) codeword.
    ///
    /// - Throws: ``PetalCodecError/invalidShape`` unless `data` is exactly
    ///   ``PetalKanaLane/dataLength`` bytes.
    public static func encodeKanaLane(_ lane: PetalKanaLane, data: [UInt8]) throws -> [UInt8] {
        guard data.count == lane.dataLength else { throw PetalCodecError.invalidShape }
        return encodeValidated(lane, data: data)
    }

    static func encodeValidated(_ lane: PetalKanaLane, data: [UInt8]) -> [UInt8] {
        var word = lane.codec.encodeValidated(data)
        let mask = lane.whitening
        for index in word.indices { word[index] ^= mask[index] }
        return word
    }

    /// Decodes a transmitted kana codeword, returning its data and how many
    /// byte positions the Reed–Solomon decoder rewrote. `erasures` lists byte
    /// positions the caller distrusts. The check is not verified here (see
    /// ``kanaPacket(_:lane:data:)``).
    ///
    /// - Throws: ``PetalCodecError`` when the word has the wrong length or is
    ///   uncorrectable.
    public static func decodeKanaLaneCounted(
        _ lane: PetalKanaLane,
        _ transmitted: [UInt8],
        erasures: [Int] = []
    ) throws -> (data: [UInt8], corrected: Int) {
        guard transmitted.count == lane.wordLength else { throw PetalCodecError.invalidShape }
        let mask = lane.whitening
        var word = transmitted
        for index in word.indices { word[index] ^= mask[index] }
        let corrected = try lane.codec.decode(&word, erasures: erasures)
        return (Array(word.prefix(lane.dataLength)), corrected)
    }

    // MARK: - Tile symbols

    /// The glyph and polarity of every tile with only the pilots set: the
    /// pilots show their fixed symbols, data tiles are light with glyph 0.
    static let pilotSymbols: (glyphs: [UInt8], light: [Bool]) = {
        var glyphs = [UInt8](repeating: 0, count: PetalLayout.kanaTileCount)
        var light = [Bool](repeating: true, count: PetalLayout.kanaTileCount)
        for (index, tile) in PetalLayout.kanaTiles.enumerated() {
            guard let pilot = tile.pilot else { continue }
            glyphs[index] = UInt8(PetalLayout.kanaPilotSymbols[pilot].glyph)
            light[index] = PetalLayout.kanaPilotSymbols[pilot].light
        }
        return (glyphs, light)
    }()

    /// Shows the transmitted codewords of `band` on its data tiles: `polarity`
    /// (``polarityWordLength`` bytes) and `glyphs` (``glyphWordLength`` bytes).
    static func setSymbols(
        glyphs: inout [UInt8],
        light: inout [Bool],
        band: Int,
        polarity: [UInt8],
        glyphWord: [UInt8]
    ) {
        for (i, tile) in PetalLayout.kanaDataTable[band].enumerated() {
            light[tile] = i < polarityWordLength * 8 ? (polarity[i / 8] >> (7 - i % 8)) & 1 == 1 : true
            let byte = glyphWord[i / 2]
            glyphs[tile] = i % 2 == 0 ? byte >> 4 : byte & 0x0F
        }
    }

    // MARK: - Reading

    /// The template value of `glyph` (a light or dark tile) under blur `blur`
    /// (an index into ``blurs``) at grid point `(i, j)`, mean-centred and
    /// scaled to unit length: what conformance tests compare an SDK's tables
    /// with. Zero for an argument out of range.
    public static func templateProbe(blur: Int, glyph: Int, light: Bool, i: Int, j: Int) -> Double {
        guard blurs.indices.contains(blur), (0..<PetalGlyphs.glyphCount).contains(glyph),
              (0..<grid).contains(i), (0..<grid).contains(j) else { return 0 }
        let tables = Tables.shared
        return (light ? tables.light : tables.dark)[Tables.offset(blur, glyph) + j * grid + i]
    }

    /// The coarse template value of `glyph` (a light or dark tile) at coarse
    /// grid point `(i, j)`: what conformance tests compare an SDK's tables
    /// with. Zero for an argument out of range.
    public static func coarseTemplateProbe(glyph: Int, light: Bool, i: Int, j: Int) -> Double {
        guard (0..<PetalGlyphs.glyphCount).contains(glyph),
              (0..<coarseGrid).contains(i), (0..<coarseGrid).contains(j) else { return 0 }
        let tables = Tables.shared
        return (light ? tables.coarseLight : tables.coarseDark)[glyph * Tables.coarsePoints + j * coarseGrid + i]
    }

    /// Reads the kana lanes of the bands not flagged in `skip` (two flags,
    /// band 0 first) of a capture whose square `frame` decoded under `header`
    /// (the stream tag and frame its lanes name). At 5–7.5 pixels per glyph,
    /// first try a paired read at the square pose. Failed glyph words can
    /// reuse their samples to correct for nearby tiles and uneven blur. Both
    /// lanes must verify for the same frame or the full pilot search runs.
    /// A lane passes when its Reed–Solomon codeword decodes, with 0, ⅛, ¼, ⅓
    /// or ½ of its parity bytes'
    /// worth of its least confident bytes erased, into data whose
    /// ``kanaCheck(_:lane:atoms:)`` matches `header`'s frame, the frame after
    /// it or the frame before it. Polarity gets one additional trial at 13 erasures.
    /// A failed polarity lane retries with a threshold fitted to its visible data
    /// tiles and 0, 7 or 13 erasures. A failed glyph word can use the verified polarity
    /// to rank uncertain bytes, then resample the interiors or, at the strongest
    /// blur, suppress light from neighbouring tiles on the coarse grid.
    /// Both retries require that exact frame. Returns four entries in
    /// ``PetalKanaLane/allCases`` order, `nil` where no lane was read.
    public static func readKana(
        _ image: PetalLuma,
        frame: PetalDecodedFrame,
        header: PetalLaneHeader,
        skip: [Bool] = [false, false]
    ) -> [PetalKanaResult?] {
        var results = [PetalKanaResult?](repeating: nil, count: PetalKanaLane.allCases.count)
        let compact = canReadCompact(frame.pose)
        Reader.lease { reader in
            image.withView { view in
                for band in 0..<PetalLayout.kanaBands where !(band < skip.count && skip[band]) {
                    let polarityLane = PetalKanaLane(band: band, glyph: false)!
                    let glyphLane = PetalKanaLane(band: band, glyph: true)!
                    if compact, let pair = reader.readCompact(
                        view, pose: frame.pose, header: header, polarity: polarityLane, glyphs: glyphLane
                    ) {
                        results[polarityLane.rawValue] = pair.0
                        results[glyphLane.rawValue] = pair.1
                        continue
                    }
                    guard reader.observe(view, pose: frame.pose, band: band) else { continue }
                    var polarity = [UInt8](repeating: 0, count: polarityWordLength)
                    var polarityConfidence = [Double](repeating: .greatestFiniteMagnitude, count: polarityWordLength)
                    var glyphs = [UInt8](repeating: 0, count: glyphWordLength)
                    var glyphConfidence = [Double](repeating: .greatestFiniteMagnitude, count: glyphWordLength)
                    for i in 0..<dataTiles {
                        let read = reader.tileRead[i]
                        let light = read && reader.tileLight[i]
                        let margin = read ? reader.tileMargin[i] : 0.0
                        let glyph = read ? reader.tileGlyph[i] : 0
                        let lead = read ? reader.tileLead[i] : 0.0
                        if i < polarityWordLength * 8 {
                            if light { polarity[i / 8] |= 1 << (7 - i % 8) }
                            polarityConfidence[i / 8] = PetalNumeric.minNum(polarityConfidence[i / 8], margin)
                        }
                        glyphs[i / 2] |= i % 2 == 0 ? glyph << 4 : glyph
                        glyphConfidence[i / 2] = PetalNumeric.minNum(glyphConfidence[i / 2], lead)
                    }
                    let signs = decodeKanaWord(
                        polarityLane, header: header, word: polarity, confidence: polarityConfidence
                    ) ?? recoverPolarity(
                        polarityLane, header: header, read: reader.tileRead, levels: reader.tileLevel
                    )
                    results[polarityLane.rawValue] = signs
                    results[glyphLane.rawValue] = decodeKanaWord(
                        glyphLane, header: header, word: glyphs, confidence: glyphConfidence
                    ) ?? signs.flatMap {
                        recoverGlyphs(
                            glyphLane, verified: $0, read: reader.tileRead,
                            light: reader.lightScores, dark: reader.darkScores, reader: reader
                        )
                    }
                }
            }
        }
        return results
    }

    /// What the full pilot search sees of band `band` (`0..<2`)
    /// before any Reed–Solomon correction, for diagnostics; `nil` when fewer
    /// than two pilots are found, the pilots show no contrast between light and
    /// dark tiles, or the band is out of range.
    public static func observeBand(_ image: PetalLuma, frame: PetalDecodedFrame, band: Int) -> PetalKanaBandReading? {
        guard (0..<PetalLayout.kanaBands).contains(band) else { return nil }
        var reading: PetalKanaBandReading?
        Reader.lease { reader in
            image.withView { view in
                guard reader.observe(view, pose: frame.pose, band: band) else { return }
                let data = PetalLayout.kanaDataTable[band]
                reading = PetalKanaBandReading(
                    blur: blurs[reader.blur],
                    pilots: reader.foundCount,
                    tiles: (0..<dataTiles).map { i in
                        guard reader.tileRead[i] else { return nil }
                        return PetalKanaTileReading(
                            tile: data[i],
                            light: reader.tileLight[i],
                            lightMargin: reader.tileMargin[i],
                            glyph: Int(reader.tileGlyph[i]),
                            glyphLead: reader.tileLead[i]
                        )
                    }
                )
            }
        }
        return reading
    }

    /// Erase the least confident bytes first. A soft read can only match the
    /// polarity lane's exact header.
    static func decodeKanaWord(
        _ lane: PetalKanaLane,
        header: PetalLaneHeader,
        word: [UInt8],
        confidence: [Double],
        retry: Bool = false
    ) -> PetalKanaResult? {
        let keys = confidence.map(PetalNumeric.totalOrderKey)
        // Stable ascending sort under total order (Rust `sort_by`).
        let order = word.indices.sorted { a, b in
            keys[a] != keys[b] ? keys[a] < keys[b] : a < b
        }
        let schedule: [Int]
        if retry {
            schedule = lane.isGlyph ? [7, 15, 23, 29] : [0, 7, 13]
        } else {
            schedule = lane.isGlyph ? [0, 4, 8, 11, 16] : [0, 2, 4, 5, 8, 13]
        }
        let frames = retry && lane.isGlyph ? [header.frame] : [header.frame, header.frame &+ 1, header.frame &- 1]
        for erasures in schedule {
            let positions = Array(order.prefix(erasures))
            var trial = word
            // zero the erased bytes so stale values cannot leak through
            for position in positions { trial[position] = 0 }
            guard let (data, corrected) = try? decodeKanaLaneCounted(lane, trial, erasures: positions) else {
                continue
            }
            for frame in frames {
                let candidate = PetalLaneHeader(tag: header.tag, frame: frame)
                if checkMatches(candidate, lane: lane, data: data) {
                    return PetalKanaResult(
                        result: PetalLaneResult(data: data, corrected: corrected, erasures: positions.count),
                        header: candidate
                    )
                }
            }
        }
        return nil
    }

    /// Fit an independent threshold to the observed polarity tiles.
    static func recoverPolarity(
        _ lane: PetalKanaLane,
        header: PetalLaneHeader,
        read: [Bool],
        levels: [Double]
    ) -> PetalKanaResult? {
        let bits = 0..<(polarityWordLength * 8)
        var present = [Double]()
        present.reserveCapacity(bits.count)
        for i in bits where read[i] { present.append(levels[i]) }
        guard !present.isEmpty else { return nil }
        let threshold = PetalDecoder.twoMeans(present)
        var word = [UInt8](repeating: 0, count: polarityWordLength)
        var confidence = [Double](repeating: .greatestFiniteMagnitude, count: word.count)
        for i in bits {
            if read[i] && levels[i] > threshold { word[i / 8] |= 1 << (7 - i % 8) }
            let margin = read[i] ? abs(levels[i] - threshold) : 0.0
            confidence[i / 8] = PetalNumeric.minNum(confidence[i / 8], margin)
        }
        return decodeKanaWord(lane, header: header, word: word, confidence: confidence, retry: true)
    }

    /// Gate on the RMS of the two projected glyph dimensions at the square centre.
    static func canReadCompact(_ pose: PetalPose) -> Bool {
        let c = PetalLayout.center
        let half = PetalLayout.kanaGlyphBox / 2
        let (lx, ly) = pose.apply(c - half, c)
        let (rx, ry) = pose.apply(c + half, c)
        let (tx, ty) = pose.apply(c, c - half)
        let (bx, by) = pose.apply(c, c + half)
        let width2 = (rx - lx) * (rx - lx) + (ry - ly) * (ry - ly)
        let height2 = (bx - tx) * (bx - tx) + (by - ty) * (by - ty)
        let sum = width2 + height2
        return sum >= 50 && sum <= 112.5
    }

    /// The table bounds the absolute sum for any byte samples within Int32.
    /// Score all 16 glyphs in parallel, retaining the first maximum on ties.
    static func compactGlyph(
        _ taps: [UInt8], offset: Int, pedestal: Int, light: Bool, mask: UInt8
    ) -> (Int, Double) {
        compactChoice(compactScores(
            taps, offset: offset, pedestal: pedestal, mask: mask, rows: PetalKanaWeights.rows, base: light ? 41 : 0
        ))
    }

    private static func compactScores(
        _ taps: [UInt8], offset: Int, pedestal: Int, mask: UInt8, rows: [SIMD16<Int32>], base: Int,
        maskStart: Int = 36, bias: Int = 40
    ) -> SIMD16<Int32> {
        var scores = rows[base + bias]
        for b in 0..<4 where mask & (1 << b) != 0 {
            scores &+= rows[base + maskStart + b]
        }
        for p in 0..<Tables.coarsePoints {
            let value = Int32(taps[offset + p]) - Int32(pedestal)
            scores &+= rows[base + p] &* value
        }
        return scores
    }

    private static func compactChoice(_ scores: SIMD16<Int32>) -> (Int, Double) {
        var first = 0
        var second = Int32.min
        for g in 1..<PetalGlyphs.glyphCount {
            if scores[g] > scores[first] {
                second = scores[first]
                first = g
            } else if scores[g] > second {
                second = scores[g]
            }
        }
        let gap = Double(scores[first]) - Double(second)
        return (first, gap * gap / (gap * gap + 65536.0))
    }

    /// Correlation ties go to the first glyph in the alphabet.
    private static func bestGlyph(_ scores: [Double], offset: Int) -> Int {
        var first = 0
        for g in 1..<PetalGlyphs.glyphCount where scores[offset + g] > scores[offset + first] {
            first = g
        }
        return first
    }

    /// Normalize all 16 correlations. Poor template matches spread the mass.
    private static func softGlyph(_ scores: [Double], offset: Int) -> (Int, Double) {
        let first = bestGlyph(scores, offset: offset)
        let best = scores[offset + first]
        var mass = 0.0
        for g in 0..<PetalGlyphs.glyphCount {
            mass += exp((scores[offset + g] - best) * 8.0 / (1.01 - best))
        }
        return (first, 1.0 / mass)
    }

    /// The gap between the two highest raw responses is measured relative
    /// to the tile energy. A tie keeps the first glyph with zero confidence.
    static func blurredGlyph(_ scores: [Double], energy: Double, corrected: Bool = false) -> (Int, Double) {
        guard energy > 1e-9 else { return (0, 0) }
        var first = 0
        var second = -Double.infinity
        for g in 1..<PetalGlyphs.glyphCount {
            if scores[g] > scores[first] {
                second = scores[first]
                first = g
            } else if scores[g] > second {
                second = scores[g]
            }
        }
        let gap = scores[first] - second
        return (first, gap * gap / (gap * gap + energy / (corrected ? 16384.0 : 4096.0)))
    }

    /// Each pair of glyphs shares one byte. Count it once if either tile is missing.
    static func retryPlan(read: [Bool], lead: [Double], blur: Int) -> (standard: Bool, neighbours: Bool) {
        var missing = 0
        var present = 0
        var sum = 0.0
        for i in 0..<dataTiles {
            if i % 2 == 0 && (!read[i] || !read[i + 1]) {
                missing += 1
                if missing > glyphParityLength { return (false, false) }
            }
            if read[i] {
                present += 1
                sum += lead[i]
            }
        }
        let mean = sum / Double(present)
        guard blur == Tables.strongestBlur else { return (mean >= 0.06, false) }
        return (mean >= 3.0 / 64, mean >= 11.0 / 256 && mean < 1.0 / 16)
    }

    private static func isLight(_ i: Int, signs: [UInt8]) -> Bool {
        i >= signs.count * 8 || (signs[i / 8] >> (7 - i % 8)) & 1 != 0
    }

    private static let paddedStride = PetalLayout.kanaColumns + 2
    private static let directions = [-1, 1, -paddedStride, paddedStride]

    private static func slot(_ index: Int) -> Int {
        let tile = PetalLayout.kanaTiles[index]
        return (tile.row + 1) * paddedStride + tile.column + 1
    }

    /// Use the entire verified band, including clipped tiles and pilots. Zero
    /// padding keeps gaps and cells outside the band dark in all four directions.
    static func neighbourMasks(band: Int, signs: [UInt8]) -> [UInt8] {
        let stride = paddedStride
        var light = [UInt8](repeating: 0, count: (PetalLayout.kanaRows + 2) * stride)
        let tiles = PetalLayout.kanaDataTable[band]
        for (i, tile) in tiles.enumerated() where isLight(i, signs: signs) { light[slot(tile)] = 1 }
        for (p, tile) in PetalLayout.kanaPilotTable[band].enumerated() where PetalLayout.kanaPilotSymbols[p].light {
            light[slot(tile)] = 1
        }
        return tiles.map { tile in
            let at = slot(tile)
            return light[at - 1] | light[at + 1] << 1 | light[at - stride] << 2 | light[at + stride] << 3
        }
    }

    /// Estimate local brightness and bleed from the complete first prediction.
    /// Each polarity has three groups of up to twelve columns in this band.
    private static func refinedWord(
        _ lane: PetalKanaLane, header: PetalLaneHeader, read: [Bool], signs: [UInt8],
        taps: [UInt8], pedestals: [Int], masks: [UInt8], word: [UInt8]
    ) -> PetalKanaResult? {
        let rows = PetalKanaWeights.refined
        let tiles = PetalLayout.kanaDataTable[lane.band]
        let points = Tables.coarsePoints
        let stripWidth = 12
        let strips = (PetalLayout.kanaColumns + stripWidth - 1) / stripWidth
        // The first 41 rows have the same layout as the direct read.
        let spill = points + 5
        let residual = spill + 4 * PetalGlyphs.glyphCount
        let symbol = residual + points
        let mask = symbol + PetalGlyphs.glyphCount
        let rowsPerSide = mask + 4
        var counts = [Int32](repeating: 0, count: 2 * strips)
        var sums = [Int32](repeating: 0, count: 2 * strips * points)
        var corrections = [SIMD16<Int32>](repeating: .zero, count: 2 * strips)
        // Signed one-based predictions leave zero for pilots, gaps and unread tiles.
        var guesses = [Int8](repeating: 0, count: (PetalLayout.kanaRows + 2) * paddedStride)
        for (i, tile) in tiles.enumerated() where read[i] {
            let side = isLight(i, signs: signs) ? 1 : 0
            let group = strips * side + PetalLayout.kanaTiles[tile].column / stripWidth
            let guess = Int(i % 2 == 0 ? word[i / 2] >> 4 : word[i / 2] & 15)
            guesses[slot(tile)] = Int8(side == 1 ? guess + 1 : -guess - 1)
            counts[group] += 1
            let level = Int32(pedestals[side])
            for p in 0..<points {
                sums[group * points + p] += Int32(taps[i * points + p]) - level
            }
            let base = rowsPerSide * side
            corrections[group] &+= rows[base + symbol + guess]
            for b in 0..<4 where masks[i] & (1 << b) != 0 {
                corrections[group] &+= rows[base + mask + b]
            }
        }
        for group in counts.indices where counts[group] > 0 {
            let base = group < strips ? 0 : rowsPerSide
            var value = corrections[group]
            for p in 0..<points {
                value &+= rows[base + residual + p] &* sums[group * points + p]
            }
            corrections[group] = value / counts[group]
        }
        var confidence = [Double](repeating: 0, count: dataTiles)
        return softWord(lane, header: header, read: read, signs: signs, completionLimit: 68, onFailure: { prediction in
            opticalWord(
                lane, header: header, read: read, signs: signs, taps: taps, pedestals: pedestals,
                masks: masks, word: prediction, confidence: confidence
            )
        }) { i, light in
            let side = light ? 1 : 0
            let tile = tiles[i]
            let base = rowsPerSide * side
            var scores = compactScores(
                taps, offset: i * points, pedestal: pedestals[side], mask: masks[i], rows: rows, base: base
            )
            scores &+= corrections[strips * side + PetalLayout.kanaTiles[tile].column / stripWidth]
            let at = slot(tile)
            for b in 0..<4 {
                let guess = Int(guesses[at + directions[b]])
                if guess == 0 { continue }
                let row = rows[base + spill + PetalGlyphs.glyphCount * b + abs(guess) - 1]
                if guess > 0 { scores &+= row } else { scores &-= row }
            }
            let choice = compactChoice(scores)
            confidence[i] = choice.1
            return choice
        }
    }

    /// Fit one plane per pooled sample. The sums fit Int32, but the products
    /// in the slope and intercept calculations need Int64.
    private struct OpticalPlane {
        var n: Int64 = 0
        var x: Int64 = 0
        var y: Int64 = 0
        var xx: Int64 = 0
        var yy: Int64 = 0
        var value = SIMD16<Int32>.zero
        var horizontal = SIMD16<Int32>.zero
        var vertical = SIMD16<Int32>.zero

        mutating func add(_ residual: SIMD16<Int32>, column: Int, row: Int) {
            let u = Int64(column - 17)
            let v = Int64(2 * row - 9)
            n += 1
            x += u
            y += v
            xx += u * u
            yy += v * v
            value &+= residual
            horizontal &+= residual &* Int32(u)
            vertical &+= residual &* Int32(v)
        }

        mutating func fit() {
            guard n > 0 else { return }
            let dx = n * xx - x * x
            let dy = n * yy - y * y
            for k in 0..<9 {
                let t = Int64(value[k])
                let bx = dx == 0 ? 0 : 16 * (n * Int64(horizontal[k]) - x * t) / dx
                let by = dy == 0 ? 0 : 16 * (n * Int64(vertical[k]) - y * t) / dy
                value[k] = Int32((16 * t - x * bx - y * by) / n)
                horizontal[k] = Int32(bx)
                vertical[k] = Int32(by)
            }
        }

        func predict(column: Int, row: Int) -> SIMD16<Int32> {
            let u = Int32(column - 17)
            let v = Int32(2 * row - 9)
            var r = value &+ (horizontal &* u) &+ (vertical &* v)
            for k in 0..<9 { r[k] = max(-512, min(512, (r[k] + 8) >> 4)) }
            return r
        }
    }

    /// Round to nearest, including negative values, with ties toward +infinity.
    private static func nearest(_ numerator: Int32, _ divisor: Int32) -> Int32 {
        let shifted = numerator + divisor / 2
        return (shifted < 0 ? shifted - divisor + 1 : shifted) / divisor
    }

    /// The fitted residual describes local brightness, gradients and contrast.
    private static func opticalFeatures(
        _ r: SIMD16<Int32>, side: Int, pedestals: [Int]
    ) -> SIMD8<Int32> {
        var h = SIMD8<Int32>.zero
        var total: Int32 = 0
        for k in 0..<9 { total += r[k] }
        h[0] = nearest(total, 72)
        h[1] = nearest(r[6] + r[7] + r[8] - r[0] - r[1] - r[2], 36)
        h[2] = nearest(r[2] + r[5] + r[8] - r[0] - r[3] - r[6], 24)
        h[3] = nearest(9 * r[4] - total, 72)
        h[4] = Int32(2 * (pedestals[1] - pedestals[0] - 50))
        h[5] = nearest(Int32(pedestals[side]) - (side == 1 ? 182 : 133), 2)
        for k in 0..<6 { h[k] = max(-32, min(32, h[k])) }
        return h
    }

    /// Freeze all visible predictions and pool each 6×6 tile into nine 2×2
    /// sums. Strong predictions contribute to the fit but keep their scores.
    private static func opticalWord(
        _ lane: PetalKanaLane, header: PetalLaneHeader, read: [Bool], signs: [UInt8],
        taps: [UInt8], pedestals: [Int], masks: [UInt8], word: [UInt8], confidence: [Double]
    ) -> PetalKanaResult? {
        let tiles = PetalLayout.kanaDataTable[lane.band]
        let profiles = PetalKanaWeights.profiles
        var planes = [OpticalPlane(), OpticalPlane()]
        var guesses = [Int8](repeating: 0, count: (PetalLayout.kanaRows + 2) * paddedStride)
        var pooled = [Int32](repeating: 0, count: guesses.count * 9)
        for (i, index) in tiles.enumerated() where read[i] {
            let side = isLight(i, signs: signs) ? 1 : 0
            let at = slot(index)
            let guess = Int(i % 2 == 0 ? word[i / 2] >> 4 : word[i / 2] & 15)
            guesses[at] = Int8(side == 1 ? guess + 1 : -guess - 1)
            let base = side * 20 * 9
            var residual = SIMD16<Int32>.zero
            for k in 0..<9 {
                let p = i * Tables.coarsePoints + 12 * (k / 3) + 2 * (k % 3)
                let top = Int32(taps[p]) + Int32(taps[p + 1])
                let bottom = Int32(taps[p + 6]) + Int32(taps[p + 7])
                let z = top + bottom - 4 * Int32(pedestals[side])
                pooled[9 * at + k] = z
                residual[k] = 8 * z - profiles[base + 9 * guess + k]
            }
            for b in 0..<4 where masks[i] & (1 << b) != 0 {
                let start = base + 9 * (PetalGlyphs.glyphCount + b)
                for k in 0..<9 { residual[k] -= profiles[start + k] }
            }
            let tile = PetalLayout.kanaTiles[index]
            planes[side].add(residual, column: tile.column, row: tile.row)
        }
        for side in planes.indices { planes[side].fit() }

        let rows = PetalKanaWeights.optical
        func opticalScores(_ i: Int, _ light: Bool) -> SIMD16<Int32> {
            let index = tiles[i]
            let at = slot(index)
            let tile = PetalLayout.kanaTiles[index]
            let side = light ? 1 : 0
            let base = 204 * side
            let r = planes[side].predict(column: tile.column, row: tile.row)
            let h = opticalFeatures(r, side: side, pedestals: pedestals)
            var scores = compactScores(
                taps, offset: i * Tables.coarsePoints, pedestal: pedestals[side], mask: masks[i],
                rows: rows, base: base, maskStart: 135, bias: 203
            )
            for p in 0..<9 {
                scores &+= rows[base + 36 + p] &* r[p]
                let z = pooled[9 * at + p]
                for k in 0..<6 {
                    let interaction = (z * h[k] + 16) >> 5
                    scores &+= rows[base + 81 + 6 * p + k] &* interaction
                }
            }
            for b in 0..<4 {
                let neighbour = at + directions[b]
                let guess = Int(guesses[neighbour])
                if guess == 0 { continue }
                for p in 0..<9 {
                    scores &+= rows[base + 45 + 9 * b + p] &* pooled[9 * neighbour + p]
                }
                let row = rows[base + 139 + PetalGlyphs.glyphCount * b + abs(guess) - 1]
                if guess > 0 { scores &+= row } else { scores &-= row }
            }
            return scores
        }
        var scores = [SIMD16<Int32>](repeating: .zero, count: dataTiles)
        return softWord(lane, header: header, read: read, signs: signs, completionLimit: 52, onFailure: { _ in
            // Only now score the strong predictions retained from the previous pass.
            for i in tiles.indices where read[i] && confidence[i] >= 0.9 {
                scores[i] = opticalScores(i, isLight(i, signs: signs))
            }
            return resolveGlyphs(lane, header: header, scores: scores, read: read, signs: signs, masks: masks)
        }) { i, light in
            if confidence[i] >= 0.9 { return (abs(Int(guesses[slot(tiles[i])])) - 1, confidence[i]) }
            scores[i] = opticalScores(i, light)
            return compactChoice(scores[i])
        }
    }

    /// Each set bit in an unwhitened byte at position p contributes
    /// α^((148−p)j + bit) to syndrome j. The first 32 roots fit in 256 bits.
    private typealias Bits = SIMD4<UInt64>
    private static let glyphColumns: [Bits] = (0..<(glyphWordLength * 8)).map { index in
        let exponent = glyphWordLength - 1 - index / 8
        var column = Bits.zero
        for j in 0..<32 {
            let value = PetalGF256.exp(exponent * j + index % 8)
            column[j / 8] |= UInt64(value) << (8 * (j % 8))
        }
        return column
    }

    private struct Equation {
        var syndrome = Bits.zero
        var selected = Bits.zero
    }

    /// Mix all 16 optical scores using the verified polarity. The arithmetic
    /// shift rounds ties toward positive infinity, including negative scores.
    static func recalibrate(_ row: SIMD16<Int32>, light: Bool) -> SIMD16<Int32> {
        let table = PetalKanaWeights.recalibrated
        let base = light ? 17 : 0
        var sums = SIMD16<Int32>(repeating: 128)
        for k in 0..<16 { sums &+= table[base + k] &* row[k] }
        return (sums &>> 8) &+ table[base + 16]
    }

    /// Fit the local bias of all 16 recalibrated scores independently per
    /// polarity. Only the two linear axes affect the lead over the runner-up.
    private struct GlyphField {
        var count: Int64 = 0
        var sum = SIMD8<Int64>.zero
        var squares = SIMD8<Int64>.zero
        var total = SIMD16<Int64>.zero
        var cross = [SIMD16<Int64>](repeating: .zero, count: 5)
        var lead: Int64 = 0
        var gradient = SIMD2<Int64>.zero

        static func axes(_ index: Int) -> SIMD8<Int64> {
            let tile = PetalLayout.kanaTiles[index]
            let x = Int64(tile.column - 17)
            let y = Int64(2 * tile.row - 9)
            return SIMD8(x, y, x * y, x * x, y * y, 0, 0, 0)
        }

        mutating func add(_ scores: SIMD16<Int32>, at position: SIMD8<Int64>, side: Int) {
            var best = 0
            for g in 1..<16 where scores[g] > scores[best] { best = g }
            let expected = PetalKanaWeights.expected[side * 16 + best]
            var residual = SIMD16<Int64>.zero
            var gap: Int64 = 2048
            for g in 0..<16 {
                if g != best { gap = min(gap, Int64(scores[best]) - Int64(scores[g])) }
                let delta = Int64(scores[g]) - Int64(expected[g])
                residual[g] = max(-32768, min(32767, delta))
            }
            count += 1
            sum &+= position
            squares &+= position &* position
            total &+= residual
            for k in cross.indices { cross[k] &+= residual &* position[k] }
            lead += gap
            for k in 0..<2 { gradient[k] += gap * position[k] }
        }

        mutating func fit() {
            guard count > 0 else { return }
            for k in cross.indices {
                let d = count * squares[k] - sum[k] * sum[k]
                let numerator = (cross[k] &* count) &- (total &* sum[k])
                cross[k] = d == 0 ? .zero : (numerator &* 256) / d
                if k < 2 {
                    let v = 256 * (count * gradient[k] - sum[k] * lead)
                    gradient[k] = d == 0 ? 0 : v / d
                }
            }
            total &*= 256
            for k in cross.indices { total &-= cross[k] &* sum[k] }
            total /= count
        }

        func adjusted(_ scores: SIMD16<Int32>, at position: SIMD8<Int64>, light: Bool) -> SIMD16<Int32> {
            var change: Int64 = 0
            for k in 0..<2 { change += (count * position[k] - sum[k]) * gradient[k] }
            let gain = max(128, min(384, 256 + change / max(1, lead)))
            let scale = light ? (9 * gain + 4) / 8 : gain
            var bias = total
            for k in cross.indices { bias &+= cross[k] &* position[k] }
            var result = SIMD16<Int32>.zero
            for g in 0..<16 {
                let offset = max(-32768, min(32767, (bias[g] + 128) >> 8))
                let value = Int64(scores[g]) - offset
                result[g] = Int32((value * scale + 128) >> 8)
            }
            return result
        }
    }

    private static func adjustGlyphs(
        _ rows: inout [SIMD16<Int32>], band: Int, read: [Bool], signs: [UInt8]
    ) {
        let tiles = PetalLayout.kanaDataTable[band]
        var fields = [GlyphField(), GlyphField()]
        for (i, index) in tiles.enumerated() where read[i] {
            let side = isLight(i, signs: signs) ? 1 : 0
            fields[side].add(rows[i], at: GlyphField.axes(index), side: side)
        }
        for side in fields.indices { fields[side].fit() }
        for (i, index) in tiles.enumerated() where read[i] {
            let light = isLight(i, signs: signs)
            rows[i] = fields[light ? 1 : 0].adjusted(rows[i], at: GlyphField.axes(index), light: light)
        }
    }

    /// Use the verified neighbours, including pilots and clipped tiles.
    /// The low bits select each neighbour's polarity, the high bits select
    /// whether it matches the centre. Index 16 pools all visible tiles.
    static func adjustNeighbours(
        _ scores: inout [SIMD16<Int32>], read: [Bool], signs: [UInt8], masks: [UInt8]
    ) {
        var means = [SIMD16<Int32>](repeating: .zero, count: 17)
        var counts = [Int32](repeating: 0, count: 17)
        func groups(_ i: Int, _ light: Bool) -> Int {
            let mask = Int(masks[i])
            return mask | ((light ? mask : mask ^ 15) << 4)
        }
        for i in scores.indices where read[i] {
            let light = isLight(i, signs: signs)
            let row = scores[i]
            var best = 0
            for g in 1..<16 where row[g] > row[best] { best = g }
            let expected = PetalKanaWeights.expected[(light ? 16 : 0) + best]
            var residual = SIMD16<Int32>.zero
            for g in 0..<16 { residual[g] = max(-3072, min(3072, row[g] - expected[g])) }
            means[16] &+= residual
            counts[16] += 1
            let bits = groups(i, light)
            for k in 0..<8 {
                let group = 2 * k + ((bits >> k) & 1)
                means[group] &+= residual
                counts[group] += 1
            }
        }
        // Even 298 residuals at the clip limit fit a signed Q8 sum.
        for k in means.indices where counts[k] > 0 {
            means[k] = (means[k] &* 256) / counts[k]
        }
        let centre = means[16] &* 4
        for i in scores.indices where read[i] {
            let bits = groups(i, isLight(i, signs: signs))
            var raw = SIMD16<Int32>.zero
            var agreement = SIMD16<Int32>.zero
            for k in 0..<4 {
                raw &+= means[2 * k + ((bits >> k) & 1)]
                agreement &+= means[8 + 2 * k + ((bits >> (k + 4)) & 1)]
            }
            let correction = ((raw &- centre) &* 3) &+ ((agreement &- centre) &* 6)
            scores[i] &-= (correction &+ 512) &>> 10
        }
    }

    private static let glyphBasis = 230
    private static let glyphLimit = glyphBasis + 512

    /// An XOR move exchanges each competing glyph with its mate. Use the
    /// strongest pair to order spatial moves, keeping the first on ties.
    static func spatialGap(_ row: SIMD16<Int32>, best: Int, glyph: Int, gap: Int) -> Int {
        guard gap > 0 else { return gap }
        let delta = best ^ glyph
        var gain = 0
        for k in 0..<16 where k != best && k != glyph && row[k] >= row[glyph] {
            let mate = delta ^ k
            guard row[mate] <= row[glyph] else { continue }
            let support = max(0, 320 - (Int(row[glyph]) - Int(row[mate])))
                - max(0, 320 - (Int(row[best]) - Int(row[k])))
            if abs(support) > abs(gain) { gain = support }
        }
        return min(6143, max(1, gap - gain / 4))
    }

    /// The scale is in sixty-fourths. It affects only the order of eligible
    /// moves for tiles with optical context. The raw gap still sets the cost.
    static func glyphPeak(
        _ row: SIMD16<Int32>, pass: Int, light: Bool, mask: UInt8
    ) -> (best: Int, scale: Int) {
        var best = 0
        var runnerUp = Int32.min
        for g in 1..<16 {
            if row[g] > row[best] {
                runnerUp = row[best]
                best = g
            } else {
                runnerUp = max(runnerUp, row[g])
            }
        }
        if pass == 0 {
            let margin = Int(row[best]) - Int(runnerUp)
            if margin > 0 && margin < 1024 { return (best, light ? 61 : 67) }
        } else if pass == 3 && row[best] < 6144 {
            if row[best] < 4096 && mask == (light ? 15 : 0) {
                var positive = 0
                for g in 0..<16 where row[g] > 0 { positive += 1 }
                if positive >= 12 { return (best, 40) }
            }
            // With light tiles on both sides, check for a close third
            // score behind a clear winner. The count includes the winner.
            let margin = Int(row[best]) - Int(runnerUp)
            if mask & 3 == 3 && margin >= 1024 && margin < 1536 {
                let cutoff = Int(runnerUp) - 32
                var near = 0
                for g in 0..<16 where Int(row[g]) > cutoff {
                    near += 1
                    if near == 3 { return (best, 48) }
                }
            }
        }
        return (best, 64)
    }

    /// Keep a basis of likely nibble changes at each tile. Sorting the packed
    /// keys breaks ties by data order, then glyph. Missing tiles have 16 zeros.
    private static func glyphMoves(
        _ scores: [SIMD16<Int32>], hard: inout [UInt8], pass: Int,
        read: [Bool], signs: [UInt8], masks: [UInt8]
    ) -> [Int] {
        var candidates = [Int]()
        for (i, row) in scores.enumerated() {
            let (best, weight) = glyphPeak(row, pass: pass, light: isLight(i, signs: signs), mask: masks[i])
            let scale = read[i] ? weight : 64
            hard[i / 2] |= UInt8(i % 2 == 0 ? best << 4 : best)
            for g in 0..<16 where g != best {
                let gap = Int(row[best]) - Int(row[g])
                guard gap < 6144 else { continue }
                let rank = pass == 2 ? spatialGap(row, best: best, glyph: g, gap: gap)
                    : min(6143, (gap * scale + 32) >> 6)
                candidates.append((rank << 13) | (i << 4) | g)
            }
        }
        candidates.sort()
        var spans = [Int](repeating: 1, count: dataTiles)
        var moves = [Int]()
        for key in candidates {
            let tile = (key >> 4) & 511
            let pos = tile / 2
            let shift = tile % 2 == 0 ? 4 : 0
            let delta = (Int(hard[pos]) >> shift & 15) ^ (key & 15)
            var span = spans[tile]
            if span & (1 << delta) != 0 { continue }
            while span != 0 {
                spans[tile] |= 1 << (span.trailingZeroBitCount ^ delta)
                span &= span - 1
            }
            moves.append((pos << 8) | (delta << shift))
            if moves.count == glyphLimit { break }
        }
        return moves
    }

    /// The spatial ranking also tries pairs from a later block of moves.
    static func quadWindow(pass: Int, j: Int) -> Range<Int> {
        if pass == 2 && (192..<256).contains(j) { return 192..<j }
        guard j < 192 else { return 0..<0 }
        switch pass {
        case 0: return 0..<min(j, 96)
        case 2: return 0..<(j < 160 ? min(j, 104) : 16)
        case 3 where j >= 152: return 0..<(j < 176 ? 80 : 40)
        default: return 0..<(j < 160 ? min(j, 128) : 48)
        }
    }

    /// Index up to 512 reduced moves. The key is linear over XOR so the
    /// triple and four-move searches can combine keys before comparing full syndromes.
    private struct Extras {
        private var heads = [Int16](repeating: -1, count: 4096)
        private var next = [Int16]()
        private var keys = [Int]()
        private(set) var rows = [Equation]()

        static func key(_ bits: Bits) -> Int {
            var h = bits[0] ^ bits[1] ^ bits[2] ^ bits[3]
            h ^= h >> 32
            h ^= h >> 16
            return Int(h & 32767)
        }

        mutating func append(_ row: Equation) {
            let key = Self.key(row.syndrome)
            let bucket = key & 4095
            next.append(heads[bucket])
            heads[bucket] = Int16(rows.count)
            keys.append(key)
            rows.append(row)
        }

        // Buckets run newest first. Keep the earliest exact match in range.
        func first(_ syndrome: Bits, key: Int, after: Int = -1) -> Int? {
            var best: Int?
            var i = Int(heads[key & 4095])
            while i > after {
                if rows[i].syndrome == syndrome { best = i }
                i = Int(next[i])
            }
            return best
        }

        func triples(_ target: Bits, visit: ([Int]) -> Bool) -> Bool {
            let key = Self.key(target)
            for j in rows.indices.prefix(320).dropFirst() {
                let residual = target ^ rows[j].syndrome
                let pairKey = key ^ keys[j]
                for i in 0..<j {
                    let needed = pairKey ^ keys[i]
                    // A bucket can contain several exact ties. Visit k in
                    // ascending order even though the links run backwards.
                    let head = Int(heads[needed & 4095])
                    var after = j
                    while head > after, let k = first(residual ^ rows[i].syndrome, key: needed, after: after) {
                        if visit([i, j, k]) { return true }
                        after = k
                    }
                }
            }
            return false
        }

        /// Add (i, j) only as j passes behind k. Newest first gives descending
        /// j then i, including ties and bucket collisions. Pair zero is unused.
        func quads(_ target: Bits, pass: Int, visit: ([Int]) -> Bool) {
            guard rows.count >= 4 else { return }
            let key = Self.key(target)
            var pairs = [UInt16](repeating: 0, count: 32768)
            // Pack each (i, j) in two bytes and keep the chains contiguous.
            // Optical has the largest window: 96 * 95 / 2 + 96 * 96 links.
            var offsets = [Int](repeating: 0, count: min(rows.count, 256))
            var links = [UInt16]()
            links.reserveCapacity(min(rows.count * (rows.count - 1) / 2, 13_776))
            for k in 2..<min(rows.count - 1, 384) {
                let j = k - 1
                let window = quadWindow(pass: pass, j: j)
                if !window.isEmpty {
                    offsets[j] = links.count - window.lowerBound
                    for i in window {
                        let slot = keys[i] ^ keys[j]
                        links.append(pairs[slot])
                        pairs[slot] = UInt16((j << 8) | i)
                    }
                }
                let needed = key ^ keys[k]
                let residual = target ^ rows[k].syndrome
                for l in (k + 1)..<rows.count {
                    var pair = Int(pairs[needed ^ keys[l]])
                    while pair != 0 {
                        let i = pair & 255
                        let j = pair >> 8
                        if rows[i].syndrome ^ rows[j].syndrome == residual ^ rows[l].syndrome {
                            if visit([i, j, k, l]) { return }
                        }
                        pair = Int(links[offsets[j] + i])
                    }
                }
            }
        }
    }

    private enum GlyphSolution {
        case dependent
        case exhausted
        case reserved([UInt8])
        case solved([UInt8])
    }

    /// Reduce the first 230 moves against the 256 binary parity equations.
    /// A zero, single or pair match ends this ranking. Otherwise score up to
    /// 32 exact triples and quadruples before moving to the next ranking.
    private static func solveGlyphs(
        _ moves: [Int], target: Bits, scores: [SIMD16<Int32>], hard: [UInt8], pass: Int
    ) -> GlyphSolution {
        let count = min(glyphBasis, moves.count)
        var pivots = [Equation](repeating: Equation(), count: 256)
        var occupied = Bits.zero
        func reduce(_ syndrome: Bits) -> Equation {
            var row = Equation(syndrome: syndrome)
            for part in 0..<4 {
                while row.syndrome[part] & occupied[part] != 0 {
                    let bit = (row.syndrome[part] & occupied[part]).trailingZeroBitCount
                    let pivot = pivots[64 * part + bit]
                    row.syndrome ^= pivot.syndrome
                    row.selected ^= pivot.selected
                }
            }
            return row
        }
        for i in 0..<count {
            let move = moves[i]
            var row = reduce(glyphSyndrome(move >> 8, UInt8(truncatingIfNeeded: move)))
            guard let part = (0..<4).first(where: { row.syndrome[$0] != 0 }) else { return .dependent }
            let bit = row.syndrome[part].trailingZeroBitCount
            row.selected[i / 64] |= 1 << (i % 64)
            pivots[64 * part + bit] = row
            occupied[part] |= 1 << bit
        }
        let answer = reduce(target)
        var extras = Extras()
        var result = GlyphSolution.exhausted
        var matches = 0
        func consider(_ indices: [Int]) -> Bool {
            var selected = answer.selected
            var changes = [UInt8](repeating: 0, count: glyphWordLength)
            func apply(_ move: Int) {
                changes[move >> 8] ^= UInt8(truncatingIfNeeded: move)
            }
            for i in indices {
                selected ^= extras.rows[i].selected
                apply(moves[count + i])
            }
            for i in 0..<count where selected[i / 64] & (1 << (i % 64)) != 0 {
                apply(moves[i])
            }
            if plausible(scores, hard: hard, changes: changes) {
                result = .solved(changes)
                return true
            }
            if matches == 0 { result = .reserved(changes) }
            matches += 1
            return matches == 32
        }
        if answer.syndrome == .zero {
            _ = consider([])
            return result
        }
        guard moves.count > count else { return .exhausted }
        for move in moves.dropFirst(count) {
            let row = reduce(glyphSyndrome(move >> 8, UInt8(truncatingIfNeeded: move)))
            let residual = answer.syndrome ^ row.syndrome
            let j = extras.rows.count
            if residual == .zero {
                extras.append(row)
                _ = consider([j])
                return result
            }
            if let i = extras.first(residual, key: Extras.key(residual)) {
                extras.append(row)
                _ = consider([i, j])
                return result
            }
            extras.append(row)
        }
        if !extras.triples(answer.syndrome, visit: consider) {
            extras.quads(answer.syndrome, pass: pass, visit: consider)
        }
        return result
    }

    private static func glyphSyndrome(_ position: Int, _ byte: UInt8) -> Bits {
        var bits = byte
        var sum = Bits.zero
        while bits != 0 {
            sum ^= glyphColumns[position * 8 + bits.trailingZeroBitCount]
            bits &= bits - 1
        }
        return sum
    }

    /// Sum the optical cost of changed nibbles in this ranking. The
    /// solver's XOR differences apply directly to the whitened hard word.
    private static func plausible(
        _ scores: [SIMD16<Int32>], hard: [UInt8], changes: [UInt8]
    ) -> Bool {
        var cost: Int64 = 0
        for i in hard.indices where changes[i] != 0 {
            for half in 0..<2 {
                let shift = 4 - 4 * half
                let a = Int((hard[i] >> shift) & 15)
                let b = Int(((hard[i] ^ changes[i]) >> shift) & 15)
                let row = scores[2 * i + half]
                cost += Int64(row[a]) - Int64(row[b])
                if cost >= 65536 { return false }
            }
        }
        return true
    }

    /// Keep the earliest costly match in reserve while trying the other
    /// rankings. Only the selected word reaches the last root and the CRC.
    static func resolveGlyphs(
        _ lane: PetalKanaLane, header: PetalLaneHeader, scores: [SIMD16<Int32>],
        read: [Bool], signs: [UInt8], masks: [UInt8]
    ) -> PetalKanaResult? {
        var rows = scores
        let mask = lane.whitening
        var saved: (hard: [UInt8], changes: [UInt8])?
        for pass in 0..<4 {
            if pass == 1 {
                for i in rows.indices where read[i] {
                    rows[i] = recalibrate(rows[i], light: isLight(i, signs: signs))
                }
            } else if pass == 2 {
                adjustGlyphs(&rows, band: lane.band, read: read, signs: signs)
            } else if pass == 3 {
                adjustNeighbours(&rows, read: read, signs: signs, masks: masks)
            }
            var hard = [UInt8](repeating: 0, count: glyphWordLength)
            let moves = glyphMoves(rows, hard: &hard, pass: pass, read: read, signs: signs, masks: masks)
            var target = Bits.zero
            for i in hard.indices { target ^= glyphSyndrome(i, hard[i] ^ mask[i]) }
            let solution = solveGlyphs(moves, target: target, scores: rows, hard: hard, pass: pass)
            if case .dependent = solution { break }
            if case .solved(let changes) = solution {
                saved = (hard, changes)
                break
            }
            if case .reserved(let changes) = solution, saved == nil { saved = (hard, changes) }
        }
        guard let (hard, changes) = saved else { return nil }
        var word = [UInt8](repeating: 0, count: glyphWordLength)
        var corrected = 0
        for i in hard.indices {
            word[i] = hard[i] ^ changes[i] ^ mask[i]
            if changes[i] != 0 { corrected += 1 }
        }
        let data = Array(word.prefix(lane.dataLength))
        guard lane.codec.encodeValidated(data) == word, checkMatches(header, lane: lane, data: data) else { return nil }
        return PetalKanaResult(
            result: PetalLaneResult(data: data, corrected: corrected, erasures: 0), header: header
        )
    }

    /// Reconstruct the verified polarity word including parity. Only a failed
    /// glyph lane pays for this soft read. The two final tiles are always light.
    static func recoverGlyphs(
        _ lane: PetalKanaLane,
        verified: PetalKanaResult,
        read: [Bool],
        light: [Double],
        dark: [Double],
        reader: Reader? = nil
    ) -> PetalKanaResult? {
        guard let polarityLane = PetalKanaLane(band: lane.band, glyph: false) else { return nil }
        let signs = encodeValidated(polarityLane, data: verified.result.data)
        let full = softWord(lane, header: verified.header, read: read, signs: signs) { i, isLight in
            softGlyph(isLight ? light : dark, offset: i * PetalGlyphs.glyphCount)
        }
        guard full == nil, let reader else { return full }
        let plan = retryPlan(read: read, lead: reader.tileLead, blur: reader.blur)
        let tiles = PetalLayout.kanaDataTable[lane.band]
        // Both passes visit the same readable tiles. An early uncertainty
        // cutoff can leave an unsampled tail, even on a reused reader.
        var savedThrough = 0
        if plan.standard {
            let result = softWord(lane, header: verified.header, read: read, signs: signs) { i, isLight in
                if plan.neighbours { savedThrough = i + 1 }
                return reader.resampleGlyph(tile: tiles[i], light: isLight, cacheIndex: plan.neighbours ? i : nil)
            }
            if let result { return result }
        }
        guard plan.neighbours else { return nil }
        let masks = neighbourMasks(band: lane.band, signs: signs)
        return softWord(lane, header: verified.header, read: read, signs: signs) { i, isLight in
            reader.resampleGlyph(tile: tiles[i], light: isLight, cacheIndex: i < savedThrough ? i : nil, mask: Int(masks[i]))
        }
    }

    /// Score only the verified polarity. Stop sampling as soon as the word is too uncertain.
    private static func softWord(
        _ lane: PetalKanaLane, header: PetalLaneHeader, read: [Bool], signs: [UInt8],
        completionLimit: Double = 48,
        onFailure: ([UInt8]) -> PetalKanaResult? = { _ in nil },
        glyphForTile: (Int, Bool) -> (Int, Double)
    ) -> PetalKanaResult? {
        var word = [UInt8](repeating: 0, count: glyphWordLength)
        var confidence = [Double](repeating: 1, count: glyphWordLength)
        var uncertainty = 0.0
        for i in 0..<dataTiles {
            let byte = i / 2
            if read[i] {
                let (glyph, probability) = glyphForTile(i, isLight(i, signs: signs))
                word[byte] |= UInt8(i % 2 == 0 ? glyph << 4 : glyph)
                confidence[byte] *= probability
            } else {
                confidence[byte] = 0
            }
            if i % 2 == 1 {
                uncertainty += 1.0 - confidence[byte]
                if uncertainty > completionLimit { return nil }
            }
        }
        // A compact prediction can seed a better fit even above the RS cutoff.
        if uncertainty <= 48, let result = decodeKanaWord(
            lane, header: header, word: word, confidence: confidence, retry: true
        ) { return result }
        return onFailure(word)
    }

    /// The kana reader builds templates once on first use. At each blur it
    /// samples the tile and ink coverage on the fine grid and centres both.
    /// Light templates use tile coverage minus ink, dark ones use ink alone.
    /// The coarse grid uses blur 3.4. Cropped and edge-suppressed templates are lazy.
    final class Tables: @unchecked Sendable {
        static let shared = Tables()
        /// Samples of a tile.
        static let points = PetalKana.grid * PetalKana.grid
        /// Samples of a tile in the coarse pilot search.
        static let coarsePoints = PetalKana.coarseGrid * PetalKana.coarseGrid
        /// Lazy crops of the fine templates. Cropping changes both mean and length.
        static let inset = 2
        static let innerSide = PetalKana.grid - 2 * inset
        static let innerPoints = innerSide * innerSide
        static let innerLight = cropped(shared.light)
        static let innerDark = cropped(shared.dark)

        private static func cropped(_ source: UnsafeMutablePointer<Double>) -> [Double] {
            var result = [Double]()
            result.reserveCapacity(blurs.count * PetalGlyphs.glyphCount * innerPoints)
            var crop = [Double](repeating: 0, count: innerPoints)
            for template in 0..<(blurs.count * PetalGlyphs.glyphCount) {
                var sum = 0.0
                for y in 0..<innerSide {
                    let row = template * points + (y + inset) * PetalKana.grid + inset
                    for x in 0..<innerSide {
                        crop[y * innerSide + x] = source[row + x]
                        sum += source[row + x]
                    }
                }
                let mean = sum / Double(innerPoints)
                for p in crop.indices { crop[p] -= mean }
                let length = norm(crop)
                for value in crop { result.append(value / length) }
            }
            return result
        }

        /// The 4.8-unit blur uses the pilot grid with its own templates.
        static let strongestBlur = 4
        static let blurredLight = suppressEdges(shared.light)
        static let blurredDark = suppressEdges(shared.dark)
        static let neighbourLight = suppressEdges(shared.light, corrected: true)
        static let neighbourDark = suppressEdges(shared.dark, corrected: true)
        static let lightBias = neighbourBias(neighbourLight, amplitude: 12)
        static let darkBias = neighbourBias(neighbourDark, amplitude: 18)

        /// Project spill from light neighbours once, in left, right, top, bottom order.
        private static func neighbourBias(_ weights: [Double], amplitude: Double) -> [Double] {
            let edge = [1.0, 1.0 / 3, 1.0 / 9, 1.0 / 27, 1.0 / 81, 1.0 / 243]
            let side = PetalKana.coarseGrid
            let glyphs = PetalGlyphs.glyphCount
            var result = [Double](repeating: 0, count: 16 * glyphs)
            for mask in 1..<16 {
                for p in 0..<coarsePoints {
                    let x = p % side
                    let y = p / side
                    var profile = 0.0
                    if mask & 1 != 0 { profile += edge[x] }
                    if mask & 2 != 0 { profile += edge[side - 1 - x] }
                    if mask & 4 != 0 { profile += edge[y] }
                    if mask & 8 != 0 { profile += edge[side - 1 - y] }
                    for g in 0..<glyphs { result[mask * glyphs + g] += profile * amplitude * weights[p * glyphs + g] }
                }
            }
            return result
        }

        /// Average 2×2 fine samples, then attenuate the sum and difference
        /// of opposite edges by 15/16, or by 3/4 after neighbour correction.
        /// Store the normalized weights in sample order across all 16 glyphs.
        private static func suppressEdges(_ source: UnsafeMutablePointer<Double>, corrected: Bool = false) -> [Double] {
            let side = PetalKana.coarseGrid
            let axes: [[Double]] = corrected
                ? [[23, -7, -16, -16, -7, 23], [121, 39, 9, -9, -39, -121]]
                : [[38, -13, -25, -25, -13, 38], [341, 84, 16, -16, -84, -341]]
            var result = [Double](repeating: 0, count: coarsePoints * PetalGlyphs.glyphCount)
            var tile = [Double](repeating: 0, count: coarsePoints)
            for glyph in 0..<PetalGlyphs.glyphCount {
                let full = source + offset(strongestBlur, glyph)
                for p in tile.indices {
                    let j = 2 * (p / side * PetalKana.grid + p % side)
                    let next = j + PetalKana.grid
                    tile[p] = (full[j] + full[j + 1] + full[next] + full[next + 1]) * 0.25
                }
                if corrected {
                    // Smooth horizontally then vertically, repeating the nearest edge.
                    for step in [1, side] {
                        let input = tile
                        for p in tile.indices {
                            let i = step == 1 ? p % side : p / side
                            let left = input[i == 0 ? p : p - step]
                            let right = input[i == side - 1 ? p : p + step]
                            tile[p] = (left + 3.0 * input[p] + right) / 5.0
                        }
                    }
                }
                let mean = tile.reduce(0, +) / Double(coarsePoints)
                for p in tile.indices { tile[p] -= mean }
                var weights = tile
                for axis in axes {
                    let scale = (corrected ? 0.75 : 0.9375) / (Double(side) * axis.reduce(0.0) { $0 + $1 * $1 })
                    var dx = 0.0
                    var dy = 0.0
                    for p in tile.indices {
                        dx += tile[p] * axis[p % side]
                        dy += tile[p] * axis[p / side]
                    }
                    for p in tile.indices {
                        weights[p] -= (dx * axis[p % side] + dy * axis[p / side]) * scale
                    }
                }
                // The metric applies the projection once, on the template side.
                var squared = 0.0
                for p in tile.indices { squared += weights[p] * tile[p] }
                let length = squared.squareRoot()
                for p in tile.indices { result[p * PetalGlyphs.glyphCount + glyph] = weights[p] / length }
            }
            return result
        }

        /// The blur of the coarse templates (3.4 units).
        static let coarseBlur = 3
        /// Template raster step in canvas units.
        static let rasterStep = 0.5
        /// The raster starts this far outside the tile square, so blur reaches
        /// in from the gutter.
        static let rasterMargin = 4.0
        /// Raster side in steps.
        static let rasterSide = 67

        /// Tile-local coordinate of every grid index on either axis:
        /// `(i + ½) · 25 / 12` …
        let grid: UnsafeMutablePointer<Double>
        /// … and of the coarse grid: `(i + ½) · 25 / 6`.
        let coarseGrid: UnsafeMutablePointer<Double>
        /// Per blur (at `blur · points`): the tile's inside at the grid points,
        /// mean-centred.
        let inside: UnsafeMutablePointer<Double>
        /// Per blur and glyph (at ``offset(_:_:)``): the ink at the grid
        /// points, mean-centred.
        let ink: UnsafeMutablePointer<Double>
        /// Per blur and glyph (`blur · 16 + glyph`): the lengths of the light
        /// (inside less ink) and dark (ink) templates.
        let lightNorm: UnsafeMutablePointer<Double>
        let darkNorm: UnsafeMutablePointer<Double>
        /// Per blur and glyph (at ``offset(_:_:)``): the light and dark
        /// templates scaled to unit length.
        let light: UnsafeMutablePointer<Double>
        let dark: UnsafeMutablePointer<Double>
        /// Per glyph (at `glyph · 36`): the coarse light and dark templates,
        /// unit length.
        let coarseLight: UnsafeMutablePointer<Double>
        let coarseDark: UnsafeMutablePointer<Double>

        /// Offset of the templates of `glyph` under blur `blur` in
        /// ``ink``, ``light`` and ``dark``.
        static func offset(_ blur: Int, _ glyph: Int) -> Int {
            (blur * PetalGlyphs.glyphCount + glyph) * points
        }

        private static func table(_ count: Int) -> UnsafeMutablePointer<Double> {
            let table = UnsafeMutablePointer<Double>.allocate(capacity: count)
            table.initialize(repeating: 0, count: count)
            return table
        }

        private init() {
            let glyphs = PetalGlyphs.glyphCount
            let points = Self.points
            let coarsePoints = Self.coarsePoints
            grid = Self.table(PetalKana.grid)
            coarseGrid = Self.table(PetalKana.coarseGrid)
            inside = Self.table(blurs.count * points)
            ink = Self.table(blurs.count * glyphs * points)
            lightNorm = Self.table(blurs.count * glyphs)
            darkNorm = Self.table(blurs.count * glyphs)
            light = Self.table(blurs.count * glyphs * points)
            dark = Self.table(blurs.count * glyphs * points)
            coarseLight = Self.table(glyphs * coarsePoints)
            coarseDark = Self.table(glyphs * coarsePoints)
            for i in 0..<PetalKana.grid { grid[i] = Self.gridPoint(i, PetalKana.grid) }
            for i in 0..<PetalKana.coarseGrid { coarseGrid[i] = Self.gridPoint(i, PetalKana.coarseGrid) }
            let insideRaster = Self.raster(nil)
            let inkRasters = (0..<glyphs).map { Self.raster($0) }
            let cells = Self.rasterSide * Self.rasterSide
            var pass = [Double](repeating: 0, count: cells)
            var insideBlurred = [Double](repeating: 0, count: cells)
            var inkBlurred = [Double](repeating: 0, count: cells)
            var lightValues = [Double](repeating: 0, count: points)
            var coarseInside = [Double](repeating: 0, count: coarsePoints)
            var coarseInk = [Double](repeating: 0, count: coarsePoints)
            var coarseLightValues = [Double](repeating: 0, count: coarsePoints)
            var fine = [Double](repeating: 0, count: points)
            for blur in blurs.indices {
                let sigma = blurs[blur]
                Self.blurRaster(insideRaster, sigma: sigma, pass: &pass, out: &insideBlurred)
                Self.sampleRaster(insideBlurred, side: PetalKana.grid, out: &fine)
                for p in 0..<points { inside[blur * points + p] = fine[p] }
                for glyph in 0..<glyphs {
                    Self.blurRaster(inkRasters[glyph], sigma: sigma, pass: &pass, out: &inkBlurred)
                    let at = Self.offset(blur, glyph)
                    Self.sampleRaster(inkBlurred, side: PetalKana.grid, out: &fine)
                    for p in 0..<points { ink[at + p] = fine[p] }
                    for p in 0..<points { lightValues[p] = inside[blur * points + p] - ink[at + p] }
                    let lightLength = Self.norm(lightValues)
                    let darkLength = Self.norm(fine)
                    lightNorm[blur * glyphs + glyph] = lightLength
                    darkNorm[blur * glyphs + glyph] = darkLength
                    for p in 0..<points {
                        light[at + p] = lightValues[p] / lightLength
                        dark[at + p] = ink[at + p] / darkLength
                    }
                    if blur == Self.coarseBlur {
                        Self.sampleRaster(insideBlurred, side: PetalKana.coarseGrid, out: &coarseInside)
                        Self.sampleRaster(inkBlurred, side: PetalKana.coarseGrid, out: &coarseInk)
                        for p in 0..<coarsePoints { coarseLightValues[p] = coarseInside[p] - coarseInk[p] }
                        let coarseLightLength = Self.norm(coarseLightValues)
                        let coarseDarkLength = Self.norm(coarseInk)
                        for p in 0..<coarsePoints {
                            coarseLight[glyph * coarsePoints + p] = coarseLightValues[p] / coarseLightLength
                            coarseDark[glyph * coarsePoints + p] = coarseInk[p] / coarseDarkLength
                        }
                    }
                }
            }
        }

        /// Tile-local coordinate of grid index `i` on either axis of a grid of
        /// `side` points.
        static func gridPoint(_ i: Int, _ side: Int) -> Double {
            (Double(i) + 0.5) * PetalLayout.kanaTile / Double(side)
        }

        /// Coverage on the template raster of the tile's inside (`glyph` nil)
        /// or of `glyph`'s ink: raster point `a` is at `−4 + a / 2` units; each
        /// value is the share of its 4 × 4 sub-points `(m − 1.5) / 8` units
        /// around it that are covered.
        static func raster(_ glyph: Int?) -> [Double] {
            let side = rasterSide
            var table = [Double](repeating: 0, count: side * side)
            for b in 0..<side {
                for a in 0..<side {
                    let u0 = -rasterMargin + Double(a) * rasterStep
                    let v0 = -rasterMargin + Double(b) * rasterStep
                    var hits = 0
                    for n in 0..<4 {
                        for m in 0..<4 {
                            let u = u0 + (Double(m) - 1.5) / 8.0
                            let v = v0 + (Double(n) - 1.5) / 8.0
                            let covered: Bool
                            if let glyph {
                                covered = PetalLayout.inked(glyph, u, v)
                            } else {
                                covered = PetalLayout.kanaInside(u: u, v: v)
                            }
                            if covered { hits += 1 }
                        }
                    }
                    table[b * side + a] = Double(hits) / 16.0
                }
            }
            return table
        }

        /// Separable Gaussian blur of a raster into `out` (`pass` is scratch):
        /// taps every ``rasterStep`` out to `⌈3σ / step⌉`, weights
        /// `exp(−d² / (2σ²))` normalised by their sum, points outside counting
        /// as zero; rows first.
        static func blurRaster(_ table: [Double], sigma: Double, pass: inout [Double], out: inout [Double]) {
            let reach = Int((3.0 * sigma / rasterStep).rounded(.up))
            var weights = (-reach...reach).map { k -> Double in
                let d = Double(k) * rasterStep
                return exp(-(d * d) / (2.0 * sigma * sigma))
            }
            var sum = 0.0
            for weight in weights { sum += weight }
            for index in weights.indices { weights[index] = weights[index] / sum }
            blurPass(table, &pass, weights, reach, alongRows: true)
            blurPass(pass, &out, weights, reach, alongRows: false)
        }

        private static func blurPass(
            _ source: [Double], _ out: inout [Double], _ weights: [Double], _ reach: Int, alongRows: Bool
        ) {
            let side = rasterSide
            for b in 0..<side {
                for a in 0..<side {
                    var acc = 0.0
                    for k in -reach...reach {
                        let aa = alongRows ? a + k : a
                        let bb = alongRows ? b : b + k
                        if aa < 0 || bb < 0 || aa >= side || bb >= side { continue }
                        acc += weights[k + reach] * source[bb * side + aa]
                    }
                    out[b * side + a] = acc
                }
            }
        }

        /// A blurred raster at the `side` × `side` grid points (bilinear) into
        /// `out`, mean-centred.
        static func sampleRaster(_ table: [Double], side: Int, out: inout [Double]) {
            let rasterSide = Self.rasterSide
            for j in 0..<side {
                for i in 0..<side {
                    let fa = (gridPoint(i, side) + rasterMargin) / rasterStep
                    let fb = (gridPoint(j, side) + rasterMargin) / rasterStep
                    let a0 = Int(fa.rounded(.down))
                    let b0 = Int(fb.rounded(.down))
                    let ta = fa - Double(a0)
                    let tb = fb - Double(b0)
                    let top = table[b0 * rasterSide + a0] * (1.0 - ta) + table[b0 * rasterSide + a0 + 1] * ta
                    let bottom = table[(b0 + 1) * rasterSide + a0] * (1.0 - ta)
                        + table[(b0 + 1) * rasterSide + a0 + 1] * ta
                    out[j * side + i] = top * (1.0 - tb) + bottom * tb
                }
            }
            let n = side * side
            var sum = 0.0
            for p in 0..<n { sum += out[p] }
            let mean = sum / Double(n)
            for p in 0..<n { out[p] = out[p] - mean }
        }

        /// The length of `values`, at least `1e-12`.
        static func norm(_ values: [Double]) -> Double {
            var sum = 0.0
            for value in values { sum += value * value }
            return PetalNumeric.maxNum(sum.squareRoot(), 1e-12)
        }
    }

    /// The band reader with its scratch buffers, reused between captures (one
    /// at a time: see ``lease(_:)``).
    final class Reader {
        private static let pilots = PetalLayout.kanaPilots
        /// Step of the coarse pilot search in canvas units.
        private static let coarseStep = 2.0
        /// A pilot whose coarse correlation is below this is not followed further.
        private static let pilotCoarseMin = 0.35
        /// A pilot whose final correlation is below this is not used.
        private static let pilotMin = 0.5

        private let tables = Tables.shared
        /// The samples of the last ``sampleTile(_:_:_:_:_:_:)``, minus their
        /// mean, with their count, mean and energy (sum of squares).
        private let samples = UnsafeMutablePointer<Double>.allocate(capacity: Tables.points)
        private var count = 0
        private var mean = 0.0
        private var energy = 0.0
        private var view: PetalLumaView?
        private var pose = PetalPose.plain(.identity)

        // the best shift of the last search and its correlation
        private var bestX = 0.0
        private var bestY = 0.0
        private var bestScore = 0.0

        // pilots kept after the coarse search, then found
        private var coarseTile = [Int](repeating: 0, count: Reader.pilots)
        private var coarseX = [Double](repeating: 0, count: Reader.pilots)
        private var coarseY = [Double](repeating: 0, count: Reader.pilots)
        private var coarseCount = 0
        private struct PilotFit {
            var x = 0.0
            var y = 0.0
            var score = 0.0
            var level = 0.0
        }
        private var fits = [PilotFit](repeating: PilotFit(), count: Reader.pilots * blurs.count)
        private var foundCentreX = [Double](repeating: 0, count: Reader.pilots)
        private var foundCentreY = [Double](repeating: 0, count: Reader.pilots)
        private var foundShiftX = [Double](repeating: 0, count: Reader.pilots)
        private var foundShiftY = [Double](repeating: 0, count: Reader.pilots)
        private var foundLevel = [Double](repeating: 0, count: Reader.pilots)
        private var foundLight = [Bool](repeating: false, count: Reader.pilots)
        private(set) var foundCount = 0

        // the shift field (per axis: constant, x and y terms) and level lines
        private var fieldX = [0.0, 0.0, 0.0]
        private var fieldY = [0.0, 0.0, 0.0]
        private var fieldCentre = 0.0
        private var lightIntercept = 0.0
        private var lightSlope = 0.0
        private var darkIntercept = 0.0
        private var darkSlope = 0.0

        // the band's readings, in data order
        private(set) var blur = 0
        private(set) var tileRead = [Bool](repeating: false, count: PetalKana.dataTiles)
        private(set) var tileLevel = [Double](repeating: 0, count: PetalKana.dataTiles)
        private(set) var tileLight = [Bool](repeating: false, count: PetalKana.dataTiles)
        private(set) var tileMargin = [Double](repeating: 0, count: PetalKana.dataTiles)
        private(set) var tileGlyph = [UInt8](repeating: 0, count: PetalKana.dataTiles)
        private(set) var tileLead = [Double](repeating: 0, count: PetalKana.dataTiles)
        private var scores = [Double](repeating: 0, count: PetalGlyphs.glyphCount)
        private lazy var compactTaps = [UInt8](repeating: 0, count: PetalKana.dataTiles * Tables.coarsePoints)
        private lazy var cachedSamples = [Double](repeating: 0, count: PetalKana.dataTiles * (Tables.coarsePoints + 1))
        private(set) var lightScores = [Double](repeating: 0, count: PetalKana.dataTiles * PetalGlyphs.glyphCount)
        private(set) var darkScores = [Double](repeating: 0, count: PetalKana.dataTiles * PetalGlyphs.glyphCount)

        init() {
            samples.initialize(repeating: 0, count: Tables.points)
        }

        deinit {
            samples.deallocate()
        }

        private static let lock = NSLock()
        private static var idle: [Reader] = []

        /// Runs `body` with a reader no other thread uses: an idle one, or a
        /// new one when every reader is busy. At most two are kept.
        static func lease(_ body: (Reader) -> Void) {
            lock.lock()
            let reader = idle.popLast() ?? Reader()
            lock.unlock()
            body(reader)
            reader.view = nil
            lock.lock()
            if idle.count < 2 { idle.append(reader) }
            lock.unlock()
        }

        /// Sample once at the square pose. Reuse the raw taps only if the
        /// polarity word verifies and gives us both background levels.
        func readCompact(
            _ view: PetalLumaView, pose: PetalPose, header: PetalLaneHeader,
            polarity: PetalKanaLane, glyphs: PetalKanaLane
        ) -> (PetalKanaResult, PetalKanaResult)? {
            guard view.width > 0, view.height > 0 else { return nil }
            self.view = view
            self.pose = pose
            let points = Tables.coarsePoints
            var missing = 0
            for (i, tile) in PetalLayout.kanaDataTable[polarity.band].enumerated() {
                tileRead[i] = tileInImage(tile)
                if i % 2 == 1 && (!tileRead[i - 1] || !tileRead[i]) {
                    missing += 1
                    if missing > glyphParityLength { return nil }
                }
                guard tileRead[i] else { continue }
                let sum = sampleRaw(
                    PetalLayout.kanaTileX[tile], PetalLayout.kanaTileY[tile], 0, 0, tables.coarseGrid, PetalKana.coarseGrid
                )
                guard sum.isFinite else { return nil }
                var level = 0
                for p in 0..<points {
                    let tap = UInt8(samples[p] + 0.5)
                    compactTaps[i * points + p] = tap
                    level += Int(tap)
                }
                tileLevel[i] = Double(level)
            }
            guard let verified = recoverPolarity(polarity, header: header, read: tileRead, levels: tileLevel) else {
                return nil
            }
            let signs = encodeValidated(polarity, data: verified.result.data)
            var sums = [0, 0]
            var counts = [0, 0]
            for i in 0..<dataTiles where tileRead[i] {
                let s = isLight(i, signs: signs) ? 1 : 0
                sums[s] += Int(tileLevel[i])
                counts[s] += points
            }
            guard counts[0] > 0, counts[1] > 0 else { return nil }
            let dark = (sums[0] + counts[0] / 2) / counts[0]
            let light = (sums[1] + counts[1] / 2) / counts[1]
            let masks = neighbourMasks(band: polarity.band, signs: signs)
            let result = softWord(glyphs, header: verified.header, read: tileRead, signs: signs, completionLimit: 68, onFailure: { word in
                refinedWord(
                    glyphs, header: verified.header, read: tileRead, signs: signs, taps: compactTaps,
                    pedestals: [dark, light], masks: masks, word: word
                )
            }) { i, isLight in
                compactGlyph(compactTaps, offset: i * points, pedestal: isLight ? light : dark, light: isLight, mask: masks[i])
            }
            guard let result else { return nil }
            return (verified, result)
        }

        /// Reads band `band`'s data tiles into the tile arrays; `false` when
        /// fewer than two pilots are found or the pilots show no contrast
        /// between light and dark tiles.
        func observe(_ view: PetalLumaView, pose: PetalPose, band: Int) -> Bool {
            if view.width <= 0 || view.height <= 0 { return false }
            self.view = view
            self.pose = pose
            let half = PetalLayout.kanaTile / 2.0
            // coarse search of every pilot in view
            coarseCount = 0
            for tile in PetalLayout.kanaPilotTable[band] where tileInImage(tile) {
                coarsePilot(tile)
                if bestScore >= Self.pilotCoarseMin {
                    coarseTile[coarseCount] = tile
                    coarseX[coarseCount] = bestX
                    coarseY[coarseCount] = bestY
                    coarseCount += 1
                }
            }
            if coarseCount < 2 { return false }
            // Score each of the nine shifts once against all blur templates.
            for c in 0..<coarseCount {
                scoreShift(c, blurs.indices, coarseX[c], coarseY[c], reset: true)
                refinePilot(c, blurs.indices, step: 1.0)
            }
            // Sum in pilot order. Equal scores keep the first blur.
            blur = 0
            var best = -Double.greatestFiniteMagnitude
            for index in blurs.indices {
                var sum = 0.0
                for c in 0..<coarseCount {
                    sum += fits[c * blurs.count + index].score
                }
                if sum > best {
                    best = sum
                    blur = index
                }
            }
            foundCount = 0
            for c in 0..<coarseCount {
                let tile = coarseTile[c]
                let selected = blur..<(blur + 1)
                refinePilot(c, selected, step: 0.5)
                refinePilot(c, selected, step: 0.25)
                let fit = fits[c * blurs.count + blur]
                if fit.score < Self.pilotMin { continue }
                foundCentreX[foundCount] = PetalLayout.kanaTileX[tile] + half
                foundCentreY[foundCount] = PetalLayout.kanaTileY[tile] + half
                foundShiftX[foundCount] = fit.x
                foundShiftY[foundCount] = fit.y
                foundLevel[foundCount] = fit.level
                foundLight[foundCount] = PetalLayout.kanaPilotSymbols[PetalLayout.kanaTilePilot[tile]].light
                foundCount += 1
            }
            if foundCount < 2 { return false }
            fitShiftField()
            guard let lightLine = levelLine(light: true) else { return false }
            (lightIntercept, lightSlope) = lightLine
            guard let darkLine = levelLine(light: false) else { return false }
            (darkIntercept, darkSlope) = darkLine
            let points = Tables.points
            let data = PetalLayout.kanaDataTable[band]
            for i in 0..<PetalKana.dataTiles {
                let tile = data[i]
                tileRead[i] = false
                if !tileInImage(tile) { continue }
                let x0 = PetalLayout.kanaTileX[tile]
                let y0 = PetalLayout.kanaTileY[tile]
                let centreX = x0 + half
                let centreY = y0 + half
                let (shiftX, shiftY) = shiftAt(centreX, centreY)
                sampleTile(x0, y0, shiftX, shiftY, tables.grid, PetalKana.grid)
                let x = (centreX - PetalLayout.canvas / 2.0) / 512.0
                let high = lightIntercept + lightSlope * x
                let low = darkIntercept + darkSlope * x
                let halfContrast = (high - low) / 2.0
                if halfContrast <= 1.0 { continue }
                let threshold = (high + low) / 2.0
                // a light template is the inside less the ink, so one dot
                // product with the inside and one with each glyph's ink give
                // both polarities' correlations
                let offset = i * PetalGlyphs.glyphCount
                if energy > 1e-9 {
                    let root = energy.squareRoot()
                    let insideDot = dot(tables.inside + blur * points)
                    for g in 0..<PetalGlyphs.glyphCount {
                        let inkDot = dot(tables.ink + Tables.offset(blur, g))
                        let norms = blur * PetalGlyphs.glyphCount + g
                        let light = (insideDot - inkDot) / tables.lightNorm[norms] / root
                        let dark = inkDot / tables.darkNorm[norms] / root
                        lightScores[offset + g] = light
                        darkScores[offset + g] = dark
                        scores[g] = PetalNumeric.maxNum(light, dark)
                    }
                } else {
                    for g in 0..<PetalGlyphs.glyphCount {
                        scores[g] = 0
                        lightScores[offset + g] = 0
                        darkScores[offset + g] = 0
                    }
                }
                let first = bestGlyph(scores, offset: 0)
                var second = -Double.greatestFiniteMagnitude
                for g in 0..<PetalGlyphs.glyphCount where g != first {
                    second = PetalNumeric.maxNum(second, scores[g])
                }
                tileRead[i] = true
                tileLevel[i] = mean
                tileLight[i] = mean > threshold
                tileMargin[i] = abs(mean - threshold) / halfContrast
                tileGlyph[i] = UInt8(first)
                tileLead[i] = scores[first] - second
            }
            return true
        }

        /// Both grids use half the fitted correction from the square's pose.
        func resampleGlyph(tile: Int, light: Bool, cacheIndex: Int?, mask: Int? = nil) -> (Int, Double) {
            let broad = blur == Tables.strongestBlur
            if let cacheIndex, mask != nil {
                let start = cacheIndex * (Tables.coarsePoints + 1)
                count = Tables.coarsePoints
                for p in 0..<count { samples[p] = cachedSamples[start + p] }
                energy = cachedSamples[start + count]
            } else {
                let x = PetalLayout.kanaTileX[tile]
                let y = PetalLayout.kanaTileY[tile]
                let half = PetalLayout.kanaTile / 2.0
                let (sx, sy) = shiftAt(x + half, y + half)
                sampleTile(x, y, sx * 0.5, sy * 0.5, broad ? tables.coarseGrid : tables.grid + Tables.inset,
                           broad ? PetalKana.coarseGrid : Tables.innerSide)
                if let cacheIndex {
                    let start = cacheIndex * (Tables.coarsePoints + 1)
                    for p in 0..<count { cachedSamples[start + p] = samples[p] }
                    cachedSamples[start + count] = energy
                }
            }
            if broad {
                let templates = mask == nil
                    ? (light ? Tables.blurredLight : Tables.blurredDark)
                    : (light ? Tables.neighbourLight : Tables.neighbourDark)
                for g in scores.indices { scores[g] = 0 }
                for p in 0..<count {
                    let at = p * PetalGlyphs.glyphCount
                    let sample = samples[p]
                    for g in scores.indices { scores[g] += sample * templates[at + g] }
                }
                if let mask {
                    let bias = light ? Tables.lightBias : Tables.darkBias
                    for g in scores.indices { scores[g] -= bias[mask * PetalGlyphs.glyphCount + g] }
                }
                return blurredGlyph(scores, energy: energy, corrected: mask != nil)
            }
            let templates = light ? Tables.innerLight : Tables.innerDark
            let root = energy.squareRoot()
            for g in 0..<PetalGlyphs.glyphCount {
                let offset = (blur * PetalGlyphs.glyphCount + g) * Tables.innerPoints
                var sum = 0.0
                for p in 0..<count { sum += samples[p] * templates[offset + p] }
                scores[g] = energy <= 1e-9 ? 0 : sum / root
            }
            return softGlyph(scores, offset: 0)
        }

        /// Coarse search of a pilot: shifts on a ``coarseStep`` grid within its
        /// reach, sampled on the coarse grid under the coarse template; leaves
        /// the best shift in ``bestX``, ``bestY`` and its correlation in
        /// ``bestScore``.
        private func coarsePilot(_ tile: Int) {
            let symbol = PetalLayout.kanaPilotSymbols[PetalLayout.kanaTilePilot[tile]]
            let template = (symbol.light ? tables.coarseLight : tables.coarseDark) + symbol.glyph * Tables.coarsePoints
            let x = PetalLayout.kanaTileX[tile]
            let y = PetalLayout.kanaTileY[tile]
            let steps = Int((pilotReach(y + PetalLayout.kanaTile / 2.0) / Self.coarseStep).rounded(.down))
            var bx = 0.0
            var by = 0.0
            var best = -Double.greatestFiniteMagnitude
            for dy in -steps...steps {
                for dx in -steps...steps {
                    let sx = Self.coarseStep * Double(dx)
                    let sy = Self.coarseStep * Double(dy)
                    sampleTile(x, y, sx, sy, tables.coarseGrid, PetalKana.coarseGrid)
                    let score = correlate(template)
                    if score > best {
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

        /// Try the eight neighbours in row order, keeping the previous winner's
        /// score and level at the centre. Blurs are searched together only when
        /// they share the same starting shift.
        private func refinePilot(_ c: Int, _ indices: Range<Int>, step: Double) {
            let centre = fits[c * blurs.count + indices.lowerBound]
            for dy in -1...1 {
                for dx in -1...1 where dx != 0 || dy != 0 {
                    scoreShift(c, indices, centre.x + step * Double(dx), centre.y + step * Double(dy))
                }
            }
        }

        /// The first shift initializes every candidate. Strict comparison then
        /// keeps the centre on a tie, including when a reader is reused.
        private func scoreShift(_ c: Int, _ indices: Range<Int>, _ sx: Double, _ sy: Double, reset: Bool = false) {
            let tile = coarseTile[c]
            let symbol = PetalLayout.kanaPilotSymbols[PetalLayout.kanaTilePilot[tile]]
            let templates = symbol.light ? tables.light : tables.dark
            sampleTile(PetalLayout.kanaTileX[tile], PetalLayout.kanaTileY[tile], sx, sy, tables.grid, PetalKana.grid)
            for index in indices {
                let score = correlate(templates + Tables.offset(index, symbol.glyph))
                let at = c * blurs.count + index
                if reset || score > fits[at].score {
                    fits[at] = PilotFit(x: sx, y: sy, score: score, level: mean)
                }
            }
        }

        /// Samples the tile whose top-left corner is `(x, y)` (square
        /// coordinates), moved by `(sx, sy)`, at the `side` × `side` points of
        /// `grid` into ``samples``: the pose maps the tile's centre `o` and the
        /// points one unit to its right and below it (`o + u`, `o + v`), and
        /// grid point `(a, b)` from the centre is sampled at `(o + b·v) + a·u`.
        /// Leaves raw luminance in ``samples`` and returns the sum.
        private func sampleRaw(
            _ x: Double, _ y: Double, _ sx: Double, _ sy: Double, _ grid: UnsafeMutablePointer<Double>, _ side: Int
        ) -> Double {
            let view = self.view!
            let half = PetalLayout.kanaTile / 2.0
            let cx = x + half + sx
            let cy = y + half + sy
            let (ox, oy) = pose.apply(cx, cy)
            let (rx, ry) = pose.apply(cx + 1.0, cy)
            let (dx, dy) = pose.apply(cx, cy + 1.0)
            let ux = rx - ox
            let uy = ry - oy
            let vx = dx - ox
            let vy = dy - oy
            var sum = 0.0
            var index = 0
            for j in 0..<side {
                let b = grid[j] - half
                let rowX = ox + b * vx
                let rowY = oy + b * vy
                for i in 0..<side {
                    let a = grid[i] - half
                    let value = view.sample(rowX + a * ux, rowY + a * uy)
                    samples[index] = value
                    sum += value
                    index += 1
                }
            }
            return sum
        }

        /// Centre the samples and record their mean and energy for correlation.
        private func sampleTile(
            _ x: Double, _ y: Double, _ sx: Double, _ sy: Double, _ grid: UnsafeMutablePointer<Double>, _ side: Int
        ) {
            let sum = sampleRaw(x, y, sx, sy, grid, side)
            let index = side * side
            let m = sum / Double(index)
            var e = 0.0
            for k in 0..<index {
                let centred = samples[k] - m
                samples[k] = centred
                e += centred * centred
            }
            count = index
            mean = m
            energy = e
        }

        /// The dot product of the last ``samples`` with `template`.
        private func dot(_ template: UnsafeMutablePointer<Double>) -> Double {
            var sum = 0.0
            for k in 0..<count { sum += samples[k] * template[k] }
            return sum
        }

        /// Correlation of the last ``samples`` (mean-centred, energy
        /// ``energy``) with the unit, mean-centred `template`.
        private func correlate(_ template: UnsafeMutablePointer<Double>) -> Double {
            energy <= 1e-9 ? 0.0 : dot(template) / energy.squareRoot()
        }

        /// Whether every corner of `tile` maps inside the image.
        private func tileInImage(_ tile: Int) -> Bool {
            let view = self.view!
            let x = PetalLayout.kanaTileX[tile]
            let y = PetalLayout.kanaTileY[tile]
            let side = PetalLayout.kanaTile
            let width = Double(view.width)
            let height = Double(view.height)
            for corner in 0..<4 {
                let u = corner % 2 == 1 ? side : 0.0
                let v = corner >= 2 ? side : 0.0
                let (px, py) = pose.apply(x + u, y + v)
                if !(px >= 0.0 && py >= 0.0 && px < width && py < height) { return false }
            }
            return true
        }

        /// How far (canvas units) the pose can miss a pilot centred `y` units
        /// down the square (negative above it): 4 units at the square's edge,
        /// growing by 10 over a band's 290-unit height.
        private func pilotReach(_ y: Double) -> Double {
            let beyond = y < 0.0 ? -y : y - PetalLayout.canvas
            return 4.0 + 10.0 * PetalNumeric.minNum(PetalNumeric.maxNum(beyond, 0.0) / 290.0, 1.2)
        }

        /// Fits the band's shift field to the found pilots: per axis an affine
        /// function of the tile centre (`x` scaled by 512 around the square's
        /// middle, `y` by 145 around the pilots' mean) by least squares, or
        /// their mean shift when fewer than three pilots fit one.
        private func fitShiftField() {
            let n = Double(foundCount)
            var sumY = 0.0
            for p in 0..<foundCount { sumY += foundCentreY[p] }
            fieldCentre = sumY / n
            var meanX = 0.0
            for p in 0..<foundCount { meanX += foundShiftX[p] }
            var meanY = 0.0
            for p in 0..<foundCount { meanY += foundShiftY[p] }
            fieldX = [meanX / n, 0.0, 0.0]
            fieldY = [meanY / n, 0.0, 0.0]
            if foundCount < 3 { return }
            var normal = [[Double]](repeating: [0.0, 0.0, 0.0], count: 3)
            var rightX = [0.0, 0.0, 0.0]
            var rightY = [0.0, 0.0, 0.0]
            for p in 0..<foundCount {
                let basis = [
                    1.0,
                    (foundCentreX[p] - PetalLayout.canvas / 2.0) / 512.0,
                    (foundCentreY[p] - fieldCentre) / 145.0,
                ]
                for i in 0..<3 {
                    for j in 0..<3 { normal[i][j] += basis[i] * basis[j] }
                    rightX[i] += basis[i] * foundShiftX[p]
                    rightY[i] += basis[i] * foundShiftY[p]
                }
            }
            guard let solvedX = Self.solve3(normal, rightX), let solvedY = Self.solve3(normal, rightY) else { return }
            fieldX = solvedX
            fieldY = solvedY
        }

        /// The shift of the field at the tile centre `(x, y)`.
        private func shiftAt(_ x: Double, _ y: Double) -> (Double, Double) {
            let b1 = (x - PetalLayout.canvas / 2.0) / 512.0
            let b2 = (y - fieldCentre) / 145.0
            return (
                fieldX[0] * 1.0 + fieldX[1] * b1 + fieldX[2] * b2,
                fieldY[0] * 1.0 + fieldY[1] * b1 + fieldY[2] * b2
            )
        }

        /// Solves `normal · s = right` by Gauss–Jordan elimination with partial
        /// pivoting; `nil` when a pivot is below `1e-9`. Of equal pivots the
        /// last wins, as the reference's `max_by` picks.
        private static func solve3(_ normal: [[Double]], _ right: [Double]) -> [Double]? {
            var m = normal
            var r = right
            for col in 0..<3 {
                var pivot = col
                for row in (col + 1)..<3
                where PetalNumeric.totalOrderKey(abs(m[row][col])) >= PetalNumeric.totalOrderKey(abs(m[pivot][col])) {
                    pivot = row
                }
                if abs(m[pivot][col]) < 1e-9 { return nil }
                m.swapAt(col, pivot)
                r.swapAt(col, pivot)
                for row in 0..<3 where row != col {
                    let factor = m[row][col] / m[col][col]
                    for k in col..<3 { m[row][k] -= factor * m[col][k] }
                    r[row] -= factor * r[col]
                }
            }
            return [r[0] / m[0][0], r[1] / m[1][1], r[2] / m[2][2]]
        }

        /// A level that varies linearly across the band, fitted by least
        /// squares to the levels of the light (`light`) or dark found pilots
        /// against `(x − 512) / 512`, as `(intercept, slope)`; a constant when
        /// the pilots do not spread, `nil` without such pilots.
        private func levelLine(light: Bool) -> (Double, Double)? {
            var xs: [Double] = []
            var ys: [Double] = []
            for p in 0..<foundCount where foundLight[p] == light {
                xs.append((foundCentreX[p] - PetalLayout.canvas / 2.0) / 512.0)
                ys.append(foundLevel[p])
            }
            if xs.isEmpty { return nil }
            let n = Double(xs.count)
            var sx = 0.0
            for x in xs { sx += x }
            let mx = sx / n
            var sy = 0.0
            for y in ys { sy += y }
            let my = sy / n
            var sxx = 0.0
            for x in xs { sxx += (x - mx) * (x - mx) }
            if sxx < 1e-6 { return (my, 0.0) }
            var sxy = 0.0
            for p in xs.indices { sxy += (xs[p] - mx) * (ys[p] - my) }
            let slope = sxy / sxx
            return (my - slope * mx, slope)
        }
    }
}
