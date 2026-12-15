import XCTest
@testable import IrohaSwift

/// Ports of the `kana`, `glyphs` and card `layout` unit tests of `crates/iroha_petal`.
final class PetalKanaTests: XCTestCase {
    private typealias Support = PetalTestSupport

    func testRawPolarityFitsOnlyVisibleDataTilesAndChecksTheFrame() throws {
        let header = PetalLaneHeader(tag: 9, frame: 0)
        let data = try PetalKana.kanaData(header, lane: .p1, atoms: [UInt8](repeating: 11, count: 16))
        let word = try PetalKana.encodeKanaLane(.p1, data: data)
        var read = [Bool](repeating: true, count: PetalKana.dataTiles)
        var levels = [Double](repeating: 1e6, count: read.count)
        for missing in [0, 10, 13] {
            for i in 0..<(word.count * 8) {
                read[i] = i >= missing * 8
                let lit = (word[i / 8] >> (7 - i % 8)) & 1 != 0
                levels[i] = !read[i] ? 1e6 : (lit ? 89 : 85)
            }
            let got = try XCTUnwrap(PetalKana.recoverPolarity(
                .p1, header: PetalLaneHeader(tag: 9, frame: 65535), read: read, levels: levels
            ))
            XCTAssertEqual(got.result.data, data)
            XCTAssertEqual(got.header, header)
            XCTAssertEqual(got.result.erasures, missing == 10 ? 7 : missing)
            XCTAssertNil(PetalKana.recoverPolarity(
                .p1, header: PetalLaneHeader(tag: 9, frame: 3), read: read, levels: levels
            ))
        }
        for i in 0..<(word.count * 8) { read[i] = false }
        XCTAssertNil(PetalKana.recoverPolarity(.p1, header: header, read: read, levels: levels))
    }

    func testExtendedPolarityRequiresAMatchingCRCEvenAtWrap() throws {
        let header = PetalLaneHeader(tag: 33, frame: 0)
        let data = try PetalKana.kanaData(header, lane: .p0, atoms: [UInt8](repeating: 11, count: 16))
        var word = try PetalKana.encodeKanaLane(.p0, data: data)
        var confidence = [Double](repeating: 1, count: word.count)
        for i in 0..<13 {
            word[i] ^= 0x53
            confidence[i] = 0
        }
        let recovered = try XCTUnwrap(PetalKana.decodeKanaWord(
            .p0, header: PetalLaneHeader(tag: 33, frame: 65535), word: word, confidence: confidence
        ))
        XCTAssertEqual(recovered.header, header)
        XCTAssertEqual(recovered.result.data, data)
        XCTAssertEqual(recovered.result.erasures, 13)
        XCTAssertNil(PetalKana.decodeKanaWord(
            .p0, header: PetalLaneHeader(tag: 34, frame: 65535), word: word, confidence: confidence
        ))
    }

    func testSoftGlyphsRecoverThirtyDamagedBytesOnlyUnderVerifiedPolarity() throws {
        let header = PetalLaneHeader(tag: 44, frame: 2)
        let polarity = try PetalKana.kanaData(header, lane: .p0, atoms: [UInt8](repeating: 42, count: 16))
        let signs = try PetalKana.encodeKanaLane(.p0, data: polarity)
        let verified = try XCTUnwrap(PetalKana.decodeKanaWord(
            .p0, header: header, word: signs, confidence: [Double](repeating: 1, count: signs.count)
        ))
        let data = try PetalKana.kanaData(header, lane: .k0, atoms: [UInt8](repeating: 7, count: 112))
        var word = try PetalKana.encodeKanaLane(.k0, data: data)
        var seen = [Bool](repeating: true, count: PetalKana.dataTiles)
        seen[0] = false
        var light = [Double](repeating: 0, count: seen.count * 16)
        var dark = light
        for i in seen.indices {
            let isLight = i >= 296 || (signs[i / 8] >> (7 - i % 8)) & 1 != 0
            let glyph = Int((word[i / 2] >> (i % 2 == 0 ? 4 : 0)) & 15)
            let index = i * 16 + glyph
            if isLight { light[index] = 0.9 } else { dark[index] = 0.9 }
            if i < 60 && i % 2 == 0 {
                if isLight { light[index ^ 1] = 0.9001 } else { dark[index ^ 1] = 0.9001 }
                word[i / 2] ^= 0x10
            }
        }
        XCTAssertNil(PetalKana.decodeKanaWord(
            .k0, header: header, word: word, confidence: [Double](repeating: 0, count: word.count)
        ))
        let result = try XCTUnwrap(PetalKana.recoverGlyphs(.k0, verified: verified, read: seen, light: light, dark: dark))
        XCTAssertEqual(result.result.data, data)
        XCTAssertEqual(result.result.erasures, 29)
        let other = PetalKanaResult(result: verified.result, header: PetalLaneHeader(tag: header.tag, frame: 3))
        XCTAssertNil(PetalKana.recoverGlyphs(.k0, verified: other, read: seen, light: light, dark: dark))
        seen = [Bool](repeating: false, count: seen.count)
        XCTAssertNil(PetalKana.recoverGlyphs(.k0, verified: verified, read: seen, light: light, dark: dark))
    }

