import XCTest
@testable import IrohaSwift

/// Ports of the `image`, `geometry`, `locate` and `render` unit tests of
/// `crates/iroha_petal`, plus draw-list checks.
final class PetalImageTests: XCTestCase {
    // MARK: - Luma

    func testBilinearSamplingInterpolatesBetweenPixelCentres() throws {
        let image = try PetalLuma(width: 2, height: 1, pixels: [0, 100])
        XCTAssertEqual(image.sample(x: 0.5, y: 0.5), 0, accuracy: 1e-9)
        XCTAssertEqual(image.sample(x: 1.5, y: 0.5), 100, accuracy: 1e-9)
        XCTAssertEqual(image.sample(x: 1.0, y: 0.5), 50, accuracy: 1e-9)
        XCTAssertEqual(image.sample(x: -5.0, y: 9.0), 0, accuracy: 1e-9)
        XCTAssertTrue(image.sample(x: .nan, y: 0.5).isNaN, "NaN propagates like the reference")
        XCTAssertEqual(try PetalLuma(width: 0, height: 0).sample(x: 1, y: 1), 0)
    }

    func testStridedPlanesDropThePadding() throws {
        let plane: [UInt8] = [1, 2, 9, 9, 3, 4, 9, 9]
        let image = try PetalLuma(width: 2, height: 2, bytesPerRow: 4, plane: plane)
        XCTAssertEqual(image.pixels, [1, 2, 3, 4])
        XCTAssertThrowsError(try PetalLuma(width: 2, height: 2, bytesPerRow: 1, plane: plane))
        XCTAssertThrowsError(try PetalLuma(width: 2, height: 3, bytesPerRow: 4, plane: plane))
        // the last row needs only `width` bytes
        XCTAssertEqual(try PetalLuma(width: 2, height: 2, bytesPerRow: 4, plane: Array(plane[..<6])).pixels, [1, 2, 3, 4])
    }

    func testLumaRejectsInconsistentDimensions() {
        XCTAssertThrowsError(try PetalLuma(width: 100, height: 100, pixels: [0, 0, 0, 0, 0])) {
            XCTAssertEqual($0 as? PetalImageError, .invalidDimensions)
        }
        XCTAssertThrowsError(try PetalLuma(width: -1, height: 4))
        XCTAssertThrowsError(try PetalLuma(width: Int.max, height: 2))
        XCTAssertNil(try PetalLuma(width: 2, height: 2).pixel(x: 2, y: 0))
    }

    func testRGBLumaUsesRec601Weights() {
        let rgb = PetalRGBImage(width: 3, height: 1, pixels: [255, 0, 0, 0, 255, 0, 0, 0, 255])
        XCTAssertEqual(rgb.luma().pixels, [76, 150, 29])
    }

    // MARK: - Homography and pose

    func testFourPointsAreMappedExactly() throws {
        let source = [PetalPoint(x: 0, y: 0), PetalPoint(x: 1024, y: 0), PetalPoint(x: 1024, y: 1024), PetalPoint(x: 0, y: 1024)]
        let destination = [PetalPoint(x: 103.5, y: 40.25), PetalPoint(x: 590, y: 70), PetalPoint(x: 560, y: 420), PetalPoint(x: 80, y: 380)]
        let h = try XCTUnwrap(PetalHomography.fit(from: source, to: destination))
        for (s, d) in zip(source, destination) {
            let mapped = h.apply(s)
            XCTAssertEqual(mapped.x, d.x, accuracy: 1e-7)
            XCTAssertEqual(mapped.y, d.y, accuracy: 1e-7)
        }
    }

    func testInverseRoundtripsAndLeastSquaresAveragesNoise() throws {
        let truth = try PetalHomography(elements: [0.4, -0.1, 130.0, 0.12, 0.38, 60.0, 1e-4, -2e-5, 1.0])
        let source = (0..<30).map { PetalPoint(x: 50 + 31 * Double($0 % 6), y: 90 + 47 * Double($0 / 6)) }
        let destination = source.enumerated().map { index, point -> PetalPoint in
            let mapped = truth.apply(point)
            let jitter = index % 2 == 0 ? 0.05 : -0.05
            return PetalPoint(x: mapped.x + jitter, y: mapped.y - jitter)
        }
        let fit = try XCTUnwrap(PetalHomography.fit(from: source, to: destination))
        for point in source {
            let a = truth.apply(point)
            let b = fit.apply(point)
            XCTAssertEqual(a.x, b.x, accuracy: 0.1)
            XCTAssertEqual(a.y, b.y, accuracy: 0.1)
        }
        let inverse = try XCTUnwrap(truth.inverse())
        let back = inverse.apply(truth.apply(PetalPoint(x: 300, y: 200)))
        XCTAssertEqual(back.x, 300, accuracy: 1e-6)
        XCTAssertEqual(back.y, 200, accuracy: 1e-6)
        XCTAssertEqual(PetalHomography.identity.compose(truth), truth)
        XCTAssertEqual(truth.elements.count, 9)
    }

