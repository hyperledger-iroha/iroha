package org.hyperledger.iroha.sdk.kaigi;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.Map;
import org.hyperledger.iroha.sdk.client.JsonParser;
import org.hyperledger.iroha.sdk.core.model.InstructionBox;
import org.hyperledger.iroha.sdk.core.model.NetworkId;
import org.hyperledger.iroha.sdk.core.model.instructions.JoinKaigiInstruction;
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils;
import org.hyperledger.iroha.sdk.testing.TestNetworkIds;
import org.junit.jupiter.api.Test;

/** Java use of the canonical Kotlin private-call and typed-call builders. */
public final class KaigiPrivateCallsJavaConsumerTest {
  @Test
  public void joinsFromJavaAndReportsTypedRefusals() throws IOException {
    final Map<?, ?> fixture = fixture();
    final NetworkId network = TestNetworkIds.INSTANCE.canonical();
    final KaigiInstructionUtils.CallId call =
        new KaigiInstructionUtils.CallId("kaigi.universal", "java-room");
    final byte[] root = new byte[32];
    root[31] = 1;
    final KaigiCallStateV1 state =
        new KaigiCallStateV1(
            network,
            call,
            (String) fixture.get("host_id"),
            (String) fixture.get("participant_id"),
            1L,
            root,
            0);
    try (KaigiBlindingV1 blinding = KaigiBlindingV1.generate()) {
      final JoinKaigiInstruction join = KaigiPrivateCallsV1.join(state, blinding);
      final KaigiProofOutputsV1 outputs =
          KaigiProofsV1.derive(KaigiStatementV1.join(state), blinding);
      assert join.getArguments().get("participant").equals(fixture.get("participant_id"));
      assert outputs.equals(KaigiProofsV1.derive(KaigiStatementV1.join(state), blinding));
      assert !Arrays.equals(outputs.commitment.toLeBytes(), outputs.nullifier.toLeBytes());
    }
    try {
      KaigiStatementV1.leave(state);
      throw new AssertionError("an account outside the call must not leave it");
    } catch (final KaigiProofExceptionV1 refused) {
      assert refused.code == KaigiProofErrorCodeV1.INVALID_STATEMENT;
    }
    assert KaigiStaleStateV1.fromRejection((String) fixture.get("stale_roster_root_error"))
        == KaigiStaleStateV1.ROSTER_ROOT;
  }

  @Test
  public void paysForServiceFromJava() throws IOException {
    final String member = (String) fixture().get("participant_id");
    final byte[] instance = new byte[32];
    instance[31] = 1;
    final KaigiCallInstanceV1 call =
        new KaigiCallInstanceV1(
            TestNetworkIds.INSTANCE.canonical(),
            new KaigiInstructionUtils.CallId("kaigi.universal", "java-room"),
            instance);
    final KaigiTariffV1 tariff =
        new KaigiTariffV1("62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "0.25", 600_000L);
    try (KaigiVoucherKeyV1 key = KaigiVoucherKeyV1.generate()) {
      final InstructionBox deposit = KaigiSessionCallsV1.fundUsage(call, tariff, key, "5");
      assert deposit.getName().equals("iroha.kaigi.usage.fund.v1");
      final KaigiUsageVoucherV1 voucher =
          key.sign(new KaigiUsageVoucherBodyV1(call, member, 1L, 60_000L));
      final InstructionBox claim =
          KaigiSessionCallsV1.claimUsage(
              call, KaigiUsageVoucherV1.fromFrame(voucher.frame()), key.publicKey());
      assert claim.getName().equals("iroha.kaigi.usage.claim.v1");
      try {
        KaigiSessionCallsV1.fundUsage(call, tariff, key, "0.1");
        throw new AssertionError("a first deposit must cover one minute");
      } catch (final KaigiProofExceptionV1 refused) {
        assert refused.code == KaigiProofErrorCodeV1.INVALID_STATEMENT;
      }
    }
  }

  private static Map<?, ?> fixture() throws IOException {
    Path directory = Paths.get("").toAbsolutePath();
    while (!Files.isRegularFile(directory.resolve("fixtures/kaigi/private_proofs_v1.json"))) {
      directory = directory.getParent();
    }
    return (Map<?, ?>)
        JsonParser.parse(
            new String(
                Files.readAllBytes(directory.resolve("fixtures/kaigi/private_proofs_v1.json")),
                StandardCharsets.UTF_8));
  }
}
