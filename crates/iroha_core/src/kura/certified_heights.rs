// The finality certificates of recent appends, kept after their decoded bodies left
// memory. A metadata answer to a syncing peer needs a certificate and not a body.

/// The certificates may take this fraction of `kura.resident_block_bytes` beside it.
const CERTIFICATE_SHARE: u64 = 16;

#[cfg(test)]
std::thread_local! {
    /// Runs once on this thread when an evicted read has made its first checks and has not
    /// read the slot yet.
    static BEFORE_STORED_SLOT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The certificate that one append stored, and the block it belongs to.
#[derive(Debug)]
struct CertifiedHeight {
    height: usize,
    hash: HashOf<BlockHeader>,
    bytes: u64,
    /// Shares the original buffers, which stay charged to the execution pool.
    certificate: iroha_data_model::block::CommitCertificate,
}

/// Certificates of the newest appends in height order.
///
/// They carry no authority. The reader decodes a certificate again and verifies its
/// quorum and its availability table. See [`Kura::remember_certificate`] for what the
/// append has already proved.
#[derive(Debug, Default)]
struct CertifiedHeights {
    total_bytes: u64,
    entries: VecDeque<CertifiedHeight>,
}

impl CertifiedHeights {
    /// Add the newest append. What makes room for it moves into `left`.
    fn remember(
        &mut self,
        entry: CertifiedHeight,
        heights: usize,
        limit_bytes: u64,
        left: &mut Vec<CertifiedHeight>,
    ) {
        while self
            .entries
            .back()
            .is_some_and(|last| last.height >= entry.height)
        {
            let replaced = self.entries.pop_back();
            self.release(replaced, left);
        }
        self.total_bytes = self.total_bytes.saturating_add(entry.bytes);
        self.entries.push_back(entry);
        while self.entries.len() > heights
            || (self.total_bytes > limit_bytes && !self.entries.is_empty())
        {
            let oldest = self.entries.pop_front();
            self.release(oldest, left);
        }
    }

    fn release(&mut self, entry: Option<CertifiedHeight>, left: &mut Vec<CertifiedHeight>) {
        if let Some(entry) = entry {
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            left.push(entry);
        }
    }

    fn get(
        &self,
        height: usize,
    ) -> Option<(
        HashOf<BlockHeader>,
        iroha_data_model::block::CommitCertificate,
    )> {
        let at = self
            .entries
            .binary_search_by_key(&height, |entry| entry.height)
            .ok()?;
        let entry = self.entries.get(at)?;
        Some((entry.hash, entry.certificate.clone()))
    }

    /// Drop the certificate of `height`, if one is kept.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    fn forget(&mut self, height: usize) {
        if let Ok(at) = self
            .entries
            .binary_search_by_key(&height, |entry| entry.height)
            && let Some(forgotten) = self.entries.remove(at)
        {
            self.total_bytes = self.total_bytes.saturating_sub(forgotten.bytes);
        }
    }
}

impl Kura {
    /// Keep the certificate of the block that this append just stored.
    ///
    /// Only the consensus append qualifies. Before it calls Kura it has compared the
    /// certificate with the authenticated header, quorum certificate and availability
    /// table, the result preimage with the certified result, the stored rows with that
    /// preimage, and the stored proposal with the signed payload. `certified` proves that
    /// it did so for this exact allocation, which is immutable. Every other caller stores
    /// a block without that proof, and metadata reads then decode and check the body.
    fn remember_certificate(
        &self,
        height: usize,
        hash: HashOf<BlockHeader>,
        block: &iroha_data_model::block::SharedSignedBlock,
        certified: Option<&PreparedIndexWitness<'_>>,
        left: &mut Vec<CertifiedHeight>,
    ) {
        let Some(certificate) = certified
            .filter(|witness| witness.certifies(block))
            .and_then(|_| block.commit_certificate())
        else {
            return;
        };
        let bytes = u64::try_from(certificate.payload_len()).unwrap_or(u64::MAX);
        let limit_bytes = self.resident_charges.lock().limit_bytes / CERTIFICATE_SHARE;
        self.certified_heights.lock().remember(
            CertifiedHeight {
                height,
                hash,
                bytes,
                certificate: certificate.clone(),
            },
            self.blocks_in_memory.get(),
            limit_bytes,
            left,
        );
    }

