//! Finite rehearsal of Taira's two keyed State steps on an authenticated disposable replay State.
//!
//! This needs no validator key. Four throwaway keys stand in for the committee, in the discarded
//! overlay only, so each exact compiled change set can be scheduled as its network schedules it,
//! attested and taken through `change_set::activate_due` against real replayed State. A selection
//! the owner's certificate covers schedules through the certified handler. Any other one, public
//! Taira's included, schedules through the enactment of an approved SORA Parliament proposal. Once the
//! keyed profile is selected the complete State is captured twice, as the cutover block captures
//! its execution and published images, and the report names the root, the schema, the time each
//! capture took and what the captures charged to this node's pools. No SignedBlock, vote, QC,
//! finality authorization or publication owner is constructed. It answers whether this State and
//! this node's configuration can take the transition; it does not exercise the certificates' real
//! signatures, the Parliament's votes and endorsements, the live roster or transaction admission.
//!
//! The root covers this node's effective policy cells. Seats whose rehearsals of the same height
//! report different roots would not agree on the cutover block; the per-cell digests name the cell.

use std::{
    num::{NonZeroU64, NonZeroUsize},
    time::Instant,
};

use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    account::AccountId,
    block::BlockHeader,
    governance::types::RuntimeUpgradeProposal,
    isi::{
        InstructionBox, runtime_upgrade::AttestRuntimeSupportV1,
        taira_keyed_state::ScheduleTairaKeyedStateV1,
    },
    parameter::runtime_upgrade_policy::RuntimeUpgradePolicyV1,
    runtime::{
        lifecycle::{
            ChangeSetStatusV1, ChangeSetV1, RuntimeNoticeV1, RuntimeUpgradeActionV1,
            SupportAttestationV1,
        },
        taira_keyed_state::{
            TAIRA_KEYED_STATE_VERSION_V1, TairaKeyedStateCertificateV1, TairaKeyedStatePlanV1,
        },
    },
    sumeragi_finality::keyed_state::StateKeyV1,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use mv::storage::StorageReadOnly as _;
use norito::derive::JsonSerialize;

use crate::{
    runtime::{
        change_set::{
            PublishedDefinitions, activate_due, anonymous, lapse_reason, notice_for,
            record_attestation,
        },
        keyed_state::{KeyedStateRoute, KeyedStateStep, next_approvable_step},
        lifecycle_activation::committed_policy,
    },
    smartcontracts::Execute as _,
    state::{
        State, StateBlock, StateReadOnly, StateTransaction, WorldReadOnly,
        authority_registry::{keyed_commitment::TableShape, original_stream::capture_keyed_image},
    },
};

/// Evidence from one discarded transition, not a block or finality certificate.
#[derive(Debug, JsonSerialize)]
pub struct TairaKeyedStateRehearsalReport {
    /// Fixed diagnostic scope; no consensus execution authorization is implied.
    pub scope: String,
    /// How this network approves the steps: `certificate` or `parliament`.
    pub route: String,
    /// Exact authenticated native parent height.
    pub parent_height: u64,
    /// Selection the first rehearsed step starts from.
    pub predecessor: String,
    /// Kernel of that selection.
    pub predecessor_kernel: String,
    /// Each step the State could take, in order: the kernel adoption and the profile cutover, or
    /// the cutover alone on a State that already selected the adoption.
    pub steps: Vec<TairaKeyedStateStepReport>,
    /// Whether the overlay selected the keyed commitment profile.
    pub keyed_selected: bool,
    /// The two complete captures of the keyed State, when the profile was selected.
    pub capture: Option<TairaKeyedStateCaptureReport>,
    /// Why a capture refused; an allocation deferral here is a cutover block that cannot execute.
    pub capture_error: Option<String>,
    /// Lifecycle policy read back through the lineage of both steps, or why that read refused.
    pub lifecycle_lineage: String,
    /// Cold World commitment before the attempt.
    pub committed_world_before: String,
    /// Cold World commitment after the entire overlay was dropped.
    pub committed_world_after: String,
    /// Always false: this overlay is never published.
    pub state_published: bool,
}

