import Foundation

/// An 8-bit sRGB colour.
public struct PetalColor: Equatable, Hashable, Sendable {
    /// Red channel.
    public var red: UInt8
    /// Green channel.
    public var green: UInt8
    /// Blue channel.
    public var blue: UInt8

    public init(red: UInt8, green: UInt8, blue: UInt8) {
        self.red = red
        self.green = green
        self.blue = blue
    }
}

/// Colours of a Petal frame.
public struct PetalPalette: Equatable, Sendable {
    /// Background.
    public var background: PetalColor
    /// Finders, the petals inside the `天` and the light katakana tiles.
    public var light: PetalColor
    /// Outer field petals, blossom accents and the start of the ring and glyph gradients.
    public var pink: PetalColor
    /// Outer ring and the farthest rows of dark katakana tiles.
    public var ice: PetalColor
    /// The faint `天` drawn under the petals.
    public var backdrop: PetalColor
    /// Glyphs on light katakana tiles.
    public var ink: PetalColor

    public init(
        background: PetalColor, light: PetalColor, pink: PetalColor, backdrop: PetalColor,
        ink: PetalColor, ice: PetalColor = PetalColor(red: 136, green: 222, blue: 255)
    ) {
        self.background = background
        self.light = light
        self.pink = pink
        self.ice = ice
        self.backdrop = backdrop
        self.ink = ink
    }

    /// The reference palette with sakura-to-ice rings and katakana bands.
    public static let standard = PetalPalette(
        background: PetalColor(red: 0, green: 0, blue: 0),
        light: PetalColor(red: 255, green: 238, blue: 255),
        pink: PetalColor(red: 255, green: 168, blue: 216),
        backdrop: PetalColor(red: 38, green: 10, blue: 78),
        ink: PetalColor(red: 17, green: 3, blue: 32)
    )

    /// Integer interpolation shared by the software and vector renderers.
    fileprivate func gradient(_ step: Int, of steps: Int) -> PetalColor {
        func channel(_ from: UInt8, _ to: UInt8) -> UInt8 {
            UInt8((Int(from) * (steps - step) + Int(to) * step + steps / 2) / steps)
        }
        return PetalColor(
            red: channel(pink.red, ice.red),
            green: channel(pink.green, ice.green),
            blue: channel(pink.blue, ice.blue)
        )
    }

    fileprivate func darkGlyph(_ tile: PetalKanaTile) -> PetalColor {
        let last = PetalLayout.kanaRows - 1
        return gradient(tile.band == 0 ? last - tile.row : tile.row, of: last)
    }
}

/// Pink details entirely inside the solid silhouette of each finder.
private enum FinderAccent {
    static let radius = 6.0
    static let offsets = (0..<PetalLayout.finderPetals).map { petal in
        let (s, c) = PetalNumeric.sinCos(PetalLayout.finderPetalAngle(petal))
        return PetalPoint(x: 26 * c, y: 26 * s)
    }

    static func contains(_ dx: Double, _ dy: Double) -> Bool {
        if dx * dx + dy * dy <= PetalLayout.finderCore * PetalLayout.finderCore { return true }
        for offset in offsets {
            let x = dx - offset.x
            let y = dy - offset.y
            if x * x + y * y <= radius * radius { return true }
        }
        return false
    }
}

/// Software rendering options.
public struct PetalRenderOptions: Equatable, Sendable {
    /// Output width in pixels; the card is
    /// ``PetalRenderer/cardHeightPixels(_:)`` pixels tall.
    public var size: Int
    /// Samples per pixel side for anti-aliasing (1–4). At widths of 256–438 px
    /// the kana bands always use eight samples per side.
    public var supersample: Int
    /// Colours.
    public var palette: PetalPalette

    public init(size: Int = 1024, supersample: Int = 3, palette: PetalPalette = .standard) {
        self.size = size
        self.supersample = supersample
        self.palette = palette
    }
}

