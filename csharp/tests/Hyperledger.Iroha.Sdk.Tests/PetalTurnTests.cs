using System.Numerics;
using Hyperledger.Iroha.Petal;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>Ports of the Rust turn layer tests (<c>turns.rs</c>) plus argument and robustness coverage.</summary>
public sealed class PetalTurnTests
{
    /// <summary>The stream of the reference turn tests: 6,000 bytes from xorshift32 seed 5.</summary>
    private static readonly PetalStreamEncoder Stream = new(PetalTestSupport.Payload(6000, 5), 2);

    /// <summary>The clean render of frame 6, shared by several tests.</summary>
    private static readonly Lazy<PetalLuma> CleanSix = new(() => Rendered(Stream.Cells(6)).ToLuma());

    /// <summary>Four test atoms (64 bytes) derived from <paramref name="seed"/>.</summary>
    private static byte[] Atoms(byte seed) =>
        Enumerable.Range(0, PetalTurns.TurnAtoms * PetalLanes.AtomLength).Select(b => unchecked((byte)((b * 29) ^ seed))).ToArray();

    /// <summary>A 768-pixel render (2× supersampling), the size of the reference turn tests.</summary>
    private static PetalRgbImage Rendered(PetalFrameCells cells) =>
        PetalRenderer.Render(cells, new PetalRenderOptions { Size = 768, Supersample = 2 });

    private static PetalDecodedFrame WithFields(PetalDecodedFrame frame, PetalLaneResult?[] fields) =>
        new(frame.Pose, frame.Rotation, frame.Mirrored, frame.D, fields, frame.InferredCorner);

    private static int[] AllCarriers(PetalFrameCells cells, int sector)
    {
        var lit = PetalTurns.CarrierOrder(sector).Where(cell => cells.Petals[cell]).Take(424).ToArray();
        return lit.Length < 360 ? [] : lit[..(lit.Length / 4 * 4)];
    }

    [Fact]
    public void LaneSizesAreConsistent()
    {
        Assert.Equal((90, 68), (PetalTurns.TurnWordLength, PetalTurns.TurnDataLength));
        Assert.Equal(PetalTurns.TurnAtoms * PetalLanes.AtomLength + PetalTurns.TurnCheckLength, PetalTurns.TurnDataLength);
        Assert.Equal(1u << 31, PetalTurns.TurnFirstId(0, 0));
        Assert.Equal((1u << 31) + 16 + 12, PetalTurns.TurnFirstId(1, 3));
        Assert.Equal((1u << 31) + 16u * 65_535 + 15, PetalTurns.TurnFirstId(ushort.MaxValue, 3) + 3);
        // the base schedule stays far below the turn ids however long a stream runs
        Assert.True(PetalStream.FirstAtomId(ushort.MaxValue) + 21 < PetalTurns.TurnIdBase);
    }

    [Fact]
    public void GrayLabelsDifferInOneBitBetweenNeighbouringTurns()
    {
        for (byte position = 0; position < PetalTurns.TurnPositions; position++)
        {
            Assert.Equal(position, PetalTurns.TurnPosition(PetalTurns.TurnLabel(position)));
            var next = (byte)((position + 1) % PetalTurns.TurnPositions);
            Assert.Equal(1, BitOperations.PopCount((uint)(PetalTurns.TurnLabel(position) ^ PetalTurns.TurnLabel(next))));
        }

        Assert.True(Math.Abs(PetalTurns.TurnAngle(2) - Math.PI / 2.0) < 1e-12);
    }

    [Fact]
    public void CarrierOrdersShuffleEachSectorsCodewordCells()
    {
        for (var sector = 0; sector < PetalLayout.Sectors; sector++)
        {
            var codeword = PetalLayout.SectorCellOrder(sector).Take(PetalLanes.FieldWordLength * 8).ToArray();
            var order = PetalTurns.CarrierOrder(sector).ToArray();
            Assert.NotEqual(codeword, order);
            Assert.Equal(codeword.Order(), order.Order());
        }

        // the four shuffles differ
        int[] Positions(int sector) =>
            PetalTurns.CarrierOrder(sector).Select(cell => PetalLayout.SectorCellOrder(sector).ToList().IndexOf(cell)).ToArray();
        Assert.NotEqual(Positions(0), Positions(1));
    }

