//! This module contains [`Asset`] structure, it's implementation and related traits and
//! instructions implementations.

use iroha_data_model::{
    asset::definition::ConfidentialPolicyMode,
    fastpq::{TransferDeltaTranscript, TransferSmtWitness, normalized_numeric_to_u64},
    isi::error::{
        AssetTransferAdmissionError, InstructionExecutionError, MathError, Mismatch, TypeError,
    },
    prelude::*,
    query::error::FindError,
};
use iroha_telemetry::metrics;

use super::prelude::*;
/// ISI module contains all instructions related to assets:
/// - minting/burning assets
/// - update metadata
/// - transfer, etc.
pub mod isi {
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::LazyLock,
    };

    use iroha_data_model::{
        asset::{
            ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, ASSET_TRANSFER_CONTROL_METADATA_KEY,
            AssetBalancePolicy, AssetIssuerUsagePolicyV1, AssetSubjectBindingV1,
            AssetTransferControlRecord, AssetTransferControlStoreV1, AssetTransferControlWindow,
            AssetTransferLimit, AssetTransferUsageBucket, DOMAIN_ASSET_USAGE_POLICY_METADATA_KEY,
            DomainAssetUsagePolicyV1, validate_asset_transfer_availability_reason,
        },
        events::data::prelude::{
            AccountEvent, AssetBatchTransferLegStatus, AssetBatchTransferOutcome,
            AssetBatchTransferRejection, AssetBatchTransferRejectionCode, AssetEvent,
            AssetTransferred, MetadataChanged,
        },
        isi::{
            RemoveAssetKeyValue, SetAssetHoldingLimit, SetAssetKeyValue,
            SetAssetTransferAvailability, SetAssetTransferBlacklist, SetAssetTransferControl,
            error::MintabilityError,
        },
        nexus::{CapabilityRequest, DataSpaceCatalog, DataSpaceId, ManifestVerdict},
    };
    use iroha_primitives::numeric::NumericSpec;
    use iroha_primitives::{
        json::Json,
        numeric::{Numeric, Quantity},
    };
    use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time as WallClockTime};

    use super::*;
    use crate::{
        smartcontracts::isi::account_admission::ensure_receiving_account, state::WorldTransaction,
    };

    // Use elided lifetimes to avoid single-use lifetime warnings in this inherent impl.
    impl WorldTransaction<'_, '_> {
        /// Decrease a numeric asset balance; removes the asset entry if it reaches zero.
        /// Does not emit events; callers remain responsible for event emission.
        pub(crate) fn withdraw_numeric_asset(
            &mut self,
            id: &AssetId,
            amount: &Quantity,
        ) -> Result<(), Error> {
            let resolved_id = self.resolve_asset_id_for_current_scope(id)?;
            let spec = self.asset_definition(resolved_id.definition())?.spec();
            assert_numeric_spec_with(amount.as_numeric(), spec)?;
            if sccp_registry_references_custody_asset(self.sccp_registry.get(), &resolved_id) {
                return Err(InstructionExecutionError::InvariantViolation(
                    "SCCP custody can only be debited by verified native inbound settlement".into(),
                )
                .into());
            }
            let asset = self
                .assets
                .get_mut(&resolved_id)
                .ok_or_else(|| FindError::Asset(resolved_id.clone().into()))?;
            let quantity: &mut Quantity = &mut *asset;
            assert_numeric_spec_with(quantity.as_numeric(), spec)?;
            let candidate = quantity
                .checked_sub(amount)
                .map_err(|_| MathError::NotEnoughQuantity)?;
            assert_numeric_spec_with(candidate.as_numeric(), spec)?;
            *quantity = candidate;
            if (**asset).is_zero() {
                assert!(self.remove_asset_and_metadata(&resolved_id).is_some());
            }
            Ok(())
        }

        /// Validate an exact-id numeric transfer and compute its complete balance transcript.
        ///
        /// This is read-only; both ids must already be canonicalized for their intended scopes.
        pub(crate) fn precheck_numeric_asset_transfer_delta_exact(
            &self,
            source_id: &AssetId,
            destination_id: &AssetId,
            amount: &Quantity,
        ) -> Result<TransferDeltaTranscript, Error> {
            if source_id.definition() != destination_id.definition() {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "prechecked transfer source definition {} does not match destination definition {}",
                        source_id.definition(),
                        destination_id.definition()
                    )
                    .into(),
                ));
            }
            if !amount.is_zero() {
                self.ensure_numeric_asset_transfer_availability(
                    source_id,
                    amount.clone(),
                    AssetTransferDirection::Outgoing,
                )?;
                self.ensure_numeric_asset_transfer_availability(
                    destination_id,
                    amount.clone(),
                    AssetTransferDirection::Incoming,
                )?;
            }
            let source_spec = self.asset_definition(source_id.definition())?.spec();
            assert_numeric_spec_with(amount.as_numeric(), source_spec)?;
            let source_current = self
                .assets
                .get(source_id)
                .ok_or_else(|| FindError::Asset(source_id.clone().into()))?
                .as_ref()
                .clone();
            assert_numeric_spec_with(source_current.as_numeric(), source_spec)?;
            let from_balance_after = source_current
                .checked_sub(amount)
                .map_err(|_| MathError::NotEnoughQuantity)?;
            self.account(destination_id.account())?;
            let to_balance_before = if source_id == destination_id {
                from_balance_after.clone()
            } else {
                self.assets
                    .get(destination_id)
                    .map(|value| value.as_ref().clone())
                    .unwrap_or_else(Quantity::zero)
            };
            assert_numeric_spec_with(to_balance_before.as_numeric(), source_spec)?;
            let to_balance_after = to_balance_before
                .checked_add(amount)
                .map_err(|_| MathError::Overflow)?;
            assert_numeric_spec_with(to_balance_after.as_numeric(), source_spec)?;
            self.ensure_numeric_asset_holding_limit(destination_id, &to_balance_after)?;

            Ok(TransferDeltaTranscript {
                from_account: source_id.account().clone(),
                to_account: destination_id.account().clone(),
                asset_definition: source_id.definition().clone(),
                amount: amount.clone(),
                from_balance_before: source_current,
                from_balance_after,
                to_balance_before,
                to_balance_after,
                from_smt_witness: TransferSmtWitness::default(),
                to_smt_witness: TransferSmtWitness::default(),
            })
        }

        fn apply_prechecked_numeric_asset_transfer_delta_exact(
            &mut self,
            source_id: &AssetId,
            destination_id: &AssetId,
            delta: &TransferDeltaTranscript,
        ) -> Result<(), Error> {
            if source_id == destination_id {
                let asset = self
                    .assets
                    .get_mut(source_id)
                    .expect("prechecked transfer source must remain present");
                **asset = delta.to_balance_after.clone();
                if !delta.to_balance_after.is_zero() {
                    self.track_nonzero_asset_holder(destination_id);
                }
                return Ok(());
            }

            // Perform the only fallible mutation before touching the source. The precheck above
            // has already validated the destination account, definition, existing/default value,
            // and post-balance. Once this succeeds, every remaining operation is an infallible
            // update of keys held under this exclusive transaction overlay.
            if self.assets.get(destination_id).is_none() {
                self.asset_or_insert_exact(destination_id, Quantity::zero())?;
            }
            {
                let asset = self
                    .assets
                    .get_mut(source_id)
                    .expect("prechecked transfer source must remain present");
                **asset = delta.from_balance_after.clone();
            }
            if delta.from_balance_after.is_zero() {
                assert!(self.remove_asset_and_metadata(source_id).is_some());
            }

            {
                let dst = self
                    .assets
                    .get_mut(destination_id)
                    .expect("prechecked transfer destination must be present");
                **dst = delta.to_balance_after.clone();
            }
            if !delta.to_balance_after.is_zero() {
                self.track_nonzero_asset_holder(destination_id);
            }

            Ok(())
        }

        /// Validate a numeric credit after canonicalizing the balance id for the current scope.
        ///
        /// Returns the canonical balance id and its post-credit value without mutating state.
        pub(crate) fn precheck_numeric_asset_credit(
            &self,
            id: &AssetId,
            amount: &Quantity,
        ) -> Result<(AssetId, Quantity), Error> {
            let resolved_id = self.resolve_asset_id_for_current_scope(id)?;
            let candidate = self.precheck_numeric_asset_credit_exact(&resolved_id, amount)?;
            Ok((resolved_id, candidate))
        }

        /// Validate a numeric credit for an already-canonicalized exact balance id.
        ///
        /// Returns the post-credit value without mutating state. Callers using this exact-id
        /// variant must preserve the balance scope selected by the path that produced `id`.
        pub(crate) fn precheck_numeric_asset_credit_exact(
            &self,
            id: &AssetId,
            amount: &Quantity,
        ) -> Result<Quantity, Error> {
            self.account(id.account())?;
            let spec = self.asset_definition(id.definition())?.spec();
            assert_numeric_spec_with(amount.as_numeric(), spec)?;
            let current = self
                .assets
                .get(id)
                .map(|value| value.as_ref().clone())
                .unwrap_or_else(Quantity::zero);
            assert_numeric_spec_with(current.as_numeric(), spec)?;
            let candidate = current
                .checked_add(amount)
                .map_err(|_| MathError::Overflow)?;
            assert_numeric_spec_with(candidate.as_numeric(), spec)?;
            self.ensure_numeric_asset_holding_limit(id, &candidate)?;
            Ok(candidate)
        }

        fn apply_prechecked_numeric_asset_credit_exact(
            &mut self,
            id: &AssetId,
            candidate: Quantity,
        ) -> Result<(), Error> {
            let is_nonzero = {
                let dst = self.asset_or_insert_exact(id, Quantity::zero())?;
                let quantity: &mut Quantity = &mut *dst;
                *quantity = candidate;
                !quantity.is_zero()
            };
            if is_nonzero {
                self.track_nonzero_asset_holder(id);
            }
            Ok(())
        }

        /// Increase an already-canonicalized exact numeric balance, creating it if missing.
        ///
        /// This validates the complete post-credit balance before mutation and assigns that
        /// precomputed value. It does not emit an `Added` event; callers remain responsible for
        /// balance-change event emission.
        #[cfg(test)]
        pub(crate) fn deposit_numeric_asset_exact(
            &mut self,
            id: &AssetId,
            amount: &Quantity,
        ) -> Result<(), Error> {
            let candidate = self.precheck_numeric_asset_credit_exact(id, amount)?;
            self.apply_prechecked_numeric_asset_credit_exact(id, candidate)
        }

        /// Increase a numeric asset balance, creating it if missing.
        ///
        /// The balance id is canonicalized for the current scope before applying the exact
        /// checked credit. This does not emit an `Added` event; callers remain responsible for
        /// balance-change event emission.
        pub(crate) fn deposit_numeric_asset(
            &mut self,
            id: &AssetId,
            amount: &Quantity,
        ) -> Result<(), Error> {
            let (resolved_id, candidate) = self.precheck_numeric_asset_credit(id, amount)?;
            self.apply_prechecked_numeric_asset_credit_exact(&resolved_id, candidate)
        }

        /// Atomically move an exact numeric amount without emitting transfer events.
        ///
        /// The complete source and destination state is prevalidated before either
        /// balance changes, so callers cannot observe a partial debit or credit.
        pub(crate) fn transfer_numeric_asset_exact(
            &mut self,
            source_id: &AssetId,
            destination_id: &AssetId,
            amount: &Quantity,
        ) -> Result<(), Error> {
            let source_id = self.resolve_asset_id_for_current_scope(source_id)?;
            let destination_id = self.resolve_asset_id_for_current_scope(destination_id)?;
            if sccp_registry_references_custody_asset(self.sccp_registry.get(), &source_id) {
                return Err(InstructionExecutionError::InvariantViolation(
                    "SCCP custody can only be debited by verified native inbound settlement".into(),
                )
                .into());
            }
            let delta = self.precheck_numeric_asset_transfer_delta_exact(
                &source_id,
                &destination_id,
                amount,
            )?;
            self.apply_prechecked_numeric_asset_transfer_delta_exact(
                &source_id,
                &destination_id,
                &delta,
            )
        }

        fn ensure_numeric_asset_holding_limit(
            &self,
            asset_id: &AssetId,
            candidate: &Quantity,
        ) -> Result<(), Error> {
            let account = self.account(asset_id.account())?;
            let store =
                load_asset_transfer_control_store_from_account(account.id(), account.metadata())?;
            let Some(limit) = store
                .find(asset_id.definition())
                .and_then(|record| record.holding_limit.as_ref())
            else {
                return Ok(());
            };
            if candidate > limit {
                return Err(InstructionExecutionError::AssetTransferAdmission(
                    AssetTransferAdmissionError::HoldingLimitExceeded(
                        format!(
                            "account {} balance for {} would be {}, above {}",
                            asset_id.account(),
                            asset_id.definition(),
                            candidate,
                            limit
                        )
                        .into(),
                    ),
                ));
            }
            Ok(())
        }

        fn ensure_numeric_asset_transfer_availability(
            &self,
            asset_id: &AssetId,
            amount: Quantity,
            direction: AssetTransferDirection,
        ) -> Result<(), Error> {
            if amount.is_zero() {
                return Ok(());
            }
            let account = self.account(asset_id.account())?;
            let store =
                load_asset_transfer_control_store_from_account(account.id(), account.metadata())?;
            let Some(record) = store.find(asset_id.definition()) else {
                return Ok(());
            };
            let enabled = match direction {
                AssetTransferDirection::Incoming => record.incoming_availability.is_enabled(),
                AssetTransferDirection::Outgoing => record.outgoing_availability.is_enabled(),
            };
            if enabled {
                return Ok(());
            }
            let detail = format!(
                "account {} on asset definition {} at availability revision {}",
                asset_id.account(),
                asset_id.definition(),
                record.availability_revision
            )
            .into();
            let admission = match direction {
                AssetTransferDirection::Incoming => {
                    AssetTransferAdmissionError::IncomingDisabled(detail)
                }
                AssetTransferDirection::Outgoing => {
                    AssetTransferAdmissionError::OutgoingDisabled(detail)
                }
            };
            Err(InstructionExecutionError::AssetTransferAdmission(admission).into())
        }
    }

    #[derive(Clone, Copy)]
    enum AssetTransferDirection {
        Incoming,
        Outgoing,
    }

    /// Assert that `object` matches the provided `asset_spec`.
    pub(crate) fn assert_numeric_spec_with(
        object: &Numeric,
        asset_spec: NumericSpec,
    ) -> Result<NumericSpec, Error> {
        let object_spec = NumericSpec::fractional(object.scale());
        asset_spec.check(object).map_err(|_| {
            TypeError::from(Mismatch {
                expected: asset_spec,
                actual: object_spec,
            })
        })?;
        Ok(asset_spec)
    }

    fn ensure_transparent_allowed(
        state_transaction: &StateTransaction<'_, '_>,
        asset_def_id: &AssetDefinitionId,
        violation_message: &'static str,
    ) -> Result<(), Error> {
        let policy_mode = state_transaction
            .world
            .asset_definition(asset_def_id)
            .map_err(Error::from)?
            .confidential_policy()
            .effective_mode(state_transaction.block_height());
        if matches!(policy_mode, ConfidentialPolicyMode::ShieldedOnly) {
            return Err(InstructionExecutionError::InvariantViolation(
                violation_message.into(),
            ));
        }
        Ok(())
    }

    fn ensure_not_offline_escrow_source(
        state_transaction: &StateTransaction<'_, '_>,
        source_id: &AssetId,
    ) -> Result<(), Error> {
        if crate::smartcontracts::isi::offline::is_offline_escrow_source_asset(
            state_transaction,
            source_id,
        )? {
            return Err(InstructionExecutionError::InvariantViolation(
                "direct transfer from offline escrow account is not allowed; use offline settlement instructions".into(),
            ));
        }
        Ok(())
    }

    fn ensure_not_native_escrow_source(
        state_transaction: &StateTransaction<'_, '_>,
        source_id: &AssetId,
    ) -> Result<(), Error> {
        if crate::smartcontracts::isi::escrow::is_native_escrow_custody_asset(
            state_transaction,
            source_id,
        )? {
            return Err(InstructionExecutionError::InvariantViolation(
                "direct debit from native escrow custody account is not allowed; use escrow instructions".into(),
            ));
        }
        Ok(())
    }

    static ASSET_ISSUER_POLICY_KEY: LazyLock<Name> = LazyLock::new(|| {
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY
            .parse()
            .expect("asset issuer usage policy metadata key must be a valid Name")
    });

    static DOMAIN_ASSET_POLICY_KEY: LazyLock<Name> = LazyLock::new(|| {
        DOMAIN_ASSET_USAGE_POLICY_METADATA_KEY
            .parse()
            .expect("domain asset usage policy metadata key must be a valid Name")
    });

    static ASSET_TRANSFER_CONTROL_KEY: LazyLock<Name> = LazyLock::new(|| {
        ASSET_TRANSFER_CONTROL_METADATA_KEY
            .parse()
            .expect("asset transfer control metadata key must be a valid Name")
    });

    fn load_asset_transfer_control_store_from_account(
        account_id: &AccountId,
        metadata: &Metadata,
    ) -> Result<AssetTransferControlStoreV1, Error> {
        let Some(raw) = metadata.get(&*ASSET_TRANSFER_CONTROL_KEY) else {
            return Ok(AssetTransferControlStoreV1::default());
        };
        raw.try_into_any_norito::<AssetTransferControlStoreV1>()
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "invalid account metadata `{}` on {}: {err}",
                        ASSET_TRANSFER_CONTROL_METADATA_KEY, account_id
                    )
                    .into(),
                )
            })
    }

    fn load_asset_transfer_control_store(
        state_transaction: &StateTransaction<'_, '_>,
        account_id: &AccountId,
    ) -> Result<AssetTransferControlStoreV1, Error> {
        let account = state_transaction.world.account(account_id)?;
        load_asset_transfer_control_store_from_account(account.id(), account.metadata())
    }

    fn persist_asset_transfer_control_store(
        state_transaction: &mut StateTransaction<'_, '_>,
        account_id: &AccountId,
        store: &AssetTransferControlStoreV1,
    ) -> Result<(), Error> {
        let account = state_transaction.world.account_mut(account_id)?;
        if store.controls.is_empty() {
            if let Some(value) = account.remove(&*ASSET_TRANSFER_CONTROL_KEY) {
                state_transaction
                    .world
                    .emit_events(Some(AccountEvent::MetadataRemoved(MetadataChanged {
                        target: account_id.clone(),
                        key: ASSET_TRANSFER_CONTROL_KEY.clone(),
                        value,
                    })));
            }
            return Ok(());
        }

        let value = Json::new(store.clone());
        account.insert(ASSET_TRANSFER_CONTROL_KEY.clone(), value.clone());
        state_transaction
            .world
            .emit_events(Some(AccountEvent::MetadataInserted(MetadataChanged {
                target: account_id.clone(),
                key: ASSET_TRANSFER_CONTROL_KEY.clone(),
                value,
            })));
        Ok(())
    }

    #[derive(Clone, Copy)]
    enum TransferControlCapability {
        Availability,
        DailyLimit,
        HoldingLimit,
        OwnerOnly,
    }

    fn ensure_asset_transfer_control_authority(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        account_id: &AccountId,
        asset_definition_id: &AssetDefinitionId,
        capability: TransferControlCapability,
    ) -> Result<(), Error> {
        if state_transaction._curr_block.is_genesis() {
            return Ok(());
        }
        let owner = state_transaction
            .world
            .asset_definition(asset_definition_id)?
            .owned_by()
            .clone();
        if owner == *authority {
            return Ok(());
        }
        let required: Option<Permission> = match capability {
            TransferControlCapability::Availability => Some(
                iroha_executor_data_model::permission::asset::CanSetAssetTransferAvailability {
                    account: account_id.clone(),
                    asset_definition: asset_definition_id.clone(),
                }
                .into(),
            ),
            TransferControlCapability::DailyLimit => {
                let account = state_transaction.world.account(account_id)?;
                let account_label = account.label().ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        format!(
                            "transfer-control target account {account_id} has no canonical on-chain alias label"
                        )
                        .into(),
                    )
                })?;
                if crate::sns::resolve_active_account_alias(
                    &state_transaction.world,
                    &state_transaction.nexus.dataspace_catalog,
                    account_label,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .as_ref()
                    != Some(account_id)
                {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!(
                            "transfer-control target account {account_id} has no strictly active alias binding"
                        )
                        .into(),
                    )
                    .into());
                }
                let account_domain = account_label.domain.as_ref().cloned().ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        format!(
                            "transfer-control target account {account_id} has no canonical on-chain domain label"
                        )
                        .into(),
                    )
                })?;
                Some(
                    iroha_executor_data_model::permission::asset::CanSetAssetTransferDailyLimit {
                        asset_definition: asset_definition_id.clone(),
                        account_domain,
                        account_dataspace: account_label.dataspace,
                    }
                    .into(),
                )
            }
            TransferControlCapability::HoldingLimit => Some(
                iroha_executor_data_model::permission::asset::CanSetAssetHoldingLimit {
                    account: account_id.clone(),
                    asset_definition: asset_definition_id.clone(),
                }
                .into(),
            ),
            TransferControlCapability::OwnerOnly => None,
        };
        if required.as_ref().is_some_and(|required| {
            state_transaction
                .world
                .account_permissions_iter(authority)
                .is_ok_and(|permissions| permissions.into_iter().any(|actual| actual == required))
                || state_transaction
                    .world
                    .account_roles_iter(authority)
                    .any(|role_id| {
                        state_transaction
                            .world
                            .roles
                            .get(role_id)
                            .is_some_and(|role| role.permissions().any(|actual| actual == required))
                    })
        }) {
            return Ok(());
        }
        let required_scope = match capability {
            TransferControlCapability::Availability | TransferControlCapability::HoldingLimit => {
                "exact account-and-asset"
            }
            TransferControlCapability::DailyLimit => "account-domain-and-dataspace",
            TransferControlCapability::OwnerOnly => "asset-owner",
        };
        Err(InstructionExecutionError::InvariantViolation(
            format!(
                "account {authority} lacks the required {required_scope} transfer-control permission for {account_id} and {asset_definition_id}; owner is {owner}"
            )
            .into(),
        ))
    }

    fn canonicalize_asset_transfer_limits(
        limits: Vec<AssetTransferLimit>,
    ) -> Result<Vec<AssetTransferLimit>, Error> {
        let mut by_window = BTreeMap::<AssetTransferControlWindow, Option<Quantity>>::new();
        for limit in limits {
            if by_window.insert(limit.window, limit.cap_amount).is_some() {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("duplicate asset transfer limit window {}", limit.window).into(),
                ));
            }
        }
        Ok(by_window
            .into_iter()
            .filter_map(|(window, cap_amount)| {
                cap_amount.map(|cap_amount| AssetTransferLimit {
                    window,
                    cap_amount: Some(cap_amount),
                })
            })
            .collect())
    }

    fn bucket_start_ms(window: AssetTransferControlWindow, now_ms: u64) -> Result<u64, Error> {
        let now = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!("invalid block timestamp for asset transfer controls: {err}").into(),
                )
            })?;
        let date = now.date();
        let start_date = match window {
            AssetTransferControlWindow::Day => date,
            AssetTransferControlWindow::Week => {
                let offset = i64::from(date.weekday().number_days_from_monday());
                date.checked_sub(time::Duration::days(offset))
                    .ok_or_else(|| {
                        InstructionExecutionError::InvariantViolation(
                            "failed to compute UTC week bucket start".into(),
                        )
                    })?
            }
            AssetTransferControlWindow::Month => Date::from_calendar_date(
                date.year(),
                Month::try_from(u8::from(date.month())).map_err(|err| {
                    InstructionExecutionError::InvariantViolation(
                        format!("failed to compute UTC month bucket start: {err}").into(),
                    )
                })?,
                1,
            )
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!("failed to compute UTC month bucket start: {err}").into(),
                )
            })?,
        };
        let start = PrimitiveDateTime::new(start_date, WallClockTime::MIDNIGHT).assume_utc();
        u64::try_from(start.unix_timestamp_nanos() / 1_000_000).map_err(|_| {
            InstructionExecutionError::InvariantViolation(
                "bucket start timestamp exceeds supported range".into(),
            )
        })
    }

    fn active_control_record(
        state_transaction: &StateTransaction<'_, '_>,
        account_id: &AccountId,
        asset_definition_id: &AssetDefinitionId,
    ) -> Result<Option<AssetTransferControlRecord>, Error> {
        let store = load_asset_transfer_control_store(state_transaction, account_id)?;
        Ok(store.find(asset_definition_id).cloned())
    }

    /// Persist the active outbound transfer-control record for an account.
    pub(crate) fn update_control_record(
        state_transaction: &mut StateTransaction<'_, '_>,
        account_id: &AccountId,
        record: AssetTransferControlRecord,
    ) -> Result<(), Error> {
        let mut store = load_asset_transfer_control_store(state_transaction, account_id)?;
        if record.is_empty() {
            store.remove(&record.asset_definition_id);
        } else {
            store.upsert(record);
        }
        persist_asset_transfer_control_store(state_transaction, account_id, &store)
    }

    /// Validate outbound transfer controls and return the record update to persist on success.
    pub(crate) fn prepare_outbound_asset_transfer_control_update(
        state_transaction: &StateTransaction<'_, '_>,
        source_id: &AssetId,
        amount: &Quantity,
    ) -> Result<Option<AssetTransferControlRecord>, Error> {
        let Some(mut record) = active_control_record(
            state_transaction,
            source_id.account(),
            source_id.definition(),
        )?
        else {
            return Ok(None);
        };

        if record.blacklisted {
            return Err(InstructionExecutionError::AssetTransferAdmission(
                AssetTransferAdmissionError::Blacklisted(
                    format!(
                        "account {} on asset definition {}",
                        source_id.account(),
                        source_id.definition()
                    )
                    .into(),
                ),
            ));
        }

        let now_ms = state_transaction.block_unix_timestamp_ms();
        let mut current_usages =
            BTreeMap::<AssetTransferControlWindow, AssetTransferUsageBucket>::new();
        for usage in record.usages.iter().cloned() {
            current_usages.insert(usage.window, usage);
        }

        let mut next_usages = Vec::new();
        for limit in record.limits.iter().filter_map(|limit| {
            limit
                .cap_amount
                .clone()
                .map(|cap_amount| (limit.window, cap_amount))
        }) {
            let (window, cap_amount) = limit;
            let bucket_start = bucket_start_ms(window, now_ms)?;
            let spent_before = current_usages
                .remove(&window)
                .filter(|usage| usage.bucket_start_ms == bucket_start)
                .map(|usage| usage.spent_amount)
                .unwrap_or_else(Quantity::zero);
            let spent_after = spent_before
                .checked_add(amount)
                .map_err(|_| MathError::Overflow)?;
            if spent_after > cap_amount {
                return Err(InstructionExecutionError::AssetTransferAdmission(
                    AssetTransferAdmissionError::PolicyRejected(
                        format!(
                            "outbound transfer cap exceeded for {} on {} {} bucket: {} + {} > {}",
                            source_id.account(),
                            source_id.definition(),
                            window.as_str(),
                            spent_before,
                            amount,
                            cap_amount
                        )
                        .into(),
                    ),
                ));
            }
            next_usages.push(AssetTransferUsageBucket {
                window,
                bucket_start_ms: bucket_start,
                spent_amount: spent_after,
            });
        }

        record.usages = next_usages;
        record.updated_at_ms = Some(now_ms);
        Ok(Some(record))
    }

    fn load_issuer_usage_policy(
        definition: &AssetDefinition,
    ) -> Result<AssetIssuerUsagePolicyV1, Error> {
        let Some(raw) = definition.metadata().get(&*ASSET_ISSUER_POLICY_KEY) else {
            return Ok(AssetIssuerUsagePolicyV1::default());
        };
        raw.try_into_any_norito::<AssetIssuerUsagePolicyV1>()
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "invalid metadata `{}` on asset definition {}: {err}",
                        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY,
                        definition.id()
                    )
                    .into(),
                )
            })
    }

    fn load_domain_usage_policy(domain: &Domain) -> Result<DomainAssetUsagePolicyV1, Error> {
        let Some(raw) = domain.metadata().get(&*DOMAIN_ASSET_POLICY_KEY) else {
            return Ok(DomainAssetUsagePolicyV1::default());
        };
        raw.try_into_any_norito::<DomainAssetUsagePolicyV1>()
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "invalid metadata `{}` on domain {}: {err}",
                        DOMAIN_ASSET_USAGE_POLICY_METADATA_KEY,
                        domain.id()
                    )
                    .into(),
                )
            })
    }

    fn ensure_domain_binding_allows_asset(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
        subject: &AccountId,
        binding: &AssetSubjectBindingV1,
    ) -> Result<(), Error> {
        if binding.allowed_domains.is_empty() {
            return Ok(());
        }

        let alias_domains: BTreeSet<_> = state_transaction
            .world
            .bound_account_aliases(subject)
            .into_iter()
            .filter(|alias| {
                crate::sns::resolve_active_account_alias(
                    &state_transaction.world,
                    &state_transaction.nexus.dataspace_catalog,
                    alias,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .as_ref()
                    == Some(subject)
            })
            .filter_map(|alias| {
                alias
                    .domain_id(&state_transaction.nexus.dataspace_catalog)
                    .expect("bound account alias dataspace must exist in catalog")
            })
            .collect();

        let matching_domains = binding
            .allowed_domains
            .iter()
            .filter(|domain_id| alias_domains.contains(*domain_id));
        let mut matched_any = false;
        let mut denied_domains = Vec::new();
        for domain_id in matching_domains {
            matched_any = true;
            let domain = state_transaction
                .world
                .domain(domain_id)
                .map_err(Error::from)?;
            let domain_policy = load_domain_usage_policy(domain)?;
            if domain_policy.allows(definition_id) {
                return Ok(());
            }
            denied_domains.push(domain_id.to_string());
        }

        if !matched_any {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "asset subject binding requires account {subject} to hold an alias in at least one allowed domain for asset definition {definition_id}"
                )
                .into(),
            ));
        }

        Err(InstructionExecutionError::InvariantViolation(
            format!(
                "domain policy for matched domains [{}] denies usage of asset definition {definition_id}",
                denied_domains.join(", ")
            )
            .into(),
        ))
    }

    fn ensure_dataspace_binding_allows_asset(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
        subject: &AccountId,
        amount: Option<&Quantity>,
        dataspace: Option<DataSpaceId>,
        binding: &AssetSubjectBindingV1,
    ) -> Result<(), Error> {
        if binding.allowed_dataspaces.is_empty() {
            return Ok(());
        }

        let current_dataspace = dataspace
            .or(state_transaction.current_dataspace_id)
            .or(state_transaction.world.current_dataspace_id)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "asset subject binding for {subject} requires dataspace context for {definition_id}"
                    )
                    .into(),
                )
            })?;

        if !binding.allows_dataspace(current_dataspace) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "asset subject binding for {subject} does not allow dataspace {}",
                    current_dataspace.as_u64()
                )
                .into(),
            ));
        }

        let account = state_transaction
            .world
            .account(subject)
            .map_err(Error::from)?;
        let uaid = account.value().uaid().copied().ok_or_else(|| {
            InstructionExecutionError::InvariantViolation(
                format!(
                    "asset subject binding for {subject} requires a UAID for dataspace policy checks"
                )
                .into(),
            )
        })?;

        let manifest_record = state_transaction
            .world
            .space_directory_manifests
            .get(&uaid)
            .and_then(|set| set.get(&current_dataspace))
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "missing Space Directory manifest for UAID {uaid} in dataspace {}",
                        current_dataspace.as_u64()
                    )
                    .into(),
                )
            })?;

        if !manifest_record.is_active() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "inactive Space Directory manifest for UAID {uaid} in dataspace {}",
                    current_dataspace.as_u64()
                )
                .into(),
            ));
        }

        let request = CapabilityRequest::new(
            current_dataspace,
            None,
            None,
            Some(definition_id),
            None,
            amount.cloned(),
            state_transaction.block_height(),
        );
        match manifest_record.manifest.evaluate(&request) {
            ManifestVerdict::Allowed(_) => Ok(()),
            ManifestVerdict::Denied(reason) => Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "dataspace policy denied asset definition {definition_id} for account {subject} in dataspace {}: {reason:?}",
                    current_dataspace.as_u64()
                )
                .into(),
            )),
        }
    }

    fn ensure_subject_usage_policy(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
        policy: &AssetIssuerUsagePolicyV1,
        subject: &AccountId,
        amount: Option<&Quantity>,
        dataspace: Option<DataSpaceId>,
    ) -> Result<(), Error> {
        let binding = policy.binding_for(subject);
        if policy.require_subject_binding && binding.is_none() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "asset definition {definition_id} requires explicit subject binding for account {subject}"
                )
                .into(),
            ));
        }
        let Some(binding) = binding else {
            return Ok(());
        };

        ensure_domain_binding_allows_asset(state_transaction, definition_id, subject, binding)?;
        ensure_dataspace_binding_allows_asset(
            state_transaction,
            definition_id,
            subject,
            amount,
            dataspace,
            binding,
        )?;
        Ok(())
    }

    #[allow(single_use_lifetimes)]
    fn ensure_usage_policy_for_accounts<'a>(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
        participants: impl IntoIterator<Item = (&'a AccountId, Option<DataSpaceId>)>,
        amount: Option<&Quantity>,
    ) -> Result<(), Error> {
        let definition = state_transaction
            .world
            .asset_definition(definition_id)
            .map_err(Error::from)?;
        let policy = load_issuer_usage_policy(&definition)?;
        for (subject, dataspace) in participants {
            ensure_subject_usage_policy(
                state_transaction,
                definition_id,
                &policy,
                subject,
                amount,
                dataspace,
            )?;
        }
        Ok(())
    }

    fn asset_id_dataspace_hint(
        state_transaction: &StateTransaction<'_, '_>,
        asset_id: &AssetId,
    ) -> Option<DataSpaceId> {
        match asset_id.scope() {
            iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace) => Some(*dataspace),
            iroha_data_model::asset::AssetBalanceScope::Global => state_transaction
                .current_dataspace_id
                .or(state_transaction.world.current_dataspace_id),
        }
    }

    pub(crate) fn unique_account_dataspace_hint(
        state_transaction: &StateTransaction<'_, '_>,
        account_id: &AccountId,
    ) -> Result<Option<DataSpaceId>, Error> {
        state_transaction.world.account(account_id)?;
        let mut linked_dataspaces: BTreeSet<_> = state_transaction
            .world
            .bound_account_aliases(account_id)
            .into_iter()
            .filter(|alias| {
                crate::sns::resolve_active_account_alias(
                    &state_transaction.world,
                    &state_transaction.nexus.dataspace_catalog,
                    alias,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .as_ref()
                    == Some(account_id)
            })
            .map(|alias| alias.dataspace)
            .filter(|dataspace| *dataspace != DataSpaceId::UNIVERSAL)
            .collect();
        if let Ok(account) = state_transaction.world.account(account_id)
            && let Some(uaid) = account.as_ref().uaid().copied()
            && let Some(bindings) = state_transaction.world.uaid_dataspaces.get(&uaid)
        {
            linked_dataspaces.extend(bindings.iter().filter_map(|(dataspace, accounts)| {
                (*dataspace != DataSpaceId::UNIVERSAL && accounts.contains(account_id))
                    .then_some(*dataspace)
            }));
        }

        let mut dataspaces = linked_dataspaces.into_iter();
        let first = dataspaces.next();
        if let (Some(first), Some(second)) = (first, dataspaces.next()) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "account {account_id} is bound to multiple dataspaces ({} and {}); use an explicit dataspace-scoped asset id for transparent cross-dataspace asset use",
                    first.as_u64(),
                    second.as_u64()
                )
                .into(),
            ));
        }
        Ok(first)
    }

    fn transfer_source_dataspace_hint(
        state_transaction: &StateTransaction<'_, '_>,
        source_id: &AssetId,
    ) -> Result<Option<DataSpaceId>, Error> {
        let route_dataspace = state_transaction
            .current_dataspace_id
            .or(state_transaction.world.current_dataspace_id);
        if let iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace) = source_id.scope()
        {
            if let Some(route_dataspace) = route_dataspace
                && route_dataspace != DataSpaceId::UNIVERSAL
                && route_dataspace != *dataspace
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    "source asset scope must match the non-universal execution dataspace".into(),
                ));
            }
            return Ok(Some(*dataspace));
        }
        if route_dataspace.is_some_and(|dataspace| dataspace != DataSpaceId::UNIVERSAL) {
            return Ok(route_dataspace);
        }
        if let Some(home_dataspace) =
            bare_restricted_asset_home_dataspace_hint(state_transaction, source_id)?
        {
            return Ok(Some(home_dataspace));
        }
        unique_account_dataspace_hint(state_transaction, source_id.account())
            .map(|hint| hint.or(route_dataspace))
    }

    fn transfer_destination_dataspace_hint(
        state_transaction: &StateTransaction<'_, '_>,
        destination_id: &AssetId,
    ) -> Result<Option<DataSpaceId>, Error> {
        let route_dataspace = state_transaction
            .current_dataspace_id
            .or(state_transaction.world.current_dataspace_id);
        if let iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace) =
            destination_id.scope()
        {
            if let Some(route_dataspace) = route_dataspace
                && route_dataspace != DataSpaceId::UNIVERSAL
                && route_dataspace != *dataspace
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    "destination asset scope must match the non-universal execution dataspace"
                        .into(),
                ));
            }
            return Ok(Some(*dataspace));
        }
        let hint = unique_account_dataspace_hint(state_transaction, destination_id.account())?;
        if let (Some(route_dataspace), Some(destination_dataspace)) = (route_dataspace, hint)
            && route_dataspace != DataSpaceId::UNIVERSAL
            && route_dataspace != destination_dataspace
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "destination account scope must match the non-universal execution dataspace".into(),
            ));
        }
        Ok(hint.or(route_dataspace))
    }

    fn dataspace_id_for_alias_segment(
        catalog: &DataSpaceCatalog,
        dataspace_alias: &str,
    ) -> Option<DataSpaceId> {
        if dataspace_alias.eq_ignore_ascii_case("universal") {
            return Some(DataSpaceId::UNIVERSAL);
        }
        catalog.by_alias(dataspace_alias).map(|entry| entry.id)
    }

    fn asset_definition_home_dataspace_id(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
    ) -> Option<DataSpaceId> {
        let dataspace_alias = state_transaction
            .world
            .asset_definition_alias_bindings
            .get(definition.id())
            .map(|binding| binding.alias.dataspace_segment().to_owned())
            .or_else(|| {
                definition
                    .alias()
                    .as_ref()
                    .map(|alias| alias.dataspace_segment().to_owned())
            })
            .or_else(|| {
                definition
                    .id()
                    .try_domain()
                    .map(|domain| domain.dataspace().as_ref().to_owned())
            });

        match dataspace_alias {
            Some(alias) => {
                dataspace_id_for_alias_segment(&state_transaction.nexus.dataspace_catalog, &alias)
            }
            None if definition.balance_scope_policy() == AssetBalancePolicy::Global => {
                Some(DataSpaceId::UNIVERSAL)
            }
            None => None,
        }
    }

    fn bare_restricted_asset_home_dataspace_hint(
        state_transaction: &StateTransaction<'_, '_>,
        asset_id: &AssetId,
    ) -> Result<Option<DataSpaceId>, Error> {
        if !matches!(
            asset_id.scope(),
            iroha_data_model::asset::AssetBalanceScope::Global
        ) {
            return Ok(None);
        }

        let definition = state_transaction
            .world
            .asset_definition(asset_id.definition())
            .map_err(Error::from)?;
        if definition.balance_scope_policy() != AssetBalancePolicy::DataspaceRestricted {
            return Ok(None);
        }

        Ok(
            asset_definition_home_dataspace_id(state_transaction, &definition)
                .filter(|dataspace| *dataspace != DataSpaceId::UNIVERSAL),
        )
    }

    fn ensure_global_asset_write_on_authoritative_route(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
        operation: &str,
    ) -> Result<(), Error> {
        let definition = state_transaction
            .world
            .asset_definition(definition_id)
            .map_err(Error::from)?;
        if definition.balance_scope_policy() != AssetBalancePolicy::Global {
            return Ok(());
        }

        let home_dataspace = asset_definition_home_dataspace_id(state_transaction, &definition)
            .unwrap_or(DataSpaceId::UNIVERSAL);
        let route_dataspace = state_transaction
            .current_dataspace_id
            .or(state_transaction.world.current_dataspace_id);

        if let Some(route_dataspace) = route_dataspace
            && route_dataspace != home_dataspace
            && route_dataspace != DataSpaceId::UNIVERSAL
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "global asset {definition_id} {operation} must execute on authoritative dataspace {} or the universal AMX coordinator; current route is {}",
                    home_dataspace.as_u64(),
                    route_dataspace.as_u64()
                )
                .into(),
            ));
        }

        Ok(())
    }

    /// Source-account guard to apply when validating a transparent numeric transfer.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum NumericAssetTransferSourcePolicy {
        /// Apply the same source guards as a user-submitted asset transfer.
        User,
        /// Permit debiting a recorded native escrow custody balance from escrow instructions.
        NativeEscrowCustody,
        /// Permit exactly one verified SCCP native inbound release from governed custody.
        SccpInboundSettlement,
        /// Permit a protocol-authorized debit from the isolated fee-sponsor custody account.
        FeeSponsorCustody,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum NumericAssetTransferScopePolicy {
        Ambient,
        ExplicitBilateral,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum NumericAssetTransferAuthorityPolicy {
        UserSource,
        ProtocolAuthorized,
    }

    fn ensure_user_numeric_asset_source_authority(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        source_id: &AssetId,
    ) -> Result<(), Error> {
        if source_id.account() == authority {
            return Ok(());
        }

        let exact_asset: Permission =
            iroha_executor_data_model::permission::asset::CanTransferAsset {
                asset: source_id.clone(),
            }
            .into();
        let exact_definition: Permission =
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition: source_id.definition().clone(),
            }
            .into();
        let has_required_permission =
            |actual: &Permission| actual == &exact_asset || actual == &exact_definition;

        let has_direct = state_transaction
            .world
            .account_permissions_iter(authority)
            .is_ok_and(|permissions| permissions.into_iter().any(has_required_permission));
        let has_role = state_transaction
            .world
            .account_roles_iter(authority)
            .any(|role_id| {
                state_transaction
                    .world
                    .roles
                    .get(role_id)
                    .is_some_and(|role| role.permissions().any(has_required_permission))
            });
        if has_direct || has_role {
            return Ok(());
        }

        Err(InstructionExecutionError::InvariantViolation(
            format!(
                "account {authority} lacks authority to transfer source asset {source_id}; require source ownership or an exact CanTransferAsset/CanTransferAssetWithDefinition permission"
            )
            .into(),
        )
        .into())
    }

    fn sccp_registry_references_custody_asset(
        registry: &iroha_data_model::bridge::SccpRegistryV1,
        asset_id: &AssetId,
    ) -> bool {
        registry.lanes.iter().any(|lane| {
            lane.routes.iter().any(|route| {
                route.settlement.asset_definition_id == *asset_id.definition()
                    && route.settlement.custody_account_id == *asset_id.account()
            })
        })
    }

    /// Return whether an asset is protected backing for any retained SCCP revision.
    pub(crate) fn is_sccp_custody_asset(
        state_transaction: &StateTransaction<'_, '_>,
        asset_id: &AssetId,
    ) -> bool {
        sccp_registry_references_custody_asset(
            state_transaction.world.sccp_registry.get(),
            asset_id,
        )
    }

    /// Return whether an account is referenced as custody by any retained SCCP revision.
    pub(crate) fn is_sccp_custody_account(
        state_transaction: &StateTransaction<'_, '_>,
        account_id: &AccountId,
    ) -> bool {
        state_transaction
            .world
            .sccp_registry
            .get()
            .lanes
            .iter()
            .flat_map(|lane| &lane.routes)
            .any(|route| route.settlement.custody_account_id == *account_id)
    }

    /// Return whether a definition is referenced by any retained SCCP revision.
    pub(crate) fn is_sccp_settlement_asset_definition(
        state_transaction: &StateTransaction<'_, '_>,
        definition_id: &AssetDefinitionId,
    ) -> bool {
        state_transaction
            .world
            .sccp_registry
            .get()
            .lanes
            .iter()
            .flat_map(|lane| &lane.routes)
            .any(|route| route.settlement.asset_definition_id == *definition_id)
    }

    fn ensure_not_sccp_custody_source(
        state_transaction: &StateTransaction<'_, '_>,
        source_id: &AssetId,
    ) -> Result<(), Error> {
        if is_sccp_custody_asset(state_transaction, source_id) {
            return Err(InstructionExecutionError::InvariantViolation(
                "SCCP custody can only be debited by verified native inbound settlement".into(),
            )
            .into());
        }
        Ok(())
    }

    struct PreparedNumericTransferPlan {
        source_id: AssetId,
        destination_id: AssetId,
        event_source_id: AssetId,
        event_destination_id: AssetId,
        amount: Quantity,
        control_update: Option<AssetTransferControlRecord>,
        numeric_spec: NumericSpec,
        normalized_scale: u32,
        normalized_amount: Option<u64>,
        prechecked_delta: TransferDeltaTranscript,
    }

    struct AppliedNumericTransfer {
        source_id: AssetId,
        destination_id: AssetId,
        amount: Quantity,
        delta: TransferDeltaTranscript,
    }

    impl PreparedNumericTransferPlan {
        fn prepare_user(
            state_transaction: &mut StateTransaction<'_, '_>,
            authority: &AccountId,
            event_source_id: AssetId,
            event_destination_id: AssetId,
            amount: Quantity,
        ) -> Result<Self, Error> {
            Self::prepare(
                state_transaction,
                authority,
                event_source_id,
                event_destination_id,
                amount,
                NumericAssetTransferScopePolicy::Ambient,
                NumericAssetTransferAuthorityPolicy::UserSource,
            )
        }

        fn prepare_explicit_bilateral(
            state_transaction: &mut StateTransaction<'_, '_>,
            authority: &AccountId,
            event_source_id: AssetId,
            event_destination_id: AssetId,
            amount: Quantity,
        ) -> Result<Self, Error> {
            Self::prepare(
                state_transaction,
                authority,
                event_source_id,
                event_destination_id,
                amount,
                NumericAssetTransferScopePolicy::ExplicitBilateral,
                NumericAssetTransferAuthorityPolicy::ProtocolAuthorized,
            )
        }

        fn prepare(
            state_transaction: &mut StateTransaction<'_, '_>,
            authority: &AccountId,
            event_source_id: AssetId,
            event_destination_id: AssetId,
            amount: Quantity,
            scope_policy: NumericAssetTransferScopePolicy,
            authority_policy: NumericAssetTransferAuthorityPolicy,
        ) -> Result<Self, Error> {
            // Reject no-op transfers before account admission, control usage, transcripts,
            // balances, or events can be staged.
            if amount.is_zero() {
                return Err(InstructionExecutionError::InvariantViolation(
                    "asset transfer amount must be non-zero".into(),
                )
                .into());
            }
            ensure_global_asset_write_on_authoritative_route(
                state_transaction,
                event_source_id.definition(),
                "transfer",
            )?;
            if authority_policy == NumericAssetTransferAuthorityPolicy::UserSource {
                let resolved_source_id = state_transaction
                    .world
                    .resolve_asset_id_for_current_scope(&event_source_id)?;
                ensure_user_numeric_asset_source_authority(
                    state_transaction,
                    authority,
                    &resolved_source_id,
                )?;
            }
            let control_update = prepare_outbound_asset_transfer_control_update(
                state_transaction,
                &event_source_id,
                &amount,
            )?;
            let _created = ensure_receiving_account(
                authority,
                event_destination_id.account(),
                Some((event_destination_id.definition(), &amount)),
                state_transaction,
            )?;
            let (source_id, destination_id) = ensure_numeric_asset_transfer_policies_with_scope(
                state_transaction,
                &event_source_id,
                &event_destination_id,
                &amount,
                NumericAssetTransferSourcePolicy::User,
                scope_policy,
            )?;
            let numeric_spec = state_transaction
                .numeric_spec_for(source_id.definition())
                .map_err(Error::from)?;
            debug_assert!(
                numeric_spec.check(amount.as_numeric()).is_ok(),
                "prepared numeric transfer amount must satisfy cached spec",
            );
            let normalized_scale = numeric_spec
                .scale()
                .unwrap_or_else(|| amount.as_numeric().scale());
            let normalized_amount =
                normalized_numeric_to_u64(amount.as_numeric(), normalized_scale);
            let prechecked_delta = state_transaction
                .world
                .precheck_numeric_asset_transfer_delta_exact(
                    &source_id,
                    &destination_id,
                    &amount,
                )?;

            Ok(Self {
                source_id,
                destination_id,
                event_source_id,
                event_destination_id,
                amount,
                control_update,
                numeric_spec,
                normalized_scale,
                normalized_amount,
                prechecked_delta,
            })
        }

        fn apply(
            self,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<AppliedNumericTransfer, Error> {
            debug_assert!(
                self.numeric_spec.check(self.amount.as_numeric()).is_ok(),
                "prepared numeric transfer amount must still satisfy cached spec",
            );
            debug_assert_eq!(
                self.normalized_amount,
                normalized_numeric_to_u64(self.amount.as_numeric(), self.normalized_scale),
                "prepared numeric transfer normalization must be stable",
            );
            state_transaction
                .world
                .apply_prechecked_numeric_asset_transfer_delta_exact(
                    &self.source_id,
                    &self.destination_id,
                    &self.prechecked_delta,
                )?;
            if let Some(record) = self.control_update {
                update_control_record(state_transaction, self.source_id.account(), record)?;
            }
            Ok(AppliedNumericTransfer {
                source_id: self.event_source_id,
                destination_id: self.event_destination_id,
                amount: self.amount,
                delta: self.prechecked_delta,
            })
        }

        fn apply_uncontrolled(
            self,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<AppliedNumericTransfer, Error> {
            debug_assert!(
                self.control_update.is_none(),
                "batch transfer fast path does not persist transfer-control usage updates",
            );
            debug_assert!(
                self.numeric_spec.check(self.amount.as_numeric()).is_ok(),
                "prepared numeric transfer amount must still satisfy cached spec",
            );
            debug_assert_eq!(
                self.normalized_amount,
                normalized_numeric_to_u64(self.amount.as_numeric(), self.normalized_scale),
                "prepared numeric transfer normalization must be stable",
            );
            state_transaction
                .world
                .apply_prechecked_numeric_asset_transfer_delta_exact(
                    &self.source_id,
                    &self.destination_id,
                    &self.prechecked_delta,
                )?;
            Ok(AppliedNumericTransfer {
                source_id: self.event_source_id,
                destination_id: self.event_destination_id,
                amount: self.amount,
                delta: self.prechecked_delta,
            })
        }
    }

    struct PreparedNumericTransferPair {
        source: PreparedNumericTransferPlan,
        destination: PreparedNumericTransferPlan,
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_authorized_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        source_id: AssetId,
        source_destination_id: AssetId,
        source_amount: Quantity,
        destination_source_id: AssetId,
        destination_id: AssetId,
        destination_amount: Quantity,
    ) -> Result<PreparedNumericTransferPair, Error> {
        let source = PreparedNumericTransferPlan::prepare_explicit_bilateral(
            state_transaction,
            submitting_authority,
            source_id,
            source_destination_id,
            source_amount,
        )?;
        let destination = PreparedNumericTransferPlan::prepare_explicit_bilateral(
            state_transaction,
            submitting_authority,
            destination_source_id,
            destination_id,
            destination_amount,
        )?;

        if source.source_id.definition() == destination.source_id.definition() {
            return Err(InstructionExecutionError::InvariantViolation(
                "atomic bilateral transfer legs must use distinct asset definitions".into(),
            ));
        }
        Ok(PreparedNumericTransferPair {
            source,
            destination,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_native_fx_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        source_id: AssetId,
        source_destination_id: AssetId,
        source_amount: Quantity,
        destination_source_id: AssetId,
        destination_id: AssetId,
        destination_amount: Quantity,
    ) -> Result<PreparedNumericTransferPair, Error> {
        if source_id.scope() != source_destination_id.scope()
            || destination_source_id.scope() != destination_id.scope()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "native FX transfer legs must preserve one explicit dataspace scope per leg".into(),
            ));
        }
        if matches!(source_id.scope(), AssetBalanceScope::Global)
            || matches!(destination_source_id.scope(), AssetBalanceScope::Global)
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "native FX transfer legs require explicit dataspace-scoped asset identifiers"
                    .into(),
            ));
        }

        prepare_authorized_numeric_asset_pair(
            state_transaction,
            submitting_authority,
            source_id,
            source_destination_id,
            source_amount,
            destination_source_id,
            destination_id,
            destination_amount,
        )
    }

    /// Validate two explicitly authorized bilateral legs through the ordinary
    /// transfer policy and transfer-control pipeline without mutating state.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn validate_authorized_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        first_source_id: AssetId,
        first_destination_id: AssetId,
        first_amount: Quantity,
        second_source_id: AssetId,
        second_destination_id: AssetId,
        second_amount: Quantity,
    ) -> Result<(), Error> {
        prepare_authorized_numeric_asset_pair(
            state_transaction,
            submitting_authority,
            first_source_id,
            first_destination_id,
            first_amount,
            second_source_id,
            second_destination_id,
            second_amount,
        )?;
        Ok(())
    }

    /// Atomically apply two explicitly authorized bilateral legs through the
    /// ordinary transfer policy, transfer-control, transcript, and event pipeline.
    ///
    /// Both legs are fully prepared before either balance changes. Distinct
    /// asset definitions make the two prechecked deltas independent.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_authorized_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        first_source_id: AssetId,
        first_destination_id: AssetId,
        first_amount: Quantity,
        second_source_id: AssetId,
        second_destination_id: AssetId,
        second_amount: Quantity,
    ) -> Result<(), Error> {
        state_transaction.require_transfer_transcript_identity("bilateral settlement transfer")?;
        let prepared = prepare_authorized_numeric_asset_pair(
            state_transaction,
            submitting_authority,
            first_source_id,
            first_destination_id,
            first_amount,
            second_source_id,
            second_destination_id,
            second_amount,
        )?;

        let first = prepared.source.apply(state_transaction)?;
        let second = prepared.destination.apply(state_transaction)?;
        state_transaction
            .record_transfer_transcripts(submitting_authority, vec![first.delta, second.delta])?;
        emit_numeric_asset_transfer_events(
            state_transaction,
            first.source_id,
            first.destination_id,
            first.amount,
        );
        emit_numeric_asset_transfer_events(
            state_transaction,
            second.source_id,
            second.destination_id,
            second.amount,
        );
        Ok(())
    }

    /// Validate both native FX legs through the ordinary transparent-transfer pipeline without
    /// mutating balances, controls, transcripts, or events.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn validate_native_fx_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        source_id: AssetId,
        source_destination_id: AssetId,
        source_amount: Quantity,
        destination_source_id: AssetId,
        destination_id: AssetId,
        destination_amount: Quantity,
    ) -> Result<(), Error> {
        prepare_native_fx_numeric_asset_pair(
            state_transaction,
            submitting_authority,
            source_id,
            source_destination_id,
            source_amount,
            destination_source_id,
            destination_id,
            destination_amount,
        )?;
        Ok(())
    }

    /// Apply both legs of a native FX corridor through the ordinary transparent-transfer
    /// policy, transfer-control, transcript, and event pipeline.
    ///
    /// Both legs are fully prepared before either balance changes. The caller must supply
    /// explicit dataspace-scoped asset identifiers so cross-dataspace settlement cannot fall
    /// back to account or route inference.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_native_fx_numeric_asset_pair(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        source_id: AssetId,
        source_destination_id: AssetId,
        source_amount: Quantity,
        destination_source_id: AssetId,
        destination_id: AssetId,
        destination_amount: Quantity,
    ) -> Result<(), Error> {
        state_transaction.require_transfer_transcript_identity("native FX transfer")?;
        let prepared = prepare_native_fx_numeric_asset_pair(
            state_transaction,
            submitting_authority,
            source_id,
            source_destination_id,
            source_amount,
            destination_source_id,
            destination_id,
            destination_amount,
        )?;

        // The policies require distinct asset definitions, so applying the first prechecked
        // delta cannot invalidate the second delta prepared from the same state snapshot.
        let source = prepared.source.apply(state_transaction)?;
        let destination = prepared.destination.apply(state_transaction)?;
        state_transaction.record_transfer_transcripts(
            submitting_authority,
            vec![source.delta, destination.delta],
        )?;
        let source_amount = source.amount;
        let destination_amount = destination.amount;

        emit_numeric_asset_transfer_events(
            state_transaction,
            source.source_id,
            source.destination_id,
            source_amount,
        );
        emit_numeric_asset_transfer_events(
            state_transaction,
            destination.source_id,
            destination.destination_id,
            destination_amount,
        );
        Ok(())
    }

    /// Emit the canonical balance deltas and one transfer-specific event for a
    /// successful transparent account-to-account movement.
    ///
    /// Keeping the paired payload here prevents consumers from having to infer
    /// a transfer by correlating independent `Removed` and `Added` events.
    pub(crate) fn emit_numeric_asset_transfer_events(
        state_transaction: &mut StateTransaction<'_, '_>,
        source: AssetId,
        destination: AssetId,
        amount: Quantity,
    ) {
        state_transaction.world.emit_events([
            AssetEvent::Removed(AssetChanged {
                asset: source.clone(),
                amount: amount.clone(),
            }),
            AssetEvent::Added(AssetChanged {
                asset: destination.clone(),
                amount: amount.clone(),
            }),
            AssetEvent::Transferred(AssetTransferred {
                source,
                destination,
                amount,
            }),
        ]);
    }

    /// Validate policy gates for a transparent numeric asset balance movement.
    pub(crate) fn ensure_numeric_asset_transfer_policies(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: &AssetId,
        destination_id: &AssetId,
        amount: &Quantity,
        source_policy: NumericAssetTransferSourcePolicy,
    ) -> Result<(AssetId, AssetId), Error> {
        ensure_numeric_asset_transfer_policies_with_scope(
            state_transaction,
            source_id,
            destination_id,
            amount,
            source_policy,
            NumericAssetTransferScopePolicy::Ambient,
        )
    }

    fn ensure_numeric_asset_transfer_policies_with_scope(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: &AssetId,
        destination_id: &AssetId,
        amount: &Quantity,
        source_policy: NumericAssetTransferSourcePolicy,
        scope_policy: NumericAssetTransferScopePolicy,
    ) -> Result<(AssetId, AssetId), Error> {
        ensure_global_asset_write_on_authoritative_route(
            state_transaction,
            source_id.definition(),
            "transfer",
        )?;
        let (source_id, destination_id) = match scope_policy {
            NumericAssetTransferScopePolicy::Ambient => {
                let source_dataspace =
                    transfer_source_dataspace_hint(state_transaction, source_id)?;
                let source_id = state_transaction
                    .world
                    .resolve_asset_id_for_scope_hint(source_id, source_dataspace)?;
                let destination_dataspace = match source_id.scope() {
                    iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace)
                        if *dataspace == DataSpaceId::UNIVERSAL =>
                    {
                        Some(DataSpaceId::UNIVERSAL)
                    }
                    iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace) => {
                        let hint =
                            transfer_destination_dataspace_hint(state_transaction, destination_id)?;
                        if matches!(
                            destination_id.scope(),
                            iroha_data_model::asset::AssetBalanceScope::Dataspace(_)
                        ) || hint.is_some_and(|hint| hint != DataSpaceId::UNIVERSAL)
                        {
                            hint
                        } else {
                            Some(*dataspace)
                        }
                    }
                    _ => transfer_destination_dataspace_hint(state_transaction, destination_id)?,
                };
                let destination_id = state_transaction
                    .world
                    .resolve_asset_id_for_scope_hint(destination_id, destination_dataspace)?;
                (source_id, destination_id)
            }
            NumericAssetTransferScopePolicy::ExplicitBilateral => {
                let definition = state_transaction
                    .world
                    .asset_definition(source_id.definition())
                    .map_err(Error::from)?;
                let explicit_dataspace = match definition.balance_scope_policy() {
                    AssetBalancePolicy::Global => None,
                    AssetBalancePolicy::DataspaceRestricted => {
                        let (
                            AssetBalanceScope::Dataspace(source_dataspace),
                            AssetBalanceScope::Dataspace(destination_dataspace),
                        ) = (source_id.scope(), destination_id.scope())
                        else {
                            return Err(InstructionExecutionError::InvariantViolation(
                                "bilateral settlement requires explicit dataspace scopes for restricted assets"
                                    .into(),
                            ));
                        };
                        if source_dataspace != destination_dataspace {
                            return Err(InstructionExecutionError::InvariantViolation(
                                "each bilateral settlement leg must preserve one exact balance scope"
                                    .into(),
                            ));
                        }
                        Some(*source_dataspace)
                    }
                };
                let source_id = state_transaction
                    .world
                    .resolve_asset_id_for_scope_hint(source_id, explicit_dataspace)?;
                let destination_id = state_transaction
                    .world
                    .resolve_asset_id_for_scope_hint(destination_id, explicit_dataspace)?;
                (source_id, destination_id)
            }
        };
        if source_id.definition() != destination_id.definition() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "asset transfer source definition {} does not match destination definition {}",
                    source_id.definition(),
                    destination_id.definition()
                )
                .into(),
            ));
        }

        let spec = state_transaction
            .numeric_spec_for(source_id.definition())
            .map_err(Error::from)?;
        assert_numeric_spec_with(amount.as_numeric(), spec)?;
        ensure_transparent_allowed(
            state_transaction,
            source_id.definition(),
            "transparent transfer not permitted by policy",
        )?;
        ensure_usage_policy_for_accounts(
            state_transaction,
            source_id.definition(),
            [
                (
                    source_id.account(),
                    asset_id_dataspace_hint(state_transaction, &source_id),
                ),
                (
                    destination_id.account(),
                    asset_id_dataspace_hint(state_transaction, &destination_id),
                ),
            ],
            Some(amount),
        )?;

        match source_policy {
            NumericAssetTransferSourcePolicy::User => {
                ensure_not_offline_escrow_source(state_transaction, &source_id)?;
                ensure_not_native_escrow_source(state_transaction, &source_id)?;
                ensure_not_sccp_custody_source(state_transaction, &source_id)?;
            }
            NumericAssetTransferSourcePolicy::NativeEscrowCustody => {
                ensure_not_sccp_custody_source(state_transaction, &source_id)?;
                if !crate::smartcontracts::isi::escrow::is_native_escrow_custody_asset(
                    state_transaction,
                    &source_id,
                )? {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "native escrow settlement source is not a recorded custody asset".into(),
                    ));
                }
            }
            NumericAssetTransferSourcePolicy::SccpInboundSettlement => {
                if !is_sccp_custody_asset(state_transaction, &source_id) {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "SCCP inbound settlement source is not governed custody".into(),
                    ));
                }
                ensure_not_offline_escrow_source(state_transaction, &source_id)?;
                ensure_not_native_escrow_source(state_transaction, &source_id)?;
            }
            NumericAssetTransferSourcePolicy::FeeSponsorCustody => {
                if source_id.account()
                    != &state_transaction
                        .nexus
                        .fees
                        .sponsor_vault_custody_account_id
                {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "fee sponsor custody transfer source does not match configured custody"
                            .into(),
                    )
                    .into());
                }
                ensure_not_offline_escrow_source(state_transaction, &source_id)?;
                ensure_not_native_escrow_source(state_transaction, &source_id)?;
                ensure_not_sccp_custody_source(state_transaction, &source_id)?;
            }
        }

        Ok((source_id, destination_id))
    }

    pub(crate) fn apply_resolved_numeric_asset_transfer_delta(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: &AssetId,
        destination_id: &AssetId,
        amount: &Quantity,
    ) -> Result<TransferDeltaTranscript, Error> {
        let delta = state_transaction
            .world
            .precheck_numeric_asset_transfer_delta_exact(source_id, destination_id, amount)?;
        state_transaction
            .world
            .apply_prechecked_numeric_asset_transfer_delta_exact(
                source_id,
                destination_id,
                &delta,
            )?;
        Ok(delta)
    }

    /// Apply a validated transparent numeric balance movement and return the transcript delta.
    pub(crate) fn apply_numeric_asset_transfer_delta(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: &AssetId,
        destination_id: &AssetId,
        amount: &Quantity,
        source_policy: NumericAssetTransferSourcePolicy,
    ) -> Result<(AssetId, AssetId, TransferDeltaTranscript), Error> {
        let (source_id, destination_id) = ensure_numeric_asset_transfer_policies(
            state_transaction,
            source_id,
            destination_id,
            amount,
            source_policy,
        )?;

        let delta = apply_resolved_numeric_asset_transfer_delta(
            state_transaction,
            &source_id,
            &destination_id,
            amount,
        )?;
        Ok((source_id, destination_id, delta))
    }

    /// Move assets out of the protocol fee-sponsor custody account after the
    /// calling sponsor-program operation has performed its own authorization.
    ///
    /// This path deliberately does not require a custody signing key. It still
    /// applies the ordinary deterministic asset policy, balance, scope, event,
    /// and transfer-transcript invariants.
    pub(crate) fn execute_fee_sponsor_custody_transfer(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        source_id: AssetId,
        destination: AccountId,
        amount: Quantity,
    ) -> Result<(), Error> {
        state_transaction.require_transfer_transcript_identity("fee sponsor custody transfer")?;
        let destination_id = AssetId::with_scope(
            source_id.definition().clone(),
            destination,
            source_id.scope().clone(),
        );
        let (source_id, destination_id, delta) = apply_numeric_asset_transfer_delta(
            state_transaction,
            &source_id,
            &destination_id,
            &amount,
            NumericAssetTransferSourcePolicy::FeeSponsorCustody,
        )?;
        state_transaction.record_transfer_transcript(submitting_authority, delta)?;
        emit_numeric_asset_transfer_events(state_transaction, source_id, destination_id, amount);
        Ok(())
    }

    /// Burn a charged amount from the isolated fee-sponsor custody account.
    pub(crate) fn execute_fee_sponsor_custody_burn(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: AssetId,
        amount: Quantity,
    ) -> Result<(), Error> {
        ensure_global_asset_write_on_authoritative_route(
            state_transaction,
            source_id.definition(),
            "fee sponsor burn",
        )?;
        let source_id = state_transaction
            .world
            .resolve_asset_id_for_current_scope(&source_id)?;
        if source_id.account()
            != &state_transaction
                .nexus
                .fees
                .sponsor_vault_custody_account_id
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "fee sponsor burn source does not match configured custody".into(),
            )
            .into());
        }
        let spec = state_transaction
            .numeric_spec_for(source_id.definition())
            .map_err(Error::from)?;
        assert_numeric_spec_with(amount.as_numeric(), spec)?;
        ensure_transparent_allowed(
            state_transaction,
            source_id.definition(),
            "transparent fee sponsor burn not permitted by policy",
        )?;
        ensure_usage_policy_for_accounts(
            state_transaction,
            source_id.definition(),
            [(
                source_id.account(),
                asset_id_dataspace_hint(state_transaction, &source_id),
            )],
            Some(&amount),
        )?;
        ensure_not_offline_escrow_source(state_transaction, &source_id)?;
        ensure_not_native_escrow_source(state_transaction, &source_id)?;
        ensure_not_sccp_custody_source(state_transaction, &source_id)?;
        state_transaction
            .world
            .withdraw_numeric_asset(&source_id, &amount)?;
        state_transaction
            .world
            .decrease_asset_total_amount(source_id.definition(), &amount)?;
        state_transaction
            .world
            .emit_events(Some(AssetEvent::Removed(AssetChanged {
                asset: source_id,
                amount,
            })));
        Ok(())
    }

    impl Execute for Mint<Quantity, Asset> {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let quantity = self.object().clone();
            if quantity.is_zero() {
                return Err(InstructionExecutionError::InvariantViolation(
                    "asset mint amount must be non-zero".into(),
                )
                .into());
            }
            let asset_id = self.destination().clone();
            ensure_global_asset_write_on_authoritative_route(
                state_transaction,
                asset_id.definition(),
                "mint",
            )?;
            let resolved_asset_id = state_transaction
                .world
                .resolve_asset_id_for_current_scope(&asset_id)?;

            let _created = ensure_receiving_account(
                authority,
                asset_id.account(),
                Some((asset_id.definition(), &quantity)),
                state_transaction,
            )?;
            let spec = state_transaction
                .numeric_spec_for(asset_id.definition())
                .map_err(Error::from)?;
            assert_numeric_spec_with(quantity.as_numeric(), spec)?;
            ensure_transparent_allowed(
                state_transaction,
                asset_id.definition(),
                "transparent mint not permitted by policy",
            )?;
            ensure_usage_policy_for_accounts(
                state_transaction,
                asset_id.definition(),
                [(
                    resolved_asset_id.account(),
                    asset_id_dataspace_hint(state_transaction, &resolved_asset_id),
                )],
                Some(&quantity),
            )?;

            let flipped = assert_can_mint_cached(state_transaction, asset_id.definition())?;
            // Deposit into destination asset balance, creating if needed
            #[cfg(feature = "telemetry")]
            let amount_f64 = quantity.as_numeric().clone().to_f64_lossy();
            state_transaction
                .world
                .deposit_numeric_asset(&asset_id, &quantity)?;

            #[allow(clippy::float_arithmetic)]
            {
                #[cfg(feature = "telemetry")]
                state_transaction.telemetry.observe_tx_amount(amount_f64);
                state_transaction
                    .world
                    .increase_asset_total_amount(asset_id.definition(), &quantity)?;
            }

            state_transaction
                .world
                .emit_events(Some(AssetEvent::Added(AssetChanged {
                    asset: asset_id.clone(),
                    amount: quantity.clone(),
                })));

            if flipped {
                state_transaction.world.emit_events([DataEvent::from(
                    AssetDefinitionEvent::MintabilityChangedDetailed(
                        AssetDefinitionMintabilityChanged {
                            asset_definition: asset_id.definition().clone(),
                            minted_amount: quantity,
                            authority: authority.clone(),
                        },
                    ),
                )]);
            }

            Ok(())
        }
    }

    impl Execute for Burn<Quantity, Asset> {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_id = self.destination().clone();
            ensure_global_asset_write_on_authoritative_route(
                state_transaction,
                asset_id.definition(),
                "burn",
            )?;
            let resolved_asset_id = state_transaction
                .world
                .resolve_asset_id_for_current_scope(&asset_id)?;

            let quantity = self.object().clone();
            let spec = state_transaction
                .numeric_spec_for(asset_id.definition())
                .map_err(Error::from)?;
            assert_numeric_spec_with(quantity.as_numeric(), spec)?;
            ensure_usage_policy_for_accounts(
                state_transaction,
                asset_id.definition(),
                [(
                    resolved_asset_id.account(),
                    asset_id_dataspace_hint(state_transaction, &resolved_asset_id),
                )],
                Some(&quantity),
            )?;
            ensure_not_native_escrow_source(state_transaction, &resolved_asset_id)?;
            ensure_not_sccp_custody_source(state_transaction, &resolved_asset_id)?;

            // Withdraw from source asset balance and remove if it reaches zero
            state_transaction
                .world
                .withdraw_numeric_asset(&asset_id, &quantity)?;

            #[allow(clippy::float_arithmetic)]
            {
                #[cfg(feature = "telemetry")]
                state_transaction
                    .telemetry
                    .observe_tx_amount(quantity.as_numeric().clone().to_f64_lossy());
                state_transaction
                    .world
                    .decrease_asset_total_amount(asset_id.definition(), &quantity)?;
            }

            state_transaction
                .world
                .emit_events(Some(AssetEvent::Removed(AssetChanged {
                    asset: asset_id.clone(),
                    amount: quantity,
                })));

            Ok(())
        }
    }

    impl Execute for Transfer<Asset, Quantity, Account> {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            execute_user_numeric_asset_transfer(
                state_transaction,
                authority,
                self.source().clone(),
                self.destination().clone(),
                self.object().clone(),
            )
        }
    }

    /// Apply a user-authorized transparent numeric asset transfer.
    pub(crate) fn execute_user_numeric_asset_transfer(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        source_id: AssetId,
        destination: AccountId,
        amount: Quantity,
    ) -> Result<(), Error> {
        let destination_id = AssetId::new(source_id.definition().clone(), destination);
        let plan = PreparedNumericTransferPlan::prepare_user(
            state_transaction,
            authority,
            source_id,
            destination_id,
            amount,
        )?;
        let applied = plan.apply(state_transaction)?;
        state_transaction.record_transfer_transcript(authority, applied.delta)?;

        #[allow(clippy::float_arithmetic)]
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .observe_tx_amount(applied.amount.as_numeric().clone().to_f64_lossy());

        let amount = applied.amount;
        emit_numeric_asset_transfer_events(
            state_transaction,
            applied.source_id,
            applied.destination_id,
            amount,
        );

        Ok(())
    }

    /// Apply a native owner-authorized numeric transfer without a transaction transcript.
    ///
    /// Deterministic block maintenance has no signed-transaction `call_hash`, so it cannot
    /// produce a FASTPQ transaction transcript. The balance move still goes through the same
    /// account, routing, transfer-control, asset-policy, and exact-delta validation as a user
    /// transfer and emits the same asset events.
    pub(crate) fn execute_native_authorized_numeric_asset_transfer(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        source_id: AssetId,
        destination: AccountId,
        amount: Quantity,
    ) -> Result<(), Error> {
        if source_id.account() != authority {
            return Err(InstructionExecutionError::InvariantViolation(
                "native authorized transfer source must belong to its authority".into(),
            )
            .into());
        }
        let destination_id = AssetId::new(source_id.definition().clone(), destination);
        let plan = PreparedNumericTransferPlan::prepare_user(
            state_transaction,
            authority,
            source_id,
            destination_id,
            amount,
        )?;
        let applied = plan.apply(state_transaction)?;

        #[allow(clippy::float_arithmetic)]
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .observe_tx_amount(applied.amount.as_numeric().clone().to_f64_lossy());

        let amount = applied.amount;
        emit_numeric_asset_transfer_events(
            state_transaction,
            applied.source_id,
            applied.destination_id,
            amount,
        );
        Ok(())
    }

    /// A fully validated, one-shot SCCP custody release whose balance mutation cannot fail.
    ///
    /// This capability is intentionally neither [`Clone`] nor [`Copy`]: proof admission creates
    /// exactly one value and settlement consumes it, so an accepted proof cannot accidentally be
    /// applied twice by reusing a prepared plan.
    #[derive(Debug)]
    pub(crate) struct PreparedSccpInboundNumericAssetRelease {
        source_id: AssetId,
        destination_id: AssetId,
        amount: Quantity,
        control_update: Option<AssetTransferControlRecord>,
        delta: TransferDeltaTranscript,
    }

    /// Validate an SCCP custody release before reserving or executing proof work.
    ///
    /// Keeping this preparation separate from proof verification ensures predictable ledger
    /// failures (including recipient overflow, custody blacklisting, and rolling-cap exhaustion)
    /// neither debit custody nor consume the transaction's verifier-work allowance. The returned
    /// plan carries the prepared control-usage update and is applied only after the source proof
    /// succeeds.
    pub(crate) fn prepare_sccp_inbound_numeric_asset_release(
        state_transaction: &mut StateTransaction<'_, '_>,
        source_id: AssetId,
        destination: AccountId,
        amount: Quantity,
    ) -> Result<PreparedSccpInboundNumericAssetRelease, Error> {
        state_transaction.require_transfer_transcript_identity("SCCP native inbound settlement")?;
        state_transaction.world.account(&destination)?;
        let destination_id = AssetId::new(source_id.definition().clone(), destination);
        let (source_id, destination_id) = ensure_numeric_asset_transfer_policies(
            state_transaction,
            &source_id,
            &destination_id,
            &amount,
            NumericAssetTransferSourcePolicy::SccpInboundSettlement,
        )?;
        let control_update =
            prepare_outbound_asset_transfer_control_update(state_transaction, &source_id, &amount)?;
        let delta = state_transaction
            .world
            .precheck_numeric_asset_transfer_delta_exact(&source_id, &destination_id, &amount)?;
        Ok(PreparedSccpInboundNumericAssetRelease {
            source_id,
            destination_id,
            amount,
            control_update,
            delta,
        })
    }

    /// Apply a prepared SCCP custody release after its exact native proof succeeds.
    pub(crate) fn apply_prepared_sccp_inbound_numeric_asset_release(
        state_transaction: &mut StateTransaction<'_, '_>,
        submitting_authority: &AccountId,
        prepared: PreparedSccpInboundNumericAssetRelease,
    ) -> Result<(), Error> {
        state_transaction
            .world
            .apply_prechecked_numeric_asset_transfer_delta_exact(
                &prepared.source_id,
                &prepared.destination_id,
                &prepared.delta,
            )?;
        let PreparedSccpInboundNumericAssetRelease {
            source_id,
            destination_id,
            amount,
            control_update,
            delta,
        } = prepared;
        if let Some(record) = control_update {
            update_control_record(state_transaction, source_id.account(), record)?;
        }
        state_transaction.record_transfer_transcript(submitting_authority, delta)?;
        emit_numeric_asset_transfer_events(state_transaction, source_id, destination_id, amount);
        Ok(())
    }

    /// Apply a user-authorized transparent numeric transfer on the simple batch path.
    ///
    /// Returns `Ok(false)` when the transfer needs the full per-transaction merge path.
    pub(crate) fn execute_user_numeric_asset_transfer_uncontrolled_batch(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        source_id: AssetId,
        destination: AccountId,
        amount: Quantity,
    ) -> Result<bool, Error> {
        if state_transaction.world.account(&destination).is_err() {
            return Ok(false);
        }

        let destination_id = AssetId::new(source_id.definition().clone(), destination);
        let plan = PreparedNumericTransferPlan::prepare_user(
            state_transaction,
            authority,
            source_id,
            destination_id,
            amount,
        )?;
        if plan.control_update.is_some() {
            return Ok(false);
        }
        let applied = plan.apply_uncontrolled(state_transaction)?;
        state_transaction.record_transfer_transcript(authority, applied.delta)?;

        #[allow(clippy::float_arithmetic)]
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .observe_tx_amount(applied.amount.as_numeric().clone().to_f64_lossy());

        let amount = applied.amount;
        emit_numeric_asset_transfer_events(
            state_transaction,
            applied.source_id,
            applied.destination_id,
            amount,
        );

        Ok(true)
    }

    impl Execute for SetAssetTransferAvailability {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_asset_transfer_control_authority(
                state_transaction,
                authority,
                &self.account_id,
                &self.asset_definition_id,
                TransferControlCapability::Availability,
            )?;
            state_transaction.world.account(&self.account_id)?;

            if let Err(error) = validate_asset_transfer_availability_reason(self.reason.as_deref())
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    error.to_string().into(),
                )
                .into());
            }
            let now_ms = state_transaction.block_unix_timestamp_ms();
            let mut record = active_control_record(
                state_transaction,
                &self.account_id,
                &self.asset_definition_id,
            )?
            .unwrap_or_else(|| AssetTransferControlRecord::new(self.asset_definition_id.clone()));
            if record.availability_revision != self.expected_revision {
                return Err(InstructionExecutionError::AssetTransferAdmission(
                    AssetTransferAdmissionError::AvailabilityRevisionMismatch(
                        format!(
                            "expected {}, current {} for account {} on asset definition {}",
                            self.expected_revision,
                            record.availability_revision,
                            self.account_id,
                            self.asset_definition_id
                        )
                        .into(),
                    ),
                )
                .into());
            }
            if record.incoming_availability == self.incoming
                && record.outgoing_availability == self.outgoing
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    "asset-transfer availability update must change at least one direction".into(),
                )
                .into());
            }
            record.availability_revision =
                record.availability_revision.checked_add(1).ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "asset-transfer availability revision overflow".into(),
                    )
                })?;
            record.incoming_availability = self.incoming;
            record.outgoing_availability = self.outgoing;
            record.availability_reason = self.reason;
            record.updated_at_ms = Some(now_ms);
            update_control_record(state_transaction, &self.account_id, record)
        }
    }

    impl Execute for SetAssetTransferBlacklist {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_asset_transfer_control_authority(
                state_transaction,
                authority,
                &self.account_id,
                &self.asset_definition_id,
                TransferControlCapability::OwnerOnly,
            )?;
            state_transaction.world.account(&self.account_id)?;

            let now_ms = state_transaction.block_unix_timestamp_ms();
            let mut record = active_control_record(
                state_transaction,
                &self.account_id,
                &self.asset_definition_id,
            )?
            .unwrap_or_else(|| AssetTransferControlRecord::new(self.asset_definition_id.clone()));
            record.blacklisted = self.blacklisted;
            record.updated_at_ms = Some(now_ms);
            update_control_record(state_transaction, &self.account_id, record)
        }
    }

    impl Execute for SetAssetTransferControl {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.limits.len() != 1 || self.limits[0].window != AssetTransferControlWindow::Day {
                let asset_definition = state_transaction
                    .world
                    .asset_definition(&self.asset_definition_id)?;
                let owner = asset_definition.owned_by();
                if owner != authority {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "delegated daily-limit permission accepts exactly one DAY limit"
                            .to_owned()
                            .into(),
                    ));
                }
            }
            ensure_asset_transfer_control_authority(
                state_transaction,
                authority,
                &self.account_id,
                &self.asset_definition_id,
                TransferControlCapability::DailyLimit,
            )?;
            state_transaction.world.account(&self.account_id)?;

            let now_ms = state_transaction.block_unix_timestamp_ms();
            let mut record = active_control_record(
                state_transaction,
                &self.account_id,
                &self.asset_definition_id,
            )?
            .unwrap_or_else(|| AssetTransferControlRecord::new(self.asset_definition_id.clone()));

            let next_limits = canonicalize_asset_transfer_limits(self.limits)?;
            let active_windows = next_limits
                .iter()
                .map(|limit| limit.window)
                .collect::<BTreeSet<_>>();
            record.limits = next_limits;
            record
                .usages
                .retain(|usage| active_windows.contains(&usage.window));
            record.updated_at_ms = Some(now_ms);
            update_control_record(state_transaction, &self.account_id, record)
        }
    }

    impl Execute for SetAssetHoldingLimit {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_asset_transfer_control_authority(
                state_transaction,
                authority,
                &self.account_id,
                &self.asset_definition_id,
                TransferControlCapability::HoldingLimit,
            )?;
            state_transaction.world.account(&self.account_id)?;
            let spec = state_transaction
                .numeric_spec_for(&self.asset_definition_id)
                .map_err(Error::from)?;
            if let Some(limit) = self.holding_limit.as_ref() {
                assert_numeric_spec_with(limit.as_numeric(), spec)?;
            }

            let now_ms = state_transaction.block_unix_timestamp_ms();
            let mut record = active_control_record(
                state_transaction,
                &self.account_id,
                &self.asset_definition_id,
            )?
            .unwrap_or_else(|| AssetTransferControlRecord::new(self.asset_definition_id.clone()));
            record.holding_limit = self.holding_limit;
            record.updated_at_ms = Some(now_ms);
            update_control_record(state_transaction, &self.account_id, record)
        }
    }

    impl Execute for TransferAssetBatch {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.entries().is_empty() {
                return Err(InstructionExecutionError::InvariantViolation(
                    "transfer asset batch requires at least one entry".into(),
                ));
            }
            let mut leg_ids = BTreeSet::new();
            for entry in self.entries() {
                if entry.leg_id().trim().is_empty() || entry.leg_id().trim() != entry.leg_id() {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "transfer asset batch leg_id must be non-empty and unpadded".into(),
                    ));
                }
                if !leg_ids.insert(entry.leg_id()) {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!(
                            "transfer asset batch contains duplicate leg_id `{}`",
                            entry.leg_id()
                        )
                        .into(),
                    ));
                }
                if entry.amount().is_zero() {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!(
                            "transfer asset batch leg `{}` amount must be non-zero",
                            entry.leg_id()
                        )
                        .into(),
                    ));
                }
            }

            let mut deltas = Vec::with_capacity(self.entries().len());
            for (index, entry) in self.entries().iter().enumerate() {
                let source_id =
                    AssetId::new(entry.asset_definition().clone(), entry.from().clone());
                let destination_id =
                    AssetId::new(entry.asset_definition().clone(), entry.to().clone());
                let amount = entry.amount().clone();
                let plan = (|| -> Result<PreparedNumericTransferPlan, Error> {
                    if self.mode() == &BatchMode::Independent {
                        // Independent settlement captures participant and asset
                        // admission as a leg-local outcome. Requiring both
                        // accounts up front also ensures a failed leg cannot
                        // stage implicit-account creation or its fee before the
                        // failure is isolated.
                        state_transaction.world.account(entry.from())?;
                        state_transaction.world.account(entry.to())?;
                        state_transaction
                            .world
                            .asset_definition(entry.asset_definition())?;
                    }
                    PreparedNumericTransferPlan::prepare_user(
                        state_transaction,
                        authority,
                        source_id.clone(),
                        destination_id,
                        amount.clone(),
                    )
                })();
                let plan = match plan {
                    Ok(plan) => plan,
                    Err(error) if self.mode() == &BatchMode::Independent => {
                        let message = error.to_string();
                        let code = batch_transfer_rejection_code(&error);
                        let outcome = AssetBatchTransferOutcome {
                            leg_index: u32::try_from(index).map_err(|_| {
                                InstructionExecutionError::InvariantViolation(
                                    "transfer asset batch contains too many legs".into(),
                                )
                            })?,
                            leg_id: entry.leg_id().clone(),
                            asset: source_id,
                            destination: entry.to().clone(),
                            amount,
                            status: AssetBatchTransferLegStatus::Rejected(
                                AssetBatchTransferRejection { code, message },
                            ),
                        };
                        state_transaction.record_batch_transfer_outcome(outcome.clone());
                        state_transaction
                            .world
                            .emit_events(Some(AssetEvent::BatchTransferOutcome(outcome)));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let applied = plan.apply(state_transaction)?;
                deltas.push(applied.delta);
                #[allow(clippy::float_arithmetic)]
                #[cfg(feature = "telemetry")]
                state_transaction
                    .telemetry
                    .observe_tx_amount(applied.amount.as_numeric().clone().to_f64_lossy());
                let amount = applied.amount;
                emit_numeric_asset_transfer_events(
                    state_transaction,
                    applied.source_id,
                    applied.destination_id,
                    amount,
                );
                let outcome = AssetBatchTransferOutcome {
                    leg_index: u32::try_from(index).map_err(|_| {
                        InstructionExecutionError::InvariantViolation(
                            "transfer asset batch contains too many legs".into(),
                        )
                    })?,
                    leg_id: entry.leg_id().clone(),
                    asset: source_id,
                    destination: entry.to().clone(),
                    amount: entry.amount().clone(),
                    status: AssetBatchTransferLegStatus::Applied,
                };
                state_transaction.record_batch_transfer_outcome(outcome.clone());
                state_transaction
                    .world
                    .emit_events(Some(AssetEvent::BatchTransferOutcome(outcome)));
            }
            state_transaction.record_transfer_transcripts(authority, deltas)?;
            Ok(())
        }
    }

    fn batch_transfer_rejection_code(
        error: &InstructionExecutionError,
    ) -> AssetBatchTransferRejectionCode {
        match error {
            InstructionExecutionError::Math(MathError::NotEnoughQuantity) => {
                AssetBatchTransferRejectionCode::InsufficientFunds
            }
            InstructionExecutionError::AssetTransferAdmission(admission) => match admission {
                AssetTransferAdmissionError::HoldingLimitExceeded(_) => {
                    AssetBatchTransferRejectionCode::HoldingLimitExceeded
                }
                AssetTransferAdmissionError::IncomingDisabled(_) => {
                    AssetBatchTransferRejectionCode::IncomingDisabled
                }
                AssetTransferAdmissionError::OutgoingDisabled(_) => {
                    AssetBatchTransferRejectionCode::OutgoingDisabled
                }
                AssetTransferAdmissionError::AvailabilityRevisionMismatch(_) => {
                    AssetBatchTransferRejectionCode::PolicyRejected
                }
                AssetTransferAdmissionError::Blacklisted(_) => {
                    AssetBatchTransferRejectionCode::Blacklisted
                }
                AssetTransferAdmissionError::PolicyRejected(_) => {
                    AssetBatchTransferRejectionCode::PolicyRejected
                }
            },
            _ => AssetBatchTransferRejectionCode::PolicyRejected,
        }
    }

    impl Execute for SetAssetKeyValue {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetAssetKeyValue { asset, key, value } = self;

            crate::smartcontracts::limits::enforce_json_size(
                state_transaction,
                &value,
                "max_metadata_value_bytes",
                crate::smartcontracts::limits::DEFAULT_JSON_LIMIT,
            )?;

            state_transaction
                .world
                .asset_metadata_mut_or_default(&asset)
                .map_err(Error::from)?
                .insert(key.clone(), value.clone());

            state_transaction
                .world
                .emit_events(Some(AccountEvent::Asset(AssetEvent::MetadataInserted(
                    MetadataChanged {
                        target: asset,
                        key,
                        value,
                    },
                ))));

            Ok(())
        }
    }

    impl Execute for RemoveAssetKeyValue {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let RemoveAssetKeyValue { asset, key } = self;

            let removed = state_transaction
                .world
                .remove_asset_metadata_key(&asset, &key)
                .map_err(Error::from)?;

            state_transaction
                .world
                .emit_events(Some(AccountEvent::Asset(AssetEvent::MetadataRemoved(
                    MetadataChanged {
                        target: asset,
                        key,
                        value: removed,
                    },
                ))));

            Ok(())
        }
    }

    /// Assert that this asset is `mintable`.
    // Internal helper retained alongside cached variant; keep for clarity and potential reuse.
    #[allow(dead_code)]
    fn assert_can_mint(
        asset_definition: &AssetDefinition,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<bool, Error> {
        match asset_definition.mintable() {
            Mintable::Infinitely => Ok(false),
            Mintable::Not => Err(Error::Mintability(MintabilityError::MintUnmintable)),
            Mintable::Once | Mintable::Limited(_) => {
                let asset_definition_id = asset_definition.id().clone();
                let asset_definition = state_transaction
                    .world
                    .asset_definition_mut(&asset_definition_id)?;
                asset_definition
                    .consume_mintability()
                    .map_err(Error::Mintability)
            }
        }
    }

    /// Cached variant of `assert_can_mint` using `StateTransaction` caches.
    fn assert_can_mint_cached(
        state_transaction: &mut StateTransaction<'_, '_>,
        def_id: &AssetDefinitionId,
    ) -> Result<bool, Error> {
        let mintable = state_transaction
            .mintable_for(def_id)
            .map_err(Error::from)?;

        match mintable {
            Mintable::Infinitely => Ok(false),
            Mintable::Not => Err(Error::Mintability(MintabilityError::MintUnmintable)),
            Mintable::Once | Mintable::Limited(_) => {
                let def_mut = state_transaction.world.asset_definition_mut(def_id)?;
                let flipped = def_mut.consume_mintability().map_err(Error::Mintability)?;
                let updated = def_mut.mintable();
                state_transaction
                    .mintable_cache
                    .insert(def_id.clone(), updated);
                if let Some((ref id, _)) = state_transaction.last_mintable
                    && id == def_id
                {
                    state_transaction.last_mintable = Some((id.clone(), updated));
                }
                Ok(flipped)
            }
        }
    }
}

