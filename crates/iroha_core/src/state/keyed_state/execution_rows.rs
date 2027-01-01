//! The rows of one published execution, for a reader that outlives the publication.
//!
//! The State itself keeps the present version and the one before it. A reader that serves other
//! recent heights keeps copies of its own (`specs/ledger_state_finality.md`), so block execution
//! and publication do no work for it.

use super::*;

/// Every row that one published execution certified.
///
/// A copy shares the tree with its State. It holds no view and no lock, and the State goes on
/// without it. Rows that later blocks replaced stay charged to the State's execution pool until
/// the last copy is dropped, so whoever keeps copies has to bound them.
#[derive(Clone)]
pub struct KeyedExecution {
    tip: NativeExecutionTip,
    rows: KeyedStateTreeV1,
    schema: SelectedSchemaHandle,
}

impl State {
    /// The executions whose rows this State can prove now: the previous one, then the present one.
    ///
    /// An entry is absent if its height has no keyed execution, for example because the State
    /// came from a snapshot of that height.
    #[must_use]
    pub fn keyed_executions(&self) -> [Option<KeyedExecution>; 2] {
        let versions = self.keyed_versions.lock();
        [&versions.previous, &versions.current]
            .map(|cut| cut.as_ref().and_then(KeyedCut::original_execution))
    }
}

impl KeyedCut {
    /// `X_h`, without the State published after it.
    pub(super) fn original_execution(&self) -> Option<KeyedExecution> {
        self.execution.as_ref().map(|rows| KeyedExecution {
            tip: self.tip,
            rows: rows.clone(),
            schema: self.schema.clone(),
        })
    }
}

impl KeyedExecution {
    /// The execution that published these rows.
    #[must_use]
    pub const fn tip(&self) -> NativeExecutionTip {
        self.tip
    }

    /// Whether both executions use one schema. A tree under another schema is a complete copy.
    #[must_use]
    pub fn same_schema(&self, other: &Self) -> bool {
        self.schema.digest == other.schema.digest
    }

    /// The stored bytes of one exact row.
    #[must_use]
    pub fn value(&self, table: &str, key: &[u8]) -> Option<&[u8]> {
        self.rows.get(&StateKeyV1 {
            table: table.to_owned(),
            key: key.to_vec(),
        })
    }

    /// One exact row as a `T`, or `None` if there is no such row.
    ///
    /// # Errors
    /// The stored bytes are not the canonical encoding of a `T`.
    pub fn row<T: norito::codec::Decode>(
        &self,
        table: &str,
        key: &[u8],
    ) -> Result<Option<T>, norito::core::Error> {
        let Some(bytes) = self.value(table, key) else {
            return Ok(None);
        };
        let row = norito::codec::decode_bare_with_layout(bytes, norito::core::WireLayout::Compact)?;
        norito::codec::verify_exact_payload(&row, bytes)?;
        Ok(Some(row))
    }

    /// Prove rows of this execution against its independently verified certificate.
    ///
    /// The caller owns the authorization and keeps the bounded working set through encoding.
    ///
    /// # Errors
    /// The certificate belongs to another execution, the keys are malformed, or capacity is
    /// exhausted.
    pub fn certified_rows(
        &self,
        block: &CommittedBlock,
        selectors: &[(String, Vec<u8>)],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<FundedKeyedStateRows, String> {
        check_selection(block, selectors)?;
        if self.tip.height() != block.height()
            || self.tip.iroha_hash() != block.block_hash()
            || self.tip.core_hash() != block.core_hash()
            || self.tip.result() != block.result()
            || &self.rows.root() != block.commitment().execution.world_state_root.as_ref()
        {
            return Err("keyed version differs from the certified execution".into());
        }
        self.prove_rows(selectors, budget)
    }

    /// Original values and witnesses. Authenticating the execution is up to the caller.
    pub(super) fn prove_rows(
        &self,
        selectors: &[(String, Vec<u8>)],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<FundedKeyedStateRows, String> {
        use iroha_data_model::sumeragi_finality::{
            MAX_STATE_PROOF_KEY_BYTES_V1, MAX_STATE_PROOF_TABLE_BYTES_V1,
        };
        let execution = &self.rows;
        if execution.schema_digest() != self.schema.digest {
            return Err("keyed version differs from the selected schema".into());
        }
        let headers = budget
            .try_reserve_bytes(
                selectors.len()
                    * (std::mem::size_of::<KeyedStateRowV1>()
                        + 2 * std::mem::size_of::<iroha_allocation::AllocationReservation>())
                    + std::mem::size_of::<iroha_allocation::AllocationReservation>(),
            )
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::with_capacity(selectors.len());
        let mut retained = Vec::with_capacity(selectors.len() * 2 + 1);
        retained.push(headers);
        let mut bytes = 0usize;
        for (table, key) in selectors {
            if table.len() > MAX_STATE_PROOF_TABLE_BYTES_V1
                || key.len() > MAX_STATE_PROOF_KEY_BYTES_V1
            {
                return Err("State proof selector exceeds its bound".into());
            }
            self.schema
                .schema
                .check_key(table, key)
                .map_err(|error| error.to_string())?;
            let key_charge = budget
                .try_reserve_bytes(table.len() + key.len())
                .map_err(|e| e.to_string())?;
            let position = StateKeyV1 {
                table: table.clone(),
                key: key.clone(),
            };
            let value = execution.get(&position);
            let size = value
                .map_or(0, <[u8]>::len)
                .checked_add(
                    execution
                        .proof_heap_bytes(&position)
                        .map_err(|e| e.to_string())?,
                )
                .ok_or("State response size overflow")?;
            bytes = bytes
                .checked_add(size)
                .ok_or("State response size overflow")?;
            if bytes > MAX_STATE_ROWS_FRAME_BYTES_V1 {
                return Err("State response exceeds its bound".into());
            }
            retained.push(key_charge);
            retained.push(budget.try_reserve_bytes(size).map_err(|e| e.to_string())?);
            let witness = execution
                .prove(&position)
                .map_err(|error| error.to_string())?;
            rows.push(KeyedStateRowV1 {
                position,
                value: value.map(<[u8]>::to_vec),
                witness,
            });
        }
        Ok(FundedKeyedStateRows {
            rows: KeyedStateRowsV1 {
                height: self.tip.height(),
                block_hash: self.tip.iroha_hash(),
                schema_hash: self.schema.digest,
                rows,
            },
            _reservations: retained,
        })
    }
}
