//! Real native preparation and file wallet with synthetic committee and certified execution responses.

use super::super::{
    Completion, FilePrivateSettlementWallet, MAX_PRIVATE_SETTLEMENT_WALLET_BYTES, STATE_NAME,
    test_fixture,
};
use crate::{
    FilePrivateSettlementArtifacts, OneCallPrivateSettlementOperation,
    OneCallPrivateSettlementRequest, PrivateSettlementBusinessTerms,
    PrivateSettlementRestrictedOpening,
    cold_context_tests::bind_world_rows,
    test_support::{client_with_base_url, compatible_capabilities_response},
};
use iroha::{
    client::{
        Client, PrivateSettlementBundleReceiptResponseV1, PrivateSettlementBundleSubmitRequestV1,
        PrivateSettlementRunOptions,
    },
    http::{HttpTransport, TransportFuture, TransportRequest},
    workflow::FileWorkflowStorage,
};
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::{
        atomic_private_settlement_program_id_v1,
        test_fixtures::{ApsSettlementAccountsV1, ApsSidecarMaterialFixtureV1},
    },
    proof_managed_accumulator::build_proof_managed_frontier_v1,
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::AccountId,
    block::{
        BlockSignatures,
        builder::BlockBuilder,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    isi::private_settlement::{
        AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
        RegisterAtomicPrivateSettlementPrepareV1,
    },
    nexus::*,
    privacy::*,
    sumeragi_finality::{SumeragiFinalityProof, test_fixtures::NativeFinalityFixture},
    transaction::{
        Executable, SignedTransaction, TransactionEntrypoint, TransactionResult,
        error::{TransactionLimitError, TransactionRejectionReason},
    },
};
use iroha_test_samples::private_settlement::{context_fixture, finalization_authority_v1};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

mod committee;
mod leg_evidence;
mod preflight;
mod register_limit;
const EXPIRY: u64 = 5;

fn open_wallet(path: &Path) -> FilePrivateSettlementWallet {
    FilePrivateSettlementWallet::open(
        path.join("wallet"),
        &[35; 32],
        MAX_PRIVATE_SETTLEMENT_WALLET_BYTES,
    )
    .unwrap()
}

fn funded_context(
    client: &Client,
    wallet: &FilePrivateSettlementWallet,
) -> (
    PrivateSettlementContextsProofV1,
    OneCallPrivateSettlementRequest,
) {
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            PrivateSettlementCapsulePaddingV1::KiB16,
        )
    };
    let (contexts, request, _) = funded_context_with(client, wallet, [canonical(), canonical()]);
    (contexts, request)
}

