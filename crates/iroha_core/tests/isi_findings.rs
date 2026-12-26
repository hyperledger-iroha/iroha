//! Executor evidence for instruction-model findings and their observable boundaries.
#[path = "common/native_genesis.rs"]
mod native_genesis;

use mv::storage::StorageReadOnly;
use std::num::NonZeroU64;

use iroha_core::{
    retail_fee,
    state::{State, World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    tx::ValidationFail,
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::{AccountAlias, AccountAliasDomain},
    block::BlockHeader,
    permission::Permission,
    prelude::*,
    validation_fee::RETAIL_FEE_ENROLLMENT_METADATA_KEY,
};
use iroha_executor_data_model::permission::account::CanRegisterAccount;
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};

fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![0xF1, seed], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn domain() -> DomainId {
    DomainId::try_new("retail", "universal").unwrap()
}

fn state() -> State {
    let accounts = (0..3).map(|seed| {
        let id = account(seed);
        Account::new(id.clone()).build(&id)
    });
    native_genesis::certified_state(World::with_assets(
        [Domain::new(domain()).build(&account(0))],
        accounts,
        [],
        [],
        [],
    ))
}

fn ordinary_header(state: &State) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        state.view().latest_block_hash(),
        None,
        2,
        0,
    )
}

// formal/lean/findings/registry.md — Initial executor denies issuer-only retail enrollment.
// The issuer capability now reaches the native handler, which still owns every enrollment rule.
#[test]
fn initial_executor_leaves_retail_enrollment_to_the_native_issuer_checks() {
    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"issuer enrollment"));
    let issuer = account(1);
    let wallet = account(2);
    let alias = AccountAlias::new_in_dataspace(
        "wallet".parse().unwrap(),
        Some(AccountAliasDomain::new("retail".parse().unwrap())),
        DataSpaceId::UNIVERSAL,
    );
    tx.world
        .account_mut(&wallet)
        .unwrap()
        .set_label(Some(alias));
    let key = || RETAIL_FEE_ENROLLMENT_METADATA_KEY.parse().unwrap();
    let executor = tx.world.executor().clone();
    let enroll = SetKeyValue::account(wallet.clone(), key(), true).into();

    // Without the issuer capability, and for the wallet itself, the native rule refuses.
    for authority in [&issuer, &wallet] {
        let refusal = executor
            .execute_instruction(&mut tx, authority, &enroll)
            .unwrap_err();
        assert!(
            format!("{refusal:?}").contains("requires an authorized account issuer"),
            "{refusal:?}"
        );
    }
    tx.world
        .add_account_permission(&issuer, CanRegisterAccount { domain: domain() }.into());
    assert!(retail_fee::is_account_issuer_for_primary_alias(&tx.world, &issuer, &wallet).unwrap());
    // The issuer passes admission and reaches the policy check of a ledger without fee pricing.
    let refusal = executor
        .execute_instruction(&mut tx, &issuer, &enroll)
        .unwrap_err();
    assert!(
        format!("{refusal:?}").contains("requires active Parliament fee policy"),
        "{refusal:?}"
    );
    // The same capability grants no other metadata write and no removal of the enrollment.
    for ordinary in [
        InstructionBox::from(SetKeyValue::account(
            wallet.clone(),
            "note".parse().unwrap(),
            true,
        )),
        RemoveKeyValue::account(wallet.clone(), key()).into(),
    ] {
        let refusal = executor
            .execute_instruction(&mut tx, &issuer, &ordinary)
            .unwrap_err();
        assert!(
            matches!(refusal, ValidationFail::NotPermitted(_)),
            "{refusal:?}"
        );
    }
    assert!(
        retail_fee::account_state(&tx.world, &wallet)
            .unwrap()
            .is_none()
    );
}

// formal/lean/findings/registry.md — Domain retirement retains asset-definition aliases.
#[test]
fn domain_retirement_retains_asset_definition_aliases() {
    use iroha_data_model::asset::{AssetBalancePolicy, AssetDefinitionAlias};

    let owner = account(0);
    let id = AssetDefinitionId::derive_from_components(domain(), "sample".parse().unwrap());
    let alias: AssetDefinitionAlias = "sample#retail.universal".parse().unwrap();
    let definition = AssetDefinition::numeric(
        id.clone(),
        "sample",
        AssetBalancePolicy::Global,
        Some(domain()),
    )
    .with_alias(Some(alias.clone()))
    .build(&owner);
    let state = native_genesis::certified_state(World::with_assets(
        [Domain::new(domain()).build(&owner)],
        [Account::new(owner.clone()).build(&owner)],
        [definition],
        [],
        [],
    ));
    let mut block = state.block(ordinary_header(&state));
    {
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"owner retires domain"));
        assert!(tx.world.asset_definitions().get(&id).is_some());
        assert_eq!(
            tx.world.asset_definition_id_by_alias_at(&alias, 2),
            Some(id.clone())
        );
        let executor = tx.world.executor().clone();
        executor
            .execute_instruction(&mut tx, &owner, &Unregister::domain(domain()).into())
            .expect("owner can retire this domain with one unused definition");
        tx.apply();
    }
    assert!(block.world.domains().get(&domain()).is_none());
    assert!(block.world.asset_definitions().get(&id).is_none());
    assert_eq!(
        block.world.asset_definition_id_by_alias_at(&alias, 2),
        Some(id.clone())
    );
    assert_eq!(
        block
            .world
            .asset_definition_alias_bindings()
            .get(&id)
            .unwrap()
            .alias,
        alias
    );
}

