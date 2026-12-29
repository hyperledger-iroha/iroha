//! Governed contract profile for a compact, atomic pair of issuer-signed AXT spends.

use super::{
    AbiSurfaceError, AbiSyscallSurface, SYSCALL_AXT_STAGE_ANCHORED_PAIR as PAIR,
    collect_abi_surface, encode_abi_surface, syscall_access,
};
use crate::SyscallPolicy;

/// The ordinary registry and its descriptor stay immutable on every predecessor.
pub(super) fn syscalls() -> &'static [u32] {
    static NUMBERS: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    NUMBERS.get_or_init(|| {
        let mut calls = super::abi_syscall_list().to_vec();
        let index = calls.partition_point(|&call| call < PAIR);
        calls.insert(index, PAIR);
        calls
    })
}

pub(super) fn descriptor() -> Result<Vec<u8>, AbiSurfaceError> {
    let mut surface = collect_abi_surface(SyscallPolicy::AbiV1)?;
    let index = surface.syscalls.partition_point(|call| call.number < PAIR);
    surface.syscalls.insert(index, AbiSyscallSurface {
        number: PAIR,
        args: "r10=&Blob(canonical-Norito-AxtAnchoredSpendPairV1);one-common-ProofBlob-receipt-and-evidence;two-ordered-issuer-authorizations;contract-only",
        ret: "stage-both-original-AxtAnchoredSpendV1-or-neither;charge-compact-input-once;reserve-two-expanded-output-frames;AXT_COMMIT-required",
        access: syscall_access(PAIR),
    });
    let denied = &mut surface.generic_program.denied_syscalls;
    denied.insert(denied.partition_point(|&number| number < PAIR), PAIR);
    encode_abi_surface(&surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IvmProfileId, syscalls::*};

    #[test]
    fn pair_header_alone_cannot_claim_contract_identity() {
        use crate::{
            error::{VMError, VmTrap},
            metadata::ProgramMetadata,
        };
        let profile = IvmProfileId::C10_AXT_PAIR;
        let image = ProgramMetadata::default().encode_for_profile(profile);
        assert!(ProgramMetadata::parse_header_for_profile(&image, profile).is_ok());
        assert!(matches!(
            ProgramMetadata::parse_for_profile(&image, profile),
            Err(VMError::Trap(VmTrap::InvalidMetadata))
        ));
    }

    #[test]
    fn pair_has_one_new_contract_only_operation() {
        let profile = IvmProfileId::C10_AXT_PAIR;
        let calls = syscalls_for_policy(profile.policy());
        assert_eq!(calls.len(), abi_syscall_list().len() + 1);
        assert!(calls.windows(2).all(|w| w[0] < w[1]));
        assert!(is_axt_syscall(PAIR));
        assert_eq!(syscall_name(PAIR), Some("AXT_STAGE_ANCHORED_PAIR"));
        assert_eq!(syscall_access(PAIR), SyscallAccess::LedgerWrite);
        for id in IvmProfileId::IMPLEMENTED {
            assert_eq!(is_syscall_allowed(id.policy(), PAIR), id == profile);
            assert!(!is_generic_program_syscall_allowed(id.policy(), PAIR));
        }
        let bytes = descriptor().unwrap();
        assert_eq!(
            profile.abi_hash(),
            <[u8; 32]>::from(iroha_crypto::Hash::new(bytes))
        );
    }
}
