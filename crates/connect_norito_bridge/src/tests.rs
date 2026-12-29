use std::{ffi::CString, mem::MaybeUninit};

use iroha_crypto::{Algorithm, KeyPair, SignatureOf};
use iroha_data_model::isi::rwa::RwaInstructionBox;

use super::*;

const SMALL_ORDER_ED25519_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const NONCANONICAL_ED25519_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];
const MALFORMED_ED25519_SIGNATURE_R_CASES: [(&str, [u8; 32]); 2] = [
    ("small-order", SMALL_ORDER_ED25519_R),
    ("noncanonical", NONCANONICAL_ED25519_R),
];

#[test]
fn native_signer_jni_contract_revision_is_the_v1_hard_cut() {
    assert_eq!(native_signer_jni_contract_revision(), 1);
}

#[test]
fn disabled_local_fetch_integrity_maps_to_options_error() {
    for field in ["verify_digests", "verify_lengths"] {
        assert_eq!(
            map_local_fetch_error(LocalFetchError::IntegrityVerificationDisabled(field)),
            ERR_FETCH_OPTIONS_JSON,
        );
    }
}

#[test]
fn public_zk_quantity_parser_is_canonical_and_not_u128_bounded() {
    let wide = "340282366920938463463374607431768211456.25";
    assert_eq!(
        parse_public_quantity(wide.to_owned())
            .expect("public Quantity above u128 remains representable")
            .to_string(),
        wide
    );
    for malformed in ["01", "1.0", "-1"] {
        assert!(
            parse_public_quantity(malformed.to_owned()).is_err(),
            "noncanonical or negative public Quantity {malformed:?} must fail"
        );
    }
}

#[test]
fn kagemusha_recipient_parser_requires_the_explicit_taira_discriminant() {
    const TAIRA_CHAIN_DISCRIMINANT: u16 = 369;
    const SORA_CHAIN_DISCRIMINANT: u16 = 753;

    let key_pair = KeyPair::try_from_seed(vec![0x39; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let account_id = AccountId::new(key_pair.public_key().clone());
    let address = AccountAddress::from_account_id(&account_id).expect("account address");
    let taira_recipient = address
        .to_i105_for_discriminant(TAIRA_CHAIN_DISCRIMINANT)
        .expect("Taira recipient");
    let sora_recipient = address
        .to_i105_for_discriminant(SORA_CHAIN_DISCRIMINANT)
        .expect("Sora recipient");

    assert_eq!(
        parse_account_id_for_chain(taira_recipient, TAIRA_CHAIN_DISCRIMINANT)
            .expect("canonical 369 recipient must parse under the scoped guard"),
        account_id
    );
    assert!(
        parse_account_id_for_chain(sora_recipient, TAIRA_CHAIN_DISCRIMINANT).is_err(),
        "a valid 753 recipient must fail when the JNI caller requires Taira 369"
    );
}

#[test]
fn kagemusha_lineage_c_boundary_uses_explicit_chain_and_resolved_asset_id() {
    const TAIRA_CHAIN_DISCRIMINANT: u16 = 369;
    const SORA_CHAIN_DISCRIMINANT: u16 = 753;

    let key_pair = KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let account_id = AccountId::new(key_pair.public_key().clone());
    let recipient = AccountAddress::from_account_id(&account_id)
        .expect("account address")
        .to_i105_for_discriminant(TAIRA_CHAIN_DISCRIMINANT)
        .expect("Taira recipient");
    let chain_id = b"taira";
    let receiver_device_id = b"receiver-device";
    // Runtime/app configuration uses the exact `sbd#cbsi` selector. This
    // low-level ABI receives its exact resolved deployed typed definition ID.
    let asset = AssetDefinitionId::parse_address_literal("7ZepsJTHCVLKsrFFNZGSRGZgvBhv")
        .expect("deployed typed SBD definition ID")
        .to_string()
        .into_bytes();
    assert_eq!(asset, b"7ZepsJTHCVLKsrFFNZGSRGZgvBhv");
    let ambient = connect_norito_chain_discriminant_scope_enter(SORA_CHAIN_DISCRIMINANT);
    assert_ne!(ambient, 0);

    let mut output = ptr::null_mut();
    let mut output_len = 0;
    let status = unsafe {
        connect_norito_kagemusha_recipient_lineage_query_create_v2(
            chain_id.as_ptr(),
            chain_id.len() as c_ulong,
            TAIRA_CHAIN_DISCRIMINANT,
            recipient.as_ptr(),
            recipient.len() as c_ulong,
            receiver_device_id.as_ptr(),
            receiver_device_id.len() as c_ulong,
            asset.as_ptr(),
            asset.len() as c_ulong,
            1,
            &mut output,
            &mut output_len,
        )
    };
    assert_eq!(status, 0);
    assert!(!output.is_null());
    assert_ne!(output_len, 0);
    connect_norito_free(output);

    let status = unsafe {
        connect_norito_kagemusha_recipient_lineage_query_create_v2(
            chain_id.as_ptr(),
            chain_id.len() as c_ulong,
            SORA_CHAIN_DISCRIMINANT,
            recipient.as_ptr(),
            recipient.len() as c_ulong,
            receiver_device_id.as_ptr(),
            receiver_device_id.len() as c_ulong,
            asset.as_ptr(),
            asset.len() as c_ulong,
            1,
            &mut output,
            &mut output_len,
        )
    };
    assert_eq!(status, ERR_AUTHORITY_PARSE);
    assert!(output.is_null());
    assert_eq!(output_len, 0);
    assert_eq!(connect_norito_chain_discriminant_scope_exit(ambient), 0);
}

#[test]
fn bridge_abi_omits_obsolete_process_global_and_kagemusha_exports() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let header = BRIDGE_HEADER_FOR_TESTS;
    let obsolete_exports = [
        ["connect_norito_", "get_chain_discriminant"].concat(),
        ["connect_norito_", "set_chain_discriminant"].concat(),
        [
            "connect_norito_kagemusha_recipient_registration_",
            "lineage_verify_v1",
        ]
        .concat(),
        [
            "connect_norito_kagemusha_request_",
            "authorization_create_v2",
        ]
        .concat(),
    ];

    for (label, contents) in [("Rust source", source), ("C header", header)] {
        for symbol in &obsolete_exports {
            assert!(
                !contents.contains(symbol),
                "{label} must not expose obsolete bridge symbol {symbol}"
            );
        }
    }
}

#[test]
fn java_native_account_entrypoints_require_explicit_chain_context() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let production_helpers = source
        .split_once("fn java_native_validation_fee_current_policy_proof_request_v1(")
        .expect("first Java native helper must remain present")
        .1
        .split_once("#[cfg(test)]\nmod tests")
        .expect("Java native helper region must precede the test module")
        .0;
    let context_free_parser = concat!("parse_account_", "id(");
    assert!(
        !production_helpers.contains(context_free_parser),
        "production java_native_* helpers must never parse account text without explicit chain context"
    );

    for symbol in [
        "java_native_encode_shield_signed_transaction",
        "java_native_encode_unshield_signed_transaction",
        "java_native_encode_register_zk_asset_signed_transaction",
        "java_native_kagemusha_prepare_recipient_request_v2",
        "java_native_kagemusha_create_recipient_lineage_query_v2",
        "java_native_kagemusha_build_redeem_request_v4",
        "java_native_kagemusha_prepare_authorization_v2",
        "java_native_kagemusha_prepare_top_up_v4",
    ] {
        let marker = format!("\nfn {symbol}(");
        let helper = source
            .split_once(&marker)
            .unwrap_or_else(|| panic!("{symbol} must remain present"))
            .1
            .split_once("\n}\n\n#[cfg(")
            .unwrap_or_else(|| panic!("{symbol} must remain a discrete guarded helper"))
            .0;
        assert!(
            helper.contains("chain_discriminant: jni::sys::jint"),
            "{symbol} must require a caller-owned chainDiscriminant"
        );
        assert!(
            helper.contains("parse_account_id_for_chain("),
            "{symbol} must parse account text inside its explicit chain context"
        );
    }
}

#[test]
fn account_onboarding_body_bridge_returns_exact_bare_norito() {
    use iroha_data_model::alias_setup::{
        AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasIntentV1,
        AliasLeaseAcquisitionV1, AliasPlanAnchorV1, AliasPlanDispositionV1, AliasPlanResourceV1,
        AliasQuoteGuardV1, ResolvedAccountAliasV1,
    };
    use norito::codec::Encode as _;

    let key_pair = KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519)
        .expect("derive onboarding bridge authority");
    let authority = AccountId::new(key_pair.public_key().clone());
    let alias = ResolvedAccountAliasV1::new(
        "merchant@paynet".parse().expect("account alias"),
        DataSpaceId::new(7),
    );
    let intent = AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias,
        target_account: authority.clone(),
        provision: AccountProvisionV1::Create,
        role: AccountAliasRoleV1::Primary,
    });
    let body = ConnectAccountOnboardingPlanBodyV1 {
        version: 1,
        request: ConnectAccountOnboardingPlanRequestV1 {
            version: 1,
            alias: "merchant@paynet".to_owned(),
            account_id: authority.to_string(),
            permissions: vec!["CanManageAlias".to_owned()],
        },
        authority,
        chain_id: ChainId::from("onboarding-bridge-test"),
        anchor: AliasPlanAnchorV1 {
            block_height: 9,
            block_hash: Hash::new(b"onboarding-bridge-anchor"),
        },
        resource: AliasPlanResourceV1 {
            intent,
            disposition: AliasPlanDispositionV1::NoOp,
            quote: None,
            instruction_index: None,
        },
        acquisition: AliasLeaseAcquisitionV1::new(1, None),
        quote_guard: AliasQuoteGuardV1 {
            expected_policy_version: 2,
            expected_payment_asset: "4rPeAP6jAjiLVZThZYwwPRBuQagt"
                .parse()
                .expect("payment asset"),
            max_amount: "10".parse::<Quantity>().expect("quantity"),
            valid_until_ms: 50_000,
        },
        instructions: Vec::new(),
        owner_auto_renew_instruction: None,
        valid_until_ms: 50_000,
    };
    let expected = body.encode();
    let json = norito::json::to_vec(&body).expect("onboarding body JSON");
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_encode_account_onboarding_plan_body_v1(
            json.as_ptr(),
            c_ulong::try_from(json.len()).expect("JSON length"),
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, 0);
    assert!(!out_ptr.is_null());
    let actual = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    connect_norito_free(out_ptr);
    assert_eq!(actual, expected);
}