// formal/lean/findings/registry.md — First direct permission insertion reports pre-existing membership.
// Check both the boxed instruction and the storage helper used to update the sparse direct set.
#[test]
fn direct_permission_insertion_reports_prior_membership_and_last_revoke_reclaims_the_row() {
    use iroha_data_model::isi::error::InstructionExecutionError;

    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"permission membership"));
    let holder = account(1);
    let token: Permission = CanRegisterAccount { domain: domain() }.into();
    let recipient = account(2);
    assert!(tx.world.account_permissions().get(&recipient).is_none());
    let executor = tx.world.executor().clone();
    let grant = Grant::account_permission(token.clone(), recipient.clone()).into();
    executor
        .execute_instruction(&mut tx, &account(0), &grant)
        .expect("the domain owner can grant its registration capability");
    let duplicate = executor
        .execute_instruction(&mut tx, &account(0), &grant)
        .expect_err("a repeated registration permission grant is refused");
    assert!(matches!(
        duplicate,
        ValidationFail::InstructionFailed(InstructionExecutionError::Repetition(_))
    ));
    assert_eq!(
        tx.world
            .account_permissions_iter(&recipient)
            .unwrap()
            .collect::<Vec<_>>(),
        vec![&token]
    );

    let other: Permission =
        iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
            account: holder.clone(),
        }
        .into();
    assert!(tx.world.account_permissions().get(&holder).is_none());
    assert!(!tx.world.remove_account_permission(&holder, &token));
    assert!(!tx.world.add_account_permission(&holder, token.clone()));
    assert!(!tx.world.add_account_permission(&holder, other.clone()));
    assert!(tx.world.remove_account_permission(&holder, &token));
    assert!(
        tx.world
            .account_permissions()
            .get(&holder)
            .unwrap()
            .contains(&other)
    );
    assert!(tx.world.remove_account_permission(&holder, &other));
    assert!(tx.world.account_permissions().get(&holder).is_none());
    assert!(!tx.world.remove_account_permission(&holder, &other));
    assert!(!tx.world.add_account_permission(&holder, token.clone()));
    assert!(tx.world.add_account_permission(&holder, token.clone()));
    assert_eq!(
        tx.world
            .account_permissions_iter(&holder)
            .unwrap()
            .collect::<Vec<_>>(),
        vec![&token]
    );
}
// formal/lean/findings/privacy.md — an active parameter record with an empty effective interval.
#[test]
fn active_confidential_parameter_with_empty_interval_is_refused_by_initial_executor() {
    use iroha_data_model::{
        confidential::{ConfidentialParamsId, ConfidentialStatus, PedersenParams, PoseidonParams},
        isi::confidential::{PublishPedersenParams, PublishPoseidonParams},
    };
    use iroha_executor_data_model::permission::governance::CanManageConfidentialParams;

    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let manager = account(1);
    let id = ConfidentialParamsId::new(7);
    let publications: [InstructionBox; 2] = [
        PublishPedersenParams {
            params: PedersenParams {
                params_id: id,
                generators_hash: [0x11; 32],
                constants_hash: [0x22; 32],
                metadata_uri_cid: None,
                params_cid: None,
                activation_height: Some(5),
                withdraw_height: Some(5),
                status: ConfidentialStatus::Active,
            },
        }
        .into(),
        PublishPoseidonParams {
            params: PoseidonParams {
                params_id: id,
                round_constants_hash: [0x33; 32],
                mds_matrix_hash: [0x44; 32],
                metadata_uri_cid: None,
                params_cid: None,
                activation_height: Some(5),
                withdraw_height: Some(5),
                status: ConfidentialStatus::Active,
            },
        }
        .into(),
    ];
    for publication in publications {
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(publication.id().as_bytes()));
        tx.world
            .add_account_permission(&manager, CanManageConfidentialParams.into());
        let executor = tx.world.executor().clone();
        let refusal = executor
            .execute_instruction(&mut tx, &manager, &publication)
            .expect_err("Initial executor should refuse confidential parameter publication");
        assert!(
            matches!(refusal, ValidationFail::NotPermitted(ref reason)
                if reason == &format!("Initial executor does not admit unclassified native instruction `{}`", publication.id())),
            "{refusal:?}"
        );
        assert!(tx.world.pedersen_params().get(&id).is_none());
        assert!(tx.world.poseidon_params().get(&id).is_none());
    }
}
// Admission is independent of handler data. Use ordinary payloads and require the exact
// unclassified-instruction refusal so a fixture or handler error cannot pass this check.
fn assert_initial_instruction_is_unclassified(instruction: impl Into<InstructionBox>) {
    let instruction = instruction.into();
    let expected = format!(
        "Initial executor does not admit unclassified native instruction `{}`",
        instruction.id()
    );
    assert_initial_refusal(&instruction, &expected);
}

fn assert_initial_refusal(instruction: &InstructionBox, expected: &str) {
    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"initial admission"));
    let executor = tx.world.executor().clone();
    let refusal = executor
        .execute_instruction(&mut tx, &account(1), instruction)
        .unwrap_err();
    assert!(
        matches!(&refusal, ValidationFail::NotPermitted(reason) if reason == expected),
        "{refusal:?}"
    );
}

// formal/lean/findings/finance.md — A filled DeFi intent can violate the owner's terms.
#[test]
fn filled_defi_intent_is_outside_initial_admission() {
    use iroha_data_model::isi::defi::SettleDefiIntent;
    assert_initial_instruction_is_unclassified(SettleDefiIntent {
        owner: account(1),
        intent_id: "sample".parse().unwrap(),
        solver: account(1),
        amount_out: 1_u32.into(),
        fill_slot: 1,
        status: "filled".parse().unwrap(),
    });
}

// formal/lean/findings/finance.md — RWA merge skips the configured metadata size limit.
#[test]
fn rwa_merge_is_outside_initial_admission() {
    use iroha_data_model::{
        isi::rwa::MergeRwas,
        rwa::{RwaId, RwaParentRef},
    };
    let parent = RwaId::generated(domain(), Hash::new(b"lot"));
    assert_initial_instruction_is_unclassified(MergeRwas {
        parents: vec![RwaParentRef::new(parent, 1_u32)],
        primary_reference: "sample".into(),
        status: None,
        metadata: iroha_model_base::metadata::Metadata::default(),
    });
}

// formal/lean/findings/finance.md — Reassigning a binding leaves its former UAID indexed.
#[test]
fn uaid_binding_record_is_outside_initial_admission() {
    use iroha_data_model::{
        isi::oracle::RecordTwitterBinding,
        nexus::UniversalAccountId,
        oracle::{FeedConfigVersion, KeyedHash, TwitterBindingAttestation, TwitterBindingStatus},
    };
    let attestation = TwitterBindingAttestation {
        binding_hash: KeyedHash::new("test", b"pepper", b"sample"),
        uaid: UniversalAccountId::from_hash(Hash::new(b"account")),
        status: TwitterBindingStatus::Following,
        tweet_id: Some("sample".into()),
        challenge_hash: None,
        expires_at_ms: 600_001,
        observed_at_ms: 1,
        request_hash: Hash::new(b"request"),
        slot: 1,
        feed_config_version: FeedConfigVersion(1),
    };
    assert_initial_instruction_is_unclassified(RecordTwitterBinding {
        attestation,
        feed_id: "twitter_follow_binding".parse().unwrap(),
    });
}

