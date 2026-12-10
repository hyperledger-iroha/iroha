import Foundation

// Account ID commitments (specs/account_id_commitment.md): every account ID is the fixed
// 50 bytes `header · curve_id · BLAKE2b-384(preimage)` with personalization `iroha:acct:id:v1`.
//
// TODO(account-id cutover): nothing in the SDK uses these types yet. `AccountAddress` still
// encodes the embedded-controller layout; the coordinated cutover (native bridge ABI 34) moves
// account IDs to `AccountIdBytes`, folds this file's I105 codec into the single SDK codec and
// adopts the section 2.3 text rules (resource bound, numeric sentinel readings).

/// The class an account ID header names (spec section 2.2).
public enum AccountIdClass: UInt8, Sendable, CaseIterable {
    /// One signing key; the curve byte names its algorithm.
    case singleKey = 0
    /// A multisig policy; the curve byte is zero.
    case multisig = 1
    /// A keyless protocol identity that can never authorize a signed object.
    case protocolAccount = 2

    /// The only valid header byte of this class.
    public var header: UInt8 { (rawValue << 3) | (AccountIdCommitment.normVersion << 1) }
}

/// Rejection of account ID bytes or text (spec sections 2.3 and 2.4).
public enum AccountIdCommitmentError: Error, Equatable, Sendable {
    case invalidLength
    case unexpectedExtensionFlag
    case unknownAddressClass(UInt8)
    case invalidHeaderVersion(UInt8)
    case invalidNormVersion(UInt8)
    case invalidCurveByte(UInt8)
    case invalidHexAddress
    case checksumMismatch
    case unexpectedNetworkPrefix(expected: UInt16, found: UInt16)
    case missingI105Sentinel
    case i105TooShort
    case invalidI105Char(String)
    case unsupportedAddressFormat

    /// The stable `ERR_*` code.
    public var code: String {
        switch self {
        case .invalidLength: return "ERR_INVALID_LENGTH"
        case .unexpectedExtensionFlag: return "ERR_UNEXPECTED_EXTENSION_FLAG"
        case .unknownAddressClass: return "ERR_UNKNOWN_ADDRESS_CLASS"
        case .invalidHeaderVersion: return "ERR_INVALID_HEADER_VERSION"
        case .invalidNormVersion: return "ERR_INVALID_NORM_VERSION"
        case .invalidCurveByte: return "ERR_INVALID_CURVE_BYTE"
        case .invalidHexAddress: return "ERR_INVALID_HEX_ADDRESS"
        case .checksumMismatch: return "ERR_CHECKSUM_MISMATCH"
        case .unexpectedNetworkPrefix: return "ERR_UNEXPECTED_NETWORK_PREFIX"
        case .missingI105Sentinel: return "ERR_MISSING_I105_SENTINEL"
        case .i105TooShort: return "ERR_I105_TOO_SHORT"
        case .invalidI105Char: return "ERR_INVALID_I105_CHAR"
        case .unsupportedAddressFormat: return "ERR_UNSUPPORTED_ADDRESS_FORMAT"
        }
    }
}

/// Why a controller cannot be committed to: the framing and policy-shape rules only, since
/// the commitment hashes key bytes without decoding them.
public enum AccountIdCommitmentInputError: Error, Equatable, Sendable {
    case unknownAlgorithm(String)
    case keyTooLong
    case unsupportedPolicyVersion(UInt8)
    case memberCount
    case zeroWeight
    case zeroThreshold
    case thresholdAboveTotalWeight
    case nonCanonicalMemberOrder
}

/// One multisig member as the account commitment hashes it.
public struct AccountIdCommitmentMember: Equatable, Hashable, Sendable {
    /// Canonical algorithm name, for example `ed25519` or `ml-dsa`.
    public let algorithm: String
    /// Key payload without its algorithm tag (the algorithm's canonical public-key bytes).
    public let publicKey: Data
    /// Voting weight.
    public let weight: UInt16

