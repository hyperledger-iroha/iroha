use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use super::*;
use crate::kura::Kura;

#[test]
fn state_view_waits_for_active_view_generation() {
    let kura = Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        Arc::clone(&kura),
        query,
    ));
    let view_state = Arc::clone(&state);
    let _generation_guard = state.begin_state_view_write();
    let (done_tx, done_rx) = mpsc::channel();

    let handle = thread::spawn(move || {
        let view = view_state.view();
        done_tx
            .send(view.world().peers().is_empty())
            .expect("send view result");
    });

    assert!(
        done_rx.recv_timeout(Duration::from_millis(50)).is_err(),
        "state view returned while a writer generation was active"
    );

    drop(_generation_guard);
    assert!(
        done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("view should complete after generation guard drops"),
        "state view should expose the committed empty peer set"
    );
    handle.join().expect("view thread");
}
