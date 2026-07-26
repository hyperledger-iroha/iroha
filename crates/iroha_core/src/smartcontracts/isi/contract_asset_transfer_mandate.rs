//! Contract-only bounded asset-transfer mandate handlers.

use iroha_data_model::{
    contract_asset_transfer_mandate::{
        ContractAssetTransferMandateStatusV1, ContractAssetTransferMandateV1,
    },
    events::data::contract_asset_transfer_mandate::{
        ContractAssetTransferMandateEventV1, ContractAssetTransferMandateExecutionV1,
    },
    isi::contract_asset_transfer_mandate::{
        ExecuteContractAssetTransferMandateV1, RegisterContractAssetTransferMandateV1,
        RevokeContractAssetTransferMandateV1,
    },
    prelude::*,
    query::{
        contract_asset_transfer_mandate::prelude::FindContractAssetTransferMandateByIdV1,
        error::{FindError, QueryExecutionFail},
    },
};
use mv::storage::StorageReadOnly;

use super::{Error, Execute, asset::isi::execute_user_numeric_asset_transfer};
use crate::{
    prelude::ValidSingularQuery,
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
};

fn validation_err(message: impl Into<String>) -> Error {
    iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
        message.into().into(),
    )
}

fn ensure_account_exists(
    world: &impl WorldReadOnly,
    account: &AccountId,
    role: &str,
) -> Result<(), Error> {
    world.account(account).map(|_| ()).map_err(|_| {
        validation_err(format!(
            "contract asset-transfer mandate {role} account not found"
        ))
    })
}

fn ensure_contract_scope_is_live(
    state_transaction: &StateTransaction<'_, '_>,
    record: &ContractAssetTransferMandateV1,
) -> Result<(), Error> {
    let scope = &record.contract_scope;
    let subject = scope.contract_address.subject_id();
    if state_transaction
        .world
        .contract_subject_addresses()
        .get(&subject)
        != Some(&scope.contract_address)
    {
        return Err(validation_err(
            "mandate contract reverse subject binding is missing or inconsistent",
        ));
    }
    if state_transaction
        .world
        .contract_instances()
        .get(&scope.contract_address)
        != Some(&scope.code_hash)
    {
        return Err(validation_err(
            "mandate contract is inactive or its code hash changed",
        ));
    }
    let manifest = state_transaction
        .world
        .contract_manifests()
        .get(&scope.code_hash)
        .ok_or_else(|| validation_err("mandate contract manifest is missing"))?;
    if !manifest.entrypoints.as_ref().is_some_and(|entrypoints| {
        entrypoints
            .iter()
            .any(|entrypoint| entrypoint.name == scope.entrypoint)
    }) {
        return Err(validation_err(
            "mandate contract entrypoint is not declared by the bound code",
        ));
    }
    Ok(())
}

