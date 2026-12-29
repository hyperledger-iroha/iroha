//! Immutable Global AMX generations. The old and proposed graphs coexist until publication.
//!
//! Even the undo generation must remain funded while an old reader can reach it.
//! The edit borrows the authenticated inputs for both planning and construction.
//! It cannot mutate, extend or free any of the original allocations.

mod snapshot;

use std::{fmt, ops::Deref};

use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedShared, RetainedPayload};
use iroha_data_model::{
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_amx::{
        AmxBeginV1, AmxDataspaceV1, AmxDecidedV1, AmxForeignInstanceV1, AmxGlobalEntryV1, AmxYesV1,
        SumeragiAmxState,
    },
};
use iroha_model_base::topology::DataSpaceId;
use norito::{
    core::{Encoder, SerializePayload},
    json::{self, JsonSerialize},
};

use super::{Construction, Demand, GraphError};

type Owner = ChargedShared<RetainedPayload<SumeragiAmxState>>;

/// One Global AMX State generation. Cloning shares all original allocations.
/// The empty cut has no nested allocations. Its Cell shells are charged independently.
#[derive(Clone, Default)]
pub struct RetainedGlobalAmx(Option<Owner>);

/// Only authenticated coordinator actions can name a change. The plan is immutable
/// while the original-pool ledger and the new canonical payload are constructed.
#[derive(Clone, Copy)]
pub(in crate::sumeragi::amx) enum Edit<'a> {
    #[cfg(test)]
    Copy,
    Register(usize, &'a AmxDataspaceV1),
    Handoff(usize, &'a ValidatorEpochContextV1),
    Begin(usize, &'a AmxGlobalEntryV1),
    Update {
        index: usize,
        vote: Option<(usize, AmxYesV1)>,
        decision: Option<AmxDecidedV1>,
    },
    Prune(u64, u64),
}

impl RetainedGlobalAmx {
    /// All graph charges and the shared header originate in the same pool.
    pub(in crate::sumeragi::amx) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.0.as_ref().is_none_or(|owner| owner.belongs_to(budget))
    }

    #[cfg(test)]
    pub(in crate::sumeragi::amx) fn allocation_bytes(&self) -> Option<usize> {
        self.0
            .as_ref()?
            .allocation_bytes()?
            .checked_add(Owner::allocation_layout().size())
    }

    /// Admit a complete fixture cut through the production edit path.
    #[cfg(test)]
    pub(crate) fn admit(
        source: &SumeragiAmxState,
        budget: &AllocationBudget,
    ) -> Result<Self, GraphError> {
        Self::project(source, Edit::Copy, budget)
    }

    pub(in crate::sumeragi::amx) fn project(
        source: &SumeragiAmxState,
        edit: Edit<'_>,
        budget: &AllocationBudget,
    ) -> Result<Self, GraphError> {
        let SumeragiAmxState {
            dataspaces,
            transactions,
        } = source;
        let (space_slot, space) = match edit {
            Edit::Register(slot, new) => (slot, Some(new)),
            _ => (dataspaces.len(), None),
        };
        let (entry_slot, entry) = match edit {
            Edit::Begin(slot, new) => (slot, Some(new)),
            _ => (transactions.len(), None),
        };
        let spaces = dataspaces[..space_slot]
            .iter()
            .chain(space)
            .chain(&dataspaces[space_slot..])
            .enumerate()
            .map(|(index, row)| {
                let AmxDataspaceV1 { dataspace, tracker } = row;
                let AmxForeignInstanceV1 {
                    instance,
                    result_scope,
                    current,
                    previous,
                } = tracker;
                let (current, previous) = match edit {
                    Edit::Handoff(slot, next) if slot == index => (next, Some(current)),
                    _ => (current, previous.as_ref()),
                };
                (dataspace, instance, result_scope, current, previous)
            });
        let entries = transactions[..entry_slot]
            .iter()
            .chain(entry)
            .chain(&transactions[entry_slot..])
            .enumerate()
            .filter_map(|(slot, row)| match edit {
                Edit::Prune(height, time) if row.begin.is_due(height, time) => None,
                Edit::Update {
                    index,
                    vote,
                    decision,
                } if slot == index => Some((row, vote, decision)),
                _ => Some((row, None, row.decided)),
            });

        let space_count = spaces.clone().count();
        let entry_count = entries.clone().count();
        if space_count == 0 && entry_count == 0 {
            return Ok(Self::default());
        }
        let mut demand = Demand::default();
        demand.array::<AmxDataspaceV1>(space_count)?;
        demand.array::<AmxGlobalEntryV1>(entry_count)?;
        for (_, _, _, current, previous) in spaces.clone() {
            demand.context(current)?;
            if let Some(previous) = previous {
                demand.context(previous)?;
            }
        }
        for (row, vote, _) in entries.clone() {
            demand.array::<DataSpaceId>(row.begin.participants.len())?;
            let count = row
                .yes
                .len()
                .checked_add(usize::from(vote.is_some()))
                .ok_or(AllocationRefusal::DemandOverflow)?;
            demand.array::<AmxYesV1>(count)?;
        }
        let mut construction =
            Construction::new_with_control(demand, budget, Owner::allocation_layout().size())?;
        let mut dataspaces = construction.buffer(space_count)?;
        let mut transactions = construction.buffer(entry_count)?;
        for (dataspace, instance, result_scope, current, previous) in spaces {
            dataspaces.push_reserved(AmxDataspaceV1 {
                dataspace: *dataspace,
                tracker: AmxForeignInstanceV1 {
                    instance: *instance,
                    result_scope: *result_scope,
                    current: construction.context(current, budget)?,
                    previous: previous
                        .map(|context| construction.context(context, budget))
                        .transpose()?,
                },
            });
        }
        for (row, vote, decided) in entries {
            transactions.push_reserved(Self::copy_entry(&mut construction, row, vote, decided)?);
        }
        let value = SumeragiAmxState {
            dataspaces: construction.vector(dataspaces)?,
            transactions: construction.vector(transactions)?,
        };
        Self::finish(value, construction, budget)
    }

    fn copy_entry(
        owner: &mut Construction,
        row: &AmxGlobalEntryV1,
        vote: Option<(usize, AmxYesV1)>,
        decided: Option<AmxDecidedV1>,
    ) -> Result<AmxGlobalEntryV1, GraphError> {
        let AmxGlobalEntryV1 {
            begin,
            begun_at,
            begun_time_ms,
            original_cadence_ms,
            yes: original,
            decided: _,
        } = row;
        let AmxBeginV1 {
            tx,
            participants: original_participants,
            deadline,
            expires_at_ms,
        } = begin;
        let mut participants = owner.buffer(original_participants.len())?;
        participants
            .append(original_participants)
            .map_err(|error| GraphError::Invalid(error.to_string()))?;
        let mut yes = owner.buffer(original.len() + usize::from(vote.is_some()))?;
        yes.append(original)
            .map_err(|error| GraphError::Invalid(error.to_string()))?;
        if let Some((slot, vote)) = vote {
            yes.insert_reserved(slot, vote);
        }
        Ok(AmxGlobalEntryV1 {
            begin: AmxBeginV1 {
                tx: *tx,
                participants: owner.vector(participants)?,
                deadline: *deadline,
                expires_at_ms: *expires_at_ms,
            },
            begun_at: *begun_at,
            begun_time_ms: *begun_time_ms,
            original_cadence_ms: *original_cadence_ms,
            yes: owner.vector(yes)?,
            decided,
        })
    }

    #[allow(
        unsafe_code,
        reason = "all nested backing, keys and proof bytes move into the immutable payload with their original ledger"
    )]
    fn finish(
        value: SumeragiAmxState,
        mut construction: Construction,
        budget: &AllocationBudget,
    ) -> Result<Self, GraphError> {
        let charges = construction
            .charges
            .take()
            .expect("Global AMX allocation ledger");
        if charges.as_slice().len() != charges.capacity()
            || construction.reservation.remaining_bytes() != Owner::allocation_layout().size()
        {
            drop(value);
            drop(charges);
            return Err(GraphError::Invalid(
                "Global AMX exact demand changed".into(),
            ));
        }
        // SAFETY: the complete candidate, including all vector backings and key boxes,
        // is private and immutable. Each exact backing owner enters the ledger above.
        // The ledger is dropped after the payload on success and refusal alike.
        let owned = unsafe { RetainedPayload::try_new(value, charges, budget) }.map_err(
            |(value, charges, error)| {
                drop(value);
                drop(charges);
                GraphError::Invalid(error.to_string())
            },
        )?;
        let shared = Owner::from_reservation(owned, &mut construction.reservation).map_err(
            |(owned, error)| {
                drop(owned);
                match error {
                    iroha_allocation::PrepaidSharedError::Allocator { requested_bytes } => {
                        GraphError::Allocator {
                            bytes: requested_bytes,
                        }
                    }
                    invalid => GraphError::Invalid(invalid.to_string()),
                }
            },
        )?;
        Ok(Self(Some(shared)))
    }
}

