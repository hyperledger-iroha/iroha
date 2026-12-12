//! Canonical UID policy and calendar reads with original-pool account and quantity custody.

use super::{
    AccountId, AssetDefinitionId, AssetId, AssetUidBindingDecodeError as Error,
    AssetUidDailyWindowV1, AssetUidPolicyV1, AssetUidUsageV1, BTreeSet, Quantity,
};
use crate::{
    account::prepared_decode::{AccountDestination, ChargedAccount, ControllerCustody},
    asset::{fi_link::AssetFiV1, uid_enrollment::AssetUidSystemAccountV1},
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_primitives::numeric::{
    ChargedQuantity, PreparedQuantityDecode, QuantityDecodeAdmissionError,
};
use norito::core::{
    self as nc, CanonicalField, DecodeField, DecodeIntoError, FieldDestination,
    OwnedPreparedDecodeError, PayloadRef, PreparedDecodeError, PreparedDecodeScopeError,
    PreparedDecodeWorkspace, PreparedRecordDestination, SerializePayload,
};

type Refusal = OwnedPreparedDecodeError<Error>;
type Leaf = DecodeIntoError<Error>;

fn leaf(error: Error) -> Leaf {
    match error {
        Error::Codec(error) => Leaf::Codec(error),
        error => Leaf::Destination(error),
    }
}

fn quantity(
    field: CanonicalField<'_, Quantity>,
    pool: &AllocationBudget,
) -> Result<ChargedQuantity, Leaf> {
    field.with_payload(|bytes| {
        PreparedQuantityDecode::try_decode_payload(bytes, pool).map_err(|error| match error {
            QuantityDecodeAdmissionError::Codec(error) => Leaf::Codec(error),
            QuantityDecodeAdmissionError::Allocation(error) => Leaf::Destination(error.into()),
            QuantityDecodeAdmissionError::Incomplete => {
                Leaf::Destination(Error::Invariant("incomplete UID quantity"))
            }
        })
    })
}

fn decode<T, D>(
    bytes: &[u8],
    pool: &AllocationBudget,
    workspace: Option<&mut PreparedDecodeWorkspace>,
    destination: &mut D,
) -> Result<(), Refusal>
where
    T: norito::NoritoSerialize + nc::DecodeRecordFields<D>,
    D: PreparedRecordDestination<T, Error = Error>,
{
    let limits = norito::canonical_decode_limits(bytes.len());
    if let Some(workspace) = workspace {
        if !workspace.belongs_to(pool) {
            norito::validate_canonical_header(bytes)
                .map_err(|error| Refusal::Decode(PreparedDecodeError::Codec(error)))?;
            return Err(Refusal::Decode(PreparedDecodeError::Scope(
                PreparedDecodeScopeError::ForeignPool,
            )));
        }
        workspace
            .decode_canonical_into::<T, _>(bytes, limits, destination)
            .map_err(Refusal::Decode)
    } else {
        PreparedDecodeWorkspace::decode_canonical_into_with_owned_controls::<T, _>(
            bytes,
            limits,
            pool,
            &mut None,
            destination,
        )
    }
}

struct Member {
    // Build the exact Global lookup key once, moving the funded account rather
    // than cloning it every time aggregate holdings are checked.
    id: AssetId,
    _custody: ControllerCustody,
}
impl std::borrow::Borrow<AccountId> for Member {
    fn borrow(&self) -> &AccountId {
        self.id.account()
    }
}
struct Roster(ChargedBuffer<Member>);
impl SerializePayload for Roster {
    fn serialize(&self, writer: &mut nc::Encoder<'_>) -> Result<(), norito::Error> {
        nc::write_element_sequence::<AccountId, _>(
            writer,
            self.0.as_slice().iter().map(|member| member.id.account()),
        )
    }
}

/// Immutable funded decoded UID policy. Authority requires a current State and key check.
pub struct AllocatedAssetUidPolicyV1 {
    /// Definition carried in the authenticated row.
    pub asset_definition_id: AssetDefinitionId,
    /// Opaque issuer commitment.
    pub uid: [u8; 32],
    /// Owner-selected revision.
    pub revision: u64,
    accounts: Roster,
    /// Aggregate holdings ceiling.
    pub holding_limit: Option<ChargedQuantity>,
    /// Selected calendar.
    pub daily_window: AssetUidDailyWindowV1,
    /// Customer spending ceiling.
    pub daily_spend_limit: Option<ChargedQuantity>,
    /// Gross outgoing ceiling.
    pub daily_outgoing_limit: Option<ChargedQuantity>,
}

/// Funded calendar record for one UID and day.
pub struct AllocatedAssetUidUsageV1 {
    /// Definition carried in the authenticated row.
    pub asset_definition_id: AssetDefinitionId,
    /// Opaque issuer commitment.
    pub uid: [u8; 32],
    /// Selected calendar.
    pub daily_window: AssetUidDailyWindowV1,
    /// UTC millisecond origin of the day.
    pub day_start_ms: u64,
    /// Cumulative payment spending.
    pub spend_amount: ChargedQuantity,
    /// Cumulative gross outgoing activity.
    pub outgoing_amount: ChargedQuantity,
}

struct Policy<'a> {
    pool: &'a AllocationBudget,
    definition: Option<AssetDefinitionId>,
    uid: [u8; 32],
    revision: u64,
    accounts: Option<Roster>,
    window: AssetUidDailyWindowV1,
    limits: [Option<ChargedQuantity>; 3],
    complete: bool,
}
struct Usage<'a> {
    pool: &'a AllocationBudget,
    definition: Option<AssetDefinitionId>,
    uid: [u8; 32],
    window: AssetUidDailyWindowV1,
    day: u64,
    amounts: [Option<ChargedQuantity>; 2],
    complete: bool,
}
fn unfinished() -> Refusal {
    Refusal::Decode(PreparedDecodeError::Destination(Error::Invariant(
        "unfinished UID row",
    )))
}