#[test]
fn alias_instruction_bridge_registry_decodes_and_reencodes_exact_frame() {
    use iroha_data_model::{
        alias_setup::{
            AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasIntentV1,
            AliasLeaseAcquisitionV1, AliasQuoteGuardV1, ResolvedAccountAliasV1,
        },
        isi::alias_setup::{EnsureAlias, RenewAliasLease},
    };

    let key_pair = KeyPair::try_from_seed(vec![0x52; 32], Algorithm::Ed25519)
        .expect("derive alias bridge account");
    let instruction = EnsureAlias::new(
        AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
            alias: ResolvedAccountAliasV1::new(
                "merchant@paynet".parse().expect("account alias"),
                DataSpaceId::new(7),
            ),
            target_account: AccountId::new(key_pair.public_key().clone()),
            provision: AccountProvisionV1::Existing,
            role: AccountAliasRoleV1::Additional,
        }),
        AliasLeaseAcquisitionV1::new(1, None),
        AliasQuoteGuardV1 {
            expected_policy_version: 2,
            expected_payment_asset: "4rPeAP6jAjiLVZThZYwwPRBuQagt"
                .parse()
                .expect("payment asset"),
            max_amount: "10".parse::<Quantity>().expect("quantity"),
            valid_until_ms: 50_000,
        },
    );
    let boxed: InstructionBox = instruction.into();
    let (wire_id, framed) = framed_instruction_payload(&boxed).expect("frame EnsureAlias");
    assert_eq!(wire_id, EnsureAlias::WIRE_ID);

    let mut out_frame_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_frame_len: c_ulong = 0;
    let mut out_json_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_json_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_alias_instruction_round_trip_v1(
            wire_id.as_ptr(),
            c_ulong::try_from(wire_id.len()).expect("wire ID length"),
            framed.as_ptr(),
            c_ulong::try_from(framed.len()).expect("frame length"),
            &mut out_frame_ptr,
            &mut out_frame_len,
            &mut out_json_ptr,
            &mut out_json_len,
        )
    };
    assert_eq!(status, 0);
    assert!(!out_frame_ptr.is_null());
    assert!(!out_json_ptr.is_null());
    let actual_frame =
        unsafe { slice::from_raw_parts(out_frame_ptr, out_frame_len as usize).to_vec() };
    let actual_json =
        unsafe { slice::from_raw_parts(out_json_ptr, out_json_len as usize).to_vec() };
    connect_norito_free(out_frame_ptr);
    connect_norito_free(out_json_ptr);
    assert_eq!(actual_frame, framed);
    let decoded_json: JsonValue =
        norito::json::from_slice(&actual_json).expect("typed alias bridge JSON");
    assert!(matches!(decoded_json, JsonValue::Object(_)));

    let wrong_wire_id = RenewAliasLease::WIRE_ID;
    let mut rejected_frame_ptr: *mut c_uchar = ptr::null_mut();
    let mut rejected_frame_len: c_ulong = 0;
    let mut rejected_json_ptr: *mut c_uchar = ptr::null_mut();
    let mut rejected_json_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_alias_instruction_round_trip_v1(
            wrong_wire_id.as_ptr(),
            c_ulong::try_from(wrong_wire_id.len()).expect("wire ID length"),
            framed.as_ptr(),
            c_ulong::try_from(framed.len()).expect("frame length"),
            &mut rejected_frame_ptr,
            &mut rejected_frame_len,
            &mut rejected_json_ptr,
            &mut rejected_json_len,
        )
    };
    assert_eq!(status, ERR_ALIAS_INSTRUCTION);
    assert!(rejected_frame_ptr.is_null());
    assert_eq!(rejected_frame_len, 0);
    assert!(rejected_json_ptr.is_null());
    assert_eq!(rejected_json_len, 0);
}

struct ResetConfig(AccelerationConfig);

impl Drop for ResetConfig {
    fn drop(&mut self) {
        ivm::set_acceleration_config(self.0);
    }
}

#[test]
fn privacy_compiled_profile_catalog_is_the_exact_closed_local_registry() {
    let catalog = privacy_compiled_profile_catalog().expect("compiled-profile catalog");
    catalog
        .validate()
        .expect("canonical compiled-profile catalog");
    assert_eq!(catalog.protocols.len(), PrivacyProtocolIdV1::COUNT);
    assert!(
        catalog
            .protocols
            .iter()
            .map(|row| row.protocol_id)
            .eq(PrivacyProtocolIdV1::ALL)
    );
}

fn take_privacy_compiled_profile_catalog_output(
    out_ptr: *mut c_uchar,
    out_len: c_ulong,
) -> PrivacyCompiledProfileCatalogV1 {
    assert!(!out_ptr.is_null());
    let bytes = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    iroha_privacy_free_buffer(out_ptr);
    norito::decode_from_bytes(&bytes).expect("decode canonical compiled-profile catalog")
}

#[test]
fn privacy_compiled_profile_catalog_ffi_round_trips_and_rejects_adversaries() {
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe { iroha_privacy_compiled_profile_catalog_v1(&mut out_ptr, &mut out_len) };
    assert_eq!(status, 0);
    assert_eq!(
        unsafe { iroha_privacy_validate_compiled_profile_catalog_v1(out_ptr, out_len) },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid.code()
    );
    assert_eq!(
        unsafe { iroha_privacy_validate_compiled_profile_catalog_v1(ptr::null(), out_len) },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::NullPointer.code()
    );
    assert_eq!(
        unsafe { iroha_privacy_validate_compiled_profile_catalog_v1(out_ptr, 0) },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Empty.code()
    );
    let archive = unsafe { slice::from_raw_parts(out_ptr, out_len as usize) };
    let mut one_byte_fake = norito::encode_canonical(&0_u8).expect("encode one-byte fake");
    one_byte_fake[6..22].copy_from_slice(&archive[6..22]);
    assert_ne!(
        unsafe {
            iroha_privacy_validate_compiled_profile_catalog_v1(
                one_byte_fake.as_ptr(),
                c_ulong::try_from(one_byte_fake.len()).expect("one-byte fake length"),
            )
        },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid.code()
    );
    for truncated in [
        &archive[..archive.len() - 1],
        &archive[1..],
        &archive[..archive.len() / 2],
    ] {
        assert_ne!(
            unsafe {
                iroha_privacy_validate_compiled_profile_catalog_v1(
                    truncated.as_ptr(),
                    c_ulong::try_from(truncated.len()).expect("truncated length"),
                )
            },
            PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid.code()
        );
    }
    let mut trailing = archive.to_vec();
    trailing.push(0);
    assert_ne!(
        unsafe {
            iroha_privacy_validate_compiled_profile_catalog_v1(
                trailing.as_ptr(),
                c_ulong::try_from(trailing.len()).expect("trailing length"),
            )
        },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid.code()
    );
    let catalog = take_privacy_compiled_profile_catalog_output(out_ptr, out_len);
    catalog.validate().expect("FFI compiled-profile catalog");
    assert_eq!(catalog.protocols.len(), PrivacyProtocolIdV1::COUNT);

    let mut substituted = catalog;
    let profile = substituted
        .protocols
        .iter_mut()
        .find_map(|row| match &mut row.compiled_profile {
            iroha_data_model::privacy::PrivacyCompiledProfileResultV1::Available(profile) => {
                Some(profile)
            }
            iroha_data_model::privacy::PrivacyCompiledProfileResultV1::Unavailable(_) => None,
        })
        .expect("at least one available profile");
    let mut digest = *profile.verifier_digest.as_bytes();
    digest[0] ^= 0x80;
    profile.verifier_digest = iroha_data_model::privacy::PrivacyVerifierDigestV1::new(digest);
    let substituted =
        norito::encode_canonical(&substituted).expect("canonical substituted catalog");
    assert_eq!(
        unsafe {
            iroha_privacy_validate_compiled_profile_catalog_v1(
                substituted.as_ptr(),
                c_ulong::try_from(substituted.len()).expect("substituted length"),
            )
        },
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1::InvalidCatalog.code()
    );
}

#[test]
fn privacy_exact12_fixture_ffi_returns_and_validates_complete_canonical_bytes() {
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe { iroha_privacy_exact12_fixture_bundle_v1(&mut out_ptr, &mut out_len) };
    assert_eq!(status, 0);
    assert!(!out_ptr.is_null());
    assert!(out_len > 0);
    assert_eq!(
        unsafe { iroha_privacy_validate_exact12_fixture_bundle_v1(out_ptr, out_len) },
        PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
    );
    assert_eq!(
        unsafe { iroha_privacy_validate_exact12_fixture_bundle_v1(ptr::null(), out_len) },
        PrivacyExact12FixtureBundleValidationStatusV1::NullPointer.code()
    );
    assert_eq!(
        unsafe { iroha_privacy_validate_exact12_fixture_bundle_v1(out_ptr, 0) },
        PrivacyExact12FixtureBundleValidationStatusV1::Empty.code()
    );

    let archive = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    assert_eq!(
        archive,
        privacy_exact12_fixture_bundle_bytes_v1().expect("compiled exact12 fixture")
    );
    let mut truncated = archive;
    truncated.pop();
    assert_ne!(
        unsafe {
            iroha_privacy_validate_exact12_fixture_bundle_v1(
                truncated.as_ptr(),
                c_ulong::try_from(truncated.len()).expect("truncated length"),
            )
        },
        PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
    );
    iroha_privacy_free_buffer(out_ptr);
}

#[test]
fn privacy_exact12_java_archive_is_bounded_deterministic_and_mutation_closed() {
    let archive =
        java_privacy_exact12_fixture_bundle_archive().expect("compiled Java fixture bundle");
    assert_eq!(
        archive,
        privacy_exact12_fixture_bundle_bytes_v1().expect("compiled exact12 fixture")
    );
    assert!(archive.len() <= PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1);
    assert_eq!(
        java_privacy_validate_exact12_fixture_bundle_bytes(Some(&archive)),
        PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
    );
    assert_eq!(
        java_privacy_validate_exact12_fixture_bundle_bytes(None),
        PrivacyExact12FixtureBundleValidationStatusV1::NullPointer.code()
    );
    assert_eq!(
        java_privacy_validate_exact12_fixture_bundle_bytes(Some(&[])),
        PrivacyExact12FixtureBundleValidationStatusV1::Empty.code()
    );
    let oversized = vec![0; PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1 + 1];
    assert_eq!(
        java_privacy_validate_exact12_fixture_bundle_bytes(Some(&oversized)),
        PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code()
    );

    for truncated in [
        &archive[..archive.len() - 1],
        &archive[1..],
        &archive[..archive.len() / 2],
    ] {
        assert_ne!(
            java_privacy_validate_exact12_fixture_bundle_bytes(Some(truncated)),
            PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
        );
    }

    let mut trailing = archive.clone();
    trailing.push(0);
    assert_ne!(
        java_privacy_validate_exact12_fixture_bundle_bytes(Some(&trailing)),
        PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
    );
    for index in [0, archive.len() / 2, archive.len() - 1] {
        let mut mutated = archive.clone();
        mutated[index] ^= 0x80;
        assert_ne!(
            java_privacy_validate_exact12_fixture_bundle_bytes(Some(&mutated)),
            PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
        );
    }

    let catalog_archive = norito::encode_canonical(
        &privacy_compiled_profile_catalog().expect("compiled-profile catalog"),
    )
    .expect("catalog archive");
    assert_ne!(
        java_privacy_validate_exact12_fixture_bundle_bytes(Some(&catalog_archive)),
        PrivacyExact12FixtureBundleValidationStatusV1::Valid.code()
    );
}

fn canonical_bytes(address: &AccountAddress) -> Vec<u8> {
    let hex = address.canonical_hex().expect("canonical hex");
    let body = hex.strip_prefix("0x").unwrap_or(hex.as_str());
    hex::decode(body).expect("canonical decode")
}

fn sign_and_verify_roundtrip(
    algorithm: Algorithm,
    private_key: &[u8],
    message: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let public_key = ffi_public_key_from_private(algorithm, private_key);

    let mut sig_ptr: *mut c_uchar = ptr::null_mut();
    let mut sig_len: c_ulong = 0;
    let rc_sig = unsafe {
        connect_norito_sign_detached(
            algorithm as u8,
            private_key.as_ptr(),
            private_key.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            &mut sig_ptr,
            &mut sig_len,
        )
    };
    assert_eq!(rc_sig, 0, "signing must succeed");
    let signature = unsafe { slice::from_raw_parts(sig_ptr, sig_len as usize).to_vec() };
    connect_norito_free(sig_ptr);

    assert_eq!(
        ffi_verify_detached(algorithm, &public_key, message, &signature),
        (0, 1),
        "signature must verify"
    );
    (signature, public_key)
}

