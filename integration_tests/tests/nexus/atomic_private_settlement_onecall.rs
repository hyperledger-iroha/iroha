//! Shared N3 assertions with a prepared baseline and genuine cold SDK continuations.
//! The parent retains original caller inputs and public evidence, never cold proof/witness owners.
//! Context transport uses the fixture's explicit all-ledger reader authority; complete World
//! hash preimages are privileged disclosure, not a G3 selective/complete-State privacy claim.
use super::*;
use iroha::client::{PrivateSettlementRunOptions, VerifiedPrivateSettlementReceipt};
use iroha::workflow::{FileWorkflowStorage, WorkflowId, WorkflowJournalV1, WorkflowStorage};
use iroha_data_model::nexus::{
    PrivateSettlementBundleLegMaterialV1, PrivateSettlementPhaseCertificateV1,
    PrivateSettlementPrepareBarrierV1, PrivateSettlementProofIntentV1,
    PrivateSettlementSidecarAvailabilityV1, private_settlement_reimbursement_terms_commitment_v1,
};
use iroha_fs::PrivateDirectory;
use std::{cell::RefCell, path::PathBuf};

#[path = "atomic_private_settlement_onecall/child.rs"]
mod child;
#[cfg(unix)]
#[path = "atomic_private_settlement_onecall/pool_reuse.rs"]
pub(super) mod pool_reuse;
#[path = "atomic_private_settlement_onecall/wallet.rs"]
mod wallet;

/// A single finite functional-case budget, including proof work and all cold/validator restarts.
/// Individual observation calls retain the existing five-minute bound; continuations never
/// renew this original hour. This is a diagnostic limit, not a production performance claim.
const COLD_CASE_LIMIT: Duration = Duration::from_secs(60 * 60);

/// Public bindings of original proved material before committee availability exists.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::ProvisionalPublic")]
pub(super) struct ProvisionalPublic {
    intent: PrivateSettlementProofIntentV1,
    material_digests: Vec<Hash>,
    proof_lengths: Vec<u64>,
}
impl ProvisionalPublic {
    fn from_materials(materials: &[PrivateSettlementProvisionalLegMaterialV1]) -> Result<Self> {
        ensure!(materials.len() == PARTICIPANT_COUNT);
        let first = materials
            .first()
            .ok_or_else(|| eyre!("missing original material"))?;
        let value = Self {
            intent: first.manifest.proof_intent(),
            material_digests: materials
                .iter()
                .map(PrivateSettlementProvisionalLegMaterialV1::payload_digest)
                .collect::<std::result::Result<Vec<_>, _>>()?,
            proof_lengths: materials
                .iter()
                .map(|material| material.proof.len() as u64)
                .collect(),
        };
        value.validate_intent(&first.manifest.proof_intent())?;
        Ok(value)
    }

    fn validate_intent(&self, intent: &PrivateSettlementProofIntentV1) -> Result<()> {
        ensure!(
            self.intent == *intent,
            "provisional report replaced original payment terms"
        );
        ensure!(
            self.material_digests.len() == PARTICIPANT_COUNT
                && self.proof_lengths == vec![2_527_280; PARTICIPANT_COUNT],
            "provisional report omitted genuine original proof material"
        );
        Ok(())
    }
}

pub(super) fn intent(
    network: iroha_data_model::NetworkId,
    height: u64,
    expiry: u64,
    governed: &[GovernedLeg],
) -> Result<PrivateSettlementProofIntentV1> {
    let fee = bounded_nexus_fee();
    let digest = PrivateSettlementProofIntentV1::fee_intent_digest(&fee)?;
    let first = governed
        .first()
        .ok_or_else(|| eyre!("missing reimbursement leg"))?;
    let reimbursement = private_settlement_reimbursement_terms_commitment_v1(
        network,
        0,
        first.route,
        &ALICE_ID,
        &first.governance.body.asset_definition_id,
        5,
        digest,
        expiry,
        private_settlement_reimbursement_terms_salt_for_terms(
            network,
            height,
            expiry,
            digest,
            &first.governance,
        ),
    )?;
    Ok(PrivateSettlementProofIntentV1::new(
        network,
        height,
        expiry,
        ALICE_ID.clone(),
        None,
        fee,
        reimbursement,
        0,
        governed
            .iter()
            .enumerate()
            .map(|(ordinal, leg)| PrivateSettlementBundleLegMaterialV1 {
                ordinal: ordinal as u8,
                route: leg.route,
                pool_id: leg.governance.body.pool_id,
                asset_binding_commitment: leg.governance.body.asset_binding_commitment,
                audit_policy_digest: leg.policy.policy_digest,
            })
            .collect(),
    )?)
}