    func testResamplingCountsMissingBytesAndIgnoresStaleLeads() {
        let edge = 2 * PetalKana.glyphParityLength
        var read = (0..<PetalKana.dataTiles).map { $0 >= edge }
        func check(_ lead: Double, _ blur: Int, standard: Bool, neighbours: Bool) {
            let values = read.map { $0 ? lead : Double.nan }
            let plan = PetalKana.retryPlan(read: read, lead: values, blur: blur)
            XCTAssertEqual(plan.standard, standard)
            XCTAssertEqual(plan.neighbours, neighbours)
        }
        for blur in PetalKana.blurs.indices {
            check(1.0 / 16, blur, standard: true, neighbours: false)
            check(0.059, blur, standard: blur == 4, neighbours: blur == 4)
            check(3.0 / 64, blur, standard: blur == 4, neighbours: blur == 4)
            check(0.046, blur, standard: false, neighbours: blur == 4)
            check(11.0 / 256, blur, standard: false, neighbours: blur == 4)
            check(0.042, blur, standard: false, neighbours: false)
        }
        read[edge + 1] = false
        for blur in PetalKana.blurs.indices {
            check(1.0 / 16, blur, standard: false, neighbours: false)
            check(3.0 / 64, blur, standard: false, neighbours: false)
        }
    }

    func testBlurredGlyphConfidenceUsesEnergyAndFirstTie() {
        var scores = [Double](repeating: -5, count: PetalGlyphs.glyphCount)
        scores[7] = -3
        scores[9] = -4
        let (first, confidence) = PetalKana.blurredGlyph(scores, energy: 4096)
        XCTAssertEqual(first, 7)
        XCTAssertEqual(confidence, 0.5)
        XCTAssertEqual(PetalKana.blurredGlyph(scores, energy: 4096, corrected: true).1, 0.8)
        let (zero, flat) = PetalKana.blurredGlyph(scores, energy: 1e-9)
        XCTAssertEqual(zero, 0)
        XCTAssertEqual(flat, 0)
        scores[9] = -3
        let (tie, uncertain) = PetalKana.blurredGlyph(scores, energy: 1)
        XCTAssertEqual(tie, 7)
        XCTAssertEqual(uncertain, 0)
        XCTAssertEqual(PetalKana.blurredGlyph(scores, energy: 1, corrected: true).1, 0)
    }

    func testBlurredTemplatesSuppressOppositeEdgesOnBothAxes() {
        checkBlurredTemplates(corrected: false)
        checkBlurredTemplates(corrected: true)
    }