/// Asset-related query implementations.
pub mod query {
    use std::{collections::BTreeSet, sync::Arc};

    use eyre::Result;
    use iroha_data_model::{
        asset::{Asset, AssetDefinition, AssetEntry},
        query::{
            asset::{FindAssetById, FindAssetDefinitionById},
            dsl::{CompoundPredicate, EvaluatePredicate},
            error::QueryExecutionFail as Error,
            json::{EqualsCondition, InCondition, PredicateJson},
        },
    };
    use norito::json::Value;

    #[cfg(test)]
    use super::isi::execute_user_numeric_asset_transfer;
    use super::*;
    use crate::{
        smartcontracts::{ValidQuery, ValidSingularQuery},
        state::StateReadOnly,
    };

    #[derive(Debug, Default, Clone)]
    struct AssetPredicateView {
        ids: BTreeSet<AssetId>,
        subjects: BTreeSet<AccountId>,
        definitions: BTreeSet<AssetDefinitionId>,
        domains: BTreeSet<DomainId>,
    }

    impl AssetPredicateView {
        fn from_predicate(predicate: &CompoundPredicate<Asset>) -> Self {
            let mut view = Self::default();
            let Some(raw) = predicate.json_payload() else {
                return view;
            };
            let Ok(value) = norito::json::from_str(raw) else {
                return view;
            };

            if let Some(parsed) = Self::parse_predicate_value(value) {
                view.ingest_predicate(parsed);
            }

            view
        }

