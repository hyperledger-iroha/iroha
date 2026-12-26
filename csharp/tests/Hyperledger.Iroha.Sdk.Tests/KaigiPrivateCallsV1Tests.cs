using System.Text;
using System.Text.Json.Nodes;
using Hyperledger.Iroha.Kaigi;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>Private Kaigi proving over the fixture that every SDK shares. A missing native export fails.</summary>
public sealed class KaigiPrivateCallsV1Tests
{
    private static readonly JsonNode Fixture = JsonNode.Parse(File.ReadAllBytes(RepositoryFile("fixtures/kaigi/private_proofs_v1.json")))!;
    private static readonly NetworkId Network = NetworkId.FromBytes(Hex(Text("network_id")));
    private static readonly KaigiId Call = new(Text("domain_id"), Text("call_name"));
    private static readonly string Host = Text("host_id");
    private static readonly string Participant = Text("participant_id");
    private static readonly ulong DurationMs = Number("duration_ms");
    private static readonly ulong BilledGas = Number("billed_gas");
    private static readonly ulong EndedAtMs = Number("ended_at_ms");

    public static TheoryData<string> Cases => new() { "create", "join", "leave", "end", "usage" };

    [Theory]
    [MemberData(nameof(Cases))]
    public void StatementOutputsAndProofMatchTheSharedFixture(string name)
    {
        var statement = Statement(name);
        Assert.Equal(Convert.FromBase64String(Text(Case(name), "statement")), statement.Frame);
        using var blinding = Blinding(name);
        Assert.Equal(Outputs(name), KaigiProofsV1.Derive(statement, blinding));
        KaigiProofsV1.Verify(statement, new KaigiProofArtifactsV1(Outputs(name), Proof(name)), KeyHash(name));
        var hashes = KaigiProofsV1.VerifyingKeyHashes();
        Assert.Equal(KeyHash("join"), hashes.Authorization);
        Assert.Equal(KeyHash("usage"), hashes.Usage);
    }

    [Theory]
    [MemberData(nameof(Cases))]
    public void BuilderReturnsTheFixtureInstructionAroundAFreshProof(string name)
    {
        using var blinding = Blinding(name);
        var built = Build(name, blinding);
        // The proof is randomized; every other byte is fixed.
        var (proof, pinned) = ReplaceProof(built, Proof(name));
        Assert.Equal(Convert.FromBase64String(Text(Case(name), "instruction")), pinned.EncodeInstructionBox(Host));
        Assert.NotEqual(Proof(name), proof);
        KaigiProofsV1.Verify(Statement(name), new KaigiProofArtifactsV1(Outputs(name), proof), KeyHash(name));
        if (Environment.GetEnvironmentVariable("IROHA_KAIGI_PROOF_OUTPUT_DIR") is { } output)
            File.WriteAllBytes(Path.Combine(output, $"csharp-{name}.norito"), built.EncodeInstructionBox(Host));
    }

    [Fact]
    public void EveryFixtureNegativeIsRefusedWithItsCode()
    {
        var negatives = Fixture["negatives"]!.AsArray();
        Assert.True(negatives.Count >= 40);
        foreach (var negative in negatives)
        {
            var name = Text(negative!, "case");
            byte[] Part(string key, byte[] original) => negative![key] is { } value ? Convert.FromBase64String(value.GetValue<string>()) : original;
            var refused = Assert.Throws<KaigiProofExceptionV1>(() => KaigiProofNativeV1.Verify(
                Part("statement", Convert.FromBase64String(Text(Case(name), "statement"))),
                [.. Part("outputs", Outputs(name).ToBytes()), .. Part("proof", Proof(name))],
                Part("key_hash", KeyHash(name))));
            Assert.True(negative!["code"]!.GetValue<int>() == (int)refused.Code, $"{name}/{negative["name"]}: {refused.Code} {refused.Message}");
            Assert.NotEmpty(refused.Message);
        }
    }

    [Fact]
    public void BlindingsAreOwnedRedactedAndCleared()
    {
        using var first = KaigiBlindingV1.Generate();
        using var second = KaigiBlindingV1.Generate();
        var copy = first.ExportCopy();
        Assert.Equal(32, copy.Length);
        Assert.NotEqual(copy, second.ExportCopy());
        Assert.Equal("KaigiBlindingV1([REDACTED])", first.ToString());
        using var restored = new KaigiBlindingV1(copy);
        Array.Clear(copy);
        Assert.Equal(first.ExportCopy(), restored.ExportCopy());
        var owned = first.Borrow(static bytes => bytes);
        first.Dispose();
        Assert.Equal(new byte[32], owned);
        Assert.Throws<ObjectDisposedException>(() => first.ExportCopy());
        Assert.Throws<ObjectDisposedException>(() => KaigiProofsV1.Prove(Statement("create"), first));
        foreach (var size in new[] { 0, 31, 33 })
            Refused(KaigiProofErrorCodeV1.InvalidInput, () => new KaigiBlindingV1(new byte[size]));
    }