// formal/lean/findings/finance.md — The even-sample oracle median and signed oracle distance.
#[test]
fn oracle_aggregation_is_outside_initial_admission() {
    use iroha_data_model::isi::oracle::AggregateOracleFeed;
    assert_initial_instruction_is_unclassified(AggregateOracleFeed {
        feed_id: "sample".parse().unwrap(),
        slot: 1,
        request_hash: Hash::new(b"sample"),
        evidence_hashes: vec![],
    });
}

// formal/lean/findings/finance.md — Reduced dispute resolution requests a penalty that the verifier rejects.
#[test]
fn reduced_oracle_dispute_is_outside_initial_admission() {
    use iroha_data_model::{
        isi::oracle::ResolveOracleDispute,
        oracle::{OracleDisputeId, OracleDisputeOutcome},
    };
    assert_initial_instruction_is_unclassified(ResolveOracleDispute {
        dispute_id: OracleDisputeId(1),
        outcome: OracleDisputeOutcome::Reduced,
        notes: String::new(),
    });
}

// formal/lean/findings/custody.md — Social reward funding and escrow obligations can share a balance.
#[test]
fn social_reward_funding_is_outside_initial_admission() {
    use iroha_data_model::{isi::social::ClaimTwitterFollowReward, oracle::KeyedHash};
    assert_initial_instruction_is_unclassified(ClaimTwitterFollowReward {
        binding_hash: KeyedHash::new("test", b"pepper", b"sample"),
    });
}

// formal/lean/findings/nexus_musubi_identity.md — Removing a Musubi package member leaves its invitations open.
#[test]
fn musubi_package_member_removal_is_outside_initial_admission() {
    use iroha_data_model::{
        isi::musubi::RemoveMusubiPackageMaintainerV1,
        musubi::{MusubiPackageIdV1, MusubiPackageScopeV1},
    };
    assert_initial_instruction_is_unclassified(RemoveMusubiPackageMaintainerV1 {
        package: MusubiPackageIdV1::new(
            DataSpaceId::UNIVERSAL,
            MusubiPackageScopeV1::DataspaceRoot,
            "sample".parse().unwrap(),
        ),
        account: account(2),
        expected_governance_revision: 1,
    });
}

// formal/lean/findings/nexus_musubi_identity.md — Anybody can spend the endorsement of a pending domain registration.
#[test]
fn standalone_domain_endorsement_is_outside_initial_admission() {
    use iroha_data_model::{
        isi::endorsement::SubmitDomainEndorsement,
        nexus::{DOMAIN_ENDORSEMENT_VERSION_V1, DomainEndorsement, DomainEndorsementSignature},
    };
    let domain_id = domain();
    let mut endorsement = DomainEndorsement {
        version: DOMAIN_ENDORSEMENT_VERSION_V1,
        statement_hash: Hash::new(domain_id.to_string().as_bytes()),
        domain_id,
        committee_id: "sample".into(),
        issued_at_height: 1,
        expires_at_height: 3,
        scope: iroha_data_model::nexus::DomainEndorsementScope::default(),
        signatures: Vec::new(),
        metadata: iroha_model_base::metadata::Metadata::default(),
    };
    let signer = KeyPair::from_seed(vec![0xF1, 3], Algorithm::Ed25519);
    let signature =
        iroha_crypto::Signature::try_new(signer.private_key(), endorsement.body_hash().as_ref())
            .unwrap();
    endorsement.signatures.push(DomainEndorsementSignature {
        signer: signer.public_key().clone(),
        signature,
    });
    assert_initial_instruction_is_unclassified(SubmitDomainEndorsement { endorsement });
}

fn integer_asset_state() -> (State, AssetDefinitionId) {
    use iroha_core::sumeragi::test_chain::TestChainConfig;
    use iroha_data_model::asset::AssetBalancePolicy;
    use iroha_primitives::numeric::{NumericSpec, Quantity};

    let currency = AssetDefinitionId::derive_from_components(domain(), "storage".parse().unwrap());
    let definition = AssetDefinition::new(
        currency.clone(),
        "Storage".to_owned(),
        NumericSpec::integer(),
        AssetBalancePolicy::Global,
        Some(domain()),
    )
    .build(&account(0));
    let accounts = (0..4).map(|i| Account::new(account(i)).build(&account(i)));
    let assets = (0..3).map(|i| {
        Asset::new(
            AssetId::new(currency.clone(), account(i)),
            Quantity::from(200_u32),
        )
    });
    let world = World::with_assets(
        [Domain::new(domain()).build(&account(0))],
        accounts,
        [definition],
        assets,
        [],
    );
    let mut config = TestChainConfig::new(world, 0);
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = account(3);
    config
        .genesis_parameters
        .push(iroha_data_model::parameter::Parameter::Custom(
            fees.into_custom_parameter().unwrap(),
        ));
    (native_genesis::certified_state_with(config), currency)
}

