//! Synchronous, independent BLAKE2b-256 messages. Hardware selection is local to
//! the call. A kernel can only be obtained after checking its CPU prerequisites.

use super::Hash;

#[cfg(all(
    any(feature = "consensus", feature = "application"),
    any(target_arch = "aarch64", all(test, target_arch = "x86_64"))
))]
#[path = "vector.rs"]
mod vector;

/// Number of messages processed together on either architecture.
pub(crate) const WIDTH: usize = 4;

/// A checked feature set. No process-wide override, including in tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kernel(Backend);

/// Private so callers cannot construct an unsupported kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    /// Original RustCrypto implementation.
    Scalar,
    /// Two independent pairs of messages, using shifts for rotation.
    #[cfg(all(
        target_arch = "aarch64",
        any(feature = "consensus", feature = "application")
    ))]
    Neon,
    /// NEON with FEAT_SHA3 fused exclusive-or and rotate.
    #[cfg(all(
        target_arch = "aarch64",
        any(feature = "consensus", feature = "application")
    ))]
    Xar,
    /// Four independent messages per register.
    // TODO: Offer AVX2 to nodes once `required_avx2_execution` has passed on an x86-64
    // machine. A wrong digest there would split the network, so it is test-only until then.
    #[cfg(all(
        test,
        target_arch = "x86_64",
        any(feature = "consensus", feature = "application")
    ))]
    Avx2,
}

impl Kernel {
    /// Fall back to the single-message implementation.
    pub(crate) const SCALAR: Self = Self(Backend::Scalar);

    /// Enumerate runnable kernels in increasing preference order, including
    /// plain NEON on SHA3-capable machines for differential verification.
    pub(crate) fn available() -> impl DoubleEndedIterator<Item = Self> {
        #[cfg(all(
            target_arch = "aarch64",
            any(feature = "consensus", feature = "application")
        ))]
        let neon = std::arch::is_aarch64_feature_detected!("neon");
        [
            Some(Self::SCALAR),
            #[cfg(all(
                target_arch = "aarch64",
                any(feature = "consensus", feature = "application")
            ))]
            neon.then_some(Self(Backend::Neon)),
            #[cfg(all(
                target_arch = "aarch64",
                any(feature = "consensus", feature = "application")
            ))]
            (neon && std::arch::is_aarch64_feature_detected!("sha3")).then_some(Self(Backend::Xar)),
            #[cfg(all(
                test,
                target_arch = "x86_64",
                any(feature = "consensus", feature = "application")
            ))]
            std::is_x86_feature_detected!("avx2").then_some(Self(Backend::Avx2)),
        ]
        .into_iter()
        .flatten()
    }

    /// Select once per caller-owned batch or tree.
    pub(crate) fn detected() -> Self {
        Self::available().next_back().unwrap_or(Self::SCALAR)
    }

    /// Hash four independent slices. Mixed lengths always use the original
    /// scalar path, before any compression or output write.
    #[inline]
    #[allow(unsafe_code)]
    pub(crate) fn hash_four(self, messages: [&[u8]; WIDTH]) -> [Hash; WIDTH] {
        if messages.iter().any(|m| m.len() != messages[0].len()) {
            return messages.map(Hash::new);
        }
        match self.0 {
            Backend::Scalar => messages.map(Hash::new),
            #[cfg(all(
                target_arch = "aarch64",
                any(feature = "consensus", feature = "application")
            ))]
            // SAFETY: available() checked NEON. All four lengths match.
            Backend::Neon => unsafe { vector::neon(messages) },
            #[cfg(all(
                target_arch = "aarch64",
                any(feature = "consensus", feature = "application")
            ))]
            // SAFETY: available() checked both NEON and SHA3. All four lengths match.
            Backend::Xar => unsafe { vector::xar(messages) },
            #[cfg(all(
                test,
                target_arch = "x86_64",
                any(feature = "consensus", feature = "application")
            ))]
            // SAFETY: available() checked AVX2. All four lengths match.
            Backend::Avx2 => unsafe { vector::avx2(messages) },
        }
    }
}
