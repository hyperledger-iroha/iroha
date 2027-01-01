//! Obligations registered through the kernel and migration cursors
//! (`specs/live_runtime_upgrades.md` §5.4, §7.2).
//!
//! An effect that leaves work behind registers it with the kernel of its root. A registration
//! commits to the exact instructions that complete the obligation, its terminal effects, and
//! captures their completion closure from the selection the root executes at that moment
//! ([`CompletionCaptureV1`]): the implementation each terminal effect resolves to, the
//! implementation every interface those implementations invoke resolves to, and the kernel,
//! profiles and host profiles they run under.
//!
//! While the obligation is live, the kernel keeps that settlement authority:
//!
//! - when its owner issues one of the committed instructions, it runs although the definitions
//!   behind it have admission closed or are completion-only, once;
//! - a changed binding leaves the captured implementation executable in its retained context;
//!   removing required definitions or changing root-wide execution profiles still lapses.
//!
//! A capability is narrow. It covers only the exact instructions committed at registration, each
//! once, only for its owner and until it expires, so it creates no new work. An owner holds one
//! obligation, and registering again replaces it under the bindings the root then executes.
//! Registration never changes the selection, so it cannot invalidate a scheduled change set.
//!
//! A contract cannot call the kernel under the first-release ABI, whose descriptor fixes every
//! syscall and operation tag. The account that controls a contract's lifecycle therefore
//! registers the obligation for it, the contract's subject account owns it, and the committed
//! instructions the contract itself queues complete it.
//!
//! A migration is the kernel's own obligation. Its committed [`MigrationRecordV1`] holds the
//! cursor that survives restarts and suspension until the old storage is retired.

use std::collections::BTreeSet;

use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBuffer, ChargedBufferError};
use iroha_crypto::Hash;
use norito::codec::{Decode, Encode};

use super::{
    definition::{
        BindingV1, DefinitionDescriptorV1, DefinitionId, DefinitionLookup, EntrypointV1,
        RestrictionV1, RootSelectionV1,
    },
    lifecycle::ObligationKindV1,
};
use crate::{
    account::AccountId,
    isi::{InstructionBox, instruction_wire_id},
};

/// Domain separator of [`ObligationId`].
pub const OBLIGATION_ID_DOMAIN: &[u8] = b"iroha:runtime:obligation:v1\0";
/// Most terminal effects one obligation registers.
pub const MAX_TERMINAL_EFFECTS: usize = 16;
/// Domain separator of a terminal effect's envelope identity.
pub const TERMINAL_EFFECT_DOMAIN: &[u8] = b"iroha:runtime:terminal-effect:v1\0";
/// Most nested bindings a capture lists besides its default implementation.
pub const MAX_NESTED_BINDINGS: usize = 64;
/// Longest committed time an obligation stays live after its registration: 30 days, the longest
/// ordinary-disable notice of the design. Closing admission to registration therefore drains
/// every capability within one such notice; an obligation that needs longer registers again,
/// under the bindings the root then executes.
pub const MAX_OBLIGATION_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Wire-ID prefix of the lifecycle's own instructions, which no obligation registers as a
/// terminal effect.
pub const LIFECYCLE_WIRE_PREFIX: &str = "iroha.runtime.";

/// Identity of an obligation registered through the kernel.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::ObligationId")]
pub struct ObligationId(pub [u8; 32]);

super::definition::hex_identity_json!(ObligationId);

impl core::fmt::Display for ObligationId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl ObligationId {
    /// The identity of the obligation `owner` holds: `H(OBLIGATION_ID_DOMAIN ‖ canonical
    /// owner)`. An owner holds one obligation on a root, so the kernel finds it from the owner
    /// alone.
    ///
    /// # Errors
    /// The owner cannot be encoded.
    pub fn derive(owner: &AccountId) -> Result<Self, ObligationError> {
        let owner = norito::encode_canonical(owner)
            .map_err(|error| ObligationError::Encoding(error.to_string()))?;
        Ok(Self(
            Hash::new_from_chunks(&[OBLIGATION_ID_DOMAIN, &owner]).into(),
        ))
    }
}

/// An obligation or capture that breaks the kernel's rules.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ObligationError {
    /// The terminal effects are empty, too many or repeated, or one of them is an envelope this
    /// release kept opaque, has no wire ID or is one of the lifecycle's own instructions.
    #[error(
        "terminal effects must be 1 to {MAX_TERMINAL_EFFECTS} distinct decoded instructions outside the lifecycle's own"
    )]
    TerminalEffects,
    /// The expiry is not after the registration or exceeds [`MAX_OBLIGATION_LIFETIME_MS`].
    #[error("an obligation expires after its registration and within 30 days of it")]
    Expiry,
    /// The kind is one only the kernel itself registers.
    #[error("{0:?} obligations are registered by the kernel, not by an instruction")]
    Kind(ObligationKindV1),
    /// The selection binds no implementation to a terminal effect.
    #[error("no active interface answers terminal effect {0}")]
    Unbound(String),
    /// A captured definition is not published.
    #[error("captured definition {0} is not published")]
    Unpublished(DefinitionId),
    /// The interface or implementation of a terminal effect has admission closed, is
    /// completion-only or is disabled: registering is new work.
    #[error("definition {0} of a terminal effect is restricted, and registering is new work")]
    Restricted(DefinitionId),
    /// The closure binds more nested interfaces to other implementations than a capture lists.
    #[error("the completion closure lists more than {MAX_NESTED_BINDINGS} nested bindings")]
    TooWide,
    /// A capture's lists are unsorted or repeated.
    #[error("capture {0} must be sorted and unique")]
    NonCanonical(&'static str),
    /// The value cannot be encoded canonically.
    #[error("obligation encoding failed: {0}")]
    Encoding(String),
    /// The root no longer retains a closed executable context for a captured completion.
    #[error("captured completion context is unavailable: {0}")]
    ExecutionContext(String),
}

