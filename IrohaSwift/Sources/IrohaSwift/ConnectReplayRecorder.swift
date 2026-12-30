import Foundation

/// Helper that captures Connect frames into the on-disk journal/metrics used for
/// replay fixtures and CLI inspection.
public final class ConnectReplayRecorder {
    private let sessionID: Data
    private let diagnosticsRoot: URL
    private let fileManager: FileManager
    private let journal: ConnectQueueJournal
    private let storage: ConnectQueueStorage

    public init(sessionID: Data,
                diagnosticsRoot: URL = ConnectSessionDiagnostics.defaultRootDirectory(),
                fileManager: FileManager = .default) {
        let journalConfig = ConnectQueueJournal.Configuration(rootDirectory: diagnosticsRoot)
        let diagnosticsConfig = ConnectSessionDiagnostics.Configuration(rootDirectory: diagnosticsRoot)
        self.sessionID = sessionID
        self.diagnosticsRoot = diagnosticsRoot
        self.fileManager = fileManager
        self.journal = ConnectQueueJournal(sessionID: sessionID,
                                           configuration: journalConfig,
                                           fileManager: fileManager)
        self.storage = ConnectQueueStorage(sessionID: sessionID,
                                           configuration: diagnosticsConfig,
                                           fileManager: fileManager)
    }

    /// Record a frame from this session. Report only retained ciphertext bytes
    /// and records, preserving any health state set by the queue tracker.
    @discardableResult
    public func record(frame: ConnectFrame,
                       timestampMs: UInt64 = ConnectSessionDiagnostics.timestampNow()) throws -> ConnectQueueSnapshot {
        guard frame.sessionID == sessionID else {
            throw ConnectSessionError.protocolViolation("The captured frame belongs to a different Connect session.")
        }
        return try storage.withSessionLock {
            let saved = try storage.loadSnapshot()
            var snapshot = saved ?? storage.makeDefaultSnapshot()
            if saved == nil { snapshot.state = .healthy }
            if case .ciphertext(let payload) = frame.kind {
                try journal.append(direction: frame.direction,
                                   sequence: frame.sequence,
                                   ciphertext: payload.payload,
                                   receivedAtMs: timestampMs)
            }

            // Either queue may have been drained since the last capture. Even a
            // control frame can arrive after queued ciphertext has expired.
            snapshot.appToWallet = try stats(direction: .appToWallet, nowMs: timestampMs)
            snapshot.walletToApp = try stats(direction: .walletToApp, nowMs: timestampMs)
            snapshot.lastUpdatedMs = ConnectSessionDiagnostics.timestampNow()
            try storage.saveSnapshot(snapshot)
            try storage.appendMetric(.init(timestampMs: timestampMs,
                                           state: snapshot.state,
                                           appToWalletDepth: snapshot.appToWallet.depth,
                                           walletToAppDepth: snapshot.walletToApp.depth,
                                           reason: snapshot.reason))
            return snapshot
        }
    }

    /// Export the collected snapshot/metrics/queues into an evidence bundle.
    @discardableResult
    public func exportBundle(to targetDirectory: URL) throws -> ConnectQueueEvidenceManifest {
        let diagnostics = ConnectSessionDiagnostics(sessionID: sessionID,
                                                    configuration: .init(rootDirectory: diagnosticsRoot),
                                                    fileManager: fileManager)
        return try diagnostics.exportJournalBundle(to: targetDirectory)
    }

    private func stats(direction: ConnectDirection, nowMs: UInt64) throws -> ConnectQueueDirectionStats {
        let records = try journal.records(direction: direction, nowMs: nowMs)
        return ConnectQueueDirectionStats(depth: records.count,
                                          bytes: records.reduce(0) { $0 + $1.ciphertext.count },
                                          oldestSequence: records.first?.sequence,
                                          newestSequence: records.last?.sequence,
                                          oldestTimestampMs: records.first?.receivedAtMs,
                                          newestTimestampMs: records.last?.receivedAtMs)
    }
}
