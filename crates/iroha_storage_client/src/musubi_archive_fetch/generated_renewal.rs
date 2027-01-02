//! Hold a generated publication's exact CAR producer at an acknowledged later session.
//! A fresh, authenticated owner poll can release only the waiter already present.
use super::{
    AccountTokenCollection, AuthenticatedMusubiArchiveFetchClientV1, CarBuildPlan, ManifestDigest,
    MusubiArchiveCommitmentV1, MusubiArchiveRuntimeErrorV1 as Error, ProviderId,
    build_time_remaining, permanent, retryable,
};
use std::{
    io::{self, Read},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

pub(super) struct PaidRequest {
    pub(super) operation: [u8; 32],
    pub(super) renewal: Option<Arc<Gate>>,
}

/// A generated publication's authenticated reader and its single collection handle.
pub struct GeneratedReadbackV1 {
    /// Dropping the reader interrupts any pending renewal before joining its producer.
    pub reader: Box<dyn Read + Send>,
    /// Keep with the exact authenticated operation through completion or cancellation.
    pub renewal: GeneratedReadbackRenewalV1,
}

/// Signals a single running CAR. Dropping the handle cancels any outstanding renewal wait.
pub struct GeneratedReadbackRenewalV1(Arc<Gate>);

impl GeneratedReadbackRenewalV1 {
    /// Resolve the current provider for a foreground poll without competing with
    /// the CAR producer for the same native finality cursor.
    ///
    /// # Errors
    /// A mint holding the discovery slot is an ordinary temporary refusal. A free
    /// slot still requires the original independent discovery and origin checks.
    pub fn resolve_current_origin(
        &self,
        client: &AuthenticatedMusubiArchiveFetchClientV1,
        provider: ProviderId,
    ) -> Result<String, Error> {
        let _slot = self
            .0
            .discovery
            .try_lock()
            .map_err(|_| retryable("MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_BUSY"))?;
        client.resolve_provider_gateway_origin(provider)
    }

    /// Call once after authenticating the same owner and checking its current target.
    /// A poll without an acknowledged waiter conveys no future permission.
    pub fn poll(&self) {
        let poll = Instant::now();
        if let Ok(mut phase) = self.0.phase.lock()
            && let Phase::Waiting { since, until } = *phase
            && since <= poll
            && Instant::now() < until
        {
            *phase = Phase::Granted;
            self.0.changed.notify_one();
        }
    }
}

impl Drop for GeneratedReadbackRenewalV1 {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl AuthenticatedMusubiArchiveFetchClientV1 {
    /// Open a generated account readback with owner polling for later token sessions.
    /// The initial session has the same one-attempt semantics as ordinary paid readback.
    ///
    /// # Errors
    /// Rejects other transports, invalid operations and the same plan or token failures
    /// as [Self::open_authenticated_car_for_readback].
    pub fn open_generated_readback(
        &mut self,
        pin_manifest: &ManifestDigest,
        provider: ProviderId,
        commitment: &MusubiArchiveCommitmentV1,
        plan: &CarBuildPlan,
        operation: [u8; 32],
    ) -> Result<GeneratedReadbackV1, Error> {
        if self.generated_readback_timeout().is_none() || operation == [0; 32] {
            return Err(permanent("MUSUBI_ARCHIVE_PAID_OPERATION_INVALID"));
        }
        let gate = Arc::new(Gate::default());
        let reader = self.open_car(
            pin_manifest,
            provider,
            commitment,
            plan,
            Some(PaidRequest {
                operation,
                renewal: Some(Arc::clone(&gate)),
            }),
        )?;
        Ok(GeneratedReadbackV1 {
            reader: Box::new(CancellableReader {
                gate: Arc::clone(&gate),
                reader,
            }),
            renewal: GeneratedReadbackRenewalV1(gate),
        })
    }
}

struct CancellableReader {
    gate: Arc<Gate>,
    reader: Box<dyn Read + Send>,
}

impl Read for CancellableReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.reader.read(bytes)
    }
}