/// The identity of a terminal effect: `H(TERMINAL_EFFECT_DOMAIN ‖ canonical instruction)`. It
/// binds the exact envelope, wire ID and payload, so only that instruction completes.
///
/// # Errors
/// The instruction cannot be encoded.
pub fn terminal_effect_id(instruction: &InstructionBox) -> Result<[u8; 32], ObligationError> {
    let bytes = norito::encode_canonical(instruction)
        .map_err(|error| ObligationError::Encoding(error.to_string()))?;
    Ok(Hash::new_from_chunks(&[TERMINAL_EFFECT_DOMAIN, &bytes]).into())
}

/// One instruction a registered obligation committed to, and whether it has completed.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::TerminalEffectV1")]
pub struct TerminalEffectV1 {
    /// [`terminal_effect_id`] of the committed instruction.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub envelope: [u8; 32],
    /// Its wire ID.
    pub wire_id: String,
    /// Whether the owner has performed it. A performed effect lends no capability again.
    pub performed: bool,
}

/// The terminal effects of a registration, sorted by envelope identity, and their wire IDs,
/// sorted and unique.
///
/// # Errors
/// [`ObligationError::TerminalEffects`], or an instruction cannot be encoded.
pub fn terminal_effects(
    instructions: &[InstructionBox],
) -> Result<(Vec<TerminalEffectV1>, Vec<String>), ObligationError> {
    if instructions.is_empty() || instructions.len() > MAX_TERMINAL_EFFECTS {
        return Err(ObligationError::TerminalEffects);
    }
    let mut effects = Vec::with_capacity(instructions.len());
    let mut wire_ids = BTreeSet::new();
    for instruction in instructions {
        let wire_id = instruction_wire_id(instruction)
            .filter(|wire_id| {
                instruction.as_opaque().is_none() && !wire_id.starts_with(LIFECYCLE_WIRE_PREFIX)
            })
            .ok_or(ObligationError::TerminalEffects)?;
        wire_ids.insert(wire_id.to_owned());
        effects.push(TerminalEffectV1 {
            envelope: terminal_effect_id(instruction)?,
            wire_id: wire_id.to_owned(),
            performed: false,
        });
    }
    effects.sort_unstable();
    if effects
        .windows(2)
        .any(|pair| pair[0].envelope == pair[1].envelope)
    {
        return Err(ObligationError::TerminalEffects);
    }
    Ok((effects, wire_ids.into_iter().collect()))
}

/// The completion closure of an obligation, captured from the selection it was registered under.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::CompletionCaptureV1")]
pub struct CompletionCaptureV1 {
    /// The kernel the completion is sequenced by.
    pub kernel: DefinitionId,
    /// The commitment profile its effects are committed under.
    pub commitment_profile: DefinitionId,
    /// The execution services profile it runs under.
    pub services_profile: DefinitionId,
    /// The host profiles the selection activated, sorted and unique: a terminal effect may run a
    /// contract, and the contract that owns the obligation runs under one.
    pub host_profiles: Vec<DefinitionId>,
    /// The captured binding of every terminal effect, sorted by wire ID.
    pub terminal: Vec<BindingV1>,
    /// The implementation most nested interfaces of the closure were bound to: every interface
    /// it answers that neither `terminal` nor `nested` lists resolves to it.
    pub default_implementation: Option<DefinitionId>,
    /// The captured binding of every other interface the closure reaches that was bound to
    /// another implementation than `default_implementation`, sorted by wire ID.
    pub nested: Vec<BindingV1>,
}

fn binding<'a>(bindings: &'a [BindingV1], wire_id: &str) -> Option<&'a BindingV1> {
    bindings
        .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire_id))
        .ok()
        .map(|index| &bindings[index])
}

/// The restriction of `definition` that stops new work at `height`, if any.
fn blocking(selection: &RootSelectionV1, definition: &DefinitionId, height: u64) -> bool {
    selection
        .restrictions
        .binary_search_by(|entry| entry.definition.cmp(definition))
        .is_ok_and(|index| match selection.restrictions[index].restriction {
            RestrictionV1::Deprecated(_) => false,
            RestrictionV1::AdmissionClosed(from)
            | RestrictionV1::CompletionOnly(from)
            | RestrictionV1::Disabled(from) => from <= height,
        })
}

/// The execution pool and its conversion of an original scratch allocation refusal.
pub type ExecutionScratch<'a, E> = (&'a AllocationBudget, fn(ChargedBufferError) -> E);

/// The ordinary kernel needs an owned set. A metered executor instead keeps the sorted
/// IDs in their original charged allocation until all passes have finished reading them.
enum SelectionClosure {
    Ordinary(BTreeSet<DefinitionId>),
    Charged(ChargedBuffer<DefinitionId>),
}

impl SelectionClosure {
    fn iter(&self) -> impl Iterator<Item = &DefinitionId> {
        let (tree, slice) = match self {
            Self::Ordinary(tree) => (Some(tree), &[][..]),
            Self::Charged(ids) => (None, ids.as_slice()),
        };
        tree.into_iter().flatten().chain(slice)
    }