    /// The certificate of the committed block at `height`, once its body left memory.
    ///
    /// `None` only says that [`Self::get_block`] must answer: the body is in memory, the
    /// certificate is not, or the slot is in a state that the block reader refuses. That
    /// reader keeps the complete answer and every error.
    pub(crate) fn evicted_certificate(
        &self,
        height: NonZeroUsize,
    ) -> Option<iroha_data_model::block::CommitCertificate> {
        let (hash, certificate) = self.certified_heights.lock().get(height.get())?;
        self.holds_only_stored_body(height, hash)
            .then_some(certificate)
    }

    /// Replace the kept certificate of `height`, or forget it. The block stays as it is.
    #[cfg(test)]
    pub(crate) fn set_certificate_for_tests(
        &self,
        height: usize,
        certificate: Option<iroha_data_model::block::CommitCertificate>,
    ) {
        let mut heights = self.certified_heights.lock();
        let Some(certificate) = certificate else {
            heights.forget(height);
            return;
        };
        let at = heights
            .entries
            .binary_search_by_key(&height, |entry| entry.height)
            .expect("the append kept this certificate");
        heights.entries[at].certificate = certificate;
    }

    /// Length of the stored frame of `height`.
    #[cfg(test)]
    pub(crate) fn stored_wire_bytes_for_tests(&self, height: NonZeroUsize) -> u64 {
        let position = u64::try_from(height.get() - 1).unwrap();
        let slot = self.block_store.lock().read_block_index(position);
        slot.unwrap().length
    }

    /// Whether the decoded body of the committed block at `height` left memory.
    pub(crate) fn body_left_memory(&self, height: NonZeroUsize) -> bool {
        self.evicted_hash(height).is_some()
    }

    /// Stored bytes that a metadata read of `height` decodes before it can answer.
    ///
    /// Zero for a body in memory, for a kept certificate, above the tip, and for a slot
    /// that cannot be read, whose error the reader reports. The answer is only the cost
    /// of a read. It may be out of date and says nothing about the block.
    pub(crate) fn metadata_decode_bytes(&self, height: NonZeroUsize) -> u64 {
        let Some(hash) = self.evicted_hash(height) else {
            return 0;
        };
        let certified = self.certified_heights.lock().get(height.get());
        if certified.is_some_and(|(known, _)| known == hash) {
            return 0;
        }
        let Ok(position) = u64::try_from(height.get() - 1) else {
            return 0;
        };
        let slot = self.block_store.lock().read_block_index(position);
        slot.map_or(0, |slot| slot.length)
    }

    /// The hash of the committed block at `height` when only its body is not in memory.
    fn evicted_hash(&self, height: NonZeroUsize) -> Option<HashOf<BlockHeader>> {
        let data = self.block_data.lock();
        match data.get(height.get() - 1) {
            Some((hash, None)) => Some(*hash),
            _ => None,
        }
    }

    /// Whether `height` is committed as `hash`, stored inline and not decoded in memory.
    ///
    /// These are the checks that [`Self::get_block`] makes before it reads the bytes. An
    /// append never lands in the archived Taira prefix, so that check cannot apply.
    fn holds_only_stored_body(&self, height: NonZeroUsize, hash: HashOf<BlockHeader>) -> bool {
        let readable = || {
            !self.prune_recovery_is_required()
                && !self.canonical_storage_poisoned.load(Ordering::Acquire)
        };
        if !readable() {
            return false;
        }
        if self.evicted_hash(height) != Some(hash) {
            return false;
        }
        let Ok(position) = u64::try_from(height.get() - 1) else {
            return false;
        };
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_STORED_SLOT.take() {
            meanwhile();
        }
        let mut store = self.block_store.lock();
        let Ok(slot) = store.read_block_index(position) else {
            return false;
        };
        let inline = !slot.is_evicted()
            && slot.length != 0
            && slot.length <= STRICT_INIT_MAX_BLOCK_BYTES
            && !store.valid_checkpoint_omission(position.saturating_add(1), &slot);
        drop(store);
        inline && readable()
    }
}
