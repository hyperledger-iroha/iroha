//! Shared acceleration-configuration guard for grouped integration tests.

use std::sync::{Mutex, MutexGuard, OnceLock};

use ivm::AccelerationConfig;

/// Serializes acceleration configuration changes and restores the prior value.
pub struct AccelConfigGuard {
    _lock: MutexGuard<'static, ()>,
    /// Configuration active before the test acquired the guard.
    pub original: AccelerationConfig,
}

impl AccelConfigGuard {
    /// Acquire the shared test lock and capture the current configuration.
    pub fn new() -> Self {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let lock = LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Self {
            _lock: lock,
            original: ivm::acceleration_config(),
        }
    }
}

impl Drop for AccelConfigGuard {
    fn drop(&mut self) {
        ivm::set_acceleration_config(self.original);
    }
}
