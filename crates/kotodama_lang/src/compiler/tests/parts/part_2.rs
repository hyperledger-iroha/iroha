#[test]
fn native_asset_operation_builtins_emit_syscalls_and_exact_access() {
    let from = sample_account_id();
    let to = sample_account_id_alt();
    let from_literal = from.to_string();
    let to_literal = to.to_string();
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let asset_definition =
        iroha_data_model::asset::id::AssetDefinitionId::parse_address_literal(asset_literal)
            .expect("asset definition literal");
    let from_asset = iroha_data_model::asset::id::AssetId::with_scope(
        asset_definition.clone(),
        from.clone(),
        AssetBalanceScope::Dataspace(iroha_data_model::nexus::DataSpaceId::UNIVERSAL),
    );
    let to_asset = iroha_data_model::asset::id::AssetId::with_scope(
        asset_definition.clone(),
        to.clone(),
        AssetBalanceScope::Dataspace(iroha_data_model::nexus::DataSpaceId::UNIVERSAL),
    );
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  ledger::asset::transfer(source: AccountId::parse("{from_literal}"), destination: AccountId::parse("{to_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 1, dataspace: DataSpaceId::parse("0"));
  ledger::asset::mint(account: AccountId::parse("{to_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 2);
  ledger::asset::burn(account: AccountId::parse("{from_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 1);
  ledger::asset::transfer(source: AccountId::parse("{to_literal}"), destination: AccountId::parse("{from_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 1, dataspace: DataSpaceId::parse("0"));
  ledger::asset::mint(account: AccountId::parse("{from_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 2);
  ledger::asset::burn(account: AccountId::parse("{to_literal}"), asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 1);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile native asset operation builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED,
                "TRANSFER_ASSET_SCOPED",
            ),
            (ivm_abi::syscalls::SYSCALL_MINT_ASSET, "MINT_ASSET"),
            (ivm_abi::syscalls::SYSCALL_BURN_ASSET, "BURN_ASSET"),
        ],
        "asset operation syscall id fits in u8",
    );

    let literal_section = parsed.literal_section.expect("literal section");
    let quantity_literal_indices = (0..literal_section.count)
        .filter(|&index| {
            let descriptor_start = literal_section.entries_start + index * 8;
            let raw = u64::from_le_bytes(
                bytes[descriptor_start..descriptor_start + 8]
                    .try_into()
                    .expect("literal descriptor"),
            );
            let (kind, relative_offset) = crate::metadata::decode_literal_descriptor(raw)
                .expect("literal descriptor metadata");
            if kind != crate::metadata::LiteralKindV1::PointerTlv {
                return false;
            }
            let literal_start = literal_section.start
                + usize::try_from(relative_offset).expect("literal offset fits usize");
            let pointer_type = u16::from_be_bytes(
                bytes[literal_start..literal_start + 2]
                    .try_into()
                    .expect("pointer type id"),
            );
            pointer_type == PointerType::Quantity as u16
        })
        .collect::<Vec<_>>();
    assert_eq!(quantity_literal_indices.len(), 2, "amounts 1 and 2");
    let quantity_loads = code
        .chunks_exact(4)
        .filter(|word| {
            let word = u32::from_le_bytes((*word).try_into().expect("instruction word"));
            instruction::wide::opcode(word) == instruction::wide::memory::LDLIT
                && quantity_literal_indices.contains(&instruction::wide::literal_index(word))
        })
        .count();
    assert_eq!(
        quantity_loads, 6,
        "every literal mint, burn, and transfer amount must load a canonical Quantity TLV"
    );

    let hints = manifest
        .access_set_hints
        .expect("expected asset operation access hints");
    assert!(
        hints
            .read_keys
            .contains(&format!("asset_def:{asset_definition}"))
    );
    for key in [format!("account:{from}"), format!("account:{to}")] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
    }
    for key in [format!("asset:{from_asset}"), format!("asset:{to_asset}")] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn nft_asset_operation_builtins_emit_syscalls_and_exact_access() {
    let owner = sample_account_id();
    let recipient = sample_account_id_alt();
    let owner_literal = owner.to_string();
    let recipient_literal = recipient.to_string();
    let nft = "n0$wonderland.universal";
    let nft_alt = "n1$wonderland.universal";
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  ledger::nft::mint(nft: NftId::parse("{nft}"), owner: AccountId::parse("{owner_literal}"));
  ledger::nft::set_metadata(nft: NftId::parse("{nft}"), key: Name::parse("issued"), value: Json::parse("{{\"meta\":1}}"));
  ledger::nft::transfer(source: AccountId::parse("{owner_literal}"), nft: NftId::parse("{nft}"), destination: AccountId::parse("{recipient_literal}"));
  ledger::nft::burn(NftId::parse("{nft}"));
  ledger::nft::mint(nft: NftId::parse("{nft_alt}"), owner: AccountId::parse("{recipient_literal}"));
  ledger::nft::set_metadata(nft: NftId::parse("{nft_alt}"), key: Name::parse("mirror"), value: Json::parse("{{\"meta\":2}}"));
  ledger::nft::transfer(source: AccountId::parse("{recipient_literal}"), nft: NftId::parse("{nft_alt}"), destination: AccountId::parse("{owner_literal}"));
  ledger::nft::burn(NftId::parse("{nft_alt}"));
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile NFT asset operation builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (ivm_abi::syscalls::SYSCALL_NFT_MINT_ASSET, "NFT_MINT_ASSET"),
            (
                ivm_abi::syscalls::SYSCALL_NFT_SET_METADATA,
                "NFT_SET_METADATA",
            ),
            (
                ivm_abi::syscalls::SYSCALL_NFT_TRANSFER_ASSET,
                "NFT_TRANSFER_ASSET",
            ),
            (ivm_abi::syscalls::SYSCALL_NFT_BURN_ASSET, "NFT_BURN_ASSET"),
        ],
        "NFT operation syscall id fits in u8",
    );

    let hints = manifest
        .access_set_hints
        .expect("expected NFT operation access hints");
    assert!(hints.read_keys.contains(&NFT_COARSE_KEY.to_string()));
    assert!(hints.write_keys.contains(&NFT_COARSE_KEY.to_string()));
    for key in [
        format!("account:{owner}"),
        format!("account:{recipient}"),
        format!("nft:{nft}"),
        format!("nft:{nft_alt}"),
    ] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
    }
    for key in [format!("nft:{nft}"), format!("nft:{nft_alt}")] {
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    for detail in [
        format!("nft.detail:{nft}:issued"),
        format!("nft.detail:{nft_alt}:mirror"),
    ] {
        assert!(
            hints.read_keys.contains(&detail),
            "missing read detail {detail}"
        );
        assert!(
            hints.write_keys.contains(&detail),
            "missing write detail {detail}"
        );
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn lifecycle_builtins_emit_syscalls_and_exact_access() {
    let owner = sample_account_id();
    let recipient = sample_account_id_alt();
    let owner_literal = owner.to_string();
    let recipient_literal = recipient.to_string();
    let domain = "wonderland.universal";
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let asset_definition =
        iroha_data_model::asset::id::AssetDefinitionId::parse_address_literal(asset_literal)
            .expect("asset definition literal");
    let owner_asset =
        iroha_data_model::asset::id::AssetId::of(asset_definition.clone(), owner.clone());
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  let domain_id = DomainId::parse("{domain}");
  let owner = AccountId::parse("{owner_literal}");
  let recipient = AccountId::parse("{recipient_literal}");
  let asset = AssetDefinitionId::parse("{asset_literal}");
  ledger::domain::register(domain_id);
  ledger::domain::unregister(domain_id);
  ledger::domain::transfer(source: owner, domain: domain_id, destination: recipient);
  ledger::account::register(owner);
  ledger::account::unregister(recipient);
  ledger::asset::register(asset_definition: asset, name: "ROSE", scale: 0, mintable: 1);
  ledger::asset::create(asset_definition: asset, name: "ROSE", scale: 7, owner: owner, mintable: 1);
  ledger::asset::unregister(asset);
  ledger::domain::register(domain_id);
  ledger::domain::unregister(domain_id);
  ledger::domain::transfer(source: owner, domain: domain_id, destination: recipient);
  ledger::account::register(recipient);
  ledger::account::unregister(owner);
  ledger::asset::register(asset_definition: asset, name: "ROSE", scale: 0, mintable: 1);
  ledger::asset::create(asset_definition: asset, name: "ROSE", scale: 3, owner: owner, mintable: 1);
  ledger::asset::unregister(asset);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile lifecycle builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_REGISTER_DOMAIN,
                "REGISTER_DOMAIN",
            ),
            (
                ivm_abi::syscalls::SYSCALL_UNREGISTER_DOMAIN,
                "UNREGISTER_DOMAIN",
            ),
            (
                ivm_abi::syscalls::SYSCALL_TRANSFER_DOMAIN,
                "TRANSFER_DOMAIN",
            ),
            (
                ivm_abi::syscalls::SYSCALL_REGISTER_ACCOUNT,
                "REGISTER_ACCOUNT",
            ),
            (
                ivm_abi::syscalls::SYSCALL_UNREGISTER_ACCOUNT,
                "UNREGISTER_ACCOUNT",
            ),
            (ivm_abi::syscalls::SYSCALL_REGISTER_ASSET, "REGISTER_ASSET"),
            (
                ivm_abi::syscalls::SYSCALL_UNREGISTER_ASSET,
                "UNREGISTER_ASSET",
            ),
            (ivm_abi::syscalls::SYSCALL_MINT_ASSET, "MINT_ASSET"),
        ],
        "lifecycle syscall id fits in u8",
    );

    let hints = manifest
        .access_set_hints
        .expect("expected lifecycle access hints");
    for key in [
        format!("domain:{domain}"),
        format!("account:{owner}"),
        format!("account:{recipient}"),
        format!("asset_def:{asset_definition}"),
        format!("asset:{owner_asset}"),
    ] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
    }
    for key in [
        format!("domain:{domain}"),
        format!("account:{owner}"),
        format!("account:{recipient}"),
        format!("asset_def:{asset_definition}"),
        format!("asset:{owner_asset}"),
    ] {
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn peer_trigger_management_builtins_emit_syscalls() {
    let src = include_str!("../../test_sources/048_peer_trigger_management_.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile peer/trigger management builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (ivm_abi::syscalls::SYSCALL_REGISTER_PEER, "REGISTER_PEER"),
            (
                ivm_abi::syscalls::SYSCALL_UNREGISTER_PEER,
                "UNREGISTER_PEER",
            ),
            (ivm_abi::syscalls::SYSCALL_CREATE_TRIGGER, "CREATE_TRIGGER"),
            (ivm_abi::syscalls::SYSCALL_REMOVE_TRIGGER, "REMOVE_TRIGGER"),
            (
                ivm_abi::syscalls::SYSCALL_SET_TRIGGER_ENABLED,
                "SET_TRIGGER_ENABLED",
            ),
        ],
        "peer/trigger syscall id fits in u8",
    );
}

#[test]
fn peer_trigger_management_builtins_report_exact_trigger_access() {
    let src = include_str!("../../test_sources/049_peer_trigger_management_.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile trigger access builtins");
    let hints = manifest
        .access_set_hints
        .expect("expected trigger access hints");
    let trigger_key = "trigger:wake".to_string();
    assert!(hints.read_keys.contains(&trigger_key));
    assert!(hints.write_keys.contains(&trigger_key));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn role_permission_management_builtins_emit_syscalls_and_exact_access() {
    let account = sample_account_id();
    let account_literal = account.to_string();
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  let account = AccountId::parse("{account_literal}");
  let role = Name::parse("auditor");
  let perm = Name::parse("read_blocks");
  ledger::role::create(role, Json::parse("{{}}"));
  ledger::role::grant(account, role);
  ledger::role::revoke(account, role);
  ledger::permission::grant(account, perm);
  ledger::permission::revoke(account, perm);
  ledger::role::delete(role);
  ledger::role::create(role, Json::parse("{{}}"));
  ledger::role::grant(account, role);
  ledger::role::revoke(account, role);
  ledger::permission::grant(account, perm);
  ledger::permission::revoke(account, perm);
  ledger::role::delete(role);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile role/permission management builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (ivm_abi::syscalls::SYSCALL_CREATE_ROLE, "CREATE_ROLE"),
            (ivm_abi::syscalls::SYSCALL_DELETE_ROLE, "DELETE_ROLE"),
            (ivm_abi::syscalls::SYSCALL_GRANT_ROLE, "GRANT_ROLE"),
            (ivm_abi::syscalls::SYSCALL_REVOKE_ROLE, "REVOKE_ROLE"),
            (
                ivm_abi::syscalls::SYSCALL_GRANT_PERMISSION,
                "GRANT_PERMISSION",
            ),
            (
                ivm_abi::syscalls::SYSCALL_REVOKE_PERMISSION,
                "REVOKE_PERMISSION",
            ),
        ],
        "role/permission syscall id fits in u8",
    );

    let hints = manifest
        .access_set_hints
        .expect("expected role/permission access hints");
    for key in [format!("account:{account}"), "role:auditor".to_string()] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
    }
    for key in [
        format!("account:{account}"),
        "role:auditor".to_string(),
        format!("role.binding:{account}:auditor"),
        format!("perm.account:{account}:read_blocks"),
    ] {
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn public_input_builtin_emits_public_input_syscall_and_complete_access() {
    let src = include_str!("../../test_sources/058_public_input_builtin_emi.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile get_public_input builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (
                ivm_abi::syscalls::SYSCALL_GET_PUBLIC_INPUT,
                "GET_PUBLIC_INPUT",
            ),
        ],
        "public-input syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let read_input = find_entrypoint(&entrypoints, "read_input");
    assert_ne!(read_input.access_hints_complete, Some(false));
    assert!(read_input.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&read_input.read_keys);
    assert!(read_input.write_keys.is_empty());
}

#[test]
fn debug_info_emits_the_single_v1_debug_syscall_and_complete_access() {
    let src = include_str!("../../test_sources/060_debug_info_emits_the_sin.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile debug builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_DEBUG_LOG).expect("debug syscall id fits in u8"),
    )
    .to_le_bytes();
    assert!(
        code.windows(needle.len()).any(|window| window == needle),
        "expected DEBUG_LOG syscall in compiled code"
    );
    let retired_print = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_DEBUG_PRINT).expect("debug syscall id fits in u8"),
    )
    .to_le_bytes();
    assert!(
        !code
            .windows(retired_print.len())
            .any(|window| window == retired_print),
        "V1 source must not expose the raw integer debug syscall"
    );

    let publish_needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV as u8,
    )
    .to_le_bytes();
    assert!(
        !code
            .windows(publish_needle.len())
            .any(|window| window == publish_needle),
        "debug helpers must not publish host input TLVs"
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let inspect = find_entrypoint(&entrypoints, "inspect");
    assert_ne!(inspect.access_hints_complete, Some(false));
    assert!(inspect.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&inspect.read_keys);
    assert!(inspect.write_keys.is_empty());
}

#[test]
fn debug_surface_rejects_raw_variants_and_invalid_info_arguments() {
    for call in [
        "debug::print_i64(1)",
        "debug::log(b\"raw\")",
        "debug::info(Name::parse(\"not-a-message\"))",
    ] {
        let source = format!(
            "seiyaku CompilerFixture {{ kotoage fn run() authorize(\"DebugContract\") {{ {call}; }} }}"
        );
        let err = Compiler::new()
            .compile_source(&source)
            .expect_err("non-canonical debug call must fail");
        assert!(
            err.contains("unknown function or builtin")
                || err.contains("compiler-internal")
                || err.contains("debug::info expects (string|int)"),
            "unexpected diagnostic for `{call}`: {err}"
        );
    }
}

#[test]
fn assertion_logging_builtins_emit_abort_and_log_syscalls() {
    let src = include_str!("../../test_sources/061_assertion_logging_builti.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile assertion/logging builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (ivm_abi::syscalls::SYSCALL_DEBUG_LOG, "DEBUG_LOG"),
            (ivm_abi::syscalls::SYSCALL_ABORT, "ABORT"),
        ],
        "assertion/logging syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let inspect = find_entrypoint(&entrypoints, "inspect");
    assert_ne!(inspect.access_hints_complete, Some(false));
    assert!(inspect.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&inspect.read_keys);
    assert!(inspect.write_keys.is_empty());
}

#[test]
fn privacy_output_builtins_emit_runtime_syscalls() {
    let src = include_str!("../../test_sources/066_privacy_output_builtins_.ko");
    let compiler = Compiler::new_with_options(CompilerOptions {
        force_zk: true,
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    });
    let bytes = compiler
        .compile_source(src)
        .expect("compile privacy/output builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_GET_PRIVATE_INPUT,
                "GET_PRIVATE_INPUT",
            ),
            (
                ivm_abi::syscalls::SYSCALL_PRIVATE_NUMERIC_VALCOM,
                "PRIVATE_NUMERIC_VALCOM",
            ),
            (ivm_abi::syscalls::SYSCALL_COMMIT_OUTPUT, "COMMIT_OUTPUT"),
        ],
        "privacy/output syscall id fits in u8",
    );
}