impl Drop for CancellableReader {
    fn drop(&mut self) {
        // The bounded channel reader joins the producer in its own destructor.
        self.gate.cancel();
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Waiting {
        since: Instant,
        until: Instant,
    },
    Granted,
    Cancelled,
}

#[derive(Default)]
pub(super) struct Gate {
    // Both callbacks share the same native cursor and projection charge. Only the
    // producer can wait here. Foreground discovery never waits for a network call.
    discovery: Mutex<()>,
    phase: Mutex<Phase>,
    changed: Condvar,
}

fn cancelled() -> Error {
    retryable("MUSUBI_ARCHIVE_RENEWAL_CANCELLED")
}

fn expired() -> Error {
    retryable("MUSUBI_ARCHIVE_RENEWAL_DEADLINE")
}

impl Gate {
    fn ensure_active(&self) -> Result<(), Error> {
        match *self.phase.lock().map_err(|_| cancelled())? {
            Phase::Cancelled => Err(cancelled()),
            _ => Ok(()),
        }
    }

    fn cancel(&self) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Cancelled;
        self.changed.notify_all();
    }

    fn wait_for_owner(&self, until: Instant) -> Result<(), Error> {
        let mut phase = self.phase.lock().map_err(|_| cancelled())?;
        if !matches!(*phase, Phase::Idle) {
            return Err(cancelled());
        }
        *phase = Phase::Waiting {
            since: Instant::now(),
            until,
        };
        loop {
            if matches!(*phase, Phase::Cancelled) {
                return Err(cancelled());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                *phase = Phase::Cancelled;
                return Err(expired());
            }
            if matches!(*phase, Phase::Granted) {
                // Consume before leaving the lock. No grant can accumulate while minting.
                *phase = Phase::Idle;
                return Ok(());
            }
            (phase, _) = self
                .changed
                .wait_timeout(phase, left)
                .map_err(|_| cancelled())?;
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum RequestLimit<'a> {
    Build {
        deadline: Instant,
        http_limit: Duration,
    },
    Renewal {
        until: Instant,
        gate: &'a Gate,
    },
}

impl RequestLimit<'_> {
    pub(super) fn remaining(self) -> Result<Duration, Error> {
        match self {
            Self::Build {
                deadline,
                http_limit,
            } => Ok(build_time_remaining(deadline)?.min(http_limit)),
            Self::Renewal { until, gate } => {
                gate.ensure_active()?;
                until
                    .checked_duration_since(Instant::now())
                    .filter(|left| !left.is_zero())
                    .ok_or_else(expired)
            }
        }
    }
}

pub(super) fn collect_session<T>(
    mode: AccountTokenCollection,
    chunk: usize,
    gate: Option<&Gate>,
    timeout: Duration,
    mut mint: impl FnMut(Option<([u8; 32], u64)>, Option<RequestLimit<'_>>) -> Result<T, Error>,
) -> Result<T, Error> {
    let active =
        gate.filter(|_| chunk > 0 && matches!(mode, AccountTokenCollection::Publication(_)));
    // Hold the lane while the fresh discovery projection is alive, never while
    // waiting for an acknowledgement to be collected. Dropping the handle can
    // cancel a producer even during discovery.
    let slot = active
        .map(|gate| gate.discovery.lock().map_err(|_| cancelled()))
        .transpose()?;
    if let Some(gate) = active {
        gate.ensure_active()?;
    }
    let first = mode.collect(|operation, deadline| {
        mint(
            operation.map(|id| (id, chunk as u64)),
            deadline.map(|deadline| RequestLimit::Build {
                deadline,
                http_limit: timeout,
            }),
        )
    });
    drop(slot);
    let (AccountTokenCollection::Publication(operation), Some(gate)) = (mode, active) else {
        return first;
    };
    match first {
        Err(error) if error.is_account_token_pending() => {}
        Err(error) => return Err(error),
        Ok(token) => {
            gate.ensure_active()?;
            return Ok(token);
        }
    }

    // Retain the exact immutable factory, session boundary and canonical writer stack.
    // Further acknowledgements share one deadline measured from the original ACK.
    let binding = (operation, chunk as u64);
    let until = Instant::now().checked_add(timeout).ok_or_else(expired)?;
    let limit = RequestLimit::Renewal { until, gate };
    loop {
        gate.wait_for_owner(until)?;
        let _slot = gate.discovery.lock().map_err(|_| cancelled())?;
        limit.remaining()?;
        match mint(Some(binding), Some(limit)) {
            Err(error) if error.is_account_token_pending() => {}
            Err(error) => return Err(error),
            Ok(token) => {
                limit.remaining()?;
                return Ok(token);
            }
        }
    }
}

#[cfg(test)]
mod tests;
