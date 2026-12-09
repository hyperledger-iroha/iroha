//! Deploy one signed artifact shape and record the result Rust commits.
//! Pass --contract-artifact KIND. Each KIND changes one rule of a minimal
//! Unit guest: a verifier refusal, an admitted control-flow guest or malformed
//! signed content. The capture records the dry-run instruction index, the
//! committed rejection (`2.refusal.txt`), its gas and the decision. An
//! admitted deployment is followed by one call of its entrypoint at height 3.
use super::*;
#[path = "contract_grammar.rs"]
mod grammar;
pub(crate) use grammar::images;
use iroha_data_model::smart_contract::{entrypoint::*, manifest::*};
use ivm::call::{CallSchemaV1, EmbeddedCallableV1};
use ivm_abi::baseline::{
    encoding::wide as enc,
    instruction::wide::{arithmetic::ADDI, control, memory::LDLIT},
};

pub(super) fn kind() -> Option<String> {
    (env::args().nth(2).as_deref() == Some("--contract-artifact"))
        .then(|| env::args().nth(3).expect("artifact kind"))
}

/// Store a Unit result through the frame pointer and return through r1.
const UNIT_RETURN: [u32; 4] = [0x310c0000, 0x200a0c00, 0x200b0001, 0x48000100];
const RETURN: u32 = 0x48000100;
const fn addi(rd: u8, rs: u8, imm: i8) -> u32 {
    enc::encode_ri(ADDI, rd, rs, imm)
}
const fn call(offset_words: i16) -> u32 {
    enc::encode_jump(control::JAL, 1, offset_words)
}

struct Shape {
    code: Vec<u8>,
    entrypoints: Vec<EntrypointDescriptor>,
    entry: String,
    argument: Option<Vec<u8>>,
}

fn entrypoint(name: &str, pc: u64) -> ivm::EmbeddedEntrypointDescriptor {
    ivm::EmbeddedEntrypointDescriptor {
        name: name.into(),
        kind: EntryPointKind::Kotoage,
        params: vec![],
        argument_schema: None,
        return_type: Some("()".into()),
        return_schema: Some(EntrypointValueTypeV1 {
            nodes: vec![EntrypointValueTypeNodeV1::Unit],
        }),
        authorization: EntrypointAuthorizationV1::Anyone,
        read_keys: vec![],
        write_keys: vec![],
        access_hints_complete: Some(true),
        access_hints_skipped: vec![],
        triggers: vec![],
        entry_pc: pc,
    }
}

fn callable(pc: u64) -> EmbeddedCallableV1 {
    EmbeddedCallableV1 {
        entry_pc: pc,
        frame_bytes: 0,
        arguments: CallSchemaV1::empty(),
        results: CallSchemaV1::unit(),
    }
}

fn interface(
    entrypoints: Vec<ivm::EmbeddedEntrypointDescriptor>,
    callables: Vec<EmbeddedCallableV1>,
) -> ivm::EmbeddedContractInterfaceV1 {
    ivm::EmbeddedContractInterfaceV1 {
        events: vec![],
        enum_types: vec![],
        permissions: vec![],
        callables,
        seiyaku_name: "ArtifactProbe".into(),
        compiler_fingerprint: "artifact-shape-test".into(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: vec![],
        entrypoints,
        error_messages: vec![],
        error_types: vec![],
        states: vec![],
    }
}

fn argument_schema() -> EntrypointArgumentSchemaV1 {
    EntrypointArgumentSchemaV1 {
        fields: vec![EntrypointArgumentFieldV1 {
            name: "approved".into(),
            ty: EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Bool)],
            },
        }],
    }
}

/// One indexed literal-table section. `pad_field` and `pad_bytes` replace the
/// canonical padding, `count` and `extra_len` change the header fields.
struct Literal {
    count: u32,
    pad_field: Option<u32>,
    pad_bytes: Option<Vec<u8>>,
    extra_len: u32,
    corrupt: bool,
}
impl Literal {
    const VALID: Self = Self {
        count: 1,
        pad_field: None,
        pad_bytes: None,
        extra_len: 0,
        corrupt: false,
    };
    fn encode(&self, prefix: usize) -> Result<Vec<u8>> {
        // Pick an opaque payload whose canonical padding is two bytes.
        let mut payload = vec![0x6d_u8];
        let literal = loop {
            let literal =
                ivm::pointer_abi::encode_tlv(ivm::pointer_abi::PointerType::NoritoBytes, &payload)?;
            if (prefix + 24 + literal.len()) % 4 == 2 {
                break literal;
            }
            payload.push(0x6d);
        };
        let pad = 2;
        let mut literal = literal;
        if self.corrupt {
            *literal.last_mut().ok_or("empty literal")? ^= 1;
        }
        let bytes = self.pad_bytes.clone().unwrap_or(vec![0; pad]);
        let mut section = b"LTLB".to_vec();
        for n in [
            self.count,
            self.pad_field.unwrap_or(pad as u32),
            literal.len() as u32 + self.extra_len,
        ] {
            section.extend(n.to_le_bytes());
        }
        section.extend(24u64.to_le_bytes());
        section.extend(literal);
        section.extend(bytes);
        Ok(section)
    }
}

