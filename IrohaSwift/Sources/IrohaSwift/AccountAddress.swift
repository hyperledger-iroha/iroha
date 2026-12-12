import Foundation

public enum AccountAddressError: Error, Equatable {
    case unknownAlgorithm(String)
    /// Known identity whose native operation is unavailable; fields are never parsed from text.
    case unsupportedImplementation(algorithm: String, operation: String)
    /// Decoder resource refusal: an I105 payload over its symbol bound, or a native capacity
    /// refusal, which does not transport its resource owner.
    case decodeResourceLimit
    case invalidHeaderVersion(UInt8)
    case invalidNormVersion(UInt8)
    case invalidLength
    case checksumMismatch
    case invalidHexAddress
    case unexpectedNetworkPrefix(expected: UInt16, found: UInt16)
    case unknownAddressClass(UInt8)
    case unexpectedExtensionFlag
    /// The curve byte does not match the class: zero for a single key, non-zero otherwise.
    case invalidCurveByte(UInt8)
    case invalidPublicKey
    case unknownCurve(UInt8)
    case missingI105Sentinel
    case i105TooShort
    case invalidI105Char(Character)
    case unsupportedAddressFormat
    /// Key admission requires the ABI-34 Rust owner.
    case nativeBridgeUnavailable

    /// Stable Norito error code (`ERR_*`) that mirrors the Rust data model.
    public var code: String {
        switch self {
        case .unknownAlgorithm:
            return "ERR_UNKNOWN_ALGORITHM"
        case .unsupportedImplementation:
            return "ERR_UNSUPPORTED_IMPLEMENTATION"
        case .decodeResourceLimit:
            return "ERR_DECODE_RESOURCE_LIMIT"
        case .invalidHeaderVersion:
            return "ERR_INVALID_HEADER_VERSION"
        case .invalidNormVersion:
            return "ERR_INVALID_NORM_VERSION"
        case .invalidLength:
            return "ERR_INVALID_LENGTH"
        case .checksumMismatch:
            return "ERR_CHECKSUM_MISMATCH"
        case .invalidHexAddress:
            return "ERR_INVALID_HEX_ADDRESS"
        case .unexpectedNetworkPrefix:
            return "ERR_UNEXPECTED_NETWORK_PREFIX"
        case .unknownAddressClass:
            return "ERR_UNKNOWN_ADDRESS_CLASS"
        case .unexpectedExtensionFlag:
            return "ERR_UNEXPECTED_EXTENSION_FLAG"
        case .invalidCurveByte:
            return "ERR_INVALID_CURVE_BYTE"
        case .invalidPublicKey:
            return "ERR_INVALID_PUBLIC_KEY"
        case .unknownCurve:
            return "ERR_UNKNOWN_CURVE"
        case .missingI105Sentinel:
            return "ERR_MISSING_I105_SENTINEL"
        case .i105TooShort:
            return "ERR_I105_TOO_SHORT"
        case .invalidI105Char:
            return "ERR_INVALID_I105_CHAR"
        case .unsupportedAddressFormat:
            return "ERR_UNSUPPORTED_ADDRESS_FORMAT"
        case .nativeBridgeUnavailable:
            return "ERR_NATIVE_BRIDGE_UNAVAILABLE"
        }
    }

