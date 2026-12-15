//! Original decode-budget provenance at a synchronous canonical admission boundary.

use super::{ActiveDecodeBudgetLayer, CounterOwner, DecodeResourceError, Error, budget_scope};
use std::cell::RefCell;

// The counter context can be reused or sent to another thread. Mint an
// allocation-free process identity for every observer boundary, independently
// of that context's counters and prepared-workspace attempt number. Exhaustion
// never wraps: a later boundary cannot establish resource provenance.
static LAST_BOUNDARY: super::AtomicU64 = super::AtomicU64::new(0);

fn next_boundary(sequence: &super::AtomicU64) -> Option<u64> {
    if cfg!(all(test, sumeragi_norito_mutation = "NC3")) {
        return Some(
            sequence
                .fetch_add(1, super::Ordering::Relaxed)
                .wrapping_add(1),
        );
    }
    sequence
        .try_update(
            super::Ordering::Relaxed,
            super::Ordering::Relaxed,
            |current| current.checked_add(1),
        )
        .ok()
        .map(|previous| previous + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BoundaryIdentity {
    root: u64,
    boundary: u64,
}

impl BoundaryIdentity {
    fn contains(self, origin: Self) -> bool {
        if cfg!(all(test, sumeragi_norito_mutation = "NC2")) {
            return true;
        }
        self.root == origin.root && self.boundary <= origin.boundary
    }
}

#[derive(Clone, Debug)]
struct BudgetFamily {
    counters: CounterOwner,
    attempt: u64,
}
impl BudgetFamily {
    fn same(&self, other: &Self) -> bool {
        self.attempt == other.attempt && self.counters.ptr_eq(&other.counters)
    }
}

#[derive(Clone)]
struct Observer {
    boundary: usize,
    protocol_start: usize,
    family: Option<BudgetFamily>,
    identity: Option<BoundaryIdentity>,
}

thread_local! {
    static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

struct Scope {
    previous: Option<Observer>,
}

impl Scope {
    fn enter() -> Self {
        let boundary = budget_scope::with_active(|layers| layers.len());
        let previous = OBSERVER.with(|slot| {
            let previous = slot.borrow_mut().take();
            let identity = next_boundary(&LAST_BOUNDARY).and_then(|boundary| {
                let root = match previous.as_ref() {
                    Some(parent) => parent.identity?.root,
                    None => boundary,
                };
                Some(BoundaryIdentity { root, boundary })
            });
            *slot.borrow_mut() = Some(Observer {
                boundary,
                protocol_start: previous
                    .as_ref()
                    .map_or(boundary, |value| value.protocol_start),
                family: previous.as_ref().and_then(|value| value.family.clone()),
                identity,
            });
            previous
        });
        Self { previous }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        OBSERVER.with(|slot| {
            let current = slot.borrow_mut().take();
            if let Some(previous) = self.previous.as_mut()
                && previous.family.is_none()
            {
                previous.family = current.and_then(|value| value.family);
            }
            *slot.borrow_mut() = self.previous.take();
        });
    }
}

/// Error origin established by one completed canonical decode attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeAttemptErrorKind {
    /// The decoder reported `AllocationFailed`; no allocation-pool release owner exists here.
    Allocator,
    /// The caller's admission budget or the configured ceiling on a validated slice refused it.
    EnclosingLimit,
    /// Invalid bytes, a protocol limit, or an error without current-attempt provenance.
    Invalid,
}

/// A canonical decoder error with its original non-wire resource classification.
#[derive(Debug)]
pub struct DecodeAttemptError {
    error: Error,
    kind: DecodeAttemptErrorKind,
    enclosing_layer: bool,
}

impl DecodeAttemptError {
    /// Return the origin established before the decoder's observer scope unwound.
    #[must_use]
    pub const fn kind(&self) -> DecodeAttemptErrorKind {
        self.kind
    }

    /// Whether a decode limit that was already live when this attempt began refused it.
    ///
    /// That is the configured ceiling on a validated slice, a caller's scope
    /// ([`DecodeAttemptErrorKind::EnclosingLimit`]), or a limit an
    /// enclosing decoder of the same root installed, such as the canonical budget of the frame
    /// that carries the bytes this attempt reads. [`Self::kind`] reports the latter as
    /// [`DecodeAttemptErrorKind::Invalid`]: it is a verdict about the enclosing decoder's input,
    /// not about these bytes. A decoder that keeps its own invalid input opaque must return such
    /// a refusal unchanged, whether or not an outer observer encloses it. An allocator failure
    /// and a refusal by a limit this attempt installed itself return `false`.
    #[must_use]
    pub const fn refused_by_enclosing_layer(&self) -> bool {
        self.enclosing_layer
    }

    /// Borrow the original decoder error without replacing its opaque scope provenance.
    #[must_use]
    pub const fn error(&self) -> &Error {
        &self.error
    }

    /// Return the original error, retaining any opaque scope provenance for an outer attempt.
    #[must_use]
    pub fn into_error(self) -> Error {
        self.error
    }

    /// Retain an original local refusal without allocating or reclassifying its scope.
    ///
    /// A clone shares the captured counter owner, attempt and observer identity. It
    /// remains the same refusal after scope retirement; it does not grant a later
    /// attempt authority to replay the error as a fresh local resource refusal.
    #[must_use]
    pub fn local_refusal(&self) -> Option<DecodeLocalRefusal> {
        let original = match (self.kind, &self.error) {
            (DecodeAttemptErrorKind::Allocator, Error::AllocationFailed { bytes }) => {
                LocalRefusal::Allocator { bytes: *bytes }
            }
            (DecodeAttemptErrorKind::EnclosingLimit, Error::ScopedDecodeResource(original)) => {
                LocalRefusal::Enclosing(original.clone())
            }
            (DecodeAttemptErrorKind::EnclosingLimit, Error::ConfiguredArchiveLimit(original)) => {
                LocalRefusal::Archive(*original)
            }
            _ => return None,
        };
        Some(DecodeLocalRefusal { original })
    }

    /// Move the captured local refusal into an opaque, allocation-free owner.
    ///
    /// # Errors
    /// Returns this unchanged attempt error for invalid bytes, protocol limits or
    /// resource errors without the original current-attempt scope provenance.
    pub fn into_local_refusal(self) -> Result<DecodeLocalRefusal, Self> {
        let original = match (self.kind, self.error) {
            (DecodeAttemptErrorKind::Allocator, Error::AllocationFailed { bytes }) => {
                LocalRefusal::Allocator { bytes }
            }
            (DecodeAttemptErrorKind::EnclosingLimit, Error::ScopedDecodeResource(original)) => {
                LocalRefusal::Enclosing(original)
            }
            (DecodeAttemptErrorKind::EnclosingLimit, Error::ConfiguredArchiveLimit(original)) => {
                LocalRefusal::Archive(original)
            }
            (kind, error) => {
                return Err(Self {
                    error,
                    kind,
                    enclosing_layer: self.enclosing_layer,
                });
            }
        };
        Ok(DecodeLocalRefusal { original })
    }
}

/// Diagnostic category of a retained canonical decoder refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeLocalRefusalKind {
    /// The decoder reported an allocator failure with the original byte demand.
    Allocator,
    /// A caller's budget or the configured ceiling on a validated slice refused it.
    EnclosingLimit,
}

/// Original non-wire decoder refusal, retained without a new heap allocation.
///
/// Only a captured [`DecodeAttemptError`] can produce this owner. Cloning shares
/// the existing counter control and preserves its original attempt and scope;
/// it creates neither an allocation pool nor a release notification. Diagnostic
/// fields cannot reconstruct this owner. `AllocationFailed` remains a public
/// decoder report trusted by [`classify_decode_attempt`], so the allocator case
/// retains that report's bytes without proving physical allocator provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeLocalRefusal {
    original: LocalRefusal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalRefusal {
    Allocator { bytes: u64 },
    Enclosing(ScopedDecodeResourceError),
    Archive(super::ArchiveLimitRefusal),
}

impl DecodeLocalRefusal {
    /// Return a diagnostic category without replacing the original refusal.
    #[must_use]
    pub const fn kind(&self) -> DecodeLocalRefusalKind {
        match &self.original {
            LocalRefusal::Allocator { .. } => DecodeLocalRefusalKind::Allocator,
            LocalRefusal::Enclosing(_) | LocalRefusal::Archive(_) => {
                DecodeLocalRefusalKind::EnclosingLimit
            }
        }
    }

    /// Original reported allocator demand, absent for an enclosing budget refusal.
    #[must_use]
    pub const fn allocation_bytes(&self) -> Option<u64> {
        match &self.original {
            LocalRefusal::Allocator { bytes } => Some(*bytes),
            LocalRefusal::Enclosing(_) | LocalRefusal::Archive(_) => None,
        }
    }

    /// Copy the diagnostic resource fields; these do not convey scope ownership.
    #[must_use]
    pub const fn resource_error(&self) -> DecodeResourceError {
        match &self.original {
            LocalRefusal::Allocator { bytes } => {
                DecodeResourceError::AllocationFailed { bytes: *bytes }
            }
            LocalRefusal::Enclosing(original) => original.resource(),
            LocalRefusal::Archive(original) => {
                DecodeResourceError::ConfiguredArchiveLimit(*original)
            }
        }
    }

    /// Move out the original error, retaining its opaque scope identity when present.
    #[must_use]
    pub fn into_error(self) -> Error {
        match self.original {
            LocalRefusal::Allocator { bytes } => Error::AllocationFailed { bytes },
            LocalRefusal::Enclosing(original) => Error::ScopedDecodeResource(original),
            LocalRefusal::Archive(original) => Error::ConfiguredArchiveLimit(original),
        }
    }
}

impl std::fmt::Display for DecodeLocalRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.resource_error(), formatter)
    }
}

