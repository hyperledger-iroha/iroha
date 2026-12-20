//! Closed ABI V1 for a time trigger bound to an automatic fixed-price subscription.

use super::{
    AbiSurfaceError, SYSCALL_SUBSCRIPTION_BILL, append_abi_field, build_abi_surface_descriptor,
};
use crate::encoding::wide::{encode_halt, encode_scall};

/// Governed C10 host profile for automatic fixed-price subscription billing.
pub const SUBSCRIPTION_BILLING_HOST_PROFILE: &str = "iroha.ivm.subscription_billing.v1";

/// Entire program body of the billing trigger, following its exact C10 header.
pub const SUBSCRIPTION_BILLING_CODE: [u8; 8] = {
    let [a, b, c, d] = encode_scall(SYSCALL_SUBSCRIPTION_BILL).to_le_bytes();
    let [e, f, g, h] = encode_halt().to_le_bytes();
    [a, b, c, d, e, f, g, h]
};

pub(super) const SYSCALLS: &[u32] = &[SYSCALL_SUBSCRIPTION_BILL];

pub(super) fn descriptor() -> Result<Vec<u8>, AbiSurfaceError> {
    let mut bytes = b"IVM_ABI_V1_SUBSCRIPTION_BILLING\0".to_vec();
    append_abi_field(&mut bytes, SUBSCRIPTION_BILLING_HOST_PROFILE.as_bytes())?;
    // Bind the C10 machine and existing syscall signature. The closed host interface
    // below replaces the parent allowlists for this exact profile only.
    append_abi_field(
        &mut bytes,
        &build_abi_surface_descriptor(crate::SyscallPolicy::AbiV1)?,
    )?;
    append_abi_field(
        &mut bytes,
        b"C10:1.1;abi=1;mode=0;max_cycles=0;exact-header-hash;raw-main-only;no-sections;exact-body",
    )?;
    append_abi_field(&mut bytes, &SUBSCRIPTION_BILLING_CODE)?;
    append_abi_field(&mut bytes, &SYSCALL_SUBSCRIPTION_BILL.to_le_bytes())?;
    append_abi_field(&mut bytes, b"only-SUBSCRIPTION_BILL;args=none;queued-result=r10:0;access=LedgerWrite;pointer-allowlist=empty")?;
    append_abi_field(&mut bytes, b"matching-automatic-time-trigger-only;fixed-price-only;original-mandate-binds-subscription-subscriber-provider-asset-price-schedule-and-grace;no-guest-authority")?;
    append_abi_field(&mut bytes, b"invoice-period-and-next-due-anchored-to-nominal-schedule;grace-from-original-nominal-due;one-shot-retry-wake-distinct-from-due;retry-preserves-period-price-and-grace")?;
    append_abi_field(&mut bytes, b"SettleAtomic;receipt-id=deterministic(subscription,nominal-period);reject-duplicate;payment-invoice-and-successor-trigger-atomic")?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        IvmEngine, IvmProfileId, SyscallPolicy,
        metadata::{ProgramMetadata, mode},
        pointer_abi::{is_type_allowed_for_policy, policy_pointer_types},
        syscalls::{self, SyscallAccess},
    };

    const PROFILE: IvmProfileId = IvmProfileId::C10_SUBSCRIPTION_BILLING;

    #[test]
    fn billing_profile_is_closed_and_does_not_change_other_profiles() {
        let policy = SyscallPolicy::AbiV1SubscriptionBilling;
        assert_eq!(
            hex::encode(PROFILE.abi_hash()),
            "b05e5d8c2bc70b6820030347bf3a75b42186f7311c726d1ba7e7533ba4e39439"
        );
        assert_eq!(PROFILE.policy(), policy);
        assert_eq!(PROFILE.engine(), IvmEngine::C10);
        assert_eq!(IvmProfileId::of_policy(policy), PROFILE);
        assert_eq!(
            IvmProfileId::of_engine_policy(IvmEngine::Baseline, policy),
            None
        );
        assert_eq!(
            IvmProfileId::of_abi_hash(&PROFILE.abi_hash()),
            Some(PROFILE)
        );
        assert_eq!(
            syscalls::policy_for_abi_hash(&PROFILE.abi_hash()),
            Some(policy)
        );
        assert_eq!(syscalls::syscalls_for_policy(policy), &[0xA5]);
        assert_eq!(
            syscalls::registered_syscall_access(SYSCALL_SUBSCRIPTION_BILL),
            Some(SyscallAccess::LedgerWrite)
        );
        for &number in syscalls::abi_syscall_list().iter().chain(&[0, u32::MAX]) {
            let expected = number == SYSCALL_SUBSCRIPTION_BILL;
            assert_eq!(syscalls::is_syscall_allowed(policy, number), expected);
            assert_eq!(
                syscalls::is_generic_program_syscall_allowed(policy, number),
                expected
            );
        }
        assert!(policy_pointer_types(policy).is_empty());
        for &ty in policy_pointer_types(SyscallPolicy::AbiV1) {
            assert!(!is_type_allowed_for_policy(policy, ty));
        }
        for (profile, hash) in [
            (
                IvmProfileId::BASELINE_ABI_V1,
                "9efc1799b241b87b11ae2a8670a13ae62ae56fefb47efdb3dd51c1c553963623",
            ),
            (
                IvmProfileId::C10_ABI_V1,
                "53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5",
            ),
            (
                IvmProfileId::C10_RUNTIME_LIFECYCLE,
                "cc25d2003769746ef7968ac4456a8953cc65473077be378b08daf45d97fd696d",
            ),
            (
                IvmProfileId::C10_GENERIC_CARRIER,
                "1f351d6530e7ae18c79f000a677539d081b365d9d733122b1283f89f657f8f47",
            ),
        ] {
            assert_eq!(hex::encode(profile.abi_hash()), hash);
            assert_ne!(profile.abi_hash(), PROFILE.abi_hash());
        }
        assert_eq!(
            PROFILE.abi_hash(),
            <[u8; 32]>::from(iroha_crypto::Hash::new(descriptor().unwrap()))
        );
    }

    #[test]
    fn only_the_complete_non_zk_billing_trigger_is_admitted() {
        let metadata = ProgramMetadata::default();
        let mut image = metadata.encode_for_profile(PROFILE, 0);
        let header_len = image.len();
        assert_eq!(SUBSCRIPTION_BILLING_CODE, [0xa5, 0, 0, 0x60, 0, 0, 0, 0x49]);
        image.extend_from_slice(&SUBSCRIPTION_BILLING_CODE);
        let parsed = ProgramMetadata::parse_for_profile(&image, PROFILE).unwrap();
        assert_eq!(parsed.profile, PROFILE);
        assert_eq!(parsed.code_offset, header_len);
        for profile in IvmProfileId::IMPLEMENTED {
            if profile != PROFILE {
                assert!(ProgramMetadata::parse_for_profile(&image, profile).is_err());
            }
        }
        let refused = |bytes: &[u8]| {
            assert!(ProgramMetadata::parse_header_for_profile(bytes, PROFILE).is_err());
            assert!(ProgramMetadata::parse_for_profile(bytes, PROFILE).is_err());
        };
        for n in 0..image.len() {
            refused(&image[..n]);
            let mut different = image.clone();
            different[n] ^= 1;
            refused(&different);
        }
        for bytes in [
            b"CNTR",
            b"DBG1",
            b"LIT1",
            &encode_scall(SYSCALL_SUBSCRIPTION_BILL).to_le_bytes(),
            &encode_halt().to_le_bytes(),
        ] {
            let mut extra = image.clone();
            extra.splice(header_len..header_len, *bytes);
            refused(&extra);
            let mut tail = image.clone();
            tail.extend_from_slice(bytes);
            refused(&tail);
        }
        let mut zk = ProgramMetadata {
            mode: mode::ZK,
            max_cycles: 2,
            ..metadata
        }
        .encode_for_profile(PROFILE, 0);
        zk.extend_from_slice(&SUBSCRIPTION_BILLING_CODE);
        refused(&zk);
    }
}
