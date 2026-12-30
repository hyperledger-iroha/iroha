import Foundation
import CryptoKit

/// Queue health state recorded by Connect SDKs.
public enum ConnectQueueState: String, Codable, Sendable {
    case healthy
    case throttled
    case quarantined
    case disabled
}

/// Snapshot of queue statistics for a single direction.
public struct ConnectQueueDirectionStats: Codable, Equatable, Sendable {
    public var depth: Int
    public var bytes: Int
    public var oldestSequence: UInt64?
    public var newestSequence: UInt64?
    public var oldestTimestampMs: UInt64?
    public var newestTimestampMs: UInt64?

    public init(depth: Int = 0,
                bytes: Int = 0,
                oldestSequence: UInt64? = nil,
                newestSequence: UInt64? = nil,
                oldestTimestampMs: UInt64? = nil,
                newestTimestampMs: UInt64? = nil) {
        self.depth = depth
        self.bytes = bytes
        self.oldestSequence = oldestSequence
        self.newestSequence = newestSequence
        self.oldestTimestampMs = oldestTimestampMs
        self.newestTimestampMs = newestTimestampMs
    }

    enum CodingKeys: String, CodingKey {
        case depth
        case bytes
        case oldestSequence = "oldest_sequence"
        case newestSequence = "newest_sequence"
        case oldestTimestampMs = "oldest_timestamp_ms"
        case newestTimestampMs = "newest_timestamp_ms"
    }

    public static let empty = ConnectQueueDirectionStats()

    /// Queue inspection requires every field, including nulls for empty directions.
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(depth, forKey: .depth)
        try fields.encode(bytes, forKey: .bytes)
        try fields.encode(oldestSequence, forKey: .oldestSequence)
        try fields.encode(newestSequence, forKey: .newestSequence)
        try fields.encode(oldestTimestampMs, forKey: .oldestTimestampMs)
        try fields.encode(newestTimestampMs, forKey: .newestTimestampMs)
    }
}

/// Snapshot written to disk for CLI/ops tooling.
public struct ConnectQueueSnapshot: Codable, Equatable, Sendable {
    public static let schemaVersion = 1

    public var schemaVersion: Int
    public var sessionIDBase64: String
    public var state: ConnectQueueState
    public var reason: String?
    public var warningWatermark: Double
    public var dropWatermark: Double
    public var lastUpdatedMs: UInt64
    public var appToWallet: ConnectQueueDirectionStats
    public var walletToApp: ConnectQueueDirectionStats

    public init(schemaVersion: Int = ConnectQueueSnapshot.schemaVersion,
                sessionIDBase64: String,
                state: ConnectQueueState,
                reason: String? = nil,
                warningWatermark: Double,
                dropWatermark: Double,
                lastUpdatedMs: UInt64,
                appToWallet: ConnectQueueDirectionStats = .empty,
                walletToApp: ConnectQueueDirectionStats = .empty) {
        self.schemaVersion = schemaVersion
        self.sessionIDBase64 = sessionIDBase64
        self.state = state
        self.reason = reason
        self.warningWatermark = warningWatermark
        self.dropWatermark = dropWatermark
        self.lastUpdatedMs = lastUpdatedMs
        self.appToWallet = appToWallet
        self.walletToApp = walletToApp
    }

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case sessionIDBase64 = "session_id_base64"
        case state
        case reason
        case warningWatermark = "warning_watermark"
        case dropWatermark = "drop_watermark"
        case lastUpdatedMs = "last_updated_ms"
        case appToWallet = "app_to_wallet"
        case walletToApp = "wallet_to_app"
    }

    /// The inspection schema requires an explicit null when there is no reason.
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(schemaVersion, forKey: .schemaVersion)
        try fields.encode(sessionIDBase64, forKey: .sessionIDBase64)
        try fields.encode(state, forKey: .state)
        try fields.encode(reason, forKey: .reason)
        try fields.encode(warningWatermark, forKey: .warningWatermark)
        try fields.encode(dropWatermark, forKey: .dropWatermark)
        try fields.encode(lastUpdatedMs, forKey: .lastUpdatedMs)
        try fields.encode(appToWallet, forKey: .appToWallet)
        try fields.encode(walletToApp, forKey: .walletToApp)
    }
}

