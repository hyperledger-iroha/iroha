import Foundation

/// Petal payload streams (port of `crates/iroha_petal/src/stream.rs`).
///
/// The four field lanes carry 19 fountain atoms. One rotating sector uses
/// its final 16-byte slot for a beacon. Lane `D` adds another atom or repeats
/// the beacon every fourth frame. Petal turns add 16 repair atoms and the
/// katakana bands add 16 more, for up to 52 atoms (832 bytes) per frame.
///
/// Field and `D` lanes begin with `tag:u8, frame:u16`. The tag is the low
/// byte of the payload CRC-32C. A beacon contains `version:u8, kind:u8,
/// len:u24, crc:u32, check:u32` and three zero bytes. All integers are
/// big-endian. The check covers the header, lane number and beacon metadata.
public enum PetalStream {
    /// Beacon format version 6, layout profile 0.
    public static let formatVersion: UInt8 = 0x60
    /// Largest payload a beacon can describe (`u24`).
    public static let maximumPayloadLength = (1 << 24) - 1
    /// Default receiver payload limit; override with ``PetalAssemblerLimits``.
    public static let defaultMaximumPayloadLength = 65_536
    /// A beacon replaces the lane-`D` atom on frames divisible by this interval.
    public static let beaconInterval: UInt16 = 4

    /// Whether `frame` carries the beacon in lane `D`.
    public static func isBeaconFrame(_ frame: UInt16) -> Bool {
        frame % beaconInterval == 0
    }

    /// Sector whose last slot carries the field beacon.
    public static func fieldBeaconSector(_ frame: UInt16) -> Int {
        3 - Int((frame ^ (frame >> 2)) & 3)
    }

    /// Fountain atoms carried by `frame`.
    public static func atomsInFrame(_ frame: UInt16) -> Int {
        isBeaconFrame(frame)
            ? PetalLane.atomsPerFrame - PetalLane.d.atomCount
            : PetalLane.atomsPerFrame
    }

    /// Fountain id of the first atom of `frame`.
    ///
    /// Frame `f` follows `f` earlier frames, `ceil(f / 4)` of which were
    /// beacon frames with one atom fewer.
    public static func firstAtomID(frame: UInt16) -> UInt32 {
        let f = UInt32(frame)
        let interval = UInt32(beaconInterval)
        return f * UInt32(PetalLane.atomsPerFrame) - (f + interval - 1) / interval
    }

    /// Fountain id of the first atom `lane` carries in `frame`: the field
    /// lanes come first, in sector order, then lane `D`.
    public static func laneFirstID(_ lane: PetalLane, frame: UInt16) -> UInt32 {
        let base = firstAtomID(frame: frame)
        let fieldAtoms = UInt32(PetalLane.field(0).atomCount)
        switch lane {
        case .field(let sector):
            let offset = UInt32(truncatingIfNeeded: sector) &* fieldAtoms
            return base &+ offset &- (sector > fieldBeaconSector(frame) ? 1 : 0)
        case .d:
            return base + UInt32(PetalLayout.sectors) * fieldAtoms - 1
        }
    }

    static func parseHeader(_ data: [UInt8]) -> PetalLaneHeader {
        PetalLaneHeader(tag: data[0], frame: UInt16(data[1]) << 8 | UInt16(data[2]))
    }

    static func parseAtoms(
        _ lane: PetalLane,
        _ data: [UInt8],
        header: PetalLaneHeader,
        count: Int,
        beacon: PetalBeacon? = nil
    ) -> PetalAtomPacket {
        let atoms = (0..<count).map { index -> [UInt8] in
            let start = PetalLane.headerLength + index * PetalLane.atomLength
            return Array(data[start..<(start + PetalLane.atomLength)])
        }
        return PetalAtomPacket(
            header: header,
            firstID: laneFirstID(lane, frame: header.frame),
            atoms: atoms,
            beacon: beacon
        )
    }

