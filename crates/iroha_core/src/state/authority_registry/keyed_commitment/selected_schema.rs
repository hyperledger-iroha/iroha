//! Resolve the authenticated table and codec identities of one governed root selection.

use std::sync::Arc;

use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    runtime::ReleaseCatalog,
};
use iroha_allocation::{AllocationBudget, ChargedShared};
use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1, SchemaV1,
    StorageShapeV1,
};
use iroha_data_model::sumeragi_finality::{
    CarrierStateSchemaError, SelectedStateSchemaV1,
    keyed_schema::{NativeStateSchemaError, TableDescriptor},
};

/// Resolved schema of a keyed root. The digest binds both the selected commitment profile
/// and the complete ordered descriptor, including codec identities at this height.
pub(crate) struct SelectedStateSchema {
    pub(crate) schema: SelectedStateSchemaV1,
    pub(crate) digest: [u8; 32],
    /// Present only for the new carrier profile; empty virtual tables still need one owner.
    pub(crate) carrier_tables: Option<usize>,
    // Exact installed identities for reuse by the next native execution in this pool.
    native_storage: Vec<DefinitionId>,
    // Drops after the actual directory and identity allocations.
    directory: Option<iroha_allocation::AllocationReservation>,
}

/// Cloning an execution, cut or reader retains its original directory and pool charge.
pub(crate) type SelectedSchemaHandle = ChargedShared<SelectedStateSchema>;