// formal/lean/findings/soracloud.md §7 and §8 — a shared-lease join pays whole asset units, and
// repeated joins neither close the window nor create value.
#[test]
fn shared_lease_joins_split_whole_units_and_conserve_value() {
    use iroha_crypto::Signature;
    use iroha_data_model::{
        isi::soracloud::{JoinSoracloudHfSharedLease, LeaveSoracloudHfSharedLease},
        smart_contract::manifest::ManifestProvenance,
        soracloud::{
            encode_hf_shared_lease_join_provenance_payload,
            encode_hf_shared_lease_leave_provenance_payload,
        },
        sorafs::pin_registry::StorageClass,
    };
    use iroha_model_base::name::Name;
    use iroha_primitives::{json::Json, numeric::Quantity};

    const REPO: &str = "example/shared-model";
    const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
    const TERM_MS: u64 = 60_000;

    let (state, currency) = integer_asset_state();
    let mut block = state.block(ordinary_header(&state));

    let nominal_fee = Quantity::from(100_u32);
    let service: Name = "shared_model".parse().unwrap();
    let join_payload = encode_hf_shared_lease_join_provenance_payload(
        REPO,
        REVISION,
        service.as_ref(),
        None,
        StorageClass::Warm,
        TERM_MS,
        &currency,
        &nominal_fee,
    )
    .unwrap();
    let leave_payload = encode_hf_shared_lease_leave_provenance_payload(
        REPO,
        REVISION,
        StorageClass::Warm,
        TERM_MS,
        None,
        None,
    )
    .unwrap();
    let signed = |member: u8, payload: &[u8]| {
        let signer = KeyPair::from_seed(vec![0xF1, member], Algorithm::Ed25519);
        ManifestProvenance {
            signer: signer.public_key().clone(),
            signature: Signature::try_new(signer.private_key(), payload).unwrap(),
        }
    };
    let join = |member: u8| -> InstructionBox {
        JoinSoracloudHfSharedLease {
            repo_id: REPO.to_owned(),
            resolved_revision: REVISION.to_owned(),
            service_name: service.clone(),
            apartment_name: None,
            storage_class: StorageClass::Warm,
            lease_term_ms: TERM_MS,
            lease_asset_definition_id: currency.clone(),
            base_fee: nominal_fee.clone(),
            provenance: signed(member, &join_payload),
        }
        .into()
    };
    let leave = |member: u8| -> InstructionBox {
        LeaveSoracloudHfSharedLease {
            repo_id: REPO.to_owned(),
            resolved_revision: REVISION.to_owned(),
            storage_class: StorageClass::Warm,
            lease_term_ms: TERM_MS,
            service_name: None,
            apartment_name: None,
            provenance: signed(member, &leave_payload),
        }
        .into()
    };
    // The window opener is the only member that stays. Its third refund exceeds its payment.
    // The last join splits 33 units between two members.
    for (step, (member, instruction, balances)) in [
        (0, join(0), [100_u32, 200, 200, 100]),
        (1, join(1), [150, 150, 200, 100]),
        (1, leave(1), [150, 150, 200, 100]),
        (2, join(2), [200, 150, 150, 100]),
        (2, leave(2), [200, 150, 150, 100]),
        (1, join(1), [250, 100, 150, 100]),
        (2, join(2), [0, 0, 117, 100]),
    ]
    .into_iter()
    .enumerate()
    {
        let step = u8::try_from(step).unwrap();
        let mut tx = block.transaction_for_fastpq_testing(Hash::new([step]));
        tx.world.add_account_permission(
            &account(member),
            Permission::new("CanManageSoracloud".into(), Json::new(())),
        );
        let executor = tx.world.executor().clone();
        executor
            .execute_instruction(&mut tx, &account(member), &instruction)
            .unwrap_or_else(|error| panic!("step {step}: {error:?}"));
        let actual = [0_u8, 1, 2, 3].map(|owner| {
            tx.world
                .assets()
                .get(&AssetId::new(currency.clone(), account(owner)))
                .map_or_else(Quantity::zero, |asset| asset.0.clone())
        });
        let total = |amounts: &mut dyn Iterator<Item = Quantity>| {
            amounts.fold(Quantity::zero(), |total, amount| {
                total.checked_add(&amount).unwrap()
            })
        };
        assert_eq!(total(&mut actual.iter().cloned()), Quantity::from(600_u32));
        if step < 6 {
            assert_eq!(actual, balances.map(Quantity::from), "step {step}");
        } else {
            // Which member receives the odd unit follows the account order.
            assert_eq!(actual[2..], balances.map(Quantity::from)[2..]);
            let mut gains = [
                actual[0].checked_sub(&Quantity::from(250_u32)).unwrap(),
                actual[1].checked_sub(&Quantity::from(100_u32)).unwrap(),
            ];
            gains.sort();
            assert_eq!(gains, [16_u32, 17].map(Quantity::from));
        }
        // Members together have paid exactly what the fee sink received.
        let members = tx.world.soracloud_hf_shared_lease_members();
        let paid = total(&mut members.iter().map(|(_, member)| member.total_paid.clone()));
        let refunded = total(
            &mut members
                .iter()
                .map(|(_, member)| member.total_refunded.clone()),
        );
        assert_eq!(paid.checked_sub(&refunded).unwrap(), nominal_fee);
        tx.apply();
    }
    let view = block.world.soracloud_hf_shared_lease_members();
    assert!(
        view.iter()
            .any(|(_, member)| member.total_refunded > member.total_paid)
    );
}
fn race_manifest(
    payout_policy: iroha_data_model::game::GamePayoutPolicyV1,
) -> iroha_data_model::game::GameManifestV1 {
    use iroha_core_privacy::execution_proofs::race_profile_id_v1;
    use iroha_data_model::{
        execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
        game::{GameAccessV1, GameManifestV1},
    };
    use norito::codec::Encode;

    GameManifestV1 {
        version: 1,
        application_id: Hash::new(b"equipment finding"),
        profile_id: race_profile_id_v1(),
        application_parameters: RaceTrackV1::NeonTokyo.encode(),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: RACE_MAX_TICKS_V1,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy,
    }
}

// formal/lean/findings/game_amx_kaigi.md — Joining a free game with equipment may retain a removed wallet.
#[test]
fn free_game_with_equipment_requires_a_qualified_profile() {
    use iroha_data_model::{
        game::{GamePayoutPolicyV1, game_message_hash_v1},
        game_resources::{GameResourceReservationClauseV1, GameResourceReturnPolicyV1},
        isi::{
            error::InstructionExecutionError,
            game::{JoinGameSessionV1, OpenGameSessionV1},
        },
    };
    use iroha_primitives::numeric::Quantity;

    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"game equipment"));
    let session_id = Hash::new(b"free game");
    let manifest = race_manifest(GamePayoutPolicyV1::NoPayout);
    let manifest_hash = game_message_hash_v1(state.network_id_ref(), "session-manifest", &manifest);
    let asset_definition =
        AssetDefinitionId::derive_from_components(domain(), "game".parse().unwrap());
    let executor = tx.world.executor().clone();
    executor
        .execute_instruction(
            &mut tx,
            &account(0),
            &OpenGameSessionV1 {
                session_id,
                manifest,
                asset_definition: asset_definition.clone(),
                stake: Quantity::zero(),
                join_deadline_height: 50,
            }
            .into(),
        )
        .expect("a free lobby opens with the compiled race profile");
    let join = |slot, resources| JoinGameSessionV1 {
        session_id,
        input_key: KeyPair::from_seed(vec![0xA5, slot], Algorithm::Ed25519)
            .public_key()
            .clone(),
        application_data: vec![slot],
        resources,
        invitation: None,
        expected_manifest_hash: manifest_hash,
        expected_asset_definition: asset_definition.clone(),
        expected_stake: Quantity::zero(),
    };
    executor
        .execute_instruction(&mut tx, &account(1), &join(0, vec![]).into())
        .expect("a participant joins without equipment");

    let equipment = GameResourceReservationClauseV1 {
        nft_id: "engine$retail.universal".parse().unwrap(),
        expected_metadata_hash: Hash::new(b"metadata"),
        role_id: Hash::new(b"engine"),
        policy: GameResourceReturnPolicyV1::ReturnToOriginalOwnerAtTerminal,
    };
    let refusal = executor
        .execute_instruction(&mut tx, &account(2), &join(1, vec![equipment]).into())
        .unwrap_err();
    assert!(
        matches!(&refusal, ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(reason)) if reason.as_ref() == "execution proof profile has not passed qualification; funding disabled"),
        "{refusal:?}"
    );
}

