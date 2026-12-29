#[path = "../cancellation.rs"]
mod cancellation;

use super::*;
use crate::{
    executor::Executor,
    kura::Kura,
    query::store::LiveQueryStore,
    sns::{
        SnsNamespace, get_name_record, policy_by_id, quote_resolved_name_registration,
        seed_default_namespace_policies, sync_default_namespace_policy_payment_asset,
    },
    state::{State, World},
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    ChainId, IntoKeyValue, Registrable,
    account::{
        Account, AccountController, AccountId, MultisigMember, MultisigPolicy,
        rekey::{AccountAlias, AccountAliasDomain, AccountRekeyTransitionProvenance},
    },
    alias_setup::{
        AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasIntentV1,
        AliasLeaseAcquisitionV1, AliasQuoteGuardV1, ResolvedAccountAliasV1,
    },
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
    block::BlockHeader,
    domain::DomainId,
    isi::{
        AddSignatory, ExecuteTrigger, Grant, Mint, RemoveSignatory, SetAccountQuorum, SetKeyValue,
        alias_setup::EnsureAlias,
        settlement::{
            FxCorridorSettlementDetails, SettlementKind, SettlementLeg, SettlementLegRole,
            SettlementLegSnapshot, SettlementPlan, SettlementReceipt,
        },
    },
    nexus::{DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, UniversalAccountId},
    permission::Permission,
    prelude::{Domain, InstructionBox, Quantity, Register},
    transaction::IvmBytecode,
};
use iroha_executor_data_model::isi::multisig::{
    DEFAULT_MULTISIG_TTL_MS, MultisigApprove, MultisigCancel, MultisigPropose, MultisigRegister,
    MultisigSpec,
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanManageAccountAlias, CanRegisterAccount,
};
use mv::storage::StorageReadOnly;
use std::{
    collections::BTreeMap,
    num::{NonZeroU16, NonZeroU64},
};
fn new_account_id(key_pair: &KeyPair) -> AccountId {
    AccountId::new(key_pair.public_key().clone())
}
fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("multisig ISI fixture key generation should succeed")
}

fn random_account_id() -> AccountId {
    new_account_id(&checked_keypair())
}

#[test]
fn checked_keypair_helper_preserves_default_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
}

fn register_account_in_domain(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    _domain_id: &iroha_data_model::domain::DomainId,
    account_id: &AccountId,
    label: &str,
) {
    Register::account(iroha_data_model::account::NewAccount::new(
        account_id.clone(),
    ))
    .execute(authority, state_transaction)
    .expect(label);
}

fn register_multisig_account(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner_id: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
    spec: &MultisigSpec,
    label: &str,
) -> AccountId {
    let multisig_key = checked_keypair();
    let multisig_id = new_account_id(&multisig_key);
    let mut metadata = Metadata::default();
    metadata.insert(spec_key(), Json::new(spec.clone()));
    metadata.insert(
        (*MULTISIG_HOME_DOMAIN_KEY).clone(),
        Json::new(Some(domain_id.clone())),
    );
    Register::account(
        iroha_data_model::account::NewAccount::new(multisig_id.clone()).with_metadata(metadata),
    )
    .execute(owner_id, state_transaction)
    .expect(label);
    let updated_account =
        rekey_multisig_account(state_transaction, &multisig_id, Some(domain_id), spec)
            .expect("rekey multisig account");
    persist_multisig_account_state(
        state_transaction,
        None,
        &MultisigAccountState::new(updated_account.clone(), domain_id.clone(), spec.clone()),
    )
    .expect("persist multisig account state");
    materialize_missing_signatory_accounts(
        state_transaction,
        Some(domain_id),
        &updated_account,
        spec,
    )
    .expect("materialize signatory accounts");
    configure_roles(
        state_transaction,
        owner_id,
        Some(domain_id),
        &updated_account,
        spec,
    )
    .expect("configure multisig roles");
    updated_account
}

fn install_trigger_contract(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    signing_keypair: &KeyPair,
    code: Vec<u8>,
    mut manifest: iroha_data_model::smart_contract::manifest::ContractManifest,
    nonce: u64,
) -> (
    IvmBytecode,
    iroha_data_model::smart_contract::ContractAddress,
) {
    let code_hash = ivm::contract_code_hash(&code);
    let bytecode = IvmBytecode::from_compiled(code.clone());
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive trigger contract address");
    Register::account(iroha_data_model::account::NewAccount::new(
        contract_address.subject_id(),
    ))
    .execute(authority, state_transaction)
    .expect("register trigger contract subject");
    let deployment_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    Grant::account_permission(deployment_permission, authority.clone())
        .execute(authority, state_transaction)
        .expect("grant trigger contract deployment permission");
    let registered_hash =
        crate::smartcontracts::code::register_code_bytes(authority, code, state_transaction)
            .expect("register trigger contract bytecode");
    assert_eq!(registered_hash, code_hash);
    manifest.code_hash = Some(code_hash);
    crate::smartcontracts::code::register_manifest(
        authority,
        manifest.signed(signing_keypair),
        state_transaction,
    )
    .expect("register trigger contract manifest");
    crate::smartcontracts::code::activate_instance(
        authority,
        contract_address.clone(),
        code_hash,
        state_transaction,
    )
    .expect("activate trigger contract");
    (bytecode, contract_address)
}

fn bind_account_label(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    account_id: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
    label: &str,
) -> AccountAlias {
    bind_account_label_in_dataspace(
        state_transaction,
        authority,
        account_id,
        domain_id,
        DataSpaceId::UNIVERSAL,
        label,
    )
}

fn bind_account_label_in_dataspace(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    account_id: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
    dataspace: DataSpaceId,
    label: &str,
) -> AccountAlias {
    let _ = authority;
    let label = AccountAlias::new(
        label.parse().expect("account label name"),
        Some(AccountAliasDomain::new(domain_id.name().clone())),
        dataspace,
    );
    let selector =
        crate::sns::selector_for_account_alias(&label, &state_transaction.nexus.dataspace_catalog)
            .expect("account alias selector");
    let address = iroha_data_model::account::AccountAddress::from_account_id(account_id)
        .expect("account address");
    let lease = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        account_id.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    state_transaction.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&lease),
    );
    state_transaction
        .world
        .account_mut(account_id)
        .expect("registered account")
        .set_label(Some(label.clone()));
    state_transaction
        .world
        .insert_account_alias_binding(label.clone(), account_id.clone());
    state_transaction.world.account_rekey_records.insert(
        label.clone(),
        iroha_data_model::account::rekey::AccountRekeyRecord::new(
            label.clone(),
            account_id.clone(),
        ),
    );
    label
}

fn account_alias_lease_record(
    state_transaction: &StateTransaction<'_, '_>,
    alias: &AccountAlias,
) -> iroha_data_model::sns::NameRecordV1 {
    let selector =
        crate::sns::selector_for_account_alias(alias, &state_transaction.nexus.dataspace_catalog)
            .expect("account alias selector");
    let bytes = state_transaction
        .world
        .smart_contract_state
        .get(&crate::sns::record_storage_key(&selector))
        .expect("account alias lease");
    let mut slice = bytes.as_slice();
    let record = norito::codec::Decode::decode(&mut slice).expect("decode account alias lease");
    assert!(slice.is_empty(), "account alias lease must be canonical");
    record
}