#[derive(Default)]
struct Parts {
    max_cycles: Option<u64>,
    vector: u8,
    debug: bool,
    literal: Option<Literal>,
    truncated_literal: bool,
}

fn assemble(
    descriptor: &ivm::EmbeddedContractInterfaceV1,
    parts: &Parts,
    words: &[u32],
) -> Result<Vec<u8>> {
    let metadata = ivm::ProgramMetadata {
        max_cycles: parts.max_cycles.unwrap_or(1000),
        ..Default::default()
    };
    let mut code = metadata.encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, parts.vector);
    let header = code.len();
    code.extend(descriptor.encode_section());
    if parts.debug {
        code.extend(
            ivm::EmbeddedContractDebugInfoV1 {
                source_map: vec![],
                budget_report: vec![],
            }
            .encode_section(),
        );
    }
    if parts.truncated_literal {
        code.extend(b"LTLB");
        code.extend(1u32.to_le_bytes());
        return Ok(code);
    }
    if let Some(literal) = &parts.literal {
        let section = literal.encode(code.len() - header)?;
        code.extend(section);
    }
    for word in words {
        code.extend(word.to_le_bytes());
    }
    Ok(code)
}

fn manifest_entrypoints(
    descriptor: &ivm::EmbeddedContractInterfaceV1,
) -> Vec<EntrypointDescriptor> {
    descriptor
        .entrypoints
        .iter()
        .map(ivm::EmbeddedEntrypointDescriptor::to_manifest_descriptor)
        .collect()
}

fn shape(kind: &str) -> Result<Shape> {
    shape_with(kind, true)
}

