namespace Hyperledger.Iroha.Petal;

/// <summary>
/// Sender-side animation driver: maps elapsed time to the frame to show and
/// hands it to a native canvas through <see cref="IPetalCanvas"/>.
/// </summary>
/// <remarks>
/// <para>
/// The player is UI-framework neutral. Call <see cref="Draw"/> from the
/// platform's render callback (for example a .NET MAUI <c>IDrawable.Draw</c>,
/// an <c>SKCanvasView.PaintSurface</c> handler or a WPF
/// <c>OnRender</c>) with the time since playback started and an
/// <see cref="IPetalCanvas"/> adapter over the native canvas, then invalidate
/// the view on a timer. Opening cards last five 60 Hz ticks and recovery
/// cards last six. Every fourth card gets one extra tick throughout to
/// shift the camera phase. An explicit rate stays fixed.
/// The 16-bit counter wraps without restarting the initial pass.
/// </para>
/// <para>The draw list of the current frame is cached; instances are thread-safe.</para>
/// </remarks>
public sealed class PetalFramePlayer
{
    /// <summary>Initial display rate for the first systematic pass.</summary>
    public const double DefaultFramesPerSecond = 12.0;

    /// <summary>Display rate after the first pass, allowing more captures of each frame.</summary>
    public const double RecoveryFramesPerSecond = 10.0;

    private const int DisplayHz = 60;
    private const int GroupFrames = 4;
    private const int OpeningTicks = DisplayHz / (int)DefaultFramesPerSecond;
    private const int RecoveryTicks = DisplayHz / (int)RecoveryFramesPerSecond;
    private readonly bool adaptive;

    private readonly object gate = new();
    private readonly object bitmapGate = new();
    private int cachedFrame = -1;
    private PetalDrawList? cachedDrawList;
    private PetalRenderer.Prepared? bitmap;

    /// <summary>Creates a player.</summary>
    /// <param name="encoder">The stream to show.</param>
    /// <param name="framesPerSecond">Optional fixed display rate. Omit for automatic pacing.</param>
    /// <param name="firstFrame">Frame counter shown at time zero.</param>
    /// <param name="palette">Colours; <see cref="PetalPalette.Default"/> when omitted.</param>
    /// <exception cref="ArgumentOutOfRangeException">The frame rate is not positive and finite.</exception>
    public PetalFramePlayer(
        PetalStreamEncoder encoder,
        double? framesPerSecond = null,
        ushort firstFrame = 0,
        PetalPalette? palette = null)
    {
        ArgumentNullException.ThrowIfNull(encoder);
        if (framesPerSecond is { } rate && (!double.IsFinite(rate) || rate <= 0.0))
            throw new ArgumentOutOfRangeException(nameof(framesPerSecond));
        Encoder = encoder;
        adaptive = framesPerSecond is null;
        FramesPerSecond = framesPerSecond ?? DefaultFramesPerSecond;
        FirstFrame = firstFrame;
        Palette = palette ?? PetalPalette.Default;
    }

    /// <summary>The stream being shown.</summary>
    public PetalStreamEncoder Encoder { get; }

    /// <summary>Initial display rate in frames per second.</summary>
    public double FramesPerSecond { get; }

    /// <summary>Frame counter shown at time zero.</summary>
    public ushort FirstFrame { get; }

    /// <summary>Colours.</summary>
    public PetalPalette Palette { get; }

    /// <summary>Duration of the initial frame.</summary>
    public TimeSpan FrameDuration => TimeSpan.FromTicks(checked((long)Math.Ceiling(TimeSpan.TicksPerSecond / FramesPerSecond)));

    /// <summary>Display rate in effect at the supplied playback time.</summary>
    /// <param name="elapsed">Time since playback started.</param>
    /// <returns>The current card's effective rate, including each longer opening card.</returns>
    public double FramesPerSecondAt(TimeSpan elapsed)
    {
        if (!adaptive)
            return FramesPerSecond;
        var index = AutomaticIndex(elapsed);
        var ticks = index < Encoder.SystematicFrames ? OpeningTicks : RecoveryTicks;
        if (index % GroupFrames == GroupFrames - 1)
            ticks++;
        return (double)DisplayHz / ticks;
    }