fn assert_account_rekey_not_applied(
    state_transaction: &StateTransaction<'_, '_>,
    old_account: &AccountId,
    new_account: &AccountId,
    aliases: &[AccountAlias],
) {
    assert!(
        state_transaction.world.account(old_account).is_ok(),
        "failed rekey must retain the old account"
    );
    assert!(
        state_transaction.world.account(new_account).is_err(),
        "failed rekey must not materialize the new account"
    );
    for alias in aliases {
        assert_eq!(
            state_transaction.world.account_aliases.get(alias),
            Some(old_account),
            "failed rekey must preserve alias target"
        );
        assert_eq!(
            state_transaction
                .world
                .account_rekey_records
                .get(alias)
                .expect("account rekey record")
                .active_account_id,
            *old_account,
            "failed rekey must preserve the active rekey-record account"
        );
    }
}

fn load_signatory_memberships(
    state_transaction: &StateTransaction<'_, '_>,
    signatory: &AccountId,
) -> BTreeSet<AccountId> {
    load_multisig_signatory_memberships(state_transaction, signatory)
        .expect("load signatory memberships")
}

fn multisig_policy_for_members(members: &[(&KeyPair, u16)]) -> MultisigPolicy {
    MultisigPolicy::new(
        u16::try_from(members.len()).expect("member count fits u16"),
        members
            .iter()
            .map(|(key_pair, weight)| {
                MultisigMember::new(key_pair.public_key().clone(), *weight)
                    .expect("valid multisig member")
            })
            .collect(),
    )
    .expect("valid multisig policy")
}

fn seed_domain_name_lease(
    world: &mut World,
    owner: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
) {
    let (key, value) = domain_name_lease_entry(owner, domain_id);
    world
        .smart_contract_state_mut_for_testing()
        .insert(key, value);
}

fn domain_name_lease_entry(
    owner: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
) -> (iroha_data_model::state_path::StatePath, Vec<u8>) {
    let selector = crate::sns::selector_for_domain(domain_id).expect("selector");
    let address =
        iroha_data_model::account::AccountAddress::from_account_id(owner).expect("address");
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    (
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    )
}

fn seed_domain_name_lease_tx(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
) {
    let (key, value) = domain_name_lease_entry(owner, domain_id);
    state_transaction
        .world
        .smart_contract_state
        .insert(key, value);
}

fn durable_int_value(bytes: &[u8]) -> i64 {
    use ivm::state_value::{
        StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    };

    // Typed durable state stores a schema-bound Norito record. The authenticated
    // pointer-ABI envelope is the record's leaf atom, not the outer storage bytes.
    let schema = StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Int)],
    };
    let schema_bytes = norito::to_bytes(&schema).expect("encode durable int schema");
    let record: StateValueRecordV1 =
        norito::decode_from_bytes(bytes).expect("decode durable int state record");
    assert_eq!(
        norito::to_bytes(&record).expect("re-encode durable int state record"),
        bytes,
        "durable int state record must use canonical Norito encoding"
    );
    assert_eq!(
        record.schema_hash,
        state_value_schema_hash_v1(&schema_bytes),
        "durable int state record must bind the exact Int schema"
    );
    assert!(
        schema.validate_atoms(&record.atoms),
        "durable int state record must match the Int atom stream"
    );
    let [StateValueAtomV1::Pointer(envelope)] = record.atoms.as_slice() else {
        panic!("durable int state record must contain one pointer atom");
    };
    ivm::numeric_tlv::decode_int_bytes(envelope)
        .expect("decode canonical durable int pointer")
        .try_to_i64()
        .expect("test durable int value fits i64")
}

fn durable_state_values_under_contract_prefix(
    state_transaction: &StateTransaction<'_, '_>,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    prefix: &str,
) -> Vec<Vec<u8>> {
    let scope_digest = hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
    let physical_prefix = format!("sc/{scope_digest}/{prefix}");
    let prefix_with_child = format!("{physical_prefix}/");
    state_transaction
        .world
        .smart_contract_state
        .iter()
        .filter_map(|(key, value)| {
            let key = key.as_ref();
            (key == physical_prefix || key.starts_with(prefix_with_child.as_str()))
                .then(|| value.clone())
        })
        .collect()
}

fn register_domain_with_name_lease(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
    label: &str,
) {
    seed_domain_name_lease_tx(state_transaction, authority, domain_id);
    Register::domain(Domain::new(domain_id.clone()))
        .execute(authority, state_transaction)
        .expect(label);
}

enum TestDomainRegistration {
    WithNameLease,
    Plain,
}

fn register_domain_accounts(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    domain_id: &DomainId,
    registration: TestDomainRegistration,
    accounts: &[(&AccountId, &str)],
) {
    match registration {
        TestDomainRegistration::WithNameLease => register_domain_with_name_lease(
            state_transaction,
            authority,
            domain_id,
            "domain registration",
        ),
        TestDomainRegistration::Plain => Register::domain(Domain::new(domain_id.clone()))
            .execute(authority, state_transaction)
            .expect("domain registration"),
    }
    for (account_id, label) in accounts {
        register_account_in_domain(state_transaction, authority, domain_id, account_id, label);
    }
}

fn multisig_state(world: World, chain_id: &str) -> State {
    State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.parse::<ChainId>().expect("valid test chain id"),
    )
}

fn blank_multisig_state(chain_id: &str) -> State {
    multisig_state(World::new(), chain_id)
}

fn test_block(state: &State, height: u64, creation_time_ms: u64) -> crate::state::StateBlock<'_> {
    state.block(BlockHeader::new(
        NonZeroU64::new(height).expect("test block height must be non-zero"),
        None,
        None,
        None,
        creation_time_ms,
        0,
    ))
}

fn register_owner_in_domain(
    state_transaction: &mut StateTransaction<'_, '_>,
    domain_name: &str,
) -> (KeyPair, AccountId, DomainId) {
    let domain_id = DomainId::try_new(domain_name, "universal").expect("test domain");
    let (owner, owner_id) = register_domain_owner(state_transaction, &domain_id);
    (owner, owner_id, domain_id)
}

fn register_domain_owner(
    state_transaction: &mut StateTransaction<'_, '_>,
    domain_id: &DomainId,
) -> (KeyPair, AccountId) {
    let owner = checked_keypair();
    let owner_id = new_account_id(&owner);
    register_domain_accounts(
        state_transaction,
        &owner_id,
        domain_id,
        TestDomainRegistration::WithNameLease,
        &[(&owner_id, "register owner")],
    );
    (owner, owner_id)
}

fn register_random_signer(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner_id: &AccountId,
    domain_id: &DomainId,
    label: &str,
) -> (KeyPair, AccountId) {
    let signer = checked_keypair();
    let signer_id = new_account_id(&signer);
    register_account_in_domain(state_transaction, owner_id, domain_id, &signer_id, label);
    (signer, signer_id)
}

fn register_two_signer_domain(
    state_transaction: &mut StateTransaction<'_, '_>,
    domain_id: &DomainId,
) -> (AccountId, AccountId) {
    let signer1_id = random_account_id();
    let signer2_id = random_account_id();
    register_domain_accounts(
        state_transaction,
        &signer1_id,
        domain_id,
        TestDomainRegistration::WithNameLease,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
        ],
    );
    (signer1_id, signer2_id)
}

fn register_accounts_in_domain(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner_id: &AccountId,
    domain_id: &DomainId,
    account_ids: &[&AccountId],
) {
    for account_id in account_ids {
        register_account_in_domain(
            state_transaction,
            owner_id,
            domain_id,
            account_id,
            "register signer",
        );
    }
}

fn test_multisig_spec(signatories: BTreeMap<AccountId, u8>, quorum: u16) -> MultisigSpec {
    MultisigSpec {
        signatories,
        quorum: NonZeroU16::new(quorum).expect("non-zero multisig quorum"),
        transaction_ttl_ms: NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS)
            .expect("non-zero multisig ttl"),
    }
}

