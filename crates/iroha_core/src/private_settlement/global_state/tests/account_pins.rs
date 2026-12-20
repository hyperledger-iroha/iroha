//! Lock pinning for account-bridge bundles: Register pins each funding lock, no escrow path
//! moves a pinned lock, and Finalize, Abort or the bundle's expiry releases the pins.
use super::*;

mod recovery;

impl AccountBridgeComponentV1 {
    /// One block at `height` whose header carries `creation_time_ms`.
    fn block_at(&self, height: u64, creation_time_ms: u64) -> crate::state::StateBlock<'_> {
        self.state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(height).expect("non-zero height"),
            None,
            None,
            creation_time_ms,
            0,
        ))
    }

    /// Open the funding lock of debit `index` holding `amount`, bound to the plan's
    /// evidence unless `foreign_evidence`.
    fn open_funding_lock(
        &self,
        transaction: &mut crate::state::StateTransaction<'_, '_>,
        index: usize,
        amount: u32,
        foreign_evidence: bool,
    ) {
        use crate::smartcontracts::Execute as _;
        let digest = self
            .plan
            .authorization_for_pools(
                self.receipt
                    .manifest
                    .legs
                    .iter()
                    .map(|leg| (leg.route, leg.pool_id)),
            )
            .expect("certified plan");
        let evidence = if foreign_evidence {
            Hash::new(b"another plan's evidence")
        } else {
            iroha_data_model::nexus::account_bridge::private_settlement_account_batch_authorization_v1(
                self.plan.network_id,
                &digest,
            )
        };
        let debit = &self.plan.debits[index];
        let payer = debit.bucket.account();
        iroha_data_model::isi::escrow::OpenAssetLock::with_options(
            self.lock_id(index),
            debit.bucket.definition().clone(),
            payer.clone(),
            iroha_primitives::numeric::Quantity::from(amount),
            Some(payer.clone()),
            Some(ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1),
            vec![evidence],
        )
        .execute(payer, transaction)
        .expect("payer opens its funding lock");
    }

    /// Give every registered asset definition an AXT incarnation. The component World
    /// seeds none, and a commit after genesis refuses a definition without one.
    fn install_asset_incarnations(transaction: &mut crate::state::StateTransaction<'_, '_>) {
        let missing: Vec<_> = transaction
            .world
            .asset_definitions
            .iter()
            .map(|(definition, _)| definition.clone())
            .filter(|definition| {
                transaction
                    .world
                    .axt_asset_incarnations
                    .get(definition)
                    .is_none()
            })
            .collect();
        for definition in missing {
            let incarnation = iroha_data_model::nexus::AxtAssetIncarnationV1::try_from_bytes(
                *Hash::new(definition.to_string()).as_ref(),
            )
            .expect("canonical incarnation");
            transaction
                .world
                .axt_asset_incarnations
                .insert(definition, incarnation);
        }
    }

    /// Open both funding locks and register the plan in one block at `height`, then
    /// commit that block.
    fn register_committed(&self, height: u64) {
        let mut block = self.block_at(height, 0);
        self.open_funding_locks(&mut block);
        let mut transaction =
            block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-pinned"));
        Self::install_asset_incarnations(&mut transaction);
        let register = self.register();
        self.execute_bound(&mut transaction, register.clone(), register, 7)
            .expect("the payers' plan registers");
        transaction.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("commit the registration block");
    }

    /// Whether each debit's funding lock is pinned.
    fn pinned(&self, transaction: &crate::state::StateTransaction<'_, '_>) -> [bool; 2] {
        [0, 1].map(|row| {
            private_settlement_lock_pinned_v1(
                &transaction.world.private_settlement_staged_locks,
                &self.lock_id(row),
            )
        })
    }
}

