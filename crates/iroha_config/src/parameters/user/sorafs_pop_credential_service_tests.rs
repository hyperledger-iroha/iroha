//! Focused parser tests for the SoraFS PoP credential-service policy.

use super::*;

fn ed25519_public_hex(seed: u8) -> String {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("key");
    hex::encode(key.public_key().to_bytes().1)
}

fn valid_config() -> SorafsPopCredentialService {
    SorafsPopCredentialService {
        enabled: true,
        issuer_state_dir: PathBuf::from("/var/lib/iroha/sorafs/pop/issuer"),
        wallet_state_dir: PathBuf::from("/var/lib/iroha/sorafs/pop/wallet"),
        issuer_policy_digest_hex: Some("41".repeat(32)),
        issuer_id: Some("pop-issuer-sora-foundation".to_owned()),
        issuer_signer_handle: Some("software://sorafs/pop-credentials/primary".to_owned()),
        issuer_public_key_hex: Some(ed25519_public_hex(0x11)),
        enrollment_recipient_key_id: Some("kms://pop/enrollment/primary".to_owned()),
        enrollment_recipient_public_key_digest_hex: Some("61".repeat(32)),
        wallet_recipient_key_id: Some("kms://pop/wallet-recipient/primary".to_owned()),
        wallet_recipient_public_key_digest_hex: Some("62".repeat(32)),
        wallet_wrapping_key_id: Some("kms://pop/wallet/primary".to_owned()),
        runtime_provider_registry_handle: Some("runtime://pop/providers/primary".to_owned()),
        runtime_provider_registry_revision: Some(7),
        runtime_provider_registry_policy_digest_hex: Some("51".repeat(32)),
        approval_quorum: 2,
        approval_signers: vec![
            SorafsPopApprovalSigner {
                signer_id: "approver-a".to_owned(),
                public_key_hex: ed25519_public_hex(0x21),
                revoked_at_epoch: None,
            },
            SorafsPopApprovalSigner {
                signer_id: "approver-b".to_owned(),
                public_key_hex: ed25519_public_hex(0x22),
                revoked_at_epoch: None,
            },
        ],
        ..SorafsPopCredentialService::default()
    }
}