    /// Parses a field lane and rejects the entire lane if its beacon is invalid.
    public static func parseAtomLane(_ lane: PetalLane, data: [UInt8]) -> PetalAtomPacket? {
        guard PetalLane.fields.contains(lane), data.count == lane.dataLength else { return nil }
        let header = parseHeader(data)
        guard lane == .field(fieldBeaconSector(header.frame)) else {
            return parseAtoms(lane, data, header: header, count: lane.atomCount)
        }
        guard let beacon = parseBeacon(data, header: header, lane: lane) else { return nil }
        return parseAtoms(lane, data, header: header, count: lane.atomCount - 1, beacon: beacon)
    }

    /// Parses lane `D` and rejects malformed lengths or beacons.
    public static func parseDLane(_ data: [UInt8]) -> PetalDLane? {
        guard data.count == PetalLane.d.dataLength else { return nil }
        let header = parseHeader(data)
        guard isBeaconFrame(header.frame) else {
            return .atoms(parseAtoms(.d, data, header: header, count: PetalLane.d.atomCount))
        }
        return parseBeacon(data, header: header, lane: .d).map(PetalDLane.beacon)
    }

    private static func beaconCheck(_ data: [UInt8], lane: PetalLane, body: [UInt8]) -> UInt32 {
        var bytes = Array(data.prefix(PetalLane.headerLength))
        switch lane {
        case .field(let sector): bytes.append(UInt8(sector))
        case .d: bytes.append(4)
        }
        bytes.append(contentsOf: body.prefix(9))
        return IrohaPeerCRC32CV1.checksum(bytes)
    }

    private static func parseBeacon(_ data: [UInt8], header: PetalLaneHeader, lane: PetalLane) -> PetalBeacon? {
        let body = Array(data.suffix(PetalLane.atomLength))
        guard body[0] == formatVersion, header.tag == body[8], body[13...].allSatisfy({ $0 == 0 }) else {
            return nil
        }
        let length = UInt32(body[2]) << 16 | UInt32(body[3]) << 8 | UInt32(body[4])
        let check = body[9..<13].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        guard length != 0, check == beaconCheck(data, lane: lane, body: body) else { return nil }
        let crc = body[5..<9].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        return PetalBeacon(header: header, meta: PetalStreamMeta(kind: body[1], length: length, crc: crc))
    }

    fileprivate static func appendBeacon(_ meta: PetalStreamMeta, lane: PetalLane, to data: inout [UInt8]) {
        let body: [UInt8] = [
            formatVersion, meta.kind, UInt8(truncatingIfNeeded: meta.length >> 16),
            UInt8(truncatingIfNeeded: meta.length >> 8), UInt8(truncatingIfNeeded: meta.length),
            UInt8(truncatingIfNeeded: meta.crc >> 24), UInt8(truncatingIfNeeded: meta.crc >> 16),
            UInt8(truncatingIfNeeded: meta.crc >> 8), meta.tag,
        ]
        let check = beaconCheck(data, lane: lane, body: body)
        data.append(contentsOf: body)
        for shift in [24, 16, 8, 0] { data.append(UInt8(truncatingIfNeeded: check >> shift)) }
        data.append(contentsOf: [0, 0, 0])
    }
}

/// Live playback deadlines relative to the first displayed counter.
/// The counter wraps at 65,536 without restarting the faster opening pass.
public struct PetalPlayback: Equatable, Sendable {
    /// Peak opening rate, five refreshes on a 60 Hz screen.
    public static let openingFPS = 12.0
    /// Peak recovery rate, six refreshes on a 60 Hz screen.
    public static let recoveryFPS = 10.0

    /// Number of cards in the automatic opening pass, or zero for a fixed rate.
    public let openingFrames: Int
    private let fixedFPS: Double?

    fileprivate init(openingFrames: Int, fixedFPS: Double? = nil) {
        self.openingFrames = openingFrames
        self.fixedFPS = fixedFPS
    }

