//! Tests for the built-in parameter defaults.
use super::{governance, network, nexus::fees, oracle, pipeline, queue, torii};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::AccountId;
#[test]
fn gas_technical_account_matches_default_bootstrap_identity() {
    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        super::common::chain_discriminant(),
    );
    let parsed = AccountId::parse_encoded(pipeline::GAS_TECH_ACCOUNT_ID)
        .expect("default gas technical account must be canonical I105");
    assert_eq!(parsed, governance::bond_escrow_account_id());
}
#[test]
fn sponsor_vault_custody_account_is_canonical_and_dedicated() {
    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        super::common::chain_discriminant(),
    );
    let parsed = AccountId::parse_encoded(fees::SPONSOR_VAULT_CUSTODY_ACCOUNT_ID)
        .expect("default sponsor vault custody account must be canonical I105");
    assert_eq!(parsed, fees::sponsor_vault_custody_account_id());
    assert_ne!(parsed.to_string(), pipeline::GAS_TECH_ACCOUNT_ID);
}
/// Keep the default literals bound to the commitments derived from the configured keys.
#[test]
fn account_defaults_match_the_pinned_commitments() {
    const GAS_TECH: &str =
        "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ";
    const SPONSOR_VAULT_CUSTODY: &str =
        "soraQﾌcｴSYLｳaPﾊRﾑT1JｸJﾊCAFdﾖpヰCdHkﾋh7ovﾔ4HｼvDPqﾋNﾃｶﾅﾈｾﾚｶPiｴｻsGｻVJSYGK";
    assert_eq!(pipeline::gas_tech_account(), GAS_TECH);
    assert_eq!(pipeline::GAS_TECH_ACCOUNT_ID, GAS_TECH);
    assert_eq!(fees::fee_sink_account(), GAS_TECH);
    assert_eq!(fees::FEE_SINK_ACCOUNT_ID, GAS_TECH);
    assert_eq!(governance::sorafs_pin_fee::treasury_account(), GAS_TECH);
    assert_eq!(
        super::super::actual::Gas::default().tech_account_id,
        GAS_TECH
    );
    assert_eq!(
        fees::sponsor_vault_custody_account_id()
            .to_i105_for_discriminant(super::common::chain_discriminant())
            .unwrap(),
        SPONSOR_VAULT_CUSTODY
    );
    assert_eq!(
        fees::SPONSOR_VAULT_CUSTODY_ACCOUNT_ID,
        SPONSOR_VAULT_CUSTODY
    );
}
#[test]
fn jdg_signature_schemes_includes_simple_threshold() {
    let schemes = governance::jdg_signature_schemes();
    assert!(schemes.contains(&"simple_threshold".to_string()));
}
#[test]
fn soracloud_public_runtime_defaults_are_non_zero() {
    assert_eq!(torii::SORACLOUD_PUBLIC_RATE_PER_IP_PER_SEC, Some(1_000_000));
    assert_eq!(torii::SORACLOUD_PUBLIC_BURST_PER_IP, Some(10_000_000));
    // One service holds at most 16 of these and one client at most 8, so a single
    // tenant cannot fill the limit of the node.
    assert_eq!(torii::SORACLOUD_PUBLIC_MAX_INFLIGHT.get(), 128);
    assert_eq!(torii::SORACLOUD_PUBLIC_MAX_RESPONSE_BYTES.get(), 960 * 1024);
    assert_eq!(
        torii::SORACLOUD_MUTATION_RATE_PER_ACCOUNT_ORIGIN_PER_SEC,
        Some(1_000_000)
    );
    assert_eq!(
        torii::SORACLOUD_MUTATION_BURST_PER_ACCOUNT_ORIGIN,
        Some(10_000_000)
    );
    assert_eq!(torii::SORACLOUD_MUTATION_MAX_INFLIGHT.get(), 64);
}

#[test]
fn queue_defaults_allow_two_times_legacy_soak_capacity() {
    assert_eq!(queue::CAPACITY.get(), 262_144);
    assert_eq!(queue::CAPACITY_PER_USER.get(), 16_384);
    assert!(queue::CAPACITY_PER_USER < queue::CAPACITY);
    assert_eq!(queue::MAX_RETAINED_BYTES.get(), 128 * 1024 * 1024);
}
#[test]
fn quic_datagrams_default_fail_closed() {
    const {
        assert!(!network::QUIC_DATAGRAMS_ENABLED);
    };
}
#[test]
fn oracle_custody_defaults_are_public_only_and_not_legacy_seeded() {
    let legacy_reward_pool_keypair =
        KeyPair::try_from_seed(b"oracle-reward-pool".to_vec(), Algorithm::Ed25519)
            .expect("legacy reward-pool seed derives");
    let legacy_slash_receiver_keypair =
        KeyPair::try_from_seed(b"oracle-slash-receiver".to_vec(), Algorithm::Ed25519)
            .expect("legacy slash-receiver seed derives");
    let reward_pool = oracle::reward_pool();
    let slash_receiver = oracle::slash_receiver();
    assert_eq!(
        reward_pool,
        AccountId::new(
            oracle::REWARD_POOL_PUBLIC_KEY
                .parse()
                .expect("reward-pool public key")
        )
    );
    assert_eq!(
        slash_receiver,
        AccountId::new(
            oracle::SLASH_RECEIVER_PUBLIC_KEY
                .parse()
                .expect("slash-receiver public key")
        )
    );
    assert_ne!(reward_pool, slash_receiver);
    assert_ne!(
        reward_pool,
        AccountId::new(legacy_reward_pool_keypair.public_key().clone())
    );
    assert_ne!(
        slash_receiver,
        AccountId::new(legacy_slash_receiver_keypair.public_key().clone())
    );
}

