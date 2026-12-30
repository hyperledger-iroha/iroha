// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import org.hyperledger.iroha.sdk.client.RequestSigner

import java.io.PrintWriter
import java.io.StringWriter
import java.math.BigDecimal
import java.math.BigInteger
import java.net.URI
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.security.KeyPairGenerator
import java.util.Base64
import java.util.concurrent.CompletableFuture
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.transport.RequestReplayPolicy
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds

class AtomicPrivateSettlementToriiClientV1Test {
    private val fixture = loadFixture()
    private val identifiers = fixture.objectField("identifiers")
    private val bundle = AtomicPrivateSettlementIdentifierV1.parse(
        identifiers.stringField("bundle_hex"),
    )
    private val payload = AtomicPrivateSettlementIdentifierV1.parse(
        identifiers.stringField("payload_hex"),
    )

    @Test
    fun sharedNoritoJsonFixturePinsEveryPreparedRouteAndTopLevelShape() {
        val routes = fixture.listField("request_routes") + fixture.listField("retained_read_routes")
        assertEquals(AtomicPrivateSettlementOperationV1.entries.size, routes.size)
        routes.forEach { entryValue ->
            val entry = entryValue.asObject("request route")
            val operation = AtomicPrivateSettlementOperationV1.valueOf(
                entry.stringField("operation"),
            )
            assertEquals(operation.path, entry.stringField("path"))
            assertEquals(operation.auth.name, entry.stringField("auth"))
            val fields = entry.listField("top_level_fields").map {
                require(it is String)
                it
            }.toSet()
            val body = LinkedHashMap<String, Any?>()
            fields.forEach { body[it] = emptyMap<String, Any?>() }
            val prepared = AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
                operation,
                JsonEncoder.encode(body).toByteArray(StandardCharsets.UTF_8),
            )
            assertEquals(operation, prepared.operation)
            assertTrue(prepared.toString().contains("[REDACTED]"))
            prepared.close()
            assertFailsWith<IllegalStateException> { prepared.bytes() }
        }
    }

    @Test
    fun sponsorLegStatusIsNetworkBoundOneShotAndIdentityChecked() {
        val response = fixture.objectField("responses").objectField("leg_status")
        val executor = CapturingSettlementExecutor(jsonResponse(response))
        val client = client(executor)
        val keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val auth = ToriiCanonicalRequestAuth(
            "alice@universal",
            RequestSigner.ed25519(keyPair.private),
            1_700_000_000_000L,
            "settlement-leg-status-1", TestEd25519Keys.rawPublicKey(keyPair.public),
        )

        val received = client.getLegStatus(payload, auth).join()

        assertEquals(
            "/api/v1/nexus/private-settlements/legs/${payload.pathComponent()}/status",
            executor.request.uri.path,
        )
        assertEquals("GET", executor.request.method)
        assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
        assertTrue(executor.request.headers.containsKey(CanonicalRequestSigner.HEADER_SIGNATURE))
        assertFalse(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))
        assertTrue(received.toString().contains("[REDACTED]"))
        assertFalse(received.toString().contains(identifiers.stringField("payload_json")))
    }

    @Test
    fun sponsorPhaseCertificateRecoveryIsBoundAndStrictlyAllowlisted() {
        val response = fixture.objectField("responses").objectField("phase_certificates")
        val executor = CapturingSettlementExecutor(jsonResponse(response))
        val keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        fun auth() = ToriiCanonicalRequestAuth(
            "alice@universal",
            RequestSigner.ed25519(keyPair.private),
            1_700_000_000_000L,
            "settlement-phase-certificate-recovery-1", TestEd25519Keys.rawPublicKey(keyPair.public),
        )

        val received = client(executor).getPhaseCertificates(payload, auth()).join()

        assertEquals(
            "/api/v1/nexus/private-settlements/legs/${payload.pathComponent()}/phase-certificates",
            executor.request.uri.path,
        )
        assertEquals("GET", executor.request.method)
        assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
        assertTrue(executor.request.headers.containsKey(CanonicalRequestSigner.HEADER_SIGNATURE))
        assertFalse(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))
        assertTrue(received.toString().contains("[REDACTED]"))

        val missingCertificate = LinkedHashMap(response)
        missingCertificate.remove("commit_certificate")
        assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(missingCertificate)))
                .getPhaseCertificates(payload, auth())
                .join()
        }

        val nonObjectCertificate = LinkedHashMap(response)
        nonObjectCertificate["prepare_certificate"] = emptyList<Any?>()
        assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(nonObjectCertificate)))
                .getPhaseCertificates(payload, auth())
                .join()
        }

        val leakedField = LinkedHashMap(response)
        leakedField["plaintext"] = "LEAK_CANARY"
        val error = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(leakedField)))
                .getPhaseCertificates(payload, auth())
                .join()
        }
        assertFalse(error.cause?.message.orEmpty().contains("LEAK_CANARY"))
    }

    @Test
    fun bundleAdmissionUsesTheSharedExactNonterminalResponse() {
        val response = fixture.objectField("responses").objectField("bundle_submit")
        val executor = CapturingSettlementExecutor(jsonResponse(response, statusCode = 202))

        val received = client(executor).submitBundle(bundleRequest(), sponsorAuth()).join()

        assertEquals(
            response,
            JsonParser.parse(String(received.bytes(), StandardCharsets.UTF_8)),
        )
        assertEquals("/api/v1/nexus/private-settlements/bundles", executor.request.uri.path)
        assertEquals("POST", executor.request.method)
        assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
        assertTrue(executor.request.headers.containsKey(CanonicalRequestSigner.HEADER_SIGNATURE))
        assertFalse(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))
        assertFalse(response.containsKey("lifecycle"))
    }

    @Test
    fun bundleAdmissionRejectsNoncanonicalHashesInvalidHeightsAndFieldDrift() {
        val response = fixture.objectField("responses").objectField("bundle_submit")
        fun changed(update: MutableMap<String, Any?>.() -> Unit): Map<String, Any?> =
            LinkedHashMap(response).apply(update)

        val maximumHeight = changed {
            this["accepted_at_height"] = BigInteger("18446744073709551615")
        }
        client(CapturingSettlementExecutor(jsonResponse(maximumHeight, statusCode = 202)))
            .submitBundle(bundleRequest(), sponsorAuth())
            .join()

        val wrongCarrierStatus = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(response, statusCode = 200)))
                .submitBundle(bundleRequest(), sponsorAuth())
                .join()
        }
        assertTrue(wrongCarrierStatus.cause is AtomicPrivateSettlementToriiExceptionV1)

        val noncanonicalCase = AtomicPrivateSettlementIdentifierV1
            .parse("ab".repeat(32))
            .jsonLiteral()
            .lowercase()
        val invalidResponses = listOf(
            changed { remove("carrier_id") },
            changed { this["unexpected"] = true },
            changed { this["lifecycle"] = mapOf("status" to "aborted") },
            changed { this["bundle_id"] = emptyList<Any?>() },
            changed { this["carrier_id"] = 42L },
            changed { this["bundle_id"] = identifiers.stringField("bundle_hex") },
            changed { this["bundle_id"] = noncanonicalCase },
            changed { this["carrier_id"] = identifiers.stringField("payload_hex") },
            changed { this["accepted_at_height"] = "105" },
            changed { this["accepted_at_height"] = BigDecimal("105.0") },
            changed { this["accepted_at_height"] = -1L },
            changed { this["accepted_at_height"] = BigInteger("18446744073709551616") },
        )

        invalidResponses.forEachIndexed { index, candidate ->
            val error = assertFailsWith<java.util.concurrent.CompletionException>("case $index") {
                client(CapturingSettlementExecutor(jsonResponse(candidate, statusCode = 202)))
                    .submitBundle(bundleRequest(), sponsorAuth())
                    .join()
            }
            assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1, "case $index")
        }
    }

    @Test
    fun auditorApprovalUsesPurposeSeparatedRoleHeadersAndExactPayloadPath() {
        val response = fixture.objectField("responses").objectField("audit_approval")
        val executor = CapturingSettlementExecutor(jsonResponse(response))
        val client = client(executor)
        val request = auditApprovalRequest()
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"11".repeat(32)}",
        ) { message -> ByteArray(64) { index -> (message.size + index + 1).toByte() } }

        client.submitAuditApproval(payload, request, roleContext).join()

        assertEquals(
            "/api/v1/nexus/private-settlements/legs/${payload.pathComponent()}/audit-approvals",
            executor.request.uri.path,
        )
        assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
        assertTrue(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))
        assertFalse(executor.request.headers.containsKey(CanonicalRequestSigner.HEADER_SIGNATURE))
    }

    @Test
    fun auditorCapsuleRequiresExactNonzeroAuthoritativeHeight() {
        val valid = fixture.objectField("responses").objectField("auditor_capsule")
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"12".repeat(32)}",
        ) { message -> ByteArray(64) { index -> (message.size + index + 2).toByte() } }
        val executor = CapturingSettlementExecutor(jsonResponse(valid))

        client(executor).getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext).join()

        assertEquals(
            "/api/v1/nexus/private-settlements/legs/${payload.pathComponent()}/audit-capsule",
            executor.request.uri.path,
        )
        assertEquals("POST", executor.request.method)
        assertContentEquals(auditorCapsuleRequest().bytes(), executor.request.body)
        assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
        assertTrue(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))

        val invalidHeights = listOf<Any?>(
            0L,
            -1L,
            BigDecimal("105.0"),
            "105",
            BigInteger("18446744073709551616"),
        )
        invalidHeights.forEachIndexed { index, height ->
            val invalid = LinkedHashMap(valid)
            invalid["authoritative_height"] = height
            val error = assertFailsWith<java.util.concurrent.CompletionException>("case $index") {
                client(CapturingSettlementExecutor(jsonResponse(invalid)))
                    .getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext)
                    .join()
            }
            assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1, "case $index")
        }
    }

    @Test
    fun restrictedResponsesPassExactBytesAndBindingsToTheConfiguredVerifier() {
        val responses = fixture.objectField("responses")
        val verifier = RecordingSettlementResponseVerifier()
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"32".repeat(32)}",
        ) { ByteArray(64) { 8 } }

        val committeeRaw = (
            " \n" + JsonEncoder.encode(committeeProofResponse()) + "\n"
        ).toByteArray(StandardCharsets.UTF_8)
        val committeeExecutor = CapturingSettlementExecutor(rawJsonResponse(committeeRaw))
        client(committeeExecutor, verifier).getCommitteeProof(payload, roleContext).join()

        assertContentEquals(committeeRaw, verifier.committeeResponse)
        assertContentEquals(TestNetworkIds.canonical().bytes(), verifier.committeeNetwork)
        assertContentEquals(payload.bytes(), verifier.committeePayload)

        val capsuleRaw = JsonEncoder.encode(responses.objectField("auditor_capsule"))
            .toByteArray(StandardCharsets.UTF_8)
        val capsuleExecutor = CapturingSettlementExecutor(rawJsonResponse(capsuleRaw))
        val capsuleRequest = auditorCapsuleRequest()
        client(capsuleExecutor, verifier).getAuditorCapsule(payload, capsuleRequest, roleContext).join()

        assertContentEquals(capsuleRaw, verifier.capsuleResponse)
        assertContentEquals(capsuleRequest.bytes(), verifier.capsuleRequest)
        assertContentEquals(capsuleExecutor.request.body, verifier.capsuleRequest)
        assertContentEquals(TestNetworkIds.canonical().bytes(), verifier.capsuleNetwork)
        assertContentEquals(payload.bytes(), verifier.capsulePayload)
        assertEquals(roleContext.publicKey(), verifier.capsuleAuditorPublicKey)

        val approvalRequest = auditApprovalRequest()
        val exactApprovalRequest = approvalRequest.bytes()
        val approvalRaw = JsonEncoder.encode(responses.objectField("audit_approval"))
            .toByteArray(StandardCharsets.UTF_8)
        val approvalExecutor = CapturingSettlementExecutor(rawJsonResponse(approvalRaw))
        client(approvalExecutor, verifier)
            .submitAuditApproval(payload, approvalRequest, roleContext)
            .join()

        assertContentEquals(approvalRaw, verifier.approvalResponse)
        assertContentEquals(exactApprovalRequest, verifier.approvalRequest)
        assertContentEquals(approvalExecutor.request.body, verifier.approvalRequest)
        assertContentEquals(TestNetworkIds.canonical().bytes(), verifier.approvalNetwork)
        assertContentEquals(payload.bytes(), verifier.approvalPayload)
        assertEquals(roleContext.publicKey(), verifier.approvalAuditorPublicKey)
        assertEquals(3, verifier.availabilityChecks)
    }

    @Test
    fun retainedLegReadsSignAndVerifyTheExactRouteBodyAndResponse() {
        val role = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"35".repeat(32)}",
        ) { ByteArray(64) { 11 } }
        val operations = listOf(
            AtomicPrivateSettlementOperationV1.RETAINED_PROOF,
            AtomicPrivateSettlementOperationV1.RETAINED_CAPSULE,
        )
        for (operation in operations) {
            val proof = operation == AtomicPrivateSettlementOperationV1.RETAINED_PROOF
            val requestBody = linkedMapOf<String, Any?>(
                "manifest" to mapOf("network_id" to TestNetworkIds.canonical().literal),
                "availability" to mapOf("certificate" to "request-fixture"),
            )
            if (!proof) requestBody["audit_policy"] = mapOf("policy" to "requested-policy")
            val request = AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
                operation, JsonEncoder.encode(requestBody).toByteArray(StandardCharsets.UTF_8),
            )
            val response = if (proof) {
                committeeProofResponse() - setOf("audit_approvals", "lifecycle") + ("authoritative_height" to 43)
            } else {
                fixture.objectField("responses").objectField("auditor_capsule") - setOf("lifecycle", "responder_attestation")
            }
            val raw = ("  " + JsonEncoder.encode(response) + "\n").toByteArray(StandardCharsets.UTF_8)
            val executor = CapturingSettlementExecutor(rawJsonResponse(raw))
            val verifier = RecordingSettlementResponseVerifier()
            val client = client(executor, verifier)
            val received = if (proof) {
                client.getRetainedProof(payload, request, role).join()
            } else {
                client.getRetainedCapsule(payload, request, role).join()
            }
            assertEquals("/api" + operation.path.replace("{payload_digest}", payload.pathComponent()), executor.request.uri.path)
            assertEquals("POST", executor.request.method)
            assertEquals(RequestReplayPolicy.ONE_SHOT, executor.request.replayPolicy)
            assertTrue(executor.request.headers.containsKey(OperatorRequestSigner.HEADER_SIGNATURE))
            assertFalse(executor.request.headers.containsKey(CanonicalRequestSigner.HEADER_SIGNATURE))
            assertContentEquals(request.bytes(), executor.request.body)
            assertEquals(operation, verifier.retainedOperation)
            assertContentEquals(executor.request.body, verifier.retainedRequest)
            assertContentEquals(raw, verifier.retainedResponse)
            assertContentEquals(raw, received.bytes())
            assertContentEquals(TestNetworkIds.canonical().bytes(), verifier.retainedNetwork)
            assertContentEquals(payload.bytes(), verifier.retainedPayload)
            assertTrue(received.toString().contains("[REDACTED]"))

            val unavailable = object : AtomicPrivateSettlementResponseVerifierV1 by verifier {
                override fun requireRetainedReadsAvailable() = error("retained verifier unavailable")
            }
            val unused = CapturingSettlementExecutor(rawJsonResponse(raw))
            val unavailableClient = client(unused, unavailable)
            assertFailsWith<java.util.concurrent.CompletionException> {
                if (proof) unavailableClient.getRetainedProof(payload, request, role).join()
                else unavailableClient.getRetainedCapsule(payload, request, role).join()
            }
            assertEquals(0, unused.invocationCount)
            assertFailsWith<IllegalArgumentException> {
                if (proof) unavailableClient.getRetainedCapsule(payload, request, role)
                else unavailableClient.getRetainedProof(payload, request, role)
            }
            assertEquals(0, unused.invocationCount)
            val rejected = client(
                CapturingSettlementExecutor(rawJsonResponse(raw)),
                RecordingSettlementResponseVerifier(rejectionMessage = "retained verification failed"),
            )
            val failure = assertFailsWith<java.util.concurrent.CompletionException> {
                if (proof) rejected.getRetainedProof(payload, request, role).join()
                else rejected.getRetainedCapsule(payload, request, role).join()
            }
            assertEquals("atomic private settlement response is invalid", failure.cause?.message)
        }
    }

    @Test
    fun retainedNativeVerifiersRejectMalformedMaterialUnderTheRequestedIdentity() {
        val verifier = AtomicPrivateSettlementNativeResponseVerifierV1
        verifier.requireRetainedReadsAvailable()
        val vectors = fixture.objectField("retained_vectors")
        val network = vectors.stringField("network_hex").hexToByteArray()
        val digest = vectors.stringField("payload_hex").hexToByteArray()
        val substituted = digest.copyOf()
        substituted[0] = (substituted[0].toInt() xor 1).toByte()
        val malformed = "{}".toByteArray(StandardCharsets.UTF_8)
        val cases = listOf(
            "proof" to verifier::verifyRetainedProofResponse,
            "capsule" to verifier::verifyRetainedCapsuleResponse,
        )
        for ((kind, verify) in cases) {
            val request = JsonEncoder.encode(vectors.objectField("${kind}_request")).toByteArray(StandardCharsets.UTF_8)
            val fields = vectors.objectField("${kind}_response")
            val response = JsonEncoder.encode(fields).toByteArray(StandardCharsets.UTF_8)
            verify(response, request, network, digest)
            if (kind == "proof") {
                val encoded = fields.stringField("proof")
                val proof = Base64.getDecoder().decode(encoded)
                assertTrue(encoded.endsWith("=") && Base64.getEncoder().encodeToString(proof) == encoded)
                // Keep the signed bytes intact and vary only their JSON representation.
                val alternatives = listOf(proof.map { it.toInt() and 0xff }, encoded.removeSuffix("="))
                for (alternative in alternatives) {
                    val changed = JsonEncoder.encode(fields + ("proof" to alternative))
                    assertFailsWith<IllegalStateException> {
                        verify(changed.toByteArray(StandardCharsets.UTF_8), request, network, digest)
                    }
                }
            }
            assertFailsWith<IllegalStateException> {
                verify(response, request, network, substituted)
            }
            assertFailsWith<IllegalStateException> {
                verify(malformed, malformed, TestNetworkIds.canonical().bytes(), payload.bytes())
            }
            assertFailsWith<IllegalArgumentException> {
                verify(malformed, ByteArray(0), TestNetworkIds.canonical().bytes(), payload.bytes())
            }
            assertFailsWith<IllegalArgumentException> {
                verify(malformed, malformed, ByteArray(31), payload.bytes())
            }
        }
    }

    @Test
    fun missingVerifierFailsEveryRestrictedRouteBeforeHttpWithRedactedError() {
        val responses = fixture.objectField("responses")
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"33".repeat(32)}",
        ) { ByteArray(64) { 9 } }
        val cases = listOf(
            Pair(
                CapturingSettlementExecutor(jsonResponse(committeeProofResponse())),
                { client: AtomicPrivateSettlementToriiClientV1 ->
                    client.getCommitteeProof(payload, roleContext)
                },
            ),
            Pair(
                CapturingSettlementExecutor(jsonResponse(responses.objectField("auditor_capsule"))),
                { client: AtomicPrivateSettlementToriiClientV1 ->
                    client.getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext)
                },
            ),
            Pair(
                CapturingSettlementExecutor(jsonResponse(responses.objectField("audit_approval"))),
                { client: AtomicPrivateSettlementToriiClientV1 ->
                    client.submitAuditApproval(payload, auditApprovalRequest(), roleContext)
                },
            ),
        )

        cases.forEachIndexed { index, (executor, operation) ->
            val error = assertFailsWith<java.util.concurrent.CompletionException>("case $index") {
                operation(client(executor, null)).join()
            }
            assertEquals(0, executor.invocationCount, "case $index")
            assertEquals(
                "atomic private settlement response is invalid",
                error.cause?.message,
                "case $index",
            )
            assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1, "case $index")
        }
    }

    @Test
    fun rejectingVerifierFailsClosedWithoutLeakingItsDiagnostic() {
        val canary = "APS_NATIVE_VERIFIER_SECRET_CANARY_72C0"
        val verifier = RecordingSettlementResponseVerifier(rejectionMessage = canary)
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"34".repeat(32)}",
        ) { ByteArray(64) { 10 } }
        val executor = CapturingSettlementExecutor(
            jsonResponse(fixture.objectField("responses").objectField("auditor_capsule")),
        )

        val error = assertFailsWith<java.util.concurrent.CompletionException> {
            client(executor, verifier)
                .getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext)
                .join()
        }

        assertEquals(1, executor.invocationCount)
        assertEquals("atomic private settlement response is invalid", error.cause?.message)
        assertFalse(renderThrowable(error).contains(canary))
    }

    @Test
    fun restrictedAttestationsBindNetworkPayloadResponderSignatureCountsAndEncoding() {
        val responses = fixture.objectField("responses")
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"13".repeat(32)}",
        ) { message -> ByteArray(64) { index -> (message.size + index + 3).toByte() } }

        fun changedAttestation(
            source: Map<String, Any?>,
            updateBody: MutableMap<String, Any?>.() -> Unit = {},
        ): Map<String, Any?> {
            val changed = LinkedHashMap(source)
            val attestation = LinkedHashMap(source.objectField("responder_attestation"))
            val body = LinkedHashMap(attestation.objectField("body")).apply(updateBody)
            attestation["body"] = body
            changed["responder_attestation"] = attestation
            return changed
        }

        val capsule = responses.objectField("auditor_capsule")
        val invalidCapsules = listOf(
            changedAttestation(capsule, { this["network_id"] = identifiers.stringField("payload_json") }),
            changedAttestation(capsule, { this["payload_digest"] = identifiers.stringField("bundle_json") }),
            changedAttestation(capsule, { this["responder"] = "" }),
        ) + malformedMemberSignatureCandidates(capsule)
        invalidCapsules.forEachIndexed { index, candidate ->
            val error = assertFailsWith<java.util.concurrent.CompletionException>("capsule $index") {
                client(CapturingSettlementExecutor(jsonResponse(candidate)))
                    .getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext)
                    .join()
            }
            assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1, "capsule $index")
        }

        val approval = responses.objectField("audit_approval")
        val invalidApprovals = listOf(
            changedAttestation(approval, { this["network_id"] = identifiers.stringField("payload_json") }),
            changedAttestation(approval, { this["payload_digest"] = identifiers.stringField("bundle_json") }),
            LinkedHashMap(approval).apply { this["collected"] = 2L },
            LinkedHashMap(approval).apply { this["required"] = 0L },
            LinkedHashMap(approval).apply { this["leg_ordinal"] = 255L },
            LinkedHashMap(approval).apply { this["newly_recorded"] = 1L },
            LinkedHashMap(approval).apply {
                this["lifecycle"] = mapOf("status" to "collecting", "value" to null)
            },
            changedAttestation(approval, { this["responder"] = "" }),
        ) + malformedMemberSignatureCandidates(approval)
        fun routeSubstitution(field: String, replacement: Any): Map<String, Any?> {
            val substitution = LinkedHashMap(approval)
            val authority = LinkedHashMap(substitution.objectField("committee_authority"))
            val route = LinkedHashMap(authority.objectField("route"))
            route[field] = replacement
            authority["route"] = route
            substitution["committee_authority"] = authority
            return substitution
        }
        val authoritySubstitutions = listOf(
            routeSubstitution("dataspace_id", 8L),
            routeSubstitution("lane_id", 4L),
            routeSubstitution("lane_incarnation", identifiers.stringField("bundle_json")),
            changedAttestation(
                approval,
                { this["authority_digest"] = identifiers.stringField("bundle_json") },
            ),
        )
        val expired = LinkedHashMap(approval)
        expired["authoritative_height"] = 201L
        expired["responder_attestation"] = changedAttestation(
            approval,
            { this["authoritative_height"] = 201L },
        )["responder_attestation"]
        val boundInvalidApprovals = invalidApprovals + authoritySubstitutions + expired
        boundInvalidApprovals.forEachIndexed { index, candidate ->
            val request = auditApprovalRequest()
            val error = assertFailsWith<java.util.concurrent.CompletionException>("approval $index") {
                client(CapturingSettlementExecutor(jsonResponse(candidate)))
                    .submitAuditApproval(payload, request, roleContext)
                    .join()
            }
            assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1, "approval $index")
        }

        val wrongNetworkContext = OperatorSigningContext(
            TestNetworkIds.fromSeed(99),
            "ed0120${"14".repeat(32)}",
        ) { ByteArray(64) { 4 } }
        assertFailsWith<IllegalArgumentException> {
            client(CapturingSettlementExecutor(jsonResponse(capsule)))
                .getAuditorCapsule(payload, auditorCapsuleRequest(), wrongNetworkContext)
        }
        assertFailsWith<IllegalArgumentException> {
            client(CapturingSettlementExecutor(jsonResponse(approval)))
                .submitAuditApproval(
                    payload,
                    auditApprovalRequest(TestNetworkIds.fromSeed(99).literal),
                    roleContext,
                )
        }

        val compressed = TransportResponse.builder()
            .setStatusCode(200)
            .setBody(
                JsonEncoder.encode(responses.objectField("bundle_status_aborted"))
                    .toByteArray(StandardCharsets.UTF_8),
            )
            .addHeader("Content-Type", "application/json")
            .addHeader("Content-Encoding", "gzip")
            .build()
        val encodingError = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(compressed)).getBundleStatus(bundle).join()
        }
        assertTrue(encodingError.cause is AtomicPrivateSettlementToriiExceptionV1)

        assertFailsWith<IllegalArgumentException> {
            AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
                AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
                """{"approval":{"fractional":1e0}}""".toByteArray(StandardCharsets.UTF_8),
            )
        }
    }

    @Test
    fun restrictedAttestationsAdmitAnMlDsa65MemberSignatureFromAnMlDsa65Responder() {
        val responses = fixture.objectField("responses")
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"32".repeat(32)}",
        ) { ByteArray(64) { 8 } }
        val signature = memberSignature("ml_dsa65", 3_309)
        assertEquals(4_412, signature.objectField("signature").stringField("bytes").length)
        for (responder in listOf(mlDsa65Responder(), mlDsa65Responder(prefix = ""))) {
            val verifier = RecordingSettlementResponseVerifier()
            val capsule = withResponder(responses.objectField("auditor_capsule"), responder, signature)
            client(CapturingSettlementExecutor(jsonResponse(capsule)), verifier)
                .getAuditorCapsule(payload, auditorCapsuleRequest(), roleContext)
                .join()
            assertContentEquals(
                JsonEncoder.encode(capsule).toByteArray(StandardCharsets.UTF_8),
                verifier.capsuleResponse,
            )
            val approval = withResponder(responses.objectField("audit_approval"), responder, signature)
            client(CapturingSettlementExecutor(jsonResponse(approval)), verifier)
                .submitAuditApproval(payload, auditApprovalRequest(), roleContext)
                .join()
            assertContentEquals(
                JsonEncoder.encode(approval).toByteArray(StandardCharsets.UTF_8),
                verifier.approvalResponse,
            )
        }
    }

    @Test
    fun publicBundleQueriesRemainUnsignedBoundedAndValidateReceiptIdentity() {
        val responses = fixture.objectField("responses")
        val statusExecutor = CapturingSettlementExecutor(
            jsonResponse(responses.objectField("bundle_status_aborted")),
        )
        client(statusExecutor).getBundleStatus(bundle).join()
        assertEquals(RequestReplayPolicy.RETRY_SAFE, statusExecutor.request.replayPolicy)
        assertTrue(statusExecutor.request.headers.keys.none { it.startsWith("X-Iroha", true) })

        val receiptExecutor = CapturingSettlementExecutor(
            jsonResponse(responses.objectField("receipt_pending")),
        )
        client(receiptExecutor).getBundleReceipt(bundle).join()
        assertEquals(
            "/api/v1/nexus/private-settlements/bundles/${bundle.pathComponent()}/receipt",
            receiptExecutor.request.uri.path,
        )

        val wrongReceiptStatus = assertFailsWith<java.util.concurrent.CompletionException> {
            client(
                CapturingSettlementExecutor(
                    jsonResponse(responses.objectField("receipt_pending"), statusCode = 201),
                ),
            ).getBundleReceipt(bundle).join()
        }
        assertTrue(wrongReceiptStatus.cause is AtomicPrivateSettlementToriiExceptionV1)

        val substituted = LinkedHashMap(responses.objectField("receipt_pending"))
        val value = LinkedHashMap(substituted.objectField("value"))
        value["bundle_id"] = identifiers.stringField("payload_json")
        substituted["value"] = value
        val error = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(substituted)))
                .getBundleReceipt(bundle)
                .join()
        }
        assertTrue(error.cause is AtomicPrivateSettlementToriiExceptionV1)
    }

    @Test
    fun pendingReceiptHasOnlyBundleIdentityAndRetainsCanonicalBytes() {
        val pending = fixture.objectField("responses").objectField("receipt_pending")
        assertEquals(setOf("bundle_id"), pending.objectField("value").keys)
        val encoded = JsonEncoder.encode(pending).toByteArray(StandardCharsets.UTF_8)
        val executor = CapturingSettlementExecutor(rawJsonResponse(encoded))
        val response = client(executor, verifier = null).getBundleReceipt(bundle).join()
        assertContentEquals(encoded, response.bytes())
        val returned = response.bytes()
        returned.fill(0)
        assertContentEquals(encoded, response.bytes())
        assertEquals(1, executor.invocationCount)
        assertEquals(RequestReplayPolicy.RETRY_SAFE, executor.request.replayPolicy)
        assertTrue(executor.request.headers.keys.none { it.startsWith("X-Iroha", true) })
        response.close()
        assertFailsWith<IllegalStateException> { response.bytes() }
    }

    @Test
    fun pendingReceiptRejectsLifecycleAliasesFieldDriftAndUnknownTags() {
        val pending = fixture.objectField("responses").objectField("receipt_pending")
        val value = pending.objectField("value")
        val invalidValues = listOf(
            value + ("lifecycle" to mapOf("status" to "prepared", "value" to null)),
            value + ("lifecycle" to null),
            value + ("extra" to true),
            emptyMap<String, Any?>(),
            mapOf("bundle_id" to null),
            mapOf("bundle_id" to identifiers.stringField("payload_json")),
            mapOf("bundle_id" to identifiers.stringField("bundle_hex")),
            null,
            emptyList<Any?>(),
        )
        invalidValues.forEach { invalid ->
            assertInvalidPublicReceipt(pending + ("value" to invalid))
        }
        listOf("absent", "unknown", "Pending", "prepared", null).forEach { tag ->
            assertInvalidPublicReceipt(pending + ("status" to tag))
        }
    }

    @Test
    fun finalizedReceiptBindsOnlyTheNestedManifestBundleIdentity() {
        val finalized = fixture.objectField("responses").objectField("receipt_finalized")
        val value = finalized.objectField("value")
        assertEquals(
            setOf("version", "manifest", "authority_catalog", "legs", "finalized_height"),
            value.keys,
        )
        assertEquals(identifiers.stringField("bundle_json"), value.objectField("manifest")["bundle_id"])
        val encoded = JsonEncoder.encode(finalized).toByteArray(StandardCharsets.UTF_8)
        val response = client(
            CapturingSettlementExecutor(rawJsonResponse(encoded)),
            verifier = null,
        ).getBundleReceipt(bundle).join()
        assertContentEquals(encoded, response.bytes())
        response.close()

        // The fixture checks transport shape and identity, not cryptographic receipt validity.
        val manifest = value.objectField("manifest")
        listOf(
            value + ("bundle_id" to identifiers.stringField("bundle_json")),
            value + ("extra" to true),
            value + ("manifest" to (manifest + ("bundle_id" to identifiers.stringField("payload_json")))),
            value + ("manifest" to (manifest - "bundle_id")),
            value + ("manifest" to null),
            value + ("manifest" to emptyList<Any?>()),
            (value + ("bundle_id" to identifiers.stringField("bundle_json"))) +
                ("manifest" to emptyMap<String, Any?>()),
        ).forEach { invalid ->
            assertInvalidPublicReceipt(finalized + ("value" to invalid))
        }
        value.keys.forEach { missing ->
            assertInvalidPublicReceipt(finalized + ("value" to (value - missing)))
        }
    }

    @Test
    fun abortedReceiptRetainsItsDirectBundleIdentityBinding() {
        val aborted = fixture.objectField("responses").objectField("receipt_aborted")
        val value = aborted.objectField("value")
        assertEquals(identifiers.stringField("bundle_json"), value["bundle_id"])
        val encoded = JsonEncoder.encode(aborted).toByteArray(StandardCharsets.UTF_8)
        val response = client(
            CapturingSettlementExecutor(rawJsonResponse(encoded)),
            verifier = null,
        ).getBundleReceipt(bundle).join()
        assertContentEquals(encoded, response.bytes())
        response.close()
        assertInvalidPublicReceipt(aborted + ("value" to (value - "bundle_id")))
        assertInvalidPublicReceipt(
            aborted + ("value" to (value + ("bundle_id" to identifiers.stringField("payload_json")))),
        )
    }

    @Test
    fun pendingShapedHttpNotFoundAndTransportFailuresRemainErrors() {
        val pending = fixture.objectField("responses").objectField("receipt_pending")
        val executor = CapturingSettlementExecutor(jsonResponse(pending, statusCode = 404))
        val missing = assertFailsWith<java.util.concurrent.CompletionException> {
            client(executor, verifier = null).getBundleReceipt(bundle).join()
        }
        val failure = missing.cause
        assertTrue(failure is AtomicPrivateSettlementToriiExceptionV1)
        assertEquals("atomic private settlement request failed with HTTP 404", failure.message)
        assertEquals(null, failure.cause)
        assertEquals(1, executor.invocationCount)

        val unavailable = java.io.IOException("test transport unavailable")
        val failedExecutor = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> =
                CompletableFuture<TransportResponse>().apply { completeExceptionally(unavailable) }
        }
        val transport = assertFailsWith<java.util.concurrent.CompletionException> {
            client(failedExecutor, verifier = null).getBundleReceipt(bundle).join()
        }
        val transportFailure = transport.cause
        assertTrue(transportFailure is AtomicPrivateSettlementToriiExceptionV1)
        assertEquals("atomic private settlement request failed", transportFailure.message)
        assertTrue(transportFailure.cause === unavailable)
    }

    @Test
    fun rejectCodesAreAllowlistedBeforeEnteringPublicStatusErrors() {
        fun rejectionMessage(rejectCode: String): String {
            val rejection = TransportResponse.builder()
                .setStatusCode(403)
                .addHeader("X-Iroha-Reject-Code", rejectCode)
                .build()
            val error = assertFailsWith<java.util.concurrent.CompletionException> {
                client(CapturingSettlementExecutor(rejection)).getBundleStatus(bundle).join()
            }
            val failure = error.cause as AtomicPrivateSettlementToriiExceptionV1
            return failure.message.orEmpty()
        }

        assertEquals(
            "atomic private settlement request failed with HTTP 403; " +
                "reject_code=APS_POLICY_DENIED",
            rejectionMessage("APS_POLICY_DENIED"),
        )

        val oversized = "A".repeat(129)
        val oversizedMessage = rejectionMessage(oversized)
        assertEquals("atomic private settlement request failed with HTTP 403", oversizedMessage)
        assertFalse(oversizedMessage.contains(oversized))

        val secretShaped = "memo=LEAK_CANARY_987654"
        val secretShapedMessage = rejectionMessage(secretShaped)
        assertEquals("atomic private settlement request failed with HTTP 403", secretShapedMessage)
        assertFalse(secretShapedMessage.contains(secretShaped))
    }

    @Test
    fun operationSubstitutionMalformedJsonAndSecretErrorBodiesFailClosed() {
        assertFailsWith<IllegalArgumentException> {
            AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
                AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
                """{"approval":{},"approval":{}}""".toByteArray(StandardCharsets.UTF_8),
            )
        }
        assertFailsWith<IllegalArgumentException> {
            AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
                AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
                byteArrayOf(0x7b, 0x22, 0xc3.toByte(), 0x28, 0x22, 0x7d),
            )
        }

        val executor = CapturingSettlementExecutor(
            TransportResponse.builder()
                .setStatusCode(400)
                .setBody("memo=LEAK_CANARY amount=987654".toByteArray(StandardCharsets.UTF_8))
                .addHeader("Content-Type", "text/plain")
                .addHeader("X-Iroha-Reject-Code", "memo=LEAK_CANARY_987654")
                .build(),
        )
        val client = client(executor)
        val wrong = AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
            AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
            """{"transaction":{}}""".toByteArray(StandardCharsets.UTF_8),
        )
        val keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val auth = ToriiCanonicalRequestAuth("alice@universal", RequestSigner.ed25519(keyPair.private), TestEd25519Keys.rawPublicKey(keyPair.public))
        assertFailsWith<IllegalArgumentException> { client.uploadLeg(wrong, auth) }

        val approval = auditApprovalRequest()
        val roleContext = OperatorSigningContext(
            TestNetworkIds.canonical(),
            "ed0120${"22".repeat(32)}",
        ) { ByteArray(64) { 7 } }
        val error = assertFailsWith<java.util.concurrent.CompletionException> {
            client.submitAuditApproval(payload, approval, roleContext).join()
        }
        val message = error.cause?.message.orEmpty()
        assertFalse(message.contains("LEAK_CANARY"))
        assertFalse(message.contains("987654"))

        val responseCanary = "APS_PRIVATE_KEY_RESPONSE_CANARY_9F48A3"
        val secretKey = "private_key_$responseCanary"
        val malformedResponse = TransportResponse.builder()
            .setStatusCode(200)
            .setBody(
                """{"$secretKey":"first","$secretKey":"second"}"""
                    .toByteArray(StandardCharsets.UTF_8),
            )
            .addHeader("Content-Type", "application/json")
            .build()
        val malformedError = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(malformedResponse)).getBundleReceipt(bundle).join()
        }
        val responseFailure = malformedError.cause
        assertTrue(responseFailure is AtomicPrivateSettlementToriiExceptionV1)
        assertEquals("atomic private settlement response is invalid", responseFailure.message)
        assertTrue(responseFailure.cause == null)
        assertFalse(malformedError.toString().contains(responseCanary))
        assertFalse(responseFailure.toString().contains(responseCanary))
        assertFalse(renderThrowable(malformedError).contains(responseCanary))

        val redirectedResponse = TransportResponse(
            200,
            JsonEncoder.encode(fixture.objectField("responses").objectField("bundle_status_aborted"))
                .toByteArray(StandardCharsets.UTF_8),
            "",
            mapOf("Content-Type" to listOf("application/json")),
            URI.create("https://collector.invalid/status"),
            true,
        )
        assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(redirectedResponse)).getBundleStatus(bundle).join()
        }
    }

    private fun assertInvalidPublicReceipt(receipt: Map<String, Any?>) {
        val error = assertFailsWith<java.util.concurrent.CompletionException> {
            client(CapturingSettlementExecutor(jsonResponse(receipt)), verifier = null)
                .getBundleReceipt(bundle)
                .join()
        }
        val failure = error.cause
        assertTrue(failure is AtomicPrivateSettlementToriiExceptionV1)
        assertEquals("atomic private settlement response is invalid", failure.message)
        assertEquals(null, failure.cause)
    }

    private fun client(
        executor: HttpTransportExecutor,
        verifier: AtomicPrivateSettlementResponseVerifierV1? =
            AcceptingSettlementResponseVerifier,
    ): AtomicPrivateSettlementToriiClientV1 =
        AtomicPrivateSettlementToriiClientV1.builder()
            .executor(executor)
            .baseUri(URI.create("https://torii.example/api"))
            .localSigningContext(LocalSigningContext(TestNetworkIds.canonical()))
            .responseVerifier(verifier)
            .build()

    private fun committeeProofResponse(): Map<String, Any?> = linkedMapOf(
        "manifest" to emptyMap<String, Any?>(),
        "audit_policy" to emptyMap<String, Any?>(),
        "committee_authority" to emptyMap<String, Any?>(),
        "statement" to emptyMap<String, Any?>(),
        "proof" to fixture.objectField("responses").objectField("committee_proof").stringField("proof"),
        "delta" to emptyMap<String, Any?>(),
        "audit_approvals" to emptyList<Any?>(),
        "audit_capsule_digest" to identifiers.stringField("payload_json"),
        "availability" to emptyMap<String, Any?>(),
        "lifecycle" to emptyMap<String, Any?>(),
    )

    private fun bundleRequest(): AtomicPrivateSettlementPreparedRequestV1 =
        AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
            AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
            """{"transaction":{}}""".toByteArray(StandardCharsets.UTF_8),
        )

    private fun auditorCapsuleRequest(): AtomicPrivateSettlementPreparedRequestV1 =
        AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
            AtomicPrivateSettlementOperationV1.AUDITOR_CAPSULE,
            JsonEncoder.encode(
                linkedMapOf(
                    "audit_policy" to fixture.objectField("responses")
                        .objectField("auditor_capsule")
                        .objectField("access_audit_policy"),
                ),
            ).toByteArray(StandardCharsets.UTF_8),
        )

    private fun auditApprovalRequest(
        networkId: String = TestNetworkIds.canonical().literal,
        legOrdinal: Int = 0,
        expiryHeight: Long = 200,
    ): AtomicPrivateSettlementPreparedRequestV1 {
        val acknowledgement = fixture.objectField("responses").objectField("audit_approval")
        val body = linkedMapOf<String, Any?>(
            "version" to 1,
            "network_id" to networkId,
            "bundle_id" to identifiers.stringField("bundle_json"),
            "leg_ordinal" to legOrdinal,
            "route" to acknowledgement.objectField("committee_authority").objectField("route"),
            "auditor_id" to "auditor-test",
            "audit_policy_digest" to identifiers.stringField("payload_json"),
            "audit_key_epoch" to 1,
            "statement_digest" to identifiers.stringField("payload_json"),
            "proof_digest" to identifiers.stringField("payload_json"),
            "capsule_digest" to identifiers.stringField("payload_json"),
            "delta_digest" to identifiers.stringField("payload_json"),
            "anchor_root" to "11".repeat(32),
            "authority_digest" to acknowledgement.objectField("responder_attestation")
                .objectField("body")
                .stringField("authority_digest"),
            "authority_context_height" to 100,
            "expiry_height" to expiryHeight,
        )
        val request = linkedMapOf<String, Any?>(
            "audit_policy" to fixture.objectField("responses")
                .objectField("auditor_capsule")
                .objectField("access_audit_policy"),
            "approval" to linkedMapOf(
                "body" to body,
                "signature" to "opaque-native-signature",
            ),
        )
        return AtomicPrivateSettlementPreparedRequestV1.fromNativePreparedJson(
            AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
            JsonEncoder.encode(request).toByteArray(StandardCharsets.UTF_8),
        )
    }

    private fun leb128Hex(value: Int): String {
        val out = StringBuilder()
        var remaining = value
        do {
            val low = remaining and 0x7f
            remaining = remaining ushr 7
            out.append("%02x".format(if (remaining == 0) low else low or 0x80))
        } while (remaining != 0)
        return out.toString()
    }

    /**
     * Canonical ML-DSA-65 PeerId: multicodec `0xee` and the payload length as lowercase LEB128
     * hex, then the 1952-byte key in uppercase hex.
     */
    private fun mlDsa65Responder(prefix: String = "ml-dsa:", fill: Int = 0x5a): String =
        prefix + leb128Hex(0xee) + leb128Hex(1_952) + "%02X".format(fill).repeat(1_952)

    private fun taggedSignature(suite: Any?, signature: Any?): Map<String, Any?> =
        linkedMapOf("suite" to suite, "signature" to signature)

    private fun memberSignature(suite: String, length: Int): Map<String, Any?> =
        taggedSignature(
            suite,
            linkedMapOf("bytes" to Base64.getEncoder().encodeToString(ByteArray(length) { 1 })),
        )

    private fun withResponder(
        source: Map<String, Any?>,
        responder: String,
        signature: Any?,
    ): Map<String, Any?> {
        val changed = LinkedHashMap(source)
        val attestation = LinkedHashMap(source.objectField("responder_attestation"))
        val body = LinkedHashMap(attestation.objectField("body"))
        body["responder"] = responder
        attestation["body"] = body
        attestation["signature"] = signature
        changed["responder_attestation"] = attestation
        return changed
    }

    /** Suite-tagged signatures the syntax preflight refuses before native verification. */
    private fun malformedMemberSignatureCandidates(
        valid: Map<String, Any?>,
    ): List<Map<String, Any?>> {
        val attestation = valid.objectField("responder_attestation")
        val blsResponder = attestation.objectField("body").stringField("responder")
        val blsBytes = attestation.objectField("signature").objectField("signature").stringField("bytes")
        val mlDsa = memberSignature("ml_dsa65", 3_309)
        val mlDsaBytes = mlDsa.objectField("signature").stringField("bytes")
        val blsSignatures = listOf<Any?>(
            // The bare base64 string used before suite tags.
            blsBytes,
            "AQ==",
            null,
            emptyList<Any?>(),
            taggedSignature("ml_dsa87", mapOf("bytes" to blsBytes)),
            taggedSignature("BLS_NORMAL", mapOf("bytes" to blsBytes)),
            taggedSignature(1L, mapOf("bytes" to blsBytes)),
            linkedMapOf("suite" to "bls_normal", "signature" to mapOf("bytes" to blsBytes), "extra" to 1L),
            mapOf("suite" to "bls_normal"),
            mapOf("signature" to mapOf("bytes" to blsBytes)),
            taggedSignature("bls_normal", mapOf("bytes" to blsBytes, "extra" to 1L)),
            taggedSignature("bls_normal", emptyMap<String, Any?>()),
            taggedSignature("bls_normal", blsBytes),
            memberSignature("bls_normal", 95),
            memberSignature("bls_normal", 97),
            memberSignature("bls_normal", 3_309),
            // Non-canonical alphabets and spellings of 96 bytes.
            taggedSignature("bls_normal", mapOf("bytes" to blsBytes.dropLast(1) + "-")),
            taggedSignature("bls_normal", mapOf("bytes" to blsBytes.dropLast(1) + "_")),
            taggedSignature("bls_normal", mapOf("bytes" to " " + blsBytes.drop(1))),
            taggedSignature("bls_normal", mapOf("bytes" to blsBytes.dropLast(4) + "AQE=")),
        )
        val mlDsaSignatures = listOf<Any?>(
            memberSignature("ml_dsa65", 3_308),
            memberSignature("ml_dsa65", 3_310),
            memberSignature("ml_dsa65", 96),
            taggedSignature("ml_dsa65", mapOf("bytes" to mlDsaBytes.dropLast(1) + "_")),
            taggedSignature("ml_dsa65", mapOf("bytes" to mlDsaBytes.dropLast(4) + "AQE=")),
        )
        // The responder key must be in the signature's suite.
        val suiteMismatches = listOf(
            withResponder(valid, blsResponder, mlDsa),
            withResponder(valid, mlDsa65Responder(), memberSignature("bls_normal", 96)),
        )
        val malformedResponders = listOf(
            mlDsa65Responder(prefix = "ml-dsa-87:"),
            mlDsa65Responder(prefix = "bls_normal:"),
            mlDsa65Responder(fill = 0),
            mlDsa65Responder().lowercase(),
            mlDsa65Responder().dropLast(2),
            " " + mlDsa65Responder(),
        )
        return blsSignatures.map { withResponder(valid, blsResponder, it) } +
            mlDsaSignatures.map { withResponder(valid, mlDsa65Responder(), it) } +
            suiteMismatches +
            malformedResponders.map { withResponder(valid, it, mlDsa) }
    }

    private fun sponsorAuth(): ToriiCanonicalRequestAuth =
        ToriiCanonicalRequestAuth(
            "alice@universal",
            RequestSigner.ed25519(KeyPairGenerator.getInstance("Ed25519").generateKeyPair().private), TestEd25519Keys.publicKey(0x01),
        )

    private fun renderThrowable(error: Throwable): String {
        val output = StringWriter()
        error.printStackTrace(PrintWriter(output))
        return output.toString()
    }

    private fun jsonResponse(
        value: Map<String, Any?>,
        statusCode: Int = 200,
    ): TransportResponse = rawJsonResponse(
        JsonEncoder.encode(value).toByteArray(StandardCharsets.UTF_8),
        statusCode,
    )

    private fun rawJsonResponse(
        body: ByteArray,
        statusCode: Int = 200,
    ): TransportResponse =
        TransportResponse.builder()
            .setStatusCode(statusCode)
            .setBody(body)
            .addHeader("Content-Type", "application/json")
            .build()

    companion object {
        @Suppress("UNCHECKED_CAST")
        private fun loadFixture(): Map<String, Any?> {
            var current: Path? = Paths.get("").toAbsolutePath()
            while (current != null) {
                val candidate = current.resolve(FIXTURE_PATH)
                if (Files.isRegularFile(candidate)) {
                    val parsed = JsonParser.parse(
                        String(Files.readAllBytes(candidate), StandardCharsets.UTF_8),
                    )
                    require(parsed is Map<*, *>) { "settlement fixture must be a JSON object" }
                    return parsed as Map<String, Any?>
                }
                current = current.parent
            }
            error("$FIXTURE_PATH was not found")
        }

        private const val FIXTURE_PATH =
            "fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json"
    }
}

