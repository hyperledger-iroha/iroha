use super::{AppQueryLimits, read_app_query_limits};
use std::panic::{self, AssertUnwindSafe};
use std::sync::RwLock;
#[test]
fn read_app_query_limits_recovers_from_poison() {
    let lock = RwLock::new(AppQueryLimits::default());
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        let _guard = lock.write().unwrap();
        panic!("poison");
    }));
    let recovered = read_app_query_limits(&lock);
    assert_eq!(
        recovered.max_fetch_size,
        AppQueryLimits::default().max_fetch_size
    );
}