    [Fact]
    public void ASectorWithTooFewLitPetalsCarriesNothing()
    {
        var petals = new bool[PetalLayout.FieldCells];
        var order = PetalTurns.CarrierOrder(2);
        foreach (var cell in order.Take(PetalTurns.TurnCarriers - 1))
            petals[cell] = true;
        Assert.Null(PetalTurns.Carriers(petals, 2));
        petals[order[PetalTurns.TurnCarriers + 7]] = true;
        var chosen = PetalTurns.Carriers(petals, 2);
        Assert.NotNull(chosen);
        Assert.Equal(PetalTurns.TurnCarriers, chosen.Length);
        Assert.Equal(order[PetalTurns.TurnCarriers + 7], chosen[PetalTurns.TurnCarriers - 1]);
    }

    [Fact]
    public void TurnLanesRoundtripAndBindTheirHeader()
    {
        var header = new PetalLaneHeader(7, 300);
        var data = PetalTurns.TurnData(header, 1, Atoms(3));
        var word = PetalTurns.EncodeTurnLane(1, data);
        Assert.Equal(PetalTurns.TurnWordLength, word.Length);
        Assert.True(PetalTurns.TryDecodeTurnLane(1, word, [], out var decoded, out var corrected));
        Assert.Equal(data, decoded);
        Assert.Equal(0, corrected);
        var packet = PetalTurns.TurnPacket(header, 1, decoded);
        Assert.NotNull(packet);
        Assert.Equal(PetalTurns.TurnFirstId(300, 1), packet.FirstId);
        Assert.Equal(PetalTurns.TurnAtoms, packet.Atoms.Count);
        Assert.Equal(Atoms(3)[32..48], packet.Atoms[2]);
        // another frame, tag or sector does not match the check
        Assert.Null(PetalTurns.TurnPacket(new PetalLaneHeader(7, 301), 1, decoded));
        Assert.Null(PetalTurns.TurnPacket(new PetalLaneHeader(8, 300), 1, decoded));
        Assert.Null(PetalTurns.TurnPacket(header, 2, decoded));
        // a codeword whitened for another sector does not decode
        Assert.False(PetalTurns.TryDecodeTurnLane(0, word, [], out _, out _));
    }

    [Theory]
    [InlineData(0, "61d402016991274bc76bd55e77e0b117")]
    [InlineData(1, "05cadade05cb5f0b6b630849ec1e3cab")]
    public void ExtraParityMatchesReferenceAndUsesOnlyCompleteGroups(int sector, string expected)
    {
        var data = Enumerable.Range(0, 68).Select(i => (byte)i).ToArray();
        var words = Enumerable.Range(0, 4).Select(s => PetalTurns.EncodeTurnLane(s, data)).ToArray();
        var extra = Convert.FromHexString(expected);
        var cells = new PetalFrameCells();
        var order = PetalTurns.CarrierOrder(sector);
        foreach (var lit in new[] { 430, 423, 364, 363, 360, 359 })
        {
            for (var i = 0; i < order.Count; i++)
                cells.Petals[order[i]] = i < lit;
            cells.SetTurns(words);
            var selected = AllCarriers(cells, sector);
            Assert.Equal(lit < 360 ? null : words[sector], cells.TurnWord(sector));
            for (var i = 360; i < selected.Length; i++)
                Assert.Equal(PetalTurns.CarrierPosition(extra, i - 360), cells.Turns[selected[i]]);
            Assert.All(order.Skip(selected.Length), i => Assert.Equal(0, cells.Turns[i]));
        }
    }

    [Fact]
    public void ExtraParityRepairsCoreFailuresAndKeepsSectorCheck()
    {
        var header = new PetalLaneHeader(7, 300);
        var data = PetalTurns.TurnData(header, 2, Atoms(77));
        var core = PetalTurns.EncodeTurnLane(2, data);
        for (var extra = 1; extra <= 16; extra++)
        {
            var word = new byte[core.Length + extra];
            core.CopyTo(word, 0);
            var confidence = Enumerable.Repeat(1.0, word.Length).ToArray();
            // Corrupt extra bytes cannot invalidate a clean core.
            var clean = PetalTurns.DecodeTurnWord(2, header, word, confidence);
            Assert.NotNull(clean);
            Assert.Equal(data, clean.Data);
            Assert.Equal(0, clean.Corrected);
            PetalTurns.EncodeExtension(2, core, word.AsSpan(core.Length));
            var errors = (PetalTurns.TurnParityLength + extra) / 2;
            for (var i = 0; i < errors; i++)
                word[45 + i] ^= 0x53;
            var result = PetalTurns.DecodeTurnWord(2, header, word, confidence);
            Assert.NotNull(result);
            Assert.Equal(data, result.Data);
            Assert.Equal(errors, result.Corrected);
            Assert.Equal(0, result.Erasures);
            Assert.Null(PetalTurns.DecodeTurnWord(2, header with { Frame = 299 }, word, confidence));
        }
    }

