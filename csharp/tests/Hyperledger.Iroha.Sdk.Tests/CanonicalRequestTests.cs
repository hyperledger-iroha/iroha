using System.Text;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Http;

namespace Hyperledger.Iroha.Sdk.Tests;

public sealed class CanonicalRequestTests
{
    private const string FixtureAccountId =
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";

    private const string FixtureSignatureBase64 =
        "ZDp26XaHf2XldnSLiM5ICzmrQS4lCkc3jO5vpJBmLsCR9ivR8dF4ll14L6+m9tPX429ovNYG6mZYc6ggql0kDQ==";

    private static readonly byte[] FixturePrivateKeySeed =
        Convert.FromHexString("616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032");

    private static readonly string FixturePublicKeyBase64 =
        Convert.ToBase64String(Ed25519Signer.GetPublicKey(FixturePrivateKeySeed));

    private static readonly NetworkId FixtureNetworkId = NetworkId.Parse(
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");

    [Fact]
    public void CanonicalQueryStringSortsAndEncodes()
    {
        var canonical = CanonicalRequest.BuildCanonicalQueryString("gas_units=100&cursor_mode=stored&note=hello world");
        Assert.Equal("cursor_mode=stored&gas_units=100&note=hello+world", canonical);
    }

    [Fact]
    public void CanonicalQueryStringAcceptsValidPercentEscapes()
    {
        var canonical = CanonicalRequest.BuildCanonicalQueryString("slash=%2f&note=hello%20world");
        Assert.Equal("note=hello+world&slash=%2F", canonical);
    }

    [Fact]
    public void CanonicalQueryStringUsesApplicationFormUrlEncodedSafeSet()
    {
        var canonical = CanonicalRequest.BuildCanonicalQueryString("symbols=*-._~");

        Assert.Equal("symbols=*-._%7E", canonical);
    }

    [Fact]
    public void CanonicalQueryStringEnforcesV1PairLimit()
    {
        var exact = string.Join("&", Enumerable.Repeat("a=b", CanonicalRequest.MaxQueryPairsV1));
        var tooMany = $"{exact}&a=b";

        Assert.Equal(exact, CanonicalRequest.BuildCanonicalQueryString(exact));
        AssertArgumentException(
            "rawQuery",
            () => CanonicalRequest.BuildCanonicalQueryString(tooMany));
    }

    [Fact]
    public void CanonicalQueryStringEnforcesV1RawUtf8ByteLimit()
    {
        var exact = "q=" + new string('\u00E9', (CanonicalRequest.MaxRawQueryBytesV1 - 2) / 2);

        Assert.Equal(CanonicalRequest.MaxRawQueryBytesV1, Encoding.UTF8.GetByteCount(exact));
        Assert.StartsWith("q=", CanonicalRequest.BuildCanonicalQueryString(exact), StringComparison.Ordinal);
        AssertArgumentException(
            "rawQuery",
            () => CanonicalRequest.BuildCanonicalQueryString(exact + "a"));
    }

    [Theory]
    [InlineData("note=%", "note=%25")]
    [InlineData("note=%2", "note=%252")]
    [InlineData("note=%GG", "note=%25GG")]
    [InlineData("%GG=value", "%25GG=value")]
    [InlineData("note=%FF", "note=%EF%BF%BD")]
    [InlineData("note=%C3%28", "note=%EF%BF%BD%28")]
    [InlineData("note=%E2%82", "note=%EF%BF%BD")]
    [InlineData("note=%E2%28%A1", "note=%EF%BF%BD%28%EF%BF%BD")]
    [InlineData("note=%ED%A0%80", "note=%EF%BF%BD%EF%BF%BD%EF%BF%BD")]
    [InlineData("note=%F0%80%80%80", "note=%EF%BF%BD%EF%BF%BD%EF%BF%BD%EF%BF%BD")]
    [InlineData("note=%00", "note=%00")]
    [InlineData("note=%1F", "note=%1F")]
    [InlineData("note=line%0Abreak", "note=line%0Abreak")]
    public void CanonicalQueryStringUsesRustLossyFormDecoding(string query, string expected)
    {
        Assert.Equal(expected, CanonicalRequest.BuildCanonicalQueryString(query));
    }

    [Theory]
    [InlineData("?", "")]
    [InlineData("&&", "")]
    [InlineData("&gas=1", "gas=1")]
    [InlineData("gas=1&", "gas=1")]
    [InlineData("gas=1&&cursor=2", "cursor=2&gas=1")]
    [InlineData("=value", "=value")]
    [InlineData("%20=value", "+=value")]
    [InlineData("gas=1&%20=value", "+=value&gas=1")]
    [InlineData("?&gas=1", "gas=1")]
    [InlineData("?=value", "=value")]
    [InlineData("empty", "empty=")]
    [InlineData("empty=", "empty=")]
    public void CanonicalQueryStringIgnoresEmptySegmentsAndAllowsEmptyNamesOrValues(
        string query,
        string expected)
    {
        Assert.Equal(expected, CanonicalRequest.BuildCanonicalQueryString(query));
    }

    [Fact]
    public void CanonicalQueryStringReplacesRawUnpairedSurrogatesAndSortsUtf8Bytes()
    {
        var canonical = CanonicalRequest.BuildCanonicalQueryString(
            "astral=%F0%90%80%80&raw=\uD800&%F0%90%80%80=x&%EE%80%80=x");

        Assert.Equal(
            "astral=%F0%90%80%80&raw=%EF%BF%BD&%EE%80%80=x&%F0%90%80%80=x",
            canonical);
    }

    [Fact]
    public void BuildMessageAcceptsHttpTokenMethodCharacters()
    {
        var message = Encoding.UTF8.GetString(CanonicalRequest.BuildMessage(
            method: "m-search+safe",
            path: "/v1/query"));

        Assert.StartsWith("M-SEARCH+SAFE\n/v1/query\n", message, StringComparison.Ordinal);
    }

    [Fact]
    public void BuildMessageEnforcesV1MethodAndPathByteLimits()
    {
        var exactMethod = new string('A', CanonicalRequest.MaxMethodBytesV1);
        var exactPath = "/" + new string('a', CanonicalRequest.MaxPathBytesV1 - 1);

        var message = Encoding.UTF8.GetString(CanonicalRequest.BuildMessage(exactMethod, exactPath));
        Assert.StartsWith($"{exactMethod}\n{exactPath}\n", message, StringComparison.Ordinal);
        AssertArgumentException(
            "method",
            () => CanonicalRequest.BuildMessage(exactMethod + "A", "/v1/query"));
        AssertArgumentException(
            "path",
            () => CanonicalRequest.BuildMessage("GET", exactPath + "a"));
    }

    [Fact]
    public void CanonicalAccountLiteralEnforcesV1Utf8ByteLimit()
    {
        var exact = new string('\uFF72', CanonicalRequest.MaxAccountLiteralBytesV1 / 3);
        Assert.Equal(CanonicalRequest.MaxAccountLiteralBytesV1, Encoding.UTF8.GetByteCount(exact));
        var malformedAtLimit = Assert.Throws<ArgumentException>(
            () => CanonicalRequest.RequireCanonicalAccountId(exact, "accountId"));

        Assert.Contains("canonical I105", malformedAtLimit.Message);
        var tooLarge = Assert.Throws<ArgumentException>(
            () => CanonicalRequest.RequireCanonicalAccountId(exact + "a", "accountId"));
        Assert.Equal("accountId", tooLarge.ParamName);
        Assert.Contains(CanonicalRequest.MaxAccountLiteralBytesV1.ToString(), tooLarge.Message);
    }

    [Fact]
    public void BuildHeadersForExactPathEnforcesV1PathByteLimit()
    {
        var exactPath = "/" + new string('a', CanonicalRequest.MaxPathBytesV1 - 1);

        var headers = CanonicalRequest.BuildHeadersForExactPath(
            FixtureNetworkId,
            FixtureAccountId,
            FixturePrivateKeySeed,
            "GET",
            exactPath,
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");
        Assert.Equal(FixtureAccountId, headers.AccountId);
        var escapedHeaders = CanonicalRequest.BuildHeadersForExactPath(
            FixtureNetworkId,
            FixtureAccountId,
            FixturePrivateKeySeed,
            "GET",
            "/v1/%E3%81%82",
            timestampMs: 1735000000123,
            nonce: "valid-percent-escaped-path");
        Assert.Equal(FixtureAccountId, escapedHeaders.AccountId);
        foreach (var preservedPath in new[] { "/v1/query:http", "/v1/%FF", "/v1/%00" })
        {
            var preservedHeaders = CanonicalRequest.BuildHeadersForExactPath(
                FixtureNetworkId,
                FixtureAccountId,
                FixturePrivateKeySeed,
                "GET",
                preservedPath,
                timestampMs: 1735000000123,
                nonce: "opaque-percent-escape");
            Assert.Equal(FixtureAccountId, preservedHeaders.AccountId);
        }
        AssertArgumentException(
            "path",
            () => CanonicalRequest.BuildHeadersForExactPath(
                FixtureNetworkId,
                FixtureAccountId,
                FixturePrivateKeySeed,
                "GET",
                exactPath + "a",
                timestampMs: 1735000000123,
                nonce: "abcdef0123456789abcdef0123456789"));
        AssertArgumentException(
            "path",
            () => CanonicalRequest.BuildHeadersForExactPath(
                FixtureNetworkId,
                FixtureAccountId,
                FixturePrivateKeySeed,
                "GET",
                "/v1/café",
                timestampMs: 1735000000123,
                nonce: "abcdef0123456789abcdef0123456789"));
        foreach (var rewrittenPath in new[] { "/v1/../admin", "/v1/%2e%2E/admin", "/v1/%GG", "/v1/a[b" })
        {
            AssertArgumentException(
                "path",
                () => CanonicalRequest.BuildHeadersForExactPath(
                    FixtureNetworkId,
                    FixtureAccountId,
                    FixturePrivateKeySeed,
                    "GET",
                    rewrittenPath,
                    timestampMs: 1735000000123,
                    nonce: "rewritten-path"));
        }
    }

    [Fact]
    public void BuildHeadersMatchesDeterministicNodeVector()
    {
        var body = Encoding.UTF8.GetBytes("{\"selector\":\"assets\"}");
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            query: "gas_units=100&cursor_mode=stored",
            body: body,
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");

        Assert.Equal(FixtureSignatureBase64, headers.SignatureBase64);
        Assert.Equal(FixtureAccountId, headers.AccountId);
        var accountHeader = headers.ToDictionary()["X-Iroha-Account"];
        Assert.Equal(
            AccountAddress.Parse(FixtureAccountId, AccountAddress.DefaultChainDiscriminant).CanonicalHex,
            accountHeader);
        Assert.All(accountHeader, static character => Assert.True(character <= '\u007f'));
        Assert.Equal(1735000000123, headers.TimestampMs);
        Assert.Equal("abcdef0123456789abcdef0123456789", headers.Nonce);
    }

    [Theory]
    [InlineData("wallet@universal")]
    [InlineData("wallet@bank.universal")]
    [InlineData("wallet_name@bank_universal")]
    [InlineData("xn--bcher-kva@universal")]
    [InlineData("wallet@xn--fa-hia")]
    [InlineData("wallet@xn--3xa")]
    [InlineData("wallet@xn--11b2ezcw70k")]
    [InlineData("wallet@xn--mgba3gch31f060k")]
    [InlineData("wallet@xn--ngba7iz95i")]
    [InlineData("wallet@xn--ab-0ea")]
    [InlineData("wallet@xn--a-jib")]
    [InlineData("wallet@xn--ab-3n4a")]
    [InlineData("xn--alice@universal")]
    [InlineData("xn--a@universal")]
    [InlineData("wallet@xn--ab-uuba211bca8057b")]
    [InlineData("wallet@xn--ab-j1t")]
    [InlineData("wallet@xn--11b2er09f")]
    [InlineData("wallet@xn--4u8c")]
    [InlineData("wallet@xn--pq1d")]
    [InlineData("wallet@xn--kx7e")]
    [InlineData("wallet@xn--5h0f")]
    [InlineData("wallet@xn--zo5h")]
    [InlineData("wallet@xn--fi3d")]
    [InlineData("wallet@xn--d4f")]
    public void BuildHeadersCarriesStructurallyValidAsciiAliasHeadersUnchanged(string alias)
    {
        var credentials = new CanonicalRequestCredentials(alias, FixturePrivateKeySeed);
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: credentials.AccountId,
            privateKeySeed: credentials.PrivateKeySeedSpan,
            method: "post",
            path: "/v1/query",
            query: "gas_units=100&cursor_mode=stored",
            body: Encoding.UTF8.GetBytes("{\"selector\":\"assets\"}"),
            timestampMs: 1735000000123,
            nonce: "alias-request-nonce");

        Assert.Equal(alias, headers.AccountId);
        Assert.Equal(alias, headers.ToDictionary()["X-Iroha-Account"]);
        Assert.Equal(alias, credentials.AccountId);
    }

    [Fact]
    public void CanonicalRequestCredentialsAcceptAnyCanonicalI105DiscriminantForTheSameController()
    {
        var address = AccountAddress.Parse(FixtureAccountId);
        var alternate = address.ToI105(AccountAddress.TestChainDiscriminant);
        Assert.NotEqual(FixtureAccountId, alternate);

        var credentials = new CanonicalRequestCredentials(alternate, FixturePrivateKeySeed);
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            credentials.AccountId,
            credentials.PrivateKeySeedSpan,
            "post",
            "/v1/fees/quote",
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: "alternate-discriminant-account");

        Assert.Equal(alternate, credentials.AccountId);
        Assert.Equal(alternate, headers.AccountId);
        Assert.Equal(address.CanonicalHex, headers.ToDictionary()["X-Iroha-Account"]);
    }

