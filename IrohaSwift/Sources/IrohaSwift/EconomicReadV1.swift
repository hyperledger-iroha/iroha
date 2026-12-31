import Foundation

/// One signed SORA Parliament economic read: its path and the identities its answer must repeat.
///
/// `checked(_:network:)` accepts the canonical frame of exactly this record, network, subject and
/// account. The balances behind them stay undecoded.
struct EconomicReadV1 {
    static let maximumBytes = 32 * 1024
    static let context = "economic read"
    private static let base = "/v1/gov/economics"
    private static let heightStart = 1 + NetworkId.byteCount

    let path: String
    private let record: String
    /// The zero bytes that this record's alignment puts after the header.
    private let padding: Int
    private let subject: Data

    private init(_ record: String, path: String, ids: [String], padding: Int = 0, account: Data? = nil) {
        self.record = "iroha_data_model::governance::economics::reads::" + record
        self.path = Self.base + path
        self.padding = padding
        var subject = Data()
        for id in ids {
            // Each element of a fixed byte array carries its own length.
            subject.append(64)
            for byte in Self.bytes(id) { subject.append(contentsOf: [1, byte]) }
        }
        if let account {
            precondition(account.count < 0x80, "AccountId payload needs a longer length prefix")
            subject.append(UInt8(account.count))
            subject.append(account)
        }
        self.subject = subject
    }

    static func facility(_ facilityId: String, accountId: String) throws -> Self {
        try requireId(facilityId, "facilityId")
        return Self("FacilityReadV1", path: "/facilities/\(facilityId)", ids: [facilityId], padding: 8,
                    account: try exactToriiAccountIdentityPayload(accountId))
    }

    static func mandate(_ mandateId: String) throws -> Self {
        try requireId(mandateId, "mandateId")
        return Self("MandateReadV1", path: "/mandates/\(mandateId)", ids: [mandateId])
    }

    static func order(_ orderId: String) throws -> Self {
        try requireId(orderId, "orderId")
        return Self("OrderReadV1", path: "/orders/\(orderId)", ids: [orderId])
    }

    static func receipt(_ operationId: String) throws -> Self {
        try requireId(operationId, "operationId")
        return Self("ReceiptReadV1", path: "/receipts/\(operationId)", ids: [operationId])
    }

    static func petition(_ facilityId: String, caseId: String) throws -> Self {
        try requireId(facilityId, "facilityId")
        try requireId(caseId, "caseId")
        return Self("PetitionReadV1", path: "/facilities/\(facilityId)/petitions/\(caseId)",
                    ids: [facilityId, caseId])
    }

    static func participation(_ facilityId: String) throws -> Self {
        try requireId(facilityId, "facilityId")
        return Self("ParticipationReadV1", path: "/facilities/\(facilityId)/participation", ids: [facilityId])
    }

    static func ownParticipation(_ facilityId: String, accountId: String) throws -> Self {
        try requireId(facilityId, "facilityId")
        return Self("OwnParticipationReadV1", path: "/facilities/\(facilityId)/participation/me",
                    ids: [facilityId], account: try exactToriiAccountIdentityPayload(accountId))
    }

    /// Return the frame itself when it answers this read on `network`.
    func checked(_ frame: Data, network: NetworkId) throws -> Data {
        guard let decoded = noritoDecodeFrame(frame, layout: .compact),
              decoded.header.compression == .none,
              decoded.header.schema == noritoSchemaHash(forTypeName: record),
              decoded.paddingLength == padding else {
            throw ToriiClientError.invalidPayload("\(Self.context) is not the canonical frame of \(record)")
        }
        let payload = [UInt8](decoded.payload)
        guard payload.starts(with: [UInt8(NetworkId.byteCount)] + network.bytes) else {
            throw ToriiClientError.invalidPayload("\(Self.context) belongs to another network")
        }
        guard payload.count > Self.heightStart, payload[Self.heightStart] == 8 else {
            throw ToriiClientError.invalidPayload("\(Self.context) has no block height")
        }
        guard payload.dropFirst(Self.heightStart + 9).starts(with: subject) else {
            throw ToriiClientError.invalidPayload("\(Self.context) describes another record")
        }
        return frame
    }

    private static func requireId(_ value: String, _ name: String) throws {
        guard value.utf8.count == 64,
              value.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw ToriiClientError.invalidPayload(
                "\(name) must be exactly 64 lowercase hexadecimal characters")
        }
    }

    /// Decode an identifier that `requireId` accepted.
    private static func bytes(_ id: String) -> [UInt8] {
        let digits = id.utf8.map { $0 < 58 ? $0 - 48 : $0 - 87 }
        return stride(from: 0, to: digits.count, by: 2).map { digits[$0] << 4 | digits[$0 + 1] }
    }
}