/// Public and encrypted-material bindings only, measured inside the original producer process.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::PreparedPublic")]
pub(super) struct PreparedPublic {
    manifest: AtomicPrivateSettlementV1,
    sidecar_digests: Vec<Hash>,
    deltas: Vec<PrivateSettlementDeltaV1>,
    proof_lengths: Vec<u64>,
    size_json: Vec<u8>,
}
/// Digest binding one leg's original prepared sidecar: policy, authority, statement, delta and
/// capsule, canonically encoded together.
pub(super) fn sidecar_digest(
    policy: &PrivateSettlementAuditPolicyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    statement: &PrivateSettlementProofStatementV1,
    delta: &PrivateSettlementDeltaV1,
    capsule: &iroha_data_model::nexus::PrivateSettlementAuditCapsuleV1,
) -> Result<Hash> {
    Ok(Hash::new(norito::encode_canonical(&(
        policy.clone(),
        authority.clone(),
        statement.clone(),
        delta.clone(),
        capsule.clone(),
    ))?))
}
impl PreparedPublic {
    fn from_materials(
        materials: &[PrivateSettlementProvisionalLegMaterialV1],
        certificates: &[PrivateSettlementSidecarAvailabilityV1],
    ) -> Result<Self> {
        ensure!(materials.len() == PARTICIPANT_COUNT && certificates.len() == materials.len());
        let mut manifest = materials[0].manifest.clone();
        let mut sidecar_digests = Vec::new();
        for (index, (material, certificate)) in materials.iter().zip(certificates).enumerate() {
            ensure!(certificate.body == material.availability_body);
            manifest.legs[index].availability_certificate_digest = certificate.digest()?;
            sidecar_digests.push(sidecar_digest(
                &material.audit_policy,
                &material.committee_authority,
                &material.statement,
                &material.delta,
                &material.audit_capsule,
            )?);
        }
        manifest.validate()?;
        Ok(Self {
            size_json: norito::json::to_vec(&prepared_operation::artifact_sizes(
                materials,
                &manifest,
                certificates,
            )?)?,
            manifest,
            sidecar_digests,
            deltas: materials
                .iter()
                .map(|material| material.delta.clone())
                .collect(),
            proof_lengths: materials
                .iter()
                .map(|material| material.proof.len() as u64)
                .collect(),
        })
    }
    fn validate_intent(&self, intent: &PrivateSettlementProofIntentV1) -> Result<()> {
        self.manifest.validate()?;
        ensure!(
            self.manifest.proof_intent() == *intent,
            "prepared report replaced original payment terms"
        );
        ensure!(
            self.sidecar_digests.len() == PARTICIPANT_COUNT
                && self.deltas.len() == PARTICIPANT_COUNT
                && self.proof_lengths == vec![2_527_280; PARTICIPANT_COUNT],
            "incomplete genuine material report"
        );
        Ok(())
    }
}

pub(super) enum N3SdkFlow {
    Prepared {
        flow: prepared_operation::PreparedSdkFlow,
        materials: Vec<PrivateSettlementProvisionalLegMaterialV1>,
    },
    Cold(ColdFlow),
}
impl N3SdkFlow {
    pub(super) fn prepare_only_and_reopen(&self, runtime: &tokio::runtime::Runtime) -> Result<()> {
        let Self::Cold(flow) = self else {
            return Ok(());
        };
        let (prepared, _) = flow.invoke(runtime, child::Mode::PrepareOnly, None)?;
        ensure!(prepared.provisional.is_some() && prepared.prepared.is_none());
        let (cached, _) = flow.invoke_once(runtime, child::Mode::PrepareCached, None)?;
        ensure!(cached.provisional == prepared.provisional && cached.prepared.is_none());
        ensure!(
            flow.public.borrow().is_none(),
            "preparation must not fabricate availability"
        );
        Ok(())
    }

    pub(super) fn require_cached_terminal(
        &self,
        runtime: &tokio::runtime::Runtime,
        sponsor: &Client,
        barrier: &PrivateSettlementPrepareBarrierV1,
        original: &VerifiedPrivateSettlementReceipt,
    ) -> Result<()> {
        let Self::Cold(flow) = self else {
            return Ok(());
        };
        for mode in [child::Mode::FinishCached, child::Mode::RecoverCached] {
            let (_, verified) = flow.invoke_once(runtime, mode, Some((sponsor, barrier)))?;
            ensure!(
                verified
                    .as_ref()
                    .is_some_and(|receipt| receipt.receipt() == original.receipt()),
                "zero-read cached continuation replaced the original verified receipt"
            );
        }
        Ok(())
    }