    [Fact]
    public void CanonicalAccountAliasesEnforceSegmentAndStructuralBounds()
    {
        var longestLabel = new string('a', 63) + "@universal";
        Assert.Equal(
            longestLabel,
            CanonicalRequest.RequireCanonicalAccountId(longestLabel, "accountId"));

        var overlongLabel = new string('a', 64) + "@universal";
        AssertArgumentException(
            "accountId",
            () => CanonicalRequest.RequireCanonicalAccountId(overlongLabel, "accountId"));

        var overlongStructuralAlias = new string('a', CanonicalRequest.MaxAliasLiteralBytesV1)
            + "@universal";
        AssertArgumentException(
            "accountId",
            () => CanonicalRequest.RequireCanonicalAccountId(overlongStructuralAlias, "accountId"));
    }

    [Fact]
    public void BuildHeadersGeneratesCanonicalNonce()
    {
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}"));

        Assert.Equal(32, headers.Nonce.Length);
        Assert.All(headers.Nonce, static value =>
            Assert.True(value is >= '0' and <= '9' or >= 'a' and <= 'f'));
    }

    [Fact]
    public void CanonicalRequestCredentialsSnapshotConstructorSeedWithoutExposingIt()
    {
        var seed = FixturePrivateKeySeed.ToArray();
        using var credentials = new CanonicalRequestCredentials(FixtureAccountId, seed);
        var expectedSignature = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            credentials.AccountId,
            FixturePrivateKeySeed,
            "post",
            "/v1/query",
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789").SignatureBase64;

        seed[0] ^= 0xff;
        Assert.Null(typeof(CanonicalRequestCredentials).GetProperty("PrivateKeySeed"));

        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            credentials.AccountId,
            credentials.PrivateKeySeedSpan,
            "post",
            "/v1/query",
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");
        Assert.Equal(expectedSignature, headers.SignatureBase64);
    }

    [Fact]
    public void Ed25519KeyPairSnapshotsSeedAndPublicKeyBytes()
    {
        var seed = FixturePrivateKeySeed.ToArray();
        var expectedPublicKey = Ed25519Signer.GetPublicKey(seed);
        using var keyPair = Ed25519KeyPair.FromSeed(seed);
        var expectedSeed = keyPair.ExportPrivateKeySeed();
        var expectedAddress = keyPair.ToAccountAddress().ToI105();

        seed[0] ^= 0xff;
        var returnedSeed = keyPair.ExportPrivateKeySeed();
        returnedSeed[1] ^= 0xff;
        var returnedPublicKey = keyPair.PublicKey;
        returnedPublicKey[2] ^= 0xff;

        Assert.Equal(expectedSeed, keyPair.ExportPrivateKeySeed());
        Assert.Equal(expectedPublicKey, keyPair.PublicKey);
        Assert.Equal(expectedAddress, keyPair.ToAccountAddress().ToI105());
        Assert.NotSame(returnedSeed, keyPair.ExportPrivateKeySeed());
        Assert.NotSame(returnedPublicKey, keyPair.PublicKey);
    }

    [Fact]
    public void SecretOwnersRejectUseAfterDispose()
    {
        var keyPair = Ed25519KeyPair.FromSeed(FixturePrivateKeySeed);
        var credentials = new CanonicalRequestCredentials(FixtureAccountId, FixturePrivateKeySeed);

        keyPair.Dispose();
        credentials.Dispose();

        Assert.Throws<ObjectDisposedException>(() => keyPair.ExportPrivateKeySeed());
        Assert.Throws<ObjectDisposedException>(() => keyPair.ToAccountAddress());
        Assert.Throws<ObjectDisposedException>(() =>
            CanonicalRequest.BuildHeaders(
                FixtureNetworkId,
                credentials.AccountId,
                credentials.PrivateKeySeedSpan,
                "post",
                "/v1/query",
                timestampMs: 1,
                nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(31)]
    [InlineData(33)]
    [InlineData(64)]
    public void Ed25519SeedConsumersRejectInvalidPrivateKeySeedLengths(int seedLength)
    {
        var seed = new byte[seedLength];

        AssertArgumentException("privateKeySeed", () => Ed25519Signer.GetPublicKey(seed));
        AssertArgumentException("privateKeySeed", () => Ed25519Signer.Sign([], seed));
        AssertArgumentException("privateKeySeed", () => Ed25519KeyPair.FromSeed(seed));
        AssertArgumentException("privateKeySeed", () => new CanonicalRequestCredentials(FixtureAccountId, seed));
        AssertArgumentException(
            "privateKeySeed",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: seed,
                method: "post",
                path: "/v1/query",
                timestampMs: 1735000000123,
                nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Fact]
    public void Ed25519SignerSnapshotsTemporaryInputsWithoutMutatingCallerBuffers()
    {
        var seed = FixturePrivateKeySeed.ToArray();
        var seedSnapshot = seed.ToArray();
        var message = Encoding.UTF8.GetBytes("canonical request signer caller-owned message");
        var messageSnapshot = message.ToArray();

        var publicKey = Ed25519Signer.GetPublicKey(seed);
        var publicKeySnapshot = publicKey.ToArray();
        var signature = Ed25519Signer.Sign(message, seed);
        var signatureSnapshot = signature.ToArray();
        var verified = Ed25519Signer.Verify(message, signature, publicKey);

        Assert.True(verified);
        Assert.Equal(seedSnapshot, seed);
        Assert.Equal(messageSnapshot, message);
        Assert.Equal(publicKeySnapshot, publicKey);
        Assert.Equal(signatureSnapshot, signature);
    }

    [Theory]
    [InlineData(0, 32, "signature")]
    [InlineData(63, 32, "signature")]
    [InlineData(65, 32, "signature")]
    [InlineData(64, 0, "publicKey")]
    [InlineData(64, 31, "publicKey")]
    [InlineData(64, 33, "publicKey")]
    public void Ed25519VerifyRejectsInvalidSignatureAndPublicKeyLengths(
        int signatureLength,
        int publicKeyLength,
        string expectedParamName)
    {
        var error = Assert.Throws<ArgumentException>(() => Ed25519Signer.Verify(
            Encoding.UTF8.GetBytes("message"),
            new byte[signatureLength],
            new byte[publicKeyLength]));

        Assert.Equal(expectedParamName, error.ParamName);
    }

    [Fact]
    public void CanonicalRequestSigningRejectsPrivateKeysThatDoNotDeriveAccount()
    {
        var mismatchedSeed = FixturePrivateKeySeed.ToArray();
        mismatchedSeed[0] ^= 0xff;
        var mismatchedAccountId = Ed25519KeyPair.FromSeed(mismatchedSeed)
            .ToAccountAddress()
            .ToI105();

        Assert.NotEqual(FixtureAccountId, mismatchedAccountId);
        AssertArgumentException("accountId", () => new CanonicalRequestCredentials(FixtureAccountId, mismatchedSeed));
        AssertArgumentException(
            "accountId",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: mismatchedSeed,
                method: "post",
                path: "/v1/query",
                timestampMs: 1735000000123,
                nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Fact]
    public void CanonicalRequestAuthAcceptsPositiveTimestampBoundary()
    {
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            timestampMs: 1,
            nonce: "abcdef0123456789abcdef0123456789");
        var message = CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            "post",
            "/v1/query",
            timestampMs: 1,
            nonce: "abcdef0123456789abcdef0123456789");
        var manualHeaders = new CanonicalRequestHeaders(
            FixtureAccountId,
            headers.SignatureBase64,
            1,
            headers.Nonce,
            headers.PublicKeyBase64);

        Assert.Equal(1, headers.TimestampMs);
        Assert.Contains("\n1\n", Encoding.UTF8.GetString(message), StringComparison.Ordinal);
        Assert.Equal(FixtureAccountId, manualHeaders.AccountId);
        Assert.Equal(
            AccountAddress.Parse(FixtureAccountId, AccountAddress.DefaultChainDiscriminant).CanonicalHex,
            manualHeaders.ToDictionary()["X-Iroha-Account"]);
        Assert.Equal("1", manualHeaders.ToDictionary()["X-Iroha-Timestamp-Ms"]);
    }

    [Fact]
    public void EverySignedRequestCarriesItsPublicKeyOutsideTheSignedMessage()
    {
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            FixtureAccountId,
            FixturePrivateKeySeed,
            "GET",
            "/v1/accounts",
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");

        // specs/account_id_commitment.md section 6.3: strict padded base64 of the raw key.
        var dictionary = headers.ToDictionary();
        Assert.Equal(5, dictionary.Count);
        Assert.Equal(FixturePublicKeyBase64, headers.PublicKeyBase64);
        Assert.Equal(FixturePublicKeyBase64, dictionary[CanonicalRequestHeaders.PublicKeyHeaderName]);
        Assert.Equal(44, headers.PublicKeyBase64.Length);

        // The key is not signed: the same signature verifies the message the builder signed.
        var message = CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            "GET",
            "/v1/accounts",
            null,
            ReadOnlySpan<byte>.Empty,
            1735000000123,
            "abcdef0123456789abcdef0123456789");
        Assert.True(Ed25519Signer.Verify(
            message,
            Convert.FromBase64String(headers.SignatureBase64),
            Ed25519Signer.GetPublicKey(FixturePrivateKeySeed)));

        // The bound is MAX_PUBLIC_KEY_PAYLOAD_BYTES (8,258 bytes, 11,012 characters).
        _ = new CanonicalRequestHeaders(
            FixtureAccountId,
            FixtureSignatureBase64,
            1735000000123,
            "abcdef0123456789abcdef0123456789",
            Convert.ToBase64String(new byte[CanonicalRequestHeaders.MaxPublicKeyBytes]));
        Assert.Equal(
            CanonicalRequestHeaders.MaxPublicKeyBase64Length,
            Convert.ToBase64String(new byte[CanonicalRequestHeaders.MaxPublicKeyBytes]).Length);
        foreach (var publicKey in new[]
        {
            "",
            " ",
            Convert.ToBase64String(new byte[CanonicalRequestHeaders.MaxPublicKeyBytes + 1]),
            FixturePublicKeyBase64.TrimEnd('='),
            $" {FixturePublicKeyBase64}",
            FixturePublicKeyBase64.Replace('+', '-').Replace('/', '_'),
            FixturePublicKeyBase64[..20] + "\n" + FixturePublicKeyBase64[20..],
        })
        {
            if (publicKey == FixturePublicKeyBase64)
            {
                continue;
            }

            var error = Assert.ThrowsAny<ArgumentException>(() => new CanonicalRequestHeaders(
                FixtureAccountId,
                FixtureSignatureBase64,
                1735000000123,
                "abcdef0123456789abcdef0123456789",
                publicKey));
            Assert.Equal("publicKeyBase64", error.ParamName);
        }
    }

    [Fact]
    public void CanonicalRequestAuthCannotReplayAcrossSameLabelNetworks()
    {
        var foreignNetworkId = NetworkId.Parse(
            "hash:0E5751C026E543B2E8AB2EB06099DAA1D1E5DF47778F7787FAAB45CDF12FE3A9#6A22");
        var canonical = CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            "GET",
            "/v1/accounts",
            query: "label=same",
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");
        var foreign = CanonicalRequest.BuildSignatureMessage(
            foreignNetworkId,
            "GET",
            "/v1/accounts",
            query: "label=same",
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789");

        Assert.NotEqual(canonical, foreign);
    }

    [Theory]
    [InlineData(-1L)]
    [InlineData(0L)]
    public void CanonicalRequestAuthRejectsNonPositiveTimestamps(long timestampMs)
    {
        Assert.Throws<ArgumentOutOfRangeException>(() => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            timestampMs: timestampMs,
            nonce: "abcdef0123456789abcdef0123456789"));
        Assert.Throws<ArgumentOutOfRangeException>(() => CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            method: "post",
            path: "/v1/query",
            timestampMs: timestampMs,
            nonce: "abcdef0123456789abcdef0123456789"));
        Assert.Throws<ArgumentOutOfRangeException>(() => new CanonicalRequestHeaders(
            FixtureAccountId,
            FixtureSignatureBase64,
            timestampMs,
            "abcdef0123456789abcdef0123456789",
            FixturePublicKeyBase64));
    }

    [Fact]
    public void CanonicalRequestAuthRejectsPaddedAndBlankFields()
    {
        Assert.Throws<ArgumentException>(
            () => new CanonicalRequestCredentials($" {FixtureAccountId}", FixturePrivateKeySeed));
        Assert.Throws<ArgumentException>(
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: $"{FixtureAccountId} ",
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/query",
                nonce: "abcdef0123456789abcdef0123456789"));
        Assert.Throws<ArgumentException>(
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/query",
                nonce: " abcdef0123456789abcdef0123456789 "));
        Assert.Throws<ArgumentException>(
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/query",
                nonce: " "));
        Assert.Throws<ArgumentException>(
            () => CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
                "post",
                "/v1/query",
                timestampMs: 1735000000123,
                nonce: " abcdef0123456789abcdef0123456789 "));
        Assert.Throws<ArgumentException>(
            () => new CanonicalRequestHeaders(
                $" {FixtureAccountId}",
                FixtureSignatureBase64,
                1735000000123,
                "abcdef0123456789abcdef0123456789",
                FixturePublicKeyBase64));
        Assert.Throws<ArgumentException>(
            () => new CanonicalRequestHeaders(
                FixtureAccountId,
                " signature ",
                1735000000123,
                "abcdef0123456789abcdef0123456789",
                FixturePublicKeyBase64));
        Assert.Throws<ArgumentException>(
            () => new CanonicalRequestHeaders(
                FixtureAccountId,
                FixtureSignatureBase64,
                1735000000123,
                " abcdef0123456789abcdef0123456789 ",
                FixturePublicKeyBase64));
    }

    [Fact]
    public void CanonicalRequestAuthRejectsInternalWhitespaceFields()
    {
        AssertArgumentException(
            "accountId",
            () => new CanonicalRequestCredentials(FixtureAccountId.Insert(8, " "), FixturePrivateKeySeed));
        AssertArgumentException(
            "accountId",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId.Insert(8, "\u00A0"),
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/query",
                nonce: "abcdef0123456789abcdef0123456789"));
        AssertArgumentException(
            "method",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: FixturePrivateKeySeed,
                method: "po st",
                path: "/v1/query",
                nonce: "abcdef0123456789abcdef0123456789"));
        AssertArgumentException(
            "path",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/qu ery",
                nonce: "abcdef0123456789abcdef0123456789"));
        AssertArgumentException(
            "nonce",
            () => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
                accountId: FixtureAccountId,
                privateKeySeed: FixturePrivateKeySeed,
                method: "post",
                path: "/v1/query",
                nonce: "abcdef0123456789 abcdef0123456789"));
        AssertArgumentException(
            "method",
            () => CanonicalRequest.BuildMessage("po st", "/v1/query"));
        AssertArgumentException(
            "path",
            () => CanonicalRequest.BuildMessage("post", "/v1/qu ery"));
        AssertArgumentException(
            "nonce",
            () => CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
                "post",
                "/v1/query",
                timestampMs: 1735000000123,
                nonce: "abcdef0123456789\u00A0abcdef0123456789"));
        AssertArgumentException(
            "signatureBase64",
            () => new CanonicalRequestHeaders(
                FixtureAccountId,
                "sig nature",
                1735000000123,
                "abcdef0123456789abcdef0123456789",
                FixturePublicKeyBase64));
        AssertArgumentException(
            "nonce",
            () => new CanonicalRequestHeaders(
                FixtureAccountId,
                FixtureSignatureBase64,
                1735000000123,
                "abcdef0123456789 abcdef0123456789",
                FixturePublicKeyBase64));
    }

    [Theory]
    [InlineData("signature", "base64")]
    [InlineData("AR==", "canonical base64")]
    [InlineData("AA==", "64 bytes")]
    public void CanonicalRequestHeadersRejectMalformedSignatureBase64(
        string signatureBase64,
        string expectedMessage)
    {
        var error = Assert.Throws<ArgumentException>(() => new CanonicalRequestHeaders(
            FixtureAccountId,
            signatureBase64,
            1735000000123,
            "abcdef0123456789abcdef0123456789",
            FixturePublicKeyBase64));

        Assert.Equal("signatureBase64", error.ParamName);
        Assert.Contains(expectedMessage, error.Message);
    }

    [Theory]
    [InlineData("!")]
    [InlineData("abcdef0123456789abcdef012345678")]
    [InlineData("abcdef0123456789abcdef01234567890")]
    [InlineData("ABCDEF0123456789abcdef0123456789")]
    [InlineData("abcdef0123456789abcdef01234567g")]
    [InlineData("abcdef0123456789abcdef01234567-")]
    [InlineData("abcdef0123456789abcdef01234567_")]
    [InlineData("~")]
    public void CanonicalRequestAuthAcceptsPrintableAsciiNonces(string nonce)
    {
        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            FixtureAccountId,
            FixturePrivateKeySeed,
            "GET",
            "/v1/query",
            timestampMs: 1735000000123,
            nonce: nonce);
        var message = CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            "GET",
            "/v1/query",
            timestampMs: 1735000000123,
            nonce: nonce);
        var manualHeaders = new CanonicalRequestHeaders(
            FixtureAccountId,
            headers.SignatureBase64,
            1735000000123,
            nonce,
            headers.PublicKeyBase64);

        Assert.NotEmpty(message);
        Assert.Equal(nonce, headers.Nonce);
        Assert.Equal(nonce, manualHeaders.Nonce);
    }

    [Fact]
    public void CanonicalRequestAuthEnforcesPrintableAsciiNonceBoundary()
    {
        var exact = new string('!', 256);
        var tooLong = exact + "!";

        var headers = CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            FixtureAccountId,
            FixturePrivateKeySeed,
            "GET",
            "/v1/query",
            timestampMs: 1735000000123,
            nonce: exact);
        Assert.Equal(exact, headers.Nonce);
        AssertArgumentException(
            "nonce",
            () => CanonicalRequest.BuildSignatureMessage(
                FixtureNetworkId,
                "GET",
                "/v1/query",
                timestampMs: 1735000000123,
                nonce: tooLong));
        AssertArgumentException(
            "nonce",
            () => new CanonicalRequestHeaders(
                FixtureAccountId,
                FixtureSignatureBase64,
                1735000000123,
                tooLong,
                FixturePublicKeyBase64));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E ")]
    [InlineData("\tsoraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E\n")]
    [InlineData("\u00A0soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E\u00A0")]
    [InlineData("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁ\u001FEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁ\u007FEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("wallet")]
    [InlineData("wallet@")]
    [InlineData("@universal")]
    [InlineData("wallet@bank.universal.extra")]
    [InlineData("Wallet@universal")]
    [InlineData("wallet@Universal")]
    [InlineData("ab--wallet@universal")]
    [InlineData("wallet+admin@universal")]
    [InlineData("wallet@univérsal")]
    [InlineData("0xwallet@universal")]
    [InlineData("0x0a00012022d3c25e96fa1178ae08b3d30081a31a0d09e8f7321b1e015140cd37b332109ca")]
    [InlineData("n753QｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    public void BuildHeadersRejectsNonExactAccountIds(string accountId)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: accountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789"));
        Assert.Throws<ArgumentException>(() => new CanonicalRequestHeaders(
            accountId,
            FixtureSignatureBase64,
            1735000000123,
            "abcdef0123456789abcdef0123456789",
            FixturePublicKeyBase64));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" post")]
    [InlineData("post ")]
    [InlineData("\tpost")]
    [InlineData("post\n")]
    [InlineData("\u00A0post")]
    [InlineData("po st")]
    [InlineData("po\u00A0st")]
    [InlineData("po\u0000st")]
    [InlineData("po\u001Fst")]
    [InlineData("post/get")]
    [InlineData("post:get")]
    [InlineData("post?get")]
    [InlineData("post@get")]
    [InlineData("post,get")]
    [InlineData("post;get")]
    [InlineData("post(get)")]
    [InlineData("post[get]")]
    [InlineData("post\\get")]
    [InlineData("post\"get")]
    [InlineData("post\u007Fget")]
    [InlineData("posté")]
    public void BuildHeadersRejectsNonExactMethods(string method)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: method,
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" /v1/query")]
    [InlineData("/v1/query ")]
    [InlineData("\t/v1/query")]
    [InlineData("/v1/query\n")]
    [InlineData("\u00A0/v1/query")]
    [InlineData("/v1/qu ery")]
    [InlineData("/v1/qu\u00A0ery")]
    [InlineData("/v1\u0000/query")]
    [InlineData("/v1\u001F/query")]
    [InlineData("v1/query")]
    [InlineData("https://evil.example/v1/query")]
    [InlineData("http://evil.example/v1/query")]
    [InlineData("//evil.example/v1/query")]
    [InlineData("/v1/query?admin=1")]
    [InlineData("/v1/query#fragment")]
    [InlineData("/v1/../admin")]
    [InlineData("/v1/%2e%2e/admin")]
    [InlineData("/v1/%2E%2E/admin")]
    [InlineData("/v1/./health")]
    [InlineData("/v1/%2e/health")]
    [InlineData("/v1\\health")]
    [InlineData("/v1/%")]
    [InlineData("/v1/%2")]
    [InlineData("/v1/%GG")]
    [InlineData("/v1/café")]
    public void BuildHeadersRejectsNonExactPaths(string path)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: path,
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" post")]
    [InlineData("post ")]
    [InlineData("po st")]
    [InlineData("po\u0000st")]
    [InlineData("post/get")]
    [InlineData("post:get")]
    [InlineData("post?get")]
    [InlineData("post@get")]
    [InlineData("post,get")]
    [InlineData("post;get")]
    [InlineData("post(get)")]
    [InlineData("post[get]")]
    [InlineData("post\\get")]
    [InlineData("post\"get")]
    [InlineData("post\u007Fget")]
    [InlineData("posté")]
    public void BuildMessageRejectsNonExactMethods(string method)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildMessage(
            method: method,
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}")));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" /v1/query")]
    [InlineData("/v1/query ")]
    [InlineData("/v1/qu ery")]
    [InlineData("/v1\u0000/query")]
    [InlineData("v1/query")]
    [InlineData("https://evil.example/v1/query")]
    [InlineData("http://evil.example/v1/query")]
    [InlineData("//evil.example/v1/query")]
    [InlineData("/v1/query?admin=1")]
    [InlineData("/v1/query#fragment")]
    [InlineData("/v1/../admin")]
    [InlineData("/v1/%2e%2e/admin")]
    [InlineData("/v1/%2E%2E/admin")]
    [InlineData("/v1/./health")]
    [InlineData("/v1/%2e/health")]
    [InlineData("/v1\\health")]
    [InlineData("/v1/%")]
    [InlineData("/v1/%2")]
    [InlineData("/v1/%GG")]
    [InlineData("/v1/café")]
    public void BuildMessageRejectsNonExactPaths(string path)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildMessage(
            method: "post",
            path: path,
            body: Encoding.UTF8.GetBytes("{}")));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" abcdef0123456789abcdef0123456789")]
    [InlineData("abcdef0123456789abcdef0123456789 ")]
    [InlineData("\tabcdef0123456789abcdef0123456789")]
    [InlineData("abcdef0123456789abcdef0123456789\n")]
    [InlineData("\u00A0abcdef0123456789abcdef0123456789")]
    [InlineData("abcdef0123456789abcdef0123456789\u00A0")]
    [InlineData("abcdef0123456789 abcdef0123456789")]
    [InlineData("abcdef0123456789\u00A0abcdef0123456789")]
    [InlineData("abcdef0123456789\u0000abcdef0123456789")]
    [InlineData("abcdef0123456789\u001Fabcdef0123456789")]
    [InlineData("abcdef0123456789\u007Fabcdef0123456789")]
    public void BuildHeadersRejectsNonExactCallerProvidedNonces(string nonce)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildHeaders(
            FixtureNetworkId,
            accountId: FixtureAccountId,
            privateKeySeed: FixturePrivateKeySeed,
            method: "post",
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: nonce));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" abcdef0123456789abcdef0123456789")]
    [InlineData("abcdef0123456789abcdef0123456789 ")]
    [InlineData("abcdef0123456789 abcdef0123456789")]
    [InlineData("abcdef0123456789\u0000abcdef0123456789")]
    [InlineData("abcdef0123456789\u001Fabcdef0123456789")]
    [InlineData("abcdef0123456789\u007Fabcdef0123456789")]
    [InlineData("abcdef0123456789éabcdef0123456789")]
    public void BuildSignatureMessageRejectsNonExactCallerProvidedNonces(string nonce)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            method: "post",
            path: "/v1/query",
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: nonce));
    }

    [Theory]
    [InlineData(" post", "/v1/query")]
    [InlineData("post ", "/v1/query")]
    [InlineData("post", " /v1/query")]
    [InlineData("post", "/v1/query ")]
    [InlineData("po st", "/v1/query")]
    [InlineData("post/get", "/v1/query")]
    [InlineData("post:get", "/v1/query")]
    [InlineData("post?get", "/v1/query")]
    [InlineData("post@get", "/v1/query")]
    [InlineData("post,get", "/v1/query")]
    [InlineData("post;get", "/v1/query")]
    [InlineData("post(get)", "/v1/query")]
    [InlineData("post[get]", "/v1/query")]
    [InlineData("post\\get", "/v1/query")]
    [InlineData("post\"get", "/v1/query")]
    [InlineData("post\u007Fget", "/v1/query")]
    [InlineData("posté", "/v1/query")]
    [InlineData("post", "/v1/qu ery")]
    [InlineData("po\u0000st", "/v1/query")]
    [InlineData("post", "/v1\u0000/query")]
    [InlineData("post", "v1/query")]
    [InlineData("post", "https://evil.example/v1/query")]
    [InlineData("post", "http://evil.example/v1/query")]
    [InlineData("post", "//evil.example/v1/query")]
    [InlineData("post", "/v1/query?admin=1")]
    [InlineData("post", "/v1/query#fragment")]
    [InlineData("post", "/v1/../admin")]
    [InlineData("post", "/v1/%2e%2e/admin")]
    [InlineData("post", "/v1/%2E%2E/admin")]
    [InlineData("post", "/v1/./health")]
    [InlineData("post", "/v1/%2e/health")]
    [InlineData("post", "/v1\\health")]
    [InlineData("post", "/v1/%")]
    [InlineData("post", "/v1/%2")]
    [InlineData("post", "/v1/%GG")]
    [InlineData("post", "/v1/café")]
    public void BuildSignatureMessageRejectsNonExactMethodsAndPaths(string method, string path)
    {
        Assert.Throws<ArgumentException>(() => CanonicalRequest.BuildSignatureMessage(
            FixtureNetworkId,
            method: method,
            path: path,
            body: Encoding.UTF8.GetBytes("{}"),
            timestampMs: 1735000000123,
            nonce: "abcdef0123456789abcdef0123456789"));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E ")]
    [InlineData("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁ\u001FEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("wallet@bank.universal.extra")]
    [InlineData("Wallet@universal")]
    [InlineData("wallet@univérsal")]
    [InlineData("ab--wallet@universal")]
    [InlineData("0x0a00012022d3c25e96fa1178ae08b3d30081a31a0d09e8f7321b1e015140cd37b332109ca")]
    [InlineData("n753QｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    public void CanonicalRequestCredentialsRejectsNonExactAccountIds(string accountId)
    {
        Assert.Throws<ArgumentException>(() => new CanonicalRequestCredentials(accountId, FixturePrivateKeySeed));
    }

    private static void AssertArgumentException(string paramName, Action action)
    {
        var exception = Assert.Throws<ArgumentException>(action);
        Assert.Equal(paramName, exception.ParamName);
    }
}