    fn contains(&self, id: &DefinitionId) -> bool {
        match self {
            Self::Ordinary(tree) => tree.contains(id),
            Self::Charged(ids) => ids.as_slice().binary_search(id).is_ok(),
        }
    }
}

/// Grow only on discovery of a distinct vertex. The original backing stays charged
/// throughout the copy and is released only after its replacement is fully populated.
fn push_dependency(
    ids: &mut ChargedBuffer<DefinitionId>,
    id: DefinitionId,
    budget: &AllocationBudget,
) -> Result<(), ChargedBufferError> {
    if ids.as_slice().len() == ids.capacity() {
        let capacity = ids
            .capacity()
            .checked_mul(2)
            .ok_or(AllocationRefusal::DemandOverflow)?
            .max(1);
        let mut replacement = ChargedBuffer::new(capacity, budget)?;
        for &existing in ids.as_slice() {
            replacement.push_reserved(existing);
        }
        *ids = replacement;
    }
    ids.push_reserved(id);
    Ok(())
}

/// Each set bit of the current length denotes a sorted run, largest first. Clearing
/// the low bit steps back over the last run. On insertion the new low bit spans just
/// the runs coalesced by the carry. This bounds lookup to logarithmically many binary
/// searches per edge without shifting every preceding ID on a descending insertion.
fn discover_dependency(
    seen: &mut ChargedBuffer<DefinitionId>,
    id: DefinitionId,
    budget: &AllocationBudget,
) -> Result<bool, ChargedBufferError> {
    let mut end = seen.as_slice().len();
    while end != 0 {
        let start = end & (end - 1);
        if seen.as_slice()[start..end].binary_search(&id).is_ok() {
            return Ok(false);
        }
        end = start;
    }
    push_dependency(seen, id, budget)?;
    let len = seen.as_slice().len();
    let start = len & (len - 1);
    seen.as_mut_slice()[start..].sort_unstable();
    Ok(true)
}

/// The distinct definitions one capture has reached and the stack of those whose declarations
/// it has not followed yet. A metered caller funds both growing arrays from its own pool.
enum FirstVisits<'a, E> {
    Ordinary {
        seen: BTreeSet<DefinitionId>,
        pending: Vec<DefinitionId>,
    },
    Charged {
        seen: ChargedBuffer<DefinitionId>,
        pending: ChargedBuffer<DefinitionId>,
        scratch: ExecutionScratch<'a, E>,
    },
}

impl<'a, E> FirstVisits<'a, E> {
    fn new(scratch: Option<ExecutionScratch<'a, E>>) -> Result<Self, E> {
        let Some((budget, refused)) = scratch else {
            return Ok(Self::Ordinary {
                seen: BTreeSet::new(),
                pending: Vec::new(),
            });
        };
        Ok(Self::Charged {
            seen: ChargedBuffer::new(4, budget).map_err(refused)?,
            pending: ChargedBuffer::new(4, budget).map_err(refused)?,
            scratch: (budget, refused),
        })
    }

    /// Queue each vertex once, including in dense cyclic declaration graphs.
    fn enqueue(&mut self, id: DefinitionId) -> Result<(), E> {
        match self {
            Self::Ordinary { seen, pending } => {
                if seen.insert(id) {
                    pending.push(id);
                }
            }
            Self::Charged {
                seen,
                pending,
                scratch: (budget, refused),
            } => {
                if discover_dependency(seen, id, budget).map_err(*refused)? {
                    push_dependency(pending, id, budget).map_err(*refused)?;
                }
            }
        }
        Ok(())
    }

    fn pop(&mut self) -> Option<DefinitionId> {
        match self {
            Self::Ordinary { pending, .. } => pending.pop(),
            Self::Charged { pending, .. } => pending.pop(),
        }
    }
}

/// A temporary index of a capture whose length is known before its first entry. A metered
/// caller charges that exact layout, and dropping the index returns the charge.
enum ScratchList<T> {
    Ordinary(Vec<T>),
    Charged(ChargedBuffer<T>),
}

impl<T> ScratchList<T> {
    fn new<E>(capacity: usize, scratch: Option<ExecutionScratch<'_, E>>) -> Result<Self, E> {
        match scratch {
            Some((budget, refused)) => ChargedBuffer::new(capacity, budget)
                .map(Self::Charged)
                .map_err(refused),
            None => Ok(Self::Ordinary(Vec::with_capacity(capacity))),
        }
    }

    fn push(&mut self, entry: T) {
        match self {
            Self::Ordinary(entries) => entries.push(entry),
            Self::Charged(entries) => entries.push_reserved(entry),
        }
    }

    fn as_slice(&self) -> &[T] {
        match self {
            Self::Ordinary(entries) => entries,
            Self::Charged(entries) => entries.as_slice(),
        }
    }

    fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            Self::Ordinary(entries) => entries,
            Self::Charged(entries) => entries.as_mut_slice(),
        }
    }
}

/// How a capture reached one binding of the selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    No,
    Nested,
    Terminal,
}

/// Copy `count` bindings into the caller's storage, each wire ID in its own exact array.
fn copy_bindings<'a, S: ExecutionSelectionStorage>(
    storage: &mut S,
    count: usize,
    bindings: impl Iterator<Item = &'a BindingV1>,
) -> Result<Vec<BindingV1>, S::Error> {
    let mut copy = storage.array(count)?;
    for bound in bindings {
        let mut bytes = storage.array(bound.wire_id.len())?;
        bytes.extend_from_slice(bound.wire_id.as_bytes());
        copy.push(BindingV1 {
            wire_id: String::from_utf8(bytes).expect("copied a valid wire ID"),
            interface: bound.interface,
            implementation: bound.implementation,
        });
    }
    Ok(copy)
}