/// NDJSON telemetry sample appended by SDKs.
public struct ConnectQueueMetricsSample: Codable, Equatable, Sendable {
    public var timestampMs: UInt64
    public var state: ConnectQueueState
    public var appToWalletDepth: Int
    public var walletToAppDepth: Int
    public var reason: String?

    public init(timestampMs: UInt64,
                state: ConnectQueueState,
                appToWalletDepth: Int,
                walletToAppDepth: Int,
                reason: String? = nil) {
        self.timestampMs = timestampMs
        self.state = state
        self.appToWalletDepth = appToWalletDepth
        self.walletToAppDepth = walletToAppDepth
        self.reason = reason
    }

    enum CodingKeys: String, CodingKey {
        case timestampMs = "timestamp_ms"
        case state
        case appToWalletDepth = "app_to_wallet_depth"
        case walletToAppDepth = "wallet_to_app_depth"
        case reason
    }

    /// Preserve the required reason field in each NDJSON row.
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(timestampMs, forKey: .timestampMs)
        try fields.encode(state, forKey: .state)
        try fields.encode(appToWalletDepth, forKey: .appToWalletDepth)
        try fields.encode(walletToAppDepth, forKey: .walletToAppDepth)
        try fields.encode(reason, forKey: .reason)
    }
}

/// Evidence manifest accompanying copied journal files.
public struct ConnectQueueEvidenceManifest: Codable, Equatable, Sendable {
    public var schemaVersion: Int
    public var sessionIDBase64: String
    public var createdAtMs: UInt64
    public var snapshot: ConnectQueueSnapshot
    public var files: ConnectQueueEvidenceFiles

    public init(schemaVersion: Int = ConnectQueueSnapshot.schemaVersion,
                sessionIDBase64: String,
                createdAtMs: UInt64,
                snapshot: ConnectQueueSnapshot,
                files: ConnectQueueEvidenceFiles) {
        self.schemaVersion = schemaVersion
        self.sessionIDBase64 = sessionIDBase64
        self.createdAtMs = createdAtMs
        self.snapshot = snapshot
        self.files = files
    }

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case sessionIDBase64 = "session_id_base64"
        case createdAtMs = "created_at_ms"
        case snapshot
        case files
    }
}

public struct ConnectQueueEvidenceFiles: Codable, Equatable, Sendable {
    public var appQueueFilename: String?
    public var walletQueueFilename: String?
    public var metricsFilename: String?

    public init(appQueueFilename: String? = nil,
                walletQueueFilename: String? = nil,
                metricsFilename: String? = nil) {
        self.appQueueFilename = appQueueFilename
        self.walletQueueFilename = walletQueueFilename
        self.metricsFilename = metricsFilename
    }

    enum CodingKeys: String, CodingKey {
        case appQueueFilename = "app_queue_filename"
        case walletQueueFilename = "wallet_queue_filename"
        case metricsFilename = "metrics_filename"
    }
}

/// Lightweight file-backed storage used by both diagnostics and trackers.
struct ConnectQueueStorage {
    // Key by session so handles using aliases for the same directory coordinate.
    // The fixed pool bounds memory even when applications use many sessions.
    private static let locks = (0..<32).map { _ in NSRecursiveLock() }

    let sessionIDBase64: String
    private let sessionDirectoryName: String
    let configuration: ConnectSessionDiagnostics.Configuration
    let fileManager: FileManager

    init(sessionID: Data,
         configuration: ConnectSessionDiagnostics.Configuration,
         fileManager: FileManager) {
        self.sessionIDBase64 = sessionID.base64URLEncodedString()
        self.sessionDirectoryName = ConnectQueueStorage.directoryComponent(for: sessionID)
        self.configuration = configuration
        self.fileManager = fileManager
    }

    var sessionDirectory: URL {
        configuration.rootDirectory.appendingPathComponent(sessionDirectoryComponent(), isDirectory: true)
    }