#[test]
fn a_bundle_without_an_account_plan_derives_no_pins() {
    let (_, receipt, _) = fixture();
    let barrier = prepare_barrier_from_receipt_v1(&receipt).expect("fixture Prepare barrier");
    let height = receipt.manifest.authority_context_height;
    let records =
        private_settlement_staged_lock_records_v1(&barrier, height, &[]).expect("plain rows");
    assert!(
        records
            .keys()
            .all(|key| !matches!(key, PrivateSettlementStagedLockKeyV1::AccountLock(_))),
        "a plain bundle reserves no funding lock"
    );
    assert!(matches!(
        records.get(&PrivateSettlementStagedLockKeyV1::Bundle(barrier.manifest.bundle_id)),
        Some(PrivateSettlementStagedLockRecordV1::Bundle { pinned_locks, .. })
            if pinned_locks.is_empty()
    ));
    let staged = mv::storage::Storage::from_iter(records);
    assert!(
        private_settlement_pinned_locks_v1(&staged.view(), &barrier.manifest.bundle_id).is_empty()
    );
    assert_eq!(
        private_settlement_staged_lock_records_v1(
            &barrier,
            height,
            &[EscrowId::new(Hash::new(b"a stray pin"))],
        ),
        Err(PrivateSettlementGlobalStateErrorV1::PrepareBarrier),
        "a plain bundle refuses a pin"
    );
    let component = account_bridge_component_v1(None);
    let bridged = prepare_barrier_from_receipt_v1(&component.receipt).expect("bridged barrier");
    assert_eq!(
        private_settlement_staged_lock_records_v1(
            &bridged,
            component.receipt.manifest.authority_context_height,
            &[],
        ),
        Err(PrivateSettlementGlobalStateErrorV1::PrepareBarrier),
        "an account plan needs one pin per leg"
    );
}

#[test]
fn account_bridge_register_pins_the_funding_locks_until_finalize() {
    use crate::smartcontracts::Execute as _;
    use iroha_data_model::isi::escrow::{CancelAssetLock, DrawdownAssetLock, ExpireAssetLock};
    let component = account_bridge_component_v1(None);
    let bundle_id = component.receipt.manifest.bundle_id;
    let height = component.receipt.finalized_height;
    component.register_committed(height - 1);
    // At the finalization height, after both locks' own expiry.
    let mut block = component.block_at(height, 2 * ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1);
    {
        let mut transaction =
            block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-pinned-tx"));
        assert_eq!(
            transaction.private_settlement_pinned_locks_v1(&bundle_id),
            vec![component.lock_id(0), component.lock_id(1)],
            "Register stores the pins in debit order"
        );
        assert_eq!(component.pinned(&transaction), [true, true]);
        let outsider = account_bridge_party_v1(0x34);
        let locks = |transaction: &crate::state::StateTransaction<'_, '_>| {
            [0, 1].map(|row| {
                transaction
                    .world
                    .asset_escrows
                    .get(&component.lock_id(row))
                    .cloned()
                    .expect("funding lock")
            })
        };
        let before = (
            locks(&transaction),
            component.balances(&transaction),
            private_settlement_transaction_bytes(&transaction),
        );
        for (row, payer) in component.payers.iter().enumerate() {
            let id = component.lock_id(row);
            let amount = component.plan.debits[row].quantity.clone();
            assert!(
                CancelAssetLock::new(id, amount.clone())
                    .execute(payer, &mut transaction)
                    .is_err(),
                "the payer cannot cancel a pinned lock"
            );
            assert!(
                DrawdownAssetLock::new(id, amount.clone(), amount)
                    .execute(payer, &mut transaction)
                    .is_err(),
                "the payer cannot draw down a pinned lock"
            );
            assert!(
                ExpireAssetLock::new(id)
                    .execute(&outsider, &mut transaction)
                    .is_err(),
                "the pin suspends the lock's own expiry"
            );
            let record = transaction
                .world
                .asset_escrows
                .get(&id)
                .cloned()
                .expect("funding lock");
            assert!(
                transaction
                    .world
                    .insert_asset_escrow_entry(&record)
                    .is_err(),
                "every escrow row write refuses a pinned lock"
            );
        }
        assert_eq!(
            (
                locks(&transaction),
                component.balances(&transaction),
                private_settlement_transaction_bytes(&transaction),
            ),
            before
        );
    }
    let mut transaction =
        block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-pinned-finalize"));
    let finalize = component.finalize();
    component
        .execute_bound(&mut transaction, finalize.clone(), finalize, 8)
        .expect("Finalize redeems the pinned locks after their own expiry");
    assert_eq!(
        component.balances(&transaction),
        quantities([300, 200, 800, 700])
    );
    assert_eq!(component.pinned(&transaction), [false, false]);
    assert!(
        transaction
            .private_settlement_pinned_locks_v1(&bundle_id)
            .is_empty()
    );
}