    /// Constant-rate playback for an explicitly specified positive, finite display rate.
    public static func fixed(_ framesPerSecond: Double) -> PetalPlayback {
        precondition(framesPerSecond.isFinite && framesPerSecond > 0)
        return PetalPlayback(openingFrames: 0, fixedFPS: framesPerSecond)
    }

    /// Elapsed seconds at the start of zero-based frame `index`.
    public func seconds(at index: Int) -> TimeInterval {
        let i = max(0, index)
        if let fixedFPS { return Double(i) / fixedFPS }
        let n = min(i, openingFrames)
        // An extra tick every fourth card shifts the camera sampling phase
        // across the transition to recovery and through counter wrap.
        return (5 * Double(n) + 6 * Double(i - n) + Double(i / 4)) / 60
    }

    /// Zero-based playback index at an elapsed time, before wrapping the counter.
    public func frame(at elapsed: TimeInterval) -> Int {
        guard elapsed.isFinite, elapsed > 0 else { return 0 }
        // Four cards occupy 21 opening ticks or 25 recovery ticks. Each
        // opening card saved one tick against the recovery schedule.
        let estimate: Double
        if let fixedFPS {
            estimate = elapsed * fixedFPS
        } else if elapsed < seconds(at: openingFrames) {
            estimate = elapsed * 60 * 4 / 21
        } else {
            estimate = (elapsed * 60 + Double(openingFrames)) * 4 / 25
        }
        let index = Int(min(estimate, 1e15))
        if seconds(at: index) > elapsed { return max(0, index - 1) }
        if seconds(at: index + 1) <= elapsed { return index + 1 }
        return index
    }

    /// The wire counter at a playback index, relative to any starting counter.
    public func counter(at index: Int, startFrame: UInt16 = 0) -> UInt16 {
        startFrame &+ UInt16(truncatingIfNeeded: index)
    }
}

/// Errors raised by the Petal sender.
public enum PetalStreamError: Error, Equatable, LocalizedError, Sendable {
    /// The payload is empty.
    case emptyPayload
    /// The payload exceeds ``PetalStream/maximumPayloadLength``.
    case payloadTooLarge

    public var errorDescription: String? {
        switch self {
        case .emptyPayload: return "Petal stream payload is empty."
        case .payloadTooLarge: return "Petal stream payload exceeds the 24-bit length field."
        }
    }
}

/// Identity of a stream, as carried by every beacon.
public struct PetalStreamMeta: Equatable, Hashable, Sendable {
    /// Application payload kind.
    public let kind: UInt8
    /// Payload length in bytes.
    public let length: UInt32
    /// CRC-32C of the payload.
    public let crc: UInt32

    public init(kind: UInt8, length: UInt32, crc: UInt32) {
        self.kind = kind
        self.length = length
        self.crc = crc
    }

    /// The one-byte stream tag repeated in every lane header.
    public var tag: UInt8 { UInt8(truncatingIfNeeded: crc) }

    /// Number of fountain source atoms.
    public var sourceAtoms: Int {
        (Int(length) + PetalLane.atomLength - 1) / PetalLane.atomLength
    }
}

/// The common three-byte header of every lane.
public struct PetalLaneHeader: Equatable, Hashable, Sendable {
    /// Stream tag.
    public let tag: UInt8
    /// Frame counter (wraps at 65536).
    public let frame: UInt16

    public init(tag: UInt8, frame: UInt16) {
        self.tag = tag
        self.frame = frame
    }
}

/// A decoded beacon.
public struct PetalBeacon: Equatable, Hashable, Sendable {
    /// Lane header.
    public let header: PetalLaneHeader
    /// Stream identity.
    public let meta: PetalStreamMeta

    public init(header: PetalLaneHeader, meta: PetalStreamMeta) {
        self.header = header
        self.meta = meta
    }
}

/// Atoms read from one lane.
public struct PetalAtomPacket: Equatable, Sendable {
    /// Lane header.
    public let header: PetalLaneHeader
    /// Fountain id of the first atom; the rest follow consecutively.
    public let firstID: UInt32
    /// The 16-byte atoms.
    public let atoms: [[UInt8]]