    pub(super) fn new(
        cold: bool,
        network: &Network,
        sponsor: &Client,
        governed: Vec<GovernedLeg>,
        committees: &[CommitteeEndpoints],
        intent: &PrivateSettlementProofIntentV1,
    ) -> Result<Self> {
        let directory = private_flow_directory(network.env_dir())?;
        let endpoints = committees
            .iter()
            .map(|committee| committee.endpoints.clone())
            .collect::<Vec<_>>();
        if cold {
            return Ok(Self::Cold(ColdFlow::new(
                network,
                sponsor,
                intent.clone(),
                wallet::original_openings(&governed),
                endpoints,
                directory,
            )?));
        }
        let manifest = proof_manifest(
            network.network_id(),
            intent.authority_context_height,
            intent.expiry_height,
            &governed,
        )?;
        ensure!(
            manifest.proof_intent() == *intent,
            "prepared and cold public intent projections differ"
        );
        let jobs: [(GovernedLeg, Hash); 3] = governed
            .into_iter()
            .zip(committees)
            .map(|(leg, committee)| Ok((leg, committee.authority.digest()?)))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| eyre!("exactly three proof jobs required"))?;
        let prepared = collect_three_smoke_phase_jobs_v1(
            SmokeLegJobPhaseV1::Proof,
            jobs,
            |ordinal, (leg, authority)| {
                let timing = SmokeDiagnosticSpanV1::start(
                    SmokeDiagnosticPhaseV1::ClientLegConstruction,
                    Some(ordinal),
                );
                let prepared = prepare_leg(ordinal, leg, &manifest, authority)?;
                timing.complete();
                Ok(prepared)
            },
        )?;
        let materials = provisional_materials(manifest, &prepared, committees)?;
        let flow = prepared_operation::PreparedSdkFlow::new(
            network,
            sponsor,
            &materials,
            endpoints,
            &directory.join("prepared-settlement"),
        )?;
        Ok(Self::Prepared { flow, materials })
    }
    pub(super) fn interrupt_after(
        &self,
        runtime: &tokio::runtime::Runtime,
        step: usize,
    ) -> Result<()> {
        match self {
            Self::Prepared { flow, .. } => flow.interrupt_after(runtime, step),
            Self::Cold(flow) => {
                flow.invoke(runtime, child::Mode::Checkpoint(u8::try_from(step)?), None)?;
                Ok(())
            }
        }
    }
    pub(super) fn await_independent_audit(&self, runtime: &tokio::runtime::Runtime) -> Result<()> {
        match self {
            Self::Prepared { flow, .. } => flow.await_independent_audit(runtime),
            Self::Cold(flow) => {
                flow.invoke(runtime, child::Mode::Unaudited, None)?;
                prepared_operation::check_unaudited_prepare_checkpoint(&flow.journal()?)
            }
        }
    }
    pub(super) fn round<T>(&self, step: usize) -> Result<T>
    where
        T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
    {
        match self {
            Self::Prepared { flow, .. } => flow.round(step),
            Self::Cold(flow) => {
                let journal = flow.journal()?;
                let bytes = journal
                    .steps
                    .get(step)
                    .and_then(|row| row.round.as_ref())
                    .and_then(|round| round.transcript.as_deref())
                    .ok_or_else(|| eyre!("original phase transcript absent"))?;
                Ok(norito::decode_canonical(bytes)?)
            }
        }
    }
    pub(super) fn availability_checkpoint(&self) -> Result<Vec<u8>> {
        match self {
            Self::Prepared { flow, .. } => flow.availability_checkpoint(),
            Self::Cold(flow) => flow.journal()?.steps[0]
                .round
                .as_ref()
                .and_then(|round| round.transcript.clone())
                .ok_or_else(|| eyre!("original availability checkpoint absent")),
        }
    }
    fn public(&self) -> Result<PreparedPublic> {
        match self {
            Self::Prepared { materials, .. } => PreparedPublic::from_materials(
                materials,
                &self.round::<Vec<PrivateSettlementSidecarAvailabilityV1>>(0)?,
            ),
            Self::Cold(flow) => flow
                .public
                .borrow()
                .clone()
                .ok_or_else(|| eyre!("original prepared report absent")),
        }
    }
    pub(super) fn availability_manifest(&self) -> Result<AtomicPrivateSettlementV1> {
        Ok(self.public()?.manifest)
    }
    /// Sidecar digests of the original prepared material, in leg order.
    pub(super) fn original_sidecar_digests(&self) -> Result<Vec<Hash>> {
        Ok(self.public()?.sidecar_digests)
    }
    /// Audit capsule digests of the original prepared material, in leg order.
    ///
    /// Only the warm flow holds the producer's materials; the cold report carries no capsule.
    pub(super) fn original_capsule_digests(&self) -> Result<Vec<Hash>> {
        match self {
            Self::Prepared { materials, .. } => materials
                .iter()
                .map(|material| Ok(material.audit_capsule.digest()?))
                .collect(),
            Self::Cold(_) => Err(eyre!("the cold flow retains no original capsule")),
        }
    }
    pub(super) fn artifact_sizes(&self) -> Result<norito::json::Value> {
        Ok(norito::json::from_slice(&self.public()?.size_json)?)
    }
    pub(super) fn require_original_sidecar(
        &self,
        ordinal: usize,
        policy: &PrivateSettlementAuditPolicyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        statement: &PrivateSettlementProofStatementV1,
        delta: &PrivateSettlementDeltaV1,
        capsule: &iroha_data_model::nexus::PrivateSettlementAuditCapsuleV1,
    ) -> Result<()> {
        let original = self.public()?;
        ensure!(
            original.sidecar_digests.get(ordinal)
                == Some(&sidecar_digest(
                    policy, authority, statement, delta, capsule
                )?),
            "authenticated auditor view replaced original prepared material"
        );
        ensure!(original.deltas.get(ordinal) == Some(delta));
        Ok(())
    }
    pub(super) fn barrier(
        &self,
        manifest: AtomicPrivateSettlementV1,
        committees: &[CommitteeEndpoints],
    ) -> Result<PrivateSettlementPrepareBarrierV1> {
        SdkClient::build_private_settlement_prepare_barrier_v1(
            manifest,
            &committees
                .iter()
                .map(|committee| committee.authority.clone())
                .collect::<Vec<_>>(),
            self.public()?.deltas,
            self.round::<Vec<PrivateSettlementPhaseCertificateV1>>(1)?,
        )
    }
    pub(super) fn finish(
        &self,
        runtime: &tokio::runtime::Runtime,
        sponsor: &Client,
        barrier: &PrivateSettlementPrepareBarrierV1,
    ) -> Result<VerifiedPrivateSettlementReceipt> {
        match self {
            Self::Prepared { flow, .. } => match flow.finish(runtime)?.outcome {
                iroha::client::VerifiedPrivateSettlementOutcome::Settled(receipt) => Ok(receipt),
                iroha::client::VerifiedPrivateSettlementOutcome::Aborted(_) => {
                    Err(eyre!("original payment aborted instead of settling"))
                }
            },
            Self::Cold(flow) => flow.verified(runtime, sponsor, barrier, child::Mode::Finish),
        }
    }
    pub(super) fn recover(
        &self,
        runtime: &tokio::runtime::Runtime,
        sponsor: &Client,
        barrier: &PrivateSettlementPrepareBarrierV1,
    ) -> Result<VerifiedPrivateSettlementReceipt> {
        match self {
            Self::Prepared { flow, .. } => flow.recover(runtime),
            Self::Cold(flow) => flow.verified(runtime, sponsor, barrier, child::Mode::ReadOnly),
        }
    }
    pub(super) fn require_original_deadline(&self) -> Result<()> {
        if let Self::Cold(flow) = self {
            require_cold_deadline(flow.deadline)?;
        }
        Ok(())
    }
    #[cfg(unix)]
    pub(super) fn write_evidence(
        &self,
        root: &std::path::Path,
    ) -> Result<Vec<SmokeEvidenceFileV1>> {
        self.require_original_deadline()?;
        let Self::Cold(flow) = self else {
            return Err(eyre!("cold custody evidence requires cold operation"));
        };
        let children = flow.children.borrow();
        ensure!(
            children.len() == 33,
            "cold campaign requires twelve boundary children, sixteen post-restart recoveries, three preparation children and two cached terminal children"
        );
        let mut files = Vec::new();
        let mut records = Vec::new();
        for (index, (record, report, stdout, stderr)) in children.iter().enumerate() {
            files.push(write_smoke_evidence_bytes(
                root,
                &format!("sdk-child-{index:02}.norito"),
                report,
                ".norito",
                child::CHILD_REPORT_MAX,
            )?);
            files.push(write_smoke_evidence_bytes(
                root,
                &format!("sdk-child-{index:02}-stdout.log"),
                stdout,
                ".log",
                child::CHILD_LOG_MAX,
            )?);
            files.push(write_smoke_evidence_bytes(
                root,
                &format!("sdk-child-{index:02}-stderr.log"),
                stderr,
                ".log",
                child::CHILD_LOG_MAX,
            )?);
            records.push(record.clone());
        }
        let originals = flow.original_artifacts.borrow();
        let originals = originals
            .as_ref()
            .ok_or_else(|| eyre!("original encrypted artifact inventory absent"))?
            .iter()
            .map(|(name, hash)| norito::json!({"name": name, "hash": (hash.to_string())}))
            .collect::<Vec<_>>();
        let evidence = norito::json!({"version": 1, "operation": "one_call_cold_process",
            "child_test": (child::test_filter()?), "children": records, "encrypted_originals": originals,
            "original_case_limit_ms": (COLD_CASE_LIMIT.as_millis() as u64),
            "original_deadline_unix_ms": (flow.input.deadline_unix_ms),
            "child_report_bound_bytes": (child::CHILD_REPORT_MAX), "child_log_bound_bytes": (child::CHILD_LOG_MAX),
            "read_only_before_every_continuation": true,
            "wallet_owner": "FilePrivateSettlementWallet", "wallet_index_bound_bytes": (wallet::MAX_WALLET_INDEX_BYTES),
            "wallet_physical_bound_bytes": (2 * (wallet::MAX_WALLET_INDEX_BYTES + 28))});
        files.push(write_smoke_evidence(
            root,
            "sdk-process-custody.json",
            &evidence,
        )?);
        self.require_original_deadline()?;
        Ok(files)
    }
}