/// Storage for the dependency walk, the arrays and the wire IDs of an ephemeral selection
/// or a new capture. A selection has four arrays and a capture three.
/// The walk releases its stack after traversal and its ordered set after materialization.
/// A metered executor retains the other allocation owners while it uses the result.
pub trait ExecutionSelectionStorage {
    /// Keep local allocation refusal separate from a rejected closure.
    type Error: From<ObligationError>;

    /// Supply the same pool for the temporary dependency walk as for materialization.
    /// The ordinary unmetered registry uses its existing ordered set.
    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Self::Error>>;

    /// Begin materialization with the exact number of wire IDs in this selection or capture.
    ///
    /// # Errors
    /// The caller could not admit the allocation bookkeeping.
    fn begin(&mut self, bindings: usize) -> Result<(), Self::Error>;

    /// Supply an empty array with space for exactly the requested entries.
    ///
    /// # Errors
    /// The original pool or allocator refused the requested layout.
    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Self::Error>;
}

struct OrdinaryStorage;
impl ExecutionSelectionStorage for OrdinaryStorage {
    type Error = ObligationError;
    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Self::Error>> {
        None
    }
    fn begin(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Self::Error> {
        Ok(Vec::with_capacity(len))
    }
}

impl CompletionCaptureV1 {
    /// Capture the completion closure of `terminal_effects` from `selection` at `height`.
    ///
    /// The closure is what the selection's bindings of the terminal effects reach: their
    /// interfaces and implementations, every definition those declare, and the bindings of the
    /// interfaces they declare, transitively; with the kernel, both profiles and every host
    /// profile the selection activates.
    ///
    /// Registering is new work, so the interface and implementation of a terminal effect may not
    /// be restricted at `height`. A restriction elsewhere in the closure does not refuse the
    /// registration: the bundle that answers one instruction declares every instruction it may
    /// invoke, and one contained definition must not stop every registration.
    ///
    /// # Errors
    /// A terminal effect is unbound or restricted, a reached definition is unpublished, or the
    /// closure lists too many nested bindings.
    pub fn capture(
        selection: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        terminal_effects: &[String],
        height: u64,
    ) -> Result<Self, ObligationError> {
        Self::capture_roots(
            selection,
            lookup,
            terminal_effects.iter().map(String::as_str),
            height,
            true,
            &mut OrdinaryStorage,
        )
    }

    /// Capture a native operation which cannot call a contract. An implementation's
    /// declared host dependency is still reached normally. Only unrelated host roots
    /// are omitted before resolving the bindings and choosing a default implementation.
    ///
    /// # Errors
    /// Returns the same binding, restriction and closure failures as [`Self::capture`].
    pub fn capture_native(
        selection: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        terminal_effects: &[&str],
        height: u64,
    ) -> Result<Self, ObligationError> {
        Self::capture_native_with(
            selection,
            lookup,
            terminal_effects,
            height,
            &mut OrdinaryStorage,
        )
    }

    /// Construct the same native capture using the executor's allocation owner. The walk and
    /// its indexes are released on return; the storage owns what the capture itself occupies.
    ///
    /// # Errors
    /// Returns the same failures as [`Self::capture_native`] or the original storage refusal,
    /// before any capture exists.
    pub fn capture_native_with<S: ExecutionSelectionStorage>(
        selection: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        terminal_effects: &[&str],
        height: u64,
        storage: &mut S,
    ) -> Result<Self, S::Error> {
        Self::capture_roots(
            selection,
            lookup,
            terminal_effects.iter().copied(),
            height,
            false,
            storage,
        )
    }