/// Stage both original legs in `wallet`, leg `i` signed by `legs[i].0` under an audit policy
/// fixing the class `legs[i].1`, and select their funded contexts, whose pool projections
/// commit that policy's digest. Also returns the two fixture legs, whose governed auditor
/// credentials open the prepared capsules.
fn funded_context_with(
    client: &Client,
    wallet: &FilePrivateSettlementWallet,
    legs: [(ApsSettlementAccountsV1, PrivateSettlementCapsulePaddingV1); 2],
) -> (
    PrivateSettlementContextsProofV1,
    OneCallPrivateSettlementRequest,
    Vec<ApsSidecarMaterialFixtureV1>,
) {
    let (mut originals, manifest) =
        test_fixture::original_materials_with_accounts(*client.network_id(), 2, EXPIRY, legs);
    let intent = manifest.proof_intent();
    let mut terms = Vec::new();
    let mut contexts = Vec::new();
    for (ordinal, original) in (0_u8..).zip(&mut originals) {
        let authorized = test_fixture::authorize_original(&intent, ordinal, original);
        let plaintext = authorized.plaintext();
        let governance = &original.pool_governance;
        let body = &governance.body;
        let mut context = context_fixture(client.network_id(), client.account());
        let mut commitments = plaintext
            .inputs
            .iter()
            .map(|input| input.commitment)
            .collect::<Vec<_>>();
        commitments.sort_unstable();
        let namespace = PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
                pool_id: body.pool_id,
                program_id: atomic_private_settlement_program_id_v1().unwrap(),
            }),
        );
        let frontier = build_proof_managed_frontier_v1(namespace, &commitments).unwrap();
        context.pool.pool = PrivateSettlementPoolStateV1 {
            version: 1,
            route: body.route,
            pool_id: body.pool_id,
            restricted_pool_policy_digest: governance.governance_digest,
            epoch: 1,
            root: frontier.root,
            tree_size: frontier.tree_size,
            leaf: frontier.leaf,
            ommers: frontier.ommers,
        };
        context.pool.governance = PrivateSettlementPoolGovernanceProjectionV1 {
            version: body.version,
            route: body.route,
            pool_id: body.pool_id,
            asset_binding_commitment: body.asset_binding_commitment,
            audit_policy_digest: body.audit_policy_digest,
            audit_key_epoch: body.audit_key_epoch,
            lifecycle: body.lifecycle,
            governance_digest: governance.governance_digest,
            prior_revisions: Vec::new(),
        };
        let business = PrivateSettlementBusinessTerms {
            asset: plaintext.asset_definition_id.clone(),
            payer: plaintext.payer.clone(),
            recipient: plaintext.recipient.clone(),
            amount: plaintext.amount,
            reimbursement: plaintext.sponsor_reimbursement_amount,
            memo: plaintext.memo.clone(),
        };
        wallet
            .stage_authorized(
                &intent,
                ordinal,
                &business,
                PrivateSettlementRestrictedOpening {
                    governance: governance.clone(),
                    policy: original.sidecar.policy.clone(),
                },
                authorized,
            )
            .unwrap();
        terms.push(business);
        contexts.push(context);
    }
    bind_world_rows(&mut contexts);
    let window = PrivateSettlementPolicyV1::from_parameters(&contexts[0].parameters)
        .unwrap()
        .current_limits
        .sidecar_retention_blocks;
    let endpoints = (0..4)
        .map(|index| format!("http://member-{index}.invalid/").parse().unwrap())
        .collect::<Vec<_>>();
    let request = OneCallPrivateSettlementRequest::new(
        intent,
        terms,
        contexts[0].pool.world.schema_hash,
        0,
        vec![endpoints; 2],
        EXPIRY + window,
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
        32 * 1024 * 1024,
        96 * 1024 * 1024,
    )
    .unwrap();
    (
        PrivateSettlementContextsProofV1 { contexts },
        request,
        originals,
    )
}

struct IncludedCarrier {
    hash: String,
    height: u64,
    reason: Option<PrivateSettlementAbortReasonV1>,
    finalize: bool,
    rejected: bool,
    // The canonical signed frame admission measures.
    frame_bytes: u64,
}

struct Ledger {
    chain: NativeFinalityFixture,
    proofs: BTreeMap<u64, SumeragiFinalityProof>,
    carriers: Vec<IncludedCarrier>,
    hide_latest: bool,
    delay_ordinary_execution: bool,
    reject_register: bool,
    committees: committee::Committees,
    queries: Vec<String>,
    // Public locator for a Finalize or an externally submitted Abort. Local Abort
    // tests deliberately leave this Pending to exercise exact identity recovery.
    receipt: Option<PrivateSettlementBundleReceiptResponseV1>,
}
struct Transport(Mutex<Ledger>);

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeAbortFixture")
    }
}

fn json<T: norito::json::JsonSerialize>(value: &T) -> eyre::Result<http::Response<Vec<u8>>> {
    Ok(http::Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(norito::json::to_vec(value)?)?)
}