impl AllocatedAssetUidPolicyV1 {
    /// Decode the whole canonical row, borrowing the executing attempt's controls if present.
    ///
    /// # Errors
    /// Preserves canonical, counter, original pool and physical allocator refusals.
    pub fn decode(
        bytes: &[u8],
        pool: &AllocationBudget,
        workspace: Option<&mut PreparedDecodeWorkspace>,
    ) -> Result<Self, Refusal> {
        let mut d = Policy {
            pool,
            definition: None,
            uid: [0; 32],
            revision: 0,
            accounts: None,
            window: AssetUidDailyWindowV1::UtcDay,
            limits: [None, None, None],
            complete: false,
        };
        decode::<AssetUidPolicyV1, _>(bytes, pool, workspace, &mut d)?;
        let [holding_limit, daily_spend_limit, daily_outgoing_limit] = d.limits;
        Ok(Self {
            asset_definition_id: d.definition.ok_or_else(unfinished)?,
            uid: d.uid,
            revision: d.revision,
            accounts: d.accounts.ok_or_else(unfinished)?,
            holding_limit,
            daily_window: d.window,
            daily_spend_limit,
            daily_outgoing_limit,
        })
    }

    /// Check the original UID shape rule on the admitted projection.
    ///
    /// # Errors
    /// Rejects an empty identity, revision or membership.
    pub fn validate_shape(&self) -> Result<(), &'static str> {
        super::validate_uid_shape(&self.uid, self.revision, self.members().len())
    }

    /// Borrow the exact Global asset identifiers in canonical account order.
    pub fn members(&self) -> impl ExactSizeIterator<Item = &AssetId> {
        self.accounts.0.as_slice().iter().map(|member| &member.id)
    }

    /// Whether this exact account belongs to the authenticated roster.
    #[must_use]
    pub fn contains(&self, account: &AccountId) -> bool {
        self.accounts
            .0
            .as_slice()
            .binary_search_by(|member| member.id.account().cmp(account))
            .is_ok()
    }
}

impl AllocatedAssetUidUsageV1 {
    /// Decode and authenticate a calendar row through the same original controls as policy reads.
    ///
    /// # Errors
    /// Preserves canonical, counter, original pool and physical allocator refusals.
    pub fn decode(
        bytes: &[u8],
        pool: &AllocationBudget,
        workspace: Option<&mut PreparedDecodeWorkspace>,
    ) -> Result<Self, Refusal> {
        let mut d = Usage {
            pool,
            definition: None,
            uid: [0; 32],
            day: 0,
            window: AssetUidDailyWindowV1::UtcDay,
            amounts: [None, None],
            complete: false,
        };
        decode::<AssetUidUsageV1, _>(bytes, pool, workspace, &mut d)?;
        let [spend, outgoing] = d.amounts;
        Ok(Self {
            asset_definition_id: d.definition.ok_or_else(unfinished)?,
            uid: d.uid,
            daily_window: d.window,
            day_start_ms: d.day,
            spend_amount: spend.ok_or_else(unfinished)?,
            outgoing_amount: outgoing.ok_or_else(unfinished)?,
        })
    }
}