    fn capture_roots<'a, S: ExecutionSelectionStorage>(
        selection: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        terminal_effects: impl ExactSizeIterator<Item = &'a str>,
        height: u64,
        include_host_roots: bool,
        storage: &mut S,
    ) -> Result<Self, S::Error> {
        let bindings = selection.bindings.as_slice();
        let position = |wire_id: &str| {
            bindings
                .binary_search_by(|bound| bound.wire_id.as_str().cmp(wire_id))
                .ok()
        };
        let scratch = storage.dependency_scratch();
        let mut terminal = ScratchList::new(terminal_effects.len(), scratch)?;
        // One mark per binding of the selection keeps the reached bindings in wire order.
        let mut reached = ScratchList::new(bindings.len(), scratch)?;
        for _ in bindings {
            reached.push(Reach::No);
        }
        let mut visits = FirstVisits::new(scratch)?;
        for wire_id in terminal_effects {
            let index =
                position(wire_id).ok_or_else(|| ObligationError::Unbound(wire_id.to_owned()))?;
            let bound = &bindings[index];
            if let Some(restricted) = [bound.interface, bound.implementation]
                .into_iter()
                .find(|definition| blocking(selection, definition, height))
            {
                return Err(ObligationError::Restricted(restricted).into());
            }
            terminal.push(index);
            reached.as_mut_slice()[index] = Reach::Terminal;
            visits.enqueue(bound.interface)?;
            visits.enqueue(bound.implementation)?;
        }
        let host_roots = if include_host_roots {
            selection.active.as_slice()
        } else {
            &[]
        };
        let hosts = || {
            host_roots.iter().copied().filter(|id| {
                matches!(
                    lookup.definition(id),
                    Some(DefinitionDescriptorV1::HostProfile(_))
                )
            })
        };
        for id in hosts() {
            visits.enqueue(id)?;
        }
        while let Some(definition) = visits.pop() {
            let descriptor = lookup
                .definition(&definition)
                .ok_or(ObligationError::Unpublished(definition))?;
            if let DefinitionDescriptorV1::Interface(interface) = descriptor
                && let Some(index) = position(&interface.wire_id)
                && bindings[index].interface == definition
            {
                let mark = &mut reached.as_mut_slice()[index];
                if *mark == Reach::No {
                    *mark = Reach::Nested;
                }
                visits.enqueue(bindings[index].implementation)?;
            }
            for (_, id) in descriptor.typed_dependencies() {
                visits.enqueue(id)?;
            }
        }
        drop(visits);
        // The implementation most reached interfaces are bound to answers them by default; the
        // rest are listed. Ties go to the smaller identity, whose run comes first.
        let answers = || {
            bindings
                .iter()
                .zip(reached.as_slice())
                .filter(|(_, mark)| **mark != Reach::No)
                .map(|(bound, _)| bound.implementation)
        };
        let mut answered = ScratchList::new(answers().count(), scratch)?;
        for implementation in answers() {
            answered.push(implementation);
        }
        answered.as_mut_slice().sort_unstable();
        let default_implementation = answered
            .as_slice()
            .chunk_by(|left, right| left == right)
            .reduce(|most, run| if run.len() > most.len() { run } else { most })
            .map(|run| run[0]);
        drop(answered);
        let nested = || {
            bindings
                .iter()
                .zip(reached.as_slice())
                .filter(|(bound, mark)| {
                    **mark == Reach::Nested && Some(bound.implementation) != default_implementation
                })
                .map(|(bound, _)| bound)
        };
        let nested_count = nested().count();
        if nested_count > MAX_NESTED_BINDINGS {
            return Err(ObligationError::TooWide.into());
        }
        let terminal = terminal.as_slice();
        storage.begin(terminal.len() + nested_count)?;
        let mut host_profiles = storage.array(hosts().count())?;
        host_profiles.extend(hosts());
        Ok(Self {
            kernel: selection.kernel,
            commitment_profile: selection.commitment_profile,
            services_profile: selection.services_profile,
            host_profiles,
            terminal: copy_bindings(
                storage,
                terminal.len(),
                terminal.iter().map(|&index| &bindings[index]),
            )?,
            default_implementation,
            nested: copy_bindings(storage, nested_count, nested())?,
        })
    }

