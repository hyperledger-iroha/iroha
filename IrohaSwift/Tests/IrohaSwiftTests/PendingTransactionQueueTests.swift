import XCTest
@testable import IrohaSwift

final class PendingTransactionQueueTests: XCTestCase {
    private func makeEnvelope() -> SignedTransactionEnvelope {
        let payload = Data([0x00, 0x01, 0x02])
        let signed = Data([0xAA, 0xBB])
        let hash = Data(repeating: 0x11, count: 32)
        return SignedTransactionEnvelope(norito: payload, signedTransaction: signed, payload: nil, transactionHash: hash)
    }

    private func makeQueueURL(_ name: String = "pending") -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: directory) }
        return directory.appendingPathComponent("\(name).queue")
    }

    func testFileQueueRoundTrip() throws {
        let url = makeQueueURL()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        let envelope = makeEnvelope()
        try queue.enqueue(envelope)
        XCTAssertEqual(try queue.size(), 1)

        let drained = try queue.drain()
        XCTAssertEqual(drained.count, 1)
        XCTAssertEqual(drained.first?.envelope.norito, envelope.norito)
        XCTAssertEqual(drained.first?.envelope.transactionHash, envelope.transactionHash)
        XCTAssertEqual(try queue.size(), 0)
    }

    func testEnqueueUsesCurrentTimeAndPreservesExplicitReplayTime() throws {
        let queue = try FilePendingTransactionQueue(fileURL: makeQueueURL())
        let envelope = makeEnvelope()
        let before = UInt64(Date().timeIntervalSince1970 * 1_000)
        try queue.enqueue(envelope)
        let after = UInt64((Date().timeIntervalSince1970 * 1_000).rounded(.up))
        let record = try XCTUnwrap(queue.drain().first)
        XCTAssertGreaterThanOrEqual(record.enqueuedAtMs, before)
        XCTAssertLessThanOrEqual(record.enqueuedAtMs, after)

        try queue.enqueue(PendingTransactionRecord(envelope: envelope, enqueuedAtMs: UInt64.max))
        try queue.enqueue(record)
        XCTAssertEqual(try queue.drain().map(\.enqueuedAtMs), [UInt64.max, record.enqueuedAtMs])
    }

    func testAppendAfterMissingNewlineRespectsExactByteBudget() throws {
        let url = makeQueueURL()
        let first = PendingTransactionRecord(envelope: makeEnvelope(), enqueuedAtMs: 2)
        let second = PendingTransactionRecord(envelope: makeEnvelope(), enqueuedAtMs: 1)
        try FilePendingTransactionQueue(fileURL: url).enqueue(first)
        let line = try Data(contentsOf: url)
        let truncated = Data(line.dropLast())
        try truncated.write(to: url)
        let limit = 2 * line.count
        let small = try FilePendingTransactionQueue(fileURL: url, configuration: .init(maxBytes: limit - 1))
        XCTAssertThrowsError(try small.enqueue(second)) { error in
            guard case FilePendingTransactionQueueError.overflowBytes = error else {
                return XCTFail("Unexpected error \(error)")
            }
        }
        XCTAssertEqual(try Data(contentsOf: url), truncated)
        let exact = try FilePendingTransactionQueue(fileURL: url, configuration: .init(maxBytes: limit))
        try exact.enqueue(second)
        XCTAssertEqual(try Data(contentsOf: url).count, limit)
        XCTAssertEqual(try exact.drain().map(\.enqueuedAtMs), [2, 1])
    }

    func testMalformedTailDoesNotConsumeEarlierRecordsOrAcceptMoreWrites() throws {
        let url = makeQueueURL()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        try queue.enqueue(makeEnvelope())
        let first = try Data(contentsOf: url)
        for torn in [Data(first.dropLast(5)), Data("%%%".utf8), Data("{}".utf8).base64EncodedData()] {
            let damaged = first + torn
            try damaged.write(to: url)
            XCTAssertThrowsError(try queue.enqueue(makeEnvelope())) { error in
                guard case FilePendingTransactionQueueError.corruptedEntry(index: 1) = error else {
                    return XCTFail("Unexpected error \(error)")
                }
            }
            XCTAssertEqual(try Data(contentsOf: url), damaged)
            XCTAssertThrowsError(try queue.drain())
            XCTAssertEqual(try Data(contentsOf: url), damaged)
        }
    }

    func testDrainingThroughSymlinkDoesNotReplayTheTarget() throws {
        let url = makeQueueURL()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        let alias = url.appendingPathExtension("alias")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: url)
        try queue.enqueue(makeEnvelope())
        let other = try FilePendingTransactionQueue(fileURL: alias)
        XCTAssertEqual(try other.drain().count, 1)
        XCTAssertTrue(try queue.drain().isEmpty)
        try other.enqueue(makeEnvelope())
        XCTAssertEqual(try queue.size(), 1)
        try other.clear()
        XCTAssertEqual(try queue.size(), 0)
    }

    func testHardLinkedQueueEntriesAreDrainedOnlyOnce() throws {
        let url = makeQueueURL()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        let alias = url.appendingPathExtension("link")
        try FileManager.default.linkItem(at: url, to: alias)
        let other = try FilePendingTransactionQueue(fileURL: alias)
        try queue.enqueue(makeEnvelope())
        XCTAssertEqual(try other.drain().count, 1)
        XCTAssertTrue(try queue.drain().isEmpty)
    }

    func testSeparateHandlesRetainEveryConcurrentEnqueue() throws {
        let url = makeQueueURL()
        let envelope = makeEnvelope()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        DispatchQueue.concurrentPerform(iterations: 64) { index in
            do {
                let other = try FilePendingTransactionQueue(fileURL: url)
                try other.enqueue(PendingTransactionRecord(envelope: envelope, enqueuedAtMs: UInt64(index)))
            } catch {
                XCTFail("Failed to enqueue \(index): \(error)")
            }
        }
        XCTAssertEqual(try queue.drain().map(\.enqueuedAtMs).sorted(), Array(UInt64(0)..<64))
    }

    func testInitializerRejectsDirectoryAsQueueFile() throws {
        let url = makeQueueURL()
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        XCTAssertThrowsError(try FilePendingTransactionQueue(fileURL: url))
    }

    func testClearRecreatesAnExternallyRemovedArchive() throws {
        let url = makeQueueURL()
        let queue = try FilePendingTransactionQueue(fileURL: url)
        try FileManager.default.removeItem(at: url)
        try queue.clear()
        try queue.enqueue(makeEnvelope())
        XCTAssertEqual(try queue.drain().count, 1)
    }

    func testDrainRejectsOversizeFile() throws {
        let url = makeQueueURL("oversize")
        let config = FilePendingTransactionQueueConfiguration(maxRecords: 4, maxBytes: 16)
        _ = try FilePendingTransactionQueue(fileURL: url, configuration: config)
        try Data(repeating: 0x41, count: 32).write(to: url)

        let queue = try FilePendingTransactionQueue(fileURL: url, configuration: config)
        XCTAssertThrowsError(try queue.drain()) { error in
            guard case FilePendingTransactionQueueError.overflowBytes = error else {
                return XCTFail("expected overflowBytes error, got \(error)")
            }
        }
    }

    func testDrainRejectsCorruptedLines() throws {
        let url = makeQueueURL("corrupted-line")
        _ = try FilePendingTransactionQueue(fileURL: url)
        guard let data = "%%%".data(using: .utf8) else {
            XCTFail("failed to encode corrupted payload")
            return
        }
        try data.write(to: url)

        let queue = try FilePendingTransactionQueue(fileURL: url)
        XCTAssertThrowsError(try queue.drain()) { error in
            guard case FilePendingTransactionQueueError.corruptedEntry(let index) = error else {
                return XCTFail("expected corrupted entry error, got \(error)")
            }
            XCTAssertEqual(index, 0)
        }
    }

    func testEnqueueRejectsOverflowRecords() throws {
        let url = makeQueueURL("enqueue-limit")
        let config = FilePendingTransactionQueueConfiguration(maxRecords: 1, maxBytes: 1 << 20)
        let queue = try FilePendingTransactionQueue(fileURL: url, configuration: config)
        try queue.enqueue(makeEnvelope())

        XCTAssertThrowsError(try queue.enqueue(makeEnvelope())) { error in
            guard case FilePendingTransactionQueueError.overflowRecords(let limit) = error else {
                return XCTFail("expected overflow records error, got \(error)")
            }
            XCTAssertEqual(limit, config.maxRecords)
        }
    }

    func testRejectsTooManyRecords() throws {
        let url = makeQueueURL("too-many")
        let config = FilePendingTransactionQueueConfiguration(maxRecords: 1, maxBytes: 1 << 20)
        _ = try FilePendingTransactionQueue(fileURL: url, configuration: config)
        let record = PendingTransactionRecord(envelope: makeEnvelope())
        let encoded = try JSONEncoder().encode(record).base64EncodedString()
        let content = [encoded, encoded].joined(separator: "\n") + "\n"
        try Data(content.utf8).write(to: url)

        let queue = try FilePendingTransactionQueue(fileURL: url, configuration: config)
        XCTAssertThrowsError(try queue.drain()) { error in
            guard case FilePendingTransactionQueueError.overflowRecords(let limit) = error else {
                return XCTFail("expected overflow records error, got \(error)")
            }
            XCTAssertEqual(limit, config.maxRecords)
        }
    }

}