/// `probes` applies the MAKOTO_ARTIFACT_CYCLES and MAKOTO_ARTIFACT_STATE_READ
/// overrides; the signed twin of a refused image is built without them.
fn shape_with(kind: &str, probes: bool) -> Result<Shape> {
    // `grammar-N` deploys enumerated grammar image N (MAKOTO_GRAMMAR_WIDE as
    // when the images were written).
    if let Some(index) = kind.strip_prefix("grammar-") {
        let (code, entrypoints) = grammar::shape_of(index.parse()?)?;
        return Ok(Shape {
            code,
            entrypoints,
            entry: "run".to_owned(),
            argument: None,
        });
    }
    let mut entries = vec![entrypoint("run", 0)];
    let mut callables = vec![callable(0)];
    let mut parts = Parts::default();
    let mut words = UNIT_RETURN.to_vec();
    let mut entry = "run".to_owned();
    let mut argument = None;
    let mut fingerprint = None;
    match kind {
        "base" | "code-cap" | "manifest-mismatch" | "truncated" | "truncated-header"
        | "misaligned" | "oversized" => {}
        "max-cycles" => parts.max_cycles = Some(1_000_001),
        "max-cycles-zero" => parts.max_cycles = Some(0),
        "header-limits" => {
            parts.max_cycles = Some(1_000_000);
            parts.vector = 64;
        }
        "vector-65" => parts.vector = 65,
        "bad-opcode" => words.push(0xff00_0000),
        "indirect-jump" => words.push(enc::encode_rr(control::JR, 0, 1, 0)),
        "branch-target" => words.insert(0, enc::encode_branch(control::BEQ, 0, 0, 100)),
        "fall-off-end" => words = vec![addi(5, 0, 1)],
        "koto-test-syscall" => words.insert(
            0,
            enc::encode_syscallx(ivm_abi::syscalls::SYSCALL_KOTO_TEST_ACTOR_ACCOUNT),
        ),
        "ltlb-valid" | "ltlb-tlv" | "ltlb-index" | "ltlb-count" | "ltlb-padding"
        | "ltlb-pad-bytes" | "ltlb-length" => {
            let mut literal = Literal::VALID;
            match kind {
                "ltlb-tlv" => literal.corrupt = true,
                "ltlb-count" => literal.count = 65_537,
                "ltlb-padding" => {
                    literal.pad_field = Some(3);
                    literal.pad_bytes = Some(vec![0; 3]);
                }
                "ltlb-pad-bytes" => literal.pad_bytes = Some(vec![1, 0]),
                "ltlb-length" => literal.extra_len = 4096,
                _ => {}
            }
            parts.literal = Some(literal);
            let index = u16::from(kind == "ltlb-index");
            words.insert(0, enc::encode_literal(LDLIT, 10, index));
        }
        "ltlb-header" => parts.truncated_literal = true,
        "dbg1" => parts.debug = true,
        "blank-fingerprint" => fingerprint = Some("   "),
        "callables-extra" => callables.push(callable(8)),
        "callable-types" => callables[0].arguments = CallSchemaV1::unit(),
        // The V1 table-call convention: run opens a 32-byte frame holding its
        // return address, its result base and the helper's one-word result
        // table, calls the Unit helper at pc 60, then returns its own Unit.
        "call-return" => {
            use ivm_abi::baseline::instruction::wide::memory::{LOAD64, STORE64};
            words = vec![
                addi(31, 31, -32),
                enc::encode_store(STORE64, 31, 1, 0),
                enc::encode_store(STORE64, 31, 12, 8),
                addi(10, 0, 0),
                addi(11, 0, 0),
                addi(12, 31, 16),
                addi(13, 0, 1),
                call(8),
                enc::encode_load(LOAD64, 12, 31, 8),
                enc::encode_store(STORE64, 12, 0, 0),
                addi(10, 12, 0),
                addi(11, 0, 1),
                enc::encode_load(LOAD64, 1, 31, 0),
                addi(31, 31, 32),
                RETURN,
                addi(5, 0, 7),
            ];
            words.extend(UNIT_RETURN);
            callables[0].frame_bytes = 32;
            callables.push(callable(60));
        }
        // The helper at pc 28 calls itself from pc 32 before returning.
        "recursion" => {
            words = vec![addi(9, 1, 0), call(6), addi(1, 9, 0)];
            words.extend(UNIT_RETURN);
            words.extend([addi(5, 0, 7), call(-1), RETURN]);
            callables.push(callable(28));
        }
        // run calls the helper at pc 16, then jumps into the helper body at pc 20.
        "shared-flow" => {
            words = vec![
                addi(9, 1, 0),
                call(3),
                addi(1, 9, 0),
                enc::encode_offset24(control::JMP, 2),
                addi(5, 0, 7),
            ];
            words.extend(UNIT_RETURN);
            callables.push(callable(16));
        }
        // run directly calls the second entrypoint at pc 28.
        "entry-reaches-entry" => {
            words = vec![addi(9, 1, 0), call(6), addi(1, 9, 0)];
            words.extend(UNIT_RETURN);
            words.extend(UNIT_RETURN);
            entries.push(entrypoint("other", 28));
            callables.push(callable(28));
        }
        "forward-branch" => {
            words = vec![
                addi(5, 0, 1),
                enc::encode_branch(control::BNE, 5, 0, 2),
                addi(6, 0, 9),
            ];
            words.extend(UNIT_RETURN);
        }
        "backward-loop" => {
            words = vec![
                addi(5, 0, 3),
                addi(5, 5, -1),
                enc::encode_branch(control::BNE, 5, 0, -1),
            ];
            words.extend(UNIT_RETURN);
        }
        "entry-63" | "entry-64" | "entry-65" => {
            let length: usize = kind[6..].parse()?;
            entry = format!("entry_{}", "x".repeat(length - 6));
            entries[0].name = entry.clone();
        }
        "arg-valid" | "arg-truncated" | "arg-trailing" | "arg-oversized" => {
            let schema = argument_schema();
            callables[0].arguments = CallSchemaV1::from_entrypoint_arguments(&schema)
                .ok_or("invalid test argument schema")?;
            entries[0].params = vec![EntrypointParamDescriptor {
                name: "approved".into(),
                type_name: "bool".into(),
            }];
            entries[0].argument_schema = Some(schema.clone());
            let mut record = ivm_abi::arguments::encode_argument_record_from_json(
                &schema,
                &iroha_primitives::json::Json::new(norito::json!({"approved": true})),
            )?;
            match kind {
                "arg-truncated" => {
                    record.pop();
                }
                "arg-trailing" => record.push(0),
                "arg-oversized" => record.resize(
                    iroha_data_model::transaction::executable::MAX_CONTRACT_ARGUMENT_RECORD_BYTES
                        + 1,
                    0,
                ),
                _ => {}
            }
            argument = Some(record);
        }
        other => return Err(format!("unknown artifact kind {other}").into()),
    }
    // Verifier probes: any kind can carry another max_cycles or an uncovered
    // State read under its complete empty hints.
    if let Ok(value) = env::var("MAKOTO_ARTIFACT_CYCLES")
        && probes
    {
        parts.max_cycles = Some(value.parse()?);
    }
    if env::var("MAKOTO_ARTIFACT_STATE_READ").is_ok() && probes {
        words.insert(
            0,
            enc::encode_syscallx(ivm_abi::syscalls::SYSCALL_STATE_GET),
        );
    }
    let mut descriptor = interface(entries, callables);
    if let Some(fingerprint) = fingerprint {
        descriptor.compiler_fingerprint = fingerprint.into();
    }
    let mut code = assemble(&descriptor, &parts, &words)?;
    match kind {
        // Cut inside the CNTR frame, or inside the fixed header.
        "truncated" => code.truncate(ivm::baseline::HEADER_SIZE + 24),
        "truncated-header" => code.truncate(30),
        "misaligned" => code.extend([0, 0]),
        "oversized" => {
            let image = ivm_abi::metadata::MAX_PROGRAM_IMAGE_BYTES_V1 + 4;
            while code.len() < ivm::baseline::HEADER_SIZE + image {
                code.extend(RETURN.to_le_bytes());
            }
        }
        _ => {}
    }
    Ok(Shape {
        code,
        entrypoints: manifest_entrypoints(&descriptor),
        entry,
        argument,
    })
}