// No wallet frame is decoded by the producer. The actual concrete owner authenticates it;
// this state pins exact ciphertext across every nonsuccess restart and permits one terminal
// replacement only after this parent's independent original-receipt verification succeeds.
#[derive(Default)]
enum WalletContinuity {
    #[default]
    Empty,
    Pending(child::WalletSnapshot),
    Consumed(child::WalletSnapshot),
}
impl WalletContinuity {
    fn before(&self, snapshot: &child::WalletSnapshot) -> Result<()> {
        let matches = match self {
            Self::Empty => snapshot == &child::WalletSnapshot::default(),
            Self::Pending(value) | Self::Consumed(value) => snapshot == value,
        };
        ensure!(
            matches,
            "original software wallet envelope changed between children"
        );
        Ok(())
    }
    fn observe(
        &mut self,
        before: &child::WalletSnapshot,
        after: &child::WalletSnapshot,
        stages: u64,
        verified_success: bool,
    ) -> Result<bool> {
        self.before(before)?;
        let next = match self {
            Self::Empty if after == before => {
                ensure!(stages == 0 && !verified_success);
                return Ok(false);
            }
            Self::Empty => {
                ensure!(
                    stages == PARTICIPANT_COUNT as u64
                        && !verified_success
                        && after.lock
                        && after.envelope.is_some(),
                    "only original explicit preparation can stage software wallet inputs"
                );
                Self::Pending(after.clone())
            }
            Self::Pending(_) if !verified_success => {
                ensure!(
                    stages == 0 && before == after,
                    "pending wallet changed without verified settlement"
                );
                return Ok(false);
            }
            Self::Pending(_) => {
                let (before_length, before_hash) = before
                    .envelope
                    .ok_or_else(|| eyre!("original pending wallet absent"))?;
                let (after_length, after_hash) = after
                    .envelope
                    .ok_or_else(|| eyre!("consumed wallet markers absent"))?;
                ensure!(
                    stages == 0
                        && before.lock
                        && after.lock
                        && after_length < before_length
                        && after_hash != before_hash,
                    "verified cleanup must replace only live ciphertext with smaller durable input exclusions"
                );
                Self::Consumed(after.clone())
            }
            Self::Consumed(_) => {
                ensure!(
                    stages == 0 && verified_success && before == after,
                    "consumed wallet changed or lost independently verified success"
                );
                return Ok(false);
            }
        };
        let transition = matches!(next, Self::Consumed(_));
        *self = next;
        Ok(transition)
    }
}