impl std::error::Error for DecodeLocalRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.original {
            LocalRefusal::Enclosing(original) => Some(original),
            LocalRefusal::Archive(original) => Some(original),
            LocalRefusal::Allocator { .. } => None,
        }
    }
}

impl std::fmt::Display for DecodeAttemptError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, formatter)
    }
}

impl std::error::Error for DecodeAttemptError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Exact resource refusal emitted by a budget layer during canonical admission.
///
/// Construction is private to the budget owner. Reconstructing [`Error`] from
/// [`DecodeResourceError`] does not reconstruct this original scope identity.
/// Every observer in one root inherits the same protocol boundary. After checking
/// this original root and family, classification reads that boundary from the
/// current observer; it is not duplicated in each retained error. The exact
/// emitting layer remains part of the error, including for protocol refusals.
#[derive(Clone, Debug)]
pub struct ScopedDecodeResourceError {
    resource: DecodeResourceError,
    family: BudgetFamily,
    layer: usize,
    identity: BoundaryIdentity,
}

impl PartialEq for ScopedDecodeResourceError {
    fn eq(&self, other: &Self) -> bool {
        self.resource == other.resource
            && self.family.same(&other.family)
            && self.layer == other.layer
            && self.identity == other.identity
    }
}

impl Eq for ScopedDecodeResourceError {}