/// Reference software renderer (port of `crates/iroha_petal/src/render.rs`).
///
/// The picture is black, with four sakura-blossom finders in the canvas
/// corners, three dotted rings, and inside them a field of petals on
/// concentric bands, each lit petal turned about its centre by its turn. A lit
/// petal whose centre lies inside the `天` is drawn in the light colour, the
/// others in sakura pink, over a faint backdrop of the `天` itself, so the
/// character shows through the storm of petals. Above and below that square,
/// the card's two bands show rows of katakana tiles (see ``PetalKana``): a
/// light tile filled light with its glyph in ink, a dark tile black with its
/// glyph shaded from pink to ice. The output matches the Rust reference.
/// Platform code may instead draw a ``PetalDrawList`` with its own 2D API:
/// geometry, turns, glyphs and polarity are the same.
public enum PetalRenderer {
    /// Height in pixels of a card rendered `size` pixels wide:
    /// `size · 1668 / 1024`, rounded.
    public static func cardHeightPixels(_ size: Int) -> Int {
        let height = Double(size) * PetalLayout.cardHeight / PetalLayout.canvas
        return Int((height + 0.5).rounded(.down))
    }

    /// Renders one frame as interleaved RGB: the card, `options.size` pixels
    /// wide and ``cardHeightPixels(_:)`` tall, whose square starts
    /// ``PetalLayout/squareTop`` units below the top edge.
    ///
    /// - Throws: ``PetalImageError/invalidRenderOptions`` when `options.size`
    ///   is not positive or `options.supersample` is outside 1–4.
    public static func render(
        _ cells: PetalFrameCells,
        options: PetalRenderOptions = PetalRenderOptions()
    ) throws -> PetalRGBImage {
        try renderRows(cells, options: options, height: cardHeightPixels(options.size), top: PetalLayout.squareTop)
    }

    /// Renders only the square of the card, `options.size` pixels on a side:
    /// the decoder's own unit tests work on bare squares.
    static func renderSquare(
        _ cells: PetalFrameCells,
        options: PetalRenderOptions = PetalRenderOptions()
    ) throws -> PetalRGBImage {
        try renderRows(cells, options: options, height: options.size, top: 0)
    }

    /// Renders `height` pixel rows of the card, the first `top` canvas units
    /// above the square's top edge.
    private static func renderRows(
        _ cells: PetalFrameCells,
        options: PetalRenderOptions,
        height: Int,
        top: Double
    ) throws -> PetalRGBImage {
        guard options.size > 0, options.size <= 16_384, (1...4).contains(options.supersample) else {
            throw PetalImageError.invalidRenderOptions
        }
        let shader = Shader(cells: cells, palette: options.palette)
        let size = options.size
        let s = options.supersample
        let unit = PetalLayout.canvas / Double(size)
        let bands = top == 0 ? nil : CompactBands.forWidth(size)
        let n = UInt32(s * s)
        var data = [UInt8](repeating: 0, count: size * height * 3)
        data.withUnsafeMutableBufferPointer { data in
            // Keep the original shader on every row intersecting the square,
            // including partially covered pixels on the top and bottom edges.
            for py in (bands?.firstRow ?? 0)..<(bands?.endRow ?? height) {
                for px in 0..<size {
                    var r: UInt32 = 0
                    var g: UInt32 = 0
                    var b: UInt32 = 0
                    for sy in 0..<s {
                        for sx in 0..<s {
                            let x = (Double(px) + (Double(sx) + 0.5) / Double(s)) * unit
                            let y = (Double(py) + (Double(sy) + 0.5) / Double(s)) * unit - top
                            let color = y >= 0.0 && y < PetalLayout.canvas ? shader.shade(x, y) : shader.kana(x, y)
                            r += UInt32(color.red)
                            g += UInt32(color.green)
                            b += UInt32(color.blue)
                        }
                    }
                    let at = (py * size + px) * 3
                    data[at] = UInt8(truncatingIfNeeded: (r + n / 2) / n)
                    data[at + 1] = UInt8(truncatingIfNeeded: (g + n / 2) / n)
                    data[at + 2] = UInt8(truncatingIfNeeded: (b + n / 2) / n)
                }
            }
            bands?.draw(shader, into: data)
        }
        return PetalRGBImage(width: size, height: height, pixels: data)
    }

    /// At one to two pixels per stroke, integrate the 16 glyphs and the
    /// rounded tile on an eighth-pixel grid. Only the current width is cached.
    private struct CompactBands {
        private final class Cache: @unchecked Sendable {
            let lock = NSLock()
            var current: CompactBands?
        }
        private static let cache = Cache()
        private static let sub = 8
        private static let weights = (0...(sub * sub)).map {
            Int((4096.0 * pow(Double($0) / Double(sub * sub), 5.0 / 8.0)).rounded())
        }