    func testDegenerateHomographyInputsAreRejected() {
        let p = [PetalPoint](repeating: PetalPoint(x: 1, y: 1), count: 4)
        XCTAssertNil(PetalHomography.fit(from: p, to: p))
        XCTAssertNil(PetalHomography.fit(from: Array(p[..<3]), to: Array(p[..<3])))
        XCTAssertNil(try PetalHomography(elements: [0, 0, 0, 0, 0, 0, 0, 0, 0]).inverse())
        XCTAssertThrowsError(try PetalHomography(elements: [1, 2, 3]))
    }

    func testAFittedPoseTakesItsSourcePointsOntoDistortedImagePoints() throws {
        let source = [PetalPoint(x: 72, y: 72), PetalPoint(x: 952, y: 72), PetalPoint(x: 952, y: 952), PetalPoint(x: 72, y: 952)]
        let destination = [PetalPoint(x: 380, y: 90), PetalPoint(x: 900, y: 110), PetalPoint(x: 880, y: 640), PetalPoint(x: 360, y: 620)]
        for distortion in [0.0, -0.08, 0.03] {
            let pose = try XCTUnwrap(PetalPose.fit(from: source, to: destination, distortion: distortion, width: 1280, height: 720))
            XCTAssertEqual(pose.distortion, distortion)
            for (s, d) in zip(source, destination) {
                let mapped = pose.apply(s)
                XCTAssertEqual(mapped.x, d.x, accuracy: 1e-3, "\(distortion)")
                XCTAssertEqual(mapped.y, d.y, accuracy: 1e-3, "\(distortion)")
            }
        }
        // barrel distortion pulls a mid-edge point toward the image centre
        let plain = try XCTUnwrap(PetalPose.fit(from: source, to: destination, distortion: 0, width: 1280, height: 720))
        let barrel = try XCTUnwrap(PetalPose.fit(from: source, to: destination, distortion: -0.08, width: 1280, height: 720))
        let edge = PetalPoint(x: 512, y: 72)
        XCTAssertLessThan(abs(plain.apply(edge).x - barrel.apply(edge).x), 5)
        XCTAssertEqual(plain.center, PetalPoint(x: 640, y: 360))
        XCTAssertEqual(plain.scale2, 1024 * 1024)
        XCTAssertEqual(PetalPose.plain(.identity).apply(PetalPoint(x: 3, y: 4)), PetalPoint(x: 3, y: 4))
        XCTAssertNil(PetalPose.fit(from: Array(source.prefix(3)), to: Array(destination.prefix(3)), distortion: 0, width: 10, height: 10))
    }

    // MARK: - Locator

    private func cleanFrameLuma(size: Int) throws -> PetalLuma {
        let encoder = try PetalStreamEncoder(payload: [UInt8](repeating: 9, count: 200), kind: 1)
        return try PetalTestSupport.render(encoder, frame: 1, size: size, supersample: 2)
    }

    func testFindsTheFourCornerBlossomsInACleanRender() throws {
        let quad = try XCTUnwrap(PetalLocator.locate(cleanFrameLuma(size: 512)))
        let expected = [(36.0, 36.0), (476.0, 36.0), (476.0, 476.0), (36.0, 476.0)]
        XCTAssertEqual(quad.count, 4)
        for (finder, (ex, ey)) in zip(quad, expected) {
            XCTAssertEqual(finder.x, ex, accuracy: 1.5, "\(finder)")
            XCTAssertEqual(finder.y, ey, accuracy: 1.5, "\(finder)")
            XCTAssertEqual(finder.size, 60, accuracy: 6, "size \(finder.size)")
        }
    }

