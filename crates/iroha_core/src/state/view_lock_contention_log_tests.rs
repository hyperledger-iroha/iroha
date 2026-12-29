use super::ViewLockContentionLog;
use std::time::{Duration, Instant};

#[test]
fn contention_log_suppresses_within_cooldown_and_reports_aggregate() {
    let mut log = ViewLockContentionLog::default();
    let now = Instant::now();
    let cooldown = Duration::from_millis(50);

    assert_eq!(log.should_emit(now, cooldown), Some(0));
    assert_eq!(
        log.should_emit(now + Duration::from_millis(10), cooldown),
        None
    );
    assert_eq!(
        log.should_emit(now + Duration::from_millis(20), cooldown),
        None
    );
    assert_eq!(
        log.should_emit(now + Duration::from_millis(80), cooldown),
        Some(2)
    );
}