        let firstRow: Int
        let endRow: Int
        private let width: Int
        private let scale: Double
        private let pitch: Int
        private let coverage: [[UInt8]]

        static func forWidth(_ width: Int) -> CompactBands? {
            // A pixel between tiles permits independent integration. Wider
            // strokes already have at least two pixels of support.
            let scale = Double(width) / PetalLayout.canvas
            guard scale * (PetalLayout.kanaPitch - PetalLayout.kanaTile) >= 1,
                  scale * PetalDrawList.kanaStrokeWidth < 2 else { return nil }
            cache.lock.lock()
            defer { cache.lock.unlock() }
            if cache.current?.width != width { cache.current = CompactBands(width: width) }
            return cache.current
        }

        private init(width: Int) {
            self.width = width
            let top = PetalLayout.squareTop * Double(width) / PetalLayout.canvas
            firstRow = Int(top.rounded(.down))
            endRow = Int(top.rounded(.up)) + width
            let scale = Double(width * Self.sub) / PetalLayout.canvas
            self.scale = scale
            let pitch = Int((PetalLayout.kanaTile * scale).rounded(.up)) + Self.sub
            self.pitch = pitch

            // A summed-area table gives the count in the 8×8 window ending
            // at each subpixel boundary. Samples beyond the tile contribute zero.
            var sum = [Int](repeating: 0, count: pitch * pitch)
            coverage = (0...PetalGlyphs.glyphCount).map { glyph in
                var mask = [UInt8](repeating: 0, count: sum.count)
                for v in 1..<pitch {
                    var row = 0
                    let y = (Double(v) - 0.5) / scale
                    let above = max(0, v - Self.sub) * pitch
                    for u in 1..<pitch {
                        let x = (Double(u) - 0.5) / scale
                        let covered = glyph == PetalGlyphs.glyphCount
                            ? PetalLayout.kanaInside(u: x, v: y)
                            : PetalLayout.inked(glyph, x, y)
                        if covered { row += 1 }
                        let j = v * pitch + u
                        sum[j] = sum[j - pitch] + row
                        let left = max(0, u - Self.sub)
                        mask[j] = UInt8(sum[j] - sum[v * pitch + left] - sum[above + u] + sum[above + left])
                    }
                }
                return mask
            }
        }

        func draw(_ shader: Shader, into data: UnsafeMutableBufferPointer<UInt8>) {
            let palette = shader.palette
            let background = palette.background
            if background.red != 0 || background.green != 0 || background.blue != 0 {
                for range in [0..<(firstRow * width * 3), (endRow * width * 3)..<data.count] {
                    for at in stride(from: range.lowerBound, to: range.upperBound, by: 3) {
                        data[at] = background.red
                        data[at + 1] = background.green
                        data[at + 2] = background.blue
                    }
                }
            }
            let sub = Self.sub
            let weights = Self.weights
            let shape = coverage[PetalGlyphs.glyphCount]
            for (i, tile) in PetalLayout.kanaTiles.enumerated() {
                let x = Int((tile.x * scale).rounded())
                let y = Int(((tile.y + PetalLayout.squareTop) * scale).rounded())
                let glyph = coverage[Int(shader.kanaGlyphs[i])]
                let light = shader.kanaLight[i]
                let bright = light ? palette.light : shader.darkGlyphs[i]
                let dim = light ? palette.ink : background
                var start = (y / sub * width + x / sub) * 3
                for v in stride(from: sub - y % sub, to: pitch, by: sub) {
                    var at = start
                    for u in stride(from: sub - x % sub, to: pitch, by: sub) {
                        let j = v * pitch + u
                        let ink = Int(glyph[j])
                        let total = light ? Int(shape[j]) : ink
                        let lit = weights[light ? total - ink : ink]
                        let weight = weights[total]
                        func channel(_ a: UInt8, _ b: UInt8, _ c: UInt8) -> UInt8 {
                            let value = Int(a) * lit + Int(b) * (weight - lit) + Int(c) * (4096 - weight)
                            return UInt8((value + 2048) >> 12)
                        }
                        data[at] = channel(bright.red, dim.red, background.red)
                        data[at + 1] = channel(bright.green, dim.green, background.green)
                        data[at + 2] = channel(bright.blue, dim.blue, background.blue)
                        at += 3
                    }
                    start += width * 3
                }
            }
        }
    }