/// One rehearsed step.
#[derive(Debug, JsonSerialize)]
pub struct TairaKeyedStateStepReport {
    /// `kernel_adoption` or `profile_cutover`.
    pub step: String,
    /// Identity of the exact compiled change set at this rehearsal's height.
    pub change_set: String,
    /// Selection the change set produces.
    pub successor: String,
    /// Height whose block start the rehearsal activated it at.
    pub effective_height: u64,
    /// Number of definitions the change set publishes.
    pub published_definitions: u64,
    /// Digest of those definitions, for comparison with what the signing tool drafted.
    pub published_digest: String,
    /// Canonical bytes of the plan, against the certificate bound; absent on the Parliament route,
    /// which has no plan.
    pub plan_bytes: Option<u64>,
    /// Lane policy verdict on this State's own configuration for the signed schedule. The three
    /// verdicts read `not rehearsed` on the Parliament route, where admission follows the
    /// enactment receipt of a real vote.
    pub lane_policy_schedule: String,
    /// Verdict for a validator's attestation before this step's certificate is retained.
    pub lane_policy_attestation_unscheduled: String,
    /// Verdict for the same attestation once the certificate is retained.
    pub lane_policy_attestation_scheduled: String,
    /// Whether the change set activated at its block start with every check in force.
    pub activated: bool,
    /// The recorded change-set status.
    pub status: String,
    /// The rule that made it lapse, when it did.
    pub lapse_reason: Option<String>,
    /// Kernel selected once the change set was applied or lapsed.
    pub resulting_kernel: String,
}

/// The two complete captures of the keyed State and what they charged.
#[derive(Debug, JsonSerialize)]
pub struct TairaKeyedStateCaptureReport {
    /// Digest of the keyed schema the selection resolves to.
    pub schema_digest: String,
    /// Keyed State root of the overlay.
    pub keyed_state_root: String,
    /// Whether the second capture, taken while the first is retained, reproduced that root.
    pub second_capture_matches: bool,
    /// Rows in the keyed State.
    pub rows: u64,
    /// BLAKE3 of each State-level cell's committed bytes, by table identity.
    pub cells: Vec<TairaKeyedStateCellDigest>,
    /// Wall time of the first complete capture, in milliseconds.
    pub first_capture_ms: u64,
    /// Wall time of the second complete capture, in milliseconds.
    pub second_capture_ms: u64,
    /// The execution pool the collector charges.
    pub execution_pool: TairaKeyedStatePoolReport,
    /// The pool the keyed tree's nodes are charged to, when it is another pool.
    pub tree_pool: Option<TairaKeyedStatePoolReport>,
}

/// BLAKE3 of one cell's committed bytes.
#[derive(Debug, JsonSerialize)]
pub struct TairaKeyedStateCellDigest {
    /// Table identity of the cell.
    pub table: String,
    /// BLAKE3 of the bytes the keyed State commits for it.
    pub blake3: String,
}

/// What two complete captures charged to one allocation pool.
#[derive(Debug, Clone, Copy, JsonSerialize)]
pub struct TairaKeyedStatePoolReport {
    /// Configured limit of the pool.
    pub limit_bytes: u64,
    /// Bytes reserved before the first capture.
    pub reserved_before_bytes: u64,
    /// Bytes reserved while both captured images are retained.
    pub reserved_with_both_images_bytes: u64,
    /// High-water mark of the pool before the first capture, replay included.
    pub peak_before_bytes: u64,
    /// High-water mark of the pool after the second capture.
    pub peak_after_bytes: u64,
    /// Peak bytes charged above the pool's level before the captures. Exact when
    /// `peak_set_by_capture`; otherwise an upper bound set by the replay's earlier peak.
    pub peak_charged_bytes: u64,
    /// Whether the captures raised the pool's high-water mark.
    pub peak_set_by_capture: bool,
}

/// One pool's levels before the captures.
struct PoolBefore {
    pool: iroha_allocation::AllocationBudget,
    reserved: usize,
    peak: usize,
}

impl PoolBefore {
    fn of(pool: &iroha_allocation::AllocationBudget) -> Self {
        Self {
            pool: pool.clone(),
            reserved: pool.reserved_bytes(),
            peak: pool.peak_reserved_bytes(),
        }
    }