/// The governed code cap for `code-cap` is one byte below its artifact.
/// MAKOTO_ARTIFACT_CAP=DELTA sets the cap to the artifact length plus DELTA
/// for any kind. With MAKOTO_ARTIFACT_CAP_BLOCK, genesis carries the value of
/// the opposite verdict and a SetParameter block at height 2 sets the tested
/// cap; the deployment is then captured at height 3.
fn cap_override() -> Result<Option<(i64, bool)>> {
    let Ok(delta) = env::var("MAKOTO_ARTIFACT_CAP") else {
        return Ok(None);
    };
    Ok(Some((
        delta.parse()?,
        env::var("MAKOTO_ARTIFACT_CAP_BLOCK").is_ok(),
    )))
}

pub(super) fn genesis(cfg: &mut TestChainConfig, account: &AccountId) -> Result<()> {
    let Some(kind) = kind() else {
        return Ok(());
    };
    use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
    let cap = match (kind.as_str(), cap_override()?) {
        (_, Some((delta, late))) => {
            let length = shape(&kind)?.code.len() as i64;
            if late {
                cfg.genesis_instructions.push(
                    iroha_data_model::isi::Grant::account_permission(
                        iroha_executor_data_model::permission::parameter::CanSetParameters,
                        account.clone(),
                    )
                    .into(),
                );
                (if delta >= 0 { length - 1 } else { length }) as u64
            } else {
                (length + delta) as u64
            }
        }
        ("code-cap", None) => shape("code-cap")?.code.len() as u64 - 1,
        _ => return Ok(()),
    };
    cfg.genesis_parameters
        .push(Parameter::Custom(CustomParameter::new(
            CustomParameterId("max_contract_code_bytes".parse()?),
            iroha_primitives::json::Json::new(cap),
        )));
    Ok(())
}

