//! The one-pass reachability must answer exactly like a walk from every entrypoint.

use super::*;
use ivm_abi::{
    encoding::wide as enc,
    entrypoint::{EntrypointValueTypeNodeV1, EntrypointValueTypeV1},
    syscalls,
};

fn ops(words: &[u32]) -> Vec<DecodedOp> {
    words
        .iter()
        .enumerate()
        .map(|(index, &inst)| DecodedOp {
            pc: (index as u64) * 4,
            inst,
        })
        .collect()
}

fn entrypoint(index: usize, entry_pc: u64) -> EmbeddedEntrypointDescriptor {
    EmbeddedEntrypointDescriptor {
        name: format!("entry_{index}"),
        kind: EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: Some("()".to_owned()),
        return_schema: Some(EntrypointValueTypeV1 {
            nodes: vec![EntrypointValueTypeNodeV1::Unit],
        }),
        authorization:
            iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc,
    }
}

/// Compare every entrypoint with its own walk; returns how many were
/// `[resolved, unresolved, entering another entrypoint]`.
fn assert_matches_walks(decoded: &[DecodedOp], entry_pcs: &[u64]) -> [usize; 3] {
    let entrypoints: Vec<_> = entry_pcs
        .iter()
        .enumerate()
        .map(|(index, pc)| entrypoint(index, *pc))
        .collect();
    let program = ProgramReachability::new(decoded, &entrypoints);
    let mut seen = [0; 3];
    for entrypoint in &entrypoints {
        let entry_pc = entrypoint.entry_pc;
        let walked = walk_entrypoint(decoded, &entrypoints, entrypoint);
        match program.reach_from(entry_pc) {
            Some(reached) => {
                let walked = walked.unwrap_or_else(|error| {
                    panic!("one pass missed `{error}` from {entry_pc}: {decoded:?}")
                });
                let another = entry_pcs
                    .iter()
                    .any(|other| *other != entry_pc && walked.entrypoint_pcs.contains(other));
                assert_eq!(reached.syscalls, walked.syscalls, "{entry_pc}: {decoded:?}");
                assert_eq!(
                    reached.another_entrypoint, another,
                    "{entry_pc}: {decoded:?}"
                );
                seen[0] += 1;
                seen[2] += usize::from(another);
            }
            None => {
                assert!(walked.is_err(), "{entry_pc}: {decoded:?}");
                seen[1] += 1;
            }
        }
    }
    seen
}

#[test]
fn program_and_walk_require_exact_zero_based_instruction_addresses() {
    let decoded = ops(&[enc::encode_halt(), enc::encode_halt()]);
    assert_eq!(
        assert_matches_walks(&decoded, &[0, 1, 4, 8, u64::MAX]),
        [2, 3, 0]
    );
    // A subslice starting at PC 4 cannot redefine the start of the executable.
    assert_eq!(assert_matches_walks(&decoded[1..], &[4]), [0, 1, 0]);
}

#[test]
fn one_pass_agrees_with_a_walk_on_random_programs() {
    // xorshift64, so a failure names a reproducible program.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut draw = |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % bound
    };
    let numbers = [
        syscalls::SYSCALL_INPUT_PUBLISH_TLV,
        syscalls::SYSCALL_STATE_GET,
        syscalls::SYSCALL_STATE_SET,
        syscalls::SYSCALL_CONTRACT_ABORT,
    ];
    let mut seen = [0; 3];
    for _ in 0..20_000 {
        let length = 2 + draw(11);
        let words: Vec<u32> = (0..length)
            .map(|index| {
                // Mostly inside the program, sometimes one word past its end.
                let past_end = u64::from(draw(8) == 0);
                let goal = i32::try_from(draw(length + past_end)).unwrap();
                // Rarely one word before its start, which is no program counter at all.
                let goal = if draw(32) == 0 { -1 } else { goal };
                let offset = goal - i32::try_from(index).unwrap();
                match draw(11) {
                    0 | 1 => {
                        enc::encode_branch(wide::control::BEQ, 1, 2, i16::try_from(offset).unwrap())
                    }
                    2 => enc::encode_jump(wide::control::JAL, 0, offset),
                    3 => enc::encode_jump(wide::control::JAL, 1, offset),
                    4 => enc::encode_offset24(wide::control::JALS, offset),
                    5 => enc::encode_halt(),
                    6 => enc::encode_ri(wide::control::JALR, 0, 1, i16::from(draw(6) == 0)),
                    7 | 8 => enc::encode_scall(numbers[draw(4) as usize]),
                    9 => enc::encode_offset24(wide::control::JMP, offset),
                    _ => enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
                }
            })
            .collect();
        let entry_pcs: BTreeSet<u64> = (0..=draw(3)).map(|_| draw(length) * 4).collect();
        let entry_pcs: Vec<u64> = entry_pcs.into_iter().collect();
        let counts = assert_matches_walks(&ops(&words), &entry_pcs);
        for (total, count) in seen.iter_mut().zip(counts) {
            *total += count;
        }
    }
    assert!(seen.iter().all(|count| *count > 1_000), "{seen:?}");
}

