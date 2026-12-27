import CryptoKit
import XCTest
@testable import IrohaSwift

final class ConnectQueueJournalTests: XCTestCase {
    private static let payloadHashHex = "0c9013aace0ce95d2142a591dac6a41e84b9723221ef528768652f724aa75ba3"

    func testAppendAndReadRecords() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-1".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        let first = Data([0x01, 0x02, 0x03])
        let second = Data([0xAA, 0xBB])
        try journal.append(direction: .appToWallet,
                           sequence: 1,
                           ciphertext: first,
                           receivedAtMs: 10,
                           ttlOverrideMs: 1_000)
        try journal.append(direction: .walletToApp,
                           sequence: 9,
                           ciphertext: second,
                           receivedAtMs: 12,
                           ttlOverrideMs: 1_000)

        let appRecords = try journal.records(direction: .appToWallet, nowMs: 500)
        XCTAssertEqual(appRecords.count, 1)
        XCTAssertEqual(appRecords.first?.sequence, 1)
        XCTAssertEqual(appRecords.first?.ciphertext, first)

        let walletRecords = try journal.records(direction: .walletToApp, nowMs: 500)
        XCTAssertEqual(walletRecords.count, 1)
        XCTAssertEqual(walletRecords.first?.sequence, 9)
        XCTAssertEqual(walletRecords.first?.ciphertext, second)
    }

    func testEvictsWhenMaxRecordsExceeded() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-2".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 2,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        for seq in 1...3 {
            let payload = Data(repeating: UInt8(seq), count: 4)
            try journal.append(direction: .appToWallet,
                               sequence: UInt64(seq),
                               ciphertext: payload,
                               receivedAtMs: UInt64(seq),
                               ttlOverrideMs: 60_000)
        }

        let records = try journal.records(direction: .appToWallet, nowMs: 10)
        XCTAssertEqual(records.map(\.sequence), [2, 3])
    }

    func testOversizedLiveAppendLeavesJournalUnchanged() throws {
        let tmp = makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: tmp) }
        let sessionID = Data("oversized-append".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        let retained = try ConnectJournalRecord(direction: .appToWallet,
                                                sequence: 1,
                                                payloadHash: Data(repeating: 0x11, count: 32),
                                                ciphertext: Data([1]),
                                                receivedAtMs: 1,
                                                expiresAtMs: 100)
        let bytes = try retained.encodeEnvelope()
        try bytes.write(to: storage.appQueueURL)
        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 1,
                                                               maxBytesPerQueue: bytes.count))
        XCTAssertThrowsError(try journal.append(direction: .appToWallet,
                                                 sequence: 2,
                                                 ciphertext: Data([2, 2]),
                                                 receivedAtMs: 2)) { error in
            guard case ConnectQueueError.overflow(let limit) = error else {
                return XCTFail("expected a byte limit error, got \(error)")
            }
            XCTAssertEqual(limit, bytes.count)
        }
        XCTAssertEqual(try Data(contentsOf: storage.appQueueURL), bytes)
        XCTAssertEqual(try journal.records(direction: .appToWallet, nowMs: 2), [retained])
    }

    func testByteLimitAllowsExactFitAndPrunesExpiryBeforeEviction() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: tmp) }
        let empty = try ConnectJournalRecord(direction: .walletToApp,
                                             sequence: 0,
                                             payloadHash: Data(count: 32),
                                             ciphertext: Data(),
                                             receivedAtMs: 0,
                                             expiresAtMs: 1)
        let overhead = try empty.encodeEnvelope().count
        let limit = 2 * (overhead + 1)
        let journal = ConnectQueueJournal(sessionID: Data("byte-limit".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 2,
                                                               maxBytesPerQueue: limit))
        try journal.append(direction: .walletToApp, sequence: 1, ciphertext: Data([1]), receivedAtMs: 1)
        try journal.append(direction: .walletToApp, sequence: 2, ciphertext: Data([2]),
                           receivedAtMs: 2, ttlOverrideMs: 1)
        try journal.append(direction: .walletToApp, sequence: 3, ciphertext: Data([3]), receivedAtMs: 3)
        let retained = try journal.records(direction: .walletToApp, nowMs: 3)
        XCTAssertEqual(retained.map(\.sequence), [1, 3])
        try journal.append(direction: .walletToApp, sequence: 4, ciphertext: Data(count: limit),
                           receivedAtMs: 4, ttlOverrideMs: 0)
        XCTAssertEqual(try journal.records(direction: .walletToApp, nowMs: 4), retained)
        try journal.append(direction: .walletToApp, sequence: 5,
                           ciphertext: Data(count: limit - overhead),
                           receivedAtMs: 5)
        let records = try journal.records(direction: .walletToApp, nowMs: 5)
        XCTAssertEqual(records.map(\.sequence), [5])
        XCTAssertEqual(try records.first?.encodeEnvelope().count, limit)
    }

    func testNonpositiveRecordLimitRejectsLiveAppendWithoutCreatingAQueue() throws {
        let tmp = makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: tmp) }
        for limit in [-1, 0] {
            let journal = ConnectQueueJournal(sessionID: Data("no-slots".utf8),
                                              configuration: .init(rootDirectory: tmp,
                                                                   maxRecordsPerQueue: limit))
            XCTAssertThrowsError(try journal.append(direction: .appToWallet, sequence: 1,
                                                     ciphertext: Data([1]), receivedAtMs: 1)) { error in
                guard case ConnectQueueError.overflow(let reported) = error else {
                    return XCTFail("expected a record limit error, got \(error)")
                }
                XCTAssertEqual(reported, limit)
            }
            XCTAssertTrue(try journal.records(direction: .appToWallet, nowMs: 1).isEmpty)
        }
    }

    func testPopOldestRemovesRecords() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-3".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        for seq in 10...12 {
            let payload = Data(repeating: UInt8(seq), count: 2)
            try journal.append(direction: .walletToApp,
                               sequence: UInt64(seq),
                               ciphertext: payload,
                               receivedAtMs: UInt64(seq),
                               ttlOverrideMs: 60_000)
        }

        let drained = try journal.popOldest(direction: .walletToApp, count: 2, nowMs: 100)
        XCTAssertEqual(drained.map(\.sequence), [10, 11])

        let remaining = try journal.records(direction: .walletToApp, nowMs: 100)
        XCTAssertEqual(remaining.map(\.sequence), [12])
    }

    func testConcurrentPopsAcrossAliasedJournalHandlesConsumeEachFrameOnce() throws {
        final class Results: @unchecked Sendable {
            private let lock = NSLock()
            private(set) var sequences: [UInt64] = []

            func record(_ records: [ConnectJournalRecord]) {
                lock.lock()
                defer { lock.unlock() }
                sequences.append(contentsOf: records.map(\.sequence))
            }
        }

        let tmp = makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: tmp) }
        let root = tmp.appendingPathComponent("root", isDirectory: true)
        let alias = tmp.appendingPathComponent("alias", isDirectory: true)
        let sessionID = Data("concurrent-pops".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: root),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
        let count = 16
        var seed = Data()
        for index in 0...count {
            let record = try ConnectJournalRecord(direction: .appToWallet,
                                                  sequence: UInt64(index),
                                                  payloadHash: Data(count: 32),
                                                  ciphertext: Data([UInt8(index)]),
                                                  receivedAtMs: 1,
                                                  expiresAtMs: 100)
            seed.append(try record.encodeEnvelope())
        }
        try seed.write(to: storage.appQueueURL)
        let results = Results()
        DispatchQueue.concurrentPerform(iterations: count) { index in
            let directory = index.isMultiple(of: 2) ? root : alias
            let journal = ConnectQueueJournal(sessionID: sessionID, configuration: .init(rootDirectory: directory))
            do {
                results.record(try journal.popOldest(direction: .appToWallet, count: 1, nowMs: 2))
            } catch {
                XCTFail("concurrent pop failed with \(error)")
            }
        }
        XCTAssertEqual(results.sequences.sorted(), (0..<count).map(UInt64.init))
        let journal = ConnectQueueJournal(sessionID: sessionID, configuration: .init(rootDirectory: root))
        XCTAssertEqual(try journal.records(direction: .appToWallet, nowMs: 2).map(\.sequence), [UInt64(count)])
    }

    func testConcurrentAppendsAcrossJournalHandlesKeepEveryFrame() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: tmp) }
        let sessionID = Data("concurrent-appends".utf8)
        let count = 16
        DispatchQueue.concurrentPerform(iterations: count) { index in
            let journal = ConnectQueueJournal(sessionID: sessionID, configuration: .init(rootDirectory: tmp))
            do {
                try journal.append(direction: .walletToApp,
                                   sequence: UInt64(index),
                                   ciphertext: Data([UInt8(index)]),
                                   receivedAtMs: 1)
            } catch {
                XCTFail("concurrent append failed with \(error)")
            }
        }
        let journal = ConnectQueueJournal(sessionID: sessionID, configuration: .init(rootDirectory: tmp))
        let records = try journal.records(direction: .walletToApp, nowMs: 2)
        XCTAssertEqual(records.map(\.sequence).sorted(), (0..<count).map(UInt64.init))
    }

    func testPopOldestRejectsNonPositiveCount() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-3b".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))

        XCTAssertThrowsError(
            try journal.popOldest(direction: .walletToApp, count: 0, nowMs: 100)
        ) { error in
            guard case ConnectQueueError.invalidCount(0) = error else {
                return XCTFail("Expected invalidCount error, got \(error)")
            }
        }
    }

    private func journalRecordFixture() throws -> Data {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { root.deleteLastPathComponent() }
        let fixture = root.appendingPathComponent("fixtures/sdk/connect_journal_record_v1.hex")
        let hex = try String(contentsOf: fixture, encoding: .utf8).trimmingCharacters(in: .newlines)
        return try XCTUnwrap(Data(hexString: hex))
    }

    func testJournalRecordMatchesSharedEnvelope() throws {
        let bytes = try journalRecordFixture()
        let record = try ConnectJournalRecord(direction: .appToWallet,
                                              sequence: 1,
                                              payloadHash: XCTUnwrap(Data(hexString: Self.payloadHashHex)),
                                              ciphertext: Data("payload-hash".utf8),
                                              receivedAtMs: 0,
                                              expiresAtMs: 60_000)
        XCTAssertEqual(try record.encodeEnvelope(), bytes)
        let decoded = try ConnectJournalRecord.decode(from: bytes, offset: 0)
        XCTAssertEqual(decoded.record, record)
        XCTAssertEqual(decoded.bytes, bytes.count)
    }

    func testJournalRecordRejectsMismatchedCiphertextLengthWithValidChecksum() throws {
        let bytes = try journalRecordFixture()
        let lengthOffset = 1 + 8 + 8 + 8
        for length in [UInt32(11), 13, .max] {
            var payload = Data(bytes.dropFirst(ConnectJournalRecord.headerLength))
            withUnsafeBytes(of: length.littleEndian) {
                payload.replaceSubrange(lengthOffset..<(lengthOffset + 4), with: $0)
            }
            // Recompute the outer checksum over the altered inner length.
            let malformed = noritoEncode(typeName: ConnectJournalRecord.schemaName, payload: payload)
            XCTAssertThrowsError(try ConnectJournalRecord.decode(from: malformed + bytes, offset: 0)) { error in
                guard case ConnectQueueError.corrupted = error else {
                    return XCTFail("expected ciphertext length rejection, got \(error)")
                }
            }
        }
    }

    func testJournalRecordConsumesOnlyOneEnvelopeFromSlicedData() throws {
        let bytes = try journalRecordFixture()
        let stream = (Data([0xff]) + bytes + bytes).dropFirst()
        let first = try ConnectJournalRecord.decode(from: stream, offset: 0)
        XCTAssertEqual(first.bytes, bytes.count)
        let second = try ConnectJournalRecord.decode(from: stream, offset: first.bytes)
        XCTAssertEqual(second.record, first.record)
        XCTAssertEqual(first.bytes + second.bytes, stream.count)
    }

    func testJournalRecordRejectsExtremeOffsetsAndPayloadLengths() throws {
        let bytes = try journalRecordFixture()
        for offset in [Int.min, -1, bytes.count - ConnectJournalRecord.headerLength + 1, bytes.count, Int.max] {
            XCTAssertThrowsError(try ConnectJournalRecord.decode(from: bytes, offset: offset))
        }
        let lengthOffset = 4 + 2 + 16 + 1
        for length in [UInt64(Int.max), .max] {
            var malformed = bytes
            withUnsafeBytes(of: length.littleEndian) {
                malformed.replaceSubrange(lengthOffset..<(lengthOffset + 8), with: $0)
            }
            XCTAssertThrowsError(try ConnectJournalRecord.decode(from: malformed, offset: 0))
        }
    }

    func testPayloadHashUsesBlake3() throws {
        try requireBlake3()
        let payload = Data("payload-hash".utf8)
        let expected = try XCTUnwrap(NoritoNativeBridge.shared.blake3Hash(data: payload),
                                     "NoritoBridge blake3 hashing is unavailable")
        XCTAssertEqual(expected.hexEncodedString(), Self.payloadHashHex)

        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-blake3".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        try journal.append(direction: .appToWallet,
                           sequence: 1,
                           ciphertext: payload,
                           receivedAtMs: 0,
                           ttlOverrideMs: 60_000)

        let records = try journal.records(direction: .appToWallet, nowMs: 1)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.payloadHash, expected)
    }

    func testExpiredRecordsArePruned() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-4".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 1))
        try journal.append(direction: .appToWallet,
                           sequence: 42,
                           ciphertext: Data([0xFF]),
                           receivedAtMs: 0,
                           ttlOverrideMs: 1)
        let records = try journal.records(direction: .appToWallet, nowMs: 5)
        XCTAssertTrue(records.isEmpty)
    }

    func testAppendClampsExpiryOverflow() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-expiry-overflow".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        let nearMax = UInt64.max - 1
        try journal.append(direction: .appToWallet,
                           sequence: 1,
                           ciphertext: Data([0x0A]),
                           receivedAtMs: nearMax,
                           ttlOverrideMs: 10)
        let records = try journal.records(direction: .appToWallet, nowMs: 0)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.expiresAtMs, UInt64.max)
    }

    func testNegativeRetentionIntervalClampsToZero() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let journal = ConnectQueueJournal(sessionID: Data("session-negative-ttl".utf8),
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 8,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: -5))
        try journal.append(direction: .appToWallet,
                           sequence: 1,
                           ciphertext: Data([0x01]),
                           receivedAtMs: 100)
        let records = try journal.records(direction: .appToWallet, nowMs: 0)
        XCTAssertTrue(records.isEmpty)
    }

    func testRejectsOversizedQueueFile() throws {
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("oversized-queue".utf8)
        let config = ConnectQueueJournal.Configuration(rootDirectory: tmp,
                                                       maxRecordsPerQueue: 8,
                                                       maxBytesPerQueue: 64,
                                                       retentionInterval: 60)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        let oversized = Data(repeating: 0xAA, count: 128)
        try oversized.write(to: storage.appQueueURL)

        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: config,
                                          fileManager: .default)
        XCTAssertThrowsError(try journal.records(direction: .appToWallet, nowMs: 0)) { error in
            guard case ConnectQueueError.overflow(let limit) = error else {
                return XCTFail("expected overflow error, got \(error)")
            }
            XCTAssertEqual(limit, config.maxBytesPerQueue)
        }
    }

    func testRejectsTruncatedHeader() throws {
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("truncated-header".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        try Data([0x00, 0x01, 0x02]).write(to: storage.walletQueueURL)

        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        XCTAssertThrowsError(try journal.records(direction: .walletToApp, nowMs: 0)) { error in
            guard case ConnectQueueError.corrupted = error else {
                return XCTFail("expected corrupted error, got \(error)")
            }
        }
    }

    func testRejectsTruncatedPayload() throws {
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("truncated-payload".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        let record = try ConnectJournalRecord(direction: .appToWallet,
                                              sequence: 1,
                                              payloadHash: Data(repeating: 0x11, count: 32),
                                              ciphertext: Data([0xAA, 0xBB]),
                                              receivedAtMs: 0,
                                              expiresAtMs: 10_000)
        var envelope = try record.encodeEnvelope()
        envelope.removeLast()
        try envelope.write(to: storage.appQueueURL)

        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        XCTAssertThrowsError(try journal.records(direction: .appToWallet, nowMs: 0)) { error in
            guard case ConnectQueueError.corrupted = error else {
                return XCTFail("expected corrupted error, got \(error)")
            }
        }
    }

    func testReadsRecordWithHeaderPadding() throws {
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("padded-record".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        let record = try ConnectJournalRecord(direction: .appToWallet,
                                              sequence: 7,
                                              payloadHash: Data(repeating: 0x22, count: 32),
                                              ciphertext: Data([0xAB, 0xCD]),
                                              receivedAtMs: 1,
                                              expiresAtMs: 10_000)
        let envelope = try record.encodeEnvelope()
        let headerLen = ConnectJournalRecord.headerLength
        var padded = Data()
        padded.append(envelope.prefix(headerLen))
        padded.append(Data(repeating: 0, count: 8))
        padded.append(envelope.dropFirst(headerLen))
        try padded.write(to: storage.appQueueURL)

        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        let records = try journal.records(direction: .appToWallet, nowMs: 0)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.sequence, record.sequence)
    }

    func testRejectsFileWithTooManyRecords() throws {
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("too-many-records".utf8)
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        try storage.ensureSessionDirectory()
        let first = try ConnectJournalRecord(direction: .appToWallet,
                                             sequence: 1,
                                             payloadHash: Data(repeating: 0x22, count: 32),
                                             ciphertext: Data([0x01]),
                                             receivedAtMs: 0,
                                             expiresAtMs: 10_000)
        let second = try ConnectJournalRecord(direction: .appToWallet,
                                              sequence: 2,
                                              payloadHash: Data(repeating: 0x33, count: 32),
                                              ciphertext: Data([0x02]),
                                              receivedAtMs: 1,
                                              expiresAtMs: 10_000)
        var payload = Data()
        payload.append(try first.encodeEnvelope())
        payload.append(try second.encodeEnvelope())
        try payload.write(to: storage.appQueueURL)

        let config = ConnectQueueJournal.Configuration(rootDirectory: tmp,
                                                       maxRecordsPerQueue: 1,
                                                       maxBytesPerQueue: 1 << 20,
                                                       retentionInterval: 60)
        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: config,
                                          fileManager: .default)
        XCTAssertThrowsError(try journal.records(direction: .appToWallet, nowMs: 0)) { error in
            guard case ConnectQueueError.overflow(let limit) = error else {
                return XCTFail("expected overflow error, got \(error)")
            }
            XCTAssertEqual(limit, config.maxRecordsPerQueue)
        }
    }

    func testSessionDirectoryUsesSha256Component() throws {
        try requireBlake3()
        let tmp = makeTemporaryDirectory()
        let sessionID = Data("session-5".utf8)
        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp,
                                                               maxRecordsPerQueue: 1,
                                                               maxBytesPerQueue: 1 << 20,
                                                               retentionInterval: 60))
        try journal.append(direction: .appToWallet,
                           sequence: 1,
                           ciphertext: Data([0x00]),
                           receivedAtMs: 0,
                           ttlOverrideMs: 10_000)
        let digest = SHA256.hash(data: sessionID)
        let hex = digest.map { String(format: "%02x", $0) }.joined()
        let queueURL = tmp
            .appendingPathComponent(hex, isDirectory: true)
            .appendingPathComponent("app_to_wallet.queue", isDirectory: false)
        XCTAssertTrue(FileManager.default.fileExists(atPath: queueURL.path))
    }

    private func makeTemporaryDirectory() -> URL {
        let base = FileManager.default.temporaryDirectory
        let url = base.appendingPathComponent("iroha-connect-journal-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func requireBlake3() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.blake3Hash(data: Data()) != nil,
            "NoritoBridge blake3 hashing unavailable"
        )
    }
}