impl Execute for RegisterContractAssetTransferMandateV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        self.intent
            .validate()
            .map_err(|error| validation_err(error.to_string()))?;
        if &self.intent.grantor != authority {
            return Err(validation_err(
                "only the exact source owner may register a contract asset-transfer mandate",
            ));
        }
        if self.mandate_id != self.intent.id() {
            return Err(validation_err(
                "contract asset-transfer mandate id does not match its immutable intent",
            ));
        }
        if state_transaction
            .world
            .contract_asset_transfer_mandates()
            .get(&self.mandate_id)
            .is_some()
        {
            return Err(validation_err(
                "contract asset-transfer mandate id is already registered",
            ));
        }

        ensure_account_exists(&state_transaction.world, &self.intent.grantor, "grantor")?;
        for destination in &self.intent.allowed_destinations {
            ensure_account_exists(&state_transaction.world, destination, "destination")?;
        }
        ensure_account_exists(
            &state_transaction.world,
            &self.intent.contract_scope.contract_address.subject_id(),
            "contract subject",
        )?;
        state_transaction
            .numeric_spec_for(self.intent.source.definition())
            .map_err(Error::from)?;
        let source_scope_hint = match self.intent.source.scope() {
            AssetBalanceScope::Global => None,
            AssetBalanceScope::Dataspace(dataspace) => Some(*dataspace),
        };
        let canonical_source = state_transaction
            .world
            .resolve_asset_id_for_scope_hint(&self.intent.source, source_scope_hint)
            .map_err(Error::from)?;
        if canonical_source != self.intent.source {
            return Err(validation_err(
                "contract asset-transfer mandate source is not canonical for its definition balance policy",
            ));
        }

        let now_ms = state_transaction.block_unix_timestamp_ms();
        if now_ms >= self.intent.expires_at_ms {
            return Err(validation_err(
                "cannot register an already expired contract asset-transfer mandate",
            ));
        }
        let record = ContractAssetTransferMandateV1::from_intent(self.intent, now_ms);
        ensure_contract_scope_is_live(state_transaction, &record)?;
        if state_transaction
            .world
            .contract_asset_transfer_mandates
            .insert(record.id, record.clone())
            .is_some()
        {
            return Err(validation_err(
                "contract asset-transfer mandate duplicate insertion",
            ));
        }
        state_transaction
            .world
            .emit_events(Some(ContractAssetTransferMandateEventV1::Registered(
                record,
            )));
        Ok(())
    }
}

impl Execute for RevokeContractAssetTransferMandateV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut record = state_transaction
            .world
            .contract_asset_transfer_mandates()
            .get(&self.mandate_id)
            .cloned()
            .ok_or_else(|| validation_err("contract asset-transfer mandate not found"))?;
        if &record.grantor != authority {
            return Err(validation_err(
                "only the mandate grantor may revoke remaining authority",
            ));
        }
        if record.status != ContractAssetTransferMandateStatusV1::Active {
            return Err(validation_err(
                "only an active contract asset-transfer mandate may be revoked",
            ));
        }
        if record.revision != self.expected_revision {
            return Err(validation_err(
                "contract asset-transfer mandate revocation compare-and-set mismatch",
            ));
        }
        let next_revision = record
            .revision
            .checked_add(1)
            .ok_or_else(|| validation_err("contract asset-transfer mandate revision overflow"))?;
        record.revision = next_revision;
        record.status = ContractAssetTransferMandateStatusV1::Revoked;
        record.updated_at_ms = state_transaction.block_unix_timestamp_ms();
        state_transaction
            .world
            .contract_asset_transfer_mandates
            .insert(record.id, record.clone());
        state_transaction
            .world
            .emit_events(Some(ContractAssetTransferMandateEventV1::Revoked(record)));
        Ok(())
    }
}