    public init(algorithm: String, publicKey: Data, weight: UInt16) {
        self.algorithm = algorithm
        self.publicKey = Data(publicKey)
        self.weight = weight
    }
}

/// The account commitment function and its preimages (spec section 3).
///
/// The digest is unkeyed BLAKE2b with a 48-byte output, a zero salt and the personalization
/// `iroha:acct:id:v1`. Account curve identifiers are not `PublicKey` wire tags (section 3.2).
public enum AccountIdCommitment {
    /// Length of every account ID.
    public static let idLength = 50
    /// Length of the commitment digest.
    public static let digestLength = 48
    /// Version of the multisig policy payload.
    public static let multisigPolicyVersion: UInt8 = 1
    /// The BLAKE2b personalization (16 ASCII bytes).
    public static let personalization = Data("iroha:acct:id:v1".utf8)

    static let normVersion: UInt8 = 2

    // Spec section 3.2, by canonical algorithm name. Never the `PublicKey` wire tag.
    private static let curveIds: [(String, UInt8)] = [
        ("ed25519", 0x01),
        ("ml-dsa", 0x02),
        ("bls_normal", 0x03),
        ("secp256k1", 0x04),
        ("bls_small", 0x05),
        ("gost3410-2012-256-paramset-a", 0x0A),
        ("gost3410-2012-256-paramset-b", 0x0B),
        ("gost3410-2012-256-paramset-c", 0x0C),
        ("gost3410-2012-512-paramset-a", 0x0D),
        ("gost3410-2012-512-paramset-b", 0x0E),
        ("sm2", 0x0F),
        ("ml-dsa-87", 0x10),
        ("aigis-sig2-sm3", 0x11),
    ]

    /// The account curve identifier of a canonical algorithm name, else `nil`.
    public static func curveId(forAlgorithm algorithm: String) -> UInt8? {
        curveIds.first { $0.0 == algorithm }?.1
    }

    /// The canonical algorithm name of an assigned account curve identifier, else `nil`.
    public static func algorithm(forCurveId curveId: UInt8) -> String? {
        curveIds.first { $0.1 == curveId }?.0
    }

    /// The 48-byte commitment digest of `preimage` (section 3.1).
    public static func digest(_ preimage: Data) -> Data {
        Blake2b.hash384(preimage, personal: personalization)
    }

    /// The preimage of a single-key ID: the header `0x04`, then the single-key controller
    /// payload with the account curve identifier. The key bytes are hashed, not decoded.
    public static func singleKeyPreimage(algorithm: String, publicKey: Data) throws -> Data {
        guard let curve = curveId(forAlgorithm: algorithm) else {
            throw AccountIdCommitmentInputError.unknownAlgorithm(algorithm)
        }
        let key = [UInt8](publicKey)
        guard key.count <= 0xFFFF else { throw AccountIdCommitmentInputError.keyTooLong }
        var out: [UInt8] = [AccountIdClass.singleKey.header]
        if key.count <= 0xFF {
            out += [0x00, curve, UInt8(key.count)]
        } else {
            out += [0x02, curve] + u16(key.count)
        }
        return Data(out + key)
    }