/// The validation order with one walk per entrypoint and every caller and target compared,
/// for an interface whose other declarations are valid.
fn validate_by_walking(
    interface: &EmbeddedContractInterfaceV1,
    decoded: &[DecodedOp],
    profile: ValidationProfile,
) -> Result<Vec<String>, ContractArtifactError> {
    validate_bytecode_security(decoded, true, profile)?;
    let mut walks = BTreeMap::new();
    for entrypoint in &interface.entrypoints {
        let reached = walk_entrypoint(decoded, &interface.entrypoints, entrypoint)?;
        if entrypoint.kind == EntryPointKind::View {
            validate_view_effects(&entrypoint.name, &reached.syscalls)?;
        }
        validate_entrypoint_access_claims(entrypoint, &reached.syscalls)?;
        walks.insert(entrypoint.name.clone(), reached);
    }
    let roots = interface.entrypoints.iter().map(|entry| entry.entry_pc);
    let roots: BTreeSet<u64> = roots.collect();
    validate_nonrecursive_direct_calls(decoded, &roots)?;
    validate_callable_tables(interface, decoded, &roots, true)?;
    for caller in &interface.entrypoints {
        for target in &interface.entrypoints {
            if caller.name != target.name
                && walks[&caller.name]
                    .entrypoint_pcs
                    .contains(&target.entry_pc)
            {
                return Err(ContractArtifactError::invalid(format!(
                    "entrypoint `{}` reaches distinct entrypoint `{}` at pc {}; raw cross-entrypoint control flow bypasses dispatch authorization",
                    caller.name, target.name, target.entry_pc
                )));
            }
        }
    }
    let private = syscalls::SYSCALL_GET_PRIVATE_INPUT;
    Ok(walks
        .into_iter()
        .filter(|(_, reached)| reached.syscalls.contains(&private))
        .map(|(name, _)| name)
        .collect())
}

