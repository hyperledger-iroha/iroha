#if canImport(SwiftUI)
import Foundation
import IrohaSwift
import SwiftUI

/// Draws one Petal Stream frame as its portrait card (the square code with a
/// band of katakana tiles above and below it), scaled to fit.
public struct PetalFrameView: View {
    private let drawList: PetalDrawList

    public init(cells: PetalFrameCells, palette: PetalPalette = .standard) {
        drawList = PetalDrawList(cells: cells, palette: palette)
    }

    public init(drawList: PetalDrawList) {
        self.drawList = drawList
    }

    public var body: some View {
        Canvas { context, size in
            context.withCGContext { cgContext in
                PetalCoreGraphicsRenderer.draw(drawList, in: cgContext, rect: CGRect(origin: .zero, size: size))
            }
        }
        .aspectRatio(PetalCoreGraphicsRenderer.cardAspectRatio, contentMode: .fit)
        .accessibilityLabel(Text("Petal Stream code"))
    }
}

/// Plays consecutive Petal counters. By default the first systematic pass
/// runs at up to 12 fps and recovery at up to 10 fps. Every fourth card
/// lasts an extra 1/60 s in both phases.
/// Supplying a rate keeps it fixed throughout playback.
public struct PetalStreamView: View {
    /// Fallback for invalid explicit rates.
    public static let defaultFramesPerSecond = PetalPlayback.openingFPS

    private struct Schedule: Equatable {
        let meta: PetalStreamMeta
        let playback: PetalPlayback
        let startFrame: UInt16
    }

    private let encoder: PetalStreamEncoder
    let playback: PetalPlayback
    private let palette: PetalPalette
    private let startFrame: UInt16
    @State private var frame: UInt16

    /// - Parameters:
    ///   - encoder: The stream to show.
    ///   - framesPerSecond: An optional fixed rate, clamped to 1–60.
    ///   - palette: Frame colours.
    ///   - startFrame: The first frame number shown.
    public init(
        encoder: PetalStreamEncoder,
        framesPerSecond: Double? = nil,
        palette: PetalPalette = .standard,
        startFrame: UInt16 = 0
    ) {
        self.encoder = encoder
        playback = framesPerSecond.map { PetalPlayback.fixed(Self.clampedRate($0)) } ?? encoder.playback
        _frame = State(initialValue: startFrame)
        self.palette = palette
        self.startFrame = startFrame
    }

    public var body: some View {
        PetalFrameView(cells: encoder.cells(frame: frame), palette: palette)
            .task(id: Schedule(meta: encoder.meta, playback: playback, startFrame: startFrame)) {
                frame = startFrame
                var index = 0
                var deadline = DispatchTime.now().uptimeNanoseconds
                var previous: UInt64 = 0
                while !Task.isCancelled {
                    index += 1
                    // Round cumulative deadlines to avoid drift. If an update
                    // stalls, advance once and resume from the current monotonic time.
                    let target = UInt64((playback.seconds(at: index) * 1e9).rounded())
                    deadline += target - previous
                    previous = target
                    let now = DispatchTime.now().uptimeNanoseconds
                    if deadline > now {
                        do { try await Task.sleep(nanoseconds: deadline - now) }
                        catch { return }
                    } else {
                        deadline = now
                    }
                    guard !Task.isCancelled else { return }
                    frame = playback.counter(at: index, startFrame: startFrame)
                }
            }
    }

    /// The frame shown `elapsed` seconds after the stream started.
    public static func frameNumber(
        elapsed: TimeInterval,
        framesPerSecond: Double,
        startFrame: UInt16 = 0
    ) -> UInt16 {
        let ticks = (elapsed * clampedRate(framesPerSecond)).rounded(.down)
        guard ticks.isFinite, ticks >= 0 else { return startFrame }
        let step = UInt64(min(ticks, 1e15))
        return startFrame &+ UInt16(truncatingIfNeeded: step)
    }

    static func clampedRate(_ framesPerSecond: Double) -> Double {
        guard framesPerSecond.isFinite else { return defaultFramesPerSecond }
        return min(max(framesPerSecond, 1), 60)
    }
}
#endif