    [Fact]
    public void CenteredTurnRecoveryCancelsDirectionalBiasAndChecksTheFrame()
    {
        var header = new PetalLaneHeader(7, 77);
        var data = PetalTurns.TurnData(header, 2, Atoms(11));
        var core = PetalTurns.EncodeTurnLane(2, data);
        var word = new byte[core.Length + PetalTurns.ExtraParity];
        core.CopyTo(word, 0);
        PetalTurns.EncodeExtension(2, core, word.AsSpan(core.Length));
        foreach (var n in new[] { 90, 97, 106 })
        {
            var cells = PetalTurns.CarrierOrder(2).Take(4 * n).ToArray();
            var scores = new double[cells.Length * 4];
            for (var i = 0; i < cells.Length; i++)
            {
                var (band, slot) = PetalLayout.CellBandSlot(cells[i]);
                var bin = ((2 * slot + band % 2) * 8 / PetalLayout.BandSlots[band]) % 4;
                scores[4 * i + bin] = 1.5;
                scores[4 * i + PetalTurns.CarrierPosition(word, i)] += 1.0;
            }

            var result = PetalTurns.RecoverCentered(2, header, cells, scores);
            Assert.NotNull(result);
            Assert.Equal(data, result.Data);
            Assert.Equal((0, 0), (result.Corrected, result.Erasures));
            Assert.Null(PetalTurns.RecoverCentered(2, header with { Frame = 78 }, cells, scores));
        }
    }

    [Fact]
    public void StrongerNeighbourCorrectionRequiresConsistentLeadsAndChecksTheHeader()
    {
        var header = new PetalLaneHeader(7, 77);
        var data = PetalTurns.TurnData(header, 2, Atoms(11));
        var core = PetalTurns.EncodeTurnLane(2, data);
        var word = new byte[core.Length + PetalTurns.ExtraParity];
        core.CopyTo(word, 0);
        PetalTurns.EncodeExtension(2, core, word.AsSpan(core.Length));
        foreach (var n in new[] { 90, 97, 106 })
        {
            var cells = PetalTurns.CarrierOrder(2).Take(4 * n).ToArray();
            var initial = new double[cells.Length * 4];
            var final = new double[initial.Length];
            Assert.Null(PetalTurns.RecoverSpill(2, header, cells, final, initial.ToArray()));
            for (var i = 0; i < cells.Length; i++)
            {
                var winner = PetalTurns.CarrierPosition(word, i);
                initial[4 * i + (winner ^ 1)] = 4.0;
                final[4 * i + (winner ^ 1)] = 2.0;
                initial[4 * i + winner] = final[4 * i + winner] = 1.0;
            }

            Assert.Null(PetalTurns.RecoverCentered(2, header, cells, final));
            var result = PetalTurns.RecoverSpill(2, header, cells, final, initial.ToArray());
            Assert.NotNull(result);
            Assert.Equal(data, result.Data);
            Assert.Equal((n - PetalTurns.TurnDataLength) / 4, result.Erasures);
            Assert.Null(PetalTurns.RecoverSpill(2, header with { Frame = 78 }, cells, final, initial.ToArray()));

            // A single outlier leaves a decodable word but fails the consistency gate.
            final[PetalTurns.CarrierPosition(word, 0)] += 10.0;
            var adjusted = final.Zip(initial, static (f, i) => 1.875 * f - 0.875 * i).ToArray();
            Assert.NotNull(PetalTurns.RecoverCentered(2, header, cells, adjusted));
            Assert.Null(PetalTurns.RecoverSpill(2, header, cells, final, initial.ToArray()));
        }
    }

