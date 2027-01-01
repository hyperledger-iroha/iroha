//! A genuine two-pool Prepare expires while a separate public payment executes.
//! The dedicated test daemon observes local locks. No route fault is installed.
#[path = "atomic_private_settlement_notification.rs"]
mod delivery;

use super::*;
use iroha_data_model::{
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
    },
    nexus::FeeDebitSource,
    prelude::{FindAssetDefinitionById, Identifiable},
};

// The sponsor already has ledger query permission. The singular settlement
// receipt query also traverses the restricted participant route.
// Keep that additional read grant local to the two-pool expiry audit.
fn expiry_genesis(shape: TopologyShape) -> Result<Vec<Vec<InstructionBox>>> {
    ensure!(
        shape.participant_visibility_profile()
            == [LaneVisibility::Public, LaneVisibility::Restricted],
        "expected the expiry fixture's one public and one restricted participant"
    );
    Ok(vec![vec![
        Register::account(Account::new(recipient()?)).into(),
        Grant::account_permission(
            iroha_executor_data_model::permission::query::CanReadRestrictedDataspace {
                dataspace: DataSpaceId::new(2),
            },
            ALICE_ID.clone(),
        )
        .into(),
    ]])
}

#[test]
fn expiry_audit_grants_only_the_restricted_route_to_the_existing_sponsor() -> Result<()> {
    use iroha_data_model::isi::RegisterBox;
    use iroha_executor_data_model::permission::query::CanReadRestrictedDataspace;

    iroha_test_network::init_instruction_registry();
    let genesis = expiry_genesis(TopologyShape::new(2))?;
    let [transaction] = genesis.as_slice() else {
        return Err(eyre!("unexpected extra genesis transactions"));
    };
    let [new_account, read_route] = transaction.as_slice() else {
        return Err(eyre!("expected recipient registration and one route grant"));
    };
    let payee = recipient()?;
    assert_ne!(payee, ALICE_ID.clone());
    assert!(matches!(
        new_account.as_any().downcast_ref::<RegisterBox>(),
        Some(RegisterBox::Account(registration)) if registration.object.id == payee
    ));
    let expected = Permission::from(CanReadRestrictedDataspace {
        dataspace: DataSpaceId::new(2),
    });
    assert!(matches!(
        read_route.as_any().downcast_ref::<GrantBox>(),
        Some(GrantBox::Permission(grant)) if grant.destination == ALICE_ID.clone() && grant.object == expected
    ));
    assert!(expiry_genesis(TopologyShape::new(3)).is_err());
    Ok(())
}

fn recipient_key() -> Result<KeyPair> {
    Ok(KeyPair::try_from_seed(vec![0xE7; 32], Algorithm::Ed25519)?)
}

