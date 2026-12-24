using System.Net;
using Hyperledger.Iroha.Kaigi;

namespace Hyperledger.Iroha.Torii;

public sealed partial class ToriiClient
{
    // A call record holds at most 1 MiB of JSON, and its view adds a few short fields.
    private const int KaigiCallResponseMaxBytesV1 = 2 * 1024 * 1024;
    private const int KaigiParticipationResponseMaxBytesV1 = 64 * 1024;

    /// <summary>
    /// Reads one Kaigi call as the ledger shows it to everyone, so it needs no credentials. A missing call
    /// fails with <see cref="ToriiApiException"/> status 404 and an answer for another call with
    /// <see cref="KaigiProofExceptionV1"/>.
    /// </summary>
    /// <param name="callId">The call to read.</param>
    /// <param name="cancellationToken">Cancels the read.</param>
    public async Task<KaigiCallViewV1> GetKaigiCallAsync(KaigiId callId, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(callId);
        var networkId = KaigiNetworkId("/v1/kaigi/calls/{call_id}");
        var body = await ReadKaigiAsync(
            KaigiCallPath(callId), "Kaigi call response", KaigiCallResponseMaxBytesV1, cancellationToken);
        return new KaigiCallViewV1(networkId, callId, body);
    }

    /// <summary>
    /// Reads the signing account's own standing in one Kaigi call. A missing call fails with
    /// <see cref="ToriiApiException"/> status 404 and a refused signature with status 401 or 403. An answer
    /// for another call or account fails with <see cref="KaigiProofExceptionV1"/>.
    /// </summary>
    /// <param name="callId">The call to read.</param>
    /// <param name="originalAccountId">
    /// The identity that the ledger keeps across rekeys. Pass it when the signing account was rekeyed or signs
    /// under an alias. The exception for another account names it as
    /// <see cref="KaigiProofExceptionV1.NamedAccountId"/>: pass that one if it is a former ID of yours.
    /// </param>
    /// <param name="cancellationToken">Cancels the read.</param>
    public async Task<KaigiParticipationV1> GetKaigiCallParticipationAsync(
        KaigiId callId,
        string? originalAccountId = null,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(callId);
        const string route = "/v1/kaigi/calls/{call_id}/participation";
        RequireCanonicalRequestCredentials(route);
        var networkId = KaigiNetworkId(route);
        var account = originalAccountId ?? Options.CanonicalRequestCredentials!.AccountId;
        KaigiValidationV1.AccountIdentity(account);
        var body = await ReadKaigiAsync(
            $"{KaigiCallPath(callId)}/participation", "Kaigi call participation response",
            KaigiParticipationResponseMaxBytesV1, cancellationToken);
        return new KaigiParticipationV1(networkId, callId, account, body);
    }

    private static string KaigiCallPath(KaigiId callId) =>
        $"/v1/kaigi/calls/{EncodePathSegment(callId.ToString(), nameof(callId))}";

    private NetworkId KaigiNetworkId(string route) => Options.NetworkId
        ?? throw new InvalidOperationException($"Route `{route}` requires ToriiClientOptions.NetworkId.");

    private async Task<byte[]> ReadKaigiAsync(string path, string context, int maximumBytes, CancellationToken cancellationToken)
    {
        using var response = await SendExpectingStatusAsync(
            HttpMethod.Get,
            path,
            query: null,
            content: null,
            HttpStatusCode.OK,
            allowedStatusCode: null,
            cancellationToken,
            accept: "application/json");
        RequireSingleJsonContentType(response.Content, context);
        return await ReadBoundedResponseBodyAsync(response.Content, maximumBytes, context, cancellationToken);
    }
}
