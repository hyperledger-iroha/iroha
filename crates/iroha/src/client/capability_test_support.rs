//! Shared async-only injected transport for capability boundary tests.

use crate::http::{HttpTransport, Response, TransportFuture, TransportRequest};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

pub(super) type Responder =
    dyn Fn(&TransportRequest) -> eyre::Result<Response<Vec<u8>>> + Send + Sync;

pub(super) struct AsyncOnlyTransport {
    pub(super) responder: Box<Responder>,
    pub(super) requests: Arc<Mutex<Vec<TransportRequest>>>,
    pub(super) completed: Arc<AtomicUsize>,
    pub(super) delay: Duration,
}

impl std::fmt::Debug for AsyncOnlyTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AsyncOnlyTransport")
    }
}

impl HttpTransport for AsyncOnlyTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("capability operations must use asynchronous transport")
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            let response = (self.responder)(&request);
            self.requests.lock().unwrap().push(request);
            tokio::time::sleep(self.delay).await;
            self.completed.fetch_add(1, Ordering::SeqCst);
            response
        })
    }
}

/// Deterministic pending-I/O barrier for executor responsiveness tests.
///
/// The controller waits for dispatch to enter the async transport, then releases
/// it from a sibling future. Notifications retain one permit if the peer has
/// not yet polled; operating-system preemption cannot turn success into a race.
#[derive(Debug, Default)]
pub(super) struct TransportGate {
    entered: tokio::sync::Notify,
    released: tokio::sync::Notify,
}

impl TransportGate {
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(super) fn release(&self) {
        self.released.notify_one();
    }
}

/// Async-only test transport that cannot finish before a sibling releases it.
#[derive(Debug)]
pub(super) struct GatedTransport {
    pub(super) inner: AsyncOnlyTransport,
    pub(super) gate: Arc<TransportGate>,
}

impl HttpTransport for GatedTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("capability operations must use asynchronous transport")
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.gate.entered.notify_one();
            self.gate.released.notified().await;
            self.inner.send(request).await
        })
    }
}

/// Rebind `client` to a one-member multisig account that its own key joins.
///
/// The key binds the context as a member, but it is not the account's single
/// key, so every direct-signer operation refuses it
/// (`specs/account_id_commitment.md` section 6.2).
pub(super) fn multisig_member_context(client: &super::Client) -> super::Client {
    use iroha_data_model::account::{AccountId, MultisigMember, MultisigPolicy};
    let mut builder = client.to_builder();
    let member = MultisigMember::new(builder.key_pair.public_key().clone(), 1)
        .expect("valid multisig member");
    let policy = MultisigPolicy::new(1, vec![member]).expect("valid multisig policy");
    builder.account = AccountId::new_multisig(policy.clone());
    builder.account_multisig_policy = Some(policy);
    builder
        .build()
        .expect("a member key binds the multisig context")
}
