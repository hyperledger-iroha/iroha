package org.hyperledger.iroha.android.multisig;

import java.util.Arrays;
import java.util.Map;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload;
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload;
import org.hyperledger.iroha.sdk.core.model.InstructionBox;
import org.hyperledger.iroha.sdk.core.model.instructions.InstructionKind;
import org.hyperledger.iroha.sdk.core.model.instructions.MultisigRegisterInstruction;
import org.hyperledger.iroha.sdk.multisig.MultisigSpec;

/** Java consumer of the Kotlin registration template. */
public final class MultisigRegisterInstructionTests {
  private MultisigRegisterInstructionTests() {}

  public static void main(final String[] ignored) throws Exception {
    final MultisigMemberPayload alice = new MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x11));
    final MultisigMemberPayload bob = new MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x12));
    final MultisigSpec spec =
        new MultisigSpec(MultisigPolicyPayload.of(1, 2, Arrays.asList(alice, bob)), 60_000);
    final String account = spec.accountAddress.toI105Default();
    final MultisigRegisterInstruction instruction = new MultisigRegisterInstruction(account, spec);
    final InstructionBox box = InstructionBox.of(instruction);
    final Map<String, String> args = box.getArguments();
    assert box.getKind() == InstructionKind.CUSTOM : "multisig register should be custom";
    assert MultisigRegisterInstruction.ACTION.equals(args.get("action")) : "action mismatch";
    assert instruction.accountId.equals(args.get("account")) : "account mismatch";
    assert "2".equals(args.get("spec.policy.threshold")) : "threshold mismatch";
    assert "60000".equals(args.get("spec.transaction_ttl_ms")) : "ttl mismatch";
    assert "1".equals(args.get("spec.policy.members.0.weight")) : "first weight mismatch";
    assert "1".equals(args.get("spec.policy.members.1.weight")) : "second weight mismatch";
    assert instruction.equals(MultisigRegisterInstruction.fromArguments(args)) : "round trip";
    reject(account + "@banka.dataspace", spec, "@domain");
    reject(AccountAddress.fromAccount(alice.getPublicKey(), "ed25519").toI105Default(), spec, "policy");
    final MultisigSpec foreign =
        new MultisigSpec(MultisigPolicyPayload.of(1, 1, Arrays.asList(alice, bob)), 60_000);
    reject(foreign.accountAddress.toI105Default(), spec, "policy");
  }

  private static void reject(final String account, final MultisigSpec spec, final String reason) {
    try {
      new MultisigRegisterInstruction(account, spec);
      throw new AssertionError("expected noncanonical or unrelated authority to be refused");
    } catch (final IllegalArgumentException expected) {
      assert expected.getMessage().contains(reason);
    }
  }
}
