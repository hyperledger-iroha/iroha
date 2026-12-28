//! Candidate oracle and consensus-clock ABI for a governed host profile.
//!
//! Derive it from the deployed interface, leaving every existing descriptor intact.
//! Merely recognising the candidate for artifact comparison must never authorise
//! dispatch or make the interface the default for an execution root.

use super::{
    AbiSurface, AbiSyscallSurface, SYSCALL_CURRENT_TIME_MS, SYSCALL_SYSVAR_BLOCK_TIME_MS,
    SyscallAccess, collect_abi_surface, encode_abi_surface,
};
use crate::SyscallPolicy;

/// Read the newest event of the feed named by r10 under the oracle profile.
pub const SYSCALL_ORACLE_LATEST_READING: u32 = 0x01_0009;
use SYSCALL_ORACLE_LATEST_READING as LATEST_READING;

pub(super) fn syscalls() -> &'static [u32] {
    static NUMBERS: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    NUMBERS.get_or_init(|| {
        let mut calls = super::abi_syscall_list().to_vec();
        let Err(index) = calls.binary_search(&LATEST_READING) else {
            return Vec::new();
        };
        calls.insert(index, LATEST_READING);
        calls
    })
}
pub(super) fn descriptor() -> Result<Vec<u8>, super::AbiSurfaceError> {
    let schema = surface().ok_or(super::AbiSurfaceError::MissingSignature(LATEST_READING))?;
    encode_abi_surface(&schema)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OracleSemantics {
    pub(super) block_time: &'static str,
    pub(super) latest_reading: &'static str,
}

fn surface() -> Option<AbiSurface> {
    let mut surface = collect_abi_surface(SyscallPolicy::AbiV1).ok()?;
    // The two existing calls have different trust properties. Bind both signatures.
    for (number, ret) in [
        (
            SYSCALL_CURRENT_TIME_MS,
            "r10=unix_time_ms:u64 (signer-chosen transaction creation time, or block time in a trigger or view)",
        ),
        (
            SYSCALL_SYSVAR_BLOCK_TIME_MS,
            "r10=block_time_ms:u64 (authenticated creation time of the enclosing block, not chosen by the signer)",
        ),
    ] {
        let position = surface
            .syscalls
            .binary_search_by_key(&number, |call| call.number)
            .ok()?;
        surface.syscalls[position].ret = ret;
    }
    let position = match surface
        .syscalls
        .binary_search_by_key(&LATEST_READING, |call| call.number)
    {
        Ok(_) => return None,
        Err(index) => index,
    };
    surface.syscalls.insert(position, AbiSyscallSurface {
        number: LATEST_READING,
        args: "r10=&Name(feed_id)",
        ret: "r10=owned public Option<OracleReading> sum handle; some payload is seven words [value:Option<Decimal> sum handle, outcome:&Blob(utf8), slot:&Int(exact u64), recorded_at_ms:&Int(exact u64), age_ms:&Int(exact u64), config_version:&Int(exact u32), inliers:&Int(exact u64)]",
        access: SyscallAccess::LedgerRead,
    });
    surface.oracle_reading = Some(OracleSemantics {
        block_time: "SYSVAR_BLOCK_TIME_MS=0x010022;r10=public-u64-unix-ms;creation-time-of-the-block-header-whose-state-the-call-executes-against;block-consensus-fixes-it-and-the-signer-cannot-choose-it;same-value-as-native-instruction-handlers;view-and-simulation=latest-committed-block;no-authenticated-header=trap-never-zero-or-transaction-time;CURRENT_TIME_MS=0xA8=signer-chosen-transaction-creation-time-or-trigger-block-time",
        latest_reading: "0x010009;r10=public-&Name(feed);newest-retained-event-only-never-an-older-success;no-permission;absent-feed-or-empty-history=none;OracleReading={value:Option<Decimal>,outcome:String,slot:Int,recorded_at_ms:Int,age_ms:Int,config_version:Int,inliers:Int};outcome=success|error|missing|superseded(success-under-inactive-config-version)|unrepresentable(canonical-scale-above-28);value-present-iff-success;sign-not-checked;age_ms=SYSVAR_BLOCK_TIME_MS-minus-recorded_at_ms-negative-traps;inliers=success-entries-not-marked-outlier-else-zero;gas=ledger-query-singular-with-items=1+entries-and-bytes=output-envelopes",
    });
    // Only the new profile reserves this compiler-owned type in state
    // access hints. Existing programs can still use their old identifiers.
    let names = &mut surface
        .durable_state
        .dynamic_access_hint_reserved_state_identifiers;
    if names.contains(&"OracleReading") {
        return None;
    }
    let index = names.iter().position(|name| *name == "PendingAction")?;
    names.insert(index, "OracleReading");
    Some(surface)
}

/// ABI identity for offline comparison with oracle-enabled compiler output.
/// Returns `None` for an inconsistent base registry. This does not select a
/// runtime profile, change metering or authorise an artifact for execution.
#[must_use]
pub fn oracle_reading_abi_hash() -> Option<[u8; 32]> {
    let bytes = descriptor().ok()?;
    Some(*iroha_crypto::Hash::new(bytes).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syscalls::{compute_abi_hash, policy_for_abi_hash, syscalls_for_policy};

    #[test]
    fn candidate_matches_native_compiler_without_changing_installed_profiles() {
        let hash = oracle_reading_abi_hash().expect("complete oracle descriptor");
        assert_eq!(
            hash,
            [
                0x56, 0xa0, 0x38, 0x83, 0x0e, 0xdd, 0x2a, 0x96, 0xb2, 0x87, 0x39, 0xa7, 0xa3, 0xae,
                0x14, 0xb0, 0xd0, 0xd6, 0xbe, 0x1f, 0x28, 0x9f, 0x25, 0x80, 0xb8, 0xb4, 0x5d, 0x64,
                0x83, 0x7a, 0xfa, 0x73
            ]
        );
        assert_eq!(policy_for_abi_hash(&hash), None);
        let oracle = SyscallPolicy::AbiV1Oracle;
        assert_eq!(compute_abi_hash(oracle), hash);
        let descriptor = surface().unwrap();
        let numbers: Vec<_> = descriptor.syscalls.iter().map(|item| item.number).collect();
        assert_eq!(syscalls_for_policy(oracle), numbers);
        assert_eq!(
            super::super::registered_syscall_access(LATEST_READING),
            Some(SyscallAccess::LedgerRead)
        );
        assert!(super::super::is_syscall_allowed(oracle, LATEST_READING));
        assert!(!super::super::is_generic_program_syscall_allowed(
            oracle,
            super::super::SYSCALL_SYSVAR_CONTRACT_SUBJECT
        ));
        for (policy, baseline) in [
            (
                SyscallPolicy::AbiV1,
                [
                    0x53, 0x70, 0x4f, 0x53, 0xd8, 0xca, 0x5e, 0xef, 0x21, 0x07, 0x7f, 0x3f, 0x67,
                    0x8b, 0x89, 0xdc, 0xd3, 0xd2, 0x48, 0xa7, 0xad, 0x25, 0xeb, 0x5e, 0x33, 0x51,
                    0x47, 0x43, 0xdc, 0xd7, 0x2c, 0xa5,
                ],
            ),
            (
                SyscallPolicy::AbiV1RuntimeLifecycle,
                [
                    0xcc, 0x25, 0xd2, 0x00, 0x37, 0x69, 0x74, 0x6e, 0xf7, 0x96, 0x8a, 0xc4, 0x45,
                    0x6a, 0x89, 0x53, 0xcc, 0x65, 0x47, 0x30, 0x77, 0xbe, 0x37, 0x8b, 0x08, 0xda,
                    0xf4, 0x5d, 0x97, 0xfd, 0x69, 0x6d,
                ],
            ),
            (
                SyscallPolicy::AbiV1GenericCarrier,
                [
                    0x1f, 0x35, 0x1d, 0x65, 0x30, 0xe7, 0xae, 0x18, 0xc7, 0x9f, 0x00, 0x0a, 0x67,
                    0x75, 0x39, 0xd0, 0x81, 0xb3, 0x65, 0xd9, 0xd7, 0x33, 0x12, 0x2b, 0x12, 0x83,
                    0xf8, 0x9f, 0x65, 0x7f, 0x8f, 0x47,
                ],
            ),
        ] {
            assert_eq!(compute_abi_hash(policy), baseline);
            assert!(!syscalls_for_policy(policy).contains(&LATEST_READING));
        }
    }

    #[test]
    fn descriptor_commits_to_the_clock_and_latest_event_rule() {
        let schema = surface().unwrap();
        let original = encode_abi_surface(&schema).unwrap();
        let mut changed = schema.clone();
        changed.oracle_reading.as_mut().unwrap().block_time = "transaction time";
        assert_ne!(original, encode_abi_surface(&changed).unwrap());
        let mut changed = schema;
        changed.oracle_reading.as_mut().unwrap().latest_reading = "last success";
        assert_ne!(original, encode_abi_surface(&changed).unwrap());
    }
}