    /// Check the capture's own format rules.
    ///
    /// # Errors
    /// A list is unsorted, repeated or over its bound.
    pub fn validate(&self) -> Result<(), ObligationError> {
        let sorted = |bindings: &[BindingV1]| {
            bindings
                .windows(2)
                .all(|pair| pair[0].wire_id < pair[1].wire_id)
        };
        if self.terminal.is_empty()
            || self.terminal.len() > MAX_TERMINAL_EFFECTS
            || !sorted(&self.terminal)
        {
            return Err(ObligationError::NonCanonical("terminal bindings"));
        }
        if self.nested.len() > MAX_NESTED_BINDINGS
            || !sorted(&self.nested)
            || self
                .nested
                .iter()
                .any(|nested| binding(&self.terminal, &nested.wire_id).is_some())
        {
            return Err(ObligationError::NonCanonical("nested bindings"));
        }
        if !self.host_profiles.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(ObligationError::NonCanonical("host profiles"));
        }
        Ok(())
    }

    /// The wire IDs of the terminal effects, sorted.
    pub fn terminal_effects(&self) -> impl Iterator<Item = &str> {
        self.terminal.iter().map(|bound| bound.wire_id.as_str())
    }

    /// The implementation the capture resolves `wire_id` to, whose active interface is
    /// `interface`: its terminal or nested binding, or the default implementation when that
    /// answers the interface. `None` when the closure does not reach the interface; a scoped
    /// completion cannot dispatch an instruction outside that closure.
    #[must_use]
    pub fn implementation_for(
        &self,
        wire_id: &str,
        interface: &DefinitionId,
        lookup: &impl DefinitionLookup,
    ) -> Option<DefinitionId> {
        if let Some(bound) =
            binding(&self.terminal, wire_id).or_else(|| binding(&self.nested, wire_id))
        {
            return (bound.interface == *interface).then_some(bound.implementation);
        }
        let default = self.default_implementation?;
        match lookup.definition(&default) {
            Some(DefinitionDescriptorV1::Implementation(implementation)) => {
                let EntrypointV1::Instructions(interfaces) = &implementation.entrypoint else {
                    return None;
                };
                interfaces
                    .binary_search(interface)
                    .is_ok()
                    .then_some(default)
            }
            _ => None,
        }
    }

    /// Every definition the captured closure needs to stay executable: the kernel, both
    /// profiles, the host profiles, the captured interfaces and implementations, and everything
    /// those declare, transitively.
    ///
    /// # Errors
    /// A reached definition is not published. Definitions are never unpublished, so this is a
    /// corrupted record.
    pub fn closure(
        &self,
        lookup: &impl DefinitionLookup,
    ) -> Result<BTreeSet<DefinitionId>, ObligationError> {
        let mut closure = BTreeSet::new();
        self.walk_dependencies(
            lookup,
            &mut Vec::<DefinitionId>::new(),
            |pending, id| {
                if closure.insert(id) {
                    pending.push(id);
                }
                Ok::<(), ObligationError>(())
            },
            Vec::pop,
        )?;
        Ok(closure)
    }

    // Both paths queue the same roots and typed edges in the same LIFO order. In
    // particular, a published but inactive vertex can still have an unpublished child.
    fn walk_dependencies<W, E: From<ObligationError>>(
        &self,
        lookup: &impl DefinitionLookup,
        pending: &mut W,
        mut enqueue: impl FnMut(&mut W, DefinitionId) -> Result<(), E>,
        mut pop: impl FnMut(&mut W) -> Option<DefinitionId>,
    ) -> Result<(), E> {
        for id in [self.kernel, self.commitment_profile, self.services_profile]
            .into_iter()
            .chain(self.host_profiles.iter().copied())
            .chain(self.default_implementation)
            .chain(
                self.terminal
                    .iter()
                    .chain(&self.nested)
                    .flat_map(|bound| [bound.interface, bound.implementation]),
            )
        {
            enqueue(pending, id)?;
        }
        while let Some(definition) = pop(pending) {
            let descriptor = lookup
                .definition(&definition)
                .ok_or(ObligationError::Unpublished(definition))?;
            for (_, id) in descriptor.typed_dependencies() {
                enqueue(pending, id)?;
            }
        }
        Ok(())
    }

    /// Add every definition of [`Self::closure`] to the caller's funded set, which stays sorted.
    ///
    /// `ids` is empty or holds the closures earlier calls added from the same definitions. Such
    /// a set already contains everything its members declare, so the walk does not follow them
    /// again and captures that share definitions cost their union.
    ///
    /// # Errors
    /// Returns the failure of [`Self::closure`] or the original refusal of the walk or of the
    /// growing set. `ids` is then incomplete, and its owner must drop it.
    pub fn extend_closure<E: From<ObligationError>>(
        &self,
        lookup: &impl DefinitionLookup,
        ids: &mut ChargedBuffer<DefinitionId>,
        (budget, refused): ExecutionScratch<'_, E>,
    ) -> Result<(), E> {
        let mut pending = ChargedBuffer::new(4, budget).map_err(refused)?;
        self.walk_dependencies(
            lookup,
            &mut pending,
            |pending, id| {
                if discover_dependency(ids, id, budget).map_err(refused)? {
                    push_dependency(pending, id, budget).map_err(refused)?;
                }
                Ok::<(), E>(())
            },
            ChargedBuffer::pop,
        )?;
        ids.as_mut_slice().sort_unstable();
        Ok(())
    }

    fn selection_closure<S: ExecutionSelectionStorage>(
        &self,
        lookup: &impl DefinitionLookup,
        storage: &S,
    ) -> Result<SelectionClosure, S::Error> {
        let Some((budget, refused)) = storage.dependency_scratch() else {
            return Ok(SelectionClosure::Ordinary(self.closure(lookup)?));
        };
        // Both buffers start with the three profile slots and one further ID.
        // Dense and cyclic graphs use space proportional to distinct vertices reached.
        let mut seen = ChargedBuffer::new(4, budget).map_err(refused)?;
        self.extend_closure(lookup, &mut seen, (budget, refused))?;
        Ok(SelectionClosure::Charged(seen))
    }

    /// Resolve the captured execution context while retaining the current restrictions.
    ///
    /// A replacement binding does not transfer an old obligation to new code. This context
    /// binds every reached interface to its captured implementation and contains only the
    /// captured definition closure. All its storage and active definitions must still be
    /// retained by the root. Kernel, commitment and services changes still require draining:
    /// their root-wide effects cannot be scoped to an individual completion.
    ///
    /// The returned value is an ephemeral execution context, never a replacement for the
    /// root's committed selection. Disabled definitions remain disabled in the context.
    ///
    /// # Errors
    /// A capture is malformed, a root-wide profile changed, or the retained closure is absent.
    pub fn execution_selection(
        &self,
        current: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
    ) -> Result<RootSelectionV1, ObligationError> {
        self.execution_selection_with(current, lookup, &mut OrdinaryStorage)
    }

    /// Construct the same canonical selection using the executor's allocation owner.
    /// Every binding is resolved by this method, independently of the storage policy.
    ///
    /// # Errors
    /// Returns the same closure failures as [`Self::execution_selection`] or the
    /// original storage refusal before the selection can enter execution.
    pub fn execution_selection_with<S: ExecutionSelectionStorage>(
        &self,
        current: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        storage: &mut S,
    ) -> Result<RootSelectionV1, S::Error> {
        self.validate()?;
        if (self.kernel, self.commitment_profile, self.services_profile)
            != (
                current.kernel,
                current.commitment_profile,
                current.services_profile,
            )
        {
            return Err(ObligationError::ExecutionContext(
                "the kernel, commitment or execution services profile changed".into(),
            )
            .into());
        }
        let closure = self.selection_closure(lookup, storage)?;
        let mut active_count = 0;
        let mut storage_count = 0;
        let mut binding_count = 0;
        for id in closure.iter() {
            match lookup
                .definition(id)
                .ok_or(ObligationError::Unpublished(*id))?
            {
                DefinitionDescriptorV1::Kernel(_)
                | DefinitionDescriptorV1::CommitmentProfile(_)
                | DefinitionDescriptorV1::ServicesProfile(_) => {}
                DefinitionDescriptorV1::Storage(_) => storage_count += 1,
                DefinitionDescriptorV1::Interface(_) => {
                    active_count += 1;
                    binding_count += 1;
                }
                _ => active_count += 1,
            }
        }
        let retained = || {
            current
                .restrictions
                .iter()
                .filter(|entry| closure.contains(&entry.definition))
        };
        storage.begin(binding_count)?;
        let mut active = storage.array(active_count)?;
        let mut installed_storage = storage.array(storage_count)?;
        let mut bindings = storage.array(binding_count)?;
        let mut restrictions = storage.array(retained().count())?;
        restrictions.extend(retained().cloned());
        for id in closure.iter() {
            let descriptor = lookup
                .definition(id)
                .ok_or(ObligationError::Unpublished(*id))?;
            match descriptor {
                DefinitionDescriptorV1::Kernel(_)
                | DefinitionDescriptorV1::CommitmentProfile(_)
                | DefinitionDescriptorV1::ServicesProfile(_) => continue,
                DefinitionDescriptorV1::Storage(_) => {
                    if current.installed_storage.binary_search(id).is_err() {
                        return Err(ObligationError::ExecutionContext(format!(
                            "captured storage {id} is no longer installed"
                        ))
                        .into());
                    }
                    installed_storage.push(*id);
                }
                _ => {
                    if current.active.binary_search(id).is_err() {
                        return Err(ObligationError::ExecutionContext(format!(
                            "captured definition {id} is no longer active"
                        ))
                        .into());
                    }
                    active.push(*id);
                    if let DefinitionDescriptorV1::Interface(interface) = descriptor {
                        let implementation = self
                            .implementation_for(&interface.wire_id, id, lookup)
                            .ok_or_else(|| ObligationError::Unbound(interface.wire_id.clone()))?;
                        let mut bytes = storage.array(interface.wire_id.len())?;
                        bytes.extend_from_slice(interface.wire_id.as_bytes());
                        bindings.push(BindingV1 {
                            wire_id: String::from_utf8(bytes).expect("copied a valid wire ID"),
                            interface: *id,
                            implementation,
                        });
                    }
                }
            }
        }
        bindings.sort_unstable_by(|left, right| left.wire_id.cmp(&right.wire_id));
        let selection = RootSelectionV1 {
            kernel: self.kernel,
            commitment_profile: self.commitment_profile,
            services_profile: self.services_profile,
            installed_storage,
            active,
            bindings,
            restrictions,
            completion_closures: Vec::new(),
        };
        selection
            .check_closure(lookup)
            .map_err(|error| ObligationError::ExecutionContext(error.to_string()))?;
        Ok(selection)
    }

    /// Why `successor` does not preserve this closure, if it does not (§7.2): it stops executing
    /// a captured definition that `predecessor` executes, or binds an interface the closure
    /// reaches to another implementation than the obligation captured.
    ///
    /// This checks execution equivalence, including exact bindings. When the root rebinds an
    /// interface, pass the context produced by [`Self::execution_selection`] as `successor`:
    /// that context runs the captured code beside its replacement while preserving the root's
    /// current restrictions and retained dependencies.
    ///
    /// # Errors
    /// A captured definition is not published.
    pub fn broken_by(
        &self,
        predecessor: &RootSelectionV1,
        successor: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
    ) -> Result<Option<String>, ObligationError> {
        self.broken_by_with(predecessor, successor, lookup, &OrdinaryStorage)
    }

    /// Answer [`Self::broken_by`] with the closure in the executor's allocation owner. The
    /// closure is released on return.
    ///
    /// # Errors
    /// Returns the same failure as [`Self::broken_by`] or the original scratch refusal. A
    /// refusal says nothing about whether `successor` preserves this closure.
    pub fn broken_by_with<S: ExecutionSelectionStorage>(
        &self,
        predecessor: &RootSelectionV1,
        successor: &RootSelectionV1,
        lookup: &impl DefinitionLookup,
        storage: &S,
    ) -> Result<Option<String>, S::Error> {
        let closure = self.selection_closure(lookup, storage)?;
        for definition in closure.iter() {
            if executes(predecessor, definition) && !executes(successor, definition) {
                return Ok(Some(format!(
                    "needs {definition}, which is inactive or disabled"
                )));
            }
            let Some(DefinitionDescriptorV1::Interface(interface)) = lookup.definition(definition)
            else {
                continue;
            };
            let Some(captured) = self.implementation_for(&interface.wire_id, definition, lookup)
            else {
                continue;
            };
            let bound = binding(&successor.bindings, &interface.wire_id);
            if bound.is_none_or(|bound| {
                bound.interface != *definition || bound.implementation != captured
            }) {
                return Ok(Some(format!(
                    "{} is no longer bound as the obligation captured it",
                    interface.wire_id
                )));
            }
        }
        Ok(None)
    }
}