fn register_two_signer_multisig(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner_id: &AccountId,
    domain_id: &DomainId,
    signers: [&AccountId; 2],
    quorum: u16,
) -> (MultisigSpec, AccountId) {
    let spec = test_multisig_spec(
        BTreeMap::from([(signers[0].clone(), 1), (signers[1].clone(), 1)]),
        quorum,
    );
    let multisig_id = register_multisig_account(
        state_transaction,
        owner_id,
        domain_id,
        &spec,
        "register multisig account",
    );
    (spec, multisig_id)
}

struct SingleSignerMultisigFixture {
    owner_id: AccountId,
    signer_id: AccountId,
    spec: MultisigSpec,
    multisig_id: AccountId,
}

fn register_single_signer_multisig(
    state_transaction: &mut StateTransaction<'_, '_>,
    domain_id: &DomainId,
    registration_label: &'static str,
) -> SingleSignerMultisigFixture {
    let (_, owner_id) = register_domain_owner(state_transaction, domain_id);
    let (_, signer_id) =
        register_random_signer(state_transaction, &owner_id, domain_id, "register signer");
    let spec = test_multisig_spec(BTreeMap::from([(signer_id.clone(), 1)]), 1);
    execute_register(
        state_transaction,
        &owner_id,
        MultisigRegister::with_account(random_account_id(), domain_id.clone(), spec.clone()),
    )
    .expect(registration_label);
    let multisig_id = AccountId::new_multisig(multisig_policy_from_spec(&spec).expect("policy"));
    SingleSignerMultisigFixture {
        owner_id,
        signer_id,
        spec,
        multisig_id,
    }
}

fn assert_rekeyed_alias_proposal(
    state_transaction: &StateTransaction<'_, '_>,
    alias: &AccountAlias,
    previous_account: &AccountId,
    active_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
    proposer: &AccountId,
) {
    let rekey_record = state_transaction
        .world
        .account_rekey_records
        .get(alias)
        .expect("alias rekey record");
    assert_eq!(&rekey_record.active_account_id, active_account);
    assert_eq!(
        rekey_record.previous_account_ids,
        vec![previous_account.clone()],
        "rekey record should retain the prior concrete multisig account"
    );
    let proposal = proposal_value(state_transaction, active_account, instructions_hash)
        .expect("proposal should move to the rekeyed account");
    assert_eq!(
        proposal.approvals,
        BTreeSet::from([proposer.clone()]),
        "existing approvals should survive multisig rekey"
    );
}

fn assert_proposal_executed_or_pruned(
    state_transaction: &StateTransaction<'_, '_>,
    account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) {
    match proposal_value(state_transaction, account, instructions_hash) {
        Ok(proposal) => assert!(matches!(proposal.is_relayed, Some(true))),
        Err(ValidationFail::QueryFailed(QueryExecutionFail::Find(FindError::MetadataKey(_))))
        | Err(ValidationFail::QueryFailed(QueryExecutionFail::NotFound)) => {}
        Err(err) => panic!("unexpected proposal state after approval: {err:?}"),
    }
}

fn propose_empty(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposer: &AccountId,
    multisig_id: &AccountId,
    label: &str,
) -> HashOf<Vec<InstructionBox>> {
    let instructions = Vec::new();
    let instructions_hash = HashOf::new(&instructions);
    execute_propose(
        state_transaction,
        proposer,
        &MultisigPropose::new(multisig_id.clone(), instructions, None),
    )
    .expect(label);
    instructions_hash
}

enum AliasMutationSetup {
    AddSignatory,
    RemoveSignatory,
    SetQuorum,
}

struct AliasMutationFixture {
    owner_id: AccountId,
    signer1_id: AccountId,
    signer2_id: AccountId,
    signer3: KeyPair,
    signer3_id: AccountId,
    spec: MultisigSpec,
    multisig_id: AccountId,
    alias: AccountAlias,
    instructions_hash: HashOf<Vec<InstructionBox>>,
}

fn alias_mutation_fixture(
    state_transaction: &mut StateTransaction<'_, '_>,
    setup: AliasMutationSetup,
) -> AliasMutationFixture {
    let (plain_domain, include_third_signer, quorum) = match setup {
        AliasMutationSetup::AddSignatory => (false, false, 2),
        AliasMutationSetup::RemoveSignatory => (false, true, 2),
        AliasMutationSetup::SetQuorum => (true, true, 3),
    };
    let (owner_id, domain_id) = if plain_domain {
        let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
        let owner_key = checked_keypair();
        let owner_id = new_account_id(&owner_key);
        register_domain_accounts(
            state_transaction,
            &owner_id,
            &domain_id,
            TestDomainRegistration::Plain,
            &[(&owner_id, "register owner")],
        );
        (owner_id, domain_id)
    } else {
        let (_, owner_id, domain_id) = register_owner_in_domain(state_transaction, "wonderland");
        (owner_id, domain_id)
    };

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer3 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let signer3_id = new_account_id(&signer3);
    register_accounts_in_domain(
        state_transaction,
        &owner_id,
        &domain_id,
        &[&signer1_id, &signer2_id, &signer3_id],
    );

    let signatories = if include_third_signer {
        BTreeMap::from([
            (signer1_id.clone(), 1),
            (signer2_id.clone(), 1),
            (signer3_id.clone(), 1),
        ])
    } else {
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)])
    };
    let spec = test_multisig_spec(signatories, quorum);
    let multisig_id = register_multisig_account(
        state_transaction,
        &owner_id,
        &domain_id,
        &spec,
        "register multisig account",
    );
    let alias = bind_account_label(
        state_transaction,
        &owner_id,
        &multisig_id,
        &domain_id,
        "cbdc",
    );
    let instructions_hash = propose_empty(
        state_transaction,
        &signer1_id,
        &multisig_id,
        "initial propose",
    );

    AliasMutationFixture {
        owner_id,
        signer1_id,
        signer2_id,
        signer3,
        signer3_id,
        spec,
        multisig_id,
        alias,
        instructions_hash,
    }
}

#[test]
fn initial_executor_runs_multisig_flow() {
    let state = blank_multisig_state("multisig-test-chain");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("acme", "universal").unwrap();

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);

    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::WithNameLease,
        &[
            (&signer1_id, "register signer"),
            (&signer2_id, "register signer"),
        ],
    );

    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        2,
    );
    let multisig_account_key = checked_keypair();
    let multisig_id = new_account_id(&multisig_account_key);
    let register =
        MultisigRegister::with_account(multisig_id.clone(), domain_id.clone(), spec.clone());
    let executor = Executor::Initial;
    executor
        .execute_instruction(
            &mut state_transaction,
            &signer1_id,
            InstructionBox::from(register),
        )
        .expect("multisig register");

    let policy = multisig_policy_from_spec(&spec).expect("policy");
    let expected_id = AccountId::new_multisig(policy);
    state_transaction
        .world
        .account(&expected_id)
        .expect("multisig account registered");
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_account_state_key(&expected_id))
            .is_some(),
        "multisig account state must be stored on registration"
    );
    assert!(
        matches!(
            state_transaction.world.account(&multisig_id),
            Err(FindError::Account(_))
        ),
        "initial controller id should be rekeyed"
    );
    let stored_spec = multisig_spec(&state_transaction, &expected_id).expect("spec must decode");
    assert_eq!(
        stored_spec.quorum, spec.quorum,
        "spec quorum must roundtrip through metadata"
    );
    assert_eq!(
        stored_spec.transaction_ttl_ms, spec.transaction_ttl_ms,
        "spec ttl must roundtrip through metadata"
    );
    assert_eq!(
        stored_spec.signatories.len(),
        spec.signatories.len(),
        "stored spec must preserve signatory cardinality"
    );
    for (expected_signatory, expected_weight) in &spec.signatories {
        let actual_weight = stored_spec
            .signatories
            .iter()
            .find_map(|(stored_signatory, stored_weight)| {
                (stored_signatory.subject_id() == expected_signatory.subject_id())
                    .then_some(*stored_weight)
            })
            .expect("stored spec must include expected signatory subject");
        assert_eq!(actual_weight, *expected_weight);
    }
}

