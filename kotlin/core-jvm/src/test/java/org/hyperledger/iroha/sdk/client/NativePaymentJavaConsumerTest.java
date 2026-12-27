package org.hyperledger.iroha.sdk.client;

import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;

/** Java uses the Kotlin owner; no duplicate payment or receipt implementation. */
public final class NativePaymentJavaConsumerTest {
    @Test public void linkedReturnUsesCanonicalKotlinOwnersAndExactUnsignedText() throws Exception {
        try (NativePaymentVerifiedReturn linked = NativePaymentJavaFixture.linkedReturn();
             NativePaymentVerifiedReceipt original = linked.original();
             NativePaymentVerifiedReceipt reverse = linked.reverse();
             NativePaymentVerifiedReturn checked = NativePaymentVerifiedReturn.verify(
                 original, reverse, "18446744073709551615", new byte[] {1})) {
            assertEquals("hash", original.transactionHash());
            assertEquals("hash", reverse.transactionHash());
            assertTrue(linked.linkJson().length > 0);
            assertTrue(checked.linkJson().length > 0);
        }
    }

    @Test public void exactJavaConsumerUsesOriginalKotlinOperationAndCannotForgeCompletion() throws Exception {
        try (NativePaymentOperation operation = NativePaymentJavaFixture.operation()) {
            assertEquals(64, operation.id().length());
            NativePaymentRunOptions options = new NativePaymentRunOptions(400L, 10L, 3, false, false);
            CompletableFuture<NativePaymentOutcome> future = operation.submit(options);
            try (NativePaymentOutcome outcome = future.get()) {
                assertNull(outcome.receipt());
                assertFalse(future.complete(outcome));
                assertThrows(UnsupportedOperationException.class, () -> future.obtrudeValue(outcome));
                assertTrue(outcome.infoJson().length > 0);
            }
            try (NativePaymentOutcome recovered = operation.recover(new NativePaymentRunOptions()).get()) {
                assertNull(recovered.receipt());
            }
        }
        assertEquals(-3, new NativePaymentException(-3).code);
        assertThrows(IllegalArgumentException.class, () -> new NativePaymentRunOptions(1L, 1L, 0, false, false));
    }
}
