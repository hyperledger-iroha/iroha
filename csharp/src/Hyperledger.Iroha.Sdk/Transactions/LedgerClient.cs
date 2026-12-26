using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Torii;

namespace Hyperledger.Iroha.Transactions;

public sealed class LedgerClient
{
    private readonly ToriiClient torii;

    internal LedgerClient(ToriiClient torii)
    {
        this.torii = torii;
    }

    public TransactionBuilder BuildTransaction(
        NetworkId networkId,
        string authorityAccountId,
        FeePaymentIntent feePayment)
    {
        return new TransactionBuilder(networkId, authorityAccountId, feePayment);
    }

    /// <summary>
    /// Quotes the exact unsigned payload and the transaction signer's witness, verifies
    /// payer/revision/gas invariants, and signs the frozen draft with that same key.
    /// </summary>
    public async Task<QuotedSignedTransaction> QuoteAndSignAsync(
        TransactionBuilder transaction,
        byte[] privateKeySeed,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(transaction);
        ArgumentNullException.ThrowIfNull(privateKeySeed);
        var signingSnapshot = transaction.CreateSigningSnapshot();
        var payload = signingSnapshot.BuildUnsignedPayload();
        using var signer = Ed25519KeyPair.FromSeed(privateKeySeed);
        var quote = await torii.QuoteFeesAsync(payload, signer.PublicKey, cancellationToken);
        signingSnapshot.ApplyFeeQuote(quote.Intent);
        return new QuotedSignedTransaction(signingSnapshot.BuildSigned(signer.PrivateKeySeedSpan), quote);
    }

    /// <summary>
    /// Guided flow that quotes, signs, submits, and waits for authoritative pipeline finality.
    /// </summary>
    public async Task<QuotedTransactionSubmission> QuoteSignAndSubmitAsync(
        TransactionBuilder transaction,
        byte[] privateKeySeed,
        PipelineSubmitOptions? options = null,
        CancellationToken cancellationToken = default)
    {
        ValidateWaitOptions(options);
        var signed = await QuoteAndSignAsync(transaction, privateKeySeed, cancellationToken);
        var status = await SubmitAndWaitAsync(signed.Transaction, options, cancellationToken);
        return new QuotedTransactionSubmission(signed.Transaction, signed.Quote, status);
    }

    public Task SubmitAsync(SignedTransactionEnvelope transaction, CancellationToken cancellationToken = default)
    {
        return torii.SubmitTransactionAsync(transaction, cancellationToken);
    }

    public async Task<PipelineTransactionStatus> SubmitAndWaitAsync(
        SignedTransactionEnvelope transaction,
        PipelineSubmitOptions? options = null,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(transaction);
        ValidateWaitOptions(options);

        await SubmitAsync(transaction, cancellationToken);
        return await WaitForAsync(transaction.TransactionHashHex, options, cancellationToken);
    }

    private static PipelineSubmitOptions ValidateWaitOptions(PipelineSubmitOptions? options)
    {
        // Timer delays are measured in whole milliseconds and reserve uint.MaxValue
        // for an infinite wait. Reject unusable values before a quote or signed POST.
        const long maximumMilliseconds = uint.MaxValue - 1;
        var effective = options ?? PipelineSubmitOptions.Default;
        if (effective.Timeout.Ticks / TimeSpan.TicksPerMillisecond is < 1 or > maximumMilliseconds)
        {
            throw new ArgumentOutOfRangeException(nameof(options), "Pipeline wait timeout is outside the supported timer range.");
        }

        if (effective.PollInterval.Ticks / TimeSpan.TicksPerMillisecond is < 1 or > maximumMilliseconds)
        {
            throw new ArgumentOutOfRangeException(nameof(options), "Pipeline poll interval is outside the supported timer range.");
        }

        return effective;
    }

    public async Task<PipelineTransactionStatus> WaitForAsync(
        string transactionHashHex,
        PipelineSubmitOptions? options = null,
        CancellationToken cancellationToken = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(transactionHashHex);
        var effective = ValidateWaitOptions(options);
        var started = effective.TimeProvider.GetTimestamp();
        using var deadline = new CancellationTokenSource(effective.Timeout, effective.TimeProvider);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, deadline.Token);

        // A busy scheduler can dispatch the deadline timer after a late response.
        bool Expired() => deadline.IsCancellationRequested
            || effective.TimeProvider.GetElapsedTime(started) >= effective.Timeout;
        TimeoutException TimedOut(Exception? error = null) => new(
            $"Pipeline transaction {transactionHashHex} did not reach authoritative finality within {effective.Timeout}.",
            error);

        try
        {
            while (!Expired())
            {
                timeout.Token.ThrowIfCancellationRequested();
                var status = await torii.GetPipelineTransactionStatusAsync(
                    transactionHashHex,
                    "global",
                    timeout.Token);
                timeout.Token.ThrowIfCancellationRequested();
                if (Expired())
                {
                    break;
                }

                if (status?.IsSuccess == true)
                {
                    return status;
                }

                if (status?.IsFailure == true)
                {
                    throw new InvalidOperationException(
                        $"Pipeline transaction {transactionHashHex} failed with exact state {status.RawKind}.");
                }

                await Task.Delay(effective.PollInterval, effective.TimeProvider, timeout.Token);
            }
        }
        catch (Exception error) when (!cancellationToken.IsCancellationRequested && Expired())
        {
            throw TimedOut(error);
        }
        cancellationToken.ThrowIfCancellationRequested();
        throw TimedOut();
    }
}