    /// The checked beacon from the last slot of a rotating field lane.
    public let beacon: PetalBeacon?

    public init(header: PetalLaneHeader, firstID: UInt32, atoms: [[UInt8]], beacon: PetalBeacon? = nil) {
        self.beacon = beacon
        self.header = header
        self.firstID = firstID
        self.atoms = atoms
    }
}

/// What lane `D` carried.
public enum PetalDLane: Equatable, Sendable {
    /// The stream beacon.
    case beacon(PetalBeacon)
    /// A payload atom.
    case atoms(PetalAtomPacket)
}

/// The bytes of every lane of one frame, turn and kana lanes included: lane
/// data, or transmitted codewords.
public struct PetalLaneData: Equatable, Sendable {
    /// Lane `D`.
    public let d: [UInt8]
    /// The field lanes, sector 0 first.
    public let fields: [[UInt8]]
    /// The turn lanes, sector 0 first.
    public let turns: [[UInt8]]
    /// The kana lanes in ``PetalKanaLane/allCases`` order: `P0`, `K0`, `P1`,
    /// `K1`.
    public let kana: [[UInt8]]

    public init(d: [UInt8], fields: [[UInt8]], turns: [[UInt8]], kana: [[UInt8]]) {
        self.d = d
        self.fields = fields
        self.turns = turns
        self.kana = kana
    }

    /// The bytes of `lane`.
    public func lane(_ lane: PetalLane) -> [UInt8] {
        switch lane {
        case .d: return d
        case .field(let sector): return fields[sector]
        }
    }

    /// The bytes of kana lane `lane`.
    public func kana(_ lane: PetalKanaLane) -> [UInt8] {
        kana[lane.rawValue]
    }
}

/// Sender side: turns one payload into an endless sequence of frames.
public struct PetalStreamEncoder: Sendable {
    /// Stream identity.
    public let meta: PetalStreamMeta
    /// Zero-padded source atoms, concatenated.
    private let source: [UInt8]

    /// Prepares `payload` of application kind `kind` for streaming.
    ///
    /// - Throws: ``PetalStreamError`` for empty or oversized payloads.
    public init(payload: Data, kind: UInt8) throws {
        try self.init(payload: [UInt8](payload), kind: kind)
    }

    /// Prepares `payload` of application kind `kind` for streaming.
    ///
    /// - Throws: ``PetalStreamError`` for empty or oversized payloads.
    public init(payload: [UInt8], kind: UInt8) throws {
        guard !payload.isEmpty else { throw PetalStreamError.emptyPayload }
        guard payload.count <= PetalStream.maximumPayloadLength else {
            throw PetalStreamError.payloadTooLarge
        }
        meta = PetalStreamMeta(
            kind: kind,
            length: UInt32(payload.count),
            crc: IrohaPeerCRC32CV1.checksum(payload)
        )
        var padded = payload
        let atoms = meta.sourceAtoms
        padded.append(contentsOf: repeatElement(0, count: atoms * PetalLane.atomLength - payload.count))
        source = padded
    }

    /// Frames needed to send every source atom once (no losses, no repair).
    public var systematicFrames: Int {
        var frames = 0
        var atoms = 0
        while atoms < meta.sourceAtoms {
            atoms += PetalStream.atomsInFrame(UInt16(truncatingIfNeeded: frames))
            frames += 1
        }
        return frames
    }

    /// Show one systematic pass at up to 12 fps, then send new counters at up to 10 fps.
    public var playback: PetalPlayback { PetalPlayback(openingFrames: systematicFrames) }

    private func appendAtoms(firstID: UInt32, count: Int, mask: inout [UInt32], to data: inout [UInt8]) {
        for index in 0..<count {
            let offset = data.count
            data.append(contentsOf: repeatElement(0, count: PetalLane.atomLength))
            PetalFountain.encodeAtom(
                flatSource: source,
                sourceAtoms: meta.sourceAtoms,
                crc: meta.crc,
                id: firstID + UInt32(index),
                mask: &mask,
                into: &data,
                at: offset
            )
        }
    }