impl Deref for RetainedGlobalAmx {
    type Target = SumeragiAmxState;
    fn deref(&self) -> &Self::Target {
        static EMPTY: SumeragiAmxState = SumeragiAmxState {
            dataspaces: Vec::new(),
            transactions: Vec::new(),
        };
        self.0.as_ref().map_or(&EMPTY, |owner| owner.get())
    }
}
impl fmt::Debug for RetainedGlobalAmx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}
impl PartialEq for RetainedGlobalAmx {
    fn eq(&self, other: &Self) -> bool {
        self.deref() == other.deref()
    }
}
impl Eq for RetainedGlobalAmx {}
impl norito::NoritoSchema for RetainedGlobalAmx {
    fn nominal_name() -> String {
        <SumeragiAmxState as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <SumeragiAmxState as norito::NoritoSchema>::frame_name()
    }
}
#[cfg(test)]
impl iroha_schema::TypeId for RetainedGlobalAmx {
    fn id() -> String {
        <SumeragiAmxState as iroha_schema::TypeId>::id()
    }
}
#[cfg(test)]
impl iroha_schema::IntoSchema for RetainedGlobalAmx {
    fn type_name() -> String {
        <SumeragiAmxState as iroha_schema::IntoSchema>::type_name()
    }
    fn update_schema_map(map: &mut iroha_schema::MetaMap) {
        <SumeragiAmxState as iroha_schema::IntoSchema>::update_schema_map(map);
    }
}
impl SerializePayload for RetainedGlobalAmx {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        self.deref().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.deref().encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.deref().encoded_len_exact()
    }
}
impl JsonSerialize for RetainedGlobalAmx {
    fn json_serialize(&self, out: &mut String) {
        self.deref().json_serialize(out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        self.deref().json_serialize_to(out)
    }
}
