import Foundation

/// The controller a signed transaction, signed query or sealed commitment carries next to its
/// authority (`specs/account_id_commitment.md` section 5.2; Rust `account/witness.rs`). It is
/// outside the signed payload and the transaction hash, and it must build the authority.
public enum AuthorityWitness: Equatable, Sendable {
    /// A single key: its algorithm and the key bytes without an algorithm tag.
    case single(algorithm: SigningAlgorithm, publicKey: Data)
    /// A multisig policy, members in the order the witness carries them.
    case multisig(version: UInt8, threshold: UInt16, members: [Member])

    /// One multisig member: algorithm, key bytes and weight.
    public struct Member: Equatable, Sendable {
        public let algorithm: SigningAlgorithm
        public let publicKey: Data
        public let weight: UInt16

        public init(algorithm: SigningAlgorithm, publicKey: Data, weight: UInt16) {
            self.algorithm = algorithm
            self.publicKey = publicKey
            self.weight = weight
        }
    }

    /// Carry exactly the policy from a registration or a verified multisig spec response.
    public init(policy: MusubiSignerPolicyV1) {
        self = .multisig(version: policy.version, threshold: policy.threshold, members: policy.members.map {
            Member(algorithm: $0.algorithm, publicKey: Data($0.publicKeyPayload), weight: $0.weight)
        })
    }

    /// The fee quote carries the transaction witness beside the payload, in the
    /// AccountController JSON form. HTTP authentication has its own credentials.
    func feeQuoteJSON(binding account: AccountAddress) throws -> ToriiJSONValue {
        guard AccountIdCodec.binds(self, account: account) else {
            throw ToriiClientError.invalidPayload("authority_witness must bind unsignedPayload.authority.")
        }
        switch self {
        case let .single(algorithm, publicKey):
            try AccountAddress.admitPublicKey(publicKey, algorithm: algorithm.wireName)
            let text = CanonicalNorito.publicKeyMultihash(algorithm: algorithm, payload: publicKey)
            return .object(["kind": .string("Single"), "payload": .string(text)])
        case let .multisig(_, threshold, members):
            let policy = try MusubiSignerPolicyV1(threshold: threshold, members: members.map { member in
                let text = CanonicalNorito.publicKeyMultihash(algorithm: member.algorithm, payload: member.publicKey)
                return try MusubiSignerPolicyMemberV1(publicKey: text, weight: member.weight)
            })
            try policy.requireStoredSize()
            for member in members {
                try AccountAddress.admitPublicKey(member.publicKey, algorithm: member.algorithm.wireName)
            }
            let json = try JSONDecoder().decode(ToriiJSONValue.self, from: JSONEncoder().encode(policy))
            return .object(["kind": .string("Multisig"), "payload": json])
        }
    }

    private static let singleTag: UInt32 = 0
    private static let multisigTag: UInt32 = 1

    /// The Norito form: the variant's tag (`Single` 0, `Multisig` 1), then each field
    /// length-framed; an algorithm is its wire tag as an enum discriminant and a key a `Vec<u8>`.
    /// An Ed25519 single-key witness is 50 bytes in the compact layout.
    func encode(layout: NoritoWireLayout = .compact) -> Data {
        var writer = NoritoLayoutWriter(layout: layout)
        switch self {
        case let .single(algorithm, publicKey):
            writer.writeEnumTag(Self.singleTag)
            writer.writeField(Self.encodeAlgorithm(algorithm, layout: layout))
            writer.writeField(NoritoLayoutCodec.encodeBytesVec(publicKey, layout: layout))
        case let .multisig(version, threshold, members):
            var policy = NoritoLayoutWriter(layout: layout)
            policy.writeField(Data([version]))
            var thresholdWriter = NoritoLayoutWriter(layout: layout)
            thresholdWriter.writeUInt16LE(threshold)
            policy.writeField(thresholdWriter.data)
            var membersWriter = NoritoLayoutWriter(layout: layout)
            membersWriter.writeCount(UInt64(members.count))
            for member in members {
                var memberWriter = NoritoLayoutWriter(layout: layout)
                memberWriter.writeField(Self.encodeAlgorithm(member.algorithm, layout: layout))
                memberWriter.writeField(NoritoLayoutCodec.encodeBytesVec(member.publicKey, layout: layout))
                var weightWriter = NoritoLayoutWriter(layout: layout)
                weightWriter.writeUInt16LE(member.weight)
                memberWriter.writeField(weightWriter.data)
                membersWriter.writeField(memberWriter.data)
            }
            policy.writeField(membersWriter.data)
            writer.writeEnumTag(Self.multisigTag)
            writer.writeField(policy.data)
        }
        return writer.data
    }

