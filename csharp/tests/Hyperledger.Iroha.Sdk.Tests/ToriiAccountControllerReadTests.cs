using System.Text.Json;
using Hyperledger.Iroha.Torii;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>The three-state account <c>controller</c> of spec 7.1 on the exact account read.</summary>
public sealed class ToriiAccountControllerReadTests
{
    private const string AccountPrefix = "{\"account_id\":\"acct\",\"opaque_ids\":[],\"controller\":";

    private static ToriiAccountReadResponse Read(string controllerJson) =>
        JsonSerializer.Deserialize(
            AccountPrefix + controllerJson + "}",
            ToriiJsonSerializerContext.Default.ToriiAccountReadResponse)!;

    [Fact]
    public void AcceptsExactlyTheThreeStates()
    {
        var recorded = Read("{\"status\":\"recorded\",\"record\":{\"Single\":\"ed0120AB\"}}").Controller;
        Assert.Equal(ToriiAccountControllerRead.RecordedStatus, recorded.Status);
        Assert.Equal("{\"Single\":\"ed0120AB\"}", recorded.Record!.Value.GetRawText());

        var absent = Read("{\"status\":\"absent\"}").Controller;
        Assert.Same(ToriiAccountControllerRead.Absent, absent);
        Assert.Null(absent.Record);

        var tooLarge = Read("{\"status\":\"too_large\"}").Controller;
        Assert.Same(ToriiAccountControllerRead.TooLarge, tooLarge);
        Assert.Null(tooLarge.Record);
    }

    [Theory]
    [InlineData("null")]
    [InlineData("{}")]
    [InlineData("{\"status\":\"recorded\"}")]
    [InlineData("{\"status\":\"recorded\",\"record\":null}")]
    [InlineData("{\"status\":\"absent\",\"record\":null}")]
    [InlineData("{\"status\":\"too_large\",\"record\":null}")]
    [InlineData("{\"status\":\"absent\",\"record\":{\"Single\":\"ed0120AB\"}}")]
    [InlineData("{\"status\":\"too_large\",\"record\":{\"Single\":\"ed0120AB\"}}")]
    [InlineData("{\"status\":\"unknown\"}")]
    [InlineData("{\"status\":\"Absent\"}")]
    [InlineData("{\"status\":1}")]
    [InlineData("{\"status\":\"absent\",\"extra\":0}")]
    [InlineData("{\"status\":\"absent\",\"status\":\"absent\"}")]
    [InlineData("\"absent\"")]
    public void RefusesEveryOtherShape(string controllerJson)
    {
        Assert.Throws<JsonException>(() => Read(controllerJson));
    }

    [Fact]
    public void ControllerIsRequired()
    {
        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize(
            "{\"account_id\":\"acct\",\"opaque_ids\":[]}",
            ToriiJsonSerializerContext.Default.ToriiAccountReadResponse));
    }

    [Fact]
    public void WritesTheExactJsonOfEachState()
    {
        using var record = JsonDocument.Parse("{\"Single\":\"ed0120AB\"}");
        Assert.Equal(
            "{\"status\":\"recorded\",\"record\":{\"Single\":\"ed0120AB\"}}",
            JsonSerializer.Serialize(
                ToriiAccountControllerRead.Recorded(record.RootElement),
                ToriiJsonSerializerContext.Default.ToriiAccountControllerRead));
        Assert.Equal(
            "{\"status\":\"absent\"}",
            JsonSerializer.Serialize(
                ToriiAccountControllerRead.Absent,
                ToriiJsonSerializerContext.Default.ToriiAccountControllerRead));
        Assert.Equal(
            "{\"status\":\"too_large\"}",
            JsonSerializer.Serialize(
                ToriiAccountControllerRead.TooLarge,
                ToriiJsonSerializerContext.Default.ToriiAccountControllerRead));
        using var jsonNull = JsonDocument.Parse("null");
        Assert.Throws<ArgumentException>(() => ToriiAccountControllerRead.Recorded(jsonNull.RootElement));
    }
}
