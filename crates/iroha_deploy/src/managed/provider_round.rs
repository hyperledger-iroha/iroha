//! Fixed three-provider scheduling; all operation authority stays with each original caller.

use std::thread;

/// Join every started worker, then propagate the first panic in provider order. Ordinary
/// failures retain provider order. Serial recovery and active Norito limits short-circuit.
/// The caller owns entry/exit deadlines, cancellation and all native custody/proof checks.
pub(super) fn run<T: Send, R: Send, E: Send>(
    inputs: [T; 3],
    parallel: bool,
    action: impl Fn(T) -> Result<R, E> + Sync,
    spawn_failed: impl Fn() -> E + Sync,
) -> Result<[R; 3], E> {
    if !parallel || norito::core::decode_limits_active() {
        let [first, second, third] = inputs;
        return Ok([action(first)?, action(second)?, action(third)?]);
    }
    thread::scope(|scope| {
        let action = &action;
        let handles =
            inputs.map(|input| thread::Builder::new().spawn_scoped(scope, move || action(input)));
        // Finish all borrows before unwinding. An earlier refusal must not mask a panic.
        let joined = handles.map(|handle| handle.map(thread::ScopedJoinHandle::join));
        let [first, second, third] = joined.map(|outcome| match outcome {
            Ok(Ok(result)) => result,
            Ok(Err(payload)) => std::panic::resume_unwind(payload),
            Err(_) => Err(spawn_failed()),
        });
        Ok([first?, second?, third?])
    })
}

#[cfg(test)]
#[path = "provider_round_tests.rs"]
mod tests;