    /// Per-sample colour function, shading in the reference's order: finders,
    /// ring dots, petals, the backdrop `天`, background; outside the square the
    /// katakana tiles. Layout tables are copied in once so the inner loop
    /// touches no lazily initialised globals.
    private struct Shader {
        let dots: [Bool]
        let petals: [Bool]
        let turns: [UInt8]
        let kanaGlyphs: [UInt8]
        let kanaLight: [Bool]
        let palette: PetalPalette
        let darkGlyphs: [PetalColor]
        let ringColors: [PetalColor]
        let finderCenters = PetalLayout.finderCenters
        let ringRadii = PetalLayout.ringRadii
        let ringSlots = PetalLayout.ringSlots
        let ringOffsets = (0..<PetalLayout.ringCount).map(PetalLayout.ringOffset)
        let bandSlots = PetalLayout.bandSlots
        let bandOffsets = PetalLayout.bandOffsets
        let cellX = PetalLayout.cellCenterX
        let cellY = PetalLayout.cellCenterY
        let axisSin = PetalTurns.axisSin
        let axisCos = PetalTurns.axisCos
        let lightCells = PetalLayout.lightCells

        init(cells: PetalFrameCells, palette: PetalPalette) {
            dots = cells.dots
            petals = cells.petals
            turns = cells.turns
            kanaGlyphs = cells.kanaGlyphs
            kanaLight = cells.kanaLight
            self.palette = palette
            darkGlyphs = PetalLayout.kanaTiles.map(palette.darkGlyph)
            ringColors = (0..<PetalLayout.ringCount).map { palette.gradient($0, of: PetalLayout.ringCount - 1) }
        }

        /// The colour of a katakana tile at the square-coordinate point
        /// `(x, y)` outside the square, or the background between tiles.
        func kana(_ x: Double, _ y: Double) -> PetalColor {
            guard let (tile, u, v) = PetalLayout.kanaTileAt(x: x, y: y), PetalLayout.kanaInside(u: u, v: v) else {
                return palette.background
            }
            let inked = PetalLayout.inked(Int(kanaGlyphs[tile]), u, v)
            if kanaLight[tile] { return inked ? palette.ink : palette.light }
            return inked ? darkGlyphs[tile] : palette.background
        }

        /// The colour of the lit petal at `(x, y)`, if any: the cells of the
        /// nearest three bands and the nearest three slots of each are tried.
        func petal(_ x: Double, _ y: Double, _ radius: Double, _ theta: Double) -> PetalColor? {
            let tau = 2 * Double.pi
            let reach = PetalLayout.petalHalfLength
            let nearest = ((radius - PetalLayout.bandInner) / PetalLayout.bandSpacing).rounded()
            for step in -1...1 {
                let band = nearest + Double(step)
                if band < 0.0 || band >= Double(PetalLayout.bandCount) { continue }
                let index = Int(band)
                if abs(radius - PetalLayout.bandRadius(index)) > reach { continue }
                let n = bandSlots[index]
                let around = PetalNumeric.saturatingInt(
                    (theta / tau * Double(n) - PetalLayout.bandPhase(index)).rounded()
                )
                for slot in (around - 1)...(around + 1) {
                    let cell = bandOffsets[index] + ((slot % n) + n) % n
                    if !petals[cell] { continue }
                    // the petal's axis: its outward direction plus its turn
                    let axis = Int(turns[cell]) * PetalLayout.fieldCells + cell
                    if PetalLayout.petalLit(x - cellX[cell], y - cellY[cell], sin: axisSin[axis], cos: axisCos[axis]) {
                        return lightCells[cell] ? palette.light : palette.pink
                    }
                }
            }
            return nil
        }