impl Execute for ExecuteContractAssetTransferMandateV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut record = state_transaction
            .world
            .contract_asset_transfer_mandates()
            .get(&self.mandate_id)
            .cloned()
            .ok_or_else(|| validation_err("contract asset-transfer mandate not found"))?;
        if authority != &record.contract_scope.contract_address.subject_id() {
            return Err(validation_err(
                "only the exact mandate contract subject may execute it",
            ));
        }
        if self.source != record.source {
            return Err(validation_err(
                "contract asset-transfer mandate source does not match its exact committed asset",
            ));
        }
        if !record.allowed_destinations.contains(&self.destination) {
            return Err(validation_err(
                "contract asset-transfer mandate destination is not authorized",
            ));
        }
        if self.amount.is_zero() {
            return Err(validation_err(
                "contract asset-transfer mandate execution amount must be non-zero",
            ));
        }
        if self.amount > record.per_use_limit {
            return Err(validation_err(
                "contract asset-transfer mandate per-use limit exceeded",
            ));
        }
        if self.amount > record.remaining_amount {
            return Err(validation_err(
                "contract asset-transfer mandate aggregate limit exceeded",
            ));
        }
        if record.status != ContractAssetTransferMandateStatusV1::Active {
            return Err(validation_err(
                "contract asset-transfer mandate is not active",
            ));
        }
        if record.remaining_uses == 0 || record.remaining_amount.is_zero() {
            return Err(validation_err(
                "contract asset-transfer mandate execution budget is exhausted",
            ));
        }
        if record.revision != self.expected_revision {
            return Err(validation_err(
                "contract asset-transfer mandate execution compare-and-set mismatch",
            ));
        }
        let now_ms = state_transaction.block_unix_timestamp_ms();
        if now_ms < record.valid_from_ms {
            return Err(validation_err(
                "contract asset-transfer mandate is not valid yet",
            ));
        }
        if now_ms >= record.expires_at_ms {
            return Err(validation_err(
                "contract asset-transfer mandate has expired",
            ));
        }
        ensure_contract_scope_is_live(state_transaction, &record)?;

        // Calculate every fallible bookkeeping transition before the balance
        // mutation. The state overlay then applies transfer and consumption as
        // one transaction or rolls both back.
        let remaining_amount = record
            .remaining_amount
            .checked_sub(&self.amount)
            .map_err(|_| validation_err("contract asset-transfer mandate amount underflow"))?;
        let remaining_uses = record
            .remaining_uses
            .checked_sub(1)
            .ok_or_else(|| validation_err("contract asset-transfer mandate use underflow"))?;
        let next_revision = record
            .revision
            .checked_add(1)
            .ok_or_else(|| validation_err("contract asset-transfer mandate revision overflow"))?;

        execute_user_numeric_asset_transfer(
            state_transaction,
            authority,
            record.source.clone(),
            self.destination.clone(),
            self.amount.clone(),
        )?;

        let previous_revision = record.revision;
        record.remaining_amount = remaining_amount;
        record.remaining_uses = remaining_uses;
        record.revision = next_revision;
        if record.remaining_uses == 0 || record.remaining_amount.is_zero() {
            record.status = ContractAssetTransferMandateStatusV1::Consumed;
        }
        record.updated_at_ms = now_ms;
        state_transaction
            .world
            .contract_asset_transfer_mandates
            .insert(record.id, record.clone());
        state_transaction
            .world
            .emit_events(Some(ContractAssetTransferMandateEventV1::Executed(
                ContractAssetTransferMandateExecutionV1 {
                    mandate: record,
                    destination: self.destination,
                    amount: self.amount,
                    evidence_digest: self.evidence_digest,
                    previous_revision,
                },
            )));
        Ok(())
    }
}

