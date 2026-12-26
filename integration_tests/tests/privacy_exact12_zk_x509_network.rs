#![cfg(feature = "privacy-release-evidence")]

//! Release-only ZK-X509 four-peer production-action gate.
//!
//! This network target has no unavailable-as-success path. The actual native
//! profile must be available; unresolved joint security obligations remain an
//! explicit delivery failure. Resource evidence configures the measured run.
//!
//! Release gate:
//! ```text
//! IROHA_TEST_REQUIRE_NETWORK=1 \
//! IROHA_TEST_SERIALIZE_NETWORKS=1 \
//! cargo test --locked -p integration_tests --test network_functional \
//! --features 'stark-network-tests privacy-release-evidence' \
//! privacy_exact12_zk_x509_network::canonical_zk_x509_action_survives_four_peer_activation_replay_and_restart \
//! -- --exact --nocapture --test-threads=1
//! ```
#[path = "common/transaction_details.rs"]
mod transaction_details;

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::{sandbox, sync::rebind_blocking_client};
use iroha::{
    blocking::Client,
    crypto::HashOf,
    data_model::{
        Level, ValidationFail,
        block::{BlockHeader, consensus::SumeragiRootScope},
        isi::{
            Grant, InstructionBox, Log,
            error::{InstructionExecutionError, InvalidParameterError},
            privacy::{
                RegisterPrivacyZkX509CertificatePolicyV1, RegisterPrivacyZkX509CrlV1,
                RegisterPrivacyZkX509TrustAnchorV1, RotatePrivacyZkX509CrlV1,
                SubmitPrivacyZkX509CertificateV1,
            },
        },
        parameter::{Parameters, system::resource_coherence::maximal_action_transaction_bytes},
        permission::Permission,
        privacy::{
            IrohaZkX509StarkP256StatementV1, PrivacyCapabilityReadinessV1,
            PrivacyCompiledProfileResultV1, PrivacyCompiledProfileSnapshotV1,
            PrivacyConsensusLimitsV1, PrivacyExact12CapabilityManifestV1, PrivacyExecutionModeV1,
            PrivacyOperationSchemaV1, PrivacyRuntimeProtocolIdV1,
        },
        query::{CommittedTransaction, error::FindError},
        sumeragi_finality::{
            FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier,
            VerifiedSumeragiBlock,
        },
        transaction::{
            Executable, FeePaymentIntent, SignedTransaction, TransactionBuilder,
            TransactionEntrypoint, TransactionResult,
            error::TransactionRejectionReason,
            signed_attachments::{
                ActionAuthorityBindingV1, ActionInvocationBindingV1, OrderedIntentDigestV1,
            },
        },
    },
};
use iroha_core::privacy_release_evidence::{
    PRIVACY_RELEASE_RAYON_THREAD_COUNT_V1, PRIVACY_RELEASE_STAGE_STACK_BYTES_V1,
    PrivacyReleaseTransactionContextV1, PrivacyReleaseZkX509NetworkActionsV1,
    PrivacyReleaseZkX509ResourceCertificateV1, PrivacyReleaseZkX509SemanticReplayV1,
    build_privacy_release_zk_x509_network_actions_v1,
    build_privacy_release_zk_x509_semantic_replay_v1, initialize_privacy_release_rayon_pool_v1,
    privacy_release_zk_x509_resource_certificate_matches_source_v1,
};
use iroha_core_privacy::privacy_profiles::compiled_privacy_profile_v1;
use iroha_executor_data_model::permission::governance::CanEnactGovernance;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::{name::Name, peer::PeerId};
use iroha_test_network::{
    Network, NetworkBuilder, init_instruction_registry, read_on_dedicated_thread,
};
use std::{
    collections::BTreeMap,
    fs,
    num::{NonZeroU32, NonZeroU64},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::{Instant, sleep, timeout};
const RELEASE_TEST_NAME: &str =
    "canonical_zk_x509_action_survives_four_peer_activation_replay_and_restart";
const ZK_X509_PROTOCOL: PrivacyRuntimeProtocolIdV1 =
    PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1;
const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(120);
const PEER_CONVERGENCE_TIMEOUT: Duration = Duration::from_secs(180);
const RESTART_TIMEOUT: Duration = Duration::from_secs(120);
const SEMANTIC_TIME_ADVANCE_TIMEOUT: Duration = Duration::from_secs(240);
const TEST_BLOCK_CADENCE: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const ACTION_TTL: Duration = Duration::from_secs(3_600);
const SEMANTIC_TIME_ADVANCE_MAX_BLOCKS: u64 = 16;
const SEMANTIC_TIME_ADVANCE_NONCE_BASE: u64 = 4_000_000_000;
const RESOURCE_CERTIFICATE_MAX_BYTES: usize = 64 * 1024;
const RESOURCE_CERTIFICATE_RELATIVE_PATH: &str =
    "../fixtures/privacy/zk_x509_native_resource_v1.norito";
const DUPLICATE_CERTIFICATE_NULLIFIER_MESSAGE: &str = concat!(
    "privacy proof admission rejected: trusted X.509 state failed validation: ",
    "DuplicateCertificateNullifier"
);
fn require_authoritative_network_mode() -> Result<()> {
    let enabled = std::env::var(sandbox::REQUIRE_NETWORK_ENV)
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
    ensure!(
        enabled,
        "{RELEASE_TEST_NAME}: {} must explicitly require the real four-peer network; this \
         authoritative release target cannot report a sandbox skip as success",
        sandbox::REQUIRE_NETWORK_ENV
    );
    Ok(())
}
#[derive(Clone)]
struct X509Peer {
    rpc: Client,
    node: PeerId,
    history: Arc<Mutex<PeerHistory>>,
}
struct PeerHistory {
    verifier: SumeragiFinalityVerifier,
    inputs: BTreeMap<HashOf<TransactionEntrypoint>, Vec<NonZeroU64>>,
}
impl PeerHistory {
    fn observe(&mut self, proof: &SumeragiFinalityProof) -> Result<VerifiedSumeragiBlock> {
        if self
            .verifier
            .authenticated_height()
            .is_some_and(|height| proof.height() <= height)
        {
            return Ok(self.verifier.verify_retained_decision(proof)?);
        }
        let block = self.verifier.verify(proof)?;
        let height = block.header().height();
        for input in block.block().network_input_hashes() {
            self.inputs.entry(input).or_default().push(height);
        }
        Ok(block)
    }
}
// The independent provisioned genesis fixes the exact network, chain and validator roster.
// Each validator gets its own contiguous history, including fresh readers after restart.
fn x509_peers(network: &Network) -> Result<Vec<X509Peer>> {
    let provisioned = network.native_genesis_provisioning_bundle()?;
    let manifest = norito::json::from_slice(&provisioned.manifest_json)?;
    let genesis = iroha_genesis::validate_prepared_genesis_bundle(
        &provisioned.signed_wire,
        &manifest,
        &provisioned.public_key,
        provisioned.block_hash,
    )?;
    ensure!(
        iroha::data_model::NetworkId::from_genesis_hash(genesis.expected_hash())
            == network.network_id()
            && genesis.consensus_metadata().sumeragi_context.root_scope
                == SumeragiRootScope::Global
            && genesis.validator_pops().len() == 4
            && genesis.validator_pops().iter().all(|(key, _)| network
                .validators()
                .iter()
                .any(|peer| peer.id().public_key() == key)),
        "X.509 genesis differs from the provisioned four-voter Global network"
    );
    let roster = genesis
        .validator_pops()
        .iter()
        .map(|(key, pop)| FinalityValidator {
            public_key: key.clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    let verifier =
        SumeragiFinalityVerifier::new(genesis.block(), network.chain_id().as_ref(), roster)?;
    Ok(network
        .peers()
        .iter()
        .map(|peer| X509Peer {
            rpc: rebind_blocking_client(&peer.client(), |client| {
                client.transaction_status_timeout = SUBMISSION_TIMEOUT;
                client.torii_request_timeout = Duration::from_secs(30);
                client.transaction_ttl = Some(ACTION_TTL);
            }),
            node: peer.id(),
            history: Arc::new(Mutex::new(PeerHistory {
                verifier: verifier.clone(),
                inputs: BTreeMap::new(),
            })),
        })
        .collect())
}
impl X509Peer {
    // Authenticate each missing parent once. A reread still verifies its exact certificate.
    fn verify_through(
        &self,
        reader: &iroha::client::Client,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock> {
        let mut history = self
            .history
            .lock()
            .map_err(|_| eyre!("X.509 peer history poisoned"))?;
        let first = history
            .verifier
            .authenticated_height()
            .unwrap_or(0)
            .saturating_add(1);
        for height in first..proof.height() {
            let parent = reader.get_sumeragi_finality_proof(
                NonZeroU64::new(height).expect("positive height"),
                history.verifier.root_scope(),
            )?;
            history.observe(&parent)?;
        }
        let block = history.observe(proof)?;
        if block.height() > 1 {
            block.verify_global_scope(*reader.network_id(), history.verifier.chain_id())?;
        }
        Ok(block)
    }
    async fn current_tip(&self) -> Result<VerifiedSumeragiBlock> {
        // Status supplies only a locator. A fresh signature binds the actual tip to this
        // exact validator, challenge and network; its complete proof still needs our prefix.
        let peer = self.clone();
        let deadline = std::time::Instant::now() + PEER_CONVERGENCE_TIMEOUT;
        let reader = peer.rpc.client().with_request_deadline(deadline);
        let status =
            crate::status_poll::read_until(tokio::time::Instant::from_std(deadline), || async {
                reader.status().get().await.map_err(Into::into)
            })
            .await?;
        let height = NonZeroU64::new(status.blocks)
            .ok_or_else(|| eyre!("X.509 peer reports no committed block"))?;
        read_on_dedicated_thread(move || {
            let attestation = reader
                .get_sumeragi_finality_attestation(
                    height,
                    rand::random(),
                    &peer.node,
                    SumeragiRootScope::Global,
                )?
                .into_attestation();
            peer.verify_through(&reader, &attestation.body.genesis_finality_proof)?;
            peer.verify_through(&reader, &attestation.body.finality_proof)
        })
        .await
    }
}
async fn privacy_capabilities(client: &X509Peer) -> Result<PrivacyExact12CapabilityManifestV1> {
    let client = client.clone();
    read_on_dedicated_thread(move || client.rpc.client().get_privacy_capabilities()).await
}
fn no_fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}
fn now_duration() -> Result<Duration> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap_err("system clock is before the Unix epoch")
}
fn installed_resource_certificate() -> Result<PrivacyReleaseZkX509ResourceCertificateV1> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(RESOURCE_CERTIFICATE_RELATIVE_PATH);
    let bytes = fs::read(&path).wrap_err_with(|| {
        format!(
            "read installed X.509 resource certificate {}",
            path.display()
        )
    })?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= RESOURCE_CERTIFICATE_MAX_BYTES,
        "installed X.509 resource certificate has invalid byte length {}",
        bytes.len()
    );
    let certificate: PrivacyReleaseZkX509ResourceCertificateV1 =
        norito::decode_canonical(&bytes)
            .wrap_err("decode installed canonical X.509 resource certificate")?;
    let canonical = norito::encode_canonical(&certificate)
        .wrap_err("re-encode installed canonical X.509 resource certificate")?;
    ensure!(
        canonical == bytes,
        "installed X.509 resource certificate is not its exact canonical Norito encoding"
    );
    ensure!(
        privacy_release_zk_x509_resource_certificate_matches_source_v1(&certificate),
        "installed X.509 resource certificate does not match every authenticated source pin"
    );
    Ok(certificate)
}
fn authenticated_network_prover_timeout(
    certificate: &PrivacyReleaseZkX509ResourceCertificateV1,
) -> Result<Duration> {
    ensure!(
        privacy_release_zk_x509_resource_certificate_matches_source_v1(certificate),
        "cannot derive the native ZK-X509 proof budget from an unauthenticated resource certificate"
    );
    ensure!(
        !SUBMISSION_TIMEOUT.is_zero(),
        "native ZK-X509 admission reserve must be nonzero"
    );
    let process_ceiling = Duration::from_millis(certificate.process_limits.elapsed_ceiling_millis);
    let proof_timeout = process_ceiling.checked_sub(SUBMISSION_TIMEOUT).ok_or_else(|| {
        eyre!(
            "authenticated native ZK-X509 process ceiling {process_ceiling:?} does not leave the \
             required {SUBMISSION_TIMEOUT:?} admission reserve"
        )
    })?;
    ensure!(
        !proof_timeout.is_zero()
            && Duration::from_millis(certificate.positive.elapsed_millis) <= proof_timeout,
        "authenticated positive native ZK-X509 observation of {}ms does not fit the \
         {proof_timeout:?} proof budget that preserves the {SUBMISSION_TIMEOUT:?} admission reserve",
        certificate.positive.elapsed_millis
    );
    Ok(proof_timeout)
}
async fn latest_committed_block_timestamp_ms(client: &X509Peer) -> Result<u64> {
    let latest = client
        .current_tip()
        .await
        .wrap_err("authenticate trusted block timestamp for native ZK-X509 action")?;
    u64::try_from(latest.header().creation_time().as_millis())
        .map_err(|_| eyre!("trusted block timestamp does not fit u64 milliseconds"))
}
async fn require_live_x509_submission_window(
    client: &X509Peer,
    statement: &IrohaZkX509StarkP256StatementV1,
    context: &str,
) -> Result<()> {
    let current_millis = latest_committed_block_timestamp_ms(client).await?;
    let not_before_millis = statement
        .presentation_not_before_unix_seconds
        .checked_mul(1_000)
        .ok_or_else(|| eyre!("{context}: presentation start overflowed"))?;
    let deadline_exclusive_millis = statement
        .presentation_not_after_unix_seconds
        .checked_add(1)
        .and_then(|seconds| seconds.checked_mul(1_000))
        .ok_or_else(|| eyre!("{context}: presentation deadline overflowed"))?;
    let admission_reserve_millis = u64::try_from(SUBMISSION_TIMEOUT.as_millis())
        .map_err(|_| eyre!("{context}: submission timeout does not fit u64 milliseconds"))?;
    let remaining_millis = deadline_exclusive_millis
        .checked_sub(current_millis)
        .ok_or_else(|| eyre!("{context}: presentation window already expired"))?;
    ensure!(
        current_millis >= not_before_millis && remaining_millis >= admission_reserve_millis,
        "{context}: authoritative block timestamp {current_millis} is outside the live X.509 \
         window or leaves only {remaining_millis}ms, less than the full \
         {admission_reserve_millis}ms admission timeout"
    );
    Ok(())
}
// Authenticate the original signed request and its exact charge. Proof validity is
// checked separately by the native prover controls and by the four validators.
fn signed_zk_x509_transport<'a>(
    transaction: &'a SignedTransaction,
    expected_statement: &IrohaZkX509StarkP256StatementV1,
    profile: &PrivacyCompiledProfileSnapshotV1,
) -> Result<(OrderedIntentDigestV1, &'a [u8])> {
    transaction.verify_signature()?;
    transaction.validate_signed_attachments_v1()?;
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Err(eyre!("expected a direct native ZK-X509 instruction"));
    };
    let [instruction] = instructions.as_ref() else {
        return Err(eyre!("expected exactly one native ZK-X509 instruction"));
    };
    let request = instruction
        .as_any()
        .downcast_ref::<SubmitPrivacyZkX509CertificateV1>()
        .ok_or_else(|| eyre!("expected a proof-free ZK-X509 certificate request"))?;
    let attachments = transaction
        .attachments()
        .ok_or_else(|| eyre!("missing signed ZK-X509 proof"))?;
    let ([action], [proof]) = (attachments.actions(), attachments.occurrences()) else {
        return Err(eyre!("expected one signed ZK-X509 action and proof"));
    };
    ensure!(
        action.authority == ActionAuthorityBindingV1::TransactionAuthority
            && matches!(
                action.invocation,
                ActionInvocationBindingV1::Direct {
                    instruction_index: 0
                }
            )
            && request.proof_ref.action_index == 0
            && expected_statement.context.action_index == 0
            && transaction.authority() == &expected_statement.wallet_account
            && transaction.network_id() == Some(&expected_statement.context.network_id),
        "ZK-X509 proof must bind the transaction authority and index-zero action"
    );
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let ordered = transaction.ordered_intent_digest_v1()?;
    let statement = request.materialize_statement_v1(action, ordered, &limits)?;
    ensure!(
        &statement == expected_statement,
        "ZK-X509 statement differs from the original signed action"
    );
    let (_, charged) = request.validate_materialized_against_profile_v1(
        &statement,
        &proof.bytes,
        profile,
        &profile.protocol_limits,
        &limits,
    )?;
    let request_bytes = norito::canonical_frame_len(request)?;
    ensure!(
        request_bytes <= SubmitPrivacyZkX509CertificateV1::canonical_frame_byte_limit_v1()
            && request_bytes.checked_add(proof.bytes.len()) == Some(usize::try_from(charged)?),
        "ZK-X509 charge must cover the exact request frame and raw proof"
    );
    let defaults = Parameters::default();
    let caps = defaults.transaction();
    let signatures = NonZeroU64::try_from(u64::try_from(transaction.signature_count())?)?;
    let bound = maximal_action_transaction_bytes(u32::try_from(charged)?, signatures)
        .ok_or_else(|| eyre!("ZK-X509 signed frame bound overflowed"))?;
    let frame = transaction.canonical_frame_len()?;
    let frame_bytes = u64::try_from(frame)?;
    let wire = transaction.wire_plan_v1()?.wire_length();
    ensure!(
        SignedTransaction::canonical_frame_len_from_wire_len_v1(wire) == Some(frame)
            && signatures <= caps.max_signatures()
            && frame_bytes <= bound
            && bound <= caps.max_tx_bytes().get()
            && u64::try_from(attachments.total_occurrence_bytes())?
                <= caps.max_decompressed_bytes().get(),
        "ZK-X509 signed frame {frame} (wire {wire}, charge {charged}, bound {bound}) exceeds the shipped transport budget"
    );
    Ok((ordered, &proof.bytes))
}

