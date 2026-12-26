namespace Hyperledger.Iroha.Petal;

public static partial class PetalRenderer
{
    /// <summary>
    /// Reusable geometry and colour coverage for one bitmap grid. Each output pixel is
    /// either fixed, determined by a single symbol, or needs the full shader for overlap.
    /// The plan owns no frame data and every draw returns a new RGB buffer.
    /// </summary>
    internal sealed class Prepared
    {
        private enum Owner { Fixed, Dot, Field, Tile, Mixed }

        private struct Coverage : IMarks
        {
            internal Owner Kind;
            internal int Index;
            internal int Ring;
            internal int Hits;

            internal void Claim(Owner kind, int index)
            {
                if (Kind == Owner.Fixed)
                    (Kind, Index) = (kind, index);
                else if (Kind != kind || Index != index)
                    Kind = Owner.Mixed;
            }

            public bool Dot(int slot, int ring)
            {
                Claim(Owner.Dot, slot);
                Ring = ring;
                Hits = 1;
                return false;
            }

            public bool Petal(int cell, double dx, double dy)
            {
                for (var turn = 0; turn < PetalTurns.TurnPositions; turn++)
                {
                    var axis = turn * PetalLayout.FieldCells + cell;
                    if (!PetalLayout.PetalLit(dx, dy, Axes.Sines[axis], Axes.Cosines[axis]))
                        continue;
                    Claim(Owner.Field, cell);
                    Hits |= 1 << turn;
                }

                return false;
            }
        }

        private readonly record struct DotPixel(int Offset, int Slot, PetalColor Colour);
        private readonly record struct FieldPixel(int Offset, int Cell, PetalColor A, PetalColor B, PetalColor C, PetalColor D);
        private readonly record struct TilePixel(int Offset, int Tile, int Inside, UInt128 Ink);
        private readonly record struct Row(DotPixel[] Dots, FieldPixel[] Field, TilePixel[] Tiles, int[] Mixed);

        private readonly Row[] rows;
        private readonly byte[] background;
        private readonly PetalColor[] light;
        private readonly PetalColor[] dark;
        private readonly double[] xs;
        private readonly double[] ys;
        private readonly int stride;
        private readonly CompactBands? bands;
        private int FirstRow => bands?.FirstRow ?? 0;
        private int EndRow => bands?.EndRow ?? rows.Length;

        internal PetalRenderOptions Options { get; }

        // Cap the resident plan at a 1024-wide card and avoid costly preparation
        // on arbitrary resize events with little repetition of tile coordinates.
        internal static bool Supports(PetalRenderOptions options) => options.Size <= 1024 && options.Size % 64 == 0;

        internal Prepared(PetalRenderOptions options)
        {
            if (!Supports(options))
                throw new ArgumentOutOfRangeException(nameof(options));
            Options = options;
            var size = options.Size;
            var s = options.Supersample;
            var height = CardHeightPx(size);
            var unit = PetalLayout.Canvas / size;
            xs = new double[size * s];
            ys = new double[height * s];
            for (var i = 0; i < xs.Length; i++)
                xs[i] = (i / s + (i % s + 0.5) / s) * unit;
            for (var i = 0; i < ys.Length; i++)
                ys[i] = (i / s + (i % s + 0.5) / s) * unit - PetalLayout.SquareTop;

            var palette = options.Palette;
            var n = s * s;
            // Compact bands have their own coverage tables. Prepare only the
            // rows touching the square, retaining the exact boundary samples.
            bands = CompactBands.ForOptions(options);
            stride = bands is null ? n + 1 : 0;
            light = new PetalColor[stride * stride];
            dark = new PetalColor[PetalLayout.KanaTileCount * stride];
            for (var ink = 0; ink < stride; ink++)
            {
                for (var inside = ink; inside <= n; inside++)
                    light[inside * stride + ink] = Average(Pack(palette.Background) * (n - inside)
                        + Pack(palette.Light) * (inside - ink) + Pack(palette.Ink) * ink, n);
                for (var tile = 0; tile < PetalLayout.KanaTileCount; tile++)
                    dark[tile * stride + ink] = Average(Pack(palette.Background) * (n - ink)
                        + Pack(palette.DarkGlyphColor(tile)) * ink, n);
            }

            background = new byte[size * height * 3];
            rows = new Row[height];
            // Each worker reuses exact glyph coordinates within a bounded table.
            Parallel.For(FirstRow, EndRow, new ParallelOptions { MaxDegreeOfParallelism = 8 },
                () => new Dictionary<(double, double), UInt128>(),
                (y, _, masks) =>
                {
                    rows[y] = PrepareRow(y, masks);
                    return masks;
                }, _ => { });
        }

        // 16 samples at most: every final channel sum fits in a 16-bit slot.
        // Add signed colour differences to the base sum before any rounding.
        private static long Pack(PetalColor c) => c.R | ((long)c.G << 16) | ((long)c.B << 32);

        private static PetalColor Average(long sum, int n)
        {
            byte Channel(int shift) => (byte)((((sum >> shift) & 0xFFFF) + n / 2) / n);
            return new(Channel(0), Channel(16), Channel(32));
        }

        private static void Put(byte[] data, int at, PetalColor c)
        {
            data[at] = c.R;
            data[at + 1] = c.G;
            data[at + 2] = c.B;
        }

