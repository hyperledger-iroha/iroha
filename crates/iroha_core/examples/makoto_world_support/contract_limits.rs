//! Exercise the signed deployment under stricter output caps without changing
//! the committed parameters or publishing effects from diagnostic executions.
use super::*;
use iroha_core::smartcontracts::ivm::host::{CoreHost, HostOutputLimits};
use ivm::mock_wsv::{MockWorldStateView, WsvHost};
use ivm::{HostOutputResource, IVM, IvmProfileId, VMError, VmTrap, host::IVMHost};
use std::fmt::Write;

pub(super) fn capture(
    chain: &CertifiedTestChain,
    key: &KeyPair,
    address: &ContractAddress,
    output: &Path,
) -> Result<()> {
    let bytes = artifact(false)?;
    let prepared = ivm::prepare_contract_for_profile(bytes.into(), IvmProfileId::BASELINE_ABI_V1)?;
    let authority = AccountId::new(key.public_key().clone());
    let view = chain.state().view();
    let alias = &view
        .world()
        .contract_alias_bindings()
        .get(address)
        .ok_or("missing deployed alias")?
        .alias;
    let physical = ivm::mock_wsv::contract_state_path(address, &slot().parse()?)?;
    let tombstone = 64 + physical.as_ref().len() as u64;
    let stored = tombstone + record(true)?.len() as u64;
    let mut rows = String::from(
        "items bytes gas kind pc charged retained_items retained_bytes diagnostic_kind diagnostic_pc diagnostic_charge\n",
    );
    let mut quote_host = CoreHost::new(authority.clone());
    quote_host
        .bind_authorized_deployed_contract_runtime_context(
            &view,
            address,
            Some(alias),
            &prepared,
            "run",
        )
        .map_err(|e| format!("bind state quotes: {e:?}"))?;
    check_quotes(&quote_host, &authority, address)?;
    for (items, capacity, gas) in [
        (0, 0, 2000),
        (0, stored, 2000),
        (1, tombstone - 1, 2000),
        (1, tombstone, 2000),
        (1, stored - 1, 2000),
        (1, stored, 2000),
        (1, stored + 1, 2000),
        (2, stored, 2000),
        (1, stored - 1, 313),
        (1, stored - 1, 314),
        (1, stored, 314),
    ] {
        let mut host = CoreHost::new(authority.clone());
        host.bind_authorized_deployed_contract_runtime_context(
            &view,
            address,
            Some(alias),
            &prepared,
            "run",
        )
        .map_err(|e| format!("bind deployed scalar: {e:?}"))?;
        host.restrict_output_limits(HostOutputLimits::new(items, capacity));
        let mut vm = IVM::new(100);
        vm.set_host(host);
        vm.set_gas_limit(gas);
        vm.load_prepared(&prepared)?;
        vm.select_entrypoint("run")?;
        let origin = vm.pc();
        let kind = match vm.run() {
            Ok(()) => {
                assert_eq!(vm.public_call_result_word(0)?, 0);
                -1
            }
            Err(VMError::Trap(VmTrap::OutOfGas)) => 0,
            Err(VMError::Trap(VmTrap::HostOutputBudgetExceeded { resource, .. })) => match resource
            {
                HostOutputResource::Items => 25,
                HostOutputResource::Bytes => 26,
            },
            Err(e) => return Err(format!("unexpected deployed limit outcome: {e:?}").into()),
        };
        let pc = vm.pc() - origin;
        let charged = gas - vm.remaining_gas();
        let host = vm
            .host_mut_any()
            .unwrap()
            .downcast_mut::<CoreHost>()
            .unwrap();
        let count = host.retained_output_items();
        let size = host.retained_output_bytes();
        // The failed SET must leave the previously reserved tombstone intact.
        // The transaction owner discards all provisional effects on a trap.
        let changes = host.drain_durable_state_overlay();
        assert_eq!(changes.len() as u64, count);
        if count != 0 {
            assert_eq!(
                size,
                tombstone + changes[&physical].as_ref().map_or(0, |v| v.len() as u64)
            );
        }
        // WsvHost exposes the same state ABI without ledger output caps.
        // On an output refusal it still runs to completion or its own gas cut.
        let mut mirror = WsvHost::new_with_subject(MockWorldStateView::new(), authority.clone());
        mirror.bind_contract_runtime_context(authority.clone(), address.clone(), "run".into())?;
        mirror.begin_tx(&ivm::parallel::StateAccessSet::new())?;
        let mut diagnostic = IVM::new(100);
        diagnostic.set_host(mirror);
        diagnostic.set_gas_limit(gas);
        diagnostic.load_prepared(&prepared)?;
        diagnostic.select_entrypoint("run")?;
        let diagnostic_origin = diagnostic.pc();
        let diagnostic_kind = match diagnostic.run() {
            Ok(()) => {
                assert_eq!(diagnostic.public_call_result_word(0)?, 0);
                -1
            }
            Err(VMError::Trap(VmTrap::OutOfGas)) => 0,
            Err(e) => return Err(format!("unexpected diagnostic outcome: {e:?}").into()),
        };
        let diagnostic_pc = diagnostic.pc() - diagnostic_origin;
        let diagnostic_charge = gas - diagnostic.remaining_gas();
        if kind < 25 {
            assert_eq!(
                (kind, pc, charged),
                (diagnostic_kind, diagnostic_pc, diagnostic_charge)
            );
        }
        let mirror = diagnostic
            .host_mut_any()
            .unwrap()
            .downcast_mut::<WsvHost>()
            .unwrap();
        if diagnostic_kind == -1 {
            mirror.finish_tx()?;
            let expected = if clear() { None } else { Some(record(true)?) };
            assert_eq!(mirror.wsv.sc_get(physical.as_ref()), expected);
            if kind == -1 {
                assert_eq!(changes[&physical], expected);
            }
        } else {
            assert!(mirror.wsv.sc_get(physical.as_ref()).is_none());
        }
        writeln!(
            rows,
            "{items} {capacity} {gas} {kind} {pc} {charged} {count} {size} {diagnostic_kind} {diagnostic_pc} {diagnostic_charge}"
        )?;
    }
    fs::write(output.join("output-limits.txt"), rows)?;
    Ok(())
}

