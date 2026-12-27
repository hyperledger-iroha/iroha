using System.Diagnostics;

namespace Hyperledger.Iroha.Petal;

/// <summary>Limits of a scan session.</summary>
public sealed record PetalScanLimits
{
    private readonly TimeSpan idleTimeout = TimeSpan.FromSeconds(30);
    private readonly TimeSpan absoluteTimeout = TimeSpan.FromSeconds(180);
    private readonly PetalAssemblerLimits assembler = PetalAssemblerLimits.Default;
    private readonly PetalDecodeOptions decode = PetalDecodeOptions.Default;

    /// <summary>The reference defaults: 30 s idle, 180 s absolute, default assembler and decoder.</summary>
    public static PetalScanLimits Default { get; } = new();

    /// <summary>Forget a half-received stream after this long without progress (whole milliseconds).</summary>
    /// <exception cref="ArgumentOutOfRangeException">The value is negative.</exception>
    public TimeSpan IdleTimeout
    {
        get => idleTimeout;
        init
        {
            ArgumentOutOfRangeException.ThrowIfLessThan(value, TimeSpan.Zero);
            idleTimeout = value;
        }
    }

    /// <summary>Forget a stream that has not finished this long after it started (whole milliseconds).</summary>
    /// <exception cref="ArgumentOutOfRangeException">The value is negative.</exception>
    public TimeSpan AbsoluteTimeout
    {
        get => absoluteTimeout;
        init
        {
            ArgumentOutOfRangeException.ThrowIfLessThan(value, TimeSpan.Zero);
            absoluteTimeout = value;
        }
    }

    /// <summary>Assembler memory and size limits.</summary>
    public PetalAssemblerLimits Assembler
    {
        get => assembler;
        init
        {
            ArgumentNullException.ThrowIfNull(value);
            assembler = value;
        }
    }

    /// <summary>Image decoder options.</summary>
    public PetalDecodeOptions Decode
    {
        get => decode;
        init
        {
            ArgumentNullException.ThrowIfNull(value);
            decode = value;
        }
    }
}

/// <summary>Counters for diagnostics and UI hints.</summary>
/// <param name="Frames">Camera frames offered.</param>
/// <param name="Located">Frames in which a code was located, whether or not a lane could be read.</param>
/// <param name="Readable">Frames in which at least one lane decoded.</param>
/// <param name="LaneD">Lane <c>D</c> successes.</param>
/// <param name="FieldLanes">Field lane successes (up to four per frame).</param>
/// <param name="Tracked">Frames read by tracking the previous pose instead of a full search.</param>
/// <param name="Inferred">Frames read with one corner finder hidden and inferred (a hint to move a thumb or the phone).</param>
/// <param name="Merges">Merges of two or more captures of one shown frame.</param>
/// <param name="MergedLanes">Field lanes recovered by merging captures.</param>
/// <param name="TurnTries">Turn lanes tried (each at most once per shown frame).</param>
/// <param name="TurnLanes">Turn lanes read.</param>
/// <param name="KanaTries">Bands tried (each at most once per shown frame).</param>
/// <param name="KanaLanes">Kana lanes read (up to four per shown frame).</param>
/// <param name="SpareTurns">Captures whose bands read a lane that also tried the turn lanes, having time to spare.</param>
public readonly record struct PetalScanStats(
    uint Frames,
    uint Located,
    uint Readable,
    uint LaneD,
    uint FieldLanes,
    uint Tracked,
    uint Inferred,
    uint Merges,
    uint MergedLanes,
    uint TurnTries,
    uint TurnLanes,
    uint KanaTries,
    uint KanaLanes,
    uint SpareTurns);

/// <summary>The kinds of a capture's work a <see cref="PetalScanSession"/> times (see <see cref="PetalWork"/>).</summary>
public enum PetalWorkKind
{
    /// <summary>Finding the code by a full search and taking in the lanes read.</summary>
    Search,

