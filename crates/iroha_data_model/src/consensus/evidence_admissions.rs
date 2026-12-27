//! Original native evidence frames in the ordered field of the signed block.
//!
//! Custody applies to the array, frame bytes, their charge ledger and the
//! shared control. It grants no authority to admit a proof or apply a penalty.

use crate::block::consensus::Evidence;
use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationRefusal, ChargedBufferError, ChargedShared,
    PrepaidSharedError, ReservedChargedShared, RetainedPayload, SharedFromChargeError,
};
use iroha_schema::{IntoSchema, MetaMap, Metadata, TypeId, VecMeta};
use norito::core as ncore;
use std::{alloc::Layout, cmp::Ordering, fmt};

mod prepared;
pub(crate) use prepared::EvidenceAdmissionsDestination;

/// Original allocation or canonical framing failure of the evidence sequence.
#[derive(Debug, thiserror::Error)]
pub enum NposEvidenceAdmissionsCustodyError {
    /// A retained allocation belongs to a different original pool.
    #[error("evidence admissions belong to another original pool")]
    ForeignPool,
    /// A source-bound decoder or layout changed between attempts.
    #[error("evidence admissions destination: {0}")]
    Invariant(&'static str),
    /// Original classified framing or logical limit failure.
    #[error(transparent)]
    Decode(#[from] ncore::DecodeAttemptError),
    /// Original pool or allocator refused a typed array or byte backing.
    #[error(transparent)]
    Buffer(#[from] ChargedBufferError),
    /// Original pool refused the exact shared control layout.
    #[error(transparent)]
    ControlAdmission(#[from] AllocationRefusal),
    /// Physical allocator refused the shared control.
    #[error(transparent)]
    ControlAllocation(#[from] PrepaidSharedError),
}
use NposEvidenceAdmissionsCustodyError as Error;

type Frames = RetainedPayload<Vec<Evidence>>;

/// Ordered evidence admissions in their canonical V1 sequence layout.
///
/// Untrusted transport retains no allocation authority. Cloning an admitted
/// sequence shares the original immutable array and every contained frame.
#[derive(Clone)]
pub struct NposEvidenceAdmissions(Storage);

#[derive(Clone)]
enum Storage {
    Untrusted(Vec<Evidence>),
    Funded(ChargedShared<Frames>),
}

impl Default for NposEvidenceAdmissions {
    fn default() -> Self {
        Self::from_untrusted(Vec::new())
    }
}

impl NposEvidenceAdmissions {
    /// Preserve untrusted transport order without attaching admission or funding.
    #[must_use]
    pub fn from_untrusted(values: Vec<Evidence>) -> Self {
        Self(Storage::Untrusted(values))
    }

    /// Exact layout of the shared immutable owner, excluding array and frame allocations.
    #[must_use]
    pub fn allocation_layout() -> Layout {
        ChargedShared::<Frames>::allocation_layout()
    }

    /// Move the original funded selection into a shareable control. Empty
    /// selections release any unused backing and need no control.
    ///
    /// # Errors
    /// Returns the entire original selection with its ledger on every refusal.
    #[expect(
        clippy::result_large_err,
        reason = "refusal retains the complete original graph"
    )]
    pub fn try_from_retained(
        values: RetainedPayload<Vec<Evidence>>,
        pool: &AllocationBudget,
    ) -> Result<
        Self,
        (
            RetainedPayload<Vec<Evidence>>,
            NposEvidenceAdmissionsCustodyError,
        ),
    > {
        if !values.belongs_to(pool) {
            return Err((values, Error::ForeignPool));
        }
        if values.get().is_empty() {
            return Ok(Self::default());
        }
        match Self::reserve_control(pool, &mut None) {
            Ok(shell) => Ok(Self(Storage::Funded(shell.initialize(values)))),
            Err(error) => Err((values, error)),
        }
    }

    fn reserve_control(
        pool: &AllocationBudget,
        pending: &mut Option<AllocationCharge>,
    ) -> Result<ReservedChargedShared<Frames>, Error> {
        let layout = Self::allocation_layout();
        let charge = match pending.take() {
            Some(charge) => charge,
            None => pool
                .try_reserve(layout)?
                .try_split(layout)
                .map_err(PrepaidSharedError::Reservation)?,
        };
        ChargedShared::reserve_from_charge(charge).map_err(|(charge, error)| {
            *pending = Some(charge);
            match error {
                SharedFromChargeError::Allocator { layout } => {
                    Error::ControlAllocation(PrepaidSharedError::Allocator {
                        requested_bytes: layout.size(),
                    })
                }
                SharedFromChargeError::LayoutMismatch { .. } => {
                    Error::Invariant("control layout changed")
                }
            }
        })
    }

    fn values(&self) -> &Vec<Evidence> {
        match &self.0 {
            Storage::Untrusted(values) => values,
            Storage::Funded(owner) => owner.get(),
        }
    }

    /// Borrow the canonical ordered evidence frames.
    #[must_use]
    pub fn as_slice(&self) -> &[Evidence] {
        self.values().as_slice()
    }

    /// Whether this exact pool retains all graph allocations including the control.
    #[must_use]
    pub fn admitted_to(&self, pool: &AllocationBudget) -> bool {
        matches!(&self.0, Storage::Funded(owner)
            if owner.belongs_to(pool) && Frames::belongs_to(owner, pool))
    }

    /// True only for references to the same original nonempty funded control.
    #[must_use]
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        matches!((&left.0, &right.0), (Storage::Funded(a), Storage::Funded(b))
            if ChargedShared::ptr_eq(a, b))
    }
}

impl std::ops::Deref for NposEvidenceAdmissions {
    type Target = [Evidence];
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}
impl<'a> IntoIterator for &'a NposEvidenceAdmissions {
    type Item = &'a Evidence;
    type IntoIter = std::slice::Iter<'a, Evidence>;
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}
impl fmt::Debug for NposEvidenceAdmissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_slice().fmt(f)
    }
}
impl PartialEq for NposEvidenceAdmissions {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for NposEvidenceAdmissions {}
impl PartialOrd for NposEvidenceAdmissions {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for NposEvidenceAdmissions {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

// Delegate to the sole Vec<Evidence> wire, JSON and schema definitions.
impl ncore::SerializePayload for NposEvidenceAdmissions {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), norito::Error> {
        ncore::SerializePayload::serialize(self.values(), writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        ncore::SerializePayload::encoded_len_hint(self.values())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        ncore::SerializePayload::encoded_len_exact(self.values())
    }
}
impl<'de> ncore::DeserializePayload<'de> for NposEvidenceAdmissions {
    fn deserialize(archive: &'de ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archive).expect("canonical native evidence sequence")
    }
    fn try_deserialize(archive: &'de ncore::Archived<Self>) -> Result<Self, norito::Error> {
        <Vec<Evidence> as ncore::DeserializePayload>::try_deserialize(archive.cast())
            .map(Self::from_untrusted)
    }
}
impl<'de> ncore::DecodeFromSlice<'de> for NposEvidenceAdmissions {
    fn decode_from_slice(bytes: &'de [u8]) -> Result<(Self, usize), norito::Error> {
        <Vec<Evidence> as ncore::DecodeFromSlice>::decode_from_slice(bytes)
            .map(|(values, used)| (Self::from_untrusted(values), used))
    }
}
impl TypeId for NposEvidenceAdmissions {
    fn id() -> String {
        <Vec<Evidence> as TypeId>::id()
    }
}
impl IntoSchema for NposEvidenceAdmissions {
    fn type_name() -> String {
        <Vec<Evidence> as IntoSchema>::type_name()
    }
    fn update_schema_map(map: &mut MetaMap) {
        if !map.contains_key::<Self>() {
            map.insert::<Self>(Metadata::Vec(VecMeta {
                ty: std::any::TypeId::of::<Evidence>(),
            }));
            Evidence::update_schema_map(map);
        }
    }
}
impl norito::json::JsonSerialize for NposEvidenceAdmissions {
    fn json_serialize(&self, out: &mut String) {
        norito::json::JsonSerialize::json_serialize(self.values(), out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::JsonSerialize::json_serialize_to(self.values(), out)
    }
}
impl norito::json::JsonDeserialize for NposEvidenceAdmissions {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        <Vec<Evidence> as norito::json::JsonDeserialize>::json_deserialize(parser)
            .map(Self::from_untrusted)
    }
    fn json_from_value(value: &norito::json::Value) -> Result<Self, norito::json::Error> {
        <Vec<Evidence> as norito::json::JsonDeserialize>::json_from_value(value)
            .map(Self::from_untrusted)
    }
}
