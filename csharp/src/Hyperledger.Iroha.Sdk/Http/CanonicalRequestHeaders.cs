using Hyperledger.Iroha.Crypto;

namespace Hyperledger.Iroha.Http;

/// <summary>
/// The canonical request authentication headers. <c>X-Iroha-Public-Key</c> carries the signing
/// key on every signed request (<c>specs/account_id_commitment.md</c> section 6.3): it is not part
/// of the signed message, and Torii checks it against the account instead of deriving a key from
/// the account id.
/// </summary>
public sealed class CanonicalRequestHeaders
{
    /// <summary>The header that carries the signing public key.</summary>
    public const string PublicKeyHeaderName = "X-Iroha-Public-Key";

    /// <summary>
    /// The largest public key the header carries: <c>MAX_PUBLIC_KEY_PAYLOAD_BYTES</c>, an SM2 key
    /// with the longest distinguishing identifier.
    /// </summary>
    public const int MaxPublicKeyBytes = 8_258;

    /// <summary>The base64 length of <see cref="MaxPublicKeyBytes"/>.</summary>
    public const int MaxPublicKeyBase64Length = 11_012;

    public CanonicalRequestHeaders(
        string accountId,
        string signatureBase64,
        long timestampMs,
        string nonce,
        string publicKeyBase64)
    {
        var exactAccountId = CanonicalRequest.RequireExactNonBlank(accountId, nameof(accountId));
        var exactSignatureBase64 = CanonicalRequest.RequireExactNonBlank(signatureBase64, nameof(signatureBase64));
        var exactNonce = CanonicalRequest.RequireExactNonBlank(nonce, nameof(nonce));

        AccountId = CanonicalRequest.RequireCanonicalAccountId(exactAccountId, nameof(accountId));
        accountHeaderValue = CanonicalRequest.CanonicalAccountHeaderValue(AccountId);
        SignatureBase64 = RequireCanonicalSignatureBase64(exactSignatureBase64, nameof(signatureBase64));
        TimestampMs = CanonicalRequest.RequirePositiveTimestamp(timestampMs, nameof(timestampMs));
        Nonce = CanonicalRequest.RequireCanonicalNonce(exactNonce, nameof(nonce));
        PublicKeyBase64 = RequireCanonicalPublicKeyBase64(publicKeyBase64, nameof(publicKeyBase64));
    }

    public string AccountId { get; }

    public string Nonce { get; }

    public string SignatureBase64 { get; }

    public long TimestampMs { get; }

    /// <summary>
    /// The signing key's canonical bytes without an algorithm tag, as strict padded base64.
    /// </summary>
    public string PublicKeyBase64 { get; }

    private readonly string accountHeaderValue;

    public IReadOnlyDictionary<string, string> ToDictionary()
    {
        return new Dictionary<string, string>(StringComparer.Ordinal)
        {
            ["X-Iroha-Account"] = accountHeaderValue,
            ["X-Iroha-Nonce"] = Nonce,
            [PublicKeyHeaderName] = PublicKeyBase64,
            ["X-Iroha-Signature"] = SignatureBase64,
            ["X-Iroha-Timestamp-Ms"] = TimestampMs.ToString(System.Globalization.CultureInfo.InvariantCulture),
        };
    }

    private static string RequireCanonicalPublicKeyBase64(string value, string paramName)
    {
        var exact = CanonicalRequest.RequireExactNonBlank(value, paramName);
        if (exact.Length > MaxPublicKeyBase64Length)
        {
            throw new ArgumentException(
                $"Public key must be at most {MaxPublicKeyBase64Length} base64 characters.",
                paramName);
        }

        byte[] publicKey;
        try
        {
            publicKey = Convert.FromBase64String(exact);
        }
        catch (FormatException exception)
        {
            throw new ArgumentException("Public key must be base64 encoded.", paramName, exception);
        }

        if (!string.Equals(Convert.ToBase64String(publicKey), exact, StringComparison.Ordinal))
        {
            throw new ArgumentException("Public key must be canonical padded base64 text.", paramName);
        }

        if (publicKey.Length is 0 or > MaxPublicKeyBytes)
        {
            throw new ArgumentException($"Public key must decode to 1..{MaxPublicKeyBytes} bytes.", paramName);
        }

        return exact;
    }

    private static string RequireCanonicalSignatureBase64(string value, string paramName)
    {
        var exact = CanonicalRequest.RequireExactNonBlank(value, paramName);
        byte[] signature;
        try
        {
            signature = Convert.FromBase64String(exact);
        }
        catch (FormatException exception)
        {
            throw new ArgumentException("Signature must be base64 encoded.", paramName, exception);
        }

        if (!string.Equals(Convert.ToBase64String(signature), exact, StringComparison.Ordinal))
        {
            throw new ArgumentException("Signature must be canonical base64 text.", paramName);
        }

        if (signature.Length != Ed25519Signer.SignatureLength)
        {
            throw new ArgumentException(
                $"Signature must decode to {Ed25519Signer.SignatureLength} bytes.",
                paramName);
        }

        return exact;
    }
}