/// Classify a committed rejection and record its full variant and text.
pub(crate) fn decision(
    output: &Path,
    height: impl std::fmt::Display,
    rejection: iroha_data_model::block::execution_output::TransactionRejectionRef<'_>,
) -> Result<u8> {
    use iroha_data_model::{
        ValidationFail as V,
        block::execution_output::TransactionRejectionRef as R,
        executor::fault::IvmFaultKindV1 as F,
        isi::error::{InstructionExecutionError as I, InvalidParameterError as P},
        transaction::error::TransactionRejectionReason as T,
    };
    let (code, text) = match rejection {
        R::Baseline(T::Validation(V::InstructionFailed(I::InvalidParameter(
            P::SmartContract(text),
        )))) => (186, text.to_string()),
        R::Baseline(T::Validation(V::InstructionFailed(I::InvariantViolation(text)))) => {
            (187, format!("{text}"))
        }
        R::Baseline(T::Validation(V::IvmFault(fault))) => (
            match fault.kind {
                F::OutOfGas => 180,
                F::PermissionDenied => 182,
                F::HostOutputItemsExceeded => 184,
                _ => 183,
            },
            format!("{fault:?}"),
        ),
        R::Baseline(T::Validation(V::NotPermitted(text))) => (188, format!("{text}")),
        R::Baseline(T::Validation(V::InstructionFailed(error))) => (189, format!("{error:?}")),
        other => (191, format!("{other:?}")),
    };
    fs::write(
        output.join(format!("{height}.refusal.txt")),
        format!("{rejection:?}\n{text}\n"),
    )?;
    Ok(code)
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
    account: &AccountId,
    address: &ContractAddress,
    alias: ContractAlias,
) -> Result<()> {
    let kind = kind().ok_or("artifact kind")?;
    let built = shape(&kind)?;
    fs::write(output.join("2.kind.txt"), &kind)?;
    let code = built.code;
    let offline = ivm::verify_contract_artifact_with_declared_profile(&code);
    fs::write(
        output.join("2.offline.txt"),
        match &offline {
            Ok(_) => "admitted".to_owned(),
            Err(error) => error.to_string(),
        },
    )?;
    let mut verified = match offline {
        Ok(verified) => verified,
        Err(_) => {
            // Sign the manifest the base guest carries, bound to these bytes.
            // A grammar image's twin is the grammar's own base image (index 0).
            let base = if kind.starts_with("grammar-") {
                shape_with("grammar-0", false)?
            } else {
                shape_with("base", false)?
            };
            let mut twin = ivm::verify_contract_artifact_with_declared_profile(&base.code)
                .map_err(|e| format!("{e:?}"))?;
            twin.code_hash = ivm::contract_code_hash(&code);
            twin.manifest.code_hash = Some(twin.code_hash);
            twin.manifest.entrypoints = Some(built.entrypoints.clone());
            twin
        }
    };
    if kind == "manifest-mismatch" {
        // The signed manifest differs from the one the artifact derives.
        verified.manifest.compiler_fingerprint = Some("artifact-shape-mismatch".into());
    }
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
    let code_length = code.len();
    let deploy: Vec<InstructionBox> = vec![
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
    let late = match cap_override()? {
        Some((delta, true)) => {
            use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
            let cap = (code_length as i64 + delta) as u64;
            fs::write(output.join("cap.txt"), format!("{cap}\n"))?;
            let set: InstructionBox =
                iroha_data_model::isi::SetParameter::new(Parameter::Custom(CustomParameter::new(
                    CustomParameterId("max_contract_code_bytes".parse()?),
                    iroha_primitives::json::Json::new(cap),
                )))
                .into();
            capture_height(
                chain,
                keys,
                id,
                &[vec![set]],
                &[0],
                output,
                Round::Fresh,
                100_000,
            )?;
            true
        }
        _ => false,
    };
    // Execute the same instructions in a discarded State block to find the
    // instruction that fails. The committed rejection is recorded separately.
    let failed = {
        let state = chain.state();
        let mut block = state.block(chain.genesis().header());
        let mut transaction = block.transaction();
        deploy.iter().enumerate().find_map(|(index, instruction)| {
            iroha_core::smartcontracts::Execute::execute(
                instruction.clone(),
                account,
                &mut transaction,
            )
            .err()
            .map(|error| (index, error))
        })
    };
    fs::write(
        output.join("2.instruction-index.txt"),
        match &failed {
            Some((index, error)) => format!("{index}\n{error:?}\n"),
            None => "none\n".to_owned(),
        },
    )?;
    let target = if late {
        output.join("fresh-height-3")
    } else {
        output.to_path_buf()
    };
    capture_height(
        chain,
        keys,
        id,
        &[deploy],
        &[0],
        &target,
        Round::Fresh,
        100_000,
    )?;
    if late {
        return Ok(());
    }
    if chain
        .state()
        .world_view()
        .contract_instances()
        .get(address)
        .is_none()
    {
        return Ok(());
    }
    super::deployed_originals(chain, output, address, account)?;
    use iroha_data_model::transaction::executable::ContractArgumentRecord;
    let arguments = match built
        .argument
        .map(ContractArgumentRecord::try_new)
        .transpose()
    {
        Ok(arguments) => arguments,
        Err(error) => {
            // The signed invocation cannot carry this record at all.
            fs::write(output.join("3.unproducible.txt"), format!("{error}\n"))?;
            return Ok(());
        }
    };
    let call = Executable::ContractCall(ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: hash,
        entrypoint: built.entry,
        arguments,
    });
    capture_executables(
        chain,
        keys,
        id,
        id,
        [(&keys[0], call, NonZeroU64::new(10_000))].into_iter(),
        &[0],
        &output.join("fresh-height-3"),
        Round::Fresh,
        100_000,
    )
}