    /// The preimage of a multisig ID: the header `0x0C`, then the multisig controller payload
    /// over `members` in the order given.
    ///
    /// The policy must pass the shape rules of `MultisigPolicy::validate_canonical_members`:
    /// version 1, 1 to 65,535 members strictly increasing in `canonicalMembers` order (so no key
    /// repeats), non-zero weights and a non-zero threshold that does not exceed the total
    /// weight. Members out of canonical order are refused, so no ID is ever computed over a
    /// non-canonical member list.
    public static func multisigPreimage(
        version: UInt8,
        threshold: UInt16,
        members: [AccountIdCommitmentMember]
    ) throws -> Data {
        guard version == multisigPolicyVersion else {
            throw AccountIdCommitmentInputError.unsupportedPolicyVersion(version)
        }
        guard (1...0xFFFF).contains(members.count) else { throw AccountIdCommitmentInputError.memberCount }
        var totalWeight = 0
        for (index, member) in members.enumerated() {
            guard curveId(forAlgorithm: member.algorithm) != nil else {
                throw AccountIdCommitmentInputError.unknownAlgorithm(member.algorithm)
            }
            guard member.publicKey.count <= 0xFFFF else { throw AccountIdCommitmentInputError.keyTooLong }
            guard member.weight != 0 else { throw AccountIdCommitmentInputError.zeroWeight }
            if index > 0, compareMembers(members[index - 1], member) >= 0 {
                throw AccountIdCommitmentInputError.nonCanonicalMemberOrder
            }
            totalWeight += Int(member.weight)
        }
        guard threshold != 0 else { throw AccountIdCommitmentInputError.zeroThreshold }
        guard Int(threshold) <= totalWeight else { throw AccountIdCommitmentInputError.thresholdAboveTotalWeight }

        var out: [UInt8] = [AccountIdClass.multisig.header, 0x01, version]
        out += u16(Int(threshold)) + u16(members.count)
        for member in members {
            let key = [UInt8](member.publicKey)
            out.append(curveId(forAlgorithm: member.algorithm)!)
            out += u16(Int(member.weight)) + u16(key.count) + key
        }
        return Data(out)
    }

    /// The preimage of a protocol ID: the header `0x14`, the framed `domain`, the field count
    /// and the framed `fields`, where a frame is `len:u64 BE · bytes`.
    ///
    /// `domain` must be one of the versioned constants of the data model's protocol-domain
    /// registry (`iroha_data_model::account::protocol_domains`).
    public static func protocolPreimage(domain: Data, fields: [Data]) -> Data {
        var out: [UInt8] = [AccountIdClass.protocolAccount.header]
        out += frame([UInt8](domain)) + u64(UInt64(fields.count))
        for field in fields { out += frame([UInt8](field)) }
        return Data(out)
    }

    /// `members` in `MultisigPolicy` canonical order: ascending by the algorithm's canonical
    /// name in ASCII bytes (a name sorts before any longer name it prefixes), then by key
    /// bytes. `PublicKey` wire-tag order differs and must not be used.
    public static func canonicalMembers(_ members: [AccountIdCommitmentMember]) -> [AccountIdCommitmentMember] {
        members.sorted { compareMembers($0, $1) < 0 }
    }

    static func compareMembers(_ left: AccountIdCommitmentMember, _ right: AccountIdCommitmentMember) -> Int {
        let byName = compareBytes([UInt8](left.algorithm.utf8), [UInt8](right.algorithm.utf8))
        return byName != 0 ? byName : compareBytes([UInt8](left.publicKey), [UInt8](right.publicKey))
    }

    static func compareBytes(_ left: [UInt8], _ right: [UInt8]) -> Int {
        for (l, r) in zip(left, right) where l != r {
            return Int(l) - Int(r)
        }
        return left.count - right.count
    }

    private static func u16(_ value: Int) -> [UInt8] {
        [UInt8((value >> 8) & 0xFF), UInt8(value & 0xFF)]
    }

    private static func u64(_ value: UInt64) -> [UInt8] {
        (0..<8).reversed().map { UInt8((value >> (UInt64($0) * 8)) & 0xFF) }
    }

    private static func frame(_ bytes: [UInt8]) -> [UInt8] {
        u64(UInt64(bytes.count)) + bytes
    }
}

/// The 50 bytes of an account ID (spec section 2.2), accepted by the section 2.3 parser.
///
/// Ordering is the lexicographic order of the bytes, so single-key IDs sort before multisig
/// IDs, which sort before protocol IDs.
public struct AccountIdBytes: Hashable, Comparable, Sendable, CustomStringConvertible {
    private let storage: [UInt8]