    /// <summary>Following the code from the previous capture's pose and taking in the lanes read.</summary>
    Track,

    /// <summary>Merging the held captures of a shown frame.</summary>
    Merge,

    /// <summary>Reading the kana lanes of <see cref="PetalWork.Count"/> bands.</summary>
    Bands,

    /// <summary>Reading the turn lanes.</summary>
    Turns,
}

/// <summary>
/// A part of a capture's work, as a <see cref="PetalScanSession"/> times it to tell whether a capture
/// has time to spare for the turn lanes (see the session's remarks).
/// </summary>
/// <param name="Kind">What the work is.</param>
/// <param name="Count">The bands read for <see cref="PetalWorkKind.Bands"/>; one otherwise.</param>
public readonly record struct PetalWork(PetalWorkKind Kind, int Count = 1);

/// <summary>Display state after one camera capture.</summary>
public enum PetalScanPhase
{
    /// <summary>No card located.</summary>
    Searching,

    /// <summary>Card located, awaiting a checked beacon.</summary>
    Synchronizing,

    /// <summary>Locked to a stream, gathering independent atoms.</summary>
    Receiving,

    /// <summary>Locked, but rank has stopped growing.</summary>
    Stalled,

    /// <summary>Payload recovered and verified against its CRC.</summary>
    Complete,
}

/// <summary>The result of offering one camera frame.</summary>
public sealed class PetalScanOutcome
{
    internal PetalScanOutcome(
        PetalScanPhase phase,
        PetalDecodeError? error,
        string lanes,
        string merged,
        string turned,
        string kana,
        PetalProgress progress,
        PetalCompletedPayload? completed)
    {
        Phase = phase;
        Error = error;
        Lanes = lanes;
        Merged = merged;
        Turned = turned;
        Kana = kana;
        Progress = progress;
        Completed = completed;
    }

    /// <summary>Display state after this capture.</summary>
    public PetalScanPhase Phase { get; }

    /// <summary>Framing guidance. Applications can localize this using <see cref="Phase"/>.</summary>
    public string Guidance => Phase switch
    {
        PetalScanPhase.Searching => "Fit all four blossoms in view.",
        PetalScanPhase.Synchronizing => "Hold the card steady and in focus.",
        PetalScanPhase.Receiving => "Keep the card in view.",
        PetalScanPhase.Stalled => "Adjust the angle to avoid glare and bring the whole card into focus.",
        PetalScanPhase.Complete => "Transfer verified.",
        _ => throw new InvalidOperationException("Unknown scan phase."),
    };

    /// <summary>
    /// Why the frame produced nothing, when it did not.
    /// <see cref="PetalDecodeError.NoOrientation"/> means a code was located but no
    /// lane could be read (too far, too blurry).
    /// </summary>
    public PetalDecodeError? Error { get; }

    /// <summary>
    /// Lanes that decoded in this capture alone, as letters: <c>D</c> and the sector digits
    /// <c>0</c>–<c>3</c>.
    /// </summary>
    public string Lanes { get; }

    /// <summary>
    /// Field lanes recovered by merging this capture with earlier captures of its shown frame,
    /// as sector digits.
    /// </summary>
    public string Merged { get; }

    /// <summary>
    /// Turn lanes read from this capture, as the sector digits of the field lanes they ride on
    /// (see <see cref="PetalTurns"/>).
    /// </summary>
    public string Turned { get; }

    /// <summary>
    /// Kana lanes read from this capture, as their names in <see cref="PetalKana.Lanes"/> order
    /// (<c>P0</c>, <c>K0</c>, <c>P1</c>, <c>K1</c>, concatenated; see <see cref="PetalKana"/>).
    /// </summary>
    public string Kana { get; }

    /// <summary>Receive progress after this frame.</summary>
    public PetalProgress Progress { get; }

    /// <summary>The finished payload, delivered exactly once.</summary>
    public PetalCompletedPayload? Completed { get; }
}