    var stateURL: URL { sessionDirectory.appendingPathComponent("state.json", isDirectory: false) }
    var metricsURL: URL { sessionDirectory.appendingPathComponent("metrics.ndjson", isDirectory: false) }
    var appQueueURL: URL { sessionDirectory.appendingPathComponent("app_to_wallet.queue", isDirectory: false) }
    var walletQueueURL: URL { sessionDirectory.appendingPathComponent("wallet_to_app.queue", isDirectory: false) }

    func withSessionLock<T>(_ work: () throws -> T) rethrows -> T {
        let index = UInt(bitPattern: sessionDirectoryName.hashValue) % UInt(Self.locks.count)
        let lock = Self.locks[Int(index)]
        lock.lock()
        defer { lock.unlock() }
        return try work()
    }

    func ensureSessionDirectory() throws {
        if !fileManager.fileExists(atPath: sessionDirectory.path) {
            try fileManager.createDirectory(at: sessionDirectory, withIntermediateDirectories: true)
        }
    }

    func loadSnapshot() throws -> ConnectQueueSnapshot? {
        guard fileManager.fileExists(atPath: stateURL.path) else { return nil }
        let data = try Data(contentsOf: stateURL)
        let snapshot = try JSONDecoder().decode(ConnectQueueSnapshot.self, from: data)
        try validate(snapshot)
        return snapshot
    }

    private func validate(_ snapshot: ConnectQueueSnapshot) throws {
        guard snapshot.schemaVersion == ConnectQueueSnapshot.schemaVersion,
              snapshot.sessionIDBase64 == sessionIDBase64 else {
            throw ConnectQueueError.corrupted
        }
    }

    func saveSnapshot(_ snapshot: ConnectQueueSnapshot) throws {
        try validate(snapshot)
        try ensureSessionDirectory()
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .withoutEscapingSlashes]
        let data = try encoder.encode(snapshot)
        try data.write(to: stateURL, options: .atomic)
    }

    func appendMetric(_ sample: ConnectQueueMetricsSample) throws {
        try ensureSessionDirectory()
        var payload = try JSONEncoder().encode(sample)
        payload.append(0x0A)
        if fileManager.fileExists(atPath: metricsURL.path) {
            let handle = try FileHandle(forUpdating: metricsURL)
            defer { try? handle.close() }
            let end = try handle.seekToEnd()
            if end > 0 {
                // A complete final JSON object can lack its terminating newline.
                try handle.seek(toOffset: end - 1)
                if try handle.read(upToCount: 1)?.first != 0x0A {
                    payload.insert(0x0A, at: 0)
                }
            }
            try handle.write(contentsOf: payload)
        } else {
            try payload.write(to: metricsURL, options: .atomic)
        }
    }

    func makeDefaultSnapshot() -> ConnectQueueSnapshot {
        ConnectQueueSnapshot(sessionIDBase64: sessionIDBase64,
                             state: .disabled,
                             reason: nil,
                             warningWatermark: configuration.warningWatermark,
                             dropWatermark: configuration.dropWatermark,
                             lastUpdatedMs: ConnectSessionDiagnostics.timestampNow(),
                             appToWallet: .empty,
                             walletToApp: .empty)
    }

    func sessionDirectoryComponent() -> String {
        sessionDirectoryName
    }
}

private extension ConnectQueueStorage {
    static func directoryComponent(for sessionID: Data) -> String {
        let digest = SHA256.hash(data: sessionID)
        return digest.map { String(format: "%02x", $0) }.joined()
    }
}

/// Exposes read-only diagnostics helpers for Connect sessions.
public final class ConnectSessionDiagnostics {
    // Different sessions can target the same directory. Hold this lock from
    // preflight through manifest publication so only one session claims it.
    private static let bundleLock = NSLock()

    public struct Configuration: Sendable {
        public var rootDirectory: URL
        public var warningWatermark: Double
        public var dropWatermark: Double

        public init(rootDirectory: URL = ConnectSessionDiagnostics.defaultRootDirectory(),
                    warningWatermark: Double = 0.6,
                    dropWatermark: Double = 0.85) {
            self.rootDirectory = rootDirectory
            self.warningWatermark = warningWatermark
            self.dropWatermark = dropWatermark
        }
    }

