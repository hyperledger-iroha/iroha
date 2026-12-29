//! The published keyed version of the converted State at A, the last archived block.
//!
//! A+1 names this root as its parent World root. No certified block binds it yet, so
//! [`State::authenticate_restored_keyed_state`] cannot discharge a claim there. The four
//! validators sign the root with the choices for the cut instead. This module sits below keyed
//! State recovery, because only that module can build a cold image of a committed State.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

use super::*;

impl State {
    /// Build the complete keyed image of this State and publish it at the execution tip.
    ///
    /// `header` is the audited header of that tip. The caller compares the returned root with
    /// the signed one and drops the State if they differ.
    pub(in crate::state) fn publish_taira_source(
        &self,
        header: BlockHeader,
    ) -> Result<KeyedStateRoot, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let view = self.view();
        let tip = view
            .native_execution_tip()
            .filter(|tip| {
                tip.iroha_hash() == header.hash()
                    && view.latest_block_hash() == Some(tip.iroha_hash())
            })
            .ok_or_else(|| {
                Error::Capture("the converted State does not end at the audited block".into())
            })?;
        let selection = view.world().runtime_selection();
        if !runtime::keyed_state::selected(selection) {
            return Err(Error::Capture(
                "the converted State does not select the keyed commitment".into(),
            ));
        }
        let replay_sessions = runtime::stock_replay::selected(selection);
        drop(view);
        let (schema, published) = self.cold_committed_keyed_image(tip, header)?;
        let root = KeyedStateRoot(published.root());
        drop(self.keyed_versions.lock().install(Some(KeyedCut {
            tip,
            execution: None,
            published,
            schema,
            replay_sessions,
            public_stock: None,
        })));
        Ok(root)
    }

    /// The root of the keyed version that is published at the execution tip.
    pub(in crate::state) fn published_taira_source(&self) -> Option<KeyedStateRoot> {
        let tip = self.view().native_execution_tip()?;
        self.keyed_versions
            .lock()
            .published_at(tip)
            .map(|cut| KeyedStateRoot(cut.published.root()))
    }
}

#[cfg(test)]
#[path = "published_tests.rs"]
mod tests;