/// <summary>
/// The receive-side object an app holds while its camera is open: decodes
/// camera frames and reassembles the stream they carry.
/// </summary>
/// <remarks>
/// <para>
/// After a frame decodes, the next frames are first read by tracking the code from
/// its last pose (<see cref="PetalDecoder.Track"/>), which skips the finder search;
/// a full <see cref="PetalDecoder.Decode"/> runs when tracking fails or the last
/// pose is older than <see cref="TrackWindowMilliseconds"/>.
/// </para>
/// <para>
/// A camera can capture a recovery card several times, and noise, display banding or
/// hand shake can cost every one of those captures a field lane. When a capture reads
/// some lane but not every field lane, the session keeps its
/// <see cref="PetalFieldEvidence"/> under the shown frame its decoded lane headers name
/// (a capture whose lanes name different frames is not kept), for the last
/// <see cref="MergeWindow"/> shown frames and at most <see cref="MergeCaptures"/>
/// captures each. From the second such capture on, it merges them
/// (<see cref="PetalDecoder.MergeFields"/>) and offers a recovered lane only when that
/// lane's own header names the same frame. Replacing the active stream drops the held
/// evidence.
/// </para>
/// <para>
/// Every field lane a capture decodes also lets the session read the turn lane on top of it
/// (<see cref="PetalTurns.ReadTurns"/>). A turn lane is tried once per shown frame: the session
/// remembers the last <see cref="TurnMemory"/> it tried and does not look at those petals again.
/// Reading turns costs a slow phone core several times a frame's decode, so after a try that
/// reads no turn lane (a camera too soft or too shaky for the turns) the session passes over the
/// next captures that would try one, one more after every such try, at most
/// <see cref="TurnBackoff"/>, until a try reads a lane again.
/// </para>
/// <para>
/// The katakana bands above and below the square are read the same way
/// (<see cref="PetalKana.ReadKana"/>): each band once per shown frame (the last
/// <see cref="KanaMemory"/> tried are remembered), with its own back-off of at most
/// <see cref="KanaBackoff"/> captures after tries that read no kana lane (a camera that does not see
/// the bands, or too blurred for their glyphs and polarity).
/// </para>
/// <para>
/// The bands go first. A capture that reads no band can try turns immediately.
/// Otherwise, tracked captures can use 90% of the shorter of the last two capture
/// intervals, with <see cref="CaptureBudgetMilliseconds"/> as a baseline. Three
/// steady intervals allow up to 95% of the shortest, capped at 180 ms. An
/// occasional turn read can span two intervals if the next capture's base work
/// still fits. Verified payloads need no more repair lanes.
/// </para>
/// <para>
/// The session times its work on the monotonic clock (<see cref="Stopwatch"/>); a work cost given to
/// the constructor puts a model's costs in place of the measured times, as tests do.
/// </para>
/// <para>
/// A half-received stream is forgotten after <see cref="PetalScanLimits.IdleTimeout"/>
/// without new independent atoms, or <see cref="PetalScanLimits.AbsoluteTimeout"/>
/// after it started. Instances are not thread-safe; see
/// <see cref="PetalCameraAnalyzer"/> for a camera-callback wrapper.
/// </para>
/// </remarks>
public sealed class PetalScanSession
{
    /// <summary>How long (in milliseconds) a decoded pose stays usable for tracking the next frames.</summary>
    public const long TrackWindowMilliseconds = 500;

    /// <summary>Delay before guiding a user to reframe when rank stops advancing.</summary>
    public const long StallMilliseconds = 1_500;

    /// <summary>Shown frames whose captures are held for merging.</summary>
    public const int MergeWindow = 6;

    /// <summary>Captures held per shown frame; a further capture replaces the oldest.</summary>
    public const int MergeCaptures = 4;

    /// <summary>Turn lanes remembered as tried (the four of each of the last <see cref="MergeWindow"/> shown frames).</summary>
    public const int TurnMemory = MergeWindow * PetalLayout.Sectors;

