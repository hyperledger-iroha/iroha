//! Header/interface profile agreement is required before immutable artifact admission.
use super::*;
use ivm_abi::HostProfileV1;
use kotodama_lang::compiler::{Compiler, CompilerOptions};

#[test]
fn immutable_host_profile_admission_requires_exact_header_interface_agreement() {
    for profile in [HostProfileV1::Baseline, HostProfileV1::ExecutionHeaderClock] {
        let bytes = Compiler::new_with_options(CompilerOptions {
            host_profile: profile,
            ..Default::default()
        })
        .compile_source(
            "seiyaku Profile { view fn value() authorize(anyone) -> int { return 7; } }",
        )
        .unwrap();
        let admitted = verify_contract_artifact(&bytes).unwrap();
        assert_eq!(admitted.host_profile(), profile);
        assert_eq!(admitted.abi_hash.as_ref(), &profile.hash());
        let other = if profile == HostProfileV1::Baseline {
            HostProfileV1::ExecutionHeaderClock
        } else {
            HostProfileV1::Baseline
        };
        let mut mismatch = bytes.clone();
        mismatch[17..49].copy_from_slice(&other.hash());
        assert!(
            verify_contract_artifact(&mismatch).is_err(),
            "known header profile cannot relabel a different interface"
        );
        let mut unknown = bytes;
        unknown[17] ^= 1;
        assert!(
            verify_contract_artifact(&unknown).is_err(),
            "unknown header profile has no fallback"
        );
    }
}