    /// The data bytes of every lane of `frame`, turn and kana lanes included.
    public func laneData(frame: UInt16) -> PetalLaneData {
        let header: [UInt8] = [
            meta.tag,
            UInt8(truncatingIfNeeded: frame >> 8),
            UInt8(truncatingIfNeeded: frame),
        ]
        var mask = [UInt32](repeating: 0, count: PetalFountain.maskLength(sourceAtoms: meta.sourceAtoms))
        let fields = PetalLane.fields.map { lane -> [UInt8] in
            var data = header
            data.reserveCapacity(lane.dataLength)
            let carriesBeacon = lane == .field(PetalStream.fieldBeaconSector(frame))
            let count = lane.atomCount - (carriesBeacon ? 1 : 0)
            appendAtoms(firstID: PetalStream.laneFirstID(lane, frame: frame), count: count, mask: &mask, to: &data)
            if carriesBeacon { PetalStream.appendBeacon(meta, lane: lane, to: &data) }
            return data
        }
        var d = header
        if PetalStream.isBeaconFrame(frame) {
            PetalStream.appendBeacon(meta, lane: .d, to: &d)
        } else {
            appendAtoms(firstID: PetalStream.laneFirstID(.d, frame: frame), count: PetalLane.d.atomCount, mask: &mask, to: &d)
        }
        let laneHeader = PetalLaneHeader(tag: meta.tag, frame: frame)
        let turns = (0..<PetalLayout.sectors).map { sector -> [UInt8] in
            var atoms: [UInt8] = []
            atoms.reserveCapacity(PetalTurns.dataLength)
            appendAtoms(
                firstID: PetalTurns.turnFirstID(frame: frame, sector: sector),
                count: PetalTurns.atomCount,
                mask: &mask,
                to: &atoms
            )
            return PetalTurns.turnDataValidated(laneHeader, sector: sector, atoms: atoms)
        }
        let kana = PetalKanaLane.allCases.map { lane -> [UInt8] in
            var atoms: [UInt8] = []
            atoms.reserveCapacity(lane.dataLength)
            appendAtoms(firstID: PetalKana.kanaFirstID(frame: frame, lane: lane), count: lane.atomCount, mask: &mask, to: &atoms)
            return PetalKana.kanaDataValidated(laneHeader, lane: lane, atoms: atoms)
        }
        return PetalLaneData(d: d, fields: fields, turns: turns, kana: kana)
    }

    /// The transmitted (Reed–Solomon encoded, whitened) codewords of `frame`.
    public func words(frame: UInt16) -> PetalLaneData {
        let data = laneData(frame: frame)
        return PetalLaneData(
            d: PetalLane.d.encodeValidated(data.d),
            fields: PetalLane.fields.map { $0.encodeValidated(data.lane($0)) },
            turns: data.turns.indices.map { PetalTurns.encodeValidated(sector: $0, data: data.turns[$0]) },
            kana: PetalKanaLane.allCases.map { PetalKana.encodeValidated($0, data: data.kana($0)) }
        )
    }

    /// Every cell of `frame`, lit, turned and with its katakana tiles, ready
    /// to render.
    public func cells(frame: UInt16) -> PetalFrameCells {
        let words = words(frame: frame)
        var cells = PetalFrameCells(validatedD: words.d, fields: words.fields)
        cells.setTurnsValidated(words.turns)
        cells.setKanaValidated(words.kana)
        return cells
    }
}

/// Receiver limits that bound memory and work.
public struct PetalAssemblerLimits: Equatable, Sendable {
    /// Largest payload the receiver accepts.
    public var maximumPayloadLength: Int
    /// Distinct atoms buffered while waiting for the first beacon. Zero disables the
    /// buffer.
    public var maximumPendingAtoms: Int