    func testComponentsAreLabelledWithCorrectGeometry() {
        var mask = [Bool](repeating: false, count: 64)
        for y in 1..<4 {
            for x in 2..<6 { mask[y * 8 + x] = true }
        }
        mask[6 * 8 + 6] = true
        let components = PetalLocator.labelComponents(mask, width: 8, height: 8)
        XCTAssertEqual(components.count, 2)
        let big = components[0]
        XCTAssertEqual(big.area, 12)
        XCTAssertEqual([big.minX, big.maxX, big.minY, big.maxY], [2, 5, 1, 3])
        XCTAssertEqual(big.centroid.x, 4.0, accuracy: 1e-9)
        XCTAssertEqual(big.centroid.y, 2.5, accuracy: 1e-9)
        XCTAssertEqual(components[1].area, 1)
        XCTAssertEqual(PetalLocator.labelComponents(mask, width: 7, height: 8), [], "size mismatch")
    }

    func testLabellingMergesUShapedComponents() {
        // A "U": the two arms get different provisional labels and merge at the bottom.
        let rows = [
            "#...#",
            "#...#",
            "#####",
        ]
        let mask = rows.flatMap { $0.map { $0 == "#" } }
        let components = PetalLocator.labelComponents(mask, width: 5, height: 3)
        XCTAssertEqual(components.count, 1)
        XCTAssertEqual(components[0].area, 9)
    }

    func testOrderingIsClockwiseFromTheTopLeft() throws {
        func f(_ x: Double, _ y: Double) -> PetalFinder { PetalFinder(x: x, y: y, size: 10) }
        let quad = try XCTUnwrap(PetalLocator.orderClockwise([f(90, 90), f(10, 12), f(88, 8), f(12, 92)]))
        XCTAssertEqual(quad[0], f(10, 12))
        XCTAssertEqual(quad[1], f(88, 8))
        XCTAssertEqual(quad[2], f(90, 90))
        XCTAssertEqual(quad[3], f(12, 92))
        XCTAssertNil(PetalLocator.orderClockwise([f(0, 0), f(1, 1), f(2, 2), f(3, 3)]), "collinear")
    }

    func testTheLargestCandidatesWinWhenClutterPrecedesThem() throws {
        // twelve small decoys discovered before the four real finders
        var candidates = (0..<12).map { PetalFinder(x: 10 + 7 * Double($0), y: 5, size: 18) }
        candidates += [
            PetalFinder(x: 100, y: 100, size: 60),
            PetalFinder(x: 700, y: 110, size: 62),
            PetalFinder(x: 690, y: 520, size: 58),
            PetalFinder(x: 95, y: 510, size: 61),
        ]
        let quad = try XCTUnwrap(PetalLocator.selectQuad(candidates), "real finders found")
        XCTAssertEqual(quad.map { Int($0.x) }.sorted(), [95, 100, 690, 700])
        // the same holds without the size-class prefilter: decoys of finder size
        // discovered first must not push the real corners out of the ten combined
        var crowd = (0..<12).map { PetalFinder(x: 300 + 9 * Double($0), y: 300, size: 50) }
        crowd += [
            PetalFinder(x: 100, y: 100, size: 60),
            PetalFinder(x: 700, y: 110, size: 62),
            PetalFinder(x: 690, y: 520, size: 58),
            PetalFinder(x: 95, y: 510, size: 61),
        ]
        let crowded = try XCTUnwrap(PetalLocator.selectQuad(crowd))
        XCTAssertEqual(crowded.map { Int($0.x) }.sorted(), [95, 100, 690, 700])
    }

    func testThreeFindersFormingACornerInferTheFourth() throws {
        func blob(_ x: Double, _ y: Double) -> PetalFinder { PetalFinder(x: x, y: y, size: 60) }
        // top-left, top-right and bottom-left of a slightly rotated square, plus clutter
        var finders = [blob(100, 110), blob(540, 90), blob(120, 550)]
        finders += (0..<5).map { PetalFinder(x: 300 + 10 * Double($0), y: 300, size: 14) }
        let triple = try XCTUnwrap(PetalLocator.selectTriple(finders), "a corner of three")
        let fourth = triple.quad[triple.inferred]
        XCTAssertEqual(fourth.x, 560, accuracy: 1e-9)
        XCTAssertEqual(fourth.y, 530, accuracy: 1e-9)
        XCTAssertEqual(triple.inferred, 2, "the inferred corner is bottom-right in clockwise order")
        // three blossoms in a row are no corner
        XCTAssertNil(PetalLocator.selectTriple([blob(0, 0), blob(440, 0), blob(880, 0)]))
        XCTAssertNil(PetalLocator.selectTriple([blob(0, 0), blob(440, 0)]), "two blossoms are no corner")
    }