/// The funding check refuses the lock itself.
const INVALID_CUSTODY: &str = "invalid private settlement account custody";
/// Planning the pin rows refuses a lock another bundle pins, as Register reports it.
const INVALID_CARRIER: &str = "private-settlement global carrier is invalid";

#[test]
fn account_bridge_register_refuses_a_lock_it_cannot_pin() {
    use iroha_data_model::isi::error::InstructionExecutionError;
    // (case, block time at Register, second lock as (amount, foreign evidence), a
    // foreign pin row on the first lock, the refusal)
    let cases: [(&str, u64, Option<(u32, bool)>, bool, &str); 5] = [
        ("a missing lock", 0, None, false, INVALID_CUSTODY),
        (
            "a lock of another amount",
            0,
            Some((799, false)),
            false,
            INVALID_CUSTODY,
        ),
        (
            "a lock bound to other evidence",
            0,
            Some((800, true)),
            false,
            INVALID_CUSTODY,
        ),
        (
            "an expired lock",
            ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1,
            Some((800, false)),
            false,
            INVALID_CUSTODY,
        ),
        (
            "a lock another bundle pins",
            0,
            Some((800, false)),
            true,
            INVALID_CARRIER,
        ),
    ];
    for (case, now_ms, second, foreign_pin, refusal) in cases {
        let component = account_bridge_component_v1(None);
        let height = component.receipt.finalized_height;
        {
            let mut block = component.block_at(height - 1, 0);
            let mut transaction =
                block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-funding"));
            AccountBridgeComponentV1::install_asset_incarnations(&mut transaction);
            component.open_funding_lock(&mut transaction, 0, 700, false);
            if let Some((amount, foreign_evidence)) = second {
                component.open_funding_lock(&mut transaction, 1, amount, foreign_evidence);
            }
            transaction.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("commit the funding block");
        }
        let mut block = component.block_at(height, now_ms);
        let mut transaction = block.transaction_for_fastpq_testing(Hash::new(case.as_bytes()));
        if foreign_pin {
            transaction.world.private_settlement_staged_locks.insert(
                PrivateSettlementStagedLockKeyV1::AccountLock(component.lock_id(0)),
                PrivateSettlementStagedLockRecordV1::Resource {
                    bundle_id: Hash::new(b"another bundle"),
                    prepared_bundle_digest: Hash::new(b"another prepared bundle"),
                    leg_ordinal: 0,
                },
            );
        }
        let escrows = |transaction: &crate::state::StateTransaction<'_, '_>| {
            [0, 1].map(|row| {
                transaction
                    .world
                    .asset_escrows
                    .get(&component.lock_id(row))
                    .cloned()
            })
        };
        let before = (
            private_settlement_transaction_bytes(&transaction),
            escrows(&transaction),
            component.balances(&transaction),
        );
        let register = component.register();
        let error = component
            .execute_bound(&mut transaction, register.clone(), register, 7)
            .expect_err("Register refuses a lock it cannot pin");
        assert!(
            matches!(
                &error,
                InstructionExecutionError::InvariantViolation(message) if &**message == refusal
            ),
            "Register refuses {case} with {refusal:?}, not {error:?}"
        );
        assert_eq!(
            (
                private_settlement_transaction_bytes(&transaction),
                escrows(&transaction),
                component.balances(&transaction),
            ),
            before,
            "a refused Register for {case} leaves the state unchanged"
        );
    }
}

