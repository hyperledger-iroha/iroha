package org.hyperledger.iroha.android.testing;

import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;

/** Deterministic canonical I105 account identifiers for Android tests. */
public final class TestAccountIds {

  private TestAccountIds() {}

  public static String ed25519Authority(final int fill) {
    try {
      return AccountAddress.fromAccount(TestEd25519Keys.publicKey(fill), "ed25519")
          .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalStateException("Failed to build test authority", ex);
    }
  }

  /** Returns the witness that binds {@link #ed25519Authority} for the same {@code fill}. */
  public static AuthorityWitness ed25519Witness(final int fill) {
    return AuthorityWitness.single(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(fill));
  }
}