#[test]
fn compiler_internal_seiyaku_lifecycle_operations_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "deactivate_contract_instance",
        "remove_smart_contract_bytes",
        "register_smart_contract_code",
        "register_smart_contract_bytes",
        "activate_contract_instance",
    ]);

    for name in [
        "seiyaku::deactivate_instance",
        "seiyaku::remove_code",
        "seiyaku::register_code",
        "seiyaku::register_bytes",
        "seiyaku::activate_instance",
        "contract::deactivate_instance",
        "contract::remove_code",
        "contract::register_code",
        "contract::register_bytes",
        "contract::activate_instance",
    ] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn probe() -> int {{ {name}(); return 0; }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("retired lifecycle namespace must not resolve from source");
        assert!(
            error.contains("K1001")
                || error.contains("K2002")
                || error.contains("E_INTERNAL_BUILTIN"),
            "lifecycle operation `{name}` was rejected for the wrong reason: {error}"
        );
    }
}

#[test]
fn fastpq_batch_apply_builtin_emits_batch_apply_syscall_and_exact_access() {
    let from = sample_account_id();
    let to = sample_account_id_alt();
    let asset_definition: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("asset definition");
    let batch = iroha_data_model::isi::transfer::TransferAssetBatch::new(vec![
        iroha_data_model::isi::transfer::TransferAssetBatchEntry::new(
            from.clone(),
            to.clone(),
            asset_definition.clone(),
            7_u64,
        ),
        iroha_data_model::isi::transfer::TransferAssetBatchEntry::new(
            to.clone(),
            from.clone(),
            asset_definition.clone(),
            3_u64,
        ),
    ]);
    let batch_payload = norito::to_bytes(&batch).expect("batch request");
    let batch_literal = kotodama_bytes_literal(&batch_payload);
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn apply_batch() authorize("Admin") {{
  let batch = b"{batch_literal}";
  ledger::asset::batch::apply(batch);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile transfer_v1_batch_apply builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (
                ivm_abi::syscalls::SYSCALL_TRANSFER_V1_BATCH_APPLY,
                "TRANSFER_V1_BATCH_APPLY",
            ),
        ],
        "FASTPQ batch apply syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let apply_batch = find_entrypoint(&entrypoints, "apply_batch");
    assert_access_hints_complete(apply_batch);
    assert_no_global_access_key(&apply_batch.read_keys);
    assert_no_global_access_key(&apply_batch.write_keys);
    for account in [&from, &to] {
        let key = super::key_asset(&iroha_data_model::asset::AssetId::of(
            asset_definition.clone(),
            account.clone(),
        ));
        assert!(
            apply_batch.read_keys.iter().any(|actual| actual == &key),
            "missing transfer batch read key {key}; got {:?}",
            apply_batch.read_keys
        );
        assert!(
            apply_batch.write_keys.iter().any(|actual| actual == &key),
            "missing transfer batch write key {key}; got {:?}",
            apply_batch.write_keys
        );
    }
}

#[test]
fn fastpq_batch_boundary_builtins_emit_boundary_syscalls_and_complete_access() {
    let src = include_str!("../../test_sources/070_fastpq_batch_boundary_bu.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile transfer V1 batch boundary builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    for (syscall, label) in [
        (
            ivm_abi::syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN,
            "TRANSFER_V1_BATCH_BEGIN",
        ),
        (
            ivm_abi::syscalls::SYSCALL_TRANSFER_V1_BATCH_END,
            "TRANSFER_V1_BATCH_END",
        ),
    ] {
        let needle = encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(syscall).expect("FASTPQ batch boundary syscall id fits in u8"),
        )
        .to_le_bytes();
        let count = code
            .windows(needle.len())
            .filter(|window| *window == needle)
            .count();
        assert!(
            count == 2,
            "expected direct and call-sugar {label} syscalls in compiled code, got {count}"
        );
    }

    let publish_tlv = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV as u8,
    )
    .to_le_bytes();
    assert!(
        !code
            .windows(publish_tlv.len())
            .any(|window| window == publish_tlv),
        "batch boundary helpers must not publish input TLVs"
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let batch = find_entrypoint(&entrypoints, "batch");
    assert_ne!(batch.access_hints_complete, Some(false));
    assert!(batch.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&batch.read_keys);
    assert!(batch.write_keys.is_empty());
}