    func testASmallerBlobAtTheInferredCornerCompletesTheQuad() throws {
        // steep tilt: the far finder is under 0.55 of the largest, but it is where the
        // fourth corner belongs
        let finders = [
            PetalFinder(x: 100, y: 100, size: 64),
            PetalFinder(x: 540, y: 100, size: 60),
            PetalFinder(x: 100, y: 540, size: 62),
            PetalFinder(x: 520, y: 515, size: 30),
        ]
        let strong = PetalLocator.strongFinders(finders)
        XCTAssertEqual(strong.count, 3)
        let triple = try XCTUnwrap(PetalLocator.selectTriple(strong), "triple")
        let full = try XCTUnwrap(
            PetalLocator.completeTriple(finders, quad: triple.quad, missing: triple.inferred),
            "completed"
        )
        XCTAssertTrue(full.contains { abs($0.x - 520) < 1e-9 && abs($0.y - 515) < 1e-9 })
        // nothing near the parallelogram point: no completion
        XCTAssertNil(PetalLocator.completeTriple(strong, quad: triple.quad, missing: triple.inferred))
    }

    func testAHiddenBlossomYieldsAnInferredCandidate() throws {
        let clean = try cleanFrameLuma(size: 512)
        // paint over the bottom-left blossom (centre 36, 476 at this size)
        var pixels = clean.pixels
        for y in 420..<512 {
            for x in 0..<92 { pixels[y * 512 + x] = 0 }
        }
        let candidates = PetalLocator.locateCandidates(try PetalLuma(width: 512, height: 512, pixels: pixels))
        let inferred = try XCTUnwrap(candidates.first { $0.inferred != nil }, "an inferred candidate")
        let corner = inferred.corners[inferred.inferred ?? 0]
        XCTAssertEqual(corner.x, 36, accuracy: 4, "\(corner)")
        XCTAssertEqual(corner.y, 476, accuracy: 4, "\(corner)")
        // the lazy sequence yields the same sets in the same order
        let lazy = Array(PetalLocator.candidates(try PetalLuma(width: 512, height: 512, pixels: pixels)))
        XCTAssertEqual(lazy, candidates)
        // a clean frame: the first candidate is the seen quad that `locate` returns
        XCTAssertEqual(PetalLocator.candidates(clean).first { _ in true }?.corners, PetalLocator.locate(clean))
    }

    func testFollowingFindsAMovedBlossomAndRefusesALostOne() throws {
        let luma = try cleanFrameLuma(size: 512)
        let expected = PetalFinder(x: 48, y: 27, size: 60)
        let found = try XCTUnwrap(PetalLocator.follow(luma, expected: expected), "followed")
        XCTAssertEqual(found.x, 36, accuracy: 1.5, "\(found)")
        XCTAssertEqual(found.y, 36, accuracy: 1.5, "\(found)")
        XCTAssertEqual(found.size, 60)
        // nothing bright in the canvas corner gap between a blossom and the rings
        XCTAssertNil(PetalLocator.follow(luma, expected: PetalFinder(x: 100, y: 15, size: 30)))
        // degenerate expectations are refused, never crash
        for odd in [
            PetalFinder(x: .nan, y: 36, size: 60),
            PetalFinder(x: 1e300, y: -1e300, size: 60),
            PetalFinder(x: 1e300, y: 36, size: 60),
            PetalFinder(x: -1e300, y: -1e300, size: 60),
            PetalFinder(x: 36, y: .infinity, size: 60),
            PetalFinder(x: 36, y: 36, size: .nan),
            PetalFinder(x: 36, y: 36, size: -5),
            PetalFinder(x: 36, y: 36, size: .infinity),
        ] {
            XCTAssertNil(PetalLocator.follow(luma, expected: odd), "\(odd)")
        }
        // a huge disc just covers the whole image
        _ = PetalLocator.follow(luma, expected: PetalFinder(x: 36, y: 36, size: 1e300))
    }