        func shade(_ x: Double, _ y: Double) -> PetalColor {
            // finders
            for center in finderCenters {
                let dx = x - center.x
                let dy = y - center.y
                if (dx * dx + dy * dy).squareRoot() <= PetalLayout.finderOuter {
                    if FinderAccent.contains(dx, dy) { return palette.pink }
                    return PetalLayout.finderLit(dx: dx, dy: dy) ? palette.light : palette.background
                }
            }
            let dx = x - PetalLayout.center
            let dy = y - PetalLayout.center
            let radius = (dx * dx + dy * dy).squareRoot()
            let tau = 2 * Double.pi
            var theta = atan2(dy, dx)
            if theta < 0.0 { theta += tau }
            // ring dots
            for ring in 0..<ringRadii.count {
                let ringRadius = ringRadii[ring]
                if abs(radius - ringRadius) > PetalLayout.dotRadius { continue }
                let slots = ringSlots[ring]
                let slot = PetalNumeric.saturatingInt((theta / tau * Double(slots)).rounded()) % slots
                if !dots[ringOffsets[ring] + slot] { continue }
                let (s, c) = PetalNumeric.sinCos(tau * Double(slot) / Double(slots))
                let px = ringRadius * c
                let py = ringRadius * s
                if ((dx - px) * (dx - px) + (dy - py) * (dy - py)).squareRoot() <= PetalLayout.dotRadius {
                    return ringColors[ring]
                }
            }
            // petals, then the faint 天 under them
            if radius <= PetalLayout.backdropRadius {
                if let color = petal(x, y, radius, theta) { return color }
                if PetalLayout.inMask(x: x, y: y) { return palette.backdrop }
            }
            return palette.background
        }
    }
}

/// An axis-aligned rectangle in canvas units.
public struct PetalRect: Equatable, Sendable {
    /// Left edge.
    public var x: Double
    /// Top edge.
    public var y: Double
    /// Width.
    public var width: Double
    /// Height.
    public var height: Double

    public init(x: Double, y: Double, width: Double, height: Double) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

/// A platform-neutral vector description of one frame for native 2D APIs
/// (CoreGraphics, SwiftUI `Canvas`, Metal, …).
///
/// All geometry is in square canvas units (``canvasSize`` per side, origin
/// at the square's top-left, `y` down); the card extends ``squareTop`` units
/// above and below the square, so a canvas of ``canvasSize`` × ``cardHeight``
/// units translated down by ``squareTop`` holds it all. Paint in this order to
/// reproduce ``PetalRenderer``:
///
/// 1. fill the card with ``PetalPalette/background``;
/// 2. for each finder fill the ``Finder/core`` and every petal circle with
///    ``PetalPalette/light``, cut out the notches with the background, then
///    overlay the core and ``Finder/stamens`` in ``PetalPalette/pink``;
/// 3. fill the ``backdrop`` cells with ``PetalPalette/backdrop``, clipped to
///    the disc ``backdropClip``;
/// 4. fill every lit ``petals`` entry in its ``Petal/color``, antialiased: an
///    ellipse of half-length ``petalHalfLength`` along ``Petal/angle`` and
///    half-width ``petalHalfWidth``, centred on ``Petal/center``, minus the
///    notch at its tip (a disc of radius ``petalNotchRadius`` centred
///    ``petalNotchDistance`` along ``Petal/angle``). The notch must be drawn:
///    it tells a petal from one turned by half a turn, and the turn reader's
///    templates include it;
/// 5. fill every lit ``dots`` circle with its ``Dot/color``;
/// 6. for every one of ``kanaTiles``: a light tile is a square of side
///    ``kanaTileSize`` with corners rounded to radius ``kanaCorner``, filled
///    with ``PetalPalette/light`` (a dark tile is not filled); then the tile's
///    glyph is stroked along ``kanaGlyphStrokes(_:)`` (polylines in tile-local
///    units from the tile's top-left corner, round caps and joins, width
///    ``kanaStrokeWidth``) in ``Tile/glyphColor``. Every stroke lies inside its
///    rounded tile, so no clip is needed.
public struct PetalDrawList: Equatable, Sendable {
    /// A circle.
    public struct Circle: Equatable, Sendable {
        /// Centre in canvas units.
        public let center: PetalPoint
        /// Radius in canvas units.
        public let radius: Double
    }

    /// A sakura-blossom finder.
    public struct Finder: Equatable, Sendable {
        /// Solid centre disc.
        public let core: Circle
        /// The five petal discs, the first pointing straight up.
        public let petals: [Circle]
        /// The five notches cut into the petal tips (painted with the
        /// background colour).
        public let notches: [Circle]
        /// Five pink discs along the petal axes.
        public let stamens: [Circle]
    }

    /// A lit ring dot.
    public struct Dot: Equatable, Sendable {
        /// Centre in canvas units.
        public let center: PetalPoint
        /// Radius in canvas units.
        public let radius: Double
        /// Fill colour for this ring.
        public let color: PetalColor
    }