    /// <summary>Most captures passed over after tries that read no turn lane.</summary>
    public const int TurnBackoff = 8;

    /// <summary>Bands remembered as tried (the two of each of the last <see cref="MergeWindow"/> shown frames).</summary>
    public const int KanaMemory = MergeWindow * PetalLayout.KanaBands;

    /// <summary>Most captures passed over after tries that read no kana lane.</summary>
    public const int KanaBackoff = 8;

    /// <summary>
    /// Baseline for optional turn reads after a band succeeds, in milliseconds.
    /// </summary>
    public const double CaptureBudgetMilliseconds = 1000.0 / 30.0;

    private readonly List<Held> held = new();
    private readonly Queue<(PetalLaneHeader Header, int Sector)> tried = new(TurnMemory);
    private readonly Queue<(PetalLaneHeader Header, int Band)> kanaTried = new(KanaMemory);
    private readonly PetalStreamAssembler assembler;
    private long? startedMs;
    private long progressMs;
    private int lastRank;
    private bool captureAccepted = true;
    private uint frames;
    private uint located;
    private uint readable;
    private uint laneD;
    private uint fieldLanes;
    private uint tracked;
    private uint inferred;
    private uint merges;
    private uint mergedLanes;
    private uint turnTries;
    private uint turnLanes;
    private int turnMisses;
    private int turnWait;
    private uint kanaTries;
    private uint kanaLanes;
    private int kanaMisses;
    private int kanaWait;
    private uint spareTurns;
    private PetalDecodedFrame? lastPose;
    private long lastPoseMs;

    /// <summary>What a part of a capture costs, given the milliseconds it took.</summary>
    private readonly Func<PetalWork, double, double> workCost;

    /// <summary>What the last turn try cost, in milliseconds.</summary>
    private double? turnCostMs;
    private long? lastCaptureMs;
    private ulong lastGapMs;
    private ulong olderGapMs;
    private bool triedTurns;

    /// <summary>Creates a session.</summary>
    /// <param name="limits">Limits; <see cref="PetalScanLimits.Default"/> when omitted.</param>
    /// <param name="workCost">
    /// What a part of a capture costs in milliseconds, given the milliseconds it took; the measured
    /// time when omitted.
    /// </param>
    public PetalScanSession(PetalScanLimits? limits = null, Func<PetalWork, double, double>? workCost = null)
    {
        Limits = limits ?? PetalScanLimits.Default;
        assembler = new PetalStreamAssembler(Limits.Assembler);
        this.workCost = workCost ?? (static (_, measuredMs) => measuredMs);
    }

    /// <summary>The limits in force.</summary>
    public PetalScanLimits Limits { get; }

    /// <summary>Diagnostic counters.</summary>
    public PetalScanStats Stats =>
        new(frames, located, readable, laneD, fieldLanes, tracked, inferred, merges, mergedLanes, turnTries, turnLanes, kanaTries, kanaLanes, spareTurns);

    /// <summary>Current progress.</summary>
    public PetalProgress Progress => assembler.Progress;

    /// <summary>
    /// Drops all partial state, the held captures, the turn lanes and bands remembered as tried, any
    /// back-off and the pose used for tracking (counters are kept).
    /// </summary>
    public void Reset()
    {
        assembler.Reset();
        lastPose = null;
        lastCaptureMs = null;
        lastGapMs = 0;
        olderGapMs = 0;
        triedTurns = false;
        ForgetStream();
    }

    private void ForgetStream()
    {
        startedMs = null;
        progressMs = 0;
        lastRank = 0;
        captureAccepted = true;
        held.Clear();
        ForgetTurns();
    }