    private long AutomaticIndex(TimeSpan elapsed)
    {
        // Floor once at 60 Hz, without rounding the duration of an individual
        // card to a TimeSpan tick. Split whole seconds to avoid long overflow.
        var ticks = Math.Max(elapsed.Ticks, 0L);
        var display = ticks / TimeSpan.TicksPerSecond * DisplayHz
            + ticks % TimeSpan.TicksPerSecond * DisplayHz / TimeSpan.TicksPerSecond;
        var opening = Encoder.SystematicFrames;
        var transition = OpeningTicks * opening + opening / GroupFrames;
        // Count the periodic extra ticks from card zero, including when
        // recovery starts partway through a group.
        var cardTicks = OpeningTicks;
        if (display >= transition)
        {
            display += (RecoveryTicks - OpeningTicks) * opening;
            cardTicks = RecoveryTicks;
        }
        var groupTicks = cardTicks * GroupFrames + 1;
        return display / groupTicks * GroupFrames + Math.Min(display % groupTicks / cardTicks, GroupFrames - 1);
    }

    /// <summary>The frame counter to show <paramref name="elapsed"/> after playback started.</summary>
    /// <param name="elapsed">Time since playback started; negative values count as zero.</param>
    /// <returns>The frame counter (wrapping at 65536).</returns>
    public ushort FrameAt(TimeSpan elapsed)
    {
        if (adaptive)
            return unchecked((ushort)(FirstFrame + AutomaticIndex(elapsed)));

        var seconds = Math.Max(elapsed.TotalSeconds, 0.0);
        var steps = Math.Floor(seconds * FramesPerSecond) % 65_536.0;
        return unchecked((ushort)(FirstFrame + (int)steps));
    }

    /// <summary>The draw list of the frame shown at <paramref name="elapsed"/>.</summary>
    /// <param name="elapsed">Time since playback started.</param>
    /// <returns>The (cached) draw list.</returns>
    public PetalDrawList DrawListAt(TimeSpan elapsed)
    {
        var frame = FrameAt(elapsed);
        lock (gate)
        {
            if (cachedFrame != frame || cachedDrawList is null)
            {
                cachedDrawList = PetalDrawList.Create(Encoder.Cells(frame), Palette);
                cachedFrame = frame;
            }

            return cachedDrawList;
        }
    }

    /// <summary>
    /// Draws the card of the frame shown at <paramref name="elapsed"/>, <paramref name="width"/> wide and
    /// <c>width · CardHeight / Canvas</c> tall (see <see cref="PetalLayout.CardHeight"/>).
    /// </summary>
    /// <param name="canvas">Adapter over the native canvas.</param>
    /// <param name="elapsed">Time since playback started.</param>
    /// <param name="width">Width of the card in the canvas's units.</param>
    /// <param name="offsetX">Left edge of the card.</param>
    /// <param name="offsetY">Top edge of the card.</param>
    public void Draw(IPetalCanvas canvas, TimeSpan elapsed, double width, double offsetX = 0.0, double offsetY = 0.0)
    {
        ArgumentNullException.ThrowIfNull(canvas);
        DrawListAt(elapsed).Draw(canvas, width / PetalLayout.Canvas, offsetX, offsetY);
    }

    /// <summary>Software-renders the frame shown at <paramref name="elapsed"/> (for bitmap-only surfaces).</summary>
    /// <remarks>
    /// For widths divisible by 64 up to 1024, the first call prepares geometry at the selected
    /// supersampling rate. Render frame zero before starting the clock to absorb that one-time cost.
    /// The player retains one grid and returns an independent RGB image per call.
    /// </remarks>
    /// <param name="elapsed">Time since playback started.</param>
    /// <param name="options">Render options; the player's palette is applied.</param>
    /// <returns>The RGB image.</returns>
    public PetalRgbImage RenderAt(TimeSpan elapsed, PetalRenderOptions? options = null)
    {
        options = (options ?? PetalRenderOptions.Default) with { Palette = Palette };
        var cells = Encoder.Cells(FrameAt(elapsed));
        if (!PetalRenderer.Prepared.Supports(options))
            return PetalRenderer.Render(cells, options);
        lock (bitmapGate)
        {
            if (bitmap?.Options != options)
                bitmap = new PetalRenderer.Prepared(options);
            return bitmap.Render(cells);
        }
    }
}

/// <summary>
/// Receiver-side camera glue: turns camera luma (Y) planes into
/// <see cref="PetalLuma"/> images and feeds a <see cref="PetalScanSession"/>.
/// </summary>
/// <remarks>
/// <para>
/// Call <see cref="AnalyzeYPlane"/> from the camera callback with the Y plane
/// of each preview frame: on Android the plane 0 buffer, row stride and pixel
/// stride of a CameraX <c>ImageProxy</c> (<c>YUV_420_888</c>); on iOS the
/// luma plane of a bi-planar <c>CVPixelBuffer</c> with its bytes-per-row. The
/// analyzer reuses one luma buffer per resolution, never throws on camera
/// content, and drops frames that arrive while a previous frame is still being
/// decoded (keep-only-latest back-pressure). <see cref="PayloadCompleted"/>
/// fires once per reassembled, CRC-verified payload, outside the internal lock.
/// </para>
/// <para>
/// The session follows the code from frame to frame instead of searching for it
/// again (<see cref="PetalScanStats.Tracked"/>), and still reads a frame whose
/// corner blossom is covered by a thumb or cut off by the frame edge
/// (<see cref="PetalScanStats.Inferred"/>: a growing count is a cue to show a
/// "one corner blossom is hidden" hint).
/// </para>
/// <para>Instances are thread-safe.</para>
/// </remarks>
public sealed class PetalCameraAnalyzer
{
    private readonly object gate = new();
    private PetalLuma? buffer;