fn recipient() -> Result<AccountId> {
    Ok(AccountId::new(recipient_key()?.public_key().clone()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeliveryPlan {
    Acknowledge,
    RestartAtDeadline,
    ObserveRegistration,
    InterruptReleaseCursor,
}

impl DeliveryPlan {
    fn restart(self, height: u64, deadline: u64) -> bool {
        matches!(
            self,
            Self::RestartAtDeadline | Self::ObserveRegistration | Self::InterruptReleaseCursor
        ) && height == deadline
    }

    fn interrupt(self, height: u64, deadline: u64) -> bool {
        self == Self::InterruptReleaseCursor && deadline.checked_add(1) == Some(height)
    }

    fn completed(self, observed: Option<u64>, deadline: u64) -> bool {
        match self {
            Self::Acknowledge => observed.is_none(),
            Self::RestartAtDeadline | Self::ObserveRegistration | Self::InterruptReleaseCursor => {
                observed == Some(deadline)
            }
        }
    }
}

fn run_expiry(name: &'static str, plan: DeliveryPlan) -> Result<()> {
    run_pool_case_with(
        |shape| delivery::configure(n3_smoke_builder_with_genesis(shape, expiry_genesis(shape)?)),
        name,
        move |case, routes, listener| {
            settle_after_restart(case, routes, Completion::Expire(listener, plan))
        },
    )
}

#[test]
#[ignore = "starts twelve validators, proves two funded legs and restarts a Prepare signer"]
fn registered_funded_spend_expires_with_a_public_payment_after_restart() -> Result<()> {
    run_expiry(
        "registered_funded_spend_expires_with_a_public_payment_after_restart",
        DeliveryPlan::Acknowledge,
    )
}

#[test]
#[ignore = "starts twelve validators and reopens the same Prepare signer with a pending notification and after expiry"]
fn registered_expiry_retries_the_pending_deadline_payment_after_owner_restart() -> Result<()> {
    run_expiry(
        "registered_expiry_retries_the_pending_deadline_payment_after_owner_restart",
        DeliveryPlan::RestartAtDeadline,
    )
}

#[test]
#[ignore = "starts twelve validators and observes private registration and public retry on one signer"]
fn private_registration_stays_silent_before_public_payment_retry_on_same_daemon() -> Result<()> {
    run_expiry(
        "private_registration_stays_silent_before_public_payment_retry_on_same_daemon",
        DeliveryPlan::ObserveRegistration,
    )
}

#[test]
#[ignore = "starts twelve validators and interrupts the expiry payment cursor after job persistence"]
fn registered_expiry_recovers_unpublished_payment_after_cursor_failure() -> Result<()> {
    run_expiry(
        "registered_expiry_recovers_unpublished_payment_after_cursor_failure",
        DeliveryPlan::InterruptReleaseCursor,
    )
}

#[test]
fn only_the_cursor_fault_case_interrupts_the_first_release_height() {
    let plan = DeliveryPlan::InterruptReleaseCursor;
    assert!(!plan.interrupt(0, u64::MAX));
    assert!(!plan.completed(None, 3));
    for height in [2, 3, 4, 5] {
        assert!(!DeliveryPlan::Acknowledge.interrupt(height, 3));
        assert!(!DeliveryPlan::RestartAtDeadline.interrupt(height, 3));
        assert!(!DeliveryPlan::ObserveRegistration.interrupt(height, 3));
        assert_eq!(
            DeliveryPlan::ObserveRegistration.restart(height, 3),
            height == 3
        );
        assert_eq!(
            DeliveryPlan::ObserveRegistration.completed(Some(height), 3),
            height == 3
        );
        assert_eq!(plan.restart(height, 3), height == 3);
        assert_eq!(plan.completed(Some(height), 3), height == 3);
        assert_eq!(plan.interrupt(height, 3), height == 4);
    }
}

/// The public principal and fee both use the fixture's funded global XOR.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Funds {
    payer: Quantity,
    recipient: Quantity,
    supply: Quantity,
}

impl Funds {
    // No other transactions run during the audit. Pin both sides of the
    // point reads to the exact activation, registration or payment height.
    fn at_height(
        expected: u64,
        mut height: impl FnMut() -> Result<u64>,
        read: impl FnOnce() -> Result<Self>,
    ) -> Result<Self> {
        ensure!(height()? == expected, "wrong initial public funds height");
        let funds = read()?;
        ensure!(height()? == expected, "public funds height changed");
        Ok(funds)
    }

    fn read(client: &Client, height: u64) -> Result<Self> {
        let asset = nexus_fee_asset_definition_id();
        let ids = [
            AssetId::new(asset.clone(), ALICE_ID.clone()),
            AssetId::new(asset.clone(), recipient()?),
        ];
        let client = client
            .client()
            .with_request_deadline(Instant::now() + FINALITY_TIMEOUT);
        Self::at_height(
            height,
            || Ok(client.get_privacy_capabilities()?.committed_height),
            || {
                let payer = read_control_holding(&client, &ids[0])?;
                let recipient = read_control_holding(&client, &ids[1])?;
                let definition =
                    client.query_single(FindAssetDefinitionById::new(asset.clone()))?;
                ensure!(definition.id() == &asset, "different supply asset");
                Ok(Self {
                    payer,
                    recipient,
                    supply: definition.total_quantity().clone(),
                })
            },
        )
    }

    fn charged(&self, principal: u32) -> Result<Self> {
        let amount = Quantity::from(principal);
        let burn: Quantity = NEXUS_FEE_PER_PRIVATE_SETTLEMENT_CARRIER.parse()?;
        Ok(Self {
            payer: self.payer.checked_sub(&amount)?.checked_sub(&burn)?,
            recipient: self.recipient.checked_add(&amount)?,
            supply: self.supply.checked_sub(&burn)?,
        })
    }

    fn verify(&self, network: &Network, height: u64) -> Result<()> {
        ensure!(network.all_peers().count() == 12, "incomplete expiry audit");
        for (index, peer) in network.all_peers().enumerate() {
            ensure!(
                &Self::read(&peer.client(), height)? == self,
                "incorrect public balances or fee supply at validator {index}, height {height}"
            );
        }
        Ok(())
    }
}

/// Check the original already-certified input and its executed charge, including burn.
fn verify_carrier(
    decision: &CertifiedSettlement,
    tx: &SignedTransaction,
    height: u64,
) -> Result<()> {
    validate_transparent_native_receipt(decision, tx, 2)?;
    let block = iroha_data_model::block::decode_framed_signed_block(&decision.block_wire)?;
    let [input] = block.external_entrypoints_slice() else {
        return Err(eyre!("expected one original input"));
    };
    ensure!(
        block.header().height().get() == height && input.hash() == tx.hash_as_entrypoint(),
        "unexpected carrier input or height"
    );
    let expected: Quantity = NEXUS_FEE_PER_PRIVATE_SETTLEMENT_CARRIER.parse()?;
    let (_, output) = block
        .network_output_at(0)
        .ok_or_else(|| eyre!("missing execution output"))?;
    let fee = output
        .result
        .nexus_fee_receipt()
        .ok_or_else(|| eyre!("missing Nexus fee"))?;
    fee.validate_for_network_input(input, height)
        .map_err(|error| eyre!(error))?;
    ensure!(
        output.result.0.is_ok()
            && fee.debit_source == FeeDebitSource::Account(ALICE_ID.clone())
            && fee.fee_asset_id == nexus_fee_asset_definition_id()
            && tx.fee_payment_intent() == &bounded_nexus_fee()
            && fee.fee_amount == expected
            && fee.schedule.instruction_count == 1
            && fee.schedule.per_instruction_fee == expected
            && fee.schedule.base_fee.is_zero()
            && fee.schedule.per_byte_fee.is_zero()
            && fee.schedule.per_gas_unit_fee.is_zero(),
        "unexpected carrier result or fee"
    );
    Ok(())
}

pub(super) struct Baseline {
    plan: DeliveryPlan,
    snapshot: FaultStateSnapshotV1,
    height: u64,
    funds: Funds,
    observation: Option<delivery::PrivateRegistration>,
}

pub(super) struct Pending {
    baseline: Baseline,
    held: FaultStateSnapshotV1,
    charged: Funds,
    device: delivery::Device,
}

impl Baseline {
    pub(super) fn capture(
        case: &LiveCase<'_>,
        manifest: &AtomicPrivateSettlementV1,
        plan: DeliveryPlan,
    ) -> Result<Self> {
        let snapshot = wait_for_converged_fault_state_snapshot(case.network, "expiry-before")?;
        let height = manifest.authority_context_height;
        ensure!(
            height.checked_add(2) == Some(manifest.expiry_height)
                && snapshot.validators.iter().all(|v| v.height == height),
            "unexpected activation cut"
        );
        let funds = Funds::read(case.sponsor, height)?;
        funds.verify(case.network, height)?;
        Ok(Self {
            plan,
            snapshot,
            height,
            funds,
            observation: None,
        })
    }

    pub(super) fn observe_registration(
        &mut self,
        case: &LiveCase<'_>,
        chain: &mut QualificationChain,
        owner: usize,
    ) -> Result<()> {
        if self.plan == DeliveryPlan::ObserveRegistration {
            let parent = chain.block_at(case.sponsor.client(), self.height)?;
            self.observation = Some(delivery::PrivateRegistration::enroll(
                case,
                owner,
                &parent.header(),
            )?);
        }
        Ok(())
    }

    pub(super) fn registered(
        self,
        case: &LiveCase<'_>,
        tx: &SignedTransaction,
        decision: &CertifiedSettlement,
        owner: usize,
        listener: std::net::TcpListener,
    ) -> Result<Pending> {
        let height = self.height + 1;
        verify_carrier(decision, tx, height)?;
        let charged = self.funds.charged(0)?;
        charged.verify(case.network, height)?;
        let held = wait_for_smoke_prepare_registration(case.network, &self.snapshot, 2)?;
        require_held(&self.snapshot, &held, &held, height)?;
        ensure!(
            self.observation.is_some() == (self.plan == DeliveryPlan::ObserveRegistration),
            "missing or unexpected sponsor observation"
        );
        let device = if let Some(observation) = &self.observation {
            ensure!(
                tx.authority() == &*ALICE_ID,
                "private carrier did not use the enrolled sponsor"
            );
            observation.handoff(case, &decision.block_header, listener)?
        } else {
            delivery::Device::register(case, owner, listener, &decision.block_header)?
        };
        Ok(Pending {
            device,
            baseline: self,
            held,
            charged,
        })
    }
}

/// Keep all observed reservations through the inclusive deadline. Each committee
/// must retain the three local legs needed for Prepare. A fourth lock is optional.
pub(super) fn require_held(
    before: &FaultStateSnapshotV1,
    pinned: &FaultStateSnapshotV1,
    observed: &FaultStateSnapshotV1,
    height: u64,
) -> Result<()> {
    let first = pinned
        .validators
        .first()
        .ok_or_else(|| eyre!("no registered map"))?;
    ensure!(
        pinned.validators.len() == observed.validators.len()
            && fault_replicated_prepare_registration_ready_v1(
                before,
                observed,
                2,
                &first.replicated_staged_lock_commitment
            )?,
        "registered map missing"
    );
    let empty = &before.validators[0].staged_lock_commitment;
    for (index, group) in observed
        .validators
        .chunks_exact(VALIDATORS_PER_LANE)
        .enumerate()
    {
        let mut live = 0;
        let mut commitment = None;
        for row in group {
            ensure!(row.height == height, "wrong registered observation height");
            let original = &pinned.validators[row.peer_index];
            let count = fault_count(&row.counts, "staged_locks")?;
            if count == 0 {
                ensure!(
                    &row.staged_lock_commitment == empty,
                    "unexpected empty local map"
                );
            } else {
                ensure!(
                    index > 0
                        && count == 5
                        && &row.staged_lock_commitment != empty
                        && *commitment.get_or_insert(&row.staged_lock_commitment)
                            == &row.staged_lock_commitment,
                    "inconsistent local leg"
                );
                live += 1;
            }
            if fault_count(&original.counts, "staged_locks")? != 0 {
                ensure!(
                    original.staged_lock_commitment == row.staged_lock_commitment && count == 5,
                    "observed local reservation changed"
                );
            }
        }
        ensure!(
            index == 0 || live >= 3,
            "missing local Prepare reservations"
        );
    }
    Ok(())
}

fn require_released(
    before: &FaultStateSnapshotV1,
    after: &FaultStateSnapshotV1,
    height: u64,
) -> Result<()> {
    ensure!(
        before.validators.len() == 12 && after.validators.len() == 12,
        "incomplete release inventory"
    );
    for (i, (old, new)) in before.validators.iter().zip(&after.validators).enumerate() {
        ensure!(
            old.peer_index == i
                && new.peer_index == i
                && new.height == height
                && fault_state_identity(old)? == fault_state_identity(new)?,
            "private state or reservations differ at validator {i}"
        );
    }
    Ok(())
}

fn payment(network_id: NetworkId, height: u64, reference: &str) -> Result<SettleAtomic> {
    Ok(SettleAtomic::new(
        network_id,
        SettlementId::new(ALICE_ID.clone(), reference.parse()?),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::new(nexus_fee_asset_definition_id(), ALICE_ID.clone()),
            recipient: recipient()?,
            quantity: Quantity::one(),
        }])
        .map_err(|error| eyre!(error))?,
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(height).ok_or_else(|| eyre!("zero payment height"))?,
        Metadata::default(),
    ))
}