impl Ledger {
    // Another coordinator can obtain the complete manifest from the registered carrier.
    // It has the sponsor's signing authority but no access to the first wallet or journal.
    fn include_external_abort(&mut self, sponsor: &Client) {
        let tip = self
            .chain
            .verifier()
            .verify_retained_decision(self.chain.latest())
            .unwrap();
        let Some(TransactionEntrypoint::External(transaction)) =
            tip.block().network_entrypoint_at(0)
        else {
            panic!("expected the sponsor's Register")
        };
        let Executable::Instructions(instructions) = transaction.instructions() else {
            panic!("expected a direct Register")
        };
        let register = instructions[0]
            .as_any()
            .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
            .unwrap();
        let manifest = &register.barrier.manifest;
        let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
        let request = sponsor
            .build_private_settlement_abort_request_v1(
                manifest,
                reason,
                PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
            )
            .unwrap();
        self.include(request.transaction).unwrap();
        self.receipt = Some(PrivateSettlementBundleReceiptResponseV1::Aborted(
            PrivateSettlementAbortReceiptV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                manifest_digest: manifest.manifest_digest().unwrap(),
                finalized_height: self.chain.latest().height(),
                reason,
            },
        ));
    }

    fn include(&mut self, transaction: SignedTransaction) -> eyre::Result<()> {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            panic!("direct carrier")
        };
        let finalize = instructions[0]
            .as_any()
            .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
            .cloned();
        let (manifest, reason) = if let Some(abort) = instructions[0]
            .as_any()
            .downcast_ref::<AbortAtomicPrivateSettlementV1>(
        ) {
            (&abort.manifest, Some(abort.reason))
        } else if let Some(finalize) = &finalize {
            (&finalize.commit_bundle.manifest, None)
        } else {
            let register = instructions[0]
                .as_any()
                .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
                .expect("a Register, Finalize or Abort carrier");
            (&register.barrier.manifest, None)
        };
        transaction.verify_signature()?;
        let frame_bytes = SignedTransaction::canonical_frame_len_from_wire_len_v1(
            transaction.encode_wire_v1()?.len(),
        )
        .and_then(|frame| u64::try_from(frame).ok())
        .expect("the carrier frame length fits u64");
        assert_eq!(transaction.authority(), manifest.sponsor());
        assert_eq!(
            transaction.fee_payment_intent(),
            &manifest.public_fee_intent
        );
        let head = self.chain.latest().height();
        if let Some(reason) = reason {
            assert_eq!(
                reason == PrivateSettlementAbortReasonV1::Expired,
                head + 1 > manifest.expiry_height,
                "Torii checks the next candidate height at ingress"
            );
        }
        if self.delay_ordinary_execution
            && reason == Some(PrivateSettlementAbortReasonV1::ParticipantRejected)
        {
            // The ordinary carrier was admissible when queued. Another block claims its
            // last eligible height before the queued transaction reaches execution.
            assert_eq!(head + 1, manifest.expiry_height);
            let block = self
                .chain
                .block_with_submitted_work(self.chain.next_header());
            let proof = self.chain.certify(block);
            self.proofs.insert(proof.height(), proof);
        }
        let header = self.chain.next_header();
        let height = header.height().get();
        let rejected = (reason.is_none() && finalize.is_none() && self.reject_register)
            || reason.is_some_and(|reason| {
                (reason == PrivateSettlementAbortReasonV1::Expired)
                    != (height > manifest.expiry_height)
            });
        let hash = transaction.hash().to_string();
        assert!(
            self.carriers.iter().all(|entry| entry.hash != hash),
            "unexpected retransmission"
        );
        let mut block = BlockBuilder::new(header);
        block.push_transaction(transaction);
        let mut block = block.build(BlockSignatures::default());
        let result = if rejected {
            Err(TransactionRejectionReason::LimitCheck(
                TransactionLimitError {
                    reason: if reason.is_none() {
                        "conflicting registration locks"
                    } else {
                        "ordinary Abort executed beyond its window"
                    }
                    .into(),
                },
            ))
        } else {
            Ok(Vec::new())
        };
        block.set_execution_outputs(
            vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: 0,
                result: TransactionResult::new(result),
                completions: Vec::new(),
            })],
            0,
            BTreeMap::new(),
            Vec::new(),
            AxtPolicySnapshot::default(),
            BTreeSet::new(),
            &ExecutionOutputLimits {
                max_outputs: 16,
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 32 * 1024 * 1024,
                max_executed_wire_bytes: 32 * 1024 * 1024,
            },
        )?;
        self.proofs.insert(height, self.chain.certify(block));
        if let (Some(finalize), false) = (&finalize, rejected) {
            self.receipt = Some(PrivateSettlementBundleReceiptResponseV1::Finalized(
                finalize.commit_bundle.clone().into_receipt(height),
            ));
        }
        self.carriers.push(IncludedCarrier {
            hash,
            height,
            reason,
            finalize: finalize.is_some(),
            rejected,
            frame_bytes,
        });
        Ok(())
    }

    fn advance_to(&mut self, height: u64) {
        while self.chain.latest().height() < height {
            let block = self
                .chain
                .block_with_submitted_work(self.chain.next_header());
            let proof = self.chain.certify(block);
            self.proofs.insert(proof.height(), proof);
        }
    }

    fn respond(&mut self, request: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        let path = request.url.path();
        if path == "/v1/node/capabilities" {
            return compatible_capabilities_response();
        }
        if path.ends_with("/bundles") {
            let carrier: PrivateSettlementBundleSubmitRequestV1 =
                norito::json::from_slice(&request.body)?;
            self.include(carrier.transaction)?;
            return Err(eyre::eyre!(
                "carrier committed before acknowledgement was lost"
            ));
        }
        if path.ends_with("/receipt") {
            if let Some(receipt) = &self.receipt {
                return json(receipt);
            }
            return json(&PrivateSettlementBundleReceiptResponseV1::Pending {
                bundle_id: path.split('/').rev().nth(1).unwrap().parse()?,
            });
        }
        if path.ends_with("/transactions/status") {
            let hash = request
                .url
                .query_pairs()
                .find(|(k, _)| k == "hash")
                .unwrap()
                .1
                .into_owned();
            self.queries.push(hash.clone());
            let carrier = self
                .carriers
                .iter()
                .find(|entry| entry.hash == hash)
                .expect("original signed identity");
            if self.hide_latest
                && (!carrier.rejected || self.carriers.len() == 1)
                && Some(&hash) == self.carriers.last().map(|entry| &entry.hash)
            {
                return Err(eyre::eyre!("lost status response"));
            }
            let kind = if carrier.rejected {
                "Rejected"
            } else {
                "Applied"
            };
            return json(
                &norito::json!({"hash":hash,"scope":"global","resolved_from":"state","status":{"kind":kind,"block_height":(carrier.height)}}),
            );
        }
        if path.starts_with("/v1/bridge/finality/") {
            let h = path.rsplit('/').next().unwrap().parse::<u64>()?;
            return Ok(http::Response::builder()
                .status(200)
                .header("content-type", "application/x-norito")
                .body(norito::encode_canonical(
                    self.proofs
                        .get(&h)
                        .ok_or_else(|| eyre::eyre!("height is not final yet"))?,
                )?)?);
        }
        self.committees.respond(&request)
    }
}
impl HttpTransport for Transport {
    fn send_blocking(&self, request: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        self.0.lock().unwrap().respond(request)
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move { self.0.lock().unwrap().respond(request) })
    }
}

