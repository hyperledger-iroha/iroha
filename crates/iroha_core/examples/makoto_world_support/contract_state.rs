//! Deploy through ordinary signed instructions, then execute against that certified World.
use super::*;
use ivm_abi::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory},
};
#[path = "contract_grammar.rs"]
pub(super) mod grammar;
#[path = "contract_typed.rs"]
mod typed_guest;
#[path = "contract_write.rs"]
mod writes;
use iroha_data_model::{
    alias_setup::ResolvedAccountAliasV1,
    isi::smart_contract_code::{
        CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
    },
    smart_contract::{ContractAddress, ContractAlias, ContractArtifactId},
    transaction::executable::ContractInvocation,
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanManageAccountAlias,
};
use iroha_model_base::topology::DataSpaceId;
use std::num::NonZeroU64;
pub(super) use typed_guest::{argument_review, capture_fault, seed, seeded, typed};
const DS: DataSpaceId = DataSpaceId::UNIVERSAL;
pub(super) fn pointer() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-pointer-state")
}
fn missing_grant() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-no-grant")
}
pub(super) fn selected() -> bool {
    typed()
        || writes::selected()
        || missing_grant()
        || pointer()
        || env::args().nth(2).as_deref() == Some("--contract-state")
}
pub(super) fn permission(cfg: &mut TestChainConfig, account: &AccountId) {
    if let Some(bytes) = writes::output_bytes() {
        use iroha_data_model::parameter::SmartContractParameter;
        cfg.genesis_parameters.push(Parameter::SmartContract(
            SmartContractParameter::MaxOutputBytes(bytes),
        ));
    }
    if let Some(items) = typed_guest::item_limit() {
        cfg.genesis_parameters.push(Parameter::SmartContract(
            iroha_data_model::parameter::SmartContractParameter::MaxOutputItems(items),
        ));
    }
    if missing_grant() {
        return;
    }
    let alias = ResolvedAccountAliasV1::new("state_probe@universal".parse().unwrap(), DS);
    cfg.genesis_instructions.push(
        Grant::account_permission(
            CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Alias(alias),
            },
            account.clone(),
        )
        .into(),
    );
}
fn slot() -> &'static str {
    if typed() && typed_guest::native_slot() {
        "multisig"
    } else {
        writes::slot()
    }
}
fn artifact(pointer: bool) -> Result<Vec<u8>> {
    use iroha_data_model::smart_contract::{entrypoint::*, manifest::*};
    let mut descriptor = ivm::EmbeddedContractInterfaceV1 {
        events: vec![],
        enum_types: vec![],
        permissions: vec![],
        callables: vec![ivm::call::EmbeddedCallableV1 {
            entry_pc: 0,
            frame_bytes: 0,
            arguments: ivm::call::CallSchemaV1::empty(),
            results: ivm::call::CallSchemaV1::unit(),
        }],
        seiyaku_name: "StateProbe".into(),
        compiler_fingerprint: "world-read-test".into(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: vec![],
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "run".into(),
            kind: EntryPointKind::Kotoage,
            params: vec![],
            argument_schema: None,
            return_type: Some("()".into()),
            return_schema: Some(EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Unit],
            }),
            authorization: EntrypointAuthorizationV1::Anyone,
            read_keys: vec![format!("state:{}", slot())],
            write_keys: if writes::selected()
                || (typed() && (!typed_guest::map() || typed_guest::map_write()))
            {
                vec![format!("state:{}", slot())]
            } else {
                vec![]
            },
            access_hints_complete: Some(true),
            access_hints_skipped: vec![],
            triggers: vec![],
            entry_pc: 0,
        }],
        error_messages: vec![],
        error_types: vec![],
        states: vec![ivm::EmbeddedStateDescriptor {
            name: slot().into(),
            ty: if typed() {
                typed_guest::declaration()?
            } else {
                ivm::EmbeddedStateType::Bool
            },
        }],
    };
    if typed_guest::argument_guest() {
        let schema = typed_guest::argument_schema();
        descriptor.callables[0].arguments =
            ivm::call::CallSchemaV1::from_entrypoint_arguments(&schema)
                .ok_or("invalid test argument schema")?;
        let entry = &mut descriptor.entrypoints[0];
        entry.params = vec![EntrypointParamDescriptor {
            name: "approved".into(),
            type_name: "bool".into(),
        }];
        entry.argument_schema = Some(schema);
        entry.read_keys.clear();
        entry.write_keys.clear();
        descriptor.states.clear();
    }
    for name in typed_guest::general_names().into_iter().skip(1) {
        let hint = format!("state:{name}");
        descriptor.states.push(ivm::EmbeddedStateDescriptor {
            name,
            ty: typed_guest::declaration()?,
        });
        if !typed_guest::narrow_hints() {
            descriptor.entrypoints[0].read_keys.push(hint.clone());
            descriptor.entrypoints[0].write_keys.push(hint);
        }
    }
    let mut metadata = ivm::ProgramMetadata::default();
    if typed() && typed_guest::cycle_limit_case() {
        // Only a ZK trace has a cycle bound. Bind the same feature in CNTR.
        metadata.mode = ivm::ivm_mode::ZK;
        metadata.max_cycles = 14;
        descriptor.features_bitmap = ivm::CONTRACT_FEATURE_BIT_ZK;
    }
    let mut code = metadata.encode();
    let header = code.len();
    code.extend(descriptor.encode_section());
    let payload = if pointer {
        let name: iroha_model_base::name::Name = slot().parse()?;
        ivm_abi::codec::encode_canonical_norito(&name)?
    } else {
        let path: iroha_model_base::state_path::StatePath = slot().parse()?;
        ivm_abi::codec::encode_canonical_norito(&path)?
    };
    let literal =
        ivm::pointer_abi::encode_tlv(ivm::pointer_abi::PointerType::NoritoBytes, &payload)?;
    if typed() {
        typed_guest::append(&mut code, header, literal)?;
        return Ok(code);
    }
    if writes::selected() {
        writes::append(&mut code, header, literal)?;
        return Ok(code);
    }
    let pad = (4 - (code.len() - header + literal.len()) % 4) % 4;
    code.extend(b"LTLB");
    for n in [1, pad, literal.len()] {
        code.extend((n as u32).to_le_bytes());
    }
    code.extend(24u64.to_le_bytes());
    code.extend(literal);
    code.resize(code.len() + pad, 0);
    code.extend(wide::encode_literal(memory::LDLIT, 10, 0).to_le_bytes());
    if pointer {
        // Only the original Name is embedded. Both reads consume the StatePath
        // obtained by transporting the typed Name through a nested envelope.
        for word in [
            wide::encode_scall(ivm::syscalls::SYSCALL_NAME_DECODE),
            wide::encode_scall(ivm::syscalls::SYSCALL_POINTER_TO_NORITO),
            wide::encode_ri(
                arithmetic::ADDI,
                11,
                0,
                ivm::pointer_abi::PointerType::Name as i16,
            ),
            wide::encode_scall(ivm::syscalls::SYSCALL_POINTER_FROM_NORITO),
            wide::encode_scall(ivm::syscalls::SYSCALL_STATE_PATH_FROM_NAME),
            wide::encode_ri(arithmetic::ADDI, 8, 10, 0), // save the path in r8
        ] {
            code.extend(word.to_le_bytes());
        }
    }
    // Preserve HAS in r5, LEN in r6 and the second presence result in r7 before returning Unit.
    for word in [
        wide::encode_scall(ivm::syscalls::SYSCALL_STATE_HAS),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        if pointer {
            wide::encode_ri(arithmetic::ADDI, 10, 8, 0)
        } else {
            wide::encode_literal(memory::LDLIT, 10, 0)
        },
        wide::encode_scall(ivm::syscalls::SYSCALL_STATE_LEN),
        wide::encode_ri(arithmetic::ADDI, 6, 10, 0),
        wide::encode_ri(arithmetic::ADDI, 7, 11, 0),
        wide::encode_store(memory::STORE64, 12, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ] {
        code.extend(word.to_le_bytes());
    }
    Ok(code)
}
pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
    pointer: bool,
) -> Result<()> {
    {
        let view = chain.state().world_view();
        let slot = view.consensus_schedule().ready(2)?;
        let epoch = &slot.epoch;
        let key = slot.height_config()?.epoch.id;
        let layout = epoch.da_layout;
        let roster: Vec<_> = epoch.committee.iter().map(|row| norito::json!({
            "key": (hex(row.validator.public_key().to_bytes().1)), "pop": (hex(&row.proof_of_possession))
        })).collect();
        let anchor = norito::json!({
            "epoch": (key.epoch), "context": (hex(key.context.as_bytes())), "first": 2, "last": (epoch.authorization.last_height),
            "layout": {"chunk_size": (layout.chunk_size_bytes), "data_shards": (layout.data_shards),
                "parity_shards": (layout.parity_shards), "max_payload": (layout.max_payload_size_bytes),
                "max_chunks": (layout.max_chunk_count)},
            "roster": roster
        });
        fs::write(output.join("epoch.json"), norito::json::to_string(&anchor)?)?;
    }
    let account = AccountId::new(keys[0].public_key().clone());
    let address = ContractAddress::derive(&chain.network_id(), &account, 0, DS)?;
    let alias = ContractAlias::from_components("state_probe", None, "universal")?;
    let code = artifact(pointer)?;
    let verified =
        ivm::verify_contract_artifact_with_declared_profile(&code).map_err(|e| format!("{e:?}"))?;
    let hash = verified.code_hash;
    let artifact_id = ContractArtifactId::new(DS, hash);
    let budget = iroha_allocation::AllocationBudget::new(10_485_760);
    let _reserve = budget.try_reserve_bytes(8_388_608)?;
    let ctx = norito::core::DecodeBudgetContext::try_new_owned(
        norito::DecodeLimits::new(16_384, 1_048_576, 16_384, 8_388_608, 256),
        &budget,
    )?;
    let manifest = verified.manifest.try_signed(&ctx, 1_048_576, &keys[0])?;
    fs::write(
        output.join("2.code.bare"),
        norito::codec::encode_adaptive(&code),
    )?;
    fs::write(
        output.join("2.manifest.bare"),
        norito::codec::encode_adaptive(&manifest),
    )?;
    fs::write(
        output.join("2.signing.nrt"),
        manifest.signature_payload_bytes(&ctx, 1_048_576)?,
    )?;
    fs::write(
        output.join("2.artifact.bare"),
        norito::codec::encode_adaptive(&artifact_id),
    )?;
    if writes::selected() {
        let provenance = manifest
            .provenance
            .as_ref()
            .ok_or("missing manifest provenance")?;
        fs::write(output.join("2.signer"), provenance.signer.to_bytes().1)?;
        fs::write(output.join("2.signature"), provenance.signature.payload())?;
    }
    let deploy = vec![
        RegisterSmartContractBytes {
            artifact_id: artifact_id.clone(),
            code,
        }
        .into(),
        RegisterSmartContractCode {
            artifact_id,
            manifest,
        }
        .into(),
        CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address: address.clone(),
            code_hash: hash,
            contract_alias: alias,
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        }
        .into(),
    ];
    capture_height(
        chain,
        keys,
        id,
        &[deploy],
        &[if missing_grant() { 181 } else { 1 }],
        output,
        Round::Fresh,
        100_000,
    )?;
    if missing_grant() {
        let view = chain.state().world_view();
        assert!(view.contract_instances().get(&address).is_none());
        assert!(view.contract_subject_bindings().get(&address).is_none());
        assert!(view.accounts().get(&address.subject_id()).is_none());
        return Ok(());
    }
    {
        let view = chain.state().world_view();
        let subject = address.subject_id();
        let active = view
            .contract_subject_bindings()
            .get(&address)
            .ok_or("missing deployed identity")?;
        let alias = view
            .contract_alias_bindings()
            .get(&address)
            .ok_or("missing deployment alias")?;
        assert_eq!(view.contract_aliases().get(&alias.alias), Some(&address));
        assert!(view.accounts().get(&subject).is_some());
        for (name, bare) in [
            ("subject-binding", norito::codec::encode_adaptive(active)),
            ("alias-binding", norito::codec::encode_adaptive(alias)),
            ("subject", norito::codec::encode_adaptive(&subject)),
            ("address", norito::codec::encode_adaptive(&address)),
            ("owner", norito::codec::encode_adaptive(&account)),
            (
                "owner-account",
                norito::codec::encode_adaptive(
                    view.accounts().get(&account).ok_or("missing owner")?,
                ),
            ),
            (
                "subject-account",
                norito::codec::encode_adaptive(
                    view.accounts().get(&subject).ok_or("missing subject")?,
                ),
            ),
        ] {
            fs::write(output.join(format!("2.{name}.bare")), bare)?;
        }
    }
    let call = Executable::ContractCall(ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: hash,
        entrypoint: "run".into(),
        arguments: None,
    });
    if typed() {
        return typed_guest::execute(chain, keys, id, output, call, &address);
    }
    if writes::selected() {
        return writes::execute(chain, keys, id, output, call, &address);
    }
    capture_executables(
        chain,
        keys,
        id,
        id,
        [(
            &keys[0],
            call.clone(),
            NonZeroU64::new(if pointer { 80_000 } else { 1000 }),
        )]
        .into_iter(),
        &[1],
        &output.join("fresh-height-3"),
        Round::Fresh,
        100_000,
    )?;
    capture_executables(
        chain,
        keys,
        id,
        id,
        [(&keys[0], call, NonZeroU64::new(100))].into_iter(),
        &[180],
        &output.join("fresh-height-4"),
        Round::Fresh,
        100_000,
    )
}