pub(super) struct ColdFlow {
    input: child::ChildInput,
    deadline: Instant,
    sequence: RefCell<u64>,
    pids: RefCell<Vec<u32>>,
    children: RefCell<Vec<(norito::json::Value, Vec<u8>, Vec<u8>, Vec<u8>)>>,
    public: RefCell<Option<PreparedPublic>>,
    provisional: RefCell<Option<ProvisionalPublic>>,
    original_artifacts: RefCell<Option<Vec<(String, Hash)>>>,
    preparation_id: RefCell<Option<[u8; 32]>>,
    settlement_id: RefCell<Option<[u8; 32]>>,
    wallet: RefCell<WalletContinuity>,
}
impl ColdFlow {
    fn new(
        network: &Network,
        sponsor: &Client,
        intent: PrivateSettlementProofIntentV1,
        original_openings: Vec<wallet::OriginalOpening>,
        endpoints: Vec<Vec<Url>>,
        directory: PathBuf,
    ) -> Result<Self> {
        let deadline = Instant::now()
            .checked_add(COLD_CASE_LIMIT)
            .ok_or_else(|| eyre!("cold case clock overflow"))?;
        let deadline_unix_ms = child::unix_ms()?
            .checked_add(u64::try_from(COLD_CASE_LIMIT.as_millis())?)
            .ok_or_else(|| eyre!("cold deadline overflow"))?;
        let original_genesis = network.genesis().0.encode_wire()?;
        // Capture these from the original Network owner before serializing untrusted child transport.
        let pins = child::Pins::from_network(network, &original_genesis)?;
        let key = zeroize::Zeroizing::new(rand::random::<[u8; 32]>());
        ensure!(key.iter().any(|b| *b != 0));
        let custody = PrivateDirectory::open_or_create(&directory)?;
        for name in ["journals", "software-wallet", "encrypted-artifacts"] {
            custody.create_child(name)?;
        }
        let input = child::ChildInput {
            intent,
            original_openings,
            original_genesis,
            pins,
            endpoint: sponsor.client().endpoint().to_string(),
            endpoints: endpoints
                .iter()
                .map(|row| row.iter().map(ToString::to_string).collect())
                .collect(),
            account_chain_discriminant: sponsor.client().account_chain_discriminant(),
            custody_path: directory
                .to_str()
                .ok_or_else(|| eyre!("non-UTF8 custody path"))?
                .to_owned(),
            invocation: [0; 32],
            mode: child::Mode::ReadOnly,
            sequence: 0,
            deadline_unix_ms,
            schema: iroha_core::state::State::native_world_schema_hash_v1()
                .map_err(|e| eyre!(e))?,
            minimum_context_time_ms: network
                .genesis()
                .0
                .header()
                .creation_time()
                .as_millis()
                .try_into()?,
            artifact_key: *key,
        };
        child::verifier(&input)?;
        Ok(Self {
            input,
            deadline,
            sequence: RefCell::new(0),
            pids: RefCell::new(Vec::new()),
            children: RefCell::new(Vec::new()),
            public: RefCell::new(None),
            provisional: RefCell::new(None),
            original_artifacts: RefCell::new(None),
            preparation_id: RefCell::new(None),
            settlement_id: RefCell::new(None),
            wallet: RefCell::new(WalletContinuity::default()),
        })
    }
    fn journal(&self) -> Result<WorkflowJournalV1> {
        let id = self
            .settlement_id
            .borrow()
            .ok_or_else(|| eyre!("original settlement identity absent"))?;
        let storage = FileWorkflowStorage::open_or_create(
            PathBuf::from(&self.input.custody_path).join("journals"),
        )?;
        let bytes = storage
            .load(&WorkflowId::from_bytes(id))?
            .ok_or_else(|| eyre!("original settlement journal absent"))?;
        Ok(WorkflowJournalV1::decode_record(&bytes)?)
    }
    fn invoke(
        &self,
        runtime: &tokio::runtime::Runtime,
        mode: child::Mode,
        audit: Option<(&Client, &PrivateSettlementPrepareBarrierV1)>,
    ) -> Result<(child::ChildReport, Option<VerifiedPrivateSettlementReceipt>)> {
        if mode != child::Mode::ReadOnly {
            let (read, _) = self.invoke_once(runtime, child::Mode::ReadOnly, audit)?;
            ensure!(
                read.openings == 0
                    && read.stages == 0
                    && read.preflights == 0
                    && read.reservations == 0
            );
        }
        self.invoke_once(runtime, mode, audit)
    }
    fn invoke_once(
        &self,
        runtime: &tokio::runtime::Runtime,
        mode: child::Mode,
        audit: Option<(&Client, &PrivateSettlementPrepareBarrierV1)>,
    ) -> Result<(child::ChildReport, Option<VerifiedPrivateSettlementReceipt>)> {
        ensure!(
            Instant::now() < self.deadline,
            "original cold case deadline elapsed"
        );
        let mut input = self.input.clone();
        input.mode = mode;
        input.invocation = rand::random();
        input.sequence = *self.sequence.borrow();
        *self.sequence.borrow_mut() = input
            .sequence
            .checked_add(1)
            .ok_or_else(|| eyre!("child sequence overflow"))?;
        let root = PrivateDirectory::open_or_create(&input.custody_path)?;
        let before = child::custody_snapshot(&root)?;
        self.wallet.borrow().before(&before.wallet)?;
        let completed = child::spawn(runtime, &input, self.deadline)?;
        let report = completed.report;
        if self.provisional.borrow().is_some() || mode == child::Mode::ReadOnly {
            ensure!(
                report.openings == 0
                    && report.stages == 0
                    && report.preflights == 0
                    && report.reservations == 0,
                "cold original recovery reopened wallet material or reserved again"
            );
        } else {
            ensure!(
                mode == child::Mode::PrepareOnly
                    && report.stages == PARTICIPANT_COUNT as u64
                    && report.openings == PARTICIPANT_COUNT as u64
                    && report.preflights == PARTICIPANT_COUNT as u64
                    && report.reservations == PARTICIPANT_COUNT as u64,
                "initial genuine proof preparation did not use exactly the original three wallet notes"
            );
        }
        ensure!(
            !self.pids.borrow().contains(&report.pid),
            "cold SDK reused a prior process PID"
        );
        self.pids.borrow_mut().push(report.pid);
        for (slot, observed) in [
            (&self.preparation_id, Some(report.preparation_id)),
            (&self.settlement_id, report.settlement_id),
        ] {
            let mut retained = slot.borrow_mut();
            if let Some(original) = *retained {
                ensure!(
                    observed == Some(original),
                    "cold original operation identity changed"
                );
            } else if observed.is_some() {
                *retained = observed;
            }
        }
        let after = child::custody_snapshot(&root)?;
        if mode.requires_unchanged_effects() {
            ensure!(
                before.effects == after.effects,
                "read-only recovery changed wallet/artifact originals or journal effect identities"
            );
            ensure!(
                report.openings == 0
                    && report.stages == 0
                    && report.preflights == 0
                    && report.reservations == 0
            );
        }
        let verified = if report.receipt.is_some() {
            let (sponsor, barrier) = audit.ok_or_else(|| {
                eyre!("successful child requires parent's original independent receipt audit")
            })?;
            Some(self.verify_report(runtime, sponsor, barrier, &report)?)
        } else {
            None
        };
        // No changed ciphertext becomes a trusted terminal snapshot before native finality,
        // exact original execution and receipt terms have independently passed in this parent.
        let wallet_transition = self.wallet.borrow_mut().observe(
            &before.wallet,
            &after.wallet,
            report.stages,
            verified.is_some(),
        )?;
        if let Some(provisional) = &report.provisional {
            provisional.validate_intent(&self.input.intent)?;
            let mut original = self.provisional.borrow_mut();
            if let Some(original) = &*original {
                ensure!(
                    original == provisional,
                    "cold resume replaced original proved material"
                );
            } else {
                *original = Some(provisional.clone());
            }
            let artifacts = child::artifact_snapshot(&root)?;
            let mut original = self.original_artifacts.borrow_mut();
            if let Some(original) = &*original {
                ensure!(
                    *original == artifacts,
                    "cold resume replaced encrypted originals"
                );
            } else {
                *original = Some(artifacts);
            }
        } else {
            ensure!(
                self.provisional.borrow().is_none(),
                "cold resume lost original proved material"
            );
        }
        if let Some(prepared) = &report.prepared {
            prepared.validate_intent(&self.input.intent)?;
            let mut original = self.public.borrow_mut();
            if let Some(original) = &*original {
                ensure!(
                    original == prepared,
                    "cold resume replaced original material report"
                );
            } else {
                *original = Some(prepared.clone());
            }
        }
        let record = norito::json!({"sequence": (input.sequence), "mode": (mode.label()), "pid": (report.pid),
            "input_binding": (input.binding()?.to_string()), "report_sha256": (sha256_hex(&completed.report_bytes)),
            "report_bytes": (completed.report_bytes.len() as u64), "stdout_sha256": (sha256_hex(&completed.stdout)),
            "stderr_sha256": (sha256_hex(&completed.stderr)), "preparation_id": (hex::encode(report.preparation_id)),
            "settlement_id": (report.settlement_id.map(hex::encode)), "openings": (report.openings), "reservations": (report.reservations),
            "reconciliations": (report.reconciliations), "stages": (report.stages),
            "wallet_consumption_transition": wallet_transition,
            "read_only_effects_unchanged": (mode.requires_unchanged_effects()),
            "finality_read_allowance": (mode.finality_read_allowance()),
            "original_artifacts_unchanged": (report.provisional.is_some())});
        self.children.borrow_mut().push((
            record,
            completed.report_bytes,
            completed.stdout,
            completed.stderr,
        ));
        Ok((report, verified))
    }
    fn verified(
        &self,
        runtime: &tokio::runtime::Runtime,
        sponsor: &Client,
        barrier: &PrivateSettlementPrepareBarrierV1,
        mode: child::Mode,
    ) -> Result<VerifiedPrivateSettlementReceipt> {
        let (_, verified) = self.invoke(runtime, mode, Some((sponsor, barrier)))?;
        verified.ok_or_else(|| eyre!("child omitted independently verified original receipt"))
    }
    fn verify_report(
        &self,
        runtime: &tokio::runtime::Runtime,
        sponsor: &Client,
        barrier: &PrivateSettlementPrepareBarrierV1,
        report: &child::ChildReport,
    ) -> Result<VerifiedPrivateSettlementReceipt> {
        let receipt = report
            .receipt
            .as_ref()
            .ok_or_else(|| eyre!("child omitted original verified receipt"))?;
        let evidence = report
            .evidence
            .as_ref()
            .ok_or_else(|| eyre!("child omitted original successful execution evidence"))?
            .clone();
        let mut verifier = child::verifier(&self.input)?;
        // This independent fixture audit retains its original finite 64-read bound.
        // SDK pending-prefix recovery can span calls; this audit never renews its budget.
        ensure!(
            (2..=u64::from(PrivateSettlementRunOptions::default().max_finality_proof_reads))
                .contains(&receipt.finalized_height)
        );
        let verified = runtime.block_on(async {
            let mut block = None;
            for height in 1..=receipt.finalized_height {
                let proof = tokio::time::timeout_at(
                    tokio::time::Instant::from_std(self.deadline),
                    sponsor.client().get_sumeragi_finality_proof_async(
                        std::num::NonZeroU64::new(height).unwrap(),
                        iroha_data_model::block::consensus::SumeragiRootScope::Global,
                    ),
                )
                .await??;
                ensure!(proof.height() == height);
                block = Some(verifier.verify(&proof)?);
            }
            VerifiedPrivateSettlementReceipt::verify_recovered(
                &block.ok_or_else(|| eyre!("final block absent"))?,
                barrier,
                evidence,
            )
            .map_err(eyre::Report::new)
        })?;
        ensure!(
            verified.receipt() == receipt,
            "reported receipt differs from independently verified successful execution"
        );
        Ok(verified)
    }
}