// Structural fixture only. This never supplies release evidence or authorizes a network run.
#[test]
fn signed_zk_x509_transport_binds_the_proof_slot_and_ordered_intent() -> Result<()> {
    use iroha::{
        crypto::{Algorithm, KeyPair},
        data_model::{
            account::AccountId,
            privacy::{
                PrivacyRuntimeStatementV1, PrivacyTransactionIntentDigestV1,
                privacy_action_role_samples_v1,
            },
            transaction::signed_attachments::{
                ActionAttachmentRefV1, ActionOperationV1, ActionRoleV1, AttachmentKindV1,
                AttachmentRoleV1, PlannedActionV1, PlannedAttachmentV1,
                SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1, SignedAttachmentErrorV1,
                SignedAttachmentPlanV1,
            },
        },
    };
    init_instruction_registry();
    let sample = privacy_action_role_samples_v1()?
        .into_iter()
        .find(|sample| sample.envelope.protocol_id == ZK_X509_PROTOCOL)
        .ok_or_else(|| eyre!("missing structural ZK-X509 sample"))?;
    let PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(mut statement) =
        sample.envelope.statement
    else {
        return Err(eyre!("incorrect ZK-X509 sample statement"));
    };
    let key = KeyPair::from_seed(vec![0x51; 32], Algorithm::MlDsa87);
    statement.wallet_account = AccountId::new(key.public_key().clone());
    statement.context.transaction_intent_digest = PrivacyTransactionIntentDigestV1::new([0; 32]);
    let request = SubmitPrivacyZkX509CertificateV1::new(
        statement.clone(),
        ActionAttachmentRefV1 {
            action_index: 0,
            slot_index: 0,
        },
    );
    let sign = |nonce: u32, bytes: Vec<u8>| -> Result<SignedTransaction> {
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(PlannedActionV1 {
            operation: ActionOperationV1::NativeInstruction(
                SubmitPrivacyZkX509CertificateV1::WIRE_ID.into(),
            ),
            role: ActionRoleV1::ProofEffect,
            authority: ActionAuthorityBindingV1::TransactionAuthority,
            invocation: ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            },
            public_inputs_digest: request.public_inputs_digest_v1()?,
            attachments: vec![PlannedAttachmentV1 {
                kind: AttachmentKindV1::Proof,
                role: AttachmentRoleV1::ActionProof,
                bytes,
            }],
        });
        let mut builder = TransactionBuilder::new(
            request.statement.context.network_id,
            request.statement.wallet_account.clone(),
            no_fee(),
        )
        .with_instructions([request.clone()]);
        builder.set_creation_time(Duration::from_secs(1_800_000_001));
        builder.set_nonce(NonZeroU32::try_from(nonce)?);
        builder.set_ttl(ACTION_TTL);
        Ok(builder
            .with_attachment_plan(plan)?
            .try_sign(key.private_key())?)
    };
    let proof_cap =
        usize::try_from(PrivacyConsensusLimitsV1::taira_default().max_proof_bytes_per_action)?;
    assert_eq!(proof_cap, 9 * 1024 * 1024);
    assert_eq!(proof_cap, SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1);
    assert_eq!(
        Parameters::default().transaction().max_tx_bytes().get(),
        10 * 1024 * 1024
    );
    let canonical = sign(50_002, vec![0x5a; proof_cap])?;
    statement.context.transaction_intent_digest = PrivacyTransactionIntentDigestV1::new(
        *canonical.attachments().unwrap().actions()[0]
            .statement_digest
            .as_bytes(),
    );
    let frame = norito::encode_canonical(&canonical)?;
    assert_eq!(canonical.canonical_frame_len()?, frame.len());
    let decoded: SignedTransaction = norito::decode_canonical(&frame)?;
    assert_eq!(decoded.encode_wire_v1()?, canonical.encode_wire_v1()?);
    let (ordered, proof) = signed_zk_x509_transport(&decoded, &statement, &sample.profile)?;
    assert_eq!(proof.len(), proof_cap);
    let mut changed = proof.to_vec();
    changed[0] ^= 0x80;
    let malformed = sign(50_002, changed)?;
    let (same_ordered, altered) =
        signed_zk_x509_transport(&malformed, &statement, &sample.profile)?;
    assert_eq!(same_ordered, ordered);
    assert_ne!(canonical.hash(), malformed.hash());
    assert_ne!(proof[0], altered[0]);
    let replay = sign(50_008, vec![0x6b; 32])?;
    assert!(signed_zk_x509_transport(&replay, &statement, &sample.profile).is_err());
    statement.context.transaction_intent_digest = PrivacyTransactionIntentDigestV1::new(
        *replay.attachments().unwrap().actions()[0]
            .statement_digest
            .as_bytes(),
    );
    assert_ne!(
        signed_zk_x509_transport(&replay, &statement, &sample.profile)?.0,
        ordered
    );
    let oversized = sign(50_002, vec![0x5a; proof_cap + 1]).unwrap_err();
    assert_eq!(
        oversized.downcast_ref::<SignedAttachmentErrorV1>(),
        Some(&SignedAttachmentErrorV1::OccurrenceTooLarge {
            index: 0,
            actual: proof_cap + 1,
            maximum: proof_cap,
        })
    );
    Ok(())
}
async fn canonical_genesis_hash(client: &X509Peer) -> Result<[u8; 32]> {
    let peer = client.clone();
    let genesis = read_on_dedicated_thread(move || {
        let reader = peer
            .rpc
            .client()
            .with_request_deadline(std::time::Instant::now() + PEER_CONVERGENCE_TIMEOUT);
        let proof =
            reader.get_sumeragi_finality_proof(NonZeroU64::MIN, SumeragiRootScope::Global)?;
        peer.verify_through(&reader, &proof)
    })
    .await
    .wrap_err("authenticate peer genesis against independent X.509 provisioning")?;
    ensure!(
        genesis.height() == 1 && genesis.header().prev_block_hash().is_none(),
        "X.509 reader returned a non-genesis block"
    );
    let hash = *genesis.header().hash().as_ref();
    ensure!(hash != [0; 32], "canonical genesis hash must be non-zero");
    Ok(hash)
}
fn error_chain_contains(error: &eyre::Report, needle: &str) -> bool {
    let needle = needle.to_ascii_lowercase();
    error
        .chain()
        .any(|cause| cause.to_string().to_ascii_lowercase().contains(&needle))
}
fn is_exact_committed_transaction_replay(error: &eyre::Report) -> bool {
    error_chain_contains(error, "PRTRY:ALREADY_COMMITTED")
        && error_chain_contains(error, "transaction already committed to the blockchain")
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ExactCommittedBlock {
    height: u64,
    hash: HashOf<BlockHeader>,
    parent_hash: Option<HashOf<BlockHeader>>,
    creation_time_ms: u64,
}
#[derive(Clone, Copy, Debug)]
struct TipObservation {
    block: ExactCommittedBlock,
    contains_transaction: bool,
}
async fn query_tip(
    client: &X509Peer,
    transaction: Option<&SignedTransaction>,
) -> Result<TipObservation> {
    let certified = client.current_tip().await.wrap_err_with(|| {
        format!(
            "authenticate committed tip from {}",
            client.rpc.client().endpoint()
        )
    })?;
    let tip = certified.block();
    let contains_transaction = if let Some(transaction) = transaction {
        let expected = transaction.hash_as_entrypoint();
        let matches = tip
            .network_input_hashes()
            .filter(|observed| observed == &expected)
            .count();
        ensure!(
            matches <= 1,
            "{} duplicated signed transaction {} in its committed tip",
            client.rpc.client().endpoint(),
            transaction.hash()
        );
        if matches == 1 {
            ensure!(
                !tip.is_empty() && tip.external_entrypoint_count() > 0,
                "{} exposed signed transaction {} through an empty or non-external tip",
                client.rpc.client().endpoint(),
                transaction.hash()
            );
        }
        matches == 1
    } else {
        false
    };
    Ok(TipObservation {
        block: ExactCommittedBlock {
            height: tip.header().height().get(),
            hash: tip.hash(),
            parent_hash: tip.header().prev_block_hash(),
            creation_time_ms: u64::try_from(tip.header().creation_time().as_millis()).map_err(
                |_| {
                    eyre!(
                        "{} tip timestamp does not fit u64",
                        client.rpc.client().endpoint()
                    )
                },
            )?,
        },
        contains_transaction,
    })
}
async fn wait_for_all_common_tip(
    clients: &[X509Peer],
    wait: Duration,
    context: &str,
) -> Result<ExactCommittedBlock> {
    ensure!(!clients.is_empty(), "{context}: validator list is empty");
    let deadline = Instant::now() + wait;
    let mut last_observed = Vec::new();
    loop {
        let mut tips = Vec::with_capacity(clients.len());
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match query_tip(client, None).await {
                Ok(observed) => {
                    tips.push((index, observed.block));
                    last_observed.push(format!("peer {index}: {:?}", observed.block));
                }
                Err(error) => last_observed.push(format!("peer {index}: {error:?}")),
            }
        }
        for (left_position, (left_index, left)) in tips.iter().enumerate() {
            for (right_index, right) in tips.iter().skip(left_position + 1) {
                ensure!(
                    left.height != right.height || left.hash == right.hash,
                    "{context}: peers {left_index} and {right_index} expose different hashes at \
                     height {}: {} != {}",
                    left.height,
                    left.hash,
                    right.hash
                );
            }
        }
        if tips.len() == clients.len() {
            let expected = tips[0].1;
            if tips.iter().all(|(_, tip)| *tip == expected) {
                return Ok(expected);
            }
        }
        ensure!(
            Instant::now() < deadline,
            "{context}: all {} peers failed to expose one exact tip within {wait:?}: {}",
            clients.len(),
            last_observed.join("; ")
        );
        sleep(POLL_INTERVAL).await;
    }
}
async fn wait_for_all_signed_tip(
    clients: &[X509Peer],
    transaction: &SignedTransaction,
    required: Option<ExactCommittedBlock>,
    wait: Duration,
    context: &str,
) -> Result<ExactCommittedBlock> {
    ensure!(!clients.is_empty(), "{context}: validator list is empty");
    let deadline = Instant::now() + wait;
    let mut canonical = required;
    let mut last_observed = Vec::new();
    loop {
        let mut matching = 0_usize;
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match query_tip(client, Some(transaction)).await {
                Ok(observed) => {
                    if observed.contains_transaction && canonical.is_none() {
                        canonical = Some(observed.block);
                    }
                    if let Some(expected) = canonical {
                        ensure!(
                            observed.block.height <= expected.height,
                            "{context}: peer {index} advanced past required exact tip \
                             {expected:?}: {:?}",
                            observed.block
                        );
                        ensure!(
                            observed.block.height != expected.height
                                || observed.block.hash == expected.hash,
                            "{context}: peer {index} exposed a divergent hash at height {}: {} != \
                             {}",
                            expected.height,
                            observed.block.hash,
                            expected.hash
                        );
                        if observed.block == expected && observed.contains_transaction {
                            matching = matching.saturating_add(1);
                        }
                    }
                    last_observed.push(format!(
                        "peer {index}: {:?}, contains={}",
                        observed.block, observed.contains_transaction
                    ));
                }
                Err(error) => last_observed.push(format!("peer {index}: {error:?}")),
            }
        }
        if matching == clients.len() {
            return canonical.ok_or_else(|| eyre!("{context}: exact tip identity is absent"));
        }
        ensure!(
            Instant::now() < deadline,
            "{context}: only {matching}/{} peers finalized signed transaction {} at exact tip \
             {canonical:?} within {wait:?}: {}",
            clients.len(),
            transaction.hash(),
            last_observed.join("; ")
        );
        sleep(POLL_INTERVAL).await;
    }
}
async fn assert_all_exact_tip(
    clients: &[X509Peer],
    expected: ExactCommittedBlock,
    context: &str,
) -> Result<()> {
    ensure!(!clients.is_empty(), "{context}: validator list is empty");
    for (index, client) in clients.iter().enumerate() {
        let observed = query_tip(client, None).await?.block;
        ensure!(
            observed == expected,
            "{context}: peer {index} changed exact tip from {expected:?} to {observed:?}"
        );
    }
    Ok(())
}
fn tagged_metadata(tag: u64) -> Result<Metadata> {
    let mut metadata = Metadata::default();
    metadata.insert("zk_x509_network_probe".parse::<Name>()?, tag);
    Ok(metadata)
}
fn instruction_transaction(
    client: &X509Peer,
    instruction: impl Into<InstructionBox>,
    tag: u64,
) -> Result<SignedTransaction> {
    let nonce = u32::try_from(tag)
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or_else(|| eyre!("native ZK-X509 transaction tag {tag} is not a nonzero u32 nonce"))?;
    let mut builder = TransactionBuilder::new(
        *client.rpc.client().network_id(),
        client.rpc.client().account().clone(),
        no_fee(),
    )
    .with_instructions([instruction.into()])
    .with_metadata(tagged_metadata(tag)?);
    builder.set_creation_time(now_duration()?);
    builder.set_ttl(ACTION_TTL);
    builder.set_nonce(nonce);
    builder
        .try_sign(client.rpc.client().key_pair().private_key())
        .wrap_err("sign exact tagged native ZK-X509 transaction")
}
async fn submit_signed_transaction(
    client: &X509Peer,
    transaction: &SignedTransaction,
    context: &str,
) -> Result<iroha_crypto::HashOf<SignedTransaction>> {
    let client = client.clone();
    let transaction = transaction.clone();
    timeout(
        SUBMISSION_TIMEOUT,
        client
            .rpc
            .account_client()
            .submit_transaction_and_wait(&transaction),
    )
    .await
    .map_err(|_| eyre!("{context}: signed transaction exceeded {SUBMISSION_TIMEOUT:?}"))?
    .wrap_err_with(|| context.to_owned())
}
async fn submit_expecting_rejection(
    client: &X509Peer,
    transaction: &SignedTransaction,
    context: &str,
    unexpected_acceptance: &str,
) -> Result<eyre::Report> {
    let error = submit_signed_transaction(client, transaction, context)
        .await
        .err()
        .ok_or_else(|| eyre!("{unexpected_acceptance}"))?;
    let failure = error
        .downcast_ref::<iroha::client::TransactionFinalityFailure>()
        .ok_or_else(|| {
            eyre!("{context}: submission failed before certified rejection: {error:?}")
        })?;
    failure.validate_for_hash(transaction.hash())?;
    ensure!(
        failure.response().status.kind == "Rejected",
        "{context}: expected a rejected transaction, got {failure}"
    );
    // Public finality identifies the terminal status. Only the signed details and both
    // inclusion proofs authenticate the execution reason for that exact transaction.
    wait_for_transaction_result_on_peers(std::slice::from_ref(client), transaction, false, context)
        .await?;
    let committed = exact_committed_transaction(client, transaction)
        .await?
        .ok_or_else(|| eyre!("{context}: certified transaction disappeared"))?;
    let reason = committed
        .result()
        .as_ref()
        .err()
        .and_then(|reason| reason.baseline())
        .ok_or_else(|| eyre!("{context}: expected a certified baseline rejection"))?;
    Ok(eyre::Report::new(reason.clone()))
}
async fn submit_instruction(
    client: &X509Peer,
    instruction: impl Into<InstructionBox>,
    tag: u64,
    context: &str,
) -> Result<(SignedTransaction, iroha_crypto::HashOf<SignedTransaction>)> {
    let transaction = instruction_transaction(client, instruction, tag)?;
    let hash = submit_signed_transaction(client, &transaction, context).await?;
    ensure!(
        *hash.as_ref() == *transaction.hash().as_ref(),
        "{context}: submitted hash differs from the signed transaction"
    );
    Ok((transaction, hash))
}
async fn exact_committed_transaction(
    client: &X509Peer,
    transaction: &SignedTransaction,
) -> Result<Option<CommittedTransaction>> {
    let peer = client.clone();
    let transaction = transaction.clone();
    let tip = peer.current_tip().await?;
    read_on_dedicated_thread(move || {
        let expected_hash = transaction.hash_as_entrypoint();
        let height = {
            let history = peer
                .history
                .lock()
                .map_err(|_| eyre!("X.509 peer history poisoned"))?;
            let observed = history
                .inputs
                .get(&expected_hash)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let mut matches = observed
                .iter()
                .copied()
                .filter(|height| height.get() <= tip.height());
            let Some(height) = matches.next() else {
                return Ok(None);
            };
            ensure!(
                matches.next().is_none(),
                "the certified prefix repeated the signed transaction entrypoint"
            );
            height
        };
        let reader = peer
            .rpc
            .client()
            .with_request_deadline(std::time::Instant::now() + PEER_CONVERGENCE_TIMEOUT);
        let committed = reader
            .get_transaction_details(expected_hash)
            .wrap_err("read exact signed transaction details")?
            .transaction;
        let expected_entrypoint = TransactionEntrypoint::External(transaction);
        ensure!(
            committed.entrypoint_hash() == &expected_hash
                && committed.entrypoint() == &expected_entrypoint
                && norito::encode_canonical(committed.entrypoint())?
                    == norito::encode_canonical(&expected_entrypoint)?,
            "certified entrypoint differs from the exact signed transaction bytes"
        );
        ensure!(
            committed.output_hash() == &HashOf::new(committed.output()),
            "finalized transaction output hash differs from its full typed output"
        );
        let carrier = if height == tip.header().height() {
            tip
        } else {
            let proof = reader.get_sumeragi_finality_proof(height, SumeragiRootScope::Global)?;
            peer.verify_through(&reader, &proof)?
        };
        ensure!(
            committed.block_hash() == &carrier.header().hash(),
            "finalized transaction carrier hash differs"
        );
        // This authenticates the original network, signature, exact input index and both
        // Merkle paths for applied and rejected results against the certified execution.
        carrier.verify_transaction_execution(reader.network_id(), &committed)?;
        Ok(Some(committed))
    })
    .await
}
async fn exact_transaction_result(
    client: &X509Peer,
    transaction: &SignedTransaction,
) -> Result<Option<bool>> {
    Ok(exact_committed_transaction(client, transaction)
        .await?
        .map(|committed| committed.result().is_ok()))
}
async fn exact_applied_transaction_visible(
    client: &X509Peer,
    transaction: &SignedTransaction,
) -> Result<bool> {
    match exact_transaction_result(client, transaction).await? {
        Some(true) => Ok(true),
        Some(false) => Err(eyre!("expected applied transaction finalized as rejected")),
        None => Ok(false),
    }
}
async fn wait_for_transaction_on_peers(
    clients: &[X509Peer],
    transaction: &SignedTransaction,
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut visible = 0_usize;
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match exact_applied_transaction_visible(client, transaction).await {
                Ok(true) => {
                    visible += 1;
                    last_observed.push(format!("peer {index}: exact transaction visible"));
                }
                Ok(false) => last_observed.push(format!("peer {index}: transaction absent")),
                Err(error) => last_observed.push(format!("peer {index}: {error}")),
            }
        }
        if visible == clients.len() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: transaction did not converge within {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}
