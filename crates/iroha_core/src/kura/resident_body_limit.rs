// How many bytes of decoded bodies stay in memory, and which thread frees the
// ones that left. Both owners below are leaf locks: nothing locks inside them.

/// Newest persisted bodies that the byte limit never evicts. The block path reads
/// the tip and its parent again, so evicting either would only decode it at once.
const NEWEST_RESIDENT_BODIES: usize = 2;

/// Bytes charged for the bodies in [`BlockData`], keyed by their index there.
///
/// Only a durable append charges a body, and a charge leaves with its body. Bodies
/// enter only by appends, so the charged ones above genesis form a suffix of the
/// chain, oldest first.
#[derive(Debug)]
struct ResidentBodyCharges {
    limit_bytes: u64,
    /// Every charge below, and genesis.
    total_bytes: u64,
    /// Genesis never leaves, but its bytes count towards the limit.
    genesis_bytes: u64,
    charged: VecDeque<(usize, u64)>,
}

impl ResidentBodyCharges {
    fn new(limit_bytes: u64) -> Self {
        Self {
            limit_bytes,
            total_bytes: 0,
            genesis_bytes: 0,
            charged: VecDeque::new(),
        }
    }

    /// Charge the body at `index`, replacing what an unfinished append charged there.
    fn record(&mut self, index: usize, bytes: u64) {
        while let Some(&(known, old)) = self.charged.back()
            && known >= index
        {
            self.charged.pop_back();
            self.total_bytes = self.total_bytes.saturating_sub(old);
        }
        if index == 0 {
            self.total_bytes = self.total_bytes.saturating_sub(self.genesis_bytes);
            self.genesis_bytes = bytes;
        } else {
            self.charged.push_back((index, bytes));
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
    }

    /// First index above genesis whose body may stay, now that `persisted` blocks
    /// are durable. The count and the bytes each move it; the later one decides.
    fn advance(&mut self, persisted: usize, blocks_in_memory: usize) -> usize {
        let by_count = persisted.saturating_sub(blocks_in_memory);
        let newest = persisted.saturating_sub(NEWEST_RESIDENT_BODIES);
        let mut edge = by_count;
        while let Some(&(index, bytes)) = self.charged.front()
            && (index < by_count || (index < newest && self.total_bytes > self.limit_bytes))
        {
            self.charged.pop_front();
            self.total_bytes = self.total_bytes.saturating_sub(bytes);
            edge = edge.max(index.saturating_add(1));
        }
        edge
    }
}

/// Bytes charged for keeping `block` decoded.
///
/// The decoded fields repeat the stored frame, and each entrypoint and output row
/// adds its fixed part. This is a model and not an allocator count: a block of
/// 20,000 paid transfers measured 62 MiB and is charged about 60 MiB (estimate).
fn resident_body_charge(block: &SignedBlock, wire_bytes: u64) -> u64 {
    let entrypoints = block
        .network_entrypoint_count()
        .saturating_mul(std::mem::size_of::<TransactionEntrypoint>());
    let rows = std::mem::size_of_val(block.execution_outputs());
    wire_bytes
        .saturating_add(u64::try_from(entrypoints).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(rows).unwrap_or(u64::MAX))
}

/// Evicted bodies that wait for the storage thread.
#[derive(Debug, Default)]
struct RetiredBodies {
    /// Whether the storage thread runs. Without it the appending thread frees them.
    storage_thread: bool,
    bodies: Vec<iroha_data_model::block::SharedSignedBlock>,
}

/// What one append took out of memory.
///
/// The append declares this before it takes any lock, so it is dropped after every
/// lock is released, on success, on refusal and on unwind.
struct Evicted<'kura> {
    kura: &'kura Kura,
    bodies: Vec<iroha_data_model::block::SharedSignedBlock>,
    /// Certificates that made room for this append's own.
    certificates: Vec<CertifiedHeight>,
}

impl<'kura> Evicted<'kura> {
    fn new(kura: &'kura Kura) -> Self {
        Self {
            kura,
            bodies: Vec::new(),
            certificates: Vec::new(),
        }
    }
}

impl Drop for Evicted<'_> {
    fn drop(&mut self) {
        let bodies = std::mem::take(&mut self.bodies);
        if !bodies.is_empty() {
            self.kura.retire_bodies(bodies);
        }
    }
}

/// While this lives, the storage thread frees the bodies that appends evict.
struct FreesRetiredBodies<'kura>(&'kura Kura);

impl<'kura> FreesRetiredBodies<'kura> {
    fn start(kura: &'kura Kura) -> Self {
        kura.retired_bodies.lock().storage_thread = true;
        Self(kura)
    }
}

impl Drop for FreesRetiredBodies<'_> {
    fn drop(&mut self) {
        // The same lock ends the service and takes what is left, so no append can
        // hand over a body that nobody frees.
        let left = std::mem::take(&mut *self.0.retired_bodies.lock());
        drop(left);
    }
}

impl Kura {
    /// Free evicted bodies on the thread that costs the block path least.
    ///
    /// The storage thread takes them when it runs. The appending thread then frees
    /// only what that thread had not collected since the previous append, so at most
    /// one append's bodies ever wait. A reader that still holds a body keeps it.
    fn retire_bodies(&self, bodies: Vec<iroha_data_model::block::SharedSignedBlock>) {
        #[cfg(test)]
        tests::observe_retired_bodies(self, &bodies);
        let (free_here, handed_over) = {
            let mut retired = self.retired_bodies.lock();
            if retired.storage_thread {
                (std::mem::replace(&mut retired.bodies, bodies), true)
            } else {
                (bodies, false)
            }
        };
        if handed_over {
            self.notify_block_writer(BlockNotify::NewBlock, "evicted block bodies");
        }
        drop(free_here);
    }

    /// Free the bodies that appends handed over. The storage thread holds no lock here.
    fn free_retired_bodies(&self) {
        let bodies = std::mem::take(&mut self.retired_bodies.lock().bodies);
        drop(bodies);
    }

    /// Give a test chain the byte limit that a node takes from
    /// `kura.resident_block_bytes`. The next append applies it.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn set_resident_block_bytes_for_testing(&self, bytes: u64) {
        self.resident_charges.lock().limit_bytes = bytes;
    }
}