    public init(
        maximumPayloadLength: Int = PetalStream.defaultMaximumPayloadLength,
        maximumPendingAtoms: Int = 512
    ) {
        self.maximumPayloadLength = maximumPayloadLength
        self.maximumPendingAtoms = maximumPendingAtoms
    }
}

/// A reassembled, CRC-verified payload.
public struct PetalCompletedPayload: Equatable, Sendable {
    /// Stream identity.
    public let meta: PetalStreamMeta
    /// The payload bytes.
    public let payload: Data
}

/// Snapshot of receive progress for a UI.
public struct PetalProgress: Equatable, Sendable {
    /// Stream identity once a beacon was accepted.
    public var meta: PetalStreamMeta?
    /// Source atoms of the active stream.
    public var sourceAtoms: Int
    /// Independent atoms collected so far.
    public var rank: Int
    /// Atoms offered to the decoder (including duplicates).
    public var atomsReceived: UInt32
    /// Reassembled payloads that failed the CRC check and were discarded
    /// (cumulative over the assembler's lifetime, not cleared by `reset()`).
    public var integrityFailures: UInt32
    /// Whether the payload is complete and verified.
    public var complete: Bool

    public init(
        meta: PetalStreamMeta? = nil,
        sourceAtoms: Int = 0,
        rank: Int = 0,
        atomsReceived: UInt32 = 0,
        integrityFailures: UInt32 = 0,
        complete: Bool = false
    ) {
        self.meta = meta
        self.sourceAtoms = sourceAtoms
        self.rank = rank
        self.atomsReceived = atomsReceived
        self.integrityFailures = integrityFailures
        self.complete = complete
    }

    /// Fraction of the source atoms collected, in `0...1`.
    public var fractionComplete: Double {
        guard sourceAtoms > 0 else { return 0 }
        return min(1, Double(rank) / Double(sourceAtoms))
    }
}

/// Receiver side: collects atoms from any lane of any frame.
///
/// A beacon starts the active stream; atoms seen before the first beacon are
/// buffered once per tag, ID and byte sequence, up to
/// ``PetalAssemblerLimits/maximumPendingAtoms``. A
/// different stream replaces the active one only after two consecutive
/// sightings of its beacon with distinct frame counters. Payload delivery requires
/// the CRC-32C to match the beacon. On failure, elimination starts over and the
/// failure is counted. A completed stream is delivered exactly once; further
/// atoms of it are ignored.
public struct PetalStreamAssembler: Sendable {
    private struct Active: Sendable {
        var meta: PetalStreamMeta
        var decoder: PetalFountainDecoder
        var done: Bool
    }

    private struct PendingAtom: Equatable, Sendable {
        let tag: UInt8
        let id: UInt32
        let atom: [UInt8]
    }

    private let limits: PetalAssemblerLimits
    private var active: Active?
    private var pending: [PendingAtom] = []
    private var conflicting: PetalBeacon?
    private var completed: PetalCompletedPayload?
    private var atomsReceived: UInt32 = 0
    private var integrityFailures: UInt32 = 0

    /// Creates an assembler.
    public init(limits: PetalAssemblerLimits = PetalAssemblerLimits()) {
        self.limits = limits
    }

    /// Forgets the active stream and any completed payload. The cumulative
    /// ``PetalProgress/integrityFailures`` count is kept.
    public mutating func reset() {
        active = nil
        pending.removeAll()
        conflicting = nil
        completed = nil
        atomsReceived = 0
    }

    /// Current progress.
    public var progress: PetalProgress {
        PetalProgress(
            meta: active?.meta,
            sourceAtoms: active?.decoder.sourceAtoms ?? 0,
            rank: active?.decoder.rank ?? 0,
            atomsReceived: atomsReceived,
            integrityFailures: integrityFailures,
            complete: active?.done ?? false
        )
    }

    /// Takes the completed payload, if any; it is delivered exactly once.
    public mutating func takeCompleted() -> PetalCompletedPayload? {
        defer { completed = nil }
        return completed
    }