/// Whether `selection` retains `definition` in its execution closure and does not disable it.
fn executes(selection: &RootSelectionV1, definition: &DefinitionId) -> bool {
    let disabled = selection
        .restrictions
        .binary_search_by(|entry| entry.definition.cmp(definition))
        .is_ok_and(|index| {
            matches!(
                selection.restrictions[index].restriction,
                RestrictionV1::Disabled(_)
            )
        });
    let retained = *definition == selection.kernel
        || *definition == selection.commitment_profile
        || *definition == selection.services_profile
        || selection.active.binary_search(definition).is_ok()
        || selection
            .installed_storage
            .binary_search(definition)
            .is_ok();
    retained && !disabled
}

/// An obligation registered through the kernel, keyed by [`ObligationId`] in State.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::ObligationRecordV1")]
pub struct ObligationRecordV1 {
    /// The account that owns the obligation and alone exercises it: the signer that registered
    /// it, or the subject account of `contract`.
    pub owner: AccountId,
    /// The contract whose subject account owns the obligation, if the account that controls the
    /// contract's lifecycle registered it for the contract.
    pub contract: Option<crate::smart_contract::ContractAddress>,
    /// What kind of work it is.
    pub kind: ObligationKindV1,
    /// Height of the block that registered it.
    pub created_at: u64,
    /// Committed time from which it is no longer live.
    pub expires_ms: u64,
    /// Its completion closure.
    pub capture: CompletionCaptureV1,
    /// The instructions it committed to, sorted by unique envelope identity.
    pub terminal_effects: Vec<TerminalEffectV1>,
}