#[test]
fn transfer_batch_builtin_lowers_entries_between_boundaries() {
    let src = include_str!("../../test_sources/075_transfer_batch_builtin_l.ko");
    let parsed = parse(src).expect("parse transfer_batch source");
    let typed = analyze(&parsed).expect("analyze transfer_batch source");
    let ir = ir::lower(&typed).expect("lower transfer_batch source");

    let mut begins = 0;
    let mut transfers = 0;
    let mut ends = 0;
    for instr in ir
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instrs.iter())
    {
        match instr {
            ir::Instr::TransferBatchBegin => begins += 1,
            ir::Instr::TransferBatchAsset { .. } => transfers += 1,
            ir::Instr::TransferBatchEnd => ends += 1,
            _ => {}
        }
    }

    assert_eq!(begins, 2, "expected direct and call-sugar batch begin");
    assert_eq!(transfers, 2, "expected one transfer per batch entry");
    assert_eq!(ends, 2, "expected direct and call-sugar batch end");
}

#[test]
fn axt_capabilities_and_host_calls_are_not_source_apis() {
    for source in [
        "fn main(AxtDescriptor value) {}",
        "fn main(AssetHandle value) {}",
        "fn main(ProofBlob value) {}",
    ] {
        let error = test_mode_compiler()
            .compile_source(&format!("seiyaku CompilerFixture {{ {source} }}"))
            .expect_err("opaque AXT capabilities must remain compiler-internal");
        assert!(
            error.contains("unknown type") || error.contains("unknown function or builtin"),
            "unexpected AXT surface error: {error}"
        );
    }

    assert_internal_source_names_rejected(&[
        "axt::begin",
        "axt::touch",
        "axt::verify_proof",
        "axt::use_asset_handle",
        "axt::commit",
    ]);
}

