using System.Text;

namespace Hyperledger.Iroha.Address;

/// <summary>
/// The managed envelope check of an account public key on an assigned curve: the canonical
/// length, a non-zero key, the SEC1 prefix of a compressed secp256k1 key and the SM2
/// distinguishing-identifier envelope. Group admission is the native validator's
/// (<see cref="AccountAddressNative.AdmitPublicKey"/>).
/// </summary>
internal static class AccountPublicKeyEnvelope
{
    private const int MlDsa65PublicKeyLength = 1_952;
    private const int MlDsa87PublicKeyLength = 2_592;
    private const int AigisSig2Sm3PublicKeyLength = 1_312;

    internal static void Validate(CurveId curveId, ReadOnlySpan<byte> publicKey)
    {
        var expectedLength = curveId switch
        {
            CurveId.Ed25519 => 32,
            CurveId.Secp256k1 => 33,
            CurveId.BlsNormal => 48,
            CurveId.BlsSmall => 96,
            CurveId.MlDsa => MlDsa65PublicKeyLength,
            CurveId.MlDsa87 => MlDsa87PublicKeyLength,
            CurveId.AigisSig2Sm3 => AigisSig2Sm3PublicKeyLength,
            CurveId.Gost256A or CurveId.Gost256B or CurveId.Gost256C => 64,
            CurveId.Gost512A or CurveId.Gost512B => 128,
            CurveId.Sm2 => 0,
            _ => throw new AccountAddressException(AccountAddressErrorCode.UnknownCurve, "unknown public key curve"),
        };
        if (curveId == CurveId.Sm2)
        {
            if (publicKey.Length < 67)
            {
                throw Invalid("invalid SM2 public key envelope");
            }

            var identityLength = (publicKey[0] << 8) | publicKey[1];
            if (identityLength > ushort.MaxValue / 8 || publicKey.Length != 2 + identityLength + 65
                || publicKey[2 + identityLength] != 4)
            {
                throw Invalid("invalid SM2 public key envelope");
            }

            try
            {
                _ = new UTF8Encoding(false, true).GetCharCount(publicKey.Slice(2, identityLength));
            }
            catch (DecoderFallbackException)
            {
                throw Invalid("invalid SM2 distinguishing identifier");
            }

            return;
        }

        if (publicKey.Length != expectedLength || !publicKey.ContainsAnyExcept((byte)0)
            || curveId == CurveId.Secp256k1 && publicKey[0] is not (2 or 3))
        {
            throw Invalid(curveId switch
            {
                CurveId.Ed25519 => "invalid Ed25519 public key: expected a nonzero 32-byte key",
                CurveId.MlDsa => "invalid ML-DSA public key: expected a nonzero 1952-byte ML-DSA-65 key",
                CurveId.MlDsa87 => "invalid ML-DSA-87 public key: expected a nonzero 2592-byte key",
                _ => $"invalid {AccountIdCommitment.AlgorithmName(curveId)} public key envelope",
            });
        }
    }

    private static AccountAddressException Invalid(string message) =>
        new(AccountAddressErrorCode.InvalidPublicKey, message);
}