    private init(storage: [UInt8]) {
        self.storage = storage
    }

    /// The ID bytes.
    public var bytes: Data { Data(storage) }

    /// The class named by the header.
    public var accountClass: AccountIdClass { AccountIdClass(rawValue: (storage[0] >> 3) & 0b11)! }

    /// The clear curve byte of a single-key ID; `nil` for other classes.
    public var curveId: UInt8? { accountClass == .singleKey ? storage[1] : nil }

    /// The canonical algorithm name of a single-key ID's curve byte; `nil` for other classes
    /// and for a curve byte no algorithm has (such an ID parses, section 2.3).
    public var singleKeyAlgorithm: String? { curveId.flatMap(AccountIdCommitment.algorithm(forCurveId:)) }

    /// The commitment digest, the last 48 bytes.
    public var digest: Data { Data(storage[2...]) }

    /// The canonical hex form: `0x` and 100 lowercase hex digits.
    public var canonicalHex: String {
        "0x" + storage.map { String(format: "%02x", $0) }.joined()
    }

    public var description: String { "AccountIdBytes(\(canonicalHex))" }

    public static func < (lhs: AccountIdBytes, rhs: AccountIdBytes) -> Bool {
        AccountIdCommitment.compareBytes(lhs.storage, rhs.storage) < 0
    }

    /// The ID of the single key `publicKey` of the canonical `algorithm` name.
    public static func singleKey(algorithm: String, publicKey: Data) throws -> AccountIdBytes {
        let preimage = try AccountIdCommitment.singleKeyPreimage(algorithm: algorithm, publicKey: publicKey)
        return assemble(.singleKey, curve: AccountIdCommitment.curveId(forAlgorithm: algorithm)!, preimage: preimage)
    }

    /// The ID of a multisig policy; `members` must be in canonical order.
    public static func multisig(
        version: UInt8,
        threshold: UInt16,
        members: [AccountIdCommitmentMember]
    ) throws -> AccountIdBytes {
        let preimage = try AccountIdCommitment.multisigPreimage(
            version: version,
            threshold: threshold,
            members: members
        )
        return assemble(.multisig, curve: 0, preimage: preimage)
    }

    /// The protocol ID derived from a registry `domain` and its `fields`.
    public static func protocolAccount(domain: Data, fields: [Data]) -> AccountIdBytes {
        assemble(.protocolAccount, curve: 0, preimage: AccountIdCommitment.protocolPreimage(domain: domain, fields: fields))
    }

    /// Parses exactly one ID (section 2.3). Checks, in order: empty input; the header's
    /// extension bit, class, version and normalization version; the length; the curve byte.
    /// Nothing else is read: any non-zero curve byte of a single-key ID parses.
    public static func parse(_ bytes: Data) throws -> AccountIdBytes {
        let input = [UInt8](bytes)
        guard let header = input.first else { throw AccountIdCommitmentError.invalidLength }
        let accountClass = try headerClass(header)
        guard input.count == AccountIdCommitment.idLength else { throw AccountIdCommitmentError.invalidLength }
        let curve = input[1]
        if (accountClass == .singleKey) == (curve == 0) {
            throw AccountIdCommitmentError.invalidCurveByte(curve)
        }
        return AccountIdBytes(storage: input)
    }

