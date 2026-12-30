using System.Globalization;
using System.Net;
using System.Net.Http.Headers;
using System.Text;
using System.Text.Json.Nodes;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Http;
using Hyperledger.Iroha.Kaigi;
using Hyperledger.Iroha.Torii;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>The two reads of a Kaigi call: the public view and an account's own standing.</summary>
public sealed class KaigiParticipationV1Tests
{
    private static readonly NetworkId Network = NetworkId.Parse("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");
    private static readonly byte[] Seed = [.. Enumerable.Repeat((byte)0x41, 32)];
    private static readonly byte[] Root = [.. Enumerable.Repeat((byte)0xAB, 32)];
    private static readonly string RootHex = Convert.ToHexString(Root).ToLowerInvariant();
    private static readonly byte[] Commitment = [5, .. new byte[31]];
    private static readonly string Member = Account(Seed);
    private static readonly string Host = Account([.. Enumerable.Repeat((byte)0x42, 32)]);
    private static readonly KaigiId Call = new("wonderland.universal", "朝会:team/1");

    [Fact]
    public async Task ReadIsOneSignedGetOfOnePathSegment()
    {
        var transport = new Transport(HttpStatusCode.OK, Baseline().ToJsonString());
        var participation = await transport.Read();

        var request = Assert.Single(transport.Requests);
        Assert.Equal(HttpMethod.Get, request.Method);
        Assert.Null(request.Content);
        Assert.Equal(
            "https://torii.example/v1/kaigi/calls/wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1/participation",
            request.RequestUri!.AbsoluteUri);
        string Header(string name) => Assert.Single(request.Headers.GetValues(name));
        Assert.Equal(AccountAddress.Parse(Member).CanonicalHex, Header("X-Iroha-Account"));
        var message = CanonicalRequest.BuildSignatureMessage(
            Network, "GET", request.RequestUri.AbsolutePath, request.RequestUri.Query,
            timestampMs: long.Parse(Header("X-Iroha-Timestamp-Ms"), CultureInfo.InvariantCulture), nonce: Header("X-Iroha-Nonce"));
        Assert.True(Ed25519Signer.Verify(message, Convert.FromBase64String(Header("X-Iroha-Signature")), Ed25519Signer.GetPublicKey(Seed)));
        Assert.Equal(Call, participation.CallId);
    }

    [Fact]
    public async Task CallViewIsOneGetOfTheRequestedCallThatNeedsNoCredentials()
    {
        static JsonObject View(params (string Name, JsonNode? Value)[] changes) => Changed(new()
        {
            ["call_id"] = Call.ToString(), ["status"] = "active", ["metadata"] = new JsonObject { ["weight"] = 0.5 },
            ["roster_root_hex"] = string.Concat(Enumerable.Repeat("01", 32)), ["instance_hex"] = RootHex,
        }, changes);
        static Task<KaigiCallViewV1> ReadCall(JsonObject body) => new Transport(HttpStatusCode.OK, body.ToJsonString()).ReadCall();

        var transport = new Transport(HttpStatusCode.OK, View().ToJsonString());
        var call = await transport.ReadCall();
        Assert.Equal(Call, call.CallId);
        Assert.Equal("active", call.Status);
        Assert.Null(call.Tariff);
        Assert.Equal(new KaigiCallInstanceV1(Network, Call, Root), call.CallInstance());
        var request = Assert.Single(transport.Requests);
        Assert.Equal(HttpMethod.Get, request.Method);
        Assert.Null(request.Content);
        Assert.Equal(
            "https://torii.example/v1/kaigi/calls/wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1",
            request.RequestUri!.AbsoluteUri);
        Assert.DoesNotContain(request.Headers, static header => header.Key.StartsWith("X-Iroha-", StringComparison.OrdinalIgnoreCase));

        foreach (var (name, value) in new (string, JsonNode?)[]
            { ("call_id", "wonderland.universal:other"), ("status", "paused"), ("status", null), ("tariff", null), ("instance_hex", null) })
        {
            var refused = await Assert.ThrowsAsync<KaigiProofExceptionV1>(() => ReadCall(View((name, value))));
            Assert.Equal(KaigiProofErrorCodeV1.InvalidStatement, refused.Code);
        }
        var missing = await Assert.ThrowsAsync<ToriiApiException>(() => new Transport(HttpStatusCode.NotFound, "{}").ReadCall());
        Assert.Equal(HttpStatusCode.NotFound, missing.StatusCode);
    }