impl ScopedDecodeResourceError {
    pub(super) const fn resource(&self) -> DecodeResourceError {
        self.resource
    }

    pub(super) fn matches_enclosing_scope(&self) -> bool {
        OBSERVER.with(|slot| {
            slot.borrow().as_ref().is_some_and(|observer| {
                observer
                    .identity
                    .is_some_and(|identity| identity.contains(self.identity))
                    && observer
                        .family
                        .as_ref()
                        .is_some_and(|family| family.same(&self.family))
                    && self.layer < observer.boundary
                    && self.layer < observer.protocol_start
            })
        })
    }
}

impl std::fmt::Display for ScopedDecodeResourceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.resource, formatter)
    }
}

impl std::error::Error for ScopedDecodeResourceError {}

pub(super) fn note_fresh_budget(counters: &CounterOwner) {
    OBSERVER.with(|slot| {
        if let Some(observer) = slot.borrow_mut().as_mut()
            && observer.family.is_none()
        {
            observer.family = Some(BudgetFamily {
                counters: counters.clone(),
                attempt: counters.attempt.load(super::Ordering::Relaxed),
            });
        }
    });
}

pub(super) fn layers_in_order<'a>(
    layers: budget_scope::BudgetLayers<'a>,
) -> impl Iterator<Item = (usize, &'a ActiveDecodeBudgetLayer)> {
    // Rotating zero or one layer cannot reorder it, so skip the observer lookup.
    let split = if layers.len() <= 1 {
        0
    } else {
        OBSERVER.with(|slot| {
            slot.borrow()
                .as_ref()
                .map_or(0, |observer| observer.protocol_start.min(layers.len()))
        })
    };
    // Rotate indices before resolving the layers. Each counter is looked
    // up exactly once, including when the cached view is too small.
    (split..layers.len()).chain(0..split).map(move |index| {
        (
            index,
            layers
                .get(index)
                .expect("index from the active scope chain"),
        )
    })
}