    /// The same refusal of the section 2.3 parser or the section 2.4 decoder.
    init(_ error: AccountIdCommitmentError) {
        switch error {
        case .invalidLength: self = .invalidLength
        case .unexpectedExtensionFlag: self = .unexpectedExtensionFlag
        case let .unknownAddressClass(value): self = .unknownAddressClass(value)
        case let .invalidHeaderVersion(value): self = .invalidHeaderVersion(value)
        case let .invalidNormVersion(value): self = .invalidNormVersion(value)
        case let .invalidCurveByte(value): self = .invalidCurveByte(value)
        case .invalidHexAddress: self = .invalidHexAddress
        case .checksumMismatch: self = .checksumMismatch
        case let .unexpectedNetworkPrefix(expected, found):
            self = .unexpectedNetworkPrefix(expected: expected, found: found)
        case .missingI105Sentinel: self = .missingI105Sentinel
        case .i105TooShort: self = .i105TooShort
        // The decoder reports exactly one Unicode scalar.
        case let .invalidI105Char(symbol): self = .invalidI105Char(symbol.first ?? "\u{FFFD}")
        case .unsupportedAddressFormat: self = .unsupportedAddressFormat
        case .decodeResourceLimit: self = .decodeResourceLimit
        }
    }
}

/// Structured representation of i105 outputs used by wallet/explorer UX.
public struct AccountAddressDisplayFormats: Equatable {
    public let i105: String
    public let networkPrefix: UInt16
    public let i105Warning: String
}

public struct AccountAddressNetworkPrefix: Equatable {
    public let sentinel: String
    public let chainDiscriminant: UInt16
    public let profileName: String?
}

/// An account ID: the 50-byte commitment of `specs/account_id_commitment.md` section 2.
///
/// The ID commits to its controller and holds no key or policy. A signer's key or policy comes
/// from what the caller holds or what a signed object carries, and is checked by building its ID
/// (`AccountIdCodec.binds`). The class and, for a single key, the curve byte are the only reads
/// out of an ID. `AccountIdBytes` is the codec: section 2.3 parsing, the canonical hex form and
/// section 2.4 I105 text.
public struct AccountAddress: Hashable, Sendable {
    /// The 50 ID bytes.
    public let idBytes: AccountIdBytes

    /// The account named by `idBytes`.
    public init(idBytes: AccountIdBytes) {
        self.idBytes = idBytes
    }

    /// The class the header names.
    public var accountClass: AccountIdClass { idBytes.accountClass }

    /// The algorithm the clear curve byte of a single-key ID names; `nil` for multisig and
    /// protocol IDs and for a curve byte no algorithm has (such an ID parses, section 2.3).
    public var singleKeyAlgorithm: SigningAlgorithm? {
        idBytes.singleKeyAlgorithm.flatMap { name in
            SigningAlgorithm.allCases.first { $0.wireName == name }
        }
    }

    /// The account of one single key (`AccountId::new`). The native owner admits the key first
    /// (`connect_norito_account_public_key_admit_v1`); an SM2 key is the 65-byte SEC1 point,
    /// committed together with its distinguishing identifier (`distid`, default
    /// `Sm2Keypair.defaultDistid()`).
    public static func fromAccount(publicKey: Data, algorithm: String = SigningAlgorithm.mlDsa.wireName, distid: String? = nil) throws -> AccountAddress {
        let payload = try accountKeyPayload(publicKey: publicKey, algorithm: algorithm, distid: distid)
        try admitPublicKey(payload, algorithm: algorithm)
        return try fromAdmittedKey(payload, algorithm: algorithm)
    }

    /// Admit one account controller key without building an account: the native owner checks
    /// that `algorithm` names an account curve it implements and that `publicKey`, the curve's
    /// canonical payload without an algorithm tag (an SM2 payload carries its distinguishing
    /// identifier), is a valid key of that curve.
    static func admitPublicKey(_ publicKey: Data, algorithm: String) throws {
        guard let curve = AccountIdCommitment.curveId(forAlgorithm: algorithm) else {
            throw AccountAddressError.unknownAlgorithm(algorithm)
        }
        try NoritoNativeBridge.shared.admitAccountPublicKey(curveId: curve, key: publicKey)
    }