    private func checkBlurredTemplates(corrected: Bool) {
        let side = PetalKana.coarseGrid
        let points = 0..<(side * side)
        let edge = (0..<side).map { pow(corrected ? 3.0 : 4.0, -Double($0)) }
        for light in [false, true] {
            let table = corrected
                ? (light ? PetalKana.Tables.neighbourLight : PetalKana.Tables.neighbourDark)
                : (light ? PetalKana.Tables.blurredLight : PetalKana.Tables.blurredDark)
            for glyph in 0..<PetalGlyphs.glyphCount {
                var tile = [Double](repeating: 0, count: points.count)
                for y in 0..<PetalKana.grid {
                    for x in 0..<PetalKana.grid {
                        tile[y / 2 * side + x / 2] += PetalKana.templateProbe(
                            blur: 4, glyph: glyph, light: light, i: x, j: y
                        ) * 0.25
                    }
                }
                if corrected {
                    // Independent 3×3 convolution with clamped coordinates.
                    let input = tile
                    for p in points {
                        var sum = 0.0
                        for dy in -1...1 {
                            for dx in -1...1 {
                                let x = min(side - 1, max(0, p % side + dx))
                                let y = min(side - 1, max(0, p / side + dy))
                                sum += input[y * side + x] * (dx == 0 ? 3.0 : 1.0) * (dy == 0 ? 3.0 : 1.0)
                            }
                        }
                        tile[p] = sum / 25.0
                    }
                }
                let weights = points.map { table[$0 * PetalGlyphs.glyphCount + glyph] }
                let response = points.reduce(0.0) { $0 + weights[$1] * tile[$1] }
                XCTAssertGreaterThan(response, 0)
                XCTAssertEqual(weights.reduce(0, +), 0, accuracy: 1e-12)
                let mean = tile.reduce(0, +) / Double(points.count)
                var projected = tile.map { $0 - mean }
                for vertical in [false, true] {
                    for sign in [-1.0, 1.0] {
                        let axis = points.map { p -> Double in
                            let d = vertical ? p / side : p % side
                            return edge[d] + sign * edge[side - 1 - d]
                        }
                        let level = axis.reduce(0, +) / Double(points.count)
                        let direction = axis.map { $0 - level }
                        let norm = direction.reduce(0.0) { $0 + $1 * $1 }
                        let component = points.reduce(0.0) { $0 + tile[$1] * direction[$1] } / norm
                        for p in points { projected[p] -= (corrected ? 0.75 : 0.9375) * component * direction[p] }
                    }
                }
                for p in points { XCTAssertEqual(weights[p] * response, projected[p], accuracy: 1e-12) }
                if corrected {
                    let bias = light ? PetalKana.Tables.lightBias : PetalKana.Tables.darkBias
                    for mask in 0..<16 {
                        var expected = 0.0
                        for p in points {
                            let x = p % side
                            let y = p / side
                            let distances = [x, side - 1 - x, y, side - 1 - y]
                            for d in 0..<4 where mask & (1 << d) != 0 { expected += weights[p] * edge[distances[d]] }
                        }
                        XCTAssertEqual(bias[mask * PetalGlyphs.glyphCount + glyph], expected * (light ? 12 : 18), accuracy: 1e-12)
                    }
                }
            }
        }
    }

    func testLaneSizesAndIDsAreConsistent() {
        XCTAssertEqual(PetalKana.glyphWordLength, 149)
        XCTAssertEqual(PetalKana.polarityWordLength, 37)
        XCTAssertEqual(PetalLayout.kanaTiles.count, PetalLayout.kanaTileCount)
        XCTAssertEqual(PetalLayout.kanaDataTiles(0).count, PetalKana.dataTiles)
        for lane in PetalKanaLane.allCases {
            XCTAssertEqual(lane.dataLength, lane.atomCount * PetalLane.atomLength + PetalKana.checkLength, lane.name)
        }
        var ids = Set<UInt32>()
        for frame: UInt16 in [0, 1, 65_535] {
            for lane in PetalKanaLane.allCases {
                for k in 0..<lane.atomCount {
                    XCTAssertTrue(ids.insert(PetalKana.kanaFirstID(frame: frame, lane: lane) + UInt32(k)).inserted)
                }
            }
        }
        // above every turn atom id and below the u32 limit
        XCTAssertGreaterThanOrEqual(
            PetalKana.kanaFirstID(frame: 0, lane: .k0),
            PetalTurns.turnFirstID(frame: 65_535, sector: 3) + 4
        )
        XCTAssertLessThan(PetalKana.kanaFirstID(frame: 65_535, lane: .p1), UInt32.max - 16)
        XCTAssertEqual(PetalKanaLane.allCases.map(\.name), ["P0", "K0", "P1", "K1"])
        XCTAssertEqual(PetalKanaLane.allCases.map(\.code), [0x10, 0x11, 0x12, 0x13])
        XCTAssertEqual(PetalKanaLane(band: 1, glyph: true), .k1)
        XCTAssertNil(PetalKanaLane(band: 2, glyph: false))
    }

    func testWhiteningIsBalancedAndDistinctPerLane() {
        let all = PetalKanaLane.allCases.map(\.whitening)
        for (lane, whitening) in zip(PetalKanaLane.allCases, all) {
            XCTAssertEqual(whitening.count, lane.wordLength)
            let ones = whitening.reduce(0) { $0 + $1.nonzeroBitCount }
            let bits = whitening.count * 8
            XCTAssertTrue(ones > bits * 35 / 100 && ones < bits * 65 / 100, lane.name)
        }
        XCTAssertNotEqual(Array(all[1].prefix(37)), all[0])
        XCTAssertNotEqual(all[1], all[3])
    }