    /// <summary>Records the current interval and returns the optional turn budget in milliseconds.
    /// A single missed capture cannot raise it. Three regular intervals can reclaim up to
    /// five percentage points, less the observed timing spread.</summary>
    internal double ObserveCadence(long nowMilliseconds, bool followed)
    {
        var gap = lastCaptureMs is { } last ? Elapsed(nowMilliseconds, last) : 0UL;
        gap = gap <= TrackWindowMilliseconds ? Math.Min(200UL, gap) : 0UL;
        var shorter = Math.Min(lastGapMs, gap);
        var shortest = Math.Min(olderGapMs, shorter);
        var spread = Math.Max(olderGapMs, Math.Max(lastGapMs, gap)) - shortest;
        olderGapMs = lastGapMs;
        lastGapMs = gap;
        lastCaptureMs = nowMilliseconds;
        if (!followed)
            return CaptureBudgetMilliseconds;

        var steady = Math.Min(180.0, 0.95 * shortest - spread);
        return Math.Max(CaptureBudgetMilliseconds, Math.Max(0.90 * shorter, steady));
    }

    /// <summary>Offers one camera luma plane captured at monotonic time <paramref name="nowMilliseconds"/>.</summary>
    /// <param name="image">The luma plane.</param>
    /// <param name="nowMilliseconds">Monotonic capture time in milliseconds (for example <see cref="Environment.TickCount64"/>).</param>
    /// <returns>What this frame contributed.</returns>
    public PetalScanOutcome Push(PetalLuma image, long nowMilliseconds)
    {
        ArgumentNullException.ThrowIfNull(image);
        if (startedMs is { } start
            && (Elapsed(nowMilliseconds, progressMs) > WholeMilliseconds(Limits.IdleTimeout)
                || Elapsed(nowMilliseconds, start) > WholeMilliseconds(Limits.AbsoluteTimeout)))
        {
            Reset();
        }

        var turnsBefore = turnTries;
        frames++;
        var pushStarted = Stopwatch.GetTimestamp();
        var followed = lastPose is not null && Elapsed(nowMilliseconds, lastPoseMs) <= TrackWindowMilliseconds
            ? PetalDecoder.Track(image, lastPose, Limits.Decode)
            : null;
        if (followed is not null)
            tracked++;
        var budget = ObserveCadence(nowMilliseconds, followed is not null);
        var result = followed is not null ? PetalDecodeResult.Ok(followed) : PetalDecoder.Decode(image, Limits.Decode);
        var lanes = string.Empty;
        var merged = string.Empty;
        var turnedLanes = string.Empty;
        var kanaLanesRead = string.Empty;
        if (result.Success)
        {
            if (result.Frame.InferredCorner is not null)
                inferred++;
            lastPose = result.Frame;
            lastPoseMs = nowMilliseconds;
            lanes = Absorb(result.Frame);
            var spent = Cost(new PetalWork(followed is not null ? PetalWorkKind.Track : PetalWorkKind.Search), pushStarted);
            var mergesBefore = merges;
            var partStarted = Stopwatch.GetTimestamp();
            if (captureAccepted)
                merged = Merge(image, result.Frame);
            if (merges > mergesBefore)
                spent += Cost(new PetalWork(PetalWorkKind.Merge), partStarted);
            // A rejected identity can share the active stream's short tag.
            if (captureAccepted && !assembler.Progress.Complete)
            {
                var bandsBefore = kanaTries;
                partStarted = Stopwatch.GetTimestamp();
                kanaLanesRead = Kana(image, result.Frame);
                var bands = (int)(kanaTries - bandsBefore);
                if (bands > 0)
                    spent += Cost(new PetalWork(PetalWorkKind.Bands, bands), partStarted);
                var estimate = turnCostMs ?? 2 * spent;
                // Reserve time for the next capture and never borrow twice in succession.
                var fitsPair = budget > CaptureBudgetMilliseconds && !triedTurns
                    && spent + estimate <= 1.5 * budget && 2 * spent + estimate <= 2 * budget;
                if (!assembler.Progress.Complete &&
                    (kanaLanesRead.Length == 0 || spent + estimate <= budget || fitsPair))
                {
                    turnedLanes = Turn(image, result.Frame);
                    if (kanaLanesRead.Length != 0 && turnTries > turnsBefore)
                        spareTurns++;
                }
            }
        }

        triedTurns = turnTries > turnsBefore;
        var found = result.Error is not (PetalDecodeError.NoFinders or PetalDecodeError.UnsupportedImage);
        if (found)
            located++;
        var progress = assembler.Progress;
        if (progress.Rank > lastRank || (progress.Meta is not null && startedMs is null))
        {
            progressMs = nowMilliseconds;
            startedMs ??= nowMilliseconds;
        }

        lastRank = progress.Rank;
        var phase = PhaseAt(nowMilliseconds, found);
        return new PetalScanOutcome(phase, result.Error, lanes, merged, turnedLanes, kanaLanesRead, progress, assembler.TakeCompleted());
    }