#[test]
fn multisig_executes_fi_registration_alias_batch_as_multisig_authority() {
    assert_multisig_executes_fi_registration_alias_batch(false);
}

#[test]
fn multisig_executes_fi_registration_alias_batch_with_uaid_account() {
    assert_multisig_executes_fi_registration_alias_batch(true);
}

fn assert_multisig_executes_fi_registration_alias_batch(include_registration_uaid: bool) {
    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let retail_account = random_account_id();
    let sbp = DataSpaceId::new(10);
    let hbl_domain = DomainId::try_new("hbl", "sbp").expect("hbl.sbp domain");
    let payment_asset_definition_id: AssetDefinitionId = "6TEAJqbb8oEPmLncoNiMRbLEK6tw"
        .parse()
        .expect("payment asset definition id");
    let mut world = World::with(
        [Domain::new(hbl_domain.clone()).build(&signer1_id)],
        [
            Account::new(signer1_id.clone()).build(&signer1_id),
            Account::new(signer2_id.clone()).build(&signer1_id),
        ],
        [
            AssetDefinition::numeric(payment_asset_definition_id.clone())
                .with_name("xor".to_owned())
                .build(&signer1_id),
        ],
    );
    seed_default_namespace_policies(&mut world);
    assert!(
        sync_default_namespace_policy_payment_asset(
            &mut world,
            &payment_asset_definition_id.to_string()
        ),
        "fixture SNS policies must use the configured Nexus fee asset"
    );
    let state = multisig_state(world, "multisig-fi-registration-alias-batch");
    state.nexus.write().dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: sbp,
            alias: "sbp".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("sbp dataspace catalog");
    state.nexus.write().fees.fee_asset_id = payment_asset_definition_id.to_string();

    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        2,
    );
    execute_register(
        &mut state_transaction,
        &signer1_id,
        MultisigRegister::with_account(random_account_id(), hbl_domain.clone(), spec.clone()),
    )
    .expect("register multisig");
    let multisig_id = AccountId::new_multisig(multisig_policy_from_spec(&spec).expect("policy"));
    state_transaction.world.add_account_permission(
        &multisig_id,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(sbp),
        }),
    );
    state_transaction.world.add_account_permission(
        &multisig_id,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(hbl_domain.clone()),
        }),
    );
    state_transaction.world.add_account_permission(
        &multisig_id,
        Permission::from(CanRegisterAccount {
            domain: hbl_domain.clone(),
        }),
    );
    Mint::asset_quantity(
        1_000_u64,
        AssetId::of(payment_asset_definition_id.clone(), multisig_id.clone()),
    )
    .execute(&signer1_id, &mut state_transaction)
    .expect("mint payment balance");

    let alias = AccountAlias::new(
        "clear-orbit-3941".parse().expect("label"),
        Some(AccountAliasDomain::new("hbl".parse().expect("domain"))),
        sbp,
    );
    let registration_uaid = include_registration_uaid.then(|| {
        UniversalAccountId::from_hash(Hash::new(
            b"retail_registration|alias=clear-orbit-3941@hbl.sbp",
        ))
    });
    let registration_account = if let Some(uaid) = registration_uaid {
        Account::new(retail_account.clone()).with_uaid(Some(uaid))
    } else {
        Account::new(retail_account.clone())
    };
    let resolved_alias = ResolvedAccountAliasV1::new(
        "clear-orbit-3941@hbl.sbp"
            .parse()
            .expect("resolved FI account alias"),
        sbp,
    );
    let selector = crate::alias_setup::selector_for_resolved_alias_target(
        &iroha_data_model::alias_setup::AliasTargetV1::AccountAlias(resolved_alias.clone()),
    )
    .expect("FI account alias selector");
    let quote = quote_resolved_name_registration(
        state_transaction.world(),
        selector,
        &retail_account,
        1,
        None,
        state_transaction.block_unix_timestamp_ms(),
    )
    .expect("FI account alias quote");
    let policy_version = policy_by_id(
        state_transaction.world(),
        iroha_data_model::sns::ACCOUNT_ALIAS_SUFFIX_ID,
    )
    .expect("account alias policy")
    .policy_version;
    let instructions = vec![
        InstructionBox::from(Register::account(registration_account)),
        InstructionBox::from(EnsureAlias::new(
            AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                alias: resolved_alias,
                target_account: retail_account.clone(),
                provision: AccountProvisionV1::Existing,
                role: AccountAliasRoleV1::Additional,
            }),
            AliasLeaseAcquisitionV1::new(1, None),
            AliasQuoteGuardV1 {
                expected_policy_version: policy_version,
                expected_payment_asset: payment_asset_definition_id.clone(),
                max_amount: quote.charge_amount,
                valid_until_ms: u64::MAX,
            },
        )),
    ];
    let instructions_hash = HashOf::new(&instructions);
    state_transaction.tx_call_hash = Some(Hash::prehashed([0xD3; Hash::LENGTH]));
    execute_propose(
        &mut state_transaction,
        &signer1_id,
        &MultisigPropose::new(multisig_id.clone(), instructions, None),
    )
    .expect("signer1 proposes FI registration batch");
    state_transaction.tx_call_hash = Some(Hash::prehashed([0xD4; Hash::LENGTH]));
    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(multisig_id.clone(), instructions_hash),
    )
    .expect("signer2 approval executes FI registration batch");

    let lease = get_name_record(
        state_transaction.world(),
        &state_transaction.nexus.dataspace_catalog,
        SnsNamespace::AccountAlias,
        "clear-orbit-3941@hbl.sbp",
        0,
    )
    .expect("FI alias lease should be active after multisig execution");
    assert_eq!(lease.owner, retail_account);
    assert_eq!(
        state_transaction.world.account_aliases().get(&alias),
        Some(&retail_account),
        "FI alias binding should be visible after multisig execution"
    );
    if let Some(uaid) = registration_uaid {
        assert_eq!(
            state_transaction.world.uaid_accounts.get(&uaid),
            Some(&retail_account),
            "UAID should be bound to the registered retail account"
        );
    }
}

#[test]
fn register_existing_multisig_account_refreshes_ttl() {
    let state = blank_multisig_state("multisig-register-refresh-ttl");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id = DomainId::try_new("acme", "universal").expect("test domain");
    let SingleSignerMultisigFixture {
        owner_id,
        spec,
        multisig_id: registered_multisig_id,
        ..
    } = register_single_signer_multisig(&mut state_transaction, &domain_id, "initial register");
    let refreshed_ttl = NonZeroU64::new(86_400_000).unwrap();
    let refreshed_spec = MultisigSpec {
        transaction_ttl_ms: refreshed_ttl,
        ..spec
    };
    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(
            registered_multisig_id.clone(),
            domain_id.clone(),
            refreshed_spec.clone(),
        ),
    )
    .expect("refresh existing multisig ttl");

    let stored_spec = multisig_spec(&state_transaction, &registered_multisig_id)
        .expect("refreshed spec must decode");
    assert_eq!(stored_spec.transaction_ttl_ms, refreshed_ttl);
    assert_eq!(stored_spec.signatories, refreshed_spec.signatories);
    assert_eq!(stored_spec.quorum, refreshed_spec.quorum);
}

