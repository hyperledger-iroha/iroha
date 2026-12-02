//! Executor evidence for instruction-model findings and their observable boundaries.
#[path = "common/native_genesis.rs"]
mod native_genesis;

use mv::storage::StorageReadOnly;
use std::num::NonZeroU64;

use iroha_core::{
    retail_fee,
    state::{State, World, WorldReadOnly},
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
#[test]
fn initial_executor_denies_issuer_only_retail_enrollment() {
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
    tx.world
        .add_account_permission(&issuer, CanRegisterAccount { domain: domain() }.into());
    assert!(retail_fee::is_account_issuer_for_primary_alias(&tx.world, &issuer, &wallet).unwrap());
    let instruction = SetKeyValue::account(
        wallet.clone(),
        RETAIL_FEE_ENROLLMENT_METADATA_KEY.parse().unwrap(),
        true,
    )
    .into();
    let executor = tx.world.executor().clone();
    let refusal = executor
        .execute_instruction(&mut tx, &issuer, &instruction)
        .unwrap_err();
    assert!(
        matches!(&refusal, ValidationFail::NotPermitted(reason)
        if reason == "Can't set value to the metadata of another account"),
        "{refusal:?}"
    );
    assert!(
        retail_fee::account_state(&tx.world, &wallet)
            .unwrap()
            .is_none()
    );
}

// formal/lean/findings/registry.md — First direct permission insertion reports pre-existing membership.
// The grant instruction discards this return value. Only a direct call can observe the discrepancy.
#[test]
fn first_direct_permission_insertion_reports_pre_existing_membership() {
    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"permission membership"));
    let holder = account(1);
    let token: Permission = CanRegisterAccount { domain: domain() }.into();
    let recipient = account(2);
    assert!(tx.world.account_permissions().get(&recipient).is_none());
    let executor = tx.world.executor().clone();
    executor
        .execute_instruction(
            &mut tx,
            &account(0),
            &Grant::account_permission(token.clone(), recipient.clone()).into(),
        )
        .expect("the domain owner can grant its registration capability");
    assert!(
        tx.world
            .account_contains_inherent_permission(&recipient, &token)
    );

    assert!(tx.world.account_permissions().get(&holder).is_none());
    assert!(tx.world.add_account_permission(&holder, token.clone()));
    assert!(tx.world.remove_account_permission(&holder, &token));
    assert!(
        tx.world
            .account_permissions()
            .get(&holder)
            .unwrap()
            .is_empty()
    );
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

fn integer_lease_state() -> (State, AssetDefinitionId) {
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

// formal/lean/findings/soracloud.md §8 — shared-lease proration ignores the settlement asset's scale.
#[test]
fn shared_lease_proration_ignores_the_assets_numeric_specification() {
    use iroha_crypto::Signature;
    use iroha_data_model::{
        isi::{
            error::{InstructionEvaluationError, InstructionExecutionError, TypeError},
            soracloud::JoinSoracloudHfSharedLease,
        },
        smart_contract::manifest::ManifestProvenance,
        soracloud::encode_hf_shared_lease_join_provenance_payload,
        sorafs::pin_registry::StorageClass,
    };
    use iroha_model_base::name::Name;
    use iroha_primitives::{
        json::Json,
        numeric::{NumericSpec, Quantity},
    };

    const REPO: &str = "example/shared-model";
    const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
    const TERM_MS: u64 = 60_000;

    let (state, currency) = integer_lease_state();
    let mut block = state.block(ordinary_header(&state));

    let nominal_fee = Quantity::from(100_u32);
    let service: Name = "shared_model".parse().unwrap();
    let payload = encode_hf_shared_lease_join_provenance_payload(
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
    for member in 0..3_u8 {
        let signer = KeyPair::from_seed(vec![0xF1, member], Algorithm::Ed25519);
        let instruction = JoinSoracloudHfSharedLease {
            repo_id: REPO.to_owned(),
            resolved_revision: REVISION.to_owned(),
            service_name: service.clone(),
            apartment_name: None,
            storage_class: StorageClass::Warm,
            lease_term_ms: TERM_MS,
            lease_asset_definition_id: currency.clone(),
            base_fee: nominal_fee.clone(),
            provenance: ManifestProvenance {
                signer: signer.public_key().clone(),
                signature: Signature::try_new(signer.private_key(), &payload).unwrap(),
            },
        }
        .into();
        let mut tx = block.transaction_for_fastpq_testing(Hash::new([member]));
        tx.world.add_account_permission(
            &account(member),
            Permission::new("CanManageSoracloud".into(), Json::new(())),
        );
        let executor = tx.world.executor().clone();
        let result = executor.execute_instruction(&mut tx, &account(member), &instruction);
        if member < 2 {
            result.expect("whole-unit join and refund must succeed");
            tx.apply();
            continue;
        }
        let error = result.expect_err("third join requires a fractional refund of whole units");
        assert!(
            matches!(&error, ValidationFail::InstructionFailed(InstructionExecutionError::Evaluate(
                InstructionEvaluationError::Type(TypeError::AssetNumericSpec(mismatch))))
                if mismatch.expected == NumericSpec::integer() && mismatch.actual == NumericSpec::fractional(9)),
            "{error:?}"
        );
        assert_eq!(
            tx.world.soracloud_hf_shared_lease_members().iter().count(),
            2
        );
        assert_eq!(
            tx.world
                .assets()
                .get(&AssetId::new(currency.clone(), account(member)))
                .unwrap()
                .0,
            Quantity::from(200_u32)
        );
    }
}
// formal/lean/findings/game_amx_kaigi.md — Joining a free game with equipment may retain a removed wallet.
// The compiled profile's qualification check runs before Join can reserve any equipment.
#[test]
fn free_game_with_equipment_requires_a_qualified_profile() {
    use iroha_core_privacy::execution_proofs::race_profile_id_v1;
    use iroha_data_model::{
        execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
        game::{GameAccessV1, GameManifestV1, GamePayoutPolicyV1, game_message_hash_v1},
        game_resources::{GameResourceReservationClauseV1, GameResourceReturnPolicyV1},
        isi::{
            error::InstructionExecutionError,
            game::{JoinGameSessionV1, OpenGameSessionV1},
        },
    };
    use iroha_primitives::numeric::Quantity;
    use norito::codec::Encode;

    let state = state();
    let mut block = state.block(ordinary_header(&state));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"game equipment"));
    let session_id = Hash::new(b"free game");
    let manifest = GameManifestV1 {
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
        payout_policy: GamePayoutPolicyV1::NoPayout,
    };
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
