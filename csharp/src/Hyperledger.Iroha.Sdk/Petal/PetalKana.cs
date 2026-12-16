using System.Buffers;
using System.Buffers.Binary;
using System.Diagnostics.CodeAnalysis;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Intrinsics;

namespace Hyperledger.Iroha.Petal;

/// <summary>One of the four kana lanes of a card, in decode order (see <see cref="PetalKana"/>).</summary>
public enum PetalKanaLane
{
    /// <summary>The light or dark tiles of the band above the square: RS(37, 20), one atom.</summary>
    P0,

    /// <summary>The katakana of the band above the square: RS(149, 116), seven atoms.</summary>
    K0,

    /// <summary>The light or dark tiles of the band below the square: RS(37, 20), one atom.</summary>
    P1,

    /// <summary>The katakana of the band below the square: RS(149, 116), seven atoms.</summary>
    K1,
}

/// <summary>What one katakana tile shows.</summary>
/// <param name="Glyph">Glyph (symbol), 0 to 15 (see <see cref="PetalGlyphs.GlyphChars"/>).</param>
/// <param name="Light">
/// Light (light fill, glyph in ink) or dark (black, glyph shaded from pink to ice by row).
/// </param>
public readonly record struct PetalKanaSymbol(byte Glyph, bool Light);

/// <summary>A kana lane read from a capture, with the header (stream tag and frame) its check matched.</summary>
public sealed class PetalKanaResult : IEquatable<PetalKanaResult>
{
    internal PetalKanaResult(PetalLaneResult result, PetalLaneHeader header)
    {
        Result = result;
        Header = header;
    }

    /// <summary>The lane data (atoms and check), with the Reed–Solomon counters.</summary>
    public PetalLaneResult Result { get; }

    /// <summary>The header the check matched: the square's frame, or the frame after or before it.</summary>
    public PetalLaneHeader Header { get; }

    /// <inheritdoc />
    public bool Equals(PetalKanaResult? other) => other is not null && Header == other.Header && Result.Equals(other.Result);

    /// <inheritdoc />
    public override bool Equals(object? obj) => Equals(obj as PetalKanaResult);

    /// <inheritdoc />
    public override int GetHashCode() => HashCode.Combine(Result, Header);
}

/// <summary>What a band reader decided for one data tile (see <see cref="PetalKana.ObserveBand"/>).</summary>
/// <param name="Tile">Index into <see cref="PetalLayout.KanaTiles"/>.</param>
/// <param name="Light">Decided polarity.</param>
/// <param name="LightMargin">How far the tile's mean level lay from the threshold, in half-contrasts.</param>
/// <param name="Glyph">Decided glyph, 0 to 15.</param>
/// <param name="GlyphLead">How far the glyph's correlation led the runner-up's.</param>
public readonly record struct PetalTileReading(int Tile, bool Light, double LightMargin, byte Glyph, double GlyphLead);

/// <summary>What a band reader saw of one band (see <see cref="PetalKana.ObserveBand"/>).</summary>
public sealed class PetalBandReading
{
    internal PetalBandReading(double blur, int pilots, PetalTileReading?[] tiles)
    {
        Blur = blur;
        Pilots = pilots;
        Tiles = Array.AsReadOnly(tiles);
    }

    /// <summary>The blur (Gaussian σ in canvas units) the pilots chose.</summary>
    public double Blur { get; }

    /// <summary>Pilots found.</summary>
    public int Pilots { get; }

    /// <summary>Every data tile of the band in data order, or <see langword="null"/> for a tile that was not read.</summary>
    public IReadOnlyList<PetalTileReading?> Tiles { get; }
}

/// <summary>
/// The kana layer: data in the katakana tiles of the bands above and below the square.
/// </summary>
/// <remarks>
/// <para>
/// The card (<see cref="PetalLayout.CardHeight"/>) is the square code with a band of katakana tiles
/// above and below it, in the part of an upright phone's camera frame that the square leaves
/// unused. Each band holds <see cref="PetalLayout.KanaBandTiles"/> tiles
/// (<see cref="PetalLayout.KanaTiles"/>); eight are pilots with fixed symbols
/// (<see cref="PetalLayout.KanaPilotSymbols"/>) and the other <see cref="KanaDataTiles"/> carry two
/// lanes:
/// </para>
/// <list type="table">
/// <listheader><term>lane</term><description>cells / codeword / data / parity</description></listheader>
/// <item><term>P0, P1 (polarity)</term><description>296 data tiles × 1 bit (light or dark) / 37 B / 20 B / 17 B</description></item>
/// <item><term>K0, K1 (glyph)</term><description>298 data tiles × 4 bits (one of sixteen katakana) / 149 B / 116 B / 33 B</description></item>
/// </list>
/// <para>
/// A light tile has a glyph in ink. A dark tile has a coloured glyph on black, shaded from pink to ice by row.
/// Data tile <c>i</c> of a band (its tiles that are not pilots, in reading order) shows bit
/// <c>i</c> of the band's polarity codeword (most significant bit first; the last two data tiles,
/// beyond the codeword, are light) and nibble <c>i</c> of its glyph codeword (the high nibble of
/// byte <c>i / 2</c> for even <c>i</c>).
/// </para>
/// <para>
/// Every kana lane is one Reed–Solomon codeword, XOR-whitened: fountain atoms from their own repair
/// range (<see cref="KanaIdBase"/>, see <see cref="KanaFirstId"/>) and a CRC-32C check that binds
/// them to the stream tag, the frame and the lane (<see cref="KanaCheck"/>). The lanes have no
/// header: a reader takes the frame from the square's lanes and also tries the neighbouring
/// frames, because a rolling shutter or a stale frame can show a band from the frame before or
/// after the square.
/// </para>
/// <para>
/// <see cref="ReadKana"/> reads the bands of a decoded capture. The square's pose, extended beyond
/// the square, places every tile; each band's pilots are found by a small search around their
/// places, and an affine correction fitted to their offsets moves every tile of the band. The
/// pilots also pick the blur of the glyph templates and the levels that tell light tiles from dark
/// ones. Each data tile then takes the polarity its mean level shows and the glyph whose template
/// correlates best with its samples. The reader repeats the reference's IEEE double operations in
/// the same order; its templates are built once, on first use, and its buffers are reused, so a read
/// allocates next to nothing.
/// </para>
/// </remarks>
public static class PetalKana
{
    /// <summary>Data tiles of each band.</summary>
    public const int KanaDataTiles = PetalLayout.KanaBandTiles - PetalLayout.KanaPilots;

    /// <summary>Codeword length of a glyph lane in bytes (two data tiles per byte).</summary>
    public const int KanaGlyphWordLength = KanaDataTiles / 2;

    /// <summary>Parity bytes of a glyph lane.</summary>
    public const int KanaGlyphParityLength = 33;

    /// <summary>Atoms carried by each glyph lane.</summary>
    public const int KanaGlyphAtoms = 7;

    /// <summary>Codeword length of a polarity lane in bytes (eight data tiles per byte).</summary>
    public const int KanaPolarityWordLength = KanaDataTiles / 8;

    /// <summary>Parity bytes of a polarity lane.</summary>
    public const int KanaPolarityParityLength = 17;

    /// <summary>Atoms carried by each polarity lane.</summary>
    public const int KanaPolarityAtoms = 1;

    /// <summary>Bytes of the check that closes a kana lane's data.</summary>
    public const int KanaCheckLength = 4;

    /// <summary>
    /// Fountain id of the first kana atom of frame 0, just above the turn lanes' range
    /// (<c>2³¹ + 2²⁰</c>).
    /// </summary>
    public const uint KanaIdBase = PetalTurns.TurnIdBase + (1u << 20);

    /// <summary>Samples per tile side: points <c>(i + ½) · 25 / 12</c> units from the tile's top-left corner.</summary>
    public const int KanaGrid = 12;

    /// <summary>Samples per tile side in the coarse pilot search: points <c>(i + ½) · 25 / 6</c>.</summary>
    public const int KanaCoarseGrid = 6;

    /// <summary>Kana atom ids reserved per frame (eight per band).</summary>
    private const uint KanaIdsPerFrame = 16;

    /// <summary>Step of the coarse pilot search in canvas units.</summary>
    private const double CoarseStep = 2.0;

    /// <summary>A pilot whose coarse correlation is below this is not followed further.</summary>
    private const double PilotCoarseMin = 0.35;

    /// <summary>A pilot whose final correlation is below this is not used.</summary>
    private const double PilotMin = 0.5;

    private const int Bands = PetalLayout.KanaBands;

    private const int Pilots = PetalLayout.KanaPilots;

    private static readonly double[] KanaBlurValues = [1.0, 1.6, 2.4, 3.4, 4.8];
    private static readonly PetalKanaLane[] LaneValues = [PetalKanaLane.P0, PetalKanaLane.K0, PetalKanaLane.P1, PetalKanaLane.K1];
    private static readonly PetalReedSolomon PolarityCode = new(KanaPolarityParityLength);
    private static readonly PetalReedSolomon GlyphCode = new(KanaGlyphParityLength);
    private static readonly byte[][] Whitenings = BuildWhitenings();
    private static readonly double[] RefineCoarse = [1.0];
    private static readonly double[] RefineFine = [1.0, 0.5, 0.25];

    /// <summary>The four kana lanes in decode order: <c>P0</c>, <c>K0</c>, <c>P1</c>, <c>K1</c>.</summary>
    public static IReadOnlyList<PetalKanaLane> Lanes { get; } = Array.AsReadOnly(LaneValues);

    /// <summary>
    /// Gaussian blurs (σ in canvas units) of the glyph templates, sharpest first; the pilots pick one
    /// per band.
    /// </summary>
    public static IReadOnlyList<double> KanaBlurs { get; } = Array.AsReadOnly(KanaBlurValues);

    /// <summary>The polarity (<paramref name="glyph"/> false) or glyph lane of <paramref name="band"/>.</summary>
    /// <param name="band">Band: 0 above the square, 1 below it.</param>
    /// <param name="glyph">Whether to name the glyph lane rather than the polarity lane.</param>
    /// <returns>The lane.</returns>
    public static PetalKanaLane Lane(int band, bool glyph)
    {
        if ((uint)band >= Bands)
            throw new ArgumentOutOfRangeException(nameof(band), "A band is 0 (above the square) or 1 (below it).");
        return (PetalKanaLane)(2 * band + (glyph ? 1 : 0));
    }

    /// <summary>The band of <paramref name="lane"/>: 0 above the square, 1 below it.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>0 or 1.</returns>
    public static int Band(PetalKanaLane lane) => (int)CheckLane(lane) / 2;

    /// <summary>Whether <paramref name="lane"/> carries the tiles' katakana (<c>K</c>) rather than their polarity (<c>P</c>).</summary>
    /// <param name="lane">The lane.</param>
    /// <returns><see langword="true"/> for <c>K0</c> and <c>K1</c>.</returns>
    public static bool IsGlyph(PetalKanaLane lane) => (int)CheckLane(lane) % 2 == 1;

    /// <summary>Codeword length of <paramref name="lane"/> in bytes.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>37 for a polarity lane, 149 for a glyph lane.</returns>
    public static int WordLength(PetalKanaLane lane) => IsGlyph(lane) ? KanaGlyphWordLength : KanaPolarityWordLength;

    /// <summary>Parity bytes of <paramref name="lane"/>.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>17 for a polarity lane, 33 for a glyph lane.</returns>
    public static int ParityLength(PetalKanaLane lane) => IsGlyph(lane) ? KanaGlyphParityLength : KanaPolarityParityLength;

    /// <summary>Data bytes of <paramref name="lane"/>: the atoms, then their check.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>20 for a polarity lane, 116 for a glyph lane.</returns>
    public static int DataLength(PetalKanaLane lane) => WordLength(lane) - ParityLength(lane);

    /// <summary>Atoms carried by <paramref name="lane"/>.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>1 for a polarity lane, 7 for a glyph lane.</returns>
    public static int Atoms(PetalKanaLane lane) => IsGlyph(lane) ? KanaGlyphAtoms : KanaPolarityAtoms;

    /// <summary>The byte that names <paramref name="lane"/> in its check: <c>0x10 | band &lt;&lt; 1 | kind</c> (polarity 0, glyph 1).</summary>
    /// <param name="lane">The lane.</param>
    /// <returns><c>0x10</c> to <c>0x13</c>.</returns>
    public static byte Code(PetalKanaLane lane) => (byte)(0x10 | (int)CheckLane(lane));

    /// <summary>The lane's name in reports: <c>P0</c>, <c>K0</c>, <c>P1</c> or <c>K1</c>.</summary>
    /// <param name="lane">The lane.</param>
    /// <returns>The two-character name.</returns>
    public static string Name(PetalKanaLane lane) => CheckLane(lane) switch
    {
        PetalKanaLane.P0 => "P0",
        PetalKanaLane.K0 => "K0",
        PetalKanaLane.P1 => "P1",
        _ => "K1",
    };

    /// <summary>
    /// The whitening sequence of <paramref name="lane"/>: one byte per codeword byte from a
    /// <see cref="PetalXorshift32"/> seeded <c>0x504F4C30 + band</c> ("POL0", "POL1") for polarity
    /// and <c>0x4B414E30 + band</c> ("KAN0", "KAN1") for glyphs.
    /// </summary>
    /// <param name="lane">The lane.</param>
    /// <returns>A fresh copy of the <see cref="WordLength"/>-byte sequence.</returns>
    public static byte[] Whitening(PetalKanaLane lane) => (byte[])Whitenings[(int)CheckLane(lane)].Clone();

    /// <summary>
    /// Fountain id of the first atom <paramref name="lane"/> carries in <paramref name="frame"/>:
    /// <c>KanaIdBase + 16 · frame + 8 · band</c>, plus 7 for the polarity lane (the glyph lane's seven
    /// atoms come first).
    /// </summary>
    /// <param name="frame">Frame counter.</param>
    /// <param name="lane">The lane.</param>
    /// <returns>The id.</returns>
    public static uint KanaFirstId(ushort frame, PetalKanaLane lane)
    {
        var slot = IsGlyph(lane) ? 0u : KanaGlyphAtoms;
        return KanaIdBase + frame * KanaIdsPerFrame + (uint)Band(lane) * 8 + slot;
    }

    /// <summary>
    /// The check of a kana lane: CRC-32C over the stream tag, the frame (big-endian), the lane's
    /// <see cref="Code"/> and the atoms.
    /// </summary>
    /// <param name="header">The stream tag and frame the lane is bound to.</param>
    /// <param name="lane">The lane.</param>
    /// <param name="atoms">The atoms.</param>
    /// <returns>The check.</returns>
    public static uint KanaCheck(PetalLaneHeader header, PetalKanaLane lane, ReadOnlySpan<byte> atoms)
    {
        var code = Code(lane);
        var length = 4 + atoms.Length;
        Span<byte> bytes = length <= 256 ? stackalloc byte[length] : new byte[length];
        bytes[0] = header.Tag;
        BinaryPrimitives.WriteUInt16BigEndian(bytes[1..], header.Frame);
        bytes[3] = code;
        atoms.CopyTo(bytes[4..]);
        return PetalCrc32C.Compute(bytes);
    }