    [Fact]
    public void Rotated720pCaptureRecoversTurnsFromTheSameSamples()
    {
        // Rotated older-phone camera, qualification trial 229.
        const ushort frame = 36854;
        var payload = Enumerable.Range(0, 900)
            .Select(static i => (byte)(unchecked((uint)i * 2_654_435_761u) >> 11)).ToArray();
        var encoder = new PetalStreamEncoder(payload, 2);
        var source = Rendered(encoder.Cells(frame));
        var config = PetalCaptureConfig.Legacy() with
        {
            Seed = 230, RotationDeg = 150.52497788783896, TiltXDeg = 9.921043494987096,
            TiltYDeg = -4.363714116533989, ShiftX = 0.01639777116753753,
            ShiftY = 0.012410679201213963, GradientDeg = 332.30781561443496,
        };
        var image = PetalCaptureSimulator.Capture(source, PetalCaptureSimulator.FitToFrame(config, 4.0));
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success);
        var turns = PetalTurns.ReadTurns(image, decoded.Frame);
        var expected = encoder.LaneData(frame).Turns;
        (int Corrected, int Erasures)[] counts = [(19, 9), (22, 9), (7, 0), (10, 0)];
        for (var sector = 0; sector < turns.Length; sector++)
        {
            var read = turns[sector];
            Assert.NotNull(read);
            Assert.Equal(expected[sector], read.Data);
            Assert.Equal(counts[sector], (read.Corrected, read.Erasures));
        }
    }

    [Fact]
    public void MissingParityNeverCountsAsAnObservedErasure()
    {
        var header = new PetalLaneHeader(8, 11);
        var data = PetalTurns.TurnData(header, 0, Atoms(42));
        var core = PetalTurns.EncodeTurnLane(0, data);
        // 14 spare bytes give 36 usable checks. Four erasures leave 17
        // unknown errors. Nine leave 12, fitting the extended code.
        var word = new byte[core.Length + 14];
        core.CopyTo(word, 0);
        PetalTurns.EncodeExtension(0, core, word.AsSpan(core.Length));
        var confidence = Enumerable.Repeat(1.0, word.Length).ToArray();
        for (var i = 0; i < 21; i++)
        {
            word[55 + i] ^= 0xF3;
            confidence[55 + i] = 0.0;
        }

        var result = PetalTurns.DecodeTurnWord(0, header, word, confidence);
        Assert.NotNull(result);
        Assert.Equal(data, result.Data);
        Assert.Equal(21, result.Corrected);
        Assert.Equal(9, result.Erasures);
    }

    [Fact]
    public void CarriersShowTheCodewordTwoBitsAtATime()
    {
        var fields = Enumerable.Range(0, PetalLayout.Sectors)
            .Select(static s => PetalLanes.EncodeLane(
                PetalLanes.Field(s),
                Enumerable.Range(0, PetalLanes.FieldDataLength).Select(b => unchecked((byte)((b * 13) ^ s))).ToArray()))
            .ToArray();
        var cells = PetalFrameCells.FromWords(new byte[PetalLanes.DWordLength], fields);
        Assert.All(cells.Turns, static turn => Assert.Equal(0, turn));
        var words = Enumerable.Range(0, PetalLayout.Sectors)
            .Select(static s => PetalTurns.EncodeTurnLane(s, PetalTurns.TurnData(new PetalLaneHeader(1, 2), s, Atoms((byte)s))))
            .ToArray();
        cells.SetTurns(words);
        for (var sector = 0; sector < words.Length; sector++)
        {
            Assert.Equal(words[sector], cells.TurnWord(sector));
            var chosen = PetalTurns.Carriers(cells.Petals, sector);
            Assert.NotNull(chosen);
            for (var j = 0; j < chosen.Length; j++)
                Assert.Equal(PetalTurns.CarrierPosition(words[sector], j), cells.Turns[chosen[j]]);
        }

        // dark petals and lit petals beyond the carriers stay unturned
        var carried = Enumerable.Range(0, PetalLayout.Sectors)
            .Sum(s => AllCarriers(cells, s).Count(cell => cells.Turns[cell] != 0));
        var turned = cells.Turns.Count(static turn => turn != 0);
        Assert.Equal(carried, turned);
        Assert.True(turned > PetalLayout.Sectors * PetalTurns.TurnCarriers * 6 / 10, $"{turned} turned petals");
    }

    [Fact]
    public void ATurnedPetalStaysOutOfItsNeighboursSamplingDiscs()
    {
        // the nearest petal centres (radially adjacent cells) are 11 units apart; a petal reaches
        // its half-length from its centre whichever way it is turned
        var nearest = double.MaxValue;
        for (var near = 0; near < PetalTurns.ReaderTables.NearCells.Length; near++)
            nearest = Math.Min(nearest, double.Hypot(PetalTurns.ReaderTables.NearAlong[near], PetalTurns.ReaderTables.NearAcross[near]));
        Assert.True(Math.Abs(nearest - 11.0) < 1e-9, $"{nearest}");
        Assert.True(nearest > PetalLayout.PetalHalfLength + PetalLayout.PetalRadius, $"{nearest}");
    }

    [Fact]
    public void ACleanRenderReadsEveryTurnLaneAndSkipsWhatItIsTold()
    {
        var truth = Stream.LaneData(6);
        var image = CleanSix.Value;
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, decoded.Error.ToString());
        Assert.Equal("D0123", decoded.Frame.Lanes);
        var turns = PetalTurns.ReadTurns(image, decoded.Frame, [false, false, false, false]);
        for (var sector = 0; sector < turns.Length; sector++)
        {
            var result = turns[sector];
            Assert.True(result is not null, $"turn lane {sector}");
            Assert.Equal(truth.Turns[sector], result.Data);
            Assert.Equal(0, result.Corrected);
        }

        turns = PetalTurns.ReadTurns(image, decoded.Frame, [true, false, true, true]);
        Assert.Equal([false, true, false, false], turns.Select(static turn => turn is not null));
        // a sector whose field lane did not decode has no turn lane
        var fields = decoded.Frame.Fields.ToArray();
        fields[2] = null;
        turns = PetalTurns.ReadTurns(image, WithFields(decoded.Frame, fields));
        Assert.True(turns[2] is null && turns[3] is not null);
    }

    [Fact]
    public void AModernCameraReadsTheTurnLanes()
    {
        var truth = Stream.LaneData(9);
        var source = Rendered(Stream.Cells(9));
        foreach (var (seed, rotation) in new[] { (1UL, 17.0), (2UL, 205.0) })
        {
            var config = PetalCaptureSimulator.FitToFrame(
                PetalCaptureConfig.Modern() with { RotationDeg = rotation, TiltXDeg = 8.0, Seed = seed },
                4.0);
            var image = PetalCaptureSimulator.Capture(source, config);
            var decoded = PetalDecoder.Decode(image);
            Assert.True(decoded.Success, $"seed {seed}: {decoded.Error}");
            var turns = PetalTurns.ReadTurns(image, decoded.Frame);
            for (var sector = 0; sector < turns.Length; sector++)
            {
                if (decoded.Frame.Fields[sector] is null)
                    continue;
                var turn = turns[sector];
                Assert.True(turn is not null && truth.Turns[sector].AsSpan().SequenceEqual(turn.Data), $"seed {seed} sector {sector}");
            }
        }
    }

    [Fact]
    public void UnturnedPetalsNeverPassForATurnLane()
    {
        var cells = Stream.Cells(3);
        Array.Clear(cells.Turns);
        var image = Rendered(cells).ToLuma();
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, $"the field lanes read without turns: {decoded.Error}");
        Assert.Equal("D0123", decoded.Frame.Lanes);
        Assert.All(PetalTurns.ReadTurns(image, decoded.Frame), static turn => Assert.Null(turn));
    }

    [Fact]
    public void TemplatesHoldAUnitPetalAndKernelsTellTheTurnsApart()
    {
        double Sharp(double along, double across) => PetalTurns.TurnTemplate(0, along, across);
        Assert.True(Sharp(0.0, 0.0) > 0.99);
        Assert.True(Sharp(0.0, 6.0) < 0.05 && Sharp(8.5, 0.0) < 0.01);
        Assert.True(Sharp(4.5, 0.0) > Sharp(0.0, 3.4));
        const int block = PetalTurns.TurnPositions * 169;
        for (var blur = 0; blur < PetalTurns.TurnBlurs.Count; blur++)
        {
            var kernels = PetalTurns.ReaderTables.Kernels.AsSpan(blur * block, block);
            for (var position = 0; position < PetalTurns.TurnPositions; position++)
            {
                // a window showing exactly the petal at turn k picks turn k
                var (decided, lead) = PetalTurns.Decide(kernels.Slice(position * 169, 169), kernels);
                Assert.Equal(position, decided);
                Assert.True(lead > 0.0, $"blur {blur} position {position}");
            }
        }
    }

    [Fact]
    public void ObservedTurnsOfACleanRenderAreTheDrawnTurns()
    {
        var cells = Stream.Cells(6);
        var image = CleanSix.Value;
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, decoded.Error.ToString());
        var observed = PetalTurns.ObservedTurns(image, decoded.Frame);
        Assert.NotNull(observed);
        Assert.Contains(observed.Blur, PetalTurns.TurnBlurs.Take(3));
        Assert.InRange(observed.Carriers.Count, 4 * 360, 4 * 424);
        // sector by sector in carrier order, every one at its drawn turn
        var expected = Enumerable.Range(0, PetalLayout.Sectors).SelectMany(s => AllCarriers(cells, s));
        Assert.Equal(expected, observed.Carriers.Select(static carrier => carrier.Cell));
        Assert.All(observed.Carriers, carrier => Assert.Equal(cells.Turns[carrier.Cell], carrier.Position));
        Assert.All(observed.Carriers, static carrier => Assert.True(carrier.Lead > 0.0));
        // a frame without field lanes has nothing to observe
        Assert.Null(PetalTurns.ObservedTurns(image, WithFields(decoded.Frame, new PetalLaneResult?[PetalLayout.Sectors])));
        Assert.All(PetalTurns.ReadTurns(image, WithFields(decoded.Frame, new PetalLaneResult?[PetalLayout.Sectors])), static turn => Assert.Null(turn));
    }

    [Fact]
    public void GarbageImagesNeverThrowAndReadNothing()
    {
        var image = CleanSix.Value;
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, decoded.Error.ToString());
        // another image under the decoded pose: blank, noise, tiny or empty
        var noise = new PetalLuma(image.Width, image.Height);
        new Random(7).NextBytes(noise.Data);
        foreach (var other in new[] { new PetalLuma(image.Width, image.Height), noise, new PetalLuma(3, 2), new PetalLuma(0, 0) })
        {
            Assert.All(PetalTurns.ReadTurns(other, decoded.Frame), static turn => Assert.Null(turn));
            _ = PetalTurns.ObservedTurns(other, decoded.Frame);
        }
    }

    [Fact]
    public void ArgumentsAreValidated()
    {
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalTurns.CarrierOrder(4));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalTurns.Carriers(new bool[PetalLayout.FieldCells], -1));
        Assert.Throws<ArgumentException>(() => PetalTurns.Carriers(new bool[10], 0));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalTurns.TurnFirstId(0, 4));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalTurns.TurnWhitening(4));
        Assert.Throws<ArgumentOutOfRangeException>(() => PetalTurns.TurnTemplate(6, 0.0, 0.0));
        Assert.Throws<ArgumentException>(() => PetalTurns.TurnData(new PetalLaneHeader(1, 2), 0, new byte[63]));
        Assert.Throws<ArgumentException>(() => PetalTurns.EncodeTurnLane(0, new byte[PetalTurns.TurnDataLength - 1]));
        Assert.False(PetalTurns.TryDecodeTurnLane(0, new byte[PetalTurns.TurnWordLength - 1], [], out _, out _));
        Assert.Null(PetalTurns.TurnPacket(new PetalLaneHeader(1, 2), 4, new byte[PetalTurns.TurnDataLength]));
        Assert.Null(PetalTurns.TurnPacket(new PetalLaneHeader(1, 2), 0, new byte[PetalTurns.TurnDataLength - 1]));
        var image = CleanSix.Value;
        var decoded = PetalDecoder.Decode(image);
        Assert.True(decoded.Success, decoded.Error.ToString());
        Assert.Throws<ArgumentException>(() => PetalTurns.ReadTurns(image, decoded.Frame, [false, false]));
        Assert.Equal(PetalTurns.TurnWhitening(1), PetalTurns.TurnWhitening(1));
        Assert.NotSame(PetalTurns.TurnWhitening(1), PetalTurns.TurnWhitening(1));
    }
}