    func testSymbolsRoundtripThroughCodewords() throws {
        let header = PetalLaneHeader(tag: 0x5A, frame: 77)
        var words: [[UInt8]] = []
        var atoms: [[UInt8]] = []
        for lane in PetalKanaLane.allCases {
            let laneAtoms: [UInt8] = lane.isGlyph
                ? (0..<112).map { UInt8(truncatingIfNeeded: ($0 * 7) & 0xFF) ^ UInt8(lane.band) }
                : (0..<16).map { UInt8($0) ^ UInt8(lane.band) }
            atoms.append(laneAtoms)
            words.append(try PetalKana.encodeKanaLane(lane, data: PetalKana.kanaData(header, lane: lane, atoms: laneAtoms)))
        }
        var cells = try PetalFrameCells(
            d: [UInt8](repeating: 0, count: PetalLane.d.wordLength),
            fields: Array(repeating: [UInt8](repeating: 0, count: PetalLane.field(0).wordLength), count: PetalLayout.sectors)
        )
        try cells.setKana(words)
        for band in 0..<PetalLayout.kanaBands {
            let polarity = try XCTUnwrap(PetalKanaLane(band: band, glyph: false))
            let glyph = try XCTUnwrap(PetalKanaLane(band: band, glyph: true))
            XCTAssertEqual(cells.kanaPolarityWord(band: band), words[polarity.rawValue])
            XCTAssertEqual(cells.kanaGlyphWord(band: band), words[glyph.rawValue])
            let data = try PetalKana.decodeKanaLaneCounted(glyph, words[glyph.rawValue]).data
            let packet = try XCTUnwrap(PetalKana.kanaPacket(header, lane: glyph, data: data), "check matches")
            XCTAssertEqual(packet.firstID, PetalKana.kanaFirstID(frame: 77, lane: glyph))
            XCTAssertEqual(packet.atoms.flatMap { $0 }, atoms[glyph.rawValue])
            // the check refuses another frame, band or kind
            XCTAssertNil(PetalKana.kanaPacket(PetalLaneHeader(tag: 0x5A, frame: 78), lane: glyph, data: data))
            XCTAssertNil(PetalKana.kanaPacket(header, lane: try XCTUnwrap(PetalKanaLane(band: 1 - band, glyph: true)), data: data))
            let polarityData = try PetalKana.decodeKanaLaneCounted(polarity, words[polarity.rawValue]).data
            XCTAssertEqual(try XCTUnwrap(PetalKana.kanaPacket(header, lane: polarity, data: polarityData)).atoms, [atoms[polarity.rawValue]])
        }
        // pilots keep their symbols; the data tiles beyond the polarity codeword are light
        for (index, tile) in PetalLayout.kanaTiles.enumerated() {
            guard let pilot = tile.pilot else { continue }
            XCTAssertEqual(Int(cells.kanaGlyphs[index]), PetalLayout.kanaPilotSymbols[pilot].glyph)
            XCTAssertEqual(cells.kanaLight[index], PetalLayout.kanaPilotSymbols[pilot].light)
        }
        for band in 0..<PetalLayout.kanaBands {
            let data = PetalLayout.kanaDataTiles(band)
            XCTAssertTrue(cells.kanaLight[data[296]] && cells.kanaLight[data[297]])
            let masks = PetalKana.neighbourMasks(band: band, signs: cells.kanaPolarityWord(band: band))
            let pitch = PetalLayout.kanaPitch
            for (i, tile) in data.enumerated() {
                let centre = PetalLayout.kanaTiles[tile].center
                var expected: UInt8 = 0
                for (dx, dy, bit) in [(-pitch, 0.0, 1), (pitch, 0.0, 2), (0.0, -pitch, 4), (0.0, pitch, 8)] {
                    if let hit = PetalLayout.kanaTileAt(x: centre.x + dx, y: centre.y + dy), cells.kanaLight[hit.tile] {
                        expected |= UInt8(bit)
                    }
                }
                XCTAssertEqual(masks[i], expected)
            }
        }
        // malformed words are refused
        XCTAssertThrowsError(try cells.setKana(Array(words.prefix(3))))
        XCTAssertThrowsError(try cells.setKana([words[1], words[0], words[2], words[3]]))
        XCTAssertThrowsError(try PetalKana.kanaData(header, lane: .p0, atoms: [1, 2, 3]))
        XCTAssertThrowsError(try PetalKana.encodeKanaLane(.k0, data: [UInt8](repeating: 0, count: 20)))
        XCTAssertThrowsError(try PetalKana.decodeKanaLaneCounted(.k0, [UInt8](repeating: 0, count: 37)))
    }

