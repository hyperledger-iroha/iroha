//! The AMX recorder owns its key, exact frame backing and index node under the State
//! execution pool. Overlays donate these nodes without an allocation during commit.
//! The AVL ordering bounds both lookup and destruction depth for sorted deadline batches.

use std::{alloc::Layout, cmp::Ordering, io, mem};

use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBuffer};
use iroha_data_model::sumeragi_amx::{AMX_RECORD_WITNESS_KEY_BYTES, AmxError, AmxRecordV1};

use super::ExecKv;
use crate::sumeragi::amx::{AmxWriteError, NativeAmxAdmissionError as GraphError};

/// A private, fully funded group of AMX writes, movable into the active overlay.
#[derive(Default)]
pub(crate) struct AmxWrites(Option<ChargedBuffer<Node>>);

struct Node {
    key: ChargedBuffer<u8>,
    value: ChargedBuffer<u8>,
    children: [AmxWrites; 2],
    height: usize,
}

struct Frame(ChargedBuffer<u8>);

impl io::Write for Frame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.append(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encoding(error: norito::core::DecodeAttemptError) -> AmxError {
    if error.kind() == norito::core::DecodeAttemptErrorKind::Invalid {
        AmxError::Encoding(error.to_string())
    } else {
        AmxError::Resource(error)
    }
}

impl AmxWrites {
    /// Count the real canonical frame before reserving key, value and index together.
    /// No edit reaches this batch until the counted frame has been written in full.
    pub(crate) fn record(
        &mut self,
        record: &AmxRecordV1,
        budget: &AllocationBudget,
    ) -> Result<(), AmxWriteError> {
        let len = norito::core::classify_decode_attempt(|| norito::canonical_frame_len(record))
            .map_err(encoding)?;
        let bytes = Layout::array::<u8>(len)
            .map_err(|_| GraphError::Admission(AllocationRefusal::DemandOverflow))?;
        let mut reservation = budget
            .try_reserve_layouts([
                Layout::new::<Node>(),
                Layout::new::<[u8; AMX_RECORD_WITNESS_KEY_BYTES]>(),
                bytes,
            ])
            .map_err(GraphError::from)?;
        let mut key =
            ChargedBuffer::from_reservation(AMX_RECORD_WITNESS_KEY_BYTES, &mut reservation)
                .map_err(GraphError::from)?;
        key.append(&record.witness_key())
            .map_err(|error| GraphError::Invalid(error.to_string()))?;
        let mut frame = Frame(
            ChargedBuffer::from_reservation(len, &mut reservation).map_err(GraphError::from)?,
        );
        norito::core::classify_decode_attempt(|| {
            norito::core::write_canonical_to_writer(record, &mut frame)
        })
        .map_err(encoding)?;
        if frame.0.as_slice().len() != len {
            return Err(GraphError::Invalid("AMX witness frame size changed".into()).into());
        }
        let mut node =
            ChargedBuffer::from_reservation(1, &mut reservation).map_err(GraphError::from)?;
        node.push_reserved(Node {
            key,
            value: frame.0,
            children: Default::default(),
            height: 1,
        });
        drop(self.insert(Self(Some(node))));
        Ok(())
    }

    /// Merge a complete batch only into its caller's current recording scope.
    pub(crate) fn publish(mut self) {
        if self.is_empty() {
            return;
        }
        let mut retired = Self::default();
        // Both suppressed writes and replaced nodes retire after SLOT and the TLS borrow.
        super::with_active_slot(|witness| witness.amx.merge(mem::take(&mut self), &mut retired));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn root(&self) -> &Node {
        &self.0.as_ref().expect("populated AMX node").as_slice()[0]
    }

    fn root_mut(&mut self) -> &mut Node {
        &mut self.0.as_mut().expect("populated AMX node").as_mut_slice()[0]
    }

    fn height(&self) -> usize {
        self.0.as_ref().map_or(0, |node| node.as_slice()[0].height)
    }

    fn update_height(&mut self) {
        let node = self.root_mut();
        node.height = 1 + node.children[0].height().max(node.children[1].height());
    }

    fn promote(&mut self, side: usize) {
        let mut pivot = mem::take(&mut self.root_mut().children[side]);
        self.root_mut().children[side] = mem::take(&mut pivot.root_mut().children[1 - side]);
        self.update_height();
        pivot.root_mut().children[1 - side] = mem::take(self);
        pivot.update_height();
        *self = pivot;
    }

    // Incoming is a single detached node. The latest value wins, just as for ordinary writes.
    fn insert(&mut self, mut incoming: Self) -> Self {
        if self.is_empty() {
            *self = incoming;
            return Self::default();
        }
        let side = match incoming
            .root()
            .key
            .as_slice()
            .cmp(self.root().key.as_slice())
        {
            Ordering::Equal => {
                mem::swap(&mut self.root_mut().value, &mut incoming.root_mut().value);
                return incoming;
            }
            Ordering::Less => 0,
            Ordering::Greater => 1,
        };
        let retired = self.root_mut().children[side].insert(incoming);
        self.update_height();
        let children = &mut self.root_mut().children;
        if children[side].height() > children[1 - side].height() + 1 {
            let grandchildren = &children[side].root().children;
            if grandchildren[1 - side].height() > grandchildren[side].height() {
                children[side].promote(1 - side);
            }
            self.promote(side);
        }
        retired
    }

    /// Overlay merges consume donated allocations. Retain replaced owners outside
    /// the recorder lock so a pool wake cannot re-enter the recorder mid-merge.
    pub(super) fn merge(&mut self, mut source: Self, retired: &mut Self) {
        if source.is_empty() {
            return;
        }
        if self.is_empty() {
            *self = source;
            return;
        }
        let children = mem::take(&mut source.root_mut().children);
        source.root_mut().height = 1;
        let old = self.insert(source);
        if !old.is_empty() {
            drop(retired.insert(old));
        }
        for child in children {
            self.merge(child, retired);
        }
    }

    /// Confirm the source of every still-owned backing before admitting the final
    /// write vector and its charge ledger. No other execution can lend its budget.
    pub(crate) fn count_for(&self, pool: &AllocationBudget) -> Option<usize> {
        let Some(slot) = &self.0 else { return Some(0) };
        let node = self.root();
        if !slot.belongs_to(pool) || !node.key.belongs_to(pool) || !node.value.belongs_to(pool) {
            return None;
        }
        node.children.iter().try_fold(1usize, |count, child| {
            count.checked_add(child.count_for(pool)?)
        })
    }

    /// Donate the exact allocations to the immutable witness. Only this private
    /// recorder's index nodes retire. The recipient takes the original key/value charges.
    pub(crate) fn transfer(self, visit: &mut impl FnMut(ChargedBuffer<u8>, ChargedBuffer<u8>)) {
        if let Some(mut slot) = self.0 {
            let Node {
                key,
                value,
                children: [left, right],
                ..
            } = slot.pop().expect("populated AMX node");
            left.transfer(visit);
            visit(key, value);
            right.transfer(visit);
        }
    }

    /// Borrow the first recorded allocations to check donation without a copy.
    #[cfg(test)]
    pub(crate) fn original_buffers(&self) -> (&[u8], &[u8]) {
        (self.root().key.as_slice(), self.root().value.as_slice())
    }

    fn export(&self, writes: &mut Vec<ExecKv>) {
        if !self.is_empty() {
            let node = self.root();
            node.children[0].export(writes);
            writes.push(ExecKv {
                key: node.key.as_slice().to_vec(),
                value: node.value.as_slice().to_vec(),
            });
            node.children[1].export(writes);
        }
    }

    /// The AMX tag is disjoint from all ordinary keys. Preserve the canonical
    /// combined byte ordering even when the recorder contains both kinds.
    /// Only the standalone diagnostic drain and snapshot make these independent copies.
    /// The State capture path consumes the original allocations with `transfer`.
    pub(super) fn append_to(&self, writes: &mut Vec<ExecKv>) {
        if !self.is_empty() {
            let mixed = !writes.is_empty();
            self.export(writes);
            if mixed {
                writes.sort_unstable_by(|a, b| a.key.cmp(&b.key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use iroha_data_model::sumeragi_amx::{AmxDecisionV1, AmxOutcomeV1};

    use super::*;
    use crate::exec_witness::{
        begin_exec_witness_capture, begin_exec_witness_overlay, drain_exec_witness,
        drain_exec_witness_checked, record_write_amx_record, snapshot_exec_witness, start_block,
        with_active_slot,
    };

    fn decision(index: u32, outcome: AmxOutcomeV1) -> AmxRecordV1 {
        let mut tx = [0; 32];
        tx[..4].copy_from_slice(&index.to_be_bytes());
        AmxRecordV1::Decision(AmxDecisionV1 { tx, outcome })
    }

    #[test]
    fn amx_witness_reserves_key_index_and_exact_frame_before_recording() {
        let record = decision(3, AmxOutcomeV1::Abort);
        let bytes = record.witness_value().unwrap();
        let demand = size_of::<Node>() + AMX_RECORD_WITNESS_KEY_BYTES + bytes.len();
        let budget = AllocationBudget::new(demand);
        let _guard = begin_exec_witness_capture().unwrap();
        let occupied = budget.try_reserve_bytes(1).unwrap();
        let failed = record_write_amx_record(&record, &budget).unwrap_err();
        assert!(matches!(
            failed,
            AmxWriteError::Graph(GraphError::Admission(AllocationRefusal::Capacity { requested_bytes, .. }))
                if requested_bytes == demand
        ));
        assert!(snapshot_exec_witness().writes.is_empty());
        assert_eq!(budget.reserved_bytes(), 1);
        drop(occupied);
        let overlay = begin_exec_witness_overlay();
        record_write_amx_record(&record, &budget).unwrap();
        assert_eq!(budget.reserved_bytes(), demand);
        assert!(snapshot_exec_witness().writes.is_empty());
        drop(overlay);
        assert_eq!(budget.reserved_bytes(), 0);
        let outer = begin_exec_witness_overlay();
        let inner = begin_exec_witness_overlay();
        record_write_amx_record(&record, &budget).unwrap();
        inner.commit();
        outer.commit();
        assert_eq!(budget.reserved_bytes(), demand);
        let expected = vec![ExecKv {
            key: record.witness_key().to_vec(),
            value: bytes,
        }];
        assert_eq!(snapshot_exec_witness().writes, expected);
        assert_eq!(budget.reserved_bytes(), demand);
        assert_eq!(
            drain_exec_witness_checked(|_| Ok(())).unwrap().writes,
            expected
        );
        assert_eq!(budget.reserved_bytes(), 0);

        start_block();
        let stale = begin_exec_witness_overlay();
        record_write_amx_record(&record, &budget).unwrap();
        start_block();
        stale.commit();
        assert!(snapshot_exec_witness().writes.is_empty());
        assert_eq!(budget.reserved_bytes(), 0);
        record_write_amx_record(&record, &budget).unwrap();
        assert!(drain_exec_witness_checked(|_| Err("reject".into())).is_err());
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn amx_witness_merges_sorted_reversed_and_duplicate_keys_under_original_charges() {
        let pool = AllocationBudget::new(4 << 20);
        let _guard = begin_exec_witness_capture().unwrap();
        let mut expected = BTreeMap::from([(vec![1], vec![2]), (vec![255], vec![3])]);
        with_active_slot(|slot| slot.writes.clone_from(&expected));
        let mut unique_bytes = 0;
        for pass in 0..3 {
            let mut batch = AmxWrites::default();
            for index in 0..257 {
                let (key, outcome) = match pass {
                    0 => (index, AmxOutcomeV1::Abort),
                    1 => (256 - index, AmxOutcomeV1::Commit),
                    _ => (index * 197 % 257, AmxOutcomeV1::Abort),
                };
                let record = decision(key, outcome);
                batch.record(&record, &pool).unwrap();
                expected.insert(
                    record.witness_key().to_vec(),
                    record.witness_value().unwrap(),
                );
            }
            assert!(batch.height() <= 12);
            let overlay = begin_exec_witness_overlay();
            batch.publish();
            overlay.commit();
            if pass == 0 {
                unique_bytes = pool.reserved_bytes();
            }
            assert_eq!(pool.reserved_bytes(), unique_bytes);
            assert_eq!(snapshot_exec_witness().writes.len(), expected.len());
        }
        let actual = drain_exec_witness().writes;
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(key, value)| ExecKv { key, value })
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
