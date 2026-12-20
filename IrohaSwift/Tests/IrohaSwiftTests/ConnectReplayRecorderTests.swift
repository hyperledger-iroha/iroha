import Foundation
import XCTest

@testable import IrohaSwift

final class ConnectReplayRecorderTests: XCTestCase {
    func testForeignFramesDoNotEnterSessionDiagnostics() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let recorder = ConnectReplayRecorder(sessionID: Data([1]), diagnosticsRoot: root)
        let frame = ConnectFrame(sessionID: Data([2]), direction: .appToWallet, sequence: 1,
                                 kind: .control(.ping(.init(nonce: 1))))
        XCTAssertThrowsError(try recorder.record(frame: frame))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
    }

    func testRecorderReloadsLiveStatsAfterRestartAndPersistsTheReturnedSnapshot() throws {
        let id = Data([3])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        try storage.ensureSessionDirectory()
        let record = try ConnectJournalRecord(direction: .appToWallet, sequence: 7,
                                              payloadHash: Data(count: 32), ciphertext: Data([4, 5]),
                                              receivedAtMs: 10, expiresAtMs: 20)
        try record.encodeEnvelope().write(to: storage.appQueueURL)
        var stale = storage.makeDefaultSnapshot()
        stale.lastUpdatedMs = 1
        stale.state = .throttled
        stale.reason = "disk_watermark"
        stale.walletToApp.depth = 9
        try storage.saveSnapshot(stale)
        let control = ConnectFrame(sessionID: id, direction: .walletToApp, sequence: 8,
                                   kind: .control(.ping(.init(nonce: 1))))
        let recorder = ConnectReplayRecorder(sessionID: id, diagnosticsRoot: root)
        let snapshot = try recorder.record(frame: control, timestampMs: 19)
        XCTAssertEqual(snapshot.appToWallet,
                       .init(depth: 1, bytes: 2, oldestSequence: 7, newestSequence: 7,
                             oldestTimestampMs: 10, newestTimestampMs: 10))
        XCTAssertEqual(snapshot.walletToApp, .empty)
        XCTAssertEqual(snapshot.state, .throttled)
        XCTAssertEqual(snapshot.reason, "disk_watermark")
        XCTAssertNotEqual(snapshot.lastUpdatedMs, stale.lastUpdatedMs)
        XCTAssertEqual(try storage.loadSnapshot(), snapshot)
        let restarted = ConnectReplayRecorder(sessionID: id, diagnosticsRoot: root)
        let expired = try restarted.record(frame: control, timestampMs: 20)
        XCTAssertEqual(expired.appToWallet, .empty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: storage.appQueueURL.path))
        let rows = try Data(contentsOf: storage.metricsURL).split(separator: 10)
        let metrics = try rows.map { try JSONDecoder().decode(ConnectQueueMetricsSample.self, from: $0) }
        XCTAssertEqual(metrics.map(\.appToWalletDepth), [1, 0])
        XCTAssertEqual(metrics.map(\.walletToAppDepth), [0, 0])
        XCTAssertEqual(metrics.map(\.state), [.throttled, .throttled])
        XCTAssertEqual(metrics.map(\.reason), ["disk_watermark", "disk_watermark"])
    }

    func testRecorderCountsOnlyRetainedCiphertextAfterEvictionAndDrain() throws {
        try requireBlake3()
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let id = Data(repeating: 1, count: 32)
        let recorder = ConnectReplayRecorder(sessionID: id, diagnosticsRoot: root)
        func record(_ sequence: UInt64) throws -> ConnectQueueSnapshot {
            let frame = ConnectFrame(sessionID: id, direction: .appToWallet, sequence: sequence,
                                     kind: .ciphertext(.init(payload: Data(count: Int(sequence)))))
            return try recorder.record(frame: frame, timestampMs: 100 + sequence)
        }
        for index in 1...32 { _ = try record(UInt64(index)) }
        let retained = try record(33)
        XCTAssertEqual(retained.appToWallet,
                       .init(depth: 32, bytes: (2...33).reduce(0, +), oldestSequence: 2, newestSequence: 33,
                             oldestTimestampMs: 102, newestTimestampMs: 133))
        let journal = ConnectQueueJournal(sessionID: id, configuration: .init(rootDirectory: root))
        try journal.popOldest(direction: .appToWallet, count: 32, nowMs: 134)
        let fresh = try record(34)
        XCTAssertEqual(fresh.appToWallet.depth, 1)
        XCTAssertEqual(fresh.appToWallet.bytes, 34)
        XCTAssertEqual(fresh.appToWallet.oldestSequence, 34)
    }

    func testRecordsCiphertextFramesAndUpdatesDiagnostics() throws {
        try requireBlake3()
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)

        let sessionID = Data(repeating: 0x11, count: 32)
        let recorder = ConnectReplayRecorder(sessionID: sessionID,
                                             diagnosticsRoot: tmp,
                                             fileManager: .default)
        let ciphertext = Data([0xAA, 0xBB, 0xCC])
        let frame = ConnectFrame(sessionID: sessionID,
                                 direction: .appToWallet,
                                 sequence: 1,
                                 kind: .ciphertext(.init(payload: ciphertext)))

        let snapshot = try recorder.record(frame: frame, timestampMs: 1_234)
        XCTAssertEqual(snapshot.appToWallet.depth, 1)
        XCTAssertEqual(snapshot.appToWallet.bytes, ciphertext.count)
        XCTAssertEqual(snapshot.appToWallet.oldestSequence, 1)
        XCTAssertEqual(snapshot.state, .healthy)

        let journal = ConnectQueueJournal(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tmp),
                                          fileManager: .default)
        let records = try journal.records(direction: .appToWallet, nowMs: 2_000)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.ciphertext, ciphertext)

        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: tmp),
                                                    fileManager: .default)
        let metricsURL = tmp.appendingPathComponent("metrics.ndjson")
        try diagnostics.exportQueueMetrics(to: metricsURL)
        let lines = try String(contentsOf: metricsURL, encoding: .utf8).split(separator: "\n")
        XCTAssertEqual(lines.count, 1)
        let sampleData = Data(lines[0].utf8)
        let sample = try JSONDecoder().decode(ConnectQueueMetricsSample.self, from: sampleData)
        XCTAssertEqual(sample.appToWalletDepth, 1)
        XCTAssertEqual(sample.walletToAppDepth, 0)
        XCTAssertEqual(sample.state, .healthy)
    }

    func testControlFramesDoNotChangeDepth() throws {
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)

        let sessionID = Data(repeating: 0x22, count: 32)
        let recorder = ConnectReplayRecorder(sessionID: sessionID,
                                             diagnosticsRoot: tmp,
                                             fileManager: .default)
        let control = ConnectControl.close(ConnectClose(role: .app, code: 1000, reason: nil, retryable: false))
        let frame = ConnectFrame(sessionID: sessionID,
                                 direction: .walletToApp,
                                 sequence: 5,
                                 kind: .control(control))

        let snapshot = try recorder.record(frame: frame, timestampMs: 2_000)
        XCTAssertEqual(snapshot.appToWallet.depth, 0)
        XCTAssertEqual(snapshot.walletToApp.depth, 0)
        XCTAssertEqual(snapshot.state, .healthy)

        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: tmp),
                                                    fileManager: .default)
        let metricsURL = tmp.appendingPathComponent("metrics-control.ndjson")
        try diagnostics.exportQueueMetrics(to: metricsURL)
        let lines = try String(contentsOf: metricsURL, encoding: .utf8).split(separator: "\n")
        XCTAssertEqual(lines.count, 1)
        let sampleData = Data(lines[0].utf8)
        let sample = try JSONDecoder().decode(ConnectQueueMetricsSample.self, from: sampleData)
        XCTAssertEqual(sample.appToWalletDepth, 0)
        XCTAssertEqual(sample.walletToAppDepth, 0)
        XCTAssertEqual(sample.state, .healthy)
    }

    private func requireBlake3() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.blake3Hash(data: Data()) != nil,
            "NoritoBridge blake3 hashing unavailable"
        )
    }
}
