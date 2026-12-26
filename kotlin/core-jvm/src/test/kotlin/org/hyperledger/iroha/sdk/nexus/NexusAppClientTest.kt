package org.hyperledger.iroha.sdk.nexus

import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.util.concurrent.CompletableFuture
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.alias.AccountFaucetClaimV1
import org.hyperledger.iroha.sdk.alias.AccountFaucetPolicyV1
import org.hyperledger.iroha.sdk.alias.AccountFaucetPreparedTransactionV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingCurrentStateV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingPlanReceiptV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingPlanRequestV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingPrepareResponseV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingPreparedTransactionV1
import org.hyperledger.iroha.sdk.alias.AccountOnboardingProofRequiredPrepareResponseV1
import org.hyperledger.iroha.sdk.alias.PreparedTransactionSubmitResponseV1
import org.hyperledger.iroha.sdk.alias.PreparedOperationBindingV1
import org.hyperledger.iroha.sdk.client.ClientResponse
import org.hyperledger.iroha.sdk.client.IrohaClient
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.client.PipelineStatusOptions
import org.hyperledger.iroha.sdk.client.ToriiCanonicalRequestAuth
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.IrohaHash
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter

class NexusAppClientTest {

    @Test
    fun `transfer input requires canonical quantity strings`() {
        listOf(" ", "+1", "01", "1e0", "-1", "1.0", "1.2300").forEach { quantity ->
            assertFailsWith<IllegalArgumentException> {
                NexusTransferInput("asset", quantity, "destination", TEST_FEE_PAYMENT)
            }
        }
        assertEquals(
            "1.25",
            NexusTransferInput(
                "asset",
                KotodamaQuantity.parseCanonical("1.25"),
                "destination",
                TEST_FEE_PAYMENT,
            ).quantity,
        )
    }

    @Test
    fun `minimal transfer drafts bind their default lifetime and exact creation time`() {
        val config = NexusAppConfig(
            networkId = TEST_NETWORK_ID,
            chainId = "test-chain",
            chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
            authority = ACCOUNT_ID,
            signingPublicKey = PUBLIC_KEY,
        )
        val client = NexusAppClient(config)
        val codec = NoritoJavaCodecAdapter(config.chainDiscriminant)
        val source = "$ASSET_DEFINITION_ID#$ACCOUNT_ID"
        for (input in listOf(
            NexusTransferInput(source, "1.25", DESTINATION_ACCOUNT_ID, TEST_FEE_PAYMENT),
            NexusTransferInput(source, KotodamaQuantity.parseCanonical("1.25"), DESTINATION_ACCOUNT_ID, TEST_FEE_PAYMENT),
        )) {
            val draft = client.buildTransferDraft(input)
            val payload = codec.decodeTransaction(draft.signable.payloadBytes)
            assertEquals(100_000L, payload.timeToLiveMs)
            assertEquals(payload.timeToLiveMs, draft.input.ttlMs)
            assertEquals(payload.creationTimeMs, draft.input.creationTimeMs)
            assertContentEquals(draft.signable.payloadBytes, client.buildTransferDraft(draft.input).signable.payloadBytes)
        }
        for (ttl in listOf(0L, -1L)) {
            assertFailsWith<IllegalArgumentException> {
                client.buildTransferDraft(
                    NexusTransferInput(source, "1.25", DESTINATION_ACCOUNT_ID, TEST_FEE_PAYMENT, ttlMs = ttl),
                )
            }
        }
    }