/// Report the refusal of a budget walk whose layer at `refused` refused.
///
/// A frame's own canonical limits judge its bytes first, whatever carries them: a layer that was
/// live before the current attempt began (below its observer's boundary) yields to a layer the
/// attempt installed itself that would refuse the same operation. Only the attempt's own layers
/// that the walk has not reached yet are probed, with `probe`, which never charges, so every
/// counter is charged exactly as the walk left it. Without an observer, or when the refusing
/// layer is the attempt's own, this is [`budget_error`] of the refusing layer.
///
/// [`layers_in_order`] puts the layers of the root's protocol start before the caller's, so an
/// outer observer made the walk meet the carrying frame's layer before the carried frame's own,
/// while the carried frame's own came first without one. A frame invalid in itself and also over
/// its carrier's remaining budget was therefore its own invalid frame without an outer observer
/// and the carrier's failure with one (B15, review finding 1).
pub(super) fn walk_refusal<'a>(
    layers: budget_scope::BudgetLayers<'a>,
    refused: usize,
    counters: &CounterOwner,
    error: Error,
    probe: impl Fn(&'a ActiveDecodeBudgetLayer) -> Option<Error>,
) -> Error {
    let boundary = OBSERVER.with(|slot| slot.borrow().as_ref().map(|observer| observer.boundary));
    if let Some(boundary) = boundary.filter(|boundary| refused < *boundary) {
        let own = layers_in_order(layers)
            .skip_while(|(index, _)| *index != refused)
            .skip(1)
            .filter(|(index, _)| *index >= boundary)
            .find_map(|(index, layer)| probe(layer).map(|error| (index, layer, error)));
        if let Some((index, layer, own_error)) = own {
            return budget_error(index, &layer.budget.counters, own_error);
        }
    }
    budget_error(refused, counters, error)
}

pub(super) fn budget_error(layer: usize, counters: &CounterOwner, error: Error) -> Error {
    let Some(resource) = error.decode_resource_error() else {
        return error;
    };
    OBSERVER.with(|slot| {
        let mut observer = slot.borrow_mut();
        let Some(observer) = observer.as_mut() else {
            return error;
        };
        let Some(identity) = observer.identity else {
            return error;
        };
        // A direct JSON parser/writer may use only an already-active caller
        // context. Its real budget check supplies the original owner here;
        // an injected or reconstructed error cannot initialize this family.
        if cfg!(all(test, sumeragi_norito_mutation = "NC1")) && observer.family.is_none() {
            return error;
        }
        let family = observer.family.get_or_insert_with(|| BudgetFamily {
            counters: counters.clone(),
            attempt: counters.attempt.load(super::Ordering::Relaxed),
        });
        Error::ScopedDecodeResource(ScopedDecodeResourceError {
            resource,
            family: family.clone(),
            layer,
            identity,
        })
    })
}