fn assert_rejected(config: SorafsPopCredentialService) {
    let mut emitter = Emitter::new();
    assert!(config.parse(true, &mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

config_user_logical_case!(#[test] sync config_user_case_0295, "governed_pop_policy_parses_without_runtime_secrets", "user/sorafs_pop_credential_service_tests.rs", 314, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4279ae6e5d13e5d835c44f8e12057253812c3a6d3fd3ef78440005e4c8a07090", "6d3a1bbd26a08036bc72ba84578362cb26063c7a2610dc46d06a7a07746f1e80", 13 => { let mut emitter = Emitter::new(); let parsed = valid_config() .parse(true, &mut emitter) .expect("enabled policy"); assert!(emitter.into_result().is_ok()); assert_eq!(parsed.issuer_policy_digest, [0x41; 32]); assert_eq!(parsed.approval_quorum, 2); assert_eq!(parsed.approval_signers.len(), 2); assert_eq!(parsed.worker_interval, Duration::from_secs(1)); assert_eq!(parsed.max_finalized_time_skew, Duration::from_secs(30)); assert_eq!(parsed.enrollment_recipient_public_key_digest, [0x61; 32]); assert_eq!( parsed.wallet_recipient_key_id, "kms://pop/wallet-recipient/primary" ); assert_eq!(parsed.wallet_recipient_public_key_digest, [0x62; 32]); assert_eq!(parsed.wallet_wrapping_key_id, "kms://pop/wallet/primary"); assert_eq!( parsed.runtime_provider_registry_handle, "runtime://pop/providers/primary" ); assert_eq!(parsed.runtime_provider_registry_revision, 7); assert_eq!(parsed.runtime_provider_registry_policy_digest, [0x51; 32]); });

config_user_logical_case!(#[test] sync config_user_case_0296, "disabled_pop_policy_rejects_stale_authority_claims", "user/sorafs_pop_credential_service_tests.rs", 315, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7ba165d647f0dabe7a2c349c2a088b2c02677ca2ad3e278e0fab38132b22cd08", "ec01c61ff5d8fa2a1ff022ddefbc364d044eba6d7db8ca4a3fd44a2ebf758b46", 2 => { let mut config = SorafsPopCredentialService::default(); config.issuer_id = Some("stale-authority".to_owned()); let mut emitter = Emitter::new(); assert!(config.parse(false, &mut emitter).is_none()); assert!(emitter.into_result().is_err()); });

config_user_logical_case!(#[test] sync config_user_case_0297, "unsafe_pop_policy_fails_closed", "user/sorafs_pop_credential_service_tests.rs", 316, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cb088c698453fdc1041165eb3fa2a6e90bb363f421713bdecf0da599c016f131", "d9129d3c1ccb2e56f0ff24aeeb3bea1649549b575ada09875b2aa939145ea18b", 2 => { let mut config = valid_config(); config.issuer_state_dir = PathBuf::from("relative/issuer"); config.issuer_policy_digest_hex = Some("AA".repeat(32)); config.approval_signers[1].signer_id = "approver-a".to_owned(); config.approval_signers[1].public_key_hex = config.approval_signers[0].public_key_hex.clone(); config.approval_signers[1].revoked_at_epoch = Some(0); config.max_seen_nullifiers = 0; config.worker_interval_ms = 0; config.max_finalized_time_skew_secs = 301; let mut emitter = Emitter::new(); assert!(config.parse(true, &mut emitter).is_none()); assert!(emitter.into_result().is_err()); });

config_user_logical_case!(#[test] sync config_user_case_0298, "enabled_pop_policy_requires_storage_and_dual_control", "user/sorafs_pop_credential_service_tests.rs", 317, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d2ca1bc81b588af44c0003080d7b3149b5930ced891631155e7f6254e29bbfe4", "3b4205873912dd27bfee9c7c0651e7a49c88b8639424a2f0b901463cddd402d5", 1 => { let mut config = valid_config(); config.approval_quorum = 1; config.approval_signers.truncate(1); let mut emitter = Emitter::new(); let _ = config.parse(false, &mut emitter); assert!(emitter.into_result().is_err()); });

config_user_logical_case!(#[test] sync config_user_case_0299, "enabled_pop_policy_rejects_missing_or_stale_provider_qualification", "user/sorafs_pop_credential_service_tests.rs", 318, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "73ec2b7e019b3afe558eb52f73674a949fde09edd95c8576cced2c052680d87f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let missing_handle = { let mut config = valid_config(); config.runtime_provider_registry_handle = None; config }; let missing_revision = { let mut config = valid_config(); config.runtime_provider_registry_revision = None; config }; let zero_revision = { let mut config = valid_config(); config.runtime_provider_registry_revision = Some(0); config }; let missing_digest = { let mut config = valid_config(); config.runtime_provider_registry_policy_digest_hex = None; config }; let missing_enrollment_recipient_digest = { let mut config = valid_config(); config.enrollment_recipient_public_key_digest_hex = None; config }; let zero_enrollment_recipient_digest = { let mut config = valid_config(); config.enrollment_recipient_public_key_digest_hex = Some("00".repeat(32)); config }; let missing_wallet_recipient_digest = { let mut config = valid_config(); config.wallet_recipient_public_key_digest_hex = None; config }; let zero_wallet_recipient_digest = { let mut config = valid_config(); config.wallet_recipient_public_key_digest_hex = Some("00".repeat(32)); config }; let zero_digest = { let mut config = valid_config(); config.runtime_provider_registry_policy_digest_hex = Some("00".repeat(32)); config }; for config in [ missing_handle, missing_revision, zero_revision, missing_digest, missing_enrollment_recipient_digest, zero_enrollment_recipient_digest, missing_wallet_recipient_digest, zero_wallet_recipient_digest, zero_digest, ] { assert_rejected(config); } });

config_user_logical_case!(#[test] sync config_user_case_0300, "enabled_pop_policy_rejects_test_marked_provider_handles", "user/sorafs_pop_credential_service_tests.rs", 319, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "125f6a0328eb2f8e3fd8b025b30d1a8a9b2964768aa521852ca3706828b6bee0", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let test_signer = { let mut config = valid_config(); config.issuer_signer_handle = Some("software://sorafs/pop-credentials/test".to_owned()); config }; let test_enrollment_recipient = { let mut config = valid_config(); config.enrollment_recipient_key_id = Some("kms://pop/mock/enrollment".to_owned()); config }; let test_wallet_wrapper = { let mut config = valid_config(); config.wallet_wrapping_key_id = Some("kms://pop/fake/wallet".to_owned()); config }; let test_wallet_recipient = { let mut config = valid_config(); config.wallet_recipient_key_id = Some("kms://pop/mock/wallet-recipient".to_owned()); config }; let test_registry = { let mut config = valid_config(); config.runtime_provider_registry_handle = Some("runtime://pop/providers/placeholder".to_owned()); config }; for config in [ test_signer, test_enrollment_recipient, test_wallet_recipient, test_wallet_wrapper, test_registry, ] { assert_rejected(config); } });