    /// <summary>Creates an analyzer with a fresh session.</summary>
    /// <param name="limits">Session limits; <see cref="PetalScanLimits.Default"/> when omitted.</param>
    public PetalCameraAnalyzer(PetalScanLimits? limits = null)
    {
        Session = new PetalScanSession(limits);
    }

    /// <summary>Raised once per completed payload.</summary>
    public event EventHandler<PetalCompletedPayload>? PayloadCompleted;

    /// <summary>The underlying session (synchronise with the analyzer when touching it directly).</summary>
    public PetalScanSession Session { get; }

    /// <summary>Analyzes one camera luma plane.</summary>
    /// <param name="plane">Plane bytes starting at pixel <c>(0, 0)</c>.</param>
    /// <param name="width">Frame width in pixels.</param>
    /// <param name="height">Frame height in pixels.</param>
    /// <param name="rowStride">Bytes between the starts of consecutive rows.</param>
    /// <param name="pixelStride">Bytes between horizontally adjacent luma samples.</param>
    /// <param name="timestampMilliseconds">Monotonic capture time in milliseconds.</param>
    /// <returns>
    /// The outcome; an outcome with <see cref="PetalDecodeError.UnsupportedImage"/>
    /// for inconsistent plane geometry; or <see langword="null"/> when the frame
    /// was dropped because another frame is being analyzed.
    /// </returns>
    public PetalScanOutcome? AnalyzeYPlane(
        ReadOnlySpan<byte> plane,
        int width,
        int height,
        int rowStride,
        int pixelStride,
        long timestampMilliseconds)
    {
        if (!Monitor.TryEnter(gate))
            return null;
        PetalScanOutcome outcome;
        try
        {
            if (!ValidGeometry(plane.Length, width, height, rowStride, pixelStride, Session.Limits.Decode.MaxPixels))
            {
                outcome = new PetalScanOutcome(
                    Session.PhaseAt(timestampMilliseconds, false), PetalDecodeError.UnsupportedImage, string.Empty, string.Empty, string.Empty, string.Empty, Session.Progress, null);
            }
            else
            {
                if (buffer is null || buffer.Width != width || buffer.Height != height)
                    buffer = new PetalLuma(width, height);
                buffer.LoadYPlane(plane, rowStride, pixelStride);
                outcome = Session.Push(buffer, timestampMilliseconds);
            }
        }
        finally
        {
            Monitor.Exit(gate);
        }

        if (outcome.Completed is { } completed)
            PayloadCompleted?.Invoke(this, completed);
        return outcome;
    }

    /// <summary>Analyzes an already converted luma image.</summary>
    /// <param name="image">The luma plane.</param>
    /// <param name="timestampMilliseconds">Monotonic capture time in milliseconds.</param>
    /// <returns>The outcome, or <see langword="null"/> when the frame was dropped.</returns>
    public PetalScanOutcome? Analyze(PetalLuma image, long timestampMilliseconds)
    {
        ArgumentNullException.ThrowIfNull(image);
        if (!Monitor.TryEnter(gate))
            return null;
        PetalScanOutcome outcome;
        try
        {
            outcome = Session.Push(image, timestampMilliseconds);
        }
        finally
        {
            Monitor.Exit(gate);
        }

        if (outcome.Completed is { } completed)
            PayloadCompleted?.Invoke(this, completed);
        return outcome;
    }

    /// <summary>Drops the partial stream (for example when the camera screen reopens).</summary>
    public void Reset()
    {
        lock (gate)
            Session.Reset();
    }

    private static bool ValidGeometry(int length, int width, int height, int rowStride, int pixelStride, long maxPixels)
    {
        var area = (long)width * height;
        if (width < 1 || height < 1 || pixelStride < 1 || area > maxPixels || area > Array.MaxLength)
            return false;
        var rowSpan = (long)(width - 1) * pixelStride + 1;
        return rowStride >= rowSpan && length >= (long)rowStride * (height - 1) + rowSpan;
    }
}