/// Run a synchronous decoder and its canonical authentication under one admission observer.
///
/// Protocol-owned decode limits belong inside `decode`; caller-owned limits enclose this
/// call. The original decoder resource identity is captured before those scopes unwind.
/// This does not invent an allocation-pool wake source or classify reconstructed
/// budget-limit errors. A public [`Error::AllocationFailed`] is trusted as the
/// decoder's allocator report; this boundary does not authenticate its origin.
/// Direct parsers and checked writers preserve the same enclosing provenance as framed
/// decoders. If the process exhausts its non-repeating observer identities, subsequent
/// budget-layer errors fail classification closed as [`DecodeAttemptErrorKind::Invalid`].
pub fn classify_decode_attempt<T>(
    decode: impl FnOnce() -> Result<T, Error>,
) -> Result<T, DecodeAttemptError> {
    observe(|| decode().map_err(capture))
}

/// Run a decoder that installs limits derived from its own input under a fresh observer.
///
/// Use this where one value carries another canonical frame, such as a base64 JSON string,
/// and the nested decoder sets its limits from the carried bytes. A refusal by those limits
/// is a property of the input: it returns scoped to this call's observer, which has retired,
/// so no live caller ceiling, equal or not, can adopt it as a local refusal. A refusal by a
/// caller scope that was live before this call keeps the form it would have had without this
/// observer: scoped under an enclosing observer, plain otherwise. Allocator failures and every
/// other error pass through unchanged.
///
/// # Errors
/// Returns the nested decoder's error, attributed as described above.
pub fn decode_nested_attempt<T>(decode: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    if cfg!(all(test, sumeragi_norito_mutation = "NC16")) {
        return decode();
    }
    let enclosed = OBSERVER.with(|slot| slot.borrow().is_some());
    observe(|| {
        decode().map_err(|error| {
            let attempt = capture(error);
            match (attempt.kind, attempt.error) {
                // Without an enclosing observer a caller refusal is plain, as it was before.
                (DecodeAttemptErrorKind::EnclosingLimit, Error::ScopedDecodeResource(origin))
                    if !enclosed =>
                {
                    Error::from(origin.resource())
                }
                (_, error) => error,
            }
        })
    })
}

pub(super) fn observe<R>(body: impl FnOnce() -> R) -> R {
    let _scope = Scope::enter();
    body()
}

pub(super) fn capture(error: Error) -> DecodeAttemptError {
    let (kind, enclosing_layer) = match &error {
        Error::AllocationFailed { .. } => (DecodeAttemptErrorKind::Allocator, false),
        Error::ConfiguredArchiveLimit(_) => (DecodeAttemptErrorKind::EnclosingLimit, true),
        Error::ScopedDecodeResource(origin) => OBSERVER.with(|slot| {
            let observer = slot.borrow();
            let observer = observer
                .as_ref()
                .expect("original observer remains in scope");
            // A layer below this observer's boundary was live before the attempt began. Of
            // those, only the layers below the root's protocol start are the caller's.
            let enclosing_layer = observer
                .identity
                .is_some_and(|identity| identity.contains(origin.identity))
                && observer
                    .family
                    .as_ref()
                    .is_some_and(|family| family.same(&origin.family))
                && origin.layer < observer.boundary;
            let kind = if enclosing_layer && origin.layer < observer.protocol_start {
                DecodeAttemptErrorKind::EnclosingLimit
            } else {
                DecodeAttemptErrorKind::Invalid
            };
            (kind, enclosing_layer)
        }),
        _ => (DecodeAttemptErrorKind::Invalid, false),
    };
    DecodeAttemptError {
        error,
        kind,
        enclosing_layer,
    }
}

#[cfg(test)]
mod local_refusal_tests;
#[cfg(test)]
mod tests;
