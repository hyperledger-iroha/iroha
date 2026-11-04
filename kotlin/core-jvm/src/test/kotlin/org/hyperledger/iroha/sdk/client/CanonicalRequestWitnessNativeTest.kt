package org.hyperledger.iroha.sdk.client

import java.net.URI
import java.nio.charset.StandardCharsets
import java.util.Base64
import java.util.concurrent.atomic.AtomicInteger
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test

/** Requires actual current JNI/C witness methods. Local test keys, no HTTP/ledger authority. */
class CanonicalRequestWitnessNativeTest {
    private val key=Ed25519PrivateKeyParameters(ByteArray(32){23},0)
    private val other=Ed25519PrivateKeyParameters(ByteArray(32){24},0)
    private val network=NetworkId.fromBytes(ByteArray(32){1})
    private val target=URI("https://node.test/v1/fees/quote?b=two%20words&a=%2F")
    private val timestamp=1_793_500_000_000L
    private val nonce="witness-test-nonce"
    private fun subject(weight:Int=1)=AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(1,1,
        listOf(MultisigMemberPayload(1,weight,key.generatePublicKey().encoded))))
    private fun signature(message:ByteArray,privateKey:Ed25519PrivateKeyParameters=key):ByteArray =
        Ed25519Signer().apply { init(true,privateKey);update(message,0,message.size) }.generateSignature()

    @BeforeEach fun actualNativeRequired() { assertTrue(NativeSignerBridge.isNativeAvailable(),"Actual current host Native is required; absence is a failure") }

    @Test fun networkMessageHasExistingExactTargetBodyBytesWithoutFreshnessSuffix() {
        val expected="iroha.app.request.network.v1\u0000".toByteArray(StandardCharsets.UTF_8)+network.bytes()+
            "POST\n/v1/fees/quote\na=%2F&b=two+words\n44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a".toByteArray(StandardCharsets.UTF_8)
        val message=CanonicalRequestSigner.canonicalRequestNetworkMessage(network,"POST",target,"{}".toByteArray())
        assertArrayEquals(expected,message)
        assertArrayEquals(expected+"\n$timestamp\n$nonce".toByteArray(),CanonicalRequestSigner.canonicalRequestSignatureMessage(network,"POST",target,"{}".toByteArray(),timestamp,nonce))
    }

    @Test fun nativeFrameIsSignedOnceAndHeaderContainsOnlyAccountAndWitness() {
        val account=subject();val body="{}".toByteArray();val message=CanonicalRequestSigner.canonicalRequestNetworkMessage(network,"POST",target,body)
        val expectedFrame=NativeSignerBridge.prepareCanonicalRequestWitnessV1(account.canonicalBytes,message,timestamp,nonce)
        val expectedSignature=signature(expectedFrame)
        val expectedWitness=NativeSignerBridge.finalizeCanonicalRequestWitnessV1(account.canonicalBytes,message,timestamp,nonce,expectedSignature)
        val calls=AtomicInteger()
        val headers=CanonicalRequestSigner.buildHeaders(network,"POST",target,body,account.toI105Default(),RequestSigner { frame ->
            calls.incrementAndGet();assertArrayEquals(expectedFrame,frame);signature(frame)
        },timestamp,nonce)
        assertEquals(1,calls.get())
        assertEquals(setOf(CanonicalRequestSigner.HEADER_ACCOUNT,CanonicalRequestSigner.HEADER_WITNESS),headers.keys)
        assertEquals(account.canonicalHex(),headers.getValue(CanonicalRequestSigner.HEADER_ACCOUNT))
        assertArrayEquals(expectedWitness,Base64.getDecoder().decode(headers.getValue(CanonicalRequestSigner.HEADER_WITNESS)))
    }

    @Test fun callbackCanMutateItsFrameCopyWithoutChangingNativeInputsOrSameSignatureWitness() {
        val account=subject();val body="{}".toByteArray();val message=CanonicalRequestSigner.canonicalRequestNetworkMessage(network,"POST",target,body)
        val frame=NativeSignerBridge.prepareCanonicalRequestWitnessV1(account.canonicalBytes,message,timestamp,nonce)
        val expected=NativeSignerBridge.finalizeCanonicalRequestWitnessV1(account.canonicalBytes,message,timestamp,nonce,signature(frame))
        val headers=CanonicalRequestSigner.buildHeaders(network,"POST",target,body,account.toI105Default(),RequestSigner { input ->
            signature(input).also { input.fill(0) }
        },timestamp,nonce)
        assertArrayEquals(expected,Base64.getDecoder().decode(headers.getValue(CanonicalRequestSigner.HEADER_WITNESS)))
    }

    @Test fun bodyMutationOrWrongMemberSignatureCannotReturnHeadersOrFallbackToSingleSignature() {
        val account=subject();val body="{}".toByteArray();val calls=AtomicInteger()
        assertThrows(IllegalStateException::class.java) {
            CanonicalRequestSigner.buildHeaders(network,"POST",target,body,account.toI105Default(),RequestSigner { frame ->
                calls.incrementAndGet();signature(frame).also { body[0]='['.code.toByte() }
            },timestamp,nonce)
        }
        assertEquals(1,calls.get())
        assertThrows(IllegalArgumentException::class.java) {
            CanonicalRequestSigner.buildHeaders(network,"POST",target,"{}".toByteArray(),account.toI105Default(),RequestSigner { frame ->
                calls.incrementAndGet();signature(frame,other)
            },timestamp,nonce)
        }
        assertEquals(2,calls.get())
    }

    @Test fun unsupportedPolicyAndBodyWitnessRefuseBeforeSignerAndDirectHeadersStayUnchanged() {
        val calls=AtomicInteger();val signer=RequestSigner { frame -> calls.incrementAndGet();signature(frame) }
        assertThrows(IllegalArgumentException::class.java) { CanonicalRequestSigner.buildHeaders(network,"GET",target,null,subject(2).toI105Default(),signer,timestamp,nonce) }
        assertThrows(IllegalArgumentException::class.java) { CanonicalRequestSigner.buildBodySignatureFields(network,"POST",target,emptyMap(),subject().toI105Default(),signer,timestamp,nonce) }
        assertEquals(0,calls.get())
        val direct=AccountAddress.fromAccount(key.generatePublicKey().encoded,"ed25519")
        val headers=CanonicalRequestSigner.buildHeaders(network,"GET",target,null,direct.toI105Default(),signer,timestamp,nonce)
        assertEquals(setOf(CanonicalRequestSigner.HEADER_ACCOUNT,CanonicalRequestSigner.HEADER_SIGNATURE,CanonicalRequestSigner.HEADER_TIMESTAMP_MS,CanonicalRequestSigner.HEADER_NONCE),headers.keys)
        assertEquals(1,calls.get())
    }

    @Test fun nativeInputSnapshotsAndSignatureBindEveryRequestCoordinate() {
        val address=subject();val source=address.canonicalBytes
        val message=CanonicalRequestSigner.canonicalRequestNetworkMessage(network,"POST",target,"{}".toByteArray())
        val exactSubject=source.copyOf();val exactMessage=message.copyOf()
        val frame=NativeSignerBridge.prepareCanonicalRequestWitnessV1(source,message,timestamp,nonce);val sig=signature(frame)
        source.fill(0);message.fill(0);frame.fill(0)
        assertTrue(NativeSignerBridge.finalizeCanonicalRequestWitnessV1(exactSubject,exactMessage,timestamp,nonce,sig).isNotEmpty())
        assertThrows(IllegalArgumentException::class.java) { NativeSignerBridge.finalizeCanonicalRequestWitnessV1(exactSubject,exactMessage,timestamp+1,nonce,sig) }
        assertThrows(IllegalArgumentException::class.java) { NativeSignerBridge.finalizeCanonicalRequestWitnessV1(exactSubject,exactMessage,timestamp,nonce+"x",sig) }
        val changed=exactMessage.copyOf().also { it[it.lastIndex]=(it.last()+1).toByte() }
        assertThrows(IllegalArgumentException::class.java) { NativeSignerBridge.finalizeCanonicalRequestWitnessV1(exactSubject,changed,timestamp,nonce,sig) }
    }
}