fn ffi_public_key_from_private(algorithm: Algorithm, private_key: &[u8]) -> Vec<u8> {
    let mut pk_ptr: *mut c_uchar = ptr::null_mut();
    let mut pk_len: c_ulong = 0;
    let rc_pk = unsafe {
        connect_norito_public_key_from_private(
            algorithm as u8,
            private_key.as_ptr(),
            private_key.len() as c_ulong,
            &mut pk_ptr,
            &mut pk_len,
        )
    };
    assert_eq!(rc_pk, 0, "public key derivation must succeed");
    let public_key = unsafe { slice::from_raw_parts(pk_ptr, pk_len as usize).to_vec() };
    connect_norito_free(pk_ptr);
    public_key
}

fn ffi_verify_detached(
    algorithm: Algorithm,
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> (c_int, c_uchar) {
    let mut valid = 1;
    let status = unsafe {
        connect_norito_verify_detached(
            algorithm as u8,
            public_key.as_ptr(),
            public_key.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            signature.as_ptr(),
            signature.len() as c_ulong,
            &mut valid,
        )
    };
    (status, valid)
}

fn checked_identifier_receipt_ed25519_key_fixture() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked identifier receipt Ed25519 fixture keypair")
}

const SMALL_ORDER_ED25519_PUBLIC_KEY: [u8; 32] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

const NONCANONICAL_ED25519_PUBLIC_KEY: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

#[test]
fn identifier_receipt_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_identifier_receipt_ed25519_key_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("fixture identifier receipt public key has a valid algorithm");

    assert_eq!(algorithm, Algorithm::Ed25519);
}

fn sample_identifier_receipt_payload() -> IdentifierResolutionReceiptPayload {
    let signatory = checked_identifier_receipt_ed25519_key_fixture()
        .public_key()
        .clone();
    let opening_payload = iroha_data_model::ram_lfe::RamLfeOutputOpeningPayload {
        program_id: "identifier_lookup_retail"
            .parse()
            .expect("valid program id"),
        input_ciphertext_hash: Hash::new(b"input-ciphertext"),
        output_ciphertext_hash: Hash::new(b"output-ciphertext"),
        parameter_digest: Hash::new(b"parameters"),
        evaluation_key_digest: Hash::new(b"evaluation-keys"),
        opened_output_hash: Hash::new(b"opened-output"),
        opened_at_ms: 8,
        expires_at_ms: Some(107),
    };
    let opening_signer = checked_identifier_receipt_ed25519_key_fixture();
    IdentifierResolutionReceiptPayload {
        policy_id: "email#retail".parse().expect("valid policy id"),
        execution: iroha_data_model::ram_lfe::RamLfeExecutionReceiptPayload {
            program_id: "identifier_lookup_retail"
                .parse()
                .expect("valid program id"),
            program_digest: Hash::new(b"program"),
            backend: iroha_crypto::RamLfeBackend::BfvProgrammedSha3_256V1,
            verification_mode: iroha_crypto::RamLfeVerificationMode::Signed,
            input_ciphertext_hash: Hash::new(b"input-ciphertext"),
            output_ciphertext_hash: Hash::new(b"output-ciphertext"),
            parameter_digest: Hash::new(b"parameters"),
            evaluation_key_digest: Hash::new(b"evaluation-keys"),
            output_hash: Hash::new(b"output"),
            associated_data_hash: Hash::new(b"associated-data"),
            executed_at_ms: 7,
            expires_at_ms: Some(107),
        },
        opening: iroha_data_model::ram_lfe::RamLfeOutputOpening {
            signature: SignatureOf::try_new(opening_signer.private_key(), &opening_payload)
                .expect("fixture opening payload must sign")
                .into(),
            payload: opening_payload,
        },
        opaque_id: iroha_data_model::account::OpaqueAccountId::from_hash(Hash::new(b"opaque")),
        receipt_hash: Hash::new(b"receipt"),
        uaid: iroha_data_model::nexus::UniversalAccountId::from_hash(Hash::new(b"uaid")),
        account_id: AccountId::new(signatory),
    }
}

fn sample_identifier_receipt_attestation_signer() -> KeyPair {
    KeyPair::try_from_seed(vec![0x49; 32], Algorithm::Ed25519)
        .expect("derive canonical identifier receipt attestation signer")
}

fn sample_identifier_signature_hex(payload: &IdentifierResolutionReceiptPayload) -> String {
    let signer = sample_identifier_receipt_attestation_signer();
    let signature = SignatureOf::try_new(signer.private_key(), payload)
        .expect("sign canonical identifier receipt fixture payload");
    hex::encode(signature.payload())
}

fn hex_hash(hash: Hash) -> String {
    hex::encode(&hash.as_ref()[..])
}

fn sample_identifier_receipt_json(
    payload: &IdentifierResolutionReceiptPayload,
    attestation: JsonValue,
) -> JsonValue {
    json_object([
        (
            "payload",
            json_object([
                ("policy_id", JsonValue::from("email#retail")),
                (
                    "execution",
                    json_object([
                        ("program_id", JsonValue::from("identifier_lookup_retail")),
                        (
                            "program_digest",
                            JsonValue::from(hex_hash(payload.execution.program_digest)),
                        ),
                        ("backend", JsonValue::from("bfv-programmed-sha3-256-v1")),
                        ("verification_mode", JsonValue::from("signed")),
                        (
                            "input_ciphertext_hash",
                            JsonValue::from(hex_hash(payload.execution.input_ciphertext_hash)),
                        ),
                        (
                            "output_ciphertext_hash",
                            JsonValue::from(hex_hash(payload.execution.output_ciphertext_hash)),
                        ),
                        (
                            "parameter_digest",
                            JsonValue::from(hex_hash(payload.execution.parameter_digest)),
                        ),
                        (
                            "evaluation_key_digest",
                            JsonValue::from(hex_hash(payload.execution.evaluation_key_digest)),
                        ),
                        (
                            "output_hash",
                            JsonValue::from(hex_hash(payload.execution.output_hash)),
                        ),
                        (
                            "associated_data_hash",
                            JsonValue::from(hex_hash(payload.execution.associated_data_hash)),
                        ),
                        (
                            "executed_at_ms",
                            JsonValue::from(payload.execution.executed_at_ms),
                        ),
                        (
                            "expires_at_ms",
                            JsonValue::from(
                                payload.execution.expires_at_ms.expect("sample expiry"),
                            ),
                        ),
                    ]),
                ),
                (
                    "opening",
                    json_object([
                        (
                            "payload",
                            json_object([
                                (
                                    "program_id",
                                    JsonValue::from(payload.opening.payload.program_id.to_string()),
                                ),
                                (
                                    "input_ciphertext_hash",
                                    JsonValue::from(hex_hash(
                                        payload.opening.payload.input_ciphertext_hash,
                                    )),
                                ),
                                (
                                    "output_ciphertext_hash",
                                    JsonValue::from(hex_hash(
                                        payload.opening.payload.output_ciphertext_hash,
                                    )),
                                ),
                                (
                                    "parameter_digest",
                                    JsonValue::from(hex_hash(
                                        payload.opening.payload.parameter_digest,
                                    )),
                                ),
                                (
                                    "evaluation_key_digest",
                                    JsonValue::from(hex_hash(
                                        payload.opening.payload.evaluation_key_digest,
                                    )),
                                ),
                                (
                                    "opened_output_hash",
                                    JsonValue::from(hex_hash(
                                        payload.opening.payload.opened_output_hash,
                                    )),
                                ),
                                (
                                    "opened_at_ms",
                                    JsonValue::from(payload.opening.payload.opened_at_ms),
                                ),
                                (
                                    "expires_at_ms",
                                    JsonValue::from(
                                        payload
                                            .opening
                                            .payload
                                            .expires_at_ms
                                            .expect("sample opening expiry"),
                                    ),
                                ),
                            ]),
                        ),
                        (
                            "signature",
                            JsonValue::from(hex::encode(payload.opening.signature.payload())),
                        ),
                    ]),
                ),
                ("opaque_id", JsonValue::from(payload.opaque_id.to_string())),
                (
                    "receipt_hash",
                    JsonValue::from(hex_hash(payload.receipt_hash)),
                ),
                ("uaid", JsonValue::from(payload.uaid.to_string())),
                (
                    "account_id",
                    JsonValue::from(payload.account_id.to_string()),
                ),
            ]),
        ),
        ("attestation", attestation),
    ])
}

fn sample_identifier_signed_receipt_json(
    payload: &IdentifierResolutionReceiptPayload,
) -> JsonValue {
    sample_identifier_receipt_json(
        payload,
        json_object([
            ("kind", JsonValue::from("signed")),
            (
                "algorithm",
                JsonValue::from(Algorithm::Ed25519.as_static_str()),
            ),
            (
                "signature",
                JsonValue::from(sample_identifier_signature_hex(payload)),
            ),
        ]),
    )
}

fn set_json_string_at_path(value: &mut JsonValue, path: &[&str], replacement: String) {
    assert!(!path.is_empty(), "json path must not be empty");
    let mut cursor = value;
    for key in &path[..path.len() - 1] {
        cursor = cursor
            .as_object_mut()
            .expect("path segment must be object")
            .get_mut(*key)
            .expect("path segment must exist");
    }
    cursor
        .as_object_mut()
        .expect("path parent must be object")
        .insert(
            path[path.len() - 1].to_owned(),
            JsonValue::from(replacement),
        );
}

fn sample_rwa_id_literal() -> String {
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef$commodities.universal"
        .to_owned()
}

#[test]
fn parse_identifier_receipt_accepts_canonical_payload_attestation() {
    let payload = sample_identifier_receipt_payload();
    let receipt = parse_identifier_receipt_value(sample_identifier_signed_receipt_json(&payload))
        .expect("parse structured torii receipt");

    assert_eq!(receipt.payload, payload);
    let RamLfeReceiptAttestation::Signed(signature) = receipt.attestation else {
        panic!("receipt attestation must be signed");
    };
    assert_eq!(
        hex::encode(signature.payload()),
        sample_identifier_signature_hex(&payload)
    );
}

#[test]
fn parse_identifier_receipt_accepts_mldsa_signed_attestation() {
    let payload = sample_identifier_receipt_payload();
    let signer = KeyPair::try_from_seed(b"identifier-receipt-mldsa".to_vec(), Algorithm::MlDsa)
        .expect("derive ML-DSA identifier receipt attestation signer");
    let signature = SignatureOf::try_new(signer.private_key(), &payload)
        .expect("sign ML-DSA identifier receipt fixture payload");
    let signature_hex = hex::encode(signature.payload());
    let receipt = parse_identifier_receipt_value(sample_identifier_receipt_json(
        &payload,
        json_object([
            ("kind", JsonValue::from("signed")),
            (
                "algorithm",
                JsonValue::from(Algorithm::MlDsa.as_static_str()),
            ),
            ("signature", JsonValue::from(signature_hex.clone())),
        ]),
    ))
    .expect("parse ML-DSA signed structured torii receipt");

    assert_eq!(receipt.payload, payload);
    let RamLfeReceiptAttestation::Signed(signature) = &receipt.attestation else {
        panic!("receipt attestation must be signed");
    };
    assert_eq!(hex::encode(signature.payload()), signature_hex);
    receipt
        .verify(signer.public_key())
        .expect("ML-DSA identifier receipt signature should verify");
}

