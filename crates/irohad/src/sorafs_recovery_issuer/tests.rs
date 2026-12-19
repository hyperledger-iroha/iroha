//! Independent authority and configuration boundaries.
use super::*;
use iroha_config::{
    base::toml::TomlSource, parameters::actual::SorafsNativeTransactionSignerBinding,
};
use iroha_crypto::{ExposedPrivateKey, Hash, HashOf};
use iroha_data_model::{asset::AssetDefinitionId, transaction::FeeChargeLimit};
use iroha_fs::PublishMode;
use iroha_model_base::domain::DomainId;
use zeroize::Zeroizing;

pub(super) fn fixture() -> (KeyPair, Scope, Policy) {
    let key = KeyPair::try_from_seed(vec![78; 32], Algorithm::Ed25519).unwrap();
    let scope = Scope {
        network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"recovery issuer test",
        ))),
        authority: AccountId::new(key.public_key().clone()),
        manifest: [3; 32],
        provider: [4; 32],
    };
    let asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("reserve", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let root = std::env::temp_dir();
    let policy = Policy {
        authority: scope.authority.clone(),
        credential: root.join("issuer"),
        journal_dir: root.join("journal"),
        copies: [(scope.manifest, scope.provider)].into(),
        valid_from_unix_ms: 1_000,
        valid_until_unix_ms: 300_000,
        interval_secs: 1,
        fee_payment: FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset,
                7_u32.into(),
            )],
            None,
        ),
    };
    (key, scope, policy)
}

#[test]
fn recovery_without_local_storage_requires_sora_and_a_separate_direct_key() {
    let mut config = Root::from_toml_source(TomlSource::inline(
        crate::config_tests::minimal_config_table(),
    ))
    .unwrap();
    let (key, scope, mut policy) = fixture();
    let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let private = PrivateDirectory::open_or_create(temp.path().join("keys")).unwrap();
    let mut bytes = Zeroizing::new(
        ExposedPrivateKey(key.private_key().clone())
            .try_to_multihash_string()
            .unwrap(),
    );
    bytes.push('\n');
    private
        .write_atomic("issuer", bytes.as_bytes(), PublishMode::CreateNew)
        .unwrap();
    policy.credential = private.path().join("issuer");
    config.torii.sorafs_repair.enabled = false;
    config.torii.sorafs_storage.enabled = false;
    config.torii.sorafs_discovery.discovery_enabled = false;
    config.torii.sorafs_gc.enabled = false;
    assert!(!crate::sora_features_requiring_flag(&config).contains(&"SoraFS"));
    config.torii.sorafs_repair.recovery = Some(policy.clone());
    assert!(crate::sora_features_requiring_flag(&config).contains(&"SoraFS"));
    check_role(&policy, &config).unwrap();
    config
        .torii
        .sorafs_storage
        .native_transaction_signers
        .repair = Some(SorafsNativeTransactionSignerBinding {
        software_credential: Some(policy.credential.clone()),
        handle: "software://sorafs/repair/primary".into(),
        authority: scope.authority,
        algorithm: Algorithm::Ed25519,
        public_key: key.public_key().clone(),
        revision: 1,
        policy_digest: [1; 32],
    });
    assert!(check_role(&policy, &config).is_err());
    config
        .torii
        .sorafs_storage
        .native_transaction_signers
        .repair = None;
    let node_key = std::mem::replace(&mut config.common.key_pair, key);
    assert!(check_role(&policy, &config).is_err());
    policy.authority = AccountId::new(node_key.public_key().clone());
    assert!(credential(&policy).is_err());
}

#[test]
fn typed_policy_cannot_omit_the_cap_or_expand_the_window() {
    let (_, _, mut policy) = fixture();
    validate_policy(&policy).unwrap();
    policy.interval_secs = 0;
    assert!(validate_policy(&policy).is_err());
    policy.interval_secs = 1;
    policy.valid_until_unix_ms = u64::MAX;
    assert!(validate_policy(&policy).is_err());
    policy.valid_until_unix_ms = 10_000;
    policy.fee_payment = FeePaymentIntent::authority(vec![], None);
    assert!(validate_policy(&policy).is_err());
}