impl AccountBridgeComponentV1 {
    /// Install a second account-bridge cohort in this State and return its Prepare
    /// barrier. It swaps `usd` for `eur`, so its pools and bundle differ from the first
    /// cohort's, and its note recipients differ too: only a shared funding lock can make
    /// the two registrations collide.
    fn install_second_cohort(&self) -> PrivateSettlementPrepareBarrierV1 {
        use iroha_data_model::{
            asset::{AssetDefinitionId, AssetId},
            nexus::account_bridge::PrivateSettlementAccountRowV1,
        };
        let eur = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("bank", "universal").expect("bank domain"),
            "eur".parse().expect("asset name"),
        );
        let row = |ticket: u8, asset: &AssetDefinitionId, owner: usize, amount: u32| {
            PrivateSettlementAccountRowV1 {
                ticket: [ticket; 32],
                bucket: AssetId::new(asset.clone(), self.payers[owner].clone()),
                atomic_scale: 0,
                quantity: iroha_primitives::numeric::Quantity::from(amount),
            }
        };
        let (private_state, receipt, sidecar, _) = fixture_with_plan_and_recipients(
            Some(&|network| PrivateSettlementAccountBatchV1 {
                network_id: network,
                debits: vec![row(0x11, &self.assets[0], 0, 700), row(0x13, &eur, 1, 800)],
                credits: vec![row(0x23, &eur, 0, 800), row(0x24, &self.assets[0], 1, 700)],
            }),
            Some(0xA0),
        );
        let receipt = recertify_receipt_with_validator_keys(receipt, &sidecar.validator_keys);
        assert_ne!(receipt.manifest.bundle_id, self.receipt.manifest.bundle_id);
        assert!(
            private_state.staged_locks.is_empty()
                && private_state.nullifiers.is_empty()
                && private_state.outputs.is_empty()
                && private_state.recipient_index.is_empty()
        );
        let mut world = self.state.world.block();
        for (key, value) in private_state.governance {
            assert!(
                world
                    .private_settlement_governance
                    .insert(key, value)
                    .is_none()
            );
        }
        for (key, value) in private_state.pools {
            assert!(world.private_settlement_pools.insert(key, value).is_none());
        }
        for (key, value) in private_state.roots {
            assert!(world.private_settlement_roots.insert(key, value).is_none());
        }
        world.commit();
        install_private_settlement_authority_fixture(
            &self.state,
            &receipt.manifest,
            &receipt.authority_catalog,
            &sidecar.validator_keys,
        );
        prepare_barrier_from_receipt_v1(&receipt).expect("second cohort Prepare barrier")
    }
}