    [Fact]
    public async Task BaselinePrivateCallYieldsItsProofState()
    {
        var joined = await Read(Baseline());
        Assert.Equal(Member, joined.OriginalAccountId);
        Assert.Equal("active", joined.Status);
        Assert.True(joined.IsActive);
        Assert.False(joined.IsHost);
        Assert.False(joined.AdmissionGranted);
        Assert.Null(joined.Deposit);
        Refused(() => joined.CallInstance());
        var state = joined.CallState();
        Assert.Equal(Network, state.NetworkId);
        Assert.Equal(Call, state.CallId);
        Assert.Equal(Host, state.HostId);
        Assert.Equal(Member, state.SubjectId);
        Assert.Equal(3UL, state.ParticipationSequence);
        Assert.Equal(2U, state.SegmentIndex);
        Assert.Equal(Root, state.AuthorizationRoot);
        Assert.Equal(Commitment, state.ActiveCommitment!.ToLittleEndianBytes());

        var body = Baseline(("active", false), ("admission_granted", true), ("sequence", 1));
        body.Remove("host_account_id");
        body.Remove("active_commitment_hex");
        var invited = await Read(body);
        Assert.True(invited.AdmissionGranted);
        Assert.Null(invited.CallState(Host).ActiveCommitment);
        Refused(() => invited.CallState());
    }

    [Fact]
    public async Task TypedCallYieldsItsInstance()
    {
        foreach (var privacy in new[] { "transparent", "private" })
            Assert.Equal(new KaigiCallInstanceV1(Network, Call, Root), (await Read(Typed(("privacy_mode", privacy)))).CallInstance());
        var ended = await Read(Typed(("status", "ended"), ("active", false)));
        Assert.Equal("ended", ended.Status);
        Refused(() => ended.CallState());
    }

    public static TheoryData<string, string> ForeignAnswers => new()
    {
        { "call_id", "\"wonderland.universal:other\"" },
        { "original_account_id", $"\"{Host}\"" },
        { "original_account_id", "\"alice@universal\"" },
        { "original_account_id", "null" },
        { "status", "\"paused\"" },
        { "is_host", "\"false\"" },
    };

    [Theory]
    [MemberData(nameof(ForeignAnswers))]
    public async Task AnswerForAnotherCallOrAccountIsRefused(string field, string json)
    {
        var error = await Assert.ThrowsAsync<KaigiProofExceptionV1>(() => Read(Baseline((field, JsonNode.Parse(json)))));
        Assert.Equal(KaigiProofErrorCodeV1.InvalidStatement, error.Code);
    }

    [Fact]
    public async Task RefusalNamesTheAccountThatTheAnswerNamed()
    {
        var error = await Assert.ThrowsAsync<KaigiProofExceptionV1>(() => Read(Baseline(("original_account_id", Host))));
        Assert.Equal(KaigiProofErrorCodeV1.InvalidStatement, error.Code);
        Assert.Equal(Host, error.NamedAccountId);
        Assert.Equal($"the call knows this member as {Host}; pass it as the original account if it is a former ID of yours", error.Message);

        var foreignCall = await Assert.ThrowsAsync<KaigiProofExceptionV1>(
            () => Read(Baseline(("call_id", "wonderland.universal:other"), ("original_account_id", Host))));
        Assert.Null(foreignCall.NamedAccountId);
    }