// These fixed leaves are the declared wire types. Byte arrays use the derive's
// raw-array field specialization. No heap-backed controller or amount uses it.
macro_rules! scalar {
    ($name:ident, $i:literal, $field:ident, $ty:ty) => {
        impl DecodeField<$i, $ty> for $name<'_> {
            type Value = ();
            fn decode_field(&mut self, field: CanonicalField<'_, $ty>) -> Result<(), Leaf> {
                self.$field = field.decode_owned()?.into();
                Ok(())
            }
        }
    };
}
macro_rules! record {
    ($name:ident, $wire:ty) => {
        impl FieldDestination for $name<'_> {
            type Error = Error;
        }
        impl PreparedRecordDestination<$wire> for $name<'_> {
            fn reset(&mut self) {
                self.complete = false;
            }
        }
        scalar!($name, 0, definition, AssetDefinitionId);
        scalar!($name, 1, uid, [u8; 32]);
    };
}
record!(Policy, AssetUidPolicyV1);
record!(Usage, AssetUidUsageV1);
scalar!(Policy, 2, revision, u64);
scalar!(Policy, 5, window, AssetUidDailyWindowV1);
scalar!(Usage, 2, window, AssetUidDailyWindowV1);
scalar!(Usage, 3, day, u64);

impl DecodeField<3, BTreeSet<AccountId>> for Policy<'_> {
    type Value = ();
    fn decode_field(&mut self, field: CanonicalField<'_, BTreeSet<AccountId>>) -> Result<(), Leaf> {
        let definition = self
            .definition
            .as_ref()
            .ok_or(norito::Error::LengthMismatch)?;
        let roster = field.decode_ordered_set(self.pool, |element| {
            let account = controller(element, self.pool)?;
            Ok(Member {
                id: AssetId::new(definition.clone(), account.value),
                _custody: account.custody,
            })
        })?;
        self.accounts = Some(Roster(roster));
        Ok(())
    }
}

macro_rules! limit {
    ($field:literal, $index:literal) => {
        impl DecodeField<$field, Option<Quantity>> for Policy<'_> {
            type Value = ();
            fn decode_field(
                &mut self,
                field: CanonicalField<'_, Option<Quantity>>,
            ) -> Result<(), Leaf> {
                self.limits[$index] = field.decode_optional(|q| quantity(q, self.pool))?;
                self.complete = $field == 7;
                Ok(())
            }
        }
    };
}
limit!(4, 0);
limit!(6, 1);
limit!(7, 2);

impl<const I: usize> DecodeField<I, Quantity> for Usage<'_> {
    type Value = ();
    fn decode_field(&mut self, field: CanonicalField<'_, Quantity>) -> Result<(), Leaf> {
        self.amounts[I - 4] = Some(quantity(field, self.pool)?);
        self.complete = I == 5;
        Ok(())
    }
}

// Re-emit the declared field order from borrowed, funded values. The original
// wire type supplies alignment, schema hash and the complete frame comparison.
impl SerializePayload for Policy<'_> {
    fn serialize(&self, writer: &mut nc::Encoder<'_>) -> Result<(), norito::Error> {
        #[derive(norito::NoritoSerialize)]
        struct View<'a> {
            definition: PayloadRef<'a, AssetDefinitionId>,
            uid: [u8; 32],
            revision: u64,
            accounts: PayloadRef<'a, Roster>,
            holding: Option<PayloadRef<'a, Quantity>>,
            window: AssetUidDailyWindowV1,
            spending: Option<PayloadRef<'a, Quantity>>,
            outgoing: Option<PayloadRef<'a, Quantity>>,
        }
        if !self.complete {
            return Err(norito::Error::LengthMismatch);
        }
        let [holding, spending, outgoing] = self
            .limits
            .each_ref()
            .map(|limit| limit.as_ref().map(|q| PayloadRef(q.get())));
        View {
            definition: PayloadRef(
                self.definition
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?,
            ),
            uid: self.uid,
            revision: self.revision,
            accounts: PayloadRef(
                self.accounts
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?,
            ),
            holding,
            window: self.window,
            spending,
            outgoing,
        }
        .serialize(writer)
    }
}
impl SerializePayload for Usage<'_> {
    fn serialize(&self, writer: &mut nc::Encoder<'_>) -> Result<(), norito::Error> {
        #[derive(norito::NoritoSerialize)]
        struct View<'a> {
            definition: PayloadRef<'a, AssetDefinitionId>,
            uid: [u8; 32],
            window: AssetUidDailyWindowV1,
            day: u64,
            spending: PayloadRef<'a, Quantity>,
            outgoing: PayloadRef<'a, Quantity>,
        }
        if !self.complete {
            return Err(norito::Error::LengthMismatch);
        }
        View {
            definition: PayloadRef(
                self.definition
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?,
            ),
            uid: self.uid,
            window: self.window,
            day: self.day,
            spending: PayloadRef(
                self.amounts[0]
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?
                    .get(),
            ),
            outgoing: PayloadRef(
                self.amounts[1]
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?
                    .get(),
            ),
        }
        .serialize(writer)
    }
}