impl Pending {
    pub(super) fn expire(
        self,
        case: &LiveCase<'_>,
        chain: &mut QualificationChain,
        barrier: &PrivateSettlementPrepareBarrierV1,
        frontiers: &[ProofManagedFrontierPartsV1],
    ) -> Result<()> {
        let network = case.network;
        let deadline = barrier.manifest.expiry_height;
        let release = deadline
            .checked_add(1)
            .ok_or_else(|| eyre!("expiry overflow"))?;
        let restarted = capture_fault_state_snapshot(network, "expiry-restarted")?;
        require_held(
            &self.baseline.snapshot,
            &self.held,
            &restarted,
            deadline - 1,
        )?;
        self.charged.verify(network, deadline - 1)?;
        self.device.check_restart()?;
        let mut funds = self.charged;
        let mut recovered_payment = None;
        let mut recovered_at = None;
        let mut interrupted = false;
        for (height, reference) in [(deadline, "expiry_control"), (release, "expiry_payment")] {
            let terms = payment(network.network_id(), height, reference)?;
            let tx = build_transparent_control_carrier(case.sponsor, &terms)?;
            let (delivery, decision) = if self.baseline.plan.interrupt(height, deadline) {
                let (_, previous, _, before) = recovered_payment
                    .as_ref()
                    .ok_or_else(|| eyre!("missing prior deadline recovery"))?;
                let recovered = self.device.interrupt_release(case, &tx, previous, before)?;
                interrupted = true;
                recovered
            } else {
                let delivery = self.device.listen(
                    case,
                    &tx,
                    height,
                    self.baseline.plan.restart(height, deadline),
                )?;
                case.sponsor.submit_transaction_and_wait(&tx)?;
                let decision =
                    wait_for_identical_settlement_finality(network, *tx.hash().as_ref())?;
                (delivery, decision)
            };
            verify_carrier(&decision, &tx, height)?;
            let receipt = wait_for_matched_business_receipt(
                network,
                &terms,
                &decision.block_header,
                Instant::now(),
            )?;
            let pending = match delivery {
                delivery::Delivery::Immediate(handle) => {
                    self.device.verify(case, handle, &decision)?;
                    None
                }
                delivery::Delivery::Retry(pending) => Some(pending),
            };
            funds = funds.charged(1)?;
            funds.verify(network, height)?;
            let root = check_registered_cut(case, chain, barrier, frontiers, height, None)?;
            if height == deadline {
                let held = capture_fault_state_snapshot(network, "expiry-deadline")?;
                require_held(&self.baseline.snapshot, &self.held, &held, height)?;
                if let Some(pending) = pending {
                    let prior = pending.recover(
                        case,
                        &tx,
                        &decision,
                        self.baseline.observation.as_ref(),
                        || {
                            // Re-check the same authenticated deadline while the new process
                            // still receives only refusals. No payment is submitted again.
                            funds.verify(network, height)?;
                            ensure!(
                                wait_for_matched_business_receipt(
                                    network,
                                    &terms,
                                    &decision.block_header,
                                    Instant::now()
                                )? == receipt,
                                "restart changed the immutable payment receipt"
                            );
                            ensure!(
                                check_registered_cut(
                                    case, chain, barrier, frontiers, height, None
                                )? == root,
                                "restart changed the registered World"
                            );
                            let resumed = capture_fault_state_snapshot(network, "expiry-retry")?;
                            require_held(&self.baseline.snapshot, &held, &resumed, height)
                        },
                    )?;
                    recovered_payment = Some((terms, decision.block_header, receipt, prior));
                }
            } else {
                ensure!(pending.is_none(), "unexpected retry at release");
                // The replicated lock disappears at block start. Local sidecar
                // cleanup follows asynchronously, so wait without advancing the tip.
                let released = wait_for_converged_fault_state_snapshot(network, "expiry-release")?;
                require_released(&self.baseline.snapshot, &released, height)?;
                if let Some((first_terms, first_header, first_receipt, _)) =
                    recovered_payment.take()
                {
                    self.device
                        .reopen_after_release(case, &tx, &decision, interrupted, || {
                            for (payment, header, expected) in [
                                (&first_terms, &first_header, &first_receipt),
                                (&terms, &decision.block_header, &receipt),
                            ] {
                                ensure!(
                                    wait_for_matched_business_receipt(
                                        network,
                                        payment,
                                        header,
                                        Instant::now()
                                    )? == *expected,
                                    "reopening changed the immutable payment receipt at H{}",
                                    header.height()
                                );
                            }
                            funds.verify(network, height)?;
                            ensure!(
                                check_registered_cut(
                                    case, chain, barrier, frontiers, height, None
                                )? == root,
                                "reopening changed the expired World"
                            );
                            let resumed = capture_fault_state_snapshot(network, "expiry-reopened")?;
                            require_released(&self.baseline.snapshot, &resumed, height)
                        })?;
                    recovered_at = Some(first_header.height().get());
                }
            }
        }
        ensure!(
            interrupted == (self.baseline.plan == DeliveryPlan::InterruptReleaseCursor),
            "missing or unexpected release cursor interruption"
        );
        ensure!(
            self.baseline.plan.completed(recovered_at, deadline),
            "missing or unexpected pending delivery restart"
        );
        println!(
            "registered-expiry processes={} registered={} deadline={deadline} released={release} payments=2 private_receipts=0 staged_locks=0",
            network.all_peers().count(),
            deadline - 1
        );
        Ok(())
    }
}