    /// Strictly decodes exactly one witness in `layout`. The decoder checks framing and the
    /// algorithm wire tag and validates no key, as Rust does; `AccountIdCodec.binds` admits a
    /// witness by comparing the account id it commits to.
    static func decode(_ data: Data, layout: NoritoWireLayout = .compact) throws -> AuthorityWitness {
        var reader = CanonicalNoritoReader(data: Data(data))
        let witness: AuthorityWitness
        switch try reader.readEnumTag(layout: layout) {
        case singleTag:
            let algorithm = try decodeAlgorithm(try reader.readField(layout: layout), layout: layout)
            let publicKey = try decodeBytesVec(try reader.readField(layout: layout), layout: layout)
            witness = .single(algorithm: algorithm, publicKey: publicKey)
        case multisigTag:
            var policy = CanonicalNoritoReader(data: try reader.readField(layout: layout))
            let version = try policy.readField(layout: layout)
            guard version.count == 1 else {
                throw CanonicalNoritoDecodingError.invalidField("authority witness policy version")
            }
            var thresholdReader = CanonicalNoritoReader(data: try policy.readField(layout: layout))
            let threshold = try thresholdReader.readUInt16LE()
            try thresholdReader.requireFinished()
            var membersReader = CanonicalNoritoReader(data: try policy.readField(layout: layout))
            try policy.requireFinished()
            let count = try membersReader.readCount(layout: layout)
            // Every member takes at least its length prefix: bound the count before reading.
            guard count <= UInt64(membersReader.remaining()) else {
                throw CanonicalNoritoDecodingError.truncatedPayload
            }
            var members: [Member] = []
            for _ in 0..<count {
                var member = CanonicalNoritoReader(data: try membersReader.readField(layout: layout))
                let algorithm = try decodeAlgorithm(try member.readField(layout: layout), layout: layout)
                let publicKey = try decodeBytesVec(try member.readField(layout: layout), layout: layout)
                var weightReader = CanonicalNoritoReader(data: try member.readField(layout: layout))
                let weight = try weightReader.readUInt16LE()
                try weightReader.requireFinished()
                try member.requireFinished()
                members.append(Member(algorithm: algorithm, publicKey: publicKey, weight: weight))
            }
            try membersReader.requireFinished()
            witness = .multisig(version: version[version.startIndex], threshold: threshold, members: members)
        case let tag:
            throw CanonicalNoritoDecodingError.invalidField("unknown authority witness variant \(tag)")
        }
        try reader.requireFinished()
        return witness
    }

    private static func encodeAlgorithm(_ algorithm: SigningAlgorithm, layout: NoritoWireLayout) -> Data {
        var writer = NoritoLayoutWriter(layout: layout)
        writer.writeEnumTag(UInt32(algorithm.noritoDiscriminant))
        return writer.data
    }

    private static func decodeAlgorithm(_ field: Data, layout: NoritoWireLayout) throws -> SigningAlgorithm {
        var reader = CanonicalNoritoReader(data: field)
        let tag = try reader.readEnumTag(layout: layout)
        try reader.requireFinished()
        guard tag <= UInt32(UInt8.max), let algorithm = SigningAlgorithm(noritoDiscriminant: UInt8(tag)) else {
            throw CanonicalNoritoDecodingError.invalidField("unknown algorithm wire tag \(tag) in authority witness")
        }
        return algorithm
    }

    private static func decodeBytesVec(_ field: Data, layout: NoritoWireLayout) throws -> Data {
        var reader = CanonicalNoritoReader(data: field)
        let bytes = try reader.readBytesVec(layout: layout)
        try reader.requireFinished()
        return bytes
    }
}
