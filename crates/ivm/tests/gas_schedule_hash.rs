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
    // Oracle binds the native tariff, prepared inputs, JSON rates and layout limits.
    let candidate = hex!("5c464b3a2413043ccc7f4430e28714ef2619015b56ce180d9639199baf8f4dbd");
    assert_eq!(schedule_hash().as_ref(), &ordinary);
    for id in IvmProfileId::IMPLEMENTED {
        let hash = schedule_hash_for_policy(id.policy()).unwrap();
        let pair =
            host_syscall_metering_spec(id.policy(), syscalls::SYSCALL_AXT_STAGE_ANCHORED_PAIR);
        if id == IvmProfileId::C10_AXT_PAIR {
            let spec = pair.unwrap();
            assert_eq!(spec.formula, HostSyscallGasFormula::ByteLinear);
            assert_eq!(spec.minimum_gas, ivm::gas::HOST_BYTE_GAS_BASE);
            assert_eq!(
                spec.quote_strategy,
                HostSyscallQuoteStrategy::InputOutputBounded
            );
            assert_eq!(
                hex::encode(hash.as_ref()),
                "c03bbea2a0fecae887d6b465d9f2481aafd3bc4e724027a1425fa010a385a165"
            );
        } else {
            assert_eq!(pair, None);
            assert_eq!(hash.as_ref(), &ordinary);
        }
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
    use syscalls::*;
    // The Core host preflights these calls after reserving the caller's entire
    // nonempty budget. Subscriptions retain their conservative minimum.
    let nonempty = [
        SYSCALL_VALUE_ENCODE,
        SYSCALL_BLOB_CONCAT,
        SYSCALL_UTF8_VALIDATE,
        SYSCALL_VALUE_TO_STRING,
        SYSCALL_STATE_VALUE_ENCODE,
        SYSCALL_STATE_VALUE_DECODE,
        SYSCALL_GET_PUBLIC_INPUT,
        SYSCALL_ZK_ROOTS_GET,
        SYSCALL_ZK_VOTE_GET_TALLY,
        SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY,
        SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT,
        SYSCALL_SET_ASSET_HOLDING_LIMIT,
        SYSCALL_ACCOUNT_RECOVERY_PROPOSE,
        SYSCALL_ACCOUNT_RECOVERY_APPROVE,
        SYSCALL_ACCOUNT_RECOVERY_CANCEL,
        SYSCALL_ACCOUNT_RECOVERY_FINALIZE,
        SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
        SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH,
        SYSCALL_AXT_TOUCH,
        SYSCALL_VERIFY_DS_PROOF,
        SYSCALL_AXT_STAGE_ANCHORED_SPEND,
        SYSCALL_AXT_COMMIT,
    ];
    let subscriptions = [SYSCALL_SUBSCRIPTION_BILL, SYSCALL_SUBSCRIPTION_RECORD_USAGE];
    let base = SyscallPolicy::AbiV1;
    let mut reserve = Vec::new();
    let mut linear = Vec::new();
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
        // The installed descriptor already advertises 16, but its Core
        // implementation only checks for a nonempty reserve. Oracle enforces
        // this floor without changing the serialized row.
        if n == SYSCALL_CALL_CONTRACT {
            assert_eq!(current, prior);
            assert_eq!(current.formula, HostSyscallGasFormula::ReserveAvailable);
            assert_eq!(current.minimum_gas, ivm::gas::G_CALL_CONTRACT);
            reserve.push((n, current.minimum_gas));
            continue;
        }
        if prior == current {
            continue;
        }
        assert_eq!(prior.gas_class, current.gas_class);
        assert_eq!(prior.metering, current.metering);
        if prior.formula == HostSyscallGasFormula::ReserveAvailable {
            assert_eq!(prior.minimum_gas, ivm::gas::HOST_BYTE_GAS_BASE);
            assert_eq!(current.parameters, prior.parameters);
        } else {
            assert_eq!(prior.formula, HostSyscallGasFormula::ConservativeEnvelope);
        }
        match current.formula {
            HostSyscallGasFormula::ByteLinear => {
                assert_eq!(
                    current.quote_strategy,
                    HostSyscallQuoteStrategy::InputOutputBounded
                );
                linear.push((n, current.minimum_gas));
            }
            HostSyscallGasFormula::NativeInstruction => {
                assert_eq!(current.minimum_gas, ivm::gas::HOST_BYTE_GAS_BASE);
                assert_eq!(
                    current.quote_strategy,
                    HostSyscallQuoteStrategy::InputOutputBounded
                );
                // Emit only typed numeric fields. CI compares every row in ABI order
                // with the table used by the Lean reservation and refund proof.
                let row = ivm::gas::native::queued_instruction_gas(n)
                    .expect("Oracle native formula requires an instruction price");
                match row.document {
                    None => println!("oracle-native {n} {} none", row.price),
                    Some((register, rate)) => {
                        println!("oracle-native {n} {} {register} {rate}", row.price);
                    }
                }
                native += 1;
            }
            HostSyscallGasFormula::ReserveAvailable => {
                assert_eq!(
                    current.quote_strategy,
                    HostSyscallQuoteStrategy::ReserveAvailable
                );
                reserve.push((n, current.minimum_gas));
            }
            other => panic!("unexpected changed formula {other:?}"),
        }
    }
    assert_eq!(native, 51);
    let mut bounded = [
        (SYSCALL_TRANSFER_V1_BATCH_BEGIN, ivm::gas::G_FASTPQ_BATCH),
        (SYSCALL_TRANSFER_V1_BATCH_END, ivm::gas::G_FASTPQ_BATCH),
        (SYSCALL_AXT_BEGIN, ivm::gas::HOST_BYTE_GAS_BASE),
        (SYSCALL_VRF_EPOCH_SEED, 24),
        (
            SYSCALL_SORACLOUD_READ_COMMITTED_STATE,
            ivm::gas::G_SORACLOUD,
        ),
        (SYSCALL_SORACLOUD_EMIT_STATE_MUTATION, ivm::gas::G_SORACLOUD),
        (
            SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE,
            ivm::gas::G_SORACLOUD,
        ),
        (SYSCALL_SORACLOUD_APPEND_JOURNAL, ivm::gas::G_SORACLOUD),
        (SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT, ivm::gas::G_SORACLOUD),
        (SYSCALL_SORACLOUD_READ_CONFIG, ivm::gas::G_SORACLOUD),
        (
            SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE,
            ivm::gas::G_SORACLOUD,
        ),
    ];
    bounded.sort_unstable();
    assert_eq!(linear, bounded);
    let mut expected = vec![
        (SYSCALL_CALL_CONTRACT, ivm::gas::G_CALL_CONTRACT),
        (SYSCALL_EMIT_CONTRACT_EVENT, 32),
        (
            SYSCALL_TRANSFER_V1_BATCH_APPLY,
            ivm::gas::HOST_BYTE_GAS_BASE,
        ),
        (SYSCALL_ASSET_LOCK_OPEN, ivm::gas::HOST_BYTE_GAS_BASE),
    ];
    expected.extend(nonempty.map(|n| (n, 1)));
    expected.extend(subscriptions.map(|n| (n, ivm::gas::CONSERVATIVE_SYSCALL_GAS_BASE)));
    expected.sort_unstable();
    assert_eq!(reserve, expected);
    assert_eq!(host_syscall_metering_spec(ORACLE, u32::MAX), None);
}
