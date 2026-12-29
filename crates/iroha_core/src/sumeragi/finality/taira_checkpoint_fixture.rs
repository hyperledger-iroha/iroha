//! Checkpoints over the adopted Taira store of other test crates. Never in a release build.

use crate::sumeragi::certified_chain::{AdoptedTairaStore, taira_test_committee};

impl AdoptedTairaStore {
    /// Let checkpoints over this store expect the fixture committee that signed its blocks.
    ///
    /// The keys of the original committee are not available to tests. Call this before the first
    /// [`super::build_taira_checkpoint`] over this store. It changes no other store.
    ///
    /// # Panics
    /// The archive of this store does not verify, or its blocks have no fixture committee.
    pub fn use_fixture_committee_for_checkpoints(&self) {
        let mut walk = self.archive.origin().clone().into_history();
        for height in 2..=self.pins.last_archived {
            walk.advance(self.archive.proof(height))
                .expect("the public originals verify");
        }
        let committee = taira_test_committee(&mut walk, &self.pins)
            .expect("the fixture blocks have a registered committee");
        self.pins
            .use_test_committee_for_checkpoints(committee.as_ref().clone());
    }
}