impl ObligationRecordV1 {
    /// Whether the obligation still holds a capability at committed time `now_ms`: it has not
    /// expired and a committed instruction is still to be performed. Only a live obligation
    /// keeps its closure.
    #[must_use]
    pub fn is_live(&self, now_ms: u64) -> bool {
        now_ms < self.expires_ms && self.terminal_effects.iter().any(|effect| !effect.performed)
    }

    /// The position of the committed instruction `envelope` that is still to be performed.
    #[must_use]
    pub fn pending_effect(&self, envelope: &[u8; 32]) -> Option<usize> {
        self.terminal_effects
            .binary_search_by(|effect| effect.envelope.cmp(envelope))
            .ok()
            .filter(|index| !self.terminal_effects[*index].performed)
    }
}

/// Check the kind and the expiry a registration asks for, at committed time `now_ms`.
///
/// # Errors
/// The first rule the registration violates.
pub fn check_registration(
    kind: ObligationKindV1,
    expires_ms: u64,
    now_ms: u64,
) -> Result<(), ObligationError> {
    match kind {
        ObligationKindV1::Escrow
        | ObligationKindV1::PendingConsent
        | ObligationKindV1::ScheduledTrigger => {}
        ObligationKindV1::MigrationCursor | ObligationKindV1::AmxParticipation => {
            return Err(ObligationError::Kind(kind));
        }
    }
    if expires_ms <= now_ms || expires_ms - now_ms > MAX_OBLIGATION_LIFETIME_MS {
        return Err(ObligationError::Expiry);
    }
    Ok(())
}

/// Where a migration stands (§5.4).
///
/// A migration copies the old storage into its successor in bounded stages, behind a write
/// barrier, while the old storage stays authoritative. The cutover is the change set that leaves
/// no active implementation declaring the old storage. Further bounded stages then drain it, and
/// a last change set retires the empty old storage and deactivates the migration.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::MigrationStatusV1")]
#[norito(tag = "kind", content = "content")]
pub enum MigrationStatusV1 {
    /// Stages still copy the old storage into its successor. A restriction of the migration
    /// suspends them; the cursor and the write barrier stay in place.
    Running,
    /// Every old row was staged at this height. The write barrier keeps the successor
    /// consistent until the cutover, and the successor may now be read.
    Complete(u64),
    /// At this height no active implementation declared the old storage any more: the successor
    /// is authoritative, the barrier is lifted, and stages drain the old storage.
    CutOver(u64),
    /// The old storage was empty at this height and can be retired.
    Drained(u64),
    /// A stage failed at this height, before it wrote anything. No further stage runs; the
    /// cursor and the write barrier stay in place until a replacement migration takes the
    /// cursor over.
    Faulted(u64),
    /// A write reached the old storage at this height, after the cutover. The drain stops and
    /// the old storage is not retired: the release still has a writer the cutover left behind.
    StaleWrite(u64),
    /// A replacement migration took this cursor over at this height.
    Replaced(u64),
}

/// The committed cursor of one migration, keyed by the migration's definition in State.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::obligation::MigrationRecordV1")]
pub struct MigrationRecordV1 {
    /// Where the migration stands.
    pub status: MigrationStatusV1,
    /// Height at which its change set activated it.
    pub started_at: u64,
    /// The cursor under the migration's cursor schema: every old row at or before it is staged.
    /// Empty before the first stage.
    #[norito(json = "crate::json_helpers::base64_vec")]
    pub cursor: Vec<u8>,
    /// Stages run so far.
    pub stages: u64,
    /// Old rows staged so far, counting each row once.
    pub rows: u64,
}

impl MigrationRecordV1 {
    /// The record of a migration activated at `height`.
    #[must_use]
    pub const fn started(height: u64) -> Self {
        Self {
            status: MigrationStatusV1::Running,
            started_at: height,
            cursor: Vec::new(),
            stages: 0,
            rows: 0,
        }
    }

    /// Whether the write barrier still mirrors writes of the old storage into its successor:
    /// from activation until the cutover, also while the migration is suspended or faulted.
    #[must_use]
    pub const fn barrier_holds(&self) -> bool {
        matches!(
            self.status,
            MigrationStatusV1::Running
                | MigrationStatusV1::Complete(_)
                | MigrationStatusV1::Faulted(_)
        )
    }

    /// Whether every old row is staged, so an implementation may read the successor.
    #[must_use]
    pub const fn staged(&self) -> bool {
        matches!(
            self.status,
            MigrationStatusV1::Complete(_)
                | MigrationStatusV1::CutOver(_)
                | MigrationStatusV1::Drained(_)
                | MigrationStatusV1::StaleWrite(_)
        )
    }

    /// The record of a replacement migration that takes this cursor over: it resumes staging
    /// where this one stopped, or keeps a completed copy.
    #[must_use]
    pub fn taken_over(&self) -> Self {
        Self {
            status: match self.status {
                MigrationStatusV1::Complete(height) => MigrationStatusV1::Complete(height),
                _ => MigrationStatusV1::Running,
            },
            started_at: self.started_at,
            cursor: self.cursor.clone(),
            stages: self.stages,
            rows: self.rows,
        }
    }
}

#[cfg(test)]
mod tests;