    func testABlankImageHasNoFinders() throws {
        XCTAssertNil(PetalLocator.locate(try PetalLuma(width: 200, height: 200)))
        XCTAssertEqual(PetalLocator.adaptiveBinarize(try PetalLuma(width: 0, height: 0), sensitivity: 0.12), [])
    }

    func testRefineCenterKeepsDegenerateFinders() throws {
        let image = try PetalLuma(width: 64, height: 64)
        let odd = PetalFinder(x: .nan, y: 3, size: .infinity)
        XCTAssertTrue(PetalLocator.refineCenter(image, finder: odd).x.isNaN)
        let outside = PetalFinder(x: 1_000, y: -1_000, size: 20)
        XCTAssertEqual(PetalLocator.refineCenter(image, finder: outside), outside)
        let far = PetalFinder(x: 9e18, y: -9e18, size: 1e18)
        XCTAssertEqual(PetalLocator.refineCenter(image, finder: far), far)
    }

    // MARK: - Software renderer

    /// The cells of the reference's render tests.
    private func cells(_ seed: UInt8) throws -> PetalFrameCells {
        let d = (0..<19).map { (UInt8($0) &* 13) ^ seed }
        let fields = try (0..<PetalLayout.sectors).map { sector -> [UInt8] in
            let data = (0..<83).map { ((UInt8($0) &* 17) &+ UInt8(sector)) ^ seed }
            return try PetalLane.field(sector).encode(data)
        }
        return try PetalFrameCells(d: PetalLane.d.encode(d), fields: fields)
    }

    func testFindersAreSolidBlossomsAndCornersAreOtherwiseBlack() throws {
        let image = try PetalRenderer.renderSquare(cells(1), options: PetalRenderOptions(size: 256, supersample: 2))
        func at(_ x: Int, _ y: Int) -> UInt8 { image.pixels[(y * 256 + x) * 3] }
        let scale = 256.0 / 1024.0
        let fx = PetalLayout.finderCenters[0].x * scale
        let fy = PetalLayout.finderCenters[0].y * scale
        XCTAssertGreaterThan(at(Int(fx), Int(fy)), 200, "core must be lit")
        XCTAssertGreaterThan(at(Int(fx), Int(fy - 34 * scale)), 200, "upper petal must be lit")
        XCTAssertGreaterThan(at(Int(fx + 20 * scale), Int(fy + 20 * scale)), 200, "blossom body must be lit")
        XCTAssertEqual(at(2, 255), 0)
    }

    func testLitPetalsAreDrawnInTheirColourAndDarkCellsShowTheBackdrop() throws {
        let frame = try cells(2)
        let image = try PetalRenderer.renderSquare(frame, options: PetalRenderOptions(size: 1024, supersample: 1))
        let palette = PetalPalette.standard
        for cell in 0..<PetalLayout.fieldCells {
            let center = PetalLayout.cellCenter(cell)
            let at = (Int(center.y) * 1024 + Int(center.x)) * 3
            let pixel = PetalColor(red: image.pixels[at], green: image.pixels[at + 1], blue: image.pixels[at + 2])
            let expected: PetalColor
            switch (frame.petals[cell], PetalLayout.cellLight(cell)) {
            case (true, true): expected = palette.light
            case (true, false): expected = palette.pink
            case (false, _):
                expected = PetalLayout.inMask(x: center.x.rounded(.down) + 0.5, y: center.y.rounded(.down) + 0.5)
                    ? palette.backdrop
                    : palette.background
            }
            XCTAssertEqual(pixel, expected, "cell \(cell)")
        }
    }

    private let ringColors = [
        PetalPalette.standard.pink, PetalColor(red: 196, green: 195, blue: 236), PetalPalette.standard.ice,
    ]

    private func darkGlyphColor(_ tile: PetalKanaTile) -> PetalColor {
        let i = tile.band == 0 ? 9 - tile.row : tile.row
        return PetalColor(
            red: UInt8((255 * (9 - i) + 136 * i + 4) / 9),
            green: UInt8(168 + 6 * i),
            blue: UInt8((216 * (9 - i) + 255 * i + 4) / 9)
        )
    }