    /// The account of a key payload that has already been admitted (`fromAccount`,
    /// `MultisigPolicyBuilder`). The commitment hashes the key bytes without reading them.
    static func fromAdmittedKey(_ payload: Data, algorithm: String) throws -> AccountAddress {
        do {
            return AccountAddress(idBytes: try AccountIdBytes.singleKey(algorithm: algorithm, publicKey: payload))
        } catch AccountIdCommitmentInputError.unknownAlgorithm(let name) {
            throw AccountAddressError.unknownAlgorithm(name)
        } catch {
            throw AccountAddressError.invalidPublicKey
        }
    }

    /// The canonical key payload of `publicKey`: the key itself, or for SM2 the big-endian
    /// identifier length, the identifier and the 65-byte point.
    static func accountKeyPayload(publicKey: Data, algorithm: String, distid: String?) throws -> Data {
        guard AccountIdCommitment.curveId(forAlgorithm: algorithm) != nil else {
            throw AccountAddressError.unknownAlgorithm(algorithm)
        }
        guard !publicKey.isEmpty else { throw AccountAddressError.invalidPublicKey }
        guard algorithm == SigningAlgorithm.sm2.wireName else { return Data(publicKey) }
        guard publicKey.count == Sm2Keypair.publicKeyLength,
              let distidBytes = (distid ?? Sm2Keypair.defaultDistid()).data(using: .utf8),
              distidBytes.count <= Int(UInt16.max) else {
            throw AccountAddressError.invalidPublicKey
        }
        var payload = Data([UInt8(distidBytes.count >> 8), UInt8(distidBytes.count & 0xFF)])
        payload.append(distidBytes)
        payload.append(publicKey)
        return payload
    }

    /// Parses exactly one ID (section 2.3).
    public static func fromCanonicalBytes(_ bytes: Data) throws -> AccountAddress {
        do {
            return AccountAddress(idBytes: try AccountIdBytes.parse(Data(bytes)))
        } catch let error as AccountIdCommitmentError {
            throw AccountAddressError(error)
        }
    }

    /// Parses an I105 literal (section 2.4), which must carry the sentinel of `expectedPrefix`
    /// when one is given. Surrounding whitespace and the hex form are refused.
    public static func fromI105(_ encoded: String, expectedPrefix: UInt16? = nil) throws -> AccountAddress {
        try decodeI105(encoded, expectedPrefix: expectedPrefix).address
    }

    /// The sentinel and chain discriminant of an I105 literal, read by decoding it completely
    /// (section 2.4); a numeric sentinel is resolved over its canonical readings.
    public static func inspectI105NetworkPrefix(_ encoded: String,
                                                expectedPrefix: UInt16? = nil) throws -> AccountAddressNetworkPrefix {
        let discriminant = try decodeI105(encoded, expectedPrefix: expectedPrefix).discriminant
        return AccountAddressNetworkPrefix(
            sentinel: AccountIdBytes.sentinel(for: discriminant),
            chainDiscriminant: discriminant,
            profileName: i105ProfileName(for: discriminant)
        )
    }

    public static func parseEncoded(_ input: String, expectedPrefix: UInt16? = nil) throws -> AccountAddress {
        do {
            return try AccountAddress.fromI105(input, expectedPrefix: expectedPrefix)
        } catch AccountAddressError.missingI105Sentinel {
            throw AccountAddressError.unsupportedAddressFormat
        }
    }

