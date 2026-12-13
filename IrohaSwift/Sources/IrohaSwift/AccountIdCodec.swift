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
/// TODO: two validators still read the controller enum by hand and move here at the cutover:
/// `TransactionFeePaymentValidation.requireCanonicalAccountController` and
/// `ToriiCanonicalTransactionDraft.decodeEd25519Authority`. Routing them through `decode` now
/// would change which payloads they refuse, because `decode` also asks the native validator.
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

    /// Read the authority from the signed payload itself, after its domain.
    static func singleSigner(in payload: Data, layout: NoritoWireLayout) throws -> AccountAddress.ControllerInfo {
        var fields = CanonicalNoritoReader(data: payload)
        _ = try fields.readField(layout: layout)
        let account = try decode(fields.readField(layout: layout), layout: layout)
        guard let signer = singleKey(of: account) else {
            throw CanonicalNoritoDecodingError.invalidField("expected a single-key transaction authority")
        }
        return signer
    }

    /// AuthorityWitness::Single uses an Algorithm enum and a raw Vec<u8> key.
    static func singleKeyWitness(_ signer: AccountAddress.ControllerInfo, layout: NoritoWireLayout) -> Data {
        var algorithm = NoritoLayoutWriter(layout: layout)
        algorithm.writeEnumTag(UInt32(signer.algorithm.noritoDiscriminant))
        let key = NoritoLayoutCodec.encodeBytesVec(signer.publicKey, layout: layout)
        return NoritoLayoutCodec.encodeEnum(tag: 0, fields: [algorithm.data, key], layout: layout)
    }

    /// The signing algorithm and public key of a single-key account; `nil` for a multisig account.
    static func singleKey(of account: AccountAddress) -> AccountAddress.ControllerInfo? {
        account.singleControllerInfo()
    }
}