fn assert_reserved(wallet: &FilePrivateSettlementWallet) {
    let rows = wallet.load().unwrap().0.inputs.reservations;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.completion.is_none()
        && row.pending.is_some()
        && row.round.is_some()
        && !row.input_ids.is_empty()));
}

// An Abort scenario authorizes no settlement: no captured carrier is a Finalize and no
// member was asked for a Commit vote. The shared ledger accepts both for the settling tests.
fn assert_no_settlement(ledger: &Ledger) {
    assert!(
        ledger.carriers.iter().all(|carrier| !carrier.finalize),
        "no Finalize is authorized"
    );
    assert!(
        ledger
            .committees
            .requests
            .iter()
            .all(|(stage, _, _)| *stage != "commit-vote"),
        "no Commit vote is authorized"
    );
}

fn assert_released(wallet: &FilePrivateSettlementWallet) {
    let rows = wallet.load().unwrap().0.inputs.reservations;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| matches!(row.completion, Some(Completion::Aborted(_)))
                && row.pending.is_none()
                && row.input_ids.is_empty())
    );
}

#[tokio::test(flavor = "current_thread")]
async fn native_abort_releases_the_prepared_wallet_through_the_authenticated_ordinary_carrier() {
    native_close_out(Scenario::Registered).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_recover_releases_only_the_new_expired_child_after_rejected_ordinary_abort() {
    native_close_out(Scenario::DelayedOrdinary).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_rejected_register_preserves_reservations_until_verified_expired_abort() {
    native_close_out(Scenario::RejectedRegister).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_restart_after_register_requires_proof_of_external_abort_before_wallet_release() {
    native_close_out(Scenario::ExternalAbort).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Registered,
    DelayedOrdinary,
    RejectedRegister,
    ExternalAbort,
}

async fn native_close_out(scenario: Scenario) {
    use PrivateSettlementAbortReasonV1::{Expired, ParticipantRejected};
    let path = tempfile::tempdir().unwrap();
    let wallet = open_wallet(path.path());
    let mut chain = NativeFinalityFixture::start("native-funded-abort");
    let genesis = chain.verifier();
    let mut builder =
        client_with_base_url(&"http://sponsor.invalid/".parse().unwrap()).to_builder();
    builder.key_pair = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
    builder.account = AccountId::new(builder.key_pair.public_key().clone());
    builder.network_id = chain.network_id();
    builder.chain = chain.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (contexts, request) = funded_context(&client, &wallet);
    let block = chain.block_with_submitted_work(chain.next_header());
    let cut = chain.certify_with_world_root(block, contexts.contexts[0].pool.world.root().unwrap());
    let transport = Arc::new(Transport(Mutex::new(Ledger {
        chain,
        proofs: BTreeMap::from([(2, cut)]),
        carriers: Vec::new(),
        hide_latest: true,
        delay_ordinary_execution: scenario == Scenario::DelayedOrdinary,
        reject_register: scenario == Scenario::RejectedRegister,
        committees: Default::default(),
        queries: Vec::new(),
        receipt: None,
    })));
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let open = || {
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(path.path().join("journal")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(path.path().join("artifacts"), &[47; 32])
                    .unwrap(),
            ),
            crate::cold_context_tests::fixed_source(contexts.clone()),
            Arc::new(open_wallet(path.path())),
            genesis.clone(),
        )
        .unwrap()
    };
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_millis(100);
    options.workflow.poll_interval = Duration::from_millis(10);
    let op = open();
    let prepared = op
        .prepare(&options)
        .await
        .expect("native prover and file wallet prepare both original legs");
    assert_eq!(prepared.materials().len(), 2);
    assert_reserved(&wallet);
    assert!(
        op.run(&options).await.is_err(),
        "Register is committed with its response and locator hidden"
    );
    {
        let mut ledger = transport.0.lock().unwrap();
        assert_eq!(ledger.carriers.len(), 1);
        assert_eq!(ledger.carriers[0].reason, None);
        assert!(
            !ledger.carriers[0].finalize,
            "the first carrier is the Register"
        );
        assert_no_settlement(&ledger);
        ledger.hide_latest = false;
        if scenario == Scenario::DelayedOrdinary {
            ledger.advance_to(EXPIRY - 1);
        } else if scenario == Scenario::RejectedRegister {
            assert!(ledger.carriers[0].rejected);
            ledger.advance_to(EXPIRY);
        }
    }
    let expected = if scenario == Scenario::ExternalAbort {
        drop(op);
        drop(prepared);
        let (height, proof, hash) = {
            let mut ledger = transport.0.lock().unwrap();
            ledger.include_external_abort(&client);
            ledger.queries.clear();
            let height = ledger.chain.latest().height();
            let register_height = ledger.carriers[0].height;
            let Some(PrivateSettlementBundleReceiptResponseV1::Aborted(locator)) =
                &mut ledger.receipt
            else {
                panic!("external Abort receipt is missing");
            };
            locator.finalized_height = register_height;
            let proof = ledger.proofs.remove(&height).unwrap();
            (height, proof, ledger.carriers[1].hash.clone())
        };
        // An untrusted locator can point at a real, successfully executed Register.
        // Its QC must not be accepted as evidence that the wallet can release funds.
        let state = path.path().join("wallet").join(STATE_NAME);
        let reserved = std::fs::read(&state).unwrap();
        assert!(matches!(
            open().recover(&options).await,
            Err(crate::OneCallPrivateSettlementError::Settlement(
                iroha::client::PrivateSettlementError::Binding
            ))
        ));
        assert_reserved(&open_wallet(path.path()));
        assert_eq!(std::fs::read(&state).unwrap(), reserved);
        {
            let mut ledger = transport.0.lock().unwrap();
            let Some(PrivateSettlementBundleReceiptResponseV1::Aborted(locator)) =
                &mut ledger.receipt
            else {
                panic!("external Abort receipt is missing");
            };
            locator.finalized_height = height;
        }
        // A correct locator with a missing proof is still insufficient.
        assert!(matches!(
            open().recover(&options).await,
            Err(crate::OneCallPrivateSettlementError::Settlement(
                iroha::client::PrivateSettlementError::Protocol(_)
            ))
        ));
        assert_reserved(&open_wallet(path.path()));
        assert_eq!(std::fs::read(&state).unwrap(), reserved);
        transport.0.lock().unwrap().proofs.insert(height, proof);
        // The durable prefix reaches Register. Only the missing tip
        // may be fetched after another reopen, and no proof may be fetched on replay.
        options.max_finality_proof_reads = 1;
        let outcome = open().recover(&options).await.unwrap().outcome.unwrap();
        let receipt = outcome.abort_receipt().unwrap();
        assert_eq!(receipt.transaction_hash().to_string(), hash);
        assert_eq!(receipt.receipt().finalized_height, height);
        {
            let mut ledger = transport.0.lock().unwrap();
            assert!(ledger.queries.is_empty());
            ledger.receipt = None;
            ledger.proofs.clear();
        }
        options.max_finality_proof_reads = 0;
        (ParticipantRejected, 2)
    } else if scenario == Scenario::RejectedRegister {
        assert!(op.abort(ParticipantRejected, &options).await.is_err());
        assert!(op.abort(Expired, &options).await.is_err());
        assert_reserved(&wallet);
        {
            let mut ledger = transport.0.lock().unwrap();
            assert_eq!(
                ledger.carriers.len(),
                1,
                "neither missing registration nor h_e authorizes a new carrier"
            );
            ledger.advance_to(EXPIRY + 1);
        }
        let outcome = op.abort(Expired, &options).await.unwrap().outcome;
        assert_eq!(
            outcome.abort_receipt().unwrap().receipt().finalized_height,
            EXPIRY + 2
        );
        (Expired, 2)
    } else if scenario == Scenario::DelayedOrdinary {
        let ordinary = op.abort(ParticipantRejected, &options).await;
        assert!(
            ordinary.is_err(),
            "a finalized rejection is not a terminal wallet outcome"
        );
        assert_reserved(&wallet);
        {
            let mut ledger = transport.0.lock().unwrap();
            assert_eq!(
                (
                    ledger.carriers[1].height,
                    ledger.carriers[1].reason,
                    ledger.carriers[1].rejected
                ),
                (EXPIRY + 1, Some(ParticipantRejected), true)
            );
            ledger.hide_latest = true;
        }
        let expired = op.abort(Expired, &options).await;
        assert!(
            expired.is_err(),
            "success is unobservable while its locator and acknowledgement are missing"
        );
        assert_reserved(&wallet);
        drop(op);
        let expired_hash = {
            let mut ledger = transport.0.lock().unwrap();
            assert_eq!(ledger.carriers.len(), 3);
            assert_eq!(
                (
                    ledger.carriers[2].height,
                    ledger.carriers[2].reason,
                    ledger.carriers[2].rejected
                ),
                (EXPIRY + 2, Some(Expired), false)
            );
            ledger.hide_latest = false;
            ledger.queries.clear();
            ledger.carriers[2].hash.clone()
        };
        let outcome = open().recover(&options).await.unwrap().outcome.unwrap();
        let receipt = outcome.abort_receipt().unwrap();
        assert_eq!(receipt.receipt().reason, Expired);
        assert_eq!(receipt.transaction_hash().to_string(), expired_hash);
        assert!(
            transport.0.lock().unwrap().queries.contains(&expired_hash),
            "receipt RPC stays Pending: only the selected Expired child supplies this identity"
        );
        (Expired, 3)
    } else {
        let outcome = op
            .abort(ParticipantRejected, &options)
            .await
            .unwrap()
            .outcome;
        let receipt = outcome.abort_receipt().unwrap();
        assert_eq!(receipt.receipt().reason, ParticipantRejected);
        assert_eq!(
            receipt.transaction_hash().to_string(),
            transport.0.lock().unwrap().carriers[1].hash
        );
        drop(op);
        (ParticipantRejected, 2)
    };
    assert_released(&open_wallet(path.path()));
    let state = path.path().join("wallet").join(STATE_NAME);
    let bytes = std::fs::read(&state).unwrap();
    let repeated = open().recover(&options).await.unwrap().outcome.unwrap();
    let replayed = repeated.abort_receipt().unwrap();
    assert_eq!(replayed.receipt().reason, expected.0);
    {
        let ledger = transport.0.lock().unwrap();
        assert_eq!(ledger.carriers.len(), expected.1);
        let terminal = ledger.carriers.last().unwrap();
        assert!(!terminal.rejected);
        assert_eq!(terminal.reason, Some(expected.0));
        assert_eq!(replayed.transaction_hash().to_string(), terminal.hash);
        assert_eq!(replayed.receipt().finalized_height, terminal.height);
        assert_no_settlement(&ledger);
    }
    assert_eq!(std::fs::read(&state).unwrap(), bytes);
}