#[test]
fn register_materializes_missing_signatory_accounts() {
    let state = blank_multisig_state("multisig-register-materialize");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "acme");

    let missing_signer = checked_keypair();
    let missing_signer_id = new_account_id(&missing_signer);
    let spec = test_multisig_spec(
        BTreeMap::from([(owner_id.clone(), 1), (missing_signer_id.clone(), 1)]),
        2,
    );

    let multisig_seed = random_account_id();
    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(multisig_seed, domain_id.clone(), spec.clone()),
    )
    .expect("register should materialize missing signatories");

    let created = state_transaction
        .world
        .account(&missing_signer_id)
        .expect("missing signatory should be auto-created");
    assert!(
        created.metadata().get(&*MULTISIG_CREATED_VIA_KEY).is_some(),
        "auto-created signatory must carry multisig created_via marker"
    );
}

#[test]
fn register_allows_non_owner_without_permission() {
    let state = blank_multisig_state("multisig-register-authority-reject");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "acme");

    let registrar = checked_keypair();
    let registrar_id = new_account_id(&registrar);
    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &registrar_id,
        "register registrar",
    );

    let spec = test_multisig_spec(BTreeMap::from([(owner_id.clone(), 1)]), 1);
    let multisig_seed = random_account_id();

    execute_register(
        &mut state_transaction,
        &registrar_id,
        MultisigRegister::with_account(multisig_seed, domain_id.clone(), spec),
    )
    .expect("registrar without permission should register multisig");
}

#[test]
fn register_persists_multisig_metadata_on_authority_account() {
    let state = blank_multisig_state("multisig-register-persists-metadata");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id = DomainId::try_new("acme", "universal").expect("test domain");
    let SingleSignerMultisigFixture { spec, .. } =
        register_single_signer_multisig(&mut state_transaction, &domain_id, "register multisig");

    let registered_multisig_id = state_transaction
        .world
        .accounts_iter()
        .find(|account| account.id().multisig_policy().is_some())
        .map(|account| account.id().clone())
        .expect("registered multisig account");
    let account = state_transaction
        .world
        .account(&registered_multisig_id)
        .expect("multisig account present");
    let stored_spec = account
        .metadata()
        .get(&spec_key())
        .cloned()
        .expect("multisig/spec metadata");
    let stored_spec: MultisigSpec = stored_spec
        .try_into_any_norito()
        .expect("multisig/spec should decode");
    let stored_home_domain = account
        .metadata()
        .get(&home_domain_key())
        .cloned()
        .expect("multisig home-domain metadata");
    let stored_home_domain: Option<iroha_data_model::domain::DomainId> = stored_home_domain
        .try_into_any_norito()
        .expect("home-domain should decode");

    assert_eq!(
        stored_spec, spec,
        "registered authority must expose spec metadata"
    );
    assert_eq!(
        stored_home_domain,
        Some(domain_id),
        "registered authority must expose home-domain metadata"
    );
}

#[test]
fn register_invalid_spec_does_not_materialize_missing_signatory() {
    let state = blank_multisig_state("multisig-register-invalid-no-materialize");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "acme");

    let missing_signer = checked_keypair();
    let missing_signer_id = new_account_id(&missing_signer);
    let invalid_spec = test_multisig_spec(
        BTreeMap::from([(owner_id.clone(), 1), (missing_signer_id.clone(), 1)]),
        3,
    );
    let multisig_seed = random_account_id();

    let err = execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(multisig_seed, domain_id.clone(), invalid_spec),
    )
    .expect_err("invalid quorum should reject registration");
    assert!(
        matches!(err, ValidationFail::NotPermitted(_)),
        "unexpected validation error for invalid quorum: {err:?}"
    );
    assert!(
        matches!(
            state_transaction.world.account(&missing_signer_id),
            Err(FindError::Account(_))
        ),
        "failed registration must not materialize missing signatories"
    );
}

#[test]
fn register_existing_account_does_not_materialize_missing_signatory() {
    let state = blank_multisig_state("multisig-register-existing-account-no-materialize");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "acme");

    let missing_signer = checked_keypair();
    let missing_signer_id = new_account_id(&missing_signer);
    let spec = test_multisig_spec(
        BTreeMap::from([(owner_id.clone(), 1), (missing_signer_id.clone(), 1)]),
        2,
    );
    let (_, multisig_seed) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "pre-register multisig seed account",
    );

    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(multisig_seed, domain_id.clone(), spec),
    )
    .expect_err("existing multisig seed account must reject register");
    assert!(
        matches!(
            state_transaction.world.account(&missing_signer_id),
            Err(FindError::Account(_))
        ),
        "failed registration must not materialize missing signatories"
    );
}

#[test]
fn add_signatory_updates_multisig_spec_and_roles() {
    let state = blank_multisig_state("multisig-add-signatory");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "wonderland");

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    register_accounts_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &[&signer1_id, &signer2_id],
    );

    let spec = test_multisig_spec(BTreeMap::from([(signer1_id.clone(), 1)]), 1);
    let multisig_id = register_multisig_account(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &spec,
        "register multisig account",
    );

    AddSignatory::new(multisig_id.clone(), signer2.public_key().clone())
        .execute(&owner_id, &mut state_transaction)
        .expect("add signatory");

    let mut updated_spec = spec.clone();
    updated_spec.signatories.insert(signer2_id.clone(), 1);
    let updated_policy = multisig_policy_from_spec(&updated_spec).expect("policy");
    let updated_account = AccountId::new_multisig(updated_policy);
    let updated =
        multisig_spec(&state_transaction, &updated_account).expect("spec must decode after add");
    assert!(
        updated
            .signatories
            .keys()
            .any(|account| account.subject_id() == signer2_id.subject_id()),
        "added signatory must appear in spec"
    );
    assert!(
        matches!(
            state_transaction.world.account(&multisig_id),
            Err(FindError::Account(_))
        ),
        "multisig account should be rekeyed after add"
    );
    let multisig_role = multisig_role_for(Some(&domain_id), &updated_account);
    let signer_role = multisig_role_for(Some(&domain_id), &signer2_id);
    assert!(
        state_transaction
            .world
            .account_roles_iter(&signer2_id)
            .any(|role| role == &multisig_role),
        "added signatory should gain multisig role"
    );
    assert!(
        state_transaction
            .world
            .account_roles_iter(&updated_account)
            .any(|role| role == &signer_role),
        "multisig account should receive the signatory role"
    );
    let updated_account_data = state_transaction
        .world
        .account(&updated_account)
        .expect("updated multisig account");
    let metadata_spec = updated_account_data
        .metadata()
        .get(&spec_key())
        .cloned()
        .expect("updated multisig/spec metadata");
    let metadata_spec: MultisigSpec = metadata_spec
        .try_into_any_norito()
        .expect("updated multisig/spec should decode");
    assert_eq!(
        metadata_spec, updated_spec,
        "rekeyed authority should keep metadata spec in sync"
    );
}