#[test]
fn expiry_requires_exact_registration_then_both_lock_planes_empty() -> Result<()> {
    let (mut before, mut held) = smoke_registration_snapshot_fixture();
    for snapshot in [&mut before, &mut held] {
        snapshot.validators.truncate(12);
        for row in &mut snapshot.validators {
            set_smoke_registration_count(row, "pools", 2);
        }
    }
    for row in &mut held.validators {
        row.height = 2;
        set_smoke_registration_count(row, "replicated_staged_locks", 17);
    }
    let mut deadline = held.clone();
    for row in &mut deadline.validators {
        row.height = 3;
    }
    let mut after = before.clone();
    for row in &mut after.validators {
        row.height = 4;
    }
    require_held(&before, &held, &held, 2)?;
    require_held(&before, &held, &deadline, 3)?;
    require_released(&before, &after, 4)?;
    assert!(require_released(&before, &after, 3).is_err());
    assert!(require_held(&before, &held, &after, 4).is_err());
    assert!(require_released(&before, &deadline, 3).is_err());
    for peer in 0..12 {
        let mut changed = deadline.clone();
        changed.validators[peer].replicated_staged_lock_commitment = "9".repeat(64);
        assert!(require_held(&before, &held, &changed, 3).is_err());
        let mut changed = after.clone();
        changed.validators[peer].ledger_commitment = "b".repeat(64);
        assert!(require_released(&before, &changed, 4).is_err());
    }
    let mut lost = deadline.clone();
    lost.validators[4] = before.validators[4].clone();
    lost.validators[4].height = 3;
    lost.validators[4]
        .replicated_staged_lock_commitment
        .clone_from(&held.validators[4].replicated_staged_lock_commitment);
    set_smoke_registration_count(&mut lost.validators[4], "replicated_staged_locks", 17);
    assert!(require_held(&before, &held, &lost, 3).is_err());
    after.validators[4] = held.validators[4].clone();
    after.validators[4].height = 4;
    after.validators[4]
        .replicated_staged_lock_commitment
        .clone_from(&before.validators[4].replicated_staged_lock_commitment);
    set_smoke_registration_count(&mut after.validators[4], "replicated_staged_locks", 0);
    assert!(require_released(&before, &after, 4).is_err());
    Ok(())
}