    [Fact]
    public async Task RekeyedAccountNamesTheIdentityItWasCreatedWith()
    {
        var transport = new Transport(HttpStatusCode.OK, Baseline(("original_account_id", Host), ("is_host", true), ("sequence", 0)).ToJsonString());
        var participation = await transport.Read(Host);
        Assert.Equal(Host, participation.OriginalAccountId);
        Assert.True(participation.CallState().IsHost);

        await Assert.ThrowsAsync<AccountAddressException>(() => transport.Read("alice@universal"));
        Assert.Single(transport.Requests);
    }

    [Fact]
    public async Task MissingCallRefusedSignatureAndOversizedAnswerDiffer()
    {
        foreach (var status in new[] { HttpStatusCode.Unauthorized, HttpStatusCode.Forbidden, HttpStatusCode.NotFound })
        {
            var error = await Assert.ThrowsAsync<ToriiApiException>(() => new Transport(status, "{}").Read());
            Assert.Equal(status, error.StatusCode);
        }
        var oversized = Baseline().ToJsonString() + new string(' ', 64 * 1024);
        await Assert.ThrowsAsync<InvalidDataException>(() => new Transport(HttpStatusCode.OK, oversized).Read());
    }

    private static void Refused(Func<object> action) =>
        Assert.Equal(KaigiProofErrorCodeV1.InvalidStatement, Assert.Throws<KaigiProofExceptionV1>(action).Code);

    private static string Account(byte[] seed) => AccountAddress.FromPublicKey(Ed25519Signer.GetPublicKey(seed)).ToI105();
    private static Task<KaigiParticipationV1> Read(JsonObject body) => new Transport(HttpStatusCode.OK, body.ToJsonString()).Read();

    private static JsonObject Typed(params (string Name, JsonNode? Value)[] changes) => Changed(new()
    {
        ["call_id"] = Call.ToString(), ["privacy_mode"] = "transparent", ["status"] = "active", ["expires_at_ms"] = 1_700_000_600_000,
        ["is_host"] = false, ["active"] = true, ["admission_granted"] = false, ["original_account_id"] = Member,
        ["host_account_id"] = Host, ["roster_root_hex"] = RootHex, ["instance_hex"] = RootHex, ["segments_recorded"] = 0,
    }, changes);

    private static JsonObject Baseline(params (string Name, JsonNode? Value)[] changes)
    {
        var body = Typed(("privacy_mode", "private"), ("sequence", 3), ("segments_recorded", 2),
            ("active_commitment_hex", Convert.ToHexString(Commitment).ToLowerInvariant()));
        body.Remove("instance_hex");
        return Changed(body, changes);
    }

    private static JsonObject Changed(JsonObject body, (string Name, JsonNode? Value)[] changes)
    {
        foreach (var (name, value) in changes) body[name] = value;
        return body;
    }

    private sealed class Transport(HttpStatusCode status, string body) : HttpMessageHandler
    {
        public List<HttpRequestMessage> Requests { get; } = [];

        public async Task<KaigiParticipationV1> Read(string? originalAccountId = null)
        {
            using var client = new ToriiClient(new Uri("https://torii.example"), new HttpClient(this, disposeHandler: false), new ToriiClientOptions
            {
                NetworkId = Network,
                CanonicalRequestCredentials = new CanonicalRequestCredentials(Member, Seed),
            }, TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);
            return await client.GetKaigiCallParticipationAsync(Call, originalAccountId, TestContext.Current.CancellationToken);
        }

        public async Task<KaigiCallViewV1> ReadCall()
        {
            using var client = new ToriiClient(
                new Uri("https://torii.example"), new HttpClient(this, disposeHandler: false), new ToriiClientOptions { NetworkId = Network });
            return await client.GetKaigiCallAsync(Call, TestContext.Current.CancellationToken);
        }

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Requests.Add(request);
            var content = new ByteArrayContent(Encoding.UTF8.GetBytes(body));
            content.Headers.ContentType = new MediaTypeHeaderValue("application/json");
            return Task.FromResult(new HttpResponseMessage(status) { Content = content, RequestMessage = request });
        }
    }
}