    private static func decodeI105(
        _ encoded: String,
        expectedPrefix: UInt16?
    ) throws -> (discriminant: UInt16, address: AccountAddress) {
        let trimmed = encoded.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw AccountAddressError.invalidLength }
        guard trimmed == encoded else { throw AccountAddressError.unsupportedAddressFormat }
        if trimmed.lowercased().hasPrefix("0x") {
            throw AccountAddressError.unsupportedAddressFormat
        }
        do {
            if let expectedPrefix {
                let id = try AccountIdBytes.fromI105(trimmed, expectedDiscriminant: expectedPrefix)
                return (expectedPrefix, AccountAddress(idBytes: id))
            }
            let decoded = try AccountIdBytes.fromI105(trimmed)
            return (decoded.discriminant, AccountAddress(idBytes: decoded.id))
        } catch let error as AccountIdCommitmentError {
            throw AccountAddressError(error)
        }
    }

    // The ID never fails to render. TODO(account-id cutover, phase 4): drop `throws` from
    // `canonicalBytes`, `canonicalHex`, `toI105` and `displayFormats` with their call sites.

    /// The 50 ID bytes.
    public func canonicalBytes() throws -> Data {
        idBytes.bytes
    }

    /// `0x` and the 100 lowercase hex digits of the ID bytes.
    public func canonicalHex() throws -> String {
        idBytes.canonicalHex
    }

    public func toI105(networkPrefix: UInt16) throws -> String {
        idBytes.toI105(chainDiscriminant: networkPrefix)
    }

    public func toI105(chainDiscriminant: UInt16) throws -> String {
        idBytes.toI105(chainDiscriminant: chainDiscriminant)
    }

    /// Returns canonical I105 output plus the UX warning required by
    /// `specs/sns/address_display_guidelines.md`.
    public func displayFormats(networkPrefix: UInt16 = 753) throws -> AccountAddressDisplayFormats {
        AccountAddressDisplayFormats(
            i105: idBytes.toI105(chainDiscriminant: networkPrefix),
            networkPrefix: networkPrefix,
            i105Warning: AccountAddress.i105WarningMessage
        )
    }

    /// The Norito `AccountId` payload in `layout`: the payload of a `Vec<u8>` holding the 50 ID
    /// bytes (section 2.3), 58 bytes in either minor-0 layout and 51 in the dense one. An
    /// enclosing value adds its own per-value length prefix.
    public func noritoAccountIdPayload(layout: NoritoWireLayout = .compact) -> Data {
        NoritoLayoutCodec.encodeBytesVec(idBytes.bytes, layout: layout)
    }

    static let multisigPersonalisation = Data("iroha-ms-policy".utf8)
    private static let i105WarningMessage =
        "i105 addresses use the canonical I105 alphabet: Base58 plus the 47 half-width katakana from the Iroha poem. " +
        "Render and validate them with the intended chain discriminant."
}

private func i105ProfileName(for discriminant: UInt16) -> String? {
    switch discriminant {
    case 0x02F1:
        return "minamoto"
    case 0x0171:
        return "taira"
    case 0x0000:
        return "dev"
    default:
        return nil
    }
}

// MARK: - Multisig policy CTAP2 encoding

// TODO(account-id cutover, phase 4): the CTAP2 policy encoding and its BLAKE2b digest are
// deleted with Rust's `MultisigPolicy::encode_ctap2` and `digest_blake2b256`
// (`specs/account_id_commitment.md` section 6.10). They depend on the policy, not on the ID.

private func encodeMultisigPolicyCTAP2(
    version: UInt8,
    threshold: UInt16,
    members: [(curve: UInt8, weight: UInt16, publicKey: Data)]
) -> Data {
    var buffer = Data()
    cborAppendLength(into: &buffer, major: 0b101, length: 3)
    cborAppendUnsigned(into: &buffer, value: 0x01)
    cborAppendUnsigned(into: &buffer, value: UInt64(version))
    cborAppendUnsigned(into: &buffer, value: 0x02)
    cborAppendUnsigned(into: &buffer, value: UInt64(threshold))
    cborAppendUnsigned(into: &buffer, value: 0x03)
    cborAppendLength(into: &buffer, major: 0b100, length: members.count)
    for member in members {
        cborAppendLength(into: &buffer, major: 0b101, length: 3)
        cborAppendUnsigned(into: &buffer, value: 0x01)
        cborAppendUnsigned(into: &buffer, value: UInt64(member.curve))
        cborAppendUnsigned(into: &buffer, value: 0x02)
        cborAppendUnsigned(into: &buffer, value: UInt64(member.weight))
        cborAppendUnsigned(into: &buffer, value: 0x03)
        cborAppendBytes(into: &buffer, bytes: member.publicKey)
    }
    return buffer
}

