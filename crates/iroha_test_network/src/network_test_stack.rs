//! Runtime for large, real-peer network test fixtures.

use std::future::Future;

use color_eyre::eyre::Result;

/// Construct and poll a network test on a dedicated thread with room for native genesis.
///
/// Tokio polls the root future on the caller of `block_on`. Sizing worker threads
/// alone leaves genesis and configuration parsing on the smaller libtest stack.
/// The caller selects the runtime flavor and worker count.
///
/// # Errors
/// Returns thread creation, runtime construction or test failures.
///
/// # Panics
/// Resumes a panic from the test on the calling test thread.
pub fn run_on_network_test_stack<F>(
    name: &str,
    builder: &mut tokio::runtime::Builder,
    test: impl FnOnce() -> F + Send + 'static,
) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    // Match the four-validator contract restart tests. This is a native
    // thread allocation and does not affect the IVM stack or protocol limits.
    const STACK_BYTES: usize = 64 * 1024 * 1024;
    let runtime = builder
        .thread_stack_size(STACK_BYTES)
        .enable_all()
        .build()?;
    let worker = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || runtime.block_on(async { Box::pin(test()).await }))?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::runtime::{Builder, Handle, RuntimeFlavor};

    #[test]
    fn root_future_is_built_and_polled_on_the_named_thread() -> Result<()> {
        let caller = std::thread::current().id();
        run_on_network_test_stack(
            "native-genesis",
            &mut Builder::new_current_thread(),
            move || {
                let owner = std::thread::current();
                assert_ne!(owner.id(), caller);
                assert_eq!(owner.name(), Some("native-genesis"));
                async move {
                    assert_eq!(
                        Handle::current().runtime_flavor(),
                        RuntimeFlavor::CurrentThread
                    );
                    tokio::task::yield_now().await;
                    assert_eq!(std::thread::current().id(), owner.id());
                    Ok(())
                }
            },
        )
    }

    #[test]
    fn worker_configuration_and_test_errors_survive_the_join() {
        let failure = run_on_network_test_stack(
            "network-error",
            Builder::new_multi_thread().worker_threads(2),
            || async {
                assert_eq!(
                    Handle::current().runtime_flavor(),
                    RuntimeFlavor::MultiThread
                );
                assert_eq!(Handle::current().metrics().num_workers(), 2);
                Err(color_eyre::eyre::eyre!("network setup failed"))
            },
        )
        .expect_err("fixture errors must fail the test");
        assert_eq!(failure.to_string(), "network setup failed");
    }

    #[test]
    #[should_panic(expected = "fixture assertion")]
    fn test_panics_reach_libtest() {
        run_on_network_test_stack(
            "network-panic",
            &mut Builder::new_current_thread(),
            || async {
                panic!("fixture assertion");
            },
        )
        .expect("run test");
    }
}