    /// A lit petal of the field.
    public struct Petal: Equatable, Sendable {
        /// Field cell index (`0..<3376`).
        public let cell: Int
        /// Centre in canvas units.
        public let center: PetalPoint
        /// The petal's long axis (radians, clockwise on screen from 3
        /// o'clock): its outward direction turned by its turn
        /// (``PetalTurns/turnAngle(_:)`` of ``PetalFrameCells/turns``).
        public let angle: Double
        /// Whether the petal lies inside the `天` (drawn in the light colour).
        public let light: Bool
        /// Fill colour: ``PetalPalette/light`` inside the `天`,
        /// ``PetalPalette/pink`` outside.
        public let color: PetalColor
    }

    /// One katakana tile of the card's bands.
    public struct Tile: Equatable, Sendable {
        /// Tile index (``PetalLayout/kanaTiles`` order).
        public let tile: Int
        /// The tile square's top-left corner (square coordinates: negative `y`
        /// above the square).
        public let origin: PetalPoint
        /// The glyph it shows (`0..<16`, see ``PetalGlyphs``).
        public let glyph: Int
        /// Whether the tile is light (filled, glyph in ink).
        public let light: Bool
        /// Ink on a light tile, the row's gradient colour on a dark one.
        public let glyphColor: PetalColor
    }

    /// Canvas side in design units.
    public static let canvasSize = PetalLayout.canvas
    /// Height of the card in design units: the square with a band above and
    /// below it.
    public static let cardHeight = PetalLayout.cardHeight
    /// Distance from the card's top edge to the square's, in design units.
    public static let squareTop = PetalLayout.squareTop
    /// Side of a katakana tile.
    public static let kanaTileSize = PetalLayout.kanaTile
    /// Corner radius of a katakana tile.
    public static let kanaCorner = PetalLayout.kanaCorner
    /// Width of a glyph's strokes in design units: the design grid's stroke
    /// width scaled into the glyph box.
    public static let kanaStrokeWidth = PetalGlyphs.strokeWidth * PetalLayout.kanaGlyphBox / PetalGlyphs.glyphGrid

    /// The strokes of `glyph` (`0..<16`) in tile-local design units: polylines
    /// measured from the tile's top-left corner (the glyph box is inset by 1
    /// unit); empty for a glyph out of range.
    public static func kanaGlyphStrokes(_ glyph: Int) -> [[PetalPoint]] {
        (0..<PetalGlyphs.glyphCount).contains(glyph) ? glyphStrokes[glyph] : []
    }

    /// ``kanaGlyphStrokes(_:)`` of every glyph.
    static let glyphStrokes: [[[PetalPoint]]] = (0..<PetalGlyphs.glyphCount).map { glyph in
        let inset = (PetalLayout.kanaTile - PetalLayout.kanaGlyphBox) / 2.0
        let scale = PetalLayout.kanaGlyphBox / PetalGlyphs.glyphGrid
        return PetalGlyphs.strokeTable[glyph].map { stroke in
            stroke.map { PetalPoint(x: inset + $0.x * scale, y: inset + $0.y * scale) }
        }
    }
    /// Half the length of a petal along ``Petal/angle``.
    public static let petalHalfLength = PetalLayout.petalHalfLength
    /// Half the width of a petal.
    public static let petalHalfWidth = PetalLayout.petalHalfWidth
    /// Radius of the notch at a petal's tip.
    public static let petalNotchRadius = PetalLayout.petalNotchRadius
    /// Distance from a petal's centre to its notch centre, along its axis.
    public static let petalNotchDistance = PetalLayout.petalNotchDistance
    /// The disc the ``backdrop`` is clipped to.
    public static let backdropClip = Circle(
        center: PetalPoint(x: PetalLayout.center, y: PetalLayout.center),
        radius: PetalLayout.backdropRadius
    )
    /// Every `#` cell of the `天` mask lattice, row by row.
    static let backdropCells: [PetalRect] = {
        var cells: [PetalRect] = []
        for row in 0..<PetalLayout.maskGrid {
            for column in 0..<PetalLayout.maskGrid where PetalLayout.maskCells[row * PetalLayout.maskGrid + column] {
                cells.append(PetalRect(
                    x: PetalLayout.maskOrigin + PetalLayout.maskPitch * Double(column),
                    y: PetalLayout.maskOrigin + PetalLayout.maskPitch * Double(row),
                    width: PetalLayout.maskPitch,
                    height: PetalLayout.maskPitch
                ))
            }
        }
        return cells
    }()

