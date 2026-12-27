namespace Hyperledger.Iroha;

/// <summary>
/// Account ID refusals. The ID parser reports <see cref="InvalidLength"/>,
/// <see cref="UnexpectedExtensionFlag"/>, <see cref="UnknownAddressClass"/>,
/// <see cref="InvalidHeaderVersion"/>, <see cref="InvalidNormVersion"/> and
/// <see cref="InvalidCurveByte"/> (<c>specs/account_id_commitment.md</c> section 2.3); the text
/// decoders add the I105 and hex codes (section 2.4); key admission and the commitment preimages
/// add <see cref="UnknownCurve"/>, <see cref="InvalidPublicKey"/> and
/// <see cref="InvalidMultisigPolicy"/>.
/// </summary>
public enum AccountAddressErrorCode
{
    ChecksumMismatch,
    InvalidI105Char,
    InvalidLength,
    InvalidNormVersion,
    InvalidPublicKey,
    InvalidHeaderVersion,
    I105TooShort,
    MissingI105Sentinel,
    UnexpectedNetworkPrefix,
    UnknownAddressClass,
    UnknownCurve,
    UnsupportedAddressFormat,
    InvalidMultisigPolicy,
    NativeBridgeUnavailable,
    DecodeResourceLimit,
    UnexpectedExtensionFlag,
    InvalidCurveByte,
    InvalidHexAddress,
}