private class CapturingSettlementExecutor(
    private val response: TransportResponse,
) : HttpTransportExecutor {
    lateinit var request: TransportRequest
    var invocationCount: Int = 0
        private set

    override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
        invocationCount += 1
        check(!this::request.isInitialized) { "settlement requests must be dispatched exactly once" }
        this.request = request
        return CompletableFuture.completedFuture(
            TransportResponse(
                response.statusCode,
                response.body,
                response.message,
                response.headers,
                response.finalUri ?: request.uri,
                response.redirected,
            ),
        )
    }
}

private object AcceptingSettlementResponseVerifier :
    AtomicPrivateSettlementResponseVerifierV1 {
    override fun requireAvailable() = Unit

    override fun verifyCommitteeProofResponse(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) = Unit

    override fun verifyRetainedProofResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) = Unit

    override fun verifyRetainedCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) = Unit

    override fun verifyAuditorCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) = Unit

    override fun verifyAuditApprovalResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) = Unit
}

private class RecordingSettlementResponseVerifier(
    private val rejectionMessage: String? = null,
) : AtomicPrivateSettlementResponseVerifierV1 {
    var availabilityChecks: Int = 0
        private set
    var retainedOperation: AtomicPrivateSettlementOperationV1? = null
        private set
    var retainedRequest: ByteArray? = null
        private set
    var retainedResponse: ByteArray? = null
        private set
    var retainedNetwork: ByteArray? = null
        private set
    var retainedPayload: ByteArray? = null
        private set
    var committeeResponse: ByteArray? = null
        private set
    var committeeNetwork: ByteArray? = null
        private set
    var committeePayload: ByteArray? = null
        private set
    var capsuleResponse: ByteArray? = null
        private set
    var capsuleRequest: ByteArray? = null
        private set
    var capsuleNetwork: ByteArray? = null
        private set
    var capsulePayload: ByteArray? = null
        private set
    var capsuleAuditorPublicKey: String? = null
        private set
    var approvalResponse: ByteArray? = null
        private set
    var approvalRequest: ByteArray? = null
        private set
    var approvalNetwork: ByteArray? = null
        private set
    var approvalPayload: ByteArray? = null
        private set
    var approvalAuditorPublicKey: String? = null
        private set

    override fun requireAvailable() {
        availabilityChecks += 1
    }

    override fun verifyCommitteeProofResponse(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        rejectIfConfigured()
        committeeResponse = responseJson.copyOf()
        committeeNetwork = expectedNetworkId.copyOf()
        committeePayload = requestedPayloadDigest.copyOf()
    }

    override fun verifyRetainedProofResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) = recordRetained(
        AtomicPrivateSettlementOperationV1.RETAINED_PROOF,
        responseJson, requestJson, expectedNetworkId, requestedPayloadDigest,
    )

    override fun verifyRetainedCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) = recordRetained(
        AtomicPrivateSettlementOperationV1.RETAINED_CAPSULE,
        responseJson, requestJson, expectedNetworkId, requestedPayloadDigest,
    )

    private fun recordRetained(
        operation: AtomicPrivateSettlementOperationV1,
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        rejectIfConfigured()
        retainedOperation = operation
        retainedResponse = responseJson.copyOf()
        retainedRequest = requestJson.copyOf()
        retainedNetwork = expectedNetworkId.copyOf()
        retainedPayload = requestedPayloadDigest.copyOf()
    }

    override fun verifyAuditorCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) {
        rejectIfConfigured()
        capsuleResponse = responseJson.copyOf()
        capsuleRequest = requestJson.copyOf()
        capsuleNetwork = expectedNetworkId.copyOf()
        capsulePayload = requestedPayloadDigest.copyOf()
        capsuleAuditorPublicKey = auditorPublicKey
    }

    override fun verifyAuditApprovalResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) {
        rejectIfConfigured()
        approvalResponse = responseJson.copyOf()
        approvalRequest = requestJson.copyOf()
        approvalNetwork = expectedNetworkId.copyOf()
        approvalPayload = requestedPayloadDigest.copyOf()
        approvalAuditorPublicKey = auditorPublicKey
    }

    private fun rejectIfConfigured() {
        rejectionMessage?.let { throw IllegalArgumentException(it) }
    }
}

@Suppress("UNCHECKED_CAST")
private fun Any?.asObject(label: String): Map<String, Any?> {
    require(this is Map<*, *>) { "$label must be an object" }
    return this as Map<String, Any?>
}

private fun Map<String, Any?>.objectField(name: String): Map<String, Any?> =
    this[name].asObject(name)

private fun Map<String, Any?>.listField(name: String): List<Any?> {
    val value = this[name]
    require(value is List<*>) { "$name must be an array" }
    return value
}

private fun Map<String, Any?>.stringField(name: String): String {
    val value = this[name]
    require(value is String) { "$name must be a string" }
    return value
}
