using System.Runtime.Intrinsics;
using Hyperledger.Iroha.Petal;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// Ports of the Rust kana layer, card layout, glyph, card render and band session tests
/// (<c>kana.rs</c>, <c>layout.rs</c>, <c>glyphs.rs</c>, <c>render.rs</c>, <c>session.rs</c>) plus
/// argument and robustness coverage.
/// </summary>
public sealed class PetalKanaTests
{
    /// <summary>The stream of the reference session tests: 3,000 bytes from xorshift32 seed 3.</summary>
    private static readonly PetalStreamEncoder SessionStream = new(PetalTestSupport.Payload(3000, 3), 2);

    /// <summary>A clean 768-pixel card of frame 6 of the session stream (2× supersampling), shared by several tests.</summary>
    private static readonly Lazy<PetalLuma> CleanCard = new(() => PetalTestSupport.RenderLuma(SessionStream, 6, 768, 2));

    /// <summary>The frame cells of the reference renderer tests: lane data derived from <paramref name="seed"/>.</summary>
    private static PetalFrameCells Cells(byte seed)
    {
        var d = Enumerable.Range(0, PetalLanes.DDataLength).Select(b => unchecked((byte)((b * 13) ^ seed))).ToArray();
        var fields = Enumerable.Range(0, PetalLayout.Sectors)
            .Select(sector => PetalLanes.EncodeLane(
                PetalLanes.Field(sector),
                Enumerable.Range(0, PetalLanes.FieldDataLength).Select(b => unchecked((byte)((b * 17 + sector) ^ seed))).ToArray()))
            .ToArray();
        return PetalFrameCells.FromWords(PetalLanes.EncodeLane(PetalLane.D, d), fields);
    }

    /// <summary>The header the lanes of a decoded capture name.</summary>
    private static PetalLaneHeader HeaderOf(PetalDecodedFrame frame) =>
        frame.AtomPackets().FirstOrDefault()?.Header ?? frame.Beacon()!.Value.Header;

    [Fact]
    public void ExtraPolarityAttemptStillRequiresACheckedHeaderAtFrameWrap()
    {
        var header = new PetalLaneHeader(33, 0);
        const PetalKanaLane lane = PetalKanaLane.P0;
        var data = PetalKana.KanaData(header, lane, Enumerable.Repeat((byte)11, 16).ToArray());
        var word = PetalKana.EncodeKanaLane(lane, data);
        var confidence = Enumerable.Repeat(1.0, word.Length).ToArray();
        for (var i = 0; i < 13; i++)
        {
            word[i] ^= 0x53;
            confidence[i] = 0;
        }

        var previous = header with { Frame = ushort.MaxValue };
        var recovered = PetalKana.DecodeKanaWord(lane, previous, word, confidence);
        Assert.NotNull(recovered);
        Assert.Equal(header, recovered.Header);
        Assert.Equal(data, recovered.Result.Data);
        Assert.Equal(13, recovered.Result.Erasures);
        Assert.Null(PetalKana.DecodeKanaWord(lane, previous with { Tag = 34 }, word, confidence));
    }

    [Fact]
    public void PolarityRecoveryUsesVisibleTilesAndExcludesFixedLightPair()
    {
        var header = new PetalLaneHeader(44, ushort.MaxValue);
        var band = 1;
        const PetalKanaLane lane = PetalKanaLane.P1;
        var data = PetalKana.KanaData(header, lane, PetalTestSupport.Payload(16, 5));
        var signs = PetalKana.EncodeKanaLane(lane, data);
        var read = Enumerable.Repeat(true, PetalKana.KanaDataTiles).ToArray();
        var levels = Enumerable.Repeat(double.NaN, read.Length).ToArray();
        for (var i = 0; i < signs.Length * 8; i++)
        {
            read[i] = i >= 13 * 8;
            if (read[i])
                levels[i] = (signs[i / 8] & (128 >> (i % 8))) != 0 ? 170.0 : 45.0;
        }

        var result = PetalKana.RecoverPolarity(band, header with { Frame = 0 }, read, levels);
        Assert.NotNull(result);
        Assert.Equal(header, result.Header);
        Assert.Equal(data, result.Result.Data);
        Assert.Equal(13, result.Result.Erasures);
        Assert.Null(PetalKana.RecoverPolarity(band, header with { Tag = 45 }, read, levels));
        Array.Clear(read);
        Assert.Null(PetalKana.RecoverPolarity(band, header, read, levels));
    }

    [Fact]
    public void SoftGlyphUsesAllScoresAndKeepsFirstTie()
    {
        var scores = Enumerable.Repeat(0.5, 16).ToArray();
        Assert.Equal(((byte)0, 1.0 / 16), PetalKana.SoftGlyph(scores));
        scores[7] = scores[11] = 0.9;
        var (glyph, probability) = PetalKana.SoftGlyph(scores);
        Assert.Equal(7, glyph);
        Assert.InRange(probability, 0.49, 0.5);
        scores[11] = 0.1;
        Assert.True(PetalKana.SoftGlyph(scores).Probability > 0.99);
    }

    [Fact]
    public void SoftGlyphRecoveryUsesCheckedPolarityAndOnlyItsExactFrame()
    {
        var header = new PetalLaneHeader(44, 2);
        const PetalKanaLane p = PetalKanaLane.P0;
        const PetalKanaLane k = PetalKanaLane.K0;
        var signs = PetalKana.EncodeKanaLane(p, PetalKana.KanaData(header, p, Enumerable.Repeat((byte)42, 16).ToArray()));
        var polarity = PetalKana.DecodeKanaWord(p, header, signs, []);
        Assert.NotNull(polarity);
        var data = PetalKana.KanaData(header, k, Enumerable.Repeat((byte)7, 112).ToArray());
        var word = PetalKana.EncodeKanaLane(k, data);
        var symbols = PetalKana.PilotSymbols();
        PetalKana.SetKanaSymbols(symbols, 0, signs, word);
        var light = new double[PetalKana.KanaDataTiles * 16];
        var dark = new double[light.Length];
        var read = Enumerable.Repeat(true, PetalKana.KanaDataTiles).ToArray();
        var tiles = PetalLayout.KanaDataTiles(0);
        for (var i = 0; i < tiles.Count; i++)
        {
            var symbol = symbols[tiles[i]];
            var scores = symbol.Light ? light : dark;
            scores[i * 16 + symbol.Glyph] = 0.9;
            if (i < 60 && i % 2 == 0)
            {
                scores[i * 16 + (symbol.Glyph ^ 1)] = 0.9001;
                word[i / 2] ^= 0x10;
            }
        }

        read[0] = false;
        Assert.Null(PetalKana.DecodeKanaWord(k, header, word, new double[word.Length]));
        var recovered = PetalKana.RecoverGlyphs(0, polarity, read, light, dark);
        Assert.NotNull(recovered);
        Assert.Equal(data, recovered.Result.Data);
        Assert.Equal(29, recovered.Result.Erasures);
        var other = new PetalKanaResult(polarity.Result, header with { Frame = 3 });
        Assert.Null(PetalKana.RecoverGlyphs(0, other, read, light, dark));
        Array.Clear(read);
        Assert.Null(PetalKana.RecoverGlyphs(0, polarity, read, light, dark));
    }

    [Fact]
    public void ResamplingCountsMissingBytesAndIgnoresStaleLeads()
    {
        const int edge = 2 * PetalKana.KanaGlyphParityLength;
        var read = Enumerable.Range(0, PetalKana.KanaDataTiles).Select(i => i >= edge).ToArray();
        (bool Standard, bool Neighbours) Plan(double lead, int blur) =>
            PetalKana.RetryPlan(read, read.Select(seen => seen ? lead : double.NaN).ToArray(), blur);
        for (var blur = 0; blur < PetalKana.KanaBlurs.Count; blur++)
        {
            Assert.Equal((true, false), Plan(1.0 / 16, blur));
            Assert.Equal((blur == 4, blur == 4), Plan(0.059, blur));
            Assert.Equal((blur == 4, blur == 4), Plan(3.0 / 64, blur));
            Assert.Equal((false, blur == 4), Plan(0.046, blur));
            Assert.Equal((false, blur == 4), Plan(11.0 / 256, blur));
            Assert.Equal((false, false), Plan(0.042, blur));
        }

        read[edge + 1] = false;
        for (var blur = 0; blur < PetalKana.KanaBlurs.Count; blur++)
        {
            Assert.Equal((false, false), Plan(1.0 / 16, blur));
            Assert.Equal((false, false), Plan(3.0 / 64, blur));
        }
    }