    /// Parses the canonical hex form (`0x` and lowercase hex), then the bytes. Only a form of
    /// exactly 100 digits is decoded; any other digit count gives the parser's error for that
    /// many bytes: empty input, then the header byte, then the length.
    public static func fromCanonicalHex(_ text: String) throws -> AccountIdBytes {
        guard text.hasPrefix("0x") else { throw AccountIdCommitmentError.invalidHexAddress }
        let digits = Array(text.utf8.dropFirst(2))
        guard digits.count % 2 == 0, digits.allSatisfy({ hexValue($0) != nil }) else {
            throw AccountIdCommitmentError.invalidHexAddress
        }
        if digits.count != 2 * AccountIdCommitment.idLength {
            guard digits.count >= 2 else { throw AccountIdCommitmentError.invalidLength }
            _ = try headerClass(hexValue(digits[0])! << 4 | hexValue(digits[1])!)
            throw AccountIdCommitmentError.invalidLength
        }
        let bytes = stride(from: 0, to: digits.count, by: 2).map { hexValue(digits[$0])! << 4 | hexValue(digits[$0 + 1])! }
        return try parse(Data(bytes))
    }

    /// The I105 literal for `chainDiscriminant` (section 2.4): the sentinel, the base-105 digits
    /// of the ID bytes and the Bech32m checksum over hrp `snx`. Single-key and multisig literals
    /// have 59 digits, protocol literals 60.
    public func toI105(chainDiscriminant: UInt16) -> String {
        let digits = Self.base105Digits(storage) + Self.checksum(storage)
        return Self.sentinel(for: chainDiscriminant) + digits.map { Self.symbols[$0] }.joined()
    }

    /// Parses an I105 literal, then the bytes (section 2.3), and requires the literal to be the
    /// canonical spelling of the ID. Sentinels are read as the SDK's `AccountAddress` reads
    /// them (`sora`, `test`, `dev`, `n<decimal>`). With `expectedDiscriminant`, a literal of
    /// another chain is refused with `ERR_UNEXPECTED_NETWORK_PREFIX`.
    public static func fromI105(_ literal: String, expectedDiscriminant: UInt16? = nil) throws -> AccountIdBytes {
        guard let (discriminant, payload) = splitSentinel(literal) else {
            throw AccountIdCommitmentError.missingI105Sentinel
        }
        if let expectedDiscriminant, expectedDiscriminant != discriminant {
            throw AccountIdCommitmentError.unexpectedNetworkPrefix(expected: expectedDiscriminant, found: discriminant)
        }
        let digits = try payload.map { symbol -> Int in
            guard let digit = symbolIndex[String(symbol)] else {
                throw AccountIdCommitmentError.invalidI105Char(String(symbol))
            }
            return digit
        }
        guard digits.count > checksumLength else { throw AccountIdCommitmentError.i105TooShort }
        let data = bytesOfBase105(Array(digits.dropLast(checksumLength)))
        guard checksum(data) == Array(digits.suffix(checksumLength)) else {
            throw AccountIdCommitmentError.checksumMismatch
        }
        let id = try parse(Data(data))
        guard id.toI105(chainDiscriminant: discriminant) == literal else {
            throw AccountIdCommitmentError.unsupportedAddressFormat
        }
        return id
    }

    private static func assemble(_ accountClass: AccountIdClass, curve: UInt8, preimage: Data) -> AccountIdBytes {
        AccountIdBytes(storage: [accountClass.header, curve] + [UInt8](AccountIdCommitment.digest(preimage)))
    }

    // Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
    private static func headerClass(_ header: UInt8) throws -> AccountIdClass {
        guard header & 1 == 0 else { throw AccountIdCommitmentError.unexpectedExtensionFlag }
        let classBits = (header >> 3) & 0b11
        guard let accountClass = AccountIdClass(rawValue: classBits) else {
            throw AccountIdCommitmentError.unknownAddressClass(classBits)
        }
        let version = header >> 5
        guard version == 0 else { throw AccountIdCommitmentError.invalidHeaderVersion(version) }
        let normVersion = (header >> 1) & 0b11
        guard normVersion == AccountIdCommitment.normVersion else {
            throw AccountIdCommitmentError.invalidNormVersion(normVersion)
        }
        return accountClass
    }

    private static func hexValue(_ digit: UInt8) -> UInt8? {
        switch digit {
        case UInt8(ascii: "0")...UInt8(ascii: "9"): return digit - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"): return digit - UInt8(ascii: "a") + 10
        default: return nil
        }
    }

