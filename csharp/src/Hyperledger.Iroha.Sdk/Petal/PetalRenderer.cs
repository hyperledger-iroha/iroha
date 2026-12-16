namespace Hyperledger.Iroha.Petal;

/// <summary>An 8-bit sRGB colour.</summary>
/// <param name="R">Red.</param>
/// <param name="G">Green.</param>
/// <param name="B">Blue.</param>
public readonly record struct PetalColor(byte R, byte G, byte B);

/// <summary>Colours of a Petal picture.</summary>
/// <param name="Background">Background (black by default), also the gutters between katakana tiles and the fill of dark tiles.</param>
/// <param name="Light">Finder petals, the petals inside the <c>天</c> and the fill of light katakana tiles.</param>
/// <param name="Pink">Finder cores and stamens, petals outside the <c>天</c> and the inner gradient stop.</param>
/// <param name="Backdrop">The faint <c>天</c> drawn under the petals.</param>
/// <param name="Ink">The glyphs on light katakana tiles.</param>
public sealed record PetalPalette(PetalColor Background, PetalColor Light, PetalColor Pink, PetalColor Backdrop, PetalColor Ink)
{
    /// <summary>Outer ring and outermost rows of dark-tile glyphs.</summary>
    public PetalColor Ice { get; init; } = new(136, 222, 255);

    /// <summary>
    /// The reference palette shared by the software and vector renderers.
    /// </summary>
    public static PetalPalette Default { get; } = new(
        new PetalColor(0, 0, 0),
        new PetalColor(255, 238, 255),
        new PetalColor(255, 168, 216),
        new PetalColor(38, 10, 78),
        new PetalColor(17, 3, 32));

    internal PetalColor RingColor(int ring) => Gradient(ring, PetalLayout.RingCount - 1);

    internal PetalColor DarkGlyphColor(int index)
    {
        var tile = PetalLayout.KanaTiles[index];
        const int last = PetalLayout.KanaRows - 1;
        return Gradient(tile.Band == 0 ? last - tile.Row : tile.Row, last);
    }

    private PetalColor Gradient(int step, int last)
    {
        byte Mix(byte pink, byte ice) => (byte)((pink * (last - step) + ice * step + last / 2) / last);
        return new PetalColor(Mix(Pink.R, Ice.R), Mix(Pink.G, Ice.G), Mix(Pink.B, Ice.B));
    }
}

/// <summary>Software rendering options.</summary>
public sealed record PetalRenderOptions
{
    private readonly int size = 1024;
    private readonly int supersample = 3;
    private readonly PetalPalette palette = PetalPalette.Default;

    /// <summary>The reference defaults: 1024 px, 3×3 supersampling, default palette.</summary>
    public static PetalRenderOptions Default { get; } = new();

    /// <summary>Output width in pixels; the card is <see cref="PetalRenderer.CardHeightPx"/> pixels tall.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The size is not positive.</exception>
    public int Size
    {
        get => size;
        init
        {
            ArgumentOutOfRangeException.ThrowIfNegativeOrZero(value);
            size = value;
        }
    }

    /// <summary>Samples per pixel side for anti-aliasing (1–4). At widths of 256–438 px
    /// the kana bands always use eight samples per side.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The value is outside 1–4.</exception>
    public int Supersample
    {
        get => supersample;
        init
        {
            if (value is < 1 or > 4)
                throw new ArgumentOutOfRangeException(nameof(value), "Supersampling must be within 1..=4.");
            supersample = value;
        }
    }

    /// <summary>Colours.</summary>
    public PetalPalette Palette
    {
        get => palette;
        init
        {
            ArgumentNullException.ThrowIfNull(value);
            palette = value;
        }
    }
}