/// Creates the flow's custody directory under `parent` and opens it as a [`PrivateDirectory`].
///
/// The directory is owner-only (0700) from its creation, whatever the caller's umask:
/// `tempfile::tempdir_in` alone creates `0777 & !umask`, which `PrivateDirectory` refuses under
/// the common umask 022. The cold children reopen it with `PrivateDirectory::open_exact`.
fn private_flow_directory(parent: &std::path::Path) -> Result<PathBuf> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::PermissionsExt as _;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?
    };
    #[cfg(not(unix))]
    let created = tempfile::tempdir_in(parent)?;
    let directory = created.keep();
    PrivateDirectory::open_or_create(&directory)?;
    Ok(directory)
}

fn require_cold_deadline(deadline: Instant) -> Result<()> {
    ensure!(
        Instant::now() < deadline,
        "original cold case deadline elapsed before successful result publication"
    );
    Ok(())
}

#[test]
fn cold_final_evidence_cannot_renew_or_outlive_original_deadline() {
    assert!(require_cold_deadline(Instant::now() + Duration::from_secs(60)).is_ok());
    assert!(require_cold_deadline(Instant::now()).is_err());
    assert!(
        require_cold_deadline(
            Instant::now()
                .checked_sub(Duration::from_secs(1))
                .expect("the monotonic clock is at least one second old")
        )
        .is_err()
    );
}

