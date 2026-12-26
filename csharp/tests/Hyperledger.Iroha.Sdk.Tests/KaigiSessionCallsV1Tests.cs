using System.Text;
using System.Text.Json.Nodes;
using Hyperledger.Iroha.Kaigi;
using Hyperledger.Iroha.Numeric;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>Typed-call instructions and vouchers over the fixture that every SDK shares. A missing native export fails.</summary>
public sealed class KaigiSessionCallsV1Tests
{
    private static readonly JsonNode Fixture = JsonNode.Parse(File.ReadAllBytes(RepositoryFile("fixtures/kaigi/session_instructions_v1.json")))!;
    private static readonly NetworkId Network = NetworkId.FromBytes(Hex(Text("network_id")));
    private static readonly KaigiId CallId = new(Text("domain_id"), Text("call_name"));
    private static readonly KaigiCallInstanceV1 Call = new(Network, CallId, Hex(Text("instance")));
    private static readonly string Payer = Text("payer_id");
    private static readonly byte[] VoucherPublicKey = Hex(Text("voucher_public_key"));

    [Fact]
    public void BuildersEncodeTheFixtureInstructions()
    {
        using var key = VoucherKey();
        var built = new (string Name, TransactionInstruction Instruction)[]
        {
            ("setMediaKey", KaigiSessionCallsV1.SetMediaKey(CallId, KaigiMediaKeyIdV1.Of(Text("media_public_key")))),
            ("withdrawMediaKey", KaigiSessionCallsV1.WithdrawMediaKey(CallId)),
            ("setTariff", KaigiSessionCallsV1.SetTariff(CallId, Tariff())),
            ("fundUsage", KaigiSessionCallsV1.FundUsage(Call, Tariff(), key, Text("deposit"))),
            ("topUpUsage", KaigiSessionCallsV1.TopUpUsage(Call, Tariff(), key, Text("top_up"))),
            ("claimUsage", KaigiSessionCallsV1.ClaimUsage(Call, Voucher(), VoucherPublicKey)),
            ("refundUsage", KaigiSessionCallsV1.RefundUsage(CallId, Payer)),
            ("prune", KaigiSessionCallsV1.Prune(CallId)),
        };
        var cases = Items("instructions");
        Assert.Equal(cases.Select(item => Text(item, "name")), built.Select(item => item.Name));
        foreach (var (item, (name, instruction)) in cases.Zip(built))
        {
            Assert.Equal(Text(item, "wire_id"), instruction.WireId);
            Assert.True(Base64(Text(item, "instruction")).AsSpan().SequenceEqual(instruction.EncodeInstructionBox(Payer)), name);
        }
    }

    [Fact]
    public void MediaKeyIdsComeFromTheCompletePublicKey()
    {
        var id = KaigiMediaKeyIdV1.Of(Text("media_public_key"));
        Assert.Equal(Hex(Text("media_key_id")), id.Bytes);
        Assert.Equal(new KaigiMediaKeyIdV1(id.Bytes), id);
        foreach (var invalid in new[] { "", "not a key", Text("media_public_key").ToLowerInvariant() })
            Refused(KaigiProofErrorCodeV1.InvalidInput, () => KaigiMediaKeyIdV1.Of(invalid));
        Assert.Throws<ArgumentException>(() => new KaigiMediaKeyIdV1(new byte[32]));
    }

    [Fact]
    public void VouchersMatchTheSharedDigestSignatureAndFrame()
    {
        var body = Body();
        Assert.Equal(Base64(Text("voucher_body")), body.Frame);
        Assert.Equal(Hex(Text("voucher_digest")), body.SigningDigest());
        using var key = VoucherKey();
        var voucher = key.Sign(body);
        Assert.Equal(body, voucher.Body);
        Assert.Equal(Hex(Text("voucher_signature")), voucher.Signature);
        Assert.Equal(Base64(Text("voucher")), voucher.Frame);
        Assert.Equal(voucher, KaigiUsageVoucherV1.FromFrame(voucher.Frame));
        voucher.Verify(VoucherPublicKey);
    }