fn controller(
    field: CanonicalField<'_, AccountId>,
    pool: &AllocationBudget,
) -> Result<ChargedAccount, Leaf> {
    let mut account = AccountDestination::new(pool);
    field.with_payload(|bytes| {
        account
            .decode(bytes, pool, None)
            .map_err(|error| leaf(error.into()))
    })?;
    account.complete.ok_or(Leaf::Destination(Error::Invariant(
        "unfinished UID controller",
    )))
}

/// Institutional enrollment projection for the native beneficial-ownership check.
///
/// Each entry authenticates exactly one declared schema. An FI record cannot
/// authorize a system account or vice versa, despite their common field types.
pub struct AllocatedAssetEnrollmentV1 {
    /// Definition carried by the original enrollment.
    pub asset_definition_id: AssetDefinitionId,
    /// Institutional account with its original controller charges.
    pub account: ChargedAccount,
    /// Installed enrollment revision.
    pub revision: u64,
    /// Whether this institutional enrollment is currently enabled.
    pub enabled: bool,
}

struct Enrollment<'a> {
    pool: &'a AllocationBudget,
    definition: Option<AssetDefinitionId>,
    account: Option<ChargedAccount>,
    revision: u64,
    enabled: Option<bool>,
}
impl FieldDestination for Enrollment<'_> {
    type Error = Error;
}
scalar!(Enrollment, 0, definition, AssetDefinitionId);
scalar!(Enrollment, 2, revision, u64);
scalar!(Enrollment, 3, enabled, bool);
impl DecodeField<1, AccountId> for Enrollment<'_> {
    type Value = ();
    fn decode_field(&mut self, field: CanonicalField<'_, AccountId>) -> Result<(), Leaf> {
        self.account = Some(controller(field, self.pool)?);
        Ok(())
    }
}
impl SerializePayload for Enrollment<'_> {
    fn serialize(&self, writer: &mut nc::Encoder<'_>) -> Result<(), norito::Error> {
        #[derive(norito::NoritoSerialize)]
        struct View<'a> {
            definition: PayloadRef<'a, AssetDefinitionId>,
            account: PayloadRef<'a, AccountId>,
            revision: u64,
            enabled: bool,
        }
        View {
            definition: PayloadRef(
                self.definition
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?,
            ),
            account: PayloadRef(
                self.account
                    .as_ref()
                    .ok_or(norito::Error::LengthMismatch)?
                    .get(),
            ),
            revision: self.revision,
            enabled: self.enabled.ok_or(norito::Error::LengthMismatch)?,
        }
        .serialize(writer)
    }
}
macro_rules! enrollment {
    ($method:ident, $wire:ty) => {
        impl PreparedRecordDestination<$wire> for Enrollment<'_> {
            fn reset(&mut self) { self.enabled = None; }
        }
        impl AllocatedAssetEnrollmentV1 {
            #[doc = concat!("Authenticate the original ", stringify!($wire), " frame and account graph.")]
            ///
            /// # Errors
            /// Preserves schema, parser, pool and physical allocator failures.
            pub fn $method(bytes: &[u8], pool: &AllocationBudget, workspace: Option<&mut PreparedDecodeWorkspace>) -> Result<Self, Refusal> {
                let mut d = Enrollment { pool, definition: None, account: None, revision: 0, enabled: None };
                decode::<$wire, _>(bytes, pool, workspace, &mut d)?;
                Ok(Self {
                    asset_definition_id: d.definition.ok_or_else(unfinished)?,
                    account: d.account.ok_or_else(unfinished)?,
                    revision: d.revision, enabled: d.enabled.ok_or_else(unfinished)?,
                })
            }
        }
    };
}
enrollment!(decode_fi, AssetFiV1);
enrollment!(decode_system, AssetUidSystemAccountV1);

#[cfg(test)]
mod tests;
