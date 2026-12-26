using System.Text.Json;

namespace Hyperledger.Iroha.Torii;

public sealed partial class ToriiClient
{
    /// <summary>Posts an encrypted identifier request with exact-network account authentication.</summary>
    /// <remarks>
    /// The current Torii owner route accepts prepare and claim requests with
    /// normalized input and a nonce. It rejects this encrypted envelope.
    /// </remarks>
    public async Task<ToriiIdentifierResolveResponse> ResolveIdentifierAsync(
        ToriiIdentifierResolveRequest request,
        CancellationToken cancellationToken = default)
    {
        RequireCanonicalRequestCredentials("/v1/identifiers/resolve");
        ArgumentNullException.ThrowIfNull(request);
        ValidateIdentifierResolveRequest(request);
        var normalizedRequest = request with
        {
            PolicyId = NormalizeIdentifierPolicyId(request.PolicyId, nameof(request.PolicyId)),
            EncryptedInput = NormalizeIdentifierCiphertext(
                request.EncryptedInput,
                nameof(request.EncryptedInput)),
        };

        ToriiIdentifierResolveResponse response;
        try
        {
            response = await PostAsync<ToriiIdentifierResolveRequest, ToriiIdentifierResolveResponse>(
                "/v1/identifiers/resolve",
                normalizedRequest,
                cancellationToken: cancellationToken);
        }
        catch (JsonException exception)
        {
            throw RewriteIdentifierResolveJsonException(exception);
        }

        ValidateIdentifierResolveResponse(response);
        return response;
    }
}
