use std::sync::{Mutex, MutexGuard, OnceLock};

static CHAIN_DISCRIMINANT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub(super) fn chain_discriminant_guard() -> MutexGuard<'static, ()> {
    CHAIN_DISCRIMINANT_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) struct ChainDiscriminantScope {
    token: u64,
    _guard: MutexGuard<'static, ()>,
}

impl ChainDiscriminantScope {
    pub(super) fn enter(discriminant: u16) -> Self {
        let guard = chain_discriminant_guard();
        let token = super::connect_norito_chain_discriminant_scope_enter(discriminant);
        assert_ne!(token, 0, "test chain-discriminant scope must be entered");
        Self {
            token,
            _guard: guard,
        }
    }
}

impl Drop for ChainDiscriminantScope {
    fn drop(&mut self) {
        assert_eq!(
            super::connect_norito_chain_discriminant_scope_exit(self.token),
            0,
            "test chain-discriminant scope must exit on its entry thread"
        );
    }
}