// formal/lean/findings/game_amx_kaigi.md — Deferred settlement needs a funded game.
#[test]
fn deferred_game_settlement_requires_a_qualified_funded_profile() {
    use iroha_core_privacy::execution_proofs::compiled_execution_profiles_v1;
    use iroha_data_model::{
        game::{GamePayoutPolicyV1, game_message_hash_v1},
        isi::{
            error::InstructionExecutionError,
            game::{JoinGameSessionV1, OpenGameSessionV1},
        },
    };
    use iroha_primitives::numeric::Quantity;

    let (state, currency) = integer_asset_state();
    let manifest = race_manifest(GamePayoutPolicyV1::EqualWinnersOrRefund);
    let profiles = compiled_execution_profiles_v1();
    assert!(
        profiles
            .iter()
            .any(|profile| profile.profile_id == manifest.profile_id)
    );
    assert!(profiles.iter().all(|profile| !profile.qualified));
    let manifest_hash = game_message_hash_v1(state.network_id_ref(), "session-manifest", &manifest);
    let session_id = Hash::new(b"funded game");
    let entry_fee = Quantity::from(1_u32);
    let wallet = AssetId::new(currency.clone(), account(1));
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"funded game admission"));
    let executor = tx.world.executor().clone();
    executor
        .execute_instruction(
            &mut tx,
            &account(0),
            &OpenGameSessionV1 {
                session_id,
                manifest,
                asset_definition: currency.clone(),
                stake: entry_fee.clone(),
                join_deadline_height: 50,
            }
            .into(),
        )
        .expect("open a lobby with a one-unit stake");
    let refusal = executor
        .execute_instruction(
            &mut tx,
            &account(1),
            &JoinGameSessionV1 {
                session_id,
                input_key: KeyPair::from_seed(vec![0xA5, 0], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
                application_data: vec![0],
                resources: vec![],
                invitation: None,
                expected_manifest_hash: manifest_hash,
                expected_asset_definition: currency,
                expected_stake: entry_fee,
            }
            .into(),
        )
        .expect_err("a funded game requires a qualified adapter");
    assert!(
        matches!(&refusal, ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(reason))
        if reason.as_ref() == "execution proof profile has not passed qualification; funding disabled"),
        "{refusal:?}"
    );
    let session = tx.world.game_sessions().get(&session_id).unwrap();
    assert!(session.liability.is_zero());
    assert!(session.participants.is_empty());
    assert_eq!(
        tx.world.assets().get(&wallet).unwrap().0,
        Quantity::from(200_u32)
    );
}

// formal/lean/findings/sorafs_pin.md §7 — the ordinary Initial executor closes publication.
#[test]
fn soradns_directory_publication_is_outside_ordinary_initial_admission() {
    assert_initial_refusal(
        &iroha_data_model::isi::soradns::PublishDirectory {
            directory_id: [0x19; 32],
            expected_prev: None,
        }
        .into(),
        "administrative instruction requires an explicit governed lifecycle",
    );
}

fn capacity_declaration(
    owner: &AccountId,
    provider: iroha_data_model::sorafs::capacity::ProviderId,
    gib: u64,
) -> InstructionBox {
    use iroha_data_model::isi::sorafs::RegisterCapacityDeclaration;
    use sorafs_manifest::{
        capacity::{
            CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, CapacityMetadataEntry,
            ChunkerCommitmentV1,
        },
        provider_advert::StakePointer,
    };

    let declaration = CapacityDeclarationV1 {
        version: CAPACITY_DECLARATION_VERSION_V1,
        provider_id: *provider.as_bytes(),
        stake: StakePointer {
            pool_id: [0x29; 32],
            stake_amount: "1".parse().unwrap(),
        },
        committed_capacity_gib: gib,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: "sorafs.sf1@1.0.0".to_owned(),
            profile_aliases: None,
            committed_gib: gib,
            capability_refs: Vec::new(),
        }],
        lane_commitments: Vec::new(),
        pricing: None,
        valid_from: 1,
        valid_until: 10_000,
        metadata: vec![
            CapacityMetadataEntry {
                key: "sorafs.owner_account_id".to_owned(),
                value: owner.to_string(),
            },
            CapacityMetadataEntry {
                key: "sorafs.storage_class".to_owned(),
                value: "hot".to_owned(),
            },
        ],
    };
    RegisterCapacityDeclaration::new(norito::encode_canonical(&declaration).unwrap()).into()
}