    internal PetalScanPhase PhaseAt(long nowMilliseconds, bool found) => Progress switch
    {
        { Complete: true } => PetalScanPhase.Complete,
        { Meta: null } => found ? PetalScanPhase.Synchronizing : PetalScanPhase.Searching,
        _ when Elapsed(nowMilliseconds, progressMs) >= StallMilliseconds => PetalScanPhase.Stalled,
        _ => PetalScanPhase.Receiving,
    };

    /// <summary>What <paramref name="work"/> cost, given that it started at <paramref name="started"/> (a <see cref="Stopwatch"/> timestamp).</summary>
    private double Cost(PetalWork work, long started) =>
        workCost(work, Stopwatch.GetElapsedTime(started).TotalMilliseconds);

    /// <summary>Counts the lanes of a decoded frame and feeds them to the assembler.</summary>
    internal string Absorb(PetalDecodedFrame frame)
    {
        var lanes = frame.Lanes;
        if (frame.D is not null)
            laneD++;
        foreach (var field in frame.Fields)
        {
            if (field is not null)
                fieldLanes++;
        }

        if (lanes.Length > 0)
            readable++;
        var previousMeta = assembler.Progress.Meta;
        captureAccepted = frame.TryFeed(assembler);
        if (previousMeta is not null && assembler.Progress.Meta != previousMeta)
        {
            ForgetStream();
        }

        return lanes;
    }

    /// <summary>
    /// Tries the turn lanes on top of the field lanes this capture decoded, except those already
    /// tried for their shown frame, and offers the atoms of those it reads; after tries that read
    /// nothing it passes over the next captures that would try one (see the class remarks).
    /// </summary>
    internal string Turn(PetalLuma image, PetalDecodedFrame frame)
    {
        Span<bool> skip = stackalloc bool[PetalLayout.Sectors];
        Span<PetalLaneHeader> headers = stackalloc PetalLaneHeader[PetalLayout.Sectors];
        var trying = false;
        for (var sector = 0; sector < PetalLayout.Sectors; sector++)
        {
            skip[sector] = true;
            if (frame.Fields[sector] is not { Data.Length: >= PetalLanes.LaneHeaderLength } field)
                continue;
            headers[sector] = new PetalLaneHeader(field.Data[0], (ushort)((field.Data[1] << 8) | field.Data[2]));
            skip[sector] = tried.Contains((headers[sector], sector));
            trying |= !skip[sector];
        }

        if (!trying)
            return string.Empty;
        if (turnWait > 0)
        {
            turnWait--;
            return string.Empty;
        }

        // a skipped sector is one without a header or one already tried
        for (var sector = 0; sector < PetalLayout.Sectors; sector++)
        {
            if (skip[sector])
                continue;
            if (tried.Count == TurnMemory)
                tried.Dequeue();
            tried.Enqueue((headers[sector], sector));
            turnTries++;
        }

        var readStarted = Stopwatch.GetTimestamp();
        var results = PetalTurns.ReadTurns(image, frame, skip);
        turnCostMs = Cost(new PetalWork(PetalWorkKind.Turns), readStarted);
        var letters = string.Empty;
        for (var sector = 0; sector < PetalLayout.Sectors; sector++)
        {
            if (results[sector] is not { } result || PetalTurns.TurnPacket(headers[sector], sector, result.Data) is not { } packet)
                continue;
            assembler.PushAtoms(packet);
            turnLanes++;
            letters += PetalLanes.Letter(PetalLanes.Field(sector));
        }

        if (letters.Length == 0)
        {
            turnMisses = Math.Min(turnMisses + 1, TurnBackoff);
            turnWait = turnMisses;
        }
        else
        {
            turnMisses = 0;
        }

        return letters;
    }