#[test]
fn whole_validation_reports_the_same_first_error_as_walking_each_entrypoint() {
    use ivm_abi::call::{CallSchemaV1, CallTypeNodeV1, EmbeddedCallableV1};

    let mut state = 0xd1b5_4a32_d192_ed03_u64;
    let mut draw = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound as u64).unwrap()
    };
    let metadata = ProgramMetadata {
        mode: mode::ZK,
        ..ProgramMetadata::default()
    };
    let profile = ValidationProfile::Production(ivm_abi::SyscallPolicy::AbiV1);
    let numbers = [
        syscalls::SYSCALL_INPUT_PUBLISH_TLV,
        syscalls::SYSCALL_STATE_GET,
        syscalls::SYSCALL_GET_PRIVATE_INPUT,
        syscalls::SYSCALL_STATE_SET,
        syscalls::SYSCALL_CONTRACT_ABORT,
    ];
    let mut seen = BTreeMap::<&str, usize>::new();
    for _ in 0..20_000 {
        // Functions of a few words that call each other, share code or run into the next.
        let lengths: Vec<usize> = (0..2 + draw(4)).map(|_| 1 + draw(4)).collect();
        let starts: Vec<usize> = lengths
            .iter()
            .scan(0, |next, length| {
                let start = *next;
                *next += length;
                Some(start)
            })
            .collect();
        let total: usize = lengths.iter().sum();
        let mut words = Vec::with_capacity(total);
        for (start, length) in starts.iter().zip(&lengths) {
            for index in *start..start + length {
                let offset =
                    |goal: usize| i32::try_from(goal).unwrap() - i32::try_from(index).unwrap();
                words.push(if index + 1 == start + length {
                    match draw(24) {
                        0 | 1 => enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
                        2 => enc::encode_halt(),
                        3 => enc::encode_offset24(wide::control::JMP, offset(draw(total))),
                        _ => enc::encode_ri(wide::control::JALR, 0, 1, 0),
                    }
                } else {
                    match draw(8) {
                        0 | 1 => enc::encode_offset24(
                            wide::control::JALS,
                            offset(starts[draw(starts.len())]),
                        ),
                        2 => enc::encode_jump(
                            wide::control::JAL,
                            1,
                            offset(starts[draw(starts.len())]),
                        ),
                        3 => enc::encode_branch(
                            wide::control::BEQ,
                            1,
                            2,
                            i16::try_from(offset(start + draw(*length))).unwrap(),
                        ),
                        4 => enc::encode_scall(numbers[draw(numbers.len())]),
                        _ => enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
                    }
                });
            }
        }
        let decoded = ops(&words);
        let mut entry_pcs: Vec<u64> = starts
            .iter()
            .filter(|start| **start == 0 || draw(2) == 0)
            .map(|start| *start as u64 * 4)
            .collect();
        // Declaration order, not program order, decides which error comes first.
        let turn = draw(entry_pcs.len());
        entry_pcs.rotate_left(turn);
        let entrypoints: Vec<_> = entry_pcs
            .iter()
            .enumerate()
            .map(|(index, pc)| EmbeddedEntrypointDescriptor {
                kind: if draw(4) == 0 {
                    EntryPointKind::View
                } else {
                    EntryPointKind::Kotoage
                },
                access_hints_complete: (draw(4) == 0).then_some(true),
                ..entrypoint(index, *pc)
            })
            .collect();
        let roots: BTreeSet<u64> = entry_pcs
            .iter()
            .copied()
            .chain(
                decoded
                    .iter()
                    .filter(|op| is_direct_call(op))
                    .map(|op| direct_control_flow_target(op).unwrap()),
            )
            .collect();
        let interface = EmbeddedContractInterfaceV1 {
            seiyaku_name: "Walks".into(),
            compiler_fingerprint: "test".into(),
            abi_hash: [0; 32],
            features_bitmap: CONTRACT_FEATURE_BIT_ZK,
            access_set_hints: None,
            permissions: Vec::new(),
            events: Vec::new(),
            kotoba: Vec::new(),
            entrypoints,
            callables: roots
                .into_iter()
                .map(|entry_pc| EmbeddedCallableV1 {
                    entry_pc,
                    frame_bytes: 0,
                    arguments: CallSchemaV1 { nodes: Vec::new() },
                    results: CallSchemaV1 {
                        nodes: vec![CallTypeNodeV1::Unit],
                    },
                })
                .collect(),
            states: Vec::new(),
            error_types: Vec::new(),
            enum_types: Vec::new(),
            error_messages: Vec::new(),
        };
        let expected =
            validate_by_walking(&interface, &decoded, profile).map_err(|error| error.to_string());
        let actual = validate_contract_interface(&metadata, &interface, &decoded, profile)
            .map_err(|error| error.to_string());
        assert_eq!(actual, expected, "{:?}: {decoded:?}", interface.entrypoints);
        let outcome = match &expected {
            Ok(private) if private.is_empty() => "accepted",
            Ok(_) => "accepted with private inputs",
            Err(error) if error.contains("reaches distinct entrypoint") => "crossing",
            Err(error) if error.contains("reaches non-instruction pc") => "running off the end",
            Err(error) if error.contains("effectful syscall") => "view effects",
            Err(error) if error.contains("under-reports") => "access claims",
            Err(_) => "call graph",
        };
        *seen.entry(outcome).or_default() += 1;
    }
    assert!(
        seen.len() == 7 && seen.values().all(|count| *count > 50),
        "{seen:?}"
    );
}

#[test]
fn entrypoints_sharing_one_large_helper_do_not_each_walk_it() {
    const ENTRYPOINTS: usize = 4_096;
    const HELPER: usize = 200_000;
    // Each entrypoint calls the shared helper and returns.
    let mut words = Vec::with_capacity(ENTRYPOINTS * 2 + HELPER);
    for index in 0..ENTRYPOINTS {
        let offset = i32::try_from(ENTRYPOINTS * 2 - index * 2).unwrap();
        words.push(enc::encode_offset24(wide::control::JALS, offset));
        words.push(enc::encode_ri(wide::control::JALR, 0, 1, 0));
    }
    words.extend(std::iter::repeat_n(
        enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
        HELPER - 2,
    ));
    words.push(enc::encode_scall(syscalls::SYSCALL_STATE_GET));
    words.push(enc::encode_ri(wide::control::JALR, 0, 1, 0));
    let decoded = ops(&words);
    let entrypoints: Vec<_> = (0..ENTRYPOINTS)
        .map(|index| entrypoint(index, (index as u64) * 8))
        .collect();
    let started = std::time::Instant::now();
    let program = ProgramReachability::new(&decoded, &entrypoints);
    for entrypoint in &entrypoints {
        let reached = program.reach_from(entrypoint.entry_pc).unwrap();
        assert_eq!(
            reached.syscalls,
            BTreeSet::from([syscalls::SYSCALL_STATE_GET])
        );
        assert!(!reached.another_entrypoint);
    }
    // 4,096 walks visit and store 800 million program counters.
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}