impl SelectedStateSchema {
    /// Only installed storage participates. Runtime extensions can replace a value codec
    /// while keeping the same table name. Always read that codec from the actual selection.
    pub(crate) fn resolve(
        catalog: &ReleaseCatalog,
        selection: &RootSelectionV1,
    ) -> Result<Self, String> {
        let schema = SelectedStateSchemaV1::from_selection(selection, &catalog.definitions)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            digest: schema.digest(),
            schema,
            carrier_tables: None,
            native_storage: Vec::new(),
            directory: None,
        })
    }

    /// Only a retained native cut in the same pool can supply the directory. In particular,
    /// warming the release-catalog cache cannot pay for a node's restored State.
    pub(crate) fn resolve_native_funded(
        catalog: &ReleaseCatalog,
        selection: &RootSelectionV1,
        budget: &AllocationBudget,
        prior: Option<&SelectedSchemaHandle>,
    ) -> Result<SelectedSchemaHandle, ExecutionAttemptError<String>> {
        let ids = &selection.installed_storage;
        if selection.commitment_profile != iroha_data_model::runtime::keyed_state::profile_id()
            || !catalog
                .keyed_storage
                .iter()
                .all(|id| ids.binary_search(id).is_ok())
        {
            return Err(ExecutionAttemptError::Rejected(
                "keyed profile requires every State-level storage owner".into(),
            ));
        }
        if let Some(original) = prior
            && original.belongs_to(budget)
            && original.carrier_tables.is_none()
            && original.native_storage == *ids
        {
            return Ok(original.clone());
        }

        let overflow = || {
            ExecutionAttemptError::Rejected(
                "native directory allocation is unrepresentable".to_owned(),
            )
        };
        let id_layout =
            std::alloc::Layout::array::<DefinitionId>(ids.len()).map_err(|_| overflow())?;
        let tables =
            std::alloc::Layout::array::<TableDescriptor>(ids.len()).map_err(|_| overflow())?;
        let mut retained = id_layout
            .size()
            .checked_add(tables.size())
            .ok_or_else(overflow)?;
        let codec_len = |codec: &SchemaV1| match codec {
            SchemaV1::Codec(name) => Ok(name.len()),
            SchemaV1::Carrier(_) => Err(ExecutionAttemptError::Rejected(
                "native storage requires a native codec".to_owned(),
            )),
        };
        for id in ids {
            let Some(DefinitionDescriptorV1::Storage(storage)) = catalog.definitions.get(id) else {
                return Err(ExecutionAttemptError::Rejected(
                    "missing native storage".into(),
                ));
            };
            let key = match &storage.shape {
                StorageShapeV1::Table { key } => codec_len(key)?,
                StorageShapeV1::Cell => 0,
            };
            for bytes in [storage.namespace.len(), key, codec_len(&storage.value)?] {
                retained = retained.checked_add(bytes).ok_or_else(overflow)?;
            }
        }
        Self::resolve_funded(retained, 0, budget, || {
            let schema = SelectedStateSchemaV1::try_from_selection(selection, &catalog.definitions)
                .map_err(|error| match error {
                    NativeStateSchemaError::Invalid(error) => {
                        ExecutionAttemptError::Rejected(error.to_string())
                    }
                    NativeStateSchemaError::Codec(original) => {
                        canonical_decode_attempt_error(original, |error| error.to_string())
                    }
                    NativeStateSchemaError::Allocator(original) => {
                        ExecutionAttemptError::Deferred(original.into())
                    }
                })?;
            let mut native_storage = Vec::new();
            native_storage
                .try_reserve_exact(ids.len())
                .map_err(|original| {
                    ExecutionAttemptError::Deferred(
                        iroha_allocation::AllocatorRefusal::from_vec_reserve(original, id_layout)
                            .into(),
                    )
                })?;
            native_storage.extend_from_slice(ids);
            Ok(Self {
                digest: schema.digest(),
                schema,
                carrier_tables: None,
                native_storage,
                directory: None,
            })
        })
    }

    /// Resolve dynamic carrier definitions from the actual authenticated World, while every
    /// native storage codec must still have its exact compiled original source owner.
    pub(crate) fn resolve_carrier(
        catalog: &ReleaseCatalog,
        selection: &RootSelectionV1,
        published: &impl DefinitionLookup,
    ) -> Result<Self, crate::execution_attempt::ExecutionAttemptError<String>> {
        let schema = SelectedStateSchemaV1::from_carrier_selection(selection, published).map_err(
            |error| match error {
                CarrierStateSchemaError::Codec(original) => {
                    canonical_decode_attempt_error(original, |error| error.to_string())
                }
                error => ExecutionAttemptError::Rejected(error.to_string()),
            },
        )?;
        let mut carrier_tables = 0;
        for id in &selection.installed_storage {
            let Some(definition @ DefinitionDescriptorV1::Storage(storage)) =
                published.definition(id)
            else {
                return Err(ExecutionAttemptError::Rejected(
                    "selected storage disappeared".into(),
                ));
            };
            if matches!(&storage.value, SchemaV1::Carrier(_)) {
                carrier_tables += 1;
            } else if catalog.definitions.get(id) != Some(definition)
                || !(catalog.world_storage.values().any(|owner| owner == id)
                    || catalog.keyed_storage.contains(id))
            {
                return Err(ExecutionAttemptError::Rejected(
                    "selected native storage has no exact compiled source owner".into(),
                ));
            }
        }
        Ok(Self {
            digest: schema.digest(),
            schema,
            carrier_tables: Some(carrier_tables),
            native_storage: Vec::new(),
            directory: None,
        })
    }

    /// Admit the complete dynamic directory and its actual shared control from the State's
    /// original pool before construction; its final clone refunds only after destruction.
    pub(crate) fn resolve_carrier_funded(
        catalog: &ReleaseCatalog,
        selection: &RootSelectionV1,
        published: &impl DefinitionLookup,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<SelectedSchemaHandle, crate::execution_attempt::ExecutionAttemptError<String>> {
        let (retained, scratch) =
            SelectedStateSchemaV1::carrier_selection_allocation_bytes(selection, published)
                .map_err(|error| ExecutionAttemptError::Rejected(error.to_string()))?;
        Self::resolve_funded(retained, scratch, budget, || {
            Self::resolve_carrier(catalog, selection, published)
        })
    }

    fn resolve_funded(
        retained: usize,
        scratch: usize,
        budget: &AllocationBudget,
        resolve: impl FnOnce() -> Result<Self, ExecutionAttemptError<String>>,
    ) -> Result<SelectedSchemaHandle, ExecutionAttemptError<String>> {
        use crate::execution_attempt::ExecutionDeferred;
        use iroha_allocation::PrepaidSharedError;
        let payload = retained.checked_add(scratch).ok_or_else(|| {
            ExecutionAttemptError::Rejected("keyed directory allocation is unrepresentable".into())
        })?;
        let layout = std::alloc::Layout::array::<u8>(payload).map_err(|_| {
            ExecutionAttemptError::Rejected("keyed directory allocation is unrepresentable".into())
        })?;
        let mut reservation = budget
            .try_reserve_layouts([layout, ChargedShared::<Self>::allocation_layout()])
            .map_err(|original| ExecutionAttemptError::Deferred(original.into()))?;
        let shell =
            ChargedShared::<Self>::reserve_from(&mut reservation).map_err(|error| match error {
                original @ PrepaidSharedError::Allocator { .. } => ExecutionAttemptError::Deferred(
                    iroha_allocation::AllocatorRefusal::try_from(original)
                        .expect("matched allocator refusal")
                        .into(),
                ),
                PrepaidSharedError::Reservation(_) => ExecutionAttemptError::Deferred(
                    ExecutionDeferred::from(ivm::error::ExecutionDeferral::LocalInvariantViolation),
                ),
            })?;
        let mut schema = resolve()?;
        schema.directory = Some(
            reservation
                .try_partition_bytes(retained)
                .expect("measured retained directory remainder"),
        );
        Ok(shell.initialize(schema))
    }
}

/// Release and governance queries cache their last immutable schema independently.
/// State execution and publication use only the funded handles above.
pub(crate) struct SelectedSchemaCache {
    last: parking_lot::Mutex<Option<(DefinitionId, Vec<DefinitionId>, Arc<SelectedStateSchema>)>>,
}

impl SelectedSchemaCache {
    pub(crate) const fn new() -> Self {
        Self {
            last: parking_lot::Mutex::new(None),
        }
    }
    pub(crate) fn get(
        &self,
        catalog: &ReleaseCatalog,
        selection: &RootSelectionV1,
    ) -> Result<Arc<SelectedStateSchema>, String> {
        let mut last = self.last.lock();
        if let Some((profile, storage, schema)) = last.as_ref()
            && *profile == selection.commitment_profile
            && storage == &selection.installed_storage
        {
            return Ok(Arc::clone(schema));
        }
        let schema = Arc::new(SelectedStateSchema::resolve(catalog, selection)?);
        *last = Some((
            selection.commitment_profile,
            selection.installed_storage.clone(),
            Arc::clone(&schema),
        ));
        Ok(schema)
    }
}
