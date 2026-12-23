/// Durable totals that only an eviction advances, in the same index write that removes its
/// manifest. Other storage changes leave them alone, so they tell whether one intended
/// eviction committed whatever else was stored meanwhile.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_node::GcStorageCountersV1")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
struct GcStorageCountersV1 {
    freed_bytes_total: u64,
    evictions_total: u64,
}

impl GcStorageCountersV1 {
    fn of(storage: &StorageBackend) -> Self {
        let (freed_bytes_total, evictions_total) = storage.gc_counters();
        Self {
            freed_bytes_total,
            evictions_total,
        }
    }

    /// The totals once one more manifest of `freed_bytes` is evicted.
    fn after_eviction(self, freed_bytes: u64) -> Result<Self, GovernancePublishError> {
        Ok(Self {
            freed_bytes_total: self
                .freed_bytes_total
                .checked_add(freed_bytes)
                .ok_or_else(|| GovernancePublishError::other("GC freed-byte counter overflow"))?,
            evictions_total: self
                .evictions_total
                .checked_add(1)
                .ok_or_else(|| GovernancePublishError::other("GC eviction counter overflow"))?,
        })
    }
}