private let blake2bBlockLength = 128

private func blake2bMac256(_ data: Data, personal: Data) -> Data {
    // The canonical policy preimage starts with the 128-byte empty-key MAC block.
    var prefixed = Data(repeating: 0, count: blake2bBlockLength)
    prefixed.append(data)
    return Blake2b.hash256(prefixed, personal: personal)
}

private func cborAppendUnsigned(into buffer: inout Data, value: UInt64) {
    switch value {
    case 0...23:
        buffer.append(UInt8(value))
    case 24...0xFF:
        buffer.append(0x18)
        buffer.append(UInt8(value))
    case 0x100...0xFFFF:
        buffer.append(0x19)
        var be = UInt16(value).bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    case 0x1_0000...0xFFFF_FFFF:
        buffer.append(0x1A)
        var be = UInt32(value).bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    default:
        buffer.append(0x1B)
        var be = value.bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    }
}

private func cborAppendLength(into buffer: inout Data, major: UInt8, length: Int) {
    precondition(major <= 0b111)
    let base = major << 5
    let value = UInt64(length)
    switch value {
    case 0...23:
        buffer.append(base | UInt8(value))
    case 24...0xFF:
        buffer.append(base | 24)
        buffer.append(UInt8(value))
    case 0x100...0xFFFF:
        buffer.append(base | 25)
        var be = UInt16(value).bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    case 0x1_0000...0xFFFF_FFFF:
        buffer.append(base | 26)
        var be = UInt32(value).bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    default:
        buffer.append(base | 27)
        var be = value.bigEndian
        withUnsafeBytes(of: &be) { buffer.append(contentsOf: $0) }
    }
}

private func cborAppendBytes(into buffer: inout Data, bytes: Data) {
    cborAppendLength(into: &buffer, major: 0b010, length: bytes.count)
    buffer.append(bytes)
}

extension AccountAddressError {
    struct BridgePayload {
        let code: String
        let message: String
        let fields: [String: Any]
    }

    static func bridgePayload(from data: Data) -> BridgePayload? {
        guard
            let raw = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let code = raw["code"] as? String
        else {
            return nil
        }
        let message = raw["message"] as? String ?? code
        let fields = raw["fields"] as? [String: Any] ?? [:]
        return BridgePayload(code: code, message: message, fields: fields)
    }

    static func fromBridgePayload(_ payload: BridgePayload) -> AccountAddressError? {
        let fields = payload.fields
        switch payload.code {
        case "ERR_DECODE_RESOURCE_LIMIT":
            return .decodeResourceLimit
        case "ERR_UNSUPPORTED_IMPLEMENTATION":
            if let algorithm = fields["algorithm"] as? String,
               let operation = fields["operation"] as? String {
                return AccountAddressError.unsupportedImplementation(algorithm: algorithm, operation: operation)
            }
        case "ERR_INVALID_HEADER_VERSION":
            if let value = uInt8Field("value", fields: fields) {
                return AccountAddressError.invalidHeaderVersion(value)
            }
        case "ERR_INVALID_NORM_VERSION":
            if let value = uInt8Field("value", fields: fields) {
                return AccountAddressError.invalidNormVersion(value)
            }
        case "ERR_INVALID_LENGTH":
            return AccountAddressError.invalidLength
        case "ERR_CHECKSUM_MISMATCH":
            return AccountAddressError.checksumMismatch
        case "ERR_INVALID_HEX_ADDRESS":
            return AccountAddressError.invalidHexAddress
        case "ERR_UNEXPECTED_NETWORK_PREFIX":
            if let expected = uInt16Field("expected", fields: fields),
               let found = uInt16Field("found", fields: fields) {
                return AccountAddressError.unexpectedNetworkPrefix(expected: expected, found: found)
            }
        case "ERR_UNKNOWN_ADDRESS_CLASS":
            if let value = uInt8Field("value", fields: fields) {
                return AccountAddressError.unknownAddressClass(value)
            }
        case "ERR_UNEXPECTED_EXTENSION_FLAG":
            return AccountAddressError.unexpectedExtensionFlag
        case "ERR_INVALID_CURVE_BYTE":
            if let value = uInt8Field("value", fields: fields) {
                return AccountAddressError.invalidCurveByte(value)
            }
        case "ERR_INVALID_PUBLIC_KEY":
            return AccountAddressError.invalidPublicKey
        case "ERR_UNKNOWN_CURVE":
            if let value = uInt8Field("value", fields: fields) {
                return AccountAddressError.unknownCurve(value)
            }
        case "ERR_MISSING_I105_SENTINEL":
            return AccountAddressError.missingI105Sentinel
        case "ERR_I105_TOO_SHORT":
            return AccountAddressError.i105TooShort
        case "ERR_INVALID_I105_CHAR":
            if let value = fields["char"] as? String, let character = value.first {
                return AccountAddressError.invalidI105Char(character)
            }
        case "ERR_UNSUPPORTED_ADDRESS_FORMAT":
            return AccountAddressError.unsupportedAddressFormat
        default:
            return nil
        }
        return nil
    }