    func testLitDotsAreDrawnAndUnlitSlotsAreBlack() throws {
        let frame = try cells(3)
        let image = try PetalRenderer.renderSquare(frame, options: PetalRenderOptions(size: 1024, supersample: 1))
        var checked = 0
        for (ring, slots) in PetalLayout.ringSlots.enumerated() {
            for slot in 0..<slots {
                let center = PetalLayout.slotCenter(ring: ring, slot: slot)
                let at = (Int(center.y) * 1024 + Int(center.x)) * 3
                let pixel = PetalColor(red: image.pixels[at], green: image.pixels[at + 1], blue: image.pixels[at + 2])
                let lit = frame.dots[PetalLayout.ringOffset(ring) + slot]
                XCTAssertEqual(pixel, lit ? ringColors[ring] : PetalPalette.standard.background, "ring \(ring) slot \(slot)")
                checked += 1
            }
        }
        XCTAssertEqual(checked, PetalLayout.totalSlots)
    }

    func testKatakanaTilesShowTheirPolarityAndGlyph() throws {
        var frame = try cells(4)
        // arbitrary words put every glyph on light and dark data tiles; the pilots keep their symbols
        try frame.setKana(PetalKanaLane.allCases.map { lane in
            (0..<lane.wordLength).map { UInt8(truncatingIfNeeded: $0 &* 0x35 &+ lane.rawValue &* 0x5B) }
        })
        XCTAssertEqual(Set(frame.kanaGlyphs).count, PetalGlyphs.glyphCount)
        XCTAssertTrue(frame.kanaLight.contains(true) && frame.kanaLight.contains(false))
        let image = try PetalRenderer.render(frame, options: PetalRenderOptions(size: 1024, supersample: 1))
        XCTAssertEqual(image.width, 1024)
        XCTAssertEqual(image.height, 1668)
        XCTAssertEqual(PetalRenderer.cardHeightPixels(512), 834)
        let palette = PetalPalette.standard
        let top = PetalLayout.squareTop
        for (index, tile) in PetalLayout.kanaTiles.enumerated() {
            // the pixel centres of the tile's square, against the definition
            let x0 = Int(tile.x.rounded(.up))
            let y0 = Int((tile.y + top).rounded(.up))
            for (dx, dy) in [(3, 3), (12, 12), (8, 17), (20, 6)] {
                let px = x0 + dx
                let py = y0 + dy
                let u = Double(px) + 0.5 - tile.x
                let v = Double(py) + 0.5 - top - tile.y
                let inked = PetalLayout.kanaInked(glyph: Int(frame.kanaGlyphs[index]), u: u, v: v)
                let expected: PetalColor
                switch (inked, frame.kanaLight[index]) {
                case (true, true): expected = palette.ink
                case (false, true): expected = palette.light
                case (true, false): expected = darkGlyphColor(tile)
                case (false, false): expected = palette.background
                }
                let at = (py * 1024 + px) * 3
                let pixel = PetalColor(red: image.pixels[at], green: image.pixels[at + 1], blue: image.pixels[at + 2])
                XCTAssertEqual(pixel, expected, "tile \(index) at (\(dx), \(dy))")
            }
        }
    }

    func testSoftwareRendersAreByteIdenticalToTheReference() throws {
        // CRC-32C of the Rust reference `render` output (the whole card) for frames of a 700-byte
        // stream (turned petals and katakana tiles included)
        let encoder = try PetalStreamEncoder(payload: PetalTestSupport.payload(700, seed: 2), kind: 2)
        for (frame, size, supersample, crc) in [
            (UInt16(0), 512, 2, UInt32(0xA5FC_B896)),
            (1, 256, 1, 0x9147_6180),
            (1, 300, 3, 0xA222_ACF2),
            (1, 320, 2, 0x9842_C877),
            (0, 320, 2, 0x9725_81F8),
            (6, 320, 3, 0x315A_B5E0),
            (0, 438, 2, 0xBB2F_3584),
            (0, 439, 2, 0x38D7_E7DA),
            (6, 777, 4, 0xB717_F523),
        ] {
            let image = try PetalRenderer.render(
                encoder.cells(frame: frame),
                options: PetalRenderOptions(size: size, supersample: supersample)
            )
            XCTAssertEqual(image.height, PetalRenderer.cardHeightPixels(size))
            XCTAssertEqual(IrohaPeerCRC32CV1.checksum(image.pixels), crc, "frame \(frame) at \(size) px, \(supersample)x")
        }
    }