#[test]
fn opaque_pointer_abi_types_are_not_source_types() {
    for type_name in ["Domain", "Blob", "NoritoBytes", "Opaque"] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn inspect({type_name} value) -> int {{ return 0; }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("opaque pointer-ABI types must not resolve from source");
        assert!(
            error.contains("unknown type") && error.contains(type_name),
            "unexpected type rejection for `{type_name}`: {error}"
        );
    }

    assert_internal_source_names_rejected(&[
        "domain",
        "blob",
        "norito_bytes",
        "axt_descriptor",
        "asset_handle",
        "proof_blob",
        "soracloud_request",
        "soracloud_response",
    ]);
}

#[test]
fn verify_proof_builtin_emits_verify_proof_syscall_and_complete_access() {
    let src = include_str!("../../test_sources/078_verify_proof_builtin_emi.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile verify_proof builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (ivm_abi::syscalls::SYSCALL_VERIFY_PROOF, "VERIFY_PROOF"),
        ],
        "verify_proof syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let check = find_entrypoint(&entrypoints, "check");
    assert_ne!(check.access_hints_complete, Some(false));
    assert!(check.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&check.read_keys);
    assert!(check.write_keys.is_empty());
}

#[test]
fn prove_execution_builtin_emits_prove_execution_syscall_and_complete_access() {
    let src = include_str!("../../test_sources/080_prove_execution_builtin_.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile prove_execution builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];
    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_PROVE_EXECUTION)
            .expect("prove_execution syscall id fits in u8"),
    )
    .to_le_bytes();

    assert!(
        code.windows(needle.len()).any(|window| window == needle),
        "expected PROVE_EXECUTION syscall in compiled code"
    );
    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let proof = find_entrypoint(&entrypoints, "proof");
    assert_ne!(proof.access_hints_complete, Some(false));
    assert!(proof.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&proof.read_keys);
    assert!(proof.write_keys.is_empty());
}

#[test]
fn allocation_and_heap_controls_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "alloc",
        "grow_heap",
        "memory::alloc",
        "memory::grow_heap",
    ]);
}

#[test]
fn raw_memory_merkle_controls_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "get_merkle_path",
        "get_merkle_compact",
        "get_register_merkle_compact",
        "memory::get_merkle_path",
        "memory::get_merkle_compact",
        "memory::get_register_merkle_compact",
    ]);
}

#[test]
fn direct_codec_numeric_builtins_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "json_get_int_direct",
        "json_get_numeric_direct",
        "json_get_json_direct",
        "json_get_name_direct",
        "json_get_account_id_direct",
        "json_get_asset_definition_id_direct",
        "json_get_nft_id_direct",
        "json_get_blob_hex_direct",
        "json_set_int_direct",
        "json_set_account_id_direct",
        "build_path_key_norito_direct",
        "schema_info_direct",
        "encode_schema_direct",
        "decode_schema_direct",
        "schema_encode_direct",
        "schema_decode_direct",
        "numeric_to_int_direct",
        "numeric_add_direct",
        "numeric_sub_direct",
        "numeric_mul_direct",
        "numeric_div_direct",
        "numeric_rem_direct",
        "numeric_neg_direct",
        "numeric_eq_direct",
        "numeric_ne_direct",
        "numeric_lt_direct",
        "numeric_le_direct",
        "numeric_gt_direct",
        "numeric_ge_direct",
    ]);
}

#[test]
fn schema_codec_builtins_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "encode_schema",
        "decode_schema",
        "schema_info",
        "codec::schema::encode",
        "codec::schema::decode",
        "codec::schema::info",
    ]);
}