#[test]
fn add_signatory_keeps_alias_record_and_pending_proposal_approvable() {
    let state = blank_multisig_state("multisig-add-signatory-alias-continuity");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let AliasMutationFixture {
        owner_id,
        signer1_id,
        signer2_id,
        signer3,
        signer3_id,
        spec,
        multisig_id,
        alias,
        instructions_hash,
    } = alias_mutation_fixture(&mut state_transaction, AliasMutationSetup::AddSignatory);

    AddSignatory::new(multisig_id.clone(), signer3.public_key().clone())
        .execute(&owner_id, &mut state_transaction)
        .expect("add signatory");

    let updated_spec = MultisigSpec {
        signatories: BTreeMap::from([
            (signer1_id.clone(), 1),
            (signer2_id.clone(), 1),
            (signer3_id.clone(), 1),
        ]),
        quorum: spec.quorum,
        transaction_ttl_ms: spec.transaction_ttl_ms,
    };
    let updated_account =
        AccountId::new_multisig(multisig_policy_from_spec(&updated_spec).expect("policy"));
    let rekey_record = state_transaction
        .world
        .account_rekey_records
        .get(&alias)
        .expect("alias rekey record");
    assert_eq!(
        rekey_record.transition_provenance,
        vec![AccountRekeyTransitionProvenance::AccountIdRekey],
        "canonical multisig rekey must record trusted account-id provenance"
    );
    assert_rekeyed_alias_proposal(
        &state_transaction,
        &alias,
        &multisig_id,
        &updated_account,
        &instructions_hash,
        &signer1_id,
    );
    let lease = account_alias_lease_record(&state_transaction, &alias);
    assert_eq!(
        lease.owner, updated_account,
        "authoritative SNS ownership must follow the canonical multisig account id"
    );
    let old_address = iroha_data_model::account::AccountAddress::from_account_id(&multisig_id)
        .expect("old multisig address");
    let new_address = iroha_data_model::account::AccountAddress::from_account_id(&updated_account)
        .expect("updated multisig address");
    assert!(
        lease
            .controllers
            .iter()
            .any(|controller| controller.account_address.as_ref() == Some(&new_address)),
        "SNS owner controller must follow the canonical multisig account id"
    );
    assert!(
        lease
            .controllers
            .iter()
            .all(|controller| controller.account_address.as_ref() != Some(&old_address)),
        "SNS controllers must not retain the obsolete multisig account id"
    );
    let approval_entrypoint_hash = Hash::prehashed([0xd1; Hash::LENGTH]);
    state_transaction.tx_call_hash = Some(approval_entrypoint_hash);
    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(updated_account.clone(), instructions_hash),
    )
    .expect("approval through rekeyed account");

    let outcome_key = multisig_approval_outcome_state_key(
        *approval_entrypoint_hash.as_ref(),
        &updated_account,
        &instructions_hash,
    );
    let outcome_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&outcome_key)
        .expect("rekeyed approval should leave an exact outcome");
    let outcome = norito::decode_from_bytes::<MultisigApprovalOutcomeV1>(outcome_bytes)
        .expect("rekeyed approval outcome should decode");
    assert_eq!(outcome.entrypoint_account_id, updated_account);
    assert_eq!(outcome.resolved_multisig_account_id, updated_account);
    assert_eq!(outcome.status, MultisigApprovalOutcomeStatusV1::Executed);

    let terminal_execution_key = multisig_proposal_terminal_execution_state_key(
        *approval_entrypoint_hash.as_ref(),
        &updated_account,
        &instructions_hash,
    );
    let terminal_execution_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&terminal_execution_key)
        .expect("rekeyed finalization should use its signed lookup account");
    let terminal_execution = norito::decode_from_bytes::<MultisigProposalTerminalExecutionStateV1>(
        terminal_execution_bytes,
    )
    .expect("rekeyed terminal execution should decode");
    assert_eq!(terminal_execution.entrypoint_account_id, updated_account);
    assert_eq!(
        terminal_execution.terminal.multisig_account_id,
        updated_account
    );
    assert_proposal_executed_or_pruned(&state_transaction, &updated_account, &instructions_hash);
}

#[test]
fn add_signatory_materializes_missing_account() {
    let state = blank_multisig_state("multisig-add-signatory-materialize");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "wonderland");

    let (_signer1, signer1_id) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "register signer1",
    );

    let spec = test_multisig_spec(BTreeMap::from([(signer1_id.clone(), 1)]), 1);
    let multisig_id = register_multisig_account(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &spec,
        "register multisig account",
    );

    let missing_signer = checked_keypair();
    let missing_signer_id = new_account_id(&missing_signer);
    assert!(
        matches!(
            state_transaction.world.account(&missing_signer_id),
            Err(FindError::Account(_))
        ),
        "precondition: signatory account must be missing"
    );

    AddSignatory::new(multisig_id.clone(), missing_signer.public_key().clone())
        .execute(&owner_id, &mut state_transaction)
        .expect("add signatory should materialize missing account");

    let created = state_transaction
        .world
        .account(&missing_signer_id)
        .expect("missing signatory should be materialized");
    assert!(
        created.metadata().get(&*MULTISIG_CREATED_VIA_KEY).is_some(),
        "materialized account should be tagged as multisig-created"
    );
}

#[test]
fn remove_signatory_updates_multisig_spec_and_revokes_roles() {
    let state = blank_multisig_state("multisig-remove-signatory");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "wonderland");

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    register_accounts_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &[&signer1_id, &signer2_id],
    );

    let (spec, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );
    configure_roles(
        &mut state_transaction,
        &owner_id,
        Some(&domain_id),
        &multisig_id,
        &spec,
    )
    .expect("configure roles");

    RemoveSignatory::new(multisig_id.clone(), signer2.public_key().clone())
        .execute(&owner_id, &mut state_transaction)
        .expect("remove signatory");

    let updated_spec = MultisigSpec {
        signatories: BTreeMap::from([(signer1_id.clone(), 1)]),
        quorum: NonZeroU16::new(1).unwrap(),
        transaction_ttl_ms: spec.transaction_ttl_ms,
    };
    let updated_policy = multisig_policy_from_spec(&updated_spec).expect("policy");
    let updated_account = AccountId::new_multisig(updated_policy);
    let updated =
        multisig_spec(&state_transaction, &updated_account).expect("spec must decode after remove");
    assert!(
        !updated
            .signatories
            .keys()
            .any(|account| account.subject_id() == signer2_id.subject_id()),
        "removed signatory must be absent from spec"
    );
    assert!(
        matches!(
            state_transaction.world.account(&multisig_id),
            Err(FindError::Account(_))
        ),
        "multisig account should be rekeyed after removal"
    );
    let multisig_role = multisig_role_for(Some(&domain_id), &updated_account);
    let signer_role = multisig_role_for(Some(&domain_id), &signer2_id);
    assert!(
        !state_transaction
            .world
            .account_roles_iter(&signer2_id)
            .any(|role| role == &multisig_role),
        "removed signatory should lose multisig role"
    );
    assert!(
        !state_transaction
            .world
            .account_roles_iter(&updated_account)
            .any(|role| role == &signer_role),
        "multisig account should drop removed signatory role"
    );
}

#[test]
fn remove_signatory_keeps_alias_record_and_pending_proposal_approvable() {
    let state = blank_multisig_state("multisig-remove-signatory-alias-continuity");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let AliasMutationFixture {
        owner_id,
        signer1_id,
        signer2_id,
        signer3,
        spec,
        multisig_id,
        alias,
        instructions_hash,
        ..
    } = alias_mutation_fixture(&mut state_transaction, AliasMutationSetup::RemoveSignatory);

    RemoveSignatory::new(multisig_id.clone(), signer3.public_key().clone())
        .execute(&owner_id, &mut state_transaction)
        .expect("remove signatory");

    let updated_spec = MultisigSpec {
        signatories: BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        quorum: spec.quorum,
        transaction_ttl_ms: spec.transaction_ttl_ms,
    };
    let updated_account =
        AccountId::new_multisig(multisig_policy_from_spec(&updated_spec).expect("policy"));
    assert_rekeyed_alias_proposal(
        &state_transaction,
        &alias,
        &multisig_id,
        &updated_account,
        &instructions_hash,
        &signer1_id,
    );

    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(updated_account.clone(), instructions_hash),
    )
    .expect("approval through rekeyed account");
    assert_proposal_executed_or_pruned(&state_transaction, &updated_account, &instructions_hash);
}