    /// <summary>The data of a kana lane: the atoms followed by their <see cref="KanaCheck"/> (big-endian).</summary>
    /// <param name="header">The stream tag and frame the lane is bound to.</param>
    /// <param name="lane">The lane.</param>
    /// <param name="atoms">The lane's <see cref="Atoms"/> atoms, 16 bytes each.</param>
    /// <returns><see cref="DataLength"/> bytes.</returns>
    /// <exception cref="ArgumentException"><paramref name="atoms"/> is not the lane's atom count long.</exception>
    public static byte[] KanaData(PetalLaneHeader header, PetalKanaLane lane, ReadOnlySpan<byte> atoms)
    {
        if (atoms.Length != Atoms(lane) * PetalLanes.AtomLength)
            throw new ArgumentException("A kana lane carries its atom count of 16-byte atoms.", nameof(atoms));
        var data = new byte[DataLength(lane)];
        atoms.CopyTo(data);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(atoms.Length), KanaCheck(header, lane, atoms));
        return data;
    }

    /// <summary>The atoms of kana lane data whose check matches <paramref name="header"/> and <paramref name="lane"/>.</summary>
    /// <param name="header">The stream tag and frame to check against.</param>
    /// <param name="lane">The lane the data was read from.</param>
    /// <param name="data">Decoded kana lane data.</param>
    /// <returns>The atoms with their ids, or <see langword="null"/> for a wrong length or a check that does not match.</returns>
    public static PetalAtomPacket? KanaPacket(PetalLaneHeader header, PetalKanaLane lane, ReadOnlySpan<byte> data)
    {
        if (!Checks(header, lane, data))
            return null;
        var atoms = new byte[Atoms(lane)][];
        for (var i = 0; i < atoms.Length; i++)
            atoms[i] = data.Slice(i * PetalLanes.AtomLength, PetalLanes.AtomLength).ToArray();
        return PetalAtomPacket.Owned(header, KanaFirstId(header.Frame, lane), atoms);
    }

    /// <summary>Encodes kana lane data into the transmitted (whitened) codeword.</summary>
    /// <param name="lane">The lane.</param>
    /// <param name="data">Exactly <see cref="DataLength"/> bytes.</param>
    /// <returns>The transmitted <see cref="WordLength"/>-byte codeword.</returns>
    /// <exception cref="ArgumentException">The data length does not match the lane.</exception>
    public static byte[] EncodeKanaLane(PetalKanaLane lane, ReadOnlySpan<byte> data)
    {
        if (data.Length != DataLength(lane))
            throw new ArgumentException("Kana lane data length mismatch.", nameof(data));
        var word = new byte[WordLength(lane)];
        data.CopyTo(word);
        CodeOf(lane).EncodeParity(data, word.AsSpan(data.Length));
        var whitening = Whitenings[(int)lane];
        for (var i = 0; i < word.Length; i++)
            word[i] ^= whitening[i];
        return word;
    }

    /// <summary>
    /// Decodes a transmitted kana codeword, also reporting how many byte positions the Reed–Solomon
    /// decoder rewrote. The check is not verified here (see <see cref="KanaPacket"/>).
    /// </summary>
    /// <param name="lane">The lane.</param>
    /// <param name="transmitted">The received, still whitened codeword.</param>
    /// <param name="erasures">Byte positions the caller distrusts.</param>
    /// <param name="data">The lane data on success.</param>
    /// <param name="corrected">The errata count on success (0 for a clean word).</param>
    /// <returns>
    /// <see langword="false"/> when the word has the wrong length, the erasure list is invalid, or
    /// the word is uncorrectable.
    /// </returns>
    public static bool TryDecodeKanaLane(
        PetalKanaLane lane,
        ReadOnlySpan<byte> transmitted,
        ReadOnlySpan<int> erasures,
        [NotNullWhen(true)] out byte[]? data,
        out int corrected)
    {
        data = null;
        corrected = 0;
        if (transmitted.Length != WordLength(lane))
            return false;
        Span<byte> word = stackalloc byte[transmitted.Length];
        var whitening = Whitenings[(int)lane];
        for (var i = 0; i < word.Length; i++)
            word[i] = (byte)(transmitted[i] ^ whitening[i]);
        if (!CodeOf(lane).TryDecode(word, erasures, out corrected))
            return false;
        data = word[..DataLength(lane)].ToArray();
        return true;
    }

    /// <summary>The symbols of every tile: the pilots' fixed symbols, every data tile light with glyph 0.</summary>
    /// <returns>A fresh array of <see cref="PetalLayout.KanaTileCount"/> symbols in tile order.</returns>
    public static PetalKanaSymbol[] PilotSymbols()
    {
        var symbols = new PetalKanaSymbol[PetalLayout.KanaTileCount];
        FillPilotSymbols(symbols);
        return symbols;
    }

    /// <summary>
    /// Shows the transmitted codewords of <paramref name="band"/> on its data tiles:
    /// <paramref name="polarity"/> (37 bytes) and <paramref name="glyphs"/> (149 bytes). Data tile
    /// <c>i</c> shows bit <c>i</c> of the polarity codeword (the last two tiles, beyond it, are
    /// light) and nibble <c>i</c> of the glyph codeword.
    /// </summary>
    /// <param name="symbols">The symbols of every tile, in tile order.</param>
    /// <param name="band">Band, 0 or 1.</param>
    /// <param name="polarity">The band's transmitted polarity codeword.</param>
    /// <param name="glyphs">The band's transmitted glyph codeword.</param>
    /// <exception cref="ArgumentException">A length is wrong.</exception>
    public static void SetKanaSymbols(Span<PetalKanaSymbol> symbols, int band, ReadOnlySpan<byte> polarity, ReadOnlySpan<byte> glyphs)
    {
        CheckSymbols(symbols.Length, nameof(symbols));
        var data = DataTiles(band);
        if (polarity.Length != KanaPolarityWordLength)
            throw new ArgumentException("A polarity codeword is 37 bytes.", nameof(polarity));
        if (glyphs.Length != KanaGlyphWordLength)
            throw new ArgumentException("A glyph codeword is 149 bytes.", nameof(glyphs));
        for (var i = 0; i < data.Length; i++)
        {
            var light = i >= KanaPolarityWordLength * 8 || ((polarity[i / 8] >> (7 - i % 8)) & 1) == 1;
            var value = glyphs[i / 2];
            var glyph = (byte)(i % 2 == 0 ? value >> 4 : value & 0x0F);
            symbols[data[i]] = new PetalKanaSymbol(glyph, light);
        }
    }

    /// <summary>Packs the polarity codeword the data tiles of <paramref name="band"/> show.</summary>
    /// <param name="symbols">The symbols of every tile, in tile order.</param>
    /// <param name="band">Band, 0 or 1.</param>
    /// <returns>37 bytes.</returns>
    public static byte[] PolarityWord(ReadOnlySpan<PetalKanaSymbol> symbols, int band)
    {
        CheckSymbols(symbols.Length, nameof(symbols));
        var data = DataTiles(band);
        var word = new byte[KanaPolarityWordLength];
        for (var i = 0; i < KanaPolarityWordLength * 8; i++)
        {
            if (symbols[data[i]].Light)
                word[i / 8] |= (byte)(1 << (7 - i % 8));
        }

        return word;
    }

    /// <summary>Packs the glyph codeword the data tiles of <paramref name="band"/> show.</summary>
    /// <param name="symbols">The symbols of every tile, in tile order.</param>
    /// <param name="band">Band, 0 or 1.</param>
    /// <returns>149 bytes.</returns>
    public static byte[] GlyphWord(ReadOnlySpan<PetalKanaSymbol> symbols, int band)
    {
        CheckSymbols(symbols.Length, nameof(symbols));
        var data = DataTiles(band);
        var word = new byte[KanaGlyphWordLength];
        for (var i = 0; i < data.Length; i++)
        {
            var nibble = symbols[data[i]].Glyph & 0x0F;
            word[i / 2] |= (byte)(i % 2 == 0 ? nibble << 4 : nibble);
        }

        return word;
    }

    /// <summary>
    /// The template value of <paramref name="glyph"/> (a light or dark tile) under blur
    /// <paramref name="blur"/> (an index into <see cref="KanaBlurs"/>) at fine grid point
    /// <c>(i, j)</c>, mean-centred and scaled to unit length: what conformance tests compare an SDK's
    /// tables with.
    /// </summary>
    /// <param name="blur">Index into <see cref="KanaBlurs"/>.</param>
    /// <param name="glyph">Glyph, 0 to 15.</param>
    /// <param name="light">A light tile's template (the inside less the ink) rather than a dark tile's (the ink).</param>
    /// <param name="i">Grid column, 0 to 11.</param>
    /// <param name="j">Grid row, 0 to 11.</param>
    /// <returns>The template value.</returns>
    public static double TemplateProbe(int blur, int glyph, bool light, int i, int j)
    {
        if ((uint)blur >= (uint)KanaBlurValues.Length)
            throw new ArgumentOutOfRangeException(nameof(blur));
        CheckProbe(glyph, i, j, KanaGrid);
        var table = light ? ReaderTables.Light : ReaderTables.Dark;
        return table[ReaderTables.Offset(blur, glyph) + j * KanaGrid + i];
    }

    /// <summary>
    /// The coarse template value of <paramref name="glyph"/> (a light or dark tile) at coarse grid
    /// point <c>(i, j)</c>: the template under blur 3.4 at the <see cref="KanaCoarseGrid"/> points,
    /// mean-centred and scaled to unit length.
    /// </summary>
    /// <param name="glyph">Glyph, 0 to 15.</param>
    /// <param name="light">A light tile's template rather than a dark tile's.</param>
    /// <param name="i">Coarse grid column, 0 to 5.</param>
    /// <param name="j">Coarse grid row, 0 to 5.</param>
    /// <returns>The template value.</returns>
    public static double CoarseTemplateProbe(int glyph, bool light, int i, int j)
    {
        CheckProbe(glyph, i, j, KanaCoarseGrid);
        var table = light ? ReaderTables.CoarseLight : ReaderTables.CoarseDark;
        return table[glyph * ReaderTables.CoarsePoints + j * KanaCoarseGrid + i];
    }

    /// <summary>
    /// Reads the kana lanes of the bands not flagged in <paramref name="skip"/> of a capture whose
    /// square <paramref name="frame"/> decoded under <paramref name="header"/> (the stream tag and
    /// frame its lanes name).
    /// </summary>
    /// <remarks>
    /// At 5–7.5 pixels per glyph, first try a paired read at the square pose. A failed
    /// glyph word can reuse its samples to correct for nearby tiles and uneven blur.
    /// Both lanes must verify for the same frame or the full pilot search runs.
    /// Every decoded Reed–Solomon codeword must pass its <see cref="KanaCheck"/> under the
    /// header's frame, the frame after it or the frame before it (in that order). A failed
    /// polarity read can retry using light and dark levels fitted to the visible polarity tiles.
    /// A failed glyph read can retry with verified polarity, then resample the interiors or,
    /// at the strongest blur, suppress light from neighbouring tiles on the coarse grid.
    /// Both retries require the polarity lane's exact frame.
    /// Never throws on image content.
    /// </remarks>
    /// <param name="image">The luma plane <paramref name="frame"/> was decoded from.</param>
    /// <param name="frame">The decoded square.</param>
    /// <param name="header">The stream tag and frame the square's lanes name.</param>
    /// <param name="skip">Bands not to read (two flags, band 0 first); empty reads both.</param>
    /// <returns>Four results in <see cref="Lanes"/> order (<c>P0</c>, <c>K0</c>, <c>P1</c>, <c>K1</c>), <see langword="null"/> where no lane was read.</returns>
    /// <exception cref="ArgumentException"><paramref name="skip"/> is neither empty nor two flags long.</exception>
    public static PetalKanaResult?[] ReadKana(PetalLuma image, PetalDecodedFrame frame, PetalLaneHeader header, ReadOnlySpan<bool> skip = default)
    {
        ArgumentNullException.ThrowIfNull(image);
        ArgumentNullException.ThrowIfNull(frame);
        if (!skip.IsEmpty && skip.Length != Bands)
            throw new ArgumentException("Skip flags name the two bands.", nameof(skip));
        var results = new PetalKanaResult?[LaneValues.Length];
        var compact = CanReadCompact(frame.Pose);
        var reader = Reader.Lease();
        try
        {
            for (var band = 0; band < Bands; band++)
            {
                if (!skip.IsEmpty && skip[band])
                    continue;
                if (compact && reader.TryCompactBand(image, frame.Pose, header, band, results))
                    continue;
                reader.ReadBand(image, frame, header, band, results);
            }
        }
        finally
        {
            Reader.Return(reader);
        }

        return results;
    }

    /// <summary>
    /// What the full pilot search sees of band <paramref name="band"/> before any Reed–Solomon
    /// correction, for diagnostics.
    /// </summary>
    /// <param name="image">The luma plane <paramref name="frame"/> was decoded from.</param>
    /// <param name="frame">The decoded square.</param>
    /// <param name="band">Band, 0 or 1.</param>
    /// <returns>
    /// The band's readings, or <see langword="null"/> when fewer than two pilots are found or the
    /// pilots show no contrast between light and dark tiles.
    /// </returns>
    public static PetalBandReading? ObserveBand(PetalLuma image, PetalDecodedFrame frame, int band)
    {
        ArgumentNullException.ThrowIfNull(image);
        ArgumentNullException.ThrowIfNull(frame);
        if ((uint)band >= Bands)
            throw new ArgumentOutOfRangeException(nameof(band), "A band is 0 (above the square) or 1 (below it).");
        var reader = Reader.Lease();
        try
        {
            if (!reader.Observe(image, frame, band))
                return null;
            var data = DataTiles(band);
            var tiles = new PetalTileReading?[KanaDataTiles];
            for (var i = 0; i < tiles.Length; i++)
            {
                if (reader.TileRead[i])
                    tiles[i] = new PetalTileReading(data[i], reader.TileLight[i], reader.TileMargin[i], reader.TileGlyph[i], reader.TileLead[i]);
            }

            return new PetalBandReading(KanaBlurValues[reader.Blur], reader.FoundCount, tiles);
        }
        finally
        {
            Reader.Return(reader);
        }
    }

    /// <summary>Fills <paramref name="symbols"/> with the pilots' fixed symbols and every data tile light with glyph 0.</summary>
    internal static void FillPilotSymbols(Span<PetalKanaSymbol> symbols)
    {
        symbols.Fill(new PetalKanaSymbol(0, true));
        var pilots = PetalLayout.TilePilotTable;
        var fixedSymbols = PetalLayout.KanaPilotSymbolTable;
        for (var tile = 0; tile < pilots.Length; tile++)
        {
            if (pilots[tile] >= 0)
                symbols[tile] = fixedSymbols[pilots[tile]];
        }
    }

    /// <summary>
    /// The core schedule erases 0, ⅛, ¼, ⅓ and ½ of the parity count, with one extra
    /// attempt erasing 13 bytes for polarity. Ties keep the original byte order.
    /// </summary>
    internal static PetalKanaResult? DecodeKanaWord(PetalKanaLane lane, PetalLaneHeader header, ReadOnlySpan<byte> word, ReadOnlySpan<double> confidence)
    {
        ReadOnlySpan<int> schedule = IsGlyph(lane) ? [0, 4, 8, 11, 16] : [0, 2, 4, 5, 8, 13];
        return TryKanaWord(lane, header, word, confidence, schedule, exactFrame: false);
    }

    private static PetalKanaResult? TryKanaWord(PetalKanaLane lane, PetalLaneHeader header,
        ReadOnlySpan<byte> word, ReadOnlySpan<double> confidence, ReadOnlySpan<int> schedule, bool exactFrame)
    {
        var length = WordLength(lane);
        Span<int> order = stackalloc int[length];
        Span<byte> trial = stackalloc byte[length];
        var sorted = false;
        foreach (var erasures in schedule)
        {
            if (erasures > 0 && !sorted)
            {
                for (var i = 0; i < order.Length; i++)
                    order[i] = i;
                PetalMath.StableSortByKey(order, confidence);
                sorted = true;
            }

            var positions = order[..erasures];
            word.CopyTo(trial);
            foreach (var position in positions)
                trial[position] = 0;
            if (!TryDecodeKanaLane(lane, trial, positions, out var data, out var corrected))
                continue;
            for (var step = 0; step < (exactFrame ? 1 : 3); step++)
            {
                // the square's frame, the frame after it, the frame before it
                var frame = step switch
                {
                    0 => header.Frame,
                    1 => unchecked((ushort)(header.Frame + 1)),
                    _ => unchecked((ushort)(header.Frame - 1)),
                };
                var candidate = header with { Frame = frame };
                if (Checks(candidate, lane, data))
                    return new PetalKanaResult(new PetalLaneResult(data, corrected, positions.Length), candidate);
            }
        }

        return null;
    }

    /// <summary>Retry a failed polarity lane from its own observed tile means. A poorly
    /// placed pilot can bias the first read even when the light and dark tiles are distinct.</summary>
    internal static PetalKanaResult? RecoverPolarity(int band, PetalLaneHeader header,
        ReadOnlySpan<bool> read, ReadOnlySpan<double> levels)
    {
        const int bits = KanaPolarityWordLength * 8;
        Span<double> seen = stackalloc double[bits];
        var count = 0;
        for (var i = 0; i < bits; i++)
        {
            if (read[i])
                seen[count++] = levels[i];
        }

        if (count == 0)
            return null;
        var threshold = PetalDecoder.TwoMeans(seen[..count]);
        Span<byte> word = stackalloc byte[KanaPolarityWordLength];
        Span<double> confidence = stackalloc double[KanaPolarityWordLength];
        word.Clear();
        confidence.Fill(double.MaxValue);
        for (var i = 0; i < bits; i++)
        {
            if (!read[i])
            {
                confidence[i / 8] = 0.0;
                continue;
            }
            if (levels[i] > threshold)
                word[i / 8] |= (byte)(128 >> (i % 8));
            confidence[i / 8] = PetalMath.Min(confidence[i / 8], Math.Abs(levels[i] - threshold));
        }

        return TryKanaWord(Lane(band, false), header, word, confidence, [0, 7, 13], exactFrame: false);
    }

    /// <summary>Gate on the RMS of the two projected glyph dimensions at the square centre.</summary>
    internal static bool CanReadCompact(PetalPose pose)
    {
        const double c = PetalLayout.Center;
        const double half = PetalLayout.KanaGlyphBox / 2;
        pose.Apply(c - half, c, out var lx, out var ly);
        pose.Apply(c + half, c, out var rx, out var ry);
        pose.Apply(c, c - half, out var tx, out var ty);
        pose.Apply(c, c + half, out var bx, out var by);
        var width2 = (rx - lx) * (rx - lx) + (ry - ly) * (ry - ly);
        var height2 = (bx - tx) * (bx - tx) + (by - ty) * (by - ty);
        return width2 + height2 is >= 50 and <= 112.5;
    }

    /// <summary>The table bounds the absolute sum for any byte samples within Int32.
    /// Score all 16 glyphs in parallel, retaining the first maximum on ties.</summary>
    internal static (byte Glyph, double Probability) CompactGlyph(ReadOnlySpan<byte> taps, int pedestal, bool light, byte mask)
    {
        var rows = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Values).Slice(light ? 41 : 0, 41);
        return CompactChoice(CompactScores(taps, pedestal, mask, rows));
    }

    private static Vector512<int> CompactScores(ReadOnlySpan<byte> taps, int pedestal, byte mask,
        ReadOnlySpan<Vector512<int>> rows, int maskStart = 36, int bias = 40)
    {
        var scores = rows[bias];
        for (var b = 0; b < 4; b++)
            if ((mask & (1 << b)) != 0)
                scores += rows[maskStart + b];
        for (var p = 0; p < ReaderTables.CoarsePoints; p++)
            scores += rows[p] * (taps[p] - pedestal);

        return scores;
    }

    private static (byte Glyph, double Probability) CompactChoice(Vector512<int> scores)
    {
        Span<int> values = stackalloc int[PetalGlyphs.GlyphCount];
        scores.CopyTo(values);
        var first = 0;
        var second = int.MinValue;
        for (var g = 1; g < values.Length; g++)
        {
            if (values[g] > values[first])
            {
                second = values[first];
                first = g;
            }
            else if (values[g] > second)
            {
                second = values[g];
            }
        }

        var gap = (double)values[first] - second;
        return ((byte)first, gap * gap / (gap * gap + 65536.0));
    }

    /// <summary>Estimate glyph reliability from all sixteen correlations. The residual broadens
    /// the distribution for poor matches. Equal maxima keep the lower glyph index.</summary>
    internal static (byte Glyph, double Probability) SoftGlyph(ReadOnlySpan<double> scores)
    {
        var first = 0;
        for (var g = 1; g < scores.Length; g++)
        {
            if (scores[g] > scores[first])
                first = g;
        }

        var best = scores[first];
        var mass = 0.0;
        foreach (var score in scores)
            mass += Math.Exp((score - best) * 8.0 / (1.01 - best));
        return ((byte)first, 1.0 / mass);
    }

    /// <summary>Measure the gap between the best two raw responses relative to tile energy.
    /// A tie keeps the first glyph with zero confidence.</summary>
    internal static (byte Glyph, double Probability) BlurredGlyph(ReadOnlySpan<double> scores, double energy, bool corrected = false)
    {
        if (energy <= 1e-9)
            return (0, 0.0);

        var first = 0;
        var second = double.NegativeInfinity;
        for (var g = 1; g < scores.Length; g++)
        {
            if (scores[g] > scores[first])
            {
                second = scores[first];
                first = g;
            }
            else if (scores[g] > second)
            {
                second = scores[g];
            }
        }

        var gap = scores[first] - second;
        return ((byte)first, gap * gap / (gap * gap + energy / (corrected ? 16384.0 : 4096.0)));
    }

    /// <summary>Each pair of tiles shares a byte. Count it once if either tile is missing.</summary>
    internal static (bool Standard, bool Neighbours) RetryPlan(ReadOnlySpan<bool> read, ReadOnlySpan<double> lead, int blur)
    {
        var missing = 0;
        var present = 0;
        var sum = 0.0;
        for (var i = 0; i < KanaDataTiles; i++)
        {
            if (i % 2 == 0 && (!read[i] || !read[i + 1]))
            {
                if (++missing > KanaGlyphParityLength)
                    return (false, false);
            }
            if (read[i])
            {
                present++;
                sum += lead[i];
            }
        }

        var mean = sum / present;
        if (blur != ReaderTables.Blurred.Blur)
            return (mean >= 0.06, false);
        return (mean >= 3.0 / 64, mean >= 11.0 / 256 && mean < 1.0 / 16);
    }

    private static bool IsLight(int i, ReadOnlySpan<byte> signs) =>
        i >= KanaPolarityWordLength * 8 || (signs[i / 8] & (128 >> (i % 8))) != 0;

    private const int PaddedStride = PetalLayout.KanaColumns + 2;

    private static int Slot(int index)
    {
        var tile = PetalLayout.KanaTiles[index];
        return (tile.Row + 1) * PaddedStride + tile.Column + 1;
    }

    /// <summary>Use the entire verified band, including clipped tiles and pilots. Zero
    /// padding keeps gaps and cells outside the band dark in all four directions.</summary>
    internal static void NeighbourMasks(int band, ReadOnlySpan<byte> signs, Span<byte> masks)
    {
        const int stride = PaddedStride;
        Span<byte> light = stackalloc byte[(PetalLayout.KanaRows + 2) * stride];
        light.Clear();

        var tiles = DataTiles(band);
        for (var i = 0; i < tiles.Length; i++)
            if (IsLight(i, signs))
                light[Slot(tiles[i])] = 1;
        var pilots = PetalLayout.KanaPilotTileTable.Slice(band * Pilots, Pilots);
        for (var p = 0; p < pilots.Length; p++)
            if (PetalLayout.KanaPilotSymbolTable[p].Light)
                light[Slot(pilots[p])] = 1;
        for (var i = 0; i < tiles.Length; i++)
        {
            var at = Slot(tiles[i]);
            masks[i] = (byte)(light[at - 1] | light[at + 1] << 1 | light[at - stride] << 2 | light[at + stride] << 3);
        }
    }

    /// <summary>Fit one plane per pooled sample. The sums fit Int32, but the
    /// products in the slope and intercept calculations need Int64.</summary>
    private struct OpticalPlane
    {
        [InlineArray(9)]
        private struct Cells
        {
            private int element;
        }

        private long n, x, y, xx, yy;
        private Cells value, horizontal, vertical;

        internal void Add(ReadOnlySpan<int> residual, int column, int row)
        {
            var u = column - 17;
            var v = 2 * row - 9;
            n++;
            x += u;
            y += v;
            xx += u * u;
            yy += v * v;
            for (var k = 0; k < 9; k++)
            {
                value[k] += residual[k];
                horizontal[k] += u * residual[k];
                vertical[k] += v * residual[k];
            }
        }

        internal void Fit()
        {
            if (n == 0)
                return;
            var dx = n * xx - x * x;
            var dy = n * yy - y * y;
            for (var k = 0; k < 9; k++)
            {
                long t = value[k];
                var bx = dx == 0 ? 0 : 16 * (n * horizontal[k] - x * t) / dx;
                var by = dy == 0 ? 0 : 16 * (n * vertical[k] - y * t) / dy;
                value[k] = (int)((16 * t - x * bx - y * by) / n);
                horizontal[k] = (int)bx;
                vertical[k] = (int)by;
            }
        }

        internal readonly void Predict(int column, int row, Span<int> residual)
        {
            var u = column - 17;
            var v = 2 * row - 9;
            for (var k = 0; k < 9; k++)
                residual[k] = Math.Clamp((value[k] + u * horizontal[k] + v * vertical[k] + 8) >> 4, -512, 512);
        }
    }

    /// <summary>Borrow the original samples and freeze each failed word's predictions
    /// for the next pass. All corrections are local to this band.</summary>
    private readonly ref struct CompactPass
    {
        private const int StripWidth = 12;
        private const int Strips = (PetalLayout.KanaColumns + StripWidth - 1) / StripWidth;
        // The first 41 rows have the same layout as the direct read.
        private const int Spill = ReaderTables.CoarsePoints + 5;
        private const int Residual = Spill + 4 * PetalGlyphs.GlyphCount;
        private const int Symbol = Residual + ReaderTables.CoarsePoints;
        private const int Mask = Symbol + PetalGlyphs.GlyphCount;
        private const int RowsPerSide = Mask + 4;

        private readonly ReadOnlySpan<byte> taps;
        private readonly ReadOnlySpan<int> pedestals;
        private readonly ReadOnlySpan<sbyte> guesses;
        private readonly ReadOnlySpan<Vector512<int>> corrections;
        private readonly Span<double> confidence;
        private readonly ReadOnlySpan<int> pooled;
        private readonly ReadOnlySpan<OpticalPlane> planes;
        private readonly Span<Vector512<int>> optical;

        internal CompactPass(ReadOnlySpan<byte> taps, ReadOnlySpan<int> pedestals,
            ReadOnlySpan<sbyte> guesses = default, ReadOnlySpan<Vector512<int>> corrections = default,
            Span<double> confidence = default, ReadOnlySpan<int> pooled = default, ReadOnlySpan<OpticalPlane> planes = default,
            Span<Vector512<int>> optical = default)
        {
            this.taps = taps;
            this.pedestals = pedestals;
            this.guesses = guesses;
            this.corrections = corrections;
            this.confidence = confidence;
            this.pooled = pooled;
            this.planes = planes;
            this.optical = optical;
        }

        internal bool Active => !taps.IsEmpty;
        internal double CompletionLimit => !Active ? 48.0 : planes.IsEmpty ? 68.0 : 52.0;

        internal (byte Glyph, double Probability) Score(int i, int tile, bool light, byte mask)
        {
            var values = taps[(i * ReaderTables.CoarsePoints)..];
            var side = light ? 1 : 0;
            if (guesses.IsEmpty)
                return CompactGlyph(values, pedestals[side], light, mask);
            if (!planes.IsEmpty)
            {
                if (confidence[i] >= 0.9)
                    return ((byte)(Math.Abs((int)guesses[Slot(tile)]) - 1), confidence[i]);
                optical[i] = OpticalScores(tile, side, mask, values);
                return CompactChoice(optical[i]);
            }

            var rows = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Refined).Slice(RowsPerSide * side, RowsPerSide);
            var scores = CompactScores(values, pedestals[side], mask, rows);
            scores += corrections[Strips * side + PetalLayout.KanaTiles[tile].Column / StripWidth];
            var at = Slot(tile);
            ReadOnlySpan<int> directions = [-1, 1, -PaddedStride, PaddedStride];
            for (var b = 0; b < 4; b++)
            {
                var guess = guesses[at + directions[b]];
                if (guess == 0)
                    continue;
                var row = rows[Spill + PetalGlyphs.GlyphCount * b + Math.Abs((int)guess) - 1];
                scores = guess > 0 ? scores + row : scores - row;
            }
            var choice = CompactChoice(scores);
            confidence[i] = choice.Probability;
            return choice;
        }

        /// <summary>Freeze all visible predictions and pool each 6×6 tile into nine
        /// 2×2 sums. Strong predictions contribute to the fit but keep their scores.</summary>
        private PetalKanaResult? OpticalWord(int band, PetalLaneHeader header, ReadOnlySpan<byte> signs,
            ReadOnlySpan<bool> read, ReadOnlySpan<byte> masks, ReadOnlySpan<byte> word)
        {
            var tiles = DataTiles(band);
            var profiles = PetalKanaWeights.Profiles;
            Span<OpticalPlane> fits = stackalloc OpticalPlane[2];
            Span<int> residual = stackalloc int[9];
            Span<sbyte> predictions = stackalloc sbyte[(PetalLayout.KanaRows + 2) * PaddedStride];
            fits.Clear();
            predictions.Clear();
            var pooledLength = predictions.Length * 9;
            var blocks = ArrayPool<int>.Shared.Rent(pooledLength + KanaDataTiles * PetalGlyphs.GlyphCount);
            try
            {
                for (var i = 0; i < tiles.Length; i++)
                {
                    if (!read[i])
                        continue;
                    var side = IsLight(i, signs) ? 1 : 0;
                    var at = Slot(tiles[i]);
                    var guess = i % 2 == 0 ? word[i / 2] >> 4 : word[i / 2] & 15;
                    predictions[at] = (sbyte)(side == 1 ? guess + 1 : -guess - 1);
                    var start = side * 20 * 9;
                    for (var k = 0; k < 9; k++)
                    {
                        var p = i * ReaderTables.CoarsePoints + 12 * (k / 3) + 2 * (k % 3);
                        var z = taps[p] + taps[p + 1] + taps[p + 6] + taps[p + 7] - 4 * pedestals[side];
                        blocks[9 * at + k] = z;
                        residual[k] = 8 * z - profiles[start + 9 * guess + k];
                    }
                    for (var b = 0; b < 4; b++)
                    {
                        if ((masks[i] & (1 << b)) == 0)
                            continue;
                        var offset = start + 9 * (PetalGlyphs.GlyphCount + b);
                        for (var k = 0; k < 9; k++)
                            residual[k] -= profiles[offset + k];
                    }
                    var tile = PetalLayout.KanaTiles[tiles[i]];
                    fits[side].Add(residual, tile.Column, tile.Row);
                }
                fits[0].Fit();
                fits[1].Fit();
                var scores = MemoryMarshal.Cast<int, Vector512<int>>(blocks.AsSpan(pooledLength, KanaDataTiles * PetalGlyphs.GlyphCount));
                var pass = new CompactPass(taps, pedestals, predictions, default, confidence, blocks.AsSpan(0, pooledLength), fits, scores);
                var savedThrough = 0;
                return SoftWord(band, header, signs, read, default, default, null,
                    ref savedThrough, masks: masks, compact: pass);
            }
            finally
            {
                ArrayPool<int>.Shared.Return(blocks);
            }
        }

        /// <summary>Measure local brightness, gradients and contrast. Round ties
        /// toward positive infinity even for a negative residual.</summary>
        private void OpticalFeatures(ReadOnlySpan<int> r, int side, Span<int> h)
        {
            static int Nearest(int numerator, int divisor)
            {
                var shifted = numerator + divisor / 2;
                return (shifted < 0 ? shifted - divisor + 1 : shifted) / divisor;
            }

            var total = 0;
            for (var k = 0; k < 9; k++)
                total += r[k];
            h[0] = Nearest(total, 72);
            h[1] = Nearest(r[6] + r[7] + r[8] - r[0] - r[1] - r[2], 36);
            h[2] = Nearest(r[2] + r[5] + r[8] - r[0] - r[3] - r[6], 24);
            h[3] = Nearest(9 * r[4] - total, 72);
            h[4] = 2 * (pedestals[1] - pedestals[0] - 50);
            h[5] = Nearest(pedestals[side] - (side == 1 ? 182 : 133), 2);
            for (var k = 0; k < 6; k++)
                h[k] = Math.Clamp(h[k], -32, 32);
        }

        private Vector512<int> OpticalScores(int index, int side, byte mask, ReadOnlySpan<byte> values)
        {
            var at = Slot(index);
            var tile = PetalLayout.KanaTiles[index];
            Span<int> r = stackalloc int[9];
            Span<int> h = stackalloc int[6];
            planes[side].Predict(tile.Column, tile.Row, r);
            OpticalFeatures(r, side, h);
            var rows = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Optical).Slice(204 * side, 204);
            var scores = CompactScores(values, pedestals[side], mask, rows, maskStart: 135, bias: 203);
            for (var p = 0; p < 9; p++)
            {
                scores += rows[36 + p] * r[p];
                var z = pooled[9 * at + p];
                for (var k = 0; k < 6; k++)
                    scores += rows[81 + 6 * p + k] * ((z * h[k] + 16) >> 5);
            }
            ReadOnlySpan<int> directions = [-1, 1, -PaddedStride, PaddedStride];
            for (var b = 0; b < 4; b++)
            {
                var neighbour = at + directions[b];
                var guess = guesses[neighbour];
                if (guess == 0)
                    continue;
                for (var p = 0; p < 9; p++)
                    scores += rows[45 + 9 * b + p] * pooled[9 * neighbour + p];
                var row = rows[139 + PetalGlyphs.GlyphCount * b + Math.Abs((int)guess) - 1];
                scores = guess > 0 ? scores + row : scores - row;
            }
            return scores;
        }

        internal PetalKanaResult? Retry(int band, PetalLaneHeader header, ReadOnlySpan<byte> signs,
            ReadOnlySpan<bool> read, ReadOnlySpan<byte> masks, ReadOnlySpan<byte> word)
        {
            if (!planes.IsEmpty)
            {
                // Only now score the strong predictions retained from the previous pass.
                var indices = DataTiles(band);
                for (var i = 0; i < indices.Length; i++)
                {
                    if (!read[i])
                        optical[i] = Vector512<int>.Zero;
                    else if (confidence[i] >= 0.9)
                        optical[i] = OpticalScores(indices[i], IsLight(i, signs) ? 1 : 0, masks[i], taps[(i * ReaderTables.CoarsePoints)..]);
                }
                return ResolveGlyphs(Lane(band, true), header, optical, read, signs, masks);
            }
            if (!guesses.IsEmpty)
                return OpticalWord(band, header, signs, read, masks, word);

            // Each polarity has three groups of up to twelve columns in this band.
            // Multiply the accumulated samples by the weights only once per group.
            const int points = ReaderTables.CoarsePoints;
            var rows = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Refined);
            var tiles = DataTiles(band);
            Span<int> counts = stackalloc int[2 * Strips];
            Span<int> sums = stackalloc int[2 * Strips * points];
            Span<Vector512<int>> bias = stackalloc Vector512<int>[2 * Strips];
            Span<sbyte> predictions = stackalloc sbyte[(PetalLayout.KanaRows + 2) * PaddedStride];
            counts.Clear();
            sums.Clear();
            bias.Clear();
            predictions.Clear();
            for (var i = 0; i < tiles.Length; i++)
            {
                if (!read[i])
                    continue;
                var side = IsLight(i, signs) ? 1 : 0;
                var group = Strips * side + PetalLayout.KanaTiles[tiles[i]].Column / StripWidth;
                var guess = i % 2 == 0 ? word[i / 2] >> 4 : word[i / 2] & 15;
                // Zero is reserved for pilots, gaps and unread tiles.
                predictions[Slot(tiles[i])] = (sbyte)(side == 1 ? guess + 1 : -guess - 1);
                counts[group]++;
                for (var p = 0; p < points; p++)
                    sums[group * points + p] += taps[i * points + p] - pedestals[side];
                bias[group] += rows[RowsPerSide * side + Symbol + guess];
                for (var b = 0; b < 4; b++)
                    if ((masks[i] & (1 << b)) != 0)
                        bias[group] += rows[RowsPerSide * side + Mask + b];
            }
            for (var group = 0; group < counts.Length; group++)
            {
                if (counts[group] == 0)
                    continue;
                var start = group < Strips ? 0 : RowsPerSide;
                var value = bias[group];
                for (var p = 0; p < points; p++)
                    value += rows[start + Residual + p] * sums[group * points + p];
                bias[group] = value / counts[group];
            }

            Span<double> probabilities = stackalloc double[KanaDataTiles];
            var pass = new CompactPass(taps, pedestals, predictions, bias, probabilities);
            var savedThrough = 0;
            return SoftWord(band, header, signs, read, default, default, null,
                ref savedThrough, masks: masks, compact: pass);
        }
    }

    // Each set bit in an unwhitened byte at position p contributes
    // α^((148−p)j + bit) to syndrome j. The first 32 roots fit in 256 bits.
    private static class GlyphColumns
    {
        internal static readonly Vector256<ulong>[] Values = Build();

        private static Vector256<ulong>[] Build()
        {
            var columns = new Vector256<ulong>[KanaGlyphWordLength * 8];
            Span<ulong> part = stackalloc ulong[4];
            for (var i = 0; i < columns.Length; i++)
            {
                var exponent = KanaGlyphWordLength - 1 - i / 8;
                part.Clear();
                for (var j = 0; j < 32; j++)
                    part[j / 8] |= (ulong)PetalReedSolomon.GfExp(exponent * j + i % 8) << (8 * (j % 8));
                columns[i] = Vector256.Create<ulong>(part);
            }
            return columns;
        }
    }

    private struct Equation
    {
        internal Vector256<ulong> Syndrome;
        internal Vector256<ulong> Selected;
    }

    private static Vector256<ulong> GlyphSyndrome(int position, byte value)
    {
        var bits = (uint)value;
        var sum = Vector256<ulong>.Zero;
        while (bits != 0)
        {
            sum ^= GlyphColumns.Values[position * 8 + BitOperations.TrailingZeroCount(bits)];
            bits &= bits - 1;
        }
        return sum;
    }

    // Mix all 16 optical scores using the verified polarity. The arithmetic
    // shift rounds ties toward positive infinity, including negative scores.
    internal static Vector512<int> Recalibrate(Vector512<int> row, bool light)
    {
        var table = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Recalibrated);
        var start = light ? 17 : 0;
        var sums = Vector512.Create(128);
        for (var k = 0; k < 16; k++)
            sums += table[start + k] * row[k];
        return (sums >> 8) + table[start + 16];
    }

    /// <summary>Fit local score bias for one polarity. The 17th component is
    /// the lead over the runner-up. Only its two linear slopes affect gain.</summary>
    private struct GlyphField
    {
        [InlineArray(17)]
        private struct Components
        {
            private long element;
        }

        private struct Axis
        {
            internal long Sum, Squares;
            internal Components Cross;
        }

        [InlineArray(5)]
        private struct Axes
        {
            private Axis element;
        }

        private long count;
        private Components total;
        private Axes axes;

        internal void Add(Vector512<int> scores, ReadOnlySpan<int> position, int side)
        {
            var best = 0;
            for (var g = 1; g < 16; g++)
                if (scores[g] > scores[best])
                    best = g;
            var expected = PetalKanaWeights.Expected.Slice(16 * (16 * side + best), 16);
            Components residual = default;
            residual[16] = 2048;
            for (var g = 0; g < 16; g++)
            {
                if (g != best)
                    residual[16] = Math.Min(residual[16], (long)scores[best] - scores[g]);
                residual[g] = Math.Clamp((long)scores[g] - expected[g], -32768, 32767);
            }
            count++;
            for (var j = 0; j < 17; j++)
                total[j] += residual[j];
            for (var k = 0; k < 5; k++)
            {
                ref var axis = ref axes[k];
                axis.Sum += position[k];
                axis.Squares += position[k] * position[k];
                for (var j = 0; j < 17; j++)
                    axis.Cross[j] += position[k] * residual[j];
            }
        }

        internal void Fit()
        {
            if (count == 0)
                return;
            for (var k = 0; k < 5; k++)
            {
                ref var axis = ref axes[k];
                var d = count * axis.Squares - axis.Sum * axis.Sum;
                for (var j = 0; j < 17; j++)
                {
                    var numerator = count * axis.Cross[j] - axis.Sum * total[j];
                    axis.Cross[j] = d == 0 ? 0 : 256 * numerator / d;
                }
            }
            for (var g = 0; g < 16; g++)
            {
                var offset = 256 * total[g];
                for (var k = 0; k < 5; k++)
                    offset -= axes[k].Sum * axes[k].Cross[g];
                total[g] = offset / count;
            }
        }

        internal readonly Vector512<int> Adjusted(Vector512<int> scores, ReadOnlySpan<int> position, bool light)
        {
            long change = 0;
            for (var k = 0; k < 2; k++)
                change += (count * position[k] - axes[k].Sum) * axes[k].Cross[16];
            var gain = Math.Clamp(256 + change / Math.Max(1, total[16]), 128, 384);
            var scale = light ? (9 * gain + 4) / 8 : gain;
            Span<int> result = stackalloc int[16];
            for (var g = 0; g < 16; g++)
            {
                var bias = total[g];
                for (var k = 0; k < 5; k++)
                    bias += axes[k].Cross[g] * position[k];
                var value = scores[g] - Math.Clamp((bias + 128) >> 8, -32768, 32767);
                result[g] = (int)((value * scale + 128) >> 8);
            }
            return Vector512.Create((ReadOnlySpan<int>)result);
        }
    }

    private static void AdjustGlyphs(Span<Vector512<int>> scores, int band, ReadOnlySpan<bool> read, ReadOnlySpan<byte> signs)
    {
        var tiles = DataTiles(band);
        Span<GlyphField> fields = stackalloc GlyphField[2];
        fields.Clear();
        Span<int> position = stackalloc int[5];
        for (var pass = 0; pass < 2; pass++)
        {
            for (var i = 0; i < tiles.Length; i++)
            {
                if (!read[i])
                    continue;
                var tile = PetalLayout.KanaTiles[tiles[i]];
                var x = tile.Column - 17;
                var y = 2 * tile.Row - 9;
                position[0] = x;
                position[1] = y;
                position[2] = x * y;
                position[3] = x * x;
                position[4] = y * y;
                var side = IsLight(i, signs) ? 1 : 0;
                if (pass == 0)
                    fields[side].Add(scores[i], position, side);
                else
                    scores[i] = fields[side].Adjusted(scores[i], position, side == 1);
            }
            if (pass == 0)
                foreach (ref var field in fields)
                    field.Fit();
        }
    }

    /// <summary>The low bits select each verified neighbour's polarity,
    /// including pilots and clipped tiles. The high bits select whether
    /// each neighbour matches the centre. Index 16 pools all visible tiles.</summary>
    internal static void AdjustNeighbours(Span<Vector512<int>> scores,
        ReadOnlySpan<bool> read, ReadOnlySpan<byte> signs, ReadOnlySpan<byte> masks)
    {
        static int Groups(int mask, bool light) => mask | ((light ? mask : mask ^ 15) << 4);
        Span<Vector512<int>> means = stackalloc Vector512<int>[17];
        Span<int> counts = stackalloc int[17];
        means.Clear();
        counts.Clear();
        var expected = MemoryMarshal.Cast<int, Vector512<int>>(PetalKanaWeights.Expected);
        for (var i = 0; i < scores.Length; i++)
        {
            if (!read[i])
                continue;
            var light = IsLight(i, signs);
            var row = scores[i];
            var best = 0;
            for (var g = 1; g < 16; g++)
                if (row[g] > row[best])
                    best = g;
            var difference = row - expected[(light ? 16 : 0) + best];
            var residual = Vector512.Clamp(difference, Vector512.Create(-3072), Vector512.Create(3072));
            means[16] += residual;
            counts[16]++;
            var bits = Groups(masks[i], light);
            for (var k = 0; k < 8; k++)
            {
                var group = 2 * k + ((bits >> k) & 1);
                means[group] += residual;
                counts[group]++;
            }
        }
        // Even 298 residuals at the clip limit fit a signed Q8 sum.
        for (var k = 0; k < means.Length; k++)
            if (counts[k] != 0)
                means[k] = (means[k] << 8) / Vector512.Create(counts[k]);
        var centre = means[16] * 4;
        for (var i = 0; i < scores.Length; i++)
        {
            if (!read[i])
                continue;
            var bits = Groups(masks[i], IsLight(i, signs));
            var raw = Vector512<int>.Zero;
            var agreement = Vector512<int>.Zero;
            for (var k = 0; k < 4; k++)
            {
                raw += means[2 * k + ((bits >> k) & 1)];
                agreement += means[8 + 2 * k + ((bits >> (k + 4)) & 1)];
            }
            var correction = 3 * (raw - centre) + 6 * (agreement - centre);
            scores[i] -= (correction + Vector512.Create(512)) >> 10;
        }
    }

    // An XOR move exchanges each competing glyph with its mate. Use the
    // strongest pair to order spatial moves, keeping the first on ties.
    internal static int SpatialGap(in Vector512<int> row, int best, int glyph, int gap)
    {
        if (gap == 0)
            return gap;
        var delta = best ^ glyph;
        var gain = 0L;
        for (var k = 0; k < 16; k++)
        {
            if (k == best || k == glyph || row[k] < row[glyph])
                continue;
            var mate = delta ^ k;
            if (row[mate] > row[glyph])
                continue;
            var support = Math.Max(0L, 320 - ((long)row[glyph] - row[mate]))
                - Math.Max(0L, 320 - ((long)row[best] - row[k]));
            if (Math.Abs(support) > Math.Abs(gain))
                gain = support;
        }
        return (int)Math.Clamp(gap - gain / 4, 1L, 6143L);
    }

    // The scale is in sixty-fourths. It affects only the order of eligible
    // moves for tiles with optical context. The raw gap still sets the cost.
    internal static (int Best, int Scale) GlyphPeak(in Vector512<int> row, int pass, bool light, byte mask)
    {
        var best = 0;
        var runnerUp = int.MinValue;
        for (var g = 1; g < 16; g++)
        {
            if (row[g] > row[best])
            {
                runnerUp = row[best];
                best = g;
            }
            else
            {
                runnerUp = Math.Max(runnerUp, row[g]);
            }
        }
        if (pass == 0)
        {
            var margin = (long)row[best] - runnerUp;
            if (margin > 0 && margin < 1024)
                return (best, light ? 61 : 67);
        }
        else if (pass == 3 && row[best] < 6144)
        {
            if (row[best] < 4096 && mask == (light ? 15 : 0))
            {
                var positive = 0;
                for (var g = 0; g < 16; g++)
                    if (row[g] > 0)
                        positive++;
                if (positive >= 12)
                    return (best, 40);
            }
            // With light tiles on both sides, check for a close third
            // score behind a clear winner. The count includes the winner.
            var margin = (long)row[best] - runnerUp;
            if ((mask & 3) == 3 && margin >= 1024 && margin < 1536)
            {
                var cutoff = (long)runnerUp - 32;
                var near = 0;
                for (var g = 0; g < 16; g++)
                    if (row[g] > cutoff && ++near == 3)
                        return (best, 48);
            }
        }
        return (best, 64);
    }

    // Keep a basis of likely nibble changes at each tile. Sorting the packed
    // keys breaks ties by data order, then glyph. Missing tiles have 16 zeros.
    private static int GlyphMoves(ReadOnlySpan<Vector512<int>> scores, Span<byte> hard, Span<int> moves,
        int pass, ReadOnlySpan<bool> read, ReadOnlySpan<byte> signs, ReadOnlySpan<byte> masks)
    {
        var candidates = ArrayPool<int>.Shared.Rent(KanaDataTiles * 15);
        try
        {
            var count = 0;
            for (var i = 0; i < scores.Length; i++)
            {
                var row = scores[i];
                var (best, weight) = GlyphPeak(row, pass, IsLight(i, signs), masks[i]);
                var scale = read[i] ? weight : 64;
                hard[i / 2] |= (byte)(i % 2 == 0 ? best << 4 : best);
                for (var g = 0; g < 16; g++)
                {
                    var gap = (long)row[best] - row[g];
                    if (g == best || gap >= 6144)
                        continue;
                    var rank = pass == 2 ? SpatialGap(row, best, g, (int)gap)
                        : Math.Min(6143, ((int)gap * scale + 32) >> 6);
                    candidates[count++] = (rank << 13) | (i << 4) | g;
                }
            }
            var sorted = candidates.AsSpan(0, count);
            sorted.Sort();
            Span<uint> spans = stackalloc uint[KanaDataTiles];
            spans.Fill(1);
            var used = 0;
            foreach (var key in sorted)
            {
                var tile = (key >> 4) & 511;
                var pos = tile / 2;
                var shift = tile % 2 == 0 ? 4 : 0;
                var delta = (hard[pos] >> shift & 15) ^ (key & 15);
                var span = spans[tile];
                if ((span & (1u << delta)) != 0)
                    continue;
                while (span != 0)
                {
                    spans[tile] |= 1u << (BitOperations.TrailingZeroCount(span) ^ delta);
                    span &= span - 1;
                }
                moves[used++] = (pos << 8) | (delta << shift);
                if (used == moves.Length)
                    break;
            }
            return used;
        }
        finally
        {
            ArrayPool<int>.Shared.Return(candidates);
        }
    }

    private static Equation Reduce(Vector256<ulong> syndrome, ReadOnlySpan<Equation> pivots, Vector256<ulong> occupied)
    {
        var row = new Equation { Syndrome = syndrome };
        for (var part = 0; part < 4; part++)
        {
            while ((row.Syndrome[part] & occupied[part]) != 0)
            {
                var bit = BitOperations.TrailingZeroCount(row.Syndrome[part] & occupied[part]);
                ref readonly var pivot = ref pivots[64 * part + bit];
                row.Syndrome ^= pivot.Syndrome;
                row.Selected ^= pivot.Selected;
            }
        }
        return row;
    }

    // The 15-bit key is linear over XOR. Single moves use its low 12 bits,
    // while the larger pair index uses all 15.
    private static int ResidualKey(Vector256<ulong> bits)
    {
        var h = bits[0] ^ bits[1] ^ bits[2] ^ bits[3];
        h ^= h >> 32;
        h ^= h >> 16;
        return (int)(h & 32767);
    }

    // Buckets run newest first. Keep the earliest exact match in range.
    private static int FirstMatch(ReadOnlySpan<Equation> extras, ReadOnlySpan<short> next, int head,
        Vector256<ulong> syndrome, int after = -1)
    {
        var best = -1;
        for (var i = head; i > after; i = next[i])
            if (extras[i].Syndrome == syndrome)
                best = i;
        return best;
    }

    private const int GlyphBasis = 230;
    private const int GlyphLimit = GlyphBasis + 512;

    private enum GlyphSolution { Exhausted, Dependent, Reserved, Solved }

    // The 230 pivot choices and the extra moves together determine the
    // actual nibble changes. Score them before spending the single check.
    private ref struct GlyphCandidates(ReadOnlySpan<int> moves, ReadOnlySpan<Equation> extras,
        Vector256<ulong> basis, ReadOnlySpan<Vector512<int>> scores, ReadOnlySpan<byte> hard, Span<byte> changes)
    {
        private readonly ReadOnlySpan<int> _moves = moves;
        private readonly ReadOnlySpan<Equation> _extras = extras;
        private readonly Vector256<ulong> _basis = basis;
        private readonly ReadOnlySpan<Vector512<int>> _scores = scores;
        private readonly ReadOnlySpan<byte> _hard = hard;
        private readonly Span<byte> _changes = changes;
        private int _matches;
        public GlyphSolution Solution { get; private set; }

        public bool Consider(scoped ReadOnlySpan<int> indices)
        {
            var count = _moves.Length - _extras.Length;
            var selected = _basis;
            Span<byte> trial = stackalloc byte[KanaGlyphWordLength];
            trial.Clear();
            foreach (var i in indices)
            {
                selected ^= _extras[i].Selected;
                var move = _moves[count + i];
                trial[move >> 8] ^= (byte)move;
            }
            for (var part = 0; part < 4; part++)
            {
                for (var bits = selected[part]; bits != 0; bits &= bits - 1)
                {
                    var move = _moves[64 * part + BitOperations.TrailingZeroCount(bits)];
                    trial[move >> 8] ^= (byte)move;
                }
            }
            var preferred = Plausible(_scores, _hard, trial);
            if (preferred || _matches == 0)
            {
                trial.CopyTo(_changes);
                Solution = preferred ? GlyphSolution.Solved : GlyphSolution.Reserved;
            }
            _matches++;
            return preferred || _matches == 32;
        }
    }

    // Early pairs satisfy i < j. Store the late spatial window above that
    // triangle in columns 64..127 of rows 0..63, where i > j marks it.
    internal static (int Start, int End, int Offset) QuadWindow(int pass, int j)
    {
        if (pass == 2 && j is >= 192 and < 256)
            return (192, j, ((j - 192) << 7) - 128);
        if (j >= 192)
            return (0, 0, 0);
        var width = pass switch
        {
            0 => 96,
            2 => j < 160 ? 104 : 16,
            3 when j >= 152 => j < 176 ? 80 : 40,
            _ => j < 160 ? 128 : 48
        };
        return (0, Math.Min(j, width), j << 7);
    }

    internal static (int I, int J) QuadIndices(int pair)
    {
        var i = pair & 127;
        var j = pair >> 7;
        return i > j ? (i + 128, j + 192) : (i, j);
    }

    // Add (i, j) only as j passes behind k. Newest first gives descending
    // j then i, including ties and bucket collisions. Pair zero is unused.
    private static void MatchQuad(ReadOnlySpan<Equation> extras, scoped ReadOnlySpan<short> keys, int targetKey,
        Vector256<ulong> target, int pass, ref GlyphCandidates candidates)
    {
        if (extras.Length < 4)
            return;
        const int buckets = 32768;
        var scratch = ArrayPool<ushort>.Shared.Rent(buckets + 128 * Math.Min(extras.Length, 192));
        try
        {
            var pairs = scratch.AsSpan(0, buckets);
            var links = scratch.AsSpan(buckets);
            pairs.Clear();
            for (var k = 2; k < Math.Min(extras.Length - 1, 384); k++)
            {
                var j = k - 1;
                var (start, end, offset) = QuadWindow(pass, j);
                for (var i = start; i < end; i++)
                {
                    var slot = keys[i] ^ keys[j];
                    var pair = offset + i;
                    links[pair] = pairs[slot];
                    pairs[slot] = (ushort)pair;
                }
                var needed = targetKey ^ keys[k];
                var residual = target ^ extras[k].Syndrome;
                for (var l = k + 1; l < extras.Length; l++)
                {
                    for (var pair = pairs[needed ^ keys[l]]; pair != 0; pair = links[pair])
                    {
                        var (left, right) = QuadIndices(pair);
                        if ((extras[left].Syndrome ^ extras[right].Syndrome) != (residual ^ extras[l].Syndrome))
                            continue;
                        if (candidates.Consider([left, right, k, l]))
                            return;
                    }
                }
            }
        }
        finally
        {
            ArrayPool<ushort>.Shared.Return(scratch);
        }
    }

    // A single or pair match ends this ranking. Otherwise score up to
    // 32 exact triples and quadruples before moving to the next ranking.
    private static void MatchExtras(ReadOnlySpan<int> moves, Span<Equation> extras, ReadOnlySpan<Equation> pivots,
        Vector256<ulong> occupied, Vector256<ulong> target, int pass, ref GlyphCandidates candidates)
    {
        var heads = ArrayPool<short>.Shared.Rent(4096);
        try
        {
            heads.AsSpan(0, 4096).Fill(-1);
            Span<short> next = stackalloc short[moves.Length];
            Span<short> keys = stackalloc short[moves.Length];
            var targetKey = ResidualKey(target);
            for (var j = 0; j < moves.Length; j++)
            {
                var move = moves[j];
                var row = Reduce(GlyphSyndrome(move >> 8, (byte)move), pivots, occupied);
                extras[j] = row;
                var residual = target ^ row.Syndrome;
                if (residual == Vector256<ulong>.Zero)
                {
                    candidates.Consider([j]);
                    return;
                }
                var key = ResidualKey(row.Syndrome);
                var i = FirstMatch(extras, next, heads[(targetKey ^ key) & 4095], residual);
                if (i >= 0)
                {
                    candidates.Consider([i, j]);
                    return;
                }
                keys[j] = (short)key;
                next[j] = heads[key & 4095];
                heads[key & 4095] = (short)j;
            }

            for (var j = 1; j < Math.Min(moves.Length, 320); j++)
            {
                var residual = target ^ extras[j].Syndrome;
                var pairKey = targetKey ^ keys[j];
                for (var i = 0; i < j; i++)
                {
                    var head = heads[(pairKey ^ keys[i]) & 4095];
                    // Follow exact ties in ascending k, despite the reverse links.
                    var after = j;
                    while (head > after)
                    {
                        var k = FirstMatch(extras, next, head, residual ^ extras[i].Syndrome, after);
                        if (k < 0)
                            break;
                        if (candidates.Consider([i, j, k]))
                            return;
                        after = k;
                    }
                }
            }
            MatchQuad(extras, keys, targetKey, target, pass, ref candidates);
        }
        finally
        {
            ArrayPool<short>.Shared.Return(heads);
        }
    }

    // Reduce the first 230 moves against the 256 binary parity equations.
    private static GlyphSolution SolveGlyphs(ReadOnlySpan<int> moves, Vector256<ulong> target,
        ReadOnlySpan<Vector512<int>> scores, ReadOnlySpan<byte> hard, Span<byte> changes, int pass)
    {
        var count = Math.Min(GlyphBasis, moves.Length);
        var equations = ArrayPool<Equation>.Shared.Rent(256 + moves.Length - count);
        try
        {
            var pivots = equations.AsSpan(0, 256);
            var occupied = Vector256<ulong>.Zero;
            for (var i = 0; i < count; i++)
            {
                var move = moves[i];
                var row = Reduce(GlyphSyndrome(move >> 8, (byte)move), pivots, occupied);
                var part = 0;
                while (part < 4 && row.Syndrome[part] == 0)
                    part++;
                if (part == 4)
                    return GlyphSolution.Dependent;
                var bit = BitOperations.TrailingZeroCount(row.Syndrome[part]);
                row.Selected = row.Selected.WithElement(i / 64, row.Selected[i / 64] | (1UL << (i % 64)));
                pivots[64 * part + bit] = row;
                occupied = occupied.WithElement(part, occupied[part] | (1UL << bit));
            }
            var answer = Reduce(target, pivots, occupied);
            var extras = equations.AsSpan(256, moves.Length - count);
            var candidates = new GlyphCandidates(moves, extras, answer.Selected, scores, hard, changes);
            if (answer.Syndrome == Vector256<ulong>.Zero)
                candidates.Consider([]);
            else if (!extras.IsEmpty)
                MatchExtras(moves[count..], extras, pivots, occupied, answer.Syndrome, pass, ref candidates);
            return candidates.Solution;
        }
        finally
        {
            ArrayPool<Equation>.Shared.Return(equations);
        }
    }

    // The solver's XOR differences apply directly to the whitened hard word.
    private static bool Plausible(ReadOnlySpan<Vector512<int>> scores, ReadOnlySpan<byte> hard, ReadOnlySpan<byte> changes)
    {
        long cost = 0;
        for (var i = 0; i < hard.Length; i++)
        {
            if (changes[i] == 0)
                continue;
            for (var half = 0; half < 2; half++)
            {
                var shift = 4 - 4 * half;
                var a = (hard[i] >> shift) & 15;
                var b = ((hard[i] ^ changes[i]) >> shift) & 15;
                var row = scores[2 * i + half];
                cost += (long)row[a] - row[b];
                if (cost >= 65536)
                    return false;
            }
        }
        return true;
    }

    /// <summary>Reuse the optical score buffer for the later rankings and keep
    /// the earliest costly match in reserve. Only the selected word reaches
    /// the final root and CRC checks.</summary>
    internal static PetalKanaResult? ResolveGlyphs(PetalKanaLane lane, PetalLaneHeader header, Span<Vector512<int>> scores,
        ReadOnlySpan<bool> read, ReadOnlySpan<byte> signs, ReadOnlySpan<byte> masks)
    {
        Span<byte> word = stackalloc byte[KanaGlyphWordLength];
        Span<byte> hard = stackalloc byte[KanaGlyphWordLength];
        Span<byte> changes = stackalloc byte[KanaGlyphWordLength];
        Span<int> moves = stackalloc int[GlyphLimit];
        var mask = Whitenings[(int)lane];
        var corrected = -1;
        for (var pass = 0; pass < 4; pass++)
        {
            if (pass == 1)
            {
                for (var i = 0; i < scores.Length; i++)
                    if (read[i])
                        scores[i] = Recalibrate(scores[i], IsLight(i, signs));
            }
            else if (pass == 2)
            {
                AdjustGlyphs(scores, Band(lane), read, signs);
            }
            else if (pass == 3)
            {
                AdjustNeighbours(scores, read, signs, masks);
            }
            hard.Clear();
            var count = GlyphMoves(scores, hard, moves, pass, read, signs, masks);
            var target = Vector256<ulong>.Zero;
            for (var i = 0; i < hard.Length; i++)
                target ^= GlyphSyndrome(i, (byte)(hard[i] ^ mask[i]));
            var solution = SolveGlyphs(moves[..count], target, scores, hard, changes, pass);
            if (solution == GlyphSolution.Dependent)
                break;
            if (solution == GlyphSolution.Exhausted)
                continue;
            var preferred = solution == GlyphSolution.Solved;
            if (preferred || corrected < 0)
            {
                corrected = 0;
                for (var i = 0; i < word.Length; i++)
                {
                    word[i] = (byte)(hard[i] ^ changes[i] ^ mask[i]);
                    if (changes[i] != 0)
                        corrected++;
                }
            }
            if (preferred)
                break;
        }
        if (corrected < 0)
            return null;
        var data = word[..DataLength(lane)];
        Span<byte> parity = stackalloc byte[KanaGlyphParityLength];
        GlyphCode.EncodeParity(data, parity);
        if (!parity.SequenceEqual(word[data.Length..]) || !Checks(header, lane, data))
            return null;
        return new PetalKanaResult(new PetalLaneResult(data.ToArray(), corrected, 0), header);
    }

    /// <summary>Re-encode the checked polarity to identify the correct glyph templates,
    /// including those on parity tiles. The final two tiles are always light.</summary>
    internal static PetalKanaResult? RecoverGlyphs(int band, PetalKanaResult polarity,
        ReadOnlySpan<bool> read, ReadOnlySpan<double> lightScores, ReadOnlySpan<double> darkScores, Reader? reader = null)
    {
        var signs = EncodeKanaLane(Lane(band, false), polarity.Result.Data);
        // Both passes visit the same readable tiles. An early uncertainty
        // cutoff can leave an unsampled tail, even on a reused reader.
        var savedThrough = 0;
        var full = SoftWord(band, polarity.Header, signs, read, lightScores, darkScores, null, ref savedThrough);
        if (full is not null || reader is null)
            return full;
        var plan = RetryPlan(read, reader.TileLead, reader.Blur);
        if (plan.Standard)
        {
            var result = SoftWord(band, polarity.Header, signs, read, lightScores, darkScores, reader,
                ref savedThrough, save: plan.Neighbours);
            if (result is not null)
                return result;
        }
        if (!plan.Neighbours)
            return null;
        Span<byte> masks = stackalloc byte[KanaDataTiles];
        NeighbourMasks(band, signs, masks);
        return SoftWord(band, polarity.Header, signs, read, lightScores, darkScores, reader, ref savedThrough, masks: masks);
    }

    /// <summary>Stop sampling as soon as the word is too uncertain to recover.</summary>
    private static PetalKanaResult? SoftWord(int band, PetalLaneHeader header, ReadOnlySpan<byte> signs,
        ReadOnlySpan<bool> read, ReadOnlySpan<double> lightScores, ReadOnlySpan<double> darkScores, Reader? reader,
        ref int savedThrough, bool save = false, ReadOnlySpan<byte> masks = default, CompactPass compact = default)
    {
        var tiles = DataTiles(band);
        Span<byte> word = stackalloc byte[KanaGlyphWordLength];
        Span<double> confidence = stackalloc double[KanaGlyphWordLength];
        word.Clear();
        confidence.Fill(1.0);
        var uncertainty = 0.0;
        var completionLimit = compact.CompletionLimit;
        for (var i = 0; i < KanaDataTiles; i++)
        {
            var index = i / 2;
            if (read[i])
            {
                var light = IsLight(i, signs);
                (byte glyph, double probability) = reader switch
                {
                    _ when compact.Active => compact.Score(i, tiles[i], light, masks[i]),
                    null => SoftGlyph((light ? lightScores : darkScores).Slice(i * PetalGlyphs.GlyphCount, PetalGlyphs.GlyphCount)),
                    _ => reader.ResampleGlyph(tiles[i], light, save || i < savedThrough ? i : -1, masks.IsEmpty ? -1 : masks[i]),
                };
                if (save)
                    savedThrough = i + 1;
                word[index] |= (byte)(i % 2 == 0 ? glyph << 4 : glyph);
                confidence[index] *= probability;
            }
            else
            {
                confidence[index] = 0.0;
            }

            if (i % 2 == 1)
            {
                uncertainty += 1.0 - confidence[index];
                if (uncertainty > completionLimit)
                    return null;
            }
        }

        // A compact prediction can seed a better fit even above the RS cutoff.
        var result = uncertainty <= 48.0
            ? TryKanaWord(Lane(band, true), header, word, confidence, [7, 15, 23, 29], exactFrame: true)
            : null;
        return result is null && compact.Active ? compact.Retry(band, header, signs, read, masks, word) : result;
    }

    /// <summary>The data tiles of <paramref name="band"/> in data order.</summary>
    private static ReadOnlySpan<int> DataTiles(int band)
    {
        if ((uint)band >= Bands)
            throw new ArgumentOutOfRangeException(nameof(band), "A band is 0 (above the square) or 1 (below it).");
        return PetalLayout.KanaDataTileTable.Slice(band * KanaDataTiles, KanaDataTiles);
    }

    /// <summary>Whether <paramref name="data"/> is kana lane data whose check matches <paramref name="header"/> and <paramref name="lane"/>.</summary>
    private static bool Checks(PetalLaneHeader header, PetalKanaLane lane, ReadOnlySpan<byte> data)
    {
        if (data.Length != DataLength(lane))
            return false;
        var atoms = Atoms(lane) * PetalLanes.AtomLength;
        return BinaryPrimitives.ReadUInt32BigEndian(data[atoms..]) == KanaCheck(header, lane, data[..atoms]);
    }

    private static PetalKanaLane CheckLane(PetalKanaLane lane)
    {
        if ((uint)lane > (uint)PetalKanaLane.K1)
            throw new ArgumentOutOfRangeException(nameof(lane));
        return lane;
    }

    private static void CheckSymbols(int length, string paramName)
    {
        if (length != PetalLayout.KanaTileCount)
            throw new ArgumentException("Kana symbols name every one of the 612 tiles.", paramName);
    }

    private static void CheckProbe(int glyph, int i, int j, int side)
    {
        if ((uint)glyph >= PetalGlyphs.GlyphCount)
            throw new ArgumentOutOfRangeException(nameof(glyph), "A glyph is 0 to 15.");
        if ((uint)i >= (uint)side)
            throw new ArgumentOutOfRangeException(nameof(i));
        if ((uint)j >= (uint)side)
            throw new ArgumentOutOfRangeException(nameof(j));
    }

    private static PetalReedSolomon CodeOf(PetalKanaLane lane) => IsGlyph(lane) ? GlyphCode : PolarityCode;

    private static byte[][] BuildWhitenings()
    {
        var whitenings = new byte[LaneValues.Length][];
        foreach (var lane in LaneValues)
        {
            var band = (uint)Band(lane);
            var seed = IsGlyph(lane) ? 0x4B41_4E30u + band : 0x504F_4C30u + band; // "KAN0", "KAN1" / "POL0", "POL1"
            var rng = new PetalXorshift32(seed);
            var sequence = new byte[WordLength(lane)];
            for (var i = 0; i < sequence.Length; i++)
                sequence[i] = rng.NextByte();
            whitenings[(int)lane] = sequence;
        }

        return whitenings;
    }

    /// <summary>
    /// <c>a.midpoint(b)</c> of Rust's <c>f64</c>: <c>(a + b) / 2</c> unless that could overflow or a
    /// half could underflow.
    /// </summary>
    private static double Midpoint(double a, double b)
    {
        // twice the smallest positive normal value (Rust `f64::MIN_POSITIVE * 2.`)
        const double lo = 2.2250738585072014E-308 * 2.0;
        const double hi = double.MaxValue / 2.0;
        var (absA, absB) = (Math.Abs(a), Math.Abs(b));
        if (absA <= hi && absB <= hi)
            return (a + b) / 2.0;
        if (absA < lo)
            return a + b / 2.0;
        if (absB < lo)
            return a / 2.0 + b;
        return a / 2.0 + b / 2.0;
    }

    /// <summary>
    /// The band reader's templates, built once on first use (the type initializer runs exactly once,
    /// thread-safely): for every blur of <see cref="KanaBlurs"/>, the coverage rasters of the tile's
    /// inside and of every glyph's ink, blurred and sampled at the fine grid points and
    /// mean-centred; a light tile's template is the inside less the ink, a dark tile's the ink, each
    /// also scaled to unit length. The coarse templates are the same under blur 3.4 at the coarse grid
    /// points. Cropped and edge-suppressed templates are lazy.
    /// </summary>
    internal static class ReaderTables
    {
        /// <summary>Samples of a tile on the fine grid.</summary>
        internal const int Points = KanaGrid * KanaGrid;

        /// <summary>Samples of a tile on the coarse grid.</summary>
        internal const int CoarsePoints = KanaCoarseGrid * KanaCoarseGrid;

        /// <summary>Lazy crops of the fine templates. Cropping changes both mean and length.</summary>
        internal static class Interior
        {
            internal const int Inset = 2;
            internal const int Side = KanaGrid - 2 * Inset;
            internal const int Count = Side * Side;
            internal static readonly double[] Light = Crop(ReaderTables.Light);
            internal static readonly double[] Dark = Crop(ReaderTables.Dark);

            private static double[] Crop(ReadOnlySpan<double> source)
            {
                var result = new double[KanaBlurValues.Length * Glyphs * Count];
                for (var template = 0; template < KanaBlurValues.Length * Glyphs; template++)
                {
                    var crop = result.AsSpan(template * Count, Count);
                    var sum = 0.0;
                    for (var y = 0; y < Side; y++)
                    {
                        var row = template * Points + (y + Inset) * KanaGrid + Inset;
                        for (var x = 0; x < Side; x++)
                        {
                            crop[y * Side + x] = source[row + x];
                            sum += source[row + x];
                        }
                    }

                    var mean = sum / Count;
                    for (var p = 0; p < Count; p++)
                        crop[p] -= mean;
                    var length = Norm(crop);
                    for (var p = 0; p < Count; p++)
                        crop[p] /= length;
                }

                return result;
            }
        }

        /// <summary>The 4.8-unit blur uses the pilot grid with its own templates.</summary>
        internal static class Blurred
        {
            internal const int Blur = 4;
            internal static readonly double[] Light = SuppressEdges(ReaderTables.Light);
            internal static readonly double[] Dark = SuppressEdges(ReaderTables.Dark);

            internal static class Neighbours
            {
                internal static readonly double[] Light = SuppressEdges(ReaderTables.Light, corrected: true);
                internal static readonly double[] Dark = SuppressEdges(ReaderTables.Dark, corrected: true);
                internal static readonly double[] LightBias = Bias(Light, 12);
                internal static readonly double[] DarkBias = Bias(Dark, 18);

                // Project spill from light neighbours once, in left, right, top, bottom order.
                private static double[] Bias(ReadOnlySpan<double> weights, double amplitude)
                {
                    ReadOnlySpan<double> edge = [1.0, 1.0 / 3, 1.0 / 9, 1.0 / 27, 1.0 / 81, 1.0 / 243];
                    var result = new double[16 * Glyphs];
                    for (var mask = 1; mask < 16; mask++)
                    {
                        for (var p = 0; p < CoarsePoints; p++)
                        {
                            var x = p % KanaCoarseGrid;
                            var y = p / KanaCoarseGrid;
                            var profile = 0.0;
                            if ((mask & 1) != 0) profile += edge[x];
                            if ((mask & 2) != 0) profile += edge[KanaCoarseGrid - 1 - x];
                            if ((mask & 4) != 0) profile += edge[y];
                            if ((mask & 8) != 0) profile += edge[KanaCoarseGrid - 1 - y];
                            for (var g = 0; g < Glyphs; g++)
                                result[mask * Glyphs + g] += profile * amplitude * weights[p * Glyphs + g];
                        }
                    }

                    return result;
                }
            }

            // Separable smoothing with nearest edge extension.
            private static void Smooth(ReadOnlySpan<double> input, Span<double> output, int step)
            {
                for (var p = 0; p < CoarsePoints; p++)
                {
                    var i = step == 1 ? p % KanaCoarseGrid : p / KanaCoarseGrid;
                    var left = input[i == 0 ? p : p - step];
                    var right = input[i == KanaCoarseGrid - 1 ? p : p + step];
                    output[p] = (left + 3.0 * input[p] + right) / 5.0;
                }
            }

            // Average 2×2 fine samples, then attenuate the sum and difference
            // of opposite edges by 15/16, or by 3/4 after neighbour correction.
            private static double[] SuppressEdges(ReadOnlySpan<double> source, bool corrected = false)
            {
                var result = new double[Glyphs * CoarsePoints];
                Span<double> tile = stackalloc double[CoarsePoints];
                Span<double> weights = stackalloc double[CoarsePoints];
                for (var g = 0; g < Glyphs; g++)
                {
                    var full = source.Slice(Offset(Blur, g), Points);
                    for (var p = 0; p < CoarsePoints; p++)
                    {
                        var j = 2 * (p / KanaCoarseGrid * KanaGrid + p % KanaCoarseGrid);
                        var next = j + KanaGrid;
                        tile[p] = (full[j] + full[j + 1] + full[next] + full[next + 1]) * 0.25;
                    }

                    if (corrected)
                    {
                        Smooth(tile, weights, 1);
                        Smooth(weights, tile, KanaCoarseGrid);
                    }
                    var sum = 0.0;
                    foreach (var value in tile)
                        sum += value;
                    var mean = sum / CoarsePoints;
                    for (var p = 0; p < CoarsePoints; p++)
                        tile[p] -= mean;
                    tile.CopyTo(weights);
                    if (corrected)
                    {
                        Project(tile, weights, [23, -7, -16, -16, -7, 23], 0.75);
                        Project(tile, weights, [121, 39, 9, -9, -39, -121], 0.75);
                    }
                    else
                    {
                        Project(tile, weights, [38, -13, -25, -25, -13, 38], 0.9375);
                        Project(tile, weights, [341, 84, 16, -16, -84, -341], 0.9375);
                    }

                    // The metric applies the projection once, on the template side.
                    var squared = 0.0;
                    for (var p = 0; p < CoarsePoints; p++)
                        squared += weights[p] * tile[p];
                    var length = Math.Sqrt(squared);
                    for (var p = 0; p < CoarsePoints; p++)
                        result[p * Glyphs + g] = weights[p] / length;
                }

                return result;
            }

            private static void Project(ReadOnlySpan<double> tile, Span<double> weights, ReadOnlySpan<double> axis, double strength)
            {
                var norm = 0.0;
                foreach (var value in axis)
                    norm += value * value;
                var scale = strength / (KanaCoarseGrid * norm);
                var dx = 0.0;
                var dy = 0.0;
                for (var p = 0; p < CoarsePoints; p++)
                {
                    dx += tile[p] * axis[p % KanaCoarseGrid];
                    dy += tile[p] * axis[p / KanaCoarseGrid];
                }

                for (var p = 0; p < CoarsePoints; p++)
                    weights[p] -= (dx * axis[p % KanaCoarseGrid] + dy * axis[p / KanaCoarseGrid]) * scale;
            }
        }

        /// <summary>The blur of the coarse templates (3.4 units), coarse enough to find a pilot on a 2-unit grid under any blur.</summary>
        internal const int CoarseBlur = 3;

        /// <summary>Template raster step in canvas units.</summary>
        private const double RasterStep = 0.5;

        /// <summary>The raster starts this far outside the tile square, so blur reaches in from the gutter.</summary>
        private const double RasterMargin = 4.0;

        /// <summary>Raster side in steps.</summary>
        private const int RasterSide = 67;

        private const int Glyphs = PetalGlyphs.GlyphCount;

        /// <summary>Tile-local coordinate of every fine grid index on either axis: <c>(i + ½) · 25 / 12</c>.</summary>
        internal static readonly double[] Grid = new double[KanaGrid];

        /// <summary>Tile-local coordinate of every coarse grid index: <c>(i + ½) · 25 / 6</c>.</summary>
        internal static readonly double[] CoarseGrid = new double[KanaCoarseGrid];

        /// <summary>Per blur (from <c>blur · 144</c>): the tile's inside at the grid points, mean-centred.</summary>
        internal static readonly double[] Inside = new double[KanaBlurValues.Length * Points];

        /// <summary>Per blur and glyph (at <see cref="Offset"/>): the ink at the grid points, mean-centred.</summary>
        internal static readonly double[] Ink = new double[KanaBlurValues.Length * Glyphs * Points];

        /// <summary>Per blur and glyph (<c>blur · 16 + glyph</c>): the length of the light template (inside less ink).</summary>
        internal static readonly double[] LightNorm = new double[KanaBlurValues.Length * Glyphs];

        /// <summary>Per blur and glyph (<c>blur · 16 + glyph</c>): the length of the dark template (ink).</summary>
        internal static readonly double[] DarkNorm = new double[KanaBlurValues.Length * Glyphs];

        /// <summary>Per blur and glyph (at <see cref="Offset"/>): the light template scaled to unit length.</summary>
        internal static readonly double[] Light = new double[KanaBlurValues.Length * Glyphs * Points];

        /// <summary>Per blur and glyph (at <see cref="Offset"/>): the dark template scaled to unit length.</summary>
        internal static readonly double[] Dark = new double[KanaBlurValues.Length * Glyphs * Points];

        /// <summary>Per glyph (from <c>glyph · 36</c>): the coarse light template, unit length.</summary>
        internal static readonly double[] CoarseLight = new double[Glyphs * CoarsePoints];

        /// <summary>Per glyph (from <c>glyph · 36</c>): the coarse dark template, unit length.</summary>
        internal static readonly double[] CoarseDark = new double[Glyphs * CoarsePoints];

        static ReaderTables()
        {
            for (var i = 0; i < KanaGrid; i++)
                Grid[i] = GridPoint(i, KanaGrid);
            for (var i = 0; i < KanaCoarseGrid; i++)
                CoarseGrid[i] = GridPoint(i, KanaCoarseGrid);
            var inside = Raster(-1);
            var inks = new double[Glyphs][];
            for (var glyph = 0; glyph < Glyphs; glyph++)
                inks[glyph] = Raster(glyph);
            var pass = new double[RasterSide * RasterSide];
            var insideBlurred = new double[RasterSide * RasterSide];
            var inkBlurred = new double[RasterSide * RasterSide];
            var light = new double[Points];
            var coarseInside = new double[CoarsePoints];
            var coarseInk = new double[CoarsePoints];
            var coarseLight = new double[CoarsePoints];
            var fine = SampledAxes(includeCoarse: false);
            var both = SampledAxes(includeCoarse: true);
            for (var blur = 0; blur < KanaBlurValues.Length; blur++)
            {
                var axes = blur == CoarseBlur ? both : fine;
                var weights = BlurWeights(KanaBlurValues[blur]);
                BlurRaster(inside, axes, weights, pass, insideBlurred);
                SampleRaster(insideBlurred, KanaGrid, Inside.AsSpan(blur * Points, Points));
                if (blur == CoarseBlur)
                    SampleRaster(insideBlurred, KanaCoarseGrid, coarseInside);
                for (var glyph = 0; glyph < Glyphs; glyph++)
                {
                    BlurRaster(inks[glyph], axes, weights, pass, inkBlurred);
                    var at = Offset(blur, glyph);
                    var ink = Ink.AsSpan(at, Points);
                    SampleRaster(inkBlurred, KanaGrid, ink);
                    for (var p = 0; p < Points; p++)
                        light[p] = Inside[blur * Points + p] - ink[p];
                    var lightNorm = Norm(light);
                    var darkNorm = Norm(ink);
                    LightNorm[blur * Glyphs + glyph] = lightNorm;
                    DarkNorm[blur * Glyphs + glyph] = darkNorm;
                    for (var p = 0; p < Points; p++)
                    {
                        Light[at + p] = light[p] / lightNorm;
                        Dark[at + p] = ink[p] / darkNorm;
                    }

                    if (blur != CoarseBlur)
                        continue;
                    SampleRaster(inkBlurred, KanaCoarseGrid, coarseInk);
                    for (var p = 0; p < CoarsePoints; p++)
                        coarseLight[p] = coarseInside[p] - coarseInk[p];
                    var coarseLightNorm = Norm(coarseLight);
                    var coarseDarkNorm = Norm(coarseInk);
                    for (var p = 0; p < CoarsePoints; p++)
                    {
                        CoarseLight[glyph * CoarsePoints + p] = coarseLight[p] / coarseLightNorm;
                        CoarseDark[glyph * CoarsePoints + p] = coarseInk[p] / coarseDarkNorm;
                    }
                }
            }
        }

        /// <summary>Offset of the templates of <paramref name="glyph"/> under blur <paramref name="blur"/> in <see cref="Ink"/>, <see cref="Light"/> and <see cref="Dark"/>.</summary>
        internal static int Offset(int blur, int glyph) => (blur * Glyphs + glyph) * Points;

        /// <summary>Tile-local coordinate of grid index <paramref name="i"/> on either axis of a grid of <paramref name="side"/> points.</summary>
        private static double GridPoint(int i, int side) => (i + 0.5) * PetalLayout.KanaTile / side;

        /// <summary>
        /// Coverage on the template raster of the tile's inside (<paramref name="glyph"/> −1) or of a
        /// glyph's ink: raster point <c>a</c> is at <c>−4 + a / 2</c> units; each value is the share of
        /// its 4 × 4 sub-points <c>(m − 1.5) / 8</c> units around it that are covered.
        /// </summary>
        private static double[] Raster(int glyph)
        {
            var table = new double[RasterSide * RasterSide];
            for (var b = 0; b < RasterSide; b++)
            {
                for (var a = 0; a < RasterSide; a++)
                {
                    var u0 = -RasterMargin + a * RasterStep;
                    var v0 = -RasterMargin + b * RasterStep;
                    var hits = 0;
                    for (var n = 0; n < 4; n++)
                    {
                        for (var m = 0; m < 4; m++)
                        {
                            var u = u0 + (m - 1.5) / 8.0;
                            var v = v0 + (n - 1.5) / 8.0;
                            var covered = glyph < 0 ? PetalLayout.KanaInside(u, v) : PetalLayout.KanaInkedUnchecked(glyph, u, v);
                            if (covered)
                                hits++;
                        }
                    }

                    table[b * RasterSide + a] = hits / 16.0;
                }
            }

            return table;
        }

        // Bilinear sampling only reads two neighbouring coordinates per grid point.
        private static int[] SampledAxes(bool includeCoarse)
        {
            var used = new bool[RasterSide];
            void AddGrid(int grid)
            {
                for (var i = 0; i < grid; i++)
                {
                    var lo = (int)Math.Floor((GridPoint(i, grid) + RasterMargin) / RasterStep);
                    used[lo] = used[lo + 1] = true;
                }
            }

            AddGrid(KanaGrid);
            if (includeCoarse)
                AddGrid(KanaCoarseGrid);
            return Enumerable.Range(0, RasterSide).Where(i => used[i]).ToArray();
        }

        private static double[] BlurWeights(double sigma)
        {
            var reach = (int)Math.Ceiling(3.0 * sigma / RasterStep);
            var weights = new double[2 * reach + 1];
            for (var k = -reach; k <= reach; k++)
            {
                var d = k * RasterStep;
                weights[k + reach] = Math.Exp(-(d * d) / (2.0 * sigma * sigma));
            }

            var sum = PetalMath.SumIdentity;
            foreach (var weight in weights)
                sum += weight;
            for (var i = 0; i < weights.Length; i++)
                weights[i] /= sum;
            return weights;
        }

        // Compute just the columns used by the vertical pass and just the rows
        // consumed by SampleRaster. Each sum retains the reference tap order.
        private static void BlurRaster(double[] table, int[] axes, double[] weights, double[] pass, double[] output)
        {
            var reach = weights.Length / 2;
            foreach (var x in axes)
            {
                var first = Math.Max(-x, -reach);
                var last = Math.Min(RasterSide - 1 - x, reach);
                for (var at = x; at < pass.Length; at += RasterSide)
                {
                    var sum = 0.0;
                    for (var k = first; k <= last; k++)
                        sum += weights[k + reach] * table[at + k];
                    pass[at] = sum;
                }
            }

            foreach (var y in axes)
            {
                var first = Math.Max(-y, -reach);
                var last = Math.Min(RasterSide - 1 - y, reach);
                foreach (var x in axes)
                {
                    var at = y * RasterSide + x;
                    var sum = 0.0;
                    for (var k = first; k <= last; k++)
                        sum += weights[k + reach] * pass[at + k * RasterSide];
                    output[at] = sum;
                }
            }
        }

        /// <summary>A blurred raster at the <paramref name="side"/> × <paramref name="side"/> grid points (bilinear) into <paramref name="output"/>, mean-centred.</summary>
        private static void SampleRaster(double[] table, int side, Span<double> output)
        {
            for (var j = 0; j < side; j++)
            {
                for (var i = 0; i < side; i++)
                {
                    var fa = (GridPoint(i, side) + RasterMargin) / RasterStep;
                    var fb = (GridPoint(j, side) + RasterMargin) / RasterStep;
                    var a0 = (int)Math.Floor(fa);
                    var b0 = (int)Math.Floor(fb);
                    var ta = fa - a0;
                    var tb = fb - b0;
                    var top = table[b0 * RasterSide + a0] * (1.0 - ta) + table[b0 * RasterSide + a0 + 1] * ta;
                    var bottom = table[(b0 + 1) * RasterSide + a0] * (1.0 - ta) + table[(b0 + 1) * RasterSide + a0 + 1] * ta;
                    output[j * side + i] = top * (1.0 - tb) + bottom * tb;
                }
            }

            var n = side * side;
            var sum = PetalMath.SumIdentity;
            for (var p = 0; p < n; p++)
                sum += output[p];
            var mean = sum / n;
            for (var p = 0; p < n; p++)
                output[p] -= mean;
        }

        /// <summary>The length of a vector, at least <c>1e-12</c>.</summary>
        private static double Norm(ReadOnlySpan<double> values)
        {
            var sum = PetalMath.SumIdentity;
            foreach (var value in values)
                sum += value * value;
            return PetalMath.Max(Math.Sqrt(sum), 1e-12);
        }
    }

    /// <summary>
    /// The working memory of the band reader (<c>observe_band</c> and <c>read_kana</c> of the
    /// reference), reused across captures. One idle reader is kept. Each reader is used by
    /// one thread at a time.
    /// </summary>
    internal sealed class Reader
    {
        private static Reader? idle;

        private readonly double[] samples = new double[ReaderTables.Points];
        private double[]? cachedSamples;
        private byte[]? compactTaps;

        // the pilots kept after the coarse search, then the pilots found
        private readonly int[] coarseTile = new int[Pilots];
        private readonly double[] coarseX = new double[Pilots];
        private readonly double[] coarseY = new double[Pilots];
        private readonly double[] foundCentreX = new double[Pilots];
        private readonly double[] foundCentreY = new double[Pilots];
        private readonly double[] foundShiftX = new double[Pilots];
        private readonly double[] foundShiftY = new double[Pilots];
        private readonly double[] foundLevel = new double[Pilots];
        private readonly bool[] foundLight = new bool[Pilots];
        private readonly double[] lineX = new double[Pilots];
        private readonly double[] lineY = new double[Pilots];

        // the shift field: per axis a₀ + a₁·x + a₂·y
        private readonly double[] fieldX = new double[3];
        private readonly double[] fieldY = new double[3];
        private readonly double[] scores = new double[PetalGlyphs.GlyphCount];
        private readonly double[] tileLevels = new double[KanaDataTiles];
        private readonly double[] lightScores = new double[KanaDataTiles * PetalGlyphs.GlyphCount];
        private readonly double[] darkScores = new double[KanaDataTiles * PetalGlyphs.GlyphCount];

        // codewords and their byte confidences
        private readonly byte[] polarity = new byte[KanaPolarityWordLength];
        private readonly double[] polarityConfidence = new double[KanaPolarityWordLength];
        private readonly byte[] glyphs = new byte[KanaGlyphWordLength];
        private readonly double[] glyphConfidence = new double[KanaGlyphWordLength];

        private PetalLuma? image;
        private PetalPose pose;
        private int count;
        private int coarseCount;
        private double fieldCentre;

        /// <summary>The index into <see cref="KanaBlurs"/> the pilots chose.</summary>
        public int Blur { get; private set; }

        /// <summary>Pilots found.</summary>
        public int FoundCount { get; private set; }

        /// <summary>Per data tile of the observed band: whether it was read, and what was decided.</summary>
        public bool[] TileRead { get; } = new bool[KanaDataTiles];

        public bool[] TileLight { get; } = new bool[KanaDataTiles];

        public double[] TileMargin { get; } = new double[KanaDataTiles];

        public byte[] TileGlyph { get; } = new byte[KanaDataTiles];

        public double[] TileLead { get; } = new double[KanaDataTiles];

        public static Reader Lease() => Interlocked.Exchange(ref idle, null) ?? new Reader();

        public static void Return(Reader reader)
        {
            // an idle reader keeps no image alive
            reader.image = null;
            Volatile.Write(ref idle, reader);
        }

        /// <summary>Sample once at the square pose. Reuse the raw taps only if the
        /// polarity word verifies and gives us both background levels.</summary>
        internal bool TryCompactBand(PetalLuma luma, PetalPose square, PetalLaneHeader header, int band, PetalKanaResult?[] results)
        {
            image = luma;
            pose = square;
            const int points = ReaderTables.CoarsePoints;
            var taps = compactTaps ??= new byte[KanaDataTiles * points];
            var tiles = DataTiles(band);
            var missing = 0;
            for (var i = 0; i < tiles.Length; i++)
            {
                var tile = tiles[i];
                TileRead[i] = TileInImage(tile);
                if (i % 2 == 1 && (!TileRead[i - 1] || !TileRead[i]) && ++missing > KanaGlyphParityLength)
                    return false;
                if (!TileRead[i])
                    continue;
                var sum = SampleRaw(PetalLayout.TileXTable[tile], PetalLayout.TileYTable[tile], 0, 0, ReaderTables.CoarseGrid);
                if (!double.IsFinite(sum))
                    return false;
                var level = 0;
                for (var p = 0; p < points; p++)
                {
                    var tap = (byte)(samples[p] + 0.5);
                    taps[i * points + p] = tap;
                    level += tap;
                }
                tileLevels[i] = level;
            }

            if (RecoverPolarity(band, header, TileRead, tileLevels) is not { } verified)
                return false;
            var signs = EncodeKanaLane(Lane(band, false), verified.Result.Data);
            Span<int> sums = [0, 0];
            Span<int> counts = [0, 0];
            for (var i = 0; i < KanaDataTiles; i++)
            {
                if (!TileRead[i])
                    continue;
                var s = IsLight(i, signs) ? 1 : 0;
                sums[s] += (int)tileLevels[i];
                counts[s] += points;
            }
            if (counts[0] == 0 || counts[1] == 0)
                return false;
            ReadOnlySpan<int> pedestals = [(sums[0] + counts[0] / 2) / counts[0], (sums[1] + counts[1] / 2) / counts[1]];
            Span<byte> masks = stackalloc byte[KanaDataTiles];
            NeighbourMasks(band, signs, masks);
            var savedThrough = 0;
            var result = SoftWord(band, verified.Header, signs, TileRead, default, default, null,
                ref savedThrough, masks: masks, compact: new CompactPass(taps, pedestals));
            if (result is null)
                return false;
            results[2 * band] = verified;
            results[2 * band + 1] = result;
            return true;
        }

        /// <summary>Reads band <paramref name="band"/>'s two lanes into <paramref name="results"/> (at <c>2 · band</c> and <c>2 · band + 1</c>).</summary>
        public void ReadBand(PetalLuma luma, PetalDecodedFrame frame, PetalLaneHeader header, int band, PetalKanaResult?[] results)
        {
            if (!Observe(luma, frame, band))
                return;
            Array.Clear(polarity);
            Array.Fill(polarityConfidence, double.MaxValue);
            Array.Clear(glyphs);
            Array.Fill(glyphConfidence, double.MaxValue);
            for (var i = 0; i < KanaDataTiles; i++)
            {
                var read = TileRead[i];
                var light = read && TileLight[i];
                var margin = read ? TileMargin[i] : 0.0;
                var glyph = read ? TileGlyph[i] : 0;
                var lead = read ? TileLead[i] : 0.0;
                if (i < KanaPolarityWordLength * 8)
                {
                    if (light)
                        polarity[i / 8] |= (byte)(1 << (7 - i % 8));
                    polarityConfidence[i / 8] = PetalMath.Min(polarityConfidence[i / 8], margin);
                }

                glyphs[i / 2] |= (byte)(i % 2 == 0 ? glyph << 4 : glyph);
                glyphConfidence[i / 2] = PetalMath.Min(glyphConfidence[i / 2], lead);
            }

            results[2 * band] = DecodeKanaWord(Lane(band, glyph: false), header, polarity, polarityConfidence)
                ?? RecoverPolarity(band, header, TileRead, tileLevels);
            results[2 * band + 1] = DecodeKanaWord(Lane(band, glyph: true), header, glyphs, glyphConfidence);
            if (results[2 * band + 1] is null && results[2 * band] is { } verified)
                results[2 * band + 1] = RecoverGlyphs(band, verified, TileRead, lightScores, darkScores, this);
        }

        /// <summary>Both grids use half the fitted correction from the square's pose.</summary>
        internal (byte Glyph, double Probability) ResampleGlyph(int tile, bool light, int cacheIndex, int mask)
        {
            const double half = PetalLayout.KanaTile / 2.0;
            const int points = ReaderTables.Interior.Count;
            const int coarse = ReaderTables.CoarsePoints;
            var broad = Blur == ReaderTables.Blurred.Blur;
            var start = cacheIndex * (coarse + 1);
            double energy;
            if (cacheIndex >= 0 && mask >= 0)
            {
                var cache = cachedSamples!;
                cache.AsSpan(start, coarse).CopyTo(samples);
                energy = cache[start + coarse];
            }
            else
            {
                var x = PetalLayout.TileXTable[tile];
                var y = PetalLayout.TileYTable[tile];
                ShiftAt(x + half, y + half, out var sx, out var sy);
                ReadOnlySpan<double> grid = broad ? ReaderTables.CoarseGrid
                    : ReaderTables.Grid.AsSpan(ReaderTables.Interior.Inset, ReaderTables.Interior.Side);
                SampleTile(x, y, sx * 0.5, sy * 0.5, grid, out energy);
                if (cacheIndex >= 0)
                {
                    var cache = cachedSamples ??= new double[KanaDataTiles * (coarse + 1)];
                    samples.AsSpan(0, coarse).CopyTo(cache.AsSpan(start));
                    cache[start + coarse] = energy;
                }
            }

            if (broad)
            {
                var weights = mask < 0
                    ? (light ? ReaderTables.Blurred.Light : ReaderTables.Blurred.Dark)
                    : (light ? ReaderTables.Blurred.Neighbours.Light : ReaderTables.Blurred.Neighbours.Dark);
                Array.Clear(scores);
                for (var p = 0; p < ReaderTables.CoarsePoints; p++)
                {
                    var at = p * PetalGlyphs.GlyphCount;
                    var sample = samples[p];
                    for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
                        scores[g] += sample * weights[at + g];
                }

                if (mask >= 0)
                {
                    var bias = light ? ReaderTables.Blurred.Neighbours.LightBias : ReaderTables.Blurred.Neighbours.DarkBias;
                    for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
                        scores[g] -= bias[mask * PetalGlyphs.GlyphCount + g];
                }

                return BlurredGlyph(scores, energy, corrected: mask >= 0);
            }

            var templates = light ? ReaderTables.Interior.Light : ReaderTables.Interior.Dark;
            var root = Math.Sqrt(energy);
            for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
            {
                var offset = (Blur * PetalGlyphs.GlyphCount + g) * points;
                scores[g] = energy <= 1e-9 ? 0.0 : Dot(templates.AsSpan(offset, points)) / root;
            }

            return SoftGlyph(scores);
        }

        /// <summary>
        /// Reads band <paramref name="band"/>'s data tiles into the tile arrays; <see langword="false"/>
        /// when fewer than two pilots are found or the pilots show no contrast between light and dark
        /// tiles.
        /// </summary>
        public bool Observe(PetalLuma luma, PetalDecodedFrame frame, int band)
        {
            image = luma;
            pose = frame.Pose;
            var tileX = PetalLayout.TileXTable;
            var tileY = PetalLayout.TileYTable;
            var pilotTiles = PetalLayout.KanaPilotTileTable.Slice(band * Pilots, Pilots);
            // coarse search of every pilot in view
            coarseCount = 0;
            foreach (var tile in pilotTiles)
            {
                if (!TileInImage(tile))
                    continue;
                CoarsePilot(tile, out var shiftX, out var shiftY, out var score);
                if (score < PilotCoarseMin)
                    continue;
                coarseTile[coarseCount] = tile;
                coarseX[coarseCount] = shiftX;
                coarseY[coarseCount] = shiftY;
                coarseCount++;
            }

            if (coarseCount < 2)
                return false;
            // the blur under which the pilots, each at its best shift within a unit, correlate best
            Blur = 0;
            var best = double.MinValue;
            for (var index = 0; index < KanaBlurValues.Length; index++)
            {
                var sum = PetalMath.SumIdentity;
                for (var c = 0; c < coarseCount; c++)
                {
                    RefinePilot(coarseTile[c], index, coarseX[c], coarseY[c], RefineCoarse, out _, out _, out var score);
                    sum += score;
                }

                if (sum > best)
                {
                    best = sum;
                    Blur = index;
                }
            }

            const double half = PetalLayout.KanaTile / 2.0;
            var found = 0;
            for (var c = 0; c < coarseCount; c++)
            {
                var tile = coarseTile[c];
                RefinePilot(tile, Blur, coarseX[c], coarseY[c], RefineFine, out var shiftX, out var shiftY, out var score);
                if (score < PilotMin)
                    continue;
                var level = SampleTile(tileX[tile], tileY[tile], shiftX, shiftY, ReaderTables.Grid, out _);
                foundCentreX[found] = tileX[tile] + half;
                foundCentreY[found] = tileY[tile] + half;
                foundShiftX[found] = shiftX;
                foundShiftY[found] = shiftY;
                foundLevel[found] = level;
                foundLight[found] = PetalLayout.KanaPilotSymbolTable[PetalLayout.TilePilotTable[tile]].Light;
                found++;
            }

            FoundCount = found;
            if (found < 2)
                return false;
            FitShiftField();
            if (!LevelLine(light: true, out var lightIntercept, out var lightSlope)
                || !LevelLine(light: false, out var darkIntercept, out var darkSlope))
            {
                return false;
            }

            var inside = ReaderTables.Inside.AsSpan(Blur * ReaderTables.Points, ReaderTables.Points);
            var dataTiles = PetalLayout.KanaDataTileTable.Slice(band * KanaDataTiles, KanaDataTiles);
            for (var i = 0; i < KanaDataTiles; i++)
            {
                var tile = dataTiles[i];
                TileRead[i] = false;
                if (!TileInImage(tile))
                    continue;
                var (x0, y0) = (tileX[tile], tileY[tile]);
                var (centreX, centreY) = (x0 + half, y0 + half);
                ShiftAt(centreX, centreY, out var shiftX, out var shiftY);
                var mean = SampleTile(x0, y0, shiftX, shiftY, ReaderTables.Grid, out var energy);
                var x = (centreX - PetalLayout.Canvas / 2.0) / 512.0;
                var high = lightIntercept + lightSlope * x;
                var low = darkIntercept + darkSlope * x;
                var halfContrast = (high - low) / 2.0;
                if (halfContrast <= 1.0)
                    continue;
                var threshold = Midpoint(high, low);
                // a light template is the inside less the ink, so one dot product with the inside and
                // one with each glyph's ink give both polarities' correlations
                var offset = i * PetalGlyphs.GlyphCount;
                if (energy > 1e-9)
                {
                    var root = Math.Sqrt(energy);
                    var insideDot = Dot(inside);
                    for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
                    {
                        var inkDot = Dot(ReaderTables.Ink.AsSpan(ReaderTables.Offset(Blur, g), ReaderTables.Points));
                        var norms = Blur * PetalGlyphs.GlyphCount + g;
                        var light = (insideDot - inkDot) / ReaderTables.LightNorm[norms] / root;
                        var dark = inkDot / ReaderTables.DarkNorm[norms] / root;
                        lightScores[offset + g] = light;
                        darkScores[offset + g] = dark;
                        scores[g] = PetalMath.Max(light, dark);
                    }
                }
                else
                {
                    Array.Clear(scores);
                    Array.Clear(lightScores, offset, PetalGlyphs.GlyphCount);
                    Array.Clear(darkScores, offset, PetalGlyphs.GlyphCount);
                }

                var first = 0;
                for (var g = 1; g < PetalGlyphs.GlyphCount; g++)
                {
                    if (scores[g] > scores[first])
                        first = g;
                }

                // the runner-up: Rust `fold(f64::MIN, f64::max)` over the other glyphs in order
                var second = double.MinValue;
                for (var g = 0; g < PetalGlyphs.GlyphCount; g++)
                {
                    if (g != first)
                        second = PetalMath.Max(second, scores[g]);
                }

                TileRead[i] = true;
                tileLevels[i] = mean;
                TileLight[i] = mean > threshold;
                TileMargin[i] = Math.Abs(mean - threshold) / halfContrast;
                TileGlyph[i] = (byte)first;
                TileLead[i] = scores[first] - second;
            }

            return true;
        }

        /// <summary>
        /// Samples the tile whose top-left corner is <c>(x, y)</c> (square coordinates), moved by the
        /// shift, at the grid points into <see cref="samples"/>: the pose maps the tile's centre
        /// <c>o</c> and the points one unit to its right and below it (<c>o + u</c>, <c>o + v</c>), and
        /// grid point <c>(a, b)</c> from the centre is sampled at <c>(o + b·v) + a·u</c>.
        /// Leaves raw luminance in <see cref="samples"/> and returns the sum.
        /// </summary>
        private double SampleRaw(double x, double y, double shiftX, double shiftY, ReadOnlySpan<double> grid)
        {
            var luma = image!;
            const double half = PetalLayout.KanaTile / 2.0;
            var cx = x + half + shiftX;
            var cy = y + half + shiftY;
            pose.Apply(cx, cy, out var ox, out var oy);
            pose.Apply(cx + 1.0, cy, out var rightX, out var rightY);
            pose.Apply(cx, cy + 1.0, out var downX, out var downY);
            var (ux, uy) = (rightX - ox, rightY - oy);
            var (vx, vy) = (downX - ox, downY - oy);
            var side = grid.Length;
            var sum = 0.0;
            for (var j = 0; j < side; j++)
            {
                var b = grid[j] - half;
                var (rowX, rowY) = (ox + b * vx, oy + b * vy);
                for (var i = 0; i < side; i++)
                {
                    var a = grid[i] - half;
                    var value = luma.Sample(rowX + a * ux, rowY + a * uy);
                    samples[j * side + i] = value;
                    sum += value;
                }
            }

            return sum;
        }

        /// <summary>Centre the samples and record their mean and energy for correlation.</summary>
        private double SampleTile(double x, double y, double shiftX, double shiftY, ReadOnlySpan<double> grid, out double energy)
        {
            var sum = SampleRaw(x, y, shiftX, shiftY, grid);
            var n = grid.Length * grid.Length;
            var mean = sum / n;
            energy = 0.0;
            for (var k = 0; k < n; k++)
            {
                var centred = samples[k] - mean;
                samples[k] = centred;
                energy += centred * centred;
            }

            count = n;
            return mean;
        }

        /// <summary>The dot product of the last samples with a template (summed from −0 like Rust's <c>Iterator::sum</c>).</summary>
        private double Dot(ReadOnlySpan<double> template)
        {
            var sum = PetalMath.SumIdentity;
            for (var k = 0; k < count; k++)
                sum += samples[k] * template[k];
            return sum;
        }

        /// <summary>Correlation of the last samples (mean-centred, energy <paramref name="energy"/>) with a unit, mean-centred template.</summary>
        private double Correlate(ReadOnlySpan<double> template, double energy) =>
            energy <= 1e-9 ? 0.0 : Dot(template) / Math.Sqrt(energy);

        /// <summary>Whether every corner of <paramref name="tile"/> maps inside the image.</summary>
        private bool TileInImage(int tile)
        {
            var luma = image!;
            const double side = PetalLayout.KanaTile;
            var (x, y) = (PetalLayout.TileXTable[tile], PetalLayout.TileYTable[tile]);
            for (var corner = 0; corner < 4; corner++)
            {
                var u = corner % 2 == 1 ? side : 0.0;
                var v = corner >= 2 ? side : 0.0;
                pose.Apply(x + u, y + v, out var px, out var py);
                if (!(px >= 0.0 && py >= 0.0 && px < luma.Width && py < luma.Height))
                    return false;
            }

            return true;
        }

        /// <summary>
        /// How far (canvas units) the pose can miss a pilot centred <paramref name="y"/> units down the
        /// square (negative above it): 4 units at the square's edge, growing by 10 over a band's
        /// 290-unit height, because a lens's distortion grows away from the square the pose was fitted to.
        /// </summary>
        private static double PilotReach(double y)
        {
            var beyond = y < 0.0 ? -y : y - PetalLayout.Canvas;
            return 4.0 + 10.0 * PetalMath.Min(PetalMath.Max(beyond, 0.0) / 290.0, 1.2);
        }

        /// <summary>The template a pilot tile is matched with under blur <paramref name="blur"/> (unit, fine grid).</summary>
        private static ReadOnlySpan<double> PilotTemplate(int tile, int blur)
        {
            var symbol = PetalLayout.KanaPilotSymbolTable[PetalLayout.TilePilotTable[tile]];
            var table = symbol.Light ? ReaderTables.Light : ReaderTables.Dark;
            return table.AsSpan(ReaderTables.Offset(blur, symbol.Glyph), ReaderTables.Points);
        }

        /// <summary>The correlation of a pilot tile's samples, moved by the shift, with its template under <paramref name="blur"/>.</summary>
        private double PilotScore(int tile, int blur, double shiftX, double shiftY)
        {
            SampleTile(PetalLayout.TileXTable[tile], PetalLayout.TileYTable[tile], shiftX, shiftY, ReaderTables.Grid, out var energy);
            return Correlate(PilotTemplate(tile, blur), energy);
        }

        /// <summary>
        /// Coarse search of a pilot: shifts on a <see cref="CoarseStep"/> grid within its
        /// <see cref="PilotReach"/>, <c>dy</c> outer and <c>dx</c> inner, sampled on the coarse grid
        /// under the coarse template; a later shift wins only with a larger correlation.
        /// </summary>
        private void CoarsePilot(int tile, out double bestX, out double bestY, out double bestScore)
        {
            var symbol = PetalLayout.KanaPilotSymbolTable[PetalLayout.TilePilotTable[tile]];
            var template = (symbol.Light ? ReaderTables.CoarseLight : ReaderTables.CoarseDark)
                .AsSpan(symbol.Glyph * ReaderTables.CoarsePoints, ReaderTables.CoarsePoints);
            var (x, y) = (PetalLayout.TileXTable[tile], PetalLayout.TileYTable[tile]);
            var reach = PilotReach(y + PetalLayout.KanaTile / 2.0);
            var steps = (int)Math.Floor(reach / CoarseStep);
            (bestX, bestY, bestScore) = (0.0, 0.0, double.MinValue);
            for (var dy = -steps; dy <= steps; dy++)
            {
                for (var dx = -steps; dx <= steps; dx++)
                {
                    var (shiftX, shiftY) = (CoarseStep * dx, CoarseStep * dy);
                    SampleTile(x, y, shiftX, shiftY, ReaderTables.CoarseGrid, out var energy);
                    var score = Correlate(template, energy);
                    if (score > bestScore)
                        (bestX, bestY, bestScore) = (shiftX, shiftY, score);
                }
            }
        }

        /// <summary>
        /// Refines a pilot's shift under <paramref name="blur"/>: the best of the shifts one step around
        /// it, for each of <paramref name="steps"/> in turn (ties keep the earlier).
        /// </summary>
        private void RefinePilot(int tile, int blur, double startX, double startY, double[] steps, out double bestX, out double bestY, out double bestScore)
        {
            (bestX, bestY) = (startX, startY);
            bestScore = PilotScore(tile, blur, startX, startY);
            foreach (var step in steps)
            {
                var (centreX, centreY) = (bestX, bestY);
                for (var dy = -1; dy <= 1; dy++)
                {
                    for (var dx = -1; dx <= 1; dx++)
                    {
                        if (dx == 0 && dy == 0)
                            continue;
                        var (shiftX, shiftY) = (centreX + step * dx, centreY + step * dy);
                        var score = PilotScore(tile, blur, shiftX, shiftY);
                        if (score > bestScore)
                            (bestX, bestY, bestScore) = (shiftX, shiftY, score);
                    }
                }
            }
        }

        /// <summary>
        /// Fits the band's shift field to the found pilots: per axis an affine function of the tile
        /// centre (<c>x</c> scaled by 512 around the square's middle, <c>y</c> by 145 around the
        /// pilots' mean) by least squares, or their mean shift when fewer than three pilots (or a
        /// singular system) fit one.
        /// </summary>
        private void FitShiftField()
        {
            var n = (double)FoundCount;
            var sumY = PetalMath.SumIdentity;
            for (var p = 0; p < FoundCount; p++)
                sumY += foundCentreY[p];
            fieldCentre = sumY / n;
            var meanX = PetalMath.SumIdentity;
            for (var p = 0; p < FoundCount; p++)
                meanX += foundShiftX[p];
            var meanY = PetalMath.SumIdentity;
            for (var p = 0; p < FoundCount; p++)
                meanY += foundShiftY[p];
            (fieldX[0], fieldX[1], fieldX[2]) = (meanX / n, 0.0, 0.0);
            (fieldY[0], fieldY[1], fieldY[2]) = (meanY / n, 0.0, 0.0);
            if (FoundCount < 3)
                return;
            Span<double> normal = stackalloc double[9];
            Span<double> rightX = stackalloc double[3];
            Span<double> rightY = stackalloc double[3];
            Span<double> basis = stackalloc double[3];
            normal.Clear();
            rightX.Clear();
            rightY.Clear();
            for (var p = 0; p < FoundCount; p++)
            {
                basis[0] = 1.0;
                basis[1] = (foundCentreX[p] - PetalLayout.Canvas / 2.0) / 512.0;
                basis[2] = (foundCentreY[p] - fieldCentre) / 145.0;
                for (var i = 0; i < 3; i++)
                {
                    for (var j = 0; j < 3; j++)
                        normal[i * 3 + j] += basis[i] * basis[j];
                    rightX[i] += basis[i] * foundShiftX[p];
                    rightY[i] += basis[i] * foundShiftY[p];
                }
            }

            Span<double> solvedX = stackalloc double[3];
            Span<double> solvedY = stackalloc double[3];
            if (!Solve3(normal, rightX, solvedX) || !Solve3(normal, rightY, solvedY))
                return;
            solvedX.CopyTo(fieldX);
            solvedY.CopyTo(fieldY);
        }

        /// <summary>The shift of the field at the tile centre <c>(x, y)</c>.</summary>
        private void ShiftAt(double x, double y, out double shiftX, out double shiftY)
        {
            var b1 = (x - PetalLayout.Canvas / 2.0) / 512.0;
            var b2 = (y - fieldCentre) / 145.0;
            shiftX = fieldX[0] * 1.0 + fieldX[1] * b1 + fieldX[2] * b2;
            shiftY = fieldY[0] * 1.0 + fieldY[1] * b1 + fieldY[2] * b2;
        }

        /// <summary>
        /// Solves the 3 × 3 system <c>normal · s = right</c> by Gauss–Jordan elimination with partial
        /// pivoting into <paramref name="solution"/>; <see langword="false"/> when a pivot is below
        /// <c>1e-9</c>. Of equal pivots the last wins, as Rust's <c>max_by</c> picks.
        /// </summary>
        private static bool Solve3(ReadOnlySpan<double> normal, ReadOnlySpan<double> right, Span<double> solution)
        {
            Span<double> m = stackalloc double[9];
            Span<double> r = stackalloc double[3];
            normal.CopyTo(m);
            right.CopyTo(r);
            for (var col = 0; col < 3; col++)
            {
                var pivot = col;
                for (var row = col + 1; row < 3; row++)
                {
                    if (PetalMath.TotalCompare(Math.Abs(m[row * 3 + col]), Math.Abs(m[pivot * 3 + col])) >= 0)
                        pivot = row;
                }

                if (Math.Abs(m[pivot * 3 + col]) < 1e-9)
                    return false;
                for (var k = 0; k < 3; k++)
                    (m[col * 3 + k], m[pivot * 3 + k]) = (m[pivot * 3 + k], m[col * 3 + k]);
                (r[col], r[pivot]) = (r[pivot], r[col]);
                for (var row = 0; row < 3; row++)
                {
                    if (row == col)
                        continue;
                    var factor = m[row * 3 + col] / m[col * 3 + col];
                    for (var k = col; k < 3; k++)
                        m[row * 3 + k] -= factor * m[col * 3 + k];
                    r[row] -= factor * r[col];
                }
            }

            solution[0] = r[0] / m[0];
            solution[1] = r[1] / m[4];
            solution[2] = r[2] / m[8];
            return true;
        }

        /// <summary>
        /// A level that varies linearly across the band, fitted by least squares to the levels of the
        /// light (<paramref name="light"/>) or dark found pilots against <c>(x − 512) / 512</c>; a
        /// constant when the pilots do not spread. <see langword="false"/> without such pilots.
        /// </summary>
        private bool LevelLine(bool light, out double intercept, out double slope)
        {
            (intercept, slope) = (0.0, 0.0);
            var points = 0;
            for (var p = 0; p < FoundCount; p++)
            {
                if (foundLight[p] != light)
                    continue;
                lineX[points] = (foundCentreX[p] - PetalLayout.Canvas / 2.0) / 512.0;
                lineY[points] = foundLevel[p];
                points++;
            }

            if (points == 0)
                return false;
            var n = (double)points;
            var sumX = PetalMath.SumIdentity;
            for (var p = 0; p < points; p++)
                sumX += lineX[p];
            var mx = sumX / n;
            var sumY = PetalMath.SumIdentity;
            for (var p = 0; p < points; p++)
                sumY += lineY[p];
            var my = sumY / n;
            var sxx = PetalMath.SumIdentity;
            for (var p = 0; p < points; p++)
                sxx += (lineX[p] - mx) * (lineX[p] - mx);
            if (sxx < 1e-6)
            {
                intercept = my;
                return true;
            }

            var sxy = PetalMath.SumIdentity;
            for (var p = 0; p < points; p++)
                sxy += (lineX[p] - mx) * (lineY[p] - my);
            slope = sxy / sxx;
            intercept = my - slope * mx;
            return true;
        }
    }
}