    private static let finderShapes = PetalLayout.finderCenters.map { center in
        var petals: [Circle] = []
        var notches: [Circle] = []
        for petal in 0..<PetalLayout.finderPetals {
            let (s, c) = PetalNumeric.sinCos(PetalLayout.finderPetalAngle(petal))
            petals.append(Circle(
                center: PetalPoint(
                    x: center.x + PetalLayout.finderPetalDistance * c,
                    y: center.y + PetalLayout.finderPetalDistance * s
                ),
                radius: PetalLayout.finderPetalRadius
            ))
            notches.append(Circle(
                center: PetalPoint(
                    x: center.x + PetalLayout.finderOuter * c,
                    y: center.y + PetalLayout.finderOuter * s
                ),
                radius: PetalLayout.finderNotchRadius
            ))
        }
        return Finder(
            core: Circle(center: center, radius: PetalLayout.finderCore),
            petals: petals,
            notches: notches,
            stamens: FinderAccent.offsets.map { offset in
                Circle(
                    center: PetalPoint(x: center.x + offset.x, y: center.y + offset.y),
                    radius: FinderAccent.radius
                )
            }
        )
    }

    private static let dotCenters: [[PetalPoint]] = (0..<PetalLayout.ringCount).map { ring in
        let slots = PetalLayout.ringSlots[ring]
        return (0..<slots).map { slot in
            let (s, c) = PetalNumeric.sinCos(2 * Double.pi * Double(slot) / Double(slots))
            return PetalPoint(
                x: PetalLayout.center + PetalLayout.ringRadii[ring] * c,
                y: PetalLayout.center + PetalLayout.ringRadii[ring] * s
            )
        }
    }

    /// Colours of the frame.
    public let palette: PetalPalette
    /// The four corner finders, clockwise from top-left.
    public let finders: [Finder]
    /// The faint `天`: every `#` cell of the mask lattice, row by row,
    /// unclipped (clip to ``backdropClip``).
    public let backdrop: [PetalRect]
    /// The lit petals in cell order.
    public let petals: [Petal]
    /// The lit ring dots (gates and data dots).
    public let dots: [Dot]
    /// Every katakana tile of both bands, in tile order.
    public let kanaTiles: [Tile]

    /// Builds the draw list of `cells`.
    public init(cells: PetalFrameCells, palette: PetalPalette = .standard) {
        self.palette = palette
        finders = Self.finderShapes
        backdrop = Self.backdropCells
        var petals: [Petal] = []
        petals.reserveCapacity(PetalLayout.fieldCells / 2 + 64)
        for cell in 0..<PetalLayout.fieldCells where cells.petals[cell] {
            let light = PetalLayout.lightCells[cell]
            petals.append(Petal(
                cell: cell,
                center: PetalLayout.cellCenter(cell),
                angle: PetalLayout.cellAngles[cell] + PetalTurns.turnAngle(cells.turns[cell]),
                light: light,
                color: light ? palette.light : palette.pink
            ))
        }
        self.petals = petals
        var dots: [Dot] = []
        dots.reserveCapacity(cells.dots.count)
        for ring in 0..<PetalLayout.ringCount {
            let color = palette.gradient(ring, of: PetalLayout.ringCount - 1)
            let offset = PetalLayout.ringOffset(ring)
            for slot in Self.dotCenters[ring].indices where cells.dots[offset + slot] {
                dots.append(Dot(
                    center: Self.dotCenters[ring][slot],
                    radius: PetalLayout.dotRadius,
                    color: color
                ))
            }
        }
        self.dots = dots
        kanaTiles = PetalLayout.kanaTiles.indices.map { tile in
            let light = cells.kanaLight[tile]
            return Tile(
                tile: tile,
                origin: PetalPoint(x: PetalLayout.kanaTileX[tile], y: PetalLayout.kanaTileY[tile]),
                glyph: Int(cells.kanaGlyphs[tile]),
                light: light,
                glyphColor: light ? palette.ink : palette.darkGlyph(PetalLayout.kanaTiles[tile])
            )
        }
    }
}