#[test]
fn set_account_quorum_updates_multisig_spec() {
    let state = blank_multisig_state("multisig-set-quorum");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let (_owner_key, owner_id, domain_id) =
        register_owner_in_domain(&mut state_transaction, "wonderland");

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    register_accounts_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &[&signer1_id, &signer2_id],
    );

    let (spec, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        1,
    );

    let new_quorum = NonZeroU16::new(2).unwrap();
    SetAccountQuorum::new(multisig_id.clone(), new_quorum)
        .execute(&owner_id, &mut state_transaction)
        .expect("set quorum");

    let updated_spec = MultisigSpec {
        signatories: spec.signatories.clone(),
        quorum: new_quorum,
        transaction_ttl_ms: spec.transaction_ttl_ms,
    };
    let updated_policy = multisig_policy_from_spec(&updated_spec).expect("policy");
    let updated_account = AccountId::new_multisig(updated_policy);
    let updated = multisig_spec(&state_transaction, &updated_account)
        .expect("spec must decode after set quorum");
    assert_eq!(updated.quorum, new_quorum, "quorum update should persist");
    assert!(
        matches!(
            state_transaction.world.account(&multisig_id),
            Err(FindError::Account(_))
        ),
        "multisig account should be rekeyed after quorum update"
    );
}

#[test]
fn set_account_quorum_keeps_alias_record_and_pending_proposal_approvable() {
    let state = blank_multisig_state("multisig-set-quorum-alias-continuity");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let AliasMutationFixture {
        owner_id,
        signer1_id,
        signer2_id,
        spec,
        multisig_id,
        alias,
        instructions_hash,
        ..
    } = alias_mutation_fixture(&mut state_transaction, AliasMutationSetup::SetQuorum);

    let new_quorum = NonZeroU16::new(2).unwrap();
    SetAccountQuorum::new(multisig_id.clone(), new_quorum)
        .execute(&owner_id, &mut state_transaction)
        .expect("set quorum");

    let updated_spec = MultisigSpec {
        signatories: spec.signatories.clone(),
        quorum: new_quorum,
        transaction_ttl_ms: spec.transaction_ttl_ms,
    };
    let updated_account =
        AccountId::new_multisig(multisig_policy_from_spec(&updated_spec).expect("policy"));
    assert_rekeyed_alias_proposal(
        &state_transaction,
        &alias,
        &multisig_id,
        &updated_account,
        &instructions_hash,
        &signer1_id,
    );

    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(updated_account.clone(), instructions_hash),
    )
    .expect("approval through rekeyed account");
    assert_proposal_executed_or_pruned(&state_transaction, &updated_account, &instructions_hash);
}

#[test]
fn rekey_account_id_preflights_every_alias_lease_without_partial_mutation() {
    let state = blank_multisig_state("multisig-rekey-alias-lease-preflight");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id = DomainId::try_new("rekey", "universal").expect("domain id");
    let old_account = random_account_id();
    let new_account = random_account_id();
    let foreign_owner = random_account_id();

    register_domain_with_name_lease(
        &mut state_transaction,
        &old_account,
        &domain_id,
        "register rekey domain",
    );
    register_account_in_domain(
        &mut state_transaction,
        &old_account,
        &domain_id,
        &old_account,
        "register old account",
    );
    let aliases = [
        "a_missing",
        "b_foreign",
        "c_inactive",
        "d_malformed",
        "e_duplicate",
    ]
    .map(|label| {
        bind_account_label(
            &mut state_transaction,
            &old_account,
            &old_account,
            &domain_id,
            label,
        )
    });
    let lease_keys = aliases.clone().map(|alias| {
        let selector = crate::sns::selector_for_account_alias(
            &alias,
            &state_transaction.nexus.dataspace_catalog,
        )
        .expect("selector");
        crate::sns::record_storage_key(&selector)
    });
    let canonical_leases = lease_keys.clone().map(|key| {
        state_transaction
            .world
            .smart_contract_state
            .get(&key)
            .expect("canonical lease")
            .clone()
    });

    state_transaction
        .world
        .smart_contract_state
        .remove(lease_keys[0].clone());
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("missing lease must reject account rekey");
    assert!(
        err.to_string()
            .contains("missing or owned by another account"),
        "{err}"
    );
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[0].clone(), canonical_leases[0].clone());

    let mut foreign_lease = account_alias_lease_record(&state_transaction, &aliases[1]);
    foreign_lease.owner = foreign_owner;
    state_transaction.world.smart_contract_state.insert(
        lease_keys[1].clone(),
        norito::codec::Encode::encode(&foreign_lease),
    );
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("foreign-owned lease must reject account rekey");
    assert!(
        err.to_string().contains("owned by another account"),
        "{err}"
    );
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[1].clone(), canonical_leases[1].clone());

    let mut inactive_lease = account_alias_lease_record(&state_transaction, &aliases[2]);
    inactive_lease.expires_at_ms = 0;
    state_transaction.world.smart_contract_state.insert(
        lease_keys[2].clone(),
        norito::codec::Encode::encode(&inactive_lease),
    );
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("inactive lease must reject account rekey");
    assert!(err.to_string().contains("not active"), "{err}");
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[2].clone(), canonical_leases[2].clone());

    let mut malformed_lease = canonical_leases[3].clone();
    malformed_lease.push(0xFF);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[3].clone(), malformed_lease);
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("non-canonical lease bytes must reject account rekey");
    let error_text = err.to_string();
    assert!(
        error_text.contains("failed to decode SNS lease")
            || error_text.contains("failed to decode account-alias SNS record")
            || error_text.contains("trailing bytes"),
        "{err}"
    );
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[3].clone(), canonical_leases[3].clone());

    let mut duplicate_replacement_lease =
        account_alias_lease_record(&state_transaction, &aliases[4]);
    let new_address = iroha_data_model::account::AccountAddress::from_account_id(&new_account)
        .expect("new account address");
    duplicate_replacement_lease
        .controllers
        .push(iroha_data_model::sns::NameControllerV1::account(
            &new_address,
        ));
    state_transaction.world.smart_contract_state.insert(
        lease_keys[4].clone(),
        norito::codec::Encode::encode(&duplicate_replacement_lease),
    );
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("pre-existing replacement controller must reject account rekey");
    assert!(
        err.to_string()
            .contains("already contains the replacement account controller"),
        "{err}"
    );
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .smart_contract_state
        .insert(lease_keys[4].clone(), canonical_leases[4].clone());

    let canonical_rekey_record = state_transaction
        .world
        .account_rekey_records
        .get(&aliases[0])
        .cloned()
        .expect("canonical continuity record");
    state_transaction
        .world
        .account_rekey_records
        .remove(aliases[0].clone());
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("missing continuity record must reject account rekey");
    assert!(
        err.to_string().contains("canonical continuity record"),
        "{err}"
    );
    state_transaction
        .world
        .account_rekey_records
        .insert(aliases[0].clone(), canonical_rekey_record.clone());
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);

    let mut malformed_rekey_record = canonical_rekey_record.clone();
    malformed_rekey_record
        .transition_provenance
        .push(AccountRekeyTransitionProvenance::LegacyUnspecified);
    state_transaction
        .world
        .account_rekey_records
        .insert(aliases[0].clone(), malformed_rekey_record);
    let err = rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect_err("malformed continuity record must reject account rekey");
    assert!(
        err.to_string().contains("malformed account rekey history"),
        "{err}"
    );
    assert_account_rekey_not_applied(&state_transaction, &old_account, &new_account, &aliases);
    state_transaction
        .world
        .account_rekey_records
        .insert(aliases[0].clone(), canonical_rekey_record);

    rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect("canonical active leases should migrate atomically");
    for alias in &aliases {
        assert_eq!(
            state_transaction.world.account_aliases.get(alias),
            Some(&new_account)
        );
        let lease = account_alias_lease_record(&state_transaction, alias);
        assert_eq!(lease.owner, new_account);
        let new_address = iroha_data_model::account::AccountAddress::from_account_id(&new_account)
            .expect("new account address");
        assert!(
            lease
                .controllers
                .iter()
                .any(|controller| controller.account_address.as_ref() == Some(&new_address))
        );
    }
}