#[test]
fn vrf_builtins_emit_vrf_syscalls() {
    let src = include_str!("../../test_sources/082_vrf_builtins_emit_vrf_sy.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler.compile_source(src).expect("compile VRF helpers");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    for (syscall, label) in [
        (
            ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
            "INPUT_PUBLISH_TLV",
        ),
        (
            ivm_abi::syscalls::SYSCALL_NORMALIZE_NORITO_BYTES,
            "NORMALIZE_NORITO_BYTES",
        ),
        (ivm_abi::syscalls::SYSCALL_VRF_VERIFY, "VRF_VERIFY"),
        (
            ivm_abi::syscalls::SYSCALL_VRF_VERIFY_BATCH,
            "VRF_VERIFY_BATCH",
        ),
    ] {
        let needle = if let Ok(imm8) = u8::try_from(syscall) {
            encoding::wide::encode_sys(instruction::wide::system::SCALL, imm8)
        } else {
            encoding::wide::encode_syscallx(syscall)
        }
        .to_le_bytes();
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "expected {label} syscall in compiled code"
        );
    }

    let publish = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV)
            .expect("INPUT_PUBLISH_TLV syscall id fits in u8"),
    )
    .to_le_bytes();
    assert_eq!(
        code.windows(publish.len())
            .filter(|window| *window == publish)
            .count(),
        2,
        "single and batch VRF verification each publish exactly one request envelope"
    );

    let syscall_words = code
        .chunks_exact(4)
        .filter_map(|chunk| {
            let word = u32::from_le_bytes(chunk.try_into().expect("four-byte instruction"));
            match instruction::wide::opcode(word) {
                instruction::wide::system::SCALL => {
                    Some(u32::from(encoding::wide::decode_sys(word).1))
                }
                instruction::wide::system::SYSTEM => Some(encoding::wide::decode_syscallx(word)),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    for operation in [
        ivm_abi::syscalls::SYSCALL_VRF_VERIFY,
        ivm_abi::syscalls::SYSCALL_VRF_VERIFY_BATCH,
    ] {
        assert!(
            syscall_words.windows(2).any(|window| {
                window == [ivm_abi::syscalls::SYSCALL_NORMALIZE_NORITO_BYTES, operation]
            }),
            "NORMALIZE_NORITO_BYTES must immediately precede VRF syscall {operation:#x}"
        );
    }
}

#[test]
fn zk_verify_builtins_emit_verify_syscalls() {
    let src = include_str!("../../test_sources/086_zk_verify_builtins_emit_.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile ZK verify helpers");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ZK_VERIFY_TRANSFER,
                "ZK_VERIFY_TRANSFER",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ZK_VERIFY_UNSHIELD,
                "ZK_VERIFY_UNSHIELD",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ZK_VERIFY_BATCH,
                "ZK_VERIFY_BATCH",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT,
                "ZK_VOTE_VERIFY_BALLOT",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ZK_VOTE_VERIFY_TALLY,
                "ZK_VOTE_VERIFY_TALLY",
            ),
        ],
        "ZK syscall id fits in u8",
    );
}

#[test]
fn inline_zk_builder_builtins_lower_to_ir() {
    let account = sample_account_literal();
    let input = "\\x00".repeat(32);
    let nullifier = "\\x00".repeat(32);
    let outputs = format!("{}{}", "\\x11".repeat(32), "\\x22".repeat(32));
    let src = format!(
        r#"
seiyaku CompilerFixture {{

fn main() {{
  let _ballot = ledger::governance::build_submit_ballot(
    election_id: "election",
    ciphertext: b"00",
    nullifier: b"{nullifier}",
    backend: "halo2",
    proof: b"proof",
    verification_key: b"vk",
  );
  let _unshield = crypto::zk::build_unshield(
    asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"),
    destination: AccountId::parse("{account}"),
    amount: 5,
    inputs: b"{input}",
    backend: "halo2",
    proof: b"proof",
    verification_key: b"vk",
  );
  let _unshield_with_outputs = crypto::zk::build_unshield(
    asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"),
    destination: AccountId::parse("{account}"),
    amount: 6,
    inputs: b"{input}",
    outputs: b"{outputs}",
    backend: "halo2",
    proof: b"proof",
    verification_key: b"vk",
  );
}}

}}
"#
    );
    let parsed = parse(&src).expect("parse inline builder source");
    let typed = analyze(&parsed).expect("analyze inline builder source");
    let ir = ir::lower(&typed).expect("lower inline builder source");

    let mut saw_submit = false;
    let mut saw_unshield_without_outputs = false;
    let mut saw_unshield_with_outputs = false;
    for instr in ir
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instrs.iter())
    {
        match instr {
            ir::Instr::BuildSubmitBallotInline { .. } => saw_submit = true,
            ir::Instr::BuildUnshieldInline { outputs, .. } => {
                if outputs.is_some() {
                    saw_unshield_with_outputs = true;
                } else {
                    saw_unshield_without_outputs = true;
                }
            }
            _ => {}
        }
    }

    assert!(saw_submit, "expected BuildSubmitBallotInline IR");
    assert!(
        saw_unshield_without_outputs,
        "expected legacy BuildUnshieldInline IR"
    );
    assert!(
        saw_unshield_with_outputs,
        "expected BuildUnshieldInline IR with private change outputs"
    );
}

#[test]
fn unshield_inline_literal_encodes_input_and_output_chunks() {
    let asset = ir::Temp(0);
    let to = ir::Temp(1);
    let amount = ir::Temp(2);
    let inputs = ir::Temp(3);
    let outputs = ir::Temp(4);
    let backend = ir::Temp(5);
    let proof = ir::Temp(6);
    let vk = ir::Temp(7);
    let func_idx = 0;
    let mut string_map = HashMap::new();
    string_map.insert(
        (func_idx, asset),
        "62Fk4FPcMuLvW5QjDGNF2a4jAmjM".to_string(),
    );
    string_map.insert((func_idx, to), sample_account_literal());
    string_map.insert(
        (func_idx, inputs),
        format!("0x{}{}", "11".repeat(32), "12".repeat(32)),
    );
    string_map.insert(
        (func_idx, outputs),
        format!("0x{}{}", "21".repeat(32), "22".repeat(32)),
    );
    string_map.insert((func_idx, backend), "halo2/ipa".to_string());
    string_map.insert((func_idx, proof), "0xab".to_string());
    string_map.insert((func_idx, vk), "vk_unshield_outputs".to_string());
    let public_amount = u128::try_from(i64::MAX).expect("i64::MAX is non-negative") + 1;
    string_map.insert((func_idx, amount), public_amount.to_string());

    let payload = super::unshield_inline_bytes(
        &string_map,
        func_idx,
        asset,
        to,
        amount,
        inputs,
        Some(outputs),
        backend,
        proof,
        vk,
    )
    .expect("fold unshield inline literal");
    let boxed: iroha_data_model::isi::InstructionBox =
        norito::decode_from_bytes(&payload).expect("decode InstructionBox");
    let unshield = boxed
        .as_any()
        .downcast_ref::<iroha_data_model::isi::zk::Unshield>()
        .expect("Unshield instruction");
    assert_eq!(
        unshield.public_amount().to_string(),
        public_amount.to_string()
    );
    assert_eq!(unshield.inputs().as_slice(), &[[0x11u8; 32], [0x12u8; 32]]);
    assert_eq!(unshield.outputs().as_slice(), &[[0x21u8; 32], [0x22u8; 32]]);
}