    func testTemplatesAreUnitAndTellGlyphsApart() {
        let side = PetalKana.grid
        for blur in PetalKana.blurs.indices {
            for glyph in 0..<PetalGlyphs.glyphCount {
                for light in [true, false] {
                    var norm = 0.0
                    for p in 0..<(side * side) {
                        let value = PetalKana.templateProbe(blur: blur, glyph: glyph, light: light, i: p % side, j: p / side)
                        norm += value * value
                    }
                    XCTAssertEqual(norm, 1.0, accuracy: 1e-9, "blur \(blur) glyph \(glyph) light \(light)")
                    let cropped = light ? PetalKana.Tables.innerLight : PetalKana.Tables.innerDark
                    let start = (blur * PetalGlyphs.glyphCount + glyph) * 64
                    let tile = cropped[start..<(start + 64)]
                    XCTAssertEqual(tile.reduce(0, +), 0, accuracy: 1e-12)
                    XCTAssertEqual(tile.reduce(0) { $0 + $1 * $1 }, 1, accuracy: 1e-12)
                }
            }
        }
        // at the sharpest blur no two light templates correlate above 0.8
        for a in 0..<PetalGlyphs.glyphCount {
            for b in (a + 1)..<PetalGlyphs.glyphCount {
                var dot = 0.0
                for p in 0..<(side * side) {
                    dot += PetalKana.templateProbe(blur: 0, glyph: a, light: true, i: p % side, j: p / side)
                        * PetalKana.templateProbe(blur: 0, glyph: b, light: true, i: p % side, j: p / side)
                }
                XCTAssertLessThan(dot, 0.8, "glyphs \(a) and \(b)")
            }
        }
        // the coarse templates are unit too
        let coarse = PetalKana.coarseGrid
        for glyph in 0..<PetalGlyphs.glyphCount {
            for light in [true, false] {
                var norm = 0.0
                for p in 0..<(coarse * coarse) {
                    let value = PetalKana.coarseTemplateProbe(glyph: glyph, light: light, i: p % coarse, j: p / coarse)
                    norm += value * value
                }
                XCTAssertEqual(norm, 1.0, accuracy: 1e-9, "coarse glyph \(glyph) light \(light)")
            }
        }
        XCTAssertEqual(PetalKana.templateProbe(blur: 5, glyph: 0, light: true, i: 0, j: 0), 0)
        XCTAssertEqual(PetalKana.coarseTemplateProbe(glyph: 0, light: true, i: 6, j: 0), 0)
    }

    func testTheCardHolds306TilesPerBandAndEightPilotsEach() throws {
        XCTAssertEqual(PetalLayout.kanaBandHeight, 322)
        XCTAssertEqual(PetalLayout.cardHeight, 1668)
        let tiles = PetalLayout.kanaTiles
        for band in 0..<PetalLayout.kanaBands {
            let inBand = tiles.filter { $0.band == band }
            XCTAssertEqual(inBand.count, 306, "band \(band)")
            XCTAssertEqual(inBand.filter { $0.pilot != nil }.count, PetalLayout.kanaPilots)
            XCTAssertEqual(PetalLayout.kanaDataTiles(band).count, 306 - PetalLayout.kanaPilots)
            for (pilot, tile) in PetalLayout.kanaPilotTiles(band).enumerated() {
                XCTAssertEqual(tiles[tile].pilot, pilot)
            }
        }
        XCTAssertTrue(PetalLayout.kanaDataTiles(2).isEmpty)
        // the bands mirror each other about the square's middle
        for tile in tiles where tile.band == 0 {
            let mirror = try XCTUnwrap(
                tiles.first { $0.band == 1 && $0.column == tile.column && $0.row == PetalLayout.kanaRows - 1 - tile.row },
                "mirrored tile"
            )
            XCTAssertEqual(mirror.y + PetalLayout.kanaTile - PetalLayout.canvas + tile.y, 0, accuracy: 1e-9)
            XCTAssertEqual(mirror.pilot, tile.pilot)
        }
        // every tile centre maps back to its tile, and the square holds none
        for (index, tile) in tiles.enumerated() {
            XCTAssertEqual(PetalLayout.kanaTileAt(x: tile.center.x, y: tile.center.y)?.tile, index)
        }
        XCTAssertNil(PetalLayout.kanaTileAt(x: 512, y: 512))
        // tile centres keep their distance from the finders
        for tile in tiles {
            for finder in PetalLayout.finderCenters {
                let dx = tile.center.x - finder.x
                let dy = tile.center.y - finder.y
                XCTAssertGreaterThanOrEqual((dx * dx + dy * dy).squareRoot(), PetalLayout.kanaFinderClearance)
            }
        }
    }