fn provision_capacity_reserve(
    tx: &mut iroha_core::state::StateTransaction<'_, '_>,
    currency: AssetDefinitionId,
    provider: iroha_data_model::sorafs::capacity::ProviderId,
    owner: &AccountId,
    reserve_capacity_gib: u64,
) {
    use iroha_data_model::{
        isi::sorafs::{
            DecideSorafsReserveMovement, RegisterSorafsReserveAccount,
            RequestSorafsReserveMovement, SetSorafsReservePolicy, UpsertProviderCredit,
        },
        sorafs::{
            pin_registry::StorageClass,
            pricing::ProviderCreditRecord,
            reserve::{
                RESERVE_AUTHORITY_POLICY_VERSION_V1, ReserveAuthorityPolicyV1, ReserveDuration,
                ReserveMovementKindV1, ReservePolicyV1, ReserveProviderTermsV1, ReserveTier,
            },
        },
    };
    use iroha_executor_data_model::permission::sorafs::{
        CanSetSorafsReservePolicy, CanUpsertSorafsProviderCredit,
    };
    use iroha_primitives::numeric::{Quantity, XorQuantity};

    let manager = account(0);
    tx.world
        .provider_owners_mut_for_testing()
        .insert(provider, owner.clone());
    tx.world
        .add_account_permission(&manager, CanSetSorafsReservePolicy.into());
    tx.world
        .add_account_permission(&manager, CanUpsertSorafsProviderCredit.into());
    let policy = ReserveAuthorityPolicyV1 {
        version: RESERVE_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        economics: ReservePolicyV1::default(),
        asset_definition: currency,
        custody_account: account(3),
        treasury_account: account(2),
        operations_authority: manager.clone(),
        decision_authority: manager.clone(),
        grace_period_days: 7,
        default_after_days: 30,
        max_provider_debt: XorQuantity::try_from_micro(1_000_000_000).unwrap(),
        max_pending_movements_per_provider: 4,
        max_open_appeals_per_provider: 2,
    };
    let digest = policy.digest().unwrap();
    let terms = ReserveProviderTermsV1 {
        provider_id: provider,
        provider_account: owner.clone(),
        tier: ReserveTier::TierA,
        storage_class: StorageClass::Hot,
        duration: ReserveDuration::Monthly,
        capacity_gib: reserve_capacity_gib,
    };
    let bond = XorQuantity::try_from_quantity(Quantity::from(100_u32)).unwrap();
    let credit = ProviderCreditRecord::new(
        provider,
        Quantity::from(10_u32),
        bond.as_quantity().clone(),
        Quantity::zero(),
        Quantity::zero(),
        0,
        0,
        iroha_model_base::metadata::Metadata::default(),
    );
    let movement = [0x43; 32];
    let setup: [(&AccountId, InstructionBox); 5] = [
        (&manager, SetSorafsReservePolicy::new(policy).into()),
        (
            &manager,
            RegisterSorafsReserveAccount::new(terms, digest).into(),
        ),
        (
            owner,
            RequestSorafsReserveMovement::new(
                movement,
                provider,
                ReserveMovementKindV1::TopUp,
                bond,
                1,
                digest,
            )
            .into(),
        ),
        (
            &manager,
            DecideSorafsReserveMovement::new(
                movement,
                2,
                digest,
                true,
                "fund provider reserve".to_owned(),
            )
            .into(),
        ),
        (&manager, UpsertProviderCredit::new(None, credit).into()),
    ];
    let executor = tx.world.executor().clone();
    for (signer, instruction) in setup {
        executor
            .execute_instruction(tx, signer, &instruction)
            .expect("fund provider capacity");
    }
}

// formal/lean/findings/sorafs_pin.md §1 — a larger, fully bonded declaration admits new telemetry
// while retaining historical utilisation. The test exercises only successful owner operations.
#[test]
fn owner_can_expand_bonded_capacity_and_continue_telemetry_with_carried_usage() {
    use iroha_data_model::{
        isi::sorafs::RecordCapacityTelemetry,
        sorafs::capacity::{CapacityTelemetryRecord, ProviderId},
    };

    let (state, currency) = integer_asset_state();
    let header = BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        state.view().latest_block_hash(),
        None,
        10_000,
        0,
    );
    let mut block = state.block(header);
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"owner expands bonded capacity"));
    let owner = account(1);
    let provider = ProviderId::new([0x27; 32]);
    provision_capacity_reserve(&mut tx, currency, provider, &owner, 512);
    let executor = tx.world.executor().clone();
    let report = |end, capacity| {
        RecordCapacityTelemetry::new(
            CapacityTelemetryRecord::new(
                provider,
                end - 1,
                end,
                capacity,
                capacity,
                capacity,
                0,
                0,
                10_000,
                10_000,
                0,
                0,
                0,
                0,
                0,
            )
            .with_nonce(end),
        )
        .into()
    };
    executor
        .execute_instruction(
            &mut tx,
            &owner,
            &capacity_declaration(&owner, provider, 100),
        )
        .unwrap();
    for end in 2..=4 {
        executor
            .execute_instruction(&mut tx, &owner, &report(end, 100))
            .unwrap();
    }
    executor
        .execute_instruction(
            &mut tx,
            &owner,
            &capacity_declaration(&owner, provider, 100),
        )
        .expect("owner renews the existing commitment");
    assert_eq!(
        tx.world
            .capacity_fee_ledger()
            .get(&provider)
            .unwrap()
            .total_declared_gib,
        100
    );
    assert_eq!(
        tx.world
            .capacity_fee_ledger()
            .get(&provider)
            .unwrap()
            .total_utilised_gib,
        300
    );
    executor
        .execute_instruction(
            &mut tx,
            &owner,
            &capacity_declaration(&owner, provider, 512),
        )
        .unwrap();
    executor
        .execute_instruction(&mut tx, &owner, &report(5, 100))
        .unwrap();
    let ledger = tx.world.capacity_fee_ledger().get(&provider).unwrap();
    assert_eq!(
        (
            ledger.total_utilised_gib,
            ledger.last_window_end_epoch,
            ledger.last_nonce
        ),
        (400, 5, 5)
    );
}

fn npos_chain_at_height(mut config: TestChainConfig, height: u64) -> CertifiedTestChain {
    use iroha_data_model::parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    };

    let policy = SumeragiNposParameters::default();
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
    ]);
    let mut chain = CertifiedTestChain::start(config).expect("signed NPoS genesis");
    while chain.height() < height {
        chain.commit(Vec::new());
    }
    chain
}