    func testCompactBandsReuseCoverageAcrossSupersamplingAndPaletteChanges() throws {
        let frame = try PetalStreamEncoder(payload: PetalTestSupport.payload(700, seed: 2), kind: 2).cells(frame: 1)
        let one = try PetalRenderer.render(frame, options: PetalRenderOptions(size: 320, supersample: 1))
        let two = try PetalRenderer.render(frame, options: PetalRenderOptions(size: 320, supersample: 2))
        let grey = PetalColor(red: 73, green: 73, blue: 73)
        let palette = PetalPalette(background: grey, light: grey, pink: grey, backdrop: grey, ink: grey, ice: grey)
        let plain = try PetalRenderer.render(frame, options: PetalRenderOptions(size: 320, supersample: 1, palette: palette))
        // The square occupies rows 100.625 to 420.625, including two partial rows.
        for rows in [0..<100, 421..<one.height] {
            let bytes = (rows.lowerBound * 320 * 3)..<(rows.upperBound * 320 * 3)
            XCTAssertTrue(one.pixels[bytes].elementsEqual(two.pixels[bytes]))
            XCTAssertTrue(plain.pixels[bytes].allSatisfy { $0 == 73 })
        }
    }

    func testRenderRejectsInvalidOptions() throws {
        let frame = try cells(4)
        for options in [PetalRenderOptions(size: 0), PetalRenderOptions(size: 64, supersample: 0),
                        PetalRenderOptions(size: 64, supersample: 5)] {
            XCTAssertThrowsError(try PetalRenderer.render(frame, options: options)) {
                XCTAssertEqual($0 as? PetalImageError, .invalidRenderOptions)
            }
        }
    }

    // MARK: - Draw list