    func testEveryGlyphHasInkInsideTheDesignGridAndStaysDistinct() {
        func coverage(_ glyph: Int) -> [Double] {
            let cell = PetalGlyphs.glyphGrid / 8.0
            return (0..<64).map { i in
                let u = Double(i % 8)
                let v = Double(i / 8)
                var inked = 0
                for sy in 0..<8 {
                    for sx in 0..<8 {
                        let x = (u + (Double(sx) + 0.5) / 8.0) * cell
                        let y = (v + (Double(sy) + 0.5) / 8.0) * cell
                        if PetalGlyphs.isInked(glyph, x: x, y: y) { inked += 1 }
                    }
                }
                return Double(inked) / 64.0
            }
        }
        for glyph in 0..<PetalGlyphs.glyphCount {
            XCTAssertGreaterThan(coverage(glyph).reduce(0, +), 6.0, "glyph \(glyph)")
            for stroke in PetalGlyphs.strokes(glyph) {
                for point in stroke {
                    XCTAssertTrue((2.0...30.0).contains(point.x) && (2.0...30.0).contains(point.y))
                }
            }
        }
        func feature(_ glyph: Int) -> [Double] {
            let values = coverage(glyph)
            let mean = values.reduce(0, +) / Double(values.count)
            let centred = values.map { $0 - mean }
            let norm = centred.reduce(0) { $0 + $1 * $1 }.squareRoot()
            return centred.map { $0 / norm }
        }
        for a in 0..<PetalGlyphs.glyphCount {
            for b in (a + 1)..<PetalGlyphs.glyphCount {
                let dot = zip(feature(a), feature(b)).reduce(0) { $0 + $1.0 * $1.1 }
                XCTAssertGreaterThan(1.0 - dot, 0.2, "glyphs \(a) and \(b)")
            }
        }
        XCTAssertEqual(PetalGlyphs.characters.count, PetalGlyphs.glyphCount)
        XCTAssertFalse(PetalGlyphs.isInked(16, x: 16, y: 16))
    }

    func testEveryGlyphStrokeLiesInsideItsRoundedTile() {
        // what lets a native canvas stroke the glyphs without clipping them to the tile
        let inset = (PetalLayout.kanaTile - PetalLayout.kanaGlyphBox) / 2.0
        let scale = PetalGlyphs.glyphGrid / PetalLayout.kanaGlyphBox
        for glyph in 0..<PetalGlyphs.glyphCount {
            for a in 0...270 {
                for b in 0...270 {
                    let u = -1.0 + Double(a) * 0.1
                    let v = -1.0 + Double(b) * 0.1
                    if PetalGlyphs.isInked(glyph, x: (u - inset) * scale, y: (v - inset) * scale) {
                        XCTAssertTrue(PetalLayout.kanaInside(u: u, v: v), "glyph \(glyph) inked outside its tile at (\(u), \(v))")
                    }
                }
            }
        }
    }

    func testSharedPilotSamplesPreserveTheIndependentBlurFits() throws {
        // The two bands select different blurs. Check the original independent searches'
        // confidence values at opposite edges, then switch back on the reused reader.
        let encoder = try PetalStreamEncoder(payload: Support.payload(3_000, seed: 3), kind: 2)
        let image = try Support.renderCard(encoder, frame: 3, size: 448, supersample: 2)
        let frame = try PetalDecoder.decode(image)
        for band in [0, 1, 0] {
            let reading = try XCTUnwrap(PetalKana.observeBand(image, frame: frame, band: band))
            XCTAssertEqual(reading.blur, band == 0 ? 1.0 : 1.6)
            XCTAssertEqual(reading.pilots, band == 0 ? 8 : 7)
            XCTAssertEqual(reading.tiles.count, PetalKana.dataTiles)
            let first = try XCTUnwrap(reading.tiles[0])
            let last = try XCTUnwrap(reading.tiles[PetalKana.dataTiles - 1])
            XCTAssertEqual(first.lightMargin, band == 0 ? 0.8342696396711171 : 2.060917520858152, accuracy: 1e-12)
            XCTAssertEqual(last.glyphLead, band == 0 ? 0.2829870531766412 : 0.30403336295517747, accuracy: 1e-12)
        }
    }

    func testCompactReadUsesDistortedGlyphSizeAndKeepsBothEndpoints() {
        func eligible(_ pixels: Double, distortion: Double = 0) -> Bool {
            let shift = pixels * PetalLayout.center
            let transform = PetalHomography(0, -pixels, shift, pixels, 0, -shift, 0, 0, PetalLayout.kanaGlyphBox)
            return PetalKana.canReadCompact(PetalPose(
                homography: transform, distortion: distortion, center: PetalPoint(x: 0, y: 0), scale2: 9
            ))
        }
        XCTAssertFalse(eligible(4.99))
        XCTAssertTrue(eligible(5))
        XCTAssertTrue(eligible(7.5))
        XCTAssertFalse(eligible(7.51))
        XCTAssertFalse(eligible(6, distortion: 0.3))
    }