#[test]
fn a_second_registered_bundle_cannot_pin_a_lock_the_first_pins() {
    let component = account_bridge_component_v1(None);
    let second = component.install_second_cohort();
    let first_id = component.receipt.manifest.bundle_id;
    let mut block = component.block_at(component.receipt.finalized_height - 1, 0);
    component.open_funding_locks(&mut block);
    {
        let mut transaction =
            block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-first-bundle"));
        AccountBridgeComponentV1::install_asset_incarnations(&mut transaction);
        let register = component.register();
        component
            .execute_bound(&mut transaction, register.clone(), register, 7)
            .expect("the first bundle registers and pins both locks");
        transaction.apply();
    }
    let mut transaction =
        block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-second-bundle"));
    let shared = component.lock_id(0);
    let own = EscrowId::new(Hash::new(b"the second bundle's own lock"));
    let before = private_settlement_transaction_bytes(&transaction);
    assert_eq!(
        transaction.apply_private_settlement_prepare_locks_v1(&second, &[shared, own]),
        Err(PrivateSettlementGlobalStateErrorV1::Conflict),
        "the second bundle cannot pin the first bundle's lock"
    );
    assert_eq!(private_settlement_transaction_bytes(&transaction), before);
    assert_eq!(
        transaction.private_settlement_pinned_locks_v1(&first_id),
        vec![component.lock_id(0), component.lock_id(1)],
        "the first bundle keeps its pins"
    );
    // Only the shared lock collides: with locks nobody pins the second bundle registers.
    let free = EscrowId::new(Hash::new(b"a lock nobody pins"));
    assert_eq!(
        transaction.apply_private_settlement_prepare_locks_v1(&second, &[free, own]),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_eq!(
        transaction.private_settlement_pinned_locks_v1(&second.manifest.bundle_id),
        vec![free, own]
    );
    assert_eq!(
        transaction.private_settlement_pinned_locks_v1(&first_id),
        vec![component.lock_id(0), component.lock_id(1)]
    );
}

#[test]
fn pin_rows_store_the_debit_index_never_the_leg_ordinal() {
    let component = account_bridge_component_v1(None);
    let barrier = prepare_barrier_from_receipt_v1(&component.receipt).expect("bridged barrier");
    let height = component.receipt.manifest.authority_context_height;
    let locks = [
        EscrowId::new(Hash::new(b"first debit's lock")),
        EscrowId::new(Hash::new(b"second debit's lock")),
    ];
    // The same barrier, so the same legs, with the debit order swapped: each row's
    // `leg_ordinal` field follows the lock's position in the debit order alone.
    for order in [[0, 1], [1, 0]] {
        let pinned = order.map(|index| locks[index]);
        let records = private_settlement_staged_lock_records_v1(&barrier, height, &pinned)
            .expect("bridged rows");
        for (debit_index, id) in pinned.iter().enumerate() {
            assert_eq!(
                records.get(&PrivateSettlementStagedLockKeyV1::AccountLock(*id)),
                Some(&PrivateSettlementStagedLockRecordV1::Resource {
                    bundle_id: barrier.manifest.bundle_id,
                    prepared_bundle_digest: barrier.prepared_bundle_digest,
                    leg_ordinal: u8::try_from(debit_index).expect("debit index"),
                }),
                "a pin row stores its debit index"
            );
        }
    }
    // A registered bundle's rows: lock `row` is the funding lock of debit `row`.
    component.register_committed(component.receipt.finalized_height - 1);
    let mut block = component.block_at(component.receipt.finalized_height, 0);
    let transaction = block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-pin-rows"));
    for row in 0..2 {
        assert!(matches!(
            transaction
                .world
                .private_settlement_staged_locks
                .get(&PrivateSettlementStagedLockKeyV1::AccountLock(component.lock_id(row))),
            Some(PrivateSettlementStagedLockRecordV1::Resource { leg_ordinal, .. })
                if usize::from(*leg_ordinal) == row
        ));
    }
}

#[test]
fn restored_pins_must_name_live_native_locks() {
    use iroha_data_model::escrow::AssetEscrowStatus;
    let component = account_bridge_component_v1(None);
    component.register_committed(component.receipt.finalized_height - 1);
    let mut block = component.block_at(component.receipt.finalized_height, 0);
    let mut transaction =
        block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-restored-pins"));
    let check = |transaction: &crate::state::StateTransaction<'_, '_>| {
        validate_private_settlement_pinned_escrows_v1(
            &transaction.world.private_settlement_staged_locks,
            &transaction.world.asset_escrows,
        )
    };
    assert_eq!(check(&transaction), Ok(()), "a reachable State passes");
    // Tampered rows, written past the escrow chokepoint as a restored snapshot would be.
    let id = component.lock_id(1);
    let live = transaction
        .world
        .asset_escrows
        .get(&id)
        .cloned()
        .expect("pinned lock");
    let mut released = live.clone();
    released.status = AssetEscrowStatus::Released;
    transaction.world.asset_escrows.insert(id, released);
    assert_eq!(
        check(&transaction),
        Err(PrivateSettlementGlobalStateErrorV1::MissingPrepareLock),
        "a pinned lock that is no longer Locked"
    );
    transaction.world.asset_escrows.remove(id);
    assert_eq!(
        check(&transaction),
        Err(PrivateSettlementGlobalStateErrorV1::MissingPrepareLock),
        "a pinned id with no escrow"
    );
    transaction.world.asset_escrows.insert(id, live);
    assert_eq!(check(&transaction), Ok(()));
}

#[test]
fn account_bridge_abort_releases_the_pinned_locks() {
    use crate::smartcontracts::Execute as _;
    use iroha_data_model::isi::escrow::CancelAssetLock;
    let component = account_bridge_component_v1(None);
    let bundle_id = component.receipt.manifest.bundle_id;
    let mut block = component.block();
    component.open_funding_locks(&mut block);
    {
        let mut transaction =
            block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-abort-1"));
        let register = component.register();
        component
            .execute_bound(&mut transaction, register.clone(), register, 7)
            .expect("the payers' plan registers");
        transaction.apply();
    }
    let mut transaction =
        block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-abort-2"));
    assert_eq!(component.pinned(&transaction), [true, true]);
    let abort = iroha_data_model::isi::private_settlement::AbortAtomicPrivateSettlementV1::new(
        component.receipt.manifest.clone(),
        iroha_data_model::nexus::PrivateSettlementAbortReasonV1::ParticipantRejected,
    );
    component
        .execute_bound(&mut transaction, abort.clone(), abort, 8)
        .expect("the sponsor aborts the bundle");
    assert_eq!(component.pinned(&transaction), [false, false]);
    assert!(
        transaction
            .private_settlement_pinned_locks_v1(&bundle_id)
            .is_empty()
    );
    for (row, payer) in component.payers.iter().enumerate() {
        CancelAssetLock::new(
            component.lock_id(row),
            component.plan.debits[row].quantity.clone(),
        )
        .execute(payer, &mut transaction)
        .expect("a released lock cancels");
    }
    assert_eq!(
        component.balances(&transaction),
        quantities([1_000, 1_000, 0, 0]),
        "both payers recover their funds after Abort"
    );
}

#[test]
fn account_bridge_expiry_sweep_releases_the_pinned_locks() {
    use crate::smartcontracts::Execute as _;
    let component = account_bridge_component_v1(None);
    let bundle_id = component.receipt.manifest.bundle_id;
    component.register_committed(component.receipt.finalized_height);
    let mut block = component.block_at(
        component.receipt.manifest.expiry_height + 1,
        2 * ACCOUNT_BRIDGE_LOCK_EXPIRY_MS_V1,
    );
    let mut transaction =
        block.transaction_for_fastpq_testing(Hash::new(b"account-bridge-expired"));
    assert_eq!(
        component.pinned(&transaction),
        [false, false],
        "the block-start sweep releases the pins with the bundle"
    );
    assert!(
        transaction
            .private_settlement_pinned_locks_v1(&bundle_id)
            .is_empty()
    );
    assert_eq!(
        transaction
            .world
            .private_settlement_staged_locks
            .iter()
            .count(),
        0
    );
    // Unpinned, each lock's own expiry applies again: anyone may expire it.
    let outsider = account_bridge_party_v1(0x34);
    for row in 0..2 {
        iroha_data_model::isi::escrow::ExpireAssetLock::new(component.lock_id(row))
            .execute(&outsider, &mut transaction)
            .expect("anyone expires a released lock after its expiry");
    }
    assert_eq!(
        component.balances(&transaction),
        quantities([1_000, 1_000, 0, 0])
    );
}

/// A committed World holding one registered account-bridge bundle with both funding
/// locks pinned, as canonical snapshot JSON, with the bundle id and pinned lock ids.
pub(crate) fn bridged_prepared_world_json() -> (String, Hash, Vec<EscrowId>) {
    let component = account_bridge_component_v1(None);
    component.register_committed(component.receipt.finalized_height);
    (
        json::to_json(&component.state.world).expect("serialize the bridged World"),
        component.receipt.manifest.bundle_id,
        vec![component.lock_id(0), component.lock_id(1)],
    )
}
