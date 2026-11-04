//! Exact immutable host-profile identities within the first-release ABI version.

/// Semantics selected by an artifact's authenticated ABI descriptor hash.
/// A known profile is not deployment authority: the execution root must select it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostProfileV1 {
    /// Frozen baseline host semantics and descriptor; the default compiler target.
    #[default]
    Baseline,
    /// Distinct governed addition exposing the actual execution-header clock.
    ExecutionHeaderClock,
}
impl HostProfileV1 {
    /// Exact descriptor commitment for this immutable profile.
    #[must_use]
    pub fn hash(self) -> [u8; 32] {
        crate::syscalls::host_profile_hash(self)
    }
    /// Admit only an exact known valid descriptor hash. Unknown hashes have no fallback.
    #[must_use]
    pub fn from_abi_hash(hash: &[u8; 32]) -> Option<Self> {
        if hash[31] & 1 == 0 {
            return None;
        }
        [Self::Baseline, Self::ExecutionHeaderClock]
            .into_iter()
            .find(|profile| profile.hash() == *hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immutable_host_profiles_preserve_baseline_and_reject_unknown_hashes() {
        assert_eq!(HostProfileV1::default(), HostProfileV1::Baseline);
        assert_eq!(
            HostProfileV1::Baseline.hash(),
            crate::syscalls::compute_abi_hash(crate::SyscallPolicy::AbiV1)
        );
        assert_ne!(
            HostProfileV1::Baseline.hash(),
            HostProfileV1::ExecutionHeaderClock.hash()
        );
        for profile in [HostProfileV1::Baseline, HostProfileV1::ExecutionHeaderClock] {
            assert_eq!(HostProfileV1::from_abi_hash(&profile.hash()), Some(profile));
        }
        let mut unknown = HostProfileV1::ExecutionHeaderClock.hash();
        unknown[0] ^= 1;
        assert_eq!(HostProfileV1::from_abi_hash(&unknown), None);
        assert_eq!(HostProfileV1::from_abi_hash(&[0; 32]), None);
    }
}
