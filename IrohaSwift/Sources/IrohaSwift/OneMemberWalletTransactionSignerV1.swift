import Foundation

/// The current CBSI retail wallet is exactly one Ed25519 member of weight1,
/// version1 and threshold1. Other multisig policies need their own complete
/// signing orchestration and are refused by this single-key convenience API.
struct OneMemberWalletTransactionSignerV1 {
    private let publicKey: Data
    private init(publicKey: Data) { self.publicKey = publicKey }

    var signerPublicKey: Data { Data(publicKey) }

    static func validatedMember(address: AccountAddress) throws -> Self? {
        guard let policy = try address.multisigPolicyInfo() else { return nil }
        guard policy.version == 1, policy.threshold == 1, policy.totalWeight == 1,
              policy.members.count == 1 else { throw OneMemberWalletTransactionErrorV1.unsupportedController }
        let member = policy.members[0]
        guard member.algorithm == "ed25519", member.weight == 1,
              member.publicKeyHex.hasPrefix("0x"),
              let publicKey = Data(hexString: String(member.publicKeyHex.dropFirst(2))), publicKey.count == 32 else {
            throw OneMemberWalletTransactionErrorV1.unsupportedController
        }
        return Self(publicKey: publicKey)
    }

    static func fromCompactAuthority(_ bytes: Data) throws -> Self? {
        try validatedMember(address: AccountAddress.fromCanonicalCompactAccountPayload(bytes))
    }

    static func authorized(authority: String, signingKey: SigningKey) throws -> Self? {
        // Mandatory ABI34 Native parser authenticates controller bytes/points.
        guard let wallet = try validatedMember(address: AccountAddress.fromI105(authority)) else { return nil }
        guard signingKey.algorithm == .ed25519,
              try signingKey.publicKey() == wallet.publicKey else { throw OneMemberWalletTransactionErrorV1.signerMismatch }
        return wallet
    }

    /// Rust PublicKey transparently serializes ConstVec([algorithm] + key),
    /// SignatureOf transparently serializes Signature's ConstVec bytes, and
    /// MultisigSignatures contains one Vec<MultisigSignature> field. Reuse the
    /// maintained SDK's compact Norito option/vector/field encoders throughout.
    /// This is the SAME payload signature as SignedTransaction.signature.
    static func encodeOptionalBundle(_ wallet: Self?, primarySignature: Data) throws -> Data {
        guard let wallet else { return try CompactNorito.encodeOption(Optional<Data>.none, encode: { $0 }) }
        guard primarySignature.count == 64 else { throw OneMemberWalletTransactionErrorV1.invalidSignature }
        var key = Data([SigningAlgorithm.ed25519.noritoDiscriminant]); key.append(wallet.publicKey)
        var entry = CompactNoritoWriter()
        entry.writeField(CompactNorito.encodeConstVec(key))
        entry.writeField(CompactNorito.encodeConstVec(primarySignature))
        var bundle = CompactNoritoWriter()
        bundle.writeField(try CompactNorito.encodeVec([entry.data], encode: { $0 }))
        return try CompactNorito.encodeOption(bundle.data, encode: { $0 })
    }
}

enum OneMemberWalletTransactionErrorV1: Error, Equatable {
    case unsupportedController, signerMismatch, invalidSignature
}