    private let storage: ConnectQueueStorage

    public init(sessionID: Data,
                configuration: Configuration = Configuration(),
                fileManager: FileManager = .default) {
        self.storage = ConnectQueueStorage(sessionID: sessionID,
                                           configuration: configuration,
                                           fileManager: fileManager)
    }

    /// Returns the latest snapshot on disk or a synthesized default.
    public func snapshot() throws -> ConnectQueueSnapshot {
        try storage.withSessionLock {
            try storage.loadSnapshot() ?? storage.makeDefaultSnapshot()
        }
    }

    /// Export the journals, metrics and manifest. Reuse a directory only when
    /// its existing members belong to this session and can all be refreshed.
    @discardableResult
    public func exportJournalBundle(to targetDirectory: URL) throws -> ConnectQueueEvidenceManifest {
        try storage.withSessionLock {
            Self.bundleLock.lock()
            defer { Self.bundleLock.unlock() }
            return try exportBundleLocked(to: targetDirectory)
        }
    }

    private func exportBundleLocked(to manifestDirectory: URL) throws -> ConnectQueueEvidenceManifest {
        let current = try storage.loadSnapshot() ?? storage.makeDefaultSnapshot()
        try storage.ensureSessionDirectory()
        guard manifestDirectory.resolvingSymlinksInPath().standardizedFileURL.path
                != storage.sessionDirectory.resolvingSymlinksInPath().standardizedFileURL.path else {
            throw CocoaError(.fileWriteFileExists)
        }
        if !storage.fileManager.fileExists(atPath: manifestDirectory.path) {
            try storage.fileManager.createDirectory(at: manifestDirectory, withIntermediateDirectories: true)
        }

        // Preflight every reserved name before replacing any previous evidence.
        guard try !hasRegularFile(at: manifestDirectory.appendingPathComponent("state.json")) else {
            throw CocoaError(.fileWriteFileExists)
        }
        let manifestURL = manifestDirectory.appendingPathComponent("manifest.json", isDirectory: false)
        var previous: ConnectQueueEvidenceFiles?
        if try hasRegularFile(at: manifestURL) {
            let prior = try JSONDecoder().decode(ConnectQueueEvidenceManifest.self,
                                                 from: Data(contentsOf: manifestURL))
            guard prior.schemaVersion == ConnectQueueSnapshot.schemaVersion,
                  prior.sessionIDBase64 == storage.sessionIDBase64,
                  prior.snapshot.schemaVersion == ConnectQueueSnapshot.schemaVersion,
                  prior.snapshot.sessionIDBase64 == storage.sessionIDBase64 else {
                throw CocoaError(.fileWriteFileExists)
            }
            previous = prior.files
        }
        var copies: [(URL, URL)] = []
        func planCopy(_ source: URL, replacing previousName: String?) throws -> String? {
            let target = manifestDirectory.appendingPathComponent(source.lastPathComponent)
            let available = try hasRegularFile(at: source)
            if try hasRegularFile(at: target), !available || previousName != source.lastPathComponent {
                throw CocoaError(.fileWriteFileExists)
            }
            guard available else { return nil }
            copies.append((source, target))
            return source.lastPathComponent
        }
        var files = ConnectQueueEvidenceFiles()
        files.appQueueFilename = try planCopy(storage.appQueueURL, replacing: previous?.appQueueFilename)
        files.walletQueueFilename = try planCopy(storage.walletQueueURL, replacing: previous?.walletQueueFilename)
        files.metricsFilename = try planCopy(storage.metricsURL, replacing: previous?.metricsFilename)
        for (source, target) in copies {
            try writeExport(Data(contentsOf: source, options: .mappedIfSafe), to: target)
        }

        let manifest = ConnectQueueEvidenceManifest(sessionIDBase64: storage.sessionIDBase64,
                                                    createdAtMs: ConnectSessionDiagnostics.timestampNow(),
                                                    snapshot: current,
                                                    files: files)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .withoutEscapingSlashes]
        try writeExport(encoder.encode(manifest), to: manifestURL)
        return manifest
    }

    /// Export the last 1,000 NDJSON samples or an empty file when no samples exist.
    @discardableResult
    public func exportQueueMetrics(to destinationURL: URL) throws -> URL {
        try storage.withSessionLock {
            try storage.ensureSessionDirectory()
            var metrics = Data()
            if storage.fileManager.fileExists(atPath: storage.metricsURL.path) {
                metrics = try Data(contentsOf: storage.metricsURL, options: .mappedIfSafe)
                // Scan backwards, skipping blank lines just as the CLI reader does.
                var remaining = 1_000
                var end = metrics.endIndex
                for index in metrics.indices.reversed() where metrics[index] == 0x0A {
                    let row = metrics[(index + 1)..<end]
                    end = index
                    guard row.contains(where: { $0 > 0x20 }) else { continue }
                    remaining -= 1
                    if remaining == 0 {
                        metrics = metrics[(index + 1)...]
                        break
                    }
                }
            }
            _ = try hasRegularFile(at: destinationURL)
            try writeExport(metrics, to: destinationURL)
            return destinationURL
        }
    }

    /// Reject directories and symbolic links, including links with missing targets.
    private func hasRegularFile(at url: URL) throws -> Bool {
        do {
            let attributes = try storage.fileManager.attributesOfItem(atPath: url.path)
            guard attributes[.type] as? FileAttributeType == .typeRegular else {
                throw CocoaError(.fileWriteFileExists)
            }
            return true
        } catch CocoaError.fileReadNoSuchFile {
            return false
        }
    }

    private func writeExport(_ bytes: Data, to destination: URL) throws {
        let path = destination.resolvingSymlinksInPath().standardizedFileURL.path
        let sources = [storage.appQueueURL, storage.walletQueueURL, storage.metricsURL, storage.stateURL]
        guard !sources.contains(where: { $0.resolvingSymlinksInPath().standardizedFileURL.path == path }) else {
            throw CocoaError(.fileWriteFileExists)
        }
        // Never remove a destination first. It could be a directory or the only
        // surviving copy of a previous export if the write fails.
        try bytes.write(to: destination, options: .atomic)
    }

    /// Default directory for queue diagnostics (Application Support/IrohaConnect/queues).
    public static func defaultRootDirectory(fileManager: FileManager = .default) -> URL {
        if let base = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            return base.appendingPathComponent("IrohaConnect/queues", isDirectory: true)
        }
        // Use a temporary directory in environments without Application Support.
        return URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("IrohaConnect/queues", isDirectory: true)
    }

    public static func timestampNow() -> UInt64 {
        UInt64(Date().timeIntervalSince1970 * 1000)
    }
}