#[test]
fn parse_identifier_receipt_rejects_malformed_mldsa_signed_attestation_lengths() {
    let payload = sample_identifier_receipt_payload();
    let signer = KeyPair::try_from_seed(
        b"identifier-receipt-mldsa-length".to_vec(),
        Algorithm::MlDsa,
    )
    .expect("derive ML-DSA identifier receipt attestation signer");
    let signature = SignatureOf::try_new(signer.private_key(), &payload)
        .expect("sign ML-DSA identifier receipt fixture payload");
    for label in ["short", "overlong"] {
        let mut signature_bytes = signature.payload().to_vec();
        match label {
            "short" => {
                signature_bytes
                    .pop()
                    .expect("ML-DSA fixture signature is non-empty");
            }
            "overlong" => signature_bytes.push(0xA5),
            _ => unreachable!("covered labels"),
        }
        let receipt = sample_identifier_receipt_json(
            &payload,
            json_object([
                ("kind", JsonValue::from("signed")),
                (
                    "algorithm",
                    JsonValue::from(Algorithm::MlDsa.as_static_str()),
                ),
                ("signature", JsonValue::from(hex::encode(signature_bytes))),
            ]),
        );

        let err = parse_identifier_receipt_value(receipt)
            .expect_err("malformed ML-DSA identifier receipt signature length must reject");
        assert!(
            matches!(err, BridgeError::IdentifierReceipt),
            "{label} ML-DSA signature length produced unexpected parse error: {err:?}"
        );
    }
}

#[test]
fn parse_identifier_receipt_rejects_all_zero_signed_attestation() {
    let payload = sample_identifier_receipt_payload();
    let mut value = sample_identifier_signed_receipt_json(&payload);
    set_json_string_at_path(&mut value, &["attestation", "signature"], "00".repeat(64));

    let err = parse_identifier_receipt_value(value)
        .expect_err("all-zero identifier receipt signature must reject");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn parse_identifier_receipt_rejects_missing_signed_attestation_algorithm() {
    let payload = sample_identifier_receipt_payload();
    let mut value = sample_identifier_signed_receipt_json(&payload);
    value
        .as_object_mut()
        .expect("receipt object")
        .get_mut("attestation")
        .expect("attestation")
        .as_object_mut()
        .expect("attestation object")
        .remove("algorithm");

    let err = parse_identifier_receipt_value(value)
        .expect_err("signed identifier receipt attestation must declare its algorithm");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn parse_identifier_receipt_rejects_malformed_ed25519_signed_attestation_r() {
    let payload = sample_identifier_receipt_payload();

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let mut signature_bytes =
            hex::decode(sample_identifier_signature_hex(&payload)).expect("signature hex");
        signature_bytes[..replacement_r.len()].copy_from_slice(&replacement_r);
        let mut value = sample_identifier_signed_receipt_json(&payload);
        set_json_string_at_path(
            &mut value,
            &["attestation", "signature"],
            hex::encode(signature_bytes),
        );

        let err = parse_identifier_receipt_value(value)
            .expect_err("malformed Ed25519 identifier receipt signature R must reject");
        assert!(
            matches!(err, BridgeError::IdentifierReceipt),
            "{label} signature R produced unexpected parse error: {err:?}"
        );
    }
}

#[test]
fn parse_identifier_receipt_rejects_malformed_output_opening_signature_r() {
    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let mut payload = sample_identifier_receipt_payload();
        let mut signature = payload.opening.signature.payload().to_vec();
        signature[..replacement_r.len()].copy_from_slice(&replacement_r);
        payload.opening.signature = Signature::from_bytes(&signature);
        let err = parse_identifier_receipt_value(sample_identifier_signed_receipt_json(&payload))
            .expect_err("malformed output-opening signature R must reject while parsing");
        assert!(
            matches!(err, BridgeError::IdentifierReceipt),
            "{label} output-opening signature R produced unexpected parse error: {err:?}"
        );
    }
}