// Exercise the header-only reservation phase independently of decoding. Zero
// payload bytes are intentional here. Full canonical operands run above.
fn check_quotes(core: &CoreHost, authority: &AccountId, address: &ContractAddress) -> Result<()> {
    use ivm::pointer_abi::{
        PointerType::{Name, NoritoBytes},
        encode_tlv,
    };
    use ivm::syscalls::*;
    let diagnostic = WsvHost::new_with_subject(MockWorldStateView::new(), authority.clone());
    for extra in [0, 1] {
        let scoped = "s".repeat(STATE_MAX_PATH_BYTES - 68 + extra).parse()?;
        assert_eq!(
            ivm::mock_wsv::contract_state_path(address, &scoped).is_ok(),
            extra == 0
        );
        let base = "b".repeat(STATE_MAP_MAX_BASE_BYTES).parse()?;
        assert_eq!(
            ivm::host::canonical_state_map_path(&base, &vec![0; STATE_MAP_MAX_KEY_BYTES + extra])
                .is_ok(),
            extra == 0
        );
        let too_long_base = "b".repeat(STATE_MAP_MAX_BASE_BYTES + extra);
        assert_eq!(
            too_long_base
                .parse::<iroha_model_base::name::Name>()
                .is_ok(),
            extra == 0
        );
        for (op, left, n, right, m, limit) in [
            (
                SYSCALL_STATE_DEL,
                NoritoBytes,
                STATE_MAX_PATH_FRAME_BYTES + extra,
                NoritoBytes,
                0,
                1,
            ),
            (
                SYSCALL_STATE_SET,
                NoritoBytes,
                8,
                NoritoBytes,
                STATE_MAX_VALUE_BYTES + extra,
                1,
            ),
            (
                SYSCALL_STATE_SCAN,
                NoritoBytes,
                8,
                NoritoBytes,
                65536 + extra,
                1,
            ),
            (
                SYSCALL_STATE_SCAN,
                NoritoBytes,
                8,
                NoritoBytes,
                1,
                STATE_SCAN_MAX_ITEMS_V1 + extra as u64,
            ),
            (
                SYSCALL_BUILD_PATH_KEY_NORITO,
                Name,
                STATE_MAP_MAX_BASE_FRAME_BYTES + extra,
                NoritoBytes,
                1,
                1,
            ),
            (
                SYSCALL_BUILD_PATH_KEY_NORITO,
                Name,
                8,
                NoritoBytes,
                STATE_MAP_MAX_KEY_BYTES + extra,
                1,
            ),
            (
                SYSCALL_STATE_MAP_KEY_AT,
                NoritoBytes,
                // The page cap equals the entire HEAP. A complete TLV also
                // occupies 39 bytes of framing. Test the effective public limit.
                STATE_MAP_MAX_PAGE_BYTES - 39 + extra,
                Name,
                8,
                1,
            ),
        ] {
            let mut vm = IVM::new(u64::MAX);
            vm.set_gas_limit(20_000_000);
            let mut bytes = encode_tlv(left, &vec![0; n])?;
            if op == SYSCALL_STATE_MAP_KEY_AT && extra == 1 {
                // The declared extent is one byte outside the mapping. Both
                // hosts must reject it during the ownership check.
                bytes.pop();
            }
            let a = vm.alloc_host_tlv(&bytes)?;
            let b = vm.alloc_host_tlv(&encode_tlv(right, &vec![0; m])?)?;
            vm.set_register(10, a);
            vm.set_register(11, b);
            vm.set_register(12, limit);
            let expected = core.prepare_syscall(op, vm.syscall_quote());
            let actual = diagnostic.prepare_syscall(op, vm.syscall_quote());
            match (expected, actual, extra) {
                (Ok(a), Ok(b), 0) if a == b => {}
                (
                    Err(VMError::Trap(VmTrap::NoritoInvalid)),
                    Err(VMError::Trap(VmTrap::NoritoInvalid)),
                    1,
                ) => {}
                other => {
                    return Err(format!(
                        "state quote {op:#x} lengths {n}/{m} limit {limit}: {other:?}"
                    )
                    .into());
                }
            }
        }
    }
    Ok(())
}
