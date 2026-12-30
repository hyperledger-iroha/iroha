package org.hyperledger.iroha.android.multisig;

import java.util.Arrays;
import java.util.Collections;
import java.util.Locale;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload;
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload;
import org.hyperledger.iroha.sdk.multisig.MultisigProposalTtlPreview;
import org.hyperledger.iroha.sdk.multisig.MultisigSpec;

/** Java callers use the Kotlin policy and TTL owner. */
public final class MultisigSpecTests {

  private MultisigSpecTests() {}

  public static void main(final String[] args) {
    testBuilderProducesJson();
    testPreviewClampsToPolicyCap();
    testEnforceRejectsAboveCap();
  }

  private static void testBuilderProducesJson() {
    final MultisigMemberPayload alice = new MultisigMemberPayload(1, 2, TestEd25519Keys.publicKey(0x11));
    final MultisigMemberPayload bob = new MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x12));
    final MultisigSpec spec =
        new MultisigSpec(MultisigPolicyPayload.of(1, 3, Arrays.asList(alice, bob)), 60_000);
    assert spec.policy.threshold == 3 : "threshold mismatch";
    assert spec.transactionTtlMs == 60_000 : "ttl mismatch";
    final String json = spec.toJson(true);
    assert json.contains("\"transaction_ttl_ms\": 60000") : "json missing ttl";
    final String signerA = "ed0120" + TestEd25519Keys.publicKeyHex(0x11).toUpperCase(Locale.ROOT);
    final String signerB = "ed0120" + TestEd25519Keys.publicKeyHex(0x12).toUpperCase(Locale.ROOT);
    assert json.contains("\"public_key\": \"" + signerA + "\", \"weight\": 2") : "first weight";
    assert json.contains("\"public_key\": \"" + signerB + "\", \"weight\": 1") : "second weight";
    final String first = signerA.compareTo(signerB) < 0 ? signerA : signerB;
    final String second = signerA.compareTo(signerB) < 0 ? signerB : signerA;
    assert json.indexOf(first) < json.indexOf(second) : "members not sorted";
    final MultisigSpec reversed =
        new MultisigSpec(MultisigPolicyPayload.of(1, 3, Arrays.asList(bob, alice)), 60_000);
    assert json.equals(reversed.toJson(true)) : "insertion order changed the policy";
    assert Arrays.equals(spec.accountAddress.getCanonicalBytes(), reversed.accountAddress.getCanonicalBytes());
  }

  private static MultisigSpec oneMember(final int seed, final long ttl) {
    final MultisigMemberPayload member = new MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(seed));
    return new MultisigSpec(MultisigPolicyPayload.of(1, 1, Collections.singletonList(member)), ttl);
  }

  private static void testPreviewClampsToPolicyCap() {
    final MultisigSpec spec = oneMember(0x21, 10_000);
    final MultisigProposalTtlPreview preview = spec.previewProposalExpiry(20_000L, 0L);
    assert preview.wasCapped : "expected cap";
    assert preview.policyCapMs == 10_000 : "policy cap mismatch";
    assert preview.effectiveTtlMs == 10_000 : "effective ttl mismatch";
    assert preview.expiresAtMs == 10_000 : "expiry mismatch";
  }

  private static void testEnforceRejectsAboveCap() {
    final MultisigSpec spec = oneMember(0x31, 5_000);
    boolean threw = false;
    try {
      spec.enforceProposalTtl(6_000L, 0L);
    } catch (IllegalArgumentException expected) {
      threw = expected.getMessage().contains("exceeds the policy cap");
    }
    assert threw : "expected enforcement to reject ttl above cap";
  }
}