// formal/lean/findings/sorafs_market.md — reconsideration of a decided provider action.
// Seed a terminal, proposal-bound reducer fixture. Only the successor is run through
// the executor. This checks the documented retry of existing content.
#[test]
fn decided_provider_governance_action_can_start_a_successor_attempt() {
    use iroha_core::{
        governance::parliament::certified_parliament_attempt_for_testing,
        state::{GovernanceProposalRecord, GovernanceProposalStatus},
    };
    use iroha_data_model::{
        governance::types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, ProposalContentId, ProposalKind,
            SorafsProviderGovernanceProposal,
        },
        isi::{
            governance::CreateParliamentGovernanceAttemptV1,
            sorafs::{EstablishSorafsProviderOwnerV1, SorafsProviderGovernanceActionV1},
        },
        sorafs::capacity::ProviderId,
    };
    use iroha_executor_data_model::permission::governance::CanManageParliament;

    const TERMINAL_HEIGHT: u64 = 13;
    let manager = account(0);
    let world = World::with_assets(
        [Domain::new(domain()).build(&manager)],
        (0..3).map(|i| Account::new(account(i)).build(&manager)),
        [],
        [],
        [],
    );
    let chain = npos_chain_at_height(TestChainConfig::new(world, 0), TERMINAL_HEIGHT);
    let kind = ProposalKind::SorafsProviderGovernance(SorafsProviderGovernanceProposal {
        action: Box::new(SorafsProviderGovernanceActionV1::Establish(
            EstablishSorafsProviderOwnerV1 {
                provider_id: ProviderId::new([0x53; 32]),
                owner: account(2),
            },
        )),
    });
    let proposal_id = kind.fingerprint();
    let content = ProposalContentId::new(proposal_id);
    let mut previous = certified_parliament_attempt_for_testing(
        &kind,
        (0..3).map(account).collect(),
        chain.state().network_id_ref(),
        TERMINAL_HEIGHT,
    );
    let original = previous.attempt().id;
    previous
        .mark_execution_failed(original, TERMINAL_HEIGHT)
        .unwrap();
    let next = GovernanceAttemptId::derive_v1(content, 1);

    let state = chain.state();
    let header = BlockHeader::new(
        NonZeroU64::new(TERMINAL_HEIGHT + 1).unwrap(),
        state.view().latest_block_hash(),
        None,
        chain.committed(TERMINAL_HEIGHT).block_time_ms() + 1,
        0,
    );
    let mut block = state.block(header);
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"provider governance retry"));
    tx.world.governance_proposals_mut().insert(
        proposal_id,
        GovernanceProposalRecord {
            proposer: manager.clone(),
            kind: kind.clone(),
            created_height: 1,
            status: GovernanceProposalStatus::ExecutionFailed,
        },
    );
    tx.world
        .put_parliament_attempt_for_testing(original, previous)
        .unwrap();
    tx.world
        .add_account_permission(&manager, CanManageParliament.into());

    let executor = tx.world.executor().clone();
    executor
        .execute_instruction(
            &mut tx,
            &manager,
            &CreateParliamentGovernanceAttemptV1 {
                proposal: kind.clone(),
                attempt_sequence: 1,
            }
            .into(),
        )
        .expect("manager can start a successor for the same provider governance action");

    let successor = tx.world.parliament_attempts().get(&next).unwrap().attempt();
    assert_eq!(successor.status, GovernanceAttemptStatusV1::Active);
    assert_eq!(successor.proposal_content_id, content);
    assert_eq!(successor.sequence, 1);
    assert_eq!(
        tx.world
            .parliament_attempts()
            .get(&original)
            .unwrap()
            .attempt()
            .status,
        GovernanceAttemptStatusV1::ExecutionFailed
    );
    let proposal = tx.world.governance_proposals().get(&proposal_id).unwrap();
    assert_eq!(proposal.kind, kind);
    assert_eq!(proposal.status, GovernanceProposalStatus::Proposed);
}

// Reuse the fixture's proposal-bound sortition requests, then let the first public
// finding close without a result. This makes the reducer produce a valid Rejected
// predecessor with a remaining retry budget.
fn rejected_provider_proposal_attempt(
    kind: &iroha_data_model::governance::types::ProposalKind,
    network: &iroha_data_model::NetworkId,
) -> iroha_core::governance::parliament::ParliamentAttemptStateV1 {
    use iroha_config::parameters::actual::Governance;
    use iroha_core::governance::parliament::{
        ParliamentAttemptStateV1, certified_parliament_attempt_for_testing,
    };
    use iroha_data_model::{
        governance::types::{
            BodyElectionAttemptId, DeliberationPhaseV1, GovernanceAttemptStatusV1,
            GovernanceAttemptV1, GovernanceExpectedHeadAbsentV1, GovernanceExpectedHeadV1,
            GovernanceStageV1, ParliamentBody,
        },
        isi::governance::ParliamentSortitionRequestRegistrationV1,
    };

    let mut candidates: Vec<_> = (0..3).map(account).collect();
    candidates.sort_unstable();
    let sample = certified_parliament_attempt_for_testing(kind, candidates.clone(), network, 13);
    let original = sample.attempt().id;
    let mut previous = ParliamentAttemptStateV1::try_new(
        GovernanceAttemptV1 {
            stage: GovernanceStageV1::Qualification,
            status: GovernanceAttemptStatusV1::Active,
            ..*sample.attempt()
        },
        sample.policy_version(),
        sample.sortition_pulse_delay_blocks(),
        sample.sortition_pulse_epoch_length_blocks(),
        kind.effect_preimage_hash_v1(),
        GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
            subject_id: kind.governed_subject_id_v1().unwrap(),
        }),
        sample.required_bodies().to_vec(),
    )
    .unwrap();
    previous.complete_qualification(original).unwrap();
    let requests: Vec<_> = sample
        .required_bodies()
        .iter()
        .map(|requirement| {
            let id = BodyElectionAttemptId::derive_v1(original, requirement.body, 0);
            ParliamentSortitionRequestRegistrationV1 {
                request: sample.election(&id).unwrap().attempt().request,
                sequence: 0,
            }
        })
        .collect();
    let mut ids: Vec<_> = requests.iter().map(|entry| entry.request.id).collect();
    ids.sort_unstable();
    previous
        .register_sortition_request_batch(original, requests, &candidates)
        .unwrap();
    let rules = BodyElectionAttemptId::derive_v1(original, ParliamentBody::RulesCommittee, 0);
    let drawn = sample.election(&rules).unwrap();
    let request = drawn.attempt().request;
    let height = request.pulse_height;
    let governance = Governance {
        parliament_alternate_size: 0,
        rules_committee_size: 3,
        agenda_council_size: 3,
        interest_panel_size: 3,
        review_panel_size: 3,
        coordination_council_size: 3,
        oversight_committee_size: 3,
        policy_jury_size: 3,
        ..Governance::default()
    };
    previous
        .consume_sortition_pulse_batch(
            original,
            ids,
            (
                request.beacon_session_id,
                height,
                drawn.pulse_id().unwrap(),
                drawn.pulse_output().unwrap(),
            ),
            network,
            &governance,
        )
        .unwrap();
    previous
        .begin_invitation_acceptance(original, rules, height, 1)
        .unwrap();
    for seat in drawn.primary_assignments() {
        previous
            .record_invitation_response(original, rules, &seat.member, true, height)
            .unwrap();
    }
    let body = previous
        .seal_body_roster(original, rules, height + 1)
        .unwrap();
    for phase in [
        DeliberationPhaseV1::Orientation,
        DeliberationPhaseV1::Evidence,
        DeliberationPhaseV1::Questions,
        DeliberationPhaseV1::Responses,
        DeliberationPhaseV1::Deliberation,
        DeliberationPhaseV1::Reflection,
    ] {
        previous
            .advance_body_phase(original, body, phase, height + 1, 1)
            .unwrap();
    }
    let deadline = previous
        .body(&body)
        .unwrap()
        .public_finding_deadline_height()
        .unwrap();
    previous
        .fail_public_finding_no_result(original, body, deadline + 1)
        .unwrap();
    previous.validate().unwrap();
    previous.validate_proposal_bindings_v1(kind).unwrap();
    assert_eq!(
        previous.attempt().status,
        GovernanceAttemptStatusV1::Rejected
    );
    previous
}