    private static func intField(_ name: String, fields: [String: Any]) -> Int? {
        StrictJSONNumber.int(from: fields[name])
    }

    private static func uInt8Field(_ name: String, fields: [String: Any]) -> UInt8? {
        guard let value = intField(name, fields: fields) else { return nil }
        guard value >= 0, value <= Int(UInt8.max) else { return nil }
        return UInt8(value)
    }

    private static func uInt16Field(_ name: String, fields: [String: Any]) -> UInt16? {
        guard let value = intField(name, fields: fields) else { return nil }
        guard value >= 0, value <= Int(UInt16.max) else { return nil }
        return UInt16(value)
    }
}

// MARK: - Multisig builder

public enum MultisigBuilderError: Error, LocalizedError {
    case thresholdNotSet
    case noMembers
    case memberOverflow(Int)
    case invalidPolicy(String)

    public var errorDescription: String? {
        switch self {
        case .thresholdNotSet:
            return "Multisig threshold must be configured before building a policy."
        case .noMembers:
            return "Multisig policies require at least one member."
        case let .memberOverflow(count):
            return "Multisig member count \(count) exceeds the supported maximum."
        case let .invalidPolicy(reason):
            return "Invalid multisig policy: \(reason)."
        }
    }
}

public struct MultisigMemberDescriptor: Sendable {
    public let algorithm: SigningAlgorithm
    public let weight: UInt16
    public let publicKey: Data

    public init(algorithm: SigningAlgorithm, weight: UInt16, publicKey: Data) {
        self.algorithm = algorithm
        self.weight = weight
        self.publicKey = publicKey
    }

    fileprivate var commitmentMember: AccountIdCommitmentMember {
        AccountIdCommitmentMember(algorithm: algorithm.wireName, publicKey: publicKey, weight: weight)
    }
}

/// A multisig policy with its members in canonical order. The account ID commits to it; the
/// policy itself travels with what the account signs (an authority witness, a carried policy).
public struct MultisigPolicy: Sendable {
    public let version: UInt8
    public let threshold: UInt16
    public let members: [MultisigMemberDescriptor]
    public let ctap2Cbor: Data
    public let digestBlake2b256: Data

    public var ctap2CborHex: String { "0x\(ctap2Cbor.hexUppercased())" }
    public var digestHex: String { "0x\(digestBlake2b256.hexUppercased())" }
}

public final class MultisigPolicyBuilder {
    private static let maximumMembers = 0xFFFF

    private var version: UInt8 = 1
    private var threshold: UInt16?
    private var members: [MultisigMemberDescriptor] = []