        fn parse_predicate_value(value: Value) -> Option<PredicateJson> {
            PredicateJson::try_from_value(&value).ok().or_else(|| {
                if let Value::Object(map) = value {
                    let mut predicate = PredicateJson::default();
                    for (field, raw_value) in map {
                        match raw_value {
                            Value::String(raw) => {
                                predicate
                                    .equals
                                    .push(EqualsCondition::new(field, Value::String(raw)));
                            }
                            Value::Array(values) if !values.is_empty() => {
                                predicate.r#in.push(InCondition::new(field, values));
                            }
                            _ => {}
                        }
                    }
                    Some(predicate)
                } else {
                    None
                }
            })
        }

        fn ingest_predicate(&mut self, predicate: PredicateJson) {
            for condition in predicate.equals {
                self.push_field_value(&condition.field, &condition.value);
            }
            for membership in predicate.r#in {
                for value in membership.values {
                    self.push_field_value(&membership.field, &value);
                }
            }
        }

        fn push_field_value(&mut self, field: &str, value: &Value) {
            let Some(raw) = Self::value_as_str(value) else {
                return;
            };

            match field {
                "account" | "account_id" | "owner" | "id.account" => {
                    if let Ok(account_id) = AccountId::parse_encoded(raw)
                        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                    {
                        self.subjects.insert(account_id.subject_id());
                    }
                }
                "definition"
                | "asset_definition"
                | "asset_definition_id"
                | "definition_id"
                | "id.definition" => {
                    if let Ok(definition_id) = raw.parse() {
                        self.definitions.insert(definition_id);
                    }
                }
                "domain" | "definition.domain" | "id.definition.domain" => {
                    if let Some(domain_id) = parse_domain_predicate_value(raw) {
                        self.domains.insert(domain_id);
                    }
                }
                "id" => {
                    if let Ok(asset_id) = raw.parse::<AssetId>() {
                        self.subjects.insert(asset_id.account().subject_id());
                        self.definitions.insert(asset_id.definition().clone());
                        if let Some(domain_id) = asset_id.definition().try_domain() {
                            self.domains.insert(domain_id.clone());
                        }
                        self.ids.insert(asset_id);
                    }
                }
                _ => {}
            }
        }