    private mutating func start(_ meta: PetalStreamMeta) {
        active = Active(
            meta: meta,
            decoder: PetalFountainDecoder(validatedSourceAtoms: meta.sourceAtoms),
            done: false
        )
        conflicting = nil
        completed = nil
        atomsReceived = 0
        let buffered = pending
        pending.removeAll()
        for atom in buffered where atom.tag == meta.tag {
            add(id: atom.id, atom: atom.atom)
        }
    }

    /// Offers a beacon from a field lane or lane `D`.
    public mutating func push(beacon: PetalBeacon) {
        let meta = beacon.meta
        guard beacon.header.tag == meta.tag, meta.length != 0, Int(meta.length) <= limits.maximumPayloadLength else { return }
        guard let current = active else {
            start(meta)
            return
        }
        if current.meta == meta {
            conflicting = nil
            return
        }
        // Two copies in one frame count as one sighting.
        if let candidate = conflicting, candidate.meta == meta, candidate.header.frame != beacon.header.frame {
            start(meta)
        } else {
            conflicting = beacon
        }
    }

    /// Offers atoms read from a lane.
    public mutating func push(atoms packet: PetalAtomPacket) {
        push(ring: nil, packets: [packet])
    }

    /// Resolve the identity before adding atoms, even when buffering is disabled.
    /// Prefer the ring beacon if a torn capture contains several counters.
    /// Returns false when this capture's checked identity was rejected.
    @discardableResult
    mutating func push(ring: PetalBeacon?, packets: [PetalAtomPacket]) -> Bool {
        if let beacon = ring ?? packets.lazy.compactMap(\.beacon).first {
            push(beacon: beacon)
            guard active?.meta == beacon.meta else { return false }
        }
        for packet in packets {
            if let beacon = packet.beacon, beacon.meta != active?.meta || beacon.header != packet.header { continue }
            pushPacketAtoms(packet)
        }
        return true
    }

    private mutating func pushPacketAtoms(_ packet: PetalAtomPacket) {
        for (index, atom) in packet.atoms.enumerated() {
            let id = packet.firstID &+ UInt32(truncatingIfNeeded: index)
            if let current = active {
                if current.meta.tag == packet.header.tag { add(id: id, atom: atom) }
            } else {
                // A zero limit disables buffering before the first beacon.
                guard limits.maximumPendingAtoms > 0 else { continue }
                let entry = PendingAtom(tag: packet.header.tag, id: id, atom: atom)
                guard !pending.contains(entry) else { continue }
                if pending.count >= limits.maximumPendingAtoms {
                    pending.removeFirst()
                }
                pending.append(entry)
            }
        }
    }

    /// Offers whatever lane `D` carried.
    public mutating func push(dLane: PetalDLane) {
        switch dLane {
        case .beacon(let beacon): push(beacon: beacon)
        case .atoms(let packet): push(atoms: packet)
        }
    }

    private mutating func add(id: UInt32, atom: [UInt8]) {
        guard var current = active, !current.done else { return }
        // Release the stored copy so the decoder mutates without copying.
        active = nil
        defer { active = current }
        atomsReceived = atomsReceived == UInt32.max ? atomsReceived : atomsReceived + 1
        current.decoder.addEncoded(crc: current.meta.crc, id: id, atom: atom)
        guard current.decoder.isComplete,
              let payload = current.decoder.solvedPayload(length: Int(current.meta.length)) else {
            return
        }
        if IrohaPeerCRC32CV1.checksum(payload) == current.meta.crc {
            current.done = true
            completed = PetalCompletedPayload(meta: current.meta, payload: Data(payload))
        } else {
            // Corrupt atoms slipped through: start the elimination over.
            integrityFailures = integrityFailures == UInt32.max ? integrityFailures : integrityFailures + 1
            current.decoder = PetalFountainDecoder(validatedSourceAtoms: current.meta.sourceAtoms)
        }
    }
}
