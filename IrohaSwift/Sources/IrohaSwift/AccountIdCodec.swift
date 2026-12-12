import Foundation

/// The one owner of the account-id wire form and of every read out of an account id.
///
/// Today a Norito `AccountId` is the embedded `AccountController`: tag 0 with the compact public
/// key (its `Algorithm` wire tag, then the key bytes), or tag 1 with the multisig policy.
/// `specs/account_id_commitment.md` replaces it with the 50-byte commitment; that change lands
/// here and in `AccountAddress`'s canonical bytes, not at the call sites. Transaction, query,
/// Torii, Musubi and KAGEMUSHA codecs call this type instead of the `AccountAddress` controller
/// codec.
///
/// A signed transaction or query names its signer in an `AuthorityWitness`, which `binds` checks
/// against the authority; nothing reads a signing key out of an account id.
///
/// TODO: `TransactionFeePaymentValidation.requireCanonicalAccountController` still reads the
/// controller enum by hand and moves here at the cutover. Routing it through `decode` now would
/// change which payloads it refuses, because `decode` also asks the native validator.
enum AccountIdCodec {
    /// The Norito `AccountId` payload of `account` in `layout`.
    static func encode(_ account: AccountAddress, layout: NoritoWireLayout = .compact) throws -> Data {
        try account.noritoAccountControllerPayload(layout: layout)
    }

    /// The account a Norito `AccountId` payload in `layout` names. Refuses trailing bytes, an
    /// unknown controller and any encoding that does not re-encode to the same bytes.
    static func decode(_ payload: Data, layout: NoritoWireLayout = .compact) throws -> AccountAddress {
        try AccountAddress.fromCanonicalCompactAccountPayload(payload, layout: layout)
    }

    /// Whether `payload` is exactly one canonical Norito `AccountId` in `layout`.
    static func isCanonical(_ payload: Data, layout: NoritoWireLayout = .compact) -> Bool {
        AccountAddress.isCanonicalCompactNoritoAccountControllerPayload(payload, layout: layout)
    }

    /// The signing algorithm and public key of a single-key account; `nil` for a multisig account.
    static func singleKey(of account: AccountAddress) -> AccountAddress.ControllerInfo? {
        account.singleControllerInfo()
    }

    /// The Norito `AccountId` payload of the account `witness` builds (`AccountId::new`,
    /// `specs/account_id_commitment.md` section 5.1). The witness keys are not admitted here:
    /// the result is only compared with an account id.
    static func encode(witness: AuthorityWitness, layout: NoritoWireLayout = .compact) -> Data {
        func taggedKey(_ algorithm: SigningAlgorithm, _ publicKey: Data) -> Data {
            var bytes = Data([algorithm.noritoDiscriminant])
            bytes.append(publicKey)
            return NoritoLayoutCodec.encodeConstVec(bytes, layout: layout)
        }
        var writer = NoritoLayoutWriter(layout: layout)
        switch witness {
        case let .single(algorithm, publicKey):
            writer.writeEnumTag(0)
            writer.writeField(taggedKey(algorithm, publicKey))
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
                memberWriter.writeField(taggedKey(member.algorithm, member.publicKey))
                var weightWriter = NoritoLayoutWriter(layout: layout)
                weightWriter.writeUInt16LE(member.weight)
                memberWriter.writeField(weightWriter.data)
                membersWriter.writeField(memberWriter.data)
            }
            policy.writeField(membersWriter.data)
            writer.writeEnumTag(1)
            writer.writeField(policy.data)
        }
        return writer.data
    }

    /// Whether `witness` builds the account whose Norito `AccountId` payload in `layout` is
    /// `authorityPayload`: the binding check of section 5.3, which decodes no key.
    static func binds(_ witness: AuthorityWitness, authorityPayload: Data, layout: NoritoWireLayout = .compact) -> Bool {
        encode(witness: witness, layout: layout) == authorityPayload
    }

    /// Whether `witness` builds `account`.
    static func binds(_ witness: AuthorityWitness, account: AccountAddress) -> Bool {
        guard let payload = try? encode(account, layout: .compact) else { return false }
        return binds(witness, authorityPayload: payload, layout: .compact)
    }
}