    /// <summary>
    /// Tries the bands not yet tried for this capture's shown frame and offers the atoms of the kana
    /// lanes they read; after tries that read nothing it passes over the next captures that would try
    /// one (see the class remarks).
    /// </summary>
    internal string Kana(PetalLuma image, PetalDecodedFrame frame)
    {
        if (ShownFrame(frame) is not { } header)
            return string.Empty;
        Span<bool> skip = stackalloc bool[PetalLayout.KanaBands];
        var trying = false;
        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            skip[band] = kanaTried.Contains((header, band));
            trying |= !skip[band];
        }

        if (!trying)
            return string.Empty;
        if (kanaWait > 0)
        {
            kanaWait--;
            return string.Empty;
        }

        for (var band = 0; band < PetalLayout.KanaBands; band++)
        {
            if (skip[band])
                continue;
            if (kanaTried.Count == KanaMemory)
                kanaTried.Dequeue();
            kanaTried.Enqueue((header, band));
            kanaTries++;
        }

        var results = PetalKana.ReadKana(image, frame, header, skip);
        var names = string.Empty;
        foreach (var lane in PetalKana.Lanes)
        {
            if (results[(int)lane] is not { } result || PetalKana.KanaPacket(result.Header, lane, result.Result.Data) is not { } packet)
                continue;
            assembler.PushAtoms(packet);
            kanaLanes++;
            names += PetalKana.Name(lane);
        }

        if (names.Length == 0)
        {
            kanaMisses = Math.Min(kanaMisses + 1, KanaBackoff);
            kanaWait = kanaMisses;
        }
        else
        {
            kanaMisses = 0;
        }