    func testCompactScoresUseTheNeighbourMaskEvenAtZeroContrast() {
        let taps = [UInt8](repeating: 127, count: 36)
        let dark = PetalKana.compactGlyph(taps, offset: 0, pedestal: 127, light: false, mask: 10)
        XCTAssertEqual(dark.0, 8)
        XCTAssertEqual(dark.1, 114.0 * 114 / (114 * 114 + 65536))
        let light = PetalKana.compactGlyph(taps, offset: 0, pedestal: 127, light: true, mask: 15)
        XCTAssertEqual(light.0, 6)
        XCTAssertEqual(light.1, 81.0 / (81 + 65536))
    }

    func testCompactReadRecoversBothBandsFromBlurred320PixelCardAt480p() throws {
        // 60% fill at 259°, sigma 1.6 px. The pilot search alone reads only the polarity lanes.
        let pixels = try Data(contentsOf: Support.fixtureURL("narrow_320_480p.y"))
        let image = try PetalLuma(width: 640, height: 480, pixels: Array(pixels))
        let frame = try PetalDecoder.decode(image)
        let payload = (0..<900).map { UInt8(truncatingIfNeeded: (UInt32($0) &* 2_654_435_761) >> 11) }
        let stream = try PetalStreamEncoder(payload: payload, kind: 2)
        let header = PetalLaneHeader(tag: stream.meta.tag, frame: 41_881)
        let truth = stream.laneData(frame: header.frame)
        let next = PetalLaneHeader(tag: header.tag, frame: header.frame &+ 1)
        let lanes = PetalKana.readKana(image, frame: frame, header: next)
        for lane in PetalKanaLane.allCases {
            let result = try XCTUnwrap(lanes[lane.rawValue])
            XCTAssertEqual(result.header, header)
            XCTAssertEqual(result.result.data, truth.kana(lane))
            XCTAssertEqual(result.result.corrected, [0, 10, 0, 8][lane.rawValue])
            XCTAssertEqual(result.result.erasures, lane.isGlyph ? 7 : 0)
        }
        let skipped = PetalKana.readKana(image, frame: frame, header: header, skip: [true, false])
        XCTAssertNil(skipped[0])
        XCTAssertNil(skipped[1])
        XCTAssertEqual(skipped[3]?.result.data, truth.kana(.k1))
        let wrong = PetalLaneHeader(tag: header.tag ^ 1, frame: header.frame)
        XCTAssertTrue(PetalKana.readKana(image, frame: frame, header: wrong).allSatisfy { $0 == nil })
    }

    func testCompactRetryRecoversBothLegacyBandsWithoutReusingPredictions() throws {
        // At 60% fill the uncorrected guesses recover only P0 and P1 on this 480p capture.
        let pixels = try Data(contentsOf: Support.fixtureURL("narrow_320_legacy.y"))
        let image = try PetalLuma(width: 640, height: 480, pixels: Array(pixels))
        let frame = try PetalDecoder.decode(image)
        let stream = try PetalStreamEncoder(payload: Support.payload(15_411, seed: 20_261_215), kind: 2)
        let header = PetalLaneHeader(tag: stream.meta.tag, frame: 36_937)
        let truth = stream.laneData(frame: header.frame)
        let adjacent = PetalLaneHeader(tag: header.tag, frame: header.frame &- 1)
        let lanes = PetalKana.readKana(image, frame: frame, header: adjacent)
        for lane in PetalKanaLane.allCases {
            let result = try XCTUnwrap(lanes[lane.rawValue])
            XCTAssertEqual(result.header, header)
            XCTAssertEqual(result.result.data, truth.kana(lane))
            XCTAssertEqual(result.result.corrected, [0, 19, 0, 18][lane.rawValue])
            XCTAssertEqual(result.result.erasures, lane.isGlyph ? 7 : 0)
        }
        let wrong = PetalLaneHeader(tag: header.tag, frame: header.frame &+ 2)
        XCTAssertTrue(PetalKana.readKana(image, frame: frame, header: wrong).allSatisfy { $0 == nil })
        let first = PetalKana.readKana(image, frame: frame, header: header, skip: [false, true])
        XCTAssertEqual(first[1]?.result.data, truth.kana(.k0))
        XCTAssertNil(first[2])
        XCTAssertNil(first[3])

        // Dimming the same plane makes K0 require the optical correction.
        let dim = try PetalLuma(width: 640, height: 480, pixels: pixels.map { UInt8(9 * Int($0) / 10) })
        let dimFrame = try PetalDecoder.decode(dim)
        let recovered = PetalKana.readKana(dim, frame: dimFrame, header: adjacent)
        for lane in PetalKanaLane.allCases {
            let result = try XCTUnwrap(recovered[lane.rawValue])
            XCTAssertEqual(result.header, header)
            XCTAssertEqual(result.result.data, truth.kana(lane))
            XCTAssertEqual(result.result.corrected, [0, 24, 0, 19][lane.rawValue])
            XCTAssertEqual(result.result.erasures, [0, 15, 0, 7][lane.rawValue])
        }
    }

