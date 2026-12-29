//! ABI hash tests ensure the hash is stable for the same policy.
use ivm::syscalls::compute_abi_hash;

use crate::abi_v1_fixture::{self, ABI_V1_HASH_GOLDEN};
#[test]
fn axt_pair_has_a_distinct_governed_abi() {
    use ivm::{IvmProfileId, SyscallPolicy, syscalls};
    let policy = SyscallPolicy::AbiV1AxtPair;
    let hash = compute_abi_hash(policy);
    assert_eq!(syscalls::policy_for_abi_hash(&hash), Some(policy));
    assert_eq!(
        IvmProfileId::of_abi_hash(&hash),
        Some(IvmProfileId::C10_AXT_PAIR)
    );
    assert_eq!(
        hex::encode(hash),
        "b56d20345a4d84a7c61a383dd2f9bdf0844b764264a617a8bdbf5d211db239f1"
    );
}

#[test]
fn abi_hash_is_stable() {
    let h1 = compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    let h2 = compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    assert_eq!(h1, h2, "ABI hash must be stable for the same policy");
}
#[test]
fn abi_hash_matches_v1_golden() {
    let hash = compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    assert_eq!(hex::encode(hash), ABI_V1_HASH_GOLDEN);
    assert_eq!(hash, abi_v1_fixture::abi_v1_hash());
}
#[test]
fn abi_hash_has_valid_iroha_hash_marker() {
    let hash = compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    assert_eq!(
        hash[hash.len() - 1] & 1,
        1,
        "ABI hash must not be an invalid-surface diagnostic sentinel"
    );
}
#[test]
fn abi_v1_execute_instruction_binds_typed_x509_queue_semantics() {
    // Both typed operations are hash-bound; neither tag exposes SCCP records or
    // an arbitrary instruction escape. X509 returns queue identity only.
    let table = ivm::syscalls::render_syscalls_markdown_table();
    let rows: Vec<&str> = table
        .lines()
        .filter(|line| line.starts_with("| 0xA0 |"))
        .collect();
    assert_eq!(rows.len(), 1, "exactly one 0xA0 row: {rows:?}");
    assert!(
        rows[0].contains("r11=operation_tag(1=SubmitBallot;2=SubmitPrivacyZkX509CertificateV1) |"),
        "{}",
        rows[0]
    );
    assert!(rows[0].contains("tag1:u64=0;tag2:r10=PendingAction(original signed action ordinal;queued only;no proof/effect authority)"));
    assert_eq!(
        ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT,
        1
    );
    assert_eq!(ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_PRESENT_X509, 2);
    assert!(!table.contains("RecordSccpMessage"));
}

#[test]
fn abi_v1_register_asset_requires_owning_domain() {
    // The execution host and compiler require the owning-domain pointer in r14.
    // Keep that argument in the hashed signature; a matching stale golden alone
    // cannot detect a missing runtime requirement.
    let table = ivm::syscalls::render_syscalls_markdown_table();
    let rows: Vec<&str> = table
        .lines()
        .filter(|line| line.starts_with("| 0x20 |"))
        .collect();
    assert_eq!(rows.len(), 1, "exactly one REGISTER_ASSET row: {rows:?}");
    let columns: Vec<&str> = rows[0].split('|').map(str::trim).collect();
    assert_eq!(
        columns.len(),
        7,
        "canonical syscall table shape: {}",
        rows[0]
    );
    assert_eq!(columns[2], "REGISTER_ASSET");
    assert_eq!(
        columns[3],
        "r10=&AssetDefinitionId, r11=&Blob(name), r12=numeric_spec:u64, r13=mintability:u64, r14=&DomainId(owning domain)"
    );
    assert_eq!(columns[4], "u64=0");
}

#[test]
fn abi_v1_account_recovery_propose_takes_a_norito_controller() {
    // An account ID commits to its controller without embedding it, so the replacement is an
    // `AccountController` in canonical Norito bytes that the host decodes and the recovery
    // handler validates (`specs/account_id_commitment.md` §6.6). Keep that type in the hashed
    // signature: an `&AccountId` argument there would name a payload the host refuses.
    let table = ivm::syscalls::render_syscalls_markdown_table();
    let rows: Vec<&str> = table
        .lines()
        .filter(|line| line.starts_with("| 0x10210 |"))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "exactly one ACCOUNT_RECOVERY_PROPOSE row: {rows:?}"
    );
    let columns: Vec<&str> = rows[0].split('|').map(str::trim).collect();
    assert_eq!(
        columns.len(),
        7,
        "canonical syscall table shape: {}",
        rows[0]
    );
    assert_eq!(columns[2], "ACCOUNT_RECOVERY_PROPOSE");
    assert_eq!(
        columns[3],
        "r10=&Blob(alias), r11=&NoritoBytes(AccountController), r12=request_generation"
    );
    assert_eq!(columns[4], "u64=0");
    assert_eq!(ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_PROPOSE, 0x01_0210);
    assert!(ivm::syscalls::is_syscall_allowed(
        ivm::SyscallPolicy::AbiV1,
        ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_PROPOSE
    ));
}

#[test]
fn named_runtime_lifecycle_profile_has_exact_separate_identity_without_changing_v1() {
    use ivm::{SyscallPolicy, syscalls};
    let interface = compute_abi_hash(SyscallPolicy::AbiV1);
    let named = compute_abi_hash(SyscallPolicy::AbiV1RuntimeLifecycle);
    assert_eq!(hex::encode(interface), ABI_V1_HASH_GOLDEN);
    assert_eq!(
        named,
        compute_abi_hash(SyscallPolicy::AbiV1RuntimeLifecycle)
    );
    assert_ne!(named, interface);
    assert_eq!(named[31] & 1, 1);
    assert_eq!(
        syscalls::RUNTIME_LIFECYCLE_HOST_PROFILE,
        "iroha.ivm.runtime_lifecycle.v1"
    );
    assert_eq!(
        syscalls::policy_for_abi_hash(&interface),
        Some(SyscallPolicy::AbiV1)
    );
    assert_eq!(
        syscalls::policy_for_abi_hash(&named),
        Some(SyscallPolicy::AbiV1RuntimeLifecycle)
    );
    let mut unknown = named;
    unknown[0] ^= 1;
    assert_eq!(syscalls::policy_for_abi_hash(&unknown), None);
    assert_eq!(
        syscalls::SMARTCONTRACT_INSTRUCTION_TAG_REGISTER_RUNTIME_OBLIGATION,
        3
    );
    assert_eq!(
        syscalls::SMARTCONTRACT_INSTRUCTION_TAG_COMPLETE_RUNTIME_OBLIGATION,
        4
    );
    let interface_table = syscalls::render_syscalls_markdown_table();
    let instruction = interface_table
        .lines()
        .find(|line| line.starts_with("| 0xA0 |"))
        .unwrap();
    assert!(
        instruction.contains("operation_tag(1=SubmitBallot;2=SubmitPrivacyZkX509CertificateV1)")
    );
    assert!(!instruction.contains("RegisterContractRuntimeObligationV1"));
}
