//! Gas schedule determinism guardrails.
use hex_literal::hex;
#[test]
fn schedule_hash_matches_expected_digest() {
    let digest = ivm::gas::schedule_hash();
    // Blake2b-32 over the canonical opcode/host/numeric schedule descriptor,
    // with the LSB set per `iroha_crypto::Hash`.
    let expected = hex!("46aa31d828ba8b2dbc61017555b36817398bcaed9f417a54b555b927cce6e4cf");
    assert_eq!(digest.as_ref(), &expected);
}
#[test]
fn schedule_opcode_set_has_no_duplicates() {
    use std::collections::BTreeSet;
    let mut seen = BTreeSet::new();
    for &op in ivm::gas::SCHEDULE_OPCODES {
        assert!(seen.insert(op), "duplicate opcode 0x{op:02x} in schedule");
    }
}

use ivm::{
    IvmProfileId, SyscallPolicy,
    gas::{schedule_hash, schedule_hash_for_policy},
    host::{
        HostSyscallGasFormula, HostSyscallMeteringSpec, HostSyscallQuoteStrategy,
        host_syscall_metering_spec,
    },
    syscalls::{self, SYSCALL_ORACLE_LATEST_READING as READING},
};
const ORACLE: SyscallPolicy = SyscallPolicy::AbiV1Oracle;

#[test]
fn candidate_metering_cannot_replace_a_live_schedule() {
    let ordinary = hex!("46aa31d828ba8b2dbc61017555b36817398bcaed9f417a54b555b927cce6e4cf");
    let candidate = hex!("1ab55ed4f47270dfec916f725dc4747b44e54eabb5c44f857e91da9d9dea587f");
    assert_eq!(schedule_hash().as_ref(), &ordinary);
    for id in IvmProfileId::IMPLEMENTED {
        assert_eq!(
            schedule_hash_for_policy(id.policy()).unwrap().as_ref(),
            &ordinary
        );
        assert_eq!(host_syscall_metering_spec(id.policy(), READING), None);
    }
    assert_eq!(
        schedule_hash_for_policy(ORACLE).unwrap().as_ref(),
        &candidate
    );
    assert_eq!(
        syscalls::compute_abi_hash(ORACLE),
        hex!("56a038830edd2a96b28739a7a3ae14b0d0d6be1f289f2580b8b45d64837afa73")
    );
    assert_eq!(
        IvmProfileId::of_abi_hash(&syscalls::compute_abi_hash(ORACLE)),
        None
    );
}

#[test]
fn candidate_classifies_the_read_and_every_changed_quote() {
    let base = SyscallPolicy::AbiV1;
    let mut reserve = Vec::new();
    let mut native = 0;
    let all = syscalls::syscalls_for_policy(ORACLE);
    assert_eq!(all.len(), 244);
    assert!(all.windows(2).all(|w| w[0] < w[1]));
    for &n in all {
        let current = host_syscall_metering_spec(ORACLE, n).unwrap();
        if n == READING {
            let template =
                host_syscall_metering_spec(base, syscalls::SYSCALL_QUERY_GET_CONTRACT_INSTANCE)
                    .unwrap();
            assert_eq!(
                current,
                HostSyscallMeteringSpec {
                    number: n,
                    ..template
                }
            );
            assert_eq!(current.formula, HostSyscallGasFormula::LedgerQueryV1);
            assert_eq!(
                current.minimum_gas,
                ivm::gas::LEDGER_QUERY_GAS_BASE_SINGULAR
            );
            continue;
        }
        let prior = host_syscall_metering_spec(base, n).unwrap();
        if prior == current {
            continue;
        }
        assert_eq!(prior.formula, HostSyscallGasFormula::ConservativeEnvelope);
        assert_eq!(prior.gas_class, current.gas_class);
        assert_eq!(prior.metering, current.metering);
        assert_eq!(current.minimum_gas, ivm::gas::HOST_BYTE_GAS_BASE);
        match current.formula {
            HostSyscallGasFormula::NativeInstruction => {
                assert_eq!(
                    current.quote_strategy,
                    HostSyscallQuoteStrategy::InputOutputBounded
                );
                native += 1;
            }
            HostSyscallGasFormula::ReserveAvailable => reserve.push(n),
            other => panic!("unexpected changed formula {other:?}"),
        }
    }
    assert_eq!(native, 51);
    assert_eq!(
        reserve,
        [
            syscalls::SYSCALL_TRANSFER_V1_BATCH_APPLY,
            syscalls::SYSCALL_ASSET_LOCK_OPEN
        ]
    );
    assert_eq!(host_syscall_metering_spec(ORACLE, u32::MAX), None);
}
