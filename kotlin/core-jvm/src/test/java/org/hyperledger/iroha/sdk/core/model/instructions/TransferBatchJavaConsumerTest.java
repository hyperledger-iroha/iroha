package org.hyperledger.iroha.sdk.core.model.instructions;

import java.util.ArrayList;
import java.util.List;
import org.hyperledger.iroha.sdk.core.model.WirePayload;
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.Batch;
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.BatchLeg;
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.BatchMode;
import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

/** Java constructs and reviews the same signed batch using the Kotlin SDK. */
class TransferBatchJavaConsumerTest {
    @Test
    void independentBatchRetainsBothLegsAndExactRustBytes() {
        List<String> rows = FixtureGeneratorRunner.INSTANCE.run("transfer-asset-batch");
        List<BatchLeg> legs = new ArrayList<>();
        legs.add(new BatchLeg("first", rows.get(2), rows.get(3), rows.get(4), "100"));
        legs.add(new BatchLeg("second", rows.get(2), rows.get(3), rows.get(5), "25.5"));
        WirePayload payload = (WirePayload) TransferWirePayloadEncoder
                .encodeAssetTransferBatch(BatchMode.INDEPENDENT, legs).getPayload();
        legs.clear();
        byte[] bytes = payload.getPayloadBytes();
        assertArrayEquals(FixtureGeneratorRunner.INSTANCE.hexToBytes(rows.get(1)), bytes);
        Batch result = TransferWirePayloadEncoder.decodeAssetTransferBatchPayload(bytes, 369);
        assertEquals(BatchMode.INDEPENDENT, result.getMode());
        assertEquals("second", result.getEntries().get(1).getLegId());
        assertEquals("25.5", result.getEntries().get(1).getAmount());
        result.getEntries().clear();
        assertEquals(2, result.getEntries().size());
        assertThrows(IllegalArgumentException.class, () ->
                TransferWirePayloadEncoder.encodeAssetTransferBatch(BatchMode.ATOMIC, legs));
    }
}