    @Test
    fun `transferWithWallet builds signs submits and waits`() {
        val connect = FakeConnect()
        val torii = FakeToriiClient()
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                appId = "sample-app",
                signingPublicKey = PUBLIC_KEY,
            ),
            connectTransport = connect,
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = torii,
        )

        val session = client.startConnect(NexusConnectOptions(walletUriBase = "sora://wallet/connect"))
        val approved = client.awaitApproval(session)
        val approvedSession = assertNotNull(approved.session)
        val receipt = client.transferWithWallet(
            approvedSession,
            sampleInput(),
            NexusFinalizeOptions(waitForFinalStatus = true),
        )

        assertEquals(ACCOUNT_ID, approved.accountId)
        @Suppress("UNCHECKED_CAST")
        val finalStatus = receipt.finalStatus?.get("status") as? Map<String, Any>
        assertEquals("Applied", finalStatus?.get("kind"))
        assertEquals(receipt.transactionHashHex, torii.submittedHash)
        assertEquals(receipt.transactionHashHex, SignedTransactionHasher.hashHex(receipt.signedTransaction))
        assertEquals(AuthorityWitness.single(SigningAlgorithm.ED25519, PUBLIC_KEY), receipt.signedTransaction.authorityWitness())
        assertContentEquals(connect.signature, receipt.signedTransaction.signature())
        val decodedPayload = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
            .decodeTransaction(receipt.signedTransaction.encodedPayload())
        assertTrue(assertNotNull(connect.lastSignable).payloadBytes.isNotEmpty())
        assertFailsWith<IllegalArgumentException> {
            NexusTransferReceipt(
                "aa".repeat(32),
                receipt.signedTransaction,
                receipt.submission,
                receipt.finalStatus,
            )
        }
        val wrongMarkedHash =
            (if (receipt.transactionHashHex[0] == '0') "1" else "0") + receipt.transactionHashHex.drop(1)
        assertFailsWith<IllegalArgumentException> {
            NexusTransferReceipt(
                wrongMarkedHash,
                receipt.signedTransaction,
                receipt.submission,
                receipt.finalStatus,
            )
        }
    }

    @Test
    fun `buildTransferDraft fails closed without signing public key`() {
        val client = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                    authority = ACCOUNT_ID,
                ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
        )

        val error = assertFailsWith<NexusAppError> {
            client.buildTransferDraft(sampleInput())
        }

        assertEquals("missing_signing_public_key", error.code)
    }

    @Test
    fun `buildTransferDraft matches shared fixture payload`() {
        checkSharedTransfer(loadNexusFixture(), "ed25519")
        checkSharedTransfer(loadNexusFixture("fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json"), "ml-dsa")
    }

    @Test
    fun `transfer finalization verifies registered SM2 and GOST controllers`() {
        val chain = AccountAddress.DEFAULT_I105_DISCRIMINANT
        for (algorithm in listOf(SigningAlgorithm.SM2, SigningAlgorithm.GOST_2012_256_A)) {
            val (privateKey, publicKey) = NativeSignerBridge.keypairFromSeed(algorithm, ByteArray(32) { 0x51 })
            val authority = AccountAddress.fromAccount(publicKey, algorithm.wireName).toI105(chain)
            val config = NexusAppConfig(TEST_NETWORK_ID, "test-chain", chain, authority = authority, signingPublicKey = publicKey)
            val client = NexusAppClient(config, toriiClient = FakeToriiClient())
            val input = NexusTransferInput("$ASSET_DEFINITION_ID#$authority", "1", DESTINATION_ACCOUNT_ID, TEST_FEE_PAYMENT, ttlMs = 30_000)
            val signable = client.buildTransferDraft(input).signable
            assertEquals(algorithm.wireName, signable.signatureAlgorithm)
            val signature = NativeSignerBridge.signDetached(algorithm, privateKey, IrohaHash.prehash(signable.payloadBytes))
            val receipt = client.finalizeAndSubmit(signable, NexusWalletSignature(signature, algorithm.wireName), NexusFinalizeOptions(false))
            assertContentEquals(signature, receipt.signedTransaction.signature())
        }
    }

    private fun checkSharedTransfer(fixture: Map<String, Any?>, algorithm: String) {
        val transfer = obj(fixture, "transfer_input")
        val expected = obj(fixture, "expected")
        val approval = obj(obj(fixture, "connect"), "approval_frame")
        val chainDiscriminant = number(transfer, "account_chain_discriminant").toInt()
        val authority = string(transfer, "authority")
        val destination = string(transfer, "destination_account_id")
        val sourceAssetId = string(transfer, "source_asset_id")
        val signingPublicKey = hexToBytes(string(approval, "signing_public_key_hex"))
        val fixtureInput = NexusTransferInput(
            sourceAssetId = sourceAssetId,
            quantity = string(transfer, "quantity"),
            destinationAccountId = destination,
            feePayment = TEST_FEE_PAYMENT,
            creationTimeMs = number(transfer, "creation_time_ms").toLong(),
            ttlMs = number(transfer, "ttl_ms").toLong(),
            nonce = number(transfer, "nonce").toLong(),
            metadata = obj(transfer, "metadata").mapValues { (_, value) -> value as String },
        )
        for (account in listOf(authority, destination, sourceAssetId.substringAfter('#').substringBefore('#'))) {
            val parsed = AccountAddress.parseEncoded(account, chainDiscriminant)
            assertEquals(account, parsed.toI105(chainDiscriminant))
        }
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = NetworkId.parse(string(transfer, "network_id")),
                chainId = string(obj(fixture, "connect"), "chain_id"),
                chainDiscriminant = chainDiscriminant,
                authority = authority,
                signingPublicKey = signingPublicKey,
            ),
            connectTransport = SignatureConnect(hexToBytes(string(expected, "wallet_signature_hex")), algorithm),
            toriiClient = FakeToriiClient(),
            codecAdapter = NoritoJavaCodecAdapter(chainDiscriminant),
        )

        val draft = client.buildTransferDraft(fixtureInput)
        val fixtureSignature = hexToBytes(string(expected, "wallet_signature_hex"))
        val signed = SignedTransaction.builder()
            .setEncodedPayload(draft.signable.payloadBytes)
            .setSignature(fixtureSignature)
            .setAuthorityWitness(AuthorityWitness.single(SigningAlgorithm.fromAlgorithmName(algorithm), signingPublicKey))
            .setSchemaName(NoritoJavaCodecAdapter(chainDiscriminant).schemaName())
            .build()

        assertEquals(string(expected, "payload_hash_hex"), draft.signable.payloadHashHex)
        assertContentEquals(hexToBytes(string(expected, "payload_bytes_hex")), draft.signable.payloadBytes)
        assertEquals(algorithm, draft.signable.signatureAlgorithm)
        val session = NexusConnectSession("session-1", "sora://wallet/connect")
        val signature = client.requestSignature(session, draft.signable)
        val receipt = client.finalizeAndSubmit(draft.signable, signature, NexusFinalizeOptions(false))
        assertEquals(string(expected, "signed_transaction_hash_hex"), SignedTransactionHasher.hashHex(signed))
        assertEquals(receipt.transactionHashHex, SignedTransactionHasher.hashHex(signed))
        if (algorithm == "ml-dsa") {
            val otherPayload = hexToBytes(string(obj(loadNexusFixture(), "expected"), "payload_bytes_hex"))
            val substituted = NexusSignableTransaction(otherPayload, authority, signingPublicKey, algorithm)
            assertEquals("approval_account_mismatch", assertFailsWith<NexusAppError> {
                client.requestSignature(session, substituted)
            }.code)
            assertContentEquals(hexToBytes(string(expected, "signed_transaction_versioned_hex")),
                org.hyperledger.iroha.sdk.tx.norito.SignedTransactionEncoder.encodeVersioned(receipt.signedTransaction))
            assertEquals("unsupported_signature_algorithm", assertFailsWith<NexusAppError> {
                client.finalizeAndSubmit(draft.signable, NexusWalletSignature(fixtureSignature, "ed25519"))
            }.code)
        } else {
            assertTrue(verifyPayloadSignature(signingPublicKey, draft.signable.payloadBytes, fixtureSignature))
            assertEquals(listOf("Submitted", "Applied"), expected["status_sequence"])
        }
    }

    @Test
    fun `Nexus facade rejects wrong-chain transfer and approval accounts`() {
        val fixture = loadNexusFixture()
        val transfer = obj(fixture, "transfer_input")
        val approval = obj(obj(fixture, "connect"), "approval_frame")
        val fixtureChain = number(transfer, "account_chain_discriminant").toInt()
        val authority = string(transfer, "authority")
        val destination = string(transfer, "destination_account_id")
        val sourceAssetId = string(transfer, "source_asset_id")
        val signingPublicKey = hexToBytes(string(approval, "signing_public_key_hex"))
        val wrongChainDestination = AccountAddress
            .parseEncoded(destination, fixtureChain)
            .toI105(fixtureChain + 1)
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = NetworkId.parse(string(transfer, "network_id")),
                chainId = string(obj(fixture, "connect"), "chain_id"),
                chainDiscriminant = fixtureChain,
                authority = authority,
                signingPublicKey = signingPublicKey,
            ),
        )

        val transferError = assertFailsWith<NexusAppError> {
            client.buildTransferDraft(
                NexusTransferInput(
                    sourceAssetId = sourceAssetId,
                    quantity = string(transfer, "quantity"),
                    destinationAccountId = wrongChainDestination,
                    feePayment = TEST_FEE_PAYMENT,
                ),
            )
        }
        assertEquals("invalid_account_id", transferError.code)

        val scopeError = assertFailsWith<NexusAppError> {
            client.buildTransferDraft(
                NexusTransferInput(
                    sourceAssetId = "$sourceAssetId#dataspace:01",
                    quantity = string(transfer, "quantity"),
                    destinationAccountId = destination,
                    feePayment = TEST_FEE_PAYMENT,
                ),
            )
        }
        assertEquals("invalid_account_id", scopeError.code)

        val wrongChainAuthority = AccountAddress
            .parseEncoded(authority, fixtureChain)
            .toI105(fixtureChain + 1)
        val approvalClient = NexusAppClient(
            config = NexusAppConfig(
                networkId = NetworkId.parse(string(transfer, "network_id")),
                chainId = string(obj(fixture, "connect"), "chain_id"),
                chainDiscriminant = fixtureChain,
            ),
            connectTransport = ApprovalConnect(
                NexusApprovedAccount(wrongChainAuthority, signingPublicKey),
            ),
        )
        val approvalError = assertFailsWith<NexusAppError> {
            approvalClient.awaitApproval(
                NexusConnectSession("wrong-chain", "sora://wallet/connect?session=wrong-chain"),
            )
        }
        assertEquals("invalid_account_id", approvalError.code)
    }

    @Test
    fun `finalizeAndSubmit accepts canonical ed25519 algorithm`() {
        val torii = FakeToriiClient()
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = torii,
        )
        val draft = client.buildTransferDraft(sampleInput())
        val signable = draft.signable
        val walletSignature = signPayload(signable.payloadBytes)

        val receipt = client.finalizeAndSubmit(
            signable,
            NexusWalletSignature(walletSignature, "ed25519"),
            NexusFinalizeOptions(waitForFinalStatus = false),
        )

        assertEquals(receipt.transactionHashHex, torii.submittedHash)
        assertEquals(receipt.transactionHashHex, SignedTransactionHasher.hashHex(receipt.signedTransaction))
        assertContentEquals(walletSignature, receipt.signedTransaction.signature())
        assertEquals(AuthorityWitness.single(SigningAlgorithm.ED25519, PUBLIC_KEY), receipt.signedTransaction.authorityWitness())
    }

    @Test
    fun `finalizeAndSubmit rejects unsupported signature algorithm`() {
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(),
        )
        val draft = client.buildTransferDraft(sampleInput())

        for (algorithm in listOf(
            "",
            " ",
            "\t",
            "\n",
            "\u00A0",
            "ed25519 ",
            " ed25519",
            "\ted25519",
            "ed25519\n",
            "ed25519\u00A0",
            "0",
            "0 ",
            " 0",
            "\t0",
            "00",
            "\uFF10",
            "secp256k1",
            "ed\t25519",
            "ed\u000025519",
            "ed\u001F25519",
            "ed\u007F25519",
            "ed\u200B25519",
            "\u0435d25519",
            "ed\uFF0D25519",
            "ED25519",
            "Ed25519",
            " ED25519 ",
        )) {
            val error = assertFailsWith<NexusAppError> {
                client.finalizeAndSubmit(
                    draft.signable,
                    NexusWalletSignature(ByteArray(64) { 0x07 }, algorithm),
                )
            }

            assertEquals("unsupported_signature_algorithm", error.code, algorithm)
        }

        for (algorithm in listOf(
            "",
            " ",
            "ed25519 ",
            " ed25519",
            "0",
            "0 ",
            " 0",
            "00",
            "ED25519",
            "ed\u000025519",
            "ed\u200B25519",
            "\u0435d25519",
        )) {
            val signableError = assertFailsWith<NexusAppError> {
                client.finalizeAndSubmit(
                    NexusSignableTransaction(
                        draft.signable.payloadBytes,
                        draft.signable.authority,
                        draft.signable.signingPublicKey,
                        algorithm,
                    ),
                    NexusWalletSignature(WALLET_SIGNATURE, "ed25519"),
                )
            }
            assertEquals("unsupported_signature_algorithm", signableError.code, algorithm)
        }
    }

    @Test
    fun `requestSignature rejects unsupported algorithms at transport boundary`() {
        val session = NexusConnectSession(
            sessionId = "session-1",
            walletLaunchUri = "sora://wallet/connect?session=session-1",
            approvedAccount = ACCOUNT_ID,
            signingPublicKey = PUBLIC_KEY,
        )
        val signable = NexusAppClient(
            NexusAppConfig(networkId = TEST_NETWORK_ID, chainId = "test-chain", chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID, signingPublicKey = PUBLIC_KEY)
        ).buildTransferDraft(sampleInput()).signable

        for (algorithm in listOf("", "0", "ed25519 ", " 0", "ED25519", "ed\u200B25519")) {
            val connect = SignatureConnect(WALLET_SIGNATURE)
            val client = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
                connectTransport = connect,
                codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            )

            val error = assertFailsWith<NexusAppError> {
                client.requestSignature(
                    session,
                    NexusSignableTransaction(
                        signable.payloadBytes,
                        signable.authority,
                        signable.signingPublicKey,
                        algorithm,
                    ),
                )
            }

            assertEquals("unsupported_signature_algorithm", error.code, algorithm)
            assertEquals(null, connect.lastSignable)
        }

        for (algorithm in listOf("0", "ed25519 ", " 0", "\uFF10", "ed\u000025519", "\u0435d25519")) {
            val connect = SignatureConnect(WALLET_SIGNATURE, algorithm)
            val client = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
                connectTransport = connect,
                codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            )

            val error = assertFailsWith<NexusAppError> {
                client.requestSignature(session, signable)
            }

            assertEquals("unsupported_signature_algorithm", error.code, algorithm)
            assertNotNull(connect.lastSignable)
        }
    }

    @Test
    fun `awaitApproval binds each single controller to its supplied key`() {
        val fixture = loadNexusFixture("fixtures/account/multisig_wire_v1.json")
        @Suppress("UNCHECKED_CAST")
        val accounts = fixture["positive"] as List<Map<String, Any?>>
        val session = NexusConnectSession("session-1", "sora://wallet/connect?session=session-1")
        val config = NexusAppConfig(networkId = TEST_NETWORK_ID, chainId = "test-chain", chainDiscriminant = 753)
        for (entry in accounts.filter { it["policy"] == null }) {
            val account = string(entry, "i105")
            val key = hexToBytes(string(entry, "public_key_hex"))
            fun client(keyBytes: ByteArray) = NexusAppClient(config, ApprovalConnect(NexusApprovedAccount(account, keyBytes)))
            assertContentEquals(key, client(key).awaitApproval(session).signingPublicKey, string(entry, "name"))
            if (entry["name"] == "ml-dsa") {
                val replacement = key.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() }
                assertEquals("approval_account_mismatch", assertFailsWith<NexusAppError> {
                    client(replacement).awaitApproval(session)
                }.code)
            }
        }
        val multisig = accounts.first { it["name"] == "weighted-two" }
        val client = NexusAppClient(config, ApprovalConnect(NexusApprovedAccount(string(multisig, "i105"), ByteArray(32))))
        assertEquals("missing_signing_public_key", assertFailsWith<NexusAppError> { client.awaitApproval(session) }.code)
    }

    @Test
    fun `awaitApproval rejects missing account and signing key`() {
        val missingAccount = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            connectTransport = ApprovalConnect(NexusApprovedAccount(accountId = "")),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
        )
        val missingAccountError = assertFailsWith<NexusAppError> {
            missingAccount.awaitApproval(NexusConnectSession("session-1", "sora://wallet/connect?session=session-1"))
        }
        assertEquals("approval_missing_account", missingAccountError.code)

        val missingKey = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            connectTransport = ApprovalConnect(NexusApprovedAccount(accountId = ACCOUNT_ID)),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
        )
        val missingKeyError = assertFailsWith<NexusAppError> {
            missingKey.awaitApproval(NexusConnectSession("session-1", "sora://wallet/connect?session=session-1"))
        }
        assertEquals("missing_signing_public_key", missingKeyError.code)

        val invalidKey = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            connectTransport = ApprovalConnect(NexusApprovedAccount(accountId = ACCOUNT_ID, signingPublicKey = ByteArray(31) { 0x01 })),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
        )
        val invalidKeyError = assertFailsWith<NexusAppError> {
            invalidKey.awaitApproval(NexusConnectSession("session-1", "sora://wallet/connect?session=session-1"))
        }
        assertEquals("invalid_signing_public_key", invalidKeyError.code)

        val mixedTorsionKey = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            connectTransport = ApprovalConnect(
                NexusApprovedAccount(accountId = ACCOUNT_ID, signingPublicKey = ByteArray(32) { 0x11 }),
            ),
        )
        val mixedTorsionError = assertFailsWith<NexusAppError> {
            mixedTorsionKey.awaitApproval(
                NexusConnectSession("session-1", "sora://wallet/connect?session=session-1"),
            )
        }
        assertEquals("invalid_signing_public_key", mixedTorsionError.code)
    }

    @Test
    fun `awaitApproval rejects fixture key and session substitution`() {
        val fixture = loadNexusFixture()
        val connectFixture = obj(fixture, "connect")
        val transferFixture = obj(fixture, "transfer_input")
        val chainDiscriminant = number(transferFixture, "account_chain_discriminant").toInt()
        val callerSession = NexusConnectSession(
            sessionId = string(connectFixture, "sid"),
            walletLaunchUri = string(connectFixture, "wallet_launch_uri"),
        )

        val keyCase = errorCase(fixture, "approval signing key mismatch")
        val keyApproval = obj(keyCase, "approval_frame")
        val keyClient = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = string(connectFixture, "chain_id"),
                chainDiscriminant = chainDiscriminant,
            ),
            connectTransport = ApprovalConnect(
                NexusApprovedAccount(
                    accountId = string(keyApproval, "account_id"),
                    signingPublicKey = hexToBytes(string(keyApproval, "signing_public_key_hex")),
                ),
            ),
        )
        val keyError = assertFailsWith<NexusAppError> {
            keyClient.awaitApproval(callerSession)
        }
        assertEquals(string(keyCase, "expected_code"), keyError.code)

        val sessionCase = errorCase(fixture, "approval session substitution")
        val sessionApproval = obj(sessionCase, "approval_frame")
        val substituted = obj(sessionApproval, "session")
        val sessionClient = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = string(connectFixture, "chain_id"),
                chainDiscriminant = chainDiscriminant,
            ),
            connectTransport = ApprovalConnect(
                NexusApprovedAccount(
                    accountId = string(sessionApproval, "account_id"),
                    signingPublicKey = hexToBytes(
                        string(sessionApproval, "signing_public_key_hex"),
                    ),
                    session = NexusConnectSession(
                        sessionId = string(substituted, "sid"),
                        walletLaunchUri = string(substituted, "wallet_launch_uri"),
                    ),
                ),
            ),
        )
        val sessionError = assertFailsWith<NexusAppError> {
            sessionClient.awaitApproval(callerSession)
        }
        assertEquals(string(sessionCase, "expected_code"), sessionError.code)
        assertEquals(string(connectFixture, "sid"), callerSession.sessionId)
        assertEquals(string(connectFixture, "wallet_launch_uri"), callerSession.walletLaunchUri)
    }

    @Test
    fun `transferWithWallet rejects authority mismatch before signing`() {
        val connect = FakeConnect()
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                signingPublicKey = PUBLIC_KEY,
            ),
            connectTransport = connect,
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(),
        )
        val session = NexusConnectSession(
            sessionId = "session-1",
            walletLaunchUri = "sora://wallet/connect?session=session-1",
            approvedAccount = ACCOUNT_ID,
            signingPublicKey = PUBLIC_KEY,
        )

        val error = assertFailsWith<NexusAppError> {
            client.transferWithWallet(
                session,
                sampleInput(authority = DESTINATION_ACCOUNT_ID),
            )
        }

        assertEquals("approval_account_mismatch", error.code)
        assertEquals(null, connect.lastSignable)
    }

    @Test
    fun `finalizeAndSubmit rejects invalid signature length`() {
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(),
        )
        val draft = client.buildTransferDraft(sampleInput())

        val error = assertFailsWith<NexusAppError> {
            client.finalizeAndSubmit(
                draft.signable,
                NexusWalletSignature(ByteArray(63) { 0x07 }, "ed25519"),
            )
        }

        assertEquals("invalid_signature", error.code)
    }

    @Test
    fun `finalizeAndSubmit rejects hash mismatch and maps submit status failures`() {
        val draftClient = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(),
        )
        val draft = draftClient.buildTransferDraft(sampleInput())
        val walletSignature = signPayload(draft.signable.payloadBytes)
        val localHash = SignedTransactionHasher.hashHex(
            SignedTransaction.builder()
                .setEncodedPayload(draft.signable.payloadBytes)
                .setSignature(walletSignature)
                .setAuthorityWitness(AuthorityWitness.single(SigningAlgorithm.ED25519, PUBLIC_KEY))
                .setSchemaName(NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT).schemaName())
                .build(),
        )

        val mismatchClient = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(responseHash = "f".repeat(64)),
        )
        val mismatchError = assertFailsWith<NexusAppError> {
            mismatchClient.finalizeAndSubmit(draft.signable, NexusWalletSignature(walletSignature, "ed25519"))
        }
        assertEquals("transaction_hash_mismatch", mismatchError.code)
        assertEquals(localHash, mismatchError.transactionHashHex)

        val submitFailureClient = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(submitFailure = RuntimeException("down")),
        )
        val submitError = assertFailsWith<NexusAppError> {
            submitFailureClient.finalizeAndSubmit(draft.signable, NexusWalletSignature(walletSignature, "ed25519"))
        }
        assertEquals("submit_failed", submitError.code)
        assertEquals(localHash, submitError.transactionHashHex)

        val statusFailureClient = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(responseHash = localHash, statusFailure = RuntimeException("timeout")),
        )
        val statusError = assertFailsWith<NexusAppError> {
            statusFailureClient.finalizeAndSubmit(draft.signable, NexusWalletSignature(walletSignature, "ed25519"))
        }
        assertEquals("status_wait_failed", statusError.code)
        assertEquals(localHash, statusError.transactionHashHex)

        val committedOnlyClient = NexusAppClient(
                config = NexusAppConfig(
                    networkId = TEST_NETWORK_ID,
                    chainId = "test-chain",
                    chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(statusKind = "Committed"),
        )
        val committedOnlyError = assertFailsWith<NexusAppError> {
            committedOnlyClient.finalizeAndSubmit(
                draft.signable,
                NexusWalletSignature(walletSignature, "ed25519"),
            )
        }
        assertEquals("status_wait_non_applied", committedOnlyError.code)
        assertEquals(localHash, committedOnlyError.transactionHashHex)
    }

    @Test
    fun `finalizeAndSubmit rejects a valid signature bound to different payload bytes`() {
        val torii = FakeToriiClient()
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = torii,
        )
        val draft = client.buildTransferDraft(sampleInput())
        val signature = signPayload(draft.signable.payloadBytes)
        val tamperedPayload = draft.signable.payloadBytes.copyOf().also { bytes ->
            bytes[bytes.lastIndex] = (bytes.last().toInt() xor 0x01).toByte()
        }

        val error = assertFailsWith<NexusAppError> {
            client.finalizeAndSubmit(
                NexusSignableTransaction(
                    tamperedPayload,
                    draft.signable.authority,
                    draft.signable.signingPublicKey, "ed25519",
                ),
                NexusWalletSignature(signature, "ed25519"),
            )
        }

        assertEquals("invalid_signature", error.code)
        assertEquals(null, torii.submittedHash)
    }

    @Test
    fun `finalizeAndSubmit rejects invalid signature bytes`() {
        val client = NexusAppClient(
            config = NexusAppConfig(
                networkId = TEST_NETWORK_ID,
                chainId = "test-chain",
                chainDiscriminant = AccountAddress.DEFAULT_I105_DISCRIMINANT,
                authority = ACCOUNT_ID,
                signingPublicKey = PUBLIC_KEY,
            ),
            codecAdapter = NoritoJavaCodecAdapter(org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT),
            toriiClient = FakeToriiClient(),
        )
        val draft = client.buildTransferDraft(sampleInput())

        val error = assertFailsWith<NexusAppError> {
            client.finalizeAndSubmit(
                draft.signable,
                NexusWalletSignature(ByteArray(64) { 0x07 }, "ed25519"),
            )
        }

        assertEquals("invalid_signature", error.code)
    }

    private class FakeConnect : NexusConnectTransport {
        lateinit var signature: ByteArray
        var lastSignable: NexusSignableTransaction? = null

        override fun startConnect(
            options: NexusConnectOptions,
            config: NexusAppConfig,
        ): NexusConnectSession = NexusConnectSession(
            sessionId = options.sessionId ?: "session-1",
            walletLaunchUri = "${options.walletUriBase ?: "sora://wallet/connect"}?session=${options.sessionId ?: "session-1"}",
            appId = config.appId,
            relayUrl = config.relayUrl,
            node = options.node ?: config.node,
        )

        override fun awaitApproval(
            session: NexusConnectSession,
            config: NexusAppConfig,
        ): NexusApprovedAccount = NexusApprovedAccount(
            accountId = ACCOUNT_ID,
            signingPublicKey = PUBLIC_KEY,
        )

        override fun requestSignature(
            session: NexusConnectSession,
            signable: NexusSignableTransaction,
            config: NexusAppConfig,
        ): NexusWalletSignature {
            lastSignable = signable
            assertEquals(NEXUS_SIGNATURE_ALGORITHM_ED25519, signable.signatureAlgorithm)
            signature = signPayload(signable.payloadBytes)
            return NexusWalletSignature(signature, "ed25519")
        }
    }

    private class SignatureConnect(
        private val signature: ByteArray,
        private val algorithm: String = NEXUS_SIGNATURE_ALGORITHM_ED25519,
    ) : NexusConnectTransport {
        var lastSignable: NexusSignableTransaction? = null

        override fun startConnect(
            options: NexusConnectOptions,
            config: NexusAppConfig,
        ): NexusConnectSession = NexusConnectSession("session-1", "sora://wallet/connect?session=session-1")

        override fun awaitApproval(
            session: NexusConnectSession,
            config: NexusAppConfig,
        ): NexusApprovedAccount = NexusApprovedAccount(
            accountId = ACCOUNT_ID,
            signingPublicKey = PUBLIC_KEY,
        )

        override fun requestSignature(
            session: NexusConnectSession,
            signable: NexusSignableTransaction,
            config: NexusAppConfig,
        ): NexusWalletSignature {
            lastSignable = signable
            return NexusWalletSignature(signature.copyOf(), algorithm)
        }
    }

    private class ApprovalConnect(private val approval: NexusApprovedAccount) : NexusConnectTransport {
        override fun startConnect(
            options: NexusConnectOptions,
            config: NexusAppConfig,
        ): NexusConnectSession = NexusConnectSession("session-1", "sora://wallet/connect?session=session-1")

        override fun awaitApproval(
            session: NexusConnectSession,
            config: NexusAppConfig,
        ): NexusApprovedAccount = approval

        override fun requestSignature(
            session: NexusConnectSession,
            signable: NexusSignableTransaction,
            config: NexusAppConfig,
        ): NexusWalletSignature = throw AssertionError("signature request should not be called")
    }

    private class FakeToriiClient(
        private val responseHash: String? = null,
        private val submitFailure: RuntimeException? = null,
        private val statusFailure: RuntimeException? = null,
        private val statusKind: String = "Applied",
    ) : IrohaClient {
        var submittedHash: String? = null

        override fun planSponsoredAccountOnboarding(
            request: AccountOnboardingPlanRequestV1,
            onboardingToken: String,
            expectedAuthority: String,
            expectedNetworkId: NetworkId,
        ): CompletableFuture<AccountOnboardingPlanReceiptV1> =
            throw AssertionError("account onboarding is not used by this test fake")

        override fun prepareSponsoredAccountOnboarding(
            request: AccountOnboardingPlanRequestV1,
            receipt: AccountOnboardingPlanReceiptV1,
            binding: PreparedOperationBindingV1,
            feePayment: FeePaymentIntent,
            onboardingToken: String,
            expectedAuthority: String,
            expectedNetworkId: NetworkId,
        ): CompletableFuture<AccountOnboardingPrepareResponseV1> =
            throw AssertionError("account onboarding is not used by this test fake")

        override fun verifyAccountOnboardingCurrentState(
            proofRequired: AccountOnboardingProofRequiredPrepareResponseV1,
            request: AccountOnboardingPlanRequestV1,
            receipt: AccountOnboardingPlanReceiptV1,
            binding: PreparedOperationBindingV1,
            expectedAuthority: String,
            expectedNetworkId: NetworkId,
            canonicalAuth: ToriiCanonicalRequestAuth,
        ): CompletableFuture<AccountOnboardingCurrentStateV1> =
            throw AssertionError("account onboarding is not used by this test fake")

        override fun submitPreparedAccountOnboarding(
            request: AccountOnboardingPlanRequestV1,
            prepared: AccountOnboardingPreparedTransactionV1,
            expectedFeePayment: FeePaymentIntent,
            onboardingToken: String,
            expectedAuthority: String,
            expectedNetworkId: NetworkId,
        ): CompletableFuture<PreparedTransactionSubmitResponseV1> =
            throw AssertionError("account onboarding is not used by this test fake")

        override fun prepareAccountFaucetTransaction(
            claim: AccountFaucetClaimV1,
            binding: PreparedOperationBindingV1,
            feePayment: FeePaymentIntent,
            policy: AccountFaucetPolicyV1,
            expectedNetworkId: NetworkId,
        ): CompletableFuture<AccountFaucetPreparedTransactionV1> =
            throw AssertionError("account faucet is not used by this test fake")

        override fun submitPreparedAccountFaucetTransaction(
            prepared: AccountFaucetPreparedTransactionV1,
            expectedFeePayment: FeePaymentIntent,
            policy: AccountFaucetPolicyV1,
            expectedNetworkId: NetworkId,
        ): CompletableFuture<PreparedTransactionSubmitResponseV1> =
            throw AssertionError("account faucet is not used by this test fake")

        override fun submitTransaction(transaction: SignedTransaction): CompletableFuture<ClientResponse> {
            submitFailure?.let {
                return CompletableFuture<ClientResponse>().also { future ->
                    future.completeExceptionally(it)
                }
            }
            submittedHash = SignedTransactionHasher.hashHex(transaction)
            return CompletableFuture.completedFuture(
                ClientResponse(202, ByteArray(0), "accepted", responseHash ?: submittedHash),
            )
        }

        override fun waitForTransactionStatus(
            hashHex: String,
            options: PipelineStatusOptions?,
        ): CompletableFuture<Map<String, Any>> {
            statusFailure?.let {
                return CompletableFuture<Map<String, Any>>().also { future ->
                    future.completeExceptionally(it)
                }
            }
            val status = if (statusKind == "Applied") {
                mapOf<String, Any>("kind" to statusKind, "block_height" to 7)
            } else {
                mapOf<String, Any>("kind" to statusKind)
            }
            return CompletableFuture.completedFuture(
                mapOf(
                    "hash" to hashHex,
                    "status" to status,
                    "scope" to "global",
                    "resolved_from" to if (statusKind == "Applied") "state" else "cache",
                ),
            )
        }
    }

    companion object {
        private const val ASSET_DEFINITION_ID = "7EAD8EFYUx1aVKZPUU1fyKvr8dF1"
        private val SIGNING_PRIVATE_KEY_SEED = ByteArray(32) { 0x11 }
        private val PUBLIC_KEY =
            Ed25519PrivateKeyParameters(SIGNING_PRIVATE_KEY_SEED, 0).generatePublicKey().encoded
        private val WALLET_SIGNATURE by lazy {
            val fixture = loadNexusFixture()
            hexToBytes(string(obj(fixture, "expected"), "wallet_signature_hex"))
        }
        private const val ACCOUNT_ID =
            "soraQｺ6cﾌn8ﾋjagKｼヱﾄｸEﾒﾍCaｳ4ﾕiX9dﾆhiﾗcﾏn4CxKcnP7ﾋ8ﾚｻ9ｵtｿﾅｸYﾏtK1ｼEDA664"
        private const val DESTINATION_ACCOUNT_ID =
            "soraQｹｷMﾏﾁhｼｲnvｵﾐ8QhZeﾆｵ9ﾖuﾅYsNﾀﾙﾋP2TdScﾚqｽｻbｻｳﾂMpyvJｶﾉqﾃxyｷｺi45PLNQ5"
        private val TEST_NETWORK_ID = NetworkId.parse(
            "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
        )
        private val TEST_FEE_PAYMENT = FeePaymentIntent.authority(emptyList())

        private fun sampleInput(authority: String? = null): NexusTransferInput = NexusTransferInput(
            authority = authority,
            sourceAssetId = "$ASSET_DEFINITION_ID#$ACCOUNT_ID",
            quantity = "12.34",
            destinationAccountId = DESTINATION_ACCOUNT_ID,
            feePayment = TEST_FEE_PAYMENT,
            creationTimeMs = 1_700_000_000_000L,
            ttlMs = 30_000L,
            nonce = 7,
            metadata = mapOf("purpose" to "nexus-app-fixture"),
        )

        private fun loadNexusFixture(path: String = "fixtures/sdk/nexus_connect_transfer_v1.json"): Map<String, Any?> {
            var cursor: Path? = Paths.get("").toAbsolutePath()
            while (cursor != null) {
                val candidate = cursor.resolve(path)
                if (Files.isRegularFile(candidate)) {
                    val parsed = JsonParser.parse(candidate.toFile().readText())
                    @Suppress("UNCHECKED_CAST")
                    return parsed as Map<String, Any?>
                }
                cursor = cursor.parent
            }
            error("$path was not found")
        }

        private fun obj(map: Map<String, Any?>, key: String): Map<String, Any?> {
            @Suppress("UNCHECKED_CAST")
            return map[key] as Map<String, Any?>
        }

        private fun errorCase(fixture: Map<String, Any?>, name: String): Map<String, Any?> {
            @Suppress("UNCHECKED_CAST")
            val cases = fixture["error_cases"] as List<Map<String, Any?>>
            return cases.first { string(it, "name") == name }
        }

        private fun string(map: Map<String, Any?>, key: String): String = map[key] as String

        private fun number(map: Map<String, Any?>, key: String): Number = map[key] as Number

        private fun verifyPayloadSignature(
            publicKey: ByteArray,
            payloadBytes: ByteArray,
            signature: ByteArray,
        ): Boolean {
            val message = IrohaHash.prehash(payloadBytes)
            val verifier = Ed25519Signer()
            verifier.init(false, org.bouncycastle.crypto.params.Ed25519PublicKeyParameters(publicKey, 0))
            verifier.update(message, 0, message.size)
            return verifier.verifySignature(signature)
        }

        private fun signPayload(payloadBytes: ByteArray): ByteArray {
            val message = IrohaHash.prehash(payloadBytes)
            val signer = Ed25519Signer()
            signer.init(true, Ed25519PrivateKeyParameters(SIGNING_PRIVATE_KEY_SEED, 0))
            signer.update(message, 0, message.size)
            return signer.generateSignature()
        }

        private fun hexToBytes(hex: String): ByteArray {
            require(hex.length % 2 == 0) { "hex length must be even" }
            return ByteArray(hex.length / 2) { index ->
                hex.substring(index * 2, index * 2 + 2).toInt(16).toByte()
            }
        }
    }
}