#[test]
fn rekey_account_id_migrates_acquired_unbound_and_binding_cleared_leases() {
    let state = blank_multisig_state("multisig-rekey-unbound-alias-leases");
    let mut block = test_block(&state, 1, 10);
    let mut state_transaction = block.transaction();
    let domain_id = DomainId::try_new("unbound", "universal").expect("domain id");
    let old_account = random_account_id();
    let new_account = random_account_id();
    register_domain_with_name_lease(
        &mut state_transaction,
        &old_account,
        &domain_id,
        "register domain",
    );
    register_account_in_domain(
        &mut state_transaction,
        &old_account,
        &domain_id,
        &old_account,
        "register account",
    );

    let aliases = ["acquired_unbound", "binding_cleared"].map(|label| {
        let alias = AccountAlias::new(
            label.parse().expect("alias label"),
            Some(AccountAliasDomain::new(domain_id.name().clone())),
            DataSpaceId::UNIVERSAL,
        );
        let selector = crate::sns::selector_for_account_alias(
            &alias,
            &state_transaction.nexus.dataspace_catalog,
        )
        .expect("selector");
        let address = iroha_data_model::account::AccountAddress::from_account_id(&old_account)
            .expect("old account address");
        let lease = iroha_data_model::sns::NameRecordV1::new(
            selector.clone(),
            old_account.clone(),
            vec![iroha_data_model::sns::NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        state_transaction.world.smart_contract_state.insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&lease),
        );
        alias
    });
    for alias in &aliases {
        assert!(state_transaction.world.account_aliases.get(alias).is_none());
        assert!(
            state_transaction
                .world
                .account_rekey_records
                .get(alias)
                .is_none()
        );
    }

    rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect("all owned leases should migrate even without bindings");

    assert!(state_transaction.world.account(&old_account).is_err());
    assert!(state_transaction.world.account(&new_account).is_ok());
    let new_address = iroha_data_model::account::AccountAddress::from_account_id(&new_account)
        .expect("new account address");
    for alias in &aliases {
        let lease = account_alias_lease_record(&state_transaction, alias);
        assert_eq!(lease.owner, new_account);
        assert_eq!(
            lease.controllers,
            vec![iroha_data_model::sns::NameControllerV1::account(
                &new_address
            )]
        );
        assert!(
            state_transaction.world.account_aliases.get(alias).is_none(),
            "unbound leases must remain unbound"
        );
        assert!(
            state_transaction
                .world
                .account_rekey_records
                .get(alias)
                .is_none(),
            "unbound leases must not gain resolution records"
        );
    }
}

#[test]
fn rekey_account_id_updates_subject_domain_indexes() {
    let state = blank_multisig_state("multisig-rekey-indexes");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("default", "universal").unwrap();

    let old_key = checked_keypair();
    let old_account = new_account_id(&old_key);
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&old_account, &mut state_transaction)
        .expect("domain registration");
    register_account_in_domain(
        &mut state_transaction,
        &old_account,
        &domain_id,
        &old_account,
        "register old account",
    );

    let new_key = checked_keypair();
    let new_account = new_account_id(&new_key);

    rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect("rekey should succeed");

    assert!(
        matches!(
            state_transaction.world.account(&old_account),
            Err(FindError::Account(_))
        ),
        "old canonical account should be removed after rekey"
    );
    assert!(
        state_transaction.world.account(&new_account).is_ok(),
        "new canonical account should be present after rekey"
    );

    let _ = domain_id;
}

#[test]
fn rekey_settlement_receipt_updates_fx_detail_accounts_with_legs() {
    let state = blank_multisig_state("multisig-rekey-settlement-receipt");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let old_account = random_account_id();
    let new_account = random_account_id();
    let counterparty = random_account_id();
    let domain_id = DomainId::try_new("fx", "universal").expect("domain id");
    let source_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "source".parse().expect("asset name"));
    let destination_asset_definition_id =
        AssetDefinitionId::new(domain_id, "destination".parse().expect("asset name"));
    let settlement_id: iroha_data_model::isi::settlement::SettlementId =
        "fx_rekey_receipt".parse().expect("settlement id");
    let receipt = SettlementReceipt {
        kind: SettlementKind::FxCorridor,
        authority: old_account.clone(),
        plan: SettlementPlan::default(),
        metadata: Metadata::default(),
        block_height: 1,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
            [0; Hash::LENGTH],
        )),
        executed_at_ms: 1,
        legs: [
            SettlementLegSnapshot {
                role: SettlementLegRole::FxSource,
                leg: SettlementLeg::new(
                    source_asset_definition_id.clone(),
                    Quantity::one(),
                    old_account.clone(),
                    counterparty.clone(),
                ),
            },
            SettlementLegSnapshot {
                role: SettlementLegRole::FxDestination,
                leg: SettlementLeg::new(
                    destination_asset_definition_id.clone(),
                    Quantity::one(),
                    counterparty.clone(),
                    old_account.clone(),
                ),
            },
        ],
        fx_corridor: Some(FxCorridorSettlementDetails {
            policy_id: "corridor".parse().expect("policy id"),
            policy_revision: 1,
            source_dataspace: DataSpaceId::new(1),
            destination_dataspace: DataSpaceId::new(2),
            rate_numerator: 1,
            rate_denominator: 1,
            source_account: old_account.clone(),
            source_sink: old_account.clone(),
            destination_reserve: old_account.clone(),
            recipient: old_account.clone(),
            source_asset_definition_id,
            destination_asset_definition_id,
            source_amount: Quantity::one(),
            destination_amount: Quantity::one(),
        }),
    };
    state_transaction
        .world
        .settlement_receipts
        .insert(settlement_id.clone(), receipt);

    replace_account_id_in_settlements(&mut state_transaction, &old_account, &new_account);

    let receipt = state_transaction
        .world
        .settlement_receipts
        .get(&settlement_id)
        .expect("rekeyed settlement receipt");
    assert_eq!(receipt.authority, new_account);
    assert_eq!(receipt.legs[0].leg.from(), &new_account);
    assert_eq!(receipt.legs[0].leg.to(), &counterparty);
    assert_eq!(receipt.legs[1].leg.from(), &counterparty);
    assert_eq!(receipt.legs[1].leg.to(), &new_account);
    let details = receipt.fx_corridor.as_ref().expect("FX receipt details");
    assert_eq!(details.source_account, new_account);
    assert_eq!(details.source_sink, new_account);
    assert_eq!(details.destination_reserve, new_account);
    assert_eq!(details.recipient, new_account);
}