#[test]
fn unshield_literal_parser_preserves_quantity_and_checks_v1_scalar_boundary() {
    let maximum = u128::MAX.to_string();
    let quantity = super::parse_unshield_public_amount(&maximum)
        .expect("u128::MAX is a valid whole quantity proof scalar");
    assert_eq!(quantity.to_string(), maximum);
    assert_eq!(quantity.scale(), 0);

    for (raw, expected) in [
        ("1.5", "whole quantity with canonical scale 0"),
        (
            "340282366920938463463374607431768211456",
            "exceeds the u128 V1 proof-scalar range",
        ),
        ("-1", "canonical non-negative quantity literal"),
    ] {
        let error = super::parse_unshield_public_amount(raw)
            .expect_err("invalid V1 unshield proof scalar must fail");
        assert!(
            error.contains(expected),
            "raw={raw}: expected `{expected}` in `{error}`"
        );
    }
}

#[test]
fn unshield_inline_amount_uses_the_explicit_u128_protocol_domain() {
    let account = sample_account_literal();
    let inputs = "\\x00".repeat(32);
    let source = |amount: &str| {
        format!(
            r#"
seiyaku UnshieldAmount {{
  view fn build() -> bytes {{
    return crypto::zk::build_unshield(
      asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"),
      destination: AccountId::parse("{account}"),
      amount: {amount},
      inputs: b"{inputs}",
      backend: "halo2",
      proof: b"proof",
      verification_key: b"vk",
    );
  }}
}}
"#
        )
    };

    Compiler::new()
        .compile_source(&source("9223372036854775808"))
        .expect("a contextual whole quantity above i64 but inside u128 must compile");

    let quantity_const = source("AMOUNT").replacen(
        "seiyaku UnshieldAmount {",
        "seiyaku UnshieldAmount { const quantity AMOUNT = 7;",
        1,
    );
    Compiler::new()
        .compile_source(&quantity_const)
        .expect("an explicit quantity constant must compile");

    for (amount, expected) in [
        ("1.5", "requires a whole quantity with scale 0"),
        (
            "340282366920938463463374607431768211456",
            "quantity exceeds the u128 V1 proof-scalar range",
        ),
    ] {
        let error = Compiler::new()
            .compile_source(&source(amount))
            .expect_err("amount outside the protocol u128 domain must fail");
        assert!(
            error.contains(expected),
            "amount={amount}: expected `{expected}` in {error}"
        );
    }

    let error = Compiler::new()
        .compile_source(&source("-1"))
        .expect_err("negative contextual quantity must fail");
    assert!(
        error.contains("E_NEGATIVE_QUANTITY")
            && error.contains("contextual quantity literal cannot be negative"),
        "negative amount must use the stable quantity diagnostic: {error}"
    );
}

#[test]
fn unshield_inline_rejects_runtime_non_quantity_and_non_literal_amounts() {
    let account = sample_account_literal();
    let inputs = "\\x00".repeat(32);
    let source = |amount_type: &str| {
        format!(
            r#"
seiyaku RuntimeUnshieldAmount {{
  view fn build({amount_type} amount) {{
    let _bytes = crypto::zk::build_unshield(
      asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"),
      destination: AccountId::parse("{account}"),
      amount: amount,
      inputs: b"{inputs}",
      backend: "halo2",
      proof: b"proof",
      verification_key: b"vk",
    );
  }}
}}
"#
        )
    };

    for amount_type in ["int", "decimal"] {
        let error = Compiler::new()
            .compile_source(&source(amount_type))
            .expect_err("runtime non-quantity amount must fail semantic validation");
        assert!(
            error.contains("AssetDefinitionId, AccountId, quantity amount"),
            "type={amount_type}: unexpected diagnostic: {error}"
        );
    }

    let error = Compiler::new()
        .compile_source(&source("quantity"))
        .expect_err("the V1 inline builder still requires a literal quantity");
    assert!(
        error.contains("build_unshield_inline requires literal amount"),
        "runtime quantity must retain the literal-builder diagnostic: {error}"
    );
}

#[test]
fn vendor_bridge_and_subscription_builtins_emit_syscalls() {
    let src = include_str!("../../test_sources/092_vendor_bridge_and_subscr.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile vendor bridge and subscription helpers");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    let syscall_needle = |syscall: u32| {
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(syscall).expect("test syscall id fits in u8"),
        )
        .to_le_bytes()
    };

    let execute_instruction =
        syscall_needle(ivm_abi::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION);
    let execute_instruction_count = code
        .windows(execute_instruction.len())
        .filter(|window| *window == execute_instruction)
        .count();
    assert_eq!(
        execute_instruction_count, 3,
        "typed SCCP/governance/ZK operations should lower to SMARTCONTRACT_EXECUTE_INSTRUCTION"
    );
    for (tag, label) in [
        (
            ivm_abi::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT,
            "SubmitBallot",
        ),
        (
            ivm_abi::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_UNSHIELD,
            "Unshield",
        ),
        (
            ivm_abi::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
            "RecordSccpMessage",
        ),
    ] {
        let tag_word = encode_addi(11, 0, i16::try_from(tag).expect("instruction tag fits i16"))
            .expect("encode instruction tag")
            .to_le_bytes();
        assert!(
            code.windows(tag_word.len())
                .any(|window| window == tag_word),
            "expected {label} operation tag in compiled code"
        );
    }

    for (syscall, label) in [
        (
            ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
            "INPUT_PUBLISH_TLV",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SUBSCRIPTION_BILL,
            "SUBSCRIPTION_BILL",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE,
            "SUBSCRIPTION_RECORD_USAGE",
        ),
    ] {
        let needle = syscall_needle(syscall);
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "expected {label} syscall in compiled code"
        );
    }
}

#[test]
fn vendor_bridge_and_subscription_builtins_reject_invalid_arguments() {
    assert_internal_source_names_rejected(&[
        "query_execute_norito",
        "execute_query",
        "ledger::query::execute_raw",
    ]);
}
#[test]
fn raw_contract_calls_are_not_a_source_api() {
    for call in [
        r#"contract::call(contract: target, entrypoint: "settle", arguments: payload)"#,
        r#"seiyaku::call(contract: target, entrypoint: "settle", arguments: payload)"#,
        r#"call_contract(target, "settle", payload)"#,
    ] {
        let src = format!(
            r#"seiyaku Relay {{
  kotoage fn run(bytes target, Json payload) -> bytes authorize("Admin") {{
    return {call};
  }}
}}"#
        );
        let error = test_mode_compiler()
            .compile_source(&src)
            .expect_err("raw contract-call bridge must be compiler-internal");
        assert!(
            error.contains("K1001")
                || error.contains("unknown function or builtin")
                || error.contains("compiler-internal"),
            "unexpected raw-call error: {error}"
        );
    }
}