pub(super) fn fault_code() -> u8 {
    if writes::output_refused() {
        190
    } else if writes::reserved() {
        182
    } else {
        180
    }
}

pub(super) fn expected_fault(
    fault: &iroha_data_model::executor::fault::IvmFaultV1,
) -> Result<bool> {
    use iroha_data_model::executor::fault::*;
    // The short budget stops before NAME_DECODE in the transport variant.
    // The original direct-path guest reaches the later STATE_LEN instead.
    let pointer = pointer();
    let kind = if writes::output_refused() {
        IvmFaultKindV1::HostOutputBytesExceeded
    } else if writes::reserved() {
        IvmFaultKindV1::PermissionDenied
    } else {
        IvmFaultKindV1::OutOfGas
    };
    let pc_offset = if writes::reserved() {
        16 // DEL follows the successful read of a native-owned key.
    } else if writes::selected() {
        writes::SET_PC
    } else if pointer {
        4
    } else {
        16
    };
    Ok(fault.kind == kind
        && fault.site.code_hash == ivm::contract_code_hash(&artifact(pointer)?)
        && fault.site.selector == IvmInvocationSelectorV1::Entrypoint(0)
        && fault.site.position == IvmFaultPositionV1::Execute { pc_offset })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm::{IvmProfileId, ProgramMetadata, syscalls::*};

    #[test]
    fn state_reads_use_the_canonical_call_sequence() {
        for pointer in [false, true] {
            let code = artifact(pointer).expect("build read fixture");
            let verified = ivm::verify_contract_artifact(&code).expect("admit read fixture");
            assert_eq!(verified.profile, IvmProfileId::C10_ABI_V1);
            assert_eq!(verified.metadata.max_cycles, 0);
            let calls = code[verified.code_offset..]
                .chunks_exact(4)
                .filter_map(|bytes| {
                    ivm_abi::instruction::wide::decoded_syscall_number(u32::from_le_bytes(
                        bytes.try_into().unwrap(),
                    ))
                })
                .collect::<Vec<_>>();
            let mut expected = Vec::new();
            if pointer {
                expected.extend([
                    SYSCALL_NAME_DECODE,
                    SYSCALL_POINTER_TO_NORITO,
                    SYSCALL_POINTER_FROM_NORITO,
                    SYSCALL_STATE_PATH_FROM_NAME,
                ]);
            }
            expected.extend([SYSCALL_STATE_HAS, SYSCALL_STATE_LEN]);
            assert_eq!(calls, expected);
        }
    }

    #[test]
    fn state_write_keeps_the_fault_site_on_the_set_instruction() {
        let mut code = ProgramMetadata::default().encode();
        let header = code.len();
        let path: iroha_model_base::state_path::StatePath = "balance".parse().unwrap();
        let literal = ivm::pointer_abi::encode_tlv(
            ivm::pointer_abi::PointerType::NoritoBytes,
            &ivm_abi::codec::encode_canonical_norito(&path).unwrap(),
        )
        .unwrap();
        writes::append(&mut code, header, literal).unwrap();
        let parsed = ProgramMetadata::parse(&code).unwrap();
        let pc = parsed.code_offset + usize::try_from(writes::SET_PC).unwrap();
        assert_eq!(
            &code[pc..pc + 4],
            &wide::encode_scall(SYSCALL_STATE_SET).to_le_bytes()
        );
        for bytes in code[parsed.code_offset..].chunks_exact(4) {
            ivm_abi::instruction::wide::validate_word(u32::from_le_bytes(
                bytes.try_into().unwrap(),
            ))
            .unwrap();
        }
    }
}