    [Fact]
    public void BlurredGlyphConfidenceUsesEnergyAndFirstTie()
    {
        var scores = Enumerable.Repeat(-5.0, PetalGlyphs.GlyphCount).ToArray();
        scores[7] = -3;
        scores[9] = -4;
        Assert.Equal(((byte)7, 0.5), PetalKana.BlurredGlyph(scores, 4096));
        Assert.Equal(((byte)7, 0.8), PetalKana.BlurredGlyph(scores, 4096, corrected: true));
        Assert.Equal(((byte)0, 0.0), PetalKana.BlurredGlyph(scores, 1e-9));
        scores[9] = -3;
        Assert.Equal(((byte)7, 0.0), PetalKana.BlurredGlyph(scores, 1));
        Assert.Equal(((byte)7, 0.0), PetalKana.BlurredGlyph(scores, 1, corrected: true));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void BlurredTemplatesSuppressOppositeEdgesOnBothAxes(bool corrected)
    {
        const int side = PetalKana.KanaCoarseGrid;
        var points = Enumerable.Range(0, side * side).ToArray();
        var edge = Enumerable.Range(0, side).Select(i => Math.Pow(corrected ? 3.0 : 4.0, -i)).ToArray();
        foreach (var light in new[] { false, true })
        {
            var table = corrected
                ? (light ? PetalKana.ReaderTables.Blurred.Neighbours.Light : PetalKana.ReaderTables.Blurred.Neighbours.Dark)
                : (light ? PetalKana.ReaderTables.Blurred.Light : PetalKana.ReaderTables.Blurred.Dark);
            for (var glyph = 0; glyph < PetalGlyphs.GlyphCount; glyph++)
            {
                var tile = new double[points.Length];
                for (var y = 0; y < PetalKana.KanaGrid; y++)
                    for (var x = 0; x < PetalKana.KanaGrid; x++)
                        tile[y / 2 * side + x / 2] += PetalKana.TemplateProbe(4, glyph, light, x, y) * 0.25;

                if (corrected)
                {
                    // Independent 3×3 convolution with clamped coordinates.
                    var input = tile.ToArray();
                    foreach (var p in points)
                    {
                        var sum = 0.0;
                        for (var dy = -1; dy <= 1; dy++)
                        {
                            for (var dx = -1; dx <= 1; dx++)
                            {
                                var x = Math.Clamp(p % side + dx, 0, side - 1);
                                var y = Math.Clamp(p / side + dy, 0, side - 1);
                                sum += input[y * side + x] * (dx == 0 ? 3 : 1) * (dy == 0 ? 3 : 1);
                            }
                        }

                        tile[p] = sum / 25.0;
                    }
                }

                var weights = points.Select(p => table[p * PetalGlyphs.GlyphCount + glyph]).ToArray();
                var response = points.Sum(p => weights[p] * tile[p]);
                Assert.True(response > 0);
                Assert.Equal(0.0, weights.Sum(), 12);
                var mean = tile.Average();
                var projected = tile.Select(v => v - mean).ToArray();
                foreach (var vertical in new[] { false, true })
                {
                    foreach (var sign in new[] { -1.0, 1.0 })
                    {
                        var axis = points.Select(p =>
                        {
                            var d = vertical ? p / side : p % side;
                            return edge[d] + sign * edge[side - 1 - d];
                        }).ToArray();
                        var level = axis.Average();
                        var direction = axis.Select(v => v - level).ToArray();
                        var norm = direction.Sum(v => v * v);
                        var component = points.Sum(p => tile[p] * direction[p]) / norm;
                        foreach (var p in points)
                            projected[p] -= (corrected ? 0.75 : 0.9375) * component * direction[p];
                    }
                }

                foreach (var p in points)
                    Assert.True(Math.Abs(weights[p] * response - projected[p]) < 1e-12);
                if (corrected)
                {
                    var bias = light ? PetalKana.ReaderTables.Blurred.Neighbours.LightBias
                        : PetalKana.ReaderTables.Blurred.Neighbours.DarkBias;
                    for (var mask = 0; mask < 16; mask++)
                    {
                        var expected = 0.0;
                        foreach (var p in points)
                        {
                            var x = p % side;
                            var y = p / side;
                            ReadOnlySpan<int> distances = [x, side - 1 - x, y, side - 1 - y];
                            for (var d = 0; d < 4; d++)
                                if ((mask & (1 << d)) != 0)
                                    expected += weights[p] * edge[distances[d]];
                        }

                        Assert.Equal(expected * (light ? 12 : 18), bias[mask * PetalGlyphs.GlyphCount + glyph], 1e-12);
                    }
                }
            }
        }
    }

    [Fact]
    public void LaneSizesAndIdsAreConsistent()
    {
        Assert.Equal(149, PetalKana.KanaGlyphWordLength);
        Assert.Equal(37, PetalKana.KanaPolarityWordLength);
        Assert.Equal(PetalKana.KanaGlyphWordLength - PetalKana.KanaGlyphParityLength, PetalKana.KanaGlyphAtoms * PetalLanes.AtomLength + PetalKana.KanaCheckLength);
        Assert.Equal(PetalKana.KanaPolarityWordLength - PetalKana.KanaPolarityParityLength, PetalKana.KanaPolarityAtoms * PetalLanes.AtomLength + PetalKana.KanaCheckLength);
        Assert.Equal(PetalLayout.KanaTileCount, PetalLayout.KanaTiles.Count);
        Assert.Equal(PetalKana.KanaDataTiles, PetalLayout.KanaDataTiles(0).Count);
        var ids = new HashSet<uint>();
        foreach (var frame in new ushort[] { 0, 1, 65_535 })
        {
            foreach (var lane in PetalKana.Lanes)
            {
                for (var k = 0u; k < PetalKana.Atoms(lane); k++)
                    Assert.True(ids.Add(PetalKana.KanaFirstId(frame, lane) + k), $"frame {frame} lane {lane} atom {k}");
            }
        }

        // above every turn atom id and below the u32 limit
        Assert.True(PetalKana.KanaFirstId(0, PetalKanaLane.K0) >= PetalTurns.TurnFirstId(65_535, 3) + 4);
        Assert.True(PetalKana.KanaFirstId(65_535, PetalKanaLane.P1) < uint.MaxValue - 16);
        Assert.Equal(["P0", "K0", "P1", "K1"], PetalKana.Lanes.Select(PetalKana.Name));
        Assert.Equal(new byte[] { 0x10, 0x11, 0x12, 0x13 }, PetalKana.Lanes.Select(PetalKana.Code));
        Assert.Equal([0, 0, 1, 1], PetalKana.Lanes.Select(PetalKana.Band));
        Assert.Equal([false, true, false, true], PetalKana.Lanes.Select(PetalKana.IsGlyph));
        Assert.Equal([20, 116, 20, 116], PetalKana.Lanes.Select(PetalKana.DataLength));
        Assert.Equal(PetalKanaLane.K1, PetalKana.Lane(1, glyph: true));
        Assert.Equal(PetalKanaLane.P0, PetalKana.Lane(0, glyph: false));
        Assert.Equal(PetalKana.KanaIdBase + 16u * 77 + 8 + 7, PetalKana.KanaFirstId(77, PetalKanaLane.P1));
    }

    [Fact]
    public void WhiteningIsBalancedAndDistinctPerLane()
    {
        var all = PetalKana.Lanes.Select(PetalKana.Whitening).ToArray();
        foreach (var (lane, whitening) in PetalKana.Lanes.Zip(all))
        {
            var ones = whitening.Sum(static b => System.Numerics.BitOperations.PopCount(b));
            var bits = whitening.Length * 8;
            Assert.True(ones > bits * 35 / 100 && ones < bits * 65 / 100, $"{lane}: {ones} of {bits}");
            Assert.Equal(PetalKana.WordLength(lane), whitening.Length);
        }

        Assert.NotEqual(all[1][..37], all[0]);
        Assert.NotEqual(all[1], all[3]);
        Assert.NotSame(PetalKana.Whitening(PetalKanaLane.K0), PetalKana.Whitening(PetalKanaLane.K0));
    }

    [Fact]
    public void SymbolsRoundtripThroughCodewords()
    {
        var header = new PetalLaneHeader(0x5A, 77);
        var symbols = PetalKana.PilotSymbols();
        var words = new List<(byte[] P, byte[] G, byte[] PAtoms, byte[] GAtoms)>();
        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            var polarityLane = PetalKana.Lane(band, glyph: false);
            var glyphLane = PetalKana.Lane(band, glyph: true);
            var pAtoms = Enumerable.Range(0, 16).Select(i => (byte)(i ^ band)).ToArray();
            var gAtoms = Enumerable.Range(0, 112).Select(i => (byte)(unchecked((byte)(i * 7)) ^ band)).ToArray();
            var p = PetalKana.EncodeKanaLane(polarityLane, PetalKana.KanaData(header, polarityLane, pAtoms));
            var g = PetalKana.EncodeKanaLane(glyphLane, PetalKana.KanaData(header, glyphLane, gAtoms));
            PetalKana.SetKanaSymbols(symbols, band, p, g);
            words.Add((p, g, pAtoms, gAtoms));
        }

        for (var band = 0; band < words.Count; band++)
        {
            var (p, g, pAtoms, gAtoms) = words[band];
            Assert.Equal(p, PetalKana.PolarityWord(symbols, band));
            Assert.Equal(g, PetalKana.GlyphWord(symbols, band));
            var lane = PetalKana.Lane(band, glyph: true);
            Assert.True(PetalKana.TryDecodeKanaLane(lane, g, [], out var data, out var corrected));
            Assert.Equal(0, corrected);
            var packet = PetalKana.KanaPacket(header, lane, data);
            Assert.NotNull(packet);
            Assert.Equal(PetalKana.KanaFirstId(77, lane), packet.FirstId);
            Assert.Equal(gAtoms, packet.Atoms.SelectMany(static atom => atom));
            // the check refuses another frame, tag, band or kind
            Assert.Null(PetalKana.KanaPacket(header with { Frame = 78 }, lane, data));
            Assert.Null(PetalKana.KanaPacket(header with { Tag = 0x5B }, lane, data));
            Assert.Null(PetalKana.KanaPacket(header, PetalKana.Lane(1 - band, glyph: true), data));
            var polarity = PetalKana.Lane(band, glyph: false);
            Assert.True(PetalKana.TryDecodeKanaLane(polarity, p, [], out var polarityData, out _));
            Assert.Equal(pAtoms, PetalKana.KanaPacket(header, polarity, polarityData)!.Atoms.SelectMany(static atom => atom));
            // a codeword read under another lane's whitening does not decode
            Assert.False(PetalKana.TryDecodeKanaLane(PetalKana.Lane(1 - band, glyph: true), g, [], out _, out _));
        }

        // pilots keep their symbols; the data tiles beyond the polarity codeword are light
        for (var index = 0; index < PetalLayout.KanaTiles.Count; index++)
        {
            if (PetalLayout.KanaTiles[index].Pilot is { } pilot)
                Assert.Equal(PetalLayout.KanaPilotSymbols[pilot], symbols[index]);
        }

        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            var data = PetalLayout.KanaDataTiles(band);
            Assert.True(symbols[data[296]].Light && symbols[data[297]].Light, $"band {band}");
            var masks = new byte[PetalKana.KanaDataTiles];
            PetalKana.NeighbourMasks(band, words[band].P, masks);
            const double pitch = PetalLayout.KanaPitch;
            (double Dx, double Dy, int Bit)[] offsets = [(-pitch, 0, 1), (pitch, 0, 2), (0, -pitch, 4), (0, pitch, 8)];
            for (var i = 0; i < data.Count; i++)
            {
                var centre = PetalLayout.KanaTiles[data[i]].Center;
                var expected = 0;
                foreach (var (dx, dy, bit) in offsets)
                    if (PetalLayout.KanaTileAt(centre.X + dx, centre.Y + dy) is { } hit && symbols[hit.Tile].Light)
                        expected |= bit;
                Assert.Equal(expected, masks[i]);
            }
        }