        return names;
    }

    /// <summary>The bands remembered as tried as <c>(shown frame, band)</c>, oldest first (diagnostics and tests).</summary>
    internal IReadOnlyCollection<(PetalLaneHeader Header, int Band)> TriedBands => kanaTried;

    /// <summary>Tries in a row that read no kana lane, at most <see cref="KanaBackoff"/> (diagnostics and tests).</summary>
    internal int KanaMisses => kanaMisses;

    /// <summary>Captures that would try a band still to be passed over (diagnostics and tests).</summary>
    internal int KanaWait
    {
        get => kanaWait;
        set => kanaWait = value;
    }

    /// <summary>The turn lanes remembered as tried, oldest first (diagnostics and tests).</summary>
    internal IReadOnlyCollection<(PetalLaneHeader Header, int Sector)> TriedLanes => tried;

    /// <summary>Tries in a row that read no turn lane, at most <see cref="TurnBackoff"/> (diagnostics and tests).</summary>
    internal int TurnMisses => turnMisses;

    /// <summary>Captures that would try a turn lane still to be passed over (diagnostics and tests).</summary>
    internal int TurnWait
    {
        get => turnWait;
        set => turnWait = value;
    }

    /// <summary>Forgets the turn lanes and bands tried and any back-off.</summary>
    private void ForgetTurns()
    {
        tried.Clear();
        turnMisses = 0;
        turnWait = 0;
        kanaTried.Clear();
        kanaMisses = 0;
        kanaWait = 0;
    }

    /// <summary>
    /// Holds this capture's field evidence under its shown frame and, from the second capture
    /// on, merges the held captures of that frame.
    /// </summary>
    internal string Merge(PetalLuma image, PetalDecodedFrame frame)
    {
        if (ShownFrame(frame) is not { } shown)
            return string.Empty;
        var item = held.Find(h => h.Shown == shown);
        if (item is null)
        {
            if (held.Count == MergeWindow)
                held.RemoveAt(0);
            item = new Held(shown);
            held.Add(item);
        }

        for (var sector = 0; sector < PetalLayout.Sectors; sector++)
            item.Done[sector] |= frame.Fields[sector] is not null;
        if (item.AllDone)
        {
            item.Evidence.Clear();
            return string.Empty;
        }

        if (PetalDecoder.FieldEvidence(image, frame, Limits.Decode) is not { } evidence)
            return string.Empty;
        if (item.Evidence.Count == MergeCaptures)
            item.Evidence.RemoveAt(0);
        item.Evidence.Add(evidence);
        if (item.Evidence.Count < 2)
            return string.Empty;
        merges++;
        var results = PetalDecoder.MergeFields(item.Evidence, item.Done);
        var packets = new List<PetalAtomPacket>(PetalLayout.Sectors);
        var merged = string.Empty;
        foreach (var lane in PetalLanes.Fields)
        {
            var sector = PetalLanes.Sector(lane);
            if (results[sector] is not { } result || PetalStream.ParseAtomLane(lane, result.Data) is not { } packet)
                continue;
            // a merge offers only atoms of the shown frame it was made for
            if (packet.Header != shown)
                continue;
            item.Done[sector] = true;
            packets.Add(packet);
            mergedLanes++;
            merged += PetalLanes.Letter(lane);
        }

        if (item.AllDone)
            item.Evidence.Clear();
        var previousMeta = assembler.Progress.Meta;
        captureAccepted = assembler.PushPackets(null, packets);
        if (previousMeta is not null && assembler.Progress.Meta != previousMeta)
            ForgetStream();
        return merged;
    }

    /// <summary>The captures held for merging, oldest shown frame first (diagnostics and tests).</summary>
    internal IReadOnlyList<Held> HeldFrames => held;

    /// <summary>
    /// The shown frame every decoded lane header of <paramref name="frame"/> names;
    /// <see langword="null"/> when no lane decoded or the lanes of a torn capture name different
    /// frames.
    /// </summary>
    private static PetalLaneHeader? ShownFrame(PetalDecodedFrame frame)
    {
        PetalLaneHeader? shown = null;
        foreach (var lane in PetalLanes.DecodeOrder)
        {
            if (frame.Lane(lane) is not { } result)
                continue;
            if (result.Data.Length < PetalLanes.LaneHeaderLength)
                return null;
            var header = new PetalLaneHeader(result.Data[0], (ushort)((result.Data[1] << 8) | result.Data[2]));
            if (shown is { } previous && previous != header)
                return null;
            shown = header;
        }

        return shown;
    }

    /// <summary>Saturating <c>now - since</c> (Rust <c>u64::saturating_sub</c>).</summary>
    private static ulong Elapsed(long now, long since) => now <= since ? 0 : unchecked((ulong)now - (ulong)since);

    private static ulong WholeMilliseconds(TimeSpan timeout) => (ulong)(timeout.Ticks / TimeSpan.TicksPerMillisecond);

    /// <summary>The captures of one shown frame held for merging.</summary>
    internal sealed class Held(PetalLaneHeader shown)
    {
        public PetalLaneHeader Shown { get; } = shown;

        public List<PetalFieldEvidence> Evidence { get; } = new();

        /// <summary>The field lanes already read from this shown frame, sector 0 first.</summary>
        public bool[] Done { get; } = new bool[PetalLayout.Sectors];

        public bool AllDone => Array.TrueForAll(Done, static done => done);
    }
}