#[test]
fn cold_wallet_continuity_allows_only_one_success_gated_envelope_transition() {
    // These hashes test the producer's continuity gate only; no synthetic flag supplies
    // protocol authority. The live caller passes true only after verify_report succeeds.
    let empty = child::WalletSnapshot::default();
    let pending = child::WalletSnapshot {
        envelope: Some((100, Hash::new(b"pending"))),
        lock: true,
    };
    let consumed = child::WalletSnapshot {
        envelope: Some((60, Hash::new(b"consumed"))),
        lock: true,
    };
    let mut state = WalletContinuity::default();
    assert!(state.before(&pending).is_err());
    assert!(!state.observe(&empty, &empty, 0, false).unwrap());
    assert!(state.observe(&empty, &pending, 0, false).is_err());
    assert!(
        !state
            .observe(&empty, &pending, PARTICIPANT_COUNT as u64, false)
            .unwrap()
    );
    assert!(state.before(&consumed).is_err());
    assert!(state.observe(&pending, &consumed, 0, false).is_err());
    assert!(state.observe(&pending, &pending, 0, true).is_err());
    assert!(!state.observe(&pending, &pending, 0, false).unwrap());
    let growing = child::WalletSnapshot {
        envelope: Some((101, Hash::new(b"replaced"))),
        lock: true,
    };
    assert!(state.observe(&pending, &growing, 0, true).is_err());
    assert!(state.observe(&pending, &consumed, 1, true).is_err());
    assert!(state.observe(&pending, &consumed, 0, true).unwrap());
    assert!(!state.observe(&consumed, &consumed, 0, true).unwrap());
    assert!(state.observe(&consumed, &pending, 0, true).is_err());
    assert!(state.observe(&consumed, &consumed, 0, false).is_err());
}

