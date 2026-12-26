import XCTest
@testable import IrohaSwift

final class ConnectQueueDiagnosticsTests: XCTestCase {
    private func temporaryRoot() throws -> URL {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: root) }
        return root
    }

    func testReadsSharedQueueSnapshotWithoutRoundingSequences() throws {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { root.deleteLastPathComponent() }
        let config = ConnectSessionDiagnostics.Configuration(
            rootDirectory: root.appendingPathComponent("fixtures/sdk/connect_queue_v1", isDirectory: true)
        )
        let diagnostics = ConnectSessionDiagnostics(sessionID: Data([0xfb, 0xff]), configuration: config)
        let snapshot = try diagnostics.snapshot()
        XCTAssertEqual(snapshot.sessionIDBase64, "-_8")
        XCTAssertEqual(snapshot.state, .throttled)
        XCTAssertEqual(snapshot.appToWallet.newestSequence, UInt64.max)
        XCTAssertNil(snapshot.walletToApp.newestSequence)
    }

    func testEmptySnapshotAndMetricEmitEveryKeyRequiredByInspect() throws {
        let sessionID = Data([0xfb, 0xff])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: try temporaryRoot())
        let storage = ConnectQueueStorage(sessionID: sessionID, configuration: config, fileManager: .default)
        let tracker = ConnectQueueStateTracker(sessionID: sessionID, configuration: config)
        try tracker.updateSnapshot { $0.state = .healthy }
        try tracker.recordMetric(.init(timestampMs: 1, state: .healthy, appToWalletDepth: 0, walletToAppDepth: 0))
        let state = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: storage.stateURL))
            as? [String: Any])
        XCTAssertEqual(state["session_id_base64"] as? String, "-_8")
        XCTAssertTrue(state["reason"] is NSNull)
        for direction in ["app_to_wallet", "wallet_to_app"] {
            let stats = try XCTUnwrap(state[direction] as? [String: Any])
            for field in ["oldest_sequence", "newest_sequence", "oldest_timestamp_ms", "newest_timestamp_ms"] {
                XCTAssertTrue(stats[field] is NSNull, "\(direction) missing \(field)")
            }
        }
        let metric = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: storage.metricsURL))
            as? [String: Any])
        XCTAssertTrue(metric["reason"] is NSNull)
    }

    func testSnapshotMustBelongToThisSessionAndSchema() throws {
        let id = Data([1])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: try temporaryRoot())
        let tracker = ConnectQueueStateTracker(sessionID: id, configuration: config)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        try storage.ensureSessionDirectory()
        XCTAssertThrowsError(try tracker.updateSnapshot { $0.sessionIDBase64 = "Ag" })
        XCTAssertThrowsError(try tracker.updateSnapshot { $0.schemaVersion = 2 })
        XCTAssertFalse(FileManager.default.fileExists(atPath: storage.stateURL.path))
        let diagnostics = ConnectSessionDiagnostics(sessionID: id, configuration: config)
        var foreign = storage.makeDefaultSnapshot()
        foreign.sessionIDBase64 = "Ag"
        let original = try JSONEncoder().encode(foreign)
        try original.write(to: storage.stateURL)
        XCTAssertThrowsError(try diagnostics.snapshot())
        XCTAssertThrowsError(try tracker.updateSnapshot { $0.state = .healthy })
        XCTAssertEqual(try Data(contentsOf: storage.stateURL), original)
    }

    func testConcurrentTrackerHandlesRetainUpdatesAndCompleteMetrics() throws {
        let id = Data([3])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: try temporaryRoot())
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let count = 48
        DispatchQueue.concurrentPerform(iterations: count) { i in
            let tracker = ConnectQueueStateTracker(sessionID: id, configuration: config)
            do {
                try tracker.updateSnapshot { $0.appToWallet.depth += 1 }
                try tracker.recordMetric(.init(timestampMs: UInt64(i), state: .healthy,
                                               appToWalletDepth: i, walletToAppDepth: 0))
            } catch {
                XCTFail("Tracker update failed: \(error)")
            }
        }
        XCTAssertEqual(try storage.loadSnapshot()?.appToWallet.depth, count)
        let rows = try Data(contentsOf: storage.metricsURL).split(separator: 10)
        let samples = try rows.map { try JSONDecoder().decode(ConnectQueueMetricsSample.self, from: $0) }
        XCTAssertEqual(samples.map(\.appToWalletDepth).sorted(), Array(0..<count))
    }

    func testAppendMetricAfterFinalRowWithoutNewline() throws {
        let id = Data([7])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: try temporaryRoot())
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let tracker = ConnectQueueStateTracker(sessionID: id, configuration: config)
        let first = ConnectQueueMetricsSample(timestampMs: 1, state: .healthy,
                                              appToWalletDepth: 2, walletToAppDepth: 0)
        var next = first
        next.timestampMs += 1
        try storage.ensureSessionDirectory()
        try JSONEncoder().encode(first).write(to: storage.metricsURL)
        try tracker.recordMetric(next)
        let rows = try Data(contentsOf: storage.metricsURL).split(separator: 10)
        XCTAssertEqual(try rows.map { try JSONDecoder().decode(ConnectQueueMetricsSample.self, from: $0) },
                       [first, next])
    }

    func testBundleReusesOnlyMatchingMembersAndFailsBeforeChangingAnyFile() throws {
        let root = try temporaryRoot()
        let id = Data([8])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let diagnostics = ConnectSessionDiagnostics(sessionID: id, configuration: config)
        try storage.ensureSessionDirectory()
        try Data([1]).write(to: storage.appQueueURL)
        try Data([2]).write(to: storage.walletQueueURL)
        let output = root.appendingPathComponent("export", isDirectory: true)
        try diagnostics.exportJournalBundle(to: output)
        let app = output.appendingPathComponent("app_to_wallet.queue")
        let wallet = output.appendingPathComponent("wallet_to_app.queue")
        let manifest = output.appendingPathComponent("manifest.json")
        try Data([3]).write(to: storage.appQueueURL)
        try diagnostics.exportJournalBundle(to: output)
        XCTAssertEqual(try Data(contentsOf: app), Data([3]))
        let previous = try Data(contentsOf: manifest)

        let foreign = ConnectSessionDiagnostics(sessionID: Data([9]), configuration: config)
        XCTAssertThrowsError(try foreign.exportJournalBundle(to: output))
        try Data([4]).write(to: storage.appQueueURL)
        try FileManager.default.removeItem(at: storage.walletQueueURL)
        XCTAssertThrowsError(try diagnostics.exportJournalBundle(to: output))
        XCTAssertEqual(try Data(contentsOf: manifest), previous)
        XCTAssertEqual(try Data(contentsOf: app), Data([3]))
        XCTAssertEqual(try Data(contentsOf: wallet), Data([2]))
    }

    func testBundleCannotOverwriteReservedFilesOwnedByAnotherWriter() throws {
        let root = try temporaryRoot()
        let id = Data([10])
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let diagnostics = ConnectSessionDiagnostics(sessionID: id, configuration: config)
        try storage.ensureSessionDirectory()
        try Data([1]).write(to: storage.appQueueURL)
        for name in ["state.json", "app_to_wallet.queue", "metrics.ndjson", "manifest.json"] {
            let output = root.appendingPathComponent("export-\(name)", isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            let existing = output.appendingPathComponent(name)
            try Data([2]).write(to: existing)
            XCTAssertThrowsError(try diagnostics.exportJournalBundle(to: output), name)
            XCTAssertEqual(try Data(contentsOf: existing), Data([2]))
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: output.path), [name])
        }
    }

    func testConcurrentBundlesForDifferentSessionsCannotShareADestination() throws {
        final class Results: @unchecked Sendable {
            private let lock = NSLock()
            private(set) var successes = 0

            func recordSuccess() {
                lock.lock()
                successes += 1
                lock.unlock()
            }
        }
        let root = try temporaryRoot()
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let destination = root.appendingPathComponent("bundle", isDirectory: true)
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        let results = Results()
        DispatchQueue.concurrentPerform(iterations: 16) { index in
            let diagnostics = ConnectSessionDiagnostics(sessionID: Data([UInt8(index)]), configuration: config)
            do {
                try diagnostics.exportJournalBundle(to: destination)
                results.recordSuccess()
            } catch CocoaError.fileWriteFileExists {
                // A different session already exported into this directory.
            } catch {
                XCTFail("Unexpected bundle error: \(error)")
            }
        }
        XCTAssertEqual(results.successes, 1)
    }

    func testExportsCannotReplaceSessionFilesOrRemoveDestinationDirectories() throws {
        let id = Data([4])
        let root = try temporaryRoot()
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let diagnostics = ConnectSessionDiagnostics(sessionID: id, configuration: config)
        try storage.ensureSessionDirectory()
        let bytes = Data([1, 2, 3, 4])
        try bytes.write(to: storage.appQueueURL)
        XCTAssertThrowsError(try diagnostics.exportQueueMetrics(to: storage.appQueueURL))
        XCTAssertEqual(try Data(contentsOf: storage.appQueueURL), bytes)
        let alias = root.appendingPathComponent("alias", isDirectory: true)
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: storage.sessionDirectory)
        XCTAssertThrowsError(try diagnostics.exportJournalBundle(to: alias))
        XCTAssertEqual(try Data(contentsOf: storage.appQueueURL), bytes)
        let directory = root.appendingPathComponent("output", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let keep = directory.appendingPathComponent("keep")
        try bytes.write(to: keep)
        XCTAssertThrowsError(try diagnostics.exportQueueMetrics(to: directory))
        XCTAssertEqual(try Data(contentsOf: keep), bytes)
    }

    func testMetricsExportKeepsOnlyMostRecentThousandAndPreservesSource() throws {
        let id = Data([5])
        let root = try temporaryRoot()
        let config = ConnectSessionDiagnostics.Configuration(rootDirectory: root)
        let storage = ConnectQueueStorage(sessionID: id, configuration: config, fileManager: .default)
        let diagnostics = ConnectSessionDiagnostics(sessionID: id, configuration: config)
        try storage.ensureSessionDirectory()
        let rows = try (0...1001).map { index -> Data in
            let sample = ConnectQueueMetricsSample(timestampMs: UInt64(index), state: .healthy,
                                                   appToWalletDepth: 0, walletToAppDepth: 0)
            var row = try JSONEncoder().encode(sample)
            if index == 500 { row.append(contentsOf: "\n \r".utf8) }
            if index < 1001 { row.append(10) }
            return row
        }
        let payload = Data(rows.joined())
        try payload.write(to: storage.metricsURL)
        XCTAssertThrowsError(try diagnostics.exportQueueMetrics(to: storage.metricsURL))
        let destination = root.appendingPathComponent("metrics.ndjson")
        try diagnostics.exportQueueMetrics(to: destination)
        XCTAssertEqual(try Data(contentsOf: destination), Data(rows.suffix(1000).joined()))
        XCTAssertEqual(try Data(contentsOf: storage.metricsURL), payload)
    }

    func testEmptyMetricsExportUnderNewDiagnosticsRoot() throws {
        let root = try temporaryRoot().appendingPathComponent("new", isDirectory: true)
        let destination = root.appendingPathComponent("empty.ndjson")
        let diagnostics = ConnectSessionDiagnostics(sessionID: Data([6]), configuration: .init(rootDirectory: root))
        try diagnostics.exportQueueMetrics(to: destination)
        XCTAssertEqual(try Data(contentsOf: destination), Data())
    }

    func testSnapshotDefaultsWhenMissing() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let sessionID = Data([0x01, 0x02, 0x03, 0x04])
        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: tempDir))
        let snapshot = try diagnostics.snapshot()
        XCTAssertEqual(snapshot.state, .disabled)
        XCTAssertEqual(snapshot.sessionIDBase64, sessionID.base64URLEncodedString())
        XCTAssertEqual(snapshot.appToWallet.depth, 0)
        XCTAssertEqual(snapshot.walletToApp.bytes, 0)
    }

    func testTrackerPersistsSnapshotAndMetrics() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let sessionID = Data([0xaa, 0xbb, 0xcc, 0xdd, 0xee])
        let tracker = ConnectQueueStateTracker(sessionID: sessionID,
                                               configuration: .init(rootDirectory: tempDir))
        try tracker.updateSnapshot { snapshot in
            snapshot.state = .throttled
            snapshot.reason = "disk_watermark"
            snapshot.appToWallet.depth = 5
            snapshot.appToWallet.bytes = 1024
        }
        try tracker.recordMetric(ConnectQueueMetricsSample(timestampMs: 1234,
                                                           state: .throttled,
                                                           appToWalletDepth: 5,
                                                           walletToAppDepth: 0,
                                                           reason: "disk_watermark"))

        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: tempDir))
        let snapshot = try diagnostics.snapshot()
        XCTAssertEqual(snapshot.state, .throttled)
        XCTAssertEqual(snapshot.reason, "disk_watermark")
        XCTAssertEqual(snapshot.appToWallet.depth, 5)
        XCTAssertEqual(snapshot.appToWallet.bytes, 1024)

        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tempDir),
                                          fileManager: .default)
        let metricsURL = storage.metricsURL
        XCTAssertTrue(FileManager.default.fileExists(atPath: metricsURL.path))
        let metricsContents = try String(contentsOf: metricsURL, encoding: .utf8)
        XCTAssertTrue(metricsContents.contains("\"state\":\"throttled\""))
    }

    func testExportJournalBundleCopiesArtifacts() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let sessionID = Data([0xff, 0xee, 0xdd, 0xcc])
        let tracker = ConnectQueueStateTracker(sessionID: sessionID,
                                               configuration: .init(rootDirectory: tempDir))
        try tracker.updateSnapshot { snapshot in
            snapshot.state = .healthy
        }
        let storage = ConnectQueueStorage(sessionID: sessionID,
                                          configuration: .init(rootDirectory: tempDir),
                                          fileManager: .default)
        try FileManager.default.createDirectory(at: storage.sessionDirectory,
                                                withIntermediateDirectories: true)
        let appQueueURL = storage.appQueueURL
        let walletQueueURL = storage.walletQueueURL
        try "app-data".data(using: .utf8)!.write(to: appQueueURL)
        try "wallet-data".data(using: .utf8)!.write(to: walletQueueURL)

        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: tempDir))
        let targetDir = tempDir.appendingPathComponent("export", isDirectory: true)
        let manifest = try diagnostics.exportJournalBundle(to: targetDir)
        XCTAssertEqual(manifest.snapshot.state, .healthy)
        XCTAssertTrue(FileManager.default.fileExists(atPath: targetDir
            .appendingPathComponent("app_to_wallet.queue").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: targetDir
            .appendingPathComponent("wallet_to_app.queue").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: targetDir
            .appendingPathComponent("manifest.json").path))
    }
}

private extension Data {
    func base64URLEncodedString() -> String {
        let base64 = self.base64EncodedString()
        return base64
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }
}
