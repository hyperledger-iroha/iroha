//! Deploy through ordinary signed instructions, then execute against that certified World.
use super::*;
#[path = "contract_artifact.rs"]
mod artifact_kinds;
#[path = "contract_edges.rs"]
mod edges;
#[path = "contract_typed.rs"]
mod typed_guest;
#[path = "contract_write.rs"]
mod writes;
pub(super) use artifact_kinds::{
    decision as artifact_decision, images as grammar_images, verifier_tables,
};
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
pub(super) use typed_guest::{argument_review, capture_fault, typed};
const DS: DataSpaceId = DataSpaceId::UNIVERSAL;
pub(super) fn pointer() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-pointer-state")
}
fn missing_grant() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-no-grant")
}
/// `--contract-hints KIND` deploys the state-reads guest with other complete
/// entry hints: `empty` lists and `read-only` hints on a guest that also SETs
/// under-report its State calls, and `decoy` reads a state it does not declare.
fn hints() -> Option<String> {
    (env::args().nth(2).as_deref() == Some("--contract-hints"))
        .then(|| env::args().nth(3).expect("hint kind"))
}
fn refused_hints() -> bool {
    refusal_message().is_some()
}
/// The InvalidParameter text Rust commits for the first uncovered State call.
pub(super) fn refusal_message() -> Option<String> {
    let (access, number) = match hints().as_deref() {
        Some("empty") => ("StateRead", ivm::syscalls::SYSCALL_STATE_HAS),
        Some("read-only") | Some("wild-read") | Some("branch-skip") => {
            ("StateWrite", ivm::syscalls::SYSCALL_STATE_SET)
        }
        _ => return None,
    };
    Some(format!(
        "invalid contract artifact: entrypoint `run` marks access hints complete but \
         under-reports transitively reachable {access} syscall 0x{number:06x}"
    ))
}
/// `--contract-artifact KIND` deploys one signed artifact shape (see `contract_artifact.rs`).
pub(super) fn artifact_mode() -> bool {
    artifact_kinds::kind().is_some()
}
pub(super) fn selected() -> bool {
    typed()
        || artifact_mode()
        || edges::selected()
        || writes::selected()
        || missing_grant()
        || pointer()
        || hints().is_some()
        || env::args().nth(2).as_deref() == Some("--contract-state")
}
pub(super) fn permission(cfg: &mut TestChainConfig, account: &AccountId) {
    artifact_kinds::genesis(cfg).expect("artifact genesis parameters");
    edges::genesis(cfg, account);
    if let Some(bytes) = writes::output_bytes() {
        use iroha_data_model::parameter::SmartContractParameter;
        cfg.genesis_parameters.push(Parameter::SmartContract(
            SmartContractParameter::MaxOutputBytes(bytes),
        ));
    }
    // A typed capture can also set either governed output ceiling explicitly.
    for (name, bytes) in [
        ("MAKOTO_OUTPUT_BYTES", true),
        ("MAKOTO_OUTPUT_ITEMS", false),
    ] {
        let Some(value) = typed_guest::override_limit(name) else {
            continue;
        };
        use iroha_data_model::parameter::SmartContractParameter;
        cfg.genesis_parameters
            .push(Parameter::SmartContract(if bytes {
                SmartContractParameter::MaxOutputBytes(value)
            } else {
                SmartContractParameter::MaxOutputItems(value)
            }));
    }
    if let Some(items) = typed_guest::item_limit() {
        cfg.genesis_parameters.push(Parameter::SmartContract(
            iroha_data_model::parameter::SmartContractParameter::MaxOutputItems(items),
        ));
    }
    if let Some(value) = typed_guest::override_limit("MAKOTO_MAX_INSTRUCTIONS") {
        cfg.genesis_parameters.push(Parameter::Transaction(
            iroha_data_model::parameter::TransactionParameter::MaxInstructions(value),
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
pub(super) fn seeded() -> bool {
    typed_guest::seeded() || edges::seeded()
}
pub(super) fn seed(
    world: &mut World,
    owner: &AccountId,
    initial: &CertifiedTestChain,
) -> Result<()> {
    if edges::selected() {
        edges::seed(world, owner, initial)
    } else {
        typed_guest::seed(world, owner, initial)
    }
}
/// `abort-tail` and `abort-call` deploy the same bytes; only `abort-call` calls it.
fn abort_tail() -> bool {
    matches!(hints().as_deref(), Some("abort-tail" | "abort-call"))
}
/// Captures that record the decision Rust commits instead of asserting one.
pub(super) fn recorded() -> bool {
    artifact_mode()
        || edges::selected()
        || typed_guest::recorded()
        || hints().as_deref() == Some("abort-call")
}
/// Record a committed rejection; outside artifact captures also keep its IVM fault.
pub(super) fn recorded_decision(
    output: &Path,
    height: impl std::fmt::Display,
    index: usize,
    rejection: iroha_data_model::block::execution_output::TransactionRejectionRef<'_>,
) -> Result<u8> {
    use iroha_data_model::{
        ValidationFail, block::execution_output::TransactionRejectionRef as R,
        transaction::error::TransactionRejectionReason as T,
    };
    if !artifact_mode()
        && let R::Baseline(T::Validation(ValidationFail::IvmFault(fault))) = rejection
    {
        fs::write(
            output.join(format!("fault-{index}.bare")),
            norito::codec::encode_adaptive(fault),
        )?;
    }
    artifact_decision(output, height, rejection)
}
/// Outside artifact captures, a recorded capture writes each decision code.
pub(super) fn record_code(output: &Path, index: usize, code: u8) -> Result<()> {
    if recorded() && !artifact_mode() {
        fs::write(
            output.join(format!("decision-{index}.txt")),
            code.to_string(),
        )?;
    }
    Ok(())
}
fn slot() -> &'static str {
    if typed() && typed_guest::native_slot() {
        "multisig"
    } else {
        writes::slot()
    }
}
fn artifact(pointer: bool) -> Result<Vec<u8>> {
    Ok(artifact_with(pointer, false)?.0)
}
/// With `covering`, a refused hint fixture keeps hints that cover its State
/// calls; the generator verifies that twin to sign a manifest for the refused one.
fn artifact_with(
    pointer: bool,
    covering: bool,
) -> Result<(
    Vec<u8>,
    Vec<iroha_data_model::smart_contract::manifest::EntrypointDescriptor>,
)> {
    use iroha_data_model::smart_contract::{entrypoint::*, manifest::*};
    if edges::selected() {
        return edges::artifact();
    }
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
    let entry = &mut descriptor.entrypoints[0];
    match hints().as_deref() {
        Some("empty") if !covering => entry.read_keys.clear(),
        Some("read-only") if covering => entry.write_keys = vec![format!("state:{}", slot())],
        Some("decoy") => entry.read_keys = vec!["state:decoy".into()],
        Some("wild-read") if covering => entry.write_keys = vec![format!("state:{}", slot())],
        Some("wild-read") => entry.read_keys = vec!["*".into()],
        Some("branch-skip") if covering => entry.write_keys = vec![format!("state:{}", slot())],
        Some("write-covers") => {
            entry.read_keys.clear();
            entry.write_keys = vec![format!("state:{}", slot())];
        }
        Some("wild-write") => {
            entry.read_keys.clear();
            entry.write_keys = vec!["*".into()];
        }
        Some("dup") => {
            entry.read_keys = vec![format!("state:{}", slot()), format!("state:{}", slot())]
        }
        Some("incomplete") => {
            entry.read_keys.clear();
            entry.access_hints_complete = None;
        }
        _ => {}
    }
    let entrypoints = descriptor
        .entrypoints
        .iter()
        .map(ivm::EmbeddedEntrypointDescriptor::to_manifest_descriptor)
        .collect();
    let metadata = ivm::ProgramMetadata {
        max_cycles: if typed() { typed_guest::cycles() } else { 1000 },
        ..Default::default()
    };
    let mut code = metadata.encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, 0);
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
        return Ok((code, entrypoints));
    }
    if writes::selected() {
        writes::append(&mut code, header, literal)?;
        return Ok((code, entrypoints));
    }
    let pad = (4 - (code.len() - header + literal.len()) % 4) % 4;
    code.extend(b"LTLB");
    for n in [1, pad, literal.len()] {
        code.extend((n as u32).to_le_bytes());
    }
    code.extend(24u64.to_le_bytes());
    code.extend(literal);
    code.resize(code.len() + pad, 0);
    code.extend(0x340a0000_u32.to_le_bytes());
    if pointer {
        // Only the original Name is embedded. Both reads consume the StatePath
        // obtained by transporting the typed Name through a nested envelope.
        for word in [
            0x62000000 | ivm::syscalls::SYSCALL_NAME_DECODE,
            0x62000000 | ivm::syscalls::SYSCALL_POINTER_TO_NORITO,
            0x200b0000 | ivm::pointer_abi::PointerType::Name as u32,
            0x62000000 | ivm::syscalls::SYSCALL_POINTER_FROM_NORITO,
            0x62000000 | ivm::syscalls::SYSCALL_STATE_PATH_FROM_NAME,
            0x20080a00, // save the path in r8
        ] {
            code.extend(word.to_le_bytes());
        }
    }
    // Preserve HAS in r5, LEN in r6 and the second presence result in r7 before returning Unit.
    for word in [
        0x62000000 | ivm::syscalls::SYSCALL_STATE_HAS,
        0x20050a00,
        if pointer { 0x200a0800 } else { 0x340a0000 },
        0x62000000 | ivm::syscalls::SYSCALL_STATE_LEN,
        0x20060a00,
        0x20070b00,
    ] {
        code.extend(word.to_le_bytes());
    }
    if matches!(
        hints().as_deref(),
        Some("read-only" | "wild-read" | "wild-write")
    ) {
        // Never executed: Rust refuses the deployment for its uncovered SET.
        code.extend((0x62000000 | ivm::syscalls::SYSCALL_STATE_SET).to_le_bytes());
    }
    if abort_tail() {
        // CONTRACT_ABORT ends reachability; the SET after it is unreachable.
        code.extend((0x60000000 | ivm::syscalls::SYSCALL_CONTRACT_ABORT).to_le_bytes());
        code.extend((0x62000000 | ivm::syscalls::SYSCALL_STATE_SET).to_le_bytes());
    }
    if hints().as_deref() == Some("branch-skip") {
        use ivm_abi::baseline::{encoding::wide as base, instruction::wide as isa};
        code.extend(base::encode_branch(isa::control::BEQ, 0, 0, 2).to_le_bytes());
        code.extend((0x62000000 | ivm::syscalls::SYSCALL_STATE_SET).to_le_bytes());
    }
    for word in [0x310c0000_u32, 0x200a0c00, 0x200b0001, 0x48000100] {
        code.extend(word.to_le_bytes());
    }
    Ok((code, entrypoints))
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
    if artifact_mode() {
        return artifact_kinds::cases(chain, keys, id, output, &account, &address, alias);
    }
    let (code, entrypoints) = artifact_with(pointer, false)?;
    let verified = if refused_hints() {
        // Rust refuses this artifact when the deployment executes. Sign the
        // manifest a covering twin would carry, bound to these bytes and hints.
        let refused = ivm::verify_contract_artifact_with_declared_profile(&code)
            .expect_err("under-reported hints must be refused");
        assert_eq!(Some(refused.to_string()), refusal_message());
        fs::write(output.join("2.refusal.txt"), refused.to_string())?;
        let (twin, _) = artifact_with(pointer, true)?;
        let mut twin = ivm::verify_contract_artifact_with_declared_profile(&twin)
            .map_err(|e| format!("{e:?}"))?;
        twin.code_hash = ivm::contract_code_hash(&code);
        twin.manifest.code_hash = Some(twin.code_hash);
        twin.manifest.entrypoints = Some(entrypoints);
        twin
    } else {
        ivm::verify_contract_artifact_with_declared_profile(&code).map_err(|e| format!("{e:?}"))?
    };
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
        &[if missing_grant() {
            181
        } else if refused_hints() {
            186
        } else {
            1
        }],
        output,
        Round::Fresh,
        100_000,
    )?;
    if missing_grant() || refused_hints() {
        let view = chain.state().world_view();
        assert!(view.contract_instances().get(&address).is_none());
        assert!(view.contract_subject_bindings().get(&address).is_none());
        assert!(view.accounts().get(&address.subject_id()).is_none());
        return Ok(());
    }
    if matches!(
        hints().as_deref(),
        Some("abort-tail" | "write-covers" | "wild-write" | "dup" | "incomplete")
    ) {
        // Verifier probes compare the deployment only.
        let view = chain.state().world_view();
        assert!(view.contract_instances().get(&address).is_some());
        return Ok(());
    }
    deployed_originals(chain, output, &address, &account)?;
    let call = Executable::ContractCall(ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: hash,
        entrypoint: "run".into(),
        arguments: None,
    });
    if typed() {
        return typed_guest::execute(chain, keys, id, output, call, &address);
    }
    if edges::selected() {
        return edges::execute(chain, keys, id, output, call, &address);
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

/// Record the deployed identity, alias and accounts as height-2 originals.
fn deployed_originals(
    chain: &CertifiedTestChain,
    output: &Path,
    address: &ContractAddress,
    account: &AccountId,
) -> Result<()> {
    let view = chain.state().world_view();
    let subject = address.subject_id();
    let active = view
        .contract_subject_bindings()
        .get(address)
        .ok_or("missing deployed identity")?;
    let alias = view
        .contract_alias_bindings()
        .get(address)
        .ok_or("missing deployment alias")?;
    assert_eq!(view.contract_aliases().get(&alias.alias), Some(address));
    assert!(view.accounts().get(&subject).is_some());
    for (name, bare) in [
        ("subject-binding", norito::codec::encode_adaptive(active)),
        ("alias-binding", norito::codec::encode_adaptive(alias)),
        ("subject", norito::codec::encode_adaptive(&subject)),
        ("address", norito::codec::encode_adaptive(address)),
        ("owner", norito::codec::encode_adaptive(account)),
        (
            "owner-account",
            norito::codec::encode_adaptive(view.accounts().get(account).ok_or("missing owner")?),
        ),
        (
            "subject-account",
            norito::codec::encode_adaptive(view.accounts().get(&subject).ok_or("missing subject")?),
        ),
    ] {
        fs::write(output.join(format!("2.{name}.bare")), bare)?;
    }
    Ok(())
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