        fn value_as_str(value: &Value) -> Option<&str> {
            if let Value::String(raw) = value {
                Some(raw.as_str())
            } else {
                None
            }
        }

        fn plan(&self) -> AssetQueryPlan {
            let mut ids: Vec<_> = self.ids.iter().cloned().collect();
            ids.sort();

            let mut subjects: Vec<_> = self.subjects.iter().cloned().collect();
            subjects.sort();

            let mut definitions: Vec<_> = self.definitions.iter().cloned().collect();
            definitions.sort();

            let mut domains: Vec<_> = self.domains.iter().cloned().collect();
            domains.sort();

            if !ids.is_empty() {
                return AssetQueryPlan::Ids(ids);
            }

            if !self.subjects.is_empty() {
                return AssetQueryPlan::Subjects {
                    subjects,
                    domains: (!domains.is_empty()).then_some(domains),
                    definitions: (!definitions.is_empty()).then_some(definitions),
                };
            }

            if !domains.is_empty() && !definitions.is_empty() {
                return AssetQueryPlan::Domains {
                    domains,
                    definitions: Some(definitions),
                };
            }

            if !domains.is_empty() {
                return AssetQueryPlan::Domains {
                    domains,
                    definitions: None,
                };
            }

            if !definitions.is_empty() {
                return AssetQueryPlan::Definitions(definitions);
            }

            AssetQueryPlan::Full
        }