    /// Read while both captured images are still retained.
    fn report(&self) -> TairaKeyedStatePoolReport {
        let bytes = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        let peak_after = self.pool.peak_reserved_bytes();
        TairaKeyedStatePoolReport {
            limit_bytes: bytes(self.pool.limit_bytes()),
            reserved_before_bytes: bytes(self.reserved),
            reserved_with_both_images_bytes: bytes(self.pool.reserved_bytes()),
            peak_before_bytes: bytes(self.peak),
            peak_after_bytes: bytes(peak_after),
            peak_charged_bytes: bytes(peak_after.saturating_sub(self.reserved)),
            peak_set_by_capture: peak_after > self.peak,
        }
    }
}

fn throwaway_committee() -> [KeyPair; 4] {
    std::array::from_fn(|index| {
        KeyPair::from_seed(vec![0xB0 + index as u8; 32], Algorithm::Ed25519)
    })
}

fn step_name(step: KeyedStateStep) -> &'static str {
    match step {
        KeyedStateStep::KernelAdoption => "kernel_adoption",
        KeyedStateStep::ProfileCutover => "profile_cutover",
    }
}

/// Record `change_set` as this network's SORA Parliament records an approved proposal, under the
/// notice its committed policy requires.
fn enact_proposal(
    operator: &AccountId,
    change_set: &ChangeSetV1,
    tx: &mut StateTransaction<'_, '_>,
) -> Result<(), String> {
    let policy = RuntimeUpgradePolicyV1::from_custom_parameter(
        tx.world
            .parameters()
            .custom()
            .get(RuntimeUpgradePolicyV1::parameter_id())
            .ok_or("the runtime upgrade policy is not committed")?,
    )
    .map_err(|error| error.to_string())?;
    let proposal = RuntimeUpgradeProposal {
        proposal_operator: operator.clone(),
        action: RuntimeUpgradeActionV1::Schedule(change_set.clone()),
        notice: notice_for(&policy, change_set),
        proposed_ms: crate::runtime::change_set::block_ms(tx),
    };
    anonymous::enact(tx, &proposal)
        .map_err(|error| tx.attempt_error_to_instruction_error(error))
        .map_err(|error| format!("enactment refused: {error}"))
}

/// Capture the complete keyed State of the overlay twice, retaining the first image through the
/// second as the cutover block retains its execution image through the published one.
///
/// The cutover block stages its transaction membership before it seals. The overlay carries no
/// signed transaction, so it stages the empty membership of its height.
fn capture(block: &mut StateBlock<'_>) -> Result<TairaKeyedStateCaptureReport, String> {
    let height = usize::try_from(block._curr_block.height().get())
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or("overlay height exceeds host capacity")?;
    block
        .stage_canonical_carrier_membership_from_slice(&mut [], height, None)
        .map_err(|error| format!("membership staging refused: {error:?}"))?;
    let block = &*block;
    let schema = crate::state::keyed_state::schema_for(block.world.runtime_selection())?;
    let execution_pool = PoolBefore::of(&block.state_ref.ivm_execution_budget);
    let tree_budget = block
        .state_ref
        .world
        .sccp_committee_generations
        .allocation_budget();
    let tree_pool =
        (!tree_budget.same_pool(&execution_pool.pool)).then(|| PoolBefore::of(tree_budget));
    let started = Instant::now();
    let first = capture_keyed_image(block, &schema, None).map_err(|error| error.to_string())?;
    let first_capture_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let started = Instant::now();
    let second = capture_keyed_image(block, &schema, None).map_err(|error| error.to_string())?;
    let second_capture_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let cells = schema
        .schema
        .tables()
        .iter()
        .filter(|table| table.shape() == TableShape::Cell)
        .filter_map(|table| {
            let id = table.id();
            (id.starts_with("state.") || id.starts_with("runtime.")).then(|| {
                let key = StateKeyV1 {
                    table: id.into(),
                    key: Vec::new(),
                };
                TairaKeyedStateCellDigest {
                    table: id.into(),
                    blake3: first.get(&key).map_or_else(
                        || "absent".to_owned(),
                        |bytes| blake3::hash(bytes).to_hex().to_string(),
                    ),
                }
            })
        })
        .collect();
    Ok(TairaKeyedStateCaptureReport {
        schema_digest: hex::encode(schema.digest),
        keyed_state_root: hex::encode(first.root()),
        second_capture_matches: first.root() == second.root(),
        rows: first.len(),
        cells,
        first_capture_ms,
        second_capture_ms,
        execution_pool: execution_pool.report(),
        tree_pool: tree_pool.as_ref().map(PoolBefore::report),
    })
}