#[test]
fn parse_identifier_receipt_rejects_all_zero_output_opening_signature() {
    let mut payload = sample_identifier_receipt_payload();
    payload.opening.signature = Signature::from_bytes(&[0_u8; 64]);

    let err = parse_identifier_receipt_value(sample_identifier_signed_receipt_json(&payload))
        .expect_err("all-zero output-opening signature must reject while parsing");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn validate_identifier_claim_account_rejects_mismatched_receipt_account() {
    let payload = sample_identifier_receipt_payload();
    let receipt = parse_identifier_receipt_value(sample_identifier_signed_receipt_json(&payload))
        .expect("parse structured torii receipt");
    validate_identifier_claim_account(&payload.account_id, &receipt)
        .expect("matching claim account must pass");

    let other_account = AccountId::new(
        checked_identifier_receipt_ed25519_key_fixture()
            .public_key()
            .clone(),
    );
    let err = validate_identifier_claim_account(&other_account, &receipt)
        .expect_err("mismatched claim account must fail before transaction encoding");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn parse_identifier_receipt_rejects_padded_payload_fields() {
    let payload = sample_identifier_receipt_payload();
    let mut cases: Vec<(Vec<&str>, String)> = vec![
        (vec!["payload", "policy_id"], " email#retail".to_owned()),
        (
            vec!["payload", "execution", "program_id"],
            "identifier_lookup_retail ".to_owned(),
        ),
        (
            vec!["payload", "execution", "backend"],
            " bfv-programmed-sha3-256-v1".to_owned(),
        ),
        (
            vec!["payload", "execution", "verification_mode"],
            "signed ".to_owned(),
        ),
        (
            vec!["payload", "execution", "program_digest"],
            format!(" {}", hex_hash(payload.execution.program_digest)),
        ),
        (
            vec!["payload", "execution", "input_ciphertext_hash"],
            format!("{} ", hex_hash(payload.execution.input_ciphertext_hash)),
        ),
        (
            vec!["payload", "opening", "payload", "program_id"],
            " identifier_lookup_retail".to_owned(),
        ),
        (
            vec!["payload", "opening", "payload", "input_ciphertext_hash"],
            format!(
                "{} ",
                hex_hash(payload.opening.payload.input_ciphertext_hash)
            ),
        ),
        (
            vec!["payload", "opening", "signature"],
            format!(" {}", hex::encode(payload.opening.signature.payload())),
        ),
        (
            vec!["payload", "receipt_hash"],
            format!("{} ", hex_hash(payload.receipt_hash)),
        ),
        (
            vec!["payload", "opaque_id"],
            format!(" {}", payload.opaque_id),
        ),
        (vec!["payload", "uaid"], format!("{} ", payload.uaid)),
        (
            vec!["payload", "account_id"],
            format!(" {}", payload.account_id),
        ),
        (
            vec!["attestation", "signature"],
            format!("{} ", sample_identifier_signature_hex(&payload)),
        ),
        (
            vec!["attestation", "algorithm"],
            format!("{} ", Algorithm::Ed25519.as_static_str()),
        ),
        (vec!["attestation", "kind"], " signed".to_owned()),
    ];
    cases.push((
        vec!["payload", "execution", "associated_data_hash"],
        format!(" {}", hex_hash(payload.execution.associated_data_hash)),
    ));

    for (path, replacement) in cases {
        let mut value = sample_identifier_signed_receipt_json(&payload);
        set_json_string_at_path(&mut value, &path, replacement);
        let err = parse_identifier_receipt_value(value)
            .expect_err("padded identifier receipt field must fail");
        assert!(
            matches!(err, BridgeError::IdentifierReceipt),
            "unexpected error for {path:?}: {err:?}"
        );
    }

    for (kind, business_rule) in [(" email", "retail"), ("email", "retail ")] {
        let mut policy_object_value = sample_identifier_signed_receipt_json(&payload);
        policy_object_value
            .as_object_mut()
            .expect("receipt object")
            .get_mut("payload")
            .expect("payload")
            .as_object_mut()
            .expect("payload object")
            .insert(
                "policy_id".to_owned(),
                json_object([
                    ("kind", JsonValue::from(kind)),
                    ("business_rule", JsonValue::from(business_rule)),
                ]),
            );
        let err = parse_identifier_receipt_value(policy_object_value)
            .expect_err("padded policy-id object fields must fail");
        assert!(matches!(err, BridgeError::IdentifierReceipt));
    }
}

#[test]
fn parse_identifier_receipt_rejects_padded_proof_attestation_fields() {
    let payload = sample_identifier_receipt_payload();
    let canonical = sample_identifier_receipt_json(
        &payload,
        json_object([
            ("kind", JsonValue::from("proof")),
            ("proof_backend", JsonValue::from("halo2/ipa")),
            ("proof_b64", JsonValue::from("AQID")),
        ]),
    );
    parse_identifier_receipt_value(canonical)
        .expect("canonical proof attestation receipt must parse");

    for (path, replacement) in [
        (
            vec!["attestation", "proof_backend"],
            " halo2/ipa".to_owned(),
        ),
        (vec!["attestation", "proof_b64"], "AQID ".to_owned()),
        (vec!["attestation", "kind"], " proof".to_owned()),
    ] {
        let mut value = sample_identifier_receipt_json(
            &payload,
            json_object([
                ("kind", JsonValue::from("proof")),
                ("proof_backend", JsonValue::from("halo2/ipa")),
                ("proof_b64", JsonValue::from("AQID")),
            ]),
        );
        set_json_string_at_path(&mut value, &path, replacement);
        let err = parse_identifier_receipt_value(value)
            .expect_err("padded proof attestation field must fail");
        assert!(
            matches!(err, BridgeError::IdentifierReceipt),
            "unexpected error for {path:?}: {err:?}"
        );
    }
}

#[test]
fn parse_identifier_receipt_rejects_legacy_payload_hex() {
    let err = parse_identifier_receipt_value(json_object([
        (
            "signature",
            JsonValue::from(sample_identifier_signature_hex(
                &sample_identifier_receipt_payload(),
            )),
        ),
        ("signature_payload_hex", JsonValue::from("01020304A0")),
    ]))
    .expect_err("opaque payload hex is not canonical receipt input");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn parse_identifier_receipt_rejects_legacy_signature_payload() {
    let err = parse_identifier_receipt_value(json_object([
        (
            "signature",
            JsonValue::from(sample_identifier_signature_hex(
                &sample_identifier_receipt_payload(),
            )),
        ),
        (
            "signature_payload",
            json_object([("policy_id", JsonValue::from("email#retail"))]),
        ),
    ]))
    .expect_err("missing execution payload must fail closed");
    assert!(matches!(err, BridgeError::IdentifierReceipt));
}

#[test]
fn rwa_metadata_target_parses_kind_four() {
    let literal = sample_rwa_id_literal();
    let target = parse_metadata_target(4, literal.clone()).expect("parse rwa target");
    match target {
        MetadataTarget::Rwa(id) => assert_eq!(id.to_string(), literal),
        _ => panic!("expected rwa metadata target"),
    }
}

#[test]
fn rwa_metadata_target_builds_set_key_value_in_rwa_instruction_box() {
    let literal = sample_rwa_id_literal();
    let target = parse_metadata_target(4, literal.clone()).expect("parse rwa target");
    let key: Name = "serial".parse().expect("valid name");
    let instruction = build_set_metadata_instruction(target, key.clone(), Json::from("vault-01"));
    let rwa = instruction
        .as_any()
        .downcast_ref::<RwaInstructionBox>()
        .expect("rwa instruction box");
    match rwa {
        RwaInstructionBox::SetKeyValue(inner) => {
            assert_eq!(inner.object.to_string(), literal);
            assert_eq!(inner.key, key);
            assert_eq!(inner.value, Json::from("vault-01"));
        }
        other => panic!("expected SetKeyValue variant, got {other:?}"),
    }
}

#[test]
fn rwa_metadata_target_builds_remove_key_value_in_rwa_instruction_box() {
    let literal = sample_rwa_id_literal();
    let target = parse_metadata_target(4, literal.clone()).expect("parse rwa target");
    let key: Name = "serial".parse().expect("valid name");
    let instruction = build_remove_metadata_instruction(target, key.clone());
    let rwa = instruction
        .as_any()
        .downcast_ref::<RwaInstructionBox>()
        .expect("rwa instruction box");
    match rwa {
        RwaInstructionBox::RemoveKeyValue(inner) => {
            assert_eq!(inner.object.to_string(), literal);
            assert_eq!(inner.key, key);
        }
        other => panic!("expected RemoveKeyValue variant, got {other:?}"),
    }
}

#[test]
fn zk_ballot_public_inputs_canonicalizes_hex() {
    let mut map = JsonMap::new();
    let root_raw = format!("0x{}", "Aa".repeat(32));
    let nullifier_raw = format!("blake2b32:{}", "BB".repeat(32));
    map.insert("root_hint".to_owned(), JsonValue::from(root_raw));
    map.insert("nullifier".to_owned(), JsonValue::from(nullifier_raw));
    let mut value = JsonValue::Object(map);
    normalize_zk_ballot_public_inputs(&mut value).expect("normalize");
    let JsonValue::Object(map) = value else {
        panic!("normalized value must remain an object");
    };
    let root_expected = "aa".repeat(32);
    let nullifier_expected = "bb".repeat(32);
    assert_eq!(
        map.get("root_hint").and_then(JsonValue::as_str),
        Some(root_expected.as_str())
    );
    assert_eq!(
        map.get("nullifier").and_then(JsonValue::as_str),
        Some(nullifier_expected.as_str())
    );
}

#[test]
fn zk_ballot_public_inputs_rejects_noncanonical_owner() {
    let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain");
    let keypair = KeyPair::try_from_seed(vec![0xCC; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let account = AccountId::new(keypair.public_key().clone());
    let address_hex = account.to_canonical_hex().expect("canonical hex");
    let noncanonical = format!("{address_hex}@{domain}");
    let mut map = JsonMap::new();
    map.insert("owner".to_owned(), JsonValue::from(noncanonical));
    map.insert("amount".to_owned(), JsonValue::from("10"));
    map.insert("duration_blocks".to_owned(), JsonValue::from(64u64));
    let mut value = JsonValue::Object(map);
    assert!(normalize_zk_ballot_public_inputs(&mut value).is_err());
}

#[test]
fn zk_ballot_public_inputs_accepts_fractional_and_wide_quantity_hints() {
    let keypair = KeyPair::try_from_seed(vec![0xCD; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let owner = AccountId::new(keypair.public_key().clone()).to_string();
    let wide = "340282366920938463463374607431768211456.25";
    for amount in ["1.25", wide] {
        let mut map = JsonMap::new();
        map.insert("owner".to_owned(), JsonValue::from(owner.clone()));
        map.insert("amount".to_owned(), JsonValue::from(amount));
        map.insert("duration_blocks".to_owned(), JsonValue::from(64_u64));
        let mut value = JsonValue::Object(map);
        normalize_zk_ballot_public_inputs(&mut value)
            .expect("canonical Quantity lock hint must normalize");
        assert_eq!(
            value
                .as_object()
                .and_then(|map| map.get("amount"))
                .and_then(JsonValue::as_str),
            Some(amount)
        );
    }
}

#[test]
fn zk_ballot_public_inputs_rejects_invalid_quantity_hints() {
    let keypair = KeyPair::try_from_seed(vec![0xCE; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let owner = AccountId::new(keypair.public_key().clone()).to_string();
    let oversized = format!("1{}", "0".repeat(200));
    let invalid = [
        ("negative", JsonValue::from("-1")),
        ("leading zero", JsonValue::from("01")),
        ("trailing fractional zero", JsonValue::from("1.0")),
        ("explicit plus", JsonValue::from("+1")),
        ("leading whitespace", JsonValue::from(" 1")),
        ("trailing whitespace", JsonValue::from("1 ")),
        ("exponent", JsonValue::from("1e3")),
        ("overflow", JsonValue::from(oversized)),
        ("number", JsonValue::from(1_u64)),
        ("boolean", JsonValue::from(true)),
        ("array", JsonValue::Array(Vec::new())),
        ("object", JsonValue::Object(JsonMap::new())),
    ];
    for (case, amount) in invalid {
        let mut map = JsonMap::new();
        map.insert("owner".to_owned(), JsonValue::from(owner.clone()));
        map.insert("amount".to_owned(), amount);
        map.insert("duration_blocks".to_owned(), JsonValue::from(64_u64));
        let mut value = JsonValue::Object(map);
        assert!(
            normalize_zk_ballot_public_inputs(&mut value).is_err(),
            "{case} Quantity hint must be rejected"
        );
    }
}

#[test]
fn zk_ballot_public_inputs_rejects_partial_lock_hints() {
    let mut map = JsonMap::new();
    map.insert(
        "owner".to_owned(),
        JsonValue::from("sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"),
    );
    let mut value = JsonValue::Object(map);
    assert!(normalize_zk_ballot_public_inputs(&mut value).is_err());
}

#[test]
fn zk_ballot_public_inputs_rejects_non_object() {
    let mut value = JsonValue::Array(Vec::new());
    assert!(normalize_zk_ballot_public_inputs(&mut value).is_err());
}

#[test]
fn zk_ballot_public_inputs_rejects_deprecated_keys() {
    let mut map = JsonMap::new();
    map.insert("nullifier_hex".to_owned(), JsonValue::from("aa".repeat(32)));
    let mut value = JsonValue::Object(map);
    assert!(normalize_zk_ballot_public_inputs(&mut value).is_err());
}

#[test]
fn zk_ballot_public_inputs_rejects_invalid_hex() {
    let mut map = JsonMap::new();
    map.insert(
        "owner".to_owned(),
        JsonValue::from("sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"),
    );
    map.insert("amount".to_owned(), JsonValue::from("100"));
    map.insert("duration_blocks".to_owned(), JsonValue::from(64u64));
    map.insert("root_hint".to_owned(), JsonValue::from("not-hex"));
    let mut value = JsonValue::Object(map);
    assert!(normalize_zk_ballot_public_inputs(&mut value).is_err());
}

#[test]
fn ffi_sign_verify_ed25519() {
    let private = [0x11; 32];
    let message = b"ffi-ed25519-signing";
    let (signature, public) = sign_and_verify_roundtrip(Algorithm::Ed25519, &private, message);
    assert_eq!(public.len(), 32);
    assert_eq!(signature.len(), 64);
}

#[test]
fn ffi_verify_detached_rejects_all_zero_signature_material() {
    let private = [0x11; 32];
    let message = b"ffi-ed25519-signing";
    let public_key = ffi_public_key_from_private(Algorithm::Ed25519, &private);
    let (rc_verify, valid) =
        ffi_verify_detached(Algorithm::Ed25519, &public_key, message, &[0; 64]);
    assert_eq!(
        rc_verify, 0,
        "verification call must stay fallible only for API errors"
    );
    assert_eq!(valid, 0, "malformed signature material must not verify");
}

#[test]
fn ffi_verify_detached_rejects_malformed_ed25519_signature_r() {
    let private = vec![0x11; 32];
    let message = b"ffi-ed25519-malformed-r";
    let public_key = ffi_public_key_from_private(Algorithm::Ed25519, &private);
    let key_pair = KeyPair::try_from_seed(private, Algorithm::Ed25519).expect("fixture keypair");
    let valid_signature = Signature::try_new(key_pair.private_key(), message)
        .expect("fixture signature")
        .payload()
        .to_vec();

    for (label, replacement_r) in MALFORMED_ED25519_SIGNATURE_R_CASES {
        let mut signature = valid_signature.clone();
        signature[..replacement_r.len()].copy_from_slice(&replacement_r);
        let (rc_verify, valid) =
            ffi_verify_detached(Algorithm::Ed25519, &public_key, message, &signature);
        assert_eq!(
            rc_verify, 0,
            "verification call must stay fallible only for API errors"
        );
        assert_eq!(valid, 0, "{label} Ed25519 signature R must not verify");
    }
}

#[test]
fn ffi_verify_detached_rejects_weak_or_noncanonical_ed25519_public_key_material() {
    let message = b"ffi-ed25519-malformed-public-key";
    let signature = [0_u8; 64];

    for (label, public_key) in [
        ("all-zero", [0_u8; 32]),
        ("small-order", SMALL_ORDER_ED25519_PUBLIC_KEY),
        ("noncanonical", NONCANONICAL_ED25519_PUBLIC_KEY),
    ] {
        let (rc_verify, valid) =
            ffi_verify_detached(Algorithm::Ed25519, &public_key, message, &signature);

        assert_eq!(
            rc_verify, ERR_PRIVATE_KEY_PARSE,
            "{label} Ed25519 public key must be rejected before verification"
        );
        assert_eq!(valid, 0, "{label} Ed25519 public key must clear validity");
    }
}

#[test]
fn ffi_sign_verify_secp256k1() {
    let mut private = [0u8; 32];
    private[31] = 1;
    let message = b"ffi-secp256k1-signing";
    let (signature, public) = sign_and_verify_roundtrip(Algorithm::Secp256k1, &private, message);
    assert!(
        public.len() == 33 || public.len() == 65,
        "unexpected secp256k1 public key length {}",
        public.len()
    );
    assert_eq!(signature.len(), 64);
}

#[test]
fn ffi_sign_verify_mldsa() {
    let keypair = KeyPair::try_from_seed(b"ffi-mldsa-signing".to_vec(), Algorithm::MlDsa)
        .expect("fixture seed must derive a valid ML-DSA keypair");
    let (_public_key, private_key) = keypair.into_parts();
    let (_alg, private_bytes) = private_key.to_bytes();
    let message = b"ffi-mldsa-signing";
    let (signature, public) = sign_and_verify_roundtrip(Algorithm::MlDsa, &private_bytes, message);
    assert!(!public.is_empty(), "ML-DSA public key must not be empty");
    assert!(!signature.is_empty(), "ML-DSA signature must not be empty");
}

#[test]
fn ffi_verify_detached_rejects_malformed_mldsa_signature_lengths() {
    let keypair =
        KeyPair::try_from_seed(b"ffi-mldsa-malformed-signature".to_vec(), Algorithm::MlDsa)
            .expect("fixture seed must derive a valid ML-DSA keypair");
    let (_public_key, private_key) = keypair.into_parts();
    let (_alg, private_bytes) = private_key.to_bytes();
    let message = b"ffi-mldsa-malformed-signature";
    let (signature, public) = sign_and_verify_roundtrip(Algorithm::MlDsa, &private_bytes, message);
    let mut short = signature.clone();
    short.pop();
    let mut overlong = signature.clone();
    overlong.push(0x42);

    for (label, malformed) in [
        ("short", short),
        ("overlong", overlong),
        ("all-zero", vec![0_u8; signature.len()]),
    ] {
        let (rc_verify, valid) =
            ffi_verify_detached(Algorithm::MlDsa, &public, message, &malformed);

        assert_eq!(
            rc_verify, 0,
            "{label} malformed ML-DSA signature must not become an API error"
        );
        assert_eq!(
            valid, 0,
            "{label} malformed ML-DSA signature must not verify"
        );
    }
}

#[test]
fn java_detached_signing_helper_signs_and_verifies() {
    let private = [0x21; 32];
    let message = b"java-helper-detached-signing";
    let algorithm = Algorithm::Ed25519 as jni::sys::jint;

    let public = java_public_key_from_private_bytes(algorithm, &private)
        .expect("Java public-key helper derives key");
    let signature =
        java_sign_detached_bytes(algorithm, &private, message).expect("Java signing helper signs");

    assert_eq!(signature.len(), 64);
    assert!(
        java_verify_detached_bytes(algorithm, &public, message, &signature)
            .expect("Java verify helper runs"),
        "Java helper signature must verify"
    );
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
#[test]
fn java_integer_codes_rejects_u8_wrapping() {
    let algorithm = Algorithm::Ed25519 as jni::sys::jint;
    assert!(matches!(
        java_algorithm_from_code(algorithm),
        Ok(Algorithm::Ed25519)
    ));
    for invalid in [-1, algorithm + 256] {
        assert!(
            java_algorithm_from_code(invalid).is_err(),
            "algorithm code {invalid} must not alias through u8"
        );
    }

    assert!(matches!(
        java_zk_asset_mode_from_code(0),
        Ok(zk::ZkAssetMode::ZkNative)
    ));
    assert!(matches!(
        java_zk_asset_mode_from_code(1),
        Ok(zk::ZkAssetMode::Hybrid)
    ));
    for invalid in [-1, 256, 257] {
        assert!(
            java_zk_asset_mode_from_code(invalid).is_err(),
            "mode code {invalid} must not alias through u8"
        );
    }
}

#[test]
fn java_detached_verify_helper_rejects_malformed_mldsa_signature_lengths() {
    let keypair = KeyPair::try_from_seed(
        b"java-helper-mldsa-malformed-signature".to_vec(),
        Algorithm::MlDsa,
    )
    .expect("fixture seed must derive a valid ML-DSA keypair");
    let (_, public) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked ML-DSA public key");
    let (_alg, private) = keypair.private_key().to_bytes();
    let public = public.to_vec();
    let message = b"java-helper-mldsa-malformed-signature";
    let algorithm = Algorithm::MlDsa as jni::sys::jint;
    let signature =
        java_sign_detached_bytes(algorithm, &private, message).expect("Java helper signs");
    assert!(
        java_verify_detached_bytes(algorithm, &public, message, &signature)
            .expect("Java verify helper runs"),
        "valid ML-DSA signature must verify"
    );
    let mut short = signature.clone();
    short.pop();
    let mut overlong = signature.clone();
    overlong.push(0x42);

    for (label, malformed) in [
        ("short", short),
        ("overlong", overlong),
        ("all-zero", vec![0_u8; signature.len()]),
    ] {
        assert!(
            !java_verify_detached_bytes(algorithm, &public, message, &malformed)
                .expect("Java verify helper runs"),
            "{label} malformed ML-DSA signature must not verify"
        );
    }
}

#[test]
fn java_detached_verify_helper_rejects_all_zero_signature_material() {
    let private = [0x21; 32];
    let message = b"java-helper-detached-signing";
    let algorithm = Algorithm::Ed25519 as jni::sys::jint;
    let public = java_public_key_from_private_bytes(algorithm, &private)
        .expect("Java public-key helper derives key");
    let signature = [0_u8; 64];

    assert!(
        !java_verify_detached_bytes(algorithm, &public, message, &signature)
            .expect("Java verify helper runs"),
        "all-zero signature material must not verify"
    );
}

#[test]
fn java_detached_verify_helper_rejects_weak_or_noncanonical_ed25519_public_key_material() {
    let message = b"java-helper-detached-malformed-public-key";
    let algorithm = Algorithm::Ed25519 as jni::sys::jint;
    let signature = [0_u8; 64];

    for (label, public_key) in [
        ("all-zero", [0_u8; 32]),
        ("small-order", SMALL_ORDER_ED25519_PUBLIC_KEY),
        ("noncanonical", NONCANONICAL_ED25519_PUBLIC_KEY),
    ] {
        let err = java_verify_detached_bytes(algorithm, &public_key, message, &signature)
            .expect_err("weak Ed25519 public key material must fail parsing");
        assert!(
            err.contains("invalid public key bytes"),
            "{label} Ed25519 public key produced unexpected error: {err}"
        );
    }
}

#[test]
fn java_detached_verify_helper_rejects_malformed_ed25519_signature_r() {
    let private = vec![0x21; 32];
    let message = b"java-helper-detached-malformed-r";
    let algorithm = Algorithm::Ed25519 as jni::sys::jint;
    let public = java_public_key_from_private_bytes(algorithm, &private)
        .expect("Java public-key helper derives key");
    let key_pair = KeyPair::try_from_seed(private, Algorithm::Ed25519).expect("fixture keypair");
    let valid_signature = Signature::try_new(key_pair.private_key(), message)
        .expect("fixture signature")
        .payload()
        .to_vec();

    for (label, replacement_r) in MALFORMED_ED25519_SIGNATURE_R_CASES {
        let mut signature = valid_signature.clone();
        signature[..replacement_r.len()].copy_from_slice(&replacement_r);

        assert!(
            !java_verify_detached_bytes(algorithm, &public, message, &signature)
                .expect("Java verify helper runs"),
            "{label} Ed25519 signature R must not verify"
        );
    }
}

fn encode_control_approve_with_ed25519_signature(signature: &[u8]) -> (c_int, c_ulong) {
    let sid = [0x11_u8; 32];
    let wallet_pk = [0x22_u8; 32];
    let account = b"wallet-account";
    let algorithm = b"ed25519";
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_encode_control_approve_ext_with_alg(
            sid.as_ptr(),
            1,
            7,
            wallet_pk.as_ptr(),
            account.as_ptr().cast::<c_char>(),
            account.len() as c_ulong,
            ptr::null(),
            0,
            ptr::null(),
            0,
            algorithm.as_ptr().cast::<c_char>(),
            algorithm.len() as c_ulong,
            signature.as_ptr(),
            signature.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    if !out_ptr.is_null() {
        connect_norito_free(out_ptr);
    }
    (status, out_len)
}

fn encode_envelope_with_ed25519_signature(signature: &[u8]) -> (c_int, c_ulong) {
    let algorithm = b"ed25519";
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_encode_envelope_sign_result_ok_with_alg(
            9,
            algorithm.as_ptr().cast::<c_char>(),
            algorithm.len() as c_ulong,
            signature.as_ptr(),
            signature.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    if !out_ptr.is_null() {
        connect_norito_free(out_ptr);
    }
    (status, out_len)
}

#[test]
fn control_and_envelope_encoders_reject_malformed_ed25519_signatures() {
    for (label, call, expected_status) in [
        (
            "control approval",
            encode_control_approve_with_ed25519_signature as fn(&[u8]) -> (c_int, c_ulong),
            -4,
        ),
        (
            "envelope result",
            encode_envelope_with_ed25519_signature as fn(&[u8]) -> (c_int, c_ulong),
            -2,
        ),
    ] {
        let (status, output_len) = call(&[0; 64]);
        assert_eq!(status, expected_status, "{label} all-zero signature");
        assert_eq!(output_len, 0, "{label} all-zero signature output");
    }

    let key_pair =
        KeyPair::try_from_seed(vec![0x62; 32], Algorithm::Ed25519).expect("fixture keypair");
    let valid_signature = Signature::try_new(
        key_pair.private_key(),
        b"connect approve ext with alg malformed R",
    )
    .expect("fixture signature")
    .payload()
    .to_vec();

    for (label, replacement_r) in MALFORMED_ED25519_SIGNATURE_R_CASES {
        let mut signature = valid_signature.clone();
        signature[..replacement_r.len()].copy_from_slice(&replacement_r);
        for (boundary, call, expected_status) in [
            (
                "control approval",
                encode_control_approve_with_ed25519_signature as fn(&[u8]) -> (c_int, c_ulong),
                -4,
            ),
            (
                "envelope result",
                encode_envelope_with_ed25519_signature as fn(&[u8]) -> (c_int, c_ulong),
                -2,
            ),
        ] {
            let (status, output_len) = call(&signature);
            assert_eq!(status, expected_status, "{boundary}: {label}");
            assert_eq!(output_len, 0, "{boundary}: {label} output");
        }
    }
}

#[test]
fn connect_wallet_signature_algorithm_parser_rejects_confusables() {
    assert_eq!(
        parse_connect_wallet_signature_algorithm_label(" Ed25519 "),
        Ok(Algorithm::Ed25519),
    );

    for algorithm in [
        "secp256k1",
        "ed\t25519",
        "ed\u{200B}25519",
        "\u{0435}d25519",
        "ed\u{FF0D}25519",
        "",
    ] {
        assert!(
            parse_connect_wallet_signature_algorithm_label(algorithm).is_err(),
            "{algorithm:?} must be rejected",
        );
    }
}

#[test]
fn sm2_keypair_from_seed_private_output_derives_public_key() {
    let distid = "connect-sm2-keypair-from-seed";
    let distid_c = CString::new(distid).expect("distid c string");
    let seed = b"connect-sm2-keypair-from-seed";
    let mut private = [0_u8; 32];
    let mut public = [0_u8; 65];

    let rc = unsafe {
        connect_norito_sm2_keypair_from_seed(
            distid_c.as_ptr(),
            distid_c.as_bytes().len() as c_ulong,
            seed.as_ptr(),
            seed.len() as c_ulong,
            private.as_mut_ptr(),
            private.len() as c_ulong,
            public.as_mut_ptr(),
            public.len() as c_ulong,
        )
    };

    assert_eq!(rc, 0, "SM2 keypair derivation must succeed");
    assert!(private.iter().any(|&byte| byte != 0));
    assert!(public.iter().any(|&byte| byte != 0));

    let parsed_private =
        Sm2PrivateKey::from_bytes(distid, &private).expect("parse returned private key");
    let derived_public = parsed_private.public_key().to_sec1_bytes(false);
    assert_eq!(derived_public.as_slice(), public.as_slice());
}

#[test]
fn sm2_public_key_prefixed_ffi_uses_checked_formatter() {
    let distid = "connect-sm2-prefixed";
    let private =
        Sm2PrivateKey::from_seed(distid, b"connect-sm2-prefixed-seed").expect("derive SM2 key");
    let public = private.public_key();
    let public_bytes = public.to_sec1_bytes(false);
    let distid_c = CString::new(distid).expect("distid c string");

    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let rc = unsafe {
        connect_norito_sm2_public_key_prefixed(
            distid_c.as_ptr(),
            distid_c.as_bytes().len() as c_ulong,
            public_bytes.as_ptr(),
            public_bytes.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(rc, 0, "SM2 prefixed formatting must succeed");

    let formatted = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    connect_norito_free(out_ptr);
    let formatted = String::from_utf8(formatted).expect("prefixed UTF-8");
    assert_eq!(
        formatted,
        public
            .try_to_prefixed_string()
            .expect("checked SM2 prefixed formatter")
    );
}

#[test]
fn sm2_public_key_prefixed_ffi_rejects_zero_coordinate_material() {
    let distid = "connect-sm2-zero-coordinate-prefixed";
    let distid_c = CString::new(distid).expect("distid c string");
    let mut public_bytes = [0u8; 65];
    public_bytes[0] = 0x04;
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;

    let rc = unsafe {
        connect_norito_sm2_public_key_prefixed(
            distid_c.as_ptr(),
            distid_c.as_bytes().len() as c_ulong,
            public_bytes.as_ptr(),
            public_bytes.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };

    assert_eq!(rc, ERR_SM2_PARSE);
    assert!(out_ptr.is_null());
    assert_eq!(out_len, 0);
}

fn sm2_verify_status(
    distid: &CString,
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> c_int {
    unsafe {
        connect_norito_sm2_verify(
            distid.as_ptr(),
            distid.as_bytes().len() as c_ulong,
            public_key.as_ptr(),
            public_key.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            signature.as_ptr(),
            signature.len() as c_ulong,
        )
    }
}

#[test]
fn sm2_sign_ffi_uses_checked_signing_and_verifies() {
    let distid = "connect-sm2-checked-signing";
    let distid_c = CString::new(distid).expect("distid c string");
    let private = Sm2PrivateKey::from_seed(distid, b"connect-sm2-checked-signing-seed")
        .expect("derive SM2 key");
    let private_bytes = private.secret_bytes();
    let public_bytes = private.public_key().to_sec1_bytes(false);
    let message = b"connect-sm2-checked-signing";

    let mut signature = [0_u8; Sm2Signature::LENGTH];
    let rc_sign = unsafe {
        connect_norito_sm2_sign(
            distid_c.as_ptr(),
            distid_c.as_bytes().len() as c_ulong,
            private_bytes.as_ptr(),
            private_bytes.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            signature.as_mut_ptr(),
            signature.len() as c_ulong,
        )
    };
    assert_eq!(rc_sign, 0, "SM2 checked signing must succeed");

    let rc_verify = sm2_verify_status(&distid_c, &public_bytes, message, &signature);
    assert_eq!(rc_verify, 1, "SM2 checked signature must verify");

    let mut tampered = signature;
    tampered[0] ^= 0xFF;
    let rc_bad = sm2_verify_status(&distid_c, &public_bytes, message, &tampered);
    assert_eq!(rc_bad, 0, "tampered SM2 signature must fail cleanly");
}

#[test]
fn sm2_verify_ffi_rejects_zero_coordinate_public_key_material() {
    let distid = "connect-sm2-zero-coordinate-verify";
    let distid_c = CString::new(distid).expect("distid c string");
    let private = Sm2PrivateKey::from_seed(distid, b"connect-sm2-zero-coordinate-verify-seed")
        .expect("derive SM2 key");
    let message = b"connect-sm2-zero-coordinate-verify";
    let signature = private
        .try_sign(message)
        .expect("fixture SM2 signature")
        .to_bytes();
    let mut public_bytes = [0u8; 65];
    public_bytes[0] = 0x04;

    let rc = sm2_verify_status(&distid_c, &public_bytes, message, &signature);

    assert_eq!(rc, ERR_SM2_PARSE);
}

#[test]
fn sm2_verify_ffi_rejects_zero_scalar_signature_material() {
    let distid = "connect-sm2-zero-scalar-signature";
    let distid_c = CString::new(distid).expect("distid c string");
    let private =
        Sm2PrivateKey::from_seed(distid, b"connect-sm2-zero-scalar-seed").expect("derive SM2 key");
    let public_bytes = private.public_key().to_sec1_bytes(false);
    let message = b"connect-sm2-zero-scalar-signature";

    let mut zero_r = [0u8; Sm2Signature::LENGTH];
    zero_r[Sm2Signature::LENGTH - 1] = 1;
    let mut zero_s = [0u8; Sm2Signature::LENGTH];
    zero_s[31] = 1;

    for (label, signature) in [
        ("all-zero", [0u8; Sm2Signature::LENGTH]),
        ("zero-r", zero_r),
        ("zero-s", zero_s),
    ] {
        let rc = sm2_verify_status(&distid_c, &public_bytes, message, &signature);

        assert_eq!(rc, ERR_SM2_PARSE, "{label} signature must fail parsing");
    }
}

#[test]
fn secp256k1_helpers_expose_sign_and_verify() {
    let private = hex::decode("e4f21b38e005d4f895a29e84948d7cc83eac79041aeb644ee4fab8d9da42f713")
        .expect("hex decode");
    let message = b"bridge-secp256k1-roundtrip";

    let mut public_out = [0u8; SECP256K1_PUBLIC_LEN];
    let rc_public = unsafe {
        connect_norito_secp256k1_public_key(
            private.as_ptr(),
            private.len() as c_ulong,
            public_out.as_mut_ptr(),
            public_out.len() as c_ulong,
        )
    };
    assert_eq!(rc_public, 0);

    let mut signature_out = [0u8; SECP256K1_SIGNATURE_LEN];
    let rc_sign = unsafe {
        connect_norito_secp256k1_sign(
            private.as_ptr(),
            private.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            signature_out.as_mut_ptr(),
            signature_out.len() as c_ulong,
        )
    };
    assert_eq!(rc_sign, 0);

    let rc_verify = unsafe {
        connect_norito_secp256k1_verify(
            public_out.as_ptr(),
            public_out.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            signature_out.as_ptr(),
            signature_out.len() as c_ulong,
        )
    };
    assert_eq!(rc_verify, 1);

    let mut tampered = signature_out;
    tampered[0] ^= 0xFF;
    let rc_bad = unsafe {
        connect_norito_secp256k1_verify(
            public_out.as_ptr(),
            public_out.len() as c_ulong,
            message.as_ptr(),
            message.len() as c_ulong,
            tampered.as_ptr(),
            tampered.len() as c_ulong,
        )
    };
    assert_eq!(rc_bad, 0);
}

#[test]
fn connect_encrypt_envelope_accepts_framed() {
    let key = [0x11_u8; 32];
    let session_id = [0x22_u8; 32];
    let env = proto::EnvelopeV1 {
        seq: 7,
        payload: proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Close {
            who: proto::Role::App,
            code: 1,
            reason: String::from("bye"),
            retryable: false,
        }),
    };
    let env_bytes = encode_envelope_framed(&env).expect("encode envelope");
    let decoded_env = decode_envelope(&env_bytes).expect("decode envelope");
    assert_eq!(decoded_env.seq, env.seq);
    assert_eq!(decoded_env.payload, env.payload);
    let direct_frame = connect_sdk::seal_envelope(
        &key,
        &session_id,
        proto::Dir::AppToWallet,
        env.seq,
        env.payload.clone(),
    );
    let direct_frame_bytes = encode_connect_frame(&direct_frame).expect("encode sealed frame");
    let decoded_direct_frame =
        decode_connect_frame(&direct_frame_bytes).expect("decode sealed frame");
    assert_eq!(decoded_direct_frame, direct_frame);
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_connect_encrypt_envelope(
            key.as_ptr(),
            session_id.as_ptr(),
            0,
            env_bytes.as_ptr(),
            env_bytes.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, 0);
    assert!(!out_ptr.is_null());
    let frame_bytes = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    connect_norito_free(out_ptr);

    let mut dec_ptr: *mut c_uchar = ptr::null_mut();
    let mut dec_len: c_ulong = 0;
    let status_dec = unsafe {
        connect_norito_connect_decrypt_ciphertext(
            key.as_ptr(),
            frame_bytes.as_ptr(),
            frame_bytes.len() as c_ulong,
            &mut dec_ptr,
            &mut dec_len,
        )
    };
    assert_eq!(status_dec, 0);
    assert!(!dec_ptr.is_null());
    let decrypted = unsafe { slice::from_raw_parts(dec_ptr, dec_len as usize).to_vec() };
    connect_norito_free(dec_ptr);

    let decoded = decode_envelope(&decrypted).expect("decode envelope");
    assert_eq!(decoded.seq, env.seq);
    assert_eq!(decoded.payload, env.payload);
}

#[test]
fn canonical_archive_decode_ignores_connect_layout_context_and_rejects_alternate_layout() {
    let envelope = proto::EnvelopeV1 {
        seq: 9,
        payload: proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Close {
            who: proto::Role::Wallet,
            code: 1000,
            reason: String::from("canonical-state-regression"),
            retryable: false,
        }),
    };
    let canonical = norito::encode_canonical(&envelope).expect("encode canonical archive fixture");
    let alternate = {
        let packed_flags =
            norito::core::header_flags::PACKED_STRUCT | norito::core::header_flags::COMPACT_LEN;
        let _layout = norito::core::DecodeFlagsGuard::enter_with_hint(packed_flags, packed_flags);
        norito::to_bytes(&envelope).expect("encode alternate-layout archive")
    };
    assert_ne!(
        alternate[norito::core::Header::SIZE - 1],
        proto::CONNECT_LAYOUT_FLAGS,
        "regression archive must exercise a layout distinct from Connect"
    );
    assert_ne!(alternate, canonical);

    let _connect_layout = norito::core::DecodeFlagsGuard::enter_with_hint(
        proto::CONNECT_LAYOUT_FLAGS,
        proto::CONNECT_LAYOUT_FLAGS,
    );
    let ambient_before = norito::core::effective_decode_flags();
    let decoded: proto::EnvelopeV1 = decode_canonical_kagemusha_archive(&canonical)
        .expect("canonical archive must ignore ambient Connect layout state");
    assert_eq!(decoded, envelope);
    assert!(
        decode_canonical_kagemusha_archive::<proto::EnvelopeV1>(&alternate).is_err(),
        "alternate layouts are structurally decodable but are not canonical wire"
    );
    assert_eq!(
        norito::core::effective_decode_flags(),
        ambient_before,
        "canonical validation must restore the caller's Norito layout state"
    );
}

#[test]
fn canonical_archive_decode_rejects_forged_counts_and_compressed_expansion_headers() {
    const FORGED_LENGTH: u64 = 1 << 40;
    let forged_count = norito::core::frame_bare_with_header_flags::<Vec<u64>>(
        &FORGED_LENGTH.to_le_bytes(),
        norito::core::default_encode_flags(),
    )
    .expect("frame forged vector count");
    assert!(
        decode_canonical_kagemusha_archive::<Vec<u64>>(&forged_count).is_err(),
        "forged collection counts must fail inside the archive-derived budget"
    );

    let mut compressed_expansion =
        norito::encode_canonical(&vec![0xA5_u8; 64]).expect("encode header fixture");
    const COMPRESSION_OFFSET: usize = 4 + 1 + 1 + 16;
    const UNCOMPRESSED_LENGTH_OFFSET: usize = COMPRESSION_OFFSET + 1;
    compressed_expansion[COMPRESSION_OFFSET] = norito::Compression::Zstd as u8;
    compressed_expansion
        [UNCOMPRESSED_LENGTH_OFFSET..UNCOMPRESSED_LENGTH_OFFSET + std::mem::size_of::<u64>()]
        .copy_from_slice(
            &u64::try_from(KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES)
                .expect("native archive ceiling fits u64")
                .to_le_bytes(),
        );
    assert!(
        decode_canonical_kagemusha_archive::<Vec<u8>>(&compressed_expansion).is_err(),
        "compression must be rejected from the fixed header before expansion allocation"
    );
}

#[test]
fn canonical_archive_decode_cleans_a_value_on_post_decode_mismatch() {
    let canonical = norito::encode_canonical(&0xA5_u8).expect("encode canonical byte");
    let mut noncanonical_payload = canonical[norito::core::Header::SIZE..].to_vec();
    noncanonical_payload.push(0);
    let noncanonical = norito::core::frame_bare_with_header_flags::<u8>(
        &noncanonical_payload,
        norito::core::default_encode_flags(),
    )
    .expect("frame structurally decodable noncanonical byte");
    assert_eq!(
        norito::decode_from_bytes::<u8>(&noncanonical)
            .expect("noncanonical fixture remains structurally decodable"),
        0xA5
    );

    let mut cleaned = false;
    assert!(
        decode_canonical_kagemusha_archive_with_cleanup::<u8, _>(&noncanonical, |value| {
            *value = 0;
            cleaned = true;
        },)
        .is_err()
    );
    assert!(
        cleaned,
        "post-decode canonicality failure must invoke sensitive cleanup"
    );
}

#[test]
fn canonical_archive_decode_limits_cover_the_exact_native_ceiling() {
    assert!(!kagemusha_archive_out_of_bounds(
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES
    ));
    assert!(kagemusha_archive_out_of_bounds(
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES + 1
    ));

    let limits = kagemusha_canonical_decode_limits(KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES);
    assert_eq!(
        limits.max_sequence_elements(),
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES
    );
    assert_eq!(limits.max_field_bytes(), KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES);
    assert_eq!(
        limits.max_total_elements(),
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES * 2
    );
    assert_eq!(
        limits.max_total_allocated_bytes(),
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES * KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER
            + KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE
    );
    assert_eq!(
        limits.max_nesting_depth(),
        KAGEMUSHA_CANONICAL_MAX_NESTING_DEPTH
    );

    let topup_limits = kagemusha_canonical_decode_limits_with_profile(
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES,
        0,
        iroha_data_model::offline::KAGEMUSHA_TOPUP_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4,
    );
    assert_eq!(
            topup_limits.max_total_allocated_bytes(),
            KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES * KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER
                + iroha_data_model::offline::KAGEMUSHA_TOPUP_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4
        );
    let recursive_limits = kagemusha_canonical_decode_limits_with_profile(
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES,
        iroha_data_model::offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4,
        iroha_data_model::offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4,
    );
    assert_eq!(
            recursive_limits.max_total_allocated_bytes(),
            KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES
                * (KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER
                    + iroha_data_model::offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4)
                + iroha_data_model::offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4
        );
    let build_result_limits = kagemusha_canonical_decode_limits_with_profile(
            KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES,
            iroha_data_model::offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4,
            iroha_data_model::offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4,
        );
    assert_eq!(
            build_result_limits.max_total_allocated_bytes(),
            KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES
                * (KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER
                    + iroha_data_model::offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4)
                + iroha_data_model::offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4
        );
    assert_eq!(
            <iroha_data_model::offline::KagemushaRecursiveSpendRedeemBuildResultV4 as KagemushaCanonicalDecodeSchema>::EXTRA_ENCODED_ALLOCATION_MULTIPLIER,
            iroha_data_model::offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4
        );
    let structural_limits = kagemusha_canonical_decode_limits_with_profile(
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES,
        KAGEMUSHA_CANONICAL_STRUCTURAL_EXTRA_ALLOCATION_MULTIPLIER,
        KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE,
    );
    assert_eq!(
        structural_limits.max_total_allocated_bytes(),
        KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES * 32 + KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE
    );
    assert_eq!(
            <iroha_torii_shared::offline_api::OfflineRecipientRegistrationLineage as KagemushaCanonicalDecodeSchema>::EXTRA_ENCODED_ALLOCATION_MULTIPLIER,
            KAGEMUSHA_CANONICAL_STRUCTURAL_EXTRA_ALLOCATION_MULTIPLIER
        );
    assert_eq!(
            <iroha_torii_shared::offline_api::OfflineOperationStatus as KagemushaCanonicalDecodeSchema>::EXTRA_ENCODED_ALLOCATION_MULTIPLIER,
            KAGEMUSHA_CANONICAL_STRUCTURAL_EXTRA_ALLOCATION_MULTIPLIER
        );
}

#[test]
fn connect_frame_roundtrip_uses_canonical_layout() {
    let frame = proto::ConnectFrameV1 {
        sid: [0xAB; 32],
        dir: proto::Dir::AppToWallet,
        seq: 5,
        kind: proto::FrameKind::Control(proto::ConnectControlV1::Ping { nonce: 55 }),
    };
    let encoded = encode_connect_frame(&frame).expect("encode frame");
    let decoded = decode_connect_frame(&encoded).expect("decode frame");
    assert_eq!(decoded, frame);
}

#[test]
fn account_address_parse_render_via_ffi() {
    let key_pair = KeyPair::try_from_seed(vec![0x11; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let account_id = AccountId::new(key_pair.public_key().clone());
    let address = AccountAddress::from_account_id(&account_id).expect("address");
    let canonical = canonical_bytes(&address);
    let i105 = address.to_i105_for_discriminant(42).expect("i105 encoding");

    let literal = CString::new(i105.clone()).expect("cstring");
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let mut prefix: u16 = 0;
    let mut err_ptr: *mut c_uchar = ptr::null_mut();
    let mut err_len: c_ulong = 0;

    let rc = unsafe {
        connect_norito_account_address_parse(
            literal.as_ptr(),
            literal.as_bytes().len() as c_ulong,
            42,
            1,
            &mut out_ptr,
            &mut out_len,
            &mut prefix,
            &mut err_ptr,
            &mut err_len,
        )
    };
    assert_eq!(rc, 0);
    assert!(err_ptr.is_null());
    assert_eq!(prefix, 42);
    let parsed_bytes = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    assert_eq!(parsed_bytes, canonical);
    connect_norito_free(out_ptr);

    let mut hex_ptr: *mut c_uchar = ptr::null_mut();
    let mut hex_len: c_ulong = 0;
    let mut i105_ptr: *mut c_uchar = ptr::null_mut();
    let mut i105_len: c_ulong = 0;
    let mut render_err_ptr: *mut c_uchar = ptr::null_mut();
    let mut render_err_len: c_ulong = 0;

    let rc_render = unsafe {
        connect_norito_account_address_render(
            canonical.as_ptr(),
            canonical.len() as c_ulong,
            42,
            &mut hex_ptr,
            &mut hex_len,
            &mut i105_ptr,
            &mut i105_len,
            &mut render_err_ptr,
            &mut render_err_len,
        )
    };
    assert_eq!(rc_render, 0);
    assert!(render_err_ptr.is_null());
    let i105_rendered = unsafe { slice::from_raw_parts(i105_ptr, i105_len as usize) };
    assert_eq!(std::str::from_utf8(i105_rendered).unwrap(), i105);

    connect_norito_free(hex_ptr);
    connect_norito_free(i105_ptr);

    let canonical_literal =
        CString::new(address.canonical_hex().expect("canonical hex")).expect("cstring");
    let mut canonical_err_ptr: *mut c_uchar = ptr::null_mut();
    let mut canonical_err_len: c_ulong = 0;
    let mut canonical_out_ptr: *mut c_uchar = ptr::null_mut();
    let mut canonical_out_len: c_ulong = 0;
    let canonical_rc = unsafe {
        connect_norito_account_address_parse(
            canonical_literal.as_ptr(),
            canonical_literal.as_bytes().len() as c_ulong,
            0,
            0,
            &mut canonical_out_ptr,
            &mut canonical_out_len,
            &mut prefix,
            &mut canonical_err_ptr,
            &mut canonical_err_len,
        )
    };
    assert_eq!(
        canonical_rc, ERR_ACCOUNT_ADDRESS,
        "canonical hex must be rejected"
    );
    assert!(canonical_out_ptr.is_null());
    let canonical_err_value: JsonValue = unsafe {
        let bytes = slice::from_raw_parts(canonical_err_ptr, canonical_err_len as usize);
        norito::json::from_slice(bytes).expect("json")
    };
    assert_eq!(
        canonical_err_value.get("code").and_then(JsonValue::as_str),
        Some("ERR_UNSUPPORTED_ADDRESS_FORMAT")
    );
    connect_norito_free(canonical_err_ptr);

    let mut invalid_chars = i105.chars().collect::<Vec<_>>();
    let last = invalid_chars.len().saturating_sub(1);
    invalid_chars[last] = '0';
    let invalid_i105 = invalid_chars.into_iter().collect::<String>();
    let invalid_literal = CString::new(invalid_i105).expect("cstring");
    let mut invalid_err_ptr: *mut c_uchar = ptr::null_mut();
    let mut invalid_err_len: c_ulong = 0;
    let mut invalid_out_ptr: *mut c_uchar = ptr::null_mut();
    let mut invalid_out_len: c_ulong = 0;
    let invalid_rc = unsafe {
        connect_norito_account_address_parse(
            invalid_literal.as_ptr(),
            invalid_literal.as_bytes().len() as c_ulong,
            42,
            1,
            &mut invalid_out_ptr,
            &mut invalid_out_len,
            &mut prefix,
            &mut invalid_err_ptr,
            &mut invalid_err_len,
        )
    };
    assert_eq!(invalid_rc, ERR_ACCOUNT_ADDRESS);
    assert!(invalid_out_ptr.is_null());
    let invalid_err_value: JsonValue = unsafe {
        let bytes = slice::from_raw_parts(invalid_err_ptr, invalid_err_len as usize);
        norito::json::from_slice(bytes).expect("json")
    };
    assert_eq!(
        invalid_err_value.get("code").and_then(JsonValue::as_str),
        Some("ERR_INVALID_I105_CHAR")
    );
    assert_eq!(
        invalid_err_value
            .get("fields")
            .and_then(JsonValue::as_object)
            .and_then(|fields| fields.get("char"))
            .and_then(JsonValue::as_str),
        Some("0")
    );
    connect_norito_free(invalid_err_ptr);

    let invalid = CString::new("").expect("empty literal");
    let mut err_out_ptr: *mut c_uchar = ptr::null_mut();
    let mut err_out_len: c_ulong = 0;
    out_ptr = ptr::null_mut();
    out_len = 0;
    let rc_err = unsafe {
        connect_norito_account_address_parse(
            invalid.as_ptr(),
            invalid.as_bytes().len() as c_ulong,
            0,
            0,
            &mut out_ptr,
            &mut out_len,
            &mut prefix,
            &mut err_out_ptr,
            &mut err_out_len,
        )
    };
    assert_eq!(rc_err, ERR_ACCOUNT_ADDRESS);
    assert!(out_ptr.is_null());
    let err_value: JsonValue = unsafe {
        let bytes = slice::from_raw_parts(err_out_ptr, err_out_len as usize);
        norito::json::from_slice(bytes).expect("json")
    };
    assert_eq!(
        err_value.get("code").and_then(JsonValue::as_str),
        Some("ERR_INVALID_LENGTH")
    );
    connect_norito_free(err_out_ptr);
}

#[test]
fn acceleration_config_roundtrip() {
    let previous = ivm::acceleration_config();
    let _reset = ResetConfig(previous);

    let new_cfg = connect_norito_acceleration_config {
        enable_simd: 1,
        enable_metal: 1,
        enable_cuda: 0,
        max_gpus: 2,
        max_gpus_present: 1,
        merkle_min_leaves_gpu: 128,
        merkle_min_leaves_gpu_present: 1,
        merkle_min_leaves_metal: 64,
        merkle_min_leaves_metal_present: 1,
        merkle_min_leaves_cuda: 0,
        merkle_min_leaves_cuda_present: 0,
        prefer_cpu_sha2_max_leaves_aarch64: 0,
        prefer_cpu_sha2_max_leaves_aarch64_present: 0,
        prefer_cpu_sha2_max_leaves_x86: 256,
        prefer_cpu_sha2_max_leaves_x86_present: 1,
    };

    unsafe {
        connect_norito_set_acceleration_config(&new_cfg);
    }

    let mut out_cfg = MaybeUninit::<connect_norito_acceleration_config>::uninit();
    let rc = unsafe { connect_norito_get_acceleration_config(out_cfg.as_mut_ptr()) };
    assert_eq!(rc, 0);
    let out_cfg = unsafe { out_cfg.assume_init() };

    assert_eq!(out_cfg, new_cfg);

    let rc_err = unsafe { connect_norito_get_acceleration_config(std::ptr::null_mut()) };
    assert_eq!(rc_err, -1);
}

#[test]
fn blake3_hash_via_ffi() {
    let payload = b"da-ingest";
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_blake3_hash(
            payload.as_ptr(),
            payload.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, 0, "expected success hashing payload");
    assert_eq!(out_len as usize, blake3_hash(payload).as_bytes().len());
    let digest = unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() };
    assert_eq!(digest, blake3_hash(payload).as_bytes());
    unsafe {
        if !out_ptr.is_null() {
            free(out_ptr as *mut c_void);
        }
    }
}