        fn matches(&self, asset: &Asset) -> bool {
            if !self.ids.is_empty() && !self.ids.contains(asset.id()) {
                return false;
            }
            if !self.subjects.is_empty()
                && !self.subjects.contains(&asset.id().account().subject_id())
            {
                return false;
            }
            if !self.definitions.is_empty() && !self.definitions.contains(asset.id().definition()) {
                return false;
            }
            if !self.domains.is_empty()
                && !asset
                    .id()
                    .definition()
                    .try_domain()
                    .is_some_and(|domain| self.domains.contains(domain))
            {
                return false;
            }
            true
        }
    }

    #[derive(Debug, Default, Clone)]
    struct AssetDefinitionPredicateView {
        ids: BTreeSet<AssetDefinitionId>,
        owners: BTreeSet<AccountId>,
        domains: BTreeSet<DomainId>,
    }

    impl AssetDefinitionPredicateView {
        fn from_predicate(predicate: &CompoundPredicate<AssetDefinition>) -> Self {
            let mut view = Self::default();
            let Some(raw) = predicate.json_payload() else {
                return view;
            };
            let Ok(value) = norito::json::from_str(raw) else {
                return view;
            };

            if let Some(parsed) = AssetPredicateView::parse_predicate_value(value) {
                view.ingest_predicate(parsed);
            }

            view
        }

        fn ingest_predicate(&mut self, predicate: PredicateJson) {
            for condition in predicate.equals {
                self.push_field_value(&condition.field, &condition.value);
            }
            for membership in predicate.r#in {
                for value in membership.values {
                    self.push_field_value(&membership.field, &value);
                }
            }
        }

        fn push_field_value(&mut self, field: &str, value: &Value) {
            let Some(raw) = AssetPredicateView::value_as_str(value) else {
                return;
            };

            match field {
                "id"
                | "definition"
                | "asset_definition"
                | "asset_definition_id"
                | "definition_id" => {
                    if let Ok(definition_id) = raw.parse::<AssetDefinitionId>() {
                        if let Some(domain_id) = definition_id.try_domain() {
                            self.domains.insert(domain_id.clone());
                        }
                        self.ids.insert(definition_id);
                    }
                }
                "owner" | "owned_by" | "account" | "account_id" => {
                    if let Ok(account_id) = AccountId::parse_encoded(raw)
                        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                    {
                        self.owners.insert(account_id.subject_id());
                    }
                }
                "domain" | "id.domain" => {
                    if let Some(domain_id) = parse_domain_predicate_value(raw) {
                        self.domains.insert(domain_id);
                    }
                }
                _ => {}
            }
        }

        fn plan(&self) -> AssetDefinitionQueryPlan {
            let mut ids: Vec<_> = self.ids.iter().cloned().collect();
            ids.sort();

            let mut owners: Vec<_> = self.owners.iter().cloned().collect();
            owners.sort();

            let mut domains: Vec<_> = self.domains.iter().cloned().collect();
            domains.sort();

            if !ids.is_empty() {
                return AssetDefinitionQueryPlan::Ids(ids);
            }

            if !owners.is_empty() {
                return AssetDefinitionQueryPlan::Owners {
                    owners,
                    domains: (!domains.is_empty()).then_some(domains),
                };
            }

            if !domains.is_empty() {
                return AssetDefinitionQueryPlan::Domains(domains);
            }

            AssetDefinitionQueryPlan::Full
        }
    }

    #[derive(Debug)]
    enum AssetDefinitionQueryPlan {
        Ids(Vec<AssetDefinitionId>),
        Owners {
            owners: Vec<AccountId>,
            domains: Option<Vec<DomainId>>,
        },
        Domains(Vec<DomainId>),
        Full,
    }

    fn parse_domain_predicate_value(raw: &str) -> Option<DomainId> {
        DomainId::parse_fully_qualified(raw)
            .ok()
            .or_else(|| DomainId::try_new(raw, "universal").ok())
    }

    fn asset_alias_values(asset: &Asset, field: &str) -> Vec<String> {
        match field {
            "id" => vec![asset.id().to_string()],
            "account" | "account_id" | "owner" | "id.account" => {
                vec![asset.id().account().to_string()]
            }
            "definition"
            | "asset_definition"
            | "asset_definition_id"
            | "definition_id"
            | "id.definition" => vec![asset.id().definition().to_string()],
            "domain" | "definition.domain" | "id.definition.domain" => asset
                .id()
                .definition()
                .try_domain()
                .map(|domain| {
                    let canonical = domain.to_string();
                    let shorthand = domain.name().to_string();
                    if canonical == shorthand {
                        vec![canonical]
                    } else {
                        vec![canonical, shorthand]
                    }
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    enum AssetSimplePath {
        Definitions(Vec<AssetDefinitionId>),
        Domains(Vec<DomainId>),
        Ids(Vec<AssetId>),
    }

    fn parse_asset_simple_values(field: &str, values: &[Value]) -> Option<AssetSimplePath> {
        match field {
            "account" | "account_id" | "owner" | "id.account" => None,
            "definition"
            | "asset_definition"
            | "asset_definition_id"
            | "definition_id"
            | "id.definition" => {
                let definitions = values
                    .iter()
                    .filter_map(|value| {
                        let Value::String(raw) = value else {
                            return None;
                        };
                        AssetDefinitionId::parse_address_literal(raw).ok()
                    })
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                Some(AssetSimplePath::Definitions(definitions))
            }
            "domain" | "definition.domain" | "id.definition.domain" => {
                let domains = values
                    .iter()
                    .filter_map(|value| {
                        let Value::String(raw) = value else {
                            return None;
                        };
                        parse_domain_predicate_value(raw)
                    })
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                Some(AssetSimplePath::Domains(domains))
            }
            "id" => {
                let ids = values
                    .iter()
                    .filter_map(|value| {
                        let Value::String(raw) = value else {
                            return None;
                        };
                        raw.parse::<AssetId>().ok()
                    })
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                Some(AssetSimplePath::Ids(ids))
            }
            _ => None,
        }
    }

    fn asset_predicate_simple_path(predicate: &PredicateJson) -> Option<AssetSimplePath> {
        if !predicate.exists.is_empty() {
            return None;
        }

        if predicate.r#in.is_empty() && predicate.equals.len() == 1 {
            let cond = &predicate.equals[0];
            return parse_asset_simple_values(&cond.field, std::slice::from_ref(&cond.value));
        }

        if predicate.equals.is_empty() && predicate.r#in.len() == 1 {
            let cond = &predicate.r#in[0];
            return parse_asset_simple_values(&cond.field, &cond.values);
        }

        None
    }

    fn selected_asset_count_for_definitions(
        world: &impl WorldReadOnly,
        definitions: &BTreeSet<AssetDefinitionId>,
    ) -> usize {
        definitions
            .iter()
            .map(|definition| {
                world
                    .asset_definition_assets()
                    .get(definition)
                    .map_or(0, BTreeSet::len)
            })
            .sum()
    }

    fn selected_asset_count_for_domains(
        world: &impl WorldReadOnly,
        domains: &BTreeSet<DomainId>,
    ) -> usize {
        domains
            .iter()
            .flat_map(|domain| {
                world
                    .domain_asset_definitions()
                    .get(domain)
                    .into_iter()
                    .flat_map(BTreeSet::iter)
            })
            .map(|definition| {
                world
                    .asset_definition_assets()
                    .get(definition)
                    .map_or(0, BTreeSet::len)
            })
            .sum()
    }

    fn should_scan_assets_directly(
        world: &impl WorldReadOnly,
        selected_asset_count: usize,
    ) -> bool {
        let total_assets = world.assets().len();
        total_assets != 0 && selected_asset_count.saturating_mul(8) >= total_assets
    }

    fn predicate_matches_asset(predicate: &PredicateJson, asset: &Asset) -> bool {
        crate::smartcontracts::isi::predicate_matches_json_aliases(
            predicate,
            asset,
            asset_alias_values,
        )
    }

    fn asset_definition_alias_values(
        asset_definition: &AssetDefinition,
        field: &str,
    ) -> Vec<String> {
        match field {
            "id" | "definition" | "asset_definition" | "asset_definition_id" | "definition_id" => {
                vec![asset_definition.id().to_string()]
            }
            "owner" | "owned_by" | "account" | "account_id" => {
                vec![asset_definition.owned_by().to_string()]
            }
            "domain" | "id.domain" => asset_definition
                .id()
                .try_domain()
                .map(|domain| {
                    let canonical = domain.to_string();
                    let shorthand = domain.name().to_string();
                    if canonical == shorthand {
                        vec![canonical]
                    } else {
                        vec![canonical, shorthand]
                    }
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn predicate_matches_asset_definition(
        predicate: &PredicateJson,
        asset_definition: &AssetDefinition,
    ) -> bool {
        crate::smartcontracts::isi::predicate_matches_json_aliases(
            predicate,
            asset_definition,
            asset_definition_alias_values,
        )
    }

    #[derive(Debug)]
    enum AssetQueryPlan {
        Ids(Vec<AssetId>),
        Subjects {
            subjects: Vec<AccountId>,
            domains: Option<Vec<DomainId>>,
            definitions: Option<Vec<AssetDefinitionId>>,
        },
        Domains {
            domains: Vec<DomainId>,
            definitions: Option<Vec<AssetDefinitionId>>,
        },
        Definitions(Vec<AssetDefinitionId>),
        Full,
    }

    impl ValidQuery for FindAssets {
        #[metrics(+"find_assets")]
        fn execute(
            self,
            filter: CompoundPredicate<Asset>,
            state_ro: &impl StateReadOnly,
        ) -> Result<impl Iterator<Item = Asset>, Error> {
            fn entry_to_asset(entry: AssetEntry<'_>) -> Asset {
                Asset {
                    id: entry.id().clone(),
                    value: entry.value().clone().into_inner(),
                }
            }

            let world = state_ro.world();
            let filter_payload = filter.json_payload();
            if filter_payload.is_none() {
                let iter: Box<dyn Iterator<Item = Asset> + '_> =
                    Box::new(world.assets_iter().map(entry_to_asset));
                return Ok(iter);
            }

            let predicate_view = AssetPredicateView::from_predicate(&filter);
            let predicate_json = filter_payload
                .and_then(|raw| norito::json::from_str(raw).ok())
                .and_then(AssetPredicateView::parse_predicate_value);
            let plan = predicate_view.plan();
            let simple_path = predicate_json
                .as_ref()
                .and_then(asset_predicate_simple_path);

            if let Some(path) = simple_path {
                let iter: Box<dyn Iterator<Item = Asset> + '_> = match path {
                    AssetSimplePath::Definitions(definitions) => {
                        let definitions = definitions.into_iter().collect::<BTreeSet<_>>();
                        if should_scan_assets_directly(
                            world,
                            selected_asset_count_for_definitions(world, &definitions),
                        ) {
                            Box::new(
                                world
                                    .assets_iter()
                                    .filter(move |entry| {
                                        definitions.contains(entry.id().definition())
                                    })
                                    .map(entry_to_asset),
                            )
                        } else {
                            Box::new(
                                world
                                    .asset_entries_by_definition_ids_iter(definitions)
                                    .map(entry_to_asset),
                            )
                        }
                    }
                    AssetSimplePath::Domains(domains) => {
                        let domains = domains.into_iter().collect::<BTreeSet<_>>();
                        if should_scan_assets_directly(
                            world,
                            selected_asset_count_for_domains(world, &domains),
                        ) {
                            Box::new(
                                world
                                    .assets_iter()
                                    .filter(move |entry| {
                                        entry
                                            .id()
                                            .definition()
                                            .try_domain()
                                            .is_some_and(|domain| domains.contains(domain))
                                    })
                                    .map(entry_to_asset),
                            )
                        } else {
                            let mut definitions = BTreeSet::<AssetDefinitionId>::new();
                            for domain in &domains {
                                definitions.extend(
                                    world
                                        .domain_asset_definitions()
                                        .get(domain)
                                        .into_iter()
                                        .flat_map(BTreeSet::iter)
                                        .cloned(),
                                );
                            }
                            Box::new(
                                world
                                    .asset_entries_by_definition_ids_iter(definitions)
                                    .map(entry_to_asset),
                            )
                        }
                    }
                    AssetSimplePath::Ids(asset_ids) => Box::new(
                        world
                            .asset_entries_by_ids_iter(asset_ids)
                            .map(entry_to_asset),
                    ),
                };
                return Ok(iter);
            }

            let iter: Box<dyn Iterator<Item = Asset> + '_> = match plan {
                AssetQueryPlan::Ids(asset_ids) => Box::new(
                    world
                        .asset_entries_by_ids_iter(asset_ids)
                        .map(entry_to_asset),
                ),
                AssetQueryPlan::Subjects {
                    subjects,
                    domains,
                    definitions,
                } => {
                    let subjects = subjects
                        .into_iter()
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>();
                    let domains = domains
                        .map(|domains| Arc::new(domains.into_iter().collect::<BTreeSet<_>>()));
                    let definitions = definitions.map(|definitions| {
                        Arc::new(definitions.into_iter().collect::<BTreeSet<_>>())
                    });
                    if let Some(definitions) = definitions {
                        let definitions = if let Some(domains) = domains.as_ref() {
                            Arc::new(
                                definitions
                                    .iter()
                                    .filter(|definition| {
                                        definition
                                            .try_domain()
                                            .is_some_and(|domain| domains.contains(domain))
                                    })
                                    .cloned()
                                    .collect::<BTreeSet<_>>(),
                            )
                        } else {
                            definitions
                        };
                        Box::new(subjects.into_iter().flat_map(move |subject| {
                            let mut asset_ids = Vec::new();
                            for definition in definitions.iter() {
                                asset_ids.extend(
                                    world
                                        .assets_in_account_by_definition_iter(&subject, definition)
                                        .map(|entry| entry.id().clone()),
                                );
                            }
                            world
                                .asset_entries_by_ids_iter(asset_ids)
                                .map(entry_to_asset)
                        }))
                    } else {
                        Box::new(subjects.into_iter().flat_map(move |subject| {
                            let domains = domains.clone();
                            let asset_ids = world
                                .assets_in_account_iter(&subject)
                                .filter(move |entry| {
                                    domains.as_ref().is_none_or(|domains| {
                                        entry
                                            .id()
                                            .definition()
                                            .try_domain()
                                            .is_some_and(|domain| domains.contains(domain))
                                    })
                                })
                                .map(|entry| entry.id().clone())
                                .collect::<Vec<_>>();
                            world
                                .asset_entries_by_ids_iter(asset_ids)
                                .map(entry_to_asset)
                        }))
                    }
                }
                AssetQueryPlan::Domains {
                    domains,
                    definitions,
                } => {
                    let domains: BTreeSet<_> = domains.into_iter().collect();
                    let definitions: BTreeSet<_> = match definitions {
                        Some(definitions) => definitions
                            .into_iter()
                            .filter(|definition| {
                                definition
                                    .try_domain()
                                    .is_some_and(|domain| domains.contains(domain))
                            })
                            .collect(),
                        None => {
                            let mut definitions = BTreeSet::<AssetDefinitionId>::new();
                            for domain in &domains {
                                definitions.extend(
                                    world
                                        .domain_asset_definitions()
                                        .get(domain)
                                        .into_iter()
                                        .flat_map(BTreeSet::iter)
                                        .cloned(),
                                );
                            }
                            definitions
                        }
                    };
                    Box::new(
                        world
                            .asset_entries_by_definition_ids_iter(definitions)
                            .map(entry_to_asset),
                    )
                }
                AssetQueryPlan::Definitions(definitions) => {
                    let definitions: BTreeSet<_> = definitions.into_iter().collect();
                    Box::new(
                        world
                            .asset_entries_by_definition_ids_iter(definitions)
                            .map(entry_to_asset),
                    )
                }
                AssetQueryPlan::Full => Box::new(world.assets_iter().map(entry_to_asset)),
            };

            let iter: Box<dyn Iterator<Item = Asset> + '_> = Box::new(iter.filter(move |asset| {
                if !predicate_view.matches(asset) {
                    return false;
                }
                if let Some(predicate) = predicate_json.as_ref() {
                    return predicate_matches_asset(predicate, asset);
                }
                filter.applies(asset)
            }));
            Ok(iter)
        }
    }

    impl ValidQuery for FindAssetsByAccountId {
        #[metrics(+"find_assets_by_account_id")]
        fn execute(
            self,
            filter: CompoundPredicate<Asset>,
            state_ro: &impl StateReadOnly,
        ) -> Result<impl Iterator<Item = Asset>, Error> {
            fn entry_to_asset(entry: AssetEntry<'_>) -> Asset {
                Asset {
                    id: entry.id().clone(),
                    value: entry.value().clone().into_inner(),
                }
            }

            let account_id = self.account_id().clone();
            state_ro.world().account(&account_id)?;

            Ok(state_ro
                .world()
                .assets_in_account_iter(&account_id)
                .collect::<Vec<_>>()
                .into_iter()
                .map(entry_to_asset)
                .filter(move |asset| filter.applies(asset)))
        }
    }

    impl ValidSingularQuery for FindAssetById {
        #[metrics(+"find_asset_by_id")]
        fn execute(&self, state_ro: &impl StateReadOnly) -> Result<Asset, Error> {
            let entry = state_ro.world().asset(self.asset_id())?;
            Ok(Asset {
                id: entry.id().clone(),
                value: entry.value().clone().into_inner(),
            })
        }
    }

    impl ValidSingularQuery for FindAssetDefinitionById {
        #[metrics(+"find_asset_definition_by_id")]
        fn execute(&self, state_ro: &impl StateReadOnly) -> Result<AssetDefinition, Error> {
            Ok(state_ro
                .world()
                .asset_definition(self.asset_definition_id())?)
        }
    }

    impl ValidQuery for FindAssetsDefinitions {
        #[metrics(+"find_asset_definitions")]
        fn execute(
            self,
            filter: CompoundPredicate<AssetDefinition>,
            state_ro: &impl StateReadOnly,
        ) -> Result<impl Iterator<Item = AssetDefinition>, Error> {
            let world = state_ro.world();
            let predicate_view = AssetDefinitionPredicateView::from_predicate(&filter);
            let predicate_json = filter
                .json_payload()
                .and_then(|raw| norito::json::from_str(raw).ok())
                .and_then(AssetPredicateView::parse_predicate_value);

            let iter: Box<dyn Iterator<Item = AssetDefinition> + '_> = match predicate_view.plan() {
                AssetDefinitionQueryPlan::Ids(ids) => Box::new(
                    ids.into_iter()
                        .filter_map(move |id| world.asset_definition(&id).ok()),
                ),
                AssetDefinitionQueryPlan::Owners { owners, domains } => {
                    let domains =
                        domains.map(|domains| domains.into_iter().collect::<BTreeSet<_>>());
                    Box::new(owners.into_iter().flat_map(move |owner| {
                        let domains = domains.clone();
                        world
                            .asset_definitions_by_owner()
                            .get(&owner)
                            .into_iter()
                            .flat_map(BTreeSet::iter)
                            .filter(move |definition_id| {
                                domains.as_ref().is_none_or(|domains| {
                                    definition_id
                                        .try_domain()
                                        .is_some_and(|domain| domains.contains(domain))
                                })
                            })
                            .filter_map(|definition_id| world.asset_definition(definition_id).ok())
                            .collect::<Vec<_>>()
                    }))
                }
                AssetDefinitionQueryPlan::Domains(domains) => {
                    Box::new(domains.into_iter().flat_map(move |domain| {
                        world
                            .domain_asset_definitions()
                            .get(&domain)
                            .into_iter()
                            .flat_map(BTreeSet::iter)
                            .filter_map(|definition_id| world.asset_definition(definition_id).ok())
                            .collect::<Vec<_>>()
                    }))
                }
                AssetDefinitionQueryPlan::Full => Box::new(
                    world
                        .asset_definitions()
                        .iter()
                        .filter_map(|(id, _)| world.asset_definition(id).ok()),
                ),
            };

            Ok(iter.filter(move |asset_definition| {
                if let Some(predicate) = predicate_json.as_ref() {
                    predicate_matches_asset_definition(predicate, asset_definition)
                } else {
                    filter.applies(asset_definition)
                }
            }))
        }
    }

    #[cfg(test)]
    mod tests {
        include!("asset/tests/part_1.rs");
        include!("asset/tests/part_2.rs");
    }
}