#[test]
fn expiry_funds_require_the_same_expected_height_around_all_reads() -> Result<()> {
    let funds = Funds {
        payer: 10_u32.into(),
        recipient: Quantity::zero(),
        supply: 20_u32.into(),
    };
    let read = || Ok(funds.clone());
    assert_eq!(Funds::at_height(3, || Ok(3), read)?, funds);
    assert!(Funds::at_height(3, || Ok(2), || panic!("stale read")).is_err());
    let mut heights = [3, 4].into_iter();
    assert!(Funds::at_height(3, || Ok(heights.next().unwrap()), read).is_err());
    assert!(Funds::at_height(3, || Ok(3), || Err(eyre!("unavailable"))).is_err());
    Ok(())
}

#[test]
fn payments_bind_their_height_and_burn_once_per_carrier() -> Result<()> {
    let start = Funds {
        payer: 10_u32.into(),
        recipient: Quantity::zero(),
        supply: 20_u32.into(),
    };
    let registered = start.charged(0)?;
    assert_eq!(registered.payer, "9.999".parse::<Quantity>()?);
    let end = registered.charged(1)?.charged(1)?;
    assert_eq!(
        end,
        Funds {
            payer: "7.997".parse()?,
            recipient: 2_u32.into(),
            supply: "19.997".parse()?
        }
    );
    let network_id =
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xE1)));
    let control = payment(network_id, 3, "expiry_control")?;
    let paid = payment(network_id, 4, "expiry_payment")?;
    assert_ne!(control.settlement_id, paid.settlement_id);
    assert_eq!(control.expires_at_height().get(), 3);
    assert_eq!(paid.expires_at_height().get(), 4);
    assert!(payment(network_id, 0, "expiry_payment").is_err());
    Ok(())
}

#[test]
fn only_the_retry_case_restarts_on_the_inclusive_deadline() {
    assert!(DeliveryPlan::Acknowledge.completed(None, 3));
    assert!(!DeliveryPlan::RestartAtDeadline.completed(None, 3));
    for height in [2, 3, 4] {
        assert!(!DeliveryPlan::Acknowledge.restart(height, 3));
        assert!(!DeliveryPlan::Acknowledge.completed(Some(height), 3));
        assert_eq!(
            DeliveryPlan::RestartAtDeadline.completed(Some(height), 3),
            height == 3
        );
        assert_eq!(
            DeliveryPlan::RestartAtDeadline.restart(height, 3),
            height == 3
        );
    }
}