        // frame cells show the same codewords
        var cells = new PetalFrameCells();
        cells.SetKana([words[0].P, words[0].G, words[1].P, words[1].G]);
        Assert.Equal(symbols, cells.Kana);
        Assert.Equal(words[1].G, cells.KanaGlyphWord(1));
        Assert.Equal(cells, cells.Clone());
        Assert.NotEqual(new PetalFrameCells(), cells);
    }

    [Fact]
    public void TemplatesAreUnitAndTellGlyphsApart()
    {
        const int points = PetalKana.KanaGrid * PetalKana.KanaGrid;
        for (var blur = 0; blur < PetalKana.KanaBlurs.Count; blur++)
        {
            for (var glyph = 0; glyph < PetalGlyphs.GlyphCount; glyph++)
            {
                foreach (var light in new[] { true, false })
                {
                    var norm = 0.0;
                    var sum = 0.0;
                    for (var p = 0; p < points; p++)
                    {
                        var value = PetalKana.TemplateProbe(blur, glyph, light, p % PetalKana.KanaGrid, p / PetalKana.KanaGrid);
                        norm += value * value;
                        sum += value;
                    }

                    Assert.True(Math.Abs(norm - 1.0) < 1e-9, $"blur {blur} glyph {glyph} light {light}: {norm}");
                    Assert.True(Math.Abs(sum) < 1e-9, $"blur {blur} glyph {glyph} light {light} is mean-centred: {sum}");
                    var cropped = light ? PetalKana.ReaderTables.Interior.Light : PetalKana.ReaderTables.Interior.Dark;
                    var start = (blur * PetalGlyphs.GlyphCount + glyph) * 64;
                    var tile = cropped[start..(start + 64)];
                    Assert.Equal(0.0, tile.Sum(), 1e-12);
                    Assert.Equal(1.0, tile.Sum(v => v * v), 1e-12);
                }
            }
        }

        // at the sharpest blur no two light templates correlate above 0.8
        for (var a = 0; a < PetalGlyphs.GlyphCount; a++)
        {
            for (var b = a + 1; b < PetalGlyphs.GlyphCount; b++)
            {
                var dot = 0.0;
                for (var p = 0; p < points; p++)
                    dot += PetalKana.TemplateProbe(0, a, true, p % PetalKana.KanaGrid, p / PetalKana.KanaGrid) * PetalKana.TemplateProbe(0, b, true, p % PetalKana.KanaGrid, p / PetalKana.KanaGrid);
                Assert.True(dot < 0.8, $"glyphs {a} and {b}: {dot}");
            }
        }

        // the coarse templates are unit vectors too
        const int coarse = PetalKana.KanaCoarseGrid * PetalKana.KanaCoarseGrid;
        for (var glyph = 0; glyph < PetalGlyphs.GlyphCount; glyph++)
        {
            foreach (var light in new[] { true, false })
            {
                var norm = 0.0;
                for (var p = 0; p < coarse; p++)
                    norm += Math.Pow(PetalKana.CoarseTemplateProbe(glyph, light, p % PetalKana.KanaCoarseGrid, p / PetalKana.KanaCoarseGrid), 2);
                Assert.True(Math.Abs(norm - 1.0) < 1e-9, $"coarse glyph {glyph} light {light}: {norm}");
            }
        }
    }

    [Fact]
    public void TheCardHolds306TilesPerBandAndEightPilotsEach()
    {
        Assert.Equal(322.0, PetalLayout.KanaBandHeight);
        Assert.Equal(1668.0, PetalLayout.CardHeight);
        Assert.Equal(PetalLayout.KanaBandHeight, PetalLayout.SquareTop);
        var tiles = PetalLayout.KanaTiles;
        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            var inBand = tiles.Where(t => t.Band == band).ToArray();
            Assert.Equal(306, inBand.Length);
            Assert.Equal(PetalLayout.KanaPilots, inBand.Count(static t => t.IsPilot));
            Assert.Equal(306 - PetalLayout.KanaPilots, PetalLayout.KanaDataTiles(band).Count);
            var pilots = PetalLayout.KanaPilotTiles(band);
            for (var p = 0; p < pilots.Count; p++)
            {
                Assert.Equal(p, tiles[pilots[p]].Pilot);
                Assert.Equal(PetalLayout.KanaPilotCell(band, p), (tiles[pilots[p]].Row, tiles[pilots[p]].Column));
            }

            // the data tiles are the band's other tiles, in reading order
            Assert.Equal(
                Enumerable.Range(0, tiles.Count).Where(i => tiles[i].Band == band && !tiles[i].IsPilot),
                PetalLayout.KanaDataTiles(band));
        }

        // band 0 comes first, each band in reading order
        for (var i = 1; i < tiles.Count; i++)
            Assert.True((tiles[i - 1].Band, tiles[i - 1].Row, tiles[i - 1].Column).CompareTo((tiles[i].Band, tiles[i].Row, tiles[i].Column)) < 0);
        // the bands mirror each other about the square's middle
        foreach (var tile in tiles.Where(static t => t.Band == 0))
        {
            var mirror = tiles.Single(t => t.Band == 1 && t.Column == tile.Column && t.Row == PetalLayout.KanaRows - 1 - tile.Row);
            Assert.True(Math.Abs(mirror.Y + PetalLayout.KanaTile - PetalLayout.Canvas + tile.Y) < 1e-9);
            Assert.Equal(tile.Pilot, mirror.Pilot);
        }

        // every tile keeps the finder clearance and sits on the lattice of the specification
        foreach (var tile in tiles)
        {
            Assert.Equal(6.5 + 29.0 * tile.Column, tile.X);
            Assert.Equal((tile.Band == 0 ? -312.0 : 1050.0) + 29.0 * tile.Row, tile.Y);
            foreach (var finder in PetalLayout.FinderCenters)
                Assert.True(Math.Sqrt(Math.Pow(tile.Center.X - finder.X, 2) + Math.Pow(tile.Center.Y - finder.Y, 2)) >= PetalLayout.KanaFinderClearance);
        }

        // every tile centre maps back to its tile, and the square holds none
        for (var i = 0; i < tiles.Count; i++)
        {
            var center = tiles[i].Center;
            Assert.Equal((i, 12.5, 12.5), PetalLayout.KanaTileAt(center.X, center.Y));
        }

        Assert.Null(PetalLayout.KanaTileAt(512.0, 512.0));
        Assert.Null(PetalLayout.KanaTileAt(5.0, -300.0)); // a gutter
        Assert.Null(PetalLayout.KanaTileAt(double.NaN, -300.0));
        Assert.Null(PetalLayout.KanaTileAt(100.0, double.NaN));
        Assert.Null(PetalLayout.KanaTileAt(double.PositiveInfinity, -300.0));
        Assert.Null(PetalLayout.KanaTileAt(-1e300, 2000.0));
        // a cell near a finder has no tile: row 9 of band 0, column 0 is 198 units clear of nothing
        Assert.Null(PetalLayout.KanaTileAt(6.5 + 12.5, -312.0 + 29.0 * 9 + 12.5));
    }

    [Fact]
    public void TilesAreRoundedSquares()
    {
        Assert.True(PetalLayout.KanaInside(12.5, 12.5));
        Assert.True(PetalLayout.KanaInside(0.0, 12.5));
        Assert.True(PetalLayout.KanaInside(3.0, 0.0));
        Assert.False(PetalLayout.KanaInside(0.2, 0.2), "a rounded corner");
        Assert.True(PetalLayout.KanaInside(25.0 - 0.9, 25.0 - 0.9));
        Assert.False(PetalLayout.KanaInside(25.01, 12.5));
        Assert.False(PetalLayout.KanaInside(double.NaN, 12.5));
        // ロ is an outline: inked on its frame, not in its middle
        Assert.True(PetalLayout.KanaInked(1, 1.0 + 6.0 * 23.0 / 32.0, 12.5));
        Assert.False(PetalLayout.KanaInked(1, 12.5, 12.5));
        Assert.True(PetalGlyphs.IsInked(1, 6.0, 16.0));
        Assert.False(PetalGlyphs.IsInked(1, 16.0, 16.0));
        Assert.True(PetalGlyphs.IsInked(1, 6.0 - 3.25, 16.0));
        Assert.False(PetalGlyphs.IsInked(1, 6.0 - 3.26, 16.0));
    }

    [Fact]
    public void EveryGlyphHasInkInsideTheDesignGridAndStaysDistinct()
    {
        // inked share of every cell of an 8 × 8 grid over the design square
        static double[] Coverage(int glyph)
        {
            const double cell = PetalGlyphs.GlyphGrid / 8.0;
            var values = new double[64];
            for (var i = 0; i < 64; i++)
            {
                var (u, v) = ((double)(i % 8), (double)(i / 8));
                var inked = 0;
                for (var sy = 0; sy < 8; sy++)
                {
                    for (var sx = 0; sx < 8; sx++)
                    {
                        if (PetalGlyphs.IsInked(glyph, (u + (sx + 0.5) / 8.0) * cell, (v + (sy + 0.5) / 8.0) * cell))
                            inked++;
                    }
                }

                values[i] = inked / 64.0;
            }

            return values;
        }

        Assert.Equal(PetalGlyphs.GlyphCount, PetalGlyphs.GlyphChars.Length);
        for (var glyph = 0; glyph < PetalGlyphs.GlyphCount; glyph++)
        {
            Assert.True(Coverage(glyph).Sum() > 6.0, $"glyph {glyph}");
            foreach (var stroke in PetalGlyphs.Strokes(glyph))
            {
                Assert.True(stroke.Count >= 2);
                Assert.All(stroke, static point => Assert.True(point.X is >= 2.0 and <= 30.0 && point.Y is >= 2.0 and <= 30.0));
            }
        }

        // zero-mean cosine distance of the coarse coverage must stay well apart
        static double[] Feature(int glyph)
        {
            var values = Coverage(glyph);
            var mean = values.Sum() / values.Length;
            var centred = values.Select(v => v - mean).ToArray();
            var norm = Math.Sqrt(centred.Sum(static v => v * v));
            return centred.Select(v => v / norm).ToArray();
        }

        for (var a = 0; a < PetalGlyphs.GlyphCount; a++)
        {
            for (var b = a + 1; b < PetalGlyphs.GlyphCount; b++)
            {
                var dot = Feature(a).Zip(Feature(b)).Sum(static pair => pair.First * pair.Second);
                Assert.True(1.0 - dot > 0.2, $"glyphs {a} and {b}: {1.0 - dot}");
            }
        }
    }

    [Fact]
    public void EveryGlyphStrokeLiesInsideItsRoundedTile()
    {
        // what lets a native canvas stroke the glyphs without clipping them to the tile
        const double inset = (PetalLayout.KanaTile - PetalLayout.KanaGlyphBox) / 2.0;
        const double scale = PetalGlyphs.GlyphGrid / PetalLayout.KanaGlyphBox;
        for (var glyph = 0; glyph < PetalGlyphs.GlyphCount; glyph++)
        {
            for (var i = 0; i <= 540; i++)
            {
                var u = -1.0 + i * 0.05;
                for (var j = 0; j <= 540; j++)
                {
                    var v = -1.0 + j * 0.05;
                    if (PetalGlyphs.IsInked(glyph, (u - inset) * scale, (v - inset) * scale))
                        Assert.True(PetalLayout.KanaInside(u, v), $"glyph {glyph} inked outside its tile at ({u}, {v})");
                }
            }
        }

        Assert.Equal(PetalGlyphs.StrokeWidth * PetalLayout.KanaGlyphBox / PetalGlyphs.GlyphGrid, PetalDrawList.KanaStrokeWidth);
        Assert.Equal(4.671875, PetalDrawList.KanaStrokeWidth);
        Assert.Equal(new PetalPoint(inset + 22.0 / scale, inset + 4.0 / scale), PetalDrawList.KanaGlyphStrokes(0)[0][0]);
        Assert.Equal((25.0, 3.0), (PetalDrawList.KanaTileSize, PetalDrawList.KanaCornerRadius));
    }

    [Fact]
    public void KatakanaTilesShowTheirPolarityAndGlyph()
    {
        var frame = Cells(4);
        for (var i = 0; i < frame.Kana.Length; i++)
            frame.Kana[i] = new PetalKanaSymbol((byte)(i % 16), i % 3 != 0);
        var image = PetalRenderer.Render(frame, new PetalRenderOptions { Size = 1024, Supersample = 1 });
        Assert.Equal((1024, 1668), (image.Width, image.Height));
        var palette = PetalPalette.Default;
        for (var index = 0; index < PetalLayout.KanaTiles.Count; index++)
        {
            var tile = PetalLayout.KanaTiles[index];
            var symbol = frame.Kana[index];
            var step = tile.Band == 0 ? 9 - tile.Row : tile.Row;
            var darkGlyph = new PetalColor(
                (byte)Math.Round(255 - step * 119.0 / 9), (byte)(168 + step * 6), (byte)Math.Round(216 + step * 39.0 / 9));
            // the pixel centres of the tile's square, against the definition
            var (x0, y0) = ((int)Math.Ceiling(tile.X), (int)Math.Ceiling(tile.Y + PetalLayout.SquareTop));
            foreach (var (dx, dy) in new[] { (3, 3), (12, 12), (8, 17), (20, 6) })
            {
                var (px, py) = (x0 + dx, y0 + dy);
                var (u, v) = (px + 0.5 - tile.X, py + 0.5 - PetalLayout.SquareTop - tile.Y);
                var expected = (PetalLayout.KanaInked(symbol.Glyph, u, v), symbol.Light) switch
                {
                    (true, true) => palette.Ink,
                    (false, true) => palette.Light,
                    (true, false) => darkGlyph,
                    _ => palette.Background,
                };
                var at = (py * 1024 + px) * 3;
                Assert.True(
                    expected == new PetalColor(image.Data[at], image.Data[at + 1], image.Data[at + 2]),
                    $"tile {index} at ({dx}, {dy})");
            }
        }

        // the square below the top band is the bare square
        var square = PetalTestSupport.Square(frame, 1024, 1);
        Assert.True(square.Data.AsSpan().SequenceEqual(image.Data.AsSpan(322 * 1024 * 3, 1024 * 1024 * 3)));
        // a glyph outside the alphabet is refused
        frame.Kana[7] = new PetalKanaSymbol(16, true);
        Assert.Throws<ArgumentException>(() => PetalRenderer.Render(frame, new PetalRenderOptions { Size = 64, Supersample = 1 }));
        Assert.Throws<ArgumentException>(() => PetalDrawList.Create(frame));
    }

    [Fact]
    public void SoftwareRendersAreByteIdenticalToTheReference()
    {
        // CRC-32C of the Rust reference `render` output (the whole card) for frames of a 700-byte
        // stream (turned petals and katakana tiles included)
        var encoder = new PetalStreamEncoder(PetalTestSupport.Payload(700, 2), 2);
        foreach (var (frame, size, supersample, crc) in new[]
        {
            ((ushort)0, 512, 2, 0xA5FC_B896u),
            ((ushort)1, 256, 1, 0x9147_6180u),
            ((ushort)1, 300, 3, 0xA222_ACF2u),
            ((ushort)1, 320, 2, 0x9842_C877u),
            ((ushort)0, 320, 2, 0x9725_81F8u),
            ((ushort)6, 320, 3, 0x315A_B5E0u),
            ((ushort)0, 438, 2, 0xBB2F_3584u),
            ((ushort)0, 439, 2, 0x38D7_E7DAu),
            ((ushort)6, 777, 4, 0xB717_F523u),
        })
        {
            var rgb = PetalRenderer.Render(encoder.Cells(frame), new PetalRenderOptions { Size = size, Supersample = supersample });
            Assert.Equal((size, PetalRenderer.CardHeightPx(size)), (rgb.Width, rgb.Height));
            Assert.True(crc == PetalCrc32C.Compute(rgb.Data), $"frame {frame} at {size} px, {supersample}x: {PetalCrc32C.Compute(rgb.Data):X8}");
        }

        Assert.Equal((512, 834), (512, PetalRenderer.CardHeightPx(512)));
        // the turn tests' frames: 6,000 bytes from xorshift32 seed 5 at 768 px
        var turns = new PetalStreamEncoder(PetalTestSupport.Payload(6000, 5), 2);
        var plain = new PetalFrameCells();
        turns.Cells(3).Dots.CopyTo(plain.Dots, 0);
        turns.Cells(3).Petals.CopyTo(plain.Petals, 0);
        foreach (var (cells, crc) in new[] { (turns.Cells(6), 0x1481_A48Fu), (turns.Cells(9), 0xA036_4FA1u), (plain, 0x86A1_5DF2u) })
        {
            var rgb = PetalRenderer.Render(cells, new PetalRenderOptions { Size = 768, Supersample = 2 });
            Assert.True(crc == PetalCrc32C.Compute(rgb.Data), $"turn test frame: {PetalCrc32C.Compute(rgb.Data):X8}, expected {crc:X8}");
        }
    }

    [Fact]
    public void CompactReadUsesDistortedGlyphSizeAndKeepsBothEndpoints()
    {
        static bool Eligible(double pixels, double distortion = 0)
        {
            var shift = pixels * PetalLayout.Center;
            var transform = new PetalHomography(0, -pixels, shift, pixels, 0, -shift, 0, 0, PetalLayout.KanaGlyphBox);
            return PetalKana.CanReadCompact(new PetalPose(transform, distortion, new PetalPoint(0, 0), 9));
        }
        Assert.False(Eligible(4.99));
        Assert.True(Eligible(5));
        Assert.True(Eligible(7.5));
        Assert.False(Eligible(7.51));
        Assert.False(Eligible(6, 0.3));
    }

    [Fact]
    public void CompactScoresUseTheNeighbourMaskEvenAtZeroContrast()
    {
        var taps = Enumerable.Repeat((byte)127, 36).ToArray();
        var dark = PetalKana.CompactGlyph(taps, 127, light: false, mask: 10);
        Assert.Equal((byte)8, dark.Glyph);
        Assert.Equal(114.0 * 114 / (114 * 114 + 65536), dark.Probability);
        var light = PetalKana.CompactGlyph(taps, 127, light: true, mask: 15);
        Assert.Equal((byte)6, light.Glyph);
        Assert.Equal(81.0 / (81 + 65536), light.Probability);
    }

    [Theory]
    // 60% fill at 259°, sigma 1.6 px. The pilot search alone reads only the polarity lanes.
    [InlineData("narrow_320_480p.y", (ushort)41_881, 10, 0, 8, 7, 7)]
    // The Android ARGB render under simulated blur needs the final spill ranking for K1.
    [InlineData("narrow_320_android.y", (ushort)15_447, 20, 2, 41, 0, 0)]
    // K0 needs the spatial pair window while K1 recovers with seven erasures.
    [InlineData("narrow_320_spatial.y", (ushort)44_150, 34, 0, 16, 0, 7)]
    public void CompactReadRecoversBothBandsFromBlurred320PixelCardAt480p(
        string fixture, ushort frameNumber, int k0, int p1, int k1, int k0Erasures, int k1Erasures)
    {
        var path = Path.Combine(AppContext.BaseDirectory, "Fixtures", "petal", fixture);
        var image = new PetalLuma(640, 480, File.ReadAllBytes(path));
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success);
        var payload = Enumerable.Range(0, 900).Select(i => unchecked((byte)((uint)i * 2_654_435_761u >> 11))).ToArray();
        var stream = new PetalStreamEncoder(payload, 2);
        var header = new PetalLaneHeader(stream.Meta.Tag, frameNumber);
        var truth = stream.LaneData(header.Frame);
        var next = header with { Frame = (ushort)(header.Frame + 1) };
        var lanes = PetalKana.ReadKana(image, decoded.Frame, next);
        ReadOnlySpan<int> corrected = [0, k0, p1, k1];
        ReadOnlySpan<int> erasures = [0, k0Erasures, 0, k1Erasures];
        foreach (var lane in PetalKana.Lanes)
        {
            var result = lanes[(int)lane];
            Assert.NotNull(result);
            Assert.Equal(header, result.Header);
            Assert.Equal(truth.Lane(lane), result.Result.Data);
            Assert.Equal(corrected[(int)lane], result.Result.Corrected);
            Assert.Equal(erasures[(int)lane], result.Result.Erasures);
        }
        var skipped = PetalKana.ReadKana(image, decoded.Frame, header, [true, false]);
        Assert.Null(skipped[0]);
        Assert.Null(skipped[1]);
        Assert.Equal(truth.Lane(PetalKanaLane.K1), skipped[3]?.Result.Data);
        var wrong = header with { Tag = (byte)(header.Tag ^ 1) };
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, wrong), static result => Assert.Null(result));
    }

    [Fact]
    public void CompactRetryRecoversBothLegacyBandsWithoutReusingPredictions()
    {
        // At 60% fill the uncorrected guesses recover only P0 and P1 on this 480p capture.
        var path = Path.Combine(AppContext.BaseDirectory, "Fixtures", "petal", "narrow_320_legacy.y");
        var image = new PetalLuma(640, 480, File.ReadAllBytes(path));
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success);
        var stream = new PetalStreamEncoder(PetalTestSupport.Payload(15_411, 20_261_215), 2);
        var header = new PetalLaneHeader(stream.Meta.Tag, 36_937);
        var truth = stream.LaneData(header.Frame);
        var adjacent = header with { Frame = (ushort)(header.Frame - 1) };
        var lanes = PetalKana.ReadKana(image, decoded.Frame, adjacent);
        ReadOnlySpan<int> corrected = [0, 19, 0, 18];
        foreach (var lane in PetalKana.Lanes)
        {
            var result = lanes[(int)lane];
            Assert.NotNull(result);
            Assert.Equal(header, result.Header);
            Assert.Equal(truth.Lane(lane), result.Result.Data);
            Assert.Equal(corrected[(int)lane], result.Result.Corrected);
            Assert.Equal(PetalKana.IsGlyph(lane) ? 7 : 0, result.Result.Erasures);
        }
        var wrong = header with { Frame = (ushort)(header.Frame + 2) };
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, wrong), static result => Assert.Null(result));
        var first = PetalKana.ReadKana(image, decoded.Frame, header, [false, true]);
        Assert.Equal(truth.Lane(PetalKanaLane.K0), first[1]?.Result.Data);
        Assert.Null(first[2]);
        Assert.Null(first[3]);

        // Dimming the same plane makes K0 require the optical correction.
        var pixels = Array.ConvertAll(image.Data, v => (byte)(9 * v / 10));
        var dim = new PetalLuma(640, 480, pixels);
        var dimFrame = PetalDecoder.Decode(dim);
        Assert.True(dimFrame.Success);
        var recovered = PetalKana.ReadKana(dim, dimFrame.Frame, adjacent);
        ReadOnlySpan<int> dimCorrected = [0, 24, 0, 19];
        ReadOnlySpan<int> dimErasures = [0, 15, 0, 7];
        foreach (var lane in PetalKana.Lanes)
        {
            var result = recovered[(int)lane];
            Assert.NotNull(result);
            Assert.Equal(header, result.Header);
            Assert.Equal(truth.Lane(lane), result.Result.Data);
            Assert.Equal(dimCorrected[(int)lane], result.Result.Corrected);
            Assert.Equal(dimErasures[(int)lane], result.Result.Erasures);
        }
    }

    [Theory]
    [InlineData(1, 80, 23, 19)]
    [InlineData(14, 100, 19, 23)]
    [InlineData(16, 100, 20, 25)]
    [InlineData(18, 100, 19, 27)]
    [InlineData(18, 95, 22, 30)]
    [InlineData(13, 91, 34, 31)]
    [InlineData(9, 81, 23, 30)]
    [InlineData(10, 79, 26, 27)]
    [InlineData(19, 100, 43, 34)]
    [InlineData(15, 79, 38, 39)]
    [InlineData(19, 95, 41, 32)]
    [InlineData(18, 90, 23, 26)]
    [InlineData(19, 98, 44, 32)]
    [InlineData(19, 91, 44, 30)]
    [InlineData(17, 78, 30, 33)]
    [InlineData(15, 77, 28, 39)]
    [InlineData(19, 86, null, 38)]
    // Coarse rounding should preserve K0 while leaving K1 absent.
    [InlineData(25, 82, 35, null, true)]
    public void OpticalChoicesRecoverDimAndQuantizedGlyphsForTheVerifiedFrame(
        int quantum, int percent, int? k0, int? k1, bool rounded = false)
    {
        var path = Path.Combine(AppContext.BaseDirectory, "Fixtures", "petal", "narrow_320_legacy.y");
        var bias = rounded ? quantum / 2 : 0;
        var pixels = Array.ConvertAll(File.ReadAllBytes(path),
            v => (byte)(((v + bias) / quantum * quantum * percent + (rounded ? 50 : 0)) / 100));
        var image = new PetalLuma(640, 480, pixels);
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success);
        var stream = new PetalStreamEncoder(PetalTestSupport.Payload(15_411, 20_261_215), 2);
        var header = new PetalLaneHeader(stream.Meta.Tag, 36_937);
        var truth = stream.LaneData(header.Frame);
        var adjacent = header with { Frame = (ushort)(header.Frame - 1) };
        var lanes = PetalKana.ReadKana(image, decoded.Frame, adjacent);
        ReadOnlySpan<int?> corrected = [0, k0, 0, k1];
        foreach (var lane in PetalKana.Lanes)
        {
            var result = lanes[(int)lane];
            if (corrected[(int)lane] is not int count)
            {
                Assert.Null(result);
                continue;
            }
            Assert.NotNull(result);
            Assert.Equal(header, result.Header);
            Assert.Equal(truth.Lane(lane), result.Result.Data);
            Assert.Equal(count, result.Result.Corrected);
            Assert.Equal(0, result.Result.Erasures);
        }
        var wrong = header with { Frame = (ushort)(header.Frame + 2) };
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, wrong), static result => Assert.Null(result));
    }

    [Fact]
    public void OpticalCalibrationRoundsSignedTiesTowardPositiveInfinity()
    {
        var row = Vector512<int>.Zero.WithElement(0, -128);
        var dark = PetalKana.Recalibrate(row, light: false);
        var light = PetalKana.Recalibrate(row, light: true);
        Assert.Equal(3068, dark[0]);
        Assert.Equal(-3713, dark[1]);
        Assert.Equal(1770, light[0]);
        Assert.Equal(2496, light[1]);
    }

    [Fact]
    public void NeighbourCorrectionClipsBothPolaritiesAndSkipsMissingTiles()
    {
        // Glyph 0 wins the first tie. The residuals for glyph 1 after
        // clipping are 3072, -3072, -1, 77, -5. The last row is absent.
        int[] values = [8192, -18242, -8535, -14092, -8539, 7777];
        var rows = Array.ConvertAll(values, v => Vector512<int>.Zero.WithElement(0, 8192).WithElement(1, v));
        var absent = rows[5];
        PetalKana.AdjustNeighbours(rows, [true, true, true, true, true, false], [0x50], [0, 3, 0, 1, 4, 15]);
        Assert.Equal(new[] { 3084, -10985, -13643, -9846, -9826, 7777 }, Array.ConvertAll(rows, row => row[1]));
        Assert.Equal(absent, rows[5]);
    }

    [Fact]
    public void GlyphScaleUsesTheOpticalMarginAndVerifiedNeighbourhood()
    {
        var row = Vector512<int>.Zero.WithElement(3, 4095).WithElement(8, 3072);
        int Scale(int pass, bool light, byte mask) => PetalKana.GlyphPeak(row, pass, light, mask).Scale;
        Assert.Equal(61, Scale(0, true, 0));
        Assert.Equal(67, Scale(0, false, 15));
        Assert.Equal(64, Scale(1, true, 15));
        row = row.WithElement(8, 3071);
        Assert.Equal(64, Scale(0, true, 0));
        row = row.WithElement(8, 4095);
        Assert.Equal(64, Scale(0, false, 0));
        Assert.Equal(3, PetalKana.GlyphPeak(row, 0, false, 0).Best);
        for (var i = 0; i < 11; i++)
            if (row[i] == 0)
                row = row.WithElement(i, 1);
        Assert.Equal(64, Scale(3, true, 15));
        row = row.WithElement(11, 1);
        Assert.Equal(40, Scale(3, true, 15));
        Assert.Equal(40, Scale(3, false, 0));
        Assert.Equal(64, Scale(3, false, 1));
        Assert.Equal(64, Scale(3, true, 14));
        Assert.Equal(64, Scale(2, true, 15));
        row = row.WithElement(3, 4096);
        Assert.Equal(64, Scale(3, true, 15));
    }

    [Fact]
    public void SpillScaleChecksBothHorizontalNeighboursAndTheThirdScore()
    {
        var row = Vector512<int>.Zero.WithElement(3, 5119).WithElement(6, 5088).WithElement(13, 6143);
        int Scale(int pass, bool light, byte mask) => PetalKana.GlyphPeak(row, pass, light, mask).Scale;
        Assert.Equal(48, Scale(3, false, 3)); // Lead 1024, third place trails by 31.
        Assert.Equal(48, Scale(3, true, 15));
        Assert.Equal(64, Scale(3, true, 14));
        Assert.Equal(64, Scale(3, false, 13));
        for (var pass = 0; pass < 3; pass++)
            Assert.Equal(64, Scale(pass, false, 3));
        row = row.WithElement(6, 5087);
        Assert.Equal(64, Scale(3, false, 3));
        row = row.WithElement(6, 5119);
        Assert.Equal(48, Scale(3, false, 3));
        row = row.WithElement(13, 6142);
        Assert.Equal(64, Scale(3, false, 3));
        row = row.WithElement(13, 6144);
        Assert.Equal(64, Scale(3, false, 3));
        row = Vector512.Create(1).WithElement(3, 2560).WithElement(6, 2560).WithElement(13, 4095);
        Assert.Equal(40, Scale(3, true, 15)); // Uniform light takes precedence.
        Assert.Equal(48, Scale(3, false, 15)); // Lead 1535.
        row = row.WithElement(13, 4096);
        Assert.Equal(64, Scale(3, false, 15));
    }

    [Fact]
    public void SpatialGapRanksXorPairsWithoutMovingTiesOrCrossingTheCutoff()
    {
        // The change from 5 to 12 maps 7 to 14 and 6 to 15.
        var row = Vector512.Create(-9000).WithElement(5, 1000).WithElement(12, 700);
        int Rank() => PetalKana.SpatialGap(row, 5, 12, row[5] - row[12]);
        row = row.WithElement(7, 955).WithElement(14, 600);
        Assert.Equal(313, Rank()); // A gain of -55 truncates toward zero.
        row = row.WithElement(7, 900).WithElement(14, 725);
        Assert.Equal(300, Rank()); // Both members beat the candidate.
        row = row.WithElement(14, 655);
        Assert.Equal(287, Rank());
        row = row.WithElement(6, 910).WithElement(15, 600);
        Assert.Equal(287, Rank()); // The second pair has stronger support.
        row = row.WithElement(6, 955);
        Assert.Equal(313, Rank()); // Equal magnitudes favor the lower index.
        row = row.WithElement(7, 1000).WithElement(14, -9000);
        Assert.Equal(380, Rank()); // The maximum adjustment is 80.
        row = row.WithElement(12, -5143);
        Assert.Equal(6143, Rank());
        row = row.WithElement(12, 1000);
        Assert.Equal(0, Rank());
        row = row.WithElement(7, 999).WithElement(14, 999).WithElement(12, 999);
        Assert.Equal(1, Rank());
    }

    [Theory]
    [InlineData(0, 4095, 16)]
    [InlineData(0, 4096, 0)]
    [InlineData(1, 4096, 16)]
    public void RankingCostReservesTheFirstExpensiveMatch(int parity, int firstGap, int corrected)
    {
        const PetalKanaLane lane = PetalKanaLane.K0;
        var header = new PetalLaneHeader(4, 0);
        var data = PetalKana.KanaData(header, lane, new byte[PetalKana.DataLength(lane) - 4]);
        var word = PetalKana.EncodeKanaLane(lane, data);
        var read = Enumerable.Repeat(true, PetalKana.KanaDataTiles).ToArray();
        var signs = Enumerable.Repeat((byte)255, PetalKana.KanaPolarityWordLength).ToArray();
        var masks = new byte[PetalKana.KanaDataTiles];
        PetalKana.NeighbourMasks(0, signs, masks);
        var rows = new Vector512<int>[read.Length];
        var count = 0;
        for (var i = 0; i < word.Length; i++)
        {
            var high = word[i] >> 4;
            rows[2 * i] = rows[2 * i].WithElement(high, 262144);
            rows[2 * i + 1] = rows[2 * i + 1].WithElement(word[i] & 15, 262144);
            if (count < 16 && high >= 2 && high % 2 == parity)
            {
                var gap = count == 0 ? firstGap : 4096;
                rows[2 * i] = rows[2 * i].WithElement(high ^ 1, 262144 + gap);
                count++;
            }
        }
        // At 65536 the recalibrated ranking fixes all sixteen even
        // guesses. With odd glyphs only the reserved match succeeds.
        Assert.Equal(16, count);
        var result = PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks);
        Assert.NotNull(result);
        Assert.Equal(data, result.Result.Data);
        Assert.Equal(corrected, result.Result.Corrected);
    }

    [Fact]
    public void QuadWindowsPackOnlyEligiblePairsInEachRanking()
    {
        for (var pass = 0; pass < 4; pass++)
        {
            for (var j = 1; j < 383; j++)
            {
                var (start, end, offset) = PetalKana.QuadWindow(pass, j);
                var expected = Enumerable.Range(0, j).Where(i => pass switch
                {
                    0 => i < 96 && j < 192,
                    2 => (i < 104 && j < 160) || (i < 16 && j < 192) || (i >= 192 && j < 256),
                    3 => (i < 128 && j < 152) || (i < 80 && j < 176) || (i < 40 && j < 192),
                    _ => (i < 128 && j < 160) || (i < 48 && j < 192)
                });
                Assert.Equal(expected, Enumerable.Range(start, end - start));
                // The smallest possible list has k = j + 1 and l = j + 2.
                var capacity = 128 * Math.Min(j + 3, 192);
                for (var i = start; i < end; i++)
                {
                    var pair = offset + i;
                    Assert.InRange(pair, 1, capacity - 1);
                    Assert.Equal((i, j), PetalKana.QuadIndices(pair));
                }
            }
        }
    }

    [Fact]
    public void AmbiguousResidualChecksOnlyTheFirstPlausibleMatch()
    {
        const PetalKanaLane lane = PetalKanaLane.K0;
        var header = new PetalLaneHeader(4, 0);
        var data = PetalKana.KanaData(header, lane, new byte[PetalKana.DataLength(lane) - 4]);
        var word = PetalKana.EncodeKanaLane(lane, data);
        // Synthetic ranks have no optical context. Preserve their exact order.
        var read = new bool[PetalKana.KanaDataTiles];
        var signs = new byte[PetalKana.KanaPolarityWordLength];
        var masks = new byte[PetalKana.KanaDataTiles];
        PetalKana.NeighbourMasks(0, signs, masks);
        PetalKanaResult? Attempt(int stride, int[] extras, int scale = 1)
        {
            // Independent bit changes ranked by a permutation of the 298 nibbles.
            int Bit(int rank) => rank * stride % (4 * read.Length);
            var hard = word.SelectMany(b => new[] { b >> 4, b & 15 }).ToArray();
            foreach (var index in extras)
            {
                var p = Bit(230 + index);
                hard[p / 4] ^= 1 << (p % 4);
            }
            var rows = new Vector512<int>[read.Length];
            for (var i = 0; i < hard.Length; i++)
                rows[i] = Vector512.Create(8192 - 743 * scale).WithElement(hard[i], 8192);
            for (var rank = 0; rank < 742; rank++)
            {
                var p = Bit(rank);
                var other = hard[p / 4] ^ (1 << (p % 4));
                rows[p / 4] = rows[p / 4].WithElement(other, 8192 - (rank + 1) * scale);
            }
            return PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks);
        }
        // Equal residuals for two triples, two quads, and a triple and quad.
        // A cheap first match spends the only verification. With expensive
        // combined changes the second word can win on optical cost instead.
        (int Stride, int[] First, int[] Second)[] collisions =
        [
            (37, [3, 9, 418], [1, 10, 290]),
            (3, [27, 100, 102, 511], [30, 34, 102, 511]),
            (37, [0, 319, 511], [1, 72, 78, 376])
        ];
        foreach (var (stride, first, second) in collisions)
        {
            var early = Attempt(stride, first);
            Assert.NotNull(early);
            Assert.Equal(data, early.Result.Data);
            Assert.Equal(first.Length, early.Result.Corrected);
            Assert.Null(Attempt(stride, second));
            var late = Attempt(stride, second, scale: 8);
            Assert.NotNull(late);
            Assert.Equal(data, late.Result.Data);
            Assert.Equal(second.Length, late.Result.Corrected);
        }
        // These changes share a residual. Counting triples, optical match
        // 33 becomes match 32 after recalibration. The next pair is outside
        // both other windows and never fits the 32-match budget.
        Assert.Equal(data, Attempt(3, [40, 116, 251, 435], scale: 8)?.Result.Data);
        Assert.Equal(data, Attempt(3, [64, 114, 263, 490], scale: 8)?.Result.Data);
        Assert.Null(Attempt(3, [126, 127, 268, 333], scale: 8));
    }

    [Fact]
    public void OpticalSolutionRequiresTheLastParityByteAndExactHeader()
    {
        var stream = new PetalStreamEncoder(PetalTestSupport.Payload(15_411, 20_261_215), 2);
        var header = new PetalLaneHeader(stream.Meta.Tag, 36_937);
        const PetalKanaLane lane = PetalKanaLane.K0;
        var data = stream.LaneData(header.Frame).Lane(lane);
        var mask = PetalKana.Whitening(lane);
        Vector512<int>[] Scores(byte[] word)
        {
            var scores = new Vector512<int>[PetalKana.KanaDataTiles];
            for (var i = 0; i < word.Length; i++)
            {
                var glyphs = word[i] ^ mask[i];
                scores[2 * i] = Vector512<int>.Zero.WithElement(glyphs >> 4, 6144);
                scores[2 * i + 1] = Vector512<int>.Zero.WithElement(glyphs & 15, 6144);
            }
            return scores;
        }
        var signs = PetalKana.EncodeKanaLane(PetalKanaLane.P0, stream.LaneData(header.Frame).Lane(PetalKanaLane.P0));
        var masks = new byte[PetalKana.KanaDataTiles];
        PetalKana.NeighbourMasks(0, signs, masks);
        var read = Enumerable.Repeat(true, PetalKana.KanaDataTiles).ToArray();
        var word = new PetalReedSolomon(PetalKana.KanaGlyphParityLength).Encode(data);
        var rows = Scores(word);
        // Two unread nibbles of one nonzero byte count as one change.
        var at = Enumerable.Range(0, word.Length).First(i => word[i] != mask[i]);
        rows[2 * at] = rows[2 * at + 1] = Vector512<int>.Zero;
        read[2 * at] = read[2 * at + 1] = false;
        var recovered = PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks);
        Assert.NotNull(recovered);
        Assert.Equal(data, recovered.Result.Data);
        Assert.Equal(1, recovered.Result.Corrected);
        var wrong = header with { Frame = (ushort)(header.Frame + 1) };
        Assert.Null(PetalKana.ResolveGlyphs(lane, wrong, rows, read, signs, masks));

        // Construct a valid CRC and 32 zero syndromes, with a nonzero 33rd.
        read[2 * at] = read[2 * at + 1] = true;
        var partial = new PetalReedSolomon(32).Encode([.. data, (byte)(word[data.Length] ^ 1)]);
        Assert.Null(PetalKana.ResolveGlyphs(lane, header, Scores(partial), read, signs, masks));

        // Offering just the differences between the two words makes the
        // pivots dependent, even though the hard word itself is valid.
        rows = Scores(word);
        var alternatives = Scores(partial);
        for (var tile = 0; tile < rows.Length; tile++)
            for (var g = 0; g < 16; g++)
                if (alternatives[tile][g] > 0 && rows[tile][g] == 0)
                    rows[tile] = rows[tile].WithElement(g, 1);
        Assert.Null(PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks));

        // The only valid alternative must be strictly inside the score gap.
        rows = Scores(word);
        var other = ((word[0] ^ mask[0]) >> 4) ^ 1;
        rows[0] = rows[0].WithElement(other, 12288);
        Assert.Null(PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks));
        rows = Scores(word);
        rows[0] = rows[0].WithElement(other, 12287);
        Assert.Equal(data, PetalKana.ResolveGlyphs(lane, header, rows, read, signs, masks)?.Result.Data);
    }

    [Fact]
    public void StrongBlurRetryReadsBothSmallGlyphBandsUnderPolarityFrame()
    {
        var capture = PetalTestSupport.Captures.GetProperty("captures").EnumerateArray()
            .Single(entry => PetalTestSupport.Text(entry, "name") == "small-480p");
        var image = PetalTestSupport.LumaOf(capture);
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success);
        var header = HeaderOf(decoded.Frame);
        var expected = PetalTestSupport.HexList(capture, "kana_data");
        // Both full-tile attempts fail here. Let the polarity word identify the previous card.
        var next = header with { Frame = (ushort)(header.Frame + 1) };
        var lanes = PetalKana.ReadKana(image, decoded.Frame, next);
        foreach (var lane in new[] { PetalKanaLane.K0, PetalKanaLane.K1 })
        {
            Assert.Equal(4.8, PetalKana.ObserveBand(image, decoded.Frame, PetalKana.Band(lane))?.Blur);
            var result = lanes[(int)lane];
            Assert.NotNull(result);
            Assert.Equal(header, result.Header);
            Assert.Equal(expected[(int)lane], result.Result.Data);
            Assert.Equal(lane == PetalKanaLane.K0 ? 7 : 9, result.Result.Corrected);
            Assert.Equal(7, result.Result.Erasures);
        }

        var wrong = header with { Tag = (byte)(header.Tag ^ 1) };
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, wrong), static result => Assert.Null(result));
    }

    [Fact]
    public void ACleanCardReadsBothBandsAndSkipsWhatItIsTold()
    {
        var image = CleanCard.Value;
        var truth = SessionStream.LaneData(6);
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, decoded.Error.ToString());
        Assert.Equal("D0123", decoded.Frame.Lanes);
        var header = HeaderOf(decoded.Frame);
        var kana = PetalKana.ReadKana(image, decoded.Frame, header);
        Assert.Equal(PetalKana.Lanes.Count, kana.Length);
        foreach (var lane in PetalKana.Lanes)
        {
            var result = kana[(int)lane];
            Assert.True(result is not null, $"kana lane {PetalKana.Name(lane)}");
            Assert.Equal(truth.Lane(lane), result.Result.Data);
            Assert.Equal(header, result.Header);
            Assert.Equal(0, result.Result.Corrected);
            Assert.NotNull(PetalKana.KanaPacket(result.Header, lane, result.Result.Data));
        }

        // what the reader decided: every tile of both bands, eight pilots each
        var cells = SessionStream.Cells(6);
        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            var reading = PetalKana.ObserveBand(image, decoded.Frame, band);
            Assert.NotNull(reading);
            Assert.Equal(PetalLayout.KanaPilots, reading.Pilots);
            Assert.Contains(reading.Blur, PetalKana.KanaBlurs);
            Assert.Equal(PetalKana.KanaDataTiles, reading.Tiles.Count);
            var data = PetalLayout.KanaDataTiles(band);
            for (var i = 0; i < reading.Tiles.Count; i++)
            {
                var tile = reading.Tiles[i];
                Assert.True(tile is not null, $"band {band} tile {i}");
                Assert.Equal(data[i], tile.Value.Tile);
                Assert.Equal(cells.Kana[data[i]], new PetalKanaSymbol(tile.Value.Glyph, tile.Value.Light));
                Assert.True(tile.Value.GlyphLead > 0.0 && tile.Value.LightMargin > 0.0, $"band {band} tile {i}");
            }
        }

        // bands told to be skipped are not read
        kana = PetalKana.ReadKana(image, decoded.Frame, header, [true, false]);
        Assert.Equal([false, false, true, true], kana.Select(static k => k is not null));
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, header, [true, true]), static k => Assert.Null(k));
        // a header of another stream finds no check that matches
        Assert.All(PetalKana.ReadKana(image, decoded.Frame, header with { Tag = (byte)(header.Tag + 1) }), static k => Assert.Null(k));
    }

    [Fact]
    public void ABandOfTheFrameBeforeOrAfterTheSquareStillReads()
    {
        // a rolling shutter or a stale display can show a band from a neighbouring frame: the check
        // matches the frame after or before the square's, which names the atoms
        var image = CleanCard.Value;
        var decoded = PetalDecoder.Decode(image).Frame!;
        var header = HeaderOf(decoded);
        Assert.Equal(6, header.Frame);
        foreach (var (square, shown) in new[] { ((ushort)5, (ushort)6), ((ushort)7, (ushort)6) })
        {
            var kana = PetalKana.ReadKana(image, decoded, header with { Frame = square });
            foreach (var lane in PetalKana.Lanes)
            {
                var result = kana[(int)lane];
                Assert.True(result is not null && result.Header.Frame == shown, $"square {square}: lane {PetalKana.Name(lane)}");
                Assert.Equal(PetalKana.KanaFirstId(shown, lane), PetalKana.KanaPacket(result.Header, lane, result.Result.Data)!.FirstId);
            }
        }

        // two frames away is too far
        Assert.All(PetalKana.ReadKana(image, decoded, header with { Frame = 8 }), static k => Assert.Null(k));
    }

    /// <summary>A session whose work costs what <paramref name="costs"/> says, however long it took.</summary>
    private static PetalScanSession Costed(Func<PetalWork, double> costs) => new(workCost: (work, _) => costs(work));

    /// <summary>A Pixel 6 held to its Cortex-A55 cores (the reference simulator's model).</summary>
    private static double A55(PetalWork work) => work.Kind switch
    {
        PetalWorkKind.Search => 105,
        PetalWorkKind.Track => 14.5,
        PetalWorkKind.Merge => 10,
        PetalWorkKind.Bands => 15 * work.Count,
        _ => 75,
    };

    [Fact]
    public void AnUprightCameraReadsBothBandsOncePerShownFrame()
    {
        // a phone held upright delivers landscape frames with the card turned a quarter
        var config = PetalCaptureSimulator.FitToFrame(PetalCaptureConfig.Modern() with { RotationDeg = 92.0 }, 4.0);
        PetalRgbImage Card(ushort frame) => PetalRenderer.Render(SessionStream.Cells(frame), new PetalRenderOptions { Size = 768, Supersample = 2 });
        // a fast decoder: every capture has time to spare for the turn lanes too
        var session = Costed(static _ => 0);
        var first = session.Push(PetalCaptureSimulator.Capture(Card(1), config), 0);
        Assert.Equal(("P0K0P1K1", "0123"), (first.Kana, first.Turned));
        // a second capture of the same shown frame tries no band and no turn lane again
        var again = session.Push(PetalCaptureSimulator.Capture(Card(1), config), 33);
        Assert.Equal((string.Empty, string.Empty), (again.Kana, again.Turned));
        var next = session.Push(PetalCaptureSimulator.Capture(Card(2), config), 83);
        Assert.Equal(("P0K0P1K1", "0123"), (next.Kana, next.Turned));
        Assert.Equal((4u, 8u), (session.Stats.KanaTries, session.Stats.KanaLanes));
        Assert.Equal((8u, 2u), (session.Stats.TurnLanes, session.Stats.SpareTurns));
        Assert.Equal(4, session.TriedBands.Count);
        session.Reset();
        Assert.Empty(session.TriedBands);
    }

    [Fact]
    public void ASlowDecoderLeavesTheTurnLanesToTheNextCapture()
    {
        // clean, undistorted cards pushed straight into a session on a slow phone core: the bands read
        // on the first capture of a shown frame and take its spare time, so that capture tries no turn
        // lane; the turn lanes read on the next capture of the same shown frame
        var session = Costed(A55);
        var card = CleanCard.Value;
        var first = session.Push(card, 0);
        Assert.Equal(("D0123", "P0K0P1K1", string.Empty), (first.Lanes, first.Kana, first.Turned));
        var again = session.Push(card, 33);
        Assert.Equal(("D0123", string.Empty, "0123"), (again.Lanes, again.Kana, again.Turned));
        var stats = session.Stats;
        Assert.Equal((2u, 4u, 4u, 4u), (stats.KanaTries, stats.KanaLanes, stats.TurnTries, stats.TurnLanes));
        Assert.Equal(0u, stats.SpareTurns);
        // Both 20-atom base reads plus 16 kana and 16 turn atoms follow the field beacon.
        Assert.Equal(72u, session.Progress.AtomsReceived);
        Assert.Equal(SessionStream.Meta, session.Progress.Meta);
    }

    [Fact]
    public void CadenceRewardsSteadyCapturesAndResetsAfterPauses()
    {
        const double baseline = PetalScanSession.CaptureBudgetMilliseconds;
        var session = Costed(A55);
        Assert.Equal(baseline, session.ObserveCadence(0, false));
        Assert.Equal(baseline, session.ObserveCadence(100, true));
        Assert.Equal(90, session.ObserveCadence(200, true));
        Assert.Equal(95, session.ObserveCadence(300, true));
        Assert.Equal(93, session.ObserveCadence(402, true));
        Assert.Equal(93, session.ObserveCadence(502, true));
        Assert.Equal(90, session.ObserveCadence(632, true));
        Assert.Equal(baseline, session.ObserveCadence(732, false));
        Assert.Equal(90, session.ObserveCadence(832, true));
        Assert.Equal(95, session.ObserveCadence(932, true));
        session.Reset();
        Assert.Equal(baseline, session.ObserveCadence(1032, true));
        Assert.Equal(baseline, session.ObserveCadence(1132, true));
        Assert.Equal(90, session.ObserveCadence(1232, true));
        Assert.Equal(baseline, session.ObserveCadence(1733, true));
        Assert.Equal(baseline, session.ObserveCadence(2033, true));
        Assert.Equal(180, session.ObserveCadence(2333, true));
        Assert.Equal(180, session.ObserveCadence(2633, true));
        Assert.Equal(baseline, session.ObserveCadence(2633, true));
        Assert.Equal(baseline, session.ObserveCadence(2632, true));
    }

    [Fact]
    public void SteadyTenFpsCapturesCanShareHeavierTurnReads()
    {
        var session = Costed(static work => work.Kind switch
        {
            PetalWorkKind.Bands => 16.5 * work.Count,
            PetalWorkKind.Turns => 90,
            _ => A55(work),
        });
        var encoder = new PetalStreamEncoder(PetalTestSupport.Payload(12_182, 3), 2);
        for (ushort frame = 0; frame < 6; frame++)
        {
            var outcome = session.Push(PetalTestSupport.RenderLuma(encoder, frame, 768, 2), 100L * frame);
            Assert.Equal("P0K0P1K1", outcome.Kana);
            Assert.Equal(frame is 3 or 5 ? "0123" : string.Empty, outcome.Turned);
        }

        Assert.Equal(2u, session.Stats.SpareTurns);
    }

    [Fact]
    public void SlowCapturesCanShareTheCostOfTurns()
    {
        var session = Costed(A55);
        var encoder = new PetalStreamEncoder(PetalTestSupport.Payload(12_182, 3), 2);
        int[] times = [0, 100, 200, 300, 400, 433, 633, 833, 1033];
        for (ushort i = 0; i < times.Length; i++)
        {
            var image = PetalTestSupport.RenderLuma(encoder, i, 768, 2);
            var outcome = session.Push(image, times[i]);
            Assert.Equal("P0K0P1K1", outcome.Kana);
            Assert.Equal(i is 2 or 4 or 7 or 8 ? "0123" : string.Empty, outcome.Turned);
        }
        Assert.Equal(4u, session.Stats.SpareTurns);
        session.Reset();
        Assert.Empty(session.Push(CleanCard.Value, 1233).Turned);
    }

    [Theory]
    [InlineData(200, 0)]
    [InlineData(432, 2)]
    public void VerifiedPayloadSkipsRemainingRepairReads(int size, int expectedBands)
    {
        var data = PetalTestSupport.Payload(size, 3);
        var encoder = new PetalStreamEncoder(data, 2);
        var session = Costed(static _ => 0);
        var outcome = session.Push(PetalTestSupport.RenderLuma(encoder, 0, 768, 2), 0);
        Assert.Equal(data, outcome.Completed!.ToArray());
        Assert.Equal((uint)expectedBands, session.Stats.KanaTries);
        Assert.Equal(0u, session.Stats.TurnTries);
    }

    [Fact]
    public void TheLastTurnTryTellsWhetherACaptureHasTimeToSpare()
    {
        var config = PetalCaptureSimulator.FitToFrame(PetalCaptureConfig.Modern() with { RotationDeg = 92.0 }, 4.0);
        PetalLuma Shown(ushort frame) =>
            PetalCaptureSimulator.Capture(PetalRenderer.Render(SessionStream.Cells(frame), new PetalRenderOptions { Size = 768, Supersample = 2 }), config);
        var session = Costed(static work => work.Kind switch
        {
            PetalWorkKind.Search or PetalWorkKind.Track => 4,
            PetalWorkKind.Bands => 3 * work.Count,
            PetalWorkKind.Merge => 0,
            _ => 30,
        });
        // 10 ms of work, and twice that for the turn lanes before any try: they fit
        var first = session.Push(Shown(1), 0);
        Assert.Equal(("P0K0P1K1", "0123"), (first.Kana, first.Turned));
        // the try took 30 ms, which with the next capture's 10 ms does not fit
        var shown = Shown(2);
        var next = session.Push(shown, 83);
        Assert.Equal(("P0K0P1K1", string.Empty), (next.Kana, next.Turned));
        var again = session.Push(shown, 116);
        Assert.Equal((string.Empty, "0123"), (again.Kana, again.Turned));
        Assert.Equal(1u, session.Stats.SpareTurns);
    }

    [Fact]
    public void BandTriesThatReadNothingBackOff()
    {
        // Keep the stream active through all frames of the back-off test.
        var stream = new PetalStreamEncoder(PetalTestSupport.Payload(24_000, 3), 2);
        // bare squares: every field lane reads, no band is in view
        var config = PetalCaptureSimulator.FitToFrame(PetalCaptureConfig.Modern() with { Width = 640, Height = 480, RotationDeg = 12.0 }, 4.0);
        var session = new PetalScanSession();
        var triedAt = new List<int>();
        for (ushort frame = 1; frame <= 30; frame++)
        {
            var before = session.Stats.KanaTries;
            var image = PetalCaptureSimulator.Capture(PetalTestSupport.Square(stream.Cells(frame), 512, 2), config with { Seed = frame });
            var outcome = session.Push(image, frame * 83L);
            Assert.True(outcome.Lanes.EndsWith("0123", StringComparison.Ordinal), $"frame {frame}: {outcome.Lanes}");
            Assert.Equal(string.Empty, outcome.Kana);
            if (session.Stats.KanaTries > before)
                triedAt.Add(frame);
        }

        // after the n-th try that reads nothing, the next min(n, 8) captures that would try are passed
        // over; each try covers both bands, and the turn lanes still run on every capture
        Assert.Equal([1, 3, 6, 10, 15, 21, 28], triedAt);
        Assert.Equal((uint)(2 * triedAt.Count), session.Stats.KanaTries);
        Assert.Equal(0u, session.Stats.KanaLanes);
        Assert.Equal(7, session.KanaMisses);
        Assert.True(session.Stats.TurnLanes > 0);
        // a try that reads a lane ends the back-off
        session.KanaWait = 0;
        var upright = PetalCaptureSimulator.FitToFrame(PetalCaptureConfig.Modern() with { RotationDeg = 92.0 }, 4.0);
        var card = PetalRenderer.Render(stream.Cells(31), new PetalRenderOptions { Size = 768, Supersample = 2 });
        Assert.Equal("P0K0P1K1", session.Push(PetalCaptureSimulator.Capture(card, upright), 31 * 83L).Kana);
        Assert.Equal(0, session.KanaMisses);
    }

    [Fact]
    public void GarbageImagesAndBrokenPosesNeverThrowAndReadNothing()
    {
        var image = CleanCard.Value;
        var decoded = PetalDecoder.Decode(image).Frame!;
        var header = HeaderOf(decoded);
        var noise = new PetalLuma(image.Width, image.Height);
        new Random(7).NextBytes(noise.Data);
        foreach (var other in new[] { new PetalLuma(image.Width, image.Height), noise, new PetalLuma(3, 2), new PetalLuma(0, 0) })
        {
            Assert.All(PetalKana.ReadKana(other, decoded, header), static k => Assert.Null(k));
            Assert.Null(PetalKana.ObserveBand(other, decoded, 0));
        }

        foreach (var pose in new[]
        {
            PetalPose.Plain(new PetalHomography(Enumerable.Repeat(double.NaN, 9).ToArray())),
            PetalPose.Plain(new PetalHomography(double.PositiveInfinity, 0, 0, 0, 1, 0, 0, 0, 1)),
            PetalPose.Plain(new PetalHomography(new double[9])),
            PetalPose.Plain(new PetalHomography(1e300, 0, 0, 0, 1e300, 0, 0, 0, 1)),
        })
        {
            var broken = new PetalDecodedFrame(pose, decoded.Rotation, decoded.Mirrored, decoded.D, decoded.Fields.ToArray(), null);
            Assert.All(PetalKana.ReadKana(image, broken, header), static k => Assert.Null(k));
        }
    }

    [Fact]
    public void ArgumentsAreValidated()
    {
        var image = CleanCard.Value;
        var decoded = PetalDecoder.Decode(image).Frame!;
        Assert.Throws<ArgumentException>(() => PetalKana.ReadKana(image, decoded, default, [false, false, false]));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.ObserveBand(image, decoded, 2));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.Lane(2, glyph: false));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.Name((PetalKanaLane)4));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.Whitening((PetalKanaLane)(-1)));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.TemplateProbe(5, 0, true, 0, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.TemplateProbe(0, 16, true, 0, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.TemplateProbe(0, 0, true, 12, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.CoarseTemplateProbe(0, false, 0, 6));
        Assert.Throws<ArgumentException>(() => PetalKana.KanaData(default, PetalKanaLane.K0, new byte[16]));
        Assert.Throws<ArgumentException>(() => PetalKana.EncodeKanaLane(PetalKanaLane.P0, new byte[19]));
        Assert.False(PetalKana.TryDecodeKanaLane(PetalKanaLane.P0, new byte[36], [], out _, out _));
        Assert.Null(PetalKana.KanaPacket(default, PetalKanaLane.P0, new byte[19]));
        Assert.Throws<ArgumentException>(() => PetalKana.SetKanaSymbols(new PetalKanaSymbol[611], 0, new byte[37], new byte[149]));
        Assert.Throws<ArgumentException>(() => PetalKana.SetKanaSymbols(PetalKana.PilotSymbols(), 0, new byte[36], new byte[149]));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.SetKanaSymbols(PetalKana.PilotSymbols(), 2, new byte[37], new byte[149]));
        Assert.Throws<ArgumentException>(() => PetalKana.PolarityWord(new PetalKanaSymbol[10], 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalKana.GlyphWord(PetalKana.PilotSymbols(), -1));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalGlyphs.IsInked(16, 0.0, 0.0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalGlyphs.Strokes(-1));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalLayout.KanaInked(16, 0.0, 0.0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalLayout.KanaPilotCell(2, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalLayout.KanaPilotCell(0, 8));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalLayout.KanaDataTiles(2));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalLayout.KanaPilotTiles(-1));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalDrawList.KanaGlyphStrokes(16));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalRenderer.CardHeightPx(-1));
        Assert.Throws<ArgumentOutOfRangeException>(() => SessionStream.LaneData(0).Lane((PetalKanaLane)4));
    }
}