        private Row PrepareRow(int py, Dictionary<(double, double), UInt128> masks)
        {
            var dots = new List<DotPixel>();
            var field = new List<FieldPixel>();
            var tiles = new List<TilePixel>();
            var mixed = new List<int>();
            var s = Options.Supersample;
            var n = s * s;
            var palette = Options.Palette;
            Span<long> delta = stackalloc long[PetalTurns.TurnPositions];
            for (var px = 0; px < Options.Size; px++)
            {
                var at = (py * Options.Size + px) * 3;
                var coverage = new Coverage();
                long sum = 0;
                var inside = 0;
                UInt128 ink = 0;
                delta.Clear();
                for (var sy = py * s; sy < (py + 1) * s; sy++)
                {
                    var y = ys[sy];
                    for (var sx = px * s; sx < (px + 1) * s; sx++)
                    {
                        var x = xs[sx];
                        if (y < 0.0 || y >= PetalLayout.Canvas)
                        {
                            sum += Pack(palette.Background);
                            if (PetalLayout.TryKanaTileAt(x, y, out var tile, out var u, out var v)
                                && PetalLayout.KanaInside(u, v))
                            {
                                coverage.Claim(Owner.Tile, tile);
                                inside++;
                                ink += InkMask(masks, u, v);
                            }

                            continue;
                        }

                        coverage.Hits = 0;
                        var fixedColour = Pack(Shader.Trace(x, y, palette, ref coverage));
                        sum += fixedColour;
                        if (coverage.Hits == 0 || coverage.Kind == Owner.Mixed)
                            continue;
                        var colour = coverage.Kind == Owner.Dot ? palette.RingColor(coverage.Ring)
                            : PetalLayout.CellLightTable[coverage.Index] ? palette.Light : palette.Pink;
                        for (var turn = 0; turn < delta.Length; turn++)
                        {
                            if ((coverage.Hits & (1 << turn)) != 0)
                                delta[turn] += Pack(colour) - fixedColour;
                        }
                    }
                }

                Put(background, at, Average(sum, n));
                switch (coverage.Kind)
                {
                    case Owner.Dot:
                        dots.Add(new(at, coverage.Index, Average(sum + delta[0], n)));
                        break;
                    case Owner.Field:
                        field.Add(new(at, coverage.Index, Average(sum + delta[0], n), Average(sum + delta[1], n),
                            Average(sum + delta[2], n), Average(sum + delta[3], n)));
                        break;
                    case Owner.Tile:
                        tiles.Add(new(at, coverage.Index, inside * stride, ink));
                        break;
                    case Owner.Mixed:
                        mixed.Add(px);
                        break;
                }
            }

            return new(dots.ToArray(), field.ToArray(), tiles.ToArray(), mixed.ToArray());
        }

        private static UInt128 InkMask(Dictionary<(double, double), UInt128> masks, double u, double v)
        {
            if (masks.TryGetValue((u, v), out var bits))
                return bits;
            // One byte per glyph. Adding up to 16 masks cannot carry between bytes.
            for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
            {
                if (PetalLayout.KanaInkedUnchecked(g, u, v))
                    bits |= UInt128.One << (8 * g);
            }

            if (masks.Count >= 8192)
                masks.Clear();
            masks.Add((u, v), bits);
            return bits;
        }

        internal PetalRgbImage Render(PetalFrameCells cells)
        {
            CheckGlyphs(cells);
            if (cells.Turns.AsSpan().ContainsAnyExceptInRange((byte)0, (byte)(PetalTurns.TurnPositions - 1)))
                return PetalRenderer.Render(cells, Options);

            var shader = new Shader(cells, Options.Palette);
            var data = (byte[])background.Clone();
            var s = Options.Supersample;
            void PaintRow(int py)
            {
                var row = rows[py];
                foreach (var pixel in row.Dots)
                {
                    if (cells.Dots[pixel.Slot])
                        Put(data, pixel.Offset, pixel.Colour);
                }

                foreach (var pixel in row.Field)
                {
                    if (cells.Petals[pixel.Cell])
                        Put(data, pixel.Offset, cells.Turns[pixel.Cell] switch
                        {
                            0 => pixel.A,
                            1 => pixel.B,
                            2 => pixel.C,
                            _ => pixel.D,
                        });
                }

                foreach (var pixel in row.Tiles)
                {
                    var symbol = cells.Kana[pixel.Tile];
                    var ink = (byte)(pixel.Ink >> (symbol.Glyph * 8));
                    Put(data, pixel.Offset, symbol.Light ? light[pixel.Inside + ink] : dark[pixel.Tile * stride + ink]);
                }

                // With several marks in a pixel, resolve z-order per sample.
                foreach (var px in row.Mixed)
                {
                    long sum = 0;
                    for (var sy = py * s; sy < (py + 1) * s; sy++)
                    {
                        var y = ys[sy];
                        for (var sx = px * s; sx < (px + 1) * s; sx++)
                        {
                            var x = xs[sx];
                            sum += Pack(y >= 0.0 && y < PetalLayout.Canvas ? shader.Shade(x, y) : shader.Kana(x, y));
                        }
                    }

                    Put(data, (py * Options.Size + px) * 3, Average(sum, s * s));
                }
            }

            if (Options.Size >= 512 && Environment.ProcessorCount > 1)
                Parallel.For(FirstRow, EndRow, new ParallelOptions { MaxDegreeOfParallelism = 4 }, PaintRow);
            else
                for (var py = FirstRow; py < EndRow; py++)
                    PaintRow(py);
            bands?.Draw(cells, data);
            return new PetalRgbImage(Options.Size, rows.Length, data);
        }
    }
}