/// Mutating helper used by Connect queue implementations.
public final class ConnectQueueStateTracker {
    private let storage: ConnectQueueStorage

    public init(sessionID: Data,
                configuration: ConnectSessionDiagnostics.Configuration = .init(),
                fileManager: FileManager = .default) {
        self.storage = ConnectQueueStorage(sessionID: sessionID,
                                           configuration: configuration,
                                           fileManager: fileManager)
    }

    /// Serialize snapshot updates across in-process handles for this session.
    /// The session ID and schema version must remain unchanged.
    public func updateSnapshot(_ mutate: (inout ConnectQueueSnapshot) -> Void) throws {
        try storage.withSessionLock {
            var snapshot = try storage.loadSnapshot() ?? storage.makeDefaultSnapshot()
            mutate(&snapshot)
            snapshot.lastUpdatedMs = ConnectSessionDiagnostics.timestampNow()
            try storage.saveSnapshot(snapshot)
        }
    }

    /// Append a metrics sample to `metrics.ndjson`.
    public func recordMetric(_ sample: ConnectQueueMetricsSample) throws {
        try storage.withSessionLock {
            try storage.appendMetric(sample)
        }
    }
}

private extension Data {
    func base64URLEncodedString() -> String {
        let base64 = self.base64EncodedString()
        let urlSafe = base64
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return urlSafe
    }
}
