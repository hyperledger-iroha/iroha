import Foundation

/// Collects one response body under a byte limit.
///
/// `URLSession.AsyncBytes` delivers single bytes, and `Data.append(_: UInt8)` is far too
/// slow for bodies of megabytes. Bytes therefore gather in an array chunk first.
struct BoundedByteCollector {
    private static let chunkBytes = 16 * 1024

    private var data = Data()
    private var chunk: [UInt8] = []
    private var remaining: Int

    init(maximumBytes: Int, declaredBytes: Int? = nil) {
        precondition(maximumBytes >= 0)
        remaining = maximumBytes
        // A declared length is a claim of the peer: reserve one chunk at most.
        chunk.reserveCapacity(min(declaredBytes ?? Self.chunkBytes, maximumBytes, Self.chunkBytes))
    }

    /// Adds one byte. Returns `false`, and keeps nothing, once the limit is reached.
    mutating func append(_ byte: UInt8) -> Bool {
        guard remaining > 0 else { return false }
        remaining -= 1
        chunk.append(byte)
        if chunk.count == Self.chunkBytes {
            data.append(contentsOf: chunk)
            chunk.removeAll(keepingCapacity: true)
        }
        return true
    }

    /// Returns everything collected so far and leaves the collector empty.
    mutating func finish() -> Data {
        data.append(contentsOf: chunk)
        chunk = []
        defer { data = Data() }
        return data
    }
}

extension URLSession.AsyncBytes {
    /// Collects the whole body, or cancels the transfer and returns `nil` when the body is
    /// longer than `maximumBytes`.
    func collect(maximumBytes: Int) async throws -> Data? {
        var collector = BoundedByteCollector(maximumBytes: maximumBytes)
        do {
            for try await byte in self {
                guard collector.append(byte) else {
                    task.cancel()
                    return nil
                }
            }
        } catch {
            task.cancel()
            throw error
        }
        return collector.finish()
    }
}
