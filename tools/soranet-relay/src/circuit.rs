//! Circuit registry and padding budget of the SoraNet relay runtime.
use crate::{
    capability::{ConstantRateCapability, KemId, NegotiatedCapabilities, SignatureId},
    config::{CONGESTION_MAX_ACTIVE_CIRCUITS_V1, PaddingConfig},
    metrics::Metrics,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::warn;
/// Tracks active circuits for introspection/debugging.
#[derive(Debug)]
pub struct CircuitRegistry {
    next_id: AtomicU64,
    max_entries: usize,
    /// Constant-rate circuits that may be open.
    neighbor_cap: u16,
    /// Shows how many of them are open.
    metrics: Arc<Metrics>,
    inner: RwLock<CircuitRegistryInner>,
    unavailable: AtomicBool,
}
#[derive(Debug, Default)]
struct CircuitRegistryInner {
    entries: HashMap<u64, CircuitState>,
    constant_rate_active: u64,
}
#[derive(Debug, Clone)]
pub struct CircuitState {
    /// Remote socket address associated with the circuit.
    pub remote: SocketAddr,
    /// Instant when the circuit was registered.
    pub opened_at: Instant,
    /// Negotiated KEM identifier.
    pub kem: KemId,
    /// Negotiated signature suites.
    pub signatures: Vec<KemSignature>,
    /// Padding cell size agreed for the circuit.
    pub padding: u16,
    /// Optional constant-rate capability details.
    pub constant_rate: Option<ConstantRateCapability>,
}
#[derive(Debug, Clone, Copy)]
pub struct KemSignature {
    /// Signature algorithm identifier.
    pub id: SignatureId,
    /// Whether the signature algorithm was marked required.
    pub required: bool,
}
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CircuitAdmissionError {
    /// The relay reached the configured constant-rate neighbor cap.
    #[error("constant-rate neighbor cap {limit} reached")]
    ConstantRateNeighborCap { limit: u16 },
    /// The relay reached the bounded circuit-registry entry corridor.
    #[error("circuit registry capacity {limit} reached")]
    CircuitCapacity { limit: usize },
    /// The bounded registry could not reserve storage for another circuit.
    #[error("circuit registry memory capacity is unavailable")]
    MemoryCapacity,
    /// Circuit registry state is unavailable and cannot make an admission decision.
    #[error("circuit registry state is unavailable")]
    StateUnavailable,
}
/// One admitted circuit.
///
/// Dropping it releases the entry, its place under the neighbour cap and the
/// gauge in one step. A cancelled or panicking circuit therefore leaves nothing
/// behind.
#[derive(Debug)]
pub struct CircuitRegistration {
    registry: Arc<CircuitRegistry>,
    id: u64,
}
impl CircuitRegistration {
    /// Identifier of the circuit. No other circuit of this process gets it.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }
    /// Release the circuit now and return what was recorded at its admission.
    #[must_use]
    pub fn close(self) -> Option<CircuitState> {
        self.registry.remove(self.id)
    }
}
impl Drop for CircuitRegistration {
    fn drop(&mut self) {
        let _ = self.registry.remove(self.id);
    }
}
impl CircuitRegistry {
    /// Create a registry that admits at most `max_entries` circuits, of which
    /// `neighbor_cap` may be constant-rate, and shows the latter in `metrics`.
    #[must_use]
    pub fn new(max_entries: usize, neighbor_cap: u16, metrics: Arc<Metrics>) -> Self {
        Self {
            next_id: AtomicU64::new(0),
            max_entries: max_entries.clamp(1, CONGESTION_MAX_ACTIVE_CIRCUITS_V1),
            neighbor_cap,
            metrics,
            inner: RwLock::new(CircuitRegistryInner::default()),
            unavailable: AtomicBool::new(false),
        }
    }
    /// Admit one circuit for as long as the returned registration exists.
    ///
    /// # Errors
    /// Reports the limit that is reached, or unusable registry state.
    pub fn admit(
        self: &Arc<Self>,
        remote: SocketAddr,
        negotiated: &NegotiatedCapabilities,
    ) -> Result<CircuitRegistration, CircuitAdmissionError> {
        if self.unavailable.load(Ordering::Acquire) {
            return Err(CircuitAdmissionError::StateUnavailable);
        }
        let mut guard = self.inner.write().map_err(|_| {
            self.mark_unavailable();
            CircuitAdmissionError::StateUnavailable
        })?;
        if guard.entries.len() >= self.max_entries {
            return Err(CircuitAdmissionError::CircuitCapacity {
                limit: self.max_entries,
            });
        }
        let is_constant_rate = negotiated.constant_rate.is_some();
        if is_constant_rate && guard.constant_rate_active >= u64::from(self.neighbor_cap) {
            return Err(CircuitAdmissionError::ConstantRateNeighborCap {
                limit: self.neighbor_cap,
            });
        }
        guard
            .entries
            .try_reserve(1)
            .map_err(|_| CircuitAdmissionError::MemoryCapacity)?;
        let mut signatures = Vec::new();
        signatures
            .try_reserve_exact(negotiated.signatures.len())
            .map_err(|_| CircuitAdmissionError::MemoryCapacity)?;
        signatures.extend(negotiated.signatures.iter().map(|sig| KemSignature {
            id: sig.id,
            required: sig.required,
        }));
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let state = CircuitState {
            remote,
            opened_at: Instant::now(),
            kem: negotiated.kem.id,
            signatures,
            padding: negotiated.padding,
            constant_rate: negotiated.constant_rate,
        };
        if is_constant_rate {
            guard.constant_rate_active = guard.constant_rate_active.saturating_add(1);
        }
        guard.entries.insert(id, state);
        self.show_neighbors(&guard);
        Ok(CircuitRegistration {
            registry: Arc::clone(self),
            id,
        })
    }
    /// Update the gauge while the entries are locked. Otherwise two circuits
    /// could report their counts in the wrong order.
    fn show_neighbors(&self, entries: &CircuitRegistryInner) {
        self.metrics
            .set_constant_rate_active_neighbors(entries.constant_rate_active);
    }
    fn mark_unavailable(&self) {
        if !self.unavailable.swap(true, Ordering::AcqRel) {
            warn!("circuit registry state poisoned; rejecting future circuit admission");
        }
    }
    fn remove(&self, circuit_id: u64) -> Option<CircuitState> {
        let mut guard = match self.inner.write() {
            Ok(guard) => guard,
            Err(error) => {
                // Admission is permanently disabled by the latch, but cleanup
                // still needs a best-effort path that cannot panic in Drop or
                // connection-shutdown handling.
                self.mark_unavailable();
                error.into_inner()
            }
        };
        let state = guard.entries.remove(&circuit_id)?;
        if state.constant_rate.is_some() {
            guard.constant_rate_active = guard.constant_rate_active.saturating_sub(1);
            self.show_neighbors(&guard);
        }
        Some(state)
    }
    /// Returns the number of active circuits currently tracked.
    #[must_use]
    pub fn active_len(&self) -> usize {
        let guard = match self.inner.read() {
            Ok(guard) => guard,
            Err(error) => {
                self.mark_unavailable();
                error.into_inner()
            }
        };
        guard.entries.len()
    }
}
/// Token bucket limiting padding egress per second with burst allowance.
#[derive(Debug)]
pub struct PaddingBudget {
    limit_per_sec: u64,
    burst_bytes: u64,
    state: Mutex<TokenBucketState>,
    unavailable: AtomicBool,
}
#[derive(Debug)]
struct TokenBucketState {
    last_refill: Instant,
    tokens: u64,
}
impl TokenBucketState {
    /// Add the whole bytes earned since the last refill.
    ///
    /// Time that has not yet earned a whole byte stays on the clock.
    /// Otherwise frequent callers would lose it and get less than the limit.
    fn refill(&mut self, limit_per_sec: u64, burst_bytes: u64, now: Instant) {
        const NANOS_PER_SEC: u128 = 1_000_000_000;
        let limit = u128::from(limit_per_sec);
        let elapsed = now.saturating_duration_since(self.last_refill).as_nanos();
        let added = limit * elapsed / NANOS_PER_SEC;
        if added == 0 {
            return;
        }
        let tokens = (u128::from(self.tokens) + added).min(u128::from(burst_bytes));
        self.tokens = u64::try_from(tokens).unwrap_or(burst_bytes);
        // Rounding the cost up keeps the total at or below the limit. The
        // remainder is always shorter than a second.
        let unspent = elapsed - (added * NANOS_PER_SEC).div_ceil(limit);
        self.last_refill = u64::try_from(unspent)
            .ok()
            .and_then(|nanos| now.checked_sub(Duration::from_nanos(nanos)))
            .unwrap_or(now);
    }
}
impl PaddingBudget {
    /// Create a new token bucket limiting padding bytes per second.
    #[must_use]
    pub fn new(limit_per_sec: u64, burst_bytes: u64) -> Self {
        let burst = burst_bytes.max(limit_per_sec).max(1);
        Self {
            limit_per_sec,
            burst_bytes: burst,
            state: Mutex::new(TokenBucketState {
                last_refill: Instant::now(),
                tokens: burst,
            }),
            unavailable: AtomicBool::new(false),
        }
    }
    /// Build a [`PaddingBudget`] from the relay padding configuration when enabled.
    #[must_use]
    pub fn from_config(config: &PaddingConfig) -> Option<Self> {
        let limit = config.global_rate_limit_bytes_per_sec;
        if limit == 0 {
            return None;
        }
        let mut burst = if config.burst_bytes == 0 {
            limit
        } else {
            config.burst_bytes
        };
        let min_cell = u64::from(config.cell_size);
        if burst < min_cell {
            burst = min_cell;
        }
        Some(Self::new(limit, burst))
    }
    /// Attempt to reserve `cost` bytes from the bucket.
    ///
    /// Returns `Ok(true)` when sufficient tokens exist, `Ok(false)` when the
    /// bounded rate is exhausted, and [`PaddingBudgetError::StateUnavailable`]
    /// when the accounting state can no longer make a trustworthy decision.
    pub fn try_acquire(&self, cost: u64, now: Instant) -> Result<bool, PaddingBudgetError> {
        if self.limit_per_sec == 0 {
            return Ok(true);
        }
        if self.unavailable.load(Ordering::Acquire) {
            return Err(PaddingBudgetError::StateUnavailable);
        }
        let mut guard = self.state.lock().map_err(|_| {
            if !self.unavailable.swap(true, Ordering::AcqRel) {
                warn!("padding budget state poisoned; rejecting future cover-traffic accounting");
            }
            PaddingBudgetError::StateUnavailable
        })?;
        guard.refill(self.limit_per_sec, self.burst_bytes, now);
        if guard.tokens >= cost {
            guard.tokens -= cost;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    #[must_use]
    pub fn limit_per_sec(&self) -> u64 {
        self.limit_per_sec
    }
    #[must_use]
    pub fn burst_bytes(&self) -> u64 {
        self.burst_bytes
    }
}
/// Errors returned by global padding-budget accounting.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum PaddingBudgetError {
    /// Token-bucket state is unavailable and cover-traffic policy cannot continue safely.
    #[error("padding budget state is unavailable")]
    StateUnavailable,
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability::{ConstantRateMode, KemAdvertisement, SignatureAdvertisement},
        constant_rate::CONSTANT_RATE_CELL_BYTES,
    };
    use std::{
        net::{IpAddr, Ipv4Addr},
        time::Duration,
    };
    fn sample_negotiated() -> NegotiatedCapabilities {
        NegotiatedCapabilities {
            kem: KemAdvertisement {
                id: KemId::MlKem768,
                required: true,
            },
            signatures: vec![SignatureAdvertisement {
                id: SignatureId::Dilithium3,
                required: true,
            }],
            padding: 1024,
            descriptor_commit: None,
            grease: Vec::new(),
            constant_rate: None,
        }
    }
    fn strict_constant_rate() -> ConstantRateCapability {
        ConstantRateCapability {
            version: 1,
            mode: ConstantRateMode::Strict,
            cell_bytes: CONSTANT_RATE_CELL_BYTES as u16,
        }
    }
    fn constant_rate_negotiated() -> NegotiatedCapabilities {
        NegotiatedCapabilities {
            constant_rate: Some(strict_constant_rate()),
            ..sample_negotiated()
        }
    }
    fn capped_registry(cap: u16) -> (Arc<CircuitRegistry>, Arc<Metrics>) {
        let metrics = Arc::new(Metrics::new());
        let registry = Arc::new(CircuitRegistry::new(64, cap, Arc::clone(&metrics)));
        (registry, metrics)
    }
    fn neighbors(metrics: &Metrics) -> u64 {
        metrics.snapshot().constant_rate_active_neighbors
    }
    #[test]
    fn registration_holds_the_neighbor_cap_and_the_gauge() {
        let (registry, metrics) = capped_registry(2);
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4040);
        let strict = constant_rate_negotiated();
        let first = registry.admit(remote, &strict).expect("first neighbour");
        let second = registry.admit(remote, &strict).expect("second neighbour");
        assert_ne!(first.id(), second.id());
        assert_eq!(neighbors(&metrics), 2);
        assert_eq!(
            registry.admit(remote, &strict).map(|circuit| circuit.id()),
            Err(CircuitAdmissionError::ConstantRateNeighborCap { limit: 2 })
        );
        let plain = registry
            .admit(remote, &sample_negotiated())
            .expect("the cap covers constant-rate circuits only");
        assert_eq!((registry.active_len(), neighbors(&metrics)), (3, 2));
        let state = first.close().expect("state of an open circuit");
        assert!(state.constant_rate.is_some());
        assert_eq!((registry.active_len(), neighbors(&metrics)), (2, 1));
        let third = registry.admit(remote, &strict).expect("released place");
        assert_eq!(neighbors(&metrics), 2);
        drop((second, plain, third));
        assert_eq!((registry.active_len(), neighbors(&metrics)), (0, 0));
    }
    #[tokio::test]
    async fn cancelled_and_panicking_circuits_release_their_registration() {
        let (registry, metrics) = capped_registry(1);
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4040);
        let strict = constant_rate_negotiated();
        let circuit = registry.admit(remote, &strict).expect("admitted");
        let task = tokio::spawn(async move {
            let _circuit = circuit;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        assert_eq!(neighbors(&metrics), 1);
        task.abort();
        assert!(task.await.expect_err("aborted").is_cancelled());
        assert_eq!((registry.active_len(), neighbors(&metrics)), (0, 0));

        let circuit = registry
            .admit(remote, &strict)
            .expect("the place is free again");
        let task = tokio::spawn(async move {
            let _circuit = circuit;
            panic!("injected circuit failure");
        });
        assert!(task.await.expect_err("panicked").is_panic());
        assert_eq!((registry.active_len(), neighbors(&metrics)), (0, 0));
        drop(registry.admit(remote, &strict).expect("still admits"));
    }
    #[test]
    fn concurrent_circuits_leave_the_gauge_exact() {
        const CAP: u16 = 3;
        let (registry, metrics) = capped_registry(CAP);
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4040);
        let kept = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let strict = constant_rate_negotiated();
                        let mut last = None;
                        for _ in 0..2_000 {
                            last = registry.admit(remote, &strict).ok();
                            assert!(neighbors(&metrics) <= u64::from(CAP));
                        }
                        last
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|worker| worker.join().expect("worker"))
                .collect::<Vec<_>>()
        });
        assert_eq!(neighbors(&metrics), kept.len() as u64);
        assert_eq!(registry.active_len(), kept.len());
        drop(kept);
        assert_eq!(neighbors(&metrics), 0);
    }
    /// Total granted when one byte is requested every `step` for `period`.
    fn bytes_granted(limit: u64, step: Duration, period: Duration) -> u64 {
        let budget = PaddingBudget::new(limit, limit);
        let start = budget.state.lock().expect("bucket").last_refill;
        assert!(
            budget
                .try_acquire(budget.burst_bytes(), start)
                .expect("empty the bucket")
        );
        let mut granted = 0;
        let mut at = Duration::ZERO;
        while at < period {
            at += step;
            while budget.try_acquire(1, start + at).expect("budget state") {
                granted += 1;
            }
        }
        granted
    }
    #[test]
    fn padding_budget_keeps_time_that_has_not_earned_a_byte() {
        // At 1,000 bytes/s one byte takes 1 ms. A refill that forgets the
        // remainder grants one byte per 1.9 ms call, which is 53% of the limit.
        let granted = bytes_granted(
            1_000,
            Duration::from_micros(1_900),
            Duration::from_micros(19_000_000),
        );
        assert_eq!(granted, 19_000);
        for (limit, step) in [(7, 90), (1_333, 777), (999_983, 13), (3_000_000_000, 1)] {
            let period = Duration::from_micros(step * 1_000);
            let granted = u128::from(bytes_granted(limit, Duration::from_micros(step), period));
            let earned = u128::from(limit) * period.as_micros() / 1_000_000;
            assert!(granted <= earned, "limit {limit}: {granted} > {earned}");
            // Rounding costs less than one nanosecond for each refill.
            let rounding = u128::from(limit) * 1_000 / 1_000_000_000 + 1;
            assert!(
                granted + rounding >= earned,
                "limit {limit}: {granted} < {earned}"
            );
        }
    }
    #[test]
    fn registry_rejects_before_exceeding_its_entry_corridor() {
        let registry = Arc::new(CircuitRegistry::new(2, 1, Arc::new(Metrics::new())));
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4_433);
        let negotiated = sample_negotiated();
        let admitted = [(); 2].map(|()| {
            registry
                .admit(remote, &negotiated)
                .expect("entry inside the exact corridor")
        });
        assert_eq!(
            registry
                .admit(remote, &negotiated)
                .map(|circuit| circuit.id()),
            Err(CircuitAdmissionError::CircuitCapacity { limit: 2 }),
            "max + 1 must fail before insertion"
        );
        assert_eq!(registry.active_len(), 2);
        drop(admitted);
        assert_eq!(registry.active_len(), 0);
        assert!(registry.admit(remote, &negotiated).is_ok());
    }
    #[test]
    fn padding_budget_blocks_when_exhausted() {
        let budget = PaddingBudget::new(1024, 2048);
        let now = Instant::now();
        assert_eq!(budget.try_acquire(1024, now), Ok(true));
        assert_eq!(budget.try_acquire(1024, now), Ok(true));
        assert_eq!(budget.try_acquire(1024, now), Ok(false));
    }
    #[test]
    fn padding_budget_refills_after_interval() {
        let budget = PaddingBudget::new(1024, 2048);
        let now = Instant::now();
        assert_eq!(budget.try_acquire(1024, now), Ok(true));
        let later = now + Duration::from_millis(1_000);
        assert_eq!(budget.try_acquire(1024, later), Ok(true));
    }
    #[test]
    fn padding_budget_from_config_enforces_cell_floor() {
        let config = PaddingConfig {
            cell_size: 1500,
            max_idle_millis: 250,
            global_rate_limit_bytes_per_sec: 512,
            burst_bytes: 0,
        };
        let budget = PaddingBudget::from_config(&config).expect("budget enabled");
        let now = Instant::now();
        assert_eq!(budget.try_acquire(1500, now), Ok(true));
    }
    #[test]
    fn poisoned_padding_budget_latches_state_unavailable() {
        let budget = Arc::new(PaddingBudget::new(1024, 2048));
        let poison_target = Arc::clone(&budget);
        let poisoned = std::thread::spawn(move || {
            let _guard = poison_target.state.lock().expect("padding budget lock");
            panic!("poison padding budget state");
        })
        .join();
        assert!(poisoned.is_err(), "poisoning worker must panic");

        assert_eq!(
            budget.try_acquire(1024, Instant::now()),
            Err(PaddingBudgetError::StateUnavailable)
        );
        budget.state.clear_poison();
        assert_eq!(
            budget.try_acquire(1024, Instant::now()),
            Err(PaddingBudgetError::StateUnavailable),
            "clearing the mutex poison bit must not reopen cover-traffic accounting"
        );
    }
    #[test]
    fn poisoned_registry_rejects_future_admission_and_cleanup_does_not_panic() {
        let (registry, metrics) = capped_registry(1);
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4_436);
        let circuit = registry
            .admit(remote, &constant_rate_negotiated())
            .expect("initial registry insert");
        assert_eq!(neighbors(&metrics), 1);
        let poison_target = Arc::clone(&registry);
        let poisoned = std::thread::spawn(move || {
            let _guard = poison_target.inner.write().expect("circuit registry lock");
            panic!("poison circuit registry state");
        })
        .join();
        assert!(poisoned.is_err(), "poisoning worker must panic");

        let next_remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4_437);
        assert_eq!(
            registry
                .admit(next_remote, &sample_negotiated())
                .map(|circuit| circuit.id()),
            Err(CircuitAdmissionError::StateUnavailable)
        );
        assert!(
            circuit.close().is_some(),
            "cleanup should recover the poisoned guard without panicking"
        );
        assert_eq!((registry.active_len(), neighbors(&metrics)), (0, 0));
        registry.inner.clear_poison();
        assert_eq!(
            registry
                .admit(next_remote, &sample_negotiated())
                .map(|circuit| circuit.id()),
            Err(CircuitAdmissionError::StateUnavailable),
            "clearing the lock poison bit must not reopen admission"
        );
    }
}
