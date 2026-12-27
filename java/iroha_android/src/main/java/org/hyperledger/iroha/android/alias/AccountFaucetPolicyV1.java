package org.hyperledger.iroha.android.alias;

import java.util.Objects;
import org.hyperledger.iroha.android.address.AccountIdLiteral;
import org.hyperledger.iroha.android.address.AssetDefinitionIdEncoder;
import org.hyperledger.iroha.android.numeric.NumericV1;

/**
 * Independently trusted first-release faucet identity and exact issuance policy.
 *
 * <p>Every value is local trust input: the faucet authority, its key (from the same trusted input
 * that pins the authority), the asset definition and the amount. Construction binds the key to the
 * authority after the authority checks and before the asset and amount checks, so a policy never
 * holds a key that is not the authority's ({@code specs/account_id_commitment.md} sections 5.1
 * and 6.2).
 */
public final class AccountFaucetPolicyV1 {
  private final String faucetAuthority;
  private final String faucetAuthorityPublicKey;
  private final String assetDefinitionId;
  private final NumericV1.QuantityValue amount;

  /** Constructs one exact local faucet trust policy. */
  public AccountFaucetPolicyV1(
      final String faucetAuthority,
      final String faucetAuthorityPublicKey,
      final String assetDefinitionId,
      final NumericV1.QuantityValue amount) {
    this.faucetAuthority =
        AccountIdLiteral.requireCanonicalI105Address(faucetAuthority, "faucetAuthority");
    try {
      // The ID names its class and holds no key; the key binding is checked below.
      if (org.hyperledger.iroha.sdk.address.AccountAddress.parseEncoded(this.faucetAuthority, null)
              .getIdBytes()
              .getAccountClass()
          != org.hyperledger.iroha.sdk.address.AccountIdClass.SINGLE_KEY) {
        throw new IllegalArgumentException(
            "faucetAuthority must be a single-signatory account");
      }
    } catch (final org.hyperledger.iroha.sdk.address.AccountAddressException error) {
      throw new IllegalArgumentException(
          "faucetAuthority must be a canonical single-signatory account", error);
    }
    this.faucetAuthorityPublicKey =
        org.hyperledger.iroha.sdk.alias.AccountOnboardingModelsKt.requireFaucetAuthorityKey(
            this.faucetAuthority, faucetAuthorityPublicKey);
    if (!AssetDefinitionIdEncoder.isCanonicalAddress(assetDefinitionId)) {
      throw new IllegalArgumentException(
          "assetDefinitionId must be a canonical asset-definition address");
    }
    this.assetDefinitionId = assetDefinitionId;
    this.amount = Objects.requireNonNull(amount, "amount");
    if (amount.mantissa().signum() <= 0) {
      throw new IllegalArgumentException("faucet policy amount must be positive");
    }
  }

  public String faucetAuthority() { return faucetAuthority; }
  /**
   * The faucet authority's key as its canonical multihash, bound to {@link #faucetAuthority()} at
   * construction and again before the server signature is read.
   */
  public String faucetAuthorityPublicKey() { return faucetAuthorityPublicKey; }
  public String assetDefinitionId() { return assetDefinitionId; }
  public NumericV1.QuantityValue amount() { return amount; }
}