#[test]
fn hash_builtins_emit_hash_syscalls_and_complete_access() {
    let src = include_str!("../../test_sources/095_hash_builtins_emit_hash_.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile hash helpers");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (ivm_abi::syscalls::SYSCALL_SM3_HASH, "SM3_HASH"),
            (ivm_abi::syscalls::SYSCALL_SHA256_HASH, "SHA256_HASH"),
            (ivm_abi::syscalls::SYSCALL_SHA3_HASH, "SHA3_HASH"),
            (
                ivm_abi::syscalls::SYSCALL_BLAKE2B256_HASH,
                "BLAKE2B256_HASH",
            ),
            (ivm_abi::syscalls::SYSCALL_KECCAK256_HASH, "KECCAK256_HASH"),
            (ivm_abi::syscalls::SYSCALL_IROHA_HASH, "IROHA_HASH"),
        ],
        "hash syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let digest = find_entrypoint(&entrypoints, "digest");
    assert_ne!(digest.access_hints_complete, Some(false));
    assert!(digest.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&digest.read_keys);
    assert!(digest.write_keys.is_empty());
}

#[test]
fn crypto_builtins_emit_signature_and_sm4_syscalls_and_complete_access() {
    let src = include_str!("../../test_sources/098_crypto_builtins_emit_sig.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile crypto helpers");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (ivm_abi::syscalls::SYSCALL_SM2_VERIFY, "SM2_VERIFY"),
            (
                ivm_abi::syscalls::SYSCALL_VERIFY_SIGNATURE,
                "VERIFY_SIGNATURE",
            ),
            (ivm_abi::syscalls::SYSCALL_SM4_GCM_SEAL, "SM4_GCM_SEAL"),
            (ivm_abi::syscalls::SYSCALL_SM4_GCM_OPEN, "SM4_GCM_OPEN"),
            (ivm_abi::syscalls::SYSCALL_SM4_CCM_SEAL, "SM4_CCM_SEAL"),
            (ivm_abi::syscalls::SYSCALL_SM4_CCM_OPEN, "SM4_CCM_OPEN"),
        ],
        "crypto syscall id fits in u8",
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let crypt = find_entrypoint(&entrypoints, "crypt");
    assert_ne!(crypt.access_hints_complete, Some(false));
    assert!(crypt.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&crypt.read_keys);
    assert!(crypt.write_keys.is_empty());
}

#[test]
fn raw_codec_builtins_are_not_a_source_api() {
    assert_internal_source_names_rejected(&[
        "encode_int",
        "decode_int",
        "encode_json",
        "decode_json",
        "codec::encode_i64",
        "codec::decode_i64",
        "codec::encode_json",
        "codec::decode_json",
    ]);
}

#[test]
fn truncated_scalar_crypto_and_ephemeral_nullifiers_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "crypto::poseidon2",
        "crypto::poseidon6",
        "crypto::pubkgen",
        "crypto::use_nullifier",
    ]);
}

#[test]
fn retired_numeric_helper_surface_is_rejected() {
    for call in [
        "numeric::neg(1)",
        "numeric::to_i64(1)",
        "numeric::add(left: 1, right: 2)",
        "numeric::rem(left: 1, right: 2)",
        "numeric::ge(left: 1, right: 2)",
        "math::isqrt(9)",
        "math::abs(-1)",
        "math::min(left: 1, right: 2)",
        "math::max(left: 1, right: 2)",
        "math::div_ceil(left: 5, right: 2)",
        "math::gcd(left: 6, right: 4)",
        "math::mean(left: 1, right: 2)",
    ] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn probe() -> int {{ let value = {call}; return 0; }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("retired numeric helper must be unknown");
        assert!(
            error.contains("E_RETIRED_NUMERIC_HELPER"),
            "unexpected rejection for {call}: {error}"
        );
    }

    let canonical = r#"
            seiyaku CompilerFixture {
                view fn wrapping(int left, int right) -> (int, int, int, int) {
                    return (
                        math::wrapping_neg(left),
                        math::wrapping_add(left: left, right: right),
                        math::wrapping_sub(left: left, right: right),
                        math::wrapping_mul(left: left, right: right)
                    );
                }
            }
        "#;
    test_mode_compiler()
        .compile_source(canonical)
        .expect("canonical V1 wrapping helpers must not match retired-helper diagnostics");
}

#[test]
fn numeric_operators_emit_the_nominal_v1_syscall_families() {
    let source = include_str!("../../test_sources/105_numeric_operators_emit_t.ko");
    let artifact = test_mode_compiler()
        .compile_source(source)
        .expect("compile exact numeric operators");
    let metadata = ProgramMetadata::parse(&artifact).expect("parse metadata");
    let code = &artifact[metadata.code_offset..];
    for syscall in [
        ivm_abi::syscalls::SYSCALL_INT_ADD,
        ivm_abi::syscalls::SYSCALL_DECIMAL_MUL,
        ivm_abi::syscalls::SYSCALL_QUANTITY_SUB,
        ivm_abi::syscalls::SYSCALL_QUANTITY_RATIO_EXACT,
        ivm_abi::syscalls::SYSCALL_QUANTITY_GE,
    ] {
        let encoded = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code.windows(encoded.len()).any(|window| window == encoded),
            "missing V1 numeric syscall {syscall:#x}"
        );
    }
}

#[test]
fn raw_name_decode_builtin_is_not_a_source_api() {
    assert_internal_source_names_rejected(&["name_decode", "codec::decode_name"]);
}

#[test]
fn raw_pointer_codec_plumbing_is_not_a_source_api() {
    assert_internal_source_names_rejected(&[
        "tlv_eq",
        "tlv_len",
        "pointer_to_norito",
        "codec::tlv_eq",
        "codec::tlv_len",
        "codec::to_norito",
    ]);

    for (name, code, message) in [
        (
            "path",
            "K1001",
            "`path(...)` was removed as a free helper; use `base.path(segment)`",
        ),
        (
            "codec::path",
            "K2002",
            "unknown function or builtin `codec::path`",
        ),
    ] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn probe() -> int {{ {name}(); return 0; }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("retired raw path helpers must not resolve from source");
        assert!(
            error.contains(code) && error.contains(message),
            "path helper `{name}` did not retain its canonical rejection: {error}"
        );
    }
}

#[test]
fn bytes_len_emits_only_the_typed_tlv_length_path_and_complete_access() {
    let source = include_str!("../../test_sources/106_bytes_len_emits_only_the.ko");
    let (artifact, manifest) = test_mode_compiler()
        .compile_source_with_manifest(source)
        .expect("typed bytes length must compile");
    let parsed = ProgramMetadata::parse(&artifact).expect("parse bytes length artifact");
    let code = &artifact[parsed.code_offset..];
    for syscall in [
        ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
        ivm_abi::syscalls::SYSCALL_TLV_LEN,
    ] {
        let needle = encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(syscall).expect("bytes length syscall id fits in u8"),
        )
        .to_le_bytes();
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "missing bytes length syscall {syscall:#x}"
        );
    }

    let entrypoints = manifest.entrypoints.expect("entrypoint manifest");
    let entrypoint = find_entrypoint(&entrypoints, "length");
    assert_ne!(entrypoint.access_hints_complete, Some(false));
    assert!(entrypoint.access_hints_skipped.is_empty());
    assert_test_mode_override_read(&entrypoint.read_keys);
    assert!(entrypoint.write_keys.is_empty());
}

