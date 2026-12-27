using System.Globalization;
using System.Net;
using System.Text;
using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Http;
using Hyperledger.Iroha.Torii;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>Locks runtime-governance reads to exact one-shot canonical authentication.</summary>
public sealed class ToriiRuntimeGovernanceAuthenticationTests
{
    private const string AccountId =
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
    private const string ExactNetworkIdLiteral =
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0";
    private const string ForeignNetworkIdLiteral =
        "hash:82531CE8EAE8BFF6BEECA4698BFD13A3BC8BEC5F0EE0D23D428C97FC17AB0F3B#3E94";
    private static readonly byte[] PrivateKeySeed = Convert.FromHexString(
        "616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032");

    public static IEnumerable<object[]> AuthenticatedPaths()
    {
        yield return ["/v1/node/capabilities"];
        yield return ["/v1/runtime/abi/active"];
        yield return ["/v1/runtime/metrics"];
    }

    [Theory]
    [MemberData(nameof(AuthenticatedPaths))]
    public async Task AuthenticatedReadsRejectMissingCredentialsBeforeDispatch(string path)
    {
        using var handler = new RecordingHandler(ResponseForPath);
        using var client = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                NetworkId = NetworkId.Parse(ExactNetworkIdLiteral),
            });

        var error = await Assert.ThrowsAsync<InvalidOperationException>(() =>
            InvokeAsync(client, path));

        Assert.Contains(nameof(ToriiClientOptions.CanonicalRequestCredentials), error.Message);
        Assert.Empty(handler.Requests);
    }

    [Theory]
    [MemberData(nameof(AuthenticatedPaths))]
    public async Task AuthenticatedReadsRejectMissingNetworkContextBeforeDispatch(string path)
    {
        using var handler = new RecordingHandler(ResponseForPath);
        using var client = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                CanonicalRequestCredentials = new CanonicalRequestCredentials(
                    AccountId,
                    PrivateKeySeed),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);

        var error = await Assert.ThrowsAsync<InvalidOperationException>(() =>
            InvokeAsync(client, path));

        Assert.Contains(nameof(ToriiClientOptions.NetworkId), error.Message);
        Assert.Empty(handler.Requests);
    }

    [Fact]
    public async Task AuthenticatedReadsSignExactNetworkMethodPathQueryAndBody()
    {
        using var handler = new RecordingHandler(ResponseForPath);
        using var client = CreateAuthenticatedClient(handler);

        foreach (var path in AuthenticatedPaths().Select(item => (string)item[0]))
        {
            await InvokeAsync(client, path);
        }

        Assert.Equal(3, handler.Requests.Count);
        foreach (var request in handler.Requests)
        {
            Assert.Equal("GET", request.Method);
            Assert.Equal(string.Empty, request.Query);
            Assert.Null(request.Body);
            Assert.Equal("application/json", Header(request, "Accept"));
            Assert.Equal(
                AccountAddress.Parse(AccountId, AccountAddress.DefaultChainDiscriminant).CanonicalHex,
                Header(request, "X-Iroha-Account"));

            var timestamp = long.Parse(
                Header(request, "X-Iroha-Timestamp-Ms"),
                NumberStyles.None,
                CultureInfo.InvariantCulture);
            var nonce = Header(request, "X-Iroha-Nonce");
            var signature = Convert.FromBase64String(Header(request, "X-Iroha-Signature"));
            var publicKey = Ed25519Signer.GetPublicKey(PrivateKeySeed);
            var exactMessage = CanonicalRequest.BuildSignatureMessage(
                NetworkId.Parse(ExactNetworkIdLiteral),
                request.Method,
                request.Path,
                request.Query,
                ReadOnlySpan<byte>.Empty,
                timestamp,
                nonce);
            Assert.True(Ed25519Signer.Verify(exactMessage, signature, publicKey));

            var foreignNetworkMessage = CanonicalRequest.BuildSignatureMessage(
                NetworkId.Parse(ForeignNetworkIdLiteral),
                request.Method,
                request.Path,
                request.Query,
                ReadOnlySpan<byte>.Empty,
                timestamp,
                nonce);
            Assert.False(Ed25519Signer.Verify(foreignNetworkMessage, signature, publicKey));

            var foreignPathMessage = CanonicalRequest.BuildSignatureMessage(
                NetworkId.Parse(ExactNetworkIdLiteral),
                request.Method,
                request.Path + "/other",
                request.Query,
                ReadOnlySpan<byte>.Empty,
                timestamp,
                nonce);
            Assert.False(Ed25519Signer.Verify(foreignPathMessage, signature, publicKey));

            var foreignQueryMessage = CanonicalRequest.BuildSignatureMessage(
                NetworkId.Parse(ExactNetworkIdLiteral),
                request.Method,
                request.Path,
                "probe=1",
                ReadOnlySpan<byte>.Empty,
                timestamp,
                nonce);
            Assert.False(Ed25519Signer.Verify(foreignQueryMessage, signature, publicKey));
        }
    }

    [Fact]
    public async Task TransactionContractProbeRequiresAuthenticationBeforeDispatch()
    {
        using var handler = new RecordingHandler(ResponseForPath);
        using var client = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler));

        var error = await Assert.ThrowsAsync<InvalidOperationException>(() =>
            client.SubmitTransactionAsync(
                new byte[] { 1, 0 },
                TestContext.Current.CancellationToken));

        Assert.Contains(nameof(ToriiClientOptions.CanonicalRequestCredentials), error.Message);
        Assert.Empty(handler.Requests);
    }

    [Fact]
    public async Task WrongNetworkContextCannotAuthenticateAgainstPinnedNetwork()
    {
        using var handler = new RecordingHandler(request =>
        {
            var timestamp = long.Parse(
                Assert.Single(request.Headers.GetValues("X-Iroha-Timestamp-Ms")),
                NumberStyles.None,
                CultureInfo.InvariantCulture);
            var nonce = Assert.Single(request.Headers.GetValues("X-Iroha-Nonce"));
            var signature = Convert.FromBase64String(
                Assert.Single(request.Headers.GetValues("X-Iroha-Signature")));
            var expectedMessage = CanonicalRequest.BuildSignatureMessage(
                NetworkId.Parse(ExactNetworkIdLiteral),
                request.Method.Method,
                request.RequestUri!.AbsolutePath,
                request.RequestUri.Query,
                ReadOnlySpan<byte>.Empty,
                timestamp,
                nonce);
            Assert.False(Ed25519Signer.Verify(
                expectedMessage,
                signature,
                Ed25519Signer.GetPublicKey(PrivateKeySeed)));
            return new HttpResponseMessage(HttpStatusCode.Unauthorized)
            {
                Content = new StringContent("wrong network"),
            };
        });
        using var client = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                NetworkId = NetworkId.Parse(ForeignNetworkIdLiteral),
                CanonicalRequestCredentials = new CanonicalRequestCredentials(
                    AccountId,
                    PrivateKeySeed),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);

        var error = await Assert.ThrowsAsync<ToriiApiException>(() =>
            client.GetNodeCapabilitiesAsync(TestContext.Current.CancellationToken));

        Assert.Equal(HttpStatusCode.Unauthorized, error.StatusCode);
        Assert.Single(handler.Requests);
    }

    [Theory]
    [MemberData(nameof(AuthenticatedPaths))]
    public async Task AuthenticatedReadRedirectIsSurfacedWithoutReplay(string path)
    {
        using var handler = new RecordingHandler(request => new HttpResponseMessage(
            HttpStatusCode.TemporaryRedirect)
        {
            Headers = { Location = new Uri("https://redirect.example/replayed") },
            Content = new ByteArrayContent([]),
        });
        using var client = CreateAuthenticatedClient(handler);

        var error = await Assert.ThrowsAsync<ToriiApiException>(() =>
            InvokeAsync(client, path));

        Assert.Equal(HttpStatusCode.TemporaryRedirect, error.StatusCode);
        Assert.Single(handler.Requests);
        Assert.Equal(path, handler.Requests[0].Path);
    }

    [Fact]
    public async Task AuthenticatedReadRejectsSuccessfulResponseFromChangedTarget()
    {
        using var handler = new RecordingHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
        {
            RequestMessage = new HttpRequestMessage(
                HttpMethod.Get,
                new Uri("https://torii.example/replayed")),
            Content = new StringContent("{\"abi_version\":1}"),
        });
        using var client = CreateAuthenticatedClient(handler);

        var error = await Assert.ThrowsAsync<HttpRequestException>(() =>
            client.GetRuntimeAbiActiveAsync(TestContext.Current.CancellationToken));

        Assert.Contains("changed the exact request target", error.Message);
        Assert.Single(handler.Requests);
    }

    [Fact]
    public async Task AuthenticatedReadTransportFailureIsNotRetried()
    {
        using var handler = new RecordingHandler(_ =>
            throw new HttpRequestException("ambiguous authenticated read failure"));
        using var client = CreateAuthenticatedClient(handler);

        await Assert.ThrowsAsync<HttpRequestException>(() =>
            client.GetRuntimeMetricsAsync(TestContext.Current.CancellationToken));

        Assert.Single(handler.Requests);
        Assert.Equal("/v1/runtime/metrics", handler.Requests[0].Path);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("text/plain")]
    [InlineData("application/x-norito")]
    public async Task AuthenticatedReadRejectsNonJsonContentType(string? mediaType)
    {
        using var handler = new RecordingHandler(request =>
        {
            Assert.Equal("application/json", Assert.Single(request.Headers.Accept).MediaType);
            var body = ToriiClientTests.TransactionSubmissionCapabilitiesJson();
            HttpContent content = mediaType is null
                ? new ByteArrayContent(Encoding.UTF8.GetBytes(body))
                : new StringContent(body, Encoding.UTF8, mediaType);
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = content };
        });
        using var client = CreateAuthenticatedClient(handler);

        var error = await Assert.ThrowsAsync<JsonException>(() =>
            client.GetNodeCapabilitiesAsync(TestContext.Current.CancellationToken));

        Assert.Contains("application/json media type", error.Message);
        Assert.Single(handler.Requests);
    }

    [Fact]
    public async Task RuntimeAbiHashRemainsPublic()
    {
        using var handler = new RecordingHandler(ResponseForPath);
        using var client = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler));

        var response = await client.GetRuntimeAbiHashAsync(
            TestContext.Current.CancellationToken);

        Assert.Equal("V1", response.Policy);
        var request = Assert.Single(handler.Requests);
        Assert.Equal("/v1/runtime/abi/hash", request.Path);
        Assert.False(request.Headers.ContainsKey("X-Iroha-Signature"));
    }

    [Fact]
    public async Task ElectionTallySignsExactPostAndPreservesUInt128Weight()
    {
        using var handler = new RecordingHandler(request =>
        {
            Assert.Equal("application/json", Assert.Single(request.Headers.Accept).MediaType);
            Assert.Equal("application/json", request.Content?.Headers.ContentType?.MediaType);
            return ElectionTallyResponse(
                $"{{\"evaluated_block_height\":18446744073709551615,\"evaluated_block_hash\":\"{new string('a', 64)}\",\"finalized\":true,\"tally\":[340282366920938463463374607431768211455,0]}}");
        });
        using var client = CreateAuthenticatedClient(handler);

        var tally = await client.GetElectionTallyAsync(
            "election-1",
            TestContext.Current.CancellationToken);

        Assert.NotNull(tally);
        Assert.Equal(ulong.MaxValue, tally.EvaluatedBlockHeight);
        Assert.Equal(new string('a', 64), tally.EvaluatedBlockHash);
        Assert.True(tally.Finalized);
        Assert.Equal([UInt128.MaxValue, UInt128.Zero], tally.Tally);
        var request = Assert.Single(handler.Requests);
        Assert.Equal("POST", request.Method);
        Assert.Equal("/v1/zk/vote/tally", request.Path);
        Assert.Equal(string.Empty, request.Query);
        Assert.Equal("{\"election_id\":\"election-1\"}", Encoding.UTF8.GetString(request.Body!));
        var timestamp = long.Parse(
            Header(request, "X-Iroha-Timestamp-Ms"),
            NumberStyles.None,
            CultureInfo.InvariantCulture);
        var nonce = Header(request, "X-Iroha-Nonce");
        var signature = Convert.FromBase64String(Header(request, "X-Iroha-Signature"));
        var publicKey = Ed25519Signer.GetPublicKey(PrivateKeySeed);
        byte[] SignedMessage(NetworkId networkId, byte[] body) =>
            CanonicalRequest.BuildSignatureMessage(
                networkId,
                request.Method,
                request.Path,
                request.Query,
                body,
                timestamp,
                nonce);
        Assert.True(Ed25519Signer.Verify(
            SignedMessage(NetworkId.Parse(ExactNetworkIdLiteral), request.Body!),
            signature,
            publicKey));
        Assert.False(Ed25519Signer.Verify(
            SignedMessage(NetworkId.Parse(ForeignNetworkIdLiteral), request.Body!),
            signature,
            publicKey));
        Assert.False(Ed25519Signer.Verify(
            SignedMessage(NetworkId.Parse(ExactNetworkIdLiteral), "{\"election_id\":\"other\"}"u8.ToArray()),
            signature,
            publicKey));
    }

    [Theory]
    [InlineData("")]
    [InlineData(".alias")]
    [InlineData("bad/selector")]
    [InlineData("nonascii-é")]
    [InlineData("abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxy")]
    public async Task ElectionTallyRejectsInvalidSelectorBeforeDispatch(string electionId)
    {
        using var handler = new RecordingHandler(_ => ElectionTallyResponse("{}"));
        using var client = CreateAuthenticatedClient(handler);

        await Assert.ThrowsAsync<ArgumentException>(() =>
            client.GetElectionTallyAsync(electionId, TestContext.Current.CancellationToken));

        Assert.Empty(handler.Requests);
    }

    [Fact]
    public async Task ElectionTallyRejectsMissingAuthenticationAndNetworkBeforeDispatch()
    {
        using var handler = new RecordingHandler(_ => ElectionTallyResponse("{}"));
        using var withoutCredentials = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions { NetworkId = NetworkId.Parse(ExactNetworkIdLiteral) });
        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            withoutCredentials.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Empty(handler.Requests);

        using var withoutNetwork = new ToriiClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                CanonicalRequestCredentials = new CanonicalRequestCredentials(AccountId, PrivateKeySeed),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);
        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            withoutNetwork.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Empty(handler.Requests);
    }

    [Theory]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"HASH\",\"finalized\":true,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":0,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":1.0,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":\"1\",\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":18446744073709551616,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":1,\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[340282366920938463463374607431768211456,0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[\"1\",0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[1e0,0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[340282366920938463463374607431768211455,1]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0],\"extra\":0}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"tally\":[0,0]}")]
    [InlineData("{\"evaluated_block_height\":1,\"evaluated_block_height\":1,\"evaluated_block_hash\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"finalized\":true,\"tally\":[0,0]}")]
    public async Task ElectionTallyRejectsMalformedResponse(string body)
    {
        using var handler = new RecordingHandler(_ => ElectionTallyResponse(body));
        using var client = CreateAuthenticatedClient(handler);

        await Assert.ThrowsAsync<JsonException>(() =>
            client.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));

        Assert.Single(handler.Requests);
    }

    [Fact]
    public async Task ElectionTallyBoundsResponseAndRequiresIdentityEncoding()
    {
        using var oversizedHandler = new RecordingHandler(_ => ElectionTallyResponse(new string(' ', 8193)));
        using var oversizedClient = CreateAuthenticatedClient(oversizedHandler);
        await Assert.ThrowsAsync<InvalidDataException>(() =>
            oversizedClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(oversizedHandler.Requests);

        using var compressedHandler = new RecordingHandler(_ =>
        {
            var response = ElectionTallyResponse("{}");
            response.Content.Headers.ContentEncoding.Add("gzip");
            return response;
        });
        using var compressedClient = CreateAuthenticatedClient(compressedHandler);
        await Assert.ThrowsAsync<InvalidDataException>(() =>
            compressedClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(compressedHandler.Requests);

        using var nonJsonHandler = new RecordingHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new ByteArrayContent("{}"u8.ToArray()),
        });
        using var nonJsonClient = CreateAuthenticatedClient(nonJsonHandler);
        await Assert.ThrowsAsync<InvalidDataException>(() =>
            nonJsonClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(nonJsonHandler.Requests);
    }

    [Fact]
    public async Task ElectionTallyAbsentResponseHasNoBody()
    {
        using var emptyHandler = new RecordingHandler(_ => ElectionTallyResponse("", HttpStatusCode.NotFound));
        using var emptyClient = CreateAuthenticatedClient(emptyHandler);
        Assert.Null(await emptyClient.GetElectionTallyAsync(
            "election-1", TestContext.Current.CancellationToken));
        Assert.Single(emptyHandler.Requests);

        using var bodyHandler = new RecordingHandler(_ => ElectionTallyResponse("{}", HttpStatusCode.NotFound));
        using var bodyClient = CreateAuthenticatedClient(bodyHandler);
        await Assert.ThrowsAsync<InvalidDataException>(() =>
            bodyClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(bodyHandler.Requests);
    }

    [Fact]
    public async Task ElectionTallyRedirectAndChangedTargetAreNotAccepted()
    {
        using var redirectHandler = new RecordingHandler(_ => new HttpResponseMessage(HttpStatusCode.TemporaryRedirect)
        {
            Headers = { Location = new Uri("https://redirect.example/replayed") },
            Content = new ByteArrayContent([]),
        });
        using var redirectClient = CreateAuthenticatedClient(redirectHandler);
        await Assert.ThrowsAsync<ToriiApiException>(() =>
            redirectClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(redirectHandler.Requests);

        using var changedTargetHandler = new RecordingHandler(_ =>
        {
            var response = ElectionTallyResponse("{}");
            response.RequestMessage = new HttpRequestMessage(
                HttpMethod.Post,
                new Uri("https://torii.example/replayed"));
            return response;
        });
        using var changedTargetClient = CreateAuthenticatedClient(changedTargetHandler);
        await Assert.ThrowsAsync<HttpRequestException>(() =>
            changedTargetClient.GetElectionTallyAsync("election-1", TestContext.Current.CancellationToken));
        Assert.Single(changedTargetHandler.Requests);
    }

    private static HttpResponseMessage ElectionTallyResponse(
        string body,
        HttpStatusCode statusCode = HttpStatusCode.OK) =>
        new(statusCode)
        {
            Content = new StringContent(body, Encoding.UTF8, "application/json"),
        };

    private static ToriiClient CreateAuthenticatedClient(HttpMessageHandler handler) =>
        new(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                NetworkId = NetworkId.Parse(ExactNetworkIdLiteral),
                CanonicalRequestCredentials = new CanonicalRequestCredentials(
                    AccountId,
                    PrivateKeySeed),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);

    private static async Task InvokeAsync(ToriiClient client, string path)
    {
        switch (path)
        {
            case "/v1/node/capabilities":
                _ = await client.GetNodeCapabilitiesAsync(TestContext.Current.CancellationToken);
                break;
            case "/v1/runtime/abi/active":
                _ = await client.GetRuntimeAbiActiveAsync(TestContext.Current.CancellationToken);
                break;
            case "/v1/runtime/metrics":
                _ = await client.GetRuntimeMetricsAsync(TestContext.Current.CancellationToken);
                break;
            default:
                throw new ArgumentOutOfRangeException(nameof(path), path, "Unknown authenticated route.");
        }
    }

    private static HttpResponseMessage ResponseForPath(HttpRequestMessage request)
    {
        var body = request.RequestUri!.AbsolutePath switch
        {
            "/v1/node/capabilities" =>
                ToriiClientTests.TransactionSubmissionCapabilitiesJson(),
            "/v1/runtime/abi/active" => "{\"abi_version\":1}",
            "/v1/runtime/metrics" =>
                "{\"abi_version\":1,\"upgrade_events_total\":{\"proposed\":0,\"activated\":0,\"canceled\":0}}",
            "/v1/runtime/abi/hash" =>
                "{\"policy\":\"V1\",\"abi_hash_hex\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}",
            _ => throw new InvalidOperationException("Unexpected route."),
        };
        return new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new StringContent(body, Encoding.UTF8, "application/json"),
        };
    }

    private static string Header(CapturedRequest request, string name) =>
        Assert.Single(request.Headers[name]);

    private sealed record CapturedRequest(
        string Method,
        string Path,
        string Query,
        byte[]? Body,
        IReadOnlyDictionary<string, string[]> Headers);

    private sealed class RecordingHandler(
        Func<HttpRequestMessage, HttpResponseMessage> responder) : HttpMessageHandler
    {
        public List<CapturedRequest> Requests { get; } = [];

        protected override async Task<HttpResponseMessage> SendAsync(
            HttpRequestMessage request,
            CancellationToken cancellationToken)
        {
            Requests.Add(new CapturedRequest(
                request.Method.Method,
                request.RequestUri!.AbsolutePath,
                request.RequestUri.Query,
                request.Content is null
                    ? null
                    : await request.Content.ReadAsByteArrayAsync(cancellationToken),
                request.Headers.ToDictionary(
                    header => header.Key,
                    header => header.Value.ToArray(),
                    StringComparer.OrdinalIgnoreCase)));
            var response = responder(request);
            response.RequestMessage ??= request;
            return response;
        }
    }
}
