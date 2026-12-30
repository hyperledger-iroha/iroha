using System.Buffers.Binary;
using System.Text;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Queries;

namespace Hyperledger.Iroha.Sdk.Tests;

public sealed class SignedIterableQueryBuilderTests
{
    private const string FixtureSeedHex = "616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032";
    private const string FixtureAccountId = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
    private const string FixtureNetworkIdLiteral = "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0";
    private const string FixtureAssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    private static readonly NetworkId FixtureNetworkId = NetworkId.Parse(FixtureNetworkIdLiteral);

    [Fact]
    public void BuildSignedEncodesZeroPayloadIterableQueries()
    {
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindDomains().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 0,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindAccounts().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 1,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindAssets().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 2,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindAssetDefinitions().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 3,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRepoAgreements().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 4,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindNfts().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 5,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRwas().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 6,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindTransactions().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 12,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindPeers().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 9,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindActiveTriggerIds().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 10,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindTriggers().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 11,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRoles().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 7,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRoleIds().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 8,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindBlocks().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 13,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindBlockHeaders().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 14,
            expectedQueryPayload: Array.Empty<byte>());
        AssertIterableStart(
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindProofRecords().BuildSigned(Convert.FromHexString(FixtureSeedHex)),
            expectedItemKindDiscriminant: 15,
            expectedQueryPayload: Array.Empty<byte>());
    }

    [Fact]
    public void FindTransactionDetailsBindsOneExactEntrypointHash()
    {
        const string entrypointHash = "1111111111111111111111111111111111111111111111111111111111111111";
        var envelope = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindTransactionDetails(entrypointHash)
            .BuildSigned(
                Convert.FromHexString(FixtureSeedHex),
                1_735_689_600_000,
                100_000,
                Enumerable.Repeat((byte)0x5A, 32).ToArray());

        var start = ReadIterableStart(envelope);
        Assert.Equal(12u, start.ItemKindDiscriminant);
        Assert.Empty(start.QueryPayload);
        Assert.Equal(2u, start.PredicateDiscriminant);
        Assert.Empty(start.SelectorBytes);
        Assert.Null(start.Limit);
        Assert.Equal(0ul, start.Offset);
        Assert.Null(start.FetchSize);
        Assert.Null(start.SortByMetadataKey);
        Assert.Null(start.SortOrderDiscriminant);

        var transactionPredicate = ReadField(start.PredicateBytes.AsSpan(4), out var outerConsumed);
        Assert.Equal(start.PredicateBytes.Length - 4, outerConsumed);
        Assert.Equal(21u, BinaryPrimitives.ReadUInt32LittleEndian(transactionPredicate.AsSpan(0, 4)));
        var encodedHash = ReadField(transactionPredicate.AsSpan(4), out var innerConsumed);
        Assert.Equal(transactionPredicate.Length - 4, innerConsumed);
        Assert.Equal(Convert.FromHexString(entrypointHash), encodedHash);
        AssertSignatureVerifies(envelope);
    }

    [Theory]
    [InlineData("")]
    [InlineData("11")]
    [InlineData("0x1111111111111111111111111111111111111111111111111111111111111111")]
    [InlineData("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")]
    [InlineData("gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg")]
    public void FindTransactionDetailsRejectsNoncanonicalHash(string hash)
    {
        AssertArgumentException(
            "entrypointHashHex",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
                .FindTransactionDetails(hash));
    }

    [Fact]
    public void FindTransactionDetailsRejectsNondefaultQueryParameters()
    {
        const string entrypointHash = "1111111111111111111111111111111111111111111111111111111111111111";
        var builder = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindTransactionDetails(entrypointHash)
            .SetLimit(1);

        var error = Assert.Throws<InvalidOperationException>(() =>
            builder.BuildSigned(Convert.FromHexString(FixtureSeedHex)));

        Assert.Contains("canonical default query parameters", error.Message);
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E ")]
    [InlineData("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("merchant@sora")]
    [InlineData("0x0a00012022d3c25e96fa1178ae08b3d30081a31a0d09e8f7321b1e015140cd37b332109ca")]
    [InlineData("n753QｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    public void ConstructorRejectsNonExactAuthority(string authorityAccountId)
    {
        Assert.Throws<ArgumentException>(() => new SignedIterableQueryBuilder(authorityAccountId, FixtureNetworkId));
    }

    [Fact]
    public void ConstructorRejectsInternalWhitespaceAuthority()
    {
        AssertArgumentException(
            "authorityAccountId",
            () => new SignedIterableQueryBuilder(FixtureAccountId.Insert(8, " "), FixtureNetworkId));
    }

    [Fact]
    public void ConstructorRequiresNominalNetworkId()
    {
        Assert.Throws<ArgumentNullException>(
            () => new SignedIterableQueryBuilder(FixtureAccountId, null!));
        Assert.Throws<FormatException>(() => NetworkId.Parse("chain/dev"));
        Assert.Throws<FormatException>(() => NetworkId.Parse("genesis"));
        Assert.Throws<FormatException>(() => NetworkId.Parse(""));
    }

    [Fact]
    public void BuildSignedRejectsInvalidReplayContext()
    {
        var seed = Convert.FromHexString(FixtureSeedHex);
        var builder = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindDomains();

        Assert.Throws<ArgumentOutOfRangeException>(() =>
            builder.BuildSigned(seed, 1_000, 0, Enumerable.Repeat((byte)0x5A, 32).ToArray()));
        AssertArgumentException(
            "nonce",
            () => builder.BuildSigned(seed, 1_000, 10_000, new byte[32]));
        AssertArgumentException(
            "nonce",
            () => builder.BuildSigned(seed, 1_000, 10_000, new byte[31]));
    }

    [Fact]
    public void QueryOperandSettersRejectNonExactValues()
    {
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindAccountsWithAsset(" " + FixtureAssetDefinitionId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindPermissionsByAccountId(FixtureAccountId + " ");
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindPermissionsByAccountId("merchant@sora");
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRolesByAccountId("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E");
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRolesByAccountId(
                "n753QｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E");
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRolesByAccountId(
                "0x0a00012022d3c25e96fa1178ae08b3d30081a31a0d09e8f7321b1e015140cd37b332109ca");
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).Continue(" cursor-1", 5);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).SortByMetadata("rank ");
        });
    }

    [Fact]
    public void QueryOperandSettersRejectInternalWhitespaceBeforeBuild()
    {
        AssertArgumentException(
            "assetDefinitionId",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindAccountsWithAsset("asset def"));
        AssertArgumentException(
            "accountId",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindPermissionsByAccountId(
                FixtureAccountId.Insert(8, " ")));
        AssertArgumentException(
            "accountId",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindRolesByAccountId(
                FixtureAccountId.Insert(8, "\t")));
        AssertArgumentException(
            "queryId",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).Continue("cursor 1", 5));
        AssertArgumentException(
            "key",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).SortByMetadata("rank key"));
        AssertArgumentException(
            "key",
            () => new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).SortByMetadata("rank\u00A0key"));
    }

    [Fact]
    public void BuildSignedEncodesParameterizedIterableQueries()
    {
        var accountsWithAsset = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindAccountsWithAsset(FixtureAssetDefinitionId)
            .SetLimit(25)
            .SetOffset(7)
            .SetFetchSize(50)
            .SortByMetadata("rank", descending: true)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var accountsWithAssetParams = ReadIterableStart(accountsWithAsset);
        Assert.Equal(1u, accountsWithAssetParams.ItemKindDiscriminant);
        var assetDefinitionBytes = ReadField(accountsWithAssetParams.QueryPayload, out _);
        AssertCanonicalAssetDefinitionId(assetDefinitionBytes);
        Assert.Equal((ulong)25, accountsWithAssetParams.Limit);
        Assert.Equal((ulong)7, accountsWithAssetParams.Offset);
        Assert.Equal((ulong)50, accountsWithAssetParams.FetchSize);
        Assert.Equal("rank", accountsWithAssetParams.SortByMetadataKey);
        Assert.Equal((uint)1, accountsWithAssetParams.SortOrderDiscriminant);

        var permissions = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindPermissionsByAccountId(FixtureAccountId)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));
        var permissionsParams = ReadIterableStart(permissions);
        Assert.Equal(16u, permissionsParams.ItemKindDiscriminant);
        Assert.NotEmpty(ReadField(permissionsParams.QueryPayload, out _));

        var roles = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindRolesByAccountId(FixtureAccountId)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));
        var rolesParams = ReadIterableStart(roles);
        Assert.Equal(8u, rolesParams.ItemKindDiscriminant);
        Assert.NotEmpty(ReadField(rolesParams.QueryPayload, out _));

    }

    [Fact]
    public void BuildSignedEncodesContinueCursorRequests()
    {
        var envelope = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .Continue("cursor-1", 5, gasBudget: 9)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var (requestDiscriminant, requestPayload) = ReadQueryRequest(envelope);
        Assert.Equal(2u, requestDiscriminant);

        var cursorStruct = ReadField(requestPayload, out _);
        var queryId = ReadNoritoString(ReadField(cursorStruct, out var offsetAfterQueryId));
        var cursorBytes = ReadField(cursorStruct[offsetAfterQueryId..], out var offsetAfterCursor);
        var gasBudgetOption = ReadField(cursorStruct[(offsetAfterQueryId + offsetAfterCursor)..], out _);

        Assert.Equal("cursor-1", queryId);
        Assert.Equal(5ul, BinaryPrimitives.ReadUInt64LittleEndian(cursorBytes));
        Assert.Equal(9ul, ReadOptionalUInt64(gasBudgetOption));

        AssertSignatureVerifies(envelope);
    }

    [Fact]
    public void BuildSignedRejectsUnsetIterableRequestBeforeSigning()
    {
        var exception = Assert.Throws<InvalidOperationException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
                .BuildSigned(Convert.FromHexString(FixtureSeedHex));
        });

        Assert.Contains("select", exception.Message);
    }

    [Fact]
    public void ContinueRejectsZeroCursorBeforeSigning()
    {
        var exception = Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).Continue("cursor-1", 0);
        });

        Assert.Equal("cursor", exception.ParamName);
    }

    [Fact]
    public void ContinueRejectsZeroGasBudgetBeforeSigning()
    {
        var exception = Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).Continue("cursor-1", 5, gasBudget: 0);
        });

        Assert.Equal("gasBudget", exception.ParamName);
    }

    [Fact]
    public void PaginationRejectsZeroAndOversizedProtocolValuesBeforeSigning()
    {
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindDomains().SetLimit(0);
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindDomains().SetFetchSize(0);
        });
        var exception = Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId).FindDomains().SetFetchSize(10_001);
        });

        Assert.Equal("fetchSize", exception.ParamName);
    }

    [Fact]
    public void NullablePaginationSettersCanClearPreviouslyConfiguredValues()
    {
        var envelope = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindDomains()
            .SetLimit(25)
            .SetFetchSize(50)
            .SetLimit(null)
            .SetFetchSize(null)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var start = ReadIterableStart(envelope);
        Assert.Null(start.Limit);
        Assert.Null(start.FetchSize);
        AssertSignatureVerifies(envelope);
    }

    [Fact]
    public void ClearSortingRemovesPreviouslyConfiguredSortOrderBeforeSigning()
    {
        var envelope = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindDomains()
            .SortByMetadata("rank", descending: true)
            .ClearSorting()
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var start = ReadIterableStart(envelope);
        Assert.Null(start.SortByMetadataKey);
        Assert.Null(start.SortOrderDiscriminant);
        AssertSignatureVerifies(envelope);
    }

    [Fact]
    public void SelectingAnotherIterableQueryKeepsParametersAndClearsOnlyTheSelection()
    {
        var envelope = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindAccountsWithAsset(FixtureAssetDefinitionId)
            .SetLimit(25)
            .SetOffset(7)
            .SetFetchSize(50)
            .SortByMetadata("rank", descending: true)
            .FindDomains()
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var start = ReadIterableStart(envelope);
        Assert.Equal(0u, start.ItemKindDiscriminant);
        Assert.Empty(start.QueryPayload);
        Assert.Equal(25ul, start.Limit);
        Assert.Equal(7ul, start.Offset);
        Assert.Equal(50ul, start.FetchSize);
        Assert.Equal("rank", start.SortByMetadataKey);
        AssertSignatureVerifies(envelope);
    }

    [Fact]
    public void ParametersSetBeforeSelectingAQueryApplyRegardlessOfCallOrder()
    {
        var parametersFirst = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .SetLimit(10)
            .SortByMetadata("rank")
            .FindAccounts()
            .BuildSigned(
                Convert.FromHexString(FixtureSeedHex),
                1_735_689_600_000,
                100_000,
                Enumerable.Repeat((byte)0x11, 32).ToArray());
        var parametersLast = new SignedIterableQueryBuilder(FixtureAccountId, FixtureNetworkId)
            .FindAccounts()
            .SetLimit(10)
            .SortByMetadata("rank")
            .BuildSigned(
                Convert.FromHexString(FixtureSeedHex),
                1_735_689_600_000,
                100_000,
                Enumerable.Repeat((byte)0x11, 32).ToArray());

        Assert.Equal(parametersLast.VersionedNoritoBytes, parametersFirst.VersionedNoritoBytes);
        Assert.Equal(10ul, ReadIterableStart(parametersFirst).Limit);
    }

    private static void AssertIterableStart(
        SignedQueryEnvelope envelope,
        uint expectedItemKindDiscriminant,
        byte[] expectedQueryPayload)
    {
        var start = ReadIterableStart(envelope);
        Assert.Equal(expectedItemKindDiscriminant, start.ItemKindDiscriminant);
        Assert.Equal(expectedQueryPayload, start.QueryPayload);
        Assert.Equal(0u, start.PredicateDiscriminant);
        Assert.Empty(start.SelectorBytes);
        Assert.Null(start.Limit);
        Assert.Equal((ulong)0, start.Offset);
        Assert.Null(start.FetchSize);
        Assert.Null(start.SortByMetadataKey);
        Assert.Null(start.SortOrderDiscriminant);
        AssertSignatureVerifies(envelope);
    }

    private static IterableStartPayload ReadIterableStart(SignedQueryEnvelope envelope)
    {
        var (requestDiscriminant, requestPayload) = ReadQueryRequest(envelope);
        Assert.Equal(1u, requestDiscriminant);

        var queryWithParams = ReadField(requestPayload, out _);
        var queryField = ReadField(queryWithParams, out var offsetAfterQueryField);
        var queryPayloadField = ReadField(queryWithParams[offsetAfterQueryField..], out var offsetAfterQueryPayload);
        var itemField = ReadField(queryWithParams[(offsetAfterQueryField + offsetAfterQueryPayload)..], out var offsetAfterItem);
        var predicateField = ReadField(queryWithParams[(offsetAfterQueryField + offsetAfterQueryPayload + offsetAfterItem)..], out var offsetAfterPredicate);
        var selectorField = ReadField(queryWithParams[(offsetAfterQueryField + offsetAfterQueryPayload + offsetAfterItem + offsetAfterPredicate)..], out var offsetAfterSelector);
        var paramsField = ReadField(queryWithParams[(offsetAfterQueryField + offsetAfterQueryPayload + offsetAfterItem + offsetAfterPredicate + offsetAfterSelector)..], out _);

        Assert.Empty(queryField);

        var queryPayload = ReadByteVector(queryPayloadField);
        var itemKindDiscriminant = ReadFieldlessEnumDiscriminant(itemField);
        var predicateBytes = ReadByteVector(predicateField);
        var selectorBytes = ReadByteVector(selectorField);
        var predicateDiscriminant = BinaryPrimitives.ReadUInt32LittleEndian(predicateBytes.AsSpan(0, 4));

        var paginationField = ReadField(paramsField, out var offsetAfterPagination);
        var sortingField = ReadField(paramsField[offsetAfterPagination..], out var offsetAfterSorting);
        var fetchSizeField = ReadField(paramsField[(offsetAfterPagination + offsetAfterSorting)..], out _);

        var limitField = ReadField(paginationField, out var offsetAfterLimit);
        var offsetField = ReadField(paginationField[offsetAfterLimit..], out _);

        var sortMetadataKeyField = ReadField(sortingField, out var offsetAfterSortMetadataKey);
        var sortOrderField = ReadField(sortingField[offsetAfterSortMetadataKey..], out _);

        var fetchSizeOptionField = ReadField(fetchSizeField, out _);

        return new IterableStartPayload(
            queryPayload,
            itemKindDiscriminant,
            predicateDiscriminant,
            predicateBytes,
            selectorBytes,
            ReadOptionalUInt64(limitField),
            BinaryPrimitives.ReadUInt64LittleEndian(offsetField),
            ReadOptionalString(sortMetadataKeyField),
            ReadOptionalFieldlessEnumDiscriminant(sortOrderField),
            ReadOptionalUInt64(fetchSizeOptionField));
    }

    private static void AssertSignatureVerifies(SignedQueryEnvelope envelope)
    {
        Assert.Equal(envelope.VersionedNoritoBytes[1..], envelope.SignedQueryBytes);

        var signatureField = ReadField(envelope.SignedQueryBytes, out var offsetAfterSignature);
        var payloadField = ReadField(envelope.SignedQueryBytes[offsetAfterSignature..], out _);

        Assert.Equal(envelope.PayloadBytes, payloadField);
        Assert.Equal(envelope.SignatureBytes, DecodeConstVec(signatureField));

        var payloadHash = IrohaHash.Hash(envelope.PayloadBytes);
        var publicKey = Ed25519Signer.GetPublicKey(Convert.FromHexString(FixtureSeedHex));
        Assert.True(Ed25519Signer.Verify(payloadHash, envelope.SignatureBytes, publicKey));
    }

    private static void AssertArgumentException(string paramName, Action action)
    {
        var exception = Assert.Throws<ArgumentException>(action);
        Assert.Equal(paramName, exception.ParamName);
    }

    private static (uint RequestDiscriminant, byte[] RequestPayload) ReadQueryRequest(SignedQueryEnvelope envelope)
    {
        var requestField = ReadContextBoundRequest(envelope);

        var discriminant = BinaryPrimitives.ReadUInt32LittleEndian(requestField[..4]);
        return (discriminant, requestField[4..].ToArray());
    }

    private static byte[] ReadContextBoundRequest(SignedQueryEnvelope envelope)
    {
        var payload = envelope.PayloadBytes.AsSpan();
        var offset = 0;
        var networkId = ReadField(payload[offset..], out var consumed);
        offset += consumed;
        var authority = ReadField(payload[offset..], out consumed);
        offset += consumed;
        var creationTime = ReadField(payload[offset..], out consumed);
        offset += consumed;
        var timeToLive = ReadField(payload[offset..], out consumed);
        offset += consumed;
        var nonce = ReadField(payload[offset..], out consumed);
        offset += consumed;
        var request = ReadField(payload[offset..], out consumed);
        offset += consumed;

        Assert.Equal(payload.Length, offset);
        Assert.Equal(Convert.FromHexString(FixtureNetworkIdLiteral.Substring(5, 64)), networkId);
        Assert.NotEmpty(authority);
        Assert.True(BinaryPrimitives.ReadUInt64LittleEndian(creationTime) > 0);
        Assert.Equal(100_000ul, BinaryPrimitives.ReadUInt64LittleEndian(timeToLive));
        Assert.Equal(32, nonce.Length);
        Assert.Contains(nonce, static value => value != 0);
        return request;
    }

    private static byte[] ReadField(ReadOnlySpan<byte> bytes, out int consumed)
    {
        var reader = new CanonicalNoritoReader(bytes, "iterable-query test field", nameof(bytes));
        var field = reader.ReadField("field").ToArray();
        consumed = bytes.Length - reader.Remaining;
        return field;
    }

    private static void AssertCanonicalAssetDefinitionId(ReadOnlySpan<byte> bytes)
    {
        Assert.Equal(16 * 2, bytes.Length);
        var uuid = new byte[16];
        var offset = 0;
        for (var index = 0; index < uuid.Length; index++)
        {
            var component = ReadField(bytes[offset..], out var consumed);
            Assert.Single(component);
            Assert.Equal(2, consumed);
            uuid[index] = component[0];
            offset += consumed;
        }

        Assert.Equal(bytes.Length, offset);
        Assert.Equal(4, uuid[6] >> 4);
        Assert.Equal(2, uuid[8] >> 6);
    }

    private static byte[] ReadByteVector(ReadOnlySpan<byte> bytes)
    {
        var length = checked((int)BinaryPrimitives.ReadUInt64LittleEndian(bytes[..8]));
        return bytes.Slice(8, length).ToArray();
    }

    private static uint ReadFieldlessEnumDiscriminant(ReadOnlySpan<byte> bytes)
    {
        var discriminant = BinaryPrimitives.ReadUInt32LittleEndian(bytes[..4]);
        Assert.Empty(ReadField(bytes[4..], out _));
        return discriminant;
    }

    private static uint? ReadOptionalFieldlessEnumDiscriminant(ReadOnlySpan<byte> bytes)
    {
        return bytes[0] switch
        {
            0 => null,
            1 => ReadFieldlessEnumDiscriminant(ReadField(bytes[1..], out _)),
            _ => throw new InvalidOperationException("Unexpected option tag."),
        };
    }

    private static ulong? ReadOptionalUInt64(ReadOnlySpan<byte> bytes)
    {
        return bytes[0] switch
        {
            0 => null,
            1 => BinaryPrimitives.ReadUInt64LittleEndian(ReadField(bytes[1..], out _)),
            _ => throw new InvalidOperationException("Unexpected option tag."),
        };
    }

    private static string? ReadOptionalString(ReadOnlySpan<byte> bytes)
    {
        return bytes[0] switch
        {
            0 => null,
            1 => ReadNoritoString(ReadField(bytes[1..], out _)),
            _ => throw new InvalidOperationException("Unexpected option tag."),
        };
    }

    private static string ReadNoritoString(ReadOnlySpan<byte> bytes)
    {
        var reader = new CanonicalNoritoReader(bytes, "iterable-query test string", nameof(bytes));
        var length = checked((int)reader.ReadCompactLength("length"));
        var value = Encoding.UTF8.GetString(reader.ReadExact(length, "value"));
        reader.RequireEnd();
        return value;
    }

    private static byte[] DecodeConstVec(ReadOnlySpan<byte> bytes)
    {
        var reader = new CanonicalNoritoReader(bytes, "iterable-query test signature", nameof(bytes));
        var count = checked((int)reader.ReadSequenceLength("count"));
        var output = new byte[count];
        for (var index = 0; index < count; index++)
        {
            var item = reader.ReadField($"signature[{index}]");
            Assert.Single(item.ToArray());
            output[index] = item[0];
        }

        reader.RequireEnd();
        return output;
    }

    private sealed record IterableStartPayload(
        byte[] QueryPayload,
        uint ItemKindDiscriminant,
        uint PredicateDiscriminant,
        byte[] PredicateBytes,
        byte[] SelectorBytes,
        ulong? Limit,
        ulong Offset,
        string? SortByMetadataKey,
        uint? SortOrderDiscriminant,
        ulong? FetchSize);
}