#[test]
fn bytes_len_rejects_wrong_types_flat_aliases_and_raw_codec_names() {
    for ty in ["Json", "Name", "AccountId", "string", "int"] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn probe({ty} value) -> int {{ return bytes::len(value); }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("bytes::len must accept only bytes");
        assert!(
            error.contains("bytes::len expects exactly one bytes argument"),
            "wrong-type `{ty}` was rejected for the wrong reason: {error}"
        );
    }

    for name in [
        "len",
        "bytes_len",
        "codec::len",
        "tlv_len",
        "codec::tlv_len",
    ] {
        let source = format!(
            "seiyaku CompilerFixture {{ view fn probe(bytes value) -> int {{ return {name}(value); }} }}"
        );
        let error = test_mode_compiler()
            .compile_source(&source)
            .expect_err("legacy or raw length helper must not resolve");
        assert!(
            error.contains("K1001")
                || error.contains("K2002")
                || error.contains("E_INTERNAL_BUILTIN")
                || error.contains("unknown function or builtin")
                || error.contains("compiler-internal"),
            "helper `{name}` was rejected for the wrong reason: {error}"
        );
    }
}

fn assert_emits_resolve_account_alias_syscall(
    source: &str,
    compile_context: &str,
    expected_message: &str,
) {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(source)
        .unwrap_or_else(|error| panic!("{compile_context}: {error}"));
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS as u8,
    )
    .to_le_bytes();
    assert!(
        bytes[parsed.code_offset..]
            .windows(needle.len())
            .any(|window| window == needle),
        "{expected_message}"
    );
}

#[test]
fn account_id_alias_literal_emits_resolve_account_alias_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/107_account_id_alias_literal.ko"),
        "compile alias shorthand",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for alias shorthand",
    );
}

#[test]
fn account_id_domain_qualified_alias_literal_emits_resolve_account_alias_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/108_account_id_domain_qualif.ko"),
        "compile domain-qualified alias shorthand",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for domain-qualified alias shorthand",
    );
}

#[test]
fn resolve_account_alias_builtin_emits_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/109_resolve_account_alias_bu.ko"),
        "compile builtin alias resolution",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for builtin alias resolution",
    );
}

#[test]
fn public_context_builtins_emit_syscalls() {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(include_str!(
            "../../test_sources/111_public_context_builtins_.ko"
        ))
        .expect("compile runtime sysvars");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    for (syscall, label) in [
        (ivm_abi::syscalls::SYSCALL_GET_AUTHORITY, "GET_AUTHORITY"),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_CONTRACT_SUBJECT,
            "SYSVAR_CONTRACT_SUBJECT",
        ),
        (
            ivm_abi::syscalls::SYSCALL_CURRENT_TIME_MS,
            "CURRENT_TIME_MS",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT,
            "SYSVAR_BLOCK_HEIGHT",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS,
            "SYSVAR_BLOCK_TIME_MS",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_CHAIN_ID,
            "SYSVAR_CHAIN_ID",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS,
            "SYSVAR_CONTRACT_ADDRESS",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SYSVAR_ENTRYPOINT,
            "SYSVAR_ENTRYPOINT",
        ),
    ] {
        let word = if let Ok(imm8) = u8::try_from(syscall) {
            encoding::wide::encode_sys(instruction::wide::system::SCALL, imm8)
        } else {
            encoding::wide::encode_syscallx(syscall)
        };
        let needle = word.to_le_bytes();
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "expected {label} syscall"
        );
    }
}

#[test]
fn public_context_builtins_reject_invalid_arguments() {
    assert_internal_source_names_rejected(&["sysvar_authority"]);
}
#[test]
fn native_control_and_recovery_builtins_emit_typed_syscalls() {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(include_str!(
            "../../test_sources/116_native_control_and_recov.ko"
        ))
        .expect("compile typed native control and recovery calls");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];
    for (syscall, label) in [
        (
            ivm_abi::syscalls::SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY,
            "SET_ASSET_TRANSFER_AVAILABILITY",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT,
            "SET_ASSET_TRANSFER_DAILY_LIMIT",
        ),
        (
            ivm_abi::syscalls::SYSCALL_SET_ASSET_HOLDING_LIMIT,
            "SET_ASSET_HOLDING_LIMIT",
        ),
        (
            ivm_abi::syscalls::SYSCALL_ACCOUNT_RECOVERY_PROPOSE,
            "ACCOUNT_RECOVERY_PROPOSE",
        ),
        (
            ivm_abi::syscalls::SYSCALL_ACCOUNT_RECOVERY_APPROVE,
            "ACCOUNT_RECOVERY_APPROVE",
        ),
        (
            ivm_abi::syscalls::SYSCALL_ACCOUNT_RECOVERY_CANCEL,
            "ACCOUNT_RECOVERY_CANCEL",
        ),
        (
            ivm_abi::syscalls::SYSCALL_ACCOUNT_RECOVERY_FINALIZE,
            "ACCOUNT_RECOVERY_FINALIZE",
        ),
    ] {
        let needle = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "expected {label} syscall"
        );
    }
}

#[test]
fn create_nfts_for_all_users_builtin_emits_syscall() {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(include_str!(
            "../../test_sources/124_create_nfts_for_all_user.ko"
        ))
        .expect("compile create-for-all-users operation");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_CREATE_NFTS_FOR_ALL_USERS)
            .expect("create-for-all-users syscall fits imm8"),
    )
    .to_le_bytes();
    assert!(
        code.windows(needle.len()).any(|window| window == needle),
        "expected CREATE_NFTS_FOR_ALL_USERS syscall"
    );
}

#[test]
fn runtime_execution_controls_are_not_source_apis() {
    assert_internal_source_names_rejected(&[
        "set_execution_depth",
        "ledger::parameters::set_execution_depth",
    ]);
}

#[test]
fn resolve_account_alias_invalid_literal_emits_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/126_resolve_account_alias_in.ko"),
        "compile malformed builtin alias resolution",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for malformed builtin alias literals",
    );
}

#[test]
fn resolve_account_alias_domain_qualified_builtin_emits_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/127_resolve_account_alias_do.ko"),
        "compile domain-qualified builtin alias resolution",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for domain-qualified builtin",
    );
}

#[test]
fn resolve_account_alias_invalid_domain_qualified_literal_emits_syscall() {
    assert_emits_resolve_account_alias_syscall(
        include_str!("../../test_sources/128_resolve_account_alias_in.ko"),
        "compile malformed domain-qualified builtin alias resolution",
        "expected RESOLVE_ACCOUNT_ALIAS syscall for malformed domain-qualified builtin alias literals",
    );
}