    [Theory]
    [InlineData((byte)0x00)]
    [InlineData((byte)0xff)]
    public void NativeCodeRefusesAnUnusableBlinding(byte value)
    {
        using var blinding = new KaigiBlindingV1(Enumerable.Repeat(value, 32).ToArray());
        Refused(KaigiProofErrorCodeV1.InvalidInput, () => KaigiProofsV1.Derive(Statement("create"), blinding));
    }

    [Theory]
    [InlineData("leave", "activeCommitment")]
    [InlineData("end", "hostCommitment")]
    [InlineData("usage", "hostCommitment")]
    public void AWrongBlindingFailsBeforeProving(string name, string stored)
    {
        using var wrong = new KaigiBlindingV1(Hex(Text("wrong_blinding")));
        Assert.Contains(stored, Refused(KaigiProofErrorCodeV1.BlindingMismatch, () => Build(name, wrong)).Message);
    }

    [Fact]
    public void StateThatCannotSupportTheActionIsRefused()
    {
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiStatementV1.Join(Joined()));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiStatementV1.Leave(State(Participant, 1)));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiStatementV1.HostEnd(Joined()));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiStatementV1.Usage(Joined(), 1, 0));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiStatementV1.HostEnd(State(Host, 0)));
        Assert.Throws<ArgumentException>(() => new KaigiCallStateV1(Network, Call, Host, Host, 0, new byte[32], 0));
    }

    [Fact]
    public void ParticipationBecomesCallState()
    {
        var joined = Read(Participation());
        Assert.Equal(KaigiStatementV1.Leave(Joined()), KaigiStatementV1.Leave(joined));
        Assert.Equal(Joined().SegmentIndex, joined.SegmentIndex);
        Assert.False(joined.IsHost);
        var invited = Participation();
        invited.Remove("host_account_id");
        invited.Remove("active_commitment_hex");
        Assert.Equal(Statement("join"), KaigiStatementV1.Join(Read(invited, Host)));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => Read(invited));
        Refused(KaigiProofErrorCodeV1.InvalidStatement, () => Read(Participation(), Text("successor_id")));
        foreach (var (field, value) in new (string, JsonNode?)[]
            { ("status", "ended"), ("privacy_mode", "transparent"), ("sequence", null), ("segments_recorded", 4_294_967_296),
              ("roster_root_hex", string.Concat(Enumerable.Repeat("AB", 32))) })
        {
            var changed = Participation();
            changed[field] = value;
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => Read(changed));
        }
        foreach (var text in new[] { "[]", "{" })
            Refused(KaigiProofErrorCodeV1.InvalidStatement, () => KaigiCallStateV1.FromParticipation(Network, Encoding.UTF8.GetBytes(text)));
    }

    [Fact]
    public void StaleRejectionsAreARetrySignal()
    {
        Assert.Same(KaigiStaleStateV1.RosterRoot, KaigiStaleStateV1.FromRejection($"Invalid: {Text("stale_roster_root_error")}."));
        var failure = new InvalidOperationException("submission failed", new InvalidOperationException(Text("stale_usage_context_error")));
        Assert.Same(KaigiStaleStateV1.UsageContext, KaigiStaleStateV1.FromRejection(failure));
        Assert.Null(KaigiStaleStateV1.FromRejection("proof verification failed"));
    }

    private static KaigiProofExceptionV1 Refused(KaigiProofErrorCodeV1 code, Func<object> action)
    {
        var refused = Assert.Throws<KaigiProofExceptionV1>(action);
        Assert.Equal(code, refused.Code);
        return refused;
    }

    private static KaigiStatementV1 Statement(string name) => name switch
    {
        "create" => KaigiStatementV1.HostCreate(Network, Call, Host),
        "join" => KaigiStatementV1.Join(State(Participant, Number("participation_sequence"))),
        "leave" => KaigiStatementV1.Leave(Joined()),
        "end" => KaigiStatementV1.HostEnd(Hosting()),
        _ => KaigiStatementV1.Usage(Hosting(), DurationMs, BilledGas),
    };

    private static TransactionInstruction Build(string name, KaigiBlindingV1 blinding) => name switch
    {
        "create" => KaigiPrivateCallsV1.Create(Network, Call, Host, blinding),
        "join" => KaigiPrivateCallsV1.Join(State(Participant, Number("participation_sequence")), blinding),
        "leave" => KaigiPrivateCallsV1.Leave(Joined(), blinding, Text("successor_id")),
        "end" => KaigiPrivateCallsV1.End(Hosting(), blinding, EndedAtMs),
        _ => KaigiPrivateCallsV1.RecordUsage(Hosting(), blinding, DurationMs, BilledGas),
    };

    /// <summary>Split an instruction into its proof and the same instruction around another proof.</summary>
    private static (byte[] Proof, TransactionInstruction Pinned) ReplaceProof(TransactionInstruction instruction, byte[] proof)
    {
        KaigiAuthorizationArtifactsV1 Swap(KaigiAuthorizationArtifactsV1? value) => new(value!.Commitment, value.Nullifier, value.RosterRoot, proof);
        return instruction switch
        {
            CreateKaigiInstruction create => (create.Authorization!.Proof, new CreateKaigiInstruction(create.Call, Swap(create.Authorization))),
            JoinKaigiInstruction join => (join.Authorization!.Proof, new JoinKaigiInstruction(join.CallId, join.Participant, Swap(join.Authorization))),
            LeaveKaigiInstruction leave => (leave.Authorization!.Proof, new LeaveKaigiInstruction(leave.CallId, leave.Participant, Swap(leave.Authorization))),
            EndKaigiInstruction end => (end.Authorization!.Proof, new EndKaigiInstruction(end.CallId, end.EndedAtMs, Swap(end.Authorization))),
            RecordKaigiUsageInstruction usage => (usage.Authorization!.Proof, new RecordKaigiUsageInstruction(
                usage.CallId, usage.DurationMs, usage.BilledGas, new KaigiUsageArtifactsV1(usage.Authorization.UsageCommitment, proof))),
            _ => throw new InvalidOperationException("Unexpected Kaigi instruction."),
        };
    }

    private static KaigiCallStateV1 State(string subject, ulong sequence, string? commitment = null) => new(
        Network, Call, Host, subject, sequence, Hex(Text(Case("end"), "pre_roster_root")), (uint)Number("segment_index"),
        commitment is null ? null : new KaigiAuthorizationScalarV1(Hex(commitment)));
    private static KaigiCallStateV1 Joined() => State(Participant, Number("participation_sequence"), Text(Case("join"), "commitment"));
    private static KaigiCallStateV1 Hosting() => State(Host, 0, Text(Case("create"), "commitment"));
    private static KaigiCallStateV1 Read(JsonObject participation, string? host = null) =>
        KaigiCallStateV1.FromParticipation(Network, Encoding.UTF8.GetBytes(participation.ToJsonString()), host);
    private static JsonObject Participation() => new()
    {
        ["call_id"] = Call.ToString(), ["privacy_mode"] = "private", ["status"] = "active", ["expires_at_ms"] = 1,
        ["is_host"] = false, ["active"] = true, ["admission_granted"] = false, ["original_account_id"] = Participant,
        ["host_account_id"] = Host, ["sequence"] = Number("participation_sequence"),
        ["active_commitment_hex"] = Text(Case("join"), "commitment"),
        ["roster_root_hex"] = Text(Case("end"), "pre_roster_root"), ["segments_recorded"] = Number("segment_index"),
    };

    private static KaigiBlindingV1 Blinding(string name) => new(Hex(Text(name is "join" or "leave" ? "participant_blinding" : "host_blinding")));
    private static byte[] KeyHash(string name) => Hex(Text(name == "usage" ? "usage_key_hash" : "authorization_key_hash"));
    private static byte[] Proof(string name) => Convert.FromBase64String(Text(Case(name), "proof"));
    private static KaigiProofOutputsV1 Outputs(string name) => new(
        new KaigiAuthorizationScalarV1(Hex(Text(Case(name), "commitment"))),
        new KaigiAuthorizationScalarV1(Hex(Text(Case(name), "nullifier"))), Hex(Text(Case(name), "pre_roster_root")));
    private static JsonNode Case(string name) => Fixture["cases"]!.AsArray().Single(item => Text(item!, "name") == name)!;
    private static string Text(string key) => Text(Fixture, key);
    private static string Text(JsonNode holder, string key) => holder[key]!.GetValue<string>();
    private static ulong Number(string key) => Fixture[key]!.GetValue<ulong>();
    private static byte[] Hex(string value) => Convert.FromHexString(value);
    private static string RepositoryFile(string relative)
    {
        for (var directory = new DirectoryInfo(AppContext.BaseDirectory); directory is not null; directory = directory.Parent)
            if (File.Exists(Path.Combine(directory.FullName, "Cargo.toml"))) return Path.Combine(directory.FullName, relative);
        throw new InvalidOperationException("Kaigi fixture tests require the repository checkout.");
    }
}