async fn wait_for_transaction_result_on_peers(
    clients: &[X509Peer],
    transaction: &SignedTransaction,
    expected_success: bool,
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut matching = 0_usize;
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match exact_transaction_result(client, transaction).await {
                Ok(Some(success)) if success == expected_success => {
                    matching += 1;
                    last_observed.push(format!("peer {index}: expected result visible"));
                }
                Ok(Some(success)) => last_observed.push(format!(
                    "peer {index}: result success={success}, expected {expected_success}"
                )),
                Ok(None) => last_observed.push(format!("peer {index}: transaction absent")),
                Err(error) => last_observed.push(format!("peer {index}: {error}")),
            }
        }
        if matching == clients.len() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: transaction result did not converge within \
                 {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}
async fn assert_all_exact_duplicate_certificate_nullifier_results(
    clients: &[X509Peer],
    transaction: &SignedTransaction,
    context: &str,
) -> Result<()> {
    ensure!(!clients.is_empty(), "{context}: validator list is empty");
    let mut canonical: Option<(HashOf<TransactionResult>, TransactionResult)> = None;
    for (index, client) in clients.iter().enumerate() {
        let committed = exact_committed_transaction(client, transaction)
            .await?
            .ok_or_else(|| {
                eyre!("{context}: peer {index} omitted the exact finalized transaction")
            })?;
        let result = committed.result().baseline().ok_or_else(|| {
            eyre!("{context}: peer {index} returned a result outside the founded profile")
        })?;
        let observed_hash = result.hash();
        let observed_result = result.clone();
        match &observed_result {
            TransactionResult(
                Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                    InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(message),
                    ),
                ))),
                batch_outcomes,
                _,
                _,
            ) => {
                ensure!(
                    message.as_str() == DUPLICATE_CERTIFICATE_NULLIFIER_MESSAGE,
                    "{context}: peer {index} exposed the wrong smart-contract rejection: \
                     {message:?}"
                );
                ensure!(
                    batch_outcomes.is_empty(),
                    "{context}: peer {index} attached unexpected batch outcomes to the exact \
                     duplicate-nullifier rejection"
                );
            }
            actual => {
                return Err(eyre!(
                    "{context}: peer {index} exposed the wrong full transaction result: {actual:?}"
                ));
            }
        }
        if let Some((canonical_hash, canonical_result)) = &canonical {
            ensure!(
                &observed_hash == canonical_hash && &observed_result == canonical_result,
                "{context}: peer {index} full result/hash differs from the canonical peer: \
                 hash={observed_hash}, canonical_hash={canonical_hash}, \
                 result={observed_result:?}, canonical_result={canonical_result:?}"
            );
        } else {
            canonical = Some((observed_hash, observed_result));
        }
    }
    Ok(())
}
fn assert_zk_x509_capability(
    snapshot: &PrivacyExact12CapabilityManifestV1,
    expected_height: u64,
    compiled: PrivacyCompiledProfileSnapshotV1,
    expected_readiness: PrivacyCapabilityReadinessV1,
    context: &str,
) -> Result<()> {
    snapshot
        .validate()
        .wrap_err_with(|| format!("{context}: invalid capability snapshot"))?;
    ensure!(
        snapshot.committed_height == expected_height,
        "{context}: committed height {} differs from exact height {expected_height}",
        snapshot.committed_height
    );
    let row = snapshot
        .protocols
        .iter()
        .find(|row| row.protocol_id == ZK_X509_PROTOCOL)
        .ok_or_else(|| eyre!("{context}: capability snapshot omitted ZK-X509"))?;
    ensure!(
        row.compiled_profile == PrivacyCompiledProfileResultV1::Available(compiled),
        "{context}: compiled ZK-X509 binding drifted: {:?}",
        row.compiled_profile
    );
    ensure!(
        row.readiness == expected_readiness,
        "{context}: ZK-X509 readiness differs from the native profile and policy: expected {expected_readiness:?}, got {:?}",
        row.readiness
    );
    ensure!(
        row.policy.is_none(),
        "{context}: unexpected ZK-X509 protocol policy: {:?}",
        row.policy
    );
    ensure!(
        row.operation_schema == PrivacyOperationSchemaV1::ZkX509IdentityPresentationV1
            && row.execution_mode == PrivacyExecutionModeV1::PresentationAction
            && row.privacy_feature_mask.bits() == 2,
        "{context}: ZK-X509 public capability tuple drifted"
    );
    ensure!(
        row.is_network_available()
            == matches!(expected_readiness, PrivacyCapabilityReadinessV1::Available),
        "{context}: ZK-X509 network availability disagrees with native profile and policy"
    );
    Ok(())
}
async fn wait_for_available_snapshots(
    clients: &[X509Peer],
    expected_height: u64,
    compiled: PrivacyCompiledProfileSnapshotV1,
    expected_readiness: PrivacyCapabilityReadinessV1,
    context: &str,
) -> Result<()> {
    ensure!(!clients.is_empty(), "{context}: validator list is empty");
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut matching = Vec::with_capacity(clients.len());
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match privacy_capabilities(&client).await {
                Ok(snapshot) => match assert_zk_x509_capability(
                    &snapshot,
                    expected_height,
                    compiled,
                    expected_readiness,
                    context,
                ) {
                    Ok(()) => match snapshot.canonical_bytes() {
                        Ok(bytes) => {
                            last_observed.push(format!(
                                "peer {index}: exact ZK-X509 manifest at height {} with \
                                     digest {:?}",
                                snapshot.committed_height, snapshot.manifest_digest
                            ));
                            matching.push((index, snapshot, bytes));
                        }
                        Err(error) => last_observed.push(format!(
                            "peer {index}: canonical manifest encoding failed: {error}"
                        )),
                    },
                    Err(error) => last_observed.push(format!("peer {index}: {error}")),
                },
                Err(error) => last_observed.push(format!("peer {index}: query failed: {error}")),
            }
        }
        if matching.len() == clients.len() {
            let (_, canonical, canonical_bytes) = &matching[0];
            for (index, snapshot, bytes) in matching.iter().skip(1) {
                ensure!(
                    snapshot.manifest_digest == canonical.manifest_digest,
                    "{context}: peer {index} manifest digest {:?} differs from canonical {:?} at \
                     exact height {expected_height}",
                    snapshot.manifest_digest,
                    canonical.manifest_digest
                );
                ensure!(
                    bytes == canonical_bytes && snapshot == canonical,
                    "{context}: peer {index} capability manifest is not byte-identical to the \
                     canonical manifest at exact height {expected_height}"
                );
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: available snapshots did not converge within \
                 {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}
async fn advance_to_semantic_base_after_crl_second(
    clients: &[X509Peer],
    submitter: &X509Peer,
    mut semantic_base: ExactCommittedBlock,
    predecessor_this_update_unix_seconds: u64,
) -> Result<ExactCommittedBlock> {
    ensure!(
        clients.len() == 4,
        "native ZK-X509 semantic-time advance requires exactly four validators"
    );
    assert_all_exact_tip(
        clients,
        semantic_base,
        "native ZK-X509 semantic-time advance must start from one all-four exact tip",
    )
    .await?;
    if semantic_base.creation_time_ms / 1_000 > predecessor_this_update_unix_seconds {
        return Ok(semantic_base);
    }
    for ordinal in 0..SEMANTIC_TIME_ADVANCE_MAX_BLOCKS {
        let tag = SEMANTIC_TIME_ADVANCE_NONCE_BASE
            .checked_add(ordinal)
            .ok_or_else(|| eyre!("native ZK-X509 semantic-time advance nonce overflowed"))?;
        let (advance_transaction, _) = submit_instruction(
            submitter,
            Log::new(
                Level::INFO,
                format!("native ZK-X509 semantic-time advance block {ordinal}"),
            ),
            tag,
            "commit bounded native ZK-X509 semantic-time advance",
        )
        .await?;
        let next_base = wait_for_all_signed_tip(
            clients,
            &advance_transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "all four validators must finalize one exact semantic-time advance block",
        )
        .await?;
        ensure!(
            next_base.height
                == semantic_base
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 semantic-time height overflowed"))?
                && next_base.parent_hash == Some(semantic_base.hash),
            "native ZK-X509 semantic-time advance is not an exact adjacent successor: \
             prior={semantic_base:?}, next={next_base:?}"
        );
        wait_for_transaction_on_peers(
            clients,
            &advance_transaction,
            "all-four direct query of the exact semantic-time advance",
        )
        .await?;
        semantic_base = next_base;
        if semantic_base.creation_time_ms / 1_000 > predecessor_this_update_unix_seconds {
            return Ok(semantic_base);
        }
    }
    Err(eyre!(
        "native ZK-X509 semantic-time advance exhausted its explicit \
         {SEMANTIC_TIME_ADVANCE_MAX_BLOCKS}-block bound: exact base {semantic_base:?} did not \
         advance beyond predecessor CRL thisUpdate second \
         {predecessor_this_update_unix_seconds}"
    ))
}
// Exercise the release reader itself on real voters even when the native X.509 prover is unavailable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn certified_x509_reader_binds_voter_tip_and_both_transaction_outcomes() -> Result<()> {
    require_authoritative_network_mode()?;
    init_instruction_registry();
    let network = sandbox::start_network_async_or_skip(
        NetworkBuilder::new()
            .with_peers(4)
            .with_auto_populated_trusted_peers()
            .with_block_cadence(TEST_BLOCK_CADENCE)
            .with_permissioned_consensus(),
        "certified_x509_reader_binds_voter_tip_and_both_transaction_outcomes",
    )
    .await?
    .ok_or_else(|| eyre!("the X.509 reader regression requires four live validators"))?;
    let result: Result<()> = async {
        let peers = x509_peers(&network)?;
        let peer = &peers[0];
        ensure!(
            canonical_genesis_hash(peer).await? == *network.network_id().as_bytes(),
            "reader genesis differs"
        );
        let before =
            wait_for_all_common_tip(&peers, PEER_CONVERGENCE_TIMEOUT, "reader startup").await?;
        let absent = instruction_transaction(
            peer,
            Log::new(Level::INFO, "unsubmitted".to_owned()),
            70_001,
        )?;
        ensure!(
            exact_committed_transaction(peer, &absent).await?.is_none(),
            "reader reported an unsubmitted transaction"
        );
        let (applied, _) = submit_instruction(
            peer,
            Log::new(Level::INFO, "reader success".to_owned()),
            70_002,
            "reader success",
        )
        .await?;
        let applied_tip = wait_for_all_signed_tip(
            &peers,
            &applied,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "reader applied tip",
        )
        .await?;
        ensure!(
            applied_tip.parent_hash == Some(before.hash),
            "reader success has a different parent"
        );
        let missing = iroha_model_base::domain::DomainId::try_new("x509missing", "universal")?;
        let rejected = instruction_transaction(
            peer,
            iroha::data_model::isi::Unregister::domain(missing.clone()),
            70_003,
        )?;
        let rejection = submit_expecting_rejection(
            peer,
            &rejected,
            "reader missing domain",
            "accepted missing domain removal",
        )
        .await?;
        ensure!(
            rejection.chain().any(|cause| matches!(
                cause.downcast_ref::<FindError>(),
                Some(FindError::Domain(id)) if id == &missing
            )),
            "reader returned a different certified rejection: {rejection:?}"
        );
        wait_for_transaction_result_on_peers(
            &peers,
            &rejected,
            false,
            "reader certified rejection",
        )
        .await?;
        let rejected_tip = wait_for_all_signed_tip(
            &peers,
            &rejected,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "reader rejected tip",
        )
        .await?;
        ensure!(
            rejected_tip.parent_hash == Some(applied_tip.hash),
            "reader rejection has a different parent"
        );
        wait_for_transaction_on_peers(
            &x509_peers(&network)?,
            &applied,
            "fresh readers authenticate historical applied output",
        )
        .await?;
        let mut substituted = peer.clone();
        substituted.node = peers[1].node.clone();
        let error = substituted
            .current_tip()
            .await
            .expect_err("reader authenticated a substituted voter");
        ensure!(
            error_chain_contains(
                &error,
                "current finality attestation differs from exact request bindings"
            ),
            "wrong-voter control failed outside the signed request-binding check: {error:?}"
        );
        Ok(())
    }
    .await;
    network.shutdown().await;
    result
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(
    clippy::suspicious_operation_groupings,
    reason = "the semantic replay must carry a different nonce from the canonical transaction"
)]
async fn canonical_zk_x509_action_survives_four_peer_activation_replay_and_restart() -> Result<()> {
    // The actual compiled profile must succeed before any network or proof is
    // constructed. JointSecurityReductionIncomplete remains an explicit error;
    // a refusal never counts as successful delivery.
    let compiled = compiled_privacy_profile_v1(ZK_X509_PROTOCOL).wrap_err(
        "ZK-X509 four-peer delivery requires the actual canonical native profile; \
         unresolved joint security obligations leave this delivery unsuccessful",
    )?;
    let compiled_snapshot: PrivacyCompiledProfileSnapshotV1 = compiled.into();
    let resource_certificate = installed_resource_certificate().wrap_err(
        "ZK-X509 four-peer release gate requires the canonical installed native-resource \
         certificate after source pin authentication",
    )?;
    require_authoritative_network_mode()?;
    ensure!(
        resource_certificate.process_limits.rayon_worker_count
            == PRIVACY_RELEASE_RAYON_THREAD_COUNT_V1
            && resource_certificate.process_limits.rayon_worker_stack_bytes
                == u64::try_from(PRIVACY_RELEASE_STAGE_STACK_BYTES_V1)
                    .expect("fixed release stack size fits u64"),
        "authenticated X.509 resource topology does not match the exact in-process release pool"
    );
    let prover_timeout = authenticated_network_prover_timeout(&resource_certificate)?;
    initialize_privacy_release_rayon_pool_v1().map_err(|error| {
        eyre!("initialize exact authenticated X.509 release worker pool: {error}")
    })?;
    init_instruction_registry();
    // The certified reader fetches full proof-bearing transactions after restart.
    // Give it the same local query budget as the 10 MiB resource-policy test.
    let builder = NetworkBuilder::new()
        .with_config_layer(transaction_details::maximum_frame_budget)
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(TEST_BLOCK_CADENCE)
        .with_permissioned_consensus();
    let network = sandbox::start_network_async_or_skip(builder, RELEASE_TEST_NAME)
        .await?
        .ok_or_else(|| {
            eyre!(
                "{RELEASE_TEST_NAME}: authoritative four-peer release target cannot skip network \
                 startup under any environment"
            )
        })?;
    let result: Result<()> = async {
        ensure!(
            network.peers().len() == 4,
            "native ZK-X509 release gate requires exactly four trusted validators"
        );
        let all_clients = x509_peers(&network)?;
        let client = all_clients[0].clone();
        let genesis_hash = canonical_genesis_hash(&client).await?;
        ensure!(
            client.rpc.client().network_id().as_bytes() == &genesis_hash,
            "client network ID is not derived from the canonical genesis hash"
        );
        let (grant_transaction, _) = submit_instruction(
            &client,
            Grant::account_permission(Permission::from(CanEnactGovernance), client.rpc.client().account().clone()),
            50_000,
            "grant CanEnactGovernance for native ZK-X509 release",
        )
        .await?;
        wait_for_transaction_on_peers(
            &all_clients,
            &grant_transaction,
            "native ZK-X509 governance permission convergence",
        )
        .await?;
        let ready_height = privacy_capabilities(&client).await?.committed_height;
        wait_for_available_snapshots(&all_clients, ready_height, compiled_snapshot,
            PrivacyCapabilityReadinessV1::Available,
            "native ZK-X509 is available with no protocol policy row").await?;
        let trusted_block_timestamp_ms = latest_committed_block_timestamp_ms(&client).await?;
        let creation_time = now_duration()?;
        let action_context = PrivacyReleaseTransactionContextV1 {
            network_id: *client.rpc.client().network_id(),
            authority: client.rpc.client().account().clone(),
            creation_time,
            time_to_live: Some(ACTION_TTL),
            nonce: NonZeroU32::new(50_002),
            fee_payment: no_fee(),
            metadata: tagged_metadata(50_002)?,
            genesis_hash,
        };
        let signing_key = client.rpc.client().key_pair().private_key().clone();
        let initial_resource_certificate = resource_certificate.clone();
        let build_actions = tokio::task::spawn_blocking(move || {
            build_privacy_release_zk_x509_network_actions_v1(
                &(action_context),
                trusted_block_timestamp_ms,
                [0x5A; 32],
                &initial_resource_certificate,
                SUBMISSION_TIMEOUT,
                &signing_key,
            )
            .map_err(|error| eyre!("build native ZK-X509 network action: {error:?}"))
        });
        let actions: PrivacyReleaseZkX509NetworkActionsV1 = timeout(prover_timeout, build_actions)
            .await
            .map_err(|_| {
                eyre!(
                    "native ZK-X509 action construction exceeded the authenticated \
                     {prover_timeout:?} proof budget that preserves the \
                     {SUBMISSION_TIMEOUT:?} admission reserve"
                )
            })?
            .map_err(|error| eyre!("native ZK-X509 prover task failed: {error}"))??;
        ensure!(
            &actions.statement.wallet_account == client.rpc.client().account()
                && actions.statement.context.network_id == *client.rpc.client().network_id()
                && actions.statement.context.action_index == 0
                && actions.statement.context.parameter_id == compiled.parameter_id
                && actions.statement.context.parameter_digest == compiled.parameter_digest
                && actions.statement.context.verifier_digest == compiled.verifier_digest
                && actions.statement.context.statement_schema_digest
                    == compiled.statement_schema_digest
                && actions.statement.context.engine_manifest_digest
                    == compiled.engine_manifest_digest
                && !actions
                    .statement
                    .context
                    .transaction_intent_digest
                    .is_zero(),
            "native ZK-X509 builder did not bind the exact transaction authority and production \
             context"
        );
        ensure!(
            actions.statement.trust_anchor_record_digest == actions.trust_anchor.record_digest
                && actions.statement.certificate_policy_record_digest
                    == actions.certificate_policy.record_digest
                && actions.statement.crl_record_digest == actions.crl.record_digest
                && !actions.statement.certificate_nullifier.is_zero(),
            "native ZK-X509 action did not carry its exact governed revisions"
        );
        let (original_intent, canonical_proof) = signed_zk_x509_transport(
            &actions.canonical_transaction, &actions.statement, &compiled_snapshot,
        )?;
        let (malformed_intent, malformed_proof) = signed_zk_x509_transport(
            &actions.malformed_transaction, &actions.statement, &compiled_snapshot,
        )?;
        ensure!(
            actions.canonical_transaction.nonce() == NonZeroU32::new(50_002)
                && actions.malformed_transaction.nonce() == NonZeroU32::new(50_002)
                && actions.malformed_transaction.hash() != actions.canonical_transaction.hash()
                && malformed_intent == original_intent
                && malformed_proof[0] == canonical_proof[0] ^ 0x80
                && malformed_proof[1..] == canonical_proof[1..],
            "native ZK-X509 malformed control must change only the signed proof's magic bit"
        );
        let governance_transactions = [
            submit_instruction(
                &client,
                RegisterPrivacyZkX509TrustAnchorV1::new(actions.trust_anchor),
                50_003,
                "register native ZK-X509 trust-anchor origin",
            )
            .await?
            .0,
            submit_instruction(
                &client,
                RegisterPrivacyZkX509CertificatePolicyV1::new(
                    actions.certificate_policy.clone(),
                ),
                50_004,
                "register native ZK-X509 certificate-policy origin",
            )
            .await?
            .0,
            submit_instruction(
                &client,
                RegisterPrivacyZkX509CrlV1::new(actions.crl),
                50_005,
                "register native ZK-X509 signed-CRL origin",
            )
            .await?
            .0,
        ];
        for (transaction, label) in governance_transactions.iter().zip([
            "trust-anchor",
            "certificate-policy",
            "signed-CRL",
        ]) {
            wait_for_transaction_on_peers(
                &all_clients,
                transaction,
                &format!("native ZK-X509 {label} convergence"),
            )
            .await?;
        }
        require_live_x509_submission_window(
            &client,
            &actions.statement,
            "pre-submit malformed native ZK-X509 control",
        ).await?;
        let malformed_error = submit_expecting_rejection(
            &client,
            &actions.malformed_transaction,
            "signed malformed native ZK-X509 proof must reject",
            "signed malformed native ZK-X509 proof was accepted",
        )
        .await?;
        ensure!(
            error_chain_contains(&malformed_error, "native X.509 verification failed")
                && error_chain_contains(&malformed_error, "proof envelope is malformed"),
            "malformed native ZK-X509 proof rejected for wrong reason: {malformed_error:?}"
        );
        wait_for_transaction_result_on_peers(
            &all_clients,
            &actions.malformed_transaction,
            false,
            "malformed native ZK-X509 rejection convergence",
        )
        .await?;
        let pre_outage_tip = wait_for_all_common_tip(
            &all_clients,
            PEER_CONVERGENCE_TIMEOUT,
            "pre-outage native ZK-X509 exact-tip convergence",
        )
        .await?;
        wait_for_available_snapshots(
            &all_clients,
            pre_outage_tip.height,
            compiled_snapshot,
            PrivacyCapabilityReadinessV1::Available,
            "pre-outage byte-identical default-policy ZK-X509 manifests",
        )
        .await?;
        let restart_index = all_clients.len() - 1;
        let restart_peer = network.peers()[restart_index].clone();
        let config_layers = network.config_layers().collect::<Vec<_>>();
        ensure!(
            restart_peer.shutdown_if_started().await,
            "selected ZK-X509 validator was not running before restart coverage"
        );
        let healthy_clients = all_clients[..restart_index].to_vec();
        require_live_x509_submission_window(
            &client,
            &actions.statement,
            "pre-submit canonical native ZK-X509 action",
        ).await?;
        let submitted_hash = submit_signed_transaction(
            &client,
            &actions.canonical_transaction,
            "submit canonical native ZK-X509 action through three-validator DA/RBC",
        )
        .await?;
        ensure!(
            *submitted_hash.as_ref() == *actions.canonical_transaction.hash().as_ref(),
            "submitted native ZK-X509 hash differs from the signed transaction"
        );
        let canonical_action_block = wait_for_all_signed_tip(
            &healthy_clients,
            &actions.canonical_transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "three healthy validators must finalize the native ZK-X509 action at one exact tip",
        )
        .await?;
        ensure!(
            canonical_action_block.height
                == pre_outage_tip
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 action height overflowed"))?
                && canonical_action_block.parent_hash == Some(pre_outage_tip.hash),
            "native ZK-X509 action block is not the exact successor of the pre-outage tip: \
             pre_outage={pre_outage_tip:?}, action={canonical_action_block:?}"
        );
        wait_for_transaction_on_peers(
            &healthy_clients,
            &actions.canonical_transaction,
            "healthy-peer direct query of canonical native ZK-X509 finality",
        )
        .await?;
        for (index, replay_client) in healthy_clients.iter().enumerate() {
            let replay_error = timeout(SUBMISSION_TIMEOUT, replay_client.rpc.account_client().submit_transaction(&actions.canonical_transaction)).await.map_err(|_| eyre!("pre-restart native ZK-X509 replay to peer {index} submission exceeded {SUBMISSION_TIMEOUT:?}"))?
                .wrap_err_with(|| {
                    format!("submit exact native ZK-X509 replay to healthy peer {index}")
                })
                .expect_err("pre-restart peer accepted exact native ZK-X509 replay");
            ensure!(
                is_exact_committed_transaction_replay(&replay_error),
                "pre-restart peer {index} rejected native ZK-X509 replay without the exact \
                 committed-duplicate code and reason: {replay_error:?}"
            );
            assert_all_exact_tip(
                &healthy_clients,
                canonical_action_block,
                &format!("pre-restart replay through peer {index} must not advance any validator"),
            ).await?;
        }
        let (catch_up_transaction, _) = submit_instruction(
            &client,
            Log::new(
                Level::INFO,
                "native ZK-X509 post-action restart catch-up sentinel".to_owned(),
            ),
            50_006,
            "commit native ZK-X509 post-action catch-up sentinel",
        )
        .await?;
        let sentinel_block = wait_for_all_signed_tip(
            &healthy_clients,
            &catch_up_transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "three healthy validators must finalize the catch-up sentinel at one exact tip",
        )
        .await?;
        ensure!(
            sentinel_block.height
                == canonical_action_block
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 sentinel height overflowed"))?
                && sentinel_block.parent_hash == Some(canonical_action_block.hash)
                && sentinel_block.hash != canonical_action_block.hash,
            "native ZK-X509 sentinel is not the exact adjacent successor of the canonical \
             action: action={canonical_action_block:?}, \
             sentinel={sentinel_block:?}"
        );
        wait_for_transaction_on_peers(
            &healthy_clients,
            &catch_up_transaction,
            "three-validator direct query of native ZK-X509 catch-up sentinel finality",
        )
        .await?;
        timeout(
            RESTART_TIMEOUT,
            restart_peer.start_checked(config_layers.iter(), None),
        )
        .await
        .map_err(|_| eyre!("native ZK-X509 peer restart exceeded {RESTART_TIMEOUT:?}"))?
        .wrap_err("restart native ZK-X509 validator from persisted state")?;
        let recovered_clients = x509_peers(&network)?;
        let recovered_sentinel = wait_for_all_signed_tip(
            &recovered_clients,
            &catch_up_transaction,
            Some(sentinel_block),
            RESTART_TIMEOUT,
            "restarted validator must recover the exact sentinel height, hash, and parent",
        )
        .await?;
        ensure!(
            recovered_sentinel == sentinel_block,
            "post-restart sentinel identity drifted: expected {sentinel_block:?}, got \
             {recovered_sentinel:?}"
        );
        wait_for_available_snapshots(
            &recovered_clients,
            sentinel_block.height,
            compiled_snapshot,
            PrivacyCapabilityReadinessV1::Available,
            "post-restart byte-identical default-policy ZK-X509 manifests at the exact sentinel",
        )
        .await?;
        wait_for_transaction_on_peers(
            &recovered_clients,
            &actions.canonical_transaction,
            "post-restart canonical native ZK-X509 transaction visibility",
        )
        .await?;
        wait_for_transaction_on_peers(
            &recovered_clients,
            &catch_up_transaction,
            "post-restart native ZK-X509 successor sentinel visibility",
        )
        .await?;
        wait_for_transaction_result_on_peers(
            &recovered_clients,
            &actions.malformed_transaction,
            false,
            "post-restart malformed native ZK-X509 rejection visibility",
        )
        .await?;
        wait_for_transaction_on_peers(
            &recovered_clients,
            &actions.canonical_transaction,
            "post-restart all-four canonical native ZK-X509 visibility",
        )
        .await?;
        let restarted_client = recovered_clients[restart_index].clone();
        let semantic_base_block = timeout(
            SEMANTIC_TIME_ADVANCE_TIMEOUT,
            advance_to_semantic_base_after_crl_second(
                &recovered_clients,
                &restarted_client,
                recovered_sentinel,
                actions.crl.this_update_unix_seconds,
            ),
        )
        .await
        .map_err(|_| {
            eyre!(
                "bounded all-four native ZK-X509 semantic-time advance exceeded \
                 {SEMANTIC_TIME_ADVANCE_TIMEOUT:?}"
            )
        })??;
        let semantic_trusted_block_timestamp_ms = semantic_base_block.creation_time_ms;
        ensure!(
            semantic_trusted_block_timestamp_ms / 1_000
                > actions.crl.this_update_unix_seconds,
            "native ZK-X509 semantic base did not strictly advance beyond predecessor CRL \
             thisUpdate: base={semantic_base_block:?}, predecessor_second={}",
            actions.crl.this_update_unix_seconds
        );
        let semantic_action_context = PrivacyReleaseTransactionContextV1 {
            network_id: *restarted_client.rpc.client().network_id(),
            authority: restarted_client.rpc.client().account().clone(),
            creation_time: now_duration()?,
            time_to_live: Some(ACTION_TTL),
            nonce: NonZeroU32::new(50_008),
            fee_payment: no_fee(),
            metadata: tagged_metadata(50_008)?,
            genesis_hash,
        };
        let semantic_signing_key = restarted_client.rpc.client().key_pair().private_key().clone();
        let semantic_resource_certificate = resource_certificate.clone();
        let current_crl = actions.crl.clone();
        let build_semantic_replay = tokio::task::spawn_blocking(move || {
            build_privacy_release_zk_x509_semantic_replay_v1(
                &(semantic_action_context),
                semantic_trusted_block_timestamp_ms,
                current_crl,
                [0x6B; 32],
                &semantic_resource_certificate,
                SUBMISSION_TIMEOUT,
                &semantic_signing_key,
            )
            .map_err(|error| eyre!("build fresh native ZK-X509 semantic replay: {error:?}"))
        });
        let semantic_replay: PrivacyReleaseZkX509SemanticReplayV1 =
            timeout(prover_timeout, build_semantic_replay)
                .await
                .map_err(|_| {
                    eyre!(
                        "fresh native ZK-X509 semantic replay construction exceeded its own \
                         authenticated {prover_timeout:?} proof budget that preserves the \
                         {SUBMISSION_TIMEOUT:?} admission reserve"
                    )
                })?
                .map_err(|error| eyre!("fresh native ZK-X509 prover task failed: {error}"))??;
        let (semantic_intent, semantic_proof) = signed_zk_x509_transport(
            &semantic_replay.transaction, &semantic_replay.statement, &compiled_snapshot,
        )?;
        ensure!(
            actions.statement.context.action_index == 0
                && semantic_replay.statement.context.action_index == 0
                && actions.canonical_transaction.nonce() == NonZeroU32::new(50_002)
                && semantic_replay.transaction.nonce() == NonZeroU32::new(50_008)
                && semantic_replay.transaction.nonce()
                    != actions.canonical_transaction.nonce()
                && semantic_replay.statement.context.transaction_intent_digest
                    != actions.statement.context.transaction_intent_digest
                && semantic_intent != original_intent
                && semantic_replay.transaction.hash() != actions.canonical_transaction.hash(),
            "fresh native ZK-X509 semantic replay did not preserve index zero while changing its \
             nonce, intent, and signed transaction hash"
        );
        ensure!(
            canonical_proof != semantic_proof,
            "fresh native ZK-X509 semantic replay reproduced the original proof bytes"
        );
        let expected_semantic_time = semantic_trusted_block_timestamp_ms / 1_000;
        let expected_semantic_deadline = expected_semantic_time
            .checked_add(300)
            .ok_or_else(|| eyre!("fresh native ZK-X509 presentation deadline overflowed"))?;
        ensure!(
            semantic_replay.statement.certificate_nullifier
                == actions.statement.certificate_nullifier
                && semantic_replay.statement.trust_anchor_record_digest
                    == actions.statement.trust_anchor_record_digest
                && semantic_replay
                    .statement
                    .certificate_policy_record_digest
                    == actions.statement.certificate_policy_record_digest
                && semantic_replay.statement.crl_record_digest
                    == semantic_replay.crl_successor.record_digest
                && semantic_replay.statement.crl_record_epoch
                    == semantic_replay.crl_successor.record_epoch
                && semantic_replay.statement.presentation_not_before_unix_seconds
                    == expected_semantic_time
                && semantic_replay.statement.presentation_not_after_unix_seconds
                    == expected_semantic_deadline,
            "fresh native ZK-X509 semantic replay changed certificate identity or failed to bind \
             the committed-time successor CRL window"
        );
        ensure!(
            semantic_replay.crl_successor.record_epoch
                == actions
                    .crl
                    .record_epoch
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 CRL epoch overflowed"))?
                && semantic_replay.crl_successor.crl_number
                    == actions
                        .crl
                        .crl_number
                        .checked_add(1)
                        .ok_or_else(|| eyre!("native ZK-X509 CRLNumber overflowed"))?
                && semantic_replay.crl_successor.previous_record_digest
                    == Some(actions.crl.record_digest)
                && semantic_replay.crl_successor.trust_anchor_id == actions.crl.trust_anchor_id
                && semantic_replay.crl_successor.certificate_policy_id
                    == actions.crl.certificate_policy_id
                && semantic_replay.crl_successor.issuer_spki_digest
                    == actions.crl.issuer_spki_digest
                && semantic_replay.crl_successor.crl_der_digest != actions.crl.crl_der_digest
                && semantic_replay.crl_successor.this_update_unix_seconds
                    == expected_semantic_time
                && semantic_replay.crl_successor.this_update_unix_seconds
                    > actions.crl.this_update_unix_seconds
                && semantic_replay.crl_successor.next_update_unix_seconds
                    == expected_semantic_deadline
                        .checked_add(1)
                        .ok_or_else(|| eyre!("native ZK-X509 CRL nextUpdate overflowed"))?,
            "fresh native ZK-X509 CRL is not the exact signed epoch/number/digest-linked successor"
        );
        let (crl_rotation_transaction, _) = submit_instruction(
            &restarted_client,
            RotatePrivacyZkX509CrlV1::new(
                actions.crl.record_digest,
                semantic_replay.crl_successor.clone(),
            ),
            50_007,
            "rotate native ZK-X509 to the fresh signed-CRL successor through the restarted validator",
        )
        .await?;
        ensure!(
            crl_rotation_transaction.nonce() == NonZeroU32::new(50_007)
                && semantic_replay.transaction.nonce() == NonZeroU32::new(50_008),
            "fresh signed-CRL rotation and semantic replay nonces do not follow submission order"
        );
        let crl_rotation_block = wait_for_all_signed_tip(
            &recovered_clients,
            &crl_rotation_transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "all four validators must finalize the exact fresh signed-CRL rotation",
        )
        .await?;
        ensure!(
            crl_rotation_block.height
                == semantic_base_block
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 CRL rotation height overflowed"))?
                && crl_rotation_block.parent_hash == Some(semantic_base_block.hash),
            "fresh signed-CRL rotation is not the exact successor of the semantic base: \
             base={semantic_base_block:?}, rotation={crl_rotation_block:?}"
        );
        wait_for_transaction_on_peers(
            &recovered_clients,
            &crl_rotation_transaction,
            "all-four direct query of the fresh signed-CRL rotation",
        )
        .await?;
        require_live_x509_submission_window(
            &restarted_client,
            &semantic_replay.statement,
            "pre-submit fresh post-restart native ZK-X509 semantic replay",
        ).await?;
        let semantic_replay_error = submit_expecting_rejection(
            &restarted_client,
            &semantic_replay.transaction,
            "submit fresh native ZK-X509 semantic replay through the restarted validator",
            "fresh native ZK-X509 semantic replay was accepted despite its consumed certificate nullifier",
        )
        .await?;
        ensure!(
            error_chain_contains(
                &semantic_replay_error,
                DUPLICATE_CERTIFICATE_NULLIFIER_MESSAGE,
            ),
            "fresh native ZK-X509 semantic replay rejected for the wrong category: \
             {semantic_replay_error:?}"
        );
        let semantic_rejection_block = wait_for_all_signed_tip(
            &recovered_clients,
            &semantic_replay.transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "all four validators must finalize one exact rejected semantic-replay result",
        )
        .await?;
        ensure!(
            semantic_rejection_block.height
                == crl_rotation_block
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 rejection height overflowed"))?
                && semantic_rejection_block.parent_hash == Some(crl_rotation_block.hash),
            "fresh semantic replay rejection produced a missing or unintended extra tip: \
             rotation={crl_rotation_block:?}, rejection={semantic_rejection_block:?}"
        );
        wait_for_transaction_result_on_peers(
            &recovered_clients,
            &semantic_replay.transaction,
            false,
            "fresh native ZK-X509 duplicate-nullifier rejection convergence",
        )
        .await?;
        assert_all_exact_duplicate_certificate_nullifier_results(
            &recovered_clients,
            &semantic_replay.transaction,
            "fresh native ZK-X509 duplicate-nullifier exact result identity",
        ).await?;
        assert_all_exact_tip(
            &recovered_clients,
            semantic_rejection_block,
            "fresh semantic replay rejection must leave every validator at its one exact result tip",
        ).await?;
        let (successor_transaction, _) = submit_instruction(
            &restarted_client,
            Log::new(
                Level::INFO,
                "native ZK-X509 all-four post-restart successor".to_owned(),
            ),
            50_009,
            "submit native ZK-X509 successor through the restarted validator",
        )
        .await?;
        ensure!(
            successor_transaction.nonce() == NonZeroU32::new(50_009),
            "post-restart liveness successor lost its ordered transaction nonce"
        );
        let successor_block = wait_for_all_signed_tip(
            &recovered_clients,
            &successor_transaction,
            None,
            PEER_CONVERGENCE_TIMEOUT,
            "all four validators must finalize one exact post-restart successor",
        )
        .await?;
        ensure!(
            successor_block.height
                == semantic_rejection_block
                    .height
                    .checked_add(1)
                    .ok_or_else(|| eyre!("native ZK-X509 successor height overflowed"))?
                && successor_block.parent_hash == Some(semantic_rejection_block.hash)
                && successor_block.hash != semantic_rejection_block.hash,
            "post-restart block is not the exact adjacent successor of the semantic-replay \
             rejection: rejection={semantic_rejection_block:?}, successor={successor_block:?}"
        );
        wait_for_transaction_on_peers(
            &recovered_clients,
            &successor_transaction,
            "all-four direct query of the exact post-restart successor",
        )
        .await?;
        wait_for_available_snapshots(
            &recovered_clients,
            successor_block.height,
            compiled_snapshot,
            PrivacyCapabilityReadinessV1::Available,
            "all-four byte-identical default-policy ZK-X509 manifests at the exact successor",
        )
        .await?;
        for (index, replay_client) in recovered_clients.iter().enumerate() {
            let post_restart_replay_error = timeout(SUBMISSION_TIMEOUT, replay_client.rpc.account_client().submit_transaction(&actions.canonical_transaction)).await.map_err(|_| eyre!("post-restart native ZK-X509 replay to peer {index} submission exceeded {SUBMISSION_TIMEOUT:?}"))?
                .wrap_err_with(|| format!("submit exact native ZK-X509 replay to peer {index}"))
                .expect_err("post-restart peer accepted exact native ZK-X509 replay");
            ensure!(
                is_exact_committed_transaction_replay(&post_restart_replay_error),
                "post-restart peer {index} rejected native ZK-X509 replay without the exact \
                 committed-duplicate code and reason: {post_restart_replay_error:?}"
            );
            assert_all_exact_tip(
                &recovered_clients,
                successor_block,
                &format!(
                    "post-restart replay through peer {index} must not advance any validator"
                ),
            ).await?;
        }
        wait_for_transaction_on_peers(
            &recovered_clients,
            &actions.canonical_transaction,
            "all-four direct post-replay query of canonical native ZK-X509 finality",
        )
        .await?;
        for (index, recovered_client) in recovered_clients.iter().enumerate() {
            ensure!(
                canonical_genesis_hash(recovered_client).await? == genesis_hash,
                "post-restart peer {index} derived a different canonical genesis hash"
            );
        }
        println!(
            "TAIRA_PRIVACY_PROTOCOL_FOUR_PEER_CASE_V1:privacy_exact12_zk_x509_network::canonical_zk_x509_action_survives_four_peer_activation_replay_and_restart:passed"
        );
        Ok(())
    }
    .await;
    network.shutdown().await;
    result
}