    func testDrawListDescribesEveryElementOfTheFrame() throws {
        var frame = try cells(5)
        try frame.setTurns((0..<PetalLayout.sectors).map { sector in
            try PetalTurns.encodeTurnLane(sector: sector, data: (0..<68).map { UInt8($0) ^ UInt8(sector) })
        })
        XCTAssertTrue(frame.turns.contains { $0 != 0 })
        let list = PetalDrawList(cells: frame)
        XCTAssertEqual(list.palette, .standard)
        XCTAssertEqual(list.finders.count, 4)
        for (finder, center) in zip(list.finders, PetalLayout.finderCenters) {
            XCTAssertEqual(finder.core.center, center)
            XCTAssertEqual(finder.core.radius, 12)
            XCTAssertEqual(finder.petals.count, 5)
            XCTAssertEqual(finder.notches.count, 5)
            XCTAssertEqual(finder.stamens.count, 5)
            XCTAssertEqual(finder.stamens[0].center.y, center.y - 26, accuracy: 1e-9)
            XCTAssertEqual(finder.stamens[0].radius, 6)
            // the first petal points straight up and its notch sits at the tip
            XCTAssertEqual(finder.petals[0].center.x, center.x, accuracy: 1e-9)
            XCTAssertEqual(finder.petals[0].center.y, center.y - 34, accuracy: 1e-9)
            XCTAssertEqual(finder.notches[0].center.y, center.y - 60, accuracy: 1e-9)
            XCTAssertEqual(finder.petals[0].radius, 26)
            XCTAssertEqual(finder.notches[0].radius, 6)
        }
        // the faint 天: every `#` lattice cell, clipped to the disc of radius 390
        let marks = PetalLayout.mask.reduce(0) { $0 + $1.filter { $0 == "#" }.count }
        XCTAssertEqual(list.backdrop.count, marks)
        for rect in list.backdrop {
            XCTAssertEqual(rect.width, 33)
            XCTAssertEqual(rect.height, 33)
            XCTAssertTrue(PetalLayout.inMask(x: rect.x + 16.5, y: rect.y + 16.5))
        }
        XCTAssertEqual(PetalDrawList.backdropClip.center, PetalPoint(x: 512, y: 512))
        XCTAssertEqual(PetalDrawList.backdropClip.radius, 390)
        // the lit petals, with their axis (outward angle plus turn) and colour class
        XCTAssertEqual(list.petals.count, frame.petals.filter { $0 }.count)
        XCTAssertEqual(list.petals.map(\.cell), (0..<PetalLayout.fieldCells).filter { frame.petals[$0] })
        for petal in list.petals {
            XCTAssertEqual(petal.center, PetalLayout.cellCenter(petal.cell))
            XCTAssertEqual(petal.angle, PetalLayout.cellAngle(petal.cell) + PetalTurns.turnAngle(frame.turns[petal.cell]))
            XCTAssertEqual(petal.light, PetalLayout.cellLight(petal.cell))
            XCTAssertEqual(petal.color, petal.light ? PetalPalette.standard.light : PetalPalette.standard.pink)
        }
        XCTAssertEqual(PetalDrawList.petalHalfLength, Double(Float(6.0)))
        XCTAssertEqual(PetalDrawList.petalHalfWidth, Double(Float(3.73)))
        XCTAssertEqual(PetalDrawList.petalNotchRadius, Double(Float(1.12)))
        XCTAssertEqual(PetalDrawList.petalNotchDistance, Double(Float(6.24)))
        XCTAssertEqual(list.dots.count, frame.dots.filter { $0 }.count)
        for dot in list.dots {
            let dx = dot.center.x - 512
            let dy = dot.center.y - 512
            let radius = (dx * dx + dy * dy).squareRoot()
            let ring = try XCTUnwrap(PetalLayout.ringRadii.firstIndex { abs($0 - radius) < 1e-9 })
            XCTAssertEqual(dot.color, ringColors[ring])
            XCTAssertEqual(dot.radius, 9)
        }
        // the katakana tiles: every tile in order, with the cells' symbols, as the card shows them
        XCTAssertEqual(PetalDrawList.cardHeight, 1668)
        XCTAssertEqual(PetalDrawList.squareTop, 322)
        XCTAssertEqual(PetalDrawList.kanaStrokeWidth, 6.5 * 23 / 32)
        XCTAssertEqual(list.kanaTiles.count, PetalLayout.kanaTileCount)
        let card = try PetalRenderer.render(frame, options: PetalRenderOptions(size: 1024, supersample: 1))
        let palette = PetalPalette.standard
        for (index, tile) in list.kanaTiles.enumerated() {
            XCTAssertEqual(tile.tile, index)
            XCTAssertEqual(tile.origin, PetalPoint(x: PetalLayout.kanaTiles[index].x, y: PetalLayout.kanaTiles[index].y))
            XCTAssertEqual(tile.glyph, Int(frame.kanaGlyphs[index]))
            XCTAssertEqual(tile.light, frame.kanaLight[index])
            XCTAssertEqual(tile.glyphColor, tile.light ? palette.ink : darkGlyphColor(PetalLayout.kanaTiles[index]))
            // the pixel at the tile centre is the tile's fill or its glyph
            let px = (tile.origin.x + 12.5).rounded(.down)
            let py = (tile.origin.y + 12.5).rounded(.down)
            let inked = PetalLayout.kanaInked(glyph: tile.glyph, u: px + 0.5 - tile.origin.x, v: py + 0.5 - tile.origin.y)
            let expected = inked ? tile.glyphColor : (tile.light ? palette.light : palette.background)
            let at = ((Int(py) + Int(PetalLayout.squareTop)) * 1024 + Int(px)) * 3
            XCTAssertEqual(
                PetalColor(red: card.pixels[at], green: card.pixels[at + 1], blue: card.pixels[at + 2]),
                expected,
                "tile \(index)"
            )
        }
        // glyph strokes in tile-local units, inside the rounded tile
        for glyph in 0..<PetalGlyphs.glyphCount {
            let strokes = PetalDrawList.kanaGlyphStrokes(glyph)
            XCTAssertEqual(strokes.count, PetalGlyphs.strokes(glyph).count)
            for (stroke, design) in zip(strokes, PetalGlyphs.strokes(glyph)) {
                for (point, original) in zip(stroke, design) {
                    XCTAssertEqual(point.x, 1 + original.x * 23 / 32, accuracy: 1e-12)
                    XCTAssertEqual(point.y, 1 + original.y * 23 / 32, accuracy: 1e-12)
                    XCTAssertTrue(PetalLayout.kanaInside(u: point.x, v: point.y))
                }
            }
        }
        XCTAssertTrue(PetalDrawList.kanaGlyphStrokes(16).isEmpty)
    }
}