    func testStrongBlurRetryReadsBothSmallGlyphBandsUnderPolarityFrame() throws {
        let entries = try Support.objects(XCTUnwrap(Support.capturesFixture), "captures")
        let capture = try XCTUnwrap(entries.first { $0["name"] as? String == "small-480p" })
        let image = try Support.luma(of: capture)
        let frame = try PetalDecoder.decode(image)
        let header = try XCTUnwrap(frame.atomPackets.first).header
        let expected = try XCTUnwrap(capture["kana_data"] as? [String]).map(Support.hex)
        // Both full-tile attempts fail here. Let the polarity word identify the previous card.
        let next = PetalLaneHeader(tag: header.tag, frame: header.frame &+ 1)
        let lanes = PetalKana.readKana(image, frame: frame, header: next)
        for lane in [PetalKanaLane.k0, .k1] {
            XCTAssertEqual(PetalKana.observeBand(image, frame: frame, band: lane.band)?.blur, 4.8)
            let result = try XCTUnwrap(lanes[lane.rawValue])
            XCTAssertEqual(result.header, header)
            XCTAssertEqual(result.result.data, expected[lane.rawValue])
            XCTAssertEqual(result.result.corrected, lane == .k0 ? 7 : 9)
            XCTAssertEqual(result.result.erasures, 7)
        }
        let wrong = PetalLaneHeader(tag: header.tag ^ 1, frame: header.frame)
        XCTAssertTrue(PetalKana.readKana(image, frame: frame, header: wrong).allSatisfy { $0 == nil })
    }

    func testAClearCardReadsEveryKanaLane() throws {
        let encoder = try PetalStreamEncoder(payload: Support.payload(3_000, seed: 3), kind: 2)
        let image = try Support.renderCard(encoder, frame: 3, size: 640, supersample: 2)
        let decoded = try PetalDecoder.decode(image)
        XCTAssertEqual(decoded.laneLetters, "D0123")
        let header = PetalLaneHeader(tag: encoder.meta.tag, frame: 3)
        let truth = encoder.laneData(frame: 3)
        let results = PetalKana.readKana(image, frame: decoded, header: header)
        XCTAssertEqual(results.count, 4)
        for lane in PetalKanaLane.allCases {
            let result = try XCTUnwrap(results[lane.rawValue], lane.name)
            XCTAssertEqual(result.header, header)
            XCTAssertEqual(result.result.data, truth.kana(lane), lane.name)
            XCTAssertEqual(result.result.corrected, 0, lane.name)
        }
        // a skipped band is not read
        let skipped = PetalKana.readKana(image, frame: decoded, header: header, skip: [true, false])
        XCTAssertNil(skipped[0])
        XCTAssertNil(skipped[1])
        XCTAssertNotNil(skipped[2])
        // the check also matches the frame before the header's
        let previous = PetalLaneHeader(tag: encoder.meta.tag, frame: 4)
        XCTAssertEqual(PetalKana.readKana(image, frame: decoded, header: previous)[1]?.header, header)
        // every data tile reads its symbol
        let cells = encoder.cells(frame: 3)
        for band in 0..<PetalLayout.kanaBands {
            let reading = try XCTUnwrap(PetalKana.observeBand(image, frame: decoded, band: band))
            XCTAssertEqual(reading.pilots, PetalLayout.kanaPilots)
            XCTAssertTrue(PetalKana.blurs.contains(reading.blur))
            XCTAssertEqual(reading.tiles.count, PetalKana.dataTiles)
            for tile in reading.tiles {
                let tile = try XCTUnwrap(tile)
                XCTAssertEqual(tile.glyph, Int(cells.kanaGlyphs[tile.tile]), "tile \(tile.tile)")
                XCTAssertEqual(tile.light, cells.kanaLight[tile.tile], "tile \(tile.tile)")
            }
        }
        XCTAssertNil(PetalKana.observeBand(image, frame: decoded, band: 2))
        // a bare square shows no band
        let square = try Support.render(encoder, frame: 3, size: 512, supersample: 2)
        let squareFrame = try PetalDecoder.decode(square)
        XCTAssertTrue(PetalKana.readKana(square, frame: squareFrame, header: header).allSatisfy { $0 == nil })
    }
}
