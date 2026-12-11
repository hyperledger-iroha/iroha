import Foundation

// Account ID commitments (specs/account_id_commitment.md): every account ID is the fixed
// 50 bytes `header · curve_id · BLAKE2b-384(preimage)` with personalization `iroha:acct:id:v1`.
//
// TODO(account-id cutover): nothing in the SDK uses these types yet. `AccountAddress` still
// encodes the embedded-controller layout, with its greedy numeric sentinel and no resource bound;
// the coordinated cutover (native bridge ABI 34) moves account IDs to `AccountIdBytes` and folds
// this file's section 2.4 I105 codec into the single SDK codec.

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
    case decodeResourceLimit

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
        case .decodeResourceLimit: return "ERR_DECODE_RESOURCE_LIMIT"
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
    /// The most symbols (Unicode scalars) an I105 payload, the text after its sentinel, may have
    /// (section 2.4).
    public static let maxI105PayloadSymbols = 16_384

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
        try checkedParse([UInt8](bytes)).get()
    }

    static func checkedParse(_ input: [UInt8]) -> Result<AccountIdBytes, AccountIdCommitmentError> {
        guard let header = input.first else { return .failure(.invalidLength) }
        let accountClass: AccountIdClass
        switch headerClass(header) {
        case .success(let value): accountClass = value
        case .failure(let error): return .failure(error)
        }
        guard input.count == AccountIdCommitment.idLength else { return .failure(.invalidLength) }
        let curve = input[1]
        if (accountClass == .singleKey) == (curve == 0) {
            return .failure(.invalidCurveByte(curve))
        }
        return .success(AccountIdBytes(storage: input))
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
            _ = try headerClass(hexValue(digits[0])! << 4 | hexValue(digits[1])!).get()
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

    /// Parses an I105 literal under the chain sentinel it carries (section 2.4) and returns the
    /// chain discriminant and the ID. A numeric sentinel (`n<decimal>`) is read with each canonical
    /// sentinel of one to five digits. Every reading whose payload is no longer than an ID
    /// literal's (66 symbols) is converted to bytes; of the longer readings only the first that
    /// passes the alphabet and length checks is. Two readings that both give an ID are refused with
    /// `ERR_UNSUPPORTED_ADDRESS_FORMAT`. Symbols are Unicode scalars, not characters.
    ///
    /// Errors: the text errors of section 2.4 (resource bound, alphabet, length, checksum,
    /// sentinel) or the parser's errors for the decoded bytes. For a numeric sentinel, the first
    /// parser error of a converted reading, else the first reading's text error.
    public static func fromI105(_ literal: String) throws -> (discriminant: UInt16, id: AccountIdBytes) {
        try decodeI105(literal, expected: nil).get()
    }

    /// Parses an I105 literal that must carry the sentinel of `expected`. As `fromI105(_:)`,
    /// except that for a numeric sentinel the reading under `expected`, when the literal carries
    /// it, is the one long reading converted, and its text error is reported first. A valid
    /// literal of another chain is refused with `ERR_UNEXPECTED_NETWORK_PREFIX`; the prefix is
    /// compared only after the literal decodes.
    public static func fromI105(_ literal: String, expectedDiscriminant expected: UInt16) throws -> AccountIdBytes {
        let (found, id) = try decodeI105(literal, expected: expected).get()
        guard found == expected else {
            throw AccountIdCommitmentError.unexpectedNetworkPrefix(expected: expected, found: found)
        }
        return id
    }

    private static func assemble(_ accountClass: AccountIdClass, curve: UInt8, preimage: Data) -> AccountIdBytes {
        AccountIdBytes(storage: [accountClass.header, curve] + [UInt8](AccountIdCommitment.digest(preimage)))
    }

    // Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
    private static func headerClass(_ header: UInt8) -> Result<AccountIdClass, AccountIdCommitmentError> {
        guard header & 1 == 0 else { return .failure(.unexpectedExtensionFlag) }
        let classBits = (header >> 3) & 0b11
        guard let accountClass = AccountIdClass(rawValue: classBits) else {
            return .failure(.unknownAddressClass(classBits))
        }
        let version = header >> 5
        guard version == 0 else { return .failure(.invalidHeaderVersion(version)) }
        let normVersion = (header >> 1) & 0b11
        guard normVersion == AccountIdCommitment.normVersion else {
            return .failure(.invalidNormVersion(normVersion))
        }
        return .success(accountClass)
    }

    private static func hexValue(_ digit: UInt8) -> UInt8? {
        switch digit {
        case UInt8(ascii: "0")...UInt8(ascii: "9"): return digit - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"): return digit - UInt8(ascii: "a") + 10
        default: return nil
        }
    }

    // MARK: I105 (section 2.4)

    static let checksumLength = 6
    private static let symbols: [String] =
        Array("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz").map(String.init)
        + Array("ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ").map(String.init)
    private static let symbolIndex: [Unicode.Scalar: Int] =
        Dictionary(uniqueKeysWithValues: symbols.enumerated().map { ($0.element.unicodeScalars.first!, $0.offset) })
    private static let namedSentinels: [(String, UInt16)] = [("sora", 0x02F1), ("test", 0x0171), ("dev", 0x0000)]
    private static let numericSentinelPrefix: Unicode.Scalar = "n"
    static let maxNumericSentinelDigits = 5
    /// The longest payload of an ID literal: 60 digits of a protocol ID and the checksum.
    static let longestIdPayloadSymbols = 60 + checksumLength

    typealias Scalars = Substring.UnicodeScalarView

    /// What one reading of a numeric-sentinel literal gives: its ID, or why none.
    enum NumericReading {
        /// The payload decodes and the parser accepts its bytes.
        case id(AccountIdBytes)
        /// The payload decodes, and the parser refuses its bytes.
        case refused(AccountIdCommitmentError)
        /// The payload does not decode.
        case undecodable(AccountIdCommitmentError)
        /// A payload longer than any ID literal's that was not converted.
        case unread
    }

    private static func sentinel(for discriminant: UInt16) -> String {
        namedSentinels.first { $0.1 == discriminant }?.0 ?? "\(numericSentinelPrefix)\(discriminant)"
    }

    /// The section 2.4 checks that need no base conversion, in order: the resource bound, the
    /// alphabet and the minimum length. Returns the symbol count.
    static func checkPayload(_ payload: Scalars) -> Result<Int, AccountIdCommitmentError> {
        let count = payload.count
        guard count <= AccountIdCommitment.maxI105PayloadSymbols else { return .failure(.decodeResourceLimit) }
        if let symbol = payload.first(where: { symbolIndex[$0] == nil }) {
            return .failure(.invalidI105Char(String(symbol)))
        }
        guard count > checksumLength else { return .failure(.i105TooShort) }
        return .success(count)
    }

    /// Bytes of an I105 payload (digits, then checksum) whose checksum matches. The parser has
    /// not run on them yet.
    static func decodePayload(_ payload: Scalars) -> Result<[UInt8], AccountIdCommitmentError> {
        if case .failure(let error) = checkPayload(payload) { return .failure(error) }
        let digits = payload.map { symbolIndex[$0]! }
        let data = bytesOfBase105(Array(digits.dropLast(checksumLength)))
        guard checksum(data) == Array(digits.suffix(checksumLength)) else { return .failure(.checksumMismatch) }
        return .success(data)
    }

    /// Section 2.4 decoding. For a numeric sentinel, `expected` selects the reading that is
    /// converted and reported first. Sentinels are matched on Unicode scalars, never on
    /// characters, so a combining mark after a sentinel stays in the payload.
    static func decodeI105(
        _ literal: String,
        expected: UInt16?
    ) -> Result<(discriminant: UInt16, id: AccountIdBytes), AccountIdCommitmentError> {
        let scalars = Substring(literal).unicodeScalars
        for (name, discriminant) in namedSentinels where scalars.starts(with: name.unicodeScalars) {
            return decodePayload(scalars.dropFirst(name.unicodeScalars.count))
                .flatMap(checkedParse)
                .map { (discriminant, $0) }
        }
        guard scalars.first == numericSentinelPrefix else { return .failure(.missingI105Sentinel) }
        return decodeNumericI105(scalars.dropFirst(), expected: expected)
    }

    /// A canonical numeric sentinel of `digits` decimal digits at the start of `rest` (the text
    /// after `n`), and the payload after it.
    static func numericSentinel(_ rest: Scalars, digits: Int) -> (discriminant: UInt16, payload: Scalars)? {
        let text = rest.prefix(digits)
        guard text.count == digits, text.allSatisfy({ ("0"..."9").contains($0) }) else { return nil }
        let spelled = String(text.map(Character.init))
        // A leading zero, or a named chain spelled as a number, is not canonical.
        guard let discriminant = UInt16(spelled),
              sentinel(for: discriminant) == "\(numericSentinelPrefix)\(spelled)" else {
            return nil
        }
        return (discriminant, rest.dropFirst(digits))
    }

    /// Reads `rest`, the text after `n`, under each canonical sentinel of one to five digits
    /// (shortest first, so longest payload first) and resolves the readings. The resource bound
    /// is checked on every reading before any conversion. Each payload no longer than an ID
    /// literal's is converted. Of the longer ones only one is: the reading under `expected` when
    /// there is one, otherwise the first that passes the alphabet and length checks.
    static func decodeNumericI105(
        _ rest: Scalars,
        expected: UInt16?
    ) -> Result<(discriminant: UInt16, id: AccountIdBytes), AccountIdCommitmentError> {
        let candidates = (1...maxNumericSentinelDigits).map { numericSentinel(rest, digits: $0) }
        let checks = candidates.map { candidate in candidate.map { checkPayload($0.payload) } }
        for check in checks {
            if case .failure(.decodeResourceLimit)? = check { return .failure(.decodeResourceLimit) }
        }
        func isLong(_ index: Int) -> Bool {
            if case .success(let symbols)? = checks[index] { return symbols > longestIdPayloadSymbols }
            return false
        }
        let preferred = candidates.firstIndex { candidate in
            guard let candidate, let expected else { return false }
            return candidate.discriminant == expected
        }
        let convertedLong = preferred.flatMap { isLong($0) ? $0 : nil } ?? candidates.indices.first(where: isLong)
        let readings: [(discriminant: UInt16, reading: NumericReading)?] = candidates.indices.map { index in
            guard let candidate = candidates[index], let check = checks[index] else { return nil }
            let reading: NumericReading
            if case .failure(let error) = check {
                reading = .undecodable(error)
            } else if isLong(index) && index != convertedLong {
                reading = .unread
            } else {
                switch decodePayload(candidate.payload) {
                case .failure(let error):
                    reading = .undecodable(error)
                case .success(let bytes):
                    switch checkedParse(bytes) {
                    case .success(let id): reading = .id(id)
                    case .failure(let error): reading = .refused(error)
                    }
                }
            }
            return (candidate.discriminant, reading)
        }
        return resolveNumericReadings(readings, expected: expected)
    }

    /// The result of a numeric-sentinel literal's readings, shortest sentinel first: its one ID;
    /// two IDs are ambiguous; otherwise the text error of the reading under `expected`, the first
    /// parser error, the first text error.
    static func resolveNumericReadings(
        _ readings: [(discriminant: UInt16, reading: NumericReading)?],
        expected: UInt16?
    ) -> Result<(discriminant: UInt16, id: AccountIdBytes), AccountIdCommitmentError> {
        let present = readings.compactMap { $0 }
        var decoded: (discriminant: UInt16, id: AccountIdBytes)?
        for entry in present {
            guard case .id(let id) = entry.reading else { continue }
            if decoded != nil { return .failure(.unsupportedAddressFormat) }
            decoded = (entry.discriminant, id)
        }
        if let decoded { return .success(decoded) }
        if let expected,
           let preferred = present.first(where: { $0.discriminant == expected }),
           case .undecodable(let error) = preferred.reading {
            return .failure(error)
        }
        for entry in present {
            if case .refused(let error) = entry.reading { return .failure(error) }
        }
        for entry in present {
            if case .undecodable(let error) = entry.reading { return .failure(error) }
        }
        return .failure(.missingI105Sentinel)
    }

    static func base105Digits(_ bytes: [UInt8]) -> [Int] {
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

    /// Bytes of base-105 `digits`, with one zero byte per leading zero digit. The number is kept
    /// in little-endian 32-bit limbs, as the Rust reference keeps it.
    static func bytesOfBase105(_ digits: [Int]) -> [UInt8] {
        let zeros = digits.prefix { $0 == 0 }.count
        let base = UInt64(symbols.count)
        var limbs: [UInt32] = []
        limbs.reserveCapacity((digits.count - zeros) / 4 + 1)
        for digit in digits[zeros...] {
            var carry = UInt64(digit)
            for index in limbs.indices {
                let value = UInt64(limbs[index]) * base + carry
                limbs[index] = UInt32(truncatingIfNeeded: value)
                carry = value >> 32
            }
            if carry != 0 { limbs.append(UInt32(carry)) }
        }
        var bytes = [UInt8](repeating: 0, count: zeros)
        var leading = true
        for limb in limbs.reversed() {
            for shift in stride(from: 24, through: 0, by: -8) {
                let byte = UInt8(truncatingIfNeeded: limb >> UInt32(shift))
                if leading && byte == 0 { continue }
                leading = false
                bytes.append(byte)
            }
        }
        return bytes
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