impl State {
    /// Schedule, attest and activate each keyed State step this replayed State can take, in a
    /// discarded overlay, then capture the complete keyed State twice.
    ///
    /// The caller must first restore and replay authenticated history on this temporary Kura. This
    /// verifies the cold committed World before and after dropping the complete overlay and never
    /// writes history.
    ///
    /// # Errors
    /// Refuses non-temporary stores, missing or mismatched native history, a selection from which
    /// no keyed State step can be approved, or a changed committed State. The
    /// certificate covers only Taira's Time and Ironwood selection and its kernel adoption; the
    /// Parliament route needs a Parliament that can enact proposals. A step that lapses or a
    /// capture that refuses is a result in the report, not an error.
    #[allow(clippy::too_many_lines)]
    pub fn rehearse_taira_keyed_state(&self) -> Result<TairaKeyedStateRehearsalReport, String> {
        if !self.kura.is_temporary_staging() {
            return Err("keyed State rehearsal requires the owned temporary replay store".into());
        }
        let before = self
            .verify_world_state_accumulator()
            .map_err(|error| error.to_string())?;
        let view = self.view();
        let tip = view
            .native_execution_tip()
            .ok_or("authenticated native parent is absent")?;
        let durable = self
            .kura
            .exact_durable_blocks_count()
            .map_err(|error| error.to_string())?;
        if u64::try_from(durable).ok() != Some(tip.height())
            || u64::try_from(view.height()).ok() != Some(tip.height())
            || view.latest_block_hash() != Some(tip.iroha_hash())
        {
            return Err("rehearsal State does not reproduce the exact durable native tip".into());
        }
        let height = tip.height().checked_add(1).ok_or("height overflow")?;
        let network = view.network_id;
        let chain_id = view.chain_id.clone();
        let predecessor = view
            .world()
            .runtime_selection()
            .id()
            .map_err(|error| error.to_string())?;
        let predecessor_kernel = view.world().runtime_selection().kernel.to_string();
        // Refuse a State from which no step can be approved before opening an overlay.
        let (first_route, _, _) = next_approvable_step(
            network,
            view.world().runtime_selection(),
            &PublishedDefinitions(view.world().runtime_definitions()),
            height.saturating_add(1),
            [0x52; 32],
        )?;
        drop(view);

        let keys = throwaway_committee();
        let committee: Vec<_> = keys.iter().map(|key| key.public_key().clone()).collect();
        let time_ms = tip.creation_time_ms().saturating_add(1_000);
        let header = BlockHeader::new(
            NonZeroU64::new(height).ok_or("invalid successor height")?,
            Some(tip.iroha_hash()),
            None,
            time_ms,
            0,
        );
        let verdict = |result: Result<(), String>| match result {
            Ok(()) => "admitted".to_owned(),
            Err(reason) => format!("refused: {reason}"),
        };
        let signed_by_first_key = |instructions: [InstructionBox; 1]| {
            TransactionBuilder::new(
                network,
                AccountId::new(keys[0].public_key().clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions(instructions)
            .sign(keys[0].private_key())
        };
        let authority = AccountId::new(keys[0].public_key().clone());
        let attempted = (|| -> Result<_, String> {
            let (mut block, ()) = self
                .block_with_owned_start_stages(
                    header,
                    |_| Ok::<_, String>(()),
                    |_, captured| Ok(captured),
                )
                .map_err(|error| format!("rehearsal overlay acquisition failed: {error:?}"))?;
            let mut steps = Vec::new();
            let mut effective_height = height;
            // The kernel adoption and the profile cutover, each at the start of the next height.
            for _ in 0..2 {
                effective_height = effective_height.checked_add(1).ok_or("height overflow")?;
                let block_ms = time_ms.saturating_add(1_000 * (effective_height - height));
                let Ok((route, step, change_set)) = next_approvable_step(
                    network,
                    block.world.runtime_selection(),
                    &PublishedDefinitions(block.world.runtime_definitions()),
                    effective_height,
                    [0x52; 32],
                ) else {
                    break;
                };
                let id = change_set.id().map_err(|error| error.to_string())?;
                let support = |key: &KeyPair, valid_until: u64| {
                    SupportAttestationV1 {
                        network,
                        root: change_set.root,
                        change_set: id,
                        predecessor: change_set.predecessor,
                        successor: change_set.successor,
                        tested_checkpoint: tip.height(),
                        valid_from: tip.height(),
                        valid_until,
                        release: [0x56; 32],
                        validator: key.public_key().clone(),
                    }
                    .sign(key.private_key())
                    .map_err(|error| error.to_string())
                };
                let certify = || -> Result<_, String> {
                    let plan = TairaKeyedStatePlanV1 {
                        version: TAIRA_KEYED_STATE_VERSION_V1,
                        chain_id: chain_id.clone(),
                        network_id: network,
                        operation_id: [0x53; 32],
                        change_set: change_set.clone(),
                        notice: RuntimeNoticeV1 {
                            blocks: 1,
                            ms: 0,
                            approval_cushion_ms: 0,
                        },
                        committee: std::array::from_fn(|index| keys[index].public_key().clone()),
                        expires_at_unix_ms: u64::MAX,
                        authorization_digest: [0x57; 32],
                        release_digest: [0x54; 32],
                        source_closure_digest: [0x55; 32],
                    };
                    let plan_bytes = plan.to_bytes().map_err(|error| error.to_string())?;
                    let plan_id = plan.id().map_err(|error| error.to_string())?;
                    let signing = plan.signing_bytes().map_err(|error| error.to_string())?;
                    let signatures = std::array::from_fn(|index| {
                        Signature::new(keys[index].private_key(), &signing)
                    });
                    Ok((
                        TairaKeyedStateCertificateV1 { plan, signatures },
                        plan_id,
                        plan_bytes.len(),
                    ))
                };
                let mut plan_bytes = None;
                let mut lane_policy_schedule = "not rehearsed".to_owned();
                let mut lane_policy_attestation_unscheduled = lane_policy_schedule.clone();
                let mut lane_policy_attestation_scheduled = lane_policy_schedule.clone();
                let now_ms;
                {
                    let mut tx = block
                        .try_transaction()
                        .map_err(|error| format!("transaction admission refused: {error:?}"))?;
                    if route == KeyedStateRoute::Certificate {
                        let (certificate, plan_id, bytes) = certify()?;
                        plan_bytes = Some(u64::try_from(bytes).unwrap_or(u64::MAX));
                        lane_policy_schedule = verdict(crate::tx::lane_policy_verdict(
                            &signed_by_first_key([ScheduleTairaKeyedStateV1 {
                                certificate: certificate.clone(),
                            }
                            .into()]),
                            &tx,
                        ));
                        let first_attestation = signed_by_first_key([AttestRuntimeSupportV1 {
                            attestation: support(&keys[0], effective_height.saturating_add(1))?,
                        }
                        .into()]);
                        lane_policy_attestation_unscheduled =
                            verdict(crate::tx::lane_policy_verdict(&first_attestation, &tx));
                        tx.taira_keyed_state_entrypoint = Some((step, plan_id));
                        (ScheduleTairaKeyedStateV1 { certificate })
                            .execute(&authority, &mut tx)
                            .map_err(|error| format!("schedule refused: {error}"))?;
                        tx.taira_keyed_state_entrypoint = None;
                        lane_policy_attestation_scheduled =
                            verdict(crate::tx::lane_policy_verdict(&first_attestation, &tx));
                    } else {
                        enact_proposal(&authority, &change_set, &mut tx)?;
                    }
                    let mut record = tx
                        .world
                        .runtime_change_sets
                        .get(&id)
                        .cloned()
                        .ok_or("the schedule recorded nothing")?;
                    let window_end = record
                        .support_window_end()
                        .ok_or("the support window overflows")?;
                    for key in &keys {
                        record_attestation(&mut record, support(key, window_end)?);
                    }
                    // The first block time that satisfies the recorded notice.
                    now_ms = block_ms
                        .max(record.proposed_ms.saturating_add(record.notice.ms))
                        .max(
                            record
                                .approved_ms
                                .saturating_add(record.notice.approval_cushion_ms),
                        );
                    tx.world.runtime_change_sets.insert(id, record);
                    tx.apply();
                }
                let reason;
                {
                    let mut tx = block
                        .try_transaction()
                        .map_err(|error| format!("transaction admission refused: {error:?}"))?;
                    reason = lapse_reason(&tx.world, id, effective_height, now_ms, &committee);
                    activate_due(&mut tx.world, effective_height, now_ms, &committee)
                        .map_err(|error| format!("activation stopped the node: {error}"))?;
                    tx.apply();
                }
                let status = block
                    .world
                    .runtime_change_sets()
                    .get(&id)
                    .map(|record| record.status)
                    .ok_or("the scheduled record disappeared")?;
                let activated = matches!(status, ChangeSetStatusV1::Activated(_));
                steps.push(TairaKeyedStateStepReport {
                    step: step_name(step).to_owned(),
                    change_set: id.to_string(),
                    successor: change_set.successor.to_string(),
                    effective_height,
                    published_definitions: u64::try_from(change_set.publish.len())
                        .unwrap_or(u64::MAX),
                    published_digest: crate::runtime::ironwood::published_digest(&change_set)
                        .map_err(|error| error.to_string())?,
                    plan_bytes,
                    lane_policy_schedule,
                    lane_policy_attestation_unscheduled,
                    lane_policy_attestation_scheduled,
                    activated,
                    status: format!("{status:?}"),
                    lapse_reason: if activated {
                        None
                    } else {
                        Some(reason.unwrap_or_else(|| {
                            "activate_due lapsed it for a reason this report does not mirror"
                                .to_owned()
                        }))
                    },
                    resulting_kernel: block.world.runtime_selection().kernel.to_string(),
                });
                if !activated {
                    break;
                }
            }
            let keyed_selected =
                crate::runtime::keyed_state::selected(block.world.runtime_selection());
            let lifecycle_lineage = match committed_policy(&block.world, network, effective_height)
            {
                Ok(policy) => format!(
                    "active={} activation={:?}",
                    policy.active,
                    policy.activation.map(|(id, at)| (id.to_string(), at.get())),
                ),
                Err(error) => format!("refused: {error}"),
            };
            let (captured, capture_error) = if keyed_selected {
                match capture(&mut block) {
                    Ok(report) => (Some(report), None),
                    Err(error) => (None, Some(error)),
                }
            } else {
                (None, None)
            };
            drop(block);
            Ok((
                steps,
                keyed_selected,
                captured,
                capture_error,
                lifecycle_lineage,
            ))
        })();
        let after = self
            .verify_world_state_accumulator()
            .map_err(|error| error.to_string())?;
        if after != before
            || self.view().native_execution_tip() != Some(tip)
            || self
                .kura
                .exact_durable_blocks_count()
                .map_err(|error| error.to_string())?
                != durable
        {
            return Err("discarded transition changed committed State or durable history".into());
        }
        let (steps, keyed_selected, capture, capture_error, lifecycle_lineage) = attempted?;
        Ok(TairaKeyedStateRehearsalReport {
            scope: "keyless_keyed_state_discarded_overlay".into(),
            route: first_route.name().into(),
            parent_height: tip.height(),
            predecessor: predecessor.to_string(),
            predecessor_kernel,
            steps,
            keyed_selected,
            capture,
            capture_error,
            lifecycle_lineage,
            committed_world_before: before.to_string(),
            committed_world_after: after.to_string(),
            state_published: false,
        })
    }
}
