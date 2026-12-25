//! A relay on a loopback address, for tests that need real circuits.
//!
//! [`RelayRuntime::run`] opens no socket while the QUIC transport awaits qualification. Tests of
//! what runs above that transport, here and in other crates, start the same runtime through
//! [`RelayRuntime::serve_loopback`]. The module exists only in test builds and under the
//! `loopback-testing` feature. The daemon does not call it and no setting leads to it.
use super::RelayRuntime;
use crate::error::RelayError;
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, TokioRuntime};
use std::{
    future::pending,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};
use tokio::{
    runtime::{Builder, Runtime},
    sync::oneshot,
    task::JoinHandle,
};

/// A serving relay with an executor of its own. Dropping it abandons every circuit, as a killed
/// process would.
pub struct LoopbackRelay {
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    served: Option<JoinHandle<Result<(), RelayError>>>,
    executor: Option<Runtime>,
}

/// Wait until the relay is told to stop.
///
/// A dropped relay was not told. It must end like a killed process, so it never begins an orderly
/// end in the time that its executor needs to cancel the tasks.
async fn told_to_stop(stop: oneshot::Receiver<()>) -> io::Result<()> {
    match stop.await {
        Ok(()) => Ok(()),
        Err(_) => pending().await,
    }
}
impl RelayRuntime {
    /// Serve circuits on a free port of 127.0.0.1 in place of the configured listeners.
    ///
    /// # Errors
    /// Reports an executor or a socket that the system refuses.
    pub fn serve_loopback(self) -> Result<LoopbackRelay, RelayError> {
        self.serve_socket(|socket| socket)
    }

    /// Serve like [`Self::serve_loopback`], through the socket that `wrap` puts around the real
    /// one. Only this module's own tests can do that.
    #[cfg(test)]
    pub(in crate::runtime) fn serve_loopback_through(
        self,
        wrap: impl FnOnce(Arc<dyn AsyncUdpSocket>) -> Arc<dyn AsyncUdpSocket>,
    ) -> Result<LoopbackRelay, RelayError> {
        self.serve_socket(wrap)
    }

    fn serve_socket(
        self,
        wrap: impl FnOnce(Arc<dyn AsyncUdpSocket>) -> Arc<dyn AsyncUdpSocket>,
    ) -> Result<LoopbackRelay, RelayError> {
        let quic = |error: io::Error| RelayError::Quic(error.to_string());
        let executor = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(quic)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let socket = crate::udp_socket::bind(address).map_err(quic)?;
        let address = socket.local_addr().map_err(quic)?;
        let endpoint = {
            let _entered = executor.enter();
            let runtime: Arc<dyn quinn::Runtime> = Arc::new(TokioRuntime);
            let socket = wrap(runtime.wrap_udp_socket(socket).map_err(quic)?);
            let config = Some(self.server_config.clone());
            Endpoint::new_with_abstract_socket(EndpointConfig::default(), config, socket, runtime)
                .map_err(quic)?
        };
        let (stop, stopped) = oneshot::channel();
        let served =
            executor.spawn(async move { self.serve(endpoint, None, told_to_stop(stopped)).await });
        Ok(LoopbackRelay {
            address,
            stop: Some(stop),
            served: Some(served),
            executor: Some(executor),
        })
    }
}
impl LoopbackRelay {
    /// Address that members dial.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// Tasks that the relay has started and that have not ended.
    #[cfg(test)]
    pub(in crate::runtime) fn alive_tasks(&self) -> usize {
        let executor = self.executor.as_ref().expect("a relay that serves");
        executor.metrics().num_alive_tasks()
    }

    /// End the relay in order, as the daemon does when it is told to.
    ///
    /// Open circuits have `shutdown.drain_timeout_millis` for their work. Then the circuits and the
    /// compliance log complete their records. Nothing of the relay is left when this returns. Its
    /// durable stores are free then, so a relay with the same configuration can start.
    ///
    /// # Panics
    /// Panics if the relay had already ended by itself.
    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            // Without a receiver the relay has ended already. The result below says why.
            let _ = stop.send(());
        }
        if let Some(served) = self.served.take() {
            served
                .await
                .expect("the relay task ends")
                .expect("the relay ends in order");
        }
        self.release().await;
    }

    /// End the relay like a killed process: nothing drains and nothing is completed. Its durable
    /// stores are free when this returns.
    #[cfg(test)]
    pub(in crate::runtime) async fn kill(mut self) {
        self.release().await;
        let served = self.served.take().expect("a relay that serves");
        assert!(
            served.await.is_err_and(|ended| ended.is_cancelled()),
            "the relay ended before it was killed"
        );
    }

    async fn release(&mut self) {
        if let Some(executor) = self.executor.take() {
            // An executor cannot be dropped on a thread of another one, except where blocking is
            // allowed.
            let _ = tokio::task::spawn_blocking(move || drop(executor)).await;
        }
    }
}
impl Drop for LoopbackRelay {
    fn drop(&mut self) {
        if let Some(executor) = self.executor.take() {
            executor.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt as _;

    #[test]
    fn only_a_message_stops_the_relay() {
        let (stop, stopped) = oneshot::channel();
        stop.send(()).expect("a receiver");
        assert!(matches!(told_to_stop(stopped).now_or_never(), Some(Ok(()))));

        let (stop, stopped) = oneshot::channel();
        drop(stop);
        assert!(
            told_to_stop(stopped).now_or_never().is_none(),
            "a dropped relay must not end in order"
        );
    }
}
