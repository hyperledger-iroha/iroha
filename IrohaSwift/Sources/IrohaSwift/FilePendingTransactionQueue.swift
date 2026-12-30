import Foundation

public enum FilePendingTransactionQueueError: Error, LocalizedError {
    case corruptedEntry(index: Int)
    case unreadableData
    case overflowRecords(limit: Int)
    case overflowBytes(limit: Int)

    public var errorDescription: String? {
        switch self {
        case .corruptedEntry(let index):
            return "Pending queue entry \(index) is corrupted."
        case .unreadableData:
            return "Pending queue file contains unreadable data."
        case .overflowRecords(let limit):
            return "Pending queue exceeded the configured record limit (\(limit))."
        case .overflowBytes(let limit):
            return "Pending queue file exceeded the configured size limit (\(limit) bytes)."
        }
    }
}

public struct FilePendingTransactionQueueConfiguration: Sendable {
    public var maxRecords: Int
    public var maxBytes: Int

    public init(maxRecords: Int = 256, maxBytes: Int = 1 << 20) {
        self.maxRecords = maxRecords
        self.maxBytes = maxBytes
    }
}

/// File-backed queue that stores base64-encoded JSON records (one per line).
/// Handles in the same process coordinate appends, drains and clears. Use one
/// writer process per archive. A partial final line requires explicit repair.
public final class FilePendingTransactionQueue: PendingTransactionQueue {
    private let fileURL: URL
    private let configuration: FilePendingTransactionQueueConfiguration
    // The complete check-and-append and read-and-truncate operations must be
    // serialized even when callers open the same archive through different links.
    private static let ioQueue = DispatchQueue(label: "org.hyperledger.irohaSwift.FilePendingTransactionQueue")
    private let encoder = JSONEncoder()
    private let decoder = JSONDecoder()

    public init(fileURL: URL, configuration: FilePendingTransactionQueueConfiguration = .init()) throws {
        guard fileURL.isFileURL else { throw CocoaError(.fileReadUnsupportedScheme) }
        self.fileURL = fileURL.resolvingSymlinksInPath()
        self.configuration = configuration
        try Self.ioQueue.sync {
            try prepareFile()
        }
    }

    public func enqueue(_ envelope: SignedTransactionEnvelope) throws {
        try enqueue(PendingTransactionRecord(envelope: envelope))
    }

    public func enqueue(_ record: PendingTransactionRecord) throws {
        try Self.ioQueue.sync {
            // Keep the size checks, tail validation and write on the same
            // file even if another archive is renamed onto this path.
            let handle = try FileHandle(forUpdating: fileURL)
            defer { try? handle.close() }
            let (count, tail) = try scan(handle)
            if count >= configuration.maxRecords {
                throw FilePendingTransactionQueueError.overflowRecords(limit: configuration.maxRecords)
            }
            var bytes = Data()
            if let tail {
                // An interrupted append can leave either a complete record
                // without its newline or an unreadable fragment.
                _ = try decodeRecord(tail, index: count - 1)
                bytes.append(0x0A)
            }
            bytes.append(try encoder.encode(record).base64EncodedData())
            bytes.append(0x0A)
            try appendBytes(bytes, to: handle)
        }
    }

    public func drain() throws -> [PendingTransactionRecord] {
        try Self.ioQueue.sync {
            guard FileManager.default.fileExists(atPath: fileURL.path) else { return [] }
            let handle = try FileHandle(forUpdating: fileURL)
            defer { try? handle.close() }
            var records: [PendingTransactionRecord] = []
            try scan(handle) { line, index in
                records.append(try self.decodeRecord(line, index: index))
            }
            // Truncate only the decoded archive, including any hard links to it.
            try handle.truncate(atOffset: 0)
            return records
        }
    }

    public func size() throws -> Int {
        try Self.ioQueue.sync {
            guard FileManager.default.fileExists(atPath: fileURL.path) else { return 0 }
            let handle = try FileHandle(forReadingFrom: fileURL)
            defer { try? handle.close() }
            return try scan(handle).count
        }
    }

    public func clear() throws {
        try Self.ioQueue.sync {
            try prepareFile()
            let handle = try FileHandle(forWritingTo: fileURL)
            defer { try? handle.close() }
            try handle.truncate(atOffset: 0)
        }
    }

    private func prepareFile() throws {
        let directory = fileURL.deletingLastPathComponent()
        if !FileManager.default.fileExists(atPath: directory.path) {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        if !FileManager.default.fileExists(atPath: fileURL.path) {
            try Data().write(to: fileURL, options: .withoutOverwriting)
        }
        let attributes = try FileManager.default.attributesOfItem(atPath: fileURL.path)
        guard attributes[.type] as? FileAttributeType == .typeRegular else {
            throw FilePendingTransactionQueueError.unreadableData
        }
    }

    private func decodeRecord(_ line: Data, index: Int) throws -> PendingTransactionRecord {
        guard let decoded = Data(base64Encoded: line),
              let record = try? decoder.decode(PendingTransactionRecord.self, from: decoded) else {
            throw FilePendingTransactionQueueError.corruptedEntry(index: index)
        }
        return record
    }

    private func appendBytes(_ data: Data, to handle: FileHandle) throws {
        let end = try handle.seekToEnd()
        guard let size = Int(exactly: end), size <= configuration.maxBytes,
              data.count <= configuration.maxBytes - size else {
            throw FilePendingTransactionQueueError.overflowBytes(limit: configuration.maxBytes)
        }
        do {
            try handle.write(contentsOf: data)
            try handle.synchronize()
        } catch {
            try handle.truncate(atOffset: end)
            throw error
        }
    }

    /// Count records and return the unterminated final line, if present.
    @discardableResult
    private func scan(_ handle: FileHandle,
                      _ body: ((Data, Int) throws -> Void)? = nil) throws -> (count: Int, tail: Data?) {
        guard let fileSize = Int(exactly: try handle.seekToEnd()), fileSize <= configuration.maxBytes else {
            throw FilePendingTransactionQueueError.overflowBytes(limit: configuration.maxBytes)
        }
        guard fileSize > 0 else { return (0, nil) }
        try handle.seek(toOffset: 0)
        var buffer = Data()
        var lineIndex = 0
        let newline: UInt8 = 0x0A
        while let chunk = try handle.read(upToCount: 4096), !chunk.isEmpty {
            buffer.append(chunk)
            while let newlineIndex = buffer.firstIndex(of: newline) {
                let line = buffer.prefix(upTo: newlineIndex)
                buffer.removeSubrange(0...newlineIndex)
                if lineIndex >= configuration.maxRecords {
                    throw FilePendingTransactionQueueError.overflowRecords(limit: configuration.maxRecords)
                }
                try body?(Data(line), lineIndex)
                lineIndex += 1
            }
            if buffer.count > configuration.maxBytes {
                throw FilePendingTransactionQueueError.overflowBytes(limit: configuration.maxBytes)
            }
        }
        if !buffer.isEmpty {
            if lineIndex >= configuration.maxRecords {
                throw FilePendingTransactionQueueError.overflowRecords(limit: configuration.maxRecords)
            }
            try body?(buffer, lineIndex)
            return (lineIndex + 1, buffer)
        }
        return (lineIndex, nil)
    }
}