impl ValidSingularQuery for FindContractAssetTransferMandateByIdV1 {
    fn execute(
        &self,
        state_ro: &impl StateReadOnly,
    ) -> Result<ContractAssetTransferMandateV1, QueryExecutionFail> {
        state_ro
            .world()
            .contract_asset_transfer_mandates()
            .get(&self.mandate_id)
            .cloned()
            .ok_or_else(|| {
                QueryExecutionFail::Find(FindError::ContractAssetTransferMandate(self.mandate_id))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        block::BlockHeader,
        contract_asset_transfer_mandate::{
            ContractAssetTransferMandateIdV1, ContractAssetTransferMandateIntentV1,
        },
        isi::SetAssetTransferFreeze,
        smart_contract::{
            ContractAddress, ContractEntrypointScopeV1,
            manifest::{ContractManifest, EntryPointKind, EntrypointDescriptor},
        },
    };
    use nonzero_ext::nonzero;

    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::code::ContractSubjectBinding,
        state::{State, World},
    };

    #[derive(Clone)]
    struct TestIds {
        grantor: AccountId,
        destination: AccountId,
        second_destination: AccountId,
        attacker: AccountId,
        definition: AssetDefinitionId,
        source: AssetId,
        contract_scope: ContractEntrypointScopeV1,
        contract_subject: AccountId,
    }

    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("fixture key")
                .public_key()
                .clone(),
        )
    }

    fn fixture() -> (State, TestIds) {
        let grantor = account(1);
        let deployer = account(2);
        let destination = account(3);
        let second_destination = account(4);
        let attacker = account(5);
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &deployer,
            9,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let contract_subject = contract_address.subject_id();
        let code_hash = Hash::new(b"contract-asset-transfer-mandate-fixture-code");
        let contract_scope = ContractEntrypointScopeV1 {
            contract_address,
            code_hash,
            entrypoint: "execute_order".to_owned(),
        };
        let domain_id = DomainId::try_new("cbdc", "universal").expect("domain");
        let definition =
            AssetDefinitionId::new(domain_id.clone(), "ils".parse().expect("asset name"));
        let source = AssetId::new(definition.clone(), grantor.clone());
        let world = World::with_assets(
            [Domain::new(domain_id).build(&grantor)],
            [
                Account::new(grantor.clone()).build(&grantor),
                Account::new(deployer).build(&grantor),
                Account::new(destination.clone()).build(&destination),
                Account::new(second_destination.clone()).build(&second_destination),
                Account::new(attacker.clone()).build(&attacker),
                Account::new(contract_subject.clone()).build(&grantor),
            ],
            [AssetDefinition::numeric(definition.clone())
                .with_name("Digital ILS".to_owned())
                .build(&grantor)],
            [Asset::new(source.clone(), Quantity::from(100_u32))],
            [],
        );
        (
            State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            ),
            TestIds {
                grantor,
                destination,
                second_destination,
                attacker,
                definition,
                source,
                contract_scope,
                contract_subject,
            },
        )
    }

    fn intent(ids: &TestIds) -> ContractAssetTransferMandateIntentV1 {
        ContractAssetTransferMandateIntentV1 {
            grantor: ids.grantor.clone(),
            source: ids.source.clone(),
            contract_scope: ids.contract_scope.clone(),
            allowed_destinations: BTreeSet::from([
                ids.destination.clone(),
                ids.second_destination.clone(),
            ]),
            per_use_limit: Quantity::from(6_u32),
            aggregate_limit: Quantity::from(10_u32),
            initial_uses: 3,
            valid_from_ms: 50,
            expires_at_ms: 1_000,
            authorization_digest: Hash::new(b"user-visible-authorization"),
            nonce: 17,
        }
    }

    fn transaction_header(timestamp_ms: u64) -> BlockHeader {
        BlockHeader::new(nonzero!(1_u64), None, None, None, timestamp_ms, 0)
    }

    fn seed_call_hash(transaction: &mut StateTransaction<'_, '_>) {
        transaction.tx_call_hash = Some(Hash::new(b"contract-mandate-test-call"));
    }

    fn seed_live_contract(transaction: &mut StateTransaction<'_, '_>, ids: &TestIds) {
        let address = ids.contract_scope.contract_address.clone();
        transaction
            .world
            .contract_subject_bindings
            .insert(address.clone(), ContractSubjectBinding::new(&address));
        transaction
            .world
            .contract_subject_addresses
            .insert(ids.contract_subject.clone(), address.clone());
        transaction
            .world
            .contract_instances
            .insert(address, ids.contract_scope.code_hash);
        transaction.world.contract_manifests.insert(
            ids.contract_scope.code_hash,
            ContractManifest {
                seiyaku_name: Some("MandateFixture".to_owned()),
                code_hash: Some(ids.contract_scope.code_hash),
                abi_hash: Some(Hash::prehashed(ivm::syscalls::compute_abi_hash(
                    ivm::SyscallPolicy::AbiV1,
                ))),
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                entrypoints: Some(vec![EntrypointDescriptor {
                    name: ids.contract_scope.entrypoint.clone(),
                    kind: EntryPointKind::Kotoage,
                    params: Vec::new(),
                    argument_schema: None,
                    return_type: None,
                    return_schema: None,
                    permission: Some("ExecuteMandate".to_owned()),
                    read_keys: Vec::new(),
                    write_keys: Vec::new(),
                    access_hints_complete: Some(false),
                    access_hints_skipped: Vec::new(),
                    triggers: Vec::new(),
                }]),
                states: None,
                error_codes: None,
                kotoba: None,
                provenance: None,
            },
        );
    }

    fn balance(transaction: &StateTransaction<'_, '_>, asset_id: &AssetId) -> Quantity {
        transaction
            .world
            .assets
            .get(asset_id)
            .map(|entry| entry.as_ref().clone())
            .unwrap_or_else(Quantity::zero)
    }

    fn record(
        transaction: &StateTransaction<'_, '_>,
        id: ContractAssetTransferMandateIdV1,
    ) -> ContractAssetTransferMandateV1 {
        transaction
            .world
            .contract_asset_transfer_mandates()
            .get(&id)
            .cloned()
            .expect("mandate record")
    }

    fn execution(
        record: &ContractAssetTransferMandateV1,
        destination: AccountId,
        amount: u32,
    ) -> ExecuteContractAssetTransferMandateV1 {
        ExecuteContractAssetTransferMandateV1::new(
            record.id,
            record.source.clone(),
            destination,
            Quantity::from(amount),
            Hash::new(b"execution-evidence"),
            record.revision,
        )
    }

    #[test]
    fn registration_requires_grantor_canonical_id_and_live_exact_contract() {
        let (state, ids) = fixture();
        let mut block = state.block(transaction_header(100));
        let mut transaction = block.transaction();
        seed_live_contract(&mut transaction, &ids);
        let canonical = RegisterContractAssetTransferMandateV1::new(intent(&ids));
        let id = canonical.mandate_id;

        canonical
            .clone()
            .execute(&ids.attacker, &mut transaction)
            .expect_err("non-grantor registration must fail");
        assert!(
            transaction
                .world
                .contract_asset_transfer_mandates()
                .get(&id)
                .is_none()
        );

        let mut forged = canonical.clone();
        forged.mandate_id = ContractAssetTransferMandateIdV1::new(Hash::new(b"forged-id"));
        forged
            .execute(&ids.grantor, &mut transaction)
            .expect_err("forged id must fail");
        assert!(
            transaction
                .world
                .contract_asset_transfer_mandates()
                .get(&id)
                .is_none()
        );

        transaction.world.contract_instances.insert(
            ids.contract_scope.contract_address.clone(),
            Hash::new(b"substituted-code"),
        );
        canonical
            .clone()
            .execute(&ids.grantor, &mut transaction)
            .expect_err("changed code binding must fail");
        assert!(
            transaction
                .world
                .contract_asset_transfer_mandates()
                .get(&id)
                .is_none()
        );
        transaction.world.contract_instances.insert(
            ids.contract_scope.contract_address.clone(),
            ids.contract_scope.code_hash,
        );

        canonical
            .clone()
            .execute(&ids.grantor, &mut transaction)
            .expect("canonical registration succeeds");
        let stored = record(&transaction, id);
        assert_eq!(stored.revision, 0);
        assert_eq!(stored.remaining_uses, 3);
        assert_eq!(stored.remaining_amount, Quantity::from(10_u32));
        assert_eq!(
            FindContractAssetTransferMandateByIdV1::new(id)
                .execute(&transaction)
                .expect("canonical singular query"),
            stored
        );
        assert!(matches!(
            FindContractAssetTransferMandateByIdV1::new(ContractAssetTransferMandateIdV1::new(
                Hash::new(b"missing-mandate")
            ))
            .execute(&transaction),
            Err(QueryExecutionFail::Find(
                FindError::ContractAssetTransferMandate(_)
            ))
        ));
        canonical
            .execute(&ids.grantor, &mut transaction)
            .expect_err("duplicate registration must fail");
        assert_eq!(record(&transaction, id), stored);
    }

    #[test]
    fn exact_terms_limits_aggregate_budget_and_revision_cas_are_atomic() {
        let (state, ids) = fixture();
        let mut block = state.block(transaction_header(100));
        let mut transaction = block.transaction();
        seed_call_hash(&mut transaction);
        seed_live_contract(&mut transaction, &ids);
        let registration = RegisterContractAssetTransferMandateV1::new(intent(&ids));
        let id = registration.mandate_id;
        registration
            .execute(&ids.grantor, &mut transaction)
            .expect("register");
        let initial = record(&transaction, id);
        let canonical = execution(&initial, ids.destination.clone(), 6);

        crate::executor::Executor::Initial
            .execute_instruction(
                &mut transaction,
                &ids.contract_subject,
                InstructionBox::from(canonical.clone()),
            )
            .expect_err("top-level subject impersonation must fail without a contract frame");
        assert_eq!(record(&transaction, id), initial);
        assert_eq!(balance(&transaction, &ids.source), Quantity::from(100_u32));

        canonical
            .clone()
            .execute(&ids.attacker, &mut transaction)
            .expect_err("wrong contract subject must fail");

        let mut adversarial = Vec::new();
        let mut wrong_source = canonical.clone();
        wrong_source.source = AssetId::new(ids.definition.clone(), ids.attacker.clone());
        adversarial.push(wrong_source);
        let mut wrong_destination = canonical.clone();
        wrong_destination.destination = ids.attacker.clone();
        adversarial.push(wrong_destination);
        let mut zero_amount = canonical.clone();
        zero_amount.amount = Quantity::zero();
        adversarial.push(zero_amount);
        let mut over_per_use = canonical.clone();
        over_per_use.amount = Quantity::from(7_u32);
        adversarial.push(over_per_use);
        let mut stale_revision = canonical.clone();
        stale_revision.expected_revision = 1;
        adversarial.push(stale_revision);

        for attempt in adversarial {
            attempt
                .execute(&ids.contract_subject, &mut transaction)
                .expect_err("rebound or out-of-budget terms must fail");
            assert_eq!(record(&transaction, id), initial);
            assert_eq!(balance(&transaction, &ids.source), Quantity::from(100_u32));
        }

        canonical
            .clone()
            .execute(&ids.contract_subject, &mut transaction)
            .expect("first exact execution");
        let after_first = record(&transaction, id);
        assert_eq!(after_first.revision, 1);
        assert_eq!(after_first.remaining_uses, 2);
        assert_eq!(after_first.remaining_amount, Quantity::from(4_u32));
        assert_eq!(balance(&transaction, &ids.source), Quantity::from(94_u32));
        let destination_asset = AssetId::new(ids.definition.clone(), ids.destination.clone());
        assert_eq!(
            balance(&transaction, &destination_asset),
            Quantity::from(6_u32)
        );

        canonical
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("stale replay must fail");
        assert_eq!(record(&transaction, id), after_first);

        execution(&after_first, ids.second_destination.clone(), 5)
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("remaining aggregate budget must be enforced");
        assert_eq!(record(&transaction, id), after_first);

        execution(&after_first, ids.second_destination.clone(), 4)
            .execute(&ids.contract_subject, &mut transaction)
            .expect("second exact execution exhausts aggregate budget");
        let consumed = record(&transaction, id);
        assert_eq!(consumed.revision, 2);
        assert_eq!(consumed.remaining_uses, 1);
        assert_eq!(consumed.remaining_amount, Quantity::zero());
        assert_eq!(
            consumed.status,
            ContractAssetTransferMandateStatusV1::Consumed
        );
        assert!(consumed.validate().is_ok());
        assert_eq!(balance(&transaction, &ids.source), Quantity::from(90_u32));
        let second_destination_asset =
            AssetId::new(ids.definition.clone(), ids.second_destination.clone());
        assert_eq!(
            balance(&transaction, &second_destination_asset),
            Quantity::from(4_u32)
        );
        execution(&consumed, ids.destination.clone(), 1)
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("consumed mandate must never replay");
    }

    #[test]
    fn revocation_is_grantor_only_revision_guarded_and_irreversible() {
        let (state, ids) = fixture();
        let mut block = state.block(transaction_header(100));
        let mut transaction = block.transaction();
        seed_live_contract(&mut transaction, &ids);
        let registration = RegisterContractAssetTransferMandateV1::new(intent(&ids));
        let id = registration.mandate_id;
        registration
            .execute(&ids.grantor, &mut transaction)
            .expect("register");

        RevokeContractAssetTransferMandateV1::new(id, 0)
            .execute(&ids.attacker, &mut transaction)
            .expect_err("non-grantor cannot revoke");
        RevokeContractAssetTransferMandateV1::new(id, 1)
            .execute(&ids.grantor, &mut transaction)
            .expect_err("stale revocation revision must fail");
        RevokeContractAssetTransferMandateV1::new(id, 0)
            .execute(&ids.grantor, &mut transaction)
            .expect("exact revision revocation");

        let revoked = record(&transaction, id);
        assert_eq!(revoked.revision, 1);
        assert_eq!(
            revoked.status,
            ContractAssetTransferMandateStatusV1::Revoked
        );
        assert!(revoked.validate().is_ok());
        RevokeContractAssetTransferMandateV1::new(id, 1)
            .execute(&ids.grantor, &mut transaction)
            .expect_err("revocation cannot replay");
        execution(&revoked, ids.destination.clone(), 1)
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("revoked mandate cannot execute");
        assert_eq!(record(&transaction, id), revoked);
    }

    #[test]
    fn ledger_time_bounds_fail_without_consuming_or_transferring() {
        let (state, ids) = fixture();
        let mut block = state.block(transaction_header(100));
        let mut transaction = block.transaction();
        seed_call_hash(&mut transaction);
        seed_live_contract(&mut transaction, &ids);

        let mut expired_intent = intent(&ids);
        expired_intent.valid_from_ms = 50;
        expired_intent.expires_at_ms = 100;
        expired_intent.nonce = 18;
        let expired = RegisterContractAssetTransferMandateV1::new(expired_intent);
        let expired_id = expired.mandate_id;
        expired
            .execute(&ids.grantor, &mut transaction)
            .expect_err("registration at the exclusive expiry boundary must fail");
        assert!(
            transaction
                .world
                .contract_asset_transfer_mandates()
                .get(&expired_id)
                .is_none()
        );

        let mut future_intent = intent(&ids);
        future_intent.valid_from_ms = 200;
        future_intent.expires_at_ms = 300;
        future_intent.nonce = 19;
        let future = RegisterContractAssetTransferMandateV1::new(future_intent);
        let future_id = future.mandate_id;
        future
            .execute(&ids.grantor, &mut transaction)
            .expect("future mandate registration is allowed");
        let before = record(&transaction, future_id);
        execution(&before, ids.destination.clone(), 2)
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("execution before inclusive valid-from must fail");
        assert_eq!(record(&transaction, future_id), before);
        assert_eq!(balance(&transaction, &ids.source), Quantity::from(100_u32));
    }

    #[test]
    fn ordinary_transfer_freeze_failure_does_not_consume_mandate() {
        let (state, ids) = fixture();
        let mut block = state.block(transaction_header(100));
        let mut transaction = block.transaction();
        seed_call_hash(&mut transaction);
        seed_live_contract(&mut transaction, &ids);
        let registration = RegisterContractAssetTransferMandateV1::new(intent(&ids));
        let id = registration.mandate_id;
        registration
            .execute(&ids.grantor, &mut transaction)
            .expect("register");
        SetAssetTransferFreeze::new(
            ids.grantor.clone(),
            ids.definition.clone(),
            true,
            Some("court review".to_owned()),
        )
        .execute(&ids.grantor, &mut transaction)
        .expect("source owner freezes outbound transfers");
        let before = record(&transaction, id);

        let error = execution(&before, ids.destination.clone(), 2)
            .execute(&ids.contract_subject, &mut transaction)
            .expect_err("ordinary transfer freeze must block mandate");
        assert!(error.to_string().contains("frozen"));
        assert_eq!(record(&transaction, id), before);
        assert_eq!(balance(&transaction, &ids.source), Quantity::from(100_u32));
    }
}