    public init() {}

    @discardableResult
    public func setVersion(_ version: UInt8) -> MultisigPolicyBuilder {
        self.version = version
        return self
    }

    @discardableResult
    public func setThreshold(_ threshold: UInt16) -> MultisigPolicyBuilder {
        self.threshold = threshold
        return self
    }

    @discardableResult
    public func addMember(_ descriptor: MultisigMemberDescriptor) -> MultisigPolicyBuilder {
        members.append(descriptor)
        return self
    }

    @discardableResult
    public func addMember(algorithm: SigningAlgorithm,
                          weight: UInt16,
                          publicKey: Data) -> MultisigPolicyBuilder {
        addMember(MultisigMemberDescriptor(algorithm: algorithm,
                                           weight: weight,
                                           publicKey: publicKey))
    }

    public func build() throws -> MultisigPolicy {
        try buildValidated(admittingKeysWith: AccountAddress.admitPublicKey).policy
    }

    /// The multisig account the policy commits to, after the native owner admits every member key.
    public func buildAccountAddress() throws -> AccountAddress {
        try buildValidated(admittingKeysWith: AccountAddress.admitPublicKey).address
    }

    /// Validates the policy shape, admits each member key with `admit` (key payload, canonical
    /// algorithm name) and commits to the policy (`AccountIdBytes.multisig`).
    func buildValidated(
        admittingKeysWith admit: (Data, String) throws -> Void
    ) throws -> (policy: MultisigPolicy, address: AccountAddress) {
        guard let resolvedThreshold = threshold else {
            throw MultisigBuilderError.thresholdNotSet
        }
        guard !members.isEmpty else {
            throw MultisigBuilderError.noMembers
        }
        guard members.count <= Self.maximumMembers else {
            throw MultisigBuilderError.memberOverflow(members.count)
        }
        guard version == AccountIdCommitment.multisigPolicyVersion, resolvedThreshold > 0 else {
            throw MultisigBuilderError.invalidPolicy("version and threshold must be canonical V1")
        }
        let canonicalMembers = members.sorted {
            AccountIdCommitment.compareMembers($0.commitmentMember, $1.commitmentMember) < 0
        }
        var totalWeight: UInt64 = 0
        for (index, descriptor) in canonicalMembers.enumerated() {
            guard descriptor.weight > 0 else { throw MultisigBuilderError.invalidPolicy("zero member weight") }
            if index > 0,
               AccountIdCommitment.compareMembers(
                   canonicalMembers[index - 1].commitmentMember,
                   descriptor.commitmentMember
               ) == 0 {
                throw MultisigBuilderError.invalidPolicy("duplicate member")
            }
            totalWeight += UInt64(descriptor.weight)
            try admit(descriptor.publicKey, descriptor.algorithm.wireName)
        }
        guard UInt64(resolvedThreshold) <= totalWeight else {
            throw MultisigBuilderError.invalidPolicy("threshold exceeds total member weight")
        }
        let id: AccountIdBytes
        do {
            id = try AccountIdBytes.multisig(
                version: version,
                threshold: resolvedThreshold,
                members: canonicalMembers.map(\.commitmentMember)
            )
        } catch {
            throw MultisigBuilderError.invalidPolicy("\(error)")
        }
        let cbor = encodeMultisigPolicyCTAP2(
            version: version,
            threshold: resolvedThreshold,
            members: canonicalMembers.map { member in
                (AccountIdCommitment.curveId(forAlgorithm: member.algorithm.wireName)!, member.weight, member.publicKey)
            }
        )
        let policy = MultisigPolicy(version: version,
                                    threshold: resolvedThreshold,
                                    members: canonicalMembers,
                                    ctap2Cbor: cbor,
                                    digestBlake2b256: blake2bMac256(cbor, personal: AccountAddress.multisigPersonalisation))
        return (policy, AccountAddress(idBytes: id))
    }
}