    // MARK: I105 (section 2.4)

    private static let checksumLength = 6
    private static let symbols: [String] =
        Array("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz").map(String.init)
        + Array("ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ").map(String.init)
    private static let symbolIndex: [String: Int] =
        Dictionary(uniqueKeysWithValues: symbols.enumerated().map { ($0.element, $0.offset) })
    private static let namedSentinels: [(String, UInt16)] = [("sora", 0x02F1), ("test", 0x0171), ("dev", 0x0000)]

    private static func sentinel(for discriminant: UInt16) -> String {
        namedSentinels.first { $0.1 == discriminant }?.0 ?? "n\(discriminant)"
    }

    private static func splitSentinel(_ literal: String) -> (UInt16, Substring)? {
        for (name, discriminant) in namedSentinels where literal.hasPrefix(name) {
            return (discriminant, literal.dropFirst(name.count))
        }
        guard literal.hasPrefix("n") else { return nil }
        let tail = literal.dropFirst()
        let digits = tail.prefix { $0.isASCII && $0.isNumber }
        guard !digits.isEmpty, let discriminant = UInt16(digits) else { return nil }
        return (discriminant, tail.dropFirst(digits.count))
    }

    private static func base105Digits(_ bytes: [UInt8]) -> [Int] {
        let zeros = bytes.prefix { $0 == 0 }.count
        var number = Array(bytes[zeros...])
        var reversed: [Int] = []
        while !number.isEmpty {
            var remainder = 0
            var quotient: [UInt8] = []
            for byte in number {
                let accumulator = remainder * 256 + Int(byte)
                let digit = accumulator / symbols.count
                remainder = accumulator % symbols.count
                if !quotient.isEmpty || digit != 0 { quotient.append(UInt8(digit)) }
            }
            reversed.append(remainder)
            number = quotient
        }
        return Array(repeating: 0, count: zeros) + reversed.reversed()
    }

    private static func bytesOfBase105(_ digits: [Int]) -> [UInt8] {
        let zeros = digits.prefix { $0 == 0 }.count
        var number = Array(digits[zeros...])
        var reversed: [UInt8] = []
        while !number.isEmpty {
            var remainder = 0
            var quotient: [Int] = []
            for digit in number {
                let accumulator = remainder * symbols.count + digit
                let next = accumulator / 256
                remainder = accumulator % 256
                if !quotient.isEmpty || next != 0 { quotient.append(next) }
            }
            reversed.append(UInt8(remainder))
            number = quotient
        }
        return Array(repeating: 0, count: zeros) + reversed.reversed()
    }

    // Bech32m over hrp `snx` and the bytes regrouped into five-bit values.
    private static func checksum(_ bytes: [UInt8]) -> [Int] {
        var values: [UInt32] = [3, 3, 3, 0, 19, 14, 24]
        var accumulator: UInt32 = 0
        var bits = 0
        for byte in bytes {
            accumulator = (accumulator << 8) | UInt32(byte)
            bits += 8
            while bits >= 5 {
                bits -= 5
                values.append((accumulator >> UInt32(bits)) & 31)
            }
            accumulator &= (1 << UInt32(bits)) - 1
        }
        if bits > 0 { values.append((accumulator << UInt32(5 - bits)) & 31) }
        values += Array(repeating: 0, count: checksumLength)
        let generators: [UInt32] = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3]
        var residue: UInt32 = 1
        for value in values {
            let top = residue >> 25
            residue = ((residue & 0x1FF_FFFF) << 5) ^ value
            for (index, generator) in generators.enumerated() where (top >> UInt32(index)) & 1 == 1 {
                residue ^= generator
            }
        }
        residue ^= 0x2BC8_30A3
        return (0..<checksumLength).map { Int((residue >> UInt32(5 * (checksumLength - 1 - $0))) & 31) }
    }
}