    [Fact]
    public void EveryFixtureVoucherNegativeIsRefusedWithItsCode()
    {
        var negatives = Items("voucher_negatives");
        Assert.True(negatives.Length >= 11);
        foreach (var negative in negatives)
        {
            var frame = negative["voucher"] is { } voucher ? Base64(voucher.GetValue<string>()) : Base64(Text("voucher"));
            var key = negative["voucher_key"] is { } changed ? Hex(changed.GetValue<string>()) : VoucherPublicKey;
            var refused = Assert.Throws<KaigiProofExceptionV1>(() => KaigiUsageVoucherV1.FromFrame(frame).Verify(key));
            Assert.True(negative["code"]!.GetValue<int>() == (int)refused.Code, $"{negative["name"]}: {refused.Code} {refused.Message}");
            Assert.NotEmpty(refused.Message);
        }
        var claims = Items("claim_negatives");
        Assert.NotEmpty(claims);
        foreach (var negative in claims)
        {
            var voucher = KaigiUsageVoucherV1.FromFrame(Base64(Text(negative, "voucher")));
            voucher.Verify(VoucherPublicKey);
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiSessionCallsV1.ClaimUsage(Call, voucher, VoucherPublicKey));
        }
        var valid = Base64(Text("voucher"));
        foreach (var size in new[] { 0, 39, 40, valid.Length - 1 })
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiUsageVoucherV1.FromFrame(valid.AsSpan(0, size)));
    }

    [Fact]
    public void ClaimsNeedTheKeyOfTheDeposit()
    {
        using var other = KaigiVoucherKeyV1.Generate();
        Refused(KaigiProofErrorCodeV1.ProofRejected, () => KaigiSessionCallsV1.ClaimUsage(Call, Voucher(), other.PublicKey));
    }

    [Fact]
    public void ValuesThatTheLedgerAlwaysRefusesAreRefusedLocally()
    {
        foreach (var window in Items("refused_claim_windows_ms"))
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => Tariff(window: window.GetValue<ulong>()));
        foreach (var price in Items("refused_prices"))
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => Tariff(price: price.GetValue<string>()));
        _ = Tariff(window: KaigiTariffV1.ClaimWindowMinMs);
        _ = Tariff(window: KaigiTariffV1.ClaimWindowMaxMs);
        using var key = VoucherKey();
        foreach (var amount in Items("refused_deposits"))
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiSessionCallsV1.FundUsage(Call, Tariff(), key, amount.GetValue<string>()));
        foreach (var amount in Items("refused_top_ups"))
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiSessionCallsV1.TopUpUsage(Call, Tariff(), key, amount.GetValue<string>()));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => new KaigiUsageVoucherBodyV1(Call, Payer, 0, 0));
        Assert.Throws<NumericV1.NumericException>(() => Tariff(price: "0.250"));
        Assert.Throws<ArgumentException>(() => new KaigiCallInstanceV1(Network, CallId, new byte[32]));
    }

    [Theory]
    [InlineData("0.25", "0.25", "0.249")]
    [InlineData("9.5", "10", "9.49")]
    [InlineData("3", "3.1", "2.9")]
    public void DepositsAreComparedWithThePriceAsDecimals(string price, string covered, string tooLow)
    {
        using var key = VoucherKey();
        _ = KaigiSessionCallsV1.FundUsage(Call, Tariff(price), key, covered);
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiSessionCallsV1.FundUsage(Call, Tariff(price), key, tooLow));
    }

    [Fact]
    public void VoucherKeysAreOwnedRedactedAndCleared()
    {
        var key = VoucherKey();
        Assert.Equal(VoucherPublicKey, key.PublicKey);
        Assert.Equal("KaigiVoucherKeyV1([REDACTED])", key.ToString());
        Assert.Equal(Hex(Text("voucher_seed")), key.ExportCopy());
        var owned = key.Borrow(static bytes => bytes);
        key.Dispose();
        Assert.Equal(new byte[32], owned);
        Assert.Throws<ObjectDisposedException>(() => key.Sign(Body()));
        using var first = KaigiVoucherKeyV1.Generate();
        using var second = KaigiVoucherKeyV1.Generate();
        Assert.NotEqual(first.PublicKey, second.PublicKey);
        Refused(KaigiProofErrorCodeV1.InvalidInput, () => new KaigiVoucherKeyV1(new byte[31]));
    }

    [Fact]
    public void ToriiAnswersCarryWhatAMemberNeedsToPay()
    {
        var view = CallView();
        Assert.Equal("active", view.Status);
        Assert.Equal(Tariff(), view.Tariff);
        Assert.Equal(Call, view.CallInstance());
        var paying = Participation();
        Assert.Equal(Call, paying.CallInstance());
        var answered = Fixture["reads"]!["participation"]!["deposit"]!;
        var deposit = paying.Deposit!;
        Assert.Equal(Number("voucher_serial"), deposit.Serial);
        Assert.Equal(VoucherPublicKey, deposit.VoucherPublicKey);
        Assert.Equal(Text("deposit"), deposit.Funded);
        Assert.Equal(Text(answered, "paid"), deposit.Paid);
        Assert.Equal(answered["claimed_ms"]!.GetValue<ulong>(), deposit.ClaimedMs);
        Assert.Equal(0UL, deposit.MeteredMs);
        Assert.Equal(answered["present_since_ms"]!.GetValue<ulong>(), deposit.PresentSinceMs);
        Assert.Null(deposit.DepartedAtMs);

        var left = answered.DeepClone();
        left["present_since_ms"] = null;
        left["departed_at_ms"] = 1_700_000_002_000;
        var departed = Participation(answer => answer["deposit"] = left).Deposit!;
        Assert.Null(departed.PresentSinceMs);
        Assert.Equal(1_700_000_002_000UL, departed.DepartedAtMs);
    }

    [Fact]
    public void ACallWithoutAnInstanceIsNotATypedCall()
    {
        var view = CallView(static answer => { answer.Remove("instance_hex"); answer.Remove("tariff"); });
        var member = Participation(static answer => { answer.Remove("instance_hex"); answer.Remove("deposit"); });
        Assert.Null(view.Tariff);
        Assert.Null(member.Deposit);
        foreach (var read in new Func<KaigiCallInstanceV1>[] { view.CallInstance, member.CallInstance })
        {
            var refused = Assert.Throws<KaigiProofExceptionV1>(() => read());
            Assert.Equal(KaigiProofErrorCodeV1.InvalidStatement, refused.Code);
            Assert.Equal("the call is not a typed call", refused.Message);
        }
    }

    [Fact]
    public void EveryAlteredToriiAnswerIsRefused()
    {
        var negatives = Fixture["reads"]!["negatives"]!.AsArray();
        Assert.Equal(20, negatives.Count);
        foreach (var negative in negatives.Select(static item => item!))
        {
            void Change(JsonObject answer) => answer[Text(negative, "field")] = negative["value"]!.DeepClone();
            Refused(KaigiProofErrorCodeV1.InvalidStatement,
                () => Text(negative, "read") == "call" ? CallView(Change) : Participation(Change));
        }
    }

    private static KaigiCallViewV1 CallView(Action<JsonObject>? change = null) => new(Network, CallId, Answer("call", change));
    private static KaigiParticipationV1 Participation(Action<JsonObject>? change = null) =>
        new(Network, CallId, Payer, Answer("participation", change));
    private static byte[] Answer(string read, Action<JsonObject>? change)
    {
        var answer = Fixture["reads"]![read]!.DeepClone().AsObject();
        change?.Invoke(answer);
        return Encoding.UTF8.GetBytes(answer.ToJsonString());
    }

    private static void Refused(KaigiProofErrorCodeV1 code, Func<object> action) =>
        Assert.Equal(code, Assert.Throws<KaigiProofExceptionV1>(action).Code);

    private static KaigiTariffV1 Tariff(string? price = null, ulong? window = null) => new(
        Text("asset_definition_id"), price ?? Text("price_per_minute"), window ?? Number("claim_window_ms"));
    private static KaigiVoucherKeyV1 VoucherKey() => new(Hex(Text("voucher_seed")));
    private static KaigiUsageVoucherBodyV1 Body() => new(Call, Payer, Number("voucher_serial"), Number("voucher_cumulative_ms"));
    private static KaigiUsageVoucherV1 Voucher() => KaigiUsageVoucherV1.FromFrame(Base64(Text("voucher")));
    private static JsonNode[] Items(string key) => [.. Fixture[key]!.AsArray().Select(static item => item!)];
    private static string Text(string key) => Text(Fixture, key);
    private static string Text(JsonNode holder, string key) => holder[key]!.GetValue<string>();
    private static ulong Number(string key) => Fixture[key]!.GetValue<ulong>();
    private static byte[] Hex(string value) => Convert.FromHexString(value);
    private static byte[] Base64(string value) => Convert.FromBase64String(value);
    private static string RepositoryFile(string relative)
    {
        for (var directory = new DirectoryInfo(AppContext.BaseDirectory); directory is not null; directory = directory.Parent)
            if (File.Exists(Path.Combine(directory.FullName, "Cargo.toml"))) return Path.Combine(directory.FullName, relative);
        throw new InvalidOperationException("Kaigi fixture tests require the repository checkout.");
    }
}
