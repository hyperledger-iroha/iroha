import Foundation

/// The one owner of the Norito `AccountId` wire form and of the binding of a signer to an
/// account id.
///
/// A Norito `AccountId` is the payload of a `Vec<u8>` holding the 50 ID bytes
/// (`specs/account_id_commitment.md` section 2.3): the count (an 8-byte little-endian `u64` in
/// either minor-0 layout, a varint in the dense one), then the bytes. Transaction, query, Torii,
/// Musubi and KAGEMUSHA codecs call this type.
///
/// An id holds no key or policy. A signed transaction or query names its signer in an
/// `AuthorityWitness`, and `binds` checks that the witness commits to the authority (section
/// 5.3); any other signer key or policy is checked the same way.
enum AccountIdCodec {
    /// The Norito `AccountId` payload of `account` in `layout`.
    static func encode(_ account: AccountAddress, layout: NoritoWireLayout = .compact) -> Data {
        account.noritoAccountIdPayload(layout: layout)
    }

    /// The account a Norito `AccountId` payload in `layout` names. The counted bytes go to the
    /// section 2.3 parser, so a count other than 50 gets the parser's error for those bytes;
    /// trailing bytes are refused.
    static func decode(_ payload: Data, layout: NoritoWireLayout = .compact) throws -> AccountAddress {
        var reader = CanonicalNoritoReader(data: Data(payload))
        let bytes = try reader.readBytesVec(layout: layout)
        try reader.requireFinished()
        return try AccountAddress.fromCanonicalBytes(bytes)
    }

    /// Whether `payload` is exactly one canonical Norito `AccountId` in `layout`.
    static func isCanonical(_ payload: Data, layout: NoritoWireLayout = .compact) -> Bool {
        (try? decode(payload, layout: layout)) != nil
    }

    /// The id `witness` commits to (`AccountId::new`, `AccountId::new_multisig`, section 3);
    /// `nil` for a policy whose shape the commitment refuses, members out of canonical order
    /// included. The keys are not admitted here: the result is only compared with an account id.
    static func id(of witness: AuthorityWitness) -> AccountIdBytes? {
        switch witness {
        case let .single(algorithm, publicKey):
            return try? AccountIdBytes.singleKey(algorithm: algorithm.wireName, publicKey: publicKey)
        case let .multisig(version, threshold, members):
            return try? AccountIdBytes.multisig(
                version: version,
                threshold: threshold,
                members: members.map {
                    AccountIdCommitmentMember(algorithm: $0.algorithm.wireName, publicKey: $0.publicKey, weight: $0.weight)
                }
            )
        }
    }

    /// Whether `witness` commits to the account whose Norito `AccountId` payload in `layout` is
    /// `authorityPayload`: the binding check of section 5.3, which decodes no key.
    static func binds(_ witness: AuthorityWitness, authorityPayload: Data, layout: NoritoWireLayout = .compact) -> Bool {
        guard let id = id(of: witness) else { return false }
        return NoritoLayoutCodec.encodeBytesVec(id.bytes, layout: layout) == authorityPayload
    }

    /// Whether `witness` commits to `account`.
    static func binds(_ witness: AuthorityWitness, account: AccountAddress) -> Bool {
        id(of: witness) == account.idBytes
    }
}
