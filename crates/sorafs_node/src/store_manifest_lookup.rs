impl StorageBackend {
    /// Select one repair discovery cursor without copying other manifests or their chunk plans.
    /// The caller must acquire the selected manifest's lifecycle lease before using its files.
    pub(crate) fn next_repair_manifest_id(
        &self,
        after: Option<&str>,
    ) -> Result<Option<String>, StorageError> {
        self.ensure_durability_healthy()?;
        let state = self.state.read().expect("storage state poisoned");
        let lower = after.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        Ok(state
            .manifests
            .range::<str, _>((lower, std::ops::Bound::Unbounded))
            .next()
            .map(|(id, _)| id.clone()))
    }
    /// Returns a shared handle to the stored manifest metadata, if present.
    ///
    /// Stored descriptors are immutable, so the handle is a stable snapshot without copying the
    /// manifest's file and chunk records.
    #[must_use]
    pub fn manifest(&self, manifest_id: &str) -> Option<Arc<StoredManifest>> {
        self.state
            .read()
            .expect("storage state poisoned")
            .manifests
            .get(manifest_id)
            .cloned()
    }
    /// Returns a shared handle to the stored manifest metadata, looked up by digest.
    #[must_use]
    pub fn manifest_by_digest(&self, digest: &[u8; 32]) -> Option<Arc<StoredManifest>> {
        let manifest_id = hex::encode(digest);
        self.state
            .read()
            .expect("storage state poisoned")
            .manifests
            .get(&manifest_id)
            .filter(|manifest| manifest.manifest_digest == *digest)
            .cloned()
    }
    /// Resolve a client manifest reference to its canonical stored identifier.
    ///
    /// Stored identifiers are the lowercase hex encoding of the manifest digest, so an
    /// identifier reference in any letter case resolves through one map lookup. Any other
    /// reference is decoded as a hex manifest CID and resolves to the lowest identifier carrying
    /// that CID. No manifest metadata is copied.
    #[must_use]
    pub fn resolve_manifest_reference(&self, reference: &str) -> Option<String> {
        if reference.len() == 64 {
            let canonical = reference.to_ascii_lowercase();
            let state = self.state.read().expect("storage state poisoned");
            return state
                .manifests
                .contains_key(&canonical)
                .then_some(canonical);
        }
        let mut cid = [0; sorafs_manifest::MAX_MANIFEST_ROOT_CID_BYTES];
        hex::decode_to_slice(reference, &mut cid).ok()?;
        let state = self.state.read().expect("storage state poisoned");
        state.manifest_cids.lowest_digest(&cid).map(hex::encode)
    }
    /// Select a shared descriptor for this CID in logarithmic time. Root `index.html` ranks
    /// ahead of blob-only variants, followed by file count and the canonical manifest digest.
    #[must_use]
    pub fn manifest_by_cid_prefer_site(&self, cid: &[u8]) -> Option<Arc<StoredManifest>> {
        let state = self.state.read().expect("storage state poisoned");
        let digest = state.manifest_cids.preferred_digest(cid)?;
        state.manifests.get(&hex::encode(digest)).cloned()
    }
}