/// <summary>
/// Reference software renderer.
/// </summary>
/// <remarks>
/// <para>
/// The picture is a portrait card (<see cref="PetalLayout.CardHeight"/>): a black square with four
/// sakura-blossom finders in its corners, three dotted rings, and inside them a field of petals on
/// concentric bands, each lit petal turned about its centre by its turn
/// (<see cref="PetalFrameCells.Turns"/>). A lit petal whose centre lies inside the <c>天</c> is
/// drawn in the light colour, the others in sakura pink, over a faint backdrop of the <c>天</c>
/// itself, so the character shows through the storm of petals. Above and below that square, the
/// card's two bands show rows of katakana tiles (see <see cref="PetalKana"/>): a light tile filled
/// light with its glyph in ink, a dark tile black with its glyph shaded from pink to ice as its
/// row moves away from the square. The rings follow the same gradient from inner to outer.
/// </para>
/// <para>
/// In the square each sample is shaded in this order: finders, ring dots, petals, the backdrop,
/// background; in the bands it takes its tile's colour or black. The output matches the Rust
/// reference renderer pixel for pixel. Platform code may instead draw a <see cref="PetalDrawList"/>
/// with native 2D APIs, as long as geometry, turns, glyphs and polarity match.
/// </para>
/// </remarks>
public static partial class PetalRenderer
{
    /// <summary>Height in pixels of a card rendered <paramref name="size"/> pixels wide: <c>size · 1668 / 1024</c>, rounded.</summary>
    /// <param name="size">Card width in pixels.</param>
    /// <returns>The card height in pixels.</returns>
    public static int CardHeightPx(int size)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(size);
        var height = size * PetalLayout.CardHeight / PetalLayout.Canvas;
        return (int)Math.Floor(height + 0.5);
    }

    /// <summary>
    /// Renders one frame: the card, <see cref="PetalRenderOptions.Size"/> pixels wide and
    /// <see cref="CardHeightPx"/> tall, whose square starts <see cref="PetalLayout.SquareTop"/> units
    /// below the top edge.
    /// </summary>
    /// <param name="cells">The frame cells.</param>
    /// <param name="options">Options; <see cref="PetalRenderOptions.Default"/> when omitted.</param>
    /// <returns>An RGB image of the card.</returns>
    /// <exception cref="ArgumentException">A katakana tile's glyph is not 0 to 15.</exception>
    public static PetalRgbImage Render(PetalFrameCells cells, PetalRenderOptions? options = null)
    {
        ArgumentNullException.ThrowIfNull(cells);
        CheckGlyphs(cells);
        options ??= PetalRenderOptions.Default;
        return RenderRows(cells, options, CardHeightPx(options.Size), PetalLayout.SquareTop);
    }

    /// <summary>
    /// The colour of square-coordinate point <c>(x, y)</c> of the card without anti-aliasing: in the
    /// square (<c>0 ≤ y &lt; 1024</c>) its petals, dots and finders, outside it the bands' tiles.
    /// </summary>
    /// <param name="cells">The frame cells.</param>
    /// <param name="x">Square x.</param>
    /// <param name="y">Square y (negative above the square).</param>
    /// <param name="palette">Colours; <see cref="PetalPalette.Default"/> when omitted.</param>
    /// <returns>The shaded colour.</returns>
    /// <exception cref="ArgumentException">A katakana tile's glyph is not 0 to 15.</exception>
    public static PetalColor Shade(PetalFrameCells cells, double x, double y, PetalPalette? palette = null)
    {
        ArgumentNullException.ThrowIfNull(cells);
        CheckGlyphs(cells);
        var shader = new Shader(cells, palette ?? PetalPalette.Default);
        return y >= 0.0 && y < PetalLayout.Canvas ? shader.Shade(x, y) : shader.Kana(x, y);
    }

    /// <summary>
    /// Renders only the square of the card, <see cref="PetalRenderOptions.Size"/> pixels on a side
    /// (the reference's test-only <c>render_square</c>): tests of the decoder that work on bare
    /// squares use it.
    /// </summary>
    internal static PetalRgbImage RenderSquare(PetalFrameCells cells, PetalRenderOptions? options = null)
    {
        ArgumentNullException.ThrowIfNull(cells);
        options ??= PetalRenderOptions.Default;
        return RenderRows(cells, options, options.Size, 0.0);
    }

    /// <summary>Renders <paramref name="height"/> pixel rows of the card, the first <paramref name="top"/> canvas units above the square's top edge.</summary>
    private static PetalRgbImage RenderRows(PetalFrameCells cells, PetalRenderOptions options, int height, double top)
    {
        var size = options.Size;
        var s = options.Supersample;
        var shader = new Shader(cells, options.Palette);
        var unit = PetalLayout.Canvas / size;
        var bands = top == 0 ? null : CompactBands.ForOptions(options);
        var first = bands?.FirstRow ?? 0;
        var end = bands?.EndRow ?? height;
        var data = new byte[checked(size * height * 3)];
        var n = (uint)(s * s);
        // The same columns are sampled on every row. Keep the original calculation
        // order so points on a glyph or petal edge get exactly the reference colour.
        var xs = new double[checked(size * s)];
        for (var i = 0; i < xs.Length; i++)
            xs[i] = (i / s + (i % s + 0.5) / s) * unit;

        void PaintRow(int py)
        {
            Span<double> ys = stackalloc double[s];
            for (var sy = 0; sy < s; sy++)
                ys[sy] = (py + (sy + 0.5) / s) * unit - top;
            for (var px = 0; px < size; px++)
            {
                uint r = 0;
                uint g = 0;
                uint b = 0;
                for (var sy = 0; sy < s; sy++)
                {
                    for (var sx = 0; sx < s; sx++)
                    {
                        var x = xs[px * s + sx];
                        var y = ys[sy];
                        var c = y >= 0.0 && y < PetalLayout.Canvas ? shader.Shade(x, y) : shader.Kana(x, y);
                        r += c.R;
                        g += c.G;
                        b += c.B;
                    }
                }

                var at = (py * size + px) * 3;
                data[at] = (byte)((r + n / 2) / n);
                data[at + 1] = (byte)((g + n / 2) / n);
                data[at + 2] = (byte)((b + n / 2) / n);
            }
        }

        // Workers share read-only inputs and own disjoint rows. Tiny renders
        // stay serial to avoid scheduling overhead.
        if ((long)size * height * s * s >= 256 * 1024 && Environment.ProcessorCount > 1)
            Parallel.For(first, end, PaintRow);
        else
            for (var py = first; py < end; py++)
                PaintRow(py);

        bands?.Draw(cells, data);
        return new PetalRgbImage(size, height, data);
    }

    /// <summary>Integrate glyphs and rounded tiles on an eighth-pixel grid.
    /// Cache one width and palette. A palette change keeps the same coverage.</summary>
    private sealed class CompactBands
    {
        private const int Sub = 8;
        private const int Levels = Sub * Sub + 1;
        private static readonly int[] Weights = Enumerable.Range(0, Levels)
            .Select(c => (int)Math.Floor(4096 * Math.Pow((double)c / (Sub * Sub), 5.0 / 8) + 0.5)).ToArray();
        private static readonly object Gate = new();
        private static CompactBands? current;

        private readonly int width;
        private readonly double scale;
        private readonly int pitch;
        private readonly byte[][] coverage;
        private readonly PetalPalette palette;
        private readonly PetalColor[] light = new PetalColor[Levels * Levels];
        private readonly PetalColor[][] dark = new PetalColor[PetalLayout.KanaTileCount][];
        internal int FirstRow { get; }
        internal int EndRow { get; }

        internal static CompactBands? ForOptions(PetalRenderOptions options)
        {
            var width = options.Size;
            // Adjacent tiles must be separated by a pixel. Wider strokes
            // already have at least two pixels of support.
            var scale = width / PetalLayout.Canvas;
            if (scale * (PetalLayout.KanaPitch - PetalLayout.KanaTile) < 1 || scale * PetalDrawList.KanaStrokeWidth >= 2)
                return null;
            lock (Gate)
            {
                if (current?.width != width || current.palette != options.Palette)
                    current = new CompactBands(width, options.Palette, current?.width == width ? current.coverage : null);
                return current;
            }
        }

        private CompactBands(int width, PetalPalette palette, byte[][]? masks)
        {
            this.width = width;
            this.palette = palette;
            var top = PetalLayout.SquareTop * width / PetalLayout.Canvas;
            FirstRow = (int)Math.Floor(top);
            EndRow = (int)Math.Ceiling(top) + width;
            scale = width * Sub / PetalLayout.Canvas;
            pitch = (int)Math.Ceiling(PetalLayout.KanaTile * scale) + Sub;
            coverage = masks ?? BuildCoverage();

            // Blend once for each coverage and colour, sharing the same
            // accent table across every tile of a pair of mirrored rows.
            PetalColor Blend(PetalColor bright, PetalColor dim, int total, int lit)
            {
                byte Channel(int a, int b, int c) =>
                    (byte)((a * lit + b * (total - lit) + c * (4096 - total) + 2048) >> 12);
                var bg = palette.Background;
                return new(Channel(bright.R, dim.R, bg.R), Channel(bright.G, dim.G, bg.G), Channel(bright.B, dim.B, bg.B));
            }

            for (var total = 0; total < Levels; total++)
                for (var ink = 0; ink <= total; ink++)
                    light[total * Levels + ink] = Blend(palette.Light, palette.Ink, Weights[total], Weights[total - ink]);
            var accents = new Dictionary<PetalColor, PetalColor[]>();
            for (var i = 0; i < dark.Length; i++)
            {
                var accent = palette.DarkGlyphColor(i);
                if (!accents.TryGetValue(accent, out var row))
                {
                    row = new PetalColor[Levels];
                    for (var ink = 0; ink < Levels; ink++)
                        row[ink] = Blend(accent, palette.Background, Weights[ink], Weights[ink]);
                    accents.Add(accent, row);
                }
                dark[i] = row;
            }
        }

        private byte[][] BuildCoverage()
        {
            // A summed-area table gives the count in the 8×8 window ending
            // at each subpixel boundary. Samples beyond the tile contribute zero.
            var sum = new int[pitch * pitch];
            var masks = new byte[PetalGlyphs.GlyphCount + 1][];
            for (var glyph = 0; glyph < masks.Length; glyph++)
            {
                var mask = masks[glyph] = new byte[sum.Length];
                for (var v = 1; v < pitch; v++)
                {
                    var row = 0;
                    var y = (v - 0.5) / scale;
                    var above = Math.Max(0, v - Sub) * pitch;
                    for (var u = 1; u < pitch; u++)
                    {
                        var x = (u - 0.5) / scale;
                        var covered = glyph == PetalGlyphs.GlyphCount
                            ? PetalLayout.KanaInside(x, y)
                            : PetalLayout.KanaInkedUnchecked(glyph, x, y);
                        if (covered)
                            row++;
                        var j = v * pitch + u;
                        sum[j] = sum[j - pitch] + row;
                        var left = Math.Max(0, u - Sub);
                        mask[j] = (byte)(sum[j] - sum[v * pitch + left] - sum[above + u] + sum[above + left]);
                    }
                }
            }

            return masks;
        }

        internal void Draw(PetalFrameCells cells, byte[] data)
        {
            var background = palette.Background;
            if (background != default)
            {
                FillBackground(data.AsSpan(0, FirstRow * width * 3), background);
                FillBackground(data.AsSpan(EndRow * width * 3), background);
            }

            var shape = coverage[PetalGlyphs.GlyphCount];
            for (var i = 0; i < PetalLayout.KanaTileCount; i++)
            {
                var tile = PetalLayout.KanaTiles[i];
                var x = (int)Math.Floor(tile.X * scale + 0.5);
                var y = (int)Math.Floor((tile.Y + PetalLayout.SquareTop) * scale + 0.5);
                var symbol = cells.Kana[i];
                var glyph = coverage[symbol.Glyph];
                var accent = dark[i];
                var start = (y / Sub * width + x / Sub) * 3;
                for (var v = Sub - y % Sub; v < pitch; v += Sub)
                {
                    var at = start;
                    for (var u = Sub - x % Sub; u < pitch; u += Sub)
                    {
                        var j = v * pitch + u;
                        var ink = glyph[j];
                        var colour = symbol.Light ? light[shape[j] * Levels + ink] : accent[ink];
                        data[at++] = colour.R;
                        data[at++] = colour.G;
                        data[at++] = colour.B;
                    }
                    start += width * 3;
                }
            }
        }

        private static void FillBackground(Span<byte> data, PetalColor background)
        {
            for (var i = 0; i < data.Length; i += 3)
            {
                data[i] = background.R;
                data[i + 1] = background.G;
                data[i + 2] = background.B;
            }
        }
    }

    /// <summary>Refuses tiles whose glyph lies outside the alphabet before any of them is drawn.</summary>
    internal static void CheckGlyphs(PetalFrameCells cells)
    {
        foreach (var symbol in cells.Kana)
        {
            if (symbol.Glyph >= PetalGlyphs.GlyphCount)
                throw new ArgumentException("A katakana tile's glyph is 0 to 15.", nameof(cells));
        }
    }

    // Both the direct shader and animation preparation traverse the same samples.
    // Return true to stop at a lit mark, false to continue down to the backdrop.
    private interface IMarks
    {
        bool Dot(int slot, int ring);
        bool Petal(int cell, double dx, double dy);
    }

    private readonly struct Shader(PetalFrameCells cells, PetalPalette palette) : IMarks
    {
        /// <summary>
        /// The colour of a katakana tile at the square-coordinate point <c>(x, y)</c> outside the
        /// square, or the background between tiles.
        /// </summary>
        public PetalColor Kana(double x, double y)
        {
            if (!PetalLayout.TryKanaTileAt(x, y, out var tile, out var u, out var v) || !PetalLayout.KanaInside(u, v))
                return palette.Background;
            var symbol = cells.Kana[tile];
            var inked = PetalLayout.KanaInkedUnchecked(symbol.Glyph, u, v);
            return (inked, symbol.Light) switch
            {
                (true, true) => palette.Ink,
                (false, true) => palette.Light,
                (true, false) => palette.DarkGlyphColor(tile),
                _ => palette.Background,
            };
        }

        public PetalColor Shade(double x, double y)
        {
            var marks = this;
            return Trace(x, y, palette, ref marks);
        }

        public bool Dot(int slot, int ring) => cells.Dots[slot];

        public bool Petal(int cell, double dx, double dy)
        {
            if (!cells.Petals[cell])
                return false;
            var (sin, cos) = Axis(cell, cells.Turns[cell]);
            return PetalLayout.PetalLit(dx, dy, sin, cos);
        }

        internal static PetalColor Trace<T>(double x, double y, PetalPalette palette, ref T marks)
            where T : struct, IMarks
        {
            // finders
            foreach (var finder in PetalLayout.FinderCenterTable)
            {
                var (fx, fy) = (x - finder.X, y - finder.Y);
                if (Math.Abs(fy) > PetalLayout.FinderOuter || Math.Abs(fx) > PetalLayout.FinderOuter)
                    continue;
                var distance = Math.Sqrt(fx * fx + fy * fy);
                if (distance > PetalLayout.FinderOuter)
                    continue;
                if (!PetalLayout.FinderLit(fx, fy))
                    return palette.Background;
                if (distance <= PetalLayout.FinderCore)
                    return palette.Pink;
                foreach (var stamen in PetalLayout.FinderStamenOffsets)
                {
                    var (sx, sy) = (fx - stamen.X, fy - stamen.Y);
                    if (sx * sx + sy * sy <= PetalLayout.FinderStamenRadius * PetalLayout.FinderStamenRadius)
                        return palette.Pink;
                }

                return palette.Light;
            }

            var (dx, dy) = (x - PetalLayout.Center, y - PetalLayout.Center);
            var radius = Math.Sqrt(dx * dx + dy * dy);
            // The field and the rings occupy disjoint radii. Compute the angle
            // only for samples in the field or in a ring's narrow radial band.
            if (radius <= PetalLayout.BackdropRadius)
            {
                if (Field(x, y, radius, Angle(dx, dy), palette, ref marks) is { } colour)
                    return colour;
                return PetalLayout.InMask(x, y) ? palette.Backdrop : palette.Background;
            }

            // ring dots
            for (var ring = 0; ring < PetalLayout.RingCount; ring++)
            {
                var ringRadius = PetalLayout.RingRadiusTable[ring];
                if (Math.Abs(radius - ringRadius) > PetalLayout.DotRadius)
                    continue;
                var slots = PetalLayout.RingSlotTable[ring];
                var slot = PetalMath.ToIndex(PetalMath.RoundHalfAwayFromZero(Angle(dx, dy) / Math.Tau * slots)) % slots;
                var index = PetalLayout.RingOffset(ring) + slot;
                var (px, py) = Axes.DotOffsets[index];
                if (Math.Sqrt((dx - px) * (dx - px) + (dy - py) * (dy - py)) <= PetalLayout.DotRadius
                    && marks.Dot(index, ring))
                    return palette.RingColor(ring);
            }

            return palette.Background;
        }

        private static double Angle(double dx, double dy)
        {
            var theta = Math.Atan2(dy, dx);
            return theta < 0.0 ? theta + Math.Tau : theta;
        }

        /// <summary>The colour of the lit petal that covers <c>(x, y)</c>, if any.</summary>
        private static PetalColor? Field<T>(double x, double y, double radius, double theta, PetalPalette palette, ref T marks)
            where T : struct, IMarks
        {
            const double reach = PetalLayout.PetalHalfLength;
            var nearest = PetalMath.RoundHalfAwayFromZero((radius - PetalLayout.BandInner) / PetalLayout.BandSpacing);
            var slotCounts = PetalLayout.BandSlotTable;
            var offsets = PetalLayout.BandOffsetTable;
            var xs = PetalLayout.CellXTable;
            var ys = PetalLayout.CellYTable;
            for (var step = -1; step <= 1; step++)
            {
                var candidate = nearest + step;
                if (candidate < 0.0 || candidate >= PetalLayout.BandCount)
                    continue;
                var band = (int)candidate;
                if (Math.Abs(radius - PetalLayout.BandRadius(band)) > reach)
                    continue;
                var count = slotCounts[band];
                double slots = count;
                var around = (long)PetalMath.RoundHalfAwayFromZero(theta / Math.Tau * slots - PetalLayout.BandPhase(band));
                for (var slot = around - 1; slot <= around + 1; slot++)
                {
                    var cell = offsets[band] + (int)(((slot % count) + count) % count);
                    if (marks.Petal(cell, x - xs[cell], y - ys[cell]))
                        return PetalLayout.CellLightTable[cell] ? palette.Light : palette.Pink;
                }
            }

            return null;
        }

        /// <summary>
        /// The sine and cosine of the axis of the petal at <paramref name="cell"/>: its outward
        /// direction plus the turn of <paramref name="turn"/> (as the reference computes it).
        /// </summary>
        private static (double Sin, double Cos) Axis(int cell, byte turn)
        {
            if (turn < PetalTurns.TurnPositions)
            {
                var at = turn * PetalLayout.FieldCells + cell;
                return (Axes.Sines[at], Axes.Cosines[at]);
            }

            var angle = PetalLayout.CellAngleTable[cell] + PetalTurns.TurnAngle(turn);
            return (Math.Sin(angle), Math.Cos(angle));
        }
    }

    /// <summary>
    /// The sine and cosine of every petal's axis, its outward direction plus turn position
    /// <c>p</c>, at <c>p · 3376 + cell</c>; built once, on first use.
    /// </summary>
    private static class Axes
    {
        internal static readonly PetalPoint[] DotOffsets = new PetalPoint[PetalLayout.TotalSlots];

        internal static readonly double[] Sines = new double[PetalTurns.TurnPositions * PetalLayout.FieldCells];

        internal static readonly double[] Cosines = new double[PetalTurns.TurnPositions * PetalLayout.FieldCells];

        static Axes()
        {
            for (var ring = 0; ring < PetalLayout.RingCount; ring++)
            {
                var radius = PetalLayout.RingRadiusTable[ring];
                var slots = PetalLayout.RingSlotTable[ring];
                for (var slot = 0; slot < slots; slot++)
                {
                    var angle = Math.Tau * slot / slots;
                    DotOffsets[PetalLayout.RingOffset(ring) + slot] = new(radius * Math.Cos(angle), radius * Math.Sin(angle));
                }
            }

            for (var position = 0; position < PetalTurns.TurnPositions; position++)
            {
                for (var cell = 0; cell < PetalLayout.FieldCells; cell++)
                {
                    var angle = PetalLayout.CellAngleTable[cell] + PetalTurns.TurnAngle((byte)position);
                    Sines[position * PetalLayout.FieldCells + cell] = Math.Sin(angle);
                    Cosines[position * PetalLayout.FieldCells + cell] = Math.Cos(angle);
                }
            }
        }
    }
}