/// Set only in the re-executed child of `private_flow_directory_is_owner_only_under_umask_022`;
/// it names the parent directory the child creates the flow directory in.
#[cfg(unix)]
const PRIVATE_FLOW_DIRECTORY_CHILD_ENV: &str = "IROHA_TEST_ONECALL_PRIVATE_FLOW_DIRECTORY_PARENT";

#[cfg(unix)]
#[test]
fn private_flow_directory_is_owner_only_under_umask_022() -> Result<()> {
    if let Some(parent) = std::env::var_os(PRIVATE_FLOW_DIRECTORY_CHILD_ENV) {
        return private_flow_directory_child(std::path::Path::new(&parent));
    }
    // The umask is process-wide and libtest runs tests on shared threads, so this process never
    // changes it: a fresh child of this test binary sets umask 022 itself and runs only this test.
    let parent = tempfile::tempdir()?;
    let parent_path = std::fs::canonicalize(parent.path())?;
    let (_, module) = module_path!()
        .split_once("::")
        .ok_or_else(|| eyre!("one-call module not nested in test crate"))?;
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "umask 022; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe()?)
        .arg(format!(
            "{module}::private_flow_directory_is_owner_only_under_umask_022"
        ))
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .env(PRIVATE_FLOW_DIRECTORY_CHILD_ENV, &parent_path)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    ensure!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "umask-022 child did not create an owner-only flow directory: {}\nstdout:\n{stdout}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// The umask-022 child: it checks the umask is in effect, then that the flow directory is 0700
/// and opens exactly as a [`PrivateDirectory`], as the cold children open it.
#[cfg(unix)]
fn private_flow_directory_child(parent: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let probe = parent.join("umask-probe");
    std::fs::create_dir(&probe)?;
    ensure!(
        std::fs::symlink_metadata(&probe)?.permissions().mode() & 0o7777 == 0o755,
        "the child does not run under umask 022"
    );
    let directory = private_flow_directory(parent)?;
    ensure!(
        std::fs::symlink_metadata(&directory)?.permissions().mode() & 0o7777 == 0o700,
        "the flow directory is not owner-only 0700"
    );
    PrivateDirectory::open_exact(&directory)?;
    Ok(())
}
