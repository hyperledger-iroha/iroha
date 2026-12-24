//! GPU compression policy and availability.
//!
//! The policy only selects a compression backend. It never changes the observable Norito format.
use std::sync::atomic::{AtomicBool, Ordering};
static GPU_ALLOWED: AtomicBool = AtomicBool::new(true);
#[cfg_attr(not(feature = "gpu-compression"), allow(dead_code))]
pub fn gpu_policy_allowed() -> bool {
    GPU_ALLOWED.load(Ordering::SeqCst)
}
/// True if a GPU compression backend is available (CUDA or Metal).
#[inline]
pub fn has_gpu_compression() -> bool {
    #[cfg(feature = "gpu-compression")]
    {
        super::gpu_zstd::available()
    }
    #[cfg(not(feature = "gpu-compression"))]
    {
        false
    }
}
/// Gate GPU compression availability via policy (default: allowed).
pub fn set_gpu_compression_allowed(allowed: bool) {
    GPU_ALLOWED.store(allowed, Ordering::SeqCst);
}
// All policy-changing tests share this lock, including the heuristic and
// helper tests that run alongside hardware detection.
#[cfg(test)]
pub(super) struct GpuPolicyGuard {
    previous: bool,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl GpuPolicyGuard {
    pub(super) fn set(allowed: bool) -> Self {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let lock = LOCK.lock().expect("GPU policy lock");
        let previous = gpu_policy_allowed();
        set_gpu_compression_allowed(allowed);
        Self {
            previous,
            _lock: lock,
        }
    }
}

#[cfg(test)]
impl Drop for GpuPolicyGuard {
    fn drop(&mut self) {
        set_gpu_compression_allowed(self.previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpu_policy_toggle_updates_state() {
        let _policy = GpuPolicyGuard::set(true);
        let baseline_has_gpu = has_gpu_compression();
        set_gpu_compression_allowed(false);
        assert!(!gpu_policy_allowed(), "policy flag should reflect disable");
        assert!(
            !has_gpu_compression(),
            "GPU compression must report unavailable once disabled"
        );
        set_gpu_compression_allowed(true);
        assert!(gpu_policy_allowed(), "policy flag should allow GPUs again");
        assert_eq!(
            has_gpu_compression(),
            baseline_has_gpu,
            "reenabling policy should restore previous detection state"
        );
    }
}