#[test]
fn genesis_fee_defaults_do_not_consume_input_decode_quota() {
    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        super::common::chain_discriminant(),
    );
    let expected_fee_sink = AccountId::parse_encoded(fees::FEE_SINK_ACCOUNT_ID).unwrap();
    let expected_sponsor =
        AccountId::parse_encoded(fees::SPONSOR_VAULT_CUSTODY_ACCOUNT_ID).unwrap();
    let quota = norito::DecodeLimits::new(0, 0, 0, 0, 0);
    norito::with_decode_limits_scope(quota, || {
        let policy = fees::genesis_policy();
        assert!(policy.successful_claim_fee_exempt_authorities.is_empty());
        assert_eq!(policy.fee_sink_account_id, expected_fee_sink);
        assert_eq!(policy.sponsor_vault_custody_account_id, expected_sponsor);
        // The fixed-width I105 parser uses inline storage. Check the caller's
        // quota is still in force with an actual allocation request.
        assert_eq!(
            AccountId::parse_encoded(fees::FEE_SINK_ACCOUNT_ID).unwrap(),
            expected_fee_sink
        );
        assert!(matches!(
            norito::core::reserve_decode_allocation(1),
            Err(norito::Error::TotalAllocationExceeded { limit: 0, .. })
        ));
    });
}

#[test]
fn transfer_equivalent_prices_the_metered_reference_at_one_tenth_xor() {
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        NetworkId,
        asset::AssetId,
        block::consensus::RootFeePolicy,
        isi::Transfer,
        transaction::{
            FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder, fee_metered_bytes,
        },
    };
    use iroha_primitives::numeric::Numeric;

    let policy = fees::genesis_policy();
    let signer = KeyPair::try_from_seed(b"fee-reference".to_vec(), Algorithm::Ed25519).unwrap();
    let sender = AccountId::new(signer.public_key().clone());
    let limit = FeeChargeLimit {
        kind: FeeChargeKind::Nexus,
        asset_definition_id: policy.fee_asset_id.clone(),
        max_amount: fees::transfer_equivalent_unit_fee(),
    };
    let mut builder = TransactionBuilder::new(
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"fee-reference"))),
        sender.clone(),
        FeePaymentIntent::authority(vec![limit], None),
    )
    .with_instructions([Transfer::asset_quantity(
        AssetId::new(policy.fee_asset_id.clone(), sender),
        1_000_u32,
        policy.fee_sink_account_id.clone(),
    )]);
    builder.set_ttl(std::time::Duration::from_secs(120));
    let tx = builder.sign(signer.private_key());
    let bytes = u64::try_from(fee_metered_bytes(&tx).unwrap()).unwrap();
    assert_eq!(bytes, fees::TRANSFER_EQUIVALENT_BYTES);
    let work = policy
        .per_gas_unit_fee
        .try_mul_decimal(&Numeric::from(RootFeePolicy::NATIVE_TRANSFER_GAS))
        .unwrap();
    let storage = policy
        .per_byte_fee
        .try_mul_decimal(&Numeric::from(bytes))
        .unwrap();
    assert!(!work.is_zero() && !storage.is_zero());
    assert!(policy.base_fee.is_zero() && policy.per_instruction_fee.is_zero());
    assert_eq!(
        work.checked_add(&storage).unwrap(),
        fees::transfer_equivalent_unit_fee()
    );
    assert_eq!(fees::transfer_equivalent_unit_fee().to_string(), "0.1");
}

#[test]
fn transfer_equivalent_rates_match_all_compiled_genesis_profiles() {
    use crate::profile::{Profile, ProfileId};

    let expected = fees::genesis_policy();
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).unwrap();
        let authored = &profile.genesis_recipe().root_fees;
        assert_eq!(authored.base_fee, expected.base_fee, "{id}");
        assert_eq!(
            authored.per_instruction_fee, expected.per_instruction_fee,
            "{id}"
        );
        assert_eq!(authored.per_byte_fee, expected.per_byte_fee, "{id}");
        assert_eq!(authored.per_gas_unit_fee, expected.per_gas_unit_fee, "{id}");
    }
}