// formal/lean/findings/sorafs_market.md — the attempt instruction can reconsider
// retained admission and renewal proposals after a committee returned no result.
#[test]
fn rejected_provider_admission_and_renewal_can_start_same_content_successors() {
    use iroha_config::parameters::actual::Governance;
    use iroha_core::state::{GovernanceProposalRecord, GovernanceProposalStatus};
    use iroha_data_model::{
        asset::AssetBalancePolicy,
        governance::types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, ProposalContentId, ProposalKind,
            SorafsProviderGovernanceProposal,
        },
        isi::{
            error::InstructionExecutionError,
            governance::{
                CreateParliamentGovernanceAttemptV1, ProposeSorafsProviderGovernance,
                RegisterCitizen,
            },
            sorafs::SorafsProviderGovernanceActionV1,
        },
        sorafs::provider_admission::governance::ProviderAdmissionGovernanceActionV1,
    };
    use iroha_executor_data_model::permission::governance::CanManageParliament;

    let manager = account(0);
    let custodian = account(1);
    let currency = AssetDefinitionId::derive_from_components(domain(), "bond".parse().unwrap());
    let governance = Governance {
        citizenship_asset_id: currency.clone(),
        citizenship_bond_amount: 50_u64.into(),
        citizenship_escrow_account: custodian.clone(),
        ..Governance::default()
    };
    let bond = governance.citizenship_bond_amount.clone();
    let escrow_asset = AssetId::new(currency.clone(), custodian);
    let definition = AssetDefinition::numeric(
        currency.clone(),
        "Bond",
        AssetBalancePolicy::Global,
        Some(domain()),
    )
    .build(&manager);
    let world = World::with_assets(
        [Domain::new(domain()).build(&manager)],
        (0..3).map(|i| Account::new(account(i)).build(&manager)),
        [definition],
        [Asset::new(
            AssetId::new(currency, manager.clone()),
            bond.clone(),
        )],
        [],
    );
    let mut config = TestChainConfig::new(world, 0);
    config.governance = Some(governance);
    let chain = npos_chain_at_height(config, 6);
    let state = chain.state();
    let header = BlockHeader::new(
        NonZeroU64::new(7).unwrap(),
        state.view().latest_block_hash(),
        None,
        chain.committed(6).block_time_ms() + 1,
        0,
    );
    let mut block = state.block(header);
    for action in [
        ProviderAdmissionGovernanceActionV1::Admit(
            include_bytes!("../../../fixtures/sorafs_manifest/provider_admission/envelope_v1.to")
                .to_vec(),
        ),
        ProviderAdmissionGovernanceActionV1::Renew(
            include_bytes!("../../../fixtures/sorafs_manifest/provider_admission/renewal_v1.to")
                .to_vec(),
        ),
    ] {
        let action = SorafsProviderGovernanceActionV1::Admission(action);
        action.validate().expect("canonical provider action");
        let propose: InstructionBox = ProposeSorafsProviderGovernance {
            action: action.clone(),
        }
        .into();
        let kind = ProposalKind::SorafsProviderGovernance(SorafsProviderGovernanceProposal {
            action: Box::new(action),
        });
        let fingerprint = kind.fingerprint();
        let content = ProposalContentId::new(fingerprint);
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(fingerprint));
        let executor = tx.world.executor().clone();
        executor
            .execute_instruction(
                &mut tx,
                &manager,
                &RegisterCitizen {
                    owner: manager.clone(),
                    amount: bond.clone(),
                }
                .into(),
            )
            .expect("proposer bonds its funded balance through the executor");
        assert_eq!(tx.world.assets().get(&escrow_asset).unwrap().0, bond);
        let previous = rejected_provider_proposal_attempt(&kind, state.network_id_ref());
        let predecessor = previous.attempt().id;
        tx.world
            .put_parliament_attempt_for_testing(predecessor, previous)
            .unwrap();
        tx.world.governance_proposals_mut().insert(
            fingerprint,
            GovernanceProposalRecord {
                proposer: manager.clone(),
                kind: kind.clone(),
                created_height: 1,
                status: GovernanceProposalStatus::Rejected,
            },
        );
        let refusal = executor
            .execute_instruction(&mut tx, &manager, &propose)
            .expect_err("ordinary proposal replay checks the retained terminal status");
        assert!(
            matches!(&refusal, ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(reason)) if reason.as_ref() == "typed governance proposal is not a canonical certificate-only Parliament record"),
            "{refusal:?}"
        );
        assert_eq!(
            tx.world
                .governance_proposals()
                .get(&fingerprint)
                .unwrap()
                .status,
            GovernanceProposalStatus::Rejected
        );
        tx.world
            .add_account_permission(&manager, CanManageParliament.into());
        let successor = GovernanceAttemptId::derive_v1(content, 1);
        executor
            .execute_instruction(
                &mut tx,
                &manager,
                &CreateParliamentGovernanceAttemptV1 {
                    proposal: kind.clone(),
                    attempt_sequence: 1,
                }
                .into(),
            )
            .expect("an authorized manager can reconsider the same rejected content");
        assert_eq!(
            tx.world
                .parliament_attempts()
                .get(&predecessor)
                .unwrap()
                .attempt()
                .status,
            GovernanceAttemptStatusV1::Rejected
        );
        let attempt = tx
            .world
            .parliament_attempts()
            .get(&successor)
            .unwrap()
            .attempt();
        assert_eq!(
            (
                attempt.proposal_content_id,
                attempt.sequence,
                attempt.status
            ),
            (content, 1, GovernanceAttemptStatusV1::Active)
        );
        let proposal = tx.world.governance_proposals().get(&fingerprint).unwrap();
        assert_eq!(proposal.kind, kind);
        assert_eq!(proposal.status, GovernanceProposalStatus::Proposed);
    }
}
